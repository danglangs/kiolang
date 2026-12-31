mod deps;
mod mcp;
mod proofs;
mod review;

use kio_host::fake::FakeFile;
use kio_host::{
    listen, open_dir, ClockSpec, Diag, FileId, HmacKey, Kio, Limits, LogSink, Origin, RngSpec, SecretValue, Server,
    Shared, Sources, Used, ValueText,
};
use lang::profile::Profile;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// `kio run`'s flags.
const USAGE: &str = "[--grants file] [--dir name=path[:ro]]... [--http name=host[,host..]]... [--http-methods name=POST,PUT,..]... [--http-header name=Header:env:VAR|file:path]... [--kv name=path[:ro]|:memory:]... [--kv-mb mb] [--db name=path[:ro]|:memory:]... [--db-mb mb] [--rng name[=seed:N]]... [--clock name[=fixed:T]]... [--log name=path|-[:json]]... [--hmac name=[hex:|base64:]env:VAR|file:path[:verify]]... [--secret name=env:VAR|file:path]... [--value name=TEXT]... [--fuel n] [--timeout secs] [--memory mb] [--stack kb] [--calls n] [--io mb] [--body-mb mb] [--audit log] [--fuel-profile file] [--listen addr] [--ws-origin origin]... [--host name]... [--kio version[ sha256:hex]] [--contracts] [--json]";

fn main() {
    // The executable is opened before anything else, so a later replacement of its path is not
    // what a `--kio` pin and the audit log's `kio_sha256` hash (REL6).
    kio_host::open_own_exe();
    // The host checks and lowers programs natively, and compiled code runs on this thread's stack
    // up to `--stack`: run on a stack well above the largest `--stack`, not the main thread's.
    let t = std::thread::Builder::new().stack_size(kio_host::RUN_STACK);
    std::process::exit(t.spawn(cli).unwrap().join().unwrap());
}

thread_local! {
    /// `--json`'s object while a command builds it; `None` for plain output.
    static JSON: RefCell<Option<JsonOut>> = const { RefCell::new(None) };
}

/// The object `--json` prints, one line on stdout (product-todo D2).
#[derive(Default)]
struct JsonOut {
    value: Option<String>,
    errors: Vec<serde_json::Value>,
    /// The checker's warnings (LIB16): `{message, hint, file, line, col}` each.
    warnings: Vec<serde_json::Value>,
    report: Vec<String>,
    /// The lines of functions only a test reaches (P8).
    report_tests: Vec<String>,
    /// How many functions the report counts without a line (P8); `null` when none was made.
    hidden: Option<serde_json::Value>,
    diff: Option<serde_json::Value>,
    audit: Option<String>,
    used: Option<Used>,
    /// The dependencies `kio check` loaded through `kio.deps` (PK1).
    deps: Vec<kio_host::Dep>,
    /// `run`: whether the runtime's native code came from the binary, and the cache lookups
    /// (C18, host/src/runtime_cache.rs).
    runtime_cache: Option<serde_json::Value>,
    /// `run`: whether the run checked contract clauses (`--contracts`, H73): `used.contracts`.
    contracts: bool,
    /// `run`: where the grants came from (REL6): `used.grants_sha256` and `used.cli_grants`.
    given: kio_host::Given,
    /// `check --prove` (H81): the solver and each contracted function's obligations.
    proofs: Option<serde_json::Value>,
}

/// `--json`'s report fields from `s` (P8): `report` holds `main`'s section only.
fn set_json_shown(s: &lang::Shown) {
    let hidden = json!({
        "no_capability": s.no_capability,
        "unreached": s.unreached,
        "unreached_with_capability": s.unreached_with_capability,
    });
    set_json(|o| (o.report, o.report_tests, o.hidden) = (s.main.clone(), s.tests.clone(), Some(hidden)));
}

/// Whether output is `--json`'s object.
fn json_out() -> bool {
    JSON.with(|j| j.borrow().is_some())
}

/// Change `--json`'s object; nothing for plain output.
fn set_json(f: impl FnOnce(&mut JsonOut)) {
    JSON.with(|j| j.borrow_mut().as_mut().map(f));
}

/// With `--json` anywhere, the command's output is one JSON object on stdout and nothing else.
fn cli() -> i32 {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `kio test --json` and `kio review --json` print their own objects (T1b, R1a).
    if let [cmd, path, flags @ ..] = &args[..] {
        if cmd == "test" || cmd == "review" {
            let json = flags.iter().any(|a| a == "--json");
            let verbose = flags.iter().any(|a| a == "--verbose");
            let flags: Vec<&str> = (flags.iter().map(String::as_str))
                .filter(|a| *a != "--json" && !(verbose && *a == "--verbose"))
                .collect();
            return match cmd.as_str() {
                "test" => test(path, &flags, json, verbose),
                _ => review::review(path, &flags, json, verbose),
            };
        }
    }
    if !args.iter().any(|a| a == "--json") {
        return command(&args);
    }
    args.retain(|a| a != "--json");
    JSON.with(|j| *j.borrow_mut() = Some(JsonOut::default()));
    let code = command(&args);
    let o = JSON.with(|j| j.borrow_mut().take()).unwrap_or_default();
    let used = o.used.map(|u| {
        let ms = (u.ms * 10.0).round() / 10.0;
        json!({"fuel": u.fuel, "calls": u.calls, "io": u.io, "peak_memory": u.peak_memory, "ms": ms,
            "fuel_model": kio_host::FUEL_MODEL, "wasmtime": kio_host::WASMTIME_VERSION, "engine": kio_host::engine_hash(),
            "contracts": if o.contracts { "on" } else { "off" },
            "kio": kio_host::KIO_VERSION, "kio_sha256": kio_host::kio_sha256().ok(),
            "grants_sha256": o.given.grants_sha256, "cli_grants": o.given.cli_grants})
    });
    // H104: as in the audit `start` line, only when the command line replaced a grant.
    let used = used.map(|mut u| {
        if !o.given.overrode.is_empty() {
            u["overrode"] = json!(o.given.overrode);
        }
        u
    });
    let line = json!({
        "ok": o.errors.is_empty(),
        "value": o.value,
        "errors": o.errors,
        "warnings": o.warnings,
        "report": o.report,
        "report_tests": o.report_tests,
        "hidden": o.hidden,
        "diff": o.diff,
        "audit": o.audit,
        "used": used,
        "runtime_cache": o.runtime_cache,
        "deps": o.deps.iter().map(deps::json).collect::<Vec<_>>(),
        "proofs": o.proofs,
    });
    println!("{line}");
    code
}

fn command(args: &[String]) -> i32 {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["check", path] => check(path, false, None),
        ["check", path, "--all"] => check(path, true, None),
        ["check", path, ref flags @ ..] if flags.contains(&"--prove") => check_prove(path, flags),
        ["check", _, ref flags @ ..] if flags.contains(&"--solver") => {
            fail("`--solver` names the solver `--prove` runs\n  hint: kio check <prog.kio> --prove --solver PATH".into())
        }
        ["check", path, "--base", base] => check_base(path, base, false),
        ["check", path, "--base", base, "--detail"] => check_base(path, base, true),
        ["check", _, "--base", _, ..] => fail(
            "`kio check --base` compares authority without a grants file\n  hint: `kio review NEW --base OLD --grants G` compares and binds G".into(),
        ),
        ["check", path, ref flags @ ..] if flags.contains(&"--grants") => run(path, flags, true),
        ["check", _, ref flags @ ..] if flags.iter().any(|f| GRANT_FLAGS.contains(f)) => {
            let flag = flags.iter().find(|f| GRANT_FLAGS.contains(f)).unwrap();
            fail(format!(
                "`{flag}` needs `--grants FILE`: `kio check` binds grants only from a file\n  hint: give `--grants FILE` first (an empty file works); the flags after it replace or add to its grants"
            ))
        }
        ["mcp", ..] if json_out() => {
            fail("`--json` reports one run or check; `kio mcp` serves many\n  hint: drop --json".into())
        }
        ["mcp", ref flags @ ..] => mcp::command(flags),
        ["deps", ..] if json_out() => fail("`kio deps` prints the lines it changed\n  hint: drop --json".into()),
        ["deps", "pin"] => deps::pin(None),
        ["deps", "pin", root] => deps::pin(Some(root)),
        ["deps", "repin", dir] => deps::repin(dir, false),
        ["deps", "repin", dir, "--check"] => deps::repin(dir, true),
        ["--version"] => {
            println!("kio {} ({})", env!("CARGO_PKG_VERSION"), env!("KIO_COMMIT"));
            0
        }
        ["--version", "--sha256"] => match kio_host::kio_sha256() {
            Ok(sha) => {
                println!("--kio {} sha256:{sha}", kio_host::KIO_VERSION);
                0
            }
            Err(e) => internal(format!("cannot read the running kio: {e}")),
        },
        ["run", path, ref flags @ ..] => run(path, flags, false),
        _ if json_out() => fail(format!(
            "usage: {}",
            HELP.replace("{USAGE}", USAGE).replace("{TEST_USAGE}", TEST_USAGE)
        )),
        _ => {
            let help = HELP.replace("{USAGE}", USAGE).replace("{TEST_USAGE}", TEST_USAGE);
            eprintln!("kio: a capability-typed language; code names what it needs, the operator grants what that is.\n\nusage: {help}");
            2
        }
    }
}

/// The commands, `{USAGE}` standing for `kio run`'s flags.
const HELP: &str = "kio --version [--sha256]\n       kio deps pin [<prog.kio>]\n       kio deps repin <dir> [--check]\n       kio check <prog.kio> [--all | --base <old.kio> [--detail]] [--json]\n       kio check <prog.kio> --prove [--all] [--solver PATH]\n       kio check <prog.kio> --grants <file> [flags]\n       kio mcp [--tools tools.json [--audit log]]\n       kio review <new.kio> --base <old.kio> [--grants file [grant flags]] [--test-grants file] [--requirements file] [--entry file [--entry-grants file [grant flags]] [--entry-test-grants file]].. [--envelope policy] [--seed s] [--mutants n] [--mutations file] [--solver PATH] [--json] [--json-and-page PATH] [--verbose]\n       kio run <prog.kio> {USAGE}\n       kio test <prog.kio> {TEST_USAGE}";

/// A program as read: its `(name, source)` files, root first, named as `lang` takes them
/// (`web.kio` for `mod web;`); the path each was read from and its identity, then `kio.deps`'s
/// when there is one; and the dependencies `kio.deps` loaded (PK1).
#[derive(Clone)]
struct Program {
    files: Vec<(String, String)>,
    paths: Vec<std::path::PathBuf>,
    ids: Vec<FileId>,
    deps: Vec<kio_host::Dep>,
}

impl Program {
    /// File `i`'s path as an error names it: as given for the root, where it was read for a
    /// dependency, its name beside the root for any other module.
    fn shown(&self, i: usize) -> String {
        match self.dep(i) {
            true => self.paths[i].display().to_string(),
            false => self.files[i].0.clone(),
        }
    }

    /// Whether file `i` is a dependency: `kio.deps` loaded it.
    fn dep(&self, i: usize) -> bool {
        (self.deps.iter()).any(|d| format!("{}.kio", d.name) == self.files[i].0)
    }
}

/// The root file, then for each `mod NAME;` line of the root or of a module loaded (L43), once per
/// name, the module: from the path `kio.deps` beside the root gives, if it lists NAME, else
/// `NAME.kio` beside the root. This is operator input, read by the host like the root; the program
/// never sees the filesystem.
/// `path`'s file name must end in `.kio` (RT3c).
fn read_program(path: &str) -> Result<Program, i32> {
    program_name(path)?;
    read_root(path)
}

/// `read_program` without the file name check: a module read as a program's root, whose file
/// `kio.deps` may name anything.
fn read_root(path: &str) -> Result<Program, i32> {
    let (root, root_id) = kio_host::read_source(path.as_ref()).map_err(|e| fail(cannot_read(path, &e)))?;
    load_modules(path, root, root_id)
}

/// A program path whose file name does not end in `.kio` is refused, exit 2 (RT3c): what kio
/// runs is what a review and its tooling recognise as a program by name.
fn program_name(path: &str) -> Result<(), i32> {
    let p = std::path::Path::new(path);
    if p.file_name().is_some_and(|n| n.as_encoded_bytes().ends_with(b".kio")) {
        return Ok(());
    }
    let stem = p.file_stem().map_or("prog".into(), |s| s.to_string_lossy());
    Err(fail(format!(
        "{}: a kio program's file name ends in .kio\n  hint: rename it {}.kio",
        kio_host::escape_line(path),
        kio_host::escape_line(&stem)
    )))
}

/// The program whose root, read from `path` (`root_id` its identity), is `root`: its modules
/// loaded as `read_program` loads them, breadth-first from the root. `path`'s file name must end
/// in `.kio`, as `read_program` requires.
fn with_modules(path: &str, root: String, root_id: FileId) -> Result<Program, i32> {
    program_name(path)?;
    load_modules(path, root, root_id)
}

/// `with_modules` without the file name check.
fn load_modules(path: &str, root: String, root_id: FileId) -> Result<Program, i32> {
    let read = kio_host::read_source;
    let dir = std::path::Path::new(path).parent().unwrap_or(".".as_ref());
    let (listed, pins) = deps::read(dir)?;
    let mut prog = Program {
        files: vec![(path.to_string(), root)],
        paths: vec![path.into()],
        ids: vec![root_id],
        deps: vec![],
    };
    let root = path.to_string();
    let base = std::path::Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let stem = std::path::Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    // An error at the `mod` line `span` of file `i`.
    let refuse = |prog: &Program, i: usize, span: (usize, usize), message: String, hint: String| {
        let (start, end, file, hint) = (span.0 as u32, span.1 as u32, i as u32, Some(hint));
        print_diags(
            prog,
            vec![Diag {
                start,
                end,
                message,
                hint,
                file,
                sides: None,
                call_site: None,
            }],
            "deps",
        );
        Err(2)
    };
    let mut seen = std::collections::HashSet::new();
    let mut i = 0;
    while i < prog.files.len() {
        // The module declaring the names below; `None` for the root.
        let via = (i > 0).then(|| prog.files[i].0.trim_end_matches(".kio").to_string());
        for (name, span) in mod_lines(&prog.files[i].1) {
            // One file, one name: the root is never a module too, nor a module its own.
            if name == stem {
                let msg = format!("`{name}` is the root file; a module cannot declare it");
                return refuse(&prog, i, span, msg, "rename the module or the root".into());
            }
            if via.as_deref() == Some(name.as_str()) {
                let msg = "a module cannot declare itself".to_string();
                return refuse(&prog, i, span, msg, format!("delete `mod {name};`"));
            }
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(line) = listed.iter().find(|l| l.name == name) {
                deps::load(&mut prog, dir, line, (i, span), via.clone())?;
                continue;
            }
            let file = dir.join(format!("{name}.kio"));
            let (src, id) = match (read(&file), &via) {
                (Ok(r), _) => r,
                (Err(e), Some(m)) if e.kind() == std::io::ErrorKind::NotFound => {
                    let msg = format!("{m} declares `mod {name};` but kio.deps has no `{name}` and there is no {name}.kio beside {base}");
                    // `pin` looks beside the declaring module, which helps only outside the root's directory.
                    let pinned = prog.deps.iter().any(|d| d.name == *m);
                    let hint = match (pinned, pins.is_some()) {
                        (true, _) => format!("`kio deps pin {root}` adds it"),
                        (false, true) => format!("add {name}.kio beside {base}, or a line `{name}  PATH` to kio.deps, then `kio deps pin {root}`"),
                        (false, false) => format!("add {name}.kio beside {base}, or create kio.deps beside it with a line `{name}  PATH`, then `kio deps pin {root}`"),
                    };
                    return refuse(&prog, i, span, msg, hint);
                }
                (Err(e), _) => return Err(fail(format!("mod {name}: cannot read {}: {e}", file.display()))),
            };
            prog.files.push((format!("{name}.kio"), src));
            prog.paths.push(file);
            prog.ids.push(id);
        }
        i += 1;
    }
    prog.paths.extend(pins.iter().map(|(p, _)| p.clone()));
    prog.ids.extend(pins.iter().map(|(_, id)| *id));
    Ok(prog)
}

/// Why the source file `path` could not be read.
fn cannot_read(path: &str, e: &std::io::Error) -> String {
    match e.to_string() == kio_host::NOT_REGULAR {
        true => format!("{path} is not a regular file"),
        false => format!("{path}: cannot read: {e}"),
    }
}

/// Each `mod NAME;` item of `root`, as the parser finds it: the name and its byte span. A root
/// that does not parse yields the items it recovers; the checker reports the error.
fn mod_lines(root: &str) -> Vec<(String, (usize, usize))> {
    let items = lang::parse::parse_all(root, 0).items;
    items
        .into_iter()
        .filter_map(|item| match item {
            lang::ast::Item::Mod(name, span) => Some((name, (span.start, span.end))),
            _ => None,
        })
        .collect()
}

/// Whether `name` can name a module.
fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `kio check PATH --prove [--all] [--solver Z3]` (H81): the check, then each contracted
/// function's proofs under its line, and those of the contracts they rest on; exit 1 when an
/// obligation is `refuted`.
fn check_prove(path: &str, flags: &[&str]) -> i32 {
    let (mut all, mut solver) = (false, None);
    let mut it = flags.iter();
    while let Some(f) = it.next() {
        match *f {
            "--prove" => {}
            "--all" => all = true,
            "--solver" => match it.next() {
                Some(p) if solver.is_none() => solver = Some(std::path::Path::new(*p)),
                Some(_) => return fail("`--solver` is given more than once\n  hint: give it once".into()),
                None => return fail("`--solver` needs the z3 binary's path\n  hint: --solver PATH".into()),
            },
            other => {
                return fail(format!(
                    "`kio check --prove` takes --all and --solver, not {other}\n  hint: kio check <prog.kio> --prove [--all] [--solver PATH]"
                ))
            }
        }
    }
    match prove::find(solver) {
        Ok(s) => check(path, all, Some(&s)),
        Err(e) => error("solver", &format!("{e}\n  hint: {}", prove::FIND_HINT)),
    }
}

/// `kio check`'s report, with `prove`'s blocks under their functions' lines (H81): the contracted
/// functions of the root and of its modules beside it (H92; `all`: of its dependencies too), then
/// those of each function whose contract their proofs rest on. Exit 1 when an obligation of any
/// is `refuted`.
fn print_report(prog: &Program, p: &lang::Program, text: &str, all: bool, prove: Option<&prove::Solver>) -> i32 {
    let Some(solver) = prove else {
        if !json_out() {
            println!("{text}");
        }
        return 0;
    };
    let src: Vec<(String, String)> = (0..prog.files.len())
        .map(|i| (prog.shown(i), prog.files[i].1.clone()))
        .collect();
    // Each function proved, with the function whose proof assumed it (`None`: a root).
    let mut funcs: Vec<(String, Option<String>, Vec<proofs::Line>)> = Vec::new();
    // Each function's loops (H102), in `funcs` order.
    let mut loops: Vec<Vec<proofs::LoopRow>> = Vec::new();
    if let Some(mut pr) = proofs::Prover::new(p, solver, &src) {
        let proved: Vec<bool> = (0..prog.files.len()).map(|i| all || !prog.dep(i)).collect();
        let roots: Vec<String> = proofs::roots(p, &proved).into_iter().map(|(f, _)| f).collect();
        for f in &roots {
            funcs.push((f.clone(), None, pr.function(f)));
        }
        for (g, by) in pr.reached(&roots) {
            let lines = pr.function(&g);
            funcs.push((g, Some(by), lines));
        }
        loops = funcs.iter().map(|(f, ..)| pr.loops(f)).collect();
    }
    let refuted = (funcs.iter()).any(|(_, _, ls)| ls.iter().any(|l| l.status == proofs::Status::Refuted));
    if json_out() {
        let fs: Vec<_> = (funcs.iter().zip(&loops))
            .map(|((f, by, ls), lp)| {
                json!({"function": f, "assumed_by": by, "status": proofs::summary(ls).word(), "obligations": proofs::json(&src, solver, ls), "loops": proofs::loops_json(&src, lp)})
            })
            .collect();
        let j = json!({"solver": {"version": solver.version, "path": solver.path.display().to_string(), "sha256": solver.binary_sha256}, "functions": fs});
        set_json(|o| o.proofs = Some(j));
        return i32::from(refuted);
    }
    let mut shown = vec![false; funcs.len()];
    for line in text.lines() {
        println!("{line}");
        let name = line.split_once(" : ").map(|(n, _)| n.trim());
        if let Some(i) = funcs
            .iter()
            .position(|(f, by, _)| by.is_none() && Some(f.as_str()) == name)
        {
            proofs::human(&src, solver, &funcs[i].2)
                .iter()
                .chain(&proofs::termination(&src, &funcs[i].0, &loops[i]))
                .for_each(|l| println!("{l}"));
            shown[i] = true;
        }
    }
    for (((f, by, ls), _), lp) in funcs.iter().zip(&shown).zip(&loops).filter(|((_, s), _)| !**s) {
        match by {
            None => println!("{f} : not reached from `main` or a test"),
            Some(by) => println!("{f} : its contract is assumed by `{by}`'s proof"),
        }
        (proofs::human(&src, solver, ls).iter())
            .chain(&proofs::termination(&src, f, lp))
            .for_each(|l| println!("{l}"));
    }
    match (funcs.is_empty(), proofs::contracted(p).is_empty()) {
        (true, true) => println!("no contracted function to prove"),
        (true, false) => {
            println!("no contracted function to prove outside the dependencies\n  hint: `--all` proves a dependency's contracts too")
        }
        _ => {}
    }
    i32::from(refuted)
}

fn check(path: &str, all: bool, prove: Option<&prove::Solver>) -> i32 {
    let prog = match read_program(path) {
        Ok(p) => p,
        Err(code) => return code,
    };
    // A root with a `pub fn` and no `main` is a library: its report is every `pub fn`'s line (LIB10).
    let items = lang::parse::parse_all(&prog.files[0].1, 0).items;
    let fns = || {
        items
            .iter()
            .filter_map(|i| if let lang::ast::Item::Fn(f) = i { Some(f) } else { None })
    };
    if !fns().any(|f| f.name == "main") && fns().any(|f| f.public && !f.test) {
        return check_library(&prog, all, prove);
    }
    let p = match kio_host::check_program(&prog.files) {
        Ok(p) => p,
        Err(mut diags) => {
            // A file without `main` but with a `pub` item or a test is a module checked alone (L35).
            let stem = std::path::Path::new(path)
                .file_stem()
                .map_or("lib".into(), |s| s.to_string_lossy());
            let public = |item: &lang::ast::Item| match item {
                lang::ast::Item::Fn(f) => f.public || f.test,
                lang::ast::Item::Struct(s) => s.public,
                lang::ast::Item::Enum(e) => e.public,
                lang::ast::Item::Const(c) => c.public,
                lang::ast::Item::Mod(..) => false,
            };
            // A file that declares `mod` is taken for a root without `main` (LIB9); a module may too
            // since L43, and then `kio test` is still the hint that runs its tests.
            let items = lang::parse::parse_all(&prog.files[0].1, 0).items;
            let root = items.iter().any(|i| matches!(i, lang::ast::Item::Mod(..)));
            let hint = match root {
                true => format!("`kio check` needs `fn main() {{ .. }}`; `kio test {path}` runs its tests"),
                false => format!(
                    "a module is checked through a program that declares `mod {stem};`; `kio test {path}` runs its tests"
                ),
            };
            let module = items.iter().any(public);
            for d in diags.iter_mut().filter(|d| module && d.message == "no `main` function") {
                d.hint = Some(hint.clone());
            }
            return print_diags(&prog, diags, "check");
        }
    };
    print_warnings(&prog, &p);
    let text = match (all, json_out()) {
        (true, true) => {
            set_json(|o| o.report = lang::report(&p).lines().map(String::from).collect());
            String::new()
        }
        (true, false) => lang::report(&p),
        (false, true) => {
            set_json_shown(&lang::shown(&p));
            String::new()
        }
        (false, false) => lang::shown_report(&p),
    };
    let code = print_report(&prog, &p, &text, all, prove);
    set_json(|o| o.deps = prog.deps.clone());
    if !json_out() && !prog.deps.is_empty() {
        println!();
        (prog.deps.iter()).for_each(|d| println!("dep {}", deps::line(d)));
    }
    code
}

/// `kio check` on a library: the line of each `pub fn` of the root (`--all` changes only which
/// contracts `--prove` proves).
fn check_library(prog: &Program, all: bool, prove: Option<&prove::Solver>) -> i32 {
    let pairs: Vec<(&str, &str)> = prog.files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    let p = match lang::check_files_for_tests(&pairs, &lang::CapTable::v0()) {
        Ok(p) => p,
        Err(diags) => return print_diags(prog, diags.into_iter().map(Diag::from).collect(), "check"),
    };
    print_warnings(prog, &p);
    let report = lang::library_report(&p);
    set_json(|o| (o.report, o.deps) = (report.lines().map(String::from).collect(), prog.deps.clone()));
    let code = print_report(prog, &p, &report, all, prove);
    if !json_out() {
        if !prog.deps.is_empty() {
            println!();
        }
        (prog.deps.iter()).for_each(|d| println!("dep {}", deps::line(d)));
    }
    code
}

/// Exit 3 when any line adds, and the first line, which names the verdict (H60): when no grant or
/// binding line adds, the functions whose lines do, so a function gaining reach on a grant that
/// already had the method still reads as the failure it is.
fn base_verdict(diff: &lang::report::AuthorityDiff, detail: bool) -> (i32, String) {
    let (lines, funcs) = diff.lines(detail);
    if diff.grant_added || diff.binding_added {
        let hint = if funcs || diff.funcs.is_empty() {
            ""
        } else {
            "; --detail lists each function"
        };
        return (3, format!("authority added (exit 3){hint}"));
    }
    if diff.added {
        // No grant or binding line adds: name the functions whose lines do.
        let names: Vec<&str> = (diff.funcs.iter())
            .filter_map(|l| Some(l.strip_prefix("+ ")?.split_once(": ")?.0))
            .collect();
        let grants = if diff.grants.is_empty() {
            "grants unchanged"
        } else {
            "no grant added"
        };
        let names = names.join(", ");
        return (
            3,
            format!("{grants}; new functions reach: {names} (exit 3: review these)"),
        );
    }
    // A gain a base method covers (P6) is shown but adds nothing; judged by the lines printed.
    let first = if lines.is_empty() {
        "no change in authority"
    } else if lines.iter().any(|l| l.contains(" is covered by ")) {
        "no authority added"
    } else {
        "authority removed only"
    };
    (0, first.into())
}

/// The authority `path` adds over `base` and the authority it drops: exit 3 when any was added
/// (`base_verdict`). The verdict; then one line per changed grant; then, with `detail` or when
/// those lines do not show every change, a blank line and one per changed function.
fn check_base(path: &str, base: &str, detail: bool) -> i32 {
    let (old, new) = match (read_program(base), read_program(path)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(code), _) | (_, Err(code)) => return code,
    };
    let diff = match kio_host::diff_files(&old.files, &new.files) {
        Ok(diff) => diff,
        Err((is_base, diags)) => {
            let (side, prog) = if is_base { ("base", &old) } else { ("new", &new) };
            if !json_out() {
                eprintln!("kio: the {side} program {} does not check", prog.files[0].0);
            }
            return print_diags(prog, diags, "check");
        }
    };
    let (code, first) = base_verdict(&diff, detail);
    if json_out() {
        if let Ok(p) = kio_host::check_program(&new.files) {
            set_json_shown(&lang::shown(&p));
        }
        let deps: Vec<_> = (deps::changes(&old.deps, &new.deps).into_iter())
            .map(|(name, o, n, via)| {
                let mut j = json!({"name": name, "old": o, "new": n});
                if via.is_some() {
                    j["via"] = json!(via);
                }
                j
            })
            .collect();
        let bindings = kio_host::bindings_json(&diff);
        let d = json!({"grants": diff.grants, "funcs": diff.funcs, "bindings": bindings, "added": diff.added, "grants_changed": !diff.grants.is_empty(), "deps": deps});
        set_json(|o| o.diff = Some(d));
        return code;
    }
    println!("{first}");
    let (lines, _) = diff.lines(detail);
    lines.iter().for_each(|l| println!("{l}"));
    // A dependency's new code shows above only through the authority it reaches: name each one.
    let changed = deps::changes(&old.deps, &new.deps);
    if !changed.is_empty() {
        println!();
    }
    for (name, o, n, via) in changed {
        let via = deps::via(&via);
        match (o, n) {
            (Some(o), Some(n)) => println!("dep {name} changed ({} -> {}){via}", deps::short(&o), deps::short(&n)),
            (None, _) => println!("dep {name} added{via}"),
            (_, None) => println!("dep {name} removed{via}"),
        }
    }
    code
}

/// Every flag of `kio run`, each with one value: what a grants file may hold.
const RUN_FLAGS: [&str; 26] = [
    "--dir",
    "--http",
    "--http-methods",
    "--http-header",
    "--kv",
    "--kv-mb",
    "--db",
    "--db-mb",
    "--rng",
    "--clock",
    "--log",
    "--hmac",
    "--secret",
    "--value",
    "--fuel",
    "--timeout",
    "--memory",
    "--stack",
    "--calls",
    "--io",
    "--body-mb",
    "--audit",
    "--listen",
    "--ws-origin",
    "--host",
    "--kio",
];

/// The flags that take one value for the run: in a grants file at most once, and not also on
/// the command line.
const ONCE: [&str; 12] = [
    "--kv-mb",
    "--db-mb",
    "--fuel",
    "--timeout",
    "--memory",
    "--stack",
    "--calls",
    "--io",
    "--body-mb",
    "--audit",
    "--listen",
    "--kio",
];

/// A grants file as read: its path, and the sha256 of its bytes for the audit log (REL6).
#[derive(Clone)]
struct GrantsFile {
    path: String,
    sha256: String,
}

impl std::fmt::Display for GrantsFile {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.path)
    }
}

/// A run's grants as given (REL6): the grants file read, if any, and each flag of the command
/// line beside it (`--grants` aside) as `--flag value`, in order, a long value by its hash.
#[derive(Clone, Default)]
struct Grants {
    file: Option<GrantsFile>,
    cli: Vec<String>,
    /// Each grant name the command line gives over the file's, and the file's line (H104).
    overrode: Overrides,
}

impl Grants {
    /// The audit start line's and `used`'s account of them.
    fn given(&self) -> kio_host::Given {
        kio_host::Given {
            grants_sha256: self.file.as_ref().map(|g| g.sha256.clone()),
            cli_grants: self.cli.clone(),
            overrode: self.overrode.iter().map(|(n, _)| n.clone()).collect(),
        }
    }
}

/// `flags` with `--grants FILE` replaced by the file's flags, ahead of the others, and how they
/// were given. A line is one flag, split at the first space (no quoting: the value is the rest
/// of the line); blank lines and lines starting with `#` are skipped. A `--kio` pin, of the file
/// or the command line, is checked against the running kio here and taken out (REL6): a
/// mismatch is refused before anything is opened. With a pin, `--audit` or `--json`, the running
/// kio is hashed here, before anything runs (`kio_host::kio_sha256`).
fn with_grants(flags: &[&str]) -> Result<(Vec<String>, Grants), i32> {
    let mut path = None;
    let mut rest: Vec<String> = Vec::new();
    for pair in flags.chunks(2) {
        match pair {
            ["--grants", _] if path.is_some() => {
                return Err(fail(
                    "--grants is given twice\n  hint: keep every grant in one file".into(),
                ))
            }
            ["--grants", p] => path = Some(p.to_string()),
            _ => rest.extend(pair.iter().map(|f| f.to_string())),
        }
    }
    let cli: Vec<String> = (rest.chunks(2))
        .map(|p| match p {
            [f, v] if v.len() > 256 => {
                format!(
                    "{f} sha256:{} ({} bytes)",
                    lang::digest::to_hex(&lang::digest::sha256(v.as_bytes())),
                    v.len()
                )
            }
            p => p.join(" "),
        })
        .collect();
    let Some(path) = path else {
        return Ok((
            hashed(pinned(rest, false)?),
            Grants {
                file: None,
                cli,
                overrode: vec![],
            },
        ));
    };
    let (text, sha256) = match read_regular(path.as_ref(), GRANTS_MAX, false) {
        Ok(bytes) => {
            let sha256 = lang::digest::to_hex(&lang::digest::sha256(&bytes));
            let text = String::from_utf8(bytes).map_err(|_| fail(format!("--grants {path}: not UTF-8")))?;
            (text, sha256)
        }
        Err(Unread::TooLarge) => {
            return Err(fail(format!(
                "--grants {path}: over 1 MiB\n  hint: a grants file is one flag a line; name the large values by path"
            )))
        }
        Err(e) => return Err(fail(format!("--grants {path}: {e}"))),
    };
    let (mut out, overrode) = file_flags(&text, &path, &rest)?;
    out.extend(rest);
    let file = Some(GrantsFile { path, sha256 });
    Ok((hashed(pinned(out, true)?), Grants { file, cli, overrode }))
}

/// `flags`, once the running kio is hashed if the audit log or `--json` will name it (a pin
/// hashed it already): at the start, never after the program ran (REL6).
fn hashed(flags: Vec<String>) -> Vec<String> {
    if json_out() || flags.iter().step_by(2).any(|f| f == "--audit") {
        let _ = kio_host::kio_sha256();
    }
    flags
}

/// Where kio's releases are, for a pin's hint.
const RELEASES: &str = "https://github.com/danglangs/kiolang/releases";

/// A `--kio` pin's value: `VERSION` (digits `MAJOR.MINOR.PATCH`) and an optional `sha256:HEX`.
fn parse_pin(value: &str) -> Option<(&str, Option<&str>)> {
    let mut parts = value.split_whitespace();
    let version = parts.next()?;
    let sha = match parts.next() {
        None => None,
        Some(s) => Some(s.strip_prefix("sha256:")?),
    };
    let numeric = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let ok = version.split('.').count() == 3 && version.split('.').all(numeric);
    let hex = sha.is_none_or(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    (ok && hex && parts.next().is_none()).then_some((version, sha))
}

/// Why a `--kio` value (at `at`: `file:line` or `--kio`) is not a pin, if it is not.
fn pin_form(at: &str, value: &str) -> Result<(), i32> {
    match parse_pin(value) {
        Some(_) => Ok(()),
        None => Err(fail(format!(
            "{at}: `--kio {}` is not a kio pin\n  hint: write `--kio VERSION` or `--kio VERSION sha256:HEX` (64 hex digits), as `kio --version --sha256` prints it",
            kio_host::escape_line(value)
        ))),
    }
}

/// `flags` without its `--kio` pin, once the running kio matches it (REL6); `file`, whether the
/// flags start with a grants file's, whose pin line (`GRANTS_LINES`) the messages then name.
fn pinned(flags: Vec<String>, file: bool) -> Result<Vec<String>, i32> {
    let pins: Vec<&str> = (flags.chunks(2))
        .filter(|p| p[0] == "--kio")
        .map(|p| p.get(1).map_or("", String::as_str))
        .collect();
    if pins.len() > 1 {
        return Err(fail("`--kio` is given twice\n  hint: pin one kio".into()));
    }
    let Some(&value) = pins.first() else {
        return Ok(flags);
    };
    let lines = GRANTS_LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let at = match (file, lines.iter().find(|(_, l)| l.starts_with("--kio "))) {
        (true, Some((at, _))) => at.clone(),
        _ => "--kio".to_string(),
    };
    drop(lines);
    pin_form(&at, value)?;
    let (version, sha) = parse_pin(value).unwrap();
    let running = kio_host::kio_sha256();
    let this = match &running {
        Ok(h) => format!("kio {} sha256:{h}", kio_host::KIO_VERSION),
        Err(_) => format!("kio {}", kio_host::KIO_VERSION),
    };
    let want = match sha {
        Some(h) => format!("kio {version} sha256:{}", h.to_ascii_lowercase()),
        None => format!("kio {version}"),
    };
    if version != kio_host::KIO_VERSION {
        return Err(refuse(format!(
            "{at}: this program is pinned to {want}; this is {this}\n  hint: run the pinned kio ({RELEASES}/tag/v{version}), or move the pin once the program checks and its tests pass under this one"
        )));
    }
    let rest = || flags.chunks(2).filter(|p| p[0] != "--kio").flatten().cloned().collect();
    match (sha, running) {
        (None, _) => Ok(rest()),
        (Some(sha), Ok(h)) if h.eq_ignore_ascii_case(sha) => Ok(rest()),
        (Some(_), Ok(_)) => Err(refuse(format!(
            "{at}: this program is pinned to {want}; this is {this}\n  hint: this binary is another build of {version} (a build from source has its own hash): download v{version} from {RELEASES}/tag/v{version} and check that its `kio --version --sha256` prints the pin"
        ))),
        (Some(_), Err(e)) => Err(refuse(format!(
            "{at}: this program is pinned to {want}, and the running kio cannot be read to hash it: {e}\n  hint: run kio from a file it can read, or pin the version alone: `--kio {version}`"
        ))),
    }
}

/// The most bytes of a grants file kio reads.
const GRANTS_MAX: u64 = 1 << 20;

/// Why `read_regular` read nothing.
enum Unread {
    NotRegular,
    TooLarge,
    Io(std::io::Error),
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Unread::NotRegular => write!(f, "not a regular file"),
            Unread::TooLarge => write!(f, "too large"),
            Unread::Io(e) => write!(f, "cannot read: {e}"),
        }
    }
}

/// The contents of the regular file at `path`, at most `max` bytes. Opened without blocking (a
/// FIFO would wait for a writer); anything but a regular file is refused before a read. With
/// `nofollow`, for a file anyone may have placed, neither a symlink as its last component nor a
/// file with other hard links (another name for any file) is read: both seen on the file opened.
fn read_regular(path: &std::path::Path, max: u64, nofollow: bool) -> Result<Vec<u8>, Unread> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut flags = rustix::fs::OFlags::NONBLOCK;
    if nofollow {
        flags |= rustix::fs::OFlags::NOFOLLOW;
    }
    let f = (std::fs::OpenOptions::new().read(true))
        .custom_flags(flags.bits() as i32)
        .open(path)
        .map_err(Unread::Io)?;
    let m = f.metadata().map_err(Unread::Io)?;
    if !m.is_file() || (nofollow && m.nlink() > 1) {
        return Err(Unread::NotRegular);
    }
    let mut bytes = Vec::new();
    f.take(max + 1).read_to_end(&mut bytes).map_err(Unread::Io)?;
    match bytes.len() as u64 > max {
        true => Err(Unread::TooLarge),
        false => Ok(bytes),
    }
}

/// The flags of the grants file `path`, whose contents are `text`, each followed by its value;
/// `rest` is the command line's other flags, which a `ONCE` flag must not repeat and whose
/// grants replace the file's of the same name (H104).
fn grants_flags(text: &str, path: &str, rest: &[String]) -> Result<Vec<String>, i32> {
    file_flags(text, path, rest).map(|(flags, _)| flags)
}

/// Each grant name the command line replaced, with the file's line granting it.
type Overrides = Vec<(String, String)>;

/// The flags that grant a name: on the command line, one replaces the grants file's grant of
/// that name (H104).
const GRANT_FLAGS: [&str; 10] = [
    "--dir", "--http", "--kv", "--db", "--rng", "--clock", "--log", "--hmac", "--secret", "--value",
];

/// The grant name a grant flag or a modifier of one (`--http-methods`, `--http-header`,
/// `--http-record`) names: its value up to the first `=`, or all of it (`--rng r`).
fn grant_name<'a>(flag: &str, value: &'a str) -> Option<&'a str> {
    let named = GRANT_FLAGS.contains(&flag) || ["--http-methods", "--http-header", "--http-record"].contains(&flag);
    named.then(|| value.split_once('=').map_or(value, |(n, _)| n))
}

/// Why a grants-file line dropped for the command line's grant (H104) would be refused, as
/// `run_program` refuses it under `kio run`: its form only, nothing read or opened.
fn dropped_form(flag: &str, value: &str) -> Result<(), i32> {
    if flag == "--http-record" {
        return Err(fail(
            "`--http-record` is not a flag of kio run\n  hint: it records a fake's requests for kio test".into(),
        ));
    }
    let name = match value.split_once('=') {
        Some((n, _)) => n,
        None => value,
    };
    let named = value.contains('=') || matches!(flag, "--rng" | "--clock");
    if named && !name.is_empty() && !is_ident(name) {
        return Err(fail(format!(
            "{flag}: `{}` is not a grant name\n  hint: name the parameter it grants (letters, digits, _): `{flag} name=..`",
            kio_host::escape_line(name)
        )));
    }
    let any = || Origin::parse("https://a.example").expect("a valid origin");
    let spec = value.split_once('=').map(|(_, s)| s);
    let usage = match flag {
        "--http" => match spec {
            Some(o) if !name.is_empty() => {
                let hint = match o.starts_with("fake:") {
                    true => format!("\n  hint: grant a host (--http {name}=https://hooks.example); a fake belongs in the grants file kio test reads"),
                    false => String::new(),
                };
                return Origin::parse(o)
                    .map(|_| ())
                    .map_err(|e| fail(format!("--http {name}={o}: {e}{hint}")));
            }
            _ => "expected name=host or name=host,host,..",
        },
        "--http-methods" => match spec {
            Some(list) if !name.is_empty() && !list.is_empty() => {
                return (any().allow_methods(list)).map_err(|e| fail(format!("--http-methods {value}: {e}")))
            }
            _ => "expected name=GET,POST,..",
        },
        "--http-header" => {
            let mut https = vec![(name.to_string(), any())];
            return (http_header(value, &mut https, &[], &[], true))
                .map_err(|e| refuse(flag_error("--http-header", header_label(value), &e)));
        }
        "--hmac" => {
            return hmac(value, &[], &[], true)
                .map(|_| ())
                .map_err(|e| refuse(flag_error("--hmac", name, &e)))
        }
        "--secret" => {
            return (secret_grant(value, &[], &[], true).map(|_| ()))
                .map_err(|e| refuse(flag_error("--secret", name, &e)))
        }
        "--value" => match spec {
            Some(text) if !name.is_empty() => {
                return (ValueText::new(text.to_string()).map(|_| ()))
                    .map_err(|e| refuse(format!("--value {name}: {e}")))
            }
            _ => "expected name=TEXT",
        },
        "--kv" | "--db" => match spec {
            Some(":memory::ro") => {
                // As `run_program`: a usage error for `--kv`, a refused grant for `--db`.
                let what = if flag == "--kv" { "store" } else { "database" };
                let msg = format!(
                    "{flag} {value}: an in-memory {what} is never read-only\n  hint: drop `:ro`; only this process can write it"
                );
                return Err(if flag == "--kv" { fail(msg) } else { refuse(msg) });
            }
            Some(s) if flag == "--kv" && !name.is_empty() && kio_host::kv::contended(name, s).is_some() => {
                return Err(refuse(kio_host::kv::contended_refusal(value)))
            }
            Some(s) if !name.is_empty() && !s.is_empty() => return Ok(()),
            _ => "expected name=path, name=path:ro or name=:memory:",
        },
        "--rng" | "--clock" if name.is_empty() => "expected a name",
        "--rng" => {
            return RngSpec::parse(spec)
                .map(|_| ())
                .map_err(|e| fail(format!("{flag} {value}: {e}")))
        }
        "--clock" => {
            return ClockSpec::parse(spec)
                .map(|_| ())
                .map_err(|e| fail(format!("{flag} {value}: {e}")))
        }
        "--log" => match spec.map(kio_host::log_split) {
            Some((t, _)) if !name.is_empty() && !t.is_empty() => return Ok(()),
            _ => "expected name=path or name=- (stderr), optionally ending in :json",
        },
        _ if spec.is_some() => return Ok(()),
        _ => "expected name=path or name=path:ro",
    };
    Err(fail(format!("{flag} {value}: {usage}")))
}

/// `grants_flags`, and each grant name the command line `rest` grants that the file grants too,
/// with the file's line granting it (`app.grants:3`). Every line of the file for such a name,
/// the grant and its modifiers, is dropped (H104), once its form is checked: the command line's
/// grant replaces it. A name the file only modifies (`--http-methods`) is kept, as before.
fn file_flags(text: &str, path: &str, rest: &[String]) -> Result<(Vec<String>, Overrides), i32> {
    let mut out: Vec<String> = Vec::new();
    let mut overrode: Overrides = Vec::new();
    // Each line dropped for the command line's grant, by what it sets, and its line number.
    let mut dropped: Vec<(String, usize)> = Vec::new();
    // The names the file grants (not a modifier alone: that one adds to the command line's grant).
    let granted: Vec<&str> = (text.lines())
        .filter_map(|l| l.trim().split_once(' '))
        .filter(|(f, _)| GRANT_FLAGS.contains(f))
        .filter_map(|(f, v)| grant_name(f, v.trim_start()))
        .collect();
    // The names the command line grants itself that the file grants too.
    let cli: Vec<&str> = (rest.chunks(2))
        .filter(|p| GRANT_FLAGS.contains(&p[0].as_str()))
        .filter_map(|p| grant_name(&p[0], p.get(1)?))
        .filter(|n| granted.contains(n))
        .collect();
    (GRANTS_LINES.lock().unwrap_or_else(PoisonError::into_inner)).clear();
    // Each `ONCE` flag in the file and its line.
    let mut once: Vec<(&str, usize)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = format!("{path}:{}", i + 1);
        let (flag, value) = line.split_once(' ').unwrap_or((line, ""));
        // Not shown: a line that is not a flag could be a key pasted by mistake.
        if !flag.starts_with("--") {
            return Err(fail(format!(
                "{at}: not a flag\n  hint: each line is one flag and its value, as on the command line: `--dir data=./data`"
            )));
        }
        if flag == "--grants" {
            return Err(fail(format!(
                "{at}: a grants file cannot name another\n  hint: put those grants in this file"
            )));
        }
        if !RUN_FLAGS.contains(&flag) && flag != "--http-record" {
            return Err(fail(format!(
                "{at}: unknown flag `{flag}`\n  hint: a line is one of `kio run`'s flags: {}, or `--http-record` for kio test",
                RUN_FLAGS.join(" ")
            )));
        }
        let value = value.trim_start();
        if value.is_empty() {
            return Err(fail(format!(
                "{at}: `{flag}` has no value\n  hint: write it after a space: `{flag} value`"
            )));
        }
        if flag == "--kio" {
            pin_form(&at, value)?;
        }
        if ONCE.contains(&flag) {
            if let Some((_, n)) = once.iter().find(|(f, _)| *f == flag) {
                return Err(fail(format!(
                    "`{flag}` is given twice in {path}, lines {n} and {}\n  hint: give it once",
                    i + 1
                )));
            }
            if rest.iter().step_by(2).any(|f| f == flag) {
                return Err(fail(format!(
                    "`{flag}` is given in {at} and on the command line\n  hint: give it in one place"
                )));
            }
            once.push((flag, i + 1));
        }
        if let Some(name) = grant_name(flag, value) {
            if cli.contains(&name) {
                // The file parses the same whatever the command line says.
                dropped_form(flag, value)?;
                // Dropped, but a name given twice in the file is still refused: a second grant
                // line is kept for `bind`'s "given more than once" (exit 1, as before H104).
                let header = value
                    .split_once('=')
                    .and_then(|(_, h)| h.split_once(':'))
                    .map(|(h, _)| h);
                let key = match flag {
                    f if GRANT_FLAGS.contains(&f) => format!("grant `{name}`"),
                    "--http-header" => format!("`--http-header {name}={}`", header.unwrap_or("").to_ascii_lowercase()),
                    _ => format!("`{flag} {name}`"),
                };
                let twice = dropped.iter().find(|(k, _)| *k == key);
                if twice.is_some() && GRANT_FLAGS.contains(&flag) {
                    out.push(flag.into());
                    out.push(value.into());
                    continue;
                }
                if let Some((_, n)) = twice {
                    return Err(fail(format!(
                        "{key} is given twice in {path}, lines {n} and {}\n  hint: give it once",
                        i + 1
                    )));
                }
                dropped.push((key, i + 1));
                if GRANT_FLAGS.contains(&flag) {
                    overrode.push((name.to_string(), at));
                }
                continue;
            }
            // A modifier alone adds to the other place's grant; `--http-methods`
            // takes one list a grant.
            let also = |p: &[String]| p[0] == flag && p.get(1).and_then(|v| grant_name(flag, v)) == Some(name);
            if flag == "--http-methods" && rest.chunks(2).any(also) {
                let replace = match granted.contains(&name) {
                    true => format!("; to replace the file's grant, give `--http {name}=..` on the command line too"),
                    false => String::new(),
                };
                return Err(fail(format!(
                    "`--http-methods {name}` is given in {at} and on the command line\n  hint: list every method in one place{replace}"
                )));
            }
        }
        out.push(flag.into());
        out.push(value.into());
        (GRANTS_LINES.lock().unwrap_or_else(PoisonError::into_inner)).push((at, format!("{flag} {value}")));
    }
    Ok((out, overrode))
}

/// Each line of the grants file read last, as `(file:line, line)`, so a path in one that does
/// not resolve can name it.
static GRANTS_LINES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// `msg`, an error about `path`; when `path` does not exist and a grants-file line names it,
/// instead the line and the path tried. A secret's line (`--hmac`, `--secret`, `--http-header`)
/// is not shown: a key pasted where its path goes would be.
fn grants_path(path: &str, msg: String) -> String {
    let missing = std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let lines = GRANTS_LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((at, line)) = lines.iter().find(|(_, l)| missing && l.contains(path)) else {
        return msg;
    };
    let hint = "hint: a grants file's paths are relative to the working directory, not to the file: run kio where they resolve, or fix the path";
    if ["--hmac ", "--secret ", "--http-header "]
        .iter()
        .any(|f| line.starts_with(f))
    {
        return format!("{at}: nothing at the `file:` path given\n  {hint}");
    }
    let tried = std::env::current_dir().map_or(path.into(), |d| d.join(path).display().to_string());
    format!("{at}: `{line}`: nothing at {tried}\n  {hint}")
}

/// Why the grants file `path` is refused, if it is: the program could change it, and so its own
/// grants for the next run, were it reached through a granted `--dir` (`kio_host::within`;
/// another hard link could be) or the file of a flag in `written` (`--audit`, `--log`, `--kv`,
/// `--db`).
fn grants_refusal(path: &str, dirs: &[Granted], written: &[(String, &str)]) -> Option<String> {
    let changes = "the program could change its own grants for the next run";
    if std::fs::metadata(path).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1) {
        return Some(format!(
            "`--grants {path}` has other hard links; {changes} through one\n  hint: give the grants file no other links"
        ));
    }
    for (d, dir, id) in dirs {
        if kio_host::within(path.as_ref(), *id) {
            return Some(format!(
                "`--grants {path}` is inside `--dir {d}={dir}`; {changes}\n  hint: keep the grants file outside every granted directory"
            ));
        }
    }
    if let Some((flag, _)) = written.iter().find(|(_, f)| same_file(path, f)) {
        return Some(format!(
            "`--grants {path}` is the `{flag}` file; {changes}\n  hint: give the grants file a file of its own"
        ));
    }
    None
}

/// A granted `--dir`: its name, its path as given and the identity of the directory opened for
/// it (or, for `kio check --grants`, which opens nothing, of what the path names now).
type Granted = (String, String, FileId);

/// Whether the granted directory `id` holds `path`, which may not exist yet: compared by
/// identity along `path` resolved (`kio_host::resolve`).
fn holds(id: FileId, path: &str) -> bool {
    kio_host::resolve(path.as_ref()).is_some_and(|r| r.ancestors().any(|a| kio_host::path_id(a).is_ok_and(|i| i == id)))
}

/// Apply one `--http-header name=Header:env:VAR` or `name=Header:file:PATH` to the grant `name`:
/// the value is read now, once. A file's one trailing newline is dropped. The file must be a
/// regular file outside every granted `dirs` (the program could read it) and not the file of a
/// flag in `files` (`--audit`, `--log`, `--fuel-profile`, each store file). Errors never hold
/// the value.
fn http_header(
    spec: &str,
    https: &mut [(String, Origin)],
    dirs: &[Granted],
    files: &[(String, &str)],
    dry: bool,
) -> Result<(), String> {
    let usage = "expected name=Header:env:VAR or name=Header:file:PATH";
    let Some((name, rest)) = spec.split_once('=') else {
        return Err(usage.into());
    };
    let Some((header, source)) = rest.split_once(':') else {
        return Err(usage.into());
    };
    let Some((_, origin)) = https.iter_mut().find(|(n, _)| n == name) else {
        return Err(format!(
            "no `--http {name}=host` grant\n  hint: --http-header adds a header to an Http grant of that name"
        ));
    };
    // Before the value is read: `inject` refuses it too.
    if origin.origins() > 1 {
        return Err(kio_host::inject_on_set(origin.origins()));
    }
    let value = secret(source, usage, "the header's value", dirs, files, dry)?;
    origin.inject(header, value)
}

/// Grant one `--hmac name=env:VAR` or `name=file:PATH`, either ending in `:verify` to refuse
/// `sign`: the key is read now, once, with `--http-header`'s rules (`secret`). Errors never hold
/// the key. `hex:` or `base64:` before the source (H56) decodes its text into the key's bytes:
/// hex digits, two a byte; standard base64 with its padding or base64url without (a JWK `k`).
/// Whitespace around the text is dropped first.
fn hmac(spec: &str, dirs: &[Granted], files: &[(String, &str)], dry: bool) -> Result<(String, HmacKey), String> {
    let usage = "expected name=env:VAR or name=file:PATH, with `:verify` at the end to refuse sign (`hex:` or `base64:` before the source decodes the key)";
    let Some((name, source)) = spec.split_once('=').filter(|(n, _)| !n.is_empty()) else {
        return Err(usage.into());
    };
    let (source, verify_only) = match source.strip_suffix(":verify") {
        Some(s) => (s, true),
        None => (source, false),
    };
    let (encoding, source) = match source.split_once(':') {
        Some((e @ ("hex" | "base64"), s)) => (Some(e), s),
        _ => (None, source),
    };
    let value = secret(source, usage, "the key", dirs, files, dry)?;
    // A file is read only to just past the cap, so longer text would decode cut short: refuse it,
    // from `env:` too, so both sources take the same keys.
    if let Some(e) = encoding.filter(|_| value.len() as u64 > SECRET_MAX) {
        return Err(format!(
            "{source} is over {SECRET_MAX} bytes of {e}\n  hint: use a shorter key: at most 4096 bytes as hex, 6144 as base64"
        ));
    }
    let key = match encoding {
        Some(_) if dry => value.into_bytes(),
        Some("hex") => lang::digest::from_hex(value.trim().as_bytes()).ok_or_else(|| {
            format!("{source} is not hex\n  hint: write the key as hex digits, two a byte, or drop `hex:` to use the text as the key")
        })?,
        Some(_) => {
            let text = value.trim().as_bytes();
            lang::conv::from_base64(text, false).or_else(|| lang::conv::from_base64(text, true)).ok_or_else(|| {
                format!("{source} is not base64\n  hint: write the key as standard base64 with its `=` padding or as base64url without it (a JWK's `k`), or drop `base64:` to use the text as the key")
            })?
        }
        None => value.into_bytes(),
    };
    Ok((name.into(), HmacKey::new(key, verify_only)?))
}

/// Grant one `--secret name=env:VAR` or `name=file:PATH` (H33): the value is read now, once,
/// with `--http-header`'s rules (`secret`). Errors never hold the value.
fn secret_grant(
    spec: &str,
    dirs: &[Granted],
    files: &[(String, &str)],
    dry: bool,
) -> Result<(String, SecretValue), String> {
    let usage = "expected name=env:VAR or name=file:PATH";
    let Some((name, source)) = spec.split_once('=').filter(|(n, _)| !n.is_empty()) else {
        return Err(usage.into());
    };
    let value = secret(source, usage, "the secret", dirs, files, dry)?;
    Ok((name.into(), SecretValue::new(value)?))
}

/// The secret `source` names, `env:VAR` or `file:PATH` (`read_secret`), read once; `usage` for
/// any other form; `what` names it in the hint for an empty one. Errors never hold the value.
/// With `dry` (`kio check --grants`) only the form is checked: nothing is read, and `UNREAD`
/// stands in for the value.
fn secret(
    source: &str,
    usage: &str,
    what: &str,
    dirs: &[Granted],
    files: &[(String, &str)],
    dry: bool,
) -> Result<String, String> {
    let value = match source.split_once(':') {
        Some(("env", var)) if dry && !var.is_empty() && !var.contains(['=', '\0']) => return Ok(UNREAD.into()),
        Some(("file", path)) if dry && !path.is_empty() => return Ok(UNREAD.into()),
        Some(("env", var)) if !var.is_empty() && !var.contains(['=', '\0']) => match std::env::var(var) {
            Ok(v) => v,
            Err(std::env::VarError::NotPresent) => {
                return Err(format!(
                    "`{var}` is not set\n  hint: export {var} in the environment that runs kio, or use file:PATH"
                ))
            }
            Err(std::env::VarError::NotUnicode(_)) => return Err(format!("`{var}` is not UTF-8")),
        },
        Some(("file", path)) if !path.is_empty() => read_secret(path, dirs, files)?,
        _ => return Err(usage.into()),
    };
    if value.trim().is_empty() {
        return Err(format!(
            "{source} is empty or only whitespace\n  hint: set it to {what}"
        ));
    }
    Ok(value)
}

/// The value in the file `path` for `--http-header` or `--hmac`, its one trailing newline
/// dropped. The file must be a regular file outside every granted `dirs` (the program could
/// read it) and not the file of a flag in `files` (`--audit`, `--log`, `--fuel-profile`, each
/// store file). At most `SECRET_MAX` + 2 bytes are read: a longer value is refused by
/// `Origin::inject` and `HmacKey::new`.
fn read_secret(path: &str, dirs: &[Granted], files: &[(String, &str)]) -> Result<String, String> {
    let cannot =
        |e: &dyn std::fmt::Display| format!("cannot read {path}: {e}\n  hint: the file holds the secret alone");
    // A FIFO or device would block or never end: check before opening.
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(cannot(&"not a regular file")),
        Err(e) => return Err(grants_path(path, cannot(&e))),
    }
    // Another name for the file could be inside a granted `--dir`, where the check below misses it.
    if std::fs::metadata(path).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1) {
        return Err(format!(
            "`{path}` has other hard links; the program could read one\n  hint: give kio a key file of its own"
        ));
    }
    for (d, dir, id) in dirs {
        if kio_host::within(path.as_ref(), *id) {
            return Err(format!(
                "`{path}` is inside `--dir {d}={dir}`; the program could read it\n  hint: keep the key outside every granted directory"
            ));
        }
    }
    if let Some((flag, _)) = files.iter().find(|(_, f)| same_file(path, f)) {
        return Err(format!(
            "`{path}` is the `{flag}` file\n  hint: keep the key in a file of its own"
        ));
    }
    let file = std::fs::File::open(path).map_err(|e| cannot(&e))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, SECRET_MAX + 2), &mut bytes).map_err(|e| cannot(&e))?;
    let v = String::from_utf8(bytes).map_err(|_| cannot(&"not UTF-8"))?;
    let v = v.strip_suffix('\n').unwrap_or(&v);
    Ok(v.strip_suffix('\r').unwrap_or(v).to_string())
}

/// What `kio check --grants` passes on for a secret it does not read: a valid header value and key.
const UNREAD: &str = "unread";

/// The most of a secret read from a file (as `Origin::inject` and `HmacKey::new` allow).
const SECRET_MAX: u64 = 8 << 10;

/// `spec` of a `--http-header` as an error may show it: `name=Header`, never what follows the
/// first `:` (or, without one, the `=`), where a value given inline by mistake would be.
fn header_label(spec: &str) -> &str {
    if !spec.contains('=') {
        return "";
    }
    match spec.split_once(':') {
        Some((label, _)) => label,
        None => spec.split('=').next().unwrap_or(""),
    }
}

/// `--flag label: e`, or `--flag: e` for an empty label.
fn flag_error(flag: &str, label: &str, e: &str) -> String {
    if label.is_empty() {
        format!("{flag}: {e}")
    } else {
        format!("{flag} {label}: {e}")
    }
}

/// `kio run`, or with `dry` `kio check --grants`: check the flags and bind them to `main`'s
/// parameters, print the report and stop, reading no secret and opening no granted path.
fn run(path: &str, flags: &[&str], dry: bool) -> i32 {
    // `--contracts` (H73) is a flag of the command line, never of a grants file: whether this
    // run checks every contract clause (default off; `kio test` always does).
    let (mut contracts, mut rest, mut i) = (false, Vec::new(), 0);
    while i < flags.len() {
        if flags[i] == "--contracts" {
            contracts = true;
            i += 1;
            continue;
        }
        rest.extend(flags.get(i..(i + 2).min(flags.len())).into_iter().flatten());
        i += 2;
    }
    let flags = rest;
    let (flags, grants) = match with_grants(&flags) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    let listen = flags.iter().step_by(2).any(|f| *f == "--listen");
    // `check --grants` serves nothing: a server's grants bind with `--json` too (H31).
    if json_out() && !dry && listen {
        return fail("`--json` reports one run; `--listen` serves many\n  hint: drop --json, or drop --listen".into());
    }
    if contracts && dry {
        return fail("`--contracts` is a flag of kio run\n  hint: kio check runs nothing; drop it".into());
    }
    if contracts && listen {
        return fail(
            "`--contracts` is not for --listen: a server builds the program with every clause erased\n  hint: drop --contracts; check the handler's functions with kio test".into(),
        );
    }
    let prog = match read_program(path) {
        Ok(p) => p,
        Err(code) => return code,
    };
    run_program(&prog, &flags, &grants, dry, None, None, contracts)
}

/// One test `kio test` runs through `run_program`: the checked program, the test, and the
/// `Log` grants the flags cannot give (a buffer each).
struct TestRun<'a> {
    program: &'a lang::Program,
    test: &'a lang::TestFn,
    /// The test's report line and authority (`Tests::authority`).
    authority: (String, lang::Authority),
    logs: Vec<(String, LogSink)>,
    /// A property's case: its values, and whether it runs in the interpreter (test builds only).
    case: Option<(lang::prop::Case, bool)>,
    /// The grants file's fakes for this test's `Http` parameters (`Origin::fake`), by name.
    fakes: Vec<(String, Origin)>,
    /// The engine every run of this `kio test` compiles on (`Tests::engine`).
    engine: &'a Shared,
    /// Where a compiled run's profile goes (`Setup::profile`).
    profile: Option<&'a Mutex<(Profile, u64)>>,
}

/// One call of a `kio mcp` tool run through `run_program` (H59): the call's arguments, granted
/// as the `Value` the tool names, and the tool's engine, made on its first call for its stack
/// and kept with its compiled `main`.
struct ToolRun<'a> {
    name: &'a str,
    args: Option<(&'a str, ValueText)>,
    engine: &'a RefCell<Option<Shared>>,
}

/// `run`'s work once the flags (the grants file's first) and the program, as read, are known.
/// With `test`, the test is the program's `main`: its parameters are bound, and its report line
/// checked, as `main`'s are; nothing is printed but through `--json`'s object, which the caller
/// captures. With `tool`, a `kio mcp` tool's call, captured too. `contracts`: `kio run
/// --contracts` (H73), checking every clause as a test does.
fn run_program(
    prog: &Program,
    flags: &[&str],
    given: &Grants,
    dry: bool,
    mut test: Option<TestRun>,
    tool: Option<ToolRun>,
    contracts: bool,
) -> i32 {
    let files = &prog.files[..];
    set_json(|o| o.deps = prog.deps.clone());
    let mut dirs = Vec::new();
    // A test's fakes are bound as the objects `run_once` built, never from a flag.
    let mut https: Vec<(String, Origin)> = test.as_mut().map_or(Vec::new(), |t| std::mem::take(&mut t.fakes));
    // `(name, methods)` of each `--http-methods`, applied once every `--http` is known.
    let mut http_methods: Vec<(String, String)> = Vec::new();
    // Each `--http-header` as given, read once every `--http` is known.
    let mut http_headers: Vec<&str> = Vec::new();
    // Each `--hmac` and `--secret` as given, read once the `--dir`, `--audit` and `--log` paths
    // are known.
    let mut hmac_specs: Vec<&str> = Vec::new();
    let mut secret_specs: Vec<&str> = Vec::new();
    let mut limits = if flags.contains(&"--listen") {
        Limits::web()
    } else {
        Limits::default()
    };
    let mut audit = None;
    let mut fuel_profile: Option<&str> = None;
    let mut listen = None;
    let mut body_mb = false;
    let mut ws_origins = Vec::new();
    let mut hosts: Vec<String> = Vec::new();
    let mut dir_paths = Vec::new();
    let mut kv_specs: Vec<(String, String)> = Vec::new();
    // Each `--kv name=contended:N` of a test (H103), granted in `kv_specs` as `:memory:` and
    // replaced by a store that loses N swaps once the stores are open.
    let mut contended: Vec<(String, u32)> = Vec::new();
    let mut kv_mb = 64;
    let mut db_specs: Vec<(String, String)> = Vec::new();
    let mut db_mb = kio_host::db::DB_MB;
    let mut sources = Sources::default();
    // `(name, path, :json)` of each `--log` to a file, opened once the paths are checked.
    let mut log_paths: Vec<(String, String, bool)> = Vec::new();
    // A grant is named as its parameter: an identifier (the host's own grants, such as `init`'s
    // value, are not). Only the name is echoed: what follows `=` may be a key.
    for pair in flags.chunks(2) {
        let [flag, spec] = pair else { continue };
        if !NAMED.iter().any(|(f, _)| f == flag) {
            continue;
        }
        // A spec without `=` is a name only for `--rng` and `--clock`; elsewhere it may be a key
        // given by mistake, and each flag's own "expected name=.." message names no part of it.
        let name = match spec.split_once('=') {
            Some((n, _)) => n,
            None if matches!(*flag, "--rng" | "--clock") => spec,
            None => continue,
        };
        if !name.is_empty() && !is_ident(name) {
            return fail(format!(
                "{flag}: `{}` is not a grant name\n  hint: name the parameter it grants (letters, digits, _): `{flag} name=..`",
                kio_host::escape_line(name)
            ));
        }
    }
    for pair in flags.chunks(2) {
        let (name, dir) = match pair {
            ["--http", spec] => {
                let Some((name, origin)) = spec.split_once('=') else {
                    return fail(format!("--http {spec}: expected name=host or name=host,host,.."));
                };
                match Origin::parse(origin) {
                    Ok(o) => https.push((name.to_string(), o)),
                    // `kio test` takes a fake out of the flags before any reach here (`test_setup`).
                    Err(e) if origin.starts_with("fake:") => {
                        return fail(format!(
                            "--http {name}={origin}: {e}\n  hint: grant a host (--http {name}=https://hooks.example); a fake belongs in the grants file kio test reads"
                        ))
                    }
                    Err(e) => return fail(format!("--http {name}={origin}: {e}")),
                }
                continue;
            }
            // `kio test` takes it out of its grants file's flags (`take_records`) before any reach here.
            ["--http-record", _] => {
                return fail(
                    "`--http-record` is not a flag of kio run\n  hint: it records a fake's requests for kio test"
                        .into(),
                )
            }
            ["--http-methods", spec] => {
                match spec.split_once('=') {
                    Some((name, list)) if !name.is_empty() && !list.is_empty() => {
                        http_methods.push((name.into(), list.into()))
                    }
                    _ => return fail(format!("--http-methods {spec}: expected name=GET,POST,..")),
                }
                continue;
            }
            ["--http-header", spec] => {
                http_headers.push(spec);
                continue;
            }
            ["--hmac", spec] => {
                hmac_specs.push(spec);
                continue;
            }
            ["--secret", spec] => {
                secret_specs.push(spec);
                continue;
            }
            ["--value", spec] => {
                let Some((name, text)) = spec.split_once('=').filter(|(n, _)| !n.is_empty()) else {
                    return fail(format!("--value {spec}: expected name=TEXT"));
                };
                match ValueText::new(text.to_string()) {
                    Ok(v) => sources.values.push((name.into(), v)),
                    Err(e) => return refuse(format!("--value {name}: {e}")),
                }
                continue;
            }
            [flag @ ("--fuel" | "--timeout" | "--memory" | "--stack" | "--calls" | "--io"), n] => {
                let Some(v) = n.parse::<u64>().ok().filter(|&v| v > 0) else {
                    return fail(format!("{flag} {n}: expected a positive integer"));
                };
                match *flag {
                    "--fuel" => limits.fuel = v,
                    "--timeout" => limits.timeout_secs = v,
                    "--memory" => limits.memory = (v as usize).saturating_mul(1 << 20),
                    "--calls" => limits.calls = u32::try_from(v).unwrap_or(u32::MAX),
                    "--io" => limits.io = v.saturating_mul(1 << 20),
                    _ if v > (kio_host::MAX_STACK >> 10) as u64 => {
                        return fail(format!("--stack {n}: at most {} KB", kio_host::MAX_STACK >> 10));
                    }
                    _ => limits.stack = (v as usize).saturating_mul(1 << 10),
                }
                continue;
            }
            ["--kv", spec] => {
                match spec.split_once('=') {
                    Some((_, ":memory::ro")) => {
                        return fail(format!(
                            "--kv {spec}: an in-memory store is never read-only\n  hint: drop `:ro`; only this process can write it"
                        ))
                    }
                    Some((name, s)) if !name.is_empty() && !s.is_empty() => match kio_host::kv::contended(name, s) {
                        // A real host has no chosen contention: under run, `--listen`, `check
                        // --grants`, review's `--grants` and a `kio mcp` tool, refused.
                        Some(_) if test.is_none() => return refuse(kio_host::kv::contended_refusal(spec)),
                        Some(Err(e)) => return fail(e),
                        Some(Ok(n)) => {
                            contended.push((name.into(), n));
                            kv_specs.push((name.into(), ":memory:".into()));
                        }
                        None => kv_specs.push((name.into(), s.into())),
                    },
                    _ => return fail(format!("--kv {spec}: expected name=path, name=path:ro or name=:memory:")),
                }
                continue;
            }
            ["--kv-mb", n] => {
                match n.parse::<u64>().ok().filter(|&v| v > 0) {
                    Some(v) => kv_mb = v,
                    None => return fail(format!("--kv-mb {n}: expected a positive integer")),
                }
                continue;
            }
            ["--db-mb", n] => {
                match n.parse::<u64>().ok().filter(|&v| v > 0) {
                    Some(v) => db_mb = v,
                    None => return fail(format!("--db-mb {n}: expected a positive integer")),
                }
                continue;
            }
            ["--db", spec] => {
                match spec.split_once('=') {
                    Some((name, s)) if !name.is_empty() && !s.is_empty() => db_specs.push((name.into(), s.into())),
                    _ => {
                        return fail(format!(
                            "--db {spec}: expected name=path, name=path:ro or name=:memory:"
                        ))
                    }
                }
                continue;
            }
            ["--audit", path] => {
                // Created below, once the flags that conflict with it are known.
                audit = Some(path.to_string());
                continue;
            }
            // A command-line flag of `kio run` only: a grants file holds no output of a run.
            ["--fuel-profile", path] => {
                if dry {
                    return fail(
                        "`--fuel-profile` is a flag of kio run\n  hint: kio check runs nothing; drop it".into(),
                    );
                }
                if fuel_profile.replace(path).is_some() {
                    return fail("`--fuel-profile` is given more than once\n  hint: give it once".into());
                }
                continue;
            }
            // H74: the largest request body a server receives, spooled before the run.
            ["--body-mb", n] => {
                let Some(v) = n
                    .parse::<u64>()
                    .ok()
                    .filter(|v| (1..=kio_host::BODY_MB_MAX).contains(v))
                else {
                    return fail(format!(
                        "--body-mb {n}: 1 to {}\n  hint: the largest request body a server receives, in MB (the default is 1)",
                        kio_host::BODY_MB_MAX
                    ));
                };
                limits.body = (v as usize) << 20;
                body_mb = true;
                continue;
            }
            ["--listen", spec] => {
                match spec.parse::<std::net::SocketAddr>() {
                    Ok(a) => listen = Some(a),
                    Err(e) => return fail(format!("--listen {spec}: {e}; expected ip:port")),
                }
                continue;
            }
            ["--ws-origin", origin] => {
                ws_origins.push(origin.to_string());
                continue;
            }
            ["--host", name] => {
                hosts.push(name.to_ascii_lowercase());
                continue;
            }
            [flag @ ("--rng" | "--clock"), spec] => {
                let (name, rest) = match spec.split_once('=') {
                    Some((n, r)) => (n, Some(r)),
                    None => (*spec, None),
                };
                if name.is_empty() {
                    return fail(format!("{flag} {spec}: expected a name"));
                }
                let parsed = match *flag {
                    "--rng" => RngSpec::parse(rest).map(|r| sources.rngs.push((name.into(), r))),
                    _ => ClockSpec::parse(rest).map(|c| sources.clocks.push((name.into(), c))),
                };
                if let Err(e) = parsed {
                    return fail(format!("{flag} {spec}: {e}"));
                }
                continue;
            }
            ["--log", spec] => {
                match spec.split_once('=').map(|(n, t)| (n, kio_host::log_split(t))) {
                    Some((name, ("-", json))) if !name.is_empty() => {
                        let sink = LogSink::stderr();
                        sources.logs.push((name.into(), if json { sink.json() } else { sink }))
                    }
                    Some((name, (path, json))) if !name.is_empty() && !path.is_empty() => {
                        log_paths.push((name.into(), path.into(), json))
                    }
                    _ => {
                        return fail(format!(
                            "--log {spec}: expected name=path or name=- (stderr), optionally ending in :json"
                        ))
                    }
                }
                continue;
            }
            ["--dir", spec] => match spec.split_once('=') {
                Some((name, dir)) => {
                    let (path, ro) = kio_host::kv::split_spec(dir);
                    if ro {
                        sources.read_only_dirs.push(name.to_string());
                    }
                    (name, path)
                }
                None => return fail(format!("--dir {spec}: expected name=path or name=path:ro")),
            },
            _ => return fail(format!("usage: kio run <prog.kio> {USAGE}")),
        };
        dir_paths.push((name.to_string(), dir.to_string()));
        if dry {
            continue;
        }
        match open_dir(dir.as_ref()) {
            Ok(d) => dirs.push((name.to_string(), d)),
            Err(e) => return refuse(grants_path(dir, format!("--dir {name}={dir}: {e}"))),
        }
    }
    if let Some((name, args)) = tool.as_ref().and_then(|t| t.args.clone()) {
        sources.values.push((name.into(), args));
    }
    if fuel_profile.is_some() && listen.is_some() {
        return fail("`--fuel-profile` profiles one run; `--listen` serves many\n  hint: profile the handler's work from a `main` or a test, or drop --fuel-profile".into());
    }
    // Each grant compared by the directory opened for it, not by its path, which may name
    // another by now. `kio check --grants` opens nothing: what each path names now.
    let mut granted: Vec<Granted> = Vec::new();
    for (i, (name, path)) in dir_paths.iter().enumerate() {
        let id = match dirs.get(i) {
            Some((_, d)) => kio_host::dir_id(d),
            None => kio_host::path_id(path.as_ref()),
        };
        match id {
            Ok(id) => granted.push((name.clone(), path.clone(), id)),
            Err(e) if !dry => return refuse(format!("--dir {name}={path}: {e}")),
            Err(_) => {}
        }
    }
    // Checked against the files read: a path changed since names another file. A dependency and
    // `kio.deps` count as the program's own source: the program could rewrite its next run.
    let (places, ends) = kio_host::places_of(&prog.paths);
    if let Some(why) = kio_host::changed_refusal(&ends, &prog.ids)
        .or_else(|| kio_host::source_refusal(&places, &granted, &sources.read_only_dirs))
    {
        return refuse(why);
    }
    for (i, (name, list)) in http_methods.iter().enumerate() {
        if http_methods[..i].iter().any(|(n, _)| n == name) {
            return fail(format!(
                "--http-methods {name}={list}: `{name}` is given more than once\n  hint: list every method in one flag: `--http-methods {name}=GET,POST,PUT`"
            ));
        }
        let Some((_, origin)) = https.iter_mut().find(|(n, _)| n == name) else {
            return fail(format!(
                "--http-methods {name}={list}: no `--http {name}=host` grant\n  hint: --http-methods adds methods to an Http grant of that name; GET needs none"
            ));
        };
        if let Err(e) = origin.allow_methods(list) {
            return fail(format!("--http-methods {name}={list}: {e}"));
        }
    }
    let mut written: Vec<(String, &str)> = Vec::new();
    written.extend(audit.as_deref().map(|p| ("--audit".to_string(), p)));
    written.extend(log_paths.iter().map(|(n, p, _)| (format!("--log {n}"), p.as_str())));
    written.extend(fuel_profile.map(|p| ("--fuel-profile".to_string(), p)));
    // With every file a store writes (`store_files`): none may be the program's or the grants
    // file, or the run could change what runs next (H53).
    let store_writes: Vec<(String, String)> = (kv_specs.iter().map(|(n, s)| (format!("--kv {n}"), s)))
        .chain(db_specs.iter().map(|(n, s)| (format!("--db {n}"), s)))
        .map(|(f, s)| (f, kio_host::kv::split_spec(s).0))
        .filter(|(_, p)| *p != ":memory:")
        .flat_map(|(f, p)| store_files(&f, p).into_iter().map(move |o| (f.clone(), o)))
        .collect();
    let every_write: Vec<(String, &str)> = (written.iter().cloned())
        .chain(store_writes.iter().map(|(f, p)| (f.clone(), p.as_str())))
        .collect();
    if let Some(why) = own_source_refusal(&every_write, &own_files(prog)) {
        return refuse(why);
    }
    if let Some(why) = given
        .file
        .as_ref()
        .and_then(|g| grants_refusal(&g.path, &granted, &every_write))
    {
        return refuse(why);
    }
    // What each file opened for writing must not be: compared on the open handle (H53).
    let own_ids: Vec<FileId> = (prog.ids.iter().copied())
        .chain(
            given
                .file
                .as_ref()
                .and_then(|g| kio_host::path_id(g.path.as_ref()).ok()),
        )
        .collect();
    for spec in http_headers {
        if let Err(e) = http_header(spec, &mut https, &granted, &every_write, dry) {
            return refuse(flag_error("--http-header", header_label(spec), &e));
        }
    }
    // An error names the grant only: a key given inline by mistake would follow the `=`, or be
    // the whole spec when there is none.
    for spec in hmac_specs {
        match hmac(spec, &granted, &every_write, dry) {
            Ok(grant) => sources.hmacs.push(grant),
            Err(e) => {
                let name = spec.split_once('=').map_or("", |(n, _)| n);
                return refuse(flag_error("--hmac", name, &e));
            }
        }
    }
    for spec in secret_specs {
        match secret_grant(spec, &granted, &every_write, dry) {
            Ok(grant) => sources.secrets.push(grant),
            Err(e) => {
                let name = spec.split_once('=').map_or("", |(n, _)| n);
                return refuse(flag_error("--secret", name, &e));
            }
        }
    }
    // A program that fails to check says so before any check of `main`'s shape (H20).
    let owned;
    let checked = match &test {
        Some(t) => t.program,
        None => {
            owned = match lang::check_files(
                &files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect::<Vec<_>>(),
                &lang::CapTable::v0(),
            ) {
                Ok(p) => p,
                Err(diags) => return print_diags(prog, diags.into_iter().map(Diag::from).collect(), "check"),
            };
            print_warnings(prog, &owned);
            &owned
        }
    };
    // A test is held to its own authority, as `main` is to its (`lang::entry_authority`).
    let (params, report, authority) = match &test {
        Some(t) => (t.test.params.clone(), t.authority.0.clone(), t.authority.1.clone()),
        None => (checked.main_params(), lang::report(checked), lang::authority(checked)),
    };
    // The report printed shows what `main` reaches (P8); every check below reads `report`.
    let printed = match &test {
        Some(_) => {
            set_json(|o| o.report = report.lines().map(String::from).collect());
            report.clone()
        }
        None => {
            let shown = lang::shown(checked);
            set_json_shown(&shown);
            shown.text()
        }
    };
    // A read-only store or database is refused to a program that can write it (H12, H17); the
    // host also stops any write that reaches it.
    type WriteIn = fn(&str, &str) -> Option<&'static str>;
    let readers = (kv_specs
        .iter()
        .map(|(n, s)| (n, s, kio_host::kv::write_in_report as WriteIn)))
    .chain(
        db_specs
            .iter()
            .map(|(n, s)| (n, s, kio_host::db::write_in_report as WriteIn)),
    );
    for (name, spec, write_in_report) in readers {
        if !kio_host::kv::split_spec(spec).1 {
            continue;
        }
        if let Some(m) = write_in_report(&report, name) {
            return refuse(format!(
                "`{name}` is granted read-only but `{}` can call `{name} {m}`\n  hint: drop `:ro` or remove the writes",
                kio_host::calling_entry(&report, name, m)
            ));
        }
    }
    // A `:verify` key is refused to a program that can sign with it; the host also refuses a
    // `sign` that reaches it.
    for (name, key) in &sources.hmacs {
        if key.verify_only() && kio_host::signs_in_report(&report, name) {
            return refuse(format!(
                "`{name}` is granted `:verify` but the program can sign with it\n  hint: drop `:verify`, or remove the `sign` call"
            ));
        }
    }
    // A `:ro` dir is refused to a program that can write it; the host also refuses any write that
    // reaches it (H27).
    if let Some(why) = kio_host::read_only_refusal(&report, &sources.read_only_dirs) {
        return refuse(why);
    }
    // A literal verb the grant does not allow is refused (P7); one the report shows as `*` is
    // checked per request, as every request is.
    for (name, v) in lang::main_http_verbs(&authority) {
        if !lang::HTTP_METHODS.contains(&v.as_str()) {
            return refuse(format!(
                "`{name}` sends {v}, not an HTTP method\n  hint: a method is one of {}",
                lang::HTTP_METHODS.join(", ")
            ));
        }
        let Some((_, origin)) = https.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        if origin.allows(&v) {
            continue;
        }
        return refuse(match http_methods.iter().find(|(n, _)| *n == name) {
            Some((_, list)) => format!(
                "`{name}` sends {v} but `--http-methods {name}={list}` grants only {}\n  hint: add {v} to --http-methods, or remove the call",
                list.to_ascii_uppercase()
            ),
            None => format!(
                "`{name}` sends {v} but `--http {name}` grants only GET\n  hint: add `--http-methods {name}={v}`, or remove the call"
            ),
        });
    }
    // H57: a literal path or URL the grant's origins would deny is refused, as a literal verb
    // is; a computed one is checked per request. A test's fake stands in for any origins.
    let literals = match test {
        None => lang::main_http_paths(checked),
        Some(_) => Vec::new(),
    };
    for (name, path) in literals {
        let Some((_, origin)) = https.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        let bare = path.starts_with('/');
        let url = path.starts_with("https://") || path.starts_with("http://");
        // A path on one origin is as before: checked per request.
        if (bare && origin.origins() < 2) || !(bare || url) || origin.admits(&path) {
            continue;
        }
        let shown = kio_host::escape_line(&path.chars().take(200).collect::<String>());
        return refuse(match bare {
            true => format!(
                "`{name}` requests `{shown}`, a path, but `--http {name}` lists {} origins: {}\n  hint: name the origin in the URL, as `\"{}{shown}\"`",
                origin.origins(),
                origin.labels(),
                origin.first_base()
            ),
            false => format!(
                "`{name}` requests `{shown}`, which `--http {name}` does not grant: it grants {}\n  hint: add the origin to `--http {name}=`, or fix the URL",
                origin.labels()
            ),
        });
    }
    let takes = |ty: &str| params.iter().filter(|(_, t)| t == ty).count();
    let http = takes("Incoming") + takes("Outgoing") > 0;
    let ws = takes("WsMessage") + takes("WsSend") > 0;
    if ws && http {
        return refuse("main takes both WebSocket and HTTP grants\n  hint: a WebSocket server answers through WsSend; drop the Incoming and Outgoing parameters".into());
    }
    if ws && (takes("WsMessage"), takes("WsSend")) != (1, 1) {
        return refuse("a WebSocket server's main takes one WsMessage and one WsSend\n  hint: write `fn main(msg: WsMessage, conn: WsSend, ..)`".into());
    }
    if http && (takes("Incoming"), takes("Outgoing")) != (1, 1) {
        return refuse("an HTTP server's main takes one Incoming and one Outgoing\n  hint: write `fn main(request: Incoming, response: Outgoing, ..)`".into());
    }
    if listen.is_none() && !hosts.is_empty() {
        return fail("--host without --listen\n  hint: --host names a Host the server answers to; add `--listen 127.0.0.1:8080` or drop it".into());
    }
    if listen.is_none() && body_mb {
        return fail("--body-mb without --listen\n  hint: --body-mb bounds a server's request bodies; add `--listen 127.0.0.1:8080` or drop it".into());
    }
    match (listen, http, ws) {
        (None, true, _) => return refuse("main takes Incoming/Outgoing but there is no address\n  hint: add `--listen 127.0.0.1:8080`".into()),
        (None, _, true) => return refuse("main takes WsMessage/WsSend but there is no address\n  hint: add `--listen 127.0.0.1:8080`".into()),
        (Some(_), false, false) => return fail("--listen needs a `main` that takes Incoming and Outgoing, or WsMessage and WsSend\n  hint: add `req: Incoming, res: Outgoing` (HTTP) or `msg: WsMessage, conn: WsSend` (WebSocket) to main, or drop --listen".into()),
        _ => {}
    }
    if !ws && !ws_origins.is_empty() {
        return fail("--ws-origin without a WebSocket server\n  hint: --ws-origin lets browser pages from that origin connect to a `main` that takes WsMessage and WsSend; drop it".into());
    }
    // Every grant by name and kind, as the run binds them to `main`.
    let mut named: Vec<(String, &str)> = Vec::new();
    named.extend(dir_paths.iter().map(|(n, _)| (n.clone(), "Dir")));
    named.extend(https.iter().map(|(n, _)| (n.clone(), "Http")));
    named.extend(kv_specs.iter().map(|(n, _)| (n.clone(), "Kv")));
    named.extend(db_specs.iter().map(|(n, _)| (n.clone(), "Db")));
    named.extend(sources.rngs.iter().map(|(n, _)| (n.clone(), "Rng")));
    named.extend(sources.clocks.iter().map(|(n, _)| (n.clone(), "Clock")));
    named.extend(sources.logs.iter().map(|(n, _)| (n.clone(), "Log")));
    named.extend(log_paths.iter().map(|(n, _, _)| (n.clone(), "Log")));
    named.extend(sources.hmacs.iter().map(|(n, _)| (n.clone(), "Hmac")));
    named.extend(sources.secrets.iter().map(|(n, _)| (n.clone(), "Secret")));
    named.extend(sources.values.iter().map(|(n, _)| (n.clone(), "Value")));
    // `--listen` grants these by type, to the parameters of that type.
    let socket = ["Incoming", "Outgoing", "WsMessage", "WsSend"];
    for (n, ty) in params.iter().filter(|_| listen.is_some()) {
        if let Some(kind) = socket.iter().find(|k| *k == ty) {
            named.push((n.clone(), kind));
        }
    }
    if dry {
        return match kio_host::bind_grants(checked, &named) {
            Ok(()) if json_out() => 0,
            Ok(()) => {
                println!("{printed}");
                // H57: a grant of several origins lists them, since the report cannot.
                for (name, origin) in https.iter().filter(|(_, o)| o.origins() > 1) {
                    let methods = origin.granted_methods().join(" ");
                    println!("{name}: Http {} ({methods})", origin.labels());
                }
                for (name, at) in &given.overrode {
                    println!("{name}: from the command line (overrides {at})");
                }
                0
            }
            Err(diags) => print_diags(prog, diags, "grant"),
        };
    }
    // A program that can write a store's log or a database through a `Dir` could replace or
    // craft it. `stores` is each `--kv` and `--db` file with the files beside it that are its own
    // (a compaction's `.tmp`, SQLite's `-wal`, `-shm` and `-journal`), by flag.
    let mut stores: Vec<(String, String)> = Vec::new();
    // Each grant's files, its own path first.
    let mut grants: Vec<(String, Vec<String>)> = Vec::new();
    let on_disk = |specs: &[(String, String)], flag: &str| -> Vec<(String, String)> {
        (specs.iter().filter(|(_, s)| s != ":memory:"))
            .map(|(n, s)| (format!("{flag} {n}"), kio_host::kv::split_spec(s).0.to_string()))
            .collect()
    };
    for (flag, path) in on_disk(&kv_specs, "--kv").into_iter().chain(on_disk(&db_specs, "--db")) {
        if let Some((d, _, _)) = granted.iter().find(|(_, _, id)| holds(*id, &path)) {
            return refuse(format!(
                "`{flag}` is inside `--dir {d}`\n  hint: keep stores outside granted directories"
            ));
        }
        // A database granted on a store's file (or the other way round) would corrupt it.
        if let Some((other, _)) = stores
            .iter()
            .find(|(o, p)| !o.starts_with(&flag[..4]) && same_file(p, &path))
        {
            return refuse(format!(
                "`{flag}` is the same file as `{other}`\n  hint: give each its own file"
            ));
        }
        let own = store_files(&flag, &path);
        // A grant naming another's `-wal` (or the other way round) shares a file with it. Two
        // grants of one file are `open_all`'s to refuse.
        for (other, theirs) in grants.iter().filter(|(o, _)| o.starts_with(&flag[..4])) {
            if same_file(&own[0], &theirs[0]) {
                continue;
            }
            let pairs = own.iter().flat_map(|m| theirs.iter().map(move |t| (m, t)));
            if let Some((m, t)) = pairs.into_iter().find(|(m, t)| same_file(m, t)) {
                return refuse(format!(
                    "`{flag}` and `{other}` share the file {}\n  hint: a database's `-wal`, `-shm` and `-journal` (a store's `.tmp`) are its own: give each grant its own file",
                    if *m == path { t } else { m }
                ));
            }
        }
        grants.push((flag.clone(), own.clone()));
        stores.extend(own.into_iter().map(|p| (flag.clone(), p)));
    }
    // The audit log and each `--log` file: not a store, not inside a granted dir, and not one
    // another's file.
    let mut taken: Vec<(String, &str)> = Vec::new();
    let mut files_to_check: Vec<(String, &str)> = Vec::new();
    if let Some(path) = &audit {
        files_to_check.push(("--audit".into(), path));
    }
    files_to_check.extend(log_paths.iter().map(|(n, p, _)| (format!("--log {n}"), p.as_str())));
    // Not the program's files or the grants file: refused above (H53).
    files_to_check.extend(fuel_profile.map(|p| ("--fuel-profile".to_string(), p)));
    for (flag, path) in files_to_check {
        if let Some(why) = file_refusal(&flag, path, &stores, &granted, &taken) {
            return refuse(why);
        }
        taken.push((flag, path));
    }
    // A refused run writes nothing (H50): every refusal that needs no file opened comes before
    // the first open.
    if let Some(why) = store_refusal(&kv_specs, "--kv").or_else(|| store_refusal(&db_specs, "--db")) {
        return refuse(why);
    }
    // Bound as the run binds them; a grant `main` does not take is refused before `--listen`
    // binds, exit 1 as plain `kio run` (H21). A test's are bound by its run, to its parameters.
    if test.is_none() {
        if let Err(diags) = kio_host::bind_grants(checked, &named) {
            return print_diags(prog, diags, "grant");
        }
    }
    let mut server = None;
    if let Some(addr) = listen {
        let s = match Server::new(prog.files.clone(), limits) {
            Err(e) => return internal(format!("{e:#}")),
            Ok(Err(diags)) => return print_diags(prog, diags, "check"),
            Ok(Ok(s)) => s,
        };
        match listen::bind(addr) {
            Ok(l) => server = Some((s, l)),
            Err(e) => return fail(e),
        }
    }
    // Opened before the run, so a path that cannot be written stops it before it starts. Every
    // refusal that needs no open came first; an open that fails can leave the files the opens
    // before it created, which kio never deletes (open_questions #403).
    #[cfg(debug_assertions)]
    pause_before_opens();
    let mut profile_file = None;
    if let Some(path) = fuel_profile {
        match open_profile(path) {
            Ok(f) => match opened_refusal(&f, "--fuel-profile", path, &own_ids, true) {
                Some(why) => return refuse(why),
                None => profile_file = Some(f),
            },
            Err(e) => return refuse(format!("--fuel-profile {path}: {e}")),
        }
    }
    // Open and locked, each store and database unchanged until every open below succeeds (H55).
    let kvs = match kio_host::kv::check_all(&kv_specs, kv_mb, &own_ids) {
        Ok(kvs) => kvs,
        Err(e) => return refuse(e),
    };
    let dbs = match kio_host::db::check_all(&db_specs, db_mb, &own_ids) {
        Ok(dbs) => dbs,
        Err(e) => return refuse(e),
    };
    for (name, path, json) in &log_paths {
        match open_append(path) {
            Ok(f) => {
                if let Some(why) = opened_refusal(&f, &format!("--log {name}"), path, &own_ids, true) {
                    return refuse(why);
                }
                let sink = LogSink::file(f, path);
                sources
                    .logs
                    .push((name.clone(), if *json { sink.json() } else { sink }))
            }
            Err(e) => return refuse(format!("--log {name}={path}: {e}")),
        }
    }
    let mut audit_file = None;
    if let Some(path) = &audit {
        match open_append(path) {
            Ok(f) => match opened_refusal(&f, "--audit", path, &own_ids, true) {
                Some(why) => return refuse(why),
                None => audit_file = Some(f),
            },
            Err(e) => return refuse(format!("--audit {path}: {e}")),
        }
    }
    // Every open succeeded: now the WAL switches (which can find another process's lock), then
    // the stores' header, cut tail or compaction, each under the lock its check took.
    match dbs.commit() {
        Ok(dbs) => sources.dbs = dbs,
        Err(e) => return refuse(e),
    }
    let mut kvs = match kvs.commit() {
        Ok(kvs) => kvs,
        Err(e) => return refuse(e),
    };
    for (name, store) in &mut kvs {
        if let Some((_, n)) = contended.iter().find(|(c, _)| c == name) {
            *store = Arc::new(kio_host::kv::Store::contended(kv_mb.saturating_mul(1 << 20), *n));
        }
    }
    if let Some((mut server, socket)) = server {
        let audit = audit.zip(audit_file).map(|(path, f)| (path, f, dir_paths));
        server.given(given.given());
        return serve(
            prog,
            server,
            dirs,
            https,
            kvs,
            sources,
            (socket, ws_origins, hosts),
            audit,
        );
    }
    let kio = match (&test, &tool) {
        (Some(t), _) => Kio::sharing(t.engine, limits),
        (None, Some(t)) => tool_kio(t, limits),
        (None, None) => Kio::new(limits),
    };
    let mut kio = match kio {
        Ok(k) => k,
        Err(e) => return internal(format!("{e:#}")),
    };
    // Contracts are checked when tests run and under `--contracts` (H73); `kio run` without it
    // and a `kio mcp` tool erase them (C30).
    kio.contracts(test.is_some() || contracts);
    set_json(|o| o.contracts = contracts);
    set_json(|o| o.given = given.given());
    kio.given(given.given());
    if let (Some(path), Some(f)) = (audit, audit_file) {
        kio.audit(f, dir_paths);
        set_json(|o| o.audit = Some(path.clone()));
    }
    kio.deps(prog.deps.clone());
    kio.grant_kvs(kvs);
    if fuel_profile.is_some() || test.as_ref().is_some_and(|t| t.profile.is_some()) {
        kio.fuel_profile();
    }
    if let Some(t) = &mut test {
        sources.logs.append(&mut t.logs);
    }
    kio.grant_sources(sources);
    let result = match &test {
        #[cfg(feature = "test-hooks")]
        Some(TestRun {
            test,
            case: Some((c, true)),
            ..
        }) => kio.interpret_case(files, &test.name, c, dirs, https),
        Some(TestRun {
            test, case: Some(c), ..
        }) => kio.run_case(files, &test.name, &c.0, dirs, https),
        Some(t) => kio.run_test(files, &t.test.name, dirs, https),
        None => kio.run_files(files, dirs, https),
    };
    let (profile, total) = (kio.take_profile(), kio.used().map_or(0, |u| u.fuel));
    if let (Some(sink), Some(p)) = (test.as_ref().and_then(|t| t.profile), &profile) {
        let mut all = sink.lock().unwrap_or_else(PoisonError::into_inner);
        all.0.merge(p);
        all.1 += total;
    }
    if let (Some(path), Some(f), Some(p)) = (fuel_profile, profile_file, profile) {
        // The run has happened: a failed write is said, and the run's outcome stands.
        if let Err(e) = write_profile(f, &p.table(total, "fuel", None)) {
            eprintln!("kio: --fuel-profile {path}: {e}");
        }
        eprint!(
            "fuel profile ({path} has every row): {}",
            p.table(total, "fuel", Some(20))
        );
    }
    let served = kio.runtime_cache_served();
    set_json(|o| {
        o.used = kio.used();
        o.runtime_cache = Some(runtime_cache_json(served));
    });
    match result {
        Err(e) if e.downcast_ref::<kio_host::Refused>().is_some() => refuse(format!("{e}")),
        Err(e) if e.downcast_ref::<kio_host::InitFailed>().is_some() => init_failed(&format!("{e}")),
        Err(e) => {
            // A limit or trap is the program failing, not a usage error.
            match kio.explain(&e) {
                Some(msg) => stopped(&msg),
                None if json_out() => push_error("internal", &format!("{e:#}"), None, None),
                None => eprintln!("kio: {e:#}"),
            }
            1
        }
        // A test's `Err(e)` fails it, shown as `{:?}` shows it, as lang's `eval::debug` does.
        Ok(Ok(out)) if test.is_some() => {
            if out.failed {
                use lang::check::Ty;
                let str_err = matches!(test.as_ref().map(|t| &t.test.ret), Some(Ty::Result(_, e)) if **e == Ty::Str);
                let shown = if str_err { format!("{:?}", out.value) } else { out.value };
                push_error("err", &format!("Err({shown})"), None, None);
            }
            i32::from(out.failed)
        }
        Ok(Ok(out)) if json_out() => {
            match out.failed {
                true => push_error("err", &out.value, None, None),
                false => set_json(|o| o.value = main_value(&out.value, checked.main_ret())),
            }
            i32::from(out.failed)
        }
        Ok(Ok(out)) => {
            if !params.is_empty() {
                eprintln!("{printed}");
            }
            // Like Rust's `main`: `()` and `Ok(())` print nothing, `Err(e)` goes to stderr and
            // fails the run. `Ok(v)` prints `v` as a `main` returning it would (H62): a `Str` raw on
            // stdout, the program's output channel; other values in source form. An `Err(Str)`'s
            // lines each follow two spaces after the first (H105), so none starts where a host
            // line does; any other control character is escaped.
            use lang::check::Ty;
            let str_err = matches!(checked.main_ret(), Some(Ty::Result(_, e)) if **e == Ty::Str);
            if out.failed && str_err {
                let lines: Vec<String> = out.value.split('\n').map(kio_host::escape_line).collect();
                eprintln!("error: {}", lines.join("\n  "));
            } else if out.failed {
                eprintln!("error: {}", out.value);
            } else if let Some(v) = main_value(&out.value, checked.main_ret()) {
                println!("{v}");
            }
            i32::from(out.failed)
        }
        // A grant that does not bind stops the run before `main` starts; any other is a
        // run-time error.
        Ok(Err(diags)) => {
            let kind = if kio.used().is_some() { "runtime" } else { "grant" };
            let clauses = match kind {
                "runtime" => lang::contract_clauses(checked),
                _ => Vec::new(),
            };
            match diags.iter().find_map(|d| Some((d, violated(d, &clauses)?))) {
                Some((d, v)) => print_violation(prog, d, v),
                None => print_diags(prog, diags, kind),
            }
        }
    }
}

/// A runner for a call of `tool`, on its engine (made now on its first call) with its compiled
/// program kept.
fn tool_kio(tool: &ToolRun, limits: Limits) -> wasmtime::Result<Kio> {
    let mut engine = tool.engine.borrow_mut();
    let shared = match engine.take() {
        Some(s) if s.stack() == limits.stack => s,
        _ => Shared::new(limits.stack)?,
    };
    let mut kio = Kio::sharing(&shared, limits)?;
    *engine = Some(shared);
    kio.keep_compiled();
    kio.tool(tool.name);
    Ok(kio)
}

/// `kio test`'s flags.
const TEST_USAGE: &str =
    "[--grants file] [--filter substr] [--cases n] [--seed s] [--json] [--verbose] [--fuel-profile file] [--fuel n] [--timeout secs] [--memory mb] [--stack kb] [--calls n] [--io mb]";

/// The limit flags `kio test` takes on its command line; grants come from `--grants`.
const LIMIT_FLAGS: [&str; 6] = ["--fuel", "--timeout", "--memory", "--stack", "--calls", "--io"];

/// The flags of a grant to one parameter, `--flag name=..` (`--rng name` and `--clock name`
/// too), and the parameter's capability type.
const NAMED: [(&str, &str); 12] = [
    ("--dir", "Dir"),
    ("--http", "Http"),
    ("--http-methods", "Http"),
    ("--http-header", "Http"),
    ("--kv", "Kv"),
    ("--db", "Db"),
    ("--rng", "Rng"),
    ("--clock", "Clock"),
    ("--log", "Log"),
    ("--hmac", "Hmac"),
    ("--secret", "Secret"),
    ("--value", "Value"),
];

/// The time a test's `Clock` reads unless the grants file names it.
const TEST_CLOCK: &str = "fixed:2026-01-01T00:00:00Z";

/// A checked program and the flags each of its tests is run with.
struct Tests {
    program: lang::Program,
    setup: Setup,
    /// Each test's report line and authority (`authority`), once worked out.
    authorities: std::cell::RefCell<std::collections::BTreeMap<String, (String, lang::Authority)>>,
}

/// All of `Tests` but the checked program, which holds `Rc`s: a thread running tests (`ordered`)
/// checks its own (`Setup::tests`).
#[derive(Clone)]
struct Setup {
    prog: Program,
    /// The grants file's flags, then the command line's limits.
    flags: Vec<String>,
    grants_file: Option<GrantsFile>,
    filter: String,
    /// The program's path as given, for a property's rerun line.
    path: String,
    /// The command line's `--grants` and limit flags as given, repeated by the rerun line.
    given: Vec<String>,
    /// Cases per property (`--cases`) and the seed they are generated from (`--seed`).
    cases: usize,
    seed: u64,
    /// Each `--http name=fake:FILE` of the grants file, FILE read once (`fake_file`); not in `flags`.
    fakes: Vec<(String, Arc<FakeFile>)>,
    /// Each `--http-record grant=dir` of the grants file, as `(grant, dir)`; not in `flags`.
    records: Vec<(String, String)>,
    /// A mutant run (`kio review`, R1b1): a property stops at its first failing case, unshrunk,
    /// and the interpreter does not run it as the oracle.
    mutant: bool,
    /// The engine every run compiles on, made for the flags' `--stack` (T5): a property's cases
    /// and a mutant's runs compile only the functions an earlier run did not.
    engine: Shared,
    /// Threads the runs may take at once (`ordered`); 1 runs every test in key order, as
    /// `kio test` does. `kio review` sets it (T7).
    jobs: usize,
    /// Tests not run: an entry's that the root runs already (`kio review`, R1d).
    skip: Vec<String>,
    /// `--fuel-profile` (P10): every compiled run's profile merged, and their fuel.
    profile: Option<Arc<Mutex<(Profile, u64)>>>,
}

impl std::ops::Deref for Tests {
    type Target = Setup;
    fn deref(&self) -> &Setup {
        &self.setup
    }
}

impl std::ops::DerefMut for Tests {
    fn deref_mut(&mut self) -> &mut Setup {
        &mut self.setup
    }
}

impl Setup {
    /// These tests with their program checked again, for another thread; it checked before.
    fn tests(&self) -> Tests {
        let files: Vec<(&str, &str)> = (self.prog.files.iter())
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let program = lang::check_files_for_tests(&files, &lang::CapTable::v0()).expect("the program checked before");
        Tests::new(program, self.clone())
    }
}

impl Tests {
    fn new(program: lang::Program, setup: Setup) -> Tests {
        Tests {
            program,
            setup,
            authorities: Default::default(),
        }
    }

    /// Test `t`'s report line and authority (`lang::entry_report`, `lang::entry_authority`),
    /// worked out on its first run: a property's cases share them.
    fn authority(&self, t: &lang::TestFn) -> (String, lang::Authority) {
        let mut all = self.authorities.borrow_mut();
        let entry = all.entry(t.name.clone()).or_insert_with(|| {
            (
                lang::entry_report(&self.program, &t.name),
                lang::entry_authority(&self.program, &t.name),
            )
        });
        entry.clone()
    }
}

/// One test's result: its error as `--json` shows one, the time it took and its `Log` lines;
/// for a property, how its cases ran.
struct TestResult {
    name: String,
    error: Option<serde_json::Value>,
    ms: f64,
    log: String,
    prop: Option<PropInfo>,
    /// Fuel and peak memory compiled code used (a property's: fuel summed over its generated
    /// cases, peak memory their largest); `None` when a run did not start.
    used: Option<Used>,
    /// Each fake that had a request with no entry: `hook: 3 requests, 1 unmatched: POST /x`.
    unmatched: Vec<String>,
    /// Each function with a contract or an invariant the test may run, with its clauses' count
    /// (H73) and its invariants' `L.K` (L58b).
    contracts: Vec<(String, usize, Vec<String>)>,
    /// Whether it can fail on a value (`lang::test_detail::asserts`).
    asserts: bool,
}

/// How a property's cases ran: generated cases (each compiled), discards, shrink runs, and the
/// input shown with a failure (`(name, literal)`, shrunk or not).
#[derive(Default)]
struct PropInfo {
    compiled: usize,
    seed: u64,
    discarded: usize,
    input: Option<(Vec<(String, String)>, bool)>,
    /// Compiled runs shrinking took; the minimal input then ran once more.
    shrinks: usize,
    /// What the generated cases used (`TestResult::used`).
    used: Option<Used>,
    /// Of `discarded`, those at each `requires` clause, by `(function, index)` (H73).
    discards: BTreeMap<(String, usize), usize>,
}

impl PropInfo {
    /// `100 cases compiled; seed 1`, and the discards if any, with those at each `requires`.
    fn summary(&self) -> String {
        let cases = if self.compiled == 1 { "case" } else { "cases" };
        let mut line = format!("{} {cases} compiled; seed {}", self.compiled, self.seed);
        if self.discarded > 0 {
            line += &format!("; {} discarded", self.discarded);
            let at: Vec<String> = (self.discards.iter())
                .map(|((f, i), n)| format!("{n} at {} requires {i}", short(f)))
                .collect();
            if !at.is_empty() {
                line += &format!(" ({})", at.join(", "));
            }
        }
        if self.weak() {
            line += "; weak";
        }
        line
    }

    /// Most of its inputs discarded (H73): it passed on fewer cases than it generated.
    fn weak(&self) -> bool {
        self.discarded * 2 > self.compiled
    }
}

/// Function key `f` as a violation names it: `web::f` is `f`.
fn short(f: &str) -> &str {
    f.rsplit("::").next().unwrap_or(f)
}

/// Runs `f` with `--json`'s object capturing what it reports when `capture`, and that object.
fn captured<T>(capture: bool, f: impl FnOnce() -> T) -> (T, JsonOut) {
    if !capture {
        return (f(), JsonOut::default());
    }
    let before = JSON.with(|j| j.borrow_mut().replace(JsonOut::default()));
    let r = f();
    let out = JSON.with(|j| std::mem::replace(&mut *j.borrow_mut(), before));
    (r, out.unwrap_or_default())
}

/// `kio test`: every test function (sorted by key, those containing `--filter`), each compiled
/// as the entry and run in a fresh instance with default limits. Exit 0 when all pass, 1 when
/// any fails, 2 for a check error or usage. `verbose` adds each test's fuel and peak memory to
/// the text (T3).
fn test(path: &str, flags: &[&str], json: bool, verbose: bool) -> i32 {
    let mut profile_path = None;
    let mut rest = Vec::new();
    for pair in flags.chunks(2) {
        match pair {
            ["--fuel-profile", p] if profile_path.replace(*p).is_some() => {
                return fail("`--fuel-profile` is given more than once\n  hint: give it once".into())
            }
            ["--fuel-profile", _] => {}
            _ => rest.extend(pair),
        }
    }
    let (tests, out) = captured(json, || test_setup(path, &rest, &[]));
    let mut tests = match tests {
        Ok(t) => t,
        Err(_) => {
            if json {
                let line = json!({"ok": false, "passed": 0, "failed": 0, "tests": [], "errors": out.errors});
                println!("{line}");
            }
            return 2;
        }
    };
    // Printed before any test runs; in `--json`, the object's `warnings` (LIB16).
    let warnings = warning_rows(&tests.prog, &tests.program);
    let clocks = clock_warnings(&tests);
    if !json {
        eprint_warnings(&warnings);
        for w in &clocks {
            eprintln!("kio: warning: {}", w["message"].as_str().unwrap_or_default());
            eprintln!("  hint: {}", w["hint"].as_str().unwrap_or_default());
        }
    }
    let warnings: Vec<_> = (warnings.into_iter().map(|(w, _)| w)).chain(clocks).collect();
    let mut profile_file = None;
    if let Some(p) = profile_path {
        // The grants file's flags as written, fakes and records included.
        let given = match with_grants(&rest) {
            Ok((f, _)) => f,
            Err(code) => return code,
        };
        if let Some(why) = test_profile_refusal(p, &tests, &given) {
            return refuse(why);
        }
        let own: Vec<FileId> = (tests.prog.ids.iter().copied())
            .chain(
                tests
                    .grants_file
                    .as_ref()
                    .and_then(|g| kio_host::path_id(g.path.as_ref()).ok()),
            )
            .collect();
        match open_profile(p) {
            Ok(f) => match opened_refusal(&f, "--fuel-profile", p, &own, true) {
                Some(why) => return refuse(why),
                None => profile_file = Some(f),
            },
            Err(e) => return refuse(format!("--fuel-profile {p}: {e}")),
        }
        tests.setup.profile = Some(Arc::default());
    }
    let n = jobs(&tests.flags, opens_db(&tests.program));
    if let Err(e) = threads(&mut tests, n) {
        return internal(format!("{e:#}"));
    }
    let results = run_tests(&tests);
    if let (Some(path), Some(f), Some(all)) = (profile_path, profile_file, &tests.profile) {
        let (p, total) = &*all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = write_profile(f, &p.table(*total, "fuel", None)) {
            eprintln!("kio: --fuel-profile {path}: {e}");
        }
        eprint!(
            "fuel profile of every run ({path} has every row): {}",
            p.table(*total, "fuel", Some(20))
        );
    }
    let failed = results.iter().filter(|r| r.error.is_some()).count();
    let passed = results.len() - failed;
    if json {
        let rows: Vec<_> = results.iter().map(result_json).collect();
        println!(
            "{}",
            json!({"ok": failed == 0, "passed": passed, "failed": failed, "tests": rows,
                "warnings": warnings,
                "runtime_cache": runtime_cache_json(tests.engine.runtime_cache_served())})
        );
    } else {
        for r in &results {
            test_lines(&tests, r, verbose).iter().for_each(|l| println!("{l}"));
        }
        if verbose {
            let (hits, misses) = Kio::runtime_cache_stats();
            let served = if tests.engine.runtime_cache_served() {
                "served from the binary"
            } else {
                "compiled from source"
            };
            println!("runtime: {served} ({hits} cache hits, {misses} misses)");
        }
        println!("{passed} passed, {failed} failed");
    }
    i32::from(failed > 0)
}

/// A warning for each `--clock name` of the grants file that is the system clock when a test to
/// run reaches `name.now_ms` (H61): a fixed-time assertion would pass or fail by the day. As
/// `--json` rows `{message, hint, file, line, col}`; the message names the line, shown escaped.
fn clock_warnings(tests: &Tests) -> Vec<serde_json::Value> {
    let lines = GRANTS_LINES.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut rows = Vec::new();
    for (at, line) in &lines {
        // `--clock name` alone is the system clock; `name=fixed:T` is not (a bad value is
        // `run_program`'s to report).
        let Some(name) = line.strip_prefix("--clock ").filter(|v| !v.contains('=')) else {
            continue;
        };
        let reaches = (tests.program.tests().iter())
            .filter(|t| t.name.contains(&tests.filter) && !tests.skip.contains(&t.name))
            .any(|t| {
                let a = tests.authority(t).1;
                (a.funcs.get("main").into_iter().flatten()).any(|(leaf, ms)| leaf == name && ms.contains("now_ms"))
            });
        if !reaches {
            continue;
        }
        let (file, n) = at.rsplit_once(':').unwrap_or((at, "0"));
        rows.push(json!({
            "message": format!("`--clock {}` in {} is the system clock in tests too", kio_host::escape_shown(name), kio_host::escape_shown(at)),
            "hint": format!("give the tests `--clock {}=fixed:2026-01-01T00:00:00Z` in a tests grants file", kio_host::escape_shown(name)),
            "file": file,
            "line": n.parse::<usize>().unwrap_or(0),
            "col": 1,
        }));
    }
    rows
}

/// `--json`'s `runtime_cache`: whether this command's engine takes the runtime's native code
/// from the binary, and the lookups Cranelift made in it (C18, host/src/runtime_cache.rs).
fn runtime_cache_json(served: bool) -> serde_json::Value {
    let (hits, misses) = Kio::runtime_cache_stats();
    json!({"served": served, "hits": hits, "misses": misses})
}

/// `kio test --json`'s row for `r`.
fn result_json(r: &TestResult) -> serde_json::Value {
    let ms = (r.ms * 10.0).round() / 10.0;
    let mut row = json!({"name": r.name, "ok": r.error.is_none(), "ms": ms, "error": r.error, "log": r.log,
        "fuel": r.used.map(|u| u.fuel), "peak_memory": r.used.map(|u| u.peak_memory)});
    if r.error.is_some() && !r.unmatched.is_empty() {
        row["unmatched"] = json!(r.unmatched);
    }
    row["contracts"] = (r.contracts.iter())
        .map(|(f, n, i)| json!({"function": f, "clauses": n, "invariants": i}))
        .collect();
    row["notes"] = match r.error {
        None => json!(test_notes(r)),
        Some(_) => json!([]),
    };
    if let Some(p) = &r.prop {
        let input = (p.input.as_ref()).map(|(vs, _)| {
            vs.iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect::<serde_json::Map<_, _>>()
        });
        row["cases"] = json!(p.compiled);
        row["compiled"] = json!(p.compiled);
        row["seed"] = json!(p.seed);
        row["discarded"] = json!(p.discarded);
        row["shrinks"] = json!(p.shrinks);
        row["weak"] = json!(p.weak());
        row["discards"] = (p.discards.iter())
            .map(|((f, i), n)| json!({"function": f, "clause": "requires", "index": i, "cases": n}))
            .collect();
        row["input"] = json!(input);
    }
    row
}

/// Runs every test of `tests` whose name contains its filter, sorted by key. With `jobs` above
/// 1 the example tests run first, on that many threads, then each property, its cases on them.
fn run_tests(tests: &Tests) -> Vec<TestResult> {
    let all: Vec<lang::TestFn> = (tests.program.tests().into_iter())
        .filter(|t| t.name.contains(&tests.filter) && !tests.skip.contains(&t.name))
        .collect();
    if tests.jobs <= 1 {
        return all.iter().map(|t| run_test(tests, t)).collect();
    }
    let examples: Vec<&str> = (all.iter().filter(|t| t.inputs.is_empty()))
        .map(|t| t.name.as_str())
        .collect();
    let setup = &tests.setup;
    let mut done = Vec::new();
    ordered(
        tests.jobs,
        examples.len(),
        || {
            let local = setup.tests();
            let fns = local.program.tests();
            (local, fns)
        },
        |(local, fns), i| run_test(local, test_fn(fns, examples[i])),
        |r| {
            done.push(r);
            true
        },
    );
    let mut done = done.into_iter();
    (all.iter())
        .map(|t| match t.inputs.is_empty() {
            true => done.next().expect("every example ran"),
            false => run_test(tests, t),
        })
        .collect()
}

/// Test `name` of `fns`, which has it.
fn test_fn<'a>(fns: &'a [lang::TestFn], name: &str) -> &'a lang::TestFn {
    fns.iter().find(|t| t.name == name).expect("the program has the test")
}

/// The most runs one `kio review` has at once: the HTTP worker pool holds 16 runs each sending a
/// full batch (`kio_host::MAX_HTTP_WORKERS`).
const MAX_JOBS: usize = 16;

/// Runs a test may take at once (`Setup::jobs`) when no test can see another's effects: each
/// grant of `flags` is read-only (a `:ro` `Dir`, a key, a secret, a value), fresh per run
/// (`:memory:`) or fixed (a seeded `Rng`, a fixed `Clock`), and its fakes are its own. Any other
/// grant (a writable file or directory, a real host, a `Log`) runs every test in key order, as
/// `kio test` does. When a test takes a `Db` (`db`), as many as SQLite's heap, shared by the
/// process (`db::HEAP_MAX`), holds at `--db-mb` each, so no run is refused for another's rows.
fn jobs(flags: &[String], db: bool) -> usize {
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("KIO_TEST_SERIAL").is_some() {
        return 1;
    }
    let independent = flags.chunks(2).all(|p| {
        let target = p[1].split_once('=').map_or("", |(_, t)| t);
        match p[0].as_str() {
            "--hmac" | "--secret" | "--value" | "--http-methods" | "--http-header" | "--kv-mb" | "--db-mb" => true,
            "--dir" => target.ends_with(":ro"),
            "--kv" => target == ":memory:" || target.starts_with("contended:"),
            "--db" => target == ":memory:" || target == ":memory::ro",
            "--clock" => target.starts_with("fixed:"),
            "--rng" => target.starts_with("seed:"),
            f => LIMIT_FLAGS.contains(&f),
        }
    });
    if !independent {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_JOBS));
    let db_mb = (flags.chunks(2).rev())
        .find(|p| p[0] == "--db-mb")
        .and_then(|p| p[1].parse::<u64>().ok())
        .unwrap_or(kio_host::db::DB_MB);
    let fit = (kio_host::db::HEAP_MAX as u64 >> 20) / db_mb.max(1);
    match db {
        true => cores.min(fit as usize).max(1),
        false => cores,
    }
}

/// Runs `tests` on `n` threads (`ordered`). Runs on more than half the cores compile each on its
/// own thread: Wasmtime's threads would come on top of them, and a run near its --timeout could
/// cross it.
fn threads(tests: &mut Tests, n: usize) -> wasmtime::Result<()> {
    tests.setup.jobs = n;
    let cores = std::thread::available_parallelism().map_or(1, |c| c.get());
    if n > 1 && n * 2 > cores {
        tests.setup.engine = tests.engine.one_thread()?;
    }
    Ok(())
}

/// Whether a test of `program` takes a `Db`.
fn opens_db(program: &lang::Program) -> bool {
    program
        .tests()
        .iter()
        .any(|t| t.params.iter().any(|(_, ty)| ty == "Db"))
}

/// A place among the test runs a process has at once (`RUN_LIMIT`), given back when dropped:
/// both sides of a review run their tests together.
struct RunPlace;

static RUNS: (std::sync::Mutex<usize>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// The most test runs at once in this process: `MAX_JOBS`, or what `kio review` sets (`jobs`).
static RUN_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(MAX_JOBS);

impl RunPlace {
    fn take() -> RunPlace {
        let limit = RUN_LIMIT.load(std::sync::atomic::Ordering::Relaxed).max(1);
        let mut live = RUNS.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *live >= limit {
            live = RUNS.1.wait(live).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *live += 1;
        RunPlace
    }
}

impl Drop for RunPlace {
    fn drop(&mut self) {
        *RUNS.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        RUNS.1.notify_one();
    }
}

/// Runs `f(state, i)` for each `i` in `0..n` and hands each result to `take` on this thread, in
/// order of `i`; once `take` returns false no later `i` starts. With `jobs` above 1, up to `jobs`
/// threads run `f`, each on a state of its own from `init`; `take` sees what it would with one.
fn ordered<S, R: Send>(
    jobs: usize,
    n: usize,
    init: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, usize) -> R + Sync,
    mut take: impl FnMut(R) -> bool,
) {
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    use std::sync::{Condvar, Mutex, PoisonError};
    if n == 0 {
        return;
    }
    if jobs <= 1 {
        let mut state = init();
        for i in 0..n {
            if !take(f(&mut state, i)) {
                return;
            }
        }
        return;
    }
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let done: (Mutex<Vec<Option<std::thread::Result<R>>>>, Condvar) =
        (Mutex::new((0..n).map(|_| None).collect()), Condvar::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(n) {
            let work = || {
                let mut state = None;
                while !stop.load(Relaxed) {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= n {
                        break;
                    }
                    let r = catch_unwind(AssertUnwindSafe(|| f(state.get_or_insert_with(&init), i)));
                    let failed = r.is_err();
                    done.0.lock().unwrap_or_else(PoisonError::into_inner)[i] = Some(r);
                    done.1.notify_all();
                    if failed {
                        break;
                    }
                }
            };
            // Checking and lowering run natively, as on `main`'s thread.
            let t = std::thread::Builder::new().stack_size(kio_host::RUN_STACK);
            t.spawn_scoped(scope, work).expect("cannot start a thread");
        }
        for i in 0..n {
            let mut slots = done.0.lock().unwrap_or_else(PoisonError::into_inner);
            let r = loop {
                match slots[i].take() {
                    Some(r) => break r,
                    None => slots = done.1.wait(slots).unwrap_or_else(PoisonError::into_inner),
                }
            };
            drop(slots);
            let more = match r {
                Ok(r) => take(r),
                Err(panic) => {
                    stop.store(true, Relaxed);
                    resume_unwind(panic)
                }
            };
            if !more {
                stop.store(true, Relaxed);
                break;
            }
        }
    });
}

/// `result_lines`, with `verbose` the fuel and peak memory `r` used on its first line, and a note
/// when an example test used more fuel than `--listen` gives a request (T3).
fn test_lines(tests: &Tests, r: &TestResult, verbose: bool) -> Vec<String> {
    let mut out = result_lines(tests, r);
    let Some(u) = r.used else { return out };
    if verbose {
        out[0] += &format!("  (fuel {}; peak memory {} KB)", commas(u.fuel), u.peak_memory >> 10);
    }
    let per_request = Limits::web().fuel;
    if r.prop.is_none() && u.fuel > per_request {
        out.push(format!(
            "note: {} used {} fuel; --listen gives each request {} (raise it with --fuel)",
            r.name,
            commas(u.fuel),
            commas(per_request)
        ));
    }
    out
}

/// The lines `kio test` prints for `r`: `ok   name`, or `FAIL name` and the failure in full;
/// what it checked (its cases, the contracts it reaches), and a note when that is little.
fn result_lines(tests: &Tests, r: &TestResult) -> Vec<String> {
    let mut parts: Vec<String> = r.prop.iter().map(PropInfo::summary).collect();
    if let Some(c) = contracts_note(r) {
        parts.push(format!("contracts: {c}"));
    }
    let summary = match parts.is_empty() {
        true => String::new(),
        false => format!("  ({})", parts.join("; ")),
    };
    let Some(e) = &r.error else {
        let mut out = vec![format!("ok   {}{summary}", r.name)];
        out.extend(test_notes(r));
        return out;
    };
    let mut out = vec![format!("FAIL {}{summary}", r.name)];
    if let Some((input, shrunk)) = r.prop.as_ref().and_then(|p| p.input.as_ref()) {
        let shown: Vec<String> = input.iter().map(|(n, v)| format!("{n} = {v}")).collect();
        let label = if *shrunk { "minimal input" } else { "input" };
        let line = lang::eval::clip(&shown.join(", ")).into_owned();
        out.push(format!("  {label}: {}", kio_host::escape_shown(&line)));
        if *shrunk {
            let n = r.prop.as_ref().map_or(0, |p| p.shrinks);
            let stopped = if n == MAX_SHRINK_RUNS {
                "; shrinking stopped after 200 runs"
            } else {
                ""
            };
            out.push(format!("  shrunk in {n} compiled runs{stopped}"));
        }
    }
    out.extend(error_lines(e).into_iter().map(|l| format!("  {l}")));
    // The paths are the program's: escaped, as a message is.
    out.extend(r.unmatched.iter().map(|u| format!("  {}", kio_host::escape_shown(u))));
    if !r.log.is_empty() {
        out.push("  log:".into());
        out.extend(r.log.lines().map(|l| format!("    {l}")));
    }
    if let Some(p) = &r.prop {
        let cases = if tests.cases == DEFAULT_CASES {
            String::new()
        } else {
            format!(" --cases {}", tests.cases)
        };
        let (file, name) = (shell_word(&tests.path), shell_word(&r.name));
        let given: String = tests.given.iter().map(|f| format!(" {}", shell_word(f))).collect();
        out.push(format!(
            "  rerun: kio test {file} --filter {name} --seed {}{cases}{given}",
            p.seed
        ));
    }
    out
}

/// The contracts and invariants test `r` reaches: `after_failure 3 clauses, backoff 1 clause,
/// display_name invariant 1.1`.
fn contracts_note(r: &TestResult) -> Option<String> {
    let mut each: Vec<String> = Vec::new();
    for (f, n, invariants) in &r.contracts {
        if *n > 0 {
            each.push(format!(
                "{} {n} {}",
                short(f),
                if *n == 1 { "clause" } else { "clauses" }
            ));
        }
        each.extend(invariants.iter().map(|i| format!("{} invariant {i}", short(f))));
    }
    (!each.is_empty()).then(|| each.join(", "))
}

/// The notes on a passing test `r` (H73): it asserts nothing and reaches no contract, so it
/// passes whatever its code computes; or, a property, most of its inputs were discarded.
fn test_notes(r: &TestResult) -> Vec<String> {
    let mut out = Vec::new();
    if !r.asserts && r.contracts.is_empty() {
        out.push(format!("note: {} asserts nothing and reaches no contract", r.name));
    }
    if let Some(p) = r.prop.as_ref().filter(|p| p.weak()) {
        out.push(format!(
            "note: {} is weak: {} of {} inputs discarded; map the input into the precondition (`within`) rather than discard it",
            r.name, p.discarded, p.compiled
        ));
    }
    out
}

/// `n` with a comma every three digits: `10,000,000`.
fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// An error as `--json` shows one, as text: `file:line:col: message`, then its hint. The program
/// writes the message: escaped (`message_lines`), it is one line (but for an `assert_eq`
/// failure's `left:` and `right:` lines) with no terminal escape, so it cannot print a forged
/// `ok` or count.
fn error_lines(e: &serde_json::Value) -> Vec<String> {
    if e["kind"] == "contract" {
        let at = |v: &serde_json::Value| {
            (v["file"].as_str()).map(|f| format!("{}:{}:{}", kio_host::escape_shown(f), v["line"], v["col"]))
        };
        let mut out = contract_lines(e, at(&e["call_site"]));
        if let Some(a) = at(e) {
            out[0] = format!("{a}: {}", out[0]);
        }
        out.push(format!("hint: {}", e["hint"].as_str().unwrap_or_default()));
        return out;
    }
    let sides = match (e["left"].as_str(), e["right"].as_str()) {
        (Some(l), Some(r)) => Some([l, r]),
        _ => None,
    };
    let mut lines = kio_host::message_lines(e["message"].as_str().unwrap_or_default(), sides);
    let message = lines.remove(0);
    let mut out = vec![match (e["file"].as_str(), e["line"].as_u64(), e["col"].as_u64()) {
        (Some(f), Some(l), Some(c)) => format!("{}:{l}:{c}: {message}", kio_host::escape_shown(f)),
        _ => message,
    }];
    out.extend(lines);
    if let Some(h) = e["hint"].as_str() {
        out.push(format!("hint: {}", kio_host::escape_shown(h)));
    }
    out
}

/// The flags, program and filter of `kio test path flags`, or the exit code once the error is
/// reported. A fake FILE in `read` is not read again (`kio review` reads each once for both sides).
fn test_setup(path: &str, flags: &[&str], read: &FakeReads) -> Result<Tests, i32> {
    test_setup_of(path, None, flags, read, &[])
}

/// `test_setup` of `prog` when given (`kio review`: a program read once, or OLD's modules under
/// an empty root), else of the program read from `path`; without each `--http-record` of
/// `unrecorded` (`kio review`: one no test of OLD's can take).
fn test_setup_of(
    path: &str,
    prog: Option<Program>,
    flags: &[&str],
    read: &FakeReads,
    unrecorded: &[String],
) -> Result<Tests, i32> {
    let usage = || fail(format!("usage: kio test <prog.kio> {TEST_USAGE}"));
    if !flags.len().is_multiple_of(2) {
        return Err(usage());
    }
    let mut filter = String::new();
    let (mut cases, mut seed) = (DEFAULT_CASES, DEFAULT_SEED);
    let mut rest = Vec::new();
    for pair in flags.chunks(2) {
        match pair {
            ["--filter", f] => filter = f.to_string(),
            ["--cases", n] => match n.parse::<usize>() {
                Ok(n) if (1..=MAX_CASES).contains(&n) => cases = n,
                _ => return Err(fail(format!("--cases {n}: expected 1 to {MAX_CASES}"))),
            },
            ["--seed", s] => match s.parse::<u64>() {
                Ok(s) => seed = s,
                Err(_) => return Err(fail(format!("--seed {s}: expected a non-negative integer"))),
            },
            [flag, _] if *flag == "--grants" || LIMIT_FLAGS.contains(flag) => rest.extend(pair),
            ["--kio", _] => {
                return Err(fail(
                    "`--kio` is not a flag of kio test\n  hint: pin the kio in the --grants file: `--kio VERSION` or `--kio VERSION sha256:HEX`".into(),
                ))
            }
            [flag, _] if RUN_FLAGS.contains(flag) || *flag == "--http-record" => {
                return Err(fail(format!(
                    "`{flag}` is not a flag of kio test\n  hint: name grants in a --grants file, one flag per line"
                )))
            }
            _ => return Err(usage()),
        }
    }
    let (mut flags, grants) = with_grants(&rest)?;
    flags = (flags.chunks(2))
        .filter(|p| !(p[0] == "--http-record" && p.get(1).is_some_and(|v| unrecorded.contains(v))))
        .flatten()
        .cloned()
        .collect();
    let server = ["--audit", "--listen", "--ws-origin", "--host", "--body-mb"];
    if let Some(flag) = flags.iter().step_by(2).find(|f| server.contains(&f.as_str())) {
        return Err(fail(format!(
            "`{flag}` is not for kio test\n  hint: remove it from the grants file; a test runs once, without a server or an audit log"
        )));
    }
    // Checked once here, as `run_program` checks them, so a bad value is a usage error, not a
    // failure of every test.
    let mut stack = Limits::default().stack;
    for pair in flags.chunks(2) {
        let [flag, n] = pair else { continue };
        if !LIMIT_FLAGS.contains(&flag.as_str()) && flag != "--kv-mb" && flag != "--db-mb" {
            continue;
        }
        let Some(v) = n.parse::<u64>().ok().filter(|&v| v > 0) else {
            return Err(fail(format!("{flag} {n}: expected a positive integer")));
        };
        if flag == "--stack" && v > (kio_host::MAX_STACK >> 10) as u64 {
            return Err(fail(format!("--stack {n}: at most {} KB", kio_host::MAX_STACK >> 10)));
        }
        // As `run_program` reads it; `Kio::sharing` refuses an engine for another stack.
        if flag == "--stack" {
            stack = (v as usize).saturating_mul(1 << 10);
        }
    }
    http_names(&flags).map_err(fail)?;
    // A malformed `contended:N` is a usage error here, not a failure of every test that takes it.
    // So is a name granted twice when one of the grants is contended: each run sees it as
    // `:memory:`, so this is the only place the spec as written is known.
    let mut kvs: Vec<(&str, &str)> = Vec::new();
    for pair in flags.chunks(2).filter(|p| p[0] == "--kv") {
        let (name, spec) = pair[1].split_once('=').unwrap_or_default();
        if let Some(Err(e)) = kio_host::kv::contended(name, spec) {
            return Err(fail(e));
        }
        let contended = |s: &str| s.starts_with("contended:");
        if kvs.iter().any(|(n, s)| *n == name && (contended(s) || contended(spec))) {
            return Err(fail(format!(
                "--kv {name}={spec}: `{name}` is granted twice\n  hint: give each store one name"
            )));
        }
        kvs.push((name, spec));
    }
    let fakes = take_fakes(&mut flags, read)?;
    let records = take_records(&mut flags, &fakes).map_err(fail)?;
    let prog = match prog {
        Some(p) => p,
        None => read_program(path)?,
    };
    let pairs: Vec<(&str, &str)> = prog.files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    let program = match lang::check_files_for_tests(&pairs, &lang::CapTable::v0()) {
        Ok(p) => p,
        Err(diags) => {
            print_diags(&prog, diags.into_iter().map(Diag::from).collect(), "check");
            return Err(2);
        }
    };
    // A record binds per test, as every grant does (T8): a file whose tests do not take the
    // fake runs without it (one grants file serves two entries). When tests take the fake but
    // none takes the `Dir` too, the record is a typo: its test would find no records.
    let takes = |t: &lang::TestFn, name: &str, ty: &str| t.params.iter().any(|(n, k)| n == name && k == ty);
    let tests = program.tests();
    for (grant, dir) in &records {
        let used = tests.iter().any(|t| takes(t, grant, "Http"));
        if used && !tests.iter().any(|t| takes(t, grant, "Http") && takes(t, dir, "Dir")) {
            return Err(fail(format!(
                "--http-record {grant}={dir}: no test takes both `{grant}: Http` and `{dir}: Dir`\n  hint: give the Dir parameter's name after `=`, or add `{dir}: Dir` to the test that takes `{grant}: Http`"
            )));
        }
    }
    // A filter that matches nothing is a typo, not a pass.
    if !filter.is_empty() && !program.tests().iter().any(|t| t.name.contains(&filter)) {
        return Err(fail(format!(
            "no test matches `{filter}`\n  hint: a test runs when its name (`util::t` in a module) contains the filter"
        )));
    }
    let engine = Shared::new(stack).map_err(|e| internal(format!("{e:#}")))?;
    Ok(Tests::new(
        program,
        Setup {
            prog,
            flags,
            grants_file: grants.file,
            filter,
            path: path.to_string(),
            given: rest.iter().map(|f| f.to_string()).collect(),
            cases,
            seed,
            fakes,
            records,
            mutant: false,
            engine,
            jobs: 1,
            skip: Vec::new(),
            profile: None,
        },
    ))
}

/// Each `--http` grant name of a test grants file an identifier: a grant no test takes is never
/// bound, so nothing else checks it, and `kio review` shows it.
fn http_names(flags: &[String]) -> Result<(), String> {
    for pair in flags.chunks(2).filter(|p| p[0] == "--http") {
        let name = pair[1].split_once('=').map_or(pair[1].as_str(), |(n, _)| n);
        if !is_ident(name) {
            return Err(format!(
                "--http {}: `{}` is not a grant name\n  hint: name the test's Http parameter (letters, digits, _): `--http hook=fake:hook.http`",
                kio_host::escape_line(&pair[1]),
                kio_host::escape_line(name)
            ));
        }
    }
    Ok(())
}

/// Each fake FILE already read, by path as the grants file names it: its bytes, or why not.
type FakeReads = [(String, Result<Vec<u8>, String>)];

/// Take each `--http name=fake:FILE` out of `flags`, with FILE read once (`fake_file`).
fn take_fakes(flags: &mut Vec<String>, read: &FakeReads) -> Result<Vec<(String, Arc<FakeFile>)>, i32> {
    let (mut fakes, mut rest) = (Vec::new(), Vec::new());
    for pair in flags.chunks(2) {
        let spec = pair[1].split_once('=').filter(|_| pair[0] == "--http");
        match spec.and_then(|(name, o)| Some(name).zip(o.strip_prefix("fake:"))) {
            Some((name, path)) => fakes.push((name.to_string(), fake_file(name, path, flags, read).map_err(fail)?)),
            None => rest.extend(pair.iter().cloned()),
        }
    }
    *flags = rest;
    Ok(fakes)
}

/// Take each `--http-record grant=dir` out of `flags` (T4b): `grant` must be one of `fakes`, at
/// most once, and `dir` no `--dir` of `flags`, since records go only to a test's default
/// temporary `Dir` (nothing stale from an earlier run is read).
fn take_records(flags: &mut Vec<String>, fakes: &[(String, Arc<FakeFile>)]) -> Result<Vec<(String, String)>, String> {
    let (mut records, mut rest): (Vec<(String, String)>, Vec<String>) = (Vec::new(), Vec::new());
    for pair in flags.chunks(2) {
        if pair[0] != "--http-record" {
            rest.extend(pair.iter().cloned());
            continue;
        }
        let spec = &pair[1];
        let at = format!("--http-record {spec}");
        let Some((grant, dir)) = spec.split_once('=').filter(|(g, d)| is_ident(g) && is_ident(d)) else {
            return Err(format!(
                "{at}: expected grant=dir\n  hint: name a fake Http grant and a Dir parameter: `--http-record hook=sent`"
            ));
        };
        if !fakes.iter().any(|(n, _)| n == grant) {
            return Err(format!(
                "{at}: {grant} is not a fake\n  hint: a real grant's requests are in the audit log (--audit)"
            ));
        }
        if records.iter().any(|(g, _)| g == grant) {
            return Err(format!(
                "{at}: `{grant}` is recorded twice\n  hint: give one --http-record {grant}"
            ));
        }
        let granted = flags
            .chunks(2)
            .any(|p| p[0] == "--dir" && p[1].split('=').next() == Some(dir));
        if granted {
            return Err(format!(
                "{at}: the file grants `--dir {dir}`, and records go to a fresh temporary Dir\n  hint: remove --dir {dir}"
            ));
        }
        records.push((grant.to_string(), dir.to_string()));
    }
    *flags = rest;
    Ok(records)
}

/// FILE of `--http name=fake:FILE`, under the grants file's rules: a regular file of at most
/// 1 MiB, with no other hard links, not inside a writable `--dir` nor the file of a `--log`,
/// `--kv` or `--db` of `flags` (the program could rewrite its next run's answers); then parsed,
/// and each entry's method one the grant allows. FILE's bytes come from `read` when it has them.
fn fake_file(name: &str, path: &str, flags: &[String], read: &FakeReads) -> Result<Arc<FakeFile>, String> {
    let at = format!("--http {name}=fake:{path}");
    let own = "\n  hint: give kio a fake file of its own";
    let changes = "the program could rewrite its next run's answers";
    // A directory has links of its own: say what it is, not that.
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(format!("{at}: {}", Unread::NotRegular));
    }
    if std::fs::metadata(path).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1) {
        return Err(format!(
            "{at}: `{path}` has other hard links; {changes} through one{own}"
        ));
    }
    for pair in flags.chunks(2) {
        let Some((n, target)) = pair[1].split_once('=') else {
            continue;
        };
        let flag = &pair[0];
        let (target, ro) = match flag.as_str() {
            "--log" => (kio_host::log_split(target).0, false),
            _ => kio_host::kv::split_spec(target),
        };
        let why = match flag.as_str() {
            "--dir"
                if !ro && kio_host::path_id(target.as_ref()).is_ok_and(|id| kio_host::within(path.as_ref(), id)) =>
            {
                format!("is inside `--dir {n}={target}`")
            }
            // A store's files are its own beside it: a compaction's `.tmp`, SQLite's sidecars.
            "--log" | "--kv" | "--db"
                if ["", ".tmp", "-wal", "-journal", "-shm"]
                    .iter()
                    .any(|s| same_file(path, &format!("{target}{s}"))) =>
            {
                format!("is a file of `{flag} {n}`")
            }
            _ => continue,
        };
        return Err(format!("{at}: `{path}` {why}; {changes}{own}"));
    }
    let bytes = match read.iter().find(|(p, _)| p == path) {
        Some((_, bytes)) => bytes.clone(),
        None => read_fake(path),
    };
    let bytes = bytes.map_err(|e| grants_path(path, format!("{at}: {e}")))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{at}: not UTF-8"))?;
    let file = Arc::new(kio_host::fake::parse(path, &text)?);
    let mut origin = Origin::fake(file.clone(), None);
    let list = flags.chunks(2).find_map(|p| match p[1].split_once('=') {
        Some((n, list)) if p[0] == "--http-methods" && n == name => Some(list),
        _ => None,
    });
    // A bad list is `run_program`'s to report, as for a real grant.
    if let Some(Err(_)) = list.map(|l| origin.allow_methods(l)) {
        return Ok(file);
    }
    if let Some(e) = file.entries.iter().find(|e| !origin.allows(e.method)) {
        return Err(format!(
            "{path}:{}: {} {}: --http {name} grants only {}\n  hint: add {} to --http-methods {name}, or drop the entry",
            e.line,
            e.method,
            kio_host::escape_shown(&e.path),
            origin.granted_methods().join(", "),
            e.method
        ));
    }
    Ok(file)
}

/// The bytes of a fake FILE, or why they cannot be read (after `--http name=fake:FILE: `).
fn read_fake(path: &str) -> Result<Vec<u8>, String> {
    match read_regular(path.as_ref(), GRANTS_MAX, false) {
        Ok(bytes) => Ok(bytes),
        Err(Unread::TooLarge) => {
            Err("over 1 MiB\n  hint: a fake file holds a few answers; write each body small".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Runs test `t` of `tests`: an example test once, a property on its cases (`run_property`).
fn run_test(tests: &Tests, t: &lang::TestFn) -> TestResult {
    let start = std::time::Instant::now();
    let (error, log, prop, used, unmatched) = match t.inputs.is_empty() {
        true => {
            let r = run_once(tests, t, None, 1);
            (r.error, r.log, None, r.used, r.unmatched)
        }
        false => {
            let (error, log, info) = run_property(tests, t);
            let used = info.used;
            (error, log, Some(info), used, Vec::new())
        }
    };
    let reach = lang::reachable(&tests.program, [t.name.as_str()]);
    let mut contracts: Vec<(String, usize, Vec<String>)> = Vec::new();
    for c in lang::contract_clauses(&tests.program)
        .iter()
        .filter(|c| reach.contains(&c.function))
    {
        if contracts.last().is_none_or(|(f, _, _)| *f != c.function) {
            contracts.push((c.function.clone(), 0, Vec::new()));
        }
        let Some((_, n, invariants)) = contracts.last_mut() else {
            continue;
        };
        match c.kind {
            lang::ClauseKind::Invariant => invariants.push(format!("{}.{}", c.loop_index, c.index)),
            _ => *n += 1,
        }
    }
    TestResult {
        name: t.name.clone(),
        error,
        ms: start.elapsed().as_secs_f64() * 1000.0,
        log,
        prop,
        used,
        unmatched,
        contracts,
        asserts: lang::test_detail::asserts(&tests.program, &t.name),
    }
}

/// The hint for a test parameter no grant names: the flag that grants its type, where it goes.
fn grant_hint(tests: &Tests, name: &str, ty: &str) -> String {
    let flag = NAMED.iter().find(|(_, t)| *t == ty).map_or("--grant", |(f, _)| *f);
    match &tests.grants_file {
        Some(file) => format!("add `{flag} {name}=..` to {file}"),
        None => format!("name it in a --grants file: `{flag} {name}=..`"),
    }
}

/// One run of a test: its exit code, its error as `--json` shows one, its `Log` lines, and what
/// it used.
struct Once {
    code: i32,
    error: Option<serde_json::Value>,
    log: String,
    used: Option<Used>,
    unmatched: Vec<String>,
}

/// Runs test `t` of `tests` once, on `case` for a property: the grants file's grant for each
/// parameter it names, else a fresh one by type (a new empty temporary `Dir`, `:memory:` `Kv`
/// and `Db`, `Clock` at `TEST_CLOCK`, `Rng` seeded `rng`, a `Log` into a buffer), all bound and
/// checked by `run_program` as `kio run` binds and checks `main`'s.
fn run_once(tests: &Tests, t: &lang::TestFn, case: Option<(lang::prop::Case, bool)>, rng: u64) -> Once {
    let _place = RunPlace::take();
    // A grant to a parameter of another test, or of another type, is not this test's: one file
    // can grant `k: Kv` to one test and `k: Hmac` to another.
    let mut flags: Vec<String> = Vec::new();
    let mut named = Vec::new();
    let mut temps = Vec::new();
    let mut missing = None;
    for pair in tests.flags.chunks(2) {
        if let Some((_, ty)) = NAMED.iter().find(|(f, _)| *f == pair[0]) {
            let name = pair[1].split('=').next().unwrap_or_default();
            if !t.params.iter().any(|(n, t)| n == name && t == ty) {
                continue;
            }
            named.push(name.to_string());
            // `--db name=:memory::ro` (LIB16): an empty database, read-only, in a fresh file.
            if pair[0] == "--db" && pair[1] == format!("{name}=:memory::ro") {
                match TempDir::new().and_then(|d| std::fs::File::create(d.0.join("empty.db")).map(|_| d)) {
                    Ok(d) => {
                        flags.extend([
                            "--db".to_string(),
                            format!("{name}={}:ro", d.0.join("empty.db").display()),
                        ]);
                        temps.push(d);
                    }
                    Err(e) => missing = Some(("internal", format!("cannot make an empty database: {e}"), None)),
                }
                continue;
            }
        }
        flags.extend(pair.iter().cloned());
    }
    // This test's fakes, made below once the `Dir`s their records go to are open.
    let bound: Vec<&(String, Arc<FakeFile>)> = (tests.fakes.iter())
        .filter(|(name, _)| t.params.iter().any(|(n, ty)| n == name && ty == "Http"))
        .collect();
    named.extend(bound.iter().map(|(name, _)| name.clone()));
    // `(dir, handle)` of each default temporary `Dir` an `--http-record` of a bound fake names.
    let mut opened: Vec<(String, cap_std::fs::Dir)> = Vec::new();
    let mut logs = Vec::new();
    let log = SharedBuf::default();
    for (name, ty) in t.params.iter().filter(|(n, _)| !named.contains(n)) {
        let default = match ty.as_str() {
            "Dir" => match TempDir::new() {
                Ok(d) => {
                    let spec = format!("{name}={}", d.0.display());
                    let recorded =
                        (tests.records.iter()).any(|(g, dir)| dir == name && bound.iter().any(|(n, _)| n == g));
                    // Opened once, just after kio made it (mode 0700); records go through this handle.
                    let handle = if recorded { Some(open_dir(&d.0)) } else { None };
                    temps.push(d);
                    match handle {
                        Some(Err(e)) => {
                            missing = Some(("internal", format!("cannot open a temporary directory: {e}"), None));
                            break;
                        }
                        Some(Ok(h)) => opened.push((name.clone(), h)),
                        None => {}
                    }
                    Some(("--dir", spec))
                }
                Err(e) => {
                    missing = Some(("internal", format!("cannot make a temporary directory: {e}"), None));
                    break;
                }
            },
            "Kv" => Some(("--kv", format!("{name}=:memory:"))),
            "Db" => Some(("--db", format!("{name}=:memory:"))),
            "Clock" => Some(("--clock", format!("{name}={TEST_CLOCK}"))),
            "Rng" => Some(("--rng", format!("{name}=seed:{rng}"))),
            "Log" => {
                logs.push((name.clone(), LogSink::new(Box::new(log.clone()), "test")));
                None
            }
            "Http" | "Hmac" | "Secret" | "Value" => {
                let msg = format!("test `{}` needs `{name}: {ty}`", t.name);
                missing = Some(("grant", msg, Some(grant_hint(tests, name, ty))));
                break;
            }
            _ => {
                let msg = format!("test `{}` needs `{name}: {ty}`", t.name);
                let hint =
                    "only `kio run --listen` grants a server's capabilities; test the handler's logic in a function";
                missing = Some(("grant", msg, Some(hint.to_string())));
                break;
            }
        };
        if let Some((flag, spec)) = default {
            flags.extend([flag.to_string(), spec]);
        }
    }
    // The only place a fake is made: one per test, so each counts its own requests (T4a), with
    // its record's `Dir` handle when the test has that parameter (T4b).
    let mut fakes = Vec::new();
    for (name, file) in bound {
        let dir = (tests.records.iter()).find(|(g, _)| g == name).map(|(_, d)| d);
        let handle = opened.iter().find(|(d, _)| Some(d) == dir).map(|(_, h)| h.try_clone());
        let record = match handle {
            Some(Ok(dir)) => Some(kio_host::fake::Record {
                grant: name.clone(),
                dir,
            }),
            Some(Err(e)) => {
                missing = Some(("internal", format!("cannot open a temporary directory: {e}"), None));
                None
            }
            None => None,
        };
        fakes.push((name.clone(), Origin::fake(file.clone(), record)));
    }
    // Shares each fake's counts with the run's, to list what had no entry.
    let watched = fakes.clone();
    let (code, out) = captured(true, || match missing {
        Some((kind, msg, hint)) => {
            push_error(kind, &msg, hint.as_deref(), None);
            1
        }
        None => {
            let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
            let run = TestRun {
                program: &tests.program,
                test: t,
                authority: tests.authority(t),
                logs,
                case,
                fakes,
                engine: &tests.engine,
                profile: tests.profile.as_deref(),
            };
            let grants = Grants {
                file: tests.grants_file.clone(),
                cli: Vec::new(),
                overrode: Vec::new(),
            };
            run_program(&tests.prog, &flags, &grants, false, Some(run), None, false)
        }
    });
    drop(temps);
    let text = String::from_utf8_lossy(&log.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).into_owned();
    let mut error = out.errors.into_iter().next();
    if code != 0 && error.is_none() {
        error = Some(
            json!({"kind": "internal", "message": "the test failed without an error", "hint": null,
            "file": null, "line": null, "col": null}),
        );
    }
    let unmatched = (watched.iter())
        .filter_map(|(name, o)| o.fake_unmatched().map(|u| format!("{name}: {u}")))
        .collect();
    Once {
        code,
        error,
        log: text,
        used: out.used,
        unmatched,
    }
}

/// `--cases` unless given, and its most; `--seed` unless given.
const DEFAULT_CASES: usize = 100;
const DEFAULT_SEED: u64 = 1;
const MAX_CASES: usize = 100_000;

/// The most runs shrinking a failing case may take.
const MAX_SHRINK_RUNS: usize = 200;

/// What one case did: passed, was discarded by `assume`, or failed with an error as `--json`
/// shows one.
#[derive(Debug, PartialEq)]
enum Verdict {
    Pass,
    /// Where: an `assume`'s, or a `requires` clause's at a call in the property's own body.
    Discard(Option<(String, u64, u64)>),
    Fail(serde_json::Value),
}

impl Verdict {
    fn of(r: &Once) -> Verdict {
        match &r.error {
            _ if r.code == 0 => Verdict::Pass,
            Some(e) if e["kind"] == "runtime" && e["message"] == lang::eval::DISCARDED => {
                let at = (e["file"].as_str()).map(|f| {
                    (
                        f.to_string(),
                        e["line"].as_u64().unwrap_or(0),
                        e["col"].as_u64().unwrap_or(0),
                    )
                });
                Verdict::Discard(at)
            }
            Some(e) => Verdict::Fail(e.clone()),
            None => Verdict::Fail(test_error("internal", "the test failed without an error", None)),
        }
    }

    /// A failure the two engines need not agree on: a limit (compiled code has fuel, memory and
    /// stack limits the interpreter lacks), the interpreter's call depth, or a host error.
    fn unchecked(&self) -> bool {
        let Verdict::Fail(e) = self else { return false };
        let kinds = ["fuel", "memory", "timeout", "stack", "calls", "io", "internal", "grant"];
        kinds.iter().any(|k| e["kind"] == *k) || e["message"] == "evaluation is too deep"
    }

    fn describe(&self) -> String {
        match self {
            Verdict::Pass => "passed".to_string(),
            Verdict::Discard(_) => "discarded".to_string(),
            Verdict::Fail(e) => {
                let at = match (e["line"].as_u64(), e["col"].as_u64()) {
                    (Some(l), Some(c)) => format!(" at {l}:{c}"),
                    _ => String::new(),
                };
                format!("{}{at}", e["message"].as_str().unwrap_or_default())
            }
        }
    }
}

fn test_error(kind: &str, message: &str, hint: Option<&str>) -> serde_json::Value {
    json!({"kind": kind, "message": message, "hint": hint, "file": null, "line": null, "col": null})
}

/// Why property `t` may not take the grant the grants file gives one of its parameters: an
/// `Http` (every case would send real requests), a writable `Dir`, `Kv` or `Db` (cases would
/// share its state), or a `Log` to a file (cases would share it). A parameter the file leaves out gets a fresh grant per case.
fn property_effect(tests: &Tests, t: &lang::TestFn) -> Option<(String, String)> {
    for (name, ty) in &t.params {
        if ty == "Http" {
            let msg = match tests.fakes.iter().any(|(n, _)| n == name) {
                true => format!(
                    "a property may not take `{name}: Http` yet; a fake's answers are counted per test, not per case"
                ),
                false => format!("a property runs many times; `{name}: Http` would repeat real requests"),
            };
            return Some((
                msg,
                "test the call in an example test, or pass the data as a parameter".into(),
            ));
        }
        let flag = match ty.as_str() {
            "Log" => {
                let to_file = |pair: &[String]| {
                    pair[0] == "--log"
                        && pair[1]
                            .split_once('=')
                            .is_some_and(|(n, t)| n == name && kio_host::log_split(t).0 != "-")
                };
                if tests.flags.chunks(2).any(to_file) {
                    let msg = format!("a property runs many times; `{name}: Log` from the grants file would share one file across cases");
                    let hint =
                        format!("use `--log {name}=-`, or leave it out of the grants file for a buffer per case");
                    return Some((msg, hint));
                }
                continue;
            }
            "Dir" => "--dir",
            "Kv" => "--kv",
            "Db" => "--db",
            _ => continue,
        };
        for pair in tests.flags.chunks(2) {
            let Some((n, target)) = pair[1].split_once('=') else {
                continue;
            };
            if pair[0] == flag && n == name && writable_target(flag, target) {
                let msg = format!("a property runs many times; `{name}: {ty}` from the grants file would share its writes across cases");
                let hint = "grant it `:ro`, or leave it out of the grants file for a fresh one per case";
                return Some((msg, hint.into()));
            }
        }
    }
    None
}

/// Whether a `--dir`, `--kv` or `--db` target of `flag` can be written and outlives one run: not
/// `:ro`, not `:memory:`, not a store of a test's own (`--kv name=contended:N`).
fn writable_target(flag: &str, target: &str) -> bool {
    !target.ends_with(":ro") && target != ":memory:" && !(flag == "--kv" && target.starts_with("contended:"))
}

/// Runs property `t` on `tests.cases` generated cases, each compiled in a fresh instance with
/// fresh grants. A failing case is shrunk, each candidate a compiled run, and the smallest runs
/// once more. Its error, the failing run's log, and how the cases ran.
fn run_property(tests: &Tests, t: &lang::TestFn) -> (Option<serde_json::Value>, String, PropInfo) {
    let mut info = PropInfo {
        seed: tests.seed,
        ..PropInfo::default()
    };
    if let Some((msg, hint)) = property_effect(tests, t) {
        return (Some(test_error("grant", &msg, Some(&hint))), String::new(), info);
    }
    info.used = Some(Used {
        fuel: 0,
        calls: 0,
        io: 0,
        peak_memory: 0,
        ms: 0.0,
    });
    let m = lang::lower::lower_entry(&tests.program, &lang::CapTable::v0(), &t.name);
    let (names, tys): (Vec<String>, Vec<lang::ir::Ty>) = lang::prop::inputs(&m).into_iter().unzip();
    // Clipped as assert text is (open question 240), all literals together: the program chose
    // the types.
    let shown = |vs: &[lang::Value]| -> Vec<(String, String)> {
        let mut left = lang::eval::ASSERT_TEXT_MAX;
        let mut each = Vec::new();
        for (name, v) in names.iter().zip(vs) {
            let literal = lang::prop::debug_literal(&m, v);
            each.push((name.clone(), cut(&literal, left)));
            left = left.saturating_sub(literal.len());
        }
        each
    };
    let seed = tests.seed;
    let case = |m: &lang::ir::Module, tys: &[lang::ir::Ty], i: usize| prop_case(m, tys, seed, i);
    // Each `requires` clause by where a discard at it is reported, as `(function, index)`.
    let requires: BTreeMap<(String, u64, u64), (String, usize)> = (lang::contract_clauses(&tests.program).into_iter())
        .filter(|c| c.kind == lang::ClauseKind::Requires)
        .map(|c| {
            let file = c.span.file as usize;
            let (line, col) = lang::line_col(&tests.prog.files[file].1, c.span.start);
            (
                (json_path(&tests.prog, file), line as u64, col as u64),
                (c.function, c.index),
            )
        })
        .collect();
    // The cases in order until one fails, on `jobs` threads (`ordered`).
    let (setup, name) = (&tests.setup, t.name.as_str());
    let mut failed = None;
    ordered(
        tests.jobs,
        tests.cases,
        || {
            let local = setup.tests();
            let m = lang::lower::lower_entry(&local.program, &lang::CapTable::v0(), name);
            let tys: Vec<lang::ir::Ty> = lang::prop::inputs(&m).into_iter().map(|(_, ty)| ty).collect();
            let t = test_fn(&local.program.tests(), name).clone();
            (local, t, m, tys)
        },
        |(local, t, m, tys), i| run_case(local, t, &case(m, tys, i), lang::prop::rng_seed(seed, i as u64)),
        |(verdict, log, used)| {
            info.compiled += 1;
            info.used = info.used.zip(used).map(|(a, b)| Used {
                fuel: a.fuel + b.fuel,
                calls: a.calls + b.calls,
                io: a.io + b.io,
                peak_memory: a.peak_memory.max(b.peak_memory),
                ms: a.ms + b.ms,
            });
            match verdict {
                Verdict::Pass => true,
                Verdict::Discard(at) => {
                    info.discarded += 1;
                    if let Some(c) = at.and_then(|at| requires.get(&at)) {
                        *info.discards.entry(c.clone()).or_default() += 1;
                    }
                    true
                }
                Verdict::Fail(e) => {
                    failed = Some((info.compiled - 1, e, log));
                    false
                }
            }
        },
    );
    if let Some((i, error, log)) = failed {
        let values = case(&m, &tys, i);
        if Verdict::Fail(error.clone()).unchecked() || error["kind"] == "internal" || tests.mutant {
            info.input = Some((shown(&values), false));
            return (Some(error), log, info);
        }
        // Shrink to a smaller case failing the same way, then run that again.
        let kind = error["kind"].clone();
        let rng = lang::prop::rng_seed(seed, i as u64);
        let fails = |vs: &[lang::Value]| {
            let r = run_once(tests, t, Some((lang::prop::Case::new(vs), false)), rng);
            matches!(Verdict::of(&r), Verdict::Fail(e) if e["kind"] == kind)
        };
        let (minimal, runs) = lang::prop::minimize(&m, &tys, values, MAX_SHRINK_RUNS, fails);
        info.shrinks = runs;
        let (verdict, log, _) = run_case(tests, t, &minimal, rng);
        info.input = Some((shown(&minimal), true));
        let error = match verdict {
            Verdict::Fail(e) => e,
            // The smallest case passed when run again: the property is not deterministic.
            other => test_error(
                "internal",
                &format!("the shrunk input {} when run again", other.describe()),
                Some("make the test depend only on its inputs and grants"),
            ),
        };
        return (Some(error), log, info);
    }
    if info.discarded * 10 > info.compiled * 9 {
        let msg = format!("`{}` discarded {} of {} inputs", t.name, info.discarded, info.compiled);
        let hint = "loosen `assume`, or build the inputs inside the test";
        return (Some(test_error("discard", &msg, Some(hint))), String::new(), info);
    }
    (None, String::new(), info)
}

/// Case `i`'s values from `seed`: the same from any lowering of the program.
fn prop_case(m: &lang::ir::Module, tys: &[lang::ir::Ty], seed: u64, i: usize) -> Vec<lang::Value> {
    let mut rng = lang::prop::Rng::for_case(seed, i as u64);
    let size = lang::prop::size_of_case(i);
    tys.iter()
        .map(|ty| lang::prop::generate(m, ty, &mut rng, size))
        .collect()
}

/// Runs one case compiled, in a fresh instance with fresh grants (a default `Rng` seeded `rng`):
/// its verdict, log and what it used. In test builds the interpreter runs it too, as the oracle
/// (`oracle`).
fn run_case(tests: &Tests, t: &lang::TestFn, values: &[lang::Value], rng: u64) -> (Verdict, String, Option<Used>) {
    let case = lang::prop::Case::new(values);
    let compiled = run_once(tests, t, Some((case.clone(), false)), rng);
    let verdict = Verdict::of(&compiled);
    #[cfg(feature = "test-hooks")]
    let verdict = if tests.mutant {
        verdict
    } else {
        oracle(tests, t, case, verdict, rng)
    };
    #[cfg(not(feature = "test-hooks"))]
    drop(case);
    (verdict, compiled.log, compiled.used)
}

/// Test builds only: kio's own CI checks compiled code against the interpreter on every property
/// case its tests run. Unless compiled code stopped at a limit, runs the case in the interpreter
/// with fresh grants; a different verdict is a failure naming both.
#[cfg(feature = "test-hooks")]
fn oracle(tests: &Tests, t: &lang::TestFn, case: lang::prop::Case, compiled: Verdict, rng: u64) -> Verdict {
    if compiled.unchecked() {
        return compiled;
    }
    let interpreted = Verdict::of(&run_once(tests, t, Some((case, true)), rng));
    if interpreted.unchecked() || interpreted == compiled {
        return compiled;
    }
    let msg = format!(
        "compiled and interpreted runs disagree: compiled {}, interpreted {}",
        compiled.describe(),
        interpreted.describe()
    );
    let hint = "a kio bug: please report it with the input and the rerun line";
    Verdict::Fail(test_error("internal", &msg, Some(hint)))
}

/// `s`, or its first `max` bytes cut back to a character boundary and `...` added.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let end = (0..=max).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
    format!("{}...", &s[..end])
}

/// `s` as one shell word: as is if it is plain, else single-quoted.
fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:".contains(c);
    match !s.is_empty() && s.chars().all(plain) {
        true => s.to_string(),
        false => format!("'{}'", s.replace('\'', "'\\''")),
    }
}

/// A buffer a test's `Log` writes to, shown if the test fails.
#[derive(Clone, Default)]
struct SharedBuf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut v = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        v.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A test's own directory: new, empty and private (mode 0700), under the system's temporary
/// directory with a name no other process chose (`mkdir` fails on any existing name, a symlink
/// included). Removed when dropped; `remove_dir_all` never follows a symlink inside it.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> std::io::Result<TempDir> {
        use std::hash::BuildHasher;
        use std::os::unix::fs::DirBuilderExt;
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let salt = std::collections::hash_map::RandomState::new().hash_one(n);
            let path = std::env::temp_dir().join(format!("kio-test-{}-{n}-{salt:016x}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(TempDir(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `run --listen`: check and compile once, then answer requests until Ctrl-C. `audit` is the
/// log's path and each `Dir` grant's `(name, path)`.
#[allow(clippy::too_many_arguments)]
fn serve(
    prog: &Program,
    mut server: Server,
    dirs: Vec<(String, cap_std::fs::Dir)>,
    https: Vec<(String, kio_host::Origin)>,
    kvs: kio_host::KvGrants,
    sources: Sources,
    (listener, ws_origins, hosts): ((tokio::net::TcpSocket, std::net::SocketAddr), Vec<String>, Vec<String>),
    audit: Option<(String, std::fs::File, kio_host::DirPaths)>,
) -> i32 {
    server.sources_read(&prog.paths, prog.deps.clone());
    server.grant_https(https);
    server.grant_kvs(kvs);
    server.grant_sources(sources);
    // H74: what every spooled body may hold at once, in the audit header's limits.
    server.set_spool_budget(&listen::ListenLimits::default());
    if let Some((path, f, dir_paths)) = audit {
        if let Err(e) = server.audit(f, dir_paths) {
            return refuse(format!("--audit {path}: {e}"));
        }
    }
    // `init` runs before the socket listens: a failure serves nothing (H58).
    if let Err(e) = server.start(&dirs) {
        return init_failed(&e);
    }
    // A failure from here (the runtime, `listen` on Linux, where two sockets can bind one port
    // with `SO_REUSEADDR`) leaves the files opened, as a failed open does (open_questions #403).
    match listen::serve(server, dirs, listener, ws_origins, hosts) {
        Ok(()) => 0,
        Err(e) => fail(e),
    }
}

/// `init` (L36) failed, `msg` naming it: `main` did not run, and a server does not start; exit 1.
fn init_failed(msg: &str) -> i32 {
    if json_out() {
        let (message, hint) = match msg.split_once("\n  hint: ") {
            Some((m, h)) => (m, Some(h)),
            None => (msg, None),
        };
        push_error("init", message, hint, None);
    } else {
        // The program's own text (its `Err`), each line escaped as `error` escapes a message.
        let lines: Vec<String> = msg.lines().map(kio_host::escape_shown).collect();
        eprintln!("{}", lines.join("\n"));
    }
    1
}

/// `open_all`'s refusals for `flag`'s (`--kv`, `--db`) grants that need no file opened (H50),
/// with its messages: a name granted twice, an in-memory database `:ro`, a `--db` symlink, a
/// file granted twice.
fn store_refusal(specs: &[(String, String)], flag: &str) -> Option<String> {
    let what = if flag == "--kv" { "store" } else { "database" };
    for (i, (name, spec)) in specs.iter().enumerate() {
        let label = format!("{flag} {name}={spec}");
        if specs[..i].iter().any(|(n, _)| n == name) {
            return Some(format!(
                "{label}: `{name}` is granted twice\n  hint: give each {what} one name"
            ));
        }
        let (path, ro) = kio_host::kv::split_spec(spec);
        if path == ":memory:" {
            if !ro {
                continue;
            }
            return Some(format!(
                "{label}: an in-memory {what} is never read-only\n  hint: drop `:ro`; only this process can write it"
            ));
        }
        // `Db::open` refuses a symlink before `open_all` compares files; `--kv` compares first.
        if flag == "--db" && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(format!(
                "{label}: {path} is a symbolic link\n  hint: grant the file it points to"
            ));
        }
        let same = |s: &String| {
            let p = kio_host::kv::split_spec(s).0;
            p != ":memory:" && same_file(&link_target(p), &link_target(path))
        };
        if let Some((other, _)) = specs[..i].iter().find(|(_, s)| same(s)) {
            return Some(format!(
                "{label}: the same file as {flag} {other}\n  hint: grant one {what} once, or give each grant its own file"
            ));
        }
    }
    None
}

/// Where the symlinks at the end of `path` lead, followed even when nothing is there yet: a
/// grant may name, through a link, the file another grant's open would create.
fn link_target(path: &str) -> String {
    let mut p = std::path::PathBuf::from(path);
    for _ in 0..40 {
        let Ok(next) = std::fs::read_link(&p) else { break };
        p = p.parent().unwrap_or("".as_ref()).join(next);
    }
    p.display().to_string()
}

/// The files the store of `flag` (`--kv name`, `--db name`) at `path` writes: its own first, then
/// a compaction's `.tmp`, or SQLite's `-wal`, `-shm` and `-journal`.
fn store_files(flag: &str, path: &str) -> Vec<String> {
    let own: &[&str] = if flag.starts_with("--kv") {
        &["", ".tmp"]
    } else {
        &["", "-wal", "-shm", "-journal"]
    };
    own.iter().map(|s| format!("{path}{s}")).collect()
}

/// Each file `prog`'s runs read as code, with what it is: the files this run read (the root, each
/// module and dependency, `kio.deps`), then the ones the next run reads if they exist: `kio.deps`
/// beside the root, and `NAME.kio` beside it for each module `kio.deps` supplies (the next run
/// refuses both, and runs the one beside the root once `kio.deps` drops its line).
fn own_files(prog: &Program) -> Vec<(&'static str, String)> {
    // None for a program read from no file (`kio review`'s empty OLD).
    let dir = prog.paths.first().map(|root| root.parent().unwrap_or(".".as_ref()));
    let next = dir.into_iter().flat_map(|dir| {
        std::iter::once(dir.join("kio.deps")).chain(prog.deps.iter().map(|d| dir.join(format!("{}.kio", d.name))))
    });
    (prog
        .paths
        .iter()
        .map(|p| ("the program's source file", p.display().to_string())))
    .chain(next.map(|p| ("a file the next run would read", p.display().to_string())))
    .collect()
}

/// Why a file a flag writes (`written`: `--audit`, `--log`, `--fuel-profile`, each store file) is
/// refused, if one is: it is, or links to, one of `own` (`own_files`), so the run could change
/// the program that runs next (H53).
fn own_source_refusal(written: &[(String, &str)], own: &[(&str, String)]) -> Option<String> {
    for (flag, path) in written {
        if let Some((what, src)) = own.iter().find(|(_, s)| same_file(path, s)) {
            return Some(format!(
                "`{flag}` writes {path}, {what} {src}; the run could change the program that runs next\n  hint: give it a file of its own, outside the program's files"
            ));
        }
    }
    None
}

/// Why the file `f`, just opened for `flag` at `path`, is refused, if it is: it is one of `own`
/// (the program's files and the grants file, as read) or, with `one_name`, has other hard links.
/// Checked on the open handle, so a path changed after its checks is seen (H53).
fn opened_refusal(f: &std::fs::File, flag: &str, path: &str, own: &[FileId], one_name: bool) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let changed = |why: &str| {
        Some(format!(
            "`{flag} {path}` changed while kio was starting: the file opened {why}\n  hint: run again once nothing is changing it"
        ))
    };
    match f.metadata() {
        Err(e) => changed(&format!("cannot be read: {e}")),
        Ok(m) if own.contains(&(m.dev(), m.ino())) => changed("is the program's or the grants file"),
        Ok(m) if one_name && m.nlink() > 1 => changed("has another hard link"),
        Ok(_) => None,
    }
}

/// Whether `a` and `b` name one file: the same path once symlinks resolve, or the same device
/// and inode (so a hard link too).
fn same_file(a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &str| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let resolve = |p: &str| kio_host::resolve(p.as_ref());
    id(a).is_some() && id(a) == id(b) || resolve(a).is_some_and(|r| Some(r) == resolve(b))
}

/// Why the file `path` of `flag` (`--audit`, `--log name`) is refused, if it is: it must not be a
/// `--kv` store's or `--db` database's file (one of `stores`; writing it would corrupt it), lie
/// inside a granted `--dir` (the program could read or replace its own log), or be the file of
/// another flag in `taken`. Checked before any of them is opened.
fn file_refusal(
    flag: &str,
    path: &str,
    stores: &[(String, String)],
    dirs: &[Granted],
    taken: &[(String, &str)],
) -> Option<String> {
    let what = match flag {
        "--audit" => "the audit log",
        "--fuel-profile" => "the profile",
        _ => "the log",
    };
    if kio_host::resolve(path.as_ref()).is_none() {
        return Some(format!(
            "`{flag} {path}` has `.` or `..` past the directories that exist\n  hint: name {what} by a plain path"
        ));
    }
    let same = |p: &str| same_file(path, p);
    for (other, p) in stores {
        if same(p) {
            return Some(format!(
                "`{flag} {path}` is the same file as `{other}`\n  hint: give {what} its own file; writing it would corrupt the store"
            ));
        }
    }
    for (other, p) in taken {
        if same(p) {
            return Some(format!(
                "`{flag} {path}` is the same file as `{other}`\n  hint: give each log its own file"
            ));
        }
    }
    if std::fs::metadata(path).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1) {
        return Some(format!(
            "`{flag} {path}` has another hard link\n  hint: give {what} a file with one name; through the other, a granted directory could append to it"
        ));
    }
    for (d, _, id) in dirs {
        if holds(*id, path) {
            return Some(format!(
                "`{flag} {path}` is inside `--dir {d}`\n  hint: keep {what} outside granted directories, where the program cannot read or replace it"
            ));
        }
    }
    None
}

/// Tests only (debug builds): with `KIO_TEST_PAUSE=P`, create `P.ready` once every path is
/// checked and wait (at most 10 s) for `P.go` before the first open, so a test can change a path
/// between its check and its open (H53).
#[cfg(debug_assertions)]
fn pause_before_opens() {
    let Some(p) = std::env::var_os("KIO_TEST_PAUSE") else {
        return;
    };
    let p = std::path::PathBuf::from(p);
    let _ = std::fs::write(p.with_extension("ready"), "");
    for _ in 0..2000 {
        if p.with_extension("go").exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Open the `--fuel-profile` file before the run, creating it, as `open_append` opens a log: a
/// symlink is never followed, and nothing is truncated until `write_profile`.
fn open_profile(path: &str) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
}

/// Replace `f`'s contents (`open_profile`'s file) with `table`.
fn write_profile(mut f: std::fs::File, table: &str) -> std::io::Result<()> {
    use std::io::Write;
    f.set_len(0)?;
    f.write_all(table.as_bytes())
}

/// The `file:` path of a key grant's value (after `name=`), as the host reads it: `--hmac`
/// drops `:verify`, then `hex:` or `base64:`; `--secret` drops `:verify`; `--http-header` is
/// `Header:SOURCE`.
fn key_file<'a>(flag: &str, value: &'a str) -> Option<&'a str> {
    let source = match flag {
        "--hmac" => {
            let s = value.strip_suffix(":verify").unwrap_or(value);
            ["hex:", "base64:"].iter().find_map(|e| s.strip_prefix(e)).unwrap_or(s)
        }
        "--secret" => value.strip_suffix(":verify").unwrap_or(value),
        "--http-header" => value.split_once(':')?.1,
        _ => return None,
    };
    source.strip_prefix("file:")
}

/// Why `kio test --fuel-profile path` is refused, if it is: `kio run`'s rules against the grants
/// file `given` (as written): not the program's or the grants file, a key or fake file, a
/// store's or a log's file, inside a granted `--dir`, or with other hard links.
fn test_profile_refusal(path: &str, tests: &Tests, given: &[String]) -> Option<String> {
    let flag = "--fuel-profile";
    let mut ours: Vec<(String, String)> = (own_files(&tests.prog).into_iter())
        .map(|(what, p)| (what.to_string(), p))
        .chain(tests.grants_file.clone().map(|g| ("--grants".to_string(), g.path)))
        .collect();
    let mut granted: Vec<Granted> = Vec::new();
    let mut stores: Vec<(String, String)> = Vec::new();
    let mut logs: Vec<(String, &str)> = Vec::new();
    for pair in given.chunks(2) {
        let [f, spec] = pair else { continue };
        let (name, value) = spec.split_once('=').unwrap_or((spec, ""));
        let label = format!("{f} {name}");
        match f.as_str() {
            "--dir" => {
                let dir = kio_host::kv::split_spec(value).0;
                if let Ok(id) = kio_host::path_id(dir.as_ref()) {
                    granted.push((name.to_string(), dir.to_string(), id));
                }
            }
            "--kv" if value.starts_with("contended:") => {}
            "--kv" | "--db" if value != ":memory:" => {
                let p = kio_host::kv::split_spec(value).0;
                stores.extend(store_files(f, p).into_iter().map(|s| (label.clone(), s)));
            }
            "--audit" if spec != "-" => logs.push((label, spec)),
            "--log" if kio_host::log_split(value).0 != "-" => logs.push((label, kio_host::log_split(value).0)),
            "--hmac" | "--secret" | "--http-header" => {
                if let Some(p) = key_file(f, value) {
                    ours.push((label, p.to_string()));
                }
            }
            "--http" => {
                if let Some(p) = value.strip_prefix("fake:") {
                    ours.push((label, p.to_string()));
                }
            }
            _ => {}
        }
    }
    if let Some((what, p)) = ours.iter().find(|(_, p)| same_file(path, p)) {
        return Some(format!(
            "`{flag} {path}` is the same file as {what} {p}\n  hint: write the profile to its own file"
        ));
    }
    file_refusal(flag, path, &stores, &granted, &logs)
}

/// Open a log (`--audit`, `--log`) to append, creating it: an existing file is never truncated,
/// and a symlink is never followed (it could lead past `file_refusal`'s checks).
fn open_append(path: &str) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
}

/// The file index and 1-based line of each diag. Any file number or offset maps to some line,
/// never a panic.
fn locate(files: &[(String, String)], diags: &[Diag]) -> Vec<(usize, usize)> {
    // Byte offset of each line start, one table per file: per-diag scans are quadratic in the source.
    let starts: Vec<Vec<usize>> = files
        .iter()
        .map(|(_, src)| {
            std::iter::once(0)
                .chain(src.match_indices('\n').map(|(i, _)| i + 1))
                .collect()
        })
        .collect();
    diags
        .iter()
        .map(|d| {
            let file = (d.file as usize).min(files.len() - 1);
            (file, starts[file].partition_point(|&s| s <= d.start as usize).max(1))
        })
        .collect()
}

/// Each diag, of `kind` for `--json`; exit 1.
fn print_diags(prog: &Program, diags: Vec<Diag>, kind: &str) -> i32 {
    let files = &prog.files;
    for (d, (file, line)) in diags.iter().zip(locate(files, &diags)) {
        let col = lang::line_col(&files[file].1, d.start as usize).1;
        if json_out() {
            push_error(
                kind,
                &d.message,
                d.hint.as_deref(),
                Some((json_path(prog, file), line, col)),
            );
            // A failed `assert_eq`'s values, as made (L47): `left` and `right` beside `message`.
            if let Some([l, r]) = &d.sides {
                set_json(|o| {
                    if let Some(e) = o.errors.last_mut() {
                        e["left"] = json!(l);
                        e["right"] = json!(r);
                    }
                });
            }
            continue;
        }
        // A run-time message is the program's text (an assert message), and a parse message may
        // quote a source character: escaped to one line with no terminal escape (H30). Only a
        // failed `assert_eq` (`sides`, set where a run-time error is made, never from its text)
        // shows its `left:` and `right:` lines (L47).
        let sides = d.sides.as_ref().map(|[l, r]| [l.as_str(), r.as_str()]);
        let message = kio_host::message_lines(&d.message, sides).join("\n");
        let shown = kio_host::escape_shown(&prog.shown(file));
        eprintln!("{shown}:{line}:{col}: error: {message}");
        if let Some(h) = &d.hint {
            eprintln!("  hint: {}", kio_host::escape_shown(h));
        }
    }
    1
}

/// The clause a run-time error `d` reports violated (H73), found by its span (never by the
/// message's text), and each value its message lists after the clause's header.
fn violated<'c>(
    d: &Diag,
    clauses: &'c [lang::ContractClause],
) -> Option<(&'c lang::ContractClause, Vec<(String, String)>)> {
    let c = clauses
        .iter()
        .find(|c| c.span.file == d.file && c.span.start == d.start as usize && c.span.end == d.end as usize)?;
    let header = lang::eval::violation_header(&c.function, c.kind(), &c.text);
    let rest = d.message.strip_prefix(&header)?;
    let values = (rest.split("\n  ").skip(1))
        .map(|l| {
            let (n, v) = l.split_once(" = ").unwrap_or((l, ""));
            (n.to_string(), v.to_string())
        })
        .collect();
    Some((c, values))
}

/// A contract violation (H73): in `--json` an error of kind `contract` with the clause, its
/// values and the call site; else the clause, `called from` and each value on lines of their
/// own, then the hint. Exit 1.
fn print_violation(prog: &Program, d: &Diag, (c, values): (&lang::ContractClause, Vec<(String, String)>)) -> i32 {
    let at = |file: u32, start: usize| {
        let file = (file as usize).min(prog.files.len() - 1);
        let (line, col) = lang::line_col(&prog.files[file].1, start);
        (file, line, col)
    };
    let (file, line, col) = at(d.file, d.start as usize);
    let call = d.call_site.map(|s| at(s.file, s.start));
    let hint = match c.kind {
        lang::ClauseKind::Requires => "the caller must establish it: check before the call, or weaken the clause",
        lang::ClauseKind::Ensures => {
            "the body returned a value the contract excludes; fix the body, or the clause if the requirement changed"
        }
        lang::ClauseKind::Invariant if d.message.lines().next().is_some_and(|l| l.ends_with(", on entry")) => {
            "the code before the loop leaves it false: fix that code, or the invariant"
        }
        lang::ClauseKind::Invariant => "an iteration breaks it: fix the body, or the invariant if it was wrong",
    };
    // An invariant's iteration (L58): 0 on entry, K after iteration K, from its first line.
    let header = lang::eval::violation_header(&c.function, c.kind(), &c.text);
    let first = d.message.lines().next().unwrap_or_default();
    let iteration = match first.strip_prefix(header.as_str()) {
        Some(", on entry") => Some(0),
        Some(rest) => rest
            .strip_prefix(", after iteration ")
            .and_then(|k| k.parse::<u64>().ok()),
        None => None,
    };
    let invariant = c.kind == lang::ClauseKind::Invariant;
    let e = json!({
        "kind": "contract", "message": d.message, "hint": hint,
        "file": json_path(prog, file), "line": line, "col": col,
        "function": c.function, "clause": c.kind(), "index": c.index, "text": c.text,
        "loop": invariant.then_some(c.loop_index), "iteration": iteration.filter(|_| invariant),
        "span": {"file": json_path(prog, file), "line": line, "col": col},
        "values": values.iter().map(|(n, v)| json!({"name": n, "value": v})).collect::<Vec<_>>(),
        "call_site": call.map(|(f, l, c)| json!({"file": json_path(prog, f), "line": l, "col": c})),
    });
    if json_out() {
        set_json(|o| o.errors.push(e));
        return 1;
    }
    let call = call.map(|(f, l, c)| format!("{}:{l}:{c}", kio_host::escape_shown(&prog.shown(f))));
    let mut lines = contract_lines(&e, call);
    let first = lines.remove(0);
    eprintln!(
        "{}:{line}:{col}: error: {first}",
        kio_host::escape_shown(&prog.shown(file))
    );
    lines.iter().for_each(|l| eprintln!("{l}"));
    eprintln!("  hint: {hint}");
    1
}

/// A `contract` error's lines (H73), each escaped: the clause and its function (an invariant's
/// with `, on entry` or `, after iteration K`, L58), then `called from` `call` (a `requires`),
/// then each value the clause names, indented.
fn contract_lines(e: &serde_json::Value, call: Option<String>) -> Vec<String> {
    let text = |v: &serde_json::Value| kio_host::escape_shown(v.as_str().unwrap_or_default());
    let name = e["function"].as_str().unwrap_or_default();
    let name = name.rsplit("::").next().unwrap_or(name);
    let at = match e["iteration"].as_u64() {
        Some(0) => ", on entry".to_string(),
        Some(k) => format!(", after iteration {k}"),
        None => String::new(),
    };
    let mut out = vec![format!(
        "{}`{} {}` of {}{at}",
        lang::eval::CONTRACT_VIOLATED,
        text(&e["clause"]),
        text(&e["text"]),
        kio_host::escape_shown(name)
    )];
    out.extend(call.map(|c| format!("  called from {c}")));
    for v in e["values"].as_array().into_iter().flatten() {
        out.push(format!("  {} = {}", text(&v["name"]), text(&v["value"])));
    }
    out
}

/// The checker's warnings on `p` (LIB16): on stderr as `file:line:col: warning: ..`, or in
/// `--json`'s `warnings`. A warning never changes the exit code.
fn print_warnings(prog: &Program, p: &lang::Program) {
    let rows = warning_rows(prog, p);
    if json_out() {
        set_json(|o| o.warnings = rows.into_iter().map(|(w, _)| w).collect());
    } else {
        eprint_warnings(&rows);
    }
}

/// `warning_rows` on stderr.
fn eprint_warnings(rows: &[(serde_json::Value, String)]) {
    for (w, shown) in rows {
        let message = kio_host::escape_shown(w["message"].as_str().unwrap_or_default());
        eprintln!("{shown}:{}:{}: warning: {message}", w["line"], w["col"]);
        if let Some(h) = w["hint"].as_str() {
            eprintln!("  hint: {}", kio_host::escape_shown(h));
        }
    }
}

/// `p`'s warnings as `--json` rows `{message, hint, file, line, col}`, each with its file as
/// plain output names it.
fn warning_rows(prog: &Program, p: &lang::Program) -> Vec<(serde_json::Value, String)> {
    let diags: Vec<Diag> = p.warnings().iter().cloned().map(Diag::from).collect();
    let at = locate(&prog.files, &diags);
    (diags.iter().zip(at))
        .map(|(d, (file, line))| {
            let col = lang::line_col(&prog.files[file].1, d.start as usize).1;
            let row =
                json!({"message": d.message, "hint": d.hint, "file": json_path(prog, file), "line": line, "col": col});
            (row, kio_host::escape_shown(&prog.shown(file)))
        })
        .collect()
}

/// A malformed command line: exit 2.
fn fail(msg: String) -> i32 {
    error("usage", &msg)
}

/// A grant the host refuses before running: exit 2.
fn refuse(msg: String) -> i32 {
    error("grant", &msg)
}

/// The engine or server cannot start: exit 2.
fn internal(msg: String) -> i32 {
    error("internal", &msg)
}

/// `msg` (its hint after `\n  hint: `) without a span, of `kind` for `--json`; exit 2.
fn error(kind: &str, msg: &str) -> i32 {
    if !json_out() {
        // A flag's value is echoed as given, and a grants file can hold a control character:
        // each line escaped (`\` kept, as a message quotes kio literals), so the terminal gets none.
        let lines: Vec<String> = msg.lines().map(kio_host::escape_shown).collect();
        eprintln!("kio: {}", lines.join("\n"));
        return 2;
    }
    let (message, hint) = match msg.split_once("\n  hint: ") {
        Some((m, h)) => (m, Some(h)),
        None => (msg, None),
    };
    push_error(kind, message, hint, None);
    2
}

/// Add an error to `--json`'s object; `at` is its file, line and column.
fn push_error(kind: &str, message: &str, hint: Option<&str>, at: Option<(String, usize, usize)>) {
    let (file, line, col) = at.map_or((None, None, None), |(f, l, c)| (Some(f), Some(l), Some(c)));
    let e = json!({"kind": kind, "message": message, "hint": hint, "file": file, "line": line, "col": col});
    set_json(|o| o.errors.push(e));
}

/// A run stopped by a limit or by the host (`Kio::explain`'s `msg`). For `--json` its kind is
/// the limit, and "raise it with --x" is the hint.
fn stopped(msg: &str) {
    if !json_out() {
        eprintln!("{msg}");
        return;
    }
    let raise = |h: &str| format!("raise it with {}", h.trim_end_matches(')'));
    let (message, hint) = match (msg.split_once(" (raise it with "), msg.split_once("; raise it with ")) {
        (Some((m, h)), _) => (m.to_string(), Some(raise(h))),
        (_, Some((m, h))) => (format!("{m})"), Some(raise(h))),
        _ => (msg.to_string(), None),
    };
    push_error(kio_host::stop_kind(msg), &message, hint.as_deref(), None);
}

/// The path of source file `i` for `--json`: where it was read (the root as given).
fn json_path(prog: &Program, i: usize) -> String {
    prog.paths[i].display().to_string()
}

/// `main`'s value as `kio run` prints it and `--json` shows it (D2, H62): `printed`, the value's
/// display, but `None` for `()`, and for a `Result` its `Ok` payload alone, a `Str` payload
/// unquoted. One level: `Ok(Some(x))` is `Some(x)`, `Ok(Ok(()))` is `Ok(())`.
fn main_value(printed: &str, ret: Option<&lang::check::Ty>) -> Option<String> {
    use lang::check::Ty;
    let Some(Ty::Result(ok, _)) = ret else {
        return (ret != Some(&Ty::Unit)).then(|| printed.to_string());
    };
    let inner = printed
        .strip_prefix("Ok(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(printed);
    match **ok {
        Ty::Unit => None,
        Ty::Str => Some(unquote(inner).unwrap_or_else(|| inner.to_string())),
        _ => Some(inner.to_string()),
    }
}

/// `s`, a string as Rust's `{:?}` prints it (as the runtime prints a nested `Str`), unquoted;
/// `None` if it is not one.
fn unquote(s: &str) -> Option<String> {
    let mut chars = s.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => '\0',
            'u' => {
                let hex: String = chars.by_ref().skip(1).take_while(|&c| c != '}').collect();
                char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?
            }
            c => c,
        });
    }
    Some(out)
}
