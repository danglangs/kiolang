//! The `Db` capability (H17): one SQLite database per grant (`--db name=path`, `path:ro` or
//! `:memory:`), shared by every run of the process behind a mutex. SQL text is the program's,
//! and SQLite runs on the host outside Wasm fuel, so the connection is fenced: an authorizer
//! refuses every statement that could reach another file, change the connection or run code
//! (ATTACH, DETACH, PRAGMA but a read-only few, transactions outside `transaction`,
//! `load_extension`); `SQLITE_DBCONFIG_DEFENSIVE` and a limit of zero attached databases close
//! the back doors (`VACUUM INTO`, `writable_schema`); SQLite's own limits are lowered; a progress
//! handler interrupts a statement once the run's deadline passes, and host versions of `instr`,
//! `replace`, `like` and `glob` (which scan inside one virtual-machine step) check it as they
//! scan; a process-wide hard heap limit bounds SQLite's memory, where its temp store lives, and
//! `max_page_count` the database's size. No SQL reads the clock or randomness (H49): the
//! date and time functions refuse "now" and the time zone, `random()` and `CURRENT_TIME` are
//! refused, the connection's VFS has no clock, and SQLite's PRNG starts from a fixed seed.
use crate::kio::caps::db::{Db as Handle, DbErr, HostDb, SqlValue};
use crate::State;
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{ffi, Connection, ErrorCode, OpenFlags};
use std::collections::HashMap;
use std::ffi::{c_int, c_void, CStr};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError, TryLockError};
use std::time::{Duration, Instant};
use wasmtime::component::Resource;
use wasmtime::Result;

/// The longest statement, in bytes (`SQLITE_LIMIT_SQL_LENGTH`).
const SQL_MAX: i32 = 1 << 20;
/// The largest text or blob, as a parameter, a column or inside SQLite (`SQLITE_LIMIT_LENGTH`),
/// and the most bytes one `query` returns.
const BYTES_MAX: usize = 8 << 20;
/// The most rows one `query` returns.
pub const ROWS_MAX: usize = 10_000;
/// The most statements in one `transaction`.
const STATEMENTS_MAX: usize = 1_000;
/// How long a call waits for another process's lock, or another request's statement on the
/// shared connection, before `busy`; the run's deadline cuts it.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);
/// How often a call waiting for the connection looks again.
const LOCK_POLL: Duration = Duration::from_micros(100);
/// Virtual-machine steps between checks of the run's deadline.
const PROGRESS_OPS: i32 = 1_000;
/// The most memory SQLite may hold in this process, all connections together: temp tables and
/// sorts live there (`temp_store=MEMORY`), so a runaway statement fails with `too-large`.
pub const HEAP_MAX: i64 = 256 << 20;
/// The largest database, in MB, without `--db-mb`: the `--kv-mb` default.
pub const DB_MB: u64 = 64;
/// Bytes a host string function scans between checks of the run's deadline.
const SCAN_CHECK: usize = 64 << 10;

/// The pragmas a program may run; everything else is `denied`. `SCHEMA_PRAGMAS` describe a
/// table or index named in their argument; `READ_PRAGMAS` are read only without a value (FTS5
/// reads `data_version` and R*Tree `page_size` themselves).
const SCHEMA_PRAGMAS: [&str; 5] = [
    "table_info",
    "table_xinfo",
    "index_list",
    "index_info",
    "foreign_key_list",
];
const READ_PRAGMAS: [&str; 3] = ["foreign_keys", "data_version", "page_size"];

/// Functions refused whatever their arguments: `load_extension` runs code; `fts3_tokenizer`
/// gives out (and, if ever enabled, takes) a raw pointer.
const DENIED_FUNCTIONS: [&str; 2] = ["load_extension", "fts3_tokenizer"];

/// Functions refused whatever their arguments because they read randomness or the clock (H49):
/// by the authorizer as the program's SQL is prepared and, for SQL it never sees (a schema
/// written before), by `register_pure`'s replacements as they run. The first two are randomness.
const IMPURE_FUNCTIONS: [&str; 5] = [
    "random",
    "randomblob",
    "current_time",
    "current_date",
    "current_timestamp",
];

/// One granted database. `host` is set while the connection runs the host's own statements
/// (`BEGIN`, `COMMIT`, `ROLLBACK`), which the authorizer refuses to the program.
pub struct Db {
    conn: Mutex<Connection>,
    /// The path as granted, or `:memory:`.
    target: String,
    pub read_only: bool,
    host: Arc<AtomicBool>,
    /// Device and inode of the file, to refuse a second grant of it.
    id: Option<(u64, u64)>,
    /// The current call's deadline, for the host string functions.
    deadline: Deadline,
    /// The next statement's PRNG seed (H49): a stream per statement, the same on every run.
    seeds: AtomicU32,
}

/// The path of a `--db` spec and whether it ends in `:ro`.
pub fn split_spec(spec: &str) -> (&str, bool) {
    crate::kv::split_spec(spec)
}

/// The first write (`exec`, `transaction`, `exec_rows`, `transaction_rows`) an authority report's
/// `main` line shows on `name`.
pub fn write_in_report(report: &str, name: &str) -> Option<&'static str> {
    let calls = crate::entry_calls(report);
    ["exec", "transaction", "exec_rows", "transaction_rows"]
        .into_iter()
        .find(|m| calls.contains(&(name.to_string(), m.to_string())))
}

/// Open every `(name, spec)` grant, each at most `mb` MB, or say which one cannot be and why:
/// `check_all`, then `commit`.
pub fn open_all(
    specs: &[(String, String)],
    mb: u64,
    own: &[crate::FileId],
) -> std::result::Result<Vec<(String, Arc<Db>)>, String> {
    check_all(specs, mb, own)?.commit()
}

/// Every grant open and fenced, no database switched to WAL yet (H55).
pub struct Checked(Vec<(String, String, Db)>);

impl Checked {
    /// Switch each writable database file to WAL, in grant order: the first change kio makes to
    /// an existing database, run once every other open has succeeded.
    pub fn commit(self) -> std::result::Result<Vec<(String, Arc<Db>)>, String> {
        let mut out = Vec::new();
        for (name, flag, db) in self.0 {
            db.to_wal().map_err(|e| format!("{flag}: {e}"))?;
            out.push((name, Arc::new(db)));
        }
        Ok(out)
    }
}

/// Open every `(name, spec)` grant, each at most `mb` MB, or say which one cannot be and why,
/// changing no existing database (a new file is created empty). A database's file must not be
/// one of `own` (the program's files and the grants file, by device and inode) once SQLite has
/// opened it, before any statement runs (H53).
pub fn check_all(specs: &[(String, String)], mb: u64, own: &[crate::FileId]) -> std::result::Result<Checked, String> {
    let mut out: Vec<(String, String, Db)> = Vec::new();
    for (name, spec) in specs {
        let flag = format!("--db {name}={spec}");
        if out.iter().any(|(n, ..)| n == name) {
            return Err(format!(
                "{flag}: `{name}` is granted twice\n  hint: give each database one name"
            ));
        }
        let (path, ro) = split_spec(spec);
        if path == ":memory:" && ro {
            return Err(format!(
                "{flag}: an in-memory database is never read-only\n  hint: drop `:ro`; only this process can write it"
            ));
        }
        let db = match spec.as_str() {
            ":memory:" => Db::memory(mb),
            _ => Db::check(Path::new(path), ro, mb, own),
        };
        let db = db.map_err(|e| format!("{flag}: {e}"))?;
        if let Some((other, ..)) = out.iter().find(|(_, _, d)| db.id.is_some() && d.id == db.id) {
            return Err(format!(
                "{flag}: the same file as --db {other}\n  hint: grant one database once, or give each grant its own file"
            ));
        }
        out.push((name.clone(), flag, db));
    }
    Ok(Checked(out))
}

/// Once per process, before the first connection opens: cap SQLite's heap (SQLite keeps memory
/// statistics, which the limit needs; the bundled build does not turn them off), fix the PRNG's
/// seed (FTS5 draws from it as a connection opens) and register `VFS`.
fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: a plain C call with no pointers.
        unsafe { rusqlite::ffi::sqlite3_hard_heap_limit64(HEAP_MAX) };
        reseed(1);
        register_vfs();
    });
}

/// The VFS every connection opens on: the default one with a clock that always fails, so a
/// date function SQLite reaches without `register_pure`'s check (one a later SQLite adds, or a
/// built-in it prefers while it runs its own SQL, as in `VACUUM`) gives NULL, never the time.
const VFS: &CStr = c"kio-no-clock";

fn register_vfs() {
    unsafe extern "C" fn no_time(_: *mut ffi::sqlite3_vfs, out: *mut f64) -> c_int {
        // SAFETY: SQLite passes a valid out pointer.
        unsafe { *out = 0.0 };
        ffi::SQLITE_ERROR
    }
    unsafe extern "C" fn no_time64(_: *mut ffi::sqlite3_vfs, out: *mut ffi::sqlite3_int64) -> c_int {
        // SAFETY: as `no_time`.
        unsafe { *out = 0 };
        ffi::SQLITE_ERROR
    }
    // SAFETY: the default VFS lives for the process; the copy shares its methods and app data
    // (which take the VFS they are called through and read only fields copied unchanged), and is
    // leaked, so it outlives every connection.
    unsafe {
        let base = ffi::sqlite3_vfs_find(std::ptr::null());
        assert!(!base.is_null(), "SQLite has no default VFS");
        let mut vfs = *base;
        vfs.zName = VFS.as_ptr();
        vfs.xCurrentTime = Some(no_time);
        vfs.xCurrentTimeInt64 = Some(no_time64);
        let rc = ffi::sqlite3_vfs_register(Box::into_raw(Box::new(vfs)), 0);
        assert_eq!(rc, ffi::SQLITE_OK, "registering the no-clock VFS");
    }
}

/// Seed SQLite's PRNG with `seed` (not 0, which means the OS's randomness) and restart it: at
/// startup, and before every program statement with the grant's next seed, so the rowid SQLite
/// picks past the largest and the names it gives colliding columns are the same on every run,
/// and never drawn from the OS.
fn reseed(seed: u32) {
    // SAFETY: `SQLITE_TESTCTRL_PRNG_SEED` takes an int and a connection, which may be null.
    unsafe {
        ffi::sqlite3_test_control(
            ffi::SQLITE_TESTCTRL_PRNG_SEED,
            seed as c_int,
            std::ptr::null_mut::<ffi::sqlite3>(),
        );
    }
}

/// `path`'s directory, named with a hint when it is missing (unless `ro`: a read-only grant then
/// says the file is missing) or is not a directory (H46, H47). `what` is "database" or "store".
pub(crate) fn check_parent(path: &Path, ro: bool, what: &str) -> std::result::Result<(), String> {
    let shown = path.display();
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match std::fs::metadata(parent) {
        Err(e) if !ro && e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "{shown}: the directory {} does not exist\n  hint: create it first (`mkdir -p {}`)",
            parent.display(),
            parent.display()
        )),
        Ok(m) if !m.is_dir() => Err(format!(
            "{shown}: {} is not a directory\n  hint: name a {what} inside a directory",
            parent.display()
        )),
        _ => Ok(()),
    }
}

impl Db {
    /// A database lost when the process exits, of at most `mb` MB.
    pub fn memory(mb: u64) -> std::result::Result<Self, String> {
        setup();
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_in_memory_with_flags_and_vfs(flags, VFS).map_err(|e| e.to_string())?;
        Db::fence(conn, ":memory:".into(), false, None, mb)
    }

    /// Open (or create) the SQLite file at `path`, to grow to at most `mb` MB; read-only with
    /// `ro`, which needs the file to exist. Never through a symlink. Errors name the file and say
    /// what to do. A file that is one of `own` once open is refused before any statement runs.
    pub fn open(path: &Path, ro: bool, mb: u64, own: &[crate::FileId]) -> std::result::Result<Self, String> {
        let db = Db::check(path, ro, mb, own)?;
        db.to_wal()?;
        Ok(db)
    }

    /// Switch a writable database file to WAL (H55: after every grant's `check`). Nothing for
    /// `:memory:` or a read-only grant.
    fn to_wal(&self) -> std::result::Result<(), String> {
        if self.read_only || self.target == ":memory:" {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let fail = |e: rusqlite::Error| format!("{}: {}", self.target, message(&e));
        // The authorizer refuses a PRAGMA with a value to the program, not to the host.
        self.host.store(true, Relaxed);
        let r = conn.execute_batch("PRAGMA journal_mode = WAL;");
        self.host.store(false, Relaxed);
        r.map_err(fail)?;
        // Every open succeeded: closing checkpoints again, as SQLite does by default.
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)
            .map(drop)
            .map_err(fail)
    }

    /// `open` up to its first change to the file: SQLite has opened it (creating it empty if
    /// new), it is compared with `own` and the connection fenced, still in its journal mode.
    fn check(path: &Path, ro: bool, mb: u64, own: &[crate::FileId]) -> std::result::Result<Self, String> {
        let shown = path.display();
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!(
                "{shown} is a symbolic link\n  hint: grant the file it points to"
            ));
        }
        // SQLite's own error for these is `unable to open database file`, naming neither.
        check_parent(path, ro, "database")?;
        let mut flags = OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if ro {
            if !path.exists() {
                return Err(format!(
                    "{shown} does not exist\n  hint: a read-only database is written by another kio: run it once first, or drop `:ro`"
                ));
            }
            flags |= OpenFlags::SQLITE_OPEN_READ_ONLY;
        } else {
            flags |= OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        }
        // The path with its directories' symlinks resolved, so `NOFOLLOW` sees none (macOS's
        // `/var` is one); absolute, so SQLite reads none of it as a `file:` URI.
        let real = crate::resolve(path).ok_or_else(|| {
            format!(
                "{shown} has `.` or `..` past the directories that exist\n  hint: name the database by a plain path"
            )
        })?;
        setup();
        let conn =
            Connection::open_with_flags_and_vfs(&real, flags, VFS).map_err(|e| format!("{shown}: {}", message(&e)))?;
        let id = std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        // SQLite holds the only handle, so the path is compared just after SQLite opened it: a
        // file swapped in for the open and out again before this is not seen (open_questions #440).
        if id.is_some_and(|id| own.contains(&id)) {
            return Err(format!(
                "{shown} changed while kio was starting: the file opened is the program's or the grants file\n  hint: run again once nothing is changing it"
            ));
        }
        // A WAL left with frames would be checkpointed into the file, and removed, when this
        // connection closes after a later open fails: kept until `to_wal` (H55). Without a `-wal`
        // there is nothing to checkpoint, and closing removes the `-wal`/`-shm` a read made.
        if !ro && std::fs::symlink_metadata(format!("{shown}-wal")).is_ok() {
            conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
                .map_err(|e| format!("{shown}: {}", message(&e)))?;
        }
        Db::fence(conn, shown.to_string(), ro, id, mb).map_err(|e| format!("{shown}: {e}"))
    }

    /// Harden `conn` and install the authorizer: the one place every connection is set up.
    fn fence(
        conn: Connection,
        target: String,
        read_only: bool,
        id: Option<(u64, u64)>,
        mb: u64,
    ) -> std::result::Result<Self, String> {
        let mut conn = conn;
        let set = |conn: &Connection| -> rusqlite::Result<()> {
            for (c, on) in [
                (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true),
                (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
                (DbConfig::SQLITE_DBCONFIG_DQS_DML, false),
                (DbConfig::SQLITE_DBCONFIG_DQS_DDL, false),
                (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE, false),
                (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE, false),
            ] {
                conn.set_db_config(c, on)?;
            }
            for (l, n) in [
                (Limit::SQLITE_LIMIT_LENGTH, BYTES_MAX as i32),
                (Limit::SQLITE_LIMIT_SQL_LENGTH, SQL_MAX),
                (Limit::SQLITE_LIMIT_COLUMN, 1_000),
                (Limit::SQLITE_LIMIT_EXPR_DEPTH, 256),
                (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 50),
                (Limit::SQLITE_LIMIT_VDBE_OP, 1_000_000),
                (Limit::SQLITE_LIMIT_FUNCTION_ARG, 32),
                (Limit::SQLITE_LIMIT_ATTACHED, 0),
                (Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 1_024),
                (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 4_096),
                (Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 32),
                (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
            ] {
                conn.set_limit(l, n)?;
            }
            // Before the authorizer, which refuses every PRAGMA with a value.
            conn.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA foreign_keys = ON;")?;
            // SQLite keeps the larger of this and the pages the file already has.
            let page: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            let pages = (mb.saturating_mul(1 << 20) / page.max(512) as u64).clamp(1, 0xFFFF_FFFE);
            conn.execute_batch(&format!("PRAGMA max_page_count = {pages};"))?;
            Ok(())
        };
        set(&conn).map_err(|e| message(&e))?;
        let deadline = Arc::new(Mutex::new(Instant::now()));
        register_scans(&conn, &deadline).map_err(|e| message(&e))?;
        register_pure(&conn).map_err(|e| message(&e))?;
        let host = Arc::new(AtomicBool::new(false));
        let flag = host.clone();
        conn.authorizer(Some(move |ctx: AuthContext| {
            authorize(&ctx, flag.load(Relaxed), read_only)
        }))
        .map_err(|e| message(&e))?;
        Ok(Db {
            conn: Mutex::new(conn),
            target,
            read_only,
            host,
            id,
            deadline,
            seeds: AtomicU32::new(1),
        })
    }

    /// The grant as the audit header shows it: the file, with `:ro` if read-only, or `:memory:`.
    pub fn label(&self) -> String {
        match self.read_only {
            true => format!("{}:ro", self.target),
            false => self.target.clone(),
        }
    }

    /// The path, or `:memory:`.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The connection, or `None` once another call has kept it past `until`. A statement runs
    /// until its own run's deadline, which may be far later than this one's, so a wait is
    /// bounded: the other requests of a server get `busy` instead of losing their whole deadline,
    /// and no worker lingers on the lock.
    fn lock(&self, until: Instant) -> Option<MutexGuard<'_, Connection>> {
        loop {
            match self.conn.try_lock() {
                Ok(conn) => return Some(conn),
                Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() >= until => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_POLL),
            }
        }
    }

    /// Run `sqls` with `params` (one list per statement) under the connection's lock: one
    /// statement for `query` and `exec`, in one transaction otherwise, all or nothing (the last
    /// statement's rows for `exec_rows` and `transaction_rows`). Waits for
    /// the connection, then for another process's lock, at most `BUSY_TIMEOUT` each, or until
    /// `deadline`; a statement still running at `deadline` is interrupted.
    fn run(
        &self,
        mode: Mode,
        sqls: &[String],
        params: &[Vec<SqlValue>],
        deadline: Instant,
    ) -> std::result::Result<Out, Fail> {
        let until = (Instant::now() + BUSY_TIMEOUT).min(deadline);
        let Some(mut conn) = self.lock(until) else {
            return Err(Fail::Db(DbErr::Busy));
        };
        conn.progress_handler(PROGRESS_OPS, Some(move || Instant::now() >= deadline))?;
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner()) = deadline;
        let left = deadline.saturating_duration_since(Instant::now());
        conn.busy_timeout(left.min(BUSY_TIMEOUT))?;
        // The host's own statements, which the authorizer allows while `host` is set: reset on a
        // panic too, or every later statement would run unfenced.
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Relaxed);
            }
        }
        let trusted = |sql: &str| {
            self.host.store(true, Relaxed);
            let _reset = Reset(&self.host);
            conn.execute_batch(sql)
        };
        // Each statement on its own PRNG stream (H49).
        let statement = |sql: &str, p: &[SqlValue], rows: Rows| {
            reseed(self.seeds.fetch_add(1, Relaxed).max(1));
            statement(&conn, sql, p, rows)
        };
        // Only a panic inside an earlier `transaction` leaves one open: end it, or every later
        // write would land in it and `BEGIN` would fail.
        if !conn.is_autocommit() {
            trusted("ROLLBACK")?;
        }
        // `exec_rows` runs inside a transaction too: a result cap stops it partway through its
        // rows, and in autocommit mode the write so far would stay.
        let rows = match mode {
            Mode::Query => return statement(&sqls[0], &params[0], Rows::ReadOnly),
            Mode::Exec => return statement(&sqls[0], &params[0], Rows::Refused(EXEC_ROWS)),
            Mode::ExecRows => Rows::Wanted,
            Mode::Transaction => Rows::Refused("the statement returns rows: run it with `transaction_rows`"),
            Mode::TransactionRows => {
                Rows::Refused("the statement returns rows: only the last statement of `transaction_rows` may")
            }
        };
        if sqls.len() != params.len() {
            return Err(invalid(format!(
                "{} statements but {} parameter lists: give each statement its own list",
                sqls.len(),
                params.len()
            )));
        }
        if sqls.len() > STATEMENTS_MAX {
            return Err(Fail::TooLarge("statements"));
        }
        trusted("BEGIN")?;
        let run = || -> std::result::Result<Out, Fail> {
            let mut out = Out::default();
            for (i, (sql, p)) in sqls.iter().zip(params).enumerate() {
                let last = i + 1 == sqls.len() && mode != Mode::Transaction;
                let o = statement(sql, p, if last { Rows::Wanted } else { rows })?;
                out.changes += o.changes;
                if last {
                    (out.rows, out.bytes) = (o.rows, o.bytes);
                }
            }
            trusted("COMMIT")?;
            Ok(out)
        };
        match run() {
            Ok(out) => Ok(out),
            Err(e) => {
                // An interrupted write has already rolled the transaction back.
                if !conn.is_autocommit() {
                    let _ = trusted("ROLLBACK");
                }
                Err(e)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Query,
    Exec,
    ExecRows,
    Transaction,
    TransactionRows,
}

/// `exec`'s refusal of a statement with result columns.
const EXEC_ROWS: &str = "the statement returns rows: run it with `exec_rows`";

/// What a statement may do with result columns: return its rows (`exec_rows`, the last of
/// `transaction_rows`); return them only if SQLite reports it read-only (`query`: a write is
/// `denied`); or none at all (`exec`, `transaction`: `invalid` with this message).
#[derive(Clone, Copy)]
enum Rows {
    Wanted,
    ReadOnly,
    Refused(&'static str),
}

/// What a call produced: the rows (`query`, `exec_rows`, `transaction_rows`), the rows changed
/// and the bytes of the rows.
#[derive(Default)]
struct Out {
    rows: Vec<Vec<SqlValue>>,
    changes: i64,
    bytes: usize,
}

/// A refused or failed statement: the error to give the program, or SQLite's, classified later
/// (an interrupt is the run's deadline, which stops the run). `TooLarge` names the host's limit;
/// `QueryWrites` is `denied` with a hint in the audit line (the authorizer's denials have none:
/// `exec` refuses those too).
enum Fail {
    Db(DbErr),
    QueryWrites,
    TooLarge(&'static str),
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Sqlite(e)
    }
}

fn invalid(msg: String) -> Fail {
    Fail::Db(DbErr::Invalid(msg))
}

/// Whether the program may do `ctx`'s action: the host's own statements always; the program's
/// never an ATTACH, DETACH, transaction or savepoint, a PRAGMA outside `SCHEMA_PRAGMAS` and
/// `READ_PRAGMAS`, or a `DENIED_FUNCTIONS` call; and on a read-only database no write.
fn authorize(ctx: &AuthContext, host: bool, read_only: bool) -> Authorization {
    use AuthAction::*;
    if host {
        return Authorization::Allow;
    }
    let allowed = match ctx.action {
        Attach { .. } | Detach { .. } | Transaction { .. } | Savepoint { .. } | Unknown { .. } => false,
        Pragma {
            pragma_name,
            pragma_value,
        } => {
            let named = |list: &[&str]| list.iter().any(|p| p.eq_ignore_ascii_case(pragma_name));
            named(&SCHEMA_PRAGMAS) || (named(&READ_PRAGMAS) && pragma_value.is_none())
        }
        Function { function_name } => !DENIED_FUNCTIONS
            .iter()
            .chain(&IMPURE_FUNCTIONS)
            .any(|f| f.eq_ignore_ascii_case(function_name)),
        Read { .. } | Select | Recursive => true,
        // Everything else writes the database or its schema.
        _ => !read_only,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Prepare `sql`, bind `params` and step it to the end: its rows as `rows` allows. Rows past
/// `ROWS_MAX` or `BYTES_MAX` are `too-large`.
fn statement(conn: &Connection, sql: &str, params: &[SqlValue], rows: Rows) -> std::result::Result<Out, Fail> {
    if sql.contains('\0') {
        return Err(invalid("the SQL holds a NUL byte".into()));
    }
    let mut stmt = conn.prepare(sql)?;
    let n = stmt.parameter_count();
    if n != params.len() {
        return Err(invalid(format!(
            "the statement takes {n} parameters, {} were given",
            params.len()
        )));
    }
    let cols = stmt.column_count();
    // A blank or comment-only `sql` prepares to no statement at all.
    if n == 0 && cols == 0 && stmt.expanded_sql().is_none() {
        return Err(invalid("no statement".into()));
    }
    // Before anything runs, so an `INSERT .. RETURNING` under `exec` or `query` inserts nothing.
    match rows {
        Rows::Refused(why) if cols > 0 => return Err(invalid(why.into())),
        Rows::ReadOnly if !stmt.readonly() => return Err(Fail::QueryWrites),
        _ => {}
    }
    for (i, p) in params.iter().enumerate() {
        match p {
            SqlValue::Null => stmt.raw_bind_parameter(i + 1, rusqlite::types::Null)?,
            SqlValue::Int(n) => stmt.raw_bind_parameter(i + 1, n)?,
            SqlValue::Float(x) => stmt.raw_bind_parameter(i + 1, x)?,
            SqlValue::Text(s) => stmt.raw_bind_parameter(i + 1, s.as_str())?,
            SqlValue::Blob(b) => stmt.raw_bind_parameter(i + 1, b.as_slice())?,
        }
    }
    let before = conn.total_changes();
    let mut out = Out::default();
    let mut rows = stmt.raw_query();
    while let Some(row) = rows.next()? {
        if out.rows.len() == ROWS_MAX {
            return Err(Fail::TooLarge("rows"));
        }
        let mut r = Vec::with_capacity(cols);
        for i in 0..cols {
            let v = match row.get_ref(i)? {
                ValueRef::Null => SqlValue::Null,
                ValueRef::Integer(n) => SqlValue::Int(n),
                ValueRef::Real(x) => SqlValue::Float(x),
                // Text another writer stored that is not UTF-8 crosses lossily: a WIT string is UTF-8.
                ValueRef::Text(b) => SqlValue::Text(String::from_utf8_lossy(b).into_owned()),
                ValueRef::Blob(b) => SqlValue::Blob(b.to_vec()),
            };
            out.bytes += size(&v);
            r.push(v);
        }
        if out.bytes > BYTES_MAX {
            return Err(Fail::TooLarge("bytes"));
        }
        out.rows.push(r);
    }
    drop(rows);
    // SQLite's `changes()`: the rows this statement changed directly. It is stale after a
    // statement that changed nothing (a `CREATE TABLE` after an `INSERT`), which the total tells.
    if conn.total_changes() > before {
        out.changes = conn.changes() as i64;
    }
    Ok(out)
}

/// The bytes a value is charged as: 8 for a scalar, its length for text or a blob.
fn size(v: &SqlValue) -> usize {
    match v {
        SqlValue::Text(s) => s.len(),
        SqlValue::Blob(b) => b.len(),
        _ => 8,
    }
}

/// SQLite's message for `e`.
fn message(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(_, Some(m)) => m.clone(),
        rusqlite::Error::SqlInputError { msg, offset, .. } if *offset >= 0 => format!("{msg} at byte {offset}"),
        rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
        rusqlite::Error::MultipleStatement => "one statement per call".into(),
        e => e.to_string(),
    }
}

/// The run's deadline passed while a statement ran.
struct Interrupted;

/// `e` as the program sees it, with the limit a `TooLarge` hit for the audit line, or
/// `Interrupted`.
fn classify(e: Fail) -> std::result::Result<(DbErr, Option<&'static str>), Interrupted> {
    let e = match e {
        Fail::Db(e) => return Ok((e, None)),
        Fail::QueryWrites => return Ok((DbErr::Denied, None)),
        Fail::TooLarge(limit) => return Ok((DbErr::TooLarge, Some(limit))),
        Fail::Sqlite(e) => e,
    };
    let code = match &e {
        rusqlite::Error::SqliteFailure(f, _) => Some(f.code),
        rusqlite::Error::SqlInputError { error, .. } => Some(error.code),
        _ => None,
    };
    let too_large = |limit| Ok((DbErr::TooLarge, Some(limit)));
    // The authorizer's refusal of a clock or randomness function teaches as its replacement does.
    let refused = message(&e);
    let refused = refused.strip_prefix("not authorized to use function: ").unwrap_or("");
    let refused = refused.split(' ').next().unwrap_or("");
    if let Some(i) = IMPURE_FUNCTIONS.iter().position(|f| f.eq_ignore_ascii_case(refused)) {
        return Ok((DbErr::Invalid(impure(i)), None));
    }
    Ok((
        match code {
            Some(ErrorCode::OperationInterrupted) => return Err(Interrupted),
            Some(ErrorCode::ConstraintViolation) => DbErr::Constraint(message(&e)),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => DbErr::Busy,
            Some(ErrorCode::AuthorizationForStatementDenied | ErrorCode::ReadOnly) => DbErr::Denied,
            // SQLite's `SQL_MAX` refusal is "statement too long"; `BYTES_MAX` gives others.
            Some(ErrorCode::TooBig) if message(&e) == "statement too long" => return too_large("sql"),
            Some(ErrorCode::TooBig) => return too_large("value"),
            Some(ErrorCode::OutOfMemory) => return too_large("memory"),
            // `max_page_count` (`--db-mb`) as well as a full disk.
            Some(ErrorCode::DiskFull) => return too_large("db-mb"),
            // A function the authorizer refused is a plain error, "not authorized to use function".
            _ if message(&e).starts_with("not authorized") => DbErr::Denied,
            _ => DbErr::Invalid(message(&e)),
        },
        None,
    ))
}

/// `ok`, or the error's name: never its message, which could be long.
fn db_outcome<T>(r: &std::result::Result<T, DbErr>) -> String {
    match r {
        Ok(_) => "ok",
        Err(DbErr::Invalid(_)) => "invalid",
        Err(DbErr::Denied) => "denied",
        Err(DbErr::Busy) => "busy",
        Err(DbErr::TooLarge) => "too-large",
        Err(DbErr::Constraint(_)) => "constraint",
    }
    .into()
}

impl crate::kio::caps::db::Host for State {}

impl HostDb for State {
    fn query(
        &mut self,
        h: Resource<Handle>,
        sql: String,
        params: Vec<SqlValue>,
    ) -> Result<Result<Vec<Vec<SqlValue>>, DbErr>> {
        let arg = sql.clone();
        self.call(
            h.rep(),
            "query",
            &arg,
            |s| {
                let r = s.db_run(&h, Mode::Query, vec![sql], vec![params])?;
                Ok(r.map(|o| o.rows))
            },
            db_outcome,
        )
    }

    fn exec(&mut self, h: Resource<Handle>, sql: String, params: Vec<SqlValue>) -> Result<Result<i64, DbErr>> {
        let arg = sql.clone();
        self.call(
            h.rep(),
            "exec",
            &arg,
            |s| {
                s.writable_db(&h, "exec")?;
                let r = s.db_run(&h, Mode::Exec, vec![sql], vec![params])?;
                Ok(r.map(|o| o.changes))
            },
            db_outcome,
        )
    }

    fn exec_rows(
        &mut self,
        h: Resource<Handle>,
        sql: String,
        params: Vec<SqlValue>,
    ) -> Result<Result<Vec<Vec<SqlValue>>, DbErr>> {
        let arg = sql.clone();
        self.call(
            h.rep(),
            "exec_rows",
            &arg,
            |s| {
                s.writable_db(&h, "exec_rows")?;
                let r = s.db_run(&h, Mode::ExecRows, vec![sql], vec![params])?;
                Ok(r.map(|o| o.rows))
            },
            db_outcome,
        )
    }

    fn transaction_rows(
        &mut self,
        h: Resource<Handle>,
        sqls: Vec<String>,
        params: Vec<Vec<SqlValue>>,
    ) -> Result<Result<Vec<Vec<SqlValue>>, DbErr>> {
        let arg = sqls.join("; ");
        self.call(
            h.rep(),
            "transaction_rows",
            &arg,
            |s| {
                s.writable_db(&h, "transaction_rows")?;
                s.audit_extra = format!(r#","statements":{}"#, sqls.len());
                let r = s.db_run(&h, Mode::TransactionRows, sqls, params)?;
                Ok(r.map(|o| o.rows))
            },
            db_outcome,
        )
    }

    fn transaction(
        &mut self,
        h: Resource<Handle>,
        sqls: Vec<String>,
        params: Vec<Vec<SqlValue>>,
    ) -> Result<Result<i64, DbErr>> {
        let arg = sqls.join("; ");
        self.call(
            h.rep(),
            "transaction",
            &arg,
            |s| {
                s.writable_db(&h, "transaction")?;
                s.audit_extra = format!(r#","statements":{}"#, sqls.len());
                let r = s.db_run(&h, Mode::Transaction, sqls, params)?;
                Ok(r.map(|o| o.changes))
            },
            db_outcome,
        )
    }

    fn drop(&mut self, h: Resource<Handle>) -> Result<()> {
        let _ = self.table.delete(Resource::<Arc<Db>>::new_own(h.rep()));
        Ok(())
    }
}

impl State {
    /// Stop the run if the database behind `h` is read-only: the startup check refuses a program
    /// whose report shows `exec`, `transaction`, `exec_rows` or `transaction_rows` on it, so this
    /// is defence in depth (the authorizer and the read-only open would refuse the write too).
    fn writable_db(&mut self, h: &Resource<Handle>, method: &str) -> Result<()> {
        if !self.table.get(&Resource::<Arc<Db>>::new_borrow(h.rep()))?.read_only {
            return Ok(());
        }
        let cap = self.handles.get(&h.rep()).map_or("?", |h| h.0.as_str());
        self.read_only_write = true;
        self.audit_msg = format!("db: `{cap}` is granted read-only, so `{cap} {method}` stops the run");
        Err(wasmtime::Error::msg(self.audit_msg.clone()))
    }

    /// Run `sqls` with `params` on the database behind `h`, on a worker within the run's
    /// deadline (H5): parameter bytes are charged to `--io` first, result bytes after; the
    /// parameter count, the rows and the rows changed (each method's own), the limit a `TooLarge`
    /// hit (`rows`, `bytes`, `value`, `sql`, `statements`, `memory`, `db-mb`) and, for a write
    /// `query` refused, the hint, go in the audit line. A statement the deadline interrupts stops
    /// the run as a timeout.
    fn db_run(
        &mut self,
        h: &Resource<Handle>,
        mode: Mode,
        sqls: Vec<String>,
        params: Vec<Vec<SqlValue>>,
    ) -> Result<Result<Out, DbErr>> {
        let db = self.table.get(&Resource::<Arc<Db>>::new_borrow(h.rep()))?.clone();
        let count: usize = params.iter().map(Vec::len).sum();
        self.audit_extra += &format!(r#","params":{count}"#);
        self.spend_io(params.iter().flatten().map(size).sum())?;
        let deadline = self.deadline;
        let r = self.within(move || db.run(mode, &sqls, &params, deadline))?;
        match r {
            Ok(out) => {
                self.spend_io(out.bytes)?;
                self.audit_extra += &match mode {
                    Mode::Query => format!(r#","rows":{}"#, out.rows.len()),
                    Mode::Exec | Mode::Transaction => format!(r#","changes":{}"#, out.changes),
                    _ => format!(r#","changes":{},"rows":{}"#, out.changes, out.rows.len()),
                };
                Ok(Ok(out))
            }
            Err(e) => {
                if matches!(e, Fail::QueryWrites) {
                    self.audit_extra += r#","hint":"`query` only reads: use `exec` or `exec_rows`""#;
                }
                match classify(e) {
                    Ok((e, limit)) => {
                        if let Some(limit) = limit {
                            self.audit_extra += &format!(r#","limit":"{limit}""#);
                        }
                        Ok(Err(e))
                    }
                    Err(Interrupted) => {
                        self.timed_out = true;
                        Err(wasmtime::Error::msg("host call timed out"))
                    }
                }
            }
        }
    }
}

/// The current call's deadline, shared by a connection's string functions.
pub type Deadline = Arc<Mutex<Instant>>;

/// The flags of every host string function: like the built-ins, deterministic and usable in
/// views and triggers of an untrusted schema.
const SCAN_FLAGS: c_int = ffi::SQLITE_UTF8 | ffi::SQLITE_DETERMINISTIC | ffi::SQLITE_INNOCUOUS;

/// Replace SQLite's `instr`, `replace`, `like` (two and three arguments) and `glob` on `conn`
/// with ports of them (SQLite 3.54.1's `func.c`) that check `deadline` every `SCAN_CHECK`
/// bytes scanned: the built-ins scan inside one VDBE step, where the progress handler never
/// runs, so `instr` over megabytes held the connection for minutes. Registered through the C
/// API rather than `create_scalar_function`, whose arguments arrive as Rust values: the
/// functions call the same `sqlite3_value_*` the built-ins call, so a number or blob becomes
/// text exactly as there (SQLite's own float rendering, the database's encoding). Public for
/// the corpus test that compares them with the built-ins.
pub fn register_scans(conn: &Connection, deadline: &Deadline) -> rusqlite::Result<()> {
    let functions: [(&CStr, c_int, Kind); 5] = [
        (c"instr", 2, Kind::Instr),
        (c"replace", 3, Kind::Replace),
        (c"like", 2, Kind::Like(LIKE)),
        (c"like", 3, Kind::Like(LIKE)),
        (c"glob", 2, Kind::Like(GLOB)),
    ];
    for (name, args, kind) in functions {
        let scan = Box::into_raw(Box::new(Scan {
            deadline: deadline.clone(),
            kind,
        }));
        // SAFETY: `conn` is open; SQLite owns `scan` from here and frees it with `drop_scan`
        // when the function is replaced, the connection closes, or this call fails.
        let rc = unsafe {
            ffi::sqlite3_create_function_v2(
                conn.handle(),
                name.as_ptr(),
                args,
                SCAN_FLAGS,
                scan.cast(),
                Some(scan_call),
                None,
                None,
                Some(drop_scan),
            )
        };
        if rc != ffi::SQLITE_OK {
            return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(rc), None));
        }
    }
    Ok(())
}

/// A host string function's user data.
struct Scan {
    deadline: Deadline,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    Instr,
    Replace,
    Like(Wildcards),
}

/// SQLite's `compareInfo`: the any-sequence, any-character and set characters (0 for none), and
/// whether ASCII letters match either case.
#[derive(Clone, Copy)]
struct Wildcards {
    all: u32,
    one: u32,
    set: u32,
    no_case: bool,
}

/// `LIKE` as SQLite has it by default (`PRAGMA case_sensitive_like` is denied).
const LIKE: Wildcards = Wildcards {
    all: b'%' as u32,
    one: b'_' as u32,
    set: 0,
    no_case: true,
};
const GLOB: Wildcards = Wildcards {
    all: b'*' as u32,
    one: b'?' as u32,
    set: b'[' as u32,
    no_case: false,
};

/// The run's deadline passed inside a string function.
struct Stop;

/// Counts the bytes a string function scans; every `SCAN_CHECK` it looks at the deadline (only
/// then, so a call on short strings costs no lock or clock read).
struct Budget<'a> {
    deadline: &'a Deadline,
    scanned: usize,
}

impl Budget<'_> {
    fn tick(&mut self, n: usize) -> std::result::Result<(), Stop> {
        self.scanned += n;
        if self.scanned >= SCAN_CHECK {
            self.scanned = 0;
            if Instant::now() >= *self.deadline.lock().unwrap_or_else(|p| p.into_inner()) {
                return Err(Stop);
            }
        }
        Ok(())
    }
}

unsafe extern "C" fn drop_scan(p: *mut c_void) {
    // SAFETY: `p` is the `Box<Scan>` `register_scans` gave SQLite, freed once.
    drop(unsafe { Box::from_raw(p.cast::<Scan>()) });
}

/// The entry point of every host string function: past the deadline the statement fails as
/// interrupted, which stops the run as the progress handler does.
unsafe extern "C" fn scan_call(ctx: *mut ffi::sqlite3_context, argc: c_int, argv: *mut *mut ffi::sqlite3_value) {
    let call = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: SQLite passes the user data `register_scans` set and `argc` live arguments.
        let (scan, args) = unsafe {
            (
                &*ffi::sqlite3_user_data(ctx).cast::<Scan>(),
                std::slice::from_raw_parts(argv, argc as usize),
            )
        };
        let mut budget = Budget {
            deadline: &scan.deadline,
            scanned: 0,
        };
        // SAFETY: `ctx` and `args` are this call's.
        let r = unsafe {
            match scan.kind {
                Kind::Instr => instr_call(ctx, args, &mut budget),
                Kind::Replace => replace_call(ctx, args, &mut budget),
                Kind::Like(w) => like_call(ctx, args, w, &mut budget),
            }
        };
        if r.is_err() {
            // SAFETY: `ctx` is this call's.
            unsafe { ffi::sqlite3_result_error_code(ctx, ffi::SQLITE_INTERRUPT) };
        }
    }));
    if call.is_err() {
        // SAFETY: `ctx` is this call's.
        unsafe { ffi::sqlite3_result_error(ctx, c"host string function failed".as_ptr(), -1) };
    }
}

/// `v` as text (SQLite converts a number and reads a blob's bytes in place), or `None` for NULL
/// or out of memory. Valid until `v` is next converted or the call returns.
unsafe fn text<'a>(v: *mut ffi::sqlite3_value) -> Option<&'a [u8]> {
    // SAFETY: `v` is a live argument; SQLite returns its text and that text's length.
    unsafe {
        let p = ffi::sqlite3_value_text(v);
        (!p.is_null()).then(|| std::slice::from_raw_parts(p, ffi::sqlite3_value_bytes(v) as usize))
    }
}

/// `v`'s bytes as a blob, or `None` out of memory (SQLite gives no pointer for an empty blob).
unsafe fn blob<'a>(v: *mut ffi::sqlite3_value) -> Option<&'a [u8]> {
    // SAFETY: as `text`.
    unsafe {
        let p = ffi::sqlite3_value_blob(v).cast::<u8>();
        let n = ffi::sqlite3_value_bytes(v) as usize;
        match (p.is_null(), n) {
            (_, 0) => Some(&[]),
            (true, _) => None,
            (false, n) => Some(std::slice::from_raw_parts(p, n)),
        }
    }
}

/// `sqlite3_limit` of the connection running `ctx`.
unsafe fn limit(ctx: *mut ffi::sqlite3_context, id: c_int) -> usize {
    // SAFETY: `ctx` is a live call's.
    unsafe { ffi::sqlite3_limit(ffi::sqlite3_context_db_handle(ctx), id, -1) as usize }
}

/// `instrFunc`: NULL if either is NULL; 1 for an empty needle; else 1 + the characters (bytes,
/// if both are blobs) before the first occurrence, or 0. A blob beside text is read as text.
unsafe fn instr_call(
    ctx: *mut ffi::sqlite3_context,
    args: &[*mut ffi::sqlite3_value],
    budget: &mut Budget,
) -> std::result::Result<(), Stop> {
    use ffi::{SQLITE_BLOB as BLOB, SQLITE_NULL as NULL};
    // SAFETY: `ctx` and `args` are a live call's; the copies are freed before returning.
    unsafe {
        let (th, tn) = (ffi::sqlite3_value_type(args[0]), ffi::sqlite3_value_type(args[1]));
        if th == NULL || tn == NULL {
            return Ok(());
        }
        ffi::sqlite3_value_bytes(args[0]);
        if ffi::sqlite3_value_bytes(args[1]) == 0 {
            ffi::sqlite3_result_int64(ctx, 1);
            return Ok(());
        }
        let mut copies = [std::ptr::null_mut(); 2];
        let found = if th == BLOB && tn == BLOB {
            blob(args[0]).zip(blob(args[1])).map(|(h, n)| (h, n, false))
        } else if th != BLOB && tn != BLOB {
            text(args[0]).zip(text(args[1])).map(|(h, n)| (h, n, true))
        } else {
            // As SQLite: text copies, so the arguments keep their type.
            copies = [ffi::sqlite3_value_dup(args[0]), ffi::sqlite3_value_dup(args[1])];
            text(copies[0]).zip(text(copies[1])).map(|(h, n)| (h, n, true))
        };
        let r = match found {
            Some((h, n, is_text)) => instr(h, n, is_text, budget).map(|i| ffi::sqlite3_result_int64(ctx, i)),
            None => {
                ffi::sqlite3_result_error_nomem(ctx);
                Ok(())
            }
        };
        for c in copies {
            ffi::sqlite3_value_free(c);
        }
        r
    }
}

/// The position of `needle` (not empty) in `hay`, counting characters if `is_text`, else bytes.
/// SQLite tries byte 0 and then, in text, each byte that is not a UTF-8 continuation byte; this
/// jumps between the tries whose first byte matches and counts the characters passed.
fn instr(hay: &[u8], needle: &[u8], is_text: bool, budget: &mut Budget) -> std::result::Result<i64, Stop> {
    let Some(last) = hay.len().checked_sub(needle.len()) else {
        return Ok(0);
    };
    let tried = |b: u8| !is_text || b & 0xc0 != 0x80;
    let (mut i, mut n) = (0, 1);
    loop {
        if hay[i] == needle[0] {
            budget.tick(needle.len())?;
            if hay[i..i + needle.len()] == *needle {
                return Ok(n);
            }
        }
        let Some(k) = hay[i + 1..=last].iter().position(|&b| b == needle[0] && tried(b)) else {
            return Ok(0);
        };
        let j = i + 1 + k;
        budget.tick(j - i)?;
        n += hay[i + 1..=j].iter().filter(|&&b| tried(b)).count() as i64;
        i = j;
    }
}

/// `replaceFunc`: NULL if the string or pattern is NULL; the string (as text) if the pattern's
/// text is empty or starts with a NUL byte; NULL if the replacement is NULL; else every
/// occurrence replaced, left to right, as text; `too-large` past `SQLITE_LIMIT_LENGTH`.
unsafe fn replace_call(
    ctx: *mut ffi::sqlite3_context,
    args: &[*mut ffi::sqlite3_value],
    budget: &mut Budget,
) -> std::result::Result<(), Stop> {
    // SAFETY: `ctx` and `args` are a live call's; results are copied (`SQLITE_TRANSIENT`).
    unsafe {
        let Some(s) = text(args[0]) else { return Ok(()) };
        let Some(pattern) = text(args[1]) else { return Ok(()) };
        let result = |out: &[u8]| {
            let p = out.as_ptr().cast();
            ffi::sqlite3_result_text64(
                ctx,
                p,
                out.len() as u64,
                ffi::SQLITE_TRANSIENT(),
                ffi::SQLITE_UTF8 as u8,
            )
        };
        if at(pattern, 0) == 0 {
            result(s);
            return Ok(());
        }
        let Some(rep) = text(args[2]) else { return Ok(()) };
        match replace(s, pattern, rep, limit(ctx, ffi::SQLITE_LIMIT_LENGTH), budget)? {
            Some(out) => result(&out),
            None => ffi::sqlite3_result_error_toobig(ctx),
        }
        Ok(())
    }
}

/// `s` with each `pattern` (not empty) replaced by `rep`, or `None` once longer than `max`.
fn replace(
    s: &[u8],
    pattern: &[u8],
    rep: &[u8],
    max: usize,
    budget: &mut Budget,
) -> std::result::Result<Option<Vec<u8>>, Stop> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i + pattern.len() <= s.len() {
        // The next byte that could start an occurrence; the bytes before it are copied.
        let Some(k) = s[i..=s.len() - pattern.len()].iter().position(|&b| b == pattern[0]) else {
            break;
        };
        out.extend_from_slice(&s[i..i + k]);
        i += k;
        budget.tick(k + pattern.len())?;
        if s[i..i + pattern.len()] == *pattern {
            out.extend_from_slice(rep);
            i += pattern.len();
            if rep.len() > pattern.len() && out.len() + s.len() - i > max {
                return Ok(None);
            }
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&s[i..]);
    Ok(Some(out))
}

/// `likeFunc`, for `like(pattern, s)`, `like(pattern, s, escape)` and `glob(pattern, s)`:
/// `X LIKE Y ESCAPE Z` is `like(Y, X, Z)`. A pattern over `SQLITE_LIMIT_LIKE_PATTERN_LENGTH`
/// bytes or an escape that is not one character is an error; a NULL escape, pattern or string
/// is NULL; else 1 or 0. Text ends at its first NUL byte, as in SQLite.
unsafe fn like_call(
    ctx: *mut ffi::sqlite3_context,
    args: &[*mut ffi::sqlite3_value],
    mut w: Wildcards,
    budget: &mut Budget,
) -> std::result::Result<(), Stop> {
    // SAFETY: `ctx` and `args` are a live call's.
    unsafe {
        let n = ffi::sqlite3_value_bytes(args[0]) as usize;
        if n > limit(ctx, ffi::SQLITE_LIMIT_LIKE_PATTERN_LENGTH) {
            ffi::sqlite3_result_error(ctx, c"LIKE or GLOB pattern too complex".as_ptr(), -1);
            return Ok(());
        }
        let escape = if args.len() == 3 {
            let Some(e) = text(args[2]) else { return Ok(()) };
            if char_len(e) != 1 {
                let msg = c"ESCAPE expression must be a single character";
                ffi::sqlite3_result_error(ctx, msg.as_ptr(), -1);
                return Ok(());
            }
            let e = utf8_read(e, &mut 0);
            if e == w.all {
                w.all = 0;
            }
            if e == w.one {
                w.one = 0;
            }
            e
        } else {
            w.set
        };
        if let (Some(pattern), Some(s)) = (text(args[0]), text(args[1])) {
            let m = compare(pattern, 0, s, 0, &w, escape, budget)?;
            ffi::sqlite3_result_int64(ctx, (m == Match::Yes) as i64);
        }
        Ok(())
    }
}

/// The byte at `i`, or 0 past the end: SQLite's strings end in a NUL byte.
fn at(z: &[u8], i: usize) -> u8 {
    z.get(i).copied().unwrap_or(0)
}

/// `sqlite3Utf8Trans1`: the payload bits of a lead byte `0xc0..`.
const UTF8_TRANS1: [u8; 64] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, //
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f, //
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, //
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x00, 0x01, 0x02, 0x03, 0x00, 0x01, 0x00, 0x00, //
];

/// `sqlite3Utf8Read`: the character at `*i`, advancing past it; malformed UTF-8 reads as
/// SQLite reads it (an overlong form or a surrogate is U+FFFD, a stray continuation byte itself).
fn utf8_read(z: &[u8], i: &mut usize) -> u32 {
    let mut c = at(z, *i) as u32;
    *i += 1;
    if c >= 0xc0 {
        c = UTF8_TRANS1[(c - 0xc0) as usize] as u32;
        while at(z, *i) & 0xc0 == 0x80 {
            c = (c << 6) + (0x3f & at(z, *i)) as u32;
            *i += 1;
        }
        if c < 0x80 || c & 0xFFFF_F800 == 0xD800 {
            c = 0xFFFD;
        }
    }
    c
}

/// `SQLITE_SKIP_UTF8`.
fn skip_utf8(z: &[u8], i: &mut usize) {
    *i += 1;
    if at(z, *i - 1) >= 0xc0 {
        while at(z, *i) & 0xc0 == 0x80 {
            *i += 1;
        }
    }
}

/// `sqlite3Utf8CharLen(z, -1)`: the characters before the first NUL.
fn char_len(z: &[u8]) -> usize {
    let mut i = 0;
    let mut n = 0;
    while at(z, i) != 0 {
        skip_utf8(z, &mut i);
        n += 1;
    }
    n
}

/// `patternCompare`'s result: `NoWildcard` ends every enclosing search early.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Match {
    Yes,
    No,
    NoWildcard,
}

/// `patternCompare`, a line-for-line port: whether `s[si..]` matches `p[pi..]` under `w`, with
/// `other` the escape character (LIKE) or `[` (GLOB). Case folds ASCII only.
fn compare(
    p: &[u8],
    mut pi: usize,
    s: &[u8],
    mut si: usize,
    w: &Wildcards,
    other: u32,
    budget: &mut Budget,
) -> std::result::Result<Match, Stop> {
    let lower = |c: u32| (c as u8).to_ascii_lowercase() as u32;
    let upper = |c: u32| (c as u8).to_ascii_uppercase() as u32;
    let mut escaped = None;
    loop {
        budget.tick(1)?;
        let mut c = utf8_read(p, &mut pi);
        if c == 0 {
            break;
        }
        if c == w.all {
            // Skip further `*`s, and a string character for each `?` among them.
            loop {
                c = utf8_read(p, &mut pi);
                if c != w.all && (c != w.one || w.one == 0) {
                    break;
                }
                if c == w.one && utf8_read(s, &mut si) == 0 {
                    return Ok(Match::NoWildcard);
                }
            }
            if c == 0 {
                return Ok(Match::Yes);
            } else if c == other {
                if w.set == 0 {
                    c = utf8_read(p, &mut pi);
                    if c == 0 {
                        return Ok(Match::NoWildcard);
                    }
                } else {
                    // `[...]` right after `*`: try every position.
                    while at(s, si) != 0 {
                        budget.tick(1)?;
                        let m = compare(p, pi - 1, s, si, w, other, budget)?;
                        if m != Match::No {
                            return Ok(m);
                        }
                        skip_utf8(s, &mut si);
                    }
                    return Ok(Match::NoWildcard);
                }
            }
            // Find each place `c` occurs in `s` and match the rest of the pattern from there.
            if c < 0x80 {
                let (a, b) = if w.no_case { (upper(c), lower(c)) } else { (c, c) };
                let stop = |x: &u8| *x == 0 || *x as u32 == a || *x as u32 == b;
                loop {
                    // `strcspn`.
                    let k = s
                        .get(si..)
                        .map_or(0, |rest| rest.iter().position(stop).unwrap_or(rest.len()));
                    budget.tick(k)?;
                    si += k;
                    if at(s, si) == 0 {
                        break;
                    }
                    si += 1;
                    let m = compare(p, pi, s, si, w, other, budget)?;
                    if m != Match::No {
                        return Ok(m);
                    }
                }
            } else {
                loop {
                    budget.tick(1)?;
                    let c2 = utf8_read(s, &mut si);
                    if c2 == 0 {
                        break;
                    }
                    if c2 != c {
                        continue;
                    }
                    let m = compare(p, pi, s, si, w, other, budget)?;
                    if m != Match::No {
                        return Ok(m);
                    }
                }
            }
            return Ok(Match::NoWildcard);
        }
        if c == other {
            if w.set == 0 {
                c = utf8_read(p, &mut pi);
                if c == 0 {
                    return Ok(Match::No);
                }
                escaped = Some(pi);
            } else {
                // `[...]`, `[^...]`, with `]` first taken literally and `a-z` ranges.
                let mut prior = 0;
                let mut seen = false;
                let mut invert = false;
                c = utf8_read(s, &mut si);
                if c == 0 {
                    return Ok(Match::No);
                }
                let mut c2 = utf8_read(p, &mut pi);
                if c2 == b'^' as u32 {
                    invert = true;
                    c2 = utf8_read(p, &mut pi);
                }
                if c2 == b']' as u32 {
                    if c == b']' as u32 {
                        seen = true;
                    }
                    c2 = utf8_read(p, &mut pi);
                }
                while c2 != 0 && c2 != b']' as u32 {
                    budget.tick(1)?;
                    if c2 == b'-' as u32 && at(p, pi) != b']' && at(p, pi) != 0 && prior > 0 {
                        c2 = utf8_read(p, &mut pi);
                        if c >= prior && c <= c2 {
                            seen = true;
                        }
                        prior = 0;
                    } else {
                        if c == c2 {
                            seen = true;
                        }
                        prior = c2;
                    }
                    c2 = utf8_read(p, &mut pi);
                }
                if c2 == 0 || seen == invert {
                    return Ok(Match::No);
                }
                continue;
            }
        }
        let c2 = utf8_read(s, &mut si);
        if c == c2 {
            continue;
        }
        if w.no_case && c < 0x80 && c2 < 0x80 && lower(c) == lower(c2) {
            continue;
        }
        if c == w.one && escaped != Some(pi) && c2 != 0 {
            continue;
        }
        return Ok(Match::No);
    }
    Ok(if at(s, si) == 0 { Match::Yes } else { Match::No })
}

/// `IMPURE_FUNCTIONS[i]`'s refusal, naming the grant to use instead.
fn impure(i: usize) -> String {
    let f = IMPURE_FUNCTIONS[i];
    match i {
        0 | 1 => format!(
            "`{f}()` reads randomness, which SQL may not: draw it from an `Rng` grant (`--rng`) and pass it as a `?` parameter"
        ),
        _ => clock(&format!("`{}`", f.to_ascii_uppercase())),
    }
}

/// The refusal of `what`, a call that would read the clock.
fn clock(what: &str) -> String {
    format!(
        "{what} reads the clock, which SQL may not: read the time from a `Clock` grant (`--clock`) and pass it as a `?` parameter"
    )
}

/// SQLite's date and time functions: the name, the argument count (-1: any) and the positions
/// of the time values; the arguments after the last are modifiers.
const DATES: [(&CStr, c_int, &[usize]); 7] = [
    (c"date", -1, &[0]),
    (c"time", -1, &[0]),
    (c"datetime", -1, &[0]),
    (c"julianday", -1, &[0]),
    (c"unixepoch", -1, &[0]),
    (c"strftime", -1, &[1]),
    (c"timediff", 2, &[0, 1]),
];

/// Replace, on `conn`, `IMPURE_FUNCTIONS` with refusals, and the date and time functions with
/// ones that refuse a call reading the clock (a time value of `now`, `subsec` or `subsecond`, in
/// any case, or none at all) or the host's time zone (a `localtime` or `utc` modifier) and give
/// every other call to SQLite's own, on a private connection without the replacements. The
/// arguments are read as SQLite reads them: a number is never a word; anything else is text up
/// to its first NUL byte. Public for the test that compares them with the built-ins.
pub fn register_pure(conn: &Connection) -> rusqlite::Result<()> {
    setup();
    for (i, name) in IMPURE_FUNCTIONS.iter().enumerate() {
        let name = std::ffi::CString::new(*name).expect("no NUL in a function name");
        let flags = ffi::SQLITE_UTF8 | ffi::SQLITE_INNOCUOUS;
        create(
            conn,
            &name,
            -1,
            flags,
            std::ptr::without_provenance_mut(i),
            refuse_call,
            None,
        )?;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let builtins = Connection::open_in_memory_with_flags_and_vfs(flags, VFS)?;
    // The fenced connection's limits on a call, so `strftime` builds no value past them here.
    builtins.set_limit(Limit::SQLITE_LIMIT_LENGTH, BYTES_MAX as i32)?;
    builtins.set_limit(Limit::SQLITE_LIMIT_FUNCTION_ARG, 32)?;
    let builtins = Arc::new(Mutex::new(Builtins {
        conn: builtins,
        stmts: HashMap::new(),
    }));
    for (index, (name, args, _)) in DATES.into_iter().enumerate() {
        let date = Box::into_raw(Box::new(Date {
            index,
            builtins: builtins.clone(),
        }));
        create(conn, name, args, SCAN_FLAGS, date.cast(), date_call, Some(drop_date))?;
    }
    Ok(())
}

type Call = unsafe extern "C" fn(*mut ffi::sqlite3_context, c_int, *mut *mut ffi::sqlite3_value);

/// `sqlite3_create_function_v2`: SQLite owns `data` from here, and frees it with `drop` when
/// the function is replaced, the connection closes, or this call fails.
fn create(
    conn: &Connection,
    name: &CStr,
    args: c_int,
    flags: c_int,
    data: *mut c_void,
    call: Call,
    drop: Option<unsafe extern "C" fn(*mut c_void)>,
) -> rusqlite::Result<()> {
    // SAFETY: `conn` is open and `name` NUL-terminated.
    let rc = unsafe {
        ffi::sqlite3_create_function_v2(
            conn.handle(),
            name.as_ptr(),
            args,
            flags,
            data,
            Some(call),
            None,
            None,
            drop,
        )
    };
    match rc {
        ffi::SQLITE_OK => Ok(()),
        rc => Err(rusqlite::Error::SqliteFailure(ffi::Error::new(rc), None)),
    }
}

/// A replaced date function's user data: its row in `DATES` and the connection that runs
/// SQLite's own.
struct Date {
    index: usize,
    builtins: Arc<Mutex<Builtins>>,
}

/// A connection without the replacements, and a statement per date function and argument count
/// that calls SQLite's own (`SELECT date(?, ?)`).
struct Builtins {
    conn: Connection,
    stmts: HashMap<(usize, usize), *mut ffi::sqlite3_stmt>,
}

// SAFETY: the statements belong to `conn` and move with it; SQLite (built threadsafe) lets a
// connection and its statements be used from any thread, one at a time, which the `Mutex`
// around `Builtins` (and the `Db`'s around the connection calling it) ensures.
unsafe impl Send for Builtins {}

impl Drop for Builtins {
    fn drop(&mut self) {
        for &stmt in self.stmts.values() {
            // SAFETY: each statement was prepared on `conn`, still open, and is finalized once.
            unsafe { ffi::sqlite3_finalize(stmt) };
        }
    }
}

impl Builtins {
    /// Call `DATES[index]` with `args` and give its result, or its error, to `ctx`.
    unsafe fn call(&mut self, ctx: *mut ffi::sqlite3_context, index: usize, args: &[*mut ffi::sqlite3_value]) {
        // SAFETY: `conn` is open; `ctx` and `args` are a live call's; the statement is reset
        // before returning, after its result is copied.
        unsafe {
            let db = self.conn.handle();
            let fail = |rc: c_int| {
                ffi::sqlite3_result_error(ctx, ffi::sqlite3_errmsg(db), -1);
                ffi::sqlite3_result_error_code(ctx, rc);
            };
            let stmt = match self.stmts.get(&(index, args.len())) {
                Some(&stmt) => stmt,
                None => {
                    let name = DATES[index].0.to_str().expect("an ASCII name");
                    let sql = format!("SELECT {name}({})", vec!["?"; args.len()].join(","));
                    let sql = std::ffi::CString::new(sql).expect("no NUL in the SQL");
                    let mut stmt = std::ptr::null_mut();
                    let rc = ffi::sqlite3_prepare_v3(
                        db,
                        sql.as_ptr(),
                        -1,
                        ffi::SQLITE_PREPARE_PERSISTENT,
                        &mut stmt,
                        std::ptr::null_mut(),
                    );
                    if rc != ffi::SQLITE_OK || stmt.is_null() {
                        return fail(rc);
                    }
                    self.stmts.insert((index, args.len()), stmt);
                    stmt
                }
            };
            let mut rc = ffi::SQLITE_OK;
            for (i, &v) in args.iter().enumerate() {
                if rc == ffi::SQLITE_OK {
                    rc = ffi::sqlite3_bind_value(stmt, i as c_int + 1, v);
                }
            }
            if rc == ffi::SQLITE_OK {
                rc = ffi::sqlite3_step(stmt);
            }
            match rc {
                ffi::SQLITE_ROW => ffi::sqlite3_result_value(ctx, ffi::sqlite3_column_value(stmt, 0)),
                rc => fail(rc),
            }
            ffi::sqlite3_reset(stmt);
            ffi::sqlite3_clear_bindings(stmt);
        }
    }
}

unsafe extern "C" fn drop_date(p: *mut c_void) {
    // SAFETY: `p` is the `Box<Date>` `register_pure` gave SQLite, freed once.
    drop(unsafe { Box::from_raw(p.cast::<Date>()) });
}

/// `msg` as `ctx`'s error.
unsafe fn error(ctx: *mut ffi::sqlite3_context, msg: &str) {
    // SAFETY: `ctx` is a live call's; SQLite copies `msg`.
    unsafe { ffi::sqlite3_result_error(ctx, msg.as_ptr().cast(), msg.len() as c_int) };
}

/// The entry point of every refused function: its user data is its index in `IMPURE_FUNCTIONS`.
unsafe extern "C" fn refuse_call(ctx: *mut ffi::sqlite3_context, _: c_int, _: *mut *mut ffi::sqlite3_value) {
    // SAFETY: `ctx` is a live call's.
    unsafe { error(ctx, &impure(ffi::sqlite3_user_data(ctx).addr())) };
}

/// The entry point of every replaced date function.
unsafe extern "C" fn date_call(ctx: *mut ffi::sqlite3_context, argc: c_int, argv: *mut *mut ffi::sqlite3_value) {
    let call = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: SQLite passes the user data `register_pure` set and `argc` live arguments
        // (`argv` may be null when there are none).
        unsafe {
            let date = &*ffi::sqlite3_user_data(ctx).cast::<Date>();
            let args = match argc {
                0 => &[][..],
                n => std::slice::from_raw_parts(argv, n as usize),
            };
            match impure_date(DATES[date.index], args) {
                Some(why) => error(ctx, &why),
                None => date
                    .builtins
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .call(ctx, date.index, args),
            }
        }
    }));
    if call.is_err() {
        // SAFETY: `ctx` is this call's.
        unsafe { ffi::sqlite3_result_error(ctx, c"host date function failed".as_ptr(), -1) };
    }
}

/// Why a call of a date function with `args` would read the clock or the host's time zone.
unsafe fn impure_date((name, _, times): (&CStr, c_int, &[usize]), args: &[*mut ffi::sqlite3_value]) -> Option<String> {
    let name = name.to_str().expect("an ASCII name");
    for &i in times {
        let Some(&v) = args.get(i) else {
            return Some(clock(&format!("`{name}` without a time value")));
        };
        // SAFETY: `v` is a live argument.
        if let Some(w) = unsafe { word(v, &["now", "subsec", "subsecond"]) } {
            return Some(clock(&format!("`{name}('{w}')`")));
        }
    }
    for &v in &args[times[times.len() - 1] + 1..] {
        // SAFETY: as above.
        if let Some(w) = unsafe { word(v, &["localtime", "utc"]) } {
            return Some(format!(
                "`{name}(.., '{w}')` reads the host's time zone, which SQL may not: shift by a fixed offset instead (a modifier such as '+05:30', passed as a `?` parameter)"
            ));
        }
    }
    None
}

/// The one of `words` that `v` is, as SQLite's date functions compare it: not a number, and as
/// text up to its first NUL byte, ASCII case folded.
unsafe fn word(v: *mut ffi::sqlite3_value, words: &[&'static str]) -> Option<&'static str> {
    // SAFETY: `v` is a live argument.
    let t = unsafe { ffi::sqlite3_value_type(v) };
    if t == ffi::SQLITE_INTEGER || t == ffi::SQLITE_FLOAT {
        return None;
    }
    // SAFETY: as above.
    let s = unsafe { text(v) }?;
    let s = s.split(|&b| b == 0).next().unwrap_or(&[]);
    words.iter().copied().find(|w| w.as_bytes().eq_ignore_ascii_case(s))
}
