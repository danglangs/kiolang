//! L54: until C30 compiles clauses, the compiled paths refuse a contracted program instead of
//! erasing its contract; `kio check` notes the contract after the function's line.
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

const PROG: &str = "fn main() -> Int { half(4) }

#[requires(n >= 0)]
#[ensures(result * 2 <= n)]
fn half(n: Int) -> Int { n / 2 }

#[test]
fn halves() { assert_eq(half(4), 2); }
";

#[test]
fn compiled_test_and_run_refuse_a_contracted_program() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), PROG).unwrap();
    let hint = "hint: `kio test` and `kio run` compile the program, and compiled code does not check \
                `#[requires]`/`#[ensures]` yet (C30); remove the contract to run it now";
    // `kio test`: every test fails with it (the program is lowered per test), on stdout.
    let (code, out, err) = kio(t.path(), &["test", "prog.kio"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        out,
        format!("FAIL halves\n  prog.kio:3:1: contracts are not compiled yet\n  {hint}\n0 passed, 1 failed\n")
    );
    // `kio run`: the error, on stderr, before anything runs.
    let (code, out, err) = kio(t.path(), &["run", "prog.kio"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(out, "");
    assert_eq!(
        err,
        format!("prog.kio:3:1: error: contracts are not compiled yet\n  {hint}\n")
    );
    // Without the contract both run.
    let plain: String = PROG
        .lines()
        .filter(|l| !l.starts_with("#[requires") && !l.starts_with("#[ensures"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(t.path().join("plain.kio"), plain).unwrap();
    assert_eq!(kio(t.path(), &["test", "plain.kio"]).0, 0);
    assert_eq!(kio(t.path(), &["run", "plain.kio"]).1.trim_end(), "2");
}

#[test]
fn check_notes_the_contract_and_its_mode() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("prog.kio"), PROG).unwrap();
    let (code, out, err) = kio(t.path(), &["check", "prog.kio"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "main : none\nhalf : none  (contract: 2 clauses, checked in tests)\n"
    );
}
