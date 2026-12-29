//! R1b1: generated mutants. Each is NEW's text with one token-level edit in a changed function
//! that a `main` (the root's or an entry's) and a test reach, checked, then run on the tests that
//! reach it through `kio test`'s path (fresh sandboxes, the test grants only), stopping at the
//! first failure. R1b2: the mutants of a mutations file (`--mutations`), run the same way.
//! H69: each constant such a function reads is one site more, its users' tests run on it.
use super::*;
use lang::lex::{Kind, Token};

/// `--mutants` unless given, and its most.
pub(super) const DEFAULT: usize = 20;
pub(super) const MAX: usize = 500;

/// A test's fuel in a mutant run: this many times what it used on NEW.
const FUEL_FACTOR: u64 = 10;

/// The wall time every mutant run together may take; past it the run stops, an `error`.
const BUDGET_SECS: u64 = 300;

/// One edit of NEW's text: in run `run`'s program (in `run`'s `runs`), file `file`, bytes
/// `start..end` become `to`, inside function `key`, shown as `func` (`FILE: key` for an entry's).
/// `places`: per run, where the same edit falls in its program (`file`, `start`, `end`), when the
/// function is there with the same text and runs as here; that run's tests run it there.
/// `constant`: `key` is a constant, whose literal the edit changes.
struct Site {
    run: usize,
    file: usize,
    start: usize,
    end: usize,
    to: String,
    func: String,
    key: String,
    places: Places,
    constant: bool,
    /// An edit of this `ensures` clause (H73) or invariant (L58b) of `key`: `ensures 1`,
    /// `invariant 1.2`.
    clause: Option<String>,
}

/// Per run, where an edit or a constant falls in its program (`file`, `start`, `end`).
type Places = Vec<Option<(usize, usize, usize)>>;

/// How a mutant's runs ended: the test that failed and how, the first test a limit of T's own
/// stopped (not a kill: the unmutated run sat at that limit), the first property whose every
/// case was discarded (not a kill either), and each other program the mutant does not check in
/// (`(program, tests not run there, the first error)`).
#[derive(Default)]
struct End {
    killed: Option<(String, String)>,
    stopped: Option<(String, String)>,
    discarded: Option<String>,
    unchecked: Vec<(String, usize, String)>,
}

/// A suite whose NEW tests ran (R1d3): its index in the review's suites, its tests as set up and
/// their results.
pub(super) struct SuiteRun<'a> {
    pub(super) suite: usize,
    pub(super) tests: &'a Tests,
    pub(super) results: &'a [TestResult],
}

/// A test that reaches a mutant's function: its unmutated result and its run (in `run`'s
/// `runs`), whose program, mutated there, it runs under that run's grants.
type Reach<'r> = (&'r TestResult, usize);

/// The Tests section's mutant lines, pushed to `rows`: each suite's checked `changes`, the
/// suites whose NEW tests ran (`runs`, the root's first) and their unmutated results. `--json`'s
/// value; a reason (H88) for each written mutant that survived (3), each entry of the mutations
/// file that could not run and the runs not finishing (1).
pub(super) fn run(
    inputs: &Inputs,
    suites: &[Suite],
    changes: &[Changes],
    runs: &[SuiteRun],
    settled: &BTreeMap<(String, String), &'static str>,
    rows: &mut Vec<Row>,
    reasons: &mut Vec<Reason>,
) -> serde_json::Value {
    let (Some(root), true) = (&changes[0].new, inputs.mutants > 0 || inputs.mutations.is_some()) else {
        return json!(null);
    };
    // A test holding a grant that can tell one run from the next never runs a mutant: its
    // verdict could come from the run, not the edit.
    let ok = |r: &&TestResult| r.error.is_none() && r.used.is_some();
    let (mut live, mut passed) = (Vec::new(), Vec::new());
    for r in runs {
        let names: Vec<&str> = r.results.iter().filter(ok).map(|t| t.name.as_str()).collect();
        let l = live_grants(r.tests, &names);
        passed.push(
            (r.results.iter().filter(ok))
                .filter(|t| !l.iter().any(|(n, _, _)| *n == t.name))
                .collect::<Vec<_>>(),
        );
        let prefix = suites[r.suite].prefix();
        live.extend(l.into_iter().map(|(t, g, k)| (format!("{prefix}{t}"), g, k)));
    }
    skipped_lines(&live, rows);
    // Each run's program and path, its functions' spans, and what each of its passed tests may
    // run in it. A mutant of a function runs every run's tests that reach it where it is the
    // same (`places`), each in its own program, so which program is the root does not matter.
    let progs: Vec<(&Program, &str)> = runs.iter().map(|r| (&r.tests.prog, r.tests.path.as_str())).collect();
    // Its functions' and constants' spans.
    let spans: Vec<BTreeMap<String, lang::Span>> = (runs.iter())
        .map(|r| {
            (changes[r.suite].new.as_ref()).map_or_else(BTreeMap::new, |p| {
                let consts = p.item_spans().into_iter().filter(|(k, _)| p.is_const(k));
                p.fn_spans().into_iter().chain(consts).collect()
            })
        })
        .collect();
    let mut reach: Vec<Vec<(&TestResult, BTreeSet<String>)>> = (runs.iter().enumerate())
        .map(|(j, r)| match &changes[r.suite].new {
            Some(p) => (passed[j].iter())
                .map(|t| (*t, lang::reachable(p, [t.name.as_str()])))
                .collect(),
            None => Vec::new(),
        })
        .collect();
    let places = |k: usize, (file, start, end): (usize, usize, usize), f: &str| -> Places {
        let Some(sk) = spans[k].get(f) else {
            return vec![None; runs.len()];
        };
        let text = |j: usize, s: &lang::Span| progs[j].0.files[s.file as usize].1.get(s.start..s.end);
        let ck = &changes[runs[k].suite];
        (0..runs.len())
            .map(|j| {
                if j == k {
                    return Some((file, start, end));
                }
                let sj = spans[j].get(f)?;
                let same = text(j, sj) == text(k, sk) && same_as_root(ck, &changes[runs[j].suite], f);
                same.then(|| (sj.file as usize, sj.start + start - sk.start, sj.start + end - sk.start))
            })
            .collect()
    };
    let mut sites = Vec::new();
    // Each function with sites: its name as shown and how many.
    let mut groups: Vec<(String, usize)> = Vec::new();
    // Each function a run's program mutates: one an earlier run mutates as it runs here is not
    // mutated again.
    let mut taken: Vec<(usize, String)> = Vec::new();
    // Each changed function `main` reaches that gets no mutant, and why (`unmutated_changed`);
    // each `(run, key)` once, as `taken`.
    let mut no_mutant: Vec<(String, &str)> = Vec::new();
    let mut classified: Vec<(usize, String)> = Vec::new();
    // Each constant with a site, as shown: not a changed function.
    let mut constants: BTreeSet<String> = BTreeSet::new();
    // Each constant no edit applies to: as shown, its key and where it is per run.
    let mut bare: Vec<(String, String, Places)> = Vec::new();
    for (k, run) in runs.iter().enumerate() {
        let c = &changes[run.suite];
        let (Some(p), (prog, _)) = (&c.new, progs[k]) else {
            continue;
        };
        // The changed functions a program's `main` reaches, where they run here as there
        // (`same_as_root`, as `unreached_changed` relates them), each with the suite it is named
        // after: this run's when its `main` reaches it, else the first whose does (H91).
        let mut funcs: BTreeMap<String, usize> = BTreeMap::new();
        for (i, ci) in changes.iter().enumerate() {
            for f in ci.reached(&["main", "init"]) {
                if i == run.suite {
                    funcs.insert(f, i);
                } else if same_as_root(c, ci, &f) {
                    funcs.entry(f).or_insert(i);
                }
            }
        }
        let tests: Vec<String> = p.tests().into_iter().map(|t| t.name).collect();
        let deps: Vec<String> = prog.deps.iter().map(|d| format!("{}.kio", d.name)).collect();
        // The constants the functions mutated here read, and each changed constant a function
        // `main` reaches reads, each with the suite it is named after (a reader's).
        let mut used: BTreeMap<String, usize> = BTreeMap::new();
        let changed: Vec<&String> = c.changed.iter().filter(|k| p.is_const(k)).collect();
        if !changed.is_empty() && inputs.mutants > 0 {
            let read = lang::items_used(p, &lang::reachable(p, ["main", "init"]));
            used.extend(
                changed
                    .into_iter()
                    .filter(|k| read.contains(*k))
                    .map(|k| (k.clone(), run.suite)),
            );
        }
        for (f, owner) in funcs {
            let Some(span) = spans[k].get(&f) else { continue };
            let file = span.file as usize;
            let at = places(k, (file, span.start, span.end), &f);
            let reached = (0..runs.len()).any(|j| at[j].is_some() && reach[j].iter().any(|(_, r)| r.contains(&f)));
            let before = (taken.iter()).any(|(j, g)| *g == f && at[*j].is_some());
            if before || tests.contains(&f) {
                continue;
            }
            let shown = format!("{}{f}", suites[owner].prefix());
            let dep = deps.contains(&prog.files[file].0);
            if dep || !reached {
                if !(classified.iter()).any(|(j, g)| *g == f && at[*j].is_some()) {
                    classified.push((k, f.clone()));
                    no_mutant.push((shown, if dep { "dependency" } else { "no_test" }));
                }
                continue;
            }
            taken.push((k, f.clone()));
            for k in lang::items_used(p, [&f]).into_iter().filter(|c| p.is_const(c)) {
                used.entry(k).or_insert(owner);
            }
            let Some(text) = prog.files[file].1.get(span.start..span.end) else {
                continue;
            };
            // Each comparison and logical operator, as the bytes between its operands.
            let ops: Vec<(usize, usize, &str)> = (lang::operators(p, &f).into_iter())
                .filter(|(l, r, _)| l.file == span.file && r.file == span.file)
                .map(|(l, r, op)| (l.end.saturating_sub(span.start), r.start.saturating_sub(span.start), op))
                .collect();
            let (clauses, invariants): (Vec<lang::ContractClause>, Vec<lang::ContractClause>) =
                (lang::contract_clauses(p).into_iter())
                    .filter(|c| c.function == f && c.span.file == span.file)
                    .partition(|c| c.kind != lang::ClauseKind::Invariant);
            // The body starts after the last contract clause: a clause may hold a `{`.
            let from = clauses.last().map_or(0, |c| c.span.end.saturating_sub(span.start));
            // The body's sites leave each invariant out (L58b: its own sites, below): its bytes
            // blanked, so its `]` closes no bracket of the body.
            let mut body = text.to_string();
            for c in invariants
                .iter()
                .filter(|c| span.start <= c.span.start && c.span.end <= span.end)
            {
                let (s, e) = (c.span.start - span.start, c.span.end - span.start);
                body.replace_range(s..e, &" ".repeat(e - s));
            }
            let mut edits: Vec<(usize, usize, String, Option<String>)> = (edits(&body, &ops, from).into_iter())
                .map(|(s, e, to)| (s, e, to, None))
                .collect();
            // H73, L58b: each `ensures` clause and each invariant is a site too; a survivor is a
            // boundary no test evaluates.
            let sited = (clauses.iter().filter(|c| c.kind == lang::ClauseKind::Ensures)).chain(&invariants);
            for c in sited {
                let Some(t) = prog.files[file].1.get(c.span.start..c.span.end) else {
                    continue;
                };
                let ops: Vec<(usize, usize, &str)> = (c.ops.iter())
                    .map(|(l, r, op)| {
                        (
                            l.end.saturating_sub(c.span.start),
                            r.start.saturating_sub(c.span.start),
                            *op,
                        )
                    })
                    .collect();
                let at = c.span.start - span.start;
                let label = super::contracts::label(c);
                edits.extend(
                    (clause_edits(t, &ops).into_iter()).map(|(s, e, to)| (at + s, at + e, to, Some(label.clone()))),
                );
            }
            if edits.is_empty() || inputs.mutants == 0 {
                no_mutant.push((shown, if edits.is_empty() { "no_sites" } else { "not_drawn" }));
                continue;
            }
            groups.push((shown.clone(), edits.len()));
            for (start, end, to, clause) in edits {
                let (start, end) = (span.start + start, span.start + end);
                sites.push(Site {
                    run: k,
                    file,
                    start,
                    end,
                    to,
                    func: shown.clone(),
                    key: f.clone(),
                    places: places(k, (file, start, end), &f),
                    constant: false,
                    clause,
                });
            }
        }
        // H69: one site per constant, never one of `mod tests` or a dependency, nor one an
        // earlier run mutates as it is here.
        for (c, owner) in used.into_iter().filter(|_| inputs.mutants > 0) {
            let Some(span) = spans[k].get(&c) else { continue };
            let file = span.file as usize;
            let at = places(k, (file, span.start, span.end), &c);
            let before = (taken.iter()).any(|(j, g)| *g == c && at[*j].is_some());
            let in_tests = c.rsplit_once("::").is_some_and(|(m, _)| m == "tests");
            if before || in_tests || deps.contains(&prog.files[file].0) {
                continue;
            }
            taken.push((k, c.clone()));
            let shown = format!("{}{c}", suites[owner].prefix());
            let Some((start, end, to)) = prog.files[file].1.get(span.start..span.end).and_then(constant_edit) else {
                bare.push((shown, c, at));
                continue;
            };
            let (start, end) = (span.start + start, span.start + end);
            groups.push((shown.clone(), 1));
            constants.insert(shown.clone());
            sites.push(Site {
                run: k,
                file,
                start,
                end,
                to,
                func: shown,
                places: places(k, (file, start, end), &c),
                key: c,
                constant: true,
                clause: None,
            });
        }
    }
    // A test reaches a constant when it reaches a function (or is one) that reads it.
    let edited: BTreeSet<&str> = (sites.iter().filter(|s| s.constant).map(|s| s.key.as_str()))
        .chain(bare.iter().map(|(_, c, _)| c.as_str()))
        .collect();
    for (j, r) in runs.iter().enumerate() {
        let Some(p) = changes[r.suite].new.as_ref().filter(|_| !edited.is_empty()) else {
            continue;
        };
        let mut users: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (f, _) in p.fn_spans() {
            for c in lang::items_used(p, [&f])
                .into_iter()
                .filter(|c| edited.contains(c.as_str()))
            {
                users.entry(c).or_default().insert(f.clone());
            }
        }
        for (_, reached) in reach[j].iter_mut() {
            let read: Vec<String> = (users.iter())
                .filter(|(_, fs)| !fs.is_disjoint(reached))
                .map(|(c, _)| c.clone())
                .collect();
            reached.extend(read);
        }
    }
    // A constant no test reaches through a function reading it gets no mutant; each that gets
    // none, and why (`unmutated_changed`).
    let tested = |at: &[Option<(usize, usize, usize)>], key: &String| {
        (0..reach.len()).any(|j| at[j].is_some() && reach[j].iter().any(|(_, r)| r.contains(key)))
    };
    let mut no_constant: Vec<(String, &str)> = (sites.iter())
        .filter(|s| s.constant && !tested(&s.places, &s.key))
        .map(|s| (s.func.clone(), "no_test"))
        .collect();
    sites.retain(|s| !no_constant.iter().any(|(f, _)| *f == s.func));
    groups.retain(|(f, _)| !no_constant.iter().any(|(g, _)| g == f));
    for (shown, c, at) in &bare {
        no_constant.push((shown.clone(), if tested(at, c) { "no_sites" } else { "no_test" }));
    }
    no_constant.sort();
    let reaching = |s: &Site| -> Vec<Reach> {
        (0..reach.len())
            .filter(|&j| s.places.get(j).is_some_and(Option::is_some))
            .flat_map(|j| (reach[j].iter().filter(|(_, r)| r.contains(&s.key))).map(move |(t, _)| (*t, j)))
            .collect()
    };
    sites.sort_by_key(|s| (s.run, s.file, s.start, s.end));
    let order = draw(&sites, &groups, inputs.seed, inputs.mutants);
    let runner = Runner {
        bases: (runs.iter())
            .map(|r| (&r.tests.setup, limit(&r.tests.flags, "--fuel")))
            .collect(),
        progs: progs.clone(),
        prefixes: runs.iter().map(|r| suites[r.suite].prefix()).collect(),
        start: std::time::Instant::now(),
    };
    let written: &[Written] = inputs.mutations.as_ref().map_or(&[], |m| &m.entries);
    let total = written.len() + order.len();
    let (mut did_not_check, mut ran, mut unfinished) = (0, 0, None);
    let mut out: Vec<serde_json::Value> = Vec::new();
    // Each entry of the mutations file that did not run: its message and hint.
    let mut errors: Vec<(String, String)> = Vec::new();
    // Each written mutant of an entry whose tests do not run.
    let mut not_run: Vec<String> = Vec::new();
    // The written mutants first: each names a behaviour the reviewer asked to be constrained.
    let file = inputs.mutations.as_ref().map(|m| (ascii(&m.path), m.inside));
    for w in written {
        let source = file.as_ref().map_or(String::new(), |f| f.0.clone());
        let at = format!("{source}:{}", w.line);
        let (k, checked) = match &w.program {
            None => (0, root),
            Some(p) => match inputs.entries.iter().find(|e| plain(&e.name) == plain(p)) {
                Some(e) => {
                    // An entry that does not check is Authority's error already; one whose tests
                    // do not run, the Tests section's.
                    let k = runs.iter().position(|r| suites[r.suite].entry == Some(e.name.as_str()));
                    match k.and_then(|k| Some((k, changes[runs[k].suite].new.as_ref()?))) {
                        Some(found) => found,
                        None => {
                            // Said, not dropped: the reviewer asked for this mutant.
                            let p = ascii(&e.name);
                            not_run.push(format!(
                                "mutants: {at}: {p}'s tests do not run, so its mutant did not run"
                            ));
                            continue;
                        }
                    }
                }
                None => {
                    let p = ascii(p);
                    errors.push((
                        format!("{at}: {p} is not an --entry of this review"),
                        format!("add `--entry {p}`, or name a function of the root without a program"),
                    ));
                    continue;
                }
            },
        };
        let prog = progs[k].0;
        let site = match place(prog, checked, &lang::reachable(checked, ["main"]), w) {
            Ok(s) => Site {
                run: k,
                places: places(k, (s.file, s.start, s.end), &s.key),
                func: format!("{}{}", suites[runs[k].suite].prefix(), s.key),
                ..s
            },
            Err((msg, hint)) => {
                errors.push((format!("{at}: {msg}"), hint));
                continue;
            }
        };
        match runner.run(&site, &reaching(&site)) {
            Ok(Ran::DidNotCheck(why)) => errors.push((
                format!("{at}: the mutant does not check: {why}"),
                "change the `+` text so the program still checks; no test can run a program the checker refuses".into(),
            )),
            Ok(Ran::Ran(end, tests_run, fuel)) => {
                ran += 1;
                // T's ceiling, not a test, ended it: the reviewer's question is unanswered.
                if let (None, Some((t, how))) = (&end.killed, &end.stopped) {
                    let limit = how.trim_start_matches("stopped by T's ");
                    errors.push((
                        format!("{at}: the mutant was {how} in {t}, so no test could pass or fail on it"),
                        format!("raise T's {limit} (the limit named) so the mutant can finish"),
                    ));
                }
                let (from, (n, col, _, _)) = shown_site(&prog.files[site.file].1, &site);
                let shown = (
                    (n, col),
                    from,
                    shown_text(&cut(&site.to, 60)),
                    ascii_chars(&w.description),
                );
                let program = w.program.as_ref().map(|p| ascii(p));
                let source = json!({"source": source, "written": true, "entry": w.line, "program": program});
                out.push(row(
                    source,
                    &site,
                    json_path(prog, site.file),
                    shown,
                    &end,
                    (tests_run, fuel),
                ));
            }
            Err(stop) => {
                unfinished = Some(stop.line(ran, total));
                break;
            }
        }
    }
    // The written mutants ran to the end; then each generated one's outcome, false once the
    // runs stop.
    let go = unfinished.is_none();
    // Each generated mutant's row in `out` and its site's index.
    let mut generated: Vec<(usize, usize)> = Vec::new();
    let mut record = |i: usize, r: Result<Ran, Stop>| match r {
        Ok(Ran::DidNotCheck(_)) => {
            did_not_check += 1;
            true
        }
        Ok(Ran::Ran(end, tests_run, fuel)) => {
            ran += 1;
            let s = &sites[i];
            generated.push((out.len(), i));
            let prog = progs[s.run].0;
            let (from, (n, col, around, at)) = shown_site(&prog.files[s.file].1, s);
            let to = shown_text(&s.to);
            let edit = match to.is_empty() {
                true => format!("`{from}` dropped in `"),
                false => format!("`{from}` -> `{to}` in `"),
            };
            let description = format!("{edit}{around}`");
            // The edited token's offset in `description`, in characters.
            let caret = edit.chars().count() + at;
            let old = changes[runs[s.run].suite].old.get(&s.key);
            let in_old = in_old(old, &prog.files[s.file].1, s.start);
            let source = json!({"source": "generated", "written": false, "caret": caret, "in_old": in_old});
            out.push(row(
                source,
                s,
                json_path(prog, s.file),
                ((n, col), from, to, description),
                &end,
                (tests_run, fuel),
            ));
            true
        }
        Err(stop) => {
            unfinished = Some(stop.line(ran, total));
            false
        }
    };
    if go && runs[0].tests.jobs > 1 {
        // Every mutant's examples first, a mutant to a thread (`ordered`), then in order the
        // properties of each that no example killed, their cases on the threads.
        let mut firsts = Vec::new();
        let examples = |_: &mut (), k: usize| {
            let s = &sites[order[k]];
            runner.examples(s, &reaching(s))
        };
        ordered(
            runs[0].tests.jobs,
            order.len(),
            || (),
            examples,
            |r| {
                let more = r.is_ok();
                firsts.push(r);
                more
            },
        );
        for (k, first) in firsts.into_iter().enumerate() {
            let s = &sites[order[k]];
            let r = first.and_then(|f| match f {
                Err(why) => Ok(Ran::DidNotCheck(why)),
                Ok(runs) => runner.properties(s, &reaching(s), runs),
            });
            if !record(order[k], r) {
                break;
            }
        }
    } else if go {
        for &i in &order {
            if !record(i, runner.run(&sites[i], &reaching(&sites[i]))) {
                break;
            }
        }
    }
    // H90: each generated survivor in a contracted function, its body edited, proved.
    let survivors: Vec<super::mutant_proofs::Survivor> = (generated.iter())
        .filter(|(o, _)| out[*o]["killed_by"].is_null())
        .map(|&(row, i)| (row, &sites[i]))
        .filter(|(_, s)| !s.constant && s.clause.is_none())
        .filter(|(_, s)| {
            (changes[runs[s.run].suite].new.as_ref())
                .is_some_and(|p| crate::proofs::contracted(p).iter().any(|(f, _)| *f == s.key))
        })
        .map(|(row, s)| super::mutant_proofs::Survivor {
            row,
            run: s.run,
            key: &s.key,
            func: &s.func,
            edit: (s.file, s.start, s.end, &s.to),
        })
        .collect();
    let solver = match survivors.is_empty() {
        true => None,
        false => inputs.solver.clone().or_else(|| prove::find(None).ok()),
    };
    let proofs = solver.map(|solver| {
        let programs: Vec<(Option<&lang::Program>, &Program)> = (runs.iter().enumerate())
            .map(|(k, r)| (changes[r.suite].new.as_ref(), progs[k].0))
            .collect();
        let over = || {
            runner
                .over()
                .then(|| format!("not proved: the mutant runs' budget ({} s) was spent", budget_secs()))
        };
        super::mutant_proofs::run(&solver, &survivors, &programs, &mut out, &over)
    });
    let drawn: BTreeSet<&str> = order.iter().map(|&i| sites[i].func.as_str()).collect();
    if !out.is_empty() || !sites.is_empty() {
        let generated = (!sites.is_empty()).then_some((order.len(), sites.len(), did_not_check));
        lines(&out, inputs.seed, generated, file.as_ref(), settled, rows, reasons);
    }
    for (f, n) in groups.iter().filter(|(f, _)| !drawn.contains(f.as_str())) {
        let s = if *n == 1 { "site" } else { "sites" };
        rows.push(("not checked", format!("no mutant drawn: {f} ({n} {s})")));
    }
    let all_no_main = no_main(suites, changes);
    let unmutated = match inputs.mutants {
        0 => Vec::new(),
        _ => all_no_main.clone(),
    };
    // A function drawn whose every mutant did not check, or that the budget left unrun, got
    // none either; nor did one with sites none of which was drawn.
    let ran_in: BTreeSet<&str> = out.iter().filter_map(|m| m["function"].as_str()).collect();
    for (f, _) in groups.iter().filter(|(f, _)| !constants.contains(f)) {
        let reason = if drawn.contains(f.as_str()) {
            "not_run"
        } else {
            "not_drawn"
        };
        no_mutant.push((f.clone(), reason));
    }
    no_mutant.extend(all_no_main.iter().map(|f| (f.clone(), "no_main")));
    no_mutant.retain(|(f, _)| !ran_in.contains(f.as_str()));
    no_mutant.sort();
    let mut unmutated_changed: Vec<(&str, serde_json::Value)> = (no_mutant.iter())
        .map(|(f, why)| (f.as_str(), json!({"function": f, "reason": why})))
        .chain(
            (no_constant.iter()).map(|(c, why)| (c.as_str(), json!({"function": c, "reason": why, "constant": true}))),
        )
        .collect();
    unmutated_changed.sort_by(|a, b| a.0.cmp(b.0));
    let unmutated_changed: Vec<_> = unmutated_changed.into_iter().map(|(_, v)| v).collect();
    // The constants without a mutant, by why.
    for (why, says) in [
        ("no_test", "reached by no test"),
        ("no_sites", "no edit applies (a float or \"\")"),
    ] {
        let cs: Vec<&str> = (no_constant.iter())
            .filter(|(_, w)| *w == why)
            .map(|(c, _)| c.as_str())
            .collect();
        if !cs.is_empty() {
            rows.push((
                "not checked",
                format!("constants not mutated, {says}: {}", cs.join(", ")),
            ));
        }
    }
    if !unmutated.is_empty() {
        let n = unmutated.len();
        let fs = if n == 1 { "function" } else { "functions" };
        let line = format!(
            "{n} changed {fs} not mutated: reached by no `main` ({})",
            unmutated.join(", ")
        );
        rows.push(("not checked", line));
    }
    rows.extend(not_run.iter().map(|l| ("not checked", l.clone())));
    let hinted = unfinished.iter().map(|(m, h)| (m, h.as_ref(), "mutants_unfinished"));
    for (msg, hint, kind) in errors.iter().map(|(m, h)| (m, Some(h), "mutation_entry")).chain(hinted) {
        let line = format!("mutants: {msg}");
        reasons.push(Reason::new("tests", kind, None, line.clone()));
        rows.push(("error", line));
        if let Some(h) = hint {
            rows.push(("", format!("  hint: {h}")));
        }
    }
    let skipped: Vec<_> = (live.iter())
        .map(|(t, g, kind)| json!({"test": t, "grant": g, "holds": kind.0}))
        .collect();
    let mutations = inputs.mutations.as_ref().map(|m| {
        let errors: Vec<_> = errors.iter().map(|(m, h)| json!({"message": m, "hint": h})).collect();
        json!({"path": m.path, "inside_new": m.inside, "entries": m.entries.len(), "errors": errors})
    });
    let mut value = json!({
        "seed": inputs.seed, "requested": inputs.mutants, "sites": sites.len(), "made": ran,
        "drawn": order.len(), "did_not_check": did_not_check, "error": unfinished.as_ref().map(|u| &u.0), "rows": out,
        "skipped": skipped, "constants": [],
        "unmutated": unmutated, "mutations": mutations,
        "unmutated_changed": unmutated_changed,
    });
    // H90: only when survivors were proved, so a review without a solver reads as before.
    if let Some(p) = proofs {
        value["proofs"] = p;
    }
    value
}

/// The changed functions a test reaches and no program's `main` does, so no mutant is made in
/// them (R1d6): per suite's program in key order, each once, an entry's after its name; never a
/// test or a dependency's function.
fn no_main(suites: &[Suite], changes: &[Changes]) -> Vec<String> {
    let mains: BTreeSet<String> = (changes.iter().filter_map(|c| c.new.as_ref()))
        .flat_map(|p| lang::reachable(p, ["main", "init"]))
        .collect();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, c) in changes.iter().enumerate() {
        let Some(p) = &c.new else { continue };
        let prog = &suites[i].new.1;
        let tests: Vec<String> = p.tests().into_iter().map(|t| t.name).collect();
        let deps: Vec<String> = prog.deps.iter().map(|d| format!("{}.kio", d.name)).collect();
        let spans: BTreeMap<String, lang::Span> = p.fn_spans().into_iter().collect();
        let in_dep = |f: &String| {
            spans
                .get(f)
                .is_some_and(|s| deps.contains(&prog.files[s.file as usize].0))
        };
        for f in tests_reach(c).intersection(&c.changed) {
            if mains.contains(f) || tests.contains(f) || in_dep(f) || !seen.insert(f.clone()) {
                continue;
            }
            out.push(format!("{}{f}", suites[i].prefix()));
        }
    }
    out
}

/// One mutant's `--json` row: where it came from (`source`, merged in), its site in NEW's file
/// `file`, `((line, col), from, to, description)` as shown, how its runs ended and `(tests run,
/// fuel)`.
fn row(
    source: serde_json::Value,
    s: &Site,
    file: String,
    ((line, col), from, to, description): ((usize, usize), String, String, String),
    end: &End,
    (tests_run, fuel): (usize, u64),
) -> serde_json::Value {
    let how = (end.killed.as_ref().map(|k| k.1.clone()))
        .or(end
            .stopped
            .as_ref()
            .filter(|_| end.killed.is_none())
            .map(|s| s.1.clone()))
        .or(end.discarded.as_ref().map(|_| "discarded".to_string()));
    let mut row = json!({
        "function": s.func, "file": file, "line": line, "col": col,
        "from": from, "to": to, "description": description,
        "killed_by": end.killed.as_ref().map(|k| &k.0),
        "stopped_by": end.stopped.as_ref().filter(|_| end.killed.is_none()).map(|s| &s.0),
        "discarded_by": end.discarded.as_ref().filter(|_| end.killed.is_none() && end.stopped.is_none()),
        "how": how, "tests_run": tests_run, "fuel": fuel, "constant": s.constant,
        "did_not_check_in": end.unchecked.iter().map(|(p, n, why)| json!({"program": p, "tests": n, "error": why})).collect::<Vec<_>>(),
    });
    // An edit of an `ensures` clause (H73) or an invariant names it.
    if let Some(c) = &s.clause {
        row["clause"] = json!(c);
    }
    if let (Some(r), Some(src)) = (row.as_object_mut(), source.as_object()) {
        r.extend(src.clone());
    }
    row
}

/// Where written entry `w` applies in `prog` (`checked` is it checked, `mains` what its `main`
/// may run): the one place its `-` text occurs in its function, or the message and hint of why
/// it does not apply.
fn place(
    prog: &Program,
    checked: &lang::Program,
    mains: &BTreeSet<String>,
    w: &Written,
) -> Result<Site, (String, String)> {
    let f = ascii(&w.func);
    let spans: BTreeMap<String, lang::Span> = checked.fn_spans().into_iter().collect();
    let in_prog = w.program.as_ref().map_or("NEW".to_string(), |p| ascii(p));
    let Some(span) = spans.get(&w.func) else {
        return Err((
            format!("{in_prog} has no function {f}"),
            "name it as the page does, `flow::finish`; an --entry's own function as `worker.kio: deliver`".into(),
        ));
    };
    let file = span.file as usize;
    let deps: Vec<String> = prog.deps.iter().map(|d| format!("{}.kio", d.name)).collect();
    if deps.contains(&prog.files[file].0) {
        return Err((
            format!("{f} is in a dependency, whose pin a mutant would break"),
            "mutate the program's own functions; a dependency is tested where it is written".into(),
        ));
    }
    // A test, or a helper only tests call: a kill there measures nothing `main` does.
    if !mains.contains(&w.func) {
        return Err((
            format!("{f} is not reached from {in_prog}'s main"),
            "name a function `main` reaches; a test or a helper only tests call is not one".into(),
        ));
    }
    let text = prog.files[file].1.get(span.start..span.end).unwrap_or_default();
    let found: Vec<usize> = text.match_indices(w.from.as_str()).map(|(i, _)| i).collect();
    match found[..] {
        [i] => Ok(Site {
            run: 0,
            file,
            start: span.start + i,
            end: span.start + i + w.from.len(),
            to: w.to.clone(),
            func: w.func.clone(),
            key: w.func.clone(),
            places: Vec::new(),
            constant: false,
            clause: None,
        }),
        [] => Err((
            format!("the `-` text is not in {f}"),
            format!("the code it pinned has changed: copy the text from {f} in NEW again, or drop the entry"),
        )),
        _ => Err((
            format!("the `-` text occurs {} times in {f}", found.len()),
            "lengthen it until it occurs once; an entry names a function and a snippet, never a line".into(),
        )),
    }
}

/// What runs each mutant: per run (a suite whose tests ran) its tests as set up, with their
/// grants file T, and T's own `--fuel`; its program and path; how the page names its tests; and when the runs began
/// (the budget is shared).
struct Runner<'a> {
    bases: Vec<(&'a Setup, Option<u64>)>,
    progs: Vec<(&'a Program, &'a str)>,
    prefixes: Vec<String>,
    start: std::time::Instant,
}

/// How one mutant went: it did not check (the first error, shown), or its runs' end, the tests
/// run and the fuel they used.
enum Ran {
    DidNotCheck(String),
    Ran(End, usize, u64),
}

/// `BUDGET_SECS`; in a debug build, `KIO_TEST_MUTANT_BUDGET` when set, so a test reaches the
/// budget's `error` in seconds (H88).
pub(super) fn budget_secs() -> u64 {
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("KIO_TEST_MUTANT_BUDGET")
        .ok()
        .and_then(|n| n.parse().ok())
    {
        return n;
    }
    BUDGET_SECS
}

/// Why the mutant runs stopped before the last: the budget ran out, or a run failed inside kio.
enum Stop {
    Budget,
    Internal(String),
}

impl Stop {
    /// The `error` line and its hint, `ran` of `total` mutants having run.
    fn line(&self, ran: usize, total: usize) -> (String, Option<String>) {
        match self {
            Stop::Budget => (
                format!("{ran} of {total} ran; budget exhausted ({} s)", budget_secs()),
                Some("each mutant runs the tests that reach it: lower `--mutants`, write fewer entries, or speed up the slowest test".into()),
            ),
            Stop::Internal(e) => (format!("{ran} of {total} ran; a run failed in kio: {e}"), None),
        }
    }
}

/// A mutant's runs so far: how they ended, the tests run, their fuel, and whether one killed it.
#[derive(Default)]
struct Runs {
    end: End,
    tests_run: usize,
    fuel: u64,
    killed: bool,
}

impl Runner<'_> {
    /// Edit `s`, checked, then run on the tests of `reaching`, examples first, until one fails.
    fn run(&self, s: &Site, reaching: &[Reach]) -> Result<Ran, Stop> {
        match self.examples(s, reaching)? {
            Err(why) => Ok(Ran::DidNotCheck(why)),
            Ok(runs) => self.properties(s, reaching, runs),
        }
    }

    fn over(&self) -> bool {
        self.start.elapsed().as_secs() >= budget_secs()
    }

    /// Run `j`'s program with edit `s` at its place there, set up as run `j`'s tests are, or the
    /// first error if it does not check.
    fn mutant(&self, s: &Site, j: usize) -> Result<Tests, String> {
        let (prog, path) = self.progs[j];
        let (file, start, end) = match s.places.get(j).copied().flatten() {
            Some(at) => at,
            None => (s.file, s.start, s.end),
        };
        let mut files = prog.files.clone();
        files[file].1.replace_range(start..end, &s.to);
        let program = match kio_host::check_for_tests(&files) {
            Ok(p) => p,
            Err(diags) => {
                let first = diags.first().map_or(String::new(), |d| d.message.clone());
                return Err(ascii_chars(&cut(&one_line(&first), 120)));
            }
        };
        let prog = Program {
            files,
            paths: prog.paths.clone(),
            ids: prog.ids.clone(),
            deps: prog.deps.clone(),
        };
        Ok(Tests::new(
            program,
            Setup {
                prog,
                flags: Vec::new(),
                filter: String::new(),
                path: path.to_string(),
                mutant: true,
                ..self.bases[j].0.clone()
            },
        ))
    }

    /// The tests of `reaching` that are examples (or properties), in run order, then by name.
    fn reaching<'r>(reaching: &[Reach<'r>], props: bool) -> Vec<Reach<'r>> {
        let mut tests: Vec<Reach> = (reaching.iter().copied())
            .filter(|(t, _)| t.prop.is_some() == props)
            .collect();
        tests.sort_by_key(|(t, j)| (*j, t.name.as_str()));
        tests
    }

    /// Runs `tests` on the mutant, each in its run's program, until one kills it; `Err` with the
    /// first error when the mutant of `s`'s own program does not check. A test of another program
    /// the mutant does not check in is counted there (`End::unchecked`), not run.
    fn each(&self, s: &Site, tests: &[Reach], runs: &mut Runs) -> Result<Result<(), String>, Stop> {
        let mut built: Option<(usize, Result<Tests, String>)> = None;
        for &(t, j) in tests {
            if runs.killed {
                break;
            }
            // A mutant cut short is not counted as run.
            if self.over() {
                return Err(Stop::Budget);
            }
            if built.as_ref().is_none_or(|(at, _)| *at != j) {
                match self.mutant(s, j) {
                    Err(why) if j == s.run => return Ok(Err(why)),
                    m => built = Some((j, m)),
                }
            }
            match &mut built {
                Some((_, Ok(m))) => runs.killed = self.one(m, t, j, runs)?,
                Some((_, Err(why))) => {
                    let p = match self.prefixes[j].strip_suffix(": ") {
                        Some(e) => e.to_string(),
                        None => "the root".to_string(),
                    };
                    let u = &mut runs.end.unchecked;
                    match u.iter_mut().find(|(q, _, _)| *q == p) {
                        Some(row) => row.1 += 1,
                        None => u.push((p, 1, why.clone())),
                    }
                }
                None => {}
            }
        }
        Ok(Ok(()))
    }

    /// The mutant's example tests, one at a time until one kills it, or the first error if it
    /// does not check. Runs on any thread (`ordered`).
    fn examples(&self, s: &Site, reaching: &[Reach]) -> Result<Result<Runs, String>, Stop> {
        if self.over() {
            return Err(Stop::Budget);
        }
        // Checked first in its own program: one that does not check runs no test.
        if let Err(why) = self.mutant(s, s.run) {
            return Ok(Err(why));
        }
        let mut runs = Runs::default();
        Ok(self
            .each(s, &Self::reaching(reaching, false), &mut runs)?
            .map(|()| runs))
    }

    /// Then, unless an example killed it, the mutant's properties, each its cases on `jobs`
    /// threads, until one kills it.
    fn properties(&self, s: &Site, reaching: &[Reach], mut runs: Runs) -> Result<Ran, Stop> {
        let props = Self::reaching(reaching, true);
        if !runs.killed && !props.is_empty() {
            if let Err(why) = self.each(s, &props, &mut runs)? {
                return Ok(Ran::DidNotCheck(why));
            }
        }
        Ok(Ran::Ran(runs.end, runs.tests_run, runs.fuel))
    }

    /// Runs test `t` on mutant `run` (run `j`'s program, set up as its tests are) at ten times
    /// the fuel it used on NEW (at most T's), and counts it in `runs`: whether it killed the
    /// mutant.
    fn one(&self, run: &mut Tests, t: &TestResult, j: usize, runs: &mut Runs) -> Result<bool, Stop> {
        let (base, fuel_t) = self.bases[j];
        let ten = t.used.map_or(u64::MAX, |u| u.fuel.saturating_mul(FUEL_FACTOR));
        let cap = ten.clamp(1, fuel_t.unwrap_or(Limits::default().fuel));
        run.flags = base.flags.clone();
        run.flags.extend(["--fuel".to_string(), cap.to_string()]);
        let all = run.program.tests();
        let r = run_test(run, test_fn(&all, &t.name));
        runs.tests_run += 1;
        runs.fuel += r.used.map_or(0, |u| u.fuel);
        let Some(e) = &r.error else { return Ok(false) };
        let name = format!("{}{}", self.prefixes[j], t.name);
        // T's own limit, not ten times the test's fuel, stopped it: not a kill.
        let t_limit = match e["kind"].as_str().unwrap_or_default() {
            "discard" => {
                runs.end.discarded.get_or_insert(name);
                return Ok(false);
            }
            "fuel" if fuel_t == Some(cap) && cap < ten => Some(format!("--fuel {cap}")),
            k @ ("timeout" | "memory" | "stack" | "calls" | "io") => {
                limit(&base.flags, &format!("--{k}")).map(|n| format!("--{k} {n}"))
            }
            _ => None,
        };
        if let Some(l) = t_limit {
            runs.end.stopped.get_or_insert((name, format!("stopped by T's {l}")));
            return Ok(false);
        }
        runs.end.killed = Some((name, how(e).map_err(Stop::Internal)?));
        Ok(true)
    }
}

/// The last value of limit `flag` among `flags`.
fn limit(flags: &[String], flag: &str) -> Option<u64> {
    (flags.chunks(2).rev())
        .find(|p| p[0] == flag)
        .and_then(|p| p[1].parse().ok())
}

/// The sites drawn: `n` of them, seeded by `seed`. Each function's sites (`groups`, in key order)
/// are shuffled, the functions too, then taken round-robin, so one long function cannot take
/// every draw. Returned in file order.
fn draw(sites: &[Site], groups: &[(String, usize)], seed: u64, n: usize) -> Vec<usize> {
    let mut rng = lang::prop::Rng::new(seed);
    let mut shuffle = |v: &mut Vec<usize>| {
        for i in (1..v.len()).rev() {
            v.swap(i, (rng.next_u64() % (i as u64 + 1)) as usize);
        }
    };
    let mut each: Vec<Vec<usize>> = (groups.iter())
        .map(|(f, _)| (0..sites.len()).filter(|&i| sites[i].func == *f).collect())
        .collect();
    each.iter_mut().for_each(&mut shuffle);
    let mut turn: Vec<usize> = (0..each.len()).collect();
    shuffle(&mut turn);
    let mut order = Vec::new();
    for round in 0.. {
        let next: Vec<usize> = turn.iter().filter_map(|&g| each[g].get(round).copied()).collect();
        if next.is_empty() || order.len() >= n {
            break;
        }
        order.extend(next.into_iter().take(n - order.len()));
    }
    order.sort();
    order
}

/// What a grant holds that can tell one run from the next, with the flag that takes its place.
type Live = (&'static str, &'static str);
const REAL_HOST: Live = ("a real host", "--http {g}=fake:FILE");
const SYSTEM_CLOCK: Live = ("the system clock", "--clock {g}=fixed:2026-01-01T00:00:00Z");
const OS_RANDOM: Live = ("OS randomness", "--rng {g}=seed:1");

/// Each of `tests` (by name) that T grants a real `Http` (a fake is taken out of the flags), the
/// system clock or OS randomness: `(test, grant, what it holds)`, in test order.
fn live_grants(base: &Tests, tests: &[&str]) -> Vec<(String, String, Live)> {
    let mut out = Vec::new();
    for t in base.program.tests().iter().filter(|t| tests.contains(&t.name.as_str())) {
        for (name, ty) in &t.params {
            let live = (base.flags.chunks(2)).find_map(|p| {
                let (n, v) = p[1].split_once('=').unwrap_or((&p[1], ""));
                match (ty.as_str(), p[0].as_str()) {
                    _ if n != name => None,
                    ("Http", "--http") => Some(REAL_HOST),
                    ("Clock", "--clock") if !v.starts_with("fixed:") => Some(SYSTEM_CLOCK),
                    ("Rng", "--rng") if !v.starts_with("seed:") => Some(OS_RANDOM),
                    _ => None,
                }
            });
            if let Some(live) = live {
                out.push((t.name.clone(), name.clone(), live));
            }
        }
    }
    out
}

/// One line per grant in `live`, naming the tests that hold it.
fn skipped_lines(live: &[(String, String, Live)], rows: &mut Vec<Row>) {
    let mut by: BTreeMap<(&str, Live), Vec<&str>> = BTreeMap::new();
    for (t, g, kind) in live {
        by.entry((g.as_str(), *kind)).or_default().push(t);
    }
    for ((g, (what, flag)), ts) in by {
        let they = if ts.len() == 1 { "it holds" } else { "they hold" };
        rows.push((
            "not checked",
            format!(
                "mutants skipped {}: {they} {what} ({g}), which can tell runs apart; use {}",
                ts.join(", "),
                flag.replace("{g}", g)
            ),
        ));
    }
}

/// The page's lines for the mutants that ran (`rows`, `--json`'s): the generated ones drawn at
/// `seed`, `(drawn, sites, did not check)` when there were sites, and the mutations file's, its
/// path shown and whether it is inside NEW's tree.
fn lines(
    out: &[serde_json::Value],
    seed: u64,
    generated: Option<(usize, usize, usize)>,
    file: Option<&(String, bool)>,
    settled: &BTreeMap<(String, String), &'static str>,
    rows: &mut Vec<Row>,
    reasons: &mut Vec<Reason>,
) {
    let killed: Vec<&serde_json::Value> = out.iter().filter(|m| !m["killed_by"].is_null()).collect();
    let stopped = out.iter().filter(|m| !m["stopped_by"].is_null()).count();
    let stopped = match stopped {
        0 => String::new(),
        n => format!(", {n} stopped by T's limits"),
    };
    // H90: a mutant the prover killed, by a replayed counterexample.
    let by_proof = |m: &&&serde_json::Value| m["proof"] == "refuted";
    let stopped = match killed.iter().filter(by_proof).count() {
        0 => stopped,
        n => format!(", {n} by proof{stopped}"),
    };
    let is_generated = |m: &&serde_json::Value| m["written"] != true;
    // Of the mutants from one source: `K of N`.
    let of = |generated: bool| {
        let (k, n) = (
            killed.iter().filter(|m| is_generated(m) == generated).count(),
            out.iter().filter(|m| is_generated(m) == generated).count(),
        );
        format!("{k} of {n}")
    };
    // A survivor of a clause its proof settles (`proved` or `refuted`): counted, not listed; the
    // Contracts section says how many.
    let unlisted = |m: &serde_json::Value| {
        let (f, c) = (m["function"].as_str().unwrap_or_default(), m["clause"].as_str());
        m["killed_by"].is_null()
            && m["stopped_by"].is_null()
            && c.is_some_and(|c| settled.contains_key(&(f.to_string(), c.to_string())))
    };
    let mut parts = Vec::new();
    if let Some((drawn, sites, bad)) = generated {
        let counts = if file.is_some() {
            format!(" {}", of(true))
        } else {
            String::new()
        };
        parts.push(format!(
            "generated{counts} at seed {seed}: {drawn} drawn of {}, {bad} did not check",
            count(sites, "site", "sites")
        ));
    }
    if let Some((path, inside)) = file {
        let inside = if *inside { " (inside NEW's tree)" } else { "" };
        parts.push(format!("{path}{inside} {}", of(false)));
    }
    match out.iter().filter(|m| unlisted(m)).count() {
        0 => {}
        n => parts.push(format!(
            "{} not listed: a proof settles their clause, see Contracts",
            count(n, "survivor", "survivors")
        )),
    }
    rows.push((
        "tested",
        format!(
            "mutants: {} of {} killed{stopped} ({})",
            killed.len(),
            out.len(),
            parts.join("; ")
        ),
    ));
    // Per killing test: its kills, and those that were not a failed assertion or `Err`.
    let mut by: BTreeMap<&str, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
    for m in killed.iter().filter(|m| !by_proof(m)) {
        let e = by.entry(m["killed_by"].as_str().unwrap_or_default()).or_default();
        e.0 += 1;
        let how = m["how"].as_str().unwrap_or_default();
        if how != "failed" {
            *e.1.entry(how).or_default() += 1;
        }
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    let each: Vec<String> = (by.iter())
        .map(|(name, (n, hows))| {
            let hows: Vec<String> = hows.iter().map(|(h, k)| format!("{k} {h}")).collect();
            match hows.is_empty() {
                true => format!("{name} {n}"),
                false => format!("{name} {n} ({})", hows.join(", ")),
            }
        })
        .collect();
    if !each.is_empty() {
        rows.push(("tested", format!("killed by: {}", each.join(", "))));
    }
    let text = |m: &serde_json::Value, k: &str| m[k].as_str().unwrap_or_default().to_string();
    // Where a mutant came from and its function: the edit's place in NEW, so two mutants with
    // one snippet are told apart; a written one's place in the file too.
    let source = |m: &serde_json::Value| {
        let at = format!("{}:{}:{}", ascii(&text(m, "file")), m["line"], m["col"]);
        let source = match is_generated(&m) {
            true => format!("generated: {at}"),
            false => format!("{}:{}: {at}", text(m, "source"), m["entry"]),
        };
        // An edit of a contract clause names it (H73).
        let f = match m["clause"].as_str() {
            Some(c) => format!("{}: {c}", text(m, "function")),
            None => text(m, "function"),
        };
        (source, f)
    };
    for m in killed.iter().filter(by_proof) {
        let ((source, f), d) = (source(m), text(m, "description"));
        let vs: Vec<String> = (m["values"].as_object().into_iter().flatten())
            .map(|(p, v)| format!("{p} = {}", v.as_str().unwrap_or_default()))
            .collect();
        let at = match vs.is_empty() {
            true => String::new(),
            false => format!(" at {}", vs.join(", ")),
        };
        let what = text(m, "killed_by");
        let what = what.strip_prefix(&format!("proof: {f} ")).unwrap_or(&what);
        rows.push((
            "tested",
            format!("killed by proof: {source}: {f}: {d}: {what} refuted{at}"),
        ));
    }
    // A written mutant stopped by T's limit is an `error` line of its own.
    let shown = |m: &&serde_json::Value| {
        m["killed_by"].is_null() && (is_generated(m) || m["stopped_by"].is_null()) && !unlisted(m)
    };
    for m in out.iter().filter(shown) {
        let ((source, f), d) = (source(m), text(m, "description"));
        // A written mutant: its edit, then what it breaks, quoted so it cannot pass for the edit.
        let d = match is_generated(&m) {
            true => d,
            false => {
                let n = m["tests_run"].as_u64().unwrap_or_default();
                let tests = if n == 1 { "test" } else { "tests" };
                let (from, to, d) = (text(m, "from"), text(m, "to"), d.replace('"', "\\\""));
                format!("`{from}` -> `{to}`, ran {n} {tests}: \"{d}\"")
            }
        };
        let lead = match m["stopped_by"].as_str() {
            Some(t) => format!("{} in {t}: {source}: {f}: ", text(m, "how")),
            None => format!("survived: {source}: {f}: "),
        };
        let line = match m["discarded_by"].as_str() {
            Some(p) => format!("{lead}{d} ({p} discarded every case)"),
            None => format!("{lead}{d}"),
        };
        // A written mutant no test killed: one the reviewer asked to be caught and none was.
        if !is_generated(&m) && m["stopped_by"].is_null() {
            let f = Some(text(m, "function"));
            reasons.push(Reason::new("tests", "written_survived", f, line.clone()));
        }
        rows.push(("not checked", line));
        // A caret under the edited token in the snippet, as a diagnostic marks a span.
        if let Some(c) = m["caret"].as_u64() {
            let pad = " ".repeat(lead.chars().count() + c as usize);
            rows.push(("", format!("{pad}{}", "^".repeat(text(m, "from").chars().count()))));
        }
        // H90: what the prover found of it.
        match m["proof"].as_str() {
            Some("holds") => rows.push((
                "",
                "  proof: holds: every obligation proved for the mutant, so the contract does not tell it apart".into(),
            )),
            Some(p) => rows.push(("", format!("  proof: {p}: {}", text(m, "proof_reason")))),
            None => {}
        }
    }
    // Tests of another program with the mutant's function that did not run: it does not check there.
    for m in out {
        for u in m["did_not_check_in"].as_array().into_iter().flatten() {
            let ((source, f), n) = (source(m), u["tests"].as_u64().unwrap_or_default());
            let tests = if n == 1 { "test" } else { "tests" };
            let (p, why) = (text(u, "program"), text(u, "error"));
            let line = format!(
                "mutants: {source}: {f}: does not check in {p}'s program, so {n} {tests} there did not run: {why}"
            );
            rows.push(("not checked", line));
        }
    }
}

/// The most bytes of a mutations file read.
const FILE_MAX: u64 = 64 << 10;

/// What a mutations file holds, for its errors' hints.
const FORMAT: &str = "an entry is `function: what it breaks`, a `- ` line with text that occurs once in that function, and a `+ ` line with what replaces it (`+` alone removes it); `---` between entries and `#` comments are allowed; an --entry's own function is `worker.kio: deliver: ..`";

/// A mutations file (`--mutations`, R1b2): its path as given, its bytes (hashed in Identity),
/// whether its canonical path is inside NEW's directory, and its entries.
pub(super) struct File {
    pub(super) path: String,
    pub(super) bytes: Vec<u8>,
    pub(super) inside: bool,
    entries: Vec<Written>,
}

/// One entry of a mutations file: its line, the `--entry` it names (`None`: the root), the
/// function, what the mutant breaks, and the `-` text and what replaces it.
struct Written {
    line: usize,
    program: Option<String>,
    func: String,
    description: String,
    from: String,
    to: String,
}

/// The mutations file `path` read once and parsed (`new` is the root's path), or the exit code
/// once the refusal is reported. Read as OLD's grants file is: a regular file by its own name,
/// no symlink as its last component, no other hard link, at most `FILE_MAX` bytes.
pub(super) fn read(path: &str, new: &str) -> Result<File, i32> {
    let at = format!("--mutations {}", ascii(path));
    let not_regular = || {
        fail(format!("{at}: a symlink, a hard link or not a regular file\n  hint: give the file itself; kio reads a mutations file only by its own name"))
    };
    let bytes = match read_regular(path.as_ref(), FILE_MAX, true) {
        Ok(b) => b,
        Err(Unread::TooLarge) => return Err(fail(format!("{at}: over 64 KiB\n  hint: {FORMAT}"))),
        Err(Unread::NotRegular) => return Err(not_regular()),
        Err(Unread::Io(e)) if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) => {
            return Err(not_regular())
        }
        Err(e) => return Err(fail(format!("{at}: {e}"))),
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Err(fail(format!("{at}: not UTF-8\n  hint: {FORMAT}")));
    };
    let entries = parse(&ascii(path), text).map_err(fail)?;
    // Inside by either path: a symlinked directory in NEW's tree still leads from it.
    let dir = Path::new(new).parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(".".as_ref());
    let canonical = matches!((dir.canonicalize(), Path::new(path).canonicalize()), (Ok(d), Ok(f)) if f.starts_with(&d));
    let lexical = matches!((lexical(dir), lexical(path.as_ref())), (Some(d), Some(f)) if f.starts_with(&d));
    Ok(File {
        path: path.to_string(),
        bytes,
        inside: canonical || lexical,
        entries,
    })
}

/// `p` absolute from the current directory, `.` and `..` resolved by name, no link followed.
fn lexical(p: &Path) -> Option<std::path::PathBuf> {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for c in std::env::current_dir().ok()?.join(p).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => _ = out.pop(),
            c => out.push(c),
        }
    }
    Some(out)
}

/// An `--entry` name without leading `./`, as a mutations file's header may write it.
fn plain(name: &str) -> &str {
    let mut n = name;
    while let Some(rest) = n.strip_prefix("./") {
        n = rest;
    }
    n
}

/// The entries of mutations file `at` (its path, shown), whose text is `text`, or the error.
fn parse(at: &str, text: &str) -> Result<Vec<Written>, String> {
    let mut out: Vec<Written> = Vec::new();
    // The line the entry being read needs next: 0 its header, 1 its `-`, 2 its `+`.
    let mut part = 0;
    for (i, line) in text.lines().enumerate() {
        let (n, line) = (i + 1, line.trim_end());
        let expected = |what: &str| format!("{at}:{n}: expected {what}\n  hint: {FORMAT}");
        if line.is_empty() || line.starts_with('#') || (part == 0 && line == "---") {
            continue;
        }
        if part == 0 {
            let header = || expected("`function: what it breaks`");
            let Some((first, rest)) = line.split_once(": ") else {
                return Err(header());
            };
            let (program, rest) = match first.ends_with(".kio") {
                true => (Some(first.to_string()), rest),
                false => (None, line),
            };
            let Some((func, description)) = rest.split_once(": ") else {
                return Err(header());
            };
            if func.is_empty() || func.contains(char::is_whitespace) || description.trim().is_empty() {
                return Err(header());
            }
            let (func, description) = (func.to_string(), description.trim().to_string());
            let (from, to) = (String::new(), String::new());
            out.push(Written {
                line: n,
                program,
                func,
                description,
                from,
                to,
            });
            part = 1;
            continue;
        }
        let Some(w) = out.last_mut() else { continue };
        if part == 1 {
            match line.strip_prefix("- ") {
                Some(t) if !t.trim().is_empty() => w.from = t.to_string(),
                _ => return Err(expected("`- text`, the text the mutant replaces")),
            }
            part = 2;
            continue;
        }
        let Some(t) = line.strip_prefix("+ ").or((line == "+").then_some("")) else {
            return Err(expected("`+ text`, what replaces the `-` text"));
        };
        if t == w.from {
            return Err(format!(
                "{at}:{n}: the `+` text is the `-` text, so the mutant changes nothing\n  hint: write the wrong behaviour a test should catch"
            ));
        }
        w.to = t.to_string();
        part = 0;
    }
    match out.last() {
        None => Err(format!("{at}: no entries\n  hint: {FORMAT}")),
        Some(_) if part == 0 => Ok(out),
        Some(w) => Err(format!(
            "{at}:{}: the entry has no `{}` line\n  hint: {FORMAT}",
            w.line,
            if part == 1 { "-" } else { "+" }
        )),
    }
}

/// How a test's error `e` killed a mutant: `failed` (an assertion, an `Err` or a run-time
/// error), or the limit that stopped it. `Err` when kio failed, not the program.
fn how(e: &serde_json::Value) -> Result<String, String> {
    Ok(match e["kind"].as_str().unwrap_or_default() {
        "fuel" => "out of fuel".into(),
        "timeout" => "timeout; machine-dependent".into(),
        k @ ("memory" | "stack" | "calls" | "io") => format!("{k} limit"),
        "internal" => return Err(kio_host::escape_shown(e["message"].as_str().unwrap_or_default())),
        // H73: a contract the edit broke, named.
        "contract" => match e["loop"].as_u64() {
            // L58b: an invariant by its `L.K`.
            Some(l) => format!("contract: invariant {l}.{}", e["index"]),
            None => format!("contract: {} {}", e["clause"].as_str().unwrap_or_default(), e["index"]),
        },
        _ => "failed".into(),
    })
}

/// Characters of the site's line shown on each side of it.
const AROUND: usize = 24;

/// The site's text, its 1-based line and column (`lang::line_col`), the site with up to
/// `AROUND` characters of its line on each side, and the site's offset in that, in characters:
/// each one line, cut, and ASCII as the binds line shows a grant.
fn shown_site(text: &str, s: &Site) -> (String, (usize, usize, String, usize)) {
    let (n, col) = lang::line_col(text, s.start);
    let before = &text[text[..s.start].rfind('\n').map_or(0, |i| i + 1)..s.start];
    let after = &text[s.end..text[s.end..].find('\n').map_or(text.len(), |i| s.end + i)];
    let b = before.char_indices().rev().nth(AROUND - 1).map_or(0, |(i, _)| i);
    let a = after.char_indices().nth(AROUND).map_or(after.len(), |(i, _)| i);
    let from = cut(&one_line(&text[s.start..s.end]), 60);
    let mut around = shown_text(&format!("{}{from}{}", &before[b..], &after[..a]));
    // What precedes the site once runs of whitespace are one space.
    let lead = shown_text(&before[b..]);
    let mut at = lead.chars().count() + usize::from(!lead.is_empty() && before.ends_with(char::is_whitespace));
    if b > 0 {
        around = format!("...{around}");
        at += 3;
    }
    if a < after.len() {
        around += "...";
    }
    (ascii_chars(&from), (n, col, around, at))
}

/// Whether the line of `text` holding byte `at` has the tokens of a line of `old` (OLD's text of
/// the same function; `None`: the function is new).
fn in_old(old: Option<&String>, text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = token_text(&text[start..end]);
    old.is_some_and(|o| o.lines().any(|l| token_text(l) == line))
}

/// `t` on one line, runs of whitespace one space.
fn one_line(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `t` as the page shows source: one line, ASCII.
fn shown_text(t: &str) -> String {
    ascii_chars(&one_line(t))
}

/// Every edit the operators make in function text `text`, after its signature: `(start, end,
/// replacement)`, byte offsets into `text`. A comparison or logical operator is flipped only
/// where the parser found one (`ops`: the bytes between its operands, and the operator), so
/// `Vec<Int>` is never a site and `LIMIT > n` is.
fn edits(text: &str, ops: &[(usize, usize, &str)], from: usize) -> Vec<(usize, usize, String)> {
    let Ok(toks) = lang::lex::lex(text) else {
        return vec![];
    };
    let Some(body) = (toks.iter()).position(|t| t.span.start >= from && t.kind == Kind::Sym("{")) else {
        return vec![];
    };
    let mut out = token_edits(&toks, body, ops);
    out.extend(dropped(&toks, body));
    out
}

/// The edits in a contract clause's text `text` (H73): `edits`' token edits over the whole
/// clause, no statement dropped.
fn clause_edits(text: &str, ops: &[(usize, usize, &str)]) -> Vec<(usize, usize, String)> {
    match lang::lex::lex(text) {
        Ok(toks) => token_edits(&toks, 0, ops),
        Err(_) => vec![],
    }
}

/// The token edits of `toks` from index `body` on (`edits`).
fn token_edits(toks: &[Token], body: usize, ops: &[(usize, usize, &str)]) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let sym = |i: usize, s: &'static str| toks.get(i).is_some_and(|t| t.kind == Kind::Sym(s));
    for i in body..toks.len() {
        let t = &toks[i];
        let operator = |s: &str| (ops.iter()).any(|(l, r, op)| *op == s && (*l..*r).contains(&t.span.start));
        let to = match &t.kind {
            Kind::Sym(s) if !operator(s) => None,
            Kind::Sym(s) => [
                ("<", "<="),
                ("<=", "<"),
                (">", ">="),
                (">=", ">"),
                ("==", "!="),
                ("!=", "=="),
                ("&&", "||"),
                ("||", "&&"),
            ]
            .iter()
            .find(|(a, _)| a == s)
            .map(|(_, b)| b.to_string()),
            Kind::Keyword(k) if k == "true" => Some("false".into()),
            Kind::Keyword(k) if k == "false" => Some("true".into()),
            Kind::Int(n) => n.checked_add(1).map(|m| m.to_string()),
            Kind::Str(s) if !s.is_empty() => Some("\"\"".into()),
            Kind::Ident(n) => match n.as_str() {
                "is_ok" => Some("is_err".into()),
                "is_err" => Some("is_ok".into()),
                "is_some" => Some("is_none".into()),
                "is_none" => Some("is_some".into()),
                "Ok" if sym(i + 1, "(") => Some("Err".into()),
                _ => None,
            },
            _ => None,
        };
        if let Some(to) = to {
            out.push((t.span.start, t.span.end, to));
        }
        // `Some(x)` -> `None`.
        if t.kind == Kind::Ident("Some".into()) && sym(i + 1, "(") {
            if let Some(close) = closing(toks, i + 1) {
                out.push((t.span.start, toks[close].span.end, "None".into()));
            }
        }
    }
    out
}

/// The edit of constant text `text` (`const NAME: T = lit;`): an integer plus 1, a string
/// emptied, `true` and `false` swapped; `None` for a float or an empty string.
fn constant_edit(text: &str) -> Option<(usize, usize, String)> {
    let toks = lang::lex::lex(text).ok()?;
    let eq = toks.iter().position(|t| t.kind == Kind::Sym("="))?;
    let value = toks.get(eq + 1..)?.iter().take_while(|t| t.kind != Kind::Sym(";"));
    let value: Vec<&Token> = value.collect();
    let to = match value.iter().map(|t| &t.kind).collect::<Vec<_>>()[..] {
        [Kind::Int(n)] => n.checked_add(1)?.to_string(),
        [Kind::Sym("-"), Kind::Int(n)] => (1 - n).to_string(),
        [Kind::Keyword(k)] if k == "true" => "false".into(),
        [Kind::Keyword(k)] if k == "false" => "true".into(),
        [Kind::Str(s)] if !s.is_empty() => "\"\"".into(),
        _ => return None,
    };
    Some((value.first()?.span.start, value.last()?.span.end, to))
}

/// The index of the token closing the bracket opened at `open`.
fn closing(toks: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            Kind::Sym("(" | "[" | "{") => depth += 1,
            Kind::Sym(")" | "]" | "}") => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Each `;`-terminated statement in a block from `body` on that is an expression, an assignment
/// or `let _x = ..`, as an edit that removes it. A statement starts after the `{`, `;` or `}`
/// before it in its block; one that starts after a block's `}` (`let x = match .. { .. };`)
/// reads as empty and is skipped.
fn dropped(toks: &[Token], body: usize) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    // Each open bracket, and where the statement being read in it starts.
    let mut open: Vec<(&str, usize)> = Vec::new();
    for (i, t) in toks.iter().enumerate().skip(body) {
        match t.kind {
            Kind::Sym(s @ ("(" | "[" | "{")) => open.push((s, i + 1)),
            Kind::Sym(")" | "]") => _ = open.pop(),
            Kind::Sym("}") => {
                open.pop();
                if let Some(top) = open.last_mut() {
                    top.1 = i + 1;
                }
            }
            Kind::Sym(";") => {
                let Some((sym, start)) = open.last_mut() else { continue };
                let from = std::mem::replace(start, i + 1);
                let statement = match &toks[from..i] {
                    [Token {
                        kind: Kind::Ident(_), ..
                    }, ..] => true,
                    [Token {
                        kind: Kind::Keyword(k), ..
                    }, Token {
                        kind: Kind::Ident(n), ..
                    }, ..] => k == "let" && n.starts_with('_'),
                    _ => false,
                };
                if *sym == "{" && statement {
                    out.push((toks[from].span.start, t.span.end, String::new()));
                }
            }
            _ => {}
        }
    }
    out
}
