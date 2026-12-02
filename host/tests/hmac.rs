//! H22: `Hmac` signs and verifies under a key the host read at start; the program never holds
//! it. Interpreted and compiled, through `kio run` and under `--listen`.
use kio_host::{HmacKey, Interp, Kio, Limits, RunResult, Sources};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};

const KEY: &str = "whsec_h22-env-5c1e9a07-never-shown";
const FILE_KEY: &str = "whsec_h22-file-d4b2f6e1-never-shown";

/// An audit log in memory.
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

impl Buf {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// An independent HMAC-SHA256 (RFC 2104) over the `sha2` crate.
fn reference(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(k.map(|b| b ^ 0x36))
        .chain_update(msg)
        .finalize();
    Sha256::new()
        .chain_update(k.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn key(value: &[u8], verify_only: bool) -> Sources {
    let value = String::from_utf8(value.to_vec()).unwrap();
    Sources {
        hmacs: vec![("k".into(), HmacKey::new(value, verify_only).unwrap())],
        ..Sources::default()
    }
}

fn run(src: &str, sources: Sources, compiled: bool, audit: Option<Buf>) -> RunResult {
    if compiled {
        let mut k = Kio::new(Limits::default()).unwrap();
        if let Some(a) = audit {
            k.audit(a, vec![]);
        }
        k.grant_sources(sources);
        k.run(src, vec![]).unwrap()
    } else {
        let mut k = Interp::new(Limits::default()).unwrap();
        if let Some(a) = audit {
            k.audit(a, vec![]);
        }
        k.grant_sources(sources);
        k.run(src, vec![]).unwrap()
    }
}

fn shown(r: RunResult) -> String {
    match r {
        Ok(o) => o.value,
        Err(d) => format!("error: {}", d[0].message),
    }
}

/// `src`'s value from both paths, which must agree.
fn both(src: &str, sources: impl Fn() -> Sources) -> String {
    let c = shown(run(src, sources(), true, None));
    let i = shown(run(src, sources(), false, None));
    assert_eq!(c, i, "compiled and interpreted disagree on:\n{src}");
    c
}

/// Lowercase hex to `Bytes`, in kio.
const UNHEX: &str = r#"
fn digit(c: Str) -> Int { "0123456789abcdef".find(c).unwrap_or(0) }
fn unhex(s: Str) -> Bytes {
  let cs = s.chars();
  let mut b = "".to_bytes();
  let mut i = 0;
  while i + 1 < cs.len() { b.push(digit(cs[i]) * 16 + digit(cs[i + 1])); i += 2; }
  b
}
"#;

/// Signs `msg` (hex), then verifies the MAC, a MAC with its last byte changed, a short one, a
/// long one, an empty one, and the MAC against another message.
fn program(msg_hex: &str) -> String {
    format!(
        r#"{UNHEX}
fn main(k: Hmac) -> Str {{
  let msg = unhex("{msg_hex}");
  match k.sign(msg) {{
    Ok(mac) => {{
      let mut bad = mac.slice(0, 31);
      bad.push((mac[31] + 1) % 256);
      let mut long = mac.slice(0, 32);
      long.push(0);
      let checks = [k.verify(msg, mac), k.verify(msg, bad), k.verify(msg, mac.slice(0, 16)),
        k.verify(msg, long), k.verify(msg, "".to_bytes()), k.verify(unhex("00"), mac)];
      mac.to_hex() + " " + checks.map(|c| c.to_str()).join(",")
    }}
    Err(HmacErr::Denied) => "denied",
  }}
}}
"#
    )
}

/// RFC 4231's cases whose keys are UTF-8 (a key is the bytes of an environment variable or a
/// file's text): 1, 2, 4 and 5 (truncated to 128 bits). All seven are a unit test in lib.rs.
#[test]
fn rfc_4231_vectors_through_kio_on_both_paths() {
    let key4: Vec<u8> = (1..=25).collect();
    let cases: [(&[u8], &[u8], &str); 4] = [
        (
            &[0x0b; 20],
            b"Hi There",
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            b"Jefe",
            b"what do ya want for nothing?",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ),
        (
            &key4,
            &[0xcd; 50],
            "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
        ),
        (&[0x0c; 20], b"Test With Truncation", "a3b6167473100ee06e0c796c2955552b"),
    ];
    for (k, msg, want) in cases {
        let got = both(&program(&hex(msg)), || key(k, false));
        let (mac, checks) = got.split_once(' ').unwrap();
        assert!(mac.starts_with(want), "{got}");
        assert_eq!(mac, hex(&reference(k, msg)));
        assert_eq!(checks, "true,false,false,false,false,false", "{got}");
    }
}

#[test]
fn messages_of_every_size_match_the_reference() {
    for n in [0, 1, 55, 56, 63, 64, 65, 119, 120, 1000, 100_000] {
        let msg: Vec<u8> = (0..n).map(|i| (i * 7 % 256) as u8).collect();
        let got = both(&program(&hex(&msg)), || key(KEY.as_bytes(), false));
        assert_eq!(
            got.split(' ').next().unwrap(),
            hex(&reference(KEY.as_bytes(), &msg)),
            "{n}"
        );
    }
}

/// Each call's line has the method, the message's length and the result; never the key or a MAC.
#[test]
fn audit_lines_on_both_paths() {
    for compiled in [true, false] {
        let audit = Buf::default();
        let v = shown(run(
            &program("6869"),
            key(KEY.as_bytes(), false),
            compiled,
            Some(audit.clone()),
        ));
        let text = audit.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 9, "{text}");
        assert!(
            lines[0].contains(r#""name":"k","kind":"Hmac","target":"sign,verify""#),
            "{text}"
        );
        assert!(
            lines[1]
                .contains(r#""cap":"k","kind":"Hmac","method":"sign","arg":"sign","bytes":2,"result":"ok","len":2"#),
            "{text}"
        );
        assert!(
            lines[2].contains(r#""method":"verify","arg":"verify","bytes":34,"result":"true","len":2"#),
            "{text}"
        );
        assert!(
            lines[3].contains(r#""method":"verify","arg":"verify","bytes":34,"result":"false","len":2"#),
            "{text}"
        );
        assert!(lines[4].contains(r#""bytes":18,"result":"false","len":2"#), "{text}");
        assert!(lines[7].contains(r#""bytes":33,"result":"false","len":1"#), "{text}");
        let mac = v.split(' ').next().unwrap();
        assert!(!text.contains(mac), "the audit log holds the MAC");
        assert_clean("the audit log", &text);
    }
}

#[test]
fn verify_only_refuses_sign_and_still_verifies() {
    assert_eq!(both(&program("6869"), || key(KEY.as_bytes(), true)), "denied");
    // A refused `sign` is audited and charges no `--io`.
    for compiled in [true, false] {
        let audit = Buf::default();
        let v = shown(run(
            &program("6869"),
            key(KEY.as_bytes(), true),
            compiled,
            Some(audit.clone()),
        ));
        assert_eq!(v, "denied");
        let text = audit.text();
        assert!(
            text.contains(r#""method":"sign","arg":"sign","bytes":0,"result":"denied","len":2"#),
            "{text}"
        );
    }
    let mac = hex(&reference(KEY.as_bytes(), b"hi"));
    let src = format!(
        r#"{UNHEX}
fn main(k: Hmac) -> Str {{ k.verify("hi".to_bytes(), unhex("{mac}")).to_str() + " " + k.verify("ho".to_bytes(), unhex("{mac}")).to_str() }}"#
    );
    assert_eq!(both(&src, || key(KEY.as_bytes(), true)), "true false");
}

/// A Stripe-style `stripe-signature: t=<unix seconds>,v1=<hex MAC of "t.body">` checked in kio.
const STRIPE: &str = r#"
fn digit(c: Str) -> Int { "0123456789abcdef".find(c).unwrap_or(0) }
fn unhex(s: Str) -> Bytes {
  let cs = s.chars();
  let mut b = "".to_bytes();
  let mut i = 0;
  while i + 1 < cs.len() { b.push(digit(cs[i]) * 16 + digit(cs[i + 1])); i += 2; }
  b
}

/// Whether `header` holds a `v1` signature of `body` at its `t`.
fn signed(k: Hmac, header: Str, body: Bytes) -> Bool {
  let mut t = "";
  let mut sigs: List<Str> = [];
  for part in header.split(",") {
    if let Some(v) = part.strip_prefix("t=") { t = v; }
    if let Some(v) = part.strip_prefix("v1=") { sigs.push(v); }
  }
  let mut msg = (t + ".").to_bytes();
  msg.extend(body);
  let mut ok = false;
  for s in sigs { if k.verify(msg, unhex(s)) { ok = true; } }
  t != "" && ok
}

fn main(req: Incoming, res: Outgoing, k: Hmac) -> Result<(), WebErr> {
  let names = req.header_names();
  let values = req.header_values();
  let mut header = "";
  for i in 0..names.len() { if names[i] == "stripe-signature" { header = values[i]; } }
  if signed(k, header, req.body()) {
    res.send(200, [], [], "ok".to_bytes())
  } else {
    res.send(400, [], [], "bad signature".to_bytes())
  }
}
"#;

fn kio(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kio"));
    c.args(args).env_remove("H22_KEY").env_remove("H22_EMPTY");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

/// No byte of either key in `text`, nor its hex.
fn assert_clean(what: &str, text: &str) {
    for k in [KEY, FILE_KEY] {
        assert!(
            !text.contains(k) && !text.contains(&hex(k.as_bytes())),
            "{what} holds a key:\n{text}"
        );
    }
}

struct Server {
    child: Child,
    port: u16,
    stderr: Arc<Mutex<String>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(app: &str, extra: &[&str], env: &[(&str, &str)]) -> Server {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kio"));
    c.args(["run", app, "--listen", "127.0.0.1:0"])
        .args(extra)
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("listening on http://") {
        line.clear();
        assert!(stderr.read_line(&mut line).unwrap() > 0, "kio exited before listening");
    }
    let port = line.trim().rsplit(':').next().unwrap().parse().unwrap();
    let seen = Arc::new(Mutex::new(line));
    let rest = seen.clone();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        rest.lock().unwrap().push_str(&s);
    });
    Server {
        child,
        port,
        stderr: seen,
    }
}

/// One POST with a `stripe-signature` header: the raw response.
fn post(port: u16, sig: &str, body: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "POST /hook HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nstripe-signature: {sig}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    raw
}

/// The Stripe header, checked by a kio server whose every request uses the one key read at
/// start; the audit log has each call's length and result, and no key.
#[test]
fn a_stripe_style_webhook_is_verified_under_listen() {
    let t = tempfile::tempdir().unwrap();
    let app = write(t.path(), "hook.kio", STRIPE);
    let audit = t.path().join("audit.log");
    let server = start(
        &app,
        &["--hmac", "k=env:H22_KEY:verify", "--audit", audit.to_str().unwrap()],
        &[("H22_KEY", KEY)],
    );
    let body = r#"{"id":"evt_1","type":"payment_intent.succeeded"}"#;
    let mac = hex(&reference(KEY.as_bytes(), format!("1700000000.{body}").as_bytes()));
    let good = format!("t=1700000000,v1=0000,v1={mac}");
    for _ in 0..3 {
        assert!(post(server.port, &good, body).contains("\r\n\r\nok"));
    }
    let tampered = post(server.port, &good, &body.replace("evt_1", "evt_2"));
    assert!(tampered.starts_with("HTTP/1.1 400"), "{tampered}");
    let other_t = post(server.port, &good.replace("t=1700000000", "t=1700000001"), body);
    assert!(other_t.starts_with("HTTP/1.1 400"), "{other_t}");
    let other_key = hex(&reference(FILE_KEY.as_bytes(), format!("1700000000.{body}").as_bytes()));
    let forged = post(server.port, &format!("t=1700000000,v1={other_key}"), body);
    assert!(forged.starts_with("HTTP/1.1 400"), "{forged}");
    let stderr = server.stderr.clone();
    drop(server);
    let log = std::fs::read_to_string(&audit).unwrap();
    assert_clean("the audit log", &log);
    assert_clean("stderr", &stderr.lock().unwrap());
    assert!(log.contains(r#""name":"k","kind":"Hmac","target":"verify""#), "{log}");
    let n = 11 + body.len();
    assert!(
        log.contains(&format!(
            r#""kind":"Hmac","method":"verify","arg":"verify","bytes":{},"result":"true","len":{n}"#,
            n + 32
        )),
        "{log}"
    );
    assert!(log.contains(r#""method":"verify","arg":"verify","bytes":"#) && log.contains(r#""result":"false""#));
}

const SIGNER: &str = r#"fn main(k: Hmac) -> Str {
  match k.sign("hello".to_bytes()) { Ok(m) => m.to_hex(), Err(HmacErr::Denied) => "denied" }
}"#;

#[test]
fn flags_grant_from_env_and_file_and_the_report_names_sign() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "sign.kio", SIGNER);
    let file = write(t.path(), "key", &format!("{FILE_KEY}\n"));
    let audit = t.path().join("audit.log");
    let out = kio(
        &[
            "run",
            &prog,
            "--hmac",
            "k=env:H22_KEY",
            "--audit",
            audit.to_str().unwrap(),
        ],
        &[("H22_KEY", KEY)],
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), hex(&reference(KEY.as_bytes(), b"hello")));
    let log = std::fs::read_to_string(&audit).unwrap();
    assert_clean("the audit log", &log);
    assert!(log.contains(r#""kind":"Hmac","target":"sign,verify""#), "{log}");
    assert!(
        log.contains(r#""method":"sign","arg":"sign","bytes":5,"result":"ok","len":5"#),
        "{log}"
    );
    // A file's one trailing newline is not part of the key.
    let out = kio(&["run", &prog, "--hmac", &format!("k=file:{file}")], &[]);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), hex(&reference(FILE_KEY.as_bytes(), b"hello")));
    // `:verify` is refused at start to a program that can sign with the grant, one-shot and
    // under `--listen` (the host's own `Denied` is tested on both paths above).
    let refusal =
        "`k` is granted `:verify` but the program can sign with it\n  hint: drop `:verify`, or remove the `sign` call";
    let out = kio(&["run", &prog, "--hmac", &format!("k=file:{file}:verify")], &[]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!((out.status.code(), out.stdout.is_empty()), (Some(2), true), "{err}");
    assert!(err.contains(refusal), "{err}");
    let app = write(
        t.path(),
        "app.kio",
        r#"fn main(req: Incoming, res: Outgoing, k: Hmac) -> Result<(), WebErr> {
          let m = k.sign(req.body());
          res.send(200, [], [], "ok".to_bytes())
        }"#,
    );
    let out = kio(
        &[
            "run",
            &app,
            "--listen",
            "127.0.0.1:0",
            "--hmac",
            &format!("k=file:{file}:verify"),
        ],
        &[],
    );
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains(refusal) && !err.contains("listening"), "{err}");
    // The report names the methods; adding `sign` is new authority.
    let out = kio(&["check", &prog], &[]);
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "main : k sign");
    let base = write(
        t.path(),
        "base.kio",
        r#"fn main(k: Hmac) -> Bool { k.verify("hello".to_bytes(), "".to_bytes()) }"#,
    );
    let out = kio(&["check", &prog, "--base", &base], &[]);
    let diff = String::from_utf8(out.stdout).unwrap();
    assert!(
        diff.starts_with("~ k: Hmac (+sign -verify)\n") && out.status.code() == Some(3),
        "{diff}"
    );
    // Ungranted: the hint names the flag.
    let out = kio(&["run", &prog], &[]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("no grant for `k: Hmac`"), "{err}");
    assert!(
        err.contains("grant it: `--hmac k=env:VAR` or `--hmac k=file:PATH` (add `:verify` to refuse `sign`)"),
        "{err}"
    );
}

#[test]
fn bad_keys_are_refused_at_start_and_never_shown() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "sign.kio", SIGNER);
    let granted = t.path().join("granted");
    std::fs::create_dir(&granted).unwrap();
    let inside = write(&granted, "key", FILE_KEY);
    let blank = write(t.path(), "blank", " \n");
    let huge = write(t.path(), "huge", &format!("{FILE_KEY}{}", "k".repeat(9000)));
    let audit = write(t.path(), "audit.log", "");
    let logf = write(t.path(), "app.log", "");
    let wal = write(t.path(), "x.db-wal", FILE_KEY);
    let tmp = write(t.path(), "s.kv.tmp", FILE_KEY);
    let linked = write(t.path(), "linked", FILE_KEY);
    std::fs::hard_link(&linked, granted.join("linked")).unwrap();
    let cases: Vec<(Vec<String>, &str)> = vec![
        (
            vec!["k=env:H22_KEY".into()],
            "--hmac k: `H22_KEY` is not set\n  hint: export H22_KEY",
        ),
        (
            vec!["k=env:H22_EMPTY".into()],
            "--hmac k: env:H22_EMPTY is empty or only whitespace\n  hint: set it to the key",
        ),
        (
            vec![format!("k=file:{blank}")],
            "is empty or only whitespace\n  hint: set it to the key",
        ),
        (vec![format!("k=file:{huge}")], "the key is over 8192 bytes\n  hint:"),
        (
            vec![format!("k=file:{}", t.path().display())],
            "not a regular file\n  hint: the file holds the secret alone",
        ),
        (vec![format!("k=file:{}/missing", t.path().display())], "cannot read"),
        (
            vec![
                format!("k=file:{inside}"),
                "--dir".into(),
                format!("d={}", granted.display()),
            ],
            "the program could read it\n  hint: keep the key outside every granted directory",
        ),
        (
            vec![format!("k=file:{audit}"), "--audit".into(), audit.clone()],
            "is the `--audit` file\n  hint: keep the key in a file of its own",
        ),
        (
            vec![format!("k=file:{logf}"), "--log".into(), format!("l={logf}")],
            "is the `--log l` file\n  hint:",
        ),
        // A store's side files are its own (H55): SQLite would write the key file.
        (
            vec![
                format!("k=file:{wal}"),
                "--db".into(),
                format!("d={}", wal.strip_suffix("-wal").unwrap()),
            ],
            "is the `--db d` file\n  hint: keep the key in a file of its own",
        ),
        (
            vec![
                format!("k=file:{tmp}"),
                "--kv".into(),
                format!("s={}", tmp.strip_suffix(".tmp").unwrap()),
            ],
            "is the `--kv s` file\n  hint: keep the key in a file of its own",
        ),
        (
            vec![format!("k={KEY}")],
            "--hmac k: expected name=env:VAR or name=file:PATH",
        ),
        (vec![format!("={KEY}")], "--hmac: expected name=env:VAR"),
        // Without `=` the whole spec could be the key: nothing of it is echoed.
        (vec![KEY.into()], "--hmac: expected name=env:VAR"),
        (
            vec![format!("k=file:{linked}")],
            "has other hard links; the program could read one\n  hint: give kio a key file of its own",
        ),
        (vec!["k=env:".into()], "expected name=env:VAR"),
        (vec!["k=file:".into()], "expected name=env:VAR"),
    ];
    for (args, want) in cases {
        let mut all = vec!["run".to_string(), prog.clone(), "--hmac".into()];
        all.extend(args);
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let out = kio(&all, &[("H22_EMPTY", "  ")]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{all:?}: {err}");
        assert!(err.contains(want), "{all:?}: {err}");
        assert_clean("an error", &err);
    }
}

/// RFC 7515 appendix A.1: the JWK `k` (64 bytes, not UTF-8), the JWS signing input and its MAC.
const RFC_K: &str = "AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow";
const RFC_K_STD: &str = "AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ+EstJQLr/T+1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow==";
const RFC_K_HEX: &str = "0323354b2b0fa5bc837e0665777ba68f5ab328e6f054c928a90f84b2d2502ebfd3fb5a92d20647ef968ab4c377623d223d2e2172052e4f08c0cd9af567d080a3";
const RFC_INPUT: &str = "eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ";
/// `dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk`, the RFC's signature, as hex.
const RFC_MAC: &str = "7418dfb49799e0254ffa607dd8adbbba16d4254d69d6bff05b58055853848d79";

/// No form of the RFC key in `text`.
fn assert_no_rfc_key(what: &str, text: &str) {
    for k in [&RFC_K[..12], &RFC_K_STD[..12], &RFC_K_HEX[..12]] {
        assert!(!text.contains(k), "{what} holds the key:\n{text}");
    }
}

#[test]
fn hex_and_base64_keys_sign_rfc_7515_a1() {
    assert_eq!(
        hex(&reference(
            &lang::digest::from_hex(RFC_K_HEX.as_bytes()).unwrap(),
            RFC_INPUT.as_bytes()
        )),
        RFC_MAC
    );
    let t = tempfile::tempdir().unwrap();
    let prog = write(
        t.path(),
        "rfc.kio",
        &format!(
            r#"{UNHEX}
fn main(k: Hmac) -> Str {{
  let msg = "{RFC_INPUT}".to_bytes();
  let signed = match k.sign(msg) {{ Ok(m) => m.to_hex(), Err(HmacErr::Denied) => "denied" }};
  signed + " " + k.verify(msg, unhex("{RFC_MAC}")).to_str()
}}"#
        ),
    );
    let hex_file = write(t.path(), "rfc.hex", &format!("{}\n", RFC_K_HEX.to_uppercase()));
    let std_file = write(t.path(), "rfc.b64", &format!("{RFC_K_STD}\n"));
    let audit = t.path().join("audit.log");
    let want = format!("{RFC_MAC} true");
    for spec in [
        "k=base64:env:RFC_K".to_string(),
        "k=hex:env:RFC_K_HEX".to_string(),
        format!("k=hex:file:{hex_file}"),
        format!("k=base64:file:{std_file}"),
    ] {
        let out = kio(
            &["run", &prog, "--hmac", &spec, "--audit", audit.to_str().unwrap()],
            &[("RFC_K", &format!(" {RFC_K}\n")), ("RFC_K_HEX", RFC_K_HEX)],
        );
        let (stdout, stderr) = (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        );
        assert_eq!(stdout.trim(), want, "{spec}: {stderr}");
        assert_no_rfc_key("stderr", &stderr);
        assert_no_rfc_key("the audit log", &std::fs::read_to_string(&audit).unwrap());
    }
    // `:verify` still goes last; the text form is unchanged (the base64 text is the key).
    let verifier = write(
        t.path(),
        "verify.kio",
        &format!(
            r#"{UNHEX}
fn main(k: Hmac) -> Bool {{ k.verify("{RFC_INPUT}".to_bytes(), unhex("{RFC_MAC}")) }}"#
        ),
    );
    let out = kio(
        &["run", &verifier, "--hmac", &format!("k=base64:file:{std_file}:verify")],
        &[],
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "true");
    let out = kio(&["run", &verifier, "--hmac", &format!("k=file:{std_file}")], &[]);
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "false");
    // `kio check --grants` reads no key, so an encoded one is not decoded there.
    let grants = write(t.path(), "g.grants", "--hmac k=hex:env:RFC_UNSET\n");
    let out = kio(&["check", &prog, "--grants", &grants], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn badly_encoded_keys_are_refused_and_never_shown() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "sign.kio", SIGNER);
    let odd = write(t.path(), "odd", &RFC_K_HEX[1..]);
    let padded_url = write(t.path(), "url", &format!("{RFC_K}=="));
    let hex_hint =
        "is not hex\n  hint: write the key as hex digits, two a byte, or drop `hex:` to use the text as the key";
    let b64_hint = "is not base64\n  hint: write the key as standard base64 with its `=` padding or as base64url without it (a JWK's `k`), or drop `base64:` to use the text as the key";
    let cases: Vec<(String, String)> = vec![
        (format!("k=hex:file:{odd}"), format!("--hmac k: file:{odd} {hex_hint}")),
        ("k=hex:env:RFC_K".into(), format!("--hmac k: env:RFC_K {hex_hint}")),
        (
            format!("k=base64:file:{padded_url}"),
            format!("--hmac k: file:{padded_url} {b64_hint}"),
        ),
        (
            "k=base64:env:RFC_K_HEX_SPACED".into(),
            format!("--hmac k: env:RFC_K_HEX_SPACED {b64_hint}"),
        ),
        (
            "k=hex:env:BLANK".into(),
            "--hmac k: env:BLANK is empty or only whitespace\n  hint: set it to the key".into(),
        ),
        ("k=hex:".into(), "--hmac k: expected name=env:VAR".into()),
        (
            "k=base64:hex:env:RFC_K".into(),
            "--hmac k: expected name=env:VAR".into(),
        ),
        (format!("k=hex:{RFC_K_HEX}"), "--hmac k: expected name=env:VAR".into()),
    ];
    let spaced = format!("{} {}", &RFC_K_HEX[..64], &RFC_K_HEX[64..]);
    for (spec, want) in cases {
        let out = kio(
            &["run", &prog, "--hmac", &spec],
            &[("RFC_K", RFC_K), ("RFC_K_HEX_SPACED", &spaced), ("BLANK", " ")],
        );
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{spec}: {err}");
        assert!(err.contains(&want), "{spec}: {err}");
        assert_no_rfc_key("an error", &err);
    }
}

#[test]
fn encoded_keys_past_the_read_cap_are_refused_not_cut() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "sign.kio", SIGNER);
    let key = |n: usize| -> Vec<u8> { (0..n).map(|i| (i % 256) as u8).collect() };
    let k4096 = hex(&key(4096));
    let ok = write(t.path(), "k4096.hex", &format!("{k4096}\n"));
    let out = kio(&["run", &prog, "--hmac", &format!("k=hex:file:{ok}")], &[]);
    let from_file = String::from_utf8(out.stdout).unwrap();
    assert_eq!(from_file.trim(), hex(&reference(&key(4096), b"hello")));
    let out = kio(&["run", &prog, "--hmac", "k=hex:env:BIG"], &[("BIG", &k4096)]);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), from_file);
    // 4098 bytes is 8196 hex digits: a file is read to 8194, which would decode to 4097 bytes.
    let k4098 = hex(&key(4098));
    let long = write(t.path(), "k4098.hex", &format!("{k4098}\n"));
    let b64 = write(t.path(), "long.b64", &"A".repeat(8200));
    let hint = "\n  hint: use a shorter key: at most 4096 bytes as hex, 6144 as base64";
    for (spec, env, want) in [
        (
            format!("k=hex:file:{long}"),
            "",
            format!("--hmac k: file:{long} is over 8192 bytes of hex{hint}"),
        ),
        (
            "k=hex:env:BIG".into(),
            k4098.as_str(),
            format!("--hmac k: env:BIG is over 8192 bytes of hex{hint}"),
        ),
        (
            format!("k=base64:file:{b64}"),
            "",
            format!("--hmac k: file:{b64} is over 8192 bytes of base64{hint}"),
        ),
    ] {
        let out = kio(&["run", &prog, "--hmac", &spec], &[("BIG", env)]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{spec}: {err}");
        assert!(err.contains(&want), "{spec}: {err}");
        assert!(!err.contains(&k4098[..16]) && !err.contains("AAAAAAAA"), "{err}");
    }
}

#[test]
fn a_grants_file_never_echoes_a_key_pasted_as_the_path() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "sign.kio", SIGNER);
    for line in [
        format!("--hmac k=hex:file:{RFC_K_HEX}"),
        format!("--hmac k=file:{RFC_K}"),
    ] {
        let g = write(t.path(), "g.grants", &format!("{line}\n"));
        let out = kio(&["run", &prog, "--grants", &g], &[]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{err}");
        let want = format!("--hmac k: {g}:1: nothing at the `file:` path given\n  hint:");
        assert!(err.contains(&want), "{err}");
        assert_no_rfc_key("an error", &err);
    }
}
