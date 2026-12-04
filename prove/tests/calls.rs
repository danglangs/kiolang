//! H82: proofs across calls (contracts.md 3.4). A body call is used through its callee's contract:
//! an O1 per callee `requires`, the callee's `ensures` assumed of the result, its body never read.
//! Golden queries in prove/tests/calls/*.smt2 (`KIO_BLESS=1` rewrites them).

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
mod pinned;

use prove::{obligations, Assumption, Kind, Obligation, Refusal};

fn module(files: &[(&str, &str)], name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(files, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(files: &[(&str, &str)], name: &str) -> Vec<Obligation> {
    let (m, f) = module(files, name);
    let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    assert_eq!(refused, [], "{name}");
    os
}

fn refused(src: &str, name: &str) -> Vec<Refusal> {
    let (m, f) = module(&[("main", src)], name);
    obligations(&m, f).expect_err("refused")
}

/// Each obligation: its kind, where it points and the source there, its assumptions, its query.
fn dump(src: &str, os: &[Obligation]) -> String {
    let mut out = String::new();
    for o in os {
        let (line, col) = line_col(src, o.span.start);
        let at = &src[o.span.start..o.span.end];
        out.push_str(&format!(
            "; {:?} {line}:{col} `{at}` {:?}\n{}\n",
            o.kind, o.assumes, o.query
        ));
    }
    out
}

fn golden(name: &str, got: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/calls");
    let path = format!("{dir}/{name}.smt2");
    if std::env::var_os("KIO_BLESS").is_some() {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&path, got).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(got, want, "{name}: KIO_BLESS=1 rewrites prove/tests/calls");
}

/// libs/jobqueue's source and sqlmigrate's, which it declares.
fn jobqueue() -> (String, String) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../libs");
    let read = |p: String| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    (
        read(format!("{dir}/jobqueue/jobqueue.kio")),
        read(format!("{dir}/sqlmigrate/sqlmigrate.kio")),
    )
}

fn after_failure(src: &str, sql: &str) -> Vec<Obligation> {
    obs(&[("jobqueue", src), ("sqlmigrate", sql)], "after_failure")
}

const BACKOFF_BODY: &str = "    let mut d = q.backoff_ms;
    #[invariant(d >= q.backoff_ms && d <= q.max_backoff_ms)]
    #[invariant(_i > 1 || d == q.backoff_ms)]
    for _i in 1..attempts {
        if d > q.max_backoff_ms - d { return q.max_backoff_ms; }
        d = d * 2;
    }
    d.min(q.max_backoff_ms)
";

#[test]
fn after_failure_is_proved_through_backoffs_contract() {
    let (src, sql) = jobqueue();
    let os = after_failure(&src, &sql);
    golden("after_failure", &dump(&src, &os));
    // First the check that `after_failure`'s `requires` and `backoff`'s contract can hold at all.
    assert_eq!(os[0].kind, Kind::Vacuity);
    assert_eq!(os[0].blame.len(), 2, "{:?}", os[0].blame);
    let os = &os[1..];
    let contract = Assumption::Contract {
        function: "backoff".into(),
    };
    let got: Vec<(Kind, String, Vec<Assumption>)> = os
        .iter()
        .map(|o| {
            (
                o.kind.clone(),
                src[o.span.start..o.span.end].to_string(),
                o.assumes.clone(),
            )
        })
        .collect();
    let kinds: Vec<(&Kind, &str)> = got.iter().map(|(k, at, _)| (k, at.as_str())).collect();
    assert_eq!(
        kinds,
        [
            (
                &Kind::CallRequires {
                    callee: "backoff".into(),
                    index: 0
                },
                "backoff(q, attempts)"
            ),
            (&Kind::NoStop, "+"),
            (
                &Kind::Ensures(0),
                "#[ensures(result.state == State::Dead || result.state == State::Retry)]"
            ),
            (
                &Kind::Ensures(1),
                "#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]"
            ),
            (
                &Kind::ClauseStop {
                    requires: false,
                    index: 2
                },
                "+"
            ),
            (
                &Kind::Ensures(2),
                "#[ensures(result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms)]"
            ),
        ]
    );
    // O1 rests on `after_failure`'s `requires` alone (`limits_ok` unfolded, nothing opaque since
    // H84); everything after the call on `backoff`'s contract. Each names `limits_ok`'s body (H93).
    let limits_ok = Assumption::Unfold {
        function: "limits_ok".into(),
    };
    assert_eq!(got[0].2, std::slice::from_ref(&limits_ok));
    for (k, _, a) in &got[1..] {
        assert_eq!(a, &[contract.clone(), limits_ok.clone()], "{k:?}");
    }
    // The query states `backoff`'s clauses, never its body: no loop, no `d * 2` (the clause's
    // `2 * backoff(q, attempts - 1)`, LIB69, is its contract's, over an uninterpreted `backoff`).
    assert!(os.iter().all(|o| !o.query.contains("(* v")), "{}", os[1].query);
    assert!(os[1].query.contains("(* 2 v"), "{}", os[1].query);
}

#[test]
fn a_callee_rewritten_under_its_contract_keeps_every_query_and_hash() {
    let (src, sql) = jobqueue();
    assert!(src.contains(BACKOFF_BODY));
    let before = after_failure(&src, &sql);
    let rewritten = src.replace(
        BACKOFF_BODY,
        "    let mut d = q.backoff_ms.min(q.max_backoff_ms);
    let mut i = 1;
    while i < attempts && d < q.max_backoff_ms {
        d = if d > q.max_backoff_ms / 2 { q.max_backoff_ms } else { d + d };
        i += 1;
    }
    d
",
    );
    assert_ne!(rewritten, src);
    let after = after_failure(&rewritten, &sql);
    assert_eq!(before.len(), after.len());
    for (x, y) in before.iter().zip(&after) {
        assert_eq!((&x.kind, &x.query, x.hash), (&y.kind, &y.query, y.hash));
    }

    // One `ensures` of `backoff` changed: every obligation that assumes its contract changes (the
    // vacuity check and everything after the call), O1 does not.
    let ensures = "#[ensures(result >= q.backoff_ms && result <= q.max_backoff_ms)]";
    assert!(src.contains(ensures));
    let weaker = src.replace(ensures, "#[ensures(result >= 0 && result <= q.max_backoff_ms)]");
    let changed = after_failure(&weaker, &sql);
    assert!(matches!(before[1].kind, Kind::CallRequires { .. }));
    assert_eq!(before[1].hash, changed[1].hash);
    for (i, (x, y)) in before.iter().zip(&changed).enumerate() {
        if i != 1 {
            assert_ne!(x.hash, y.hash, "{:?}", x.kind);
        }
    }
    // Its `requires` changed: O1 changes.
    let requires = "#[requires(limits_ok(q) && attempts >= 0)]";
    assert!(src.contains(requires));
    let stricter = src.replace(requires, "#[requires(limits_ok(q) && attempts >= 2)]");
    assert_ne!(before[1].hash, after_failure(&stricter, &sql)[1].hash);
}

const DUE: &str = "struct Queue { lease_ms: Int, max_attempts: Int, backoff_ms: Int, max_backoff_ms: Int, table: Str }

fn limits_ok(q: Queue) -> Bool {
    q.lease_ms >= 1 && q.max_attempts >= 1 && q.backoff_ms >= 0 && q.backoff_ms <= q.max_backoff_ms
}

#[requires(limits_ok(q) && attempts >= 0)]
#[ensures(result >= q.backoff_ms && result <= q.max_backoff_ms)]
fn wait(q: Queue, attempts: Int) -> Int {
    let mut d = q.backoff_ms;
    for _i in 1..attempts { d = d.min(q.max_backoff_ms); }
    d
}

#[requires(limits_ok(q) && attempts >= 1 && now >= 0 && now <= 1000000 && q.max_backoff_ms <= 1000000)]
#[ensures(result >= now && result == now + wait(q, attempts))]
fn due(q: Queue, attempts: Int, now: Int) -> Int { now + wait(q, attempts) }
";

#[test]
fn a_callees_clauses_unfold_their_helpers_and_a_clause_call_is_the_same_term() {
    let os = obs(&[("main", DUE)], "due");
    golden("due", &dump(DUE, &os));
    let kinds: Vec<&Kind> = os.iter().map(|o| &o.kind).collect();
    let o1 = Kind::CallRequires {
        callee: "wait".into(),
        index: 0,
    };
    let e0 = Kind::ClauseStop {
        requires: false,
        index: 0,
    };
    assert_eq!(kinds, [&Kind::Vacuity, &o1, &Kind::NoStop, &e0, &Kind::Ensures(0)]);
    // `wait`'s `limits_ok(q)` is unfolded, not a function; `wait(q, attempts)` in the body and in
    // the `ensures` is one function symbol.
    let ens = &os[4].query;
    assert_eq!(ens.matches("(declare-fun ").count(), 1, "{ens}");
    assert!(os[4].assumes.contains(&Assumption::Contract {
        function: "wait".into()
    }));
}

#[test]
fn a_call_to_an_uncontracted_function_is_unfolded_and_named() {
    let src = "#[ensures(result >= 0)]
fn f(n: Int) -> Int { g(n).abs() }

fn g(n: Int) -> Int { n }
";
    let os = obs(&[("main", src)], "f");
    let unfold = Assumption::Unfold { function: "g".into() };
    assert_eq!(os.len(), 2, "{os:?}");
    assert!(os.iter().all(|o| o.assumes == [unfold.clone()]), "{os:?}");
    // `g`'s body is read at the call: the query holds no function symbol.
    assert!(os.iter().all(|o| !o.query.contains("declare-fun")), "{os:?}");
    assert_eq!(line_col(src, os[0].span.start), (2, 23));
}

#[test]
fn a_call_cycle_is_recursion() {
    let src = "#[requires(n >= 0)]
#[ensures(result >= 0)]
fn f(n: Int) -> Int { if n == 0 { 0 } else { g(n - 1) } }

#[requires(n >= 0)]
#[ensures(result >= 0)]
fn g(n: Int) -> Int { f(n) }
";
    let rs = refused(src, "f");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(&src[rs[0].span.start..rs[0].span.end], "g(n - 1)");
    assert_eq!(
        rs[0].why,
        "a call to `g`, which calls `f`: the proof would assume what it proves"
    );
    assert_eq!(
        rs[0].hint,
        "keep the function `tested`; give it an `ensures` its callers can use (stage 4), or move the loop into a contracted helper"
    );
}

#[test]
fn a_callee_clause_outside_the_fragment_is_refused() {
    let src = "#[requires(n.pow(2) >= 0)]
#[ensures(result >= 0)]
fn g(n: Int) -> Int { n * n }

#[ensures(result >= 0)]
fn f(n: Int) -> Int { g(n + n) }
";
    let rs = refused(src, "f");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(line_col(src, rs[0].span.start), (1, 12));
    assert!(rs[0].why.starts_with("`.pow()`: "), "{}", rs[0].why);
}

#[test]
fn golden_answers() {
    // `after_failure` (H84's `requires`: `limits_ok`, `now` and `max_backoff_ms` bounded): every
    // obligation proved; before H84 (`check(q)` opaque) the `+` (O2), the third `ensures`' `+`
    // (O4) and the third `ensures` itself were `sat`.
    // `due` (its callee's `limits_ok` unfolded): every obligation proved.
    let (src, sql) = jobqueue();
    let cases = [
        (
            after_failure(&src, &sql),
            &["sat", "unsat", "unsat", "unsat", "unsat", "unsat", "unsat"][..],
        ),
        (
            obs(&[("main", DUE)], "due"),
            &["sat", "unsat", "unsat", "unsat", "unsat"][..],
        ),
    ];
    for (os, want) in cases {
        let got: Option<Vec<String>> = os.iter().map(pinned::answer).collect();
        if let Some(got) = got {
            assert_eq!(got, want, "{}", os[0].function);
        }
    }
}
