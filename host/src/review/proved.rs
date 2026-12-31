//! H83: proofs in `kio review` (contracts.md 3.5). Each side's contracted functions proved as
//! `kio check --prove` proves them, then compared per claim (an `ensures` by its tokens, a
//! callee's `requires` at its calls, a function's overflow obligations together) by the hashes of
//! its obligations: `kept` (the same hashes, proved on both sides), re-proved, newly proved, or
//! lost (exit 3, as a removed test); a proof resting on an assumption OLD's did not make exits 3;
//! a `refuted` obligation in NEW is an `error`, exit 1. Each such row has its reason (H88). A claim the solver's wall cap stopped is
//! not compared: a machine's answer, not the proof's.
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
/// `call G TOKENS` (every call's O1 for that `requires`), `no overflow` (every overflow O2 and O4,
/// and the contradiction when there is one; present even with none, since a body with no operator
/// cannot overflow) and one key per other stop (`index in bounds`, `slice in bounds`, `slice on
/// character boundaries`). Empty for a function outside the fragment.
fn claims(lines: &[Line]) -> BTreeMap<String, Vec<&Line>> {
    let mut out: BTreeMap<String, Vec<&Line>> = BTreeMap::new();
    if refused(lines).is_some() {
        return out;
    }
    out.insert("no overflow".into(), Vec::new());
    for l in lines {
        let text = token_text(l.text.as_deref().unwrap_or(""));
        let key = match (l.kind, l.invariant) {
            ("ensures", _) => format!("ensures {text}"),
            ("call_requires", _) => format!("call {} {text}", l.callee.as_deref().unwrap_or("")),
            // H102: by `L.K` and kind; an invariant's stops together.
            ("invariant_entry", Some((lp, k))) => format!("invariant {lp}.{k} on entry"),
            ("invariant_kept", Some((lp, k))) => format!("invariant {lp}.{k} preserved"),
            ("invariant_stop", Some((lp, k))) => format!("invariant {lp}.{k} stops"),
            _ => l.stop.unwrap_or("no overflow").into(),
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

/// The first line the wall cap made `unknown`, when nothing in the claim is refuted.
fn walled<'a>(ls: &[&'a Line]) -> Option<&'a Line> {
    (status(ls) != Status::Refuted)
        .then(|| ls.iter().copied().find(|l| l.wall))
        .flatten()
}

/// What the proved lines of `ls` assume.
fn proved(ls: &[Line]) -> impl Iterator<Item = &proofs::Assumed> {
    ls.iter()
        .filter(|l| l.status == Status::Proved)
        .flat_map(|l| &l.assumes)
}

fn hashes(ls: &[&Line]) -> Vec<String> {
    let mut h: Vec<String> = ls.iter().filter_map(|l| l.hash.clone()).collect();
    h.sort();
    h
}

/// How a claim reads on the page: its first line's words (`ensures 2 `..``).
fn what(key: &str, ls: &[&Line]) -> String {
    match ls.first() {
        Some(l) if key.starts_with("ensures ") || key.starts_with("call ") => l.what.clone(),
        Some(l) if l.kind == "invariant_entry" || l.kind == "invariant_kept" => l.what.clone(),
        _ => key.into(),
    }
}

/// `{file, line, col}` of `span` in `src`, as an obligation's `span` (RV3).
fn span_json(src: &[(String, String)], span: lang::Span) -> serde_json::Value {
    let (name, text) = &src[(span.file as usize).min(src.len() - 1)];
    let (line, col) = lang::line_col(text, span.start);
    json!({"file": name, "line": line, "col": col})
}

/// What changed under function `g` (an instance by its generic function) for the proof of `k`,
/// as `touched(k, g)`: `g` itself, or the first function it may run or constant or type those use
/// whose tokens changed (RT1b); also under `k` when `g` can be passed a function value (RT3a).
/// `true` beside it when both can be passed one, so any change but a test's counts.
pub(super) type Touched<'a> = &'a dyn Fn(&str, &str) -> Option<(String, bool)>;

/// RT1b: the first contract `x` stands on, its own or one it rests on, whose proof is not
/// `proved` here and under which something changed (`touched`, for function `k`'s proof): a
/// proof resting on it is not kept. Its name, status and what changed (as `touched`).
fn changed_unproved<'a>(
    k: &str,
    x: &'a proofs::Assumed,
    touched: Touched,
) -> Option<(&'a str, Status, (String, bool))> {
    if x.kind != "contract" {
        return None;
    }
    let own = (x.name.as_str(), x.status.unwrap_or(Status::Unknown));
    (std::iter::once(own).chain(x.rests.iter().map(|(g, s)| (g.as_str(), *s))))
        .filter(|(_, s)| *s != Status::Proved)
        .find_map(|(g, s)| touched(k, g).map(|c| (g, s, c)))
}

/// RT2a (H4): the contracts with no proof here that a claim's proved lines rest on, each once
/// with its status: the summary names them beside a claim newly proved or proved again.
fn rests_on(ls: &[&Line]) -> Vec<serde_json::Value> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let assumed = (ls
        .iter()
        .filter(|l| l.status == Status::Proved)
        .flat_map(|l| &l.assumes))
    .filter(|x| x.kind == "contract");
    for x in assumed {
        let own = (x.name.as_str(), x.status.unwrap_or(Status::Unknown));
        for (g, st) in std::iter::once(own).chain(x.rests.iter().map(|(g, s)| (g.as_str(), *s))) {
            if st != Status::Proved && seen.insert(g) {
                out.push(json!({"name": g, "status": st.word()}));
            }
        }
    }
    out
}

/// A function's generic function, for an instance (`lift<Bool>`), else itself.
fn generic_of(g: &str) -> &str {
    g.split('<').next().unwrap_or(g)
}

/// An assumption as the page names it.
fn assumption(kind: &str, name: &str) -> String {
    match kind {
        "contract" => format!("`{name}`'s contract"),
        _ => format!("`{name}(..)` returns"),
    }
}

/// A NEW function compared with OLD's: the change rows, their `--json` values, the kept claims,
/// and the reasons to escalate (3) or fail (1).
#[derive(Default)]
pub(super) struct Compared {
    pub rows: Vec<Row>,
    pub changes: Vec<serde_json::Value>,
    pub kept: Vec<serde_json::Value>,
    pub reasons: Vec<Reason>,
    /// How many functions have a `kept:` row (RV3's `summary.kept`).
    pub kept_listed: usize,
    /// NEW's obligations by status word, each once (RV3's `summary`).
    pub statuses: BTreeMap<&'static str, usize>,
}

/// OLD's proofs (`None`: no OLD program) against NEW's, for one program of the review: `prefix`
/// before each function's name, `entry` its `--json` `program`, `changed` its changed functions.
pub(super) fn compare(
    prefix: &str,
    entry: Option<&str>,
    old: Option<&Side>,
    new: &Side,
    changed: &BTreeSet<String>,
    touched: Touched,
    out: &mut Compared,
) {
    let empty = BTreeMap::new();
    let old_lines = old.map_or(&empty, |o| &o.lines);
    let keys: BTreeSet<&String> = old_lines.keys().chain(new.lines.keys()).collect();
    for k in keys {
        let f = format!("{prefix}{k}");
        let kept_from = out.kept.len();
        let (o, n) = (old_lines.get(k), new.lines.get(k));
        let oc = o.map_or_else(BTreeMap::new, |o| claims(o));
        let nc = n.map_or_else(BTreeMap::new, |n| claims(n));
        // RV3: `span`, NEW's line the row is about (`null` for a claim gone from NEW).
        let change = |change: &str,
                      what: &str,
                      status: Option<Status>,
                      reason: Option<&str>,
                      obl: Vec<String>,
                      at: Option<&Line>| {
            json!({"function": f, "program": entry, "change": change, "what": what,
                "status": status.map(Status::word), "reason": reason, "obligations": obl,
                "span": at.map(|l| span_json(&new.src, l.span))})
        };
        // A claim the wall cap stopped in NEW is not compared.
        let not_compared = |shown: &str, l: &Line, out: &mut Compared| {
            let why = l.reason.as_deref().unwrap_or("");
            out.rows
                .push(("not checked", format!("~ {f}: {shown} not compared: {why}")));
            out.changes.push(change(
                "not_compared",
                shown,
                Some(l.status),
                Some(why),
                Vec::new(),
                Some(l),
            ));
        };
        // Each claim OLD proved: kept, re-proved (one row for the function, below), or lost.
        let mut again = Vec::new();
        let mut all_kept = !nc.is_empty() && oc.len() == nc.len();
        for (key, ls) in &oc {
            if status(ls) != Status::Proved {
                all_kept = false;
                continue;
            }
            let shown = what(key, ls);
            if let Some(w) = nc.get(key).and_then(|d| walled(d)) {
                all_kept = false;
                not_compared(&shown, w, out);
                continue;
            }
            let lost = |reason: String, hint: Option<&str>, out: &mut Compared| {
                let line = format!("~ {f}: {shown} no longer proved: {reason}");
                out.reasons
                    .push(Reason::new("contracts", "proof_lost", Some(f.clone()), line.clone()));
                out.rows.push(("not checked", line));
                if let Some(h) = hint {
                    out.rows.push(("", format!("    hint: {h}")));
                }
                let st = nc.get(key).map(|d| status(d));
                let at = nc.get(key).and_then(|d| first_unproved(d).or(d.first().copied()));
                out.changes
                    .push(change("lost", &shown, st, Some(&reason), hashes(ls), at));
            };
            match nc.get(key) {
                // RT1b: the same obligations, but resting on a changed contract with no proof:
                // shown with its reason below, not kept.
                Some(d)
                    if status(d) == Status::Proved
                        && hashes(d) == hashes(ls)
                        && (d.iter().filter(|l| l.status == Status::Proved).flat_map(|l| &l.assumes))
                            .any(|x| changed_unproved(k, x, touched).is_some()) =>
                {
                    all_kept = false;
                }
                Some(d) if status(d) == Status::Proved && hashes(d) == hashes(ls) => {
                    let because: Vec<&String> = (d.iter().flat_map(|l| &l.assumes))
                        .filter(|x| x.kind == "contract" && changed.contains(generic_of(&x.name)))
                        .map(|x| &x.name)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    out.kept.push(json!({"function": f, "program": entry, "what": shown,
                        "obligations": hashes(d), "callees_changed": because}));
                }
                Some(d) if status(d) == Status::Proved => {
                    all_kept = false;
                    // NEW's words: an invariant's row names its text as edited (H102).
                    let shown = what(key, d);
                    again.push(shown.clone());
                    let mut c = change(
                        "changed",
                        &shown,
                        Some(Status::Proved),
                        None,
                        hashes(d),
                        d.first().copied(),
                    );
                    c["rests_on"] = json!(rests_on(d));
                    out.changes.push(c);
                }
                // Shown as `refuted` below.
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
        if !again.is_empty() {
            let (s, it) = if again.len() == 1 { ("", "its") } else { ("s", "their") };
            let line = format!("proved again: {f} ({it} obligation{s} changed: {})", again.join(", "));
            out.rows.push(("proved", line));
        }
        // A call OLD did not make, not proved, in a function whose every call's `requires` OLD
        // proved: a call replaced by another (`g` by `h`) loses the evidence the old one had.
        let calls = |c: &BTreeMap<String, Vec<&Line>>| -> Vec<Status> {
            (c.iter())
                .filter(|(k, _)| k.starts_with("call "))
                .map(|(_, ls)| status(ls))
                .collect()
        };
        let old_calls = calls(&oc);
        if !old_calls.is_empty() && old_calls.iter().all(|s| *s == Status::Proved) {
            for (key, ls) in nc
                .iter()
                .filter(|(k, _)| k.starts_with("call ") && !oc.contains_key(*k))
            {
                let shown = what(key, ls);
                if let Some(w) = walled(ls) {
                    not_compared(&shown, w, out);
                    continue;
                }
                let Some(l) = first_unproved(ls).filter(|l| l.status != Status::Refuted) else {
                    continue;
                };
                all_kept = false;
                let reason = format!("{}: {}", l.status.word(), l.reason.as_deref().unwrap_or(""));
                let line = format!("~ {f}: {shown} not proved, where every call's `requires` was in OLD: {reason}");
                out.reasons
                    .push(Reason::new("contracts", "proof_lost", Some(f.clone()), line.clone()));
                out.rows.push(("not checked", line));
                if let Some(h) = &l.hint {
                    out.rows.push(("", format!("    hint: {h}")));
                }
                out.changes.push(change(
                    "lost",
                    &shown,
                    Some(l.status),
                    Some(&reason),
                    hashes(ls),
                    Some(l),
                ));
            }
        }
        // Each claim NEW proves that OLD did not.
        for (key, ls) in &nc {
            let before = oc.get(key).map(|o| status(o));
            if status(ls) == Status::Proved && before != Some(Status::Proved) && !ls.is_empty() {
                let shown = what(key, ls);
                out.rows.push(("proved", format!("+ {f}: {shown} proved")));
                let mut c = change(
                    "gained",
                    &shown,
                    Some(Status::Proved),
                    None,
                    hashes(ls),
                    ls.first().copied(),
                );
                c["rests_on"] = json!(rests_on(ls));
                out.changes.push(c);
            }
        }
        // What NEW's proofs assume that OLD's did not, or a callee no longer proved.
        let n_all = n.map_or(&[][..], |n| n.as_slice());
        let o_all = o.map_or(&[][..], |o| o.as_slice());
        for l in n_all {
            *out.statuses.entry(l.status.word()).or_default() += 1;
        }
        let mut seen = BTreeSet::new();
        // An unfolded body is read, not trusted: its edits show as changed obligations instead. An
        // invariant is never a new assumption: a loop not proved makes what rests on it `unknown`,
        // a lost proof (open_questions 1069).
        for x in proved(n_all).filter(|x| x.kind != "unfold" && x.kind != "invariant") {
            if !seen.insert((x.kind, &x.name)) {
                continue;
            }
            // What OLD's proofs assumed: an assumption of an unproved obligation proved nothing.
            let before = proved(o_all).find(|o| o.kind == x.kind && o.name == x.name);
            let a = assumption(x.kind, &x.name);
            let now = x.standing();
            // RT1b: the assumed contract, or one it rests on, has no proof here and something under
            // it changed: the proof stands on a claim nothing checked. Its own reason, beside
            // `assumes` or `assumes_weaker`, so a policy allowing those does not pass it; even
            // where the wall cap stopped the callee.
            let on_changed = changed_unproved(k, x, touched).map(|(g, st, (c, any))| {
                let what = match (any, c == generic_of(g)) {
                    (true, _) => format!(
                        "`{}` and `{k}` can be passed a function value: `{c}` changed",
                        generic_of(g)
                    ),
                    (false, true) => "its body changed".to_string(),
                    (false, false) => format!("`{c}`, which it uses, changed"),
                };
                let line = if g == x.name {
                    format!("~ {f} rests on `{g}`'s contract ({}; {what})", st.word())
                } else {
                    let w = st.word();
                    format!("~ {f} assumes {a}, which rests on `{g}`'s contract ({w}; {what})")
                };
                (line, "assumes_changed", g, Some(st), Some((c, any)))
            });
            let mut rows = Vec::new();
            match before {
                None => rows.push((format!("+ {f} assumes {a}"), "assumes", x.name.as_str(), now, None)),
                Some(o) if o.standing() == Some(Status::Proved) && now != Some(Status::Proved) => {
                    // A callee the wall cap stopped is not compared.
                    let callee = |g: &str| new.lines.get(g).is_some_and(|ls| ls.iter().any(|l| l.wall));
                    if !callee(&x.name) && !x.rests.iter().any(|(g, _)| callee(g)) {
                        let word = now.map_or("unknown", Status::word);
                        let shown = match x.weakest() {
                            Some((g, w)) => format!("rests on `{g}`'s contract: {}", w.word()),
                            None => word.to_string(),
                        };
                        let line = format!("~ {f} assumes {a}, now {shown} (was proved)");
                        rows.push((line, "assumes_weaker", x.name.as_str(), now, None));
                    }
                }
                Some(_) => {}
            }
            rows.extend(on_changed);
            // Where: the first proved line that makes the assumption.
            let at = (n_all.iter())
                .find(|l| l.status == Status::Proved && l.assumes.iter().any(|a| a.kind == x.kind && a.name == x.name))
                .map(|l| span_json(&new.src, l.span));
            for (line, c, name, st, under) in rows {
                all_kept = false;
                out.reasons
                    .push(Reason::new("contracts", c, Some(f.clone()), line.clone()));
                out.rows.push(("not checked", line));
                out.changes
                    .push(json!({"function": f, "program": entry, "change": c, "kind": x.kind,
                    "name": name, "status": st.map(Status::word), "span": at,
                    "touched": under.as_ref().map(|u| &u.0), "fn_value": under.map(|u| u.1)}));
            }
        }
        // A proof resting on a contract refuted here is not shown `kept`.
        if (n_all.iter().flat_map(|l| &l.assumes)).any(|x| x.standing() == Some(Status::Refuted)) {
            all_kept = false;
        }
        // Every refuted obligation of NEW, with its values and the test that shows it.
        for l in n_all.iter().filter(|l| l.status == Status::Refuted) {
            let vs: Vec<String> = l.values.iter().map(|(p, v)| format!("{p} = {v}")).collect();
            let at = proofs::loc(&new.src, l.span);
            let line = format!("{f}: {} refuted at {at}: values {}", l.what, vs.join(", "));
            let reason = Reason::new("contracts", "refuted", Some(f.clone()), line.clone());
            out.reasons.push(reason.plain(refuted_plain(&f, l, &at, &vs)));
            out.rows.push(("refuted", line));
            if let Some(h) = &l.hint {
                out.rows.push(("", format!("    hint: {h}")));
            }
            if let Some(t) = &l.test {
                out.rows
                    .push(("", "    test (paste it; `kio test` fails on it):".into()));
                out.rows.extend(t.lines().map(|x| ("", format!("      {x}"))));
            }
            if let Some(w) = &l.no_test {
                out.rows.push(("", format!("    no test: {w}")));
            }
            let values: serde_json::Map<String, serde_json::Value> =
                (l.values.iter()).map(|(p, v)| (p.clone(), json!(v))).collect();
            out.changes.push(
                json!({"function": f, "program": entry, "change": "refuted", "what": l.what,
                "status": "refuted", "obligations": l.hash.iter().collect::<Vec<_>>(),
                "span": span_json(&new.src, l.span), "values": values,
                "values_ordered": proofs::values_ordered(l), "replay": l.test}),
            );
            all_kept = false;
        }
        // A function whose every proof is the same obligation, proved, though its text or an
        // assumed callee's changed.
        if all_kept && o.is_some() {
            let callees: BTreeSet<&String> = (n_all.iter().flat_map(|l| &l.assumes))
                .filter(|x| x.kind == "contract" && changed.contains(generic_of(&x.name)))
                .map(|x| &x.name)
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
                out.kept_listed += 1;
                // RV3: the function's kept claims are what its `kept:` row says.
                out.kept[kept_from..].iter_mut().for_each(|r| r["listed"] = json!(true));
            }
        }
        out.kept[kept_from..]
            .iter_mut()
            .filter(|r| r.get("listed").is_none())
            .for_each(|r| r["listed"] = json!(false));
    }
}

/// A refuted line as the verdict says it (RV8a): `refund can return -500, breaking ensures 1
/// `..` (refund.kio:4), e.g. paid = 0`; a line without a `result` reads `f: what fails (..)`.
fn refuted_plain(f: &str, l: &Line, at: &str, vs: &[String]) -> String {
    let line = at.rsplit_once(':').map_or(at, |(a, _)| a);
    let mut s = match &l.result {
        Some(r) => format!("{f} can return {r}, breaking {} ({line})", l.what),
        None => format!("{f}: {} fails ({line})", l.what),
    };
    if !vs.is_empty() {
        s.push_str(&format!(", e.g. {}", vs.join(", ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(status: Status, wall: bool) -> Side {
        let mut l = Line::new(
            "ensures",
            "ensures 1 `result > x`".into(),
            lang::Span::default(),
            status,
        );
        l.text = Some("result > x".into());
        l.hash = Some("h".into());
        if wall {
            l.reason = Some("the solver took over 60 s".into());
            l.wall = true;
        }
        Side {
            src: vec![("app.kio".into(), String::new())],
            lines: BTreeMap::from([("f".to_string(), vec![l])]),
        }
    }

    #[test]
    fn a_proof_the_wall_cap_stopped_is_not_compared_and_not_lost() {
        let (old, new) = (side(Status::Proved, false), side(Status::Unknown, true));
        let mut out = Compared::default();
        compare("", None, Some(&old), &new, &BTreeSet::new(), &|_, _| None, &mut out);
        assert!(out.reasons.is_empty());
        assert_eq!(
            out.rows,
            [(
                "not checked",
                "~ f: ensures 1 `result > x` not compared: the solver took over 60 s".to_string()
            )]
        );
        assert_eq!(out.changes[0]["change"], "not_compared");
        // The same `unknown` from the `rlimit` is lost.
        let new = side(Status::Unknown, false);
        let mut out = Compared::default();
        compare("", None, Some(&old), &new, &BTreeSet::new(), &|_, _| None, &mut out);
        assert_eq!(out.reasons.len(), 1);
        assert_eq!(out.reasons[0].kind, "proof_lost");
        assert_eq!(out.reasons[0].what, out.rows[0].1);
    }
}
