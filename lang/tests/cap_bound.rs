//! L57: a type parameter declared `C: Cap` is a capability under rule 1, and opaque: received,
//! passed whole (to another `C` parameter, or into a `fn(.., C, ..)` value's call), nothing
//! else. Each caller fixes `C` to a capability or a capability struct; the generic's line is
//! the same for every instance (`caps via authorize`), and each caller's line is what its
//! instance does.
use lang::ir::{EnumId, EnumRef};
use lang::{
    check, check_files, check_files_for_tests, entry_authority, entry_report, origins, report, report_diff, run, users,
    CapTable, Caps, Value,
};
use std::collections::BTreeMap;

mod common;

fn checked(src: &str) -> lang::Program {
    check(src, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}\n{src}"))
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

/// A router-shaped generic, a guard over a capability struct and one over a `Kv`.
const ROUTER: &str = r#"
struct Request { path: Str, body: Str }
struct Response { status: Int }
struct Csrf { key: Hmac, clock: Clock }
fn dispatch_as<A, C: Cap>(routes: List<A>, r: Request, caps: C, authorize: fn(C, Request) -> Result<(), Response>) -> Result<A, Response> {
  authorize(caps, r)?;
  if routes.len() == 0 { return Err(Response { status: 404 }); }
  Ok(routes[0])
}
fn post_guard(c: Csrf, r: Request) -> Result<(), Response> {
  let _t = c.clock.now_ms();
  if c.key.verify(r.body.to_bytes(), "".to_bytes()) { Ok(()) } else { Err(Response { status: 403 }) }
}
fn kv_guard(t: Kv, r: Request) -> Result<(), Response> { match t.get(r.path) { Ok(Some(_)) => Ok(()), _ => Err(Response { status: 401 }) } }
"#;

fn with_router(rest: &str) -> String {
    ROUTER.to_string() + rest
}

// ---- Refusals -------------------------------------------------------------------------------

#[test]
fn cap_on_a_struct_or_enum() {
    let hint = "a struct of capabilities is a capability struct: `struct Guard { key: Hmac }`, built as the argument";
    for src in [
        "struct Box<C: Cap> { c: Int }\nfn main() {}",
        "enum E<C: Cap> { A(Int) }\nfn main() {}",
    ] {
        let (msg, h, at) = reject(src);
        assert_eq!(msg, "`Cap` bounds only a function's type parameter");
        assert_eq!(h, hint);
        assert_eq!(at, "C");
    }
}

#[test]
fn cap_with_another_bound() {
    for (src, at) in [
        ("fn f<C: Cap + Eq>(c: C) {}\nfn main() {}", "Eq"),
        ("fn f<C: Ord + Cap>(c: C) {}\nfn main() {}", "Cap"),
    ] {
        let (msg, hint, span) = reject(src);
        assert_eq!(msg, "a `Cap` type parameter takes no other bound");
        assert_eq!(hint, "capabilities have no equality or order");
        assert_eq!(span, at);
    }
}

#[test]
fn unknown_bound_lists_cap() {
    let (msg, hint, at) = reject("fn f<T: Clone>(x: T) {}\nfn main() {}");
    assert_eq!(msg, "only `Eq`, `Ord` and `Cap` bounds exist");
    assert_eq!(hint, "remove `Clone`: kio values are always copied and displayable");
    assert_eq!(at, "Clone");
}

#[test]
fn no_methods_or_fields_on_a_c() {
    let hint = "pass `caps` to a function that takes `C`, such as `authorize`; the caller's function chooses the calls";
    for (body, at) in [
        ("let _x = caps.get(r.path);", "caps.get(r.path)"),
        ("let _x = caps.key;", "caps.key"),
        ("let _x = caps.to_str();", "caps.to_str()"),
    ] {
        let src = format!(
            "struct Request {{ path: Str }}
fn dispatch_as<C: Cap>(r: Request, caps: C, authorize: fn(C, Request) -> Int) -> Int {{ {body} authorize(caps, r) }}
fn main() {{}}"
        );
        let (msg, h, span) = reject(&src);
        assert_eq!(
            msg,
            "`caps` has type `C`, a capability `dispatch_as` does not know: no methods or fields"
        );
        assert_eq!(h, hint);
        assert_eq!(span, at);
    }
    // Without a `fn` parameter to name, the hint names none.
    let (msg, h, _) = reject("fn keep<C: Cap>(c: C) -> Int { c.len() }\nfn main() {}");
    assert_eq!(
        msg,
        "`c` has type `C`, a capability `keep` does not know: no methods or fields"
    );
    assert_eq!(
        h,
        "pass `c` to a function that takes `C`; the caller's function chooses the calls"
    );
}

#[test]
fn a_c_is_never_stored_captured_or_compared() {
    let f = |body: &str| {
        format!(
            "fn inner<D: Cap>(d: D, n: Int) -> Int {{ n }}
fn g<C: Cap>(caps: C, n: Int) -> Int {{ {body} }}
fn main() {{}}"
        )
    };
    let cases = [
        (
            "let x = caps; n",
            "capability `caps` bound to local `x`",
            "pass `caps` directly instead",
            "caps",
        ),
        (
            "let xs = [caps]; n",
            "capability used as a value",
            "pass `caps` whole, to a parameter of type `C`",
            "caps",
        ),
        (
            "let o = Some(caps); n",
            "capability used as a value",
            "pass `caps` whole, to a parameter of type `C`",
            "caps",
        ),
        (
            "if caps == caps { 1 } else { n }",
            "cannot compare `C` values",
            "capabilities have no equality",
            "caps == caps",
        ),
        (
            "caps",
            "capability used as a value",
            "pass `caps` whole, to a parameter of type `C`",
            "caps",
        ),
    ];
    for (body, msg, hint, at) in cases {
        let src = f(body);
        let got = reject(&src);
        assert_eq!(got, (msg.to_string(), hint.to_string(), at.to_string()), "{body}");
    }
    let src = f("let k = |x: Int| inner(caps, x); k(n)");
    let (msg, hint, at) = reject(&src);
    assert_eq!(msg, "closure captures capability `caps`");
    assert!(hint.starts_with("no function value can hold a capability"), "{hint}");
    assert_eq!(at, "caps");
}

#[test]
fn c_only_as_a_parameters_type() {
    let msg = "`C` is a capability (`C: Cap`): it may be only a parameter's type";
    let hint = "capabilities are parameters only (rule 1)";
    for (src, at) in [
        ("fn f<C: Cap>(cs: List<C>) {}", "List<C>"),
        ("fn f<C: Cap>(c: Option<C>) {}", "Option<C>"),
        ("fn f<C: Cap>(c: C) -> C { c }", "C"),
        ("fn f<C: Cap>(c: C) { let x: C = 1; }", "C"),
        ("struct S<T> { t: T }\nfn f<C: Cap>(c: S<C>) {}", "C"),
    ] {
        let src = format!("{src}\nfn main() {{}}");
        let got = reject(&src);
        assert_eq!(got, (msg.to_string(), hint.to_string(), at.to_string()), "{src}");
    }
}

#[test]
fn a_c_passed_to_an_unbounded_type_parameter() {
    let (msg, hint, at) =
        reject("fn id<T>(x: T) -> T { x }\nfn g<C: Cap>(caps: C) { let _x = id(caps); }\nfn main() {}");
    assert_eq!(msg, "`T` cannot be `C`: capabilities are parameters only");
    assert_eq!(hint, "declare `T: Cap` on `id` if it only passes `T` on");
    assert_eq!(at, "caps");
}

#[test]
fn a_capability_for_an_unbounded_type_parameter_hints_cap() {
    let (msg, hint, at) = reject("fn keep<T>(x: T) -> Int { 1 }\nfn main(d: Dir) -> Int { keep(d) }");
    assert_eq!(msg, "`T` cannot be `Dir`: capabilities are parameters only");
    assert_eq!(
        hint,
        "pass the Dir to a function whose parameter has type `Dir`; or declare `T: Cap` on `keep` if it only passes `T` on"
    );
    assert_eq!(at, "d");
    // A turbofish too.
    let (msg, hint, at) = reject("fn keep<T>(x: Int) -> Int { x }\nfn main(d: Dir) -> Int { keep::<Dir>(1) }");
    assert_eq!(msg, "`T` cannot be `Dir`: capabilities are parameters only");
    assert!(
        hint.ends_with("; or declare `T: Cap` on `keep` if it only passes `T` on"),
        "{hint}"
    );
    assert_eq!(at, "Dir");
}

#[test]
fn a_non_capability_for_c() {
    let hint =
        "pass a granted capability, or a capability struct written as the argument: `Guard { key: key, clock: clock }`";
    let src = with_router(
        "fn main() -> Int { match dispatch_as([1], Request { path: \"/\", body: \"\" }, 5, |g, q| Ok(())) { Ok(n) => n, Err(_) => 0 } }",
    );
    let (msg, h, at) = reject(&src);
    assert_eq!(msg, "`Int` is not `Cap`: `dispatch_as` needs `C: Cap`");
    assert_eq!(h, hint);
    assert_eq!(at, "5");
    let src = with_router(
        "fn main() -> Int { match dispatch_as::<Int, Int>([1], Request { path: \"/\", body: \"\" }, 5, |g, q| Ok(())) { Ok(n) => n, Err(_) => 0 } }",
    );
    let (msg, _, at) = reject(&src);
    assert_eq!(msg, "`Int` is not `Cap`: `dispatch_as` needs `C: Cap`");
    assert_eq!(at, "Int");
    // Named through its module, as written.
    let lib = "pub fn dispatch_as<C: Cap>(caps: C, authorize: fn(C) -> Int) -> Int { authorize(caps) }";
    let app = "mod router;\nfn main() -> Int { router::dispatch_as(\"x\", |g| 1) }";
    let diags = check_files(&[("app.kio", app), ("router.kio", lib)], &CapTable::v0()).expect_err("refused");
    assert_eq!(diags[0].msg, "`Str` is not `Cap`: `router::dispatch_as` needs `C: Cap`");
    assert_eq!(diags[0].hint.as_deref(), Some(hint));
}

#[test]
fn no_contract_on_a_function_taking_a_c() {
    let (msg, hint, at) = reject("#[requires(n > 0)]\nfn f<C: Cap>(c: C, n: Int) -> Int { n }\nfn main() {}");
    assert_eq!(msg, "a contract goes on a pure function: `f` takes `c: C`");
    assert_eq!(
        hint,
        "factor the decision into a function without capabilities and put the contract there"
    );
    assert_eq!(at, "#[requires(n > 0)]");
}

#[test]
fn a_c_where_a_concrete_capability_is_expected() {
    let src = "fn get(t: Kv) -> Int { 1 }\nfn g<C: Cap>(caps: C) -> Int { get(caps) }\nfn main() {}";
    let (msg, _, at) = reject(src);
    assert!(msg.contains("Kv") && msg.contains("C"), "{msg}");
    assert_eq!(at, "caps");
}

// ---- Accepted, and the report ---------------------------------------------------------------

/// `C` fixed to a capability struct by parameter, by a literal built from fields and parameters,
/// and by `::<..>`; to a `Kv` as today's `dispatch_as(routes, r, tokens, ..)` call; a closure
/// and a named function. The generic's line is one, whatever the instance.
#[test]
fn instances_and_their_lines() {
    let src = with_router(
        r#"
struct Env { csrf: Hmac, clock: Clock, store: Kv }
fn matched(r: Request, c: Csrf) -> Result<Int, Response> {
  dispatch_as([1, 2], r, c, |g: Csrf, q: Request| post_guard(g, q))
}
fn by_name(r: Request, key: Hmac, clock: Clock) -> Result<Int, Response> {
  dispatch_as([3], r, Csrf { key: key, clock: clock }, post_guard)
}
fn tokens(r: Request, store: Kv) -> Result<Int, Response> { dispatch_as([4], r, store, kv_guard) }
fn turbo(r: Request, env: Env) -> Result<Int, Response> {
  dispatch_as::<Int, Csrf>([5], r, Csrf { key: env.csrf, clock: env.clock }, |g, q| post_guard(g, q))
}
fn field(r: Request, env: Env) -> Result<Int, Response> { dispatch_as([6], r, env.store, |t: Kv, q: Request| kv_guard(t, q)) }
fn main(csrf: Hmac, clock: Clock, store: Kv) -> Int {
  let r = Request { path: "/", body: "x" };
  matched(r, Csrf { key: csrf, clock: clock }).unwrap_or(0) + by_name(r, csrf, clock).unwrap_or(0) + tokens(r, store).unwrap_or(0)
    + turbo(r, Env { csrf: csrf, clock: clock, store: store }).unwrap_or(0) + field(r, Env { csrf: csrf, clock: clock, store: store }).unwrap_or(0)
}"#,
    );
    let want = "by_name     : key verify, clock now_ms
dispatch_as : caps via authorize
field       : env.store get
kv_guard    : t get
main        : csrf verify, clock now_ms, store get
matched     : c.key verify, c.clock now_ms
post_guard  : c.key verify, c.clock now_ms
tokens      : store get
turbo       : env.csrf verify, env.clock now_ms";
    assert_eq!(report(&checked(&src)), want);
}

/// Each of two guards sees only its own part of the struct: the caller's line is exactly what
/// the functions it passes do, field by field.
#[test]
fn each_field_is_charged_what_its_function_does() {
    let src = r#"
struct Pair { a: Dir, b: Dir }
fn two<C: Cap>(c: C, first: fn(C) -> Int, second: fn(C) -> Int) -> Int { first(c) + second(c) }
fn reads(p: Pair) -> Int { match p.a.read("x") { Ok(b) => b.len(), Err(_) => 0 } }
fn main(input: Dir, out: Dir) -> Int {
  two(Pair { a: input, b: out }, reads, |p: Pair| match p.b.create("y", "".to_bytes()) { Ok(_) => 1, Err(_) => 0 })
}"#;
    let want = "main  : input read, out create\nreads : p.a read\ntwo   : c via first second";
    assert_eq!(report(&checked(src)), want);
}

/// `C` passed through two generics, and two `C` parameters of one type; `C` inside
/// `fn(C, Str)`.
#[test]
fn through_two_generics_and_two_parameters() {
    let src = r#"
fn inner<D: Cap>(d: D, op: fn(D, Str) -> Int) -> Int { op(d, "a.txt") }
fn outer<C: Cap>(c: C, op: fn(C, Str) -> Int) -> Int { inner(c, op) }
fn both<C: Cap>(x: C, y: C, op: fn(C, Str) -> Int) -> Int { op(x, "x") + op(y, "y") }
fn size(d: Dir, name: Str) -> Int { match d.read(name) { Ok(b) => b.len(), Err(_) => 0 } }
fn main(input: Dir, out: Dir, api: Http) -> Int {
  outer(input, size) + both(input, out, |d: Dir, n: Str| match d.exists(n) { Ok(true) => 1, _ => 0 })
    + outer(api, |a: Http, m: Str| match a.send(m, "/", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 })
}"#;
    let want = "both  : x via op, y via op
inner : d via op
main  : input exists read, out exists, api send *
outer : c via op
size  : d read";
    assert_eq!(report(&checked(src)), want);
}

/// A capability struct through two generics, and through a concrete function that passes its
/// own `fn(Csrf, ..)` parameter on: every field the closure uses is charged to the caller.
#[test]
fn a_struct_through_two_generics_and_a_pass_through() {
    let src = with_router(
        r#"
fn twice<C: Cap>(r: Request, caps: C, authorize: fn(C, Request) -> Result<(), Response>) -> Result<Int, Response> {
  dispatch_as([1], r, caps, authorize)
}
fn wrap(r: Request, c: Csrf, op: fn(Csrf, Request) -> Result<(), Response>) -> Result<Int, Response> { twice(r, c, op) }
fn main(csrf: Hmac, clock: Clock) -> Int {
  let r = Request { path: "/", body: "x" };
  twice(r, Csrf { key: csrf, clock: clock }, |g: Csrf, q: Request| post_guard(g, q)).unwrap_or(0)
    + wrap(r, Csrf { key: csrf, clock: clock }, |g: Csrf, q: Request| if g.clock.now_ms() > 0 { Ok(()) } else { Err(Response { status: 1 }) }).unwrap_or(0)
}"#,
    );
    let want = "dispatch_as : caps via authorize
kv_guard    : t get
main        : csrf verify, clock now_ms
post_guard  : c.key verify, c.clock now_ms
twice       : caps via authorize
wrap        : c.key via op, c.clock via op";
    assert_eq!(report(&checked(&src)), want);
    // A library's own line (LIB10) is the generic's.
    let lib = ROUTER.replace("fn dispatch_as", "pub fn dispatch_as");
    let p = check_files_for_tests(&[("router.kio", lib.as_str())], &CapTable::v0()).expect("checks");
    assert_eq!(lang::library_report(&p), "dispatch_as : caps via authorize");
}

/// The `fn(C, Str)` value's verb is the generic's literal, resolved at the caller (P7c).
#[test]
fn a_verb_through_a_c() {
    let src = r#"
fn post<C: Cap>(c: C, op: fn(C, Str) -> Int) -> Int { op(c, "POST") }
fn main(api: Http) -> Int { post(api, |a: Http, m: Str| match a.send(m, "/", [], "".to_bytes(), 0) { Ok(r) => r.status, Err(_) => 0 }) }"#;
    assert_eq!(report(&checked(src)), "main : api send POST\npost : c via op");
}

/// Entry lines carry no `via`; `--base` compares the resolved grants; a test's entry line;
/// `users` and origins follow a field of a struct `C`.
#[test]
fn entry_lines_base_and_users() {
    let old = with_router(
        r#"
fn tokens(r: Request, store: Kv) -> Result<Int, Response> { dispatch_as([4], r, store, kv_guard) }
fn main(csrf: Hmac, clock: Clock, store: Kv) -> Int { tokens(Request { path: "/", body: "x" }, store).unwrap_or(0) }"#,
    );
    let new = with_router(
        r#"
fn tokens(r: Request, store: Kv) -> Result<Int, Response> { dispatch_as([4], r, store, kv_guard) }
fn matched(r: Request, c: Csrf) -> Result<Int, Response> {
  dispatch_as([1, 2], r, c, |g: Csrf, q: Request| post_guard(g, q))
}
fn main(csrf: Hmac, clock: Clock, store: Kv) -> Int {
  let r = Request { path: "/", body: "x" };
  tokens(r, store).unwrap_or(0) + matched(r, Csrf { key: csrf, clock: clock }).unwrap_or(0)
}
#[test]
fn t(csrf: Hmac, clock: Clock) { let _m = matched(Request { path: "/", body: "x" }, Csrf { key: csrf, clock: clock }); }"#,
    );
    let d = report_diff(&checked(&old), &checked(&new));
    assert_eq!(
        d.text(true),
        "~ csrf: Hmac (+verify)
~ clock: Clock (+now_ms)

+ main: csrf verify, clock now_ms
+ matched: c.key verify, c.clock now_ms
+ post_guard: c.key verify, c.clock now_ms

~ dispatch_as: caps from clock, csrf, store (was store)
authority added (exit 3)"
    );
    let p = check_files_for_tests(&[("app.kio", new.as_str())], &CapTable::v0()).expect("checks");
    assert_eq!(entry_report(&p, "t"), "main : csrf verify, clock now_ms");
    let a = entry_authority(&p, "t");
    assert!(a.funcs["main"]
        .iter()
        .all(|(_, ms)| ms.iter().all(|m| !m.starts_with("via"))));
    for line in report(&checked(&new)).lines().filter(|l| l.starts_with("main")) {
        assert!(!line.contains("via"), "{line}");
    }
    let p = checked(&new);
    assert_eq!(users(&p, "csrf", &["verify"]), ["main", "matched", "post_guard"]);
    assert_eq!(users(&p, "store", &["get"]), ["kv_guard", "main", "tokens"]);
    let o = origins(&p);
    let from = |f: &str, leaf: &str| {
        o[&(f.to_string(), leaf.to_string())]
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(from("post_guard", "c.key"), ["csrf"]);
    assert_eq!(from("dispatch_as", "caps"), ["clock", "csrf", "store"]);
}

// ---- Runs -----------------------------------------------------------------------------------

/// Directories by grant name, recording each call as (grant, method, path).
#[derive(Default)]
struct Stub {
    files: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    calls: Vec<(String, String, String)>,
}

impl Caps for Stub {
    fn has(&self, name: &str, ty: &str) -> bool {
        ty == "Dir" && self.files.contains_key(name)
    }

    fn call(&mut self, cap: &str, method: &str, args: Vec<Value>) -> Result<Value, String> {
        let Value::Str(path) = args[0].clone() else {
            return Err("path".into());
        };
        self.calls.push((cap.into(), method.into(), path.to_string()));
        let files = self.files.get_mut(cap).ok_or("not granted")?;
        Ok(match method {
            "read" => match files.get(&*path) {
                Some(b) => Value::Enum(EnumRef::Result, 0, vec![Value::Bytes(b.clone().into())]),
                None => Value::Enum(
                    EnumRef::Result,
                    1,
                    vec![Value::Enum(EnumRef::User(EnumId(0)), 0, vec![])],
                ),
            },
            _ => return Err(format!("unsupported `{method}`")),
        })
    }
}

/// Two instances of one generic, `C` = `Dir` and `C` = a capability struct of two `Dir`s, each
/// reading through the grant its caller passed.
#[test]
fn interpreter_runs_two_instances() {
    let src = r#"
struct Pair { a: Dir, b: Dir }
fn with<C: Cap>(c: C, name: Str, op: fn(C, Str) -> Int) -> Int { op(c, name) }
fn size(d: Dir, name: Str) -> Int { match d.read(name) { Ok(b) => b.len(), Err(_) => -1 } }
fn main(input: Dir, out: Dir) -> Int {
  with(input, "a.txt", size) * 100 + with(Pair { a: out, b: input }, "b.txt", |p: Pair, n: Str| size(p.a, n) * 10 + size(p.b, n))
}"#;
    let p = checked(src);
    let mut s = Stub::default();
    s.files.insert(
        "input".into(),
        BTreeMap::from([
            ("a.txt".to_string(), b"abc".to_vec()),
            ("b.txt".to_string(), b"x".to_vec()),
        ]),
    );
    s.files
        .insert("out".into(), BTreeMap::from([("b.txt".to_string(), b"hello".to_vec())]));
    let s = common::big_stack(move || {
        let v = run(&p, &mut s).unwrap();
        assert_eq!(v, Value::Int(300 + 50 + 1));
        s
    });
    let calls: Vec<(&str, &str, &str)> = (s.calls.iter())
        .map(|(g, m, f)| (g.as_str(), m.as_str(), f.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("input", "read", "a.txt"),
            ("out", "read", "b.txt"),
            ("input", "read", "b.txt")
        ]
    );
}

/// "cannot infer" suggests a capability for a `C: Cap`: the one already fixed, else `Dir`;
/// `Int` for the other parameters, as before.
#[test]
fn cannot_infer_suggests_a_capability_for_c() {
    let (msg, hint, _) = reject("fn g<C: Cap>(n: Int) -> Int { n }\nfn main() -> Int { g(1) }");
    assert_eq!(msg, "cannot infer `C`");
    assert_eq!(hint, "write `g::<Dir>(..)`");
    let src = "fn h<A, C: Cap>(c: C, op: fn(C) -> Int) -> List<A> { let _n = op(c); [] }
fn main(d: Dir) -> Int { h(d, |x: Dir| 1).len() }";
    let (msg, hint, _) = reject(src);
    assert_eq!(msg, "cannot infer `A`");
    assert_eq!(hint, "write `h::<Int, Dir>(..)`");
}

/// The struct-field fallback (a generic's `c: C` reached through `c.key`) is for a `C` only: a
/// concrete callee's unused field is its own leaf, reached and reported as before.
#[test]
fn a_concrete_struct_field_unused_is_its_own_leaf() {
    let src = r#"
struct Pair { a: Dir, b: Dir }
fn reads(p: Pair) -> Int { match p.a.read("x") { Ok(b) => b.len(), Err(_) => 0 } }
fn main(input: Dir, out: Dir) -> Int { reads(Pair { a: input, b: out }) }"#;
    let p = checked(src);
    assert_eq!(report(&p), "main  : input read\nreads : p.a read");
    let o = origins(&p);
    let from = |leaf: &str| o.get(&("reads".to_string(), leaf.to_string())).cloned();
    assert_eq!(
        from("p.a").map(|s| s.into_iter().collect::<Vec<_>>()),
        Some(vec!["input".to_string()])
    );
    assert_eq!(
        from("p.b").map(|s| s.into_iter().collect::<Vec<_>>()),
        Some(vec!["out".to_string()])
    );
    assert_eq!(from("p"), None);
    assert_eq!(users(&p, "out", &["read"]), Vec::<String>::new());
}
