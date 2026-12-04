//! H94: `List` as sequences, `Str` and `Bytes` as strings of bytes. A literal reaches a query as
//! byte codes only; each stop (index, slice, character boundary) is an obligation, a fact only
//! after it and never from a clause; `Str` order is byte order. With `KIO_Z3` the pinned z3
//! checks each answer; the replayed counterexamples are in host/tests/prove.rs.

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

/// Each obligation's kind and stop.
fn kinds(os: &[Obligation]) -> Vec<(Kind, Stop)> {
    os.iter().map(|o| (o.kind.clone(), o.stop)).collect()
}

#[test]
fn len_counts_bytes() {
    let src = "#[ensures(result == 2)]
fn two() -> Int { \"é\".len() }

#[ensures(result == 1)]
fn one() -> Int { \"é\".len() }

#[ensures(result == 6)]
fn six() -> Int { let s = \"日本\"; s.len() }
";
    answer(&obs(src, "two")[0], "unsat");
    answer(&obs(src, "one")[0], "sat");
    answer(&obs(src, "six")[0], "unsat");
}

#[test]
fn no_literal_text_reaches_a_query() {
    let src = "#[ensures(result)]
fn f(s: Str) -> Bool { s != \"secret-text\" || s.starts_with(\"secret\") }
";
    let os = obs(src, "f");
    for o in &os {
        for w in ["secret", "text", "\"s", "\"t"] {
            assert!(!o.query.contains(w), "{w}\n{}", o.query);
        }
        // `s` is 115, `-` 45: each byte as a code.
        assert!(o.query.contains("(str.from_code 115)") && o.query.contains("(str.from_code 45)"));
    }
    answer(&os[0], "unsat");
}

#[test]
fn str_order_is_byte_order() {
    let src = "#[ensures(result)]
fn lt() -> Bool { \"B\" < \"a\" && \"ab\" > \"a\" && \"é\" > \"z\" && \"a\" <= \"a\" }

#[ensures(!result)]
fn ge() -> Bool { \"B\" < \"a\" }
";
    answer(&obs(src, "lt")[0], "unsat");
    answer(&obs(src, "ge")[0], "sat");
}

#[test]
fn find_and_contains_of_the_empty_string() {
    let src = "#[ensures(s.find(\"\") == Some(0) && s.contains(\"\") && s.starts_with(\"\") && s.ends_with(\"\"))]
fn f(s: Str) -> Int { 0 }

#[ensures(result.is_none() || result == Some(0))]
fn g(s: Str) -> Option<Int> { s.find(\"\") }

#[ensures(b.find(\"\".to_bytes()) == Some(0))]
fn h(b: Bytes) -> Int { 0 }
";
    answer(&obs(src, "f")[0], "unsat");
    answer(&obs(src, "g")[0], "unsat");
    answer(&obs(src, "h")[0], "unsat");
}

#[test]
fn strip_prefix_and_suffix_and_concatenation() {
    let src = "#[ensures(result == Some(s))]
fn f(s: Str) -> Option<Str> { (\"ab\" + s).strip_prefix(\"ab\") }

#[ensures(result == Some(s))]
fn g(s: Str) -> Option<Str> { let mut t = s; t += \"é\"; t.strip_suffix(\"é\") }

#[ensures(result.len() == s.len() + 1)]
fn h(s: Str) -> Str { s + \"x\" }
";
    answer(&obs(src, "f")[0], "unsat");
    answer(&obs(src, "g")[0], "unsat");
    let os = obs(src, "h");
    answer(os.last().unwrap(), "unsat");
}

#[test]
fn each_stop_is_an_obligation_at_its_span() {
    let src = "#[ensures(true)]
fn f(s: Str, b: Bytes, xs: List<Int>, i: Int) -> Int {
    let t = s.slice(0, i);
    let c = b.slice(0, i);
    let x = xs[i];
    b[i] + b[i]
}
";
    let os = obs(src, "f");
    let ks = kinds(&os);
    assert_eq!(
        ks,
        [
            (Kind::NoStop, Stop::Slice),
            (Kind::NoStop, Stop::Boundary),
            (Kind::NoStop, Stop::Slice),
            (Kind::NoStop, Stop::Index),
            (Kind::NoStop, Stop::Index),
            (Kind::NoStop, Stop::Index),
            (Kind::NoStop, Stop::Overflow),
            (Kind::Ensures(0), Stop::Overflow),
        ]
    );
    // Not one is assumed: each can stop on some input.
    for o in &os[..5] {
        answer(o, "sat");
    }
    // The second `b[i]` runs only after the first passed; a byte is at most 255.
    answer(&os[5], "unsat");
    answer(&os[6], "unsat");
}

#[test]
fn a_stop_is_a_fact_after_its_obligation_and_never_from_a_clause() {
    let src = "#[requires(xs[0] > 0)]
#[ensures(result > 0)]
fn f(xs: List<Int>) -> Int { xs[0] }

#[ensures(true)]
fn g(xs: List<Int>, i: Int) -> Int { let a = xs[i]; xs[i] }
";
    let os = obs(src, "f");
    let req = Kind::ClauseStop {
        requires: true,
        index: 0,
    };
    assert_eq!(
        kinds(&os),
        [
            (Kind::Vacuity, Stop::Overflow),
            (req, Stop::Index),
            (Kind::NoStop, Stop::Index),
            (Kind::Ensures(0), Stop::Overflow)
        ]
    );
    // `f([])` stops in the body when contracts are off: the clause's read is no fact.
    answer(&os[1], "sat");
    answer(&os[2], "sat");
    answer(&os[3], "unsat");
    let os = obs(src, "g");
    answer(&os[0], "sat");
    // The second read runs only after the first passed.
    answer(&os[1], "unsat");
}

#[test]
fn slices_need_bounds_then_character_boundaries() {
    let src = "#[requires(s.len() >= 1)]
#[ensures(result.len() == 1)]
fn two_byte(s: Str) -> Str { s.slice(0, 1) }

#[requires(s.starts_with(\"a\"))]
#[ensures(result == \"a\")]
fn ascii(s: Str) -> Str { s.slice(0, 1) }

#[requires(b.len() >= 1)]
#[ensures(result.len() == 1)]
fn bytes(b: Bytes) -> Bytes { b.slice(0, 1) }
";
    let os = obs(src, "two_byte");
    assert_eq!(os[1].stop, Stop::Slice);
    answer(&os[1], "unsat");
    // A two-byte first character: off a boundary.
    assert_eq!(os[2].stop, Stop::Boundary);
    answer(&os[2], "sat");
    // Where a stop could have been, the clause still holds of the value returned.
    answer(os.last().unwrap(), "unsat");
    for o in obs(src, "ascii") {
        answer(&o, if o.kind == Kind::Vacuity { "sat" } else { "unsat" });
    }
    // `Bytes` has no boundary to keep.
    let os = obs(src, "bytes");
    assert!(os.iter().all(|o| o.stop != Stop::Boundary));
    for o in &os[1..] {
        answer(o, "unsat");
    }
}

#[test]
fn list_literals_push_contains_and_equality() {
    let src = "struct P { x: Int, n: Str }

#[ensures(result)]
fn eqs(a: P, b: P) -> Bool { [a, b] == [a, b] && [a] != [a, b] && [a, b].contains(b) }

#[ensures(result == [1, 2, 3] && result.len() == 3)]
fn pushes() -> List<Int> { let mut xs = [1]; xs.push(2); xs.push(3); xs }

#[ensures(true)]
fn past(a: Int, b: Int) -> Int { [a, b][2] }

#[ensures(result == (a == b))]
fn same(a: List<P>, b: List<P>) -> Bool { a == b }
";
    answer(obs(src, "eqs").last().unwrap(), "unsat");
    for o in obs(src, "pushes") {
        answer(&o, "unsat");
    }
    let os = obs(src, "past");
    assert_eq!((os[0].kind.clone(), os[0].stop), (Kind::NoStop, Stop::Index));
    answer(&os[0], "sat");
    answer(obs(src, "same").last().unwrap(), "unsat");
}

#[test]
fn equality_on_a_list_of_floats_stays_refused() {
    let src = "#[ensures(result)]
fn f(a: List<Float>) -> Bool { a == a }

#[ensures(result)]
fn g(a: List<Float>, x: Float) -> Bool { a.contains(x) }
";
    for name in ["f", "g"] {
        let (m, f) = module(src, name);
        let rs = fragment(&m, f).expect_err("refused");
        assert_eq!(rs.len(), 1, "{rs:?}");
        assert!(rs[0].why.contains("which holds a `Float`"), "{}", rs[0].why);
    }
}

#[test]
fn rfind_split_trim_and_to_str_stay_refused() {
    let src = "#[ensures(true)]
fn f(s: Str, b: Bytes) -> Int {
    let a = s.rfind(\"x\");
    let c = s.split(\";\");
    let d = s.trim();
    let e = b.to_str();
    let g = b.try_to_str();
    let h = s.replace(\"a\", \"b\");
    let i = s.to_lowercase();
    0
}
";
    let (m, f) = module(src, "f");
    let rs = fragment(&m, f).expect_err("refused");
    let forms: Vec<&str> = rs.iter().map(|r| r.why.split(':').next().unwrap()).collect();
    assert_eq!(
        forms,
        [
            "`.rfind()` on `Str`",
            "`.split()` on `Str`",
            "`.trim()` on `Str`",
            "`.to_str()` on `Bytes`",
            "`.try_to_str()` on `Bytes`",
            "`.replace()` on `Str`",
            "`.to_lowercase()` on `Str`",
        ]
    );
}

#[test]
fn a_length_is_below_2_60_where_a_run_holds_the_value() {
    const LEN: &str = "1152921504606846976";
    let src = "#[ensures(result > 0)]
fn l(xs: List<Int>) -> Int { xs.len() + 1 }

#[ensures((s + t).len() >= 0)]
fn clause_only(s: Str, t: Str) -> Int { 0 }

#[ensures(result > 0)]
fn body(s: Str, t: Str) -> Int { let u = s + t; u.len() + 1 }
";
    let os = obs(src, "l");
    assert_eq!(os[0].query.matches(LEN).count(), 1, "{}", os[0].query);
    answer(&os[0], "unsat");
    // A concatenation only a clause states holds no memory: no bound on it.
    let os = obs(src, "clause_only");
    assert_eq!(os[0].query.matches(LEN).count(), 0, "{}", os[0].query);
    // The body's holds it on its path.
    let os = obs(src, "body");
    assert!(os[0].query.contains(&format!("{LEN})")), "{}", os[0].query);
    answer(&os[0], "unsat");
}
