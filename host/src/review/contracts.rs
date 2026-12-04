//! H73: the Contracts section. Each contracted function `main` or a test reaches in NEW, with
//! each clause's status from the tests that ran (`tested by N cases`, or `not checked` and why;
//! never `enforced` or `proved`), its fuel per call and, for a `requires`, the cases properties
//! discarded at it; then every clause added, removed or changed against OLD, each escalated
//! (exit 3) as a removed test is: kio does not judge whether a change weakens a contract.
use super::*;

/// The section's first line: where a clause is evaluated.
const MODE: &str = "contracts are checked in kio test and in this review; kio run does not check them";

/// A suite's NEW tests: their results as set up, or why they did not run.
type NewRun = Result<(Vec<TestResult>, Tests), Vec<serde_json::Value>>;

/// The section's rows, `--json`'s value (`null` when neither side has a contract) and whether a
/// clause was added, removed or changed.
pub(super) fn section(
    suites: &[Suite],
    changes: &[Changes],
    new: &[NewRun],
    mutants: &serde_json::Value,
) -> (Vec<Row>, serde_json::Value, bool) {
    let (mut rows, mut functions, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    let mut change_rows = Vec::new();
    let mut any = false;
    for (i, s) in suites.iter().enumerate() {
        let prefix = s.prefix();
        let old = s.old.and_then(|o| kio_host::check_for_tests(&o.1.files).ok());
        let old_clauses = old.as_ref().map_or_else(Vec::new, lang::contract_clauses);
        let new_clauses = changes[i].new.as_ref().map_or_else(Vec::new, lang::contract_clauses);
        any |= !old_clauses.is_empty() || !new_clauses.is_empty();
        let prog = &s.new.1;
        let span = |c: &lang::ContractClause| {
            let file = c.span.file as usize;
            let (line, col) = lang::line_col(&prog.files[file].1, c.span.start);
            json!({"file": json_path(prog, file), "line": line, "col": col})
        };
        // Every clause added, removed or changed, per function and kind.
        let diffs = diff(&old_clauses, &new_clauses);
        for d in &diffs {
            let f = format!("{prefix}{}", d.function);
            let line = match (d.change, &d.old) {
                ("changed", Some(o)) => format!(
                    "~ {f}: {} {} changed: `{}` -> `{}`",
                    d.kind,
                    d.index,
                    shown(o),
                    shown(&d.text)
                ),
                ("added", _) => format!("+ {f}: {} {} added: {}", d.kind, d.index, shown(&d.text)),
                _ => format!("- {f}: {} {} removed: {}", d.kind, d.index, shown(&d.text)),
            };
            change_rows.push(("not checked", line));
            changed.push(
                json!({"function": f, "program": s.entry, "change": d.change, "kind": d.kind,
                "index": d.index, "text": d.text, "old_text": d.old}),
            );
        }
        let Some(p) = &changes[i].new else { continue };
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
        // Each clause's fuel per call, from a profiled run of the passing tests that reach one.
        let profiled: BTreeSet<String> = (reach.iter())
            .filter(|(r, fs)| r.error.is_none() && keys.iter().any(|k| fs.contains(*k)))
            .map(|(r, _)| r.name.clone())
            .collect();
        let fuel = match run {
            Some((_, t)) if !profiled.is_empty() => fuel_per_call(t, &profiled),
            _ => BTreeMap::new(),
        };
        let (seed, cases) = run.map_or((0, 0), |(_, t)| (t.seed, t.cases));
        for k in keys {
            let f = format!("{prefix}{k}");
            let clauses: Vec<&lang::ContractClause> = new_clauses.iter().filter(|c| c.function == *k).collect();
            let by: Vec<&TestResult> = reach.iter().filter(|(_, fs)| fs.contains(k)).map(|(r, _)| *r).collect();
            let failed: Vec<&str> = by
                .iter()
                .filter(|r| r.error.is_some())
                .map(|r| r.name.as_str())
                .collect();
            let examples = by.iter().filter(|r| r.prop.is_none()).count();
            let props: Vec<&PropInfo> = by.iter().filter_map(|r| r.prop.as_ref()).collect();
            let ran = examples + props.iter().map(|p| p.compiled - p.discarded).sum::<usize>();
            let why = match () {
                _ if run.is_none() => Some("the tests do not run".to_string()),
                _ if by.is_empty() => Some("reached by no test".to_string()),
                _ if !failed.is_empty() => Some(format!("a test that reaches it failed: {}", failed.join(", "))),
                _ => None,
            };
            let n = clauses.len();
            let head = format!("{f}: {n} {}", if n == 1 { "clause" } else { "clauses" });
            let line = match &why {
                None => format!(
                    "{head}; reached by {examples} {} and {} {} ({ran} cases)",
                    if examples == 1 { "test" } else { "tests" },
                    props.len(),
                    if props.len() == 1 { "property" } else { "properties" }
                ),
                Some(w) => format!("{head}; {w}"),
            };
            rows.push((if why.is_none() { "tested" } else { "not checked" }, line));
            let (mut clause_json, mut discarded) = (Vec::new(), Vec::new());
            for c in clauses {
                let label = format!("{} {}", c.kind(), c.index);
                let why = why
                    .clone()
                    .or_else(|| (c.vacuous).then(|| "vacuous: it names no parameter and not `result`".to_string()));
                let mut line = format!("  {label}: {}: ", shown(&c.text));
                match &why {
                    Some(w) => line += &format!("not checked ({w})"),
                    None => line += &format!("tested by {ran} cases (seed {seed}, {cases} cases a property)"),
                }
                let per_call = fuel.get(&format!("{k}{{{label}}}")).copied();
                if let Some(n) = per_call {
                    line += &format!("; fuel {n} per call");
                }
                let mut of = None;
                if c.requires && !props.is_empty() {
                    let n: usize = props.iter().filter_map(|p| p.discards.get(&(k.clone(), c.index))).sum();
                    let total: usize = props.iter().map(|p| p.compiled).sum();
                    line += &format!("; discarded {n} of {total} property cases");
                    discarded.push(json!({"clause": label, "cases": n, "of": total}));
                    of = Some((n, total));
                }
                rows.push((if why.is_none() { "tested" } else { "not checked" }, line));
                let d = diffs
                    .iter()
                    .find(|d| d.function == *k && d.change != "removed" && d.kind == c.kind() && d.index == c.index);
                clause_json.push(json!({
                    "kind": c.kind(), "index": c.index, "text": c.text, "span": span(c),
                    "status": if why.is_none() { "tested" } else { "not checked" }, "why": why,
                    "tests": examples + props.len(), "cases": ran, "seed": seed, "cases_per_property": cases,
                    "fuel_per_call": per_call, "discarded": of.map(|o| o.0),
                    "change": d.map(|d| d.change), "old_text": d.and_then(|d| d.old.clone()),
                }));
            }
            functions.push(
                json!({"function": f, "program": s.entry, "clauses": clause_json, "discarded": discarded,
                "status": if why.is_none() { "tested" } else { "not checked" }, "why": why}),
            );
        }
    }
    if !any {
        return (Vec::new(), json!(null), false);
    }
    rows.insert(0, ("tested", MODE.to_string()));
    rows.extend(change_rows);
    // The mutants of `ensures` clauses: a survivor is a boundary no test evaluates.
    let clause_mutants: Vec<&serde_json::Value> = (mutants["rows"].as_array().into_iter().flatten())
        .filter(|m| !m["clause"].is_null())
        .collect();
    let killed = clause_mutants.iter().filter(|m| !m["killed_by"].is_null()).count();
    if !clause_mutants.is_empty() {
        let line = format!(
            "mutants: contracts: {killed} of {} ensures mutants killed",
            clause_mutants.len()
        );
        rows.push(("tested", line));
    }
    let value = json!({
        "note": MODE, "functions": functions, "changes": changed,
        "mutants": {"killed": killed, "total": clause_mutants.len()},
    });
    let escalate = !value["changes"].as_array().is_none_or(Vec::is_empty);
    (rows, value, escalate)
}

/// A clause added, removed or changed: its function, kind, index (OLD's for a removed one), text
/// and, changed, OLD's text.
struct Diff {
    function: String,
    change: &'static str,
    kind: &'static str,
    index: usize,
    text: String,
    old: Option<String>,
}

/// `new`'s clauses against `old`'s, per function and kind: a clause with the tokens of one on
/// the other side is the same; the rest are paired in order as changed, and those left over
/// added or removed. Text is compared, never judged: no change is called a weakening.
fn diff(old: &[lang::ContractClause], new: &[lang::ContractClause]) -> Vec<Diff> {
    let keys: BTreeSet<(&str, &str)> = (old.iter().chain(new))
        .map(|c| (c.function.as_str(), c.kind()))
        .collect();
    let mut out = Vec::new();
    for (f, kind) in keys {
        let side = |cs: &'_ [lang::ContractClause]| -> Vec<(usize, String, String)> {
            (cs.iter().filter(|c| c.function == f && c.kind() == kind))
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
                index: *i,
                text: t.clone(),
                old: None,
            });
        }
    }
    out
}

/// Each clause's fuel per call (`f{ensures 1}`: inclusive fuel over calls), from the tests
/// `names` of `t` run again with every run profiled.
fn fuel_per_call(t: &Tests, names: &BTreeSet<String>) -> BTreeMap<String, u64> {
    let mut run = t.setup.tests();
    let profile: Arc<Mutex<(Profile, u64)>> = Arc::default();
    run.setup.profile = Some(profile.clone());
    let all = run.program.tests();
    for name in names {
        run_test(&run, test_fn(&all, name));
    }
    let p = profile.lock().unwrap_or_else(PoisonError::into_inner);
    (p.0.rows().into_iter())
        .filter(|(n, _)| n.ends_with('}') && n.contains('{'))
        .map(|(n, r)| (n.to_string(), r.inclusive / r.calls.max(1)))
        .collect()
}

/// Program text as the page shows it: one line, ASCII.
fn shown(t: &str) -> String {
    ascii_chars(&t.split_whitespace().collect::<Vec<_>>().join(" "))
}
