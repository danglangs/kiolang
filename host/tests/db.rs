//! H17: the `Db` capability (SQLite). Containment first: a program reaches nothing but the
//! granted database, cannot run code, and cannot hold the host's CPU or memory past the run's
//! limits.
use kio_host::db::{open_all, Db, DB_MB};
use kio_host::{Interp, Kio, Limits, Sources};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Shows results as text: `show` a count or error, `rows` a result set (`;` between rows, `,`
/// between columns, text quoted, blobs in hex). `ask` runs `query` on SQL that is not a literal,
/// so a write reaches the host's refusal (H37) past the checker's (L34).
const SHOW: &str = r#"
fn err(e: DbErr) -> Str {
  match e {
    DbErr::Invalid(m) => "invalid: " + m,
    DbErr::Denied => "denied",
    DbErr::Busy => "busy",
    DbErr::TooLarge => "too-large",
    DbErr::Constraint(m) => "constraint: " + m,
  }
}
fn show(r: Result<Int, DbErr>) -> Str { match r { Ok(n) => n.to_str(), Err(e) => err(e) } }
fn cell(v: SqlValue) -> Str {
  match v {
    SqlValue::Null => "null",
    SqlValue::Int(n) => n.to_str(),
    SqlValue::Float(x) => x.to_str(),
    SqlValue::Text(s) => "'" + s + "'",
    SqlValue::Blob(b) => "x" + b.to_hex(),
  }
}
fn rows(r: Result<List<List<SqlValue>>, DbErr>) -> Str {
  match r { Ok(rs) => rs.map(|row| row.map(cell).join(",")).join(";"), Err(e) => err(e) }
}
fn ask(db: Db, sql: Str) -> Result<List<List<SqlValue>>, DbErr> { db.query(sql, []) }
"#;

fn memory() -> Sources {
    Sources {
        dbs: vec![("db".into(), Arc::new(Db::memory(DB_MB).unwrap()))],
        ..Sources::default()
    }
}

/// Run `main` (plus `SHOW`) compiled with an in-memory `db` granted; `main`'s value.
fn run(main: &str, limits: Limits) -> String {
    let mut kio = Kio::new(limits).unwrap();
    kio.grant_sources(memory());
    kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap().value
}

/// `run` both ways, interpreted and compiled, which must agree.
fn both(main: &str) -> String {
    let mut interp = Interp::new(Limits::default()).unwrap();
    interp.grant_sources(memory());
    let interpreted = interp.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap().value;
    let compiled = run(main, Limits::default());
    assert_eq!(compiled, interpreted);
    compiled
}

/// `kio` with `args`: exit code, stdout, stderr.
fn kio(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
}

fn write(dir: &Path, name: &str, src: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, src).unwrap();
    p.to_str().unwrap().into()
}

#[test]
fn each_method_and_every_type_round_trips() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, i INTEGER, f REAL, s TEXT, b BLOB)", []));
      let b = show(db.exec("INSERT INTO t (i, f, s, b) VALUES (?, ?, ?, ?)",
        [SqlValue::Int(-9223372036854775807 - 1), SqlValue::Float(-0.5), SqlValue::Text("héllo \"q\""), SqlValue::Blob("\0\tÿ".to_bytes())]));
      let c = show(db.transaction(
        ["INSERT INTO t (i, f, s, b) VALUES (?, ?, ?, ?)", "INSERT INTO t (i) VALUES (?)", "UPDATE t SET f = f * 2 WHERE i IS NOT NULL"],
        [[SqlValue::Int(9223372036854775807), SqlValue::Float(0.25), SqlValue::Text(""), SqlValue::Blob("".to_bytes())], [SqlValue::Null], []]));
      let d = rows(db.query("SELECT i, f, s, b FROM t ORDER BY id", []));
      let e = rows(db.query("SELECT ?, ?, typeof(?), ?", [SqlValue::Int(3), SqlValue::Text("x"), SqlValue::Float(0.0 / 0.0), SqlValue::Null]));
      let f = rows(db.query("SELECT count(*) FROM t WHERE s = ?", [SqlValue::Text("héllo \"q\"")]));
      let g = show(db.exec("DELETE FROM t WHERE i IS NULL", []));
      let h = rows(db.query("SELECT 1 WHERE 0", []));
      a + " " + b + " " + c + " | " + d + " | " + e + " | " + f + " " + g + " [" + h + "]"
    }"#;
    assert_eq!(
        both(main),
        "0 1 4 | -9223372036854775808,-1,'héllo \"q\"',x0009c3bf;9223372036854775807,0.5,'',x;null,null,null,null | 3,'x','null',null | 1 1 []"
    );
}

#[test]
fn errors_teach_and_agree_both_ways() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT UNIQUE NOT NULL)", []));
      let b = show(db.exec("INSERT INTO t (n) VALUES (?)", [SqlValue::Text("a")]));
      let dup = show(db.exec("INSERT INTO t (n) VALUES (?)", [SqlValue::Text("a")]));
      let null = show(db.exec("INSERT INTO t (n) VALUES (NULL)", []));
      let syntax = rows(db.query("SELEC 1", []));
      let two = show(db.exec("INSERT INTO t (n) VALUES ('b'); INSERT INTO t (n) VALUES ('c')", []));
      let few = show(db.exec("DELETE FROM t WHERE n = ? AND n = ?", [SqlValue::Text("d")]));
      let many = show(db.exec("DELETE FROM t WHERE n = ?", [SqlValue::Text("d"), SqlValue::Text("e")]));
      let rows_in_exec = show(db.exec("SELECT n FROM t", []));
      let returning = show(db.exec("INSERT INTO t (n) VALUES ('r') RETURNING id", []));
      let blank = rows(db.query("  -- nothing", []));
      let nul = show(db.exec("SELECT 1 \0", []));
      let dqs = rows(db.query("SELECT \"not a string\"", []));
      let comment = rows(db.query("SELECT count(*) FROM t; -- a trailing comment is fine", []));
      a + " " + b + " [" + dup + "] [" + null + "] [" + syntax + "] [" + two + "] [" + few + "] [" + many + "] ["
        + rows_in_exec + "] [" + returning + "] [" + blank + "] [" + nul + "] [" + dqs + "] " + comment
    }"#;
    assert_eq!(
        both(main),
        "0 1 [constraint: UNIQUE constraint failed: t.n] [constraint: NOT NULL constraint failed: t.n] \
         [invalid: near \"SELEC\": syntax error at byte 0] [invalid: one statement per call] \
         [invalid: the statement takes 2 parameters, 1 were given] [invalid: the statement takes 1 parameters, 2 were given] \
         [invalid: the statement returns rows: run it with `exec_rows`] [invalid: the statement returns rows: run it with `exec_rows`] \
         [invalid: no statement] [invalid: the SQL holds a NUL byte] [invalid: no such column: \"not a string\" - should this be a string literal in single-quotes? at byte 7] 1"
    );
}

/// L31: a row's columns through `SqlValue`'s accessors, and `DbErr.to_str` on the host's own
/// errors, both ways.
#[test]
fn accessors_and_error_texts_on_real_rows() {
    let main = r#"fn main(db: Db) -> Str {
      let _made = db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT UNIQUE, f REAL, b BLOB)", []);
      let _one = db.exec("INSERT INTO t (n, f, b) VALUES ('a', 1.5, x'00ff')", []);
      let _two = db.exec("INSERT INTO t (n) VALUES (NULL)", []);
      let Ok(rs) = db.query("SELECT id, n, f, b FROM t ORDER BY id", []) else { return "no rows"; };
      let cells = rs.map(|r| r[0].as_int().unwrap_or(-1).to_str() + "," + r[1].as_str().unwrap_or("-") + ","
        + r[1].is_null().to_str() + "," + r[2].as_float().map(|x| x.to_str()).unwrap_or("-") + ","
        + r[3].as_bytes().map(|b| b.to_hex()).unwrap_or("-") + "," + r[0].as_str().unwrap_or("-")).join(";");
      let dup = match db.exec("INSERT INTO t (n) VALUES ('a')", []) { Ok(_) => "ok", Err(e) => e.to_str() };
      let bad = match db.query("SELEC 1", []) { Ok(_) => "ok", Err(e) => e.to_str() };
      let denied = match ask(db, "DELETE FROM t") { Ok(_) => "ok", Err(e) => e.to_str() };
      cells + " [" + dup + "] [" + bad + "] [" + denied + "]"
    }"#;
    assert_eq!(
        both(main),
        "1,a,false,1.5,00ff,-;2,-,true,-,-,- [constraint: UNIQUE constraint failed: t.n] \
         [invalid: near \"SELEC\": syntax error at byte 0] [denied]"
    );
}

/// Containment: every statement that could reach another file, change the connection, run code
/// or escape `transaction` is `denied`, and leaves nothing behind. The allowed read-only pragmas
/// still work.
#[test]
fn denied_statements_reach_nothing() {
    let t = tempfile::tempdir().unwrap();
    let other = t.path().join("other.db");
    let main = format!(
        r#"fn main(db: Db) -> Str {{
      let setup = show(db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT)", []));
      let denied = [
        db.exec("ATTACH DATABASE '{other}' AS o", []),
        db.exec("ATTACH DATABASE ':memory:' AS m", []),
        db.exec("ATTACH DATABASE 'file:{other}?mode=rwc' AS u", []),
        db.exec("DETACH DATABASE main", []),
        db.exec("VACUUM INTO '{other}'", []),
        db.exec("VACUUM", []),
        db.exec("PRAGMA journal_mode = DELETE", []),
        db.exec("PRAGMA temp_store_directory = '{dir}'", []),
        db.exec("PRAGMA temp_store = FILE", []),
        db.exec("PRAGMA writable_schema = ON", []),
        db.exec("PRAGMA foreign_keys = OFF", []),
        db.exec("PRAGMA schema_version = 9", []),
        db.exec("PRAGMA user_version = 9", []),
        db.exec("PRAGMA page_size = 1024", []),
        db.exec("PRAGMA data_version = 1", []),
        db.exec("BEGIN", []),
        db.exec("COMMIT", []),
        db.exec("ROLLBACK", []),
        db.exec("SAVEPOINT s", []),
      ];
      let defensive = show(db.exec("UPDATE sqlite_master SET sql = 'x'", []));
      let denied_queries = [
        db.query("SELECT load_extension('{other}')", []),
        db.query("SELECT load_extension('{other}', 'init')", []),
        db.query("SELECT fts3_tokenizer('simple')", []),
        db.query("PRAGMA journal_mode", []),
        db.query("PRAGMA database_list", []),
        db.query("PRAGMA compile_options", []),
        db.query("SELECT * FROM pragma_database_list", []),
      ];
      let allowed = rows(db.query("PRAGMA table_info(t)", [])) + " | " + rows(db.query("PRAGMA foreign_keys", []))
        + " | " + rows(db.query("SELECT name FROM pragma_table_info('t')", [])) + " | " + rows(db.query("PRAGMA index_list(t)", []))
        + " | " + rows(db.query("PRAGMA page_size", []));
      // FTS5 and R*Tree run their own PRAGMA reads through the authorizer; creating one reports
      // the row its module wrote to a shadow table.
      let vtabs = show(db.exec("CREATE VIRTUAL TABLE f USING fts5(body)", [])) + show(db.exec("INSERT INTO f VALUES ('hello world')", []))
        + rows(db.query("SELECT rowid FROM f WHERE f MATCH 'hello'", [])) + show(db.exec("CREATE VIRTUAL TABLE r USING rtree(id, x0, x1)", []))
        + show(db.exec("INSERT INTO r VALUES (1, 0.0, 1.0)", [])) + rows(db.query("SELECT id FROM r WHERE x0 < 0.5", []));
      setup + " " + denied.map(show).join(",") + " " + denied_queries.map(rows).join(",") + " [" + defensive + "] " + allowed + " " + vtabs
    }}"#,
        other = other.display(),
        dir = t.path().display()
    );
    let out = both(&main);
    let denied = ["denied"; 19].join(",");
    let denied_queries = ["denied"; 7].join(",");
    assert_eq!(
        out,
        format!(
            "0 {denied} {denied_queries} [invalid: table sqlite_master may not be modified] 0,'id','INTEGER',0,null,1;1,'n','TEXT',0,null,0 | 1 | 'id';'n' |  | 4096 111111"
        )
    );
    assert!(!other.exists(), "VACUUM INTO or ATTACH created a file");
    assert_eq!(
        std::fs::read_dir(t.path()).unwrap().count(),
        0,
        "a statement left a file"
    );
}

/// A `:memory:` grant has no file; a file grant writes only its own file and SQLite's `-wal`
/// and `-shm` beside it, and a temp table lives in memory.
#[test]
fn a_file_grant_touches_only_its_own_files() {
    let t = tempfile::tempdir().unwrap();
    let db = t.path().join("a.db");
    let main = write(
        t.path(),
        "m.kio",
        r#"fn main(db: Db) -> Result<Int, DbErr> {
      db.exec("CREATE TABLE IF NOT EXISTS t (n INTEGER)", [])?;
      db.exec("CREATE TEMP TABLE tmp AS SELECT 1 AS x", [])?;
      db.exec("INSERT INTO t SELECT x FROM tmp", [])
    }"#,
    );
    let (code, out, err) = kio(&["run", &main, "--db", &format!("db={}", db.display())]);
    assert_eq!((code, out.as_str()), (0, "Ok(1)\n"), "{err}");
    let mut names: Vec<String> = std::fs::read_dir(t.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    // The WAL is checkpointed and removed when the last connection closes.
    assert_eq!(names, ["a.db", "m.kio"]);
}

#[test]
fn a_transaction_that_fails_partway_rolls_back() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT UNIQUE)", []));
      let b = show(db.transaction(
        ["INSERT INTO t (n) VALUES (?)", "INSERT INTO t (n) VALUES (?)", "INSERT INTO t (n) VALUES (?)"],
        [[SqlValue::Text("a")], [SqlValue::Text("b")], [SqlValue::Text("a")]]));
      let after_failure = rows(db.query("SELECT count(*) FROM t", []));
      let c = show(db.transaction(["INSERT INTO t (n) VALUES (?)", "SELECT 1"], [[SqlValue::Text("c")], []]));
      let d = show(db.transaction(["INSERT INTO t (n) VALUES (?)"], [[SqlValue::Text("c")], []]));
      let e = show(db.transaction([], []));
      let f = show(db.transaction(["INSERT INTO t (n) VALUES (?)", "DELETE FROM t"], [[SqlValue::Text("z")], []]));
      let again = show(db.exec("INSERT INTO t (n) VALUES (?)", [SqlValue::Text("d")]));
      a + " [" + b + "] " + after_failure + " [" + c + "] [" + d + "] " + e + " " + f + " " + again + " " + rows(db.query("SELECT count(*) FROM t", []))
    }"#;
    assert_eq!(
        both(main),
        "0 [constraint: UNIQUE constraint failed: t.n] 0 [invalid: the statement returns rows: run it with `transaction_rows`] \
         [invalid: 1 statements but 2 parameter lists: give each statement its own list] 0 2 1 1"
    );
}

/// H37: rows from a write through `exec_rows` and `transaction_rows`, both ways: `RETURNING`
/// on an insert, update and delete; a statement with no rows gives none; only the last statement
/// of `transaction_rows` may return rows, and a failing one applies nothing.
#[test]
fn rows_from_a_write() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT UNIQUE)", []));
      let b = rows(db.exec_rows("INSERT INTO t (n) VALUES (?), (?) RETURNING id, n", [SqlValue::Text("a"), SqlValue::Text("b")]));
      let c = rows(db.exec_rows("UPDATE t SET n = upper(n) WHERE id = ? RETURNING n", [SqlValue::Int(1)]));
      let d = rows(db.exec_rows("DELETE FROM t WHERE id = 2 RETURNING id", []));
      let e = rows(db.exec_rows("SELECT count(*) FROM t", []));
      let f = rows(db.exec_rows("INSERT INTO t (n) VALUES ('c')", []));
      let g = rows(db.transaction_rows(["INSERT INTO t (n) VALUES (?)", "INSERT INTO t (n) VALUES (?) RETURNING id, n"], [[SqlValue::Text("d")], [SqlValue::Text("e")]]));
      let h = rows(db.transaction_rows(["INSERT INTO t (n) VALUES (?) RETURNING id", "INSERT INTO t (n) VALUES (?)"], [[SqlValue::Text("f")], [SqlValue::Text("g")]]));
      let i = rows(db.transaction_rows(["INSERT INTO t (n) VALUES (?)", "INSERT INTO t (n) VALUES (?) RETURNING id"], [[SqlValue::Text("h")], [SqlValue::Text("A")]]));
      let j = rows(db.transaction_rows(["INSERT INTO t (n) VALUES (?)", "SELECT count(*) FROM t"], [[SqlValue::Text("i")], []]));
      let k = rows(db.transaction_rows([], []));
      let dup = rows(db.exec_rows("INSERT INTO t (n) VALUES ('A') RETURNING id", []));
      a + " [" + b + "] [" + c + "] [" + d + "] [" + e + "] [" + f + "] [" + g + "] [" + h + "] [" + i + "] [" + j + "] [" + k + "] [" + dup + "] "
        + rows(db.query("SELECT n FROM t ORDER BY id", []))
    }"#;
    assert_eq!(
        both(main),
        "0 [1,'a';2,'b'] ['A'] [2] [1] [] [4,'e'] [invalid: the statement returns rows: only the last statement of `transaction_rows` may] \
         [constraint: UNIQUE constraint failed: t.n] [5] [] [constraint: UNIQUE constraint failed: t.n] 'A';'c';'d';'e';'i'"
    );
}

/// H37: `query` runs only what SQLite reports read-only. A write is `denied` and changes nothing,
/// on a writable database too; reads of every shape still run; the audit line says what to use.
#[test]
fn query_refuses_writes() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (n TEXT)", []));
      let b = show(db.exec("INSERT INTO t VALUES ('v1')", []));
      let w = [rows(ask(db, "INSERT INTO t VALUES ('v2')")), rows(ask(db, "INSERT INTO t VALUES ('v2') RETURNING n")),
        rows(ask(db, "UPDATE t SET n = 'x'")), rows(ask(db, "DELETE FROM t")), rows(ask(db, "CREATE TABLE u (x)")),
        rows(ask(db, "WITH c AS (SELECT 1) INSERT INTO t SELECT * FROM c")), rows(ask(db, "DROP TABLE t")),
        rows(db.query("ATTACH 'x' AS x", [])), rows(db.query("SAVEPOINT s", [])), rows(db.query("PRAGMA journal_mode = DELETE", []))];
      let r = [rows(db.query("SELECT n FROM t", [])), rows(db.query("PRAGMA table_info(t)", [])),
        rows(db.query("WITH c(x) AS (SELECT 2) SELECT x FROM c", [])), rows(db.query("SELECT count(*) FROM pragma_table_info('t')", []))];
      a + " " + b + " [" + w.join("|") + "] [" + r.join("|") + "]"
    }"#;
    assert_eq!(
        both(main),
        "0 1 [denied|denied|denied|denied|denied|denied|denied|denied|denied|denied] ['v1'|0,'n','TEXT',0,null,0|2|1]"
    );
    let log = Log(Arc::default());
    let mut kio = Kio::new(Limits::default()).unwrap();
    kio.audit(Log(log.0.clone()), vec![]);
    kio.grant_sources(memory());
    kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap();
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains(
            r#""method":"query","arg":"INSERT INTO t VALUES ('v2')","bytes":0,"result":"denied","params":0,"hint":"`query` only reads: use `exec` or `exec_rows`""#
        ),
        "{text}"
    );
    // The hint is for a write the read-only check refused, not for the authorizer's denials
    // (ATTACH, SAVEPOINT, a PRAGMA write), which `exec` refuses too.
    assert_eq!(text.matches(r#""hint":"#).count(), 7, "{text}");
    assert_eq!(text.matches(r#""result":"denied""#).count(), 10, "{text}");
    for sql in ["ATTACH 'x' AS x", "SAVEPOINT s", "PRAGMA journal_mode = DELETE"] {
        let line = text.lines().find(|l| l.contains(&format!(r#""arg":"{sql}""#))).unwrap();
        assert!(
            line.contains(r#""result":"denied""#) && !line.contains("hint"),
            "{line}"
        );
    }
}

/// H37: `exec_rows`' rows are capped as `query`'s (10,000 rows, 8 MB), and a write whose rows
/// pass the cap is not applied, since the cap stops the statement partway through its rows.
#[test]
fn exec_rows_limits_apply_and_roll_back() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (x)", []));
      let many = rows(db.exec_rows("INSERT INTO t SELECT x FROM (WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 10001) SELECT x FROM c) RETURNING x", []));
      let big = rows(db.exec_rows("INSERT INTO t VALUES (zeroblob(4194304)), (zeroblob(4194304)), (zeroblob(1)) RETURNING x", []));
      let fits = match db.exec_rows("INSERT INTO t SELECT x FROM (WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 10000) SELECT x FROM c) RETURNING x", []) {
        Ok(rs) => rs.len().to_str(), Err(e) => err(e) };
      a + " [" + many + "] [" + big + "] " + fits + " " + rows(db.query("SELECT count(*) FROM t", []))
    }"#;
    assert_eq!(both(main), "0 [too-large] [too-large] 10000 10000");
}

/// The result limits (10,000 rows, 8 MB), SQLite's lowered limits (8 MB values, 1 MB of SQL,
/// 4,096 parameters, no attached databases) and the statement cap of a transaction.
#[test]
fn limits_are_too_large() {
    let main = r#"fn main(db: Db) -> Str {
      let count = |r: Result<List<List<SqlValue>>, DbErr>| match r { Ok(rs) => rs.len().to_str(), Err(e) => err(e) };
      let at = count(db.query("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 10000) SELECT x FROM c", []));
      let over = count(db.query("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 10001) SELECT x FROM c", []));
      let two = count(db.query("SELECT zeroblob(4194304) UNION ALL SELECT zeroblob(4194304)", []));
      let three = count(db.query("SELECT zeroblob(4194304) UNION ALL SELECT zeroblob(4194304) UNION ALL SELECT zeroblob(1)", []));
      let value = count(db.query("SELECT zeroblob(8388609)", []));
      let mut sql = "SELECT 1 -- ";
      for i in 0..20 { sql = sql + sql; }
      let long = count(db.query(sql, []));
      let mut qs: List<Str> = [];
      let mut ps: List<SqlValue> = [];
      for i in 0..4097 { qs.push("?"); ps.push(SqlValue::Int(i)); }
      let params = count(db.query("SELECT 1 WHERE 1 IN (" + qs.join(", ") + ")", ps));
      qs.pop();
      ps.pop();
      let fits = count(db.query("SELECT 1 WHERE 1 IN (" + qs.join(", ") + ")", ps));
      let mut stmts: List<Str> = [];
      let mut lists: List<List<SqlValue>> = [];
      for i in 0..1001 { stmts.push("SELECT 1 WHERE 0"); lists.push([]); }
      let many = show(db.transaction(stmts, lists));
      at + " " + over + " " + two + " " + three + " " + value + " " + long + " [" + params + "] " + fits + " " + many
    }"#;
    let limits = Limits {
        io: 1 << 30,
        ..Limits::default()
    };
    assert_eq!(
        run(main, limits),
        "10000 too-large 2 too-large too-large too-large [invalid: too many SQL variables at byte 12309] 1 too-large"
    );
}

/// SQLite runs on the host, outside fuel: a statement still running at the run's deadline is
/// interrupted and the run stops as a timeout, promptly.
#[test]
fn a_long_query_is_stopped_at_the_deadline() {
    let main = r#"fn main(db: Db) -> Str {
      rows(db.query("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 4000000000) SELECT count(*) FROM c", []))
    }"#;
    let limits = Limits {
        timeout_secs: 1,
        ..Limits::default()
    };
    let mut kio = Kio::new(limits).unwrap();
    kio.grant_sources(memory());
    let start = Instant::now();
    let e = kio.run(&format!("{SHOW}{main}"), vec![]).unwrap_err();
    assert_eq!(
        kio.explain(&e).unwrap(),
        "timed out after 1 s (raise it with --timeout)"
    );
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
}

/// SQLite's memory is capped (its temp store lives there): a statement that would need more
/// fails as `too-large` instead of growing the host. Run in a child process, since the cap is
/// per process and a failed allocation could reach other tests' statements.
#[test]
fn a_runaway_temp_table_is_too_large() {
    let t = tempfile::tempdir().unwrap();
    let main = write(
        t.path(),
        "m.kio",
        &format!(
            "{SHOW}fn main(db: Db) -> Str {{
      let big = show(db.exec(\"CREATE TEMP TABLE big AS WITH RECURSIVE c(x) AS (SELECT zeroblob(1000000) UNION ALL SELECT x FROM c LIMIT 400) SELECT x FROM c\", []));
      big + \" \" + rows(db.query(\"SELECT 1\", []))
    }}"
        ),
    );
    let (code, out, err) = kio(&["run", &main, "--db", "db=:memory:"]);
    assert_eq!((code, out.as_str()), (0, "too-large 1\n"), "{err}");
}

/// Under `--listen`, one connection per grant behind a mutex: concurrent requests each insert
/// one row and read the count; none is lost, and the file is in WAL mode while served.
#[test]
fn fifty_concurrent_requests_insert_fifty_rows() {
    let t = tempfile::tempdir().unwrap();
    let app = write(
        t.path(),
        "app.kio",
        r#"fn main(req: Incoming, res: Outgoing, db: Db) -> Result<(), WebErr> {
      let ok = db.exec("CREATE TABLE IF NOT EXISTS hits (id INTEGER PRIMARY KEY, who TEXT)", []);
      let n = match db.transaction(["INSERT INTO hits (who) VALUES (?)"], [[SqlValue::Text(req.target())]]) {
        Ok(n) => n, Err(e) => return res.send(500, [], [], "".to_bytes()) };
      match db.query("SELECT count(*) FROM hits", []) {
        Ok(rows) => match rows[0][0] { SqlValue::Int(c) => res.send(200, [], [], c.to_str().to_bytes()), _ => res.send(500, [], [], "".to_bytes()) },
        Err(e) => res.send(500, [], [], "".to_bytes()),
      }
    }"#,
    );
    let db = t.path().join("hits.db");
    let flag = format!("db={}", db.display());
    let server = listen(&app, &["--db", &flag]);
    let port = server.1;
    let threads: Vec<_> = (0..50)
        .map(|_| {
            std::thread::spawn(move || loop {
                // A request told 503 (all workers busy) never ran: retry it.
                match get(port) {
                    (200, body) => return body.parse::<u32>().unwrap(),
                    (status, _) => assert_eq!(status, 503),
                }
            })
        })
        .collect();
    let mut seen: Vec<u32> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    seen.sort();
    assert!(seen.iter().zip(1..).all(|(&c, i)| c >= i) && seen[49] == 50, "{seen:?}");
    assert!(db.with_extension("db-wal").exists(), "WAL mode while served");
    // Another process reads the same file meanwhile (SQLite's own locking; no kio lock).
    let count = write(
        t.path(),
        "count.kio",
        "fn main(db: Db) -> Result<List<List<SqlValue>>, DbErr> { db.query(\"SELECT count(*) FROM hits\", []) }",
    );
    let (code, out, err) = kio(&["run", &count, "--db", &format!("{}:ro", flag)]);
    assert_eq!((code, out.as_str()), (0, "Ok([[SqlValue::Int(50)]])\n"), "{err}");
    drop(server);
    assert_eq!(kio(&["run", &count, "--db", &flag]).1, "Ok([[SqlValue::Int(50)]])\n");
}

/// A statement runs until its own run's deadline, which may be far later than another run's. A
/// run waiting for the connection another run keeps that way gets `busy` after the 2 s timeout,
/// not a timeout of its own at its deadline, so one such request under `--listen` costs the
/// others `busy`, not their runs.
#[test]
fn busy_when_another_run_keeps_the_connection() {
    let db = Arc::new(Db::memory(DB_MB).unwrap());
    let sources = || Sources {
        dbs: vec![("db".into(), db.clone())],
        ..Sources::default()
    };
    let slow = {
        let sources = sources();
        std::thread::spawn(move || {
            let mut kio = Kio::new(Limits {
                timeout_secs: 5,
                ..Limits::default()
            })
            .unwrap();
            kio.grant_sources(sources);
            let main = r#"fn main(db: Db) -> Str {
              rows(db.query("SELECT instr(printf('%.8000000c','a'), printf('%.4000000c','a') || 'b')", []))
            }"#;
            let e = kio.run(&format!("{SHOW}{main}"), vec![]).unwrap_err();
            kio.explain(&e).unwrap()
        })
    };
    let mut kio = Kio::new(Limits {
        timeout_secs: 30,
        ..Limits::default()
    })
    .unwrap();
    let main = r#"fn main(db: Db) -> Str { rows(db.query("SELECT 1", [])) }"#;
    // Until the slow run has compiled and started its statement the connection is free and this
    // answers `1` (a fixed sleep lost that race on a loaded machine): ask again until it is held.
    let (out, waited) = loop {
        kio.grant_sources(sources());
        let start = Instant::now();
        let out = kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap().value;
        if out != "1" {
            break (out, start.elapsed());
        }
        assert!(!slow.is_finished(), "the slow statement never held the connection");
        std::thread::sleep(Duration::from_millis(50));
    };
    // "busy" itself shows the run gave up while the slow statement still held the connection (it
    // holds it 5 s); an upper bound on `waited` only measured the loaded runner (4.5 s on CI).
    assert_eq!(out, "busy");
    assert!(waited >= Duration::from_secs(2), "{waited:?}");
    assert_eq!(slow.join().unwrap(), "timed out after 5 s (raise it with --timeout)");
    // The connection is free again.
    kio.grant_sources(sources());
    assert_eq!(kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap().value, "1");
}

/// Another connection holding the write lock makes a write `busy` after the timeout, not a hang.
#[test]
fn busy_when_another_connection_holds_the_lock() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("b.db");
    let dbs = open_all(&[("db".into(), path.display().to_string())], DB_MB, &[]).unwrap();
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch("CREATE TABLE t (n); BEGIN IMMEDIATE; INSERT INTO t VALUES (1);")
        .unwrap();
    let mut kio = Kio::new(Limits::default()).unwrap();
    kio.grant_sources(Sources {
        dbs,
        ..Sources::default()
    });
    let main = r#"fn main(db: Db) -> Str { show(db.exec("INSERT INTO t VALUES (2)", [])) + " " + rows(db.query("SELECT count(*) FROM t", [])) }"#;
    let start = Instant::now();
    let out = kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap().value;
    // WAL: a reader is never blocked by the writer, and sees the committed state (no rows).
    assert_eq!(out, "busy 0");
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(2) && waited < Duration::from_secs(6),
        "{waited:?}"
    );
    other.execute_batch("COMMIT").unwrap();
}

struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Audit lines carry the SQL (cut at 256 characters), the parameter count, rows or rows changed
/// and bytes, never a parameter value.
#[test]
fn audit_lines_carry_sql_and_counts_never_values() {
    let main = r#"fn main(db: Db) -> Str {
      let a = show(db.exec("CREATE TABLE t (n TEXT)", []));
      let b = show(db.exec("INSERT INTO t VALUES (?)", [SqlValue::Text("secret-value")]));
      let c = rows(db.query("SELECT n FROM t WHERE n = ?", [SqlValue::Text("secret-value")]));
      let d = show(db.transaction(["INSERT INTO t VALUES (?)", "DELETE FROM t"], [[SqlValue::Text("secret-two")], []]));
      let mut long = "SELECT 1 -- ";
      for i in 0..8 { long = long + long; }
      let e = rows(db.query(long, []));
      let f = show(db.exec("ATTACH 'x' AS x", []));
      ""
    }"#;
    let log = Log(Arc::default());
    let mut kio = Kio::new(Limits::default()).unwrap();
    kio.audit(Log(log.0.clone()), vec![]);
    kio.grant_sources(memory());
    kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap();
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(!text.contains("secret"), "{text}");
    let lines: Vec<String> = text
        .lines()
        .map(|l| match l.find(r#","ms":"#) {
            Some(i) => format!("{}}}", &l[..i]),
            None => l.to_string(),
        })
        .collect();
    assert!(lines[0].contains(r#""grants":[{"name":"db","kind":"Db","target":":memory:"}]"#));
    let call = |seq: u32, method: &str, arg: &str, bytes: u32, result: &str, extra: &str| {
        format!(
            r#"{{"event":"call","seq":{seq},"cap":"db","kind":"Db","method":"{method}","arg":"{arg}","bytes":{bytes},"result":"{result}"{extra}}}"#
        )
    };
    assert_eq!(
        lines[1],
        call(
            1,
            "exec",
            "CREATE TABLE t (n TEXT)",
            0,
            "ok",
            r#","params":0,"changes":0"#
        )
    );
    assert_eq!(
        lines[2],
        call(
            2,
            "exec",
            "INSERT INTO t VALUES (?)",
            12,
            "ok",
            r#","params":1,"changes":1"#
        )
    );
    assert_eq!(
        lines[3],
        call(
            3,
            "query",
            "SELECT n FROM t WHERE n = ?",
            24,
            "ok",
            r#","params":1,"rows":1"#
        )
    );
    assert_eq!(
        lines[4],
        call(
            4,
            "transaction",
            "INSERT INTO t VALUES (?); DELETE FROM t",
            10,
            "ok",
            r#","statements":2,"params":1,"changes":3"#
        )
    );
    let cut = &"SELECT 1 -- ".repeat(256)[..256];
    assert_eq!(lines[5], call(5, "query", cut, 8, "ok", r#","params":0,"rows":1"#));
    assert_eq!(
        lines[6],
        call(6, "exec", "ATTACH 'x' AS x", 0, "denied", r#","params":0"#)
    );
    assert!(
        lines[7].starts_with(r#"{"event":"end","outcome":"ok","calls":6,"io":54,"#),
        "{}",
        lines[7]
    );
}

/// L28 6: a `too-large` audit line names the limit hit.
#[test]
fn too_large_names_the_limit_in_the_audit() {
    let main = r#"fn main(db: Db) -> Str {
      let count = |r: Result<List<List<SqlValue>>, DbErr>| match r { Ok(rs) => rs.len().to_str(), Err(e) => err(e) };
      let a = count(db.query("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 10001) SELECT x FROM c", []));
      let b = count(db.query("SELECT zeroblob(4194304) UNION ALL SELECT zeroblob(4194304) UNION ALL SELECT zeroblob(1)", []));
      let c = count(db.query("SELECT zeroblob(8388609)", []));
      let mut sql = "SELECT 1 -- ";
      for i in 0..20 { sql = sql + sql; }
      let d = count(db.query(sql, []));
      let mut stmts: List<Str> = [];
      let mut lists: List<List<SqlValue>> = [];
      for i in 0..1001 { stmts.push("SELECT 1 WHERE 0"); lists.push([]); }
      let e = show(db.transaction(stmts, lists));
      a + " " + b + " " + c + " " + d + " " + e
    }"#;
    let log = Log(Arc::default());
    let limits = Limits {
        io: 1 << 30,
        ..Limits::default()
    };
    let mut kio = Kio::new(limits).unwrap();
    kio.audit(Log(log.0.clone()), vec![]);
    kio.grant_sources(memory());
    let out = kio.run(&format!("{SHOW}{main}"), vec![]).unwrap().unwrap();
    assert_eq!(out.value, "too-large too-large too-large too-large too-large");
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let limits: Vec<&str> = text
        .lines()
        .filter_map(|l| l.split_once(r#""result":"too-large""#))
        .map(|(_, rest)| rest.split(',').find(|f| f.starts_with(r#""limit":"#)).unwrap_or("none"))
        .collect();
    let want = [
        r#""limit":"rows""#,
        r#""limit":"bytes""#,
        r#""limit":"value""#,
        r#""limit":"sql""#,
        r#""limit":"statements""#,
    ];
    assert_eq!(limits, want, "{text}");
}

/// H46: a database in a directory that does not exist, or under a file, names it with a hint,
/// where SQLite says only `unable to open database file`; nothing is created.
#[test]
fn missing_directory_is_named() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "d.kio", "fn main(db: Db) -> Int { 1 }");
    let missing = t.path().join("nope");
    let (code, _, err) = kio(&["run", &prog, "--db", &format!("db={}/x.db", missing.display())]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        format!(
            "kio: --db db={m}/x.db: {m}/x.db: the directory {m} does not exist\n  hint: create it first (`mkdir -p {m}`)\n",
            m = missing.display()
        )
    );
    assert!(!missing.exists());
    let file = t.path().join("f");
    std::fs::write(&file, "").unwrap();
    let (code, _, err) = kio(&["run", &prog, "--db", &format!("db={}/x.db", file.display())]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with(&format!(
            "{} is not a directory\n  hint: name a database inside a directory\n",
            file.display()
        )),
        "{err}"
    );
}

/// Each refusal of a read-only grant at startup, exit 2 with a hint, as `--kv`'s (H12); and a
/// `query` that writes a read-only database is `denied` at the call.
#[test]
fn read_only_grant_refusals() {
    let t = tempfile::tempdir().unwrap();
    let db = t.path().join("r.db");
    let ro = format!("db={}:ro", db.display());
    let rw = format!("db={}", db.display());
    let reader = write(
        t.path(),
        "read.kio",
        &format!("{SHOW}fn main(db: Db) -> Str {{ rows(db.query(\"SELECT n FROM t\", [])) }}"),
    );
    // Missing: nothing to read yet, and nothing is created.
    let (code, _, err) = kio(&["run", &reader, "--db", &ro]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        format!(
            "kio: --db {ro}: {} does not exist\n  hint: a read-only database is written by another kio: run it once first, or drop `:ro`\n",
            db.display()
        )
    );
    assert!(!db.exists());
    // A program that can write it, before anything is opened: through a helper too.
    for (method, call) in [
        ("exec", r#"db.exec("DELETE FROM t", [])"#),
        ("transaction", r#"db.transaction(["DELETE FROM t"], [[]])"#),
        ("exec_rows", r#"db.exec_rows("DELETE FROM t RETURNING n", [])"#),
        (
            "transaction_rows",
            r#"db.transaction_rows(["DELETE FROM t RETURNING n"], [[]])"#,
        ),
        ("exec", r#"helper(db)"#),
    ] {
        let src = format!(
            "fn helper(d: Db) -> Result<Int, DbErr> {{ d.exec(\"DELETE FROM t\", []) }}\nfn main(db: Db) -> Str {{ let r = {call}; \"\" }}"
        );
        let prog = write(t.path(), "w.kio", &src);
        let (code, _, err) = kio(&["run", &prog, "--db", &ro]);
        assert_eq!(
            (code, err.as_str()),
            (
                2,
                format!("kio: `db` is granted read-only but `main` can call `db {method}`\n  hint: drop `:ro` or remove the writes\n").as_str()
            )
        );
    }
    let (code, _, err) = kio(&["run", &reader, "--db", "db=:memory::ro"]);
    assert_eq!(
        (code, err.as_str()),
        (
            2,
            "kio: --db db=:memory::ro: an in-memory database is never read-only\n  hint: drop `:ro`; only this process can write it\n"
        )
    );
    // Written once, read-only reads it; a `query` that writes is denied and changes nothing.
    let writer = write(
        t.path(),
        "write.kio",
        r#"fn main(db: Db) -> Result<Int, DbErr> {
      db.exec("CREATE TABLE t (n TEXT)", [])?;
      db.exec("INSERT INTO t VALUES ('v1')", [])
    }"#,
    );
    assert_eq!(kio(&["run", &writer, "--db", &rw]).1, "Ok(1)\n");
    assert_eq!(kio(&["run", &reader, "--db", &ro]).1, "'v1'\n");
    let sneaky = write(
        t.path(),
        "sneak.kio",
        &format!(
            "{SHOW}fn main(db: Db) -> Str {{
      rows(ask(db, \"INSERT INTO t VALUES ('v2') RETURNING n\")) + \" \" + rows(ask(db, \"DELETE FROM t RETURNING n\"))
        + \" \" + rows(ask(db, \"CREATE TABLE u (x)\")) + \" \" + rows(db.query(\"SELECT n FROM t\", []))
    }}"
        ),
    );
    assert_eq!(kio(&["run", &sneaky, "--db", &ro]).1, "denied denied denied 'v1'\n");
    // A symlink to it is refused.
    let link = t.path().join("link.db");
    std::os::unix::fs::symlink(&db, &link).unwrap();
    let (code, _, err) = kio(&["run", &reader, "--db", &format!("db={}:ro", link.display())]);
    assert_eq!(code, 2);
    assert!(
        err.contains("is a symbolic link\n  hint: grant the file it points to"),
        "{err}"
    );
}

/// A write that reaches a read-only database through the library (no startup check there) stops
/// the run and is audited `stopped:read-only`; the file is unchanged.
#[test]
fn a_write_to_a_read_only_db_stops_the_run() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("r.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE t (n); INSERT INTO t VALUES (1);")
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    for (method, call) in [
        ("exec", r#"db.exec("DELETE FROM t", [])"#),
        ("transaction", r#"db.transaction(["DELETE FROM t"], [[]])"#),
    ] {
        let dbs = open_all(&[("db".into(), format!("{}:ro", path.display()))], DB_MB, &[]).unwrap();
        let log = Log(Arc::default());
        let mut kio = Kio::new(Limits::default()).unwrap();
        kio.audit(Log(log.0.clone()), vec![]);
        kio.grant_sources(Sources {
            dbs,
            ..Sources::default()
        });
        let main = format!("fn main(db: Db) -> Str {{ let r = {call}; \"done\" }}");
        let e = kio.run(&main, vec![]).unwrap_err();
        assert_eq!(
            kio.explain(&e).unwrap(),
            format!("db: `db` is granted read-only, so `db {method}` stops the run")
        );
        let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].contains(&format!(r#""kind":"Db","target":"{}:ro""#, path.display())),
            "{text}"
        );
        assert!(
            lines[1].contains(&format!(
                r#""method":"{method}","arg":"DELETE FROM t","bytes":0,"result":"stopped:read-only""#
            )),
            "{text}"
        );
        assert!(lines[2].starts_with(r#"{"event":"end","outcome":"error""#), "{text}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// The path rules of a `Kv` file apply: not inside a granted `--dir`, not a `--kv`
/// store's file, not the audit log's, each name once, each file once; and the grant hint.
#[test]
fn path_rules_and_grant_errors() {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let prog = write(
        t.path(),
        "p.kio",
        "fn main(d: Dir, db: Db) -> Result<Int, DbErr> { db.exec(\"CREATE TABLE IF NOT EXISTS t (n)\", []) }",
    );
    let dir = format!("d={}", data.display());
    let inside = format!("db={}", data.join("a.db").display());
    let (code, _, err) = kio(&["run", &prog, "--dir", &dir, "--db", &inside]);
    assert_eq!(
        (code, err.as_str()),
        (
            2,
            "kio: `--db db` is inside `--dir d`\n  hint: keep stores outside granted directories\n"
        )
    );
    let outside = format!("db={}", t.path().join("a.db").display());
    let (code, _, err) = kio(&["run", &prog, "--dir", &dir, "--db", &outside, "--db", &outside]);
    assert_eq!(code, 2);
    assert!(err.contains("`db` is granted twice"), "{err}");
    let (code, _, err) = kio(&["run", &prog, "--dir", &dir]);
    assert_eq!(code, 1);
    assert!(
        err.contains("no grant for `db: Db`\n  hint: grant it: `--db db=path` (a SQLite file), `--db db=path:ro` or `--db db=:memory:`"),
        "{err}"
    );
    let (code, _, err) = kio(&["run", &prog, "--dir", &dir, "--db", "db"]);
    assert_eq!(
        (code, err.as_str()),
        (2, "kio: --db db: expected name=path, name=path:ro or name=:memory:\n")
    );
    // Same file as a store, as the audit log (also through SQLite's `-wal`), or as another database.
    let both = write(
        t.path(),
        "both.kio",
        "fn main(store: Kv, db: Db) -> Result<Int, DbErr> { db.exec(\"SELECT 1 WHERE 0\", []) }",
    );
    let shared = t.path().join("shared.file");
    let (code, _, err) = kio(&[
        "run",
        &both,
        "--kv",
        &format!("store={}", shared.display()),
        "--db",
        &format!("db={}", shared.display()),
    ]);
    assert_eq!(
        (code, err.as_str()),
        (
            2,
            "kio: `--db db` is the same file as `--kv store`\n  hint: give each its own file\n"
        )
    );
    let (code, _, err) = kio(&[
        "run",
        &prog,
        "--dir",
        &dir,
        "--db",
        &outside,
        "--audit",
        &format!("{}-wal", t.path().join("a.db").display()),
    ]);
    assert_eq!(code, 2);
    assert!(
        err.starts_with(&format!(
            "kio: `--audit {}-wal` is the same file as `--db db`\n  hint: give the audit log its own file",
            t.path().join("a.db").display()
        )),
        "{err}"
    );
    let two = write(
        t.path(),
        "two.kio",
        "fn main(a: Db, b: Db) -> Result<Int, DbErr> { b.exec(\"SELECT 1 WHERE 0\", []) }",
    );
    let (code, _, err) = kio(&[
        "run",
        &two,
        "--db",
        &format!("a={}", t.path().join("x.db").display()),
        "--db",
        &format!("b={}", t.path().join("x.db").display()),
    ]);
    assert_eq!(code, 2);
    assert!(err.contains("the same file as --db a"), "{err}");
    // A good run, and a `:memory:` one.
    let (code, out, err) = kio(&["run", &prog, "--dir", &dir, "--db", &outside]);
    assert_eq!((code, out.as_str()), (0, "Ok(0)\n"), "{err}");
    assert_eq!(kio(&["run", &prog, "--dir", &dir, "--db", "db=:memory:"]).1, "Ok(0)\n");
}

/// A grant naming another grant's `-wal`, `-shm` or `-journal` (either way round) is refused:
/// SQLite would read the other database's log as this one's.
#[test]
fn a_grant_on_another_databases_wal_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let two = write(
        t.path(),
        "two.kio",
        "fn main(a: Db, b: Db) -> Result<Int, DbErr> { b.exec(\"CREATE TABLE IF NOT EXISTS t (n)\", []) }",
    );
    let x = t.path().join("x.db").display().to_string();
    for (a, b, shared) in [
        (x.clone(), format!("{x}-wal"), format!("{x}-wal")),
        (format!("{x}-shm"), x.clone(), format!("{x}-shm")),
        (x.clone(), format!("{x}-journal"), format!("{x}-journal")),
    ] {
        let (code, _, err) = kio(&["run", &two, "--db", &format!("a={a}"), "--db", &format!("b={b}")]);
        assert_eq!(
            (code, err),
            (
                2,
                format!("kio: `--db b` and `--db a` share the file {shared}\n  hint: a database's `-wal`, `-shm` and `-journal` (a store's `.tmp`) are its own: give each grant its own file\n")
            )
        );
    }
    assert!(!t.path().join("x.db").exists());
    let y = t.path().join("y.db").display().to_string();
    let (code, out, err) = kio(&["run", &two, "--db", &format!("a={x}"), "--db", &format!("b={y}")]);
    assert_eq!((code, out.as_str()), (0, "Ok(0)\n"), "{err}");
}

/// `--db-mb` caps the database (a host-set `max_page_count` the program cannot change): a write
/// past it is `too-large` and changes nothing, a transaction included; the file stays usable.
#[test]
fn db_mb_caps_the_database() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(
        t.path(),
        "p.kio",
        &format!(
            "{SHOW}fn main(db: Db) -> Str {{
      let made = show(db.exec(\"CREATE TABLE IF NOT EXISTS t (b BLOB)\", []));
      let mut out: List<Str> = [];
      for i in 0..12 {{ out.push(show(db.exec(\"INSERT INTO t VALUES (zeroblob(100000))\", []))); }}
      let before = rows(db.query(\"SELECT count(*) FROM t\", []));
      let tx = show(db.transaction([\"DELETE FROM t\", \"INSERT INTO t VALUES (zeroblob(2000000))\"], [[], []]));
      let after = rows(db.query(\"SELECT count(*) FROM t\", []));
      let set = show(db.exec(\"PRAGMA max_page_count = 100000\", []));
      let read = rows(db.query(\"PRAGMA max_page_count\", []));
      let freed = show(db.exec(\"DELETE FROM t WHERE rowid > 2\", []));
      let again = show(db.exec(\"INSERT INTO t VALUES (zeroblob(100000))\", []));
      made + \" [\" + out.join(\" \") + \"] \" + before + \" \" + tx + \" \" + after + \" \" + set + \" \" + read + \" \" + freed + \" \" + again
    }}"
        ),
    );
    let db = format!("db={}", t.path().join("a.db").display());
    let (code, out, err) = kio(&["run", &prog, "--db", &db, "--db-mb", "1"]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "0 [1 1 1 1 1 1 1 1 1 1 too-large too-large] 10 too-large 10 denied denied 8 1\n"
        ),
        "{err}"
    );
    // In memory too; and the default (64 MB) holds all twelve.
    let (_, out, _) = kio(&["run", &prog, "--db", "db=:memory:", "--db-mb", "1"]);
    assert!(out.starts_with("0 [1 1 1 1 1 1 1 1 1 1 too-large"), "{out}");
    let (_, out, _) = kio(&["run", &prog, "--db", "db=:memory:"]);
    assert!(out.starts_with("0 [1 1 1 1 1 1 1 1 1 1 1 1] 12 13 1 "), "{out}");
    let (code, _, err) = kio(&["run", &prog, "--db", &db, "--db-mb", "0"]);
    assert_eq!(
        (code, err.as_str()),
        (2, "kio: --db-mb 0: expected a positive integer\n")
    );
}

/// The host's `instr`, `replace`, `like` and `glob` check the run's deadline as they scan, so
/// one call over megabytes (a single VDBE step, which the progress handler never sees) stops
/// within 500 ms of it. Before H17b the `instr` below ran for hours.
#[test]
fn a_long_scan_is_stopped_at_the_deadline() {
    let big = "printf('%.8000000c','a')";
    for scan in [
        format!("instr({big}, printf('%.4000000c','a') || 'b')"),
        format!("replace({big}, printf('%.4000000c','a') || 'b', '')"),
        format!("{big} LIKE '%' || printf('%.1000c','a') || 'b'"),
        format!("{big} GLOB '*' || printf('%.1000c','a') || 'b'"),
    ] {
        let mut interp = Interp::new(Limits {
            timeout_secs: 1,
            ..Limits::default()
        })
        .unwrap();
        interp.grant_sources(memory());
        let main = format!("fn main(db: Db) -> Str {{ rows(db.query(\"SELECT {scan}\", [])) }}");
        let start = Instant::now();
        let e = interp.run(&format!("{SHOW}{main}"), vec![]).unwrap_err();
        let took = start.elapsed();
        assert_eq!(
            interp.explain(&e).unwrap(),
            "timed out after 1 s (raise it with --timeout)",
            "{scan}"
        );
        // 500 ms of slack for shared CI runners (1.126 s seen); the bug this guards ran for hours.
        assert!(took < Duration::from_millis(1500), "{scan}: {took:?}");
    }
}

/// Views may use the host's string functions under the fence (`trusted_schema` off): they are
/// registered innocuous, as SQLite's built-ins are.
#[test]
fn views_may_use_the_string_functions() {
    let main = r#"fn main(db: Db) -> Str {
      let v = show(db.exec("CREATE VIEW v AS SELECT 'abc' LIKE 'A%', 'a%c' LIKE 'a!%c' ESCAPE '!', 'abc' GLOB 'a*', instr('héllo', 'l'), replace('abc', 'b', 'xy')", []));
      v + " " + rows(db.query("SELECT * FROM v", []))
    }"#;
    assert_eq!(both(main), "0 1,1,1,3,'axyc'");
}

/// The host's string functions against SQLite's built-ins on a generated corpus (every
/// argument type, NULLs, blobs, invalid UTF-8, embedded NUL bytes, ASCII and non-ASCII case,
/// every wildcard and escape, REALs stored as integers, values past one 64 KB scan check): the same
/// result, type and bytes, or the same error, for every call.
#[test]
fn string_functions_match_sqlite_builtins() {
    use rusqlite::limits::Limit;
    use rusqlite::types::{Value, ValueRef};
    use rusqlite::Connection;

    // A corpus value: its type and bytes (text bytes need not be UTF-8).
    #[derive(Clone)]
    enum V {
        Null,
        Int(i64),
        Real(f64),
        Text(Vec<u8>),
        Blob(Vec<u8>),
    }
    let t = |s: &str| V::Text(s.as_bytes().to_vec());
    let mut values = vec![
        V::Null,
        V::Int(0),
        V::Int(1),
        V::Int(-1),
        V::Int(42),
        V::Int(12),
        V::Int(i64::MAX),
        V::Int(i64::MIN),
        V::Real(0.5),
        V::Real(-0.0),
        V::Real(1.5),
        V::Real(1e-7),
        V::Real(1e300),
        V::Real(3.0),
        V::Real(0.1),
        t(""),
        t("a"),
        t("A"),
        t("abc"),
        t("ABC"),
        t("aBc"),
        t("b"),
        t("%"),
        t("_"),
        t("a%"),
        t("%a"),
        t("_b_"),
        t("a_c"),
        t("%b%"),
        t("[a-c]"),
        t("[^a]"),
        t("[]]"),
        t("[]-]"),
        t("[a-]"),
        t("[é-ü]"),
        t("*"),
        t("?"),
        t("a*"),
        t("*c"),
        t("?b?"),
        t("*[b]*"),
        t("\\"),
        t("a\\%"),
        t("é"),
        t("É"),
        t("ü"),
        t("héllo"),
        t("HÉLLO"),
        t("日本語"),
        t("本"),
        t("😀"),
        t("a\0b"),
        t("\0"),
        t("1"),
        t("42"),
        t("0.5"),
        t("1.5"),
        t("e"),
        t(".0"),
        V::Text(vec![0xc3]),
        V::Text(vec![0x80, b'a']),
        V::Text(vec![0xed, 0xa0, 0x80]),
        V::Text(vec![0xc0, 0x80]),
        V::Text(vec![0xff, 0xfe]),
        V::Text(["x".repeat(70_000), "yz".into()].concat().into_bytes()),
        V::Text("é".repeat(40_000).into_bytes()),
        V::Blob(vec![]),
        V::Blob(vec![0]),
        V::Blob(b"a".to_vec()),
        V::Blob(b"abc".to_vec()),
        V::Blob("é".as_bytes().to_vec()),
        V::Blob(vec![0xff]),
        V::Blob(b"a\0b".to_vec()),
        V::Blob(b"abc".repeat(30_000)),
        t("a\\_c"),
        t("%\\_"),
        t("\\%%"),
        t("a%%c"),
        t("é_"),
        t("[!]a"),
    ];
    let fixed = values.len();
    // Random values over an alphabet of wildcards, case pairs, multi-byte and malformed UTF-8.
    let tokens: [&[u8]; 26] = [
        b"a",
        b"A",
        b"b",
        b"B",
        b"z",
        b"%",
        b"_",
        b"*",
        b"?",
        b"[",
        b"]",
        b"^",
        b"-",
        b"\\",
        b"!",
        b" ",
        "é".as_bytes(),
        "É".as_bytes(),
        "ß".as_bytes(),
        "日".as_bytes(),
        "😀".as_bytes(),
        b"\0",
        &[0xc3],
        &[0x80],
        &[0xed, 0xa0, 0x80],
        &[0xff],
    ];
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut rand = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..400 {
        let len = rand(8);
        let bytes: Vec<u8> = (0..len).flat_map(|_| tokens[rand(tokens.len())].to_vec()).collect();
        values.push(match rand(20) {
            0 => V::Null,
            1 => V::Int(rand(1000) as i64 - 500),
            2 => V::Real(rand(1000) as f64 / 8.0),
            3..=5 => V::Blob(bytes),
            _ => V::Text(bytes),
        });
    }
    // Two connections with the fence's limits: SQLite's functions, and the host's.
    let deadline = Arc::new(Mutex::new(Instant::now() + Duration::from_secs(3600)));
    let open = |host: bool| {
        let c = Connection::open_in_memory().unwrap();
        c.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1_000_000).unwrap();
        c.set_limit(Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 1_024).unwrap();
        c.execute_batch(
            "CREATE TABLE v (id INTEGER PRIMARY KEY, x);
             CREATE TABLE r (id INTEGER PRIMARY KEY, x REAL);
             INSERT INTO r VALUES (100000, 1e18), (100001, 5.0), (100002, -3.0), (100003, 123456789012.0);
             CREATE VIEW vals AS SELECT id, x FROM v UNION ALL SELECT id, x FROM r;",
        )
        .unwrap();
        let mut ins = c
            .prepare("INSERT INTO v VALUES (?1, CASE WHEN ?2 THEN CAST(?3 AS TEXT) ELSE ?3 END)")
            .unwrap();
        for (i, v) in values.iter().enumerate() {
            let (text, x) = match v.clone() {
                V::Null => (false, Value::Null),
                V::Int(n) => (false, Value::Integer(n)),
                V::Real(x) => (false, Value::Real(x)),
                V::Text(b) => (true, Value::Blob(b)),
                V::Blob(b) => (false, Value::Blob(b)),
            };
            ins.execute(rusqlite::params![i as i64, text, x]).unwrap();
        }
        drop(ins);
        if host {
            kio_host::db::register_scans(&c, &deadline).unwrap();
        }
        c
    };
    let (sqlite, host) = (open(false), open(true));
    // Each value's id, and REALs in a REAL column (stored as integers when whole).
    let ids: Vec<i64> = (0..values.len() as i64).chain(100_000..100_004).collect();
    let fixed_ids: Vec<i64> = (0..fixed as i64).chain(100_000..100_004).collect();
    let show = |c: &Connection, sql: &str, args: &[i64]| -> String {
        let mut stmt = c.prepare(sql).unwrap();
        let r = stmt.query_row(rusqlite::params_from_iter(args), |row| {
            Ok(match row.get_ref(0)? {
                ValueRef::Null => "null".to_string(),
                ValueRef::Integer(n) => format!("int {n}"),
                ValueRef::Real(x) => format!("real {x:?}"),
                ValueRef::Text(b) => format!("text {b:?}"),
                ValueRef::Blob(b) => format!("blob {b:?}"),
            })
        });
        r.unwrap_or_else(|e| format!("error {e}"))
    };
    let pick =
        |n: usize, rand: &mut dyn FnMut(usize) -> usize| -> Vec<i64> { (0..n).map(|_| ids[rand(ids.len())]).collect() };
    let mut cases: Vec<(&str, Vec<i64>)> = Vec::new();
    let two = [
        "SELECT instr(a.x, b.x) FROM vals a, vals b WHERE a.id = ?1 AND b.id = ?2",
        "SELECT like(a.x, b.x) FROM vals a, vals b WHERE a.id = ?1 AND b.id = ?2",
        "SELECT b.x GLOB a.x FROM vals a, vals b WHERE a.id = ?1 AND b.id = ?2",
    ];
    let three = [
        "SELECT replace(a.x, b.x, c.x) FROM vals a, vals b, vals c WHERE a.id = ?1 AND b.id = ?2 AND c.id = ?3",
        "SELECT b.x LIKE a.x ESCAPE c.x FROM vals a, vals b, vals c WHERE a.id = ?1 AND b.id = ?2 AND c.id = ?3",
    ];
    for sql in two {
        for &a in &fixed_ids {
            for &b in &fixed_ids {
                cases.push((sql, vec![a, b]));
            }
        }
        for _ in 0..20_000 {
            cases.push((sql, pick(2, &mut rand)));
        }
    }
    // Escapes (ids in `values`): one character ('a', '%', '_', '\', 'é', NUL), none, two, NULL,
    // numbers, blobs.
    let escapes = [16, 22, 23, 41, 43, 52, 15, 18, 0, 1, 2, 66, 67];
    for &a in &fixed_ids {
        for &b in &fixed_ids[..30] {
            cases.push((three[0], vec![a, b, fixed_ids[rand(fixed_ids.len())]]));
            for c in escapes {
                cases.push((three[1], vec![a, b, c]));
            }
        }
    }
    for sql in three {
        for _ in 0..15_000 {
            cases.push((sql, pick(3, &mut rand)));
        }
    }
    let mut matched = 0;
    for (sql, args) in &cases {
        let (want, got) = (show(&sqlite, sql, args), show(&host, sql, args));
        assert_eq!(got, want, "{sql} {args:?}");
        matched += (want == "int 1") as usize;
    }
    // The corpus exercises both outcomes, and SQLite's rendering of a REAL (1e18 reads as
    // "1.0e+18").
    assert!(
        cases.len() > 100_000 && matched > 3_000,
        "{} cases, {matched} matches",
        cases.len()
    );
    let real = "SELECT instr(x, '.0') FROM r WHERE id = ?1";
    assert_eq!(show(&host, real, &[100_000]), "int 2");
    assert_eq!(show(&sqlite, real, &[100_000]), "int 2");
    // Too large for SQLITE_LIMIT_LENGTH, and just under it.
    let sql = "SELECT length(replace(printf('%.*c', ?1, 'a') || 'b', 'a', 'aa'))";
    assert_eq!(show(&sqlite, sql, &[499_999]), "int 999999");
    assert_eq!(show(&sqlite, sql, &[500_000]), "error string or blob too big");
    for n in [499_999, 500_000] {
        assert_eq!(show(&host, sql, &[n]), show(&sqlite, sql, &[n]));
    }
    // The host's functions are the ones called: past the deadline they stop the statement.
    *deadline.lock().unwrap() = Instant::now();
    let scan = "SELECT instr(printf('%.200000c', 'a'), 'ab')";
    assert_eq!(show(&sqlite, scan, &[]), "int 0");
    assert_eq!(show(&host, scan, &[]), "error interrupted");
}

/// H49: no SQL reads the clock or randomness, whatever its spelling or wherever it sits (a
/// SELECT, a parameter, a DEFAULT, a CHECK, a trigger, a view, a generated column); each refusal
/// is `invalid`, names the call and the grant to use instead. Both ways.
#[test]
fn sql_cannot_read_the_clock_or_randomness() {
    let main = r#"fn main(db: Db) -> Str {
      let refused = [
        ask(db, "SELECT random()"), ask(db, "SELECT RANDOM()"), ask(db, "SELECT abs(Random()) % 6"), ask(db, "SELECT randomblob(16)"),
        ask(db, "SELECT 1 ORDER BY random()"), ask(db, "SELECT CURRENT_TIMESTAMP"), ask(db, "SELECT current_date"), ask(db, "SELECT Current_Time"),
        ask(db, "SELECT date('now')"), ask(db, "SELECT date('NOW')"), ask(db, "SELECT time('Now', '+1 hour')"), ask(db, "SELECT datetime()"),
        ask(db, "SELECT julianday('now')"), ask(db, "SELECT unixepoch()"), ask(db, "SELECT unixepoch('now', 'subsec')"),
        ask(db, "SELECT strftime('%s', 'now')"), ask(db, "SELECT strftime('%s')"), ask(db, "SELECT timediff('2026-01-01', 'now')"),
        ask(db, "SELECT timediff('now', '2026-01-01')"), ask(db, "SELECT datetime('subsec')"), ask(db, "SELECT datetime('SUBSECOND')"),
        ask(db, "SELECT date('now' || char(0) || 'later')"), ask(db, "SELECT date(x'6e6f77')"), ask(db, "SELECT date(n) FROM (SELECT 'now' AS n)"),
        db.query("SELECT date(?)", [SqlValue::Text("now")]), db.query("SELECT strftime('%s', ?)", [SqlValue::Blob("NOW".to_bytes())]),
        ask(db, "SELECT date('2026-01-01', 'localtime')"), ask(db, "SELECT datetime('2026-01-01', '+1 day', 'UTC')"),
      ];
      let placed = [
        show(db.exec("CREATE TABLE d (id INTEGER PRIMARY KEY, t TEXT DEFAULT CURRENT_TIMESTAMP)", [])),
        show(db.exec("CREATE TABLE r (id INTEGER PRIMARY KEY, t BLOB DEFAULT (randomblob(8)))", [])),
        show(db.exec("CREATE TABLE c (t TEXT CHECK (t < date('now')))", [])), show(db.exec("INSERT INTO c VALUES ('a')", [])),
        show(db.exec("CREATE TABLE g (a INT, b TEXT AS (datetime('now')))", [])), show(db.exec("INSERT INTO g (a) VALUES (1)", [])),
        show(db.exec("CREATE VIEW v AS SELECT datetime('now') AS n", [])), rows(db.query("SELECT * FROM v", [])),
        show(db.exec("CREATE VIEW w AS SELECT CURRENT_TIMESTAMP AS n", [])), rows(db.query("SELECT * FROM w", [])),
        show(db.exec("CREATE TABLE h (a TEXT)", [])),
        show(db.exec("CREATE TRIGGER tr AFTER INSERT ON g BEGIN INSERT INTO h VALUES (datetime('now')); END", [])),
        show(db.exec("CREATE TRIGGER ts AFTER INSERT ON h BEGIN SELECT random(); END", [])),
        show(db.exec("INSERT INTO h VALUES ('x')", [])),
        show(db.exec("CREATE TABLE e (a INT)", [])), show(db.exec("CREATE TABLE l (a TEXT)", [])),
        show(db.exec("CREATE TRIGGER te AFTER INSERT ON e BEGIN INSERT INTO l VALUES (date('NOW')); END", [])),
        show(db.exec("INSERT INTO e VALUES (1)", [])), rows(db.query("SELECT (SELECT count(*) FROM h) + (SELECT count(*) FROM l)", [])),
      ];
      refused.map(rows).join("\n") + "\n--\n" + placed.join("\n")
    }"#;
    let out = both(main);
    let rng = |f: &str| {
        format!("invalid: `{f}()` reads randomness, which SQL may not: draw it from an `Rng` grant (`--rng`) and pass it as a `?` parameter")
    };
    let clock = |what: &str| {
        format!("invalid: {what} reads the clock, which SQL may not: read the time from a `Clock` grant (`--clock`) and pass it as a `?` parameter")
    };
    let zone = |f: &str, m: &str| {
        format!("invalid: `{f}(.., '{m}')` reads the host's time zone, which SQL may not: shift by a fixed offset instead (a modifier such as '+05:30', passed as a `?` parameter)")
    };
    let want = [
        rng("random"),
        rng("random"),
        rng("random"),
        rng("randomblob"),
        rng("random"),
        clock("`CURRENT_TIMESTAMP`"),
        clock("`CURRENT_DATE`"),
        clock("`CURRENT_TIME`"),
        clock("`date('now')`"),
        clock("`date('now')`"),
        clock("`time('now')`"),
        clock("`datetime` without a time value"),
        clock("`julianday('now')`"),
        clock("`unixepoch` without a time value"),
        clock("`unixepoch('now')`"),
        clock("`strftime('now')`"),
        clock("`strftime` without a time value"),
        clock("`timediff('now')`"),
        clock("`timediff('now')`"),
        clock("`datetime('subsec')`"),
        clock("`datetime('subsecond')`"),
        clock("`date('now')`"),
        clock("`date('now')`"),
        clock("`date('now')`"),
        clock("`date('now')`"),
        clock("`strftime('now')`"),
        zone("date", "localtime"),
        zone("datetime", "utc"),
        "--".into(),
        clock("`CURRENT_TIMESTAMP`"),
        rng("randomblob"),
        "0".into(),
        clock("`date('now')`"),
        "0".into(),
        clock("`datetime('now')`"),
        "0".into(),
        clock("`datetime('now')`"),
        "0".into(),
        clock("`CURRENT_TIMESTAMP`"),
        "0".into(),
        "0".into(),
        "0".into(),
        rng("random"),
        "0".into(),
        "0".into(),
        "0".into(),
        clock("`date('now')`"),
        "0".into(),
    ];
    assert_eq!(out, want.join("\n"));
}

/// H49: date and time arithmetic on given values is SQLite's own, in the program's SQL and in a
/// schema's DEFAULT, CHECK, view and generated column.
#[test]
fn date_arithmetic_on_given_values_still_works() {
    let main = r#"fn main(db: Db) -> Str {
      let a = rows(db.query("SELECT date('2026-01-01', '+1 day'), time('12:00', '-90 minutes'), datetime(86400, 'unixepoch'),
        julianday('2000-01-01'), unixepoch('1970-01-02'), strftime('%Y-%j %H:%M:%f', '2026-03-04 05:06:07.5'),
        timediff('2026-03-01', '2026-01-01'), date('2026-02-31'), date('garbage'), date(NULL), date('2026-01-31', 'start of month', '+05:30'),
        unixepoch('2026-01-01 00:00:00.250', 'subsec'), date(?, ?)", [SqlValue::Text("2026-12-31"), SqlValue::Text("+1 day")]));
      let b = show(db.exec("CREATE TABLE t (d TEXT DEFAULT (date('2026-01-01', '+2 days')) CHECK (d >= date('2000-01-01')),
        y TEXT AS (strftime('%Y', d)))", []));
      let c = show(db.exec("CREATE VIEW v AS SELECT datetime(d, '+1 hour') AS h FROM t", []));
      let e = show(db.exec("INSERT INTO t DEFAULT VALUES", [])) + " " + show(db.exec("INSERT INTO t (d) VALUES ('1999-01-01')", []));
      a + " | " + b + " " + c + " " + e + " | " + rows(db.query("SELECT d, y, (SELECT h FROM v) FROM t", []))
    }"#;
    assert_eq!(
        both(main),
        "'2026-01-02','10:30:00','1970-01-02 00:00:00',2451544.5,86400,'2026-063 05:06:07.500',\
         '+0000-02-00 00:00:00.000','2026-03-03',null,null,'2026-01-01',1767225600.25,'2027-01-01' \
         | 0 0 1 constraint: CHECK constraint failed: d >= date('2000-01-01') | '2026-01-03','2026','2026-01-03 01:00:00'"
    );
}

/// H49: a database written before, by other software, whose schema reads the clock or
/// randomness (which no authorizer saw): its DEFAULT, CHECK, trigger and view are refused as
/// they run.
#[test]
fn a_schema_written_elsewhere_cannot_read_the_clock() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("old.db");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(
        "CREATE TABLE a (id INTEGER PRIMARY KEY, at TEXT DEFAULT CURRENT_TIMESTAMP);
         CREATE TABLE b (id INTEGER PRIMARY KEY, n BLOB DEFAULT (randomblob(8)));
         CREATE TABLE c (t TEXT CHECK (t < datetime('now')));
         CREATE TABLE d (x INT); CREATE TABLE log (at TEXT);
         CREATE TRIGGER dt AFTER INSERT ON d BEGIN INSERT INTO log VALUES (strftime('%s', 'now')); END;
         CREATE VIEW v AS SELECT julianday('now') AS j; CREATE VIEW w AS SELECT random() AS r;",
    )
    .unwrap();
    drop(c);
    let main = write(
        t.path(),
        "m.kio",
        &format!(
            r#"{SHOW}
    fn main(db: Db) -> Str {{
      [show(db.exec("INSERT INTO a (id) VALUES (1)", [])), show(db.exec("INSERT INTO b (id) VALUES (1)", [])),
        show(db.exec("INSERT INTO c VALUES ('x')", [])), show(db.exec("INSERT INTO d VALUES (1)", [])),
        rows(db.query("SELECT j FROM v", [])), rows(db.query("SELECT r FROM w", [])),
        rows(db.query("SELECT (SELECT count(*) FROM a) + (SELECT count(*) FROM b) + (SELECT count(*) FROM log)", []))].join("\n")
    }}"#
        ),
    );
    let (code, out, err) = kio(&["run", &main, "--db", &format!("db={}", path.display())]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 7, "{out}");
    for (line, what) in lines.iter().zip([
        "`CURRENT_TIMESTAMP`",
        "`randomblob()`",
        "`datetime('now')`",
        "`strftime('now')`",
        "`julianday('now')`",
        "`random()`",
    ]) {
        assert!(line.starts_with(&format!("invalid: {what} reads ")), "{line}");
    }
    assert_eq!(lines[6], "0");
}

/// H49: SQLite's PRNG, which picks a rowid past the largest and names colliding columns, starts
/// each statement from the grant's next fixed seed: the same values in every process, never the
/// OS's, and a fresh stream per statement, so 150 rows past the largest rowid all find one
/// (one stream for every statement found the same taken rowids and gave up after 100).
#[test]
fn sqlite_internal_randomness_is_the_same_on_every_run() {
    let t = tempfile::tempdir().unwrap();
    let main = write(
        t.path(),
        "m.kio",
        &format!(
            r#"{SHOW}
    fn main(db: Db) -> Str {{
      let _t = db.exec("CREATE TABLE r (id INTEGER PRIMARY KEY, n INT)", []);
      let _m = db.exec("INSERT INTO r VALUES (9223372036854775807, 0)", []);
      let _a = db.exec("INSERT INTO r (n) VALUES (1)", []);
      let _b = db.exec("INSERT INTO r (n) VALUES (2)", []);
      let mut i = 0;
      let mut more = 0;
      while i < 150 {{ if db.exec("INSERT INTO r (n) VALUES (3)", []).is_ok() {{ more += 1; }} i += 1; }}
      let _c = db.exec("CREATE TABLE cc AS SELECT 1 a, 1 a, 1 a, 1 a, 1 a, 1 a", []);
      rows(db.query("SELECT id FROM r WHERE n > 0 AND n < 3 ORDER BY n", [])) + " " + more.to_str() + " " + rows(db.query("SELECT group_concat(name) FROM pragma_table_info('cc')", []))
    }}"#
        ),
    );
    let runs: Vec<String> = (0..2)
        .map(|_| {
            let (code, out, err) = kio(&["run", &main, "--db", "db=:memory:"]);
            assert_eq!(code, 0, "{err}");
            out
        })
        .collect();
    assert_eq!(runs[0], runs[1]);
    // The fixed seed's values: two rowids SQLite drew, and a drawn column-name suffix.
    assert_eq!(
        runs[0],
        "2569678613100115202;1562425133818005813 150 'a,a:1,a:2,a:3,a:4,a:3745450547'\n"
    );
}

/// H49: the replaced date and time functions agree with SQLite's built-ins on every call that
/// reads neither the clock nor the time zone: the same result, type and bytes, or the same error.
#[test]
fn date_functions_match_sqlite_builtins() {
    use rusqlite::types::{Value, ValueRef};
    use rusqlite::Connection;
    let times: Vec<Value> = [
        "2026-01-01",
        "2026-02-31",
        "2024-02-29 23:59:59.999",
        "2026-01-01T10:00:00Z",
        "2026-01-01 10:00+05:30",
        "2026-01-01 10:00:00.123-08:00",
        "12:34",
        "12:34:56.7",
        "0000-01-01",
        "9999-12-31 23:59:59",
        "-0001-01-01",
        "",
        "garbage",
        "nowx",
        " now",
        "now ",
        "2451545",
        "1e3",
        "2026-13-01",
        "2026-01-01 25:00",
    ]
    .iter()
    .map(|s| Value::Text(s.to_string()))
    .chain([
        Value::Null,
        Value::Integer(0),
        Value::Integer(2451545),
        Value::Integer(-1),
        Value::Integer(1_767_225_600),
        Value::Integer(i64::MAX),
        Value::Real(2451545.5),
        Value::Real(1e10),
        Value::Real(-0.25),
        Value::Blob(b"2026-01-01".to_vec()),
        Value::Blob(vec![0xff, 0x00]),
    ])
    .collect();
    let modifiers: Vec<Value> = [
        "+1 day",
        "-3 months",
        "+1.5 years",
        "+10 hours",
        "-90 minutes",
        "+30.5 seconds",
        "start of month",
        "start of year",
        "start of day",
        "weekday 0",
        "weekday 6",
        "unixepoch",
        "auto",
        "julianday",
        "subsec",
        "ceiling",
        "floor",
        "+05:30",
        "-0001-02-03 04:05:06",
        "+1 fortnight",
        "",
        "weekday 7",
    ]
    .iter()
    .map(|s| Value::Text(s.to_string()))
    .chain([Value::Null, Value::Integer(3)])
    .collect();
    let formats = [
        "%Y-%m-%d %H:%M:%f",
        "%j %s %w %W %u %G %V %g %U",
        "%J %e %k %l %p %P %R %T %D %F",
        "%%",
        "%q",
        "",
    ];
    let open = |pure: bool| {
        let c = Connection::open_in_memory().unwrap();
        if pure {
            kio_host::db::register_pure(&c).unwrap();
        }
        c
    };
    let (sqlite, host) = (open(false), open(true));
    let show = |c: &Connection, sql: &str, args: &[Value]| -> String {
        let mut stmt = c.prepare(sql).unwrap();
        let r = stmt.query_row(rusqlite::params_from_iter(args), |row| {
            Ok(match row.get_ref(0)? {
                ValueRef::Null => "null".to_string(),
                ValueRef::Integer(n) => format!("int {n}"),
                ValueRef::Real(x) => format!("real {x:?}"),
                ValueRef::Text(b) => format!("text {b:?}"),
                ValueRef::Blob(b) => format!("blob {b:?}"),
            })
        });
        r.unwrap_or_else(|e| format!("error {e}"))
    };
    let mut cases: Vec<(String, Vec<Value>)> = Vec::new();
    for f in ["date", "time", "datetime", "julianday", "unixepoch"] {
        for t in &times {
            cases.push((format!("SELECT {f}(?1)"), vec![t.clone()]));
            for m in &modifiers {
                cases.push((format!("SELECT {f}(?1, ?2)"), vec![t.clone(), m.clone()]));
                cases.push((format!("SELECT {f}(?1, '+1 day', ?2)"), vec![t.clone(), m.clone()]));
            }
        }
    }
    for t in &times {
        for fmt in formats {
            cases.push((
                "SELECT strftime(?1, ?2)".into(),
                vec![Value::Text(fmt.into()), t.clone()],
            ));
            cases.push((
                "SELECT strftime(?1, ?2, 'start of month')".into(),
                vec![Value::Text(fmt.into()), t.clone()],
            ));
        }
        for u in &times {
            cases.push(("SELECT timediff(?1, ?2)".into(), vec![t.clone(), u.clone()]));
        }
    }
    let mut values = 0;
    for (sql, args) in &cases {
        let (want, got) = (show(&sqlite, sql, args), show(&host, sql, args));
        assert_eq!(got, want, "{sql} {args:?}");
        values += (want != "null") as usize;
    }
    assert!(
        cases.len() > 3_000 && values > 1_500,
        "{} cases, {values} values",
        cases.len()
    );
    // SQLite's own runs under the fenced connection's 8 MB value limit: `%J` (2 bytes to 9) on
    // a 4 MB format is refused there, not built (18 MB) and refused after.
    let sql = "SELECT length(strftime(replace(hex(zeroblob(2000000)), '00', '%J'), '2026-01-01'))";
    assert_eq!(show(&sqlite, sql, &[]), "int 18000000");
    assert_eq!(show(&host, sql, &[]), "error string or blob too big");
}

struct Server(Child, u16);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start `kio run app --listen 127.0.0.1:0 extra..` and read the port from its stderr.
fn listen(app: &str, extra: &[&str]) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["run", app, "--listen", "127.0.0.1:0"])
        .args(extra)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("listening on http://") {
        line.clear();
        assert!(stderr.read_line(&mut line).unwrap() > 0, "kio exited before listening");
    }
    let port = line.trim().rsplit(':').next().unwrap().parse().unwrap();
    std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
    Server(child, port)
}

/// GET `/` on a fresh connection: status and body.
fn get(port: u16) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (head.split(' ').nth(1).unwrap().parse().unwrap(), body.into())
}
