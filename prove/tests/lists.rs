//! H97: `map`, `filter`, `all`, `any` with a closure over a `List` (`all`, `any` over `Bytes`).
//! A receiver whose elements the encoder knows is unrolled, element by element in the
//! interpreter's order (`all` stopping at the first `false`, `any` at the first `true`), so an
//! element's stops are obligations only where the run reaches it; any other receiver is read over
//! a bound index, its closure's stops obligations at every element (`map`, `filter`) or refused
//! (`all`, `any`, which may stop first), a closure calling a function refused. With `KIO_Z3` the
//! pinned z3 checks each answer; the replayed counterexamples are in host/tests/prove.rs.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{fragment, obligations, run, Answer, Kind, Obligation, Scope, Stop};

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

fn ensures(os: &[Obligation]) -> Vec<&Obligation> {
    os.iter().filter(|o| matches!(o.kind, Kind::Ensures(_))).collect()
}

#[test]
fn a_known_list_is_unrolled_in_order() {
    let src = "#[ensures(!result)]
fn no() -> Bool { [1, 2].all(|x| x < 2) }

#[ensures(result)]
fn yes() -> Bool { [1, 2].all(|x| x < 2) }

#[ensures(result)]
fn some() -> Bool { [1, 2].any(|x| x > 1) }

#[ensures(result == [10, 20])]
fn order() -> List<Int> { [1, 2].map(|x| x * 10) }

#[ensures(result == [20, 10])]
fn swapped() -> List<Int> { [1, 2].map(|x| x * 10) }

#[ensures(result == [2, 3])]
fn kept() -> List<Int> { [1, 2, 3].filter(|x| x > 1) }

#[ensures(result == [3])]
fn fewer() -> List<Int> { [1, 2, 3].filter(|x| x > 1) }

#[ensures(result == [2, 4])]
fn pushed() -> List<Int> {
    let mut xs: List<Int> = [];
    xs.push(1);
    xs.push(2);
    xs.map(|x| x * 2)
}

fn three() -> List<Int> { [1, 2, 3] }

#[ensures(result)]
fn unfolded() -> Bool { three().all(|x| x > 0) && !three().any(|x| x > 3) }

#[ensures(result && !\"a b\".to_bytes().all(|c| c > 32))]
fn bytes() -> Bool { \"ab\".to_bytes().all(|c| c > 96 && c < 99) }

#[ensures(result == (if c { [2, 3] } else { [4, 5] }))]
fn either(c: Bool) -> List<Int> { let xs = if c { [1, 2] } else { [3, 4] }; xs.map(|x| x + 1) }
";
    for (f, want) in [
        ("no", "unsat"),
        ("yes", "sat"),
        ("some", "unsat"),
        ("order", "unsat"),
        ("swapped", "sat"),
        ("kept", "unsat"),
        ("fewer", "sat"),
        ("pushed", "unsat"),
        ("unfolded", "unsat"),
        ("bytes", "unsat"),
        ("either", "unsat"),
    ] {
        let os = obs(src, f);
        // Unrolled: no quantifier reaches a query.
        assert!(os.iter().all(|o| !o.query.contains("forall")), "{f}");
        for o in ensures(&os) {
            answer(o, want);
        }
    }
}

#[test]
fn an_element_the_run_does_not_reach_has_no_stop() {
    let src = "#[ensures(!result)]
fn all_stops(a: Int) -> Bool { [0, a].all(|x| x + 1 < 1) }

#[ensures(result)]
fn any_stops(a: Int) -> Bool { [1, a].any(|x| x + 1 > 0) }

#[ensures(true)]
fn any_reaches(a: Int) -> Bool { [0, a].any(|x| x + 1 > 5) }

#[ensures(true)]
fn all_reaches(a: Int) -> Bool { [1, a].all(|x| x + 1 > 0) }

#[ensures(true)]
fn third(a: Int) -> List<Int> { [1, 2, a].map(|x| x + 1) }
";
    // Element 0 decides: element 1's `x + 1` runs on no path.
    for f in ["all_stops", "any_stops"] {
        let os = obs(src, f);
        let o2: Vec<&Obligation> = os.iter().filter(|o| o.kind == Kind::NoStop).collect();
        assert_eq!(o2.len(), 2, "{f}");
        for o in &os {
            answer(o, "unsat");
        }
    }
    // Element 0 does not decide: element 1 runs, and overflows at `MAX`.
    for f in ["any_reaches", "all_reaches"] {
        let os = obs(src, f);
        let o2: Vec<&Obligation> = os.iter().filter(|o| o.kind == Kind::NoStop).collect();
        answer(o2[0], "unsat");
        answer(o2[1], "sat");
    }
    // Every element runs under `map`: the third overflows.
    let os = obs(src, "third");
    let o2: Vec<&Obligation> = os.iter().filter(|o| o.kind == Kind::NoStop).collect();
    assert_eq!(o2.len(), 3);
    answer(o2[0], "unsat");
    answer(o2[1], "unsat");
    answer(o2[2], "sat");
}

#[test]
fn an_unknown_list_is_read_over_an_index() {
    let src = "#[ensures(xs.map(|x| x + 1).len() == xs.len())]
fn len_map(xs: List<Int>) -> Int { 0 }

#[ensures(result == xs.len())]
fn len_body(xs: List<Int>) -> Int { xs.map(|x| x + 1).len() }

#[ensures(xs.filter(|x| x > 0).len() <= xs.len())]
fn at_most(xs: List<Int>) -> Int { 0 }

#[ensures(xs.filter(|x| x > 0).len() == xs.len())]
fn same(xs: List<Int>) -> Int { 0 }

#[ensures(xs.map(|x| x * 2) == xs)]
fn doubled(xs: List<Int>) -> Int { 0 }

#[requires(xs.len() > 0 && xs.all(|x| x > 0))]
#[ensures(result > 0)]
fn first(xs: List<Int>) -> Int { xs[0] }

#[requires(xs.len() > 1)]
#[ensures(result == xs.any(|x| x > 3))]
fn any_one(xs: List<Int>) -> Bool { xs[1] > 3 }

#[ensures(result)]
fn bytes(b: Bytes) -> Bool { b.all(|c| c >= 0 && c < 256) }

#[ensures(result == xs.all(|y| y > k))]
fn dual(xs: List<Int>, k: Int) -> Bool { !xs.any(|x| x <= k) }

#[ensures(!(b.len() > 0 && b[0] == 47) || result)]
fn slash(b: Bytes) -> Bool { b.any(|c| c == 47) }
";
    // The closure's `x + 1` stops at `MAX` (an O4 here, as in any clause); the length is the list's.
    let os = obs(src, "len_map");
    assert_eq!(
        kinds(src, &os),
        [
            (
                Kind::ClauseStop {
                    requires: false,
                    index: 0
                },
                Stop::Overflow,
                "+".into()
            ),
            (Kind::Ensures(0), Stop::Overflow, src[..src.find('\n').unwrap()].into())
        ]
    );
    answer(&os[0], "sat");
    answer(&os[1], "unsat");
    let os = obs(src, "len_body");
    assert_eq!(os[0].kind, Kind::NoStop);
    answer(&os[0], "sat");
    answer(&os[1], "unsat");
    answer(ensures(&obs(src, "at_most"))[0], "unsat");
    // Nothing says what `filter` keeps: never proved.
    answer(ensures(&obs(src, "same"))[0], "sat");
    answer(ensures(&obs(src, "doubled"))[0], "sat");
    for f in ["first", "bytes", "dual", "slash"] {
        for o in obs(src, f) {
            answer(&o, if o.kind == Kind::Vacuity { "sat" } else { "unsat" });
        }
    }
    // `xs[1] > 3` does not decide `any`.
    answer(ensures(&obs(src, "any_one"))[0], "sat");
}

#[test]
fn a_stop_at_every_element_assumes_only_that_elements_earlier_checks() {
    let src = "#[requires(xs.len() == 3 && xs[0] == 0 && xs[1] == 0)]
fn third(xs: List<Int>) -> List<Int> { xs.map(|x| x + 1) }

#[requires(xs.len() < 4)]
fn twice(xs: List<Int>, k: Int) -> List<Int> { xs.map(|x| if x < 10 && x > -10 { x * 3 * k } else { 0 }) }

#[requires(k < 100 && k > -100)]
fn small(xs: List<Int>, k: Int) -> List<Int> { xs.map(|x| if x < 10 && x > -10 { x * k } else { 0 }) }

#[requires(xs.len() > 0)]
fn capture(xs: List<Int>, k: Int) -> List<Int> { xs.filter(|x| x > k + 1) }
";
    let os = obs(src, "third");
    let o2: Vec<&Obligation> = os.iter().filter(|o| o.kind == Kind::NoStop).collect();
    assert_eq!(o2.len(), 1);
    answer(o2[0], "sat");
    // `x * 3` is in range wherever the branch runs; `* k` is not.
    let os = obs(src, "twice");
    let o2: Vec<(String, &Obligation)> = (os.iter())
        .filter(|o| o.kind == Kind::NoStop)
        .map(|o| (src[o.span.start..o.span.end].to_string(), o))
        .collect();
    assert_eq!(
        o2.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        ["-10", "*", "*"]
    );
    answer(o2[0].1, "unsat");
    answer(o2[1].1, "unsat");
    answer(o2[2].1, "sat");
    for o in obs(src, "small") {
        answer(&o, if o.kind == Kind::Vacuity { "sat" } else { "unsat" });
    }
    // A capture's arithmetic runs at each element, so only for a list that has one.
    let os = obs(src, "capture");
    assert_eq!(kinds(src, &os)[1].2, "+");
    answer(&os[1], "sat");
}

#[test]
fn a_closure_that_calls_or_may_be_skipped_stopping_is_refused_over_an_unknown_list() {
    let src = "fn pos(x: Int) -> Bool { x > 0 }

#[ensures(true)]
fn call(xs: List<Int>) -> Bool { xs.all(|x| pos(x)) }

#[ensures(true)]
fn named(xs: List<Int>) -> List<Int> { xs.filter(pos) }

#[ensures(true)]
fn stop(xs: List<Int>) -> Bool { xs.any(|x| x + 1 > 0) }

#[ensures(result == 0)]
#[ensures(xs.all(|x| x + 1 > 0))]
fn clause(xs: List<Int>) -> Int { 0 }

#[ensures(result)]
fn known() -> Bool { [1, 2].all(|x| pos(x + 1)) }
";
    let hint = "give the list a known length (a literal or `push`es), or keep the closure to comparisons, `&&`, `||` and built-ins that cannot stop; else keep the function `tested`";
    let why = "an element's call or stop under a quantifier is not an obligation a proof can pin";
    for (f, at, what) in [
        (
            "call",
            "xs.all(|x| pos(x))",
            "`.all()` over a list of unknown length, its closure calls `pos`",
        ),
        (
            "named",
            "xs.filter(pos)",
            "`.filter()` over a list of unknown length, its closure calls `pos`",
        ),
        (
            "stop",
            "xs.any(|x| x + 1 > 0)",
            "`.any()` over a list of unknown length, its closure can stop (no overflow)",
        ),
    ] {
        let (m, g) = module(src, f);
        // The fragment admits it; the encoder, which knows the length is unknown, refuses it.
        assert_eq!(fragment(&m, g), Ok(()), "{f}");
        let rs = obligations(&m, g).expect_err(f);
        assert_eq!(rs.len(), 1, "{f}: {rs:?}");
        assert_eq!(&src[rs[0].span.start..rs[0].span.end], at, "{f}");
        assert_eq!(rs[0].why, format!("{what}: {why}"), "{f}");
        assert_eq!(rs[0].hint, hint);
        assert_eq!(rs[0].scope, Scope::Body);
    }
    // In an `ensures`, only that clause.
    let (m, g) = module(src, "clause");
    let (os, rs) = obligations(&m, g).expect("the body is in the fragment");
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].scope, Scope::Ensures(1));
    assert_eq!(
        kinds(src, &os),
        [(Kind::Ensures(0), Stop::Overflow, "#[ensures(result == 0)]".into())]
    );
    answer(&os[0], "unsat");
    // Over a known list, the call is a call at each element.
    for o in obs(src, "known") {
        answer(&o, "unsat");
    }
}

#[test]
fn a_quantified_query_at_its_limit_is_unknown_and_the_same_twice() {
    let src = "#[requires(xs.len() > 2 && xs.all(|x| x > y))]
#[ensures(result > y)]
fn hard(xs: List<Int>, y: Int) -> Int { xs[2] }
";
    let Some(s) = pinned::z3() else { return };
    let os = obs(src, "hard");
    let o = ensures(&os)[0];
    assert!(o.query.contains("forall"));
    answer(o, "unsat");
    let a = run(s, o, 200);
    assert!(matches!(a.answer, Answer::Unknown(_)), "{a:?}");
    assert_eq!(a, run(s, o, 200));
}

#[test]
fn a_map_or_filter_is_a_function_of_every_value_its_closure_reads() {
    // One function per closure body, applied to the list and the values the body reads: an inner
    // `map` under an outer quantifier differs with the outer element it reads.
    let src = "#[ensures(result.len() < 2 || result[0] == result[1])]
fn nested(xss: List<List<Int>>, ys: List<Int>) -> List<List<Int>> { xss.map(|xs| ys.map(|y| y + xs.len())) }

#[ensures(xs.filter(|x| x > a) == xs.filter(|x| x > b))]
fn captures(xs: List<Int>, a: Int, b: Int) -> Int { 0 }

#[ensures(xs.filter(|x| x > a) == xs.filter(|y| y > a))]
fn same(xs: List<Int>, a: Int) -> Int { 0 }

#[ensures(result == xss.map(|ys| ys.all(|y| y > 0)))]
fn inner(xss: List<List<Int>>) -> List<Bool> { xss.map(|xs| xs.all(|x| x > 0)) }
";
    for f in ["nested", "captures"] {
        let os = obs(src, f);
        let o = ensures(&os)[0];
        if let Some(a) = pinned::answer(o) {
            assert_ne!(a, "unsat", "{f}\n{}", o.query);
        }
    }
    answer(ensures(&obs(src, "same"))[0], "unsat");
    // An inner quantifier's names are its own: the same body is the same function.
    answer(ensures(&obs(src, "inner"))[0], "unsat");
}

#[test]
fn a_closure_key_names_the_element_and_each_capture_by_role() {
    // Review C1: the element and a capture swapped are another function, never one.
    let src = "#[ensures(result)]
fn map_swap(xs: List<Int>, k: Int) -> Bool { xs.map(|x| x < k) == xs.map(|x| k < x) }

#[ensures(result)]
fn filter_swap(xs: List<Int>, k: Int) -> Bool { xs.filter(|x| x < k) == xs.filter(|x| k < x) }

#[ensures(result)]
fn nested_swap(xss: List<List<Int>>, k: Int) -> Bool {
    xss.map(|xs| xs.map(|x| x < k)) == xss.map(|xs| xs.map(|x| k < x))
}
";
    for f in ["map_swap", "filter_swap", "nested_swap"] {
        let os = obs(src, f);
        let o = ensures(&os)[0];
        if let Some(a) = pinned::answer(o) {
            assert_ne!(a, "unsat", "{f}\n{}", o.query);
        }
    }
    // Two bodies that are one body up to the element's name and which values they capture (each
    // capture an argument, numbered where it first appears) share a function; whatever is shared
    // (a closed part such as `k * 2` is an argument too), the solver proves two equal only when
    // they are.
    let bodies = [
        "|x| x - k",
        "|y| y - k",
        "|x| k - x",
        "|x| x - j",
        "|x| j - x",
        "|x| x * 2 + k",
        "|y| y * 2 + k",
        "|x| k * 2 + x",
        "|x| x + x",
        "|x| x + k",
        "|x| k + x",
        "|x| k - j",
        "|x| j - k",
        "|x| x - k - j",
        "|x| x - j - k",
    ];
    // The body with the element as `x`; with `roles`, each capture as `c0`, `c1`, ..
    let norm = |b: &str, roles: bool| {
        let p = &b[1..2];
        let mut caps: Vec<&str> = Vec::new();
        (b[4..].split(' '))
            .map(|t| match t {
                _ if t == p => "x".to_string(),
                "k" | "j" if roles => {
                    if !caps.contains(&t) {
                        caps.push(t);
                    }
                    format!("c{}", caps.iter().position(|c| *c == t).unwrap())
                }
                _ => t.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    for a in bodies {
        for b in bodies {
            let src =
                format!("#[ensures(xs.map({a}) == xs.map({b}))]\nfn f(xs: List<Int>, k: Int, j: Int) -> Int {{ 0 }}\n");
            let os = obs(&src, "f");
            let o = ensures(&os)[0];
            let funs = o.query.matches("(declare-fun").count();
            if norm(a, true) == norm(b, true) {
                assert_eq!(funs, 1, "{a} / {b}\n{}", o.query);
            }
            // Shared or not, never proved equal unless they are (`x + k` is `k + x`).
            let commuted = [a, b] == ["|x| x + k", "|x| k + x"] || [b, a] == ["|x| x + k", "|x| k + x"];
            if let Some(got) = pinned::answer(o) {
                assert!(
                    got != "unsat" || commuted || norm(a, false) == norm(b, false),
                    "{a} / {b}\n{}",
                    o.query
                );
                if norm(a, false) == norm(b, false) {
                    assert_eq!(got, "unsat", "{a} / {b}\n{}", o.query);
                }
            }
        }
    }
}
