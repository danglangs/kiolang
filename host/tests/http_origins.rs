//! H57: an `Http` grant over a fixed set of origins, `--http target=a.example,b.example`. A
//! request names one of them in a URL, or is `denied`; a redirect may go to any of them; each
//! is looked up once per run; `--http-header` is refused on a set.

mod upstream;
use std::path::Path;
use std::process::Command;

/// `(exit code, stdout, stderr)` of `kio args..`.
fn kio(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kio")).args(args).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

/// `main` asks `target` for each of `urls` (computed, so none is checked at start) and returns
/// what each got, `|`-separated: the body, `denied` or `error`.
fn program(urls: &[String]) -> String {
    let calls: Vec<String> = urls.iter().map(|u| format!(r#"g(target, "" + "{u}")"#)).collect();
    format!(
        r#"fn g(t: Http, u: Str) -> Str {{ match t.get(u) {{ Ok(b) => b.to_str(), Err(HttpErr::Denied) => "denied", Err(_) => "error" }} }}
fn main(target: Http) -> Str {{ [{}].join("|") }}"#,
        calls.join(", ")
    )
}

fn paths(u: &upstream::Upstream) -> Vec<String> {
    u.seen.lock().unwrap().iter().map(|s| s.1.clone()).collect()
}

#[test]
fn a_set_reaches_each_origin_and_nothing_else() {
    let (a, b, c) = (upstream::start(), upstream::start(), upstream::start());
    let t = tempfile::tempdir().unwrap();
    let urls = [
        format!("{}/a", a.grant),
        format!("{}/b", b.grant),
        format!("{}/c", c.grant),
        "/bare".to_string(),
        format!("{}/goto/{}/landed", a.grant, b.grant),
        format!("{}/goto/{}/x", a.grant, c.grant),
        // Credentials, a fragment, another scheme, a path smuggling an authority: never sent.
        b.grant.replace("http://", "http://u@") + "/u",
        format!("{}/f#x", b.grant),
        b.grant.replace("http://", "ftp://") + "/s",
        format!("{}//c.example/x", b.grant),
        // No path is `/`; an explicit port that is the origin's is the origin.
        b.grant.clone(),
    ];
    let prog = write(t.path(), "p.kio", &program(&urls));
    let audit = t.path().join("audit.log");
    let grant = format!("target={},{}", a.grant, b.grant);
    let (code, out, err) = kio(&["run", &prog, "--http", &grant, "--audit", audit.to_str().unwrap()]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "GET /a |GET /b |denied|denied|GET /landed |denied|denied|denied|denied|denied|GET / \n"
        ),
        "{err}"
    );
    // Nothing reached the third origin, even as a redirect's target.
    assert!(paths(&c).is_empty(), "{:?}", paths(&c));
    assert_eq!(paths(&b), ["/b", "/landed", "/"]);
    let log = std::fs::read_to_string(&audit).unwrap();
    let start = log.lines().next().unwrap();
    assert!(
        start.contains(&format!(r#""target":"{} {}""#, a.grant, b.grant)),
        "{start}"
    );
    // Each call's `arg` is the URL as the program gave it.
    let calls: Vec<&str> = log.lines().filter(|l| l.contains(r#""method":"get""#)).collect();
    assert_eq!(calls.len(), urls.len(), "{log}");
    for (line, url) in calls.iter().zip(&urls) {
        assert!(line.contains(&format!(r#""arg":"{url}""#)), "{line}");
    }
    assert!(calls[0].contains(r#""result":"ok""#), "{}", calls[0]);
    for i in [2, 3, 5, 6] {
        assert!(calls[i].contains(r#""result":"denied""#), "{}", calls[i]);
    }
    // A hop to another origin of the set names where it went.
    let to = format!(r#""redirects":1,"to":"{}/landed""#, b.grant);
    assert!(calls[4].contains(&to), "{}", calls[4]);
}

#[test]
fn one_origin_takes_a_path_or_its_url() {
    let a = upstream::start();
    let t = tempfile::tempdir().unwrap();
    let other = upstream::start();
    let urls = [
        "/p".to_string(),
        format!("{}/u", a.grant),
        format!("{}/o", other.grant),
        format!("{}/goto/{}/x", a.grant, other.grant),
    ];
    let prog = write(t.path(), "p.kio", &program(&urls));
    let (code, out, err) = kio(&["run", &prog, "--http", &format!("target={}", a.grant)]);
    assert_eq!((code, out.as_str()), (0, "GET /p |GET /u |denied|denied\n"), "{err}");
    assert!(paths(&other).is_empty());
}

#[test]
fn a_bad_set_is_refused_at_start() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "p.kio", &program(&["/x".to_string()]));
    let refused = |spec: &str| {
        let (code, out, err) = kio(&["run", &prog, "--http", &format!("target={spec}")]);
        assert_eq!((code, out.as_str()), (2, ""), "{err}");
        err
    };
    assert_eq!(
        refused("a.example,,b.example"),
        "kio: --http target=a.example,,b.example: empty origin at position 2\n  hint: separate origins with one comma: `a.example,b.example`\n"
    );
    assert_eq!(
        refused("a.example,b.example,https://A.example:443"),
        "kio: --http target=a.example,b.example,https://A.example:443: `https://A.example:443` is listed twice (as https://A.example:443)\n  hint: list each origin once\n"
    );
    let many: Vec<String> = (0..257).map(|i| format!("h{i}.example")).collect();
    let err = refused(&many.join(","));
    assert!(
        err.ends_with(": 257 origins; at most 256\n  hint: split the grant into two `--http` grants\n"),
        "{err}"
    );
    assert!(refused("a.example,ftp://b.example").contains("\"ftp://b.example\": unknown scheme"));
    assert!(refused("a.example,b.example/x").contains("\"b.example/x\": bad host"));
    // One address, two spellings; a space after a comma.
    assert!(refused("http://[::1]:9,http://[0:0:0:0:0:0:0:1]:9").contains("is listed twice (as http://[::1]:9)"));
    assert!(refused("a.example, b.example").contains("origin 2 \" b.example\" has a space around it"));
    // 256 is allowed, as is a trailing nothing-but-one origin.
    let (code, _, err) = kio(&[
        "check",
        &prog,
        "--grants",
        &write(t.path(), "g", &format!("--http target={}\n", many[..256].join(","))),
    ]);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn http_header_is_refused_on_a_set() {
    let t = tempfile::tempdir().unwrap();
    let prog = write(t.path(), "p.kio", &program(&["/x".to_string()]));
    for cmd in ["run", "check"] {
        let g = write(
            t.path(),
            "set.grants",
            "--http target=a.example,b.example\n--http-header target=Authorization:env:H57_UNSET\n",
        );
        let (code, _, err) = kio(&[cmd, &prog, "--grants", &g]);
        assert_eq!(
            (code, err.as_str()),
            (2, "kio: --http-header target=Authorization: the grant lists 2 origins, so the header would go to each\n  hint: grant the origin that needs it by itself, as its own `--http`\n"),
        );
    }
    // On one origin, as before (the variable is read, and is unset).
    let g = write(
        t.path(),
        "one.grants",
        "--http target=a.example\n--http-header target=Authorization:env:H57_UNSET\n",
    );
    let (code, _, err) = kio(&["run", &prog, "--grants", &g]);
    assert_eq!(code, 2);
    assert!(err.contains("`H57_UNSET` is not set"), "{err}");
    assert_eq!(kio(&["check", &prog, "--grants", &g]).0, 0);
}

#[test]
fn methods_apply_to_every_origin() {
    let (a, b) = (upstream::start(), upstream::start());
    let t = tempfile::tempdir().unwrap();
    let send = |u: &str, m: &str| {
        format!(
            r#"match target.send("" + "{m}", "" + "{u}", [], "x".to_bytes(), 0) {{ Ok(r) => r.body.to_str(), Err(_) => "denied" }}"#
        )
    };
    let src = format!(
        "fn main(target: Http) -> Str {{ [{}, {}, {}].join(\"|\") }}",
        send(&format!("{}/p", a.grant), "POST"),
        send(&format!("{}/q", b.grant), "POST"),
        send(&format!("{}/d", b.grant), "DELETE"),
    );
    let prog = write(t.path(), "p.kio", &src);
    let (code, out, err) = kio(&[
        "run",
        &prog,
        "--http",
        &format!("target={},{}", a.grant, b.grant),
        "--http-methods",
        "target=POST",
    ]);
    assert_eq!((code, out.as_str()), (0, "POST /p x|POST /q x|denied\n"), "{err}");
}

/// `kio check --grants` lists a set's origins; a literal URL outside it, or a literal path on
/// it, is refused there and by `kio run` at start.
#[test]
fn literals_are_checked_against_the_set() {
    let t = tempfile::tempdir().unwrap();
    let g = write(
        t.path(),
        "app.grants",
        "--http target=a.example,https://b.example:8443\n--http-methods target=POST\n",
    );
    let ok = write(
        t.path(),
        "ok.kio",
        r#"const B: Str = "https://b.example:8443/h";
fn main(target: Http) -> Bool { target.get("https://A.example/h").is_ok() && target.get(B).is_ok() }"#,
    );
    let (code, out, err) = kio(&["check", &ok, "--grants", &g]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "main : target get\ntarget: Http https://a.example:443, https://b.example:8443 (GET POST)\n"
        ),
        "{err}"
    );
    // Through a helper, as `send`, as a constant: each is the grant's.
    let cases = [
        (
            r#"fn main(target: Http) -> Bool { target.get("https://c.example/x").is_ok() }"#,
            "kio: `target` requests `https://c.example/x`, which `--http target` does not grant: it grants https://a.example:443, https://b.example:8443\n  hint: add the origin to `--http target=`, or fix the URL\n",
        ),
        (
            r#"fn post(api: Http) -> Bool { api.send("POST", "http://a.example/x", [], "".to_bytes(), 0).is_ok() }
fn main(target: Http) -> Bool { post(target) }"#,
            "kio: `target` requests `http://a.example/x`, which `--http target` does not grant: it grants https://a.example:443, https://b.example:8443\n  hint: add the origin to `--http target=`, or fix the URL\n",
        ),
        // Through a function called inside an argument closure, and inside the closure (L53).
        (
            r#"fn with<T>(op: fn(Http) -> T, api: Http) -> T { op(api) }
fn helper(a: Http) -> Bool { a.get("https://c.example/x").is_ok() }
fn main(target: Http) -> Bool { with(|a| helper(a), target) }"#,
            "kio: `target` requests `https://c.example/x`, which `--http target` does not grant: it grants https://a.example:443, https://b.example:8443\n  hint: add the origin to `--http target=`, or fix the URL\n",
        ),
        (
            r#"fn with<T>(op: fn(Http) -> T, api: Http) -> T { op(api) }
fn main(target: Http) -> Bool { with(|a| a.get("https://c.example/y").is_ok(), target) }"#,
            "kio: `target` requests `https://c.example/y`, which `--http target` does not grant: it grants https://a.example:443, https://b.example:8443\n  hint: add the origin to `--http target=`, or fix the URL\n",
        ),
        (
            r#"const U: Str = "/health";
fn main(target: Http) -> Bool { target.get(U).is_ok() }"#,
            "kio: `target` requests `/health`, a path, but `--http target` lists 2 origins: https://a.example:443, https://b.example:8443\n  hint: name the origin in the URL, as `\"https://a.example/health\"`\n",
        ),
    ];
    for (src, want) in cases {
        let prog = write(t.path(), "bad.kio", src);
        for cmd in ["check", "run"] {
            let (code, out, err) = kio(&[cmd, &prog, "--grants", &g]);
            assert_eq!((code, out.as_str(), err.as_str()), (2, "", want), "{cmd}");
        }
    }
    // A one-origin grant: a literal path is as before, a URL outside is refused.
    let one = write(t.path(), "one.grants", "--http target=a.example\n");
    let prog = write(
        t.path(),
        "p.kio",
        r#"fn main(target: Http) -> Bool { target.get("/x").is_ok() }"#,
    );
    assert_eq!(
        kio(&["check", &prog, "--grants", &one]),
        (0, "main : target get\n".into(), String::new())
    );
    let prog = write(
        t.path(),
        "u.kio",
        r#"fn main(target: Http) -> Bool { target.get("https://b.example/x").is_ok() }"#,
    );
    assert_eq!(kio(&["check", &prog, "--grants", &one]).0, 2);
}

/// A `send_all` of 8 requests to each of two origins, then one redirected from the first to
/// the second: the number that succeeded.
fn batch(a: &str, b: &str) -> String {
    format!(
        r#"fn req(u: Str) -> HttpRequest {{ HttpRequest {{ method: "GET", path: u, headers: [], body: "".to_bytes(), timeout_ms: 0 }} }}
fn main(h: Http) -> Int {{
    let a = "{a}";
    let b = "{b}";
    let mut rs: List<HttpRequest> = [];
    for i in 0..8 {{ rs.push(req(a + "/x")); rs.push(req(b + "/y")); }}
    rs.push(req(a + "/goto/" + b + "/z"));
    let mut n = 0;
    for r in h.send_all(rs) {{ if r.is_ok() {{ n += 1; }} }}
    n
}}"#
    )
}

/// Each origin of a set is looked up at most once per run, whatever the requests and hops.
#[test]
fn each_origin_is_looked_up_once_per_run() {
    let (a, b) = (upstream::start(), upstream::start());
    let named = |u: &upstream::Upstream| u.grant.replace("127.0.0.1", "localhost");
    let (a, b) = (named(&a), named(&b));
    let mut origin = kio_host::Origin::parse(&format!("{a},{b}")).unwrap();
    origin.allow_private_addrs();
    for run in 1..=2 {
        let mut kio = kio_host::Kio::new(kio_host::Limits::default()).unwrap();
        let out = kio.run_with(&batch(&a, &b), vec![], vec![("h".into(), origin.clone())]);
        assert_eq!(out.unwrap().unwrap().value, "17");
        assert_eq!(origin.lookups(), 2 * run);
    }
}

/// An IPv6 origin has one spelling: a request in another names it (H57 review).
#[test]
fn ipv6_spellings_are_one_origin() {
    let o = kio_host::Origin::parse("http://[0:0:0:0:0:0:0:1]:9").unwrap();
    assert!(o.admits("http://[::1]:9/x") && o.admits("http://[0::1]:9/x"));
    assert!(!o.admits("http://[::2]:9/x"));
}

/// The host refuses a header on a set however the grant is built.
#[test]
fn inject_is_refused_on_a_set() {
    let mut o = kio_host::Origin::parse("a.example,b.example").unwrap();
    assert!(o
        .inject("Authorization", "k".into())
        .unwrap_err()
        .contains("lists 2 origins"));
    let mut o = kio_host::Origin::parse("a.example").unwrap();
    assert!(o.inject("Authorization", "k".into()).is_ok());
}

/// Compiled and interpreted code agree on every outcome over a set.
#[test]
fn compiled_agrees_with_the_interpreter() {
    let (a, b, c) = (upstream::start(), upstream::start(), upstream::start());
    let urls = [
        format!("{}/a", a.grant),
        format!("{}/b", b.grant),
        format!("{}/c", c.grant),
        "/bare".to_string(),
        format!("{}/goto/{}/landed", a.grant, b.grant),
        format!("{}/goto/{}/x", a.grant, c.grant),
    ];
    let src = program(&urls);
    let origin = || kio_host::Origin::parse(&format!("{},{}", a.grant, b.grant)).unwrap();
    let mut kio = kio_host::Kio::new(kio_host::Limits::default()).unwrap();
    let compiled = kio
        .run_with(&src, vec![], vec![("target".into(), origin())])
        .unwrap()
        .unwrap();
    let mut interp = kio_host::Interp::new(kio_host::Limits::default()).unwrap();
    let interpreted = interp
        .run_with(&src, vec![], vec![("target".into(), origin())])
        .unwrap()
        .unwrap();
    assert_eq!(compiled.value, "GET /a |GET /b |denied|denied|GET /landed |denied");
    assert_eq!(compiled.value, interpreted.value);
    assert!(paths(&c).is_empty());
    assert_eq!(
        batch_value(&a.grant, &b.grant, true),
        batch_value(&a.grant, &b.grant, false)
    );
}

fn batch_value(a: &str, b: &str, compiled: bool) -> String {
    let o = vec![("h".into(), kio_host::Origin::parse(&format!("{a},{b}")).unwrap())];
    let l = kio_host::Limits::default();
    let out = match compiled {
        true => kio_host::Kio::new(l).unwrap().run_with(&batch(a, b), vec![], o),
        false => kio_host::Interp::new(l).unwrap().run_with(&batch(a, b), vec![], o),
    };
    out.unwrap().unwrap().value
}
