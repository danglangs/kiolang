//! H93 (contracts.md W1): a body call to an uncontracted function is unfolded (its body run at the
//! call, its operators O2s of the caller) or opaque (assumed to return, nothing known of its
//! result); a refusal in an `ensures` blocks only that clause. Answers checked by the pinned z3
//! when `KIO_Z3` names it.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
use prove::{helpers, obligations, Assumption, Kind, Obligation, Refusal, Scope};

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
        assert_eq!(a, want, "{:?}\n{}", o.kind, o.query);
    }
}

fn at<'a>(src: &'a str, o: &Obligation) -> &'a str {
    &src[o.span.start..o.span.end]
}

fn unfold(g: &str) -> Assumption {
    Assumption::Unfold { function: g.into() }
}

const INC: &str = "fn inc(x: Int) -> Int { x + 1 }

#[ensures(result == x + 2)]
fn f(x: Int) -> Int { inc(x) }
";

#[test]
fn an_unfolded_callee_is_read_exactly_and_its_overflow_is_the_callers_o2() {
    let os = obs(INC, "f");
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    let e0 = Kind::ClauseStop {
        requires: false,
        index: 0,
    };
    assert_eq!(kinds, [&Kind::NoStop, &e0, &Kind::Ensures(0)]);
    // `inc`'s `+`: an O2 reported under `f`, at `inc`'s operator; the run stops at `x + 1`.
    assert_eq!((os[0].function.as_str(), at(INC, &os[0])), ("f", "+"));
    assert_eq!(line_col(INC, os[0].span.start), (1, 27));
    assert_eq!(&INC[os[0].at.start..os[0].at.end], "x + 1");
    assert!(os.iter().all(|o| o.assumes == [unfold("inc")]), "{os:#?}");
    answer(&os[0], "sat");
    // `inc(x) == x + 2` is false for every `x`.
    answer(&os[2], "sat");

    // Bounded, and the clause `inc` meets: everything proved.
    let ok = INC.replace(
        "#[ensures(result == x + 2)]",
        "#[requires(x < 100)]\n#[ensures(result == x + 1)]",
    );
    for o in &obs(&ok, "f") {
        let want = if o.kind == Kind::Vacuity { "sat" } else { "unsat" };
        answer(o, want);
    }
}

const LOOP: &str = "fn g(x: Int) -> Int {
    let mut s = 0;
    for i in 0..3 { s = s + 0; }
    s
}

#[ensures(result == 0)]
#[ensures(result == g(x))]
fn f(x: Int) -> Int { g(x) }
";

#[test]
fn an_opaque_callee_is_assumed_to_return_and_nothing_more() {
    let (m, f) = module(LOOP, "f");
    let h = helpers(&m, f).expect("in the fragment");
    let (g, why) = &h.opaque_body[0];
    assert_eq!(m.funcs[g.0 as usize].name, "g");
    assert!(why.why.starts_with("a `for` loop: "), "{}", why.why);
    assert_eq!(line_col(LOOP, why.span.start), (3, 5));
    assert!(h.inline.is_empty());

    let os = obs(LOOP, "f");
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    assert_eq!(kinds, [&Kind::Ensures(0), &Kind::Ensures(1)]);
    let opaque = Assumption::Opaque { call: "g".into() };
    for o in &os {
        assert_eq!(o.assumes, std::slice::from_ref(&opaque));
        assert_eq!(o.why.len(), 1);
        assert_eq!((o.why[0].0.as_str(), &o.why[0].1), ("g", why));
        // No fact of `g`'s body: the loop's `+` is nowhere.
        assert!(!o.query.contains("(+ "), "{}", o.query);
    }
    // The result may be anything: `== 0` is not proved; it is `g(x)` by congruence.
    answer(&os[0], "sat");
    answer(&os[1], "unsat");
}

#[test]
fn a_recursive_callee_is_opaque_and_one_calling_f_is_refused() {
    let src = "fn down(n: Int) -> Int { if n <= 0 { 0 } else { down(n - 1) } }

#[ensures(result >= 0)]
fn f(n: Int) -> Int { down(n) }

fn back(n: Int) -> Int { if n > 0 { h(n - 1) } else { 0 } }

#[ensures(result >= 0)]
fn h(n: Int) -> Int { back(n) }
";
    let (m, f) = module(src, "f");
    let hs = helpers(&m, f).expect("in the fragment");
    assert!(hs.inline.is_empty(), "{hs:?}");
    let (_, why) = &hs.opaque_body[0];
    assert!(why.why.starts_with("a recursive call to `down`: "), "{}", why.why);
    let os = obs(src, "f");
    assert!(os
        .iter()
        .all(|o| o.assumes == [Assumption::Opaque { call: "down".into() }]));
    // `down` returns 0, but the proof does not read it.
    answer(&os[0], "sat");

    let (m, h) = module(src, "h");
    let rs = obligations(&m, h).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(&src[rs[0].span.start..rs[0].span.end], "back(n)");
    assert_eq!(rs[0].scope, Scope::Body);
    assert!(
        rs[0].why.starts_with("a call to `back`, which calls `h`: "),
        "{}",
        rs[0].why
    );
}

#[test]
fn a_refusal_in_an_ensures_blocks_only_that_clause() {
    let src = "#[ensures(result == x + 1)]
#[ensures(result.pow(2) >= 0)]
fn f(x: Int) -> Int { inc(x) }

fn inc(x: Int) -> Int { if x < 100 { x + 1 } else { x + 1 - 1 + 1 } }
";
    let (m, f) = module(src, "f");
    let (os, refused) = obligations(&m, f).expect("ensures 1 in the fragment");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].scope, Scope::Ensures(1));
    assert_eq!(&src[refused[0].span.start..refused[0].span.end], "result.pow(2)");
    // No O3 or O4 of ensures 2; ensures 1 is proved from `inc`'s body.
    assert!(os.iter().all(|o| !matches!(
        o.kind,
        Kind::Ensures(1)
            | Kind::ClauseStop {
                requires: false,
                index: 1
            }
    )));
    let e1 = os.iter().find(|o| o.kind == Kind::Ensures(0)).expect("ensures 1");
    answer(e1, "unsat");
    assert!(!e1.query.contains("div"), "{}", e1.query);

    // The `pow` in a `requires`: every obligation unknown.
    let req = "#[requires(x.pow(2) >= 0)]\n#[ensures(result == x)]\nfn f(x: Int) -> Int { x }\n";
    let (m, f) = module(req, "f");
    let rs: Vec<Refusal> = obligations(&m, f).expect_err("refused");
    assert_eq!(rs[0].scope, Scope::Requires(0));
}

#[test]
fn a_requires_contradicting_an_unfolded_result_is_caught() {
    // `lim` unfolds through `base` (an uncontracted callee of a clause helper, H93).
    let src = "fn base() -> Int { 10 }
fn lim() -> Int { base() }

#[requires(lim() > 20)]
#[ensures(result == 0)]
fn f(x: Int) -> Int { 1 }
";
    let os = obs(src, "f");
    assert_eq!(os[0].kind, Kind::Vacuity);
    assert_eq!(os[0].assumes, [unfold("lim"), unfold("base")]);
    answer(&os[0], "unsat");
}

#[test]
fn a_chain_past_the_budget_turns_opaque_with_the_budgets_reason() {
    // A chain of the budget's length nests that many unfolds: more than a test thread's stack in
    // a debug build (kio checks on a 32 MB one).
    let t = std::thread::Builder::new().stack_size(32 << 20);
    t.spawn(chain_past_the_budget).unwrap().join().unwrap();
}

fn chain_past_the_budget() {
    let n = prove::BUDGET + 6;
    let mut src = String::from("#[ensures(result == x)]\nfn f(x: Int) -> Int { h1(x) }\n");
    for i in 1..n {
        src.push_str(&format!("fn h{i}(x: Int) -> Int {{ h{}(x) }}\n", i + 1));
    }
    src.push_str(&format!("fn h{n}(x: Int) -> Int {{ x }}\n"));
    let os = obs(&src, "f");
    let e = &os[0];
    let past = format!("h{}", prove::BUDGET + 1);
    let unfolded: Vec<String> = (1..=prove::BUDGET).map(|i| format!("h{i}")).collect();
    let mut want: Vec<Assumption> = vec![Assumption::Opaque { call: past.clone() }];
    want.extend(unfolded.iter().map(|g| unfold(g)));
    assert_eq!(e.assumes, want);
    let (g, r) = &e.why[0];
    assert_eq!((g, r.why.as_str()), (&past, prove::SPENT));
    assert_eq!(&src[r.span.start..r.span.end], format!("{past}(x)"));
    answer(e, "sat");
}

#[test]
fn a_false_ensures_behind_a_100_unfold_chain_is_refuted() {
    // H96: the budget is 256, so the whole chain is read and its last `+ 1` breaks the clause.
    let mut src = String::from("#[requires(x < 100)]\n#[ensures(result == x)]\nfn f(x: Int) -> Int { h1(x) }\n");
    for i in 1..100 {
        src.push_str(&format!("fn h{i}(x: Int) -> Int {{ h{}(x) }}\n", i + 1));
    }
    src.push_str("fn h100(x: Int) -> Int { x + 1 }\n");
    let os = obs(&src, "f");
    let e = os.iter().find(|o| o.kind == Kind::Ensures(0)).unwrap();
    assert!(
        e.assumes.iter().all(|a| matches!(a, Assumption::Unfold { .. })),
        "{:?}",
        e.assumes
    );
    assert_eq!(e.assumes.len(), 100);
    answer(e, "sat");
}

#[test]
fn an_edit_of_an_unfolded_body_changes_the_hash_and_moving_it_does_not() {
    let ok = "fn inc(x: Int) -> Int { x + 1 }\n\n#[requires(x < 100)]\n#[ensures(result == x + 1)]\nfn f(x: Int) -> Int { inc(x) }\n";
    let a = obs(ok, "f");
    // An edit that leaves the query as it was (a local introduced and returned) still changes
    // the identity: the proof depends on `inc`'s body. Moving `inc` in its file does not.
    let edited = ok.replace("{ x + 1 }", "{ let y = x + 1; y }");
    let b = obs(&edited, "f");
    let moved = format!("// moved\n\n{ok}");
    let c = obs(&moved, "f");
    assert_eq!(a.len(), b.len());
    for ((x, y), z) in a.iter().zip(&b).zip(&c) {
        assert_eq!(x.query, y.query, "{:?}", x.kind);
        assert_ne!(x.hash, y.hash, "{:?}: an edit of `inc`", x.kind);
        assert_eq!((&x.query, x.hash), (&z.query, z.hash), "{:?}: moved", x.kind);
    }
}

/// Review of H93: `g`'s result decides nothing, but the call runs (and may stop).
const UNUSED: &str = "fn g(x: Int) -> Int { let mut s = x; for i in 0..1 { s = s + 1; } s }

fn w(x: Int) -> Int { let y = g(x); x }

#[ensures(result == x)]
fn f(x: Int) -> Int { let y = g(x); if y > 0 { x } else { x } }

#[ensures(result == x)]
fn v(x: Int) -> Int { w(x) }

#[requires(x > 0)]
fn c(x: Int) -> Int { x + 1 }

#[requires(x > 0)]
#[ensures(result == x)]
fn u(x: Int) -> Int { let y = c(x); x }
";

#[test]
fn every_body_call_is_an_assumption_of_what_follows_used_or_not() {
    let opaque = Assumption::Opaque { call: "g".into() };
    // The query never names `g`; the line still rests on its returning.
    for o in &obs(UNUSED, "f") {
        assert!(!o.query.contains("declare-fun"), "{}", o.query);
        assert_eq!(o.assumes, std::slice::from_ref(&opaque), "{:?}", o.kind);
        assert_eq!(o.why[0].0, "g");
    }
    // Inside an unfolded body too.
    for o in &obs(UNUSED, "v") {
        assert_eq!(o.assumes, [unfold("w"), opaque.clone()], "{:?}", o.kind);
    }
    // A contracted callee whose result is unused (only a `requires`): its O1 does not rest on its
    // contract, the `ensures` after the call does.
    let os = obs(UNUSED, "u");
    let contract = Assumption::Contract { function: "c".into() };
    let o1 = os
        .iter()
        .find(|o| matches!(o.kind, Kind::CallRequires { .. }))
        .expect("O1");
    assert_eq!(o1.assumes, []);
    let e = os.iter().find(|o| o.kind == Kind::Ensures(0)).expect("ensures");
    assert_eq!(e.assumes, [contract]);
}

#[test]
fn an_opaque_callees_reason_in_another_clause_names_the_callee_at_the_call() {
    let src = "#[ensures(result == x)]
#[ensures(result.pow(2) == x.pow(2))]
fn k(x: Int) -> Int { x }

fn w(x: Int) -> Int { k(x) }

#[ensures(result == x)]
fn h(x: Int) -> Int { w(x) }
";
    let (m, h) = module(src, "h");
    let hs = helpers(&m, h).expect("in the fragment");
    let (_, r) = &hs.opaque_body[0];
    assert_eq!(&src[r.span.start..r.span.end], "k(x)");
    assert!(r.why.starts_with("calls `k`, whose clause has `.pow()`: "), "{}", r.why);
    let inner = r.inner.expect("the form's place");
    assert_eq!(line_col(src, inner.start), (2, 11));
}

#[test]
fn a_type_added_elsewhere_leaves_an_unfolded_bodys_identity() {
    let src = "struct P { a: Int, b: Int }

fn sum(p: P) -> Int { p.a + p.b }

#[requires(p.a < 100 && p.a > 0 && p.b < 100 && p.b > 0)]
#[ensures(result > 0)]
fn f(p: P) -> Int { sum(p) }
";
    let a = obs(src, "f");
    let b = obs(&format!("struct Q {{ z: Int }}\nenum E {{ X, Y }}\n\n{src}"), "f");
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!((&x.query, x.hash), (&y.query, y.hash), "{:?}", x.kind);
    }
}
