//! RV8c: `kio review --envelope POLICY`: an `authority.added` or `grants_widened` reason whose
//! every grant flag is inside an `envelope =` line carries `inside_envelope`, those lines'
//! numbers; outside, `null`. The verdict and exit stay REVIEW REQUIRED, 3.
use std::path::Path;
use std::process::Command;

const DIR: &str = "fn main(d: Dir) -> Result<(), IoErr> { let _ = d.read(\"a\")?; Ok(()) }\n";
const DIRS: &str =
    "fn main(d: Dir, w: Dir) -> Result<(), IoErr> { let _ = d.read(\"a\")?; let _ = w.read(\"a\")?; Ok(()) }\n";
const HTTP: &str = "fn main(h: Http) -> Result<(), IoErr> { let _ = h.get(\"/\"); Ok(()) }\n";
const HTTPS: &str =
    "fn main(h: Http, x: Http) -> Result<(), IoErr> { let _ = h.get(\"/\"); let _ = x.get(\"/\"); Ok(()) }\n";
const SECRET: &str =
    "fn main(d: Dir, s: Secret) -> Result<(), IoErr> { let _ = d.read(\"a\")?; let _ = s.matches(\"x\"); Ok(()) }\n";

/// A checkout at `root` (the working directory): `old/` and `new/` with a program and grants
/// file each, `data/sub`, `data2`, `other`, and the policy.
fn review(root: &Path, old: (&str, &str), new: (&str, &str), policy: Option<&str>) -> (i32, serde_json::Value, String) {
    review_with(root, old, new, policy, &[])
}

/// `review`, with grant flags given after `--grants`.
fn review_with(
    root: &Path,
    (old, og): (&str, &str),
    (new, ng): (&str, &str),
    policy: Option<&str>,
    extra: &[&str],
) -> (i32, serde_json::Value, String) {
    for d in ["old", "new", "tmp", "data/sub", "data2", "other"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("old/app.kio"), old).unwrap();
    std::fs::write(root.join("old/app.grants"), og).unwrap();
    std::fs::write(root.join("new/app.kio"), new).unwrap();
    std::fs::write(root.join("new/app.grants"), ng).unwrap();
    let mut args = vec![
        "review",
        "new/app.kio",
        "--base",
        "old/app.kio",
        "--grants",
        "new/app.grants",
    ];
    args.extend(extra);
    args.push("--json");
    if let Some(p) = policy {
        std::fs::write(root.join("policy"), p).unwrap();
        args.extend(["--envelope", "policy"]);
    }
    let out = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(&args)
        .current_dir(root)
        .env("TMPDIR", root.join("tmp"))
        .env("PATH", root.join("tmp"))
        .env("KIO_ENVELOPE_SECRET", "s3cret")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let v = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    (
        out.status.code().unwrap(),
        v,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Each reason's kind and `inside_envelope` (absent: `"absent"`).
fn inside(v: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
    let rs = v["exit"]["reasons"].as_array().unwrap();
    let key = |r: &serde_json::Value| r.get("inside_envelope").cloned().unwrap_or("absent".into());
    rs.iter()
        .map(|r| (r["kind"].as_str().unwrap().to_string(), key(r)))
        .collect()
}

fn both(lines: serde_json::Value) -> Vec<(String, serde_json::Value)> {
    vec![("added".into(), lines.clone()), ("grants_widened".into(), lines)]
}

/// A `--dir` grant added: inside at or beneath the envelope's path, `:ro` kept; a shared
/// prefix, `..` out of it, `:ro` dropped or a symlink on the way is outside.
#[test]
fn rv8c_dir_paths() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let added = |w: &str, policy: &str| {
        let g = format!("--dir d=data:ro\n--dir w={w}\n");
        let (code, v, err) = review(root, (DIR, "--dir d=data:ro\n"), (DIRS, &g), Some(policy));
        assert_eq!(code, 3, "{v}{err}");
        inside(&v)
    };
    let env = "# what agents may grant\nallow = tests.removed\nenvelope = --dir *=data   # data and beneath\n";
    assert_eq!(added("data/sub", env), both(serde_json::json!([3])));
    assert_eq!(added("./data/sub/../sub", env), both(serde_json::json!([3])));
    assert_eq!(added("data2", env), both(serde_json::json!(null)));
    assert_eq!(added("data/../other", env), both(serde_json::json!(null)));
    // `:ro` in the envelope requires it on the grant.
    let ro = "envelope = --dir *=data:ro\nenvelope = --dir w=data/sub:ro\n";
    assert_eq!(added("data/sub", ro), both(serde_json::json!(null)));
    assert_eq!(added("data/sub:ro", ro), both(serde_json::json!([1, 2])));
    // `:ro` alone is a path to the host, read-write (`./:ro`), on `--kv` and `--db` too.
    assert_eq!(added(":ro", "envelope = --dir *=.:ro\n"), both(serde_json::json!(null)));
    // A name other than the grant's covers nothing; no envelope line approves nothing.
    assert_eq!(
        added("data/sub", "envelope = --dir x=data\n"),
        both(serde_json::json!(null))
    );
    assert_eq!(
        added("data/sub", "allow = tests.removed\n"),
        both(serde_json::json!(null))
    );
    // Without `--envelope` the key is absent.
    let g = "--dir d=data:ro\n--dir w=data/sub\n";
    let (_, v, _) = review(root, (DIR, "--dir d=data:ro\n"), (DIRS, g), None);
    assert_eq!(inside(&v), both("absent".into()));
}

/// A path through a symlink outside the checkout (`kio review` refuses one inside) is outside.
#[test]
fn rv8c_dir_through_a_symlink() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(t.path().join("ext/sub")).unwrap();
    std::os::unix::fs::symlink("sub", t.path().join("ext/link")).unwrap();
    let added = |w: &str| {
        let g = format!("--dir d=data:ro\n--dir w={w}\n");
        let (code, v, err) = review(
            &repo,
            (DIR, "--dir d=data:ro\n"),
            (DIRS, &g),
            Some("envelope = --dir *=../ext\n"),
        );
        assert_eq!(code, 3, "{v}{err}");
        inside(&v)
    };
    assert_eq!(added("../ext/sub"), both(serde_json::json!([1])));
    assert_eq!(added("../ext/link"), both(serde_json::json!(null)));
}

/// A `--kv` or `--db` grant `NAME=:ro` is a writable store at `./:ro`: outside a `:ro` line.
#[test]
fn rv8c_store_named_ro() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    for (flag, ty, call) in [
        ("--kv", "Kv", "s.get(\"a\")"),
        ("--db", "Db", "s.query(\"select 1\", [])"),
    ] {
        let new = format!(
            "fn main(d: Dir, s: {ty}) -> Result<(), IoErr> {{ let _ = d.read(\"a\")?; let _ = {call}; Ok(()) }}\n"
        );
        let g = format!("--dir d=data\n{flag} s=:ro\n");
        let policy = format!("envelope = --dir *=data\nenvelope = {flag} *=.:ro\n");
        let (code, v, err) = review(root, (DIR, "--dir d=data\n"), (&new, &g), Some(&policy));
        assert_eq!(code, 3, "{v}{err}");
        assert_eq!(inside(&v), both(serde_json::json!(null)), "{flag}");
    }
}

/// A grant given on the command line too (`grant-args`) is inside only when the grants file's
/// line, which deploys, is inside as well.
#[test]
fn rv8c_command_line_grant() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let g = "--dir d=data:ro\n--dir w=other\n";
    let (code, v, err) = review_with(
        root,
        (DIRS, g),
        (
            DIRS.replace("w.read", "w.create(\"x\", \"\".to_bytes())?; let _ = w.read")
                .as_str(),
            g,
        ),
        Some("envelope = --dir *=data\n"),
        &["--dir", "w=data/sub"],
    );
    assert_eq!(code, 3, "{v}{err}");
    assert_eq!(inside(&v), vec![("added".to_string(), serde_json::json!(null))]);
}

/// `--http NAME=*.HOST`: one or more whole labels before HOST, the scheme and port equal.
#[test]
fn rv8c_http_subdomains() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let added = |x: &str| {
        let g = format!("--http h=a.internal.example\n--http x={x}\n");
        let policy = "envelope = --http *=*.internal.example\n";
        let (code, v, err) = review(root, (HTTP, "--http h=a.internal.example\n"), (HTTPS, &g), Some(policy));
        assert_eq!(code, 3, "{v}{err}");
        inside(&v)
    };
    assert_eq!(added("b.internal.example"), both(serde_json::json!([1])));
    assert_eq!(added("https://A.B.Internal.Example:443"), both(serde_json::json!([1])));
    for near in [
        "internal.example",
        "xinternal.example",
        "internal.example.evil.com",
        "http://b.internal.example",
        "b.internal.example:8443",
    ] {
        assert_eq!(added(near), both(serde_json::json!(null)), "{near}");
    }
}

/// `--http-methods`: the grant's methods a subset of the line's.
#[test]
fn rv8c_http_methods() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let widened = |methods: &str| {
        let g = format!("--http h=a.example\n--http-methods h={methods}\n");
        let policy = "envelope = --http-methods *=GET,POST\n";
        let (code, v, err) = review(root, (HTTP, "--http h=a.example\n"), (HTTP, &g), Some(policy));
        assert_eq!(code, 3, "{v}{err}");
        inside(&v)
    };
    let one = |x: serde_json::Value| vec![("grants_widened".to_string(), x)];
    assert_eq!(widened("post"), one(serde_json::json!([1])));
    assert_eq!(widened("POST,PUT"), one(serde_json::json!(null)));
}

/// `--LIMIT <= N`: a limit raised within the bound is inside; over it, or removed, outside;
/// every widening line counts, not only the first the reason names.
#[test]
fn rv8c_limits_and_every_line() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let widened = |new: &str, policy: &str| {
        let (code, v, err) = review(root, (DIR, "--dir d=data\n--calls 100\n"), (DIR, new), Some(policy));
        assert_eq!(code, 3, "{v}{err}");
        inside(&v)
    };
    let one = |x: serde_json::Value| vec![("grants_widened".to_string(), x)];
    let env = "envelope = --calls <= 1000\nenvelope = --dir d=data\n";
    assert_eq!(
        widened("--dir d=data\n--calls 1000\n", env),
        one(serde_json::json!([1]))
    );
    assert_eq!(
        widened("--dir d=data\n--calls 1001\n", env),
        one(serde_json::json!(null))
    );
    assert_eq!(widened("--dir d=data\n", env), one(serde_json::json!(null)));
    // The first line inside, the second outside.
    let two = "--calls 500\n--dir d=data\n--memory 64\n";
    let (code, v, err) = review(root, (DIR, "--dir d=data\n"), (DIR, two), Some(env));
    assert_eq!(code, 3, "{v}{err}");
    assert_eq!(v["exit"]["reasons"][0]["what"], "app.grants: + --calls 500");
    assert_eq!(inside(&v), one(serde_json::json!(null)));
}

/// `--secret` is never inside, whatever `*` lines the envelope has; an envelope line naming it
/// is malformed, exit 2 naming the line.
#[test]
fn rv8c_never_inside_and_malformed() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let g = "--dir d=data\n--secret s=env:KIO_ENVELOPE_SECRET\n";
    let env = "envelope = --dir *=.\nenvelope = --http *=*.example\nenvelope = --http-methods *=GET,POST,PUT,DELETE\n";
    let (code, v, err) = review(root, (DIR, "--dir d=data\n"), (SECRET, g), Some(env));
    assert_eq!(code, 3, "{v}{err}");
    assert_eq!(inside(&v), both(serde_json::json!(null)));
    for (line, why) in [
        ("--secret *=env:X", "`--secret` cannot be in an envelope"),
        ("--dir *", "expected `--dir *=PATH`"),
        ("--calls 5", "expected `--calls <= N`"),
        ("--http *=*.1.2.3.4", "`*.` before an IP address"),
        ("--http *=*.254", "`*.` before an IP address or a number"),
        ("--http *=http://*.0.0.1:8080", "`*.` before an IP address or a number"),
        ("--http *=ftp://a.example", "unknown scheme"),
        ("--dir *=:ro", "write `--dir *=.:ro`"),
    ] {
        let policy = format!("# head\nenvelope = {line}\n");
        let (code, v, err) = review(root, (DIR, "--dir d=data\n"), (DIR, "--dir d=data\n"), Some(&policy));
        assert_eq!(code, 2, "{v}{err}");
        let msg = v["errors"][0]["message"].as_str().unwrap();
        assert!(msg.starts_with(&format!("policy:2: envelope `{line}`: ")), "{msg}");
        assert!(msg.contains(why), "{msg}");
        assert!(v["errors"][0]["hint"].as_str().unwrap().contains("never inside"), "{v}");
    }
}
