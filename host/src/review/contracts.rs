//! H73: the Contracts section. Each function with a contract or a loop invariant (L58b) `main`
//! or a test reaches in NEW, with each clause's and invariant's status from the tests that ran
//! (`tested` with its evaluations, H89, or `not checked` and why) and, with a solver (H83), an
//! `ensures`' proof; its fuel per evaluation and, for a `requires`, the cases properties
//! discarded at it; then every clause and invariant added, removed or changed against OLD, each
//! escalated (exit 3) as a removed test is: kio does not judge whether a change weakens a
//! contract; then the proofs compared (proved.rs).
use super::proved::{self, Compared};
use super::*;
use crate::proofs::{Line, Status};

/// The section's first line: where a clause is evaluated.
const MODE: &str = "contracts are checked in kio test and in this review; kio run does not check them";

/// A suite's NEW tests: their results as set up, or why they did not run.
type NewRun = Result<(Vec<TestResult>, Tests), Vec<serde_json::Value>>;

/// The section's rows, `--json`'s value (`null` when neither side has a contract), its reasons
/// (H88: a clause added, removed or changed, a proof lost, a new assumption: 3; an obligation
/// refuted: 1), and the solver that proved them.
pub(super) struct Section {
    pub rows: Vec<Row>,
    pub value: serde_json::Value,
    pub reasons: Vec<Reason>,
    pub solver: Option<prove::Solver>,
    /// RV3's `summary` counts of the proofs: `{proved, kept, lost, unknown, refuted, contradictory}`.
    pub counts: serde_json::Value,
}

pub(super) fn section(
    suites: &[Suite],
    changes: &[Changes],
    new: &[NewRun],
    given: Option<&prove::Solver>,
    verbose: bool,
) -> Section {
    let (mut rows, mut functions, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    let (mut change_rows, mut reasons) = (Vec::new(), Vec::new());
    let olds: Vec<Option<lang::Program>> = (suites.iter())
        .map(|s| s.old.and_then(|o| kio_host::check_for_tests(&o.1.files).ok()))
        .collect();
    let any = (olds.iter().zip(changes)).any(|(o, c)| {
        [o, &c.new]
            .iter()
            .any(|p| p.as_ref().is_some_and(|p| !clauses(p).is_empty()))
    });
    if !any {
        return Section {
            rows: Vec::new(),
            value: json!(null),
            reasons: Vec::new(),
            solver: None,
            counts: counts(&Compared::default()),
        };
    }
    // The solver `--solver` names, else the pinned z3 on `PATH`; without one, proofs do not run
    // and nothing else changes.
    let solver = match given {
        Some(s) => Ok(s.clone()),
        None => prove::find(None),
    };
    let mut compared = Compared::default();
    // How a row names the solver: `z3`; with `--verbose` its version and rlimit, as `--json` has.
    let note = |solver: &prove::Solver, l: &Line| match verbose {
        true => crate::proofs::solver_note(solver, l),
        false => "z3".to_string(),
    };
    for (i, s) in suites.iter().enumerate() {
        let prefix = s.prefix();
        let old = &olds[i];
        let old_clauses = old.as_ref().map_or_else(Vec::new, clauses);
        let new_clauses = changes[i].new.as_ref().map_or_else(Vec::new, clauses);
        let prog = &s.new.1;
        let span = |c: &lang::ContractClause| {
            let file = c.span.file as usize;
            let (line, col) = lang::line_col(&prog.files[file].1, c.span.start);
            json!({"file": json_path(prog, file), "line": line, "col": col})
        };
        // Every clause added, removed or changed, per function and kind; an invariant per loop.
        let diffs = diff(&old_clauses, &new_clauses);
        for d in &diffs {
            let f = format!("{prefix}{}", d.function);
            let label = match d.kind {
                "invariant" => format!("invariant {}.{}", d.loop_index, d.index),
                k => format!("{k} {}", d.index),
            };
            let line = match (d.change, &d.old) {
                ("changed", Some(o)) => format!("~ {f}: {label} changed: `{}` -> `{}`", shown(o), shown(&d.text)),
                ("added", _) => format!("+ {f}: {label} added: {}", shown(&d.text)),
                _ => format!("- {f}: {label} removed: {}", shown(&d.text)),
            };
            let kind = match (d.kind, d.change) {
                ("invariant", "added") => "invariant_added",
                ("invariant", "removed") => "invariant_removed",
                ("invariant", _) => "invariant_changed",
                // RT1b: an added `requires` narrows what every `ensures` promises; an added
                // `ensures` promises more: a policy allows them apart.
                ("requires", "added") => "requires_added",
                (_, "added") => "ensures_added",
                (_, "removed") => "clause_removed",
                _ => "clause_changed",
            };
            reasons.push(Reason::new("contracts", kind, Some(f.clone()), line.clone()));
            change_rows.push(("not checked", line));
            changed.push(
                json!({"function": f, "program": s.entry, "change": d.change, "kind": d.kind,
                "loop": (d.kind == "invariant").then_some(d.loop_index),
                "index": d.index, "text": d.text, "old_text": d.old}),
            );
        }
        let Some(p) = &changes[i].new else { continue };
        // Both sides proved, when there is a contract to prove (an invariant is proved only in a
        // contracted function, open_questions 1060).
        let contracted = |cs: &[lang::ContractClause]| cs.iter().any(|c| c.kind != lang::ClauseKind::Invariant);
        let sides = match &solver {
            Ok(solver) if contracted(&old_clauses) || contracted(&new_clauses) => {
                let o = (old.as_ref().zip(s.old)).map(|(q, (_, prog))| proved::prove(q, prog, solver));
                let n = proved::prove(p, prog, solver);
                // RT1b: what changed under a function, from what it may run and what those use;
                // RT2a: through every reached function's `requires` and `ensures` too, so a helper
                // a clause calls, or the function being proved, counts.
                let changed = &changes[i].changed;
                let under = std::cell::RefCell::new(BTreeMap::new());
                // RT3a: when `g` can be passed a function value, that value comes from what the
                // proved function `k` reaches; when `k` can be passed one too, from anywhere: any
                // change but a test's counts.
                let tests: BTreeSet<String> = p.tests().into_iter().map(|t| t.name).collect();
                let touched = |k: &str, g: &str| -> Option<(String, bool)> {
                    let generic = |f: &str| f.split('<').next().unwrap_or(f).to_string();
                    let (k, g) = (generic(k), generic(g));
                    let roots = match lang::takes_fn(p, &g) {
                        true if lang::takes_fn(p, &k) => {
                            return changed.iter().find(|c| !tests.contains(*c)).map(|c| (c.clone(), true));
                        }
                        true => vec![g, k],
                        false => vec![g],
                    };
                    (under.borrow_mut().entry(roots.clone()))
                        .or_insert_with(|| {
                            let fs = lang::reachable_with_contracts(p, roots.iter().map(String::as_str));
                            let used = lang::items_used(p, &fs);
                            let first = |k: &&String| changed.contains(*k);
                            (changed.contains(&roots[0]).then(|| roots[0].clone()))
                                .or_else(|| fs.iter().chain(&used).find(first).cloned())
                        })
                        .clone()
                        .map(|c| (c, false))
                };
                proved::compare(&prefix, s.entry, o.as_ref(), &n, changed, &touched, &mut compared);
                Some((solver, n))
            }
            _ => None,
        };
        if new_clauses.is_empty() {
            continue;
        }
        let names: Vec<String> = p.tests().into_iter().map(|t| t.name).collect();
        let reached = lang::reachable(p, names.iter().map(String::as_str).chain(["main"]));
        let run = new[i].as_ref().ok();
        // Each test that ran, with what it may run.
        let reach: Vec<(&TestResult, BTreeSet<String>)> = (run.into_iter().flat_map(|(rs, _)| rs.iter()))
            .map(|r| (r, lang::reachable(p, [r.name.as_str()])))
            .collect();
        let mut keys: Vec<&String> = new_clauses.iter().map(|c| &c.function).collect();
        keys.dedup();
        let keys: Vec<&String> = keys.into_iter().filter(|k| reached.contains(*k)).collect();
        // Each clause's fuel per call and evaluations, from a profiled run of the passing tests
        // that reach one.
        let profiled: BTreeSet<String> = (reach.iter())
            .filter(|(r, fs)| r.error.is_none() && keys.iter().any(|k| fs.contains(*k)))
            .map(|(r, _)| r.name.clone())
            .collect();
        let counted = match run {
            Some((_, t)) if !profiled.is_empty() => rerun(t, &profiled),
            _ => Rerun::default(),
        };
        let fuel = &counted.fuel;
        let evaluated =
            |k: &str, label: &str| (counted.evaluated.get(&format!("{k}{{{label}}}")).copied()).unwrap_or((0, 0));
        let (seed, cases) = run.map_or((0, 0), |(_, t)| (t.seed, t.cases));
        // Why each function's clauses are not `tested` (`None`: they are).
        let why_of = |k: &String| -> Option<String> {
            let by: Vec<&TestResult> = reach.iter().filter(|(_, fs)| fs.contains(k)).map(|(r, _)| *r).collect();
            let failed: Vec<&str> = by
                .iter()
                .filter(|r| r.error.is_some())
                .map(|r| r.name.as_str())
                .collect();
            match () {
                _ if run.is_none() => Some("the tests do not run".to_string()),
                _ if by.is_empty() => Some("reached by no test".to_string()),
                _ if !failed.is_empty() => Some(format!("a test that reaches it failed: {}", failed.join(", "))),
                _ => None,
            }
        };
        // A callee's best evidence, as an assumption names it: its proof when `proved` or
        // `refuted`, else `tested` when its tests evaluated each of its clauses (H89), else its
        // proof's status.
        let tested = |g: &str| {
            keys.iter().any(|k| *k == g)
                && why_of(&g.to_string()).is_none()
                && (new_clauses.iter())
                    .filter(|c| c.function == g && c.kind != lang::ClauseKind::Invariant)
                    .all(|c| evaluated(g, &label(c)).0 > 0)
        };
        let evidence = |g: &str, s: Option<Status>| -> &'static str {
            match s {
                Some(st @ (Status::Proved | Status::Refuted)) => st.word(),
                _ if tested(g) => "tested",
                _ => s.map_or("unknown", Status::word),
            }
        };
        let assumes_row = |l: &Line| -> Option<Row> {
            let a: Vec<String> = (l.assumes.iter())
                .map(|x| match (x.kind, x.weakest()) {
                    ("contract", None) => format!("`{}`'s contract ({})", x.name, evidence(&x.name, x.status)),
                    // What it rests on, weakest first: its proof's word, and `tested` beside it.
                    ("contract", Some((g, w))) => {
                        let also = match *w {
                            Status::Proved | Status::Refuted => "",
                            _ if tested(g) => ", tested",
                            _ => "",
                        };
                        format!(
                            "`{}`'s contract ({}; rests on `{g}`'s contract: {}{also})",
                            x.name,
                            evidence(&x.name, x.status),
                            w.word()
                        )
                    }
                    _ => crate::proofs::uncontracted(x),
                })
                .collect();
            (!a.is_empty()).then(|| ("", format!("      assumes {}", a.join(", "))))
        };
        let proof_json = |l: &Line, src: &[(String, String)], solver: &prove::Solver| {
            let mut v = crate::proofs::json(src, solver, std::slice::from_ref(l)).remove(0);
            for (j, x) in v["assumes"].as_array_mut().into_iter().flatten().zip(&l.assumes) {
                if j["kind"] == "contract" {
                    j["status"] = json!(evidence(&x.name, x.status));
                    for (r, (g, s)) in j["rests_on"].as_array_mut().into_iter().flatten().zip(&x.rests) {
                        r["status"] = json!(evidence(g, Some(*s)));
                    }
                }
            }
            v
        };
        for k in keys.iter().copied() {
            let f = format!("{prefix}{k}");
            let clauses: Vec<&lang::ContractClause> = new_clauses.iter().filter(|c| c.function == *k).collect();
            let by: Vec<&TestResult> = reach.iter().filter(|(_, fs)| fs.contains(k)).map(|(r, _)| *r).collect();
            let examples = by.iter().filter(|r| r.prop.is_none()).count();
            let props: Vec<&PropInfo> = by.iter().filter_map(|r| r.prop.as_ref()).collect();
            let ran = examples + props.iter().map(|p| p.compiled - p.discarded).sum::<usize>();
            let why = why_of(k);
            let invariants = clauses.iter().filter(|c| c.kind == lang::ClauseKind::Invariant).count();
            let n = clauses.len() - invariants;
            let mut counts = Vec::new();
            if n > 0 {
                counts.push(format!("{n} {}", if n == 1 { "clause" } else { "clauses" }));
            }
            if invariants > 0 {
                let s = if invariants == 1 { "" } else { "s" };
                counts.push(format!("{invariants} invariant{s}"));
            }
            let head = format!("{f}: {}", counts.join(", "));
            let line = match &why {
                None => format!(
                    "{head}; reached by {} and {} ({})",
                    count(examples, "test", "tests"),
                    count(props.len(), "property", "properties"),
                    count(ran, "case", "cases")
                ),
                Some(w) => format!("{head}; {w}"),
            };
            rows.push((if why.is_none() { "tested" } else { "not checked" }, line));
            let lines: &[Line] = (sides.as_ref())
                .and_then(|(_, n)| n.lines.get(k))
                .map_or(&[], Vec::as_slice);
            let refusal = lines.iter().find(|l| l.kind == "fragment");
            let (mut clause_json, mut discarded) = (Vec::new(), Vec::new());
            for c in clauses {
                let label = label(c);
                let invariant = c.kind == lang::ClauseKind::Invariant;
                // Evaluated by the passing tests' runs (H89); `--json` null when the tests do not run.
                let (times, in_tests) = evaluated(k, &label);
                let vacuous = match invariant {
                    true => "vacuous: it names no local the loop assigns and not the range variable",
                    false => "vacuous: it names no parameter and not `result`",
                };
                let why = why
                    .clone()
                    .or_else(|| (c.vacuous).then(|| vacuous.to_string()))
                    .or_else(|| (times == 0).then(|| "no test evaluated it".to_string()));
                // The clause, then its proof's word, then what the tests found; the row's label is
                // its status.
                let mut line = match invariant {
                    // L58b: an invariant with where it is, its function holding several loops.
                    true => {
                        let file = c.span.file as usize;
                        let (l, col) = lang::line_col(&prog.files[file].1, c.span.start);
                        let at = ascii(&format!("{}:{l}:{col}", json_path(prog, file)));
                        format!("  {label} `{}` at {at}", shown(&c.text))
                    }
                    false => format!("  {label}: {}", shown(&c.text)),
                };
                let mut tests = match &why {
                    Some(w) => format!("; not checked ({w})"),
                    None => format!(
                        "; tested: evaluated {} in {} (reach: {})",
                        count(times as usize, "time", "times"),
                        count(in_tests, "test", "tests"),
                        count(ran, "case", "cases")
                    ),
                };
                let per_call = fuel.get(&format!("{k}{{{label}}}")).copied();
                if let (Some(n), true) = (per_call, verbose) {
                    tests += &format!("; fuel {n} per {}", if invariant { "evaluation" } else { "call" });
                }
                let mut of = None;
                if c.kind == lang::ClauseKind::Requires && !props.is_empty() {
                    let n: usize = props.iter().filter_map(|p| p.discards.get(&(k.clone(), c.index))).sum();
                    let total: usize = props.iter().map(|p| p.compiled).sum();
                    tests += &format!("; discarded {n} of {total} property cases");
                    discarded.push(json!({"clause": label, "cases": n, "of": total}));
                    of = Some((n, total));
                }
                // An `ensures`' proof (a `requires` is what callers establish); a function outside
                // the fragment, its refusal.
                let proof = match c.kind {
                    lang::ClauseKind::Requires => None,
                    lang::ClauseKind::Ensures => (lines.iter())
                        .find(|l| l.kind == "ensures" && l.clause == Some(c.index as u32))
                        .or(refusal),
                    // H102: an invariant's O5 and O6, its first line not proved, else its O6.
                    lang::ClauseKind::Invariant => {
                        let own: Vec<&Line> = (lines.iter())
                            .filter(|l| l.invariant == Some((c.loop_index as u32, c.index as u32)))
                            .filter(|l| l.kind == "invariant_entry" || l.kind == "invariant_kept")
                            .collect();
                        (own.iter().copied())
                            .find(|l| l.status != Status::Proved)
                            .or(own.last().copied())
                            .or(refusal)
                    }
                };
                let mut status = if why.is_none() { "tested" } else { "not checked" };
                let mut tag = status;
                let mut extra = None;
                if let (Some(l), Some((solver, n))) = (proof, &sides) {
                    // A vacuous clause stays `not checked`: its proof says nothing of the call.
                    match l.status {
                        _ if c.vacuous => tests += "; its proof says nothing (vacuous)",
                        Status::Proved => {
                            (status, tag) = ("proved", "proved");
                            line += &format!(" ({})", note(solver, l));
                            // Proved for every input: what the tests found is `--verbose`'s.
                            if !verbose {
                                tests.clear();
                            }
                        }
                        Status::Refuted => {
                            (status, tag) = ("refuted", "refuted");
                            line += &format!(" (at {}, below)", crate::proofs::loc(&n.src, l.span));
                        }
                        Status::Contradictory => {
                            status = if why.is_none() { status } else { "contradictory" };
                            tests += "; proof contradictory: its assumptions contradict";
                        }
                        Status::Unknown if l.kind == "fragment" => tests += "; proof unknown: not in fragment (below)",
                        Status::Unknown => {
                            tests += &format!("; proof unknown: {}", l.reason.as_deref().unwrap_or(""));
                            extra = l.hint.as_ref().map(|h| ("", format!("      hint: {h}")));
                        }
                    }
                }
                line += &tests;
                rows.push((tag, line));
                rows.extend(extra);
                if let Some(l) = proof.filter(|l| l.kind != "fragment") {
                    rows.extend(assumes_row(l));
                }
                let d = diffs.iter().find(|d| {
                    (d.function == *k && d.change != "removed" && d.kind == c.kind())
                        && (d.loop_index, d.index) == (c.loop_index, c.index)
                });
                let proof_value = match (proof, &sides) {
                    (Some(l), Some((solver, n))) => proof_json(l, &n.src, solver),
                    _ => json!(null),
                };
                clause_json.push(json!({
                    "kind": c.kind(), "loop": invariant.then_some(c.loop_index), "index": c.index,
                    "text": c.text, "span": span(c),
                    "status": status, "why": why,
                    "tests": examples + props.len(), "cases": ran, "seed": seed, "cases_per_property": cases,
                    "evaluated": run.is_some().then_some(times), "tests_evaluating": run.is_some().then_some(in_tests),
                    "fuel_per_call": per_call, "discarded": of.map(|o| o.0),
                    "change": d.map(|d| d.change), "old_text": d.and_then(|d| d.old.clone()),
                    "proof": proof_value,
                }));
            }
            // The function's other obligations: O1 at its calls, O2 and O4 (proved ones counted),
            // a contradiction, a refusal.
            let mut obligations = json!(null);
            if let Some((solver, n)) = &sides {
                // An invariant's O5 and O6 are on its own row (H102); its stops are counted here.
                let others: Vec<&Line> = (lines.iter())
                    .filter(|l| !matches!(l.kind, "ensures" | "invariant_entry" | "invariant_kept"))
                    .collect();
                let overflow = |l: &&Line| matches!(l.kind, "no_overflow" | "clause_overflow" | "invariant_stop");
                // Proved O2s and O4s counted per stop: `no overflow`, `index in bounds`, ...
                let mut stops: Vec<(&str, usize)> = Vec::new();
                for l in others.iter().filter(|l| overflow(l) && l.status == Status::Proved) {
                    let stop = l.stop.unwrap_or("no overflow");
                    match stops.iter_mut().find(|(s, _)| *s == stop) {
                        Some((_, n)) => *n += 1,
                        None => stops.push((stop, 1)),
                    }
                }
                for (stop, ok) in stops {
                    let z3 = match verbose {
                        true => format!("z3 {}", solver.version),
                        false => "z3".to_string(),
                    };
                    let ok = count(ok, "obligation", "obligations");
                    rows.push(("proved", format!("  {stop}: {ok} proved ({z3})")));
                }
                for l in others.iter().filter(|l| !(overflow(l) && l.status == Status::Proved)) {
                    let at = crate::proofs::loc(&n.src, l.span);
                    let (tag, said) = match l.status {
                        Status::Proved => ("proved", format!("proved ({})", note(solver, l))),
                        Status::Refuted => ("refuted", "refuted (below)".to_string()),
                        st => (
                            "not checked",
                            format!("proof {}: {}", st.word(), l.reason.as_deref().unwrap_or("")),
                        ),
                    };
                    rows.push((tag, format!("  {} at {at}: {said}", l.what)));
                    if let (Some(h), false) = (&l.hint, l.status == Status::Refuted) {
                        rows.push(("", format!("      hint: {h}")));
                    }
                    rows.extend(assumes_row(l));
                }
                obligations = json!(others.iter().map(|l| proof_json(l, &n.src, solver)).collect::<Vec<_>>());
            }
            functions.push(
                json!({"function": f, "program": s.entry, "clauses": clause_json, "discarded": discarded,
                "status": if why.is_none() { "tested" } else { "not checked" }, "why": why,
                "obligations": obligations}),
            );
        }
    }
    rows.insert(0, ("tested", MODE.to_string()));
    rows.extend(change_rows);
    let (not_run, found) = match &solver {
        Ok(s) => (json!(null), Some(s.clone())),
        Err(e) => {
            let mut line = format!(
                "no solver: proofs not run (z3 {} on PATH, or --solver)",
                prove::version()
            );
            // Found, but not the pinned release: say which.
            if !e.starts_with("no solver: ") {
                line += &format!(": {e}");
            }
            rows.push(("not checked", line.clone()));
            rows.push(("", format!("  hint: {}", prove::FIND_HINT)));
            (json!({"why": line, "hint": prove::FIND_HINT}), None)
        }
    };
    rows.extend(std::mem::take(&mut compared.rows));
    let solver_json = found
        .as_ref()
        .map(|s| json!({"version": s.version, "path": s.path.display().to_string(), "sha256": s.binary_sha256}));
    let value = json!({
        "note": MODE, "functions": functions, "changes": changed,
        // Set by `mutants` once they ran.
        "mutants": null,
        "solver": solver_json, "not_run": not_run,
        "proof_changes": compared.changes, "kept": compared.kept,
    });
    reasons.append(&mut compared.reasons);
    Section {
        rows,
        value,
        reasons,
        solver: found,
        counts: counts(&compared),
    }
}

/// The proofs' counts as the page shows them: NEW's obligations by status, the functions with a
/// `kept:` row, the claims no longer proved (RV3).
fn counts(c: &Compared) -> serde_json::Value {
    let n = |w: &str| c.statuses.get(w).copied().unwrap_or(0);
    let lost = c.changes.iter().filter(|ch| ch["change"] == "lost").count();
    json!({"proved": n("proved"), "kept": c.kept_listed, "lost": lost, "unknown": n("unknown"),
        "refuted": n("refuted"), "contradictory": n("contradictory")})
}

/// Each clause and invariant whose proof settles it, `proved` or `refuted`, by function (as the
/// page names it) and label: its mutants that survive are not listed (a survivor is a boundary no
/// test evaluates, and the proof covers every input).
pub(super) fn settled(value: &serde_json::Value) -> BTreeMap<(String, String), &'static str> {
    let mut out = BTreeMap::new();
    for f in value["functions"].as_array().into_iter().flatten() {
        for c in f["clauses"].as_array().into_iter().flatten() {
            let status = match c["status"].as_str() {
                Some("proved") => "proved",
                Some("refuted") => "refuted",
                _ => continue,
            };
            let label = match c["kind"].as_str().unwrap_or_default() {
                "invariant" => format!("invariant {}.{}", c["loop"], c["index"]),
                k => format!("{k} {}", c["index"]),
            };
            out.insert((f["function"].as_str().unwrap_or_default().to_string(), label), status);
        }
    }
    out
}

/// The mutants of `ensures` clauses and invariants, once they ran, added to the section: the
/// count of those not of a `settled` clause, and how many survivors of a settled one are not
/// listed (`--json` counts them all).
pub(super) fn mutants(
    section: &mut Section,
    mutants: &serde_json::Value,
    settled: &BTreeMap<(String, String), &'static str>,
) {
    if section.value.is_null() {
        return;
    }
    let clause_mutants: Vec<&serde_json::Value> = (mutants["rows"].as_array().into_iter().flatten())
        .filter(|m| !m["clause"].is_null())
        .collect();
    let of_settled = |m: &serde_json::Value| {
        let key = (
            m["function"].as_str().unwrap_or_default().to_string(),
            m["clause"].as_str().unwrap_or_default().to_string(),
        );
        settled.get(&key).copied()
    };
    let count = |invariant: bool, shown: bool| {
        let of: Vec<&&serde_json::Value> = (clause_mutants.iter())
            .filter(|m| m["clause"].as_str().is_some_and(|c| c.starts_with("invariant ")) == invariant)
            .filter(|m| !shown || of_settled(m).is_none())
            .collect();
        (of.iter().filter(|m| !m["killed_by"].is_null()).count(), of.len())
    };
    let killed = clause_mutants.iter().filter(|m| !m["killed_by"].is_null()).count();
    let (ensures, invariants) = (count(false, true), count(true, true));
    let mut each = Vec::new();
    if ensures.1 > 0 {
        each.push(format!("{} of {} ensures mutants killed", ensures.0, ensures.1));
    }
    if invariants.1 > 0 {
        each.push(format!("{} of {} invariant mutants killed", invariants.0, invariants.1));
    }
    if !each.is_empty() {
        (section.rows).push(("tested", format!("mutants: contracts: {}", each.join(", "))));
    }
    // The survivors of a proved or refuted clause, per status: not listed in Tests.
    for word in ["proved", "refuted"] {
        let of: Vec<&&serde_json::Value> = (clause_mutants.iter())
            .filter(|m| m["killed_by"].is_null() && m["stopped_by"].is_null() && of_settled(m) == Some(word))
            .collect();
        if of.is_empty() {
            continue;
        }
        let clauses: BTreeSet<(&str, &str)> = (of.iter())
            .map(|m| {
                (
                    m["function"].as_str().unwrap_or_default(),
                    m["clause"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        let the = if clauses.len() == 1 {
            "the clause is"
        } else {
            "the clauses are"
        };
        let n = super::count(of.len(), "survivor", "survivors");
        (section.rows).push((word, format!("clause mutants: {n} not listed, {the} {word}")));
    }
    let all = (count(false, false), count(true, false));
    section.value["mutants"] = json!({"killed": killed, "total": clause_mutants.len(),
        "invariants": {"killed": all.1 .0, "total": all.1 .1}});
}

/// A clause or invariant added, removed or changed: its function, kind, loop (an invariant's),
/// index (OLD's for a removed one), text and, changed, OLD's text.
struct Diff {
    function: String,
    change: &'static str,
    kind: &'static str,
    loop_index: usize,
    index: usize,
    text: String,
    old: Option<String>,
}

/// `p`'s contract clauses and invariants.
fn clauses(p: &lang::Program) -> Vec<lang::ContractClause> {
    lang::contract_clauses(p)
}

/// A clause's or an invariant's name on the page and its profile row: `ensures 1`,
/// `invariant 1.2` (L58's `L.K`).
pub(super) fn label(c: &lang::ContractClause) -> String {
    match c.kind {
        lang::ClauseKind::Invariant => format!("invariant {}.{}", c.loop_index, c.index),
        _ => format!("{} {}", c.kind(), c.index),
    }
}

/// `new`'s clauses against `old`'s, per function and kind, an invariant per function and loop
/// (`L`): a clause with the tokens of one on the other side is the same; the rest are paired in
/// order as changed, and those left over added or removed. Text is compared, never judged: no
/// change is called a weakening.
fn diff(old: &[lang::ContractClause], new: &[lang::ContractClause]) -> Vec<Diff> {
    let keys: BTreeSet<(&str, &str, usize)> = (old.iter().chain(new))
        .map(|c| (c.function.as_str(), c.kind(), c.loop_index))
        .collect();
    let mut out = Vec::new();
    for (f, kind, loop_index) in keys {
        let side = |cs: &'_ [lang::ContractClause]| -> Vec<(usize, String, String)> {
            (cs.iter()
                .filter(|c| c.function == f && c.kind() == kind && c.loop_index == loop_index))
            .map(|c| (c.index, c.text.clone(), token_text(&c.text)))
            .collect()
        };
        let (mut o, mut n) = (side(old), side(new));
        n.retain(|(_, _, t)| match o.iter().position(|(_, _, u)| u == t) {
            Some(j) => {
                o.remove(j);
                false
            }
            None => true,
        });
        let paired = o.len().min(n.len());
        for ((_, ot, _), (i, nt, _)) in o.iter().zip(&n) {
            out.push(Diff {
                function: f.to_string(),
                change: "changed",
                kind,
                loop_index,
                index: *i,
                text: nt.clone(),
                old: Some(ot.clone()),
            });
        }
        for (i, t, _) in &n[paired..] {
            out.push(Diff {
                function: f.to_string(),
                change: "added",
                kind,
                loop_index,
                index: *i,
                text: t.clone(),
                old: None,
            });
        }
        for (i, t, _) in &o[paired..] {
            out.push(Diff {
                function: f.to_string(),
                change: "removed",
                kind,
                loop_index,
                index: *i,
                text: t.clone(),
                old: None,
            });
        }
    }
    out
}

/// What the profiled rerun of the tests `names` of `t` found (H73, H89).
#[derive(Default)]
struct Rerun {
    /// Each clause's fuel per call (`f{ensures 1}`: inclusive fuel over calls), over every run.
    fuel: BTreeMap<String, u64>,
    /// Each clause's evaluations, over example tests and the property cases not discarded, and
    /// the tests whose run evaluated it (a property once).
    evaluated: BTreeMap<String, (u64, usize)>,
}

/// The tests `names` of `t` run again, each run profiled on its own: an example test once, a
/// property case by case, so a discarded case's evaluations are left out of the counts (its fuel
/// is not).
fn rerun(t: &Tests, names: &BTreeSet<String>) -> Rerun {
    let clause = |n: &str| n.ends_with('}') && n.contains('{');
    let mut run = t.setup.tests();
    let all = run.program.tests();
    let mut merged = Profile::default();
    let mut out = Rerun::default();
    for name in names {
        let tf = test_fn(&all, name);
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut take = |p: &Profile, counted: bool| {
            merged.merge(p);
            for (n, r) in p.rows().into_iter().filter(|(n, _)| counted && clause(n)) {
                *counts.entry(n.to_string()).or_default() += r.calls;
            }
        };
        if tf.inputs.is_empty() {
            let sink: Arc<Mutex<(Profile, u64)>> = Arc::default();
            run.setup.profile = Some(sink.clone());
            run_test(&run, tf);
            take(&sink.lock().unwrap_or_else(PoisonError::into_inner).0, true);
        } else {
            // The cases as `run_property` runs them; this test passed, so every case runs.
            let (setup, seed) = (&run.setup, run.seed);
            ordered(
                run.jobs,
                run.cases,
                || {
                    let local = setup.tests();
                    let m = lang::lower::lower_entry(&local.program, &lang::CapTable::v0(), name);
                    let tys: Vec<lang::ir::Ty> = lang::prop::inputs(&m).into_iter().map(|(_, ty)| ty).collect();
                    let t = test_fn(&local.program.tests(), name).clone();
                    (local, t, m, tys)
                },
                |(local, t, m, tys), i| {
                    let sink: Arc<Mutex<(Profile, u64)>> = Arc::default();
                    local.setup.profile = Some(sink.clone());
                    let values = prop_case(m, tys, seed, i);
                    let (verdict, _, _) = run_case(local, t, &values, lang::prop::rng_seed(seed, i as u64));
                    let p = std::mem::take(&mut sink.lock().unwrap_or_else(PoisonError::into_inner).0);
                    (matches!(verdict, Verdict::Pass), p)
                },
                |(pass, p)| {
                    take(&p, pass);
                    true
                },
            );
        }
        for (n, c) in counts.into_iter().filter(|(_, c)| *c > 0) {
            let e = out.evaluated.entry(n).or_default();
            e.0 += c;
            e.1 += 1;
        }
    }
    out.fuel = (merged.rows().into_iter())
        .filter(|(n, _)| clause(n))
        .map(|(n, r)| (n.to_string(), r.inclusive / r.calls.max(1)))
        .collect();
    out
}

/// Program text as the page shows it: one line, ASCII.
fn shown(t: &str) -> String {
    crate::proofs::shown(t)
}
