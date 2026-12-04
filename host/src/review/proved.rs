//! H83: proofs in `kio review` (contracts.md 3.5). Each side's contracted functions proved as
//! `kio check --prove` proves them, then compared per claim (an `ensures` by its tokens, a
//! callee's `requires` at its calls, a function's overflow obligations together) by the hashes of
//! its obligations: `kept` (the same hashes, proved on both sides), re-proved, newly proved, or
//! lost (exit 3, as a removed test); a proof resting on an assumption OLD's did not make exits 3;
//! a `refuted` obligation in NEW is an `error`, exit 1.
use super::*;
use crate::proofs::{self, Line, Status};

/// One side's proofs: the source as rows name it and each contracted function's lines by key.
pub(super) struct Side {
    pub src: Vec<(String, String)>,
    pub lines: BTreeMap<String, Vec<Line>>,
}

/// Every contracted function of `p` (the checked `prog`) proved.
pub(super) fn prove(p: &lang::Program, prog: &Program, solver: &prove::Solver) -> Side {
    let src: Vec<(String, String)> = (0..prog.files.len())
        .map(|i| (json_path(prog, i), prog.files[i].1.clone()))
        .collect();
    let mut lines = BTreeMap::new();
    if let Some(mut pr) = proofs::Prover::new(p, solver, &src) {
        for (f, _) in proofs::contracted(p) {
            let l = pr.function(&f);
            lines.insert(f, l);
        }
    }
    Side { src, lines }
}

/// The function's refusal, when it is outside the fragment.
fn refused(lines: &[Line]) -> Option<&Line> {
    lines.iter().find(|l| l.kind == "fragment")
}

/// What a function's obligations show, each claim's lines by key: `ensures TOKENS`,
/// `call G TOKENS` (every call's O1 for that `requires`) and `no overflow` (every O2 and O4, and
/// the contradiction when there is one; present even with none, since a body with no operator
/// cannot overflow). Empty for a function outside the fragment.
fn claims(lines: &[Line]) -> BTreeMap<String, Vec<&Line>> {
    let mut out: BTreeMap<String, Vec<&Line>> = BTreeMap::new();
    if refused(lines).is_some() {
        return out;
    }
    out.insert("no overflow".into(), Vec::new());
    for l in lines {
        let text = token_text(l.text.as_deref().unwrap_or(""));
        let key = match l.kind {
            "ensures" => format!("ensures {text}"),
            "call_requires" => format!("call {} {text}", l.callee.as_deref().unwrap_or("")),
            _ => "no overflow".into(),
        };
        out.entry(key).or_default().push(l);
    }
    out
}

/// A claim's status: `refuted` if a line is, else `contradictory`, else `unknown`, else `proved`.
fn status(ls: &[&Line]) -> Status {
    let owned: Vec<Line> = ls.iter().map(|l| (*l).clone()).collect();
    proofs::summary(&owned)
}

/// The first line not proved: why the claim is not.
fn first_unproved<'a>(ls: &[&'a Line]) -> Option<&'a Line> {
    ls.iter().copied().find(|l| l.status != Status::Proved)
}

fn hashes(ls: &[&Line]) -> Vec<String> {
    let mut h: Vec<String> = ls.iter().filter_map(|l| l.hash.clone()).collect();
    h.sort();
    h
}

/// How a claim reads on the page: its first line's words (`ensures 2 `..``).
fn what(key: &str, ls: &[&Line]) -> String {
    match ls.first() {
        Some(l) if key != "no overflow" => l.what.clone(),
        _ => key.into(),
    }
}

/// An assumption as the page names it.
fn assumption(kind: &str, name: &str) -> String {
    match kind {
        "contract" => format!("`{name}`'s contract"),
        _ => format!("`{name}(..)` returns"),
    }
}

/// `z3 4.15.3, rlimit N`.
pub(super) fn solver_note(solver: &prove::Solver, l: &Line) -> String {
    match l.rlimit {
        Some(n) => format!("z3 {}, rlimit {n}", solver.version),
        None => format!("z3 {}", solver.version),
    }
}

/// A NEW function compared with OLD's: the change rows, their `--json` values, the kept claims,
/// and whether to escalate (3) or fail (1).
#[derive(Default)]
pub(super) struct Compared {
    pub rows: Vec<Row>,
    pub changes: Vec<serde_json::Value>,
    pub kept: Vec<serde_json::Value>,
    pub escalate: bool,
    pub refuted: bool,
}

/// OLD's proofs (`None`: no OLD program) against NEW's, for one program of the review: `prefix`
/// before each function's name, `entry` its `--json` `program`, `changed` its changed functions.
pub(super) fn compare(
    prefix: &str,
    entry: Option<&str>,
    old: Option<&Side>,
    new: &Side,
    changed: &BTreeSet<String>,
    out: &mut Compared,
) {
    let empty = BTreeMap::new();
    let old_lines = old.map_or(&empty, |o| &o.lines);
    let keys: BTreeSet<&String> = old_lines.keys().chain(new.lines.keys()).collect();
    for k in keys {
        let f = format!("{prefix}{k}");
        let (o, n) = (old_lines.get(k), new.lines.get(k));
        let oc = o.map_or_else(BTreeMap::new, |o| claims(o));
        let nc = n.map_or_else(BTreeMap::new, |n| claims(n));
        let change = |change: &str, what: &str, status: Option<Status>, reason: Option<&str>, obl: Vec<String>| {
            json!({"function": f, "program": entry, "change": change, "what": what,
                "status": status.map(Status::word), "reason": reason, "obligations": obl})
        };
        // Each claim OLD proved: kept, re-proved, or lost.
        let mut all_kept = !nc.is_empty() && oc.len() == nc.len();
        for (key, ls) in &oc {
            if status(ls) != Status::Proved {
                all_kept = false;
                continue;
            }
            let shown = what(key, ls);
            let lost = |reason: String, hint: Option<&str>, out: &mut Compared| {
                out.rows
                    .push(("not checked", format!("~ {f}: {shown} no longer proved: {reason}")));
                if let Some(h) = hint {
                    out.rows.push(("", format!("    hint: {h}")));
                }
                let st = nc.get(key).map(|d| status(d));
                out.changes.push(change("lost", &shown, st, Some(&reason), hashes(ls)));
                out.escalate = true;
            };
            match nc.get(key) {
                Some(d) if status(d) == Status::Proved && hashes(d) == hashes(ls) => {
                    let because: Vec<&String> = (d.iter().flat_map(|l| &l.assumes))
                        .filter(|(kind, g, _)| *kind == "contract" && changed.contains(g))
                        .map(|(_, g, _)| g)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    out.kept.push(json!({"function": f, "program": entry, "what": shown,
                        "obligations": hashes(d), "callees_changed": because}));
                }
                Some(d) if status(d) == Status::Proved => {
                    all_kept = false;
                    out.rows
                        .push(("proved", format!("~ {f}: {shown} proved again: its obligation changed")));
                    out.changes
                        .push(change("changed", &shown, Some(Status::Proved), None, hashes(d)));
                }
                // Shown as an `error` below.
                Some(d) if status(d) == Status::Refuted => all_kept = false,
                Some(d) => {
                    all_kept = false;
                    let l = first_unproved(d).expect("a claim not proved has a line not proved");
                    let word = l.status.word();
                    let reason = format!("{word}: {}", l.reason.as_deref().unwrap_or(""));
                    lost(reason, l.hint.as_deref(), out);
                }
                None => {
                    all_kept = false;
                    match (n, n.and_then(|n| refused(n))) {
                        (None, _) => lost(format!("`{k}` has no contract in NEW"), None, out),
                        (_, Some(r)) => lost(
                            format!("unknown: {}", r.reason.as_deref().unwrap_or("")),
                            r.hint.as_deref(),
                            out,
                        ),
                        // A call no longer made needs no `requires` established: nothing lost.
                        _ if !key.starts_with("ensures ") => {}
                        _ => lost(
                            "the clause is gone from NEW".into(),
                            Some("a removed `ensures` is evidence removed: keep it, or accept the change"),
                            out,
                        ),
                    }
                }
            }
        }
        // Each claim NEW proves that OLD did not.
        for (key, ls) in &nc {
            let before = oc.get(key).map(|o| status(o));
            if status(ls) == Status::Proved && before != Some(Status::Proved) && !ls.is_empty() {
                let shown = what(key, ls);
                out.rows.push(("proved", format!("+ {f}: {shown} proved")));
                out.changes
                    .push(change("gained", &shown, Some(Status::Proved), None, hashes(ls)));
            }
        }
        // What NEW's proofs assume that OLD's did not, or a callee no longer proved.
        let n_all = n.map_or(&[][..], |n| n.as_slice());
        let o_all = o.map_or(&[][..], |o| o.as_slice());
        let mut seen = BTreeSet::new();
        for (kind, g, s) in (n_all.iter().filter(|l| l.status == Status::Proved)).flat_map(|l| &l.assumes) {
            if !seen.insert((*kind, g)) {
                continue;
            }
            let before = (o_all.iter().flat_map(|l| &l.assumes)).find(|(ok, og, _)| ok == kind && og == g);
            let a = assumption(kind, g);
            let (line, c) = match before {
                None => (format!("+ {f} assumes {a}"), "assumes"),
                Some((_, _, Some(Status::Proved))) if *s != Some(Status::Proved) => {
                    let now = s.map_or("unknown", Status::word);
                    (format!("~ {f} assumes {a}, now {now} (was proved)"), "assumes_weaker")
                }
                Some(_) => continue,
            };
            all_kept = false;
            out.rows.push(("not checked", line));
            out.changes
                .push(json!({"function": f, "program": entry, "change": c, "kind": kind,
                "name": g, "status": s.map(Status::word)}));
            out.escalate = true;
        }
        // Every refuted obligation of NEW, with its values and the test that shows it.
        for l in n_all.iter().filter(|l| l.status == Status::Refuted) {
            let vs: Vec<String> = l.values.iter().map(|(p, v)| format!("{p} = {v}")).collect();
            let at = proofs::loc(&new.src, l.span);
            out.rows.push((
                "error",
                format!("{f}: {} refuted at {at}: values {}", l.what, vs.join(", ")),
            ));
            if let Some(h) = &l.hint {
                out.rows.push(("", format!("    hint: {h}")));
            }
            if let Some(t) = &l.test {
                out.rows
                    .push(("", "    test (paste it; `kio test` fails on it):".into()));
                out.rows.extend(t.lines().map(|x| ("", format!("      {x}"))));
            }
            out.changes.push(
                json!({"function": f, "program": entry, "change": "refuted", "what": l.what,
                "status": "refuted", "obligations": l.hash.iter().collect::<Vec<_>>()}),
            );
            out.refuted = true;
            all_kept = false;
        }
        // A function whose every proof is the same obligation, proved, though its text or an
        // assumed callee's changed.
        if all_kept && o.is_some() {
            let callees: BTreeSet<&String> = (n_all.iter().flat_map(|l| &l.assumes))
                .filter(|(kind, g, _)| *kind == "contract" && changed.contains(g))
                .map(|(_, g, _)| g)
                .collect();
            let why = match (callees.is_empty(), changed.contains(k)) {
                (false, _) => {
                    let names: Vec<String> = callees.iter().map(|g| format!("`{g}`'s")).collect();
                    let (body, contract) = match names.len() {
                        1 => ("body", "its contract did not"),
                        _ => ("bodies", "their contracts did not"),
                    };
                    Some(format!("{} {body} changed, {contract}", names.join(" and ")))
                }
                (true, true) => Some("its body changed, its obligations did not".to_string()),
                (true, false) => None,
            };
            if let Some(w) = why {
                out.rows.push(("proved", format!("kept: {f} ({w})")));
            }
        }
    }
}
