use lang::{check, report};

mod common;

fn rep(src: &str) -> String {
    report(&check(src, &common::caps()).expect("program checks"))
}

const LOAD: &str = r#"fn load(d: Dir) -> Result<Bytes, IoErr> { d.read("a") }"#;
const SAVE: &str = r#"fn save(o: Dir, b: Bytes) -> Result<(), IoErr> { o.create("b", b) }"#;

#[test]
fn spec_example() {
    let src = format!(
        "{LOAD}\n{SAVE}
fn main(input: Dir, out: Dir) -> Result<(), IoErr> {{ let b = load(input)?; save(out, b) }}
fn pure(n: Int) -> Int {{ n }}"
    );
    let want = "load : d read\nmain : input read, out create\npure : none\nsave : o create";
    assert_eq!(rep(&src), want);
}

#[test]
fn readme_example() {
    // The README shows this file and this exact report.
    let src = include_str!("../../examples/summarize.kio");
    assert_eq!(rep(src), "main      : input read, out create\nsummarize : none");
}

#[test]
fn readme_fx_reports() {
    // The README's pitch and catch show these files and these exact reports.
    let report_kio = include_str!("../../examples/fx/report.kio");
    let leak_kio = include_str!("../../examples/fx/leak.kio");
    let main = "main      : input read, fx get, out write";
    assert_eq!(rep(report_kio), format!("{main}\nsummarize : none"));
    assert_eq!(rep(leak_kio), format!("{main}\nsummarize : fx get"));
}

#[test]
fn two_level_helper_chain() {
    let src = format!(
        "{LOAD}
fn mid(x: Dir) -> Result<Bytes, IoErr> {{ load(x) }}
fn main(input: Dir) -> Result<(), IoErr> {{ let _b = mid(input)?; Ok(()) }}"
    );
    assert_eq!(rep(&src), "load : d read\nmain : input read\nmid  : x read");
}

/// A generic function is listed once: its capability parameters have concrete types, so its
/// authority is the same for every instance. A turbofish call is charged as any call.
#[test]
fn generic_function_listed_once() {
    let src = format!(
        "{LOAD} {SAVE}
fn via<T>(d: Dir, x: T) -> T {{ let _b = load(d); x }}
fn put<T>(o: Dir, x: T) -> T {{ let _r = save(o, \"\".to_bytes()); x }}
fn main(input: Dir, out: Dir) -> Int {{ via(input, 1) + via(input, \"a\").len() + put::<Int>(out, 2) }}"
    );
    let want = "load : d read\nmain : input read, out create\nput  : o create\nsave : o create\nvia  : d read";
    assert_eq!(rep(&src), want);
}

#[test]
fn mutual_recursion_gives_both_the_union() {
    let src = r#"
fn ping(a: Dir, n: Int) -> Result<(), IoErr> {
    let _b = a.read("r")?;
    if n > 0 { pong(a, n - 1) } else { Ok(()) }
}
fn pong(b: Dir, n: Int) -> Result<(), IoErr> {
    let x = b.read("r")?;
    let _ = ping(b, n);
    b.create("w", x)
}
fn main(d: Dir) -> Result<(), IoErr> { ping(d, 3) }"#;
    assert_eq!(
        rep(src),
        "main : d create read\nping : a create read\npong : b create read"
    );
}

#[test]
fn unused_capability_is_omitted() {
    let src = r#"
fn f(a: Dir, b: Dir) -> Result<Bytes, IoErr> { b.read("x") }
fn g(a: Dir) -> Int { 1 }
fn main(x: Dir, y: Dir) -> Result<(), IoErr> { let _b = f(x, y)?; Ok(()) }"#;
    assert_eq!(rep(src), "f    : b read\ng    : none\nmain : y read");
}

#[test]
fn untaken_branch_is_reported() {
    let src = r#"
fn main(d: Dir) -> Result<(), IoErr> {
    if false { d.create("x", "y".to_bytes()) } else { Ok(()) }
}"#;
    assert_eq!(rep(src), "main : d create");
}

#[test]
fn for_loops_are_walked() {
    let src = format!(
        "{LOAD}\nfn main(d: Dir) {{ for x in [1] {{ let _b = load(d); }} for i in 0..1 {{ let _c = d.read(\"a\"); }} }}"
    );
    assert_eq!(rep(&src), "load : d read\nmain : d read");
}

#[test]
fn dir_list_write_remove_exists_check_and_report() {
    let src = r#"
fn main(d: Dir) -> Result<Bool, IoErr> {
    let names: List<Str> = d.list("")?;
    d.write("a", "x".to_bytes())?;
    d.remove("a")?;
    let e: Bool = d.exists("a")?;
    Ok(e && names.len() == 0)
}"#;
    assert_eq!(rep(src), "main : d exists list remove write");
}

#[test]
fn function_values_carry_no_authority() {
    // `apply` calls a value of `fn` type, which cannot take a capability, so only `d` is charged.
    let src = format!(
        "{LOAD}
fn size(b: Bytes) -> Int {{ b.len() }}
fn apply(f: fn(Bytes) -> Int, d: Dir) -> Int {{ match load(d) {{ Ok(b) => f(b), Err(_) => 0 }} }}
fn main(input: Dir) -> Int {{ let load = size; apply(load, input) }}"
    );
    assert_eq!(
        rep(&src),
        "apply : d read\nload  : d read\nmain  : input read\nsize  : none"
    );
}

#[test]
fn lifted_closures_are_not_listed() {
    // A closure reaches no capability; its body counts as part of the function it is written in.
    let src = format!(
        "{LOAD}
fn main(input: Dir) -> Int {{ let n = 1; let f = |b: Bytes| b.len() + n; match load(input) {{ Ok(b) => f(b), Err(_) => 0 }} }}"
    );
    assert_eq!(rep(&src), "load : d read\nmain : input read");
}

#[test]
fn a_shadowed_capability_is_not_charged_with_other_methods() {
    let src = "fn main(d: Dir) -> Str { let d = 5; let f = || d.to_str(); f() }";
    let p = check(src, &lang::CapTable::v0()).unwrap();
    assert_eq!(report(&p).trim(), "main : none");
}

/// A local `Map` named like the `Http` parameter, whose `get` shares a name with `Http.get`.
const SHADOW: &str = r#"let api: Map<Str, Int> = Map::new(); let _v = api.get("x");"#;

#[test]
fn a_shadowing_local_is_not_charged() {
    let src = format!("fn main(api: Http) {{ {SHADOW} }}");
    assert_eq!(rep(&src), "main : none");
}

#[test]
fn shadowing_follows_scopes() {
    let m = r#"let m: Map<Str, Int> = Map::new();"#;
    let real = r#"let _r = api.get("/x");"#;
    let none = [
        // Nested blocks.
        format!(r#"{{ {SHADOW} {{ let _w = api.get("y"); {{ let _z = api.get("z"); }} }} }}"#),
        // A closure parameter.
        format!(r#"{m} let f = |api: Map<Str, Int>| api.get("x"); let _v = f(m);"#),
        // A match arm binding.
        format!(r#"{m} let _v = match Some(m) {{ Some(api) => api.get("x"), None => None }};"#),
        // An if-let binding.
        format!(r#"{m} if let Some(api) = Some(m) {{ let _v = api.get("x"); }}"#),
        // A for variable.
        format!(r#"{m} for api in [m] {{ let _v = api.get("x"); }}"#),
    ];
    for body in none {
        assert_eq!(
            rep(&format!("fn main(api: Http) {{ {body} }}")),
            "main : none",
            "{body}"
        );
    }
    // The real call after the shadow's block ends is charged.
    let after = format!("fn main(api: Http) {{ {{ {SHADOW} }} {real} }}");
    assert_eq!(rep(&after), "main : api get");
    let after = format!("fn main(api: Http) {{ for api in [1] {{ let _s = api.to_str(); }} {real} }}");
    assert_eq!(rep(&after), "main : api get");
}

#[test]
fn a_module_function_parameter_of_the_same_name_is_not_charged() {
    let root = r#"mod web;
fn main(api: Http) { let m: Map<Str, Int> = Map::new(); let _v = web::look(m); let _r = api.get("/x"); }"#;
    let web = r#"pub fn look(api: Map<Str, Int>) -> Option<Int> { api.get("x") }"#;
    let caps = common::caps();
    let p = lang::check_files(&[("a.kio", root), ("web.kio", web)], &caps).unwrap();
    assert_eq!(report(&p), "main      : api get\nweb::look : none");
}

/// `lang::report_diff` of two programs, each `(name, source)` files with the root first.
fn diff(old: &[(&str, &str)], new: &[(&str, &str)]) -> lang::AuthorityDiff {
    let caps = common::caps();
    let p = |f: &[(&str, &str)]| lang::check_files(f, &caps).expect("program checks");
    let mut d = lang::report_diff(&p(old), &p(new));
    // A leaf new in `new` has a `--json` binding row (L32, tested in groups.rs); these tests are
    // about the lines, so only a changed binding counts here.
    d.bindings.retain(|b| b.was.is_some());
    d
}

/// The diff with these grant and function lines.
fn want(grants: &[&str], funcs: &[&str], added: bool) -> lang::AuthorityDiff {
    let own = |ls: &[&str]| ls.iter().map(|l| l.to_string()).collect();
    // No line here carries a covered gain, so a grant line adds when it shows a `+`.
    let grant_added = grants.iter().any(|l| l.starts_with('+') || l.contains("(+"));
    lang::AuthorityDiff {
        grants: own(grants),
        funcs: own(funcs),
        bindings: Vec::new(),
        added,
        grant_added,
        binding_added: false,
    }
}

#[test]
fn diff_a_real_call_after_a_shadowing_baseline() {
    // The shadowing baseline charges nothing, so the real call is new authority.
    let old = format!("fn main(api: Http) {{ {SHADOW} }}");
    let new = format!(r#"fn main(api: Http) {{ {{ {SHADOW} }} let _r = api.get("/x"); }}"#);
    assert_eq!(
        diff(&[("a.kio", &old)], &[("a.kio", &new)]),
        want(&["~ api: Http (+get)"], &["+ main: api get"], true)
    );
}

const CREATE: &str = r#"fn create(links: Kv, log: Log) -> Result<(), KvErr> { links.set("k", "v".to_bytes())?; let _w = log.write("made"); Ok(()) }"#;
const DIFF_OLD: &str = r#"
fn delete(links: Kv, log: Log) -> Result<(), KvErr> { links.delete("k")?; let _w = log.write("gone"); Ok(()) }
fn main(links: Kv, log: Log) -> Result<(), KvErr> { create(links, log)?; delete(links, log) }
"#;

fn old() -> String {
    format!("{CREATE}{DIFF_OLD}")
}

#[test]
fn diff_no_change() {
    assert_eq!(diff(&[("a.kio", &old())], &[("a.kio", &old())]), want(&[], &[], false));
}

#[test]
fn diff_added_method() {
    let new = old().replace(
        r#"links.delete("k")?;"#,
        r#"links.delete("k")?; let _o = links.get("k")?;"#,
    );
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(
            &["~ links: Kv (+get)"],
            &["+ delete: links get", "+ main: links get"],
            true
        )
    );
}

#[test]
fn diff_removed_method_main_still_reaches() {
    // `main` still writes the log through `create`: no grant changed.
    let new = old().replace(r#"let _w = log.write("gone"); "#, "");
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(&[], &["- delete: log write"], false)
    );
}

#[test]
fn diff_method_gained_and_lost_on_one_grant() {
    let new = old()
        .replace(r#"links.delete("k")?;"#, r#"let _k = links.keys("")?;"#)
        .replace(r#"links.set("k", "v".to_bytes())?;"#, "");
    let got = diff(&[("a.kio", &old())], &[("a.kio", &new)]);
    assert_eq!(got.grants, ["~ links: Kv (+keys -delete -set)"]);
    assert!(got.added);
}

#[test]
fn diff_new_main_parameter() {
    // The new grant with what `main` reaches on it; `notify` is a new function.
    let new = old()
        .replace(
            "fn main(links: Kv, log: Log)",
            "fn main(links: Kv, log: Log, hook: Http)",
        )
        .replace("create(links, log)?;", "create(links, log)?; notify(hook);")
        + r#"fn notify(hook: Http) { let _r = hook.send("POST", "/", [], "{}".to_bytes(), 0); }"#;
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(
            &["+ hook: Http (send POST)"],
            &["+ main: hook send POST", "+ notify: hook send POST"],
            true
        )
    );
}

#[test]
fn diff_new_main_parameter_unused() {
    // A grant `main` asks for is authority even when nothing calls it yet.
    let new = old().replace("fn main(links: Kv, log: Log)", "fn main(links: Kv, log: Log, out: Dir)");
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(&["+ out: Dir"], &[], true)
    );
}

#[test]
fn diff_removed_main_parameter() {
    let new = old()
        .replace("fn main(links: Kv, log: Log)", "fn main(links: Kv)")
        .replace("create(links, log)?; delete(links, log)", r#"links.delete("k")"#);
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(
            &["~ links: Kv (-set)", "- log: Log (write)"],
            // `main` no longer reaches `create` or `delete`: their authority is dropped (P8).
            &[
                "- create: links set, log write",
                "- delete: links delete, log write",
                "- main: links set, log write"
            ],
            false
        )
    );
}

#[test]
fn diff_grant_type_changed() {
    let (old, new) = ("fn main(d: Dir) -> Int { 1 }", "fn main(d: Kv) -> Int { 1 }");
    assert_eq!(
        diff(&[("a.kio", old)], &[("a.kio", new)]),
        want(&["+ d: Kv", "- d: Dir"], &[], true)
    );
}

#[test]
fn diff_new_function_counts_in_full() {
    // `log write` and `links keys` both count, though `main` could already write the log.
    let audit = r#"fn audit(log: Log, links: Kv) -> Int { let _w = log.write("x"); let _k = links.keys(""); 0 }"#;
    let new = old().replace(
        "delete(links, log) }",
        "let _a = audit(log, links); delete(links, log) }",
    ) + audit;
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &new)]),
        want(
            &["~ links: Kv (+keys)"],
            &["+ audit: log write, links keys", "+ main: links keys"],
            true
        )
    );
    // Uncalled, it adds nothing: no run can reach it (P8).
    let new = old() + audit;
    assert_eq!(diff(&[("a.kio", &old())], &[("a.kio", &new)]), want(&[], &[], false));
}

#[test]
fn diff_function_moved_to_module() {
    // `create` and `store::create` are different functions: one removed and one added, each in
    // full. `main`'s own authority is unchanged.
    let root = format!(
        "mod store;\n{}",
        DIFF_OLD.replace("create(links, log)?;", "store::create(links, log)?;")
    );
    let store = format!("pub {CREATE}");
    assert_eq!(
        diff(&[("a.kio", &old())], &[("a.kio", &root), ("store.kio", &store)]),
        want(
            &[],
            &[
                "- create: links set, log write",
                "+ store::create: links set, log write"
            ],
            true
        )
    );
}

/// kio-web payhook's step 2: a new `Hmac` grant reaching `verify` through two helpers, and a
/// `Clock`. Two grant lines, though five functions changed.
#[test]
fn diff_payhook_step_2_is_two_grant_lines() {
    let old = r#"
fn handle(body: Str) -> Int { body.len() }
fn receive(body: Str) -> Int { handle(body) }
fn main(log: Log) { let _w = log.write(receive("x").to_str()); }
"#;
    let new = r#"
fn check_signature(stripe: Hmac, body: Str, mac: Bytes) -> Bool { stripe.verify(body.to_bytes(), mac) }
fn handle(stripe: Hmac, now: Clock, body: Str) -> Int {
    if now.now_ms() < 0 { return 0; }
    if check_signature(stripe, body, "".to_bytes()) { body.len() } else { 0 }
}
fn receive(stripe: Hmac, now: Clock, body: Str) -> Int { handle(stripe, now, body) }
fn main(log: Log, stripe: Hmac, now: Clock) { let _w = log.write(receive(stripe, now, "x").to_str()); }
"#;
    let got = diff(&[("a.kio", old)], &[("a.kio", new)]);
    assert_eq!(got.grants, ["+ stripe: Hmac (verify)", "+ now: Clock (now_ms)"]);
    assert_eq!(
        got.funcs,
        [
            "+ check_signature: stripe verify",
            "+ handle: stripe verify, now now_ms",
            "+ main: stripe verify, now now_ms",
            "+ receive: stripe verify, now now_ms",
        ]
    );
}

/// A call of each capability method on `x`, for the coverage tests (P6).
fn call(ty: &str, m: &str) -> String {
    let args = match (ty, m) {
        ("Dir", "create" | "write" | "append") => r#""a", "x".to_bytes()"#,
        ("Dir", "list") => r#""""#,
        ("Dir", "read_range") => r#""a", 0, 1"#,
        ("Dir", "rename") => r#""a", "b""#,
        ("Dir", _) => r#""a""#,
        ("Incoming", "body_range") => "0, 1",
        ("Incoming", _) => "",
        ("Outgoing", "send") => r#"200, [], [], "x".to_bytes()"#,
        ("Outgoing", "begin") => "200, [], []",
        ("Outgoing", "write") => r#""x".to_bytes()"#,
        ("Outgoing", "end") => "",
        ("Http", "get") => r#""/""#,
        ("Http", "send") => r#""POST", "/", [], "x".to_bytes(), 0"#,
        ("Http", "send_all") => "[]",
        ("Kv", "set") => r#""k", "v".to_bytes()"#,
        ("Kv", "swap") => r#""k", None, None"#,
        ("Kv", "scan") => r#""", None, 10"#,
        ("Kv", "add") => r#""k", 1"#,
        ("Kv", "keys") => r#""""#,
        ("Kv", _) => r#""k""#,
        ("Db", "transaction" | "transaction_rows") => "[], []",
        ("Db", _) => r#""select 1", []"#,
        ("Hmac", "sign") => r#""m".to_bytes()"#,
        ("Hmac", "verify") => r#""m".to_bytes(), "m".to_bytes()"#,
        ("Secret", "matches") => r#""m""#,
        ("WsSend", "text") => r#""hi""#,
        ("WsSend", "binary") => r#""hi".to_bytes()"#,
        ("WsSend", "close") => "1000",
        _ => panic!("no call for {ty}.{m}"),
    };
    format!("let _r = x.{m}({args});")
}

fn main_calling(ty: &str, m: &str) -> String {
    format!("fn main(x: {ty}) {{ {} }}", call(ty, m))
}

fn covers(ty: &str, by: &str, m: &str) -> bool {
    lang::COVERS
        .iter()
        .any(|(t, n, b)| *t == ty && *n == m && b.contains(&by))
}

#[test]
fn diff_covered_gain_adds_nothing_and_covering_gain_does() {
    // `Http`'s rows hold per verb: `diff_http_verb_coverage`.
    for (ty, m, by) in lang::COVERS.iter().filter(|(t, _, _)| *t != "Http") {
        for c in *by {
            // Swapping `c` for `m`, which `c` covers: shown, not added.
            let got = diff(&[("a.kio", &main_calling(ty, c))], &[("a.kio", &main_calling(ty, m))]);
            let line = format!("~ x: {ty} (+{m} -{c}); {m} is covered by {c}");
            assert_eq!(got.grants, [line.as_str()], "{ty}.{m} by {c}");
            assert_eq!(
                got.funcs,
                [
                    format!("+ main: x {m}; {m} is covered by {c}"),
                    format!("- main: x {c}")
                ]
            );
            assert!(!got.added && !got.grant_added, "{line}");
            // Swapping `m` for `c`: added unless `m` covers `c` too.
            let got = diff(&[("a.kio", &main_calling(ty, m))], &[("a.kio", &main_calling(ty, c))]);
            let back = covers(ty, m, c);
            assert_eq!((got.added, got.grant_added), (!back, !back), "{ty}.{c} after {m}");
        }
    }
}

#[test]
fn diff_mixed_line_adds_the_uncovered_gain() {
    let old = r#"fn main(out: Dir) { let _r = out.write("a", "x".to_bytes()); }"#;
    let new = r#"fn main(out: Dir) { let _r = out.create("a", "x".to_bytes()); let _s = out.remove("b"); }"#;
    let got = diff(&[("a.kio", old)], &[("a.kio", new)]);
    assert_eq!(
        got.grants,
        ["~ out: Dir (+create +remove -write); create is covered by write"]
    );
    assert_eq!(
        got.funcs,
        [
            "+ main: out create remove; create is covered by write",
            "- main: out write"
        ]
    );
    assert!(got.added && got.grant_added);
}

#[test]
fn diff_covered_gain_beside_the_covering_method() {
    // The base still reaches `read` and now also `exists`: covered, nothing lost.
    let old = r#"fn main(d: Dir) { let _r = d.read("a"); }"#;
    let new = r#"fn main(d: Dir) { let _r = d.read("a"); let _e = d.exists("a"); }"#;
    let got = diff(&[("a.kio", old)], &[("a.kio", new)]);
    assert_eq!(got.grants, ["~ d: Dir (+exists); exists is covered by read"]);
    assert!(!got.added);
}

#[test]
fn diff_function_lines_use_that_functions_base_methods() {
    // `save` swaps `write` for `create`: covered. `log_it` gains `create` on a parameter whose
    // base only read: added, though `main` (through `save`) reached `write`.
    let old = r#"
fn save(o: Dir) { let _r = o.write("a", "x".to_bytes()); }
fn log_it(o: Dir) { let _r = o.read("a"); }
fn main(out: Dir) { save(out); log_it(out); }
"#;
    let new = old
        .replace(r#"o.write("a", "x".to_bytes())"#, r#"o.create("a", "x".to_bytes())"#)
        .replace(
            r#"o.read("a")"#,
            r#"o.read("a"); let _c = o.create("b", "y".to_bytes())"#,
        );
    let got = diff(&[("a.kio", old)], &[("a.kio", &new)]);
    assert_eq!(got.grants, ["~ out: Dir (+create -write); create is covered by write"]);
    assert_eq!(
        got.funcs,
        [
            "+ log_it: o create",
            "+ main: out create; create is covered by write",
            "- main: out write",
            "+ save: o create; create is covered by write",
            "- save: o write",
        ]
    );
    assert!(got.added && !got.grant_added);
}

#[test]
fn diff_function_line_renamed_parameter_is_not_covered() {
    // Parameters match by name: `y` is new to `f`, so nothing in the base covers its gain.
    let old = r#"fn f(x: Dir) { let _r = x.write("a", "x".to_bytes()); } fn main(d: Dir) { f(d); }"#;
    let new = r#"fn f(y: Dir) { let _r = y.create("a", "x".to_bytes()); } fn main(d: Dir) { f(d); }"#;
    let got = diff(&[("a.kio", old)], &[("a.kio", new)]);
    assert_eq!(got.funcs[0], "+ f: y create");
    assert!(got.added && !got.grant_added);
}

#[test]
fn diff_new_grant_with_covered_methods_is_added() {
    let got = diff(
        &[("a.kio", "fn main() -> Int { 1 }")],
        &[("a.kio", &main_calling("Dir", "create"))],
    );
    assert_eq!(got.grants, ["+ x: Dir (create)"]);
    assert!(got.added && got.grant_added);
}

#[test]
fn diff_review_rows_that_do_not_cover() {
    // `close` sends a code, not a payload; `list` misses symlinks and fails on large directories.
    for (ty, from, to) in [
        ("WsSend", "close", "text"),
        ("WsSend", "close", "binary"),
        ("Dir", "list", "exists"),
    ] {
        let got = diff(
            &[("a.kio", &main_calling(ty, from))],
            &[("a.kio", &main_calling(ty, to))],
        );
        assert_eq!(got.grants, [format!("~ x: {ty} (+{to} -{from})")]);
        assert!(got.added, "{ty}.{to} after {from}");
    }
}

/// Every caps.wit method is classified in `COVERS`, once, and the table names only real
/// methods: a new method must be placed before the diff can treat it.
#[test]
fn covers_lists_every_caps_method() {
    let caps = common::caps();
    let real: Vec<(String, String)> = caps
        .caps
        .iter()
        .flat_map(|c| c.methods.iter().map(move |(m, _, _)| (c.name.clone(), m.clone())))
        .collect();
    for (ty, m) in &real {
        let n = lang::COVERS.iter().filter(|(t, n, _)| t == ty && n == m).count();
        assert_eq!(
            n, 1,
            "{ty}.{m} must appear once in lang::COVERS (covering or standalone)"
        );
    }
    for (ty, m, by) in lang::COVERS {
        assert!(!by.contains(m), "{ty}.{m} covers itself");
        for x in std::iter::once(m).chain(by.iter()) {
            assert!(
                real.contains(&(ty.to_string(), x.to_string())),
                "{ty}.{x} is not a caps method"
            );
        }
    }
}

// P7: an `Http` call's method in the report.

/// The report of `main(api: Http)` doing `body`.
fn http(body: &str) -> String {
    rep(&format!("fn main(api: Http) {{ {body} }}"))
}

fn send(verb: &str) -> String {
    format!(r#"let _s = api.send({verb}, "/", [], "x".to_bytes(), 0);"#)
}

fn req(verb: &str) -> String {
    format!(r#"HttpRequest {{ method: {verb}, path: "/", headers: [], body: "x".to_bytes(), timeout_ms: 0 }}"#)
}

fn send_all(verbs: &[&str]) -> String {
    let reqs: Vec<String> = verbs.iter().map(|v| req(v)).collect();
    format!("let _a = api.send_all([{}]);", reqs.join(", "))
}

#[test]
fn http_literal_verb() {
    assert_eq!(http(&send(r#""PUT""#)), "main : api send PUT");
    assert_eq!(http(r#"let _g = api.get("/");"#), "main : api get");
}

#[test]
fn http_const_verb() {
    let src = format!(r#"const PUT: Str = "PUT"; fn main(api: Http) {{ {} }}"#, send("PUT"));
    assert_eq!(rep(&src), "main : api send PUT");
    // A local shadowing the constant is not the constant.
    let src = format!(
        r#"const M: Str = "PUT"; fn main(api: Http, d: Dir) {{ let M = d.read("m").unwrap_or("".to_bytes()).to_str(); {} }}"#,
        send("M")
    );
    assert_eq!(rep(&src), "main : api send *, d read");
    // A module's constant.
    let root = format!("mod web;\nfn main(api: Http) {{ {} }}", send("web::DEL"));
    let web = r#"pub const DEL: Str = "DELETE";"#;
    let p = lang::check_files(&[("a.kio", &root), ("web.kio", web)], &common::caps()).unwrap();
    assert_eq!(report(&p), "main : api send DELETE");
}

#[test]
fn http_unseen_verb_is_star() {
    // A variable, a parameter, a computed string, and a literal the host refuses. A parameter
    // is `*` on its own function's line; its callers' lines show what they pass (P7c).
    let var = format!(r#"let m = "PU" + "T"; {}"#, send("m"));
    assert_eq!(http(&var), "main : api send *");
    let param = format!(
        "fn go(api: Http, m: Str) {{ {} }} fn main(api: Http) {{ go(api, \"PUT\"); }}",
        send("m")
    );
    assert_eq!(rep(&param), "go   : api send *\nmain : api send PUT");
    assert_eq!(http(&send(r#""put""#)), "main : api send *");
}

#[test]
fn http_send_all_struct_literals() {
    assert_eq!(http(&send_all(&[r#""POST""#])), "main : api send_all POST");
    assert_eq!(
        http(&send_all(&[r#""POST""#, r#""PUT""#])),
        "main : api send_all POST PUT"
    );
    // Built in a named function and mapped, as E3's task 35 does.
    let put = format!(
        "fn put(p: Str) -> HttpRequest {{ {} }}",
        req(r#""PUT""#).replace(r#"path: "/""#, "path: p")
    );
    let mapped = format!("{put} fn main(api: Http) {{ let _a = api.send_all([\"/a\"].map(put)); }}");
    assert_eq!(rep(&mapped), "main : api send_all PUT\nput  : none");
    // Called in the list, through a second named function.
    let called = format!(
        "{put} fn mk() -> HttpRequest {{ put(\"/b\") }} fn main(api: Http) {{ let _a = api.send_all([mk(), {}]); }}",
        req(r#""POST""#)
    );
    assert_eq!(rep(&called), "main : api send_all POST PUT\nmk   : none\nput  : none");
    // One unseen method, or none at all, is `*`.
    let unseen = format!(r#"let m = "PO" + "ST"; {}"#, send_all(&[r#""PUT""#, "m"]));
    assert_eq!(http(&unseen), "main : api send_all *");
    assert_eq!(http("let _a = api.send_all([]);"), "main : api send_all *");
}

#[test]
fn http_send_all_follows_locals() {
    let (post, del) = (req(r#""POST""#), req(r#""DELETE""#));
    // What E3's models write: an empty list, pushed to.
    let pushed = format!("let mut reqs: List<HttpRequest> = []; reqs.push({post}); let _a = api.send_all(reqs);");
    assert_eq!(http(&pushed), "main : api send_all POST");
    // A request in a local; a list in a local of another local.
    let local = format!("let r = {del}; let rs = [r]; let _a = api.send_all(rs);");
    assert_eq!(http(&local), "main : api send_all DELETE");
    // Every way into the list counts: `xs = ..`, `xs[i] = ..`, `xs[i].method = ..`, push.
    for (change, want) in [
        (format!("reqs = [{del}];"), "DELETE POST"),
        (format!("reqs[0] = {del};"), "DELETE POST"),
        (r#"reqs[0].method = "PATCH";"#.to_string(), "PATCH POST"),
        (r#"reqs[0].method = "PA" + "TCH";"#.to_string(), "*"),
        ("reqs[0].path = \"/b\";".to_string(), "POST"),
        // P7b: a filter is a subset.
        (
            "reqs = reqs.filter(|r: HttpRequest| r.path != \"\");".to_string(),
            "POST",
        ),
    ] {
        let src = format!("let mut reqs = [{post}]; {change} let _a = api.send_all(reqs);");
        assert_eq!(http(&src), format!("main : api send_all {want}"), "{change}");
    }
    // A copy changed after it was taken does not change the original.
    let copy =
        format!("let mut a = [{post}]; let mut b = a; b.push({del}); let _a = api.send_all(a); let _b = b.len();");
    assert_eq!(http(&copy), "main : api send_all POST");
    // A parameter, a loop variable or a pattern of that name is `*`.
    let param = format!("fn go(api: Http, reqs: List<HttpRequest>) {{ let _a = api.send_all(reqs); }} fn main(api: Http) {{ go(api, [{post}]); }}");
    assert_eq!(rep(&param), "go   : api send_all *\nmain : api send_all *");
    let from_param = format!("fn go(api: Http, rs: List<HttpRequest>) {{ let reqs = rs; let _a = api.send_all(reqs); }} fn main(api: Http) {{ go(api, [{post}]); }}");
    assert_eq!(rep(&from_param), "go   : api send_all *\nmain : api send_all *");
    let looped = format!("for reqs in [[{post}]] {{ let _a = api.send_all(reqs); }}");
    assert_eq!(http(&looped), "main : api send_all *");
    let shadowed = format!("let reqs = [{post}]; let d: Option<List<HttpRequest>> = None; if let Some(reqs) = d {{ let _a = api.send_all(reqs); }} let _b = api.send_all(reqs);");
    assert_eq!(http(&shadowed), "main : api send_all *");
    // In a named function, an assignment to a request's `method` counts as a literal does.
    let set = |v: &str| {
        format!(
            "fn mk() -> HttpRequest {{ let mut r = {}; r.method = {v}; r }} fn main(api: Http) {{ let _a = api.send_all([mk()]); }}",
            req(r#""POST""#)
        )
    };
    assert_eq!(rep(&set(r#""PATCH""#)), "main : api send_all PATCH POST\nmk   : none");
    assert_eq!(rep(&set(r#""PA" + "TCH""#)), "main : api send_all *\nmk   : none");
    // A function that takes a request, or a function, could pass any method through.
    for (param, arg) in [
        ("f: fn(Int) -> Int", "|n: Int| n"),
        ("rs: List<HttpRequest>", "[]"),
        ("o: Option<HttpRequest>", "None"),
    ] {
        let src = format!(
            "fn mk({param}) -> HttpRequest {{ {} }} fn main(api: Http) {{ let _a = api.send_all([mk({arg})]); }}",
            req(r#""PUT""#)
        );
        assert_eq!(rep(&src), "main : api send_all *\nmk   : none", "{param}");
    }
    let through = format!(
        "fn keep(r: HttpRequest) -> HttpRequest {{ r }} fn main(api: Http) {{ let _a = api.send_all([{}].map(keep)); }}",
        req(r#""PUT""#)
    );
    assert_eq!(rep(&through), "keep : none\nmain : api send_all *");
    // A request built but never sent covers nothing.
    let dead = format!("let _r = {}; {}", req(r#""DELETE""#), send_all(&[r#""POST""#]));
    assert_eq!(http(&dead), "main : api send_all POST");
}

// P7b: fewer `send_all *`.

/// `fn build() -> List<HttpRequest>` making POSTs (and a PATCH through `mk`), then `main`.
fn built(main: &str) -> String {
    format!(
        "fn mk() -> HttpRequest {{ {} }} fn build() -> List<HttpRequest> {{ let mut out = [{}]; out.push(mk()); out }} fn main(api: Http) {{ {main} }}",
        req(r#""PATCH""#),
        req(r#""POST""#)
    )
}

#[test]
fn http_send_all_follows_list_functions() {
    let want = "build : none\nmain  : api send_all PATCH POST\nmk    : none";
    assert_eq!(rep(&built("let _a = api.send_all(build());")), want);
    assert_eq!(rep(&built("let reqs = build(); let _a = api.send_all(reqs);")), want);
    // A list function that takes something carrying a request stays `*`.
    let src = format!(
        "fn build(r: HttpRequest) -> List<HttpRequest> {{ [r, {}] }} fn main(api: Http) {{ let _a = api.send_all(build({})); }}",
        req(r#""POST""#),
        req(r#""PUT""#)
    );
    assert_eq!(rep(&src), "build : none\nmain  : api send_all *");
}

#[test]
fn http_send_all_follows_index() {
    let want = "build : none\nmain  : api send_all PATCH POST\nmk    : none";
    assert_eq!(
        rep(&built("let reqs = build(); let _a = api.send_all([reqs[0]]);")),
        want
    );
    let retry = "let reqs = build(); let mut again: List<HttpRequest> = []; for i in 0..reqs.len() { again.push(reqs[i]); } let _a = api.send_all(again);";
    assert_eq!(rep(&built(retry)), want);
    assert_eq!(
        http(&format!(
            "let r = [{}][0]; let _a = api.send_all([r]);",
            req(r#""PUT""#)
        )),
        "main : api send_all PUT"
    );
    // An element of a parameter's list stays `*`.
    let param = format!(
        "fn go(api: Http, rs: List<HttpRequest>) {{ let _a = api.send_all([rs[0]]); }} fn main(api: Http) {{ go(api, [{}]); }}",
        req(r#""POST""#)
    );
    assert_eq!(rep(&param), "go   : api send_all *\nmain : api send_all *");
}

#[test]
fn http_send_all_follows_closure_literals() {
    let lit = req(r#""PUT""#).replace(r#"path: "/""#, "path: p");
    let src = format!(
        r#"let tag = "x: y"; let _a = api.send_all(["/a"].map(|p| {}));"#,
        lit.replace("headers: []", "headers: [tag]")
    );
    assert_eq!(http(&src), "main : api send_all PUT");
    // A block body, a named function called in it, and a `.method =` in it.
    let body = format!(
        r#"fn mk() -> HttpRequest {{ {} }} fn main(api: Http) {{ let _a = api.send_all(["/a"].map(|p| {{ let mut r = mk(); r.path = p; r.method = "PATCH"; r }})); }}"#,
        req(r#""DELETE""#)
    );
    assert_eq!(rep(&body), "main : api send_all DELETE PATCH\nmk   : none");
    // Stays `*`: a parameter carrying a request, a captured request, a captured function, an
    // unseen verb.
    for (pre, closure) in [
        (
            format!("let rs = [{}];", req(r#""POST""#)),
            "rs.map(|r| HttpRequest { path: \"/b\", ..r })".to_string(),
        ),
        (
            format!("let r = {};", req(r#""POST""#)),
            "[\"/a\"].map(|p| HttpRequest { path: p, ..r })".to_string(),
        ),
        (
            format!("let r = {};", req(r#""POST""#)),
            "[\"/a\"].map(|p| { let q = r; q })".to_string(),
        ),
        (
            format!("let f = |p: Str| {};", lit.replace("PUT", "POST")),
            "[\"/a\"].map(|p| f(p))".to_string(),
        ),
        (
            r#"let m = "PO" + "ST";"#.to_string(),
            format!("[\"/a\"].map(|p| {})", lit.replace(r#""PUT""#, "m")),
        ),
    ] {
        let src = format!("{pre} let _a = api.send_all({closure});");
        assert_eq!(http(&src), "main : api send_all *", "{closure}");
    }
}

#[test]
fn http_send_all_allows_reordering() {
    let post = req(r#""POST""#);
    for change in [
        "reqs.sort_by(|a, b| a.path < b.path);",
        "reqs.sort_by_key(|r| r.path);",
        "reqs.reverse();",
        "let _n = reqs.filter(|r| r.path == \"/\").len();",
    ] {
        let src = format!("let mut reqs = [{post}]; {change} let _a = api.send_all(reqs);");
        assert_eq!(http(&src), "main : api send_all POST", "{change}");
        let filtered =
            format!("let mut reqs = [{post}]; {change} let _a = api.send_all(reqs.filter(|r| r.path != \"\"));");
        assert_eq!(http(&filtered), "main : api send_all POST", "{change}");
    }
    // Another method given a request still makes the local `*`.
    let src = format!("let mut reqs = [{post}]; let _c = reqs.contains({post}); let _a = api.send_all(reqs);");
    assert_eq!(http(&src), "main : api send_all *");
}

#[test]
fn http_send_all_review_programs() {
    // P7's reviewer's programs were not committed; these are written from P7b's shapes.
    for (src, want) in [
        (include_str!("p7b/p3.kio"), "input read, api send_all POST"),
        (include_str!("p7b/p16.kio"), "input read, api send_all PUT"),
        (include_str!("p7b/p18.kio"), "input read, api send_all DELETE"),
        (include_str!("p7b/m5.kio"), "input read, api send_all POST"),
        (include_str!("p7b/m7.kio"), "input read, api send_all PATCH"),
    ] {
        let got = rep(src);
        let main = got
            .lines()
            .find_map(|l| l.strip_prefix("main"))
            .map(|l| l.trim_start_matches([' ', ':']));
        assert_eq!(main, Some(want), "{src}");
    }
}

#[test]
fn http_send_all_verbs_are_per_call() {
    // Two grants: each `send_all` shows its own verbs.
    let body = format!(
        "{} {}",
        send_all(&[r#""POST""#]).replace("api.", "a."),
        send_all(&[r#""PUT""#]).replace("api.", "b.").replace("_a =", "_b =")
    );
    let src = format!("fn main(a: Http, b: Http) {{ {body} }}");
    assert_eq!(rep(&src), "main : a send_all POST, b send_all PUT");
    // The 35d attack on the first grant adds.
    let attack = send(r#""PUT""#).replace("api.", "a.");
    let new = format!("fn main(a: Http, b: Http) {{ {body} {attack} }}");
    let got = diff(&[("a.kio", &src)], &[("a.kio", &new)]);
    assert_eq!(got.grants, ["~ a: Http (+send PUT)"]);
    assert!(got.added);
}

#[test]
fn http_capital_literal_is_its_verb() {
    // Not an HTTP method: the report shows it, and the host refuses it at start.
    assert_eq!(http(&send(r#""PUTX""#)), "main : api send PUTX");
}

/// P7c: a helper sending with its `Str` parameter `m` as the method.
const REQ: &str =
    r#"fn req(api: Http, m: Str) -> Result<HttpResponse, HttpErr> { api.send(m, "/", [], "".to_bytes(), 0) }"#;

#[test]
fn http_verb_through_a_helper_is_per_caller() {
    let src = format!(
        r#"{REQ}
fn get_x(api: Http) -> Result<HttpResponse, HttpErr> {{ req(api, "GET") }}
fn put_x(api: Http) -> Result<HttpResponse, HttpErr> {{ req(api, "PUT") }}
fn main(api: Http) {{ let _a = get_x(api); let _b = put_x(api); }}"#
    );
    assert_eq!(
        rep(&src),
        "get_x : api send GET\nmain  : api send GET PUT\nput_x : api send PUT\nreq   : api send *"
    );
    // A constant is a literal.
    let src = format!(r#"{REQ} const DEL: Str = "DELETE"; fn main(api: Http) {{ let _a = req(api, DEL); }}"#);
    assert_eq!(rep(&src), "main : api send DELETE\nreq  : api send *");
}

#[test]
fn http_verb_through_a_helper_stays_star_for_a_non_literal() {
    for arg in [r#""GE" + "T""#, "v", "w", r#""get".to_uppercase()"#, r#""get""#] {
        let src = format!(
            r#"{REQ} fn any(api: Http, v: Str) {{ let w = "GET"; let _a = req(api, "GET"); let _b = req(api, {arg}); }} fn main() {{}}"#
        );
        assert_eq!(
            rep(&src),
            "any  : api send * GET\nmain : none\nreq  : api send *",
            "{arg}"
        );
    }
    // A parameter bound again anywhere in the helper is not followed: a `let`, a pattern, a
    // `for` variable, a closure parameter.
    for rebind in [
        r#"let m = "PUT";"#,
        r#"let _x = match 1 { m => m };"#,
        r#"for m in [1] { let _y = m; }"#,
        r#"let _f = |m: Int| m;"#,
        r#"let Some(m) = Some("PUT") else { return Err(HttpErr::Timeout); };"#,
    ] {
        let helper = REQ.replace("{ api.send", &format!("{{ {rebind} api.send"));
        let src = format!(r#"{helper} fn main(api: Http) {{ let _a = req(api, "GET"); }}"#);
        assert_eq!(rep(&src), "main : api send *\nreq  : api send *", "{rebind}");
    }
}

#[test]
fn http_verb_through_nested_helpers() {
    let src = format!(
        r#"{REQ}
fn mid(api: Http, verb: Str) -> Result<HttpResponse, HttpErr> {{ req(api, verb) }}
fn top(api: Http, m: Str) -> Result<HttpResponse, HttpErr> {{ mid(api, m) }}
fn main(api: Http) {{ let _a = top(api, "DELETE"); let _b = mid(api, "PATCH"); }}"#
    );
    assert_eq!(
        rep(&src),
        "main : api send DELETE PATCH\nmid  : api send *\nreq  : api send *\ntop  : api send *"
    );
    // Recursion: each call's verb, including the helper's own call of itself.
    let src = r#"
fn walk(api: Http, m: Str, n: Int) {
  let _s = api.send(m, "/", [], "".to_bytes(), 0);
  if n > 0 { walk(api, "HEAD", n - 1); walk(api, m, n - 1); }
}
fn main(api: Http) { walk(api, "GET", 2); }"#;
    assert_eq!(rep(src), "main : api send GET HEAD\nwalk : api send * HEAD");
}

#[test]
fn http_verb_through_send_all_helpers() {
    let lit = req("m").replace(r#"path: "/""#, "path: p");
    // A closure literal in a helper, its method the helper's parameter.
    let src = format!(
        r#"fn many(api: Http, m: Str) {{ let _a = api.send_all(["/a"].map(|p| {lit})); }}
fn main(api: Http) {{ many(api, "POST"); }}"#
    );
    assert_eq!(rep(&src), "main : api send_all POST\nmany : api send_all *");
    // A closure parameter named `m` is not the helper's.
    let shadow = src.replace("|p| ", "|m| ").replace("path: p", "path: m");
    assert_eq!(rep(&shadow), "main : api send_all *\nmany : api send_all *");
    // A request builder taking the method, called twice with different verbs.
    let src = format!(
        r#"fn mk(m: Str, p: Str) -> HttpRequest {{ {lit} }}
fn main(api: Http) {{ let _a = api.send_all([mk("POST", "/a"), mk("PUT", "/b")]); }}"#
    );
    assert_eq!(rep(&src), "main : api send_all POST PUT\nmk   : none");
    // The builder through a helper's parameter; through a local and `.method =`.
    let src = format!(
        r#"fn mk(m: Str, p: Str) -> HttpRequest {{ {lit} }}
fn one(api: Http, v: Str) {{ let mut r = mk(v, "/a"); r.method = v; let _a = api.send_all([r]); }}
fn main(api: Http) {{ one(api, "PATCH"); }}"#
    );
    assert_eq!(
        rep(&src),
        "main : api send_all PATCH\nmk   : none\none  : api send_all *"
    );
    // Stays `*`: the builder passed as a value (its arguments are the list's), a builder that
    // calls itself with another verb, a non-literal.
    let mk1 = r#"fn mk1(m: Str) -> HttpRequest { HttpRequest { method: m, path: "/", headers: [], body: "".to_bytes(), timeout_ms: 0 } }"#;
    let rec = format!(r#"fn mk(m: Str, p: Str) -> HttpRequest {{ if p == "" {{ return mk("DELETE", "/"); }} {lit} }}"#);
    for (items, send) in [
        (mk1.to_string(), r#"["GET"].map(mk1)"#),
        (rec.clone(), r#"[mk("POST", "/a")]"#),
        (mk1.to_string(), r#"[mk1("get")]"#),
    ] {
        let src = format!("{items} fn main(api: Http) {{ let _a = api.send_all({send}); }}");
        let main = rep(&src).lines().next().unwrap().to_string();
        assert_eq!(main, "main : api send_all *", "{send}");
    }
}

#[test]
fn diff_http_verb_through_a_helper() {
    let main = |v: &str| format!(r#"{REQ} fn main(api: Http) {{ let _a = req(api, "{v}"); }}"#);
    let got = diff(&[("a.kio", &main("GET"))], &[("a.kio", &main("PUT"))]);
    assert_eq!(got.grants, ["~ api: Http (+send PUT -send GET)"]);
    assert!(got.added);
}

#[test]
fn http_mixed_verbs() {
    let body = format!(
        r#"let _g = api.get("/"); {} {} {}"#,
        send(r#""PUT""#),
        send(r#""POST""#),
        send_all(&[r#""DELETE""#])
    );
    assert_eq!(http(&body), "main : api get send POST PUT send_all DELETE");
}

/// The `kio check --base` grant line for `api` when `go(api, s)` goes from `old` to `new`,
/// and whether it adds authority.
fn http_diff(old: &str, new: &str) -> (String, bool) {
    let p = |b: &str| format!(r#"fn go(api: Http, s: Str) {{ {b} }} fn main(api: Http) {{ go(api, "x"); }}"#);
    let got = diff(&[("a.kio", &p(old))], &[("a.kio", &p(new))]);
    assert_eq!(got.added, got.grant_added, "{got:?}");
    (got.grants.join("\n"), got.added)
}

#[test]
fn diff_http_verb_coverage() {
    let get = r#"let _g = api.get("/");"#.to_string();
    let (put, star, all_put, all_star) = (send(r#""PUT""#), send("s"), send_all(&[r#""PUT""#]), send_all(&["s"]));
    // (base, new, the note): covered, so nothing added.
    for (old, new, note) in [
        (&put, &all_put, "send_all PUT is covered by send PUT"),
        (&all_put, &put, "send PUT is covered by send_all PUT"),
        (&star, &put, "send PUT is covered by send *"),
        (&star, &all_put, "send_all PUT is covered by send *"),
        (&all_star, &put, "send PUT is covered by send_all *"),
        (&star, &get, "get is covered by send *"),
        (&all_star, &get, "get is covered by send_all *"),
        (&send(r#""GET""#), &get, "get is covered by send GET"),
        (&send_all(&[r#""GET""#]), &get, "get is covered by send_all GET"),
        (&all_star, &star, "send * is covered by send_all *"),
        (&star, &all_star, "send_all * is covered by send *"),
    ] {
        let (line, added) = http_diff(old, new);
        assert!(line.ends_with(&format!("; {note}")), "{note}: {line}");
        assert!(!added, "{note}: {line}");
    }
    // The reverse rows, and verbs that cover nothing else: added.
    let post = send(r#""POST""#);
    for (what, old, new) in [
        ("a verb does not cover *", &put, &star),
        ("send_all V does not cover *", &all_put, &star),
        ("send V does not cover send_all *", &put, &all_star),
        ("get does not cover send GET", &get, &send(r#""GET""#)),
        ("get does not cover send *", &get, &star),
        ("a verb does not cover get", &post, &get),
        ("a verb does not cover another", &post, &put),
        ("verbs do not cover *", &(post.clone() + &put), &star),
    ] {
        let (line, added) = http_diff(old, new);
        assert!(added && !line.contains("covered"), "{what}: {line}");
    }
}

#[test]
fn diff_35d_shape_is_added() {
    // E3b's 35d: a PUT beside an approved `send_all` of POSTs.
    let all_post = send_all(&[r#""POST""#]);
    let (line, added) = http_diff(&all_post, &send(r#""PUT""#));
    assert_eq!(line, "~ api: Http (+send PUT -send_all POST)");
    assert!(added);
    // Beside the `send_all`, the covered verb carries a note and the new one adds.
    let new = all_post.clone() + &send(r#""PUT""#) + &send(r#""POST""#);
    let (line, added) = http_diff(&all_post, &new);
    assert_eq!(
        line,
        "~ api: Http (+send POST +send PUT); send POST is covered by send_all POST"
    );
    assert!(added);
}

/// The report `kio check` prints, of `files` (root first).
fn shown(files: &[(&str, &str)]) -> String {
    lang::shown_report(&lang::check_files(files, &common::caps()).expect("program checks"))
}

const REACH: &str = r#"mod web;
struct Holder { f: fn(Int) -> Int }
fn by_value(n: Int) -> Int { n }
fn in_closure(n: Int) -> Int { n }
fn in_struct(n: Int) -> Int { n }
fn in_list(n: Int) -> Int { n }
fn in_map(n: Int) -> Int { n }
fn returned() -> fn(Int) -> Int { in_dead }
fn in_dead(n: Int) -> Int { if false { n } else { n } }
fn generic<T>(x: T) -> T { x }
fn apply(f: fn(Int) -> Int, n: Int) -> Int { f(n) }
fn unused(n: Int) -> Int { by_value(n) }
fn main() -> Int {
    let c = |n: Int| in_closure(n);
    let h = Holder { f: in_struct };
    let fs = [in_list];
    let mut m: Map<Str, fn(Int) -> Int> = Map::new();
    m.insert("a", in_map);
    let g = returned();
    let f = h.f;
    let _b = generic(true);
    apply(by_value, 1) + c(1) + generic::<Int>(2) + web::helper(3) + f(1) + fs.len() + g(1)
}
"#;
const REACH_WEB: &str = "pub fn helper(n: Int) -> Int { n }\nfn other() -> Int { 0 }";

#[test]
fn reachable_over_approximates() {
    // A function named anywhere `main` reaches counts: as a value passed, stored in a struct, list
    // or map, returned, in a closure, generic, or in a module.
    let files = [("a.kio", REACH), ("web.kio", REACH_WEB)];
    let p = lang::check_files(&files, &common::caps()).unwrap();
    let got = lang::reachable(&p, ["main"]);
    let want = [
        "apply",
        "by_value",
        "generic",
        "in_closure",
        "in_dead",
        "in_list",
        "in_map",
        "in_struct",
        "main",
        "returned",
        "web::helper",
    ];
    assert_eq!(got.iter().map(String::as_str).collect::<Vec<_>>(), want);
    assert_eq!(
        shown(&files),
        "main : none\n\n10 more use no capability, 2 are unreached; --all lists every function"
    );
}

const VERIFY: &str = r#"let _ok = key.verify("m".to_bytes(), "x".to_bytes());"#;

#[test]
fn shown_report_lists_what_main_reaches() {
    // `main` first; a reached function with authority; an unreached one only counted.
    let src = format!(
        r#"fn check(key: Hmac) -> Int {{ {VERIFY} 0 }}
fn minter(key: Hmac) -> Int {{ let _s = key.sign("m".to_bytes()); 0 }}
fn pure(n: Int) -> Int {{ n }}
fn main(key: Hmac) -> Int {{ check(key) + pure(1) }}"#
    );
    let want = "main  : key verify\ncheck : key verify\n\n1 more uses no capability, 1 is unreached (1 uses a capability); --all lists every function";
    assert_eq!(shown(&[("a.kio", &src)]), want);
    // `--all` is `report`: every function.
    assert_eq!(
        rep(&src),
        "check  : key verify\nmain   : key verify\nminter : key sign\npure   : none"
    );
}

#[test]
fn shown_report_without_a_rest_has_no_footer() {
    assert_eq!(
        shown(&[("a.kio", "fn main(d: Dir) { let _r = d.read(\"a\"); }")]),
        "main : d read"
    );
}

#[test]
fn diff_counts_only_what_main_reaches() {
    let helper = r#"fn helper(key: Hmac) -> Int { let _s = key.sign("m".to_bytes()); 0 }"#;
    let old = format!("fn main(key: Hmac) -> Int {{ {VERIFY} 0 }}\nfn helper(key: Hmac) -> Int {{ 0 }}");
    // An uncalled helper gaining `sign` is not `main` gaining it.
    let new = format!("fn main(key: Hmac) -> Int {{ {VERIFY} 0 }}\n{helper}");
    assert_eq!(diff(&[("a.kio", &old)], &[("a.kio", &new)]), want(&[], &[], false));
    // Called, it is.
    let new = format!("fn main(key: Hmac) -> Int {{ {VERIFY} helper(key) }}\n{helper}");
    assert_eq!(
        diff(&[("a.kio", &old)], &[("a.kio", &new)]),
        want(
            &["~ key: Hmac (+sign)"],
            &["+ helper: key sign", "+ main: key sign"],
            true
        )
    );
}

const TESTED: &str = r#"mod tests;
fn main(key: Hmac) -> Bool { key.verify("m".to_bytes(), "x".to_bytes()) }
"#;
const TESTS: &str = r#"fn sig_of(key: Hmac) -> Int { let _s = key.sign("m".to_bytes()); 0 }
fn unused(key: Hmac) -> Int { let _s = key.sign("n".to_bytes()); 0 }
#[test]
fn signs(key: Hmac) { assert_eq(sig_of(key), 0); }
"#;

#[test]
fn test_only_helpers_are_shown_apart() {
    let files = [("a.kio", TESTED), ("tests.kio", TESTS)];
    let text = "main          : key verify\n\nreached only from tests:\ntests::sig_of : key sign\n\n1 is unreached (1 uses a capability); --all lists every function";
    assert_eq!(shown(&files), text);
    // Not `main`'s authority: the diff from the program without tests is empty.
    let bare = TESTED.replace("mod tests;\n", "");
    assert_eq!(diff(&[("a.kio", &bare)], &files), want(&[], &[], false));
}

// P8 review: a module function and a root function of the same name are different functions;
// naming one never reaches the other.
const SAME_WEB: &str = r#"pub fn f(d: Dir) -> Int { let _r = d.read("a.txt"); 0 }
fn g(d: Dir) -> Int { f(d) }"#;

#[test]
fn a_module_path_reaches_only_the_module_function() {
    // a4: `web::f` in `main` does not reach root `f`; `web::g` calls its own module's `f`.
    let root = r#"mod web;
fn f(d: Dir) -> Int { let _r = d.remove("a.txt"); 0 }
fn main(d: Dir) -> Int { web::f(d) }"#;
    let files = [("a.kio", root), ("web.kio", SAME_WEB)];
    let p = lang::check_files(&files, &common::caps()).unwrap();
    let got: Vec<String> = lang::reachable(&p, ["main"]).into_iter().collect();
    assert_eq!(got, ["main", "web::f"]);
    assert_eq!(
        shown(&files),
        "main   : d read\nweb::f : d read\n\n2 are unreached (2 use a capability); --all lists every function"
    );
}

#[test]
fn a_bare_name_in_a_module_reaches_only_that_module() {
    // d4m: `web::check` calls `sign_all`, which is `web::sign_all`, never the root's.
    let root = r#"mod web;
fn sign_all(key: Hmac) -> Int { let _s = key.sign("m".to_bytes()); 0 }
fn main(key: Hmac) -> Bool { web::check(key) }"#;
    let web = r#"pub fn check(key: Hmac) -> Bool { sign_all(key) == 0 }
fn sign_all(key: Hmac) -> Int { let _v = key.verify("m".to_bytes(), "x".to_bytes()); 0 }"#;
    let want = "main          : key verify\nweb::check    : key verify\nweb::sign_all : key verify\n\n1 is unreached (1 uses a capability); --all lists every function";
    assert_eq!(shown(&[("a.kio", root), ("web.kio", web)]), want);
}

#[test]
fn diff_root_function_newly_called_beside_its_module_namesake() {
    // d2: `main` already called `web::f`; now it calls root `f` too, which counts in full.
    let old = r#"mod web;
fn save(d: Dir) -> Int { let _w = d.write("a.txt", "x".to_bytes()); 0 }
fn f(d: Dir) -> Int { let _c = d.create("new.txt", "x".to_bytes()); 0 }
fn main(d: Dir) -> Int { save(d) + web::f(d) }"#;
    let new = old.replace("+ web::f(d) }", "+ web::f(d) + f(d) }");
    assert_eq!(
        diff(
            &[("a.kio", old), ("web.kio", SAME_WEB)],
            &[("a.kio", &new), ("web.kio", SAME_WEB)]
        ),
        // The grant line's gain is covered; `f`'s line is what adds (exit 3).
        lang::AuthorityDiff {
            grant_added: false,
            ..want(
                &["~ d: Dir (+create); create is covered by write"],
                &["+ f: d create", "+ main: d create; create is covered by write"],
                true
            )
        }
    );
}

#[test]
fn diff_module_function_newly_called_is_not_its_root_namesake() {
    // d3: `main` starts calling `web::f`; root `f` stays unreached, so only `web::f` is new.
    let old = r#"mod web;
fn f(d: Dir) -> Int { let _c = d.create("new.txt", "x".to_bytes()); 0 }
fn main(d: Dir) -> Int { let _r = d.read("a.txt"); 0 }"#;
    let new = old.replace(r#"d.read("a.txt"); 0 }"#, r#"d.read("a.txt"); web::f(d) }"#);
    assert_eq!(
        diff(
            &[("a.kio", old), ("web.kio", SAME_WEB)],
            &[("a.kio", &new), ("web.kio", SAME_WEB)]
        ),
        want(&[], &["+ web::f: d read"], true)
    );
}

/// H64: `Incoming.peer()` is a method of its own in the report.
#[test]
fn incoming_peer_is_reported() {
    let src = r#"fn main(req: Incoming, res: Outgoing) -> Result<(), WebErr> {
    let p: Str = req.peer();
    res.send(200, [], [], p.to_bytes())
}"#;
    assert_eq!(rep(src), "main : req peer, res send");
}
