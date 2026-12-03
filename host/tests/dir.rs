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
fn read_range(root: &Path, p: &str, offset: i64, len: i64) -> String {
    on(
        root,
        "Str",
        &format!("Ok(d.read_range(\"{p}\", {offset}, {len})?.to_str())"),
    )
}
/// `Ok("size inode")`.
fn stat(root: &Path, p: &str) -> String {
    on(
        root,
        "Str",
        &format!("let s = d.stat(\"{p}\")?; Ok(s.size.to_str() + \" \" + s.inode.to_str())"),
    )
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
        assert_eq!(read_range(&root, p, 0, 1), INVALID, "read_range {p}");
        assert_eq!(stat(&root, p), INVALID, "stat {p}");
    }
    for p in ["..", "../outside", "/", "dir", "in/../..", long.as_str()] {
        assert_eq!(list(&root, p), INVALID, "list {p}");
    }
    for p in ["", "\u{0}"] {
        assert_eq!(create_dir(&root, p), INVALID);
        assert_eq!(write(&root, p, "x"), INVALID);
        assert_eq!(remove(&root, p), INVALID);
        assert_eq!(exists(&root, p), INVALID);
        assert_eq!(read_range(&root, p, 0, 1), INVALID);
        assert_eq!(stat(&root, p), INVALID);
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
        d.create_dir(\"s\")?; d.write(\"g\", \"y\".to_bytes())?; let r = d.read_range(\"g\", 0, 1)?; \
        let st = d.stat(\"g\")?; d.exists(\"f\") }";
    let d = kio_host::open_dir(t.path()).unwrap();
    let out = Kio::new(Limits::default()).unwrap().run(src, vec![("d".into(), d)]);
    let out = out.unwrap().unwrap();
    assert_eq!(out.value, "Ok(false)");
    assert_eq!(
        out.report.lines,
        ["main : d create_dir exists list read_range remove stat write"]
    );
}

/// The `Ok` value of `stat`: size and inode.
fn size_inode(root: &Path, p: &str) -> (i64, i64) {
    let v = stat(root, p);
    let v = v
        .strip_prefix("Ok(\"")
        .and_then(|v| v.strip_suffix("\")"))
        .unwrap_or_else(|| panic!("{v}"));
    let (a, b) = v.split_once(' ').unwrap();
    (a.parse().unwrap(), b.parse().unwrap())
}

#[test]
fn stat_size_and_inode() {
    use std::os::unix::fs::MetadataExt;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("f"), "abc").unwrap();
    let (size, inode) = size_inode(r, "f");
    assert_eq!((size, inode as u64), (3, fs::metadata(r.join("f")).unwrap().ino()));
    // Appending grows the size; the inode stays.
    on(r, "()", "d.append(\"f\", \"defg\".to_bytes())");
    assert_eq!(size_inode(r, "f"), (7, inode));
    // A hard link and a symlink inside share it.
    fs::hard_link(r.join("f"), r.join("hard")).unwrap();
    symlink("f", r.join("link")).unwrap();
    assert_eq!(size_inode(r, "hard"), (7, inode));
    assert_eq!(size_inode(r, "link"), (7, inode));
    // A rotation: the old name's file renamed away, a new file at the name.
    fs::rename(r.join("f"), r.join("f.1")).unwrap();
    fs::write(r.join("f"), "").unwrap();
    let (size, new) = size_inode(r, "f");
    assert_eq!(size, 0);
    assert_ne!(new, inode);
    assert_eq!(size_inode(r, "f.1"), (7, inode));
    fs::create_dir(r.join("sub")).unwrap();
    mkfifo(&r.join("fifo"));
    assert_eq!(stat(r, "sub"), DENIED);
    assert_eq!(stat(r, "fifo"), DENIED);
    assert_eq!(stat(r, "missing"), NOT_FOUND);
    assert_eq!(stat(r, "f/x"), NOT_FOUND);
    assert_eq!(read_range(r, "fifo", 0, 1), DENIED);
    assert_eq!(read_range(r, "sub", 0, 1), DENIED);
}

/// A writer thread changes the file while a program reads it in ranges: every result is bytes
/// of the file as it was during that call, never an error, never bytes from past the file.
fn with_writer(root: &Path, write: impl Fn(u32) + Send + 'static, src: &str) -> String {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                write(n);
                n += 1;
            }
            n
        })
    };
    let d = kio_host::open_dir(root).unwrap();
    let out = Kio::new(Limits::default()).unwrap().run(src, vec![("d".into(), d)]);
    stop.store(true, Ordering::Relaxed);
    assert!(writer.join().unwrap() > 0, "the writer never ran");
    out.unwrap().unwrap().value
}

/// Byte `i` of the appended file.
fn pattern(i: usize) -> u8 {
    (i.wrapping_mul(2_654_435_761) >> 11) as u8
}

#[test]
fn read_range_while_a_writer_appends() {
    use std::io::Write;
    let t = tempfile::tempdir().unwrap();
    let f = t.path().join("log");
    fs::write(&f, "").unwrap();
    let append = {
        let f = f.clone();
        move |n: u32| {
            let len = fs::metadata(&f).unwrap().len() as usize;
            if len < 4 << 20 {
                let chunk: Vec<u8> = (len..len + 1 + n as usize % 5000).map(pattern).collect();
                fs::OpenOptions::new()
                    .append(true)
                    .open(&f)
                    .unwrap()
                    .write_all(&chunk)
                    .unwrap();
            }
        }
    };
    // Each call reads from where the last ended; the reads together are a prefix of the file.
    let src = r#"fn main(d: Dir) -> Result<Int, IoErr> {
  let mut off = 0;
  let mut all: Bytes = "".to_bytes();
  for i in 0..3000 {
    let b = d.read_range("log", off, 1 + i % 7000)?;
    off += b.len();
    all.extend(b);
  }
  d.write("copy", all)?;
  Ok(off)
}"#;
    let value = with_writer(t.path(), append, src);
    let copy = fs::read(t.path().join("copy")).unwrap();
    let file = fs::read(&f).unwrap();
    assert_eq!(value, format!("Ok({})", copy.len()));
    assert!(!copy.is_empty() && copy.len() <= file.len());
    assert!(
        copy == file[..copy.len()],
        "a chunk differs from the file at its offset"
    );
    assert!(file.iter().enumerate().all(|(i, b)| *b == pattern(i)));
}

#[test]
fn read_range_while_a_writer_truncates_and_rewrites() {
    use std::io::Write;
    let t = tempfile::tempdir().unwrap();
    let f = t.path().join("log");
    // Sizes 30-70 KB from the first rewrite, so reads land in data even when the writer runs
    // only a few times (a slow CI runner read nothing in 3,000 calls with sizes 0, 1, 2, ..).
    fs::write(&f, vec![b'a'; 60_000]).unwrap();
    let rewrite = {
        let f = f.clone();
        move |n: u32| {
            let mut w = fs::File::create(&f).unwrap();
            w.write_all(&vec![b'a'; 30_000 + (n as usize * 7_919) % 40_000])
                .unwrap();
        }
    };
    // Never more than asked, every byte an `a` or a NUL, and no call fails. A NUL is the OS's
    // torn read, not kio's: on Linux a read racing a truncate can return the zeroed tail of a
    // page (seen on CI, 2026-12-02); no byte of anything but this file is ever read.
    let src = r#"fn main(d: Dir) -> Str {
  let mut bad = 0;
  let mut failed = 0;
  let mut read = 0;
  for i in 0..3000 {
    let len = 1 + (i * 7919) % 50000;
    match d.read_range("log", (i * 104729) % 60000, len) {
      Ok(b) => {
        let mut j = 0;
        let mut other = false;
        while j < b.len() { if b[j] != 97 && b[j] != 0 { other = true; } j += 1; }
        if b.len() > len || other { bad += 1; }
        read += b.len();
      },
      Err(_) => { failed += 1; },
    }
  }
  bad.to_str() + " bad, " + failed.to_str() + " failed, " + (read > 0).to_str()
}"#;
    assert_eq!(with_writer(t.path(), rewrite, src), "0 bad, 0 failed, true");
}

/// A thread swaps `p` between a regular file inside the root and a symlink to a file outside
/// (by `rename`): `read_range` and `stat` give the inside file's bytes or size, `InvalidPath`
/// or `NotFound`; never the outside file's.
#[test]
fn read_range_and_stat_under_a_swapped_symlink_stay_inside() {
    let outer = tempfile::tempdir().unwrap();
    let o = outer.path();
    fs::write(o.join("secret"), "SECRET-OUTSIDE").unwrap();
    let root = o.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("p"), "inside").unwrap();
    symlink(o.join("secret"), root.join("link")).unwrap();
    let swap = {
        let root = root.clone();
        move |_| {
            fs::rename(root.join("p"), root.join("real")).unwrap();
            fs::rename(root.join("link"), root.join("p")).unwrap();
            fs::rename(root.join("p"), root.join("link")).unwrap();
            fs::rename(root.join("real"), root.join("p")).unwrap();
        }
    };
    let src = r#"fn main(d: Dir) -> Str {
  let mut inside = 0;
  let mut invalid = 0;
  let mut other = 0;
  let mut denied = 0;
  for i in 0..3000 {
    match d.read_range("p", 0, 100) {
      Ok(b) => { if b.to_str_lossy() == "inside" { inside += 1; } else { other += 1; } },
      Err(IoErr::InvalidPath) | Err(IoErr::NotFound) => { invalid += 1; },
      Err(IoErr::Denied) => { denied += 1; },
      Err(_) => { other += 1; },
    }
    match d.stat("p") {
      Ok(s) => { if s.size == 6 { inside += 1; } else { other += 1; } },
      Err(IoErr::InvalidPath) | Err(IoErr::NotFound) => { invalid += 1; },
      Err(IoErr::Denied) => { denied += 1; },
      Err(_) => { other += 1; },
    }
  }
  inside.to_str() + " " + invalid.to_str() + " " + other.to_str() + " " + denied.to_str()
}"#;
    let value = with_writer(&root, swap, src);
    let n: Vec<u32> = value.split(' ').map(|x| x.parse().unwrap()).collect();
    assert_eq!(n[2], 0, "{value}");
    // A refusal may be `Denied`: on macOS cap-std's walk can see `p` as a symlink, then
    // `readlinkat` meets the regular file swapped back (EINVAL), about once in 100,000 calls
    // under load. Still a refusal; outside bytes or size would land in `other`.
    assert_eq!(n[0] + n[1] + n[3], 6000, "{value}");
    if n[3] > 0 {
        eprintln!("a lost rename race was refused as denied: {value}");
    }
    if n[1] == 0 {
        eprintln!("the race did not interleave this run: {value}");
    }
}

fn create(root: &Path, p: &str, data: &str) -> String {
    on(root, "()", &format!("d.create(\"{p}\", \"{data}\".to_bytes())"))
}

/// H65: a reader polling the directory never sees a `create`d file part-written, and a `list`
/// running at the same time never shows a temporary file.
#[test]
fn create_is_never_partial_and_its_temp_is_never_listed() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::Arc;
    const N: usize = 40;
    const SIZE: usize = 2 << 20;
    let t = tempfile::tempdir().unwrap();
    let r = t.path().to_path_buf();
    let done = Arc::new(AtomicBool::new(false));
    // Polls the next file only, so its reads fall inside that file's write; returns how many
    // files it read and how many of those were short.
    let reader = {
        let (r, done) = (r.clone(), done.clone());
        std::thread::spawn(move || {
            let (mut i, mut short) = (0, 0);
            // Until the writer is done, but at least one file: under load this thread may first
            // run after the last `create`.
            while i < N && (i == 0 || !done.load(Relaxed)) {
                if let Ok(b) = fs::read(r.join(format!("f{i}"))) {
                    short += usize::from(b.len() != SIZE);
                    i += 1;
                }
            }
            (i, short)
        })
    };
    let lister = {
        let r = r.clone();
        let body = "let mut temps = 0; for _ in 0..300 { for n in d.list(\"\")? { if n.starts_with(\".\") { temps += 1; } } } Ok(temps)";
        std::thread::spawn(move || on(&r, "Int", body))
    };
    let body = format!(
        "let data = \"x\".repeat({SIZE}).to_bytes(); for i in 0..{N} {{ d.create(\"f\" + i.to_str(), data)?; }} Ok(())"
    );
    assert_eq!(on(&r, "()", &body), OK);
    assert_eq!(lister.join().unwrap(), "Ok(0)");
    done.store(true, Relaxed);
    let (read, short) = reader.join().unwrap();
    assert_eq!(short, 0, "{short} of {read} files read part-written");
    assert!(read > 0);
    assert_eq!(names(&r).len(), N);
}

/// H65: of concurrent `create`s of one name, one is `Ok` and every other `Exists`; the file is
/// the winner's, whole.
#[test]
fn concurrent_creates_of_one_name_one_wins() {
    for round in 0..5 {
        let t = tempfile::tempdir().unwrap();
        let racers: Vec<_> = (0..8)
            .map(|i| {
                let r = t.path().to_path_buf();
                std::thread::spawn(move || {
                    let body = format!("d.create(\"same\", \"{i}\".repeat(100000).to_bytes())");
                    (i, on(&r, "()", &body))
                })
            })
            .collect();
        let results: Vec<_> = racers.into_iter().map(|h| h.join().unwrap()).collect();
        let winners: Vec<_> = results.iter().filter(|(_, v)| v == OK).collect();
        assert_eq!(winners.len(), 1, "round {round}: {results:?}");
        assert!(results.iter().all(|(_, v)| v == OK || v == EXISTS), "{results:?}");
        let want = winners[0].0.to_string().repeat(100000);
        assert_eq!(fs::read_to_string(t.path().join("same")).unwrap(), want);
        assert_eq!(names(t.path()), ["same"]);
    }
}

/// H65: a crash between writing the temp file and linking it leaves the temp (a complete file
/// with the host's temp name) and no `path`. Such a name is never listed and never a program
/// path, so the program sees nothing and `create` then works. A name that only looks similar is
/// an ordinary file.
#[test]
fn crashed_create_leaves_nothing_a_program_sees() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    let temp = ".kio-0123456789abcdef.tmp";
    fs::write(r.join(temp), "complete").unwrap();
    fs::write(r.join("sub").join(temp), "complete").unwrap();
    for near in [
        ".kio-0123456789abcdeg.tmp",
        ".kio-0123456789abcde.tmp",
        "kio-0123456789abcdef.tmp",
    ] {
        fs::write(r.join(near), "").unwrap();
    }
    assert_eq!(
        list(r, ""),
        r#"Ok([".kio-0123456789abcde.tmp", ".kio-0123456789abcdeg.tmp", "kio-0123456789abcdef.tmp", "sub/"])"#
    );
    assert_eq!(list(r, "sub"), "Ok([])");
    // On a case-insensitive filesystem (macOS) the upper-case name is the same file.
    let upper = temp.to_uppercase();
    // APFS folds the Kelvin sign to `k` too.
    let kelvin = temp.replace('k', "\u{212A}");
    for p in [
        temp.to_string(),
        upper,
        kelvin,
        format!("sub/{temp}"),
        format!("{temp}/x"),
    ] {
        assert_eq!(on(r, "Str", &format!("Ok(d.read(\"{p}\")?.to_str())")), INVALID, "{p}");
        assert_eq!(exists(r, &p), INVALID, "{p}");
        assert_eq!(remove(r, &p), INVALID, "{p}");
        assert_eq!(write(r, &p, "x"), INVALID, "{p}");
        assert_eq!(create(r, &p, "x"), INVALID, "{p}");
        assert_eq!(
            on(r, "()", &format!("d.append(\"{p}\", \"x\".to_bytes())")),
            INVALID,
            "{p}"
        );
    }
    assert_eq!(list(r, temp), INVALID);
    assert_eq!(fs::read(r.join(temp)).unwrap(), b"complete");
    assert_eq!(create(r, "f", "new"), OK);
    assert_eq!(fs::read(r.join("f")).unwrap(), b"new");
}

/// H65: `create`'s edges, now that it links a temp file into place: through a symlinked
/// directory inside the root it works; any existing name is `Exists`, a dangling symlink too,
/// and is left as it was; `a/` is `Denied`, `.` and `..` name a directory. No temp is left.
#[test]
fn create_edges_leave_no_temp() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("sub")).unwrap();
    symlink("sub", r.join("dlink")).unwrap();
    symlink("nowhere", r.join("dangling")).unwrap();
    assert_eq!(create(r, "dlink/new", "x"), OK);
    assert_eq!(fs::read(r.join("sub/new")).unwrap(), b"x");
    assert_eq!(create(r, "dlink/new", "y"), EXISTS);
    assert_eq!(create(r, "dangling", "y"), EXISTS);
    assert!(!r.join("nowhere").exists());
    assert_eq!(create(r, "sub", "y"), EXISTS);
    assert_eq!(create(r, "sub/", "y"), DENIED);
    assert_eq!(create(r, "dlink/", "y"), DENIED);
    assert_eq!(create(r, "sub/.", "y"), EXISTS);
    assert_eq!(create(r, "sub/..", "y"), EXISTS);
    assert_eq!(create(r, "..", "y"), INVALID);
    assert_eq!(create(r, "missing/..", "y"), NOT_FOUND);
    assert_eq!(create(r, "./top", "z"), OK);
    assert_eq!(fs::read(r.join("top")).unwrap(), b"z");
    assert_eq!(names(r), ["dangling", "dlink", "sub", "top"]);
    assert_eq!(names(&r.join("sub")), ["new"]);
}

/// H65: on a filesystem without an exclusive rename `create` links the temp file into place and
/// unlinks it: the file has one name, an existing name is `Exists`, and no temp is left.
#[test]
fn create_by_link_and_unlink() {
    use std::os::unix::fs::MetadataExt;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fs::write(r.join("old"), "keep").unwrap();
    let run = |body: &str| {
        let mut kio = Kio::new(Limits::default()).unwrap();
        kio.link_fallback();
        let src = format!("fn main(d: Dir) -> Result<(), IoErr> {{ {body} }}");
        let d = kio_host::open_dir(r).unwrap();
        kio.run(&src, vec![("d".into(), d)]).unwrap().unwrap().value
    };
    assert_eq!(run("d.create(\"new\", \"x\".to_bytes())"), OK);
    assert_eq!(fs::read(r.join("new")).unwrap(), b"x");
    assert_eq!(fs::metadata(r.join("new")).unwrap().nlink(), 1);
    assert_eq!(run("d.append(\"new\", \"y\".to_bytes())"), OK);
    assert_eq!(run("d.create(\"old\", \"new\".to_bytes())"), EXISTS);
    assert_eq!(fs::read(r.join("old")).unwrap(), b"keep");
    assert_eq!(names(r), ["new", "old"]);
}
