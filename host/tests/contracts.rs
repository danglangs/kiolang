//! C30: compiled code checks a function's contract as the interpreter does (both ways on every
//! row of language.md's semantics table), `kio test` runs it, `kio run` erases it; a clause's
//! fuel is measured (compiler-todo C30's numbers); `kio check` notes the contract.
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
        serde_json::json!([{"function": "f", "clauses": 1}])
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

/// L58: until C33 compiles invariants, the compiled paths refuse a program with one (no silent
/// erasure); `kio check` accepts it and notes it; the interpreter checks it.
#[test]
fn compiled_test_and_run_refuse_a_program_with_an_invariant() {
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
    let hint = "hint: run the tests with the interpreter build, or remove the `#[invariant]` lines until \
                the release that compiles them";
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        out,
        format!("FAIL counts\n  prog.kio:5:5: invariants are not compiled yet\n  {hint}\n0 passed, 1 failed\n")
    );
    let (code, out, err) = kio(t.path(), &["run", "prog.kio"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert_eq!(
        err,
        format!("prog.kio:5:5: error: invariants are not compiled yet\n  {hint}\n")
    );
    let (code, out, err) = kio(t.path(), &["check", "prog.kio"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("count : none  (1 invariant, checked in tests)"), "{out}");
    // The interpreter checks it: true here, and false with the bound broken.
    assert_eq!(interpreted(prog), Ok("3".to_string()));
    let broken = prog.replace("i <= n", "i < n");
    let (msg, ..) = interpreted(&broken).unwrap_err();
    assert_eq!(
        msg,
        "contract violated: `invariant i < n` of count, after iteration 3\n  i = 3\n  n = 3"
    );
    // A test whose own loop has one refuses only that test.
    let other =
        format!("{prog}\n#[test]\nfn own() {{ let mut i = 0; #[invariant(i <= 1)] while i < 1 {{ i += 1; }} }}\n")
            .replace("#[invariant(i <= n)]\n    ", "");
    std::fs::write(t.path().join("other.kio"), &other).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "other.kio"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        out.starts_with("ok   counts\nFAIL own\n  other.kio:13:27: invariants are not compiled yet\n"),
        "{out}"
    );
}
