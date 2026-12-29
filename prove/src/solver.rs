//! The solver run (contracts.md 3.2, H80): one obligation's query to the pinned z3 (prove/SOLVER)
//! as a child process. Only the binary whose sha256 is this platform's pin runs, from a private
//! copy of the bytes that were hashed. The query goes on stdin, the environment is cleared, memory
//! is capped and z3's deterministic resource count (`rlimit`), one value for every obligation,
//! decides `unknown`; a wall cap only stops a child that hangs. `Unsat` needs the first line
//! exactly `unsat` and a clean exit. A query that spends `rlimit` is asked once more, the same
//! text under `(check-sat-using (then simplify smt))` and the same `rlimit` (H96).

use crate::{Kind, Name, Obligation, Source};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const SOLVER: &str = include_str!("../SOLVER");
const MEMORY_MB: u32 = 512;
/// Kills a child that runs past it: `Unknown("wall cap")`. Far above what `rlimit` allows on a
/// slow machine, so `rlimit`, not the machine, decides `unknown`.
pub const WALL: Duration = Duration::from_secs(60);
/// `Unknown`'s reason when z3 exits 101, its status at the `-memory` cap (`MEMORY_MB`).
pub const OUT_OF_MEMORY: &str = "the solver ran out of its 512 MB memory";
/// The fix for either of `find`'s errors.
pub const FIND_HINT: &str = "tools/install-z3.sh, or --solver PATH";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Solver {
    /// Where it was found.
    pub path: PathBuf,
    pub version: String,
    /// Hex sha256 of the binary at `path`: this platform's pin.
    pub binary_sha256: String,
    /// The bytes hashed, in a private file: what every run executes.
    exe: Arc<Exe>,
}

/// A private copy of the verified binary, in a 0700 directory of its own, removed on drop.
#[derive(Debug, PartialEq, Eq)]
struct Exe {
    /// `None` for `unpinned`'s, which is not a copy.
    dir: Option<PathBuf>,
    path: PathBuf,
}

impl Drop for Exe {
    fn drop(&mut self) {
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Exe {
    fn new(bytes: &[u8]) -> std::io::Result<Exe> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("kio-z3-{}-{nanos}-{n}", std::process::id()));
        // `create`, not `create_all`: a directory already there (planted) is an error.
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let exe = Exe {
            path: dir.join("z3"),
            dir: Some(dir),
        };
        let mut f = (std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700)).open(&exe.path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(exe)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Unsat,
    /// The model's values of the parameters the query names, by path (`q.max_backoff_ms`).
    Sat(Vec<(String, String)>),
    /// Why: `wall cap`, `rlimit N reached`, z3's own reason, or the first line it printed.
    Unknown(String),
}

/// How z3 was asked when it answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// `(check-sat)`.
    Plain,
    /// `(check-sat-using (then simplify smt))`, after `(check-sat)` spent `rlimit`.
    Simplify,
}

impl Strategy {
    pub fn word(self) -> &'static str {
        match self {
            Strategy::Plain => "plain",
            Strategy::Simplify => "simplify",
        }
    }
}

/// One run: the answer, a `Vacuity` query's unsat core (as `Obligation::blame` entries) and the
/// resource count z3 reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub answer: Answer,
    pub core: Vec<Source>,
    /// The `(check-sat)` run's count.
    pub rlimit: Option<u64>,
    /// `Simplify` when the second attempt answered `sat` or `unsat`.
    pub strategy: Strategy,
    /// The second attempt's count, when it ran (its answer `unknown` included).
    pub simplify_rlimit: Option<u64>,
    /// On `Sat`: the value the model gives each call result the query names (`Name::Call`), as
    /// `(callee, value)` in `Obligation::names` order, in kio's spelling.
    pub calls: Vec<(String, String)>,
    /// On `Sat`: the value the model gives each loop head or next-state value the query names
    /// (`Name::Head`, `Name::Next`, H102), in `Obligation::names` order, in kio's spelling.
    pub state: Vec<(Name, String)>,
}

fn pinned(key: &str) -> &'static str {
    SOLVER
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("prove/SOLVER has no `{key}` line"))
        .trim()
}

/// The pinned z3 release, `4.15.3`.
pub fn version() -> &'static str {
    pinned("z3")
}

/// The resource limit every obligation runs under.
pub fn rlimit() -> u64 {
    pinned("rlimit").parse().expect("prove/SOLVER's rlimit is a number")
}

/// This platform's pinned binary sha256 (prove/SOLVER's `sha256` line for its release asset);
/// `None` where kio pins no build.
pub fn pinned_sha256() -> Option<&'static str> {
    let asset = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "arm64-osx"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x64-glibc"
    } else {
        return None;
    };
    SOLVER.lines().filter_map(|l| l.strip_prefix("sha256 ")).find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        (w.len() == 3 && w[0].starts_with(asset)).then_some(w[2])
    })
}

/// The solver at `path` (a name without `/` looked up on `PATH` as a shell does, then in the
/// current directory as before), else `z3` on `PATH`; its bytes must hash to this platform's pin, and
/// every run executes a private copy of those bytes. Nothing found is never run before it is
/// verified. An `Err` is the message (`no solver: ..` when none is found, else why the one found
/// is refused); `FIND_HINT` is its fix.
pub fn find(path: Option<&Path>) -> Result<Solver, String> {
    let v = version();
    let on_path = |name: &Path| {
        std::env::var_os("PATH")
            .and_then(|dirs| std::env::split_paths(&dirs).map(|d| d.join(name)).find(|p| p.is_file()))
    };
    let path = match path {
        Some(p) if !p.as_os_str().is_empty() && !p.as_os_str().as_encoded_bytes().contains(&b'/') => {
            (on_path(p).or_else(|| p.is_file().then(|| p.to_path_buf()))).ok_or_else(|| {
                format!(
                    "no solver: z3 {v} not found as {} on PATH or in the current directory",
                    p.display()
                )
            })?
        }
        Some(p) if p.is_file() => p.to_path_buf(),
        Some(p) => return Err(format!("no solver: z3 {v} not found at {}", p.display())),
        None => on_path(Path::new("z3")).ok_or_else(|| format!("no solver: z3 {v} not found"))?,
    };
    let bytes = std::fs::read(&path).map_err(|e| format!("no solver: cannot read {}: {e}", path.display()))?;
    let found: String = lang::digest::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let Some(pin) = pinned_sha256() else {
        return Err(format!(
            "kio pins no z3 build for this platform, so {} cannot be checked",
            path.display()
        ));
    };
    if found != pin {
        return Err(format!(
            "{} is not the pinned z3 {v} build (sha256 {found}, pinned {pin})",
            path.display()
        ));
    }
    let exe = Exe::new(&bytes).map_err(|e| format!("no solver: cannot copy {}: {e}", path.display()))?;
    Ok(Solver {
        path,
        version: v.to_string(),
        binary_sha256: found,
        exe: Arc::new(exe),
    })
}

/// A solver run as it is, without the pin: for prove's own tests of how output becomes an answer
/// (fake solvers). The host uses `find` only.
#[doc(hidden)]
pub fn unpinned(path: &Path) -> Solver {
    Solver {
        path: path.to_path_buf(),
        version: version().to_string(),
        binary_sha256: String::new(),
        exe: Arc::new(Exe {
            dir: None,
            path: path.to_path_buf(),
        }),
    }
}

/// `o`'s answer under resource limit `rlimit`.
pub fn solve(s: &Solver, o: &Obligation, rlimit: u64) -> Answer {
    run(s, o, rlimit).answer
}

/// `solve`, with the unsat core and the resource count.
pub fn run(s: &Solver, o: &Obligation, rlimit: u64) -> Run {
    run_capped(s, o, rlimit, WALL)
}

/// `run` under wall cap `wall` (each attempt's). When `(check-sat)` spends `rlimit`, the second
/// attempt's `sat` or `unsat` is the answer, read as the first's would be; its `unknown` keeps
/// the first reason. Only the `check-sat` line differs, so the query's meaning is the same.
#[doc(hidden)]
pub fn run_capped(s: &Solver, o: &Obligation, rlimit: u64, wall: Duration) -> Run {
    let first = attempt(s, o, &o.query, rlimit, wall);
    if first.answer != Answer::Unknown(format!("rlimit {rlimit} reached")) {
        return first;
    }
    let Some(head) = o.query.strip_suffix(PLAIN) else {
        return first;
    };
    let second = attempt(s, o, &format!("{head}{SIMPLIFY}"), rlimit, wall);
    match second.answer {
        Answer::Sat(_) | Answer::Unsat => Run {
            rlimit: first.rlimit,
            strategy: Strategy::Simplify,
            simplify_rlimit: second.rlimit,
            ..second
        },
        Answer::Unknown(_) => Run {
            simplify_rlimit: second.rlimit,
            ..first
        },
    }
}

const PLAIN: &str = "(check-sat)\n";
const SIMPLIFY: &str = "(check-sat-using (then simplify smt))\n";

/// One z3 child on `query`, `o`'s text or its second attempt's.
fn attempt(s: &Solver, o: &Obligation, query: &str, rlimit: u64, wall: Duration) -> Run {
    let unknown = |why: String| Run {
        answer: Answer::Unknown(why),
        core: Vec::new(),
        rlimit: None,
        strategy: Strategy::Plain,
        simplify_rlimit: None,
        calls: Vec::new(),
        state: Vec::new(),
    };
    let child = Command::new(&s.exe.path)
        .env_clear()
        .args([
            "-in",
            "-smt2",
            &format!("-memory:{MEMORY_MB}"),
            &format!("rlimit={rlimit}"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return unknown(format!("cannot run {}: {e}", s.path.display())),
    };
    // Threads write stdin and read stdout, so a child that neither reads nor exits cannot block
    // the wall cap; a killed child's grandchildren may hold the pipes, so they are never joined.
    let (to_child, commands) = mpsc::channel::<String>();
    let mut stdin = child.stdin.take().expect("piped");
    std::thread::spawn(move || {
        for c in commands {
            if stdin.write_all(c.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                return;
            }
        }
    });
    let (lines_tx, lines) = mpsc::channel::<String>();
    let stdout = child.stdout.take().expect("piped");
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines() {
            let Ok(l) = l else { return };
            if lines_tx.send(l).is_err() {
                return;
            }
        }
    });
    let deadline = Instant::now() + wall;
    let next = || lines.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    let _ = to_child.send(query.to_string());
    let first = match next() {
        Ok(l) => Some(l),
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            let _ = child.wait();
            return unknown("wall cap".into());
        }
    };
    let first = first.unwrap_or_default();
    let vacuity = o.kind == Kind::Vacuity;
    let results: Vec<&str> = (o.names.iter())
        .filter(|(_, n)| matches!(n, Name::Call(_) | Name::Head { .. } | Name::Next { .. }))
        .map(|(g, _)| g.as_str())
        .collect();
    let ask = match first.as_str() {
        "sat" if !vacuity && !results.is_empty() => format!("(get-model)\n(get-value ({}))\n", results.join(" ")),
        "sat" if !vacuity => "(get-model)\n".into(),
        "unsat" if vacuity => "(get-unsat-core)\n".into(),
        "unknown" => "(get-info :reason-unknown)\n".into(),
        _ => String::new(),
    };
    if matches!(first.as_str(), "sat" | "unsat" | "unknown") {
        let _ = to_child.send(format!("{ask}(get-info :rlimit)\n"));
    }
    drop(to_child);
    let mut rest = String::new();
    loop {
        match next() {
            Ok(l) => {
                rest.push_str(&l);
                rest.push('\n');
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                return unknown("wall cap".into());
            }
        }
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    match status {
        None => return unknown("wall cap".into()),
        Some(st) if st.code() == Some(101) => return unknown(OUT_OF_MEMORY.into()),
        Some(st) if !st.success() => return unknown(format!("the solver failed ({st}): {first}")),
        Some(_) => {}
    }
    let replies = parse(&rest);
    let count = replies.iter().find_map(|x| match x {
        Sx::List(xs) if xs.len() == 2 && xs[0] == Sx::Atom(":rlimit".into()) => match &xs[1] {
            Sx::Atom(n) => n.parse().ok(),
            _ => None,
        },
        _ => None,
    });
    let mut core = Vec::new();
    let mut calls = Vec::new();
    let mut state = Vec::new();
    let answer = match first.as_str() {
        "unsat" => {
            if vacuity {
                if let Some(Sx::List(names)) = replies.first() {
                    for n in names {
                        let k = match n {
                            Sx::Atom(a) => a.strip_prefix('n').and_then(|k| k.parse::<usize>().ok()),
                            _ => None,
                        };
                        core.extend(k.and_then(|k| o.blame.get(k)).cloned());
                    }
                }
            }
            Answer::Unsat
        }
        "sat" if vacuity => Answer::Sat(Vec::new()),
        "sat" => {
            calls = call_values(o, &replies);
            state = state_values(o, &replies);
            Answer::Sat(model(o, replies.first()))
        }
        "unknown" => {
            let why = replies.iter().find_map(|x| match x {
                Sx::List(xs) if xs.len() == 2 && xs[0] == Sx::Atom(":reason-unknown".into()) => Some(xs[1].text()),
                _ => None,
            });
            // z3 words a spent resource limit by where it stopped (`canceled`, `max. resource
            // limit exceeded`).
            Answer::Unknown(match why {
                _ if count >= Some(rlimit) => format!("rlimit {rlimit} reached"),
                Some(w) => w,
                None => "unknown".into(),
            })
        }
        _ => Answer::Unknown(first),
    };
    Run {
        answer,
        core,
        rlimit: count,
        strategy: Strategy::Plain,
        simplify_rlimit: None,
        calls,
        state,
    }
}

/// The `(get-value ..)` reply's value of each call result, as `(callee, value)`.
fn call_values(o: &Obligation, replies: &[Sx]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (gen, name) in &o.names {
        let Name::Call(callee) = name else { continue };
        let v = replies.iter().find_map(|r| match r {
            Sx::List(pairs) => pairs.iter().find_map(|p| match p {
                Sx::List(xs) if xs.len() == 2 && xs[0] == Sx::Atom(gen.clone()) => Some(&xs[1]),
                _ => None,
            }),
            _ => None,
        });
        if let Some(v) = v {
            out.push((callee.clone(), value(o, v)));
        }
    }
    out
}

/// The `(get-value ..)` reply's value of each loop head and next-state value (H102).
fn state_values(o: &Obligation, replies: &[Sx]) -> Vec<(Name, String)> {
    let mut out = Vec::new();
    for (gen, name) in &o.names {
        if !matches!(name, Name::Head { .. } | Name::Next { .. }) {
            continue;
        }
        let v = replies.iter().find_map(|r| match r {
            Sx::List(pairs) => pairs.iter().find_map(|p| match p {
                Sx::List(xs) if xs.len() == 2 && xs[0] == Sx::Atom(gen.clone()) => Some(&xs[1]),
                _ => None,
            }),
            _ => None,
        });
        if let Some(v) = v {
            out.push((name.clone(), value(o, v)));
        }
    }
    out
}

/// An S-expression of z3's output.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sx {
    Atom(String),
    List(Vec<Sx>),
}

impl Sx {
    /// The text, with a string atom's quotes removed.
    fn text(&self) -> String {
        match self {
            Sx::Atom(a) => match a.strip_prefix('"').and_then(|a| a.strip_suffix('"')) {
                Some(s) => s.replace("\"\"", "\""),
                None => a.clone(),
            },
            Sx::List(xs) => format!("({})", xs.iter().map(Sx::text).collect::<Vec<_>>().join(" ")),
        }
    }
}

/// A sequence value's elements: `(as seq.empty ..)`, `(seq.unit x)`, `(seq.++ ..)` of those.
fn elements(v: &Sx) -> Option<Vec<Sx>> {
    let Sx::List(xs) = v else { return None };
    match xs.as_slice() {
        [Sx::Atom(a), Sx::Atom(e), _] if a == "as" && e == "seq.empty" => Some(Vec::new()),
        [Sx::Atom(u), x] if u == "seq.unit" => Some(vec![x.clone()]),
        [Sx::Atom(c), parts @ ..] if c == "seq.++" => {
            let mut out = Vec::new();
            for p in parts {
                out.extend(elements(p)?);
            }
            Some(out)
        }
        _ => None,
    }
}

/// The characters of z3's string literal `a` (quoted), as codes: SMT-LIB 2.6's `""` for a quote
/// and `\u{h..}` or `\uhhhh` escapes; any other character, a backslash included, as itself.
fn codes(a: &str) -> Vec<u32> {
    let inner: Vec<char> = a[1..a.len().saturating_sub(1).max(1)].chars().collect();
    let hex = |cs: &[char]| -> Option<u32> {
        let t: String = cs.iter().collect();
        (!t.is_empty() && cs.iter().all(|c| c.is_ascii_hexdigit())).then(|| u32::from_str_radix(&t, 16).ok())?
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < inner.len() {
        let c = inner[i];
        if c == '"' && inner.get(i + 1) == Some(&'"') {
            out.push('"' as u32);
            i += 2;
            continue;
        }
        if c == '\\' && inner.get(i + 1) == Some(&'u') {
            if inner.get(i + 2) == Some(&'{') {
                if let Some(end) = (i + 3..inner.len().min(i + 9)).find(|&j| inner[j] == '}') {
                    if let Some(n) = hex(&inner[i + 3..end]).filter(|_| end - i - 3 <= 5) {
                        out.push(n);
                        i = end + 1;
                        continue;
                    }
                }
            } else if i + 6 <= inner.len() {
                if let Some(n) = hex(&inner[i + 2..i + 6]) {
                    out.push(n);
                    i += 6;
                    continue;
                }
            }
        }
        out.push(c as u32);
        i += 1;
    }
    out
}

/// The top-level S-expressions of `text`; an unbalanced tail is dropped.
fn parse(text: &str) -> Vec<Sx> {
    let mut stack: Vec<Vec<Sx>> = vec![Vec::new()];
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '(' => stack.push(Vec::new()),
            ')' => {
                if stack.len() > 1 {
                    let l = stack.pop().expect("open");
                    stack.last_mut().expect("top").push(Sx::List(l));
                }
            }
            c if c.is_whitespace() => {}
            '"' | '|' => {
                let mut end = text.len();
                while let Some((j, d)) = chars.next() {
                    if d == c {
                        // `""` inside a string is a quote.
                        if c == '"' && chars.peek().map(|p| p.1) == Some('"') {
                            chars.next();
                            continue;
                        }
                        end = j + 1;
                        break;
                    }
                }
                stack.last_mut().expect("top").push(Sx::Atom(text[i..end].to_string()));
            }
            _ => {
                let mut end = text.len();
                while let Some(&(j, d)) = chars.peek() {
                    if d == '(' || d == ')' || d.is_whitespace() {
                        end = j;
                        break;
                    }
                    chars.next();
                }
                stack.last_mut().expect("top").push(Sx::Atom(text[i..end].to_string()));
            }
        }
    }
    stack.swap_remove(0)
}

/// The model's value of each parameter the query names, in `o.names` order; a struct is
/// spread into its fields' paths.
fn model(o: &Obligation, m: Option<&Sx>) -> Vec<(String, String)> {
    let Some(Sx::List(defs)) = m else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (gen, name) in &o.names {
        let Name::Param(p) = name else { continue };
        let value = defs.iter().find_map(|d| match d {
            Sx::List(xs)
                if xs.len() == 5 && xs[0] == Sx::Atom("define-fun".into()) && xs[1] == Sx::Atom(gen.clone()) =>
            {
                Some(&xs[4])
            }
            _ => None,
        });
        if let Some(v) = value {
            spread(o, p.clone(), v, &mut out);
        }
    }
    out
}

fn ctor<'a>(o: &'a Obligation, x: &Sx) -> Option<&'a Name> {
    let Sx::Atom(a) = x else { return None };
    o.names
        .iter()
        .find(|(g, n)| g == a && matches!(n, Name::Struct { .. } | Name::Variant(_)))
        .map(|(_, n)| n)
}

fn spread(o: &Obligation, path: String, v: &Sx, out: &mut Vec<(String, String)>) {
    if let Sx::List(xs) = v {
        if let Some(Name::Struct { fields, .. }) = xs.first().and_then(|c| ctor(o, c)) {
            if fields.len() + 1 == xs.len() {
                for (f, x) in fields.iter().zip(&xs[1..]) {
                    spread(o, format!("{path}.{f}"), x, out);
                }
                return;
            }
        }
    }
    out.push((path, value(o, v)));
}

/// A model value in kio's terms: `-5`, `Some(3)`, `Job { id: 1, .. }`, `[1, 2]`, a string as
/// `"..."` with each character outside printable ASCII (and `"`, `\`) as `\u{..}` of its code
/// (which the host reads as a byte, and refuses past 255); an opaque value as z3 printed it.
fn value(o: &Obligation, v: &Sx) -> String {
    let show = |xs: &[Sx]| xs.iter().map(|x| value(o, x)).collect::<Vec<_>>();
    if let Some(xs) = elements(v) {
        return format!("[{}]", show(&xs).join(", "));
    }
    match v {
        Sx::Atom(a) if a.starts_with('"') => {
            let mut out = String::from("\"");
            for c in codes(a) {
                match char::from_u32(c) {
                    Some(ch @ ' '..='~') if ch != '"' && ch != '\\' => out.push(ch),
                    _ => out.push_str(&format!("\\u{{{c:x}}}")),
                }
            }
            out.push('"');
            out
        }
        Sx::Atom(_) => match ctor(o, v) {
            Some(Name::Variant(n)) => n.clone(),
            Some(Name::Struct { name, .. }) => format!("{name} {{}}"),
            _ => v.text(),
        },
        Sx::List(xs) => match xs.as_slice() {
            [Sx::Atom(m), Sx::Atom(n)] if m == "-" && n.bytes().all(|b| b.is_ascii_digit()) => format!("-{n}"),
            [Sx::Atom(a), x, _] if a == "as" => value(o, x),
            [c, args @ ..] => match ctor(o, c) {
                Some(Name::Variant(n)) => format!("{n}({})", show(args).join(", ")),
                Some(Name::Struct { name, fields }) => {
                    let fs: Vec<String> = fields
                        .iter()
                        .zip(show(args))
                        .map(|(f, x)| format!("{f}: {x}"))
                        .collect();
                    format!("{name} {{ {} }}", fs.join(", "))
                }
                _ => v.text(),
            },
            [] => v.text(),
        },
    }
}
