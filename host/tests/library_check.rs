//! LIB10: `kio check` on a file with `pub fn`s and no `main` prints each `pub fn`'s report line.
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..` in `dir`.
fn kio(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

const LIB: &str = "\
pub fn save(d: Dir, name: Str) -> Result<(), IoErr> { write_it(d, name) }
fn write_it(d: Dir, name: Str) -> Result<(), IoErr> { d.write(name, \"x\".to_bytes()) }
pub fn twice(n: Int) -> Int { n * 2 }
fn helper(n: Int) -> Int { n + 1 }
#[test]
fn t() { assert_eq(twice(helper(1)), 4); }
";

#[test]
fn a_library_reports_each_pub_fn() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("lib.kio"), LIB).unwrap();
    // A capability-taking `pub fn` (through a private helper), a pure one; private helpers and
    // the test are not listed. `--all` prints the same.
    let want = "save  : d write\ntwice : none\n";
    for args in [&["check", "lib.kio"][..], &["check", "lib.kio", "--all"]] {
        assert_eq!(kio(t.path(), args), (0, want.to_string(), String::new()), "{args:?}");
    }
    let (code, out, _) = kio(t.path(), &["check", "lib.kio", "--json"]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(j["ok"], true);
    assert_eq!(j["report"], serde_json::json!(["save  : d write", "twice : none"]));
    assert_eq!(j["report_tests"], serde_json::json!([]));
    // `kio run` still needs `main`, with its hint.
    let (code, _, err) = kio(t.path(), &["run", "lib.kio"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("no `main` function") && err.contains("hint: add `fn main() { .. }`"),
        "{err}"
    );
}

#[test]
fn a_library_that_does_not_check_shows_its_errors() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("lib.kio"), "pub fn f() -> Int { nope }\n").unwrap();
    let (code, out, err) = kio(t.path(), &["check", "lib.kio"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("nope") && !err.contains("main"), "{err}");
}
