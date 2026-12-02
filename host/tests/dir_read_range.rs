//! H44: `Dir.read_range` and `Dir.stat` on both paths: the interpreter and compiled code agree on
//! every outcome; `--io` and `--calls` bound them; `:ro` allows them; a negative argument stops
//! the run; A6's offset-tail protocol across appends, a partial line, a rotation and a truncation.
use kio_host::{Interp, Kio, Limits, RunResult, Sources};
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

/// `src` on `root` granted to `d` (`:ro` if `ro`), compiled or interpreted, under `limits`: the
/// value (or `error: ..`) and the audit log.
fn run(src: &str, root: &Path, ro: bool, compiled: bool, limits: Limits) -> (String, String) {
    let log = Buf::default();
    let dirs = vec![("d".to_string(), kio_host::open_dir(root).unwrap())];
    let paths = vec![("d".to_string(), "/in".to_string())];
    let sources = Sources {
        read_only_dirs: if ro { vec!["d".into()] } else { vec![] },
        ..Sources::default()
    };
    let r: Result<RunResult, _> = if compiled {
        let mut k = Kio::new(limits).unwrap();
        k.audit(log.clone(), paths);
        k.grant_sources(sources);
        k.run(src, dirs)
    } else {
        let mut k = Interp::new(limits).unwrap();
        k.audit(log.clone(), paths);
        k.grant_sources(sources);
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

/// Every outcome of both methods, shown as one string.
const OUTCOMES: &str = r#"
fn show(r: Result<Bytes, IoErr>) -> Str {
  match r { Ok(b) => "[" + b.to_str() + "]", Err(e) => e.to_str() }
}
fn stat(d: Dir, p: Str) -> Str {
  match d.stat(p) { Ok(s) => s.size.to_str(), Err(e) => e.to_str() }
}
fn main(d: Dir) -> Str {
  let rs = [d.read_range("f", 0, 4), d.read_range("f", 4, 100), d.read_range("f", 10, 1), d.read_range("f", 11, 1),
    d.read_range("f", 9223372036854775807, 1), d.read_range("f", 3, 0), d.read_range("link", 2, 3),
    d.read_range("sub", 0, 1), d.read_range("missing", 0, 1), d.read_range("missing", 0, 0), d.read_range("out", 0, 1),
    d.read_range("../f", 0, 1), d.read_range("", 0, 1), d.read_range("f", 0, 10485761), d.read_range("f", 0, 10485760)];
  let ss = [stat(d, "f"), stat(d, "link"), stat(d, "sub"), stat(d, "missing"), stat(d, "out"), stat(d, "")];
  rs.map(show).join(" ") + " | " + ss.join(" ")
}
"#;

fn tree(root: &Path) {
    std::fs::write(root.join("f"), "0123456789").unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    symlink("f", root.join("link")).unwrap();
}

#[test]
fn outcomes_agree_on_both_paths() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(outer.path().join("secret"), "s").unwrap();
    let root = outer.path().join("root");
    std::fs::create_dir(&root).unwrap();
    tree(&root);
    symlink("../secret", root.join("out")).unwrap();
    let want = "[0123] [456789] [] [] [] [] [234] denied not found not found invalid path invalid path invalid path \
                too large [0123456789] | 10 10 denied not found invalid path invalid path";
    for compiled in [false, true] {
        let (value, log) = run(OUTCOMES, &root, false, compiled, Limits::default());
        assert_eq!(value, want, "compiled: {compiled}");
        // Charged the bytes returned: 4 + 6 + 3 + 10; a refused or empty read 0.
        for (args, bytes, result) in [
            (r#""offset":0,"len":4"#, 4, "ok"),
            (r#""offset":4,"len":100"#, 6, "ok"),
            (r#""offset":10,"len":1"#, 0, "ok"),
            (r#""offset":0,"len":10485761"#, 0, "too-large"),
            (r#""offset":0,"len":10485760"#, 10, "ok"),
        ] {
            let line = format!(r#""method":"read_range","arg":"f","bytes":{bytes},"result":"{result}",{args},"#);
            assert!(log.contains(&line), "{line} in {log}");
        }
        assert!(
            log.contains(r#""method":"stat","arg":"f","bytes":0,"result":"ok","ms""#),
            "{log}"
        );
        assert!(
            log.contains(r#""method":"stat","arg":"sub","bytes":0,"result":"denied","ms""#),
            "{log}"
        );
    }
}

#[test]
fn a_read_only_dir_allows_both() {
    let t = tempfile::tempdir().unwrap();
    tree(t.path());
    let src = r#"fn main(d: Dir) -> Result<Str, IoErr> {
      Ok(d.read_range("f", 2, 3)?.to_str() + " " + d.stat("f")?.size.to_str())
    }"#;
    for compiled in [false, true] {
        let (value, _) = run(src, t.path(), true, compiled, Limits::default());
        assert_eq!(value, r#"Ok("234 10")"#, "compiled: {compiled}");
    }
}

#[test]
fn a_negative_argument_stops_the_run() {
    let t = tempfile::tempdir().unwrap();
    tree(t.path());
    for (o, l) in [(-1i64, 4i64), (0, -1), (-5, -9223372036854775807)] {
        let src = format!(r#"fn main(d: Dir) -> Result<Bytes, IoErr> {{ d.read_range("f", {o}, {l}) }}"#);
        for compiled in [false, true] {
            let (value, log) = run(&src, t.path(), false, compiled, Limits::default());
            let want = format!("Dir.read_range({o}, {l}): offset and len must be 0 or more");
            assert!(value.contains(&want), "compiled {compiled}: {value}");
            // Refused before the host: no call line.
            assert!(!log.contains("read_range"), "{log}");
        }
    }
}

#[test]
fn io_and_calls_bound_them() {
    let t = tempfile::tempdir().unwrap();
    tree(t.path());
    let src = r#"fn main(d: Dir) -> Result<Int, IoErr> {
      let a = d.read_range("f", 0, 1)?;
      let b = d.read_range("f", 1, 1)?;
      let s = d.stat("f")?;
      Ok(a.len() + b.len() + s.size)
    }"#;
    for compiled in [false, true] {
        let (value, log) = run(
            src,
            t.path(),
            false,
            compiled,
            Limits {
                io: 1,
                ..Limits::default()
            },
        );
        assert!(value.contains("too much I/O"), "compiled {compiled}: {value}");
        assert!(
            log.contains(r#""bytes":1,"result":"stopped:io","offset":1,"len":1"#),
            "{log}"
        );
        let (value, log) = run(
            src,
            t.path(),
            false,
            compiled,
            Limits {
                calls: 2,
                ..Limits::default()
            },
        );
        assert!(value.contains("too many host calls"), "compiled {compiled}: {value}");
        assert!(
            log.contains(r#""method":"stat","arg":"f","bytes":0,"result":"stopped:calls""#),
            "{log}"
        );
        let (value, _) = run(src, t.path(), false, compiled, Limits::default());
        assert_eq!(value, "Ok(12)");
    }
}

/// A6's protocol (proposals/large-files.md, "Races with a writer"): whole lines appended since a
/// cursor of inode and offset, the cursor kept between runs; a rotated (new inode) or truncated
/// (shorter) file starts over; a partial last line waits.
const TAIL: &str = r#"
struct Cursor { inode: Int, offset: Int }
struct Tail { lines: List<Bytes>, next: Cursor }
const CHUNK: Int = 16;

fn tail(logs: Dir, path: Str, c: Cursor) -> Result<Tail, IoErr> {
  let st = logs.stat(path)?;
  let mut off = if st.inode == c.inode && st.size >= c.offset { c.offset } else { 0 };
  let mut lines: List<Bytes> = [];
  loop {
    let chunk = logs.read_range(path, off, CHUNK)?;
    let end = match chunk.rfind("\n".to_bytes()) { Some(i) => i + 1, None => 0 };
    for l in chunk.slice(0, end).lines() { lines.push(l); }
    off += end;
    if end == 0 || chunk.len() < CHUNK { break; }
  }
  Ok(Tail { lines: lines, next: Cursor { inode: st.inode, offset: off } })
}

fn main(d: Dir) -> Result<Str, IoErr> {
  let c = d.read("cursor")?.to_str().split(" ");
  let cur = Cursor { inode: c[0].parse_int().unwrap_or(0), offset: c[1].parse_int().unwrap_or(0) };
  let t = tail(d, "access.log", cur)?;
  d.write("cursor", (t.next.inode.to_str() + " " + t.next.offset.to_str()).to_bytes())?;
  Ok(t.lines.map(|l: Bytes| l.to_str_lossy()).join(",") + "@" + t.next.offset.to_str())
}
"#;

#[test]
fn the_offset_tail_survives_appends_rotation_and_truncation() {
    use std::fs::OpenOptions;
    for compiled in [false, true] {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let log = r.join("access.log");
        let append = |s: &str| {
            OpenOptions::new()
                .append(true)
                .create(true)
                .open(&log)
                .unwrap()
                .write_all(s.as_bytes())
                .unwrap()
        };
        std::fs::write(r.join("cursor"), "0 0").unwrap();
        let step = |want: &str| {
            let (value, _) = run(TAIL, r, false, compiled, Limits::default());
            assert_eq!(value, format!("Ok({want:?})"), "compiled: {compiled}");
        };
        // Three lines, one longer than a chunk, from the start.
        append("a 1\nlonger line 2\r\nc 3\n");
        step("a 1,longer line 2,c 3@23");
        // A partial line: nothing, the same cursor.
        append("d 4 part");
        step("@23");
        // Completed: one, with an invalid byte shown as U+FFFD.
        append("ial\n");
        let mut f = OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(b"e \xff 5\n").unwrap();
        step("d 4 partial,e \u{fffd} 5@41");
        // Rotation: the old file renamed, a new one at the name, longer than the cursor: read from 0.
        std::fs::rename(&log, r.join("access.log.1")).unwrap();
        append(&"new line\n".repeat(6));
        step(&format!("{}@54", ["new line"; 6].join(",")));
        // Rotation to a shorter file: the inode changed, and the size too.
        std::fs::rename(&log, r.join("access.log.2")).unwrap();
        append("x\n");
        step("x@2");
        // Truncated in place, then rewritten shorter than the cursor: from 0.
        std::fs::write(&log, "").unwrap();
        step("@0");
        append("y\n");
        step("y@2");
        // Nothing new: nothing.
        step("@2");
    }
}

/// `read_range` over a file larger than `read`'s cap, chunk by chunk, equals the file, on both
/// paths, and `--io` is charged what was read.
#[test]
fn chunks_reassemble_a_file_past_reads_cap() {
    let t = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..25u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    std::fs::write(t.path().join("big"), &data).unwrap();
    let src = |chunk: u32| {
        format!(
            r#"fn main(d: Dir) -> Result<Str, IoErr> {{
  let whole = match d.read("big") {{ Ok(_) => "read", Err(e) => e.to_str() }};
  let size = d.stat("big")?.size;
  let mut off = 0;
  let mut all: Bytes = "".to_bytes();
  loop {{
    let b = d.read_range("big", off, {chunk})?;
    if b.len() == 0 {{ break; }}
    off += b.len();
    all.extend(b);
  }}
  Ok(whole + " " + size.to_str() + " " + all.sha256().to_hex())
}}"#
        )
    };
    let sha: String = lang::digest::sha256(&data).iter().map(|b| format!("{b:02x}")).collect();
    for chunk in [1 << 20, 10 << 20] {
        for compiled in [false, true] {
            let (value, log) = run(&src(chunk), t.path(), false, compiled, Limits::default());
            assert_eq!(
                value,
                format!(r#"Ok("too large {} {sha}")"#, 25 << 20),
                "chunk {chunk}, compiled {compiled}"
            );
            assert!(
                log.contains(r#""method":"read","arg":"big","bytes":0,"result":"too-large""#),
                "{log}"
            );
        }
    }
}
