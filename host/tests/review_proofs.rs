//! H83: proofs in `kio review` (contracts.md 3.5). Each row of the change table with its exit: a
//! lost proof and a new assumption 3, a `refuted` obligation 1, `kept` (a callee rewritten under
//! its contract) and newly proved unchanged; the no-solver line; the `--json` fields. The solver
//! is the pinned z3 `KIO_Z3` names (tools/install-z3.sh): without it these are skipped with a
//! note, and under CI they fail.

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
            let note = "note: KIO_Z3 is not set, so `kio review`'s proofs are not run (tools/install-z3.sh)\n";
            let _ = std::io::stderr().write_all(note.as_bytes());
            None
        }
    }
}

/// `old/app.kio` and `new/app.kio` in a directory of their own.
struct Sides {
    dir: tempfile::TempDir,
}

impl Sides {
    fn new(old: &str, new: &str) -> Sides {
        let dir = tempfile::tempdir().unwrap();
        for d in ["old", "new", "tmp"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        std::fs::write(dir.path().join("old/app.kio"), old).unwrap();
        std::fs::write(dir.path().join("new/app.kio"), new).unwrap();
        Sides { dir }
    }

    /// `files` (`app.kio` first) on each side.
    fn files(old: &[(&str, &str)], new: &[(&str, &str)]) -> Sides {
        let s = Sides::new(old[0].1, new[0].1);
        for (side, fs) in [("old", old), ("new", new)] {
            for (name, src) in &fs[1..] {
                std::fs::write(s.dir.path().join(side).join(name), src).unwrap();
            }
        }
        s
    }

    /// `kio review new/app.kio --base old/app.kio --mutants 0 ARGS`, with no z3 on `PATH`.
    fn review(&self, args: &[&str]) -> (i32, String, String) {
        let tmp = self.dir.path().join("tmp");
        let mut all = vec!["review", "new/app.kio", "--base", "old/app.kio", "--mutants", "0"];
        all.extend(args);
        let out = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(&all)
            .current_dir(self.dir.path())
            .env("TMPDIR", &tmp)
            .env("PATH", &tmp)
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
    }

    /// The Contracts section's lines, after checking its first line is H73's.
    fn contracts(&self, z3: &str) -> (i32, Vec<String>, String) {
        let (code, out, err) = self.review(&["--solver", z3]);
        assert!(err.is_empty(), "{err}");
        let lines = section(&out, "Contracts");
        assert_eq!(
            lines[0],
            "  tested       contracts are checked in kio test and in this review; kio run does not check them",
            "{out}"
        );
        (code, lines, out)
    }

    fn json(&self, z3: &str) -> (i32, Value) {
        let (code, out, err) = self.review(&["--solver", z3, "--json"]);
        let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
        // H88: the exit `--json` states is the process's.
        assert_eq!(v["exit"]["code"], code, "{out}");
        (code, v)
    }
}

/// The lines of section `title`, up to the next title.
fn section(out: &str, title: &str) -> Vec<String> {
    let mut lines = out.lines().skip_while(|l| *l != title);
    assert!(lines.next().is_some(), "no section {title}:\n{out}");
    lines.take_while(|l| l.starts_with(' ')).map(String::from).collect()
}

fn has(lines: &[String], want: &str, out: &str) {
    assert!(lines.iter().any(|l| l == want), "no line {want:?} in\n{out}");
}

/// `twice` proved through `grow`'s contract.
const OLD: &str = "#[requires(n >= 0 && n <= 1000)]
#[ensures(result >= n)]
fn grow(n: Int) -> Int { n + 1 }

#[requires(n >= 0 && n <= 100)]
#[ensures(result >= n)]
fn twice(n: Int) -> Int { grow(n) }

fn main() -> Int { twice(3) }

#[test]
fn t() { assert(twice(3) >= 3, \"ok\"); }
";

const GROW: &str = "fn grow(n: Int) -> Int { n + 1 }";

#[test]
fn a_callee_rewritten_under_its_contract_keeps_the_callers_proofs() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(OLD, &OLD.replace(GROW, "fn grow(n: Int) -> Int { 1 + n + 0 }"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
    has(
        &lines,
        "  proved       kept: twice (`grow`'s body changed, its contract did not)",
        &out,
    );
    // `grow`'s own obligations changed with its body: proved again, not kept; one row (RV2).
    has(
        &lines,
        "  proved       proved again: grow (their obligations changed: ensures 1 `result >= n`, no overflow)",
        &out,
    );
    assert!(!lines.iter().any(|l| l.contains(" ~ ")), "{out}");
    // RV2: a proved clause's status first, the solver named; rlimit, fuel and what the tests
    // found only with `--verbose`.
    assert_eq!(
        lines
            .iter()
            .filter(|l| *l == "  proved         ensures 1: result >= n (z3)")
            .count(),
        2,
        "{out}"
    );
    has(&lines, "  proved         no overflow: 2 obligations proved (z3)", &out);
    has(&lines, "                     assumes `grow`'s contract (proved)", &out);
    // RV2: Identity names the solver by version and hash; its path only with `--verbose`.
    let identity = section(&out, "Identity");
    let solver: Vec<&String> = identity.iter().filter(|l| l.starts_with("  solver ")).collect();
    assert_eq!(solver.len(), 1, "{out}");
    assert!(solver[0].starts_with("  solver z3 4.15.3 sha256:"), "{out}");
    let (_, verbose, _) = s.review(&["--solver", &z3, "--verbose"]);
    let v_lines = section(&verbose, "Contracts");
    assert!(
        v_lines.iter().any(
            |l| l.starts_with("  proved         ensures 1: result >= n (z3 4.15.3, rlimit ")
                && l.contains("); tested: evaluated 1 time in 1 test (reach: 1 case); fuel ")
                && l.ends_with(" per call")
        ),
        "{verbose}"
    );
    has(
        &v_lines,
        "  proved         no overflow: 2 obligations proved (z3 4.15.3)",
        &verbose,
    );
    let shown = Path::new(&z3).display().to_string();
    has(
        &section(&verbose, "Identity"),
        &format!("  solver z3 4.15.3 {shown} sha256:{}", &solver[0][26..]),
        &verbose,
    );
    let (code, v) = s.json(&z3);
    assert_eq!(code, 0);
    let kept: Vec<(&str, &str)> = (v["contracts"]["kept"].as_array().unwrap().iter())
        .map(|k| (k["function"].as_str().unwrap(), k["what"].as_str().unwrap()))
        .collect();
    assert!(kept.contains(&("twice", "ensures 1 `result >= n`")), "{kept:?}");
    let k = (v["contracts"]["kept"].as_array().unwrap().iter())
        .find(|k| k["what"] == "ensures 1 `result >= n`")
        .unwrap();
    assert_eq!(k["callees_changed"], serde_json::json!(["grow"]));
}

#[test]
fn a_lost_proof_exits_3_with_the_reason_and_its_hint() {
    let Some(z3) = z3() else { return };
    let looped = "fn grow(n: Int) -> Int { let r = n.pow(1); r + 1 }";
    let s = Sides::new(OLD, &OLD.replace(GROW, looped));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(&lines, "  not checked  ~ grow: ensures 1 `result >= n` no longer proved: unknown: `.pow()`: not encoded yet (powers, shifts, bitwise and checked operations)", &out);
    let at = lines.iter().position(|l| l.contains("~ grow: ensures 1")).unwrap();
    assert!(
        lines[at + 1]
            .trim_start()
            .starts_with("hint: rewrite with `+ - * / %` and comparisons"),
        "{out}"
    );
    // `twice` stays proved, but rests on a callee no longer proved.
    has(
        &lines,
        "  not checked  ~ twice assumes `grow`'s contract, now unknown (was proved)",
        &out,
    );
    // A removed `ensures` is a lost proof too.
    let s = Sides::new(OLD, &OLD.replacen("#[ensures(result >= n)]\n", "", 1));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(
        &lines,
        "  not checked  ~ grow: ensures 1 `result >= n` no longer proved: the clause is gone from NEW",
        &out,
    );
}

#[test]
fn a_contradictory_requires_loses_the_proof() {
    let Some(z3) = z3() else { return };
    // No caller and no test, so only the proof says anything.
    let old = "#[requires(n >= 0 && n <= 10)]\n#[ensures(result >= n)]\nfn inc(n: Int) -> Int { n + 1 }\nfn main() -> Int { 0 }\n";
    let s = Sides::new(old, &old.replace("n <= 10", "n < 0"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(
        &lines,
        "  not checked  ~ inc: ensures 1 `result >= n` no longer proved: contradictory: its assumptions contradict (above)",
        &out,
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("contradictory") && l.contains("proved (")),
        "{out}"
    );
}

#[test]
fn a_new_assumption_exits_3() {
    let Some(z3) = z3() else { return };
    let old = OLD.replace(
        "fn twice(n: Int) -> Int { grow(n) }",
        "fn twice(n: Int) -> Int { n + 1 }",
    );
    let s = Sides::new(&old, OLD);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(&lines, "  not checked  + twice assumes `grow`'s contract", &out);
    has(
        &lines,
        "  proved       + twice: call to `grow`: requires 1 `n >= 0 && n <= 1000` proved",
        &out,
    );
    let (_, v) = s.json(&z3);
    let c = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "assumes")
        .unwrap();
    assert_eq!(
        (c["function"].as_str(), c["kind"].as_str(), c["name"].as_str()),
        (Some("twice"), Some("contract"), Some("grow"))
    );
}

#[test]
fn a_refuted_obligation_exits_1_with_its_values_and_test() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(OLD, &OLD.replace(GROW, "fn grow(n: Int) -> Int { n - 1 }"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 1, "{out}");
    // RV8a: the verdict says it plainly, with the result the values give.
    let first = out.lines().next().unwrap_or_default();
    assert!(first.starts_with("FAILED: grow can return "), "{out}");
    assert!(
        first.contains(", breaking ensures 1 `result >= n` (new/app.kio:2), e.g. n = "),
        "{out}"
    );
    let at = (lines.iter())
        .position(|l| {
            l.starts_with("  refuted      grow: ensures 1 `result >= n` refuted at new/app.kio:2:1: values n = ")
        })
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        lines[at + 1].trim_start(),
        "hint: `grow` breaks this `ensures` on these values: fix the body, or the clause"
    );
    assert_eq!(lines[at + 2].trim_start(), "test (paste it; `kio test` fails on it):");
    assert_eq!(lines[at + 3].trim_start(), "#[test]");
    assert_eq!(lines[at + 4].trim_start(), "fn grow_refuted_ensures_1() {");
    // RV2: labelled `refuted`, not `error`; the exit is still 1.
    has(
        &lines,
        "  refuted        ensures 1: result >= n (at new/app.kio:2:1, below); not checked (a test that reaches it failed: t)",
        &out,
    );
    assert!(!lines.iter().any(|l| l.starts_with("  error ")), "{out}");
    let (code, v) = s.json(&z3);
    assert_eq!(code, 1);
    let grow = (v["contracts"]["functions"].as_array().unwrap().iter())
        .find(|f| f["function"] == "grow")
        .unwrap();
    let clause = &grow["clauses"][1];
    assert_eq!(clause["status"], "refuted");
    assert_eq!(clause["proof"]["status"], "refuted");
    assert!(clause["proof"]["values"]["n"].is_string(), "{clause}");
}

#[test]
fn a_newly_proved_function_does_not_change_the_exit() {
    let Some(z3) = z3() else { return };
    let looped = "fn grow(n: Int) -> Int { let r = n.pow(1); r + 1 }";
    let s = Sides::new(&OLD.replace(GROW, looped), OLD);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
    has(&lines, "  proved       + grow: ensures 1 `result >= n` proved", &out);
}

#[test]
fn without_a_solver_the_section_says_so_and_the_exit_is_unchanged() {
    let s = Sides::new(OLD, &OLD.replace("twice(3) }", "twice(4) }"));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let lines = section(&out, "Contracts");
    let at = (lines.iter())
        .position(|l| l == "  not checked  no solver: proofs not run (z3 4.15.3 on PATH, or --solver)")
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        lines[at + 1].trim_start(),
        "hint: tools/install-z3.sh, or --solver PATH"
    );
    assert!(!out.contains("solver z3"), "{out}");
    let (_, out, _) = s.review(&["--json"]);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["contracts"]["solver"], Value::Null);
    assert_eq!(
        v["contracts"]["not_run"]["hint"],
        "tools/install-z3.sh, or --solver PATH"
    );
    assert_eq!(v["contracts"]["functions"][0]["clauses"][1]["proof"], Value::Null);
    assert_eq!(v["identity"]["solver"], Value::Null);
    // A solver asked for must be there: exit 2, with the fix.
    let (code, _, err) = s.review(&["--solver", "no-such-z3"]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "kio: no solver: z3 4.15.3 not found as no-such-z3 on PATH or in the current directory\n  hint: tools/install-z3.sh, or --solver PATH\n"
    );
    // RV2: a name without `/` is looked up on `PATH`, as a shell does; a path is not.
    let Some(z3) = z3() else { return };
    let bin = s.dir.path().join("tmp/bin");
    std::fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(&z3, bin.join("z3")).unwrap();
    let (code, out, err) = s.review(&["--solver", "tmp/bin/z3"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, _, err) = s.review(&["--solver", "z3"]);
    assert_eq!(code, 2, "{err}");
    std::os::unix::fs::symlink(&z3, s.dir.path().join("tmp/z3")).unwrap();
    let (code, out, err) = s.review(&["--solver", "z3"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        section(&out, "Identity")
            .iter()
            .any(|l| l.starts_with("  solver z3 4.15.3 sha256:")),
        "{out}"
    );
}

/// The `--json` fields H83 adds, by name, against the schema contracts.md 3.5 pins.
#[test]
fn the_json_fields() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(OLD, &OLD.replace(GROW, "fn grow(n: Int) -> Int { 1 + n + 0 }"));
    let (_, v) = s.json(&z3);
    let keys = |v: &Value| -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    let c = &v["contracts"];
    assert_eq!(
        keys(c),
        [
            "changes",
            "functions",
            "kept",
            "mutants",
            "not_run",
            "note",
            "proof_changes",
            "solver"
        ]
    );
    assert_eq!(keys(&c["solver"]), ["path", "sha256", "version"]);
    assert_eq!(c["solver"]["version"], "4.15.3");
    assert_eq!(keys(&v["identity"]["solver"]), ["path", "sha256", "version"]);
    let proof = [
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
        "what",
    ];
    let twice = (c["functions"].as_array().unwrap().iter())
        .find(|f| f["function"] == "twice")
        .unwrap();
    assert!(keys(twice).contains(&"obligations".to_string()));
    let requires = &twice["clauses"][0];
    assert_eq!(
        (requires["kind"].as_str(), &requires["proof"]),
        (Some("requires"), &Value::Null)
    );
    let ensures = &twice["clauses"][1];
    assert_eq!(ensures["status"], "proved");
    assert_eq!(keys(&ensures["proof"]), proof);
    assert_eq!(ensures["proof"]["obligation"].as_str().unwrap().len(), 64);
    assert_eq!(
        ensures["proof"]["assumes"],
        serde_json::json!([{"kind": "contract", "name": "grow", "status": "proved", "rests_on": [], "why": null}])
    );
    let o = &twice["obligations"][0];
    assert_eq!(keys(o), proof);
    assert_eq!(
        (o["kind"].as_str(), o["callee"].as_str()),
        (Some("call_requires"), Some("grow"))
    );
    for k in c["kept"].as_array().unwrap() {
        assert_eq!(
            keys(k),
            [
                "callees_changed",
                "function",
                "listed",
                "obligations",
                "program",
                "what"
            ]
        );
    }
    for p in c["proof_changes"].as_array().unwrap() {
        let mut want = vec!["change", "function", "obligations", "program", "reason"];
        // RT2a: a claim proved again or newly proved names the unproved contracts it rests on.
        if p["change"] == "changed" || p["change"] == "gained" {
            want.push("rests_on");
        }
        want.extend(["span", "status", "what"]);
        assert_eq!(keys(p), want);
    }
    assert!(Path::new(c["solver"]["path"].as_str().unwrap()).is_file());
}

/// `f` calls `g`, then `h`; `k`'s contract gives `g`'s `requires`, not `h`'s.
const SWITCH: &str = "#[ensures(result >= 0)]
fn k(x: Int) -> Int { 1 }
#[requires(x >= 0)]
fn g(x: Int) -> Int { 0 }
#[requires(x > 0)]
fn h(x: Int) -> Int { 0 }
#[ensures(result == 0)]
fn f(x: Int) -> Int { g(k(x)) }
#[test]
fn t() { assert(f(3) == 0, \"f\"); }
fn main() -> Int { f(1) + h(1) }
";

#[test]
fn a_call_switched_to_a_callee_whose_requires_is_not_proved_loses_the_proof() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(SWITCH, &SWITCH.replace("{ g(k(x)) }", "{ h(k(x)) }"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(
        &lines,
        "  not checked  ~ f: call to `h`: requires 1 `x > 0` not proved, where every call's `requires` was in OLD: unknown: counterexample did not replay: it needs `k` to return 0, which its contract allows",
        &out,
    );
    // A call removed with nothing in its place loses nothing (`g` is still proved where called).
    let s = Sides::new(SWITCH, &SWITCH.replace("{ g(k(x)) }", "{ 0 }"));
    let (code, _, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
}

const UTIL_OLD: &str = "#[requires(x < 1000)]
#[ensures(result > x)]
fn h(x: Int) -> Int { x + 1 - 1 + 1 }
#[requires(x < 1000)]
#[ensures(result > x)]
pub fn g(x: Int) -> Int { h(x) }
";

#[test]
fn a_proof_resting_on_a_contract_refuted_on_the_page_is_not_kept() {
    // `util::h` rewritten so its `ensures` is false: `util::g`'s and `f`'s obligations are the
    // same, but what they rest on is refuted, so no `kept` row, and the page names it.
    let Some(z3) = z3() else { return };
    let app = "mod util;
#[requires(x < 1000)]
#[ensures(result > x)]
fn f(x: Int) -> Int { util::g(x) }
fn main() -> Int { f(1) }
";
    let new_util = UTIL_OLD.replace("{ x + 1 - 1 + 1 }", "{ x }");
    let s = Sides::files(
        &[("app.kio", app), ("util.kio", UTIL_OLD)],
        &[("app.kio", app), ("util.kio", &new_util)],
    );
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 1, "{out}");
    assert!(!lines.iter().any(|l| l.contains("kept:")), "{out}");
    has(
        &lines,
        "  not checked  ~ f assumes `util::g`'s contract, now rests on `util::h`'s contract: refuted (was proved)",
        &out,
    );
    has(
        &lines,
        "                     assumes `util::g`'s contract (proved; rests on `util::h`'s contract: refuted)",
        &out,
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("  refuted      util::h: ensures 1 `result > x` refuted at ")),
        "{out}"
    );
    has(
        &lines,
        "                   no test: `util::h` is not `pub`, so a test in new/app.kio cannot call it; `kio test` on a file holding one shows it",
        &out,
    );
}

/// RT1b: `next_try` proved through `delay`'s contract, which nothing proves (a loop with no
/// invariant): `unknown` on both sides.
const DELAY: &str = "#[requires(base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1)]
#[ensures(result >= base && result <= cap)]
fn delay(base: Int, cap: Int, attempts: Int) -> Int {
    let mut d = base;
    for i in 1..attempts {
        if i >= 30 { return d; }
        if d > cap - d { return cap; }
        d = d * 2;
    }
    d.min(cap)
}

#[requires(base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1 && now >= 0 && now <= 1000000000000000)]
#[ensures(result > now)]
fn next_try(base: Int, cap: Int, attempts: Int, now: Int) -> Int { now + delay(base, cap, attempts) }

fn main() -> Int { next_try(1, 10, 3, 0) }

#[test]
fn t() { assert(next_try(1, 10, 3, 0) > 0, \"later\"); }
";

#[test]
fn a_proof_resting_on_a_changed_unproved_contract_is_not_kept() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(DELAY, &DELAY.replace("return d; }", "return base - 1; }"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    let row = "~ next_try rests on `delay`'s contract (unknown; its body changed)";
    has(&lines, &format!("  not checked  {row}"), &out);
    assert!(!lines.iter().any(|l| l.contains("kept:")), "{out}");
    let v = exit(&s, &z3);
    let own = |k: &str, f: &str, w: &str| (k.to_string(), f.to_string(), w.to_string());
    assert_eq!(reasons(&v), [own("assumes_changed", "next_try", row)]);
    // Only the call's `requires`, which does not rest on `delay`'s contract, is kept.
    let kept: Vec<&Value> = (v["contracts"]["kept"].as_array().unwrap().iter())
        .map(|k| &k["what"])
        .collect();
    assert_eq!(
        kept,
        ["call to `delay`: requires 1 `base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1`"],
        "{v}"
    );
    let c = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "assumes_changed")
        .unwrap();
    assert_eq!(
        (&c["function"], &c["name"], &c["status"]),
        (&"next_try".into(), &"delay".into(), &"unknown".into())
    );
    // `delay` unchanged and still unproved: what rests on it is kept.
    let s = Sides::new(
        DELAY,
        &DELAY.replace(
            "next_try(1, 10, 3, 0) }\n\n#[test]",
            "next_try(1, 10, 4, 0) }\n\n#[test]",
        ),
    );
    let (code, v) = s.json(&z3);
    assert_eq!(code, 0, "{v}");
    assert!(
        (v["contracts"]["kept"].as_array().unwrap().iter())
            .any(|k| k["function"] == "next_try" && k["what"] == "ensures 1 `result > now`"),
        "{v}"
    );
    // A caller of `next_try` rests on `delay` through it: not kept either.
    let later = format!(
        "{DELAY}\n#[requires(now >= 0 && now <= 1000)]\n#[ensures(result > now)]\nfn later(now: Int) -> Int {{ next_try(1, 10, 3, now) }}\n"
    );
    let s = Sides::new(&later, &later.replace("return d; }", "return base - 1; }"));
    let v = exit(&s, &z3);
    assert_eq!(v["exit"]["code"], 3, "{v}");
    let row = "~ later assumes `next_try`'s contract, which rests on `delay`'s contract (unknown; its body changed)";
    assert!(reasons(&v).contains(&own("assumes_changed", "later", row)), "{v}");
    assert!(
        !(v["contracts"]["kept"].as_array().unwrap().iter()).any(|k| k["what"] == "ensures 1 `result > now`"),
        "{v}"
    );
}

/// RT1b: `delay` (unproved) through a helper `pick`, with no contract or a weak proved one.
fn delay_with(pick: &str) -> String {
    DELAY.replace("return d; }", "return pick(base, d); }").replace(
        "\n#[requires(base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1 && now",
        &format!("\n{pick}\n\n#[requires(base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1 && now"),
    )
}

/// The review's `(kind, function, what)` contracts reasons and whether `f`'s `ensures 1` is kept.
fn changed_case(old: &str, new: &str, z3: &str, f: &str) -> (i64, Vec<(String, String, String)>, bool) {
    let v = exit(&Sides::new(old, new), z3);
    let kept = (v["contracts"]["kept"].as_array().unwrap().iter())
        .any(|k| k["function"] == f && k["what"].as_str().unwrap().starts_with("ensures 1 "));
    (v["exit"]["code"].as_i64().unwrap(), reasons(&v), kept)
}

#[test]
fn a_change_under_an_unproved_contract_is_not_kept() {
    let Some(z3) = z3() else { return };
    let own = |k: &str, f: &str, w: &str| (k.to_string(), f.to_string(), w.to_string());
    let changed = |f: &str, row: &str| own("assumes_changed", f, row);
    // An uncontracted helper `delay` runs.
    let pick = "fn pick(base: Int, d: Int) -> Int { d }";
    let old = delay_with(pick);
    let new = old.replace(pick, "fn pick(base: Int, d: Int) -> Int { base - 1 }");
    let row = "~ next_try rests on `delay`'s contract (unknown; `pick`, which it uses, changed)";
    assert_eq!(
        changed_case(&old, &new, &z3, "next_try"),
        (3, vec![changed("next_try", row)], false)
    );
    // Control: a change nothing under `delay` reaches keeps the proof.
    let new = old.replace(
        "next_try(1, 10, 3, 0) }\n\n#[test]",
        "next_try(1, 10, 4, 0) }\n\n#[test]",
    );
    assert_eq!(changed_case(&old, &new, &z3, "next_try"), (0, vec![], true));
    // A helper whose own weak contract stays proved: `delay`'s is what is not.
    let weak = "#[requires(base >= 1 && base <= 1000000000000 && d >= 1 && d <= 1000000000000)]\n#[ensures(result <= d)]\nfn pick(base: Int, d: Int) -> Int { d }";
    let old = delay_with(weak);
    let new = old.replace("{ d }", "{ d - base }");
    let (code, rs, kept) = changed_case(&old, &new, &z3, "next_try");
    assert_eq!((code, kept), (3, false), "{rs:?}");
    assert!(rs.contains(&changed("next_try", row)), "{rs:?}");
    // A constant `delay` reads.
    let old = format!(
        "const OFFSET: Int = 0;\n{}",
        delay_with(pick).replace("d.min(cap)\n", "d.min(cap) - OFFSET\n")
    );
    let new = old.replace("OFFSET: Int = 0", "OFFSET: Int = 1");
    let row = "~ next_try rests on `delay`'s contract (unknown; `OFFSET`, which it uses, changed)";
    assert_eq!(
        changed_case(&old, &new, &z3, "next_try"),
        (3, vec![changed("next_try", row)], false)
    );
    // A generic callee, assumed as its instance.
    let old = "#[requires(x >= 1)]
#[ensures(result >= 1)]
fn lift<T>(x: Int, t: T) -> Int {
    let mut d = x;
    for i in 1..3 { d = d + 0; }
    d
}

#[requires(now >= 0 && now <= 1000 && x >= 1 && x <= 1000)]
#[ensures(result > now)]
fn later(now: Int, x: Int) -> Int { now + lift(x, true) }

fn main() -> Int { later(0, 1) }

#[test]
fn t() { assert(later(0, 1) > 0, \"x\"); }
";
    let new = old.replace("    d\n}", "    if x > 500 { return 0; }\n    d\n}");
    let row = "~ later rests on `lift<Bool>`'s contract (unknown; its body changed)";
    assert_eq!(
        changed_case(old, &new, &z3, "later"),
        (3, vec![changed("later", row)], false)
    );
    // Control: the generic callee unchanged.
    let new = old.replace("later(0, 1) }\n\n#[test]", "later(0, 2) }\n\n#[test]");
    assert_eq!(changed_case(old, &new, &z3, "later"), (0, vec![], true));
    // A caller added with the callee it rests on changed: both reasons, so a policy allowing
    // `assumes` does not pass it.
    let old = delay_with(pick)
        .replace(
            "fn main() -> Int { next_try(1, 10, 3, 0) }",
            "fn main() -> Int { delay(1, 10, 3) }",
        )
        .replace(
            "assert(next_try(1, 10, 3, 0) > 0, \"later\")",
            "assert(delay(1, 10, 3) > 0, \"x\")",
        );
    let old = old.replace(
        "#[requires(base >= 1 && cap >= base && cap <= 1000000000000 && attempts >= 1 && now >= 0 && now <= 1000000000000000)]\n#[ensures(result > now)]\nfn next_try(base: Int, cap: Int, attempts: Int, now: Int) -> Int { now + delay(base, cap, attempts) }\n",
        "",
    );
    let new = delay_with(pick).replace("return pick(base, d); }", "return base - 1; }");
    let (code, rs, kept) = changed_case(&old, &new, &z3, "next_try");
    assert_eq!((code, kept), (3, false), "{rs:?}");
    let rs: Vec<_> = rs.into_iter().filter(|r| r.0.starts_with("assumes")).collect();
    assert_eq!(
        rs,
        [
            own("assumes", "next_try", "+ next_try assumes `delay`'s contract"),
            changed(
                "next_try",
                "~ next_try rests on `delay`'s contract (unknown; its body changed)"
            )
        ]
    );
}

/// RT2a: `next_try` proved through `delay`'s contract (unknown: `pow`), whose `ensures` calls
/// `usable`, a helper nothing else calls.
const CLAUSE: &str = "const LO: Int = 0;

fn usable(base: Int, d: Int) -> Bool { d >= base + LO }

#[requires(base >= 1 && base <= 1000 && attempts >= 1 && attempts <= 3)]
#[ensures(usable(base, result))]
fn delay(base: Int, attempts: Int) -> Int { base.pow(attempts) }

#[requires(base >= 1 && base <= 1000 && attempts >= 1 && attempts <= 3 && now >= 0 && now <= 1000)]
#[ensures(result >= now)]
fn next_try(base: Int, attempts: Int, now: Int) -> Int { now + delay(base, attempts) - base }

fn main() -> Int { next_try(2, 2, 0) }

#[test]
fn t() { assert(next_try(2, 2, 0) >= 0, \"later\"); }
";

/// RT2a: `jitter` proved through `spread`'s contract (unknown: a loop with no invariant), whose
/// `ensures` calls `window`.
const HELPER: &str = "fn window(n: Int) -> Int { n }

#[requires(n >= 0 && n <= 1000000000000)]
#[ensures(result == window(n))]
fn spread(n: Int) -> Int {
    let mut c = 0;
    for i in 0..n { c = c + 1; }
    c
}

#[requires(n >= 0 && n <= 1000000000000)]
#[ensures(result == window(n))]
fn jitter(n: Int) -> Int { spread(n) }

fn main() -> Int { jitter(3) }

#[test]
fn t() { assert(jitter(3) == 3, \"n\"); }
";

/// RT2a: `cols`'s clause names `pad`, the function whose proof rests on it.
const CIRCULAR: &str = "#[ensures(pad(n) > n)]
fn cols(n: Int) -> Int { n }

#[requires(n >= 1 && n <= 1000)]
#[ensures(result >= 1)]
fn pad(n: Int) -> Int { cols(n) }

fn main() -> Int { pad(1) }
";

#[test]
fn a_change_a_clause_of_an_unproved_contract_reaches_is_not_kept() {
    let Some(z3) = z3() else { return };
    let changed = |f: &str, row: &str| ("assumes_changed".to_string(), f.to_string(), row.to_string());
    let case = |old: &str, new: &str, f: &str| {
        let (code, rs, kept) = changed_case(old, new, &z3, f);
        let rs: Vec<_> = rs.into_iter().filter(|r| r.0 == "assumes_changed").collect();
        (code, rs, kept)
    };
    // A helper only the assumed contract's `ensures` calls.
    let new = CLAUSE.replace("d >= base + LO", "d > base + LO");
    let row = "~ next_try rests on `delay`'s contract (unknown; `usable`, which it uses, changed)";
    assert_eq!(
        case(CLAUSE, &new, "next_try"),
        (3, vec![changed("next_try", row)], false)
    );
    // A constant that helper reads.
    let new = CLAUSE.replace("LO: Int = 0", "LO: Int = 1");
    let row = "~ next_try rests on `delay`'s contract (unknown; `LO`, which it uses, changed)";
    assert_eq!(
        case(CLAUSE, &new, "next_try"),
        (3, vec![changed("next_try", row)], false)
    );
    // Control: nothing under `delay` or its clauses changed.
    let new = CLAUSE.replace("next_try(2, 2, 0) }\n\n#[test]", "next_try(3, 2, 0) }\n\n#[test]");
    assert_eq!(changed_case(CLAUSE, &new, &z3, "next_try"), (0, vec![], true));
    // A helper both contracts' clauses call; the assumed callee's body unchanged.
    let new = HELPER.replace(
        "fn window(n: Int) -> Int { n }",
        "fn window(n: Int) -> Int { if n == 123456789 { n + 1 } else { n } }",
    );
    let row = "~ jitter rests on `spread`'s contract (unknown; `window`, which it uses, changed)";
    assert_eq!(case(HELPER, &new, "jitter"), (3, vec![changed("jitter", row)], false));
    // The same helper with a proved contract of its own: its body still defines the clause.
    let proved = "#[requires(n >= 0)]\n#[ensures(result >= 0)]\nfn window(n: Int) -> Int { n }";
    let old = HELPER.replace("fn window(n: Int) -> Int { n }", proved);
    let new = old.replace("{ n }\n", "{ n + 0 * 1 }\n");
    let (code, rs, kept) = case(&old, &new, "jitter");
    assert_eq!((code, kept), (3, false), "{rs:?}");
    assert!(rs.contains(&changed("jitter", row)), "{rs:?}");
    // The function being proved is what the assumed contract's clause calls.
    let new = CIRCULAR.replace("{ cols(n) }", "{ cols(n) - 1 }");
    let row = "~ pad rests on `cols`'s contract (unknown; `pad`, which it uses, changed)";
    assert_eq!(case(CIRCULAR, &new, "pad"), (3, vec![changed("pad", row)], false));
    // The clause helper shares its name with a struct of another module (L68: not of its own).
    let same = format!("mod shapes;\n\n{}", CLAUSE.replace("usable", "Usable"));
    let new = same.replace("d >= base + LO", "d > base + LO");
    let shapes = ("shapes.kio", "pub struct Usable { x: Int }\n");
    let v = exit(
        &Sides::files(&[("app.kio", &same), shapes], &[("app.kio", &new), shapes]),
        &z3,
    );
    let rs: Vec<_> = reasons(&v).into_iter().filter(|r| r.0 == "assumes_changed").collect();
    let row = "~ next_try rests on `delay`'s contract (unknown; `Usable`, which it uses, changed)";
    assert_eq!(
        (v["exit"]["code"].as_i64().unwrap(), rs),
        (3, vec![changed("next_try", row)])
    );
}

/// RT3a: `width` proved through `grow`'s contract (unknown: it calls a function value), which
/// is passed a `Rule` built by an opaque call: the function in its field is under the assumption.
const RULE: &str = "struct Rule { grow: fn(Int) -> Int }

fn one_more(n: Int) -> Int { n + 1 }

fn rule() -> Rule { Rule { grow: one_more } }

fn two(n: Int) -> Int { n + 2 }

#[ensures(result > n)]
fn grow(r: Rule, n: Int) -> Int { let g = r.grow; g(n) }

#[requires(n >= 0 && n < 1000)]
#[ensures(result > n)]
fn width(n: Int) -> Int { grow(rule(), n) }

fn main() -> Int { width(3) }

#[test]
fn t() { assert(grow(Rule { grow: two }, 5) == 7, \"g\"); }
";

#[test]
fn a_function_value_passed_to_an_unproved_contract_is_under_it() {
    let Some(z3) = z3() else { return };
    let changed = |f: &str, row: &str| ("assumes_changed".to_string(), f.to_string(), row.to_string());
    let case = |old: &str, new: &str, f: &str| {
        let (code, rs, kept) = changed_case(old, new, &z3, f);
        let rs: Vec<_> = rs.into_iter().filter(|r| r.0 == "assumes_changed").collect();
        (code, rs, kept)
    };
    let new = RULE.replace("{ n + 1 }", "{ n }");
    let row = "~ width rests on `grow`'s contract (unknown; `one_more`, which it uses, changed)";
    assert_eq!(case(RULE, &new, "width"), (3, vec![changed("width", row)], false));
    // Control: nothing `width` reaches changed.
    let new = RULE.replace("{ width(3) }", "{ width(4) }");
    assert_eq!(changed_case(RULE, &new, &z3, "width"), (0, vec![], true));
    // The caller is passed the `Rule` itself: the function may come from anywhere, so any
    // change counts.
    let old = RULE
        .replace(
            "fn width(n: Int) -> Int { grow(rule(), n) }",
            "fn width(r: Rule, n: Int) -> Int { grow(r, n) }",
        )
        .replace("{ width(3) }", "{ width(rule(), 3) }");
    let new = old.replace("{ n + 1 }", "{ n }");
    let row = "~ width rests on `grow`'s contract (unknown; `grow` and `width` can be passed a function value: `one_more` changed)";
    assert_eq!(case(&old, &new, "width"), (3, vec![changed("width", row)], false));
    let v = exit(&Sides::new(&old, &new), &z3);
    let c = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "assumes_changed")
        .unwrap();
    assert_eq!(
        (&c["touched"], &c["fn_value"]),
        (&"one_more".into(), &true.into()),
        "{v}"
    );
    // A change only in a test does not count there.
    let new = old.replace("\"g\"); }", "\"grows\"); }");
    assert_eq!(changed_case(&old, &new, &z3, "width"), (0, vec![], true));
}

#[test]
fn a_proof_resting_on_an_unproved_contract_names_it() {
    // RT2a (H4): `rests_on` on a claim proved again or newly proved, for the summary.
    let Some(z3) = z3() else { return };
    let new = HELPER.replace(
        "#[ensures(result == window(n))]\nfn jitter",
        "#[ensures(result == window(n))]\n#[ensures(result >= 0)]\nfn jitter",
    );
    let (_, v) = Sides::new(HELPER, &new).json(&z3);
    let gained = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "gained" && c["function"] == "jitter")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(
        gained["rests_on"],
        serde_json::json!([{"name": "spread", "status": "unknown"}])
    );
    let new = CIRCULAR.replace("{ cols(n) }", "{ cols(n) - 1 }");
    let (_, v) = Sides::new(CIRCULAR, &new).json(&z3);
    let c = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "assumes_changed")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!((&c["name"], &c["touched"]), (&"cols".into(), &"pad".into()));
}

#[test]
fn an_assumption_only_an_unproved_old_obligation_made_is_new() {
    // OLD's `f` assumed `g`'s contract in an obligation it could not prove; NEW's proof rests on
    // it: a new assumption.
    let Some(z3) = z3() else { return };
    let old = "#[ensures(result >= 0)]
fn g(x: Int) -> Int { 1 }
#[ensures(result > 0)]
fn f(x: Int) -> Int { g(x) }
fn main() -> Int { f(1) }
";
    let s = Sides::new(old, &old.replace("#[ensures(result >= 0)]", "#[ensures(result > 0)]"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(&lines, "  not checked  + f assumes `g`'s contract", &out);
}

#[test]
fn a_z3_on_path_that_is_not_the_pinned_build_is_no_solver() {
    let s = Sides::new(OLD, OLD);
    let fake = s.dir.path().join("tmp/z3");
    let script =
        "#!/bin/sh\ncase \"$1\" in --version) echo \"Z3 version 4.15.3 - 64 bit\"; exit 0;; esac\necho unsat\n";
    std::fs::write(&fake, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let lines = section(&out, "Contracts");
    let line = lines
        .iter()
        .find(|l| l.contains("no solver: proofs not run"))
        .expect(&out);
    assert!(
        line.contains(&format!(
            ": {} is not the pinned z3 4.15.3 build (sha256 ",
            fake.display()
        )),
        "{line}"
    );
    assert!(!out.contains("  proved "), "{out}");
}

/// H88: `--json`'s `exit` with the page's code, each reason's `what` a row of the page.
fn exit(s: &Sides, z3: &str) -> Value {
    let (code, page, _) = s.review(&["--solver", z3]);
    let (json_code, v) = s.json(z3);
    assert_eq!((code, &v["exit"]["code"]), (json_code, &code.into()), "{page}");
    for r in v["exit"]["reasons"].as_array().unwrap() {
        let what = r["what"].as_str().unwrap();
        assert!(
            page.lines().any(|l| l.get(15..) == Some(what)),
            "no row {what:?} in\n{page}"
        );
    }
    v
}

/// The Contracts reasons' `(kind, function, what)`.
fn reasons(v: &Value) -> Vec<(String, String, String)> {
    let s = |x: &Value| x.as_str().unwrap().to_string();
    (v["exit"]["reasons"].as_array().unwrap().iter())
        .filter(|r| r["section"] == "contracts")
        .map(|r| (s(&r["kind"]), s(&r["function"]), s(&r["what"])))
        .collect()
}

#[test]
fn h88_proof_reasons() {
    let Some(z3) = z3() else { return };
    let own = |k: &str, f: &str, w: &str| (k.to_string(), f.to_string(), w.to_string());
    // Two lost claims and the caller resting on them, changed and no longer proved: four causes.
    let looped = "fn grow(n: Int) -> Int { let r = n.pow(1); r + 1 }";
    let v = exit(&Sides::new(OLD, &OLD.replace(GROW, looped)), &z3);
    assert_eq!(v["exit"]["code"], 3);
    assert_eq!(v["exit"]["reasons"].as_array().unwrap().len(), 4);
    let lost = "~ grow: ensures 1 `result >= n` no longer proved: unknown: `.pow()`: not encoded yet (powers, shifts, bitwise and checked operations)";
    let weaker = "~ twice assumes `grow`'s contract, now unknown (was proved)";
    assert_eq!(
        reasons(&v),
        [
            own("proof_lost", "grow", lost),
            own(
                "proof_lost",
                "grow",
                &lost.replace("ensures 1 `result >= n`", "no overflow")
            ),
            own("assumes_weaker", "twice", weaker),
            own(
                "assumes_changed",
                "twice",
                "~ twice rests on `grow`'s contract (unknown; its body changed)"
            )
        ]
    );
    let changes: Vec<&Value> = v["contracts"]["proof_changes"].as_array().unwrap().iter().collect();
    assert!(changes.iter().any(|c| c["change"] == "lost" && c["function"] == "grow"));
    assert!(changes
        .iter()
        .any(|c| c["change"] == "assumes_weaker" && c["function"] == "twice"));
    // A new assumption.
    let old = OLD.replace(
        "fn twice(n: Int) -> Int { grow(n) }",
        "fn twice(n: Int) -> Int { n + 1 }",
    );
    let v = exit(&Sides::new(&old, OLD), &z3);
    assert_eq!(v["exit"]["code"], 3);
    assert_eq!(v["exit"]["reasons"].as_array().unwrap().len(), 1);
    assert_eq!(
        reasons(&v),
        [own("assumes", "twice", "+ twice assumes `grow`'s contract")]
    );
    // A refuted obligation: 1, with every other cause listed too.
    let v = exit(
        &Sides::new(OLD, &OLD.replace(GROW, "fn grow(n: Int) -> Int { n - 1 }")),
        &z3,
    );
    assert_eq!(v["exit"]["code"], 1);
    // `t` reaches `grow` and fails too: the Tests section's reason, after the Contracts ones.
    let last = v["exit"]["reasons"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&last["section"], &last["kind"]),
        (&"tests".into(), &"failed".into()),
        "{v}"
    );
    let rs = reasons(&v);
    let refuted: Vec<_> = rs.iter().filter(|r| r.0 == "refuted").collect();
    assert_eq!(refuted.len(), 1, "{rs:?}");
    assert_eq!(refuted[0].1, "grow");
    assert!(
        refuted[0]
            .2
            .starts_with("grow: ensures 1 `result >= n` refuted at new/app.kio:2:1: values n = "),
        "{rs:?}"
    );
    let c = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "refuted")
        .unwrap();
    assert_eq!(c["function"], "grow");
}

/// H92: a contract in each of two modules the root declares, on both sides.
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
    let s = Sides::files(&files, &files);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 1, "{out}");
    has(&lines, "  proved         ensures 1: result > n (z3)", &out);
    has(
        &lines,
        "  refuted        ensures 1: result > n (at new/bad.kio:2:1, below); not checked (reached by no test)",
        &out,
    );
    let at = (lines.iter())
        .position(|l| {
            l.starts_with("  refuted      bad::shrink: ensures 1 `result > n` refuted at new/bad.kio:2:1: values n = ")
        })
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        lines[at + 1].trim_start(),
        "hint: `bad::shrink` breaks this `ensures` on these values: fix the body, or the clause"
    );
    assert_eq!(lines[at + 4].trim_start(), "fn bad_shrink_refuted_ensures_1() {");
    let (_, v) = s.json(&z3);
    let refuted: Vec<&str> = (v["exit"]["reasons"].as_array().unwrap().iter())
        .filter(|r| r["kind"] == "refuted")
        .map(|r| r["function"].as_str().unwrap())
        .collect();
    assert_eq!(refuted, ["bad::shrink"]);
}

/// H93: `g` proved through `inc`'s body, unfolded (`inc` has no contract).
const UNFOLDED: &str = "fn inc(x: Int) -> Int { x + 1 }

#[requires(x < 100)]
#[ensures(result == x + 1)]
fn g(x: Int) -> Int { inc(x) }

fn main() -> Int { g(1) }

#[test]
fn t() { assert(g(3) == 4, \"ok\"); }
";

#[test]
fn an_edit_of_an_unfolded_callee_is_proved_again_never_kept() {
    let Some(z3) = z3() else { return };
    // The same query (a local introduced and returned), but the proof read `inc`'s body.
    let new = UNFOLDED.replace("{ x + 1 }", "{ let y = x + 1; y }");
    let s = Sides::new(UNFOLDED, &new);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
    has(
        &lines,
        "  proved       proved again: g (their obligations changed: ensures 1 `result == x + 1`, no overflow)",
        &out,
    );
    has(&lines, "                     assumes `inc`'s body (unfolded)", &out);
    assert!(!out.contains("kept"), "{out}");
    // An unfolded body is read, not trusted: no new assumption.
    assert!(!out.contains("+ g assumes"), "{out}");
    let (_, v) = s.json(&z3);
    assert_eq!(v["contracts"]["kept"], serde_json::json!([]), "{v}");
    // Unchanged, the same proofs are compared equal: nothing to report for `g`.
    let s = Sides::new(UNFOLDED, UNFOLDED);
    let (code, _, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("~ g") && !out.contains("+ g"), "{out}");
}

#[test]
fn an_unfolded_callee_turned_opaque_is_a_new_assumption() {
    let Some(z3) = z3() else { return };
    // OLD: `g` unfolded (its `+` refuted under `f`); NEW: a loop, so opaque, its result unused.
    let old = "fn g(x: Int) -> Int { x + 1 }

#[ensures(result == x)]
fn f(x: Int) -> Int {
    let y = g(x);
    if y > 0 { x } else { x }
}

fn main() -> Int { f(1) }
";
    let new = old.replace(
        "fn g(x: Int) -> Int { x + 1 }",
        "fn g(x: Int) -> Int {\n    let mut s = x;\n    for i in 0..1 { s = s + 1; }\n    s\n}",
    );
    let s = Sides::new(old, &new);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    has(&lines, "  not checked  + f assumes `g(..)` returns", &out);
}

/// H94 review L4: index, slice and boundary obligations are named by their stop, not "no
/// overflow".
#[test]
fn an_index_obligation_is_named_by_its_stop() {
    let Some(z3) = z3() else { return };
    let old = "#[requires(i >= 0 && i < xs.len())]
#[ensures(result == xs[i])]
fn at(xs: List<Int>, i: Int) -> Int { xs[i] }

fn main() -> Int { at([1], 0) }

#[test]
fn t() { assert(at([1, 2], 1) == 2, \"ok\"); }
";
    let (code, lines, out) = Sides::new(old, old).contracts(&z3);
    assert_eq!(code, 0, "{out}");
    has(
        &lines,
        "  proved         index in bounds: 2 obligations proved (z3)",
        &out,
    );
    assert!(!out.contains("no overflow:"), "{out}");
    let new = old.replace("{ xs[i] }", "{ let r = i.pow(1) - i; xs[i] + r }");
    let (code, lines, out) = Sides::new(old, &new).contracts(&z3);
    assert_eq!(code, 3, "{out}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("  not checked  ~ at: index in bounds no longer proved: ")),
        "{out}"
    );
}

/// H102 (19): an invariant's proof in review. `count`'s `ensures` rests on its loop's invariant.
const COUNT: &str = "#[requires(0 <= n && n <= 100)]
#[ensures(result == n)]
fn count(n: Int) -> Int {
    let mut c = 0;
    #[invariant(c == i)]
    for i in 0..n {
        c += 1;
    }
    c
}

fn main() -> Int { count(3) }

#[test]
fn t() { assert(count(3) == 3, \"ok\"); }
";

#[test]
fn an_invariant_weakened_or_edited_shows_in_review() {
    let Some(z3) = z3() else { return };
    // Weakened: the `ensures` it carried is lost (exit 3), and the invariant is no new assumption.
    let s = Sides::new(COUNT, &COUNT.replace("c == i)]", "c >= 0)]"));
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 3, "{out}");
    assert!(
        (lines.iter()).any(|l| l.starts_with("  not checked  ~ count: ensures 1 `result == n` no longer proved: ")),
        "{out}"
    );
    assert!(!out.contains("count assumes invariant"), "{out}");
    // Edited and still proved: proved again, never kept (the hash holds its text).
    let s = Sides::new(COUNT, &COUNT.replace("c == i)]", "i == c)]"));
    let (_, lines, out) = s.contracts(&z3);
    has(
        &lines,
        "  proved       proved again: count (their obligations changed: ensures 1 `result == n`, invariant 1.1 `i == c` on entry, invariant 1.1 `i == c` preserved, no overflow)",
        &out,
    );
    assert!(!out.contains("kept: count"), "{out}");
    // The invariant's row carries its proof, O5 and O6 proved.
    let s = Sides::new(COUNT, COUNT);
    let (code, lines, out) = s.contracts(&z3);
    assert_eq!(code, 0, "{out}");
    assert!(
        (lines.iter()).any(|l| l == "  proved         invariant 1.1 `c == i` at new/app.kio:5:5 (z3)"),
        "{out}"
    );
}

/// H90: a survivor of each kind, in contracted functions no test pins down. `after_failure`'s
/// `>=` to `>` is killed by proof (the suite lacks the boundary case); `cap`'s are equivalent
/// under its `requires` (`holds`); `count`'s loop has no invariant, `f`'s model needs a `g` the
/// real one is not, and `h`'s refutations fail the original too (`unknown`).
const SURVIVORS: &str = "struct Queue { max_attempts: Int, backoff_ms: Int }
enum State { Dead, Retry }
struct Outcome { state: State, next_ms: Int }

#[requires(q.max_attempts >= 1 && q.max_attempts <= 100 && attempts >= 1 && attempts <= 1000)]
#[requires(now >= 0 && now <= 1000000 && q.backoff_ms >= 0 && q.backoff_ms <= 1000)]
#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]
#[ensures(result.next_ms >= now)]
fn after_failure(q: Queue, attempts: Int, now: Int) -> Outcome {
    let state = if attempts >= q.max_attempts { State::Dead } else { State::Retry };
    Outcome { state: state, next_ms: now + q.backoff_ms }
}

#[requires(n >= 0 && n <= 100)]
#[ensures(result <= 100)]
fn cap(n: Int) -> Int { if n > 1000 { 0 } else { n } }

#[requires(n >= 0 && n <= 10)]
#[ensures(result >= 0)]
fn count(n: Int) -> Int {
    let mut c = 0;
    let mut i = 0;
    while i < n {
        c = c + 1;
        i = i + 1;
    }
    c
}

#[ensures(result >= 0)]
fn g(x: Int) -> Int { 5 }

#[requires(x >= 0 && x <= 10)]
#[ensures(result <= 100)]
fn f(x: Int) -> Int { if x > 50 { 0 } else { g(x) } }

#[requires(x >= 0)]
#[ensures(result >= 0)]
fn h(x: Int) -> Int { if x > 5 { x + 1 } else { x } }

fn main() -> Int { after_failure(Queue { max_attempts: 3, backoff_ms: 10 }, 1, 0).next_ms + cap(3) + count(2) + f(1) + h(1) }

#[test]
fn t() {
    let q = Queue { max_attempts: 3, backoff_ms: 10 };
    assert(after_failure(q, 5, 0).state == State::Dead, \"dead\");
    assert(after_failure(q, 1, 0).state == State::Retry, \"retry\");
    assert(cap(5) == 5, \"cap\");
    assert(count(3) >= 0, \"count\");
    assert(f(3) == 5, \"f\");
    assert(h(1) == 1, \"h\");
}
";

/// The mutant rows of `--json` output `v` with the proof's fields taken out, and how many were
/// killed.
fn without_proofs(v: &Value) -> (Vec<Value>, usize) {
    let mut rows = v["tests"]["mutants"]["rows"].as_array().unwrap().clone();
    let mut killed = 0;
    for r in &mut rows {
        if r["proof"] == "refuted" {
            for k in ["killed_by", "how", "values"] {
                r.as_object_mut().unwrap().remove(k);
            }
            r["killed_by"] = Value::Null;
            r["how"] = Value::Null;
        }
        for k in ["proof", "proof_reason", "proof_rlimit", "proof_ms"] {
            r.as_object_mut().unwrap().remove(k);
        }
        killed += usize::from(!r["killed_by"].is_null());
    }
    (rows, killed)
}

#[test]
fn h90_surviving_mutants_of_contracted_functions_are_proved() {
    let Some(z3) = z3() else { return };
    let s = Sides::new("fn main() -> Int { 0 }\n", SURVIVORS);
    let mutants = ["--mutants", "60"];
    let run = |args: &[&str]| {
        let mut all = vec!["review", "new/app.kio", "--base", "old/app.kio"];
        all.extend(mutants.iter().chain(args));
        let tmp = s.dir.path().join("tmp");
        let out = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(&all)
            .current_dir(s.dir.path())
            .env("TMPDIR", &tmp)
            .env("PATH", &tmp)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (_, out) = run(&["--solver", &z3]);
    let tests = section(&out, "Tests");
    has(
        &tests,
        "  tested       mutants: 6 of 32 killed, 2 by proof (generated at seed 1: 32 drawn of 32 sites, 0 did not check; 8 survivors not listed: a proof settles their clause, see Contracts)",
        &out,
    );
    // RV2: a survivor of a proved clause is counted, not listed; the clauses not proved
    // (`count`'s and `f`'s `ensures`) keep theirs.
    let contracts = section(&out, "Contracts");
    has(
        &contracts,
        "  tested       mutants: contracts: 0 of 4 ensures mutants killed",
        &out,
    );
    has(
        &contracts,
        "  proved       clause mutants: 8 survivors not listed, the clauses are proved",
        &out,
    );
    let listed: Vec<&String> = (tests.iter())
        .filter(|l| l.starts_with("  not checked  survived: ") && l.contains(": ensures "))
        .collect();
    assert_eq!(listed.len(), 4, "{out}");
    assert!(
        listed
            .iter()
            .all(|l| l.contains(": count: ensures 1: ") || l.contains(": f: ensures 1: ")),
        "{out}"
    );
    // Killed by a refutation whose values replay on the mutant and return on the original.
    has(
        &tests,
        "  tested       killed by proof: generated: new/app.kio:10:29: after_failure: `>=` -> `>` in `...let state = if attempts >= q.max_attempts { State:...`: ensures 1 refuted at attempts = 1, now = 0, q.backoff_ms = 0, q.max_attempts = 1",
        &out,
    );
    // A refutation of the mutant whose values the original also stops on kills nothing.
    let after = |row: &str| {
        let at = (tests.iter().position(|l| l.contains(row))).unwrap_or_else(|| panic!("no {row} in\n{out}"));
        tests[at + 2].clone()
    };
    assert_eq!(
        after("h: `5` -> `6`"),
        "                 proof: unknown: no overflow refuted, but the original stops on its values too (Int overflow at new/app.kio:39:34)"
    );
    // Equivalent under the contract: shown, not killed.
    assert_eq!(
        after("cap: `1000` -> `1001`"),
        "                 proof: holds: every obligation proved for the mutant, so the contract does not tell it apart"
    );
    // A loop with no invariant, and a model needing a callee result the callee never returns.
    assert!(
        after("count: `<` -> `<=`")
            .starts_with("                 proof: unknown: no overflow: counterexample did not replay: it needs `c = "),
        "{out}"
    );
    assert_eq!(
        after("f: `50` -> `51`"),
        "                 proof: unknown: ensures 1 `result <= 100`: counterexample did not replay: it needs `g` to return 101, which its contract allows"
    );
    assert!(
        section(&out, "Resources").iter().any(|l| {
            l.starts_with(
            "  measured     mutant proofs: 16 survivors of contracted functions (2 killed, 4 hold, 10 unknown): rlimit "
        )
        }),
        "{out}"
    );
    // `--json`: the same rows as without a solver, killed counts apart by the proof kills only.
    let (code, out) = run(&["--solver", &z3, "--json"]);
    let with: Value = serde_json::from_str(&out).unwrap();
    let (code_without, out) = run(&["--json"]);
    let without: Value = serde_json::from_str(&out).unwrap();
    let m = &with["tests"]["mutants"];
    // RV2: `--json` still counts every clause mutant, listed or not.
    assert_eq!(m["rows"].as_array().unwrap().len(), 32);
    let of_clauses = (m["rows"].as_array().unwrap().iter())
        .filter(|r| !r["clause"].is_null())
        .count();
    assert_eq!(
        (with["contracts"]["mutants"]["total"].as_u64(), of_clauses),
        (Some(14), 14),
        "{out}"
    );
    let row = (m["rows"].as_array().unwrap().iter())
        .find(|r| r["function"] == "after_failure" && r["clause"].is_null())
        .unwrap();
    assert_eq!(row["killed_by"], "proof: after_failure ensures 1");
    assert_eq!(row["how"], "refuted");
    assert_eq!(row["proof"], "refuted");
    assert_eq!(row["values"]["q.max_attempts"], "1");
    assert_eq!(row["values"]["attempts"], "1");
    assert!(row["proof_rlimit"].as_u64().unwrap() > 0);
    let proofs = &m["proofs"];
    assert_eq!(
        (
            &proofs["proved"],
            &proofs["killed"],
            &proofs["holds"],
            &proofs["unknown"]
        ),
        (&16.into(), &2.into(), &4.into(), &10.into())
    );
    assert!(without["tests"]["mutants"].get("proofs").is_none());
    let rows = without["tests"]["mutants"]["rows"].as_array().unwrap();
    assert!(rows
        .iter()
        .all(|r| r.get("proof").is_none() && r.get("values").is_none()));
    let ((a, ka), (b, kb)) = (without_proofs(&with), without_proofs(&without));
    assert_eq!(a, b);
    assert_eq!((ka, kb), (4, 4));
    // The exit's reasons from the Tests section are the same: a generated survivor or a proof
    // kill is none (the contracts' own refutation is the solver's 1).
    let tests_reasons = |v: &Value| -> Vec<Value> {
        (v["exit"]["reasons"].as_array().unwrap().iter())
            .filter(|r| r["section"] == "tests")
            .cloned()
            .collect()
    };
    assert_eq!(tests_reasons(&with), tests_reasons(&without));
    assert_eq!((code, code_without), (1, 3));
}

/// RV3: a refuted row of `proof_changes` carries its span, its values in parameter order and the
/// replay test; `summary` counts it.
#[test]
fn a_refuted_proof_change_has_its_span_ordered_values_and_replay() {
    let Some(z3) = z3() else { return };
    let src = "#[requires(z >= 0 && z <= 100 && a >= 0 && a <= 100)]
#[ensures(result >= z)]
fn f(z: Int, a: Int) -> Int { z + a }

fn main() -> Int { f(3, 1) }

#[test]
fn t() { assert(f(3, 0) >= 3, \"ok\"); }
";
    let s = Sides::new(src, &src.replace("z + a", "z - a"));
    let (code, v) = s.json(&z3);
    assert_eq!(code, 1);
    let ch = (v["contracts"]["proof_changes"].as_array().unwrap().iter())
        .find(|c| c["change"] == "refuted")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(
        ch["span"],
        serde_json::json!({"file": "new/app.kio", "line": 2, "col": 1})
    );
    let names: Vec<&str> = (ch["values_ordered"].as_array().unwrap().iter())
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["z", "a"], "{ch}");
    for x in ch["values_ordered"].as_array().unwrap() {
        assert_eq!(ch["values"][x["name"].as_str().unwrap()], x["value"], "{ch}");
    }
    assert!(
        ch["replay"]
            .as_str()
            .unwrap()
            .starts_with("#[test]\nfn f_refuted_ensures_1() {"),
        "{ch}"
    );
    // The clause's proof has the same list.
    let clause = &v["contracts"]["functions"][0]["clauses"][1]["proof"];
    assert_eq!(clause["values_ordered"], ch["values_ordered"]);
    assert_eq!(v["summary"]["refuted"], 1, "{}", v["summary"]);
}

/// RV3: `summary`'s proof counts are the page's: NEW's obligations by status, the functions
/// with a `kept:` row (each kept claim `listed`), the claims lost; `proof_changes` rows carry
/// NEW's span; `changed[]` names the rewritten callee.
#[test]
fn summary_counts_the_proofs_as_the_page_shows_them() {
    let Some(z3) = z3() else { return };
    let s = Sides::new(OLD, &OLD.replace(GROW, "fn grow(n: Int) -> Int { 1 + n + 0 }"));
    let (code, v) = s.json(&z3);
    assert_eq!(code, 0);
    let sum = &v["summary"];
    // `grow`'s ensures and its 2 overflow obligations, `twice`'s ensures and its call: 5.
    let want = serde_json::json!({"proved": 5, "kept": 1, "lost": 0, "unknown": 0, "refuted": 0, "contradictory": 0});
    for (k, n) in want.as_object().unwrap() {
        assert_eq!(&sum[k], n, "{k}: {sum}");
    }
    let kept = v["contracts"]["kept"].as_array().unwrap();
    assert!(
        kept.iter()
            .filter(|k| k["function"] == "twice")
            .all(|k| k["listed"] == true),
        "{kept:?}"
    );
    for ch in v["contracts"]["proof_changes"].as_array().unwrap() {
        assert_eq!(ch["span"]["file"], "new/app.kio", "{ch}");
    }
    let changed = &v["changed"][0];
    assert_eq!(
        (changed["function"].as_str(), changed["line"].as_u64()),
        (Some("grow"), Some(1))
    );
    assert_eq!(
        (changed["body_changed"].as_bool(), changed["contract_changed"].as_bool()),
        (Some(true), Some(false))
    );
}
