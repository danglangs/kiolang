//! H99: `/` and `%` on `Int`, truncating toward zero as the interpreter does (`i64::checked_div`),
//! from SMT's Euclidean `div`; a divisor-not-zero obligation, then a not-`MIN / -1` one, each
//! before the result. With `KIO_Z3` the pinned z3 checks each answer; the replayed
//! counterexamples are in host/tests/prove.rs.

mod pinned;

use lang::eval::{run_module, Caps, Value};
use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{obligations, Kind, Obligation, Stop};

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
        assert!(a.starts_with(want), "{a}: {:?} {:?}\n{}", o.kind, o.stop, o.query);
    }
}

fn find(os: &[Obligation], kind: Kind, stop: Stop) -> &Obligation {
    os.iter()
        .find(|o| o.kind == kind && o.stop == stop)
        .unwrap_or_else(|| panic!("{kind:?} {stop:?}"))
}

struct NoCaps;
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }
    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        unreachable!("no capabilities")
    }
}

const MIN: &str = "(-9223372036854775807 - 1)";

#[test]
fn every_sign_combination_matches_the_interpreter() {
    // Each sign of each operand, both operators, exact and inexact quotients, and `MIN`.
    let mut cases = Vec::new();
    for a in ["7", "-7", "6", "-6", "0", MIN, "9223372036854775807"] {
        for b in ["2", "-2", "3", "-3", "1", "-7"] {
            cases.push((a, b));
        }
    }
    let calls: Vec<String> = cases.iter().map(|(a, b)| format!("q({a}, {b}), r({a}, {b})")).collect();
    let src = format!(
        "fn q(a: Int, b: Int) -> Int {{ a / b }}\nfn r(a: Int, b: Int) -> Int {{ a % b }}\nfn main() -> List<Int> {{ [{}] }}\n",
        calls.join(", ")
    );
    let p = check_files_for_tests(&[("main", &src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let Value::List(got) = run_module(&lower_entry(&p, &CapTable::v0(), "main"), &mut NoCaps).unwrap() else {
        panic!("a list")
    };
    let got: Vec<i64> = got
        .iter()
        .map(|v| match v {
            Value::Int(n) => *n,
            _ => panic!("{v:?}"),
        })
        .collect();
    // Rust's own `/` and `%` truncate toward zero: the table is the interpreter's.
    assert_eq!(got[..4], [3, 1, -3, 1]);
    assert_eq!(got[12..16], [-3, -1, 3, -1]);
    for (k, (a, b)) in cases.iter().enumerate() {
        for (op, want) in [("/", got[2 * k]), ("%", got[2 * k + 1])] {
            let want = if want == i64::MIN {
                MIN.to_string()
            } else {
                want.to_string()
            };
            let f = format!(
                "#[requires(a == {a} && b == {b})]\n#[ensures(result == {want})]\n#[ensures(result != {want})]\nfn f(a: Int, b: Int) -> Int {{ a {op} b }}\n"
            );
            let os = obs(&f, "f");
            // No stop: `b` is not 0 and no case is `MIN / -1`.
            for o in os.iter().filter(|o| o.kind == Kind::NoStop) {
                answer(o, "unsat");
            }
            answer(find(&os, Kind::Ensures(0), Stop::Overflow), "unsat");
            answer(find(&os, Kind::Ensures(1), Stop::Overflow), "sat");
        }
    }
}

#[test]
fn negative_quotients_truncate_toward_zero() {
    let src = "#[ensures(result == -3)]
#[ensures(result == -4)]
fn q() -> Int { -7 / 2 }

#[ensures(result == -1)]
#[ensures(result == 1)]
fn r() -> Int { -7 % 2 }
";
    for f in ["q", "r"] {
        let os = obs(src, f);
        answer(find(&os, Kind::Ensures(0), Stop::Overflow), "unsat");
        answer(find(&os, Kind::Ensures(1), Stop::Overflow), "sat");
    }
}

#[test]
fn an_unbounded_divisor_can_be_zero() {
    let src = "fn q(x: Int, y: Int) -> Int { x / y }
fn r(x: Int, y: Int) -> Int { x % y }

#[requires(y != 0)]
fn nonzero(x: Int, y: Int) -> Int { x / y }
";
    for f in ["q", "r"] {
        let os = obs(src, f);
        let at: Vec<(Kind, Stop, &str)> = os
            .iter()
            .map(|o| (o.kind.clone(), o.stop, &src[o.span.start..o.span.end]))
            .collect();
        let op = if f == "q" { "/" } else { "%" };
        assert_eq!(
            at,
            [(Kind::NoStop, Stop::Divisor, op), (Kind::NoStop, Stop::Overflow, op)]
        );
        // The whole expression: where the interpreter reports it.
        assert_eq!(&src[os[0].at.start..os[0].at.end], format!("x {op} y"));
        answer(&os[0], "sat");
        answer(&os[1], "sat");
    }
    let os = obs(src, "nonzero");
    answer(find(&os, Kind::NoStop, Stop::Divisor), "unsat");
}

#[test]
fn min_by_minus_one_overflows_for_both_operators() {
    let src = "fn q(x: Int) -> Int { x / -1 }
fn r(x: Int) -> Int { x % -1 }

#[requires(x > -9223372036854775807 - 1)]
fn above(x: Int) -> Int { x / -1 + x % -1 }
";
    for (f, op) in [("q", "/"), ("r", "%")] {
        let os = obs(src, f);
        answer(find(&os, Kind::NoStop, Stop::Divisor), "unsat");
        // Not `-1`'s own negation: the operator's.
        let o = (os.iter())
            .find(|o| o.stop == Stop::Overflow && &src[o.span.start..o.span.end] == op)
            .expect("the operator's overflow");
        answer(o, "sat");
    }
    for o in obs(src, "above").iter().filter(|o| o.kind == Kind::NoStop) {
        answer(o, "unsat");
    }
}

#[test]
fn the_remainders_sign_follows_the_dividend() {
    let src = "#[requires(y != 0)]
#[ensures((x >= 0 && result >= 0) || (x <= 0 && result <= 0))]
#[ensures(x >= 0 && result >= 0)]
fn r(x: Int, y: Int) -> Int { x % y }

#[ensures(x / 3 * 3 + x % 3 == x)]
#[ensures(x % 3 < 3 && x % 3 > -3)]
#[ensures(x / 3 * 3 == x)]
fn three(x: Int) -> Int { x }
";
    let os = obs(src, "r");
    answer(find(&os, Kind::Ensures(0), Stop::Overflow), "unsat");
    answer(find(&os, Kind::Ensures(1), Stop::Overflow), "sat");
    let os = obs(src, "three");
    for o in os.iter().filter(|o| matches!(o.kind, Kind::ClauseStop { .. })) {
        answer(o, "unsat");
    }
    answer(find(&os, Kind::Ensures(0), Stop::Overflow), "unsat");
    answer(find(&os, Kind::Ensures(1), Stop::Overflow), "unsat");
    answer(find(&os, Kind::Ensures(2), Stop::Overflow), "sat");
}

#[test]
fn a_divisor_in_a_clause_is_an_o4_and_a_fact_only_in_the_body() {
    let src = "#[ensures(result == x / y)]
fn f(x: Int, y: Int) -> Int { 0 }

#[ensures(y != 0)]
fn g(x: Int, y: Int) -> Int { x / y }

#[ensures(y != 0)]
fn h(x: Int, y: Int) -> Int { if x > 0 { x / y } else { 0 } }
";
    // A clause's stop is an O4, never a fact: `ensures 1` is not proved from it.
    let os = obs(src, "f");
    let o4 = find(
        &os,
        Kind::ClauseStop {
            requires: false,
            index: 0,
        },
        Stop::Divisor,
    );
    answer(o4, "sat");
    // In the body, after its obligation: a run that returns divided by a non-zero `y`.
    let os = obs(src, "g");
    answer(find(&os, Kind::Ensures(0), Stop::Overflow), "unsat");
    // Only on the path that divides.
    let os = obs(src, "h");
    answer(find(&os, Kind::Ensures(0), Stop::Overflow), "sat");
}

#[test]
fn a_requires_that_always_divides_by_zero_is_contradictory() {
    let src = "#[requires(x / 0 == 1)]
#[ensures(result == 5)]
fn f(x: Int) -> Int { x }
";
    let os = obs(src, "f");
    answer(&os[0], "unsat");
    assert_eq!(os[0].kind, Kind::Vacuity);
}

#[test]
fn an_unrolled_closure_divides_only_where_it_runs() {
    let src = "#[ensures(result)]
fn runs() -> Bool { [1, 0].all(|x| 10 / x > 5) }

#[ensures(!result)]
fn stops_first() -> Bool { [1, 0].all(|x| 10 / x > 50) }
";
    // Element 1 divides by zero: refuted.
    let os = obs(src, "runs");
    let d: Vec<&Obligation> = os.iter().filter(|o| o.stop == Stop::Divisor).collect();
    assert_eq!(d.len(), 2);
    answer(d[0], "unsat");
    answer(d[1], "sat");
    // Element 0 is `false`, so element 1 never runs.
    let os = obs(src, "stops_first");
    for o in &os {
        answer(o, "unsat");
    }
}

#[test]
fn a_nonlinear_division_is_unknown_and_the_same_twice() {
    // A divisor that is not a constant: z3's nonlinear arithmetic still proves the plain case.
    let src = "#[requires(x > 0 && y > 0 && x >= y)]
#[ensures(result > 0)]
fn f(x: Int, y: Int) -> Int { x / y }

#[requires(a > 0 && b > 0 && m > 0 && a < 1000000 && b < 1000000 && m < 1000000)]
#[ensures(result == a % m * (b % m) % m)]
fn g(a: Int, b: Int, m: Int) -> Int { a * b % m }
";
    answer(find(&obs(src, "f"), Kind::Ensures(0), Stop::Overflow), "unsat");
    // True and nonlinear: z3's macOS build gives up at the limit, its Linux build proves it (the
    // rlimit count differs between builds). Either is sound; `pinned::answer` runs it twice and
    // asserts the two runs agree.
    if let Some(a) = pinned::answer(find(&obs(src, "g"), Kind::Ensures(0), Stop::Overflow)) {
        assert!(a.starts_with("unsat") || a.starts_with("unknown: rlimit"), "{a}");
    }
}
