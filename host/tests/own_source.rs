//! H53: no flag that writes a file (`--log`, `--audit`, `--kv`, `--db`, `--fuel-profile`) may
//! write a file the run reads as code or configuration: the root, a module, `kio.deps`, a
//! dependency, the grants file, or a link to one.
use std::path::{Path, PathBuf};
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..`.
fn kio(args: &[String]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio")).args(args).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

const WEB: &str = "pub fn inc(n: Int) -> Int {\n    n + 1\n}\n";
const UTIL: &str = "pub fn one() -> Int {\n    1\n}\n";
const APP: &str = "mod util;\nmod web;\nfn main(l: Log, s: Kv, d: Db) -> Int {\n    web::inc(util::one())\n}\n\n#[test]\nfn two(l: Log, s: Kv, d: Db) {\n    assert_eq(web::inc(util::one()), 2);\n}\n";

/// `app/app.kio` with `app/util.kio` beside it and `lib/web.kio` pinned in `app/kio.deps`; an
/// empty `out/` for the files the run may write. Returns the (canonical) root.
fn project() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    for d in ["lib", "app", "out"] {
        std::fs::create_dir(root.join(d)).unwrap();
    }
    std::fs::write(root.join("lib/web.kio"), WEB).unwrap();
    std::fs::write(root.join("app/util.kio"), UTIL).unwrap();
    std::fs::write(root.join("app/app.kio"), APP).unwrap();
    let sha = lang::digest::to_hex(&lang::digest::sha256(WEB.as_bytes()));
    std::fs::write(
        root.join("app/kio.deps"),
        format!("web  ../lib/web.kio  sha256:{sha}\n"),
    )
    .unwrap();
    (t, root)
}

fn s(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}

/// Each target and the text its refusal holds: the program's files, the grants file `g`, and a
/// hard link and a symlink (in `out/`) to the module, the dependency and the grants file.
fn targets(root: &Path, g: &Path) -> Vec<(PathBuf, &'static str)> {
    let src = "the program's source file";
    let grants = "change its own grants";
    let hard = root.join("out/hard.kio");
    std::fs::hard_link(root.join("app/util.kio"), &hard).unwrap();
    let soft = root.join("out/soft.kio");
    std::os::unix::fs::symlink(root.join("lib/web.kio"), &soft).unwrap();
    let soft_root = root.join("out/root.kio");
    std::os::unix::fs::symlink(root.join("app/app.kio"), &soft_root).unwrap();
    let soft_g = root.join("out/soft.grants");
    std::os::unix::fs::symlink(g, &soft_g).unwrap();
    vec![
        (root.join("app/app.kio"), src),
        (root.join("app/util.kio"), src),
        (root.join("app/kio.deps"), src),
        (root.join("lib/web.kio"), src),
        (root.join("app/../lib/web.kio"), src),
        (hard, src),
        (soft, src),
        (soft_root, src),
        (g.to_path_buf(), grants),
        (soft_g, grants),
        // Not there yet: `kio.deps` supplies `web`, and the next run reads `web.kio` beside the
        // root once `kio.deps` drops it.
        (root.join("app/web.kio"), "a file the next run would read"),
    ]
}

/// The contents of every file of the program, whether `app/web.kio` exists, and `g`'s contents.
fn snapshot(root: &Path, g: &Path) -> Vec<String> {
    let files = ["app/app.kio", "app/util.kio", "app/kio.deps", "lib/web.kio"];
    let mut all: Vec<String> = files
        .iter()
        .map(|f| std::fs::read_to_string(root.join(f)).unwrap())
        .collect();
    all.push(root.join("app/web.kio").exists().to_string());
    all.push(std::fs::read_to_string(g).unwrap());
    all
}

/// The grants of `main`, each to its own file in `out/`, but `flag` (`--log`, `--kv`, `--db`)
/// to `target`; with `extra` (`--audit`, `--fuel-profile`) to `target` instead when it is one.
fn flags(root: &Path, flag: &str, target: &Path) -> Vec<String> {
    let out = |f: &str| s(&root.join("out").join(f));
    let mut v = vec![];
    for (f, name, file) in [("--log", "l", "ok.log"), ("--kv", "s", "ok.kv"), ("--db", "d", "ok.db")] {
        let path = if f == flag { s(target) } else { out(file) };
        v.extend([f.to_string(), format!("{name}={path}")]);
    }
    if flag == "--audit" || flag == "--fuel-profile" {
        v.extend([flag.to_string(), s(target)]);
    }
    v
}

const WRITERS: [&str; 5] = ["--log", "--audit", "--kv", "--db", "--fuel-profile"];

#[test]
fn kio_run_refuses_each_writer_on_each_own_file() {
    let (_t, root) = project();
    let g = root.join("app.grants");
    std::fs::write(&g, "# grants\n").unwrap();
    let app = s(&root.join("app/app.kio"));
    let before = snapshot(&root, &g);
    for (target, text) in targets(&root, &g) {
        for flag in WRITERS {
            for listen in [false, true] {
                if listen && flag == "--fuel-profile" {
                    continue;
                }
                let mut args = vec!["run".to_string(), app.clone(), "--grants".into(), s(&g)];
                args.extend(flags(&root, flag, &target));
                if listen {
                    args.extend(["--listen".into(), "127.0.0.1:0".into()]);
                }
                let (code, _, err) = kio(&args);
                let case = format!("{flag} {} listen={listen}", target.display());
                assert_eq!(code, 2, "{case}: {err}");
                assert!(err.contains(text), "{case}: {err}");
                assert!(err.contains("hint: give"), "{case}: {err}");
                assert_eq!(snapshot(&root, &g), before, "{case}");
            }
        }
    }
    // Nothing was written: the other grants' files were never created.
    assert_eq!(std::fs::read_dir(root.join("out")).unwrap().count(), 4);
    // With its own files the run goes ahead.
    let mut args = vec!["run".to_string(), app, "--grants".into(), s(&g)];
    args.extend(flags(&root, "", Path::new("")));
    let (code, out, err) = kio(&args);
    assert_eq!((code, out.as_str()), (0, "2\n"), "{err}");
}

#[test]
fn source_message_names_the_flag_and_the_file() {
    let (_t, root) = project();
    let app = s(&root.join("app/app.kio"));
    let args: Vec<String> = [
        "run",
        &app,
        "--log",
        &format!("l={app}"),
        "--kv",
        "s=:memory:",
        "--db",
        "d=:memory:",
    ]
    .map(String::from)
    .to_vec();
    let (code, _, err) = kio(&args);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains(&format!(
            "`--log l` writes {app}, the program's source file {app}; the run could change the program that runs next\n  hint: give it a file of its own, outside the program's files"
        )),
        "{err}"
    );
}

#[test]
fn a_store_file_beside_the_store_counts() {
    // A database writes `PATH-wal` beside PATH; a store, `PATH.tmp`.
    let (_t, root) = project();
    let g = root.join("app.grants");
    std::fs::write(&g, "# grants\n").unwrap();
    let app = s(&root.join("app/app.kio"));
    let wal = root.join("out/x-wal");
    std::os::unix::fs::symlink(&g, &wal).unwrap();
    let args: Vec<String> = [
        "run",
        &app,
        "--grants",
        &s(&g),
        "--log",
        "l=-",
        "--kv",
        "s=:memory:",
        "--db",
    ]
    .map(String::from)
    .into_iter()
    .chain([format!("d={}", s(&root.join("out/x")))])
    .collect();
    let (code, _, err) = kio(&args);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("is the `--db d` file; the program could change its own grants"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&g).unwrap(), "# grants\n");
    std::fs::remove_file(&wal).unwrap();
    let tmp = root.join("out/y.tmp");
    std::fs::hard_link(root.join("app/util.kio"), &tmp).unwrap();
    let args: Vec<String> = ["run", &app, "--log", "l=-", "--db", "d=:memory:", "--kv"]
        .map(String::from)
        .into_iter()
        .chain([format!("s={}", s(&root.join("out/y")))])
        .collect();
    let (code, _, err) = kio(&args);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("`--kv s` writes") && err.contains("the program's source file"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(root.join("app/util.kio")).unwrap(), UTIL);
}

#[test]
fn kio_test_refuses_each_writer_on_each_own_file() {
    let (_t, root) = project();
    let g = root.join("app.grants");
    std::fs::write(&g, "").unwrap();
    let app = s(&root.join("app/app.kio"));
    let before = snapshot(&root, &g);
    for (target, text) in targets(&root, &g) {
        for flag in ["--log", "--kv", "--db", "--fuel-profile"] {
            let mut grants = flags(&root, flag, &target);
            let mut args = vec!["test".to_string(), app.clone(), "--grants".into(), s(&g)];
            if flag == "--fuel-profile" {
                args.extend(grants.split_off(6));
            }
            let lines: Vec<String> = grants.chunks(2).map(|p| p.join(" ") + "\n").collect();
            std::fs::write(&g, lines.concat()).unwrap();
            let (code, out, err) = kio(&args);
            let case = format!("{flag} {}", target.display());
            assert_ne!(code, 0, "{case}: {out}{err}");
            let said = format!("{out}{err}");
            let text = if flag == "--fuel-profile" && text.starts_with("the program") {
                "the same file as the program's"
            } else if flag == "--fuel-profile" && text.starts_with("change") {
                "the same file as --grants"
            } else {
                text
            };
            assert!(said.contains(text), "{case}: {said}");
            let mut now = snapshot(&root, &g);
            now.pop();
            assert_eq!(now, before[..5], "{case}");
        }
    }
}

/// `app/app.kio` and `app/util.kio`, with no `kio.deps`, and an empty `out/`.
fn project_without_deps() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    for d in ["app", "out"] {
        std::fs::create_dir(root.join(d)).unwrap();
    }
    std::fs::write(root.join("app/util.kio"), UTIL).unwrap();
    let app = "mod util;\nfn main(l: Log, s: Kv, d: Db) -> Int {\n    util::one()\n}\n\n#[test]\nfn one(l: Log, s: Kv, d: Db) {\n    assert_eq(util::one(), 1);\n}\n";
    std::fs::write(root.join("app/app.kio"), app).unwrap();
    (t, root)
}

#[test]
fn a_missing_kio_deps_is_not_written() {
    // The next run would read `kio.deps` beside the root: a run may not create it.
    let (_t, root) = project_without_deps();
    let app = s(&root.join("app/app.kio"));
    let deps = root.join("app/kio.deps");
    let text = format!("a file the next run would read {}", s(&deps));
    for flag in WRITERS {
        for listen in [false, true] {
            if listen && flag == "--fuel-profile" {
                continue;
            }
            let mut args = vec!["run".to_string(), app.clone()];
            args.extend(flags(&root, flag, &deps));
            if listen {
                args.extend(["--listen".into(), "127.0.0.1:0".into()]);
            }
            let (code, _, err) = kio(&args);
            let case = format!("{flag} listen={listen}");
            assert_eq!(code, 2, "{case}: {err}");
            assert!(err.contains(&text), "{case}: {err}");
            assert!(!deps.exists(), "{case}");
        }
    }
    let g = root.join("app.grants");
    for flag in ["--log", "--kv", "--db", "--fuel-profile"] {
        let mut grants = flags(&root, flag, &deps);
        let mut args = vec!["test".to_string(), app.clone(), "--grants".into(), s(&g)];
        if flag == "--fuel-profile" {
            args.extend(grants.split_off(6));
        }
        let lines: Vec<String> = grants.chunks(2).map(|p| p.join(" ") + "\n").collect();
        std::fs::write(&g, lines.concat()).unwrap();
        let (code, out, err) = kio(&args);
        assert_ne!(code, 0, "{flag}: {out}{err}");
        assert!(format!("{out}{err}").contains(&text), "{flag}: {out}{err}");
        assert!(!deps.exists(), "{flag}");
    }
}

/// Run `kio args..` with its pause before the opens (debug builds): once every path is checked,
/// `change` runs, then the opens. `(exit code, stderr)`.
#[cfg(debug_assertions)]
fn kio_changed_before_open(root: &Path, args: &[String], change: impl FnOnce()) -> (i32, String) {
    let pause = root.join("pause");
    let child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .env("KIO_TEST_PAUSE", &pause)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..2000 {
        if pause.with_extension("ready").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    change();
    std::fs::write(pause.with_extension("go"), "").unwrap();
    let out = child.wait_with_output().unwrap();
    for e in ["ready", "go"] {
        let _ = std::fs::remove_file(pause.with_extension(e));
    }
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[cfg(debug_assertions)]
#[test]
fn a_link_made_after_the_checks_is_refused_at_open() {
    // A file checked as the run's own and then replaced by a hard link to a module, or reached
    // through a directory replaced by a symlink to the program's: refused on the open handle.
    let (_t, root) = project();
    let app = s(&root.join("app/app.kio"));
    let util = root.join("app/util.kio");
    for flag in WRITERS {
        let x = root.join("out").join(format!("x{}", &flag[2..]));
        std::fs::write(&x, "").unwrap();
        let mut args = vec!["run".to_string(), app.clone()];
        args.extend(flags(&root, flag, &x));
        let (code, err) = kio_changed_before_open(&root, &args, || {
            std::fs::remove_file(&x).unwrap();
            std::fs::hard_link(&util, &x).unwrap();
        });
        assert_eq!(code, 2, "{flag}: {err}");
        let said = "changed while kio was starting: the file opened is the program's or the grants file";
        assert!(err.contains(said), "{flag}: {err}");
        assert!(
            err.contains("hint: run again once nothing is changing it"),
            "{flag}: {err}"
        );
        assert_eq!(std::fs::read_to_string(&util).unwrap(), UTIL, "{flag}");
        std::fs::remove_file(&x).unwrap();
    }
    let dir = root.join("out/d");
    std::fs::create_dir(&dir).unwrap();
    let mut args = vec!["run".to_string(), app];
    args.extend(flags(&root, "--log", &dir.join("util.kio")));
    let (code, err) = kio_changed_before_open(&root, &args, || {
        std::fs::remove_dir(&dir).unwrap();
        std::os::unix::fs::symlink(root.join("app"), &dir).unwrap();
    });
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("changed while kio was starting"), "{err}");
    assert_eq!(std::fs::read_to_string(&util).unwrap(), UTIL);
}
