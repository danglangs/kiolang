use kio_host::listen::ListenLimits;

mod upstream;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

struct Kio {
    child: Child,
    port: u16,
}

impl Drop for Kio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start `kio run app.kio --listen 127.0.0.1:0` and read the port from its stderr.
fn start(public: &std::path::Path) -> Kio {
    start_app("../examples/serve/app.kio", public)
}

fn start_app(app: &str, public: &std::path::Path) -> Kio {
    start_with(app, public, &[])
}

fn start_with(app: &str, public: &std::path::Path, extra: &[&str]) -> Kio {
    let public = format!("public={}", public.display());
    let mut args = vec!["run", app, "--dir", &public, "--listen", "127.0.0.1:0"];
    args.extend_from_slice(extra);
    start_args(&args)
}

/// Start `kio` with `args` (which hold `--listen 127.0.0.1:0`) and read the port from its stderr.
fn start_args(args: &[&str]) -> Kio {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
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
    // Keep draining stderr so the child never blocks on a full pipe.
    std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
    Kio { child, port }
}

/// One request on a fresh connection; returns the status and body.
fn send(port: u16, method: &str, target: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!(
        "{method} {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    // The server may answer 413 and close before reading everything we send.
    let _ = s.write_all(body);
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("no response head") + 4;
    let status = std::str::from_utf8(&raw[..split]).unwrap().split(' ').nth(1).unwrap();
    (status.parse().unwrap(), raw[split..].to_vec())
}

#[test]
fn serves_a_route() {
    let public = tempfile::tempdir().unwrap();
    let kio = start(public.path());
    let (status, body) = send(kio.port, "GET", "/hello/kio", b"");
    assert_eq!((status, body.as_slice()), (200, &br#"{"hello": "kio"}"#[..]));
}

#[test]
fn hundred_concurrent_requests_succeed() {
    let public = tempfile::tempdir().unwrap();
    let kio = start(public.path());
    let port = kio.port;
    let threads: Vec<_> = (0..100)
        .map(|i| std::thread::spawn(move || send(port, "GET", &format!("/hello/n{i}"), b"")))
        .collect();
    // Under load a request may wait past QUEUE_WAIT and be told 503, which is correct; any 200
    // must carry its own body, and nearly all should succeed.
    let mut ok = 0;
    for (i, t) in threads.into_iter().enumerate() {
        match t.join().unwrap() {
            (200, body) => {
                assert_eq!(body, format!(r#"{{"hello": "n{i}"}}"#).into_bytes());
                ok += 1;
            }
            (status, _) => assert_eq!(status, 503),
        }
    }
    assert!(ok >= 90, "only {ok} of 100 succeeded");
}

/// Requests on one keep-alive connection, in turn; returns each status.
fn send_keep_alive(port: u16, paths: &[String]) -> Vec<u16> {
    send_keep_alive_timed(port, paths).into_iter().map(|(s, _)| s).collect()
}

/// `send_keep_alive` with how long each request took to be answered.
fn send_keep_alive_timed(port: u16, paths: &[String]) -> Vec<(u16, std::time::Duration)> {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut w = s;
    let mut statuses = Vec::new();
    for path in paths {
        let start = std::time::Instant::now();
        write!(w, "GET {path} HTTP/1.1\r\nhost: localhost\r\n\r\n").unwrap();
        let (mut line, mut len) = (String::new(), 0);
        r.read_line(&mut line).unwrap();
        statuses.push((line.split(' ').nth(1).unwrap().parse().unwrap(), start.elapsed()));
        loop {
            line.clear();
            r.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
        }
        r.read_exact(&mut vec![0; len]).unwrap();
    }
    statuses
}

/// The pool holds an instance for every worker: 64 keep-alive clients at once are never told 503
/// (a component instance takes three core instances; a pool sized by hand ran out at 22).
#[test]
fn sixty_four_keep_alive_clients_get_no_503() {
    let public = tempfile::tempdir().unwrap();
    let kio = start(public.path());
    let port = kio.port;
    let threads: Vec<_> = (0..64)
        .map(|i| {
            let paths: Vec<String> = (0..50).map(|j| format!("/hello/c{i}r{j}")).collect();
            std::thread::spawn(move || send_keep_alive(port, &paths))
        })
        .collect();
    for t in threads {
        assert!(t.join().unwrap().iter().all(|&s| s == 200));
    }
}

#[test]
fn body_over_one_megabyte_is_413() {
    let public = tempfile::tempdir().unwrap();
    let kio = start(public.path());
    assert_eq!(send(kio.port, "POST", "/hello/kio", &vec![b'x'; (1 << 20) + 1]).0, 413);
    assert_eq!(send(kio.port, "GET", "/hello/kio", b"").0, 200);
}

/// examples/serve/app.kio passes the target with its leading slash to `Dir.read`, which refuses
/// it (a 500 for every file), so this uses a small app that strips the slash.
#[test]
fn serves_files_and_404() {
    let public = tempfile::tempdir().unwrap();
    std::fs::write(public.path().join("index.html"), "<h1>hi</h1>").unwrap();
    let kio = start(public.path());
    assert_eq!(
        send(kio.port, "GET", "/index.html", b""),
        (200, b"<h1>hi</h1>".to_vec())
    );
    assert_eq!(send(kio.port, "GET", "/missing", b"").0, 404);
    // A path escaping the granted dir is refused by the host and answered as missing.
    assert_eq!(send(kio.port, "GET", "/../../etc/passwd", b"").0, 404);
}

/// Compiled code runs on the server's worker threads' stacks: recursion to the largest `--stack`
/// is a 500 for that request, never a crash of the server.
#[test]
fn deep_recursion_at_the_largest_stack_is_a_500() {
    let public = tempfile::tempdir().unwrap();
    let app = public
        .path()
        .join("..")
        .join(format!("deep-{}.kio", std::process::id()));
    std::fs::write(
        &app,
        r#"fn down(n: Int) -> Int { if n == 0 { 0 } else { 1 + down(n - 1) } }
        fn main(req: Incoming, res: Outgoing, public: Dir) -> Result<(), WebErr> {
            let n = if req.target() == "/deep" { 100000000 } else { 1 };
            res.send(200, [], [], down(n).to_str().to_bytes())
        }"#,
    )
    .unwrap();
    let kio = start_with(
        app.to_str().unwrap(),
        public.path(),
        &["--stack", "8192", "--fuel", "1000000000"],
    );
    let deep = send(kio.port, "GET", "/deep", b"");
    let after = send(kio.port, "GET", "/", b"");
    std::fs::remove_file(&app).unwrap();
    assert_eq!(deep.0, 500);
    assert_eq!(after, (200, b"1".to_vec()));
}

/// The host owns framing: a guest-set content-length cannot desync the connection.
#[test]
fn guest_framing_headers_are_dropped() {
    let public = tempfile::tempdir().unwrap();
    let app = public
        .path()
        .join("..")
        .join(format!("framing-{}.kio", std::process::id()));
    std::fs::write(
        &app,
        r#"fn main(req: Incoming, res: Outgoing, public: Dir) -> Result<(), WebErr> {
            res.send(200, ["content-length", "x-ok"], ["0", "1"], "hello".to_bytes())
        }"#,
    )
    .unwrap();
    let kio = start_app(app.to_str().unwrap(), public.path());
    let got = send(kio.port, "GET", "/", b"");
    std::fs::remove_file(&app).unwrap();
    assert_eq!(got, (200, b"hello".to_vec()));
}

/// W8: serve a one-file app in this process with small limits; returns the port.
mod limits {
    use super::*;
    use kio_host::listen::{serve_with, ListenLimits};
    use kio_host::{open_dir, Limits, Server};
    use std::time::Duration;

    /// `/pipe` reads a path the `test-hooks` build blocks on (until the 2 s deadline); any other path answers 200.
    const APP: &str = r#"fn main(req: Incoming, res: Outgoing, public: Dir) -> Result<(), WebErr> {
        if req.target() == "/pipe" { let r = public.read("pipe"); }
        res.send(200, [], [], "ok".to_bytes())
    }"#;

    pub fn start(public: &std::path::Path, limits: ListenLimits) -> u16 {
        start_audited(public, limits, None)
    }

    /// `start`, writing an audit log to `log` when given.
    pub fn start_audited(public: &std::path::Path, limits: ListenLimits, log: Option<&std::path::Path>) -> u16 {
        let mut server = Server::new(
            vec![("app.kio".into(), APP.into())],
            Limits {
                timeout_secs: 2,
                ..Limits::web()
            },
        )
        .unwrap()
        .unwrap();
        if let Some(log) = log {
            let out = std::fs::File::create(log).unwrap();
            server
                .audit(out, vec![("public".into(), public.display().to_string())])
                .unwrap();
        }
        let dirs = vec![("public".to_string(), open_dir(public).unwrap())];
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = serve_with(server, dirs, "127.0.0.1:0".parse().unwrap(), limits, |a| {
                tx.send(a.port()).unwrap()
            });
        });
        rx.recv().unwrap()
    }

    pub fn connect(port: u16) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s
    }

    /// Everything the server sends before it closes the connection.
    pub fn read_all(mut s: TcpStream) -> String {
        let mut raw = Vec::new();
        // A read timeout is an error here: the server must have closed the connection.
        s.read_to_end(&mut raw)
            .or_else(|e| {
                if raw.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset {
                    Ok(0)
                } else {
                    Err(e)
                }
            })
            .unwrap();
        String::from_utf8_lossy(&raw).into_owned()
    }

    pub fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
}

#[test]
fn stalled_headers_get_no_response_and_close() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            header_timeout: limits::ms(300),
            ..Default::default()
        },
    );
    let mut s = limits::connect(port);
    s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n").unwrap();
    assert_eq!(limits::read_all(s), "");
}

#[test]
fn slow_body_is_408() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            body_deadline: limits::ms(300),
            ..Default::default()
        },
    );
    let mut s = limits::connect(port);
    s.write_all(b"POST / HTTP/1.1\r\nhost: localhost\r\ncontent-length: 10\r\n\r\nabc")
        .unwrap();
    assert!(limits::read_all(s).starts_with("HTTP/1.1 408"));
}

#[test]
fn idle_keep_alive_connection_is_closed() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            idle: limits::ms(300),
            ..Default::default()
        },
    );
    let mut s = limits::connect(port);
    s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n").unwrap();
    // One answer, then the server closes the idle connection (read_all returns at EOF).
    let got = limits::read_all(s);
    assert!(got.starts_with("HTTP/1.1 200") && got.ends_with("ok"));
}

#[test]
fn connections_past_the_cap_are_dropped() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            connections: 1,
            ..Default::default()
        },
    );
    let _held = limits::connect(port);
    // The held connection takes the only slot; the next is closed without an answer.
    let mut s = limits::connect(port);
    let _ = s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n");
    assert_eq!(limits::read_all(s), "");
}

#[cfg(unix)]
#[test]
fn request_past_the_queue_cap_is_503_at_once() {
    let public = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let port = limits::start_audited(
        public.path(),
        ListenLimits {
            workers: 1,
            queued: 1,
            ..Default::default()
        },
        Some(&log),
    );
    // One request holds the worker (blocked on `pipe`), one waits in the queue.
    let hold = std::thread::spawn(move || send(port, "GET", "/pipe", b""));
    std::thread::sleep(limits::ms(500));
    let wait = std::thread::spawn(move || send(port, "GET", "/pipe", b""));
    std::thread::sleep(limits::ms(300));
    let start = std::time::Instant::now();
    assert_eq!(send(port, "GET", "/", b"").0, 503);
    assert!(start.elapsed() < limits::ms(500));
    // The queued request gives up after the 1 s queue wait.
    assert_eq!(wait.join().unwrap().0, 503);
    assert_eq!(hold.join().unwrap().0, 500);
    // H70: a request refused before it runs writes no line; only the held one has an `end`.
    let text = std::fs::read_to_string(&log).unwrap();
    let ends: Vec<_> = text.lines().filter(|l| l.contains(r#""event":"end""#)).collect();
    assert_eq!(ends.len(), 1, "{text}");
    assert!(ends[0].ends_with(r#","method":"GET","path":"/pipe"}"#), "{text}");
}

/// Every worker can hold an instance at once: all of them blocked on `pipe` until the deadline
/// get 500, never 503 for want of an instance.
#[cfg(unix)]
#[test]
fn every_worker_gets_an_instance() {
    let public = tempfile::tempdir().unwrap();
    let workers = ListenLimits::default().workers;
    let port = limits::start(
        public.path(),
        ListenLimits {
            workers,
            ..Default::default()
        },
    );
    let threads: Vec<_> = (0..workers)
        .map(|_| std::thread::spawn(move || send(port, "GET", "/pipe", b"").0))
        .collect();
    for t in threads {
        assert_eq!(t.join().unwrap(), 500);
    }
}

#[test]
fn connection_is_closed_at_the_lifetime_cap() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            lifetime: limits::ms(500),
            ..Default::default()
        },
    );
    // Never read the answer: the server must still close the connection at the cap.
    let mut s = limits::connect(port);
    s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n").unwrap();
    let start = std::time::Instant::now();
    std::thread::sleep(limits::ms(800));
    assert!(limits::read_all(s).starts_with("HTTP/1.1 200"));
    assert!(start.elapsed() < limits::ms(2000));
}

/// H19: a handler that calls an upstream API: `/batch..` sends 8 GETs at once and answers with
/// their bodies in order; any other target is POSTed upstream with the request's body.
mod http {
    use super::*;
    use std::time::{Duration, Instant};

    const APP: &str = r#"fn main(req: Incoming, res: Outgoing, public: Dir, up: Http) -> Result<(), WebErr> {
        let t = req.target();
        if t.starts_with("/batch") {
            let mut rs: List<HttpRequest> = [];
            for i in 0..8 {
                rs.push(HttpRequest { method: "GET", path: t + "/" + i.to_str(), headers: [], body: "".to_bytes(), timeout_ms: 0 });
            }
            let mut out = "";
            for r in up.send_all(rs) {
                out = out + match r { Ok(r) => r.body.to_str(), Err(_) => "!" } + ";";
            }
            return res.send(200, [], [], out.to_bytes());
        }
        match up.send("POST", t, ["x-key: k"], req.body(), 0) {
            Ok(r) => res.send(r.status, [], [], r.body),
            Err(_) => res.send(502, [], [], "upstream failed".to_bytes()),
        }
    }"#;

    /// Serve `APP` granted `up` with POST, and `extra` flags; returns the server and its temp dir.
    pub fn start(up: &crate::upstream::Upstream, extra: &[&str]) -> (Kio, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app.kio");
        std::fs::write(&app, APP).unwrap();
        let public = dir.path().join("public");
        std::fs::create_dir(&public).unwrap();
        let grant = format!("up={}", up.grant);
        let mut flags = vec!["--http", grant.as_str(), "--http-methods", "up=POST"];
        flags.extend_from_slice(extra);
        (start_with(app.to_str().unwrap(), &public, &flags), dir)
    }

    pub fn timed(port: u16, target: &str) -> (u16, Vec<u8>, Duration) {
        let start = Instant::now();
        let (status, body) = send(port, "GET", target, b"");
        (status, body, start.elapsed())
    }
}

/// H19: each request calls the granted API with its own body; the audit log has the call on the
/// request's line, with H16's fields, and the grant in the header.
#[test]
fn a_handler_calls_an_api_per_request() {
    let up = upstream::start();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let (kio, _app) = http::start(&up, &["--audit", log.to_str().unwrap()]);
    for i in 0..3 {
        let body = format!("hi {i}");
        let (status, got) = send(kio.port, "POST", &format!("/api/{i}"), body.as_bytes());
        assert_eq!(
            (status, String::from_utf8(got).unwrap()),
            (200, format!("POST /api/{i} hi {i}"))
        );
    }
    assert_eq!(up.seen.lock().unwrap().len(), 3);
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let up_grant = (lines[0]["grants"].as_array().unwrap().iter())
        .find(|g| g["name"] == "up")
        .unwrap();
    assert_eq!(up_grant["kind"], "Http");
    assert_eq!(up_grant["target"], format!("{} methods=GET,POST", up.grant));
    // #164: 1,000 calls per request under `--listen`; `--calls` overrides (below).
    assert_eq!(lines[0]["limits"]["calls"], 1000);
    for req in 1..=3u64 {
        let call = (lines.iter())
            .find(|l| l["req"] == req && l["kind"] == "Http")
            .unwrap_or_else(|| panic!("no Http call for req {req}: {text}"));
        let i = req - 1;
        assert_eq!(call["method"], "send");
        assert_eq!(call["http"], "POST");
        assert_eq!(call["arg"], format!("/api/{i}"));
        assert_eq!(call["headers"], serde_json::json!(["x-key"]));
        assert_eq!((call["sent"].as_u64(), call["status"].as_u64()), (Some(4), Some(200)));
        assert_eq!(
            call["received"].as_u64(),
            Some(format!("POST /api/{i} hi {i}").len() as u64)
        );
        assert_eq!(call["result"], "ok");
    }
}

/// #164: `--calls` overrides the 1,000 default under `--listen`; the audit header shows it.
#[test]
fn calls_flag_overrides_the_listen_default() {
    let up = upstream::start();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let (kio, _app) = http::start(&up, &["--audit", log.to_str().unwrap(), "--calls", "7"]);
    assert_eq!(send(kio.port, "POST", "/api", b"x").0, 200);
    let text = std::fs::read_to_string(&log).unwrap();
    let head: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(head["limits"]["calls"], 7);
}

/// H19: 50 requests at once, each with a `send_all` of 8, all answered in order.
#[test]
fn fifty_concurrent_requests_each_send_eight() {
    let up = upstream::start();
    let (kio, _app) = http::start(&up, &[]);
    let port = kio.port;
    let threads: Vec<_> = (0..50)
        .map(|i| std::thread::spawn(move || send(port, "GET", &format!("/batch{i}"), b"")))
        .collect();
    let mut ok = 0;
    for (i, t) in threads.into_iter().enumerate() {
        match t.join().unwrap() {
            (200, body) => {
                let want: String = (0..8).map(|j| format!("GET /batch{i}/{j} ;")).collect();
                assert_eq!(String::from_utf8(body).unwrap(), want);
                ok += 1;
            }
            // Under load a request may wait past the queue wait and be told 503.
            (status, _) => assert_eq!(status, 503),
        }
    }
    assert!(ok >= 45, "only {ok} of 50 succeeded");
    assert_eq!(up.seen.lock().unwrap().len(), ok * 8);
}

/// H19: a request whose upstream never answers holds one worker until its deadline; others are
/// answered meanwhile.
#[test]
fn a_hanging_upstream_does_not_starve_other_requests() {
    let up = upstream::start();
    let (kio, _app) = http::start(&up, &["--timeout", "2"]);
    let port = kio.port;
    let hung = std::thread::spawn(move || http::timed(port, "/hang"));
    std::thread::sleep(std::time::Duration::from_millis(200));
    for i in 0..20 {
        let (status, body, took) = http::timed(port, &format!("/ok{i}"));
        assert_eq!((status, body), (200, format!("POST /ok{i} ").into_bytes()));
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }
    let (status, _, took) = hung.join().unwrap();
    assert_eq!(status, 500);
    assert!(took >= std::time::Duration::from_millis(1500), "{took:?}");
}

/// H24: a `send` still in flight at the request's deadline ends its run as a timeout (a 500),
/// never as `Err(Timeout)` to the handler (its 502): 50 requests, one outcome.
#[test]
fn an_upstream_call_at_the_deadline_is_a_500() {
    let up = upstream::start();
    let (kio, _app) = http::start(&up, &["--timeout", "1"]);
    let port = kio.port;
    // At most a worker each: a wave larger than the server's workers (two per core, 8 on a
    // 4-core CI runner) leaves the rest queued past the 1 s queue wait, rightly answered 503.
    let wave = ListenLimits::default().workers.min(10);
    for _ in 0..50usize.div_ceil(wave) {
        let wave: Vec<_> = (0..wave)
            .map(|_| std::thread::spawn(move || http::timed(port, "/hang")))
            .collect();
        for w in wave {
            let (status, body, _) = w.join().unwrap();
            assert_eq!(status, 500, "{}", String::from_utf8_lossy(&body));
        }
    }
}

/// H12: `--audit` with `--listen` writes one log: the header once, then each request's calls and
/// trailer, every line a whole JSON object carrying its request's number.
#[test]
fn audit_log_of_concurrent_requests() {
    let public = tempfile::tempdir().unwrap();
    std::fs::write(public.path().join("a.txt"), "hello").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_with(
        "../examples/serve/app.kio",
        public.path(),
        &["--audit", log.to_str().unwrap()],
    );
    let port = kio.port;
    let threads: Vec<_> = (0..3)
        .map(|_| std::thread::spawn(move || send(port, "GET", "/a.txt", b"")))
        .collect();
    for t in threads {
        assert_eq!(t.join().unwrap(), (200, b"hello".to_vec()));
    }
    // Since H18 a run ends, and writes its trailer, after its response is sent: wait for all three.
    let start = std::time::Instant::now();
    let text = loop {
        let text = std::fs::read_to_string(&log).unwrap();
        if text.matches(r#""event":"end""#).count() == 3 && text.ends_with('\n') {
            break text;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{text}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect();
    let head = &lines[0];
    assert_eq!(head["event"], "start");
    assert!(head.get("req").is_none());
    let grants: Vec<(&str, &str)> = (head["grants"].as_array().unwrap().iter())
        .map(|g| (g["name"].as_str().unwrap(), g["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(grants, [("public", "Dir"), ("req", "Incoming"), ("res", "Outgoing")]);
    assert_eq!(head["grants"][0]["target"], public.path().to_str().unwrap());
    assert_eq!(lines.iter().filter(|l| l["event"] == "start").count(), 1);
    let mut ends = Vec::new();
    for req in 1..=3u64 {
        let mine: Vec<_> = lines.iter().filter(|l| l["req"] == req).collect();
        let (end, calls) = mine.split_last().unwrap();
        assert_eq!(end["event"], "end");
        assert_eq!(end["outcome"], "ok");
        assert!(end["fuel_used"].as_u64().unwrap() > 0);
        assert_eq!(end["calls"].as_u64().unwrap() as usize, calls.len());
        assert!(end["io"].as_u64().unwrap() >= 5);
        for (i, c) in calls.iter().enumerate() {
            assert_eq!(
                (c["event"].as_str(), c["seq"].as_u64()),
                (Some("call"), Some(i as u64 + 1))
            );
        }
        assert!(calls.iter().any(|c| c["method"] == "read" && c["arg"] == "a.txt"));
        ends.push(*end);
    }
    assert_eq!(
        ends.len() + 1 + lines.iter().filter(|l| l["event"] == "call").count(),
        lines.len()
    );
}

/// H70: each request's `end` line names its method and its path, without the query, cut to 256
/// bytes; nothing else in the line moves.
#[test]
fn end_line_names_the_method_and_path() {
    let public = tempfile::tempdir().unwrap();
    std::fs::write(public.path().join("a.txt"), "hello").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_with(
        "../examples/serve/app.kio",
        public.path(),
        &["--audit", log.to_str().unwrap()],
    );
    let long = format!("/{}", "x".repeat(300));
    let sent = [
        ("GET", "/a.txt?token=s3cret".to_string()),
        ("POST", "/hello/%41b".to_string()),
        ("GET", format!("{long}?q=1")),
    ];
    // One at a time, so request N is the Nth sent.
    for (method, target) in &sent {
        send(kio.port, method, target, b"");
    }
    let start = std::time::Instant::now();
    let text = loop {
        let text = std::fs::read_to_string(&log).unwrap();
        if text.matches(r#""event":"end""#).count() == 3 && text.ends_with('\n') {
            break text;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{text}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let ends: Vec<&str> = text.lines().filter(|l| l.contains(r#""event":"end""#)).collect();
    let want = [
        r#","method":"GET","path":"/a.txt"}"#.to_string(),
        r#","method":"POST","path":"/hello/%41b"}"#.to_string(),
        format!(r#","method":"GET","path":"{}","truncated":true}}"#, &long[..256]),
    ];
    for (i, (end, want)) in ends.iter().zip(&want).enumerate() {
        assert!(
            end.starts_with(&format!(
                r#"{{"req":{},"peer":"127.0.0.1","event":"end","outcome":"ok","calls":"#,
                i + 1
            )),
            "{end}"
        );
        assert!(end.contains(r#","fuel_used":"#), "{end}");
        assert!(end.ends_with(want.as_str()), "{end}");
        assert!(!end.contains("s3cret") && !end.contains("q=1"), "{end}");
    }
}

/// H104: under `--listen` a command-line grant replaces the grants file's, and the audit header
/// says so.
#[test]
fn a_command_line_grant_replaces_the_files_under_listen() {
    let public = tempfile::tempdir().unwrap();
    std::fs::write(public.path().join("a.txt"), "hello").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path().join("app.grants");
    std::fs::write(&g, "--dir public=/nonexistent/h104\n").unwrap();
    let log = dir.path().join("audit.log");
    let public = format!("public={}", public.path().display());
    let kio = start_args(&[
        "run",
        "../examples/serve/app.kio",
        "--grants",
        g.to_str().unwrap(),
        "--dir",
        &public,
        "--listen",
        "127.0.0.1:0",
        "--audit",
        log.to_str().unwrap(),
    ]);
    assert_eq!(send(kio.port, "GET", "/a.txt", b""), (200, b"hello".to_vec()));
    let text = std::fs::read_to_string(&log).unwrap();
    let head: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(head["overrode"], serde_json::json!(["public"]));
}

/// H10: `Incoming` and `Outgoing` bind by type, so any parameter names serve.
#[test]
fn http_grants_bind_by_type() {
    let public = tempfile::tempdir().unwrap();
    let app = public
        .path()
        .join("..")
        .join(format!("bytype-{}.kio", std::process::id()));
    std::fs::write(
        &app,
        r#"fn main(request: Incoming, response: Outgoing, public: Dir) -> Result<(), WebErr> {
            response.send(200, [], [], request.target().to_bytes())
        }"#,
    )
    .unwrap();
    let kio = start_app(app.to_str().unwrap(), public.path());
    let got = send(kio.port, "GET", "/x", b"");
    std::fs::remove_file(&app).unwrap();
    assert_eq!(got, (200, b"/x".to_vec()));
}

/// H10: zero or two of either HTTP grant is refused at startup with a hint.
#[test]
fn wrong_http_grant_counts_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    for (i, (params, body)) in [
        (
            "a: Incoming, b: Incoming, res: Outgoing",
            "res.send(200, [], [], \"\".to_bytes())",
        ),
        ("req: Incoming", "Ok(())"),
        (
            "res: Outgoing, a: Incoming, b: Outgoing",
            "res.send(200, [], [], \"\".to_bytes())",
        ),
    ]
    .iter()
    .enumerate()
    {
        let app = dir.path().join(format!("bad{i}.kio"));
        std::fs::write(&app, format!("fn main({params}) -> Result<(), WebErr> {{ {body} }}")).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(["run", app.to_str().unwrap(), "--listen", "127.0.0.1:0"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{params}: {err}");
        assert!(err.contains("takes one Incoming and one Outgoing"), "{params}: {err}");
        assert!(
            err.contains("hint: write `fn main(request: Incoming, response: Outgoing, ..)`"),
            "{err}"
        );
    }
}

/// The status and body of `GET /` with the given `Host` header lines.
fn get_with_host(port: u16, host_lines: &str) -> (u16, String) {
    get_at("127.0.0.1".parse().unwrap(), port, host_lines)
}

fn get_at(ip: std::net::IpAddr, port: u16, host_lines: &str) -> (u16, String) {
    let mut s = TcpStream::connect((ip, port)).unwrap();
    s.write_all(format!("GET /hello/kio HTTP/1.1\r\n{host_lines}connection: close\r\n\r\n").as_bytes())
        .unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let status = raw.split(' ').nth(1).unwrap().parse().unwrap();
    (status, raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}

/// H11: on a loopback bind only local names, and names given with `--host`, are served.
#[test]
fn host_header_is_checked_on_a_loopback_bind() {
    let public = tempfile::tempdir().unwrap();
    let kio = start(public.path());
    for host in [
        "localhost",
        "LOCALHOST",
        "localhost:8080",
        "127.0.0.1",
        "127.0.0.1:9",
        "[::1]",
        "[::1]:80",
    ] {
        assert_eq!(get_with_host(kio.port, &format!("host: {host}\r\n")).0, 200, "{host}");
    }
    for host_lines in [
        "host: evil.example\r\n",
        "host: evil.example:8080\r\n",
        "host: localhost.evil.example\r\n",
        "host: localhost\r\nhost: localhost\r\n",
        "",
    ] {
        let (status, body) = get_with_host(kio.port, host_lines);
        // hyper itself may answer 400 to a missing Host; otherwise the check answers 421.
        if host_lines.is_empty() {
            assert!(status == 400 || status == 421, "{status}");
        } else {
            assert_eq!(status, 421, "{host_lines}");
            assert!(body.contains("`--host <name>`"), "{body}");
        }
    }
    drop(kio);
    let kio = start_with("../examples/serve/app.kio", public.path(), &["--host", "App.Example"]);
    assert_eq!(get_with_host(kio.port, "host: app.example:81\r\n").0, 200);
    assert_eq!(get_with_host(kio.port, "host: APP.EXAMPLE\r\n").0, 200);
    assert_eq!(get_with_host(kio.port, "host: localhost\r\n").0, 200);
    assert_eq!(get_with_host(kio.port, "host: evil.example\r\n").0, 421);
}

/// H11: a non-loopback bind serves any `Host` unless `--host` is given.
#[test]
fn host_header_is_unchecked_on_a_non_loopback_bind() {
    use kio_host::{Limits, Server};
    let ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and_then(|_| s.local_addr()))
        .map(|a| a.ip());
    // No routable address (offline sandbox): fall back to the wildcard, also non-loopback.
    let ip = ip
        .ok()
        .filter(|ip| !ip.is_loopback())
        .unwrap_or("0.0.0.0".parse().unwrap());
    // Connect to the bound address; the wildcard is reached through loopback.
    let ip = if ip.is_unspecified() {
        "127.0.0.1".parse().unwrap()
    } else {
        ip
    };
    let bind = if ip.is_loopback() {
        "0.0.0.0".parse().unwrap()
    } else {
        ip
    };
    let run = |hosts: Vec<String>| {
        let server = Server::new(
            vec![("app.kio".into(), r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> { res.send(200, [], [], "ok".to_bytes()) }"#.into())],
            Limits::web(),
        )
        .unwrap()
        .unwrap();
        let limits = ListenLimits {
            hosts,
            ..Default::default()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ =
                kio_host::listen::serve_with(server, vec![], (bind, 0).into(), limits, |a| tx.send(a.port()).unwrap());
        });
        rx.recv().unwrap()
    };
    let port = run(vec![]);
    assert_eq!(get_at(ip, port, "host: evil.example\r\n").0, 200);
    let port = run(vec!["app.example".into()]);
    assert_eq!(get_at(ip, port, "host: evil.example\r\n").0, 421);
    assert_eq!(get_at(ip, port, "host: app.example\r\n").0, 200);
}

/// H11: `--host` without `--listen` is a usage error with a hint.
#[test]
fn host_without_listen_is_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["run", "../examples/serve/app.kio", "--host", "app.example"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--host without --listen\n  hint: "), "{err}");
}

/// `kio run` on `src` with `args`; the exit code and stderr.
fn run_src(src: &str, args: &[&str]) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.kio");
    std::fs::write(&app, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .arg("run")
        .arg(&app)
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into())
}

/// H20: a program that fails to parse says so under `--listen`, not that `main` has the wrong shape.
#[test]
fn listen_reports_a_parse_error_first() {
    let src = "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {\n    res.send(200, [], [], \"x\".to_bytes()\n}\n";
    let (code, err) = run_src(src, &["--listen", "127.0.0.1:0"]);
    assert_eq!(code, Some(1));
    assert!(
        err.contains("app.kio:3:1: error: expected `)`\n  hint: a `(` is not closed"),
        "{err}"
    );
    assert!(!err.contains("--listen needs"), "{err}");
}

/// H21: a grant `main` does not take is refused at startup, as plain `kio run` refuses it.
#[test]
fn listen_refuses_an_unused_grant_before_binding() {
    let src = "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {\n    res.send(200, [], [], \"x\".to_bytes())\n}\n";
    let (code, err) = run_src(src, &["--listen", "127.0.0.1:0", "--kv", "counts=:memory:"]);
    assert_eq!(code, Some(1));
    assert!(
        err.contains(
            "error: grant `counts` is not a parameter of `main`\n  hint: grant only `main`'s parameters: req, res"
        ),
        "{err}"
    );
    assert!(!err.contains("listening on"), "{err}");
}

/// H18: `send` hands the response over at once and `main` runs on. `/slow` sends, then loops
/// until the 2 s deadline; `/count` sends, then adds 1 to `hits`; `/trap` sends, then traps;
/// `/none` never sends.
mod after_send {
    use super::*;
    use kio_host::listen::{serve_with, ListenLimits};
    use kio_host::{kv, open_dir, Limits, Server};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const APP: &str = r#"fn main(req: Incoming, res: Outgoing, public: Dir, store: Kv) -> Result<(), WebErr> {
        let t = req.target();
        if t == "/none" { return Ok(()); }
        if t == "/hits" {
            let n = match store.get("hits") { Ok(Some(b)) => b.to_str(), _ => "0" };
            return res.send(200, [], [], n.to_bytes());
        }
        res.send(200, [], [], "ok".to_bytes())?;
        if t == "/slow" { while true {} }
        if t == "/trap" { let xs: List<Int> = []; let x = xs[t.len()]; }
        if t == "/count" { let _n = store.add("hits", 1); }
        Ok(())
    }"#;

    /// Serve `APP` with `--audit`, a 2 s deadline and fuel enough to reach it; returns the server
    /// and the log's path.
    pub fn start(dir: &std::path::Path) -> (Kio, std::path::PathBuf) {
        let app = dir.join("app.kio");
        std::fs::write(&app, APP).unwrap();
        let log = dir.join("audit.log");
        // The log may not lie inside a granted Dir.
        let public = dir.join("public");
        std::fs::create_dir(&public).unwrap();
        let kio = start_with(
            app.to_str().unwrap(),
            &public,
            &[
                "--kv",
                "store=:memory:",
                "--timeout",
                "2",
                "--fuel",
                "1000000000000",
                "--audit",
                log.to_str().unwrap(),
            ],
        );
        (kio, log)
    }

    /// The trailer of request `req`, if it is in the log yet.
    pub fn end(log: &std::path::Path, req: u64) -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(log).unwrap();
        text.lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|l| l["event"] == "end" && l["req"] == req)
    }

    /// `f()` once it is `Some`, polling for up to 10 s.
    pub fn eventually<T>(mut f: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until `/hits` reads `want`.
    pub fn hits_reach(port: u16, want: &str) {
        eventually(|| (send(port, "GET", "/hits", b"").1 == want.as_bytes()).then_some(()));
    }

    /// `APP` in this process with `workers` workers; returns the port.
    pub fn serve_in_process(workers: usize) -> u16 {
        let limits = Limits {
            timeout_secs: 2,
            fuel: 1_000_000_000_000,
            ..Limits::web()
        };
        let mut server = Server::new(vec![("app.kio".into(), APP.into())], limits)
            .unwrap()
            .unwrap();
        server.grant_kvs(vec![("store".into(), Arc::new(kv::Store::memory(1 << 20)))]);
        let dir = tempfile::tempdir().unwrap();
        let dirs = vec![("public".to_string(), open_dir(dir.path()).unwrap())];
        let (tx, rx) = std::sync::mpsc::channel();
        let limits = ListenLimits {
            workers,
            ..Default::default()
        };
        std::thread::spawn(move || {
            let _dir = dir;
            let _ = serve_with(server, dirs, "127.0.0.1:0".parse().unwrap(), limits, |a| {
                tx.send(a.port()).unwrap()
            });
        });
        rx.recv().unwrap()
    }
}

/// The response arrives while `main` still runs: its trailer is written only at the 2 s deadline.
#[test]
fn send_answers_before_main_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (kio, log) = after_send::start(dir.path());
    let start = std::time::Instant::now();
    assert_eq!(send(kio.port, "GET", "/slow", b""), (200, b"ok".to_vec()));
    let answered = start.elapsed();
    assert!(
        after_send::end(&log, 1).is_none(),
        "main ended before the response arrived"
    );
    let end = after_send::eventually(|| after_send::end(&log, 1));
    let ended = start.elapsed();
    println!("response after {answered:?}, main ended after {ended:?}");
    assert!(answered < std::time::Duration::from_millis(500), "{answered:?}");
    assert!(ended >= std::time::Duration::from_millis(1500), "{ended:?}");
    // Stopped by the deadline after the send: audited; the client already has its answer.
    assert_eq!(
        (end["outcome"].as_str(), end["after_send"].as_u64()),
        (Some("error"), Some(0))
    );
}

/// Work done after `send` reaches a `Kv` a later request reads; the trailer counts that call.
#[test]
fn work_after_send_is_visible_to_a_later_request() {
    let dir = tempfile::tempdir().unwrap();
    let (kio, log) = after_send::start(dir.path());
    assert_eq!(send(kio.port, "GET", "/count", b""), (200, b"ok".to_vec()));
    after_send::hits_reach(kio.port, "1");
    let end = after_send::eventually(|| after_send::end(&log, 1));
    assert_eq!(end["outcome"], "ok");
    assert_eq!((end["calls"].as_u64(), end["after_send"].as_u64()), (Some(3), Some(1)));
    // `/hits` sends last: nothing after it.
    let end = after_send::eventually(|| after_send::end(&log, 2));
    assert_eq!(end["after_send"], 0);
}

/// A trap after `send`: the client has its 200, and the audit log has the error.
#[test]
fn trap_after_send_is_audited_and_the_client_got_200() {
    let dir = tempfile::tempdir().unwrap();
    let (kio, log) = after_send::start(dir.path());
    assert_eq!(send(kio.port, "GET", "/trap", b""), (200, b"ok".to_vec()));
    let end = after_send::eventually(|| after_send::end(&log, 1));
    assert_eq!(
        (end["outcome"].as_str(), end["after_send"].as_u64()),
        (Some("error"), Some(0))
    );
    assert_eq!(send(kio.port, "GET", "/", b"").0, 200);
}

/// A request that never sends is a 500 once `main` ends, as before H18, with no `after_send`.
#[test]
fn never_sent_is_a_500() {
    let dir = tempfile::tempdir().unwrap();
    let (kio, log) = after_send::start(dir.path());
    assert_eq!(send(kio.port, "GET", "/none", b""), (500, vec![]));
    let end = after_send::end(&log, 1).expect("the trailer is written before the 500");
    assert_eq!(end["outcome"], "ok");
    assert!(end.get("after_send").is_none());
}

/// Keep-alive: the next request on a connection does not wait for the last one's background
/// work, and 200 counting requests in turn on one connection all count.
#[test]
fn keep_alive_does_not_wait_for_background_work() {
    let dir = tempfile::tempdir().unwrap();
    let (kio, log) = after_send::start(dir.path());
    let start = std::time::Instant::now();
    assert_eq!(send_keep_alive(kio.port, &["/slow".into(), "/".into()]), [200, 200]);
    assert!(start.elapsed() < std::time::Duration::from_millis(1000));
    assert!(after_send::end(&log, 1).is_none());
    let paths: Vec<String> = (0..200).map(|_| "/count".into()).collect();
    assert!(send_keep_alive(kio.port, &paths).iter().all(|&s| s == 200));
    after_send::hits_reach(kio.port, "200");
}

/// H18 review: one connection has at most two runs alive. Three `/slow` in turn on a keep-alive
/// connection: two are answered at once and hold their workers to the 2 s deadline, the third
/// waits for the first to end; a second client finds the third worker free meanwhile.
#[test]
fn a_connection_holds_at_most_two_runs() {
    let port = after_send::serve_in_process(3);
    let start = std::time::Instant::now();
    let slow: Vec<String> = vec!["/slow".into(); 3];
    let client = std::thread::spawn(move || send_keep_alive_timed(port, &slow));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(send(port, "GET", "/", b""), (200, b"ok".to_vec()));
    assert!(
        start.elapsed() < std::time::Duration::from_millis(1000),
        "{:?}",
        start.elapsed()
    );
    let timed = client.join().unwrap();
    assert!(timed.iter().all(|(s, _)| *s == 200), "{timed:?}");
    assert!(timed[0].1 < std::time::Duration::from_millis(500), "{timed:?}");
    assert!(timed[1].1 < std::time::Duration::from_millis(500), "{timed:?}");
    assert!(timed[2].1 > std::time::Duration::from_millis(1200), "{timed:?}");
}

/// Background work holds its worker: with the only worker busy after `send`, the next request
/// waits and is 503 after the 1 s queue wait; once `main` ends, requests are served again.
#[test]
fn background_work_holds_its_worker() {
    let port = after_send::serve_in_process(1);
    let start = std::time::Instant::now();
    assert_eq!(send(port, "GET", "/slow", b""), (200, b"ok".to_vec()));
    assert_eq!(send(port, "GET", "/", b"").0, 503);
    assert!(start.elapsed() < std::time::Duration::from_millis(1800));
    std::thread::sleep(std::time::Duration::from_millis(2300).saturating_sub(start.elapsed()));
    assert_eq!(send(port, "GET", "/", b""), (200, b"ok".to_vec()));
}

/// A handler's failure text is the program's (an assert message): the operator's terminal gets
/// it as one escaped line (H30).
#[test]
fn request_failures_are_escaped() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.kio");
    let src = "fn main(req: Incoming, res: Outgoing) {\n  let mut b = \"\".to_bytes(); b.push(27);\n  assert(false, \"x\\nok: forged\\r\" + b.to_str() + \"[2J\");\n}\n";
    std::fs::write(&app, src).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["run", app.to_str().unwrap(), "--listen", "127.0.0.1:0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("listening on http://") {
        line.clear();
        assert!(stderr.read_line(&mut line).unwrap() > 0, "kio exited before listening");
    }
    let port: u16 = line.trim().rsplit(':').next().unwrap().parse().unwrap();
    let (status, _) = send(port, "GET", "/", b"");
    assert_eq!(status, 500);
    line.clear();
    stderr.read_line(&mut line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(line, "request failed: assertion failed: x\\nok: forged\\r\\u{1b}[2J\n");
}

/// H41: requests run on the worker threads, a fresh instance each, under their own limits.
/// `/spin` loops until a limit stops it; `/big` grows a string past 8 MB; others answer "ok".
mod pool {
    use kio_host::listen::{serve_with, ListenLimits};
    use kio_host::{Limits, Server};

    const APP: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        let t = req.target();
        let mut s = "ok";
        if t == "/spin" { while true {} }
        if t == "/big" { while s.len() < 16000000 { s = s + s; } }
        res.send(200, [], [], s.slice(0, 2).to_bytes())
    }"#;

    /// `APP` in this process under `limits` with `workers` workers; returns the port.
    pub fn serve(limits: Limits, workers: usize) -> u16 {
        let server = Server::new(vec![("app.kio".into(), APP.into())], limits)
            .unwrap()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let limits = ListenLimits {
            workers,
            ..Default::default()
        };
        std::thread::spawn(move || {
            let _ = serve_with(server, vec![], "127.0.0.1:0".parse().unwrap(), limits, |a| {
                tx.send(a.port()).unwrap()
            });
        });
        rx.recv().unwrap()
    }
}

/// Two of three workers spin until the 2 s deadline: four clients sending ten requests each, one
/// connection a request, are answered by the third meanwhile, and each spin ends as a 500 at its
/// deadline.
#[test]
fn spinning_handlers_hold_only_their_workers() {
    use std::time::{Duration, Instant};
    let limits = kio_host::Limits {
        timeout_secs: 2,
        fuel: 1_000_000_000_000,
        ..kio_host::Limits::web()
    };
    let port = pool::serve(limits, 3);
    let start = Instant::now();
    let spins: Vec<_> = (0..2)
        .map(|_| std::thread::spawn(move || send(port, "GET", "/spin", b"").0))
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    let clients: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(move || {
                (0..10)
                    .map(|_| {
                        let t = Instant::now();
                        (send(port, "GET", "/", b""), t.elapsed())
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    for c in clients {
        for (got, took) in c.join().unwrap() {
            assert_eq!(got, (200, b"ok".to_vec()));
            assert!(took < Duration::from_millis(1000), "{took:?}");
        }
    }
    assert!(start.elapsed() < Duration::from_millis(1900), "{:?}", start.elapsed());
    for s in spins {
        assert_eq!(s.join().unwrap(), 500);
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(1800) && took < Duration::from_secs(4),
        "{took:?}"
    );
}

/// One worker runs every request in turn, each in a fresh instance with its own fuel and memory:
/// a request out of fuel or over memory is a 500 and the next one works.
#[test]
fn one_worker_gives_each_request_its_own_limits() {
    let limits = kio_host::Limits {
        fuel: 10_000_000,
        memory: 8 << 20,
        ..kio_host::Limits::web()
    };
    let port = pool::serve(limits, 1);
    for _ in 0..3 {
        assert_eq!(send(port, "GET", "/spin", b""), (500, vec![]));
        assert_eq!(send(port, "GET", "/", b""), (200, b"ok".to_vec()));
        assert_eq!(send(port, "GET", "/big", b""), (500, vec![]));
        assert_eq!(send(port, "GET", "/", b""), (200, b"ok".to_vec()));
    }
}

/// Serve `src` in this process on `bind`, its audit log at `log`; the port, or `None` if `bind`
/// cannot be bound here (no IPv6).
fn serve_src_at(src: &str, bind: std::net::SocketAddr, log: &std::path::Path) -> Option<u16> {
    let mut server = kio_host::Server::new(vec![("app.kio".into(), src.into())], kio_host::Limits::web())
        .unwrap()
        .unwrap();
    server.audit(std::fs::File::create(log).unwrap(), vec![]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = kio_host::listen::serve_with(server, vec![], bind, ListenLimits::default(), |a| {
            tx.send(a.port()).unwrap()
        });
    });
    rx.recv().ok()
}

/// H64: `req.peer()` is the accepted socket's IP, no port: IPv4, IPv6 loopback, and an IPv4
/// client of a dual-stack bind shown as IPv4. Forged `X-Forwarded-For` and `Forwarded` headers
/// change nothing, and each of the request's audit lines carries the peer.
#[test]
fn peer_is_the_socket_address() {
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.send(200, [], [], req.peer().to_bytes())
    }"#;
    let dir = tempfile::tempdir().unwrap();
    let forged = "host: localhost\r\nx-forwarded-for: 203.0.113.9\r\nforwarded: for=203.0.113.9\r\n";
    let cases = [
        ("127.0.0.1:0", "127.0.0.1"),
        ("[::1]:0", "::1"),
        ("[::]:0", "127.0.0.1"),
    ];
    for (i, (bind, from)) in cases.into_iter().enumerate() {
        let log = dir.path().join(format!("audit{i}.log"));
        let Some(port) = serve_src_at(src, bind.parse().unwrap(), &log) else {
            assert!(bind.starts_with('['), "{bind} must bind");
            eprintln!("skipped {bind}: no IPv6 here");
            continue;
        };
        let ip: std::net::IpAddr = from.parse().unwrap();
        // A dual-stack bind is IPv6-only on some systems: then no IPv4 client reaches it. The
        // probe sends no request, so it makes no run.
        if TcpStream::connect((ip, port)).is_err() {
            eprintln!("skipped {bind} from {from}: not reachable here");
            continue;
        }
        assert_eq!(get_at(ip, port, forged), (200, from.to_string()), "{bind}");
        let start = std::time::Instant::now();
        let text = loop {
            let text = std::fs::read_to_string(&log).unwrap();
            if text.contains(r#""event":"end""#) && text.ends_with('\n') {
                break text;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "{text}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let mine: Vec<_> = lines.iter().filter(|l| l.get("req").is_some()).collect();
        assert_eq!(mine.len(), 3, "peer, send, end: {text}");
        assert!(mine.iter().all(|l| l["peer"] == from), "{text}");
    }
}

/// Start `kio run` on a program written to `dir` with `extra` after `--listen 127.0.0.1:0`.
fn start_src(dir: &std::path::Path, src: &str, extra: &[&str]) -> Kio {
    let app = dir.join("app.kio");
    std::fs::write(&app, src).unwrap();
    let app = app.to_str().unwrap();
    let mut args = vec!["run", app, "--listen", "127.0.0.1:0"];
    args.extend_from_slice(extra);
    start_args(&args)
}

/// The audit log at `log` once it holds `n` `end` lines, parsed.
fn wait_ends(log: &std::path::Path, n: usize) -> Vec<serde_json::Value> {
    let start = std::time::Instant::now();
    let text = loop {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        if text.matches(r#""event":"end""#).count() == n && text.ends_with('\n') {
            break text;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "{text}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

/// `n` bytes no chunk boundary repeats: byte `i` is `(i * 7 + i / 251) % 256`.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + i / 251) % 256) as u8).collect()
}

/// The `.kio-body-` entries of the system temp directory (H74's spools, if any had a name).
fn spool_entries() -> Vec<String> {
    let list = || -> Vec<String> {
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".kio-body-"))
            .collect()
    };
    // A name seen once is a spool of another test between its open and its unlink; one still
    // there 100 ms later would be a leak.
    let first = list();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let mut names: Vec<String> = list().into_iter().filter(|n| first.contains(n)).collect();
    names.sort();
    names
}

/// H74: hashes the body in 1 MB ranges, then reads at and past its end; answers
/// `len tail_bytes sha256`.
const HASHER: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
    let n = req.body_len();
    let mut h = Sha256::new();
    let mut off = 0;
    while off < n { h = h.update(req.body_range(off, 1048576)); off += 1048576; }
    let tail = req.body_range(n, 1).len() + req.body_range(n + 1, 1048576).len();
    res.send(200, [], [], (n.to_str() + " " + tail.to_str() + " " + h.finish().to_hex()).to_bytes())
}"#;

/// H74: reads the body in 1 MB ranges without hashing; answers `len chunks`.
const RANGES: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
    let n = req.body_len();
    let mut off = 0;
    let mut chunks = 0;
    while off < n { chunks += req.body_range(off, 1048576).len(); off += 1048576; }
    res.send(200, [], [], (n.to_str() + " " + chunks.to_str()).to_bytes())
}"#;

/// H74: a 25 MB `PUT` under `--body-mb 32`, read in 1 MB ranges, hashes to the bytes sent; the
/// guest never held more than a chunk (peak memory under 8 MB); ranges at and past the end are
/// empty and charge nothing; the audit lines carry `offset` and `len`; the start line's limits
/// show the cap.
#[test]
fn a_spooled_body_is_read_in_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(
        dir.path(),
        HASHER,
        &[
            "--body-mb",
            "32",
            "--fuel",
            "3000000000",
            "--audit",
            log.to_str().unwrap(),
        ],
    );
    let body = pattern(25 << 20);
    let (status, got) = send(kio.port, "PUT", "/files", &body);
    let hex = lang::digest::to_hex(&lang::digest::sha256(&body));
    assert_eq!(
        (status, String::from_utf8(got).unwrap()),
        (200, format!("26214400 0 {hex}"))
    );
    let lines = wait_ends(&log, 1);
    assert_eq!(lines[0]["limits"]["body"], 32 << 20);
    let defaults = ListenLimits::default();
    assert_eq!(lines[0]["limits"]["spool"], defaults.spool_budget(32 << 20));
    // H75 review H1: responses have a budget of their own, the same size.
    assert_eq!(lines[0]["limits"]["spool_out"], defaults.spool_budget(32 << 20));
    assert_eq!(
        defaults.spool_budget(32 << 20),
        (defaults.workers + defaults.queued) as u64 * (32 << 20)
    );
    let end = lines.last().unwrap();
    assert_eq!(end["outcome"], "ok");
    // The body's bytes once, and the 75-byte response `send` charges.
    assert_eq!(end["io"], (25 << 20) + 75);
    assert!(end["peak_memory"].as_u64().unwrap() < 8 << 20, "{end}");
    println!(
        "25 MB in 1 MB ranges: peak_memory {} fuel_used {}",
        end["peak_memory"], end["fuel_used"]
    );
    let ranges: Vec<&serde_json::Value> = lines.iter().filter(|l| l["method"] == "body_range").collect();
    assert_eq!(ranges.len(), 27);
    for (i, r) in ranges[..25].iter().enumerate() {
        assert_eq!(
            (&r["offset"], &r["len"], &r["bytes"]),
            (&json(i << 20), &json(1 << 20), &json(1 << 20))
        );
    }
    assert_eq!(
        (&ranges[25]["offset"], &ranges[25]["bytes"]),
        (&json(25 << 20), &json(0))
    );
    assert_eq!(
        (&ranges[26]["offset"], &ranges[26]["bytes"]),
        (&json((25 << 20) + 1), &json(0))
    );
    let len = lines.iter().find(|l| l["method"] == "body_len").unwrap();
    assert_eq!((&len["bytes"], &len["result"]), (&json(0), &json("ok")));
}

fn json(v: impl Into<serde_json::Value>) -> serde_json::Value {
    v.into()
}

/// H74: a body over the cap is 413 before `main` runs and writes no audit line: 2 MB under the
/// default (1 MB), as before; under `--body-mb 2`, one byte over.
#[test]
fn a_body_over_the_cap_is_413_before_main() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(dir.path(), RANGES, &["--audit", log.to_str().unwrap()]);
    assert_eq!(send(kio.port, "PUT", "/files", &pattern(2 << 20)).0, 413);
    assert_eq!(send(kio.port, "GET", "/files", b"").0, 200);
    let lines = wait_ends(&log, 1);
    assert!(lines.iter().all(|l| l["req"].is_null() || l["req"] == 1), "{lines:?}");
    assert_eq!(lines.last().unwrap()["method"], "GET");
    drop(kio);
    let kio = start_src(dir.path(), RANGES, &["--body-mb", "2"]);
    assert_eq!(send(kio.port, "PUT", "/files", &pattern((2 << 20) + 1)).0, 413);
    assert_eq!(
        send(kio.port, "PUT", "/files", &pattern(2 << 20)),
        (200, b"2097152 2097152".to_vec())
    );
}

/// H74: `body()` on a body over 10 MB stops the run (500, `outcome` `error`, the call line
/// refused); on 9 MB it returns the body.
#[test]
fn body_over_ten_megabytes_is_a_500() {
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.send(200, [], [], req.body().len().to_str().to_bytes())
    }"#;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(dir.path(), src, &["--body-mb", "16", "--audit", log.to_str().unwrap()]);
    assert_eq!(send(kio.port, "PUT", "/files", &pattern(12 << 20)).0, 500);
    assert_eq!(
        send(kio.port, "PUT", "/files", &pattern(9 << 20)),
        (200, b"9437184".to_vec())
    );
    let lines = wait_ends(&log, 2);
    let ends: Vec<&serde_json::Value> = lines.iter().filter(|l| l["event"] == "end").collect();
    assert_eq!(
        (&ends[0]["outcome"], &ends[1]["outcome"]),
        (&json("error"), &json("ok"))
    );
    let bodies: Vec<&serde_json::Value> = lines.iter().filter(|l| l["method"] == "body").collect();
    assert_eq!(
        (&bodies[0]["result"], &bodies[0]["bytes"]),
        (&json("stopped:error"), &json(0))
    );
    assert_eq!(
        (&bodies[1]["result"], &bodies[1]["bytes"]),
        (&json("ok"), &json(9 << 20))
    );
}

/// H74: `len` over 10 MB or a negative argument stops the run before the host is called: 500,
/// `outcome` `error`, no `body_range` line.
#[test]
fn body_range_arguments_out_of_range_are_a_500() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        let len = if req.target() == "/big" { 10485761 } else { 1 };
        let off = if req.target() == "/neg" { 0 - req.body_len() } else { 0 };
        res.send(200, [], [], req.body_range(off, len).to_hex().to_bytes())
    }"#;
    let kio = start_src(dir.path(), src, &["--audit", log.to_str().unwrap()]);
    assert_eq!(send(kio.port, "PUT", "/big", b"abc").0, 500);
    assert_eq!(send(kio.port, "PUT", "/neg", b"abc").0, 500);
    assert_eq!(send(kio.port, "PUT", "/ok", b"abc"), (200, b"61".to_vec()));
    let lines = wait_ends(&log, 3);
    let ends: Vec<&serde_json::Value> = lines.iter().filter(|l| l["event"] == "end").collect();
    assert_eq!(
        ends.iter().map(|e| e["outcome"].as_str().unwrap()).collect::<Vec<_>>(),
        ["error", "error", "ok"]
    );
    assert_eq!(lines.iter().filter(|l| l["method"] == "body_range").count(), 1);
}

/// H74: `--body-mb` takes 1 to 1024, under `--listen` only.
#[test]
fn body_mb_flag_is_checked() {
    for v in ["0", "1025", "-1", "x"] {
        let (code, err) = run_src(RANGES, &["--listen", "127.0.0.1:0", "--body-mb", v]);
        assert_eq!(code, Some(2), "{v}: {err}");
        assert!(err.contains(&format!("--body-mb {v}: 1 to 1024\n  hint: ")), "{err}");
    }
    let (code, err) = run_src("fn main() -> Int { 1 }", &["--body-mb", "4"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("--body-mb without --listen\n  hint: "), "{err}");
    // `kio check --grants` accepts it with `--listen`.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.kio"), RANGES).unwrap();
    std::fs::write(dir.path().join("grants"), "--listen 127.0.0.1:0\n--body-mb 64\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["check", "app.kio", "--grants", "grants"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
}

/// H74: the spool is unlinked as it is made: no entry in the temp directory while a run holds a
/// 2 MB body, and none after the server is killed mid-way.
#[test]
fn the_spool_has_no_name_while_a_run_holds_it() {
    let src = r#"fn main(req: Incoming, res: Outgoing, c: Clock) -> Result<(), WebErr> {
        let n = req.body_len();
        c.sleep_ms(800);
        res.send(200, [], [], req.body_range(0, n).len().to_str().to_bytes())
    }"#;
    let dir = tempfile::tempdir().unwrap();
    let kio = start_src(dir.path(), src, &["--body-mb", "4", "--clock", "c"]);
    let before = spool_entries();
    let port = kio.port;
    let first = std::thread::spawn(move || send(port, "PUT", "/files", &pattern(2 << 20)));
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(spool_entries(), before);
    assert_eq!(first.join().unwrap(), (200, b"2097152".to_vec()));
    // A second run killed while it sleeps on its body.
    let second = std::thread::spawn(move || send(port, "PUT", "/files", &pattern(3 << 20)));
    std::thread::sleep(std::time::Duration::from_millis(400));
    drop(kio);
    let _ = second.join();
    assert_eq!(spool_entries(), before);
}

/// H74: `--io 1` stops the second 1 MB range of a 3 MB body: 500, the line `stopped:io`.
#[test]
fn io_stops_the_second_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(
        dir.path(),
        RANGES,
        &["--body-mb", "4", "--io", "1", "--audit", log.to_str().unwrap()],
    );
    assert_eq!(send(kio.port, "PUT", "/files", &pattern(3 << 20)).0, 500);
    let lines = wait_ends(&log, 1);
    let ranges: Vec<&serde_json::Value> = lines.iter().filter(|l| l["method"] == "body_range").collect();
    assert_eq!(ranges.len(), 2);
    assert_eq!(
        (&ranges[0]["result"], &ranges[0]["bytes"]),
        (&json("ok"), &json(1 << 20))
    );
    assert_eq!(
        (&ranges[1]["result"], &ranges[1]["offset"], &ranges[1]["bytes"]),
        (&json("stopped:io"), &json(1 << 20), &json(1 << 20))
    );
    assert_eq!(lines.last().unwrap()["outcome"], "error");
}

/// `src` served in this process under `limits` and `listen`; the port.
fn serve_src_with(src: &str, limits: kio_host::Limits, listen: ListenLimits) -> u16 {
    let server = kio_host::Server::new(vec![("app.kio".into(), src.into())], limits)
        .unwrap()
        .unwrap();
    serve_server(server, listen)
}

/// Serve `server` in this process under `listen`; the port.
fn serve_server(server: kio_host::Server, listen: ListenLimits) -> u16 {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let bind = "127.0.0.1:0".parse().unwrap();
        let _ = kio_host::listen::serve_with(server, vec![], bind, listen, |a| tx.send(a.port()).unwrap());
    });
    rx.recv().unwrap()
}

/// A `PUT /files` declaring `declared` bytes, with `first` sent at once; `finish` sends the
/// rest. The response is the status, its head and its body.
struct Slow(TcpStream);

impl Slow {
    fn start(port: u16, declared: usize, first: &[u8]) -> Slow {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
        write!(
            s,
            "PUT /files HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {declared}\r\n\r\n"
        )
        .unwrap();
        s.write_all(first).unwrap();
        Slow(s)
    }

    fn finish(mut self, rest: &[u8]) -> (u16, String, Vec<u8>) {
        let _ = self.0.write_all(rest);
        let mut raw = Vec::new();
        let _ = self.0.read_to_end(&mut raw);
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("no response head") + 4;
        let head = String::from_utf8(raw[..split].to_vec()).unwrap().to_ascii_lowercase();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, head, raw[split..].to_vec())
    }
}

/// H74 review M1 and L1, in one process so the spool count is this test's alone. The budget is
/// `(workers + queued) x body`: here one worker, no queue, 2 MB bodies, so 2 MB of spool. Two
/// clients each hold 1.25 MB less a byte (about 1 MB spooled each, within the budget); the first
/// to finish would pass it and is 503 with `retry-after`, nothing more written; its spool is
/// released at once, so the second finishes and runs; after its run the count is 0 and a fresh
/// upload succeeds once the worker is free. Then a declared `content-length` far over the cap is 413 before the body is
/// read (16 bytes sent, no 10 s wait) and spools nothing.
#[test]
fn spooled_bodies_stay_under_the_budget_and_a_declared_length_is_checked_first() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let limits = kio_host::Limits {
        body: 2 << 20,
        ..kio_host::Limits::web()
    };
    let listen = ListenLimits {
        workers: 1,
        queued: 0,
        ..ListenLimits::default()
    };
    assert_eq!(listen.spool_budget(limits.body), 2 << 20);
    let port = serve_src_with(RANGES, limits, listen);
    let n = (5 << 20) / 4;
    let body = pattern(n);
    let a = Slow::start(port, n, &body[..n - 1]);
    let b = Slow::start(port, n, &body[..n - 1]);
    std::thread::sleep(std::time::Duration::from_millis(600));
    let held = kio_host::spooled_bytes();
    assert!(held > (3 << 20) / 2 && held <= 2 << 20, "{held}");
    let (status, head, _) = a.finish(&body[n - 1..]);
    assert_eq!(status, 503, "{head}");
    assert!(head.contains("retry-after: 1\r\n"), "{head}");
    let (status, _, got) = b.finish(&body[n - 1..]);
    assert_eq!((status, String::from_utf8(got).unwrap()), (200, format!("{n} {n}")));
    let start = std::time::Instant::now();
    while kio_host::spooled_bytes() != 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{}",
            kio_host::spooled_bytes()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // H106: b's run drops its spool before its thread frees the one worker, and with no queue a
    // request in between is 503. The spool is free, so a 503 now can only be the worker: retry,
    // as `retry-after` says, until it is free.
    let start = std::time::Instant::now();
    let mut got = send(port, "PUT", "/files", &body);
    while got.0 == 503 && start.elapsed() < std::time::Duration::from_secs(5) {
        assert_eq!(kio_host::spooled_bytes(), 0);
        std::thread::sleep(std::time::Duration::from_millis(10));
        got = send(port, "PUT", "/files", &body);
    }
    assert_eq!(got, (200, format!("{n} {n}").into_bytes()));
    // L1: the declared length is checked before any frame.
    let start = std::time::Instant::now();
    let (status, _, _) = Slow::start(port, 10 << 30, &body[..16]).finish(b"");
    assert_eq!(status, 413);
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    // The PUT before it releases its spool just after its response is sent.
    let start = std::time::Instant::now();
    while kio_host::spooled_bytes() != 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{}",
            kio_host::spooled_bytes()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The in-process tests that spool hold this: `spooled_bytes` is the process's count.
static SPOOLS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// H75: `GET /` streams `big.bin` in 1 MB `read_range`/`write` pieces; the guest holds one at a
/// time.
const DOWNLOAD: &str = r#"fn main(req: Incoming, res: Outgoing, files: Dir) -> Result<(), WebErr> {
    let size = match files.stat("big.bin") { Ok(st) => st.size, Err(_) => { return res.send(404, [], [], "".to_bytes()); } };
    let piece = match req.target() { "/half" => 1572864, _ => 1048576 };
    res.begin(200, ["content-type"], ["application/octet-stream"])?;
    let mut off = 0;
    while off < size {
        match files.read_range("big.bin", off, piece) { Ok(b) => { res.write(b)?; } Err(_) => { return Err(WebErr::Invalid); } }
        off += piece;
    }
    res.end()
}"#;

/// H75: echoes the request body in 1 MB pieces.
const ECHO_PIECES: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
    res.begin(200, ["content-type"], ["application/octet-stream"])?;
    let n = req.body_len();
    let mut off = 0;
    while off < n { res.write(req.body_range(off, 1048576))?; off += 1048576; }
    res.end()
}"#;

/// One request on a fresh connection; the status, the head (lowercased) and the body.
fn fetch(port: u16, method: &str, target: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    Slow::start_at(port, method, target, body.len(), body).finish(b"")
}

impl Slow {
    /// `Slow::start` for any method and target.
    fn start_at(port: u16, method: &str, target: &str, declared: usize, first: &[u8]) -> Slow {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
        write!(
            s,
            "{method} {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {declared}\r\n\r\n"
        )
        .unwrap();
        s.write_all(first).unwrap();
        Slow(s)
    }
}

/// H75: a 25 MB file served in 1 MB pieces under `--memory 8` is byte-identical, with its
/// `content-length`; the guest's peak stays under the limit (today's `Dir.read` of it is
/// `TooLarge`, and a 9 MB one failed under `--memory 8` after the host read it); `--io` is
/// charged twice its size; the audit has a `write` line a piece and `end` with the total; no
/// spool has a name.
#[test]
fn a_spooled_response_is_served_in_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    std::fs::create_dir(&files).unwrap();
    let body = pattern(25 << 20);
    std::fs::write(files.join("big.bin"), &body).unwrap();
    let log = dir.path().join("audit.log");
    let files = format!("files={}", files.display());
    let kio = start_src(
        dir.path(),
        DOWNLOAD,
        &[
            "--dir",
            &files,
            "--memory",
            "8",
            "--fuel",
            "3000000000",
            "--audit",
            log.to_str().unwrap(),
        ],
    );
    let (status, head, got) = fetch(kio.port, "GET", "/", b"");
    assert_eq!(status, 200, "{head}");
    assert!(head.contains("content-length: 26214400\r\n"), "{head}");
    assert!(head.contains("content-type: application/octet-stream\r\n"), "{head}");
    assert!(got == body, "{} bytes", got.len());
    let lines = wait_ends(&log, 1);
    let end = lines.last().unwrap();
    assert_eq!(end["outcome"], "ok");
    assert_eq!(end["io"], 2 * (25 << 20));
    assert_eq!(end["after_send"], 0);
    assert!(end["peak_memory"].as_u64().unwrap() < 8 << 20, "{end}");
    println!(
        "25 MB served in 1 MB pieces: peak_memory {} fuel_used {}",
        end["peak_memory"], end["fuel_used"]
    );
    let writes: Vec<&serde_json::Value> = lines.iter().filter(|l| l["method"] == "write").collect();
    assert_eq!(writes.len(), 25);
    assert!(
        writes.iter().all(|w| w["bytes"] == 1 << 20 && w["result"] == "ok"),
        "{writes:?}"
    );
    let fin = lines.iter().find(|l| l["method"] == "end").unwrap();
    assert_eq!((&fin["total"], &fin["result"]), (&json(25 << 20), &json("ok")));
    assert_eq!(lines.iter().find(|l| l["method"] == "begin").unwrap()["result"], "ok");
    assert_eq!(spool_entries(), Vec::<String>::new());
}

/// H75: `main` returning after `begin` sends what was begun; the misuses are the errors the
/// program sees (`write` before `begin` invalid, `send` and `begin` after `begin` already-sent)
/// and `end` twice is already-sent on its audit line.
#[test]
fn main_returning_after_begin_sends_and_misuse_is_reported() {
    let src = r#"fn show(r: Result<(), WebErr>) -> Str {
        match r { Ok(_) => "ok", Err(WebErr::AlreadySent) => "already-sent", Err(WebErr::Invalid) => "invalid" }
    }
    fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        if req.target() == "/twice" {
            res.begin(200, [], [])?;
            res.write("x".to_bytes())?;
            res.end()?;
            return res.end();
        }
        let early = res.write("x".to_bytes());
        res.begin(200, [], [])?;
        let sent = res.send(200, [], [], "x".to_bytes());
        let again = res.begin(200, [], []);
        res.write((show(early) + " " + show(sent) + " " + show(again)).to_bytes())
    }"#;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(dir.path(), src, &["--audit", log.to_str().unwrap()]);
    assert_eq!(
        send(kio.port, "GET", "/", b""),
        (200, b"invalid already-sent already-sent".to_vec())
    );
    assert_eq!(send(kio.port, "GET", "/twice", b""), (200, b"x".to_vec()));
    let lines = wait_ends(&log, 2);
    let ends: Vec<&serde_json::Value> = lines.iter().filter(|l| l["method"] == "end").collect();
    assert_eq!(ends.len(), 2);
    assert_eq!((&ends[0]["result"], &ends[0]["total"]), (&json("ok"), &json(1)));
    assert_eq!(ends[1]["result"], "already-sent");
    // The first run never called `end`: the response went out at its return, and its trailer
    // says so as `end` would (review L2); `main` returned `Err` (already-sent) in the second,
    // after the hand-off: `failed`, the response sent.
    assert!(lines
        .iter()
        .any(|l| l["event"] == "end" && l["outcome"] == "ok" && l["after_send"] == 0 && l["total"] == 33));
    assert!(lines
        .iter()
        .any(|l| l["event"] == "end" && l["outcome"] == "failed" && l["after_send"] == 1));
}

/// H75: a trap after two `write`s is a 500 with none of the body; `--io` reached at a `write`
/// stops the run before `end` and the client gets a 500 (the `write` line says `stopped:io`).
#[test]
fn a_failure_after_begin_sends_nothing() {
    let trap = r#"fn main(req: Incoming, res: Outgoing) -> Int {
        let r = res.begin(200, [], []);
        let a = res.write("first ".to_bytes());
        let b = res.write("second".to_bytes());
        let xs: List<Int> = [];
        xs[1]
    }"#;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let kio = start_src(dir.path(), trap, &["--audit", log.to_str().unwrap()]);
    assert_eq!(send(kio.port, "GET", "/", b""), (500, vec![]));
    let lines = wait_ends(&log, 1);
    assert_eq!(lines.last().unwrap()["outcome"], "error");
    assert!(lines.last().unwrap()["after_send"].is_null());
    drop(kio);
    // A 3 MB file in 1.5 MB pieces under `--io 2`: the first read (1.5 MB) passes, its write
    // (3 MB) does not.
    let files = dir.path().join("files");
    std::fs::create_dir(&files).unwrap();
    std::fs::write(files.join("big.bin"), pattern(3 << 20)).unwrap();
    let files = format!("files={}", files.display());
    let log = dir.path().join("io.log");
    let kio = start_src(
        dir.path(),
        DOWNLOAD,
        &["--dir", &files, "--io", "2", "--audit", log.to_str().unwrap()],
    );
    assert_eq!(send(kio.port, "GET", "/half", b""), (500, vec![]));
    let lines = wait_ends(&log, 1);
    let write = lines.iter().find(|l| l["method"] == "write").unwrap();
    assert_eq!(
        (&write["bytes"], &write["result"]),
        (&json(1572864), &json("stopped:io"))
    );
    assert!(lines.iter().all(|l| l["method"] != "end"));
    assert_eq!(lines.last().unwrap()["outcome"], "error");
    assert_eq!(spool_entries(), Vec::<String>::new());
}

/// H75: a client reading slowly gets all 25 MB after the run ended (the audit `end` line is
/// written while the client still reads) and holds no worker: with one worker and no queue,
/// another request is answered at once while the first still drains. The spool is released when
/// the body is drained.
#[test]
fn a_slow_client_drains_after_the_run_and_holds_no_worker() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.log");
    let mut server = kio_host::Server::new(
        vec![("app.kio".into(), ECHO_PIECES.into())],
        kio_host::Limits {
            body: 64 << 20,
            fuel: 3_000_000_000,
            ..kio_host::Limits::web()
        },
    )
    .unwrap()
    .unwrap();
    server.audit(std::fs::File::create(&log).unwrap(), vec![]).unwrap();
    let port = serve_server(
        server,
        // One queued: the `end` line is written before the run frees its worker, so a request
        // sent in that gap waits for it rather than being refused as busy (as in the H75 tests).
        ListenLimits {
            workers: 1,
            queued: 1,
            ..ListenLimits::default()
        },
    );
    let body = pattern(25 << 20);
    let mut s = Slow::start_at(port, "PUT", "/", body.len(), &body).0;
    // The head, then the first piece; the run ended as it was handed off.
    let mut got = Vec::new();
    let mut buf = vec![0u8; 1 << 20];
    while got.windows(4).position(|w| w == b"\r\n\r\n").is_none() {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0);
        got.extend_from_slice(&buf[..n]);
    }
    let lines = wait_ends(&log, 1);
    assert_eq!(
        (&lines.last().unwrap()["outcome"], &lines.last().unwrap()["method"]),
        (&json("ok"), &json("PUT"))
    );
    assert!(
        kio_host::spooled_bytes() >= (25 << 20) - (1 << 20),
        "{}",
        kio_host::spooled_bytes()
    );
    // The one worker is free: an empty echo runs while 25 MB wait for this client.
    let start = std::time::Instant::now();
    assert_eq!(send(port, "PUT", "/", b"").0, 200);
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    // Then the rest, a megabyte at a time with a pause: slower than the run.
    loop {
        let n = s.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let split = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let head = String::from_utf8_lossy(&got[..split]).to_ascii_lowercase();
    assert!(
        head.starts_with("http/1.1 200") && head.contains("content-length: 26214400\r\n"),
        "{head}"
    );
    assert!(got[split..] == body, "{} bytes", got.len() - split);
    let start = std::time::Instant::now();
    while kio_host::spooled_bytes() != 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{}",
            kio_host::spooled_bytes()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(spool_entries(), Vec::<String>::new());
}

/// H75: a client that takes no bytes of a draining spooled response for `drain_idle` is cut
/// (here 300 ms; `DRAIN_IDLE` 10 s), its spool released; the server goes on serving.
#[test]
fn a_stalled_drain_is_cut_after_drain_idle() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let port = serve_src_with(
        ECHO_PIECES,
        kio_host::Limits {
            body: 64 << 20,
            fuel: 3_000_000_000,
            ..kio_host::Limits::web()
        },
        ListenLimits {
            workers: 1,
            queued: 0,
            drain_idle: std::time::Duration::from_millis(300),
            ..ListenLimits::default()
        },
    );
    let body = pattern(25 << 20);
    let mut s = Slow::start_at(port, "PUT", "/", body.len(), &body).0;
    let mut head = [0u8; 16];
    s.read_exact(&mut head).unwrap();
    assert_eq!(&head[..12], b"HTTP/1.1 200");
    // Stall: the kernel's buffers fill, the server takes no more pieces, and the connection is
    // cut after `drain_idle` without progress.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let start = std::time::Instant::now();
    let mut rest = Vec::new();
    let _ = s.read_to_end(&mut rest);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert!(rest.len() < 25 << 20, "{} bytes", rest.len());
    let start = std::time::Instant::now();
    while kio_host::spooled_bytes() != 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{}",
            kio_host::spooled_bytes()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(send(port, "PUT", "/", b"abc"), (200, b"abc".to_vec()));
}

/// H75 review H1: a `PUT` answers its body's length; any other method writes as many 1 MB
/// pieces as its body has bytes.
const GEN: &str = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
    if req.method() == "PUT" { return res.send(200, [], [], req.body_len().to_str().to_bytes()); }
    res.begin(200, [], [])?;
    let mut i = 0;
    while i < req.body_len() { res.write("x".repeat(1048576).to_bytes())?; i += 1; }
    res.end()
}"#;

/// `GEN` served with one worker, no queue and `body` bytes a request: each spool budget is
/// `body`.
fn serve_gen(body: usize, listen: ListenLimits) -> u16 {
    let limits = kio_host::Limits {
        body,
        fuel: 3_000_000_000,
        ..kio_host::Limits::web()
    };
    serve_src_with(
        GEN,
        limits,
        ListenLimits {
            workers: 1,
            queued: 0,
            ..listen
        },
    )
}

/// Wait until no spool holds a byte.
fn spools_released() {
    let start = std::time::Instant::now();
    while kio_host::spooled_bytes() != 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{}",
            kio_host::spooled_bytes()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// H75 review H1: a response past the responses' budget (one worker, one queued, 1 MB bodies: 2
/// MB) is 503 with `retry-after`, the run stopped, nothing held after; one that fits in memory
/// is sent. The 503 goes out before the stopped run frees its worker, so the next request waits
/// in the queue for it rather than being refused as busy.
#[test]
fn a_response_spool_past_its_budget_is_503() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let limits = kio_host::Limits {
        body: 1 << 20,
        fuel: 3_000_000_000,
        ..kio_host::Limits::web()
    };
    let listen = ListenLimits {
        workers: 1,
        queued: 1,
        ..ListenLimits::default()
    };
    assert_eq!(listen.spool_budget(limits.body), 2 << 20);
    let port = serve_src_with(GEN, limits, listen);
    let (status, head, got) = fetch(port, "POST", "/", b"xxx");
    assert_eq!((status, got.len()), (503, 0), "{head}");
    assert!(head.contains("retry-after: 1\r\n"), "{head}");
    spools_released();
    let (status, _, got) = fetch(port, "POST", "/", b"x");
    assert_eq!((status, got.len()), (200, 1 << 20));
    assert_eq!(spool_entries(), Vec::<String>::new());
}

/// H75 review H1: a client that keeps reading, about 1 MB/s, takes pieces far more often than
/// `drain_idle`, but the drain ends at hand-off + `drain_idle` + bytes / `drain_rate` however
/// steadily it reads: here 10 s + 40 MB at 4 MB/s, so 20 s (`MIN_DRAIN_RATE`, 256 KB/s, allows
/// 170 s); its spool is then released. Only the rate rule can cut it before 20 s minus the longest
/// gap between pieces, which at 1 MB/s is the server's buffers' worth, well under the 8 s margin.
/// While it drains, a 10 MB upload is admitted: the response holds 40 MB of its own 48 MB budget
/// and none of the bodies' (with one budget for both, the upload was 503).
#[test]
fn a_slow_reader_is_cut_at_the_minimum_rate_and_uploads_still_fit() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (idle, rate, len) = (std::time::Duration::from_secs(10), 4u64 << 20, 40u64 << 20);
    let deadline = idle + std::time::Duration::from_secs(len / rate);
    let port = serve_gen(
        48 << 20,
        ListenLimits {
            drain_idle: idle,
            drain_rate: rate,
            ..ListenLimits::default()
        },
    );
    let mut s = small_window(port);
    s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    write!(
        s,
        "POST / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: 40\r\n\r\n{}",
        "x".repeat(40)
    )
    .unwrap();
    let mut head = [0u8; 12];
    s.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 200");
    let handed = std::time::Instant::now();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reading = stop.clone();
    let reader = std::thread::spawn(move || {
        // At most 1 MB/s: a quarter of `drain_rate`, and never a pause near `drain_idle`.
        let (mut got, mut buf) = (12usize, vec![0u8; 64 << 10]);
        while !reading.load(std::sync::atomic::Ordering::Relaxed) {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => return got,
                Ok(n) => got += n,
            }
            let due = std::time::Duration::from_micros(got as u64);
            if let Some(wait) = due.checked_sub(handed.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        // What the kernel still buffers, at full speed: the server has cut the connection.
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
        got + rest.len()
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(
        kio_host::spooled_response_bytes() >= 39 << 20,
        "{}",
        kio_host::spooled_response_bytes()
    );
    let upload = pattern(10 << 20);
    let (status, head, got) = fetch(port, "PUT", "/", &upload);
    assert_eq!((status, got), (200, b"10485760".to_vec()), "{head}");
    // The server cuts the drain and releases the spool at its deadline, while the client still
    // reads what the kernel buffered.
    while kio_host::spooled_response_bytes() != 0 {
        assert!(handed.elapsed() < deadline + idle, "never cut");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let took = handed.elapsed();
    // `handed` is a little after the hand-off, so `took` is a little under the deadline.
    assert!(
        took > deadline - std::time::Duration::from_secs(2),
        "cut after {took:?}, before the {deadline:?} rate deadline"
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let got = reader.join().unwrap();
    assert!(got < 40 << 20, "{got} bytes");
    println!("slow reader cut after {took:?} (deadline {deadline:?}), {got} bytes read");
    spools_released();
}

/// A connection to `port` whose receive buffer is 4 KB, set before the connect so the window
/// the server sees stays small: the server takes a piece only as the client reads.
fn small_window(port: u16) -> TcpStream {
    use std::os::fd::FromRawFd;
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        assert!(fd >= 0);
        let size: libc::c_int = 4096;
        let len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        assert_eq!(
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                (&size as *const libc::c_int).cast(),
                len
            ),
            0
        );
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        addr.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
        let addr_len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        assert_eq!(
            libc::connect(fd, (&addr as *const libc::sockaddr_in).cast(), addr_len),
            0
        );
        TcpStream::from_raw_fd(fd)
    }
}

/// H75 review H1, L1: a spooled response is its connection's last (`connection: close`); a
/// keep-alive request after it finds the connection closed.
#[test]
fn a_keep_alive_request_after_a_spooled_response_finds_the_connection_closed() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let port = serve_gen(2 << 20, ListenLimits::default());
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    s.write_all(b"POST / HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2\r\n\r\nxx")
        .unwrap();
    let mut got = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    let split = loop {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0);
        got.extend_from_slice(&buf[..n]);
        if let Some(p) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&got[..split]).to_ascii_lowercase();
    assert!(
        head.contains("connection: close\r\n") && head.contains("content-length: 2097152\r\n"),
        "{head}"
    );
    while got.len() - split < 2 << 20 {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0);
        got.extend_from_slice(&buf[..n]);
    }
    let _ = s.write_all(b"PUT / HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\n\r\n");
    let mut rest = Vec::new();
    let _ = s.read_to_end(&mut rest);
    assert_eq!(rest, b"", "{}", String::from_utf8_lossy(&rest));
    spools_released();
}

/// H75 review L1: a keep-alive connection answering in-memory responses is still cut at the
/// connection's cap (`lifetime`, here 1 s; `LIFETIME` 60 s), however busy it keeps.
#[test]
fn a_busy_keep_alive_connection_is_cut_at_the_lifetime_cap() {
    let public = tempfile::tempdir().unwrap();
    let port = limits::start(
        public.path(),
        ListenLimits {
            lifetime: limits::ms(1000),
            ..Default::default()
        },
    );
    let mut s = limits::connect(port);
    let start = std::time::Instant::now();
    let mut answered = 0;
    let mut buf = [0u8; 4096];
    loop {
        if s.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n").is_err() {
            break;
        }
        match s.read(&mut buf) {
            Ok(n) if n > 0 => answered += 1,
            _ => break,
        }
        assert!(start.elapsed() < limits::ms(5000), "never cut");
        std::thread::sleep(limits::ms(100));
    }
    let took = start.elapsed();
    assert!(answered >= 5, "{answered}");
    assert!(took >= limits::ms(900) && took < limits::ms(2000), "{took:?}");
}

/// H77: a 25 MB file served to `HEAD` in 1 MB pieces spools nothing. Under a responses' budget of
/// 2 MB (one worker, one queued, 1 MB bodies) `HEAD` is 200 with `content-length: 26214400` and
/// no body, no spool held at any point, `--io` charged every byte read and written as for `GET`,
/// and the `end` call line carries `"head":true`; `GET` of the same file is 503 as before, past
/// the budget.
#[test]
fn head_in_pieces_spools_nothing() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    std::fs::create_dir(&files).unwrap();
    std::fs::write(files.join("big.bin"), pattern(25 << 20)).unwrap();
    let log = dir.path().join("audit.log");
    let limits = kio_host::Limits {
        body: 1 << 20,
        fuel: 3_000_000_000,
        ..kio_host::Limits::web()
    };
    let mut server = kio_host::Server::new(vec![("app.kio".into(), DOWNLOAD.into())], limits)
        .unwrap()
        .unwrap();
    server.audit(std::fs::File::create(&log).unwrap(), vec![]).unwrap();
    let files = cap_std::fs::Dir::open_ambient_dir(&files, cap_std::ambient_authority()).unwrap();
    let listen = ListenLimits {
        workers: 1,
        queued: 1,
        ..ListenLimits::default()
    };
    assert_eq!(listen.spool_budget(1 << 20), 2 << 20);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let bind = "127.0.0.1:0".parse().unwrap();
        let _ = kio_host::listen::serve_with(server, vec![("files".into(), files)], bind, listen, |a| {
            tx.send(a.port()).unwrap()
        });
    });
    let port = rx.recv().unwrap();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watching = done.clone();
    let watcher = std::thread::spawn(move || {
        let mut most = 0;
        while !watching.load(std::sync::atomic::Ordering::Relaxed) {
            most = most.max(kio_host::spooled_bytes());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        most
    });
    let (status, head, got) = fetch(port, "HEAD", "/", b"");
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(watcher.join().unwrap(), 0);
    assert_eq!((status, got.len()), (200, 0), "{head}");
    assert!(head.contains("content-length: 26214400\r\n"), "{head}");
    assert!(head.contains("content-type: application/octet-stream\r\n"), "{head}");
    let lines = wait_ends(&log, 1);
    let end = lines.last().unwrap();
    assert_eq!((&end["outcome"], &end["io"]), (&json("ok"), &json(2 * (25 << 20))));
    let fin = lines.iter().find(|l| l["method"] == "end").unwrap();
    assert_eq!(
        (&fin["total"], &fin["head"], &fin["result"]),
        (&json(25 << 20), &json(true), &json("ok"))
    );
    assert_eq!(lines.iter().filter(|l| l["method"] == "write").count(), 25);
    let (status, head, got) = fetch(port, "GET", "/", b"");
    assert_eq!((status, got.len()), (503, 0), "{head}");
    spools_released();
    assert_eq!(spool_entries(), Vec::<String>::new());
}

/// H77 on both paths, outside `--listen` (no spool budget at all): `HEAD` written in pieces past
/// 1 MB is sent with its length and no body, `GET` is refused 503 as before.
#[test]
fn head_in_pieces_agrees_on_both_paths() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.begin(200, ["x-a"], ["1"])?;
        let mut i = 0;
        while i < 3 { res.write("x".repeat(1048576).to_bytes())?; i += 1; }
        res.write("tail".to_bytes())?;
        res.end()
    }"#;
    let request = |method: &str| kio_host::Request {
        method: method.into(),
        target: "/".into(),
        header_names: vec![],
        header_values: vec![],
        body: vec![],
        spool: None,
        peer: String::new(),
    };
    let run = |compiled: bool, method: &str| {
        let limits = kio_host::Limits::default();
        assert_eq!(limits.spool, 0);
        if compiled {
            kio_host::Kio::new(limits)
                .unwrap()
                .run_request(src, vec![], request(method))
        } else {
            kio_host::Interp::new(limits)
                .unwrap()
                .run_request(src, vec![], request(method))
        }
    };
    for compiled in [false, true] {
        let (r, sent) = run(compiled, "HEAD");
        assert_eq!(r.unwrap().unwrap().value, "Ok(())", "compiled {compiled}");
        assert_eq!(
            sent,
            Some(kio_host::Response {
                status: 200,
                headers: vec![("x-a".into(), "1".into())],
                body: vec![],
                spool: None,
                head_len: Some(3 * (1 << 20) + 4),
            }),
            "compiled {compiled}"
        );
        let (r, sent) = run(compiled, "GET");
        assert!(!matches!(r, Ok(Ok(_))), "compiled {compiled}");
        assert_eq!(sent.map(|s| s.status), Some(503), "compiled {compiled}");
    }
    assert_eq!(kio_host::spooled_bytes(), 0);
}
