//! L36: `init`, the entry that runs once before `main` and passes `main` its value.
use lang::eval::run_module;
use lang::ir::EnumRef;
use lang::{check, run, CapTable, Caps, Value};
use std::rc::Rc;

mod common;

fn checked(src: &str) -> lang::Program {
    check(src, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}\n{src}"))
}

/// The one diagnostic `src` gets: message, hint and the text it points at.
fn refused(src: &str) -> (String, String, String) {
    let diags = check(src, &CapTable::v0()).expect_err("should be refused");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let d = &diags[0];
    let hint = d.hint.clone().unwrap_or_default();
    (d.msg.clone(), hint, src[d.span.start..d.span.end].to_string())
}

const S: &str = "struct Settings { title: Str, n: Int }\n";

#[test]
fn init_and_main_check() {
    checked(&format!(
        "{S}fn init(conf: Dir) -> Result<Settings, Str> {{ Ok(Settings {{ title: \"t\", n: 1 }}) }}
fn main(s: Settings, out: Dir) -> Result<(), IoErr> {{ out.write(\"x\", s.title.to_bytes()) }}"
    ));
    // `main` need not take the value; `init` may take no grant, and the same grant as `main`.
    checked("fn init() -> Result<Int, Str> { Ok(1) } fn main() {}");
    checked("fn init(d: Dir) -> Result<Int, IoErr> { let _ = d.read(\"a\")?; Ok(1) } fn main(n: Int, d: Dir) {}");
    // A module's `init` is a function like any other.
    let p = lang::check_files(
        &[
            ("main", "mod m; fn main() { m::init(1); }"),
            ("m", "pub fn init(n: Int) -> Int { n }"),
        ],
        &CapTable::v0(),
    );
    p.unwrap_or_else(|d| panic!("{d:?}"));
}

#[test]
fn entry_rules_refuse_with_hints() {
    let cases: &[(&str, (&str, &str, &str))] = &[
        (
            "struct Settings { n: Int } fn main(s: Settings) {}",
            (
                "`main` parameter `s` is not a capability",
                "`main` takes `s: Settings`: add `fn init(..) -> Result<Settings, E>`",
                "s: Settings",
            ),
        ),
        (
            "fn init() -> Result<Int, Str> { Ok(1) } fn main(a: Int, b: Int) {}",
            (
                "`main` takes 2 plain parameters; at most one",
                "its one plain parameter is `init`'s value: put what `main` needs in `Int`",
                "b: Int",
            ),
        ),
        (
            "fn init() -> Result<Int, Str> { Ok(1) } fn main(a: Str) {}",
            (
                "`main` takes `a: Str` but `init` returns `Result<Int, Str>`",
                "`main`'s plain parameter is `init`'s value: write `a: Int`",
                "Str",
            ),
        ),
        (
            "fn init(d: Dir) -> Result<Dir, Str> { Ok(d) } fn main() {}",
            (
                "`init`'s value `Dir` holds a capability",
                "init's value is passed to every request: no capability inside it",
                "Result<Dir, Str>",
            ),
        ),
        (
            "fn init() -> Result<Option<Dir>, Str> { Ok(None) } fn main() {}",
            (
                "`init`'s value `Option<Dir>` holds a capability",
                "init's value is passed to every request: no capability inside it",
                "Result<Option<Dir>, Str>",
            ),
        ),
        (
            "struct F { f: fn(Int) -> Int } fn init() -> Result<F, Str> { Err(\"x\") } fn main() {}",
            (
                "`init`'s value `F` holds a function",
                "init's value is passed to every request as data: no function value inside it",
                "Result<F, Str>",
            ),
        ),
        (
            "fn init() -> Int { 1 } fn main() {}",
            (
                "`init` returns `Result<T, E>`, not `Int`",
                "return `Ok(value)` to pass `value` to every request, or `Err(e)` to stop before serving",
                "Int",
            ),
        ),
        (
            "fn init(n: Int) -> Result<Int, Str> { Ok(n) } fn main() {}",
            (
                "`init` parameter `n` is not a capability",
                "`init` takes only grants, like `conf: Dir`",
                "n: Int",
            ),
        ),
        (
            "fn init(d: Dir) -> Result<Int, Str> { Ok(1) } fn main(d: Kv) {}",
            (
                "`d` is `Dir` in `init` and `Kv` in `main`",
                "a grant has one type: rename one of them",
                "d: Dir",
            ),
        ),
        (
            "enum Nothing {} fn init() -> Result<Nothing, Str> { Err(\"x\") } fn main(n: Nothing) {}",
            (
                "`init`'s value `Nothing` has no values",
                "return a type `init` can build: give the enum a variant",
                "Result<Nothing, Str>",
            ),
        ),
        (
            "fn init(req: Incoming) -> Result<Int, Str> { Ok(1) } fn main() {}",
            (
                "`init` cannot take `req: Incoming`",
                "`init` runs once, before any request: take the request in `main`",
                "req: Incoming",
            ),
        ),
        (
            "fn init<T>() -> Result<Int, Str> { Ok(1) } fn main() {}",
            (
                "`init` cannot be generic",
                "remove `<..>`: `init` takes only capabilities",
                "T",
            ),
        ),
        (
            "#[test] fn init() {} fn main() {}",
            ("`init` cannot be a test", "rename the test", "#[test] fn init() {}"),
        ),
        (
            "fn init() -> Result<Int, Str> { Ok(1) } fn init() -> Result<Int, Str> { Ok(2) } fn main() {}",
            (
                "duplicate function `init`",
                "rename one of them",
                "fn init() -> Result<Int, Str> { Ok(2) }",
            ),
        ),
    ];
    for (src, (msg, hint, at)) in cases {
        let got = refused(src);
        assert_eq!(
            (got.0.as_str(), got.1.as_str(), got.2.as_str()),
            (*msg, *hint, *at),
            "{src}"
        );
    }
}

/// A `Dir` named `conf` whose `read` returns `text`, logging each call; and the hidden `Value`
/// `prop::data_entry`'s entry reads.
struct Fake {
    text: String,
    calls: Vec<String>,
    case: String,
}

impl Caps for Fake {
    fn has(&self, name: &str, ty: &str) -> bool {
        matches!((name, ty), ("conf", "Dir") | ("case#in", "Value"))
    }

    fn call(&mut self, cap: &str, method: &str, _: Vec<Value>) -> Result<Value, String> {
        self.calls.push(format!("{cap}.{method}"));
        Ok(match (cap, method) {
            ("case#in", "get") => Value::Str(self.case.as_str().into()),
            _ => Value::Enum(
                EnumRef::Result,
                0,
                vec![Value::Bytes(Rc::new(self.text.clone().into_bytes()))],
            ),
        })
    }
}

fn fake(text: &str) -> Fake {
    Fake {
        text: text.into(),
        calls: vec![],
        case: String::new(),
    }
}

const SERVER: &str = "struct Settings { title: Str, n: Int }
fn init(conf: Dir) -> Result<Settings, Str> {
  let text = conf.read(\"conf\").map_err(|e| e.to_str())?.to_str();
  if text == \"\" { return Err(\"conf is empty\"); }
  Ok(Settings { title: text, n: 7 })
}
fn main(s: Settings) -> Str { s.title + \"/\" + s.n.to_str() }";

#[test]
fn interpreter_runs_init_then_main() {
    let p = checked(SERVER);
    let mut caps = fake("hello");
    assert_eq!(run(&p, &mut caps).unwrap(), Value::Str("hello/7".into()));
    assert_eq!(caps.calls, ["conf.read"]);
    // `init`'s `Err` is the run's value; `main` does not run.
    let mut caps = fake("");
    let err = Value::Enum(EnumRef::Result, 1, vec![Value::Str("conf is empty".into())]);
    assert_eq!(run(&p, &mut caps).unwrap(), err);
    assert_eq!(caps.calls, ["conf.read"]);
    // A test calls `init` as a function.
    let src = format!("{SERVER}\n#[test] fn reads_conf(conf: Dir) {{ assert_eq(init(conf).unwrap().n, 7) }}");
    let p = lang::check_files_for_tests(&[("main", &src)], &CapTable::v0()).unwrap();
    let mut caps = fake("x");
    let v = lang::run_entry(&p, &CapTable::v0(), "reads_conf", &mut caps).unwrap();
    assert_eq!(v, Value::Unit);
}

#[test]
fn report_has_an_init_line() {
    let p = checked(&SERVER.replace(
        "fn main(s: Settings) -> Str {",
        "fn main(s: Settings, db: Db) -> Str { let _ = db.query(\"select 1\", []);",
    ));
    assert_eq!(lang::shown_report(&p), "init : conf read\nmain : db query");
    // The grants are both entries' capability parameters, not `main`'s value.
    assert_eq!(
        lang::authority(&p).main,
        [
            ("db".to_string(), "Db".to_string()),
            ("conf".to_string(), "Dir".to_string())
        ]
    );
    assert_eq!(lang::entry_report(&p, "init"), "main : conf read");
}

#[test]
fn base_without_init_shows_it_added() {
    let old = "fn main(conf: Dir, db: Db) -> Result<(), Str> {
  let _ = conf.read(\"conf\");
  let _ = db.query(\"select 1\", []);
  Ok(())
}";
    let new = "fn init(conf: Dir) -> Result<Int, Str> { let _ = conf.read(\"conf\"); Ok(1) }
fn main(n: Int, db: Db) -> Result<(), Str> { let _ = db.query(\"select 1\", []); Ok(()) }";
    let d = lang::report_diff(&checked(old), &checked(new));
    assert_eq!(d.grants, Vec::<String>::new(), "conf is still granted, to init");
    assert_eq!(d.funcs, ["+ init: conf read", "- main: conf read"]);
    assert!(d.added);
    let back = lang::report_diff(&checked(new), &checked(old));
    assert_eq!(back.funcs, ["- init: conf read", "+ main: conf read"]);
}

/// `init::entry`'s text read back is `init`'s value, and that value passed through LIB14's
/// encoding reaches `main` whole: every kind of data, run in the interpreter.
#[test]
fn value_round_trips_to_main() {
    let types = "struct P { a: Int, b: Float, c: Bool, d: Str, e: Bytes, f: () }
enum Tree { Leaf, Node(Int, List<Tree>) }
struct All { p: P, xs: List<Option<Int>>, m: Map<Str, List<Int>>, h: HashMap<Int, Str>, t: Tree, r: Result<Str, Int>, j: Json }
";
    let value = "All {
    p: P { a: -9223372036854775807 - 1, b: -0.0, c: true, d: \"h\u{e9};\\\"\\\\\", e: \"00ff80\".from_hex().unwrap_or(\"\\0\".to_bytes()), f: () },
    xs: [Some(1), None, Some(-3)],
    m: { let mut m: Map<Str, List<Int>> = Map::new(); m.insert(\"z\", [1, 2]); m.insert(\"a\", []); m },
    h: { let mut h: HashMap<Int, Str> = HashMap::new(); h.insert(3, \"c\"); h.insert(1, \"a\"); h.insert(2, \"\"); h },
    t: Tree::Node(1, [Tree::Leaf, Tree::Node(2, [])]),
    r: Err(5),
    j: \"[1, {\\\"a\\\": null}, 2.5e300]\".parse_json().unwrap_or(Json::Null),
  }";
    for v in [value, "All { p: P { a: 0, b: 1.0 / 0.0, c: false, d: \"\", e: \"\".to_bytes(), f: () }, xs: [], m: Map::new(), h: HashMap::new(), t: Tree::Leaf, r: Ok(\"\"), j: Json::Null }"] {
        let src = format!(
            "{types}fn init() -> Result<All, Str> {{ Ok({v}) }}\nfn main(a: All) -> All {{ a }}"
        );
        let p = checked(&src);
        let direct = lang::eval::run_init(&p, &mut fake("")).unwrap().unwrap();
        let Value::Enum(EnumRef::Result, 0, ok) = direct else { panic!("{direct:?}") };
        let want = ok[0].clone();
        // `init::entry` in the interpreter: `Ok(text)`.
        let mut m = lang::lower::lower_entry(&p, &CapTable::v0(), "init");
        let ty = m.funcs[m.main.0 as usize].ret.clone();
        lang::init::entry(&mut m);
        let out = run_module(&m, &mut fake("")).unwrap();
        let Value::Enum(EnumRef::Result, 0, text) = out else { panic!("{out:?}") };
        let Value::Str(text) = &text[0] else { panic!() };
        assert!(!text.contains(['"', '\\']), "{text}");
        let lang::ir::Ty::Result(t, _) = &ty else { panic!() };
        let read = lang::init::value(&m.structs, &m.enums, t, text).unwrap_or_else(|e| panic!("{e:?} {text}"));
        assert_eq!(lang::eval::debug(&m, &read), lang::eval::debug(&m, &want));
        assert!(lang::init::value(&m.structs, &m.enums, t, &format!("{text}0;")) == Err(lang::init::Unread::Malformed), "trailing text");
        // LIB14's encoding, decoded by `main`'s entry.
        let mut main = lang::lower::lower(&p, &CapTable::v0());
        lang::prop::data_entry(&mut main);
        let mut caps = fake("");
        caps.case = lang::prop::encode(&[read]);
        let got = run_module(&main, &mut caps).unwrap();
        assert_eq!(lang::eval::debug(&main, &got), lang::eval::debug(&m, &want));
        assert_eq!(caps.calls, ["case#in.get"]);
    }
}

/// The reader stops past 1,000 levels or 1 MB encoded, before it builds the rest: a length is
/// counted before its elements.
#[test]
fn reader_bounds_depth_and_size() {
    // The host reads on its run stack (32 MB); a test thread has 2 MB.
    common::big_stack(reader_bounds);
}

fn reader_bounds() {
    use lang::init::{value, Unread};
    use lang::ir::Ty;
    let units = Ty::List(Box::new(Ty::Unit));
    assert_eq!(value(&[], &[], &units, "3;").map(|_| ()), Ok(()));
    assert_eq!(value(&[], &[], &units, "100000000000;").map(|_| ()), Err(Unread::Large));
    let strs = Ty::List(Box::new(Ty::Str));
    let big = format!("2;{};{};", "61".repeat(600_000), "62".repeat(600_000));
    assert_eq!(value(&[], &[], &strs, &big).map(|_| ()), Err(Unread::Large));
    let mut deep = Ty::Int;
    for _ in 0..1001 {
        deep = Ty::Option(Box::new(deep));
    }
    let text = format!("{}5;", "1;".repeat(1001));
    assert_eq!(value(&[], &[], &deep, &text).map(|_| ()), Err(Unread::Deep));
    let v = Value::List(Rc::new(vec![Value::Int(1)]));
    assert!(!lang::init::too_deep(&v));
    let mut v = Value::Int(1);
    for _ in 0..1001 {
        v = Value::Enum(EnumRef::Option, 1, vec![v]);
    }
    assert!(lang::init::too_deep(&v));
}
