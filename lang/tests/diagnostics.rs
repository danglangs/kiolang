//! L47: diagnostics the libraries tripped on (libs/FRICTION.md 7, 12, 109, 173, 175). The
//! `assert_eq` output (b) is asserted in test_fns.rs and, compiled, in host/tests/kio_test.rs.
mod common;

use lang::{check_files, CapTable};

/// The single error of `files`: its message, the source it points at, and its hint.
fn rejected(files: &[(&str, &str)], caps: &CapTable) -> (String, String, Option<String>) {
    let diags = check_files(files, caps).expect_err("should be rejected");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let d = &diags[0];
    let src = files[d.span.file as usize].1;
    (d.msg.clone(), src[d.span.start..d.span.end].to_string(), d.hint.clone())
}

fn one(msg: &str, at: &str, hint: &str) -> (String, String, Option<String>) {
    (msg.into(), at.into(), Some(hint.into()))
}

/// The warnings of `files`, which check: message, source and hint.
fn warnings(files: &[(&str, &str)]) -> Vec<(String, String, Option<String>)> {
    let p = check_files(files, &CapTable::default()).unwrap_or_else(|d| panic!("{d:?}"));
    (p.warnings().iter())
        .map(|w| {
            let src = files[w.span.file as usize].1;
            (w.msg.clone(), src[w.span.start..w.span.end].to_string(), w.hint.clone())
        })
        .collect()
}

/// (a) A private type in a `pub` function's signature is a warning at the type, wherever it is
/// written in a parameter or the return type; the program still checks.
#[test]
fn private_type_in_a_pub_signature_warns() {
    let lib = "struct Q { y: Int }
enum K { A, B }
pub struct P { x: Int }
pub fn mk() -> Q { Q { y: 1 } }
pub fn take(qs: List<Q>, k: Option<K>) -> P { P { x: qs.len() } }
pub fn open(p: P) -> Int { p.x }
fn own(q: Q) -> Q { q }
pub fn ident<T>(x: T) -> T { x }";
    let root = "mod lib;\nfn main() -> Int { lib::mk().y }";
    let w = |f: &str, verb: &str, ty: &str, kw: &str| {
        let msg = format!("`{f}` is pub but {verb} private `{ty}`: callers cannot name its type");
        one(&msg, ty, &format!("mark it `pub {kw} {ty}`"))
    };
    assert_eq!(
        warnings(&[("main", root), ("lib", lib)]),
        [
            w("mk", "returns", "Q", "struct"),
            w("take", "takes", "Q", "struct"),
            w("take", "takes", "K", "enum"),
        ]
    );
    // The root's items are its own: `pub` there names nothing another module can call.
    assert!(warnings(&[(
        "main",
        "struct Q { y: Int }\npub fn mk() -> Q { Q { y: 1 } }\nfn main() {}"
    )])
    .is_empty());
}

/// (c) A variant with a payload written where a value is wanted names the closure to write.
#[test]
fn payload_variant_as_a_value_names_a_closure() {
    let caps = CapTable::default();
    let src = "enum E { V(Str), W(Int, Int), N }
fn f(r: Result<Int, Str>) -> Result<Int, E> { r.map_err(E::V) }
fn main() {}";
    let hint = "use a closure: `|e| E::V(e)`";
    assert_eq!(
        rejected(&[("main", src)], &caps),
        one("`E::V` is a variant, not a function value", "E::V", hint)
    );
    let src = "enum E { V(Str), W(Int, Int), N } fn main() { let g = E::W; }";
    let hint = "use a closure: `|e1, e2| E::W(e1, e2)`";
    assert_eq!(
        rejected(&[("main", src)], &caps),
        one("`E::W` is a variant, not a function value", "E::W", hint)
    );
    // Through a module, as written there.
    let lib = "pub enum E { V(Str) }";
    let root = "mod lib;\nfn f(r: Result<Int, Str>) -> Result<Int, lib::E> { r.map_err(lib::E::V) }\nfn main() {}";
    let hint = "use a closure: `|e| lib::E::V(e)`";
    assert_eq!(
        rejected(&[("main", root), ("lib", lib)], &caps),
        one("`lib::E::V` is a variant, not a function value", "lib::E::V", hint)
    );
    // A call with too few values still counts them.
    let src = "enum E { W(Int, Int) } fn main() { let g = E::W(1); }";
    assert_eq!(
        rejected(&[("main", src)], &caps),
        one(
            "`E::W` takes 2 arguments, found 1",
            "E::W(1)",
            "`E::W` holds (Int, Int)"
        )
    );
}

/// (d) A constant of a refused type stays declared: its uses, in its module or another, are not
/// reported again as unknown names.
#[test]
fn refused_constant_is_reported_once() {
    let caps = CapTable::default();
    let msg = "a constant is an `Int`, `Float`, `Bool` or `Str`";
    let hint = "use a function for other values: `fn name() -> T { .. }`";
    let src = "const RESERVED: List<Str> = [\"api\"];
fn taken(s: Str) -> Bool { RESERVED.contains(s) }
fn main() -> Bool { let r = RESERVED; taken(\"x\") }";
    assert_eq!(rejected(&[("main", src)], &caps), one(msg, "List<Str>", hint));
    let lib = "pub const RESERVED: List<Str> = [\"api\"];\npub fn taken(s: Str) -> Bool { RESERVED.contains(s) }";
    let root = "mod lib;\nfn main() -> Int { lib::RESERVED.len() }";
    assert_eq!(
        rejected(&[("main", root), ("lib", lib)], &caps),
        one(msg, "List<Str>", hint)
    );
}

/// (e) A closure capturing a capability: the hint also names the capability-struct pattern.
#[test]
fn closure_capture_hint_names_a_capability_struct() {
    let src = "fn main(db: Db) { let f = |q: Str| db.exec(q, []); }";
    let hint = "no function value can hold a capability: use `db` outside the closure, in a `for` loop or a direct call to a function that takes `db: Db`; or pass the capabilities in a struct, `struct Env { db: Db, .. }`, to a named function";
    assert_eq!(
        rejected(&[("main", src)], &common::caps()),
        one("closure captures capability `db`", "db", hint)
    );
    // The pattern the hint names checks.
    let src = "struct Env { db: Db, log: Log }
fn call(e: Env, q: Str) -> Result<Int, DbErr> { let _ = e.log.write(q); e.db.exec(q, []) }
fn main(db: Db, log: Log) -> Result<Int, DbErr> { call(Env { db: db, log: log }, \"x\") }";
    if let Err(d) = check_files(&[("main", src)], &common::caps()) {
        panic!("{d:?}");
    }
}
