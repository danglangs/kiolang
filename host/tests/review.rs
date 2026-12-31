//! R1a: `kio review NEW --base OLD` puts the authority diff, both sides' tests, resource changes,
//! what kio does not check, and the identity of what was read on one page, each line labelled.
use std::path::Path;
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..`, with `tmp` as the system's temporary directory
/// and no z3 on `PATH`, so no proof runs (host/tests/review_proofs.rs runs them).
fn kio(tmp: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .env("TMPDIR", tmp)
        .env("PATH", tmp)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (code, stdout) = (out.status.code().unwrap(), text(&out.stdout));
    exit_matches(args, code, &stdout);
    (code, stdout, text(&out.stderr))
}

/// H88: a review's `--json` says why it exits, with the process's code; no reason at exit 0.
fn exit_matches(args: &[&str], code: i32, stdout: &str) {
    if args.contains(&"review") && args.contains(&"--json") && code != 2 {
        let v: serde_json::Value = serde_json::from_str(stdout).unwrap();
        assert_eq!(v["exit"]["code"], code, "{stdout}");
        let none = v["exit"]["reasons"].as_array().unwrap().is_empty();
        assert_eq!(none, code == 0, "{stdout}");
    }
}

/// `old/app.kio` and `new/app.kio` in a directory of their own, with its own temporary directory.
struct Sides {
    dir: tempfile::TempDir,
    old: String,
    new: String,
}

impl Sides {
    fn new(old: &str, new: &str) -> Sides {
        let dir = tempfile::tempdir().unwrap();
        for d in ["old", "new", "tmp"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        let old = write(dir.path(), "old/app.kio", old);
        let new = write(dir.path(), "new/app.kio", new);
        Sides { dir, old, new }
    }

    fn review(&self, args: &[&str]) -> (i32, String, String) {
        let mut all = vec!["review", self.new.as_str(), "--base", self.old.as_str()];
        all.extend(args);
        kio(&self.dir.path().join("tmp"), &all)
    }

    /// The lines of section `title`, up to the next title (a line that is not indented).
    fn section(out: &str, title: &str) -> Vec<String> {
        let mut lines = out.lines().skip_while(|l| *l != title);
        assert!(lines.next().is_some(), "no section {title}:\n{out}");
        lines.take_while(|l| l.starts_with(' ')).map(String::from).collect()
    }
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

const OLD: &str = r#"fn count(n: Int) -> Int { let mut i = 0; let mut s = 0; while i < n { s += i; i += 1; } s }

fn main(d: Dir) -> Result<(), IoErr> { let _ = d.read("a.txt")?; Ok(()) }

#[test]
fn counts() { assert_eq(count(1000), 499500); }

#[test]
fn kept() { assert_eq(count(3), 3); }

#[test]
fn gone() { assert_eq(count(0), 0); }

#[test]
fn small(n: Int) { assert(count(n % 10) >= 0, "non-negative"); }
"#;

/// OLD with a `write` on `d`, `gone` removed, `fresh` added and `counts`' loop doubled.
const NEW: &str = r#"fn count(n: Int) -> Int { let mut i = 0; let mut s = 0; while i < n { s += i; i += 1; } s }

fn main(d: Dir) -> Result<(), IoErr> { d.write("b.txt", "x".to_bytes())?; let _ = d.read("a.txt")?; Ok(()) }

#[test]
fn counts() { assert_eq(count(2000), 1999000); }

#[test]
fn kept() { assert_eq(count(3), 3); }

#[test]
fn fresh() { assert_eq(count(2), 1); }

#[test]
fn small(n: Int) { assert(count(n % 10) >= 0, "non-negative"); }
"#;

const DEFAULT_GRANTS: &str = "  tested       grants: defaults (temporary Dir, :memory: stores, fixed clock)";

const SAME_AUTHOR: &str =
    "  not checked  tests and properties were written by the same author as the code unless stated";

#[test]
fn a_change_on_one_page() {
    let s = Sides::new(OLD, NEW);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    // RV8a: the verdict first, its first reason in page order and how many more.
    assert_eq!(
        out.lines().next(),
        Some("REVIEW REQUIRED: ~ d: Dir (+write) and 1 more"),
        "{out}"
    );
    let titles: Vec<&str> = out.lines().skip(1).filter(|l| !l.starts_with(' ')).collect();
    assert_eq!(titles, ["Authority", "Tests", "Resources", "Not checked", "Identity"]);
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  enforced     ~ d: Dir (+write)", "  reaches        write in main"]
    );
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            DEFAULT_GRANTS,
            "  tested       old: 4 passed, 0 failed",
            "  tested       new: 4 passed, 0 failed",
            "  tested       added: fresh",
            "  not checked  removed: gone",
            "  not checked  changed test: counts (its body changed)",
            "  not checked  changed, reached by no test: main",
            "  tested       small: 100 cases compiled; seed 1",
        ]
    );
    // Only `counts` changed; `fresh` is added; the total is over the three tests on both sides.
    let resources = Sides::section(&out, "Resources");
    assert_eq!(resources.len(), 3, "{out}");
    assert!(resources[1].starts_with("  measured     added: fresh: fuel "), "{out}");
    assert!(resources[1].ends_with(" KB"), "{out}");
    assert!(resources[0].starts_with("  measured     counts: fuel "), "{out}");
    // Fuel is deterministic, but its exact count depends on the runtime build.
    assert!(resources[0].contains("%), peak memory "), "{out}");
    assert!(resources[0].contains(" fuel ") && resources[0].contains("(+"), "{out}");
    assert!(
        resources[2].starts_with("  measured     total over 3 tests on both sides: fuel "),
        "{out}"
    );
    assert_eq!(
        Sides::section(&out, "Not checked"),
        [
            "  not checked  d: Dir write: what is written or removed",
            "  not checked  main: d (changed)",
            SAME_AUTHOR
        ]
    );
    let identity = Sides::section(&out, "Identity");
    assert!(identity[0].starts_with("  kio "), "{out}");
    let hash = |text: &str| lang::digest::to_hex(&lang::digest::sha256(text.as_bytes()));
    // H40: what fuel is counted under, so a fuel line is compared only within one model.
    let engine = kio_host::engine_hash();
    assert!(
        engine.len() == 16 && engine.bytes().all(|b| b.is_ascii_hexdigit()),
        "{engine}"
    );
    let w = kio_host::WASMTIME_VERSION;
    assert!(w.starts_with("50."), "{w}");
    assert_eq!(identity[1], format!("  fuel model 1, wasmtime {w}, engine {engine}"));
    assert_eq!(identity[2], format!("  old {} sha256:{}", s.old, hash(OLD)));
    assert_eq!(identity[3], format!("  new {} sha256:{}", s.new, hash(NEW)));
    assert_eq!(identity[4], "  test seed 1");
    for word in ["approved", "safe", "proved"] {
        assert!(!out.contains(word), "{word}: {out}");
    }
}

#[test]
fn no_change() {
    let s = Sides::new(NEW, NEW);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out.lines().next(), Some("OK"), "{out}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  enforced     no change in authority"]
    );
    let resources = Sides::section(&out, "Resources");
    assert_eq!(resources[0], "  measured     no test changed by more than 2%");
    assert!(
        resources[1].starts_with("  measured     total over 4 tests on both sides: "),
        "{out}"
    );
    assert!(resources[1].contains("(+0.00%), largest peak memory"), "{out}");
    assert_eq!(resources.len(), 2);
    let not_checked = Sides::section(&out, "Not checked");
    assert_eq!(not_checked.last().unwrap(), SAME_AUTHOR);
}

/// RV8a: one exit-3 reason is the verdict's whole line; `--json` has no verdict line.
#[test]
fn review_required_with_one_reason() {
    let s = Sides::new(
        OLD,
        &OLD.replace("#[test]\nfn gone() { assert_eq(count(0), 0); }\n", ""),
    );
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(out.lines().next(), Some("REVIEW REQUIRED: removed: gone"), "{out}");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"]["reasons"].as_array().map(Vec::len), Some(1), "{out}");
}

#[test]
fn a_failing_test_in_new() {
    let new = NEW.replace(
        r#"assert(count(n % 10) >= 0, "non-negative")"#,
        r#"assert(n < 5, "small")"#,
    );
    let s = Sides::new(OLD, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 1, "{out}{err}");
    // RV8a: the failing test's row; the exit-3 reasons (authority, a removed test) are not counted.
    assert_eq!(
        out.lines().next(),
        Some("FAILED: test small fails (4 cases compiled; seed 1)"),
        "{out}"
    );
    let tests = Sides::section(&out, "Tests");
    assert_eq!(tests[2], "  tested       new: 3 passed, 1 failed", "{out}");
    let at = tests
        .iter()
        .position(|l| l.starts_with("  error        FAIL small  ("))
        .expect(&out);
    assert_eq!(tests[at + 1], "                 minimal input: n = 5");
    assert!(
        tests[at + 3].ends_with("app.kio:15:20: assertion failed: small"),
        "{out}"
    );
    // R1a3: it stopped at the failing case, so its case count and fuel say nothing.
    assert!(!tests.iter().any(|l| l.contains("removed: small")), "{out}");
    assert!(tests.iter().any(|l| l.starts_with("  error        small: ")), "{out}");
    assert!(!tests.iter().any(|l| l.starts_with("  tested       small: ")), "{out}");
    let resources = Sides::section(&out, "Resources");
    assert_eq!(
        resources[0], "  measured     1 test failed in new; left out of Resources",
        "{out}"
    );
    assert!(!resources.iter().any(|l| l.contains(" small: ")), "{out}");
    assert!(
        resources
            .last()
            .unwrap()
            .starts_with("  measured     total over 2 tests on both sides: "),
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["fewer_cases"], serde_json::json!([]));
    assert_eq!(v["resources"]["failed"], 1);
}

#[test]
fn a_program_that_does_not_check() {
    let s = Sides::new(OLD, "fn main() -> Int { \"x\" }\n");
    let (code, out, _) = s.review(&[]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    assert_eq!(
        authority[0],
        format!("  error        the new program {} does not check", s.new)
    );
    assert!(authority[1].contains("app.kio:1:20: "), "{out}");
    assert_eq!(
        Sides::section(&out, "Tests"),
        ["  error        not run: a program does not check (Authority)"]
    );
}

#[test]
fn requirements_diff() {
    let s = Sides::new(NEW, NEW);
    let root = s.dir.path();
    write(
        root,
        "old/README.md",
        "# app\n\none\ntwo\nthree\n4\n5\n6\n7\n8\n9\nten\n",
    );
    write(
        root,
        "new/README.md",
        "# app\n\none\n2\nthree\n4\n5\n6\n7\n8\n9\nten\neleven\n",
    );
    let (code, out, err) = s.review(&["--requirements", "README.md"]);
    assert_eq!(code, 0, "{out}{err}");
    let dir = root.to_str().unwrap();
    let mut want: Vec<String> = [
        format!("--- {dir}/old/README.md"),
        format!("+++ {dir}/new/README.md"),
        "@@ -1,7 +1,7 @@".into(),
        " # app".into(),
        " ".into(),
        " one".into(),
        "-two".into(),
        "+2".into(),
        " three".into(),
        " 4".into(),
        " 5".into(),
        "@@ -10,3 +10,4 @@".into(),
        " 8".into(),
        " 9".into(),
        " ten".into(),
        "+eleven".into(),
    ]
    .iter()
    .map(|l| format!("               {l}"))
    .collect();
    // The label once, on the line that says what the diff is.
    want.insert(0, "  not checked  what the change claims; kio does not check it".into());
    assert_eq!(Sides::section(&out, "Requirements"), want);
    assert!(out.lines().nth(1) == Some("Requirements"), "{out}");
    // Too large: refused with a hint, before anything runs.
    write(root, "new/README.md", &"x\n".repeat(600_000));
    let (code, out, err) = s.review(&["--requirements", "README.md"]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.contains("1200000 bytes; kio diffs files up to 1 MB"), "{err}");
    assert!(err.contains("hint: name a shorter file"), "{err}");
    let (code, _, err) = s.review(&["--requirements", &format!("{dir}/new/README.md")]);
    assert_eq!(code, 2);
    assert!(err.contains("an absolute path names one file for both sides"), "{err}");
    assert!(
        err.contains("hint: give a path relative to each program's directory"),
        "{err}"
    );
    // R1d5: on neither side, a not-checked line instead of a refusal.
    let (code, out, err) = s.review(&["--requirements", "NOPE.md"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Requirements"),
        ["  not checked  no requirements file (NOPE.md on neither side)"]
    );
}

#[test]
fn json_fields() {
    let s = Sides::new(OLD, NEW);
    write(s.dir.path(), "old/README.md", "a\n");
    write(s.dir.path(), "new/README.md", "b\n");
    let (code, out, err) = s.review(&["--json", "--requirements", "README.md"]);
    assert_eq!(code, 3, "{err}");
    assert_eq!(out.lines().count(), 1, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "authority",
            "changed",
            "contracts",
            "exit",
            "identity",
            "not_checked",
            "requirements",
            "resources",
            "summary",
            "tests"
        ]
    );
    assert_eq!(
        v["requirements"]["diff"].as_array().unwrap()[2..],
        ["@@ -1 +1 @@", "-a", "+b"]
    );
    assert_eq!(v["authority"]["grants"], serde_json::json!(["~ d: Dir (+write)"]));
    assert_eq!(v["authority"]["added"], true);
    assert_eq!(v["tests"]["added"], serde_json::json!(["fresh"]));
    assert_eq!(v["tests"]["removed"], serde_json::json!(["gone"]));
    assert_eq!(v["tests"]["new"]["passed"], 4);
    assert_eq!(v["tests"]["properties"][0]["cases"], 100);
    let rows = v["resources"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "counts");
    assert_eq!(v["resources"]["tests"], 3);
    assert_eq!(v["not_checked"]["methods"][0]["methods"], serde_json::json!(["write"]));
    assert_eq!(v["identity"]["seed"], 1);
    assert_eq!(v["identity"]["new"][0]["path"], s.new.as_str());
    assert_eq!(v["identity"]["fuel_model"], 1);
    assert_eq!(v["identity"]["wasmtime"], kio_host::WASMTIME_VERSION);
    assert_eq!(v["identity"]["engine"], kio_host::engine_hash());
    // Neither side has a contract: no Contracts section, `contracts` null.
    assert_eq!(v["contracts"], serde_json::Value::Null);
}

#[test]
fn grants_bind_to_new_main() {
    let s = Sides::new(NEW, NEW);
    let g = write(s.dir.path(), "g.grants", "--dir e=.\n");
    let t = write(s.dir.path(), "t.grants", "--fuel 100000000\n");
    // `--grants` that does not bind NEW's main is an error: exit 1.
    let (code, out, _) = s.review(&["--grants", &g, "--test-grants", &t]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    assert_eq!(
        authority[1..3],
        [
            format!("  not checked  {g}: outside the program's directory; not compared with the base"),
            format!("  error        --grants {g} does not bind to {}'s main:", s.new)
        ]
    );
    assert!(authority.iter().any(|l| l.contains("hint: ")), "{out}");
    let hash = |b: &[u8]| lang::digest::to_hex(&lang::digest::sha256(b));
    assert!(
        out.contains(&format!("  grants {g} sha256:{}\n", hash(b"--dir e=.\n"))),
        "{out}"
    );
    assert!(
        out.contains(&format!("  test grants {t} sha256:{}\n", hash(b"--fuel 100000000\n"))),
        "{out}"
    );
    // One that binds says so (R1a2). The tests take `--test-grants`.
    let g = write(s.dir.path(), "g.grants", "--dir d=.\n");
    let (code, out, _) = s.review(&["--grants", &g, "--test-grants", &t]);
    // Exit 3: outside the program's directory, not compared (RV7).
    assert_eq!(code, 3, "{out}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  enforced     no change in authority".to_string(),
            format!("  not checked  {g}: outside the program's directory; not compared with the base"),
            format!("  enforced     --grants {g} binds {}'s main: d=.", s.new),
        ]
    );
    assert!(out.contains(&format!("  tested       grants: {t}\n")), "{out}");
}

/// A test that writes to its `Dir`.
const WRITES: &str = r#"fn main(d: Dir) -> Result<(), IoErr> { d.write("x", "main".to_bytes()) }

#[test]
fn writes(d: Dir) -> Result<(), IoErr> { d.write("from_test", "t".to_bytes()) }
"#;

#[test]
fn tests_never_get_mains_grants() {
    let s = Sides::new(WRITES, WRITES);
    let prod = s.dir.path().join("prod");
    std::fs::create_dir(&prod).unwrap();
    let g = write(s.dir.path(), "g.grants", &format!("--dir d={}\n", prod.display()));
    let (code, out, err) = s.review(&["--grants", &g]);
    // Exit 3: outside the program's directory, not compared (RV7).
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(Sides::section(&out, "Tests")[0], DEFAULT_GRANTS);
    assert_eq!(
        std::fs::read_dir(&prod).unwrap().count(),
        0,
        "a test wrote into main's dir"
    );
}

#[test]
fn test_grants_that_carry_writes_are_refused() {
    let s = Sides::new(WRITES, WRITES);
    for (line, ok) in [
        ("--dir d=.", false),
        ("--kv k=store.kv", false),
        ("--db b=app.db", false),
        ("--dir d=.:ro", true),
        ("--kv k=:memory:", true),
    ] {
        let t = write(s.dir.path(), "t.grants", &format!("{line}\n"));
        let (code, out, err) = s.review(&["--test-grants", &t]);
        if ok {
            assert_ne!(code, 2, "{line}: {out}{err}");
            continue;
        }
        assert_eq!((code, out.as_str()), (2, ""), "{line}: {err}");
        assert!(err.contains("would carry OLD's test writes into NEW's"), "{err}");
        assert!(err.contains("hint: grant it `:ro`, use `:memory:`"), "{err}");
    }
}

#[test]
fn a_property_made_an_example_test() {
    let new = NEW.replace(
        r#"fn small(n: Int) { assert(count(n % 10) >= 0, "non-negative"); }"#,
        r#"fn small() { assert(count(3) >= 0, "non-negative"); }"#,
    );
    let s = Sides::new(NEW, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert!(
        tests.contains(&"  not checked  removed: small (now an example test; 100 cases in old)".to_string()),
        "{out}"
    );
}

#[test]
fn tests_that_do_not_run_list_nothing_as_added() {
    let s = Sides::new(OLD, NEW);
    // `kio test` refuses a server flag: neither side's tests run.
    let t = write(s.dir.path(), "t.grants", "--listen 127.0.0.1:8080\n");
    let (code, out, _) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 1, "{out}");
    let tests = Sides::section(&out, "Tests");
    // OLD's not running backs nothing (R1d2); NEW's is the error.
    assert_eq!(tests[1], "  not checked  old: the tests do not run:", "{out}");
    assert!(tests[2].contains("`--listen` is not for kio test"), "{out}");
    assert_eq!(tests[4], "  error        new: the tests do not run:", "{out}");
    assert!(
        !tests.iter().any(|l| l.contains("added:") || l.contains("removed:")),
        "{out}"
    );
    assert_eq!(
        Sides::section(&out, "Resources"),
        [
            "  measured     old: the tests do not run; left out of Resources",
            "  measured     no test ran on both sides"
        ]
    );
}

#[test]
fn a_server_grants_file_binds() {
    let app = "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> { let _ = req.body(); res.send(200, [], [], \"ok\".to_bytes()) }\n";
    let s = Sides::new(app, app);
    let g = write(s.dir.path(), "app.grants", "--listen 127.0.0.1:8080\n--timeout 20\n");
    let t = write(s.dir.path(), "test.grants", "--timeout 20\n");
    let (code, out, err) = s.review(&["--grants", &g, "--test-grants", &t, "--json"]);
    // Exit 3: outside the program's directory, not compared (RV7).
    assert_eq!(code, 3, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["authority"]["grant_errors"], serde_json::json!([]));
}

#[test]
fn a_base_without_tests() {
    let old = "fn main(d: Dir) -> Result<(), IoErr> { let _ = d.read(\"a.txt\")?; Ok(()) }\n";
    let s = Sides::new(old, NEW);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert_eq!(tests[1], "  tested       old: 0 tests");
    assert_eq!(tests[2], "  tested       new: 4 passed, 0 failed");
    assert_eq!(tests[3], "  tested       added: counts");
    // No test on both sides: each added one's numbers, no total.
    let resources = Sides::section(&out, "Resources");
    assert_eq!(resources.len(), 5, "{out}");
    for (line, name) in resources.iter().zip(["counts", "fresh", "kept", "small"]) {
        assert!(
            line.starts_with(&format!("  measured     added: {name}: fuel ")),
            "{out}"
        );
    }
    assert_eq!(resources[4], "  measured     no test ran on both sides");
}

/// R1a2: a function line is the checker's attribution (`reaches`); exit 3 with no grant added
/// names the functions that add.
#[test]
fn a_new_function_with_no_new_grant() {
    let new = NEW.replace("let _ = d.read(\"a.txt\")?;", "let _ = load(d)?;")
        + "\nfn load(d: Dir) -> Result<Bytes, IoErr> { d.read(\"a.txt\") }\n";
    let s = Sides::new(NEW, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  reaches      grants unchanged; new functions reach: load",
            "  reaches      + load: d read",
        ],
        "{out}"
    );
}

/// R1a2: an added test that fails is an `error` on its `added:` line.
#[test]
fn an_added_test_that_fails() {
    let s = Sides::new(OLD, &NEW.replace("count(2), 1", "count(2), 2"));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 1, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert!(tests.contains(&"  error        added: fresh".to_string()), "{out}");
    assert!(
        tests.iter().any(|l| l.starts_with("  error        FAIL fresh")),
        "{out}"
    );
}

/// R1a2: OLD's own failures back nothing: `not checked`, and no exit 1.
#[test]
fn a_base_that_fails_its_own_tests() {
    let s = Sides::new(&NEW.replace("count(2), 1", "count(2), 2"), NEW);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert_eq!(
        tests[1..3],
        [
            "  not checked  old: 3 passed, 1 failed; the base fails its own tests",
            "  tested       new: 4 passed, 0 failed",
        ],
        "{out}"
    );
    assert!(
        tests.contains(&"  not checked  failed in old: fresh".to_string()),
        "{out}"
    );
}

/// R1a2: test grants whose secret cannot be read are one error, before any test runs.
#[test]
fn test_grants_that_cannot_be_applied() {
    let s = Sides::new(OLD, NEW);
    let t = write(s.dir.path(), "t.grants", "--hmac k=env:KIO_R1A2_UNSET\n");
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            format!("  error        --test-grants {t} cannot be applied; no test ran:"),
            "                 --hmac k: `KIO_R1A2_UNSET` is not set".into(),
            "                 hint: export KIO_R1A2_UNSET in the environment that runs kio, or use file:PATH".into(),
        ]
    );
    assert_eq!(
        Sides::section(&out, "Resources"),
        ["  measured     no test ran on both sides"]
    );
    let (_, out, _) = s.review(&["--test-grants", &t, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        v["tests"]["setup_error"].as_str().unwrap().starts_with("--hmac k: "),
        "{v}"
    );
    // T is the change author's: its text reaches the page escaped.
    let t = write(s.dir.path(), "t2.grants", "--hmac k=env:NOPE\u{1b}[2J\r  enforced  x\n");
    let (code, out, _) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 1);
    assert!(!out.contains('\u{1b}') && !out.contains('\r'), "{out:?}");
    assert!(out.contains("NOPE\\u{1b}[2J\\r  enforced"), "{out}");
}

/// A second entry beside the root, sharing its module.
const WORKER: &str = "mod lib;\n\nfn main(d: Dir) -> Result<(), IoErr> { lib::touch(d) }\n";
const LIB: &str = "pub fn touch(d: Dir) -> Result<(), IoErr> { let _ = d.read(\"a\")?; Ok(()) }\n";

/// R1a3: an entry OLD does not have is new: all its authority is `+`, with its grants, Not
/// checked lines and files.
#[test]
fn an_added_entry() {
    let s = Sides::new(NEW, NEW);
    let root = s.dir.path();
    write(root, "new/worker.kio", WORKER);
    write(root, "new/lib.kio", LIB);
    let w = write(root, "w.grants", "--dir d=.:ro\n");
    let (code, out, err) = s.review(&["--entry", "worker.kio", "--entry-grants", &w]);
    assert_eq!(code, 3, "{out}{err}");
    let dir = root.to_str().unwrap();
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  enforced     no change in authority".to_string(),
            "  enforced     worker.kio: + d: Dir (read)".into(),
            "  reaches      worker.kio:   read in lib::touch".into(),
            format!("  not checked  worker.kio: {w}: outside the program's directory; not compared with the base"),
            format!("  enforced     worker.kio: --entry-grants {w} binds {dir}/new/worker.kio's main: d=.:ro"),
        ]
    );
    // Tests stay the root's.
    assert!(out.contains("  tested       new: 4 passed, 0 failed\n"), "{out}");
    let identity = Sides::section(&out, "Identity");
    let hash = |text: &str| lang::digest::to_hex(&lang::digest::sha256(text.as_bytes()));
    for line in [
        format!("  new {dir}/new/lib.kio sha256:{}", hash(LIB)),
        format!("  new {dir}/new/worker.kio sha256:{}", hash(WORKER)),
        format!("  worker.kio: entry grants {w} sha256:{}", hash("--dir d=.:ro\n")),
    ] {
        assert!(identity.contains(&line), "{line}\n{out}");
    }
    // OLD has no file there: absent, and checked to stay so.
    assert!(
        identity.contains(&format!("  old {dir}/old/worker.kio absent")),
        "{out}"
    );
    let (_, out, _) = s.review(&["--entry", "worker.kio", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = &v["authority"]["entries"][0];
    assert_eq!(e["entry"], "worker.kio");
    assert_eq!(e["new_entry"], true);
    assert_eq!(e["grants"], serde_json::json!(["+ d: Dir (read)"]));
    // A grants file that does not bind is an error: exit 1.
    let w = write(root, "w.grants", "--dir e=.\n");
    let (code, out, _) = s.review(&["--entry", "worker.kio", "--entry-grants", &w]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    assert_eq!(
        authority[4],
        format!("  error        worker.kio: --entry-grants {w} does not bind to {dir}/new/worker.kio's main:")
    );
    assert!(authority.iter().any(|l| l.contains("hint: ")), "{out}");
}

/// R1a3: an entry on both sides is diffed like the root, its lines after its name.
#[test]
fn an_entry_gaining_a_grant() {
    let s = Sides::new(NEW, NEW);
    let root = s.dir.path();
    for side in ["old", "new"] {
        write(root, &format!("{side}/lib.kio"), LIB);
    }
    write(root, "old/worker.kio", WORKER);
    let gains = "mod lib;\n\nfn main(d: Dir, h: Http) -> Result<(), IoErr> { let _ = h.get(\"/\"); lib::touch(d) }\n";
    write(root, "new/worker.kio", gains);
    let (code, out, err) = s.review(&["--entry", "./worker.kio"]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  enforced     no change in authority",
            "  enforced     ./worker.kio: + h: Http (get)",
            "  reaches      ./worker.kio:   get in main",
        ]
    );
    assert_eq!(
        Sides::section(&out, "Not checked")[..3],
        [
            "  not checked  d: Dir write: what is written or removed",
            "  not checked  ./worker.kio: h: Http get: the paths, headers and bodies sent",
            "  not checked  ./worker.kio: main: h (changed)",
        ],
        "{out}"
    );
    // The same entry on both sides: no line but "no change".
    write(root, "new/worker.kio", WORKER);
    let (code, out, _) = s.review(&["--entry", "worker.kio"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  enforced     worker.kio: no change in authority\n"),
        "{out}"
    );
    // An entry that does not check is an error: exit 1; the root's tests still run.
    write(root, "new/worker.kio", "fn main() -> Int { \"x\" }\n");
    let (code, out, _) = s.review(&["--entry", "worker.kio"]);
    assert_eq!(code, 1, "{out}");
    let dir = root.to_str().unwrap();
    assert!(
        out.contains(&format!(
            "  error        worker.kio: the new program {dir}/new/worker.kio does not check\n"
        )),
        "{out}"
    );
    assert!(out.contains("  tested       new: 4 passed, 0 failed\n"), "{out}");
}

/// R1a3: `--entry` names the same place on both sides, inside each.
#[test]
fn entry_usage() {
    let s = Sides::new(NEW, NEW);
    write(s.dir.path(), "worker.kio", WORKER);
    let abs = format!("{}/worker.kio", s.dir.path().display());
    for bad in ["../worker.kio", abs.as_str(), "", "a\u{1b}[2J.kio", "x/../worker.kio"] {
        let (code, out, err) = s.review(&["--entry", bad]);
        assert_eq!((code, out.as_str()), (2, ""), "{bad}: {err}");
        assert!(
            err.contains("not a path inside the program's directory"),
            "{bad}: {err}"
        );
        assert!(err.contains("hint: give a relative path without `..`"), "{err}");
        assert!(!err.contains('\u{1b}'), "{err:?}");
    }
    let (code, _, err) = s.review(&["--entry", "nope.kio"]);
    assert_eq!(code, 2);
    assert!(err.contains("new/nope.kio does not exist"), "{err}");
    assert!(err.contains("hint: the path is relative to the directory of"), "{err}");
    let (code, _, err) = s.review(&["--entry-grants", "w.grants"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("hint: `--entry worker.kio --entry-grants worker.grants`"),
        "{err}"
    );
    let (code, _, err) = s.review(&["--entry", "app.kio"]);
    assert_eq!(code, 2);
    assert!(err.contains("given twice, or it is the root"), "{err}");
}

#[test]
fn usage() {
    let s = Sides::new(NEW, NEW);
    let (code, _, err) = kio(s.dir.path(), &["review", &s.new]);
    assert_eq!(code, 2);
    assert!(err.contains("hint: add `--base old.kio`"), "{err}");
    let (code, _, err) = s.review(&["--base", &s.old]);
    assert_eq!(code, 2);
    assert!(err.contains("`--base` is given twice"), "{err}");
    let (code, _, err) = s.review(&["--cases", "2"]);
    assert_eq!(code, 2);
    assert!(err.contains("usage: kio review"), "{err}");
}

/// R1a4: a test on both sides whose text changed is listed; whitespace alone is no change.
#[test]
fn a_changed_test() {
    let new = NEW
        .replace(
            "fn kept() { assert_eq(count(3), 3); }",
            "fn kept()  {\n    assert_eq(count(3),  3);\n}",
        )
        .replace("count(2), 1", "count(2), 1); assert_eq(count(1), 0");
    let s = Sides::new(NEW, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let changed: Vec<&String> = tests.iter().filter(|l| l.contains("changed test:")).collect();
    assert_eq!(
        changed,
        ["  not checked  changed test: fresh (its body changed)"],
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["changed"], serde_json::json!(["fresh"]));
}

/// A program whose helper `save` uses `d`.
const SAVES: &str = r#"fn save(d: Dir) -> Result<(), IoErr> { let _ = d.read("a")?; Ok(()) }

fn shown(r: Dir) -> Result<(), IoErr> { let _ = r.list(".")?; Ok(()) }

fn main(d: Dir, r: Dir) -> Result<(), IoErr> { save(d)?; shown(r) }
"#;

/// R1a4: under a grant line, each gained method and the functions that newly use it; the Not
/// checked line those functions reach is marked when their text changed.
#[test]
fn where_a_gained_method_is_used() {
    let new = SAVES.replace("Ok(()) }\n\nfn shown", "d.write(\"b\", \"x\".to_bytes()) }\n\nfn shown");
    let s = Sides::new(SAVES, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  enforced     ~ d: Dir (+write)", "  reaches        write in save"],
        "{out}"
    );
    assert_eq!(
        Sides::section(&out, "Not checked"),
        [
            "  not checked  d: Dir write: what is written or removed",
            "  not checked  save: d (changed)",
            SAME_AUTHOR
        ]
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let g = &v["authority"]["gained"];
    assert_eq!(g.as_array().unwrap().len(), 1, "{g}");
    let shape = serde_json::json!({"grant": g[0]["grant"], "method": g[0]["method"], "functions": g[0]["functions"]});
    assert_eq!(
        shape,
        serde_json::json!({"grant": "d", "method": "write", "functions": ["save"]})
    );
    // RV3: the parameter and the call in `save`.
    assert_eq!(
        (g[0]["param"]["text"].as_str(), g[0]["param"]["line"].as_u64()),
        (Some("d: Dir"), Some(5))
    );
    assert_eq!(g[0]["use"]["text"], r#"d.write("b", "x".to_bytes())"#);
    assert_eq!(v["not_checked"]["methods"][0]["changed"], serde_json::json!(["save"]));
    // RV6: OLD reaches no `write`: the row is new.
    assert_eq!(v["not_checked"]["methods"][0]["new"], true);
    // `main` changed, `save` did not: the line is unmarked.
    let moved = SAVES.replace("save(d)?; shown(r)", "save(d)?;\n    shown(r)");
    let s = Sides::new(
        &new,
        &moved.replace("Ok(()) }\n\nfn shown", "d.write(\"b\", \"x\".to_bytes()) }\n\nfn shown"),
    );
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Not checked")[0],
        "  not checked  d: Dir write: what is written or removed"
    );
    // RV6: OLD's review gives the same row: not new.
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["not_checked"]["methods"][0]["new"], false, "{out}");
}

/// R1a4: the grants file is part of the change: its flags against the file at the same path
/// beside OLD's program, which Identity hashes.
#[test]
fn the_grants_file_is_part_of_the_change() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    std::fs::create_dir(root.join("new/rejects")).unwrap();
    let old_g = write(root, "old/app.grants", "--dir d=.\n# reports\n--dir r=.:ro\n");
    let g = write(root, "new/app.grants", "--dir d=.\n--dir r=rejects\n");
    let (code, out, err) = s.review(&["--grants", &g]);
    assert_eq!(code, 3, "{out}{err}");
    let authority = Sides::section(&out, "Authority");
    assert_eq!(
        authority[1..],
        [
            "  enforced     app.grants: + --dir r=rejects".to_string(),
            "  enforced     app.grants: - --dir r=.:ro".into(),
            format!("  enforced     --grants {g} binds {}'s main: d=., r=rejects", s.new),
        ],
        "{out}"
    );
    let hash = |b: &str| lang::digest::to_hex(&lang::digest::sha256(b.as_bytes()));
    let line = format!(
        "  old grants {old_g} sha256:{}",
        hash("--dir d=.\n# reports\n--dir r=.:ro\n")
    );
    assert!(Sides::section(&out, "Identity").contains(&line), "{out}");
    let (_, out, _) = s.review(&["--grants", &g, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["authority"]["grants_file"]["diff"],
        serde_json::json!(["+ --dir r=rejects", "- --dir r=.:ro"])
    );
    assert_eq!(v["identity"]["old_grants"]["path"], old_g.as_str());
    // The same flags (comments aside): unchanged.
    write(root, "old/app.grants", "# all\n--dir d=.\n--dir r=rejects\n");
    let (_, out, _) = s.review(&["--grants", &g]);
    assert!(out.contains("  enforced     app.grants: unchanged\n"), "{out}");
    // None beside OLD: a new file.
    std::fs::remove_file(root.join("old/app.grants")).unwrap();
    let (_, out, _) = s.review(&["--grants", &g]);
    assert!(out.contains("  enforced     app.grants: new file\n"), "{out}");
    // Its text reaches the page escaped.
    write(root, "old/app.grants", "--dir d=.\n--dir r=x\u{1b}[2J\n");
    let (_, out, _) = s.review(&["--grants", &g]);
    assert!(
        out.contains("  enforced     app.grants: - --dir r=x\\u{1b}[2J\n"),
        "{out}"
    );
}

/// RV7: a grants file that adds a flag line widens what the program runs with: exit 3, reason
/// `authority` `grants_widened`, the first added line (else the first loosening line removed) as the page
/// prints it. Removing a grant, or changing comments, stays exit 0.
#[test]
fn rv7_a_widened_grants_file_is_exit_3() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    let review = |old: Option<&str>, new: &str| {
        match old {
            Some(old) => _ = write(root, "old/app.grants", old),
            None => _ = std::fs::remove_file(root.join("old/app.grants")),
        }
        let g = write(root, "new/app.grants", new);
        let (code, out, err) = s.review(&["--grants", &g, "--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}{err}"));
        (code, v["exit"]["reasons"].clone())
    };
    let widened = |what: &str| {
        (
            3,
            serde_json::json!([reason("authority", "grants_widened", None, what)]),
        )
    };
    let none = (0, serde_json::json!([]));
    std::fs::create_dir(root.join("new/sub")).unwrap();
    // A `--dir` path widened, and `:ro` dropped.
    let (sub, dot) = ("--dir d=.\n--dir r=sub\n", "--dir d=.\n--dir r=.\n");
    assert_eq!(review(Some(sub), dot), widened("app.grants: + --dir r=."));
    assert_eq!(
        review(Some("--dir d=.\n--dir r=.:ro\n"), dot),
        widened("app.grants: + --dir r=.")
    );
    // Comments and blank lines only: exit 0.
    assert_eq!(review(Some(dot), "# reports\n\n--dir d=.\n\n--dir r=.\n"), none);
    // A grant removed narrows: exit 0. A limit removed lifts it, and one raised is a line added.
    assert_eq!(review(Some("--dir d=.\n--dir r=.\n--dir x=.\n"), dot), none);
    let calls = "--dir d=.\n--dir r=.\n--calls 100\n";
    assert_eq!(review(Some(calls), dot), widened("app.grants: - --calls 100"));
    let more = calls.replace("100", "200");
    assert_eq!(review(Some(calls), &more), widened("app.grants: + --calls 200"));
    // The audit log stops, the version pin goes: both loosen.
    let audit = "--dir d=.\n--dir r=.\n--audit audit.log\n";
    assert_eq!(review(Some(audit), dot), widened("app.grants: - --audit audit.log"));
    let pin = format!("--dir d=.\n--dir r=.\n--kio {}\n", env!("CARGO_PKG_VERSION"));
    let what = format!("app.grants: - --kio {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(review(Some(&pin), dot), widened(&what));
    // A file OLD had none of.
    assert_eq!(review(None, dot), widened("app.grants: new file"));
    // A method added to an `Http` grant; the page's Why names it.
    let s = Sides::new(HTTP_GET, HTTP_GET);
    let root = s.dir.path();
    let host = "--http h=http://127.0.0.1:9\n";
    write(root, "old/app.grants", &format!("{host}--http-methods h=GET\n"));
    let g = write(root, "new/app.grants", &format!("{host}--http-methods h=GET,POST\n"));
    let what = "app.grants: + --http-methods h=GET,POST";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_widened", None, what)]});
    assert_eq!(exit_of(&s, &["--grants", &g])["exit"], want);
    let (_, out, _) = s.review(&["--grants", &g]);
    assert!(out.contains(&format!("  enforced     {what}\n")), "{out}");
}

/// RV7: an entry's grants file is compared the same way, its line after the entry's name.
#[test]
fn rv7_an_entry_grants_file_widened() {
    let s = Sides::new(NEW, NEW);
    let root = s.dir.path();
    for side in ["old", "new"] {
        write(root, &format!("{side}/lib.kio"), LIB);
        write(root, &format!("{side}/worker.kio"), WORKER);
        write(root, &format!("{side}/worker.grants"), "--dir d=.:ro\n");
    }
    let w = root.join("new/worker.grants");
    let w = w.to_str().unwrap();
    let v = exit_of(&s, &["--entry", "worker.kio", "--entry-grants", w]);
    assert_eq!(v["exit"], serde_json::json!({"code": 0, "reasons": []}));
    write(root, "new/worker.grants", "--dir d=.:ro\n--calls 200000\n");
    let v = exit_of(&s, &["--entry", "worker.kio", "--entry-grants", w]);
    let what = "worker.kio: worker.grants: + --calls 200000";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_widened", None, what)]});
    assert_eq!(v["exit"], want);
}

/// RV7: a NEW run grants file that is a symlink, or reached through one, is refused: the review
/// compares the path given, and a link would run another file (outside, or a wider sibling).
#[test]
fn rv7_a_symlinked_grants_file_is_refused() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    std::fs::create_dir(root.join("shared")).unwrap();
    write(root, "shared/wide.grants", "--dir d=/\n--dir r=/\n");
    write(root, "old/app.grants", "--dir d=.:ro\n--dir r=.:ro\n");
    write(root, "new/ops.grants", "--dir d=.\n--dir r=.\n");
    write(root, "old/ops.grants", "--dir d=.\n--dir r=.\n");
    let g = root.join("new/app.grants");
    for target in ["../shared/wide.grants", "ops.grants"] {
        _ = std::fs::remove_file(&g);
        std::os::unix::fs::symlink(target, &g).unwrap();
        let g = g.to_str().unwrap();
        let (code, out, err) = s.review(&["--grants", g]);
        assert_eq!(code, 2, "{target}: {out}{err}");
        let want = format!(
            "--grants {g}: {g} is a symlink; the review compares the file at the path given with the base's\n  hint: "
        );
        assert!(err.contains(&want), "{err}");
    }
    // Reached through a linked directory; an entry's grants file too.
    std::fs::remove_file(&g).unwrap();
    std::os::unix::fs::symlink("../shared", root.join("new/conf")).unwrap();
    let linked = root.join("new/conf/wide.grants");
    let (code, _, err) = s.review(&["--grants", linked.to_str().unwrap()]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("new/conf is a symlink"), "{err}");
    write(root, "new/worker.kio", WORKER);
    write(root, "new/lib.kio", LIB);
    let (code, _, err) = s.review(&["--entry", "worker.kio", "--entry-grants", linked.to_str().unwrap()]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--entry-grants "), "{err}");
}

/// RT1a: an unseen file that is new or changed and grants or runs (a grants file, any kio file, a
/// `kio mcp --tools` manifest, a symlink to a directory) is exit 3 `unreviewed_authority`, naming
/// it; the same files unchanged, or read by the review, are not.
#[test]
fn rt1a_an_unreviewed_program_grants_file_or_manifest_is_exit_3() {
    let s = Sides::new(OLD, OLD);
    let root = s.dir.path();
    let tools = r#"[{"name": "w", "program": "worker.kio", "grants": "worker.grants"}]"#;
    let files = [
        ("worker.kio", WORKER),
        ("lib.kio", LIB),
        ("worker.grants", "--dir d=.:ro\n"),
        ("tools.json", tools),
        ("data.json", r#"{"program": "x"}"#),
    ];
    for (f, text) in files {
        write(root, &format!("old/{f}"), text);
        write(root, &format!("new/{f}"), text);
    }
    let v = exit_of(&s, &[]);
    assert_eq!(v["exit"], serde_json::json!({"code": 0, "reasons": []}));
    let unreviewed = |f: &str, why: &str| {
        let what = format!("{}: {why}", root.join("new").join(f).display());
        serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]})
    };
    let program = "a kio file the review did not read changed; review its program as an `--entry`";
    let grants =
        "a grants file, new or changed, that the review did not read; give it as `--grants` or `--entry-grants`";
    let manifest = "a manifest naming programs and grants, new or changed, that the review did not read; review each program as an `--entry` with the grants it names";
    let changes = [
        (
            "worker.kio",
            WORKER.replace("touch(d)", "touch(d)?; lib::touch(d)"),
            program,
        ),
        ("worker.grants", "--dir d=/\n".into(), grants),
        ("tools.json", tools.replace("worker.grants", "all.grants"), manifest),
    ];
    for (f, text, why) in changes {
        write(root, &format!("new/{f}"), &text);
        assert_eq!(exit_of(&s, &[])["exit"], unreviewed(f, why), "{f}");
        let old = std::fs::read_to_string(root.join("old").join(f)).unwrap();
        write(root, &format!("new/{f}"), &old);
    }
    // New files: `main` split by a comment, and a grants file under any directory.
    write(
        root,
        "new/setup.kio",
        "fn //\nmain(d: Dir) -> Result<(), IoErr> { d.write(\"a\", []) }\n",
    );
    assert_eq!(exit_of(&s, &[])["exit"], unreviewed("setup.kio", program));
    std::fs::remove_file(root.join("new/setup.kio")).unwrap();
    // A module only an unreviewed program uses: no `main` of its own, still that program's code.
    write(root, "new/lib.kio", &LIB.replace("d.read(\"a\")", "d.read(\"b\")"));
    assert_eq!(exit_of(&s, &[])["exit"], unreviewed("lib.kio", program));
    write(root, "new/lib.kio", LIB);
    // A subdirectory's kio.deps repinned (to a dependency of any name): its program's modules.
    std::fs::create_dir(root.join("new/sub")).unwrap();
    std::fs::create_dir(root.join("old/sub")).unwrap();
    for side in ["old", "new"] {
        write(root, &format!("{side}/sub/worker.kio"), WORKER);
        write(root, &format!("{side}/sub/kio.deps"), "lib ../lib.txt sha256:00\n");
        write(root, &format!("{side}/lib.txt"), LIB);
    }
    write(root, "new/lib.txt", &LIB.replace("d.read(\"a\")", "d.read(\"b\")"));
    write(root, "new/sub/kio.deps", "lib ../lib.txt sha256:11\n");
    let deps = "a kio.deps, new or changed, that the review did not read (it pins a program's modules); review its program as an `--entry`";
    assert_eq!(exit_of(&s, &[])["exit"], unreviewed("sub/kio.deps", deps));
    std::fs::remove_dir_all(root.join("new/sub")).unwrap();
    std::fs::remove_dir_all(root.join("old/sub")).unwrap();
    write(root, "new/lib.txt", LIB);
    // A symlink to a directory is one unseen entry the walk does not follow: what is behind it
    // could be anything.
    std::fs::create_dir_all(root.join("elsewhere/jobs")).unwrap();
    write(root, "elsewhere/jobs/worker.grants", "--dir d=/\n");
    std::os::unix::fs::symlink(root.join("elsewhere/jobs"), root.join("new/jobs")).unwrap();
    let link = "a symlink, new or changed, to a directory or to nothing here, that the review does not follow; commit the files themselves";
    assert_eq!(exit_of(&s, &[])["exit"], unreviewed("jobs", link));
    std::fs::remove_file(root.join("new/jobs")).unwrap();
    std::fs::create_dir(root.join("new/conf")).unwrap();
    write(root, "new/conf/prod.grants", "--dir d=/\n");
    assert_eq!(exit_of(&s, &[])["exit"], unreviewed("conf/prod.grants", grants));
    std::fs::remove_file(root.join("new/conf/prod.grants")).unwrap();
    // Not authority: JSON naming no program and grants, any other file.
    write(
        root,
        "new/data.json",
        r#"{"program": "y", "nested": [{"grants": "g"}]}"#,
    );
    write(root, "new/README.md", "new\n");
    assert_eq!(exit_of(&s, &[])["exit"]["code"], 0);
    // Read by the review: the same changes as an entry with its grants are compared there.
    write(root, "new/worker.grants", "--dir d=other:ro\n");
    let w = root.join("new/worker.grants");
    let v = exit_of(&s, &["--entry", "worker.kio", "--entry-grants", w.to_str().unwrap()]);
    let kinds: Vec<_> = (v["exit"]["reasons"].as_array().unwrap().iter())
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["grants_widened"], "{v}");
}

/// RT1a: past the unseen listing's cap the rest is not classified, so the review fails closed:
/// exit 3 `unreviewed_authority`, the same files on both sides included.
#[test]
fn rt1a_an_unseen_listing_cut_at_the_cap_is_exit_3() {
    let s = Sides::new(OLD, OLD);
    let root = s.dir.path();
    for side in ["old", "new"] {
        std::fs::create_dir(root.join(side).join("data")).unwrap();
        for i in 0..1001 {
            write(root, &format!("{side}/data/{i}.txt"), "x\n");
        }
    }
    let v = exit_of(&s, &[]);
    assert_eq!(v["identity"]["unseen_complete"], false);
    let what = "new unseen: the listing stopped at 1000 files, so a grants file or program the review did not read cannot be ruled out; keep fewer files under the program's directory, or review a smaller directory";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, what)]});
    assert_eq!(v["exit"], want);
}

/// RT1a: a path grant (a `--dir`, `--log`, `file:` key, `--audit`) that is, or is reached
/// through, a symlink inside the checkout (the directory above holding `.git`, else NEW's) is
/// refused, exit 2, as a symlinked grants file is; a link NEW's own path passes through is not.
#[test]
fn rt1a_a_grant_path_through_a_symlink_is_refused() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    std::fs::create_dir_all(root.join("elsewhere/sub")).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere"), root.join("new/out")).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere"), root.join("link")).unwrap();
    let at = |p: &str| root.join(p).display().to_string();
    let g = write(root, "new/app.grants", "");
    let cases = [
        (
            format!("--dir d={}\n--dir r={}:ro\n", at("new/out"), at("new")),
            "--dir d",
            "new/out",
        ),
        (
            format!("--dir d={}:ro\n--dir r={}\n", at("new"), at("new/out/sub")),
            "--dir r",
            "new/out",
        ),
        (
            format!(
                "--dir d={}\n--dir r={}\n--audit {}\n",
                at("new"),
                at("new"),
                at("new/out/a.log")
            ),
            "--audit",
            "new/out",
        ),
    ];
    for (text, grant, link) in cases {
        write(root, "new/app.grants", &text);
        let (code, out, err) = s.review(&["--grants", &g]);
        assert_eq!(code, 2, "{text}: {out}{err}");
        let want = format!(
            "--grants {g}: `{grant}` names {}, a symlink inside the checkout; the review compares the grant's text, and the run would reach where the link points\n  hint: grant the directory or file itself, not a link to it",
            at(link)
        );
        assert!(err.contains(&want), "{err}");
    }
    // A flag after the file, and an entry's grants file.
    write(root, "new/app.grants", &format!("--dir r={}\n", at("new")));
    let d = format!("d={}", at("new/out"));
    let (code, _, err) = s.review(&["--grants", &g, "--dir", &d]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("`--dir d` names"), "{err}");
    write(root, "new/worker.kio", WORKER);
    write(root, "new/lib.kio", LIB);
    let w = write(root, "new/worker.grants", &format!("--dir d={}/x\n", at("new/out")));
    let (code, _, err) = s.review(&["--entry", "worker.kio", "--entry-grants", &w]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains(&format!("--entry-grants {w}: `--dir d` names")), "{err}");
    // A key file and a log file through the link; a header named like a source is parsed as the
    // host parses it (`Header:SOURCE`).
    for line in [
        "--secret k=file:{}/key",
        "--log l={}/run.log:json",
        "--http-header h=X-Profile:file:{}/tok",
    ] {
        let line = line.replace("{}", &at("new/out"));
        write(
            root,
            "new/app.grants",
            &format!("--dir d={}\n--dir r={}\n{line}\n", at("new"), at("new")),
        );
        let (code, _, err) = s.review(&["--grants", &g]);
        assert_eq!(code, 2, "{line}: {err}");
        assert!(err.contains("a symlink inside the checkout"), "{err}");
    }
    // A sibling link of NEW's directory: with no `.git` above, no checkout bounds the change, so
    // it is refused; outside a checkout (`new/.git`) it is the operator's; and a nested `.git`
    // does not lower the checkout (`.git` at the root too).
    write(
        root,
        "new/app.grants",
        &format!("--dir d={}\n--dir r={}:ro\n", at("link/sub"), at("link")),
    );
    let refused = |s: &Sides| {
        let (code, _, err) = s.review(&["--grants", &g]);
        assert_eq!(code, 2, "{err}");
        let want = format!("`--dir d` names {}, a symlink", at("link"));
        assert!(err.contains(&want), "{err}");
    };
    refused(&s);
    std::fs::create_dir(root.join("new/.git")).unwrap();
    let (code, out, err) = s.review(&["--grants", &g]);
    assert_ne!(code, 2, "{out}{err}");
    std::fs::create_dir(root.join(".git")).unwrap();
    refused(&s);
    // A link NEW's own path passes through is not refused.
    std::os::unix::fs::symlink(root.join("new"), root.join("alias")).unwrap();
    write(
        root,
        "new/app.grants",
        &format!("--dir d={}\n--dir r={}:ro\n", at("alias"), at("alias")),
    );
    let alias = root.join("alias/app.kio");
    let args = [
        "review",
        alias.to_str().unwrap(),
        "--base",
        s.old.as_str(),
        "--grants",
        g.as_str(),
    ];
    let (code, out, err) = kio(&root.join("tmp"), &args);
    assert_ne!(code, 2, "{out}{err}");
}

/// RV7: a run grants file outside the program's directory is not compared, so it is an exit-3
/// reason (a policy may allow `authority.grants_not_compared`).
#[test]
fn rv7_a_grants_file_not_compared_is_exit_3() {
    let s = Sides::new(SAVES, SAVES);
    let g = write(s.dir.path(), "app.grants", "--dir d=.\n--dir r=.\n");
    let what = format!("{g}: outside the program's directory; not compared with the base");
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_not_compared", None, &what)]});
    assert_eq!(exit_of(&s, &["--grants", &g])["exit"], want);
}

/// RV7: on a non-loopback `--listen`, the last `--host` removed turns the `Host` check off, so a
/// removed `--host` widens.
#[test]
fn rv7_a_removed_host_widens() {
    let app = "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> { let _ = req.body(); res.send(200, [], [], \"ok\".to_bytes()) }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    write(root, "old/app.grants", "--listen 0.0.0.0:8080\n--host app.example\n");
    let g = write(root, "new/app.grants", "--listen 0.0.0.0:8080\n");
    let what = "app.grants: - --host app.example";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_widened", None, what)]});
    assert_eq!(exit_of(&s, &["--grants", &g])["exit"], want);
}

const HTTP_GET: &str = "fn main(h: Http) -> Result<(), IoErr> { let _ = h.get(\"/\"); Ok(()) }\n";

/// R1a4: every test that failed in NEW is counted, an added one and a property included.
#[test]
fn every_failed_test_is_counted() {
    let new = NEW
        .replace(
            r#"assert(count(n % 10) >= 0, "non-negative")"#,
            r#"assert(n < 5, "small")"#,
        )
        .replace("count(2), 1", "count(2), 2");
    let s = Sides::new(OLD, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Resources")[0],
        "  measured     2 tests failed in new; left out of Resources",
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["resources"]["failed"], 2);
}

/// Review: OLD's tree may be anyone's. A grants file beside OLD's program that is a symlink, a
/// device, a FIFO, a hard link or under a symlinked directory is not read: one line says so, and
/// neither the page nor `--json` shows a hash or a line of what it points at.
#[test]
fn an_old_grants_file_that_is_not_a_regular_file_inside_its_directory() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    let secret = write(root, "secret", "--dir d=/etc\n");
    let hash = lang::digest::to_hex(&lang::digest::sha256(b"--dir d=/etc\n"));
    let g = write(root, "new/app.grants", "--dir d=.\n--dir r=.\n");
    let why = "app.grants: the base's app.grants is not a regular file inside its directory; not compared";
    let check = |what: &str| {
        let (code, out, err) = s.review(&["--grants", &g]);
        // Exit 3: not compared (RV7).
        assert_eq!(code, 3, "{what}: {out}{err}");
        assert_eq!(
            Sides::section(&out, "Authority")[1],
            format!("  not checked  {why}"),
            "{what}: {out}"
        );
        let (_, json, _) = s.review(&["--grants", &g, "--json"]);
        for text in [&out, &json] {
            assert!(!text.contains(&hash) && !text.contains("/etc"), "{what}: {text}");
        }
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["identity"]["old_grants"], serde_json::Value::Null);
        assert_eq!(
            v["authority"]["grants_file"]["not_compared"].as_str(),
            why.strip_prefix("app.grants: ")
        );
    };
    let old_g = root.join("old/app.grants");
    std::os::unix::fs::symlink(&secret, &old_g).unwrap();
    check("symlink");
    std::fs::remove_file(&old_g).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &old_g).unwrap();
    check("device");
    std::fs::remove_file(&old_g).unwrap();
    assert!(Command::new("mkfifo").arg(&old_g).status().unwrap().success());
    check("fifo");
    std::fs::remove_file(&old_g).unwrap();
    // A hard link could be to any file on the same filesystem.
    std::fs::hard_link(&secret, &old_g).unwrap();
    check("hard link");
    std::fs::remove_file(&old_g).unwrap();
    // A directory on the way that is a symlink out of OLD's tree.
    std::fs::create_dir(root.join("new/conf")).unwrap();
    let g = write(root, "new/conf/app.grants", "--dir d=.\n--dir r=.\n");
    std::fs::create_dir(root.join("elsewhere")).unwrap();
    write(root, "elsewhere/app.grants", "--dir d=/etc\n");
    std::os::unix::fs::symlink(root.join("elsewhere"), root.join("old/conf")).unwrap();
    let (code, out, err) = s.review(&["--grants", &g]);
    assert_eq!(code, 3, "{out}{err}");
    let line = "  not checked  conf/app.grants: the base's conf/app.grants is not a regular file inside its directory; not compared\n";
    assert!(out.contains(line), "{out}");
    assert!(!out.contains(&hash) && !out.contains("/etc"), "{out}");
}

/// Review: OLD's grants file is read up to 1 MiB, as NEW's is (RV7: padding OLD in one change
/// cannot hide a widening in the next); one over it is not compared, exit 3. A NEW one over 1 MiB,
/// or one that is not a regular file, is refused, as `kio run --grants` refuses one over 1 MiB.
#[test]
fn grants_files_have_a_size_cap() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    let g = write(root, "new/app.grants", "--dir d=.\n--dir r=.\n");
    // Padded past 64 KiB, then widened: compared.
    write(
        root,
        "old/app.grants",
        &format!("--dir d=.\n--dir r=.:ro\n{}", "#\n".repeat(40_000)),
    );
    let v = exit_of(&s, &["--grants", &g]);
    let what = "app.grants: + --dir r=.";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_widened", None, what)]});
    assert_eq!(v["exit"], want);
    write(root, "old/app.grants", &format!("--dir d=.\n{}", "#\n".repeat(600_000)));
    let (code, out, err) = s.review(&["--grants", &g]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority")[1],
        "  not checked  app.grants: the base's app.grants is over 1 MiB; not compared"
    );
    let what = "app.grants: the base's app.grants is over 1 MiB; not compared";
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "grants_not_compared", None, what)]});
    assert_eq!(exit_of(&s, &["--grants", &g])["exit"], want);
    assert!(!out.contains("old grants"), "{out}");
    let big = write(root, "new/big.grants", &format!("--dir d=.\n{}", "#\n".repeat(600_000)));
    let (code, _, err) = s.review(&["--grants", &big]);
    assert_eq!(code, 2);
    assert!(err.contains(&format!("--grants {big}: over 1 MiB\n  hint: ")), "{err}");
    let (code, _, err) = s.review(&["--test-grants", "/dev/zero"]);
    assert_eq!(code, 2);
    assert!(err.contains("--test-grants /dev/zero: not a regular file"), "{err}");
    let (code, _, err) = kio(&root.join("tmp"), &["run", &s.new, "--grants", &big]);
    assert_eq!(code, 2);
    assert!(err.contains(&format!("--grants {big}: over 1 MiB\n  hint: ")), "{err}");
}

/// Review: when OLD's program sits in NEW's directory, the grants file beside it is NEW's own:
/// not compared, never `unchanged`.
#[test]
fn a_base_in_the_same_directory() {
    let s = Sides::new(SAVES, SAVES);
    let root = s.dir.path();
    let old = write(root, "new/app.old.kio", SAVES);
    let g = write(root, "new/app.grants", "--dir d=.\n--dir r=.\n");
    let tmp = root.join("tmp");
    let (code, out, err) = kio(&tmp, &["review", &s.new, "--base", &old, "--grants", &g]);
    // Exit 3: not compared (RV7).
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority")[1],
        "  not checked  app.grants: the base shares this directory; not compared"
    );
}

/// Review: a test whose own text is unchanged but that reaches a changed function is changed;
/// whitespace inside a string literal is a change, outside one and in comments it is not.
#[test]
fn a_test_reaching_a_changed_function() {
    let new = OLD
        .replace("s += i; i += 1;", "s += i;\n    // step\n    i += 1;")
        .replace("fn main(d: Dir)", "fn main(d: Dir)  ");
    let s = Sides::new(OLD, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!out.contains("changed:") && !out.contains("changed test:"), "{out}");
    let new = OLD
        .replace("s += i; i += 1;", "s += i + 0; i += 1;")
        .replace("\"non-negative\"", "\"non- negative\"");
    let s = Sides::new(OLD, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let changed: Vec<String> = (Sides::section(&out, "Tests").into_iter())
        .filter(|l| l.contains("changed test:"))
        .collect();
    assert_eq!(
        changed,
        [
            "  not checked  changed test: counts (reaches changed count)",
            "  not checked  changed test: gone (reaches changed count)",
            "  not checked  changed test: kept (reaches changed count)",
            "  not checked  changed test: small (its body changed; reaches changed count)",
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["changed"],
        serde_json::json!(["counts", "gone", "kept", "small"])
    );
}

/// A program whose writer takes its path from `target`.
const TARGETS: &str = r#"fn target() -> Str { "out.txt" }

fn save(d: Dir) -> Result<(), IoErr> { d.write(target(), "x".to_bytes()) }

fn main(d: Dir) -> Result<(), IoErr> { save(d) }
"#;

/// Review: the Not checked line of a method is marked when a function using it reaches a changed
/// function, though its own text is unchanged.
#[test]
fn a_changed_path_function_marks_the_writer() {
    let s = Sides::new(TARGETS, &TARGETS.replace("\"out.txt\"", "\"../out.txt\""));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Not checked")[..2],
        [
            "  not checked  d: Dir write: what is written or removed",
            "  not checked  target: d (changed)",
        ],
        "{out}"
    );
}

/// Review: with two grants of one type, a function is listed under the grant passed to it only.
#[test]
fn two_grants_of_one_type() {
    let old = r#"fn wa(a: Dir) -> Result<(), IoErr> { let _ = a.read("x")?; Ok(()) }

fn wb(b: Dir) -> Result<(), IoErr> { b.write("y", "y".to_bytes()) }

fn main(a: Dir, b: Dir) -> Result<(), IoErr> { wa(a)?; wb(b) }
"#;
    let new = old.replace("let _ = a.read(\"x\")?; Ok(())", "a.write(\"x\", \"x\".to_bytes())");
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  enforced     ~ a: Dir (+write -read)", "  reaches        write in wa"],
        "{out}"
    );
    assert_eq!(
        Sides::section(&out, "Not checked")[..3],
        [
            "  not checked  a: Dir write: what is written or removed",
            "  not checked  b: Dir write: what is written or removed",
            "  not checked  wa: a (changed)",
        ],
        "{out}"
    );
}

/// Review: an error's file name reaches the page escaped.
#[test]
fn an_error_path_is_escaped() {
    let s = Sides::new(SAVES, SAVES);
    let dir = s.dir.path().join("n\u{202e}ew");
    std::fs::create_dir(&dir).unwrap();
    let new = write(&dir, "app.kio", "fn main() -> Int { nope }\n");
    let (code, out, err) = kio(&s.dir.path().join("tmp"), &["review", &new, "--base", &s.old]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(!out.contains('\u{202e}'), "{out}");
    assert!(out.contains("n\\u{202e}ew/app.kio:1:"), "{out}");
}

/// R1a5: a changed function no test of the root's reaches is named, per program. An entry's
/// function counts as reached when the root's tests reach one of its key with the same tokens.
#[test]
fn a_changed_function_no_test_reaches() {
    let touches = format!("{NEW}\nmod lib;\n\n#[test]\nfn touches(d: Dir) {{ let _ = lib::touch(d); }}\n");
    let s = Sides::new(&touches, &touches);
    let root = s.dir.path();
    for side in ["old", "new"] {
        write(root, &format!("{side}/lib.kio"), LIB);
    }
    write(root, "new/worker.kio", WORKER);
    std::fs::create_dir(root.join("new/sub")).unwrap();
    write(root, "new/sub/worker.kio", WORKER);
    write(root, "new/sub/lib.kio", &LIB.replace("\"a\"", "\"b\""));
    let entries = ["--entry", "worker.kio", "--entry", "sub/worker.kio"];
    let (code, out, err) = s.review(&entries);
    assert_eq!(code, 3, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let unreached: Vec<&String> = tests.iter().filter(|l| l.contains("reached by no test")).collect();
    assert_eq!(
        unreached,
        [
            "  not checked  changed, reached by no test: worker.kio: main",
            "  not checked  changed, reached by no test: sub/worker.kio: lib::touch, main",
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&[&entries[..], &["--json"]].concat());
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["unreached_changed"],
        serde_json::json!([
            {"entry": "worker.kio", "function": "worker.kio: main"},
            {"entry": "sub/worker.kio", "function": "sub/worker.kio: lib::touch"},
            {"entry": "sub/worker.kio", "function": "sub/worker.kio: main"},
        ])
    );
    // The root's changed `main` (no test calls it): no prefix.
    let s = Sides::new(OLD, NEW);
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["unreached_changed"],
        serde_json::json!([{"entry": null, "function": "main"}])
    );
}

/// R1a5: a dependency added or changed exits 3, its code not being on the page (#280); one
/// removed does not.
#[test]
fn a_changed_dependency_exits_3() {
    let app = "mod web;\n\nfn main(d: Dir) -> Result<Int, IoErr> { web::look(d) }\n";
    let v1 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len()) }\n";
    let v2 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len() + 1) }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let sha = |t: &str| lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()));
    let pin = |lib: &str| format!("web lib/web.kio sha256:{}\n", sha(lib));
    for (side, lib) in [("old", v1), ("new", v2)] {
        std::fs::create_dir(root.join(side).join("lib")).unwrap();
        write(root, &format!("{side}/lib/web.kio"), lib);
        write(root, &format!("{side}/kio.deps"), &pin(lib));
    }
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  enforced     no change in authority"]
    );
    let line = format!(
        "  not checked  dependency web changed (sha256:{}.. -> sha256:{}..): its code is not shown; its authority is above",
        &sha(v1)[..12],
        &sha(v2)[..12]
    );
    assert!(Sides::section(&out, "Not checked").contains(&line), "{out}");
    // Added: OLD has the same file as a module of its own.
    std::fs::remove_file(root.join("old/kio.deps")).unwrap();
    write(root, "old/web.kio", v2);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert!(
        out.contains(&format!("dependency web added (sha256:{}..)", &sha(v2)[..12])),
        "{out}"
    );
    // Removed: NEW has it as a module of its own, OLD as a dependency.
    std::fs::remove_file(root.join("new/kio.deps")).unwrap();
    write(root, "new/web.kio", v2);
    std::fs::remove_file(root.join("old/web.kio")).unwrap();
    write(root, "old/lib/web.kio", v2);
    write(root, "old/kio.deps", &pin(v2));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("  not checked  dependency web removed ("), "{out}");
}

/// R1a5: the binds line lists what the grants file bound, each part escaped and, when it holds a
/// separator, quoted; a secret by its source only.
#[test]
fn the_binds_line_lists_what_it_bound() {
    let app = r#"fn main(db: Db, hook: Http, key: Hmac, tok: Secret, d: Dir, r: Dir) -> Result<(), Str> {
  let _ = hook.send("POST", "/", [], "x".to_bytes(), 1000);
  let _ = db.query("SELECT 1", []);
  let _ = key.verify("x".to_bytes(), "y".to_bytes());
  let _ = tok.matches("x");
  let _ = d.read("a");
  let _ = r.read("a");
  Ok(())
}
"#;
    let s = Sides::new(app, app);
    let grants = "--db db=var/inv.db:ro\n--http hook=http://127.0.0.1:9099\n--http-methods hook=POST\n\
        --http-header hook=Authorization:env:HOOK_AUTH\n--hmac key=file:keys/k:verify\n\
        --secret tok=env:R1A5_TOKEN\n--dir d=we ird,x\n--dir r=a\u{202e}b\n--fuel 1000000\n";
    let g = write(s.dir.path(), "new/app.grants", grants);
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["review", &s.new, "--base", &s.old, "--grants", &g])
        .env("TMPDIR", s.dir.path().join("tmp"))
        .env("R1A5_TOKEN", "hunter2-value")
        .env("HOOK_AUTH", "Bearer hunter3-value")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    // A grants file OLD has none of widens: exit 3 (RV7).
    assert_eq!(out.status.code(), Some(3), "{text}{err}");
    let binds = format!(
        "  enforced     --grants {g} binds {}'s main: db=var/inv.db:ro, hook=http://127.0.0.1:9099 \
         (POST; Authorization:env:HOOK_AUTH), key=file:keys/k:verify, tok=env:R1A5_TOKEN, \"d=we ird,x\", \
         r=a\\u{{202e}}b",
        s.new
    );
    assert!(Sides::section(&text, "Authority").contains(&binds), "{text}");
    assert!(!text.contains("hunter") && !text.contains('\u{202e}'), "{text}");
}

/// R1a5: a test only in NEW has its fuel and peak memory under Resources, no old value.
#[test]
fn an_added_tests_resources() {
    let old = "fn main() {}\n\n#[test]\nfn one() { assert_eq(1, 1); }\n";
    let new = format!("{old}\n#[test]\nfn two() {{ assert_eq(2, 2); }}\n");
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let added = &v["resources"]["added"];
    assert_eq!(added.as_array().unwrap().len(), 1, "{out}");
    assert_eq!(added[0]["name"], "two");
    let fuel = added[0]["fuel"].as_u64().unwrap();
    let peak = added[0]["peak_memory"].as_u64().unwrap();
    let (_, out, _) = s.review(&[]);
    assert_eq!(
        Sides::section(&out, "Resources")[1],
        format!("  measured     added: two: fuel {fuel}, peak memory {} KB", peak >> 10),
        "{out}"
    );
}

/// H71: a changed dependency's public API, OLD's against NEW's: a `pub fn` added, removed or
/// changed, a struct's field and an enum's variant added or removed, and a function whose `Int`
/// parameters moved, named with each call of it in NEW's own code. Information: the exit code
/// stays 3. An unchanged dependency shows nothing.
#[test]
fn a_changed_dependencys_public_api() {
    let app = "mod web;\nmod util;\n\nfn page(q: Int) -> Int { web::clamp(q, 1, 1, 9) }\n\n\
        fn main(d: Dir) -> Result<Int, IoErr> { Ok(web::look(d)? + page(3) + util::one()) }\n";
    let util = "pub fn one() -> Int { 1 }\n";
    let v1 = "pub struct Req { path: Str }\n\npub enum Kind { Get, Post }\n\n\
        pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len()) }\n\n\
        pub fn old_name(s: Str) -> Str { s }\n\n\
        pub fn clamp(q: Int, default: Int, lo: Int, hi: Int) -> Int { if q < lo || q > hi { default } else { q } }\n\n\
        fn private_one() -> Int { 1 }\n";
    let v2 = "pub struct Req { path: Str, ip: Str }\n\npub enum Kind { Get, Post, Put(Str) }\n\n\
        pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len() + 1) }\n\n\
        pub fn new_name<T: Eq>(s: T) -> T { s }\n\n\
        pub fn clamp(q: Int, lo: Int, hi: Int, default: Int) -> Int { if q < lo || q > hi { default } else { q } }\n\n\
        fn private_two() -> Int { 2 }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let sha = |t: &str| lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()));
    for (side, lib) in [("old", v1), ("new", v2)] {
        std::fs::create_dir(root.join(side).join("lib")).unwrap();
        write(root, &format!("{side}/lib/web.kio"), lib);
        write(root, &format!("{side}/lib/util.kio"), util);
        let pins = format!(
            "web lib/web.kio sha256:{}\nutil lib/util.kio sha256:{}\n",
            sha(lib),
            sha(util)
        );
        write(root, &format!("{side}/kio.deps"), &pins);
    }
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    let nc = Sides::section(&out, "Not checked");
    let at = nc
        .iter()
        .position(|l| l.contains("dependency web changed"))
        .expect(&out);
    let want = [
        "  derived        ~ fn clamp(q: Int, default: Int, lo: Int, hi: Int) -> Int".to_string(),
        "                   -> fn clamp(q: Int, lo: Int, hi: Int, default: Int) -> Int".into(),
        "  derived        clamp: default, lo, hi -> lo, hi, default (Int, same types: calls still check)".into(),
        format!("                   called at {}:4:26 in page", s.new),
        "  derived        + fn new_name<T: Eq>(s: T) -> T".into(),
        "  derived        - fn old_name(s: Str) -> Str".into(),
        "  derived        ~ enum Kind: + Put(Str)".into(),
        "  derived        ~ struct Req: + ip: Str".into(),
    ];
    assert_eq!(nc[at + 1..at + 1 + want.len()], want, "{out}");
    assert!(nc[at + 1 + want.len()].starts_with("  not checked"), "{out}");
    // The unchanged dependency has no line, private functions none.
    assert!(
        !nc.iter().any(|l| l.contains("util") || l.contains("private_")),
        "{out}"
    );
    let (code, out, _) = s.review(&["--json"]);
    assert_eq!(code, 3);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let api = &v["not_checked"]["deps"][0]["api"];
    assert_eq!(api["in_old"], true);
    assert_eq!(
        api["fns"][0],
        serde_json::json!({"name": "clamp", "change": "changed",
            "old": "fn clamp(q: Int, default: Int, lo: Int, hi: Int) -> Int",
            "new": "fn clamp(q: Int, lo: Int, hi: Int, default: Int) -> Int"})
    );
    assert_eq!(
        api["reordered"],
        serde_json::json!([{"name": "clamp", "old": ["default", "lo", "hi"], "new": ["lo", "hi", "default"],
            "types": ["Int"], "calls": [{"file": s.new, "line": 4, "col": 26, "function": "page"}]}])
    );
    assert_eq!(
        api["types"][1],
        serde_json::json!({"kind": "struct", "name": "Req", "change": "changed", "added": ["ip: Str"], "removed": []})
    );
    assert_eq!(v["not_checked"]["deps"].as_array().unwrap().len(), 1, "{out}");
}

/// H71: a dependency whose module OLD lacks is counted, not listed (`--json` lists it); one OLD
/// has as a module of its own is compared with it; a body-only change says the API is the same.
#[test]
fn an_added_or_removed_dependencys_api() {
    let old = "fn main() -> Int { 1 }\n";
    let app = "mod web;\n\nfn main() -> Int { web::one() }\n";
    let v1 = "pub struct P { x: Int }\n\npub fn one() -> Int { 1 }\n\npub fn two() -> Int { 2 }\n";
    let s = Sides::new(old, app);
    let root = s.dir.path();
    let sha = |t: &str| lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()));
    std::fs::create_dir(root.join("new/lib")).unwrap();
    write(root, "new/lib/web.kio", v1);
    write(root, "new/kio.deps", &format!("web lib/web.kio sha256:{}\n", sha(v1)));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    let line = "  derived        + module web: 2 pub fn, 1 pub struct, 0 pub enum (OLD has no module web)";
    assert!(Sides::section(&out, "Not checked").iter().any(|l| l == line), "{out}");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let api = &v["not_checked"]["deps"][0]["api"];
    assert_eq!(
        (api["in_old"].clone(), api["fns"].as_array().unwrap().len()),
        (false.into(), 2)
    );
    // OLD has it as a module of its own, a body changed: the same API.
    write(root, "old/app.kio", app);
    write(root, "old/web.kio", &v1.replace("{ 2 }", "{ 1 + 1 }"));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    let line = "  derived        same pub API (fn signatures, struct fields, enum variants)";
    assert!(Sides::section(&out, "Not checked").iter().any(|l| l == line), "{out}");
    // Removed: NEW has none of it, OLD a dependency.
    std::fs::remove_file(root.join("old/web.kio")).unwrap();
    std::fs::create_dir(root.join("old/lib")).unwrap();
    write(root, "old/lib/web.kio", v1);
    write(root, "old/kio.deps", &format!("web lib/web.kio sha256:{}\n", sha(v1)));
    std::fs::remove_file(root.join("new/kio.deps")).unwrap();
    write(root, "new/app.kio", old);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let line = "  derived        - module web: 2 pub fn, 1 pub struct, 0 pub enum (NEW has no module web)";
    assert!(Sides::section(&out, "Not checked").iter().any(|l| l == line), "{out}");
}

/// Each program's `kio.deps` is compared on its own: an entry may pin a name the root pins too,
/// to another file.
#[test]
fn an_entrys_dependency_of_a_name_the_root_has() {
    let app = "mod web;\n\nfn main(d: Dir) -> Result<Int, IoErr> { web::look(d) }\n";
    let v1 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len()) }\n";
    let v2 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len() + 1) }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let sha = |t: &str| lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()));
    for (side, lib2) in [("old", v1), ("new", v2)] {
        for d in ["lib", "lib2", "sub"] {
            std::fs::create_dir(root.join(side).join(d)).unwrap();
        }
        write(root, &format!("{side}/lib/web.kio"), v1);
        write(
            root,
            &format!("{side}/kio.deps"),
            &format!("web lib/web.kio sha256:{}\n", sha(v1)),
        );
        write(root, &format!("{side}/lib2/web.kio"), lib2);
        write(root, &format!("{side}/sub/worker.kio"), app);
        let pin = format!("web ../lib2/web.kio sha256:{}\n", sha(lib2));
        write(root, &format!("{side}/sub/kio.deps"), &pin);
    }
    let (code, out, err) = s.review(&["--entry", "sub/worker.kio"]);
    assert_eq!(code, 3, "{out}{err}");
    let line = format!(
        "  not checked  sub/worker.kio: dependency web changed (sha256:{}.. -> sha256:{}..): its code is not shown; its authority is above",
        &sha(v1)[..12],
        &sha(v2)[..12]
    );
    assert!(Sides::section(&out, "Not checked").contains(&line), "{out}");
}

/// An entry's function is reached by a root test only if all it may run is the root's too: an
/// identical `deliver` calling a different `wipe` is not.
#[test]
fn an_entry_function_whose_callee_differs_from_the_roots() {
    let app =
        "fn wipe(d: Dir) -> Result<(), IoErr> { Ok(()) }\n\nfn deliver(d: Dir) -> Result<(), IoErr> { wipe(d) }\n\n\
        fn main(d: Dir) -> Result<(), IoErr> { deliver(d) }\n\n#[test]\nfn delivers(d: Dir) { let _ = deliver(d); }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let wipe = "fn wipe(d: Dir) -> Result<(), IoErr> { d.remove(\"x\") }\n\nfn main(d: Dir) -> Result<(), IoErr> { deliver(d) }\n";
    write(
        root,
        "old/worker.kio",
        &format!("{wipe}\nfn deliver(d: Dir) -> Result<(), IoErr> {{ Ok(()) }}\n"),
    );
    write(
        root,
        "new/worker.kio",
        &format!("{wipe}\nfn deliver(d: Dir) -> Result<(), IoErr> {{ wipe(d) }}\n"),
    );
    let (code, out, err) = s.review(&["--entry", "worker.kio"]);
    assert_eq!(code, 3, "{out}{err}");
    let unreached: Vec<String> = (Sides::section(&out, "Tests").into_iter())
        .filter(|l| l.contains("reached by no test"))
        .collect();
    assert_eq!(
        unreached,
        ["  not checked  changed, reached by no test: worker.kio: deliver"],
        "{out}"
    );
}

/// The binds line is ASCII: a look-alike letter or comma is escaped, not shown; `--listen`,
/// `--host` and `--ws-origin` are listed, as they widen who may reach the program.
#[test]
fn the_binds_line_cannot_be_mistaken() {
    let app = "fn main(msg: WsMessage, conn: WsSend, d: Dir, e: Dir) -> Result<(), WsErr> { let _ = d.list(\".\"); let _ = e.list(\".\"); conn.text(msg.data().to_str()) }\n";
    let s = Sides::new(app, app);
    let grants = "--listen 127.0.0.1:8080\n--host app.example\n--ws-origin https://app.example\n\
        --dir d=./data:r\u{43e}\n--dir e=a\u{ff0c}\u{a0}f=b\\c\n--timeout 20\n";
    let g = write(s.dir.path(), "app.grants", grants);
    let t = write(s.dir.path(), "test.grants", "--timeout 20\n");
    let (code, out, err) = s.review(&["--grants", &g, "--test-grants", &t]);
    // Exit 3: outside the program's directory, not compared (RV7).
    assert_eq!(code, 3, "{out}{err}");
    let binds = format!(
        "  enforced     --grants {g} binds {}'s main: --listen 127.0.0.1:8080, --host app.example, \
         --ws-origin https://app.example, d=./data:r\\u{{43e}}, e=a\\u{{ff0c}}\\u{{a0}}f=b\\\\c",
        s.new
    );
    assert!(Sides::section(&out, "Authority").contains(&binds), "{out}");
}

/// T4c: a program that posts to `hook`, and a test that retries against a fake.
const HOOKED: &str = r#"fn post(hook: Http) -> Result<Int, HttpErr> { Ok(hook.send("POST", "/v1/events", [], "x".to_bytes(), 0)?.status) }

fn main(hook: Http) -> Result<Int, HttpErr> { post(hook) }

#[test]
fn retries(hook: Http) -> Result<(), HttpErr> { assert_eq(post(hook)?, 503); assert_eq(post(hook)?, 200); Ok(()) }
"#;

const HOOK: &str = "POST /v1/events\n503\n---\nPOST /v1/events\n200\n";

fn sha(b: &[u8]) -> String {
    lang::digest::to_hex(&lang::digest::sha256(b))
}

/// Each fake of the test grants file is hashed in Identity, named on the grants line and has a
/// Not checked line. Its file name comes from the change's author, so it is shown as the binds
/// line shows a grant: ASCII only, quoted when it holds a separator.
#[test]
fn fakes_on_the_page() {
    let s = Sides::new(HOOKED, HOOKED);
    let up = "GET /up\n200\n";
    let hook = write(s.dir.path(), "new/hook.http", HOOK);
    let esc = write(s.dir.path(), "new/api\u{1b}[31m.http", up);
    // A Cyrillic `о`: reads as `hook.http`.
    let look = write(s.dir.path(), "new/h\u{43e}ok.http", up);
    // Would read as a second grant on the grants line.
    let sep = write(s.dir.path(), "new/hook.http), dest answered from dest.http (POST)", up);
    let (esc_s, look_s, sep_s) = (
        esc.replace('\u{1b}', "\\u{1b}"),
        look.replace('\u{43e}', "\\u{43e}"),
        format!("\"{sep}\""),
    );
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!(
            "--http hook=fake:{hook}\n--http-methods hook=POST\n--http api=fake:{esc}\n--http look=fake:{look}\n--http dest=fake:{sep}\n"
        ),
    );
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.is_ascii(), "{out}");
    let tests = Sides::section(&out, "Tests");
    assert_eq!(
        tests[..3],
        [
            format!(
                "  tested       grants: {t} (hook answered from {hook}, api answered from {esc_s}, look answered from {look_s}, dest answered from {sep_s})"
            ),
            "  tested       old: 1 passed, 0 failed".to_string(),
            "  tested       new: 1 passed, 0 failed".to_string(),
        ],
        "{out}"
    );
    let not_checked = Sides::section(&out, "Not checked");
    let identity = Sides::section(&out, "Identity");
    let (h, u) = (sha(HOOK.as_bytes()), sha(up.as_bytes()));
    for (n, f, sum) in [
        ("hook", &hook, &h),
        ("api", &esc_s, &u),
        ("look", &look_s, &u),
        ("dest", &sep_s, &u),
    ] {
        let line = format!(
            "  not checked  {n}: Http: tests ran against {f}, not a server; the real endpoint's answers are untested"
        );
        assert!(not_checked.contains(&line), "{line}\n{out}");
        let line = format!("  test fake {f} sha256:{sum}");
        assert!(identity.contains(&line), "{line}\n{out}");
    }

    let (code, out, err) = s.review(&["--test-grants", &t, "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let fakes = serde_json::json!([
        {"grant": "hook", "path": hook}, {"grant": "api", "path": esc},
        {"grant": "look", "path": look}, {"grant": "dest", "path": sep}
    ]);
    assert_eq!(v["tests"]["fakes"], fakes);
    let mut rows = fakes.as_array().unwrap().clone();
    rows.iter_mut().for_each(|r| r["entry"] = serde_json::json!(null));
    assert_eq!(v["not_checked"]["fakes"], serde_json::json!(rows));
    assert_eq!(
        v["identity"]["test_fakes"],
        serde_json::json!([
            {"path": hook, "sha256": h}, {"path": esc, "sha256": u},
            {"path": look, "sha256": u}, {"path": sep, "sha256": u}
        ])
    );
}

/// A test grants file's `--http` name must be an identifier; a fake FILE must be inside NEW's
/// directory, so the change shows it; a FILE `kio test` refuses is not hashed.
#[test]
fn fakes_refused() {
    let s = Sides::new(HOOKED, HOOKED);
    let up = write(s.dir.path(), "new/up.http", "GET /up\n200\n");
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!("--http x: Http send GET: nothing is sent=fake:{up}\n"),
    );
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(
        err.contains(&format!(
            "--test-grants {t}: --http x: Http send GET: nothing is sent=fake:{up}: `x: Http send GET: nothing is sent` is not a grant name"
        )),
        "{err}"
    );
    assert!(err.contains("hint: name the test's Http parameter"), "{err}");
    let (code, _, err) = kio(&s.dir.path().join("tmp"), &["test", &s.new, "--grants", &t]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("is not a grant name"), "{err}");

    let outside = write(s.dir.path(), "hook.http", HOOK);
    let t = write(s.dir.path(), "t.grants", &format!("--http hook=fake:{outside}\n"));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(
        err.contains(&format!(
            "--test-grants {t}: --http hook=fake:{outside}: outside {}'s directory, so the change does not show it\n  hint: keep the fake file beside the program it tests",
            s.new
        )),
        "{err}"
    );

    // `PUT` is not granted: `kio test` refuses the file, so no test ran on it and it has no hash.
    let put = write(s.dir.path(), "new/put.http", "PUT /x\n200\n");
    let t = write(s.dir.path(), "t.grants", &format!("--http hook=fake:{put}\n"));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("--http hook grants only"), "{out}");
    assert!(!out.contains("test fake"), "{out}");
}

/// A file `name` below `dir`, `depth` levels down at most.
fn find(dir: &Path, name: &str, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        let p = e.path();
        p.file_name().is_some_and(|n| n == name) || (depth > 0 && p.is_dir() && find(&p, name, depth - 1))
    })
}

/// FILE is read once: rewritten while OLD's tests run, NEW's still pass on the bytes read, and
/// Identity reports the change as an `error`, the name escaped.
#[test]
fn a_fake_changed_during_the_review() {
    let waits = "\n#[test]\nfn waits(d: Dir, watch: Dir) -> Result<(), IoErr> {\n    d.write(\"started\", \"\".to_bytes())?;\n    let mut i = 0;\n    while i < 100000 && !watch.exists(\"go\")? { i += 1; }\n    Ok(())\n}\n";
    let app = format!("{HOOKED}{waits}");
    let s = Sides::new(&app, &app);
    let hook = write(s.dir.path(), "new/hook\u{1b}.http", HOOK);
    let shown = hook.replace('\u{1b}', "\\u{1b}");
    let watch = s.dir.path().join("watch");
    std::fs::create_dir(&watch).unwrap();
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!(
            "--http hook=fake:{hook}\n--http-methods hook=POST\n--dir watch={}:ro\n--calls 200000\n",
            watch.display()
        ),
    );
    let tmp = s.dir.path().join("tmp");
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["review", &s.new, "--base", &s.old, "--test-grants", &t])
        .env("TMPDIR", &tmp)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !find(&tmp, "started", 2) {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the review ended before a test started"
        );
        assert!(start.elapsed().as_secs() < 60, "no test started");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::fs::write(&hook, "not a fake\n").unwrap();
    std::fs::write(watch.join("go"), "").unwrap();
    let r = child.wait_with_output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
    assert_eq!(r.status.code(), Some(1), "{out}{err}");
    assert!(!out.contains('\u{1b}'), "{out}");
    let tests = Sides::section(&out, "Tests");
    assert!(
        tests.contains(&"  tested       new: 2 passed, 0 failed".to_string()),
        "{out}"
    );
    let identity = Sides::section(&out, "Identity");
    assert!(
        identity.contains(&format!("  test fake {shown} sha256:{}", sha(HOOK.as_bytes()))),
        "{out}"
    );
    assert!(
        identity.contains(&format!("  error        {shown} changed while the review ran")),
        "{out}"
    );
}

// R1b1: generated mutants of NEW's changed functions that `main` and a test reach.

const BARE: &str = "fn main() -> Int { 0 }\n";

/// `small` is pinned by a test, `big` only touched by one; `main` changed and no test reaches it.
const PINNED: &str = r#"fn small(n: Int) -> Bool { n < 10 }

fn big(n: Int) -> Bool { n >= 100 }

fn main() -> Int { if small(3) && big(200) { 1 } else { 0 } }

#[test]
fn pins_small() { assert(small(9), "9"); assert(!small(10), "10"); }

#[test]
fn touches_big() { assert(big(500) == true, "500"); }
"#;

/// `v`'s mutant rows without their fuel, which moves with the compiler.
fn mutant_rows(v: &serde_json::Value) -> Vec<serde_json::Value> {
    let rows = v["tests"]["mutants"]["rows"].as_array().unwrap().clone();
    rows.into_iter()
        .map(|mut r| {
            r.as_object_mut().unwrap().remove("fuel");
            r
        })
        .collect()
}

/// The caret line under `token` in page line `line`: at `token`'s first place in `context`, at
/// the last place `context` occurs in `line` (the snippet ends the line).
fn caret(line: &str, context: &str, token: &str) -> String {
    let at = line.rfind(context).unwrap() + context.find(token).unwrap();
    format!("{}{}", " ".repeat(at), "^".repeat(token.chars().count()))
}

/// A comparison the tests pin is killed, the killer named; one they do not survives with its
/// snippet, and the exit code stays 0. No mutant is made in `main` (no test reaches it) or in a
/// test.
#[test]
fn mutants_killed_and_survived() {
    let s = Sides::new(BARE, PINNED);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let at = |l: &str| l.replace("{new}", &s.new);
    let flipped =
        at("  not checked  survived: generated: {new}:3:28: big: `>=` -> `>` in `...big(n: Int) -> Bool { n >= 100 }`");
    let raised =
        at("  not checked  survived: generated: {new}:3:31: big: `100` -> `101` in `...(n: Int) -> Bool { n >= 100 }`");
    assert_eq!(
        tests[5..],
        [
            "  not checked  changed, reached by no test: main",
            "  tested       mutants: 2 of 4 killed (generated at seed 1: 4 drawn of 4 sites, 0 did not check)",
            "  tested       killed by: pins_small 2",
            &flipped,
            &caret(&flipped, "n >= 100 }", ">="),
            &raised,
            &caret(&raised, ">= 100 }", "100"),
        ],
        "{out}"
    );
    let (code, out, _) = s.review(&["--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mut m = v["tests"]["mutants"].clone();
    m.as_object_mut().unwrap().remove("rows");
    assert_eq!(
        m,
        serde_json::json!({"seed": 1, "requested": 20, "sites": 4, "drawn": 4, "made": 4, "did_not_check": 0, "error": null,
            "skipped": [], "constants": [], "unmutated": [], "mutations": null,
            "unmutated_changed": [{"function": "main", "reason": "no_test"}]})
    );
    let row = |func: &str, (line, col): (u32, u32), from: &str, to: &str, around: &str, killed: Option<&str>| {
        let edit = format!("`{from}` -> `{to}` in `");
        serde_json::json!({
            "source": "generated", "written": false, "function": func, "file": s.new, "line": line, "col": col,
            "from": from, "to": to, "description": format!("{edit}{around}`"), "caret": edit.len() + around.rfind(from).unwrap(),
            "killed_by": killed, "stopped_by": null, "discarded_by": null, "how": killed.map(|_| "failed"),
            "tests_run": 1, "did_not_check_in": [], "in_old": false, "constant": false,
        })
    };
    assert_eq!(
        mutant_rows(&v),
        [
            row(
                "small",
                (1, 30),
                "<",
                "<=",
                "...all(n: Int) -> Bool { n < 10 }",
                Some("pins_small")
            ),
            row(
                "small",
                (1, 32),
                "10",
                "11",
                "...l(n: Int) -> Bool { n < 10 }",
                Some("pins_small")
            ),
            row("big", (3, 28), ">=", ">", "...big(n: Int) -> Bool { n >= 100 }", None),
            row("big", (3, 31), "100", "101", "...(n: Int) -> Bool { n >= 100 }", None),
        ]
    );
}

/// The mutant that drops `i += 1;` loops.
const COUNTED: &str = r#"fn count(n: Int) -> Int { let mut i = 0; let mut s = 0; while i < n { s += i; i += 1; } s }

fn main() -> Int { count(3) }

#[test]
fn counts() { assert_eq(count(100), 4950); }
"#;

/// A mutant that loops is killed out of fuel, at ten times what the test used on NEW.
#[test]
fn a_mutant_that_loops_runs_out_of_fuel() {
    let s = Sides::new(BARE, COUNTED);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let at = |l: &str| l.replace("{new}", &s.new);
    let survived = at("  not checked  survived: generated: {new}:1:39: count: `0` -> `1` in `...t) -> Int { let mut i = 0; let mut s = 0; while i...`");
    assert_eq!(
        tests[5..],
        [
            "  tested       mutants: 5 of 6 killed (generated at seed 1: 6 drawn of 6 sites, 0 did not check)",
            "  tested       killed by: counts 5 (1 out of fuel)",
            &survived,
            &caret(&survived, "i = 0; let mut s", "0"),
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rows = v["tests"]["mutants"]["rows"].as_array().unwrap();
    let looped = rows.iter().find(|r| r["from"] == "i += 1;").unwrap();
    assert_eq!(
        looped["description"],
        "`i += 1;` dropped in `...; while i < n { s += i; i += 1; } s }`"
    );
    assert_eq!([&looped["killed_by"], &looped["how"]], ["counts", "out of fuel"]);
    let fuel = v["resources"]["added"][0]["fuel"].as_u64().unwrap();
    assert_eq!(looped["fuel"].as_u64(), Some(10 * fuel), "{looped}");
}

/// One seed gives one page; another draws other mutants, and Identity names it.
#[test]
fn mutants_are_drawn_by_the_seed() {
    let s = Sides::new(BARE, COUNTED);
    let (_, one, _) = s.review(&["--mutants", "2"]);
    let (_, again, _) = s.review(&["--mutants", "2"]);
    assert_eq!(one, again);
    let (_, two, _) = s.review(&["--mutants", "2", "--seed", "2"]);
    let at = |l: &str| l.replace("{new}", &s.new);
    let mutants = |out: &str| -> Vec<String> {
        let tests = Sides::section(out, "Tests");
        tests.into_iter().skip_while(|l| !l.contains("mutants:")).collect()
    };
    let survived = at("  not checked  survived: generated: {new}:1:39: count: `0` -> `1` in `...t) -> Int { let mut i = 0; let mut s = 0; while i...`");
    assert_eq!(
        mutants(&one),
        [
            "  tested       mutants: 1 of 2 killed (generated at seed 1: 2 drawn of 6 sites, 0 did not check)",
            "  tested       killed by: counts 1",
            &survived,
            &caret(&survived, "i = 0; let mut s", "0"),
        ],
        "{one}"
    );
    assert_ne!(mutants(&one)[1..], mutants(&two)[1..], "{two}");
    assert!(mutants(&two)[0].contains("at seed 2: 2 drawn of 6 sites"), "{two}");
    assert!(
        Sides::section(&two, "Identity").contains(&"  test seed 2".to_string()),
        "{two}"
    );
}

/// `--mutants 0` runs none and prints nothing; a bad `--mutants` or `--seed` is a usage error.
#[test]
fn mutants_off_and_usage() {
    let s = Sides::new(BARE, PINNED);
    let (code, out, _) = s.review(&["--mutants", "0"]);
    assert_eq!(code, 0);
    assert!(!out.contains("mutants:") && !out.contains("survived:"), "{out}");
    let (_, out, _) = s.review(&["--mutants", "0", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["mutants"], serde_json::Value::Null);
    let (code, _, err) = s.review(&["--mutants", "501"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("--mutants 501: expected 0 to 500\n  hint: `--mutants 0` runs none"),
        "{err}"
    );
    let (code, _, err) = s.review(&["--seed", "-1"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("--seed -1: expected a non-negative integer\n  hint: `--seed 1`, the default"),
        "{err}"
    );
}

/// A function that reaches `main`'s `Http`. `Ok` made an `Err` does not check.
const NOTIFIES: &str = r#"fn notify(h: Http, n: Int) -> Int {
    if n > 0 {
        match h.send("POST", "/n", [], "x".to_bytes(), 0) { Ok(r) => r.status, Err(_e) => 7 }
    } else { 0 }
}

fn main(h: Http) -> Int { notify(h, 1) }

#[test]
fn zero_sends_nothing(h: Http) { assert_eq(notify(h, 0), 0); }
"#;

/// Mutants run under the test grants' fake, never `--grants G`: G's host hears nothing.
#[test]
fn mutants_never_run_under_mains_grants() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let s = Sides::new(BARE, NOTIFIES);
    let hook = write(s.dir.path(), "new/hook.http", "POST /n\n200\n");
    let g = write(
        s.dir.path(),
        "new/app.grants",
        &format!("--http h=http://127.0.0.1:{port}\n--http-methods h=POST\n"),
    );
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!("--http h=fake:{hook}\n--http-methods h=POST\n"),
    );
    let (code, out, err) = s.review(&["--grants", &g, "--test-grants", &t, "--mutants", "500"]);
    assert_eq!(code, 3, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let mutants: Vec<&String> = (tests.iter())
        .filter(|l| l.contains("mutants:") || l.contains("killed by:"))
        .collect();
    assert_eq!(
        mutants,
        [
            "  tested       mutants: 2 of 8 killed (generated at seed 1: 9 drawn of 9 sites, 1 did not check)",
            "  tested       killed by: zero_sends_nothing 2",
        ],
        "{out}"
    );
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "a mutant reached main's host"
    );
}

/// The Tests lines from the first mutant line on.
fn mutant_lines(out: &str) -> Vec<String> {
    let tests = Sides::section(out, "Tests");
    let first = |l: &String| {
        ["mutants", "no mutant", "constants"]
            .iter()
            .any(|p| l[15..].starts_with(p))
    };
    tests.into_iter().skip_while(|l| !first(l)).collect()
}

/// A long function cannot take every draw: each function with sites gets one before any gets a
/// second, and one that gets none is named.
#[test]
fn padding_does_not_dilute_the_draw() {
    let pad = "x += 1; ".repeat(40);
    let new = format!(
        "fn pad(n: Int) -> Int {{ let mut x = n; {pad}x }}\n\nfn sensitive(n: Int) -> Bool {{ n > 5 }}\n\nfn main() -> Int {{ if sensitive(pad(0)) {{ 1 }} else {{ 0 }} }}\n\n#[test]\nfn pads() {{ assert_eq(pad(0), 40); }}\n\n#[test]\nfn touches() {{ assert(sensitive(100), \"big\"); }}\n"
    );
    let s = Sides::new(BARE, &new);
    let (code, out, err) = s.review(&["--mutants", "4"]);
    assert_eq!(code, 0, "{out}{err}");
    let at = |l: &str| l.replace("{new}", &s.new);
    let flipped = at(
        "  not checked  survived: generated: {new}:3:34: sensitive: `>` -> `>=` in `...ive(n: Int) -> Bool { n > 5 }`",
    );
    let raised =
        at("  not checked  survived: generated: {new}:3:36: sensitive: `5` -> `6` in `...e(n: Int) -> Bool { n > 5 }`");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 2 of 4 killed (generated at seed 1: 4 drawn of 82 sites, 0 did not check)",
            "  tested       killed by: pads 2",
            &flipped,
            &caret(&flipped, "n > 5 }", ">"),
            &raised,
            &caret(&raised, "> 5 }", "5"),
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&["--mutants", "1"]);
    let lines = mutant_lines(&out);
    assert_eq!(lines.len(), 3, "{out}");
    assert!(
        lines[2] == "  not checked  no mutant drawn: pad (80 sites)"
            || lines[2] == "  not checked  no mutant drawn: sensitive (2 sites)",
        "{out}"
    );
}

/// A test holding a real host in T runs no mutant: the host could answer each run differently.
#[test]
fn tests_holding_a_real_host_run_no_mutant() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let s = Sides::new(BARE, NOTIFIES);
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!("--http h=http://127.0.0.1:{port}\n--http-methods h=POST\n"),
    );
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 3, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert_eq!(
        tests[4..],
        [
            "  not checked  changed, reached by no test: main",
            "  not checked  mutants skipped zero_sends_nothing: it holds a real host (h), which can tell runs apart; use --http h=fake:FILE",
        ],
        "{out}"
    );
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "a mutant reached the test's host"
    );
    let (_, out, _) = s.review(&["--test-grants", &t, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["mutants"]["skipped"],
        serde_json::json!([{"test": "zero_sends_nothing", "grant": "h", "holds": "a real host"}])
    );
}

/// T's `--fuel` at exactly what the test used: a mutant that costs more stops at T's limit, which
/// is not a kill.
#[test]
fn a_stop_at_ts_own_fuel_is_not_a_kill() {
    // The expected kills depend on the normal heap's fuel: the test heap's poisoned frees cost
    // more, so mutants stop at T's exact --fuel before their assertion fails.
    if std::env::var_os("KIO_TEST_HEAP").is_some() {
        return;
    }
    let s = Sides::new(BARE, COUNTED);
    let (_, out, _) = s.review(&["--json", "--mutants", "0"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let fuel = v["resources"]["added"][0]["fuel"].as_u64().unwrap();
    let t = write(s.dir.path(), "t.grants", &format!("--fuel {fuel}\n"));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 0, "{out}{err}");
    let at = |l: &str| l.replace("{fuel}", &fuel.to_string()).replace("{new}", &s.new);
    let survived = at("  not checked  survived: generated: {new}:1:39: count: `0` -> `1` in `...t) -> Int { let mut i = 0; let mut s = 0; while i...`");
    // `<=` needs more than T's fuel: under `i < n` the original's `i += 1` has no check (P29).
    let le = at("  not checked  stopped by T's --fuel {fuel} in counts: generated: {new}:1:65: count: `<` -> `<=` in `...let mut s = 0; while i < n { s += i; i += 1; } s...`");
    let stopped = at("  not checked  stopped by T's --fuel {fuel} in counts: generated: {new}:1:79: count: `i += 1;` dropped in `...; while i < n { s += i; i += 1; } s }`");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 3 of 6 killed, 2 stopped by T's limits (generated at seed 1: 6 drawn of 6 sites, 0 did not check)",
            "  tested       killed by: counts 3",
            &survived,
            &caret(&survived, "i = 0; let mut s", "0"),
            &le,
            &caret(&le, "< n { s += i;", "<"),
            &stopped,
            &caret(&stopped, "i += 1; } s }", "i += 1;"),
        ],
        "{out}"
    );
}

/// `LIMIT > n` is a comparison (the parser says so, not the case of a name), and the constant's
/// own literal is a site (H69).
#[test]
fn a_comparison_after_a_constant_is_flipped() {
    let new = "const LIMIT: Int = 10;\n\nfn over(n: Int) -> Bool { LIMIT > n }\n\nfn main() -> Int { if over(3) { 1 } else { 0 } }\n\n#[test]\nfn three() { assert(over(3), \"3\"); }\n";
    let s = Sides::new(BARE, new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let at = |l: &str| l.replace("{new}", &s.new);
    let raised = at("  not checked  survived: generated: {new}:1:20: LIMIT: `10` -> `11` in `const LIMIT: Int = 10;`");
    let survived =
        at("  not checked  survived: generated: {new}:3:33: over: `>` -> `>=` in `...n: Int) -> Bool { LIMIT > n }`");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 0 of 2 killed (generated at seed 1: 2 drawn of 2 sites, 0 did not check)",
            &raised,
            &caret(&raised, "10;", "10"),
            &survived,
            &caret(&survived, "LIMIT > n }", ">"),
        ],
        "{out}"
    );
}

/// R1c: the caret is under the edited token as the snippet shows it: tabs one space, a
/// non-ASCII character escaped, counted in characters.
#[test]
fn the_caret_marks_the_edited_token() {
    let new = "fn tag(n: Int) -> Str {\tlet s = \"\u{e9}\";\t\tif n > 5 { s } else { \"\" } }\n\nfn main() -> Str { tag(1) }\n\n#[test]\nfn big() { assert_eq(tag(100), \"\u{e9}\"); }\n";
    let s = Sides::new(BARE, new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let at = |l: &str| l.replace("{new}", &s.new);
    let flipped = at("  not checked  survived: generated: {new}:1:44: tag: `>` -> `>=` in `...tr { let s = \"\\u{e9}\"; if n > 5 { s } else { \"\" } }`");
    let raised = at("  not checked  survived: generated: {new}:1:46: tag: `5` -> `6` in `...{ let s = \"\\u{e9}\"; if n > 5 { s } else { \"\" } }`");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 1 of 3 killed (generated at seed 1: 3 drawn of 3 sites, 0 did not check)",
            "  tested       killed by: big 1",
            &flipped,
            &caret(&flipped, "n > 5 {", ">"),
            &raised,
            &caret(&raised, "> 5 {", "5"),
        ],
        "{out}"
    );
}

/// R1c: a changed function is named once in Not checked, with every grant it is marked under;
/// those marked under the same grants share a line. An entry the base lacks says so.
#[test]
fn a_changed_function_is_listed_once() {
    let old = r#"fn save(out: Dir, hook: Http) -> Result<(), Str> { out.write("a", "x".to_bytes()).map_err(|_| "out")?; let _ = hook.send("POST", "/", [], "x".to_bytes(), 0); Ok(()) }

fn note(out: Dir) -> Result<(), Str> { out.write("n", "n".to_bytes()).map_err(|_| "out") }

fn main(out: Dir, hook: Http) -> Result<(), Str> { save(out, hook)?; note(out) }
"#;
    let new = old.replace("\"x\"", "\"y\"").replace("\"n\".to", "\"m\".to");
    let s = Sides::new(old, &new);
    write(s.dir.path(), "new/worker.kio", &new);
    let (code, out, err) = s.review(&["--entry", "worker.kio"]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Not checked"),
        [
            "  not checked  out: Dir write: what is written or removed",
            "  not checked  hook: Http send POST: the paths, headers and bodies sent",
            "  not checked  note: out (changed)",
            "  not checked  save: out, hook (changed)",
            "  not checked  worker.kio: out: Dir write: what is written or removed",
            "  not checked  worker.kio: hook: Http send POST: the paths, headers and bodies sent",
            "  not checked  worker.kio: note: out (new entry)",
            "  not checked  worker.kio: save: out, hook (new entry)",
            SAME_AUTHOR,
        ],
        "{out}"
    );
}

/// `same` reaches no function, only the constant `N`, which the new side changes (P11: a type
/// table main's new `h: Http` brought no longer moves a test's fuel).
const UNCHANGED_CODE: &str = "const N: Int = 10;\n\nfn f() -> Int { 1 }\n\nfn main() -> Int { f() }\n\n#[test]\nfn same() { let mut i = 0; while i < N { i += 1; } assert_eq(i, N); }\n\n#[test]\nfn calls() { assert_eq(f(), 1); }\n";

/// R1c: a Resources row of a test that reaches no changed function says so. RT1c: a changed
/// constant it reads is changed code, so `same` is not marked.
#[test]
fn resources_on_unchanged_code() {
    let new = UNCHANGED_CODE
        .replace("= 10;", "= 1000;")
        .replace("{ 1 }", "{ let mut s = 0; for i in 0..100 { s += i; } s - 4949 }");
    let old = UNCHANGED_CODE;
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&["--mutants", "0"]);
    assert_eq!(code, 0, "{out}{err}");
    let resources = Sides::section(&out, "Resources");
    assert_eq!(resources.len(), 3, "{out}");
    assert!(resources[0].starts_with("  measured     calls: fuel "), "{out}");
    assert!(resources[0].ends_with(" KB (+0.00%)"), "{out}");
    assert!(resources[1].starts_with("  measured     same: fuel "), "{out}");
    assert!(resources[1].ends_with(" KB (+0.00%)"), "{out}");
}

/// A mutant under which a property discards every case is not killed: it survives, discarded.
#[test]
fn a_property_that_discards_every_case_kills_nothing() {
    let new = "fn keep(n: Int) -> Bool { true }\n\nfn main() -> Int { if keep(1) { 1 } else { 0 } }\n\n#[test]\nfn kept(n: Int) { assume(keep(n)); assert(n == n, \"same\"); }\n";
    let s = Sides::new(BARE, new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let at = |l: &str| l.replace("{new}", &s.new);
    let survived = at("  not checked  survived: generated: {new}:1:27: keep: `true` -> `false` in `...keep(n: Int) -> Bool { true }` (kept discarded every case)");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 0 of 1 killed (generated at seed 1: 1 drawn of 1 site, 0 did not check)",
            &survived,
            &caret(&survived, "{ true }", "true"),
        ],
        "{out}"
    );
}

/// An entry's function with the root's tokens but another value of a constant it reads does not
/// run as the root's: no test of the root's reaches it, and it gets no mutant; nor does the
/// entry's constant, which is listed (H69).
#[test]
fn an_entry_constant_that_differs_from_the_roots() {
    let over = "fn over(n: Int) -> Bool { n > LIMIT }\n";
    let root = format!("const LIMIT: Int = 10;\n\n{over}\nfn main() -> Int {{ 0 }}\n\n#[test]\nfn eleven() {{ assert(over(11), \"11\"); }}\n");
    let s = Sides::new(BARE, &root);
    let worker =
        format!("const LIMIT: Int = 1000;\n\n{over}\nfn main() -> Int {{ if over(5) {{ 1 }} else {{ 0 }} }}\n");
    write(s.dir.path(), "new/worker.kio", &worker);
    let (code, out, err) = s.review(&["--entry", "worker.kio"]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    assert_eq!(
        tests[4..],
        [
            "  not checked  changed, reached by no test: worker.kio: LIMIT, main, over",
            "  not checked  constants not mutated, reached by no test: worker.kio: LIMIT",
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&["--entry", "worker.kio", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["mutants"]["sites"], 0);
    let limit = serde_json::json!({"function": "worker.kio: LIMIT", "reason": "no_test", "constant": true});
    let unmutated = v["tests"]["mutants"]["unmutated_changed"].as_array().unwrap();
    assert!(unmutated.contains(&limit), "{out}");
}

// R1b2: a mutations file (`--mutations FILE`): written mutants, each a function, a description
// and one `-`/`+` pair.

/// kio-web's flow at F1.2, the worker as NEW (`examples/flow`, `web.kio` and `api.kio` two levels up, as its
/// `kio.deps` pins them): its four mutation checks, `flow.mutants`, are all killed.
#[test]
fn flows_four_written_mutants_are_killed() {
    let flow = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/flow/examples/flow");
    let tmp = tempfile::tempdir().unwrap();
    let old = write(tmp.path(), "old.kio", BARE);
    let r = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["review", "worker.kio", "--base", &old, "--test-grants", "test.grants"])
        .args(["--mutations", "flow.mutants", "--mutants", "0"])
        .current_dir(&flow)
        .env("TMPDIR", tmp.path())
        .env("FLOW_KEY", "test-key")
        .output()
        .unwrap();
    let (out, err) = (String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
    // OLD holds none of NEW's grants: authority added, exit 3; no mutant survived.
    assert_eq!(r.status.code(), Some(3), "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 4 of 4 killed (flow.mutants (inside NEW's tree) 4 of 4)",
            "  tested       killed by: tests::a_claim_needs_the_job_still_due_and_unchanged 1, tests::every_attempt_carries_the_event_id_as_the_key 1, tests::expired_lease_is_reclaimed_and_the_old_worker_changes_nothing 1, tests::failure_retries_with_doubling_backoff_then_dies 1",
        ],
        "{out}{err}"
    );
    let file = std::fs::read(flow.join("flow.mutants")).unwrap();
    let identity = Sides::section(&out, "Identity");
    let line = format!("  mutations flow.mutants sha256:{} (inside NEW's tree)", sha(&file));
    assert!(identity.contains(&line), "{out}");
}

/// `big` is touched by a test that does not pin its boundary.
const WRITTEN_SURVIVES: &str = "big: the boundary moves\n- n >= 100\n+ n > 100\n";

/// A written mutant no test kills is exit 3, its edit and the tests it ran shown. Generated
/// mutants run too, apart in the headline.
#[test]
fn a_written_survivor_is_exit_3() {
    let s = Sides::new(BARE, PINNED);
    let m = write(s.dir.path(), "m.mutants", WRITTEN_SURVIVES);
    let (code, out, err) = s.review(&["--mutants", "0", "--mutations", &m]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            format!("  tested       mutants: 0 of 1 killed ({m} 0 of 1)"),
            format!("  not checked  survived: {m}:1: {}:3:26: big: `n >= 100` -> `n > 100`, ran 1 test: \"the boundary moves\"", s.new),
        ],
        "{out}"
    );
    let (code, out, _) = s.review(&["--mutations", &m]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(
        mutant_lines(&out)[0],
        format!("  tested       mutants: 2 of 5 killed (generated 2 of 4 at seed 1: 4 drawn of 4 sites, 0 did not check; {m} 0 of 1)")
    );
}

/// Each entry that cannot run is an `error` with its hint, exit 1; the others still run. A file
/// that does not parse, or is not a regular file by its own name, is refused before any run.
#[test]
fn a_written_entry_that_cannot_run_is_an_error() {
    let s = Sides::new(BARE, PINNED);
    let entries = [
        "small: twice\n- n\n+ m\n",
        "small: gone\n- n > 10\n+ n < 10\n",
        "smal: unknown\n- n < 10\n+ n <= 10\n",
        "small: does not check\n- n < 10\n+ n < \"ten\"\n",
        "worker.kio: deliver: not an entry\n- 200\n+ 201\n",
        "small: killed\n- n < 10\n+ n <= 10\n",
    ];
    let m = write(s.dir.path(), "m.mutants", &entries.join("---\n"));
    let (code, out, err) = s.review(&["--mutants", "0", "--mutations", &m]);
    assert_eq!(code, 1, "{out}{err}");
    let hint = |h: &str| format!("                 hint: {h}");
    assert_eq!(
        mutant_lines(&out),
        [
            format!("  tested       mutants: 1 of 1 killed ({m} 1 of 1)"),
            "  tested       killed by: pins_small 1".to_string(),
            format!("  error        mutants: {m}:1: the `-` text occurs 4 times in small"),
            hint("lengthen it until it occurs once; an entry names a function and a snippet, never a line"),
            format!("  error        mutants: {m}:5: the `-` text is not in small"),
            hint("the code it pinned has changed: copy the text from small in NEW again, or drop the entry"),
            format!("  error        mutants: {m}:9: NEW has no function smal"),
            hint("name it as the page does, `flow::finish`; an --entry's own function as `worker.kio: deliver`"),
            format!("  error        mutants: {m}:13: the mutant does not check: `<` cannot be applied to Int and Str"),
            hint("change the `+` text so the program still checks; no test can run a program the checker refuses"),
            format!("  error        mutants: {m}:17: worker.kio is not an --entry of this review"),
            hint("add `--entry worker.kio`, or name a function of the root without a program"),
        ],
        "{out}"
    );
    // Refused before any run: a usage error, the format in the hint.
    let refused = |name: &str, text: &str| {
        let f = write(s.dir.path(), name, text);
        let (code, _, err) = s.review(&["--mutations", &f]);
        assert_eq!(code, 2, "{err}");
        (f, err)
    };
    let (f, err) = refused("bad.mutants", "small: no edit\n+ n\n");
    let want = format!(
        "{f}:2: expected `- text`, the text the mutant replaces\n  hint: an entry is `function: what it breaks`"
    );
    assert!(err.contains(&want), "{err}");
    let (f, err) = refused("same.mutants", "small: nothing\n- n < 10\n+ n < 10\n");
    let want = format!("{f}:3: the `+` text is the `-` text, so the mutant changes nothing\n  hint: write the wrong behaviour a test should catch");
    assert!(err.contains(&want), "{err}");
    let (f, err) = refused("big.mutants", &"#\n".repeat(40 << 10));
    assert!(
        err.contains(&format!("--mutations {f}: over 64 KiB\n  hint: an entry is")),
        "{err}"
    );
    let linked = s.dir.path().join("linked.mutants");
    std::fs::hard_link(&m, &linked).unwrap();
    let (code, _, err) = s.review(&["--mutations", linked.to_str().unwrap()]);
    assert_eq!(code, 2);
    let want = "a symlink, a hard link or not a regular file\n  hint: give the file itself; kio reads a mutations file only by its own name";
    assert!(err.contains(want), "{err}");
}

/// FILE is read once: rewritten while OLD's tests run, its mutants still come from the bytes
/// read, and Identity reports the change as an `error`, exit 1.
#[test]
fn a_mutations_file_changed_during_the_review() {
    let waits = "\n#[test]\nfn waits(d: Dir, watch: Dir) -> Result<(), IoErr> {\n    d.write(\"started\", \"\".to_bytes())?;\n    let mut i = 0;\n    while i < 100000 && !watch.exists(\"go\")? { i += 1; }\n    Ok(())\n}\n";
    let app = format!("{PINNED}{waits}");
    let s = Sides::new(&app, &app);
    let entry = "small: killed\n- n < 10\n+ n <= 10\n";
    let m = write(s.dir.path(), "new/m.mutants", entry);
    let watch = s.dir.path().join("watch");
    std::fs::create_dir(&watch).unwrap();
    let t = write(
        s.dir.path(),
        "t.grants",
        &format!("--dir watch={}:ro\n--calls 200000\n", watch.display()),
    );
    let tmp = s.dir.path().join("tmp");
    // The page, then `--json` (H88): the file rewritten once a test has started.
    let run = |json: &[&str]| {
        write(s.dir.path(), "new/m.mutants", entry);
        let _ = std::fs::remove_file(watch.join("go"));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir(&tmp).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(["review", &s.new, "--base", &s.old, "--test-grants", &t])
            .args(["--mutants", "0", "--mutations", &m])
            .args(json)
            .env("TMPDIR", &tmp)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !find(&tmp, "started", 2) {
            assert!(
                child.try_wait().unwrap().is_none(),
                "the review ended before a test started"
            );
            assert!(start.elapsed().as_secs() < 60, "no test started");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::write(&m, "small: other\n- n < 10\n+ n > 10\n").unwrap();
        std::fs::write(watch.join("go"), "").unwrap();
        let r = child.wait_with_output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (r.status.code(), text(&r.stdout), text(&r.stderr))
    };
    let (code, out, err) = run(&[]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            format!("  tested       mutants: 1 of 1 killed ({m} (inside NEW's tree) 1 of 1)"),
            "  tested       killed by: pins_small 1".to_string(),
        ],
        "{out}"
    );
    let identity = Sides::section(&out, "Identity");
    let line = format!("  mutations {m} sha256:{} (inside NEW's tree)", sha(entry.as_bytes()));
    assert!(identity.contains(&line), "{out}");
    let changed = format!("  error        {m} changed while the review ran");
    assert!(identity.contains(&changed), "{out}");
    let (code, out, err) = run(&["--json"]);
    assert_eq!(code, Some(1), "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let what = format!("{m} changed while the review ran");
    let changed = reason("identity", "file_changed", None, &what);
    assert_eq!(v["exit"], serde_json::json!({"code": 1, "reasons": [changed]}));
    assert_eq!(v["identity"]["changed"], serde_json::json!([m]));
}

/// A mutations file named `generated` is still the reviewer's: its survivor is exit 3, and the
/// rows say `written`, which no path can forge.
#[test]
fn a_mutations_file_named_generated_is_still_written() {
    let s = Sides::new(BARE, PINNED);
    write(s.dir.path(), "generated", WRITTEN_SURVIVES);
    let run = |json: bool| {
        let mut args = vec![
            "review",
            &s.new,
            "--base",
            &s.old,
            "--mutants",
            "0",
            "--mutations",
            "generated",
        ];
        if json {
            args.push("--json");
        }
        let r = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(args)
            .current_dir(s.dir.path())
            .env("TMPDIR", s.dir.path().join("tmp"))
            .output()
            .unwrap();
        (r.status.code(), String::from_utf8_lossy(&r.stdout).into_owned())
    };
    let (code, out) = run(false);
    assert_eq!(code, Some(3), "{out}");
    let at = |l: &str| l.replace("{new}", &s.new);
    assert_eq!(
        mutant_lines(&out),
        [
            "  tested       mutants: 0 of 1 killed (generated 0 of 1)",
            &at("  not checked  survived: generated:1: {new}:3:26: big: `n >= 100` -> `n > 100`, ran 1 test: \"the boundary moves\""),
        ],
        "{out}"
    );
    let (_, out) = run(true);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let row = &v["tests"]["mutants"]["rows"][0];
    assert_eq!(
        [&row["source"], &row["written"]],
        [&serde_json::json!("generated"), &serde_json::json!(true)]
    );
}

/// Each `probe` call makes `n` host calls; `<=` for `<` makes one more.
const PROBES: &str = r#"fn probe(d: Dir, n: Int) -> Int { let mut i = 0; while i < n { let _x = d.exists("a"); i += 1; } i }

fn main(d: Dir) -> Int { probe(d, 3) }

#[test]
fn probes(d: Dir) { assert(probe(d, 3) >= 0, "ran"); }
"#;

/// T's `--calls` at what the test used: a mutant that needs one more call stops at T's ceiling.
/// A generated one is a `not checked` stop; a written one is an `error`, exit 1, since the
/// reviewer's question went unanswered.
#[test]
fn a_stop_at_ts_own_calls_is_not_a_kill() {
    // OLD probes another name: `probe` changed, no authority added.
    let s = Sides::new(&PROBES.replace("\"a\"", "\"b\""), PROBES);
    let t = write(s.dir.path(), "t.grants", "--calls 3\n");
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 0, "{out}{err}");
    let lines = mutant_lines(&out);
    assert!(lines[0].contains("stopped by T's limits"), "{out}");
    assert!(
        lines.iter().any(|l| l.starts_with(&format!(
            "  not checked  stopped by T's --calls 3 in probes: generated: {}:1:",
            s.new
        )) && l.contains(": probe: `<` -> `<=`")),
        "{out}"
    );
    assert!(!out.contains("killed by: probes"), "{out}");
    let m = write(
        s.dir.path(),
        "m.mutants",
        "probe: one call too many\n- i < n\n+ i <= n\n",
    );
    let (code, out, err) = s.review(&["--test-grants", &t, "--mutants", "0", "--mutations", &m]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            format!("  tested       mutants: 0 of 1 killed, 1 stopped by T's limits ({m} 0 of 1)"),
            format!("  error        mutants: {m}:1: the mutant was stopped by T's --calls 3 in probes, so no test could pass or fail on it"),
            "                 hint: raise T's --calls 3 (the limit named) so the mutant can finish".to_string(),
        ],
        "{out}"
    );
}

/// FILE reached through a symlinked directory inside NEW's tree is inside it, though its
/// canonical path is not.
#[test]
fn a_mutations_file_behind_a_symlink_in_new_is_inside() {
    let s = Sides::new(BARE, PINNED);
    std::fs::create_dir(s.dir.path().join("outside")).unwrap();
    write(s.dir.path(), "outside/m.mutants", WRITTEN_SURVIVES);
    std::os::unix::fs::symlink(s.dir.path().join("outside"), s.dir.path().join("new/checks")).unwrap();
    let m = s.dir.path().join("new/checks/m.mutants");
    let m = m.to_str().unwrap();
    let (code, out, _) = s.review(&["--mutants", "0", "--mutations", m]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(
        mutant_lines(&out)[0],
        format!("  tested       mutants: 0 of 1 killed ({m} (inside NEW's tree) 0 of 1)")
    );
    assert!(
        out.contains(&format!("  mutations {m} sha256:")) && out.contains("(inside NEW's tree)\n"),
        "{out}"
    );
}

/// A helper only tests call is refused: a kill there pads the count and measures nothing `main`
/// does. An entry's header and its functions match `--entry ./worker.kio`.
#[test]
fn a_written_entry_main_does_not_reach_is_refused() {
    let app = format!(
        "{PINNED}\nfn helper(n: Int) -> Int {{ n + 1 }}\n\n#[test]\nfn helps() {{ assert_eq(helper(1), 2); }}\n"
    );
    let s = Sides::new(BARE, &app);
    write(
        s.dir.path(),
        "new/worker.kio",
        "fn deliver(n: Int) -> Bool { n < 300 }\n\nfn main() -> Int { if deliver(1) { 1 } else { 0 } }\n",
    );
    let m = write(
        s.dir.path(),
        "m.mutants",
        "helper: off by one\n- n + 1\n+ n + 2\n---\nworker.kio: deliver: any status\n- n < 300\n+ true\n",
    );
    let (code, out, err) = s.review(&["--entry", "./worker.kio", "--mutants", "0", "--mutations", &m]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            format!("  tested       mutants: 0 of 1 killed ({m} 0 of 1)"),
            format!(
                "  not checked  survived: {m}:5: {}/./worker.kio:1:30: ./worker.kio: deliver: `n < 300` -> `true`, ran 0 tests: \"any status\"",
                s.dir.path().join("new").display()
            ),
            format!("  error        mutants: {m}:1: helper is not reached from NEW's main"),
            "                 hint: name a function `main` reaches; a test or a helper only tests call is not one"
                .to_string(),
        ],
        "{out}"
    );
}

#[test]
fn test_grants_over_new_sources_are_refused() {
    let s = Sides::new(WRITES, WRITES);
    let root = s.dir.path();
    let new = root.join("new");
    std::os::unix::fs::symlink(&new, root.join("link")).unwrap();
    std::fs::create_dir(new.join("testdata")).unwrap();
    let refused = |dir: &Path, file: &str| {
        let t = write(root, "t.grants", &format!("--dir src={}:ro\n", dir.display()));
        let (code, out, err) = s.review(&["--test-grants", &t]);
        assert_eq!((code, out.as_str()), (2, ""), "{}: {err}", dir.display());
        assert_eq!(
            err,
            format!(
                "kio: --test-grants {t}: `--dir src={}:ro` holds NEW's source `{file}`; a test could read the code under review instead of running it\n  hint: grant a directory that holds no program file, e.g. `--dir data=testdata:ro` beside the program\n",
                dir.display()
            )
        );
    };
    // NEW's directory, an ancestor of it, and a symlink to it.
    refused(&new, &s.new);
    refused(root, &s.new);
    refused(&root.join("link"), &s.new);
    // A directory beside or inside NEW's that holds no source is granted.
    for dir in [root.join("old"), new.join("testdata")] {
        let t = write(root, "t.grants", &format!("--dir d={}:ro\n", dir.display()));
        let (code, out, err) = s.review(&["--test-grants", &t]);
        assert_ne!(code, 2, "{}: {out}{err}", dir.display());
    }
    // NEW's file is a symlink into another directory: that directory holds the source too.
    let real = root.join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::rename(&s.new, real.join("app.kio")).unwrap();
    std::os::unix::fs::symlink(real.join("app.kio"), &s.new).unwrap();
    refused(&real, &s.new);
    // A second hard link to NEW's source could sit in any granted directory.
    std::fs::hard_link(real.join("app.kio"), new.join("testdata/copy.kio")).unwrap();
    let old = root.join("old");
    let t = write(root, "t.grants", &format!("--dir d={}:ro\n", old.display()));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert_eq!(
        err,
        format!(
            "kio: --test-grants {t}: NEW's source `{}` has other hard links; one could be inside `--dir d={}:ro`\n  hint: give the source file one link (copy it), or leave the `--dir` out\n",
            s.new,
            old.display()
        )
    );
}

// T7: a side's example tests, a property's cases and a mutant's examples run on several threads
// when no test can see another's effects; the page is the one a single thread gives.

const CLAMP_OLD: &str = r#"fn clamp(n: Int) -> Int { if n < 0 { 0 } else if n > 100 { 100 } else { n } }

fn count(n: Int) -> Int { let mut i = 0; let mut s = 0; while i < n { s += i; i += 1; } s }

fn main() -> Int { clamp(count(3)) }

#[test]
fn high() { assert_eq(clamp(500), 99); }

#[test]
fn low() { assert_eq(clamp(-5), 0); }

#[test]
fn in_range(n: Int) { assert(clamp(n) >= 0 && clamp(n) <= 100, "range"); }
"#;

/// CLAMP_OLD capped at 99, with more examples, a property that discards, and one that fails.
const CLAMP_NEW: &str = r#"fn clamp(n: Int) -> Int { if n < 0 { 0 } else if n > 99 { 99 } else { n } }

fn count(n: Int) -> Int { let mut i = 0; let mut s = 0; while i < n { s += i; i += 1; } s }

fn main() -> Int { clamp(count(3)) }

#[test]
fn zero_stays() { assert_eq(clamp(0), 0); }

#[test]
fn high() { assert_eq(clamp(500), 99); }

#[test]
fn low() { assert_eq(clamp(-5), 0); }

#[test]
fn mid() { assert_eq(clamp(50), 50); }

#[test]
fn counts() { assert_eq(count(100), 4950); }

#[test]
fn in_range(n: Int) { assert(clamp(n) >= 0 && clamp(n) <= 99, "range"); }

#[test]
fn odd_ones(n: Int) { assume(n % 2 == 1); assert(clamp(n) <= 99, "odd"); }

#[test]
fn never_capped(n: Int) { assert(clamp(n) != 99, "capped"); }
"#;

/// `kio review` of `s` with `args`, on one thread when `serial` (`KIO_TEST_SERIAL`).
fn review_threads(s: &Sides, args: &[&str], serial: bool) -> (i32, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kio"));
    cmd.args(["review", &s.new, "--base", &s.old]).args(args);
    cmd.env("TMPDIR", s.dir.path().join("tmp"));
    if serial {
        cmd.env("KIO_TEST_SERIAL", "1");
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn threads_give_the_page_one_thread_gives() {
    let s = Sides::new(CLAMP_OLD, CLAMP_NEW);
    let (code, out) = review_threads(&s, &[], false);
    assert_eq!(code, 1, "{out}");
    let tests = Sides::section(&out, "Tests");
    for line in [
        "  not checked  old: 2 passed, 1 failed; the base fails its own tests",
        "  tested       new: 7 passed, 1 failed",
        "  error        FAIL never_capped  (4 cases compiled; seed 1)",
        "  not checked  failed in old: high",
    ] {
        assert!(tests.contains(&line.to_string()), "{line}\n{out}");
    }
    assert!(out.contains("odd_ones: 100 cases compiled; seed 1; "), "{out}");
    assert!(out.contains("  minimal input: n = 99"), "{out}");
    assert!(out.contains("killed by: "), "{out}");
    assert_eq!(review_threads(&s, &[], true), (code, out));
}

/// Each test fills a `Db` with 120 MB; SQLite's heap (256 MB) is the process's, so at
/// `--db-mb 200` only one run may hold a `Db` at a time, and every test passes as alone.
#[test]
fn runs_with_a_db_fit_sqlites_heap() {
    let fill = "fn fill(db: Db) -> Result<Int, DbErr> { db.exec(\"CREATE TABLE t (b BLOB)\", [])?; let mut i = 0; while i < 120 { db.exec(\"INSERT INTO t VALUES (zeroblob(1000000))\", [])?; i += 1; } Ok(i) }\n\nfn main() -> Int { 1 }\n";
    let tests: String = (1..=4)
        .map(|i| format!("\n#[test]\nfn fill{i}(db: Db) {{ assert_eq(fill(db), Ok(120)); }}\n"))
        .collect();
    let src = format!("{fill}{tests}");
    let s = Sides::new(&src, &src);
    let t = write(s.dir.path(), "t.grants", "--db-mb 200\n");
    let (code, out) = review_threads(&s, &["--test-grants", &t], false);
    assert_eq!(code, 0, "{out}");
    let tests = Sides::section(&out, "Tests");
    assert!(
        tests.contains(&"  tested       new: 4 passed, 0 failed".to_string()),
        "{out}"
    );
    assert!(
        tests.contains(&"  tested       old: 4 passed, 0 failed".to_string()),
        "{out}"
    );
    assert_eq!(review_threads(&s, &["--test-grants", &t], true), (code, out));
}

/// R1d: a feed aggregator in miniature. `feed.kio` is a module the entries share; `fetch.kio`
/// polls a feed over `Http`; `digest.kio` writes a day's digest from a `Db`, the day given per run.
const FEED: &str = r#"pub fn page_size(n: Int) -> Int { if n > 50 { 50 } else { n } }

pub fn ok(status: Int) -> Bool { status >= 200 && status < 300 }

pub fn fixture_status() -> Int { 200 }

#[test]
fn ok_statuses() { assert(ok(fixture_status()), "2xx"); assert(!ok(404), "404"); }
"#;

const FETCH: &str = r#"mod feed;

fn fetch(src: Http) -> Result<Bool, HttpErr> { Ok(feed::ok(src.send("GET", "/feed.xml", [], "".to_bytes(), 0)?.status)) }

fn main(src: Http) -> Result<Bool, HttpErr> { fetch(src) }

#[test]
fn fetches(src: Http) -> Result<(), HttpErr> { assert(fetch(src)?, "200"); Ok(()) }
"#;

/// FETCH sending an ETag, and a test that reads the request back (`--http-record`).
const FETCH_ETAG: &str = r#"mod feed;

fn fetch(src: Http) -> Result<Bool, HttpErr> {
  let r = src.send("GET", "/feed.xml", ["If-None-Match: \"v1\""], "".to_bytes(), 0)?;
  Ok(r.status == 304 || feed::ok(r.status))
}

fn main(src: Http) -> Result<Bool, HttpErr> { fetch(src) }

#[test]
fn fetches(src: Http) -> Result<(), HttpErr> { assert(fetch(src)?, "200"); Ok(()) }

#[test]
fn sends_the_etag(src: Http, sent: Dir) -> Result<(), HttpErr> {
  let _ = fetch(src)?;
  let req = sent.read("src-1").map_err(|_| HttpErr::Timeout)?.to_str();
  assert(req.contains("if-none-match: \"v1\""), "etag sent");
  Ok(())
}
"#;

const DIGEST: &str = r##"mod feed;

fn header(day: Str, n: Int) -> Str { "# " + day + " (" + n.to_str() + " items)\n" }

fn digest(db: Db, out: Dir, day: Str) -> Result<Int, Str> {
  let rows = db.query("SELECT title FROM items ORDER BY id LIMIT ?", [SqlValue::Int(feed::page_size(500))]).map_err(|_| "db")?;
  out.write(day + ".md", header(day, rows.len()).to_bytes()).map_err(|_| "write")?;
  Ok(rows.len())
}

fn main(db: Db, out: Dir, day: Value) -> Result<Int, Str> { digest(db, out, day.get()) }

#[test]
fn dated(day: Value) { assert_eq(header(day.get(), 0), "# 2026-11-20 (0 items)\n"); }

#[test]
fn caps_the_digest() { assert_eq(feed::page_size(500), 50); }
"##;

/// A new entry: a page of items from a `Db`, its size from FEED.
const API: &str = r#"mod feed;

fn listing(db: Db, limit: Int) -> Result<Int, DbErr> {
  let rows = db.query("SELECT id FROM items ORDER BY id LIMIT ?", [SqlValue::Int(feed::page_size(limit))])?;
  Ok(rows.len())
}

fn main(db: Db, limit: Value) -> Result<Int, DbErr> { listing(db, limit.get().parse_int().unwrap_or(20)) }

#[test]
fn lists_a_page(db: Db) -> Result<(), DbErr> {
  db.exec("CREATE TABLE items (id INTEGER)", [])?;
  db.exec("INSERT INTO items VALUES (1), (2), (3)", [])?;
  assert_eq(listing(db, 2)?, 2);
  Ok(())
}
"#;

/// Each `(path, text)` written under a directory of its own, with `tmp/` for kio's temporary files.
fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for d in ["old", "new", "tmp"] {
        std::fs::create_dir(dir.path().join(d)).unwrap();
    }
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
}

/// `(exit code, stdout, stderr)` of `kio review args..` run in `dir` (paths relative to it), on
/// one thread when `serial` (`KIO_TEST_SERIAL`).
fn review_in(dir: &Path, args: &[&str], serial: bool) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kio"));
    cmd.arg("review")
        .args(args)
        .current_dir(dir)
        .env("TMPDIR", dir.join("tmp"));
    if serial {
        cmd.env("KIO_TEST_SERIAL", "1");
    }
    let out = cmd.output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (code, stdout) = (out.status.code().unwrap(), text(&out.stdout));
    exit_matches(&[&["review"], args].concat(), code, &stdout);
    (code, stdout, text(&out.stderr))
}

/// R1d1: an entry OLD has no file for is reviewed against OLD's directory: its modules by
/// qualified name, their tests run as the base's. FEED is unchanged, so `feed::page_size` is
/// neither changed nor mutated, and `feed::ok_statuses` is not added.
#[test]
fn a_new_entry_is_compared_with_its_directorys_modules() {
    let t = tree(&[
        ("old/feed.kio", FEED),
        ("old/fetch.kio", FETCH),
        ("new/feed.kio", FEED),
        ("new/fetch.kio", FETCH),
        ("new/api.kio", API),
    ]);
    let args = ["new/api.kio", "--base", "old/api.kio"];
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  not checked  new entry: old/api.kio has no file",
            "  enforced     + db: Db (query)",
            "  reaches        query in listing",
            "  enforced     + limit: Value (get)",
            "  reaches        get in main",
        ]
    );
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            DEFAULT_GRANTS,
            "  tested       old: 1 passed, 0 failed",
            "  tested       new: 2 passed, 0 failed",
            "  tested       added: lists_a_page",
            "  not checked  changed, reached by no test: main",
            "  tested       mutants: 1 of 1 killed (generated at seed 1: 2 drawn of 2 sites, 1 did not check)",
            "  tested       killed by: lists_a_page 1",
        ],
        "{out}"
    );
    assert_eq!(
        Sides::section(&out, "Not checked")[..3],
        [
            "  not checked  db: Db query: the SQL text and what it changes",
            "  derived        listing: \"SELECT id FROM items ORDER BY id LIMIT ?\"",
            "  not checked  listing: db (new entry)",
        ]
    );
    let identity = Sides::section(&out, "Identity");
    for line in [
        "  old old/api.kio absent".to_string(),
        format!("  old old/feed.kio sha256:{}", sha(FEED.as_bytes())),
        format!("  new new/feed.kio sha256:{}", sha(FEED.as_bytes())),
    ] {
        assert!(identity.contains(&line), "{line}\n{out}");
    }
    assert!(!out.contains("page_size"), "{out}");
    let (_, out, _) = review_in(t.path(), &[&args[..], &["--mutants", "0", "--json"]].concat(), false);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["authority"]["new_entry"], true);
    assert_eq!(
        v["identity"]["old"][0],
        serde_json::json!({"path": "old/api.kio", "sha256": null})
    );
    // A directory OLD lacks stays an error.
    let (code, out, err) = review_in(t.path(), &["new/api.kio", "--base", "gone/api.kio"], false);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.contains("gone/api.kio: cannot read"), "{err}");
}

/// The change across entries: FEED's page size raised (only DIGEST's `main` and tests reach it),
/// its test fixture changed, FETCH sending an ETag with a test of it that needs `--http-record`,
/// the fake feed and FETCH's grants changed, DIGEST's grants new.
fn across() -> tempfile::TempDir {
    let feed_new = FEED
        .replace("n > 50 { 50 }", "n > 100 { 100 }")
        .replace("{ 200 }", "{ 204 }");
    let digest_new = DIGEST.replace("page_size(500), 50)", "page_size(500), 100)");
    tree(&[
        ("old/feed.kio", FEED),
        ("old/fetch.kio", FETCH),
        ("old/digest.kio", DIGEST),
        ("old/feed.http", "GET /feed.xml\n200\n"),
        ("old/fetch.grants", "--http src=https://feeds.example.org\n"),
        ("new/feed.kio", &feed_new),
        ("new/fetch.kio", FETCH_ETAG),
        ("new/digest.kio", &digest_new),
        ("new/feed.http", "GET /feed.xml\n304\n---\nGET /feed.xml\n200\n"),
        (
            "new/fetch.grants",
            "--http src=https://feeds.example.org\n--timeout 30\n",
        ),
        (
            "new/digest.grants",
            "--db db=feeds.db:ro\n--dir out=digests\n--timeout 600\n",
        ),
        (
            "new/test.grants",
            "--http src=fake:new/feed.http\n--http-record src=sent\n",
        ),
        ("new/digest-test.grants", "--value day=2026-11-20\n"),
    ])
}

const ACROSS: [&str; 15] = [
    "new/fetch.kio",
    "--base",
    "old/fetch.kio",
    "--grants",
    "new/fetch.grants",
    "--test-grants",
    "new/test.grants",
    "--entry",
    "digest.kio",
    "--entry-grants",
    "new/digest.grants",
    "--value",
    "day=2026-11-20",
    "--entry-test-grants",
    "new/digest-test.grants",
];

/// A change controls T: a `--http-record` only NEW's tests take must not keep OLD's tests from
/// running (F1). OLD's run without it, so the removed test, the changed one and its fuel show,
/// and the page stays exit 3.
const HIDE_OLD: &str = r#"fn fetch(src: Http) -> Result<Bool, HttpErr> { Ok(src.send("GET", "/x", [], "".to_bytes(), 0)?.status == 200) }

fn work(n: Int) -> Int { if n > 10 { 10 } else { n } }

fn main(src: Http) -> Result<Bool, HttpErr> { fetch(src) }

#[test]
fn fetches(src: Http) -> Result<(), HttpErr> { assert(fetch(src)?, "200"); Ok(()) }

#[test]
fn caps() { assert_eq(work(50), 10); }

#[test]
fn small() { assert_eq(work(3), 3); }
"#;

const HIDE_NEW: &str = r#"fn fetch(src: Http) -> Result<Bool, HttpErr> { Ok(src.send("GET", "/x", [], "".to_bytes(), 0)?.status == 200) }

fn work(n: Int) -> Int { let mut i = 0; let mut acc = 0; while i < 2000 { acc = acc + i; i = i + 1; } if n > 100 { 100 } else { n } }

fn main(src: Http) -> Result<Bool, HttpErr> { fetch(src) }

#[test]
fn fetches(src: Http) -> Result<(), HttpErr> { assert(fetch(src)?, "200"); Ok(()) }

#[test]
fn sends(src: Http, sent: Dir) -> Result<(), HttpErr> { let _ = fetch(src)?; assert(sent.read("src-1").is_ok(), "recorded"); Ok(()) }

#[test]
fn small() { assert_eq(work(3), 3); }
"#;

#[test]
fn a_record_only_new_tests_take_hides_no_old_test() {
    let t = tree(&[
        ("old/app.kio", HIDE_OLD),
        ("new/app.kio", HIDE_NEW),
        ("new/f.http", "GET /x\n200\n"),
        ("new/t.grants", "--http src=fake:new/f.http\n--http-record src=sent\n"),
    ]);
    let args = [
        "new/app.kio",
        "--base",
        "old/app.kio",
        "--test-grants",
        "new/t.grants",
        "--mutants",
        "0",
    ];
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            "  tested       grants: new/t.grants (src answered from new/f.http)",
            "  tested       old: 3 passed, 0 failed",
            "  tested       new: 3 passed, 0 failed",
            "  tested       old: tests run without --http-record src=sent (no old test takes its Dir)",
            "  tested       added: sends",
            "  not checked  removed: caps",
            "  not checked  changed test: small (reaches changed work)",
        ],
        "{out}"
    );
    // The fuel row of the changed test (numbers differ under the test heap).
    let row = &Sides::section(&out, "Resources")[0];
    assert!(
        row.starts_with("  measured     small: fuel ") && row.contains(" -> "),
        "{out}"
    );
}

/// F3: a module's test that runs in another suite on the other side (here FETCH loads FEED only
/// in NEW, so its test moves from DIGEST's suite to the root's) is the same test: neither
/// removed nor added.
#[test]
fn a_shared_test_that_moves_suites_is_the_same_test() {
    let feed = "pub fn ok(s: Int) -> Bool { s == 200 }\n#[test]\nfn ok_t() { assert(ok(200), \"ok\"); }\n";
    let digest = "mod feed;\nfn main() -> Int { if feed::ok(200) { 1 } else { 0 } }\n#[test]\nfn d_t() { assert(feed::ok(200), \"x\"); }\n";
    let t = tree(&[
        ("old/feed.kio", feed),
        ("old/digest.kio", digest),
        ("old/fetch.kio", "fn main() -> Int { 1 }\n#[test]\nfn root_t() { assert_eq(1, 1); }\n"),
        ("new/feed.kio", feed),
        ("new/digest.kio", digest),
        (
            "new/fetch.kio",
            "mod feed;\nfn main() -> Int { if feed::ok(200) { 1 } else { 0 } }\n#[test]\nfn root_t() { assert_eq(1, 1); }\n",
        ),
    ]);
    let args = [
        "new/fetch.kio",
        "--base",
        "old/fetch.kio",
        "--entry",
        "digest.kio",
        "--mutants",
        "0",
    ];
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            DEFAULT_GRANTS,
            "  tested       old: 3 passed, 0 failed",
            "  tested       new: 3 passed, 0 failed",
            "  not checked  changed, reached by no test: main",
        ],
        "{out}"
    );
}

/// R1e2: a shared test paired across suites is named one way, `failed in old:` too.
#[test]
fn a_paired_test_that_fails_in_old_is_named_as_paired() {
    let feed = "pub fn ok(s: Int) -> Bool { s == 200 }\n#[test]\nfn ok_t() { assert(ok(201), \"ok\"); }\n";
    let digest = "mod feed;\nfn main() -> Int { if feed::ok(200) { 1 } else { 0 } }\n#[test]\nfn d_t() { assert(feed::ok(200), \"x\"); }\n";
    let t = tree(&[
        ("old/feed.kio", feed),
        ("old/digest.kio", digest),
        ("old/fetch.kio", "fn main() -> Int { 1 }\n#[test]\nfn root_t() { assert_eq(1, 1); }\n"),
        ("new/feed.kio", feed),
        ("new/digest.kio", digest),
        (
            "new/fetch.kio",
            "mod feed;\nfn main() -> Int { if feed::ok(200) { 1 } else { 0 } }\n#[test]\nfn root_t() { assert_eq(1, 1); }\n",
        ),
    ]);
    let args = [
        "new/fetch.kio",
        "--base",
        "old/fetch.kio",
        "--entry",
        "digest.kio",
        "--mutants",
        "0",
    ];
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 1, "{out}{err}");
    // OLD runs FEED's test in DIGEST's suite, NEW in the root's: one name on every line.
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            DEFAULT_GRANTS,
            "  not checked  old: 2 passed, 1 failed; the base fails its own tests",
            "  tested       new: 2 passed, 1 failed",
            "  not checked  changed, reached by no test: main",
            "  error        FAIL feed::ok_t",
            "                 new/feed.kio:3:13: assertion failed: ok",
            "  not checked  failed in old: feed::ok_t",
        ],
        "{out}"
    );
}

/// R1e3: a written mutant of a shared module that does not check in an entry's program (it
/// calls a module only the root declares) says that entry's tests did not run.
#[test]
fn a_mutant_that_does_not_check_in_an_entry_is_said() {
    let feed = "pub fn size(n: Int) -> Int { n + 1 }\n";
    let root = "mod feed;\nmod extra;\nfn main() -> Int { feed::size(1) }\n#[test]\nfn r_t() { assert(feed::size(1) > 0, \"positive\"); }\n";
    let digest = "mod feed;\nfn main() -> Int { feed::size(2) }\n#[test]\nfn d_t() { assert_eq(feed::size(2), 3); }\n";
    let extra = "pub fn one() -> Int { 1 }\n";
    let t = tree(&[
        ("old/feed.kio", feed),
        ("old/extra.kio", extra),
        ("old/fetch.kio", root),
        ("old/digest.kio", digest),
        ("new/feed.kio", feed),
        ("new/extra.kio", extra),
        ("new/fetch.kio", root),
        ("new/digest.kio", digest),
        ("s.mutants", "feed::size: off by one\n- n + 1\n+ n + extra::one() + 1\n"),
    ]);
    let args = [
        "new/fetch.kio",
        "--base",
        "old/fetch.kio",
        "--entry",
        "digest.kio",
        "--mutants",
        "0",
        "--mutations",
        "s.mutants",
    ];
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Tests")[3..],
        [
            "  tested       mutants: 0 of 1 killed (s.mutants 0 of 1)",
            "  not checked  survived: s.mutants:1: new/feed.kio:1:30: feed::size: `n + 1` -> `n + extra::one() + 1`, ran 1 test: \"off by one\"",
            "  not checked  mutants: s.mutants:1: new/feed.kio:1:30: feed::size: does not check in digest.kio's program, so 1 test there did not run: unknown module `extra`",
        ],
        "{out}"
    );
    let (_, out, _) = review_in(t.path(), &[&args[..], &["--json"]].concat(), false);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["mutants"]["rows"][0]["did_not_check_in"],
        serde_json::json!([{"program": "digest.kio", "tests": 1, "error": "unknown module `extra`"}])
    );
}

/// F2: a changed function of a module two entries share is mutated against every entry's tests
/// that reach it, each in its own program: which entry is the root does not change the kills.
#[test]
fn shared_mutants_do_not_depend_on_which_entry_is_the_root() {
    let feed = |n: &str| format!("pub fn page_size(n: Int) -> Int {{ if n > {n} {{ {n} }} else {{ n }} }}\n");
    let strong = |n: &str| {
        format!("mod feed;\nfn main() -> Int {{ feed::page_size(500) }}\n#[test]\nfn strong() {{ assert_eq(feed::page_size(500), {n}); assert_eq(feed::page_size(101), {n}); assert_eq(feed::page_size(5), 5); }}\n")
    };
    let weak = "mod feed;\nfn main() -> Int { feed::page_size(5) }\n#[test]\nfn weak() { assert(feed::page_size(5) > 0, \"positive\"); }\n";
    let t = tree(&[
        ("old/feed.kio", &feed("50")),
        ("old/digest.kio", &strong("50")),
        ("old/fetch.kio", weak),
        ("new/feed.kio", &feed("100")),
        ("new/digest.kio", &strong("100")),
        ("new/fetch.kio", weak),
    ]);
    let kills = |root: &str, entry: &str| {
        let (new, old) = (format!("new/{root}"), format!("old/{root}"));
        let (_, out, err) = review_in(t.path(), &[&new, "--base", &old, "--entry", entry], false);
        let lines: Vec<String> = Sides::section(&out, "Tests")
            .into_iter()
            .filter(|l| l.contains("mutants:") || l.contains("survived:"))
            .collect();
        assert!(!lines.is_empty(), "{out}{err}");
        let by = Sides::section(&out, "Tests")
            .into_iter()
            .find(|l| l.contains("killed by:"))
            .unwrap_or_default();
        (lines, by.replace("digest.kio: ", ""))
    };
    let (a, by_a) = kills("fetch.kio", "digest.kio");
    let (b, by_b) = kills("digest.kio", "fetch.kio");
    assert_eq!(a, b);
    assert_eq!(by_a, by_b);
    assert_eq!(by_a, "  tested       killed by: strong 2");
}

/// R1d3, 4, 6, 7: one review of a change to two entries and their shared module.
#[test]
fn a_change_across_entries() {
    let t = across();
    let (code, out, err) = review_in(t.path(), &ACROSS, false);
    // Exit 3: both grants files add lines (RV7).
    assert_eq!(code, 3, "{out}{err}");
    // A grant per run on the binds line; a new grants file's limit; a changed one's.
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  enforced     no change in authority",
            "  enforced     fetch.grants: + --timeout 30",
            "  enforced     --grants new/fetch.grants binds new/fetch.kio's main: src=https://feeds.example.org",
            "  enforced     digest.kio: no change in authority",
            "  enforced     digest.kio: digest.grants: new file",
            "  enforced     digest.kio: digest.grants: + --timeout 600",
            "  enforced     digest.kio: --entry-grants new/digest.grants binds new/digest.kio's main: db=feeds.db:ro, out=digests, day=2026-11-20 (command line)",
        ],
        "{out}"
    );
    // DIGEST's tests run under their own grants, merged; FEED's test runs once. OLD's FETCH
    // tests run without the record, and its `fetches` fails on the changed fake.
    let fetch = r#"  not checked  survived: generated: new/fetch.kio:4:82: fetch: `0` -> `1` in `..."v1\\""], "".to_bytes(), 0)?;`"#;
    let gt = "  not checked  survived: generated: new/feed.kio:1:40: digest.kio: feed::page_size: `>` -> `>=` in `...e(n: Int) -> Int { if n > 100 { 100 } else { n }...`";
    let cap = "  not checked  survived: generated: new/feed.kio:1:42: digest.kio: feed::page_size: `100` -> `101` in `...n: Int) -> Int { if n > 100 { 100 } else { n } }`";
    assert_eq!(
        Sides::section(&out, "Tests"),
        [
            "  tested       grants: new/test.grants (src answered from new/feed.http)",
            "  tested       digest.kio: grants: new/digest-test.grants",
            "  not checked  old: 3 passed, 1 failed; the base fails its own tests",
            "  tested       new: 5 passed, 0 failed",
            "  tested       old: tests run without --http-record src=sent (no old test takes its Dir)",
            "  tested       added: sends_the_etag",
            "  not checked  changed test: feed::ok_statuses (reaches changed feed::fixture_status)",
            "  not checked  changed test: fetches (reaches changed fetch)",
            "  not checked  changed test: digest.kio: caps_the_digest (its body changed; reaches changed feed::page_size)",
            "  not checked  failed in old: fetches",
            "  tested       mutants: 7 of 10 killed (generated at seed 1: 11 drawn of 11 sites, 1 did not check)",
            "  tested       killed by: fetches 6, digest.kio: caps_the_digest 1",
            fetch,
            &caret(fetch, "0)?;`", "0"),
            gt,
            &caret(gt, "n > 100 {", ">"),
            cap,
            &caret(cap, "100 { 100 } else { n } }`", "100"),
            "  not checked  1 changed function not mutated: reached by no `main` (feed::fixture_status)",
        ],
        "{out}"
    );
    // `:ro` reads; the fake's change is counted.
    assert_eq!(
        Sides::section(&out, "Not checked"),
        [
            "  not checked  src: Http send GET: the paths, headers and bodies sent",
            "  not checked  fetch: src (changed)",
            "  not checked  digest.kio: db: Db query: the SQL text and what it reads",
            "  not checked  digest.kio: out: Dir write: what is written or removed",
            "  not checked  digest.kio: feed::page_size: db, out (changed)",
            "  not checked  src: Http: tests ran against new/feed.http, not a server; the real endpoint's answers are untested",
            "  not checked  fake new/feed.http changed (+3 -0 lines)",
            SAME_AUTHOR,
        ],
        "{out}"
    );
    let identity = Sides::section(&out, "Identity");
    for line in [
        format!("  old test fake old/feed.http sha256:{}", sha(b"GET /feed.xml\n200\n")),
        format!(
            "  digest.kio: entry test grants new/digest-test.grants sha256:{}",
            sha(b"--value day=2026-11-20\n")
        ),
    ] {
        assert!(identity.contains(&line), "{line}\n{out}");
    }
    assert_eq!(review_in(t.path(), &ACROSS, true), (code, out, err));
}

/// R1d3: without `--entry-test-grants` an entry's tests run under `--test-grants`: here DIGEST's
/// `dated` lacks its `day` (T's record binds per test, T8, so the rest run).
#[test]
fn an_entrys_tests_default_to_the_test_grants() {
    let t = across();
    let args = [&ACROSS[..13], &["--mutants", "0"]].concat();
    let (code, out, _) = review_in(t.path(), &args, false);
    assert_eq!(code, 1, "{out}");
    let tests = Sides::section(&out, "Tests");
    let at = tests.iter().position(|l| l == "  error        FAIL digest.kio: dated");
    assert!(at.is_some(), "{out}");
    assert_eq!(
        tests[at.unwrap() + 1],
        "                 test `dated` needs `day: Value`",
        "{out}"
    );
}

/// An entry's tests' grants are held to T's rules: no writable `--dir`.
#[test]
fn entry_test_grants_refuse_a_writable_dir() {
    let t = across();
    write(t.path(), "new/w.grants", "--dir scratch=scratch\n");
    let args = [&ACROSS[..14], &["new/w.grants", "--mutants", "0"]].concat();
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(
        err.contains(
            "--entry-test-grants new/w.grants: `--dir scratch=scratch` would carry OLD's test writes into NEW's"
        ),
        "{err}"
    );
}

/// RT3a: `not_checked.fakes` holds every tests' grants file's fakes, an entry's with its name.
#[test]
fn an_entrys_fakes_are_in_the_json() {
    let t = across();
    write(
        t.path(),
        "new/digest-test.grants",
        "--value day=2026-11-20\n--http feed=fake:new/feed.http\n",
    );
    let args = [&ACROSS[..], &["--mutants", "0", "--json"]].concat();
    let (_, out, err) = review_in(t.path(), &args, false);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
    assert_eq!(
        v["not_checked"]["fakes"],
        serde_json::json!([
            {"entry": null, "grant": "src", "path": "new/feed.http"},
            {"entry": "digest.kio", "grant": "feed", "path": "new/feed.http"}
        ])
    );
    let changed =
        |e: serde_json::Value| serde_json::json!({"entry": e, "path": "new/feed.http", "added": 3, "removed": 0});
    assert_eq!(
        v["not_checked"]["fakes_changed"],
        serde_json::json!([
            changed(serde_json::json!(null)),
            changed(serde_json::json!("digest.kio"))
        ])
    );
}

/// F5: a written mutant of an entry whose tests do not run is said, not dropped.
#[test]
fn a_written_mutant_of_an_entry_whose_tests_do_not_run_is_said() {
    let t = across();
    write(t.path(), "new/l.grants", "--listen 127.0.0.1:1\n");
    write(
        t.path(),
        "d.mutants",
        "digest.kio: digest: no page cap\n- feed::page_size(500)\n+ 500\n",
    );
    let args = [
        &ACROSS[..14],
        &["new/l.grants", "--mutants", "0", "--mutations", "d.mutants"],
    ]
    .concat();
    let (code, out, err) = review_in(t.path(), &args, false);
    assert_eq!(code, 1, "{out}{err}");
    let line = "  not checked  mutants: d.mutants:1: digest.kio's tests do not run, so its mutant did not run";
    assert!(Sides::section(&out, "Tests").contains(&line.to_string()), "{out}");
}

/// F6: a new entry's base in NEW's own directory compares NEW with its own modules: said.
#[test]
fn a_new_entry_base_in_news_directory_is_said() {
    let t = tree(&[("new/feed.kio", FEED), ("new/api.kio", API)]);
    let (_, out, err) = review_in(
        t.path(),
        &["new/api.kio", "--base", "new/./gone.kio", "--mutants", "0"],
        false,
    );
    assert_eq!(
        Sides::section(&out, "Authority")[..2],
        [
            "  not checked  new entry: new/./gone.kio has no file",
            "  not checked  new entry: new/./gone.kio shares NEW's directory; its modules are NEW's own",
        ],
        "{out}{err}"
    );
}

/// R1d4: a grant flag goes right after the grants file it adds to.
#[test]
fn grant_flags_follow_a_grants_file() {
    let t = across();
    for args in [
        &["new/fetch.kio", "--base", "old/fetch.kio", "--value", "day=1"][..],
        &[
            "new/fetch.kio",
            "--base",
            "old/fetch.kio",
            "--entry",
            "digest.kio",
            "--value",
            "day=1",
        ],
        &[
            "new/fetch.kio",
            "--base",
            "old/fetch.kio",
            "--grants",
            "new/fetch.grants",
            "--seed",
            "2",
            "--value",
            "day=1",
        ],
    ] {
        let (code, out, err) = review_in(t.path(), args, false);
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}");
        assert!(
            err.contains("`--value day=1` is a grant: give it right after the grants file it adds to"),
            "{err}"
        );
        assert!(err.contains("hint: `--grants app.grants --value ..`"), "{err}");
    }
    // As `kio run` takes them: a limit the file sets once cannot be given again.
    let args = [&ACROSS[..5], &["--timeout", "5", "--mutants", "0"]].concat();
    let (code, out, _) = review_in(t.path(), &args, false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("  error        --grants new/fetch.grants does not bind to new/fetch.kio's main:"),
        "{out}"
    );
}

/// R1f: `tests.changed_detail` says whether each changed test's own text changed (`own`) and
/// which changed functions it reaches besides itself (`reaches`).
#[test]
fn why_a_test_is_changed() {
    let old = "fn double(n: Int) -> Int { n * 2 }\n\nfn main() -> Int { double(1) }\n\n#[test]\nfn own() { assert_eq(double(2), 4); }\n\n#[test]\nfn solo() { assert(true, \"a\"); }\n\n#[test]\nfn via() { assert_eq(double(3), 6); }\n";
    let new = old
        .replace("n * 2", "n + n")
        .replace("double(2), 4", "double(5), 10")
        .replace("assert(true", "assert(1 == 1");
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&["--mutants", "0"]);
    assert_eq!(code, 0, "{out}{err}");
    let tests = Sides::section(&out, "Tests");
    let changed: Vec<&String> = tests.iter().filter(|l| l.contains("changed test:")).collect();
    assert_eq!(
        changed,
        [
            "  not checked  changed test: own (its body changed; reaches changed double)",
            "  not checked  changed test: solo (its body changed)",
            "  not checked  changed test: via (reaches changed double)",
        ],
        "{out}"
    );
    let (_, out, _) = s.review(&["--mutants", "0", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["changed"], serde_json::json!(["own", "solo", "via"]));
    assert_eq!(
        v["tests"]["changed_detail"],
        serde_json::json!([
            {"name": "own", "own": true, "reaches": ["double"]},
            {"name": "solo", "own": true, "reaches": []},
            {"name": "via", "own": false, "reaches": ["double"]},
        ])
    );
}

/// R1f: `resources.rows[].unchanged_code` marks a row whose test reaches no changed function,
/// constant or type (RT1c), as the page's `; unchanged code`.
#[test]
fn resource_rows_mark_unchanged_code() {
    let new = UNCHANGED_CODE
        .replace("= 10;", "= 1000;")
        .replace("{ 1 }", "{ let mut s = 0; for i in 0..100 { s += i; } s - 4949 }");
    let old = UNCHANGED_CODE;
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&["--mutants", "0", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rows: Vec<_> = (v["resources"]["rows"].as_array().unwrap().iter())
        .map(|r| (r["name"].clone(), r["unchanged_code"].clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (serde_json::json!("calls"), serde_json::json!(false)),
            (serde_json::json!("same"), serde_json::json!(false)),
        ]
    );
    assert!(v["resources"]["total"].get("unchanged_code").is_none());
}

/// R1f: exit 2 under `--json` prints `{errors, ok}` and no section: a usage error, and a
/// dependency edited without re-pinning `kio.deps` (kind `deps`).
#[test]
fn exit_2_prints_errors_and_ok() {
    let s = Sides::new(BARE, BARE);
    let (code, out, _) = kio(s.dir.path(), &["review", &s.new, "--json"]);
    assert_eq!(code, 2);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"ok": false, "errors": [{
            "kind": "usage", "message": "kio review needs the old program",
            "hint": "add `--base old.kio`; for a git revision, `git show REV:app.kio > old/app.kio` (guide, Reviewing a change)",
            "file": null, "line": null, "col": null,
        }]})
    );
    let app = "mod web;\n\nfn main() -> Int { web::one() }\n";
    let lib = "pub fn one() -> Int { 1 }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let sha = lang::digest::to_hex(&lang::digest::sha256(lib.as_bytes()));
    for side in ["old", "new"] {
        std::fs::create_dir(root.join(side).join("lib")).unwrap();
        write(root, &format!("{side}/lib/web.kio"), lib);
        write(
            root,
            &format!("{side}/kio.deps"),
            &format!("web lib/web.kio sha256:{sha}\n"),
        );
    }
    write(root, "new/lib/web.kio", "pub fn one() -> Int { 2 }\n");
    let (code, out, _) = s.review(&["--json"]);
    assert_eq!(code, 2, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["errors", "ok"]);
    assert_eq!(v["ok"], false);
    assert_eq!(v["errors"][0]["kind"], "deps", "{out}");
}

/// R1f: Identity hashes each side's `kio.deps` (`identity.kio_deps`) and lists every file under
/// NEW's directory the review read nothing of (`identity.unseen`), `.git` aside.
#[test]
fn identity_hashes_kio_deps_and_lists_unseen_files() {
    let app = "mod web;\n\nfn main() -> Int { web::one() }\n";
    let lib = "pub fn one() -> Int { 1 }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let sha = |t: &str| lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()));
    let pins = format!("web lib/web.kio sha256:{}\n", sha(lib));
    for side in ["old", "new"] {
        std::fs::create_dir(root.join(side).join("lib")).unwrap();
        write(root, &format!("{side}/lib/web.kio"), lib);
        write(root, &format!("{side}/kio.deps"), &pins);
        write(root, &format!("{side}/README.md"), "r\n");
    }
    for d in ["new/sub", "new/.git"] {
        std::fs::create_dir(root.join(d)).unwrap();
    }
    let test_sh = write(root, "new/test.sh", "#!/bin/sh\n");
    let db_py = write(root, "new/sub/db.py", "print(1)\n");
    write(root, "new/.git/HEAD", "ref: x\n");
    let (code, out, err) = s.review(&["--requirements", "README.md"]);
    assert_eq!(code, 0, "{out}{err}");
    let deps = |side: &str| root.join(side).join("kio.deps").display().to_string();
    let identity = Sides::section(&out, "Identity");
    for line in [
        format!("  old kio.deps {} sha256:{}", deps("old"), sha(&pins)),
        format!("  new kio.deps {} sha256:{}", deps("new"), sha(&pins)),
        format!("  new unseen {db_py}"),
        format!("  new unseen {test_sh}"),
    ] {
        assert!(identity.contains(&line), "{line}\n{out}");
    }
    assert_eq!(identity.iter().filter(|l| l.contains("unseen")).count(), 2, "{out}");
    let (_, out, _) = s.review(&["--requirements", "README.md", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let pin = |side: &str| serde_json::json!([{"path": deps(side), "sha256": sha(&pins)}]);
    assert_eq!(
        v["identity"]["kio_deps"],
        serde_json::json!({"old": pin("old"), "new": pin("new")})
    );
    assert_eq!(v["identity"]["unseen"], serde_json::json!([db_py, test_sh]));
    assert_eq!(v["identity"]["unseen_complete"], true);
    // Without `--requirements` the README is unseen too; a re-pin changes NEW's hash only.
    write(root, "new/kio.deps", &format!("# pinned again\n{pins}"));
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let readme = root.join("new/README.md").display().to_string();
    assert_eq!(v["identity"]["unseen"], serde_json::json!([readme, db_py, test_sh]));
    assert_ne!(v["identity"]["kio_deps"]["new"], pin("new"));
    assert_eq!(v["identity"]["kio_deps"]["old"], pin("old"));
    // RV6: OLD leaves the same README unseen; the others are not in OLD. A changed README is new.
    assert_eq!(v["identity"]["unseen_new"], serde_json::json!([db_py, test_sh]));
    write(root, "new/README.md", "r2\n");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["identity"]["unseen_new"], serde_json::json!([readme, db_py, test_sh]));
}

/// R1f: `tests.mutants.unmutated_changed` names each changed function that got no mutant and
/// why: no sites, not drawn, reached by no test, by no `main`.
#[test]
fn changed_functions_with_no_mutant() {
    let new = "fn id(n: Int) -> Int { n }\n\nfn big(n: Int) -> Bool { n > 5 }\n\nfn small(n: Int) -> Bool { n < 3 }\n\nfn fixture() -> Int { 7 }\n\nfn main() -> Int { if big(id(9)) && small(1) { 1 } else { 0 } }\n\n#[test]\nfn t() { assert(big(id(fixture())), \"big\"); assert(small(1), \"s\"); }\n";
    let s = Sides::new(BARE, new);
    let (code, out, err) = s.review(&["--mutants", "1", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let m = &v["tests"]["mutants"];
    assert_eq!(m["rows"][0]["function"], "small");
    assert_eq!(
        m["unmutated_changed"],
        serde_json::json!([
            {"function": "big", "reason": "not_drawn"},
            {"function": "fixture", "reason": "no_main"},
            {"function": "id", "reason": "no_sites"},
            {"function": "main", "reason": "no_test"},
        ])
    );
    assert_eq!(m["unmutated"], serde_json::json!(["fixture"]));
}

/// R1f: `kio check --grants` exits 1 for a grant that does not bind (missing or extra) and 2 for
/// one the host refuses as `kio run` does at startup; both `kind: grant`, as guide.md says.
#[test]
fn check_grants_exit_codes() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    let app = write(
        root,
        "new/h.kio",
        "fn main(h: Http) -> Int { let _ = h.send(\"POST\", \"/\", [], \"x\".to_bytes(), 1); 0 }\n",
    );
    for (grants, code, message) in [
        ("", 1, "no grant for `h: Http`"),
        (
            "--http h=https://x.example\n--http-methods h=POST\n--clock c\n",
            1,
            "grant `c` is not a parameter of `main`",
        ),
        (
            "--http h=https://x.example\n",
            2,
            "`h` sends POST but `--http h` grants only GET",
        ),
    ] {
        let g = write(root, "new/h.grants", grants);
        let (got, out, _) = kio(root, &["check", &app, "--grants", &g, "--json"]);
        assert_eq!(got, code, "{grants}{out}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["errors"][0]["kind"], "grant", "{out}");
        assert_eq!(v["errors"][0]["message"], message, "{out}");
    }
}

/// H67: a root that calls `lib::count`; the tests are in a test root, suite.kio, as board's.
const COUNTS_APP: &str = "mod lib;\n\nfn main() -> Int { lib::count(3) }\n";

/// `COUNTS_APP` and a test root on both sides, NEW's `lib::count` changed; `main` (e.g. `fn
/// main() {}`) appended to each suite.kio.
fn test_root_sides(main: &str) -> Sides {
    let s = Sides::new(COUNTS_APP, COUNTS_APP);
    let root = s.dir.path();
    let lib = |body: &str| {
        format!("pub fn count(n: Int) -> Int {{ let mut i = 0; let mut s = 0; while i < n {{ {body} i += 1; }} s }}\n")
    };
    write(root, "old/lib.kio", &lib("s += i;"));
    write(root, "new/lib.kio", &lib("s = s + i;"));
    let tests = "mod lib;\n\n#[test]\nfn counts() { assert_eq(lib::count(100), 4950); }\n";
    for side in ["old", "new"] {
        write(root, &format!("{side}/suite.kio"), &format!("mod tests;\n{main}"));
        write(root, &format!("{side}/tests.kio"), tests);
    }
    s
}

/// H67: a main-less test root as `--entry` gives the same tests, mutants and exit code as the
/// same suite with `fn main() {}`, and one Authority line in place of its authority.
#[test]
fn a_test_root_as_an_entry() {
    let with = test_root_sides("\nfn main() {}\n");
    let without = test_root_sides("");
    let (code, out, err) = with.review(&["--entry", "suite.kio"]);
    let (code2, out2, err2) = without.review(&["--entry", "suite.kio"]);
    assert_eq!((code, code2), (0, 0), "{out}{err}{out2}{err2}");
    let shown = |s: &Sides, out: &str| -> Vec<String> {
        let dir = s.dir.path().to_str().unwrap().to_string();
        Sides::section(out, "Tests")
            .iter()
            .map(|l| l.replace(&dir, "DIR"))
            .collect()
    };
    assert_eq!(shown(&with, &out), shown(&without, &out2));
    let tests = Sides::section(&out2, "Tests");
    assert!(tests.iter().any(|l| l.contains("tested       mutants: ")), "{out2}");
    assert_eq!(
        Sides::section(&out2, "Authority"),
        [
            "  enforced     no change in authority",
            "  derived      suite.kio: test root: no `main`, so no authority; its tests and mutants run",
        ]
    );
    let (_, out, _) = without.review(&["--entry", "suite.kio", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = &v["authority"]["entries"][0];
    assert_eq!((&e["entry"], &e["test_root"]), (&"suite.kio".into(), &true.into()));
    // No `main` binds a grants file.
    let root = without.dir.path();
    let g = write(root, "new/suite.grants", "");
    let (code, out, _) = without.review(&["--entry", "suite.kio", "--entry-grants", &g]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    let dir = root.display();
    assert_eq!(
        authority[2..],
        [
            format!("  error        suite.kio: --entry-grants {g}: {dir}/new/suite.kio is a test root, with no `main` to bind"),
            "                 hint: drop --entry-grants; its tests take `--entry-test-grants`".into(),
        ]
    );
}

/// H67: NEW's root may be a test root: its tests run; a file with neither `main` nor tests is
/// refused, the hint naming both.
#[test]
fn a_test_root_as_the_root() {
    let s = test_root_sides("");
    let root = s.dir.path();
    let (old, new) = (root.join("old/suite.kio"), root.join("new/suite.kio"));
    let (old, new) = (old.to_str().unwrap(), new.to_str().unwrap());
    let (code, out, err) = kio(&root.join("tmp"), &["review", new, "--base", old]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        ["  derived      test root: no `main`, so no authority; its tests and mutants run"]
    );
    let tests = Sides::section(&out, "Tests");
    assert!(
        tests.contains(&"  tested       new: 1 passed, 0 failed".to_string()),
        "{out}"
    );
    let unmutated = "  not checked  1 changed function not mutated: reached by no `main` (lib::count)";
    assert!(tests.contains(&unmutated.to_string()), "{out}");
    // OLD with `main`, NEW a test root: the change deleted the entry point (exit 1), as the root
    // and as an entry.
    write(root, "old/suite.kio", "mod tests;\n\nfn main() {}\n");
    let lost = format!("  error        the new program {new} lost its `main`");
    let hint = "                 hint: keep `fn main`; to review only a test suite, give it as `--entry suite.kio` beside a root with `main`";
    let (code, out, _) = kio(&root.join("tmp"), &["review", new, "--base", old]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(Sides::section(&out, "Authority"), [lost.clone(), hint.into()]);
    let (code, out, _) = s.review(&["--entry", "suite.kio"]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    let lost = lost.replace("error        ", "error        suite.kio: ");
    assert_eq!(authority[1..], [lost, hint.into()]);
    // OLD a test root, NEW with `main`: NEW's authority is all `+`.
    write(root, "old/suite.kio", "mod tests;\n");
    let gains = "mod tests;\n\nfn main(d: Dir) -> Result<Bytes, IoErr> { d.read(\"x\") }\n";
    write(root, "new/suite.kio", gains);
    let (code, out, _) = s.review(&["--entry", "suite.kio"]);
    assert_eq!(code, 3, "{out}");
    let authority = Sides::section(&out, "Authority");
    assert_eq!(authority[1], "  enforced     suite.kio: + d: Dir (read)", "{out}");
    write(root, "new/suite.kio", "mod tests;\n");
    for side in ["old", "new"] {
        write(
            root,
            &format!("{side}/none.kio"),
            "mod lib;\n\nfn helper() -> Int { lib::count(1) }\n",
        );
    }
    let (code, out, _) = s.review(&["--entry", "none.kio"]);
    assert_eq!(code, 1, "{out}");
    let authority = Sides::section(&out, "Authority");
    assert!(authority[2].contains("no `main` function"), "{out}");
    assert_eq!(
        authority[3],
        "                 hint: add `fn main() { .. }`; or tests: a root with tests and no `main` is a test root, whose tests and mutants run"
    );
}

/// H68: OLD of the `Db` statements test, `list` with one statement through a constant.
const STATEMENTS_OLD: &str = r#"const ALL: Str = "SELECT id FROM jobs";

fn list(db: Db, n: Int) -> Result<Int, DbErr> {
  let rows = db.query(ALL, [])?;
  if n > 3 {
    return Ok(0);
  }
  Ok(rows.len())
}

fn main(db: Db) -> Result<Int, DbErr> { list(db, 1) }

#[test]
fn lists(db: Db) -> Result<(), DbErr> {
  db.exec("CREATE TABLE jobs (id INTEGER)", [])?;
  assert_eq(list(db, 1)?, 0);
  assert_eq(list(db, 9)?, 0);
  Ok(())
}
"#;

/// NEW: `list` keeps its old lines and gains a literal, a built statement and a transaction (a
/// list of a literal and a built one); `clear` is new.
const STATEMENTS_NEW: &str = r#"const ALL: Str = "SELECT id FROM jobs";

fn list(db: Db, n: Int) -> Result<Int, DbErr> {
  let rows = db.query(ALL, [])?;
  if n > 3 {
    return Ok(0);
  }
  db.exec("UPDATE jobs SET id = id", [])?;
  let more = db.query("SELECT id FROM jobs WHERE id > " + n.to_str(), [])?;
  db.transaction(["DELETE FROM jobs WHERE id < 0", "DELETE FROM jobs WHERE id = " + n.to_str()], [[], []])?;
  Ok(rows.len() + more.len() + clear(db, 7)?)
}

fn clear(db: Db, k: Int) -> Result<Int, DbErr> {
  db.exec("DELETE FROM jobs WHERE id > ?", [SqlValue::Int(k + 1)])
}

fn main(db: Db) -> Result<Int, DbErr> { list(db, 1) }

#[test]
fn lists(db: Db) -> Result<(), DbErr> {
  db.exec("CREATE TABLE jobs (id INTEGER)", [])?;
  assert_eq(list(db, 1)?, 0);
  assert_eq(list(db, 9)?, 0);
  Ok(())
}
"#;

/// H68: `not_checked.methods[]` of a `Db` lists each changed function's statements: a literal, a
/// constant (its text), a built one (`dynamic`) and a transaction's list element by element; the
/// page shows them `derived`. Each generated mutant row says whether its line is OLD's
/// (`in_old`). H69: the constants list stays, empty; the constant is a mutant of its own.
#[test]
fn h68_statements_in_old_and_constants_users() {
    let s = Sides::new(STATEMENTS_OLD, STATEMENTS_NEW);
    // Exit 3: NEW gains `exec` and `transaction`.
    let (code, out, err) = s.review(&["--json", "--mutants", "500"]);
    assert_eq!(code, 3, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let db = &v["not_checked"]["methods"][0];
    assert_eq!(db["changed"], serde_json::json!(["clear", "list"]), "{db}");
    assert_eq!(
        db["statements"],
        serde_json::json!([
            {"function": "clear", "literals": ["DELETE FROM jobs WHERE id > ?"], "dynamic": 0},
            {"function": "list", "literals": ["SELECT id FROM jobs", "UPDATE jobs SET id = id", "DELETE FROM jobs WHERE id < 0"], "dynamic": 2},
        ])
    );
    let mutants = &v["tests"]["mutants"];
    assert_eq!(mutants["constants"], serde_json::json!([]));
    let rows = mutants["rows"].as_array().unwrap();
    assert!(
        rows.iter().any(|r| r["function"] == "ALL" && r["constant"] == true),
        "{mutants}"
    );
    let in_old = |f: &str, line: u64| {
        let row = rows.iter().find(|r| r["function"] == f && r["line"] == line);
        row.unwrap_or_else(|| panic!("no mutant of {f} at line {line}: {mutants}"))["in_old"].clone()
    };
    // `n > 3` is OLD's line; the `exec` is not; `clear` is new to NEW.
    assert_eq!(in_old("list", 5), true);
    assert_eq!(in_old("list", 8), false);
    assert_eq!(in_old("clear", 15), false);
    assert!(rows.iter().all(|r| r["in_old"].is_boolean()), "{mutants}");

    let (code, out, err) = s.review(&["--mutants", "0"]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Not checked")[..4],
        [
            "  not checked  db: Db exec, query, transaction: the SQL text and what it changes",
            "  derived        clear: \"DELETE FROM jobs WHERE id > ?\"",
            "  derived        list: \"SELECT id FROM jobs\", \"UPDATE jobs SET id = id\", \"DELETE FROM jobs WHERE id < 0\" .. and 2 built at run time",
            "  not checked  clear, list: db (changed)",
        ],
        "{out}"
    );
}

/// L53: a grant's new method reached through a capability-taking `fn` parameter (`via op`) is
/// attributed to the function named as the argument, not to the library that calls `op`.
#[test]
fn a_method_through_a_fn_parameter_names_its_function() {
    const WITH: &str = "fn with<T>(op: fn(Dir) -> Result<T, IoErr>, d: Dir) -> Result<T, IoErr> { op(d) }\n";
    let old =
        format!("{WITH}fn main(d: Dir) -> Result<(), IoErr> {{ with(|x| x.exists(\"a.txt\").map(|_| ()), d) }}\n");
    let new = format!(
        "{WITH}fn load(x: Dir) -> Result<(), IoErr> {{ let _ = x.read(\"a.txt\")?; Ok(()) }}
fn main(d: Dir) -> Result<(), IoErr> {{ with(load, d) }}\n"
    );
    let s = Sides::new(&old, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!(
        Sides::section(&out, "Authority"),
        [
            "  enforced     ~ d: Dir (+read -exists)",
            "  reaches        read in load"
        ],
        "{out}"
    );
    // The library's own line is unchanged on both sides: `with : d via op`.
    assert!(!out.contains("with:"), "{out}");
}

/// L53 review: a function reached only through an argument closure is attributed as one named
/// as the argument: the derivation names it, and the L32 "which call uses which" row appears.
#[test]
fn a_function_reached_through_a_closure_is_attributed() {
    const WITH: &str = "fn with<T>(op: fn(Dir) -> T, d: Dir) -> T { op(d) }\n";
    let helper = "fn helper(a: Dir) -> Int { match a.read(\"a.txt\") { Ok(b) => b.len(), Err(_) => 0 } }\n";
    let old = format!("{WITH}{helper}fn main(d: Dir) -> Int {{ with(|a| 1, d) }}\n");
    for arg in ["|a| helper(a)", "helper"] {
        let new = format!("{WITH}{helper}fn main(d: Dir) -> Int {{ with({arg}, d) }}\n");
        let s = Sides::new(&old, &new);
        let (code, out, err) = s.review(&[]);
        assert_eq!(code, 3, "{out}{err}");
        assert_eq!(
            Sides::section(&out, "Authority"),
            ["  enforced     ~ d: Dir (+read)", "  reaches        read in helper"],
            "{arg}: {out}"
        );
    }
    let rd = "fn rd(a: Dir) -> Int { match a.read(\"a.txt\") { Ok(b) => b.len(), Err(_) => 0 } }\n";
    let old = format!("{WITH}{rd}fn main(x: Dir, y: Dir) -> Int {{ 0 }}\n");
    for arg in ["|a| rd(a)", "rd"] {
        let new = format!("{WITH}{rd}fn main(x: Dir, y: Dir) -> Int {{ with({arg}, x) + with({arg}, y) }}\n");
        let s = Sides::new(&old, &new);
        let (_, out, _) = s.review(&[]);
        let row = "  not checked  rd: a from x, y; which call uses which is behaviour (changed: main)";
        assert!(
            Sides::section(&out, "Not checked").contains(&row.to_string()),
            "{arg}: {out}"
        );
        // RV6: the leaf row is new against OLD, and not against itself.
        for (old, want) in [(&old, true), (&new, false)] {
            let s = Sides::new(old, &new);
            let (_, out, _) = s.review(&["--json"]);
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            let rows = v["not_checked"]["methods"].as_array().unwrap();
            let leaf = rows
                .iter()
                .find(|r| r["leaf"] == "a")
                .unwrap_or_else(|| panic!("{out}"));
            assert_eq!(leaf["new"], want, "{arg}: {out}");
        }
    }
}

const H69_NEW: &str = r#"const LIMIT: Int = 10;

fn over(n: Int) -> Bool { n > LIMIT }

fn cap(n: Int) -> Int { if n > LIMIT { LIMIT } else { n } }

fn main() -> Int { if over(3) { cap(3) } else { 0 } }

#[test]
fn small() { assert(!over(3), "3"); }
"#;

/// H69: a constant a changed function reads is one site (`10` -> `11`), drawn once though two
/// functions read it, run on the tests reaching either; it survives with no boundary test and
/// is killed by one.
#[test]
fn h69_constants_are_mutated() {
    let s = Sides::new(BARE, H69_NEW);
    let (code, out, err) = s.review(&["--json", "--mutants", "500"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mutants = &v["tests"]["mutants"];
    let rows = mutants["rows"].as_array().unwrap();
    let limit: Vec<_> = rows.iter().filter(|r| r["constant"] == true).collect();
    assert_eq!(limit.len(), 1, "{mutants}");
    let (row, raised) = (limit[0], "`10` -> `11` in `const LIMIT: Int = 10;`");
    assert_eq!(
        (
            &row["function"],
            &row["from"],
            &row["to"],
            &row["description"],
            &row["killed_by"]
        ),
        (
            &"LIMIT".into(),
            &"10".into(),
            &"11".into(),
            &raised.into(),
            &serde_json::Value::Null
        ),
        "{mutants}"
    );
    assert!(
        rows.iter().filter(|r| r != &row).all(|r| r["constant"] == false),
        "{mutants}"
    );
    assert_eq!(mutants["constants"], serde_json::json!([]));
    let unmutated = mutants["unmutated_changed"].as_array().unwrap();
    assert!(unmutated.iter().all(|u| u["function"] != "LIMIT"), "{mutants}");
    let (_, out, _) = s.review(&[]);
    assert!(!out.contains("constants are not mutated"), "{out}");
    assert!(
        out.contains(&format!("survived: generated: {}:1:20: LIMIT: {raised}", s.new)),
        "{out}"
    );

    // A boundary test through `cap`, the other user, kills it.
    let pinned = format!("{H69_NEW}\n#[test]\nfn caps_at_ten() {{ assert_eq(cap(11), 10); }}\n");
    let s = Sides::new(BARE, &pinned);
    let (code, out, err) = s.review(&["--json", "--mutants", "500"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rows = v["tests"]["mutants"]["rows"].as_array().unwrap();
    let limit: Vec<_> = rows.iter().filter(|r| r["function"] == "LIMIT").collect();
    assert_eq!(limit.len(), 1, "{rows:?}");
    assert_eq!(limit[0]["killed_by"], "caps_at_ten", "{rows:?}");
}

const H69_BARE_OLD: &str = r#"const LIMIT: Int = 9;

const RATE: Float = 0.25;

fn over(n: Int) -> Bool { n > 5 }

fn loud() -> Int { LIMIT }

fn rate() -> Float { RATE }

fn main() -> Int { if over(3) && rate() > 0.0 { loud() } else { 0 } }

#[test]
fn small() { assert(!over(3), "3"); }

#[test]
fn positive() { assert(rate() > 0.0, "rate"); }
"#;

/// H69: a changed constant that gets no mutant is listed with its reason, as a function is:
/// `LIMIT` is read only on `main`'s untested path (`no_test`), `RATE` is a float (`no_sites`).
#[test]
fn h69_constants_without_a_mutant_are_listed() {
    let new = H69_BARE_OLD.replace("= 9;", "= 10;").replace("= 0.25;", "= 0.5;");
    let s = Sides::new(H69_BARE_OLD, &new);
    let (code, out, err) = s.review(&["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mutants = &v["tests"]["mutants"];
    assert_eq!(
        mutants["unmutated_changed"],
        serde_json::json!([
            {"function": "LIMIT", "reason": "no_test", "constant": true},
            {"function": "RATE", "reason": "no_sites", "constant": true},
        ]),
        "{mutants}"
    );
    assert_eq!(mutants["sites"], 0, "{mutants}");
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        mutant_lines(&out),
        [
            "  not checked  constants not mutated, reached by no test: LIMIT",
            "  not checked  constants not mutated, no edit applies (a float or \"\"): RATE",
        ],
        "{out}"
    );
}

const DETAIL_NEW: &str = r#"fn status(auth: Str, body: Str) -> Int {
    if body.len() > 8192 { 413 } else if auth == "token" { 200 } else { 401 }
}
fn reason(body: Str) -> Str { if body.len() > 8192 { "body over 8192 bytes" } else { "ok" } }
fn main() {}

#[test]
fn unauthorized() {
    // "not a literal" 999
    assert_eq(status("nope", ""), 401);
    assert(reason("a\"b\n") == "ok", "short body");
    assert_eq(-1, -1);
    assert(status("token", "") > 0, "a status");
}

#[test]
fn too_large() {
    let mut body = "";
    let mut i = 0;
    while i < 8193 {
        body = body + "x";
        i += 1;
    }
    assert_eq(reason(body), "body over 8192 bytes");
}
"#;

#[test]
fn h72_tests_detail_lists_literals_and_asserts() {
    let s = Sides::new("fn main() {}\n", DETAIL_NEW);
    let (_, out, err) = s.review(&["--json", "--mutants", "0"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let tests = &v["tests"];
    assert_eq!(tests["detail_asserts"], "call_sites", "{tests}");
    assert_eq!(
        tests["detail"],
        serde_json::json!([
            {
                "name": "too_large",
                "literals": ["", 0, 8193, "x", 1, "body over 8192 bytes"],
                "asserts": [{"call": "assert_eq", "expected": "body over 8192 bytes"}],
            },
            {
                "name": "unauthorized",
                "literals": ["nope", "", 401, "a\"b\n", "ok", "short body", -1, "token", 0, "a status"],
                "asserts": [
                    {"call": "assert_eq", "expected": 401},
                    {"call": "assert", "expected": "ok"},
                    {"call": "assert_eq", "expected": -1},
                    {"call": "assert", "expected": null},
                ],
            },
        ]),
        "{tests}"
    );
}

/// H76: a changed function is named one way in every `--json` field that names one: the root's
/// bare, a module's `mod::name`, an `--entry` program's `PROG: name`.
#[test]
fn a_function_is_named_one_way_in_every_field() {
    let app = |n: &str| {
        format!(
            "mod lib;\n\nfn save(d: Dir, n: Int) -> Result<(), IoErr> {{ if n > {n} {{ d.write(\"a\", \"x\".to_bytes()) }} else {{ Ok(()) }} }}\n\n\
             fn main(d: Dir) -> Result<(), IoErr> {{ if lib::quiet(1) {{ Ok(()) }} else if lib::big(5) {{ save(d, 1) }} else {{ Ok(()) }} }}\n\n\
             #[test]\nfn saves(d: Dir) {{ assert(lib::big(5), \"big\"); let _ = save(d, 1); }}\n"
        )
    };
    let lib =
        |n: &str| format!("pub fn big(n: Int) -> Bool {{ n > {n} }}\n\npub fn quiet(n: Int) -> Bool {{ n == {n} }}\n");
    let worker = |n: &str| {
        format!(
            "fn deliver(d: Dir, n: Int) -> Result<(), IoErr> {{ if n < {n} {{ d.write(\"b\", \"y\".to_bytes()) }} else {{ Ok(()) }} }}\n\n\
             fn quiet(n: Int) -> Bool {{ n == {n} }}\n\n\
             fn main(d: Dir) -> Result<(), IoErr> {{ if quiet(1) {{ Ok(()) }} else {{ deliver(d, 1) }} }}\n\n\
             #[test]\nfn delivers(d: Dir) {{ let _ = deliver(d, 1); }}\n"
        )
    };
    let s = Sides::new(&app("0"), &app("1"));
    let root = s.dir.path();
    for (side, n) in [("old", "2"), ("new", "3")] {
        write(root, &format!("{side}/lib.kio"), &lib(n));
        write(root, &format!("{side}/worker.kio"), &worker(&format!("{n}00")));
    }
    let m = write(
        root,
        "m.mutants",
        "worker.kio: deliver: any status\n- n < 300\n+ true\n",
    );
    let args = ["--entry", "worker.kio", "--mutants", "50", "--mutations", &m, "--json"];
    let (_, out, err) = s.review(&args);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let strs = |v: &serde_json::Value| -> Vec<String> {
        let mut out: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect();
        out.sort();
        out.dedup();
        out
    };
    let field = |rows: &serde_json::Value, k: &str| -> Vec<String> {
        strs(&rows.as_array().unwrap().iter().map(|r| r[k].clone()).collect())
    };
    let methods = &v["not_checked"]["methods"];
    let changed: Vec<String> = strs(
        &(methods.as_array().unwrap().iter())
            .flat_map(|r| r["changed"].as_array().unwrap().clone())
            .collect(),
    );
    assert_eq!(changed, ["save", "worker.kio: deliver"], "{out}");
    let mutants = &v["tests"]["mutants"];
    assert_eq!(
        field(&mutants["rows"], "function"),
        ["lib::big", "save", "worker.kio: deliver"],
        "{out}"
    );
    let written: Vec<_> = (mutants["rows"].as_array().unwrap().iter())
        .filter(|r| r["written"] == true)
        .collect();
    assert_eq!(written.len(), 1, "{out}");
    assert_eq!(written[0]["function"], "worker.kio: deliver");
    let reaches: Vec<String> = strs(
        &(v["tests"]["changed_detail"].as_array().unwrap().iter())
            .flat_map(|r| r["reaches"].as_array().unwrap().clone())
            .collect(),
    );
    assert_eq!(reaches, ["lib::big", "save", "worker.kio: deliver"], "{out}");
    let quiet = ["lib::quiet", "worker.kio: quiet"];
    assert_eq!(field(&v["tests"]["unreached_changed"], "function"), quiet, "{out}");
    assert_eq!(field(&mutants["unmutated_changed"], "function"), quiet, "{out}");
}

/// H91: a function of an `--entry` program's module that the root holds too but only the entry's
/// `main` reaches is `PROG: mod::name` in every field naming it, its mutant rows included (they
/// run in the root's program and were named after it); each program's contract and proof rows
/// keep their own program's spelling.
#[test]
fn a_module_function_of_an_entry_is_named_one_way() {
    let app = |n: &str| {
        format!(
            "mod flow;\n\nfn save(d: Dir, n: Int) -> Result<(), IoErr> {{ if n > {n} {{ d.write(\"a\", \"x\".to_bytes()) }} else {{ Ok(()) }} }}\n\n\
             fn main(d: Dir) -> Result<(), IoErr> {{ if flow::quiet(1) {{ Ok(()) }} else {{ save(d, 1) }} }}\n\n\
             #[test]\nfn saves(d: Dir) {{ let _ = save(d, 5); }}\n"
        )
    };
    let flow = |n: &str, e: &str| {
        format!(
            "pub fn quiet(n: Int) -> Bool {{ n == 7 }}\n\n#[ensures(result >= {e})]\npub fn cap(n: Int) -> Int {{ if n > {n} {{ n }} else {{ {n} }} }}\n\n\
             pub fn put(d: Dir, n: Int) -> Result<(), IoErr> {{ if n < cap(n) + {n} {{ d.write(\"b\", \"y\".to_bytes()) }} else {{ Ok(()) }} }}\n"
        )
    };
    let cli = |n: &str| {
        format!(
            "mod flow;\n\nfn lag(d: Dir, n: Int) -> Result<(), IoErr> {{ if n > {n} {{ flow::put(d, n) }} else {{ Ok(()) }} }}\n\n\
             fn main(d: Dir) -> Result<(), IoErr> {{ lag(d, 9) }}\n\n\
             #[test]\nfn lags(d: Dir) {{ let _ = lag(d, 9); assert(flow::cap(1) >= 1, \"cap\"); }}\n"
        )
    };
    let s = Sides::new(&app("2"), &app("3"));
    let root = s.dir.path();
    for (side, n, e) in [("old", "2", "0"), ("new", "3", "1")] {
        write(root, &format!("{side}/flow.kio"), &flow(n, e));
        write(root, &format!("{side}/cli.kio"), &cli(n));
    }
    let z3 = std::env::var("KIO_Z3").ok();
    let mut args = vec!["--entry", "cli.kio", "--mutants", "50", "--json"];
    if let Some(z) = &z3 {
        args.extend(["--solver", z.as_str()]);
    }
    let (code, out, err) = s.review(&args);
    assert_eq!(code, 3, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    // Each string `k` names in the rows at `rows` (null skipped), sorted, once.
    let field = |rows: &serde_json::Value, k: &str| -> Vec<String> {
        let mut out: Vec<String> = (rows.as_array().unwrap().iter())
            .filter_map(|r| r[k].as_str().map(String::from))
            .collect();
        out.sort();
        out.dedup();
        out
    };
    let lists = |rows: &serde_json::Value, k: &str| -> Vec<String> {
        let mut out: Vec<String> = (rows.as_array().unwrap().iter())
            .flat_map(|r| r[k].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()))
            .collect();
        out.sort();
        out.dedup();
        out
    };
    let methods = lists(&v["not_checked"]["methods"], "changed");
    assert_eq!(
        methods,
        ["cli.kio: flow::cap", "cli.kio: flow::put", "cli.kio: lag", "save"],
        "{out}"
    );
    let mutants = &v["tests"]["mutants"];
    assert_eq!(field(&mutants["rows"], "function"), methods, "{out}");
    assert!(field(&mutants["unmutated_changed"], "function").is_empty(), "{out}");
    assert!(field(&v["tests"]["unreached_changed"], "function").is_empty(), "{out}");
    assert_eq!(lists(&v["tests"]["changed_detail"], "reaches"), methods, "{out}");
    assert_eq!(
        field(&v["contracts"]["functions"], "function"),
        ["cli.kio: flow::cap"],
        "{out}"
    );
    // The root holds `flow` too: its clause change is the root's row, as each program's is.
    let both = ["cli.kio: flow::cap", "flow::cap"];
    assert_eq!(field(&v["contracts"]["changes"], "function"), both, "{out}");
    assert_eq!(field(&v["exit"]["reasons"], "function"), both, "{out}");
    // Tests are named by the same rule.
    let tests = ["cli.kio: lags", "saves"];
    assert_eq!(field(&v["tests"]["detail"], "name"), tests, "{out}");
    for k in field(&mutants["rows"], "killed_by") {
        assert!(tests.contains(&k.as_str()), "{k}: {out}");
    }
    // The page's mutant lines name the function as the rows do.
    let args: Vec<&str> = args.into_iter().filter(|a| *a != "--json").collect();
    let (_, page, _) = s.review(&args);
    assert!(page.contains(":6:56: cli.kio: flow::put: `<` -> `<=`"), "{page}");
    assert_eq!(
        page.matches(": flow::put: ").count(),
        page.matches("cli.kio: flow::put: ").count(),
        "{page}"
    );
    if z3.is_some() {
        assert_eq!(field(&v["contracts"]["proof_changes"], "function"), both, "{out}");
        assert_eq!(field(&v["contracts"]["kept"], "function"), both, "{out}");
    }
}

/// H73: OLD's contract on `after_failure`.
const CONTRACT_OLD: &str = r#"struct Queue { max_attempts: Int }
enum State { Dead, Retry }

#[requires(attempts >= 1)]
#[ensures((result == State::Dead) == (attempts >= q.max_attempts))]
#[ensures(result == State::Dead || result == State::Retry)]
fn after_failure(q: Queue, attempts: Int) -> State {
    if attempts >= q.max_attempts { State::Dead } else { State::Retry }
}

#[ensures(result >= 0)]
fn spare(n: Int) -> Int { n * n }

fn main() -> Int { match after_failure(Queue { max_attempts: 3 }, 1) { State::Dead => spare(1), State::Retry => 0 } }

#[test]
fn holds(attempts: Int) { after_failure(Queue { max_attempts: 3 }, attempts.within(1, 6)); }

#[test]
fn dead() { assert(after_failure(Queue { max_attempts: 3 }, 3) == State::Dead, "dead"); }
"#;

/// H73: the Contracts section, line by line: the mode, each function's and clause's status,
/// fuel and discards, and a changed, an added and a removed clause, each escalated (exit 3).
#[test]
fn contracts_section() {
    let new = CONTRACT_OLD
        .replace(
            "#[ensures(result == State::Dead || result == State::Retry)]",
            "#[ensures(true)]",
        )
        .replace(
            "#[requires(attempts >= 1)]",
            "#[requires(attempts >= 1)]\n#[requires(q.max_attempts >= 1)]",
        )
        .replace("#[ensures(result >= 0)]\n", "")
        .replace("within(1, 6)", "within(-6, 6)");
    let s = Sides::new(CONTRACT_OLD, &new);
    let (code, out, err) = s.review(&["--mutants", "0"]);
    assert_eq!(code, 3, "{out}{err}");
    let titles: Vec<&str> = out.lines().skip(1).filter(|l| !l.starts_with(' ')).collect();
    assert_eq!(titles[..3], ["Authority", "Contracts", "Tests"], "{out}");
    let lines = Sides::section(&out, "Contracts");
    let fuel = |l: &str| l.contains("; fuel ") && l.contains(" per call");
    assert_eq!(
        lines[0],
        "  tested       contracts are checked in kio test and in this review; kio run does not check them"
    );
    assert!(
        lines[1].starts_with("  tested       after_failure: 4 clauses; reached by 1 test and 1 property ("),
        "{out}"
    );
    // RV2: fuel only with `--verbose`.
    assert!(
        lines[2].starts_with("  tested         requires 1: attempts >= 1; tested: evaluated ")
            && lines[2].contains(" times in 2 tests (reach: ")
            && !fuel(&lines[2])
            && lines[2].contains("; discarded ")
            && lines[2].ends_with(" of 100 property cases"),
        "{out}"
    );
    assert!(
        lines[3].starts_with("  tested         requires 2: q.max_attempts >= 1; tested: evaluated "),
        "{out}"
    );
    assert!(lines[3].ends_with("; discarded 0 of 100 property cases"), "{out}");
    assert!(
        lines[4].starts_with(
            "  tested         ensures 1: (result == State::Dead) == (attempts >= q.max_attempts); tested: evaluated "
        ) && !fuel(&lines[4]),
        "{out}"
    );
    assert!(
        lines[5].starts_with(
            "  not checked    ensures 2: true; not checked (vacuous: it names no parameter and not `result`)"
        ),
        "{out}"
    );
    assert_eq!(
        lines[6..],
        [
            "  not checked  ~ after_failure: ensures 2 changed: `result == State::Dead || result == State::Retry` -> `true`",
            "  not checked  + after_failure: requires 2 added: q.max_attempts >= 1",
            "  not checked  - spare: ensures 1 removed: result >= 0",
            "  not checked  no solver: proofs not run (z3 4.15.3 on PATH, or --solver)",
            "                 hint: tools/install-z3.sh, or --solver PATH",
        ],
        "{out}"
    );
    for word in ["enforced", "proved"] {
        assert!(!lines.iter().any(|l| l.contains(word)), "{word}: {out}");
    }
    let (_, verbose, _) = s.review(&["--mutants", "0", "--verbose"]);
    let v = Sides::section(&verbose, "Contracts");
    assert!(fuel(&v[2]) && fuel(&v[4]), "{verbose}");
    assert!(
        v[2].ends_with(" of 100 property cases") && v[2].contains("; fuel "),
        "{verbose}"
    );
    // The property discards most of its inputs at `requires 1`: weak, not evidence.
    let tests = Sides::section(&out, "Tests");
    assert!(
        tests
            .iter()
            .any(|l| l.starts_with("  not checked  holds: 100 cases compiled; seed 1; ") && l.ends_with("; weak")),
        "{out}"
    );
    let (code, out, _) = s.review(&["--mutants", "0", "--json"]);
    assert_eq!(code, 3);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let c = &v["contracts"];
    let changes: Vec<(&str, &str)> = (c["changes"].as_array().unwrap().iter())
        .map(|d| (d["change"].as_str().unwrap(), d["function"].as_str().unwrap()))
        .collect();
    assert_eq!(
        changes,
        [
            ("changed", "after_failure"),
            ("added", "after_failure"),
            ("removed", "spare")
        ]
    );
    assert_eq!(
        c["changes"][0]["old_text"],
        "result == State::Dead || result == State::Retry"
    );
    let f = &c["functions"][0];
    assert_eq!(f["function"], "after_failure");
    let clause = &f["clauses"][0];
    assert_eq!(
        (clause["kind"].as_str(), clause["index"].as_u64()),
        (Some("requires"), Some(1))
    );
    assert_eq!(clause["status"], "tested");
    assert_eq!(
        clause["span"],
        serde_json::json!({"file": s.new.as_str(), "line": 4, "col": 1})
    );
    assert!(clause["fuel_per_call"].as_u64().is_some(), "{clause}");
    assert!(clause["discarded"].as_u64().unwrap() > 50, "{clause}");
    assert_eq!(f["clauses"][1]["change"], "added");
    assert_eq!(f["clauses"][3]["status"], "not checked");
    assert_eq!(f["discarded"][0]["clause"], "requires 1");
}

/// H89: `f` called 7 times by a loop and by a property that discards at its `requires`; `g`
/// reached only through a branch no case takes; `h` evaluated only past a short-circuit.
const EVALUATED: &str = r#"#[requires(x >= 0)]
#[ensures(result > x)]
fn f(x: Int) -> Int { x + 1 }

#[ensures(result >= 0)]
fn g(x: Int) -> Int { x * x }

#[ensures(result > x)]
fn h(x: Int) -> Int { x + 1 }

fn main() -> Int { 0 }

#[test]
fn seven() { let mut i = 0; while i < 7 { assert(f(i) > i, "f"); i += 1; } }

#[test]
fn discards(x: Int) { assert(f(x.within(-5, 5)) > 0, "f"); }

#[test]
fn never(x: Int) { let n = x.within(0, 10); if n > 20 { assert(g(n) >= 0, "g"); } }

#[test]
fn short(x: Int) { let n = x.within(0, 10); assert(n < 4 || h(n) > n, "h"); }
"#;

/// H89: a clause is `tested` when a passing test evaluated it, with the count; one no test
/// evaluated is `not checked`, its static reach kept in `cases`.
#[test]
fn clause_evaluations() {
    let s = Sides::new(
        EVALUATED,
        &EVALUATED.replace("fn main() -> Int { 0 }", "fn main() -> Int { 1 }"),
    );
    let (_, out, err) = s.review(&["--mutants", "0", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let fs = v["contracts"]["functions"].as_array().unwrap();
    let clause = |f: &str, i: usize| {
        let f = fs
            .iter()
            .find(|x| x["function"] == f)
            .unwrap_or_else(|| panic!("{f}: {out}"));
        f["clauses"][i].clone()
    };
    // The clause's fields, `evaluated` and `tests_evaluating` beside H73's.
    let first = clause("f", 0);
    let mut keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "cases",
            "cases_per_property",
            "change",
            "discarded",
            "evaluated",
            "fuel_per_call",
            "index",
            "kind",
            "loop",
            "old_text",
            "proof",
            "seed",
            "span",
            "status",
            "tests",
            "tests_evaluating",
            "text",
            "why"
        ]
    );
    // `f`: the loop's 7 calls and the property's cases not discarded, in 2 tests.
    let (req, ens) = (clause("f", 0), clause("f", 1));
    let discarded = req["discarded"].as_u64().unwrap();
    assert!(discarded > 0 && discarded < 100, "{req}");
    for c in [&req, &ens] {
        assert_eq!(c["status"], "tested", "{c}");
        assert_eq!(c["evaluated"], 7 + 100 - discarded, "{c}");
        assert_eq!(c["tests_evaluating"], 2, "{c}");
        assert_eq!(c["cases"], 7 + 100 - discarded - 6, "{c}");
    }
    // `g`: reached statically by 100 cases (H73's `tested by 100 cases`), evaluated by none.
    let g = clause("g", 0);
    assert_eq!(
        (
            &g["status"],
            &g["why"],
            &g["evaluated"],
            &g["tests_evaluating"],
            &g["cases"]
        ),
        (
            &serde_json::json!("not checked"),
            &serde_json::json!("no test evaluated it"),
            &serde_json::json!(0),
            &serde_json::json!(0),
            &serde_json::json!(100)
        ),
        "{g}"
    );
    // `h`: evaluated only in the cases past `n < 4`.
    let h = clause("h", 0);
    let n = h["evaluated"].as_u64().unwrap();
    assert!(
        h["status"] == "tested" && n > 0 && n < 100 && h["tests_evaluating"] == 1,
        "{h}"
    );
    let (_, out, _) = s.review(&["--mutants", "0"]);
    let lines = Sides::section(&out, "Contracts");
    let has = |l: String| assert!(lines.iter().any(|x| x.starts_with(&l)), "{l}\n{out}");
    let e = 7 + 100 - discarded;
    has(format!(
        "  tested         ensures 1: result > x; tested: evaluated {e} times in 2 tests (reach: {} cases)",
        e - 6
    ));
    has("  not checked    ensures 1: result >= 0; not checked (no test evaluated it)".to_string());
    has(format!(
        "  tested         ensures 1: result > x; tested: evaluated {n} times in 1 test (reach: 100 cases)"
    ));
}

/// H73: a contract unchanged on both sides exits as without one; a function no test reaches is
/// `not checked`; each `ensures` is a mutant site, counted in the section.
#[test]
fn unchanged_contracts_and_ensures_mutants() {
    let s = Sides::new(
        CONTRACT_OLD,
        &CONTRACT_OLD.replace("max_attempts: 3 }, 1)", "max_attempts: 4 }, 1)"),
    );
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let lines = Sides::section(&out, "Contracts");
    assert!(
        lines.contains(&"  not checked  spare: 1 clause; reached by no test".to_string()),
        "{out}"
    );
    assert!(
        lines.contains(&"  not checked    ensures 1: result >= 0; not checked (reached by no test)".to_string()),
        "{out}"
    );
    assert!(
        !lines.iter().any(|l| l.contains(" changed: ") || l.contains(" added: ")),
        "{out}"
    );
    // `main` changed and reaches both contracted functions: `after_failure`'s clauses are sites.
    let s = Sides::new(
        CONTRACT_OLD,
        &CONTRACT_OLD.replace("if attempts >= q.max_attempts", "if q.max_attempts <= attempts"),
    );
    let (code, out, err) = s.review(&["--mutants", "100"]);
    assert_eq!(code, 0, "{out}{err}");
    let lines = Sides::section(&out, "Contracts");
    let last = lines.last().unwrap();
    assert!(
        last.starts_with("  tested       mutants: contracts: ") && last.ends_with(" ensures mutants killed"),
        "{out}"
    );
    let tests = Sides::section(&out, "Tests");
    assert!(tests.iter().any(|l| l.contains("contract: ensures 1")), "{out}");
}

/// H88: the review's `--json` (its `exit` checked against the process's code by `kio`), after
/// checking the page exits alike and shows each reason's `what` as a row.
fn exit_of(s: &Sides, args: &[&str]) -> serde_json::Value {
    let (code, page, err) = s.review(args);
    let (json_code, out, _) = s.review(&[args, &["--json"]].concat());
    assert_eq!(code, json_code, "{page}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    for r in v["exit"]["reasons"].as_array().unwrap() {
        let what = r["what"].as_str().unwrap();
        assert!(
            page.lines().any(|l| l.get(15..) == Some(what)),
            "no row {what:?} in\n{page}"
        );
    }
    v
}

/// A reason as `--json` writes it.
fn reason(section: &str, kind: &str, function: Option<&str>, what: &str) -> serde_json::Value {
    serde_json::json!({"section": section, "kind": kind, "function": function, "what": what})
}

#[test]
fn h88_a_clean_review_has_no_reason() {
    let v = exit_of(&Sides::new(NEW, NEW), &[]);
    assert_eq!(v["exit"], serde_json::json!({"code": 0, "reasons": []}));
}

/// Two causes, both listed in page order; a failing test makes it 1 and still lists them.
#[test]
fn h88_authority_added_a_test_removed_and_a_test_failed() {
    let v = exit_of(&Sides::new(OLD, NEW), &[]);
    let added = reason("authority", "added", None, "~ d: Dir (+write)");
    let removed = reason("tests", "removed", None, "removed: gone");
    assert_eq!(v["exit"], serde_json::json!({"code": 3, "reasons": [added, removed]}));
    assert_eq!(
        (&v["authority"]["added"], &v["tests"]["removed"]),
        (&true.into(), &serde_json::json!(["gone"]))
    );
    let new = NEW.replace(
        r#"assert(count(n % 10) >= 0, "non-negative")"#,
        r#"assert(n < 5, "small")"#,
    );
    let v = exit_of(&Sides::new(OLD, &new), &[]);
    assert_eq!(v["exit"]["code"], 1);
    let reasons = v["exit"]["reasons"].as_array().unwrap();
    assert_eq!(reasons[..2], [added, removed]);
    assert_eq!(
        (reasons.len(), &reasons[2]["section"], &reasons[2]["kind"]),
        (3, &"tests".into(), &"failed".into())
    );
    assert!(reasons[2]["what"].as_str().unwrap().starts_with("FAIL small  ("), "{v}");
    assert_eq!(v["tests"]["failures"][0]["name"], "small");
}

#[test]
fn h88_a_program_that_does_not_check() {
    let s = Sides::new(OLD, "fn main() -> Int { \"x\" }\n");
    let v = exit_of(&s, &[]);
    let what = format!("the new program {} does not check", s.new);
    assert_eq!(
        v["exit"],
        serde_json::json!({"code": 1, "reasons": [reason("authority", "check", None, &what)]})
    );
    assert!(!v["authority"]["errors"].as_array().unwrap().is_empty());
}

#[test]
fn h88_a_grants_file_that_does_not_bind() {
    let s = Sides::new(NEW, NEW);
    let g = write(s.dir.path(), "g.grants", "--dir e=.\n");
    let v = exit_of(&s, &["--grants", &g]);
    let what = format!("--grants {g} does not bind to {}'s main:", s.new);
    let outside = format!("{g}: outside the program's directory; not compared with the base");
    let reasons = [
        reason("authority", "grants_not_compared", None, &outside),
        reason("authority", "bind", None, &what),
    ];
    assert_eq!(v["exit"], serde_json::json!({"code": 1, "reasons": reasons}));
    assert!(!v["authority"]["grant_errors"].as_array().unwrap().is_empty());
}

#[test]
fn h88_a_written_survivor_and_an_entry_that_cannot_run() {
    let s = Sides::new(BARE, PINNED);
    let m = write(s.dir.path(), "m.mutants", WRITTEN_SURVIVES);
    let v = exit_of(&s, &["--mutants", "0", "--mutations", &m]);
    let what = format!(
        "survived: {m}:1: {}:3:26: big: `n >= 100` -> `n > 100`, ran 1 test: \"the boundary moves\"",
        s.new
    );
    let survived = reason("tests", "written_survived", Some("big"), &what);
    assert_eq!(v["exit"], serde_json::json!({"code": 3, "reasons": [survived]}));
    let row = &v["tests"]["mutants"]["rows"][0];
    assert_eq!(
        (&row["written"], &row["killed_by"], &row["function"]),
        (&true.into(), &serde_json::Value::Null, &"big".into())
    );
    let m = write(
        s.dir.path(),
        "m.mutants",
        &format!("smal: unknown\n- n < 10\n+ n <= 10\n---\n{WRITTEN_SURVIVES}"),
    );
    let v = exit_of(&s, &["--mutants", "0", "--mutations", &m]);
    let entry = reason(
        "tests",
        "mutation_entry",
        None,
        &format!("mutants: {m}:1: NEW has no function smal"),
    );
    let what = what.replace(":1: ", ":5: ");
    let survived = reason("tests", "written_survived", Some("big"), &what);
    assert_eq!(v["exit"], serde_json::json!({"code": 1, "reasons": [survived, entry]}));
    let errors = &v["tests"]["mutants"]["mutations"]["errors"];
    assert_eq!(errors[0]["message"], format!("{m}:1: NEW has no function smal"));
}

/// The budget lowered (debug builds only): the runs stop before the first mutant.
#[cfg(debug_assertions)]
#[test]
fn h88_mutant_runs_that_do_not_finish() {
    let s = Sides::new(BARE, PINNED);
    let tmp = s.dir.path().join("tmp");
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["review", &s.new, "--base", &s.old, "--mutants", "4", "--json"])
        .env("TMPDIR", &tmp)
        .env("PATH", &tmp)
        .env("KIO_TEST_MUTANT_BUDGET", "0")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1));
    let error = v["tests"]["mutants"]["error"].as_str().unwrap();
    assert!(error.starts_with("0 of 4 ran; budget exhausted"), "{v}");
    let what = format!("mutants: {error}");
    let unfinished = reason("tests", "mutants_unfinished", None, &what);
    assert_eq!(v["exit"], serde_json::json!({"code": 1, "reasons": [unfinished]}));
}

#[test]
fn h88_a_dependency_added_or_changed() {
    let app = "mod web;\n\nfn main(d: Dir) -> Result<Int, IoErr> { web::look(d) }\n";
    let v1 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len()) }\n";
    let v2 = "pub fn look(d: Dir) -> Result<Int, IoErr> { Ok(d.list(\"\")?.len() + 1) }\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let pin = |lib: &str| format!("web lib/web.kio sha256:{}\n", sha(lib.as_bytes()));
    for (side, lib) in [("old", v1), ("new", v2)] {
        std::fs::create_dir(root.join(side).join("lib")).unwrap();
        write(root, &format!("{side}/lib/web.kio"), lib);
        write(root, &format!("{side}/kio.deps"), &pin(lib));
    }
    let v = exit_of(&s, &[]);
    let (a, b) = (&sha(v1.as_bytes())[..12], &sha(v2.as_bytes())[..12]);
    let what =
        format!("dependency web changed (sha256:{a}.. -> sha256:{b}..): its code is not shown; its authority is above");
    assert_eq!(
        v["exit"],
        serde_json::json!({"code": 3, "reasons": [reason("dependencies", "changed", None, &what)]})
    );
    assert_eq!(v["not_checked"]["deps"][0]["name"], "web");
    std::fs::remove_file(root.join("old/kio.deps")).unwrap();
    write(root, "old/web.kio", v2);
    let v = exit_of(&s, &[]);
    let what = format!("dependency web added (sha256:{b}..): its code is not shown; its authority is above");
    assert_eq!(
        v["exit"],
        serde_json::json!({"code": 3, "reasons": [reason("dependencies", "added", None, &what)]})
    );
}

/// Without a solver: each clause added, removed or changed is a reason of its own.
#[test]
fn h88_contract_clauses_added_removed_and_changed() {
    let old = "#[requires(n >= 0)]\n#[ensures(result >= n)]\nfn grow(n: Int) -> Int { n + 1 }\n\nfn main() -> Int { grow(1) }\n\n#[test]\nfn t() { assert(grow(1) >= 1, \"ok\"); }\n";
    let cases = [
        (
            old.replace("#[requires(n >= 0)]\n", ""),
            "clause_removed",
            "- grow: requires 1 removed: n >= 0",
        ),
        (
            old.replace("result >= n", "result > n"),
            "clause_changed",
            "~ grow: ensures 1 changed: `result >= n` -> `result > n`",
        ),
        (
            old.replace("#[ensures", "#[ensures(result >= 1)]\n#[ensures"),
            "ensures_added",
            "+ grow: ensures 1 added: result >= 1",
        ),
        // RT1b: an added `requires` narrows what the `ensures` promise: a kind of its own.
        (
            old.replace("#[requires", "#[requires(n <= 9)]\n#[requires"),
            "requires_added",
            "+ grow: requires 1 added: n <= 9",
        ),
    ];
    for (new, kind, what) in cases {
        let v = exit_of(&Sides::new(old, &new), &[]);
        assert_eq!(
            v["exit"],
            serde_json::json!({"code": 3, "reasons": [reason("contracts", kind, Some("grow"), what)]})
        );
        assert_eq!(v["contracts"]["changes"][0]["function"], "grow");
    }
}

/// L58b: `fill`'s loop runs 10 iterations, so its invariant is evaluated at 11 heads; `skip`'s
/// loop is in a branch no test takes.
const INVARIANTS: &str = "fn fill(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i <= 10)]
    while i < n { i += 1; }
    i
}

fn skip(n: Int) -> Int {
    let mut c = 0;
    if n > 100 {
        #[invariant(c >= 0)]
        while c < n { c += 1; }
    }
    c
}

fn main() -> Int { fill(10) + skip(1) }

#[test]
fn t() { assert_eq(fill(10), 10); assert_eq(skip(1), 0); }
";

/// L58b: each invariant is a row under its function, `tested` with its evaluations or `not
/// checked`; an unchanged invariant beside a changed body exits as before; its operators are
/// mutant sites, counted apart from `ensures`'.
#[test]
fn l58b_invariants_in_the_contracts_section() {
    let s = Sides::new(INVARIANTS, &INVARIANTS.replace("i += 1;", "i = i + 1;"));
    let v = exit_of(&s, &["--mutants", "100"]);
    assert_eq!(v["exit"], serde_json::json!({"code": 0, "reasons": []}));
    let (_, out, _) = s.review(&["--mutants", "100"]);
    let lines = Sides::section(&out, "Contracts");
    let at = |l: u32, c: u32| format!("{}:{l}:{c}", s.new);
    let has = |l: &str| assert!(lines.iter().any(|x| x.starts_with(l)), "{l}\n{out}");
    // RV2: `1 case`; an invariant's fuel only with `--verbose`.
    has("  tested       fill: 1 invariant; reached by 1 test and 0 properties (1 case)");
    let resources = Sides::section(&out, "Resources");
    assert!(
        resources
            .iter()
            .any(|l| l.contains(" total over 1 test on both sides: ")),
        "{out}"
    );
    let row = format!(
        "  tested         invariant 1.1 `i <= 10` at {}; tested: evaluated 11 times in 1 test (reach: 1 case)",
        at(3, 5)
    );
    assert!(lines.contains(&row), "{out}");
    let (_, verbose, _) = s.review(&["--mutants", "100", "--verbose"]);
    assert!(
        Sides::section(&verbose, "Contracts")
            .iter()
            .any(|l| l.starts_with(&format!("{row}; fuel ")) && l.ends_with(" per evaluation")),
        "{verbose}"
    );
    has(&format!(
        "  not checked    invariant 1.1 `c >= 0` at {}; not checked (no test evaluated it)",
        at(11, 9)
    ));
    // `<=` -> `<` breaks it at the final head; `10` -> `11` survives: no test reaches 11.
    has("  tested       mutants: contracts: 1 of 2 invariant mutants killed");
    let tests = Sides::section(&out, "Tests");
    assert!(tests.iter().any(|l| l.contains("contract: invariant 1.1")), "{out}");
    assert!(
        tests
            .iter()
            .any(|l| l.contains(": fill: invariant 1.1: `10` -> `11` in ")),
        "{out}"
    );
    // `--json`: a row per invariant with its loop, beside the clauses' keys.
    let c = &v["contracts"];
    let fill = &c["functions"][0];
    assert_eq!(fill["function"], "fill");
    let row = &fill["clauses"][0];
    assert_eq!(
        (
            &row["kind"],
            &row["loop"],
            &row["index"],
            &row["evaluated"],
            &row["tests_evaluating"],
            &row["status"],
            &row["proof"]
        ),
        (
            &"invariant".into(),
            &1.into(),
            &1.into(),
            &11.into(),
            &1.into(),
            &"tested".into(),
            &serde_json::Value::Null
        ),
        "{row}"
    );
    let skip = &c["functions"][1]["clauses"][0];
    assert_eq!(
        (&skip["status"], &skip["why"], &skip["evaluated"]),
        (&"not checked".into(), &"no test evaluated it".into(), &0.into()),
        "{skip}"
    );
    assert_eq!(
        c["mutants"],
        serde_json::json!({"killed": 1, "total": 2, "invariants": {"killed": 1, "total": 2}})
    );
}

/// L58b: an invariant added, removed or its text changed is a reason of its own (exit 3), keyed
/// by function and loop; a loop with an invariant added before another renumbers it.
#[test]
fn l58b_invariants_added_removed_and_changed() {
    let renumbered = INVARIANTS.replace(
        "    let mut i = 0;\n",
        "    let mut i = 0;\n    let mut k = 0;\n    #[invariant(k <= 1)]\n    while k < 1 { k += 1; }\n",
    );
    let cases = [
        (
            INVARIANTS.replace("    #[invariant(i <= 10)]\n", ""),
            vec![("invariant_removed", "fill", "- fill: invariant 1.1 removed: i <= 10")],
        ),
        (
            INVARIANTS.replace("i <= 10", "i <= n"),
            vec![(
                "invariant_changed",
                "fill",
                "~ fill: invariant 1.1 changed: `i <= 10` -> `i <= n`",
            )],
        ),
        (
            INVARIANTS.replace(
                "#[invariant(c >= 0)]",
                "#[invariant(c >= 0)]\n        #[invariant(c <= n)]",
            ),
            vec![("invariant_added", "skip", "+ skip: invariant 1.2 added: c <= n")],
        ),
        (
            renumbered,
            vec![
                (
                    "invariant_changed",
                    "fill",
                    "~ fill: invariant 1.1 changed: `i <= 10` -> `k <= 1`",
                ),
                ("invariant_added", "fill", "+ fill: invariant 2.1 added: i <= 10"),
            ],
        ),
    ];
    for (new, want) in cases {
        let v = exit_of(&Sides::new(INVARIANTS, &new), &["--mutants", "0"]);
        let reasons: Vec<serde_json::Value> = (want.iter())
            .map(|(kind, f, what)| reason("contracts", kind, Some(f), what))
            .collect();
        assert_eq!(v["exit"], serde_json::json!({"code": 3, "reasons": reasons}));
        let change = &v["contracts"]["changes"][0];
        assert_eq!(
            (&change["kind"], &change["loop"]),
            (&"invariant".into(), &1.into()),
            "{change}"
        );
    }
}

/// H104: a grant flag after `--grants G` replaces G's grant of that name, its modifiers and
/// `:ro` too: the binds line and Not checked read the replacement.
#[test]
fn a_grant_after_the_file_replaces_the_files() {
    let app = "fn main(db: Db, day: Value) -> Result<Str, DbErr> {\n  let _ = db.exec(\"CREATE TABLE t (x)\", [])?;\n  Ok(day.get())\n}\n";
    let t = tree(&[
        ("old/app.kio", app),
        ("new/app.kio", app),
        ("new/app.grants", "--db db=feeds.db:ro\n--value day=2026-01-01\n"),
    ]);
    let args = ["new/app.kio", "--base", "old/app.kio", "--grants", "new/app.grants"];
    // The file's `:ro` refuses `exec`.
    let (code, out, _) = review_in(t.path(), &args, false);
    assert_eq!(code, 1, "{out}");
    let args = [&args[..], &["--db", "db=:memory:", "--value", "day=2026-11-20"]].concat();
    let (code, out, err) = review_in(t.path(), &args, false);
    // A grants file OLD has none of: exit 3 (RV7).
    assert_eq!(code, 3, "{out}{err}");
    assert!(
        out.contains("binds new/app.kio's main: db=:memory: (command line), day=2026-11-20 (command line)\n"),
        "{out}"
    );
    assert!(!out.contains("feeds.db") && !out.contains("2026-01-01"), "{out}");
    // Not checked reads the replacement's `:memory:`, not the file's `:ro`.
    assert!(out.contains("db: Db exec: the SQL text and what it changes"), "{out}");
}

/// RV3: each method a grant gained names `main`'s parameter and the first call that uses it,
/// in the function that makes it.
#[test]
fn gained_methods_name_the_parameter_and_the_first_use() {
    let s = Sides::new(OLD, NEW);
    let (_, out, err) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
    let g = &v["authority"]["gained"][0];
    assert_eq!(g["method"], "write", "{g}");
    let at = |x: &serde_json::Value| {
        (
            x["text"].clone(),
            x["file"].clone(),
            x["line"].clone(),
            x["col"].clone(),
        )
    };
    let file = serde_json::json!(s.new);
    assert_eq!(
        at(&g["param"]),
        (serde_json::json!("d: Dir"), file.clone(), 3.into(), 9.into())
    );
    let used = serde_json::json!(r#"d.write("b.txt", "x".to_bytes())"#);
    assert_eq!(at(&g["use"]), (used, file, 3.into(), 40.into()));
    // Through a helper: the helper's call.
    let helper = "fn save(out: Dir) -> Result<(), IoErr> {\n    out.append(\"log\", \"x\".to_bytes())\n}\n\nfn main(d: Dir) -> Result<(), IoErr> { save(d)?; let _ = d.read(\"a.txt\")?; Ok(()) }";
    let main = r#"fn main(d: Dir) -> Result<(), IoErr> { let _ = d.read("a.txt")?; Ok(()) }"#;
    let s = Sides::new(OLD, &OLD.replace(main, helper));
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let g = &v["authority"]["gained"][0];
    assert_eq!(g["functions"], serde_json::json!(["save"]), "{g}");
    assert_eq!(g["param"]["line"], 7, "{g}");
    assert_eq!(g["use"]["text"], r#"out.append("log", "x".to_bytes())"#, "{g}");
    assert_eq!(
        (g["use"]["line"].as_u64(), g["use"]["col"].as_u64()),
        (Some(4), Some(5)),
        "{g}"
    );
}

/// RV3: `changed[]` names each function, tests aside, whose body or contract changed.
#[test]
fn changed_lists_each_function_whose_body_or_contract_changed() {
    let old = "#[requires(x >= 0)]\nfn f(x: Int) -> Int { x }\n\nfn g(x: Int) -> Int { x + 1 }\n\nfn main() -> Int { f(1) + g(1) }\n\n#[test]\nfn t() { assert_eq(f(1), 1); }\n";
    let new = "#[requires(x >= 1)]\nfn f(x: Int) -> Int { x }\n\nfn g(x: Int) -> Int {\n    x + 2\n}\n\nfn h() -> Int { 0 }\n\nfn main() -> Int { f(1) + g(1) + h() }\n\n#[test]\nfn t() { assert_eq(f(2), 2); }\n";
    let s = Sides::new(old, new);
    let (_, out, err) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
    let rows: Vec<_> = (v["changed"].as_array().unwrap().iter())
        .map(|r| {
            assert_eq!(r["file"], s.new.as_str());
            assert!(r["program"].is_null());
            let f = r["function"].as_str().unwrap().to_string();
            (
                f,
                r["line"].as_u64().unwrap(),
                r["body_changed"] == true,
                r["contract_changed"] == true,
            )
        })
        .collect();
    let want = [
        ("f".to_string(), 1, false, true),
        ("g".to_string(), 4, true, false),
        ("h".to_string(), 8, true, false),
        ("main".to_string(), 10, true, false),
    ];
    assert_eq!(rows, want, "{out}");
}

/// RV3: `summary` gives the counts the page shows: the Tests section's `old:`, `new:` and
/// `mutants:` lines; no contract, no proof counts.
#[test]
fn summary_counts_are_the_pages() {
    let old = "fn big(a: Int, b: Int) -> Int { if a > b { a } else { b } }\n\nfn main() -> Int { big(1, 2) }\n\n#[test]\nfn bigs() { assert_eq(big(1, 2), 2); }\n";
    let s = Sides::new(old, &old.replace("a > b", "b < a"));
    let (_, page, _) = s.review(&[]);
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let sum = &v["summary"];
    assert_eq!(
        sum["tests"],
        serde_json::json!({"old": {"passed": 1, "failed": 0}, "new": {"passed": 1, "failed": 0}})
    );
    assert!(sum["mutants"]["total"].as_u64() > Some(0), "{sum}");
    let m = &sum["mutants"];
    let line = format!("mutants: {} of {} killed (", m["killed"], m["total"]);
    assert!(page.lines().any(|l| l.contains(&line)), "{line}\n{page}");
    assert_eq!(m["total"], v["tests"]["mutants"]["rows"].as_array().unwrap().len());
    assert_eq!(m["clause_not_listed"], 0);
    for k in ["proved", "kept", "lost", "unknown", "refuted", "contradictory"] {
        assert!(sum[k].is_null(), "{k}: {sum}");
    }
}

/// RV3: `--json-and-page PATH` is one run: `--json`'s object on stdout, the page in PATH.
#[test]
fn json_and_page_writes_both_in_one_run() {
    let s = Sides::new(OLD, NEW);
    let (_, page, _) = s.review(&[]);
    let (_, json, _) = s.review(&["--json"]);
    let path = s.dir.path().join("page.txt");
    let p = path.to_str().unwrap();
    let (code, out, err) = s.review(&["--json-and-page", p]);
    assert_eq!((code, err.as_str()), (3, ""));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), page);
    let (a, b): (serde_json::Value, serde_json::Value) = (
        serde_json::from_str(&out).unwrap(),
        serde_json::from_str(&json).unwrap(),
    );
    assert_eq!(a["summary"], b["summary"]);
    assert_eq!(a["exit"], b["exit"]);
    // Usage: exit 2 with the error in the json, and in the page.
    let (code, out, _) = s.review(&["--json-and-page", p, "--seed", "x"]);
    assert_eq!(code, 2);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], false);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("kio: --seed x: expected"),
        "{out}"
    );
    let (code, out, _) = s.review(&["--json-and-page", "/nonexistent/dir/page.txt"]);
    assert_eq!(code, 2);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = &v["errors"][0];
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .starts_with("--json-and-page /nonexistent/dir/page.txt: cannot write it"),
        "{e}"
    );
    assert_eq!(e["hint"], "name a file in a directory that exists");
    let (code, out, _) = s.review(&["--json-and-page"]);
    assert_eq!(code, 2, "{out}");
}

/// RV6: a blind spot is `new` when OLD's grants file bound its `Db` otherwise; one a side cannot
/// parse is `not_compared`, one outside the directory `null` beside `bound`; `test_grants_same`
/// says whether the tests' grants file is OLD's, byte for byte.
#[test]
fn what_the_collapse_reads_from_grants_files() {
    let app = "fn main(db: Db) -> Result<(), Str> {\n  let _ = db.query(\"SELECT 1\", []);\n  Ok(())\n}\n";
    let s = Sides::new(app, app);
    let root = s.dir.path();
    let json = |args: &[&str]| -> serde_json::Value {
        let (_, out, err) = s.review(args);
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"))
    };
    let g = write(root, "new/app.grants", "--db db=app.db:ro\n");
    let t = write(root, "new/t.grants", "# defaults\n");
    for (old, new, same) in [("--db db=app.db:ro\n", false, true), ("--db db=app.db\n", true, false)] {
        write(root, "old/app.grants", old);
        write(root, "old/t.grants", if same { "# defaults\n" } else { "# other\n" });
        let v = json(&["--grants", &g, "--test-grants", &t, "--json"]);
        assert_eq!(v["not_checked"]["methods"][0]["new"], new, "{v}");
        assert_eq!(v["identity"]["test_grants_same"], same, "{v}");
    }
    write(root, "old/app.grants", "--nope x\n");
    let v = json(&["--grants", &g, "--json"]);
    let gf = &v["authority"]["grants_file"];
    assert_eq!(
        (gf["diff"].clone(), gf["not_compared"].as_str()),
        (
            serde_json::Value::Null,
            Some("a side's file does not parse; not compared")
        ),
        "{v}"
    );
    let outside = write(root, "app.grants", "--db db=app.db:ro\n");
    let v = json(&["--grants", &outside, "--json"]);
    assert_eq!(v["authority"]["grants_file"], serde_json::Value::Null, "{v}");
    assert!(v["authority"]["bound"].is_array(), "{v}");
}

/// RT1c: a test that reads a changed constant, or draws or names a changed struct or enum, runs
/// on changed code: a `changed test:` row, never `unchanged code`.
#[test]
fn a_changed_constant_or_type_a_test_uses_changes_the_test() {
    let base = "const LIMIT: Int = 3;\n\nstruct Gen { a: Int, b: Str }\n\nfn main() -> Int { 1 }\n\n#[test]\nfn reads() { assert(LIMIT > 0, \"pos\"); }\n\n#[test]\nfn draws(g: Gen) { assert(g.a == g.a, \"same\"); }\n\n#[test]\nfn plain() { assert_eq(main(), 1); }\n";
    for (edit, test, item) in [
        (("LIMIT: Int = 3", "LIMIT: Int = 4"), "reads", "LIMIT"),
        (("{ a: Int, b: Str }", "{ b: Str, a: Int }"), "draws", "Gen"),
    ] {
        let s = Sides::new(base, &base.replace(edit.0, edit.1));
        let (code, out, err) = s.review(&[]);
        assert_eq!(code, 0, "{out}{err}");
        let line = format!("  not checked  changed test: {test} (reaches changed {item})");
        assert!(Sides::section(&out, "Tests").contains(&line), "{line}\n{out}");
        let (_, out, _) = s.review(&["--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["tests"]["changed_detail"],
            serde_json::json!([{"name": test, "own": false, "reaches": [item]}]),
            "{out}"
        );
    }
}

/// RT1c: `init` is a root as `main` is: a changed function only `init` reaches and no test does
/// is `changed, reached by no test` and gets no mutant for want of a test; `reached_changed`
/// names the changed functions a test reaches.
#[test]
fn init_is_a_root() {
    let old = "fn limit() -> Int { 10 }\n\nfn step(n: Int) -> Int { n + 1 }\n\nfn init() -> Result<Int, Str> { Ok(limit()) }\n\nfn main(n: Int) -> Int { n }\n\n#[test]\nfn t() { assert_eq(step(main(1)), 2); }\n";
    let new = old.replace("{ 10 }", "{ 100000 }").replace("n + 1", "1 + n");
    let s = Sides::new(old, &new);
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let line = "  not checked  changed, reached by no test: limit".to_string();
    assert!(Sides::section(&out, "Tests").contains(&line), "{out}");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let t = &v["tests"];
    assert_eq!(
        t["unreached_changed"],
        serde_json::json!([{"entry": null, "function": "limit"}]),
        "{out}"
    );
    assert_eq!(
        t["reached_changed"],
        serde_json::json!([{"entry": null, "function": "step"}]),
        "{out}"
    );
    let unmutated = &t["mutants"]["unmutated_changed"];
    assert!(
        unmutated
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["function"] == "limit" && r["reason"] == "no_test"),
        "{out}"
    );
}

/// RT1c: an unseen file OLD's review lists that NEW deleted is `identity.unseen_removed`, at
/// NEW's place, and a `removed unseen` Identity line; one still there is not.
#[test]
fn a_removed_unseen_file_is_named() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    write(root, "old/data.txt", "kept\n");
    write(root, "new/data.txt", "kept\n");
    write(root, "old/guide.md", "read at run time\n");
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let gone = root.join("new/guide.md").display().to_string();
    let identity = Sides::section(&out, "Identity");
    assert!(identity.contains(&format!("  removed unseen {gone}")), "{out}");
    assert_eq!(
        identity.iter().filter(|l| l.contains("removed unseen")).count(),
        1,
        "{out}"
    );
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["identity"]["unseen_removed"], serde_json::json!([gone]), "{out}");
    write(root, "new/guide.md", "read at run time\n");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["identity"]["unseen_removed"], serde_json::json!([]), "{out}");
}

/// RT1c: a test runs its callees' `requires` and `ensures`, so a changed constant a helper those
/// call reads changes the test.
#[test]
fn a_constant_a_clause_reads_through_a_helper_changes_the_test() {
    let old = "const MAX: Int = 3;\n\nfn ok(n: Int) -> Bool { n < MAX }\n\n#[requires(ok(n))]\nfn f(n: Int) -> Int { n }\n\nfn main() -> Int { f(1) }\n\n#[test]\nfn t() { assert_eq(f(2), 2); }\n";
    let s = Sides::new(old, &old.replace("= 3;", "= 1000000;"));
    let (code, out, err) = s.review(&["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["changed_detail"],
        serde_json::json!([{"name": "t", "own": false, "reaches": ["MAX"]}]),
        "{out}"
    );
}

/// RT1c: a changed constant or type only `main` or `init` uses, and no test, is `changed, reached
/// by no test`.
#[test]
fn a_changed_type_only_main_uses_is_unreached() {
    let old = "struct P { a: Int, b: Int }\n\nfn make() -> P { P { a: 1, b: 2 } }\n\nfn main() -> P { make() }\n\nfn two() -> Int { 2 }\n\n#[test]\nfn t() { assert_eq(two(), 2); }\n";
    let s = Sides::new(old, &old.replace("{ a: Int, b: Int }", "{ b: Int, a: Int }"));
    let (code, out, err) = s.review(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let line = "  not checked  changed, reached by no test: P".to_string();
    assert!(Sides::section(&out, "Tests").contains(&line), "{out}");
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["tests"]["unreached_changed"],
        serde_json::json!([{"entry": null, "function": "P"}]),
        "{out}"
    );
}

/// RT1c: when OLD's unseen listing stops at its cap, a removal past it cannot be ruled out:
/// `identity.unseen_base_complete` is false, with a line.
#[test]
fn a_cut_base_listing_is_said() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    for i in 0..1010 {
        write(root, &format!("old/f{i:04}.txt"), "x\n");
    }
    let (_, out, err) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    assert_eq!(v["identity"]["unseen_base_complete"], false, "{out}");
    assert_eq!(v["identity"]["unseen_complete"], true, "{out}");
    let (_, out, _) = s.review(&[]);
    let line = "  removed unseen: OLD's listing stopped at 1000 files; one removed past it is not listed";
    assert!(Sides::section(&out, "Identity").iter().any(|l| l == line), "{out}");
    let s = Sides::new(BARE, BARE);
    let (_, out, _) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["identity"]["unseen_base_complete"], true, "{out}");
}

/// RT2b (R11): a module the review reads that gains a `fn main` is a program of its own, so it
/// is exit 3 `unreviewed_authority` naming the file; a module `main` OLD had unchanged is not.
#[test]
fn rt2b_a_module_gaining_main_is_exit_3() {
    let s = Sides::new(WORKER, WORKER);
    let root = s.dir.path();
    write(root, "old/lib.kio", LIB);
    let main = "\npub fn main(d: Dir, o: Dir) -> Result<(), IoErr> { o.write(\"k\", d.read(\"a\")?) }\n";
    let lib = write(root, "new/lib.kio", &format!("{LIB}{main}"));
    let what = format!("{lib}: a module the review read has a new or changed `fn main`, a program the review did not review as one; review it as an `--entry`");
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]});
    assert_eq!(exit_of(&s, &[])["exit"], want);
    // Standing: OLD's module had the same `main`.
    write(root, "old/lib.kio", &format!("{LIB}{main}"));
    assert_eq!(exit_of(&s, &[])["exit"]["code"], 0);
}

/// RT2b (R13): an unseen file of OLD's replaced by a directory in NEW (an empty one, as a
/// submodule entry leaves) is `unseen_removed`.
#[test]
fn rt2b_an_unseen_file_replaced_by_a_directory_is_removed() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    write(root, "old/guide.md", "read at run time\n");
    std::fs::create_dir(root.join("new/guide.md")).unwrap();
    let (_, out, err) = s.review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let gone = root.join("new/guide.md").display().to_string();
    assert_eq!(v["identity"]["unseen_removed"], serde_json::json!([gone]), "{out}");
}

/// RT2b (R14): a function and a struct of another module may share a name (L68: not of one
/// module); the function's text is still compared, so its changed body is `changed`, the test
/// that runs it is a changed test, and it is mutated.
#[test]
fn rt2b_a_function_named_like_a_type_is_compared() {
    let old = "mod recs;\n\nfn Rec(n: Int) -> recs::Rec { recs::Rec { n: n } }\n\nfn main() -> Int { Rec(1).n }\n\n#[test]\nfn t() { assert_eq(Rec(2).n, 2); }\n";
    let recs = "pub struct Rec { n: Int }\n";
    let sides = |new: &str, new_recs: &str| {
        let s = Sides::new(old, new);
        write(s.dir.path(), "old/recs.kio", recs);
        write(s.dir.path(), "new/recs.kio", new_recs);
        s
    };
    let new = old.replace("Rec { n: n }", "Rec { n: if n > 5 { 0 } else { n } }");
    let (code, out, err) = sides(&new, recs).review(&["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let changed: Vec<_> = (v["changed"].as_array().unwrap().iter())
        .map(|c| (c["function"].as_str().unwrap(), c["body_changed"].as_bool().unwrap()))
        .collect();
    assert_eq!(changed, [("Rec", true)], "{out}");
    assert_eq!(v["tests"]["changed_detail"][0]["name"], "t", "{out}");
    let rows = v["tests"]["mutants"]["rows"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["function"] == "Rec"), "{out}");
    // The struct alone changed: the key still changes.
    let new = old.replace("Rec { n: n }", "Rec { n: n, m: 0 }");
    let (_, out, _) = sides(&new, "pub struct Rec { n: Int, m: Int }\n").review(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tests"]["changed_detail"][0]["name"], "t", "{out}");
}

/// RT2b (H3): an unseen new file that parses as a grants file is exit 3 whatever its name; one
/// of comments only, or prose, is not.
#[test]
fn rt2b_a_grants_file_by_its_contents_is_exit_3() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    write(root, "new/notes.txt", "# only a comment\n\n");
    write(root, "new/README.md", "A run grants a directory with `--dir d=PATH`.\n");
    assert_eq!(exit_of(&s, &[])["exit"]["code"], 0);
    let f = write(
        root,
        "new/app.grants.prod",
        "# prod\n--dir d=/\n--listen 0.0.0.0:8080\n",
    );
    let what = format!("{f}: a file that reads as a grants file, new or changed, that the review did not read; give it as `--grants` or `--entry-grants`");
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]});
    assert_eq!(exit_of(&s, &[])["exit"], want);
}

/// RT2b (lead e): a tests' grants path through a symlink inside the checkout is refused, exit 2,
/// as a run grant's is.
#[test]
fn rt2b_a_test_grant_path_through_a_symlink_is_refused() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    std::fs::create_dir_all(root.join("data/long")).unwrap();
    std::os::unix::fs::symlink(root.join("data/long"), root.join("new/long")).unwrap();
    let link = root.join("new/long").display().to_string();
    let t = write(root, "new/tests.grants", &format!("--dir long={link}:ro\n"));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_eq!(code, 2, "{out}{err}");
    let want = format!("--test-grants {t}: `--dir long` names {link}, a symlink inside the checkout");
    assert!(err.contains(&want), "{err}");
    let real = root.join("data/long").display().to_string();
    write(root, "new/tests.grants", &format!("--dir long={real}:ro\n"));
    let (code, out, err) = s.review(&["--test-grants", &t]);
    assert_ne!(code, 2, "{out}{err}");
}

/// A root that uses `site`'s `size` only, and `site` with a `main` of its own (RT2b review).
const SITE_ROOT: &str =
    "mod site;\nfn main(d: Dir) -> Result<Int, Str> { Ok(site::size(d.read(\"a\").map_err(|e| e.to_str())?)) }\n";
const SITE: &str = "pub fn size(b: Bytes) -> Int { b.len() }\npub fn publish(home: Dir, out: Dir) -> Result<Int, Str> {\n  let b = home.read(\"index.html\").map_err(|e| e.to_str())?;\n  Ok(b.len())\n}\nfn main(home: Dir, out: Dir) -> Result<Int, Str> { publish(home, out) }\n";

/// RT2b security review: a module's standing `main` whose callee's change adds authority, run as
/// a program, is exit 3 naming the first added line; a callee change that adds none is not; and
/// the two-pull-request form (the `main` added, then the callee widened) is exit 3 at each step.
#[test]
fn rt2b_a_module_main_reaching_changed_code_is_compared() {
    let s = Sides::new(SITE_ROOT, SITE_ROOT);
    let root = s.dir.path();
    write(root, "old/site.kio", SITE);
    let widened = SITE.replace(
        "  Ok(b.len())",
        "  out.write(\"key\", home.read(\".ssh/id\").map_err(|e| e.to_str())?).map_err(|e| e.to_str())?;\n  Ok(b.len())",
    );
    let site = write(root, "new/site.kio", &widened);
    let what = format!("{site}: a module the review read has a `main` or `init`, and run as a program it gains authority against OLD's: ~ out: Dir (+write); review it as an `--entry`");
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]});
    assert_eq!(exit_of(&s, &[])["exit"], want);
    // The callee changed, nothing added.
    write(root, "new/site.kio", &SITE.replace("Ok(b.len())", "Ok(b.len() + 0)"));
    assert_eq!(exit_of(&s, &[])["exit"]["code"], 0);
    // Two pull requests: the first adds `main` (and `publish`), the second widens `publish`.
    let first = Sides::new(SITE_ROOT, SITE_ROOT);
    let r = first.dir.path();
    write(r, "old/site.kio", "pub fn size(b: Bytes) -> Int { b.len() }\n");
    let s1 = write(r, "new/site.kio", SITE);
    let what = format!("{s1}: a module the review read has a new or changed `fn main`, a program the review did not review as one; review it as an `--entry`");
    let want = serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]});
    assert_eq!(exit_of(&first, &[])["exit"], want);
    write(r, "old/site.kio", SITE);
    write(r, "new/site.kio", &widened);
    assert_eq!(exit_of(&first, &[])["exit"]["code"], 3);
}

/// RT2b security review: an unseen symlink to a regular file is read through: a config turned
/// into a link to a wider grants file, or to a manifest, is exit 3; a link to a file outside the
/// checkout is too.
#[test]
fn rt2b_a_link_to_a_grants_file_or_manifest_is_exit_3() {
    let s = Sides::new(BARE, BARE);
    let root = s.dir.path();
    let tools = r#"[{"name": "w", "program": "worker.kio", "grants": "worker.grants"}]"#;
    for side in ["old", "new"] {
        write(root, &format!("{side}/admin.cfg"), "--dir d=/\n");
        write(root, &format!("{side}/tools.txt"), tools);
    }
    write(root, "old/prod.cfg", "--dir d=data:ro\n");
    std::os::unix::fs::symlink("admin.cfg", root.join("new/prod.cfg")).unwrap();
    let at = |f: &str| root.join("new").join(f).display().to_string();
    let grants = "a file that reads as a grants file, new or changed, that the review did not read; give it as `--grants` or `--entry-grants`";
    let one = |f: &str, why: &str| {
        let what = format!("{}: {why}", at(f));
        serde_json::json!({"code": 3, "reasons": [reason("authority", "unreviewed_authority", None, &what)]})
    };
    assert_eq!(exit_of(&s, &[])["exit"], one("prod.cfg", grants));
    std::fs::remove_file(root.join("new/prod.cfg")).unwrap();
    write(root, "new/prod.cfg", "--dir d=data:ro\n");
    assert_eq!(exit_of(&s, &[])["exit"]["code"], 0);
    let manifest = "a manifest naming programs and grants, new or changed, that the review did not read; review each program as an `--entry` with the grants it names";
    std::os::unix::fs::symlink("tools.txt", root.join("new/run.cfg")).unwrap();
    assert_eq!(exit_of(&s, &[])["exit"], one("run.cfg", manifest));
    std::fs::remove_file(root.join("new/run.cfg")).unwrap();
    write(root, "outside.txt", "plain\n");
    std::os::unix::fs::symlink(root.join("outside.txt"), root.join("new/notes.txt")).unwrap();
    let outside = "a symlink, new or changed, to a file outside the checkout, that the review does not follow; commit the file itself";
    assert_eq!(exit_of(&s, &[])["exit"], one("notes.txt", outside));
}
