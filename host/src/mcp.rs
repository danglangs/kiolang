//! `kio mcp`: an MCP server on stdio, one JSON-RPC message per line. It teaches and checks; it
//! runs only the programs the operator lists with `--tools` (H59), each under the grants file
//! the operator gave it: grants are the operator's decision (open question 31).

mod tools;

use crate::{captured, locate, NAMED};
use serde_json::{json, Value};
use std::io::{BufRead, Read};
use tools::Tool;

/// Idioms first, then the reference: E4 measured 45/45 first try (43 with the reference alone)
/// and 18% lower cost (open question 218).
const PRIMER: &str = concat!(
    include_str!("../../docs/primer.md"),
    "\n\n",
    include_str!("../../docs/language.md")
);
const VERSION: &str = "2025-06-18";
/// Source `kio_check` accepts per call, names, sources and grants together: checking runs in the
/// host, outside any sandbox, so its input is bounded (with the checker's own budgets, open
/// question 58).
const MAX_SOURCE: usize = 1 << 20;
/// Bytes of one message, read no further: room for `MAX_SOURCE` escaped in JSON.
const MAX_MESSAGE: usize = 2 << 20;

/// `kio mcp [--tools tools.json [--audit FILE]]`.
pub fn command(flags: &[&str]) -> i32 {
    let (mut tools, mut audit) = (None, None);
    for pair in flags.chunks(2) {
        match pair {
            ["--tools", p] if tools.is_none() => tools = Some(*p),
            ["--audit", p] if audit.is_none() => audit = Some(*p),
            _ => return crate::fail("usage: kio mcp [--tools tools.json [--audit log]]".into()),
        }
    }
    let tools = match (tools, audit) {
        (None, Some(_)) => {
            return crate::fail(
                "`--audit` logs tool calls, and there are none\n  hint: add `--tools tools.json`".into(),
            )
        }
        (None, None) => Vec::new(),
        (Some(path), audit) => match tools::load(path, audit) {
            Ok(t) => t,
            Err(e) => {
                let lines: Vec<String> = e.lines().map(kio_host::escape_shown).collect();
                eprintln!("kio mcp: {}", lines.join("\n"));
                return 1;
            }
        },
    };
    serve(&tools)
}

/// Answer requests from stdin until EOF. A bad message gets an error reply, never an exit; a
/// line over `MAX_MESSAGE` is refused unparsed and skipped without being held.
fn serve(tools: &[Tool]) -> i32 {
    let mut stdin = std::io::stdin().lock();
    loop {
        let mut line = Vec::new();
        match (&mut stdin).take(MAX_MESSAGE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let reply = if line.len() > MAX_MESSAGE && line.last() != Some(&b'\n') {
            if skip_line(&mut stdin).is_err() {
                break;
            }
            Some(error(Value::Null, -32600, "a message takes at most 2 MB"))
        } else if line.iter().all(u8::is_ascii_whitespace) {
            None
        } else {
            handle(&line, tools)
        };
        if let Some(reply) = reply {
            println!("{reply}");
        }
    }
    0
}

/// Drop input through the next newline, a buffer at a time.
fn skip_line(r: &mut impl BufRead) -> std::io::Result<()> {
    loop {
        let buf = r.fill_buf()?;
        let (n, end) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), buf.is_empty()),
        };
        r.consume(n);
        if end {
            return Ok(());
        }
    }
}

/// The reply to one line, or `None` for a notification.
fn handle(line: &[u8], tools: &[Tool]) -> Option<Value> {
    let Ok(msg) = serde_json::from_slice::<Value>(line) else {
        return Some(error(Value::Null, -32700, "parse error"));
    };
    let id = msg.get("id")?.clone();
    let params = msg.get("params").unwrap_or(&Value::Null);
    let result = match msg.get("method").and_then(Value::as_str) {
        Some("initialize") => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(VERSION),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "kio", "version": env!("CARGO_PKG_VERSION") },
        })),
        Some("ping") => Ok(json!({})),
        Some("tools/list") => {
            let mut list = kio_tools();
            list.extend(tools.iter().map(Tool::listed));
            Ok(json!({ "tools": list }))
        }
        Some("tools/call") => call(params, tools),
        _ => return Some(error(id, -32601, "method not found")),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(m) => error(id, -32602, &m),
    })
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn kio_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "kio_primer",
            "description": "The kio language guide: syntax, types and the rules the checker enforces. Read it before writing kio.",
            "inputSchema": { "type": "object", "properties": {} },
        }),
        json!({
            "name": "kio_check",
            "description": "Check kio source in a sandbox. Returns the authority report as text: `main`'s line and one `name : param methods` line per function main reaches that uses a capability; then, if any, a blank line, `reached only from tests:` and those lines; then, if any, a blank line and a count of the functions not listed (`N more use no capability, M are unreached (K use a capability); --all lists every function`). On failure, errors as a JSON array of {file, line, message, hint}. structuredContent holds the same as JSON: {ok, report, report_tests, functions: [{fn, grants: [{name, methods}]}], grants: [{name, type}], deps, errors}. A file named `kio.deps` pins modules: a `mod NAME;` it lists is the file sent under the line's PATH, with the pinned sha256. With `grants` (a grants file's text, as `kio check --grants` takes), its grants are bound to `main` by name and type; no path in it is looked at.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "description": "The root file first, then the files it and those files load with `mod` (`NAME.kio`, or the path kio.deps pins), and kio.deps if there is one.",
                        "items": {
                            "type": "object",
                            "properties": { "name": { "type": "string" }, "source": { "type": "string" } },
                            "required": ["name", "source"],
                        },
                    },
                    "grants": { "type": "string", "description": "A grants file's text: one flag a line, as `kio run --grants` reads it." },
                },
                "required": ["files"],
            },
        }),
    ]
}

/// A `tools/call` result, or the error message for an unknown tool or bad arguments.
fn call(params: &Value, tools: &[Tool]) -> Result<Value, String> {
    let bad = "expected a known tool name and valid arguments";
    let args = params.get("arguments");
    let name = params.get("name").and_then(Value::as_str);
    let (text, is_error, structured) = match name {
        Some("kio_primer") => (PRIMER.to_string(), false, None),
        Some("kio_check") => {
            let list = args.and_then(|a| a.get("files")?.as_array()).ok_or(bad)?;
            let grants = match args.and_then(|a| a.get("grants")) {
                None | Some(Value::Null) => None,
                Some(Value::String(g)) => Some(g.as_str()),
                Some(_) => return Err(bad.into()),
            };
            let (text, is_error, structured) = check(list, grants).ok_or(bad)??;
            (text, is_error, Some(structured))
        }
        Some(n) => match tools.iter().find(|t| t.name == n) {
            Some(t) => return Ok(t.call(args)),
            None => return Err(format!("unknown tool `{}`", kio_host::escape_line(n))),
        },
        None => return Err(bad.into()),
    };
    let mut r = json!({ "content": [{ "type": "text", "text": text }], "isError": is_error });
    if let Some(s) = structured {
        r["structuredContent"] = s;
    }
    Ok(r)
}

/// Check in the host, as `kio check` does. Returns the text, whether it is an error, and the
/// structured result; `None` for bad arguments, `Some(Err)` for input over `MAX_SOURCE`.
fn check(list: &[Value], grants: Option<&str>) -> Option<Result<(String, bool, Value), String>> {
    let mut files = list
        .iter()
        .map(|f| {
            Some((
                f.get("name")?.as_str()?.to_string(),
                f.get("source")?.as_str()?.to_string(),
            ))
        })
        .collect::<Option<Vec<_>>>()
        .filter(|f| !f.is_empty())?;
    let size = files.iter().map(|(n, s)| n.len() + s.len()).sum::<usize>() + grants.map_or(0, str::len);
    if size > MAX_SOURCE {
        return Some(Err("kio_check takes at most 1 MB of source per call".into()));
    }
    let deps_text = files
        .iter()
        .position(|(n, _)| n == "kio.deps")
        .map(|i| files.remove(i).1);
    if files.is_empty() {
        return None;
    }
    // Each file as the agent named it, for errors: a pinned module is checked as `NAME.kio`.
    let mut shown: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    let deps = match deps_text.map(|t| pinned(&mut files, &mut shown, &t)) {
        None => vec![],
        Some(Ok(d)) => d,
        Some(Err(e)) => return Some(Ok(failed(vec![e]))),
    };
    let program = match kio_host::check_program(&files) {
        Ok(p) => p,
        Err(diags) => return Some(Ok(failed(rows(&files, &shown, &diags)))),
    };
    if let Some(text) = grants {
        if let Err(errors) = bind(&program, text, &files, &shown) {
            return Some(Ok(failed(errors)));
        }
    }
    let s = lang::shown(&program);
    let a = lang::authority(&program);
    let functions: Vec<Value> = (s.main.iter().chain(&s.tests))
        .filter_map(|l| l.split(" :").next().map(str::trim))
        .map(|f| {
            let uses = a.funcs.get(f).map_or(&[][..], Vec::as_slice);
            let grants: Vec<Value> = uses.iter().map(|(n, m)| json!({ "name": n, "methods": m })).collect();
            json!({ "fn": f, "grants": grants })
        })
        .collect();
    let structured = json!({
        "ok": true,
        "report": s.main,
        "report_tests": s.tests,
        "functions": functions,
        "grants": a.main.iter().map(|(n, t)| json!({ "name": n, "type": t })).collect::<Vec<_>>(),
        "deps": deps,
        "errors": [],
    });
    Some(Ok((s.text(), false, structured)))
}

/// The error result for `errors`, each `{file, line, message, hint}`.
fn failed(errors: Vec<Value>) -> (String, bool, Value) {
    let structured = json!({ "ok": false, "report": [], "report_tests": [], "functions": [], "grants": [], "deps": [], "errors": errors });
    (Value::Array(errors).to_string(), true, structured)
}

/// `diags` on `files` as error rows, each file named as `shown`.
fn rows(files: &[(String, String)], shown: &[String], diags: &[kio_host::Diag]) -> Vec<Value> {
    (diags.iter().zip(locate(files, diags)))
        .map(|(d, (f, line))| {
            // A module comes in `files` here, not from disk.
            let hint = match d
                .message
                .strip_prefix("unknown module `")
                .and_then(|m| m.strip_suffix('`'))
            {
                Some(m) if d.hint.as_deref().is_some_and(|h| h.starts_with("add a file")) => {
                    Some(format!("send {m}.kio in `files`, or kio.deps and the file it pins"))
                }
                _ => d.hint.clone(),
            };
            json!({ "file": shown[f], "line": line, "message": d.message, "hint": hint })
        })
        .collect()
}

/// An error row with no line.
fn row(file: &str, msg: &str) -> Value {
    let (message, hint) = match msg.split_once("\n  hint: ") {
        Some((m, h)) => (m, Some(h)),
        None => (msg, None),
    };
    json!({ "file": file, "line": null, "message": message, "hint": hint })
}

/// Resolve the `mod` lines (the root's and its modules') that `kio.deps` (`text`) lists to the
/// files sent under the paths it pins, each with its pinned hash, and rename each to `NAME.kio`
/// for the checker (`shown` keeps the path). Nothing is read from disk. The dependencies, as `--json`'s `deps`.
fn pinned(files: &mut [(String, String)], shown: &mut [String], text: &str) -> Result<Vec<Value>, Value> {
    let lines = crate::deps::parse(text, "kio.deps").map_err(|e| row("kio.deps", &e))?;
    let mut deps = Vec::new();
    let declared: Vec<String> = files
        .iter()
        .flat_map(|(_, s)| crate::mod_lines(s))
        .map(|(n, _)| n)
        .collect();
    let mut seen = std::collections::HashSet::new();
    for name in declared.into_iter().filter(|n| seen.insert(n.clone())) {
        let Some(line) = lines.iter().find(|l| l.name == name) else {
            continue;
        };
        let at = format!("kio.deps:{}", line.at);
        let own = format!("{name}.kio");
        if files.iter().any(|(n, _)| *n == own) {
            let msg = format!("`{name}` is in {at} and sent as {own}\n  hint: send one");
            return Err(row("kio.deps", &msg));
        }
        let Some(hash) = &line.hash else {
            let msg = format!("`{name}` has no hash in {at}\n  hint: review it, then `kio deps pin`");
            return Err(row("kio.deps", &msg));
        };
        let Some(i) = files.iter().position(|(n, _)| *n == line.path) else {
            let msg = format!(
                "`{name}` is pinned in {at} to {}, which is not in `files`\n  hint: send that file with `name` {:?}",
                line.path, line.path
            );
            return Err(row("kio.deps", &msg));
        };
        let found = crate::deps::sha256_hex(files[i].1.as_bytes());
        if found != *hash {
            let (p, f) = (crate::deps::short(hash), crate::deps::short(&found));
            let msg = format!(
                "{} does not match {at} ({p} pinned, {f} found)\n  hint: send the pinned version, or review the change and re-pin with `kio deps pin`",
                line.path
            );
            return Err(row(&line.path, &msg));
        }
        files[i].0 = own;
        shown[i] = line.path.clone();
        deps.push(json!({ "name": name, "path": line.path, "sha256": found }));
    }
    Ok(deps)
}

/// Bind the grants in `text`, a grants file, to `program`'s entries by name and type, as
/// `kio check --grants` does, with its `:ro` and `:verify` refusals; no path is opened or looked
/// at. The errors, as rows.
fn bind(program: &lang::Program, text: &str, files: &[(String, String)], shown: &[String]) -> Result<(), Vec<Value>> {
    // `grants_flags` keeps the lines it read for the run's path errors: the agent's text is none.
    let lines = || {
        crate::GRANTS_LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let kept = std::mem::take(&mut *lines());
    // A `--kio` pin is checked against this kio, as `kio check --grants` checks it (REL6).
    let parsed = || crate::grants_flags(text, "grants", &[]).and_then(|f| crate::pinned(f, true));
    let (flags, out) = captured(true, parsed);
    *lines() = kept;
    let flags = flags.map_err(|_| vec![row("grants", &tools::first_error(&out))])?;
    let report = lang::report(program);
    let refused = |msg: String| vec![row("grants", &msg)];
    let (mut named, mut ro) = (Vec::new(), Vec::new());
    for pair in flags.chunks(2) {
        let (flag, spec) = (pair[0].as_str(), pair[1].as_str());
        let Some((_, kind)) = NAMED.iter().find(|(f, _)| *f == flag) else {
            continue;
        };
        if matches!(flag, "--http-methods" | "--http-header") {
            continue;
        }
        let (name, rest) = spec.split_once('=').unwrap_or((spec, ""));
        if flag == "--kv" && kio_host::kv::contended(name, rest).is_some() {
            return Err(refused(kio_host::kv::contended_refusal(spec)));
        }
        let writes = match flag {
            "--kv" if kio_host::kv::split_spec(rest).1 => kio_host::kv::write_in_report(&report, name),
            "--db" if kio_host::kv::split_spec(rest).1 => kio_host::db::write_in_report(&report, name),
            _ => None,
        };
        if let Some(m) = writes {
            return Err(refused(format!(
                "`{name}` is granted read-only but the program can call `{name} {m}`\n  hint: drop `:ro` or remove the writes"
            )));
        }
        if flag == "--hmac" && rest.ends_with(":verify") && kio_host::signs_in_report(&report, name) {
            return Err(refused(format!(
                "`{name}` is granted `:verify` but the program can sign with it\n  hint: drop `:verify`, or remove the `sign` call"
            )));
        }
        if flag == "--dir" && kio_host::kv::split_spec(rest).1 {
            ro.push(name.to_string());
        }
        named.push((name.to_string(), *kind));
    }
    if flags.iter().step_by(2).any(|f| f == "--listen") {
        let socket = ["Incoming", "Outgoing", "WsMessage", "WsSend"];
        for (n, ty) in program.main_params() {
            if let Some(kind) = socket.iter().find(|k| **k == ty) {
                named.push((n, *kind));
            }
        }
    }
    if let Some(why) = kio_host::read_only_refusal(&report, &ro) {
        return Err(refused(why));
    }
    kio_host::bind_grants(program, &named).map_err(|diags| rows(files, shown, &diags))
}
