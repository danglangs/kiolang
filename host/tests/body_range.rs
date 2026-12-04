//! H74: `Incoming.body_len` and `body_range` on both paths: the interpreter and compiled code
//! agree on every outcome over a spooled body; a negative argument or `len` over 10 MB stops the
//! run before the host is called; `body()` over 10 MB names `body_range`; `--io` charges the
//! bytes returned; the spool has no name.
use kio_host::{Interp, Kio, Limits, Request, Spool};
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

/// `n` bytes no chunk boundary repeats: byte `i` is `(i * 7 + i / 251) % 256`.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + i / 251) % 256) as u8).collect()
}

/// A `PUT /up` carrying `body`: spooled when over 1 MB, as `--listen` receives it, else in memory.
fn request(body: &[u8]) -> Request {
    let spool = (body.len() > kio_host::SPOOL_MEMORY).then(|| {
        let mut s = Spool::new(u64::MAX).unwrap();
        for chunk in body.chunks(64 << 10) {
            s.append(chunk).unwrap();
        }
        assert_eq!(s.len(), body.len() as u64);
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

/// `src` on `request`, compiled or interpreted, under `limits`: the value (or `error: ..`) and
/// the audit log.
fn run(src: &str, request: Request, compiled: bool, limits: Limits) -> (String, String) {
    let log = Buf::default();
    let r = if compiled {
        let mut k = Kio::new(limits).unwrap();
        k.audit(log.clone(), vec![]);
        k.run_web(src, vec![], request)
    } else {
        let mut k = Interp::new(limits).unwrap();
        k.audit(log.clone(), vec![]);
        k.run_web(src, vec![], request)
    };
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let value = match r {
        Ok((Ok(o), _)) => o.value,
        Ok((Err(d), _)) => format!("error: {}", d[0].message),
        Err(e) => format!("error: {e:#}"),
    };
    (value, text)
}

const MB: usize = 1 << 20;

#[test]
fn outcomes_agree_on_both_paths() {
    // 3 MB and 5 bytes: a last range shorter than `len`, then nothing at and past the end.
    let body = pattern(3 * MB + 5);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Str {
        let n = req.body_len();
        let mut h = Sha256::new();
        let mut off = 0;
        let mut sizes = "";
        while off < n { let c = req.body_range(off, 1048576); sizes = sizes + "," + c.len().to_str(); h = h.update(c); off += 1048576; }
        let at = req.body_range(n, 1).len();
        let past = req.body_range(n + 100, 10485760).len();
        let zero = req.body_range(0, 0).len();
        let b = req.body_range(2, 3);
        let tail = at.to_str() + " " + past.to_str() + " " + zero.to_str() + " " + b[0].to_str() + "," + b[1].to_str() + "," + b[2].to_str();
        n.to_str() + " " + sizes + " " + tail + " " + h.finish().to_hex()
    }"#;
    let hex = lang::digest::to_hex(&lang::digest::sha256(&body));
    let want = format!("3145733 ,1048576,1048576,1048576,5 0 0 0 14,21,28 {hex}");
    for compiled in [false, true] {
        let (value, log) = run(src, request(&body), compiled, Limits::default());
        assert_eq!(value, want, "compiled: {compiled}");
        // `body_len` charges nothing; each range the bytes it returned, an empty one 0.
        assert!(
            log.contains(r#""method":"body_len","arg":"body_len","bytes":0,"result":"ok","ms""#),
            "{log}"
        );
        for (args, bytes) in [
            (r#""offset":0,"len":1048576"#, MB),
            (r#""offset":3145728,"len":1048576"#, 5),
            (r#""offset":3145733,"len":1"#, 0),
            (r#""offset":3145833,"len":10485760"#, 0),
            (r#""offset":0,"len":0"#, 0),
            (r#""offset":2,"len":3"#, 3),
        ] {
            let line = format!(r#""method":"body_range","arg":"body_range","bytes":{bytes},"result":"ok",{args},"#);
            assert!(log.contains(&line), "{line} in {log}");
        }
        let end = log.lines().last().unwrap();
        assert!(end.contains(r#""outcome":"ok","calls":9,"io":3145736,"#), "{end}");
    }
}

#[test]
fn a_small_body_in_memory_reads_the_same() {
    let body = pattern(10);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Str {
        let a = req.body_range(2, 4); let b = req.body_range(8, 100); let c = req.body_range(10, 1);
        req.body_len().to_str() + " " + a.len().to_str() + " " + b.len().to_str() + " " + c.len().to_str()
            + " " + a[0].to_str() + " " + req.body().len().to_str()
    }"#;
    for compiled in [false, true] {
        let (value, _) = run(src, request(&body), compiled, Limits::default());
        assert_eq!(value, "10 4 2 0 14 10", "compiled: {compiled}");
    }
}

#[test]
fn an_argument_out_of_range_stops_the_run() {
    let body = pattern(16);
    for (o, l, want) in [
        (
            -1i64,
            4i64,
            "Incoming.body_range(offset -1): offset and len must be 0 or more",
        ),
        (0, -1, "Incoming.body_range(len -1): offset and len must be 0 or more"),
        (
            -5,
            -9,
            "Incoming.body_range(offset -5): offset and len must be 0 or more",
        ),
        (
            0,
            10485761,
            "Incoming.body_range(len 10485761): at most 10485760 (10 MB) a call",
        ),
        (
            3,
            9223372036854775807,
            "Incoming.body_range(len 9223372036854775807): at most 10485760 (10 MB) a call",
        ),
    ] {
        let src = format!(r#"fn main(req: Incoming, res: Outgoing) -> Bytes {{ req.body_range({o}, {l}) }}"#);
        for compiled in [false, true] {
            let (value, log) = run(&src, request(&body), compiled, Limits::default());
            assert!(value.contains(want), "compiled {compiled}: {value}");
            // Refused before the host: no call line.
            assert!(!log.contains("body_range"), "{log}");
        }
    }
    // The cap itself is allowed.
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Int { req.body_range(0, 10485760).len() }"#;
    for compiled in [false, true] {
        let (value, _) = run(src, request(&body), compiled, Limits::default());
        assert_eq!(value, "16", "compiled: {compiled}");
    }
}

#[test]
fn body_over_ten_megabytes_names_body_range() {
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Int { req.body().len() }"#;
    let big = pattern(12 * MB);
    let fits = pattern(9 * MB);
    for compiled in [false, true] {
        let (value, log) = run(src, request(&big), compiled, Limits::default());
        assert!(
            value.contains("the body is 12582912 bytes; read it with body_range"),
            "compiled {compiled}: {value}"
        );
        // The host refused it: a call line, nothing charged.
        assert!(
            log.contains(r#""method":"body","arg":"body","bytes":0,"result":"stopped:error","ms""#),
            "{log}"
        );
        let (value, log) = run(src, request(&fits), compiled, Limits::default());
        assert_eq!(value, "9437184", "compiled: {compiled}");
        assert!(
            log.contains(r#""method":"body","arg":"body","bytes":9437184,"result":"ok","ms""#),
            "{log}"
        );
    }
    // The limit is the body's size, wherever it is: 10 MB and one byte in memory is refused too.
    let (value, _) = run(src, request(&pattern(10 * MB + 1)), false, Limits::default());
    assert!(
        value.contains("the body is 10485761 bytes; read it with body_range"),
        "{value}"
    );
}

#[test]
fn io_stops_the_second_chunk() {
    let body = pattern(3 * MB);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Int {
        let a = req.body_range(0, 1048576).len();
        let b = req.body_range(1048576, 1048576).len();
        a + b
    }"#;
    let limits = Limits {
        io: MB as u64,
        ..Limits::default()
    };
    for compiled in [false, true] {
        let (value, log) = run(src, request(&body), compiled, limits);
        assert!(value.contains("too much I/O"), "compiled {compiled}: {value}");
        assert!(
            log.contains(
                r#""method":"body_range","arg":"body_range","bytes":1048576,"result":"ok","offset":0,"len":1048576,"#
            ),
            "{log}"
        );
        assert!(
            log.contains(r#""method":"body_range","arg":"body_range","bytes":1048576,"result":"stopped:io","offset":1048576,"len":1048576,"#),
            "{log}"
        );
    }
}

/// The spool is unlinked as it is made: the temp directory never shows it, and dropping the
/// last handle is what frees the bytes.
#[test]
fn the_spool_has_no_name() {
    let before = spool_entries();
    let mut s = Spool::new(u64::MAX).unwrap();
    s.append(&pattern(2 * MB)).unwrap();
    assert_eq!(s.len(), 2 * MB as u64);
    assert_eq!(spool_entries(), before);
    let (value, _) = run(
        r#"fn main(req: Incoming, res: Outgoing) -> Int { req.body_range(1048576, 1048576).len() }"#,
        request(&pattern(2 * MB)),
        false,
        Limits::default(),
    );
    assert_eq!(value, "1048576");
    assert_eq!(spool_entries(), before);
}

/// The `.kio-body-` entries of the system temp directory.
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

/// C31b: a 25 MB spooled body (not a value built in the program) hashed in 1 MB ranges under
/// `--memory 8` on both paths, the compiled run's peak under 4 MB.
#[test]
fn twenty_five_megabytes_hash_under_eight_megabytes_on_both_paths() {
    let body = pattern(25 * MB);
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Str {
        let n = req.body_len();
        let mut h = Sha256::new();
        let mut off = 0;
        while off < n { h = h.update(req.body_range(off, 1048576)); off += 1048576; }
        n.to_str() + " " + h.finish().to_hex()
    }"#;
    let want = format!("{} {}", body.len(), lang::digest::to_hex(&lang::digest::sha256(&body)));
    let limits = Limits {
        memory: 8 << 20,
        fuel: 3_000_000_000,
        ..Limits::default()
    };
    for compiled in [false, true] {
        let (value, log) = run(src, request(&body), compiled, limits);
        assert_eq!(value, want, "compiled: {compiled}");
        let end = log.lines().last().unwrap();
        assert!(end.contains(r#""outcome":"ok","calls":26,"io":26214400,"#), "{end}");
        if compiled {
            let peak: u64 = end
                .split(r#""peak_memory":"#)
                .nth(1)
                .unwrap()
                .split(',')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            assert!(peak < 4 << 20, "{end}");
            println!("25 MB hashed in 1 MB ranges, compiled: {end}");
        }
    }
}
