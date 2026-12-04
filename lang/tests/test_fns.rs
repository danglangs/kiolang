//! T1a: `#[test]` functions, `assert` and `assert_eq`.
use lang::lower::{lower, lower_entry};
use lang::{check, check_files, report, run, run_entry, Caps, RunErr, Value};

mod common;

struct NoCaps;
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }
}

/// The single error for `src`: message, hint and the source it points at.
fn reject(src: &str) -> (String, String, String) {
    let diags = check(src, &common::caps()).expect_err("should be rejected");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let d = &diags[0];
    let hint = d.hint.clone().unwrap_or_default();
    (d.msg.clone(), hint, src[d.span.start..d.span.end].to_string())
}

fn rejects(src: &str, msg: &str, hint: &str, at: &str) {
    assert_eq!(
        reject(src),
        (msg.to_string(), hint.to_string(), at.to_string()),
        "{src}"
    );
}

fn ok(src: &str) -> lang::Program {
    check(src, &common::caps()).unwrap_or_else(|d| panic!("{src}\n{d:?}"))
}

/// Runs function `entry` of `src`: its value, or the error and the source it points at.
fn exec(src: &str, entry: &str) -> Result<Value, (String, String)> {
    let p = ok(src);
    let entry = entry.to_string();
    let r: Result<Value, RunErr> = common::big_stack(move || run_entry(&p, &common::caps(), &entry, &mut NoCaps));
    r.map_err(|e| (e.msg, src[e.span.start..e.span.end].to_string()))
}

fn fails(src: &str, entry: &str, msg: &str, at: &str) {
    assert_eq!(exec(src, entry), Err((msg.to_string(), at.to_string())), "{src}");
}

#[test]
fn test_functions_are_listed() {
    let p = ok("#[test]\nfn b() {}\n#[test] pub fn a(d: Dir, log: Log) -> Result<(), Str> { Ok(()) }\nfn main() {}");
    let tests = p.tests();
    let names: Vec<_> = tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(tests[0].module, "");
    let params = [
        ("d".to_string(), "Dir".to_string()),
        ("log".to_string(), "Log".to_string()),
    ];
    assert_eq!(tests[0].params, params);
    assert!(tests[1].params.is_empty());
}

#[test]
fn test_in_a_module() {
    let files = [
        ("app", "mod web;\nfn main() { web::f(); }"),
        ("web", "pub fn f() {}\n#[test]\nfn t() { assert_eq(1 + 1, 2); }"),
    ];
    let p = check_files(&files, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
    let tests = p.tests();
    assert_eq!((tests[0].name.as_str(), tests[0].module.as_str()), ("web::t", "web"));
    assert_eq!(tests[0].span.file, 1);
    let r = common::big_stack(move || run_entry(&p, &common::caps(), "web::t", &mut NoCaps));
    assert_eq!(r, Ok(Value::Unit));
}

#[test]
fn rust_assert_macros() {
    let hint = "they are functions in kio: `assert(cond, \"why\")`, `assert_eq(a, b)`";
    rejects(
        "fn main() { assert!(true); }",
        "macros are not supported",
        hint,
        "assert!",
    );
    rejects(
        "fn main() { assert_eq!(1, 1); }",
        "macros are not supported",
        hint,
        "assert_eq!",
    );
}

#[test]
fn unknown_attribute() {
    let hint = "kio's attributes are `#[test]`, `#[requires(..)]`, `#[ensures(..)]` and `#[invariant(..)]`";
    rejects(
        "#[derive(Debug)]\nstruct P { a: Int }\nfn main() {}",
        "unknown attribute `#[derive(..)]`",
        hint,
        "#[derive(Debug)]",
    );
    rejects(
        "#![allow(x)]\nfn main() {}",
        "unknown attribute `#![allow(..)]`",
        hint,
        "#![allow(x)]",
    );
    rejects(
        "#[test]\n#[ignore]\nfn t() {}\nfn main() {}",
        "unknown attribute `#[ignore]`",
        hint,
        "#[ignore]",
    );
    rejects(
        "#[test(x)]\nfn t() {}\nfn main() {}",
        "unknown attribute `#[test(..)]`",
        hint,
        "#[test(x)]",
    );
    rejects(
        "fn main() { #[allow(x)] let a = 1; }",
        "unknown attribute `#[allow(..)]`",
        hint,
        "#[allow(x)]",
    );
}

#[test]
fn test_attribute_marks_a_top_level_function() {
    let msg = "`#[test]` marks a top-level function";
    let hint = "put it on the line before a function at the top level of a file";
    rejects("#[test]\nstruct S { a: Int }\nfn main() {}", msg, hint, "#[test]");
    rejects("fn main() {}\n#[test]", msg, hint, "#[test]");
    rejects("fn main() { #[test] let a = 1; }", msg, hint, "#[test]");
}

#[test]
fn test_signature_rules() {
    rejects(
        "#[test]\nfn t<T>() {}\nfn main() {}",
        "a test cannot be generic",
        "remove `<..>`: `kio test` calls a test with no type arguments",
        "T",
    );
    let msg = "a test returns `()` or `Result<(), E>`";
    let hint = "return `()` and fail with `assert`, or return `Result<(), E>` and fail with `Err`";
    rejects("#[test]\nfn t() -> Int { 1 }\nfn main() {}", msg, hint, "Int");
    rejects(
        "#[test]\nfn t() -> Result<Int, Str> { Ok(1) }\nfn main() {}",
        msg,
        hint,
        "Result<Int, Str>",
    );
    rejects(
        "#[test]\nfn t(d: Dir, f: fn(Int) -> Int) {}\nfn main() {}",
        "a test cannot take `fn(Int) -> Int`",
        "build it inside the test",
        "f: fn(Int) -> Int",
    );
    rejects(
        "#[test]\nfn main() {}",
        "`main` cannot be a test",
        "rename the test",
        "#[test]\nfn main() {}",
    );
    ok("#[test]\nfn t(d: Dir, k: Kv) -> Result<(), IoErr> { Ok(()) }\nfn main() {}");
}

#[test]
fn main_is_still_required() {
    rejects("#[test]\nfn t() {}", "no `main` function", "add `fn main() { .. }`", "");
}

#[test]
fn code_cannot_call_a_test() {
    let msg = "`t` is a test; only `kio test` runs it";
    let hint = "move the code both need into a function without `#[test]`";
    rejects("#[test]\nfn t() {}\nfn main() { t(); }", msg, hint, "t");
    rejects(
        "#[test]\nfn t() {}\n#[test]\nfn u() { t(); }\nfn main() {}",
        msg,
        hint,
        "t",
    );
    rejects("#[test]\nfn t() {}\nfn main() { let f = t; f(); }", msg, hint, "t");
    let files = [
        ("app", "mod web;\nfn main() { web::t(); }"),
        ("web", "#[test]\npub fn t() {}"),
    ];
    let d = check_files(&files, &common::caps()).expect_err("calls a test");
    assert_eq!(d[0].msg, "`web::t` is a test; only `kio test` runs it");
}

#[test]
fn assert_names_are_reserved() {
    rejects(
        "fn assert(c: Bool) {}\nfn main() {}",
        "`assert` is built in",
        "choose another name",
        "fn assert(c: Bool) {}",
    );
    rejects(
        "fn main() {}\nfn assert_eq() {}",
        "`assert_eq` is built in",
        "choose another name",
        "fn assert_eq() {}",
    );
    let files = [("app", "mod web;\nfn main() {}"), ("web", "fn assert() {}")];
    let d = check_files(&files, &common::caps()).expect_err("reserved");
    assert_eq!(d[0].msg, "`assert` is built in");
}

#[test]
fn assert_types() {
    ok("fn main() { assert(1 < 2, \"m\"); assert_eq([1], [1]); assert_eq(\"a\", \"a\"); }");
    // The side without an expected type gives the other its type.
    ok("fn main() { let xs: List<Int> = []; assert_eq(xs, []); assert_eq([], xs); assert_eq(None, Some(1)); }");
    ok("fn same<T: Eq>(a: T, b: T) { assert_eq(a, b); }\nfn main() { same(1, 1); }");
    rejects("fn main() { assert(1, \"m\"); }", "expected Bool, found Int", "", "1");
    rejects("fn main() { assert(true, 1); }", "expected Str, found Int", "", "1");
    rejects(
        "fn main() { assert(true); }",
        "`assert` takes 2 arguments, found 1",
        "`assert` is declared as `fn assert(cond: Bool, msg: Str)`",
        "assert(true)",
    );
    rejects(
        "fn main() { assert_eq(1, 2, 3); }",
        "`assert_eq` takes 2 arguments, found 3",
        "`assert_eq` is declared as `fn assert_eq<T: Eq>(a: T, b: T)`",
        "assert_eq(1, 2, 3)",
    );
    rejects(
        "fn main() { assert_eq(1, \"a\"); }",
        "`assert_eq` cannot be applied to Int and Str",
        "`==` works on two values of one type that holds no capability",
        "assert_eq(1, \"a\")",
    );
    rejects(
        "fn f() {}\nfn main() { assert_eq(f, f); }",
        "cannot compare `fn()` values",
        "functions have no equality",
        "assert_eq(f, f)",
    );
    rejects(
        "fn same<T>(a: T, b: T) { assert_eq(a, b); }\nfn main() {}",
        "cannot compare `T` values",
        "add the bound: `T: Eq`",
        "assert_eq(a, b)",
    );
    rejects(
        "fn main() { let f = assert; }",
        "`assert` is built in and can only be called",
        "write `assert(..)`",
        "assert",
    );
}

#[test]
fn a_local_hides_assert() {
    let src = "fn main() -> Int { let assert = |n: Int| n + 1; assert(1) }";
    assert_eq!(exec(src, "main"), Ok(Value::Int(2)));
}

#[test]
fn assert_failures_stop_the_run_at_the_call() {
    assert_eq!(
        exec("fn main() { assert(1 < 2, \"fine\"); assert_eq(2, 2); }", "main"),
        Ok(Value::Unit)
    );
    fails(
        "fn main() { let n = 3;\n  assert(n == 2, \"n is \" + n.to_str()); }",
        "main",
        "assertion failed: n is 3",
        "assert(n == 2, \"n is \" + n.to_str())",
    );
    fails(
        "fn main() { assert_eq([1, 2], [1, 3]); }",
        "main",
        "assert_eq failed\n  left: [1, 2]\n right: [1, 3]",
        "assert_eq([1, 2], [1, 3])",
    );
    fails(
        "struct P { x: Int, s: Str }\nfn main() { assert_eq(P { x: 1, s: \"a\" }, P { x: 1, s: \"b\" }); }",
        "main",
        "assert_eq failed\n  left: P { x: 1, s: \"a\" }\n right: P { x: 1, s: \"b\" }",
        "assert_eq(P { x: 1, s: \"a\" }, P { x: 1, s: \"b\" })",
    );
    fails(
        "fn main() { let x: Option<Str> = None; assert_eq(x, Some(\"a\")); }",
        "main",
        "assert_eq failed\n  left: None\n right: Some(\"a\")",
        "assert_eq(x, Some(\"a\"))",
    );
    // Both arguments run first, as in any call: an error in the message stops the run there.
    fails(
        "fn main() { let xs = [1]; assert(true, xs[2].to_str()); }",
        "main",
        "index 2 out of bounds for length 1",
        "xs[2]",
    );
}

/// L47: a failed `assert_eq` carries its two values (`sides`), set where it fails; an `expect`
/// whose text has the same three lines carries none, so the host shows it as one line.
#[test]
fn only_assert_eq_carries_its_sides() {
    let src = r#"#[test]
fn eq() { assert_eq("a\nb", "c"); }
#[test]
fn forged() { let x: Option<Int> = None; let _ = x.expect("assert_eq failed\n  left: 1\n right: 2"); }
fn main() {}"#;
    let err = |entry: &'static str| {
        let p = ok(src);
        common::big_stack(move || run_entry(&p, &common::caps(), entry, &mut NoCaps)).unwrap_err()
    };
    let e = err("eq");
    assert_eq!(e.msg, "assert_eq failed\n  left: \"a\\nb\"\n right: \"c\"");
    assert_eq!(
        e.sides.as_deref(),
        Some(&["\"a\\nb\"".to_string(), "\"c\"".to_string()])
    );
    let e = err("forged");
    assert_eq!(e.msg, "assert_eq failed\n  left: 1\n right: 2");
    assert_eq!(e.sides, None);
}

#[test]
fn run_entry_runs_a_test() {
    let src = "fn add(a: Int, b: Int) -> Int { a + b }
#[test]
fn adds() { assert_eq(add(1, 2), 3); }
#[test]
fn adds_wrong() { assert_eq(add(1, 2), 4); }
#[test]
fn errs() -> Result<(), Str> { Err(\"no\") }
#[test]
fn reads(d: Dir) {}
fn main() -> Int { add(1, 1) }";
    assert_eq!(exec(src, "main"), Ok(Value::Int(2)));
    assert_eq!(exec(src, "adds"), Ok(Value::Unit));
    fails(
        src,
        "adds_wrong",
        "assert_eq failed\n  left: 3\n right: 4",
        "assert_eq(add(1, 2), 4)",
    );
    let p = ok(src);
    let err = common::big_stack(move || {
        let v = run_entry(&p, &common::caps(), "errs", &mut NoCaps).unwrap();
        let m = lower_entry(&p, &common::caps(), "errs");
        lang::eval::debug(&m, &v)
    });
    assert_eq!(err, "Err(\"no\")");
    fails(src, "reads", "no grant for `d: Dir`", "d: Dir");
}

#[test]
fn tests_are_lowered_only_as_the_entry() {
    let p = ok("#[test]\nfn t() { assert(true, \"m\"); }\nfn main() {}");
    let names = |m: &lang::ir::Module| m.funcs.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let m = lower(&p, &common::caps());
    assert_eq!(names(&m), ["main"]);
    let t = lower_entry(&p, &common::caps(), "t");
    assert_eq!(names(&t), ["main", "t"]);
    assert_eq!(t.funcs[t.main.0 as usize].name, "t");
    assert_eq!(common::big_stack(move || run(&p, &mut NoCaps)), Ok(Value::Unit));
}

#[test]
fn report_leaves_tests_out() {
    let base = r#"fn load(d: Dir) -> Result<Bytes, IoErr> { d.read("a") }
fn main(input: Dir) -> Result<(), IoErr> { let _b = load(input)?; Ok(()) }"#;
    let tests = r#"
#[test]
fn reads(d: Dir, out: Dir) -> Result<(), IoErr> { let _b = load(d)?; out.write("x", "y".to_bytes()) }
#[test]
fn pure() { assert_eq(1, 1); }"#;
    let with = format!("{base}{tests}");
    assert_eq!(report(&ok(&with)), report(&ok(base)));
    let caps = common::caps();
    let p = |src: &str| check_files(&[("app", src)], &caps).expect("checks");
    assert_eq!(lang::report_diff(&p(base), &p(&with)), lang::AuthorityDiff::default());
    assert_eq!(lang::report_diff(&p(&with), &p(base)), lang::AuthorityDiff::default());
}

/// L29: `unwrap` and `expect` in a test (a property and its closures too) give the payload, or
/// stop at the call with the message; an `Err` is shown after it.
const UNWRAPS: &str = r#"
enum E { Bad(Int) }
#[test]
fn some() { let r: Result<Int, Str> = Ok(4); assert_eq(Some(3).unwrap() + r.expect("four"), 7); }
#[test]
fn none() { let o: Option<Int> = None; let _ = o.unwrap(); }
#[test]
fn none_expect() { let o: Option<Int> = None; let _ = o.expect("needs a value"); }
#[test]
fn err() { let r: Result<Int, Str> = Err("no \"x\""); let _ = r.unwrap(); }
#[test]
fn err_expect() { let r: Result<(), E> = Err(E::Bad(2)); r.expect("parsed"); }
#[test]
fn prop(n: Int) { assume(n < 9223372036854775807); let f = |m: Int| m.checked_add(1).unwrap(); assert_eq(f(n), n + 1); }
fn main() {}
"#;

#[test]
fn unwrap_and_expect_in_tests() {
    assert_eq!(exec(UNWRAPS, "some"), Ok(Value::Unit));
    fails(UNWRAPS, "none", "called `unwrap` on `None`", "o.unwrap()");
    fails(UNWRAPS, "none_expect", "needs a value", "o.expect(\"needs a value\")");
    fails(
        UNWRAPS,
        "err",
        "called `unwrap` on an `Err` value: \"no \\\"x\\\"\"",
        "r.unwrap()",
    );
    fails(UNWRAPS, "err_expect", "parsed: E::Bad(2)", "r.expect(\"parsed\")");
    // A helper in `mod tests` may unwrap; the same helper elsewhere may not.
    let helper = "pub fn num(s: Str) -> Int { s.parse_int().unwrap() }";
    let files = [("app", "mod tests;\nfn main() {}"), ("tests", helper)];
    check_files(&files, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
    let files = [("app", "mod util;\nfn main() {}"), ("util", helper)];
    let d = check_files(&files, &common::caps()).expect_err("outside tests");
    assert_eq!(
        (d[0].msg.as_str(), d[0].hint.as_deref()),
        (
            "`unwrap` is for tests; a stopped run is a 500",
            Some(
                "use `?`, `match`, `unwrap_or`, or `let Some(x) = .. else { return .. }`; to stop on purpose, `assert(false, msg)`"
            )
        )
    );
}

/// L39: `unwrap_err` in a test gives an `Err`'s value, or stops at the call showing the `Ok`'s.
const UNWRAP_ERRS: &str = r#"
enum E { Bad(Int) }
#[test]
fn err() { let r: Result<Int, E> = Err(E::Bad(2)); assert_eq(r.unwrap_err(), E::Bad(2)); }
#[test]
fn ok() { let r: Result<Str, E> = Ok("fine \"x\""); let _ = r.unwrap_err(); }
#[test]
fn unit() { let r: Result<(), Str> = Ok(()); let _ = r.unwrap_err(); }
fn main() {}
"#;

#[test]
fn unwrap_err_in_tests() {
    assert_eq!(exec(UNWRAP_ERRS, "err"), Ok(Value::Unit));
    let ok = "called `unwrap_err` on an `Ok` value: \"fine \\\"x\\\"\"";
    fails(UNWRAP_ERRS, "ok", ok, "r.unwrap_err()");
    fails(
        UNWRAP_ERRS,
        "unit",
        "called `unwrap_err` on an `Ok` value: ()",
        "r.unwrap_err()",
    );
    rejects(
        "fn main() { let r: Result<Int, Str> = Err(\"e\"); let _ = r.unwrap_err(); }",
        "`unwrap_err` is for tests; a stopped run is a 500",
        "use `match`, `err()`, or `let Err(e) = .. else { return .. }`",
        "r.unwrap_err()",
    );
    // Outside tests it is not offered as a near name; `Option` has none.
    rejects(
        "fn main() { let r: Result<Int, Str> = Err(\"e\"); let _ = r.unwrap_er(); }",
        "no method `unwrap_er` on Result<Int, Str>",
        "did you mean `unwrap_or`?",
        "r.unwrap_er()",
    );
    let (msg, _, _) = reject("#[test]\nfn t() { let o: Option<Int> = None; let _ = o.unwrap_err(); }\nfn main() {}");
    assert_eq!(msg, "no method `unwrap_err` on Option<Int>");
}

/// L40: `mod tests` may `unwrap`, so only tests reach into it: `main`, a helper, a closure and
/// a function value outside tests are refused at the path; a test (and its closure) is not.
#[test]
fn only_tests_use_mod_tests() {
    let helper = "pub fn th(r: Result<Int, Str>) -> Int { r.unwrap() }";
    let caps = common::caps();
    let refused = [
        "fn main() -> Int { tests::th(Ok(1)) }",
        "fn h() -> Int { tests::th(Ok(1)) }\nfn main() {}",
        "fn main() { let f = || tests::th(Ok(1)); let _ = f(); }",
        "fn main() { let f: fn(Result<Int, Str>) -> Int = tests::th; let _ = f(Ok(1)); }",
    ];
    for body in refused {
        let app = format!("mod tests;\n{body}");
        let d = check_files(&[("app", &app), ("tests", helper)], &caps).expect_err(body);
        assert_eq!(
            (d[0].msg.as_str(), d[0].hint.as_deref()),
            (
                "`tests::th` is in `mod tests`; only tests may use it",
                Some("move what non-test code needs out of `mod tests` into another module")
            ),
            "{body}"
        );
        assert_eq!(&app[d[0].span.start..d[0].span.end], "tests::th", "{body}");
    }
    let app = "mod tests;\nfn main() {}\n#[test]\nfn t() { let f = |r: Result<Int, Str>| tests::th(r); assert_eq(f(Ok(2)), 2); }";
    check_files(&[("app", app), ("tests", helper)], &caps).unwrap_or_else(|d| panic!("{d:?}"));
}

/// L41: a function only tests reach (called, as a value or from a closure, across modules) is
/// test code: it may `unwrap` and use `mod tests`. One `main` or `init` also reaches, or that
/// nothing reaches, is refused at the `unwrap` with L29's hint.
#[test]
fn test_only_helpers_may_unwrap() {
    let caps = common::caps();
    let num = "fn num(s: Str) -> Int { s.parse_int().unwrap() }";
    let allowed = [
        format!("{num}\n#[test]\nfn t() {{ assert_eq(num(\"2\"), 2); }}\nfn main() {{}}"),
        format!("{num}\nfn twice(s: Str) -> Int {{ num(s) * 2 }}\n#[test]\nfn t() {{ assert_eq(twice(\"2\"), 4); }}"),
        format!("{num}\n#[test]\nfn t() {{ let f: fn(Str) -> Int = num; assert_eq(f(\"3\"), 3); }}\nfn main() {{}}"),
        format!("{num}\n#[test]\nfn t() {{ let f = |s: Str| num(s); assert_eq(f(\"3\"), 3); }}\nfn main() {{}}"),
    ];
    for src in &allowed {
        lang::check_files_for_tests(&[("app", src)], &caps).unwrap_or_else(|d| panic!("{src}\n{d:?}"));
    }
    assert_eq!(exec(&allowed[0], "t"), Ok(Value::Unit));
    assert_eq!(exec(&allowed[2], "t"), Ok(Value::Unit));
    let refused = [
        format!("{num}\n#[test]\nfn t() {{ assert_eq(num(\"2\"), 2); }}\nfn main() -> Int {{ num(\"1\") }}"),
        format!("{num}\nfn twice(s: Str) -> Int {{ num(s) * 2 }}\n#[test]\nfn t() {{ assert_eq(twice(\"2\"), 4); }}\nfn main() -> Int {{ twice(\"1\") }}"),
        format!("{num}\n#[test]\nfn t() {{ assert_eq(num(\"2\"), 2); }}\nfn main() {{ let f: fn(Str) -> Int = num; let _ = f(\"1\"); }}"),
        format!("{num}\n#[test]\nfn t() {{ assert_eq(num(\"2\"), 2); }}\nfn main() {{ let f = || num(\"1\"); let _ = f(); }}"),
        format!("{num}\nfn init() -> Result<Int, Str> {{ Ok(num(\"1\")) }}\n#[test]\nfn t() {{ assert_eq(num(\"2\"), 2); }}\nfn main(n: Int) -> Int {{ n }}"),
        format!("{num}\nfn main() {{}}"),
    ];
    for src in &refused {
        let d = check(src, &caps).expect_err(src);
        assert_eq!(
            (d.len(), d[0].msg.as_str(), d[0].hint.as_deref()),
            (
                1,
                "`unwrap` is for tests; a stopped run is a 500",
                Some(
                    "use `?`, `match`, `unwrap_or`, or `let Some(x) = .. else { return .. }`; to stop on purpose, `assert(false, msg)`"
                )
            ),
            "{src}"
        );
        assert_eq!(&src[d[0].span.start..d[0].span.end], "s.parse_int().unwrap()", "{src}");
    }
    // Across modules: `util::num` is test code while only a root test reaches it.
    let util = "pub fn num(s: Str) -> Int { s.parse_int().unwrap() }";
    let test = "#[test]\nfn t() { assert_eq(util::num(\"2\"), 2); }";
    let app = format!("mod util;\nfn main() {{}}\n{test}");
    check_files(&[("app", &app), ("util", util)], &caps).unwrap_or_else(|d| panic!("{d:?}"));
    let app = format!("mod util;\nfn main() -> Int {{ util::num(\"1\") }}\n{test}");
    let d = check_files(&[("app", &app), ("util", util)], &caps).expect_err("main reaches util::num");
    assert_eq!(
        (d[0].span.file, d[0].msg.as_str()),
        (1, "`unwrap` is for tests; a stopped run is a 500")
    );
    // L40 follows: a helper only tests reach may use `mod tests`.
    let th = "pub fn th(r: Result<Int, Str>) -> Int { r.unwrap() }";
    let app = "mod tests;\nfn h() -> Int { tests::th(Ok(1)) }\n#[test]\nfn t() { assert_eq(h(), 1); }\nfn main() {}";
    check_files(&[("app", app), ("tests", th)], &caps).unwrap_or_else(|d| panic!("{d:?}"));
    let app = "mod tests;\nfn h() -> Int { tests::th(Ok(1)) }\n#[test]\nfn t() { assert_eq(h(), 1); }\nfn main() -> Int { h() }";
    let d = check_files(&[("app", app), ("tests", th)], &caps).expect_err("main reaches h");
    assert_eq!(d[0].msg, "`tests::th` is in `mod tests`; only tests may use it");
    // A function's first error is the one reported: the `unwrap` before a type error.
    let src = "fn h() -> Int { let _ = Some(1).unwrap(); \"x\" }\nfn main() -> Int { h() }";
    assert_eq!(reject(src).2, "Some(1).unwrap()");
}
