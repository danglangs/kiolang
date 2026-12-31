//! P13: the empty program's fuel does not depend on how much static data the runtime has. The
//! test builds runtimes with `KIO_RT_PAD` bytes more data (runtime/src/lib.rs), which moves the
//! heap's start, and compiles against each (`KIO_TEST_RUNTIME`, the `test-hooks` feature). Its
//! own file: the variable is process-wide.

use kio_host::{Kio, Limits};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Paddings 0 to 256 bytes, and some across the allocator's 8 KB chunk: the heap's offset in a
/// chunk is what used to change startup's fuel (+208 for 32 bytes, P12).
const PADS: [usize; 8] = [0, 8, 16, 32, 128, 256, 4096, 8160];

/// The rustc beside the cargo that built this test. tools/test.sh runs test binaries without
/// cargo, so without `RUSTUP_TOOLCHAIN`: the rustup proxy would then pick each crate's
/// toolchain by its directory, and a registry crate would get the default toolchain (H108).
fn rustc() -> PathBuf {
    Path::new(env!("CARGO")).with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX))
}

/// runtime.wasm built as codegen/build.rs builds it, with `pad` bytes more static data.
fn runtime(dir: &Path, pad: usize) -> PathBuf {
    let ok = Command::new(env!("CARGO"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
        .args([
            "build",
            "-p",
            "runtime",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
            "--quiet",
        ])
        .arg("--target-dir")
        .arg(dir)
        // As codegen/build.rs.
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            "-Clink-arg=--initial-heap=131072\u{1f}-Clink-arg=--growable-table",
        )
        .env("KIO_RT_PAD", pad.to_string())
        .env("RUSTC", rustc())
        .status()
        .unwrap()
        .success();
    assert!(ok, "building the runtime with KIO_RT_PAD={pad} failed");
    let out = dir.join(format!("runtime-{pad}.wasm"));
    std::fs::copy(dir.join("wasm32-unknown-unknown/release/runtime.wasm"), &out).unwrap();
    out
}

fn empty_fuel() -> u64 {
    let mut kio = Kio::new(Limits::default()).unwrap();
    assert_eq!(kio.run("fn main() -> Int { 0 }", vec![]).unwrap().unwrap().value, "0");
    kio.used().unwrap().fuel
}

#[test]
fn the_empty_programs_fuel_does_not_move_with_the_runtimes_static_data() {
    // Keyed by toolchain (the directory holding `bin/rustc`), however the test is run.
    let rustc = rustc();
    let toolchain = rustc
        .ancestors()
        .nth(2)
        .and_then(Path::file_name)
        .unwrap()
        .to_string_lossy();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("startup-layout-{toolchain}"));
    let (mut fuel, mut last) = (Vec::new(), 0);
    for pad in PADS {
        let rt = runtime(&dir, pad);
        // A padding the build dropped would make the runtimes identical and the test vacuous
        // (8 bytes may fit the heap's 16-byte alignment, so from 16 on).
        let size = std::fs::metadata(&rt).unwrap().len();
        assert!(
            pad < 16 || size > last,
            "KIO_RT_PAD={pad} did not grow the runtime ({size} bytes)"
        );
        last = size;
        std::env::set_var("KIO_TEST_RUNTIME", &rt);
        fuel.push((pad, empty_fuel()));
        std::env::remove_var("KIO_TEST_RUNTIME");
    }
    assert!(
        fuel.iter().all(|&(_, f)| f == fuel[0].1),
        "empty-program fuel by padding: {fuel:?}"
    );
    // The runtime built here is the one kio embeds (a test-heap runtime costs more).
    let test_heap = std::env::var_os("KIO_TEST_HEAP").is_some_and(|v| !v.is_empty() && v != "0");
    if !test_heap {
        assert_eq!(empty_fuel(), fuel[0].1);
    }
}
