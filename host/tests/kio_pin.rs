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
