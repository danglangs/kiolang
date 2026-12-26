//! T1b: `kio test` runs every `#[test]` function compiled, each in a fresh instance with the
//! grants file's grants or the defaults, and reports in text or `--json`.
use std::path::Path;
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..`, with `tmp` as the system's temporary directory.
fn kio_in(tmp: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(args)
        .env("TMPDIR", tmp)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

/// A directory for one case, with `app.kio` holding `src`, and its own temporary directory.
struct Case {
    dir: tempfile::TempDir,
    app: String,
}

impl Case {
    fn new(src: &str) -> Case {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tmp")).unwrap();
        let app = write(dir.path(), "app.kio", src);
        Case { dir, app }
    }

    fn kio(&self, args: &[&str]) -> (i32, String, String) {
        let mut all = vec!["test", self.app.as_str()];
        all.extend(args);
        kio_in(&self.dir.path().join("tmp"), &all)
    }

    /// `--json`'s object.
    fn json(&self, args: &[&str]) -> (i32, serde_json::Value) {
        let mut all = vec!["--json"];
        all.extend(args);
        let (code, out, err) = self.kio(&all);
        assert_eq!(out.lines().count(), 1, "{out}{err}");
        (code, serde_json::from_str(&out).unwrap())
    }

    fn file(&self, name: &str, text: &str) -> String {
        write(self.dir.path(), name, text)
    }
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

const MIXED: &str = r#"fn add(a: Int, b: Int) -> Int { a + b }

#[test]
fn adds() { assert_eq(add(1, 2), 3); }

#[test]
fn adds_wrong() { assert_eq(add(1, 2), 4); }

#[test]
fn asserts() { assert(add(1, 1) == 3, "one and one"); }

#[test]
fn errs() -> Result<(), Str> { Err("no") }

#[test]
fn indexes() { let xs = [1]; let _ = xs[3]; }

#[test]
fn loops() { let mut i = 0; loop { i += 1; } }

fn main() -> Int { add(1, 1) }
"#;

#[test]
fn passing_and_failing_tests_in_text() {
    let c = Case::new(MIXED);
    let (code, out, err) = c.kio(&["--fuel", "1000000"]);
    assert_eq!(code, 1, "{err}");
    let app = &c.app;
    let want = format!(
        "ok   adds
FAIL adds_wrong
  {app}:7:19: assert_eq failed
    left: 3
   right: 4
FAIL asserts
  {app}:10:16: assertion failed: one and one
FAIL errs
  Err(\"no\")
FAIL indexes
  {app}:16:38: index 3 out of bounds for length 1
FAIL loops
  out of fuel (limit 1000000)
  hint: raise it with --fuel
1 passed, 5 failed
"
    );
    assert_eq!(out, want);
}

#[test]
fn json_results() {
    let c = Case::new(MIXED);
    let (code, j) = c.json(&["--fuel", "1000000"]);
    assert_eq!(code, 1);
    assert_eq!(
        (j["ok"].as_bool(), j["passed"].as_u64(), j["failed"].as_u64()),
        (Some(false), Some(1), Some(5))
    );
    let keys: Vec<_> = j.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["failed", "ok", "passed", "runtime_cache", "tests", "warnings"]);
    assert!(j["runtime_cache"]["served"].is_boolean());
    let tests = j["tests"].as_array().unwrap();
    let names: Vec<_> = tests.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["adds", "adds_wrong", "asserts", "errs", "indexes", "loops"]);
    let t = &tests[0];
    assert_eq!(
        (t["ok"].as_bool(), t["error"].is_null(), t["log"].as_str()),
        (Some(true), true, Some(""))
    );
    assert!(t["ms"].as_f64().unwrap() > 0.0);
    let e = &tests[1]["error"];
    assert_eq!(e["kind"], "runtime");
    assert_eq!(e["message"], "assert_eq failed\n  left: 3\n right: 4");
    assert_eq!(
        (e["file"].as_str(), e["line"].as_u64(), e["col"].as_u64()),
        (Some(c.app.as_str()), Some(7), Some(19))
    );
    assert!(e["hint"].is_null());
    assert_eq!(
        (
            tests[3]["error"]["kind"].as_str(),
            tests[3]["error"]["message"].as_str()
        ),
        (Some("err"), Some("Err(\"no\")"))
    );
    assert_eq!(tests[5]["error"]["kind"], "fuel");
}

#[test]
fn filter_and_exit_codes() {
    let c = Case::new(MIXED);
    let (code, out, err) = c.kio(&["--filter", "adds"]);
    assert_eq!(code, 1, "{err}");
    assert!(out.starts_with("ok   adds\nFAIL adds_wrong\n"), "{out}");
    assert!(out.ends_with("1 passed, 1 failed\n"), "{out}");
    let pass = Case::new("#[test]\nfn a() {}\n#[test]\nfn b() -> Result<(), Str> { Ok(()) }\n");
    // No `main`: `kio test` does not need one.
    let (code, out, err) = pass.kio(&[]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "ok   a\nnote: a asserts nothing and reaches no contract\nok   b\n2 passed, 0 failed\n"
        ),
        "{err}"
    );
    // A filter that matches nothing is a usage error; a file with no tests passes.
    let (code, out, err) = pass.kio(&["--filter", "zzz"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("no test matches `zzz`"), "{err}");
    let (code, j) = pass.json(&["--filter", "zzz"]);
    assert_eq!((code, j["errors"][0]["kind"].as_str()), (2, Some("usage")));
    let none = Case::new("fn main() {}\n");
    let (code, out, _) = none.kio(&[]);
    assert_eq!((code, out.as_str()), (0, "0 passed, 0 failed\n"));
    // A bad limit is a usage error before any test runs.
    for bad in [["--fuel", "abc"], ["--memory", "0"], ["--stack", "99999999"]] {
        let (code, out, err) = pass.kio(&bad);
        assert_eq!((code, out.as_str()), (2, ""), "{bad:?}");
        assert!(err.contains(bad[0]), "{err}");
    }
    let g = pass.file("bad.grants", "--timeout x\n");
    let (code, _, err) = pass.kio(&["--grants", &g]);
    assert_eq!(code, 2, "{err}");
    // A check error, a usage error and a grant flag on the command line: exit 2.
    let bad = Case::new("#[test]\nfn a() { assert(1, \"m\"); }\n");
    let (code, out, err) = bad.kio(&[]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("expected Bool, found Int"), "{err}");
    let (code, j) = bad.json(&[]);
    assert_eq!(
        (code, j["ok"].as_bool(), j["errors"][0]["kind"].as_str()),
        (2, Some(false), Some("check"))
    );
    let (code, _, err) = pass.kio(&["--bogus", "1"]);
    assert_eq!(code, 2, "{err}");
    let (code, _, err) = pass.kio(&["--dir", "d=."]);
    assert_eq!(code, 2);
    assert!(err.contains("`--dir` is not a flag of kio test"), "{err}");
    // `kio run` and `kio check` still need `main`.
    let (code, _, err) = kio_in(pass.dir.path(), &["check", &pass.app]);
    assert_eq!(code, 1);
    assert!(err.contains("no `main` function"), "{err}");
    // L35: `kio check`'s hint says how a module is checked and tested.
    let app = &pass.app;
    let hint = format!(
        "  hint: a module is checked through a program that declares `mod app;`; `kio test {app}` runs its tests\n"
    );
    assert!(err.ends_with(&hint), "{err}");
    let (code, _, err) = kio_in(pass.dir.path(), &["run", &pass.app]);
    assert_eq!(code, 1);
    assert!(err.ends_with("  hint: add `fn main() { .. }`\n"), "{err}");
    // No `pub` item and no test: a program missing its `main`.
    let script = write(pass.dir.path(), "script.kio", "fn helper() {}\n");
    let (code, _, err) = kio_in(pass.dir.path(), &["check", &script]);
    assert_eq!(code, 1);
    assert!(err.ends_with("  hint: add `fn main() { .. }`\n"), "{err}");
}

#[test]
fn default_grants() {
    let src = r#"
#[test]
fn dir(d: Dir) -> Result<(), IoErr> {
  assert_eq(d.list("")?, []);
  d.write("a", "x".to_bytes())?;
  assert_eq(d.read("a")?.to_str(), "x");
  Ok(())
}

#[test]
fn dir_again(d: Dir) -> Result<(), IoErr> { assert_eq(d.list("")?, []); Ok(()) }

#[test]
fn stores(k: Kv, db: Db) -> Result<(), Str> {
  k.set("a", "1".to_bytes()).map_err(|e| "kv")?;
  assert_eq(k.keys("")
    .map_err(|e| "kv")?, ["a"]);
  db.exec("CREATE TABLE t (x INTEGER)", []).map_err(|e| "db")?;
  Ok(())
}

#[test]
fn clock(c: Clock) { assert_eq(c.now_ms(), 1767225600000); }

#[test]
fn rng(r: Rng) { assert_eq(r.int(0, 1000000), 0); }

#[test]
fn logs(log: Log) { let _ = log.write("one"); let _ = log.write("two"); assert(false, "after the log"); }

#[test]
fn quiet(log: Log) { let _ = log.write("not shown"); }
"#;
    let c = Case::new(src);
    let (_, j) = c.json(&[]);
    let tests = j["tests"].as_array().unwrap();
    let by = |n: &str| tests.iter().find(|t| t["name"] == n).unwrap();
    for n in ["dir", "dir_again", "stores", "clock", "quiet"] {
        assert!(by(n)["ok"].as_bool().unwrap(), "{n}: {}", by(n));
    }
    // Seed 1, as `kio run --rng r=seed:1` gives.
    let msg = by("rng")["error"]["message"].as_str().unwrap();
    let run = Case::new("fn main(r: Rng) -> Int { r.int(0, 1000000) }");
    let (_, out, _) = kio_in(run.dir.path(), &["run", &run.app, "--rng", "r=seed:1"]);
    assert_eq!(msg, format!("assert_eq failed\n  left: {}\n right: 0", out.trim()));
    assert_eq!(by("logs")["log"], "one\ntwo\n");
    assert_eq!(by("quiet")["log"], "not shown\n");
    let (_, out, _) = c.kio(&["--filter", "logs"]);
    assert!(out.contains("  log:\n    one\n    two\n"), "{out}");
    let (_, out, _) = c.kio(&["--filter", "quiet"]);
    assert_eq!(
        out,
        "ok   quiet\nnote: quiet asserts nothing and reaches no contract\n1 passed, 0 failed\n"
    );
    // Every temporary directory is gone.
    let left: Vec<_> = std::fs::read_dir(c.dir.path().join("tmp")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn grants_file_overrides_a_default() {
    let c = Case::new(
        r#"#[test]
fn reads(fx: Dir) -> Result<(), IoErr> { assert_eq(fx.read("in.txt")?.to_str(), "hello"); Ok(()) }

#[test]
fn writes(fx: Dir) -> Result<(), IoErr> { fx.write("x", "y".to_bytes()) }

#[test]
fn fresh(d: Dir) -> Result<(), IoErr> { assert_eq(d.list("")?, []); Ok(()) }
"#,
    );
    let fx = c.dir.path().join("fixtures");
    std::fs::create_dir(&fx).unwrap();
    std::fs::write(fx.join("in.txt"), "hello").unwrap();
    // `--clock other` names no parameter of these tests: left out, not an error.
    let g = c.file(
        "t.grants",
        &format!("--dir fx={}:ro\n--clock other=fixed:5\n", fx.display()),
    );
    let (code, j) = c.json(&["--grants", &g]);
    assert_eq!(code, 1);
    let tests = j["tests"].as_array().unwrap();
    assert!(tests[0]["ok"].as_bool().unwrap(), "{}", tests[0]);
    assert!(tests[1]["ok"].as_bool().unwrap(), "{}", tests[1]);
    let e = &tests[2]["error"];
    assert_eq!(e["kind"], "grant");
    assert_eq!(
        e["message"],
        "`fx` is granted `:ro` but the program can write it (`fx write`)"
    );
    assert_eq!(std::fs::read_dir(&fx).unwrap().count(), 1);
}

#[test]
fn grants_file_checks_still_apply() {
    let c = Case::new("#[test]\nfn t(d: Dir) {}\n");
    // A writable dir holding the program's source (H28).
    let g = c.file("src.grants", &format!("--dir d={}\n", c.dir.path().display()));
    let (code, j) = c.json(&["--grants", &g]);
    assert_eq!(code, 1);
    let msg = j["tests"][0]["error"]["message"].as_str().unwrap();
    assert!(msg.contains("contains the program's own source"), "{msg}");
    // The grants file inside a granted dir.
    let inner = c.dir.path().join("data");
    std::fs::create_dir(&inner).unwrap();
    let g = write(&inner, "in.grants", &format!("--dir d={}\n", inner.display()));
    let (_, j) = c.json(&["--grants", &g]);
    let msg = j["tests"][0]["error"]["message"].as_str().unwrap();
    assert!(msg.contains("is inside `--dir d="), "{msg}");
    // Server grants are not for tests.
    let g = c.file("srv.grants", "--listen 127.0.0.1:0\n");
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("`--listen` is not for kio test"), "{err}");
}

/// L30: a test needing a grant the file lacks is told the flag that grants its type.
#[test]
fn a_missing_grant_names_its_flag() {
    let c = Case::new(
        "#[test]\nfn a(api: Http) {}\n#[test]\nfn b(key: Hmac) {}\n#[test]\nfn c(admin: Secret) {}\n#[test]\nfn d(hours: Value) {}\n",
    );
    let hints = |args: &[&str]| {
        let (code, j) = c.json(args);
        assert_eq!(code, 1);
        (0..4)
            .map(|i| j["tests"][i]["error"]["hint"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let none = "name it in a --grants file: ";
    assert_eq!(
        hints(&[]),
        [
            format!("{none}`--http api=..`"),
            format!("{none}`--hmac key=..`"),
            format!("{none}`--secret admin=..`"),
            format!("{none}`--value hours=..`"),
        ]
    );
    let g = c.file("t.grants", "--rng r=seed:2\n");
    assert_eq!(hints(&["--grants", &g])[2], format!("add `--secret admin=..` to {g}"));
}

#[test]
fn http_and_hmac_only_from_the_grants_file() {
    let c = Case::new(
        "#[test]\nfn t(api: Http) {}\n#[test]\nfn h(key: Hmac) {}\n#[test]\nfn s(req: Incoming, res: Outgoing) {}\n",
    );
    let (code, j) = c.json(&[]);
    assert_eq!(code, 1);
    let e = |i: usize| &j["tests"][i]["error"];
    assert_eq!(
        (e(0)["message"].as_str(), e(0)["hint"].as_str()),
        (
            Some("test `h` needs `key: Hmac`"),
            Some("name it in a --grants file: `--hmac key=..`")
        )
    );
    assert_eq!(e(1)["message"], "test `s` needs `req: Incoming`");
    assert_eq!(
        (e(2)["message"].as_str(), e(2)["kind"].as_str()),
        (Some("test `t` needs `api: Http`"), Some("grant"))
    );
    let g = c.file("t.grants", "--http api=example.com\n");
    let (_, j) = c.json(&["--grants", &g, "--filter", "t"]);
    assert!(j["tests"][0]["ok"].as_bool().unwrap(), "{j}");
}

#[test]
fn a_test_in_a_module() {
    let c = Case::new("mod util;\n#[test]\nfn root() { assert_eq(util::double(2), 4); }\n");
    c.file(
        "util.kio",
        "pub fn double(n: Int) -> Int { n * 2 }\n#[test]\nfn doubles() { assert_eq(double(3), 7); }\n",
    );
    let (code, out, err) = c.kio(&[]);
    assert_eq!(code, 1, "{err}");
    let util = c.dir.path().join("util.kio");
    let want = format!(
        "ok   root\nFAIL util::doubles\n  {}:3:16: assert_eq failed\n    left: 6\n   right: 7\n1 passed, 1 failed\n",
        util.display()
    );
    assert_eq!(out, want);
}

#[test]
fn messages_are_escaped_in_text() {
    // A message that tries to print a forged result line and clear the screen.
    let src = "#[test]\nfn forges() { let mut b = \"\".to_bytes(); b.push(27);\n  assert(false, \"x\\nok   other\\n9 passed, 0 failed\\r\" + b.to_str() + \"[2J\"); }\n";
    let c = Case::new(src);
    let (code, out, _) = c.kio(&[]);
    assert_eq!(code, 1);
    let want = format!(
        "FAIL forges\n  {}:3:3: assertion failed: x\\nok   other\\n9 passed, 0 failed\\r\\u{{1b}}[2J\n0 passed, 1 failed\n",
        c.app
    );
    assert_eq!(out, want);
    // `--json` carries the message as it is.
    let (_, j) = c.json(&[]);
    assert_eq!(
        j["tests"][0]["error"]["message"],
        "assertion failed: x\nok   other\n9 passed, 0 failed\r\u{1b}[2J"
    );
}

/// H30: `kio run` escapes a run-time error's message, and `main`'s `Err`, as `kio test` does.
#[test]
fn run_errors_are_escaped_in_text() {
    let esc = "let mut b = \"\".to_bytes(); b.push(27);";
    let forge = "\"x\\nok: forged\\r\" + b.to_str() + \"[2J\"";
    let c = Case::new(&format!("fn main() {{ {esc}\n  assert(false, {forge}); }}\n"));
    let tmp = c.dir.path().join("tmp");
    let (code, _, err) = kio_in(&tmp, &["run", &c.app]);
    assert_eq!(code, 1);
    let want = "x\\nok: forged\\r\\u{1b}[2J";
    assert_eq!(err, format!("{}:2:3: error: assertion failed: {want}\n", c.app));
    let (_, out, _) = kio_in(&tmp, &["run", "--json", &c.app]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["errors"][0]["message"], "assertion failed: x\nok: forged\r\u{1b}[2J");

    let e = c.file(
        "e.kio",
        &format!("fn main() -> Result<(), Str> {{ {esc}\n  Err({forge}) }}\n"),
    );
    let (code, _, err) = kio_in(&tmp, &["run", &e]);
    assert_eq!(code, 1);
    // H105: `main`'s `Err` keeps its line ends, each following line indented.
    assert_eq!(err, "error: x\n  ok: forged\\r\\u{1b}[2J\n");

    // A diagnostic quoting a source character escapes it too.
    let l = c.file("l.kio", "fn main() -> Int { 1 \u{1b}[2J }\n");
    let (code, _, err) = kio_in(&tmp, &["check", &l]);
    assert_eq!(code, 1);
    assert!(err.contains("unexpected character `\\u{1b}`"), "{err:?}");
}

/// H62: `main`'s `Ok(v)` prints as a `main` returning `v` would: a `Str` raw on stdout (unicode,
/// newlines and an ESC byte as they are, as `fn main() -> Str` prints them), other values in
/// source form, `Ok(())` nothing, one level unwrapped. `--json`'s `value` is unchanged. The
/// interpreter's value text is the compiled one's, so the host prints the same from either.
#[test]
fn main_ok_prints_its_payload() {
    let make = r#"let mut b = "".to_bytes(); b.push(27); let s = "a\né\t\"q\" \\ " + b.to_str() + "[2J";"#;
    let raw = "a\n\u{e9}\t\"q\" \\ \u{1b}[2J\n";
    let c = Case::new(&format!("fn main() -> Result<Str, Str> {{ {make} Ok(s) }}\n"));
    let tmp = c.dir.path().join("tmp");
    let run = |f: &str| kio_in(&tmp, &["run", f]);
    let ok = |out: &str| (0, out.to_string(), String::new());
    let plain = c.file("plain.kio", &format!("fn main() -> Str {{ {make} s }}\n"));
    assert_eq!(run(&plain), ok(raw));
    assert_eq!(run(&c.app), ok(raw));
    let (_, out, _) = kio_in(&tmp, &["run", "--json", &c.app]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["value"], raw.trim_end_matches('\n'));

    for (ty, val, want) in [
        ("Int", "42", "42\n"),
        ("()", "()", ""),
        ("Option<Str>", r#"Some("x")"#, "Some(\"x\")\n"),
        ("Result<(), Int>", "Err(3)", "Err(3)\n"),
        ("List<Str>", r#"["a"]"#, "[\"a\"]\n"),
    ] {
        let f = c.file("v.kio", &format!("fn main() -> Result<{ty}, Str> {{ Ok({val}) }}\n"));
        assert_eq!(run(&f), ok(want), "{ty}");
    }
    let f = c.file("e.kio", "fn main() -> Result<Int, Str> { Err(\"no\") }\n");
    assert_eq!(run(&f), (1, String::new(), "error: no\n".to_string()));

    let src = std::fs::read_to_string(&c.app).unwrap();
    let limits = kio_host::Limits::default;
    let compiled = kio_host::Kio::new(limits()).unwrap().run(&src, vec![]);
    let interp = kio_host::Interp::new(limits()).unwrap().run(&src, vec![]);
    assert_eq!(compiled.unwrap().unwrap().value, interp.unwrap().unwrap().value);
}

/// H105: `main`'s `Err(Str)` prints as lines, every one after the first indented two spaces, so
/// none starts as a host line (`error:`) does; any other control character is still escaped, and
/// `--json`'s `error` and the exit code are unchanged. A non-`Str` error is unchanged.
#[test]
fn main_err_prints_as_indented_lines() {
    let c =
        Case::new("fn main() -> Result<(), Str> { Err(\"broken links:\\na.html -> b.html\\nc.html -> d.html\") }\n");
    let tmp = c.dir.path().join("tmp");
    let want = "error: broken links:\n  a.html -> b.html\n  c.html -> d.html\n";
    assert_eq!(kio_in(&tmp, &["run", &c.app]), (1, String::new(), want.to_string()));
    let (code, out, _) = kio_in(&tmp, &["run", "--json", &c.app]);
    assert_eq!(code, 1);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        j["errors"][0]["message"],
        "broken links:\na.html -> b.html\nc.html -> d.html"
    );

    let esc = "let mut b = \"\".to_bytes(); b.push(27);";
    let forge = c.file(
        "f.kio",
        &format!("fn main() -> Result<(), Str> {{ {esc}\n  Err(\"x\\nerror: forged\\n\" + b.to_str() + \"[2J\") }}\n"),
    );
    let (code, _, err) = kio_in(&tmp, &["run", &forge]);
    assert_eq!(code, 1);
    assert_eq!(err, "error: x\n  error: forged\n  \\u{1b}[2J\n");
    assert!(!err.lines().skip(1).any(|l| l.starts_with("error:")), "{err}");

    let int = c.file("i.kio", "fn main() -> Result<(), Int> { Err(3) }\n");
    assert_eq!(
        kio_in(&tmp, &["run", &int]),
        (1, String::new(), "error: 3\n".to_string())
    );
}

/// L47 (b): compiled, an `assert_eq` failure shows `left:` and `right:` on lines of their own,
/// the values unquoted and escaped; an `assert` message shaped like one stays one line.
#[test]
fn assert_eq_shows_left_and_right_lines() {
    let c = Case::new("fn main() {\n  assert_eq(\"a\\nb`\", \"c\");\n}\n");
    let tmp = c.dir.path().join("tmp");
    let (code, _, err) = kio_in(&tmp, &["run", &c.app]);
    assert_eq!(code, 1);
    let want = "error: assert_eq failed\n  left: \"a\\nb`\"\n right: \"c\"\n";
    assert_eq!(err, format!("{}:2:3: {want}", c.app));
    let forge = c.file(
        "f.kio",
        "fn main() { assert(false, \"x\\nassert_eq failed\\n  left: 1\\n right: 2\"); }\n",
    );
    let (code, _, err) = kio_in(&tmp, &["run", &forge]);
    assert_eq!(code, 1);
    let want = "error: assertion failed: x\\nassert_eq failed\\n  left: 1\\n right: 2\n";
    assert_eq!(err, format!("{forge}:1:13: {want}"));
}

/// L47 (b): `left:` and `right:` lines come from where the error is made, not its text: an
/// `expect` message with the same three lines is one escaped line, compiled and in `--json`
/// (which gives `left` and `right` for a failed `assert_eq` only).
#[test]
fn an_expect_shaped_like_assert_eq_stays_one_line() {
    let src = "#[test]\nfn eq() { assert_eq(1, 2); }\n#[test]\nfn forged() { let x: Option<Int> = None;\n  let _ = x.expect(\"assert_eq failed\\n  left: 1\\n right: 2\"); }\n";
    let c = Case::new(src);
    let (code, out, _) = c.kio(&[]);
    assert_eq!(code, 1);
    let want = format!(
        "FAIL eq\n  {0}:2:11: assert_eq failed\n    left: 1\n   right: 2\nFAIL forged\n  {0}:5:11: assert_eq failed\\n  left: 1\\n right: 2\n0 passed, 2 failed\n",
        c.app
    );
    assert_eq!(out, want);
    let (_, j) = c.json(&[]);
    let tests = j["tests"].as_array().unwrap();
    let e = &tests[0]["error"];
    assert_eq!((e["left"].as_str(), e["right"].as_str()), (Some("1"), Some("2")));
    let e = &tests[1]["error"];
    assert_eq!(e["message"], "assert_eq failed\n  left: 1\n right: 2");
    assert!(e.get("left").is_none() && e.get("right").is_none(), "{e}");
}

/// L28 1 and 5: a diagnostic is `file:line:col:`, and a `\` in it is shown once: in a quoted
/// escape, in an `assert_eq` value already written as a literal, in an `assert` message. A
/// newline and ESC are still escaped (H30).
#[test]
fn backslashes_are_not_doubled() {
    let c = Case::new("fn main() -> Str {\n  \"\\u{d800}\" }\n");
    let tmp = c.dir.path().join("tmp");
    let (code, _, err) = kio_in(&tmp, &["check", &c.app]);
    assert_eq!(code, 1);
    let want = "error: `\\u{d800}` is a surrogate, not a character\n  hint: a `Str` holds Unicode scalar values: write the code point a UTF-16 pair encodes, as `\\u{1f600}`\n";
    assert_eq!(err, format!("{}:2:4: {want}", c.app));

    let src = "#[test]\nfn quotes() { assert_eq(\"x\\\"y\", \"x\\\\y\"); }\n#[test]\nfn says() { let mut b = \"\".to_bytes(); b.push(27);\n  assert(false, \"a\\\\b\\n\" + b.to_str()); }\n";
    let t = Case::new(src);
    let (code, out, _) = t.kio(&[]);
    assert_eq!(code, 1);
    let want = format!(
        "FAIL quotes\n  {0}:2:15: assert_eq failed\n    left: \"x\\\"y\"\n   right: \"x\\\\y\"\nFAIL says\n  {0}:5:3: assertion failed: a\\b\\n\\u{{1b}}\n0 passed, 2 failed\n",
        t.app
    );
    assert_eq!(out, want);
}

#[test]
fn grants_match_by_name_and_type() {
    let c = Case::new(
        r#"#[test]
fn signs(k: Hmac) { assert(k.sign("m".to_bytes()).is_ok(), "signs"); }

#[test]
fn sets(k: Kv) -> Result<(), KvErr> { k.set("a", "1".to_bytes()) }
"#,
    );
    let key = c.file("key", "secret");
    let g = c.file("t.grants", &format!("--hmac k=file:{key}\n"));
    let (code, j) = c.json(&["--grants", &g]);
    assert_eq!(code, 0, "{j}");
    assert_eq!(j["passed"], 2);
}

/// T3: `--json` gives each test's fuel and peak memory, `--verbose` shows them, and an example
/// test over `--listen`'s per-request fuel gets a note.
#[test]
fn fuel_and_peak_memory() {
    let c = Case::new(
        r#"#[test]
fn heavy() { let mut i = 0; while i < 1500000 { i += 1; } assert_eq(i, 1500000); }

#[test]
fn heavy_fails() { let mut i = 0; while i < 1500000 { i += 1; } assert(false, "late"); }

#[test]
fn prop(n: Int) { assert_eq(n, n); }

#[test]
fn small() { assert_eq(1 + 1, 2); }

#[test]
fn ungranted(api: Http) {}
"#,
    );
    let (code, j) = c.json(&["--cases", "3"]);
    assert_eq!(code, 1, "{j}");
    let t = &j["tests"];
    let used = |i: usize| {
        (
            t[i]["fuel"].as_u64().unwrap(),
            t[i]["peak_memory"].as_u64().unwrap() >> 10,
        )
    };
    let (heavy, fails, prop, small) = (used(0), used(1), used(2), used(3));
    assert!(heavy.0 > 10_000_000 && fails.0 > 10_000_000, "{j}");
    assert!(prop.0 > 0 && small.0 < 10_000_000 && small.1 > 0, "{j}");
    // A test whose run never started used nothing.
    assert_eq!((t[4]["fuel"].is_null(), t[4]["peak_memory"].is_null()), (true, true));

    let commas = |n: u64| {
        let s = n.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    };
    let note = |name: &str, f: u64| {
        format!(
            "note: {name} used {} fuel; --listen gives each request 10,000,000 (raise it with --fuel)\n",
            commas(f)
        )
    };
    let app = &c.app;
    let failures = format!(
        "FAIL heavy_fails\n  {app}:5:65: assertion failed: late\n{}",
        note("heavy_fails", fails.0)
    );
    let ungranted =
        "FAIL ungranted\n  test `ungranted` needs `api: Http`\n  hint: name it in a --grants file: `--http api=..`\n";
    let (code, out, _) = c.kio(&["--cases", "3"]);
    assert_eq!(code, 1);
    let want = format!(
        "ok   heavy\n{}{failures}ok   prop  (3 cases compiled; seed 1)\nok   small\n{ungranted}3 passed, 2 failed\n",
        note("heavy", heavy.0)
    );
    assert_eq!(out, want);

    let (code, out, _) = c.kio(&["--cases", "3", "--verbose"]);
    assert_eq!(code, 1);
    // `--verbose` also says where the runtime's native code came from (C18); its counts vary.
    let runtime: Vec<&str> = out.lines().filter(|l| l.starts_with("runtime: ")).collect();
    assert_eq!(runtime.len(), 1, "{out}");
    assert!(
        runtime[0].contains(" cache hits, ") && runtime[0].ends_with(" misses)"),
        "{out}"
    );
    let out: String = out
        .lines()
        .filter(|l| !l.starts_with("runtime: "))
        .map(|l| format!("{l}\n"))
        .collect();
    let v = |(f, kb): (u64, u64)| format!("  (fuel {}; peak memory {kb} KB)", commas(f));
    let failures = failures.replacen("heavy_fails\n", &format!("heavy_fails{}\n", v(fails)), 1);
    let want = format!(
        "ok   heavy{}\n{}{failures}ok   prop  (3 cases compiled; seed 1){}\nok   small{}\n{ungranted}3 passed, 2 failed\n",
        v(heavy),
        note("heavy", heavy.0),
        v(prop),
        v(small)
    );
    assert_eq!(out, want);
}

/// T4a: what `hook: Http` answers in the fake tests below.
const HOOK: &str = "# hook.http: one entry per response\nPOST /v1/events\n503\n---\nPOST /v1/events\n200\nContent-Type: application/json\nx-two: b\n\n{\"ok\":true}\n---\nGET /v1/status?full=1\n200\n\nup\n---\nGET /v1/down\n503\n---\nGET /moved\n302\nlocation: /v1/status?full=1\n---\nPOST /v1/slow\ntimeout\n---\nGET /v1/dead\nunreachable\n";

const FAKE: &str = r#"fn post(hook: Http, p: Str) -> Result<HttpResponse, HttpErr> { hook.send("POST", p, [], "x".to_bytes(), 0) }

#[test]
fn answers(hook: Http) -> Result<(), HttpErr> {
    assert_eq(post(hook, "/v1/events")?.status, 503);
    let r = post(hook, "/v1/events")?;
    assert_eq(r.status, 200);
    assert_eq(r.headers, ["content-type: application/json", "x-two: b"]);
    assert_eq(r.body.to_str(), "{\"ok\":true}");
    assert_eq(post(hook, "/v1/events")?.status, 200);
    assert_eq(hook.get("/v1/status?full=1")?.to_str(), "up");
    assert_eq(hook.get("/v1/down"), Err(HttpErr::Status(503)));
    assert_eq(hook.get("/moved"), Err(HttpErr::Status(302)));
    assert_eq(hook.send("GET", "/moved", [], "".to_bytes(), 0)?.status, 302);
    Ok(())
}

#[test]
fn slow(hook: Http) { assert_eq(post(hook, "/v1/slow"), Err(HttpErr::Timeout)); }

#[test]
fn typo(hook: Http) -> Result<(), HttpErr> {
    assert_eq(post(hook, "/v1/events")?.status, 503);
    assert_eq(post(hook, "/v1/evnts"), Err(HttpErr::Denied));
    assert(false, "after");
    Ok(())
}

#[test]
fn handled(hook: Http) { assert_eq(post(hook, "/nowhere"), Err(HttpErr::Denied)); }

#[test]
fn put(hook: Http) {
    let m = "PU" + "T";
    assert_eq(hook.send(m, "/v1/events", [], "".to_bytes(), 0), Err(HttpErr::Denied));
    assert(false, "after put");
}

#[test]
fn dead(hook: Http) { assert_eq(hook.get("/v1/dead"), Err(HttpErr::Unreachable)); }
"#;

#[test]
fn a_fake_answers_from_its_file() {
    let c = Case::new(FAKE);
    let hook = c.file("hook.http", HOOK);
    let g = c.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-methods hook=POST\n"),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 1, "{err}");
    let app = &c.app;
    // An unmatched request is `Denied`, and listed when its test fails; a method not granted is
    // `Denied` before any lookup, so it is not listed; an `unreachable` entry is `Unreachable` (H38).
    let want = format!(
        "ok   answers\nok   dead\nok   handled\nFAIL put\n  {app}:36:5: assertion failed: after put\nok   slow\nFAIL typo\n  {app}:25:5: assertion failed: after\n  hook: 2 requests, 1 unmatched: POST /v1/evnts\n4 passed, 2 failed\n"
    );
    assert_eq!(out, want, "{err}");
    let (_, j) = c.json(&["--grants", &g]);
    let t = &j["tests"];
    assert_eq!(
        t[5]["unmatched"],
        serde_json::json!(["hook: 2 requests, 1 unmatched: POST /v1/evnts"])
    );
    assert!(t[2]["unmatched"].is_null() && t[3]["unmatched"].is_null(), "{j}");
    // `timeout` answers at once, not after the real 10 s timeout: within 2 s of `handled`, which
    // also sends one request (a busy CI runner varies by hundreds of ms).
    let ms = |i: usize| t[i]["ms"].as_f64().unwrap();
    assert!(ms(4) < ms(2) + 2000.0, "{j}");
}

/// A test grants file's fake is refused everywhere else, by name.
#[test]
fn a_fake_is_refused_outside_kio_test() {
    let t = tempfile::tempdir().unwrap();
    let hook = write(t.path(), "hook.http", HOOK);
    let spec = format!("hook=fake:{hook}");
    let refusal = format!(
        "kio: --http {spec}: a fake answers tests only\n  hint: grant a host (--http hook=https://hooks.example); a fake belongs in the grants file kio test reads\n"
    );
    let main = write(t.path(), "main.kio", "fn main(hook: Http) -> Int { 1 }\n");
    let (code, out, err) = kio_in(t.path(), &["run", &main, "--http", &spec]);
    assert_eq!((code, out.as_str(), err.as_str()), (2, "", refusal.as_str()));
    let g = write(t.path(), "g.grants", &format!("--http {spec}\n"));
    let (code, _, err) = kio_in(t.path(), &["run", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal.as_str()));
    let (code, _, err) = kio_in(t.path(), &["check", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal.as_str()));
    let app = write(
        t.path(),
        "app.kio",
        "fn main(req: Incoming, res: Outgoing, hook: Http) -> Result<(), WebErr> { res.send(200, [], [], \"ok\".to_bytes()) }\n",
    );
    let (code, _, err) = kio_in(t.path(), &["run", &app, "--listen", "127.0.0.1:0", "--http", &spec]);
    assert_eq!((code, err.as_str()), (2, refusal.as_str()));
    let (code, out, err) = kio_in(t.path(), &["review", &main, "--base", &main, "--grants", &g]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("a fake answers tests only"), "{out}{err}");
    assert!(
        out.contains("a fake belongs in the grants file kio test reads"),
        "{out}{err}"
    );
}

#[test]
fn a_fake_file_error_names_its_line() {
    let c = Case::new("#[test]\nfn t(hook: Http) {}\n");
    let methods = "GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS";
    let cases = [
        (
            "POST /a\n200\n---\nFETCH /b\n200\n",
            format!("4: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        (
            "# c\n\nPOST a\n200\n",
            format!("3: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        (
            "POST /a\n200\n---\n",
            format!("4: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        (
            "POST /a\n2000\n",
            "2: expected a status 100-599, timeout or unreachable".into(),
        ),
        (
            "POST /a\n",
            "2: expected a status 100-599, timeout or unreachable".into(),
        ),
        (
            "POST /a\nunreachable\n\nbody\n",
            "4: expected --- after unreachable".into(),
        ),
        ("POST /a\n200\nok\n\nbody\n", "3: expected name: value".into()),
        ("POST /a\ntimeout\n\nbody\n", "4: expected --- after timeout".into()),
        (
            "",
            format!("1: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        (
            "POST /a\n+200\n",
            "2: expected a status 100-599, timeout or unreachable".into(),
        ),
        // A path no request could carry would never match.
        (
            "POST //a\n200\n",
            format!("1: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        (
            "POST /a#b\n200\n",
            format!("1: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
        // A terminal escape in FILE is named by its line, never printed.
        (
            "POST /a\n200\n---\nPOST /x\u{1b}[31m\n200\n",
            format!("4: expected METHOD /path or METHOD https://host/path ({methods})"),
        ),
    ];
    for (text, want) in cases {
        let hook = c.file("hook.http", text);
        let g = c.file(
            "t.grants",
            &format!("--http hook=fake:{hook}\n--http-methods hook=POST\n"),
        );
        let (code, out, err) = c.kio(&["--grants", &g]);
        assert!(!err.contains('\u{1b}'), "{err:?}");
        assert_eq!(
            (code, out.as_str(), err),
            (2, "", format!("kio: {hook}:{want}\n")),
            "{text:?}"
        );
    }
    // An entry for a method the grant does not allow.
    let hook = c.file("hook.http", "POST /a\n200\n---\nPUT /x\n200\n");
    let g = c.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-methods hook=post\n"),
    );
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, err),
        (2, format!("kio: {hook}:4: PUT /x: --http hook grants only GET, POST\n  hint: add PUT to --http-methods hook, or drop the entry\n"))
    );
}

#[test]
fn a_fake_file_follows_the_grants_file_rules() {
    let c = Case::new("#[test]\nfn t(hook: Http, d: Dir) {}\n");
    let data = c.dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let inner = write(&data, "hook.http", HOOK);
    let spec = format!("hook=fake:{inner}");
    let g = c.file("t.grants", &format!("--http {spec}\n--dir d={}\n", data.display()));
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, err),
        (2, format!("kio: --http {spec}: `{inner}` is inside `--dir d={}`; the program could rewrite its next run's answers\n  hint: give kio a fake file of its own\n", data.display()))
    );
    // Read-only, the program cannot change it.
    let g = c.file(
        "t.grants",
        &format!(
            "--http {spec}\n--http-methods hook=POST\n--dir d={}:ro\n",
            data.display()
        ),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 0, "{out}{err}");
    let hook = c.file("hook.http", HOOK);
    std::fs::hard_link(&hook, c.dir.path().join("other")).unwrap();
    let spec = format!("hook=fake:{hook}");
    let g = c.file("t.grants", &format!("--http {spec}\n"));
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, err),
        (2, format!("kio: --http {spec}: `{hook}` has other hard links; the program could rewrite its next run's answers through one\n  hint: give kio a fake file of its own\n"))
    );
    let g = c.file("t.grants", "--http hook=fake:missing.http\n");
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 2);
    assert!(
        err.starts_with(&format!("kio: {g}:1: `--http hook=fake:missing.http`: nothing at ")),
        "{err}"
    );
    let dir = c.dir.path().display().to_string();
    let g = c.file("t.grants", &format!("--http hook=fake:{dir}\n"));
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, err),
        (2, format!("kio: --http hook=fake:{dir}: not a regular file\n"))
    );
    // A database's sidecar is its file too.
    let wal = c.file("app.db-wal", HOOK);
    let db = c.dir.path().join("app.db").display().to_string();
    let spec = format!("hook=fake:{wal}");
    let g = c.file("t.grants", &format!("--http {spec}\n--db db={db}\n"));
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, err),
        (2, format!("kio: --http {spec}: `{wal}` is a file of `--db db`; the program could rewrite its next run's answers\n  hint: give kio a fake file of its own\n"))
    );
}

/// A CRLF FILE answers as an LF one; a property may not take a fake `Http`.
#[test]
fn a_fake_in_crlf_and_in_a_property() {
    let c = Case::new(
        r#"#[test]
fn crlf(hook: Http) -> Result<(), HttpErr> {
    let r = hook.send("GET", "/c", [], "".to_bytes(), 0)?;
    assert_eq(r.headers, ["x-a: 1"]);
    assert_eq(r.body.to_str(), "one\ntwo");
    Ok(())
}

#[test]
fn prop(hook: Http, n: Int) { assert_eq(n, n); }
"#,
    );
    let hook = c.file("hook.http", "GET /c\r\n200\r\nx-a: 1\r\n\r\none\r\ntwo\r\n");
    let g = c.file("t.grants", &format!("--http hook=fake:{hook}\n"));
    let (code, j) = c.json(&["--grants", &g]);
    assert_eq!(code, 1, "{j}");
    assert!(j["tests"][0]["ok"].as_bool().unwrap(), "{j}");
    assert_eq!(
        j["tests"][1]["error"]["message"],
        "a property may not take `hook: Http` yet; a fake's answers are counted per test, not per case"
    );
}

/// `--http-header` applies to a fake as to a real grant, and its value reaches nothing.
#[test]
fn a_fakes_header_value_appears_nowhere() {
    let c = Case::new(
        r#"#[test]
fn sends(hook: Http) -> Result<(), HttpErr> {
    assert_eq(hook.send("POST", "/v1/events", ["Authorization: mine"], "".to_bytes(), 0), Err(HttpErr::Invalid));
    assert_eq(hook.send("POST", "/v1/events", [], "".to_bytes(), 0)?.status, 503);
    assert_eq(hook.send("POST", "/v1/nope", [], "".to_bytes(), 0), Err(HttpErr::Denied));
    assert(false, "show everything");
    Ok(())
}
"#,
    );
    let hook = c.file("hook.http", HOOK);
    let g = c.file(
        "t.grants",
        &format!(
            "--http hook=fake:{hook}\n--http-methods hook=POST\n--http-header hook=Authorization:env:KIO_T4A_SECRET\n"
        ),
    );
    let secret = "t4a-secret-value-81f2";
    let tmp = c.dir.path().join("tmp");
    for json in [false, true] {
        let mut args = vec!["test", c.app.as_str(), "--grants", g.as_str()];
        args.extend(json.then_some("--json"));
        let o = Command::new(env!("CARGO_BIN_EXE_kio"))
            .args(&args)
            .env("TMPDIR", &tmp)
            .env("KIO_T4A_SECRET", secret)
            .output()
            .unwrap();
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(o.status.code(), Some(1), "{out}{err}");
        assert!(
            out.contains("hook: 2 requests, 1 unmatched: POST /v1/nope"),
            "{out}{err}"
        );
        assert!(!out.contains(secret) && !err.contains(secret), "{out}{err}");
    }
    let mut stack = vec![c.dir.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            match p.is_dir() {
                true => stack.push(p),
                false => assert!(
                    !String::from_utf8_lossy(&std::fs::read(&p).unwrap()).contains(secret),
                    "{p:?}"
                ),
            }
        }
    }
}

/// T4b: a fake's requests, recorded into the test's `sent: Dir`.
const RECORD: &str = r#"#[test]
fn records(hook: Http, sent: Dir) -> Result<(), IoErr> {
    let bin = match "00ff0d0a2d2d2d0a80".from_hex() { Some(b) => b, None => "".to_bytes() };
    let rs = hook.send_all([
        HttpRequest { method: "POST", path: "/v1/events?x=1", headers: ["X-Id: 7"], body: "{\"id\":1}".to_bytes(), timeout_ms: 0 },
        HttpRequest { method: "POST", path: "/bin", headers: [], body: bin, timeout_ms: 0 },
    ]);
    assert_eq(rs.len(), 2);
    assert_eq(sent.list("")?, ["hook-1", "hook-2"]);
    assert_eq(sent.read("hook-1")?.to_str(), "POST /v1/events?x=1\nx-id: 7\nauthorization: <injected>\n\n{\"id\":1}");
    let mut want = "POST /bin\nauthorization: <injected>\n\n".to_bytes();
    want.extend(bin);
    assert_eq(sent.read("hook-2")?, want);
    // Refused by the host before the lookup: no record. Unmatched: recorded, it was sent.
    assert_eq(hook.send("PU" + "T", "/v1/events", [], "".to_bytes(), 0), Err(HttpErr::Denied));
    assert_eq(hook.get("/nowhere"), Err(HttpErr::Denied));
    assert_eq(sent.list("")?.len(), 3);
    assert_eq(sent.read("hook-3")?.to_str(), "GET /nowhere\nauthorization: <injected>\n\n");
    Ok(())
}

#[test]
fn numbers_per_test(hook: Http, sent: Dir) -> Result<(), IoErr> {
    let _ = hook.get("/v1/status");
    assert_eq(sent.list("")?, ["hook-1"]);
    Ok(())
}

#[test]
fn taken(hook: Http, sent: Dir) -> Result<(), IoErr> {
    sent.create("hook-1", "mine".to_bytes())?;
    let _ = hook.get("/v1/status");
    Ok(())
}

#[test]
fn without_sent(hook: Http, out: Dir) -> Result<(), IoErr> {
    assert_eq(hook.get("/v1/status"), Ok("up".to_bytes()));
    assert_eq(out.list("")?.len(), 0);
    Ok(())
}
"#;

#[test]
fn a_fake_records_what_it_was_sent() {
    let c = Case::new(RECORD);
    let hook = c.file(
        "hook.http",
        "POST /v1/events?x=1\n200\n---\nPOST /bin\n201\n---\nGET /v1/status\n200\n\nup\n",
    );
    let key = c.file("key.txt", "Bearer s3cret-t4b");
    let g = c.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-methods hook=POST\n--http-header hook=Authorization:file:{key}\n--http-record hook=sent\n"),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "ok   numbers_per_test\nok   records\nFAIL taken\n  --http-record hook: cannot write `hook-1`: File exists (os error 17); a record is a new file, so leave `hook-*` names to the host\nok   without_sent\n3 passed, 1 failed\n"
        ),
        "{err}"
    );
}

/// H57: a fake entry may name an origin, and the fake stands in for the origins its entries
/// name: a URL elsewhere (or a path, on two or more) is `Denied` before the fake, as on a real
/// grant, and not recorded. A URL is answered by its entries in any spelling of the origin, else
/// by its path's; a record keeps the request line as the program gave it.
const ORIGINS: &str = r#"
#[test]
fn one(target: Http, sent: Dir) -> Result<(), IoErr> {
    assert_eq(target.get("https://a.example/health"), Ok("a".to_bytes()));
    assert_eq(target.get("https://A.EXAMPLE:443/health"), Ok("a".to_bytes()));
    assert_eq(target.get("/health"), Ok("bare".to_bytes()));
    assert_eq(target.get("/only"), Ok("only".to_bytes()));
    assert_eq(target.get("https://a.example/other"), Err(HttpErr::Denied));
    assert_eq(target.get("https://b.example/health"), Err(HttpErr::Denied));
    assert_eq(target.get("http://a.example/health"), Err(HttpErr::Denied));
    assert_eq(target.get("https://u@a.example/health"), Err(HttpErr::Denied));
    assert_eq(sent.read("target-2")?.to_str(), "GET https://A.EXAMPLE:443/health\n\n");
    assert_eq(sent.list("")?.len(), 5);
    Ok(())
}

#[test]
fn set(many: Http) {
    assert_eq(many.get("https://a.example/health"), Ok("a".to_bytes()));
    assert_eq(many.get("https://b.example/health"), Ok("b".to_bytes()));
    assert_eq(many.get("https://b.example/ping"), Ok("pong".to_bytes()));
    assert_eq(many.get("/ping"), Err(HttpErr::Denied));
    assert_eq(many.get("https://c.example/ping"), Err(HttpErr::Denied));
}
"#;

#[test]
fn a_fake_tells_origins_apart() {
    let c = Case::new(ORIGINS);
    let one = c.file(
        "one.http",
        "GET https://a.example/health\n200\n\na\n---\nGET /health\n200\n\nbare\n---\nGET https://a.example/only\n200\n\nonly\n",
    );
    let many = c.file(
        "many.http",
        "GET https://a.example/health\n200\n\na\n---\nGET https://b.example/health\n200\n\nb\n---\nGET /ping\n200\n\npong\n",
    );
    let g = c.file(
        "t.grants",
        &format!("--http target=fake:{one}\n--http-record target=sent\n--http many=fake:{many}\n"),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, out.as_str()),
        (0, "ok   one\nok   set\n2 passed, 0 failed\n"),
        "{err}"
    );
    // An entry's URL is checked as a request's is.
    let bad = c.file("bad.http", "GET https://a.example#x/health\n200\n");
    let g = c.file("bad.grants", &format!("--http target=fake:{bad}\n"));
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("bad.http:1: expected METHOD /path or METHOD https://host/path"),
        "{err}"
    );
    // A fake standing in for two origins refuses `--http-header`, as the real set does.
    let g = c.file(
        "header.grants",
        &format!("--http target=fake:{one}\n--http-record target=sent\n--http many=fake:{many}\n--http-header many=Authorization:env:H57_UNSET\n"),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert!(
        code != 0 && format!("{out}{err}").contains("the grant lists 2 origins, so the header would go to each"),
        "{code} {out}{err}"
    );
}

#[test]
fn a_record_is_refused_outside_its_rules() {
    let c = Case::new("#[test]\nfn t(hook: Http, sent: Dir) {}\n");
    let hook = c.file("hook.http", "GET /a\n200\n");
    let fake = format!("--http hook=fake:{hook}\n");
    let data = c.dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let cases = [
        (
            "--http hook=example.com\n--http-record hook=sent\n".to_string(),
            "kio: --http-record hook=sent: hook is not a fake\n  hint: a real grant's requests are in the audit log (--audit)\n".to_string(),
        ),
        (
            format!("{fake}--http-record other=sent\n"),
            "kio: --http-record other=sent: other is not a fake\n  hint: a real grant's requests are in the audit log (--audit)\n".into(),
        ),
        (
            format!("{fake}--http-record hook=sent\n--dir sent={}\n", data.display()),
            "kio: --http-record hook=sent: the file grants `--dir sent`, and records go to a fresh temporary Dir\n  hint: remove --dir sent\n".into(),
        ),
        (
            format!("{fake}--http-record hook=../sent\n"),
            "kio: --http-record hook=../sent: expected grant=dir\n  hint: name a fake Http grant and a Dir parameter: `--http-record hook=sent`\n".into(),
        ),
        (
            format!("{fake}--http-record hook=sent\n--http-record hook=other\n"),
            "kio: --http-record hook=other: `hook` is recorded twice\n  hint: give one --http-record hook\n".into(),
        ),
    ];
    for (grants, want) in cases {
        let g = c.file("t.grants", &grants);
        let (code, out, err) = c.kio(&["--grants", &g]);
        assert_eq!((code, out.as_str(), err), (2, "", want), "{grants}");
    }
    let (code, _, err) = c.kio(&["--http-record", "hook=sent"]);
    assert_eq!(
        (code, err.as_str()),
        (2, "kio: `--http-record` is not a flag of kio test\n  hint: name grants in a --grants file, one flag per line\n")
    );
    // Every other command refuses it, on the command line and in a grants file.
    let refusal = "kio: `--http-record` is not a flag of kio run\n  hint: it records a fake's requests for kio test\n";
    let t = c.dir.path();
    let main = write(t, "main.kio", "fn main(hook: Http) -> Int { 1 }\n");
    let (code, _, err) = kio_in(t, &["run", &main, "--http-record", "hook=sent"]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let g = write(t, "g.grants", "--http-record hook=sent\n");
    let (code, _, err) = kio_in(t, &["run", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let (code, _, err) = kio_in(t, &["check", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let app = write(
        t,
        "server.kio",
        "fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> { res.send(200, [], [], \"ok\".to_bytes()) }\n",
    );
    let (code, _, err) = kio_in(
        t,
        &["run", &app, "--listen", "127.0.0.1:0", "--http-record", "hook=sent"],
    );
    assert_eq!((code, err.as_str()), (2, refusal));
    let (code, out, err) = kio_in(t, &["review", &main, "--base", &main, "--grants", &g]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("`--http-record` is not a flag of kio run"), "{out}{err}");
}

/// A record's bytes beyond its body are charged to `--io`, so large headers sent many times
/// stop the run at the budget, the records written so far within it.
#[test]
fn records_are_charged_to_io() {
    let c = Case::new(
        r#"#[test]
fn floods(hook: Http, sent: Dir, log: Log) -> Result<(), LogErr> {
    let mut v = "a";
    for _ in 0..12 { v = v + v; }
    let mut hs: List<Str> = [];
    for _ in 0..16 { hs.push("x-big: " + v); }
    for i in 0..100 {
        let _ = hook.send("POST", "/a", hs, "".to_bytes(), 0);
        log.write(i.to_str())?;
    }
    Ok(())
}
"#,
    );
    let hook = c.file("hook.http", "POST /a\n200\n");
    let g = c.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-methods hook=POST\n--http-record hook=sent\n"),
    );
    let (code, j) = c.json(&["--grants", &g, "--io", "1"]);
    assert_eq!(code, 1, "{j}");
    let t = &j["tests"][0];
    assert_eq!(
        (&t["error"]["message"], &t["error"]["hint"]),
        (
            &serde_json::json!("too much I/O (limit 1 MB)"),
            &serde_json::json!("raise it with --io")
        ),
        "{j}"
    );
    // Each send returned before its line was logged: that many records were written.
    let written = t["log"].as_str().unwrap().lines().count();
    let head = "POST /a\n".len() + 16 * "x-big: \n".len() + 16 * 4096 + 1;
    assert!(
        written >= 10 && written * head <= 1 << 20,
        "{written} records of {head} bytes"
    );
}

#[test]
fn a_record_no_test_takes_is_refused() {
    let c = Case::new("#[test]\nfn t(hook: Http, sent: Dir) {}\n\n#[test]\nfn u(snet: Dir) {}\n");
    let hook = c.file("hook.http", "GET /a\n200\n");
    let g = c.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-record hook=snet\n"),
    );
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (2, "", "kio: --http-record hook=snet: no test takes both `hook: Http` and `snet: Dir`\n  hint: give the Dir parameter's name after `=`, or add `snet: Dir` to the test that takes `hook: Http`\n")
    );
}

/// T8: a record binds per test, as every grant does: one test grants file serves two entries,
/// the app's tests recording, the worker's taking neither the fake nor its `Dir`.
#[test]
fn one_grants_file_serves_two_entries() {
    let app = Case::new(
        "#[test]\nfn posts(hook: Http, sent: Dir) -> Result<(), IoErr> {\n    let _ = hook.get(\"/a\");\n    assert_eq(sent.list(\"\")?, [\"hook-1\"]);\n    Ok(())\n}\nfn main() {}\n",
    );
    let t = app.dir.path();
    let worker = write(
        t,
        "worker.kio",
        "#[test]\nfn counts(sent: Dir, out: Dir) -> Result<(), IoErr> {\n    assert_eq(sent.list(\"\")?.len(), 0);\n    Ok(())\n}\nfn main() {}\n",
    );
    let hook = app.file("hook.http", "GET /a\n200\n");
    let g = app.file(
        "t.grants",
        &format!("--http hook=fake:{hook}\n--http-record hook=sent\n"),
    );
    let (code, out, err) = app.kio(&["--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "ok   posts\n1 passed, 0 failed\n"), "{err}");
    let (code, out, err) = kio_in(&t.join("tmp"), &["test", &worker, "--grants", &g]);
    assert_eq!((code, out.as_str()), (0, "ok   counts\n1 passed, 0 failed\n"), "{err}");
}

/// L29: compiled, a test's `unwrap` or `expect` gives the payload, or the stop is that test's
/// FAIL at the call with lang's message; a property's cases also run in the interpreter here.
#[test]
fn unwrap_and_expect_fail_their_test() {
    let c = Case::new(
        r#"enum E { Bad(Int) }
#[test]
fn some() { let r: Result<Int, Str> = Ok(4); assert_eq(Some(3).unwrap() + r.expect("four"), 7); }
#[test]
fn none() { let o: Option<Int> = None; let _ = o.unwrap(); }
#[test]
fn none_expect() { let o: Option<Int> = None; let _ = o.expect("needs a value"); }
#[test]
fn err() { let r: Result<Int, Str> = Err("no \"x\""); let _ = r.unwrap(); }
#[test]
fn err_expect() { let r: Result<(), E> = Err(E::Bad(2)); r.expect("parsed"); }
#[test]
fn prop(n: Int) { assume(n < 9223372036854775807); let f = |m: Int| m.checked_add(1).unwrap(); assert_eq(f(n), n + 1); }
#[test]
fn owned() { let xs = [Some("a"), None]; let s = xs[0].unwrap() + "b"; assert_eq(s, "ab"); let r: Result<List<Str>, Str> = Ok(["x"]); assert_eq(r.unwrap().len(), 1); }
fn main() {}
"#,
    );
    let (code, out, err) = c.kio(&[]);
    assert_eq!(code, 1, "{err}");
    let app = &c.app;
    let want = format!(
        "FAIL err
  {app}:9:63: called `unwrap` on an `Err` value: \"no \\\"x\\\"\"
FAIL err_expect
  {app}:11:58: parsed: E::Bad(2)
FAIL none
  {app}:5:48: called `unwrap` on `None`
FAIL none_expect
  {app}:7:55: needs a value
ok   owned
ok   prop  (100 cases compiled; seed 1; 5 discarded)
ok   some
3 passed, 4 failed
"
    );
    assert_eq!(out, want);
}

/// L39: compiled, `unwrap_err` gives an `Err`'s value (owned, a `Str` and an enum), or fails
/// its test at the call showing the `Ok`'s, as the interpreter does (lang/tests/test_fns.rs).
#[test]
fn unwrap_err_fails_its_test() {
    let c = Case::new(
        r#"enum E { Bad(Int) }
#[test]
fn err() { let r: Result<Int, E> = Err(E::Bad(2)); assert_eq(r.unwrap_err(), E::Bad(2)); }
#[test]
fn owned() { let r: Result<Int, Str> = Err("e"); let s = r.unwrap_err() + "!"; assert_eq(s, "e!"); }
#[test]
fn ok() { let r: Result<Str, E> = Ok("fine \"x\""); let _ = r.unwrap_err(); }
#[test]
fn unit() { let r: Result<(), Str> = Ok(()); let _ = r.unwrap_err(); }
fn main() {}
"#,
    );
    let (code, out, err) = c.kio(&[]);
    assert_eq!(code, 1, "{err}");
    let app = &c.app;
    let want = format!(
        "ok   err
FAIL ok
  {app}:7:61: called `unwrap_err` on an `Ok` value: \"fine \\\"x\\\"\"
ok   owned
FAIL unit
  {app}:9:54: called `unwrap_err` on an `Ok` value: ()
2 passed, 2 failed
"
    );
    assert_eq!(out, want);
}

/// LIB9: a root without `main` that declares modules (a `tests.kio` beside a library) is not
/// called a module.
#[test]
fn check_of_a_test_root_is_not_called_a_module() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "lib.kio", "pub fn one() -> Int { 1 }\n");
    let tests = write(
        t.path(),
        "tests.kio",
        "mod lib;\n#[test]\nfn one() { assert_eq(lib::one(), 1); }\n",
    );
    let (code, _, err) = kio_in(t.path(), &["check", &tests]);
    assert_eq!(code, 1, "{err}");
    let want = format!(
        "tests.kio:1:1: error: no `main` function\n  hint: `kio check` needs `fn main() {{ .. }}`; `kio test {tests}` runs its tests\n"
    );
    assert!(err.ends_with(&want), "{err}");
}

/// LIB16: `--db name=:memory::ro` in a test's grants file is an empty database opened read-only,
/// in a fresh file removed after the run; `kio run` still refuses it.
#[test]
fn a_read_only_empty_database() {
    let c = Case::new(
        r#"fn main(db: Db) {}

#[test]
fn reads(ro: Db) -> Result<(), DbErr> {
  let rows = ro.query("SELECT count(*) FROM sqlite_master", [])?;
  assert_eq(rows[0][0].as_int(), Some(0));
  Ok(())
}

#[test]
fn writes(ro: Db) -> Result<(), DbErr> { ro.exec("CREATE TABLE t (x INTEGER)", [])?; Ok(()) }

#[test]
fn own(db: Db) -> Result<(), DbErr> { db.exec("CREATE TABLE t (x INTEGER)", [])?; Ok(()) }
"#,
    );
    let g = c.file("t.grants", "--db ro=:memory::ro\n");
    let (code, j) = c.json(&["--grants", &g]);
    assert_eq!(code, 1);
    let tests = j["tests"].as_array().unwrap();
    assert_eq!(tests[0]["name"], "own");
    assert!(tests[0]["ok"].as_bool().unwrap(), "{}", tests[0]);
    assert!(tests[1]["ok"].as_bool().unwrap(), "{}", tests[1]);
    let e = &tests[2]["error"];
    assert_eq!(e["kind"], "grant");
    assert_eq!(e["message"], "`ro` is granted read-only but `main` can call `ro exec`");
    assert_eq!(std::fs::read_dir(c.dir.path().join("tmp")).unwrap().count(), 0);
    let tmp = c.dir.path().join("tmp");
    let (code, _, err) = kio_in(&tmp, &["run", &c.app, "--db", "db=:memory::ro"]);
    assert_eq!(code, 2);
    assert!(err.contains("an in-memory database is never read-only"), "{err}");
}

/// LIB16: a discarded `Result` is a warning on stderr from `kio check`, `kio run` and `kio test`
/// (in `--json`, `warnings`), at the expression with its hint; it never changes the exit code.
#[test]
fn a_discarded_result_warns() {
    let c = Case::new(
        "fn f(n: Int) -> Result<Int, Str> { if n > 0 { Ok(n) } else { Err(\"neg\") } }\n\
         fn main() -> Int { f(-1); 7 }\n\
         #[test]\nfn t() { let _ = f(1); }\n",
    );
    let msg = "this `Result<Int, Str>` is discarded, so an `Err` here goes unnoticed";
    let hint = "handle it with `?` or `match`, or write `let _ = ..;` to discard it on purpose";
    let want = format!("app.kio:2:20: warning: {msg}\n  hint: {hint}\n");
    let tmp = c.dir.path().join("tmp");
    let (code, out, err) = kio_in(&tmp, &["check", &c.app]);
    assert_eq!((code, out.starts_with("main : none")), (0, true), "{out}");
    assert!(err.ends_with(&want), "{err}");
    let (code, out, err) = kio_in(&tmp, &["run", &c.app]);
    assert_eq!((code, out.as_str()), (0, "7\n"));
    assert!(err.ends_with(&want), "{err}");
    let (code, out, err) = c.kio(&[]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "ok   t\nnote: t asserts nothing and reaches no contract\n1 passed, 0 failed\n"
        )
    );
    assert!(err.ends_with(&want), "{err}");
    let row = serde_json::json!([{"message": msg, "hint": hint, "file": c.app, "line": 2, "col": 20}]);
    let (code, j) = c.json(&[]);
    assert_eq!((code, &j["warnings"]), (0, &row));
    let (code, out, _) = kio_in(&tmp, &["check", &c.app, "--json"]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, &j["ok"], &j["warnings"]), (0, &serde_json::json!(true), &row));
}

/// L41: a root without `main` whose helper only tests reach may `unwrap`; compiled, a `None`
/// stops the test at the helper's call.
#[test]
fn test_only_helper_unwraps() {
    let c = Case::new(
        r#"fn num(s: Str) -> Int { s.parse_int().unwrap() }
#[test]
fn good() { assert_eq(num("2"), 2); }
#[test]
fn bad() { let _ = num("x"); }
"#,
    );
    let (code, out, err) = c.kio(&[]);
    assert_eq!(code, 1, "{err}");
    let app = &c.app;
    assert_eq!(
        out,
        format!("FAIL bad\n  {app}:1:25: called `unwrap` on `None`\nok   good\n1 passed, 1 failed\n")
    );
}

/// H61: a body after a `base64:` line is those bytes, padding optional and whitespace ignored;
/// a client's not-UTF-8 path is testable through the fake.
#[test]
fn a_fake_body_in_base64_is_bytes() {
    let c = Case::new(
        r#"#[test]
fn binary(hook: Http) -> Result<(), HttpErr> {
    let r = hook.send("GET", "/b", [], "".to_bytes(), 0)?;
    assert_eq(r.body.to_hex(), "ff0068");
    assert_eq(r.body.try_to_str(), None);
    Ok(())
}

#[test]
fn unpadded(hook: Http) -> Result<(), HttpErr> {
    assert_eq(hook.send("GET", "/u", [], "".to_bytes(), 0)?.body.to_str(), "hi");
    Ok(())
}

#[test]
fn empty(hook: Http) -> Result<(), HttpErr> {
    assert_eq(hook.send("GET", "/e", [], "".to_bytes(), 0)?.body.len(), 0);
    Ok(())
}

#[test]
fn text(hook: Http) -> Result<(), HttpErr> {
    assert_eq(hook.send("GET", "/t", [], "".to_bytes(), 0)?.body.to_str(), "base64: no\nYWJj");
    Ok(())
}
"#,
    );
    let hook = c.file(
        "hook.http",
        "GET /b\n200\ncontent-type: application/octet-stream\n\nbase64:\n/w\n  B o\n---\nGET /u\n200\n\nbase64:\r\naGk\n---\nGET /e\n200\n\nbase64:\n---\nGET /t\n200\n\nbase64: no\nYWJj\n",
    );
    let g = c.file("t.grants", &format!("--http hook=fake:{hook}\n"));
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.ends_with("4 passed, 0 failed\n"), "{out}");
}

/// H61: a bad base64 body is refused at its line, with how to write one.
#[test]
fn a_bad_base64_body_names_its_line() {
    let c = Case::new("#[test]\nfn t(hook: Http) {}\n");
    let hint = "  hint: after `base64:`, write the body's bytes in standard base64 (A-Z a-z 0-9 + /, `=` padding optional), as `base64 < body.bin` prints them";
    let ends = "the base64 ends badly: its length, padding or last character is wrong";
    let cases = [
        (
            "GET /a\n200\n\nbase64:\naGk\nYW*j\n",
            "6: `*` is not base64 here".to_string(),
        ),
        (
            "GET /a\n200\n\nbase64:\naGk=\nYWJj\n",
            "6: `Y` is not base64 here".into(),
        ),
        ("GET /a\n200\n\nbase64:\naG-k\n", "5: `-` is not base64 here".into()),
        ("GET /a\n200\n\nbase64:\naG=k\n", "5: `k` is not base64 here".into()),
        (
            "GET /a\n200\n\nbase64:\naGk\u{1b}\n",
            "5: `\\u{1b}` is not base64 here".into(),
        ),
        ("GET /a\n200\n\nbase64:\naGVsb\n\n", format!("5: {ends}")),
        ("GET /a\n200\n\nbase64:\naG==\n", format!("5: {ends}")),
        ("GET /a\n200\n\nbase64:\naGk==\n", format!("5: {ends}")),
        ("GET /a\n200\n\nbase64:\naGl=\n", format!("5: {ends}")),
    ];
    for (text, want) in cases {
        let hook = c.file("hook.http", text);
        let g = c.file("t.grants", &format!("--http hook=fake:{hook}\n"));
        let (code, out, err) = c.kio(&["--grants", &g]);
        assert!(!err.contains('\u{1b}'), "{err:?}");
        assert_eq!(
            (code, out.as_str(), err),
            (2, "", format!("kio: {hook}:{want}\n{hint}\n")),
            "{text:?}"
        );
    }
}

/// H61: a grants file's `--clock now` is the system clock in tests too: one warning before the
/// tests when a test reaches `now.now_ms`; none for a fixed clock or when no test reads it.
#[test]
fn a_system_clock_in_tests_warns() {
    let c = Case::new(
        r#"fn stamp(now: Clock) -> Int { now.now_ms() }
#[test]
fn t(now: Clock) { assert(stamp(now) > 0, "a time"); }
#[test]
fn other() {}
"#,
    );
    let g = c.file("t.grants", "# tests\n--clock now\n");
    let msg = format!("`--clock now` in {g}:2 is the system clock in tests too");
    let hint = "give the tests `--clock now=fixed:2026-01-01T00:00:00Z` in a tests grants file";
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "ok   other\nnote: other asserts nothing and reaches no contract\nok   t\n2 passed, 0 failed\n"
        )
    );
    assert_eq!(err, format!("kio: warning: {msg}\n  hint: {hint}\n"));
    let (code, j) = c.json(&["--grants", &g]);
    let row = serde_json::json!([{"message": msg, "hint": hint, "file": g, "line": 2, "col": 1}]);
    assert_eq!((code, &j["warnings"]), (0, &row));
    // No warning: under a filter that skips the reader; for a fixed clock.
    let (code, _, err) = c.kio(&["--grants", &g, "--filter", "other"]);
    assert_eq!((code, err.as_str()), (0, ""));
    let fixed = c.file("f.grants", "--clock now=fixed:2026-01-01T00:00:00Z\n");
    let (code, _, err) = c.kio(&["--grants", &fixed]);
    assert_eq!((code, err.as_str()), (0, ""));
    // A test that takes the clock but never reads it.
    let c = Case::new("#[test]\nfn t(now: Clock) {}\n");
    let g = c.file("t.grants", "--clock now\n");
    let (code, _, err) = c.kio(&["--grants", &g]);
    assert_eq!((code, err.as_str()), (0, ""));
}

/// H103: `bump` adds one to `n` by a read and a `swap`, at most `tries` times: the tries taken,
/// or -1 when every one lost (`Busy`).
const CONTENDED: &str = r#"fn bump(k: Kv, tries: Int) -> Result<Int, KvErr> {
  for i in 0..tries {
    let old = k.get("n")?;
    let n = match old { Some(b) => b.to_str().parse_int().unwrap_or(0), None => 0 };
    let new = Some((n + 1).to_str().to_bytes());
    if k.swap("n", old, new)? { return Ok(i + 1); }
  }
  Ok(-1)
}

#[test]
fn retries(k: Kv) -> Result<(), KvErr> {
  assert_eq(bump(k, 8)?, 3);
  assert_eq(k.get("n")?, Some("1".to_bytes()));
  assert_eq(bump(k, 8)?, 1);
  assert_eq(k.get("n")?, Some("2".to_bytes()));
  Ok(())
}

#[test]
fn busy(k: Kv) -> Result<(), KvErr> {
  assert_eq(bump(k, 2)?, -1);
  assert_eq(k.get("n")?, None);
  Ok(())
}

#[test]
fn only_a_matching_swap_is_lost(k: Kv) -> Result<(), KvErr> {
  assert_eq(k.swap("n", Some("x".to_bytes()), Some("y".to_bytes()))?, false);
  k.set("n", "0".to_bytes())?;
  assert_eq(k.get("n")?, Some("0".to_bytes()));
  assert_eq(k.add("c", 5)?, 5);
  assert_eq(k.add("c", 1)?, 6);
  assert_eq(k.swap("n", Some("0".to_bytes()), Some("1".to_bytes()))?, false);
  assert_eq(k.swap("n", Some("0".to_bytes()), Some("1".to_bytes()))?, false);
  assert_eq(k.get("n")?, Some("0".to_bytes()));
  assert_eq(k.swap("n", Some("0".to_bytes()), Some("1".to_bytes()))?, true);
  assert_eq(k.get("n")?, Some("1".to_bytes()));
  Ok(())
}

#[test]
fn plain(p: Kv) -> Result<(), KvErr> {
  assert_eq(bump(p, 1)?, 1);
  Ok(())
}

fn main(k: Kv) -> Result<Int, KvErr> { bump(k, 8) }
"#;

/// H103: a `contended:2` store loses the first two swaps that would succeed, fresh per test; a
/// stale swap is not counted, `set` and `add` are unchanged, a store not named is plain.
#[test]
fn a_contended_store_loses_its_first_swaps() {
    let c = Case::new(CONTENDED);
    let g = c.file("t.grants", "--kv k=contended:2\n");
    let (code, out, err) = c.kio(&["--grants", &g]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("4 passed"), "{out}{err}");
}

/// H103: each malformed `contended:N` is a usage error at the grant, naming it.
#[test]
fn a_contended_grant_error_names_it() {
    let c = Case::new(CONTENDED);
    let count = |spec: &str| {
        format!("kio: --kv {spec}: expected the number of swaps to lose, 1 to 10000\n  hint: `--kv k=contended:2` loses the first 2 swaps that would succeed; a file store whose path starts `contended:` is written `./contended:..`\n")
    };
    for (spec, want) in [
        ("k=contended:", count("k=contended:")),
        ("k=contended:x", count("k=contended:x")),
        ("k=contended:0", count("k=contended:0")),
        ("k=contended:10001", count("k=contended:10001")),
        ("k=contended:-1", count("k=contended:-1")),
        ("k=contended:+1", count("k=contended:+1")),
        ("k=contended:007", count("k=contended:007")),
        ("k=contended:data.db", count("k=contended:data.db")),
        ("k=contended:data.db:ro", count("k=contended:data.db:ro")),
        (
            "k=contended:8:ro",
            "kio: --kv k=contended:8:ro: a contended store is written by the test\n  hint: drop `:ro`\n".into(),
        ),
    ] {
        let g = c.file("t.grants", &format!("--kv {spec}\n"));
        let (code, out, err) = c.kio(&["--grants", &g]);
        assert_eq!((code, out.as_str(), err.as_str()), (2, "", want.as_str()), "{spec}");
    }
    // A name granted twice, one of them contended: the spec as written, once, before any test.
    for (two, second) in [
        ("--kv k=contended:1\n--kv k=:memory:\n", "k=:memory:"),
        ("--kv k=:memory:\n--kv k=contended:2\n", "k=contended:2"),
        ("--kv k=contended:1\n--kv k=contended:2\n", "k=contended:2"),
    ] {
        let g = c.file("t.grants", two);
        let want = format!("kio: --kv {second}: `k` is granted twice\n  hint: give each store one name\n");
        let (code, out, err) = c.kio(&["--grants", &g]);
        assert_eq!((code, out.as_str(), err.as_str()), (2, "", want.as_str()), "{two}");
    }
    let g = c.file("t.grants", "--kv k=contended:10000\n");
    let (code, out, err) = c.kio(&["--grants", &g, "--filter", "busy"]);
    assert_eq!(code, 0, "{out}{err}");
}

/// H103: a contended store is refused by every command that is not a test: run, `--listen`,
/// `check --grants`, review's `--grants` and a `kio mcp` tool.
#[test]
fn a_contended_store_is_refused_outside_tests() {
    let t = tempfile::tempdir().unwrap();
    let refusal = "kio: --kv hits=contended:8: contention is simulated in tests only\n  hint: give it in the tests' grants file (`kio test --grants tests.grants`)\n";
    let main = write(t.path(), "main.kio", "fn main(hits: Kv) -> Int { 1 }\n");
    let (code, out, err) = kio_in(t.path(), &["run", &main, "--kv", "hits=contended:8"]);
    assert_eq!((code, out.as_str(), err.as_str()), (2, "", refusal));
    // A spec that names no count may be a file: the hint says how to write one.
    let (code, out, err) = kio_in(t.path(), &["run", &main, "--kv", "hits=contended:data.db"]);
    let file = "kio: --kv hits=contended:data.db: contention is simulated in tests only\n  hint: give it in the tests' grants file (`kio test --grants tests.grants`); a file store whose path starts `contended:` is written `./contended:..`\n";
    assert_eq!((code, out.as_str(), err.as_str()), (2, "", file));
    let g = write(t.path(), "g.grants", "--kv hits=contended:8\n");
    let (code, _, err) = kio_in(t.path(), &["run", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let (code, _, err) = kio_in(t.path(), &["check", &main, "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let app = write(
        t.path(),
        "app.kio",
        "fn main(req: Incoming, res: Outgoing, hits: Kv) -> Result<(), WebErr> { res.send(200, [], [], \"ok\".to_bytes()) }\n",
    );
    let (code, _, err) = kio_in(t.path(), &["run", &app, "--listen", "127.0.0.1:0", "--grants", &g]);
    assert_eq!((code, err.as_str()), (2, refusal));
    let (code, out, err) = kio_in(t.path(), &["review", &main, "--base", &main, "--grants", &g]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("contention is simulated in tests only"), "{out}{err}");
    assert!(out.contains("give it in the tests' grants file"), "{out}{err}");
    let tools = r#"[{"name": "t", "program": "main.kio", "grants": "g.grants", "description": "d"}]"#;
    let tools = write(t.path(), "tools.json", tools);
    let r = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["mcp", "--tools", &tools])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&r.stderr);
    assert_eq!(r.status.code(), Some(1), "{err}");
    assert!(
        err.contains("tool `t`: --kv hits=contended:8: contention is simulated in tests only"),
        "{err}"
    );
}

/// H103: `kio review` runs the tests on a contended store, shows it in the Tests grants line and
/// `--json`'s `tests.fakes`, and kills a mutant that ignores `swap`'s `false`.
#[test]
fn review_kills_an_ignored_lost_swap() {
    let c = Case::new(CONTENDED);
    let old = c.file("old.kio", "fn main() -> Int { 0 }\n");
    let g = c.file("t.grants", "--kv k=contended:2\n");
    let m = c.file(
        "m.mutants",
        "bump: a lost swap counts as stored\n- if k.swap(\"n\", old, new)? {\n+ if k.swap(\"n\", old, new).is_ok() {\n",
    );
    let tmp = c.dir.path().join("tmp");
    let args = [
        "review",
        &c.app,
        "--base",
        &old,
        "--test-grants",
        &g,
        "--mutants",
        "0",
        "--mutations",
        &m,
    ];
    let (_, out, err) = kio_in(&tmp, &args);
    assert!(
        out.contains(&format!("grants: {g} (k contended: 2 swaps lose)")),
        "{out}{err}"
    );
    assert!(
        out.contains(&format!("mutants: 1 of 1 killed ({m} (inside NEW's tree) 1 of 1)")),
        "{out}{err}"
    );
    let mut json = args.to_vec();
    json.push("--json");
    let (_, out, err) = kio_in(&tmp, &json);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    assert_eq!(
        v["tests"]["fakes"],
        serde_json::json!([{"grant": "k", "contended": 2}]),
        "{out}"
    );
}
