//! L38: `priv` struct fields are read anywhere, but built and changed only in their module.

use lang::{check_files, report, run, Caps, Diag, Value};

mod common;

const LIB: &str = "pub struct T { priv xs: List<Int>, n: Int, priv k: Int }
pub fn make(n: Int) -> T { T { xs: [n], n: n, k: 0 } }
pub fn checked(n: Int) -> Option<T> { if n < 0 { None } else { Some(make(n)) } }
pub fn grow(t: T) -> T { let mut u = t; u.xs.push(1); u.k += 1; u.xs[0] = 9; T { n: u.n + 1, ..u } }
fn hidden() -> T { make(0) }
";

const HINT: &str = "build it with `lib::checked(..)` or `lib::grow(..)` or `lib::make(..)`, which `lib` provides";
const NEW_HINT: &str =
    "build a new one with `lib::checked(..)` or `lib::grow(..)` or `lib::make(..)`, which `lib` provides";

fn check(app: &str, lib: &str) -> Result<lang::Program, Vec<Diag>> {
    check_files(&[("app", app), ("lib", lib)], &common::caps())
}

/// The first diagnostic of `app`, its message, hint and the text its span covers in `app`.
fn refused(app: &str, lib: &str) -> (String, Option<String>, String) {
    let d = check(app, lib).unwrap_err().remove(0);
    let src = if d.span.file == 0 { app } else { lib };
    (d.msg, d.hint, src[d.span.start..d.span.end].to_string())
}

fn main_of(body: &str) -> String {
    format!("mod lib;\nfn main() -> Int {{\n  {body}\n}}\n")
}

#[test]
fn building_outside_the_module_is_refused() {
    let lit = "lib::T { xs: [], n: 1, k: 0 }";
    for (body, at) in [
        (format!("let t = {lit}; t.n"), lit),
        // Every field but the priv ones is no way around it.
        (
            "let t = lib::make(1); let u = lib::T { ..t }; u.n".to_string(),
            "lib::T { ..t }",
        ),
        (
            "let t = lib::make(1); let u = lib::T { n: 2, ..t }; u.n".to_string(),
            "lib::T { n: 2, ..t }",
        ),
    ] {
        let (msg, hint, text) = refused(&main_of(&body), LIB);
        assert_eq!(
            msg, "cannot build `lib::T` outside `lib`: its field `xs` is `priv`",
            "{body}"
        );
        assert_eq!(hint.as_deref(), Some(HINT));
        assert_eq!(text, at);
    }
}

#[test]
fn changing_a_priv_field_outside_is_refused() {
    for (body, at, f) in [
        ("let mut t = lib::make(1); t.xs = [2]; t.n", "t.xs", "xs"),
        ("let mut t = lib::make(1); t.k += 2; t.n", "t.k", "k"),
        ("let mut t = lib::make(1); t.k -= 2; t.n", "t.k", "k"),
        ("let mut t = lib::make(1); t.xs[0] = 2; t.n", "t.xs", "xs"),
        ("let mut t = lib::make(1); t.xs.push(2); t.n", "t.xs", "xs"),
        ("let mut t = lib::make(1); t.xs.sort(); t.n", "t.xs", "xs"),
        ("let mut t = lib::make(1); t.xs.pop(); t.n", "t.xs", "xs"),
        // Through a struct of the root that holds one.
        ("let mut w = W { t: lib::make(1) }; w.t.k = 1; 0", "w.t.k", "k"),
        ("let mut w = W { t: lib::make(1) }; w.t.xs.push(1); 0", "w.t.xs", "xs"),
        ("let mut ts = [lib::make(1)]; ts[0].k = 1; 0", "ts[0].k", "k"),
    ] {
        let app = format!("struct W {{ t: lib::T }}\n{}", main_of(body));
        let (msg, hint, text) = refused(&app, LIB);
        assert_eq!(
            msg,
            format!("cannot change `{f}` outside `lib`: it is a `priv` field of `lib::T`"),
            "{body}"
        );
        assert_eq!(hint.as_deref(), Some(NEW_HINT));
        assert_eq!(text, at, "{body}");
    }
}

#[test]
fn reading_and_the_open_fields_stay_free() {
    let app =
        main_of("let mut t = lib::make(1); t.n = 3; t.n += 1; let u = lib::grow(t); u.xs.len() + u.k + u.n + u.xs[0]");
    let p = check(&app, LIB).unwrap_or_else(|d| panic!("{d:?}"));
    assert_eq!(run(&p, &mut NoCaps), Ok(Value::Int(2 + 1 + 5 + 9)));
}

#[test]
fn inside_the_module_everything_is_allowed() {
    // `grow` writes, pushes, compound-assigns and uses `..base`; a test in the module builds one.
    let lib = format!("{LIB}#[test]\nfn t(x: T) {{ let y = T {{ xs: [], n: 0, k: 0 }}; assert_eq(y.k, 0); }}\n");
    check(&main_of("lib::make(1).n"), &lib).unwrap_or_else(|d| panic!("{d:?}"));
    // The root's own priv fields: nothing is outside the root that could name them.
    let app = "struct R { priv a: Int }\nfn main() -> Int { let mut r = R { a: 1 }; r.a = 2; R { ..r }.a }";
    let p = lang::check(app, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
    assert_eq!(run(&p, &mut NoCaps), Ok(Value::Int(2)));
}

#[test]
fn the_hint_names_the_constructors() {
    // No `pub fn` returns one: a private `hidden` and a `pub fn` taking one do not count.
    let lib = "pub struct T { priv a: Int }\nfn hidden() -> T { T { a: 1 } }\npub fn get(t: T) -> Int { t.a }\n";
    let (_, hint, _) = refused(&main_of("lib::T { a: 1 }.a"), lib);
    assert_eq!(
        hint.as_deref(),
        Some("build it with a `pub fn` of `lib` that returns one")
    );
    // A `Result` counts; at most three are named, in name order.
    let lib = "pub struct T { priv a: Int }
pub fn e() -> Result<T, Str> { Ok(T { a: 1 }) }
pub fn d() -> T { T { a: 1 } }
pub fn c() -> T { T { a: 1 } }
pub fn b() -> T { T { a: 1 } }
pub fn a() -> List<T> { [] }
";
    let (_, hint, _) = refused(&main_of("lib::T { a: 1 }.a"), lib);
    assert_eq!(
        hint.as_deref(),
        Some("build it with `lib::b(..)` or `lib::c(..)` or `lib::d(..)`, which `lib` provides")
    );
}

#[test]
fn a_test_cannot_generate_one_outside() {
    for param in ["t: lib::T", "ts: List<lib::T>", "w: W", "o: Option<E>"] {
        let app = format!(
            "mod lib;\nstruct W {{ t: lib::T }}\nenum E {{ A(lib::T) }}\nfn main() {{}}\n#[test]\nfn p({param}) {{}}\n"
        );
        let (msg, hint, text) = refused(&app, LIB);
        assert_eq!(
            msg, "a test cannot generate `lib::T`: its `priv` fields are built only in `lib`",
            "{param}"
        );
        assert_eq!(
            hint.as_deref(),
            Some("take its parts as parameters and build it with `lib::checked(..)` or `lib::grow(..)` or `lib::make(..)`, which `lib` provides")
        );
        assert_eq!(text, param);
    }
}

#[test]
fn a_capability_struct_field_cannot_be_priv() {
    let lib = "pub struct Env { priv d: Dir, c: Clock }\npub fn f(e: Env) -> Int { e.c.now_ms() }\n";
    let (msg, hint, text) = refused("mod lib;\nfn main() {}\n", lib);
    assert_eq!(msg, "capability struct field `d` cannot be `priv`");
    assert_eq!(
        hint.as_deref(),
        Some("a capability struct is built only as an argument, from capabilities the caller holds; remove `priv`")
    );
    assert_eq!(text, "d: Dir");
}

#[test]
fn where_priv_may_be_written() {
    let parse_err = |src: &str| {
        let d = lang::check(src, &common::caps()).unwrap_err().remove(0);
        (d.msg, d.hint, src[d.span.start..d.span.end].to_string())
    };
    assert_eq!(
        parse_err("struct S { pub a: Int }\nfn main() {}"),
        (
            "a field takes no `pub`".to_string(),
            Some(
                "fields are read anywhere; mark one `priv name: T` to build and change it only in its module"
                    .to_string()
            ),
            "pub".to_string()
        )
    );
    let hint = Some("`priv` marks a struct field: `struct T { priv name: Int }`".to_string());
    for src in [
        "fn f(priv a: Int) {}\nfn main() {}",
        "priv struct S { a: Int }\nfn main() {}",
        "enum E { priv A }\nfn main() {}",
        "fn main() { let priv = 1; }",
        "struct S { priv priv a: Int }\nfn main() {}",
    ] {
        let (msg, h, text) = parse_err(src);
        assert_eq!(
            (msg.as_str(), &h, text.as_str()),
            ("`priv` is not supported in kio", &hint, "priv"),
            "{src}"
        );
    }
    // Any field of any struct, generic or not, and each of several.
    let src = "struct S<T> { priv a: T, b: Int, priv c: Str }\nfn main() -> Int { S { a: 1, b: 2, c: \"\" }.a }";
    lang::check(src, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
}

#[test]
fn priv_changes_neither_the_program_nor_its_report() {
    // `priv ` replaced by as many spaces: the same spans, so the lowered IR must be equal.
    let lib = LIB.replace("priv ", "     ");
    let app = main_of("let t = lib::make(2); lib::grow(t).n + t.xs[0]");
    let (a, b) = (check(&app, LIB).unwrap(), check(&app, &lib).unwrap());
    let caps = common::caps();
    assert_eq!(lang::lower::lower(&a, &caps), lang::lower::lower(&b, &caps));
    assert_eq!(report(&a), report(&b));
    assert_eq!(run(&a, &mut NoCaps), Ok(Value::Int(5)));
}

struct NoCaps;
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, cap: &str, method: &str, _: Vec<Value>) -> Result<Value, String> {
        Err(format!("unexpected call `{cap}.{method}`"))
    }
}
