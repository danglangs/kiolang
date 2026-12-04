//! C30: compiled code checks a function's contract as the interpreter does (both ways on every
//! row of language.md's semantics table), `kio test` runs it, `kio run` erases it; a clause's
//! fuel is measured (compiler-todo C30's numbers); `kio check` notes the contract. C33: loop
//! invariants the same way (every L58 row both ways, erased byte for byte, fuel per head).
use kio_host::{Interp, Kio, Limits};
use std::path::Path;
use std::process::Command;

fn kio(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

/// lang/tests/contracts.rs's fixture: `attempts > q.max_attempts` is the planted off-by-one.
const DEAD: &str = "struct Queue { max_attempts: Int, backoff_ms: Int }
enum State { Dead, Retry }
struct Outcome { state: State, next_ms: Int }
#[requires(attempts >= 1 && q.max_attempts >= 1)]
#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]
#[ensures(result.next_ms >= now)]
fn after_failure(q: Queue, attempts: Int, now: Int) -> Outcome {
    let state = if attempts > q.max_attempts { State::Dead } else { State::Retry };
    Outcome { state: state, next_ms: now + q.backoff_ms }
}
fn q() -> Queue { Queue { max_attempts: 3, backoff_ms: 1000 } }
";

/// A run's outcome: the value, or the error's message, span and `called from` span.
type Run = Result<String, (String, usize, usize, Option<(usize, usize)>)>;

fn limits() -> Limits {
    Limits {
        fuel: 200_000_000,
        ..Limits::default()
    }
}

fn outcome(r: wasmtime::Result<kio_host::RunResult>) -> Run {
    match r.unwrap() {
        Ok(o) => Ok(o.value),
        Err(d) => {
            let d = &d[0];
            let site = d.call_site.map(|s| (s.start, s.end));
            Err((d.message.clone(), d.start as usize, d.end as usize, site))
        }
    }
}

fn compiled(src: &str) -> Run {
    let mut k = Kio::new(limits()).unwrap();
    outcome(k.run(src, vec![]))
}

fn interpreted(src: &str) -> Run {
    let mut i = Interp::new(limits()).unwrap();
    outcome(i.run(src, vec![]))
}

/// Both ways agree; the run's outcome.
fn both(src: &str) -> Run {
    let (c, i) = (compiled(src), interpreted(src));
    assert_eq!(c, i, "{src}");
    c
}

/// The error of `src`, run both ways: its message, the source at its span and at its call site.
fn fails(src: &str) -> (String, String, Option<String>) {
    let (msg, s, e, site) = both(src).expect_err("a runtime error");
    (msg, src[s..e].to_string(), site.map(|(s, e)| src[s..e].to_string()))
}

#[test]
fn a_violation_names_the_clause_the_values_and_for_requires_the_call_site() {
    let src = format!("{DEAD}fn main() {{ after_failure(q(), 3, 100); }}");
    let (msg, at, site) = fails(&src);
    assert_eq!(
        msg,
        "contract violated: `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)` of after_failure\n  result.state = State::Retry\n  attempts = 3\n  q.max_attempts = 3"
    );
    assert_eq!(
        at,
        "#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]"
    );
    assert_eq!(site, None);
    let src = format!("{DEAD}fn main() {{ after_failure(q(), 0, 100); }}");
    let (msg, at, site) = fails(&src);
    assert_eq!(
        msg,
        "contract violated: `requires attempts >= 1 && q.max_attempts >= 1` of after_failure\n  attempts = 0\n  q.max_attempts = 3"
    );
    assert_eq!(at, "#[requires(attempts >= 1 && q.max_attempts >= 1)]");
    assert_eq!(site.as_deref(), Some("after_failure(q(), 0, 100)"));
    // A passing call: the value, with the clauses evaluated and their temporaries freed.
    let src = format!("{DEAD}fn main() -> Int {{ after_failure(q(), 2, 100).next_ms }}");
    assert_eq!(both(&src), Ok("1100".to_string()));
}

#[test]
fn every_exit_passes_ensures_and_a_stop_is_never_a_violation() {
    let early = "#[ensures(result >= 0)]
fn f(n: Int) -> Int { if n < 0 { return n; } n }
fn main() -> Int { f(-2) }";
    assert_eq!(
        fails(early).0,
        "contract violated: `ensures result >= 0` of f\n  result = -2"
    );
    let try_exit = "#[ensures(result.is_ok())]
fn f(x: Result<Int, Str>) -> Result<Int, Str> { let v = x?; Ok(v) }
fn main() -> Result<Int, Str> { f(Err(\"no\")) }";
    assert_eq!(
        fails(try_exit).0,
        "contract violated: `ensures result.is_ok()` of f\n  result = Err(\"no\")"
    );
    let stops = "#[ensures(result > 0)]
fn f(n: Int) -> Int { 1 / n }
fn main() -> Int { f(0) }";
    let (msg, at, _) = fails(stops);
    assert_eq!((msg.as_str(), at.as_str()), ("division by zero", "1 / n"));
}

#[test]
fn a_stop_inside_a_clause_is_the_third_kind_at_the_clause() {
    let src = "#[requires(xs[0] >= 0)]
fn f(xs: List<Int>) -> Int { xs.len() }
fn main() -> Int { f([]) }";
    let (msg, at, _) = fails(src);
    assert_eq!(msg, "contract clause stopped: index 0 out of bounds for length 0");
    assert_eq!(at, "#[requires(xs[0] >= 0)]");
    // Deeper: a stop in a function the clause calls, an `assert_eq` included (no `sides`).
    let deep = "fn pick(xs: List<Int>) -> Int { assert_eq(xs.len(), 1); xs[0] }
#[ensures(pick(xs) == result)]
fn f(xs: List<Int>) -> Int { 1 }
fn main() -> Int { f([1, 2]) }";
    let (msg, at, _) = fails(deep);
    assert_eq!(msg, "contract clause stopped: assert_eq failed\n  left: 2\n right: 1");
    assert_eq!(at, "#[ensures(pick(xs) == result)]");
}

#[test]
fn no_contract_is_checked_while_a_clause_runs() {
    // `bound`'s own ensures is false on every call; evaluated inside `f`'s clause it is not
    // checked, so the run reports `f`'s violation, not `bound`'s.
    let src = "#[ensures(result > 100)]
fn bound(n: Int) -> Int { n }
#[ensures(result <= bound(n))]
fn f(n: Int) -> Int { n + 1 }
fn main() -> Int { f(1) }";
    let (msg, at, _) = fails(src);
    assert_eq!(
        msg,
        "contract violated: `ensures result <= bound(n)` of f\n  result = 2\n  n = 1"
    );
    assert_eq!(at, "#[ensures(result <= bound(n))]");
    // Called from a body, `bound` is checked.
    let src = "#[ensures(result > 100)]
fn bound(n: Int) -> Int { n }
fn main() -> Int { bound(1) }";
    assert_eq!(
        fails(src).0,
        "contract violated: `ensures result > 100` of bound\n  result = 1"
    );
}

#[test]
fn a_call_through_a_value_or_a_built_in_names_its_site() {
    // The second element breaks `requires`: the call site is the `map` call, as `apply`'s.
    let src = "#[requires(n > 0)]
fn half(n: Int) -> Int { n / 2 }
fn main() -> List<Int> { [2, 0].map(half) }";
    let (msg, _, site) = fails(src);
    assert_eq!(msg, "contract violated: `requires n > 0` of half\n  n = 0");
    assert_eq!(site.as_deref(), Some("[2, 0].map(half)"));
    // Through a closure in the built-in, the site is the call written in the closure.
    let src = "#[requires(n > 0)]
fn half(n: Int) -> Int { n / 2 }
fn main() -> List<Int> { [2, 0].map(|x| half(x)) }";
    assert_eq!(fails(src).2.as_deref(), Some("half(x)"));
    // A function value called directly.
    let src = "#[requires(n > 0)]
fn half(n: Int) -> Int { n / 2 }
fn main() -> Int { let g = half; g(2) + g(0) }";
    assert_eq!(fails(src).2.as_deref(), Some("g(0)"));
    // A contracted function passed to `all`: every call checked, the run completes.
    let src = "#[requires(n >= 0)]
#[ensures(result == (n % 2 == 0))]
fn even(n: Int) -> Bool { n % 2 == 0 }
fn main() -> Bool { [2, 4, 6].all(even) }";
    assert_eq!(both(src), Ok("true".to_string()));
}

#[test]
fn heap_values_in_clauses_are_shown_and_freed() {
    // Clauses over lists, strings and structs on every call: the run ends with nothing alive
    // (the runtime traps on a leak), on the test heap too (`KIO_TEST_HEAP=1`).
    let src = "struct P { name: Str, tags: List<Str> }
#[requires(p.name.len() > 0 && p.tags.all(|t| t.len() > 0))]
#[ensures(result.tags.len() == p.tags.len() + 1)]
#[ensures(result.name == p.name + \"!\")]
fn tag(p: P, t: Str) -> P { let mut ts = p.tags; ts.push(t); P { name: p.name + \"!\", tags: ts } }
fn main() -> Int {
  let mut p = P { name: \"a\", tags: [] };
  for i in 0..50 { p = tag(p, \"t\" + i.to_str()); }
  p.tags.len()
}";
    assert_eq!(both(src), Ok("50".to_string()));
    // A violation shows the heap values it names, each clipped as `assert_eq` clips.
    let src = "struct P { name: Str, tags: List<Str> }
#[ensures(result.tags.len() == p.tags.len() + 1)]
fn tag(p: P, t: Str) -> P { P { name: p.name, tags: p.tags } }
fn main() -> Int { tag(P { name: \"a\", tags: [\"x\", \"y\"] }, \"z\").tags.len() }";
    assert_eq!(
        fails(src).0,
        "contract violated: `ensures result.tags.len() == p.tags.len() + 1` of tag\n  result.tags = [\"x\", \"y\"]\n  p.tags = [\"x\", \"y\"]"
    );
    let long = "#[ensures(result.len() == xs.len())]
fn same(xs: List<Int>) -> List<Int> { let mut ys = xs; ys.push(0); ys }
fn main() -> Int { let mut xs: List<Int> = []; for i in 0..3000 { xs.push(i); } same(xs).len() }";
    let (msg, _, _) = fails(long);
    let lines: Vec<&str> = msg.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(
        lines[1].starts_with("  result = [0, 1, 2,") && lines[1].ends_with("..."),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("  xs = [0, 1, 2,") && lines[2].ends_with("..."),
        "{}",
        lines[2]
    );
}

#[test]
fn kio_test_checks_and_kio_run_erases() {
    let t = tempfile::tempdir().unwrap();
    let prog = format!(
        "{DEAD}fn main() -> Int {{ after_failure(q(), 3, 100).next_ms }}
#[test]
fn retries_below_the_limit() {{ assert_eq(after_failure(q(), 2, 0).state, State::Retry); }}
#[test]
fn dead_at_the_limit() {{ after_failure(q(), 3, 0); }}
"
    );
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    // `kio test`: the clause is evaluated on every call; the planted bug fails the test that
    // reaches it with the clause and the values, as a runtime error at the clause.
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        out,
        "FAIL dead_at_the_limit  (contracts: after_failure 3 clauses)\n  prog.kio:5:1: contract violated: `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)` of after_failure\n    result.state = State::Retry\n    attempts = 3\n    q.max_attempts = 3\n  hint: the body returned a value the contract excludes; fix the body, or the clause if the requirement changed\nok   retries_below_the_limit  (contracts: after_failure 3 clauses)\n1 passed, 1 failed\n"
    );
    // `kio run`: every clause erased, the same call runs and the wrong value flows on.
    let (code, out, err) = kio(t.path(), &["run", "prog.kio"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out.lines().last(), Some("1100"));
}

#[test]
fn a_requires_false_in_a_propertys_own_body_discards_the_case() {
    let t = tempfile::tempdir().unwrap();
    let prog = format!(
        "{DEAD}fn step(a: Int) -> Outcome {{ after_failure(q(), a, 100) }}
#[test]
fn direct(attempts: Int) {{ after_failure(q(), attempts.within(-5, 2), 100); }}
#[test]
fn in_a_closure(attempts: Int) {{ [attempts.within(-5, 2)].map(|a| after_failure(q(), a, 100)); }}
#[test]
fn deeper(attempts: Int) {{ step(attempts.within(-5, 2)); }}
"
    );
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio", "--json", "--cases", "40"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}{err}"));
    let test = |name: &str| {
        v["tests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .clone()
    };
    // Written in the property's body (or a closure of it), a false `requires` discards the case,
    // as `assume(false)` does: below 90% of them, the property passes.
    for name in ["direct", "in_a_closure"] {
        let t = test(name);
        assert_eq!(t["ok"], true, "{t}");
        assert!(t["discarded"].as_u64().unwrap() > 0, "{t}");
    }
    // Deeper, the body under test made an invalid call: a violation fails the property.
    let deeper = test("deeper");
    assert_eq!(deeper["ok"], false, "{deeper}");
    assert!(
        deeper["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("contract violated: `requires attempts >= 1"),
        "{deeper}"
    );
    assert_eq!(code, 1, "{out}");
}

/// Fuel of a run of `src`.
fn fuel(src: &str) -> u64 {
    let mut kio = Kio::new(limits()).unwrap();
    match kio.run(src, vec![]).unwrap() {
        Ok(_) => kio.used().unwrap().fuel,
        Err(d) => panic!("{}", d[0].message),
    }
}

/// The fuel a clause adds to a call (compiler-todo C30's measurement): PROP-CT-P1's
/// `after_failure` called 1,000 times with each clause alone and with all four, against the
/// body alone. The wrapper around a contracted body (`#[ensures(true)]`) is a fixed cost; an
/// `Int` or enum comparison clause adds a few fuel to it (an enum's `==` is inline: C32);
/// a call in a clause (`check(q)`) costs that call.
#[test]
fn a_clause_costs_tens_of_fuel_per_call() {
    let program = |contract: &str| {
        format!(
            "struct Queue {{ max_attempts: Int, backoff_ms: Int, max_backoff_ms: Int, table: Str }}
enum State {{ Dead, Retry }}
struct Outcome {{ state: State, next_ms: Int }}
fn check(q: Queue) -> Option<Str> {{ if q.table.len() == 0 {{ Some(\"no table\") }} else {{ None }} }}
fn backoff(q: Queue, attempts: Int) -> Int {{
  let mut d = q.backoff_ms;
  for i in 1..attempts {{ if d > q.max_backoff_ms / 2 {{ return q.max_backoff_ms; }} d = d * 2; }}
  d
}}
{contract}
fn after_failure(q: Queue, attempts: Int, now: Int) -> Outcome {{
  let state = if attempts >= q.max_attempts {{ State::Dead }} else {{ State::Retry }};
  Outcome {{ state: state, next_ms: now + backoff(q, attempts) }}
}}
fn main() -> Int {{
  let q = Queue {{ max_attempts: 5, backoff_ms: 1000, max_backoff_ms: 3600000, table: \"jobs\" }};
  let mut sum = 0;
  for i in 0..1000 {{ sum = sum + after_failure(q, i % 7 + 1, i).next_ms; }}
  sum
}}"
        )
    };
    let body = fuel(&program(""));
    let clauses = [
        ("requires attempts >= 1", "#[requires(attempts >= 1)]"),
        (
            "requires check(q).is_none() && attempts >= 1",
            "#[requires(check(q).is_none() && attempts >= 1)]",
        ),
        (
            "ensures result.state == State::Dead || result.state == State::Retry",
            "#[ensures(result.state == State::Dead || result.state == State::Retry)]",
        ),
        (
            "ensures (result.state == State::Dead) == (attempts >= q.max_attempts)",
            "#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]",
        ),
        (
            "ensures result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms",
            "#[ensures(result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms)]",
        ),
    ];
    let wrapper = (fuel(&program("#[ensures(true)]")) - body) / 1000;
    println!(
        "after_failure body: {} fuel per call; the wrapper: +{wrapper}",
        body / 1000
    );
    assert!(wrapper < 60, "{wrapper}");
    let mut all = String::new();
    for (name, attr) in clauses {
        let per_call = (fuel(&program(attr)) - body) / 1000;
        println!(
            "{name}: +{per_call} fuel per call ({} over the wrapper)",
            per_call - wrapper
        );
        if !name.contains("check(q)") {
            assert!(per_call - wrapper < 40, "{name}: {per_call}");
        }
        if !name.contains("check(q)") {
            all += attr;
            all += "\n";
        }
    }
    let per_call = (fuel(&program(&all)) - body) / 1000;
    println!("the four comparison clauses: +{per_call} fuel per call");
}

#[test]
fn check_notes_the_contract_and_its_mode() {
    let t = tempfile::tempdir().unwrap();
    let prog = "fn main() -> Int { half(4) }

#[requires(n >= 0)]
#[ensures(result * 2 <= n)]
fn half(n: Int) -> Int { n / 2 }
";
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["check", "prog.kio"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "main : none\nhalf : none  (contract: 2 clauses, checked in tests)\n"
    );
}

/// H73: `kio test --json` reports a violation as an error of kind `contract` with the clause,
/// its values and, for a `requires`, the call site; the text shows them on lines of their own.
#[test]
fn a_violation_in_kio_test_json_is_a_contract_error() {
    let t = tempfile::tempdir().unwrap();
    let prog = "#[requires(n >= 0)]
fn f(n: Int) -> Int { n }
fn step(a: Int) -> Int { f(a) }
#[test]
fn neg() { step(-2); }
";
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio", "--json"]);
    assert_eq!(code, 1, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = &v["tests"][0]["error"];
    assert_eq!(e["kind"], "contract", "{e}");
    assert_eq!(e["function"], "f");
    assert_eq!(e["clause"], "requires");
    assert_eq!(e["index"], 1);
    // L58b: only an invariant's has a loop and an iteration.
    assert_eq!(
        (&e["loop"], &e["iteration"]),
        (&serde_json::Value::Null, &serde_json::Value::Null)
    );
    assert_eq!(e["text"], "n >= 0");
    assert_eq!(e["span"], serde_json::json!({"file": "prog.kio", "line": 1, "col": 1}));
    assert_eq!(e["values"], serde_json::json!([{"name": "n", "value": "-2"}]));
    assert_eq!(
        e["call_site"],
        serde_json::json!({"file": "prog.kio", "line": 3, "col": 26})
    );
    assert_eq!(
        e["hint"],
        "the caller must establish it: check before the call, or weaken the clause"
    );
    assert_eq!(
        v["tests"][0]["contracts"],
        serde_json::json!([{"function": "f", "clauses": 1, "invariants": []}])
    );
    let (_, out, _) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(
        out,
        "FAIL neg  (contracts: f 1 clause)
  prog.kio:1:1: contract violated: `requires n >= 0` of f
    called from prog.kio:3:26
    n = -2
  hint: the caller must establish it: check before the call, or weaken the clause
0 passed, 1 failed
"
    );
}

/// H73: a property that discards most of its inputs at a `requires` is weak, with the discards
/// per clause; a test that asserts nothing and reaches no contract gets a note.
#[test]
fn kio_test_notes_weak_properties_and_empty_tests() {
    let t = tempfile::tempdir().unwrap();
    let prog = "#[requires(n >= 0)]
fn f(n: Int) -> Int { n }
#[test]
fn mostly(x: Int) { f(x.within(-9, 2)); }
#[test]
fn nothing() { let y = 1 + 1; }
#[test]
fn asserts() { assert_eq(1 + 1, 2); }
";
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(code, 0, "{out}{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "ok   asserts");
    assert!(
        lines[1].starts_with("ok   mostly  (100 cases compiled; seed 1; ")
            && lines[1].ends_with(" at f requires 1); weak; contracts: f 1 clause)"),
        "{out}"
    );
    assert!(lines[2].starts_with("note: mostly is weak: "), "{out}");
    assert_eq!(lines[3], "ok   nothing");
    assert_eq!(lines[4], "note: nothing asserts nothing and reaches no contract");
    let (_, out, _) = kio(t.path(), &["test", "prog.kio", "--json", "--filter", "mostly"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let row = &v["tests"][0];
    assert_eq!(row["weak"], true, "{row}");
    assert_eq!(row["discards"][0]["function"], "f");
    assert_eq!(row["discards"][0]["cases"], row["discarded"], "{row}");
}

/// H73: `kio run --contracts` checks every clause for that run: a violating run fails, and the
/// audit start line and `--json`'s `used` say so; without it the clauses are erased.
#[test]
fn kio_run_contracts_turns_checking_on() {
    let t = tempfile::tempdir().unwrap();
    let prog = "#[ensures(result * 2 <= n)]
fn half(n: Int) -> Int { n / 2 + 1 }
fn main() -> Int { half(4) }
";
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["run", "prog.kio", "--audit", "off.log"]);
    assert_eq!((code, out.as_str()), (0, "3\n"), "{err}");
    let (code, out, err) = kio(t.path(), &["run", "prog.kio", "--contracts", "--audit", "on.log"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(
        err,
        "prog.kio:1:1: error: contract violated: `ensures result * 2 <= n` of half
  result = 3
  n = 4
  hint: the body returned a value the contract excludes; fix the body, or the clause if the requirement changed
"
    );
    let start = |f: &str| {
        std::fs::read_to_string(t.path().join(f))
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string()
    };
    assert!(
        start("off.log").contains(r#","contracts":"off","#),
        "{}",
        start("off.log")
    );
    assert!(start("on.log").contains(r#","contracts":"on","#), "{}", start("on.log"));
    for (flags, used) in [(&["--json"][..], "off"), (&["--json", "--contracts"][..], "on")] {
        let mut args = vec!["run", "prog.kio"];
        args.extend(flags);
        let (_, out, _) = kio(t.path(), &args);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["used"]["contracts"], used, "{out}");
    }
    let (code, _, err) = kio(t.path(), &["run", "prog.kio", "--contracts", "--listen", "127.0.0.1:0"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("`--contracts` is not for --listen"), "{err}");
}

/// C33: `kio test` and `kio run --contracts` check an invariant at every loop head; `kio run`
/// erases it, so a broken one lets the run finish; `kio check` notes it.
#[test]
fn kio_test_checks_an_invariant_and_kio_run_erases_it() {
    let prog = "fn main() -> Int { count(3) }

fn count(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i <= n)]
    while i < n { i += 1; }
    i
}

#[test]
fn counts() { assert_eq(count(3), 3); }
";
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "ok   counts  (contracts: count invariant 1.1)\n1 passed, 0 failed\n"),
        "{err}"
    );
    let (code, out, err) = kio(t.path(), &["check", "prog.kio"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("count : none  (1 invariant, checked in tests)"), "{out}");
    assert_eq!(both(prog), Ok("3".to_string()));
    let broken = prog.replace("i <= n", "i < n");
    std::fs::write(t.path().join("broken.kio"), &broken).unwrap();
    let (code, out, _) = kio(t.path(), &["test", "broken.kio"]);
    assert_eq!(code, 1, "{out}");
    // L58b: the line names the iteration, as the message does.
    assert!(
        out.starts_with("FAIL counts  (contracts: count invariant 1.1)\n  broken.kio:5:5: contract violated: `invariant i < n` of count, after iteration 3\n    i = 3\n    n = 3\n"),
        "{out}"
    );
    assert_eq!(
        fails(&broken),
        (
            "contract violated: `invariant i < n` of count, after iteration 3\n  i = 3\n  n = 3".to_string(),
            "#[invariant(i < n)]".to_string(),
            None
        )
    );
    let (code, out, err) = kio(t.path(), &["run", "broken.kio"]);
    assert_eq!((code, out.as_str()), (0, "3\n"), "{err}");
    let (code, _, err) = kio(t.path(), &["run", "broken.kio", "--contracts"]);
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "broken.kio:5:5: error: contract violated: `invariant i < n` of count, after iteration 3
  i = 3
  n = 3
  hint: an iteration breaks it: fix the body, or the invariant if it was wrong
"
    );
}

/// L58b: `kio test --json` reports a false invariant as a `contract` error with its loop, index
/// and iteration (0 on entry), each with its hint; a test's `contracts` note names the
/// invariants it may run, and a test that asserts nothing but reaches one gets no note.
#[test]
fn a_false_invariant_in_kio_test_json() {
    let prog = "#[ensures(result >= 0)]
fn count(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i >= 0)]
    #[invariant(i < 3)]
    while i < n { i += 1; }
    let mut s = 0;
    #[invariant(s < 1)]
    for j in 0..n { s += j; }
    i + s
}

fn start(n: Int) -> Int {
    let mut k = n;
    #[invariant(k == 0)]
    while k > 0 { k -= 1; }
    k
}

#[test]
fn breaks() { count(5); }

#[test]
fn entry() { start(2); }

#[test]
fn quiet() { start(0); }
";
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), prog).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio", "--json"]);
    assert_eq!(code, 1, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = &v["tests"][0]["error"];
    assert_eq!(
        (&e["kind"], &e["clause"], &e["loop"], &e["index"], &e["iteration"]),
        (&"contract".into(), &"invariant".into(), &1.into(), &2.into(), &3.into()),
        "{e}"
    );
    assert_eq!(e["values"], serde_json::json!([{"name": "i", "value": "3"}]));
    assert_eq!(e["call_site"], serde_json::Value::Null);
    assert_eq!(
        e["hint"],
        "an iteration breaks it: fix the body, or the invariant if it was wrong"
    );
    assert_eq!(
        v["tests"][0]["contracts"],
        serde_json::json!([{"function": "count", "clauses": 1, "invariants": ["1.1", "1.2", "2.1"]}])
    );
    let e = &v["tests"][1]["error"];
    assert_eq!(
        (&e["loop"], &e["index"], &e["iteration"]),
        (&1.into(), &1.into(), &0.into()),
        "{e}"
    );
    assert_eq!(
        e["hint"],
        "the code before the loop leaves it false: fix that code, or the invariant"
    );
    let q = &v["tests"][2];
    assert_eq!((&q["ok"], &q["notes"]), (&true.into(), &serde_json::json!([])), "{q}");
    let (_, out, _) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(
        out,
        "FAIL breaks  (contracts: count 1 clause, count invariant 1.1, count invariant 1.2, count invariant 2.1)
  prog.kio:5:5: contract violated: `invariant i < 3` of count, after iteration 3
    i = 3
  hint: an iteration breaks it: fix the body, or the invariant if it was wrong
FAIL entry  (contracts: start invariant 1.1)
  prog.kio:15:5: contract violated: `invariant k == 0` of start, on entry
    k = 2
  hint: the code before the loop leaves it false: fix that code, or the invariant
ok   quiet  (contracts: start invariant 1.1)
1 passed, 2 failed
"
    );
}

/// Each row of L58's semantics (language.md "Invariants") both ways: the message with its
/// iteration and values, and the span, or the value.
#[test]
fn every_invariant_row_agrees_both_ways() {
    let main =
        |pre: &str, inv: &str, rest: &str| format!("fn main() -> Int {{\n{pre}\n#[invariant({inv})]\n{rest}\n}}");
    let w = "let mut i = 0;";
    let rows: [(String, &str); 16] = [
        // On entry, after an iteration, at the final head.
        (main(w, "i > 0", "while i < 5 { i += 1; }\ni"), "contract violated: `invariant i > 0` of main, on entry\n  i = 0"),
        (main(w, "i <= 3", "while i < 5 { i += 1; }\ni"), "contract violated: `invariant i <= 3` of main, after iteration 4\n  i = 4"),
        (main(w, "i < 3", "while i < 3 { i += 1; }\ni"), "contract violated: `invariant i < 3` of main, after iteration 3\n  i = 3"),
        // Two invariants held at every head.
        (main("let mut i = 0;\nlet mut s = 0;\n#[invariant(i >= 0 && i <= 4)]", "s == i * 2", "while i < 4 { i += 1; s += 2; }\ns"), "8"),
        // A range loop's variable is the next value: `b` at the final head, `a` on an empty range.
        (main("let mut s = 0;", "s == i * (i - 1) / 2", "for i in 0..5 { s += i; }\ns"), "10"),
        (main("let mut s = 0;", "i < 5", "for i in 2..5 { s += i; }\ns"), "contract violated: `invariant i < 5` of main, after iteration 3\n  i = 5"),
        (main("let mut s = 0;", "i == 5", "for i in 5..3 { s += i; }\ns"), "0"),
        (main("let mut s = 0;", "i == 3", "for i in 5..3 { s += i; }\ns"), "contract violated: `invariant i == 3` of main, on entry\n  i = 5"),
        // `continue` reaches the head; `break` and `return` do not.
        (main("let mut i = 0;\nlet mut k = 0;", "k < 2", "while i < 5 { i += 1; if i < 4 { k += 1; continue; } }\nk"), "contract violated: `invariant k < 2` of main, after iteration 2\n  k = 2"),
        (main("let mut k = 0;\nlet mut s = 0;", "k < 2", "for i in 0..5 { if i < 3 { k += 1; continue; } s += i; }\ns"), "contract violated: `invariant k < 2` of main, after iteration 2\n  k = 2"),
        (main("let mut k = 0;", "k == 0", "while true { k = 1; break; }\nk"), "1"),
        ("fn f() -> Int {\nlet mut k = 0;\n#[invariant(k == 0)]\nfor i in 0..10 { k = i + 1; return k; }\nk\n}\nfn main() -> Int { f() }".to_string(), "1"),
        // An inner loop's count starts again at each entry; the outer one's counts on.
        (main("let mut total = 0;\nfor i in 0..3 {\nlet mut j = 0;", "j < 2 || i < 1", "while j < 3 { j += 1; total += 1; }\n}\ntotal"), "contract violated: `invariant j < 2 || i < 1` of main, after iteration 2\n  j = 2\n  i = 1"),
        (main("let mut total = 0;", "total < 5", "for i in 0..3 { let mut j = 0; while j < 3 { j += 1; total += 1; } }\ntotal"), "contract violated: `invariant total < 5` of main, after iteration 2\n  total = 6"),
        // A field path and the loop variable shown; heap values freed at every head.
        ("struct P { n: Int }\nfn main() -> Int {\nlet mut p = P { n: 0 };\nlet mut c = 0;\n#[invariant(p.n + c <= i)]\nfor i in 0..3 { p.n = p.n + 1; c += 1; }\nc\n}".to_string(), "contract violated: `invariant p.n + c <= i` of main, after iteration 1\n  p.n = 1\n  c = 1\n  i = 1"),
        (main("let mut xs: List<Str> = [];\nlet mut s = \"\";", "xs.len() == i && s.len() == i && xs.all(|x| x.len() == 1)", "for i in 0..40 { xs.push(\"x\"); s = s + \"y\"; }\nxs.len()"), "40"),
    ];
    for (src, want) in rows {
        match both(&src) {
            Ok(v) => assert_eq!(v, want, "{src}"),
            Err((msg, s, e, _)) => {
                assert_eq!(msg, want, "{src}");
                assert!(src[s..e].starts_with("#[invariant("), "{src}");
            }
        }
    }
    // A violation shows a heap value, clipped, and the run frees what it holds.
    let src = main(
        "let mut xs: List<Int> = [];",
        "xs.len() < 3",
        "for i in 0..5 { xs.push(i); }\nxs.len()",
    );
    assert_eq!(
        fails(&src).0,
        "contract violated: `invariant xs.len() < 3` of main, after iteration 3\n  xs = [0, 1, 2]"
    );
    // In a closure the function it is written in is named; a closure called in a loop.
    let closure = "fn f() -> Int {
    let g = |n: Int| { let mut i = 0; #[invariant(i < 1)] while i < n { i += 1; } i };
    g(2)
}
fn main() -> Int { f() }";
    assert_eq!(
        fails(closure).0,
        "contract violated: `invariant i < 1` of f, after iteration 1\n  i = 1"
    );
    let called = "fn main() -> Int {
    let add = |a: Int, b: Int| a + b;
    let mut s = 0;
    #[invariant(add(s, 0) == i * (i - 1) / 2 && [0, 1, 2, 3].filter(|x| x < i).len() == i)]
    for i in 0..4 { s = add(s, i); }
    s
}";
    assert_eq!(both(called), Ok("6".to_string()));
}

/// A stop inside an invariant is `contract clause stopped` at the attribute; a limit stays the
/// limit (fuel compiled, the deadline interpreted); at a range loop's final head `b[i]` is out of bounds although `i < b.len()` held in
/// every pass (codegen's bounds fact is the body's, not the head's).
#[test]
fn a_stop_inside_an_invariant_is_a_stopped_clause() {
    let src = "fn main() -> Int {
    let xs: List<Int> = [];
    #[invariant(xs[i] >= 0)]
    for i in 0..1 { }
    1
}";
    let (msg, at, _) = fails(src);
    assert_eq!(msg, "contract clause stopped: index 0 out of bounds for length 0");
    assert_eq!(at, "#[invariant(xs[i] >= 0)]");
    let head = "fn main() -> Int {
    let b = \"abc\".to_bytes();
    let mut s = 0;
    #[invariant(b[i] > 0)]
    for i in 0..b.len() { s += b[i]; }
    s
}";
    let (msg, at, _) = fails(head);
    assert_eq!(msg, "contract clause stopped: index 3 out of bounds for length 3");
    assert_eq!(at, "#[invariant(b[i] > 0)]");
    let slow = "fn slow(n: Int) -> Bool { let mut i = 0; while i < n { i += 1; } true }
fn main() -> Int {
    let mut k = 0;
    #[invariant(slow(1000000000))]
    while k < 1 { k += 1; }
    k
}";
    let mut k = Kio::new(Limits {
        fuel: 1_000_000,
        ..Limits::default()
    })
    .unwrap();
    let msg = format!("{:#}", k.run(slow, vec![]).expect_err("a limit"));
    assert!(msg.starts_with("out of fuel"), "{msg}");
    // The interpreter has no fuel: its limit is the deadline, never a stopped clause either.
    let mut i = Interp::new(Limits {
        timeout_secs: 1,
        ..Limits::default()
    })
    .unwrap();
    let msg = format!("{:#}", i.run(slow, vec![]).expect_err("a limit"));
    assert!(msg.starts_with("timed out after 1 s"), "{msg}");
}

/// No invariant is checked inside a clause (open_questions 1062): a loop in a function a clause
/// calls runs unchecked; called from a body, it is checked.
#[test]
fn a_loop_in_a_function_a_clause_calls_is_not_checked() {
    let src = "fn count(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i < 2)]
    while i < n { i += 1; }
    i
}
#[ensures(result == count(n))]
fn f(n: Int) -> Int { n }
fn main() -> Int { f(3) }";
    assert_eq!(both(src), Ok("3".to_string()));
    let body = src.replace("fn main() -> Int { f(3) }", "fn main() -> Int { count(3) }");
    assert_eq!(
        fails(&body).0,
        "contract violated: `invariant i < 2` of count, after iteration 2\n  i = 2"
    );
}

/// Each invariant is a profile row `f{invariant L.K}` (L58's numbering, a closure's loops among
/// its function's), one call per evaluation.
#[test]
fn an_invariant_is_a_profile_row_per_evaluation() {
    let src = "fn main() -> Int {
    let mut s = 0;
    #[invariant(s >= 0)]
    #[invariant(s < 100)]
    for i in 0..10 {
        let g = |n: Int| { let mut j = 0; #[invariant(j <= n)] while j < n { j += 1; } j };
        s += g(2);
    }
    let mut k = 0;
    #[invariant(k <= 3)]
    while k < 3 { k += 1; }
    s + k
}";
    let mut kio = Kio::new(limits()).unwrap();
    kio.fuel_profile();
    assert_eq!(outcome(kio.run(src, vec![])), Ok("23".to_string()));
    let p = kio.take_profile().unwrap();
    let calls = |name: &str| p.rows().iter().find(|(n, _)| *n == name).map(|(_, r)| r.calls);
    assert_eq!(calls("main{invariant 1.1}"), Some(11));
    assert_eq!(calls("main{invariant 1.2}"), Some(11));
    assert_eq!(calls("main{invariant 2.1}"), Some(30));
    assert_eq!(calls("main{invariant 3.1}"), Some(4));
}

/// `kio run` erases every invariant: the module is byte for byte the one of the program with
/// its invariants blanked to spaces (the same spans).
#[test]
fn an_erased_invariant_leaves_the_module_byte_identical() {
    let src = "struct P { n: Int }
fn count(n: Int) -> Int {
    let mut i = 0;
    let mut p = P { n: 0 };
    #[invariant(i <= n && p.n == i)]
    #[invariant(\"abc\".len() == 3)]
    while i < n { i += 1; p.n += 1; }
    let mut s = 0;
    #[invariant(s >= 0)]
    for j in 0..n { s += j; }
    i + s
}
fn main() -> Int { count(4) }";
    let mut blank = src.to_string();
    while let Some(at) = blank.find("#[invariant(") {
        let end = at + blank[at..].find(")]\n").unwrap() + 2;
        blank.replace_range(at..end, &" ".repeat(end - at));
    }
    assert!(!blank.contains("invariant"));
    let mut kio = Kio::new(limits()).unwrap();
    kio.contracts(false);
    let files = |s: &str| vec![("prog".to_string(), s.to_string())];
    let (erased, _) = kio.wasm_and_native(&files(src)).unwrap();
    let (blanked, _) = kio.wasm_and_native(&files(&blank)).unwrap();
    assert!(erased == blanked, "the erased module differs");
    kio.contracts(true);
    let (checked, _) = kio.wasm_and_native(&files(src)).unwrap();
    assert!(checked != blanked);
}

/// The fuel an invariant adds per loop head (compiler-todo C33's measurement): a `while` over
/// 1,000 iterations (1,001 heads) with one `Int` comparison invariant, against the same loop
/// without it, checked and erased.
#[test]
fn an_invariant_costs_a_few_fuel_per_head() {
    let program = |inv: &str| {
        format!("fn main() -> Int {{\n    let mut i = 0;\n    let mut s = 0;\n    {inv}\n    while i < 1000 {{ s += i; i += 1; }}\n    s\n}}")
    };
    let with = program("#[invariant(i <= 1000)]");
    let without = program("");
    let erased = |src: &str| {
        let mut kio = Kio::new(limits()).unwrap();
        kio.contracts(false);
        assert!(outcome(kio.run(src, vec![])).is_ok());
        kio.used().unwrap().fuel
    };
    assert_eq!(erased(&with), erased(&without), "an erased invariant costs nothing");
    let base = fuel(&without);
    let per_head = (fuel(&with) - base) as f64 / 1001.0;
    // A second invariant adds its check alone: the rest of the first's cost is the count.
    let two = (fuel(&program("#[invariant(i <= 1000)]\n    #[invariant(s >= 0)]")) - base) as f64 / 1001.0;
    let check = two - per_head;
    println!(
        "loop of 1,000 iterations: {base} fuel; an `i <= 1000` invariant: +{per_head:.1} per head (the check {check:.1}, the count {:.1})",
        per_head - check
    );
    assert!(per_head < 30.0 && per_head - check < 10.0, "{per_head} {check}");
}
