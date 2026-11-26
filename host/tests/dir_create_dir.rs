//! H43: `Dir.create_dir` makes one directory, on both paths through one host function; any
//! existing name is `Exists`; each call is one `--calls` tick and 0 bytes of `--io`.
use kio_host::{Interp, Kio, Limits, RunResult};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `src` on `root` granted to `d`, compiled or interpreted, under `limits`: the value (or
/// `error: ..`) and the audit log.
fn run(src: &str, root: &Path, compiled: bool, limits: Limits) -> (String, String) {
    let log = Buf::default();
    let dirs = vec![("d".to_string(), kio_host::open_dir(root).unwrap())];
    let paths = vec![("d".to_string(), "/in".to_string())];
    let r: Result<RunResult, _> = if compiled {
        let mut k = Kio::new(limits).unwrap();
        k.audit(log.clone(), paths);
        k.run(src, dirs)
    } else {
        let mut k = Interp::new(limits).unwrap();
        k.audit(log.clone(), paths);
        k.run(src, dirs)
    };
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let value = match r {
        Ok(Ok(o)) => o.value,
        Ok(Err(d)) => format!("error: {}", d[0].message),
        Err(e) => format!("error: {e:#}"),
    };
    (value, text)
}

const OUTCOMES: &str = r#"fn show(r: Result<(), IoErr>) -> Str {
  match r {
    Ok(_) => "ok", Err(IoErr::Exists) => "Exists", Err(IoErr::NotFound) => "NotFound",
    Err(IoErr::InvalidPath) => "InvalidPath", Err(IoErr::Denied) => "Denied", Err(_) => "other",
  }
}
fn main(d: Dir) -> Result<Str, IoErr> {
  let paths = ["sub", "sub", "sub/deeper", "f", "flink", "dangling", "out", "a/b", "f/b", "sub/",
    "", "..", "../x", "/etc", "out/x", "rel"];
  let mut shown = "";
  for p in paths { shown = shown + show(d.create_dir(p)) + " "; }
  d.write("sub/digest.md", "x".to_bytes())?;
  Ok(shown + d.list("sub")?.join(","))
}"#;

/// Every outcome of the Done list, the same on both paths, with nothing made outside the root.
#[test]
fn both_paths_agree_on_every_outcome() {
    for compiled in [false, true] {
        let outer = tempfile::tempdir().unwrap();
        let o = outer.path();
        std::fs::create_dir(o.join("outside")).unwrap();
        let root = o.join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("f"), "keep").unwrap();
        symlink("f", root.join("flink")).unwrap();
        symlink("nowhere", root.join("dangling")).unwrap();
        symlink(o.join("outside"), root.join("out")).unwrap();
        symlink("../outside", root.join("rel")).unwrap();
        let (value, log) = run(OUTCOMES, &root, compiled, Limits::default());
        assert_eq!(
            value,
            r#"Ok("ok Exists ok Exists Exists Exists Exists NotFound NotFound Denied InvalidPath InvalidPath InvalidPath InvalidPath InvalidPath Exists deeper/,digest.md")"#,
            "compiled: {compiled}"
        );
        assert_eq!(std::fs::read_dir(o.join("outside")).unwrap().count(), 0);
        assert!(!o.join("x").exists() && !root.join("nowhere").exists());
        assert_eq!(std::fs::read_to_string(root.join("f")).unwrap(), "keep");
        for (arg, result) in [
            ("sub", "ok"),
            ("sub", "exists"),
            ("a/b", "not-found"),
            ("../x", "invalid-path"),
        ] {
            let line = format!(r#""method":"create_dir","arg":"{arg}","bytes":0,"result":"{result}""#);
            assert!(log.contains(&line), "{line}\n{log}");
        }
    }
}

/// Each call is one `--calls` tick: `--calls 3` stops the fourth, which creates nothing.
#[test]
fn the_calls_limit_stops_the_fourth_create_dir() {
    for compiled in [false, true] {
        let t = tempfile::tempdir().unwrap();
        let src = r#"fn main(d: Dir) -> Result<(), IoErr> {
          d.create_dir("a")?; d.create_dir("b")?; d.create_dir("c")?; d.create_dir("d")
        }"#;
        let limits = Limits {
            calls: 3,
            ..Limits::default()
        };
        let (value, log) = run(src, t.path(), compiled, limits);
        assert!(value.starts_with("error: too many host calls"), "{value}");
        for n in ["a", "b", "c"] {
            assert!(t.path().join(n).is_dir(), "{n}");
        }
        assert!(!t.path().join("d").exists());
        assert!(
            log.contains(r#""method":"create_dir","arg":"d","bytes":0,"result":"stopped:calls""#),
            "{log}"
        );
    }
}

/// A thousand `create_dir`s spend no `--io`: a 10-byte write still fits a 10-byte limit after them.
#[test]
fn create_dir_spends_no_io() {
    for compiled in [false, true] {
        let t = tempfile::tempdir().unwrap();
        let src = r#"fn main(d: Dir) -> Result<(), IoErr> {
          for i in 0..1000 { d.create_dir("d" + i.to_str())?; }
          let again = d.create_dir("d0");
          d.write("f", "0123456789".to_bytes())
        }"#;
        let limits = Limits {
            io: 10,
            ..Limits::default()
        };
        let (value, log) = run(src, t.path(), compiled, limits);
        assert_eq!(value, "Ok(())", "compiled: {compiled}");
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 1001);
        assert!(
            log.contains(r#""event":"end","outcome":"ok","calls":1002,"io":10,"#),
            "{log}"
        );
    }
}

/// No other method can make a directory: gaining `create_dir` where `write` was is new authority.
#[test]
fn create_dir_is_standalone_authority() {
    let t = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let p = t.path().join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_string()
    };
    let base = file(
        "base.kio",
        r#"fn main(out: Dir) -> Result<(), IoErr> { out.write("a", "x".to_bytes()) }"#,
    );
    let new = file(
        "new.kio",
        r#"fn main(out: Dir) -> Result<(), IoErr> { out.create_dir("d")?; out.write("d/a", "x".to_bytes()) }"#,
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["check", &new, "--base", &base])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{stdout}");
    assert!(stdout.starts_with("~ out: Dir (+create_dir)\n"), "{stdout}");
    assert!(!stdout.contains("covered"), "{stdout}");
}
