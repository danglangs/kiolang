//! H45: the host's memory stays flat over many `Dir.read`s that the program drops. Each read
//! used to grow its buffer by doubling; on macOS the allocator kept the freed blocks resident,
//! so reading and dropping 100 files of 9.5 MB reached 1.1 GB RSS against an 11 MB guest.
use std::fs;
use std::process::Command;

const SRC: &str = r#"fn main(d: Dir, n: Value) -> Result<Int, IoErr> {
    let n = match n.get().parse_int() { Some(n) => n, None => 0 };
    let mut total = 0;
    for i in 0..n { total += d.read("f.bin")?.len(); }
    Ok(total)
}
"#;

/// The peak RSS in MB of `kio run` reading the file in `dir` `n` times.
#[allow(clippy::zombie_processes)] // reaped by `wait4`, which `Child::wait` would hide the usage of
fn peak_mb(prog: &std::path::Path, dir: &std::path::Path, n: usize) -> libc::c_long {
    let child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .arg("run")
        .arg(prog)
        .arg("--dir")
        .arg(format!("d={}", dir.display()))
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

#[test]
fn repeated_reads_do_not_grow_host_memory() {
    // The test-heap runtime never reuses freed memory, so 100 reads exceed `--memory` there.
    if std::env::var_os("KIO_TEST_HEAP").is_some() {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let data = t.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("f.bin"), vec![7u8; 9_500_000]).unwrap();
    let prog = t.path().join("reads.kio");
    fs::write(&prog, SRC).unwrap();
    let (few, many) = (peak_mb(&prog, &data, 2), peak_mb(&prog, &data, 40));
    // 38 more reads of 9.5 MB: 360 MB if the host kept them, about 600 MB before H45 on macOS.
    assert!(
        many - few < 64,
        "peak RSS grew from {few} MB to {many} MB over 38 more reads"
    );
}
