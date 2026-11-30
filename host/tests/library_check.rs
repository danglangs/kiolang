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

/// `git args..` in `dir`, which must succeed; its stdout trimmed.
fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `(exit code, stdout and stderr)` of libs/check.sh in `root`, with `KIO` set to `kio`.
fn check_sh(root: &std::path::Path, kio: &str) -> (i32, String) {
    let out = Command::new("sh")
        .arg(root.join("libs/check.sh"))
        .env("KIO", kio)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap(), text)
}

/// A checkout holding libs/check.sh and one library, `demo`, whose two examples share a module
/// beside them; committed twice, the second commit changing `host/`. The two commits' ids.
fn checkout(root: &std::path::Path) -> (String, String) {
    let files = [
        ("libs/demo/demo.kio", "pub fn twice(n: Int) -> Int { n * 2 }\n"),
        (
            "libs/demo/tests.kio",
            "mod demo;\n#[test]\nfn t() { assert_eq(demo::twice(2), 4); }\n",
        ),
        ("libs/demo/README.md", "demo\n"),
        ("libs/demo/authority.txt", "twice : none\n"),
        ("libs/demo/examples/kio.deps", "demo ../demo.kio\n"),
        (
            "libs/demo/examples/shared.kio",
            "pub fn four() -> Int { demo::twice(2) }\n",
        ),
        (
            "libs/demo/examples/app.kio",
            "mod demo;\nmod shared;\nfn main() -> Int { shared::four() }\n",
        ),
        (
            "libs/demo/examples/other.kio",
            "mod demo;\nmod shared;\nfn main() -> Int { shared::four() + 1 }\n",
        ),
        ("host/main.rs", "1\n"),
    ];
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../libs/check.sh");
    std::fs::copy(script, root.join("libs/check.sh")).unwrap();
    let examples = root.join("libs/demo/examples");
    for ex in ["app.kio", "other.kio"] {
        assert_eq!(kio(&examples, &["deps", "pin", ex]).0, 0);
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "a"]);
    let a = git(root, &["rev-parse", "--short", "HEAD"]);
    std::fs::write(root.join("host/main.rs"), "2\n").unwrap();
    git(root, &["commit", "-qam", "b"]);
    (a, git(root, &["rev-parse", "--short", "HEAD"]))
}

/// A script that runs kio, but prints `kio 0.1.13 (<commit>)` for `--version` and fails
/// `kio check demo/demo.kio` with `fail`, as a kio before LIB10 did.
fn fake_kio(dir: &std::path::Path, commit: &str, fail: bool) -> String {
    use std::os::unix::fs::PermissionsExt;
    let check = match fail {
        true => "[ \"$1 $2\" = \"check demo/demo.kio\" ] && { echo 'error: no `main` function' >&2; exit 1; }\n",
        false => "",
    };
    let path = dir.join(format!("kio-{commit}-{fail}"));
    let text = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'kio 0.1.13 ({commit})'; exit 0; }}\n{check}exec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_kio")
    );
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

/// LIB16: an example module without `main` that its siblings declare sits beside them, checked
/// through them; when the authority step fails, a kio built before this checkout's compiler is
/// named, and only a current one is told to rewrite authority.txt.
#[test]
fn check_sh_shared_modules_and_a_stale_kio() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (a, b) = checkout(root);
    let (code, out) = check_sh(root, env!("CARGO_BIN_EXE_kio"));
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("demo/examples/shared.kio: a module, checked through app.kio other.kio\n"),
        "{out}"
    );
    assert!(!out.contains("FAIL"), "{out}");

    let old = fake_kio(root, &a, true);
    let (code, out) = check_sh(root, &old);
    assert_eq!(code, 1, "{out}");
    let rebuild = format!("{old} (kio 0.1.13 ({a})) predates this checkout's compiler: rebuild it (cargo build --release -p kio) and run again");
    assert!(
        out.contains(&format!("FAIL demo: kio check demo.kio; {rebuild}\n")),
        "{out}"
    );
    assert!(out.contains("error: no `main` function"), "{out}");

    std::fs::write(root.join("libs/demo/authority.txt"), "twice : old\n").unwrap();
    let (code, out) = check_sh(root, &fake_kio(root, &a, false));
    assert_eq!(code, 1, "{out}");
    let rebuild = rebuild.replace(&old, &fake_kio(root, &a, false));
    assert!(
        out.contains(&format!("FAIL demo: authority differs; {rebuild}\n")),
        "{out}"
    );
    let current = fake_kio(root, &b, false);
    let (code, out) = check_sh(root, &current);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("FAIL demo: authority changed; review it, then: "), "{out}");
}
