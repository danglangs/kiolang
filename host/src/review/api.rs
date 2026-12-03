//! H71: a changed dependency's public API, OLD's module of its name against NEW's: each `pub fn`
//! added, removed or with another signature, each `pub struct`'s fields and `pub enum`'s
//! variants added or removed, and each function whose parameters of one type moved, with the
//! calls of it in NEW's own code.
use super::*;
use lang::ast::{Item, TypeKind};
use lang::lex::Kind;
use lang::parse::type_text;

/// A module's public items: each `pub fn`'s parameters (name, type) and signature, by name; each
/// `pub struct`'s fields and `pub enum`'s variants, by name.
#[derive(Default)]
struct Api {
    fns: BTreeMap<String, (Vec<(String, String)>, String)>,
    types: BTreeMap<String, (&'static str, Vec<String>)>,
}

/// The public items of module source `src`; `None` when it does not parse.
fn api(src: &str) -> Option<Api> {
    let mut a = Api::default();
    for item in lang::parse::parse(src).ok()? {
        match item {
            Item::Fn(f) if f.public && !f.test => {
                let params: Vec<(String, String)> =
                    f.params.iter().map(|p| (p.name.clone(), type_text(&p.ty))).collect();
                let tparams: Vec<String> = (f.tparams.iter())
                    .map(|t| t.bound.map_or(t.name.clone(), |b| format!("{}: {b}", t.name)))
                    .collect();
                let mut sig = f.name.clone();
                if !tparams.is_empty() {
                    sig += &format!("<{}>", tparams.join(", "));
                }
                let shown: Vec<String> = params.iter().map(|(n, t)| format!("{n}: {t}")).collect();
                sig += &format!("({})", shown.join(", "));
                if f.ret.kind != TypeKind::Unit {
                    sig += &format!(" -> {}", type_text(&f.ret));
                }
                a.fns.insert(f.name, (params, format!("fn {sig}")));
            }
            Item::Struct(s) if s.public => {
                let fields = (s.fields.iter())
                    .map(|p| {
                        let private = if s.private.contains(&p.name) { "priv " } else { "" };
                        format!("{private}{}: {}", p.name, type_text(&p.ty))
                    })
                    .collect();
                a.types.insert(s.name, ("struct", fields));
            }
            Item::Enum(e) if e.public => {
                let variants = (e.variants.iter())
                    .map(|v| match v.fields.is_empty() {
                        true => v.name.clone(),
                        false => {
                            let ts: Vec<String> = v.fields.iter().map(type_text).collect();
                            format!("{}({})", v.name, ts.join(", "))
                        }
                    })
                    .collect();
                a.types.insert(e.name, ("enum", variants));
            }
            _ => {}
        }
    }
    Some(a)
}

/// The text of module `name` in `prog` (`NAME.kio`, a dependency or a module of its own).
fn module<'a>(prog: &'a Program, name: &str) -> Option<&'a str> {
    let file = format!("{name}.kio");
    prog.files
        .iter()
        .skip(1)
        .find(|(n, _)| *n == file)
        .map(|(_, t)| t.as_str())
}

/// Dependency `name`'s public API in `old` against `new` (H71): the `derived` lines under its
/// line in Not checked (`prefix` the entry's, as there) and its `--json` `api`; `news` are NEW's
/// programs, whose own code is searched for calls of a function whose parameters moved. Nothing
/// when neither side's module parses.
pub(super) fn diff(
    name: &str,
    prefix: &str,
    old: &Program,
    new: &Program,
    news: &[&Program],
) -> (Vec<Row>, serde_json::Value) {
    let (o_src, n_src) = (module(old, name), module(new, name));
    let parsed = |s: Option<&str>| s.map_or(Some(Api::default()), api);
    let (Some(o), Some(n)) = (parsed(o_src), parsed(n_src)) else {
        return (vec![], serde_json::Value::Null);
    };
    let mut rows: Vec<Row> = Vec::new();
    // The entry's prefix on a labelled line, as the line above has it.
    let line = |rows: &mut Vec<Row>, label: &'static str, text: String| match label {
        "" => rows.push((label, format!("  {text}"))),
        _ => rows.push((label, format!("  {prefix}{text}"))),
    };
    let (mut fns, mut types, mut moved) = (Vec::new(), Vec::new(), Vec::new());
    let names: BTreeSet<&String> = o.fns.keys().chain(n.fns.keys()).collect();
    for f in names {
        let (of, nf) = (o.fns.get(f), n.fns.get(f));
        let change = match (of, nf) {
            (Some(a), Some(b)) if a.1 == b.1 => continue,
            (Some(_), Some(_)) => "changed",
            (Some(_), None) => "removed",
            _ => "added",
        };
        fns.push(json!({"name": f, "change": change, "old": of.map(|s| &s.1), "new": nf.map(|s| &s.1)}));
        match (of, nf) {
            (Some(a), Some(b)) => {
                line(&mut rows, "derived", format!("~ {}", a.1));
                line(&mut rows, "", format!("  -> {}", b.1));
            }
            (Some(a), None) => line(&mut rows, "derived", format!("- {}", a.1)),
            (_, b) => line(&mut rows, "derived", format!("+ {}", b.map_or("", |s| &s.1))),
        }
        let (Some((a, _)), Some((b, _))) = (of, nf) else {
            continue;
        };
        let Some((was, now, tys)) = reordered(a, b) else {
            continue;
        };
        let calls = calls(name, f, n_src.unwrap_or_default(), news);
        line(
            &mut rows,
            "derived",
            format!(
                "{f}: {} -> {} ({}, same types: calls still check)",
                was.join(", "),
                now.join(", "),
                tys.join(", ")
            ),
        );
        if calls.is_empty() {
            line(&mut rows, "", "  no call of it in NEW's own code".into());
        }
        for c in &calls {
            line(
                &mut rows,
                "",
                format!("  called at {}:{}:{} in {}", ascii(&c.0), c.1, c.2, c.3),
            );
        }
        let calls: Vec<_> = (calls.iter())
            .map(|c| json!({"file": c.0, "line": c.1, "col": c.2, "function": c.3}))
            .collect();
        moved.push(json!({"name": f, "old": was, "new": now, "types": tys, "calls": calls}));
    }
    let names: BTreeSet<&String> = o.types.keys().chain(n.types.keys()).collect();
    for t in names {
        let (ot, nt) = (o.types.get(t), n.types.get(t));
        let kind = ot.or(nt).map_or("", |k| k.0);
        let empty = Vec::new();
        let (a, b) = (ot.map_or(&empty, |k| &k.1), nt.map_or(&empty, |k| &k.1));
        let added: Vec<&String> = b.iter().filter(|x| !a.contains(x)).collect();
        let removed: Vec<&String> = a.iter().filter(|x| !b.contains(x)).collect();
        let change = match (ot, nt) {
            (Some(x), Some(y)) if added.is_empty() && removed.is_empty() && x.0 == y.0 => continue,
            (Some(_), Some(_)) => "changed",
            (Some(_), None) => "removed",
            _ => "added",
        };
        let all = |k: &Vec<String>| match k.is_empty() {
            true => String::new(),
            false => format!(" {{ {} }}", k.join(", ")),
        };
        match change {
            "added" => line(&mut rows, "derived", format!("+ {kind} {t}{}", all(b))),
            "removed" => line(&mut rows, "derived", format!("- {kind} {t}{}", all(a))),
            _ => {
                let parts: Vec<String> = (added.iter().map(|x| format!("+ {x}")))
                    .chain(removed.iter().map(|x| format!("- {x}")))
                    .collect();
                line(&mut rows, "derived", format!("~ {kind} {t}: {}", parts.join(", ")));
            }
        }
        types.push(json!({"kind": kind, "name": t, "change": change, "added": added, "removed": removed}));
    }
    // A module on one side only: a count, not every item (`--json` lists them).
    if o_src.is_none() || n_src.is_none() {
        let (sign, side, a) = match o_src {
            None => ('+', "OLD", &n),
            Some(_) => ('-', "NEW", &o),
        };
        let count = |k: &str| a.types.values().filter(|t| t.0 == k).count();
        rows = vec![];
        line(
            &mut rows,
            "derived",
            format!(
                "{sign} module {name}: {} pub fn, {} pub struct, {} pub enum ({side} has no module {name})",
                a.fns.len(),
                count("struct"),
                count("enum")
            ),
        );
    } else if rows.is_empty() {
        line(
            &mut rows,
            "derived",
            "same pub API (fn signatures, struct fields, enum variants)".into(),
        );
    }
    let api =
        json!({"fns": fns, "types": types, "reordered": moved, "in_old": o_src.is_some(), "in_new": n_src.is_some()});
    (rows, api)
}

/// When `old` and `new` take the same types in the same order and parameters of one type moved
/// (a name at another position, not renamed): the names at the positions that differ, before and
/// after, and their types, each once.
fn reordered(old: &[(String, String)], new: &[(String, String)]) -> Option<(Vec<String>, Vec<String>, Vec<String>)> {
    let types = |ps: &[(String, String)]| ps.iter().map(|p| p.1.clone()).collect::<Vec<_>>();
    if types(old) != types(new) {
        return None;
    }
    let has = |ps: &[(String, String)], n: &String| ps.iter().any(|p| &p.0 == n);
    let at: Vec<usize> = (0..old.len())
        .filter(|&i| old[i].0 != new[i].0 && has(new, &old[i].0) && has(old, &new[i].0))
        .collect();
    if at.is_empty() {
        return None;
    }
    let mut tys: Vec<String> = Vec::new();
    for &i in &at {
        if !tys.contains(&old[i].1) {
            tys.push(old[i].1.clone());
        }
    }
    let names = |ps: &[(String, String)]| at.iter().map(|&i| ps[i].0.clone()).collect();
    Some((names(old), names(new), tys))
}

/// Each use of `module::f` in the own code (not a module of `kio.deps`, nor `module` itself) of
/// each of `news` whose module `module` is `text`: the file's path, ASCII, the 1-based line and
/// column, and the function it is in (`m::g` in module `m`), each once, in order.
fn calls(module: &str, f: &str, text: &str, news: &[&Program]) -> Vec<(String, usize, usize, String)> {
    let mut out = Vec::new();
    let mine = format!("{module}.kio");
    for prog in news.iter().filter(|p| self::module(p, module) == Some(text)) {
        for (i, (file, src)) in prog.files.iter().enumerate() {
            let dep = prog.deps.iter().any(|d| format!("{}.kio", d.name) == *file);
            if (i > 0 && *file == mine) || dep {
                continue;
            }
            let Ok(toks) = lang::lex::lex(src) else { continue };
            let items = lang::parse::parse_all(src, 0).items;
            let qual = |g: &str| match i {
                0 => g.to_string(),
                _ => format!("{}::{g}", file.trim_end_matches(".kio")),
            };
            for w in toks.windows(3) {
                let hit = matches!((&w[0].kind, &w[1].kind, &w[2].kind),
                    (Kind::Ident(m), Kind::Sym("::"), Kind::Ident(g)) if m == module && g == f);
                if !hit {
                    continue;
                }
                let at = w[0].span.start;
                let within = items.iter().find_map(|it| match it {
                    Item::Fn(g) if g.span.start <= at && at < g.span.end => Some(qual(&g.name)),
                    _ => None,
                });
                let (l, c) = lang::line_col(src, at);
                let path = prog.paths.get(i).map_or(file.clone(), |p| p.display().to_string());
                let call = (path, l, c, within.unwrap_or_else(|| "(no function)".into()));
                if !out.contains(&call) {
                    out.push(call);
                }
            }
        }
    }
    out
}
