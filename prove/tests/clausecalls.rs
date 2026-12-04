//! H101 (contracts.md B.2 option 3, W7): a call to a contracted function in a clause, or in what
//! the clause unfolds, is the callee's term with its contract assumed, a fact of that clause's own
//! obligations only; each callee `requires` an O4 of the clause at the call, never a fact. The
//! contracts so assumed join the vacuity query. Answers checked by the pinned z3 when `KIO_Z3`
//! names it.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
use prove::{fragment, obligations, Assumption, Kind, Obligation, Scope};

fn module(src: &str, name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(&[("main", src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(src: &str, name: &str) -> Vec<Obligation> {
    let (m, f) = module(src, name);
    let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    assert_eq!(refused, [], "{name}");
    // Never its own contract.
    for o in &os {
        let own = Assumption::Contract { function: name.into() };
        assert!(!o.assumes.contains(&own), "{o:#?}");
    }
    os
}

fn answer(o: &Obligation, want: &str) {
    if let Some(a) = pinned::answer(o) {
        assert_eq!(a, want, "{:?}\n{}", o.kind, o.query);
    }
}

fn kind<'a>(os: &'a [Obligation], k: &Kind) -> &'a Obligation {
    os.iter()
        .find(|o| o.kind == *k)
        .unwrap_or_else(|| panic!("{k:?}: {os:#?}"))
}

fn contract(g: &str) -> Assumption {
    Assumption::Contract { function: g.into() }
}

/// `g` returns 1 by a loop (so its body is never what a proof reads): its contract is.
const POSITIVE: &str = "#[ensures(result > 0)]
fn g(x: Int) -> Int { let mut s = 0; for _i in 0..1 { s = s + 1; } s }

#[ensures(g(x) > 0)]
#[ensures(g(x) > 1)]
fn f(x: Int) -> Int { x }
";

#[test]
fn a_clause_call_assumes_the_callees_contract_and_shows_it() {
    let os = obs(POSITIVE, "f");
    let e0 = kind(&os, &Kind::Ensures(0));
    assert!(e0.assumes.contains(&contract("g")), "{e0:#?}");
    answer(e0, "unsat");
    // `g` returns 1: its contract does not give `> 1`.
    let e1 = kind(&os, &Kind::Ensures(1));
    assert!(e1.assumes.contains(&contract("g")), "{e1:#?}");
    answer(e1, "sat");
    // The contract joins the vacuity query, which holds together.
    assert_eq!(os[0].kind, Kind::Vacuity);
    assert!(os[0].assumes.contains(&contract("g")), "{:#?}", os[0]);
    answer(&os[0], "sat");
    // Without the contract the same clause is not proved (the term is opaque): the fact is what
    // proves it, and the obligation's identity changes with it.
    let bare = POSITIVE.replacen("#[ensures(result > 0)]\n", "", 1);
    let os2 = obs(&bare, "f");
    let e0b = kind(&os2, &Kind::Ensures(0));
    assert!(!e0b.assumes.contains(&contract("g")), "{e0b:#?}");
    answer(e0b, "sat");
    assert_ne!(e0.hash, e0b.hash);
}

const NEEDS: &str = "#[requires(x > 0)]
#[ensures(result > 0)]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[ensures(g(x) > 0)]
#[ensures(x > 0)]
fn f(x: Int) -> Int { x }
";

#[test]
fn a_clause_calls_requires_is_an_o4_never_a_fact() {
    let os = obs(NEEDS, "f");
    let o4 = Kind::ClauseCallRequires {
        callee: "g".into(),
        index: 0,
        requires: false,
        clause: 0,
    };
    let r = kind(&os, &o4);
    assert_eq!(line_col(NEEDS, r.span.start), (5, 11));
    // It rests on nothing of `g`'s: it is what `g`'s contract needs.
    assert!(!r.assumes.contains(&contract("g")), "{r:#?}");
    answer(r, "sat");
    // Ensures 1 is proved from the contract where `g`'s `requires` holds and refuted elsewhere
    // only by a value the real `g` may not return; ensures 2 does not read the O4 as a fact.
    let e1 = kind(&os, &Kind::Ensures(1));
    assert!(!e1.assumes.contains(&contract("g")), "{e1:#?}");
    answer(e1, "sat");
    // In order: the vacuity query, the O4 before ensures 1's O3.
    let at = |k: &Kind| os.iter().position(|o| o.kind == *k).unwrap();
    assert!(at(&o4) < at(&Kind::Ensures(0)));
}

/// `g`'s contract read in `f`'s `requires` says `x < 100`; the body's `x + 1` may not use it.
const SCOPED: &str = "#[ensures(result == (x < 100))]
fn g(x: Int) -> Bool { let mut s = x < 100; for _i in 0..1 { s = s; } s }

#[requires(g(x))]
#[ensures(result > x)]
fn f(x: Int) -> Int { x + 1 }
";

#[test]
fn a_clause_calls_contract_is_never_a_fact_of_the_body_or_another_clause() {
    let os = obs(SCOPED, "f");
    // The body's overflow: the `requires` (`g(x)`) is a fact, `g`'s contract at it is not.
    let o2 = kind(&os, &Kind::NoStop);
    assert!(!o2.assumes.contains(&contract("g")), "{o2:#?}");
    answer(o2, "sat");
    // The vacuity query holds it, and holds together.
    assert!(os[0].assumes.contains(&contract("g")), "{:#?}", os[0]);
    answer(&os[0], "sat");
    // With the same fact stated in a `requires` of its own, the body's `+` is in range.
    let stated = SCOPED.replace("#[requires(g(x))]", "#[requires(g(x) && x < 100)]");
    answer(kind(&obs(&stated, "f"), &Kind::NoStop), "unsat");
}

#[test]
fn a_contradictory_contract_met_only_in_a_clause_is_contradictory() {
    let src = "#[ensures(result != result)]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s; } s }

#[ensures(g(x) > 0)]
fn f(x: Int) -> Int { x }
";
    let os = obs(src, "f");
    assert_eq!(os[0].kind, Kind::Vacuity);
    answer(&os[0], "unsat");
    assert_eq!(os[0].blame.len(), 1, "{:?}", os[0].blame);
    // The clause's own facts contradict too: never `proved`.
    let e0 = kind(&os, &Kind::Ensures(0));
    if let Some(z3) = pinned::z3() {
        let own = Obligation {
            query: e0.facts.clone(),
            ..e0.clone()
        };
        assert_eq!(prove::run(z3, &own, prove::rlimit()).answer, prove::Answer::Unsat);
    }
}

/// W5 through a contract: `f`'s body, unfolded at `x - 1` in its own clause, calls contracted `g`.
const W5: &str = "#[ensures(result == 2 * x)]
fn g(x: Int) -> Int { 2 * x }

#[requires(x > -1000 && x < 1000)]
#[ensures(result == f(x - 1) + 2)]
fn f(x: Int) -> Int { g(x) }
";

#[test]
fn a_function_unfolds_in_its_own_clause_through_a_callees_contract() {
    let os = obs(W5, "f");
    let e0 = kind(&os, &Kind::Ensures(0));
    assert!(e0.assumes.contains(&contract("g")), "{e0:#?}");
    assert!(e0.assumes.contains(&Assumption::Unfold { function: "f".into() }));
    answer(e0, "unsat");
    // A weaker contract: `g`'s body (`2 * x`) is never read, so not proved.
    let weak = W5.replacen("result == 2 * x", "result >= 2 * x", 1);
    answer(kind(&obs(&weak, "f"), &Kind::Ensures(0)), "sat");
}

#[test]
fn a_callee_whose_contract_names_the_function_is_refused_at_the_call() {
    let src = "#[ensures(result == f(x))]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[ensures(g(x) >= 0)]
#[ensures(result == x)]
fn f(x: Int) -> Int { x }
";
    let (m, f) = module(src, "f");
    let rs = fragment(&m, f).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:#?}");
    assert_eq!(line_col(src, rs[0].span.start), (4, 11));
    assert_eq!(rs[0].scope, Scope::Ensures(0));
    assert_eq!(
        rs[0].why,
        "a call to `g`, whose contract names `f`: the clause restates the function it specifies"
    );
    // Ensures 2 is built and proved without it.
    let (os, refused) = obligations(&m, f).unwrap();
    assert_eq!(refused.len(), 1);
    assert!(os.iter().all(|o| o.kind != Kind::Ensures(0)));
    answer(kind(&os, &Kind::Ensures(1)), "unsat");
}

/// A helper the clause unfolds may call a contracted function (it was opaque before H101): the
/// call reads the callee's contract, its `requires` an O4 of the clause.
#[test]
fn a_clause_helper_calling_a_contracted_function_unfolds() {
    let src = "#[requires(x >= 0)]
#[ensures(result >= x)]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 1; } s }

fn h(x: Int) -> Int { g(x) + 1 }

#[requires(x >= 0 && x < 1000)]
#[ensures(h(x) > x)]
fn f(x: Int) -> Int { x }
";
    let os = obs(src, "f");
    let e0 = kind(&os, &Kind::Ensures(0));
    assert!(e0.assumes.contains(&contract("g")), "{e0:#?}");
    assert!(e0.assumes.contains(&Assumption::Unfold { function: "h".into() }));
    answer(e0, "unsat");
    let o4 = Kind::ClauseCallRequires {
        callee: "g".into(),
        index: 0,
        requires: false,
        clause: 0,
    };
    answer(kind(&os, &o4), "unsat");
}

/// A contracted callee whose body unfolds is unfolded, as before H101: its body says more.
#[test]
fn a_contracted_callee_that_unfolds_is_read_by_its_body() {
    let src = "#[ensures(result > 0)]
fn g(x: Int) -> Int { 1 }

#[ensures(g(x) == 1)]
fn f(x: Int) -> Int { x }
";
    let os = obs(src, "f");
    let e0 = kind(&os, &Kind::Ensures(0));
    assert!(!e0.assumes.contains(&contract("g")), "{e0:#?}");
    assert!(e0.assumes.contains(&Assumption::Unfold { function: "g".into() }));
    answer(e0, "unsat");
}

/// A clause call the body already made, at the same arguments on every path, reads nothing more:
/// the body's O1 and contract fact cover it.
#[test]
fn a_clause_call_the_body_made_adds_nothing() {
    let src = "#[requires(x > 0)]
#[ensures(result > 0)]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[requires(x > 0)]
#[ensures(result == g(x))]
fn f(x: Int) -> Int { g(x) }
";
    let os = obs(src, "f");
    assert!(
        !os.iter().any(|o| matches!(o.kind, Kind::ClauseCallRequires { .. })),
        "{os:#?}"
    );
    answer(kind(&os, &Kind::Ensures(0)), "unsat");
}
