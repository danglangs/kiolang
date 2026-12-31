//! REL4: the promised surfaces (docs/upgrading.md "What kio promises") against
//! host/tests/surface.golden: every flag of each command's usage text and of the grants file
//! (`cli`), every key path of `--json` with its JSON types (`json`), and every audit line key
//! (`audit`), each one line. A line removed, or a type it lost, fails unless the Unreleased
//! section of docs/upgrading.md has a `Breaking [TAG]` line naming it in backticks; a line added
//! fails until `KIO_BLESS=1` records it. The proofs need the pinned z3 `KIO_Z3` names
//! (tools/install-z3.sh): without it the `json check-prove` and `json review` lines are not
//! compared (a note says so), and under CI that fails.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `TAG SUBJECT NAME` (`json run used.fuel`) to its JSON types (none for a flag).
type Surface = BTreeMap<String, BTreeSet<String>>;

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/surface.golden");
const UPGRADING: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/upgrading.md");

/// Objects whose keys are data (a counterexample's variable names), recorded as `PATH{}`.
const MAPS: [&str; 6] = [
    "tests[].input",
    "contracts.functions[].clauses[].proof.values",
    "contracts.proof_changes[].values",
    "contracts.functions[].obligations[].values",
    "proofs.functions[].obligations[].values",
    "tests.mutants.rows[].values",
];

/// The subjects that need z3.
const PROVED: [&str; 2] = ["json check-prove", "json review"];

fn kio(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(dir)
        .env("KEY", "k1")
        .env("PW", "pw")
        .env("AUTH", "tok")
        // No z3 but the one `--solver` names.
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Each key path under `path` with its type, as `SUBJECT PATH`.
fn walk(v: &Value, subject: &str, path: &str, out: &mut Surface) {
    if !path.is_empty() {
        out.entry(format!("{subject} {path}"))
            .or_default()
            .insert(type_name(v).into());
    }
    match v {
        Value::Object(m) if MAPS.contains(&path) => {
            m.values().for_each(|x| walk(x, subject, &format!("{path}{{}}"), out))
        }
        Value::Object(m) => {
            for (k, x) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk(x, subject, &p, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, subject, &format!("{path}[]"), out)),
        _ => {}
    }
}

/// `kio ARGS` in `dir`, its stdout one JSON object: its keys under `json SUBJECT`.
fn json(dir: &Path, subject: &str, args: &[&str], out: &mut Surface) {
    let (_, stdout, stderr) = kio(dir, args);
    let v: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("kio {args:?}: {e}\n{stdout}{stderr}"));
    walk(&v, &format!("json {subject}"), "", out);
}

/// Each audit line's keys, under `audit CLASS`: `start`, `call:KIND`, `end`, `init-end` (init's
/// trailer, `"req":0`) and `listen-end` (a request's or WebSocket event's trailer).
fn audit(file: &Path, out: &mut Surface) {
    let text = std::fs::read_to_string(file).unwrap();
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        let class = match (v["event"].as_str(), v["req"].as_u64()) {
            (Some("call"), _) => format!("call:{}", v["kind"].as_str().unwrap()),
            (Some("end"), Some(0)) => "init-end".into(),
            (Some("end"), Some(_)) => "listen-end".into(),
            (Some(e), _) => e.into(),
            (None, _) => panic!("an audit line without an event: {line}"),
        };
        walk(&v, &format!("audit {class}"), "", out);
    }
}

/// The flags of each command's usage text (`kio` alone prints them all) and of the grants file
/// (the hint of an unknown line lists them).
fn cli(dir: &Path, out: &mut Surface) {
    let (_, _, help) = kio(dir, &[]);
    let mut n = 0;
    for line in help.lines() {
        let Some(rest) = line.trim_start().trim_start_matches("usage: ").strip_prefix("kio ") else {
            continue;
        };
        let cmd = if rest.starts_with("--") {
            "kio"
        } else {
            rest.split(' ').next().unwrap()
        };
        for w in rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
            if w.starts_with("--") {
                out.entry(format!("cli {cmd} {w}")).or_default();
                n += 1;
            }
        }
    }
    assert!(n > 50, "kio's usage text lists {n} flags:\n{help}");
    std::fs::write(dir.join("unknown.grants"), "--no-such-flag x\n").unwrap();
    let (_, _, err) = kio(dir, &["check", "run/all.kio", "--grants", "unknown.grants"]);
    let list = err
        .split("flags: ")
        .nth(1)
        .unwrap_or_else(|| panic!("no flag list in\n{err}"));
    for w in list.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if w.starts_with("--") {
            out.entry(format!("cli grants {w}")).or_default();
        }
    }
}

const ALL: &str = r#"mod util;

struct Settings { title: Str }

fn init(conf: Dir) -> Result<Settings, Str> {
  let _ = conf.read("a.txt");
  Ok(Settings { title: "t" })
}

fn main(s: Settings, d: Dir, kv: Kv, db: Db, r: Rng, c: Clock, l: Log, h: Hmac, sec: Secret, v: Value, api: Http) -> Result<Str, Str> {
  let _ = d.read("a.txt");
  let _ = d.read_range("a.txt", 0, 1);
  let _ = d.write("b.txt", "x".to_bytes());
  let _ = d.rename("b.txt", "c.txt");
  let _ = d.remove("c.txt");
  let _ = kv.set("k", "1".to_bytes());
  let _ = kv.add("n", 2);
  let _ = kv.scan("", None, 10);
  kv.delete("k");
  let _ = db.exec("CREATE TABLE IF NOT EXISTS t (n INTEGER)", []);
  let _ = db.query("SELECT n FROM t", []);
  let _ = db.exec_rows("INSERT INTO t (n) VALUES (?) RETURNING n", [SqlValue::Int(1)]);
  let _ = db.transaction(["INSERT INTO t (n) VALUES (2)"], [[]]);
  let _ = db.query("INSERT INTO t " + "(n) VALUES (3)", []);
  let _ = r.bytes(4);
  let _ = r.int(0, 10);
  let _ = c.now_ms();
  c.sleep_ms(1);
  let _ = l.write("hello");
  let _ = h.sign("m".to_bytes());
  let _ = h.verify("m".to_bytes(), "x".to_bytes());
  let _ = sec.matches("pw");
  let _ = api.get("/r");
  let _ = api.send("POST", "/p", ["x-a: 1"], "body".to_bytes(), 0);
  let _ = api.send_all([HttpRequest { method: "GET", path: "/ok", headers: [], body: "".to_bytes(), timeout_ms: 0 }]);
  Ok(util::shout(s.title) + v.get())
}
"#;

/// A dependency (through run/kio.deps) that declares another, so `deps[].via` is set.
const UTIL: &str = "mod helper;\n\npub fn shout(s: Str) -> Str { helper::bang(s) }\n";
const HELPER: &str = "pub fn bang(s: Str) -> Str { s + \"!\" }\n";

const WEB: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
  let _ = req.method();
  let _ = req.header_names();
  let _ = req.header_values();
  let _ = req.peer();
  let _ = req.body_len();
  let _ = req.body_range(0, 2);
  let _ = req.body();
  if req.target() == "/a" {
    res.send(200, [], [], "a".to_bytes())?;
  } else {
    res.begin(200, [], [])?;
    res.write("bb".to_bytes())?;
    res.end()?;
  }
  Ok(())
}
"#;

const WS: &str = r#"fn main(msg: WsMessage, conn: WsSend) -> Result<(), WsErr> {
  let _ = msg.conn();
  let _ = msg.target();
  let _ = msg.header("origin");
  if msg.kind() == "text" { conn.text(msg.data().to_str())?; }
  Ok(())
}
"#;

const TESTS: &str = r#"#[requires(n >= 0)]
#[ensures(result >= n)]
fn grow(n: Int) -> Int { n + 1 }

fn helper(n: Int) -> Int { grow(n) }

fn upto(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i <= n)]
    while i < n { i += 1; }
    i
}

fn main() -> Int { grow(1) }

#[test]
fn loops() { assert_eq(upto(2), 2); }

#[test]
fn ok(d: Dir) { assert_eq(grow(1), 2); let _ = d.read("a.txt"); }

#[test]
fn fails() { assert_eq(grow(1), 3); }

#[test]
fn violates() { let x = 0 - 1; assert_eq(helper(x), 0); }

#[test]
fn quiet() { }

#[test]
fn weak(n: Int) { assume(n >= 0 && n <= 10); assert(grow(n) > n, "grows"); }

#[test]
fn shrinks(n: Int) { assert(n < 5, "small"); }

#[test]
fn never(n: Int) { assume(n == 7); }

#[test]
fn filtered(n: Int) { assert(grow(n) > n, "grows"); }
"#;

const PROVE: &str = "#[requires(a >= 0 && b >= 0 && a <= 1000 && b <= 1000)]
#[ensures(result >= a)]
fn add(a: Int, b: Int) -> Int { a + b }

#[requires(n >= 0)]
#[ensures(result > n)]
fn same(n: Int) -> Int { n }

#[ensures(result >= 0)]
fn twice(n: Int) -> Int { add(n, n) }

fn main() -> Int { add(1, 2) + same(1) + twice(1) }
";

const OLD: &str = r#"mod lib;

#[requires(n >= 0 && n <= 1000)]
#[ensures(result >= n)]
fn grow(n: Int) -> Int { n + 1 }

fn main(d: Dir) -> Result<Int, IoErr> { let _ = lib::touch(d)?; Ok(grow(3)) }

#[test]
fn t() { assert_eq(grow(3), 4); }

#[test]
fn gone() { assert_eq(grow(1), 2); }
"#;

const NEW: &str = r#"mod lib;

#[requires(n >= 0 && n <= 1000)]
#[ensures(result >= n)]
fn grow(n: Int) -> Int { n + 2 }

#[requires(n >= 0)]
#[ensures(result > n)]
fn same(n: Int) -> Int { n }

fn total(n: Int) -> Int {
    let mut s = 0;
    #[invariant(s >= 0)]
    for i in 0..n { s += i; }
    s
}

// H90: a survivor the prover kills (`>=` to `>`) and ones the contract cannot tell apart.
#[requires(n >= 0 && n <= 10)]
#[ensures(result == (n >= 3))]
fn big(n: Int) -> Bool { if n > 100 { false } else { n >= 3 } }

// H90: a loop with no invariant, so its survivors' proofs are `unknown`.
#[requires(n >= 0 && n <= 10)]
#[ensures(result <= n)]
fn steps(n: Int) -> Int { let mut c = 0; while c < n { c = c + 1; } c }

fn main(d: Dir, out: Dir) -> Result<Int, IoErr> { let _ = lib::touch(d)?; out.write("x", "y".to_bytes())?; Ok(grow(3) + same(1) + total(3) + steps(2) + if big(5) { 1 } else { 0 }) }

#[test]
fn t() { assert_eq(grow(3), 5); assert(big(5), "big"); assert(steps(2) >= 0, "steps"); }

#[test]
fn p(n: Int) { assume(n >= 0 && n <= 1000); assert(grow(n) > n, "grows"); }

#[test]
fn bad() { assert_eq(grow(1), 2); }
"#;

const LIB: &str = "pub fn touch(d: Dir) -> Result<(), IoErr> { let _ = d.read(\"a\")?; Ok(()) }\n";
const WORKER: &str = "mod lib;\n\nfn main(d: Dir) -> Result<(), IoErr> { lib::touch(d) }\n";

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// An origin for `api`: `/r` redirects to `/ok`, anything else is `200 ok`.
fn origin() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut first, mut len) = (String::new(), 0);
            let _ = r.read_line(&mut first);
            let mut h = String::new();
            while r.read_line(&mut h).is_ok_and(|n| n > 2) {
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                h.clear();
            }
            let _ = r.take(len).read_to_end(&mut Vec::new());
            let reply = if first.starts_with("GET /r ") {
                "HTTP/1.1 302 Found\r\nlocation: /ok\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            } else {
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
            };
            let _ = s.write_all(reply.as_bytes());
        }
    });
    port
}

/// `kio run APP --listen 127.0.0.1:0 --audit LOG`; `drive` talks to its port; then wait for
/// `ends` trailers in LOG and stop the server.
fn serve(dir: &Path, app: &str, log: &str, ends: usize, drive: impl FnOnce(u16)) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["run", app, "--listen", "127.0.0.1:0", "--audit", log])
        .current_dir(dir)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("listening on ") {
        line.clear();
        assert!(stderr.read_line(&mut line).unwrap() > 0, "kio exited before listening");
    }
    std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
    let server = Server(child);
    drive(line.trim().rsplit(':').next().unwrap().parse().unwrap());
    let start = Instant::now();
    while std::fs::read_to_string(dir.join(log))
        .unwrap_or_default()
        .matches(r#""event":"end""#)
        .count()
        < ends
    {
        assert!(start.elapsed() < Duration::from_secs(10), "no {ends} trailers in {log}");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(server);
}

/// A `kio run --listen` child, killed on drop.
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http(port: u16, request: &str) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 200"), "{request}\n{reply}");
}

/// The pinned z3's path, or `None` (with a note) when `KIO_Z3` is not set.
fn z3() -> Option<String> {
    match std::env::var("KIO_Z3") {
        Ok(p) => Some(p),
        Err(_) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI installs z3: KIO_Z3=$(tools/install-z3.sh)"
            );
            let note = "note: KIO_Z3 is not set, so the `json check-prove` and `json review` lines are not compared (tools/install-z3.sh)\n";
            let _ = std::io::stderr().write_all(note.as_bytes());
            None
        }
    }
}

/// The surface as this kio shows it.
fn generate(z3: Option<&str>) -> Surface {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let mut s = Surface::new();
    write(
        d,
        &[
            ("run/all.kio", ALL),
            ("run/data/a.txt", "hi\n"),
            ("run/conf/a.txt", "cfg\n"),
            ("run/kio.deps", "util  ../lib/util.kio\n"),
            ("run/bad.kio", "fn main() -> Int { x }\n"),
            (
                "run/spin.kio",
                "fn main() -> Int { let mut i = 0; while true { i = i + 1; } i }\n",
            ),
            ("lib/util.kio", UTIL),
            ("lib/helper.kio", HELPER),
            (
                "old/all.kio",
                &ALL.replace("  let _ = d.rename(\"b.txt\", \"c.txt\");\n", ""),
            ),
            ("old/kio.deps", "util  ../lib-old/util.kio\n"),
            ("lib-old/util.kio", UTIL),
            ("lib-old/helper.kio", &HELPER.replace('!', "?")),
            ("srv/web.kio", WEB),
            ("srv/ws.kio", WS),
            ("t/t.kio", TESTS),
            ("t/a.txt", "x"),
            ("t/t.grants", "--dir d=.:ro\n"),
            ("p/p.kio", PROVE),
            ("rv/old/app.kio", OLD),
            ("rv/new/app.kio", NEW),
            ("rv/old/lib.kio", LIB),
            ("rv/new/lib.kio", LIB),
            ("rv/old/worker.kio", WORKER),
            ("rv/new/worker.kio", WORKER),
            ("rv/old/README.md", "adds one\n"),
            ("rv/new/README.md", "adds two\n"),
            ("rv/data/a", "a"),
            ("rv/out/.keep", ""),
            ("rv/g.grants", "--dir d=data:ro\n--dir out=out\n"),
            (
                "rv/envelope.policy",
                "envelope = --dir *=data\nenvelope = --dir *=out\n",
            ),
        ],
    );
    // `kio deps pin` adds helper under `# helper: declared by util`.
    let (code, _, err) = kio(&d.join("run"), &["deps", "pin", "all.kio"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = kio(&d.join("old"), &["deps", "pin", "all.kio"]);
    assert_eq!(code, 0, "{err}");

    cli(d, &mut s);

    let port = origin();
    let api = format!("api=http://127.0.0.1:{port}");
    let grants = [
        "--dir",
        "conf=conf:ro",
        "--dir",
        "d=data",
        "--kv",
        "kv=:memory:",
        "--db",
        "db=:memory:",
        "--rng",
        "r=seed:1",
        "--clock",
        "c=fixed:1000",
        "--log",
        "l=-",
        "--hmac",
        "h=env:KEY",
        "--secret",
        "sec=env:PW",
        "--value",
        "v=V",
        "--http",
        &api,
        "--http-methods",
        "api=POST",
        "--http-header",
        "api=Authorization:env:AUTH",
    ];
    let run = d.join("run");
    let with = |head: &[&'static str], tail: &[&'static str]| -> Vec<String> {
        (head.iter().map(|a| a.to_string()))
            .chain(grants.iter().map(|a| a.to_string()))
            .chain(tail.iter().map(|a| a.to_string()))
            .collect()
    };
    let args = with(&["run", "all.kio"], &["--audit", "a.jsonl", "--contracts", "--json"]);
    json(
        &run,
        "run",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        &mut s,
    );
    audit(&run.join("a.jsonl"), &mut s);
    for args in [
        &["run", "bad.kio", "--json"][..],
        &["run", "all.kio", "--json"],
        &["run", "spin.kio", "--fuel", "100000", "--json"],
    ] {
        json(&run, "run", args, &mut s);
    }

    let lines: Vec<String> = grants.chunks(2).map(|f| format!("{} {}\n", f[0], f[1])).collect();
    write(&run, &[("all.grants", &lines.concat())]);
    // The same run from a grants file: `grants_sha256` a string (REL6); `--value` replaces the
    // file's, so the start line has `overrode` (H104).
    let args = [
        "run",
        "all.kio",
        "--grants",
        "all.grants",
        "--value",
        "v=V",
        "--audit",
        "b.jsonl",
        "--json",
    ];
    json(&run, "run", &args, &mut s);
    audit(&run.join("b.jsonl"), &mut s);
    for args in [
        &["check", "all.kio", "--json"][..],
        &["check", "all.kio", "--all", "--json"],
        &["check", "all.kio", "--base", "../old/all.kio", "--json"],
        &["check", "bad.kio", "--json"],
        &["check", "all.kio", "--grants", "all.grants", "--json"],
        &["check", "all.kio", "--grants", "../t/t.grants", "--json"],
    ] {
        json(&run, "check", args, &mut s);
    }

    let tdir = d.join("t");
    json(
        &tdir,
        "test",
        &["test", "t.kio", "--grants", "t.grants", "--json"],
        &mut s,
    );
    json(
        &tdir,
        "test",
        &["test", "t.kio", "--grants", "t.grants", "--json", "--verbose"],
        &mut s,
    );
    json(&tdir, "test", &["test", "../run/bad.kio", "--json"], &mut s);

    let srv = d.join("srv");
    serve(&srv, "web.kio", "w.jsonl", 4, |port| {
        let close = "connection: close\r\n\r\n";
        http(port, &format!("GET /a HTTP/1.1\r\nhost: 127.0.0.1\r\n{close}"));
        http(port, &format!("GET /b HTTP/1.1\r\nhost: 127.0.0.1\r\n{close}"));
        http(port, &format!("HEAD /b HTTP/1.1\r\nhost: 127.0.0.1\r\n{close}"));
        http(
            port,
            &format!("POST /a HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-length: 5\r\n{close}hello"),
        );
    });
    audit(&srv.join("w.jsonl"), &mut s);
    serve(&srv, "ws.kio", "ws.jsonl", 3, |port| {
        use tokio_tungstenite::tungstenite::{client, Message};
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut ws = client(format!("ws://127.0.0.1:{port}/"), tcp).unwrap().0;
        ws.send(Message::text("hi")).unwrap();
        while !matches!(ws.read().unwrap(), Message::Text(_)) {}
        ws.close(None).unwrap();
        while ws.read().is_ok() {}
    });
    audit(&srv.join("ws.jsonl"), &mut s);

    let Some(z3) = z3 else { return s };
    let pdir = d.join("p");
    json(
        &pdir,
        "check-prove",
        &["check", "p.kio", "--prove", "--solver", z3, "--json"],
        &mut s,
    );
    json(
        &pdir,
        "check-prove",
        &["check", "p.kio", "--prove", "--solver", "/no/z3", "--json"],
        &mut s,
    );
    let rv = d.join("rv");
    let review = [
        "review",
        "new/app.kio",
        "--base",
        "old/app.kio",
        "--grants",
        "g.grants",
        "--requirements",
        "README.md",
        "--entry",
        "worker.kio",
        "--mutants",
        "12",
        "--json",
    ];
    json(&rv, "review", &[&review[..], &["--solver", z3]].concat(), &mut s);
    // RV8c: `exit.reasons[].inside_envelope`.
    json(
        &rv,
        "review",
        &[&review[..], &["--solver", z3, "--envelope", "envelope.policy"]].concat(),
        &mut s,
    );
    // No solver on PATH: `contracts.not_run`.
    json(&rv, "review", &review, &mut s);
    // A solver that is not there: the error object.
    json(&rv, "review", &[&review[..], &["--solver", "/no/z3"]].concat(), &mut s);
    s
}

/// The golden's lines, as `generate` returns them.
fn parse(text: &str) -> Surface {
    let mut s = Surface::new();
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let w: Vec<&str> = line.split(' ').collect();
        let types = w
            .get(3)
            .map_or(BTreeSet::new(), |t| t.split('|').map(String::from).collect());
        s.insert(w[..3].join(" "), types);
    }
    s
}

fn render(s: &Surface) -> String {
    let mut out = String::from(
        "# REL4: kio's promised surfaces (docs/upgrading.md \"What kio promises\"), from host/tests/surface.rs.\n\
         # `cli COMMAND FLAG`, `json COMMAND PATH TYPES`, `audit LINE PATH TYPES`. Regenerate: KIO_BLESS=1 KIO_Z3=.. cargo test -p kio --test surface\n",
    );
    for (k, types) in s {
        let t: Vec<&str> = types.iter().map(String::as_str).collect();
        out += &if t.is_empty() {
            format!("{k}\n")
        } else {
            format!("{k} {}\n", t.join("|"))
        };
    }
    out
}

/// The Unreleased section of upgrading.md.
fn unreleased(text: &str) -> String {
    let rest = text.split("\n## Unreleased\n").nth(1).unwrap_or("");
    rest.split("\n## ").next().unwrap_or("").to_string()
}

/// Whether a `Breaking [TAG]` line of `section` names `name` as a word inside backticks.
fn covered(tag: &str, name: &str, section: &str) -> bool {
    let head = format!("Breaking [{tag}] ");
    section.lines().filter(|l| l.starts_with(&head)).any(|l| {
        l.split('`')
            .skip(1)
            .step_by(2)
            .any(|code| code.split_whitespace().any(|w| w == name))
    })
}

/// What fails: each line or type `golden` has and `now` lacks, unless `section` (upgrading.md's
/// Unreleased) covers it; and each line or type `now` adds.
fn compare(golden: &Surface, now: &Surface, section: &str) -> (Vec<String>, Vec<String>) {
    let (mut breaks, mut added) = (Vec::new(), Vec::new());
    for (key, types) in golden {
        let (tag, name) = (key.split(' ').next().unwrap(), key.rsplit(' ').next().unwrap());
        let what = match now.get(key) {
            None => "removed".to_string(),
            Some(t) if !types.is_subset(t) => {
                let join = |s: &BTreeSet<String>| s.iter().map(String::as_str).collect::<Vec<_>>().join("|");
                format!("retyped: was {}, now {}", join(types), join(t))
            }
            Some(_) => continue,
        };
        if !covered(tag, name, section) {
            breaks.push(format!(
                "`{key}` {what} (surface `{tag}`)\n  hint: restore it, or add to docs/upgrading.md's Unreleased section a line `Breaking [{tag}] ..` naming `{name}` in backticks, with a grep and the fix"
            ));
        }
    }
    for (key, types) in now {
        let new: Vec<&str> = match golden.get(key) {
            None => types.iter().map(String::as_str).collect(),
            Some(g) => types.difference(g).map(String::as_str).collect(),
        };
        if !golden.contains_key(key) || !new.is_empty() {
            let what = if golden.contains_key(key) {
                "gains type"
            } else {
                "is new"
            };
            added.push(format!(
                "`{key}` {what} {}\n  hint: KIO_BLESS=1 KIO_Z3=$(tools/install-z3.sh) cargo test -p kio --test surface records it in host/tests/surface.golden; say what it adds in docs/upgrading.md",
                new.join("|")
            ));
        }
    }
    (breaks, added)
}

#[test]
fn the_surface_matches_the_golden() {
    let z3 = z3();
    let now = generate(z3.as_deref());
    let golden_text = std::fs::read_to_string(GOLDEN).unwrap_or_default();
    let mut golden = parse(&golden_text);
    if z3.is_none() {
        golden.retain(|k, _| !PROVED.iter().any(|p| k.starts_with(&format!("{p} "))));
    }
    let section = unreleased(&std::fs::read_to_string(UPGRADING).unwrap());
    let (breaks, added) = compare(&golden, &now, &section);
    if std::env::var_os("KIO_BLESS").is_some() {
        assert!(
            z3.is_some(),
            "KIO_BLESS needs KIO_Z3: the golden holds the proofs' keys"
        );
        assert!(
            breaks.is_empty(),
            "not blessed: {} uncovered\n{}",
            breaks.len(),
            breaks.join("\n")
        );
        std::fs::write(GOLDEN, render(&now)).unwrap();
        return;
    }
    let all: Vec<String> = breaks.into_iter().chain(added).collect();
    assert!(
        all.is_empty(),
        "{} surface lines differ from host/tests/surface.golden:\n{}",
        all.len(),
        all.join("\n")
    );
}

/// The golden checked in, and a copy of it with `f` applied.
fn planted(f: impl FnOnce(&mut Surface)) -> (Surface, Surface) {
    let golden = parse(&std::fs::read_to_string(GOLDEN).unwrap());
    assert!(golden.len() > 300, "{} lines", golden.len());
    let mut now = golden.clone();
    f(&mut now);
    (golden, now)
}

const SECTION: &str = "- a change.\n\nBreaking [json] for a script reading `used.fuel` or `kio test --seed` (H0).\n";

#[test]
fn a_removed_json_key_fails_naming_it_unless_a_breaking_line_names_it() {
    let (golden, now) = planted(|s| {
        s.remove("json run used.fuel").unwrap();
    });
    let (breaks, added) = compare(&golden, &now, "- a change.\n");
    assert!(added.is_empty(), "{added:?}");
    assert_eq!(breaks.len(), 1, "{breaks:?}");
    assert!(breaks[0].starts_with("`json run used.fuel` removed (surface `json`)\n  hint: restore it, or add to docs/upgrading.md's Unreleased section a line `Breaking [json] ..` naming `used.fuel`"), "{}", breaks[0]);
    assert_eq!(compare(&golden, &now, SECTION), (vec![], vec![]));
    // Another surface's tag, or the key outside backticks, does not cover it.
    let other = "Breaking [audit] `used.fuel` gone.\nBreaking [json] used.fuel gone.\n";
    assert_eq!(compare(&golden, &now, other).0.len(), 1);
}

#[test]
fn a_retyped_json_key_fails_naming_it() {
    let (golden, now) = planted(|s| {
        *s.get_mut("json run used.fuel").unwrap() = ["string".to_string()].into();
    });
    let (breaks, added) = compare(&golden, &now, "");
    assert_eq!(breaks.len(), 1, "{breaks:?}");
    assert!(
        breaks[0].starts_with("`json run used.fuel` retyped: was number, now string (surface `json`)"),
        "{}",
        breaks[0]
    );
    // The new type is an addition too: the bless records it once the break is announced.
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(compare(&golden, &now, SECTION).0.is_empty());
}

#[test]
fn a_removed_flag_fails_naming_it() {
    let (golden, now) = planted(|s| {
        s.remove("cli test --seed").unwrap();
    });
    let (breaks, _) = compare(&golden, &now, "");
    assert_eq!(breaks.len(), 1, "{breaks:?}");
    assert!(
        breaks[0].starts_with("`cli test --seed` removed (surface `cli`)"),
        "{}",
        breaks[0]
    );
    let section = "Breaking [cli] `kio test --seed N` is now `--rng-seed` (H0).\n";
    assert!(compare(&golden, &now, section).0.is_empty());
}

#[test]
fn an_added_key_fails_until_blessed() {
    let (golden, now) = planted(|s| {
        s.insert("json run used.watts".into(), ["number".to_string()].into());
    });
    let (breaks, added) = compare(&golden, &now, "");
    assert!(breaks.is_empty(), "{breaks:?}");
    assert_eq!(added.len(), 1);
    assert!(
        added[0].starts_with("`json run used.watts` is new number\n  hint: KIO_BLESS=1"),
        "{}",
        added[0]
    );
    // The bless writes `now`: read back, nothing differs.
    let blessed = parse(&render(&now));
    assert_eq!(compare(&blessed, &now, ""), (vec![], vec![]));
}

#[test]
fn only_the_unreleased_section_covers() {
    let doc = "# Upgrading\n\n## Unreleased\n\n- x.\n\nBreaking [json] `a.b` gone.\n\n## 0.1.31\n\nBreaking [json] `c.d` gone.\n";
    let section = unreleased(doc);
    assert!(covered("json", "a.b", &section));
    assert!(!covered("json", "c.d", &section));
    assert!(!covered("json", "a", &section));
}
