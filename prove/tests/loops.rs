//! H102: loops in the proof (contracts.md B.5). An invariant is checked on entry (O5) and after one
//! iteration from a havocked head where it and the condition hold (O6); every local a loop assigns
//! is fresh at its head; after it the normal exit joins each `break`; a loop with no invariant is
//! havoc. Each obligation names the invariants its query states (`Assumption::Invariant`), so the
//! caller can make a `proved` resting on an unproved loop `unknown`.
//!
//! Answers are checked by the pinned z3 when `KIO_Z3` names it.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{identity, obligations, Assumption, Kind, Obligation, Source};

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

/// The loops (`L`) whose invariants `o`'s query states.
fn rests(o: &Obligation) -> Vec<u32> {
    let mut out: Vec<u32> = (o.assumes.iter())
        .filter_map(|a| match a {
            Assumption::Invariant { r#loop, .. } => Some(*r#loop),
            _ => None,
        })
        .collect();
    out.dedup();
    out
}

fn one<'a>(os: &'a [Obligation], kind: &Kind) -> &'a Obligation {
    let all: Vec<&Obligation> = os.iter().filter(|o| o.kind == *kind).collect();
    assert_eq!(
        all.len(),
        1,
        "{kind:?} in {:#?}",
        os.iter().map(|o| &o.kind).collect::<Vec<_>>()
    );
    all[0]
}

fn answer(o: &Obligation, want: &str) {
    if let Some(a) = pinned::answer(o) {
        assert!(a.starts_with(want), "{:?}: {a}\n{}", o.kind, o.query);
    }
}

const ENTRY: Kind = Kind::InvariantEntry { r#loop: 1, index: 0 };
const KEPT: Kind = Kind::InvariantKept { r#loop: 1, index: 0 };

fn count(inv: &str) -> String {
    format!(
        "#[requires(0 <= n)]
#[ensures(result == n)]
fn count(n: Int) -> Int {{
    let mut c = 0;
    #[invariant({inv})]
    for i in 0..n {{
        c += 1;
    }}
    c
}}
fn main() {{}}"
    )
}

#[test]
fn a_counter_is_proved_and_rests_on_its_loop() {
    let os = obs(&count("c == i"), "count");
    answer(one(&os, &ENTRY), "unsat");
    answer(one(&os, &KEPT), "unsat");
    let e = one(&os, &Kind::Ensures(0));
    answer(e, "unsat");
    assert_eq!(rests(e), [1]);
    assert_eq!(rests(one(&os, &ENTRY)), Vec::<u32>::new());
    assert_eq!(rests(one(&os, &KEPT)), [1]);
}

#[test]
fn what_an_obligation_rests_on_is_every_loop_before_it() {
    let src = "#[requires(0 <= n && n <= 100)]
#[ensures(result == n)]
fn two(n: Int) -> Int {
    let mut c = 0;
    #[invariant(c == i)]
    for i in 0..n {
        c += 1;
    }
    let mut k = 0;
    #[invariant(k == i)]
    for i in 0..n {
        k += 1;
    }
    c
}
fn main() {}";
    let os = obs(src, "two");
    assert_eq!(rests(one(&os, &ENTRY)), Vec::<u32>::new());
    assert_eq!(rests(one(&os, &Kind::InvariantEntry { r#loop: 2, index: 0 })), [1]);
    assert_eq!(rests(one(&os, &Kind::InvariantKept { r#loop: 2, index: 0 })), [1, 2]);
    let e = one(&os, &Kind::Ensures(0));
    assert_eq!(rests(e), [1, 2]);
    answer(e, "unsat");
    // The vacuity query states each head fact, named for an unsat core.
    let v = one(&os, &Kind::Vacuity);
    let named: Vec<&Source> = v
        .blame
        .iter()
        .filter(|s| matches!(s, Source::Invariant { .. }))
        .collect();
    assert_eq!(named.len(), 2, "{:?}", v.blame);
}

#[test]
fn every_local_the_loop_assigns_is_fresh_and_no_other() {
    // `xs.push` and an assignment in a nested branch and loop are havoc; `k` is not.
    let src = "#[requires(0 <= n && n <= 100)]
#[ensures(result == k0)]
#[ensures(xs0.len() == 0)]
fn h(n: Int, k0: Int, xs0: List<Int>) -> Int {
    let k = k0;
    let mut xs = xs0;
    let mut t = 0;
    for i in 0..n {
        if i > 3 {
            for j in 0..2 { t += j; }
        } else {
            xs.push(i);
        }
    }
    k
}
fn main() {}";
    let os = obs(src, "h");
    answer(one(&os, &Kind::Ensures(0)), "unsat");
    answer(one(&os, &Kind::Ensures(1)), "sat");
}

#[test]
fn a_break_carries_its_own_state_past_the_loop() {
    let src = "#[ensures(result == 10)]
fn brk() -> Int {
    let mut i = 0;
    #[invariant(i <= 10)]
    while i < 10 {
        if i == 5 {
            break;
        }
        i += 1;
    }
    i
}
#[ensures(result <= 10)]
fn brk2() -> Int {
    let mut i = 0;
    #[invariant(i <= 10)]
    while i < 10 {
        if i == 5 {
            break;
        }
        i += 1;
    }
    i
}
fn main() {}";
    // Read as `inv && !cond` alone, the exit would prove `result == 10`.
    answer(one(&obs(src, "brk"), &Kind::Ensures(0)), "sat");
    answer(one(&obs(src, "brk2"), &Kind::Ensures(0)), "unsat");
}

#[test]
fn a_continue_is_checked_as_a_back_edge() {
    let src = "#[requires(0 <= n && n <= 10)]
fn cont(n: Int) -> Int {
    let mut c = 0;
    #[invariant(c <= 2)]
    for i in 0..n {
        if i == 3 {
            c += 5;
            continue;
        }
    }
    c
}
fn main() {}";
    let os = obs(src, "cont");
    answer(one(&os, &ENTRY), "unsat");
    answer(one(&os, &KEPT), "sat");
}

#[test]
fn an_invariant_is_no_range_fact_and_its_stops_are_checked() {
    let src = "#[requires(c0 >= 0)]
#[ensures(result < 9223372036854775807)]
fn norange(c0: Int, n: Int) -> Int {
    let mut c = c0;
    #[invariant(c + 1 > c)]
    for i in 0..n {
        c = c;
    }
    c
}
fn main() {}";
    let os = obs(src, "norange");
    answer(one(&os, &Kind::Ensures(0)), "sat");
    let stops: Vec<&Obligation> = os
        .iter()
        .filter(|o| matches!(o.kind, Kind::InvariantStop { .. }))
        .collect();
    assert_eq!(stops.len(), 2, "on entry and at the back edge");
    answer(stops[0], "sat");
}

#[test]
fn an_invariants_text_is_a_line_of_the_hash() {
    let os = obs(&count("c == i"), "count");
    let e = one(&os, &Kind::Ensures(0));
    let a = e
        .assumes
        .iter()
        .find(|a| matches!(a, Assumption::Invariant { .. }))
        .unwrap();
    let (m, _) = module(&count("c == i"), "count");
    assert_eq!(identity(&m, a), "invariant count 1.1 c == i\n");
    // `(c == i)` lowers as `c == i`: the same query, another hash.
    let other = obs(&count("(c == i)"), "count");
    let e2 = one(&other, &Kind::Ensures(0));
    assert_eq!(e.query, e2.query);
    assert_ne!(e.hash, e2.hash);
}

#[test]
fn loops_outside_the_body_stay_refused() {
    // A helper the body unfolds is opaque for its loop; its result is then any value.
    let src = "fn g(n: Int) -> Int {
    let mut i = 0;
    while i < n { i += 1; }
    i
}
#[requires(n >= 0 && n <= 10)]
#[ensures(result == n)]
fn f(n: Int) -> Int { g(n) }
fn main() {}";
    let os = obs(src, "f");
    let e = one(&os, &Kind::Ensures(0));
    assert!(
        e.assumes.contains(&Assumption::Opaque { call: "g".into() }),
        "{:?}",
        e.assumes
    );
    answer(e, "sat");
}

#[test]
fn an_invariant_calling_its_function_is_refused() {
    let src = "#[requires(0 <= n && n <= 10)]
#[ensures(result == n)]
fn f(n: Int) -> Int {
    let mut c = 0;
    #[invariant(c <= f(n))]
    for i in 0..n {
        c += 1;
    }
    c
}
fn main() {}";
    let (m, f) = module(src, "f");
    let rs = obligations(&m, f).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(
        rs[0].why,
        "a call to `f` in its own invariant: the proof would assume what it proves"
    );
}

#[test]
fn an_ensures_of_a_function_that_never_returns_is_refused_not_a_panic() {
    // Review M1: no path returns (`loop` with no `break`, `while true`): each `ensures` holds of
    // no run, so it is refused with the reason, and the body's obligations are still posed.
    for (src, name) in [
        (
            "#[ensures(result == 1)]
fn y3(n: Int) -> Int {
    let mut k = 0;
    loop {
        k += 1;
    }
}
fn main() {}",
            "y3",
        ),
        (
            "#[ensures(result == 1)]
fn y1(n: Int) -> Int {
    let mut k = 0;
    while true {
        k += 0;
    }
    2
}
fn main() {}",
            "y1",
        ),
    ] {
        let (m, f) = module(src, name);
        let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{r:?}"));
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].why, prove::NEVER_RETURNS.0);
        assert!(!os.iter().any(|o| matches!(o.kind, Kind::Ensures(_))));
        assert!(os.iter().any(|o| o.kind == Kind::NoStop), "{name}");
    }
}

#[test]
fn an_on_entry_line_hashes_its_invariants_text() {
    // Review I1: `c == i` and `i == c` at entry are the same term (`0 == 0`); the hash differs.
    let a = obs(&count("c == i"), "count");
    let b = obs(&count("i == c"), "count");
    let (ea, eb) = (one(&a, &ENTRY), one(&b, &ENTRY));
    assert_ne!(ea.hash, eb.hash);
    assert!(ea.assumes.is_empty(), "an O5 rests on no loop: {:?}", ea.assumes);
}
