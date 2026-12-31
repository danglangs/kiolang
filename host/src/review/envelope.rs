//! RV8c: `kio review --envelope FILE`, the policy's `envelope =` lines. Each names grants the
//! policy approves; an `authority.added` or `grants_widened` reason whose every grant flag one
//! of them covers carries their line numbers (`inside_envelope`). Verdict and exit unchanged.
use super::*;
use std::path::{Component, PathBuf};

const FORMS: &str = "`--dir NAME=PATH[:ro]`, `--kv NAME=PATH[:ro]`, `--db NAME=PATH[:ro]`, `--http NAME=ORIGIN` (`*.` before a host for its subdomains), `--http-methods NAME=M,..`, `--LIMIT <= N`, `--rng NAME[=..]`, `--clock NAME[=..]` or `--log NAME=..`; NAME may be `*`";

/// The envelope's lines, each with its line number in the file.
#[derive(Clone, Default)]
pub(super) struct Envelope(Vec<(usize, Line)>);

#[derive(Clone)]
enum Line {
    /// `--dir`, `--kv`, `--db`: that path (absolute, normalized) or beneath it; `:ro` required.
    Path(&'static str, String, PathBuf, bool),
    /// `--http`: each origin `(https, host, port, subdomains of host)`.
    Http(String, Vec<(bool, String, u16, bool)>),
    /// `--http-methods`: the methods allowed, GET included.
    Methods(String, Vec<&'static str>),
    /// `--LIMIT <= N`.
    Limit(&'static str, u64),
    /// `--rng`, `--clock`, `--log`: the value after the name, equal (`None`: none).
    Equal(&'static str, String, Option<String>),
}

/// The `envelope =` lines of the policy file `path` (`#` comments; other keys are review.py's).
pub(super) fn read(path: &str) -> Result<Envelope, i32> {
    let (_, bytes) = read_grants("--envelope", path)?;
    let shown = kio_host::escape_line(path);
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Err(fail(format!(
            "--envelope {shown}: not UTF-8\n  hint: give the policy file"
        )));
    };
    let cwd = std::env::current_dir().map_err(|e| fail(format!("--envelope: the working directory: {e}")))?;
    let mut lines = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let l = l.split('#').next().unwrap_or_default().trim();
        let Some(("envelope", value)) = l.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else {
            continue;
        };
        match line(value, &cwd) {
            Ok(x) => lines.push((i + 1, x)),
            Err(why) => {
                let value = kio_host::escape_line(value);
                return Err(fail(format!(
                    "{shown}:{}: envelope `{value}`: {why}\n  hint: an envelope line is one of {FORMS}; `--secret`, `--hmac`, `--http-header`, `--value` and other flags are never inside",
                    i + 1
                )));
            }
        }
    }
    Ok(Envelope(lines))
}

fn line(value: &str, cwd: &Path) -> Result<Line, String> {
    let (flag, rest) = value
        .split_once(char::is_whitespace)
        .ok_or("expected a flag and its value")?;
    let rest = rest.trim();
    if let Some(&limit) = LIMIT_FLAGS.iter().find(|f| **f == flag) {
        let n = rest
            .strip_prefix("<=")
            .map(str::trim)
            .and_then(|n| n.parse::<u64>().ok());
        return n
            .filter(|&n| n > 0)
            .map(|n| Line::Limit(limit, n))
            .ok_or_else(|| format!("expected `{flag} <= N`, N a positive integer"));
    }
    let (name, spec) = match rest.split_once('=') {
        Some((n, s)) => (n, Some(s)),
        None => (rest, None),
    };
    if name != "*" && !is_ident(name) {
        return Err(format!("`{name}` is not a grant name or `*`"));
    }
    let need = |what: &str| {
        spec.filter(|s| !s.is_empty())
            .ok_or(format!("expected `{flag} {name}={what}`"))
    };
    match flag {
        "--dir" | "--kv" | "--db" => {
            let s = need("PATH")?;
            if s.starts_with(":ro") {
                return Err(format!(
                    "a path starting `:ro` reads two ways; write `{flag} {name}=.:ro` for this directory, read-only"
                ));
            }
            // As the host splits it: `:ro` alone is a path.
            let (p, ro) = kio_host::kv::split_spec(s);
            if p.is_empty() {
                return Err(format!("expected `{flag} {name}=PATH`"));
            }
            let flag = ["--dir", "--kv", "--db"]
                .into_iter()
                .find(|f| *f == flag)
                .unwrap_or_default();
            Ok(Line::Path(flag, name.into(), normal(&cwd.join(p)), ro))
        }
        "--http" => {
            let mut sites = Vec::new();
            for part in need("ORIGIN")?.split(',') {
                let (scheme, host) = part.split_once("://").map_or(("", part), |(s, h)| (s, h));
                let (host, sub) = host.strip_prefix("*.").map_or((host, false), |h| (h, true));
                let plain = match scheme {
                    "" => host.to_string(),
                    s => format!("{s}://{host}"),
                };
                let origin = Origin::parse(&plain)?;
                let (https, h, port) = origin.sites()[0];
                // `*.` takes DNS labels: never an IP address's (`*.254`, `*.0.0.1`).
                let last = h.rsplit('.').next().unwrap_or_default();
                if sub && (h.starts_with('[') || last.bytes().all(|b| b.is_ascii_digit())) {
                    return Err("`*.` before an IP address or a number".into());
                }
                sites.push((https, h.to_ascii_lowercase(), port, sub));
            }
            Ok(Line::Http(name.into(), sites))
        }
        "--http-methods" => Ok(Line::Methods(name.into(), methods(need("M,..")?)?)),
        "--rng" | "--clock" | "--log" => {
            match (flag, spec) {
                ("--rng", _) => _ = RngSpec::parse(spec)?,
                ("--clock", _) => _ = ClockSpec::parse(spec)?,
                (_, Some(s)) if !kio_host::log_split(s).0.is_empty() => {}
                _ => return Err(format!("expected `--log {name}=PATH`")),
            }
            let flag = ["--rng", "--clock", "--log"]
                .into_iter()
                .find(|f| *f == flag)
                .unwrap_or_default();
            Ok(Line::Equal(flag, name.into(), spec.map(String::from)))
        }
        _ => Err(format!("`{flag}` cannot be in an envelope")),
    }
}

/// The methods a grant's `--http-methods` list allows, GET included, as the host reads it.
fn methods(list: &str) -> Result<Vec<&'static str>, String> {
    let mut o = Origin::parse("a.example")?;
    o.allow_methods(list)?;
    Ok(o.granted_methods())
}

/// `p` with `.` and `..` resolved lexically.
fn normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => _ = out.pop(),
            c => out.push(c),
        }
    }
    out
}

/// Whether the path `p`, as the host opens it from `cwd`, goes through a symlink at a component
/// below `cwd` (relative) or anywhere (absolute).
fn through_link(p: &Path, cwd: &Path) -> bool {
    let mut at = if p.is_absolute() {
        PathBuf::new()
    } else {
        cwd.to_path_buf()
    };
    for c in p.components() {
        at.push(c);
        if matches!(c, Component::Normal(_)) && std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink())
        {
            return true;
        }
    }
    false
}

fn named(line: &str, grant: &str) -> bool {
    line == "*" || line == grant
}

impl Envelope {
    /// The lines covering grants-file flag `flag value`; empty: outside.
    fn covers(&self, flag: &str, value: &str) -> Vec<usize> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let (name, spec) = match value.split_once('=') {
            Some((n, s)) => (n, Some(s)),
            None => (value, None),
        };
        let inside = |l: &Line| match l {
            Line::Path(f, n, at, ro) if *f == flag && named(n, name) => spec.is_some_and(|s| {
                let (p, g_ro) = kio_host::kv::split_spec(s);
                (g_ro || !ro) && normal(&cwd.join(p)).starts_with(at) && !through_link(Path::new(p), &cwd)
            }),
            Line::Http(n, sites) if flag == "--http" && named(n, name) => {
                let Some(Ok(o)) = spec.map(Origin::parse) else {
                    return false;
                };
                o.sites().iter().all(|&(https, host, port)| {
                    let ip = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok();
                    let host = host.to_ascii_lowercase();
                    sites.iter().any(|(s, h, p, sub)| {
                        let under = host.strip_suffix(h.as_str()).and_then(|x| x.strip_suffix('.'));
                        let labels = under.is_some_and(|x| !x.split('.').any(str::is_empty));
                        *s == https && *p == port && if *sub { labels && !ip } else { host == *h }
                    })
                })
            }
            Line::Methods(n, allowed) if flag == "--http-methods" && named(n, name) => spec
                .and_then(|s| methods(s).ok())
                .is_some_and(|ms| ms.iter().all(|m| allowed.contains(m))),
            Line::Limit(f, max) if *f == flag => value.parse::<u64>().is_ok_and(|v| v <= *max),
            Line::Equal(f, n, s) if *f == flag && named(n, name) => s.as_deref() == spec,
            _ => false,
        };
        self.0.iter().filter(|(_, l)| inside(l)).map(|(n, _)| *n).collect()
    }

    /// The lines covering every flag of `flags` (`(flag, value)`), sorted; `None` when one is
    /// outside or none is given.
    fn all(&self, flags: &[(String, String)]) -> Option<Vec<usize>> {
        let mut out = BTreeSet::new();
        for (f, v) in flags {
            let lines = self.covers(f, v);
            if lines.is_empty() {
                return None;
            }
            out.extend(lines);
        }
        (!out.is_empty()).then(|| out.into_iter().collect())
    }

    /// `authority.added` (RV8c): inside when every grant of NEW's `main` whose use changed from
    /// OLD's (new, retyped, or a function's methods or bindings on it) is granted only by flags
    /// inside: the grants file's and `extra`'s (the command line's), both, though one replaces
    /// the other when it runs: the file is what deploys.
    pub(super) fn added(
        &self,
        old: &Program,
        new: &Program,
        grants: Option<(&String, &Vec<u8>)>,
        extra: &[String],
    ) -> Option<Vec<usize>> {
        let (g, bytes) = grants?;
        let mut flags = captured(true, || {
            grants_flags(std::str::from_utf8(bytes).unwrap_or_default(), g, &[])
        })
        .0
        .ok()?;
        flags.extend(extra.iter().cloned());
        let pairs: Vec<(String, String)> = flags.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect();
        let changed = changed_grants(old, new)?;
        let mut of = Vec::new();
        for d in &changed {
            let mine: Vec<_> = pairs
                .iter()
                .filter(|(f, v)| grant_name(f, v) == Some(d.as_str()))
                .cloned()
                .collect();
            if mine.is_empty() {
                return None;
            }
            of.extend(mine);
        }
        self.all(&of)
    }

    /// `grants_widened` (RV8c): inside when every widening line of `diff` (`grants_diff`'s
    /// value; a new file: every flag of NEW's) is. A limit removed is inside only when the
    /// file adds that limit again within a line's bound.
    pub(super) fn widened(&self, diff: &serde_json::Value, new: (&String, &Vec<u8>)) -> Option<Vec<usize>> {
        let split = |l: &str| l.split_once(' ').map(|(f, v)| (f.to_string(), v.to_string()));
        let lines: Vec<String> = match diff {
            serde_json::Value::String(_) => pairs(new)?.iter().map(|f| format!("+ {f}")).collect(),
            serde_json::Value::Array(a) => a.iter().filter_map(|l| l.as_str().map(String::from)).collect(),
            _ => return None,
        };
        let added: Vec<_> = lines.iter().filter_map(|l| split(l.strip_prefix("+ ")?)).collect();
        let mut flags = Vec::new();
        for l in lines.iter().filter(|l| widens(l)) {
            let (f, v) = split(&l[2..])?;
            if l.starts_with("- ") {
                let again: Vec<_> = added
                    .iter()
                    .filter(|(a, _)| *a == f && LIMIT_FLAGS.contains(&a.as_str()))
                    .cloned()
                    .collect();
                if again.is_empty() {
                    return None;
                }
                flags.extend(again);
            } else {
                flags.push((f, v));
            }
        }
        self.all(&flags)
    }
}

/// The grants of NEW's `main` whose use differs from OLD's: new or retyped, or with another set
/// of (function, leaf, methods) bound to it. `None` when a side does not check.
fn changed_grants(old: &Program, new: &Program) -> Option<BTreeSet<String>> {
    let (o, n) = (
        kio_host::check_program(&old.files).ok()?,
        kio_host::check_program(&new.files).ok()?,
    );
    let uses = |p: &lang::Program| {
        let (a, origins) = (lang::authority(p), lang::origins(p));
        let mut by: BTreeMap<String, BTreeSet<(String, String, Vec<String>)>> = BTreeMap::new();
        for (f, leaves) in &a.funcs {
            for (leaf, ms) in leaves {
                let mut from = origins.get(&(f.clone(), leaf.clone())).cloned().unwrap_or_default();
                if f == "main" && a.main.iter().any(|(d, _)| d == leaf) {
                    from.insert(leaf.clone());
                }
                for d in from {
                    by.entry(d)
                        .or_default()
                        .insert((f.clone(), leaf.clone(), ms.iter().cloned().collect()));
                }
            }
        }
        (a.main, by)
    };
    let ((om, ou), (nm, nu)) = (uses(&o), uses(&n));
    let changed = (nm.iter())
        .filter(|g| !om.contains(g) || ou.get(&g.0) != nu.get(&g.0))
        .map(|(d, _)| d.clone());
    Some(changed.collect())
}
