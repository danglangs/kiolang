//! Differential test: every program in the lang tests and examples that codegen supports gives
//! the same result compiled as interpreted (docs/codegen.md "Testing"). A program that takes
//! capabilities gets the same fresh grants on each side (`World`), and must also make the same
//! host calls (its audit log) and the same response or WebSocket frames.

use kio_host::kv::Store;
use kio_host::ws::WsEvent;
use kio_host::{ClockSpec, Interp, Kio, Limits, LogSink, Origin, Request, RngSpec, Shared, Sources};
use lang::CapTable;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[path = "../../lang/tests/common/corpus.rs"]
mod corpus;

/// What a run gave: the displayed value and failed flag, or the first error as (message, span).
type Run = Result<(String, bool), (String, usize, usize)>;

/// A finished run, or the diagnostic it gave, or a host error's text.
type Res<T> = Result<Result<T, (String, usize, usize)>, String>;

/// A run ended early: by a limit (decision 6: the two paths limit differently), or for any
/// other reason, which is a mismatch.
#[derive(Debug, PartialEq)]
enum End {
    Done(Run),
    Limit,
}

/// A run's end, what it sent (a response or frames, debug-printed) and its audit log.
type Seen = (End, String, Vec<String>);

fn is_limit(msg: &str) -> bool {
    ["out of fuel", "stack overflow", "evaluation is too deep"]
        .iter()
        .any(|l| msg.contains(l))
}

fn limits() -> Limits {
    Limits {
        fuel: 2_000_000_000,
        ..Limits::default()
    }
}

fn finish<T>(r: Res<T>, f: impl Fn(T) -> Run) -> End {
    match r {
        Ok(Ok(v)) => End::Done(f(v)),
        Ok(Err(d)) => match d {
            (m, _, _) if is_limit(&m) => End::Limit,
            (m, s, e) => End::Done(Err((m, s, e))),
        },
        Err(m) if is_limit(&m) => End::Limit,
        Err(m) => End::Done(Err((format!("host error: {m}"), 0, 0))),
    }
}

/// An audit log in memory.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// The lines without what differs between the paths: each call's duration, and the
    /// trailer's peak memory and fuel.
    fn lines(&self) -> Vec<String> {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|l| {
                let cut = l.find(r#","ms":"#).or_else(|| l.find(r#","peak_memory":"#));
                match cut {
                    Some(i) => format!("{}}}", &l[..i]),
                    None => l.to_string(),
                }
            })
            .collect()
    }
}

/// Fresh grants for `main`'s parameters: each `Dir` a new directory holding the same files, each
/// `Http` an origin that refuses connections, each `Kv` a new store; a request for
/// `Incoming`/`Outgoing` and an event for `WsMessage`/`WsSend`.
struct World {
    _temps: Vec<tempfile::TempDir>,
    dirs: Vec<(String, cap_std::fs::Dir)>,
    https: Vec<(String, Origin)>,
    kvs: kio_host::KvGrants,
    /// Each `Rng` seeded 1, each `Clock` fixed, each `Log` writing to `log`.
    sources: Sources,
    log: Log,
    web: bool,
    ws: Option<(String, String)>,
}

fn world(params: &[(String, String)]) -> World {
    let mut w = World {
        _temps: vec![],
        dirs: vec![],
        https: vec![],
        kvs: vec![],
        sources: Sources::default(),
        log: Log::default(),
        web: false,
        ws: None,
    };
    let named = |ty: &str| params.iter().find(|(_, t)| t == ty).map(|(n, _)| n.clone());
    for (name, ty) in params {
        match ty.as_str() {
            "Rng" => w.sources.rngs.push((name.clone(), RngSpec::Seed(1))),
            "Clock" => w
                .sources
                .clocks
                .push((name.clone(), ClockSpec::Fixed(1_794_225_600_000))),
            "Log" => {
                let sink = LogSink::new(Box::new(w.log.clone()), "mem");
                w.sources.logs.push((name.clone(), sink));
            }
            "Dir" => {
                let t = tempfile::tempdir().unwrap();
                std::fs::write(t.path().join("invoices.csv"), "a,1\nb,2\n").unwrap();
                std::fs::write(t.path().join("notes.txt"), "hello\n").unwrap();
                std::fs::create_dir(t.path().join("sub")).unwrap();
                std::fs::write(t.path().join("sub/x.txt"), "x").unwrap();
                w.dirs.push((name.clone(), kio_host::open_dir(t.path()).unwrap()));
                w._temps.push(t);
            }
            "Http" => w
                .https
                .push((name.clone(), Origin::parse("http://127.0.0.1:1").unwrap())),
            "Kv" => w.kvs.push((name.clone(), Arc::new(Store::memory(1 << 20)))),
            "Db" => w.sources.dbs.push((
                name.clone(),
                Arc::new(kio_host::db::Db::memory(kio_host::db::DB_MB).unwrap()),
            )),
            "Hmac" => w
                .sources
                .hmacs
                .push((name.clone(), kio_host::HmacKey::new("key", false).unwrap())),
            "Secret" => w
                .sources
                .secrets
                .push((name.clone(), kio_host::SecretValue::new("value".into()).unwrap())),
            _ => {}
        }
    }
    w.web = named("Incoming").is_some() && named("Outgoing").is_some();
    w.ws = named("WsMessage").zip(named("WsSend"));
    w
}

fn request() -> Request {
    Request {
        method: "POST".into(),
        target: "/a?b=1".into(),
        header_names: vec!["host".into(), "x-n".into()],
        header_values: vec!["example".into(), "1".into()],
        body: b"ping".to_vec(),
        spool: None,
        peer: "203.0.113.7".into(),
    }
}

fn event() -> WsEvent {
    WsEvent {
        kind: "text",
        conn: 7,
        data: b"hi".to_vec(),
        upgrade: Default::default(),
    }
}

/// A run's result, and what it sent printed.
fn sent<R, S: std::fmt::Debug>(r: wasmtime::Result<(R, S)>) -> (wasmtime::Result<R>, String) {
    match r {
        Ok((r, s)) => (Ok(r), format!("{s:?}")),
        Err(e) => (Err(e), String::new()),
    }
}

/// The audit header's `Dir` targets.
fn paths(w: &World) -> Vec<(String, String)> {
    w.dirs.iter().map(|(n, _)| (n.clone(), format!("/{n}"))).collect()
}

/// The first diagnostic as compared: its message (with a violated `requires` clause's call site,
/// C30), and its span.
fn first(d: &[kio_host::Diag]) -> (String, usize, usize) {
    let mut message = d[0].message.clone();
    if let Some(s) = d[0].call_site {
        message += &format!("\n  called from {}..{}", s.start, s.end);
    }
    (message, d[0].start as usize, d[0].end as usize)
}

fn compiled(src: &str, params: &[(String, String)]) -> Seen {
    let w = world(params);
    let log = Log::default();
    let mut c = Kio::new(limits()).unwrap();
    c.audit(log.clone(), paths(&w));
    c.grant_kvs(w.kvs);
    c.grant_sources(w.sources);
    let (r, sent) = if w.web {
        sent(c.run_web(src, w.dirs, request()))
    } else if let Some(names) = &w.ws {
        sent(c.run_ws(src, w.dirs, event(), false, names))
    } else {
        (c.run_with(src, w.dirs, w.https), String::new())
    };
    let r = match r {
        Ok(Ok(o)) => Ok(Ok(o)),
        Ok(Err(d)) => Ok(Err(first(&d))),
        Err(e) => Err(format!("{e:#}")),
    };
    let sent = format!("{sent}{}", w.log.lines().join("\n"));
    (finish(r, |o| Ok((o.value, o.failed))), sent, log.lines())
}

fn interpreted(src: &str, params: &[(String, String)]) -> Seen {
    let w = world(params);
    let log = Log::default();
    let mut k = Interp::new(limits()).unwrap();
    k.audit(log.clone(), paths(&w));
    k.grant_kvs(w.kvs);
    k.grant_sources(w.sources);
    let (r, sent) = if w.web {
        sent(k.run_web(src, w.dirs, request()))
    } else if let Some(names) = &w.ws {
        sent(k.run_ws(src, w.dirs, event(), false, names))
    } else {
        (k.run_with(src, w.dirs, w.https), String::new())
    };
    let r = match r {
        Ok(Ok(o)) => Ok(Ok(o)),
        Ok(Err(d)) => Ok(Err(first(&d))),
        Err(e) => Err(k.explain(&e).unwrap_or_else(|| format!("{e:#}"))),
    };
    let sent = format!("{sent}{}", w.log.lines().join("\n"));
    (finish(r, |o| Ok((o.value, o.failed))), sent, log.lines())
}

fn differential() {
    let caps = CapTable::v0();
    let mut ran = 0;
    let mut agreed = 0;
    let mut with_caps = 0;
    let mut limited = 0;
    let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();
    let mut mismatches = Vec::new();
    let mut leaks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for files in corpus::sources(Path::new("../")) {
        let [(_, src)] = files.as_slice() else { continue };
        if !seen.insert(src.clone()) {
            continue;
        }
        let Ok(program) = lang::check(src, &caps) else { continue };
        let params = grants(&program);
        let c = compiled(src, &params);
        // Only IR codegen does not handle yet (its `unimplemented!`) is a skip; any other codegen
        // panic is an "internal compiler error", which fails as a mismatch.
        if let End::Done(Err((m, _, _))) = &c.0 {
            if let Some(node) = m.strip_prefix("host error: not compiled yet: ") {
                *unsupported.entry(node.to_string()).or_default() += 1;
                continue;
            }
        }
        ran += 1;
        // The runtime traps when objects are left alive at the end of a run that did not trap.
        if let End::Done(Err((m, _, _))) = &c.0 {
            if m.contains("compiled program leaked") {
                leaks.push(format!("{m}\n{src}"));
                continue;
            }
        }
        // A program stopped by a limit compiled is not compared (decision 6). The native
        // interpreter has no fuel, so it is not run on it: it may loop forever.
        if c.0 == End::Limit {
            limited += 1;
            continue;
        }
        let i = interpreted(src, &params);
        if i.0 == End::Limit {
            limited += 1;
        } else if c == i {
            agreed += 1;
            with_caps += !params.is_empty() as usize;
        } else {
            mismatches.push(format!("compiled: {c:?}\ninterpreted: {i:?}\n{src}"));
        }
    }
    println!(
        "ran both ways {ran}, agreed {agreed} ({with_caps} with capabilities), excluded by limits {limited}, leaked {}, unsupported by node kind {unsupported:?}",
        leaks.len()
    );
    assert!(leaks.is_empty(), "{} leaked:\n{}", leaks.len(), leaks.join("\n----\n"));
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n----\n")
    );
    assert!(agreed > 20, "only {agreed} programs agreed");
    assert!(with_caps > 20, "only {with_caps} programs with capabilities agreed");
}

/// The grants a run of `program` gets: `main`'s, then `init`'s (L36) that `main` lacks.
fn grants(program: &lang::Program) -> Vec<(String, String)> {
    let mut params = program.main_params();
    for p in program.init_params() {
        if !params.iter().any(|q| q.0 == p.0) {
            params.push(p);
        }
    }
    params
}

/// L36: `init` then `main` give the same value, failure and audit log both ways: its value of
/// every kind of data, read from a `Dir`, and each way it fails.
#[test]
fn init_agrees() {
    let types = "struct P { a: Int, b: Float, c: Bool, d: Str, e: Bytes, f: () }
enum Tree { Leaf, Node(Int, List<Tree>) }
struct All { p: P, xs: List<Option<Int>>, m: Map<Str, List<Int>>, h: HashMap<Int, Str>, t: Tree, r: Result<Str, Int>, j: Json }
";
    let all = r#"All {
    p: P { a: -9223372036854775807 - 1, b: -0.0, c: true, d: notes, e: "00ff80".from_hex().unwrap_or("".to_bytes()), f: () },
    xs: [Some(1), None, Some(-3)],
    m: { let mut m: Map<Str, List<Int>> = Map::new(); m.insert("z", [1, 2]); m.insert("a", []); m },
    h: { let mut h: HashMap<Int, Str> = HashMap::new(); h.insert(3, "c"); h.insert(1, "a"); h },
    t: Tree::Node(1, [Tree::Leaf, Tree::Node(2, [])]),
    r: Err(5),
    j: "[1, {\"a\": null}, 2.5e300, \"\\u00e9\"]".parse_json().unwrap_or(Json::Null),
  }"#;
    let read = r#"let notes = d.read("notes.txt").map_err(|e| e.to_str())?.to_str();"#;
    let programs = [
        format!(
            r#"{types}fn init(d: Dir) -> Result<All, Str> {{ {read} Ok({all}) }}
fn main(a: All, k: Kv) -> Str {{ let _ = k.set("x", a.p.d.to_bytes()); a.p.d + a.xs.len().to_str() }}"#
        ),
        format!("{types}fn init(d: Dir) -> Result<All, Str> {{ {read} Ok({all}) }}\nfn main(a: All) -> All {{ a }}"),
        format!(
            r#"fn init(d: Dir) -> Result<Int, Str> {{ {read} Err("no: " + notes) }}
fn main(n: Int) -> Int {{ n }}"#
        ),
        "fn init(d: Dir) -> Result<Int, Str> { let xs = [1]; Ok(xs[2]) }\nfn main(d: Dir, n: Int) -> Int { n }"
            .to_string(),
        "fn init() -> Result<(), Str> { Ok(()) }\nfn main(d: Dir) -> Int { 1 }".to_string(),
    ];
    let caps = CapTable::v0();
    for src in &programs {
        let params = grants(&lang::check(src, &caps).unwrap_or_else(|d| panic!("{d:?}\n{src}")));
        let (c, i) = (compiled(src, &params), interpreted(src, &params));
        assert_eq!(c, i, "{src}");
        assert!(matches!(c.0, End::Done(_)), "{src}");
    }
}

/// P18: a property's case reaches the test compiled (`rt_decode`, building objects from
/// descriptors) as the interpreter's oracle gives it (`case_entry`'s constants): every generable
/// kind of data, a recursive enum, nested maps, special floats and multi-byte text, 200 cases.
#[test]
fn cases_decode_alike() {
    let src = "enum Tree { Leaf, Node(Int, List<Tree>) }
enum E { A, B(Str), C(Float, Bool) }
struct All { i: Int, f: Float, b: Bool, s: Str, by: Bytes, u: (), xs: List<Option<Int>>, m: Map<Str, Int>, h: HashMap<Int, Bool>, t: Tree, r: Result<Str, Int>, e: List<E>, mm: Map<Int, List<Str>>, hs: HashMap<Str, Option<Bytes>> }
struct W { n: Int, x: All, l: List<Float> }
#[test]
fn t(n: Int, x: All, l: List<Float>) -> Result<(), W> { Err(W { n: n, x: x, l: l }) }
fn main() {}";
    let caps = CapTable::v0();
    let p = lang::check_files_for_tests(&[("main", src)], &caps).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lang::lower::lower_entry(&p, &caps, "t");
    let tys: Vec<lang::ir::Ty> = lang::prop::inputs(&m).into_iter().map(|(_, t)| t).collect();
    let files = vec![("main".to_string(), src.to_string())];
    let mut specials = vec![
        f64::NAN,
        -0.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MIN_POSITIVE / 8.0,
        0.1,
    ];
    // One engine for the 200 cases, as `kio test` runs a property: the program is compiled once
    // and each case gets its own store and instance (B1).
    let shared = Shared::new(limits().stack).unwrap();
    for i in 0..200 {
        let mut rng = lang::prop::Rng::for_case(11, i as u64);
        let size = lang::prop::size_of_case(i);
        let mut values: Vec<lang::Value> = tys
            .iter()
            .map(|t| lang::prop::generate(&m, t, &mut rng, size))
            .collect();
        if let lang::Value::Struct(_, fields) = &mut values[1] {
            if let Some(x) = specials.pop() {
                fields[1] = lang::Value::Float(x);
            }
            if i == 0 {
                fields[3] = lang::Value::Str("h\u{e9}llo \u{1f600};\"\\".into());
            }
        }
        let case = lang::prop::Case::new(&values);
        let mut c = Kio::sharing(&shared, limits()).unwrap();
        let compiled = c.run_case(&files, "t", &case, vec![], vec![]).unwrap().unwrap();
        let mut k = Kio::new(limits()).unwrap();
        let interpreted = k.interpret_case(&files, "t", &case, vec![], vec![]).unwrap().unwrap();
        assert!(
            interpreted.failed && interpreted.value.starts_with("W { n: "),
            "{}",
            interpreted.value
        );
        assert_eq!((compiled.value, compiled.failed), (interpreted.value, true), "case {i}");
    }
}

/// H13-H15: programs on `Rng` (seeded), `Clock` (fixed) and `Log` give the same values, the same
/// log lines and the same audit log both ways, runtime errors included.
#[test]
fn sources_agree() {
    let programs = [
        r#"fn main(r: Rng, c: Clock, log: Log) -> Str {
            let w = log.write("t=" + c.now_ms().to_str() + "\t" + r.bytes(4).to_hex());
            let mut s = "";
            for i in 0..20 { s = s + r.int(-3, 3).to_str() + ","; }
            match log.write(s) { Ok(_) => s, Err(e) => "too-large" }
        }"#,
        r#"fn main(r: Rng) -> Int { r.int(0, 1000000) + r.bytes(65536).len() }"#,
        r#"fn main(r: Rng) -> Int { let n = r.int(0, 2) + 65536; r.bytes(n).len() }"#,
        r#"fn main(r: Rng) -> Int { let lo = r.int(0, 1); r.int(lo, lo) }"#,
        r#"fn big(n: Int) -> Str { let mut s = "x"; for i in 0..n { s = s + s; } s }
           fn main(log: Log) -> Int { let mut n = 0; for i in 0..17 { if log.write(big(16)).is_ok() { n = n + 1; } } n }"#,
    ];
    let caps = CapTable::v0();
    for src in programs {
        let params = lang::check(src, &caps).unwrap().main_params();
        let (c, i) = (compiled(src, &params), interpreted(src, &params));
        assert_eq!(c, i, "{src}");
        assert!(matches!(c.0, End::Done(_)), "{src}");
    }
}

#[test]
fn compiled_agrees_with_the_interpreter() {
    // Codegen's `unimplemented!` panics are expected and counted, so keep them quiet.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::panic::catch_unwind(differential);
    std::panic::set_hook(hook);
    if let Err(e) = r {
        std::panic::resume_unwind(e);
    }
}

/// T1b: `assert` and `assert_eq` give the interpreter's messages and spans compiled, passing or
/// failing, on every kind of value; a long value is clipped the same way on both.
#[test]
fn asserts_agree() {
    let programs = [
        r#"fn main() -> Int { assert(1 < 2, "fine"); assert_eq(1, 1); 7 }"#,
        r#"fn main() { let n = 3; assert(n == 2, "n is " + n.to_str()); }"#,
        r#"fn main() { assert(false, ""); }"#,
        r#"fn main() { assert(false, "{a} {s1} \"q\" é"); }"#,
        r#"fn main() { assert_eq(2, 3); }"#,
        r#"fn main() { assert_eq(-1.5, 2.0); }"#,
        r#"fn main() { let x = 0.0 / 0.0; assert_eq(x, x); }"#,
        r#"fn main() { assert_eq(0.0, -0.0); assert_eq(true, false); }"#,
        r#"fn main() { assert_eq((), ()); assert_eq("a\n", "b\t\"c\""); }"#,
        r#"fn main() { assert_eq([1, 2], [1, 2]); assert_eq([[1], []], [[1], [2]]); }"#,
        r#"struct P { x: Int, s: Str }
           fn main() { assert_eq(P { x: 1, s: "a" }, P { x: 1, s: "a" }); assert_eq(P { x: 1, s: "a" }, P { x: 2, s: "a" }); }"#,
        r#"struct E {}
           fn main() { assert_eq(E {}, E {}); }"#,
        r#"enum Shape { Dot, Circle(Int), Box(Int, Str) }
           fn main() { assert_eq(Shape::Circle(1), Shape::Circle(1)); assert_eq(Shape::Box(1, "a"), Shape::Dot); }"#,
        r#"fn main() { let a: Option<Int> = None; assert_eq(a, None); assert_eq(Some(1), a); }"#,
        r#"fn main() { let a: Result<Int, Str> = Err("e"); assert_eq(a, Ok(1)); }"#,
        r#"fn main() { let mut m: Map<Str, Int> = Map::new(); m.insert("b", 2); m.insert("a", 1);
                      let mut n = m; assert_eq(m, n); n.insert("c", 3); assert_eq(m, n); }"#,
        r#"fn main() { let mut m: HashMap<Int, List<Str>> = HashMap::new(); m.insert(2, ["x"]); m.insert(1, []);
                      let mut n: HashMap<Int, List<Str>> = HashMap::new(); n.insert(1, []); n.insert(2, ["x"]);
                      assert_eq(m, n); n.insert(3, []); assert_eq(m, n); }"#,
        r#"fn main() { assert_eq("x".to_bytes(), "y".to_bytes()); }"#,
        r#"fn same<T: Eq>(a: T, b: T) { assert_eq(a, b); }
           fn main() { same([Some("a")], [Some("a")]); same(1, 2); }"#,
        r#"fn main() { let mut s = ""; for i in 0..1500 { s = s + "abé"; } assert_eq(s, "x"); }"#,
        r#"fn main() { let mut s = ""; for i in 0..5000 { s = s + "é"; } assert(false, s); }"#,
        r#"fn main() { let mut xs: List<Int> = []; for i in 0..3000 { xs.push(i); } let ys = xs; xs.push(1); assert_eq(xs, ys); }"#,
        r#"fn main() { let xs = [1]; assert(true, xs[2].to_str()); }"#,
        r#"fn main() -> Int { let assert = |n: Int| n + 1; assert(1) }"#,
        r#"fn main() { let xs = [None, Some("a\\b"), None]; assert_eq(xs.len(), 3); assert_eq(xs, [None, None, Some("x\"y")]); }"#,
    ];
    let caps = CapTable::v0();
    for src in programs {
        let params = lang::check(src, &caps)
            .unwrap_or_else(|d| panic!("{src}\n{d:?}"))
            .main_params();
        let (c, i) = (compiled(src, &params), interpreted(src, &params));
        assert_eq!(c, i, "{src}");
        assert!(matches!(c.0, End::Done(_)), "{src}");
    }
}

/// C32: `==` and `!=` on enums, compiled inline, agree with the interpreter: payload-free enums,
/// every kind of payload (a `Float` NaN and `-0.0`, `Str`, objects, `()`), nested enums,
/// `Option`/`Result`-shaped user enums, a boxed enum against a payload-free variant, operands
/// that are temporaries (dropped after: `KIO_TEST_HEAP=1` fails a leak) and a generic `==`.
#[test]
fn enum_eq_agrees() {
    let all_pairs = "fn pairs<T: Eq>(xs: List<T>) -> Str {
           let mut s = \"\";
           for a in xs { for b in xs { s = s + if a == b { \"1\" } else { \"0\" } + if a != b { \"x\" } else { \".\" }; } }
           s
         }";
    let programs = [
        r#"enum S { A, B, C }
           fn is_b(s: S) -> Bool { s == S::B }
           fn main() -> List<Bool> {
             let a = S::A;
             let b = S::B;
             let xs = [S::A, S::C];
             [a == S::A, S::A == a, a == b, a != b, S::C != xs[1], xs[0] == a, is_b(b), is_b(xs[1]), S::A == S::A, S::A != S::B]
           }"#
        .to_string(),
        format!(
            r#"struct Pt {{ x: Int, y: Str }}
               enum V {{ N, I(Int), F(Float), B(Bool), S(Str), L(List<Int>), U(()), O(Option<Int>), P(Pt), Z }}
               {all_pairs}
               fn main() -> Str {{
                 let nan = 0.0 / 0.0;
                 pairs([V::N, V::I(1), V::I(2), V::I(0), V::F(0.0), V::F(-0.0), V::F(nan), V::F(1.5), V::B(true), V::B(false),
                        V::S("a"), V::S("a"), V::S("ab"), V::S(""), V::L([1, 2]), V::L([1, 2]), V::L([]), V::U(()), V::O(None),
                        V::O(Some(0)), V::O(Some(1)), V::P(Pt {{ x: 1, y: "p" }}), V::P(Pt {{ x: 1, y: "q" }}), V::Z])
               }}"#
        ),
        format!(
            r#"enum Inner {{ X, Y(Int), W(Str) }}
               enum Outer {{ A(Inner), B(Option<Inner>), C }}
               {all_pairs}
               fn main() -> Str {{
                 let o = pairs([Outer::A(Inner::X), Outer::A(Inner::Y(1)), Outer::A(Inner::Y(1)), Outer::A(Inner::W("w")),
                                Outer::B(None), Outer::B(Some(Inner::X)), Outer::B(Some(Inner::W("w"))), Outer::C]);
                 let n: List<Option<Option<Int>>> = [None, Some(None), Some(Some(1)), Some(Some(2)), Some(Some(1))];
                 let r: List<Result<Option<Str>, Inner>> = [Ok(None), Ok(Some("s")), Ok(Some("s")), Err(Inner::X), Err(Inner::Y(3))];
                 o + "|" + pairs(n) + "|" + pairs(r)
               }}"#
        ),
        format!(
            r#"enum Maybe {{ Nothing, Just(Str) }}
               enum Res {{ Good(Int), Bad(Str) }}
               {all_pairs}
               fn just(s: Str) -> Maybe {{ Maybe::Just(s + "!") }}
               fn main() -> Str {{
                 let m = just("a");
                 let flags = [m == Maybe::Nothing, Maybe::Nothing != m, m == just("a"), just("b") != m, just("a") == just("a"),
                              Res::Good(1) == Res::Good(1), Res::Bad("e") != Res::Good(1)];
                 let mut s = "";
                 for f in flags {{ s = s + f.to_str() + " "; }}
                 let rs: List<Result<Str, Int>> = [Ok("a"), Ok("a"), Err(0), Err(1), Ok("")];
                 s + pairs([Maybe::Nothing, Maybe::Just("a"), Maybe::Just("b"), Maybe::Just("a")])
                   + pairs([Res::Good(1), Res::Bad("1"), Res::Good(2), Res::Bad("1")]) + pairs(rs)
               }}"#
        ),
        format!(
            r#"enum Shape {{ Dot, Line(Int, Int), Box(Int, Str) }}
               {all_pairs}
               fn mk(i: Int) -> Shape {{ if i == 0 {{ Shape::Dot }} else {{ Shape::Box(i, "b" + i.to_str()) }} }}
               fn main() -> Str {{
                 let s = mk(1);
                 let flags = [s == Shape::Dot, Shape::Dot != s, mk(0) == Shape::Dot, Shape::Dot == mk(2), s == mk(1)];
                 let mut t = "";
                 for f in flags {{ t = t + f.to_str() + " "; }}
                 t + pairs([Shape::Dot, Shape::Line(1, 2), Shape::Line(1, 2), Shape::Box(1, "a"), Shape::Box(1, "b"), Shape::Dot])
               }}"#
        ),
        r#"fn opt(i: Int) -> Option<Str> { if i > 0 { Some("s" + i.to_str()) } else { None } }
           fn main() -> List<Bool> {
             [opt(1) == opt(1), opt(1) != opt(2), opt(0) == opt(-1), opt(0) != opt(3), opt(2) == Some("s2")]
           }"#
        .to_string(),
    ];
    let caps = CapTable::v0();
    for src in &programs {
        let params = lang::check(src, &caps)
            .unwrap_or_else(|d| panic!("{src}\n{d:?}"))
            .main_params();
        let (c, i) = (compiled(src, &params), interpreted(src, &params));
        assert_eq!(c, i, "{src}");
        value(&c);
    }
    assert_eq!(
        value(&compiled(&programs[0], &[])),
        "[true, true, false, true, false, true, true, false, true, true]"
    );
}

/// C32: `State::Dead == x` is a tag compare, under 10 fuel; two `Option<Int>` or payload-free
/// enum locals are compared with no call.
#[test]
fn enum_eq_is_a_tag_compare() {
    let fuel = |cond: &str| {
        let src = format!(
            "enum State {{ Dead, Retry }}
             fn main() -> Bool {{
               let mut ok = false;
               for i in 0..1000 {{
                 let x = if i % 3 == 0 {{ State::Dead }} else {{ State::Retry }};
                 let y = State::Retry;
                 let p: Option<Int> = None;
                 let mut o: Option<Int> = None;
                 if i % 2 == 1 {{ o = Some(i); }}
                 let flag = i % 5 == 0;
                 ok = {cond};
               }}
               ok
             }}"
        );
        let mut kio = Kio::new(limits()).unwrap();
        kio.run(&src, vec![])
            .unwrap()
            .unwrap_or_else(|d| panic!("{}", d[0].message));
        kio.used().unwrap().fuel
    };
    let base = fuel("flag");
    for cond in ["State::Dead == x", "x != State::Dead", "o == p", "x == y"] {
        let per = fuel(cond).saturating_sub(base) / 1000;
        println!("{cond}: +{per} fuel over a Bool local");
        assert!(per < 10, "{cond}: {per}");
    }
}

/// The displayed value of a run that finished without an error.
fn value(seen: &Seen) -> &str {
    match &seen.0 {
        End::Done(Ok((v, false))) => v,
        other => panic!("{other:?}"),
    }
}

/// L55's split property (lang/tests/builtins.rs): `Sha256` over `data` in the pieces each case
/// `[len, cut, ..]` marks against `data.sha256()`; `main` gives the cases that differ.
fn sha256_split_program(cases: &[Vec<usize>]) -> String {
    let lists: Vec<String> = (cases.iter())
        .map(|c| format!("[{}]", c.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")))
        .collect();
    format!(
        r#"
struct Out {{ bad: List<Int>, ran: Int }}
fn data(n: Int) -> Bytes {{
    let mut b = "".to_bytes();
    for i in 0..n {{ b.push((i * 31 + i / 7) % 256); }}
    b
}}
fn in_pieces(d: Bytes, cuts: List<Int>) -> Bytes {{
    let mut h = Sha256::new();
    let mut at = 0;
    for c in cuts {{ h = h.update(d.slice(at, c)); at = c; }}
    h.update(d.slice(at, d.len())).finish()
}}
fn main() -> Out {{
    let cases: List<List<Int>> = [{}];
    let mut bad: List<Int> = [];
    let mut i = 0;
    for c in cases {{
        let d = data(c[0]);
        if in_pieces(d, c.slice(1, c.len())) != d.sha256() {{ bad.push(i); }}
        i += 1;
    }}
    Out {{ bad: bad, ran: i }}
}}"#,
        lists.join(", ")
    )
}

/// C31a: L55's `Sha256` compiled equals the interpreter: the split property over fixed and
/// random pieces (empty pieces, a piece over one block, one byte at a time), the RFC 6234
/// vectors, and states copied, updated and finished on each side. Under `KIO_TEST_HEAP=1` a
/// state or digest left alive fails the compiled run.
#[test]
fn sha256_in_pieces_agrees() {
    let mut cases: Vec<Vec<usize>> = vec![
        vec![0],
        vec![0, 0, 0],
        vec![200, 0, 0, 3, 3, 150, 150, 200, 200],
        vec![64, 64],
        vec![129, 1, 129],
        vec![55, 54],
        vec![56, 55],
        [vec![130], (1..130).collect()].concat(),
    ];
    // SplitMix64, a fixed seed: lengths across the block and padding edges.
    let mut x: u64 = 0x5eed;
    let mut next = |n: usize| {
        x = x.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    for _ in 0..300 {
        let len = next(300);
        let mut cuts: Vec<usize> = (0..next(8)).map(|_| next(len + 1)).collect();
        cuts.sort();
        cases.push([vec![len], cuts].concat());
    }
    let split = sha256_split_program(&cases);
    let rfc = r#"
fn hex(h: Sha256) -> Str { h.finish().to_hex() }
fn main() -> List<Str> {
    let m448 = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_bytes();
    let m896 = "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu".to_bytes();
    let mut each = Sha256::new();
    for i in 0..m448.len() { each = each.update(m448.slice(i, i + 1)); }
    let mut a = Sha256::new();
    let thousand = "a".repeat(1000).to_bytes();
    for _ in 0..1000 { a = a.update(thousand); }
    [hex(Sha256::new()), hex(Sha256::new().update("abc".to_bytes())),
     hex(Sha256::new().update("ab".to_bytes()).update("c".to_bytes())), hex(each),
     hex(Sha256::new().update(m896.slice(0, 64)).update(m896.slice(64, m896.len()))), hex(a)]
}"#;
    let copies = r#"
struct Pair { h: Sha256, n: Int }
fn main() -> List<Bool> {
    let a = "first part, ".to_bytes();
    let h = Sha256::new().update(a);
    let h2 = h;
    let p = Pair { h: h, n: 1 };
    let mut hs = [h, h2, p.h];
    hs.push(hs[0].update("then x".to_bytes()));
    let x = h.update("then x".to_bytes()).finish();
    let y = h2.update("then y".to_bytes()).finish();
    [x == "first part, then x".sha256(), y == "first part, then y".sha256(),
     h.finish() == a.sha256(), h.finish() == h.finish(), h2.finish() == a.sha256(),
     h == h2, h == Sha256::new().update("first ".to_bytes()).update("part, ".to_bytes()),
     h == h.update("".to_bytes()), h == Sha256::new(), h.finish().len() == 32,
     hs[3].finish() == x, hs[2] == p.h, hs.len() == 4]
}"#;
    let vectors = [
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
    ]
    .map(|h| format!("{h:?}"));
    for (src, want) in [
        (split.as_str(), format!("Out {{ bad: [], ran: {} }}", cases.len())),
        (rfc, format!("[{}]", vectors.join(", "))),
        (
            copies,
            format!("[{}, false, true, true, true, true]", ["true"; 8].join(", ")),
        ),
    ] {
        let (c, i) = (compiled(src, &[]), interpreted(src, &[]));
        assert_eq!(c, i, "{src}");
        assert_eq!(value(&c), want, "{src}");
    }
}

/// A compiled run's value and what it used, or its first error.
fn used(src: &str, limits: Limits) -> (String, kio_host::Used) {
    let mut kio = Kio::new(limits).unwrap();
    match kio.run(src, vec![]).unwrap() {
        Ok(o) => (o.value, kio.used().unwrap()),
        Err(d) => panic!("compiled: {}", d[0].message),
    }
}

/// C31a: `update` charges `sha256`'s fuel for the bytes hashed: `Sha256::new().update(x).finish()`
/// within 1% of `x.sha256()` for a 1 MB `x` (both numbers in guide.md "Fast forms").
#[test]
fn sha256_update_fuel_is_sha256s() {
    let fuel = |expr: &str| {
        let src = format!("fn main() -> Int {{ let x = \"a\".repeat(1000000).to_bytes(); {expr} }}");
        used(&src, Limits::default()).1.fuel
    };
    let base = fuel("x.len()");
    let whole = fuel("x.sha256().len()") - base;
    let pieces = fuel("Sha256::new().update(x).finish().len()") - base;
    println!("1 MB: x.sha256() {whole} fuel, Sha256::new().update(x).finish() {pieces} fuel");
    let off = (pieces as f64 - whole as f64).abs() / whole as f64;
    assert!(off < 0.01, "sha256 {whole}, in pieces {pieces}: {off:.3} apart");
}

/// C31a: 25 MB hashed in 1 MB `update`s under `--memory 8`: a state is at most 104 bytes, so
/// only the piece being hashed is resident. (A 25 MB body itself needs H74, C31b.)
#[test]
fn sha256_hashes_25_mb_in_pieces_under_8_mb() {
    let src = r#"fn main() -> Str {
    let x = "a".repeat(1000000).to_bytes();
    let mut h = Sha256::new();
    for _ in 0..25 { h = h.update(x); }
    h.finish().to_hex()
}"#;
    let limits = Limits {
        memory: 8 << 20,
        ..Limits::default()
    };
    let (value, used) = used(src, limits);
    let want = lang::digest::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(vec![b'a'; 25_000_000]));
    assert_eq!(value.trim_matches('"'), want);
    println!(
        "25 MB in 1 MB pieces: peak memory {} bytes, {} fuel",
        used.peak_memory, used.fuel
    );
    assert!(used.peak_memory < 4 << 20, "peak memory {}", used.peak_memory);
}

/// P29: a run of `body` after `let a = <a>; let b = <b>;` (parsed, so of unknown range), both
/// ways; they must agree.
fn arith_run(body: &str, a: i64, b: i64) -> (End, String) {
    let src = format!(
        "struct S {{ f: Int }}
fn n(s: Str) -> Int {{ s.parse_int().unwrap_or(0) }}
fn main() -> Int {{
  let a = n(\"{a}\");
  let b = n(\"{b}\");
  {body}
}}"
    );
    let params = lang::check(&src, &CapTable::v0())
        .unwrap_or_else(|d| panic!("{src}\n{d:?}"))
        .main_params();
    let (c, i) = (compiled(&src, &params), interpreted(&src, &params));
    assert_eq!(c, i, "{src}");
    (c.0, src)
}

/// P29: a checked `Int` `+` or `-` stops the run with the interpreter's message and span compiled,
/// in each form codegen emits (both operands unknown, a constant operand on either side, an
/// operand of known sign, `+=` and `-=` on a local, a field and an element), at both ends; and a
/// check is kept wherever the range fact that would skip it does not hold.
#[test]
fn checked_add_sub_agree() {
    const MAX: i64 = i64::MAX;
    const MIN: i64 = i64::MIN;
    // (body, the expression that overflows, a, b, the value or `None` for an overflow)
    let mut cases: Vec<(String, String, i64, i64, Option<i64>)> = vec![];
    let mut case = |body: &str, at: &str, a: i64, b: i64, want: Option<i64>| {
        cases.push((body.to_string(), at.to_string(), a, b, want));
    };
    let edges = [MIN, MIN + 1, MIN + 15, -16, -1, 0, 1, 15, MAX - 15, MAX - 1, MAX];
    // Both operands unknown.
    for &(a, b) in &[
        (MAX, 1),
        (MAX - 1, 1),
        (MIN, -1),
        (MIN + 1, -1),
        (MAX, MIN),
        (MIN, MIN),
        (MAX, MAX),
        (-1, MIN),
        (0, MIN),
        (5, MIN),
        (MIN, MAX),
        (MIN, 0),
    ] {
        case("a + b", "a + b", a, b, a.checked_add(b));
        case("a - b", "a - b", a, b, a.checked_sub(b));
    }
    // A constant on either side: `x - i64::MIN` too (written `(-9223372036854775807 - 1)`).
    for c in [MIN, -15, -1, 1, 15, MAX] {
        let lit = match c {
            MIN => "(-9223372036854775807 - 1)".to_string(),
            c => c.to_string(),
        };
        for &a in &edges {
            for (body, want) in [
                (format!("a + {lit}"), a.checked_add(c)),
                (format!("a - {lit}"), a.checked_sub(c)),
                (format!("{lit} + a"), c.checked_add(a)),
                (format!("{lit} - a"), c.checked_sub(a)),
            ] {
                case(&body, &body, a, 0, want);
            }
        }
    }
    // An operand of known sign: `b.bit_and(15)` is 0 to 15, `0 - b.bit_and(15)` -15 to 0.
    for &a in &edges {
        for b in [0, 1, 15] {
            let k = b & 15;
            for (body, want) in [
                ("a + b.bit_and(15)", a.checked_add(k)),
                ("b.bit_and(15) + a", k.checked_add(a)),
                ("a - b.bit_and(15)", a.checked_sub(k)),
                ("a + (0 - b.bit_and(15))", a.checked_add(-k)),
                ("(0 - b.bit_and(15)) + a", (-k).checked_add(a)),
                ("a - (0 - b.bit_and(15))", a.checked_sub(-k)),
            ] {
                case(body, body, a, b, want);
            }
        }
    }
    // `+=` and `-=`: the statement's span; the value first, then the place.
    for &(a, b) in &[(MAX, 1), (MIN, 1), (MAX - 1, 1), (MIN, -1), (0, MIN), (-1, MIN)] {
        case("let mut x = a; x += b; x", "x += b;", a, b, a.checked_add(b));
        case("let mut x = a; x -= b; x", "x -= b;", a, b, a.checked_sub(b));
        case(
            "let mut x = a; x += b.bit_and(15); x",
            "x += b.bit_and(15);",
            a,
            b,
            a.checked_add(b & 15),
        );
        case("let mut x = a; x -= 1; x", "x -= 1;", a, b, a.checked_sub(1));
        case(
            "let mut s = S { f: a }; s.f += b; s.f",
            "s.f += b;",
            a,
            b,
            a.checked_add(b),
        );
        case(
            "let mut xs = [a]; xs[0] -= b; xs[0]",
            "xs[0] -= b;",
            a,
            b,
            a.checked_sub(b),
        );
    }
    case(
        "let mut x = a; x += { x = b; 1 }; x",
        "x += { x = b; 1 };",
        0,
        MAX,
        None,
    );
    case("let mut x = a; x -= { x = b; 1 }; x", "", 0, 7, Some(6));
    // Where a fact does not hold, the check stays: a write after the condition, outside the
    // `if`, in the `else`, a condition that writes, the second pass of a loop, a local written
    // elsewhere, a second write in the body, a write in a nested `if`.
    for (body, at) in [
        ("let mut x = a; if x < 10 { x = b; x + 1 } else { 0 }", "x + 1"),
        ("if b < 10 { } let r = b + 1; r", "b + 1"),
        ("if b < 10 { 0 } else { b + 1 }", "b + 1"),
        ("let mut x = a; if x < 10 && { x = b; true } { x + 1 } else { 0 }", "x + 1"),
        (
            "let mut x = a; let mut i = 0; let mut r = 0; if x < 10 { while i < 2 { r = x + 9223372036854775797; x = b; i += 1; } } r",
            "x + 9223372036854775797",
        ),
        ("let mut x = 5; if a == 0 { x = b; } x + 1", "x + 1"),
        ("let mut x = a; if x <= 48 { x += 8; x += 9223372036854775800; } x", "x += 9223372036854775800;"),
        ("let mut x = a; if x < 32 { if a == 0 { x = b; } x + 32 } else { 0 }", "x + 32"),
    ] {
        case(body, at, 0, MAX, None);
    }
    // `for i in 0..10`: `i + MAX - 9` cannot overflow; to 11, or to an unknown end, it does.
    let r = "let mut r = 0; for i in 0..END { r = i + 9223372036854775798; } r";
    case(&r.replace("END", "10"), "", 0, 0, Some(MAX));
    case(&r.replace("END", "11"), "i + 9223372036854775798", 0, 0, None);
    case(&r.replace("END", "a"), "i + 9223372036854775798", 11, 0, None);
    // A shift's count: no check when its range is 0 to 63.
    case("a.shl(b.bit_and(63)) + a.shr(4)", "", 1, 3, Some(8));

    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let chunk = cases.len().div_ceil(threads);
    std::thread::scope(|s| {
        for part in cases.chunks(chunk) {
            s.spawn(move || {
                for (body, at, a, b, want) in part {
                    let (end, src) = arith_run(body, *a, *b);
                    match want {
                        Some(v) => assert_eq!(end, End::Done(Ok((v.to_string(), false))), "{src}"),
                        // At `at`, less a leading `(` (the span is the parser's).
                        None => {
                            let at = at.trim_start_matches('(');
                            let start = src.find(at).unwrap_or_else(|| panic!("{at} in {src}"));
                            assert!(
                                matches!(&end, End::Done(Err((m, s, _))) if m == "Int overflow" && *s == start),
                                "{src}\n{end:?}"
                            );
                        }
                    }
                }
            });
        }
    });
    // A shift past 63 still stops the run.
    let (end, _) = arith_run("a.shl(b.bit_and(63)) + a.shr(b)", 1, 64);
    assert!(
        matches!(&end, End::Done(Err((m, _, _))) if m == "Int.shr(64): the count must be 0 to 63"),
        "{end:?}"
    );
    // An inlined call's parameter takes each argument's range: the second call overflows.
    let src = "fn inc(v: Int) -> Int { v + 1 }\nfn main() -> Int { inc(5) + inc(9223372036854775807) }";
    let (c, i) = (compiled(src, &[]), interpreted(src, &[]));
    assert_eq!(c, i);
    let at = src.find("v + 1").unwrap();
    assert_eq!(c.0, End::Done(Err(("Int overflow".to_string(), at, at + 5))));
}

/// `body` in a `main` with `a` and `b` (as `arith_run`), `xs` a list of `a` elements (`0, 10,
/// 20, ..`), `bs` `a` bytes (`1, 2, 3, ..`) and `ls` a list of `a` one-element lists: compiled
/// and interpreted agree; the run's end and the source.
fn index_run(body: &str, a: i64, b: i64) -> (End, String) {
    let src = format!(
        "fn n(s: Str) -> Int {{ s.parse_int().unwrap_or(0) }}
fn mk(k: Int) -> List<Int> {{ let mut xs: List<Int> = []; for i in 0..k {{ xs.push(i * 10); }} xs }}
fn mkb(k: Int) -> Bytes {{ let mut bs = \"\".to_bytes(); for i in 0..k {{ bs.push(i.bit_and(127) + 1); }} bs }}
fn mkl(k: Int) -> List<List<Int>> {{ let mut ls: List<List<Int>> = []; for i in 0..k {{ ls.push([i]); }} ls }}
fn get3(xs: List<Int>) -> Int {{ if xs.len() < 4 {{ return -1; }} xs[3] }}
fn main() -> Int {{
  let a = n(\"{a}\");
  let b = n(\"{b}\");
  let mut xs = mk(a);
  let mut bs = mkb(a);
  let mut ls = mkl(a);
  let mut r = 0;
  r += xs.len() + bs.len() + ls.len() + get3(xs) - 3 * a;
  {body}
}}"
    );
    let params = lang::check(&src, &CapTable::v0())
        .unwrap_or_else(|d| panic!("{src}\n{d:?}"))
        .main_params();
    let (c, i) = (compiled(&src, &params), interpreted(&src, &params));
    assert_eq!(c, i, "{src}");
    (c.0, src)
}

/// P30: a list or `Bytes` index whose check a length fact and the index's range drop gives the
/// interpreter's value; and wherever the fact does not hold, the check stays and stops the run
/// with the interpreter's message and span: a `pop` or reassignment between guard and access,
/// the guard's `else`, an index whose range reaches `k`, a loop's second pass after a `pop`, a
/// guard in a block that has ended, a condition that changes the length, a negative index.
#[test]
fn index_facts_agree() {
    // (body, the index that is out of bounds or "" for none, a, b)
    let mut cases: Vec<(&str, &str, i64, i64)> = vec![];
    // Facts that hold: the value, for lengths around `k` (a shorter one takes the guard's way).
    for a in [0, 3, 4, 5, 256] {
        for b in [0, 1, 3, 4, 255, -1] {
            for body in [
                "if xs.len() >= 4 { xs[3] + xs[b.bit_and(3)] } else { -2 }",
                "if xs.len() > 3 && bs.len() == 4 { xs[3] + bs[b.bit_and(3)] } else { -2 }",
                "if 4 <= xs.len() { xs[0] } else { -2 }",
                "if !(xs.len() < 4) { xs[3] } else { -2 }",
                "if xs.len() < 256 { return -2; } xs[b.bit_and(255)] + bs[b.bit_and(255)]",
                "if xs.len() < 4 || bs.len() < 4 { return -2; } xs[3] + bs[3]",
                "if xs.len() <= 3 { return -2; } xs[3] = 7; xs[b.bit_and(3)] += 1; xs[3] * 100 + xs[b.bit_and(3)]",
                "if bs.len() < 4 { return -2; } bs[3] = 7; bs[b.bit_and(3)] += 1; bs[3] * 1000 + bs[b.bit_and(3)]",
                "if ls.len() < 2 { return -2; } ls[1].push(b); ls[1][0] = 5; ls[1][1] + ls[1][0] + ls[1].len()",
                "let k = 4; if xs.len() < k { return -2; } for i in 0..k { r += xs[i]; } r",
                "let mut k = 4; if xs.len() < k { return -2; } k = 9; xs[3] + k",
                "while xs.len() > 3 { r += xs[3]; xs.pop(); } r",
                "let mut j = 0; while j < 3 { if xs.len() < 4 { break; } r += xs[3]; j += 1; } r",
                "let mut j = 0; while j < 3 { j += 1; if xs.len() < 4 { continue; } r += xs[3]; } r",
                "if b >= 0 && b < 4 && xs.len() >= 4 { xs[b] } else { -2 }",
                "if xs.len() < 4 { return -2; } let ys = xs; xs.push(1); ys[3] + xs[3]",
                "r + get3(xs)",
            ] {
                cases.push((body, "", a, b));
            }
        }
    }
    // Facts that do not hold: the check stays and stops the run, at `at`.
    for (body, at, a, b) in [
        ("if xs.len() < 4 { return -2; } xs.pop(); xs[3]", "xs[3]", 4, 0),
        ("if xs.len() < 4 { return -2; } xs = mk(b); xs[3]", "xs[3]", 4, 2),
        ("if bs.len() < 4 { return -2; } bs = mkb(b); bs[3]", "bs[3]", 4, 2),
        ("if xs.len() >= 4 { 0 } else { xs[3] }", "xs[3]", 2, 0),
        ("if xs.len() < 4 { xs[3] } else { 0 }", "xs[3]", 3, 0),
        (
            "if xs.len() < 4 { return -2; } xs[b.bit_and(4)]",
            "xs[b.bit_and(4)]",
            4,
            4,
        ),
        (
            "if xs.len() < 4 { return -2; } xs[0 - b.bit_and(3)]",
            "xs[0 - b.bit_and(3)]",
            4,
            1,
        ),
        ("if xs.len() < 4 { return -2; } xs[b]", "xs[b]", 4, 4),
        (
            "if xs.len() < 4 { return -2; } let mut j = 0; while j < 2 { r += xs[3]; xs.pop(); j += 1; } r",
            "xs[3]",
            4,
            0,
        ),
        ("if a > 9 { if xs.len() < 4 { return -2; } } xs[3]", "xs[3]", 2, 0),
        (
            "let mut k = 4; if b > 9 { k = 2; } if xs.len() < k { return -2; } xs[3]",
            "xs[3]",
            3,
            10,
        ),
        (
            "if xs.len() < 4 || { xs.pop(); false } { return -2; } xs[3]",
            "xs[3]",
            4,
            0,
        ),
        (
            "if xs.len() >= 4 && { xs.pop(); true } { xs[3] } else { 0 }",
            "xs[3]",
            4,
            0,
        ),
        ("if xs.len() < 4 { r = 1; } xs[3]", "xs[3]", 2, 0),
        ("if xs.len() < 4 { return -2; } bs = mkb(1); bs[3]", "bs[3]", 4, 0),
        (
            "if xs.len() < 4 { return -2; } xs[3] = { xs.pop(); 1 }; r",
            "xs[3]",
            4,
            0,
        ),
        ("if xs.len() != 4 { return -2; } xs[4]", "xs[4]", 4, 0),
        (
            "if bs.len() < 4 { return -2; } bs = bs.slice(0, 3); bs[3] = 1; r",
            "bs[3]",
            4,
            0,
        ),
        (
            "if ls.len() < 2 { return -2; } ls.pop(); ls[1].push(b); r",
            "ls[1]",
            2,
            0,
        ),
        (
            "if xs.len() < 4 { return -2; } let mut j = 0; while j < 2 { xs[3] = j; xs.pop(); j += 1; } r",
            "xs[3]",
            4,
            0,
        ),
    ] {
        cases.push((body, at, a, b));
    }
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let chunk = cases.len().div_ceil(threads);
    std::thread::scope(|s| {
        for part in cases.chunks(chunk) {
            s.spawn(move || {
                for &(body, at, a, b) in part {
                    let (end, src) = index_run(body, a, b);
                    if at.is_empty() {
                        assert!(matches!(&end, End::Done(Ok(_))), "{src}\n{end:?}");
                    } else {
                        let start = src.find(body).unwrap() + body.find(at).unwrap();
                        assert!(
                            matches!(&end, End::Done(Err((m, s, _))) if m.contains("out of bounds") && *s == start),
                            "{src}\n{end:?}"
                        );
                    }
                }
            });
        }
    });
}
