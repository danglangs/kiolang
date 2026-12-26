//! P4: `kio run app.kio --grants app.grants` reads grant flags from a file, and
//! `kio check app.kio --grants app.grants` binds them to `main` without running or reading a secret.
use std::path::Path;
use std::process::Command;

const APP: &str = r#"fn main(input: Dir, now: Clock) -> Str {
  match input.read("a.txt") { Ok(b) => b.to_str() + " " + now.now_ms().to_str(), Err(_) => "no file" }
}
"#;

/// `(exit code, stdout, stderr)` of `kio args..`.
fn kio(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .env_remove("P4_UNSET")
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

/// A directory with `app.kio`, and `in dir/a.txt` holding `hi`: its name has a space.
fn setup() -> (tempfile::TempDir, String, String) {
    let t = tempfile::tempdir().unwrap();
    let app = write(t.path(), "app.kio", APP);
    let input = t.path().join("in dir");
    std::fs::create_dir(&input).unwrap();
    std::fs::write(input.join("a.txt"), "hi").unwrap();
    (t, app, input.to_str().unwrap().to_string())
}

#[test]
fn comments_blank_lines_and_a_value_with_spaces() {
    let (t, app, input) = setup();
    let g = write(
        t.path(),
        "app.grants",
        &format!("# app's grants\n\n  --dir input={input}  \n\t# the clock\n--clock   now=fixed:5\r\n"),
    );
    let (code, out, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "hi 5\n"), "{err}");
}

#[test]
fn command_line_flags_are_added_after_the_file() {
    let (t, app, input) = setup();
    let g = write(t.path(), "app.grants", &format!("--dir input={input}\n"));
    let (code, out, err) = kio(&["run", &app, "--clock", "now=fixed:7", "--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "hi 7\n"), "{err}");
}

#[test]
fn quotes_are_part_of_the_value() {
    let (t, app, input) = setup();
    let g = write(
        t.path(),
        "app.grants",
        &format!("--dir input=\"{input}\"\n--clock now\n"),
    );
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains(&format!("--dir input=\"{input}\"")), "{err}");
}

#[test]
fn unknown_flags_and_lines_that_are_not_flags() {
    let (t, app, _) = setup();
    let g = write(t.path(), "a.grants", "# ok\n--clock now\n--dirs input=x\n");
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains(&format!("{g}:3: unknown flag `--dirs`")), "{err}");
    assert!(err.contains("hint: a line is one of `kio run`'s flags: --dir"), "{err}");
    // A line that is not a flag is not echoed: it could be a key.
    let g = write(t.path(), "b.grants", "whsec_p4_secret_value\n");
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains(&format!("{g}:1: not a flag")), "{err}");
    assert!(err.contains("hint: each line is one flag"), "{err}");
    assert!(!err.contains("whsec_p4"), "{err}");
    let g = write(t.path(), "c.grants", "--clock\n");
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains(&format!("{g}:1: `--clock` has no value")), "{err}");
    let g = write(t.path(), "d.grants", "--grants other.grants\n");
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("a grants file cannot name another"), "{err}");
    let (code, _, err) = kio(&["run", &app, "--grants", &g, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("--grants is given twice"), "{err}");
    let (code, _, err) = kio(&["run", &app, "--grants", "/nonexistent/p4.grants"]);
    assert_eq!(code, 2);
    assert!(err.contains("--grants /nonexistent/p4.grants: cannot read"), "{err}");
}

#[test]
fn a_flag_given_once_in_both_places_is_refused() {
    let (t, app, input) = setup();
    let g = write(
        t.path(),
        "app.grants",
        &format!("--dir input={input}\n--clock now\n--timeout 5\n"),
    );
    let (code, _, err) = kio(&["run", &app, "--grants", &g, "--timeout", "6"]);
    assert_eq!(code, 2);
    assert!(
        err.contains(&format!("`--timeout` is given in {g}:3 and on the command line")),
        "{err}"
    );
    assert!(err.contains("hint: give it in one place"), "{err}");
    let g = write(t.path(), "twice.grants", "--fuel 100\n# x\n--fuel 200\n");
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(
        err.contains(&format!("`--fuel` is given twice in {g}, lines 1 and 3")),
        "{err}"
    );
    // A grant of one name twice on the command line is two grants of it.
    let g = write(t.path(), "both.grants", &format!("--dir input={input}\n"));
    let (code, _, err) = kio(&["run", &app, "--grants", &g, "--clock", "now", "--clock", "now=fixed:1"]);
    assert_eq!(code, 1);
    assert!(err.contains("grant `now` is given more than once"), "{err}");
}

/// H104: a grant on the command line replaces the file's grant of that name.
#[test]
fn a_command_line_grant_replaces_the_files() {
    let (t, app, input) = setup();
    let g = write(
        t.path(),
        "app.grants",
        &format!("--dir input={input}\n--clock now=fixed:5\n"),
    );
    let audit = t.path().join("a.jsonl");
    let audit = audit.to_str().unwrap();
    let (code, out, err) = kio(&["run", &app, "--grants", &g, "--clock", "now=fixed:7", "--audit", audit]);
    assert_eq!((code, out.as_str()), (0, "hi 7\n"), "{err}");
    let head: serde_json::Value =
        serde_json::from_str(std::fs::read_to_string(audit).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(head["overrode"], serde_json::json!(["now"]));
    assert_eq!(head["cli_grants"][0], "--clock now=fixed:7");
    // `kio run --json`'s `used` too, absent when nothing is replaced.
    let (code, out, err) = kio(&["run", &app, "--grants", &g, "--clock", "now=fixed:7", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["used"]["overrode"], serde_json::json!(["now"]));
    let (_, out, _) = kio(&["run", &app, "--grants", &g, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["used"].get("overrode").is_none(), "{out}");
    // Absent when the command line replaces nothing.
    std::fs::remove_file(audit).unwrap();
    let (code, _, err) = kio(&["run", &app, "--grants", &g, "--audit", audit]);
    assert_eq!(code, 0, "{err}");
    assert!(!std::fs::read_to_string(audit).unwrap().contains("overrode"));
    // `kio check --grants` names the file's line it replaced.
    let (code, out, err) = kio(&["check", &app, "--grants", &g, "--clock", "now"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        format!("main : input read, now now_ms\nnow: from the command line (overrides {g}:2)\n")
    );
    // A path of the file's grant is not looked at once replaced.
    let away = write(
        t.path(),
        "away.grants",
        "--dir input=/nonexistent/h104\n--clock now=fixed:0\n",
    );
    let (code, out, err) = kio(&["run", &app, "--grants", &away, "--dir", &format!("input={input}")]);
    assert_eq!((code, out.as_str()), (0, "hi 0\n"), "{err}");
}

/// H104: the file's grant is dropped with its modifiers; within one source a name is still
/// given once.
#[test]
fn the_files_modifiers_go_with_its_grant() {
    let t = tempfile::tempdir().unwrap();
    let post = write(
        t.path(),
        "post.kio",
        "fn main(target: Http) -> Result<(), HttpErr> {\n  let _ = target.send(\"POST\", \"/x\", [], \"\".to_bytes(), 0)?;\n  Ok(())\n}\n",
    );
    let idle = write(t.path(), "idle.kio", "fn main(target: Http) -> Str { \"ok\" }\n");
    let g = write(
        t.path(),
        "app.grants",
        "--http target=https://a.example\n--http-methods target=POST\n--http-header target=Authorization:env:P4_UNSET\n",
    );
    // The file's `--http-methods` is not applied to the command line's grant.
    let (code, _, err) = kio(&["check", &post, "--grants", &g, "--http", "target=https://b.example"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("`--http target` grants only GET"), "{err}");
    let (code, out, err) = kio(&[
        "check",
        &post,
        "--grants",
        &g,
        "--http",
        "target=https://b.example",
        "--http-methods",
        "target=POST",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.ends_with(&format!("target: from the command line (overrides {g}:1)\n")),
        "{out}"
    );
    // Nor its `--http-header`, whose variable is unset: the run starts.
    let (code, out, err) = kio(&["run", &idle, "--grants", &g]);
    assert_eq!(code, 2, "{out}{err}");
    let (code, out, err) = kio(&["run", &idle, "--grants", &g, "--http", "target=https://b.example"]);
    assert_eq!((code, out.as_str()), (0, "ok\n"), "{err}");
    // A modifier alone on the command line adds to the file's grant; a second list of methods
    // is refused, naming the way to replace the grant.
    let plain = write(t.path(), "plain.grants", "--http target=https://a.example\n");
    let (code, _, err) = kio(&["check", &post, "--grants", &plain, "--http-methods", "target=POST"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = kio(&["check", &post, "--grants", &g, "--http-methods", "target=PUT"]);
    assert_eq!(code, 2);
    assert!(
        err.contains(&format!(
            "`--http-methods target` is given in {g}:2 and on the command line"
        )),
        "{err}"
    );
    assert!(
        err.contains("to replace the file's grant, give `--http target=..` on the command line too"),
        "{err}"
    );
    // Twice in the file is refused though the command line replaces it, as before.
    let twice = write(
        t.path(),
        "twice.grants",
        "--http target=https://a.example\n--kv target=:memory:\n",
    );
    for extra in [&[][..], &["--http", "target=https://b.example"]] {
        let (code, _, err) = kio(&[&["check", &idle, "--grants", &twice][..], extra].concat());
        assert_eq!(code, 1);
        assert!(err.contains("grant `target` is given more than once"), "{err}");
    }
    let methods = write(
        t.path(),
        "methods.grants",
        "--http target=https://a.example\n--http-methods target=POST\n--http-methods target=PUT\n",
    );
    let (code, _, err) = kio(&[
        "check",
        &idle,
        "--grants",
        &methods,
        "--http",
        "target=https://b.example",
    ]);
    assert_eq!(code, 2);
    assert!(
        err.contains(&format!(
            "`--http-methods target` is given twice in {methods}, lines 2 and 3"
        )),
        "{err}"
    );
    // Twice on the command line is refused as before.
    let (code, _, err) = kio(&[
        "check",
        &idle,
        "--grants",
        &g,
        "--http",
        "target=https://b.example",
        "--http",
        "target=https://c.example",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("grant `target` is given more than once"), "{err}");
}

#[test]
fn check_grants_binds_without_running() {
    let (t, app, input) = setup();
    let g = write(t.path(), "app.grants", &format!("--dir input={input}\n--clock now\n"));
    let (code, out, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "main : input read, now now_ms\n"), "{err}");
    // A path is not opened: CI need not have it.
    let g = write(t.path(), "away.grants", "--dir input=/nonexistent/p4\n--clock now\n");
    assert_eq!(kio(&["check", &app, "--grants", &g]).0, 0);
    // Missing, extra and wrong-kind grants: the usual errors and hints.
    let g = write(t.path(), "missing.grants", "--dir input=x\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 1);
    assert!(err.contains("no grant for `now: Clock`"), "{err}");
    assert!(err.contains("hint: grant it: `--clock now`"), "{err}");
    let g = write(t.path(), "extra.grants", "--dir input=x\n--clock now\n--rng r\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 1);
    assert!(err.contains("grant `r` is not a parameter of `main`"), "{err}");
    assert!(
        err.contains("hint: grant only `main`'s parameters: input, now"),
        "{err}"
    );
    let g = write(t.path(), "kind.grants", "--dir input=x\n--rng now\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 1);
    assert!(err.contains("no grant for `now: Clock`"), "{err}");
    // Syntax is checked as `kio run` checks it.
    let g = write(t.path(), "bad.grants", "--dir input=x\n--clock now=fixed:soon\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("--clock now=fixed:soon"), "{err}");
    // Extra flags on the command line, as with `run`.
    let g = write(t.path(), "dir.grants", "--dir input=x\n");
    assert_eq!(kio(&["check", &app, "--grants", &g, "--clock", "now"]).0, 0);
}

const HMAC_APP: &str = r#"fn main(api: Http, k: Hmac) -> Bool { k.verify("x".to_bytes(), "y".to_bytes()) }
"#;

#[test]
fn check_grants_reads_no_secret() {
    let t = tempfile::tempdir().unwrap();
    let app = write(t.path(), "app.kio", HMAC_APP);
    let g = write(
        t.path(),
        "app.grants",
        "--http api=api.example\n--http-header api=Authorization:env:P4_UNSET\n--hmac k=file:/nonexistent/p4.key:verify\n",
    );
    let (code, out, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "main : k verify\n"), "{err}");
    // `kio run` reads them, and refuses.
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("`P4_UNSET` is not set"), "{err}");
    // The form is still checked, and a header name, and `:verify` against a signing program.
    let g = write(t.path(), "form.grants", "--http api=api.example\n--hmac k=P4_UNSET\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("--hmac k: expected name=env:VAR"), "{err}");
    let g = write(
        t.path(),
        "header.grants",
        "--http api=api.example\n--http-header api=Host:env:P4_UNSET\n--hmac k=env:P4_UNSET\n",
    );
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("`Host` is set by the host"), "{err}");
    let signs = write(
        t.path(),
        "signs.kio",
        "fn main(k: Hmac) -> Bool { k.sign(\"x\".to_bytes()).is_ok() }\n",
    );
    let g = write(t.path(), "signs.grants", "--hmac k=env:P4_UNSET:verify\n");
    let (code, _, err) = kio(&["check", &signs, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(
        err.contains("`k` is granted `:verify` but the program can sign with it"),
        "{err}"
    );
}

#[test]
fn check_grants_binds_a_server() {
    let t = tempfile::tempdir().unwrap();
    let app = write(
        t.path(),
        "app.kio",
        "fn main(req: Incoming, res: Outgoing, now: Clock) -> Result<(), Str> { Ok(()) }\n",
    );
    let g = write(t.path(), "app.grants", "--clock now\n--listen 127.0.0.1:8080\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 0, "{err}");
    let g = write(t.path(), "nolisten.grants", "--clock now\n");
    let (code, _, err) = kio(&["check", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("hint: add `--listen 127.0.0.1:8080`"), "{err}");
    // H31: with `--json` too: `check --grants` serves nothing, so `--listen` binds.
    let g = write(t.path(), "app.grants", "--clock now\n--listen 127.0.0.1:8080\n");
    let (code, out, err) = kio(&["check", &app, "--grants", &g, "--json"]);
    assert_eq!(code, 0, "{err}");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["ok"], true, "{j}");
    // `run --json` still refuses it.
    let (code, out, _) = kio(&["run", &app, "--grants", &g, "--json"]);
    assert_eq!(code, 2);
    assert!(out.contains("drop --json, or drop --listen"), "{out}");
}

#[test]
fn a_grants_file_the_program_could_change_is_refused() {
    let (t, app, input) = setup();
    // Inside a granted `--dir`: the program could write its own grants for the next run.
    let g = write(
        Path::new(&input),
        "app.grants",
        &format!("--dir input={input}\n--clock now\n"),
    );
    for cmd in ["run", "check"] {
        let (code, _, err) = kio(&[cmd, &app, "--grants", &g]);
        assert_eq!(code, 2, "{cmd}");
        assert!(err.contains("is inside `--dir input="), "{err}");
        assert!(
            err.contains("hint: keep the grants file outside every granted directory"),
            "{err}"
        );
    }
    // A symlink inside it to a file outside: the program could point it elsewhere.
    let outside = write(
        t.path(),
        "outside.grants",
        &format!("--dir input={input}\n--clock now\n"),
    );
    let link = Path::new(&input).join("link.grants");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let (code, _, err) = kio(&["run", &app, "--grants", link.to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(err.contains("is inside `--dir input="), "{err}");
    assert_eq!(kio(&["run", &app, "--grants", &outside]).0, 0);
    // The `--log` file, or a store's.
    let g = t.path().join("app.grants").to_str().unwrap().to_string();
    for flag in ["--log log=", "--kv kv=", "--audit "] {
        std::fs::write(&g, format!("--dir input={input}\n--clock now\n{flag}{g}\n")).unwrap();
        let (code, _, err) = kio(&["run", &app, "--grants", &g]);
        assert_eq!(code, 2, "{flag}");
        assert!(err.contains("could change its own grants"), "{err}");
    }
    // Another hard link could be inside a granted directory.
    std::fs::write(&g, format!("--dir input={input}\n--clock now\n")).unwrap();
    let other = t.path().join("link.grants");
    std::fs::hard_link(&g, &other).unwrap();
    let (code, _, err) = kio(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("has other hard links"), "{err}");
    std::fs::remove_file(&other).unwrap();
    assert_eq!(kio(&["run", &app, "--grants", &g]).0, 0);
}

/// LIB9: a grants-file path that names nothing, resolved against the working directory, names
/// the grants file's line and the path tried.
#[test]
fn a_missing_path_names_its_line_and_the_path_tried() {
    let t = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let cwd = elsewhere.path().canonicalize().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(args)
            .current_dir(&cwd)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let hint = "  hint: a grants file's paths are relative to the working directory, not to the file: run kio where they resolve, or fix the path\n";
    // `--dir`, a fake `Http` under `kio test`, and a secret's `file:`.
    let app = write(
        t.path(),
        "app.kio",
        "fn main(input: Dir, now: Clock) -> Str { \"x\" }\n",
    );
    let g = write(t.path(), "app.grants", "# grants\n--clock now\n--dir input=data\n");
    let (code, err) = run(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2, "{err}");
    let tried = cwd.join("data");
    assert_eq!(
        err,
        format!("kio: {g}:3: `--dir input=data`: nothing at {}\n{hint}", tried.display())
    );
    let tests = write(t.path(), "t.kio", "#[test]\nfn t(api: Http) { }\n");
    let g = write(t.path(), "test.grants", "--http api=fake:status.http\n");
    let (code, err) = run(&["test", &tests, "--grants", &g]);
    assert_eq!(code, 2, "{err}");
    let tried = cwd.join("status.http");
    let want = format!(
        "kio: {g}:1: `--http api=fake:status.http`: nothing at {}\n{hint}",
        tried.display()
    );
    assert_eq!(err, want);
    let app = write(t.path(), "s.kio", "fn main(s: Secret) -> Str { \"x\" }\n");
    let g = write(t.path(), "s.grants", "--secret s=file:key.txt\n");
    let (code, err) = run(&["run", &app, "--grants", &g]);
    assert_eq!(code, 2, "{err}");
    // A secret's line is not shown: a key pasted where the path goes would be.
    assert_eq!(
        err,
        format!("kio: --secret s: {g}:1: nothing at the `file:` path given\n{hint}")
    );
    // A path given on the command line keeps its message.
    let (code, err) = run(&["run", &app, "--secret", "s=file:key.txt"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.starts_with("kio: --secret s: cannot read key.txt"), "{err}");
}

/// H104 review: a name the file only modifies is not replaced: its `--http-methods` and
/// `--http-header` apply to the command line's grant, as before, and nothing is `overrode`.
#[test]
fn a_files_modifier_alone_applies_to_the_command_lines_grant() {
    let t = tempfile::tempdir().unwrap();
    let post = write(
        t.path(),
        "post.kio",
        "fn main(target: Http) -> Result<(), HttpErr> {\n  let _ = target.send(\"POST\", \"/x\", [], \"\".to_bytes(), 0)?;\n  Ok(())\n}\n",
    );
    let idle = write(t.path(), "idle.kio", "fn main(target: Http) -> Str { \"ok\" }\n");
    let g = write(
        t.path(),
        "mods.grants",
        "--http-methods target=POST\n--http-header target=Authorization:env:H104_TOK\n",
    );
    let real = "target=https://b.example";
    // POST is allowed; check names no replaced grant.
    let (code, out, err) = kio(&["check", &post, "--grants", &g, "--http", real]);
    assert_eq!((code, out.as_str()), (0, "main : target send POST\n"), "{err}");
    // The header is injected: its variable is read, and the audit shows it; no `overrode`.
    let (code, _, err) = kio(&["run", &idle, "--grants", &g, "--http", real]);
    assert_eq!(code, 2);
    assert!(err.contains("`H104_TOK` is not set"), "{err}");
    let audit = t.path().join("a.jsonl");
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args([
            "run",
            &idle,
            "--grants",
            &g,
            "--http",
            real,
            "--audit",
            audit.to_str().unwrap(),
        ])
        .env("H104_TOK", "secret")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let head = std::fs::read_to_string(&audit).unwrap();
    let head = head.lines().next().unwrap();
    assert!(head.contains("methods=GET,POST injects=authorization"), "{head}");
    assert!(!head.contains("overrode"), "{head}");
}

/// H104 review: a line dropped for the command line's grant is still checked for its form, so
/// the file parses the same whatever the command line says; check names the grant's line.
#[test]
fn a_replaced_grants_lines_are_still_checked() {
    let t = tempfile::tempdir().unwrap();
    let idle = write(t.path(), "idle.kio", "fn main(target: Http) -> Str { \"ok\" }\n");
    let real = "target=https://b.example";
    for (line, err_has) in [
        (
            "--http-methods target=",
            "--http-methods target=: expected name=GET,POST,..",
        ),
        ("--http-methods target=FETCH", "--http-methods target=FETCH:"),
        (
            "--http-header target=Authorization",
            "--http-header target: expected name=Header:env:VAR",
        ),
        (
            "--http-header target=Authorization:inline-key",
            "--http-header target=Authorization:",
        ),
        ("--http-record target=sent", "`--http-record` is not a flag of kio run"),
        (
            "--http target=fake:t.http",
            "a fake belongs in the grants file kio test reads",
        ),
    ] {
        let g = write(
            t.path(),
            "bad.grants",
            &format!("--http target=https://a.example\n{line}\n"),
        );
        let (code, _, err) = kio(&["check", &idle, "--grants", &g, "--http", real]);
        assert_eq!(code, 2, "{line}: {err}");
        assert!(err.contains(err_has), "{line}: {err}");
        assert!(!err.contains("inline-key"), "{err}");
        let (code, _, _) = kio(&["check", &idle, "--grants", &g]);
        assert_eq!(code, 2, "{line}");
    }
    // The grant's own line is named, not a modifier before it.
    let g = write(
        t.path(),
        "late.grants",
        "--http-methods target=POST\n--http target=https://a.example\n",
    );
    let (code, out, err) = kio(&["check", &idle, "--grants", &g, "--http", real]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.ends_with(&format!("target: from the command line (overrides {g}:2)\n")),
        "{out}"
    );
}

/// H105: `kio check` given a grant flag and no `--grants FILE` names the rule, not the usage.
#[test]
fn check_with_grant_flags_and_no_grants_file() {
    let (_t, app, input) = setup();
    let (code, out, err) = kio(&[
        "check",
        &app,
        "--dir",
        &format!("input={input}"),
        "--clock",
        "now=fixed:5",
    ]);
    let want = "kio: `--dir` needs `--grants FILE`: `kio check` binds grants only from a file\n  hint: give `--grants FILE` first (an empty file works); the flags after it replace or add to its grants\n";
    assert_eq!((code, out.as_str(), err.as_str()), (2, "", want));
}
