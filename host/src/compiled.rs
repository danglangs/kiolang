//! Running kio: the host checks, lowers and compiles a program, then runs it in the `compiled`
//! world (caps.wit, docs/codegen.md). `Kio` compiles and runs one program per call (`kio run`);
//! `Server` compiles once and runs the program per request or WebSocket event (`--listen`).
//!
//! Every run gets a fresh store and instance, with the grant checks (grants.rs), the handle
//! table, every host function with its quotas, deadline and report check, and the audit log
//! (lib.rs).

use crate::bindings::{Compiled as World, CompiledImports, Grant};
#[cfg(feature = "test-hooks")]
use crate::state_limit;
use crate::ws::{WsEvent, WsFrame};
use crate::{
    audit_header, config, dir_id, encoded_value, end_audit, end_audit_with, end_fields, entry_report, finish_response,
    grants, init_limit, init_trailer, limit_message, main_calls, named, new_store, on_run_stack, places_of,
    push_grants, read_only_refusal, set_stack, single, source_places, source_refusal, spawn_ticker, start_audit,
    too_deep, too_large, web_grants, write_line, ws_grants, Audit, Bound, Buffer, Dep, Diag, DirPaths, FileId, Given,
    Handles, InitAudit, InitFailed, KvGrants, Limits, Origin, Outcome, Refused, Report, Request, Response, RunResult,
    SharedLog, Sources, State, Stopped, Used, ValueText,
};
use cap_std::fs::Dir as RealDir;
use codegen::Site;
use std::collections::HashSet;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use wasmtime::component::{Component, HasSelf, InstancePre, Linker, Resource};
use wasmtime::{Engine, InstanceAllocationStrategy, PoolingAllocationConfig, Result, Store, StoreContextMut};

/// The runtime's site for objects still alive when `run` ends, a codegen bug
/// (runtime/src/entry.rs `LEAKED`).
const LEAKED: u32 = u32::MAX - 1;

/// The runtime's site whose `trap` returns, passing the next error message's third value as
/// `a` (runtime/src/entry.rs `EXTRA`): `trap` has room for two.
const EXTRA: u32 = u32::MAX - 2;

/// The runtime's site whose `trap` returns, passing up to 8 bytes of a text of the next error
/// message (runtime/src/entry.rs `TEXT`).
const TEXT: u32 = u32::MAX - 3;

/// The runtime's site whose `trap` returns, naming the contract clause (a site, `a`) the next
/// error happened inside (runtime/src/entry.rs `CLAUSE`, C30).
const CLAUSE: u32 = codegen::CLAUSE;

/// The most bytes the host keeps of each text; a guest sending more is cut off. The runtime
/// clips a value to `ASSERT_TEXT_MAX` bytes and `...` (lang `eval::clip`); a contract violation's
/// text is its header and every value the clause names, each clipped (open question 810).
const TEXT_MAX: usize = 1 << 20;

/// `trap` for a program compiled with profiling hooks (P10): a hook at `codegen::PROFILE`
/// records the fuel used in the run's profile and gives back the hook's own fuel, so the run
/// uses what it would unprofiled; any other site is `trap` as always.
fn profiling_trap(mut cx: StoreContextMut<State>, (site, a, b): (u32, i64, i64)) -> Result<()> {
    if site != codegen::PROFILE {
        return cx.data_mut().trap(site, a, b);
    }
    let left = cx.get_fuel()?.saturating_add(codegen::HOOK_FUEL);
    cx.set_fuel(left)?;
    if let Some(p) = &mut cx.data_mut().profile {
        let (row, at) = (usize::try_from(a).unwrap_or(usize::MAX), u64::MAX - left);
        match b {
            0 => p.enter(row, at),
            _ => p.exit(row, at),
        }
    }
    Ok(())
}

/// A `trap` call: the run stops with the error at `site`.
#[derive(Debug)]
struct Trapped {
    site: u32,
    a: i64,
    b: i64,
    c: i64,
    /// The texts sent before it, as UTF-8 (lossily: the guest is not trusted).
    texts: [String; 2],
    /// The contract clause (a site) it happened inside, if any (C30).
    clause: Option<u32>,
}

impl std::fmt::Display for Trapped {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "kio runtime error at site {}", self.site)
    }
}

impl std::error::Error for Trapped {}

impl CompiledImports for State {
    fn trap(&mut self, site: u32, a: i64, b: i64) -> Result<()> {
        if site == EXTRA {
            self.trap_c = a;
            return Ok(());
        }
        if site == CLAUSE {
            self.trap_clause = u32::try_from(a).ok();
            return Ok(());
        }
        if site == TEXT {
            let text = &mut self.trap_texts[usize::from(b >> 8 & 1 == 1)];
            let n = (b & 0xff).min(8) as usize;
            let room = TEXT_MAX.saturating_sub(text.len());
            text.extend_from_slice(&a.to_le_bytes()[..n.min(room)]);
            return Ok(());
        }
        let c = self.trap_c;
        let texts = self
            .trap_texts
            .each_ref()
            .map(|t| String::from_utf8_lossy(t).into_owned());
        let clause = self.trap_clause;
        Err(wasmtime::Error::new(Trapped {
            site,
            a,
            b,
            c,
            texts,
            clause,
        }))
    }
}

/// A program the host checked and compiled, ready to instantiate.
struct Program {
    files: Vec<(String, String)>,
    report: String,
    /// The report printed (`lang::shown_report`); nothing checks against it.
    shown: String,
    /// `(parameter, method)` pairs on `main`'s report line: every call the program may make.
    allowed: HashSet<(String, String)>,
    params: grants::Params,
    /// The other entry's parameters (L36), whose grants a run of this one leaves unbound.
    also: grants::Params,
    /// For `init`'s program, the type of its value and the types that type names.
    value: Option<ValueType>,
    /// For `main`'s program, whether the program has an `init` to run first.
    init: bool,
    pre: InstancePre<State>,
    sites: Vec<Site>,
    /// The profile's row names when compiled with hooks (`codegen::Wasm::profile`).
    profile: Vec<String>,
}

/// A program checked and lowered to a component, not yet compiled for an engine.
struct Lowered {
    report: String,
    shown: String,
    params: grants::Params,
    also: grants::Params,
    value: Option<ValueType>,
    init: bool,
    wasm: codegen::Wasm,
}

/// `init`'s value type and the module's structs and enums, which `lang::init::value` reads it by.
struct ValueType {
    ty: lang::ir::Ty,
    module: (Vec<lang::ir::StructDef>, Vec<lang::ir::EnumDef>),
}

/// Check, lower and compile `files` (root first) for `engine`, with function `entry` (`main`,
/// `init` (L36), or a test's key) as the program's `main`: the program, or the checker's diagnostics. `edit`
/// changes the lowered program before codegen (tests only).
fn compile(
    engine: &Engine,
    files: &[(String, String)],
    entry: &str,
    limits: &Limits,
    profile: bool,
    contracts: bool,
    edit: impl FnOnce(&mut lang::ir::Module),
) -> Result<std::result::Result<Program, Vec<Diag>>> {
    match lower(files, entry, limits, profile, contracts, edit)? {
        Ok(lowered) => Ok(Ok(link(engine, files, lowered)?)),
        Err(diags) => Ok(Err(diags)),
    }
}

/// Check and lower `files` to a component with `entry` as its `main`, or the checker's
/// diagnostics. A test entry's authority report is its line alone, as `main`'s
/// (`lang::entry_report`), so the report check holds it to its own calls. With `profile`, the
/// code has `--fuel-profile`'s hooks (`codegen::compile_profiled`). With `contracts`, every
/// `#[requires]`/`#[ensures]` is checked around its function (C30); without, every clause is
/// erased (`kio run`, `--listen`).
fn lower(
    files: &[(String, String)],
    entry: &str,
    limits: &Limits,
    profile: bool,
    contracts: bool,
    edit: impl FnOnce(&mut lang::ir::Module),
) -> Result<std::result::Result<Lowered, Vec<Diag>>> {
    let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    let caps = lang::CapTable::v0();
    let checked = match entry {
        "main" | "init" => lang::check_files(&pairs, &caps),
        _ => lang::check_files_for_tests(&pairs, &caps),
    };
    let program = match checked {
        Ok(p) => p,
        Err(diags) => return Ok(Err(diags.into_iter().map(Diag::from).collect())),
    };
    // L58: compiled code checks no invariant until C33, and erasing them silently would make a
    // passing run say nothing about them: refuse the entry's program (the interpreter checks them).
    let tests: Vec<String> = program.tests().iter().map(|t| t.name.clone()).collect();
    let invariants = lang::contract_clauses(&program)
        .into_iter()
        .filter(|c| c.kind == lang::ClauseKind::Invariant && (c.function == entry || !tests.contains(&c.function)));
    if let Some(first) = invariants.min_by_key(|c| (c.span.file, c.span.start)) {
        let hint = "run the tests with the interpreter build, or remove the `#[invariant]` lines until the release that compiles them";
        return Ok(Err(vec![Diag::from(lang::Diag {
            span: first.span,
            msg: "invariants are not compiled yet".to_string(),
            hint: Some(hint.to_string()),
        })]));
    }
    let mut value = None;
    let (report, shown, mut module) = match entry {
        "main" => {
            let mut module = lang::lower::lower(&program, &caps);
            // `main` takes `init`'s value: an entry decodes it from a `Value` only the host grants.
            if program.main_value_param().is_some() {
                lang::prop::data_entry(&mut module);
            }
            (lang::report(&program), lang::shown_report(&program), module)
        }
        // `init` alone, as a test is run: held to its own line, which names it `main`.
        "init" if program.has_init() => {
            let report = lang::entry_report(&program, entry);
            let mut module = lang::lower::lower_entry(&program, &caps, entry);
            let lang::ir::Ty::Result(ty, _) = module.funcs[module.main.0 as usize].ret.clone() else {
                unreachable!("the checker made init return a Result")
            };
            lang::init::entry(&mut module);
            let types = (module.structs.clone(), module.enums.clone());
            value = Some(ValueType { ty: *ty, module: types });
            (report.clone(), report, module)
        }
        _ if !program.tests().iter().any(|t| t.name == entry) => wasmtime::bail!("no test `{entry}`"),
        _ => {
            let report = lang::entry_report(&program, entry);
            (report.clone(), report, lang::lower::lower_entry(&program, &caps, entry))
        }
    };
    edit(&mut module);
    // C30: each clause compiled around its function's body, or every clause erased (`kio run`).
    match contracts {
        true => lang::contract::compile(&mut module),
        false => lang::contract::erase(&mut module),
    }
    let wasm = generate(&module, profile)?;
    // Wasmtime's own refusal names pages ("memory minimum size of 18 pages exceeds memory
    // limits"), or the pool's requirements for a server.
    if wasm.memory > limits.memory {
        let msg = format!(
            "out of memory: the program starts with {} MB (limit {} MB; raise it with --memory)",
            wasm.memory.div_ceil(1 << 20),
            limits.memory >> 20
        );
        return Err(wasmtime::Error::msg(Stopped(msg)));
    }
    let params = grants::main_params(&module);
    // A test's grants are its own: `main`'s and `init`'s are no business of its run.
    let also = match entry {
        "main" | "init" => grants::entry_params(&module),
        _ => Vec::new(),
    };
    Ok(Ok(Lowered {
        report,
        shown,
        params,
        also,
        value,
        init: entry == "main" && program.has_init(),
        wasm,
    }))
}

/// Compile `lowered` for `engine`. Native code is only ever compiled here, in this process: it is
/// never loaded from disk (open question 75).
fn link(engine: &Engine, files: &[(String, String)], lowered: Lowered) -> Result<Program> {
    let Lowered {
        report,
        shown,
        params,
        also,
        value,
        init,
        wasm,
    } = lowered;
    let component = Component::new(engine, &wasm.component)?;
    let mut linker = Linker::new(engine);
    World::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)?;
    if !wasm.profile.is_empty() {
        linker.allow_shadowing(true);
        linker.root().func_wrap("trap", profiling_trap)?;
    }
    Ok(Program {
        files: files.to_vec(),
        allowed: main_calls(&report),
        report,
        shown,
        params,
        also,
        value,
        init,
        pre: linker.instantiate_pre(&component)?,
        sites: wasm.sites,
        profile: wasm.profile,
    })
}

/// What one instance of `component` takes from the pooling allocator: `(core instances, memories,
/// tables)`, counted as Wasmtime counts them (every core module instantiated, and the memories
/// and tables those modules define). Wasmtime refuses the component at compile time if the
/// counts are short, so a wrong count fails startup, never a request.
fn pool_needs(component: &[u8]) -> Result<(u32, u32, u32)> {
    use wasmparser::{Instance, Parser, Payload};
    let mut modules: Vec<(u32, u32)> = Vec::new();
    let mut instances = Vec::new();
    // Depth 0 is the component; 1 is one of its core modules.
    let mut depth = 0;
    for payload in Parser::new(0).parse_all(component) {
        match payload? {
            Payload::ModuleSection { .. } => {
                modules.push((0, 0));
                depth += 1;
            }
            Payload::ComponentSection { .. } => wasmtime::bail!("pool sizing: nested components are not counted"),
            Payload::MemorySection(r) if depth == 1 => modules.last_mut().unwrap().0 += r.count(),
            Payload::TableSection(r) if depth == 1 => modules.last_mut().unwrap().1 += r.count(),
            Payload::InstanceSection(r) => {
                for instance in r {
                    if let Instance::Instantiate { module_index, .. } = instance? {
                        instances.push(module_index);
                    }
                }
            }
            Payload::End(_) if depth > 0 => depth -= 1,
            _ => {}
        }
    }
    let (mut memories, mut tables) = (0, 0);
    for i in &instances {
        let Some((m, t)) = modules.get(*i as usize) else {
            wasmtime::bail!("pool sizing: core module {i} is not defined in the component");
        };
        memories += m;
        tables += t;
    }
    Ok((instances.len() as u32, memories, tables))
}

/// Codegen for `module`. IR that codegen does not handle yet panics there (`unimplemented!`);
/// that is an error naming what is missing, never a host crash.
fn generate(module: &lang::ir::Module, profile: bool) -> Result<codegen::Wasm> {
    let compile = if profile {
        codegen::compile_profiled
    } else {
        codegen::compile
    };
    match catch_unwind(AssertUnwindSafe(|| compile(module))) {
        // `{e:#}` keeps the cause (a Wasm limit, say), which the top context alone hides.
        Ok(wasm) => wasm.map_err(|e| wasmtime::Error::msg(format!("{e:#}"))),
        Err(panic) => {
            let msg = (panic.downcast_ref::<String>().cloned())
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            match msg.strip_prefix("not implemented: codegen: ") {
                Some(what) => wasmtime::bail!("not compiled yet: {what}"),
                None => wasmtime::bail!("internal compiler error: {msg}"),
            }
        }
    }
}

/// An instance and the grants for its `run`, in parameter order.
type Started = (World, Vec<Grant>);

/// Bind `bound` to `main`'s parameters, then instantiate `program` in `store`: the instance and
/// the grants in parameter order, or the grant errors. `Err` means no instance could be made.
fn instantiate(
    store: &mut Store<State>,
    program: &Program,
    bound: &[Bound],
) -> Result<std::result::Result<Started, Vec<Diag>>> {
    let order = match grants::bind(
        &program.params,
        &program.also,
        !program.also.is_empty() && (program.init || program.value.is_some()),
        &named(bound),
    ) {
        Ok(order) => order,
        Err(diags) => return Ok(Err(diags.into_iter().map(Diag::from).collect())),
    };
    let grants = order
        .into_iter()
        .map(|i| {
            let rep = bound[i].rep;
            match bound[i].kind {
                "Dir" => Grant::Dir(Resource::new_own(rep)),
                "Http" => Grant::Http(Resource::new_own(rep)),
                "Incoming" => Grant::Incoming(Resource::new_own(rep)),
                "Outgoing" => Grant::Outgoing(Resource::new_own(rep)),
                "Kv" => Grant::Kv(Resource::new_own(rep)),
                "WsMessage" => Grant::WsMessage(Resource::new_own(rep)),
                "Rng" => Grant::Rng(Resource::new_own(rep)),
                "Clock" => Grant::Clock(Resource::new_own(rep)),
                "Log" => Grant::Log(Resource::new_own(rep)),
                "Db" => Grant::Db(Resource::new_own(rep)),
                "Hmac" => Grant::Hmac(Resource::new_own(rep)),
                "Secret" => Grant::Secret(Resource::new_own(rep)),
                "Value" => Grant::Value(Resource::new_own(rep)),
                _ => Grant::WsSend(Resource::new_own(rep)),
            }
        })
        .collect();
    // Instantiating runs only Wasmtime's memory initialization (the component has no start
    // function), and that is OS-dependent: Linux maps the data image copy-on-write for free,
    // other hosts copy it in fuel-charged code padded to the host page (82K more fuel on macOS
    // for an empty program). So fuel counts the program's work from `run` on; instantiation is
    // bounded by the module's size and the timeout.
    let fuel = store.get_fuel()?;
    store.set_fuel(u64::MAX)?;
    let instance = program.pre.instantiate(&mut *store);
    store.set_fuel(fuel)?;
    let instance = instance?;
    Ok(Ok((World::new(&mut *store, &instance)?, grants)))
}

/// Run `main` with `grants`: its outcome, or a runtime error with the interpreter's span and
/// message. A run stopped by a limit is an `Err` carrying `Stopped`. The runtime counts live
/// objects and traps if any remain when the run ends: that is an `Err` too.
fn call(
    store: &mut Store<State>,
    world: &World,
    grants: &[Grant],
    program: &Program,
    limits: &Limits,
) -> Result<RunResult> {
    let stopped = |e: wasmtime::Error, s: &State| match limit_message(s, limits, &e) {
        Some(msg) => Err(e.context(Stopped(msg))),
        None => Err(e),
    };
    match world.call_run(&mut *store, grants) {
        Ok(Ok(o)) => Ok(Ok(Outcome {
            report: Report {
                lines: program.report.lines().map(String::from).collect(),
            },
            value: o.value,
            failed: o.failed,
        })),
        Ok(Err(())) => wasmtime::bail!("the compiled program refused its grants"),
        // The site comes from the guest, so it is checked like any guest value: a site
        // outside the table (the runtime's internal-error site, or a bug) is a host error,
        // never an index panic.
        Err(e) => match e.downcast_ref::<Trapped>() {
            Some(t) if t.site == LEAKED => {
                let msg = format!("compiled program leaked {} objects", t.a);
                Err(e.context(msg))
            }
            Some(t) => match program.sites.get(t.site as usize) {
                Some(site) => {
                    let message = site.message(t.a, t.b, t.c, &t.texts);
                    // Inside a contract clause, the error is the clause's stop (C30), as the
                    // interpreter's `clause` reports it: at the clause, without `sides`.
                    let clause = t.clause.and_then(|c| program.sites.get(c as usize));
                    let (span, message) = match clause {
                        Some(c) => (c.span, format!("{}{message}", lang::eval::CLAUSE_STOPPED)),
                        None => (site.span, message),
                    };
                    let contract = site.template == codegen::CONTRACT && t.a > 0;
                    let call_site = contract.then(|| program.sites.get(t.a as usize - 1)).flatten();
                    Ok(Err(vec![Diag {
                        start: span.start as u32,
                        end: span.end as u32,
                        message,
                        hint: None,
                        file: span.file,
                        sides: (site.template == codegen::ASSERT_EQ && clause.is_none()).then(|| t.texts.clone()),
                        call_site: call_site.map(|s| s.span),
                    }]))
                }
                // The runtime's internal-error site: out of memory, when a grow was refused.
                None => match limit_message(store.data(), limits, &e) {
                    Some(msg) => Err(e.context(Stopped(msg))),
                    None => Err(e.context("compiled program trapped at an unknown error site")),
                },
            },
            // A limit, such as deep recursion past `--stack`, or a host call refused by a quota
            // or the report check.
            None => stopped(e, store.data()),
        },
    }
}

/// `init`'s run (L36, H58): its value, `lang::prop::encode`d for `main`'s entry, or why it
/// failed; and its part of the audit log.
pub(crate) struct InitRun {
    pub(crate) value: std::result::Result<String, String>,
    pub(crate) audit: InitAudit,
}

/// Whether `program`'s `main` takes `init`'s value: its entry reads it from the host's `Value`.
fn takes_value(program: &Program) -> bool {
    program.params.iter().any(|(n, _, _)| n == lang::prop::CASE_INPUT)
}

/// `init`'s value from its program's shown outcome, `Ok("text")` (`lang::init::entry`), encoded
/// as a property's case is; at most `INIT_VALUE_MAX` bytes.
fn init_value(program: &Program, shown: &str) -> std::result::Result<String, String> {
    let lost = || "its value did not come back from the compiled program (a kio bug)".to_string();
    let text = (shown.strip_prefix("Ok(\"").and_then(|t| t.strip_suffix("\")")))
        .filter(|t| !t.contains(['"', '\\']))
        .ok_or_else(lost)?;
    let ValueType { ty, module } = program.value.as_ref().ok_or_else(lost)?;
    match lang::init::value(&module.0, &module.1, ty, text) {
        Ok(value) => encoded_value(&value),
        Err(lang::init::Unread::Deep) => Err(too_deep()),
        Err(lang::init::Unread::Large) => Err(too_large(None)),
        Err(lang::init::Unread::Malformed) => Err(lost()),
    }
}

/// Stops an epoch ticker when its owner drops.
struct Ticker(Arc<AtomicBool>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// An engine and its epoch ticker that the runs of one `kio test` or `kio review` share (T5),
/// with Cranelift's incremental cache in memory behind the runtime's embedded code (C18): one
/// case's component differs from the last in its entry and a few other functions (about 20 of
/// 1,150 on A3's app), so a case compiles those and finds the rest compiled. Each run still gets
/// its own store and instance. Nothing compiled is written to disk or read from it (open
/// question 75).
#[derive(Clone)]
pub struct Shared {
    engine: Engine,
    stack: usize,
    ticker: Arc<Ticker>,
    /// Whether the engine takes the runtime's native code from the binary (runtime_cache.rs).
    cached: bool,
    /// Properties and kept programs (`Kio::keep_compiled`) compiled on this engine (`CaseCache`).
    cases: CaseCache,
}

/// Each property compiled once (LIB14): its program with `lang::prop::data_entry`, by what it
/// was compiled from, the most recent `CASE_PROGRAMS`. A slot's lock is held while it compiles,
/// so threads running one property's cases wait for one compile.
type CaseCache = Arc<Mutex<Vec<(CaseKey, Arc<Mutex<Option<Arc<Program>>>>)>>>;

/// What a property's program is compiled from: the files, the test, `--fuel-profile`'s hooks,
/// the memory limit `lower` checks, whether it is a property's (`data_entry`) or a `kio mcp`
/// tool's `main` (`Kio::keep_compiled`), and whether its contracts are checked (C30).
type CaseKey = (Vec<(String, String)>, String, bool, usize, bool, bool);

/// The most properties `CaseCache` keeps compiled: `kio review` runs a property of each side
/// and of each mutant.
const CASE_PROGRAMS: usize = 4;

impl Shared {
    /// Whether the engine takes the runtime's native code from the binary (runtime_cache.rs).
    pub fn runtime_cache_served(&self) -> bool {
        self.cached
    }

    /// The stack limit, in bytes, of the runs this engine is for.
    pub fn stack(&self) -> usize {
        self.stack
    }

    /// An engine like this one, for its stack, that compiles on the calling thread alone.
    pub fn one_thread(&self) -> Result<Self> {
        Self::compiling(self.stack, false)
    }

    /// An engine for runs with a `stack`-byte stack limit (`Limits::stack`): the runtime's
    /// functions from the binary, and what its runs compile kept in memory behind them
    /// (`runtime_cache::engine` with `keep`).
    pub fn new(stack: usize) -> Result<Self> {
        Self::compiling(stack, true)
    }

    /// `new`, compiling each program on the calling thread alone unless `parallel` (T7: runs
    /// already on threads of their own add no more).
    pub fn compiling(stack: usize, parallel: bool) -> Result<Self> {
        let mut config = config::compile_config();
        set_stack(&mut config, stack);
        config.parallel_compilation(parallel);
        let (engine, cached) = crate::runtime_cache::engine(config, true)?;
        let ticker = Arc::new(Ticker(spawn_ticker(&engine)));
        Ok(Shared {
            engine,
            stack,
            ticker,
            cached,
            cases: CaseCache::default(),
        })
    }
}

/// Compiles and runs programs under `limits`, with grants and an audit log. Each run gets a
/// fresh store, so its counters and deadline start over; compiling is not charged to it.
pub struct Kio {
    engine: Engine,
    /// Whether the engine takes the runtime's native code from the binary (runtime_cache.rs).
    runtime_cached: bool,
    limits: Limits,
    _ticker: Arc<Ticker>,
    /// The audit log and the `(name, path)` of each `Dir` grant, for the next run.
    audit: Option<(Box<dyn Write + Send>, DirPaths)>,
    /// The dependencies the audit log's header names (PK1).
    deps: Vec<Dep>,
    /// `Kv` grants for the next run.
    kvs: KvGrants,
    /// `Rng`, `Clock` and `Log` grants for the next run.
    sources: Sources,
    /// Capability imports and peak memory of the last run.
    calls: u32,
    peak_memory: usize,
    /// What the last run used, once its grants were bound.
    used: Option<Used>,
    /// The function the next run compiles as `main`: `main`, or a test's key (`run_test`).
    entry: String,
    /// `--fuel-profile` (P10): whether runs are compiled with profiling hooks, and the last
    /// run's profile.
    profiling: bool,
    profile: Option<lang::profile::Profile>,
    /// The property case the next run calls the test with (`run_case`), and whether it is
    /// interpreted rather than compiled (`interpret_case`, test only).
    case: Option<(lang::prop::Case, bool)>,
    /// The properties and kept programs compiled on `engine` (`Shared::cases`).
    cases: CaseCache,
    /// Whether `main`'s compiled program is kept in `cases` for the next run (`keep_compiled`).
    keep: bool,
    /// Whether the next runs check `#[requires]`/`#[ensures]` (C30; default), or erase them as
    /// `kio run` does (`contracts(false)`).
    contracts: bool,
    /// The `kio mcp` tool the runs are calls of, for the audit start line (H59).
    tool: Option<String>,
    /// Where the runs' grants came from, for the audit start line (REL6).
    given: Given,
    /// Test only: a `(parameter, method)` pair to leave out of the authority report.
    #[cfg(feature = "test-hooks")]
    hidden: Option<(String, String)>,
    #[cfg(feature = "test-hooks")]
    fail_writes: bool,
    #[cfg(feature = "test-hooks")]
    link_fallback: bool,
}

impl Kio {
    /// A runner under `limits`. Running out of stack, fuel or time stops a run, with an error
    /// `explain` names.
    pub fn new(limits: Limits) -> Result<Self> {
        let mut config = config::compile_config();
        set_stack(&mut config, limits.stack);
        // The runtime's native code comes from the binary when the engine matches the build's
        // (runtime_cache.rs); the program's functions are compiled per run either way.
        let (engine, cached) = crate::runtime_cache::engine(config, false)?;
        let ticker = Arc::new(Ticker(spawn_ticker(&engine)));
        Ok(Kio::with(engine, ticker, limits, cached))
    }

    /// Like `new`, on `shared`'s engine (T5): a function compiled for an earlier run on `shared`
    /// is not compiled again. `limits.stack` must be the stack `shared` was made for.
    pub fn sharing(shared: &Shared, limits: Limits) -> Result<Self> {
        if shared.stack != limits.stack {
            wasmtime::bail!("an engine for a {} B stack, not {} B", shared.stack, limits.stack);
        }
        let mut kio = Kio::with(shared.engine.clone(), shared.ticker.clone(), limits, shared.cached);
        kio.cases = shared.cases.clone();
        Ok(kio)
    }

    /// Test only: a runner whose engine takes the runtime's native code from the binary
    /// (`cached`) or compiles everything from source, on one thread or in parallel.
    #[cfg(feature = "test-hooks")]
    pub fn new_with_engine(limits: Limits, cached: bool, parallel: bool) -> Result<Self> {
        let mut config = config::compile_config();
        set_stack(&mut config, limits.stack);
        config.parallel_compilation(parallel);
        let (engine, cached) = if cached {
            crate::runtime_cache::engine(config, false)?
        } else {
            (Engine::new(&config)?, false)
        };
        let ticker = Arc::new(Ticker(spawn_ticker(&engine)));
        Ok(Kio::with(engine, ticker, limits, cached))
    }

    fn with(engine: Engine, ticker: Arc<Ticker>, limits: Limits, runtime_cached: bool) -> Self {
        Kio {
            engine,
            runtime_cached,
            limits,
            _ticker: ticker,
            audit: None,
            deps: vec![],
            kvs: vec![],
            sources: Sources::default(),
            calls: 0,
            peak_memory: 0,
            used: None,
            entry: "main".into(),
            profiling: false,
            profile: None,
            case: None,
            cases: CaseCache::default(),
            keep: false,
            contracts: true,
            tool: None,
            given: Given::default(),
            #[cfg(feature = "test-hooks")]
            hidden: None,
            #[cfg(feature = "test-hooks")]
            fail_writes: false,
            #[cfg(feature = "test-hooks")]
            link_fallback: false,
        }
    }

    /// Keep `main`'s compiled program on the shared engine (`Kio::sharing`) and reuse it while
    /// the files are the same (H59: a `kio mcp` tool compiled once). Each run still gets its own
    /// store and instance, and compiling is never charged to a run.
    pub fn keep_compiled(&mut self) {
        self.keep = true;
    }

    /// Whether the next runs check every contract clause (the default: `kio test`, `kio review`,
    /// the differential harness) or erase them all (`kio run`, `kio mcp`; C30, language.md
    /// "Contracts"). A violation stops a checked run as a runtime error at the clause.
    pub fn contracts(&mut self, on: bool) {
        self.contracts = on;
    }

    /// Name the runs' `kio mcp` tool on the audit start line (`"tool":NAME`, H59).
    pub fn tool(&mut self, name: &str) {
        self.tool = Some(name.to_string());
    }

    /// Where the runs' grants came from, for the audit start line (REL6).
    pub fn given(&mut self, given: Given) {
        self.given = given;
    }

    /// Compile the next runs with profiling hooks (`--fuel-profile`, P10): each run's fuel per
    /// function and built-in, which `take_profile` returns. The run's result and its fuel are
    /// those of the same run unprofiled.
    pub fn fuel_profile(&mut self) {
        self.profiling = true;
    }

    /// The last profiled run's profile, in fuel, once its grants were bound.
    pub fn take_profile(&mut self) -> Option<lang::profile::Profile> {
        self.profile.take()
    }

    /// Write the audit log (H8) of the next run to `out`: a header, one line per host call, a
    /// trailer. `dir_paths` gives the `(name, path)` of each `Dir` grant for the header, since a
    /// handle does not know its path. Sizes only, never contents.
    pub fn audit(&mut self, out: impl Write + Send + 'static, dir_paths: DirPaths) {
        self.audit = Some((Box::new(out), dir_paths));
    }

    /// The dependencies loaded through `kio.deps` (PK1), for the audit log's header.
    pub fn deps(&mut self, deps: Vec<Dep>) {
        self.deps = deps;
    }

    /// Grant `kvs` by name to the next run, with the other grants `run_*` is given.
    pub fn grant_kvs(&mut self, kvs: KvGrants) {
        self.kvs = kvs;
    }

    /// Grant `sources`' `Rng`s, `Clock`s and `Log`s by name to the next run.
    pub fn grant_sources(&mut self, sources: Sources) {
        self.sources = sources;
    }

    /// Test only: pretend the authority report lacks `cap.method`, so the call is "unexpected".
    #[cfg(feature = "test-hooks")]
    pub fn hide_from_report(&mut self, cap: &str, method: &str) {
        self.hidden = Some((cap.into(), method.into()));
    }

    /// Test only: make every `Dir.create` and `write` fail after the file is created.
    #[cfg(feature = "test-hooks")]
    pub fn fail_writes(&mut self) {
        self.fail_writes = true;
    }

    /// Test only: make `Dir.create` link and unlink, as on a filesystem without an exclusive
    /// rename (H65).
    #[cfg(feature = "test-hooks")]
    pub fn link_fallback(&mut self) {
        self.link_fallback = true;
    }

    /// Test and profiling only: the component `files` lower to, and its native code (an ELF image
    /// with symbols) as this runner compiles it. Never loaded back.
    #[cfg(feature = "test-hooks")]
    pub fn wasm_and_native(&self, files: &[(String, String)]) -> Result<(Vec<u8>, Vec<u8>)> {
        let Ok(lowered) = lower(files, "main", &self.limits, false, self.contracts, |_| {})? else {
            wasmtime::bail!("the program does not check");
        };
        let native = self.engine.precompile_component(&lowered.wasm.component)?;
        Ok((lowered.wasm.component, native))
    }

    /// Whether this runner's engine takes the runtime's native code from the binary
    /// (runtime_cache.rs); otherwise it compiles the runtime with each program.
    pub fn runtime_cache_served(&self) -> bool {
        self.runtime_cached
    }

    /// Lookups of the runtime's embedded native code so far, `(hits, misses)`, over every
    /// engine of this process (`--json`'s `runtime_cache`).
    pub fn runtime_cache_stats() -> (u64, u64) {
        crate::runtime_cache::stats()
    }

    /// The message for a run that hit one of its limits, or `None` for any other error.
    pub fn explain(&self, e: &wasmtime::Error) -> Option<String> {
        crate::explain(e)
    }

    /// Parse and check `source` in the host: the report lines, or the diagnostics.
    pub fn check(&mut self, source: &str) -> Result<std::result::Result<Report, Vec<Diag>>> {
        self.check_files(&[single(source)])
    }

    /// Like `check` for `(name, source)` files, root first; see `lang::check_files`.
    pub fn check_files(&mut self, files: &[(String, String)]) -> Result<std::result::Result<Report, Vec<Diag>>> {
        Ok(crate::check_files(files))
    }

    /// The most linear memory the last run asked for, in bytes.
    pub fn peak_memory(&self) -> usize {
        self.peak_memory
    }

    /// Capability imports the last run called.
    pub fn import_calls(&self) -> u32 {
        self.calls
    }

    /// What the last run used (`kio run --json`), or `None` if its grants did not bind.
    pub fn used(&self) -> Option<Used> {
        self.used
    }

    /// Check and compile `source`, then run `main` with `dirs` granted by name.
    pub fn run(&mut self, source: &str, dirs: Vec<(String, RealDir)>) -> Result<RunResult> {
        self.run_with(source, dirs, vec![])
    }

    /// Like `run`, with `https` granted by name too.
    pub fn run_with(
        &mut self,
        source: &str,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        self.run_inner(&[single(source)], dirs, https, |_| Ok(Handles::default()), |_| {})
    }

    /// Like `run_with` for `(name, source)` files, root first, each name the path the file was
    /// read from (a module's beside the root's). Refused (`Refused`) as `kio run` refuses them:
    /// a writable dir any of the files is reached through (the program could rewrite itself for
    /// the next run), and a `:ro` dir the program can write. Each name is a path, looked at now:
    /// to refuse files changed since they were read, read them with `read_source` and check
    /// `changed_refusal` first, as `kio run` does.
    pub fn run_files(
        &mut self,
        files: &[(String, String)],
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        self.run_entry(files, "main", dirs, https)
    }

    /// Like `run_files` for the test function `test` (its key, `t` or `web::t`), compiled as the
    /// program's `main`: its parameters are bound as `main`'s, and its own authority report line
    /// is what the report check and the `:ro` refusal read. `files` need no `main`.
    pub fn run_test(
        &mut self,
        files: &[(String, String)],
        test: &str,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        self.run_entry(files, test, dirs, https)
    }

    /// Like `run_test` for a property `test` on one case: the test is called with `case`'s values
    /// by an entry built in IR (`lang::prop::case_entry`), which takes the test's capabilities
    /// as `main` does.
    pub fn run_case(
        &mut self,
        files: &[(String, String)],
        test: &str,
        case: &lang::prop::Case,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        self.case = Some((case.clone(), false));
        let r = self.run_entry(files, test, dirs, https);
        self.case = None;
        r
    }

    /// Test only: `run_case` in the interpreter, the oracle, with the same grants, refusals,
    /// report check, quotas and deadline; fuel, memory and stack apply only to compiled code.
    #[cfg(feature = "test-hooks")]
    pub fn interpret_case(
        &mut self,
        files: &[(String, String)],
        test: &str,
        case: &lang::prop::Case,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        self.case = Some((case.clone(), true));
        let r = self.run_entry(files, test, dirs, https);
        self.case = None;
        r
    }

    fn run_entry(
        &mut self,
        files: &[(String, String)],
        entry: &str,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
    ) -> Result<RunResult> {
        let paths = self.audit.as_ref().map_or(&[][..], |(_, p)| p.as_slice());
        let mut granted = Vec::new();
        for (name, dir) in &dirs {
            let path = paths
                .iter()
                .find(|(n, _)| n == name)
                .map_or(String::new(), |(_, p)| p.clone());
            granted.push((name.clone(), path, dir_id(dir)?));
        }
        let ro = &self.sources.read_only_dirs;
        let report = || entry_report(files, entry).unwrap_or_default();
        let why = source_refusal(&source_places(files).0, &granted, ro)
            .or_else(|| (!ro.is_empty()).then(|| read_only_refusal(&report(), ro)).flatten());
        if let Some(why) = why {
            return Err(wasmtime::Error::msg(Refused(why)));
        }
        self.entry = entry.into();
        let r = self.run_inner(files, dirs, https, |_| Ok(Handles::default()), |_| {});
        self.entry = "main".into();
        r
    }

    /// Run `main(req: Incoming, res: Outgoing, ..)` for one request, with `dirs` granted by name.
    /// Returns the outcome and the first response `main` sent, if any.
    pub fn run_web(
        &mut self,
        source: &str,
        dirs: Vec<(String, RealDir)>,
        request: Request,
    ) -> Result<(RunResult, Option<Response>)> {
        let (r, sent) = self.run_request(source, dirs, request);
        Ok((r?, sent))
    }

    /// `run_web`, keeping the response when the run stopped (`Err`): what the client would get,
    /// sent by `main` or by the host (H75: a 503 for a spool it refused).
    pub fn run_request(
        &mut self,
        source: &str,
        dirs: Vec<(String, RealDir)>,
        request: Request,
    ) -> (Result<RunResult>, Option<Response>) {
        let (deliver, mut response) = tokio::sync::oneshot::channel();
        let mut slot = None;
        let r = self.run_inner(
            &[single(source)],
            dirs,
            vec![],
            |s| {
                let (sent, handles) = web_grants(s, request, deliver, ("req", "res"))?;
                slot = Some(sent);
                Ok(handles)
            },
            |_| {},
        );
        // H75: a response begun and not ended is sent when `main` returned a value or `Ok`.
        if let Some(slot) = slot {
            finish_response(&slot, matches!(&r, Ok(Ok(o)) if !o.failed));
        }
        (r, response.try_recv().ok())
    }

    /// Run `main(m: WsMessage, w: WsSend, ..)` for one event, with the two named `names` and
    /// `dirs` granted by name; `closed` makes every send `closed`. Returns the outcome and the
    /// frames `main` sent.
    pub fn run_ws(
        &mut self,
        source: &str,
        dirs: Vec<(String, RealDir)>,
        event: WsEvent,
        closed: bool,
        names: &(String, String),
    ) -> Result<(RunResult, Vec<WsFrame>)> {
        let mut sends = None;
        let r = self.run_inner(
            &[single(source)],
            dirs,
            vec![],
            |s| {
                let (out, handles) = ws_grants(s, event, closed, names)?;
                sends = Some(out);
                Ok(handles)
            },
            |_| {},
        )?;
        let frames = sends.map_or(vec![], |s| {
            std::mem::take(&mut s.lock().unwrap_or_else(PoisonError::into_inner).frames)
        });
        Ok((r, frames))
    }

    /// Test only: like `run_with`, with the lowered program changed by `edit` before it is
    /// compiled, to stand in for a codegen bug or a hostile module.
    #[cfg(feature = "test-hooks")]
    pub fn run_edited(
        &mut self,
        source: &str,
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
        edit: impl FnOnce(&mut lang::ir::Module) + Send,
    ) -> Result<RunResult> {
        self.run_inner(&[single(source)], dirs, https, |_| Ok(Handles::default()), edit)
    }

    /// Check, compile and run on a thread with `RUN_STACK`, so the caller's stack does not matter.
    fn run_inner(
        &mut self,
        files: &[(String, String)],
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
        handles: impl FnOnce(&mut State) -> Result<Handles> + Send,
        edit: impl FnOnce(&mut lang::ir::Module) + Send,
    ) -> Result<RunResult> {
        on_run_stack(|| self.run_here(files, dirs, https, handles, edit))
    }

    fn run_here(
        &mut self,
        files: &[(String, String)],
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
        handles: impl FnOnce(&mut State) -> Result<Handles>,
        edit: impl FnOnce(&mut lang::ir::Module),
    ) -> Result<RunResult> {
        self.used = None;
        let case = match self.case.clone() {
            #[cfg(feature = "test-hooks")]
            Some((case, true)) => return self.interpret_here(files, dirs, https, &case),
            Some((case, _)) => Some(case),
            None => None,
        };
        // Compiled before the store exists, so compiling is not charged to the run.
        let checked = match case {
            None if self.keep => self.kept_program(files, false, edit)?,
            None => compile(
                &self.engine,
                files,
                &self.entry,
                &self.limits,
                self.profiling,
                self.contracts,
                edit,
            )?
            .map(Arc::new),
            // A property's case reads its values from a `Value` only the host grants.
            Some(case) => {
                let text = ValueText::case_input(lang::prop::encode(&case.values()));
                self.sources.values.push((lang::prop::CASE_INPUT.into(), text));
                self.kept_program(files, true, edit)?
            }
        };
        // `init` first (L36), in its own store and instance; `main` gets its value.
        let init = match &checked {
            Ok(program) if program.init => {
                let copies = (dirs.iter())
                    .map(|(n, d)| Ok((n.clone(), d.try_clone()?)))
                    .collect::<Result<Vec<_>>>()?;
                let run = self.run_init(files, copies, https.clone(), None, self.audit.is_some())?;
                if let (Ok(text), true) = (&run.value, takes_value(program)) {
                    let value = ValueText::case_input(text.clone());
                    self.sources.values.push((lang::prop::CASE_INPUT.into(), value));
                }
                Some(run)
            }
            _ => None,
        };
        let start = std::time::Instant::now();
        let mut bound_ok = false;
        let mut store = new_store(&self.engine, &self.limits)?;
        store.data_mut().tool = self.tool.clone();
        store.data_mut().given = self.given.clone();
        store.data_mut().contracts = self.contracts;
        #[cfg(feature = "test-hooks")]
        {
            store.data_mut().fail_writes = self.fail_writes;
            store.data_mut().link_fallback = self.link_fallback;
        }
        let handles = handles(store.data_mut())?;
        let (kvs, sources) = (std::mem::take(&mut self.kvs), std::mem::take(&mut self.sources));
        let bound = push_grants(store.data_mut(), dirs, https, handles, kvs, sources, None)?;
        if let Some((out, paths)) = self.audit.take() {
            let init = init.as_ref().map(|i| &i.audit);
            start_audit(
                store.data_mut(),
                out,
                &paths,
                &self.limits,
                files,
                &self.deps,
                &bound,
                init,
            )?;
        }
        // `main` does not run: the audit log ends with `init`'s trailer.
        if let Some(InitRun { value: Err(why), .. }) = init {
            return Err(wasmtime::Error::new(InitFailed(why)));
        }
        let result = match &checked {
            Err(diags) => Ok(Err(diags.clone())),
            Ok(program) => {
                #[cfg_attr(not(feature = "test-hooks"), allow(unused_mut))]
                let mut allowed = program.allowed.clone();
                #[cfg(feature = "test-hooks")]
                if let Some(h) = &self.hidden {
                    allowed.remove(h);
                }
                store.data_mut().allowed = allowed;
                if self.profiling {
                    let mut p = lang::profile::Profile::default();
                    program.profile.iter().for_each(|n| _ = p.row(n));
                    store.data_mut().profile = Some(p);
                }
                match instantiate(&mut store, program, &bound) {
                    Ok(Err(diags)) => Ok(Err(diags)),
                    Ok(Ok((world, grants))) => {
                        bound_ok = true;
                        call(&mut store, &world, &grants, program, &self.limits)
                    }
                    // Instantiation runs guest code too: fuel or memory can run out there.
                    Err(e) => {
                        bound_ok = true;
                        match limit_message(store.data(), &self.limits, &e) {
                            Some(msg) => Err(e.context(Stopped(msg))),
                            None => Err(e),
                        }
                    }
                }
            }
        };
        self.calls = store.data().calls;
        self.peak_memory = store.data().peak_memory;
        let outcome = match &result {
            Ok(Ok(o)) if !o.failed => "ok",
            Ok(Ok(_)) => "failed",
            _ => "error",
        };
        let fuel_used = self.limits.fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        let left = store.get_fuel().unwrap_or(0);
        self.profile = store.data_mut().profile.take().filter(|_| bound_ok).map(|mut p| {
            p.finish(u64::MAX - left);
            p
        });
        self.used = bound_ok.then(|| Used {
            fuel: fuel_used,
            calls: self.calls,
            io: store.data().io,
            peak_memory: self.peak_memory,
            ms: start.elapsed().as_secs_f64() * 1000.0,
        });
        end_audit(store.data_mut(), fuel_used, outcome)?;
        result
    }
}

impl Kio {
    /// Runs `init` (L36) of `files` once: compiled on this runner's engine, in its own store and
    /// instance, under `kio run`'s default limits whatever this runner's are (with its stack,
    /// which its engine has), with `dirs`, `https` and this runner's other grants, which stay for
    /// `main`. `req` numbers its grants as `push_grants` does. With an audit log, its lines are
    /// tagged `"req":0` and kept for the start line to precede (H58).
    pub(crate) fn run_init(
        &mut self,
        files: &[(String, String)],
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
        req: Option<u64>,
        audit: bool,
    ) -> Result<InitRun> {
        let limits = Limits {
            stack: self.limits.stack,
            ..Limits::default()
        };
        let program = match compile(&self.engine, files, "init", &limits, false, self.contracts, |_| {})? {
            Ok(p) => p,
            Err(d) => wasmtime::bail!("init does not check: {}", d[0].message),
        };
        let start = std::time::Instant::now();
        let mut store = new_store(&self.engine, &limits)?;
        let (kvs, sources) = (self.kvs.clone(), self.sources.clone());
        let bound = push_grants(store.data_mut(), dirs, https, Handles::default(), kvs, sources, req)?;
        let lines = Buffer::default();
        if audit {
            let out: SharedLog = Arc::new(Mutex::new(Box::new(lines.clone())));
            let tag = r#""req":0,"#.to_string();
            store.data_mut().audit = Some(Audit { out, seq: 0, tag });
        }
        store.data_mut().allowed = program.allowed.clone();
        let result = match instantiate(&mut store, &program, &bound)? {
            Ok((world, grants)) => call(&mut store, &world, &grants, &program, &limits),
            Err(diags) => Ok(Err(diags)),
        };
        let (value, outcome) = match result {
            Ok(Ok(o)) if o.failed => (Err(o.value), "failed"),
            Ok(Ok(o)) => match init_value(&program, &o.value) {
                Ok(v) => (Ok(v), "ok"),
                Err(why) => (Err(why), "error"),
            },
            Ok(Err(diags)) => {
                let why: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
                (Err(why.join("; ")), "error")
            }
            Err(e) => match crate::explain(&e) {
                Some(msg) => (Err(init_limit(&msg)), "error"),
                None => return Err(e),
            },
        };
        let fuel = limits.fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        let audit = init_trailer(store.data_mut(), fuel, start, value.as_ref(), outcome, &lines)?;
        Ok(InitRun { value, audit })
    }

    /// The program of `self.entry`, with `lang::prop::data_entry` for a property's `case`,
    /// compiled on the first run and taken from `self.cases` after. Diagnostics and errors are
    /// not kept.
    fn kept_program(
        &mut self,
        files: &[(String, String)],
        case: bool,
        edit: impl FnOnce(&mut lang::ir::Module),
    ) -> Result<std::result::Result<Arc<Program>, Vec<Diag>>> {
        let key: CaseKey = (
            files.to_vec(),
            self.entry.clone(),
            self.profiling,
            self.limits.memory,
            case,
            self.contracts,
        );
        let slot = {
            let mut cases = self.cases.lock().unwrap_or_else(PoisonError::into_inner);
            match cases.iter().find(|(k, _)| *k == key) {
                Some((_, slot)) => slot.clone(),
                None => {
                    if cases.len() == CASE_PROGRAMS {
                        cases.remove(0);
                    }
                    cases.push((key, Arc::default()));
                    cases.last().expect("just pushed").1.clone()
                }
            }
        };
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(program) = &*slot {
            return Ok(Ok(program.clone()));
        }
        let edit = |m: &mut lang::ir::Module| {
            if case {
                lang::prop::data_entry(m);
                #[cfg(feature = "test-hooks")]
                skew_case(m);
            }
            edit(m)
        };
        let checked = compile(
            &self.engine,
            files,
            &self.entry,
            &self.limits,
            self.profiling,
            self.contracts,
            edit,
        )?
        .map(Arc::new);
        if let Ok(program) = &checked {
            *slot = Some(program.clone());
        }
        Ok(checked)
    }
}

#[cfg(feature = "test-hooks")]
impl Kio {
    /// `run_here` for a property case in the interpreter (`interpret_case`).
    fn interpret_here(
        &mut self,
        files: &[(String, String)],
        dirs: Vec<(String, RealDir)>,
        https: Vec<(String, Origin)>,
        case: &lang::prop::Case,
    ) -> Result<RunResult> {
        let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
        let caps = lang::CapTable::v0();
        let program = match lang::check_files_for_tests(&pairs, &caps) {
            Ok(p) => p,
            Err(diags) => return Ok(Err(diags.into_iter().map(Diag::from).collect())),
        };
        if !program.tests().iter().any(|t| t.name == self.entry) {
            wasmtime::bail!("no test `{}`", self.entry);
        }
        let report = lang::entry_report(&program, &self.entry);
        let mut module = lang::lower::lower_entry(&program, &caps, &self.entry);
        lang::prop::case_entry(&mut module, &case.values());
        let start = std::time::Instant::now();
        let mut s = State::limited(&self.limits);
        s.contracts = self.contracts;
        let (kvs, sources) = (std::mem::take(&mut self.kvs), std::mem::take(&mut self.sources));
        let bound = push_grants(&mut s, dirs, https, Handles::default(), kvs, sources, None)?;
        if let Some((out, paths)) = self.audit.take() {
            start_audit(&mut s, out, &paths, &self.limits, files, &self.deps, &bound, None)?;
        }
        s.allowed = main_calls(&report);
        let mut bound_ok = false;
        let result = match grants::bind(&grants::main_params(&module), &vec![], false, &named(&bound)) {
            Err(diags) => Ok(Err(diags.into_iter().map(Diag::from).collect())),
            Ok(_) => {
                bound_ok = true;
                let r = crate::interp::interpret(&mut s, &bound, |c| lang::eval::run_module(&module, c));
                match (r, state_limit(&s, &self.limits)) {
                    (Err(_), Some(msg)) => Err(wasmtime::Error::msg(Stopped(msg))),
                    (Err(e), None) => Ok(Err(vec![Diag {
                        sides: e.sides.map(|s| *s),
                        call_site: e.call_site,
                        ..Diag::from(lang::Diag {
                            span: e.span,
                            msg: e.msg,
                            hint: None,
                        })
                    }])),
                    (Ok(v), _) => {
                        // Shown as compiled code shows it: a failed test's error alone.
                        let failed = matches!(&v, lang::Value::Enum(lang::ir::EnumRef::Result, 1, _));
                        let shown = match &v {
                            lang::Value::Enum(lang::ir::EnumRef::Result, 1, payload) => &payload[0],
                            v => v,
                        };
                        let value = match shown {
                            lang::Value::Str(s) => s.to_string(),
                            v => lang::eval::debug(&module, v),
                        };
                        Ok(Ok(Outcome {
                            report: Report {
                                lines: report.lines().map(String::from).collect(),
                            },
                            value,
                            failed,
                        }))
                    }
                }
            }
        };
        self.calls = s.calls;
        self.peak_memory = 0;
        self.used = bound_ok.then(|| Used {
            fuel: 0,
            calls: s.calls,
            io: s.io,
            peak_memory: 0,
            ms: start.elapsed().as_secs_f64() * 1000.0,
        });
        let outcome = match &result {
            Ok(Ok(o)) if !o.failed => "ok",
            Ok(Ok(_)) => "failed",
            _ => "error",
        };
        end_audit(&mut s, 0, outcome)?;
        result
    }
}

/// Test only: with `KIO_TEST_SKEW_CASE` set, a compiled property case's entry no longer calls
/// the test, so it passes whatever the interpreter finds: a disagreement `kio test` must catch.
#[cfg(feature = "test-hooks")]
fn skew_case(m: &mut lang::ir::Module) {
    if std::env::var_os("KIO_TEST_SKEW_CASE").is_some() {
        let main = m.main.0 as usize;
        m.funcs[main].body = lang::ir::Block {
            stmts: vec![],
            tail: None,
        };
    }
}

/// Serves one program: it is checked and compiled once, and every request or WebSocket event
/// gets a fresh instance from the pooling allocator (web decisions 3-5, 9). `Send + Sync`, so
/// threads may share `handle`; call it on threads with `RUN_STACK` (`listen` does).
pub struct Server {
    engine: Engine,
    program: Program,
    limits: Limits,
    _ticker: Ticker,
    /// Shared by every request.
    kvs: KvGrants,
    /// `Rng`, `Clock` and `Log` grants; every request gets fresh handles (a seeded `Rng`'s
    /// stream and a `Log` line's prefix carry the request number).
    sources: Sources,
    /// `Http` grants; every request gets its own, with its own DNS answer (H19).
    https: Vec<(String, Origin)>,
    /// `main`'s `WsMessage` and `WsSend` parameter names, for a WebSocket server.
    ws: Option<(String, String)>,
    /// `main`'s `Incoming` and `Outgoing` parameter names, for an HTTP server.
    http: (String, String),
    /// The audit log every request writes to, if any, and how many runs have been numbered
    /// (requests and WebSocket events, from 1).
    audit: Option<SharedLog>,
    requests: AtomicU64,
    /// The directories the program's files are reached through (`source_places`): a writable
    /// `Dir` grant of one is refused.
    places: Vec<(FileId, String)>,
    /// The dependencies the audit log's header names (PK1).
    deps: Vec<Dep>,
    /// The audit log's start line until `init` has run (L36): its grants, `(name, kind, target)`.
    header: Option<Vec<(String, &'static str, Option<String>)>>,
    /// Whether `start` ran `init`, or there is none.
    started: bool,
    /// Where the grants came from, for the audit start line (REL6).
    given: Given,
}

/// Requests `--listen` runs at once by default (`ListenLimits::workers`): two per core.
pub fn default_workers() -> usize {
    2 * std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Component instances the pool holds at once, at least one per worker, so a request with a
/// worker is never refused for want of an instance.
fn pool_instances() -> u32 {
    u32::try_from(default_workers()).unwrap_or(u32::MAX).max(64)
}

/// The engine a `Server` runs requests on: a pooling allocator whose limits are the component's
/// own counts (`needs`, from `pool_needs`) times the instances the pool holds, each memory at most
/// `limits.memory`. `initial` is the program's initial memory in bytes.
///
/// A request gets a fresh instance in a pool slot an earlier request used, and must see nothing
/// that request wrote (C17). What Wasmtime 50 documents and does when an instance is dropped:
/// - Linear memory: on Linux the first `linear_memory_keep_resident` bytes are set back to the
///   data image (zero elsewhere) with `memset`, the rest is reset with `madvise`, which also
///   restores it ("By default Wasmtime will use `madvise` to reset the entire contents of linear
///   memory back to zero ... This option can be used to use `memset` instead"). Other hosts
///   (macOS) ignore the option and map fresh zero pages over the whole slot (`cow.rs`,
///   `reset_with_anon_memory`). We keep the initial memory resident: a small request's heap fits
///   it (runtime `heap::CHUNK`, the runtime's `--initial-heap`).
/// - Tables: the first `table_keep_resident` bytes are zeroed with `memset` on every host, the
///   rest decommitted. A table is a few hundred bytes; keeping it saves an `mmap` per request.
/// - `pagemap_scan` (reset only the pages the kernel reports written) stays off, its default.
///   It trusts the kernel's `PAGE_IS_WRITTEN`, whose meaning changed: from Linux 7.3 it is set
///   only in userfaultfd write-protected ranges, so the scan reports nothing and the next
///   instance reads the previous one's memory (wasmtime#15395, open; C28's review). An earlier
///   Wasmtime also missed swapped-out pages. Do not turn it on without a reset check that does
///   not depend on the kernel's answer.
/// - `memory_protection_keys` stays off, its default, so every slot keeps its guard region.
/// - `async_stack_zeroing` concerns stacks of `call_async`, which kio does not use: compiled
///   code runs on the calling thread's stack.
fn pool_engine(limits: &Limits, needs: (u32, u32, u32), initial: usize) -> Result<Engine> {
    let (core, memories, tables) = needs;
    let n = pool_instances();
    let mut pool = PoolingAllocationConfig::new();
    pool.total_component_instances(n)
        .max_core_instances_per_component(core)
        .total_core_instances(core.saturating_mul(n))
        .max_memories_per_component(memories)
        .total_memories(memories.saturating_mul(n))
        .max_tables_per_component(tables)
        .total_tables(tables.saturating_mul(n))
        .max_memory_size(limits.memory)
        .linear_memory_keep_resident(initial)
        .table_keep_resident(1 << 20);
    let mut config = config::compile_config();
    set_stack(&mut config, limits.stack);
    config.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    // One thread compiles: a parallel compile's peak memory stays resident on macOS while the
    // server idles (W13d): 28 MB idle RSS against 48 MB, for startup in about 160 ms, not 30.
    config.parallel_compilation(false);
    Ok(crate::runtime_cache::engine(config, false)?.0)
}

impl Server {
    /// Test only: the engine `new` makes for a program of one core instance, memory and table
    /// whose initial memory is `initial` bytes, so a test can check what a reused slot holds.
    #[cfg(feature = "test-hooks")]
    pub fn pool_engine_for_test(limits: &Limits, initial: usize) -> Result<Engine> {
        pool_engine(limits, (1, 1, 1), initial)
    }

    /// Check and compile `files` (root first) once, or return the diagnostics. Every request
    /// runs under `limits`; the pool reserves address space for `limits.memory` per memory,
    /// but touches only what the program uses.
    pub fn new(files: Vec<(String, String)>, limits: Limits) -> Result<std::result::Result<Self, Vec<Diag>>> {
        // A server serves production: contracts are erased, as under `kio run` (H73 may switch).
        let lowered = match lower(&files, "main", &limits, false, false, |_| {})? {
            Ok(l) => l,
            Err(diags) => return Ok(Err(diags)),
        };
        let needs = pool_needs(&lowered.wasm.component)?;
        let engine = pool_engine(&limits, needs, lowered.wasm.memory)?;
        let program = link(&engine, &files, lowered)?;
        let param = |ty: &str| {
            (program.params.iter())
                .find(|(_, t, _)| t == ty)
                .map(|(n, _, _)| n.clone())
        };
        let ws = param("WsMessage").zip(param("WsSend"));
        let http = (
            param("Incoming").unwrap_or("req".into()),
            param("Outgoing").unwrap_or("res".into()),
        );
        let ticker = Ticker(spawn_ticker(&engine));
        Ok(Ok(Server {
            engine,
            program,
            limits,
            _ticker: ticker,
            kvs: vec![],
            sources: Sources::default(),
            https: vec![],
            ws,
            http,
            audit: None,
            requests: AtomicU64::new(0),
            places: source_places(&files).0,
            deps: vec![],
            header: None,
            started: false,
            given: Given::default(),
        }))
    }

    /// Where the grants came from, for the audit start line (REL6); before `audit`.
    pub fn given(&mut self, given: Given) {
        self.given = given;
    }

    /// Write one audit log (H8) for the server to `out`: the header now, then each request's calls
    /// and trailer, every line starting with the request's number (`"req":N`, from 1), then a
    /// WebSocket event's connection (`"conn":N`) or an HTTP request's client address
    /// (`"peer":"::1"`, H64). Grant the `Kv` stores first: the header lists them. `dir_paths`
    /// gives each `Dir` grant's path.
    pub fn audit(&mut self, out: impl Write + Send + 'static, dir_paths: DirPaths) -> std::io::Result<()> {
        let ro = &self.sources.read_only_dirs;
        let shown = |n: &String, p: String| if ro.contains(n) { format!("{p}:ro") } else { p };
        let grants = self.grant_list(dir_paths.into_iter().map(|(n, p)| (n.clone(), Some(shown(&n, p)))));
        let out: SharedLog = Arc::new(Mutex::new(Box::new(out)));
        // With `init`, the start line holds its value's hash: written once it has run (`start`).
        if self.program.init {
            self.header = Some(grants);
        } else {
            write_line(
                &out,
                &audit_header(
                    &self.program.files,
                    &self.deps,
                    &self.limits,
                    &grants,
                    None,
                    false,
                    &self.given,
                ),
            )?;
        }
        self.audit = Some(out);
        Ok(())
    }

    /// Runs `init` (L36, H58), if the program has one, once, before any request: in its own
    /// instance on an engine of its own, under `kio run`'s default limits (not the requests'),
    /// with `dirs` and every other grant, its calls in the audit log as `"req":0`. Its value
    /// reaches every request; `Err` (`InitFailed`'s text) if it failed, and nothing may be
    /// served. Call before serving, once the grants and the audit log are given; again, it
    /// does nothing.
    pub fn start(&mut self, dirs: &[(String, RealDir)]) -> std::result::Result<(), String> {
        if self.started || !self.program.init {
            self.started = true;
            return Ok(());
        }
        let cannot = |e: wasmtime::Error| format!("init: cannot run: {e:#}");
        let mut k = Kio::new(Limits {
            stack: self.limits.stack,
            ..Limits::default()
        })
        .map_err(cannot)?;
        k.kvs = self.kvs.clone();
        k.sources = self.sources.clone();
        let copies = (dirs.iter())
            .map(|(n, d)| Ok((n.clone(), d.try_clone()?)))
            .collect::<Result<Vec<_>>>()
            .map_err(cannot)?;
        let files = self.program.files.clone();
        let audit = self.audit.is_some();
        let run = on_run_stack(|| k.run_init(&files, copies, self.https.clone(), Some(0), audit)).map_err(cannot)?;
        if let (Some(out), Some(grants)) = (&self.audit, self.header.take()) {
            let given = &self.given;
            let header = audit_header(
                &files,
                &self.deps,
                &self.limits,
                &grants,
                Some(&run.audit),
                false,
                given,
            );
            let written = write_line(out, &header).and_then(|()| {
                let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
                out.write_all(&run.audit.lines)?;
                out.flush()
            });
            written.map_err(|e| format!("audit: cannot write the log: {e}"))?;
        }
        let text = run.value.map_err(|why| InitFailed(why).to_string())?;
        if takes_value(&self.program) {
            let value = ValueText::case_input(text);
            self.sources.values.push((lang::prop::CASE_INPUT.into(), value));
        }
        self.started = true;
        Ok(())
    }

    /// Bind every grant, with `dirs` named, to `main`'s parameters as each request will, so
    /// `--listen` refuses a grant `main` does not take before it binds an address (H21).
    pub fn check_grants(&self, dirs: &[String]) -> std::result::Result<(), Vec<Diag>> {
        let grants = self.grant_list(dirs.iter().map(|n| (n.clone(), None)));
        let named: Vec<(String, &str)> = grants.into_iter().map(|(n, k, _)| (n, k)).collect();
        // `init`'s value is granted by `start`.
        let mut params = self.program.params.clone();
        params.retain(|(n, _, _)| n != lang::prop::CASE_INPUT);
        match grants::bind(&params, &self.program.also, self.program.init, &named) {
            Ok(_) => Ok(()),
            Err(diags) => Err(diags.into_iter().map(Diag::from).collect()),
        }
    }

    /// `(name, kind, target)` of every grant a request gets, `dirs` first, in the order the
    /// audit header lists them.
    fn grant_list(
        &self,
        dirs: impl Iterator<Item = (String, Option<String>)>,
    ) -> Vec<(String, &'static str, Option<String>)> {
        let mut grants: Vec<(String, &'static str, Option<String>)> = Vec::new();
        grants.extend(dirs.map(|(n, p)| (n, "Dir", p)));
        let handles = match &self.ws {
            Some((m, w)) => [(m, "WsMessage"), (w, "WsSend")],
            None => [(&self.http.0, "Incoming"), (&self.http.1, "Outgoing")],
        };
        grants.extend(handles.into_iter().map(|(n, k)| (n.clone(), k, None)));
        grants.extend(self.https.iter().map(|(n, o)| (n.clone(), "Http", Some(o.target()))));
        grants.extend(self.kvs.iter().map(|(n, s)| (n.clone(), "Kv", Some(s.label()))));
        let src = &self.sources;
        grants.extend(src.rngs.iter().map(|(n, r)| (n.clone(), "Rng", Some(r.label()))));
        grants.extend(src.clocks.iter().map(|(n, c)| (n.clone(), "Clock", Some(c.label()))));
        grants.extend(src.logs.iter().map(|(n, l)| (n.clone(), "Log", Some(l.label.clone()))));
        grants.extend(src.dbs.iter().map(|(n, d)| (n.clone(), "Db", Some(d.label()))));
        grants.extend(src.hmacs.iter().map(|(n, k)| (n.clone(), "Hmac", Some(k.label()))));
        grants.extend(src.secrets.iter().map(|(n, v)| (n.clone(), "Secret", Some(v.label()))));
        let values = src.values.iter().filter(|(n, _)| n != lang::prop::CASE_INPUT);
        grants.extend(values.map(|(n, v)| (n.clone(), "Value", Some(v.label()))));
        grants
    }

    /// Grant `kvs` by name to every request; all requests share each store. Panics after
    /// `audit`, whose header would then miss the stores.
    pub fn grant_kvs(&mut self, kvs: KvGrants) {
        assert!(
            self.audit.is_none(),
            "Server::grant_kvs after Server::audit: the audit header lists Kv grants"
        );
        self.kvs = kvs;
    }

    /// Grant `sources`' `Rng`s, `Clock`s and `Log`s by name to every request. Panics after
    /// `audit`, as `grant_kvs`.
    pub fn grant_sources(&mut self, sources: Sources) {
        assert!(
            self.audit.is_none(),
            "Server::grant_sources after Server::audit: the audit header lists the grants"
        );
        self.sources = sources;
    }

    /// Grant `https` by name to every request, each request its own handle (DNS pinned per
    /// request). Panics after `audit`, as `grant_kvs`.
    pub fn grant_https(&mut self, https: Vec<(String, Origin)>) {
        assert!(
            self.audit.is_none(),
            "Server::grant_https after Server::audit: the audit header lists the grants"
        );
        self.https = https;
    }

    /// The program's files, root first.
    /// The program's files where they were read (PK1): a dependency in `kio.deps`, and
    /// `kio.deps` itself, which `new`'s names beside the root do not show. A writable `Dir` grant
    /// holding one is refused, and the audit log's header names `deps`. Call before `audit`.
    pub fn sources_read(&mut self, paths: &[std::path::PathBuf], deps: Vec<Dep>) {
        self.places.extend(places_of(paths).0);
        self.deps = deps;
    }

    /// The largest request body a request may carry (`--body-mb`, H74), in bytes.
    pub fn body_limit(&self) -> usize {
        self.limits.body
    }

    /// The bytes every spooled body may hold at once (`Limits::spool`).
    pub fn spool_budget(&self) -> u64 {
        self.limits.spool
    }

    /// Set the spool budget to what `listen` can hold at once, before the audit header is written.
    pub fn set_spool_budget(&mut self, listen: &crate::listen::ListenLimits) {
        self.limits.spool = listen.spool_budget(self.limits.body);
    }

    pub fn files(&self) -> &[(String, String)] {
        &self.program.files
    }

    /// The authority report, as `kio check` prints it (`lang::shown_report`). Display only.
    pub fn shown_report(&self) -> &str {
        &self.program.shown
    }

    /// Run `main` on `request` in a fresh instance, with `dirs` granted by name, and return the
    /// response once `main` ends; see `handle_sending`. `Err` means no instance could be made
    /// (for example the pool is full).
    pub fn handle(&self, request: Request, dirs: Vec<(String, RealDir)>) -> std::result::Result<Response, String> {
        let (deliver, mut response) = tokio::sync::oneshot::channel();
        self.handle_sending(request, dirs, deliver)?;
        response.try_recv().map_err(|_| "the response was lost".into())
    }

    /// Run `main` on `request` as `handle` does, sending the response down `deliver` as soon as
    /// `main` sends it; `main` then runs on under the request's limits (H18). A program that
    /// traps before sending, or never sends, gets a 500 with an empty body when the run ends,
    /// and the cause on stderr. A trap after the send reaches only stderr and the audit log. A
    /// response begun and not ended (H75) is sent when `main` returns a value or `Ok`, dropped
    /// (the 500) when it fails.
    /// `Err` means no instance could be made, and nothing was sent.
    pub fn handle_sending(
        &self,
        request: Request,
        dirs: Vec<(String, RealDir)>,
        deliver: crate::Deliver,
    ) -> std::result::Result<(), String> {
        let mut sent = None;
        // H64: the client's address, on each of the request's audit lines.
        let tag = match request.peer.as_str() {
            "" => String::new(),
            p => format!(r#""peer":{},"#, crate::json(p)),
        };
        let end = end_fields(&request.method, &request.target);
        let result = self.run_fresh(dirs, tag, &end, |s| {
            let (slot, handles) = web_grants(s, request, deliver, (&self.http.0, &self.http.1))?;
            sent = Some(slot);
            Ok(handles)
        })?;
        // H75: a response begun and not ended goes out when `main` returned a value or `Ok`.
        let ok = matches!(&result, Ok(o) if !o.failed);
        let refused = sent
            .as_ref()
            .is_some_and(|s| s.lock().unwrap_or_else(PoisonError::into_inner).refused);
        let unsent = sent.and_then(|s| finish_response(&s, ok));
        match (result, unsent) {
            (Ok(_), None) => {}
            // The host answered 503 itself (a response spool refused); the cause says so.
            (Err(why), None) if refused => eprintln!("request failed: {}", crate::escape_line(&why)),
            (Err(why), None) => eprintln!(
                "request failed after its response was sent: {}",
                crate::escape_line(&why)
            ),
            (result, Some(deliver)) => {
                let why = result.err().unwrap_or("no response sent".into());
                eprintln!("request failed: {}", crate::escape_line(&why));
                let _ = deliver.send(Response::internal_error());
            }
        }
        Ok(())
    }

    /// The names of `main`'s `WsMessage` and `WsSend` parameters, if it takes both: the program
    /// is then a WebSocket server.
    pub fn ws_params(&self) -> Option<&(String, String)> {
        self.ws.as_ref()
    }

    /// Run `main` on one WebSocket event in a fresh instance, with `dirs` granted by name;
    /// `closed` makes every send `closed`. The frames to write, in order, or `None` if the run
    /// failed (a trap, a limit or `Err` from `main`; the cause goes to stderr). `Err` means no
    /// instance could be made.
    pub fn handle_ws(
        &self,
        event: WsEvent,
        closed: bool,
        dirs: Vec<(String, RealDir)>,
    ) -> std::result::Result<Option<Vec<WsFrame>>, String> {
        let names = self.ws.as_ref().ok_or("main takes no WsMessage")?;
        let mut sends = None;
        let conn = event.conn;
        let result = self.run_fresh(dirs, format!(r#""conn":{conn},"#), "", |s| {
            let (out, handles) = ws_grants(s, event, closed, names)?;
            sends = Some(out);
            Ok(handles)
        })?;
        let why = match result {
            Ok(o) if !o.failed => {
                let frames = sends.map_or(vec![], |s| {
                    std::mem::take(&mut s.lock().unwrap_or_else(PoisonError::into_inner).frames)
                });
                return Ok(Some(frames));
            }
            Ok(o) => format!("main returned Err: {}", o.value),
            Err(why) => why,
        };
        // `why` carries the program's text (an assert message, `main`'s `Err`): one escaped line (H30).
        eprintln!("websocket event failed: {}", crate::escape_line(&why));
        Ok(None)
    }

    /// Run `main` once in a fresh instance with `dirs`, the shared `Kv` stores and the handles
    /// `grant` adds; with an audit log, as the next request, with `tag` (`"conn":1,`,
    /// `"peer":"::1",`) after its number on each of its lines, and `end` (`,"key":value..`) at
    /// the end of its `end` line. The outcome, or why the run failed; `Err` means no instance
    /// could be made.
    fn run_fresh(
        &self,
        dirs: Vec<(String, RealDir)>,
        tag: String,
        end: &str,
        grant: impl FnOnce(&mut State) -> Result<Handles>,
    ) -> std::result::Result<std::result::Result<Outcome, String>, String> {
        let start = |e: wasmtime::Error| format!("cannot start instance: {e:#}");
        let mut granted = Vec::new();
        for (name, dir) in &dirs {
            let id = dir_id(dir).map_err(|e| format!("cannot start instance: {e}"))?;
            granted.push((name.clone(), String::new(), id));
        }
        let ro = &self.sources.read_only_dirs;
        if let Some(why) =
            source_refusal(&self.places, &granted, ro).or_else(|| read_only_refusal(&self.program.report, ro))
        {
            return Err(why);
        }
        let mut store = new_store(&self.engine, &self.limits).map_err(start)?;
        store.data_mut().allowed = self.program.allowed.clone();
        let handles = grant(store.data_mut()).map_err(start)?;
        // Numbered before its grants: a seeded `Rng`'s stream and a `Log` line's prefix carry the
        // number. A run whose instance cannot be made (the pool is full) takes a number the
        // audit log then lacks.
        let req = self.requests.fetch_add(1, Relaxed) + 1;
        let (mut kvs, mut sources) = (self.kvs.clone(), self.sources.clone());
        let (mut dirs, mut https) = (dirs, self.https.clone());
        // A grant only `init` takes (L36) is not placed in a request's handle table.
        if self.program.init {
            let takes = |n: &str| self.program.params.iter().any(|(p, _, _)| p == n);
            dirs.retain(|(n, _)| takes(n));
            https.retain(|(n, _)| takes(n));
            kvs.retain(|(n, _)| takes(n));
            sources.retain(takes);
        }
        let bound = push_grants(store.data_mut(), dirs, https, handles, kvs, sources, Some(req)).map_err(start)?;
        let diags = |d: Vec<Diag>| d.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join("; ");
        let started = instantiate(&mut store, &self.program, &bound).map_err(start)?;
        if let Some(out) = &self.audit {
            let tag = format!(r#""req":{req},{tag}"#);
            let out = out.clone();
            store.data_mut().audit = Some(Audit { out, seq: 0, tag });
        }
        let result = match started {
            Err(d) => Err(diags(d)),
            Ok((world, grants)) => match call(&mut store, &world, &grants, &self.program, &self.limits) {
                Ok(Ok(o)) => Ok(o),
                Err(e) => Err(crate::explain(&e).unwrap_or_else(|| format!("{e:#}"))),
                Ok(Err(d)) => Err(diags(d)),
            },
        };
        let outcome = match &result {
            Ok(o) if !o.failed => "ok",
            Ok(_) => "failed",
            Err(_) => "error",
        };
        let fuel_used = self.limits.fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        if let Err(e) = end_audit_with(store.data_mut(), fuel_used, outcome, end) {
            return Ok(Err(format!("audit: cannot write the log: {e:#}")));
        }
        Ok(result)
    }
}
