//! `kio mcp --tools tools.json` (H59): kio programs served as MCP tools. The operator's file names
//! each tool's program and grants file; the agent sends only a tool's name and its arguments,
//! which reach the program as one `Value`. Each call is a `kio run --grants` of its own.

use crate::{
    captured, is_ident, read_program, read_regular, run_program, with_grants, Grants, JsonOut, Program, ToolRun, NAMED,
};
use kio_host::{Shared, ValueText};
use serde_json::{json, Value};
use std::cell::RefCell;

/// One tool, as bound at startup.
pub(super) struct Tool {
    pub(super) name: String,
    /// The operator's description, then the authority and grants (`listed`).
    description: String,
    input_schema: Value,
    /// The `Value` parameter the call's arguments fill.
    args: Option<String>,
    prog: Program,
    flags: Vec<String>,
    grants: Grants,
    engine: RefCell<Option<Shared>>,
}

/// The most bytes of tools.json read.
const TOOLS_MAX: u64 = 1 << 20;

/// The keys a tools.json entry may have.
const KEYS: [&str; 6] = ["name", "program", "grants", "args", "description", "inputSchema"];

/// Flags a tool's grants file may not hold: a tool is one run per call, not a server.
const SERVER_FLAGS: [&str; 3] = ["--listen", "--host", "--ws-origin"];

/// Read tools.json at `path` and bind every tool, `audit` (if given) added to each one's flags.
/// From here on the working directory is tools.json's, which every path in it and in its grants
/// files is relative to. An error says which tool and why.
pub(super) fn load(path: &str, audit: Option<&str>) -> Result<Vec<Tool>, String> {
    let audit = match audit.map(std::path::absolute) {
        Some(Ok(p)) => Some(p.display().to_string()),
        Some(Err(e)) => return Err(format!("--audit: {e}")),
        None => None,
    };
    let bytes = read_regular(path.as_ref(), TOOLS_MAX, false).map_err(|e| format!("{path}: {e}"))?;
    let entries = match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Array(a)) => a,
        Ok(_) => return Err(format!("{path}: not a JSON array\n  hint: list the tools: `[{{\"name\": .., \"program\": .., \"grants\": .., \"description\": ..}}]`")),
        Err(e) => return Err(format!("{path}: not JSON: {e}")),
    };
    let dir = std::path::Path::new(path)
        .parent()
        .filter(|d| !d.as_os_str().is_empty());
    if let Some(dir) = dir {
        std::env::set_current_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // tools.json, from its own directory.
    let file = std::path::Path::new(path)
        .file_name()
        .map_or(path.into(), |f| f.to_string_lossy().into_owned());
    let mut tools: Vec<Tool> = Vec::new();
    let which = |i: usize, entry: &Value| {
        let name = entry.get("name").and_then(Value::as_str).map(kio_host::escape_line);
        name.map_or(format!("entry {}", i + 1), |n| format!("tool `{n}`"))
    };
    for (i, entry) in entries.iter().enumerate() {
        let tool = parse(entry, audit.as_deref()).map_err(|e| format!("{path}: {}: {e}", which(i, entry)))?;
        if tools.iter().any(|t| t.name == tool.name) || ["kio_primer", "kio_check"].contains(&tool.name.as_str()) {
            return Err(format!(
                "{path}: tool `{}` is named twice\n  hint: give each tool its own name (`kio_primer` and `kio_check` are kio's)",
                tool.name
            ));
        }
        tools.push(tool);
    }
    // What the operator decided is not a call's to change for the next start: tools.json, and every
    // tool's program files (modules and kio.deps too) and grants file, whichever tool holds the grant.
    let mut kept: Vec<(String, Option<&str>)> = vec![(file, None)];
    for t in &tools {
        kept.extend((t.prog.paths.iter()).map(|p| (p.display().to_string(), Some(t.name.as_str()))));
        kept.extend(t.grants.file.iter().map(|g| (g.path.clone(), Some(t.name.as_str()))));
    }
    for t in &tools {
        for (f, owner) in &kept {
            if let Some(w) = writer(&t.flags, f) {
                let whose = owner.map_or(String::new(), |o| format!(" (tool `{o}`)"));
                return Err(format!(
                    "{path}: tool `{}`: `{w}` could change {f}{whose}, and so the tools served next\n  hint: keep tools.json and every tool's program and grants files outside every writable grant",
                    t.name
                ));
            }
        }
    }
    for t in &mut tools {
        t.bind().map_err(|e| format!("{path}: tool `{}`: {e}", t.name))?;
    }
    Ok(tools)
}

/// The first writable grant in `flags` that could change `file`: a `--dir` (not `:ro`) it is
/// reached through, or `file` as the `--audit`, a `--log`, or a `--kv` or `--db` file or one of
/// its side files.
fn writer(flags: &[String], file: &str) -> Option<String> {
    flags.chunks(2).find_map(|p| {
        let (flag, spec) = (p[0].as_str(), p[1].as_str());
        let target = spec.split_once('=').map_or(spec, |(_, t)| t);
        let writes = match flag {
            "--dir" if !kio_host::kv::split_spec(spec).1 => {
                kio_host::path_id(target.as_ref()).is_ok_and(|id| kio_host::within(file.as_ref(), id))
            }
            "--audit" => crate::same_file(spec, file),
            "--log" => crate::same_file(kio_host::log_split(target).0, file),
            "--kv" | "--db" => {
                (crate::store_files(flag, kio_host::kv::split_spec(target).0).iter()).any(|s| crate::same_file(s, file))
            }
            _ => false,
        };
        writes.then(|| format!("{flag} {spec}"))
    })
}

/// The tool `entry` describes, its program read and its grants file parsed; not yet bound.
fn parse(entry: &Value, audit: Option<&str>) -> Result<Tool, String> {
    let Some(obj) = entry.as_object() else {
        return Err("not a JSON object".into());
    };
    if let Some(k) = obj.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!(
            "unknown key `{}`\n  hint: an entry's keys are {}",
            kio_host::escape_line(k),
            KEYS.join(", ")
        ));
    }
    let text = |key: &str, required: bool| -> Result<Option<String>, String> {
        match obj.get(key) {
            None if required => Err(format!(
                "no `{key}`\n  hint: every tool has a name, a program and a description"
            )),
            None => Ok(None),
            Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(format!("`{key}` must be a non-empty string")),
        }
    };
    let name = text("name", true)?.unwrap_or_default();
    let ok_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.len() > 64 || !name.chars().all(ok_char) {
        return Err("a name is 1-64 letters, digits, `_` or `-`".into());
    }
    let program = text("program", true)?.unwrap_or_default();
    let description = text("description", true)?.unwrap_or_default();
    let grants = text("grants", false)?;
    let args = text("args", false)?;
    if let Some(a) = args.as_deref().filter(|a| !is_ident(a)) {
        return Err(format!(
            "`args` is `{}`, not a parameter name\n  hint: name `main`'s `Value` parameter that takes the arguments: `\"args\": \"args\"`",
            kio_host::escape_line(a)
        ));
    }
    let input_schema = match obj.get("inputSchema") {
        None => json!({ "type": "object" }),
        Some(s @ Value::Object(_)) => s.clone(),
        Some(_) => return Err("`inputSchema` must be a JSON object (a JSON Schema)".into()),
    };
    let (prog, out) = captured(true, || read_program(&program));
    let prog = prog.map_err(|_| first_error(&out))?;
    let mut given: Vec<&str> = Vec::new();
    if let Some(g) = &grants {
        given.extend(["--grants", g]);
    }
    if let Some(a) = audit {
        given.extend(["--audit", a]);
    }
    let (flags, out) = captured(true, || with_grants(&given));
    let (flags, grants) = flags.map_err(|_| first_error(&out))?;
    for p in flags.chunks(2) {
        let (flag, spec) = (p[0].as_str(), p[1].as_str());
        if SERVER_FLAGS.contains(&flag) {
            return Err(format!(
                "`{flag}` in its grants file: a tool is one run per call, not a server\n  hint: drop it"
            ));
        }
        if flag == "--value" && args.is_some() && spec.split('=').next() == args.as_deref() {
            return Err(format!(
                "its grants file gives `--value {}`, which the call's arguments fill\n  hint: drop that line, or name another parameter in `args`",
                args.as_deref().unwrap_or_default()
            ));
        }
        // Every call would fail to open it, saying where kio looked: refused here, to the operator.
        let dir = spec.split_once('=').map(|(_, d)| kio_host::kv::split_spec(d).0);
        if let (Some(d), "--dir") = (dir, flag) {
            if let Err(e) = kio_host::path_id(d.as_ref()) {
                return Err(format!(
                    "`--dir {spec}`: {e}\n  hint: a grants file's paths are relative to tools.json's directory"
                ));
            }
        }
    }
    Ok(Tool {
        name,
        description,
        input_schema,
        args,
        prog,
        flags,
        grants,
        engine: RefCell::new(None),
    })
}

/// The first error `out` holds, its hint after it, as one message.
pub(super) fn first_error(out: &JsonOut) -> String {
    let Some(e) = out.errors.first() else {
        return "failed without an error (a kio bug)".into();
    };
    let message = e["message"].as_str().unwrap_or_default();
    let at = match (e["file"].as_str(), e["line"].as_u64()) {
        (Some(f), Some(l)) => format!("{f}:{l}: "),
        _ => String::new(),
    };
    match e["hint"].as_str() {
        Some(h) => format!("{at}{message}\n  hint: {h}"),
        None => format!("{at}{message}"),
    }
}

impl Tool {
    /// Bind the tool's grants as `kio check --grants` binds them, and add its authority and
    /// grants to its description. The checker's warnings go to stderr, as `kio check` shows them.
    fn bind(&mut self) -> Result<(), String> {
        let empty = ValueText::arguments("{}".into()).expect("`{}` is a value");
        let (code, out) = captured(true, || self.run(empty, true));
        for w in &out.warnings {
            let at = format!("{}:{}:{}", w["file"].as_str().unwrap_or_default(), w["line"], w["col"]);
            let message = kio_host::escape_shown(w["message"].as_str().unwrap_or_default());
            eprintln!("kio mcp: tool `{}`: {at}: warning: {message}", self.name);
            if let Some(h) = w["hint"].as_str() {
                eprintln!("  hint: {}", kio_host::escape_shown(h));
            }
        }
        if code != 0 {
            let e = first_error(&out);
            // A `Value` the grants do not give may be the one meant for the call's arguments.
            return Err(match e.split_once("\n  hint: ") {
                Some((m, _)) if self.args.is_none() && m.contains("no grant for `") && m.ends_with(": Value`") => {
                    format!("{m}\n  hint: to give it the call's arguments, name it in the tool's `args`; else grant it in the tool's grants file")
                }
                _ => e,
            });
        }
        let line = |entry: &str| {
            (out.report.iter())
                .find(|l| l.split(" :").next().map(str::trim) == Some(entry))
                .and_then(|l| l.split_once(':'))
                .map(|(_, a)| a.trim().to_string())
        };
        let authority = match (line("init"), line("main")) {
            (Some(i), m) => format!("init: {i}; main: {}", m.unwrap_or_default()),
            (None, m) => m.unwrap_or_default(),
        };
        let authority = if authority.is_empty() { "nothing" } else { &authority };
        let shown: Vec<String> = (self.flags.chunks(2))
            .filter(|p| NAMED.iter().any(|(f, _)| *f == p[0]))
            .map(|p| format!("{} {}", p[0], p[1]))
            .collect();
        let granted = if shown.is_empty() {
            "nothing else".into()
        } else {
            shown.join(", ")
        };
        self.description = format!("{} Authority: {authority}; granted: {granted}.", self.description);
        Ok(())
    }

    /// The entry `tools/list` shows.
    pub(super) fn listed(&self) -> Value {
        json!({ "name": self.name, "description": self.description, "inputSchema": self.input_schema })
    }

    /// `run_program` with the tool's flags and `args` (JSON text) as its `Value`; with `dry`, as
    /// `kio check --grants`. Nothing printed: the caller captures `--json`'s object.
    fn run(&self, value: ValueText, dry: bool) -> i32 {
        let flags: Vec<&str> = self.flags.iter().map(String::as_str).collect();
        let tool = ToolRun {
            name: &self.name,
            args: self.args.as_deref().map(|a| (a, value)),
            engine: &self.engine,
        };
        run_program(&self.prog, &flags, &self.grants, dry, None, Some(tool), false)
    }

    /// A `tools/call` of this tool with `arguments` (absent is `{}`): the MCP result. An error
    /// the agent can act on is the result's, with `isError`.
    pub(super) fn call(&self, arguments: Option<&Value>) -> Value {
        let empty = serde_json::Map::new();
        let args = match arguments {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(m)) => m,
            Some(_) => return result("the arguments must be a JSON object".into(), true, None),
        };
        if self.args.is_none() && !args.is_empty() {
            return result(format!("`{}` takes no arguments", self.name), true, None);
        }
        // JSON escapes the C0 controls; DEL and the C1 controls too, so the text is one plain line.
        let mut text = String::new();
        for c in serde_json::to_string(args).unwrap_or_default().chars() {
            match c.is_control() {
                true => text.push_str(&format!("\\u{:04x}", c as u32)),
                false => text.push(c),
            }
        }
        let value = match ValueText::arguments(text) {
            Ok(v) => v,
            Err(e) => return result(e.replace("\n  hint: ", "\nhint: "), true, None),
        };
        // What was bound at startup is what runs: a program file replaced since is not served.
        let (_, ends) = kio_host::places_of(&self.prog.paths);
        if let Some(i) = ends
            .iter()
            .zip(&self.prog.ids)
            .position(|((end, _), id)| *end != Some(*id))
        {
            let file = self.prog.paths[i].display();
            return result(
                format!("`{file}` changed since kio mcp started; the tool serves the program it bound\nhint: the operator restarts kio mcp to serve the new version"),
                true,
                None,
            );
        }
        let (code, out) = captured(true, || self.run(value, false));
        let Some(e) = out.errors.first() else {
            if code != 0 {
                return result(
                    "internal: the call failed without an error (a kio bug)".into(),
                    true,
                    None,
                );
            }
            let value = out.value.unwrap_or_default();
            let structured = serde_json::from_str::<Value>(&value).ok().filter(Value::is_object);
            return result(value, false, structured);
        };
        let kind = e["kind"].as_str().unwrap_or_default();
        let message = e["message"].as_str().unwrap_or_default();
        if kind == "err" {
            return result(message.into(), true, None);
        }
        // A grant that will not open is the operator's to fix; its message names host paths.
        if kind == "grant" {
            let file = self
                .grants
                .file
                .as_ref()
                .map_or("its grants file".into(), |g| g.to_string());
            let text = format!("grant: a grant of this tool could not be opened\nhint: the operator checks {file}");
            return result(text, true, None);
        }
        let at = match (e["file"].as_str(), e["line"].as_u64()) {
            (Some(f), Some(l)) => format!(" (at {f}:{l})"),
            _ => String::new(),
        };
        // The agent cannot raise a limit: the operator sets them.
        let limit = ["fuel", "memory", "timeout", "stack", "calls", "io"].contains(&kind);
        let hint = match (limit, e["hint"].as_str(), &self.grants.file) {
            (true, _, Some(g)) => Some(format!("a limit of this tool, which the operator sets in {g}")),
            (true, _, None) => {
                Some("a limit of this tool: kio run's default, which the operator sets in a grants file".into())
            }
            (false, h, _) => h.map(String::from),
        };
        let text = match hint {
            Some(h) => format!("{kind}: {message}{at}\nhint: {h}"),
            None => format!("{kind}: {message}{at}"),
        };
        result(text, true, None)
    }
}

/// A `tools/call` result: `text`, whether it is an error, and a JSON object for
/// `structuredContent`.
fn result(text: String, is_error: bool, structured: Option<Value>) -> Value {
    let mut r = json!({ "content": [{ "type": "text", "text": text }], "isError": is_error });
    if let Some(s) = structured {
        r["structuredContent"] = s;
    }
    r
}
