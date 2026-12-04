//! L54: `#[requires(..)]` and `#[ensures(..)]` on pure functions, checked by the interpreter.
use lang::eval::{run_module, DISCARDED};
use lang::lower::lower_entry;
use lang::prop::case_entry;
use lang::{check, Caps, RunErr, Value, CLAUSE_RESERVED};

mod common;

struct NoCaps;
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }
}

fn rejects(src: &str, msg: &str, hint: &str, at: &str) {
    let diags = check(src, &common::caps()).expect_err("should be rejected");
    assert_eq!(diags.len(), 1, "{src}\n{diags:?}");
    let d = &diags[0];
    let found = (
        d.msg.as_str(),
        d.hint.as_deref().unwrap_or(""),
        &src[d.span.start..d.span.end],
    );
    assert_eq!(found, (msg, hint, at), "{src}");
}

/// Runs `entry` of `src` in the interpreter; a test with data parameters on the case `args`.
fn exec(src: &str, entry: &str, args: &[Value]) -> Result<Value, RunErr> {
    let p = check(src, &common::caps()).unwrap_or_else(|d| panic!("{src}\n{d:?}"));
    let mut m = lower_entry(&p, &common::caps(), entry);
    if !args.is_empty() {
        case_entry(&mut m, args);
    }
    common::big_stack(move || run_module(&m, &mut NoCaps))
}

/// The error of running `entry`: its message and the source its span covers.
fn fails(src: &str, entry: &str, args: &[Value]) -> (String, String) {
    let e = exec(src, entry, args).expect_err("should fail");
    (e.msg, src[e.span.start..e.span.end].to_string())
}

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
fn main() {}
";

#[test]
fn a_contract_goes_on_a_pure_top_level_function() {
    let hint = "factor the decision into a function without capabilities and put the contract there";
    rejects(
        "#[ensures(result >= 0)]\nfn f(d: Dir) -> Int { 1 }\nfn main() {}",
        "a contract goes on a pure function: `f` takes `d: Dir`",
        hint,
        "#[ensures(result >= 0)]",
    );
    rejects(
        "#[requires(n > 0)]\nfn f(n: Int, g: fn(Dir) -> Int) -> Int { n }\nfn main() {}",
        "a contract goes on a pure function: `f` takes `g: fn(Dir) -> Int`",
        hint,
        "#[requires(n > 0)]",
    );
    rejects(
        "#[requires(true)]\nfn main() {}",
        "`main` has no contract: its parameters are the grants",
        hint,
        "#[requires(true)]",
    );
    rejects(
        "#[requires(true)]\nfn init(d: Dir) -> Result<Int, Str> { Ok(1) }\nfn main() {}",
        "`init` has no contract: its parameters are the grants",
        hint,
        "#[requires(true)]",
    );
    rejects(
        "#[ensures(true)]\n#[test]\nfn t() {}\nfn main() {}",
        "a test has no contract",
        "put the contract on the function the test calls",
        "#[ensures(true)]",
    );
    rejects(
        "#[requires(x > 0)]\nstruct S { x: Int }\nfn main() {}",
        "a contract clause goes on a function",
        "put it on the line before a function at the top level of a file",
        "#[requires(x > 0)]",
    );
    rejects(
        "#[ensures(result == 1)]\nfn f(result: Int) -> Int { 1 }\nfn main() {}",
        "a contracted function cannot name a parameter `result`",
        "`result` is the return value in `ensures`; rename the parameter",
        "result: Int",
    );
    rejects(
        "#[derive(Debug)]\nfn f() {}\nfn main() {}",
        "unknown attribute `#[derive(..)]`",
        "kio's attributes are `#[test]`, `#[requires(..)]`, `#[ensures(..)]` and `#[invariant(..)]`",
        "#[derive(Debug)]",
    );
}

#[test]
fn a_clause_is_a_bool_over_the_parameters_and_result() {
    rejects(
        "#[requires(result > 0)]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "`result` is the return value, known only in `ensures`",
        "move the condition to `#[ensures(..)]`",
        "result",
    );
    rejects(
        "#[ensures(old(n) == n)]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "there is no `old(..)`: a parameter is immutable",
        "write the parameter itself; its value in `ensures` is its value at entry",
        "old",
    );
    rejects(
        "#[ensures(n + 1)]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "expected Bool, found Int",
        "",
        "n + 1",
    );
    rejects(
        "#[ensures(m == 1)]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "unknown name `m`",
        "did you mean `n`?",
        "m",
    );
    let hint = "a clause is the condition itself: write the `Bool` expression";
    rejects(
        "#[ensures({ assert(n > 0, \"n\"); true })]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "`assert` is not allowed in a contract clause",
        hint,
        "assert(n > 0, \"n\")",
    );
    rejects(
        "#[requires({ assume(n > 0); true })]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "`assume` is not allowed in a contract clause",
        hint,
        "assume(n > 0)",
    );
    rejects(
        "#[ensures(result.unwrap() > 0)]\nfn f(n: Int) -> Option<Int> { Some(n) }\nfn main() {}",
        "`unwrap` is not allowed in a contract clause",
        "use `match`, `is_some()`, `is_ok()` or `unwrap_or`",
        "result.unwrap()",
    );
    rejects(
        "#[ensures(result.expect(\"some\") > 0)]\nfn f(n: Int) -> Option<Int> { Some(n) }\nfn main() {}",
        "`expect` is not allowed in a contract clause",
        "use `match`, `is_some()`, `is_ok()` or `unwrap_or`",
        "result.expect(\"some\")",
    );
    rejects(
        "#[ensures(result.unwrap_err() > 0)]\nfn f(n: Int) -> Result<Str, Int> { Err(n) }\nfn main() {}",
        "`unwrap_err` is not allowed in a contract clause",
        "use `match`, `is_some()`, `is_ok()` or `unwrap_or`",
        "result.unwrap_err()",
    );
    let hint = "a clause is one `Bool` expression: write the condition, with `if` or `match` for cases";
    rejects(
        "#[ensures({ if n < 0 { return true; } result >= 0 })]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "`return` is not allowed in a contract clause",
        hint,
        "return true;",
    );
    // In a closure written in the clause too.
    rejects(
        "#[requires(xs.all(|x| { return x >= 0; }))]\nfn f(xs: List<Int>) -> Int { 1 }\nfn main() {}",
        "`return` is not allowed in a contract clause",
        hint,
        "return x >= 0;",
    );
    // `?` returns from the function as `return` does (C30 found it accepted): refused, with the
    // match to write instead; in a closure written in the clause too.
    let hint = "a clause is one `Bool` expression: match on the `Option` or `Result` instead \
                (`match result { Some(v) => .., None => .. }`)";
    rejects(
        "#[ensures(result? > 0)]\nfn f(n: Int) -> Option<Int> { Some(n) }\nfn main() {}",
        "`?` is not allowed in a contract clause",
        hint,
        "result?",
    );
    rejects(
        "#[ensures(xs.all(|x| { x? > 0 }))]\nfn f(xs: List<Option<Int>>) -> Option<Int> { Some(1) }\nfn main() {}",
        "`?` is not allowed in a contract clause",
        hint,
        "x?",
    );
    // `mod tests` is test code; a contract is the function's promise to every caller, so a clause
    // cannot call into it even when only tests reach the function (unlike a body, L41).
    for main in [
        "mod tests;\n#[ensures(tests::ok(result))]\nfn f(n: Int) -> Int { n }\nfn main() { f(1); }",
        "mod tests;\n#[ensures(tests::ok(result))]\nfn f(n: Int) -> Int { n }\nfn main() {}\n#[test]\nfn t() { f(1); }",
    ] {
        let files = [("main", main), ("tests", "pub fn ok(n: Int) -> Bool { n > 0 }")];
        let diags = lang::check_files_for_tests(&files, &common::caps()).expect_err("should be rejected");
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].msg, "`tests::ok` is in `mod tests`; only tests may use it");
        assert_eq!(&files[0].1[diags[0].span.start..diags[0].span.end], "tests::ok");
    }
}

/// The names in the fenced block after the `<!-- clause-reserved-names -->` marker of
/// docs/language.md.
fn documented_clause_names() -> Vec<String> {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/language.md")).unwrap();
    let after = doc
        .split("<!-- clause-reserved-names -->")
        .nth(1)
        .expect("marker in language.md");
    let block = after.split("```").nth(1).expect("fenced block after the marker");
    block.split_whitespace().map(String::from).collect()
}

/// D12 for clauses: language.md lists the names the checker reserves inside a clause, and each
/// is refused as a call in a clause and as a contracted function's parameter, but is an ordinary
/// name everywhere else.
#[test]
fn language_md_lists_the_names_reserved_in_a_clause() {
    let mut want: Vec<String> = CLAUSE_RESERVED.iter().map(|s| s.to_string()).collect();
    let mut got = documented_clause_names();
    want.sort();
    got.sort();
    assert_eq!(got, want, "update the block in docs/language.md");
    for name in &got {
        let (msg, hint) = match name.as_str() {
            "result" => (
                "`result` is the return value, known only in `ensures`".to_string(),
                "move the condition to `#[ensures(..)]`",
            ),
            "old" => (
                "there is no `old(..)`: a parameter is immutable".to_string(),
                "write the parameter itself; its value in `ensures` is its value at entry",
            ),
            "invariant" => (
                "`invariant` is reserved in a contract clause".to_string(),
                "an invariant is an attribute on a loop: `#[invariant(..)]` before `while` or `for`",
            ),
            _ => (
                format!("`{name}` is reserved in a contract clause"),
                "a clause is one `Bool` expression; `#[requires(..)]` and `#[ensures(..)]` are separate attributes",
            ),
        };
        // A program defines the function: outside a clause the name is its own; in one it is refused.
        let own = format!("fn {name}(n: Int) -> Bool {{ n > 0 }}\nfn main() -> Bool {{ {name}(1) }}");
        check(&own, &common::caps()).unwrap_or_else(|d| panic!("{own}\n{d:?}"));
        let src = format!("{own}\n#[requires({name}(n))]\nfn f(n: Int) -> Int {{ n }}");
        rejects(&src, &msg, hint, name);
        let param = format!("#[ensures(true)]\nfn f({name}: Int) -> Int {{ 1 }}\nfn main() {{}}");
        let hint = match name.as_str() {
            "result" => "`result` is the return value in `ensures`; rename the parameter".to_string(),
            _ => format!("`{name}` is reserved inside a contract clause; rename the parameter"),
        };
        rejects(
            &param,
            &format!("a contracted function cannot name a parameter `{name}`"),
            &hint,
            &format!("{name}: Int"),
        );
    }
}

#[test]
fn a_violated_ensures_names_the_clause_the_function_and_the_values() {
    let src = DEAD.replace("fn main() {}", "fn main() { after_failure(q(), 3, 100); }");
    let (msg, at) = fails(&src, "main", &[]);
    assert_eq!(
        msg,
        "contract violated: `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)` of after_failure\n  result.state = State::Retry\n  attempts = 3\n  q.max_attempts = 3"
    );
    assert_eq!(
        at,
        "#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]"
    );
}

#[test]
fn a_violated_requires_blames_the_call_site() {
    let src = DEAD.replace("fn main() {}", "fn main() { after_failure(q(), 0, 100); }");
    let e = exec(&src, "main", &[]).unwrap_err();
    assert_eq!(
        e.msg,
        "contract violated: `requires attempts >= 1 && q.max_attempts >= 1` of after_failure\n  attempts = 0\n  q.max_attempts = 3"
    );
    assert_eq!(
        &src[e.span.start..e.span.end],
        "#[requires(attempts >= 1 && q.max_attempts >= 1)]"
    );
    let site = e.call_site.expect("a requires violation names its call site");
    assert_eq!(&src[site.start..site.end], "after_failure(q(), 0, 100)");
    // The same call from an example test is a violation too.
    let src = DEAD.to_string() + "#[test]\nfn t() { after_failure(q(), 0, 100); }";
    let e = exec(&src, "t", &[]).unwrap_err();
    assert!(e.msg.starts_with("contract violated: `requires"), "{}", e.msg);
}

#[test]
fn a_requires_false_in_a_propertys_own_body_discards_the_case() {
    let direct = DEAD.to_string() + "#[test]\nfn t(attempts: Int) { after_failure(q(), attempts, 100); }";
    assert_eq!(fails(&direct, "t", &[Value::Int(0)]).0, DISCARDED);
    assert!(exec(&direct, "t", &[Value::Int(2)]).is_ok());
    // In a closure written in the property's body too.
    let closure = DEAD.to_string() + "#[test]\nfn t(attempts: Int) { [attempts].map(|a| after_failure(q(), a, 100)); }";
    assert_eq!(fails(&closure, "t", &[Value::Int(0)]).0, DISCARDED);
    // Deeper, the body under test made an invalid call: a violation.
    let deep = DEAD.to_string()
        + "fn step(a: Int) -> Outcome { after_failure(q(), a - 1, 100) }\n#[test]\nfn t(attempts: Int) { step(attempts); }";
    let (msg, _) = fails(&deep, "t", &[Value::Int(1)]);
    assert!(msg.starts_with("contract violated: `requires attempts >= 1"), "{msg}");
}

#[test]
fn a_property_with_no_assert_uses_the_contract_as_its_oracle() {
    let src = DEAD.to_string() + "#[test]\nfn t(attempts: Int) { after_failure(q(), attempts.within(1, 20), 100); }";
    // `attempts == max_attempts` is the planted off-by-one: the second ensures catches it.
    assert!(exec(&src, "t", &[Value::Int(2)]).is_ok());
    let (msg, _) = fails(&src, "t", &[Value::Int(3)]);
    assert!(
        msg.contains("`ensures (result.state == State::Dead) == (attempts >= q.max_attempts)`"),
        "{msg}"
    );
    assert!(
        msg.ends_with("\n  result.state = State::Retry\n  attempts = 3\n  q.max_attempts = 3"),
        "{msg}"
    );
}

#[test]
fn every_exit_passes_ensures_and_a_stopped_body_reports_the_stop() {
    let early = "#[ensures(result >= 0)]
fn f(n: Int) -> Int { if n < 0 { return n; } n }
fn main() -> Int { f(-2) }";
    let (msg, at) = fails(early, "main", &[]);
    assert_eq!(msg, "contract violated: `ensures result >= 0` of f\n  result = -2");
    assert_eq!(at, "#[ensures(result >= 0)]");
    let try_exit = "#[ensures(result.is_ok())]
fn f(x: Result<Int, Str>) -> Result<Int, Str> { let v = x?; Ok(v) }
fn main() -> Result<Int, Str> { f(Err(\"no\")) }";
    let (msg, _) = fails(try_exit, "main", &[]);
    assert_eq!(
        msg,
        "contract violated: `ensures result.is_ok()` of f\n  result = Err(\"no\")"
    );
    // The body stops: no `ensures` is evaluated, so the stop is never read as a violation.
    let stops = "#[ensures(result > 0)]
fn f(n: Int) -> Int { 1 / n }
fn main() -> Int { f(0) }";
    assert_eq!(
        fails(stops, "main", &[]),
        ("division by zero".to_string(), "1 / n".to_string())
    );
}

#[test]
fn a_stop_inside_a_clause_is_a_third_kind() {
    let src = "#[requires(xs[0] >= 0)]
fn f(xs: List<Int>) -> Int { xs.len() }
fn main() -> Int { f([]) }";
    let (msg, at) = fails(src, "main", &[]);
    assert_eq!(msg, "contract clause stopped: index 0 out of bounds for length 0");
    assert_eq!(at, "#[requires(xs[0] >= 0)]");
}

/// A host whose `tick` fails after `left` calls and loop passes, as the deadline does.
struct Deadline(u32);
impl Caps for Deadline {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }

    fn tick(&mut self) -> Result<(), String> {
        self.0 = self.0.checked_sub(1).ok_or_else(|| "deadline exceeded".to_string())?;
        Ok(())
    }
}

#[test]
fn a_limit_stop_inside_a_clause_stays_the_limits_error() {
    // The host's deadline, hit while a clause loops: the deadline's own message, not a stopped
    // clause and not a violation.
    let src = "fn slow(n: Int) -> Bool { let mut i = 0; while i < n { i += 1; } true }
#[requires(slow(n))]
fn f(n: Int) -> Int { n }
fn main() -> Int { f(1000) }";
    let p = check(src, &common::caps()).unwrap();
    let m = lower_entry(&p, &common::caps(), "main");
    let e = run_module(&m, &mut Deadline(50)).unwrap_err();
    assert_eq!(e.msg, "deadline exceeded");
    assert!(e.limit);
    // Nothing else trips it: the same program with time passes.
    assert_eq!(run_module(&m, &mut Deadline(10_000)).unwrap(), Value::Int(1000));
    // The call depth, hit inside a clause: the depth's error, as outside one.
    let deep = "fn down(n: Int) -> Bool { if n == 0 { true } else { down(n - 1) } }
#[ensures(down(n))]
fn f(n: Int) -> Int { n }
fn main() -> Int { f(100000) }";
    let e = exec(deep, "main", &[]).unwrap_err();
    assert_eq!(e.msg, "evaluation is too deep");
    assert!(e.limit);
    // A runtime error inside a clause is the third kind, and not a limit.
    let e = exec(
        "#[requires(xs[0] >= 0)]\nfn f(xs: List<Int>) -> Int { 1 }\nfn main() -> Int { f([]) }",
        "main",
        &[],
    )
    .unwrap_err();
    assert!(e.msg.starts_with("contract clause stopped: "), "{}", e.msg);
    assert!(!e.limit);
}

#[test]
fn kio_check_notes_a_contract_after_the_functions_line() {
    // A reached pure function with a contract gets a line of its own; `--all`'s report does not change.
    let src = DEAD.replace("fn main() {}", "fn main() -> Int { after_failure(q(), 1, 0).next_ms }");
    let p = check(&src, &common::caps()).unwrap();
    assert_eq!(
        lang::shown_report(&p),
        "main          : none\nafter_failure : none  (contract: 3 clauses, checked in tests)\n\n1 more uses no capability; --all lists every function"
    );
    assert!(lang::report(&p).lines().all(|l| !l.contains("contract")));
    // Reached only from a test: under that heading. One clause is singular.
    let src = "#[ensures(result >= 0)]\npub fn f(n: Int) -> Int { n }\nfn main() {}\n#[test]\nfn t() { f(1); }";
    let p = lang::check_files_for_tests(&[("main", src)], &common::caps()).unwrap();
    assert_eq!(
        lang::shown_report(&p),
        "main : none\n\nreached only from tests:\nf    : none  (contract: 1 clause, checked in tests)"
    );
    // A library: each pub fn's line.
    let lib = "#[ensures(result >= 0)]\npub fn f(n: Int) -> Int { n }\npub fn g(n: Int) -> Int { n }";
    let p = lang::check_files_for_tests(&[("lib", lib)], &common::caps()).unwrap();
    assert_eq!(
        lang::library_report(&p),
        "f : none  (contract: 1 clause, checked in tests)\ng : none"
    );
}

#[test]
fn a_call_inside_a_clause_checks_no_contract() {
    // `bound`'s own `requires` would fail on `n == 0`; a clause calls it unchecked, so
    // `ensures result <= bound(n)` on `f(0)` does not recurse into a violation of `bound`.
    let src = "#[requires(n >= 1)]
#[ensures(result == n * 2)]
fn bound(n: Int) -> Int { n * 2 }
#[ensures(result <= bound(n))]
fn f(n: Int) -> Int { n }
fn main() -> Int { f(0) }";
    assert_eq!(exec(src, "main", &[]).unwrap(), Value::Int(0));
    // Outside a clause the same call is checked.
    let outside = src.replace("fn main() -> Int { f(0) }", "fn main() -> Int { bound(0) }");
    assert!(fails(&outside, "main", &[])
        .0
        .starts_with("contract violated: `requires n >= 1` of bound"));
}

#[test]
fn a_passing_contract_returns_the_value_and_may_use_closures_and_pure_calls() {
    let src = "fn non_negative(xs: List<Int>) -> Bool { xs.all(|x| x >= 0) }
#[requires(non_negative(xs))]
#[ensures(result >= 0 && xs.all(|x| x <= result))]
fn max(xs: List<Int>) -> Int { let mut m = 0; for x in xs { m = m.max(x); } m }
fn main() -> Int { max([3, 9, 2]) }";
    assert_eq!(exec(src, "main", &[]).unwrap(), Value::Int(9));
    let (msg, _) = fails(&src.replace("max([3, 9, 2])", "max([3, -9, 2])"), "main", &[]);
    assert_eq!(
        msg,
        "contract violated: `requires non_negative(xs)` of max\n  xs = [3, -9, 2]"
    );
}

/// libs/jobqueue's test suite as `kio test` reads it (tests.kio, the library, sqlmigrate), from
/// `dir`.
fn jobqueue_files(dir: &str) -> [(&'static str, String); 3] {
    let read = |p: String| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    [
        ("tests", read(format!("{dir}/tests.kio"))),
        ("jobqueue", read(format!("{dir}/jobqueue.kio"))),
        ("sqlmigrate", read(format!("{dir}/../sqlmigrate/sqlmigrate.kio"))),
    ]
}

/// libs/jobqueue's suite under the interpreter, as far as it needs no `Db`: every example test and
/// property without a capability parameter, the properties for 40 cases each at seed 1. The
/// contracts on `after_failure`, `backoff` and `parse_state` are checked on every call; a case may be discarded,
/// none may fail.
#[test]
fn jobqueues_pure_suite_passes_in_the_interpreter() {
    use lang::prop::{generate, inputs, size_of_case, Rng};
    let files = jobqueue_files(concat!(env!("CARGO_MANIFEST_DIR"), "/../libs/jobqueue"));
    let refs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let p = lang::check_files_for_tests(&refs, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
    let mut ran = Vec::new();
    for t in p.tests().iter().filter(|t| t.params.is_empty()) {
        let m = lower_entry(&p, &common::caps(), &t.name);
        let tys = inputs(&m);
        let cases = if tys.is_empty() { 1 } else { 40 };
        for i in 0..cases {
            let mut rng = Rng::for_case(1, i as u64);
            let args: Vec<Value> = tys
                .iter()
                .map(|(_, ty)| generate(&m, ty, &mut rng, size_of_case(i)))
                .collect();
            let mut case = m.clone();
            if !tys.is_empty() {
                case_entry(&mut case, &args);
            }
            match common::big_stack(move || run_module(&case, &mut NoCaps)) {
                Ok(_) => {}
                Err(e) if e.msg == DISCARDED => {}
                Err(e) => panic!("{} case {i}: {}", t.name, e.msg),
            }
        }
        ran.push(t.name.clone());
    }
    assert_eq!(
        ran,
        [
            "after_failure_holds",
            "after_failure_is_dead_at_the_limit",
            "backoff_doubles_to_its_cap",
            "backoff_holds",
            "backoff_is_bounded_and_monotone",
            "check_names_what_is_wrong",
            "limits_ok_is_check_on_the_numbers",
            "parse_state_holds",
            "states_round_trip",
            "steps_are_flows_schema_for_jobs",
        ]
    );
}

/// PROP-CT-P1's measurement, run by hand: `KIO_P1_DIR=libs/jobqueue cargo test -p lang --test
/// contracts p1_measure -- --nocapture --ignored`. Runs property `KIO_P1_TEST` (default
/// `after_failure_holds`) of `$KIO_P1_DIR/tests.kio` for `KIO_P1_CASES` (default 100) cases at
/// seed 1 in the interpreter, and prints each verdict count, the first failure, and the steps
/// evaluated in `after_failure`, `backoff` and `check` (the interpreter's cost, as `--profile`).
#[test]
#[ignore]
fn p1_measure() {
    use lang::prop::{generate, inputs, size_of_case, Rng};
    let Ok(dir) = std::env::var("KIO_P1_DIR") else { return };
    let files = jobqueue_files(&dir);
    let refs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let p = lang::check_files_for_tests(&refs, &common::caps()).unwrap_or_else(|d| panic!("{d:?}"));
    let test = std::env::var("KIO_P1_TEST").unwrap_or("after_failure_holds".to_string());
    let n: usize = std::env::var("KIO_P1_CASES").map_or(100, |s| s.parse().unwrap());
    let m = lower_entry(&p, &common::caps(), &test);
    let tys = inputs(&m);
    struct Profiled(lang::profile::Profile);
    impl Caps for Profiled {
        fn has(&self, _: &str, _: &str) -> bool {
            false
        }
        fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
            Err("no capabilities granted".to_string())
        }
        fn profile(&mut self) -> Option<&mut lang::profile::Profile> {
            Some(&mut self.0)
        }
    }
    let (mut ok, mut discarded, mut failed) = (0, 0, 0);
    let mut first: Option<RunErr> = None;
    let mut rows: std::collections::BTreeMap<String, lang::profile::Row> = Default::default();
    for i in 0..n {
        let mut rng = Rng::for_case(1, i as u64);
        let args: Vec<Value> = tys
            .iter()
            .map(|(_, t)| generate(&m, t, &mut rng, size_of_case(i)))
            .collect();
        let mut case = m.clone();
        case_entry(&mut case, &args);
        let mut caps = Profiled(Default::default());
        let r = run_module(&case, &mut caps);
        for (name, row) in caps.0.rows() {
            let e = rows.entry(name.to_string()).or_default();
            e.calls += row.calls;
            e.own += row.own;
            e.inclusive += row.inclusive;
        }
        match r {
            Ok(_) => ok += 1,
            Err(e) if e.msg == DISCARDED => discarded += 1,
            Err(e) => {
                failed += 1;
                first.get_or_insert(e);
            }
        }
    }
    println!("P1 {test}: {n} cases: {ok} ok, {discarded} discarded, {failed} failed");
    if let Some(e) = first {
        let (file, src) = &files[e.span.file as usize];
        let (l, c) = lang::line_col(src, e.span.start);
        println!("P1 first failure at {file}.kio:{l}:{c}:\n{}", e.msg);
    }
    let total: u64 = rows.values().map(|r| r.own).sum();
    println!("P1 steps: total {total} over {n} cases");
    for name in [
        "jobqueue::after_failure",
        "jobqueue::backoff",
        "jobqueue::check",
        "jobqueue::state_str",
    ] {
        if let Some(r) = rows.get(name) {
            println!(
                "P1 row {name}: calls {} own {} inclusive {}",
                r.calls, r.own, r.inclusive
            );
        }
    }
}
