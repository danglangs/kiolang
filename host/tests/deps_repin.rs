//! H63: `kio deps repin DIR` re-pins every `kio.deps` under DIR, a library's before its users'.
use std::path::Path;
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..` run in `cwd`.
fn kio(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

fn sha(text: &str) -> String {
    lang::digest::to_hex(&lang::digest::sha256(text.as_bytes()))
}

fn short(text: &str) -> String {
    format!("sha256:{}..", &sha(text)[..12])
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn read(root: &Path, path: &str) -> String {
    std::fs::read_to_string(root.join(path)).unwrap()
}

const URL: &str = "pub fn enc(n: Int) -> Int {\n    n\n}\n";
const ROUTER: &str = "mod url;\npub fn route(n: Int) -> Int {\n    url::enc(n)\n}\n";
const LOG: &str = "mod router;\npub fn line(n: Int) -> Int {\n    router::route(n)\n}\n";
const SERVER: &str = "mod log;\nfn main() -> Int {\n    log::line(1)\n}\n";

/// `libs/` as in this repo: url (the leaf), router declaring url, log declaring router, and an
/// example using log; each `kio.deps` pinned to the files as written. log comes before router
/// in path order, after it in dependency order.
fn chain() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let url = |up: &str| format!("url  {up}url/url.kio  sha256:{}\n", sha(URL));
    let router = |up: &str| format!("router  {up}router/router.kio  sha256:{}\n", sha(ROUTER));
    let log_deps = router("../") + "# url: declared by router\n" + &url("../");
    let example_deps = format!("log  ../log.kio  sha256:{}\n", sha(LOG)) + &router("../../") + &url("../../");
    write(
        t.path(),
        &[
            ("libs/url/url.kio", URL),
            ("libs/router/router.kio", ROUTER),
            ("libs/router/kio.deps", &url("../")),
            ("libs/log/log.kio", LOG),
            ("libs/log/kio.deps", &log_deps),
            ("libs/log/examples/server.kio", SERVER),
            ("libs/log/examples/kio.deps", &example_deps),
        ],
    );
    t
}

#[test]
fn a_change_at_the_leaf_repins_the_chain_in_order_in_one_run() {
    let t = chain();
    let (code, out, err) = kio(t.path(), &["deps", "repin", "libs", "--check"]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""));
    let new = URL.replace("n\n", "n + 0\n");
    write(t.path(), &[("libs/url/url.kio", &new)]);
    let deps = [
        "libs/router/kio.deps",
        "libs/log/kio.deps",
        "libs/log/examples/kio.deps",
    ];
    let before: Vec<String> = deps.iter().map(|d| read(t.path(), d)).collect();
    let (o, n) = (short(URL), short(&new));
    // router first though log sorts before it, so log's run reads router's new pin: no note.
    let want = format!(
        "libs/router/kio.deps: url {o} -> {n}\nlibs/log/kio.deps: url {o} -> {n}\nlibs/log/examples/kio.deps: url {o} -> {n}\n"
    );
    // --check: the same lines, exit 1, nothing written.
    assert_eq!(
        kio(t.path(), &["deps", "repin", "libs", "--check"]),
        (1, want.clone(), String::new())
    );
    assert_eq!(deps.iter().map(|d| read(t.path(), d)).collect::<Vec<_>>(), before);
    assert_eq!(kio(t.path(), &["deps", "repin", "libs"]), (0, want, String::new()));
    for (d, b) in deps.iter().zip(&before) {
        assert_eq!(read(t.path(), d), b.replace(&sha(URL), &sha(&new)), "{d}");
    }
    // Idempotent: a second run prints nothing.
    assert_eq!(
        kio(t.path(), &["deps", "repin", "libs"]),
        (0, String::new(), String::new())
    );
    assert_eq!(
        kio(t.path(), &["deps", "repin", "libs", "--check"]),
        (0, String::new(), String::new())
    );
    assert_eq!(kio(&t.path().join("libs/log/examples"), &["check", "server.kio"]).0, 0);
}

#[test]
fn repin_adds_the_lines_pin_would_add_and_skips_target_and_dot_directories() {
    let t = chain();
    // log's kio.deps lists router only; repin adds url from beside router, as `pin` does.
    let only_router = format!("router  ../router/router.kio  sha256:{}\n", sha(ROUTER));
    let stale = "url  ../url/url.kio  sha256:".to_string() + &"0".repeat(64) + "\n";
    write(
        t.path(),
        &[
            ("libs/log/kio.deps", &only_router),
            ("libs/target/x/kio.deps", &stale),
            ("libs/.git/kio.deps", &stale),
        ],
    );
    let (code, out, err) = kio(t.path(), &["deps", "repin", "libs"]);
    let want = format!(
        "libs/log/kio.deps: url added ../url/url.kio {} (declared by router)\n",
        short(URL)
    );
    assert_eq!((code, out.as_str(), err.as_str()), (0, want.as_str(), ""));
    let added = format!("# url: declared by router\nurl  ../url/url.kio  sha256:{}\n", sha(URL));
    assert_eq!(read(t.path(), "libs/log/kio.deps"), only_router + &added);
    assert_eq!(read(t.path(), "libs/target/x/kio.deps"), stale);
}

#[test]
fn a_cycle_is_reported() {
    let t = tempfile::tempdir().unwrap();
    let a = "mod b;\npub fn f() -> Int {\n    1\n}\n";
    let b = "mod a;\npub fn g() -> Int {\n    2\n}\n";
    write(
        t.path(),
        &[
            ("a/a.kio", a),
            ("a/kio.deps", "b  ../b/b.kio\n"),
            ("b/b.kio", b),
            ("b/kio.deps", "a  ../a/a.kio\n"),
        ],
    );
    let (code, out, err) = kio(t.path(), &["deps", "repin", "."]);
    assert_eq!(
        err,
        "kio: note: ./a/kio.deps -> ./b/kio.deps -> ./a/kio.deps pin each other; re-pinned in path order\n"
    );
    let want = format!(
        "./a/kio.deps: b none -> {}\n./b/kio.deps: a none -> {}\n",
        short(b),
        short(a)
    );
    assert_eq!((code, out), (0, want));
    assert_eq!(
        read(t.path(), "a/kio.deps"),
        format!("b  ../b/b.kio  sha256:{}\n", sha(b))
    );
}

#[test]
fn a_path_leaving_dir_is_reported_not_followed() {
    let t = chain();
    write(
        t.path(),
        &[("libs/url/url.kio", "pub fn enc(n: Int) -> Int {\n    n * 1\n}\n")],
    );
    // From libs, DIR log: router and url are outside, their lines kept; log's own is followed.
    let before = read(t.path(), "libs/log/examples/kio.deps");
    let libs = t.path().join("libs");
    let (code, out, err) = kio(&libs, &["deps", "repin", "log", "--check"]);
    assert_eq!((code, out.as_str()), (0, ""));
    let leaves = |at: &str, path: &str| format!("kio: warning: log/{at}: {path} leaves log; not followed\n");
    let want = [
        leaves("kio.deps:1", "../router/router.kio"),
        leaves("kio.deps:3", "../url/url.kio"),
        leaves("examples/kio.deps:2", "../../router/router.kio"),
        leaves("examples/kio.deps:3", "../../url/url.kio"),
    ];
    assert_eq!(err, want.concat());
    assert_eq!(kio(&libs, &["deps", "repin", "log"]).0, 0);
    assert_eq!(read(t.path(), "libs/log/examples/kio.deps"), before);
}

#[test]
fn errors_name_the_file_and_write_nothing() {
    let t = chain();
    write(t.path(), &[("libs/router/kio.deps", "url  ../url/gone.kio\n")]);
    let before = read(t.path(), "libs/log/kio.deps");
    let (code, out, err) = kio(t.path(), &["deps", "repin", "libs"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(
        err.starts_with("kio: libs/router/kio.deps:1: ../url/gone.kio does not exist\n"),
        "{err}"
    );
    assert_eq!(read(t.path(), "libs/log/kio.deps"), before);
    let (code, _, err) = kio(t.path(), &["deps", "repin", "libs/url/url.kio"]);
    assert_eq!(code, 2);
    assert!(err.starts_with("kio: libs/url/url.kio is not a directory\n"), "{err}");
}
