//! D1: `Dir.list`, `write`, `remove` and `exists` on real temp directories.
use kio_host::{Kio, Limits};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

/// Run `main(d: Dir) -> Result<ty, IoErr>` as `body` on `root` and return the printed value.
fn on(root: &Path, ty: &str, body: &str) -> String {
    let src = format!("fn main(d: Dir) -> Result<{ty}, IoErr> {{ {body} }}");
    let d = kio_host::open_dir(root).unwrap();
    let out = Kio::new(Limits::default()).unwrap().run(&src, vec![("d".into(), d)]);
    out.unwrap().unwrap().value
}

fn list(root: &Path, p: &str) -> String {
    on(root, "List<Str>", &format!("d.list(\"{p}\")"))
}
fn write(root: &Path, p: &str, data: &str) -> String {
    on(root, "()", &format!("d.write(\"{p}\", \"{data}\".to_bytes())"))
}
fn remove(root: &Path, p: &str) -> String {
    on(root, "()", &format!("d.remove(\"{p}\")"))
}
fn exists(root: &Path, p: &str) -> String {
    on(root, "Bool", &format!("d.exists(\"{p}\")"))
}
fn create_dir(root: &Path, p: &str) -> String {
    on(root, "()", &format!("d.create_dir(\"{p}\")"))
}

const OK: &str = "Ok(())";
const NOT_FOUND: &str = "IoErr::NotFound";
const DENIED: &str = "IoErr::Denied";
const INVALID: &str = "IoErr::InvalidPath";
const EXISTS: &str = "IoErr::Exists";

fn mkfifo(p: &Path) {
    assert!(std::process::Command::new("mkfifo").arg(p).status().unwrap().success());
}

/// The names in `root`, sorted.
fn names(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[test]
fn list_sorts_marks_dirs_and_leaves_out_the_rest() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("b"), "").unwrap();
    fs::write(r.join("C"), "").unwrap();
    fs::create_dir(r.join("a")).unwrap();
    fs::write(r.join("a/inner"), "").unwrap();
    symlink("b", r.join("link")).unwrap();
    mkfifo(&r.join("fifo"));
    assert_eq!(list(r, ""), r#"Ok(["C", "a/", "b"])"#);
    assert_eq!(list(r, "."), r#"Ok(["C", "a/", "b"])"#);
    assert_eq!(list(r, "a"), r#"Ok(["inner"])"#);
    assert_eq!(list(r, "missing"), NOT_FOUND);
    assert_eq!(list(r, "b"), DENIED);
    assert_eq!(list(r, "fifo"), DENIED);
}

#[test]
fn list_over_the_cap_is_too_large() {
    let t = tempfile::tempdir().unwrap();
    for i in 0..10_000 {
        fs::write(t.path().join(i.to_string()), "").unwrap();
    }
    let len = "match d.list(\"\") { Ok(n) => Ok(n.len()), Err(e) => Err(e) }";
    assert_eq!(on(t.path(), "Int", len), "Ok(10000)");
    fs::write(t.path().join("one-more"), "").unwrap();
    assert_eq!(on(t.path(), "Int", len), "IoErr::TooLarge");
}

#[test]
fn write_creates_and_replaces_leaving_no_temp() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    assert_eq!(write(r, "f", "one"), OK);
    assert_eq!(write(r, "f", "two"), OK);
    assert_eq!(fs::read(r.join("f")).unwrap(), b"two");
    assert_eq!(write(r, "sub/g", "x"), OK);
    assert_eq!(fs::read(r.join("sub/g")).unwrap(), b"x");
    assert_eq!(names(r), ["f", "sub"]);
    assert_eq!(names(&r.join("sub")), ["g"]);
}

#[test]
fn write_errors_leave_the_filesystem_unchanged() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    fs::write(r.join("target"), "keep").unwrap();
    symlink("target", r.join("link")).unwrap();
    mkfifo(&r.join("fifo"));
    assert_eq!(write(r, "sub", "x"), DENIED);
    assert_eq!(write(r, "link", "x"), DENIED);
    assert_eq!(write(r, "fifo", "x"), DENIED);
    assert_eq!(write(r, "nodir/x", "x"), NOT_FOUND);
    assert_eq!(fs::read(r.join("target")).unwrap(), b"keep");
    assert_eq!(names(r), ["fifo", "link", "sub", "target"]);
    assert_eq!(names(&r.join("sub")), Vec::<String>::new());
}

/// `write` to `link/`, where `link` is a symlink to a directory inside the root, is refused and
/// leaves the link in place. Without the trailing-slash check, cap-std's `symlink_metadata` fails
/// with `ENOTDIR` (read as missing), the temp is created through the link, and `rename` strips the
/// slash and replaces the symlink itself with the file.
#[test]
fn write_to_a_directory_symlink_with_a_trailing_slash_is_denied() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    fs::write(r.join("sub/s"), "s").unwrap();
    symlink("sub", r.join("dlink")).unwrap();
    assert_eq!(write(r, "dlink/", "x"), DENIED);
    assert_eq!(write(r, "dlink//", "x"), DENIED);
    assert_eq!(write(r, "sub/", "x"), DENIED);
    assert!(fs::symlink_metadata(r.join("dlink")).unwrap().is_symlink());
    assert_eq!(names(r), ["dlink", "sub"]);
    assert_eq!(names(&r.join("sub")), ["s"]);
}

/// A write that fails after the temp file is created removes it and keeps the old file.
#[test]
fn failed_write_keeps_the_old_file_and_no_temp() {
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join("f"), "old").unwrap();
    let src = "fn main(d: Dir) -> Result<(), IoErr> { d.write(\"f\", \"new\".to_bytes()) }";
    let mut kio = Kio::new(Limits::default()).unwrap();
    kio.fail_writes();
    let d = kio_host::open_dir(t.path()).unwrap();
    assert_eq!(kio.run(src, vec![("d".into(), d)]).unwrap().unwrap().value, DENIED);
    assert_eq!(fs::read(t.path().join("f")).unwrap(), b"old");
    assert_eq!(names(t.path()), ["f"]);
}

#[test]
fn remove_regular_files_only() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("f"), "").unwrap();
    fs::write(r.join("target"), "").unwrap();
    fs::create_dir(r.join("sub")).unwrap();
    symlink("target", r.join("link")).unwrap();
    mkfifo(&r.join("fifo"));
    assert_eq!(remove(r, "f"), OK);
    assert_eq!(remove(r, "f"), NOT_FOUND);
    assert_eq!(remove(r, "sub"), DENIED);
    assert_eq!(remove(r, "link"), DENIED);
    assert_eq!(remove(r, "fifo"), DENIED);
    assert_eq!(names(r), ["fifo", "link", "sub", "target"]);
}

#[test]
fn exists_files_and_dirs() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("f"), "").unwrap();
    fs::create_dir(r.join("sub")).unwrap();
    assert_eq!(exists(r, "f"), "Ok(true)");
    assert_eq!(exists(r, "sub"), "Ok(true)");
    assert_eq!(exists(r, "missing"), "Ok(false)");
    assert_eq!(exists(r, "f/x"), "Ok(false)");
    // A symlink inside the root is followed, as by `read`; a FIFO is neither file nor directory.
    symlink("f", r.join("link")).unwrap();
    mkfifo(&r.join("fifo"));
    assert_eq!(exists(r, "link"), "Ok(true)");
    assert_eq!(exists(r, "fifo"), "Ok(false)");
}

/// Every new method refuses the paths `read` refuses, and touches nothing outside the root.
#[test]
fn escapes_are_invalid_path() {
    let outer = tempfile::tempdir().unwrap();
    fs::write(outer.path().join("secret"), "s").unwrap();
    fs::create_dir(outer.path().join("outside")).unwrap();
    fs::write(outer.path().join("outside/x"), "s").unwrap();
    let root = outer.path().join("root");
    fs::create_dir_all(root.join("in")).unwrap();
    symlink(outer.path().join("outside"), root.join("dir")).unwrap();
    symlink("../secret", root.join("rel")).unwrap();
    let long = "a/".repeat(2049);
    let bad = [
        "../secret",
        "/etc",
        "in/../../secret",
        "a\u{0}b",
        "dir/x",
        "rel",
        long.as_str(),
    ];
    for p in bad {
        // `rel` is a symlink at the last name, which `mkdirat` never follows: `Exists`.
        let made = if p == "rel" { EXISTS } else { INVALID };
        assert_eq!(create_dir(&root, p), made, "create_dir {p}");
        assert_eq!(write(&root, p, "x"), INVALID, "write {p}");
        assert_eq!(remove(&root, p), INVALID, "remove {p}");
        assert_eq!(exists(&root, p), INVALID, "exists {p}");
    }
    for p in ["..", "../outside", "/", "dir", "in/../..", long.as_str()] {
        assert_eq!(list(&root, p), INVALID, "list {p}");
    }
    for p in ["", "\u{0}"] {
        assert_eq!(create_dir(&root, p), INVALID);
        assert_eq!(write(&root, p, "x"), INVALID);
        assert_eq!(remove(&root, p), INVALID);
        assert_eq!(exists(&root, p), INVALID);
    }
    assert_eq!(fs::read(outer.path().join("secret")).unwrap(), b"s");
    assert_eq!(names(&outer.path().join("outside")), ["x"]);
    assert_eq!(names(outer.path()), ["outside", "root", "secret"]);
    assert_eq!(names(&root), ["dir", "in", "rel"]);
}

#[test]
fn create_dir_then_write_and_list() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("f"), "").unwrap();
    assert_eq!(create_dir(r, "sub"), OK);
    assert!(fs::symlink_metadata(r.join("sub")).unwrap().is_dir());
    assert_eq!(write(r, "sub/digest.md", "x"), OK);
    assert_eq!(create_dir(r, "sub/deeper"), OK);
    assert_eq!(list(r, ""), r#"Ok(["f", "sub/"])"#);
    assert_eq!(list(r, "sub"), r#"Ok(["deeper/", "digest.md"])"#);
    assert_eq!(exists(r, "sub"), "Ok(true)");
}

/// Any existing name is `Exists`: nothing is replaced, and no symlink is followed, even one to a
/// directory outside the root.
#[test]
fn create_dir_on_an_existing_name_is_exists() {
    let outer = tempfile::tempdir().unwrap();
    fs::create_dir(outer.path().join("outside")).unwrap();
    let root = outer.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("f"), "keep").unwrap();
    symlink("f", root.join("flink")).unwrap();
    symlink("nowhere", root.join("dangling")).unwrap();
    symlink(outer.path().join("outside"), root.join("out")).unwrap();
    mkfifo(&root.join("fifo"));
    for p in ["sub", "f", "flink", "dangling", "out", "fifo", ".", "sub/.", "sub/.."] {
        assert_eq!(create_dir(&root, p), EXISTS, "{p}");
    }
    assert_eq!(fs::read(root.join("f")).unwrap(), b"keep");
    assert!(fs::symlink_metadata(root.join("dangling")).unwrap().is_symlink());
    assert!(!root.join("nowhere").exists());
    assert_eq!(names(&root), ["dangling", "f", "fifo", "flink", "out", "sub"]);
    assert_eq!(names(&root.join("sub")), Vec::<String>::new());
    assert_eq!(names(&outer.path().join("outside")), Vec::<String>::new());
    assert_eq!(names(outer.path()), ["outside", "root"]);
}

#[test]
fn create_dir_without_a_parent_is_not_found() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("f"), "").unwrap();
    assert_eq!(create_dir(r, "a/b"), NOT_FOUND);
    assert_eq!(create_dir(r, "f/b"), NOT_FOUND);
    assert_eq!(names(r), ["f"]);
}

/// `a/` is refused before the kernel sees it, as for `write`, including on a symlink.
#[test]
fn create_dir_with_a_trailing_slash_is_denied() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    symlink("sub", r.join("dlink")).unwrap();
    symlink("nowhere", r.join("dangling")).unwrap();
    for p in ["a/", "a//", "sub/", "dlink/", "dangling/", "sub/b/"] {
        assert_eq!(create_dir(r, p), DENIED, "{p}");
    }
    assert_eq!(names(r), ["dangling", "dlink", "sub"]);
    assert_eq!(names(&r.join("sub")), Vec::<String>::new());
}

/// Every entry under `p`, depth first, not following symlinks.
fn tree(p: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in fs::read_dir(p).unwrap() {
        let e = e.unwrap();
        out.push(e.path().display().to_string());
        if e.file_type().unwrap().is_dir() {
            out.extend(tree(&e.path()));
        }
    }
    out.sort();
    out
}

/// A thread swaps `p` between a real directory and a symlink to a directory outside the root
/// (by `rename`) while `create_dir` makes a fresh name under it in a loop, first with `p` the
/// parent (`p/n7`), then a middle component (`p/mid/n7`; `outside/mid` exists too). Nothing is
/// ever created outside the root; each call is `Ok` (made inside), `InvalidPath` (the walk met
/// the symlink) or `NotFound` (between renames).
#[test]
fn create_dir_under_a_swapped_symlink_stays_inside() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    for prefix in ["p/", "p/mid/"] {
        let outer = tempfile::tempdir().unwrap();
        let o = outer.path();
        let outside = o.join("outside");
        fs::create_dir_all(outside.join("mid")).unwrap();
        let root = o.join("root");
        fs::create_dir_all(root.join("p/mid")).unwrap();
        symlink(&outside, root.join("link")).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let swapper = {
            let (stop, root) = (stop.clone(), root.clone());
            std::thread::spawn(move || {
                let mut swaps = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    fs::rename(root.join("p"), root.join("real")).unwrap();
                    fs::rename(root.join("link"), root.join("p")).unwrap();
                    fs::rename(root.join("p"), root.join("link")).unwrap();
                    fs::rename(root.join("real"), root.join("p")).unwrap();
                    swaps += 1;
                }
                swaps
            })
        };
        let src = format!(
            r#"fn main(d: Dir) -> Str {{
  let mut ok = 0;
  let mut invalid = 0;
  let mut other = 0;
  for i in 0..2000 {{
    match d.create_dir("{prefix}n" + i.to_str()) {{
      Ok(_) => {{ ok = ok + 1; }},
      Err(IoErr::InvalidPath) => {{ invalid = invalid + 1; }},
      Err(_) => {{ other = other + 1; }},
    }}
  }}
  ok.to_str() + " " + invalid.to_str() + " " + other.to_str()
}}"#
        );
        let d = kio_host::open_dir(&root).unwrap();
        let out = Kio::new(Limits::default()).unwrap().run(&src, vec![("d".into(), d)]);
        stop.store(true, Ordering::Relaxed);
        let swaps = swapper.join().unwrap();
        let value = out.unwrap().unwrap().value;
        let n: Vec<u32> = value.trim_matches('"').split(' ').map(|x| x.parse().unwrap()).collect();
        assert_eq!(n.iter().sum::<u32>(), 2000, "{value}");
        assert!(swaps > 0, "{prefix}: no swaps");
        // Whether the swaps interleaved with the calls depends on load; the safety checks below
        // hold either way, so a run that saw only one outcome is reported, not failed (#384).
        if n[0] == 0 || n[1] == 0 {
            eprintln!("{prefix}: the race did not interleave this run: {value}, {swaps} swaps");
        }
        assert_eq!(tree(&outside), [outside.join("mid").display().to_string()], "{prefix}");
        assert_eq!(names(o), ["outside", "root"]);
        // Every `Ok` is a directory inside the root.
        let made = fs::read_dir(root.join("p").join(&prefix[2..])).unwrap().count() as u32;
        let below = if prefix == "p/" { 1 } else { 0 };
        assert_eq!(made, n[0] + below, "{prefix}: {value}");
    }
}

#[test]
fn report_lists_the_new_methods() {
    let t = tempfile::tempdir().unwrap();
    let src = "fn main(d: Dir) -> Result<Bool, IoErr> { \
        d.write(\"f\", \"x\".to_bytes())?; let n = d.list(\"\")?; d.remove(\"f\")?; \
        d.create_dir(\"s\")?; d.exists(\"f\") }";
    let d = kio_host::open_dir(t.path()).unwrap();
    let out = Kio::new(Limits::default()).unwrap().run(src, vec![("d".into(), d)]);
    let out = out.unwrap().unwrap();
    assert_eq!(out.value, "Ok(false)");
    assert_eq!(out.report.lines, ["main : d create_dir exists list remove write"]);
}
