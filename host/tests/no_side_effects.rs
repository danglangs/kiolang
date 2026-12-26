//! H50: a run kio refuses at startup creates, truncates or modifies no file: no `--db`, `--kv`,
//! `--audit`, `--log` or `--fuel-profile` file, nor a store's own files.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

const MAIN: &str = r#"fn main(db: Db, store: Kv, out: Log) -> Result<Int, DbErr> {
  let _ = out.write("ran");
  let _ = store.set("k", "v".to_bytes());
  db.exec("CREATE TABLE IF NOT EXISTS t (n)", [])
}
"#;

fn kio(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio")).args(args).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stderr).unwrap())
}

/// Every file and directory under `dir`: its length, modification time and contents.
fn listing(dir: &Path) -> BTreeMap<PathBuf, (u64, SystemTime, Vec<u8>)> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let m = std::fs::symlink_metadata(&p).unwrap();
        let bytes = if m.is_file() {
            std::fs::read(&p).unwrap()
        } else {
            vec![]
        };
        if m.is_dir() {
            out.extend(listing(&p));
        }
        out.insert(p, (m.len(), m.modified().unwrap(), bytes));
    }
    out
}

struct Setup {
    _t: tempfile::TempDir,
    /// The programs and grants files.
    src: PathBuf,
    /// Where every grant's file goes; checked after each refused run.
    work: PathBuf,
}

impl Setup {
    fn new() -> Setup {
        let t = tempfile::tempdir().unwrap();
        let (src, work) = (t.path().join("src"), t.path().join("work"));
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&work).unwrap();
        // An existing log and profile: neither may be truncated or appended to.
        std::fs::write(work.join("l.log"), "old line\n").unwrap();
        std::fs::write(work.join("fp.txt"), "old profile\n").unwrap();
        Setup { _t: t, src, work }
    }

    fn src(&self, name: &str, text: &str) -> String {
        let p = self.src.join(name);
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    }

    fn work(&self, name: &str) -> String {
        self.work.join(name).display().to_string()
    }

    /// `--db`, `--kv`, `--log`, `--audit` and `--fuel-profile`, all into `work`.
    fn grants(&self) -> Vec<String> {
        let w = |n: &str| self.work(n);
        [
            "--db".into(),
            format!("db={}", w("a.db")),
            "--kv".into(),
            format!("store={}", w("s.kv")),
            "--log".into(),
            format!("out={}", w("l.log")),
            "--audit".into(),
            w("au.log"),
            "--fuel-profile".into(),
            w("fp.txt"),
        ]
        .into()
    }

    /// Run `kio` with `args`; it must exit `code` with `err` in its stderr and leave `work` as
    /// it was.
    fn refused(&self, args: &[String], code: i32, err: &str) {
        self.refused_leaving(args, code, err, &[]);
    }

    /// `refused`, but the files named `new` (in `work`) may have been created: an open that
    /// fails leaves what the opens before it created. Every file there before is unchanged.
    fn refused_leaving(&self, args: &[String], code: i32, err: &str, new: &[&str]) {
        let before = listing(&self.work);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (got, stderr) = kio(&args);
        assert_eq!(got, code, "{args:?}: {stderr}");
        assert!(stderr.contains(err), "{args:?}: {stderr}");
        let after = listing(&self.work);
        for (p, was) in &before {
            assert!(
                after.get(p) == Some(was),
                "changed {} {:?} {:?}: {stderr}",
                p.display(),
                was.0,
                after.get(p).map(|a| a.0)
            );
        }
        for p in after.keys().filter(|p| !before.contains_key(*p)) {
            let ok = new.iter().any(|n| self.work.join(n) == *p);
            assert!(ok, "{args:?} created {}: {stderr}", p.display());
        }
    }
}

fn run(prog: &str, grants: Vec<String>, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["run".to_string(), prog.to_string()];
    args.extend(grants);
    args.extend(extra.iter().map(|s| s.to_string()));
    args
}

/// Each refusal class, first with every file new (but the log and profile), then with every
/// file made by a run that was not refused.
#[test]
fn a_refused_run_leaves_every_file_untouched() {
    let s = Setup::new();
    let prog = s.src("p.kio", MAIN);
    let missing = s.src("missing.kio", &MAIN.replace("out: Log", "out: Log, now: Clock"));
    let bad = s.src("bad.kio", &MAIN.replace("CREATE", "\" + 1 + \""));
    let (b_db, a_db, a_kv) = (
        format!("db={}", s.work("b.db")),
        format!("other={}", s.work("a.db")),
        format!("again={}", s.work("s.kv")),
    );
    for round in 0..2 {
        s.refused(
            &run(&prog, s.grants(), &["--db", &b_db]),
            2,
            "`db` is granted twice\n  hint: give each database one name",
        );
        s.refused(
            &run(&prog, s.grants(), &["--kv", "store=:memory:"]),
            2,
            "`store` is granted twice\n  hint: give each store one name",
        );
        s.refused(
            &run(&prog, s.grants(), &["--db", &a_db]),
            2,
            "the same file as --db db\n  hint: grant one database once",
        );
        s.refused(
            &run(&prog, s.grants(), &["--kv", &a_kv]),
            2,
            "the same file as --kv store\n  hint: grant one store once",
        );
        s.refused(
            &run(&prog, s.grants(), &["--db", "m=:memory::ro"]),
            2,
            "an in-memory database is never read-only",
        );
        s.refused(&run(&missing, s.grants(), &[]), 1, "no grant for `now: Clock`");
        s.refused(
            &run(&prog, s.grants(), &["--clock", "now"]),
            1,
            "grant `now` is not a parameter of `main`",
        );
        s.refused(
            &run(&prog, s.grants(), &["--kv", "db=:memory:"]),
            1,
            "grant `db` is given more than once",
        );
        s.refused(&run(&bad, s.grants(), &[]), 1, "error");
        let same = format!("out2={}", s.work("a.db"));
        s.refused(
            &run(&prog, s.grants(), &["--log", &same]),
            2,
            "is the same file as `--db db`",
        );
        let mut dry = run(&prog, s.grants(), &[]);
        dry[0] = "check".into();
        dry.truncate(dry.len() - 2);
        let g = s.src("empty.grants", "");
        dry.extend(["--grants".into(), g, "--clock".into(), "now".into()]);
        s.refused(&dry, 1, "grant `now` is not a parameter of `main`");
        // A later open fails: the files the opens before it created may remain (kio deletes
        // nothing); the log and profile there before are unchanged. Opens run `--fuel-profile`,
        // `--kv`, `--db`, `--log`, `--audit`.
        if round == 0 {
            let mut late = s.grants();
            late[3] = format!("store={}", s.work("nodir/s.kv"));
            s.refused(&run(&prog, late, &[]), 2, "does not exist");
            let mut late = s.grants();
            late[1] = format!("db={}", s.work("nodir/a.db"));
            s.refused_leaving(&run(&prog, late, &[]), 2, "does not exist", &["s.kv"]);
            let mut late = s.grants();
            late[7] = s.work("nodir/au.log");
            s.refused_leaving(&run(&prog, late, &[]), 2, "--audit", &["a.db"]);
        }
        if round == 0 {
            let args = run(&prog, s.grants(), &[]);
            let (code, err) = kio(&args.iter().map(String::as_str).collect::<Vec<_>>());
            assert_eq!(code, 0, "{err}");
            for f in ["a.db", "s.kv", "au.log"] {
                assert!(s.work.join(f).exists(), "{f}");
            }
            assert!(std::fs::read_to_string(s.work.join("l.log")).unwrap().contains("ran"));
        }
    }
}

/// `--listen` on an address in use, and a grant its `main` does not take, open nothing.
#[test]
fn a_refused_server_leaves_every_file_untouched() {
    let s = Setup::new();
    let prog = s.src(
        "p.kio",
        &MAIN.replace("fn main(", "fn main(req: Incoming, res: Outgoing, "),
    );
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = held.local_addr().unwrap().to_string();
    let mut grants = s.grants();
    grants.truncate(grants.len() - 2);
    s.refused(
        &run(&prog, grants.clone(), &["--listen", &addr]),
        2,
        &format!("--listen {addr}"),
    );
    s.refused(
        &run(&prog, grants, &["--listen", "127.0.0.1:0", "--clock", "now"]),
        1,
        "grant `now` is not a parameter of `main`",
    );
}

/// kio-web F1.4 friction 8: a grants file's `--db` and a command line's of the same name.
#[test]
fn a_database_granted_twice_is_not_created() {
    let s = Setup::new();
    let prog = s.src("p.kio", MAIN);
    let g = s.src(
        "cli.grants",
        &format!("--db db={}\n--kv store=:memory:\n--log out=-\n", s.work("flow.db")),
    );
    let x = format!("db={}", s.work("x.db"));
    let args: Vec<String> = ["run", &prog, "--grants", &g, "--db", &x, "--db", &x]
        .iter()
        .map(|a| a.to_string())
        .collect();
    s.refused(&args, 2, "`db` is granted twice\n  hint: give each database one name");
    // H104: once on the command line, it replaces the file's; the file's database is not created.
    let (code, err) = kio(&args[..6].iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(code, 0, "{err}");
    assert!(std::path::Path::new(&s.work("x.db")).exists());
    assert!(!std::path::Path::new(&s.work("flow.db")).exists());
}

/// A `--db` naming a dangling symlink to another grant's new database: `Db::open`'s message,
/// and neither file created.
#[test]
fn a_database_symlink_is_refused_before_any_open() {
    let s = Setup::new();
    let prog = s.src("p.kio", MAIN);
    std::os::unix::fs::symlink(s.work("a.db"), s.work("lnk")).unwrap();
    let args = run(&prog, s.grants(), &["--db", &format!("other={}", s.work("lnk"))]);
    let err = format!(
        "{} is a symbolic link\n  hint: grant the file it points to",
        s.work("lnk")
    );
    s.refused(&args, 2, &err);
}

/// A run refused while another runs, its opens started inside the other's (B blocks on a FIFO
/// `--fuel-profile` until A holds the store), deletes none of A's files: A's store, database
/// and audit log remain and hold A's writes.
#[test]
fn a_refused_run_leaves_another_runs_files() {
    let s = Setup::new();
    let prog = s.src(
        "a.kio",
        r#"fn main(store: Kv, db: Db, now: Clock) -> Int {
  let _ = store.set("k", "v".to_bytes());
  let _ = db.exec("CREATE TABLE IF NOT EXISTS t (n)", []);
  now.sleep_ms(1000);
  let _ = store.set("after", "sleep".to_bytes());
  let _ = db.exec("INSERT INTO t VALUES (1)", []);
  0
}
"#,
    );
    let fifo = s.work("fifo");
    assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let (kv, db) = (format!("store={}", s.work("s.kv")), format!("db={}", s.work("d.db")));
    let au = s.work("au.log");
    let grants = ["--kv", &kv, "--db", &db, "--clock", "now"];
    for round in 0..3 {
        let b = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(["run", &prog, "--fuel-profile", &fifo])
            .args(grants)
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let a = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(["run", &prog, "--audit", &au])
            .args(grants)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // A holds the store and the database once this round's first `exec` is audited.
        let start = std::time::Instant::now();
        while std::fs::read_to_string(&au)
            .unwrap_or_default()
            .matches("\"method\":\"exec\"")
            .count()
            <= 2 * round
        {
            assert!(start.elapsed().as_secs() < 30, "round {round}: A never wrote");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(std::fs::File::open(&fifo).unwrap());
        let b = b.wait_with_output().unwrap();
        let berr = String::from_utf8_lossy(&b.stderr);
        assert_eq!(b.status.code(), Some(2), "round {round}: {berr}");
        assert!(berr.contains("is in use by another process"), "{berr}");
        for f in ["s.kv", "d.db", "au.log"] {
            assert!(s.work.join(f).exists(), "round {round}: B removed A's {f}");
        }
        let a = a.wait_with_output().unwrap();
        assert_eq!(a.status.code(), Some(0), "round {round}");
        let store = std::fs::read(s.work.join("s.kv")).unwrap();
        assert!(store.windows(5).any(|w| w == b"after"), "round {round}: A's write lost");
    }
}

/// H55's stores, each needing a write at its next open: `a.kv` ten records for one key (a
/// compaction), `cut.kv` a cut record at its end (dropped), `new.kv` empty (a header), `d.db` in
/// rollback-journal mode (the WAL switch), `w.db` in WAL mode with frames not yet checkpointed
/// (checkpointed when the last connection closes). The program granted them, and the grants.
fn stores(s: &Setup) -> (String, Vec<String>) {
    let fill = s.src(
        "fill.kio",
        r#"fn main(a: Kv, b: Kv) -> Int {
  for i in 0..10 {
    let _ = a.set("k", i.to_str().to_bytes());
  }
  let _ = b.set("k", "v".to_bytes());
  0
}
"#,
    );
    let prog = s.src(
        "p.kio",
        "fn main(a: Kv, b: Kv, c: Kv, db: Db, wdb: Db) -> Int {\n  let _ = a.get(\"k\");\n  0\n}\n",
    );
    let w = |n: &str| s.work(n);
    let grants: Vec<String> = [
        "--kv",
        &format!("a={}", w("a.kv")),
        "--kv",
        &format!("b={}", w("cut.kv")),
        "--kv",
        &format!("c={}", w("new.kv")),
        "--db",
        &format!("db={}", w("d.db")),
        "--db",
        &format!("wdb={}", w("w.db")),
    ]
    .map(String::from)
    .into();
    ok(run(&fill, grants[..4].to_vec(), &[]));
    let mut cut = std::fs::OpenOptions::new().append(true).open(w("cut.kv")).unwrap();
    std::io::Write::write_all(&mut cut, &[9, 0, 0]).unwrap();
    std::fs::write(w("new.kv"), "").unwrap();
    let conn = rusqlite::Connection::open(w("d.db")).unwrap();
    conn.execute_batch("CREATE TABLE t (n); INSERT INTO t VALUES (1), (2);")
        .unwrap();
    drop(conn);
    assert_eq!(mode(&w("d.db")), "delete");
    let conn = rusqlite::Connection::open(w("w.db")).unwrap();
    conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t (n);")
        .unwrap();
    conn.execute_batch("INSERT INTO t VALUES (1), (2), (3);").unwrap();
    drop(conn);
    assert!(std::fs::metadata(w("w.db-wal")).unwrap().len() > 0, "w.db's frames");
    (prog, grants)
}

fn ok(args: Vec<String>) {
    let (code, err) = kio(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(code, 0, "{args:?}: {err}");
}

fn mode(db: &str) -> String {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap()
}

type Files = BTreeMap<PathBuf, (u64, SystemTime, Vec<u8>)>;

/// `listing` of `work` but each `-shm` (SQLite's WAL index, which any reader may rebuild).
fn files_but_shm(s: &Setup) -> Files {
    (listing(&s.work).into_iter())
        .filter(|(p, _)| !p.to_string_lossy().ends_with("-shm"))
        .collect()
}

/// `Setup::refused_leaving` with exit 2, against `before` (`files_but_shm`).
fn refused_since(s: &Setup, before: Files, args: &[String], err: &str, new: &[&str]) {
    let (code, stderr) = kio(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(code, 2, "{args:?}: {stderr}");
    assert!(stderr.contains(err), "{args:?}: {stderr}");
    let after = files_but_shm(s);
    for (p, was) in &before {
        assert!(after.get(p) == Some(was), "{args:?} changed {}: {stderr}", p.display());
    }
    for p in after.keys().filter(|p| !before.contains_key(*p)) {
        let ok = new.iter().any(|n| s.work.join(n) == *p);
        assert!(ok, "{args:?} created {}: {stderr}", p.display());
    }
}

/// H55: every store stays byte-identical when a later open (`--audit`) fails, a WAL-mode
/// database's frames included; once every open succeeds, each is changed as before.
#[test]
fn stores_are_unchanged_until_every_open_succeeds() {
    let s = Setup::new();
    let (prog, grants) = stores(&s);
    let w = |n: &str| s.work(n);
    let len = |f: &str| std::fs::metadata(w(f)).unwrap().len();
    let (a, cut) = (len("a.kv"), len("cut.kv"));
    let late = run(&prog, grants.clone(), &["--audit", &w("nodir/au.log")]);
    refused_since(&s, files_but_shm(&s), &late, "--audit", &[]);
    ok(run(&prog, grants, &[]));
    assert!(len("a.kv") < a, "a.kv not compacted");
    assert_eq!(len("cut.kv"), cut - 3, "cut.kv's tail kept");
    assert_eq!(std::fs::read(w("new.kv")).unwrap(), b"kio-kv1\n");
    assert_eq!(mode(&w("d.db")), "wal");
    // Checkpointed on close once the run was not refused: the frames are in the file.
    assert!(!s.work.join("w.db-wal").exists(), "w.db's frames not checkpointed");
    let conn = rusqlite::Connection::open(w("w.db")).unwrap();
    let n: i64 = conn.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 3);
}

/// H55: a database another connection holds (a read transaction: SQLite's SHARED lock) passes
/// its check and fails at the WAL switch, after the `--log` and `--audit` opens: a new audit log
/// remains, empty, and no store or database has changed (open_questions #462).
#[test]
fn a_database_busy_at_commit_leaves_every_store_unchanged() {
    let s = Setup::new();
    let (prog, grants) = stores(&s);
    // Read first: closing any descriptor of d.db in this process drops the holder's POSIX locks.
    let before = files_but_shm(&s);
    let holder = rusqlite::Connection::open(s.work("d.db")).unwrap();
    holder.execute_batch("BEGIN; SELECT n FROM t;").unwrap();
    let extra = ["--audit", &s.work("au.log")];
    let busy = run(&prog, grants.clone(), &extra);
    let d = s.work("d.db");
    refused_since(
        &s,
        before,
        &busy,
        &format!("--db db={d}: {d}: database is locked"),
        &["au.log"],
    );
    assert_eq!(std::fs::read(s.work("au.log")).unwrap(), b"", "an audit header");
    drop(holder);
    ok(run(&prog, grants, &[]));
    assert_eq!(mode(&d), "wal");
}
