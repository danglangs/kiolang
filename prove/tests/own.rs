//! H98 (contracts.md W5): a function named in its own clause at other arguments than its
//! parameters is unfolded there, its operators O4s of the clause; never read through its own
//! contract. At its parameters, or with a body that cannot be unfolded, the call stays refused.
//! Answers checked by the pinned z3 when `KIO_Z3` names it.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
use prove::{fragment, helpers, obligations, Assumption, Kind, Obligation, Scope};

fn module(src: &str, name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(&[("main", src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(src: &str, name: &str) -> Vec<Obligation> {
    let (m, f) = module(src, name);
    let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    assert_eq!(refused, [], "{name}");
    // Never its own contract: only its body, unfolded.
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

/// The refusals of `name`'s proof: (line, col, why, scope).
fn refused(src: &str, name: &str) -> Vec<(usize, usize, String, Scope)> {
    let (m, f) = module(src, name);
    let rs = fragment(&m, f).expect_err("refused");
    let rs = rs.into_iter().map(|r| {
        let (l, c) = line_col(src, r.span.start);
        (l, c, r.why, r.scope)
    });
    rs.collect()
}

const SHIFT: &str = "#[ensures(result == f(x - 1) + 1)]
fn f(x: Int) -> Int { x + 5 }
";

#[test]
fn a_clause_at_other_arguments_unfolds_the_body_and_proves_a_true_relation() {
    let os = obs(SHIFT, "f");
    let unfold = Assumption::Unfold { function: "f".into() };
    let e0 = kind(&os, &Kind::Ensures(0));
    assert_eq!(e0.assumes, [unfold], "{e0:#?}");
    answer(e0, "unsat");
    // The clause's `x - 1`, the unfolded `x + 5` and the `+ 1` are each an O4 of the clause, at
    // their own operators (the unfolded one at the body's `+`).
    let stops: Vec<(usize, usize)> = (os.iter())
        .filter(|o| {
            matches!(
                o.kind,
                Kind::ClauseStop {
                    requires: false,
                    index: 0
                }
            )
        })
        .map(|o| line_col(SHIFT, o.span.start))
        .collect();
    assert_eq!(stops, [(1, 25), (2, 25), (1, 30)], "{os:#?}");
    let (m, f) = module(SHIFT, "f");
    assert_eq!(helpers(&m, f).unwrap().unfold, [f]);
}

#[test]
fn a_false_relation_is_refuted() {
    let src = SHIFT.replace("x + 5", "x * 2");
    let os = obs(&src, "f");
    answer(kind(&os, &Kind::Ensures(0)), "sat");
}

/// Assuming `f`'s own contract at `x + 1` would prove ensures 2 from ensures 1 (induction without
/// a measure). Unfolded, both are false at `x = 5` and `x = 4`.
#[test]
fn a_circular_clause_is_never_proved() {
    let src = "#[ensures(result == 0)]
#[ensures(f(x + 1) == 0)]
fn f(x: Int) -> Int { if x == 5 { 1 } else { 0 } }
";
    let os = obs(src, "f");
    answer(kind(&os, &Kind::Ensures(0)), "sat");
    answer(kind(&os, &Kind::Ensures(1)), "sat");
    // With the step made true, ensures 2 holds by the body alone.
    let ok = src.replace("x == 5", "x == 5 && x > 9");
    let os = obs(&ok, "f");
    answer(kind(&os, &Kind::Ensures(0)), "unsat");
    answer(kind(&os, &Kind::Ensures(1)), "unsat");
}

#[test]
fn an_unfolded_operator_that_overflows_is_an_o4_of_the_clause() {
    let src = "#[requires(x < 9223372036854775807)]
#[ensures(f(x + 1) > result)]
fn f(x: Int) -> Int { x + 1 }
";
    let os = obs(src, "f");
    let e0 = Kind::ClauseStop {
        requires: false,
        index: 0,
    };
    let stops: Vec<&Obligation> = os.iter().filter(|o| o.kind == e0).collect();
    // The clause's `x + 1` is in range under the `requires`; the body's `+` at `x + 1` overflows
    // at `x = MAX - 1`.
    assert_eq!(line_col(src, stops[0].span.start), (2, 15));
    answer(stops[0], "unsat");
    assert_eq!(line_col(src, stops[1].span.start), (3, 25));
    answer(stops[1], "sat");
    answer(kind(&os, &Kind::NoStop), "unsat");
    answer(kind(&os, &Kind::Ensures(0)), "unsat");
}

const SELF: &str = "the clause restates the function it specifies";

#[test]
fn at_its_parameters_or_with_a_body_it_cannot_unfold_the_call_stays_refused() {
    // At the parameters, in order: the clause restates the function.
    let src = "#[ensures(f(x, y) == result)]
#[ensures(f(y, x) == result)]
fn f(x: Int, y: Int) -> Int { x + y }
";
    let why = format!("a call to `f` in its own clause: {SELF}");
    assert_eq!(refused(src, "f"), [(1, 11, why, Scope::Ensures(0))]);
    // The swapped arguments unfold: ensures 2 alone is built, and proved.
    let (m, f) = module(src, "f");
    let (os, rs) = obligations(&m, f).unwrap();
    assert_eq!(rs.len(), 1);
    assert!(os.iter().all(|o| o.kind != Kind::Ensures(0)));
    answer(kind(&os, &Kind::Ensures(1)), "unsat");

    // Recursive: refused in the body and in the clause.
    let src = "#[ensures(result >= f(x - 1))]
fn f(x: Int) -> Int { if x <= 0 { 0 } else { f(x - 1) + 1 } }
";
    let why = format!("a call to `f` in its own clause (its body has a recursive call to `f`): {SELF}");
    let rs = refused(src, "f");
    assert_eq!(rs[0], (1, 21, why, Scope::Ensures(0)), "{rs:#?}");
    assert_eq!(rs[1].3, Scope::Body);

    // Recursive through a helper.
    let src = "#[ensures(result == f(x + 1))]
fn f(x: Int) -> Int { g(x) }

fn g(x: Int) -> Int { if x > 0 { 0 } else { f(x + 1) } }
";
    let why = format!("a call to `f` in its own clause (its body has a call to `g`, which calls `f`): {SELF}");
    assert_eq!(refused(src, "f")[0], (1, 21, why, Scope::Ensures(0)));

    // A body with a loop, or calling a contracted function: not unfolded, refused.
    let src = "#[ensures(result == f(x + 1))]
fn f(x: Int) -> Int { let mut s = x; for i in 0..3 { s = s + 1; } s }
";
    let why = format!("a call to `f` in its own clause (its body has a `for` loop): {SELF}");
    assert_eq!(refused(src, "f")[0], (1, 21, why, Scope::Ensures(0)));
    let src = "#[ensures(result == f(x + 1))]
fn f(x: Int) -> Int { h(x) }

#[ensures(result == x)]
fn h(x: Int) -> Int { x }
";
    let why = format!("a call to `f` in its own clause (its body has a call to `h` through its contract): {SELF}");
    assert_eq!(refused(src, "f"), [(1, 21, why, Scope::Ensures(0))]);
}

/// A callee whose clause names itself is assumed in its caller as stated, its own name an
/// uninterpreted function there (the caller never reads its body).
#[test]
fn a_callee_whose_clause_names_itself_is_assumed_as_stated() {
    let src = "#[ensures(result == g(x - 1) + 1)]
fn g(x: Int) -> Int { x + 5 }

#[requires(x > 0 && x < 100)]
#[ensures(result == g(x - 1) + 1)]
#[ensures(result == x + 5)]
fn f(x: Int) -> Int { g(x) }
";
    let os = obs(src, "f");
    let contract = Assumption::Contract { function: "g".into() };
    let e0 = kind(&os, &Kind::Ensures(0));
    assert!(e0.assumes.contains(&contract), "{e0:#?}");
    answer(e0, "unsat");
    // `g`'s body is not read in `f`'s proof: `x + 5` does not follow.
    answer(kind(&os, &Kind::Ensures(1)), "sat");
}
