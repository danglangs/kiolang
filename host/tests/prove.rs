//! H81: `kio check --prove` (contracts.md 3.3). Each status on a small program, the replayed
//! counterexample and its pasted test failing under `kio test`, a model that does not replay, the
//! exits and the no-solver error. The solver is the pinned z3 `KIO_Z3` names
//! (tools/install-z3.sh): without it these are skipped with a note, and under CI they fail.

use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::Command;

/// The pinned z3's path, or `None` (with a note) when `KIO_Z3` is not set.
fn z3() -> Option<String> {
    match std::env::var("KIO_Z3") {
        Ok(p) => Some(p),
        Err(_) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI installs z3: KIO_Z3=$(tools/install-z3.sh)"
            );
            let note = "note: KIO_Z3 is not set, so `kio check --prove` is not run (tools/install-z3.sh)\n";
            let _ = std::io::stderr().write_all(note.as_bytes());
            None
        }
    }
}

fn kio(cwd: &Path, args: &[&str], path: Option<&str>) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kio"));
    c.args(args).current_dir(cwd);
    if let Some(p) = path {
        c.env("PATH", p);
    }
    let out = c.output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

/// `kio check prog.kio --prove` on `src` in a new directory: the exit, the output, the
/// directory. Every output is checked here: no line holds both `unknown` and `proved`.
fn prove(src: &str, z3: &str) -> (i32, String, tempfile::TempDir) {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), src).unwrap();
    let (code, out, err) = kio(t.path(), &["check", "prog.kio", "--prove", "--solver", z3], None);
    assert!(err.is_empty(), "{err}");
    for l in out.lines() {
        assert!(!(l.contains("unknown") && l.contains("proved")), "{l}\n{out}");
    }
    (code, out, t)
}

/// The `--json` object's `proofs` of `src`, and the exit.
fn proofs(src: &str, z3: &str) -> (i32, Value) {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), src).unwrap();
    let (code, out, err) = kio(
        t.path(),
        &["check", "prog.kio", "--prove", "--solver", z3, "--json"],
        None,
    );
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (code, v["proofs"].clone())
}

/// The block printed under function `f`'s line: its lines up to the next function's.
fn block<'a>(out: &'a str, f: &str) -> Vec<&'a str> {
    let mut lines = out.lines().skip_while(|l| !l.starts_with(&format!("{f} ")));
    let mut b = vec![lines.next().unwrap_or_else(|| panic!("no `{f}` in\n{out}"))];
    b.extend(lines.take_while(|l| l.starts_with("  ")));
    b
}

const PROVED: &str = "#[requires(a >= 0 && b >= 0 && a <= 1000 && b <= 1000)]
#[ensures(result >= a)]
fn add(a: Int, b: Int) -> Int { a + b }
fn main() { let x = add(1, 2); }
";

#[test]
fn a_proved_ensures_names_the_solver_and_its_limit() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(PROVED, &z3);
    assert_eq!(code, 0, "{out}");
    let b = block(&out, "add");
    assert!(b[0].starts_with("add  : none  (contract: 2 clauses"), "{out}");
    assert_eq!(b.len(), 3, "{out}");
    assert!(
        b[1].starts_with("  proved        no overflow at prog.kio:3:35  z3 4.15.3, rlimit "),
        "{out}"
    );
    assert!(
        b[2].starts_with("  proved        ensures 1 `result >= a` at prog.kio:2:1  z3 4.15.3, rlimit "),
        "{out}"
    );
}

const OVERFLOW: &str = "#[requires(a >= 0 && b >= 0)]
#[ensures(result >= a)]
fn add(a: Int, b: Int) -> Int { a + b }
fn main() { let x = add(1, 2); }
";

#[test]
fn an_overflow_is_refuted_with_its_values_and_the_pasted_test_fails() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(OVERFLOW, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "add");
    assert_eq!(b[1], "  refuted       no overflow at prog.kio:3:35", "{out}");
    assert_eq!(
        b[3], "                3 | fn add(a: Int, b: Int) -> Int { a + b }",
        "{out}"
    );
    assert_eq!(b[4], "                  |                                   ^", "{out}");
    assert!(b[5].starts_with("                values: a = "), "{out}");
    assert_eq!(
        b[6],
        "                hint: add a `requires` bounding the operands, or use `checked_add`"
    );
    assert_eq!(b[7], "                test (paste it; `kio test` fails on it):");
    assert_eq!(b[9], "                  fn add_refuted_overflow_line_3() {");
    // The values overflow: a + b past i64.
    let (_, j) = proofs(OVERFLOW, &z3);
    let o = &j["functions"][0]["obligations"][0];
    assert_eq!(o["status"], "refuted", "{j}");
    let n = |k: &str| o["values"][k].as_str().unwrap().parse::<i128>().unwrap();
    assert!(n("a") >= 0 && n("b") >= 0 && n("a") + n("b") > i64::MAX as i128, "{o}");
    // Pasted into the program, `kio test` fails on the same stop.
    let test = o["test"].as_str().unwrap();
    let src = format!("{OVERFLOW}{test}\n");
    std::fs::write(t.path().join("prog.kio"), src).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("FAIL add_refuted_overflow_line_3"), "{out}");
    assert!(out.contains("prog.kio:3:33: Int overflow"), "{out}");
}

const ENSURES: &str = "#[ensures(result > a)]
fn inc(a: Int) -> Int { a }
fn main() { let x = inc(1); }
";

#[test]
fn a_broken_ensures_is_refuted_and_its_test_fails_on_the_clause() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(ENSURES, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "inc");
    assert_eq!(b[1], "  refuted       ensures 1 `result > a` at prog.kio:1:1", "{out}");
    assert!(
        out.contains("                hint: `inc` breaks this `ensures` on these values: fix the body, or the clause")
    );
    let (_, j) = proofs(ENSURES, &z3);
    let test = j["functions"][0]["obligations"][0]["test"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(t.path().join("prog.kio"), format!("{ENSURES}{test}\n")).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("contract violated: `ensures result > a` of inc"), "{out}");
}

const CALLS: &str = "#[requires(n > 0)]
fn pos(n: Int) -> Int { n }
#[requires(n >= 0)]
fn calls_pos(n: Int) -> Int { pos(n) }
#[ensures(result <= n + 1)]
fn same(n: Int) -> Int { n }
fn main() { let x = calls_pos(1) + same(1); }
";

#[test]
fn a_callees_requires_and_a_clause_overflow_are_refuted() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(CALLS, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "calls_pos");
    assert_eq!(
        b[1], "  refuted       call to `pos`: requires 1 `n > 0` at prog.kio:4:31",
        "{out}"
    );
    assert!(b.contains(&"                values: n = 0"), "{out}");
    assert!(b.contains(
        &"                hint: establish `pos`'s `requires` before the call, or add it to `calls_pos`'s `requires`"
    ));
    let b = block(&out, "same");
    assert_eq!(
        b[1], "  refuted       no overflow in ensures 1 at prog.kio:5:23",
        "{out}"
    );
    assert!(b.contains(&"                values: n = 9223372036854775807"), "{out}");
    // Over the integers the clause holds: `n <= n + 1`.
    assert!(
        b.iter()
            .any(|l| l.starts_with("  proved        ensures 1 `result <= n + 1`")),
        "{out}"
    );
}

const LOOP: &str = "#[ensures(result >= 0)]
fn total(xs: List<Int>) -> Int {
    let mut t = 0;
    for x in xs { t += x.abs(); }
    t
}
fn main() { let x = total([1]); }
";

#[test]
fn a_loop_is_unknown_with_its_hint() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(LOOP, &z3);
    assert_eq!(code, 0, "{out}");
    let b = block(&out, "total");
    assert_eq!(
        b[1..],
        [
            "  unknown       not in fragment at prog.kio:4:5: a `for` loop: a loop needs an invariant, which kio cannot state yet",
            "                  |",
            "                4 |     for x in xs { t += x.abs(); }",
            "                  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^",
            "                hint: keep the function `tested`; give it an `ensures` its callers can use (stage 4), or move the loop into a contracted helper",
        ],
        "{out}"
    );
}

const WEAK: &str = "#[requires(n >= 0)]
#[ensures(result >= 0)]
fn half(n: Int) -> Int { n / 2 }
#[requires(n >= 0)]
#[ensures(result <= n)]
fn use_half(n: Int) -> Int { half(n) }
fn main() { let x = use_half(4); }
";

#[test]
fn a_model_that_does_not_replay_is_unknown_naming_the_callee() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(WEAK, &z3);
    assert_eq!(code, 0, "{out}");
    let b = block(&out, "use_half");
    let line = b
        .iter()
        .find(|l| l.starts_with("  unknown       ensures 1 `result <= n`"))
        .expect(&out);
    // The model picks `half`'s result above `n`, which its contract allows and its body never returns.
    assert!(
        line.contains(": counterexample did not replay: it needs `half` to return ")
            && line.ends_with(", which its contract allows"),
        "{line}"
    );
    assert!(
        b.contains(&"                hint: strengthen `half`'s `ensures`"),
        "{out}"
    );
    assert!(
        b.contains(&"                assumes `half`'s contract (unknown)"),
        "{out}"
    );
    assert!(
        b.iter()
            .any(|l| l.starts_with("  proved        call to `half`: requires 1 `n >= 0`")),
        "{out}"
    );
}

const VACUOUS: &str = "#[requires(n > 0)]
#[requires(n < 0)]
#[ensures(result == n)]
fn never(n: Int) -> Int { n }
fn main() { let x = never(1); }
";

#[test]
fn contradictory_requires_are_contradictory_naming_both() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(VACUOUS, &z3);
    assert_eq!(code, 0, "{out}");
    let b = block(&out, "never");
    assert_eq!(
        b[1..],
        [
            "  contradictory the assumptions at prog.kio:1:1: requires 1 and requires 2 contradict",
            "                hint: a contradiction proves anything: fix the clause",
            "  contradictory ensures 1 `result == n` at prog.kio:3:1: its assumptions contradict (above)",
        ],
        "{out}"
    );
    assert!(!out.contains("proved"), "{out}");
}

#[test]
fn jobqueue_after_failure_is_proved_through_backoff_and_unknown_through_check() {
    let Some(z3) = z3() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../libs/jobqueue");
    let (code, out, err) = kio(&dir, &["check", "jobqueue.kio", "--prove", "--solver", &z3], None);
    assert_eq!(code, 0, "{out}{err}");
    let b = block(&out, "after_failure");
    let status: Vec<&str> = b
        .iter()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .copied()
        .collect();
    let words: Vec<&str> = status.iter().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(
        words,
        ["proved", "unknown", "proved", "proved", "unknown", "unknown"],
        "{out}"
    );
    assert!(status[1].ends_with(
        "no overflow at jobqueue.kio:172:42: counterexample did not replay: it needs `check` to return None, which the proof cannot rule out"
    ));
    assert!(
        b.contains(&"                assumes `check(..)` returns, `backoff`'s contract (unknown)"),
        "{out}"
    );
    let b = block(&out, "backoff");
    assert!(
        b[1].starts_with("  unknown       not in fragment at jobqueue.kio:107:5: a `for` loop"),
        "{out}"
    );
}

#[test]
fn the_json_carries_each_obligation() {
    let Some(z3) = z3() else { return };
    let (code, j) = proofs(WEAK, &z3);
    assert_eq!(code, 0);
    assert_eq!(j["solver"]["version"], "4.15.3");
    assert_eq!(j["solver"]["sha256"].as_str().unwrap().len(), 64);
    let fs = j["functions"].as_array().unwrap();
    let names: Vec<&str> = fs.iter().map(|f| f["function"].as_str().unwrap()).collect();
    assert_eq!(names, ["half", "use_half"]);
    assert_eq!(fs[0]["status"], "unknown");
    assert_eq!(fs[0]["obligations"][0]["kind"], "fragment");
    let os = fs[1]["obligations"].as_array().unwrap();
    let o = &os[0];
    assert_eq!(o["kind"], "call_requires");
    assert_eq!((o["callee"].clone(), o["clause"].clone()), ("half".into(), 1.into()));
    assert_eq!(o["status"], "proved");
    assert_eq!(o["span"], serde_json::json!({"file": "prog.kio", "line": 6, "col": 30}));
    assert_eq!(o["obligation"].as_str().unwrap().len(), 64);
    assert!(o["rlimit"].as_u64().unwrap() > 0);
    let o = &os[1];
    assert_eq!(o["kind"], "ensures");
    assert_eq!(o["status"], "unknown");
    assert_eq!(o["hint"], "strengthen `half`'s `ensures`");
    assert_eq!(
        o["assumes"],
        serde_json::json!([{"kind": "contract", "name": "half", "status": "unknown"}])
    );
    assert!(o["values"].is_null() && o["test"].is_null(), "{o}");
    let keys: Vec<&str> = o.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "assumes",
            "callee",
            "clause",
            "hint",
            "kind",
            "obligation",
            "reason",
            "rlimit",
            "solver",
            "span",
            "status",
            "test",
            "values",
            "what"
        ]
    );
}

#[test]
fn a_program_without_contracts_has_nothing_to_prove() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove("fn main() { }\n", &z3);
    assert_eq!(code, 0);
    assert_eq!(out, "main : none\nno contracted function to prove\n");
}

#[test]
fn without_a_solver_prove_is_an_error_naming_the_install() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), PROVED).unwrap();
    // No `z3` on PATH, no `--solver`.
    let empty = t.path().to_str().unwrap();
    let (code, out, err) = kio(t.path(), &["check", "prog.kio", "--prove"], Some(empty));
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "kio: no solver: z3 4.15.3 not found\n  hint: tools/install-z3.sh, or --solver PATH\n"
    );
    let (code, _, err) = kio(t.path(), &["check", "prog.kio", "--prove", "--solver", "nope/z3"], None);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "kio: no solver: z3 4.15.3 not found at nope/z3\n  hint: tools/install-z3.sh, or --solver PATH\n"
    );
    let (code, out, _) = kio(t.path(), &["check", "prog.kio", "--prove", "--json"], Some(empty));
    assert_eq!(code, 2);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["errors"][0]["kind"], "solver");
    assert_eq!(v["errors"][0]["hint"], "tools/install-z3.sh, or --solver PATH");
    let (code, _, err) = kio(t.path(), &["check", "prog.kio", "--solver", "z3"], None);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "kio: `--solver` names the solver `--prove` runs\n  hint: kio check <prog.kio> --prove --solver PATH\n"
    );
}
