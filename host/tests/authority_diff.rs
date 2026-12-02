//! `kio check NEW --base OLD`: the authority diff, its output and exit codes (P1).
use std::path::Path;
use std::process::Command;

/// Write `files` into a new directory under `root` named `side`; the first is the entry.
fn side(root: &Path, side: &str, files: &[(&str, &str)]) -> String {
    let dir = root.join(side);
    std::fs::create_dir(&dir).unwrap();
    for (name, src) in files {
        std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.join(name), src).unwrap();
    }
    dir.join(files[0].0).to_str().unwrap().to_string()
}

/// `kio check new --base old`: exit code, stdout, stderr.
fn diff(old: &[(&str, &str)], new: &[(&str, &str)]) -> (i32, String, String) {
    diff_with(old, new, &[])
}

/// `kio check new --base old` followed by `flags`.
fn diff_with(old: &[(&str, &str)], new: &[(&str, &str)], flags: &[&str]) -> (i32, String, String) {
    let t = tempfile::tempdir().unwrap();
    let (old, new) = (side(t.path(), "old", old), side(t.path(), "new", new));
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["check", &new, "--base", &old])
        .args(flags)
        .output()
        .unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (out.status.code().unwrap(), s(out.stdout), s(out.stderr))
}

const OLD: &str = r#"
fn delete(links: Kv, log: Log) -> Result<(), KvErr> { links.delete("k")?; let _w = log.write("gone"); Ok(()) }
fn main(links: Kv, log: Log) -> Result<(), KvErr> { delete(links, log) }
"#;

#[test]
fn no_change_exits_0() {
    assert_eq!(
        diff(&[("app.kio", OLD)], &[("app.kio", OLD)]),
        (0, "no change in authority\n".into(), "".into())
    );
}

#[test]
fn added_method_exits_3() {
    let new = OLD.replace(
        r#"links.delete("k")?;"#,
        r#"links.delete("k")?; let _k = links.keys("")?;"#,
    );
    let want = "authority added (exit 3); --detail lists each function\n~ links: Kv (+keys)\n";
    assert_eq!(
        diff(&[("app.kio", OLD)], &[("app.kio", &new)]),
        (3, want.into(), "".into())
    );
    let want = "authority added (exit 3)\n~ links: Kv (+keys)\n\n+ delete: links keys\n+ main: links keys\n";
    assert_eq!(
        diff_with(&[("app.kio", OLD)], &[("app.kio", &new)], &["--detail"]),
        (3, want.into(), "".into())
    );
}

#[test]
fn removed_method_exits_0() {
    let new = OLD.replace(r#"let _w = log.write("gone"); "#, "");
    let want = "authority removed only\n~ log: Log (-write)\n";
    assert_eq!(
        diff(&[("app.kio", OLD)], &[("app.kio", &new)]),
        (0, want.into(), "".into())
    );
}

#[test]
fn same_grants_new_function_exits_3_with_the_header() {
    // `main` could already delete, so no grant changes, yet `audit` is new authority (exit 3): the
    // first line says the grants are unchanged and names it (H60).
    let new = OLD.replace(
        "{ delete(links, log) }",
        "{ let _a = audit(links); delete(links, log) }",
    ) + "fn audit(links: Kv) -> Int { let _d = links.delete(\"x\"); 0 }";
    let want = "grants unchanged; new functions reach: audit (exit 3: review these)\n+ audit: links delete\n";
    assert_eq!(
        diff(&[("app.kio", OLD)], &[("app.kio", &new)]),
        (3, want.into(), "".into())
    );
}

#[test]
fn detail_on_no_change_is_no_change() {
    assert_eq!(
        diff_with(&[("app.kio", OLD)], &[("app.kio", OLD)], &["--detail"]),
        (0, "no change in authority\n".into(), "".into())
    );
}

#[test]
fn base_that_fails_to_check_exits_1_and_names_the_base() {
    let (code, out, err) = diff(&[("app.kio", "fn main() -> Int { nope }")], &[("app.kio", OLD)]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("kio: the base program ") && err.contains("old/app.kio does not check"),
        "{err}"
    );
    assert!(err.contains("app.kio:1:20: error:"), "{err}");
}

#[test]
fn new_that_fails_to_check_exits_1_and_names_the_new_side() {
    let (code, _, err) = diff(&[("app.kio", OLD)], &[("app.kio", "fn main() -> Int { nope }")]);
    assert_eq!(code, 1);
    assert!(
        err.starts_with("kio: the new program ") && err.contains("new/app.kio does not check"),
        "{err}"
    );
}

#[test]
fn a_real_call_after_a_shadowing_baseline_exits_3() {
    // The baseline's `api.get` is a local `Map`'s, so the real `Http.get` is added authority.
    let shadow = r#"{ let api: Map<Str, Int> = Map::new(); let _v = api.get("x"); }"#;
    let old = format!("fn main(api: Http) {shadow}");
    let new = format!(r#"fn main(api: Http) {{ {shadow} let _r = api.get("/x"); }}"#);
    let want = "authority added (exit 3); --detail lists each function\n~ api: Http (+get)\n";
    assert_eq!(
        diff(&[("app.kio", &old)], &[("app.kio", &new)]),
        (3, want.into(), "".into())
    );
}

/// The shape of kio-web's links app: a handler, a module with the HTTP helper, and a webhook
/// added to `main` as `hook: Http`. Modules resolve beside each side's entry.
const LINKS_OLD: &str = r#"mod http;
fn create(links: Kv, log: Log) -> Result<Str, KvErr> { links.set("link/a", "x".to_bytes())?; let _w = log.write("made a"); Ok("a") }
fn main(req: Incoming, res: Outgoing, links: Kv, log: Log) -> Result<(), WebErr> {
    let _b = req.body();
    let made = create(links, log);
    res.send(201, [], [], "".to_bytes())?;
    if let Ok(_slug) = made {}
    Ok(())
}
"#;
const HTTP: &str = r#"pub fn post(api: Http, path: Str, body: Str) -> Result<(), Str> {
    match api.send("POST", path, ["content-type: application/json"], body.to_bytes(), 0) { Ok(_r) => Ok(()), Err(_e) => Err("failed") }
}
"#;

#[test]
fn links_webhook_adds_exactly_hook_send_post() {
    let new = LINKS_OLD
        .replace(
            "log: Log) -> Result<(), WebErr>",
            "log: Log, hook: Http) -> Result<(), WebErr>",
        )
        .replace(
            "if let Ok(_slug) = made {}",
            r#"if let Ok(slug) = made { let _r = http::post(hook, "/", slug); }"#,
        );
    let (code, out, err) = diff(
        &[("app.kio", LINKS_OLD), ("http.kio", HTTP)],
        &[("app.kio", &new), ("http.kio", HTTP)],
    );
    let want = "authority added (exit 3); --detail lists each function\n+ hook: Http (send POST)\n";
    assert_eq!((code, out.as_str(), err.as_str()), (3, want, ""));
}

/// kio-web payhook's step 2: a new `Hmac` grant reaching `verify` through `receive`, `handle`
/// and `check_signature`, and a `Clock`. The reviewer reads two lines; `--detail` adds the four
/// functions.
const PAY_OLD: &str = r#"fn handle(req: Incoming) -> Int { req.body().len() }
fn receive(req: Incoming) -> Int { handle(req) }
fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> { let _n = receive(req); res.send(200, [], [], "ok".to_bytes()) }
"#;
const PAY_NEW: &str = r#"fn check_signature(stripe: Hmac, body: Bytes) -> Bool { stripe.verify(body, "".to_bytes()) }
fn handle(req: Incoming, stripe: Hmac, now: Clock) -> Int {
    if now.now_ms() < 0 || !check_signature(stripe, req.body()) { return 0; }
    req.body().len()
}
fn receive(req: Incoming, stripe: Hmac, now: Clock) -> Int { handle(req, stripe, now) }
fn main(req: Incoming, res: Outgoing, stripe: Hmac, now: Clock) -> Result<(), WebErr> { let _n = receive(req, stripe, now); res.send(200, [], [], "ok".to_bytes()) }
"#;

#[test]
fn payhook_step_2_is_two_lines() {
    let summary = "+ stripe: Hmac (verify)\n+ now: Clock (now_ms)\n";
    let want = format!("authority added (exit 3); --detail lists each function\n{summary}");
    let (old, new) = ([("app.kio", PAY_OLD)], [("app.kio", PAY_NEW)]);
    assert_eq!(diff(&old, &new), (3, want, "".into()));
    let funcs = "+ check_signature: stripe verify\n+ handle: stripe verify, now now_ms\n+ main: stripe verify, now now_ms\n+ receive: stripe verify, now now_ms\n";
    let want = format!("authority added (exit 3)\n{summary}\n{funcs}");
    assert_eq!(diff_with(&old, &new, &["--detail"]), (3, want, "".into()));
}

/// E3's false alarm (P6): `create` for `write` on the same grant is covered, so exit 0.
const SAVE_OLD: &str = r#"fn save(out: Dir) -> Result<(), IoErr> { out.write("a", "x".to_bytes()) }
fn main(out: Dir) -> Result<(), IoErr> { save(out) }
"#;

#[test]
fn covered_swap_exits_0() {
    let new = SAVE_OLD.replace("out.write(", "out.create(");
    let (old, new) = ([("app.kio", SAVE_OLD)], [("app.kio", new.as_str())]);
    let line = "~ out: Dir (+create -write); create is covered by write\n";
    assert_eq!(diff(&old, &new), (0, format!("no authority added\n{line}"), "".into()));
    let funcs = "+ main: out create; create is covered by write\n- main: out write\n+ save: out create; create is covered by write\n- save: out write\n";
    let want = format!("no authority added\n{line}\n{funcs}");
    assert_eq!(diff_with(&old, &new, &["--detail"]), (0, want, "".into()));
}

#[test]
fn covering_swap_exits_3() {
    let new = SAVE_OLD.replace("out.write(", "out.create(");
    let want = "authority added (exit 3); --detail lists each function\n~ out: Dir (+write -create)\n";
    assert_eq!(
        diff(&[("app.kio", &new)], &[("app.kio", SAVE_OLD)]),
        (3, want.into(), "".into())
    );
}

#[test]
fn uncovered_gain_beside_a_covered_one_exits_3() {
    let new = SAVE_OLD.replace(
        r#"out.write("a", "x".to_bytes())"#,
        r#"out.remove("b")?; out.create("a", "x".to_bytes())"#,
    );
    let want = "authority added (exit 3); --detail lists each function\n~ out: Dir (+create +remove -write); create is covered by write\n";
    assert_eq!(
        diff(&[("app.kio", SAVE_OLD)], &[("app.kio", &new)]),
        (3, want.into(), "".into())
    );
}

#[test]
fn uncovered_function_gain_behind_covered_grant_lines_shows_functions() {
    // The grant line's gain is covered, but `audit` gains `create` on a parameter its base only
    // read: exit 3, with the function lines shown under the header.
    let old = SAVE_OLD.replace("{ save(out) }", "{ let _a = audit(out); save(out) }")
        + "fn audit(o: Dir) -> Int { let _r = o.read(\"a\"); 0 }\n";
    let new = old
        .replace("out.write(", "out.create(")
        .replace(r#"o.read("a");"#, r#"o.create("b", "y".to_bytes());"#);
    let (code, out, _) = diff(&[("app.kio", &old)], &[("app.kio", &new)]);
    assert_eq!(code, 3);
    assert!(
        out.starts_with("no grant added; new functions reach: audit, main, save (exit 3: review these)\n~ out: Dir"),
        "{out}"
    );
    assert!(out.contains("\n+ audit: o create\n- audit: o read\n"), "{out}");
}

#[test]
fn verdict_follows_the_printed_lines() {
    // `main` reaches no `helper`, so its covered gain is not shown (P8): the verdict reads as the
    // one grant line does.
    let old = r#"fn helper(o: Dir) { let _r = o.write("a", "x".to_bytes()); }
fn main(out: Dir) { let _r = out.remove("a"); }
"#;
    let new = r#"fn helper(o: Dir) { let _r = o.create("a", "x".to_bytes()); }
fn main(out: Dir) {}
"#;
    let want = "authority removed only\n~ out: Dir (-remove)\n";
    assert_eq!(
        diff(&[("app.kio", old)], &[("app.kio", new)]),
        (0, want.into(), "".into())
    );
}

/// `--base` with a grants file names `kio review` instead of falling through to `kio run`'s usage.
#[test]
fn base_with_grants_names_review() {
    let (code, out, err) = diff_with(&[("app.kio", OLD)], &[("app.kio", OLD)], &["--grants", "g"]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(
        err.contains("`kio check --base` compares authority without a grants file"),
        "{err}"
    );
    assert!(err.contains("hint: `kio review NEW --base OLD --grants G`"), "{err}");
}

/// H60: the verdict is the first line; exit 3 whenever any line adds, the grants widened or not.
fn sha(text: &str) -> String {
    lang::digest::to_hex(&lang::digest::sha256(text.as_bytes()))
}

const CLAIM: &str = "pub fn claim(db: Db) -> Result<Int, DbErr> { db.exec(\"update jobs\", []) }\n";
const CLAIM_APP: &str = "fn claim(db: Db) -> Result<Int, DbErr> { db.exec(\"update jobs\", []) }
fn main(db: Db) -> Result<Int, DbErr> { claim(db) }
";
const MOVED_APP: &str = "mod jobqueue;\nfn main(db: Db) -> Result<Int, DbErr> { jobqueue::claim(db) }\n";

#[test]
fn h60_new_grant_exits_3() {
    let new = CLAIM_APP
        .replace("fn main(db: Db)", "fn main(db: Db, now: Clock)")
        .replace("{ claim(db) }", "{ let _t = now.now_ms(); claim(db) }");
    let want = "authority added (exit 3); --detail lists each function\n+ now: Clock (now_ms)\n";
    assert_eq!(
        diff(&[("app.kio", CLAIM_APP)], &[("app.kio", &new)]),
        (3, want.into(), "".into())
    );
}

#[test]
fn h60_new_method_on_a_grant_exits_3() {
    let new = CLAIM_APP.replace("{ claim(db) }", "{ let _r = db.query(\"select 1\", [])?; claim(db) }");
    let (code, out, _) = diff(&[("app.kio", CLAIM_APP)], &[("app.kio", &new)]);
    assert_eq!(code, 3, "{out}");
    assert!(out.starts_with("authority added (exit 3)"), "{out}");
    assert!(out.contains("~ db: Db (+query)\n"), "{out}");
}

#[test]
fn h60_new_method_through_init_exits_3() {
    let old = "fn init(d: Dir) -> Result<Int, IoErr> { Ok(d.read(\"a\")?.len()) }
fn main(n: Int) -> Int { n }
";
    let new = old.replace("Ok(d.read(\"a\")?.len())", "d.write(\"b\", \"x\".to_bytes())?; Ok(0)");
    let (code, out, _) = diff(&[("app.kio", old)], &[("app.kio", &new)]);
    assert_eq!(code, 3, "{out}");
    assert!(out.starts_with("authority added (exit 3)"), "{out}");
    assert!(out.contains("~ d: Dir (+write -read)\n"), "{out}");
}

#[test]
fn h60_same_grants_new_read_only_functions_exit_3_with_the_header() {
    let old = "fn main(d: Dir) -> Result<Int, IoErr> { d.write(\"a\", \"x\".to_bytes())?; Ok(d.read(\"a\")?.len()) }\n";
    let new = old.replace("Ok(d.read(\"a\")?.len())", "size(d)")
        + "fn size(d: Dir) -> Result<Int, IoErr> { Ok(d.read(\"a\")?.len()) }\n";
    let (old, new) = ([("app.kio", old)], [("app.kio", new.as_str())]);
    let want = "grants unchanged; new functions reach: size (exit 3: review these)\n+ size: d read\n";
    assert_eq!(diff(&old, &new), (3, want.into(), "".into()));
    let (code, out, _) = diff_with(&old, &new, &["--json"]);
    assert_eq!(code, 3);
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        (&v["diff"]["added"], &v["diff"]["grants_changed"]),
        (&true.into(), &false.into())
    );
}

#[test]
fn h60_grant_lines_only_removing_say_no_grant_added() {
    let new = OLD.replace(r#"let _w = log.write("gone"); "#, "").replace(
        "{ delete(links, log) }",
        "{ let _a = audit(links); delete(links, log) }",
    ) + "fn audit(links: Kv) -> Int { let _d = links.delete(\"x\"); 0 }";
    let want = "no grant added; new functions reach: audit (exit 3: review these)\n~ log: Log (-write)\n\n+ audit: links delete\n- delete: log write\n- main: log write\n";
    let (code, out, _) = diff(&[("app.kio", OLD)], &[("app.kio", &new)]);
    assert_eq!((code, out.as_str()), (3, want), "{out}");
    let (_, out, _) = diff_with(&[("app.kio", OLD)], &[("app.kio", &new)], &["--json"]);
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        (&v["diff"]["added"], &v["diff"]["grants_changed"]),
        (&true.into(), &true.into())
    );
}

#[test]
fn h60_code_moved_into_a_dependency_with_the_same_reach_exits_3_with_the_header() {
    // A move is new function lines: exit 3 by decision (open_questions 600), named first.
    let deps = format!("jobqueue  lib/jobqueue.kio sha256:{}\n", sha(CLAIM));
    let new = [
        ("app.kio", MOVED_APP),
        ("lib/jobqueue.kio", CLAIM),
        ("kio.deps", deps.as_str()),
    ];
    let want = "grants unchanged; new functions reach: jobqueue::claim (exit 3: review these)\n- claim: db exec\n+ jobqueue::claim: db exec\n\ndep jobqueue added\n";
    assert_eq!(diff(&[("app.kio", CLAIM_APP)], &new), (3, want.into(), "".into()));
}

#[test]
fn h60_dependency_added_that_widens_exits_3() {
    let lib = CLAIM.replace("{ db.exec(", "{ let _r = db.query(\"select 1\", [])?; db.exec(");
    let deps = format!("jobqueue  lib/jobqueue.kio sha256:{}\n", sha(&lib));
    let new = [
        ("app.kio", MOVED_APP),
        ("lib/jobqueue.kio", lib.as_str()),
        ("kio.deps", deps.as_str()),
    ];
    let want = "authority added (exit 3); --detail lists each function\n~ db: Db (+query)\n\ndep jobqueue added\n";
    assert_eq!(diff(&[("app.kio", CLAIM_APP)], &new), (3, want.into(), "".into()));
    let (code, out, _) = diff_with(&[("app.kio", CLAIM_APP)], &new, &["--json"]);
    assert_eq!(code, 3);
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        (&v["diff"]["added"], &v["diff"]["grants_changed"]),
        (&true.into(), &true.into())
    );
}
