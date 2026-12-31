//! RT3c: every command that takes a program refuses a path whose file name does not end in
//! `.kio`, exit 2, before reading it; modules named by `kio.deps` are not programs.
use std::path::Path;
use std::process::{Command, Stdio};

/// `(exit code, stdout, stderr)` of `kio args..` run in `cwd`.
fn kio(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

const MAIN: &str = "fn main() -> Int {\n    1\n}\n";

fn refused(name: &str, stem: &str) -> String {
    format!("kio: {name}: a kio program's file name ends in .kio\n  hint: rename it {stem}.kio\n")
}

#[test]
fn each_command_refuses_a_program_not_named_kio() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    for f in ["app", "app.txt", "app.KIO", "ok.kio"] {
        std::fs::write(d.join(f), MAIN).unwrap();
    }
    std::fs::write(d.join("empty.grants"), "").unwrap();
    let cases: [(&[&str], &str, &str); 10] = [
        (&["run", "app"], "app", "app"),
        (&["run", "app.txt"], "app.txt", "app"),
        (&["run", "app.KIO"], "app.KIO", "app"),
        (&["run", "missing"], "missing", "missing"),
        (&["check", "app.txt"], "app.txt", "app"),
        (&["check", "app.txt", "--grants", "empty.grants"], "app.txt", "app"),
        (&["check", "ok.kio", "--base", "app.txt"], "app.txt", "app"),
        (&["test", "app.txt"], "app.txt", "app"),
        (&["review", "app.txt", "--base", "ok.kio"], "app.txt", "app"),
        (&["review", "ok.kio", "--base", "app.txt"], "app.txt", "app"),
    ];
    for (args, name, stem) in cases {
        let (code, out, err) = kio(d, args);
        assert_eq!((code, out.as_str(), err), (2, "", refused(name, stem)), "kio {args:?}");
    }
    // A path through directories names the path; the hint the file's stem.
    std::fs::create_dir(d.join("sub")).unwrap();
    std::fs::write(d.join("sub/w.txt"), MAIN).unwrap();
    let (code, _, err) = kio(d, &["run", "sub/w.txt"]);
    assert_eq!((code, err), (2, refused("sub/w.txt", "w")));
    let (code, out, _) = kio(d, &["run", "ok.kio"]);
    assert_eq!((code, out.as_str()), (0, "1\n"));
}

/// `--entry` names a program too, on both sides; a base missing at a non-.kio name is refused
/// rather than read as a new entry.
#[test]
fn review_refuses_an_entry_or_a_missing_base_not_named_kio() {
    let t = tempfile::tempdir().unwrap();
    let (old, new) = (t.path().join("old"), t.path().join("new"));
    for d in [&old, &new] {
        std::fs::create_dir(d).unwrap();
        std::fs::write(d.join("app.kio"), MAIN).unwrap();
        std::fs::write(d.join("worker"), MAIN).unwrap();
    }
    let (code, _, err) = kio(
        t.path(),
        &["review", "new/app.kio", "--base", "old/app.kio", "--entry", "worker"],
    );
    assert_eq!((code, err), (2, refused("new/worker", "worker")));
    let (code, _, err) = kio(t.path(), &["review", "new/app.kio", "--base", "old/gone"]);
    assert_eq!((code, err), (2, refused("old/gone", "gone")));
}

/// A `kio mcp` tool's program is refused at startup (exit 1, as any tool that cannot be served).
#[test]
fn an_mcp_tool_not_named_kio_stops_the_server() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("tool.txt"), MAIN).unwrap();
    let tools = r#"[{"name": "w", "program": "tool.txt", "description": "d"}]"#;
    std::fs::write(t.path().join("tools.json"), tools).unwrap();
    let (code, _, err) = kio(t.path(), &["mcp", "--tools", "tools.json"]);
    let want = "tool `w`: tool.txt: a kio program's file name ends in .kio\n  hint: rename it tool.kio";
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(want), "{err}");
}

/// `kio.deps` may name a module's file anything: only the root is a program.
#[test]
fn a_dependency_keeps_any_file_name() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let web = "pub fn inc(n: Int) -> Int {\n    n + 1\n}\n";
    std::fs::write(d.join("web.txt"), web).unwrap();
    let sha = lang::digest::to_hex(&lang::digest::sha256(web.as_bytes()));
    std::fs::write(d.join("kio.deps"), format!("web  web.txt  sha256:{sha}\n")).unwrap();
    std::fs::write(d.join("app.kio"), "mod web;\nfn main() -> Int {\n    web::inc(1)\n}\n").unwrap();
    let (code, out, err) = kio(d, &["run", "app.kio"]);
    assert_eq!((code, out.as_str()), (0, "2\n"), "{err}");
}
