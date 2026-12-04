//! H95: `Option`/`Result` combinators as the `match` they abbreviate, a closure's body inlined
//! with its captures' values at its creation, run only on its variant's path; an argument that
//! is not a function evaluated on every path, as the interpreter does; `unwrap` an obligation;
//! the allowlisted built-ins uninterpreted functions with their stops as obligations, and no
//! fact about their results beyond their type. With `KIO_Z3` the pinned z3 checks each answer;
//! the replayed counterexamples are in host/tests/prove.rs.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{fragment, obligations, Kind, Obligation, Stop};

fn module(src: &str, name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(&[("main", src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(src: &str, name: &str) -> Vec<Obligation> {
    let (m, f) = module(src, name);
    let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    assert_eq!(refused, [], "{name}");
    os
}

fn answer(o: &Obligation, want: &str) {
    if let Some(a) = pinned::answer(o) {
        assert_eq!(a, want, "{:?} {:?}\n{}", o.kind, o.stop, o.query);
    }
}

/// Each obligation's kind, stop and the source text at its span.
fn kinds(src: &str, os: &[Obligation]) -> Vec<(Kind, Stop, String)> {
    os.iter()
        .map(|o| (o.kind.clone(), o.stop, src[o.span.start..o.span.end].to_string()))
        .collect()
}

#[test]
fn unwrap_or_evaluates_its_argument_on_every_path() {
    let src = "#[requires(x.is_some())]
fn eager(x: Option<Int>, a: Int, b: Int) -> Int { x.unwrap_or(a + b) }

#[requires(x.is_some())]
fn lazy(x: Option<Int>, a: Int, b: Int) -> Int { x.unwrap_or_else(|| a + b) }
";
    // `a + b` runs whatever `x` is: its O2 is refuted though `x` is `Some`.
    let os = obs(src, "eager");
    assert_eq!(
        kinds(src, &os),
        [
            (Kind::Vacuity, Stop::Overflow, src[..src.find('}').unwrap() + 1].into()),
            (Kind::NoStop, Stop::Overflow, "+".into())
        ]
    );
    answer(&os[1], "sat");
    // Only on `None`: under `x.is_some()` it never runs.
    let os = obs(src, "lazy");
    assert_eq!(os[1].kind, Kind::NoStop);
    answer(&os[1], "unsat");
}

#[test]
fn ok_or_and_err_evaluate_their_argument_first() {
    let src = "#[requires(x.is_some())]
fn f(x: Option<Int>, a: Int, b: Int) -> Result<Int, Int> { x.ok_or(a + b) }

#[ensures(result == x.is_ok())]
fn g(x: Result<Int, Str>) -> Bool { x.ok().is_some() && x.err().is_none() }

#[ensures(result == (x.ok() == Some(1)))]
fn h(x: Result<Int, Str>) -> Bool { match x { Ok(n) => n == 1, Err(_) => false } }
";
    let os = obs(src, "f");
    answer(&os[1], "sat");
    let os = obs(src, "g");
    answer(&os[0], "unsat");
    let os = obs(src, "h");
    answer(&os[0], "unsat");
}

#[test]
fn a_closure_runs_only_on_its_variants_path() {
    let src = "#[requires(x.is_none())]
fn some_path(x: Option<Int>, a: Int) -> Option<Int> { x.map(|v| v + a) }

#[requires(x.is_ok())]
fn err_path(x: Result<Int, Int>, a: Int) -> Result<Int, Int> { x.map_err(|e| e + a) }

#[requires(x.is_err())]
fn ok_path(x: Result<Int, Int>, a: Int) -> Result<Int, Int> { x.and_then(|v| Ok(v * a)) }

#[ensures(result == x.map(|v| v + 1).unwrap_or(0))]
#[requires(x.unwrap_or(0) < 100 && x.unwrap_or(0) > -100)]
fn whole(x: Option<Int>) -> Int { match x { Some(v) => v + 1, None => 0 } }

fn f(x: Option<Int>, a: Int) -> Option<Int> { x.map(|v| v + a) }
";
    for f in ["some_path", "err_path", "ok_path"] {
        let os = obs(src, f);
        let o2: Vec<&Obligation> = os.iter().filter(|o| o.kind == Kind::NoStop).collect();
        assert_eq!(o2.len(), 1, "{f}");
        answer(o2[0], "unsat");
    }
    for o in obs(src, "whole") {
        answer(&o, if o.kind == Kind::Vacuity { "sat" } else { "unsat" });
    }
    // Without a `requires` the closure's `+` may overflow.
    let (m, f) = module(src, "f");
    assert!(fragment(&m, f).is_ok());
}

#[test]
fn a_capture_keeps_its_value_at_the_closures_creation() {
    let src = "#[ensures(result == Some(1))]
fn one() -> Option<Int> {
    let mut k = 1;
    let f = |x: Int| x + k;
    k = 5;
    Some(0).map(f)
}

#[ensures(result == Some(5))]
fn five() -> Option<Int> {
    let mut k = 1;
    let f = |x: Int| x + k;
    k = 5;
    Some(0).map(f)
}
";
    let os = obs(src, "one");
    answer(os.last().unwrap(), "unsat");
    let os = obs(src, "five");
    answer(os.last().unwrap(), "sat");
}

#[test]
fn a_function_value_is_a_call_with_its_contract() {
    let src = "#[requires(n >= 0)]
#[ensures(result > n)]
fn inc(n: Int) -> Int { if n < 100 { n + 1 } else { n + 1 } }

#[requires(x.unwrap_or(0) >= 0)]
#[ensures(result.unwrap_or(1) > 0)]
fn f(x: Option<Int>) -> Option<Int> { x.map(inc) }

#[ensures(result.unwrap_or(1) > 0)]
fn g(x: Option<Int>) -> Option<Int> { x.map(inc) }

fn twice(n: Int) -> Int { n * 2 }

#[requires(x.unwrap_or(0) < 10 && x.unwrap_or(0) > -10)]
#[ensures(result == x.map(|v| v * 2))]
fn h(x: Option<Int>) -> Option<Int> { let t = twice; x.map(t) }
";
    // `inc`'s `requires` at the call, on the `Some` path only.
    let os = obs(src, "f");
    let o1: Vec<&Obligation> = os
        .iter()
        .filter(|o| matches!(o.kind, Kind::CallRequires { .. }))
        .collect();
    assert_eq!(o1.len(), 1);
    answer(o1[0], "unsat");
    for o in os.iter().filter(|o| matches!(o.kind, Kind::Ensures(_))) {
        answer(o, "unsat");
    }
    let os = obs(src, "g");
    let o1: Vec<&Obligation> = os
        .iter()
        .filter(|o| matches!(o.kind, Kind::CallRequires { .. }))
        .collect();
    answer(o1[0], "sat");
    for o in obs(src, "h") {
        answer(&o, if o.kind == Kind::Vacuity { "sat" } else { "unsat" });
    }
}

#[test]
fn unwrap_is_an_obligation_on_the_variant() {
    let src = "fn none() -> Int { let x: Option<Int> = None; x.unwrap() }

#[requires(x.is_some())]
fn some(x: Option<Int>) -> Int { x.expect(\"set\") }

fn err(x: Result<Int, Str>) -> Str { x.unwrap_err() }

#[ensures(result == 3)]
fn ok() -> Int { let x: Result<Int, Str> = Ok(3); x.unwrap() }

// `unwrap` is for tests: only a test reaches these.
#[test]
fn t() { none(); some(Some(1)); err(Err(\"e\")); ok(); }
";
    let os = obs(src, "none");
    assert_eq!(kinds(src, &os), [(Kind::NoStop, Stop::Unwrap, "x.unwrap()".into())]);
    answer(&os[0], "sat");
    let os = obs(src, "some");
    assert_eq!(os[1].stop, Stop::Expect);
    answer(&os[1], "unsat");
    let os = obs(src, "err");
    assert_eq!(os[0].stop, Stop::Unwrap);
    answer(&os[0], "sat");
    for o in obs(src, "ok") {
        answer(&o, "unsat");
    }
}

#[test]
fn a_built_in_is_a_function_of_its_values_and_nothing_more() {
    let src = "#[ensures(result)]
fn same(s: Str) -> Bool { s.to_lowercase() == s.to_lowercase() }

#[ensures(result)]
fn lower(s: Str) -> Bool { s.to_lowercase() == s }

#[ensures(result)]
fn upper(s: Str) -> Bool { s.to_lowercase() == s.to_uppercase() }

#[ensures(result == s.trim())]
fn trim(s: Str) -> Str { s.trim() }

#[ensures(result == n.to_str())]
fn text(n: Int) -> Str { let m = n; m.to_str() }
";
    answer(&obs(src, "same")[0], "unsat");
    // Nothing says `to_lowercase` leaves a string as it is, or what it is: never proved.
    answer(&obs(src, "lower")[0], "sat");
    answer(&obs(src, "upper")[0], "sat");
    answer(&obs(src, "trim")[0], "unsat");
    answer(&obs(src, "text")[0], "unsat");
    // Two built-ins of one signature: one query text, two identities.
    let (a, b) = (&obs(src, "lower")[0], &obs(src, "upper")[0]);
    assert_ne!(a.hash, b.hash);
    // The result is a kio value: `Str`'s UTF-8, `Int`'s range.
    assert!(obs(src, "same")[0].query.contains("str.in_re"));
}

#[test]
fn split_and_iso_utc_stop_as_obligations() {
    let src = "fn empty(s: Str) -> List<Str> { s.split(\"\") }

fn first(s: Str) -> Str { s.split(\";\")[0] }

#[requires(sep != \"\")]
fn given(s: Str, sep: Str) -> List<Str> { s.split(sep) }

fn when(ms: Int) -> Str { ms.iso_utc() }

#[requires(ms >= 0 && ms <= 253402300799999)]
fn bounded(ms: Int) -> Str { ms.iso_utc() }

#[ensures(s.split(\"\").len() >= 0)]
fn clause(s: Str) -> Int { 0 }
";
    let os = obs(src, "empty");
    assert_eq!(
        kinds(src, &os),
        [(Kind::NoStop, Stop::Separator, "s.split(\"\")".into())]
    );
    answer(&os[0], "sat");
    // Nothing says `split` returns an element: the index is not proved.
    let os = obs(src, "first");
    assert_eq!(os[1].stop, Stop::Index);
    answer(&os[0], "unsat");
    answer(&os[1], "sat");
    answer(&obs(src, "given")[1], "unsat");
    let os = obs(src, "when");
    assert_eq!(kinds(src, &os), [(Kind::NoStop, Stop::IsoRange, "ms.iso_utc()".into())]);
    answer(&os[0], "sat");
    answer(&obs(src, "bounded")[1], "unsat");
    // In a clause, an O4.
    let os = obs(src, "clause");
    assert_eq!(
        os[0].kind,
        Kind::ClauseStop {
            requires: false,
            index: 0
        }
    );
    assert_eq!(os[0].stop, Stop::Separator);
    answer(&os[0], "sat");
}

#[test]
fn the_allowlisted_built_ins_are_in_the_fragment() {
    let src = "#[ensures(true)]
fn f(s: Str, b: Bytes, n: Int, j: Json, m: Map<Str, Int>, h: HashMap<Str, Int>, xs: List<Str>) -> Int {
    let a = s.to_lowercase() + s.to_uppercase() + s.trim() + s.replace(\"a\", \"b\") + s.url_encode();
    let c = s.split(\";\").len() + s.chars().len() + s.rfind(\"x\").unwrap_or(0) + s.parse_int().unwrap_or(0);
    let d = b.sha256().len() + b.to_hex().len() + b.to_base64url().len() + n.to_str().len();
    let e = j.get(\"k\").is_some() && j.get_str(\"k\").is_some() && j.at(0).is_some();
    let g = j.as_int().is_some() && j.as_str().is_some() && j.as_list().is_some();
    let k = m.get(\"k\").is_some() && h.get(\"k\").is_some() && xs.join(\",\") == a;
    0
}
";
    let (m, f) = module(src, "f");
    assert_eq!(fragment(&m, f), Ok(()));
}

#[test]
fn other_built_ins_closures_and_function_values_stay_refused() {
    let src = "#[ensures(true)]
fn f(s: Str, x: Option<Int>, g: fn(Int) -> Int, xs: List<Int>) -> Int {
    let a = s.repeat(3);
    let b = x.map(g);
    let c = xs.map(|v| v + 1);
    let h = |v: Int| v + 1;
    let d = h(1);
    let e = if s == \"\" { |v: Int| v } else { |v: Int| v + 2 };
    0
}
";
    let (m, f) = module(src, "f");
    let rs = fragment(&m, f).expect_err("refused");
    let got: Vec<(String, String)> = rs
        .iter()
        .map(|r| (src[r.span.start..r.span.end].to_string(), r.why.clone()))
        .collect();
    let first = "not in the first fragment";
    assert_eq!(
        got,
        [
            (
                "s.repeat(3)".into(),
                "`.repeat()` on `Str`: not among the built-ins a proof reads".into()
            ),
            ("g".into(), format!("a function value: {first}")),
            ("xs.map(|v| v + 1)".into(), format!("`.map()`: {first}")),
            ("|v| v + 1".into(), format!("a closure: {first}")),
            ("h(1)".into(), format!("a call through a function value: {first}")),
            ("|v: Int| v".into(), format!("a closure: {first}")),
            ("|v: Int| v + 2".into(), format!("a closure: {first}")),
        ]
    );
    assert_eq!(
        rs[0].hint,
        "keep it in a tested helper whose `ensures` states what the function needs; the built-ins a proof reads are W3's list in contracts.md \"Widening the fragment\" W.2"
    );
}

#[test]
fn a_function_argument_that_is_not_a_closure_or_function_is_refused() {
    // H95 review M1: which function a field, a call or a branch holds is not known; a `let`
    // local reassigned no longer holds the closure bound. Each is refused, never encoded.
    let hint = "pass a closure or function only to `map`, `and_then`, `map_err` or `unwrap_or_else` on an `Option` or `Result`; keep other uses in tested helpers";
    let src = "struct Cfg { f: fn(Int) -> Int }

fn make() -> fn(Int) -> Int { |v: Int| v + 1 }

fn pick(c: Bool) -> fn(Int) -> Int { if c { |v: Int| v } else { |v: Int| v + 1 } }

#[ensures(true)]
fn viafield(x: Option<Int>, c: Cfg) -> Option<Int> { x.map(c.f) }

#[ensures(true)]
fn viacall(x: Option<Int>) -> Option<Int> { x.map(make()) }

#[ensures(true)]
fn re(x: Option<Int>) -> Option<Int> {
    let mut f = |v: Int| v;
    f = make();
    x.map(f)
}

#[ensures(true)]
fn m(c: Bool, x: Result<Int, Int>) -> Result<Int, Int> {
    x.map_err(match c { true => pick(c), false => pick(false) })
}
";
    let first = "not in the first fragment";
    for (f, at, why) in [
        ("viafield", "c.f", format!("a function value: {first}")),
        ("viacall", "make()", format!("a function value: {first}")),
        ("re", "f = make();", format!("assigning a function value: {first}")),
        (
            "m",
            "match c { true => pick(c), false => pick(false) }",
            format!("a function value: {first}"),
        ),
    ] {
        let (m, g) = module(src, f);
        let rs = fragment(&m, g).expect_err(f);
        assert_eq!(&src[rs[0].span.start..rs[0].span.end], at, "{f}: {rs:?}");
        assert_eq!(rs[0].why, why, "{f}");
        assert_eq!(rs[0].hint, hint, "{f}");
        assert!(obligations(&m, g).is_err(), "{f}");
    }
}
