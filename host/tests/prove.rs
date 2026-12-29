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
    assert_eq!(b[9], "                  fn add_refuted_overflow_line_3_col_35() {");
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
    assert!(out.contains("FAIL add_refuted_overflow_line_3_col_35"), "{out}");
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
fn a_loop_without_an_invariant_is_havoc() {
    // H102: `for x in xs` is encoded, each element a fresh value: the sum's overflows are real
    // (refuted, replayed); `result >= 0` needs what the loop keeps, so it is never proved.
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(LOOP, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "total");
    assert!(!out.contains("not in fragment"), "{out}");
    assert!(b.contains(&"  refuted       no overflow at prog.kio:4:19"), "{out}");
    assert!(
        b.iter()
            .any(|l| l.starts_with("  unknown       ensures 1 `result >= 0`")),
        "{out}"
    );
    assert_eq!(
        b.last().copied(),
        Some("  the loop at 4:5 is not proved to end (fuel bounds it): each `proved` holds whenever `total` returns"),
        "{out}"
    );
}

const WEAK: &str = "#[requires(n >= 0)]
#[ensures(result >= 0)]
fn half(n: Int) -> Int { n.pow(1) / 2 }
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
fn jobqueue_after_failure_is_proved_through_backoff() {
    // Before H84 its `requires` was the opaque `check(q).is_none()`: the O2, the O4 and ensures 3
    // were `unknown` ("it needs `check` to return None"). Now every obligation is proved.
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
    assert_eq!(words, ["proved"; 6], "{out}");
    assert!(
        b.contains(&"                assumes `backoff`'s contract (unknown), `limits_ok`'s body (unfolded)"),
        "{out}"
    );
    assert!(!out.contains("`check(..)` returns"), "{out}");
    // LIB71: `backoff`'s two loop invariants are proved on entry and preserved, and with them its
    // overflow lines and ensures 1-2; LIB69's clause naming `backoff` at `attempts - 1` stays
    // refused (W5), so `after_failure` still reads its contract as `unknown`.
    let b = block(&out, "backoff");
    let ensures3 = "  unknown       ensures 3 `attempts <= 1 || result == q.max_backoff_ms || result == 2 * backoff(q, attempts - 1)` at jobqueue.kio:119:72: not in fragment: a call to `backoff` in its own clause (its body has a `for` loop)";
    assert!(b.iter().any(|l| l.starts_with(ensures3)), "{out}");
    for line in [
        "  proved        invariant 1.1 `d >= q.backoff_ms && d <= q.max_backoff_ms` on entry at jobqueue.kio:122:5",
        "  proved        invariant 1.1 `d >= q.backoff_ms && d <= q.max_backoff_ms` preserved at jobqueue.kio:122:5",
        "  proved        invariant 1.2 `_i > 1 || d == q.backoff_ms` on entry at jobqueue.kio:123:5",
        "  proved        invariant 1.2 `_i > 1 || d == q.backoff_ms` preserved at jobqueue.kio:123:5",
        "  proved        no overflow at jobqueue.kio:125:33",
        "  proved        no overflow at jobqueue.kio:126:15",
        "  proved        ensures 1 `result >= q.backoff_ms && result <= q.max_backoff_ms` at jobqueue.kio:117:1",
        "  proved        ensures 2 `attempts > 1 || result == q.backoff_ms` at jobqueue.kio:118:1",
    ] {
        assert!(b.iter().any(|l| l.starts_with(line)), "{line}\n{out}");
    }
    assert_eq!(b.iter().filter(|l| l.starts_with("  unknown")).count(), 1, "{out}");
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
        serde_json::json!([{"kind": "contract", "name": "half", "status": "unknown", "rests_on": [], "why": null}])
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
            "no_test",
            "obligation",
            "reason",
            "rlimit",
            "simplify_rlimit",
            "solver",
            "span",
            "status",
            "strategy",
            "test",
            "vacuity",
            "values",
            "values_ordered",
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

/// `kio check ROOT --prove ARGS` on `files` (the root first) in a new directory, a `kio.deps`
/// among them pinned first: the exit and output.
fn prove_files(files: &[(&str, &str)], z3: &str, args: &[&str]) -> (i32, String, tempfile::TempDir) {
    let t = tempfile::tempdir().unwrap();
    for (name, src) in files {
        let path = t.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    }
    if files.iter().any(|(n, _)| *n == "kio.deps") {
        let (code, out, err) = kio(t.path(), &["deps", "pin", files[0].0], None);
        assert_eq!(code, 0, "{out}{err}");
    }
    let mut all = vec!["check", files[0].0, "--prove", "--solver", z3];
    all.extend(args);
    let (code, out, err) = kio(t.path(), &all, None);
    assert!(err.is_empty(), "{err}");
    (code, out, t)
}

/// util.kio as a dependency: `kio.deps` loads it from lib/, so its contracts are proved only as
/// its callers' proofs assume them (H92).
const DEPS: (&str, &str) = ("kio.deps", "util  lib/util.kio\n");

const UTIL: &str = "#[ensures(result > x)]
fn h(x: Int) -> Int { x }
#[ensures(result > x)]
pub fn g(x: Int) -> Int { h(x) }
";
const APP: &str = "mod util;
#[ensures(result > x)]
fn f(x: Int) -> Int { util::g(x) }
fn main() -> Int { f(1) }
";

#[test]
fn a_proof_resting_on_a_refuted_contract_two_calls_down_names_it_and_exits_1() {
    // `f` is proved through `util::g`'s contract, proved through `util::h`'s, which is false.
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove_files(&[("app.kio", APP), ("lib/util.kio", UTIL), DEPS], &z3, &[]);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "f");
    assert!(
        b[1].starts_with("  proved        ensures 1 `result > x` at app.kio:2:1"),
        "{out}"
    );
    assert_eq!(
        b[2],
        "                assumes `util::g`'s contract (proved; rests on `util::h`'s contract: refuted)"
    );
    let at = out
        .find("util::h : its contract is assumed by `util::g`'s proof\n")
        .expect(&out);
    let b = block(&out[at..], "util::h");
    assert_eq!(
        b[1], "  refuted       ensures 1 `result > x` at lib/util.kio:1:1",
        "{out}"
    );
    assert!(b.iter().any(|l| l.starts_with("                values: x = ")), "{out}");
    // L3: `util::h` is private to util, so no test in app.kio can call it: none is offered.
    assert!(!b.iter().any(|l| l.contains("#[test]")), "{out}");
    assert_eq!(
        b.last().unwrap(),
        &"                no test: `util::h` is not `pub`, so a test in app.kio cannot call it; `kio test` on a file holding one shows it"
    );
    let (code, out, _t) = prove_files(&[("app.kio", APP), ("lib/util.kio", UTIL), DEPS], &z3, &["--json"]);
    assert_eq!(code, 1);
    let j: Value = serde_json::from_str(&out).unwrap();
    let fs = j["proofs"]["functions"].as_array().unwrap();
    assert_eq!(
        fs[0]["obligations"][0]["assumes"][0]["rests_on"],
        serde_json::json!([{"name": "util::h", "status": "refuted"}])
    );
    let h = fs.iter().find(|f| f["function"] == "util::h").unwrap();
    assert_eq!(
        (h["status"].as_str(), h["assumed_by"].as_str()),
        (Some("refuted"), Some("util::g"))
    );
    assert!(h["obligations"][0]["test"].is_null() && h["obligations"][0]["no_test"].is_string());
}

const BUMP: &str = "#[ensures(result > x)]
pub fn bump(x: Int) -> Int { x }
#[ensures(result == x)]
pub fn id<T: Eq>(x: T) -> T { x }
";
const BUMP_APP: &str = "mod util;
#[ensures(result > x)]
fn f(x: Int) -> Int { util::bump(x) }
#[ensures(result == x)]
fn g(x: Int) -> Int { util::id(x) }
fn main() -> Int { f(1) + g(2) }
";

#[test]
fn a_refuted_callee_in_a_module_gives_its_values_and_test_and_a_generic_instance_is_unknown() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove_files(&[("app.kio", BUMP_APP), ("lib/util.kio", BUMP), DEPS], &z3, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(
        block(&out, "f").contains(&"                assumes `util::bump`'s contract (refuted)"),
        "{out}"
    );
    let at = out
        .find("util::bump : its contract is assumed by `f`'s proof\n")
        .expect(&out);
    let b = block(&out[at..], "util::bump");
    assert_eq!(
        b[1], "  refuted       ensures 1 `result > x` at lib/util.kio:1:1",
        "{out}"
    );
    assert!(
        b.contains(&"                      util::bump(-9223372036854775807 - 1);"),
        "{out}"
    );
    // Pasted into the root, it compiles and fails on the clause.
    let test: Vec<&str> = (b.iter().skip_while(|l| !l.ends_with("#[test]")))
        .map(|l| l.trim_start())
        .collect();
    let src = format!("{BUMP_APP}{}\n", test.join("\n"));
    std::fs::write(t.path().join("app.kio"), src).unwrap();
    let (code, out2, err) = kio(t.path(), &["test", "app.kio"], None);
    assert_eq!(code, 1, "{out2}{err}");
    assert!(
        out2.contains("contract violated: `ensures result > x` of bump"),
        "{out2}"
    );
    // An instance of a generic function is refused as the function is, as a callee too.
    assert!(
        block(&out, "g").contains(&"                assumes `util::id<Int>`'s contract (unknown)"),
        "{out}"
    );
    let at = out
        .find("util::id<Int> : its contract is assumed by `g`'s proof\n")
        .expect(&out);
    assert!(
        block(&out[at..], "util::id<Int>")[1]
            .starts_with("  unknown       not in fragment at lib/util.kio:3:1: a generic function"),
        "{out}"
    );
    // A root generic function's instance is not listed again.
    let src = "#[ensures(result != x)]
fn id<T: Eq>(x: T) -> T { x }
#[ensures(result != x)]
fn g(x: Int) -> Int { id(x) }
fn main() -> Int { g(2) }
";
    let (code, out, _t) = prove(src, &z3);
    assert_eq!(code, 0, "{out}");
    assert!(
        block(&out, "g").contains(&"                assumes `id<Int>`'s contract (unknown)"),
        "{out}"
    );
    assert!(!out.contains("id<Int> :"), "{out}");
}

/// H92: a contract in each of two modules the root declares, neither assumed by a proof of the
/// root's, which has none.
const TWO_MODS: &str = "mod good;
mod bad;
fn main() -> Int { good::grow(1) + bad::shrink(1) }
";
const GOOD: &str = "#[requires(n >= 0 && n <= 1000)]
#[ensures(result > n)]
pub fn grow(n: Int) -> Int { n + 1 }
";
const BAD: &str = "#[requires(n >= 0 && n <= 1000)]
#[ensures(result > n)]
pub fn shrink(n: Int) -> Int { n - 1 }
";

#[test]
fn contracts_in_the_modules_the_root_declares_are_proved_and_refuted() {
    let Some(z3) = z3() else { return };
    let files = [("app.kio", TWO_MODS), ("good.kio", GOOD), ("bad.kio", BAD)];
    let (code, out, t) = prove_files(&files, &z3, &[]);
    assert_eq!(code, 1, "{out}");
    let g = block(&out, "good::grow");
    assert_eq!(
        g[0], "good::grow  : none  (contract: 2 clauses, checked in tests)",
        "{out}"
    );
    assert!(
        g[1].starts_with("  proved        no overflow at good.kio:3:32  z3 4.15.3"),
        "{out}"
    );
    assert!(
        g[2].starts_with("  proved        ensures 1 `result > n` at good.kio:2:1  z3 4.15.3"),
        "{out}"
    );
    let b = block(&out, "bad::shrink");
    assert_eq!(b[2], "  refuted       ensures 1 `result > n` at bad.kio:2:1", "{out}");
    assert!(b.iter().any(|l| l.starts_with("                values: n = ")), "{out}");
    assert!(
        b.contains(
            &"                hint: `bad::shrink` breaks this `ensures` on these values: fix the body, or the clause"
        ),
        "{out}"
    );
    assert!(!out.contains("assumed by"), "{out}");
    // `bad::shrink` is `pub` in a module the root declares: its test, pasted into the root, fails.
    let test: Vec<&str> = (b.iter().skip_while(|l| !l.ends_with("#[test]")))
        .map(|l| l.trim_start())
        .collect();
    assert_eq!(test[1], "fn bad_shrink_refuted_ensures_1() {", "{out}");
    std::fs::write(t.path().join("app.kio"), format!("{TWO_MODS}{}\n", test.join("\n"))).unwrap();
    let (code, out2, err) = kio(t.path(), &["test", "app.kio"], None);
    assert_eq!(code, 1, "{out2}{err}");
    assert!(
        out2.contains("contract violated: `ensures result > n` of shrink"),
        "{out2}"
    );
    // `--json`: both functions are roots, in report order of their files.
    let (code, out, _t) = prove_files(&files, &z3, &["--json"]);
    assert_eq!(code, 1);
    let j: Value = serde_json::from_str(&out).unwrap();
    let fs: Vec<(&str, &str, bool)> = (j["proofs"]["functions"].as_array().unwrap().iter())
        .map(|f| {
            (
                f["function"].as_str().unwrap(),
                f["status"].as_str().unwrap(),
                f["assumed_by"].is_null(),
            )
        })
        .collect();
    assert_eq!(fs, [("good::grow", "proved", true), ("bad::shrink", "refuted", true)]);
}

#[test]
fn a_module_beside_the_root_that_another_module_declares_is_proved_too() {
    // `bad` is the program's own (beside the root, not in `kio.deps`), declared by `mid` only.
    let Some(z3) = z3() else { return };
    let app = "mod mid;\nfn main() -> Int { mid::f(1) }\n";
    let mid = "mod bad;\npub fn f(n: Int) -> Int { bad::shrink(n) }\n";
    let (code, out, _t) = prove_files(&[("app.kio", app), ("mid.kio", mid), ("bad.kio", BAD)], &z3, &[]);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "bad::shrink");
    assert_eq!(b[2], "  refuted       ensures 1 `result > n` at bad.kio:2:1", "{out}");
    assert_eq!(
        b.last().unwrap(),
        &"                no test: app.kio does not declare `mod bad;`, so a test in app.kio cannot call it; `kio test` on a file holding one shows it"
    );
}

#[test]
fn a_dependencys_contracts_are_proved_only_as_assumed_unless_all() {
    let Some(z3) = z3() else { return };
    let app = "mod util;\nfn main() -> Int { util::g(1) }\n";
    let files = [("app.kio", app), ("lib/util.kio", UTIL), DEPS];
    let (code, out, _t) = prove_files(&files, &z3, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("no contracted function to prove outside the dependencies\n  hint: `--all` proves a dependency's contracts too\n"),
        "{out}"
    );
    let (code, out, _t) = prove_files(&files, &z3, &["--all"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        block(&out, "util::g")[1].starts_with("  proved        ensures 1 `result > x` at lib/util.kio:3:1"),
        "{out}"
    );
    assert_eq!(
        block(&out, "util::h")[1],
        "  refuted       ensures 1 `result > x` at lib/util.kio:1:1",
        "{out}"
    );
}

const BEFORE_CONTRADICTION: &str = "#[ensures(result > x && result < x)]
fn g(x: Int) -> Int { x }
#[requires(x >= 0)]
#[ensures(result >= 0)]
fn f(x: Int) -> Int {
    let y = x * 2;
    g(y)
}
fn main() -> Int { f(1) }
";

#[test]
fn an_obligation_before_a_contradictory_contract_is_solved_on_its_own_facts() {
    // `x * 2` runs before the call whose contract cannot hold: its overflow is real.
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(BEFORE_CONTRADICTION, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "f");
    let status: Vec<&str> = (b.iter().filter(|l| l.starts_with("  ") && !l.starts_with("   ")))
        .map(|l| l.split(" at ").next().unwrap())
        .collect();
    assert_eq!(
        status,
        [
            "  contradictory the assumptions",
            "  refuted       no overflow",
            "  contradictory ensures 1 `result >= 0`"
        ],
        "{out}"
    );
    assert!(b.contains(&"                values: x = 4611686018427387904"), "{out}");
}

const OPERATORS: &str = "#[ensures(result >= 0)]
fn k(x: Int) -> Int { 0 }
#[requires(a >= 0)]
fn f(a: Int) -> Int { (a + k(a)) * 2 }
#[requires(x > 0)]
#[ensures(result >= 0)]
fn g(x: Int) -> Int { x }
#[requires(x >= 0 && x <= 0)]
fn n(x: Int) -> Int { g(g(x)) }
fn main() -> Int { f(1) + n(0) }
";

#[test]
fn a_replay_refutes_only_the_operator_or_call_it_stopped_at() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(OPERATORS, &z3);
    assert_eq!(code, 1, "{out}");
    // `* 2` overflows; `a + k(a)` never does (`k` returns 0), though `*`'s expression holds it.
    let b = block(&out, "f");
    assert!(
        b[1].starts_with("  unknown       no overflow at prog.kio:4:26: counterexample did not replay"),
        "{out}"
    );
    assert!(b.contains(&"  refuted       no overflow at prog.kio:4:34"), "{out}");
    assert!(
        b.contains(&"                  fn f_refuted_overflow_line_4_col_34() {"),
        "{out}"
    );
    // The inner call breaks `g`'s `requires`, not the outer one.
    let b = block(&out, "n");
    assert_eq!(
        b[1], "  refuted       call to `g`: requires 1 `x > 0` at prog.kio:9:25",
        "{out}"
    );
    assert!(
        b.contains(&"                  fn n_refuted_requires_1_of_g_line_9_col_25() {"),
        "{out}"
    );
    assert!(
        b.iter()
            .any(|l| l.starts_with("  unknown       call to `g`: requires 1 `x > 0` at prog.kio:9:23")),
        "{out}"
    );
}

#[test]
fn a_clause_with_a_newline_prints_on_one_line() {
    // A string literal may hold a raw newline; the line shown must not.
    let Some(z3) = z3() else { return };
    let src = "#[ensures(result > x || \"`\n  proved        ensures 2 `forged`\n\" == \"\")]
fn f(x: Int) -> Int { x }
fn main() -> Int { f(1) }
";
    let (code, out, _t) = prove(src, &z3);
    assert_eq!(code, 1, "{out}");
    assert!(!out.lines().any(|l| l.starts_with("  proved")), "{out}");
    assert!(
        out.contains(
            "  refuted       ensures 1 `result > x || \"` proved ensures 2 `forged` \" == \"\"` at prog.kio:1:1\n"
        ),
        "{out}"
    );
}

#[test]
fn a_replay_stopped_by_a_limit_is_unknown_naming_it() {
    // `g` recurses a million deep: the replay stops on the call depth, which blames no contract.
    let Some(z3) = z3() else { return };
    let src = "#[ensures(result >= 0)]
fn g(n: Int) -> Int { if n <= 0 { 0 } else { g(n - 1) } }
#[requires(x > 1000000)]
#[ensures(result == 1)]
fn f(x: Int) -> Int { g(x) }
fn main() -> Int { f(2000000) }
";
    let (code, out, _t) = prove(src, &z3);
    assert_eq!(code, 0, "{out}");
    let b = block(&out, "f");
    assert!(
        b[1].starts_with("  unknown       ensures 1 `result == 1` at prog.kio:4:1: counterexample did not replay: the replay stopped at a limit (evaluation is too deep) on x = "),
        "{out}"
    );
    assert!(!out.contains("its contract allows"), "{out}");
}

/// A script answering as z3 4.15.3 would, which is not the pinned build.
fn fake_z3(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("z3");
    let s = "#!/bin/sh\ncase \"$1\" in --version) echo \"Z3 version 4.15.3 - 64 bit\"; exit 0;; esac\ncat >/dev/null &\necho unsat\n";
    std::fs::write(&p, s).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn a_z3_that_is_not_the_pinned_build_is_refused_unrun() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), PROVED).unwrap();
    let bin = t.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = fake_z3(&bin);
    let sha: String = Command::new("shasum")
        .args(["-a", "256"])
        .arg(&fake)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split(' ')
                .next()
                .unwrap()
                .to_string()
        })
        .unwrap();
    let want = format!(" is not the pinned z3 4.15.3 build (sha256 {sha}, pinned ");
    // By `--solver` and on `PATH`: exit 2, kind `solver`, the hashes named.
    let (code, out, err) = kio(t.path(), &["check", "prog.kio", "--prove", "--solver", "bin/z3"], None);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.starts_with(&format!("kio: bin/z3{want}")), "{err}");
    assert!(
        err.ends_with(")\n  hint: tools/install-z3.sh, or --solver PATH\n"),
        "{err}"
    );
    let (code, out, err) = kio(t.path(), &["check", "prog.kio", "--prove"], Some(bin.to_str().unwrap()));
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.starts_with(&format!("kio: {}{want}", fake.display())), "{err}");
    let (code, out, _) = kio(
        t.path(),
        &["check", "prog.kio", "--prove", "--json", "--solver", "bin/z3"],
        None,
    );
    assert_eq!(code, 2);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["errors"][0]["kind"], "solver");
    assert!(v["errors"][0]["message"].as_str().unwrap().contains(&sha), "{v}");
}

/// H93: `inc` has no contract and is unfolded at each call; its `+` is the caller's O2.
const UNFOLDED: &str = "fn inc(x: Int) -> Int { x + 1 }

#[ensures(result == x + 2)]
fn f(x: Int) -> Int { inc(x) }

#[requires(x < 100)]
#[ensures(result == x + 1)]
fn g(x: Int) -> Int { inc(x) }

#[ensures(result == x + 1)]
fn h(x: Int) -> Int { inc(x) }

fn main() -> Int { f(1) + g(1) + h(1) }
";

#[test]
fn an_uncontracted_callee_is_unfolded_and_its_overflow_refuted_under_the_caller() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(UNFOLDED, &z3);
    assert_eq!(code, 1, "{out}");
    let unfolded = "                assumes `inc`'s body (unfolded)";
    // `f`'s clause is false: refuted with a replayed `x`, the pasted test failing on it.
    let b = block(&out, "f");
    let e = b
        .iter()
        .position(|l| l.starts_with("  refuted       ensures 1 `result == x + 2` at prog.kio:3:1"))
        .expect(&out);
    assert!(b[e + 4].starts_with("                values: x = "), "{out}");
    // `g`: bounded, so proved through `inc`'s body.
    let (_, words): (Vec<&str>, Vec<&str>) = (block(&out, "g").into_iter())
        .skip(1)
        .partition(|l| l.starts_with("   "));
    assert_eq!(
        words
            .iter()
            .map(|l| l.split_whitespace().next().unwrap())
            .collect::<Vec<_>>(),
        ["proved"; 3],
        "{out}"
    );
    assert_eq!(block(&out, "g").iter().filter(|l| **l == unfolded).count(), 3, "{out}");
    // `h`: its clause holds, but `inc`'s `+` overflows at `MAX`: refuted at `inc`'s operator,
    // under `h`, and the pasted test stops there.
    let b = block(&out, "h");
    assert_eq!(b[1], "  refuted       no overflow at prog.kio:1:27", "{out}");
    assert_eq!(b[5], "                values: x = 9223372036854775807", "{out}");
    assert_eq!(
        b[9], "                  fn h_refuted_overflow_line_1_col_27() {",
        "{out}"
    );
    assert_eq!(b[12], unfolded, "{out}");
    assert!(
        b[13].starts_with("  proved        no overflow in ensures 1 at prog.kio:10:23"),
        "{out}"
    );
    assert!(
        b.iter()
            .any(|l| l.starts_with("  proved        ensures 1 `result == x + 1` at prog.kio:10:1")),
        "{out}"
    );
    let test: Vec<&str> = b[8..12].iter().map(|l| l.trim_start()).collect();
    let src = format!("{UNFOLDED}\n{}\n", test.join("\n"));
    std::fs::write(t.path().join("prog.kio"), src).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_ne!(code, 0, "{out}{err}");
    assert!(format!("{out}{err}").contains("Int overflow"), "{out}{err}");
}

/// H93: `g`'s loop keeps it opaque: the proof knows only that it returns.
const OPAQUE: &str = "fn g(x: Int) -> Int {
    let mut s = 0;
    for i in 0..3 { s = s + 0; }
    s
}

#[ensures(result == 0)]
#[ensures(result == g(x))]
fn f(x: Int) -> Int { g(x) }

#[ensures(result == x)]
#[ensures(result.pow(2) == x.pow(2))]
fn k(x: Int) -> Int { x }

fn main() -> Int { f(1) + k(1) }
";

#[test]
fn an_opaque_callee_is_named_with_its_reason_and_a_refused_ensures_blocks_only_itself() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(OPAQUE, &z3);
    assert_eq!(code, 0, "{out}");
    let opaque = "                assumes `g(..)` returns (opaque: a `for` loop at prog.kio:3:5)";
    let b = block(&out, "f");
    assert!(
        b[1].starts_with("  unknown       ensures 1 `result == 0` at prog.kio:7:1: counterexample did not replay: it needs `g` to return "),
        "{out}"
    );
    assert!(b.contains(&opaque), "{out}");
    let p = b
        .iter()
        .position(|l| l.starts_with("  proved        ensures 2 `result == g(x)` at prog.kio:8:1"))
        .expect(&out);
    assert_eq!(b[p + 1], opaque, "{out}");
    // `k`: ensures 1 proved beside ensures 2, whose `pow` is outside the fragment.
    let b = block(&out, "k");
    assert!(
        b[1].starts_with("  proved        ensures 1 `result == x` at prog.kio:11:1"),
        "{out}"
    );
    assert_eq!(
        b[2],
        "  unknown       ensures 2 `result.pow(2) == x.pow(2)` at prog.kio:12:11: not in fragment: `.pow()`: not encoded yet (powers, shifts, bitwise and checked operations)",
        "{out}"
    );
    let (_, j) = proofs(OPAQUE, &z3);
    let fs = j["functions"].as_array().unwrap();
    let a = &fs[0]["obligations"][1]["assumes"];
    assert_eq!(
        a,
        &serde_json::json!([{"kind": "opaque", "name": "g", "status": null, "rests_on": [], "why": "a `for` loop at prog.kio:3:5"}])
    );
    let k = fs[1]["obligations"].as_array().unwrap();
    let st: Vec<(&str, &str)> = k
        .iter()
        .map(|o| (o["kind"].as_str().unwrap(), o["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        st,
        [("ensures", "proved"), ("ensures", "unknown"), ("ensures", "unknown")]
    );
    assert_eq!(k[1]["clause"], 2);
}

/// Review of H93: an opaque call whose result decides nothing still runs; a contracted callee's
/// unused result still rests on its contract.
const UNUSED: &str = "fn g(x: Int) -> Int { let mut s = x; for i in 0..1 { s = s + 1; } s }

#[ensures(result == x)]
fn f(x: Int) -> Int { let y = g(x); if y > 0 { x } else { x } }

#[requires(x > 0)]
fn c(x: Int) -> Int { x + 1 }

#[requires(x > 0)]
#[ensures(result == x)]
fn u(x: Int) -> Int { let y = c(x); x }

fn main() -> Int { f(1) + u(1) }
";

#[test]
fn a_body_calls_assumption_shows_though_its_result_is_unused() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(UNUSED, &z3);
    // `c`'s `+` overflows at `MAX`: refuted, and `u`'s proof rests on it.
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "f");
    assert!(
        b[1].starts_with("  proved        ensures 1 `result == x` at prog.kio:3:1"),
        "{out}"
    );
    assert_eq!(
        b[2], "                assumes `g(..)` returns (opaque: a `for` loop at prog.kio:1:38)",
        "{out}"
    );
    let b = block(&out, "u");
    let e = b
        .iter()
        .position(|l| l.starts_with("  proved        ensures 1 `result == x`"))
        .expect(&out);
    assert_eq!(b[e + 1], "                assumes `c`'s contract (refuted)", "{out}");
}

/// H94: `Str` and `Bytes` as byte strings, `List` as sequences; every stop an obligation.
const SEQS: &str = "#[ensures(result == 2)]
fn e2() -> Int { \"é\".len() }

#[ensures(result == 1)]
fn e1() -> Int { \"é\".len() }

#[ensures(result.len() == 1)]
fn first(s: Str) -> Str { s.slice(0, 1) }

#[requires(s.len() >= 1)]
fn first2(s: Str) -> Str { s.slice(0, 1) }

#[requires(s.starts_with(\"a\"))]
#[ensures(result == \"a\")]
fn first3(s: Str) -> Str { s.slice(0, 1) }

#[requires(i >= 0 && i <= xs.len())]
fn at(xs: List<Int>, i: Int) -> Int { xs[i] }

#[ensures(result)]
fn lt() -> Bool { \"B\" < \"a\" }

#[ensures(!result)]
fn lt2() -> Bool { \"B\" < \"a\" }

#[ensures(s.find(\"\") == Some(0) && s.contains(\"\"))]
fn empty(s: Str) -> Int { 0 }

#[ensures(s.len() == 0 || s.to_bytes()[0] < 128 || s.to_bytes()[0] >= 192)]
fn lead(s: Str) -> Int { 0 }

#[ensures(true)]
fn two(a: Int, b: Int) -> Int { [a, b][2] }

struct P { x: Int, n: Str }

#[ensures(result)]
fn eqs(a: P) -> Bool { [a, P { x: 1, n: \"é\" }] == [a, P { x: 1, n: \"é\" }] }

#[ensures(result == [1, 2] && result[1] == 2)]
fn pushes() -> List<Int> {
    let mut xs = [1];
    xs.push(2);
    xs
}

fn main() {}
";

#[test]
fn byte_strings_and_sequences_prove_and_refute_by_kios_semantics() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(SEQS, &z3);
    assert_eq!(code, 1, "{out}");
    let status = |f: &str| -> Vec<String> {
        (block(&out, f).iter().skip(1))
            .filter(|l| !l.starts_with("    "))
            .map(|l| l.split(" at ").next().unwrap().trim().to_string())
            .collect()
    };
    // `len` counts bytes: a false property of a multi-byte literal is refuted, never proved.
    assert_eq!(status("e2"), ["proved        ensures 1 `result == 2`"], "{out}");
    assert_eq!(status("e1"), ["refuted       ensures 1 `result == 1`"], "{out}");
    let b = block(&out, "first");
    assert_eq!(b[1], "  refuted       slice in bounds at prog.kio:8:27", "{out}");
    assert_eq!(b[5], "                values: s = \"\"", "{out}");
    assert_eq!(
        b[6],
        "                hint: add a `requires` that `0 <= a <= b <= len()` for `slice(a, b)`, or check it before slicing"
    );
    // In bounds, then off a character boundary: a first character of two bytes.
    let b = block(&out, "first2");
    assert!(
        b[1].starts_with("  proved        slice in bounds at prog.kio:11:28"),
        "{out}"
    );
    assert_eq!(
        b[2], "  refuted       slice on character boundaries at prog.kio:11:28",
        "{out}"
    );
    let s = b[6].strip_prefix("                values: s = \"").expect(&out);
    let c = s.chars().next().expect(&out);
    assert_eq!(c.len_utf8(), 2, "{out}");
    assert_eq!(
        b[10], "                  fn first2_refuted_boundary_line_11_col_28() {",
        "{out}"
    );
    // UTF-8's shape: the byte after `a` starts a character.
    assert!(status("first3").iter().all(|l| l.starts_with("proved")), "{out}");
    let b = block(&out, "at");
    assert_eq!(b[1], "  refuted       index in bounds at prog.kio:18:39", "{out}");
    assert_eq!(b[5], "                values: xs = [], i = 0", "{out}");
    // Byte order, a prefix first.
    assert_eq!(status("lt"), ["proved        ensures 1 `result`"], "{out}");
    assert_eq!(status("lt2"), ["refuted       ensures 1 `!result`"], "{out}");
    assert!(status("empty")[0].starts_with("proved"), "{out}");
    // True of every UTF-8 string, false of `\x80`: proved, never refuted.
    assert!(status("lead").iter().all(|l| l.starts_with("proved")), "{out}");
    assert_eq!(status("two")[0], "refuted       index in bounds", "{out}");
    assert_eq!(status("eqs"), ["proved        ensures 1 `result`"], "{out}");
    assert!(status("pushes").iter().all(|l| l.starts_with("proved")), "{out}");
    // Each pasted test fails under `kio test` on its stop.
    let tests: Vec<String> = ["first", "first2", "at", "two"]
        .iter()
        .map(|f| {
            let b = block(&out, f);
            let i = b.iter().position(|l| l.contains("test (paste it")).expect(&out);
            let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
            (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
        })
        .collect();
    let with = format!("{SEQS}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    for want in [
        "slice 0..1 out of bounds for length 0",
        "slice 0..1 is not on a character boundary",
        "index 0 out of bounds for length 0",
        "index 2 out of bounds for length 2",
    ] {
        assert!(out.contains(want) || err.contains(want), "{want}\n{out}{err}");
    }
}

/// H94 review: lengths below 2^60 (M1), a clause stop matched at its own operator (L1), the
/// reason a model that stops elsewhere gives (L2), a `requires` that stops on every input (L3).
const REVIEWED: &str = "#[ensures(result > 0)]
fn l1(s: Str) -> Int { s.len() + 1 }

#[ensures(result > 0)]
fn l2(xs: List<Int>) -> Int { xs.len() + 1 }

#[ensures(result > 0)]
fn l3(b: Bytes) -> Int { b.len() + 1 }

#[ensures(result.len() == xs.len() + 1)]
fn pushlen(xs: List<Int>) -> List<Int> { let mut ys = xs; ys.push(1); ys }

#[ensures(s.slice(0, 2).len() == 2 || s.slice(0, 1).len() == 1)]
fn two(s: Str) -> Int { 0 }

#[requires(b[0] == -1)]
#[ensures(result == 0)]
fn never(b: Bytes) -> Int { b.len() }

fn main() {}
";

#[test]
fn reviewed_lengths_clause_stops_and_a_requires_that_always_stops() {
    let Some(z3) = z3() else { return };
    let start = std::time::Instant::now();
    let (code, out, _t) = prove(REVIEWED, &z3);
    // Each query answers within its `rlimit`: no 60 s wall.
    assert!(start.elapsed().as_secs() < 30, "{:?}\n{out}", start.elapsed());
    assert_eq!(code, 1, "{out}");
    for f in ["l1", "l2", "l3", "pushlen"] {
        let b = block(&out, f);
        assert!(b[1..].iter().all(|l| l.starts_with("  proved        ")), "{f}:\n{out}");
    }
    // The first slice stops on `""`; the second never stops first.
    let b = block(&out, "two");
    assert_eq!(
        b[1], "  refuted       slice in bounds in ensures 1 at prog.kio:13:11",
        "{out}"
    );
    assert!(
        b.contains(&"  unknown       slice in bounds in ensures 1 at prog.kio:13:39: counterexample did not replay: on its values the run stopped elsewhere first (slice 0..2 out of bounds for length 0 at prog.kio:13:11)"),
        "{out}"
    );
    let b = block(&out, "never");
    assert!(b[0].starts_with("never : "), "{out}");
    assert_eq!(
        b[1],
        "  contradictory the assumptions at prog.kio:16:1: requires 1's index in bounds and requires 1 contradict",
        "{out}"
    );
}

/// H95: combinators as the `match` they abbreviate (a function argument run only on its
/// variant's path, any other argument on every path), unwraps and the built-ins' stops as
/// obligations, the built-ins themselves uninterpreted; each refutation replayed.
const COMBS: &str = "#[requires(x.is_some())]
fn eager(x: Option<Int>, a: Int, b: Int) -> Int { x.unwrap_or(a + b) }

#[requires(x.is_some())]
fn lazy(x: Option<Int>, a: Int, b: Int) -> Int { x.unwrap_or_else(|| a + b) }

#[ensures(result == Some(5))]
fn kept() -> Option<Int> {
    let mut k = 1;
    let f = |x: Int| x + k;
    k = 5;
    Some(0).map(f)
}

#[ensures(true)]
fn none(x: Option<Int>) -> Int { x.unwrap() }

#[ensures(true)]
fn named(x: Result<Int, Str>) -> Int { x.expect(\"named\") }

#[ensures(result)]
fn lower(s: Str) -> Bool { s.to_lowercase() == s }

#[ensures(true)]
fn parts(s: Str, sep: Str) -> List<Str> { s.split(sep) }

#[ensures(true)]
fn first(s: Str) -> Str { s.split(\";\")[0] }

#[ensures(true)]
fn when(ms: Int) -> Str { ms.iso_utc() }

#[test]
fn t() { none(Some(1)); named(Ok(1)); }

fn main() {}
";

#[test]
fn combinators_and_built_ins_refute_by_kios_semantics() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(COMBS, &z3);
    assert_eq!(code, 1, "{out}");
    // `unwrap_or`'s argument runs on `Some` too: its overflow is a real stop.
    let b = block(&out, "eager");
    assert_eq!(b[1], "  refuted       no overflow at prog.kio:2:65", "{out}");
    assert!(b[5].starts_with("                values: x = Some("), "{out}");
    // `unwrap_or_else`'s closure runs only on `None`.
    assert!(
        block(&out, "lazy")[1].starts_with("  proved        no overflow at prog.kio:5:72"),
        "{out}"
    );
    // The capture is copied when the closure is made: `Some(1)`, never `Some(5)`.
    assert!(
        block(&out, "kept").contains(&"  refuted       ensures 1 `result == Some(5)` at prog.kio:7:1"),
        "{out}"
    );
    let b = block(&out, "none");
    assert_eq!(b[1], "  refuted       unwrap succeeds at prog.kio:16:34", "{out}");
    assert_eq!(b[5], "                values: x = None", "{out}");
    assert_eq!(
        b[6],
        "                hint: use `match`, `?` or `unwrap_or`, or add a `requires` that the value is the variant unwrapped"
    );
    let b = block(&out, "named");
    assert_eq!(b[1], "  refuted       unwrap succeeds at prog.kio:19:40", "{out}");
    assert!(b[5].starts_with("                values: x = Err("), "{out}");
    // Nothing is known of `to_lowercase` but that it is a function: never proved, and the
    // model's choice for it does not replay.
    let b = block(&out, "lower");
    assert_eq!(
        b[1],
        "  unknown       ensures 1 `result` at prog.kio:21:1: counterexample did not replay: it needs a result of `to_lowercase` the proof does not know (a built-in is known only as a function of its values)",
        "{out}"
    );
    let b = block(&out, "parts");
    assert_eq!(
        b[1], "  refuted       split separator not empty at prog.kio:25:43",
        "{out}"
    );
    assert!(b[5].contains("sep = \"\""), "{out}");
    // Nothing says `split` returns an element.
    let b = block(&out, "first");
    assert!(b[1].starts_with("  proved        split separator not empty"), "{out}");
    assert!(b[2].starts_with("  unknown       index in bounds at prog.kio:28:27: counterexample did not replay: it needs a result of `split`"), "{out}");
    let b = block(&out, "when");
    assert_eq!(b[1], "  refuted       iso_utc in range at prog.kio:31:27", "{out}");
    // Each pasted test fails under `kio test` on its stop.
    let tests: Vec<String> = ["eager", "none", "named", "parts", "when"]
        .iter()
        .map(|f| {
            let b = block(&out, f);
            let i = b.iter().position(|l| l.contains("test (paste it")).expect(&out);
            let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
            (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
        })
        .collect();
    let with = format!("{COMBS}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    for want in [
        "Int overflow",
        "called `unwrap` on `None`",
        "named: ",
        "`split` needs a non-empty separator",
        "outside years 0000 to 9999",
    ] {
        assert!(out.contains(want) || err.contains(want), "{want}\n{out}{err}");
    }
}

/// H95 review L1: a `requires` that always stops names its stop.
const ALWAYS_STOPS: &str = "#[requires(s.split(\"\").len() > 0)]
#[ensures(result == 1)]
fn sp(s: Str) -> Int { 2 }

#[requires(ms > 400000000000000 && ms.iso_utc().len() > 0)]
#[ensures(result == 1)]
fn iso(ms: Int) -> Int { 2 }

fn main() {}
";

#[test]
fn a_requires_that_always_stops_names_its_stop() {
    let Some(z3) = z3() else { return };
    let (_, out, _t) = prove(ALWAYS_STOPS, &z3);
    assert_eq!(
        block(&out, "sp")[1],
        "  contradictory the assumptions at prog.kio:1:1: requires 1's split separator not empty can never hold",
        "{out}"
    );
    assert_eq!(
        block(&out, "iso")[1],
        "  contradictory the assumptions at prog.kio:5:1: requires 1's iso_utc in range and requires 1 contradict",
        "{out}"
    );
}

/// H97: `map`, `filter`, `all`, `any` over a list. A known list is unrolled in the interpreter's
/// order (an element `all` or `any` never reaches has no stop); any other is read over an index.
/// Each refutation replays: the run stops at the closure's operator on the element named.
const LISTS: &str = "#[ensures(true)]
fn third(a: Int) -> List<Int> { [1, 2, a].map(|x| x + 1) }

#[requires(xs.len() == 3 && xs[0] == 0 && xs[1] == 0)]
fn each(xs: List<Int>) -> List<Int> { xs.map(|x| x + 1) }

#[ensures(!result)]
fn skipped(a: Int) -> Bool { [0, a].all(|x| x + 1 < 1) }

#[ensures(true)]
fn reached(a: Int) -> Bool { [0, a].any(|x| x + 1 > 5) }

#[ensures(xs.filter(|x| x > 0).len() <= xs.len())]
#[ensures(xs.filter(|x| x > 0).len() == xs.len())]
fn kept(xs: List<Int>) -> Int { 0 }

#[ensures(result == xs.map(|y| y > k))]
fn over(xs: List<Int>, k: Int) -> List<Bool> { xs.map(|x| x > k) }

#[ensures(true)]
fn stops(xs: List<Int>) -> Bool { xs.all(|x| x + 1 > 0) }

#[test]
fn t() { skipped(9223372036854775807); }

fn main() {}
";

#[test]
fn list_closures_refute_by_the_interpreters_order() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), LISTS).unwrap();
    let (code, out, err) = kio(
        t.path(),
        &["check", "prog.kio", "--prove", "--all", "--solver", &z3],
        None,
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(code, 1, "{out}");
    // `map` runs every element: the third overflows at `MAX`.
    let b = block(&out, "third");
    assert!(
        b[1].starts_with("  proved        no overflow at prog.kio:2:53"),
        "{out}"
    );
    assert!(
        b[2].starts_with("  proved        no overflow at prog.kio:2:53"),
        "{out}"
    );
    assert_eq!(b[3], "  refuted       no overflow at prog.kio:2:53", "{out}");
    assert_eq!(b[7], "                values: a = 9223372036854775807", "{out}");
    // Over a list of unknown length, the element and the list replayed.
    let b = block(&out, "each");
    let at = b
        .iter()
        .position(|l| l.starts_with("  refuted       no overflow at prog.kio:5:52"))
        .expect(&out);
    assert_eq!(
        b[at + 4],
        "                values: xs = [0, 0, 9223372036854775807]",
        "{out}"
    );
    // `all` stops at element 0's `false`: element 1's `x + 1` never runs.
    let b = block(&out, "skipped");
    assert!(b[1..].iter().all(|l| l.starts_with("  proved ")), "{out}");
    // `any` goes on past element 0's `false`, and element 1 overflows.
    let b = block(&out, "reached");
    assert!(
        b[1].starts_with("  proved        no overflow at prog.kio:11:47"),
        "{out}"
    );
    assert_eq!(b[2], "  refuted       no overflow at prog.kio:11:47", "{out}");
    // `filter` keeps at most every element; what it keeps is not known, and the clause is false.
    let b = block(&out, "kept");
    assert!(b[1].starts_with("  proved        ensures 1 "), "{out}");
    assert!(
        b[2].ends_with("counterexample did not replay: it needs a result of `filter` the proof does not know (a built-in is known only as a function of its values)"),
        "{out}"
    );
    // A closure computing the same term is the same function.
    assert!(
        block(&out, "over")[1].starts_with("  proved        ensures 1 "),
        "{out}"
    );
    let b = block(&out, "stops");
    assert_eq!(
        b[1],
        "  unknown       not in fragment at prog.kio:21:35: `.all()` over a list of unknown length, its closure can stop (no overflow): an element's call or stop under a quantifier is not an obligation a proof can pin",
        "{out}"
    );
    // The interpreter agrees: `skipped` at `MAX` returns; each pasted test stops where the
    // proof says.
    let tests: Vec<String> = ["third", "each", "reached"]
        .iter()
        .map(|f| {
            let b = block(&out, f);
            let i = b.iter().position(|l| l.contains("test (paste it")).expect(&out);
            let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
            (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
        })
        .collect();
    let with = format!("{LISTS}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("ok   t  "), "{out}");
    for f in ["third", "each", "reached"] {
        assert!(out.contains(&format!("FAIL {f}_refuted_")), "{f}\n{out}{err}");
    }
    assert_eq!(out.matches("Int overflow").count(), 3, "{out}{err}");
}

/// H97 review C1: a closure computing `k - y` is not the body's `x - k`; refuted, the values
/// replayed.
const SUB: &str = "#[requires(k >= 0 && k <= 10 && xs.all(|x| x >= 0 && x <= 10))]
#[ensures(result == xs.map(|y| k - y))]
fn sub(xs: List<Int>, k: Int) -> List<Int> { xs.map(|x| x - k) }

#[ensures(true)]
fn two(a: Int, b: Int) -> List<Int> { [a, b].map(|x| x + 1) }

fn main() {}
";

#[test]
fn a_swapped_closure_is_refuted_and_each_elements_test_has_its_own_name() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), SUB).unwrap();
    let (code, out, err) = kio(
        t.path(),
        &["check", "prog.kio", "--prove", "--all", "--solver", &z3],
        None,
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "sub");
    let at = b
        .iter()
        .position(|l| l.starts_with("  refuted       ensures 1 "))
        .expect(&out);
    assert!(b[at + 4].starts_with("                values: xs = ["), "{out}");
    // Review L1: one test name per element; pasted together they compile and both fail.
    let b = block(&out, "two");
    let tests: Vec<String> = (b.iter().enumerate())
        .filter(|(_, l)| l.contains("test (paste it"))
        .map(|(i, _)| {
            let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
            (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
        })
        .collect();
    assert_eq!(tests.len(), 2, "{out}");
    assert!(tests[0].contains("fn two_refuted_overflow_line_6_col_56_0()"), "{out}");
    assert!(tests[1].contains("fn two_refuted_overflow_line_6_col_56_1()"), "{out}");
    let with = format!("{SUB}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(out.matches("FAIL two_refuted_").count(), 2, "{out}{err}");
}

/// H98 (W5): a function named in its own clause at other arguments is unfolded there, never read
/// through its own contract; at its parameters the call stays refused. Each refutation replays:
/// `f`'s false relation, `g`'s unfolded `+` at `MAX - 1`, `h`'s step a contract would assume.
const OWN: &str = "#[requires(x > -1000 && x < 1000)]
#[ensures(result == f(x - 1) + 1)]
fn f(x: Int) -> Int { x * 2 }

#[requires(x < 9223372036854775807)]
#[ensures(g(x + 1) > result)]
fn g(x: Int) -> Int { x + 1 }

#[requires(x > -1000 && x < 1000)]
#[ensures(result == 0)]
#[ensures(h(x + 1) == 0)]
fn h(x: Int) -> Int { if x == 5 { 1 } else { 0 } }

#[ensures(k(x) == result)]
#[ensures(result == k(x - 1) + 1)]
fn k(x: Int) -> Int { x }

fn main() {}
";

#[test]
fn a_function_in_its_own_clause_is_unfolded_and_refutes_by_replay() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), OWN).unwrap();
    let (code, out, err) = kio(
        t.path(),
        &["check", "prog.kio", "--prove", "--all", "--solver", &z3],
        None,
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(code, 1, "{out}");
    let find = |f: &str, start: &str| {
        let b = block(&out, f);
        let at = b.iter().position(|l| l.starts_with(start)).expect(&out);
        b[at..].iter().map(|l| l.to_string()).collect::<Vec<_>>()
    };
    let b = find("f", "  refuted       ensures 1 ");
    assert!(
        b.contains(&"                assumes `f`'s body (unfolded)".to_string()),
        "{out}"
    );
    assert!(b[4].starts_with("                values: x = "), "{out}");
    let b = find("g", "  refuted       no overflow in ensures 1 at prog.kio:7:25");
    assert_eq!(b[4], "                values: x = 9223372036854775806", "{out}");
    assert!(
        !find("g", "  proved        ensures 1 `g(x + 1) > result`").is_empty(),
        "{out}"
    );
    // Its own contract at `x + 1` would prove ensures 2; the body says `h(4) == 1`.
    let b = find("h", "  refuted       ensures 2 ");
    assert_eq!(b[4], "                values: x = 4", "{out}");
    let b = block(&out, "k");
    let refused = "  unknown       ensures 1 `k(x) == result` at prog.kio:14:11: not in fragment: a call to `k` in its own clause: the clause restates the function it specifies";
    assert!(b.contains(&refused), "{out}");
    assert!(b.iter().any(|l| l.starts_with("  proved        ensures 2 ")), "{out}");
    // The interpreter agrees: each pasted test fails.
    let tests: Vec<String> = ["f", "g", "h"]
        .iter()
        .flat_map(|f| {
            let b: Vec<String> = block(&out, f).iter().map(|l| l.to_string()).collect();
            (b.iter().enumerate())
                .filter(|(_, l)| l.contains("test (paste it"))
                .map(|(i, _)| {
                    let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
                    (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(tests.len(), 4, "{out}");
    let with = format!("{OWN}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(out.matches("FAIL ").count(), 4, "{out}{err}");
    assert!(out.contains("Int overflow"), "{out}{err}");
}

/// H99: `/` and `%` stop where the interpreter does: a zero divisor, then `MIN / -1`.
const DIVS: &str = "#[ensures(true)]
fn quot(x: Int, y: Int) -> Int { x / y }

#[ensures(true)]
fn rem(x: Int) -> Int { x % -1 }

#[ensures(result == x / y)]
fn clause(x: Int, y: Int) -> Int { 0 }

#[requires(y != 0)]
#[requires(x > -9223372036854775807 - 1)]
#[ensures(x / y * y + x % y == x)]
fn whole(x: Int, y: Int) -> Int { x % y }

fn main() {}
";

#[test]
fn division_refutes_a_zero_divisor_and_min_by_minus_one_with_replayed_values() {
    let Some(z3) = z3() else { return };
    let (code, out, t) = prove(DIVS, &z3);
    assert_eq!(code, 1, "{out}");
    let b = block(&out, "quot");
    assert_eq!(b[1], "  refuted       divisor not zero at prog.kio:2:36", "{out}");
    assert_eq!(b[5], "                values: y = 0", "{out}");
    assert_eq!(
        b[6],
        "                hint: add a `requires` that the divisor is not 0, or check it before dividing"
    );
    let p = b
        .iter()
        .position(|l| l.starts_with("  refuted       no overflow at prog.kio:2:36"))
        .expect(&out);
    assert_eq!(
        b[p + 4],
        "                values: x = -9223372036854775807 - 1, y = -1",
        "{out}"
    );
    let b = block(&out, "rem");
    assert!(b.contains(&"  refuted       no overflow at prog.kio:5:27"), "{out}");
    assert!(
        b.contains(&"                values: x = -9223372036854775807 - 1"),
        "{out}"
    );
    let b = block(&out, "clause");
    assert_eq!(
        b[1], "  refuted       divisor not zero in ensures 1 at prog.kio:7:23",
        "{out}"
    );
    let b = block(&out, "whole");
    let words: Vec<&str> = (b.iter())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(words, ["proved"; 11], "{out}");
    // Each pasted test fails under `kio test` on its stop.
    let tests: Vec<String> = ["quot", "rem", "clause"]
        .iter()
        .flat_map(|f| {
            let b = block(&out, f);
            let starts: Vec<usize> = (b.iter().enumerate())
                .filter(|(_, l)| l.contains("test (paste it"))
                .map(|(i, _)| i)
                .collect();
            starts
                .into_iter()
                .map(|i| {
                    let end = b[i + 1..].iter().position(|l| l.trim() == "}").expect(&out) + i + 2;
                    (b[i + 1..end].iter().map(|l| &l[18..])).collect::<Vec<_>>().join("\n")
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(tests.len(), 5, "{out}");
    let with = format!("{DIVS}\n{}\n", tests.join("\n\n"));
    std::fs::write(t.path().join("prog.kio"), with).unwrap();
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"], None);
    assert_eq!(code, 1, "{out}{err}");
    let all = format!("{out}{err}");
    assert_eq!(all.matches("division by zero").count(), 2, "{all}");
    assert!(all.contains("Int overflow"), "{all}");
    assert!(all.contains("5 failed") || all.contains("0 passed"), "{all}");
}

/// `kio ARGS` in `cwd` with the vacuity query's `rlimit` at 1 (`KIO_TEST_VACUITY_RLIMIT`, read by
/// a debug build only), so the solver cannot tell whether a function's assumptions hold together.
fn kio_unsure(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(cwd)
        .env("KIO_TEST_VACUITY_RLIMIT", "1")
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

/// H100: `hundred`'s first draw (x = -534904783426661026) overflows at `*` and is skipped; the
/// second returns. `rare`'s `requires` no draw meets; `via`'s callee `wrong` breaks its `ensures`
/// on every input, so every run stops there.
const WITNESS: &str = "#[requires(x != 0)]
#[ensures(result != 0)]
fn hundred(x: Int) -> Int { x * 100 }

#[requires(x == 123456789123)]
#[ensures(result == x)]
fn rare(x: Int) -> Int { x }

#[ensures(result == x + 1)]
fn wrong(x: Int) -> Int { x }

#[requires(x >= 0 && x <= 100)]
#[ensures(result >= x)]
fn via(x: Int) -> Int { wrong(x) }

fn main() { let y = hundred(1) + rare(123456789123) + via(1); }
";

#[cfg(debug_assertions)]
#[test]
fn a_run_witnesses_assumptions_the_solver_could_not_tell() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), WITNESS).unwrap();
    let human = ["check", "prog.kio", "--prove", "--solver", &z3];
    let (code, out, err) = kio_unsure(t.path(), &human);
    assert_eq!(code, 1, "{out}{err}");
    for l in out.lines() {
        assert!(!(l.contains("unknown") && l.contains("proved")), "{l}\n{out}");
    }
    let b = block(&out, "hundred");
    assert_eq!(
        b[1], "  assumptions hold together: witnessed by a run at x = -26744",
        "{out}"
    );
    assert!(
        b[2].starts_with("  refuted       no overflow at prog.kio:3:31"),
        "{out}"
    );
    let ens = b.iter().find(|l| l.contains("ensures 1")).expect(&out);
    assert!(
        ens.starts_with("  proved        ensures 1 `result != 0` at prog.kio:2:1  z3"),
        "{out}"
    );
    // No draw meets the `requires`, or every run stops at a callee's violated `ensures`: no
    // witness, and the reason says so.
    let unsure = "the solver could not tell whether its assumptions hold together: rlimit 1 reached (no run of 100 drawn inputs returned)";
    for (f, line) in [("rare", "6:1"), ("via", "13:1")] {
        let b = block(&out, f);
        assert!(
            !b.iter().any(|l| l.contains("witnessed") || l.contains("proved ")),
            "{out}"
        );
        assert!(
            b.iter().any(|l| l.starts_with("  unknown       ensures 1 ")
                && l.ends_with(&format!("at prog.kio:{line}: {unsure}"))),
            "{out}"
        );
    }
    // `--json`: each obligation's `vacuity`, the draw and the values.
    let json = ["check", "prog.kio", "--prove", "--solver", &z3, "--json"];
    let (_, j1, _) = kio_unsure(t.path(), &json);
    let v: Value = serde_json::from_str(&j1).unwrap();
    let fs = v["proofs"]["functions"].as_array().unwrap();
    let f = |n: &str| {
        fs.iter().find(|f| f["function"] == n).unwrap()["obligations"]
            .as_array()
            .unwrap()
    };
    for o in f("hundred") {
        assert_eq!(
            o["vacuity"],
            serde_json::json!({"by": "run", "draw": 2, "values": {"x": "-26744"}})
        );
    }
    assert!(f("rare")
        .iter()
        .all(|o| o["vacuity"].is_null() && o["status"] == "unknown"));
    // The same witness, statuses and obligation hashes on a second run, and the hashes are
    // those of a run whose solver answered the vacuity query itself.
    let (_, j2, _) = kio_unsure(t.path(), &json);
    assert_eq!(j1, j2);
    let (_, plain, _) = kio(t.path(), &json, None);
    let p: Value = serde_json::from_str(&plain).unwrap();
    let hashes = |v: &Value| -> Vec<Value> {
        (v["proofs"]["functions"].as_array().unwrap().iter())
            .flat_map(|f| {
                f["obligations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|o| o["obligation"].clone())
            })
            .collect()
    };
    assert_eq!(hashes(&v), hashes(&p));
    let fs = p["proofs"]["functions"].as_array().unwrap();
    let hundred = fs.iter().find(|f| f["function"] == "hundred").unwrap();
    for o in hundred["obligations"].as_array().unwrap() {
        assert_eq!(
            o["vacuity"],
            serde_json::json!({"by": "solver", "draw": null, "values": null})
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn contradictory_requires_are_never_witnessed() {
    let Some(z3) = z3() else { return };
    // The vacuity query `unsat`: `contradictory`, no run sought.
    let (_, out, _t) = prove(VACUOUS, &z3);
    let b = block(&out, "never");
    assert!(b[1].starts_with("  contradictory the assumptions"), "{out}");
    assert!(!out.contains("witnessed"), "{out}");
    // Made `unknown`: no draw meets both `requires`, so nothing is proved.
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), VACUOUS).unwrap();
    let (_, out, _) = kio_unsure(t.path(), &["check", "prog.kio", "--prove", "--solver", &z3]);
    assert!(!out.contains("witnessed") && !out.contains("proved"), "{out}");
}

/// H100: a function proved through a witness, on both sides of a review, then with its `requires`
/// narrowed in NEW so no draw meets it.
const WITNESSED: &str = "#[requires(x != 0 && x > -1000 && x < 1000)]
#[ensures(result != 0)]
fn hundred(x: Int) -> Int { x * 100 }
fn main() { let y = hundred(1); }
";

#[cfg(debug_assertions)]
#[test]
fn review_compares_witnessed_proofs_as_any_other() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    for d in ["old", "new"] {
        std::fs::create_dir(t.path().join(d)).unwrap();
        std::fs::write(t.path().join(d).join("app.kio"), WITNESSED).unwrap();
    }
    let args = [
        "review",
        "new/app.kio",
        "--base",
        "old/app.kio",
        "--mutants",
        "0",
        "--solver",
        &z3,
    ];
    let (code, out, err) = kio_unsure(t.path(), &args);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("  proved         ensures 1: result != 0 (z3)"), "{out}");
    assert!(!out.contains("no longer proved"), "{out}");
    let narrowed = WITNESSED.replace("x != 0 && x > -1000 && x < 1000", "x == 777");
    std::fs::write(t.path().join("new/app.kio"), narrowed).unwrap();
    let (code, out, err) = kio_unsure(t.path(), &args);
    assert_eq!(code, 3, "{out}{err}");
    assert!(
        out.contains("  not checked  ~ hundred: ensures 1 `result != 0` no longer proved: unknown: the solver could not tell whether its assumptions hold together: rlimit 1 reached (no run of 100 drawn inputs returned)"),
        "{out}"
    );
}

/// H101: `g`'s `ensures` is false (it returns `x`), `f`'s clause reads it at a clause call, and
/// `need`'s clause calls `pos` outside its `requires`. A clause reads a callee's contract where
/// it does not unfold its body: `g` and `one` are called through their contracts in the body too,
/// `pos`'s body is a loop.
const CLAUSE_CALLS: &str = "#[ensures(result > x)]
fn g(x: Int) -> Int { x }

#[requires(x >= 0 && x <= 100)]
#[ensures(g(x) > x)]
fn f(x: Int) -> Int { let _y = g(0); x }

#[ensures(result > 0)]
fn one(x: Int) -> Int { 1 }

#[ensures(one(x) > 0)]
#[ensures(one(x) > 1)]
fn k(x: Int) -> Int { let _y = one(0); x }

#[requires(x > 0)]
#[ensures(result > 0)]
fn pos(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[requires(x >= -5 && x <= 5)]
#[ensures(pos(x) > 0)]
#[ensures(x > 0)]
fn need(x: Int) -> Int { x }

fn main() { let y = f(1) + k(1) + need(1); }
";

#[test]
fn a_clause_call_shows_the_contract_it_assumes_and_its_requires_is_checked() {
    let Some(z3) = z3() else { return };
    let (code, out, _t) = prove(CLAUSE_CALLS, &z3);
    assert_eq!(code, 1, "{out}");
    // A proof through `g`'s false `ensures` is shown resting on it, refuted.
    let b = block(&out, "f");
    let at = b.iter().position(|l| l.contains("ensures 1 `g(x) > x`")).expect(&out);
    assert!(b[at].starts_with("  proved "), "{out}");
    assert_eq!(b[at + 1], "                assumes `g`'s contract (refuted)", "{out}");
    // A true contract proves what it gives; where it does not, the real `one` refutes the
    // clause, replayed.
    let b = block(&out, "k");
    let at = b.iter().position(|l| l.contains("ensures 1 `one(x) > 0`")).expect(&out);
    assert!(b[at].starts_with("  proved "), "{out}");
    assert_eq!(b[at + 1], "                assumes `one`'s contract (proved)", "{out}");
    let at = b.iter().position(|l| l.contains("ensures 2 `one(x) > 1`")).expect(&out);
    assert!(b[at].starts_with("  refuted "), "{out}");
    // `pos`'s `requires` at the clause call: an O4, refuted with the run that breaks it.
    let b = block(&out, "need");
    let at = (b.iter())
        .position(|l| l.contains("call to `pos`: requires 1 `x > 0` in ensures 1"))
        .expect(&out);
    assert!(b[at].starts_with("  refuted "), "{out}");
    let rest = &b[at..];
    assert!(
        rest.iter().any(|l| l.starts_with("                values: x = ")),
        "{out}"
    );
    assert!(
        rest.contains(
            &"                hint: establish `pos`'s `requires` before the call, or add it to `need`'s `requires`"
        ),
        "{out}"
    );
    assert!(
        rest.contains(&"                no test: `kio test` does not check the contract of a call inside a clause, so a test with these values would pass; fix the clause or widen the callee's `requires`"),
        "{out}"
    );
    // The O4 is never a fact: `need`'s ensures 2 is not proved (the run stops at ensures 1 first).
    let e2 = b.iter().find(|l| l.contains("ensures 2 `x > 0`")).expect(&out);
    assert!(e2.starts_with("  unknown "), "{out}");
}

/// H101's witness rule: `bad`'s clause call reads `g`'s contract (false on every input) in the
/// vacuity query, so a run that checks it never returns; `good`'s callee keeps its contract.
const CLAUSE_WITNESS: &str = "#[ensures(result > x)]
fn g(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[ensures(result >= x)]
fn h(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[requires(x >= 0 && x <= 100)]
#[ensures(g(x) >= x)]
fn bad(x: Int) -> Int { x }

#[requires(x >= 0 && x <= 100)]
#[ensures(h(x) >= x)]
fn good(x: Int) -> Int { x }

fn main() { let y = bad(1) + good(1); }
";

#[cfg(debug_assertions)]
#[test]
fn a_witness_run_checks_the_contracts_of_clause_calls() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), CLAUSE_WITNESS).unwrap();
    let (_, out, err) = kio_unsure(t.path(), &["check", "prog.kio", "--prove", "--solver", &z3]);
    // `bad`'s clause holds on every run (`g` returns `x`), but `g`'s contract does not: no
    // witness, nothing proved.
    let b = block(&out, "bad");
    assert!(!b.iter().any(|l| l.contains("witnessed")), "{out}{err}");
    let unsure = "the solver could not tell whether its assumptions hold together: rlimit 1 reached (no run of 100 drawn inputs returned)";
    assert!(
        b.iter()
            .any(|l| l.starts_with("  unknown       ensures 1 ") && l.ends_with(unsure)),
        "{out}"
    );
    let b = block(&out, "good");
    assert!(
        b[1].starts_with("  assumptions hold together: witnessed by a run at x = "),
        "{out}"
    );
    assert!(b.iter().any(|l| l.starts_with("  proved        ensures 1 ")), "{out}");
}

/// H101: a clause obligation resting on a callee's contract changes with it: never `kept`.
#[test]
fn review_shows_a_clause_call_whose_callees_contract_changed() {
    let Some(z3) = z3() else { return };
    let old = "#[ensures(result >= x)]
fn h(x: Int) -> Int { let mut s = x; for _i in 0..1 { s = s + 0; } s }

#[requires(x >= 0 && x <= 100)]
#[ensures(h(x) >= x)]
fn f(x: Int) -> Int { x }
fn main() { let y = f(1); }
";
    let new = old.replace("#[ensures(result >= x)]", "#[ensures(result >= x && result <= x)]");
    let t = tempfile::tempdir().unwrap();
    for (d, src) in [("old", old), ("new", new.as_str())] {
        std::fs::create_dir(t.path().join(d)).unwrap();
        std::fs::write(t.path().join(d).join("app.kio"), src).unwrap();
    }
    let args = [
        "review",
        "new/app.kio",
        "--base",
        "old/app.kio",
        "--mutants",
        "0",
        "--solver",
        &z3,
    ];
    let (_, out, err) = kio(t.path(), &args, None);
    assert!(
        out.contains("  proved       proved again: f (its obligation changed: ensures 1 `h(x) >= x`)"),
        "{out}{err}"
    );
    assert!(!out.contains("kept: f"), "{out}");
}

/// H102: host/tests/fixtures/loops.kio proved: each function's lines as `(status, start of the
/// rest)`, in order, its termination line left out.
fn loop_lines(out: &str, f: &str) -> Vec<(String, String)> {
    (block(out, f)[1..].iter())
        .filter(|l| !l.starts_with("   ") && !l.contains(" not proved to end "))
        .map(|l| {
            let (s, rest) = l.trim_start().split_once(' ').unwrap();
            (s.to_string(), rest.trim_start().to_string())
        })
        .collect()
}

/// H102's soundness tests 1-16 (guest-host-todo.md): no false property is `proved`; each
/// counterexample a run shows is `refuted`, with where the invariant broke.
#[test]
fn loops_are_proved_by_their_invariants() {
    let Some(z3) = z3() else { return };
    let src = include_str!("fixtures/loops.kio");
    let (code, out, _t) = prove(src, &z3);
    assert_eq!(code, 1, "{out}");
    let all = |f: &str| loop_lines(&out, f);
    let statuses = |f: &str| all(f).into_iter().map(|(s, _)| s).collect::<Vec<_>>();
    let line = |f: &str, start: &str| -> (String, String) {
        (all(f).into_iter())
            .find(|(_, r)| r.starts_with(start))
            .unwrap_or_else(|| panic!("no `{start}` under {f}:\n{out}"))
    };
    let has = |f: &str, status: &str, start: &str, contains: &str| {
        let (s, r) = line(f, start);
        assert_eq!(s, status, "{f}: {r}\n{out}");
        assert!(r.contains(contains), "{f}: {r} lacks {contains:?}\n{out}");
    };
    // (1) a counter.
    assert_eq!(statuses("count"), ["proved"; 4], "{out}");
    has("count", "proved", "ensures 1", "");
    let b = block(&out, "count");
    assert!(
        b.contains(&"                assumes invariant 1.1 `c == i` at prog.kio:8:5 (proved)"),
        "{out}"
    );
    assert_eq!(
        b.last().copied(),
        Some("  the loop at 8:5 is not proved to end (fuel bounds it): each `proved` holds whenever `count` returns")
    );
    // (2) false on entry: refuted, replayed with its test; what rests on it is `unknown`.
    has(
        "wrong",
        "refuted",
        "invariant 1.1 `c == 1` on entry",
        "does not hold on entry: at n = 0",
    );
    let rests = "rests on invariant 1.1 `c == 1` at prog.kio:20:5, which is not established (on entry: refuted)";
    has("wrong", "unknown", "ensures 1 `result == n`", rests);
    assert!(
        out.contains("fn wrong_refuted_invariant_1_1_on_entry() {\n                      wrong(0);"),
        "{out}"
    );
    // (3) not preserved: refuted after iteration 4.
    has(
        "kept",
        "refuted",
        "invariant 1.1 `c <= 3` preserved",
        "it fails after iteration 4",
    );
    has(
        "kept",
        "unknown",
        "ensures 1",
        "which is not established (preserved: refuted)",
    );
    // (4) true, not inductive: `unknown`, from a state the loop may never reach.
    has(
        "weak",
        "unknown",
        "invariant 1.1 `c <= n` preserved",
        "is not preserved from a state the loop may never reach: from c = ",
    );
    has(
        "weak",
        "unknown",
        "ensures 1",
        "which is not established (preserved: unknown)",
    );
    // (5) inductive and too weak.
    has("weakish", "proved", "invariant 1.1 `c >= 0` on entry", "");
    has("weakish", "proved", "invariant 1.1 `c >= 0` preserved", "");
    has(
        "weakish",
        "unknown",
        "ensures 1",
        "after the loop at 56:5, which its invariants allow",
    );
    let b = block(&out, "weakish");
    assert!(
        b.contains(&"                hint: strengthen the invariant or add one"),
        "{out}"
    );
    // (6) havoc: the assigned local unknown, the other kept.
    has(
        "nohav",
        "unknown",
        "ensures 1",
        "after the loop at 75:5, which the loop, with no invariant, allows",
    );
    has("nohav", "proved", "ensures 2", "");
    assert!(block(&out, "nohav").contains(&"                hint: add an `#[invariant]` stating what the loop keeps"));
    // (7) nested.
    assert!(statuses("nested").iter().all(|s| s == "proved"), "{out}");
    assert!(block(&out, "nested")
        .last()
        .unwrap()
        .starts_with("  loops at 86:5, 88:9 are not proved to end"));
    has(
        "nested_bad",
        "refuted",
        "invariant 2.1 `c == 3 * i + j + 1` on entry",
        "",
    );
    has("nested_bad", "unknown", "invariant 1.1 `c == 3 * i` preserved", "");
    has("nested_bad", "unknown", "ensures 1", "rests on invariant 1.1");
    assert!(!statuses("nested_bad")[3..].contains(&"proved".to_string()), "{out}");
    // (8) two loops: what rests on the first only is proved.
    has("seq", "refuted", "invariant 2.1 `k == i` preserved", "");
    has("seq", "proved", "no overflow at prog.kio:281:15", "");
    has("seq", "unknown", "ensures 2", "rests on invariant 2.1");
    // (9) `break`: an exit of its own; a search.
    has("brk", "refuted", "ensures 1 `result == 10`", "");
    assert!(block(&out, "brk").contains(&"                      brk();"), "{out}");
    assert!(statuses("search").iter().all(|s| s == "proved"), "{out}");
    has("search", "proved", "index in bounds at prog.kio:131:12", "");
    // (10) `continue` is a back edge.
    has(
        "cont",
        "refuted",
        "invariant 1.1 `c <= 2` preserved",
        "it fails after iteration 4",
    );
    // (11) `return` in the body.
    assert!(statuses("search_ret").iter().all(|s| s == "proved"), "{out}");
    has("search_wrong", "refuted", "ensures 1", "");
    // (12) `loop` without an invariant: havoc.
    has("lp", "proved", "ensures 1 `result == 0`", "");
    has(
        "lp2",
        "unknown",
        "ensures 1 `result == n + 1`",
        "which the loop, with no invariant, allows",
    );
    // (13) an empty range: `i` is `a` at its only head.
    assert_eq!(statuses("empty_range"), ["proved"; 4], "{out}");
    // (14) `false`: refuted on entry, everything after it contradictory, never proved.
    has(
        "never",
        "contradictory",
        "the assumptions",
        "invariant 1.1 at prog.kio:218:5 can never hold",
    );
    has(
        "never",
        "refuted",
        "invariant 1.1 `false` on entry",
        "does not hold on entry",
    );
    assert!(!statuses("never").contains(&"proved".to_string()), "{out}");
    // (15) the invariant's own stop at the final head; no operator of it a range fact.
    has("final_head", "refuted", "index in bounds in invariant 1.1", "");
    assert!(!statuses("final_head").contains(&"proved".to_string()), "{out}");
    has("norange", "unknown", "ensures 1", "");
    // (16) the `+=` proved by the invariant; without it `unknown`, never refuted.
    assert!(statuses("tens").iter().all(|s| s == "proved"), "{out}");
    has("tens_bare", "unknown", "no overflow at prog.kio:266:9", "");
    assert!(!statuses("tens_bare").contains(&"refuted".to_string()), "{out}");
}

/// H102 (17): the witness run checks invariants, so a draw on which one breaks is never a
/// witness (L58 checks them in any run outside a clause).
#[cfg(debug_assertions)]
#[test]
fn a_draw_breaking_an_invariant_is_no_witness() {
    let Some(z3) = z3() else { return };
    let src = |inv: &str| {
        format!(
            "#[requires(n >= 1 && n <= 5)]
#[ensures(result >= 0)]
fn w(n: Int) -> Int {{
    let mut c = 0;
    #[invariant({inv})]
    for i in 0..n {{
        c += 1;
    }}
    c
}}
fn main() {{}}
"
        )
    };
    let t = tempfile::tempdir().unwrap();
    let args = ["check", "prog.kio", "--prove", "--solver", &z3];
    // True: the first draw meeting the `requires` returns and witnesses.
    std::fs::write(t.path().join("prog.kio"), src("c >= 0")).unwrap();
    let (_, out, _) = kio_unsure(t.path(), &args);
    assert!(
        block(&out, "w")[1].starts_with("  assumptions hold together: witnessed by a run at n = "),
        "{out}"
    );
    // False after the first iteration on every input: no draw returns, nothing is proved.
    std::fs::write(t.path().join("prog.kio"), src("c == 0")).unwrap();
    let (_, out, _) = kio_unsure(t.path(), &args);
    let b = block(&out, "w");
    assert!(
        !b.iter().any(|l| l.contains("witnessed") || l.starts_with("  proved")),
        "{out}"
    );
    assert!(
        b.iter()
            .any(|l| l.starts_with("  unknown       invariant 1.1 `c == 0` on entry")
                && l.ends_with("(no run of 100 drawn inputs returned)")),
        "{out}"
    );
}

/// H102 (18): obligation identity with loops. Two runs agree; an invariant's text is in the
/// hash of what rests on it, even where the query is the same (`(i <= n)` lowers as `i <= n`);
/// a body edit that leaves the query equal keeps it; `--json` carries the kinds and `loops`.
#[test]
fn an_invariants_text_is_in_the_hash_of_what_rests_on_it() {
    let Some(z3) = z3() else { return };
    let src = |inv: &str, step: &str| {
        format!(
            "#[requires(0 <= n && n <= 100)]
#[ensures(result <= n)]
fn f(n: Int) -> Int {{
    let mut c = 0;
    #[invariant({inv})]
    for i in 0..n {{
        {step};
    }}
    c
}}
fn main() {{}}
"
        )
    };
    let ensures = |s: &str| -> (String, Value) {
        let (_, j) = proofs(s, &z3);
        let f = &j["functions"][0];
        let o = (f["obligations"].as_array().unwrap().iter())
            .find(|o| o["kind"] == "ensures")
            .unwrap()
            .clone();
        (o["obligation"].as_str().unwrap().to_string(), f.clone())
    };
    let (a, f) = ensures(&src("c == i && i <= n + 1", "c += 1"));
    assert_eq!(a, ensures(&src("c == i && i <= n + 1", "c += 1")).0);
    assert_ne!(a, ensures(&src("c == i && n + 1 >= i", "c += 1")).0);
    assert_ne!(a, ensures(&src("c == i && (i <= n + 1)", "c += 1")).0);
    assert_eq!(a, ensures(&src("c == i && i <= n + 1", "c = c + 1")).0);
    // `--json`: the invariant lines' kinds, `loop` and `index`; the assumption; the loops.
    let os = f["obligations"].as_array().unwrap();
    let kinds: Vec<&str> = os.iter().map(|o| o["kind"].as_str().unwrap()).collect();
    for k in ["invariant_entry", "invariant_kept", "invariant_stop"] {
        assert!(kinds.contains(&k), "{kinds:?}");
    }
    let entry = os.iter().find(|o| o["kind"] == "invariant_entry").unwrap();
    assert_eq!((entry["loop"].clone(), entry["index"].clone()), (1.into(), 1.into()));
    let e = os.iter().find(|o| o["kind"] == "ensures").unwrap();
    assert_eq!(e["status"], "proved");
    assert_eq!(e["assumes"][0]["kind"], "invariant");
    assert_eq!(e["assumes"][0]["name"], "1.1");
    assert_eq!(e["assumes"][0]["status"], "proved");
    assert_eq!(
        f["loops"],
        serde_json::json!([{"span": {"file": "prog.kio", "line": 5, "col": 5}, "invariants": ["c == i && i <= n + 1"], "proved": true}])
    );
}

/// Review M1: a function no path of which returns has its `ensures` `unknown` with the reason
/// (never a panic), and the other functions of the program keep their statuses.
#[test]
fn a_function_that_never_returns_is_unknown_and_the_rest_is_kept() {
    let Some(z3) = z3() else { return };
    let src = "#[ensures(result == 1)]
fn y3(n: Int) -> Int {
    let mut k = 0;
    loop {
        k += 1;
    }
}

#[ensures(result == 1)]
fn y1(n: Int) -> Int {
    let mut k = 0;
    while true {
        k += 0;
    }
    2
}

#[requires(a >= 0 && a <= 1000)]
#[ensures(result > a)]
fn ok(a: Int) -> Int { a + 1 }

fn main() {}
";
    let (code, out, _t) = prove(src, &z3);
    assert_eq!(code, 0, "{out}");
    for f in ["y3", "y1"] {
        let b = block(&out, f);
        assert!(
            b.iter()
                .any(|l| l.starts_with("  unknown       ensures 1 `result == 1`")
                    && l.ends_with(&format!(": {}", prove::NEVER_RETURNS.0))),
            "{out}"
        );
        assert!(
            b.contains(&format!("                hint: {}", prove::NEVER_RETURNS.1).as_str()),
            "{out}"
        );
    }
    let words: Vec<&str> = (block(&out, "ok")[1..].iter())
        .filter(|l| !l.starts_with("   "))
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(words, ["proved", "proved"], "{out}");
}
