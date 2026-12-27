use crate::check::{CapTable, Program};
use crate::hmap::{self, HashKey, HashMap};
use crate::ir::*;
use crate::Span;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Bounds Rust recursion, and so stack use: a call nested deeper stops the run with "evaluation
/// is too deep". Measured (P3c): a release guest on the default 2 MB `--stack` holds 1_141 calls
/// recursing through loops, the costliest common shape, and 3_271 plain ones. Deep nesting
/// within each call can still exhaust the stack first, which traps as "stack overflow".
const MAX_CALLS: usize = 1_000;

/// What the host grants and does for `main`'s capability parameters.
pub trait Caps {
    /// Whether the host granted a capability of type `ty` for parameter `name`.
    fn has(&self, name: &str, ty: &str) -> bool;
    /// Runs `method` on the capability granted as `cap`. `Ok` must have the method's declared
    /// type; `Err` is a host failure that stops the run.
    fn call(&mut self, cap: &str, method: &str, args: Vec<Value>) -> Result<Value, String>;
    /// Called on every function call and loop pass; `Err` stops the run, as a host failure in
    /// `call` does. The host bounds an interpreted run's time with it (`kio test`'s cases).
    fn tick(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// The profile to record calls in (P10), if the host asked for one. Its cost counter is the
    /// expressions and statements evaluated so far.
    fn profile(&mut self) -> Option<&mut crate::profile::Profile> {
        None
    }
    /// Whether a call made while a contract clause is evaluated has its own contract checked
    /// too (H101: the prover's witness and replay runs), except a call to a function whose
    /// checked call is in progress (body or clause). Off for every other run: clauses run unchecked.
    fn clause_calls(&self) -> bool {
        false
    }
}

/// The error `assume(false)` stops a run with; `kio test` discards that case. Compiled code
/// stops with the same message.
pub const DISCARDED: &str = "discarded by assume";

/// `==` is structural, and IEEE on floats (`NaN != NaN`), as Rust's derived `PartialEq`.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<str>),
    Bytes(Rc<Vec<u8>>),
    Unit,
    List(Rc<Vec<Value>>),
    /// Ordered by key, so `keys()` and iteration are deterministic.
    Map(Rc<BTreeMap<Key, Value>>),
    /// In insertion order; `==` ignores the order.
    HashMap(Rc<HashMap<Key, Value>>),
    /// The struct and its field values in declaration order.
    Struct(StructId, Vec<Value>),
    /// The enum, the variant's index in declaration order and its payload.
    Enum(EnumRef, usize, Vec<Value>),
    /// A capability, named by the `main` parameter it came from.
    Cap(String),
    /// A function used as a value.
    Fn(FuncId),
    /// A closure: its lifted function and the values it captured, which that function takes
    /// before its own arguments.
    Closure(FuncId, Rc<[Value]>),
}

// Lists, structs and enums hold values inline, so keep `Value` small: 40 bytes on 64-bit targets.
const _: () = assert!(std::mem::size_of::<Value>() <= 40);

/// A `Map` key: an `Int` or a `Str`; a `HashMap` key may also be a struct of `Int`, `Str` and
/// `Bool` fields (L67), ordered field by field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Int(i64),
    Str(String),
    /// Only as a struct key's field.
    Bool(bool),
    /// A struct key: the struct and its fields in declaration order.
    Struct(StructId, Box<[Key]>),
}

impl Key {
    pub(crate) fn from_value(v: Value) -> Key {
        Key::of(v).expect("checked key")
    }

    /// The key of `v`, if `v` can be one.
    pub(crate) fn of(v: Value) -> Option<Key> {
        Some(match v {
            Value::Int(n) => Key::Int(n),
            Value::Str(s) => Key::Str(s.to_string()),
            Value::Bool(b) => Key::Bool(b),
            Value::Struct(s, vs) => Key::Struct(s, vs.into_iter().map(Key::of).collect::<Option<_>>()?),
            _ => return None,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        match self {
            Key::Int(n) => Value::Int(*n),
            Key::Str(s) => Value::Str(s.as_str().into()),
            Key::Bool(b) => Value::Bool(*b),
            Key::Struct(s, ks) => Value::Struct(*s, ks.iter().map(Key::to_value).collect()),
        }
    }
}

impl HashKey for Key {
    fn hash(&self) -> u64 {
        match self {
            Key::Int(n) => hmap::hash_int(*n),
            Key::Str(s) => hmap::hash_bytes(s.as_bytes()),
            Key::Bool(b) => hmap::hash_int(i64::from(*b)),
            Key::Struct(_, ks) => hmap::hash_fields(ks.iter().map(HashKey::hash)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunErr {
    pub span: Span,
    pub msg: String,
    /// A failed `assert_eq`'s two values as `msg` shows them (L47): the host prints them on
    /// lines of their own, and only for this provenance, never for a message's text.
    pub sides: Option<Box<[String; 2]>>,
    /// A violated `requires` clause's call site (L54), which the host prints as `called from
    /// <span>`.
    pub call_site: Option<Span>,
    /// A resource stop (the host's `tick`: its deadline; the call depth), not the program's
    /// error: a contract clause reports it as it is, never as `contract clause stopped`.
    pub limit: bool,
    /// A clause that stopped: where inside it the inner error was (the innermost, when a clause
    /// stopped inside another clause it called). Boxed: `RunErr` stays small.
    pub stopped_at: Option<Box<Span>>,
}

/// How a violated clause's message starts; the host reads the clause and values after it.
pub const CONTRACT_VIOLATED: &str = "contract violated: ";
/// How a clause that stopped (a runtime error inside it) reports; never a violation.
pub const CLAUSE_STOPPED: &str = "contract clause stopped: ";

/// The first line of a violation of `kind` clause `text` of function `func` (its key), which
/// compiled code reports too (`contract::compile`).
pub fn violation_header(func: &str, kind: &str, text: &str) -> String {
    let name = func.rsplit("::").next().unwrap_or(func);
    format!("{CONTRACT_VIOLATED}`{kind} {text}` of {name}")
}

/// The property a run of `entry` is, if any (L54): the entry when it is a test with data
/// parameters, or the test a `prop::case_entry` calls. A `requires` false at a call written in
/// its body (or a closure of it, `in_property`) discards the case.
pub fn property(m: &Module, entry: FuncId) -> Option<FuncId> {
    let main = &m.funcs[entry.0 as usize];
    let test = match &main.body.tail {
        Some(t) if main.name.ends_with("::case") => match &t.kind {
            ExprKind::Call(f, _) => *f,
            _ => entry,
        },
        _ => entry,
    };
    let f = &m.funcs[test.0 as usize];
    let data = f.locals[..f.params as usize]
        .iter()
        .any(|l| !matches!(l.ty, Ty::Cap(_)));
    (f.name != "main" && data).then_some(test)
}

/// Whether the function named `f` is `property`, or a closure written in its body.
pub fn in_property(m: &Module, property: Option<FuncId>, f: &str) -> bool {
    let Some(p) = property else { return false };
    let owner = &m.funcs[p.0 as usize].name;
    f == owner
        || f.strip_prefix(owner.as_str())
            .is_some_and(|rest| rest.starts_with("::{closure#"))
}

/// Why evaluation left the normal path.
enum Stop {
    Return(Value),
    Break,
    Continue,
    Err(RunErr),
}

type Res = Result<Value, Box<Stop>>;

fn fail(span: Span, msg: &str) -> Box<Stop> {
    Box::new(Stop::Err(RunErr {
        span,
        msg: msg.to_string(),
        sides: None,
        call_site: None,
        limit: false,
        stopped_at: None,
    }))
}

/// `fail` for a resource stop (`RunErr::limit`).
fn limit(span: Span, msg: &str) -> Box<Stop> {
    let Stop::Err(e) = *fail(span, msg) else { unreachable!() };
    Box::new(Stop::Err(RunErr { limit: true, ..e }))
}

/// A `Sha256` value of struct `s` holding `h`'s state (L55).
fn sha256_value(s: StructId, h: &crate::digest::Sha256) -> Value {
    Value::Struct(s, vec![Value::Bytes(Rc::new(h.to_bytes()))])
}

/// The state a `Sha256` value's fields hold. Only `Sha256`'s methods make one, so a malformed
/// one is a bug elsewhere; it stops the run rather than the host.
fn sha256_state(fields: &[Value], span: Span) -> Result<crate::digest::Sha256, Box<Stop>> {
    match fields {
        [Value::Bytes(b)] => crate::digest::Sha256::from_bytes(b),
        _ => None,
    }
    .ok_or_else(|| fail(span, "internal error: a malformed `Sha256` state"))
}

fn out_of_bounds(span: Span, i: i64, len: usize) -> Box<Stop> {
    fail(span, &format!("index {i} out of bounds for length {len}"))
}

/// `b[i] = v` (or `+=`, `-=`) on `Bytes`: the index's bounds first, the error reading `b[i]`
/// gives (at `at`), then the operator, then the result's range as `push`'s (at the statement).
fn store_byte(b: &mut [u8], i: i64, op: Option<BinOp>, v: Value, (at, span): (Span, Span)) -> Result<(), Box<Stop>> {
    let len = b.len();
    let Some(byte) = usize::try_from(i).ok().and_then(|i| b.get_mut(i)) else {
        return Err(out_of_bounds(at, i, len));
    };
    let v = match op {
        Some(op) => binary(op, Value::Int(i64::from(*byte)), v, span)?,
        None => v,
    };
    let Value::Int(n) = v else { unreachable!("checked byte") };
    *byte = u8::try_from(n).map_err(|_| fail(span, &format!("byte {n} out of range 0..=255")))?;
    Ok(())
}

/// The most bytes one `Rng.bytes` gives.
pub const RNG_BYTES_MAX: i64 = 65_536;
/// The longest `Clock.sleep_ms`, in milliseconds.
pub const SLEEP_MS_MAX: i64 = 60_000;
/// The most bytes one `Incoming.body_range` returns (the host's `READ_CAP`, H74).
pub const BODY_RANGE_MAX: i64 = 10 << 20;

/// A capability argument refused before the host is called: `Rng.bytes(n)` with `n` outside 0
/// to 65,536, `Rng.int(lo, hi)` with `lo >= hi`, `Dir.read_range` with a negative offset or
/// len, `Incoming.body_range` with a negative argument or `len` over 10 MB. A runtime error at
/// the call, as an index out of bounds is; codegen emits the same checks with the same messages
/// (codegen/src/lib.rs `arg_check`), and the host checks again and stops a run whose code
/// skipped them.
pub fn cap_arg_error(cap: &str, method: &str, args: &[Value]) -> Option<String> {
    match (cap, method, args) {
        ("Incoming", "body_range", [Value::Int(o), Value::Int(n)]) => body_range_error(*o, *n),
        ("Rng", "bytes", [Value::Int(n)]) if !(0..=RNG_BYTES_MAX).contains(n) => {
            Some(format!("Rng.bytes({n}): the count must be 0 to {RNG_BYTES_MAX}"))
        }
        ("Rng", "int", [Value::Int(lo), Value::Int(hi)]) if lo >= hi => {
            Some(format!("Rng.int({lo}, {hi}): lo must be less than hi"))
        }
        ("Clock", "sleep_ms", [Value::Int(ms)]) if !(0..=SLEEP_MS_MAX).contains(ms) => Some(format!(
            "Clock.sleep_ms({ms}): the duration must be 0 to {SLEEP_MS_MAX}"
        )),
        ("Dir", "read_range", [_, Value::Int(o), Value::Int(n)]) if *o < 0 || *n < 0 => {
            Some(format!("Dir.read_range({o}, {n}): offset and len must be 0 or more"))
        }
        _ => None,
    }
}

/// `Incoming.body_range(offset, len)`'s argument check, the offset first; the host runs the same
/// (host/src/lib.rs `body_range`).
pub fn body_range_error(offset: i64, len: i64) -> Option<String> {
    if offset < 0 {
        Some(format!(
            "Incoming.body_range(offset {offset}): offset and len must be 0 or more"
        ))
    } else if len < 0 {
        Some(format!(
            "Incoming.body_range(len {len}): offset and len must be 0 or more"
        ))
    } else if len > BODY_RANGE_MAX {
        Some(format!(
            "Incoming.body_range(len {len}): at most {BODY_RANGE_MAX} (10 MB) a call"
        ))
    } else {
        None
    }
}

/// Evaluates `main`. Calls nest at most `MAX_CALLS` deep, which natively needs up to about 2 MB
/// of stack in release builds and 9 MB in debug ones, more with deep nesting in each call.
/// Callers provide that stack.
/// With `init` (L36), runs it first, and `main` with its `Ok` value; its `Err` is the run's value.
pub fn run(p: &Program, caps: &mut dyn Caps) -> Result<Value, RunErr> {
    let value = match run_init(p, caps)? {
        None => None,
        Some(Value::Enum(EnumRef::Result, 0, mut ok)) => ok.pop(),
        Some(failed) => return Ok(failed),
    };
    run_main(p, caps, value)
}

/// `init`'s `Result`, if the program has an `init` (L36).
pub fn run_init(p: &Program, caps: &mut dyn Caps) -> Result<Option<Value>, RunErr> {
    if !p.has_init() {
        return Ok(None);
    }
    let init =
        p.ir.funcs
            .iter()
            .position(|f| f.name == "init")
            .expect("init is lowered");
    run_func(&p.ir, FuncId(init as u32), caps, None).map(Some)
}

/// `main`, given `value` for its plain parameter when it takes `init`'s value.
pub fn run_main(p: &Program, caps: &mut dyn Caps, value: Option<Value>) -> Result<Value, RunErr> {
    run_func(&p.ir, p.ir.main, caps, value)
}

/// Evaluates function `entry` of `p`, as `run` evaluates `main`: `main` or a test's key from
/// `Program::tests`. `table` is the one `p` was checked with. A test's value, such as its
/// `Err`, is shown by `debug` with the module `lower_entry` gives for it.
pub fn run_entry(p: &Program, table: &CapTable, entry: &str, caps: &mut dyn Caps) -> Result<Value, RunErr> {
    match entry {
        "main" => run(p, caps),
        _ => run_module(&crate::lower::lower_entry(p, table, entry), caps),
    }
}

/// Evaluates `m`'s entry function (`Module::main`), whose parameters are capabilities.
pub fn run_module(m: &Module, caps: &mut dyn Caps) -> Result<Value, RunErr> {
    run_func(m, m.main, caps, None)
}

/// Evaluates entry `entry` of `m`, whose parameters are capabilities but for one that takes
/// `value` (`main`'s value from `init`).
fn run_func(m: &Module, entry: FuncId, caps: &mut dyn Caps, mut value: Option<Value>) -> Result<Value, RunErr> {
    let main = &m.funcs[entry.0 as usize];
    let mut stack = Vec::new();
    for param in &main.locals[..main.params as usize] {
        let Ty::Cap(c) = param.ty else {
            stack.push(value.take().expect("init's value for main's plain parameter"));
            continue;
        };
        let ty = &m.caps[c.0 as usize].name;
        if !caps.has(&param.name, ty) {
            return Err(RunErr {
                span: param.span,
                msg: format!("no grant for `{}: {ty}`", param.name),
                sides: None,
                call_site: None,
                limit: false,
                stopped_at: None,
            });
        }
        stack.push(Value::Cap(param.name.clone()));
    }
    stack.resize(main.locals.len(), Value::Unit);
    let property = property(m, entry);
    let mut it = Interp {
        m,
        entry,
        caps,
        stack,
        base: 0,
        calls: 0,
        path: Vec::new(),
        evaluated: 0,
        current: entry,
        call_site: main.span,
        in_clause: false,
        checking: Vec::new(),
        property,
    };
    let row = it.enter_row(&main.name);
    let r = returned(it.block(&main.body));
    it.exit_row(row);
    if let Some(p) = it.caps.profile() {
        p.finish(it.evaluated);
    }
    match r {
        Ok(v) => Ok(v),
        Err(s) => match *s {
            Stop::Err(e) => Err(e),
            Stop::Return(_) | Stop::Break | Stop::Continue => unreachable!(),
        },
    }
}

/// The most bytes of an `assert` message, or of each value an `assert_eq` shows, that a failure
/// prints; compiled code clips the same way (runtime/src/entry.rs `clip`).
pub const ASSERT_TEXT_MAX: usize = 4096;

/// `s`, or its first `ASSERT_TEXT_MAX` bytes cut back to a character boundary and `...` added.
pub fn clip(s: &str) -> Cow<'_, str> {
    if s.len() <= ASSERT_TEXT_MAX {
        return Cow::Borrowed(s);
    }
    let end = (0..=ASSERT_TEXT_MAX)
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0);
    Cow::Owned(format!("{}...", &s[..end]))
}

/// `v` as Rust's derived `Debug` shows it, with the names declared in `m`: a `Str` quoted,
/// `Point { x: 1 }`, `Shape::Circle(2)`, `Some(3)`.
pub fn debug(m: &Module, v: &Value) -> String {
    let list = |vs: &[Value]| vs.iter().map(|v| debug(m, v)).collect::<Vec<_>>().join(", ");
    match v {
        Value::Int(n) => n.to_string(),
        Value::Float(x) => x.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Str(s) => format!("{s:?}"),
        Value::Bytes(b) => format!("<{} bytes>", b.len()),
        Value::Unit => "()".to_string(),
        Value::List(vs) => format!("[{}]", list(vs)),
        Value::Map(map) => entries(m, map.iter()),
        Value::HashMap(map) => entries(m, map.iter()),
        Value::Struct(s, vs) => {
            let s = &m.structs[s.0 as usize];
            let fields: Vec<_> = (s.fields.iter().zip(vs))
                .map(|((f, _), v)| format!("{f}: {}", debug(m, v)))
                .collect();
            if fields.is_empty() {
                s.name.clone()
            } else {
                format!("{} {{ {} }}", s.name, fields.join(", "))
            }
        }
        Value::Enum(en, i, vs) => {
            let variant = match en {
                EnumRef::User(e) => {
                    let e = &m.enums[e.0 as usize];
                    format!("{}::{}", e.name, e.variants[*i].0)
                }
                EnumRef::Option => ["None", "Some"][*i].to_string(),
                EnumRef::Result => ["Ok", "Err"][*i].to_string(),
            };
            if vs.is_empty() {
                variant
            } else {
                format!("{variant}({})", list(vs))
            }
        }
        Value::Cap(name) => name.clone(),
        Value::Fn(f) => format!("<fn {}>", m.funcs[f.0 as usize].name),
        Value::Closure(..) => "<closure>".to_string(),
    }
}

/// A map's entries as `{k: v, ..}`, in the order given.
fn entries<'v>(m: &Module, entries: impl Iterator<Item = (&'v Key, &'v Value)>) -> String {
    let entries: Vec<_> = entries
        .map(|(k, v)| format!("{}: {}", debug(m, &k.to_value()), debug(m, v)))
        .collect();
    format!("{{{}}}", entries.join(", "))
}

struct Interp<'a> {
    m: &'a Module,
    /// The function the run started in, whose parameters the capabilities are.
    entry: FuncId,
    caps: &'a mut dyn Caps,
    /// The locals of every running call, innermost last, each frame indexed by `LocalId`.
    stack: Vec<Value>,
    /// Where the running call's frame starts in `stack`.
    base: usize,
    /// Calls in progress, not counting `main`.
    calls: usize,
    /// The evaluated steps of places being read or written, innermost last: a field's index
    /// or an index's value.
    path: Vec<i64>,
    /// Expressions and statements evaluated: a profile's cost (P10).
    evaluated: u64,
    /// The running function, and the span of the call that entered it.
    current: FuncId,
    call_site: Span,
    /// Whether a contract clause is being evaluated, where no contract is checked.
    in_clause: bool,
    /// The functions whose clauses are being evaluated, innermost last.
    checking: Vec<FuncId>,
    /// The property being run, if any (`run_func`): a `requires` false at a call written in its
    /// body (or a closure of it) discards the case.
    property: Option<FuncId>,
}

impl<'a> Interp<'a> {
    fn tick(&mut self, span: Span) -> Result<(), Box<Stop>> {
        self.caps.tick().map_err(|msg| limit(span, &msg))
    }

    /// Enters profile row `name`, when profiling: its number.
    fn enter_row(&mut self, name: &str) -> Option<usize> {
        let at = self.evaluated;
        let p = self.caps.profile()?;
        let row = p.row(name);
        p.enter(row, at);
        Some(row)
    }

    /// Enters profile row `row`, if any.
    fn enter_at(&mut self, row: Option<usize>) {
        let at = self.evaluated;
        if let (Some(row), Some(p)) = (row, self.caps.profile()) {
            p.enter(row, at);
        }
    }

    fn exit_row(&mut self, row: Option<usize>) {
        let at = self.evaluated;
        if let (Some(row), Some(p)) = (row, self.caps.profile()) {
            p.exit(row, at);
        }
    }

    fn local(&mut self, id: LocalId) -> &mut Value {
        &mut self.stack[self.base + id.0 as usize]
    }

    /// Runs `b`, then drops its locals, as a block's end does in Rust, so that a list they
    /// shared is not copied on its next change.
    fn block(&mut self, b: &'a Block) -> Res {
        let r = self.block_value(b);
        for s in &b.stmts {
            if let StmtKind::Let(id, _) = s.kind {
                *self.local(id) = Value::Unit;
            }
        }
        r
    }

    fn block_value(&mut self, b: &'a Block) -> Res {
        for s in &b.stmts {
            self.stmt(s)?;
        }
        match &b.tail {
            Some(t) => self.expr(t),
            None => Ok(Value::Unit),
        }
    }

    #[inline(never)]
    fn stmt(&mut self, s: &'a Stmt) -> Result<(), Box<Stop>> {
        self.evaluated += 1;
        match &s.kind {
            StmtKind::Let(id, init) => self.let_stmt(*id, init),
            StmtKind::Assign(place, op, value) => self.assign(place, *op, value, s.span),
            StmtKind::Return(value) => self.return_stmt(value.as_ref()),
            StmtKind::While(cond, body, invs) if !invs.is_empty() && self.checks_contracts() => {
                self.while_checked(cond, body, invs)
            }
            StmtKind::While(cond, body, _) => self.while_stmt(cond, body),
            StmtKind::Loop(body) => {
                while self.iteration(body)? {}
                Ok(())
            }
            StmtKind::ForList(x, xs, body) => self.for_list(*x, xs, body),
            StmtKind::ForRange(i, a, b, body, invs) if !invs.is_empty() && self.checks_contracts() => {
                self.for_range_checked(*i, a, b, body, invs)
            }
            StmtKind::ForRange(i, a, b, body, _) => self.for_range(*i, a, b, body),
            StmtKind::Break => Err(Box::new(Stop::Break)),
            StmtKind::Continue => Err(Box::new(Stop::Continue)),
            StmtKind::Expr(e) => self.expr(e).map(drop),
        }
    }

    fn let_stmt(&mut self, id: LocalId, init: &'a Expr) -> Result<(), Box<Stop>> {
        let v = self.expr(init)?;
        *self.local(id) = v;
        Ok(())
    }

    fn return_stmt(&mut self, value: Option<&'a Expr>) -> Result<(), Box<Stop>> {
        let v = match value {
            Some(e) => self.expr(e)?,
            None => Value::Unit,
        };
        Err(Box::new(Stop::Return(v)))
    }

    #[inline(never)]
    fn while_stmt(&mut self, cond: &'a Expr, body: &'a Block) -> Result<(), Box<Stop>> {
        while self.cond(cond)? {
            if !self.iteration(body)? {
                break;
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn for_range(&mut self, i: LocalId, a: &'a Expr, b: &'a Expr, body: &'a Block) -> Result<(), Box<Stop>> {
        let (a, b) = (self.int(a)?, self.int(b)?);
        for n in a..b {
            *self.local(i) = Value::Int(n);
            if !self.iteration(body)? {
                break;
            }
        }
        Ok(())
    }

    /// `while_stmt` with its invariants checked at each head (L58): after `k` iterations of
    /// this entry of the loop, before the test.
    fn while_checked(&mut self, cond: &'a Expr, body: &'a Block, invs: &'a [Clause]) -> Result<(), Box<Stop>> {
        for k in 0.. {
            self.invariants(invs, k)?;
            if !self.cond(cond)? || !self.iteration(body)? {
                break;
            }
        }
        Ok(())
    }

    /// `for_range` with its invariants checked at each head (L58), `i` the value the next
    /// iteration would take: `a` on entry, `n + 1` after the iteration with `i = n`, so `b` at
    /// the final head, or `a` when `a >= b` (open_questions 1058).
    fn for_range_checked(
        &mut self,
        i: LocalId,
        a: &'a Expr,
        b: &'a Expr,
        body: &'a Block,
        invs: &'a [Clause],
    ) -> Result<(), Box<Stop>> {
        let (a, b) = (self.int(a)?, self.int(b)?);
        for (k, n) in (a..=b.max(a)).enumerate() {
            *self.local(i) = Value::Int(n);
            self.invariants(invs, k)?;
            if n == b.max(a) || !self.iteration(body)? {
                break;
            }
        }
        Ok(())
    }

    /// Whether contracts and invariants are checked here: always, except while a clause is
    /// evaluated, unless `Caps::clause_calls` (open_questions 1062).
    fn checks_contracts(&self) -> bool {
        !self.in_clause || self.caps.clause_calls()
    }

    /// Each invariant at a loop head after `k` iterations: false stops the run with a violation
    /// (`, on entry` or `, after iteration K`); a stop inside one is `contract clause stopped`.
    fn invariants(&mut self, invs: &'a [Clause], k: usize) -> Result<(), Box<Stop>> {
        for inv in invs {
            if !self.clause(inv)? {
                // A closure's invariant is its function's.
                let name = &self.m.funcs[self.current.0 as usize].name;
                let name = name.split("::{closure#").next().unwrap_or(name);
                let at = match k {
                    0 => ", on entry".to_string(),
                    k => format!(", after iteration {k}"),
                };
                let header = violation_header(name, "invariant", &inv.text) + &at;
                return Err(Box::new(Stop::Err(self.shown_violation(header, inv))));
            }
        }
        Ok(())
    }

    /// Runs `x` over `xs` as it was when the loop started.
    #[inline(never)]
    fn for_list(&mut self, x: LocalId, xs: &'a Expr, body: &'a Block) -> Result<(), Box<Stop>> {
        // Compiled code walks `for c in s.chars()` in place, with no `chars` call to profile.
        let vals = match &xs.kind {
            ExprKind::Builtin(Builtin::StrChars, recv, args) => {
                self.evaluated += 1;
                self.builtin(Builtin::StrChars, recv, args, xs.span)
            }
            _ => self.expr(xs),
        };
        let Value::List(vals) = vals? else {
            unreachable!("checked list");
        };
        let mut r = Ok(());
        for v in vals.iter() {
            *self.local(x) = v.clone();
            match self.iteration(body) {
                Ok(true) => {}
                Ok(false) => break,
                Err(s) => {
                    r = Err(s);
                    break;
                }
            }
        }
        *self.local(x) = Value::Unit;
        r
    }

    /// Runs one pass of a loop body. False when it ends the loop with `break`.
    fn iteration(&mut self, body: &'a Block) -> Result<bool, Box<Stop>> {
        self.tick(Span::default())?;
        match self.block(body) {
            Ok(_) => Ok(true),
            Err(s) => match *s {
                Stop::Break => Ok(false),
                Stop::Continue => Ok(true),
                e => Err(Box::new(e)),
            },
        }
    }

    /// Evaluates the indexes of `place` in order, then `value`, then writes it, so a bounds error
    /// on the way comes after both.
    #[inline(never)]
    fn assign(&mut self, place: &'a Place, op: Option<BinOp>, value: &'a Expr, span: Span) -> Result<(), Box<Stop>> {
        let start = self.path.len();
        let r = self.assign_at(start, place, op, value, span);
        self.path.truncate(start);
        r
    }

    fn assign_at(
        &mut self,
        start: usize,
        place: &'a Place,
        op: Option<BinOp>,
        value: &'a Expr,
        span: Span,
    ) -> Result<(), Box<Stop>> {
        self.place_indexes(place)?;
        let mut v = self.expr(value)?;
        if let (Some((PlaceStep::Index(_, at), init)), Value::Int(_)) = (place.steps.split_last(), &v) {
            let i = self.path[start + init.len()];
            if let Value::Bytes(b) = self.slot_at(place.root, init, start)? {
                return store_byte(Rc::make_mut(b).as_mut_slice(), i, op, v, (*at, span));
            }
        }
        let slot = self.slot(place, start)?;
        if let Some(op) = op {
            v = binary(op, slot.clone(), v, span)?;
        }
        *slot = v;
        Ok(())
    }

    /// Pushes the value of each step of `place` to `path`, evaluating indexes in order.
    fn place_indexes(&mut self, place: &'a Place) -> Result<(), Box<Stop>> {
        for step in &place.steps {
            let n = match step {
                PlaceStep::Field(f) => i64::from(*f),
                PlaceStep::Index(i, _) => self.int(i)?,
            };
            self.path.push(n);
        }
        Ok(())
    }

    /// The part of the local that `place` names, with its steps from `path[start..]`, to write:
    /// a shared list on the way is copied first.
    fn slot(&mut self, place: &Place, start: usize) -> Result<&mut Value, Box<Stop>> {
        self.slot_at(place.root, &place.steps, start)
    }

    /// `slot` of the place `root` then `steps`.
    fn slot_at(&mut self, root: LocalId, steps: &[PlaceStep], start: usize) -> Result<&mut Value, Box<Stop>> {
        let mut slot = &mut self.stack[self.base + root.0 as usize];
        for (step, &n) in steps.iter().zip(&self.path[start..]) {
            slot = match (step, slot) {
                (PlaceStep::Field(_), Value::Struct(_, vals)) => &mut vals[n as usize],
                (PlaceStep::Index(_, span), Value::List(vals)) => {
                    let vals = Rc::make_mut(vals);
                    let len = vals.len();
                    match usize::try_from(n).ok().and_then(|i| vals.get_mut(i)) {
                        Some(v) => v,
                        None => return Err(out_of_bounds(*span, n, len)),
                    }
                }
                _ => unreachable!("checked place"),
            };
        }
        Ok(slot)
    }

    /// `push`, `insert`, `remove`, `pop` and `sort`: the place's indexes, then the arguments, then the change.
    #[inline(never)]
    fn mutate(&mut self, place: &'a Place, op: Mut, args: &'a [Expr], span: Span) -> Res {
        let start = self.path.len();
        let r = self.mutate_at(start, place, op, args, span);
        self.path.truncate(start);
        r
    }

    fn mutate_at(&mut self, start: usize, place: &'a Place, op: Mut, args: &'a [Expr], span: Span) -> Res {
        self.place_indexes(place)?;
        let a = match args.first() {
            Some(e) => self.expr(e)?,
            None => Value::Unit,
        };
        let b = match args.get(1) {
            Some(e) => Some(self.expr(e)?),
            None => None,
        };
        if let Mut::ListSortBy | Mut::ListSortByKey = op {
            return self.sort_by(place, start, op, &a, span);
        }
        match (self.slot(place, start)?, op, a, b) {
            (Value::List(vals), Mut::ListPush, item, _) => Rc::make_mut(vals).push(item),
            (Value::List(vals), Mut::ListSort, ..) => Rc::make_mut(vals).sort_by(|a, b| match (a, b) {
                (Value::Int(a), Value::Int(b)) => a.cmp(b),
                (Value::Str(a), Value::Str(b)) => a.cmp(b),
                _ => unreachable!("checked sort"),
            }),
            (Value::List(vals), Mut::ListReverse, ..) => Rc::make_mut(vals).reverse(),
            (Value::Bytes(b), Mut::BytesExtend, Value::Bytes(more), _) => Rc::make_mut(b).extend_from_slice(&more),
            (Value::Bytes(b), Mut::BytesExtendBack, Value::Int(dist), Some(Value::Int(n))) => {
                use crate::conv::{RepeatErr, EXTEND_BACK_RANGE, EXTEND_BACK_SIZE};
                let text = match crate::conv::extend_back_len(b.len(), dist, n) {
                    Ok(total) => {
                        let b = Rc::make_mut(b);
                        b.reserve(total - b.len());
                        while b.len() < total {
                            b.push(b[b.len() - dist as usize]);
                        }
                        return Ok(Value::Unit);
                    }
                    Err(RepeatErr::Count) => EXTEND_BACK_RANGE,
                    Err(RepeatErr::Size) => EXTEND_BACK_SIZE,
                };
                let len = b.len().to_string();
                let msg = text.replace("{a}", &dist.to_string()).replace("{b}", &n.to_string());
                return Err(fail(span, &msg.replace("{c}", &len)));
            }
            (Value::List(vals), Mut::ListExtend, Value::List(more), _) => {
                Rc::make_mut(vals).extend(Rc::unwrap_or_clone(more))
            }
            (Value::List(vals), Mut::ListPop, ..) => {
                return Ok(match Rc::make_mut(vals).pop() {
                    Some(v) => some(v),
                    None => none(),
                })
            }
            (Value::Bytes(b), Mut::BytesPush, Value::Int(n), _) => match u8::try_from(n) {
                Ok(n) => Rc::make_mut(b).push(n),
                Err(_) => return Err(fail(span, &format!("byte {n} out of range 0..=255"))),
            },
            (Value::Map(map), Mut::MapInsert, k, Some(v)) => {
                Rc::make_mut(map).insert(Key::from_value(k), v);
            }
            (Value::Map(map), Mut::MapRemove, k, _) => {
                Rc::make_mut(map).remove(&Key::from_value(k));
            }
            (Value::HashMap(map), Mut::MapInsert, k, Some(v)) => {
                Rc::make_mut(map).insert(Key::from_value(k), v);
            }
            (Value::HashMap(map), Mut::MapRemove, k, _) => {
                Rc::make_mut(map).remove(&Key::from_value(k));
            }
            _ => unreachable!("checked mutation"),
        }
        Ok(Value::Unit)
    }

    /// `sort_by(f)` and `sort_by_key(f)` on the place, whose indexes are in `path[start..]`.
    /// The list is read, `f` called (`sort_by_key`: once per element, in order; `sort_by`: as
    /// sort.rs asks), and the sorted list stored back; nothing `f` runs can reach the place.
    fn sort_by(&mut self, place: &Place, start: usize, op: Mut, f: &Value, span: Span) -> Res {
        let Value::List(xs) = self.slot(place, start)?.clone() else {
            unreachable!("checked List");
        };
        let order = if op == Mut::ListSortBy {
            crate::sort::sort_by(xs.len(), |a, b| {
                match self.apply(f, [xs[a].clone(), xs[b].clone()], span)? {
                    Value::Bool(less) => Ok::<_, Box<Stop>>(less),
                    _ => unreachable!("checked Bool"),
                }
            })?
        } else {
            let keys = (xs.iter())
                .map(|x| self.apply(f, [x.clone()], span))
                .collect::<Result<Vec<_>, _>>()?;
            let less = |a: usize, b: usize| match (&keys[a], &keys[b]) {
                (Value::Int(x), Value::Int(y)) => Ok::<_, ()>(x < y),
                (Value::Str(x), Value::Str(y)) => Ok(x < y),
                _ => unreachable!("checked key"),
            };
            crate::sort::sort_by(xs.len(), less).expect("keys compare")
        };
        let sorted = order.iter().map(|&i| xs[i as usize].clone()).collect();
        *self.slot(place, start)? = Value::List(Rc::new(sorted));
        Ok(Value::Unit)
    }

    fn cond(&mut self, e: &'a Expr) -> Result<bool, Box<Stop>> {
        match self.expr(e)? {
            Value::Bool(b) => Ok(b),
            _ => unreachable!("checked Bool"),
        }
    }

    fn int(&mut self, e: &'a Expr) -> Result<i64, Box<Stop>> {
        match self.expr(e)? {
            Value::Int(n) => Ok(n),
            _ => unreachable!("checked Int"),
        }
    }

    fn expr(&mut self, e: &'a Expr) -> Res {
        self.evaluated += 1;
        match &e.kind {
            ExprKind::Int(n) => Ok(Value::Int(*n)),
            ExprKind::Float(x) => Ok(Value::Float(*x)),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Str(s) => Ok(Value::Str(s.clone())),
            ExprKind::Unit => Ok(Value::Unit),
            ExprKind::Local(id) => Ok(self.local(*id).clone()),
            ExprKind::Unary(op, x) => self.unary(*op, x, e.span),
            ExprKind::Binary(op, a, b, _) => self.binary(*op, a, b, e.span),
            ExprKind::If(cond, then, els) => self.if_expr(cond, then, els.as_deref()),
            ExprKind::Block(b) => self.block(b),
            ExprKind::Call(f, args) => self.call(*f, &[], args, e.span),
            ExprKind::FnRef(f) => Ok(Value::Fn(*f)),
            ExprKind::CallValue(f, args) => match self.expr(f)? {
                Value::Fn(f) => self.call(f, &[], args, e.span),
                Value::Closure(f, captured) => self.call(f, &captured, args, e.span),
                _ => unreachable!("checked function value"),
            },
            ExprKind::Closure(f, captured) => {
                let vals = captured.iter().map(|x| self.local(*x).clone()).collect();
                Ok(Value::Closure(*f, vals))
            }
            ExprKind::CapCall(cap, method, args) => self.cap_call(*cap, *method, args, e.span),
            ExprKind::Builtin(Builtin::StrDecodeData, recv, args) => self.decode_data(recv, &args[0], e),
            ExprKind::Builtin(Builtin::Sha256New, ..) => {
                let Ty::Struct(s) = e.ty else {
                    unreachable!("checked Sha256::new")
                };
                Ok(sha256_value(s, &crate::digest::Sha256::new()))
            }
            ExprKind::Builtin(b, recv, args) if self.profiling(*b) => {
                // The row is entered once the operands are evaluated, as compiled code's hook is.
                let row = Some(
                    self.caps
                        .profile()
                        .expect("profiling")
                        .row(&crate::profile::builtin_name(*b)),
                );
                self.builtin_with(*b, recv, args, e.span, row)
            }
            ExprKind::Builtin(b, recv, args) => self.builtin(*b, recv, args, e.span),
            ExprKind::Mutate(place, op, args) => self.mutate(place, *op, args, e.span),
            ExprKind::List(items) => self.list(items),
            ExprKind::MapNew => match e.ty {
                Ty::HashMap(..) => Ok(Value::HashMap(Rc::default())),
                _ => Ok(Value::Map(Rc::default())),
            },
            ExprKind::StructLit(s, inits) => self.struct_lit(*s, inits),
            ExprKind::Field(..) | ExprKind::Index(..) => self.read(e),
            ExprKind::Variant(en, i, args) => self.variant(*en, *i, args),
            ExprKind::Match(scrut, arms) => self.match_expr(scrut, arms),
            ExprKind::Try(x) => self.try_expr(x),
            ExprKind::Assert(a, b) => self.assert(a, b, false, e.span),
            ExprKind::AssertEq(a, b) => self.assert(a, b, true, e.span),
            ExprKind::Assume(c) => match self.cond(c)? {
                true => Ok(Value::Unit),
                false => Err(fail(e.span, DISCARDED)),
            },
            ExprKind::Contract(_) => unreachable!("a compiled clause: the interpreter checks Func::contract"),
        }
    }

    /// `assert(a, b)`, or `assert_eq(a, b)` when `eq`. Not inlined, so that `expr`'s frame,
    /// which every nested call stacks, stays small.
    #[inline(never)]
    fn assert(&mut self, a: &'a Expr, b: &'a Expr, eq: bool, span: Span) -> Res {
        let (l, r) = (self.expr(a)?, self.expr(b)?);
        let msg = match (eq, l, r) {
            (false, Value::Bool(true), _) => return Ok(Value::Unit),
            (false, _, Value::Str(msg)) => format!("assertion failed: {}", clip(&msg)),
            (false, ..) => unreachable!("checked assert"),
            (true, l, r) if l == r => return Ok(Value::Unit),
            (true, l, r) => {
                let (l, r) = (debug(self.m, &l), debug(self.m, &r));
                let (l, r) = (clip(&l).into_owned(), clip(&r).into_owned());
                let msg = format!("assert_eq failed\n  left: {l}\n right: {r}");
                let sides = Some(Box::new([l, r]));
                return Err(Box::new(Stop::Err(RunErr {
                    span,
                    msg,
                    sides,
                    call_site: None,
                    limit: false,
                    stopped_at: None,
                })));
            }
        };
        Err(fail(span, &msg))
    }

    fn unary(&mut self, op: UnOp, x: &'a Expr, span: Span) -> Res {
        let v = self.expr(x)?;
        unary(op, v, span)
    }

    /// `&&` and `||` skip the right side when the left decides the result.
    fn binary(&mut self, op: BinOp, a: &'a Expr, b: &'a Expr, span: Span) -> Res {
        if let BinOp::And | BinOp::Or = op {
            let l = self.cond(a)?;
            return if l == (op == BinOp::Or) {
                Ok(Value::Bool(l))
            } else {
                self.expr(b)
            };
        }
        let l = self.expr(a)?;
        let r = self.expr(b)?;
        binary(op, l, r, span)
    }

    fn if_expr(&mut self, cond: &'a Expr, then: &'a Block, els: Option<&'a Expr>) -> Res {
        if self.cond(cond)? {
            self.block(then)
        } else {
            match els {
                Some(x) => self.expr(x),
                None => Ok(Value::Unit),
            }
        }
    }

    #[inline(never)]
    fn list(&mut self, items: &'a [Expr]) -> Res {
        Ok(Value::List(self.values(items)?.into()))
    }

    #[inline(never)]
    fn variant(&mut self, en: EnumRef, i: u32, args: &'a [Expr]) -> Res {
        Ok(Value::Enum(en, i as usize, self.values(args)?))
    }

    fn values(&mut self, exprs: &'a [Expr]) -> Result<Vec<Value>, Box<Stop>> {
        exprs.iter().map(|x| self.expr(x)).collect()
    }

    /// Evaluates the arguments into the callee's frame, above the caller's, after a closure's
    /// `captured` values.
    #[inline(never)]
    fn call(&mut self, f: FuncId, captured: &[Value], args: &'a [Expr], span: Span) -> Res {
        if self.calls == MAX_CALLS {
            return Err(limit(span, "evaluation is too deep"));
        }
        let base = self.stack.len();
        self.stack.extend_from_slice(captured);
        for a in args {
            match self.expr(a) {
                Ok(v) => self.stack.push(v),
                Err(s) => {
                    self.stack.truncate(base);
                    return Err(s);
                }
            }
        }
        self.call_site = span;
        self.enter(f, base)
    }

    /// Calls the function value `f` on `args`, for the built-ins that take a function.
    fn apply(&mut self, f: &Value, args: impl IntoIterator<Item = Value>, span: Span) -> Res {
        if self.calls == MAX_CALLS {
            return Err(limit(span, "evaluation is too deep"));
        }
        let base = self.stack.len();
        let f = match f {
            Value::Fn(f) => *f,
            Value::Closure(f, captured) => {
                self.stack.extend_from_slice(captured);
                *f
            }
            _ => unreachable!("checked function value"),
        };
        self.stack.extend(args);
        self.call_site = span;
        self.enter(f, base)
    }

    /// Runs `f`, whose arguments are on the stack from `base`.
    fn enter(&mut self, f: FuncId, base: usize) -> Res {
        let func = &self.m.funcs[f.0 as usize];
        if let Err(s) = self.tick(func.span) {
            self.stack.truncate(base);
            return Err(s);
        }
        self.stack.resize(base + func.locals.len(), Value::Unit);
        let caller = std::mem::replace(&mut self.base, base);
        let calling = std::mem::replace(&mut self.current, f);
        let site = self.call_site;
        self.calls += 1;
        let row = self.enter_row(&func.name);
        let r = match &func.contract {
            Some(c) if !self.in_clause || (self.caps.clause_calls() && !self.checking.contains(&f)) => {
                self.checking.push(f);
                let r = self.contracted(func, c, calling, site);
                self.checking.pop();
                r
            }
            _ => self.block(&func.body),
        };
        // A call that stops the run stays open: the run's end closes it, as compiled code's.
        if r.as_ref().map_or_else(|s| matches!(**s, Stop::Return(_)), |_| true) {
            self.exit_row(row);
        }
        self.calls -= 1;
        self.base = caller;
        self.current = calling;
        self.stack.truncate(base);
        returned(r)
    }

    /// `func`'s body between its contract's checks (L54): each `requires` first, then
    /// the body, then each `ensures` with `result` bound, when the body returned normally.
    /// `caller` made the call at `site`.
    fn contracted(&mut self, func: &'a Func, c: &'a Contract, caller: FuncId, site: Span) -> Res {
        for clause in &c.requires {
            if !self.clause(clause)? {
                if self.in_property(caller) {
                    return Err(fail(clause.span, DISCARDED));
                }
                let mut e = self.violation(func, "requires", clause);
                e.call_site = Some(site);
                return Err(Box::new(Stop::Err(e)));
            }
        }
        let v = returned(self.block(&func.body))?;
        if !c.ensures.is_empty() {
            *self.local(c.result) = v.clone();
        }
        for clause in &c.ensures {
            if !self.clause(clause)? {
                return Err(Box::new(Stop::Err(self.violation(func, "ensures", clause))));
            }
        }
        Ok(v)
    }

    /// Evaluates `clause`; a runtime error inside it is `contract clause stopped`, never a
    /// violation; a limit stop (`RunErr::limit`) is reported as it is.
    fn clause(&mut self, clause: &'a Clause) -> Result<bool, Box<Stop>> {
        let was = std::mem::replace(&mut self.in_clause, true);
        let r = self.cond(&clause.cond);
        self.in_clause = was;
        r.map_err(|s| match *s {
            Stop::Err(e) if !e.limit => Box::new(Stop::Err(RunErr {
                span: clause.span,
                msg: format!("{CLAUSE_STOPPED}{}", e.msg),
                sides: None,
                // A clause call's `requires` broken (only when `Caps::clause_calls`): where.
                call_site: e.call_site,
                limit: false,
                stopped_at: Some(e.stopped_at.unwrap_or(Box::new(e.span))),
            })),
            other => Box::new(other),
        })
    }

    /// Whether `f` is the property being run, or a closure written in its body.
    fn in_property(&self, f: FuncId) -> bool {
        in_property(self.m, self.property, &self.m.funcs[f.0 as usize].name)
    }

    /// The error for `clause` of `func` false: the clause as written, then each parameter path
    /// it names with its value.
    fn violation(&mut self, func: &Func, kind: &str, clause: &Clause) -> RunErr {
        self.shown_violation(violation_header(&func.name, kind, &clause.text), clause)
    }

    /// The error for `clause` false: `header`, then each path it names with its value.
    fn shown_violation(&mut self, header: String, clause: &Clause) -> RunErr {
        let mut msg = header;
        for (text, slot, fields) in &clause.shown {
            let mut v = self.local(*slot).clone();
            for &i in fields {
                v = match v {
                    Value::Struct(_, vs) => vs[i as usize].clone(),
                    _ => unreachable!("checked field"),
                };
            }
            let shown = debug(self.m, &v);
            msg += &format!("\n  {text} = {}", clip(&shown));
        }
        RunErr {
            span: clause.span,
            msg,
            sides: None,
            call_site: None,
            limit: false,
            stopped_at: None,
        }
    }

    #[inline(never)]
    fn cap_call(&mut self, cap: LocalId, method: u32, args: &'a [Expr], span: Span) -> Res {
        let Value::Cap(name) = self.local(cap).clone() else {
            unreachable!("checked capability");
        };
        // A capability is always one of the entry's parameters, perhaps passed down.
        let main = &self.m.funcs[self.entry.0 as usize];
        let param = main.locals[..main.params as usize].iter().find(|l| l.name == name);
        let Some(Ty::Cap(c)) = param.map(|l| &l.ty) else {
            unreachable!("Value::Cap names a main parameter");
        };
        let def = &self.m.caps[c.0 as usize];
        let (method, _, ty) = &def.methods[method as usize];
        let vals = self.values(args)?;
        if let Some(msg) = cap_arg_error(&def.name, method, &vals) {
            return Err(fail(span, &msg));
        }
        let v = self.caps.call(&name, method, vals).map_err(|msg| fail(span, &msg))?;
        // The host is trusted code but checked anyway: a value of the wrong type stops the run.
        if !self.fits(&v, ty) {
            return Err(fail(span, &format!("host returned a malformed value for `{method}`")));
        }
        Ok(v)
    }

    /// Whether `v` is a value of type `ty`; used to refuse malformed results from the host.
    fn fits(&self, v: &Value, ty: &Ty) -> bool {
        match (v, ty) {
            (Value::Int(_), Ty::Int) | (Value::Float(_), Ty::Float) => true,
            (Value::Bool(_), Ty::Bool) | (Value::Unit, Ty::Unit) => true,
            (Value::Str(_), Ty::Str) | (Value::Bytes(_), Ty::Bytes) => true,
            (Value::List(vals), Ty::List(t)) => vals.iter().all(|v| self.fits(v, t)),
            (Value::Map(m), Ty::Map(k, t)) => m
                .iter()
                .all(|(key, v)| self.fits(&key.to_value(), k) && self.fits(v, t)),
            (Value::HashMap(m), Ty::HashMap(k, t)) => m
                .iter()
                .all(|(key, v)| self.fits(&key.to_value(), k) && self.fits(v, t)),
            (Value::Enum(EnumRef::Result, i, vals), Ty::Result(ok, e)) if vals.len() == 1 => match i {
                0 => self.fits(&vals[0], ok),
                1 => self.fits(&vals[0], e),
                _ => false,
            },
            (Value::Enum(EnumRef::Option, i, vals), Ty::Option(t)) => match (i, vals.as_slice()) {
                (0, []) => true,
                (1, [v]) => self.fits(v, t),
                _ => false,
            },
            (Value::Enum(EnumRef::User(en), i, vals), Ty::Enum(id)) if en == id => {
                let Some((_, payload)) = self.m.enums[id.0 as usize].variants.get(*i) else {
                    return false;
                };
                vals.len() == payload.len() && vals.iter().zip(payload).all(|(v, t)| self.fits(v, t))
            }
            (Value::Struct(sid, vals), Ty::Struct(id)) if sid == id => {
                let fields = &self.m.structs[id.0 as usize].fields;
                vals.len() == fields.len() && vals.iter().zip(fields).all(|(v, (_, t))| self.fits(v, t))
            }
            _ => false,
        }
    }

    /// A built-in method. A receiver that is part of a local is read in place, unless the
    /// arguments could change the local, which a copy taken first would not see.
    #[inline(never)]
    fn builtin(&mut self, b: Builtin, recv: &'a Expr, args: &'a [Expr], span: Span) -> Res {
        self.builtin_with(b, recv, args, span, None)
    }

    /// `text.decode_data(k)` (P18), a value of `e`'s type read from a case's text: its own
    /// profile row, as compiled code's `rt_decode` call.
    fn decode_data(&mut self, text: &'a Expr, k: &'a Expr, e: &'a Expr) -> Res {
        let (Value::Str(s), Value::Int(k)) = (self.expr(text)?, self.expr(k)?) else {
            unreachable!("made by prop::data_entry")
        };
        let b = Builtin::StrDecodeData;
        let row = match self.profiling(b) {
            true => Some(
                self.caps
                    .profile()
                    .expect("profiling")
                    .row(&crate::profile::builtin_name(b)),
            ),
            false => None,
        };
        self.enter_at(row);
        let v = crate::prop::decode(self.m, &e.ty, &s, k).map_err(|msg| fail(e.span, msg));
        self.exit_row(row);
        v
    }

    /// Whether a call to `b` is a profile row now (P10).
    fn profiling(&mut self, b: Builtin) -> bool {
        crate::profile::profiled(b) && self.caps.profile().is_some()
    }

    /// `builtin`, entering profile row `row` once the operands are evaluated and leaving it
    /// when the built-in returns.
    fn builtin_with(&mut self, b: Builtin, recv: &'a Expr, args: &'a [Expr], span: Span, row: Option<usize>) -> Res {
        if takes_fn(b) {
            let recv = self.expr(recv)?;
            let f = self.expr(&args[0])?;
            return self.with_fn(b, recv, &f, span);
        }
        if b == Builtin::StrParseJson {
            let Value::Str(s) = self.expr(recv)? else {
                unreachable!("checked Str");
            };
            self.enter_at(row);
            let v = match crate::json::parse(&s, self.m.json()) {
                Ok(j) => ok(j),
                Err(e) => Value::Enum(EnumRef::Result, 1, vec![Value::Str(e.into())]),
            };
            self.exit_row(row);
            return Ok(v);
        }
        if b == Builtin::JsonWith {
            let Value::Enum(en, i, mut p) = self.expr(recv)? else {
                unreachable!("checked Json");
            };
            let (Some(Value::Str(k)), Some(v)) = self.arg(args)? else {
                unreachable!("checked arguments");
            };
            if i != crate::json::OBJ {
                let name = &self.m.enums[self.m.json().0 as usize].variants[i].0;
                return Err(fail(
                    span,
                    &format!("`with` on a Json that is not an object: Json::{name}"),
                ));
            }
            let Some(Value::HashMap(m)) = p.first_mut() else {
                unreachable!("Obj's map");
            };
            Rc::make_mut(m).insert(Key::Str(k.to_string()), v);
            return Ok(Value::Enum(en, i, p));
        }
        if b == Builtin::ResultUnwrapErr {
            let Value::Enum(_, i, payload) = self.expr(recv)? else {
                unreachable!("checked Result");
            };
            let v = payload.into_iter().next().expect("a payload");
            if i == 1 {
                return Ok(v);
            }
            return Err(fail(span, &unwrap_err_error(&debug(self.m, &v))));
        }
        if let Builtin::OptionUnwrap | Builtin::OptionExpect | Builtin::ResultUnwrap | Builtin::ResultExpect = b {
            let Value::Enum(en, i, payload) = self.expr(recv)? else {
                unreachable!("checked Option or Result");
            };
            let msg = match self.arg(args)?.0 {
                Some(Value::Str(m)) => Some(m),
                _ => None,
            };
            if i == success(en) {
                return Ok(payload.into_iter().next().expect("a payload"));
            }
            let err = payload.first().map(|e| debug(self.m, e));
            return Err(fail(span, &unwrap_error(msg.as_deref(), err.as_deref())));
        }
        if in_place(recv) && args.iter().all(pure) {
            let start = self.path.len();
            let r = self.builtin_in_place(start, b, recv, args, span, row);
            self.path.truncate(start);
            return r;
        }
        let recv = self.expr(recv)?;
        let args = self.arg(args)?;
        self.enter_at(row);
        let v = builtin(&recv, b, args, span)?;
        self.exit_row(row);
        Ok(v)
    }

    fn builtin_in_place(
        &mut self,
        start: usize,
        b: Builtin,
        recv: &'a Expr,
        args: &'a [Expr],
        span: Span,
        row: Option<usize>,
    ) -> Res {
        let root = self.steps(recv, start)?;
        let args = self.arg(args)?;
        self.enter_at(row);
        let v = builtin(&self.view(root, &self.path[start..]), b, args, span)?;
        self.exit_row(row);
        Ok(v)
    }

    /// Built-in method `b`, which takes the function value `f`, on `recv`.
    #[inline(never)]
    fn with_fn(&mut self, b: Builtin, recv: Value, f: &Value, span: Span) -> Res {
        use Builtin as B;
        let truth = |v: Value| match v {
            Value::Bool(b) => b,
            _ => unreachable!("checked Bool"),
        };
        Ok(match (b, recv) {
            // `None` is variant 0 of `Option`, `Ok` variant 0 of `Result`.
            (B::OptionMap | B::OptionAndThen, Value::Enum(_, 0, _)) => none(),
            (B::OptionMap, Value::Enum(_, _, mut p)) => some(self.apply(f, [p.remove(0)], span)?),
            (B::OptionAndThen, Value::Enum(_, _, mut p)) => self.apply(f, [p.remove(0)], span)?,
            (B::ResultMap, Value::Enum(_, 0, mut p)) => ok(self.apply(f, [p.remove(0)], span)?),
            (B::ResultMapErr, Value::Enum(_, 1, mut p)) => {
                Value::Enum(EnumRef::Result, 1, vec![self.apply(f, [p.remove(0)], span)?])
            }
            (B::ResultAndThen, Value::Enum(_, 0, mut p)) => self.apply(f, [p.remove(0)], span)?,
            (B::ResultMap | B::ResultMapErr | B::ResultAndThen, r @ Value::Enum(..)) => r,
            (B::OptionUnwrapOrElse, Value::Enum(_, 0, _)) => self.apply(f, [], span)?,
            (B::ResultUnwrapOrElse, Value::Enum(_, 1, mut p)) => self.apply(f, [p.remove(0)], span)?,
            (B::OptionUnwrapOrElse | B::ResultUnwrapOrElse, Value::Enum(_, _, mut p)) => p.remove(0),
            (B::ListMap, Value::List(xs)) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs.iter() {
                    out.push(self.apply(f, [x.clone()], span)?);
                }
                Value::List(Rc::new(out))
            }
            (B::ListFilter, Value::List(xs)) => {
                let mut out = Vec::new();
                for x in xs.iter() {
                    if truth(self.apply(f, [x.clone()], span)?) {
                        out.push(x.clone());
                    }
                }
                Value::List(Rc::new(out))
            }
            (B::ListAny | B::ListAll, Value::List(xs)) => {
                // `any` stops at the first true, `all` at the first false, as Rust's.
                let stop = b == B::ListAny;
                for x in xs.iter() {
                    if truth(self.apply(f, [x.clone()], span)?) == stop {
                        return Ok(Value::Bool(stop));
                    }
                }
                Value::Bool(!stop)
            }
            (B::BytesAny | B::BytesAll, Value::Bytes(bs)) => {
                let stop = b == B::BytesAny;
                for &x in bs.iter() {
                    if truth(self.apply(f, [Value::Int(i64::from(x))], span)?) == stop {
                        return Ok(Value::Bool(stop));
                    }
                }
                Value::Bool(!stop)
            }
            _ => unreachable!("checked receiver of {b:?}"),
        })
    }

    /// The arguments a built-in method may take: at most two.
    fn arg(&mut self, args: &'a [Expr]) -> Result<Args, Box<Stop>> {
        let first = args.first().map(|a| self.expr(a)).transpose()?;
        let second = args.get(1).map(|a| self.expr(a)).transpose()?;
        Ok((first, second))
    }

    /// A field or element: read in place when `e` is part of a local, else from its value.
    #[inline(never)]
    fn read(&mut self, e: &'a Expr) -> Res {
        if in_place(e) {
            let start = self.path.len();
            let r = self
                .steps(e, start)
                .map(|root| self.view(root, &self.path[start..]).into_owned());
            self.path.truncate(start);
            return r;
        }
        match &e.kind {
            ExprKind::Field(base, f) => {
                let Value::Struct(_, mut vals) = self.expr(base)? else {
                    unreachable!("checked field");
                };
                Ok(vals.swap_remove(*f as usize))
            }
            ExprKind::Index(base, index) => {
                let base = self.expr(base)?;
                let i = self.int(index)?;
                let len = match &base {
                    Value::List(vals) => vals.len(),
                    Value::Bytes(b) => b.len(),
                    _ => unreachable!("checked index"),
                };
                let Some(at) = usize::try_from(i).ok().filter(|&i| i < len) else {
                    return Err(out_of_bounds(e.span, i, len));
                };
                Ok(match base {
                    Value::List(vals) => vals[at].clone(),
                    Value::Bytes(b) => Value::Int(i64::from(b[at])),
                    _ => unreachable!("checked index"),
                })
            }
            _ => unreachable!("a field or index"),
        }
    }

    /// Pushes the steps from the root local of `e`, which `in_place` accepts, to `path`,
    /// evaluating and bounds-checking each index in order. Returns the root.
    fn steps(&mut self, e: &'a Expr, start: usize) -> Result<LocalId, Box<Stop>> {
        match &e.kind {
            ExprKind::Local(id) => Ok(*id),
            ExprKind::Field(base, f) => {
                let root = self.steps(base, start)?;
                self.path.push(i64::from(*f));
                Ok(root)
            }
            ExprKind::Index(base, index) => {
                let root = self.steps(base, start)?;
                let i = self.int(index)?;
                let len = match &*self.view(root, &self.path[start..]) {
                    Value::List(vals) => vals.len(),
                    Value::Bytes(b) => b.len(),
                    _ => unreachable!("checked index"),
                };
                if usize::try_from(i).map_or(true, |i| i >= len) {
                    return Err(out_of_bounds(e.span, i, len));
                }
                self.path.push(i);
                Ok(root)
            }
            _ => unreachable!("checked place"),
        }
    }

    /// The part of local `root` that `steps`, already bounds-checked, lead to. A byte is not a
    /// `Value`, so an index into `Bytes` gives a new `Int`.
    fn view(&self, root: LocalId, steps: &[i64]) -> Cow<'_, Value> {
        let mut v = &self.stack[self.base + root.0 as usize];
        for &n in steps {
            v = match v {
                Value::Struct(_, vals) => &vals[n as usize],
                Value::List(vals) => &vals[n as usize],
                Value::Bytes(b) => return Cow::Owned(Value::Int(i64::from(b[n as usize]))),
                _ => unreachable!("checked place"),
            };
        }
        Cow::Borrowed(v)
    }

    /// Fields are evaluated in source order and stored in declaration order.
    #[inline(never)]
    fn struct_lit(&mut self, s: StructId, inits: &'a [(u32, Expr)]) -> Res {
        let mut vals = vec![Value::Unit; inits.len()];
        for (f, x) in inits {
            vals[*f as usize] = self.expr(x)?;
        }
        Ok(Value::Struct(s, vals))
    }

    /// `Some` and `Ok` yield their payload; `None` and `Err` return from the function.
    #[inline(never)]
    fn try_expr(&mut self, x: &'a Expr) -> Res {
        let Value::Enum(en, i, mut payload) = self.expr(x)? else {
            unreachable!("checked operand");
        };
        if i == success(en) {
            return Ok(payload.remove(0));
        }
        Err(Box::new(Stop::Return(Value::Enum(en, i, payload))))
    }

    /// The first arm whose pattern matches runs, with its bindings in their slots.
    #[inline(never)]
    fn match_expr(&mut self, scrut: &'a Expr, arms: &'a [Arm]) -> Res {
        let arm = self.pick(scrut, arms)?;
        let r = self.expr(&arm.body);
        // Dropped as at a block's end.
        self.unbind(&arm.pat);
        r
    }

    /// Moves the parts of `v`, which matches `p`, into `p`'s slots, left to right.
    fn bind(&mut self, p: &Pat, v: Value) {
        match (p, v) {
            (Pat::Bind(id), v) => *self.local(*id) = v,
            (Pat::Or(alts), v) => {
                let alt = alts.iter().find(|a| matches(a, &v)).expect("matched");
                self.bind(alt, v);
            }
            (Pat::Variant(_, ps), Value::Enum(_, _, vs)) => {
                for (p, v) in ps.iter().zip(vs) {
                    self.bind(p, v);
                }
            }
            _ => {}
        }
    }

    fn unbind(&mut self, p: &Pat) {
        match p {
            Pat::Bind(id) => *self.local(*id) = Value::Unit,
            Pat::Variant(_, ps) => ps.iter().for_each(|p| self.unbind(p)),
            // Every alternative binds the same slots.
            Pat::Or(alts) => self.unbind(&alts[0]),
            _ => {}
        }
    }

    /// The arm that matches `scrut`'s value, with that value bound to the arm's slots.
    #[inline(never)]
    fn pick(&mut self, scrut: &'a Expr, arms: &'a [Arm]) -> Result<&'a Arm, Box<Stop>> {
        let v = self.expr(scrut)?;
        let arm = arms.iter().find(|a| matches(&a.pat, &v)).expect("checked exhaustive");
        self.bind(&arm.pat, v);
        Ok(arm)
    }
}

/// Whether `v` matches `p`.
fn matches(p: &Pat, v: &Value) -> bool {
    match (p, v) {
        (Pat::Wild | Pat::Bind(_), _) => true,
        (Pat::Int(a), Value::Int(b)) => a == b,
        (Pat::Str(a), Value::Str(b)) => **a == **b,
        (Pat::Bool(a), Value::Bool(b)) => a == b,
        (Pat::Variant(i, ps), Value::Enum(_, j, vs)) => {
            *i as usize == *j && ps.iter().zip(vs).all(|(p, v)| matches(p, v))
        }
        (Pat::Or(alts), v) => alts.iter().any(|a| matches(a, v)),
        _ => unreachable!("checked pattern"),
    }
}

/// The variant of `Option` or `Result` that `?` and `unwrap_or` unwrap: `Some` or `Ok`.
/// Why `unwrap` or `expect` (message `msg`) stopped, on `None` or on an `Err` shown as `err`;
/// codegen's templates give the same text.
pub fn unwrap_error(msg: Option<&str>, err: Option<&str>) -> String {
    match (msg, err) {
        (None, None) => "called `unwrap` on `None`".to_string(),
        (None, Some(e)) => format!("called `unwrap` on an `Err` value: {}", clip(e)),
        (Some(m), None) => clip(m).into_owned(),
        (Some(m), Some(e)) => format!("{}: {}", clip(m), clip(e)),
    }
}

/// `unwrap_err` on `Ok(v)`: `v` shown as `unwrap` shows an `Err`'s value.
fn unwrap_err_error(v: &str) -> String {
    format!("called `unwrap_err` on an `Ok` value: {}", clip(v))
}

fn success(en: EnumRef) -> usize {
    match en {
        EnumRef::Option => 1,
        _ => 0,
    }
}

/// Whether `e` is a local, or a part of one reached through fields and indexes that cannot
/// change it, so it can be read without a copy.
fn in_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Local(_) => true,
        ExprKind::Field(base, _) => in_place(base),
        ExprKind::Index(base, index) => in_place(base) && pure(index),
        _ => false,
    }
}

/// True when evaluating `e` cannot change a local: only statements, which only blocks hold,
/// and mutating methods do. Calls cannot: a callee has its own locals.
fn pure(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::Unit => true,
        ExprKind::Local(_) | ExprKind::MapNew | ExprKind::FnRef(_) | ExprKind::Closure(..) => true,
        ExprKind::CallValue(f, xs) => pure(f) && xs.iter().all(pure),
        ExprKind::Block(_) | ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Mutate(..) => false,
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => pure(x),
        ExprKind::Contract(_) => false,
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            pure(a) && pure(b)
        }
        ExprKind::Builtin(_, x, xs) => pure(x) && xs.iter().all(pure),
        ExprKind::Call(_, xs) | ExprKind::CapCall(_, _, xs) | ExprKind::List(xs) | ExprKind::Variant(_, _, xs) => {
            xs.iter().all(pure)
        }
        ExprKind::StructLit(_, inits) => inits.iter().all(|(_, x)| pure(x)),
    }
}

/// A `return` ends the call with its value; errors keep unwinding.
fn returned(r: Res) -> Res {
    match r {
        Err(s) => match *s {
            Stop::Return(v) => Ok(v),
            e => Err(Box::new(e)),
        },
        ok => ok,
    }
}

type Args = (Option<Value>, Option<Value>);

fn some(v: Value) -> Value {
    Value::Enum(EnumRef::Option, 1, vec![v])
}

fn ok(v: Value) -> Value {
    Value::Enum(EnumRef::Result, 0, vec![v])
}

/// The built-ins that take a function value, which `Eval::with_fn` runs.
fn takes_fn(b: Builtin) -> bool {
    use Builtin as B;
    matches!(
        b,
        B::OptionMap
            | B::OptionAndThen
            | B::ResultMap
            | B::ResultMapErr
            | B::ResultAndThen
            | B::ListMap
            | B::ListFilter
            | B::ListAny
            | B::ListAll
            | B::BytesAny
            | B::BytesAll
            | B::OptionUnwrapOrElse
            | B::ResultUnwrapOrElse
    )
}

/// `a.min(b)` (`max` false) or `a.max(b)`, as Rust's: a NaN is ignored unless both are. Rust
/// leaves the sign of a zero result open; here `-0.0` is the smaller, as Wasm's `f64.min`.
fn float_min_max(a: f64, b: f64, max: bool) -> f64 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    let a_first = match a == b {
        true => a.is_sign_negative() != max,
        false => (a < b) != max,
    };
    if a_first {
        a
    } else {
        b
    }
}

fn none() -> Value {
    Value::Enum(EnumRef::Option, 0, Vec::new())
}

/// The checked offsets of a `slice` call as a range within `len`, or the out-of-bounds error.
fn slice_range(a: Option<Value>, b: Option<Value>, len: usize, span: Span) -> Result<(usize, usize), Box<Stop>> {
    let (Some(Value::Int(a)), Some(Value::Int(b))) = (a, b) else {
        unreachable!("checked arguments");
    };
    match (usize::try_from(a), usize::try_from(b)) {
        (Ok(x), Ok(y)) if x <= y && y <= len => Ok((x, y)),
        _ => Err(fail(span, &format!("slice {a}..{b} out of bounds for length {len}"))),
    }
}

fn str_arg(arg: Option<Value>) -> Rc<str> {
    match arg {
        Some(Value::Str(s)) => s,
        _ => unreachable!("checked argument"),
    }
}

fn bytes_arg(arg: Option<Value>) -> Rc<Vec<u8>> {
    match arg {
        Some(Value::Bytes(b)) => b,
        _ => unreachable!("checked argument"),
    }
}

/// Built-in method `b` on `recv`, which may be part of a local, with its argument if it takes one.
fn builtin(recv: &Value, b: Builtin, (arg, arg2): Args, span: Span) -> Res {
    use Builtin as B;
    Ok(match (b, recv) {
        (B::IntToStr, Value::Int(n)) => Value::Str(n.to_string().into()),
        (B::StrLen, Value::Str(s)) => Value::Int(s.len() as i64),
        (B::StrToBytes, Value::Str(s)) => Value::Bytes(Rc::new(s.as_bytes().to_vec())),
        (B::StrSplit, Value::Str(s)) => {
            let sep = str_arg(arg);
            if sep.is_empty() {
                return Err(fail(
                    span,
                    "`split` needs a non-empty separator; to split into characters, use `s.chars()`",
                ));
            }
            Value::List(s.split(&*sep).map(|p| Value::Str(p.into())).collect::<Vec<_>>().into())
        }
        (B::StrLines, Value::Str(s)) => Value::List(s.lines().map(|l| Value::Str(l.into())).collect::<Vec<_>>().into()),
        (B::StrChars, Value::Str(s)) => Value::List(
            s.chars()
                .map(|c| Value::Str(c.to_string().into()))
                .collect::<Vec<_>>()
                .into(),
        ),
        (B::StrTrim, Value::Str(s)) => Value::Str(s.trim().into()),
        (B::StrContains, Value::Str(s)) => Value::Bool(s.contains(&*str_arg(arg))),
        (B::StrStartsWith, Value::Str(s)) => Value::Bool(s.starts_with(&*str_arg(arg))),
        (B::StrEndsWith, Value::Str(s)) => Value::Bool(s.ends_with(&*str_arg(arg))),
        (B::StrStripPrefix, Value::Str(s)) => match s.strip_prefix(&*str_arg(arg)) {
            Some(r) => some(Value::Str(r.into())),
            None => none(),
        },
        (B::StrStripSuffix, Value::Str(s)) => match s.strip_suffix(&*str_arg(arg)) {
            Some(r) => some(Value::Str(r.into())),
            None => none(),
        },
        (B::StrFind, Value::Str(s)) => match s.find(&*str_arg(arg)) {
            Some(i) => some(Value::Int(i as i64)),
            None => none(),
        },
        (B::StrReplace, Value::Str(s)) => Value::Str(s.replace(&*str_arg(arg), &str_arg(arg2)).into()),
        (B::ListContains, Value::List(v)) => Value::Bool(v.contains(&arg.expect("checked argument"))),
        (B::StrParseInt, Value::Str(s)) => match s.parse::<i64>() {
            Ok(n) => some(Value::Int(n)),
            Err(_) => none(),
        },
        (B::BytesLen, Value::Bytes(b)) => Value::Int(b.len() as i64),
        (B::BytesToStr, Value::Bytes(b)) => match std::str::from_utf8(b) {
            Ok(s) => Value::Str(s.into()),
            Err(_) => return Err(fail(span, "invalid UTF-8")),
        },
        (B::BytesTryToStr, Value::Bytes(b)) => match std::str::from_utf8(b) {
            Ok(s) => some(Value::Str(s.into())),
            Err(_) => none(),
        },
        (B::StrRfind, Value::Str(s)) => match s.rfind(&*str_arg(arg)) {
            Some(i) => some(Value::Int(i as i64)),
            None => none(),
        },
        (B::BytesFind, Value::Bytes(h)) => match crate::conv::find(h, &bytes_arg(arg)) {
            Some(i) => some(Value::Int(i as i64)),
            None => none(),
        },
        (B::BytesRfind, Value::Bytes(h)) => match crate::conv::rfind(h, &bytes_arg(arg)) {
            Some(i) => some(Value::Int(i as i64)),
            None => none(),
        },
        (B::BytesSplit, Value::Bytes(v)) => {
            let sep = bytes_arg(arg);
            if sep.is_empty() {
                return Err(fail(span, crate::conv::EMPTY_BYTES_SEPARATOR));
            }
            let parts = crate::conv::split(v, &sep)
                .into_iter()
                .map(|p| Value::Bytes(Rc::new(p.to_vec())));
            Value::List(parts.collect::<Vec<_>>().into())
        }
        (B::BytesLines, Value::Bytes(v)) => {
            let parts = crate::conv::lines(v).map(|p| Value::Bytes(Rc::new(p.to_vec())));
            Value::List(parts.collect::<Vec<_>>().into())
        }
        (B::BytesToStrLossy, Value::Bytes(v)) => Value::Str(String::from_utf8_lossy(v).into()),
        (B::ListLen, Value::List(v)) => Value::Int(v.len() as i64),
        (B::MapLen, Value::Map(m)) => Value::Int(m.len() as i64),
        (B::MapKeys, Value::Map(m)) => Value::List(m.keys().map(Key::to_value).collect::<Vec<_>>().into()),
        (B::MapGet, Value::Map(m)) => match m.get(&Key::from_value(arg.expect("checked argument"))) {
            Some(v) => some(v.clone()),
            None => none(),
        },
        (B::MapLen, Value::HashMap(m)) => Value::Int(m.len() as i64),
        (B::MapKeys, Value::HashMap(m)) => Value::List(m.keys().map(Key::to_value).collect::<Vec<_>>().into()),
        (B::MapGet, Value::HashMap(m)) => match m.get(&Key::from_value(arg.expect("checked argument"))) {
            Some(v) => some(v.clone()),
            None => none(),
        },
        (B::OptionUnwrapOr | B::ResultUnwrapOr, Value::Enum(en, i, payload)) => {
            if *i == success(*en) {
                payload[0].clone()
            } else {
                arg.expect("checked argument")
            }
        }
        (B::OptionIsSome, Value::Enum(_, i, _)) => Value::Bool(*i == 1),
        (B::OptionIsNone, Value::Enum(_, i, _)) => Value::Bool(*i == 0),
        (B::ResultIsOk, Value::Enum(_, i, _)) => Value::Bool(*i == 0),
        (B::ResultIsErr, Value::Enum(_, i, _)) => Value::Bool(*i == 1),
        (B::ResultOk, Value::Enum(_, i, payload)) => {
            if *i == 0 {
                some(payload[0].clone())
            } else {
                none()
            }
        }
        (B::ResultErr, Value::Enum(_, i, payload)) => {
            if *i == 1 {
                some(payload[0].clone())
            } else {
                none()
            }
        }
        (B::IntToFloat, Value::Int(n)) => Value::Float(*n as f64),
        (B::StrParseFloat, Value::Str(s)) => match s.parse::<f64>() {
            Ok(x) => some(Value::Float(x)),
            Err(_) => none(),
        },
        (B::FloatToStr, Value::Float(x)) => Value::Str(x.to_string().into()),
        (B::FloatToInt, Value::Float(x)) => {
            // `i64::MIN` is exactly -2^63; 2^63 is the first value above `i64::MAX`.
            let t = x.trunc();
            if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
                some(Value::Int(t as i64))
            } else {
                none()
            }
        }
        (B::FloatAbs, Value::Float(x)) => Value::Float(x.abs()),
        (B::FloatFloor, Value::Float(x)) => Value::Float(x.floor()),
        (B::FloatCeil, Value::Float(x)) => Value::Float(x.ceil()),
        (B::FloatRound, Value::Float(x)) => Value::Float(x.round()),
        (B::FloatSqrt, Value::Float(x)) => Value::Float(x.sqrt()),
        (B::FloatLn, Value::Float(x)) => Value::Float(crate::fmath::ln(*x)),
        (B::FloatExp, Value::Float(x)) => Value::Float(crate::fmath::exp(*x)),
        (B::FloatIsNan, Value::Float(x)) => Value::Bool(x.is_nan()),
        (B::FloatIsFinite, Value::Float(x)) => Value::Bool(x.is_finite()),
        (B::FloatIsInfinite, Value::Float(x)) => Value::Bool(x.is_infinite()),
        (B::StrSlice, Value::Str(s)) => {
            let (a, b) = slice_range(arg, arg2, s.len(), span)?;
            match s.get(a..b) {
                Some(p) => Value::Str(p.into()),
                None => return Err(fail(span, &format!("slice {a}..{b} is not on a character boundary"))),
            }
        }
        (B::BytesSlice, Value::Bytes(v)) => {
            let (a, b) = slice_range(arg, arg2, v.len(), span)?;
            Value::Bytes(Rc::new(v[a..b].to_vec()))
        }
        (B::OptionOkOr, Value::Enum(_, i, payload)) => {
            if *i == 1 {
                Value::Enum(EnumRef::Result, 0, vec![payload[0].clone()])
            } else {
                Value::Enum(EnumRef::Result, 1, vec![arg.expect("checked argument")])
            }
        }
        (B::ListSlice, Value::List(v)) => {
            let (a, b) = slice_range(arg, arg2, v.len(), span)?;
            Value::List(Rc::new(v[a..b].to_vec()))
        }
        (B::ListJoin, Value::List(v)) => {
            let parts: Vec<&str> = (v.iter())
                .map(|x| match x {
                    Value::Str(s) => &**s,
                    _ => unreachable!("checked List<Str>"),
                })
                .collect();
            Value::Str(parts.join(&*str_arg(arg)).into())
        }
        (B::BytesUtf8ValidUpTo, Value::Bytes(v)) => Value::Int(crate::conv::utf8_valid_up_to(v) as i64),
        (B::BytesReverse, Value::Bytes(v)) => Value::Bytes(Rc::new(v.iter().rev().copied().collect())),
        (B::StrByteAt, Value::Str(s)) => {
            let Some(Value::Int(i)) = arg else {
                unreachable!("checked argument")
            };
            match usize::try_from(i).ok().and_then(|k| s.as_bytes().get(k)) {
                Some(c) => Value::Int(i64::from(*c)),
                None => return Err(out_of_bounds(span, i, s.len())),
            }
        }
        (B::IntWithin, Value::Int(x)) => {
            let (Some(Value::Int(lo)), Some(Value::Int(hi))) = (arg, arg2) else {
                unreachable!("checked arguments")
            };
            match crate::conv::within(*x, lo, hi) {
                Some(r) => Value::Int(r),
                None => {
                    let text = crate::conv::WITHIN_EMPTY.replace("{a}", &lo.to_string());
                    return Err(fail(span, &text.replace("{b}", &hi.to_string())));
                }
            }
        }
        (B::StrIntoAlphabet, Value::Str(s)) => match crate::conv::into_alphabet(s, &str_arg(arg)) {
            Ok(r) => Value::Str(r.into()),
            Err(crate::conv::AlphabetErr::Empty) => return Err(fail(span, crate::conv::ALPHABET_EMPTY)),
            Err(crate::conv::AlphabetErr::Size) => return Err(fail(span, crate::conv::ALPHABET_SIZE)),
        },
        (B::IntToBeBytes | B::IntToLeBytes, Value::Int(x)) => {
            let Some(Value::Int(n)) = arg else {
                unreachable!("checked argument")
            };
            use crate::conv::{BeErr, TO_BE_COUNT, TO_BE_FIT, TO_LE_COUNT, TO_LE_FIT};
            let (r, count, fit) = match b {
                B::IntToBeBytes => (crate::conv::to_be_bytes(*x, n), TO_BE_COUNT, TO_BE_FIT),
                _ => (crate::conv::to_le_bytes(*x, n), TO_LE_COUNT, TO_LE_FIT),
            };
            let text = match r {
                Ok(b) => return Ok(Value::Bytes(Rc::new(b))),
                Err(BeErr::Count) => count,
                Err(_) => fit,
            };
            return Err(fail(
                span,
                &text.replace("{a}", &x.to_string()).replace("{b}", &n.to_string()),
            ));
        }
        (B::BytesBeInt | B::BytesLeInt, Value::Bytes(v)) => {
            let (Some(Value::Int(at)), Some(Value::Int(n))) = (arg, arg2) else {
                unreachable!("checked arguments")
            };
            use crate::conv::{BeErr, BE_INT_BOUNDS, BE_INT_COUNT, LE_INT_BOUNDS, LE_INT_COUNT};
            let (r, count, bounds) = match b {
                B::BytesBeInt => (crate::conv::be_int(v, at, n), BE_INT_COUNT, BE_INT_BOUNDS),
                _ => (crate::conv::le_int(v, at, n), LE_INT_COUNT, LE_INT_BOUNDS),
            };
            let text = match r {
                Ok(r) => return Ok(Value::Int(r)),
                Err(BeErr::Count) => count,
                Err(_) => bounds,
            };
            let text = text.replace("{a}", &at.to_string()).replace("{b}", &n.to_string());
            return Err(fail(span, &text.replace("{c}", &v.len().to_string())));
        }
        (B::BytesCrc32, Value::Bytes(v)) => {
            let Some(Value::Int(crc)) = arg else {
                unreachable!("checked argument")
            };
            match crate::conv::crc32(v, crc) {
                Some(r) => Value::Int(r),
                None => return Err(fail(span, &crate::conv::CRC32_START.replace("{a}", &crc.to_string()))),
            }
        }
        (B::IntAbs, Value::Int(a)) => Value::Int(a.checked_abs().ok_or_else(|| fail(span, "Int overflow"))?),
        (B::IntIsoUtc, Value::Int(a)) => match crate::conv::iso_utc(*a) {
            Some(s) => Value::Str(s.into()),
            None => return Err(fail(span, &format!("iso_utc of {a}: outside years 0000 to 9999"))),
        },
        // The rest take an `Int` argument.
        (_, Value::Int(a)) => {
            let Some(Value::Int(x)) = arg else {
                unreachable!("checked argument")
            };
            let opt = |r: Option<i64>| r.map_or_else(none, |n| some(Value::Int(n)));
            let shift = |op: &str| match u32::try_from(x) {
                Ok(n) if n < 64 => Ok(n),
                _ => Err(fail(span, &format!("Int.{op}({x}): the count must be 0 to 63"))),
            };
            match b {
                B::IntMin => Value::Int(*a.min(&x)),
                B::IntMax => Value::Int(*a.max(&x)),
                B::IntCheckedAdd => opt(a.checked_add(x)),
                B::IntCheckedSub => opt(a.checked_sub(x)),
                B::IntCheckedMul => opt(a.checked_mul(x)),
                B::IntBitAnd => Value::Int(a & x),
                B::IntBitOr => Value::Int(a | x),
                B::IntBitXor => Value::Int(a ^ x),
                B::IntShl => Value::Int(a << shift("shl")?),
                B::IntShr => Value::Int(a >> shift("shr")?),
                B::IntPow if x < 0 => return Err(fail(span, &format!("Int.pow({x}): the exponent must be 0 or more"))),
                B::IntPow => Value::Int(crate::conv::pow(*a, x).ok_or_else(|| fail(span, "Int overflow"))?),
                B::IntCheckedPow if x < 0 => {
                    return Err(fail(
                        span,
                        &crate::conv::CHECKED_POW_NEGATIVE.replace("{a}", &x.to_string()),
                    ))
                }
                B::IntCheckedPow => opt(crate::conv::pow(*a, x)),
                B::IntCmp => Value::Int(crate::conv::cmp(a, &x)),
                _ => unreachable!("checked method"),
            }
        }
        (B::StrCmp, Value::Str(s)) => Value::Int(crate::conv::cmp(s.as_bytes(), str_arg(arg).as_bytes())),
        (B::StrRepeat, Value::Str(s)) => {
            let Some(Value::Int(n)) = arg else {
                unreachable!("checked argument")
            };
            use crate::conv::{RepeatErr, REPEAT_COUNT, REPEAT_SIZE};
            let text = match crate::conv::repeat(s.as_bytes(), n) {
                Ok(b) => return Ok(Value::Str(String::from_utf8(b).expect("repeated UTF-8").into())),
                Err(RepeatErr::Count) => REPEAT_COUNT,
                Err(RepeatErr::Size) => REPEAT_SIZE,
            };
            return Err(fail(span, &text.replace("{a}", &n.to_string())));
        }
        (B::ListRepeat, Value::List(v)) => {
            let Some(Value::Int(n)) = arg else {
                unreachable!("checked argument")
            };
            use crate::conv::{RepeatErr, LIST_REPEAT_COUNT, LIST_REPEAT_SIZE};
            let text = match crate::conv::list_repeat_len(v.len(), n) {
                Ok(len) => return Ok(Value::List(Rc::new(v.iter().cycle().take(len).cloned().collect()))),
                Err(RepeatErr::Count) => LIST_REPEAT_COUNT,
                Err(RepeatErr::Size) => LIST_REPEAT_SIZE,
            };
            return Err(fail(span, &text.replace("{a}", &n.to_string())));
        }
        (B::BytesFindAny, Value::Bytes(v)) => {
            let (Some(Value::Bytes(set)), Some(Value::Int(from))) = (arg, arg2) else {
                unreachable!("checked arguments")
            };
            match usize::try_from(from) {
                Ok(i) if i <= v.len() => {
                    crate::conv::find_any(v, &set, i).map_or_else(none, |i| some(Value::Int(i as i64)))
                }
                _ => {
                    let text = crate::conv::FIND_ANY_FROM.replace("{a}", &from.to_string());
                    return Err(fail(span, &text.replace("{b}", &v.len().to_string())));
                }
            }
        }
        (B::BytesFindFrom, Value::Bytes(v)) => {
            let (Some(Value::Bytes(n)), Some(Value::Int(at))) = (arg, arg2) else {
                unreachable!("checked arguments")
            };
            match usize::try_from(at) {
                Ok(i) if i <= v.len() => {
                    crate::conv::find_from(v, &n, i).map_or_else(none, |i| some(Value::Int(i as i64)))
                }
                _ => {
                    let text = crate::conv::FIND_FROM_AT.replace("{a}", &at.to_string());
                    return Err(fail(span, &text.replace("{b}", &v.len().to_string())));
                }
            }
        }
        (B::StrUrlEncode, Value::Str(s)) => Value::Str(crate::conv::url_encode(s.as_bytes()).into()),
        (B::StrUrlDecode | B::StrFormDecode, Value::Str(s)) => {
            let decode = if b == B::StrUrlDecode {
                crate::conv::url_decode
            } else {
                crate::conv::form_decode
            };
            match decode(s.as_bytes()).and_then(|b| String::from_utf8(b).ok()) {
                Some(d) => some(Value::Str(d.into())),
                None => none(),
            }
        }
        (B::StrPadStart, Value::Str(s)) => {
            let (Some(Value::Int(width)), Some(Value::Str(fill))) = (arg, arg2) else {
                unreachable!("checked arguments")
            };
            use crate::conv::{PadErr, PAD_CUT, PAD_FILL, PAD_WIDTH};
            match crate::conv::pad_start(s.as_bytes(), width, fill.as_bytes()) {
                Ok(b) => Value::Str(String::from_utf8(b).expect("cut on a boundary").into()),
                Err(PadErr::Width) => return Err(fail(span, &PAD_WIDTH.replace("{a}", &width.to_string()))),
                Err(PadErr::Fill) => return Err(fail(span, PAD_FILL)),
                Err(PadErr::Cut) => return Err(fail(span, PAD_CUT)),
            }
        }
        (B::BytesToBase64 | B::BytesToBase64Url, Value::Bytes(v)) => {
            Value::Str(crate::conv::to_base64(v, b == B::BytesToBase64Url).into())
        }
        (B::StrFromBase64 | B::StrFromBase64Url, Value::Str(s)) => {
            match crate::conv::from_base64(s.as_bytes(), b == B::StrFromBase64Url) {
                Some(v) => some(Value::Bytes(Rc::new(v))),
                None => none(),
            }
        }
        (B::HeadersGet, Value::List(lines)) => {
            let name = str_arg(arg);
            let value = lines.iter().find_map(|l| match l {
                Value::Str(l) => crate::conv::header_value(l.as_bytes(), name.as_bytes()),
                _ => unreachable!("checked List<Str>"),
            });
            value.map_or_else(none, |v| some(Value::Str(String::from_utf8_lossy(v).into())))
        }
        (B::IncomingHeader, Value::Str(name)) => {
            let (Some(Value::List(names)), Some(Value::List(values))) = (arg, arg2) else {
                unreachable!("checked arguments");
            };
            let at = names
                .iter()
                .position(|n| matches!(n, Value::Str(n) if n.eq_ignore_ascii_case(name)));
            match at.and_then(|i| values.get(i)) {
                Some(Value::Str(v)) => {
                    let v = crate::conv::trim_ows(v.as_bytes());
                    some(Value::Str(String::from_utf8_lossy(v).into()))
                }
                _ => none(),
            }
        }
        (B::StrParseIsoUtc, Value::Str(s)) => match crate::conv::parse_iso_utc(s.as_bytes()) {
            Some(n) => some(Value::Int(n)),
            None => none(),
        },
        (B::FloatMin | B::FloatMax, Value::Float(a)) => match arg {
            Some(Value::Float(x)) => Value::Float(float_min_max(*a, x, b == B::FloatMax)),
            _ => unreachable!("checked argument"),
        },
        (B::StrToLowercase, Value::Str(s)) => Value::Str(s.to_lowercase().into()),
        (B::StrToUppercase, Value::Str(s)) => Value::Str(s.to_uppercase().into()),
        (B::StrIsAlphanumeric, Value::Str(s)) => Value::Bool(crate::conv::is_alphanumeric(s)),
        (B::StrSha256, Value::Str(s)) => Value::Bytes(Rc::new(crate::digest::sha256(s.as_bytes()).to_vec())),
        (B::BytesSha256, Value::Bytes(v)) => Value::Bytes(Rc::new(crate::digest::sha256(v).to_vec())),
        (B::Sha256Update, Value::Struct(s, state)) => {
            let Some(Value::Bytes(data)) = arg else {
                unreachable!("checked argument")
            };
            let mut h = sha256_state(state, span)?;
            h.update(&data);
            sha256_value(*s, &h)
        }
        (B::Sha256Finish, Value::Struct(_, state)) => {
            Value::Bytes(Rc::new(sha256_state(state, span)?.finish().to_vec()))
        }
        (B::BytesToHex, Value::Bytes(v)) => Value::Str(crate::digest::to_hex(v).into()),
        (B::StrFromHex, Value::Str(s)) => match crate::digest::from_hex(s.as_bytes()) {
            Some(b) => some(Value::Bytes(Rc::new(b))),
            None => none(),
        },
        (B::StrCtEq, Value::Str(s)) => Value::Bool(crate::digest::ct_eq(s.as_bytes(), str_arg(arg).as_bytes())),
        (B::BytesCtEq, Value::Bytes(v)) => match arg {
            Some(Value::Bytes(w)) => Value::Bool(crate::digest::ct_eq(v, &w)),
            _ => unreachable!("checked argument"),
        },
        (B::JsonToJson, j) => Value::Str(crate::json::encode(j).into()),
        (B::JsonGet, Value::Enum(_, i, p)) => match (*i, &p[..]) {
            (crate::json::OBJ, [Value::HashMap(m)]) => match m.get(&Key::Str(str_arg(arg).to_string())) {
                Some(v) => some(v.clone()),
                None => none(),
            },
            _ => none(),
        },
        (B::JsonAt, Value::Enum(_, i, p)) => match (*i, &p[..], arg) {
            (crate::json::ARR, [Value::List(xs)], Some(Value::Int(k))) => {
                match usize::try_from(k).ok().and_then(|k| xs.get(k)) {
                    Some(v) => some(v.clone()),
                    None => none(),
                }
            }
            _ => none(),
        },
        (B::JsonAsStr | B::JsonAsInt | B::JsonAsFloat | B::JsonAsBool | B::JsonAsList | B::JsonAsMap, j) => {
            let want = match b {
                B::JsonAsStr => crate::json::STR,
                B::JsonAsInt => crate::json::NUM,
                B::JsonAsFloat => crate::json::FLOAT,
                B::JsonAsBool => crate::json::BOOL,
                B::JsonAsList => crate::json::ARR,
                _ => crate::json::OBJ,
            };
            json_as(j, want)
        }
        // `j.get(k).and_then(|x| x.as_*())`.
        (B::JsonGetStr | B::JsonGetInt | B::JsonGetFloat | B::JsonGetBool | B::JsonGetList, Value::Enum(_, i, p)) => {
            let want = match b {
                B::JsonGetStr => crate::json::STR,
                B::JsonGetInt => crate::json::NUM,
                B::JsonGetFloat => crate::json::FLOAT,
                B::JsonGetBool => crate::json::BOOL,
                _ => crate::json::ARR,
            };
            match (*i, &p[..]) {
                (crate::json::OBJ, [Value::HashMap(m)]) => match m.get(&Key::Str(str_arg(arg).to_string())) {
                    Some(v) => json_as(v, want),
                    None => none(),
                },
                _ => none(),
            }
        }
        // `SqlValue`: `Null`, `Int`, `Float`, `Text`, `Blob`; no coercion.
        (B::SqlIsNull, Value::Enum(_, i, _)) => Value::Bool(*i == 0),
        (B::SqlAsInt | B::SqlAsFloat | B::SqlAsStr | B::SqlAsBytes, Value::Enum(_, i, p)) => {
            let want = match b {
                B::SqlAsInt => 1,
                B::SqlAsFloat => 2,
                B::SqlAsStr => 3,
                _ => 4,
            };
            match *i == want {
                true => some(p[0].clone()),
                false => none(),
            }
        }
        (B::IoErrToStr | B::HttpErrToStr | B::WebErrToStr | B::KvErrToStr | B::DbErrToStr, Value::Enum(_, v, p)) => {
            use crate::conv::ErrPayload;
            let e = [
                B::IoErrToStr,
                B::HttpErrToStr,
                B::WebErrToStr,
                B::KvErrToStr,
                B::DbErrToStr,
            ]
            .iter()
            .position(|&x| x == b)
            .expect("an error enum");
            let payload = match p.first() {
                Some(Value::Int(n)) => ErrPayload::Int(*n),
                Some(Value::Str(s)) => ErrPayload::Str(s.as_bytes()),
                _ => ErrPayload::None,
            };
            let text = crate::conv::err_to_str(e, *v, payload);
            Value::Str(String::from_utf8(text).expect("UTF-8 texts").into())
        }
        _ => unreachable!("checked method"),
    })
}

/// `j.as_*()` for variant `want` of `Json` `j`; `as_float` also takes a `Num`.
fn json_as(j: &Value, want: usize) -> Value {
    match j {
        Value::Enum(_, i, p) if *i == want => some(p[0].clone()),
        Value::Enum(_, crate::json::NUM, p) if want == crate::json::FLOAT => match p[..] {
            [Value::Int(n)] => some(Value::Float(n as f64)),
            _ => unreachable!("checked Json"),
        },
        _ => none(),
    }
}

fn unary(op: UnOp, v: Value, span: Span) -> Res {
    match (op, v) {
        (UnOp::Neg, Value::Int(n)) => n
            .checked_neg()
            .map(Value::Int)
            .ok_or_else(|| fail(span, "Int overflow")),
        (UnOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
        (UnOp::FNeg, Value::Float(x)) => Ok(Value::Float(-x)),
        _ => unreachable!("checked operand"),
    }
}

fn binary(op: BinOp, l: Value, r: Value, span: Span) -> Res {
    let int = |n: Option<i64>| n.map(Value::Int).ok_or_else(|| fail(span, "Int overflow"));
    match (l, r) {
        (Value::Int(a), Value::Int(b)) => match op {
            BinOp::Add => int(a.checked_add(b)),
            BinOp::Sub => int(a.checked_sub(b)),
            BinOp::Mul => int(a.checked_mul(b)),
            BinOp::Div | BinOp::Rem if b == 0 => Err(fail(span, "division by zero")),
            BinOp::Div => int(a.checked_div(b)),
            BinOp::Rem => int(a.checked_rem(b)),
            BinOp::Lt => Ok(Value::Bool(a < b)),
            BinOp::Le => Ok(Value::Bool(a <= b)),
            BinOp::Gt => Ok(Value::Bool(a > b)),
            BinOp::Ge => Ok(Value::Bool(a >= b)),
            BinOp::Eq => Ok(Value::Bool(a == b)),
            BinOp::Ne => Ok(Value::Bool(a != b)),
            _ => unreachable!("checked operator"),
        },
        (Value::Float(a), Value::Float(b)) => Ok(match op {
            BinOp::FAdd => Value::Float(a + b),
            BinOp::FSub => Value::Float(a - b),
            BinOp::FMul => Value::Float(a * b),
            BinOp::FDiv => Value::Float(a / b),
            BinOp::FRem => Value::Float(a % b),
            BinOp::FLt => Value::Bool(a < b),
            BinOp::FLe => Value::Bool(a <= b),
            BinOp::FGt => Value::Bool(a > b),
            BinOp::FGe => Value::Bool(a >= b),
            BinOp::Eq => Value::Bool(a == b),
            BinOp::Ne => Value::Bool(a != b),
            _ => unreachable!("checked operator"),
        }),
        (Value::Str(a), Value::Str(b)) => Ok(match op {
            BinOp::Concat => Value::Str([&*a, &*b].concat().into()),
            // Rust's `str` order: by bytes, a prefix first.
            BinOp::Lt => Value::Bool(a < b),
            BinOp::Le => Value::Bool(a <= b),
            BinOp::Gt => Value::Bool(a > b),
            BinOp::Ge => Value::Bool(a >= b),
            BinOp::Eq => Value::Bool(a == b),
            BinOp::Ne => Value::Bool(a != b),
            _ => unreachable!("checked operator"),
        }),
        (a, b) => Ok(Value::Bool((a == b) == (op == BinOp::Eq))),
    }
}
