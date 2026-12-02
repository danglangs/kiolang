//! H58: `init` runs once, before `main` (`kio run`) or before the server listens (`--listen`),
//! under `kio run`'s default limits; its value reaches every run of `main`; a failure serves
//! nothing.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

const SERVER: &str = r#"struct Settings { title: Str, n: Int }

fn init(conf: Dir) -> Result<Settings, Str> {
  let t = conf.read("title.txt").map_err(|e| e.to_str())?.to_str().trim();
  Ok(Settings { title: t, n: 7 })
}

fn main(req: Incoming, res: Outgoing, s: Settings) -> Result<(), WebErr> {
  res.send(200, [], [], (s.title + " " + s.n.to_str()).to_bytes())
}
"#;

fn kio() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kio"))
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `kio run app --listen 127.0.0.1:0 args..`, once it listens.
fn serve(app: &Path, args: &[&str]) -> Server {
    let mut child = kio()
        .arg("run")
        .arg(app)
        .args(["--listen", "127.0.0.1:0"])
        .args(args)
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
    Server { child, port }
}

/// `GET target` on a fresh connection: status and body.
fn get(port: u16, target: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!("GET {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n");
    s.write_all(head.as_bytes()).unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_string())
}

/// A temporary directory holding `app.kio` (`src`) and `conf/title.txt` (`title`).
fn app(src: &str, title: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("app.kio"), src).unwrap();
    std::fs::create_dir(t.path().join("conf")).unwrap();
    std::fs::write(t.path().join("conf/title.txt"), title).unwrap();
    let app = t.path().join("app.kio");
    (t, app)
}

fn conf(t: &tempfile::TempDir) -> String {
    format!("conf={}:ro", t.path().join("conf").display())
}

#[test]
fn init_value_reaches_every_request() {
    let (t, app) = app(SERVER, "first");
    let audit = t.path().join("audit.log");
    let (conf, log) = (conf(&t), audit.to_str().unwrap().to_string());
    let s = serve(&app, &["--dir", &conf, "--audit", &log]);
    for i in 0..100 {
        assert_eq!(get(s.port, "/"), (200, "first 7".into()), "request {i}");
        // A changed file does nothing until a restart: the value was computed once.
        if i == 50 {
            std::fs::write(t.path().join("conf/title.txt"), "second").unwrap();
        }
    }
    drop(s);
    let log = std::fs::read_to_string(&audit).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines[0].starts_with(r#"{"event":"start""#), "{log}");
    assert!(lines[0].contains(r#","init":{"value_bytes":"#), "{}", lines[0]);
    let reads: Vec<&&str> = lines.iter().filter(|l| l.contains(r#""cap":"conf""#)).collect();
    assert_eq!(reads.len(), 1, "{log}");
    assert!(reads[0].starts_with(r#"{"req":0,"event":"call""#), "{}", reads[0]);
    let end = lines
        .iter()
        .find(|l| l.starts_with(r#"{"req":0,"event":"end","outcome":"ok""#));
    let end = end.unwrap_or_else(|| panic!("{log}"));
    // The trailer's hash is the start line's.
    let hash = |l: &str| l.split(r#""value_sha256":""#).nth(1).unwrap()[..64].to_string();
    assert_eq!(hash(end), hash(lines[0]));
    // Requests are numbered from 1; the grant is not theirs.
    assert_eq!(lines.iter().filter(|l| l.starts_with(r#"{"req":1,"#)).count(), 2);
    assert!(!lines[0].contains(r#""name":"case#in""#), "{}", lines[0]);
    // A restart picks the change up.
    let s = serve(&app, &["--dir", &conf]);
    assert_eq!(get(s.port, "/"), (200, "second 7".into()));
}

/// A port free when asked.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `--listen` with an `init` that fails as `body` does: exit 1 with `init: ..`, and nothing
/// listening meanwhile.
fn fails_to_start(body: &str, want: &[&str]) {
    let src = format!(
        "fn init(conf: Dir, clock: Clock) -> Result<Int, Str> {{ {body} }}
fn main(req: Incoming, res: Outgoing, n: Int) -> Result<(), WebErr> {{ res.send(200, [], [], n.to_str().to_bytes()) }}"
    );
    let (t, app) = app(&src, "x");
    // A port another test takes between `free_port` and the bind: try another.
    let (out, connect) = (0..5)
        .map(|_| {
            let port = free_port();
            let child = kio()
                .arg("run")
                .arg(&app)
                .args(["--dir", &conf(&t), "--clock", "clock"])
                .args(["--listen", &format!("127.0.0.1:{port}")])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let connect = TcpStream::connect(("127.0.0.1", port));
            (child.wait_with_output().unwrap(), connect)
        })
        .find(|(out, _)| !String::from_utf8_lossy(&out.stderr).contains("Address already in use"))
        .expect("a free port");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(want.iter().any(|w| err.contains(w)), "{body}: {err}");
    assert!(!err.contains("listening on"), "{err}");
    // Bound but not listening, so a connection is refused, never queued.
    assert!(connect.is_err(), "{body}: connected while init ran");
}

#[test]
fn init_that_returns_err_serves_nothing() {
    fails_to_start("Err(\"no settings\")", &["init: no settings"]);
}

#[test]
fn init_that_traps_serves_nothing() {
    fails_to_start("let xs = [1]; Ok(xs[3])", &["init: index 3 out of bounds"]);
}

#[test]
fn init_out_of_fuel_serves_nothing() {
    fails_to_start(
        "let mut n = 0; while true { n += 1; } Ok(n)",
        // 10 G fuel takes about 5 s on a fast machine; a slow one reaches the 10 s first.
        &[
            "init: out of fuel (limit 10000000000; init runs under kio run's default limits, which no flag raises)",
            "init: timed out after 10 s (init runs under kio run's default limits, which no flag raises)",
        ],
    );
}

#[test]
fn init_past_its_timeout_serves_nothing() {
    fails_to_start(
        "clock.sleep_ms(60000); Ok(1)",
        &["init: timed out after 10 s (init runs under kio run's default limits, which no flag raises)"],
    );
}

/// The value encoded is at most 1 MB: a `Str` of `n` bytes takes `n + 20`.
#[test]
fn value_over_one_megabyte_is_refused() {
    let run = |n: usize| {
        let src = format!(
            "fn init() -> Result<Str, Str> {{ Ok(\"x\".pad_start({n}, \"y\")) }}\nfn main(s: Str) -> Int {{ s.len() }}"
        );
        let (_t, app) = app(&src, "");
        kio().arg("run").arg(&app).output().unwrap()
    };
    let ok = run((1 << 20) - 20);
    assert_eq!(String::from_utf8_lossy(&ok.stdout), format!("{}\n", (1 << 20) - 20));
    let over = run((1 << 20) - 19);
    let err = String::from_utf8_lossy(&over.stderr);
    assert_eq!(over.status.code(), Some(1), "{err}");
    assert!(
        err.starts_with("init: its value is 1048577 bytes encoded; at most 1048576 (1 MB)\n  hint: "),
        "{err}"
    );
}

/// `--fuel` bounds each request, never `init`, which runs under `kio run`'s 10 G.
#[test]
fn fuel_flag_bounds_requests_only() {
    let src = "fn init() -> Result<Int, Str> { let mut n = 0; for i in 0..2000000 { n += i % 3; } Ok(n) }
fn main(req: Incoming, res: Outgoing, n: Int) -> Result<(), WebErr> {
  let mut m = 0;
  if req.target() == \"/spin\" { for i in 0..2000000 { m += i % 3; } }
  res.send(200, [], [], (n + m).to_str().to_bytes())
}";
    let (t, app) = app(src, "");
    let audit = t.path().join("audit.log");
    let s = serve(&app, &["--fuel", "1000000", "--audit", audit.to_str().unwrap()]);
    assert_eq!(get(s.port, "/"), (200, "1999999".into()));
    assert_eq!(get(s.port, "/spin").0, 500);
    drop(s);
    let log = std::fs::read_to_string(&audit).unwrap();
    let fuel: u64 = log
        .split(r#""fuel":"#)
        .last()
        .unwrap()
        .split('}')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(fuel > 50_000_000, "init's fuel {fuel}: {log}");
}

#[test]
fn kio_run_runs_init_then_main() {
    let src = "struct S { title: Str }
fn init(conf: Dir) -> Result<S, Str> { Ok(S { title: conf.read(\"title.txt\").map_err(|e| e.to_str())?.to_str() }) }
fn main(s: S, out: Dir) -> Result<(), IoErr> { out.write(\"copy.txt\", s.title.to_bytes()) }";
    let (t, app) = app(src, "abc");
    std::fs::create_dir(t.path().join("out")).unwrap();
    let out = kio()
        .arg("run")
        .arg(&app)
        .args(["--dir", &conf(&t), "--dir"])
        .arg(format!("out={}", t.path().join("out").display()))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(t.path().join("out/copy.txt")).unwrap(), "abc");
    // `init` cannot write `out`: its grants are its own parameters.
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("init : conf read\nmain : out write\n"));
}

#[test]
fn check_shows_init_and_binds_its_grants() {
    let (t, app) = app(SERVER, "x");
    let out = kio().arg("check").arg(&app).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "init : conf read\nmain : res send\n"
    );
    let grants = t.path().join("app.grants");
    std::fs::write(&grants, format!("--dir {}\n--listen 127.0.0.1:0\n", conf(&t))).unwrap();
    let out = kio()
        .arg("check")
        .arg(&app)
        .arg("--grants")
        .arg(&grants)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(&grants, "--listen 127.0.0.1:0\n").unwrap();
    let out = kio()
        .arg("check")
        .arg(&app)
        .arg("--grants")
        .arg(&grants)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no grant for `conf: Dir`"), "{err}");
    // `:ro` on a grant `init` writes is refused, as for `main`.
    let writes = SERVER.replace(
        "let t = conf.read",
        "let _ = conf.write(\"x\", \"\".to_bytes()); let t = conf.read",
    );
    std::fs::write(&app, writes).unwrap();
    std::fs::write(&grants, format!("--dir {}\n--listen 127.0.0.1:0\n", conf(&t))).unwrap();
    let out = kio()
        .arg("check")
        .arg(&app)
        .arg("--grants")
        .arg(&grants)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("`conf` is granted `:ro` but the program can write it"),
        "{err}"
    );
}

#[test]
fn check_base_shows_init_added() {
    let old = "fn main(req: Incoming, res: Outgoing, conf: Dir) -> Result<(), WebErr> {
  let t = conf.read(\"title.txt\").unwrap_or(\"\".to_bytes());
  res.send(200, [], [], t)
}
";
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("old.kio"), old).unwrap();
    std::fs::write(t.path().join("new.kio"), SERVER).unwrap();
    let out = kio()
        .arg("check")
        .arg(t.path().join("new.kio"))
        .arg("--base")
        .arg(t.path().join("old.kio"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{text}");
    assert!(
        text.starts_with("grants unchanged; new functions reach: init (exit 3: review these)\n"),
        "{text}"
    );
    assert!(text.contains("+ init: conf read\n"), "{text}");
    assert!(text.contains("- main: conf read\n"), "{text}");
    assert!(!text.contains("conf: Dir"), "the grant is unchanged: {text}");
}

#[test]
fn kio_test_calls_init_as_a_function() {
    let src = format!("{SERVER}\n#[test] fn reads_title(conf: Dir) {{ let _ = conf.write(\"title.txt\", \"t\".to_bytes()); assert_eq(init(conf).unwrap().title, \"t\") }}\n");
    let (_t, app) = app(&src, "");
    let out = kio().arg("test").arg(&app).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("reads_title"), "{text}");
}

/// A value nesting past 1,000 levels is refused before the host reads it whole, whatever the
/// stack: each level of `T::N([..])` is two (the enum and the list).
#[test]
fn deep_value_is_refused() {
    let run = |depth: usize, stack: &str| {
        let src = format!(
            "enum T {{ L, N(List<T>) }}
fn init() -> Result<T, Str> {{ let mut t = T::L; for i in 0..{depth} {{ t = T::N([t]); }} Ok(t) }}
fn main(t: T) -> Int {{ let mut n = 0; let mut c = t; loop {{ match c {{ T::L => break, T::N(xs) => {{ n += 1; c = xs[0]; }} }} }} n }}"
        );
        let (_t, app) = app(&src, "");
        kio().arg("run").arg(&app).args(["--stack", stack]).output().unwrap()
    };
    // 998 levels decode in `main` at a 128 KB stack, as LIB14's IR decoders did: the runtime's
    // decoder keeps its open containers off the Wasm stack (P18 review F1).
    for stack in ["8192", "128"] {
        let ok = run(499, stack);
        assert_eq!(
            String::from_utf8_lossy(&ok.stdout),
            "499\n",
            "{stack}: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }
    for depth in [500, 17000] {
        let out = run(depth, "8192");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{depth}: {err}");
        assert!(
            err.starts_with("init: its value nests more than 1000 deep\n  hint: "),
            "{depth}: {err}"
        );
    }
}

/// `init` gets no `T` it could never return (`enum Nothing {}`), and a grant is named as a
/// parameter: the host's own `Value` cannot be granted by a flag.
#[test]
fn flags_name_grants_as_parameters() {
    let (_t, app) = app(
        "fn init() -> Result<Int, Str> { Ok(1) }\nfn main(n: Int) -> Int { n }",
        "",
    );
    let out = kio()
        .arg("run")
        .arg(&app)
        .args(["--value", "case#in=abc"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--value: `case#in` is not a grant name\n  hint: "),
        "{err}"
    );
}

/// A `:ro` refusal names the entry that writes.
#[test]
fn read_only_refusal_names_init() {
    let src = "fn init(store: Kv) -> Result<Int, Str> { let _ = store.set(\"k\", \"v\".to_bytes()); Ok(1) }
fn main(n: Int) -> Int { n }";
    let (t, app) = app(src, "");
    let kv = format!("store={}:ro", t.path().join("s.kv").display());
    std::fs::write(t.path().join("s.kv"), "").unwrap();
    let out = kio().arg("run").arg(&app).args(["--kv", &kv]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("`store` is granted read-only but `init` can call `store set`"),
        "{err}"
    );
    // A grant only `init` takes is named with both entries.
    let out = kio()
        .arg("run")
        .arg(&app)
        .args(["--dir", &format!("other={}", t.path().join("conf").display())])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("grant `other` is not a parameter of `main` or `init`"),
        "{err}"
    );
}
