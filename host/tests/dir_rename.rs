//! H86: `Dir.rename` gives one regular file a new name inside the grant, never replacing one, on
//! both paths through one host function; each call is audited with both names.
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

/// `src` on `root` granted to `d`, compiled or interpreted: the value (or `error: ..`) and the
/// audit log.
fn run(src: &str, root: &Path, compiled: bool) -> (String, String) {
    let log = Buf::default();
    let dirs = vec![("d".to_string(), kio_host::open_dir(root).unwrap())];
    let paths = vec![("d".to_string(), "/in".to_string())];
    let r: Result<RunResult, _> = if compiled {
        let mut k = Kio::new(Limits::default()).unwrap();
        k.audit(log.clone(), paths);
        k.run(src, dirs)
    } else {
        let mut k = Interp::new(Limits::default()).unwrap();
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
  let pairs = [
    ["f", "moved"], ["moved", "g"], ["missing", "x"], ["nodir/a", "x"], ["moved", "sub/moved"],
    ["sub/moved", "sub/moved"], ["sub", "x"], ["flink", "x"], [".", "x"], ["sub/moved", "dangling"],
    ["sub/moved", "flink"], ["sub/moved", "x/"], ["sub/moved", "nodir/x"], ["sub/moved", "."],
    ["../secret", "x"], ["sub/moved", "../x"], ["..", "x"], ["sub/moved", ".."],
    ["/etc/hosts", "x"], ["sub/moved", "/kio-h86/x"], ["out/x", "y"], ["sub/moved", "out/y"],
    ["rel/x", "y"], ["sub/moved", "rel/y"], ["sub/../../secret", "x"], ["sub/moved", "sub/../../x"],
    ["", "x"], ["sub/moved", ""], ["sub/moved", ".kio-0123456789abcdef.tmp"],
    ["sub/moved", "back"],
  ];
  let mut shown = "";
  for p in pairs { shown = shown + show(d.rename(p[0], p[1])) + " "; }
  Ok(shown + d.list("")?.join(",") + " " + d.read("back")?.to_str())
}"#;

/// Every outcome of the Done list, the same on both paths (the differential), with nothing
/// outside the root touched or made, and an audit line per call naming both names.
#[test]
fn both_paths_agree_on_every_outcome() {
    for compiled in [false, true] {
        let outer = tempfile::tempdir().unwrap();
        let o = outer.path();
        std::fs::create_dir(o.join("outside")).unwrap();
        std::fs::write(o.join("outside/x"), "out").unwrap();
        std::fs::write(o.join("secret"), "s").unwrap();
        let root = o.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("f"), "keep").unwrap();
        std::fs::write(root.join("g"), "other").unwrap();
        symlink("g", root.join("flink")).unwrap();
        symlink("nowhere", root.join("dangling")).unwrap();
        symlink(o.join("outside"), root.join("out")).unwrap();
        symlink("../outside", root.join("rel")).unwrap();
        let (value, log) = run(OUTCOMES, &root, compiled);
        let want = [
            "ok Exists NotFound NotFound ok", // f -> moved -> sub/moved
            "Exists Denied Denied Denied Exists",
            "Exists Denied NotFound Exists",
            "InvalidPath InvalidPath InvalidPath InvalidPath", // `..`
            "InvalidPath InvalidPath",                         // absolute
            "InvalidPath InvalidPath InvalidPath InvalidPath", // symlink to outside
            "InvalidPath InvalidPath",                         // `..` past the root
            "InvalidPath InvalidPath InvalidPath",             // empty, temp name
            "ok",
        ]
        .join(" ");
        assert_eq!(
            value,
            format!(r#"Ok("{want} back,g,sub/ keep")"#),
            "compiled: {compiled}"
        );
        assert_eq!(std::fs::read_to_string(root.join("g")).unwrap(), "other");
        assert_eq!(std::fs::read_dir(root.join("sub")).unwrap().count(), 0);
        assert_eq!(std::fs::read_to_string(o.join("outside/x")).unwrap(), "out");
        assert_eq!(std::fs::read_dir(o.join("outside")).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(o.join("secret")).unwrap(), "s");
        assert!(!o.join("x").exists() && !Path::new("/kio-h86").exists());
        for (from, to, result) in [
            ("f", "moved", "ok"),
            ("moved", "g", "exists"),
            ("missing", "x", "not-found"),
            ("sub", "x", "denied"),
            ("../secret", "x", "invalid-path"),
            ("sub/moved", "out/y", "invalid-path"),
            ("sub/moved", "back", "ok"),
        ] {
            let line = format!(r#""method":"rename","arg":"{from}","bytes":0,"result":"{result}","to":"{to}","#);
            assert!(log.contains(&line), "{line}\n{log}");
        }
        assert_eq!(log.matches(r#""method":"rename""#).count(), 30, "{log}");
    }
}

/// A call the quota stops is logged with its `to` too, and renames nothing.
#[test]
fn the_calls_limit_stops_the_second_rename() {
    for compiled in [false, true] {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("a"), "x").unwrap();
        let src = r#"fn main(d: Dir) -> Result<(), IoErr> { d.rename("a", "b")?; d.rename("b", "c") }"#;
        let log = Buf::default();
        let dirs = vec![("d".to_string(), kio_host::open_dir(t.path()).unwrap())];
        let paths = vec![("d".to_string(), "/in".to_string())];
        let limits = Limits {
            calls: 1,
            ..Limits::default()
        };
        let r = if compiled {
            let mut k = Kio::new(limits).unwrap();
            k.audit(log.clone(), paths);
            k.run(src, dirs)
        } else {
            let mut k = Interp::new(limits).unwrap();
            k.audit(log.clone(), paths);
            k.run(src, dirs)
        };
        assert!(format!("{:#}", r.unwrap_err()).contains("too many host calls"));
        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert!(
            log.contains(r#""arg":"b","bytes":0,"result":"stopped:calls","to":"c","#),
            "{log}"
        );
        assert!(t.path().join("b").exists() && !t.path().join("c").exists());
    }
}

/// On a filesystem without an exclusive rename the file is linked as `to` and `from` unlinked:
/// one name afterwards, an existing `to` refused and kept, never a copy.
#[test]
fn rename_by_link_and_unlink() {
    use std::os::unix::fs::MetadataExt;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir(r.join("sub")).unwrap();
    std::fs::write(r.join("a"), "x").unwrap();
    std::fs::write(r.join("old"), "keep").unwrap();
    let ino = std::fs::metadata(r.join("a")).unwrap().ino();
    let run = |body: &str| {
        let mut kio = Kio::new(Limits::default()).unwrap();
        kio.link_fallback();
        let src = format!("fn main(d: Dir) -> Result<(), IoErr> {{ {body} }}");
        let d = kio_host::open_dir(r).unwrap();
        kio.run(&src, vec![("d".into(), d)]).unwrap().unwrap().value
    };
    assert_eq!(run(r#"d.rename("a", "sub/b")"#), "Ok(())");
    let m = std::fs::metadata(r.join("sub/b")).unwrap();
    assert_eq!((m.ino(), m.nlink()), (ino, 1));
    assert!(!r.join("a").exists());
    assert_eq!(run(r#"d.rename("sub/b", "old")"#), "IoErr::Exists");
    assert_eq!(run(r#"d.rename("sub", "c")"#), "IoErr::Denied");
    assert_eq!(std::fs::read_to_string(r.join("old")).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(r.join("sub/b")).unwrap(), "x");
}

/// No other method covers `rename`: gaining it where `write` and `remove` were is new authority.
#[test]
fn rename_is_standalone_authority() {
    let t = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let p = t.path().join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_string()
    };
    let base = file(
        "base.kio",
        r#"fn main(out: Dir) -> Result<(), IoErr> { out.write("a", "x".to_bytes())?; out.remove("a") }"#,
    );
    let new = file(
        "new.kio",
        r#"fn main(out: Dir) -> Result<(), IoErr> { out.write("a", "x".to_bytes())?; out.rename("a", "b") }"#,
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["check", &new, "--base", &base])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{stdout}");
    assert!(stdout.contains("\n~ out: Dir (+rename -remove)\n"), "{stdout}");
    assert!(!stdout.contains("covered"), "{stdout}");
}

/// guide.md's `land` program runs as the guide says: the first upload stores, the second finds it.
#[test]
fn guide_land_runs_as_shown() {
    let guide = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/guide.md")).unwrap();
    let program = guide.split("```\n").find(|b| b.contains("fn land(")).unwrap();
    for compiled in [false, true] {
        let t = tempfile::tempdir().unwrap();
        let (value, _) = run(&program.replace("files", "d"), t.path(), compiled);
        assert_eq!(value, r#"Ok("true false hello world")"#, "compiled: {compiled}");
        let names: Vec<_> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["stored.txt"]);
    }
    assert!(guide.contains("prints `Ok(\"true false hello world\")` and leaves `stored.txt` alone"));
}

/// A regular `from` swapped for a symlink after the host checked it (a test hook does the swap)
/// is not moved: the host compares the moved entry's identity with the file it checked, puts
/// the symlink back and refuses, on the rename and on the link fallback.
#[test]
fn a_swap_after_the_check_is_put_back() {
    for fallback in [false, true] {
        let outer = tempfile::tempdir().unwrap();
        std::fs::write(outer.path().join("secret"), "s").unwrap();
        let r = outer.path().join("root");
        std::fs::create_dir(&r).unwrap();
        std::fs::write(r.join("hook-swap"), "x").unwrap();
        symlink("../secret", r.join("hook-swap.link")).unwrap();
        let mut kio = Kio::new(Limits::default()).unwrap();
        if fallback {
            kio.link_fallback();
        }
        let src = r#"fn main(d: Dir) -> Result<(), IoErr> { d.rename("hook-swap", "to") }"#;
        let d = kio_host::open_dir(&r).unwrap();
        let value = kio.run(src, vec![("d".into(), d)]).unwrap().unwrap().value;
        assert_eq!(value, "IoErr::Denied", "fallback: {fallback}");
        assert!(std::fs::symlink_metadata(r.join("to")).is_err(), "fallback: {fallback}");
        assert!(std::fs::symlink_metadata(r.join("hook-swap")).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(outer.path().join("secret")).unwrap(), "s");
    }
}

/// On the link fallback, a `from` another writer replaced between the link and the unlink is
/// left alone (a test hook does the replace): the renamed file is at `to`, the new one at `from`.
#[test]
fn the_fallback_never_unlinks_a_replaced_from() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::write(r.join("hook-replace"), "old").unwrap();
    std::fs::write(r.join("hook-replace.new"), "new").unwrap();
    let mut kio = Kio::new(Limits::default()).unwrap();
    kio.link_fallback();
    let src = r#"fn main(d: Dir) -> Result<(), IoErr> { d.rename("hook-replace", "to") }"#;
    let d = kio_host::open_dir(r).unwrap();
    assert_eq!(kio.run(src, vec![("d".into(), d)]).unwrap().unwrap().value, "Ok(())");
    assert_eq!(std::fs::read_to_string(r.join("to")).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(r.join("hook-replace")).unwrap(), "new");
}
