//! H90 (contracts.md 2.4 S-M4, D7): each generated mutant no test killed, of a body of a
//! function with a contract, proved against that function's own clauses with the solver. A
//! `refuted` obligation kills it only when its run, the model's values replayed on the mutant in
//! the interpreter with contracts on (as `kio check --prove` refutes), returns on the original
//! function: a failing input as a test's is. Every obligation `proved` is `holds`: the contract
//! does not tell the mutant apart. Anything else stays a plain survivor, `unknown` with why.
use super::*;
use crate::proofs::{self, Line, Prover, Status};

/// A survivor to prove: its row in the mutants' `out`, its run (its program), its function's key
/// and name as shown, and its edit (`file`, bytes `start..end` become `to`).
pub(super) struct Survivor<'a> {
    pub row: usize,
    pub run: usize,
    pub key: &'a str,
    pub func: &'a str,
    pub edit: (usize, usize, usize, &'a str),
}

/// Each run's program as checked and as read.
type Programs<'a> = [(Option<&'a lang::Program>, &'a Program)];

/// The program's files as the prover names them.
fn src(prog: &Program, files: &[(String, String)]) -> Vec<(String, String)> {
    (0..files.len())
        .map(|i| (json_path(prog, i), files[i].1.clone()))
        .collect()
}

/// How one survivor's proof came out.
enum Outcome {
    /// What broke (`ensures 2`), and the replayed values.
    Killed(String, Vec<(String, String)>),
    Holds,
    Unknown(String),
}

/// Proves each of `survivors` and writes the outcome into its row of `out`: a kill sets
/// `killed_by` (`proof: F ensures 2`), `how: "refuted"` and `values`; every proved row gains
/// `proof` (`refuted`, `holds`, `unknown`), `proof_reason`, `proof_rlimit` and `proof_ms`. `over`
/// says why no more may run once the mutants' budget is spent. Returns the counts, `rlimit` and
/// wall time, for Resources.
pub(super) fn run(
    solver: &prove::Solver,
    survivors: &[Survivor],
    programs: &Programs,
    out: &mut [serde_json::Value],
    over: &dyn Fn() -> Option<String>,
) -> serde_json::Value {
    let srcs: Vec<Vec<(String, String)>> = programs.iter().map(|(_, p)| src(p, &p.files)).collect();
    // Each run's original program, proved once per function a survivor is in.
    let mut originals: Vec<Option<Prover>> = (0..programs.len()).map(|_| None).collect();
    let start = std::time::Instant::now();
    let (mut killed, mut holds, mut unknown, mut rlimit, mut largest) = (0, 0, 0, 0u64, 0u64);
    for s in survivors {
        let t = std::time::Instant::now();
        let (outcome, used) = match over() {
            Some(why) => (Outcome::Unknown(why), 0),
            None => prove_one(solver, s, programs, &srcs, &mut originals),
        };
        let ms = t.elapsed().as_millis() as u64;
        rlimit += used;
        largest = largest.max(used);
        let row = &mut out[s.row];
        let (word, reason) = match outcome {
            Outcome::Killed(what, values) => {
                killed += 1;
                let vs: serde_json::Map<String, serde_json::Value> =
                    values.into_iter().map(|(p, v)| (p, json!(v))).collect();
                row["killed_by"] = json!(format!("proof: {} {what}", s.func));
                row["how"] = json!("refuted");
                row["stopped_by"] = json!(null);
                row["discarded_by"] = json!(null);
                row["values"] = json!(vs);
                ("refuted", None)
            }
            Outcome::Holds => {
                holds += 1;
                ("holds", None)
            }
            Outcome::Unknown(why) => {
                unknown += 1;
                ("unknown", Some(why))
            }
        };
        row["proof"] = json!(word);
        row["proof_reason"] = json!(reason);
        row["proof_rlimit"] = json!(used);
        row["proof_ms"] = json!(ms);
    }
    json!({"proved": survivors.len(), "killed": killed, "holds": holds, "unknown": unknown,
        "rlimit": rlimit, "largest_rlimit": largest, "ms": start.elapsed().as_millis() as u64})
}

/// One survivor proved: its outcome and the `rlimit` its queries spent.
fn prove_one<'s>(
    solver: &'s prove::Solver,
    s: &Survivor,
    programs: &Programs,
    srcs: &'s [Vec<(String, String)>],
    originals: &mut [Option<Prover<'s>>],
) -> (Outcome, u64) {
    let unknown = |why: &str| (Outcome::Unknown(why.to_string()), 0);
    let (Some(p), prog) = programs[s.run] else {
        return unknown("the program does not check");
    };
    let original = match &mut originals[s.run] {
        Some(o) => o,
        slot => match Prover::new(p, solver, &srcs[s.run]) {
            Some(o) => slot.insert(o),
            None => return unknown("the program has no contract to prove"),
        },
    };
    // The original's proofs of the function and of what it rests on: the mutant's callees are
    // the same, so only its own function is proved again.
    original.function(s.key);
    let (file, start, end, to) = s.edit;
    let mut files = prog.files.clone();
    files[file].1.replace_range(start..end, to);
    let Ok(mp) = kio_host::check_for_tests(&files) else {
        return unknown("the mutant does not check");
    };
    let msrc = src(prog, &files);
    let Some(mut mutant) = Prover::new(&mp, solver, &msrc) else {
        return unknown("the mutant has no contract to prove");
    };
    mutant.assume(original.proved_except(s.key));
    let lines = mutant.function(s.key);
    let used = lines
        .iter()
        .map(|l| l.rlimit.unwrap_or(0) + l.simplify_rlimit.unwrap_or(0))
        .sum();
    (outcome(original, &mutant, s.key, &lines, &msrc), used)
}

/// What the mutant's `lines` show, its refutations' runs repeated on `original`.
fn outcome(original: &Prover, mutant: &Prover, key: &str, lines: &[Line], src: &[(String, String)]) -> Outcome {
    if let Some(r) = lines.iter().find(|l| l.kind == "fragment") {
        return Outcome::Unknown(format!("not in fragment: {}", r.reason.as_deref().unwrap_or("")));
    }
    let mut first_err = None;
    for l in lines.iter().filter(|l| l.status == Status::Refuted) {
        match original.returns_on(mutant, key, l) {
            Ok(()) => return Outcome::Killed(broke(l, src), l.values.clone()),
            Err(why) => _ = first_err.get_or_insert(format!("{} refuted, but {why}", l.what)),
        }
    }
    if let Some(why) = first_err {
        return Outcome::Unknown(why);
    }
    match lines.iter().find(|l| l.status != Status::Proved) {
        None if !lines.is_empty() => Outcome::Holds,
        None => Outcome::Unknown("no obligation".into()),
        Some(l) => Outcome::Unknown(format!("{}: {}", l.what, l.reason.as_deref().unwrap_or(""))),
    }
}

/// What a refuted line broke, as `killed_by` names it: `ensures 2`, `requires 1 of g at
/// app.kio:3:5`, `no overflow at app.kio:4:9`.
fn broke(l: &Line, src: &[(String, String)]) -> String {
    let at = proofs::loc(src, l.span);
    match (l.kind, l.clause, l.invariant) {
        ("ensures", Some(i), _) => format!("ensures {i}"),
        ("call_requires", Some(i), _) => format!("requires {i} of {} at {at}", l.callee.as_deref().unwrap_or("")),
        ("invariant_entry", _, Some((lp, k))) => format!("invariant {lp}.{k} on entry"),
        ("invariant_kept", _, Some((lp, k))) => format!("invariant {lp}.{k} preserved"),
        ("no_overflow", _, _) => format!("{} at {at}", l.stop.unwrap_or("no overflow")),
        _ => l.what.clone(),
    }
}
