//! H84: the contracts milestone (contracts.md 3.6). libs/jobqueue's `after_failure` proved through
//! `backoff`'s contract, kio-web flow's `retry_at` (tests/fixtures/milestone, beside a copy of
//! libs/jobqueue) proved from `schema::queue`'s and `after_failure`'s contracts; five planted bugs
//! refuted with replayed values and one control `unknown`; two replacements keeping `retry_at`'s
//! obligations byte for byte (`kept` in review). The solver is the pinned z3 `KIO_Z3` names
//! (tools/install-z3.sh): without it these are skipped with a note, and under CI they fail.

use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::Command;

fn z3() -> Option<String> {
    match std::env::var("KIO_Z3") {
        Ok(p) => Some(p),
        Err(_) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI installs z3: KIO_Z3=$(tools/install-z3.sh)"
            );
            let note = "note: KIO_Z3 is not set, so the H84 milestone is not proved (tools/install-z3.sh)\n";
            let _ = std::io::stderr().write_all(note.as_bytes());
            None
        }
    }
}

/// The milestone's files in `dir`: the fixture's flow.kio and schema.kio, libs' jobqueue and
/// sqlmigrate; `plant` replaces its `from` (which must occur once) by `to` in its file.
fn tree(dir: &Path, plant: Option<(&str, &str, &str)>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        ("flow.kio", root.join("tests/fixtures/milestone/flow.kio")),
        ("schema.kio", root.join("tests/fixtures/milestone/schema.kio")),
        ("jobqueue.kio", root.join("../libs/jobqueue/jobqueue.kio")),
        ("sqlmigrate.kio", root.join("../libs/sqlmigrate/sqlmigrate.kio")),
    ];
    std::fs::create_dir_all(dir).unwrap();
    for (name, from) in files {
        let mut src = std::fs::read_to_string(&from).unwrap();
        if let Some((file, a, b)) = plant {
            if file == name {
                assert_eq!(src.matches(a).count(), 1, "{a}");
                src = src.replace(a, b);
            }
        }
        std::fs::write(dir.join(name), src).unwrap();
    }
}

fn kio(cwd: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.is_empty(), "{err}");
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn prove(dir: &Path, root: &str, z3: &str) -> (i32, String) {
    kio(dir, &["check", root, "--prove", "--solver", z3])
}

/// The block under function `f`'s line, and its status lines (the first word of each).
fn block<'a>(out: &'a str, f: &str) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut lines = out.lines().skip_while(|l| !l.starts_with(&format!("{f} ")));
    let mut b = vec![lines.next().unwrap_or_else(|| panic!("no `{f}` in\n{out}"))];
    b.extend(lines.take_while(|l| l.starts_with("  ")));
    let words = b[1..]
        .iter()
        // H102's termination line is no obligation.
        .filter(|l| !l.starts_with("   ") && !l.contains(" not proved to end "))
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    (b, words)
}

/// `after_failure`'s proofs rest on `backoff`'s contract, not wholly proved (ensures 3, W5): the line
/// names it, not plain `proved`. `limits_ok`, in `after_failure`'s `requires`, is unfolded (H93).
const ASSUMES: &str = "                assumes `schema::queue`'s contract (proved), `jobqueue::after_failure`'s contract (proved; rests on `jobqueue::backoff`'s contract: unknown), `jobqueue::limits_ok`'s body (unfolded)";

#[test]
fn retry_at_queue_and_after_failure_are_proved_backoff_is_not() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    tree(t.path(), None);
    let (code, out) = prove(t.path(), "flow.kio", &z3);
    assert_eq!(code, 0, "{out}");
    let (b, words) = block(&out, "retry_at");
    assert_eq!(words, ["proved"; 4], "{out}");
    assert_eq!(b.iter().filter(|l| **l == ASSUMES).count(), 3, "{out}");
    // Each contract the proofs rest on is in a module beside the root, so proved under its own
    // report line (H92), `backoff` too.
    for (f, words) in [
        ("schema::queue", &["proved"][..]),
        ("jobqueue::after_failure", &["proved"; 6][..]),
        ("jobqueue::backoff", BACKOFF),
    ] {
        assert_eq!(block(&out, f).1, words, "{out}");
    }
    assert!(!out.contains("assumed by"), "{out}");
    let (code, j) = {
        let (code, out) = kio(t.path(), &["check", "flow.kio", "--prove", "--solver", &z3, "--json"]);
        (code, serde_json::from_str::<serde_json::Value>(&out).unwrap())
    };
    assert_eq!(code, 0);
    let fs = j["proofs"]["functions"].as_array().unwrap();
    assert_eq!(fs[0]["function"], "retry_at");
    let rests = &fs[0]["obligations"][1]["assumes"][1];
    assert_eq!(rests["name"], "jobqueue::after_failure", "{rests}");
    assert_eq!(
        rests["rests_on"],
        serde_json::json!([{"name": "jobqueue::backoff", "status": "unknown"}])
    );
    // The root's, then each module's in load order; none listed as only assumed.
    let by: Vec<(&str, bool)> = (fs[1..].iter())
        .map(|f| (f["function"].as_str().unwrap(), f["assumed_by"].is_null()))
        .collect();
    assert_eq!(
        by,
        [
            ("jobqueue::parse_state", true),
            ("jobqueue::backoff", true),
            ("jobqueue::after_failure", true),
            ("schema::queue", true)
        ]
    );

    let (code, out) = prove(t.path(), "schema.kio", &z3);
    assert_eq!(code, 0, "{out}");
    assert_eq!(block(&out, "queue").1, ["proved"], "{out}");

    let (code, out) = prove(t.path(), "jobqueue.kio", &z3);
    assert_eq!(code, 0, "{out}");
    assert_eq!(block(&out, "after_failure").1, ["proved"; 6], "{out}");
    let (b, words) = block(&out, "backoff");
    assert_eq!(words, BACKOFF, "{out}");
    assert!(b.iter().any(|l| l.contains(SELF_CALL)), "{out}");
}

/// `backoff`'s obligations (LIB71): its two invariants on entry, its two O2s, the invariants
/// preserved and ensures 1-2 proved; ensures 3 refused (`SELF_CALL`).
const BACKOFF: &[&str] = &[
    "proved", "proved", "proved", "proved", "proved", "proved", "proved", "proved", "unknown",
];

/// `backoff`'s clause refusal (LIB69 added its clause naming `backoff` at `attempts - 1`).
const SELF_CALL: &str = "at jobqueue.kio:119:72: not in fragment: a call to `backoff` in its own clause";

const DEAD_IF: &str = "attempts >= q.max_attempts { State::Dead }";

/// A planted bug: `from` replaced by `to` in `file`, which is then proved as the root; `what` is
/// the obligation of `function` refuted, `values` two of the replayed values it names
/// (contracts.md "Stages 3-4 result" has them all; the model is z3's, so only names are pinned).
struct Plant {
    name: &'static str,
    file: &'static str,
    from: &'static str,
    to: &'static str,
    function: &'static str,
    what: &'static str,
    values: [&'static str; 2],
}

/// contracts.md 3.6 item 4, and the first finding (the bound on `now` dropped).
const PLANTED: [Plant; 5] = [
    Plant {
        name: "B1: `>` for `>=`",
        file: "jobqueue.kio",
        from: DEAD_IF,
        to: "attempts > q.max_attempts { State::Dead }",
        function: "after_failure",
        what: "ensures 2 `(result.state == State::Dead) == (attempts >= q.max_attempts)`",
        values: ["q.max_attempts = ", "attempts = "],
    },
    Plant {
        name: "B4: `|| attempts >= 5`",
        file: "jobqueue.kio",
        from: DEAD_IF,
        to: "attempts >= q.max_attempts || attempts >= 5 { State::Dead }",
        function: "after_failure",
        what: "ensures 2 `(result.state == State::Dead) == (attempts >= q.max_attempts)`",
        values: ["q.max_attempts = ", "attempts = "],
    },
    Plant {
        name: "`retry_at` Some for a dead job",
        file: "flow.kio",
        from: "jobqueue::State::Dead => None,",
        to: "jobqueue::State::Dead => Some(o.next_ms),",
        function: "retry_at",
        what: "ensures 1 `result.is_none() == (attempts >= limit)`",
        values: ["attempts = ", "limit = "],
    },
    Plant {
        name: "`retry_at` passing `attempts - 1`",
        file: "flow.kio",
        from: "attempts, now);",
        to: "attempts - 1, now);",
        function: "retry_at",
        what: "call to `jobqueue::after_failure`: requires 1 `limits_ok(q) && attempts >= 1 && now <= MAX_MS`",
        values: ["attempts = ", "limit = "],
    },
    Plant {
        name: "no bound on `now` (the first finding)",
        file: "jobqueue.kio",
        from: "attempts >= 1 && now <= MAX_MS)]",
        to: "attempts >= 1)]",
        function: "after_failure",
        what: "no overflow in ensures 3",
        values: ["q.max_backoff_ms = ", "now = "],
    },
];

#[test]
fn each_planted_bug_is_refuted_with_replayed_values() {
    let Some(z3) = z3() else { return };
    for p in &PLANTED {
        let (name, what) = (p.name, p.what);
        let t = tempfile::tempdir().unwrap();
        tree(t.path(), Some((p.file, p.from, p.to)));
        let (code, out) = prove(t.path(), p.file, &z3);
        assert_eq!(code, 1, "{name}: {out}");
        let (b, _) = block(&out, p.function);
        let i = b
            .iter()
            .position(|l| l.starts_with(&format!("  refuted       {what} at ")))
            .unwrap_or_else(|| panic!("{name}: no refuted {what}:\n{out}"));
        let v = b[i..].iter().find(|l| l.trim_start().starts_with("values: ")).unwrap();
        assert!(p.values.iter().all(|x| v.contains(x)), "{name}: {v}\n{out}");
        let refuted = out.lines().filter(|l| l.starts_with("  refuted ")).count();
        assert_eq!(refuted, 1, "{name}: {out}");
    }
}

#[test]
fn the_control_without_the_upper_bound_is_unknown_not_refuted() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    let clause = "#[ensures(result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms)]\n";
    tree(t.path(), Some(("jobqueue.kio", clause, "")));
    let (code, out) = prove(t.path(), "flow.kio", &z3);
    assert_eq!(code, 0, "{out}");
    let (b, words) = block(&out, "retry_at");
    assert_eq!(words, ["proved", "proved", "proved", "unknown"], "{out}");
    let l = b.iter().find(|l| l.starts_with("  unknown ")).unwrap();
    assert!(
        l.contains("ensures 2 `match result {")
            && l.contains(": counterexample did not replay: it needs `schema::queue` to return "),
        "{out}"
    );
}

/// `retry_at`'s and `after_failure`'s obligation hashes from `kio check --prove --json`.
fn hashes(dir: &Path, z3: &str) -> (Vec<String>, Vec<String>) {
    let of = |root: &str, f: &str| -> Vec<String> {
        let (_, out) = kio(dir, &["check", root, "--prove", "--solver", z3, "--json"]);
        let v: Value = serde_json::from_str(&out).unwrap();
        let fs = v["proofs"]["functions"].as_array().unwrap();
        let g = fs.iter().find(|g| g["function"] == f).unwrap();
        let os = g["obligations"].as_array().unwrap();
        assert!(os.iter().all(|o| o["status"] == "proved"), "{g}");
        os.iter()
            .map(|o| o["obligation"].as_str().unwrap().to_string())
            .collect()
    };
    (of("flow.kio", "retry_at"), of("jobqueue.kio", "after_failure"))
}

const BACKOFF_BODY: &str = "    for _i in 1..attempts {
        if d > q.max_backoff_ms - d { return q.max_backoff_ms; }
        d = d * 2;
    }
    d.min(q.max_backoff_ms)
";

/// The same loop and invariants (LIB71), without the early return or the `min`: `backoff`'s
/// proofs stay, so nothing is lost.
const BACKOFF_REWRITTEN: &str = "    for _i in 1..attempts {
        d = if d > q.max_backoff_ms - d { q.max_backoff_ms } else { d + d };
    }
    d
";

const AFTER_FAILURE_BODY: &str = "    let state = if attempts >= q.max_attempts { State::Dead } else { State::Retry };
    Outcome { state: state, next_ms: now + backoff(q, attempts) }
";

const AFTER_FAILURE_MATCH: &str = "    let next = now + backoff(q, attempts);
    match attempts < q.max_attempts {
        true => Outcome { state: State::Retry, next_ms: next },
        false => Outcome { state: State::Dead, next_ms: next },
    }
";

#[test]
fn replacements_under_the_same_contract_keep_retry_at() {
    let Some(z3) = z3() else { return };
    let t = tempfile::tempdir().unwrap();
    let old = t.path().join("old");
    tree(&old, None);
    let (retry_at, after_failure) = hashes(&old, &z3);
    // `backoff`'s contract is not proved (unknown), so a change to its body is not kept (RT1b):
    // exit 3, naming each proof that rests on it.
    let cases = [
        (
            BACKOFF_BODY,
            BACKOFF_REWRITTEN,
            true,
            3,
            "  not checked  ~ retry_at assumes `jobqueue::after_failure`'s contract, which rests on `jobqueue::backoff`'s contract (unknown; its body changed)",
        ),
        (
            AFTER_FAILURE_BODY,
            AFTER_FAILURE_MATCH,
            false,
            0,
            "  proved       kept: retry_at (`jobqueue::after_failure`'s body changed, its contract did not)",
        ),
    ];
    for (from, to, same, want, kept) in cases {
        let new = t.path().join("new");
        let _ = std::fs::remove_dir_all(&new);
        tree(&new, Some(("jobqueue.kio", from, to)));
        let (r, a) = hashes(&new, &z3);
        assert_eq!(r, retry_at, "{to}");
        assert_eq!(a == after_failure, same, "{to}");
        let (code, out) = kio(
            t.path(),
            &[
                "review",
                "new/flow.kio",
                "--base",
                "old/flow.kio",
                "--mutants",
                "0",
                "--solver",
                &z3,
            ],
        );
        assert_eq!(code, want, "{out}");
        assert!(out.lines().any(|l| l == kept), "{kept}\n{out}");
        // `after_failure`'s proofs rest on `backoff`'s contract: not proved, tested.
        let rests = "                     assumes `schema::queue`'s contract (proved), `jobqueue::after_failure`'s contract (proved; rests on `jobqueue::backoff`'s contract: unknown, tested), `jobqueue::limits_ok`'s body (unfolded)";
        assert_eq!(out.lines().filter(|l| *l == rests).count(), 2, "{out}");
        assert!(!out.contains("no longer proved") && !out.contains("refuted"), "{out}");
    }
}
