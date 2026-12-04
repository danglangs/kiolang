//! H75: `Outgoing.begin`, `write` and `end` on both paths: the interpreter and compiled code
//! agree on every outcome; a response written past 1 MB is spooled and reaches the client whole;
//! `main` returning after `begin` sends what was begun, a failure sends nothing; `--io` stops a
//! `write`; the spool is released on every exit.
use kio_host::{Interp, Kio, Limits, Request, Response, Spool};
use std::io::Write;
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

/// The tests that spool hold this: `spooled_bytes` is the process's count.
static SPOOLS: Mutex<()> = Mutex::new(());

/// `n` bytes no chunk boundary repeats: byte `i` is `(i * 7 + i / 251) % 256`.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + i / 251) % 256) as u8).collect()
}

/// A `PUT /up` carrying `body`: spooled when over 1 MB, as `--listen` receives it.
fn request(body: &[u8]) -> Request {
    let spool = (body.len() > kio_host::SPOOL_MEMORY).then(|| {
        let mut s = Spool::new(u64::MAX).unwrap();
        s.append(body).unwrap();
        s
    });
    Request {
        method: "PUT".into(),
        target: "/up".into(),
        header_names: vec!["host".into()],
        header_values: vec!["localhost".into()],
        body: if spool.is_some() { vec![] } else { body.to_vec() },
        spool,
        peer: String::new(),
    }
}

/// `Limits::default()` with room to spool a response (0 outside `--listen`).
fn limits() -> Limits {
    Limits {
        spool: 1 << 30,
        ..Limits::default()
    }
}

/// `src` on `request`, compiled or interpreted, under `limits`: the value (or `error: ..`), the
/// response sent and the audit log without its `ms` fields.
fn run(src: &str, request: Request, compiled: bool, limits: Limits) -> (String, Option<Response>, Vec<String>) {
    let log = Buf::default();
    let (r, response) = if compiled {
        let mut k = Kio::new(limits).unwrap();
        k.audit(log.clone(), vec![]);
        k.run_request(src, vec![], request)
    } else {
        let mut k = Interp::new(limits).unwrap();
        k.audit(log.clone(), vec![]);
        k.run_request(src, vec![], request)
    };
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines = text
        .lines()
        .map(|l| match l.find(r#","ms":"#) {
            Some(i) => format!("{}}}", &l[..i]),
            None => l.to_string(),
        })
        .collect();
    let value = match r {
        Ok(Ok(o)) => o.value,
        Ok(Err(d)) => format!("error: {}", d[0].message),
        Err(e) => format!("error: {e:#}"),
    };
    (value, response, lines)
}

const MB: usize = 1 << 20;

/// Echoes the body in 1 MB pieces between every misuse: `write` and `end` before `begin`
/// (`Invalid`), `begin` and `send` after `begin`, `end` and `write` after `end` (`AlreadySent`).
const PIECES: &str = r#"struct R { early: Result<(), WebErr>, ended: Result<(), WebErr>, b: Result<(), WebErr>, again: Result<(), WebErr>, sent: Result<(), WebErr>, writes: Int, e: Result<(), WebErr>, twice: Result<(), WebErr>, late: Result<(), WebErr> }
fn main(req: Incoming, res: Outgoing) -> R {
    let early = res.write("x".to_bytes());
    let ended = res.end();
    let b = res.begin(200, ["content-type"], ["application/octet-stream"]);
    let again = res.begin(200, [], []);
    let sent = res.send(200, [], [], "x".to_bytes());
    let n = req.body_len();
    let mut off = 0;
    let mut writes = 0;
    while off < n {
        match res.write(req.body_range(off, 1048576)) { Ok(_) => { writes += 1; } Err(_) => {} }
        off += 1048576;
    }
    let e = res.end();
    let twice = res.end();
    let late = res.write("x".to_bytes());
    R { early: early, ended: ended, b: b, again: again, sent: sent, writes: writes, e: e, twice: twice, late: late }
}"#;

#[test]
fn outcomes_agree_on_both_paths_and_the_spooled_body_is_whole() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // 3 MB and 5 bytes: three full pieces and a short one; the response outgrows 1 MB.
    let body = pattern(3 * MB + 5);
    let want = "R { early: Err(WebErr::Invalid), ended: Err(WebErr::Invalid), b: Ok(()), again: Err(WebErr::AlreadySent), sent: Err(WebErr::AlreadySent), writes: 4, e: Ok(()), twice: Err(WebErr::AlreadySent), late: Err(WebErr::AlreadySent) }";
    let mut logs = Vec::new();
    for compiled in [false, true] {
        let (value, response, lines) = run(PIECES, request(&body), compiled, limits());
        assert_eq!(value, want, "compiled: {compiled}");
        let r = response.expect("a response");
        assert_eq!(
            (r.status, &r.headers[..]),
            (
                200,
                &[("content-type".to_string(), "application/octet-stream".to_string())][..]
            )
        );
        assert!(r.spool.is_some() && r.body.is_empty(), "spooled past 1 MB");
        assert_eq!(r.body_len(), body.len() as u64);
        assert!(r.body_bytes().unwrap() == body, "compiled: {compiled}");
        // Dropping the response releases its spool.
        drop(r);
        assert_eq!(kio_host::spooled_bytes(), 0);
        let find = |m: &str| {
            lines
                .iter()
                .filter(|l| l.contains(&format!(r#""method":"{m}""#)))
                .cloned()
                .collect::<Vec<_>>()
        };
        // Each misuse is a call line with its error; `write` charges its bytes, refused or not.
        assert!(
            find("write")[0].contains(r#""bytes":1,"result":"invalid"}"#),
            "{lines:?}"
        );
        assert!(find("end")[0].contains(r#""bytes":0,"result":"invalid"}"#), "{lines:?}");
        assert!(find("begin")[1].contains(r#""result":"already-sent"}"#), "{lines:?}");
        assert!(
            find("send")[0].contains(r#""bytes":1,"result":"already-sent"}"#),
            "{lines:?}"
        );
        assert!(
            find("end")[1].contains(&format!(r#""result":"ok","total":{}}}"#, body.len())),
            "{lines:?}"
        );
        assert!(find("end")[2].contains(r#""result":"already-sent"}"#), "{lines:?}");
        assert!(
            find("write")
                .last()
                .unwrap()
                .contains(r#""bytes":1,"result":"already-sent"}"#),
            "{lines:?}"
        );
        // Everything moved: 3 MB + 5 read, as much written, the refused `write`s and `send` a byte each.
        let end = lines.last().unwrap();
        assert!(end.contains(&format!(r#""io":{},"#, 2 * body.len() + 3)), "{end}");
        assert!(end.contains(r#","after_send":2}"#), "{end}");
        logs.push(lines);
    }
    // The call lines agree; the trailer's `peak_memory` and `fuel_used` are the compiled run's.
    let calls = |l: &Vec<String>| l[1..l.len() - 1].to_vec();
    assert_eq!(calls(&logs[0]), calls(&logs[1]));
}

#[test]
fn main_returning_after_begin_sends_what_was_begun() {
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.begin(201, ["x-a"], ["1"])?;
        res.write("hello ".to_bytes())?;
        res.write("world".to_bytes())
    }"#;
    let failing = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.begin(200, [], [])?;
        res.write("partial".to_bytes())?;
        Err(WebErr::Invalid)
    }"#;
    for compiled in [false, true] {
        let (value, response, lines) = run(src, request(b"x"), compiled, limits());
        assert_eq!(value, "Ok(())", "compiled: {compiled}");
        assert_eq!(
            response,
            Some(Response {
                status: 201,
                headers: vec![("x-a".into(), "1".into())],
                body: b"hello world".to_vec(),
                spool: None,
                head_len: None,
            })
        );
        // No `end` call: the hand-off is at the run's end, and the trailer says so as `end`
        // would (review L2).
        assert!(
            lines.last().unwrap().contains(r#""after_send":0,"total":11"#),
            "{lines:?}"
        );
        // `main` returning `Err` after `begin` sends nothing: the client gets the 500.
        let (value, response, _) = run(failing, request(b"x"), compiled, limits());
        assert_eq!(
            (value.as_str(), response),
            // A failed `main` shows its error alone.
            ("WebErr::Invalid", None),
            "compiled: {compiled}"
        );
    }
}

#[test]
fn a_trap_after_writes_sends_nothing_and_releases_the_spool() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Int {
        let r = res.begin(200, [], []);
        let a = res.write(req.body_range(0, 1048576));
        let b = res.write(req.body_range(1048576, 1048576));
        let xs: List<Int> = [];
        xs[1]
    }"#;
    let body = pattern(3 * MB);
    for compiled in [false, true] {
        let (value, response, lines) = run(src, request(&body), compiled, limits());
        assert!(value.starts_with("error:"), "compiled {compiled}: {value}");
        assert_eq!(response, None, "compiled: {compiled}");
        assert!(lines.last().unwrap().contains(r#""outcome":"error""#), "{lines:?}");
        // Two 1 MB pieces outgrew memory: the spool was made, and is gone with the run.
        assert_eq!(kio_host::spooled_bytes(), 0, "compiled: {compiled}");
    }
}

#[test]
fn io_reached_at_a_write_stops_the_run_before_end() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.begin(200, [], [])?;
        let mut off = 0;
        while off < req.body_len() { res.write(req.body_range(off, 1048576))?; off += 1048576; }
        res.end()
    }"#;
    let body = pattern(3 * MB);
    // 1.5 MB: the first piece is read (1 MB) and its write (2 MB) passes the limit.
    let limits = Limits {
        io: (3 << 20) / 2,
        ..limits()
    };
    for compiled in [false, true] {
        let (value, response, lines) = run(src, request(&body), compiled, limits);
        assert!(
            value.starts_with("error:") && value.contains("I/O"),
            "compiled {compiled}: {value}"
        );
        assert_eq!(response, None, "compiled: {compiled}");
        let write = lines.iter().find(|l| l.contains(r#""method":"write""#)).unwrap();
        assert!(write.contains(r#""bytes":1048576,"result":"stopped:io"}"#), "{write}");
        assert!(
            lines
                .last()
                .unwrap()
                .contains(r#""outcome":"error","calls":4,"io":2097152,"#),
            "{lines:?}"
        );
    }
}

#[test]
fn begin_refuses_what_send_would_and_the_framing_headers() {
    let src = r#"struct R { low: Result<(), WebErr>, high: Result<(), WebErr>, huge: Result<(), WebErr>, crlf: Result<(), WebErr>, uneven: Result<(), WebErr>, length: Result<(), WebErr>, chunked: Result<(), WebErr>, ok: Result<(), WebErr> }
    fn main(req: Incoming, res: Outgoing) -> R {
        let low = res.begin(199, [], []);
        let high = res.begin(600, [], []);
        let huge = res.begin(70000, [], []);
        let crlf = res.begin(200, ["x-a"], ["1\n2"]);
        let uneven = res.begin(200, ["x-a"], []);
        let length = res.begin(200, ["Content-Length"], ["5"]);
        let chunked = res.begin(200, ["transfer-encoding"], ["chunked"]);
        let ok = res.begin(204, [], []);
        R { low: low, high: high, huge: huge, crlf: crlf, uneven: uneven, length: length, chunked: chunked, ok: ok }
    }"#;
    let want = "R { low: Err(WebErr::Invalid), high: Err(WebErr::Invalid), huge: Err(WebErr::Invalid), crlf: Err(WebErr::Invalid), uneven: Err(WebErr::Invalid), length: Err(WebErr::Invalid), chunked: Err(WebErr::Invalid), ok: Ok(()) }";
    for compiled in [false, true] {
        let (value, response, _) = run(src, request(b"x"), compiled, limits());
        assert_eq!(value, want, "compiled: {compiled}");
        // An empty response, begun and never written, sent at `main`'s return.
        assert_eq!(
            response,
            Some(Response {
                status: 204,
                headers: vec![],
                body: vec![],
                spool: None,
                head_len: None,
            })
        );
    }
}

/// Without a spool budget (`Limits::spool` 0: `kio run`), a response outgrowing 1 MB is refused:
/// the host answers 503 itself and the run stops naming the budget.
#[test]
fn a_response_past_the_spool_budget_is_a_503_from_the_host() {
    let _spools = SPOOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
        res.begin(200, [], [])?;
        res.write(req.body_range(0, 1048576))?;
        res.write(req.body_range(1048576, 1048576))?;
        res.end()
    }"#;
    let body = pattern(2 * MB);
    for compiled in [false, true] {
        let (value, response, lines) = run(src, request(&body), compiled, Limits::default());
        assert!(
            value.contains("cannot spool the response (the client got 503)")
                && value.contains("spooled responses would pass 0 bytes"),
            "compiled {compiled}: {value}"
        );
        assert_eq!(
            response,
            Some(Response {
                status: 503,
                headers: vec![("retry-after".into(), "1".into())],
                body: vec![],
                spool: None,
                head_len: None,
            })
        );
        let second = lines
            .iter()
            .filter(|l| l.contains(r#""method":"write""#))
            .nth(1)
            .unwrap();
        assert!(second.contains(r#""result":"stopped:error"}"#), "{second}");
        assert_eq!(kio_host::spooled_bytes(), 0);
    }
}
