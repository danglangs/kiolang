//! `kio review NEW --base OLD`: one page from the evidence `kio check` and `kio test` produce
//! (R1a). Every line carries its label; nothing on the page is a verdict.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod api;
mod contracts;
mod envelope;
mod mutant_proofs;
mod mutants;
mod proved;

const USAGE: &str =
    "usage: kio review <new.kio> --base <old.kio> [--grants file [grant flags]] [--test-grants file] [--requirements file] [--entry file [--entry-grants file [grant flags]] [--entry-test-grants file]].. [--envelope policy] [--seed s] [--mutants n] [--mutations file] [--solver PATH] [--json] [--json-and-page PATH] [--verbose]";

/// The largest requirements file diffed, and the most line pairs the diff compares.
const REQUIREMENTS_MAX: u64 = 1 << 20;
const DIFF_CELLS_MAX: usize = 4_000_000;

/// A test whose fuel or peak memory changed by more than 1/`RESOURCE_SHARE` (2%) has a row.
const RESOURCE_SHARE: u64 = 50;

/// A section's line: its label (empty under a labelled line) and text.
type Row = (&'static str, String);

/// What each capability method leaves for a person to check: the type, the methods (empty: all)
/// and what the host does not see.
const BLIND_SPOTS: [(&str, &[&str], &str); 8] = [
    (
        "Db",
        &["exec", "query", "transaction", "exec_rows", "transaction_rows"],
        "the SQL text and what it changes",
    ),
    (
        "Http",
        &["send", "get", "send_all"],
        "the paths, headers and bodies sent",
    ),
    (
        "Dir",
        &["write", "create", "append", "remove", "create_dir", "rename"],
        "what is written or removed",
    ),
    ("Kv", &["set", "swap", "delete", "add"], "the values"),
    (
        "Outgoing",
        &["send", "begin", "write", "end"],
        "what the client receives",
    ),
    ("WsSend", &["text", "binary", "close"], "what the client receives"),
    ("Hmac", &["sign"], "what is signed"),
    ("Log", &[], "what is logged"),
];

/// The capability methods that leave nothing for a person to check: they read, or the host
/// decides the result. Every caps.wit method is here or in `BLIND_SPOTS` (a unit test).
#[cfg(test)]
const NO_BLIND_SPOT: &[(&str, &[&str])] = &[
    ("Dir", &["read", "list", "exists", "read_range", "stat"]),
    (
        "Incoming",
        &[
            "method",
            "target",
            "header_names",
            "header_values",
            "body",
            "peer",
            "body_len",
            "body_range",
        ],
    ),
    ("Kv", &["get", "keys", "scan"]),
    ("WsMessage", &["kind", "conn", "data", "target", "header"]),
    ("Rng", &["bytes", "int"]),
    ("Clock", &["now_ms", "sleep_ms"]),
    ("Hmac", &["verify"]),
    ("Secret", &["matches"]),
    ("Value", &["get"]),
];

const SAME_AUTHOR: &str = "tests and properties were written by the same author as the code unless stated";

/// What the command line names, read: each side's files and path, the grants file for NEW's
/// `main`, the tests' grants file, and the requirements file on each side (`None` when absent).
struct Inputs {
    old: (String, Program),
    /// OLD's file does not exist but its directory does: `old` is that directory's modules
    /// under an empty `main` (`read_old`, R1d1).
    old_absent: bool,
    new: (String, Program),
    grants: Option<(String, Vec<u8>)>,
    /// The grant flags given after `--grants` (R1d4): bound with it, the same on both sides.
    extra: Vec<String>,
    /// The grants file beside OLD's program at G's path relative to NEW's (R1a4).
    old_grants: Beside,
    test: TestGrants,
    /// `--requirements`' path as given, and the file on each side.
    requirements: Option<Requirements>,
    entries: Vec<Entry>,
    /// The tests' seed (`--seed`), which also draws the mutants.
    seed: u64,
    /// How many generated mutants to run (`--mutants`).
    mutants: usize,
    /// The mutations file (`--mutations`), read once and parsed (R1b2).
    mutations: Option<mutants::File>,
    /// Each side's `kio.deps` files (`[old, new]`, each once): its path and sha256, read with
    /// the programs (R1f).
    deps_files: [Vec<(String, String)>; 2],
    /// The solver `--solver` names (H83); without it, the pinned z3 on `PATH` if there is one.
    solver: Option<prove::Solver>,
    /// `--verbose`: each proof's rlimit and each clause's fuel, and the solver's path.
    verbose: bool,
    /// `--envelope`'s lines (RV8c).
    envelope: Option<envelope::Envelope>,
}

/// `--requirements`' path as given, and on each side the file's path and text (`None`: absent).
type Requirements = (String, [(String, Option<String>); 2]);

/// A grants file of NEW's and the grant flags given after it, and what is at its place beside
/// OLD's program.
type GrantsGiven<'a> = (Option<&'a (String, Vec<u8>)>, &'a [String], &'a Beside);

/// Another entry of the change (`--entry`): the path as given, escaped; OLD's program (`None`:
/// neither the file nor its directory is there) and NEW's, each with its path; its
/// `--entry-grants` file and the grant flags after it; its `--entry-test-grants`.
struct Entry {
    name: String,
    old: Option<(String, Program)>,
    /// OLD has no file here: the entry is new (`old` is its directory's modules, `read_old`).
    old_absent: bool,
    /// Where OLD's entry is or would be.
    old_path: String,
    new: (String, Program),
    grants: Option<(String, Vec<u8>)>,
    extra: Vec<String>,
    old_grants: Beside,
    /// `None`: the entry's tests run under the root's (`--test-grants`, R1d3).
    test: Option<TestGrants>,
}

/// A tests' grants file (`--test-grants`, `--entry-test-grants`) and its fakes.
#[derive(Default)]
struct TestGrants {
    file: Option<(String, Vec<u8>)>,
    /// Each `--http name=fake:FILE` of the file, as `(name, FILE)`.
    fakes: Vec<(String, String)>,
    /// Each FILE of `fakes` read once, for both sides' tests and Identity.
    fake_files: Vec<(String, Result<Vec<u8>, String>)>,
    /// Each FILE of `fake_files` that `kio test`'s rules accept (`fake_file`): only these are hashed.
    fakes_ok: Vec<String>,
    /// Each FILE of `fakes_ok` and what is at its place beside OLD's program (R1d7).
    old_fakes: Vec<(String, Beside)>,
    /// Each `--kv name=contended:N` of the file (H103), as `(name, N)`: a fake store.
    contended: Vec<(String, u32)>,
    /// What is at the file's place beside OLD's program (RV6).
    old_file: Option<Beside>,
}

impl TestGrants {
    /// The flags that apply the file, none for the defaults.
    fn flags(&self) -> Vec<&str> {
        self.file.as_ref().map_or(vec![], |(t, _)| vec!["--grants", t.as_str()])
    }

    /// The file as the Tests section names it.
    fn shown(&self) -> &str {
        self.file.as_ref().map_or(DEFAULT_TEST_GRANTS, |(t, _)| t.as_str())
    }
}

/// Where a grants file of NEW's sits beside OLD's program: G's path relative to NEW's directory,
/// escaped, and what is there (`Err` when G is outside NEW's directory).
type Beside = Result<(String, OldGrants), ()>;

/// What is beside OLD's program at a grants file's place. OLD's tree may be anyone's: only a
/// regular file inside its directory, reached through no symlink, is read, and why another is
/// not is never shown.
enum OldGrants {
    /// Nothing: the file is new.
    Absent,
    /// The file's path and contents.
    File(String, Vec<u8>),
    /// Not compared, and why: the end of the page's line.
    NotCompared(&'static str),
    /// Not compared: OLD's program is in NEW's directory, so the file there is NEW's.
    Shared,
}

impl OldGrants {
    fn file(&self) -> Option<(String, Vec<u8>)> {
        match self {
            OldGrants::File(p, b) => Some((p.clone(), b.clone())),
            _ => None,
        }
    }
}

/// The directory of the program at `p`.
fn dir_of(p: &str) -> std::path::PathBuf {
    match Path::new(p).parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => ".".into(),
    }
}

/// `g`'s path below the directory of the program `new`, as given (RV7): the shortest ancestor of
/// `g` (made absolute; a `..` refused) that is NEW's directory, and the rest, in which no symlink
/// is followed, so the path compared with OLD's is the one `g` names. `None` when not below.
fn below(new: &str, g: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let nd = dir_of(new).canonicalize().ok()?;
    let abs = std::path::absolute(g).ok()?;
    if abs.components().any(|c| c == std::path::Component::ParentDir) {
        return None;
    }
    let mut ancestors: Vec<&Path> = abs.ancestors().collect();
    ancestors.reverse();
    let top = ancestors
        .into_iter()
        .find(|a| a.canonicalize().is_ok_and(|c| c == nd))?;
    let rel = abs.strip_prefix(top).ok()?;
    (!rel.as_os_str().is_empty()).then(|| (top.to_path_buf(), rel.to_path_buf()))
}

/// Refuses a run grants file `g` below NEW's directory that is a symlink or reached through one
/// (RV7): the review compares the file at the path given, and a link would run another one.
fn no_link(flag: &str, new: &str, g: &str) -> Result<(), i32> {
    let Some((mut path, rel)) = below(new, g) else {
        return Ok(());
    };
    for c in rel.components() {
        path.push(c);
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(fail(format!(
                "{flag} {}: {} is a symlink; the review compares the file at the path given with the base's\n  hint: put the grants file itself at that path, not a link to another",
                kio_host::escape_line(g),
                kio_host::escape_line(&path.display().to_string())
            )));
        }
    }
    Ok(())
}

/// Refuses a path grant of the grants file `g` (or of the flags after it, `extra`) that is, or is
/// reached through, a symlink inside the checkout (RT1a): the review compares a grant by its text,
/// and a link the change commits would point the run somewhere else. The paths:
/// a `--dir`, `--kv`, `--db` or `--log` path, `--audit`, and a `file:` key source.
fn no_linked_grant(flag: &str, new: &str, g: &str, bytes: &[u8], extra: &[String]) -> Result<(), i32> {
    let text = std::str::from_utf8(bytes).unwrap_or_default();
    // A file that does not parse is binding's error.
    let Ok(mut flags) = captured(true, || grants_flags(text, g, extra)).0 else {
        return Ok(());
    };
    flags.extend(extra.iter().cloned());
    let Ok(nd) = dir_of(new).canonicalize() else {
        return Ok(());
    };
    // A link is the change's when it is inside the checkout (the outermost directory above NEW's
    // holding `.git`, so a nested one cannot lower it); with none, every link is. One NEW's own
    // path passes through is not.
    let top = nd.ancestors().filter(|d| d.join(".git").exists()).last();
    let reached = std::path::absolute(dir_of(new)).unwrap_or_default();
    for pair in flags.chunks(2) {
        let (f, spec) = (pair[0].as_str(), pair[1].as_str());
        let (name, target) = spec.split_once('=').unwrap_or((spec, ""));
        let path = match f {
            "--audit" => spec,
            "--dir" | "--kv" | "--db" => kio_host::kv::split_spec(target).0,
            "--log" => kio_host::log_split(target).0,
            "--hmac" | "--secret" | "--http-header" => match key_file(f, target) {
                Some(p) => p,
                None => continue,
            },
            _ => continue,
        };
        let Ok(abs) = std::path::absolute(path) else { continue };
        let mut at = std::path::PathBuf::new();
        for c in abs.components() {
            at.push(c);
            let link = std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
            let inside = || match top {
                Some(t) => (at.parent().and_then(|d| d.canonicalize().ok())).is_some_and(|d| d.starts_with(t)),
                None => true,
            };
            if link && !reached.starts_with(&at) && inside() {
                let grant = if f == "--audit" {
                    f.to_string()
                } else {
                    format!("{f} {}", ascii(name))
                };
                // Relative to the working directory, as grants paths are.
                let cwd = std::env::current_dir().unwrap_or_default();
                let shown = at.strip_prefix(&cwd).unwrap_or(&at).display().to_string();
                return Err(fail(format!(
                    "{flag} {}: `{grant}` names {}, a symlink inside the checkout; the review compares the grant's text, and the run would reach where the link points\n  hint: grant the directory or file itself, not a link to it",
                    kio_host::escape_line(g),
                    kio_host::escape_line(&shown)
                )));
            }
        }
    }
    Ok(())
}

/// The file at `g`'s path relative to `new`'s directory, beside the program `old`. OLD's file is
/// read up to `GRANTS_MAX`, as NEW's is: a longer one is not compared.
fn beside_old(old: &str, new: &str, g: &str) -> Beside {
    let dir = dir_of;
    let Some((_, rel)) = below(new, g) else {
        return Err(());
    };
    let Ok(nd) = dir(new).canonicalize() else {
        return Err(());
    };
    let shown = kio_host::escape_line(&rel.display().to_string());
    let not = |why| Ok((shown.clone(), OldGrants::NotCompared(why)));
    let refused = "is not a regular file inside its directory";
    let Ok(od) = dir(old).canonicalize() else {
        return not(refused);
    };
    if od == nd {
        return Ok((shown, OldGrants::Shared));
    }
    // Every component below OLD's directory a directory, the last a regular file, none a symlink
    // (`rel` has no `..`: `below` refuses one).
    let mut path = dir(old);
    let parts: Vec<_> = rel.components().collect();
    for (i, c) in parts.iter().enumerate() {
        path.push(c);
        let last = i + 1 == parts.len();
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((shown, OldGrants::Absent)),
            Ok(m) if last && m.is_file() => {}
            Ok(m) if !last && m.is_dir() => {}
            _ => return not(refused),
        }
    }
    if !path.canonicalize().is_ok_and(|p| p.starts_with(&od)) {
        return not(refused);
    }
    // A hard link could be to any file (NEW's own included): `nofollow` refuses one too.
    match read_regular(&path, GRANTS_MAX, true) {
        Ok(bytes) => Ok((shown, OldGrants::File(path.display().to_string(), bytes))),
        Err(Unread::TooLarge) => not("is over 1 MiB"),
        Err(_) => not(refused),
    }
}

/// `kio review`: exit 1 if a side or entry does not check, a grants file does not bind, a NEW test
/// fails, the mutant runs do not finish, an entry of the mutations file cannot run, a NEW
/// obligation is refuted or a file changed while the review ran; else 3 if authority was added, a
/// dependency added or changed, a test removed, a mutant of the mutations file survived, a
/// contract clause changed, a proof was lost or a proof rests on a new assumption; else 0. 2 for
/// usage. The code is computed from the reasons (H88), each pushed beside the row it repeats.
pub(crate) fn review(path: &str, flags: &[&str], json: bool, verbose: bool) -> i32 {
    // `--json-and-page PATH` (RV3): `--json`'s object on stdout, the page written to PATH.
    let mut flags = flags.to_vec();
    let at = flags.iter().position(|f| *f == "--json-and-page");
    let page_to = at.and_then(|i| flags.get(i + 1).copied());
    if let Some(i) = at {
        flags.drain(i..(i + 2).min(flags.len()));
    }
    let json = json || at.is_some();
    let (inputs, out) = captured(json, || {
        let again = flags.contains(&"--json-and-page");
        match (at, page_to) {
            (Some(_), None) => return Err(fail(USAGE.into())),
            _ if again => return Err(fail("`--json-and-page` is given twice\n  hint: give it once".into())),
            (_, Some(p)) => {
                if let Err(e) = std::fs::write(p, "") {
                    let p = kio_host::escape_line(p);
                    let msg = format!(
                        "--json-and-page {p}: cannot write it: {e}\n  hint: name a file in a directory that exists"
                    );
                    return Err(fail(msg));
                }
            }
            _ => {}
        }
        inputs(path, &flags, verbose)
    });
    let inputs = match inputs {
        Ok(i) => i,
        Err(code) => {
            if json {
                println!("{}", json!({"ok": false, "errors": out.errors}));
            }
            // The page of a review that could not start: its errors, as the text output gives them.
            if let Some(p) = page_to {
                let mut text = String::new();
                for e in &out.errors {
                    for (i, l) in error_lines(e).iter().enumerate() {
                        let pad = if i == 0 { "kio: " } else { "  " };
                        text.push_str(&format!("{pad}{l}\n"));
                    }
                }
                let _ = std::fs::write(p, text);
            }
            return code;
        }
    };
    let mut page = Page {
        envelope: inputs.envelope.clone(),
        ..Page::default()
    };
    let requirements = inputs.requirements.as_ref().map(requirements);
    let checks = authority(&inputs, &mut page);
    page.changed_json = match checks {
        true => changed_functions(&suites(&inputs)),
        false => json!(null),
    };
    let tests = match checks {
        true => tests(&inputs, &mut page),
        false => {
            let line = "not run: a program does not check (Authority)";
            page.tests.push(("error", line.into()));
            json!(null)
        }
    };
    not_checked(&inputs, &mut page);
    if checks {
        module_mains(&inputs, &mut page);
    }
    // Every file was read before the runs; one that changed since does not match its hash.
    let identity = identity(&inputs, &mut page);
    for p in &page.changed {
        // A fake's name as its Identity line shows it.
        let mutations = inputs.mutations.as_ref().is_some_and(|m| m.path == *p);
        let fake = test_grants(&inputs).any(|(_, t)| t.fakes_ok.contains(p));
        let p = match fake || mutations {
            true => ascii(p),
            false => kio_host::escape_line(p),
        };
        let what = format!("{p} changed while the review ran");
        page.reasons.push(Reason::new("identity", "file_changed", None, what));
    }
    page.reasons
        .sort_by_key(|r| SECTIONS.iter().position(|s| *s == r.section));
    let code = exit_code(&page.reasons);
    let mut text = format!("{}\n", verdict(&page.reasons, code));
    if let Some((rows, _)) = &requirements {
        section(&mut text, "Requirements", rows);
    }
    section(&mut text, "Authority", &page.authority);
    if !page.contracts.is_empty() {
        section(&mut text, "Contracts", &page.contracts);
    }
    section(&mut text, "Tests", &page.tests);
    if checks {
        section(&mut text, "Resources", &labelled("measured", &page.resources));
    }
    section(&mut text, "Not checked", &page.not_checked);
    text.push_str("Identity\n");
    page.identity.iter().for_each(|l| text.push_str(&format!("  {l}\n")));
    for r in page.reasons.iter().filter(|r| r.section == "identity") {
        text.push_str(&format!("  {:<12} {}\n", "error", r.what));
    }
    if !json {
        print!("{text}");
        return code;
    }
    if let Some(p) = page_to {
        if let Err(e) = std::fs::write(p, &text) {
            // PATH was writable when the review started; the json still goes out.
            eprintln!(
                "kio: --json-and-page {}: cannot write the page: {e}",
                kio_host::escape_line(p)
            );
        }
    }
    let reasons: Vec<_> = page.reasons.iter().map(Reason::json).collect();
    let summary = summary(&page, &tests);
    let line = json!({
        "requirements": requirements.as_ref().map(|r| r.1.clone()),
        "authority": page.authority_json,
        "contracts": page.contracts_json,
        "tests": tests,
        "resources": page.resources_json,
        "not_checked": page.not_checked_json,
        "identity": identity,
        "changed": page.changed_json,
        "summary": summary,
        "exit": {"code": code, "reasons": reasons},
    });
    println!("{line}");
    code
}

/// `summary` (RV3): the page's headline counts. The proofs' (`null` when no program has a
/// contract or the tests did not run), the Tests section's `mutants:` line (`null` when none
/// ran: killed, run, and the survivors not listed because a proof settles their clause) and its
/// `old:` and `new:` lines.
fn summary(page: &Page, tests: &serde_json::Value) -> serde_json::Value {
    let mut s = match page.contracts_json.is_null() {
        true => {
            json!({"proved": null, "kept": null, "lost": null, "unknown": null, "refuted": null, "contradictory": null})
        }
        false => page.proof_counts.clone(),
    };
    let rows = tests["mutants"]["rows"].as_array();
    let settled = contracts::settled(&page.contracts_json);
    s["mutants"] = match rows {
        None => json!(null),
        Some(rows) => {
            let killed = rows.iter().filter(|m| !m["killed_by"].is_null()).count();
            let unlisted = (rows.iter())
                .filter(|m| m["killed_by"].is_null() && m["stopped_by"].is_null())
                .filter(|m| {
                    let (f, c) = (m["function"].as_str().unwrap_or_default(), m["clause"].as_str());
                    c.is_some_and(|c| settled.contains_key(&(f.to_string(), c.to_string())))
                })
                .count();
            json!({"killed": killed, "total": rows.len(), "clause_not_listed": unlisted})
        }
    };
    let side = |k: &str| match tests[k].is_object() {
        true => json!({"passed": tests[k]["passed"], "failed": tests[k]["failed"]}),
        false => json!(null),
    };
    s["tests"] = json!({"old": side("old"), "new": side("new")});
    s
}

/// Why `kio review` exits 1 or 3 (H88): one cause, with the section and row that show it.
#[derive(Debug, Clone, PartialEq)]
struct Reason {
    section: &'static str,
    kind: &'static str,
    /// The function, spelled as every other field names one (H76): contracts and written mutants.
    function: Option<String>,
    /// The page's row.
    what: String,
    /// The row in plain words for the verdict line, when it differs (RV8a); not in `--json`.
    plain: Option<String>,
    /// With `--envelope` (RV8c), on `authority.added` and `grants_widened`: the envelope lines
    /// covering it, `None` when it is outside.
    inside: Option<Option<Vec<usize>>>,
}

/// The sections a reason can name, in page order (dependencies are rows of Not checked).
const SECTIONS: [&str; 5] = ["authority", "contracts", "tests", "dependencies", "identity"];

/// The causes of exit 3; every other cause exits 1, so a kind not listed fails closed.
const EXIT_3: [(&str, &str); 19] = [
    ("authority", "added"),
    ("authority", "grants_widened"),
    ("authority", "grants_not_compared"),
    ("authority", "unreviewed_authority"),
    ("dependencies", "added"),
    ("dependencies", "changed"),
    ("tests", "removed"),
    ("tests", "written_survived"),
    ("contracts", "requires_added"),
    ("contracts", "ensures_added"),
    ("contracts", "clause_removed"),
    ("contracts", "clause_changed"),
    ("contracts", "invariant_added"),
    ("contracts", "invariant_removed"),
    ("contracts", "invariant_changed"),
    ("contracts", "proof_lost"),
    ("contracts", "assumes"),
    ("contracts", "assumes_weaker"),
    ("contracts", "assumes_changed"),
];

impl Reason {
    fn new(section: &'static str, kind: &'static str, function: Option<String>, what: String) -> Reason {
        Reason {
            section,
            kind,
            function,
            what,
            plain: None,
            inside: None,
        }
    }

    fn plain(mut self, words: String) -> Reason {
        self.plain = Some(words);
        self
    }

    fn code(&self) -> i32 {
        match EXIT_3.contains(&(self.section, self.kind)) {
            true => 3,
            false => 1,
        }
    }

    fn json(&self) -> serde_json::Value {
        let mut v = json!({"section": self.section, "kind": self.kind, "function": self.function, "what": self.what});
        if let Some(i) = &self.inside {
            v["inside_envelope"] = json!(i);
        }
        v
    }
}

/// The page's first line (RV8a): `OK`, or the verdict and its first reason of the exit's code
/// in page order, with how many more there are.
fn verdict(reasons: &[Reason], code: i32) -> String {
    let word = match code {
        0 => return "OK".into(),
        3 => "REVIEW REQUIRED",
        _ => "FAILED",
    };
    let of: Vec<&Reason> = reasons.iter().filter(|r| r.code() == code).collect();
    let first = of.first().map_or("", |r| r.plain.as_deref().unwrap_or(&r.what));
    match of.len() {
        0 | 1 => format!("{word}: {first}"),
        n => format!("{word}: {first} and {} more", n - 1),
    }
}

/// The review's exit, from its reasons alone: 1 if any cause exits 1, else 3 if any, else 0.
fn exit_code(reasons: &[Reason]) -> i32 {
    reasons.iter().map(Reason::code).min().unwrap_or(0)
}

/// Each tests' grants file with how the page prefixes its lines: the root's, then each entry's
/// own (`--entry-test-grants`).
fn test_grants(inputs: &Inputs) -> impl Iterator<Item = (String, &TestGrants)> {
    let entries = (inputs.entries.iter()).filter_map(|e| Some((format!("{}: ", e.name), e.test.as_ref()?)));
    std::iter::once((String::new(), &inputs.test)).chain(entries)
}

/// Each section's text lines and `--json` value as it is built.
#[derive(Default)]
struct Page {
    authority: Vec<Row>,
    authority_json: serde_json::Value,
    tests: Vec<Row>,
    /// The Contracts section (H73), empty when neither side has a contract.
    contracts: Vec<Row>,
    contracts_json: serde_json::Value,
    /// The proofs' counts for `summary` (RV3); `null` when the tests did not run.
    proof_counts: serde_json::Value,
    /// `changed[]` (RV3): each NEW function whose body or contract changed; `null` when a side
    /// does not check.
    changed_json: serde_json::Value,
    /// The solver that proved the contracts (H83), named in Identity.
    solver: Option<prove::Solver>,
    resources: Vec<String>,
    resources_json: serde_json::Value,
    not_checked: Vec<Row>,
    not_checked_json: serde_json::Value,
    identity: Vec<String>,
    /// Each file shown in Identity whose contents on disk no longer match its hash.
    changed: Vec<String>,
    /// Why the review exits 1 or 3, each pushed with the row it repeats (H88).
    reasons: Vec<Reason>,
    /// `--envelope`'s lines (RV8c).
    envelope: Option<envelope::Envelope>,
}

impl Page {
    fn unchecked(&mut self, line: String) {
        self.not_checked.push(("not checked", line));
    }
}

/// `title`, then each line after its label.
fn section(out: &mut String, title: &str, rows: &[Row]) {
    out.push_str(&format!("{title}\n"));
    for (label, l) in rows {
        out.push_str(&format!("  {label:<12} {l}\n"));
    }
}

/// `n` and the noun that counts it: `1 case`, `2 cases`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Each of `lines` under `label`.
fn labelled(label: &'static str, lines: &[String]) -> Vec<Row> {
    lines.iter().map(|l| (label, l.clone())).collect()
}

/// The flags parsed and every file they name read, or the exit code once the error is reported.
fn inputs(path: &str, flags: &[&str], verbose: bool) -> Result<Inputs, i32> {
    let (mut base, mut grants, mut test_grants, mut requirements) = (None, None, None, None);
    let (mut seed, mut mutants, mut mutations, mut solver) = (None, None, None, None);
    let mut envelope = None;
    let mut extra: Vec<String> = Vec::new();
    let mut entries: Vec<Given> = Vec::new();
    // Where a grant flag goes while grant flags follow `--grants` (false) or an
    // `--entry-grants` (true).
    let mut grant_flags: Option<bool> = None;
    if !flags.len().is_multiple_of(2) {
        return Err(fail(USAGE.into()));
    }
    for pair in flags.chunks(2) {
        let after = grant_flags.take();
        if RUN_FLAGS.contains(&pair[0]) {
            let to = match (after, entries.last_mut()) {
                (Some(false), _) => &mut extra,
                (Some(true), Some(e)) => &mut e.extra,
                _ => {
                    return Err(fail(format!(
                        "`{} {}` is a grant: give it right after the grants file it adds to\n  hint: `--grants app.grants {} ..`, or after an `--entry-grants FILE`",
                        pair[0],
                        kio_host::escape_line(pair[1]),
                        pair[0]
                    )))
                }
            };
            to.extend([pair[0].to_string(), pair[1].to_string()]);
            grant_flags = after;
            continue;
        }
        match (pair[0], entries.last_mut()) {
            ("--entry", _) => {
                entries.push(Given {
                    path: pair[1],
                    grants: None,
                    extra: Vec::new(),
                    test: None,
                });
                continue;
            }
            ("--entry-grants", Some(e)) if e.grants.is_none() => {
                e.grants = Some(pair[1]);
                grant_flags = Some(true);
                continue;
            }
            ("--entry-test-grants", Some(e)) if e.test.is_none() => {
                e.test = Some(pair[1]);
                continue;
            }
            (flag @ ("--entry-grants" | "--entry-test-grants"), _) => {
                return Err(fail(format!(
                "`{flag}` binds the `--entry` just before it, once\n  hint: `--entry worker.kio {flag} worker.grants`"
            )))
            }
            ("--grants", _) => grant_flags = Some(false),
            _ => {}
        }
        let slot = match pair[0] {
            "--base" => &mut base,
            "--grants" => &mut grants,
            "--test-grants" => &mut test_grants,
            "--requirements" => &mut requirements,
            "--seed" => &mut seed,
            "--mutants" => &mut mutants,
            "--mutations" => &mut mutations,
            "--solver" => &mut solver,
            "--envelope" => &mut envelope,
            _ => return Err(fail(USAGE.into())),
        };
        if slot.replace(pair[1]).is_some() {
            return Err(fail(format!("`{}` is given twice\n  hint: give it once", pair[0])));
        }
    }
    let Some(base) = base else {
        return Err(fail(
            "kio review needs the old program\n  hint: add `--base old.kio`; for a git revision, `git show REV:app.kio > old/app.kio` (guide, Reviewing a change)".into(),
        ));
    };
    let seed = match seed.map(str::parse::<u64>) {
        None => DEFAULT_SEED,
        Some(Ok(s)) => s,
        Some(Err(_)) => {
            return Err(fail(format!(
                "--seed {}: expected a non-negative integer\n  hint: `--seed 1`, the default",
                kio_host::escape_line(seed.unwrap_or_default())
            )))
        }
    };
    let max = mutants::MAX;
    let mutants = match mutants.map(str::parse::<usize>) {
        None => mutants::DEFAULT,
        Some(Ok(n)) if n <= max => n,
        Some(_) => {
            return Err(fail(format!(
                "--mutants {}: expected 0 to {max}\n  hint: `--mutants 0` runs none",
                kio_host::escape_line(mutants.unwrap_or_default())
            )))
        }
    };
    // A solver asked for must be the pinned one (exit 2), as `kio check --prove` requires.
    let solver = match solver.map(|p| prove::find(Some(Path::new(p)))) {
        None => None,
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => return Err(error("solver", &format!("{e}\n  hint: {}", prove::FIND_HINT))),
    };
    let envelope = envelope.map(envelope::read).transpose()?;
    let new = (path.to_string(), read_program(path)?);
    let (old_prog, old_absent) = read_old(base, &new.1)?;
    let old = (base.to_string(), old_prog);
    let mutations = mutations.map(|m| mutants::read(m, path)).transpose()?;
    let read = |flag: &str, g: Option<&str>| g.map(|g| read_grants(flag, g)).transpose();
    let grants = read("--grants", grants)?;
    if let Some((g, bytes)) = &grants {
        no_link("--grants", path, g)?;
        no_linked_grant("--grants", path, g, bytes, &extra)?;
    }
    let old_grants = match &grants {
        Some((g, _)) => beside_old(base, path, g),
        None => Err(()),
    };
    let requirements = match requirements {
        Some(file) if Path::new(file).is_absolute() => {
            return Err(fail(format!(
                "--requirements {file}: an absolute path names one file for both sides\n  hint: give a path relative to each program's directory, e.g. `--requirements README.md`"
            )))
        }
        Some(file) => Some((
            file.to_string(),
            [read_requirements(base, file)?, read_requirements(path, file)?],
        )),
        None => None,
    };
    let mut read_entries: Vec<Entry> = Vec::new();
    for g in &entries {
        let mut e = entry(base, path, g.path, read("--entry-grants", g.grants)?)?;
        e.extra = g.extra.clone();
        if let Some((g, bytes)) = &e.grants {
            no_link("--entry-grants", &e.new.0, g)?;
            no_linked_grant("--entry-grants", &e.new.0, g, bytes, &e.extra)?;
            e.old_grants = beside_old(&e.old_path, &e.new.0, g);
        }
        if e.new.0 == new.0 || read_entries.iter().any(|x| x.new.0 == e.new.0) {
            return Err(fail(format!(
                "--entry {}: given twice, or it is the root\n  hint: name each other entry once; the root is reviewed already",
                e.name
            )));
        }
        read_entries.push(e);
    }
    // No tests' grants file may hold a NEW program's source.
    let progs = std::iter::once(&new.1).chain(read_entries.iter().map(|e| &e.new.1));
    let sources: Vec<_> = progs.flat_map(|p| p.paths.iter()).collect();
    let test = read_test_grants("--test-grants", test_grants, (base, path), &sources)?;
    let mut tests = Vec::new();
    for (e, g) in read_entries.iter().zip(&entries) {
        let sides = (e.old_path.as_str(), e.new.0.as_str());
        tests.push(match g.test {
            Some(_) => Some(read_test_grants("--entry-test-grants", g.test, sides, &sources)?),
            None => None,
        });
    }
    for (e, t) in read_entries.iter_mut().zip(tests) {
        e.test = t;
    }
    let mut inputs = Inputs {
        old,
        old_absent,
        new,
        grants,
        extra,
        old_grants,
        test,
        requirements,
        entries: read_entries,
        seed,
        mutants,
        mutations,
        deps_files: Default::default(),
        solver,
        verbose,
        envelope,
    };
    for (i, new) in [false, true].into_iter().enumerate() {
        inputs.deps_files[i] = deps_files(&inputs, new)?;
    }
    Ok(inputs)
}

/// The `kio.deps` files one side's programs read (a program's paths after its files), each once:
/// its path and sha256.
fn deps_files(inputs: &Inputs, new: bool) -> Result<Vec<(String, String)>, i32> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (prog, _) in side_programs(inputs, new) {
        for p in &prog.paths[prog.files.len()..] {
            let shown = p.display().to_string();
            if out.iter().any(|(q, _)| *q == shown) {
                continue;
            }
            let (text, _) = kio_host::read_source(p).map_err(|e| fail(cannot_read(&shown, &e)))?;
            out.push((shown, lang::digest::to_hex(&lang::digest::sha256(text.as_bytes()))));
        }
    }
    Ok(out)
}

/// An `--entry` as the command line gives it: its path, `--entry-grants` and the grant flags
/// after it, and `--entry-test-grants`.
struct Given<'a> {
    path: &'a str,
    grants: Option<&'a str>,
    extra: Vec<String>,
    test: Option<&'a str>,
}

/// The grants file `g` of `flag`, read.
fn read_grants(flag: &str, g: &str) -> Result<(String, Vec<u8>), i32> {
    match read_regular(g.as_ref(), GRANTS_MAX, false) {
        Ok(bytes) => Ok((g.to_string(), bytes)),
        Err(Unread::TooLarge) => Err(fail(format!(
            "{flag} {}: over 1 MiB\n  hint: a grants file is one flag a line",
            kio_host::escape_line(g)
        ))),
        Err(e) => Err(fail(format!("{flag} {}: {e}", kio_host::escape_line(g)))),
    }
}

/// The tests' grants file `t` of `flag`, for the program at `new` (OLD's at `old`), read and
/// checked: no state carried from OLD's tests to NEW's, fakes inside NEW's directory, no `--dir`
/// over one of NEW's `sources`.
fn read_test_grants(
    flag: &str,
    t: Option<&str>,
    (old, new): (&str, &str),
    sources: &[&std::path::PathBuf],
) -> Result<TestGrants, i32> {
    let Some(t) = t else {
        return Ok(TestGrants::default());
    };
    let (t, bytes) = read_grants(flag, t)?;
    shared_state(flag, &t)?;
    let (fakes, fake_files, fakes_ok) = test_fakes(flag, &t, &bytes, new)?;
    source_dirs(flag, &t, sources)?;
    // Its paths resolve as a run's do, so a link inside the checkout is refused as there (lead e).
    no_linked_grant(flag, new, &t, &bytes, &[])?;
    let (flags, _) = with_grants(&["--grants", &t])?;
    let contended = (flags.chunks(2).filter(|p| p[0] == "--kv"))
        .filter_map(|p| {
            let (name, spec) = p[1].split_once('=')?;
            Some((name.to_string(), kio_host::kv::contended(name, spec)?.ok()?))
        })
        .collect();
    let old_fakes = (fakes_ok.iter())
        .map(|f| (f.clone(), beside_old(old, new, f)))
        .collect();
    let old_file = Some(beside_old(old, new, &t));
    Ok(TestGrants {
        file: Some((t, bytes)),
        fakes,
        fake_files,
        fakes_ok,
        old_fakes,
        contended,
        old_file,
    })
}

/// OLD's program at `path`, and `false`; when no file is there but its directory is, the entry
/// is new (R1d1): that directory's modules that NEW's root `new` names (beside it or in its
/// `kio.deps`) under a root with an empty `main`, and `true`. So a module function is compared
/// with its old text by its qualified name, and the old modules' tests run as the base's.
fn read_old(path: &str, new: &Program) -> Result<(Program, bool), i32> {
    let dir = Path::new(path).parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(".".as_ref());
    let missing = matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if !missing || !dir.is_dir() {
        return Ok((read_program(path)?, false));
    }
    let (listed, _) = deps::read(dir)?;
    let mods: String = (mod_lines(&new.files[0].1).into_iter())
        .filter(|(m, _)| listed.iter().any(|l| l.name == *m) || dir.join(format!("{m}.kio")).is_file())
        .map(|(m, _)| format!("mod {m};\n"))
        .collect();
    // The root is no file: it stands at its directory, whose identity each test run checks.
    let id = kio_host::path_id(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))?;
    let mut prog = with_modules(path, format!("{mods}fn main() {{}}\n"), id)?;
    prog.paths[0] = dir.to_path_buf();
    Ok((prog, true))
}

/// The entry `rel` beside each side's root, `old` and `new`: NEW's must exist; OLD's may not
/// (the entry is new). `rel` is relative, without `..` or control characters, so it names the
/// same place on both sides and nothing outside them.
fn entry(old: &str, new: &str, rel: &str, grants: Option<(String, Vec<u8>)>) -> Result<Entry, i32> {
    use std::path::Component;
    let name = kio_host::escape_line(rel);
    let parts: Vec<Component> = Path::new(rel).components().collect();
    let inside = parts
        .iter()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && parts.iter().any(|c| matches!(c, Component::Normal(_)));
    if !inside || rel.chars().any(char::is_control) {
        return Err(fail(format!(
            "--entry {name}: not a path inside the program's directory\n  hint: give a relative path without `..`, resolved beside each side's root, e.g. `--entry worker.kio`"
        )));
    }
    let beside = |root: &str| Path::new(root).parent().unwrap_or(".".as_ref()).join(rel);
    let (old_path, new_path) = (beside(old), beside(new));
    if std::fs::symlink_metadata(&new_path).is_err() {
        return Err(fail(format!(
            "--entry {name}: {} does not exist\n  hint: the path is relative to the directory of {}",
            kio_host::escape_line(&new_path.display().to_string()),
            kio_host::escape_line(new)
        )));
    }
    let new_path = new_path.display().to_string();
    let new = (new_path.clone(), read_program(&new_path)?);
    // Neither the file nor its directory on OLD's side: no OLD program at all.
    let gone = std::fs::symlink_metadata(&old_path).is_err()
        && old_path
            .parent()
            .is_some_and(|d| !d.as_os_str().is_empty() && !d.is_dir());
    let old_path = old_path.display().to_string();
    let (old, old_absent) = match gone {
        true => (None, true),
        false => {
            let (prog, absent) = read_old(&old_path, &new.1)?;
            (Some((old_path.clone(), prog)), absent)
        }
    };
    Ok(Entry {
        name,
        old,
        old_absent,
        old_path,
        new,
        grants,
        extra: Vec::new(),
        old_grants: Err(()),
        test: None,
    })
}

/// Refuses a tests' grants file that gives a writable `--dir` or a file-backed `--kv` or `--db`:
/// OLD's tests run first and would leave their writes for NEW's.
fn shared_state(flag: &str, t: &str) -> Result<(), i32> {
    let (flags, _) = with_grants(&["--grants", t])?;
    for pair in flags.chunks(2) {
        let Some((name, target)) = pair[1].split_once('=') else {
            continue;
        };
        if ["--dir", "--kv", "--db"].contains(&pair[0].as_str()) && writable_target(&pair[0], target) {
            return Err(fail(format!(
                "{flag} {t}: `{} {name}={target}` would carry OLD's test writes into NEW's\n  hint: grant it `:ro`, use `:memory:` for a store, or leave it out for a fresh one per test",
                pair[0]
            )));
        }
    }
    Ok(())
}

/// Refuses a tests' grants file whose `--dir`, `:ro` or not, holds one of NEW's source files
/// (`sources`: its programs' files and `kio.deps`): a test could read the code under review
/// instead of running it (R1b3). Inside is decided by identity, as H28 decides it, so a symlink
/// to the directory or a symlinked directory on the way to a file counts. A source file with
/// other hard links is refused while any `--dir` is granted: one could be inside it.
fn source_dirs(flag: &str, t: &str, sources: &[&std::path::PathBuf]) -> Result<(), i32> {
    let (flags, _) = with_grants(&["--grants", t])?;
    let at = format!("{flag} {}", kio_host::escape_line(t));
    for pair in flags.chunks(2).filter(|p| p[0] == "--dir") {
        let Some((name, spec)) = pair[1].split_once('=') else {
            continue;
        };
        let grant = kio_host::escape_line(&format!("--dir {name}={spec}"));
        let (target, _) = kio_host::kv::split_spec(spec);
        let Ok(id) = kio_host::path_id(target.as_ref()) else {
            continue;
        };
        for file in sources {
            let shown = kio_host::escape_line(&file.display().to_string());
            if kio_host::within(file, id) {
                return Err(fail(format!(
                    "{at}: `{grant}` holds NEW's source `{shown}`; a test could read the code under review instead of running it\n  hint: grant a directory that holds no program file, e.g. `--dir data=testdata:ro` beside the program"
                )));
            }
            if std::fs::metadata(file).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1) {
                return Err(fail(format!(
                    "{at}: NEW's source `{shown}` has other hard links; one could be inside `{grant}`\n  hint: give the source file one link (copy it), or leave the `--dir` out"
                )));
            }
        }
    }
    Ok(())
}

/// A test grants file's fakes: each `--http name=fake:FILE` as `(name, FILE)`, each FILE read
/// once (its bytes or why not), and the FILEs `kio test`'s rules accept.
type Fakes = (
    Vec<(String, String)>,
    Vec<(String, Result<Vec<u8>, String>)>,
    Vec<String>,
);

/// The fakes of the test grants file `t`, parsed from the `bytes` read and hashed. A grant name
/// that is not an identifier, or a FILE outside NEW's directory (the change does not show it),
/// is refused.
fn test_fakes(flag: &str, t: &str, bytes: &[u8], new: &str) -> Result<Fakes, i32> {
    let at = format!("{flag} {}", kio_host::escape_line(t));
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(fail(format!("{at}: not UTF-8")));
    };
    let flags = grants_flags(text, t, &[])?;
    http_names(&flags).map_err(|e| fail(format!("{at}: {e}")))?;
    let fake = |p: &[String]| match p[1].split_once('=') {
        Some((name, o)) if p[0] == "--http" => Some((name.to_string(), o.strip_prefix("fake:")?.to_string())),
        _ => None,
    };
    let fakes: Vec<(String, String)> = flags.chunks(2).filter_map(fake).collect();
    // As `--grants G` is compared only inside NEW's directory: canonical, so no symlink leads out.
    let dir = Path::new(new).parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(".".as_ref()).canonicalize();
    let (mut files, mut ok) = (Vec::new(), Vec::<String>::new());
    for (name, f) in &fakes {
        if let (Ok(d), Ok(c)) = (&dir, Path::new(f).canonicalize()) {
            if !c.starts_with(d) {
                return Err(fail(format!(
                    "{at}: --http {name}=fake:{}: outside {}'s directory, so the change does not show it\n  hint: keep the fake file beside the program it tests",
                    kio_host::escape_line(f),
                    kio_host::escape_line(new)
                )));
            }
        }
        if !files.iter().any(|(p, _)| p == f) {
            files.push((f.clone(), read_fake(f)));
        }
        if fake_file(name, f, &flags, &files).is_ok() && !ok.contains(f) {
            ok.push(f.clone());
        }
    }
    Ok((fakes, files, ok))
}

/// The requirements file `file` beside the program `program`: its path and text, `None` when it
/// does not exist.
fn read_requirements(program: &str, file: &str) -> Result<(String, Option<String>), i32> {
    let path = Path::new(program).parent().unwrap_or(".".as_ref()).join(file);
    let shown = path.display().to_string();
    match std::fs::metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((shown, None)),
        Ok(m) if m.len() > REQUIREMENTS_MAX => {
            return Err(fail(format!(
                "--requirements {shown}: {} bytes; kio diffs files up to 1 MB\n  hint: name a shorter file that states the requirements",
                m.len()
            )))
        }
        _ => {}
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok((shown, Some(text))),
        Err(e) => Err(fail(format!("--requirements {shown}: cannot read: {e}"))),
    }
}

/// The Requirements section: the unified diff of the two files, as lines and as `--json` gives it.
/// The label is on the first line only, so the diff below it reads as a diff. `file` is the path
/// as given; on neither side, one line says so (R1d5).
fn requirements((file, sides): &Requirements) -> (Vec<Row>, serde_json::Value) {
    let [(old_path, old), (new_path, new)] = sides;
    if old.is_none() && new.is_none() {
        let line = format!("no requirements file ({} on neither side)", kio_host::escape_line(file));
        let v = json!({"old": old_path, "new": new_path, "diff": null, "error": null, "neither": true});
        return (vec![("not checked", line)], v);
    }
    let text = |t: &Option<String>| t.clone().unwrap_or_default();
    let mut lines: Vec<Row> = vec![("not checked", "what the change claims; kio does not check it".into())];
    let diff = match unified(&text(old), &text(new)) {
        Ok(d) if d.is_empty() => vec![],
        Ok(d) => {
            let absent = |t: &Option<String>| if t.is_none() { " (absent)" } else { "" };
            let mut all = vec![
                format!("--- {old_path}{}", absent(old)),
                format!("+++ {new_path}{}", absent(new)),
            ];
            all.extend(d);
            all
        }
        Err(e) => {
            lines.push(("", e.clone()));
            return (
                lines,
                json!({"old": old_path, "new": new_path, "diff": null, "error": e}),
            );
        }
    };
    if diff.is_empty() {
        lines.push(("", "no change".into()));
    }
    lines.extend(diff.iter().map(|l| ("", shown_line(l))));
    (
        lines,
        json!({"old": old_path, "new": new_path, "diff": diff, "error": null}),
    )
}

/// `l` with control characters (but tab) and bidirectional overrides escaped, so a file shown
/// verbatim cannot move the cursor or reorder the page.
fn shown_line(l: &str) -> String {
    let mut o = String::with_capacity(l.len());
    for c in l.chars() {
        match c {
            '\t' => o.push(c),
            c if c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => {
                o.push_str(&format!("\\u{{{:02x}}}", c as u32))
            }
            c => o.push(c),
        }
    }
    o
}

/// The hunks of a unified diff of `old` and `new` by line, 3 lines of context (empty when they
/// are equal), from a longest common subsequence. Err when too many lines differ to compare.
fn unified(old: &str, new: &str) -> Result<Vec<String>, String> {
    const CONTEXT: usize = 3;
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (x, y) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    if x.len().saturating_mul(y.len()) > DIFF_CELLS_MAX {
        return Err(format!(
            "{} and {} changed lines are too many to diff here; compare the files with `diff -u`",
            x.len(),
            y.len()
        ));
    }
    // lcs[i][j]: the longest common subsequence of x[i..] and y[j..].
    let w = y.len() + 1;
    let mut lcs = vec![0u32; (x.len() + 1) * w];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            lcs[i * w + j] = match x[i] == y[j] {
                true => lcs[(i + 1) * w + j + 1] + 1,
                false => lcs[(i + 1) * w + j].max(lcs[i * w + j + 1]),
            };
        }
    }
    // Every line in order: ' ' kept, '-' only in old, '+' only in new.
    let mut ops: Vec<(char, &str)> = a[..pre].iter().map(|l| (' ', *l)).collect();
    let (mut i, mut j) = (0, 0);
    while i < x.len() || j < y.len() {
        if i < x.len() && j < y.len() && x[i] == y[j] {
            ops.push((' ', x[i]));
            (i, j) = (i + 1, j + 1);
        } else if j == y.len() || (i < x.len() && lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
            ops.push(('-', x[i]));
            i += 1;
        } else {
            ops.push(('+', y[j]));
            j += 1;
        }
    }
    ops.extend(a[a.len() - suf..].iter().map(|l| (' ', *l)));
    // Hunks: changes closer than twice the context share one.
    let changes: Vec<usize> = (0..ops.len()).filter(|&k| ops[k].0 != ' ').collect();
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for &k in &changes {
        let (start, end) = (k.saturating_sub(CONTEXT), (k + CONTEXT + 1).min(ops.len()));
        match hunks.last_mut() {
            Some(h) if start <= h.1 => h.1 = end,
            _ => hunks.push((start, end)),
        }
    }
    let mut out = Vec::new();
    for (start, end) in hunks {
        let before = |c: char| ops[..start].iter().filter(|(o, _)| *o != c).count();
        let count = |c: char| ops[start..end].iter().filter(|(o, _)| *o != c).count();
        let range = |c: char| {
            let n = count(c);
            // As `diff -u`: an empty range names the line before it; a count of 1 is left out.
            match n {
                0 => format!("{},0", before(c)),
                1 => format!("{}", before(c) + 1),
                _ => format!("{},{n}", before(c) + 1),
            }
        };
        out.push(format!("@@ -{} +{} @@", range('+'), range('-')));
        out.extend(ops[start..end].iter().map(|(o, l)| format!("{o}{l}")));
    }
    Ok(out)
}

/// A new entry's base `old` in NEW's own directory (`new`'s) is compared with NEW's modules:
/// said, as a line, after `prefix` (F6, #372).
fn shares_dir(old: &str, new: &str, prefix: &str, page: &mut Page) {
    let dir = |p: &str| {
        let d = Path::new(p).parent().filter(|d| !d.as_os_str().is_empty());
        d.unwrap_or(".".as_ref()).canonicalize().ok()
    };
    if dir(old).is_some_and(|d| Some(d) == dir(new)) {
        let base = kio_host::escape_line(old);
        let line = format!("{prefix}new entry: {base} shares NEW's directory; its modules are NEW's own");
        page.authority.push(("not checked", line));
    }
}

/// The Authority section: the root's lines, then each `--entry`'s after its name. Whether the
/// root's two sides check (its tests run).
fn authority(inputs: &Inputs, page: &mut Page) -> bool {
    if inputs.old_absent {
        let line = format!("new entry: {} has no file", kio_host::escape_line(&inputs.old.0));
        page.authority.push(("not checked", line));
        shares_dir(&inputs.old.0, &inputs.new.0, "", page);
    }
    let grants = (inputs.grants.as_ref(), &inputs.extra[..], &inputs.old_grants);
    let (mut value, checks) = entry_authority(
        (&inputs.old.1, inputs.old_absent),
        &inputs.new,
        grants,
        "",
        "--grants",
        page,
    );
    value["new_entry"] = json!(inputs.old_absent);
    let mut entries = Vec::new();
    let none = no_program();
    for e in &inputs.entries {
        let prefix = format!("{}: ", e.name);
        if let (true, Some((o, _))) = (e.old_absent, &e.old) {
            shares_dir(o, &e.new.0, &prefix, page);
        }
        let old = e.old.as_ref().map_or(&none, |o| &o.1);
        let grants = (e.grants.as_ref(), &e.extra[..], &e.old_grants);
        let (mut v, _) = entry_authority((old, e.old_absent), &e.new, grants, &prefix, "--entry-grants", page);
        v["entry"] = json!(e.name);
        v["new_entry"] = json!(e.old_absent);
        entries.push(v);
    }
    value["entries"] = json!(entries);
    page.authority_json = value;
    checks
}

/// What a new entry is diffed against: a `main` that reaches nothing, so all its authority is
/// `+` and every function is changed.
fn no_program() -> Program {
    Program {
        files: vec![("(none)".into(), "fn main() {}\n".into())],
        paths: vec![],
        ids: vec![],
        deps: vec![],
    }
}

/// The hint of a review's program that has neither `main` nor tests (H67).
const NO_MAIN_HINT: &str =
    "add `fn main() { .. }`; or tests: a root with tests and no `main` is a test root, whose tests and mutants run";

/// Whether `prog` is a test root (H67): its root declares no `main` and some file of it has a
/// test. A review runs its tests and mutants; it has no authority.
fn test_root(prog: &Program) -> bool {
    !has_main(prog) && (0..prog.files.len()).any(|i| file_fns(prog, i).any(|f| f.test))
}

/// Whether `prog`'s root declares `main`.
fn has_main(prog: &Program) -> bool {
    file_fns(prog, 0).any(|f| f.name == "main")
}

/// The functions file `i` of `prog` declares, as parsed.
fn file_fns(prog: &Program, i: usize) -> impl Iterator<Item = lang::ast::Fn> {
    let items = lang::parse::parse_all(&prog.files[i].1, i as u32).items;
    items.into_iter().filter_map(|i| match i {
        lang::ast::Item::Fn(f) => Some(f),
        _ => None,
    })
}

/// The error lines of `side`'s program `prog`, which does not check: its diagnostics `diags`.
fn not_checking(side: &str, prog: &Program, diags: Vec<Diag>, prefix: &str, page: &mut Page) -> Vec<serde_json::Value> {
    let shown = kio_host::escape_line(&prog.files[0].0);
    let line = format!("{prefix}the {side} program {shown} does not check");
    page.reasons.push(Reason::new("authority", "check", None, line.clone()));
    page.authority.push(("error", line));
    let (_, out) = captured(true, || print_diags(prog, diags, "check"));
    push_errors(&mut page.authority, &out.errors);
    out.errors
}

/// A test root's Authority (H67): one line saying it has none, or the errors of a side that does
/// not check as its tests are checked. A grants file `grants` (`flag`) is an error: no `main`
/// binds it. Its `--json` value and whether both sides check.
fn test_root_authority(
    old: &Program,
    new: &Program,
    grants: Option<&(String, Vec<u8>)>,
    prefix: &str,
    flag: &str,
    page: &mut Page,
) -> (serde_json::Value, bool) {
    let mut errors = Vec::new();
    for (side, prog) in [("old", old), ("new", new)] {
        if let Err(diags) = kio_host::check_for_tests(&prog.files) {
            errors = not_checking(side, prog, diags, prefix, page);
            break;
        }
    }
    let checks = errors.is_empty();
    if checks {
        let line = format!("{prefix}test root: no `main`, so no authority; its tests and mutants run");
        page.authority.push(("derived", line));
    }
    let mut grant_errors = Vec::new();
    if let Some((g, _)) = grants {
        let (g, shown) = (kio_host::escape_line(g), kio_host::escape_line(&new.files[0].0));
        let message = format!("{flag} {g}: {shown} is a test root, with no `main` to bind");
        let tests = if prefix.is_empty() {
            "--test-grants"
        } else {
            "--entry-test-grants"
        };
        let hint = format!("drop {flag}; its tests take `{tests}`");
        let line = format!("{prefix}{message}");
        page.reasons.push(Reason::new("authority", "bind", None, line.clone()));
        page.authority.push(("error", line));
        page.authority.push(("", format!("  hint: {hint}")));
        grant_errors.push(json!({"message": message, "hint": hint}));
    }
    let value = json!({"grants": [], "funcs": [], "bindings": [], "added": false, "gained": [], "test_root": true, "errors": errors, "grant_errors": grant_errors});
    (value, checks)
}

/// One entry's Authority lines, each text after `prefix`: `kio check NEW --base OLD`'s lines,
/// under each grant line where each gained method is used; with a grants file (`flag`) the
/// errors of binding it to NEW's `main`, labelled `error`, and its change from OLD's (R1a4).
/// Its `--json` value and whether both sides check. `old_absent`: OLD has no file there.
fn entry_authority(
    (old, old_absent): (&Program, bool),
    (new_path, new): &(String, Program),
    (grants, extra, old_grants): GrantsGiven,
    prefix: &str,
    flag: &str,
    page: &mut Page,
) -> (serde_json::Value, bool) {
    // NEW is a test root only when OLD has no `main` either: a change deleting `main` is an error.
    if test_root(new) && (old_absent || !has_main(old)) {
        return test_root_authority(old, new, grants, prefix, flag, page);
    }
    if test_root(new) {
        let shown = kio_host::escape_line(&new.files[0].0);
        let message = format!("the new program {shown} lost its `main`");
        let hint =
            "keep `fn main`; to review only a test suite, give it as `--entry suite.kio` beside a root with `main`";
        let line = format!("{prefix}{message}");
        page.reasons.push(Reason::new("authority", "check", None, line.clone()));
        page.authority.push(("error", line));
        page.authority.push(("", format!("  hint: {hint}")));
        let errors = json!([{"message": message, "hint": hint}]);
        let v = json!({"grants": [], "funcs": [], "added": false, "gained": [], "errors": errors, "grant_errors": []});
        return (v, false);
    }
    // OLD a test root: NEW's `main` is new, all its authority `+`.
    let none = no_program();
    let old = if test_root(old) { &none } else { old };
    let rows = &mut page.authority;
    let mut push = |label, line: &str| rows.push((label, format!("{prefix}{line}")));
    let mut errors = Vec::new();
    let (mut value, checks) = match kio_host::diff_files(&old.files, &new.files) {
        Ok(diff) => {
            // Grant lines are what the host enforces; function lines the checker's attribution.
            let (lines, funcs) = diff.lines(false);
            if lines.is_empty() {
                push("enforced", "no change in authority");
            }
            let gained = gained(old, new);
            for l in &diff.grants {
                push("enforced", l);
                let grant = (l.strip_prefix("+ ").or(l.strip_prefix("~ "))).and_then(|g| g.split_once(": "));
                for (_, m, fs, _, _) in gained.iter().filter(|g| Some(g.0.as_str()) == grant.map(|g| g.0)) {
                    push("reaches", &format!("  {m} in {}", fs.join(", ")));
                }
            }
            // A `main` grant renamed moves every binding it reaches: one line, not one per leaf.
            if let Some(l) = diff.renamed() {
                push("reaches", &l);
            }
            // Exit 3 with no grant added: name the functions whose lines add.
            let names: Vec<&str> = (diff.funcs.iter())
                .filter_map(|l| Some(l.strip_prefix("+ ")?.split_once(": ")?.0))
                .collect();
            let mut reach = None;
            if funcs && diff.added && !diff.grant_added && !names.is_empty() {
                let grants = if diff.grants.is_empty() {
                    "grants unchanged"
                } else {
                    "no grant added"
                };
                let line = format!("{grants}; new functions reach: {}", names.join(", "));
                push("reaches", &line);
                reach = Some(line);
            }
            if funcs {
                diff.funcs.iter().for_each(|l| push("reaches", l));
            }
            // Binding lines (L32): the grants each leaf is bound to, where that changed.
            if let Some(h) = diff.binding_header() {
                push("reaches", &h);
            }
            diff.binding_lines(false).iter().for_each(|l| push("reaches", l));
            if diff.added {
                // The row that says why: the first grant line that adds, else the line naming the
                // functions or the bindings that do.
                let what = (diff.grants.iter().find(|l| diff.grant_added && adds(l)).cloned())
                    .or(reach)
                    .or_else(|| diff.binding_header())
                    .or_else(|| lines.iter().find(|l| !l.is_empty()).cloned())
                    .unwrap_or_else(|| "authority added".into());
                let what = format!("{prefix}{what}");
                let mut r = Reason::new("authority", "added", None, what);
                r.inside = (page.envelope.as_ref()).map(|e| e.added(old, new, grants.map(|(g, b)| (g, b)), extra));
                page.reasons.push(r);
            }
            let gained: Vec<_> = (gained.iter())
                .map(|(g, m, fs, param, used)| json!({"grant": g, "method": m, "functions": fs, "param": param, "use": used}))
                .collect();
            let bindings = kio_host::bindings_json(&diff);
            let v = json!({"grants": diff.grants, "funcs": diff.funcs, "bindings": bindings, "added": diff.added, "gained": gained});
            (v, true)
        }
        Err((is_base, mut diags)) => {
            let (side, prog) = if is_base { ("old", old) } else { ("new", new) };
            for d in diags.iter_mut().filter(|d| d.message == "no `main` function") {
                d.hint = Some(NO_MAIN_HINT.into());
            }
            errors = not_checking(side, prog, diags, prefix, page);
            (json!({"grants": [], "funcs": [], "added": false, "gained": []}), false)
        }
    };
    let mut grant_errors = Vec::new();
    if let Some((g, bytes)) = grants {
        let (_, out) = captured(true, || bind(new_path, g, extra));
        value["command_line"] = json!(extra);
        let (shown_g, shown) = (kio_host::escape_line(g), kio_host::escape_line(new_path));
        // The file's change from OLD's, then whether it binds.
        if let Ok((rel, old_g)) = old_grants {
            let not = match old_g {
                OldGrants::NotCompared(why) => Some(format!("the base's {rel} {why}; not compared")),
                OldGrants::Shared => Some("the base shares this directory; not compared".to_string()),
                _ => None,
            };
            if let Some(line) = &not {
                let row = format!("{prefix}{rel}: {line}");
                page.reasons
                    .push(Reason::new("authority", "grants_not_compared", None, row.clone()));
                page.authority.push(("not checked", row));
                value["grants_file"] = json!({"path": rel, "old": null, "diff": null, "not_compared": line});
            } else {
                let old_g = old_g.file();
                let (lines, v) = grants_diff((g, bytes), old_g.as_ref());
                lines
                    .iter()
                    .for_each(|l| page.authority.push(("enforced", format!("{prefix}{rel}: {l}"))));
                // A line added, a limit removed, or a file OLD had none of widens the run (RV7).
                let widened = match &v {
                    serde_json::Value::String(_) => lines.first(),
                    serde_json::Value::Array(_) => lines.iter().find(|l| widens(l)),
                    _ => None,
                };
                if let Some(l) = widened {
                    let what = format!("{prefix}{rel}: {l}");
                    let mut r = Reason::new("authority", "grants_widened", None, what);
                    r.inside = (page.envelope.as_ref()).map(|e| e.widened(&v, (g, bytes)));
                    page.reasons.push(r);
                }
                // A side that does not parse gives no diff: `not_compared` names it (RV6); it may
                // hide a widening, so it is a reason (RV7).
                let not = v.is_null().then(|| lines[0].clone());
                if let Some(l) = &not {
                    let what = format!("{prefix}{rel}: {l}");
                    page.reasons
                        .push(Reason::new("authority", "grants_not_compared", None, what));
                }
                value["grants_file"] =
                    json!({"path": rel, "old": old_g.as_ref().map(|o| &o.0), "diff": v, "not_compared": not});
            }
        } else {
            let line = format!("{prefix}{shown_g}: outside the program's directory; not compared with the base");
            page.reasons
                .push(Reason::new("authority", "grants_not_compared", None, line.clone()));
            page.authority.push(("not checked", line));
            // `null` (not an object with `not_compared`): a retype is a break (RV6 kept it).
            value["grants_file"] = json!(null);
        }
        if out.errors.is_empty() {
            let items = bound(g, bytes, extra);
            let what = match items.is_empty() {
                true => String::new(),
                false => format!(": {}", items.join(", ")),
            };
            let msg = format!("{prefix}{flag} {shown_g} binds {shown}'s main{what}");
            page.authority.push(("enforced", msg));
            value["bound"] = json!(items);
        } else {
            let msg = format!("{prefix}{flag} {shown_g} does not bind to {shown}'s main:");
            page.reasons.push(Reason::new("authority", "bind", None, msg.clone()));
            page.authority.push(("error", msg));
            push_errors(&mut page.authority, &out.errors);
        }
        grant_errors = out.errors;
    }
    value["errors"] = json!(errors);
    value["grant_errors"] = json!(grant_errors);
    (value, checks)
}

/// Whether grant line `l` adds authority: a new grant, or a `~` line with a gain no note says the
/// base covers (`~ d: Dir (+create -read); create is covered by write` adds nothing).
fn adds(l: &str) -> bool {
    let head = l.split_once("; ").map_or(l, |(h, _)| h);
    let gains = head.matches(" +").count() + head.matches("(+").count();
    l.starts_with("+ ") || (l.starts_with("~ ") && gains > l.matches(" is covered by ").count())
}

/// Per capability method a grant of NEW's `main` gained (on a `+` or `~` line), the functions
/// `main` reaches in NEW that use it (their report line has it) and did not in OLD; `main` only
/// when no other function does. Empty when a side does not check.
fn gained(old: &Program, new: &Program) -> Vec<Gained> {
    let (Ok(o), Ok(n)) = (kio_host::check_program(&old.files), kio_host::check_program(&new.files)) else {
        return vec![];
    };
    let (oa, na) = (lang::authority(&o), lang::authority(&n));
    let reached = |a: &lang::Authority, d: &str| -> BTreeSet<String> {
        let main = a.funcs.get("main").map_or(&[][..], Vec::as_slice);
        main.iter()
            .find(|(e, _)| e == d)
            .map(|(_, ms)| ms.clone())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for g @ (d, _) in &na.main {
        let was = if oa.main.contains(g) {
            reached(&oa, d)
        } else {
            BTreeSet::new()
        };
        for m in reached(&na, d).difference(&was) {
            let before = lang::users(&o, d, &[m]);
            let mut fs: Vec<String> = (lang::users(&n, d, &[m]).into_iter())
                .filter(|f| !before.contains(f))
                .collect();
            if fs.len() > 1 {
                fs.retain(|f| f != "main");
            }
            let (param, used) = (lang::grant_span(&n, d), lang::first_use(&n, d, m, &fs));
            out.push((d.clone(), m.clone(), fs, at_text(new, param), at_text(new, used)));
        }
    }
    out
}

/// A method a grant gained: the grant, the method, the functions that use it, and `--json`'s
/// `{text, file, line, col}` of the parameter and of the first use (RV3), `null` when not found.
type Gained = (String, String, Vec<String>, serde_json::Value, serde_json::Value);

/// `{text, file, line, col}` of `span` in `prog`, the text its first line; `null` for `None`.
fn at_text(prog: &Program, span: Option<lang::Span>) -> serde_json::Value {
    let Some(s) = span else { return json!(null) };
    let file = s.file as usize;
    let Some((_, src)) = prog.files.get(file) else {
        return json!(null);
    };
    let text = src.get(s.start..s.end).unwrap_or_default();
    let (line, col) = lang::line_col(src, s.start);
    json!({"text": text.lines().next().unwrap_or_default().trim_end(), "file": json_path(prog, file), "line": line, "col": col})
}

/// The flags of a grants file that grant a capability; the others set limits or serve.
const GRANT_FLAGS: [&str; 12] = [
    "--dir",
    "--http",
    "--http-methods",
    "--http-header",
    "--kv",
    "--db",
    "--rng",
    "--clock",
    "--log",
    "--hmac",
    "--secret",
    "--value",
];

/// The flags of a grants file whose removal loosens what the operator relies on (RV7): `kio
/// test`'s limits, the stores' and server's sizes, `--audit` (the log stops), `--kio` (the
/// version pin goes) and `--host` (on a non-loopback `--listen` the last one removed turns the
/// `Host` check off). Every flag of `kio run` is a grant, one of these, or neither (a unit test).
fn loosens_when_removed(flag: &str) -> bool {
    let others = ["--kv-mb", "--db-mb", "--body-mb", "--audit", "--kio", "--host"];
    LIMIT_FLAGS.contains(&flag) || others.contains(&flag)
}

/// Whether line `l` of `grants_diff` widens the run (RV7): any line added, or a removed line
/// that `loosens_when_removed` (`- --calls 100`); a grant removed narrows.
fn widens(l: &str) -> bool {
    let removed = l.strip_prefix("- ").and_then(|f| f.split(' ').next());
    l.starts_with("+ ") || removed.is_some_and(loosens_when_removed)
}

/// The flag-level change from OLD's grants file `old` (`None`: there is none) to `new`, each a
/// path and the bytes read once: lines (`+ --dir x=y`, `- ..`, `unchanged`, `new file`) and
/// `--json`'s value. A file that does not parse is named; its binding error is above (NEW) or it
/// is the base's (OLD).
fn grants_diff(new: (&String, &Vec<u8>), old: Option<&(String, Vec<u8>)>) -> (Vec<String>, serde_json::Value) {
    let old = old.map(|(g, b)| (g, b));
    let Some(old) = old else {
        // The binds line shows the grants; what else the file sets (limits, `--audit`, `--listen`)
        // shows here (R1d7).
        let mut lines = vec!["new file".to_string()];
        let other = |f: &String| !GRANT_FLAGS.iter().any(|g| f.split(' ').next() == Some(g));
        lines.extend(
            pairs(new)
                .unwrap_or_default()
                .iter()
                .filter(|f| other(f))
                .map(|f| format!("+ {f}")),
        );
        return (
            lines.iter().map(|l| kio_host::escape_line(l)).collect(),
            json!("new file"),
        );
    };
    let (Some(n), Some(mut o)) = (pairs(new), pairs(old)) else {
        let line = "a side's file does not parse; not compared";
        return (vec![line.into()], json!(null));
    };
    let mut lines = Vec::new();
    for f in n {
        match o.iter().position(|x| *x == f) {
            Some(i) => _ = o.remove(i),
            None => lines.push(format!("+ {f}")),
        }
    }
    lines.extend(o.iter().map(|f| format!("- {f}")));
    let v = json!(lines);
    if lines.is_empty() {
        lines.push("unchanged".into());
    }
    (lines.iter().map(|l| kio_host::escape_line(l)).collect(), v)
}

/// The flags of grants file `g`, read once as `bytes`, each `--flag value`; `None` when it does
/// not parse.
fn pairs((g, bytes): (&String, &Vec<u8>)) -> Option<Vec<String>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (flags, _) = captured(true, || grants_flags(text, g, &[]));
    Some(flags.ok()?.chunks(2).map(|p| p.join(" ")).collect())
}

/// What the grants file `g`, read once as `bytes`, binds, for a file that bound (R1a5): one item
/// a grant in file order, `name=value` as written (a secret's value is its source, `env:VAR` or
/// `file:PATH`: binding refuses any other form), an `Http` grant's `--http-methods` and
/// `--http-header`s after it in parentheses, and `--listen`, `--host` and `--ws-origin` (who may
/// reach the program). Limits and `--audit` are left out (#290). Each part ASCII, every other
/// character and `\` escaped, and quoted when it holds a character that separates parts here.
/// Then each grant of `extra` (the flags after `--grants`, R1d4), marked `(command line)`.
fn bound(g: &str, bytes: &[u8], extra: &[String]) -> Vec<String> {
    let text = std::str::from_utf8(bytes).unwrap_or_default();
    let Ok(mut flags) = captured(true, || grants_flags(text, g, extra)).0 else {
        return vec![];
    };
    let in_file = flags.len() / 2;
    flags.extend(extra.iter().cloned());
    let shown = ascii;
    let pairs: Vec<(&str, &str)> = flags.chunks(2).map(|p| (p[0].as_str(), p[1].as_str())).collect();
    let mut items = Vec::new();
    for (i, &(flag, spec)) in pairs.iter().enumerate() {
        let given = if i < in_file { "" } else { " (command line)" };
        let item = match flag {
            "--dir" | "--kv" | "--db" | "--rng" | "--clock" | "--log" | "--hmac" | "--secret" | "--value" => {
                shown(spec)
            }
            "--listen" | "--host" | "--ws-origin" => format!("{flag} {}", shown(spec)),
            "--http" => {
                let name = spec.split_once('=').map_or(spec, |(n, _)| n);
                let extras: Vec<String> = (pairs.iter().enumerate())
                    .filter(|(_, (f, _))| *f == "--http-methods" || *f == "--http-header")
                    .filter_map(|(j, (_, s))| Some((j, s.split_once('=').filter(|(n, _)| *n == name)?.1)))
                    .map(|(j, v)| {
                        format!(
                            "{}{}",
                            shown(v),
                            if j < in_file || i >= in_file {
                                ""
                            } else {
                                " (command line)"
                            }
                        )
                    })
                    .collect();
                match extras.is_empty() {
                    true => shown(spec),
                    false => format!("{} ({})", shown(spec), extras.join("; ")),
                }
            }
            _ => continue,
        };
        items.push(item + given);
    }
    items
}

/// `s` as the page shows a part of a grant: ASCII only, `\` doubled, so no character can pass for
/// another (`о` for `o`, `，` for `,`), and quoted when it holds a character that separates parts.
fn ascii(s: &str) -> String {
    let s = ascii_chars(s);
    match s.contains([',', ';', '(', ')', '"', ' ']) {
        true => format!("\"{}\"", s.replace('"', "\\\"")),
        false => s,
    }
}

/// `s` ASCII only, `\` doubled and every other character escaped: `ascii` without the quotes.
fn ascii_chars(s: &str) -> String {
    (s.chars())
        .map(|c| match c {
            '\\' => "\\\\".to_string(),
            ' '..='~' => c.to_string(),
            c => format!("\\u{{{:02x}}}", c as u32),
        })
        .collect()
}

/// `kio check path --grants g`'s binding, its errors in `--json`'s object; dry, so a server's
/// grants bind here too. `extra`: grant flags given after the file, as `kio run` takes them.
fn bind(path: &str, g: &str, extra: &[String]) -> i32 {
    let given: Vec<&str> = ["--grants", g]
        .into_iter()
        .chain(extra.iter().map(String::as_str))
        .collect();
    let (flags, grants) = match with_grants(&given) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    match read_program(path) {
        Ok(prog) => run_program(&prog, &flags, &grants, true, None, None, false),
        Err(code) => code,
    }
}

/// Each error's lines, indented and unlabelled, after the line that introduces them.
fn push_errors(rows: &mut Vec<Row>, errors: &[serde_json::Value]) {
    for e in errors {
        rows.extend(error_lines(e).into_iter().map(|l| ("", format!("  {l}"))));
    }
}

/// The grants line of the Tests section when there is no `--test-grants`.
const DEFAULT_TEST_GRANTS: &str = "defaults (temporary Dir, :memory: stores, fixed clock)";

/// The tests a review runs (R1d3): the root's under T, then each entry's under its
/// `--entry-test-grants`, else T.
struct Suite<'a> {
    /// `None` for the root, else the entry's name: its tests are `NAME: test` on the page.
    entry: Option<&'a str>,
    test: &'a TestGrants,
    /// The program on each side: OLD's (`None`: there is none) and NEW's.
    old: Option<&'a (String, Program)>,
    new: &'a (String, Program),
}

impl Suite<'_> {
    /// What the page puts before each of its tests' names.
    fn prefix(&self) -> String {
        self.entry.map_or(String::new(), |e| format!("{e}: "))
    }
}

/// The root's suite, then each entry's.
fn suites(inputs: &Inputs) -> Vec<Suite<'_>> {
    let mut out = vec![Suite {
        entry: None,
        test: &inputs.test,
        old: Some(&inputs.old),
        new: &inputs.new,
    }];
    for e in &inputs.entries {
        out.push(Suite {
            entry: Some(&e.name),
            test: e.test.as_ref().unwrap_or(&inputs.test),
            old: e.old.as_ref(),
            new: &e.new,
        });
    }
    out
}

/// Per suite on one side (`progs`, `None` without a program), the tests it leaves to an earlier
/// suite whose tests set up there (`up`): a shared module's run once, as the earliest such
/// program's. One whose tests do not set up leaves its shared tests to the next (F4).
fn skips(progs: &[Option<&Program>], up: &[bool]) -> Vec<Vec<String>> {
    (0..progs.len())
        .map(|k| {
            let Some(p) = progs[k] else { return Vec::new() };
            (0..k)
                .filter(|&j| up[j])
                .filter_map(|j| progs[j])
                .flat_map(|q| shared_tests(q, p))
                .collect()
        })
        .collect()
}

/// Each `--http-record G=D` of tests' grants `t` (as `G=D`) that no test of `prog` can take
/// (none takes `G: Http` and `D: Dir`): a record serves only a test that reads the Dir, so
/// OLD's tests run without one only NEW's tests take (F1, #372).
fn unused_records(t: &TestGrants, prog: &Program) -> Vec<String> {
    let (Ok(p), Some((file, _))) = (kio_host::check_for_tests(&prog.files), &t.file) else {
        return Vec::new();
    };
    let (flags, _) = captured(true, || with_grants(&["--grants", file]));
    let Ok((flags, _)) = flags else { return Vec::new() };
    let tests = p.tests();
    let takes = |t: &lang::TestFn, n: &str, ty: &str| t.params.iter().any(|(m, k)| m == n && k == ty);
    (flags.chunks(2))
        .filter(|p| p[0] == "--http-record")
        .filter_map(|p| p.get(1))
        .filter(|v| {
            v.split_once('=')
                .is_some_and(|(g, d)| !tests.iter().any(|t| takes(t, g, "Http") && takes(t, d, "Dir")))
        })
        .cloned()
        .collect()
}

/// The tests of `p` that `q` has too, with the same tokens in every function they may run and
/// every constant and type those use: a shared module's, run once, as `q`'s.
fn shared_tests(q: &Program, p: &Program) -> Vec<String> {
    let none = no_program();
    let (cq, cp) = (Changes::of(&none, q), Changes::of(&none, p));
    let (Some(tq), Some(tp)) = (&cq.new, &cp.new) else {
        return vec![];
    };
    let theirs: BTreeSet<String> = tq.tests().into_iter().map(|t| t.name).collect();
    (tp.tests().into_iter().map(|t| t.name))
        .filter(|n| theirs.contains(n) && same_as_root(&cq, &cp, n))
        .collect()
}

/// A test as the page names it (`FILE: name` for an entry's), its name in its program, its
/// suite and its result.
struct Shown<'a> {
    name: String,
    bare: String,
    suite: usize,
    r: &'a TestResult,
}

/// Whether `s` failed.
fn failed(s: &Shown) -> bool {
    s.r.error.is_some()
}

/// One suite's tests on one side: `None` without a program there, else the results or why they
/// did not run.
type Run<'a> = Option<Result<&'a [TestResult], &'a Vec<serde_json::Value>>>;

/// Each test of `runs` (one side's, per suite) as the page names it, of the suites whose NEW
/// tests ran (`new_runs`): a suite that did not run has none to compare.
fn shown<'a>(runs: &[Run<'a>], new_runs: &[Run], suites: &[Suite]) -> Vec<Shown<'a>> {
    let mut out = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        if let (Some(Ok(rs)), Some(Ok(_))) = (r, &new_runs[i]) {
            let prefix = suites[i].prefix();
            out.extend(rs.iter().map(|r| Shown {
                name: format!("{prefix}{}", r.name),
                bare: r.name.clone(),
                suite: i,
                r,
            }));
        }
    }
    out
}

/// The Tests grants line of `t`: the file (or the defaults), each fake it answers from and each
/// contended store.
fn grants_line(t: &TestGrants) -> String {
    let answered: Vec<String> = (t.fakes.iter())
        .map(|(n, f)| format!("{} answered from {}", ascii(n), ascii(f)))
        .chain((t.contended.iter()).map(|(n, k)| format!("{} contended: {k} swaps lose", ascii(n))))
        .collect();
    match answered.is_empty() {
        true => format!("grants: {}", t.shown()),
        false => format!("grants: {} ({})", t.shown(), answered.join(", ")),
    }
}

/// The Tests section and the Resources section from the same runs: `--json`'s value, and the
/// reasons (H88) a test removed or testing less, a mutant of the mutations file survived (3);
/// NEW's tests do not run, a NEW test failed, the mutants did not all run or a written one could
/// not (1). Each suite's tests run with its tests' grants file only, else the defaults: never
/// `main`'s grants. OLD's tests that do not run are `not checked`, as OLD's failures are (R1d2).
fn tests(inputs: &Inputs, page: &mut Page) -> serde_json::Value {
    let suites = suites(inputs);
    // A secret a tests' grants file names that cannot be read fails every test granted it, on
    // both sides: one error.
    for (prefix, t) in test_grants(inputs) {
        let Some(e) = unreadable_secret(&t.flags()) else {
            continue;
        };
        let flag = if prefix.is_empty() {
            "--test-grants"
        } else {
            "--entry-test-grants"
        };
        let line = format!("{prefix}{flag} {} cannot be applied; no test ran:", t.shown());
        page.reasons.push(Reason::new("tests", "failed", None, line.clone()));
        page.tests.push(("error", line));
        page.tests.extend(
            e.lines()
                .map(|l| ("", format!("  {}", kio_host::escape_line(l.trim_start())))),
        );
        resources(&[], &[], &[], &[], page);
        return json!({"grants": t.shown(), "fakes": fakes_json(t), "setup_error": e, "mutants": null});
    }
    for (prefix, t) in test_grants(inputs) {
        page.tests.push(("tested", format!("{prefix}{}", grants_line(t))));
    }
    let seed = inputs.seed.to_string();
    let set_up = |s: &Suite, (path, prog): &(String, Program), unrecorded: &[String]| {
        let flags: Vec<&str> = s.test.flags().into_iter().chain(["--seed", &seed]).collect();
        let (t, out) = captured(true, || {
            test_setup_of(path, Some(prog.clone()), &flags, &s.test.fake_files, unrecorded)
        });
        t.map_err(|_| out.errors)
    };
    // Each side's suites set up, then each told the shared tests an earlier one that set up
    // runs (`skips`).
    let with_skips = |sets: &mut [Option<Result<Tests, Vec<serde_json::Value>>>], progs: &[Option<&Program>]| {
        let up: Vec<bool> = sets.iter().map(|t| matches!(t, Some(Ok(_)))).collect();
        for (t, skip) in sets.iter_mut().zip(skips(progs, &up)) {
            if let Some(Ok(t)) = t {
                t.skip = skip;
            }
        }
    };
    // Threads for the runs (`jobs`, T7), at most that many runs at once on both sides together.
    let mut new_sets: Vec<_> = (suites.iter()).map(|s| Some(set_up(s, s.new, &[]))).collect();
    let new_progs: Vec<Option<&Program>> = suites.iter().map(|s| Some(&s.new.1)).collect();
    with_skips(&mut new_sets, &new_progs);
    let new_sets: Vec<Result<Tests, _>> = new_sets.into_iter().flatten().collect();
    let opens = |p: &Program| {
        let pairs: Vec<(&str, &str)> = p.files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
        lang::check_files_for_tests(&pairs, &lang::CapTable::v0()).is_ok_and(|p| opens_db(&p))
    };
    let db = suites.iter().filter_map(|s| s.old).any(|o| opens(&o.1))
        || new_sets.iter().any(|t| t.as_ref().is_ok_and(|t| opens_db(&t.program)));
    let n = (new_sets.iter())
        .map(|t| t.as_ref().map_or(1, |t| jobs(&t.flags, db)))
        .min()
        .unwrap_or(1);
    RUN_LIMIT.store(n, std::sync::atomic::Ordering::Relaxed);
    // One engine for every suite of both sides, per stack: a function one run compiled is not
    // compiled again for another suite or side.
    let engines: std::sync::Mutex<Vec<kio_host::Shared>> = Default::default();
    let threaded = |mut t: Tests| -> Result<Tests, Vec<serde_json::Value>> {
        threads(&mut t, n).map_err(|e| {
            vec![json!({"kind": "internal", "message": format!("{e:#}"), "hint": null, "file": null, "line": null, "col": null})]
        })?;
        let mut engines = engines.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match engines.iter().find(|e| e.stack() == t.engine.stack()) {
            Some(e) => t.setup.engine = e.clone(),
            None => engines.push(t.engine.clone()),
        }
        Ok(t)
    };
    // OLD's tests set up under T; when they do not, again without the records no OLD test can
    // take (`unused_records`), each dropped line kept for the page.
    let old_progs: Vec<Option<&Program>> = suites.iter().map(|s| s.old.map(|o| &o.1)).collect();
    type OldSide = (
        Vec<Option<Result<Vec<TestResult>, Vec<serde_json::Value>>>>,
        Vec<Vec<String>>,
    );
    let old_side = || -> OldSide {
        let mut dropped = vec![Vec::new(); suites.len()];
        let mut sets: Vec<_> = (suites.iter().enumerate())
            .map(|(i, s)| {
                let o = s.old?;
                let first = set_up(s, o, &[]);
                let gone = match first.is_ok() {
                    true => Vec::new(),
                    false => unused_records(s.test, &o.1),
                };
                if gone.is_empty() {
                    return Some(first);
                }
                // A retry that does not set up either keeps the first error.
                match set_up(s, o, &gone) {
                    Ok(again) => {
                        dropped[i] = gone.iter().map(|g| format!("--http-record {g}")).collect();
                        Some(Ok(again))
                    }
                    _ => Some(first),
                }
            })
            .collect();
        with_skips(&mut sets, &old_progs);
        let runs = (sets.into_iter())
            .map(|t| t.map(|t| t.and_then(threaded).map(|t| run_tests(&t))))
            .collect();
        (runs, dropped)
    };
    let new_sets: Vec<_> = new_sets.into_iter().map(|t| t.and_then(threaded)).collect();
    let run_new = |sets: Vec<Result<Tests, _>>| -> Vec<Result<(Vec<TestResult>, Tests), _>> {
        sets.into_iter().map(|t| t.map(|t| (run_tests(&t), t))).collect()
    };
    // Both sides' tests at once when no test can see another's effects; OLD's set up on a
    // thread of its own, as a checked program stays on its thread.
    let ((old, dropped), new) = match n > 1 {
        true => std::thread::scope(|s| {
            let thread = std::thread::Builder::new().stack_size(kio_host::RUN_STACK);
            let old = thread.spawn_scoped(s, old_side).expect("cannot start a thread");
            let new = run_new(new_sets);
            (old.join().unwrap_or_else(|p| std::panic::resume_unwind(p)), new)
        }),
        false => {
            let old = old_side();
            (old, run_new(new_sets))
        }
    };
    let old_runs: Vec<Run> = (old.iter())
        .map(|r| r.as_ref().map(|r| r.as_ref().map(Vec::as_slice)))
        .collect();
    let new_runs: Vec<Run> = (new.iter())
        .map(|r| Some(r.as_ref().map(|(r, _)| r.as_slice())))
        .collect();
    let mut sides = json!({});
    for (name, runs) in [("old", &old_runs), ("new", &new_runs)] {
        let results: Vec<&TestResult> = (runs.iter().flatten().flatten()).flat_map(|r| r.iter()).collect();
        let failed = results.iter().filter(|r| r.error.is_some()).count();
        // A side that predates tests has none: 0 tests, not a failure.
        if results.is_empty() && runs.iter().flatten().any(|r| r.is_ok()) {
            page.tests.push(("tested", format!("{name}: 0 tests")));
        } else if !results.is_empty() {
            let mut line = format!("{name}: {} passed, {failed} failed", results.len() - failed);
            // OLD's failures back nothing; NEW's are the `error` lines below.
            let label = match (name, failed) {
                ("old", 1..) => {
                    line += "; the base fails its own tests";
                    "not checked"
                }
                _ => "tested",
            };
            page.tests.push((label, line));
        }
        let mut errors = Vec::new();
        for (i, r) in runs.iter().enumerate() {
            let Some(Err(e)) = r else { continue };
            // OLD's tests not running backs nothing either.
            let label = if name == "old" { "not checked" } else { "error" };
            let prefix = suites[i].prefix();
            let line = format!("{name}: {prefix}the tests do not run:");
            if name == "new" {
                page.reasons.push(Reason::new("tests", "failed", None, line.clone()));
            }
            page.tests.push((label, line));
            push_errors(&mut page.tests, e);
            errors.extend(e.iter().cloned());
        }
        sides[name] = json!({"passed": results.len() - failed, "failed": failed, "errors": errors});
    }
    for (i, d) in dropped.iter().enumerate().filter(|(_, d)| !d.is_empty()) {
        let line = format!(
            "old: {}tests run without {} (no old test takes its Dir)",
            suites[i].prefix(),
            d.join(", ")
        );
        page.tests.push(("tested", line));
    }
    let none = no_program();
    let changes: Vec<Changes> = (suites.iter())
        .map(|s| Changes::of(s.old.map_or(&none, |o| &o.1), &s.new.1))
        .collect();
    // Compared per suite, only where NEW's tests ran: a suite that did not run has none to
    // compare. Where OLD's did not (only an entry's OLD that does not check, after the retry
    // above), every NEW test of that suite is added.
    let (mut old_r, new_r) = (
        shown(&old_runs, &new_runs, &suites),
        shown(&new_runs, &new_runs, &suites),
    );
    let old_down: Vec<usize> = (0..suites.len())
        .filter(|&i| matches!(old_runs[i], Some(Err(_))))
        .collect();
    let find = |rs: &[Shown], name: &str| rs.iter().position(|r| r.name == name);
    // A module's test that runs in another suite on the other side (another program loads its
    // module first there) is the same test when its text is: matched by its name in its
    // program (F3).
    let mut old_texts: BTreeMap<usize, BTreeMap<String, String>> = BTreeMap::new();
    for o in 0..old_r.len() {
        let (bare, at) = (old_r[o].bare.clone(), old_r[o].suite);
        if !bare.contains("::") || find(&new_r, &old_r[o].name).is_some() {
            continue;
        }
        let texts =
            (old_texts.entry(at)).or_insert_with(|| suites[at].old.map_or_else(BTreeMap::new, |p| fn_texts(&p.1)));
        let same = |n: &&Shown| {
            n.bare == bare
                && n.suite != at
                && find(&old_r, &n.name).is_none()
                && texts
                    .get(&bare)
                    .is_some_and(|t| changes[n.suite].texts.get(&bare) == Some(t))
        };
        if let Some(n) = new_r.iter().find(same) {
            old_r[o].name = n.name.clone();
        }
    }
    let added: Vec<&Shown> = new_r.iter().filter(|n| find(&old_r, &n.name).is_none()).collect();
    let removed: Vec<&str> = (old_r.iter().map(|r| r.name.as_str()))
        .filter(|n| find(&new_r, n).is_none())
        .collect();
    // An added test that fails is an `error`, not evidence.
    for a in &added {
        let label = if failed(a) { "error" } else { "tested" };
        let why = match old_down.contains(&a.suite) {
            true => " (old's tests do not run)",
            false => "",
        };
        page.tests.push((label, format!("added: {}{why}", a.name)));
    }
    for n in &removed {
        let line = format!("removed: {n}");
        page.reasons.push(Reason::new("tests", "removed", None, line.clone()));
        page.tests.push(("not checked", line));
    }
    // A test on both sides that changed, or reaches a function that did, tests something else
    // now: read it like an added one. One matched in another suite is compared with that
    // suite's OLD program.
    let mut changed: Vec<&str> = Vec::new();
    let mut changed_detail = Vec::new();
    for (n, o) in new_r.iter().filter_map(|n| Some((n, &old_r[find(&old_r, &n.name)?]))) {
        let mut fs = match (o.suite == n.suite, suites[o.suite].old) {
            (false, Some(op)) => Changes::of(&op.1, &suites[n.suite].new.1).reached_with_items(&[&n.bare]),
            _ => changes[n.suite].reached_with_items(&[&n.bare]),
        };
        if fs.is_empty() {
            continue;
        }
        changed.push(&n.name);
        let own = fs.contains(&n.bare);
        fs.retain(|f| *f != n.bare);
        let prefix = suites[n.suite].prefix();
        let reaches: Vec<String> = fs.iter().map(|f| format!("{prefix}{f}")).collect();
        changed_detail.push(json!({"name": n.name, "own": own, "reaches": reaches}));
        let mut why = Vec::new();
        if own {
            why.push("its body changed".to_string());
        }
        if !fs.is_empty() {
            why.push(format!("reaches changed {}", fs.join(", ")));
        }
        let line = format!("changed test: {} ({})", n.name, why.join("; "));
        page.tests.push(("not checked", line));
    }
    // A changed function no test reaches ran in no test: per program, one line naming them.
    let (unreached, reached) = unreached_changed(&suites, &changes);
    for (entry, fs) in &unreached {
        let prefix = entry.map_or(String::new(), |e| format!("{e}: "));
        let line = format!("changed, reached by no test: {prefix}{}", fs.join(", "));
        page.tests.push(("not checked", line));
    }
    let rows = |per: &PerProgram| -> Vec<serde_json::Value> {
        (per.iter())
            .flat_map(|(e, fs)| {
                let prefix = e.map_or(String::new(), |e| format!("{e}: "));
                fs.iter()
                    .map(move |f| json!({"entry": e, "function": format!("{prefix}{f}")}))
            })
            .collect()
    };
    let (unreached, reached) = (rows(&unreached), rows(&reached));
    // A property that ran fewer cases than in OLD, or became an example test, tests less. One
    // that failed stopped at the failing case: its count says nothing.
    let mut fewer = Vec::new();
    for o in &old_r {
        let (Some(n), Some(op)) = (find(&new_r, &o.name).map(|i| &new_r[i]), &o.r.prop) else {
            continue;
        };
        let (or, nr) = (o.r, n.r);
        if or.error.is_some() || nr.error.is_some() {
            continue;
        }
        let line = match &nr.prop {
            Some(np) if np.compiled < op.compiled => {
                format!(
                    "removed: {} ({}, {} in old)",
                    o.name,
                    count(np.compiled, "case", "cases"),
                    op.compiled
                )
            }
            Some(_) => continue,
            None => format!(
                "removed: {} (now an example test; {} in old)",
                o.name,
                count(op.compiled, "case", "cases")
            ),
        };
        page.reasons.push(Reason::new("tests", "removed", None, line.clone()));
        page.tests.push(("not checked", line));
        let cases = nr.prop.as_ref().map_or(1, |p| p.compiled);
        fewer.push(json!({"name": o.name, "cases": cases, "old_cases": op.compiled, "property": nr.prop.is_some()}));
    }
    let mut properties = Vec::new();
    for r in &new_r {
        if let Some(p) = &r.r.prop {
            // A failed property's cases are its FAIL line below, not evidence; one that
            // discarded most of its inputs is weak evidence (H73).
            let label = match () {
                _ if failed(r) => "error",
                _ if p.weak() => "not checked",
                _ => "tested",
            };
            page.tests.push((label, format!("{}: {}", r.name, p.summary())));
            properties.push(
                json!({"name": r.name, "cases": p.compiled, "seed": p.seed, "discarded": p.discarded,
                "weak": p.weak()}),
            );
        }
    }
    // What each NEW test's body states (H72), read from its source: `asserts` are its call
    // sites, not the asserts run (`detail_asserts`).
    let lit = |l: &lang::test_detail::Lit| match l {
        lang::test_detail::Lit::Int(n) => json!(n),
        lang::test_detail::Lit::Str(s) => json!(s),
    };
    let detail: Vec<_> = (new_r.iter())
        .filter_map(|r| {
            let Ok((_, t)) = &new[r.suite] else { return None };
            let d = lang::test_detail::detail(&t.program, &r.bare)?;
            let asserts: Vec<_> = (d.asserts.iter())
                .map(|a| json!({"call": a.call, "expected": a.expected.as_ref().map(lit)}))
                .collect();
            let literals: Vec<_> = d.literals.iter().map(lit).collect();
            Some(json!({"name": r.name, "literals": literals, "asserts": asserts}))
        })
        .collect();
    let mut failures = Vec::new();
    for (i, run) in new.iter().enumerate() {
        let Ok((results, t)) = run else { continue };
        let prefix = suites[i].prefix();
        for r in results.iter().filter(|r| r.error.is_some()) {
            // The FAIL line is labelled; the lines under it share its label.
            let mut lines = result_lines(t, r);
            if let Some(rest) = lines[0].strip_prefix("FAIL ") {
                lines[0] = format!("FAIL {prefix}{rest}");
            }
            let mut reason = Reason::new("tests", "failed", None, lines[0].clone());
            // The verdict line's words (RV8a): `test small fails (4 cases compiled; seed 1)`.
            if let Some(rest) = lines[0].strip_prefix("FAIL ") {
                let plain = match rest.split_once("  ") {
                    Some((name, more)) => format!("test {name} fails {more}"),
                    None => format!("test {rest} fails"),
                };
                reason = reason.plain(plain);
            }
            page.reasons.push(reason);
            page.tests.extend(
                lines
                    .into_iter()
                    .enumerate()
                    .map(|(i, l)| (if i == 0 { "error" } else { "" }, l)),
            );
            let mut row = result_json(r);
            row["name"] = json!(format!("{prefix}{}", r.name));
            failures.push(row);
        }
    }
    // Named as compared: a test paired with another suite's by that suite's name (F3).
    let mut old_failed = Vec::new();
    for (i, r) in old_runs.iter().enumerate() {
        let Some(Ok(rs)) = r else { continue };
        let name = |b: &str| match old_r.iter().find(|o| o.suite == i && o.bare == b) {
            Some(o) => o.name.clone(),
            None => format!("{}{b}", suites[i].prefix()),
        };
        old_failed.extend((rs.iter().filter(|r| r.error.is_some())).map(|r| name(&r.name)));
    }
    page.tests.extend(
        old_failed
            .iter()
            .map(|n| ("not checked", format!("failed in old: {n}"))),
    );
    // Mutants of NEW only, once the root's tests ran (R1b1, R1b2), with each entry's that ran.
    let runs: Vec<mutants::SuiteRun> = (new.iter().enumerate())
        .filter_map(|(i, r)| {
            let (results, tests) = r.as_ref().ok()?;
            Some(mutants::SuiteRun {
                suite: i,
                tests,
                results,
            })
        })
        .collect();
    // The proofs first: a survivor of a proved or refuted clause is not listed.
    let mut c = contracts::section(&suites, &changes, &new, inputs.solver.as_ref(), inputs.verbose);
    let settled = contracts::settled(&c.value);
    let mutants = match runs.first() {
        Some(r) if r.suite == 0 => mutants::run(
            inputs,
            &suites,
            &changes,
            &runs,
            &settled,
            &mut page.tests,
            &mut page.reasons,
        ),
        _ => json!(null),
    };
    contracts::mutants(&mut c, &mutants, &settled);
    (page.contracts, page.contracts_json, page.solver) = (c.rows, c.value, c.solver);
    page.proof_counts = c.counts;
    page.reasons.extend(c.reasons);
    let down: Vec<String> = (old_down.iter()).map(|&i| suites[i].prefix()).collect();
    resources(&old_r, &new_r, &changed, &down, page);
    // H90: what proving the survivors cost.
    if let Some(p) = mutants.get("proofs") {
        let n = |k: &str| p[k].as_u64().unwrap_or_default();
        let s = if n("proved") == 1 { "" } else { "s" };
        page.resources.push(format!(
            "mutant proofs: {} survivor{s} of contracted functions ({} killed, {} hold, {} unknown): rlimit {} in all, largest {}; {:.1} s",
            n("proved"),
            n("killed"),
            n("holds"),
            n("unknown"),
            n("rlimit"),
            n("largest_rlimit"),
            n("ms") as f64 / 1000.0
        ));
    }
    let added: Vec<&str> = added.iter().map(|a| a.name.as_str()).collect();
    json!({
        "grants": inputs.test.file.as_ref().map(|(t, _)| t), "fakes": fakes_json(&inputs.test),
        "old": sides["old"], "new": sides["new"], "added": added, "removed": removed, "changed": changed,
        "changed_detail": changed_detail, "unreached_changed": unreached, "reached_changed": reached, "fewer_cases": fewer, "properties": properties, "failures": failures, "old_failed": old_failed,
        "detail": detail, "detail_asserts": "call_sites", "setup_error": null, "mutants": mutants,
    })
}

/// Each function's, constant's and type's tokens by key (tests included), as text: whitespace
/// and comments aside, string literals exact. None if `prog` does not check.
fn fn_texts(prog: &Program) -> BTreeMap<String, String> {
    texts(prog).0
}

/// `fn_texts`, and each function's, constant's and type's source text by key. A function and a
/// type may share a key (`fn Rec` and `struct Rec`, R14): its tokens are both's, functions
/// first, so a change to either changes the key; its source is the function's.
fn texts(prog: &Program) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let (mut tokens, mut sources) = (BTreeMap::<String, String>::new(), BTreeMap::new());
    let Ok(p) = kio_host::check_for_tests(&prog.files) else {
        return (tokens, sources);
    };
    let fns = p.fn_spans();
    for (k, s) in fns.iter().chain(&p.item_spans()) {
        let Some(text) = prog.files.get(s.file as usize).and_then(|f| f.1.get(s.start..s.end)) else {
            continue;
        };
        // Token text is a `Debug` list, one line, so the join is unambiguous.
        let t = tokens.entry(k.clone()).or_default();
        if !t.is_empty() {
            t.push('\n');
        }
        t.push_str(&token_text(text));
        sources.entry(k.clone()).or_insert_with(|| text.to_string());
    }
    (tokens, sources)
}

/// `text`'s tokens as text: whitespace and comments aside, string literals exact; `text` itself
/// when it does not lex.
fn token_text(text: &str) -> String {
    match lang::lex::lex(text) {
        Ok(ts) => format!("{:?}", ts.into_iter().map(|t| t.kind).collect::<Vec<_>>()),
        Err(_) => text.to_string(),
    }
}

/// NEW's functions against OLD's: NEW checked, and the functions whose tokens are not OLD's (a
/// new function counts).
struct Changes {
    new: Option<lang::Program>,
    changed: BTreeSet<String>,
    /// NEW's `fn_texts`.
    texts: BTreeMap<String, String>,
    /// OLD's functions', constants' and types' source text by key.
    old: BTreeMap<String, String>,
}

/// `changed[]` (RV3): per program of the review (the root's, then each `--entry`'s), each NEW
/// function, tests aside, whose tokens are not OLD's, with where it starts and whether its body
/// (its text without its `requires` and `ensures`) or its contract (those and its loop
/// invariants) changed: an edited invariant changes both. A new function's body changed, and its
/// contract when it has one.
fn changed_functions(suites: &[Suite]) -> serde_json::Value {
    let none = no_program();
    let mut out = Vec::new();
    for s in suites {
        let old = s.old.map_or(&none, |o| &o.1);
        let c = Changes::of(old, &s.new.1);
        let Some(n) = &c.new else { continue };
        let o = kio_host::check_for_tests(&old.files).ok();
        let (nb, nc) = (bodies(n, &s.new.1), contracts_by_fn(n));
        let (ob, oc) = o
            .as_ref()
            .map_or_else(Default::default, |o| (bodies(o, old), contracts_by_fn(o)));
        let spans: BTreeMap<String, lang::Span> = n.fn_spans().into_iter().collect();
        let tests: BTreeSet<String> = n.tests().into_iter().map(|t| t.name).collect();
        for k in c.changed.iter().filter(|k| !tests.contains(*k)) {
            let Some(span) = spans.get(k) else { continue };
            let file = span.file as usize;
            let (line, col) = lang::line_col(&s.new.1.files[file].1, span.start);
            out.push(json!({"function": format!("{}{k}", s.prefix()), "program": s.entry,
                "file": json_path(&s.new.1, file), "line": line, "col": col,
                "body_changed": nb.get(k) != ob.get(k), "contract_changed": nc.get(k) != oc.get(k)}));
        }
    }
    json!(out)
}

/// Each function's tokens past its `requires` and `ensures` attributes, by key.
fn bodies(p: &lang::Program, prog: &Program) -> BTreeMap<String, String> {
    let clauses = lang::contract_clauses(p);
    let mut out = BTreeMap::new();
    for (k, span) in p.fn_spans() {
        let start = (clauses.iter())
            .filter(|c| c.function == k && c.kind != lang::ClauseKind::Invariant)
            .map(|c| c.span.end)
            .fold(span.start, usize::max);
        let text = prog
            .files
            .get(span.file as usize)
            .and_then(|x| x.1.get(start..span.end));
        out.insert(k, token_text(text.unwrap_or_default()));
    }
    out
}

/// Each contracted function's clauses and invariants, each as its kind, place and tokens.
fn contracts_by_fn(p: &lang::Program) -> BTreeMap<String, Vec<(&'static str, usize, usize, String)>> {
    let mut out: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for c in lang::contract_clauses(p) {
        let row = (c.kind(), c.loop_index, c.index, token_text(&c.text));
        out.entry(c.function).or_default().push(row);
    }
    out
}

/// Whether function `k` of the program `c` holds runs as the root's (`root`) of its key: every
/// function it may run, and every constant and type those name, has the same tokens in both.
fn same_as_root(root: &Changes, c: &Changes, k: &str) -> bool {
    let Some(p) = &c.new else { return false };
    let fs = lang::reachable(p, [k]);
    let same = |k: &String| root.texts.get(k) == c.texts.get(k);
    fs.iter().all(same) && lang::items_used(p, &fs).iter().all(same)
}

impl Changes {
    fn of(old: &Program, new: &Program) -> Changes {
        let (old_texts, old_sources) = texts(old);
        let texts = fn_texts(new);
        let changed = (texts.iter())
            .filter(|(k, t)| old_texts.get(*k) != Some(t))
            .map(|(k, _)| k.clone())
            .collect();
        Changes {
            new: kio_host::check_for_tests(&new.files).ok(),
            changed,
            texts,
            old: old_sources,
        }
    }

    /// The changed functions a call of any of `roots` may run, `roots` included, in key order.
    fn reached(&self, roots: &[&str]) -> Vec<String> {
        let Some(p) = &self.new else { return vec![] };
        let reach = lang::reachable(p, roots.iter().copied());
        reach.intersection(&self.changed).cloned().collect()
    }

    /// `reached` with contracts checked, as a test runs (through `requires` and `ensures`), and
    /// the changed constants, structs and enums those functions use (R4): what a test runs on.
    fn reached_with_items(&self, roots: &[&str]) -> Vec<String> {
        let Some(p) = &self.new else { return vec![] };
        let mut reach = lang::reachable_with_contracts(p, roots.iter().copied());
        reach.extend(lang::items_used(p, &reach));
        reach.intersection(&self.changed).cloned().collect()
    }
}

/// Changed functions per suite's program, with the entry it is named after.
type PerProgram<'a> = Vec<(Option<&'a str>, Vec<String>)>;

/// Per suite's program (`changes`, the root's then each `--entry`'s), its changed functions
/// `main` or `init` reaches that no test reaches (`lang::reachable` from every test, as the
/// report's `reached only from tests:`), and the changed constants, structs and enums those use
/// that no test's functions do, in key order; a program with none is left out. A function
/// counts as reached by another program's tests when they reach one of its key and it runs as
/// there (`same_as_root`, #290, #312), so a module two entries share is tested by either's; a
/// constant or type when another program's tests use one of its key with the same tokens. Then,
/// the same way, each program's changed functions, tests aside, that a test reaches
/// (`tests.reached_changed`, R5).
fn unreached_changed<'a>(suites: &[Suite<'a>], changes: &[Changes]) -> (PerProgram<'a>, PerProgram<'a>) {
    let reach: Vec<BTreeSet<String>> = changes.iter().map(tests_reach).collect();
    let used: Vec<BTreeSet<String>> = (changes.iter().zip(&reach))
        .map(|(c, r)| c.new.as_ref().map_or_else(BTreeSet::new, |p| lang::items_used(p, r)))
        .collect();
    let (mut out, mut reached) = (Vec::new(), Vec::new());
    for (i, c) in changes.iter().enumerate() {
        let tested = |k: &String| {
            (0..changes.len()).any(|j| reach[j].contains(k) && (j == i || same_as_root(&changes[j], c, k)))
        };
        let item_tested = |k: &String| {
            (0..changes.len()).any(|j| used[j].contains(k) && (j == i || changes[j].texts.get(k) == c.texts.get(k)))
        };
        let mut fs: Vec<String> = (c.reached(&["main", "init"]).into_iter())
            .filter(|k| !tested(k))
            .collect();
        if let Some(p) = &c.new {
            let items = lang::items_used(p, &lang::reachable(p, ["main", "init"]));
            fs.extend((items.intersection(&c.changed)).filter(|k| !item_tested(k)).cloned());
            fs.sort();
        }
        if !fs.is_empty() {
            out.push((suites[i].entry, fs));
        }
        let Some(p) = &c.new else { continue };
        let tests: BTreeSet<String> = p.tests().into_iter().map(|t| t.name).collect();
        let fns: BTreeSet<String> = p.fn_spans().into_iter().map(|(k, _)| k).collect();
        let fs: Vec<String> = (c.changed.iter())
            .filter(|k| fns.contains(*k) && !tests.contains(*k) && tested(k))
            .cloned()
            .collect();
        if !fs.is_empty() {
            reached.push((suites[i].entry, fs));
        }
    }
    (out, reached)
}

/// What the tests of `c`'s NEW program may run, themselves included, with contracts checked
/// (the functions their `requires` and `ensures` call).
fn tests_reach(c: &Changes) -> BTreeSet<String> {
    let Some(p) = &c.new else { return BTreeSet::new() };
    let tests: Vec<String> = p.tests().into_iter().map(|t| t.name).collect();
    lang::reachable_with_contracts(p, tests.iter().map(String::as_str))
}

/// The first `--hmac`, `--secret` or `--http-header` secret the tests' grants `flags` name that
/// cannot be read, as `kio run` refuses it. Granted dirs are not known here: a key file inside
/// one is refused per test, as before.
fn unreadable_secret(flags: &[&str]) -> Option<String> {
    let (flags, _) = with_grants(flags).ok()?;
    for pair in flags.chunks(2) {
        let (flag, spec) = (pair[0].as_str(), pair[1].as_str());
        let e = match flag {
            "--hmac" => hmac(spec, &[], &[], false).err(),
            "--secret" => secret_grant(spec, &[], &[], false).err(),
            "--http-header" => {
                let Some((_, source)) = spec.split_once('=').and_then(|(_, r)| r.split_once(':')) else {
                    continue;
                };
                let usage = "expected name=Header:env:VAR or name=Header:file:PATH";
                secret(source, usage, "the header's value", &[], &[], false).err()
            }
            _ => None,
        };
        if let Some(e) = e {
            let label = match flag {
                "--hmac" | "--secret" => spec.split_once('=').map_or("", |(n, _)| n),
                _ => header_label(spec),
            };
            return Some(flag_error(flag, label, &e));
        }
    }
    None
}

/// The Resources section: per test on both sides, fuel and peak memory old -> new when either
/// changed by more than 2%; then over every such test the total fuel and the largest peak. A test
/// that failed on either side stopped early: it is left out, and counted. A row for a test not in
/// `changed_tests` (it reaches no changed function) says so. `old_down`: the prefix of each suite
/// whose OLD tests did not run (R1d2).
fn resources(old: &[Shown], new: &[Shown], changed_tests: &[&str], old_down: &[String], page: &mut Page) {
    // Every test that failed in NEW, and those on both sides that failed in OLD only.
    let failed = new.iter().filter(|n| self::failed(n)).count();
    let mut failed_old = 0;
    let pairs: Vec<(&str, Used, Used)> = (old.iter())
        .filter_map(|o| {
            let n = new.iter().find(|n| n.name == o.name)?;
            let (or, nr) = (o.r, n.r);
            if nr.error.is_some() {
                return None;
            }
            if or.error.is_some() {
                failed_old += 1;
                return None;
            }
            Some((o.name.as_str(), or.used?, nr.used?))
        })
        .collect();
    for prefix in old_down {
        (page.resources).push(format!("old: {prefix}the tests do not run; left out of Resources"));
    }
    let tests = |n: usize| if n == 1 { "test" } else { "tests" };
    if failed > 0 {
        page.resources.push(format!(
            "{failed} {} failed in new; left out of Resources",
            tests(failed)
        ));
    }
    if failed_old > 0 {
        let n = failed_old;
        page.resources
            .push(format!("{n} {} failed in old only; left out of Resources", tests(n)));
    }
    let changed = |o: u64, n: u64| o.abs_diff(n) * RESOURCE_SHARE > o;
    let row = |label: &str, peak: &str, o: &Used, n: &Used| {
        let (om, nm) = (o.peak_memory as u64, n.peak_memory as u64);
        format!(
            "{label}: fuel {} -> {} ({}), {peak} {} KB -> {} KB ({})",
            o.fuel,
            n.fuel,
            percent(o.fuel, n.fuel),
            om >> 10,
            nm >> 10,
            percent(om, nm)
        )
    };
    let as_json = |name: &str, o: &Used, n: &Used| json!({"name": name, "fuel": [o.fuel, n.fuel], "peak_memory": [o.peak_memory, n.peak_memory]});
    let mut rows = Vec::new();
    for (name, o, n) in &pairs {
        if changed(o.fuel, n.fuel) || changed(o.peak_memory as u64, n.peak_memory as u64) {
            let mut line = row(name, "peak memory", o, n);
            let unchanged = !changed_tests.contains(name);
            if unchanged {
                line += "; unchanged code";
            }
            page.resources.push(line);
            let mut r = as_json(name, o, n);
            r["unchanged_code"] = json!(unchanged);
            rows.push(r);
        }
    }
    let total = |pick: fn(&(&str, Used, Used)) -> Used| {
        pairs
            .iter()
            .map(pick)
            .fold((0, 0), |(f, m), u| (f + u.fuel, m.max(u.peak_memory)))
    };
    let ((of, om), (nf, nm)) = (total(|p| p.1), total(|p| p.2));
    let sum = |fuel, peak_memory| Used {
        fuel,
        calls: 0,
        io: 0,
        peak_memory,
        ms: 0.0,
    };
    let (o, n) = (sum(of, om), sum(nf, nm));
    // Each test only in NEW that passed (R1a5): its own numbers, no old to compare.
    let added: Vec<(&str, Used)> = (new.iter())
        .filter(|n| !self::failed(n) && !old.iter().any(|o| o.name == n.name))
        .filter_map(|n| Some((n.name.as_str(), n.r.used?)))
        .collect();
    let added_lines = added
        .iter()
        .map(|(name, u)| format!("added: {name}: fuel {}, peak memory {} KB", u.fuel, u.peak_memory >> 10));
    let added: Vec<_> = (added.iter())
        .map(|(name, u)| json!({"name": name, "fuel": u.fuel, "peak_memory": u.peak_memory}))
        .collect();
    if pairs.is_empty() {
        page.resources.extend(added_lines);
        let ran = if failed + failed_old == 0 { "ran" } else { "passed" };
        page.resources.push(format!("no test {ran} on both sides"));
        page.resources_json = json!({"rows": rows, "added": added, "total": null, "tests": 0, "failed": failed, "failed_old": failed_old});
        return;
    }
    if rows.is_empty() {
        page.resources.push("no test changed by more than 2%".into());
    }
    page.resources.extend(added_lines);
    let label = format!("total over {} on both sides", count(pairs.len(), "test", "tests"));
    page.resources.push(row(&label, "largest peak memory", &o, &n));
    page.resources_json = json!({"rows": rows, "added": added, "total": as_json("total", &o, &n), "tests": pairs.len(), "failed": failed, "failed_old": failed_old});
}

/// The change from `old` to `new` in percent, two decimals, rounded away from zero so a change
/// over 2% never reads `2.00%`: `+12.50%`.
fn percent(old: u64, new: u64) -> String {
    if old == 0 {
        return if new == 0 { "+0.00%".into() } else { "new".into() };
    }
    let (d, o) = (old.abs_diff(new) as u128, old as u128);
    let bp = (d * 10_000).div_ceil(o);
    let sign = if new < old { '-' } else { '+' };
    format!("{sign}{}.{:02}%", bp / 100, bp % 100)
}

/// The Not checked section: for each capability method NEW's `main` reaches, what the host does
/// not look at; each dependency added, removed or changed (PK1); then the line on who wrote the
/// tests.
fn not_checked(inputs: &Inputs, page: &mut Page) {
    let mut rows = Vec::new();
    let none = no_program();
    let old_of = |b: &Beside| b.as_ref().ok().and_then(|(_, o)| o.file());
    let entries = (inputs.entries.iter()).map(|e| {
        let old = e.old.as_ref().map_or(&none, |o| &o.1);
        let ro = read_only_dbs(e.grants.as_ref(), &e.extra);
        let old_ro = read_only_dbs(old_of(&e.old_grants).as_ref(), &e.extra);
        (Some(e.name.as_str()), old, &e.new.1, e.old_absent, ro, old_ro)
    });
    let ro = read_only_dbs(inputs.grants.as_ref(), &inputs.extra);
    let old_ro = read_only_dbs(old_of(&inputs.old_grants).as_ref(), &inputs.extra);
    let root = (None, &inputs.old.1, &inputs.new.1, inputs.old_absent, ro, old_ro);
    for (entry, old, prog, added, ro, old_ro) in [root].into_iter().chain(entries) {
        let Ok(p) = kio_host::check_program(&prog.files) else {
            continue;
        };
        // Each changed function marked below, and the grants it is marked under.
        let mut marked: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let changes = Changes::of(old, prog);
        let prefix = entry.map_or(String::new(), |e| format!("{e}: "));
        let a = lang::authority(&p);
        // OLD's rows, under OLD's grants file, so each of NEW's says whether it is `new` (RV6);
        // an OLD that does not check has none.
        let old_p = kio_host::check_program(&old.files).ok();
        let old_a = old_p.as_ref().map(lang::authority);
        let old_spots = old_a.as_ref().map_or(Vec::new(), |oa| blind_spots(oa, &old_ro));
        let old_leaves = (old_p.as_ref().zip(old_a.as_ref())).map_or(Vec::new(), |(op, oa)| shared_leaves(op, oa));
        let spots = blind_spots(&a, &ro);
        for (param, ty, reached, what) in &spots {
            let new = !old_spots.contains(&(param.clone(), ty.clone(), reached.clone(), *what));
            let (param, ty, what) = (param.as_str(), ty.as_str(), *what);
            let reached: Vec<&str> = reached.iter().map(String::as_str).collect();
            // The functions that use these methods (`main` only when no other does): the changed
            // functions they reach, themselves included.
            let mut users = lang::users(&p, param, &reached);
            if users.len() > 1 {
                users.retain(|f| f != "main");
            }
            let users = changes.reached(&users.iter().map(String::as_str).collect::<Vec<_>>());
            for f in &users {
                marked.entry(f.clone()).or_default().push(param);
            }
            page.unchecked(format!("{prefix}{param}: {ty} {}: {what}", reached.join(", ")));
            let changed: Vec<String> = users.iter().map(|f| format!("{prefix}{f}")).collect();
            let mut row = json!({"entry": entry, "grant": param, "type": ty, "methods": reached, "what": what, "changed": changed, "new": new});
            // The SQL each changed function passes, as far as its literals show it (H68).
            if ty == "Db" {
                let statements = lang::statements::statements(&p, param, &users);
                for s in &statements {
                    let mut shown = (s.literals.iter().map(|l| ascii(l))).collect::<Vec<_>>().join(", ");
                    match (shown.is_empty(), s.dynamic) {
                        (true, 0) => continue,
                        (_, 0) => {}
                        (true, n) => shown = format!("{n} built at run time"),
                        (false, n) => shown += &format!(" .. and {n} built at run time"),
                    }
                    page.not_checked
                        .push(("derived", format!("  {prefix}{}: {shown}", s.function)));
                }
                row["statements"] = (statements.iter())
                    .map(|s| json!({"function": format!("{prefix}{}", s.function), "literals": s.literals, "dynamic": s.dynamic}))
                    .collect();
            }
            rows.push(row);
        }
        // Each changed function once, not once per grant (R1c): those marked under the same
        // grants share a line.
        let mut groups: Vec<(Vec<&str>, &Vec<&str>)> = Vec::new();
        for (f, grants) in &marked {
            match groups.iter_mut().find(|(_, g)| *g == grants) {
                Some((fs, _)) => fs.push(f),
                None => groups.push((vec![f], grants)),
            }
        }
        let why = if added { "new entry" } else { "changed" };
        for (fs, grants) in groups {
            page.unchecked(format!("{prefix}{}: {} ({why})", fs.join(", "), grants.join(", ")));
        }
        // A leaf bound to two or more grants of one type (L32): which call site binds which is
        // behaviour, which no line shows; a reordering of those calls moves nothing above.
        for (f, leaf, from) in shared_leaves(&p, &a) {
            let new = !old_leaves.contains(&(f.clone(), leaf.clone(), from.clone()));
            // Marked when a caller's text changed (R1a4): the callers `main` reaches.
            let users: Vec<String> = (lang::reachable(&p, ["main"]).into_iter())
                .filter(|c| *c != f && changes.changed.contains(c) && lang::reachable(&p, [c.as_str()]).contains(&f))
                .collect();
            let mark = match users.is_empty() {
                true => String::new(),
                false => format!(" (changed: {})", users.join(", ")),
            };
            let what = "which call uses which is behaviour";
            page.unchecked(format!("{prefix}{f}: {leaf} from {}; {what}{mark}", from.join(", ")));
            rows.push(
                json!({"entry": entry, "function": format!("{prefix}{f}"), "leaf": leaf, "from": from, "what": what,
                    "changed": users.iter().map(|u| format!("{prefix}{u}")).collect::<Vec<_>>(), "new": new}),
            );
        }
    }
    // Per program, each its own `kio.deps`: two programs may pin one name to different files. A
    // change two programs share is shown once, for the first.
    let mut dep_rows = Vec::new();
    let mut seen = Vec::new();
    let programs = [(None, &inputs.old.1, &inputs.new.1)].into_iter().chain(
        (inputs.entries.iter()).map(|e| (Some(e.name.as_str()), e.old.as_ref().map_or(&none, |o| &o.1), &e.new.1)),
    );
    let news: Vec<&Program> = side_programs(inputs, true).into_iter().map(|(p, _)| p).collect();
    for (entry, old, new) in programs {
        for change in deps::changes(&old.deps, &new.deps) {
            if seen.contains(&change) {
                continue;
            }
            let (name, o, n, via) = &change;
            let what = match (o, n) {
                (Some(o), Some(n)) => format!("changed ({} -> {})", deps::short(o), deps::short(n)),
                (Some(o), None) => format!("removed ({})", deps::short(o)),
                (_, n) => format!("added ({})", deps::short(n.as_deref().unwrap_or_default())),
            };
            let prefix = entry.map_or(String::new(), |e| format!("{e}: "));
            let line = format!(
                "{prefix}dependency {name}{} {what}: its code is not shown; its authority is above",
                deps::via(via)
            );
            // Code added or changed that the page does not show: exit 3, as authority added (#280).
            if n.is_some() {
                let kind = if o.is_some() { "changed" } else { "added" };
                page.reasons.push(Reason::new("dependencies", kind, None, line.clone()));
            }
            page.unchecked(line);
            // Its public API, OLD's against NEW's (H71): information, not a verdict.
            // Shown once when two programs' changes of the name are the same.
            let (lines, api) = api::diff(name, &prefix, old, new, &news);
            match (dep_rows.iter()).any(|r: &serde_json::Value| r["name"] == json!(name) && r["api"] == api) {
                true if !lines.is_empty() => page
                    .not_checked
                    .push(("derived", format!("  {prefix}pub API as above"))),
                _ => page.not_checked.extend(lines),
            }
            let mut row = json!({"entry": entry, "name": name, "old": o, "new": n, "api": api});
            if via.is_some() {
                row["via"] = json!(via);
            }
            dep_rows.push(row);
            seen.push(change);
        }
    }
    let (mut fakes, mut fakes_changed) = (Vec::new(), Vec::new());
    for (prefix, t) in test_grants(inputs) {
        // RT3a: every tests' grants file's fakes, an entry's with its name.
        let entry = prefix.strip_suffix(": ");
        for mut row in fakes_json(t).as_array().cloned().unwrap_or_default() {
            row["entry"] = json!(entry);
            fakes.push(row);
        }
        for (i, (n, f)) in t.fakes.iter().enumerate() {
            page.unchecked(format!(
                "{prefix}{}: Http: tests ran against {}, not a server; the real endpoint's answers are untested",
                ascii(n),
                ascii(f)
            ));
            // The answers changed with the code: read them as part of the change (R1d7).
            let first = t.fakes.iter().position(|(_, x)| x == f) == Some(i);
            if let Some((added, removed)) = fake_change(t, f).filter(|_| first) {
                let what = format!("{added} -{removed} lines");
                page.unchecked(format!("{prefix}fake {} changed (+{what})", ascii(f)));
                fakes_changed.push(json!({"entry": entry, "path": f, "added": added, "removed": removed}));
            }
        }
    }
    page.unchecked(SAME_AUTHOR.into());
    page.not_checked_json = json!({"methods": rows, "deps": dep_rows, "fakes": fakes, "fakes_changed": fakes_changed, "author": SAME_AUTHOR});
}

/// The blind spots `main` reaches, per capability parameter: (grant, type, methods, what the host
/// does not look at). A `Db` in `ro` (bound `:ro`) changes nothing (R1d7).
fn blind_spots(a: &lang::Authority, ro: &[String]) -> Vec<(String, String, Vec<String>, &'static str)> {
    let mut out = Vec::new();
    for (param, methods) in a.funcs.get("main").into_iter().flatten() {
        let Some((_, ty)) = a.main.iter().find(|(n, _)| n == param) else {
            continue;
        };
        let Some(&(_, of, mut what)) = BLIND_SPOTS.iter().find(|(t, _, _)| t == ty) else {
            continue;
        };
        if ty == "Db" && ro.contains(param) {
            what = "the SQL text and what it reads";
        }
        let reached: Vec<String> = (methods.iter())
            .filter(|m| of.is_empty() || of.contains(&m.split(' ').next().unwrap_or_default()))
            .cloned()
            .collect();
        if !reached.is_empty() {
            out.push((param.clone(), ty.clone(), reached, what));
        }
    }
    out
}

/// Each leaf outside `main` bound to two or more grants of one type (L32): (function, leaf,
/// grants).
fn shared_leaves(p: &lang::Program, a: &lang::Authority) -> Vec<(String, String, Vec<String>)> {
    let mut out = Vec::new();
    for ((f, leaf), grants) in lang::origins(p) {
        if f == "main" || grants.len() < 2 {
            continue;
        }
        let ty = |g: &String| a.main.iter().find(|(n, _)| n == g).map(|(_, t)| t.clone());
        let mut tys: Vec<Option<String>> = grants.iter().map(ty).collect();
        tys.sort();
        tys.dedup();
        if tys.len() < grants.len() {
            out.push((f, leaf, grants.into_iter().collect()));
        }
    }
    out
}

/// The lines added and removed from the fake FILE `f` beside OLD's program to NEW's, when both
/// were read and differ (a diff too large to compare counts every line).
fn fake_change(t: &TestGrants, f: &str) -> Option<(usize, usize)> {
    let new = t.fake_files.iter().find(|(p, _)| p == f)?.1.as_ref().ok()?;
    let old = match t.old_fakes.iter().find(|(p, _)| p == f)? {
        (_, Ok((_, OldGrants::File(_, b)))) => b,
        _ => return None,
    };
    if old == new {
        return None;
    }
    let (o, n) = (String::from_utf8_lossy(old), String::from_utf8_lossy(new));
    let count = |d: &[String], c: char| d.iter().filter(|l| l.starts_with(c) && !l.starts_with("@@")).count();
    Some(match unified(&o, &n) {
        Ok(d) => (count(&d, '+'), count(&d, '-')),
        Err(_) => (n.lines().count(), o.lines().count()),
    })
}

/// The `--db` grants of a grants file and the flags after it that are `:ro`: their names.
fn read_only_dbs(grants: Option<&(String, Vec<u8>)>, extra: &[String]) -> Vec<String> {
    let text = grants.map_or("", |(_, b)| std::str::from_utf8(b).unwrap_or_default());
    let g = grants.map_or("", |(g, _)| g.as_str());
    let mut flags = captured(true, || grants_flags(text, g, extra)).0.unwrap_or_default();
    flags.extend(extra.iter().cloned());
    (flags.chunks(2))
        .filter(|p| p[0] == "--db")
        .filter_map(|p| p[1].split_once('='))
        .filter(|(_, spec)| kio_host::kv::split_spec(spec).1)
        .map(|(name, _)| name.to_string())
        .collect()
}

/// Each fake of a tests' grants file, for `--json`.
fn fakes_json(t: &TestGrants) -> serde_json::Value {
    let files = t.fakes.iter().map(|(n, f)| json!({"grant": n, "path": f}));
    let stores = (t.contended.iter()).map(|(n, k)| json!({"grant": n, "contended": k}));
    json!(files.chain(stores).collect::<Vec<_>>())
}

/// Each program one side loads: its root, then each `--entry` it has; whether its root is no
/// file (OLD's modules of a new entry, `read_old`).
fn side_programs(inputs: &Inputs, new: bool) -> Vec<(&Program, bool)> {
    let root = match new {
        true => (&inputs.new.1, false),
        false => (&inputs.old.1, inputs.old_absent),
    };
    let entries = (inputs.entries.iter()).filter_map(|e| match new {
        true => Some((&e.new.1, false)),
        false => e.old.as_ref().map(|o| (&o.1, e.old_absent)),
    });
    [root].into_iter().chain(entries).collect()
}

/// R11: a module of a reviewed program (no root, no `--entry`) with a `fn main` or `fn init` is
/// a program of its own, which the review read only as a module. When that `main` or `init` is
/// new or changed, or the module run as a program gains authority against OLD's module of its
/// name (as `kio check NEW --base OLD` compares them: a callee's change can add it), it is exit 3
/// `unreviewed_authority`, naming the file once.
fn module_mains(inputs: &Inputs, page: &mut Page) {
    let none = no_program();
    let roots: Vec<std::path::PathBuf> = (side_programs(inputs, true).into_iter())
        .filter_map(|(p, _)| p.paths.first()?.canonicalize().ok())
        .collect();
    let pairs = std::iter::once((&inputs.old.1, &inputs.new.1))
        .chain((inputs.entries.iter()).map(|e| (e.old.as_ref().map_or(&none, |o| &o.1), &e.new.1)));
    let mut named = BTreeSet::new();
    for (old, new) in pairs {
        let c = Changes::of(old, new);
        let Some(p) = &c.new else { continue };
        // Each module file with a `main` or `init`, and the first of those that is new or changed.
        let mut files: BTreeMap<usize, Option<&str>> = BTreeMap::new();
        for (k, span) in p.fn_spans() {
            let Some((_, f)) = k.rsplit_once("::") else { continue };
            let Some(f) = ["main", "init"].into_iter().find(|m| *m == f) else {
                continue;
            };
            let changed = files.entry(span.file as usize).or_default();
            if changed.is_none() && c.changed.contains(&k) {
                *changed = Some(f);
            }
        }
        for (file, changed) in files {
            if file >= new.paths.len() || new.paths[file].canonicalize().is_ok_and(|p| roots.contains(&p)) {
                continue;
            }
            let shown = json_path(new, file);
            if named.contains(&shown) {
                continue;
            }
            let why = match changed {
                Some(f) => format!("has a new or changed `fn {f}`, a program the review did not review as one"),
                None => match module_gains(old, new, file) {
                    Some(line) => {
                        format!("has a `main` or `init`, and run as a program it gains authority against OLD's: {line}")
                    }
                    None => continue,
                },
            };
            named.insert(shown.clone());
            let what = format!(
                "{}: a module the review read {why}; review it as an `--entry`",
                kio_host::escape_line(&shown)
            );
            page.authority.push(("not checked", what.clone()));
            page.reasons
                .push(Reason::new("authority", "unreviewed_authority", None, what));
        }
    }
}

/// The first authority line module `file` of `new` adds, read as a program's root, against OLD's
/// module of its name read the same way; `None` when it adds none, or NEW's does not check (it
/// cannot run). One that cannot be compared (OLD's missing, unreadable or not checking) adds.
fn module_gains(old: &Program, new: &Program, file: usize) -> Option<String> {
    let read = |p: &std::path::Path| captured(true, || read_root(&p.display().to_string())).0.ok();
    let n = read(&new.paths[file])?;
    kio_host::check_program(&n.files).ok()?;
    let o = (old.files.iter().position(|f| f.0 == new.files[file].0))
        .and_then(|i| old.paths.get(i))
        .and_then(|p| read(p));
    let Some(o) = o else {
        return Some("OLD has no such module to compare".into());
    };
    let Ok(diff) = kio_host::diff_files(&o.files, &n.files) else {
        return Some("OLD's module does not check as a program".into());
    };
    let (code, first) = base_verdict(&diff, false);
    if code != 3 {
        return None;
    }
    let (lines, _) = diff.lines(false);
    let line = lines
        .into_iter()
        .find(|l| l.starts_with('+') || l.starts_with('~'))
        .unwrap_or(first);
    Some(kio_host::escape_line(&line))
}

/// The dependencies one side's programs load, each once.
fn side_deps(inputs: &Inputs, new: bool) -> Vec<kio_host::Dep> {
    let mut deps: Vec<kio_host::Dep> = Vec::new();
    for d in side_programs(inputs, new).into_iter().flat_map(|(p, _)| &p.deps) {
        if !deps.iter().any(|x| x.name == d.name && x.path == d.path) {
            deps.push(d.clone());
        }
    }
    deps
}

/// The Identity section: kio's version and commit, the sha256 of each file read, and the seed.
/// Each file is read again: one whose contents differ from what was hashed goes in `changed`.
fn identity(inputs: &Inputs, page: &mut Page) -> serde_json::Value {
    let hash = |b: &[u8]| lang::digest::to_hex(&lang::digest::sha256(b));
    // Each file shown and its hash (`None`: absent).
    let mut shown: Vec<(String, Option<String>)> = Vec::new();
    let (version, commit) = (env!("CARGO_PKG_VERSION"), env!("KIO_COMMIT"));
    page.identity.push(format!("kio {version} ({commit})"));
    let (fuel_model, wasmtime, engine) = (
        kio_host::FUEL_MODEL,
        kio_host::WASMTIME_VERSION,
        kio_host::engine_hash(),
    );
    page.identity
        .push(format!("fuel model {fuel_model}, wasmtime {wasmtime}, engine {engine}"));
    let mut sides = json!({});
    let mut deps = json!({});
    let mut kio_deps = json!({});
    for (side, new) in [("old", false), ("new", true)] {
        // Every file of the root and each entry; one they share (a module) once. A root that is
        // no file is absent, and must stay so.
        let mut each: Vec<(String, Option<String>)> = (side_programs(inputs, new).into_iter())
            .flat_map(|(prog, absent)| {
                (0..prog.files.len()).map(move |i| match i == 0 && absent {
                    true => (prog.files[0].0.clone(), None),
                    false => (json_path(prog, i), Some(hash(prog.files[i].1.as_bytes()))),
                })
            })
            .collect();
        each.sort();
        each.dedup();
        shown.extend(each.iter().cloned());
        (page.identity).extend(each.iter().map(|(p, h)| {
            let h = h.as_ref().map_or("absent".into(), |h| format!("sha256:{h}"));
            format!("{side} {} {h}", kio_host::escape_line(p))
        }));
        sides[side] = json!(each
            .iter()
            .map(|(p, h)| json!({"path": p, "sha256": h}))
            .collect::<Vec<_>>());
        let pins = &inputs.deps_files[new as usize];
        for (p, h) in pins {
            page.identity
                .push(format!("{side} kio.deps {} sha256:{h}", kio_host::escape_line(p)));
            shown.push((p.clone(), Some(h.clone())));
        }
        kio_deps[side] = json!(pins
            .iter()
            .map(|(p, h)| json!({"path": p, "sha256": h}))
            .collect::<Vec<_>>());
        let side_deps = side_deps(inputs, new);
        for d in &side_deps {
            let path = kio_host::escape_line(&d.path);
            let via = d.via.as_ref().map_or(String::new(), |m| format!(" via {m}"));
            page.identity
                .push(format!("{side} dep {} {path} sha256:{}{via}", d.name, d.sha256));
        }
        let rows: Vec<_> = side_deps.iter().map(deps::json).collect();
        deps[side] = json!(rows);
    }
    let mut file = |what: &str, f: &Option<(String, Vec<u8>)>, show: fn(&str) -> String| {
        f.as_ref().map(|(g, bytes)| {
            let path = show(g);
            page.identity.push(format!("{what} {path} sha256:{}", hash(bytes)));
            shown.push((g.clone(), Some(hash(bytes))));
            json!({"path": g, "sha256": hash(bytes)})
        })
    };
    let old_of = |b: &Beside| b.as_ref().ok().and_then(|(_, o)| o.file());
    let grants = file("grants", &inputs.grants, kio_host::escape_line);
    let old_grants = file("old grants", &old_of(&inputs.old_grants), kio_host::escape_line);
    let (mut tests_json, mut test_fakes, mut old_test_fakes) = (Vec::new(), Vec::new(), Vec::new());
    for (prefix, t) in test_grants(inputs) {
        let what = if prefix.is_empty() {
            "test grants"
        } else {
            "entry test grants"
        };
        tests_json.push(file(&format!("{prefix}{what}"), &t.file, kio_host::escape_line));
        // A FILE that could not be read, or that `kio test` refuses, answered nothing: its error
        // is the tests' on both sides.
        for (p, r) in t.fake_files.iter().filter(|(p, _)| t.fakes_ok.contains(p)) {
            let read = r.as_ref().ok().map(|b| (p.clone(), b.clone()));
            test_fakes.extend(file(&format!("{prefix}test fake"), &read, ascii));
        }
        for (_, old) in &t.old_fakes {
            old_test_fakes.extend(file(
                &format!("{prefix}old test fake"),
                &old_of(old),
                kio_host::escape_line,
            ));
        }
    }
    // Whether every tests' grants file is the file at its place beside OLD, byte for byte (RV6).
    let test_grants_same = test_grants(inputs).all(|(_, t)| match (&t.file, &t.old_file) {
        (None, _) => true,
        (Some((_, b)), Some(Ok((_, OldGrants::File(_, o))))) => b == o,
        _ => false,
    });
    // The root's first, then each entry's own.
    let entry_test_grants: Vec<_> = tests_json.split_off(1).into_iter().flatten().collect();
    let test_grants = tests_json.pop().flatten();
    let entry_grants: Vec<_> = (inputs.entries.iter())
        .filter_map(|e| file(&format!("{}: entry grants", e.name), &e.grants, kio_host::escape_line))
        .collect();
    let old_entry_grants: Vec<_> = (inputs.entries.iter())
        .filter_map(|e| {
            file(
                &format!("{}: old entry grants", e.name),
                &old_of(&e.old_grants),
                kio_host::escape_line,
            )
        })
        .collect();
    let mut files = Vec::new();
    let requirements = inputs.requirements.as_ref().map(|(_, sides)| {
        let rows: Vec<_> = (sides.iter().zip(["old", "new"]))
            .map(|((path, text), side)| {
                let h = text.as_ref().map(|t| hash(t.as_bytes()));
                let shown = h.as_ref().map_or("absent".into(), |h| format!("sha256:{h}"));
                page.identity.push(format!("{side} requirements {path} {shown}"));
                files.push((path.clone(), h.clone()));
                json!({"path": path, "sha256": h})
            })
            .collect();
        rows
    });
    let mutations = inputs.mutations.as_ref().map(|m| {
        let h = hash(&m.bytes);
        let inside = if m.inside { " (inside NEW's tree)" } else { "" };
        page.identity
            .push(format!("mutations {} sha256:{h}{inside}", ascii(&m.path)));
        shown.push((m.path.clone(), Some(h.clone())));
        json!({"path": m.path, "sha256": h, "inside_new": m.inside})
    });
    shown.extend(files);
    // Every file under NEW's directory that none of the above is: the review shows nothing of it.
    let dir = match Path::new(&inputs.new.0).parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let old_dir = match Path::new(&inputs.old.0).parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let (old_unseen, unseen_base_complete) = match inputs.old_absent {
        true => (Vec::new(), true),
        false => unseen(old_dir, &shown),
    };
    let (unseen, unseen_complete) = unseen(dir, &shown);
    (page.identity).extend(
        unseen
            .iter()
            .map(|p| format!("new unseen {}", kio_host::escape_line(p))),
    );
    // OLD's unseen files with no file or symlink at their place in NEW (R6): a deleted file the
    // program may read at run time, which NEW's walk cannot list; a directory there (an empty
    // one a submodule entry leaves, R13) lists nothing in its place. Named at NEW's place.
    let unseen_removed: Vec<String> = (old_unseen.iter())
        .filter_map(|o| Some(dir.join(Path::new(o).strip_prefix(old_dir).ok()?)))
        .filter(|n| !std::fs::symlink_metadata(n).is_ok_and(|m| m.is_file() || m.is_symlink()))
        .map(|n| n.display().to_string())
        .collect();
    (page.identity).extend((unseen_removed.iter()).map(|p| format!("removed unseen {}", kio_host::escape_line(p))));
    if !unseen_base_complete {
        page.identity.push(format!(
            "removed unseen: OLD's listing stopped at {UNSEEN_MAX} files; one removed past it is not listed"
        ));
    }
    if !unseen_complete {
        page.identity
            .push(format!("new unseen: over {UNSEEN_MAX} files; the rest not listed"));
        // The files not listed are not classified below, so fail closed (RT1a).
        let what = format!("new unseen: the listing stopped at {UNSEEN_MAX} files, so a grants file or program the review did not read cannot be ruled out; keep fewer files under the program's directory, or review a smaller directory");
        page.authority.push(("not checked", what.clone()));
        page.reasons
            .push(Reason::new("authority", "unreviewed_authority", None, what));
    }
    // The unseen files OLD's directory does not also leave unseen with the same bytes (RV6):
    // added, changed, or read by OLD. A file not compared (a symlink, too large) is new.
    let bytes = |p: &Path| read_regular(p, CHANGED_READ_MAX, true).ok();
    let unseen_new: Vec<&String> = (unseen.iter())
        .filter(|p| {
            let Ok(rel) = Path::new(p).strip_prefix(dir) else {
                return true;
            };
            let o = old_dir.join(rel);
            let old_bytes = old_unseen
                .contains(&o.display().to_string())
                .then(|| bytes(&o))
                .flatten();
            old_bytes.is_none() || old_bytes != bytes(p.as_ref())
        })
        .collect();
    // One of them that grants or runs, and is not OLD's file at its place byte for byte (OLD's
    // review may not list it: a new entry), is authority the review did not see (RT1a).
    let same_as_old = |p: &Path| {
        let o = p.strip_prefix(dir).map(|rel| old_dir.join(rel));
        o.is_ok_and(|o| bytes(&o).is_some_and(|b| Some(b) == bytes(p)))
    };
    // The checkout a link may point inside: the outermost directory above NEW's holding `.git`
    // (as `no_linked_grant`), else NEW's directory.
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let top = (real.ancestors().filter(|d| d.join(".git").exists()).last())
        .unwrap_or(&real)
        .to_path_buf();
    for p in unseen_new.iter().filter(|p| !same_as_old(Path::new(p))) {
        if let Some(why) = unreviewed(Path::new(p), &top) {
            let what = format!("{}: {why}", kio_host::escape_line(p));
            page.authority.push(("not checked", what.clone()));
            page.reasons
                .push(Reason::new("authority", "unreviewed_authority", None, what));
        }
    }
    page.identity.push(format!("test seed {}", inputs.seed));
    let solver = page.solver.as_ref().map(|s| {
        // Its hash names the binary; where it was found only with `--verbose`.
        let path = match inputs.verbose {
            true => format!(" {}", kio_host::escape_line(&s.path.display().to_string())),
            false => String::new(),
        };
        page.identity
            .push(format!("solver z3 {}{path} sha256:{}", s.version, s.binary_sha256));
        json!({"version": s.version, "path": s.path.display().to_string(), "sha256": s.binary_sha256})
    });
    page.changed = changed(&shown);
    json!({
        "kio": version, "commit": commit, "fuel_model": fuel_model, "wasmtime": wasmtime, "engine": engine, "old": sides["old"], "new": sides["new"], "deps": deps,
        "kio_deps": kio_deps, "unseen": unseen, "unseen_complete": unseen_complete, "unseen_new": unseen_new,
        "unseen_removed": unseen_removed, "unseen_base_complete": unseen_base_complete,
        "grants": grants, "test_grants": test_grants, "test_fakes": test_fakes, "entry_test_grants": entry_test_grants, "test_grants_same": test_grants_same, "old_test_fakes": old_test_fakes, "entry_grants": entry_grants, "old_grants": old_grants, "old_entry_grants": old_entry_grants, "requirements": requirements, "mutations": mutations, "seed": inputs.seed, "solver": solver,
        "changed": page.changed,
    })
}

/// Why the new or changed file `p` the review did not read is authority (RT1a): a symlink
/// that is not to a regular file (the walk does not follow it: a directory behind it, or one at
/// the run's place), a `kio.deps`, a grants file (`*.grants`, or any file that parses as one with
/// a flag, H3), a kio file (`*.kio`: a program, or a module an unreviewed program uses), or a
/// `kio mcp --tools` manifest (JSON naming a `program` and
/// `grants`; a `*.json` that is not a regular file counts).
fn unreviewed(p: &Path, top: &Path) -> Option<&'static str> {
    let link = std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    if link && !std::fs::metadata(p).is_ok_and(|m| m.is_file()) {
        return Some("a symlink, new or changed, to a directory or to nothing here, that the review does not follow; commit the files themselves");
    }
    // A symlink to a regular file is read through (RT2b): its target, inside the checkout, is
    // what a run given the link reads; its name and the target's both count.
    let target = match link {
        true => match p.canonicalize() {
            Ok(t) if t.starts_with(top) => t,
            _ => return Some("a symlink, new or changed, to a file outside the checkout, that the review does not follow; commit the file itself"),
        },
        false => p.to_path_buf(),
    };
    let names = [p.file_name()?.to_string_lossy(), target.file_name()?.to_string_lossy()];
    if names.iter().any(|n| n == "kio.deps") {
        return Some("a kio.deps, new or changed, that the review did not read (it pins a program's modules); review its program as an `--entry`");
    }
    if names.iter().any(|n| n.ends_with(".grants")) {
        return Some(
            "a grants file, new or changed, that the review did not read; give it as `--grants` or `--entry-grants`",
        );
    }
    if names.iter().any(|n| n.ends_with(".kio")) {
        return Some("a kio file the review did not read changed; review its program as an `--entry`");
    }
    let name = &names[0];
    let read = read_regular(&target, CHANGED_READ_MAX, true);
    // A grants file by its contents, whatever its name (H3): `kio run --grants` takes any file.
    let text = read.as_ref().ok().and_then(|b| std::str::from_utf8(b).ok());
    let path = p.to_string_lossy();
    if text.is_some_and(|t| {
        captured(true, || grants_flags(t, &path, &[]))
            .0
            .is_ok_and(|f| !f.is_empty())
    }) {
        return Some("a file that reads as a grants file, new or changed, that the review did not read; give it as `--grants` or `--entry-grants`");
    }
    let manifest = match read {
        Ok(b) => serde_json::from_slice(&b).is_ok_and(|v| names_program(&v)),
        Err(_) => name.ends_with(".json"),
    };
    manifest.then_some("a manifest naming programs and grants, new or changed, that the review did not read; review each program as an `--entry` with the grants it names")
}

/// Whether a JSON value holds an object with both `program` and `grants`, as a `kio mcp --tools`
/// entry does.
fn names_program(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(o) => {
            (o.contains_key("program") && o.contains_key("grants")) || o.values().any(names_program)
        }
        serde_json::Value::Array(a) => a.iter().any(names_program),
        _ => false,
    }
}

/// The most files `unseen` lists.
const UNSEEN_MAX: usize = 1000;

/// Each file under `dir` that is none of `read` (a path and its hash, `None` for absent), by
/// path, sorted; and whether that is all of them. Symlinks are listed, not followed; `.git`
/// is skipped.
fn unseen(dir: &Path, read: &[(String, Option<String>)]) -> (Vec<String>, bool) {
    // A file by its directory's canonical path and its name, so a symlink is its own place.
    let place = |p: &Path| {
        let parent = match p.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        Some(parent.canonicalize().ok()?.join(p.file_name()?))
    };
    let seen: BTreeSet<std::path::PathBuf> = (read.iter().filter(|(_, h)| h.is_some()))
        .flat_map(|(p, _)| [place(p.as_ref()), Path::new(p).canonicalize().ok()])
        .flatten()
        .collect();
    let (mut out, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        let mut paths: Vec<_> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
        paths.sort();
        for p in paths.into_iter().rev() {
            let is_dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
            if is_dir {
                if p.file_name() != Some(".git".as_ref()) {
                    dirs.push(p);
                }
            } else if !place(&p).is_some_and(|k| seen.contains(&k)) {
                if out.len() == UNSEEN_MAX {
                    out.sort();
                    return (out, false);
                }
                out.push(p.display().to_string());
            }
        }
    }
    out.sort();
    (out, true)
}

/// The most bytes of a file read again for `changed`: one longer, or not a regular file now
/// (a FIFO would block), has changed.
const CHANGED_READ_MAX: u64 = 64 << 20;

/// Each of `files` (a path and its sha256, `None` for absent) whose contents on disk differ now.
fn changed(files: &[(String, Option<String>)]) -> Vec<String> {
    let hash = |b: &[u8]| lang::digest::to_hex(&lang::digest::sha256(b));
    let mut out: Vec<String> = Vec::new();
    for (path, h) in files {
        if read_regular(path.as_ref(), CHANGED_READ_MAX, false)
            .ok()
            .map(|b| hash(&b))
            != *h
            && !out.contains(path)
        {
            out.push(path.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{changed, loosens_when_removed, percent, unified, BLIND_SPOTS, GRANT_FLAGS, NO_BLIND_SPOT};

    /// RV7: each flag of a grants file is a grant (or a grant's modifier), loosens when removed,
    /// or is neither; a new flag must be placed.
    #[test]
    fn every_grants_file_flag_is_classified() {
        // Removing each of these narrows: `--listen` (the program no longer serves), `--ws-origin`
        // (fewer origins may open a WebSocket, the server's own host still may).
        let neither = ["--listen", "--ws-origin"];
        for f in crate::RUN_FLAGS {
            let places = [GRANT_FLAGS.contains(&f), loosens_when_removed(f), neither.contains(&f)];
            assert_eq!(
                places.iter().filter(|p| **p).count(),
                1,
                "{f}: a grant, loosens when removed, or neither"
            );
        }
    }

    #[test]
    fn a_file_changed_after_it_was_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.kio"), dir.path().join("b.md"));
        std::fs::write(&a, "fn main() {}\n").unwrap();
        let hash = |t: &str| Some(lang::digest::to_hex(&lang::digest::sha256(t.as_bytes())));
        let a = a.display().to_string();
        let b = b.display().to_string();
        let files = [(a.clone(), hash("fn main() {}\n")), (b.clone(), None)];
        assert_eq!(changed(&files), Vec::<String>::new());
        std::fs::write(&a, "fn main() { }\n").unwrap();
        std::fs::write(&b, "now here\n").unwrap();
        assert_eq!(changed(&files), [a, b]);
    }

    /// A new caps.wit method fails here until it is given a blind spot or none.
    #[test]
    fn every_capability_method_is_classified() {
        for cap in lang::CapTable::v0().caps {
            for (m, _, _) in &cap.methods {
                let blind = BLIND_SPOTS
                    .iter()
                    .any(|(t, ms, _)| *t == cap.name && (ms.is_empty() || ms.contains(&m.as_str())));
                let none = NO_BLIND_SPOT
                    .iter()
                    .any(|(t, ms)| *t == cap.name && ms.contains(&m.as_str()));
                assert!(
                    blind != none,
                    "{}.{m}: in BLIND_SPOTS {blind}, in NO_BLIND_SPOT {none}",
                    cap.name
                );
            }
        }
    }

    #[test]
    fn percent_rounds_away_from_zero() {
        assert_eq!(percent(168702, 172079), "+2.01%");
        assert_eq!(percent(100, 102), "+2.00%");
        assert_eq!(percent(100, 50), "-50.00%");
        assert_eq!(percent(7, 7), "+0.00%");
        assert_eq!(percent(0, 3), "new");
    }

    #[test]
    fn unified_diff_ranges() {
        assert_eq!(unified("a\n", "a\n"), Ok(vec![]));
        assert_eq!(unified("", "a\n").unwrap(), ["@@ -0,0 +1 @@", "+a"]);
        assert_eq!(unified("a\nb\n", "b\n").unwrap(), ["@@ -1,2 +1 @@", "-a", " b"]);
        assert_eq!(
            unified("a\nb\nc\n", "a\nc\n").unwrap(),
            ["@@ -1,3 +1,2 @@", " a", "-b", " c"]
        );
        let err = unified(&"x\n".repeat(3000), &"y\n".repeat(3000)).unwrap_err();
        assert!(err.starts_with("3000 and 3000 changed lines are too many"), "{err}");
    }
}
