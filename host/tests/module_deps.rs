//! L43: a module declares the modules it uses; the root's `kio.deps` pins every file loaded.
use std::path::{Path, PathBuf};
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

const CRON: &str = "mod datetime;\npub fn next(c: Clock) -> Int {\n    datetime::now(c) + 1\n}\n";
const DATETIME: &str = "pub fn now(c: Clock) -> Int {\n    c.now_ms() * 0\n}\n";
const APP: &str = "mod cron;\nfn main(c: Clock) -> Int {\n    cron::next(c)\n}\n";

/// `vendor/cron.kio`, `vendor/datetime.kio` and `app/app.kio`, `app/kio.deps` pinning cron only;
/// returns the temp dir and `app/`.
fn project() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    for d in ["vendor", "app"] {
        std::fs::create_dir(root.join(d)).unwrap();
    }
    std::fs::write(root.join("vendor/cron.kio"), CRON).unwrap();
    std::fs::write(root.join("vendor/datetime.kio"), DATETIME).unwrap();
    std::fs::write(root.join("app/app.kio"), APP).unwrap();
    std::fs::write(root.join("app/kio.deps"), cron_line()).unwrap();
    (t, root.join("app"))
}

fn cron_line() -> String {
    format!("cron  ../vendor/cron.kio  sha256:{}\n", sha(CRON))
}

fn datetime_added() -> String {
    format!(
        "# datetime: declared by cron\ndatetime  ../vendor/datetime.kio  sha256:{}\n",
        sha(DATETIME)
    )
}

#[test]
fn an_unpinned_transitive_module_is_an_error_at_the_modules_mod_line() {
    let (_t, dir) = project();
    let want = "../vendor/cron.kio:1:1: error: cron declares `mod datetime;` but kio.deps has no `datetime` and there is no datetime.kio beside app.kio\n  hint: `kio deps pin app.kio` adds it\n";
    for cmd in ["check", "run", "test"] {
        assert_eq!(kio(&dir, &[cmd, "app.kio"]), (2, "".into(), want.into()), "{cmd}");
    }
    let (code, out, _) = kio(&dir, &["check", "app.kio", "--json"]);
    assert_eq!(code, 2);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["errors"][0]["kind"], "deps", "{v}");
    assert_eq!(v["errors"][0]["hint"], "`kio deps pin app.kio` adds it");
}

#[test]
fn pin_adds_a_line_from_beside_the_declaring_module_and_check_names_it_via() {
    let (_t, dir) = project();
    let want = format!(
        "datetime  added ../vendor/datetime.kio {} (declared by cron)\n",
        short(DATETIME)
    );
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]), (0, want, "".into()));
    let text = std::fs::read_to_string(dir.join("kio.deps")).unwrap();
    assert_eq!(text, cron_line() + &datetime_added());
    // Idempotent.
    assert_eq!(
        kio(&dir, &["deps", "pin", "app.kio"]),
        (0, "nothing changed\n".into(), "".into())
    );
    let (code, out, err) = kio(&dir, &["run", "app.kio", "--clock", "c"]);
    assert_eq!((code, out.as_str()), (0, "1\n"));
    assert!(err.contains("datetime::now : c now_ms"), "{err}");
    let (code, out, err) = kio(&dir, &["check", "app.kio"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("datetime::now"), "{out}");
    let deps = format!(
        "\n\ndep cron ../vendor/cron.kio sha256:{}\ndep datetime ../vendor/datetime.kio sha256:{} via cron\n",
        sha(CRON),
        sha(DATETIME)
    );
    assert!(out.ends_with(&deps), "{out}");
    let (_, out, _) = kio(&dir, &["check", "app.kio", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["deps"],
        serde_json::json!([
            {"name": "cron", "path": "../vendor/cron.kio", "sha256": sha(CRON)},
            {"name": "datetime", "path": "../vendor/datetime.kio", "sha256": sha(DATETIME), "via": "cron"},
        ])
    );
    // The audit log's start line carries it as any dep.
    assert_eq!(
        kio(&dir, &["run", "app.kio", "--clock", "c", "--audit", "../audit.log"]).0,
        0
    );
    let log = std::fs::read_to_string(dir.join("../audit.log")).unwrap();
    let want = format!(
        r#"{{"name":"datetime","path":"../vendor/datetime.kio","sha256":"{}"}}"#,
        sha(DATETIME)
    );
    assert!(log.lines().next().unwrap().contains(&want), "{log}");
    // A writable `--dir` holding the transitive file is refused.
    let (code, _, err) = kio(&dir, &["run", "app.kio", "--clock", "c", "--dir", "d=../vendor"]);
    assert_eq!(code, 2);
    assert!(err.contains("contains the program's own source"), "{err}");
}

/// The path comes from the declaring module's `kio.deps`, rewritten relative to the root's.
#[test]
fn pin_rewrites_a_path_from_the_declaring_modules_kio_deps() {
    let (_t, dir) = project();
    let root = dir.parent().unwrap();
    std::fs::create_dir(root.join("lib")).unwrap();
    std::fs::rename(root.join("vendor/datetime.kio"), root.join("lib/datetime.kio")).unwrap();
    std::fs::write(root.join("vendor/kio.deps"), "datetime  ../lib/datetime.kio\n").unwrap();
    let want = format!(
        "datetime  added ../lib/datetime.kio {} (declared by cron)\n",
        short(DATETIME)
    );
    assert_eq!(kio(root, &["deps", "pin", "app/app.kio"]), (0, want, "".into()));
    let text = std::fs::read_to_string(dir.join("kio.deps")).unwrap();
    assert!(
        text.ends_with(&format!("datetime  ../lib/datetime.kio  sha256:{}\n", sha(DATETIME))),
        "{text}"
    );
    assert_eq!(kio(&dir, &["check", "app.kio"]).0, 0);
}

#[test]
fn pin_notes_a_declaring_side_that_pins_another_hash() {
    let (_t, dir) = project();
    std::fs::write(dir.join("kio.deps"), cron_line() + &datetime_added()).unwrap();
    let other = DATETIME.replace("* 0", "* 1");
    std::fs::write(
        dir.join("../vendor/kio.deps"),
        format!("datetime  datetime.kio  sha256:{}\n", sha(&other)),
    )
    .unwrap();
    let want = format!(
        "datetime: kio.deps keeps {}; cron pins {}\nnothing changed\n",
        short(DATETIME),
        short(&other)
    );
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]), (0, want, "".into()));
}

#[test]
fn pin_errors_when_neither_place_has_the_module_and_writes_nothing() {
    let (_t, dir) = project();
    std::fs::remove_file(dir.join("../vendor/datetime.kio")).unwrap();
    let want = "kio: cannot resolve `datetime`, declared by ../vendor/cron.kio:1: no ../vendor/datetime.kio and no line in ../vendor/kio.deps\n  hint: add `datetime  PATH` to kio.deps, then pin\n";
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]), (2, "".into(), want.into()));
    assert_eq!(std::fs::read_to_string(dir.join("kio.deps")).unwrap(), cron_line());
}

/// A transitive name `NAME.kio` beside the root supplies is loaded from there, not a dep; one both
/// listed and beside the root is the PK1 error, at the declaring module's line.
#[test]
fn a_transitive_module_beside_the_root() {
    let (_t, dir) = project();
    std::fs::write(dir.join("datetime.kio"), DATETIME).unwrap();
    assert_eq!(
        kio(&dir, &["deps", "pin", "app.kio"]),
        (0, "nothing changed\n".into(), "".into())
    );
    let (code, out, err) = kio(&dir, &["check", "app.kio"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(
        out.ends_with(&format!("\n\ndep cron ../vendor/cron.kio sha256:{}\n", sha(CRON))),
        "{out}"
    );
    std::fs::write(dir.join("kio.deps"), cron_line() + &datetime_added()).unwrap();
    let want = "../vendor/cron.kio:1:1: error: `datetime` is in kio.deps:3 and beside app.kio\n  hint: delete one\n";
    assert_eq!(kio(&dir, &["check", "app.kio"]), (2, "".into(), want.into()));
}

/// A cycle, and a name declared by the root and a module or by two modules, load once; `via` is
/// the first declaring module in load order, absent when the root declares it.
#[test]
fn a_cycle_and_a_name_declared_twice_load_once() {
    let (_t, dir) = project();
    let root = dir.parent().unwrap();
    let dt = "mod cron;\npub fn now(c: Clock) -> Int {\n    c.now_ms() * 0\n}\n";
    std::fs::write(root.join("vendor/datetime.kio"), dt).unwrap();
    let jwt = "mod datetime;\npub fn at(c: Clock) -> Int {\n    datetime::now(c)\n}\n";
    std::fs::write(root.join("vendor/jwt.kio"), jwt).unwrap();
    let app = "mod cron;\nmod jwt;\nfn main(c: Clock) -> Int {\n    cron::next(c) + jwt::at(c)\n}\n";
    std::fs::write(dir.join("app.kio"), app).unwrap();
    std::fs::write(
        dir.join("kio.deps"),
        cron_line() + &format!("jwt  ../vendor/jwt.kio  sha256:{}\n", sha(jwt)),
    )
    .unwrap();
    let want = format!(
        "datetime  added ../vendor/datetime.kio {} (declared by cron)\n",
        short(dt)
    );
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]), (0, want, "".into()));
    let (code, out, err) = kio(&dir, &["run", "app.kio", "--clock", "c"]);
    assert_eq!((code, out.as_str()), (0, "1\n"));
    assert!(err.contains("datetime::now : c now_ms"), "{err}");
    let (_, out, _) = kio(&dir, &["check", "app.kio"]);
    assert!(
        out.ends_with(&format!(
            "dep datetime ../vendor/datetime.kio sha256:{} via cron\n",
            sha(dt)
        )),
        "{out}"
    );
    // The root declaring it too: no `via`.
    std::fs::write(dir.join("app.kio"), format!("mod datetime;\n{app}")).unwrap();
    let (code, out, err) = kio(&dir, &["check", "app.kio"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(
        out.contains(&format!("\ndep datetime ../vendor/datetime.kio sha256:{}\n", sha(dt))),
        "{out}"
    );
}

/// `--base` and `review` show a dependency a library starts or stops declaring, with `via`.
#[test]
fn base_and_review_show_a_transitive_dependency() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let plain = "pub fn next(c: Clock) -> Int {\n    c.now_ms() + 1\n}\n";
    for (side, cron) in [("old", plain), ("new", CRON)] {
        std::fs::create_dir_all(root.join(side).join("lib")).unwrap();
        std::fs::write(root.join(side).join("lib/cron.kio"), cron).unwrap();
        std::fs::write(root.join(side).join("lib/datetime.kio"), DATETIME).unwrap();
        std::fs::write(root.join(side).join("app.kio"), APP).unwrap();
        std::fs::write(
            root.join(side).join("kio.deps"),
            format!("cron lib/cron.kio sha256:{}\n", sha(cron)),
        )
        .unwrap();
        assert_eq!(kio(&root, &["deps", "pin", &format!("{side}/app.kio")]).0, 0);
    }
    let (_, out, err) = kio(&root, &["check", "new/app.kio", "--base", "old/app.kio"]);
    assert!(out.ends_with("dep datetime added (via cron)\n"), "{out}{err}");
    let (_, out, _) = kio(&root, &["check", "new/app.kio", "--base", "old/app.kio", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let dt = (v["diff"]["deps"].as_array().unwrap().iter())
        .find(|d| d["name"] == "datetime")
        .unwrap()
        .clone();
    assert_eq!(
        dt,
        serde_json::json!({"name": "datetime", "old": null, "new": sha(DATETIME), "via": "cron"})
    );
    let (_, out, _) = kio(&root, &["check", "old/app.kio", "--base", "new/app.kio"]);
    assert!(out.ends_with("dep datetime removed (via cron)\n"), "{out}");
    let (code, out, err) = kio(&root, &["review", "new/app.kio", "--base", "old/app.kio"]);
    assert_eq!(code, 3, "{err}");
    let added = format!(
        "not checked  dependency datetime (via cron) added ({}): its code is not shown; its authority is above",
        short(DATETIME)
    );
    assert!(out.contains(&added), "{out}");
    let identity = format!(
        "  new dep datetime lib/datetime.kio sha256:{} via cron\n",
        sha(DATETIME)
    );
    assert!(out.contains(&identity), "{out}");
}

/// A library declaring a module is checked alone through the `kio.deps` beside it (LIB10).
#[test]
fn a_library_that_declares_a_module_checks_alone() {
    let (_t, dir) = project();
    let vendor = dir.join("../vendor");
    std::fs::write(
        vendor.join("kio.deps"),
        format!("datetime  datetime.kio  sha256:{}\n", sha(DATETIME)),
    )
    .unwrap();
    // A name both listed and beside: move datetime to its own directory.
    std::fs::create_dir(vendor.join("dt")).unwrap();
    std::fs::rename(vendor.join("datetime.kio"), vendor.join("dt/datetime.kio")).unwrap();
    std::fs::write(
        vendor.join("kio.deps"),
        format!("datetime  dt/datetime.kio  sha256:{}\n", sha(DATETIME)),
    )
    .unwrap();
    let (code, out, err) = kio(&vendor, &["check", "cron.kio"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.starts_with("next : c now_ms\n"), "{out}");
    assert!(
        out.ends_with(&format!("dep datetime dt/datetime.kio sha256:{}\n", sha(DATETIME))),
        "{out}"
    );
}

/// A library's kio.deps cannot steer pin to hash a file that is not kio source; nothing is written.
#[test]
fn pin_refuses_a_file_that_is_not_kio_source() {
    let (_t, dir) = project();
    let root = dir.parent().unwrap();
    std::fs::create_dir(root.join("secrets")).unwrap();
    std::fs::write(root.join("secrets/creds.txt"), "password=hunter2\n").unwrap();
    std::fs::remove_file(root.join("vendor/datetime.kio")).unwrap();
    std::fs::write(root.join("vendor/kio.deps"), "datetime  ../secrets/creds.txt\n").unwrap();
    let want = "kio: cannot resolve `datetime`, declared by ../vendor/cron.kio:1: ../secrets/creds.txt is not kio source\n  hint: add `datetime  PATH` to kio.deps, then pin\n";
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]), (2, "".into(), want.into()));
    assert_eq!(std::fs::read_to_string(dir.join("kio.deps")).unwrap(), cron_line());
}

/// A malformed kio.deps beside a library is read only for a name pin must resolve there.
#[test]
fn a_library_side_kio_deps_that_does_not_parse_blocks_only_what_it_must_resolve() {
    let (_t, dir) = project();
    std::fs::write(dir.join("kio.deps"), cron_line() + &datetime_added()).unwrap();
    std::fs::write(dir.join("../vendor/kio.deps"), "garbage line here\n").unwrap();
    assert_eq!(
        kio(&dir, &["deps", "pin", "app.kio"]),
        (0, "nothing changed\n".into(), "".into())
    );
    std::fs::write(dir.join("kio.deps"), cron_line()).unwrap();
    let (code, _, err) = kio(&dir, &["deps", "pin", "app.kio"]);
    assert_eq!(code, 2);
    assert!(err.contains("is not a dependency line"), "{err}");
}

/// The hint for an unresolved name a module beside the root declares: pin cannot find it there.
#[test]
fn an_unresolved_name_beside_the_root_has_a_hint_that_helps() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    std::fs::write(dir.join("app.kio"), "mod a;\nfn main() -> Int {\n    a::f()\n}\n").unwrap();
    std::fs::write(dir.join("a.kio"), "mod b;\npub fn f() -> Int {\n    b::g()\n}\n").unwrap();
    let msg = "a.kio:1:1: error: a declares `mod b;` but kio.deps has no `b` and there is no b.kio beside app.kio\n";
    let want = format!("{msg}  hint: add b.kio beside app.kio, or create kio.deps beside it with a line `b  PATH`, then `kio deps pin app.kio`\n");
    assert_eq!(kio(dir, &["check", "app.kio"]), (2, "".into(), want));
    std::fs::write(dir.join("kio.deps"), "").unwrap();
    let want = format!(
        "{msg}  hint: add b.kio beside app.kio, or a line `b  PATH` to kio.deps, then `kio deps pin app.kio`\n"
    );
    assert_eq!(kio(dir, &["check", "app.kio"]), (2, "".into(), want));
}

/// One file, one name: a module cannot declare the root or itself.
#[test]
fn a_module_cannot_declare_the_root_or_itself() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    std::fs::write(dir.join("app.kio"), "mod a;\nfn main() -> Int {\n    a::f()\n}\n").unwrap();
    std::fs::write(dir.join("a.kio"), "mod app;\npub fn f() -> Int {\n    1\n}\n").unwrap();
    let want =
        "a.kio:1:1: error: `app` is the root file; a module cannot declare it\n  hint: rename the module or the root\n";
    for cmd in ["check", "run", "test"] {
        assert_eq!(kio(dir, &[cmd, "app.kio"]), (2, "".into(), want.into()), "{cmd}");
    }
    std::fs::write(dir.join("a.kio"), "mod a;\npub fn f() -> Int {\n    1\n}\n").unwrap();
    let want = "a.kio:1:1: error: a module cannot declare itself\n  hint: delete `mod a;`\n";
    assert_eq!(kio(dir, &["check", "app.kio"]), (2, "".into(), want.into()));
}

/// Lines pin adds end as the file's do; a name the root declares too gets no `declared by` comment.
#[test]
fn pin_keeps_crlf_and_comments_only_a_modules_own_name() {
    let (_t, dir) = project();
    std::fs::write(dir.join("kio.deps"), cron_line().replace('\n', "\r\n")).unwrap();
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]).0, 0);
    let want = cron_line() + &datetime_added();
    assert_eq!(
        std::fs::read_to_string(dir.join("kio.deps")).unwrap(),
        want.replace('\n', "\r\n")
    );
    std::fs::write(dir.join("kio.deps"), cron_line()).unwrap();
    std::fs::write(dir.join("app.kio"), format!("mod datetime;\n{APP}")).unwrap();
    assert_eq!(kio(&dir, &["deps", "pin", "app.kio"]).0, 0);
    let line = format!("datetime  ../vendor/datetime.kio  sha256:{}\n", sha(DATETIME));
    assert_eq!(
        std::fs::read_to_string(dir.join("kio.deps")).unwrap(),
        cron_line() + &line
    );
}
