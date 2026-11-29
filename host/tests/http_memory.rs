//! H47, H48: the host's memory stays flat over many `Http.get`s whose bodies the program drops,
//! as H45 did for `Dir.read`. Each body used to grow its buffer by doubling; on macOS the freed
//! blocks stayed resident, so 100 GETs of 9.5 MB reached 650 MB RSS, with a `Content-Length`
//! (H47) or without one (H48).
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

const SRC: &str = r#"fn main(h: Http, n: Value) -> Result<Int, HttpErr> {
    let n = match n.get().parse_int() { Some(n) => n, None => 0 };
    let mut total = 0;
    for i in 0..n { total += h.get("/")?.len(); }
    Ok(total)
}
"#;

const BODY: usize = 9_500_000;

/// Serves every request on a local port a 9.5 MB body, with its `Content-Length` if `length`,
/// else read to close (H48); the port.
fn serve(length: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let body = vec![7u8; BODY];
        for mut s in listener.incoming().flatten() {
            let mut req = Vec::new();
            let mut b = [0u8; 1024];
            while !req.ends_with(b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&b[..n]),
                }
            }
            let head = match length {
                true => format!("HTTP/1.1 200 OK\r\nContent-Length: {BODY}\r\nConnection: close\r\n\r\n"),
                false => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string(),
            };
            let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(&body));
        }
    });
    port
}

/// The peak RSS in MB of `kio run` getting the body `n` times.
#[allow(clippy::zombie_processes)] // reaped by `wait4`, which `Child::wait` would hide the usage of
fn peak_mb(prog: &std::path::Path, port: u16, n: usize) -> libc::c_long {
    let child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .arg("run")
        .arg(prog)
        .args(["--http", &format!("h=http://127.0.0.1:{port}")])
        .args(["--value", &format!("n={n}"), "--io", "1000"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let (mut status, mut usage) = (0, unsafe { std::mem::zeroed::<libc::rusage>() });
    // SAFETY: `child` is ours and not yet waited on; `wait4` reaps it and fills `usage`.
    let pid = unsafe { libc::wait4(child.id() as i32, &mut status, 0, &mut usage) };
    assert_eq!(pid, child.id() as i32);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "kio run failed: {status}"
    );
    // ru_maxrss is in bytes on macOS, in KB on Linux.
    let unit = if cfg!(target_os = "macos") { 1 << 20 } else { 1 << 10 };
    usage.ru_maxrss / unit
}

/// Peak RSS of 2 and of 40 GETs of 9.5 MB, with or without `Content-Length`.
fn few_and_many(length: bool) -> Option<(libc::c_long, libc::c_long)> {
    // The test-heap runtime never reuses freed memory, so 100 bodies exceed `--memory` there.
    if std::env::var_os("KIO_TEST_HEAP").is_some() {
        return None;
    }
    let t = tempfile::tempdir().unwrap();
    let prog = t.path().join("gets.kio");
    std::fs::write(&prog, SRC).unwrap();
    let port = serve(length);
    Some((peak_mb(&prog, port, 2), peak_mb(&prog, port, 40)))
}

#[test]
fn repeated_gets_do_not_grow_host_memory() {
    let Some((few, many)) = few_and_many(true) else { return };
    // 38 more bodies of 9.5 MB: 360 MB if the host kept them, about 340 MB more before H47 on macOS.
    assert!(
        many - few < 64,
        "peak RSS grew from {few} MB to {many} MB over 38 more GETs"
    );
}

#[test]
fn bodies_without_length_do_not_grow_host_memory() {
    let Some((few, many)) = few_and_many(false) else { return };
    // Read to close: about 350 MB more before H48 on macOS.
    assert!(
        many - few < 64,
        "peak RSS grew from {few} MB to {many} MB over 38 more GETs read to close"
    );
}
