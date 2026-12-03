//! L53: capability-taking function values. A `fn` type may name a capability among its
//! parameters, only as a parameter's type; its values are a function name, a closure written
//! as the argument, or the enclosing function's own parameter passed on. The callee's line
//! says `d via op`; each caller's line resolves it to what it passed.
use lang::{check, check_files_for_tests, entry_report, library_report, report, users, CapTable};

mod common;

fn checked(src: &str) -> lang::Program {
    check(src, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}\n{src}"))
}

fn rep(src: &str) -> String {
    report(&checked(src))
}

/// The one diagnostic for `src`: its message, hint and the source it points at.
fn reject(src: &str) -> (String, String, String) {
    let diags = check(src, &CapTable::v0()).expect_err("should be rejected");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let d = &diags[0];
    (
        d.msg.clone(),
        d.hint.clone().unwrap_or_default(),
        src[d.span.start..d.span.end].to_string(),
    )
}

/// A library-shaped retry: the callee's own line shows `api via op`, nothing of its own.
const ATTEMPT: &str = r#"
fn attempt<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http, clock: Clock) -> Result<T, Str> {
  let _t = clock.now_ms();
  match op(api) { Ok(v) => Ok(v), Err(_) => Err("failed") }
}"#;

#[test]
fn callee_line_says_via_and_a_closure_resolves_at_the_caller() {
    let src = format!(
        "{ATTEMPT}
fn fetch(api: Http, clock: Clock) -> Result<Bytes, Str> {{ attempt(|a| a.get(\"/x\"), api, clock) }}
fn main(api: Http, clock: Clock) -> Result<Bytes, Str> {{ fetch(api, clock) }}"
    );
    let want = "attempt : api via op, clock now_ms\nfetch   : api get, clock now_ms\nmain    : api get, clock now_ms";
    assert_eq!(rep(&src), want);
    // The library's own report (LIB10) shows the same line.
    let lib = format!("pub {}", ATTEMPT.trim_start());
    let p = check_files_for_tests(&[("retry.kio", lib.as_str())], &CapTable::v0()).expect("checks");
    assert_eq!(library_report(&p), "attempt : api via op, clock now_ms");
}

#[test]
fn a_named_function_resolves_at_the_caller() {
    let src = format!(
        "{ATTEMPT}
fn post_x(a: Http) -> Result<HttpResponse, HttpErr> {{ a.send(\"POST\", \"/x\", [], \"\".to_bytes(), 0) }}
fn fetch(api: Http, clock: Clock) -> Result<HttpResponse, Str> {{ attempt(post_x, api, clock) }}
fn main(api: Http, clock: Clock) -> Result<HttpResponse, Str> {{ fetch(api, clock) }}"
    );
    let want = "attempt : api via op, clock now_ms\nfetch   : api send POST, clock now_ms\nmain    : api send POST, clock now_ms\npost_x  : a send POST";
    assert_eq!(rep(&src), want);
}

/// `op` passed on twice: each level's line says `via` its own parameter; the caller that
/// names the function gets the methods.
#[test]
fn two_levels_of_pass_through() {
    let src = format!(
        "{ATTEMPT}
fn twice<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http, clock: Clock) -> Result<T, Str> {{
  match attempt(op, api, clock) {{ Ok(v) => Ok(v), Err(_) => attempt(op, api, clock) }}
}}
fn thrice<T>(f: fn(Http) -> Result<T, HttpErr>, api: Http, clock: Clock) -> Result<T, Str> {{ twice(f, api, clock) }}
fn fetch(api: Http, clock: Clock) -> Result<Bytes, Str> {{ thrice(|a| a.get(\"/x\"), api, clock) }}
fn main(api: Http, clock: Clock) -> Result<Bytes, Str> {{ fetch(api, clock) }}"
    );
    let want = "attempt : api via op, clock now_ms
fetch   : api get, clock now_ms
main    : api get, clock now_ms
thrice  : api via f, clock now_ms
twice   : api via op, clock now_ms";
    assert_eq!(rep(&src), want);
}

/// A verb through `op` follows P7c: the callee passes a literal for the closure's `Str`
/// parameter, so the caller's line has `send POST`; the callee's own line has `via op`, and a
/// function that sends through its own `Str` parameter says `send *`.
#[test]
fn a_verb_literal_through_op() {
    let src = r#"
fn with_verb<T>(op: fn(Http, Str) -> T, api: Http) -> T { op(api, "POST") }
fn send_it(a: Http, m: Str) -> Int { match a.send(m, "/x", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 } }
fn by_name(api: Http) -> Int { with_verb(send_it, api) }
fn by_closure(api: Http) -> Int { with_verb(|a, m| match a.send(m, "/y", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 }, api) }
fn main(api: Http) -> Int { by_name(api) + by_closure(api) }"#;
    let want = "by_closure : api send POST
by_name    : api send POST
main       : api send POST
send_it    : a send *
with_verb  : api via op";
    assert_eq!(rep(src), want);
}

/// A verb the callee takes from its own fixed `Str` parameter and passes to `op` is each
/// caller's literal (P7c through `via`).
#[test]
fn a_verb_from_the_callee_parameter_through_op() {
    let src = r#"
fn with_verb<T>(op: fn(Http, Str) -> T, api: Http, m: Str) -> T { op(api, m) }
fn send_it(a: Http, m: Str) -> Int { match a.send(m, "/x", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 } }
fn put(api: Http) -> Int { with_verb(send_it, api, "PUT") }
fn main(api: Http) -> Int { put(api) + with_verb(send_it, api, "DELETE") }"#;
    let want =
        "main      : api send DELETE PUT\nput       : api send PUT\nsend_it   : a send *\nwith_verb : api via op";
    assert_eq!(rep(src), want);
}

/// A leaf of a capability struct passed to `op`, whole and as a field; the closure's own
/// capability struct parameter has leaves by path.
#[test]
fn a_capability_struct_through_op() {
    let src = r#"
struct Env { db: Db, log: Log }
fn run<T>(op: fn(Env) -> T, env: Env) -> T { op(env) }
fn run_db<T>(op: fn(Db) -> T, env: Env) -> T { op(env.db) }
fn count(e: Env) -> Int { let _l = e.log.write("counting"); match e.db.query("select 1", []) { Ok(rows) => rows.len(), Err(_) => 0 } }
fn main(db: Db, log: Log) -> Int {
  run(count, Env { db: db, log: log }) + run_db(|d| match d.exec("delete from t", []) { Ok(n) => n, Err(_) => 0 }, Env { db: db, log: log })
}"#;
    let want = "count  : e.db query, e.log write\nmain   : db exec query, log write\nrun    : env.db via op, env.log via op\nrun_db : env.db via op";
    assert_eq!(rep(src), want);
}

/// Two `op` parameters on one function: each leaf says which it is passed to; `via` comes
/// after the methods and `op` never called leaves no `via`.
#[test]
fn two_ops_and_an_op_never_called() {
    let src = r#"
fn both<T>(first: fn(Dir) -> T, second: fn(Dir) -> T, d: Dir, out: Dir) -> List<T> {
  let _e = d.exists("marker");
  [first(d), second(d), first(out)]
}
fn unused(op: fn(Dir) -> Int, d: Dir) -> Int { match d.read("a") { Ok(b) => b.len(), Err(_) => 0 } }
fn size(d: Dir) -> Int { match d.read("a") { Ok(b) => b.len(), Err(_) => 0 } }
fn main(input: Dir, out: Dir) -> Int {
  both(size, |x| match x.list("") { Ok(l) => l.len(), Err(_) => 0 }, input, out).len() + unused(size, input)
}"#;
    let want = "both   : d exists via first second, out via first
main   : input exists list read, out read
size   : d read
unused : d read";
    assert_eq!(rep(src), want);
}

/// Entry lines (`main`, a test) resolve every `via`; `--base` compares the resolved grants.
#[test]
fn entry_lines_and_base_resolve_everything() {
    let old = format!(
        "{ATTEMPT}
fn fetch(api: Http, clock: Clock) -> Result<Bytes, Str> {{ attempt(|a| a.get(\"/x\"), api, clock) }}
fn main(api: Http, clock: Clock) -> Result<Bytes, Str> {{ fetch(api, clock) }}"
    );
    let new = format!(
        "{ATTEMPT}
fn post_x(a: Http) -> Result<Bytes, HttpErr> {{ a.send(\"POST\", \"/x\", [], \"\".to_bytes(), 0).map(|r| r.body) }}
fn fetch(api: Http, clock: Clock) -> Result<Bytes, Str> {{ attempt(post_x, api, clock) }}
fn main(api: Http, clock: Clock) -> Result<Bytes, Str> {{ fetch(api, clock) }}
#[test]
fn t(api: Http, clock: Clock) {{ let _r = attempt(|a| a.get(\"/t\"), api, clock); }}"
    );
    let d = lang::report_diff(&checked(&old), &checked(&new));
    assert_eq!(
        d.text(true),
        "~ api: Http (+send POST -get)

+ fetch: api send POST
- fetch: api get
+ main: api send POST
- main: api get
+ post_x: a send POST
authority added (exit 3)"
    );
    let p = check_files_for_tests(&[("app.kio", new.as_str())], &CapTable::v0()).expect("checks");
    assert_eq!(entry_report(&p, "t"), "main : api get, clock now_ms");
    for line in report(&checked(&new)).lines().chain(entry_report(&p, "t").lines()) {
        if line.starts_with("main") {
            assert!(!line.contains("via"), "{line}");
        }
    }
    // `users` follows the edge to the named function.
    assert_eq!(
        users(&checked(&new), "api", &["send POST"]),
        ["fetch", "main", "post_x"]
    );
    assert_eq!(users(&checked(&old), "api", &["get"]), ["fetch", "main"]);
}

/// A closure's capability parameter shadows the function's leaf of the same name, and a
/// `Str` capture from the function's fixed parameter is that parameter's verb.
#[test]
fn closure_parameter_shadows_and_captures_a_verb() {
    let src = r#"
fn with<T>(op: fn(Http) -> T, api: Http) -> T { op(api) }
fn go(api: Http, m: Str) -> Int {
  let _h = api.get("/h");
  with(|api| match api.send(m, "/x", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 }, api)
}
fn main(api: Http) -> Int { go(api, "PATCH") }"#;
    assert_eq!(
        rep(src),
        "go   : api get send *\nmain : api get send PATCH\nwith : api via op"
    );
}

// Refusals, each at its span with its hint.

#[test]
fn closure_capture_where_the_fn_takes_one() {
    let src = r#"
fn with<T>(op: fn(Http) -> T, api: Http) -> T { op(api) }
fn main(api: Http) -> Int { with(|a| if api.get("/x").is_ok() { 1 } else { 0 }, api) }"#;
    let (msg, hint, at) = reject(src);
    assert_eq!(msg, "closure captures capability `api`");
    assert_eq!(
        hint,
        "use the closure's own parameter `a` for it, and pass `api` where the capability `a` receives is passed"
    );
    assert_eq!(at, "api");
    // The closure already takes one: use it, and pass the other where it is passed.
    let src = r#"
fn with<T>(op: fn(Dir) -> T, d: Dir) -> T { op(d) }
fn main(d: Dir, e: Dir) -> Int { with(|a| match e.read("a.txt") { Ok(b) => b.len(), Err(_) => 0 }, d) }"#;
    let (msg, hint, at) = reject(src);
    assert_eq!(msg, "closure captures capability `e`");
    assert_eq!(
        hint,
        "use the closure's own parameter `a` for it, and pass `e` where the capability `a` receives is passed"
    );
    assert_eq!(at, "e");
    // Without such an expected type, the hint is the old one.
    let src = r#"fn main(api: Http) -> List<Int> { [1].map(|x| if api.get("/x").is_ok() { x } else { 0 }) }"#;
    let (msg, hint, _) = reject(src);
    assert_eq!(msg, "closure captures capability `api`");
    assert!(
        hint.starts_with("no function value can hold a capability: use `api` outside the closure"),
        "{hint}"
    );
}

#[test]
fn a_value_anywhere_but_an_argument() {
    const GET: &str = r#"fn get_x(a: Http) -> Int { if a.get("/x").is_ok() { 1 } else { 0 } }"#;
    const WITH: &str = "fn with(op: fn(Http) -> Int, api: Http) -> Int { op(api) }";
    let value = "a function taking a capability is a value only as an argument";
    for (body, at, hint) in [
        (
            "let f = get_x; 0",
            "get_x",
            "pass `get_x` where a `fn(Http, ..)` parameter is, or call it",
        ),
        (
            "let f = op; 0",
            "op",
            "pass `op` where a `fn(Http, ..)` parameter is, or call it",
        ),
        (
            "let xs = [op]; 0",
            "op",
            "pass `op` where a `fn(Http, ..)` parameter is, or call it",
        ),
        (
            "let x = Some(op); 0",
            "op",
            "pass `op` where a `fn(Http, ..)` parameter is, or call it",
        ),
        (
            "let f = |a: Http| 1; 0",
            "|a: Http| 1",
            "write the closure where a `fn(Http, ..)` parameter is",
        ),
    ] {
        let src = format!(
            "{GET}\n{WITH}\nfn f(op: fn(Http) -> Int, api: Http) -> Int {{ {body} }}\nfn main() -> Int {{ 0 }}"
        );
        let (msg, h, a) = reject(&src);
        assert_eq!((msg.as_str(), h.as_str(), a.as_str()), (value, hint, at), "{body}");
    }
    // A field or a return: the type is refused before any value is.
    let place = "a `fn` type taking a capability may be only a parameter's type";
    let place_hint = "capabilities, and the functions that take them, are parameters only (rule 1)";
    for (src, at) in [
        (
            "struct S { f: fn(Http) -> Int }\nfn main() -> Int { 0 }",
            "fn(Http) -> Int",
        ),
        (
            "enum E { V(fn(Http) -> Int) }\nfn main() -> Int { 0 }",
            "fn(Http) -> Int",
        ),
        (
            "fn f(op: fn(Http) -> Int) -> fn(Http) -> Int { op }\nfn main() -> Int { 0 }",
            "fn(Http) -> Int",
        ),
        (
            "fn f(op: fn(Http) -> Int) -> Int { let g: fn(Http) -> Int = op; 0 }\nfn main() -> Int { 0 }",
            "fn(Http) -> Int",
        ),
        (
            "fn f(ops: List<fn(Http) -> Int>) -> Int { 0 }\nfn main() -> Int { 0 }",
            "List<fn(Http) -> Int>",
        ),
        (
            "fn f(op: fn(fn(Http) -> Int) -> Int) -> Int { 0 }\nfn main() -> Int { 0 }",
            "fn(fn(Http) -> Int) -> Int",
        ),
        (
            "fn f(op: fn() -> fn(Http) -> Int) -> Int { 0 }\nfn main() -> Int { 0 }",
            "fn() -> fn(Http) -> Int",
        ),
    ] {
        let (msg, h, a) = reject(src);
        assert_eq!((msg.as_str(), h.as_str(), a.as_str()), (place, place_hint, at), "{src}");
    }
}

#[test]
fn a_fn_type_returning_a_capability() {
    for (src, at) in [
        (
            "fn f(op: fn(Int) -> Dir) -> Int { 0 }\nfn main() -> Int { 0 }",
            "fn(Int) -> Dir",
        ),
        (
            "fn f(op: fn() -> Option<Dir>) -> Int { 0 }\nfn main() -> Int { 0 }",
            "fn() -> Option<Dir>",
        ),
        (
            "fn f(op: fn(Dir) -> Dir) -> Int { 0 }\nfn main() -> Int { 0 }",
            "fn(Dir) -> Dir",
        ),
    ] {
        let (msg, h, a) = reject(src);
        assert_eq!(msg, "function values cannot return capabilities", "{src}");
        assert_eq!(h, "return data; the caller keeps the capability");
        assert_eq!(a, at);
    }
    let (msg, h, a) = reject("fn f(op: fn(Option<Dir>) -> Int) -> Int { 0 }\nfn main() -> Int { 0 }");
    assert_eq!(msg, "capability nested in `fn(Option<Dir>) -> Int`");
    assert_eq!(h, "a function value takes a capability only whole: `fn(Dir)`");
    assert_eq!(a, "fn(Option<Dir>) -> Int");
}

#[test]
fn a_type_argument_taking_a_capability() {
    let hint = "take the function as a parameter of its own type";
    let src = r#"
fn apply<T>(x: T, n: Int) -> Int { n }
fn get_x(a: Http) -> Str { "" }
fn f(op: fn(Http) -> Str) -> Int { apply(op, 1) }
fn main() -> Int { 0 }"#;
    let (msg, h, a) = reject(src);
    assert_eq!(msg, "`T` cannot be `fn(Http) -> Str`: it takes a capability");
    assert_eq!((h.as_str(), a.as_str()), (hint, "op"));
    let src =
        "struct Route<A> { path: Str, action: A }\nfn f(r: Route<fn(Db) -> Int>) -> Int { 0 }\nfn main() -> Int { 0 }";
    let (msg, h, a) = reject(src);
    assert_eq!(msg, "`A` cannot be `fn(Db) -> Int`: it takes a capability");
    assert_eq!((h.as_str(), a.as_str()), (hint, "fn(Db) -> Int"));
    let src = "fn apply<T>(x: T) -> Int { 0 }\nfn get_x(a: Http) -> Str { \"\" }\nfn main() -> Int { apply(get_x) }";
    let (msg, _, a) = reject(src);
    assert_eq!(msg, "`T` cannot be `fn(Http) -> Str`: it takes a capability");
    assert_eq!(a, "get_x");
}

#[test]
fn a_closure_capturing_op() {
    let src = r#"
fn f(op: fn(Http) -> Int, api: Http) -> List<Int> { [1, 2].map(|x| op(api) + x) }
fn main() -> Int { 0 }"#;
    let (msg, h, a) = reject(src);
    assert_eq!(msg, "closure captures `op`, which takes a capability");
    assert_eq!(
        h,
        "no function value can hold a capability or a function taking one: call `op` outside the closure, in a `for` loop or a named function that takes `op: fn(Http) -> Int`"
    );
    assert_eq!(a, "op");
}

#[test]
fn an_argument_that_is_neither_name_closure_nor_parameter() {
    let src = r#"
fn with(op: fn(Http) -> Int, api: Http) -> Int { op(api) }
fn a(h: Http) -> Int { 1 }
fn b(h: Http) -> Int { 2 }
fn main(api: Http) -> Int { let c = api.get("/c").is_ok(); with(if c { a } else { b }, api) }"#;
    let (msg, h, at) = reject(src);
    assert_eq!(
        msg,
        "this argument must be a named function, a closure or the parameter `op` itself"
    );
    assert_eq!(
        h,
        "the report resolves `via op` at each call; write the choice as two calls"
    );
    assert_eq!(at, "if c { a } else { b }");
}

#[test]
fn an_entry_or_test_taking_one() {
    let (msg, h, at) = reject("#[test]\nfn t(op: fn(Http) -> Str) {}\nfn main() -> Int { 0 }");
    assert_eq!(
        msg,
        "test `t` takes `op: fn(Http) -> Str`: a test's parameters are capabilities or data"
    );
    assert_eq!(
        (h.as_str(), at.as_str()),
        ("call the function in the test's body", "op: fn(Http) -> Str")
    );
    let (msg, h, at) = reject("fn main(op: fn(Http) -> Str) -> Int { 0 }");
    assert_eq!(
        msg,
        "`main` takes `op: fn(Http) -> Str`: `main`'s parameters are the grants"
    );
    assert_eq!(
        (h.as_str(), at.as_str()),
        ("call the function in `main`'s body", "op: fn(Http) -> Str")
    );
    let (msg, h, at) = reject("fn init(op: fn(Http) -> Str) -> Result<Int, Str> { Ok(1) }\nfn main() -> Int { 0 }");
    assert_eq!(
        msg,
        "`init` takes `op: fn(Http) -> Str`: `init`'s parameters are the grants"
    );
    assert_eq!(
        (h.as_str(), at.as_str()),
        ("call the function in `init`'s body", "op: fn(Http) -> Str")
    );
}

#[test]
fn op_has_no_equality() {
    let src = "fn f(op: fn(Http) -> Int, api: Http) -> Bool { op == op }\nfn main() -> Int { 0 }";
    let (msg, h, at) = reject(src);
    assert_eq!(msg, "cannot compare `fn(Http) -> Int` values");
    assert_eq!((h.as_str(), at.as_str()), ("functions have no equality", "op == op"));
}

/// The closure's capability parameters are its own leaves: reading one as a value, or
/// binding it, is refused as for any capability.
#[test]
fn closure_capability_parameters_follow_rule_1() {
    let src = r#"
fn with(op: fn(Http) -> Int, api: Http) -> Int { op(api) }
fn main(api: Http) -> Int { with(|a| { let b = a; 1 }, api) }"#;
    let (msg, _, at) = reject(src);
    assert_eq!((msg.as_str(), at.as_str()), ("capability `a` bound to local `b`", "a"));
}

/// Rule 9 counts a closure's capability parameters and a capability struct's fields with its
/// captures: 999 is the limit once lifted.
#[test]
fn the_parameter_limit_counts_capability_parameters() {
    let ints = |n: usize| (0..n).map(|i| format!("p{i}: Int")).collect::<Vec<_>>().join(", ");
    let args = |n: usize| (0..n).map(|_| "Int").collect::<Vec<_>>().join(", ");
    let names = |n: usize| (0..n).map(|i| format!("p{i}")).collect::<Vec<_>>().join(", ");
    // 997 Int parameters, one Dir and one capture: 999, allowed; one more capture is refused.
    let program = |n: usize, captures: usize| {
        let caps: Vec<String> = (0..captures).map(|i| format!("c{i}")).collect();
        let lets: String = caps.iter().map(|c| format!("let {c} = 1; ")).collect();
        let sum = caps
            .iter()
            .cloned()
            .chain(["0".to_string()])
            .collect::<Vec<_>>()
            .join(" + ");
        format!(
            "fn with(op: fn(Dir, {}) -> Int, d: Dir) -> Int {{ op(d, {}) }}
fn main(input: Dir) -> Int {{ {lets}with(|{}, {}| if d.exists(\"a\").is_ok() {{ {sum} }} else {{ 0 }}, input) }}",
            args(n),
            (0..n).map(|_| "1").collect::<Vec<_>>().join(", "),
            "d",
            names(n),
        )
    };
    let _ = ints;
    checked(&program(997, 1));
    let (msg, hint, _) = reject(&program(997, 2));
    assert_eq!(
        msg,
        "this closure takes 998 parameters and captures 2 locals; at most 999"
    );
    assert_eq!(hint, "pass a struct instead");
    // A capability struct parameter counts one per field.
    let src = format!(
        "struct Env {{ a: Dir, b: Dir }}
fn with(op: fn(Env, {}) -> Int, env: Env) -> Int {{ op(env, {}) }}
fn main(a: Dir, b: Dir) -> Int {{ with(|e, {}| if e.a.exists(\"x\").is_ok() {{ 1 }} else {{ 0 }}, Env {{ a: a, b: b }}) }}",
        args(998),
        (0..998).map(|_| "1").collect::<Vec<_>>().join(", "),
        names(998),
    );
    let (msg, _, _) = reject(&src);
    assert_eq!(
        msg,
        "this closure takes 1000 parameters and captures 0 locals; at most 999"
    );
}

/// `?` inside a closure given for `op: fn(Http) -> Result<T, HttpErr>` works before `T` is
/// known: the error type fixes the shape, as in an `and_then` closure.
#[test]
fn try_inside_an_open_closure() {
    let src = format!(
        "{ATTEMPT}
fn fetch(api: Http, clock: Clock) -> Result<Int, Str> {{
  attempt(|a| {{ let r = a.send(\"GET\", \"/x\", [], \"\".to_bytes(), 0)?; if r.status == 200 {{ Ok(r.status) }} else {{ Err(HttpErr::Status(r.status)) }} }}, api, clock)
}}
fn main(api: Http, clock: Clock) -> Result<Int, Str> {{ fetch(api, clock) }}"
    );
    assert_eq!(rep(&src), "attempt : api via op, clock now_ms\nfetch   : api send GET, clock now_ms\nmain    : api send GET, clock now_ms");
    let src = r#"
fn first<T>(op: fn(Dir) -> Option<T>, d: Dir) -> Option<T> { op(d) }
fn main(d: Dir) -> Option<Int> { first(|x| { let n = x.list("").ok()?.len(); Some(n) }, d) }"#;
    assert_eq!(rep(src), "first : d via op\nmain  : d list");
}

/// A grant reaches a function called inside an argument closure as it reaches one named as the
/// argument: `origins` has the function's leaf (never the closure's), `users` names it, and
/// `main_http_paths` sees a literal inside the closure and inside the function it calls (H57).
#[test]
fn a_grant_follows_a_closure_into_the_functions_it_calls() {
    use lang::{main_http_paths, origins};
    let via = |arg: &str| {
        format!(
            "fn with<T>(op: fn(Http) -> T, api: Http) -> T {{ op(api) }}
fn helper(a: Http) -> Int {{ match a.get(\"https://c.example/x\") {{ Ok(_) => 1, Err(_) => 0 }} }}
fn main(api: Http) -> Int {{ with({arg}, api) }}"
        )
    };
    let (closure, named) = (checked(&via("|a| helper(a)")), checked(&via("helper")));
    let paths = |p: &lang::Program| main_http_paths(p);
    assert_eq!(paths(&closure), paths(&named));
    assert_eq!(paths(&named), [("api".to_string(), "https://c.example/x".to_string())]);
    let keys = |p: &lang::Program| origins(p).into_keys().collect::<Vec<_>>();
    assert_eq!(keys(&closure), keys(&named));
    // (`init` is seeded as an entry whether or not the program has one.)
    let entries = |rest: &[(&str, &str)]| -> Vec<(String, String)> {
        let mut all = vec![
            ("init".to_string(), "api".to_string()),
            ("main".to_string(), "api".to_string()),
        ];
        all.extend(rest.iter().map(|(f, d)| (f.to_string(), d.to_string())));
        all.sort();
        all
    };
    assert_eq!(keys(&named), entries(&[("helper", "a"), ("with", "api")]));
    assert_eq!(users(&closure, "api", &["get"]), ["helper", "main"]);
    // A literal written in the closure itself.
    let p = checked(&via(
        "|a| match a.get(\"https://d.example/y\") { Ok(_) => 1, Err(_) => 0 }",
    ));
    assert_eq!(paths(&p), [("api".to_string(), "https://d.example/y".to_string())]);
    assert_eq!(keys(&p), entries(&[("with", "api")]));
    // Two grants into one function through two closures: both are its leaf's origins.
    let src = r#"
fn with<T>(op: fn(Dir) -> T, d: Dir) -> T { op(d) }
fn rd(a: Dir) -> Int { match a.read("a.txt") { Ok(b) => b.len(), Err(_) => 0 } }
fn main(x: Dir, y: Dir) -> Int { with(|a| rd(a), x) + with(|a| rd(a), y) }"#;
    let from = origins(&checked(src));
    let both: std::collections::BTreeSet<String> = ["x".to_string(), "y".to_string()].into();
    assert_eq!(from[&("rd".to_string(), "a".to_string())], both);
}
