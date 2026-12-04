//! `kio.deps` (PK1): beside the root, one line per module loaded from elsewhere, `NAME  PATH
//! sha256:HEX`, PATH relative to the file. A module listed is read from PATH and must have that
//! hash; `kio deps pin` is the only writer.
use super::*;
use std::collections::HashMap;
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

/// A dependency line: its 1-based number, the module's name, its path as written, and its pinned
/// sha256 (hex; `None` until pinned).
pub(crate) struct Line {
    pub(crate) at: usize,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) hash: Option<String>,
}

/// `kio.deps` beside a root: its lines, and the path and identity of the file read (`None` when
/// there is none, which is the same as an empty one).
pub(crate) type Pins = (Vec<Line>, Option<(PathBuf, FileId)>);

const FORM: &str =
    "write `NAME  PATH  sha256:HEX`: NAME a module name, PATH relative to kio.deps; `kio deps pin` writes the hash";

/// `kio.deps` in `dir` (the root's directory), read and parsed.
pub(crate) fn read(dir: &Path) -> Result<Pins, i32> {
    let path = dir.join("kio.deps");
    let shown = path.display().to_string();
    match kio_host::read_source(&path) {
        Ok((text, id)) => Ok((parse(&text, &shown).map_err(|e| error("deps", &e))?, Some((path, id)))),
        Err(e) if e.kind() == NotFound => Ok((vec![], None)),
        Err(e) => Err(error("deps", &cannot_read(&shown, &e))),
    }
}

/// A dependency's change: its name, old hash, new hash (`None` where absent), and the module
/// that declares it (L43: `new`'s, else `old`'s; `None` for the root's own).
pub(crate) type Change = (String, Option<String>, Option<String>, Option<String>);

/// Each dependency whose hash differs between `old` and `new`, by name.
pub(crate) fn changes(old: &[kio_host::Dep], new: &[kio_host::Dep]) -> Vec<Change> {
    let find = |deps: &[kio_host::Dep], name: &str| deps.iter().find(|d| d.name == name).cloned();
    let mut names: Vec<&str> = old.iter().chain(new).map(|d| d.name.as_str()).collect();
    names.sort();
    names.dedup();
    (names.into_iter())
        .map(|name| (find(old, name), find(new, name), name.to_string()))
        .filter(|(o, n, _)| o.as_ref().map(|d| &d.sha256) != n.as_ref().map(|d| &d.sha256))
        .map(|(o, n, name)| {
            let via = n.as_ref().or(o.as_ref()).and_then(|d| d.via.clone());
            (name, o.map(|d| d.sha256), n.map(|d| d.sha256), via)
        })
        .collect()
}

/// ` (via m)` for a dependency module `m` declares, empty for the root's own.
pub(crate) fn via(m: &Option<String>) -> String {
    m.as_ref().map_or(String::new(), |m| format!(" (via {m})"))
}

/// A path `kio.deps` may not hold: absolute, a drive letter, or home-relative.
fn absolute(p: &str) -> bool {
    let b = p.as_bytes();
    Path::new(p).is_absolute()
        || p.starts_with('~')
        || p.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// `p` relative to the directory of the file `shown`, when both exist under a common ancestor;
/// else a generic example.
fn relative_example(p: &str, shown: &str) -> String {
    let base = Path::new(shown)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if let (Ok(base), Ok(target)) = (std::fs::canonicalize(base), std::fs::canonicalize(p)) {
        let (b, t): (Vec<_>, Vec<_>) = (base.components().collect(), target.components().collect());
        let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
        if common > 1 {
            let mut out: Vec<String> = vec!["..".into(); b.len() - common];
            out.extend(t[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
            return out.join("/");
        }
    }
    "../csrf/csrf.kio".into()
}

/// The dependency lines of `text`, the file `shown`: `#` comments and blank lines skipped,
/// fields split on runs of spaces or tabs. A malformed or repeated line is an error.
pub(crate) fn parse(text: &str, shown: &str) -> Result<Vec<Line>, String> {
    let mut lines: Vec<Line> = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, l) in text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())) {
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(c) = l.chars().find(|c| invisible(*c)) {
            return Err(format!(
                "{shown}:{i}: the line holds U+{:04X}, an invisible or bidirectional character\n  hint: name the module and its file in characters that show as they are",
                c as u32
            ));
        }
        let f: Vec<&str> = l.split([' ', '\t']).filter(|f| !f.is_empty()).collect();
        if let Some(p) = f.get(1).filter(|p| is_ident(f[0]) && f.len() <= 3 && absolute(p)) {
            return Err(format!(
                "{shown}:{i}: `{}` is absolute: kio.deps paths are relative to the kio.deps file\n  hint: write it relative, e.g. `{}`",
                kio_host::escape_line(p),
                relative_example(p, shown)
            ));
        }
        let hex = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let hash = match f.get(2) {
            None => Some(None),
            Some(h) => h
                .strip_prefix("sha256:")
                .filter(|h| hex(h))
                .map(|h| Some(h.to_string())),
        };
        // PATH relative, so kio.deps reads the same on every checkout; nothing that could reach
        // the terminal raw.
        let plain =
            !f.iter().any(|x| x.chars().any(char::is_control)) && f.get(1).is_some_and(|p| !Path::new(p).is_absolute());
        let (Some(hash), true) = (hash, f.len() >= 2 && f.len() <= 3 && is_ident(f[0]) && plain) else {
            let l = kio_host::escape_line(l);
            return Err(format!("{shown}:{i}: `{l}` is not a dependency line\n  hint: {FORM}"));
        };
        if let Some(first) = lines.iter().find(|d| d.name == f[0]) {
            return Err(format!(
                "{shown}:{i}: `{}` is listed twice (also line {})\n  hint: keep one line per module",
                f[0], first.at
            ));
        }
        let (name, path) = (f[0].to_string(), f[1].to_string());
        lines.push(Line {
            at: i,
            name,
            path,
            hash,
        });
    }
    Ok(lines)
}

/// A format character a path could hide behind: zero-width, direction marks and overrides, the
/// line and paragraph separators, word joiners and invisible operators, the byte-order mark.
fn invisible(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{180e}')
}

/// Read the module `line` lists into `prog`, for the `mod` line at `at` (file index, byte span):
/// from its path, relative to `dir` (the root's, where `kio.deps` is), and only if its contents
/// have the pinned hash. The bytes hashed are the bytes compiled. An error is shown at `at`.
/// `via`: the module that declared it, `None` for the root (L43).
pub(crate) fn load(
    prog: &mut Program,
    dir: &Path,
    line: &Line,
    (in_file, span): (usize, (usize, usize)),
    via: Option<String>,
) -> Result<(), i32> {
    let (shown, at, name) = (dir.join("kio.deps").display().to_string(), line.at, &line.name);
    let root = &prog.files[0].0;
    let pin = format!("`kio deps pin {root}`");
    let file = Path::new(root)
        .file_name()
        .map_or(root.clone(), |f| f.to_string_lossy().into());
    let err = |prog: &Program, msg: String| {
        let (message, hint) = match msg.split_once("\n  hint: ") {
            Some((m, h)) => (m.to_string(), Some(h.to_string())),
            None => (msg, None),
        };
        let (start, end) = (span.0 as u32, span.1 as u32);
        print_diags(
            prog,
            vec![Diag {
                start,
                end,
                message,
                hint,
                file: in_file as u32,
                sides: None,
                call_site: None,
            }],
            "deps",
        );
        Err(2)
    };
    if dir.join(format!("{name}.kio")).symlink_metadata().is_ok() {
        return err(
            prog,
            format!("`{name}` is in {shown}:{at} and beside {file}\n  hint: delete one"),
        );
    }
    let Some(pinned) = &line.hash else {
        return err(
            prog,
            format!("`{name}` has no hash in {shown}:{at}\n  hint: review it, then {pin}"),
        );
    };
    let path = dir.join(&line.path);
    let (src, id) = match kio_host::read_source(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == NotFound => {
            let hint = "a path in kio.deps is relative to the directory kio.deps is in";
            return err(
                prog,
                format!("{shown}:{at}: {} does not exist\n  hint: {hint}", line.path),
            );
        }
        Err(e) => return err(prog, format!("{shown}:{at}: {}", cannot_read(&line.path, &e))),
    };
    let found = sha256_hex(src.as_bytes());
    if found != *pinned {
        let (p, f) = (short(pinned), short(&found));
        return err(
            prog,
            format!(
                "{} does not match {shown}:{at} ({p} pinned, {f} found)\n  hint: review the change, then {pin}",
                line.path
            ),
        );
    }
    prog.files.push((format!("{name}.kio"), src));
    prog.paths.push(path);
    prog.ids.push(id);
    let (name, path) = (name.clone(), line.path.clone());
    prog.deps.push(kio_host::Dep {
        name,
        path,
        sha256: found,
        via,
    });
    Ok(())
}

/// `kio deps pin [ROOT.kio]`: rewrite each line's hash in `kio.deps` beside the root (`./kio.deps`
/// without one) from its file as it is now, keeping comments and order; then, given ROOT, append
/// a line for each name a loaded module declares that neither `kio.deps` nor the root's directory
/// supplies (L43, `closure`). Print each line changed or added, and each note.
pub(crate) fn pin(root: Option<&str>) -> i32 {
    let dir = root.map_or("".as_ref(), |r| Path::new(r).parent().unwrap_or("".as_ref()));
    let path = dir.join("kio.deps");
    let shown = path.display().to_string();
    let text = match kio_host::read_source(&path) {
        Ok((t, _)) => t,
        Err(e) => return fail(format!("{shown}: cannot read: {e}\n  hint: create it beside the root, a line `NAME  PATH` per module; `kio deps pin` adds the hashes")),
    };
    let p = match plan(dir, &text, root, &Scope::default()) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if p.changed.is_empty() {
        p.notes.iter().for_each(|n| println!("{n}"));
        println!("nothing changed");
        return 0;
    }
    if let Err(e) = std::fs::write(&path, &p.text) {
        return fail(format!("{shown}: cannot write: {e}"));
    }
    (p.changed.iter().map(|(n, c)| format!("{n}  {c}")))
        .chain(p.notes.iter().cloned())
        .for_each(|c| println!("{c}"));
    0
}

/// Where `plan` may read. `inside`: the directory every path it follows must stay in, canonical
/// and as shown (`repin`'s DIR); a path leaving it is reported, not read. `overlay`: `kio.deps`
/// texts by file identity, read in place of the files (`repin`'s pending writes).
#[derive(Default)]
struct Scope {
    inside: Option<(PathBuf, String)>,
    overlay: HashMap<FileId, String>,
}

impl Scope {
    /// Whether `path` stays inside, symlinks followed (a path that does not exist, by its parent).
    fn follows(&self, path: &Path) -> bool {
        let Some((root, _)) = &self.inside else { return true };
        let real = std::fs::canonicalize(path)
            .or_else(|_| std::fs::canonicalize(path.parent().unwrap_or("".as_ref())).map(|d| d.join("x")));
        real.map_or(true, |p| p.starts_with(root))
    }

    /// The `kio.deps` at `path`: the overlay's text, else the file's (`None` when there is none).
    fn deps_text(&self, path: &Path) -> Result<Option<String>, String> {
        let pending = kio_host::path_id(path).ok().and_then(|id| self.overlay.get(&id));
        match pending {
            Some(t) => Ok(Some(t.clone())),
            None => Ok(read_if(path)?.map(|(t, _)| t)),
        }
    }
}

/// `kio.deps` re-pinned for a root (`pin`'s work, nothing written): its new text, each line
/// changed or added (the name, then `OLD -> NEW` or `added ..`), each note, and each line whose
/// path leaves the scope (kept as it is).
#[derive(Default)]
struct Plan {
    text: String,
    changed: Vec<(String, String)>,
    notes: Vec<String>,
    outside: Vec<String>,
}

/// `pin`'s work on `text`, the `kio.deps` in `dir`, for `root`, reading only what `scope` allows.
fn plan(dir: &Path, text: &str, root: Option<&str>, scope: &Scope) -> Result<Plan, String> {
    let shown = dir.join("kio.deps").display().to_string();
    let lines = parse(text, &shown)?;
    let (mut out, mut changed, mut pinned, mut outside) = (String::new(), Vec::new(), HashMap::new(), Vec::new());
    for (i, raw) in text.split_inclusive('\n').enumerate() {
        let Some(l) = lines.iter().find(|l| l.at == i + 1) else {
            out.push_str(raw);
            continue;
        };
        if let (false, Some((_, d))) = (scope.follows(&dir.join(&l.path)), &scope.inside) {
            outside.push(format!("{shown}:{}: {} leaves {d}; not followed", l.at, l.path));
            out.push_str(raw);
            continue;
        }
        // Read as `load` reads it: a file it would refuse is refused here.
        let (src, found) = match kio_host::read_source(&dir.join(&l.path)) {
            Ok((src, _)) => {
                let h = sha256_hex(src.as_bytes());
                (src, h)
            }
            Err(e) if e.kind() == NotFound => {
                return Err(format!(
                "{shown}:{}: {} does not exist\n  hint: a path in kio.deps is relative to the directory kio.deps is in",
                l.at, l.path
            ))
            }
            Err(e) => return Err(format!("{shown}:{}: {}", l.at, cannot_read(&l.path, &e))),
        };
        pinned.insert(l.name.clone(), (src, found.clone()));
        if l.hash.as_ref() == Some(&found) {
            out.push_str(raw);
            continue;
        }
        let body = raw.trim_end_matches(['\n', '\r']);
        match l.hash.as_ref().and_then(|h| body.rfind(h.as_str())) {
            Some(k) => out.extend([&body[..k], &found, &body[k + found.len()..]]),
            None => out.extend([body.trim_end(), "  sha256:", &found]),
        }
        out.push_str(&raw[body.len()..]);
        let old = l.hash.as_deref().map_or("none".into(), short);
        changed.push((l.name.clone(), format!("{old} -> {}", short(&found))));
    }
    let (added, notes) = match root {
        Some(r) => closure(r, dir, &lines, &pinned, scope)?,
        None => Default::default(),
    };
    // Lines end as the file's do.
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if !added.is_empty() && !out.is_empty() && !out.ends_with('\n') {
        out.push_str(nl);
    }
    for a in &added {
        if a.comment {
            out.push_str(&format!("# {}: declared by {}{nl}", a.name, a.by));
        }
        out.push_str(&format!("{}  {}  sha256:{}{nl}", a.name, a.path, a.hash));
        let what = format!("added {} {} (declared by {})", a.path, short(&a.hash), a.by);
        changed.push((a.name.clone(), what));
    }
    Ok(Plan {
        text: out,
        changed,
        notes,
        outside,
    })
}

/// A `kio.deps` `repin` found: its directory as shown and canonical, its identity, its text as read.
type Found = (PathBuf, PathBuf, FileId, String);

/// `kio deps repin DIR [--check]` (H63): every `kio.deps` under DIR re-pinned as `kio deps pin`
/// pins it for each `.kio` beside it, a library's before any file that pins it; a second pass
/// must change nothing. Prints `DIR/kio.deps: NAME OLD -> NEW` per change, then writes them
/// (`--check`: exit 1 instead). Writes only those files, and only once every one re-pinned.
pub(crate) fn repin(top: &str, check: bool) -> i32 {
    let root = match std::fs::canonicalize(top) {
        Ok(r) if r.is_dir() => r,
        Ok(_) => {
            return fail(format!(
                "{top} is not a directory\n  hint: `kio deps repin DIR` takes the directory to search"
            ))
        }
        Err(e) => return fail(format!("{top}: cannot read: {e}")),
    };
    let mut dirs = Vec::new();
    if let Err(e) = walk(Path::new(top), &mut dirs) {
        return fail(e);
    }
    let mut scope = Scope {
        inside: Some((root, top.to_string())),
        overlay: HashMap::new(),
    };
    let mut files: Vec<Found> = Vec::new();
    for d in dirs {
        let path = d.join("kio.deps");
        let (text, id) = match kio_host::read_source(&path) {
            Ok(r) => r,
            Err(e) => return fail(cannot_read(&path.display().to_string(), &e)),
        };
        let real = std::fs::canonicalize(&d).unwrap_or_else(|_| d.clone());
        scope.overlay.insert(id, text.clone());
        files.push((d, real, id, text));
    }
    let shown = |i: usize| files[i].0.join("kio.deps").display().to_string();
    // `needs[i]`: each other kio.deps whose directory holds a file that file i pins.
    let mut needs = vec![Vec::new(); files.len()];
    for (i, (d, _, _, text)) in files.iter().enumerate() {
        let lines = match parse(text, &shown(i)) {
            Ok(l) => l,
            Err(e) => return fail(e),
        };
        for l in lines.iter().filter(|l| scope.follows(&d.join(&l.path))) {
            let parent = d.join(&l.path).parent().and_then(|p| std::fs::canonicalize(p).ok());
            if let Some(j) = files
                .iter()
                .position(|f| Some(&f.1) == parent.as_ref())
                .filter(|j| *j != i)
            {
                needs[i].push(j);
            }
        }
    }
    let (order, cycles) = order(&needs);
    let cycle = |c: &Vec<usize>| {
        let names: Vec<String> = c.iter().chain(&c[..1]).map(|i| shown(*i)).collect();
        names.join(" -> ")
    };
    for c in &cycles {
        eprintln!("kio: note: {} pin each other; re-pinned in path order", cycle(c));
    }
    let first = match pass(&files, &order, &mut scope) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    // The proof it is stable: a second pass over the new texts changes nothing.
    let second = match pass(&files, &order, &mut scope) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if let Some((i, p)) = second.iter().find(|(_, p)| !p.changed.is_empty()) {
        let (name, what) = &p.changed[0];
        let hint = match cycles.iter().find(|c| c.contains(i)) {
            Some(c) => format!(
                "it is in the cycle {}; break the cycle, or pin it with `kio deps pin`",
                cycle(c)
            ),
            None => "the kio.deps it reads pin conflicting lines; pin it with `kio deps pin`, then repin".into(),
        };
        return fail(format!(
            "{}: a second pass still changes {name} {what}; nothing written\n  hint: {hint}",
            shown(*i)
        ));
    }
    let mut stale = false;
    for (i, p) in &first {
        p.outside.iter().for_each(|o| eprintln!("kio: warning: {o}"));
        for (name, what) in &p.changed {
            println!("{}: {name} {what}", shown(*i));
            stale = true;
        }
        p.notes.iter().for_each(|n| println!("{}: {n}", shown(*i)));
    }
    if check {
        return stale as i32;
    }
    for (i, p) in first.iter().filter(|(_, p)| !p.changed.is_empty()) {
        if let Err(e) = std::fs::write(files[*i].0.join("kio.deps"), &p.text) {
            return fail(format!("{}: cannot write: {e}", shown(*i)));
        }
    }
    0
}

/// Each directory under `dir` (itself included) holding a regular `kio.deps`, in path order;
/// symlinks, `target/` and dot-directories are skipped.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: cannot read: {e}", dir.display());
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    entries.sort_by_key(|e| e.file_name());
    let mut subdirs = Vec::new();
    for e in entries {
        let (name, kind) = (e.file_name(), e.file_type().map_err(err)?);
        let name = name.to_string_lossy();
        if kind.is_file() && name == "kio.deps" {
            out.push(dir.to_path_buf());
        } else if kind.is_dir() && !name.starts_with('.') && name != "target" {
            subdirs.push(e.path());
        }
    }
    subdirs.iter().try_for_each(|d| walk(d, out))
}

/// File indices ordered so each comes after those it `needs`, ties in path order; and each cycle
/// met, from its first file in path order, whose files are then placed in path order.
fn order(needs: &[Vec<usize>]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let (mut done, mut order, mut cycles) = (vec![false; needs.len()], Vec::new(), Vec::new());
    while order.len() < needs.len() {
        let ready = (0..needs.len()).find(|&i| !done[i] && needs[i].iter().all(|&j| done[j]));
        let next = ready.unwrap_or_else(|| {
            // Every file left waits on another left: follow the waits from the first to a repeat.
            let mut path = vec![(0..needs.len()).find(|&i| !done[i]).unwrap()];
            loop {
                let j = *needs[*path.last().unwrap()].iter().find(|&&j| !done[j]).unwrap();
                if let Some(k) = path.iter().position(|&p| p == j) {
                    let mut c = path.split_off(k);
                    let least = (0..c.len()).min_by_key(|&x| c[x]).unwrap();
                    c.rotate_left(least);
                    let first = c[0];
                    cycles.push(c);
                    return first;
                }
                path.push(j);
            }
        });
        done[next] = true;
        order.push(next);
    }
    (order, cycles)
}

/// One pass of `repin` in `order`: each file's text from the overlay, planned for each `.kio`
/// beside it in turn (rehashed only when there is none), its new text put back in the overlay.
fn pass(files: &[Found], order: &[usize], scope: &mut Scope) -> Result<Vec<(usize, Plan)>, String> {
    let mut plans = Vec::new();
    for &i in order {
        let (dir, _, id, _) = &files[i];
        let mut roots: Vec<String> = (std::fs::read_dir(dir)
            .map_err(|e| format!("{}: cannot read: {e}", dir.display()))?)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_string_lossy().ends_with(".kio"))
        .map(|e| dir.join(e.file_name()).display().to_string())
        .collect();
        roots.sort();
        let roots: Vec<Option<&str>> = match roots.is_empty() {
            true => vec![None],
            false => roots.iter().map(|r| Some(r.as_str())).collect(),
        };
        let mut all = Plan {
            text: scope.overlay[id].clone(),
            ..Plan::default()
        };
        for root in roots {
            let p = plan(dir, &all.text, root, scope)?;
            all.text = p.text;
            all.changed.extend(p.changed);
            for n in p.notes {
                if !all.notes.contains(&n) {
                    all.notes.push(n);
                }
            }
            for o in p.outside {
                if !all.outside.contains(&o) {
                    all.outside.push(o);
                }
            }
        }
        scope.overlay.insert(*id, all.text.clone());
        plans.push((i, all));
    }
    Ok(plans)
}

/// A line `pin` adds (L43): the name, its path relative to the root's `kio.deps`, its sha256, and
/// the module that declares it.
struct Added {
    name: String,
    path: String,
    hash: String,
    by: String,
    /// Whether to write `# NAME: declared by MODULE` (not when the root declares it too).
    comment: bool,
}

/// The modules ROOT loads, breadth-first as `with_modules` loads them, from the root's `kio.deps`
/// `lines` (their sources and hashes `pinned`) or beside the root in `dir`. A name neither
/// supplies, declared by a module, is resolved where that module is: its directory's `kio.deps`,
/// then `NAME.kio` beside it. Returns the lines to add and a note for each name a declaring
/// module's side pins otherwise than the program keeps. Reads nothing else.
fn closure(
    root: &str,
    dir: &Path,
    lines: &[Line],
    pinned: &HashMap<String, (String, String)>,
    scope: &Scope,
) -> Result<(Vec<Added>, Vec<String>), String> {
    let (src, _) = kio_host::read_source(root.as_ref()).map_err(|e| cannot_read(root, &e))?;
    let root_names: Vec<String> = mod_lines(&src).into_iter().map(|(x, _)| x).collect();
    // Each module: its name (`None`: the root), source, file as shown, directory relative to `dir`.
    let mut nodes: Vec<(Option<String>, String, PathBuf, PathBuf)> = vec![(None, src, root.into(), PathBuf::new())];
    let (mut kept, mut added, mut notes) = (HashMap::<String, String>::new(), Vec::new(), Vec::new());
    let mut i = 0;
    while i < nodes.len() {
        let (by, src, file, rel) = nodes[i].clone();
        i += 1;
        for (x, span) in mod_lines(&src) {
            // What the declaring module's side would load, for a module outside the root's
            // directory; for a note only, a side that cannot be read is not compared.
            let outside = by.is_some() && !rel.as_os_str().is_empty();
            let side_note = || {
                outside
                    .then(|| beside(&dir.join(&rel), &x, scope).ok().flatten())
                    .flatten()
            };
            if let Some(h) = kept.get(&x) {
                notes.extend(note(&x, h, by.as_deref(), &side_note()));
                continue;
            }
            let line = lang::line_col(&src, span.0).0;
            let (src, hash, at) = if let Some(l) = lines.iter().find(|l| l.name == x) {
                let Some((src, hash)) = pinned.get(&x).cloned() else {
                    // A path leaving `scope`: kept as pinned, not followed.
                    kept.insert(x.clone(), l.hash.clone().unwrap_or_default());
                    continue;
                };
                (src, hash, PathBuf::from(&l.path))
            } else if let Some(r) = read_if(&dir.join(format!("{x}.kio")))? {
                (r.0, r.1, PathBuf::from(format!("{x}.kio")))
            } else if let Some(m) = &by {
                let mdir = dir.join(&rel);
                let side = if outside { beside(&mdir, &x, scope)? } else { None };
                let Some((p, _)) = side else {
                    return Err(format!(
                        "cannot resolve `{x}`, declared by {}:{line}: no {} and no line in {}\n  hint: add `{x}  PATH` to kio.deps, then pin",
                        file.display(),
                        mdir.join(format!("{x}.kio")).display(),
                        mdir.join("kio.deps").display()
                    ));
                };
                let p = tidy(dir, &rel.join(p));
                let shown = dir.join(&p).display().to_string();
                let Some(written) = p
                    .to_str()
                    .filter(|s| !s.chars().any(|c| c.is_whitespace() || c.is_control() || invisible(c)))
                else {
                    return Err(format!("{shown}: the path cannot be written in kio.deps\n  hint: add `{x}  PATH` to kio.deps by hand, then pin"));
                };
                if let (false, Some((_, d))) = (scope.follows(&dir.join(&p)), &scope.inside) {
                    return Err(format!("{shown} leaves {d}; not followed (declared by {m} as `mod {x};`)\n  hint: add `{x}  PATH` to kio.deps by hand, then pin"));
                }
                let Some((src, hash)) = read_if(&dir.join(&p))? else {
                    return Err(format!("{shown} does not exist (declared by {m} as `mod {x};`)\n  hint: add `{x}  PATH` to kio.deps, then pin"));
                };
                // Only kio source is pinned: a library's kio.deps cannot have pin hash any file.
                if !lang::parse::parse_all(&src, 0).errors.is_empty() {
                    return Err(format!(
                        "cannot resolve `{x}`, declared by {}:{line}: {shown} is not kio source\n  hint: add `{x}  PATH` to kio.deps, then pin",
                        file.display()
                    ));
                }
                let (name, path, by) = (x.clone(), written.to_string(), m.clone());
                let comment = !root_names.contains(&x);
                added.push(Added {
                    name,
                    path,
                    hash: hash.clone(),
                    by,
                    comment,
                });
                (src, hash, p)
            } else {
                // The root's own name with no file: `check` reports it.
                continue;
            };
            notes.extend(note(&x, &hash, by.as_deref(), &side_note()));
            kept.insert(x.clone(), hash);
            let parent = at.parent().unwrap_or("".as_ref()).to_path_buf();
            nodes.push((Some(x), src, dir.join(&at), parent));
        }
    }
    notes.dedup();
    Ok((added, notes))
}

/// Where module directory `mdir` would find `x`: its `kio.deps` line (path relative to `mdir`,
/// the hash pinned there), else `x.kio` beside it (its hash). `None` when neither.
fn beside(mdir: &Path, x: &str, scope: &Scope) -> Result<Option<(PathBuf, String)>, String> {
    let deps = mdir.join("kio.deps");
    if let Some(text) = scope.deps_text(&deps)? {
        let lines = parse(&text, &deps.display().to_string())?;
        if let Some(l) = lines.iter().find(|l| l.name == x) {
            let hash = match &l.hash {
                Some(h) => h.clone(),
                None if !scope.follows(&mdir.join(&l.path)) => String::new(),
                None => read_if(&mdir.join(&l.path))?.map_or(String::new(), |(_, h)| h),
            };
            return Ok(Some((PathBuf::from(&l.path), hash)));
        }
    }
    let file = PathBuf::from(format!("{x}.kio"));
    Ok(read_if(&mdir.join(&file))?.map(|(_, h)| (file, h)))
}

/// The note when module `by`'s side pins `x` otherwise than the program keeps (`kept`).
fn note(x: &str, kept: &str, by: Option<&str>, side: &Option<(PathBuf, String)>) -> Option<String> {
    let (by, (_, h)) = (by?, side.as_ref()?);
    (h != kept && !h.is_empty() && !kept.is_empty())
        .then(|| format!("{x}: kio.deps keeps {}; {by} pins {}", short(kept), short(h)))
}

/// The source at `path` and its sha256, read as `load` reads it; `None` when there is no file.
fn read_if(path: &Path) -> Result<Option<(String, String)>, String> {
    match kio_host::read_source(path) {
        Ok((src, _)) => {
            let h = sha256_hex(src.as_bytes());
            Ok(Some((src, h)))
        }
        Err(e) if e.kind() == NotFound => Ok(None),
        Err(e) => Err(cannot_read(&path.display().to_string(), &e)),
    }
}

/// `p` (relative to `dir`) without `.` and with `name/..` folded, when the folded path names the
/// same file: a symlinked directory makes `link/..` mean something else, and `p` is kept.
fn tidy(dir: &Path, p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    let id = |p: &Path| kio_host::path_id(&dir.join(p)).ok();
    match id(&out).is_some() && id(&out) == id(p) {
        true => out,
        false => p.to_path_buf(),
    }
}

/// `sha256:` and the first 12 hex digits of `hash`, for a message.
pub(crate) fn short(hash: &str) -> String {
    format!("sha256:{}..", &hash[..12.min(hash.len())])
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    lang::digest::to_hex(&lang::digest::sha256(bytes))
}

/// `d` in `--json`'s `deps`: `via` only for a dependency a module declares (L43).
pub(crate) fn json(d: &kio_host::Dep) -> serde_json::Value {
    let mut j = json!({"name": d.name, "path": d.path, "sha256": d.sha256});
    if let Some(m) = &d.via {
        j["via"] = json!(m);
    }
    j
}

/// `d` as `kio check` prints it: `NAME PATH sha256:HEX`, then ` via m` for one a module declares.
pub(crate) fn line(d: &kio_host::Dep) -> String {
    let via = d.via.as_ref().map_or(String::new(), |m| format!(" via {m}"));
    format!("{} {} sha256:{}{via}", d.name, d.path, d.sha256)
}
