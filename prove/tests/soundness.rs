//! Soundness regressions (review of H78/H79/H82): a clause is read over the mathematical integers
//! and its operators' ranges are never facts, since `kio run` evaluates no clause without
//! `--contracts`; a helper's arithmetic is an O4 of the clause that unfolds it; contradictory
//! assumptions are caught by the `Vacuity` query; the hash covers what an obligation trusts.
//!
//! Every query below is also checked by z3 when `KIO_Z3` names it (`KIO_Z3=z3 cargo test -p prove
//! --test soundness`); without it the tests check the query text only.

use lang::ir::{BinOp, FuncId, Module, StmtKind};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{obligations, Assumption, Kind, Obligation, Source};

fn module(src: &str, name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(&[("main", src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(src: &str, name: &str) -> Vec<Obligation> {
    let (m, f) = module(src, name);
    obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"))
}

/// The obligation of `kind` at the source text `at`.
fn find<'a>(src: &str, os: &'a [Obligation], kind: &Kind, at: &str) -> &'a Obligation {
    os.iter()
        .find(|o| o.kind == *kind && &src[o.span.start..o.span.end] == at)
        .unwrap_or_else(|| panic!("no {kind:?} at `{at}` in {:#?}", os))
}

const MIN: &str = "(- 9223372036854775808)";

/// The generated names a query defines by `+ - *` or `abs`'s `ite`: operator results.
fn arith(q: &str) -> Vec<String> {
    q.lines()
        .filter_map(|l| l.strip_prefix("(define-fun "))
        .filter_map(|l| {
            let (name, rest) = l.split_once(" () Int ")?;
            let op = ["(+ ", "(- ", "(* ", "(ite (< "].iter().any(|p| rest.starts_with(p));
            op.then(|| name.to_string())
        })
        .collect()
}

/// Asserted range facts on an operator's result, beside the goal: what made the review's
/// queries unsat.
fn range_facts(q: &str) -> Vec<String> {
    let ops = arith(q);
    let asserts: Vec<&str> = q.lines().filter(|l| l.starts_with("(assert ")).collect();
    let (_, facts) = asserts.split_last().expect("a goal");
    facts
        .iter()
        .filter(|l| ops.iter().any(|v| l.contains(&format!("(<= {MIN} {v} "))))
        .map(|l| l.to_string())
        .collect()
}

/// z3's answer to `q`, when `KIO_Z3` names a solver.
fn z3(q: &str) -> Option<String> {
    use std::io::Write;
    let solver = std::env::var_os("KIO_Z3")?;
    let mut child = std::process::Command::new(solver)
        .args(["-in", "-smt2"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("KIO_Z3 runs");
    child.stdin.take().unwrap().write_all(q.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `o` is not proved: no operator's range is assumed, and z3 (when run) answers `sat`.
fn open(o: &Obligation) {
    assert_eq!(range_facts(&o.query), Vec::<String>::new(), "{}", o.query);
    if let Some(a) = z3(&o.query) {
        assert_eq!(a, "sat", "{:?}\n{}", o.kind, o.query);
    }
}

fn answer(o: &Obligation, want: &str) {
    if let Some(a) = z3(&o.query) {
        assert_eq!(a, want, "{:?}\n{}", o.kind, o.query);
    }
}

const R1: Kind = Kind::ClauseStop {
    requires: true,
    index: 0,
};

#[test]
fn a_requires_operators_range_is_not_a_fact_of_the_body() {
    let src = "#[requires(a + b > 0)]
#[ensures(result > 0)]
fn req_range(a: Int, b: Int) -> Int { a + b }
";
    let os = obs(src, "req_range");
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    assert_eq!(kinds, [&Kind::Vacuity, &R1, &Kind::NoStop, &Kind::Ensures(0)]);
    // `req_range(9223372036854775807, 1)` overflows in the body when contracts are off.
    open(find(src, &os, &Kind::NoStop, "+"));
    open(find(src, &os, &R1, "+"));
    // Whenever it returns, `a + b` was in range and positive.
    answer(&os[3], "unsat");
    answer(&os[0], "sat");
}

#[test]
fn a_requires_that_stops_on_every_input_proves_nothing() {
    let src = "#[requires(x - x + 9223372036854775807 + 1 > 0)]
#[ensures(result == 1)]
fn req_contra(x: Int) -> Int { 0 }
";
    let os = obs(src, "req_contra");
    let o3 = os.iter().find(|o| o.kind == Kind::Ensures(0)).unwrap();
    open(o3);
    assert!(o3.assumes.is_empty());
    // Read over the integers the `requires` is true, so the assumptions are consistent.
    answer(&os[0], "sat");
    let last = os.iter().rfind(|o| o.kind == R1).unwrap();
    open(last);
}

#[test]
fn a_callees_clause_range_is_not_a_fact_of_the_caller() {
    let src = "#[requires(a + b > 0)]
#[ensures(result == 1)]
fn g(a: Int, b: Int) -> Int { 1 }

#[requires(x > 0)]
#[ensures(result > 0)]
fn caller(x: Int) -> Int { let r = g(x, 9223372036854775807); x + 9223372036854775807 }
";
    let os = obs(src, "caller");
    let o1 = Kind::CallRequires {
        callee: "g".into(),
        index: 0,
    };
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    // No O4 for `g`'s `+` at the call: that is `g`'s own obligation.
    assert_eq!(kinds, [&Kind::Vacuity, &o1, &Kind::NoStop, &Kind::Ensures(0)]);
    answer(&os[1], "unsat");
    // `caller(1)` always overflows.
    open(find(src, &os, &Kind::NoStop, "+"));
    assert_eq!(
        os[0].blame,
        [
            Source::Requires(0),
            Source::Contract {
                callee: "g".into(),
                span: os[1].span
            }
        ]
    );
}

#[test]
fn a_helpers_arithmetic_is_an_o4_of_the_clause() {
    let src = "fn big(x: Int) -> Int { x - x + 9223372036854775807 + 1 }

#[requires(big(x) > 0)]
#[ensures(result == 1)]
fn helper_contra(x: Int) -> Int { 0 }
";
    let os = obs(src, "helper_contra");
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    assert_eq!(kinds, [&Kind::Vacuity, &R1, &R1, &R1, &Kind::Ensures(0)]);
    // The O4s point into `big`: `x - x`, `.. + 9223372036854775807`, `.. + 1`, the last refuted.
    let at: Vec<&str> = os[1..4].iter().map(|o| &src[o.span.start..o.span.end]).collect();
    assert_eq!(at, ["-", "+", "+"]);
    open(&os[3]);
    open(&os[4]);
    assert!(os.iter().all(|o| o.assumes.is_empty()), "{os:#?}");
}

#[test]
fn a_helpers_range_is_not_a_fact_of_the_body() {
    let src = "fn sum(a: Int, b: Int) -> Int { a + b }

#[requires(sum(a, b) > 0)]
#[ensures(result > 0)]
fn helper_body(a: Int, b: Int) -> Int { a + b }

fn sq(x: Int) -> Int { x * x }

#[requires(sq(x) >= 0)]
#[ensures(result >= 0)]
fn partial_leak(x: Int) -> Int { x * x }
";
    let os = obs(src, "helper_body");
    let body = os.iter().find(|o| o.kind == Kind::NoStop).unwrap();
    open(body);
    let o4 = os.iter().find(|o| o.kind == R1).unwrap();
    assert_eq!(src[..o4.span.start].matches('\n').count(), 0, "the O4 is in `sum`");
    open(o4);
    let os = obs(src, "partial_leak");
    open(os.iter().find(|o| o.kind == Kind::NoStop).unwrap());
    answer(os.iter().find(|o| o.kind == Kind::Ensures(0)).unwrap(), "unsat");
}

#[test]
fn a_part_of_a_value_a_clause_builds_is_not_in_range() {
    let src = "struct P { x: Int }

fn mk(a: Int, b: Int) -> P { P { x: a + b } }

#[requires(mk(a, b).x > 0 && p.x >= 0)]
#[ensures(result > 0)]
fn built(a: Int, b: Int, p: P) -> Int { a + b + p.x - p.x }
";
    let os = obs(src, "built");
    let first = os.iter().find(|o| o.kind == Kind::NoStop).unwrap();
    assert_eq!(&src[first.span.start..first.span.end], "+");
    open(first);
    // `p.x` is a parameter's part, in range in the clause too; `mk(a, b).x` is not: the two
    // parameters' ranges and `p.x`'s.
    let q = &os[0].query;
    assert_eq!(q.matches("(<= (- 9223372036854775808) ").count(), 3, "{q}");
}

#[test]
fn an_ensures_does_not_assume_its_own_range() {
    let src = "#[ensures(result * 4611686018427387904 == result * 4611686018427387904 && result <= 1)]
fn ens_self(x: Int) -> Int { x }

#[ensures(result * 4611686018427387904 >= 0 && result <= 1)]
fn ens_self2(x: Int) -> Int { x }
";
    for name in ["ens_self", "ens_self2"] {
        let os = obs(src, name);
        // No `requires`, no call: nothing to check for vacuity.
        assert!(os.iter().all(|o| o.kind != Kind::Vacuity));
        // `ens_self(5)` returns 5.
        open(os.iter().find(|o| o.kind == Kind::Ensures(0)).unwrap());
        open(&os[0]);
    }
}

#[test]
fn contradictory_assumptions_are_a_sat_check() {
    let src = "#[requires(x > 0 && x < 0)]
#[ensures(result == 1)]
fn contra(x: Int) -> Int { 0 }

#[requires(x >= 0)]
#[requires(x < 0)]
#[ensures(result == 1)]
fn two(x: Int) -> Int { 0 }
";
    let os = obs(src, "contra");
    assert_eq!(os[0].kind, Kind::Vacuity);
    assert_eq!(os[0].blame, [Source::Requires(0)]);
    assert!(os[0].query.contains(":named n0") && os[0].query.ends_with("(check-sat)\n"));
    assert!(!os[0].query.contains("(not "), "no goal: {}", os[0].query);
    answer(&os[0], "unsat");
    // The O3 itself is unsat: only the `Vacuity` answer keeps it from reading `proved`.
    answer(&os[1], "unsat");
    let os = obs(src, "two");
    assert_eq!(os[0].blame, [Source::Requires(0), Source::Requires(1)]);
    answer(&os[0], "unsat");
}

#[test]
fn a_contradictory_callee_contract_is_named() {
    let src = "#[ensures(result > 0 && result < 0)]
fn g(x: Int) -> Int { x }

#[ensures(result == 1)]
fn f(x: Int) -> Int { g(x) }
";
    let os = obs(src, "f");
    assert_eq!(os[0].kind, Kind::Vacuity);
    let at = src.find("g(x) }").unwrap();
    let Source::Contract { callee, span } = &os[0].blame[0] else {
        panic!("{:?}", os[0].blame)
    };
    assert_eq!(
        (os[0].blame.len(), callee.as_str(), span.start, span.end),
        (1, "g", at, at + 4)
    );
    answer(&os[0], "unsat");
}

#[test]
fn an_o1_that_fails_does_not_lend_the_callees_ensures() {
    // Without `--contracts`, `f(-1)` calls `g(-1)`, which returns -1.
    let src = "#[requires(x >= 0)]
#[ensures(result >= 0)]
fn g(x: Int) -> Int { x }

#[ensures(result >= 0)]
fn f(x: Int) -> Int { g(x) }
";
    let os = obs(src, "f");
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    let o1 = Kind::CallRequires {
        callee: "g".into(),
        index: 0,
    };
    assert_eq!(kinds, [&Kind::Vacuity, &o1, &Kind::Ensures(0)]);
    answer(&os[1], "sat");
    answer(&os[2], "sat");
    // With the `requires` shown, the `ensures` follows.
    let shown = src.replace(
        "#[ensures(result >= 0)]\nfn f",
        "#[requires(x >= 1)]\n#[ensures(result >= 0)]\nfn f",
    );
    let os = obs(&shown, "f");
    assert_eq!(os.len(), 3);
    answer(&os[1], "unsat");
    answer(&os[2], "unsat");
}

#[test]
fn a_type_with_no_values_is_refused() {
    let src = "enum Void { }
struct Holds { v: Void, n: Int }

#[ensures(result == 1)]
fn v(x: Void, y: Int) -> Int { y }

#[ensures(result == 1)]
fn h(x: Holds) -> Int { x.n }
";
    let (m, f) = module(src, "v");
    let rs = obligations(&m, f).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(&src[rs[0].span.start..rs[0].span.end], "x: Void");
    assert_eq!(
        rs[0].why,
        "`Void`: a type with no values is not a solver sort, and a proof over it says nothing"
    );
    assert_eq!(rs[0].hint, "give `Void` a variant, or keep the function `tested`");
    let (m, f) = module(src, "h");
    let rs = obligations(&m, f).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert!(rs[0].why.starts_with("`Holds`, which holds `Void`: "), "{}", rs[0].why);
}

#[test]
fn swapping_an_opaque_helper_changes_the_hash() {
    let src = "struct Q { n: Int, name: Str }

fn check(q: Q) -> Bool { let mut i = 0; while i < q.n { i += 1; } i > 0 }

fn validate(q: Q) -> Bool { let mut i = 0; while i < q.n { i += 2; } i > 0 }

#[requires(check(q))]
#[ensures(result >= 0)]
fn f(q: Q) -> Int { q.n.abs() }
";
    let a = obs(src, "f");
    let swapped = src.replace("#[requires(check(q))]", "#[requires(validate(q))]");
    let b = obs(&swapped, "f");
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x.query, y.query, "{:?}", x.kind);
        assert_ne!(x.hash, y.hash, "{:?}", x.kind);
        assert_eq!(
            y.assumes,
            [Assumption::Opaque {
                call: "validate".into()
            }]
        );
    }
}

#[test]
fn an_unencoded_compound_assignment_is_refused() {
    let src = "#[ensures(result >= 0)]
fn f(x: Int) -> Int { let mut y = x; y += 1; y }
";
    let (mut m, f) = module(src, "f");
    assert!(obligations(&m, f).is_ok());
    // Only `+=` and `-=` lower today; a later `*=` must be refused, not reach the encoder.
    let body = &mut m.funcs[f.0 as usize].body;
    let StmtKind::Assign(_, op, _) = &mut body.stmts[1].kind else {
        panic!("{:?}", body.stmts[1].kind)
    };
    *op = Some(BinOp::Mul);
    let rs = obligations(&m, f).expect_err("refused");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(rs[0].why, "`*=`: only `+=` and `-=` are encoded");
    assert_eq!(rs[0].hint, "write it out: `x = x * e`");
}
