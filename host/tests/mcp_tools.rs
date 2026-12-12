//! H59: `kio mcp --tools tools.json` serves kio programs as MCP tools, each under the grants file
//! the operator gave it; the agent sends a tool's name and arguments, nothing else.
use kio_host::{Kio, Limits, Shared};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Reads `file` from `data`; echoes how many bytes of arguments it got.
const READ: &str = r#"fn main(args: Value, data: Dir) -> Result<Str, Str> {
  let text = args.get();
  let a = text.parse_json()?;
  let f = match a.get_str("file") { Some(f) => f, None => return Ok(Json::obj().with("got", Json::Num(text.len())).to_json()) };
  match data.read(f) {
    Ok(b) => Ok(Json::obj().with("text", Json::Str(b.to_str())).to_json()),
    Err(e) => Err("cannot read `" + f + "`: " + e.to_str()),
  }
}
"#;

const SPIN: &str = "fn main() -> Int {\n  let mut n = 0;\n  while n >= 0 { n = n + 1; }\n  n\n}\n";

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

/// A directory with the tools `read_file` and `spin`, and `data/a.txt` holding `hi`.
fn setup() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    write(d, "read.kio", READ);
    write(d, "read.grants", "# the operator's\n--dir data=data:ro\n--timeout 5\n");
    write(d, "spin.kio", SPIN);
    write(d, "spin.grants", "--fuel 1000000\n");
    std::fs::create_dir(d.join("data")).unwrap();
    write(&d.join("data"), "a.txt", "hi");
    let tools = json!([
        { "name": "read_file", "program": "read.kio", "grants": "read.grants", "args": "args",
          "description": "Read a file.", "inputSchema": { "type": "object", "properties": { "file": { "type": "string" } } } },
        { "name": "spin", "program": "spin.kio", "grants": "spin.grants", "description": "Never ends." },
    ]);
    write(d, "tools.json", &tools.to_string());
    t
}

/// Send each line to `kio mcp ARGS..`, close stdin: the replies, the exit code and stderr.
fn session(args: &[&str], lines: &[String]) -> (Vec<Value>, i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .arg("mcp")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for l in lines {
        // A server that refused to start has closed its stdin.
        let _ = writeln!(stdin, "{l}");
    }
    drop(stdin);
    let replies = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    let out = child.wait_with_output().unwrap();
    (
        replies,
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stderr).into(),
    )
}

fn call(id: u32, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params }).to_string()
}

fn text(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn tools_are_listed_and_called_under_the_operators_grants() {
    let t = setup();
    let tools = t.path().join("tools.json");
    let audit = t.path().join("audit.jsonl");
    let big = "é".repeat(250_000); // 500,000 bytes: over `--value`'s 4 KB, under 1 MB
    let (r, code, err) = session(
        &["--tools", tools.to_str().unwrap(), "--audit", audit.to_str().unwrap()],
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            call(2, json!({ "name": "read_file", "arguments": { "file": "a.txt" } })),
            // A path out of the grant: the program's own `Err`, the host's refusal in the log.
            call(
                3,
                json!({ "name": "read_file", "arguments": { "file": "../read.grants" } }),
            ),
            // Only `name` and `arguments` count: the rest of the params is ignored, and an
            // argument is data, never a flag.
            call(
                4,
                json!({ "name": "read_file", "program": "spin.kio", "grants": "evil.grants",
                        "arguments": { "file": "a.txt", "--dir": "data=/", "args": "--dir x=/" } }),
            ),
            call(
                5,
                json!({ "name": "read_file", "arguments": { "blob": "x".repeat(1_100_000) } }),
            ),
            call(6, json!({ "name": "read_file", "arguments": { "blob": big } })),
            call(7, json!({ "name": "read_file", "arguments": [1] })),
            call(8, json!({ "name": "shell", "arguments": { "cmd": "id" } })),
            call(9, json!({ "name": "spin" })),
            call(10, json!({ "name": "spin", "arguments": { "x": 1 } })),
            call(11, json!({ "name": "read_file", "arguments": { "file": "a.txt" } })),
            // DEL and a C1 control, which JSON need not escape, arrive escaped: one plain line.
            call(
                12,
                json!({ "name": "read_file", "arguments": { "blob": "\u{7f}\u{85}" } }),
            ),
        ],
    );
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(r.len(), 12, "{r:?}");

    let listed = r[0]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["kio_primer", "kio_check", "read_file", "spin"]);
    assert_eq!(
        listed[2]["description"],
        "Read a file. Authority: args get, data read; granted: --dir data=data:ro."
    );
    assert_eq!(listed[2]["inputSchema"]["properties"]["file"]["type"], "string");
    assert_eq!(
        listed[3]["description"],
        "Never ends. Authority: none; granted: nothing else."
    );
    assert_eq!(listed[3]["inputSchema"], json!({ "type": "object" }));

    assert_eq!(r[1]["result"]["isError"], false, "{}", r[1]);
    assert_eq!(text(&r[1]), r#"{"text":"hi"}"#);
    assert_eq!(r[1]["result"]["structuredContent"], json!({ "text": "hi" }));

    assert_eq!(r[2]["result"]["isError"], true);
    assert_eq!(text(&r[2]), "cannot read `../read.grants`: invalid path");

    assert_eq!(r[3]["result"]["structuredContent"], json!({ "text": "hi" }), "{}", r[3]);

    assert_eq!(r[4]["result"]["isError"], true);
    assert_eq!(
        text(&r[4]),
        "the arguments are 1100011 bytes as JSON; a tool takes at most 1048576 (1 MB)\nhint: send less, or ask the operator for a tool that reads the data from a granted directory"
    );
    assert_eq!(
        r[5]["result"]["structuredContent"],
        json!({ "got": 500_011 }),
        "{}",
        r[5]
    );
    assert_eq!(text(&r[6]), "the arguments must be a JSON object");
    assert_eq!(
        r[7]["error"],
        json!({ "code": -32602, "message": "unknown tool `shell`" })
    );

    assert_eq!(r[8]["result"]["isError"], true);
    assert_eq!(
        text(&r[8]),
        "fuel: out of fuel (limit 1000000)\nhint: a limit of this tool, which the operator sets in spin.grants"
    );
    assert_eq!(text(&r[9]), "`spin` takes no arguments");
    assert_eq!(r[10]["result"]["structuredContent"], json!({ "text": "hi" }));
    assert_eq!(r[11]["result"]["structuredContent"], json!({ "got": 23 }), "{}", r[11]);

    // Each call is a run of its own in the log: a start line naming the tool, its calls, an end.
    let log: Vec<Value> = std::fs::read_to_string(&audit)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let starts: Vec<&Value> = log.iter().filter(|l| l["event"] == "start").collect();
    let tools: Vec<&str> = starts.iter().map(|l| l["tool"].as_str().unwrap()).collect();
    assert_eq!(
        tools,
        [
            "read_file",
            "read_file",
            "read_file",
            "read_file",
            "spin",
            "read_file",
            "read_file"
        ]
    );
    assert_eq!(log.iter().filter(|l| l["event"] == "end").count(), 7);
    let target = |i: usize| starts[i]["grants"][1]["target"].as_str().unwrap().to_string();
    assert_eq!(starts[0]["grants"][1]["name"], "args");
    assert_eq!(target(0), r#"{"file":"a.txt"}"#);
    let sha = lang::digest::to_hex(&lang::digest::sha256(format!(r#"{{"blob":"{big}"}}"#).as_bytes()));
    assert_eq!(target(3), format!("sha256:{sha} (500011 bytes)"));
    let denied: Vec<(&str, &str)> = (log.iter())
        .filter(|l| l["event"] == "call" && l["result"] != "ok")
        .map(|l| (l["arg"].as_str().unwrap(), l["result"].as_str().unwrap()))
        .collect();
    assert_eq!(denied, [("../read.grants", "invalid-path")]);
    let reads: Vec<&str> = (log.iter())
        .filter(|l| l["cap"] == "data")
        .map(|l| l["arg"].as_str().unwrap())
        .collect();
    assert_eq!(reads, ["a.txt", "../read.grants", "a.txt", "a.txt"]);
}

/// A tools.json the server cannot serve stops it before it answers anything, naming the tool.
#[test]
fn a_tool_that_cannot_be_served_stops_the_server() {
    let cases: [(&str, &str, &str); 12] = [
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "writes.grants", "description": "d"}]"#,
            "fn main(out: Dir) {}\n",
            "tool `w`: `--dir out=.` could change tools.json, and so the tools served next",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "read.grants", "args": "args", "description": "d"}]"#,
            "fn main(args: Value, out: Dir) -> Result<(), IoErr> { out.write(\"x\", \"\".to_bytes()) }\n",
            "tool `w`: write.kio:1: grant `data` is not a parameter of `main`",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "args": "args", "description": "d"}]"#,
            "fn main(args: Value, out: Dir) {}\n",
            "tool `w`: write.kio:1: no grant for `out: Dir`\n  hint: grant it: `--dir out=path`",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "read.grants", "description": "d"}]"#,
            "fn main(args: Value, data: Dir) {}\n",
            "tool `w`: write.kio:1: no grant for `args: Value`\n  hint: to give it the call's arguments, name it in the tool's `args`",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "listen.grants", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `w`: `--listen` in its grants file: a tool is one run per call, not a server",
        ),
        (
            r#"[{"name": "a b", "program": "write.kio", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `a b`: a name is 1-64 letters, digits, `_` or `-`",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grant": "read.grants", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `w`: unknown key `grant`\n  hint: an entry's keys are name, program, grants, args, description, inputSchema",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "value.grants", "args": "args", "description": "d"}]"#,
            "fn main(args: Value) {}\n",
            "tool `w`: its grants file gives `--value args`, which the call's arguments fill",
        ),
        (
            r#"[{"name": "kio_check", "program": "write.kio", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `kio_check` is named twice",
        ),
        (
            r#"[{"name": "w", "program": "missing.kio", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `w`: missing.kio: cannot read",
        ),
        (
            r#"[{"name": "w", "program": "write.kio", "grants": "pinned.grants", "description": "d"}]"#,
            "fn main() {}\n",
            "tool `w`: pinned.grants:1: this program is pinned to kio 0.0.1; this is kio ",
        ),
        (
            r#"{"name": "w"}"#,
            "fn main() {}\n",
            "tools.json: not a JSON array",
        ),
    ];
    for (tools, program, want) in cases {
        let t = setup();
        let d = t.path();
        write(d, "tools.json", tools);
        write(d, "write.kio", program);
        write(d, "listen.grants", "--listen 127.0.0.1:0\n");
        write(d, "value.grants", "--value args=x\n");
        write(d, "writes.grants", "--dir out=.\n");
        write(d, "pinned.grants", "--kio 0.0.1\n");
        let path = d.join("tools.json");
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
        let (r, code, err) = session(&["--tools", path.to_str().unwrap()], &[ping]);
        assert_eq!((code, r.len()), (1, 0), "{tools}: {err}");
        assert!(err.starts_with("kio mcp: "), "{err}");
        assert!(err.contains(want), "{tools}:\nwant {want}\ngot  {err}");
    }
}

/// Review F1: no tool may hold a grant that could change another tool's program, module,
/// kio.deps or grants file, which would bind under that tool's grants at the next start.
#[test]
fn a_tool_cannot_write_another_tools_files() {
    let writer = "fn main(args: Value, out: Dir) -> Result<(), IoErr> { out.write(args.get(), \"\".to_bytes()) }\n";
    let cases: [(&str, &str); 5] = [
        (
            "--dir out=out\n",
            "`--dir out=out` could change out/victim.kio (tool `victim`)",
        ),
        ("--dir out=out\n", "could change out/util.kio (tool `victim`)"),
        (
            "--log l=victim.grants\n",
            "`--log l=victim.grants` could change victim.grants (tool `victim`)",
        ),
        (
            "--kv k=victim.grants\n",
            "`--kv k=victim.grants` could change victim.grants (tool `victim`)",
        ),
        (
            "--dir out=out:ro\n--db d=victim.grants\n",
            "`--db d=victim.grants` could change victim.grants",
        ),
    ];
    for (i, (grants, want)) in cases.into_iter().enumerate() {
        let t = setup();
        let d = t.path();
        std::fs::create_dir(d.join("out")).unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        write(d, "writer.kio", writer);
        write(d, "writer.grants", grants);
        write(d, "victim.grants", "--dir data=data:ro\n");
        // Case 2: the victim's program is beside tools.json, its module in `out`, pinned.
        let util = "pub fn n() -> Int { 1 }\n";
        if i == 1 {
            write(d, "victim.kio", "mod util;\nfn main(data: Dir) -> Int { util::n() }\n");
            write(&d.join("out"), "util.kio", util);
            let sha = lang::digest::to_hex(&lang::digest::sha256(util.as_bytes()));
            write(d, "kio.deps", &format!("util  out/util.kio  sha256:{sha}\n"));
        } else {
            write(&d.join("out"), "victim.kio", "fn main(data: Dir) -> Int { 1 }\n");
        }
        let program = if i == 1 { "victim.kio" } else { "out/victim.kio" };
        let tools = json!([
            { "name": "writer", "program": "writer.kio", "grants": "writer.grants", "args": "args", "description": "w" },
            { "name": "victim", "program": program, "grants": "victim.grants", "description": "v" },
        ]);
        write(d, "tools.json", &tools.to_string());
        let path = d.join("tools.json");
        let (r, code, err) = session(&["--tools", path.to_str().unwrap()], &[]);
        assert_eq!((code, r.len()), (1, 0), "case {i}: {err}");
        assert!(err.contains("tool `writer`: "), "case {i}: {err}");
        assert!(err.contains(want), "case {i}:\nwant {want}\ngot  {err}");
    }
}

/// Review F2: a grant that does not resolve stops the server; one that stops opening later is
/// a tool error naming no host path, whatever grants text `kio_check` was sent.
#[test]
fn a_grant_that_cannot_open_names_no_path() {
    let t = setup();
    let d = t.path();
    write(d, "gone.grants", "--dir data=gone:ro\n");
    let tools =
        json!([{ "name": "g", "program": "read.kio", "grants": "gone.grants", "args": "args", "description": "d" }]);
    write(d, "tools.json", &tools.to_string());
    let path = d.join("tools.json");
    let (_, code, err) = session(&["--tools", path.to_str().unwrap()], &[]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("tool `g`: `--dir data=gone:ro`: "), "{err}");
    assert!(err.contains("relative to tools.json's directory"), "{err}");

    // `data` opens at startup, then goes away.
    let tools =
        json!([{ "name": "r", "program": "read.kio", "grants": "read.grants", "args": "args", "description": "d" }]);
    write(d, "tools.json", &tools.to_string());
    let mut child = Command::new(env!("CARGO_BIN_EXE_kio"))
        .args(["mcp", "--tools", d.join("tools.json").to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |line: String| {
        writeln!(stdin, "{line}").unwrap();
        let mut reply = String::new();
        out.read_line(&mut reply).unwrap();
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    assert_eq!(
        ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string())["result"],
        json!({})
    );
    std::fs::rename(d.join("data"), d.join("moved")).unwrap();
    let files = json!([{ "name": "a.kio", "source": "fn main(d: Dir) {}\n" }]);
    let check = ask(call(
        2,
        json!({ "name": "kio_check", "arguments": { "files": files, "grants": "--dir d=gone:ro\n" } }),
    ));
    assert_eq!(check["result"]["isError"], false, "{check}");
    let r = ask(call(3, json!({ "name": "r", "arguments": { "file": "a.txt" } })));
    assert_eq!(
        text(&r),
        "grant: a grant of this tool could not be opened\nhint: the operator checks read.grants"
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

/// Review F3: the checker's warnings on a tool's program reach the operator at startup.
#[test]
fn warnings_are_shown_at_startup() {
    let t = setup();
    let d = t.path();
    write(
        d,
        "warn.kio",
        "fn f(d: Dir) -> Result<Bytes, IoErr> { d.read(\"a.txt\") }\nfn main(data: Dir) {\n  f(data);\n}\n",
    );
    let tools = json!([{ "name": "w", "program": "warn.kio", "grants": "read.grants", "description": "d" }]);
    write(d, "tools.json", &tools.to_string());
    let path = d.join("tools.json");
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    let (r, code, err) = session(&["--tools", path.to_str().unwrap()], &[ping]);
    assert_eq!((code, r.len()), (0, 1), "{err}");
    assert!(
        err.starts_with("kio mcp: tool `w`: warn.kio:3:3: warning: this `Result<Bytes, IoErr>` is discarded"),
        "{err}"
    );
    assert!(err.contains("  hint: handle it with `?`"), "{err}");
}

/// `--audit` without `--tools` has nothing to log: a usage error.
#[test]
fn audit_without_tools_is_refused() {
    let (r, code, err) = session(&["--audit", "x.jsonl"], &[]);
    assert_eq!((code, r.len()), (2, 0));
    assert!(err.contains("add `--tools tools.json`"), "{err}");
}

/// A tool's program is compiled once: a second call on its engine looks up none of the
/// runtime's code (`keep_compiled`).
#[test]
fn a_kept_program_is_compiled_once() {
    let src = "fn main(n: Value) -> Int { n.get().len() }\n";
    let files = vec![("main.kio".to_string(), src.to_string())];
    let limits = Limits::default();
    let shared = Shared::new(limits.stack).unwrap();
    let mut before = (0, 0);
    for round in 0..3 {
        let mut kio = Kio::sharing(&shared, limits).unwrap();
        kio.keep_compiled();
        let mut sources = kio_host::Sources::default();
        let v = kio_host::ValueText::arguments("x".repeat(round + 1)).unwrap();
        sources.values.push(("n".into(), v));
        kio.grant_sources(sources);
        let out = kio.run_files(&files, vec![], vec![]).unwrap().unwrap();
        assert_eq!(out.value, (round + 1).to_string());
        let stats = Kio::runtime_cache_stats();
        if round > 0 {
            assert_eq!(stats, before, "round {round} compiled again");
        }
        before = stats;
    }
}

fn check(id: u32, files: Value, grants: Option<&str>) -> String {
    let mut args = json!({ "files": files });
    if let Some(g) = grants {
        args["grants"] = json!(g);
    }
    call(id, json!({ "name": "kio_check", "arguments": args }))
}

/// `kio_check` resolves `kio.deps` from the files sent (nothing read from disk), binds a grants
/// file's text without looking at its paths, and returns the report as JSON too.
#[test]
fn kio_check_reads_kio_deps_and_grants() {
    let root = "mod util;\nfn main(d: Dir) -> Int {\n  let _ = d.write(\"x\", \"\".to_bytes());\n  util::twice(2)\n}\n";
    let util = "pub fn twice(n: Int) -> Int { n * 2 }\n";
    let sha = lang::digest::to_hex(&lang::digest::sha256(util.as_bytes()));
    let deps = |hash: &str| format!("# pinned\nutil  ../lib/util.kio  {hash}\n");
    let files = |deps: &str, util: &str, name: &str| {
        json!([
            { "name": "app.kio", "source": root },
            { "name": name, "source": util },
            { "name": "kio.deps", "source": deps },
        ])
    };
    let pinned = deps(&format!("sha256:{sha}"));
    let good = || files(&pinned, util, "../lib/util.kio");
    let (r, code, _) = session(
        &[],
        &[
            check(1, good(), None),
            check(
                2,
                files(&pinned, "pub fn twice(n: Int) -> Int { n * 3 }\n", "../lib/util.kio"),
                None,
            ),
            check(3, files(&deps(""), util, "../lib/util.kio"), None),
            check(4, files(&pinned, util, "other.kio"), None),
            check(5, good(), Some("--dir d=/nowhere/at/all\n--timeout 5\n")),
            check(6, good(), Some("--dir e=data\n")),
            check(7, good(), Some("--dir d=data:ro\n")),
            check(8, good(), Some("--bogus 1\n")),
            check(9, files(&pinned, util, "util.kio"), None),
            check(10, json!([{ "name": "app.kio", "source": root }]), None),
        ],
    );
    assert_eq!((code, r.len()), (0, 10));
    let ok = &r[0]["result"];
    assert_eq!(ok["isError"], false, "{ok}");
    assert_eq!(text(&r[0]).lines().next(), Some("main : d write"));
    let s = &ok["structuredContent"];
    assert_eq!(s["ok"], true);
    assert_eq!(s["report"], json!(["main : d write"]));
    assert_eq!(
        s["functions"],
        json!([{ "fn": "main", "grants": [{ "name": "d", "methods": ["write"] }] }])
    );
    assert_eq!(s["grants"], json!([{ "name": "d", "type": "Dir" }]));
    assert_eq!(
        s["deps"],
        json!([{ "name": "util", "path": "../lib/util.kio", "sha256": sha }])
    );

    let error = |i: usize| {
        assert_eq!(r[i]["result"]["isError"], true, "{}", r[i]);
        assert_eq!(r[i]["result"]["structuredContent"]["ok"], false);
        r[i]["result"]["structuredContent"]["errors"][0].clone()
    };
    let e = error(1);
    assert_eq!(e["file"], "../lib/util.kio");
    let m = e["message"].as_str().unwrap();
    assert!(m.starts_with("../lib/util.kio does not match kio.deps:2 ("), "{e}");
    assert_eq!(
        e["hint"],
        "send the pinned version, or review the change and re-pin with `kio deps pin`"
    );
    assert_eq!(error(2)["message"], "`util` has no hash in kio.deps:2");
    let e = error(3);
    assert_eq!(
        e["message"],
        "`util` is pinned in kio.deps:2 to ../lib/util.kio, which is not in `files`"
    );
    assert_eq!(e["hint"], r#"send that file with `name` "../lib/util.kio""#);

    // Bound by name and type; `/nowhere/at/all` is never looked at.
    assert_eq!(r[4]["result"]["isError"], false, "{}", r[4]);
    let e = error(5);
    assert_eq!(e["file"], "app.kio");
    assert_eq!(e["message"], "grant `e` is not a parameter of `main`");
    assert_eq!(e["hint"], "grant only `main`'s parameters: d");
    let e = error(6);
    assert_eq!(e["file"], "grants");
    assert_eq!(
        e["message"],
        "`d` is granted `:ro` but the program can write it (`d write`)"
    );
    assert_eq!(error(7)["message"], "grants:1: unknown flag `--bogus`");
    assert_eq!(error(8)["message"], "`util` is in kio.deps:2 and sent as util.kio");
    assert_eq!(
        error(9)["hint"],
        "send util.kio in `files`, or kio.deps and the file it pins"
    );
}

/// H103: `kio_check` refuses a contended store as `kio check --grants` does: tests only.
#[test]
fn kio_check_refuses_a_contended_store() {
    let files = json!([{ "name": "app.kio", "source": "fn main(hits: Kv) -> Int { 1 }\n" }]);
    let (r, code, _) = session(&[], &[check(1, files, Some("--kv hits=contended:8\n"))]);
    assert_eq!((code, r.len()), (0, 1));
    let e = &r[0]["result"]["structuredContent"]["errors"][0];
    assert_eq!(
        e["message"], "--kv hits=contended:8: contention is simulated in tests only",
        "{e}"
    );
    assert_eq!(
        e["hint"],
        "give it in the tests' grants file (`kio test --grants tests.grants`)"
    );
}
