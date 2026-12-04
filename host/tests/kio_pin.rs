//! REL6: a grants file's `--kio VERSION [sha256:HEX]` line pins the kio a deployment runs. The
//! running binary's version and the sha256 of its executable must match, or the run is refused
//! before any grant opens; the audit start line and `--json`'s `used` name the kio and the
//! grants file's hash.
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const APP: &str = "fn main(db: Db) -> Result<Str, Str> {\n  Ok(\"hi\")\n}\n";

/// `(exit code, stdout, stderr)` of `kio args..` in `dir`.
fn kio(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

fn hex(bytes: &[u8]) -> String {
    lang::digest::to_hex(&lang::digest::sha256(bytes))
}

/// The sha256 of the kio binary under test, read here.
fn binary_sha256() -> String {
    hex(&std::fs::read(env!("CARGO_BIN_EXE_kio")).unwrap())
}

/// A directory with `app.kio` and `app.grants` (`pin`, then a `--db` grant to `store.db`).
fn setup(pin: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("app.kio"), APP).unwrap();
    std::fs::write(t.path().join("app.grants"), format!("{pin}\n--db db=store.db\n")).unwrap();
    t
}

#[test]
fn version_sha256_prints_the_line_to_pin() {
    let t = tempfile::tempdir().unwrap();
    let (code, out, err) = kio(t.path(), &["--version", "--sha256"]);
    assert_eq!(code, 0, "{err}");
    let want = format!("--kio {} sha256:{}\n", env!("CARGO_PKG_VERSION"), binary_sha256());
    assert_eq!(out, want);
}

#[test]
fn a_matching_pin_runs_and_the_start_line_names_kio_and_the_grants() {
    let (version, sha) = (env!("CARGO_PKG_VERSION"), binary_sha256());
    for pin in [format!("--kio {version} sha256:{sha}"), format!("--kio {version}")] {
        let t = setup(&pin);
        let d = t.path();
        let (code, out, err) = kio(d, &["run", "app.kio", "--grants", "app.grants", "--audit", "a.log"]);
        assert_eq!((code, out.as_str()), (0, "hi\n"), "{pin}: {err}");
        let log = std::fs::read_to_string(d.join("a.log")).unwrap();
        let start: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        let grants = hex(&std::fs::read(d.join("app.grants")).unwrap());
        assert_eq!(start["kio"], version);
        assert_eq!(start["kio_sha256"], sha.as_str());
        assert_eq!(start["grants_sha256"], grants.as_str());
        // `kio check --grants` passes too, and `--json`'s `used` holds the same three keys.
        assert_eq!(kio(d, &["check", "app.kio", "--grants", "app.grants"]).0, 0);
        let (_, out, _) = kio(d, &["run", "app.kio", "--grants", "app.grants", "--json"]);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            (&v["used"]["kio"], &v["used"]["kio_sha256"], &v["used"]["grants_sha256"]),
            (
                &Value::from(version),
                &Value::from(sha.as_str()),
                &Value::from(grants.as_str())
            )
        );
    }
}

#[test]
fn without_a_grants_file_grants_sha256_is_null() {
    let t = setup("");
    let d = t.path();
    let (code, _, err) = kio(d, &["run", "app.kio", "--db", "db=:memory:", "--audit", "a.log"]);
    assert_eq!(code, 0, "{err}");
    let log = std::fs::read_to_string(d.join("a.log")).unwrap();
    let start: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(start["grants_sha256"], Value::Null);
    assert_eq!(start["kio_sha256"], binary_sha256().as_str());
}

/// A version or a sha256 that differs is refused, exit 2, before the `--db` file is created
/// (H50's rule), by `kio run`, `kio run --listen` and `kio check --grants` alike.
#[test]
fn a_mismatch_is_refused_before_any_store_is_created() {
    let (version, sha) = (env!("CARGO_PKG_VERSION"), binary_sha256());
    let other = "0".repeat(64);
    let cases = [
        (
            "--kio 0.0.1".to_string(),
            format!("app.grants:1: this program is pinned to kio 0.0.1; this is kio {version} sha256:{sha}"),
            "hint: run the pinned kio (https://github.com/danglangs/kiolang/releases/tag/v0.0.1)",
        ),
        (
            format!("--kio 0.0.1 sha256:{sha}"),
            format!("app.grants:1: this program is pinned to kio 0.0.1 sha256:{sha}; this is kio {version} sha256:{sha}"),
            "hint: run the pinned kio",
        ),
        (
            format!("--kio {version} sha256:{other}"),
            format!("app.grants:1: this program is pinned to kio {version} sha256:{other}; this is kio {version} sha256:{sha}"),
            "hint: this binary is another build of",
        ),
    ];
    for (pin, msg, hint) in cases {
        let t = setup(&pin);
        let d = t.path();
        let runs: [&[&str]; 3] = [
            &["run", "app.kio", "--grants", "app.grants"],
            &["run", "app.kio", "--grants", "app.grants", "--listen", "127.0.0.1:0"],
            &["check", "app.kio", "--grants", "app.grants"],
        ];
        for args in runs {
            let (code, _, err) = kio(d, args);
            assert_eq!(code, 2, "{pin} {args:?}: {err}");
            assert!(
                err.contains(&msg) && err.contains(hint),
                "{pin} {args:?}:\nwant {msg} .. {hint}\ngot  {err}"
            );
            assert!(!d.join("store.db").exists(), "{pin} {args:?}: store.db was created");
        }
    }
}

#[test]
fn a_pin_on_the_command_line_is_checked_too() {
    let t = setup("");
    let (code, _, err) = kio(t.path(), &["run", "app.kio", "--db", "db=store.db", "--kio", "0.0.1"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--kio: this program is pinned to kio 0.0.1;"), "{err}");
    assert!(!t.path().join("store.db").exists());
}

#[test]
fn a_malformed_or_repeated_pin_is_refused() {
    let version = env!("CARGO_PKG_VERSION");
    let form = "hint: write `--kio VERSION` or `--kio VERSION sha256:HEX` (64 hex digits), as `kio --version --sha256` prints it";
    let cases = [
        (
            "--kio v0.1.31".to_string(),
            "app.grants:1: `--kio v0.1.31` is not a kio pin",
            form,
        ),
        (
            "--kio 0.1".to_string(),
            "app.grants:1: `--kio 0.1` is not a kio pin",
            form,
        ),
        (format!("--kio {version} abc"), "is not a kio pin", form),
        (format!("--kio {version} sha256:abc"), "is not a kio pin", form),
        (
            format!("--kio {version} sha256:{} x", "a".repeat(64)),
            "is not a kio pin",
            form,
        ),
        (
            format!("--kio {version}\n--kio {version}"),
            "`--kio` is given twice in app.grants, lines 1 and 2",
            "hint: give it once",
        ),
    ];
    for (pin, msg, hint) in cases {
        let t = setup(&pin);
        let (code, _, err) = kio(t.path(), &["run", "app.kio", "--grants", "app.grants"]);
        assert_eq!(code, 2, "{pin}: {err}");
        assert!(
            err.contains(msg) && err.contains(hint),
            "{pin}:\nwant {msg} .. {hint}\ngot  {err}"
        );
        assert!(!t.path().join("store.db").exists());
    }
    let t = setup(&format!("--kio {version}"));
    let (code, _, err) = kio(
        t.path(),
        &["run", "app.kio", "--grants", "app.grants", "--kio", version],
    );
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("`--kio` is given in app.grants:1 and on the command line"),
        "{err}"
    );
}

/// Review M1: flags given on the command line beside the grants file widen what ran while
/// `grants_sha256` stays the file's; `cli_grants` lists them, a command-line pin too.
#[test]
fn flags_beside_the_grants_file_are_listed_in_cli_grants() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    std::fs::write(
        d.join("h.kio"),
        "fn main(api: Http) -> Result<Str, Str> { Ok(\"hi\") }\n",
    )
    .unwrap();
    std::fs::write(d.join("h.grants"), "--http api=example.com\n").unwrap();
    let start = |log: &str| -> Value {
        let text = std::fs::read_to_string(d.join(log)).unwrap();
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    let (code, _, err) = kio(d, &["run", "h.kio", "--grants", "h.grants", "--audit", "a.log"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(start("a.log")["cli_grants"], serde_json::json!(["--audit a.log"]));
    let args = [
        "run",
        "h.kio",
        "--grants",
        "h.grants",
        "--http-methods",
        "api=POST,DELETE",
        "--fuel",
        "99999",
        "--kio",
        env!("CARGO_PKG_VERSION"),
        "--audit",
        "b.log",
    ];
    let (code, _, err) = kio(d, &args);
    assert_eq!(code, 0, "{err}");
    let (a, b) = (start("a.log"), start("b.log"));
    assert_eq!(a["grants_sha256"], b["grants_sha256"]);
    let pin = format!("--kio {}", env!("CARGO_PKG_VERSION"));
    let want = serde_json::json!(["--http-methods api=POST,DELETE", "--fuel 99999", pin, "--audit b.log"]);
    assert_eq!(b["cli_grants"], want);
    // `--json`'s `used` the same; without a grants file every flag is the command line's.
    let (_, out, _) = kio(d, &["run", "h.kio", "--http", "api=example.com", "--json"]);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["used"]["cli_grants"], serde_json::json!(["--http api=example.com"]));
    assert_eq!(v["used"]["grants_sha256"], Value::Null);
}

#[test]
fn a_server_start_line_names_the_kio_and_the_grants() {
    use std::io::BufRead;
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let web = "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {\n  res.send(200, [], [], \"a\".to_bytes())?;\n  Ok(())\n}\n";
    std::fs::write(d.join("web.kio"), web).unwrap();
    let grants = format!("--kio {}\n--listen 127.0.0.1:0\n", env!("CARGO_PKG_VERSION"));
    std::fs::write(d.join("web.grants"), &grants).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["run", "web.kio", "--grants", "web.grants", "--audit", "a.log"])
        .current_dir(d)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let err = std::io::BufReader::new(child.stderr.take().unwrap());
    let listening = err.lines().map_while(Result::ok).any(|l| l.starts_with("listening on"));
    let _ = child.kill();
    let _ = child.wait();
    assert!(listening);
    let log = std::fs::read_to_string(d.join("a.log")).unwrap();
    let start: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(start["kio"], env!("CARGO_PKG_VERSION"));
    assert_eq!(start["kio_sha256"], binary_sha256().as_str());
    assert_eq!(start["grants_sha256"], hex(grants.as_bytes()).as_str());
    assert_eq!(start["cli_grants"], serde_json::json!(["--audit a.log"]));
}

#[test]
fn kio_test_refuses_a_mismatched_pin_and_takes_none_on_its_command_line() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    std::fs::write(d.join("t.kio"), "#[test]\nfn one() { assert_eq(1, 1); }\n").unwrap();
    std::fs::write(d.join("t.grants"), "--kio 0.0.1\n").unwrap();
    let (code, _, err) = kio(d, &["test", "t.kio", "--grants", "t.grants"]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("t.grants:1: this program is pinned to kio 0.0.1;"),
        "{err}"
    );
    let (code, _, err) = kio(d, &["test", "t.kio", "--kio", "0.0.1"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("hint: pin the kio in the --grants file"), "{err}");
    assert!(!err.contains("grants in a"), "{err}");
}

/// Review L2: `kio review` reports NEW's `--grants` pin as a grants file that does not bind
/// (exit 1, the page printed); a `--test-grants` pin is refused before anything runs (exit 2).
#[test]
fn kio_review_reports_a_grants_pin_and_refuses_a_test_grants_pin() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let app = "fn main(d: Dir) -> Result<(), IoErr> { let _ = d.read(\"a.txt\")?; Ok(()) }\n";
    std::fs::write(d.join("old.kio"), app).unwrap();
    std::fs::write(d.join("new.kio"), app).unwrap();
    std::fs::write(d.join("bad.grants"), "--kio 0.0.1\n--dir d=.\n").unwrap();
    let review = ["review", "new.kio", "--base", "old.kio", "--mutants", "0"];
    let (code, out, err) = kio(d, &[&review[..], &["--grants", "bad.grants"]].concat());
    assert_eq!(code, 1, "{out}{err}");
    let row = "error        --grants bad.grants does not bind to new.kio's main:";
    let why = "bad.grants:1: this program is pinned to kio 0.0.1;";
    assert!(out.contains(row) && out.contains(why), "{out}{err}");
    let (code, out, err) = kio(d, &[&review[..], &["--test-grants", "bad.grants"]].concat());
    assert_eq!(code, 2, "{out}{err}");
    assert!(
        out.is_empty() && err.contains("bad.grants:1: this program is pinned to kio 0.0.1;"),
        "{out}{err}"
    );
}

/// A kio whose executable cannot be read refuses a hash pin, and runs a version pin with
/// `kio_sha256` `null`.
#[test]
fn an_unreadable_kio_refuses_a_hash_pin() {
    use std::os::unix::fs::PermissionsExt;
    let (version, sha) = (env!("CARGO_PKG_VERSION"), binary_sha256());
    let t = setup(&format!("--kio {version} sha256:{sha}"));
    let d = t.path();
    let exe = d.join("kio");
    std::fs::copy(env!("CARGO_BIN_EXE_kio"), &exe).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o111)).unwrap();
    let run = |args: &[&str]| Command::new(&exe).args(args).current_dir(d).output().unwrap();
    let out = run(&["run", "app.kio", "--grants", "app.grants"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("and the running kio cannot be read to hash it"), "{err}");
    assert!(err.contains(&format!(
        "hint: run kio from a file it can read, or pin the version alone: `--kio {version}`"
    )));
    assert!(!d.join("store.db").exists());
    std::fs::write(d.join("app.grants"), format!("--kio {version}\n--db db=store.db\n")).unwrap();
    let out = run(&["run", "app.kio", "--grants", "app.grants", "--audit", "a.log"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let log = std::fs::read_to_string(d.join("a.log")).unwrap();
    let start: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(start["kio_sha256"], Value::Null);
}

/// Review L1 (macOS): a kio started from a path another file is renamed over before it opens
/// its executable hashes nothing (the opened file is not the mapped one), so a hash pin refuses.
#[cfg(target_os = "macos")]
#[test]
fn a_kio_replaced_at_its_path_before_it_opens_itself_refuses_a_hash_pin() {
    use std::ffi::CString;
    let (version, sha) = (env!("CARGO_PKG_VERSION"), binary_sha256());
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    std::fs::write(d.join("app.kio"), APP).unwrap();
    let store = d.join("store.db");
    let grants = format!("--kio {version} sha256:{sha}\n--db db={}\n", store.display());
    std::fs::write(d.join("app.grants"), grants).unwrap();
    // Two copies, same bytes, different files.
    let (exe, swap) = (d.join("kio"), d.join("swap"));
    std::fs::copy(env!("CARGO_BIN_EXE_kio"), &exe).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_kio"), &swap).unwrap();
    let c = |p: &Path| CString::new(p.to_str().unwrap()).unwrap();
    let args = [
        c(&exe),
        CString::new("run").unwrap(),
        c(&d.join("app.kio")),
        CString::new("--grants").unwrap(),
        c(&d.join("app.grants")),
    ];
    let mut argv: Vec<*mut libc::c_char> = args.iter().map(|a| a.as_ptr() as *mut _).collect();
    argv.push(std::ptr::null_mut());
    let envp: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
    let mut pid: libc::pid_t = 0;
    // SAFETY: plain posix_spawn of a suspended child with NUL-terminated argv and envp.
    let status = unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        assert_eq!(libc::posix_spawnattr_init(&mut attr), 0);
        assert_eq!(
            libc::posix_spawnattr_setflags(&mut attr, libc::POSIX_SPAWN_START_SUSPENDED as _),
            0
        );
        let path = c(&exe);
        assert_eq!(
            libc::posix_spawn(
                &mut pid,
                path.as_ptr(),
                std::ptr::null(),
                &attr,
                argv.as_ptr(),
                envp.as_ptr()
            ),
            0
        );
        libc::posix_spawnattr_destroy(&mut attr);
        std::fs::rename(&swap, &exe).unwrap();
        libc::kill(pid, libc::SIGCONT);
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
        status
    };
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 2,
        "status {status}"
    );
    assert!(!store.exists());
}
