//! `kio check --prove` (H81, contracts.md 3.3): every obligation of each contracted function of
//! the root file and of the program's own modules (H92; a dependency's with `--all`), and of each
//! function whose contract their proofs rest on, from prove/'s queries and the pinned solver, as
//! `proved`, `refuted`, `contradictory` or `unknown`. `proved` only on `unsat` with the
//! obligation's own assumptions consistent; `refuted` only when the model, replayed as a call in
//! the interpreter with contracts on, shows that violation or stop at that operator or call;
//! otherwise `unknown`, with its reason and the fix. An assumed contract shows its own status and
//! the weakest of what it rests on, transitively.

use lang::eval::{run_module, Caps, RunErr, Value, CLAUSE_STOPPED, CONTRACT_VIOLATED};
use lang::ir::{EnumRef, FuncId, Module, Ty};
use lang::prop::{case_entry, debug_literal, generate, size_of_case, Rng};
use lang::Span;
use prove::{Answer, Assumption, Kind, Name, Obligation, Solver, Source, Stop};
use std::collections::{HashMap, HashSet};

/// The seed and the number of draws for the parts of a model a replay cannot take from it.
const SEED: u64 = 1;
const TRIES: u64 = 100;
/// Interpreter steps (calls and loop passes) one replay may take.
const STEPS: u64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Proved,
    Refuted,
    Contradictory,
    Unknown,
}

impl Status {
    /// Weakest first: `refuted`, `contradictory`, `unknown`, `proved`.
    fn rank(self) -> u8 {
        match self {
            Status::Refuted => 0,
            Status::Contradictory => 1,
            Status::Unknown => 2,
            Status::Proved => 3,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Status::Proved => "proved",
            Status::Refuted => "refuted",
            Status::Contradictory => "contradictory",
            Status::Unknown => "unknown",
        }
    }
}

/// One obligation's status, or a refusal (every obligation of its function is then `unknown`).
#[derive(Debug, Clone)]
pub struct Line {
    /// `ensures`, `call_requires`, `no_overflow`, `clause_overflow`, `assumptions` or `fragment`.
    pub kind: &'static str,
    /// What it shows, as the human line names it (`ensures 2 \`..\``).
    pub what: String,
    /// The clause, 1-based, for `ensures`, `call_requires` and `clause_overflow`.
    pub clause: Option<u32>,
    /// The clause's text, for `ensures` and `call_requires`.
    pub text: Option<String>,
    pub callee: Option<String>,
    /// For an O2 or O4, what it shows without its clause: `no overflow`, `index in bounds`,
    /// `slice in bounds`, `slice on character boundaries`, `unwrap succeeds`, `split separator not
    /// empty`, `iso_utc in range`.
    pub stop: Option<&'static str>,
    pub span: Span,
    pub status: Status,
    pub reason: Option<String>,
    pub hint: Option<String>,
    pub assumes: Vec<Assumed>,
    pub hash: Option<String>,
    /// The `(check-sat)` run's count.
    pub rlimit: Option<u64>,
    /// `plain` or `simplify`: how z3 was asked when it answered (`None`: no solver run).
    pub strategy: Option<&'static str>,
    /// The second attempt's count, when `(check-sat)` spent `rlimit` (H96).
    pub simplify_rlimit: Option<u64>,
    pub values: Vec<(String, String)>,
    pub test: Option<String>,
    /// Why a refuted line has no `test`: no test in the root can call the function.
    pub no_test: Option<String>,
    /// `unknown` because the solver ran past the wall cap, not its `rlimit`: a machine's answer,
    /// which review does not compare.
    pub wall: bool,
    /// What showed the function's assumptions hold together (H100); `None` when nothing did or
    /// it has none.
    pub vacuity: Option<Vacuity>,
    /// For an invariant's line (H102): its loop `L` and its index `K`, both 1-based.
    pub invariant: Option<(u32, u32)>,
    /// A refuted line's run (H90): its arguments, and whether it checked clause calls.
    pub replay: Option<(Vec<Value>, bool)>,
    /// A refuted `ensures`' `result` on that run, when the clause names it (RV8a's verdict line).
    pub result: Option<String>,
}

/// What showed a function's assumptions satisfiable: its vacuity query's `sat`, or a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vacuity {
    Solver,
    /// The run's draw (1-based, of `TRIES`) and its parameters' values.
    Run {
        draw: u64,
        values: Vec<(String, String)>,
    },
}

/// What an obligation takes on trust (a callee's contract, an opaque call's result, a loop's
/// invariant) or depends on (a function's body, unfolded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assumed {
    /// `contract`, `opaque`, `unfold` or `invariant` (H102: `name` is `L.K`, `why` its text and
    /// place, `status` whether its loop is proved).
    pub kind: &'static str,
    pub name: String,
    /// Why an opaque callee is: the form that kept it so and where (`a \`for\` loop at f.kio:3:5`).
    pub why: Option<String>,
    /// A contract's function's own status (its proof summary).
    pub status: Option<Status>,
    /// Every contract that function's proofs rest on, transitively, each with its own status, in
    /// the order first met.
    pub rests: Vec<(String, Status)>,
}

impl Assumed {
    /// The first of the weakest contracts it rests on, when weaker than its own status.
    pub fn weakest(&self) -> Option<&(String, Status)> {
        let own = self.status?;
        (self.rests.iter())
            .filter(|(_, s)| s.rank() < own.rank())
            .min_by_key(|(_, s)| s.rank())
    }

    /// What it stands on: its own status, or the weakest it rests on.
    pub fn standing(&self) -> Option<Status> {
        self.weakest().map(|w| w.1).or(self.status)
    }
}

impl Line {
    pub(crate) fn new(kind: &'static str, what: String, span: Span, status: Status) -> Line {
        Line {
            kind,
            what,
            clause: None,
            text: None,
            callee: None,
            stop: None,
            span,
            status,
            reason: None,
            hint: None,
            assumes: Vec::new(),
            hash: None,
            rlimit: None,
            strategy: None,
            simplify_rlimit: None,
            values: Vec::new(),
            test: None,
            no_test: None,
            wall: false,
            vacuity: None,
            invariant: None,
            replay: None,
            result: None,
        }
    }
}

/// A function's status: `refuted` if any obligation is, else `contradictory`, else `unknown`, else
/// `proved`.
pub fn summary(lines: &[Line]) -> Status {
    let any = |s| lines.iter().any(|l| l.status == s);
    [Status::Refuted, Status::Contradictory, Status::Unknown]
        .into_iter()
        .find(|s| any(*s))
        .unwrap_or(Status::Proved)
}

pub struct Prover<'a> {
    /// The program lowered; `None` when every contracted function is generic.
    lowered: Option<Module>,
    /// The generic contracted functions, refused whole, and their instances with them.
    generic: Vec<(String, Span)>,
    /// The functions a test in the root can call: its own, and the `pub` ones of the modules it
    /// declares.
    callable: HashSet<String>,
    solver: &'a Solver,
    src: &'a [(String, String)],
    done: HashMap<String, Vec<Line>>,
    /// Each proved function's loops (H102).
    loops: HashMap<String, Vec<LoopRow>>,
}

/// A loop of a proved function (H102): where, its invariants' texts, and whether every one of
/// its O5, O6 and invariant stops is proved with what it rests on (`None`: it has none).
#[derive(Debug, Clone)]
pub struct LoopRow {
    pub span: Span,
    pub invariants: Vec<String>,
    pub proved: Option<bool>,
}

/// Every contracted function, by key, with its first clause's span, in key order.
pub fn contracted(p: &lang::Program) -> Vec<(String, Span)> {
    let mut out: Vec<(String, Span)> = Vec::new();
    for c in lang::contract_clauses(p) {
        if c.kind != lang::ClauseKind::Invariant && !out.iter().any(|(f, _)| *f == c.function) {
            out.push((c.function, c.span));
        }
    }
    out
}

/// The contracted functions of the files `proved` marks (the root's, `mod::name` a module's), by
/// key, file by file in load order, each in source order (H92).
pub fn roots(p: &lang::Program, proved: &[bool]) -> Vec<(String, Span)> {
    let mut out: Vec<(String, Span)> = (contracted(p).into_iter())
        .filter(|(f, s)| proved.get(s.file as usize) == Some(&true) && (s.file > 0 || !f.contains("::")))
        .collect();
    out.sort_by_key(|(_, s)| (s.file, s.start));
    out
}

impl<'a> Prover<'a> {
    /// `None` when there is no contracted function.
    pub fn new(p: &lang::Program, solver: &'a Solver, src: &'a [(String, String)]) -> Option<Prover<'a>> {
        let (generic, plain): (Vec<_>, Vec<_>) = contracted(p).into_iter().partition(|(f, _)| p.generic(f));
        // Every non-generic function is lowered whichever is the entry.
        let entry = plain.first().map_or("", |(f, _)| f.as_str());
        let lowered = (!plain.is_empty()).then(|| lang::lower::lower_entry(p, &lang::CapTable::v0(), entry));
        let root = src.first().map_or("", |(_, t)| t.as_str());
        let mods: Vec<String> = (lang::parse::parse_all(root, 0).items.into_iter())
            .filter_map(|i| match i {
                lang::ast::Item::Mod(name, _) => Some(name),
                _ => None,
            })
            .collect();
        let callable = (plain.iter())
            .map(|(f, _)| f)
            .filter(|f| match f.rsplit_once("::") {
                None => true,
                Some((m, _)) => mods.iter().any(|d| d == m) && p.public(f),
            })
            .cloned()
            .collect();
        Some(Prover {
            lowered,
            generic,
            callable,
            solver,
            src,
            done: HashMap::new(),
            loops: HashMap::new(),
        })
    }

    /// The loops of function `name`, once proved (`function`).
    pub fn loops(&self, name: &str) -> Vec<LoopRow> {
        self.loops.get(name).cloned().unwrap_or_default()
    }

    /// H90: every function proved so far but `name`, for `assume` in a prover of this program
    /// with only `name`'s body edited, whose other proofs are these.
    pub fn proved_except(&self, name: &str) -> HashMap<String, Vec<Line>> {
        (self.done.iter())
            .filter(|(f, _)| *f != name)
            .map(|(f, l)| (f.clone(), l.clone()))
            .collect()
    }

    /// H90: take `done`'s lines as these functions' proofs.
    pub fn assume(&mut self, done: HashMap<String, Vec<Line>>) {
        self.done.extend(done);
    }

    /// H90: whether `name` of this program returns, called with contracts on with the arguments
    /// of `l`, a line `from` refuted (`from` proves this program with one body edited); `Err`
    /// says why not, or why the run cannot be made.
    pub fn returns_on(&self, from: &Prover, name: &str, l: &Line) -> Result<(), String> {
        let (Some((args, deep)), Some(m), Some(n)) = (&l.replay, &self.lowered, &from.lowered) else {
            return Err("the refutation has no run to repeat".into());
        };
        // Values name structs, enums and functions by index: the same only in the same tables.
        let names = |m: &Module| m.funcs.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        if m.structs != n.structs || m.enums != n.enums || names(m) != names(n) {
            return Err("the edit changed what the program declares, so its values cannot run on the original".into());
        }
        let Some(i) = m.funcs.iter().position(|f| f.name == name) else {
            return Err(format!("the original has no `{name}`"));
        };
        let mut entry = m.clone();
        entry.main = FuncId(i as u32);
        case_entry(&mut entry, args);
        let main = entry.main.0 as usize;
        entry.funcs[main].name = format!("{name}#replay");
        match run_module(&entry, &mut NoCaps(0, *deep)) {
            Ok(_) => Ok(()),
            Err(e) if e.limit => Err(format!("on its values the original stopped at a limit ({})", e.msg)),
            Err(e) => {
                let at = loc(self.src, e.stopped_at.map_or(e.span, |s| *s));
                let msg = e.msg.strip_prefix(CLAUSE_STOPPED).unwrap_or(&e.msg);
                let msg = msg.lines().next().unwrap_or("");
                Err(format!("the original stops on its values too ({msg} at {at})"))
            }
        }
    }

    fn m(&self) -> &Module {
        self.lowered.as_ref().expect("a non-generic function was lowered")
    }

    /// Every line of function `name`, proved once.
    pub fn function(&mut self, name: &str) -> Vec<Line> {
        if let Some(l) = self.done.get(name) {
            return l.clone();
        }
        // An instance (`id<Int>`) is refused as its generic function is, callee or not.
        let base = name.split('<').next().unwrap_or(name);
        let generic = self.generic.iter().find(|(f, _)| f == base).map(|(_, s)| *s);
        let at = (self.lowered.as_ref()).and_then(|m| m.funcs.iter().position(|f| f.name == name));
        let lines = match (generic, at) {
            (Some(span), _) => {
                let mut l = Line::new("fragment", "not in fragment".into(), span, Status::Unknown);
                l.reason = Some(
                    "a generic function: each instance is a function of its own, which kio does not prove yet".into(),
                );
                l.hint = Some("keep the function `tested`, or state the contract on a non-generic wrapper".into());
                vec![l]
            }
            (None, Some(i)) => self.prove(FuncId(i as u32)),
            (None, None) => Vec::new(),
        };
        self.done.insert(name.to_string(), lines.clone());
        lines
    }

    /// Every function whose contract the proofs of `roots` rest on, transitively, that is not a
    /// root, with the first function found assuming it, in the order found.
    pub fn reached(&mut self, roots: &[String]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut queue: Vec<String> = roots.to_vec();
        let mut i = 0;
        while i < queue.len() {
            let f = queue[i].clone();
            i += 1;
            for a in self.function(&f).iter().flat_map(|l| l.assumes.clone()) {
                // An instance of a root generic function is refused under the root's line.
                let base = a.name.split('<').next().unwrap_or(&a.name).to_string();
                if a.kind == "contract" && !roots.contains(&base) && !out.iter().any(|(g, _)| *g == a.name) {
                    out.push((a.name.clone(), f.clone()));
                    queue.push(a.name);
                }
            }
        }
        out
    }

    fn prove(&mut self, f: FuncId) -> Vec<Line> {
        let (os, refused) = match prove::obligations(self.m(), f) {
            Ok(x) => x,
            Err(refusals) => {
                return (refusals.into_iter())
                    .map(|r| {
                        let mut l = Line::new("fragment", "not in fragment".into(), r.span, Status::Unknown);
                        l.reason = Some(r.why);
                        l.hint = Some(r.hint);
                        l
                    })
                    .collect();
            }
        };
        let rlimit = prove::rlimit();
        let mut out = Vec::new();
        // The function's assumptions together: `Err` names why no obligation can be `proved`.
        let mut consistent: Result<(), String> = Ok(());
        // They contradict: an obligation's `unsat` then counts only when its own facts hold together.
        let mut contradictory = false;
        let mut vacuity = None;
        for o in os.iter().filter(|o| o.kind == Kind::Vacuity) {
            let r = prove::run(self.solver, o, vacuity_rlimit(rlimit));
            match r.answer {
                Answer::Sat(_) => vacuity = Some(Vacuity::Solver),
                Answer::Unsat => {
                    contradictory = true;
                    let mut l = Line::new("assumptions", "the assumptions".into(), o.span, Status::Contradictory);
                    l.reason = Some(self.contradiction(&r.core));
                    l.hint = Some("a contradiction proves anything: fix the clause".into());
                    l.hash = Some(hex(&o.hash));
                    (l.rlimit, l.strategy, l.simplify_rlimit) = (r.rlimit, Some(r.strategy.word()), r.simplify_rlimit);
                    l.assumes = self.assumes(o);
                    out.push(l);
                }
                Answer::Unknown(why) => consistent = Err(why),
            }
        }
        // Lines whose own query is `unsat` but whose assumptions the solver could not tell.
        let mut unsure_unsat = Vec::new();
        for o in os.iter().filter(|o| o.kind != Kind::Vacuity) {
            let mut l = self.line(f, o);
            l.hash = Some(hex(&o.hash));
            l.assumes = self.assumes(o);
            let r = prove::run(self.solver, o, rlimit);
            (l.rlimit, l.strategy, l.simplify_rlimit) = (r.rlimit, Some(r.strategy.word()), r.simplify_rlimit);
            let unsure = |l: &mut Line, why: &str| {
                l.status = Status::Unknown;
                l.reason = Some(format!(
                    "the solver could not tell whether its assumptions hold together: {}",
                    because(why)
                ));
                l.hint = Some(limit_hint(why, &o.query));
                l.wall = why == WALL_CAP;
            };
            match r.answer {
                // Facts before the contradiction (an operator before the call) may still hold.
                Answer::Unsat if contradictory => {
                    let own = Obligation {
                        query: o.facts.clone(),
                        names: Vec::new(),
                        ..o.clone()
                    };
                    match prove::run(self.solver, &own, rlimit).answer {
                        Answer::Sat(_) => l.status = Status::Proved,
                        Answer::Unsat => {
                            l.status = Status::Contradictory;
                            l.reason = Some("its assumptions contradict (above)".into());
                        }
                        Answer::Unknown(why) => unsure(&mut l, &why),
                    }
                }
                Answer::Unsat => match &consistent {
                    Ok(()) => l.status = Status::Proved,
                    Err(why) => {
                        unsure(&mut l, why);
                        unsure_unsat.push(out.len());
                    }
                },
                Answer::Unknown(why) => {
                    l.status = Status::Unknown;
                    l.hint = Some(limit_hint(&why, &o.query));
                    l.reason = Some(because(&why));
                    l.wall = why == WALL_CAP;
                }
                Answer::Sat(ref model) => self.replay(f, o, model, &r, &mut l),
            }
            out.push(l);
        }
        // H100: a run that returns shows the assumptions hold together, as the solver's `sat`
        // would; then each `unsat` proves its obligation.
        if !unsure_unsat.is_empty() {
            match self.witness(f) {
                Some((draw, values)) => {
                    vacuity = Some(Vacuity::Run { draw, values });
                    for &i in &unsure_unsat {
                        let l = &mut out[i];
                        (l.status, l.reason, l.hint, l.wall) = (Status::Proved, None, None, false);
                    }
                }
                None => {
                    for &i in &unsure_unsat {
                        let r = out[i].reason.as_mut().expect("an unsure line has its reason");
                        r.push_str(&format!(" (no run of {TRIES} drawn inputs returned)"));
                    }
                }
            }
        }
        for l in out.iter_mut().filter(|l| l.kind != "assumptions") {
            l.vacuity = vacuity.clone();
        }
        // An `ensures` outside the fragment: its own line, the others proved without it.
        let c = self.m().funcs[f.0 as usize].contract.as_ref();
        for r in refused {
            let prove::Scope::Ensures(i) = r.scope else {
                continue;
            };
            let text = c.map_or(String::new(), |c| c.ensures[i as usize].text.clone());
            let what = format!("ensures {} `{}`", i + 1, shown(&text));
            let mut l = Line::new("ensures", what, r.span, Status::Unknown);
            (l.clause, l.text) = (Some(i + 1), Some(text));
            l.reason = Some(match r.why == prove::NEVER_RETURNS.0 {
                true => r.why,
                false => format!("not in fragment: {}", r.why),
            });
            l.hint = Some(r.hint);
            out.push(l);
        }
        self.rests(f, &mut out);
        distinct_tests(&mut out);
        out
    }

    /// H102 (open_questions 1067): the loops proved are the greatest set whose O5, O6 and
    /// invariant stops are all `proved` and rest only on loops in the set (induction over the
    /// run: no head is the first to break one). A `proved` line resting on a loop outside it is
    /// `unknown`, naming the invariant, as is an `unknown` one beside the loop's own; each
    /// invariant assumption shows its loop's status.
    fn rests(&mut self, f: FuncId, out: &mut [Line]) {
        let loops = prove::loops(self.m(), f);
        let numbered: Vec<&prove::Loop> = loops.iter().filter(|l| l.number.is_some()).collect();
        let on = |l: &Line| -> Vec<u32> {
            let mut ls: Vec<u32> = (l.assumes.iter())
                .filter(|a| a.kind == "invariant")
                .filter_map(|a| a.name.split('.').next()?.parse().ok())
                .collect();
            ls.dedup();
            ls
        };
        let mut set: Vec<u32> = numbered.iter().filter_map(|l| l.number).collect();
        loop {
            let keep: Vec<u32> = (set.iter().copied())
                .filter(|&n| {
                    (out.iter().filter(|l| l.invariant.map(|i| i.0) == Some(n)))
                        .all(|l| l.status == Status::Proved && on(l).iter().all(|m| set.contains(m)))
                })
                .collect();
            if keep.len() == set.len() {
                break;
            }
            set = keep;
        }
        // Why loop `n` is not proved: its first own line not proved, or the loop that line rests on.
        let why = |n: u32, out: &[Line]| -> String {
            let own = out.iter().filter(|l| l.invariant.map(|i| i.0) == Some(n));
            match own.clone().find(|l| l.status != Status::Proved) {
                Some(l) => {
                    let what = match l.kind {
                        "invariant_entry" => "on entry",
                        "invariant_kept" => "preserved",
                        _ => l.stop.unwrap_or("no overflow"),
                    };
                    format!("{what}: {}", l.status.word())
                }
                None => {
                    let l = own.clone().find(|l| on(l).iter().any(|m| !set.contains(m)));
                    let m = l.map_or(0, |l| on(l).into_iter().find(|m| !set.contains(m)).unwrap_or(0));
                    format!("it rests on loop {m}, which is not established")
                }
            }
        };
        let reasons: Vec<(u32, String)> = numbered
            .iter()
            .filter_map(|l| l.number)
            .filter(|n| !set.contains(n))
            .map(|n| (n, why(n, out)))
            .collect();
        for l in out.iter_mut() {
            for a in l.assumes.iter_mut().filter(|a| a.kind == "invariant") {
                let n: u32 = a.name.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                a.status = Some(if set.contains(&n) {
                    Status::Proved
                } else {
                    Status::Unknown
                });
            }
            // An `unknown` whose model may be a state no run reaches says why as well: the loop.
            let open = l.status == Status::Unknown && l.invariant.is_none() && !l.wall;
            if l.status != Status::Proved && !open {
                continue;
            }
            let Some(a) = (l.assumes.iter()).find(|a| a.kind == "invariant" && a.status != Some(Status::Proved)) else {
                continue;
            };
            let n: u32 = a.name.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let own = reasons.iter().find(|(m, _)| *m == n).map_or("", |(_, w)| w.as_str());
            l.status = Status::Unknown;
            l.reason = Some(format!(
                "rests on invariant {} {}, which is not established ({own})",
                a.name,
                a.why.as_deref().unwrap_or("")
            ));
            l.hint = Some("fix that invariant first: its lines are above".into());
        }
        let rows = (loops.iter())
            .map(|l| LoopRow {
                span: l.span,
                invariants: l.invariants.iter().map(|(t, _)| t.clone()).collect(),
                proved: l.number.map(|n| set.contains(&n)),
            })
            .collect();
        let name = self.m().funcs[f.0 as usize].name.clone();
        self.loops.insert(name, rows);
    }

    /// Invariant `index` (0-based) of loop `l` of `f`: its text and attribute span.
    fn invariant(&self, f: FuncId, l: u32, index: u32) -> (String, Span) {
        (prove::loops(self.m(), f).into_iter())
            .find(|x| x.number == Some(l))
            .and_then(|x| x.invariants.get(index as usize).cloned())
            .expect("an obligation's invariant is in its function")
    }

    /// The line for `o` before it is answered: what it shows and where.
    fn line(&self, f: FuncId, o: &Obligation) -> Line {
        let func = &self.m().funcs[f.0 as usize];
        let c = func.contract.as_ref().expect("a contracted function");
        let mut text = None;
        let (kind, what, clause, callee) = match &o.kind {
            Kind::Ensures(i) => {
                text = Some(c.ensures[*i as usize].text.clone());
                (
                    "ensures",
                    format!("ensures {} `{}`", i + 1, shown(&c.ensures[*i as usize].text)),
                    Some(i + 1),
                    None,
                )
            }
            Kind::CallRequires { callee, index } => {
                let g = self.m().funcs.iter().find(|g| g.name == *callee);
                text = (g.and_then(|g| g.contract.as_ref())).map(|k| k.requires[*index as usize].text.clone());
                let clause = text.as_ref().map_or(String::new(), |t| format!(" `{}`", shown(t)));
                (
                    "call_requires",
                    format!("call to `{callee}`: requires {}{clause}", index + 1),
                    Some(index + 1),
                    Some(callee.clone()),
                )
            }
            Kind::ClauseCallRequires {
                callee,
                index,
                requires,
                clause,
            } => {
                let g = self.m().funcs.iter().find(|g| g.name == *callee);
                text = (g.and_then(|g| g.contract.as_ref())).map(|k| k.requires[*index as usize].text.clone());
                let shown_text = text.as_ref().map_or(String::new(), |t| format!(" `{}`", shown(t)));
                let k = if *requires { "requires" } else { "ensures" };
                (
                    "call_requires",
                    format!(
                        "call to `{callee}`: requires {}{shown_text} in {k} {}",
                        index + 1,
                        clause + 1
                    ),
                    Some(index + 1),
                    Some(callee.clone()),
                )
            }
            Kind::NoStop => ("no_overflow", o.stop.what().to_string(), None, None),
            Kind::ClauseStop { requires, index } => {
                let k = if *requires { "requires" } else { "ensures" };
                (
                    "clause_overflow",
                    format!("{} in {k} {}", o.stop.what(), index + 1),
                    Some(index + 1),
                    None,
                )
            }
            Kind::InvariantEntry { r#loop, index } | Kind::InvariantKept { r#loop, index } => {
                let (t, _) = self.invariant(f, *r#loop, *index);
                let (kind, when) = match o.kind {
                    Kind::InvariantEntry { .. } => ("invariant_entry", "on entry"),
                    _ => ("invariant_kept", "preserved"),
                };
                let what = format!("invariant {}.{} `{}` {when}", r#loop, index + 1, shown(&t));
                text = Some(t);
                (kind, what, None, None)
            }
            Kind::InvariantStop { r#loop, index } => (
                "invariant_stop",
                format!("{} in invariant {}.{}", o.stop.what(), r#loop, index + 1),
                None,
                None,
            ),
            Kind::Vacuity => unreachable!("answered apart"),
        };
        let mut l = Line::new(kind, what, o.span, Status::Unknown);
        (l.clause, l.callee, l.text) = (clause, callee, text);
        if matches!(
            o.kind,
            Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. }
        ) {
            l.stop = Some(o.stop.what());
        }
        if let Kind::InvariantEntry { r#loop, index }
        | Kind::InvariantKept { r#loop, index }
        | Kind::InvariantStop { r#loop, index } = o.kind
        {
            l.invariant = Some((r#loop, index + 1));
        }
        l
    }

    fn assumes(&mut self, o: &Obligation) -> Vec<Assumed> {
        (o.assumes.iter())
            .map(|a| match a {
                Assumption::Contract { function } => {
                    let ls = self.function(function);
                    let mut rests: Vec<(String, Status)> = Vec::new();
                    for x in ls.iter().flat_map(|l| &l.assumes).filter(|x| x.kind == "contract") {
                        let own = (x.name.clone(), x.status.unwrap_or(Status::Unknown));
                        for (g, s) in std::iter::once(own).chain(x.rests.iter().cloned()) {
                            if g != *function && !rests.iter().any(|(h, _)| *h == g) {
                                rests.push((g, s));
                            }
                        }
                    }
                    Assumed {
                        kind: "contract",
                        name: function.clone(),
                        why: None,
                        status: Some(summary(&ls)),
                        rests,
                    }
                }
                Assumption::Opaque { call } => Assumed {
                    kind: "opaque",
                    name: call.clone(),
                    why: (o.why.iter().find(|(n, _)| n == call)).map(|(_, r)| {
                        let form = r.why.split_once(": ").map_or(r.why.as_str(), |(f, _)| f);
                        format!("{form} at {}", loc(self.src, r.inner.unwrap_or(r.span)))
                    }),
                    status: None,
                    rests: Vec::new(),
                },
                Assumption::Unfold { function } => Assumed {
                    kind: "unfold",
                    name: function.clone(),
                    why: None,
                    status: None,
                    rests: Vec::new(),
                },
                // Its status is its loop's, set once every line is answered (`rests`).
                Assumption::Invariant {
                    function,
                    r#loop,
                    index,
                    text,
                } => {
                    let f = self
                        .m()
                        .funcs
                        .iter()
                        .position(|g| g.name == *function)
                        .expect("its function");
                    let (_, span) = self.invariant(FuncId(f as u32), *r#loop, *index);
                    Assumed {
                        kind: "invariant",
                        name: format!("{}.{}", r#loop, index + 1),
                        why: Some(format!("`{}` at {}", shown(text), loc(self.src, span))),
                        status: None,
                        rests: Vec::new(),
                    }
                }
            })
            .collect()
    }

    /// Which clauses an unsat core names: `requires 1 and requires 3 contradict`.
    fn contradiction(&self, core: &[Source]) -> String {
        let mut parts: Vec<String> = Vec::new();
        for s in core {
            let part = match s {
                Source::Requires(i) => format!("requires {}", i + 1),
                Source::Contract { callee, span } => format!("`{callee}`'s contract at {}", loc(self.src, *span)),
                // The stop's own name: `requires 1's split separator not empty`.
                Source::Stops(i, stop) => format!("requires {}'s {}", i + 1, stop.what()),
                Source::Invariant { r#loop, index, span } => {
                    format!("invariant {}.{} at {}", r#loop, index + 1, loc(self.src, *span))
                }
            };
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        match parts.as_slice() {
            [] => "the `requires` and the contracts it assumes contradict".into(),
            [one] => format!("{one} can never hold"),
            [init @ .., last] => format!("{} and {last} contradict", init.join(", ")),
        }
    }

    /// `l` from a `sat` answer: `refuted` when a call with the model's values, run in the
    /// interpreter with contracts on, shows the violation or stop `o` is about; else `unknown`.
    fn replay(&self, f: FuncId, o: &Obligation, model: &[(String, String)], run: &prove::Run, l: &mut Line) {
        let calls = &run.calls;
        let func = &self.m().funcs[f.0 as usize];
        let params: Vec<(String, Ty)> = (func.locals[..func.params as usize].iter())
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let mut entry = self.m().clone();
        entry.main = f;
        let mut met = false;
        let mut stopped = None;
        // The first run error that was not the one `o` is about: where the model's values stop.
        let mut other: Option<RunErr> = None;
        let mut drew = false;
        for i in 0..TRIES {
            let mut d = Draw {
                rng: Rng::for_case(SEED, i),
                size: size_of_case(i as usize),
                opaque: HashMap::new(),
                drew: false,
                alien: None,
            };
            let args: Vec<Value> = (params.iter())
                .map(|(n, t)| build(self.m(), t, n, model, &mut d))
                .collect();
            if let Some(ty) = d.alien {
                // A string of characters past 255, or (for `Str`) of bytes that are not UTF-8:
                // the proof ranges over such strings too, but no run can pass one.
                l.status = Status::Unknown;
                l.reason = Some(format!(
                    "counterexample did not replay: the solver chose a value that is not a `{ty}`"
                ));
                l.hint = Some("keep the function `tested`; its tests show what the proof could not".into());
                return;
            }
            case_entry(&mut entry, &args);
            // Not `<f>::case`: the entry is no property, so a `requires` false in `f`'s body is a
            // violation, never a discarded case.
            let main = entry.main.0 as usize;
            entry.funcs[main].name = format!("{}#replay", func.name);
            // A clause call's `requires` is checked only by a run that checks clause calls (H101).
            let deep = matches!(o.kind, Kind::ClauseCallRequires { .. });
            let r = run_module(&entry, &mut NoCaps(0, deep));
            entry.funcs.pop();
            entry.main = f;
            let values = || -> Vec<(String, String)> {
                (model.iter())
                    .map(|(p, v)| (p.clone(), at(self.m(), &params, &args, p).unwrap_or_else(|| v.clone())))
                    .collect()
            };
            match r {
                // A stack or step limit says nothing of the contracts: the replay cannot settle it.
                Err(e) if e.limit => {
                    stopped = Some((e.msg, values()));
                    break;
                }
                Err(e) if self.shows(f, o, &e) => {
                    self.refute(f, o, &args, values(), &e, l);
                    return;
                }
                Err(e) if self.own_requires(f, &e) => {}
                Err(e) => {
                    met = true;
                    other.get_or_insert(e);
                }
                Ok(_) => met = true,
            }
            drew |= d.drew;
            if !d.drew {
                break;
            }
        }
        l.status = Status::Unknown;
        let tested = "keep the function `tested`; its tests show what the proof could not";
        let contracts: Vec<&(String, String)> = (calls.iter())
            .filter(|(g, _)| o.assumes.contains(&Assumption::Contract { function: g.clone() }))
            .collect();
        let opaque: Vec<&(String, String)> = (calls.iter())
            .filter(|(g, _)| o.assumes.contains(&Assumption::Opaque { call: g.clone() }))
            .collect();
        let base = "counterexample did not replay";
        // H102: the values the model chose at a loop's head, which a run may never reach.
        // An O6's own loop: its heads and next state only.
        let own = match o.kind {
            Kind::InvariantKept { r#loop, .. } => (prove::loops(self.m(), f).into_iter())
                .find(|x| x.number == Some(r#loop))
                .map(|x| x.span),
            _ => None,
        };
        let shown_state = |next: bool| -> Vec<String> {
            (run.state.iter())
                .filter_map(|(n, v)| match n {
                    Name::Head { local, at } if !next && own.is_none_or(|s| s == *at) => Some(format!("{local} = {v}")),
                    Name::Next { local, at } if next && own.is_none_or(|s| s == *at) => Some(format!("{local} = {v}")),
                    _ => None,
                })
                .collect()
        };
        // H102: a model that needs a loop head no run may reach.
        let looped = match run.state.first() {
            Some((Name::Head { at, .. }, _)) => {
                let invariants = prove::loops(self.m(), f)
                    .iter()
                    .any(|x| x.span == *at && x.number.is_some());
                let (line, col) = lang::line_col(&self.src[(at.file as usize).min(self.src.len() - 1)].1, at.start);
                let after = match o.kind {
                    Kind::Ensures(_) => "after",
                    _ if o.span.start >= at.end => "after",
                    _ => "in",
                };
                let heads: Vec<String> = (run.state.iter())
                    .filter_map(|(n, v)| match n {
                        Name::Head { local, at: a } if a == at => Some(format!("`{local} = {v}`")),
                        _ => None,
                    })
                    .collect();
                let whose = match invariants {
                    true => "which its invariants allow",
                    false => "which the loop, with no invariant, allows",
                };
                let hint = match invariants {
                    true => "strengthen the invariant or add one",
                    false => "add an `#[invariant]` stating what the loop keeps",
                };
                Some((
                    format!(
                        "{base}: it needs {} {after} the loop at {line}:{col}, {whose}",
                        heads.join(", ")
                    ),
                    hint.to_string(),
                ))
            }
            _ => None,
        };
        if let Some((msg, vs)) = stopped.filter(|_| looped.is_none() || matches!(o.kind, Kind::InvariantKept { .. })) {
            let vs: Vec<String> = vs.iter().map(|(p, v)| format!("{p} = {v}")).collect();
            l.reason = Some(format!(
                "counterexample did not replay: the replay stopped at a limit ({msg}) on {}",
                vs.join(", ")
            ));
            l.hint = Some(tested.into());
            return;
        }
        if matches!(o.kind, Kind::InvariantKept { .. }) {
            if self.kept_by_draws(f, o, l) {
                return;
            }
            let mut from = shown_state(false);
            from.extend(model.iter().map(|(p, v)| format!("{p} = {v}")));
            let next = shown_state(true);
            l.reason = Some(format!(
                "is not preserved from a state the loop may never reach: from {} one iteration ends at {}",
                from.join(", "),
                next.join(", ")
            ));
            l.hint = Some("strengthen the invariant or add one, so it rules out that state".into());
            return;
        }
        if !opaque.is_empty() && (!met || contracts.is_empty()) {
            // The model chose what an opaque clause call returns; the real call may not.
            let (text, names) = needs(&opaque);
            l.reason = Some(format!("{base}: it needs {text}, which the proof cannot rule out"));
            l.hint = Some(format!(
                "the proof knows nothing of `{}`'s result: give `{}` an `ensures` stating what the clause needs, or keep the function `tested`",
                names[0], names[0]
            ));
        } else if !met {
            l.reason = Some(format!(
                "{base}: no value drawn for the parts the solver leaves open met the `requires` ({TRIES} tries)"
            ));
            l.hint = Some(tested.into());
        } else if !contracts.is_empty() {
            let (text, names) = needs(&contracts);
            let whose = if names.len() == 1 {
                "its contract allows"
            } else {
                "their contracts allow"
            };
            l.reason = Some(format!("{base}: it needs {text}, which {whose}"));
            let names: Vec<String> = names.iter().map(|g| format!("`{g}`'s")).collect();
            l.hint = Some(format!("strengthen {} `ensures`", names.join(" and ")));
        } else if let (Some((reason, hint)), None) = (&looped, &other) {
            l.reason = Some(reason.clone());
            l.hint = Some(hint.clone());
        } else if !o.builtins.is_empty() && other.is_none() {
            // The model chose what a built-in returns; the real one may not (H95).
            let names: Vec<String> = o.builtins.iter().map(|b| format!("`{b}`")).collect();
            l.reason = Some(format!(
                "{base}: it needs a result of {} the proof does not know (a built-in is known only as a function of its values)",
                names.join(", ")
            ));
            l.hint = Some(format!(
                "state what the proof needs of {} in a tested helper's `ensures`, or keep the function `tested`",
                names.join(", ")
            ));
        } else if let Some(e) = other {
            let at = loc(self.src, e.stopped_at.map_or(e.span, |s| *s));
            let msg = e.msg.strip_prefix(CLAUSE_STOPPED).unwrap_or(&e.msg);
            let msg = msg.lines().next().unwrap_or("");
            l.reason = Some(format!(
                "{base}: on its values the run stopped elsewhere first ({msg} at {at})"
            ));
            l.hint = Some(tested.into());
        } else if drew {
            l.reason = Some(format!("{base}: the values drawn for the parts the model leaves open (a `Map`, a `Float`, a part no query reads) never matched it ({TRIES} tries)"));
            l.hint = Some(tested.into());
        } else {
            l.reason = Some(format!("{base}: on its values the run returned without breaking it"));
            l.hint = Some(tested.into());
        }
    }

    /// H100: the first of `TRIES` drawn inputs on which `f`, called with contracts on (each
    /// call's `requires` and `ensures` evaluated, as under `kio test`, and, H101, each call's made
    /// inside a clause, whose contracts the vacuity query states), returns normally: its draw,
    /// 1-based, and the values. A draw failing `f`'s `requires`, or on which any call stops or
    /// breaks a clause, is skipped. Draws are the replay's (`SEED`), so the witness is the same
    /// every run.
    fn witness(&self, f: FuncId) -> Option<(u64, Vec<(String, String)>)> {
        let func = &self.m().funcs[f.0 as usize];
        let params: Vec<(String, Ty)> = (func.locals[..func.params as usize].iter())
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let mut entry = self.m().clone();
        entry.main = f;
        for i in 0..TRIES {
            let mut rng = Rng::for_case(SEED, i);
            let size = size_of_case(i as usize);
            let args: Vec<Value> = params
                .iter()
                .map(|(_, t)| generate(self.m(), t, &mut rng, size))
                .collect();
            case_entry(&mut entry, &args);
            let main = entry.main.0 as usize;
            entry.funcs[main].name = format!("{}#witness", func.name);
            let r = run_module(&entry, &mut NoCaps(0, true));
            entry.funcs.pop();
            entry.main = f;
            if r.is_ok() {
                let values = (params.iter().zip(&args))
                    .map(|((n, _), v)| (n.clone(), debug_literal(self.m(), v)))
                    .collect();
                return Some((i + 1, values));
            }
            // Nothing drawn: every run is this one.
            if params.is_empty() {
                break;
            }
        }
        None
    }

    /// `l` refuted by the run of `f` on `args`, which stopped with `e`, the violation or stop `o`
    /// is about; `values` as the line shows them.
    fn refute(
        &self,
        f: FuncId,
        o: &Obligation,
        args: &[Value],
        values: Vec<(String, String)>,
        e: &RunErr,
        l: &mut Line,
    ) {
        let func = &self.m().funcs[f.0 as usize];
        let deep = matches!(o.kind, Kind::ClauseCallRequires { .. });
        l.status = Status::Refuted;
        l.values = values;
        l.replay = Some((args.to_vec(), deep));
        if matches!(o.kind, Kind::Ensures(_)) {
            l.result = (e.msg.lines()).find_map(|x| x.strip_prefix("  result = ").map(String::from));
        }
        // H102: where the invariant broke, as the run's violation says.
        let vs: Vec<String> = l.values.iter().map(|(p, v)| format!("{p} = {v}")).collect();
        let at = match vs.is_empty() {
            true => String::new(),
            false => format!("at {}", vs.join(", ")),
        };
        match o.kind {
            Kind::InvariantEntry { .. } if at.is_empty() => l.reason = Some("does not hold on entry".into()),
            Kind::InvariantEntry { .. } => l.reason = Some(format!("does not hold on entry: {at}")),
            Kind::InvariantKept { .. } => {
                let k = (e.msg.lines().next().unwrap_or(""))
                    .rsplit_once(", after iteration ")
                    .map_or("", |(_, k)| k);
                let at = if at.is_empty() { at } else { format!("{at} ") };
                l.reason = Some(format!("is not preserved: {at}it fails after iteration {k}"));
            }
            _ => {}
        }
        l.hint = Some(refuted_hint(self.m(), f, o, self.src));
        match self.callable.contains(&func.name) {
            // `kio test` checks no call's contract inside a clause: a test would pass.
            _ if deep => l.no_test = Some(CLAUSE_CALL_NO_TEST.into()),
            true => l.test = Some(test_text(self.m(), f, o, args, self.src)),
            false => l.no_test = Some(self.no_test(&func.name)),
        }
    }

    /// H102: an O6 the model's values do not break, run on the replay's draws (every parameter
    /// drawn): a draw that breaks the invariant after an iteration is a real run that refutes it.
    fn kept_by_draws(&self, f: FuncId, o: &Obligation, l: &mut Line) -> bool {
        let func = &self.m().funcs[f.0 as usize];
        let params: Vec<(String, Ty)> = (func.locals[..func.params as usize].iter())
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let mut entry = self.m().clone();
        entry.main = f;
        for i in 0..TRIES {
            let mut rng = Rng::for_case(SEED, i);
            let size = size_of_case(i as usize);
            let args: Vec<Value> = (params.iter())
                .map(|(_, t)| generate(self.m(), t, &mut rng, size))
                .collect();
            case_entry(&mut entry, &args);
            let main = entry.main.0 as usize;
            entry.funcs[main].name = format!("{}#replay", func.name);
            let r = run_module(&entry, &mut NoCaps(0, false));
            entry.funcs.pop();
            entry.main = f;
            if let Err(e) = r {
                if self.shows(f, o, &e) {
                    let values = (params.iter().zip(&args))
                        .map(|((n, _), v)| (n.clone(), debug_literal(self.m(), v)))
                        .collect();
                    self.refute(f, o, &args, values, &e, l);
                    return true;
                }
            }
            if params.is_empty() {
                break;
            }
        }
        false
    }

    /// Whether the run's error `e` is the violation or stop `o` is about.
    fn shows(&self, f: FuncId, o: &Obligation, e: &RunErr) -> bool {
        let func = &self.m().funcs[f.0 as usize];
        let c = func.contract.as_ref().expect("a contracted function");
        let violated = |name: &str, kind: &str, cl: &lang::ir::Clause| {
            let h = lang::eval::violation_header(name, kind, &cl.text);
            e.span == cl.span && (e.msg == h || e.msg.starts_with(&format!("{h}\n")))
        };
        match &o.kind {
            Kind::Ensures(i) => violated(&func.name, "ensures", &c.ensures[*i as usize]),
            Kind::CallRequires { callee, index } => {
                let Some(g) = self.m().funcs.iter().find(|g| g.name == *callee) else {
                    return false;
                };
                let Some(k) = &g.contract else { return false };
                violated(&g.name, "requires", &k.requires[*index as usize]) && e.call_site == Some(o.span)
            }
            Kind::NoStop => o.stop.shows(&e.msg) && e.span == o.at,
            // Under `NoCaps`' clause-call checks: the clause stopped at the callee's `requires`,
            // broken at this call.
            Kind::ClauseCallRequires {
                callee,
                index,
                requires,
                clause,
            } => {
                let Some(k) = (self.m().funcs.iter().find(|g| g.name == *callee)).and_then(|g| g.contract.as_ref())
                else {
                    return false;
                };
                let cl = &k.requires[*index as usize];
                let own = if *requires { &c.requires } else { &c.ensures };
                let h = lang::eval::violation_header(callee, "requires", &cl.text);
                let msg = e.msg.strip_prefix(CLAUSE_STOPPED);
                e.span == own[*clause as usize].span
                    && e.stopped_at.as_deref() == Some(&cl.span)
                    && e.call_site == Some(o.span)
                    && msg.is_some_and(|m| m == h || m.starts_with(&format!("{h}\n")))
            }
            Kind::ClauseStop { requires, index } => {
                let cl = if *requires { &c.requires } else { &c.ensures };
                e.span == cl[*index as usize].span
                    && e.stopped_at.as_deref() == Some(&o.at)
                    && (e.msg.strip_prefix(CLAUSE_STOPPED)).is_some_and(|m| o.stop.shows(m))
            }
            // H102: L58's violation names where it broke, `, on entry` or `, after iteration K`.
            Kind::InvariantEntry { r#loop, index } | Kind::InvariantKept { r#loop, index } => {
                let (text, span) = self.invariant(f, *r#loop, *index);
                let h = lang::eval::violation_header(&func.name, "invariant", &text);
                let first = e.msg.lines().next().unwrap_or("");
                let when = match o.kind {
                    Kind::InvariantEntry { .. } => first == format!("{h}, on entry"),
                    _ => (first.strip_prefix(&format!("{h}, after iteration ")))
                        .is_some_and(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())),
                };
                e.span == span && when
            }
            Kind::InvariantStop { r#loop, index } => {
                let (_, span) = self.invariant(f, *r#loop, *index);
                e.span == span
                    && e.stopped_at.as_deref() == Some(&o.at)
                    && (e.msg.strip_prefix(CLAUSE_STOPPED)).is_some_and(|m| o.stop.shows(m))
            }
            Kind::Vacuity => false,
        }
    }

    /// Why a test in the root cannot call `g`.
    fn no_test(&self, g: &str) -> String {
        let root = self.src.first().map_or("the root", |(n, _)| n.as_str());
        let m = g.rsplit_once("::").map_or("", |(m, _)| m);
        let why = match self.src.first() {
            Some((_, t)) if !declares(t, m) => format!("{root} does not declare `mod {m};`"),
            _ => format!("`{g}` is not `pub`"),
        };
        format!("{why}, so a test in {root} cannot call it; `kio test` on a file holding one shows it")
    }

    /// Whether `e` is `f`'s own `requires` false: the drawn values did not meet it.
    fn own_requires(&self, f: FuncId, e: &RunErr) -> bool {
        let func = &self.m().funcs[f.0 as usize];
        let Some(c) = &func.contract else { return false };
        e.msg.starts_with(CONTRACT_VIOLATED) && c.requires.iter().any(|cl| cl.span == e.span)
    }
}

/// `\`g\` to return v and ..` for each callee once, and the callees.
fn needs<'x>(xs: &[&'x (String, String)]) -> (String, Vec<&'x str>) {
    let mut seen: Vec<&str> = Vec::new();
    let mut parts = Vec::new();
    for (g, v) in xs {
        if !seen.contains(&g.as_str()) {
            seen.push(g);
            parts.push(format!("`{g}` to return {v}"));
        }
    }
    (parts.join(" and "), seen)
}

/// Whether source `text` declares `mod m;`.
fn declares(text: &str, m: &str) -> bool {
    (lang::parse::parse_all(text, 0).items.iter()).any(|i| matches!(i, lang::ast::Item::Mod(n, _) if n == m))
}

/// The vacuity query's `rlimit`; in a debug build `KIO_TEST_VACUITY_RLIMIT` when set, so a test
/// makes it `unknown` (H100).
fn vacuity_rlimit(rlimit: u64) -> u64 {
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("KIO_TEST_VACUITY_RLIMIT")
        .ok()
        .and_then(|n| n.parse().ok())
    {
        return n;
    }
    rlimit
}

/// Why a refuted clause call's `requires` has no pasted test (H101).
const CLAUSE_CALL_NO_TEST: &str = "`kio test` does not check the contract of a call inside a clause, so a test with these values would pass; fix the clause or widen the callee's `requires`";

/// What `Answer::Unknown` says when the wall cap stopped the solver.
const WALL_CAP: &str = "wall cap";

/// An `unknown`'s reason as shown: the wall cap as the time it took.
fn because(why: &str) -> String {
    match why {
        WALL_CAP => format!("the solver took over {} s", prove::WALL.as_secs()),
        _ => why.to_string(),
    }
}

/// Program text on one line, ASCII, as review's clause rows show it: no newline or control
/// character reaches the terminal.
pub fn shown(t: &str) -> String {
    (t.split_whitespace().collect::<Vec<_>>().join(" ").chars())
        .map(|c| match c {
            '\\' => "\\\\".to_string(),
            ' '..='~' => c.to_string(),
            c => format!("\\u{{{:02x}}}", c as u32),
        })
        .collect()
}

fn hex(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// `file:line:col` of `span`'s start.
pub fn loc(src: &[(String, String)], span: Span) -> String {
    let (name, text) = &src[(span.file as usize).min(src.len() - 1)];
    let (line, col) = lang::line_col(text, span.start);
    format!("{name}:{line}:{col}")
}

/// The fix for an `unknown` the solver's limit gave; `query`, the one it ran.
fn limit_hint(why: &str, query: &str) -> String {
    if why == WALL_CAP && (query.contains("seq.len") || query.contains("str.len")) {
        // z3 4.15.3's sequence solver does not count building a long sequence against `rlimit`
        // (open_questions 997).
        "z3 searched for a counterexample holding a long `List`, `Str` or `Bytes`, work its `rlimit` does not count: bound the length in a `requires` (`xs.len() <= 1000`), or keep the function `tested`".into()
    } else if why == WALL_CAP {
        "the solver hung far past its `rlimit`'s usual time: a fault of the machine or the solver, not of the proof; run it again".into()
    } else if why.starts_with("rlimit") || why == prove::OUT_OF_MEMORY {
        "the solver gave up within its limit: split the function, simplify the clause, or keep it `tested`".into()
    } else {
        "keep the function `tested`; its tests show what the proof could not".into()
    }
}

fn refuted_hint(m: &Module, f: FuncId, o: &Obligation, src: &[(String, String)]) -> String {
    let name = &m.funcs[f.0 as usize].name;
    match &o.kind {
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::Index => {
            "add a `requires` that the index is at least 0 and below `len()`, or check it before indexing".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::Slice => {
            "add a `requires` that `0 <= a <= b <= len()` for `slice(a, b)`, or check it before slicing".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::Boundary => {
            "slice a `Str` only where a character starts (an offset from `find`, or the length of a prefix `starts_with` matched), or slice its `to_bytes()`".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if matches!(o.stop, Stop::Unwrap | Stop::Expect) => {
            "use `match`, `?` or `unwrap_or`, or add a `requires` that the value is the variant unwrapped".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::Separator => {
            "split on a separator that is never `\"\"` (to split into characters, use `chars()`), or check it before splitting".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::IsoRange => format!(
            "add a `requires` that the time is within years 0000 to 9999 (`{} <= ms && ms <= {}`), or check it first",
            lang::conv::ISO_MIN_MS,
            lang::conv::ISO_MAX_MS
        ),
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } if o.stop == Stop::Divisor => {
            "add a `requires` that the divisor is not 0, or check it before dividing".into()
        }
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } => {
            let (_, text) = &src[(o.span.file as usize).min(src.len() - 1)];
            let op = text.get(o.span.start..o.span.end).unwrap_or("");
            let checked = match op.trim_start().chars().next() {
                Some('+') => "checked_add",
                Some('-') => "checked_sub",
                Some('*') => "checked_mul",
                Some('/' | '%') => {
                    return "only `MIN / -1` and `MIN % -1` overflow: add a `requires` that the divisor is not -1 or the dividend is not `MIN`".into();
                }
                _ => "",
            };
            match checked {
                "" => "add a `requires` bounding the operands".into(),
                c => format!("add a `requires` bounding the operands, or use `{c}`"),
            }
        }
        Kind::Ensures(_) => format!("`{name}` breaks this `ensures` on these values: fix the body, or the clause"),
        Kind::InvariantEntry { .. } => {
            "the invariant must hold before the loop's first test: fix it, or the values the loop starts from".into()
        }
        Kind::InvariantKept { .. } => "an iteration breaks the invariant: fix the invariant, or the body".into(),
        Kind::CallRequires { callee, .. } | Kind::ClauseCallRequires { callee, .. } => {
            format!("establish `{callee}`'s `requires` before the call, or add it to `{name}`'s `requires`")
        }
        Kind::Vacuity => String::new(),
    }
}

/// Several obligations at one operator (an unrolled closure's element, an unfolded helper called
/// twice) would paste tests of one name: each such test is named for its obligation's place among
/// them, `_0` first (open_questions 1021).
fn distinct_tests(lines: &mut [Line]) {
    for i in 0..lines.len() {
        let same = |l: &Line| (l.kind, &l.what, l.span) == (lines[i].kind, &lines[i].what, lines[i].span);
        if lines.iter().filter(|l| same(l)).count() < 2 {
            continue;
        }
        let k = lines[..i].iter().filter(|l| same(l)).count();
        if let Some(t) = &lines[i].test {
            let name = t.split("fn ").nth(1).and_then(|r| r.split('(').next()).unwrap_or("");
            let renamed = t.replacen(&format!("fn {name}("), &format!("fn {name}_{k}("), 1);
            lines[i].test = Some(renamed);
        }
    }
}

/// The `#[test]` that shows the counterexample under `kio test`.
fn test_text(m: &Module, f: FuncId, o: &Obligation, args: &[Value], src: &[(String, String)]) -> String {
    let name = &m.funcs[f.0 as usize].name;
    let what = match &o.kind {
        Kind::Ensures(i) => format!("ensures_{}", i + 1),
        Kind::CallRequires { callee, index } | Kind::ClauseCallRequires { callee, index, .. } => {
            format!(
                "requires_{}_of_{}_{}",
                index + 1,
                callee.replace("::", "_"),
                place(src, o.span)
            )
        }
        Kind::InvariantEntry { r#loop, index } => format!("invariant_{}_{}_on_entry", r#loop, index + 1),
        Kind::InvariantKept { r#loop, index } => format!("invariant_{}_{}_preserved", r#loop, index + 1),
        Kind::NoStop | Kind::ClauseStop { .. } | Kind::InvariantStop { .. } => {
            let stop = match o.stop {
                Stop::Overflow => "overflow",
                Stop::Index => "index",
                Stop::Slice => "slice",
                Stop::Boundary => "boundary",
                Stop::Unwrap => "unwrap",
                Stop::Expect => "expect",
                Stop::Separator => "split",
                Stop::IsoRange => "iso_utc",
                Stop::Divisor => "divisor",
            };
            format!("{stop}_{}", place(src, o.span))
        }
        Kind::Vacuity => String::new(),
    };
    let args: Vec<String> = args.iter().map(|v| debug_literal(m, v)).collect();
    format!(
        "#[test]\nfn {}_refuted_{what}() {{\n    {name}({});\n}}",
        name.replace("::", "_"),
        args.join(", ")
    )
}

/// `line_L_col_C` of `span`'s start: one name per operator or call.
fn place(src: &[(String, String)], span: Span) -> String {
    let (_, text) = &src[(span.file as usize).min(src.len() - 1)];
    let (line, col) = lang::line_col(text, span.start);
    format!("line_{line}_col_{col}")
}

/// The value at `path` (`q.backoff_ms`) of the arguments, as a literal.
fn at(m: &Module, params: &[(String, Ty)], args: &[Value], path: &str) -> Option<String> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let i = params.iter().position(|(n, _)| n == first)?;
    let mut v = &args[i];
    for p in parts {
        let Value::Struct(s, vs) = v else { return None };
        let j = m.structs[s.0 as usize].fields.iter().position(|(f, _)| f == p)?;
        v = &vs[j];
    }
    Some(debug_literal(m, v))
}

/// Draws for what the model leaves open: a part the query does not name, an opaque value.
struct Draw {
    rng: Rng,
    size: usize,
    /// Each opaque value the model names (`T0!val!0`), drawn once per replay.
    opaque: HashMap<String, Value>,
    drew: bool,
    /// The type of a model value no kio value can be (a `Str` that is not UTF-8), when one was met.
    alien: Option<&'static str>,
}

impl Draw {
    fn any(&mut self, m: &Module, t: &Ty) -> Value {
        self.drew = true;
        generate(m, t, &mut self.rng, self.size)
    }
}

/// Parameter `path` of type `t`: the model's value when it names one, a struct field by field,
/// else drawn.
fn build(m: &Module, t: &Ty, path: &str, model: &[(String, String)], d: &mut Draw) -> Value {
    if let Some((_, text)) = model.iter().find(|(p, _)| p == path) {
        let mut s = text.as_str();
        if let Some(v) = parse(m, t, &mut s, d) {
            if s.trim().is_empty() {
                return v;
            }
        }
        return d.any(m, t);
    }
    if let Ty::Struct(s) = t {
        let fields = m.structs[s.0 as usize].fields.clone();
        let vs = (fields.iter())
            .map(|(f, ft)| build(m, ft, &format!("{path}.{f}"), model, d))
            .collect();
        return Value::Struct(*s, vs);
    }
    d.any(m, t)
}

/// A model value in kio's spelling (prove's `value`) of type `t`, from the front of `s`.
fn parse(m: &Module, t: &Ty, s: &mut &str, d: &mut Draw) -> Option<Value> {
    *s = s.trim_start();
    let eat = |s: &mut &str, w: &str| -> bool {
        let t = s.trim_start();
        match t.strip_prefix(w) {
            Some(r) => {
                *s = r;
                true
            }
            None => false,
        }
    };
    match t {
        Ty::Int => {
            let n = s.find(|c: char| !(c.is_ascii_digit() || c == '-')).unwrap_or(s.len());
            let v = s[..n].parse::<i64>().ok()?;
            *s = &s[n..];
            Some(Value::Int(v))
        }
        Ty::Bool if eat(s, "true") => Some(Value::Bool(true)),
        Ty::Bool if eat(s, "false") => Some(Value::Bool(false)),
        Ty::Bool => None,
        Ty::Unit => eat(s, "()").then_some(Value::Unit),
        Ty::Option(x) => {
            if eat(s, "None") {
                return Some(Value::Enum(EnumRef::Option, 0, vec![]));
            }
            eat(s, "Some(").then_some(())?;
            let v = parse(m, x, s, d)?;
            eat(s, ")").then_some(Value::Enum(EnumRef::Option, 1, vec![v]))
        }
        Ty::Result(a, b) => {
            let (i, x) = if eat(s, "Ok(") {
                (0, a)
            } else if eat(s, "Err(") {
                (1, b)
            } else {
                return None;
            };
            let v = parse(m, x, s, d)?;
            eat(s, ")").then_some(Value::Enum(EnumRef::Result, i, vec![v]))
        }
        Ty::Enum(e) if *e != m.json() => {
            let en = &m.enums[e.0 as usize];
            // The longest variant name first, so `A::Ab` is not read as `A::A`.
            let mut order: Vec<usize> = (0..en.variants.len()).collect();
            order.sort_by_key(|&i| std::cmp::Reverse(en.variants[i].0.len()));
            for i in order {
                let (v, tys) = &en.variants[i];
                let name = format!("{}::{v}", en.name);
                let Some(rest) = s.strip_prefix(name.as_str()) else {
                    continue;
                };
                if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                *s = rest;
                let mut payload = Vec::new();
                if !tys.is_empty() {
                    eat(s, "(").then_some(())?;
                    for (k, ty) in tys.iter().enumerate() {
                        if k > 0 {
                            eat(s, ",").then_some(())?;
                        }
                        payload.push(parse(m, ty, s, d)?);
                    }
                    eat(s, ")").then_some(())?;
                }
                return Some(Value::Enum(EnumRef::User(*e), i, payload));
            }
            None
        }
        Ty::Struct(st) => {
            let sd = &m.structs[st.0 as usize];
            eat(s, &sd.name).then_some(())?;
            eat(s, "{").then_some(())?;
            let mut vs = Vec::new();
            for (k, (f, ty)) in sd.fields.iter().enumerate() {
                if k > 0 {
                    eat(s, ",").then_some(())?;
                }
                eat(s, f).then_some(())?;
                eat(s, ":").then_some(())?;
                vs.push(parse(m, ty, s, d)?);
            }
            eat(s, "}").then_some(Value::Struct(*st, vs))
        }
        // prove's `"..."`: each character a byte (H94); past 255, or not UTF-8 for a `Str`, no
        // kio value.
        Ty::Str | Ty::Bytes if s.starts_with('"') => {
            let (codes, n) = quoted(s)?;
            *s = &s[n..];
            let bytes: Option<Vec<u8>> = codes.iter().map(|&c| u8::try_from(c).ok()).collect();
            let ty = if *t == Ty::Str { "Str" } else { "Bytes" };
            let Some(bytes) = bytes else {
                d.alien = Some(ty);
                return None;
            };
            if *t == Ty::Bytes {
                return Some(Value::Bytes(std::rc::Rc::new(bytes)));
            }
            match String::from_utf8(bytes) {
                Ok(text) => Some(Value::Str(text.into())),
                Err(_) => {
                    d.alien = Some(ty);
                    None
                }
            }
        }
        Ty::List(x) if s.starts_with('[') => {
            *s = &s[1..];
            let mut vs = Vec::new();
            if eat(s, "]") {
                return Some(Value::List(vs.into()));
            }
            loop {
                vs.push(parse(m, x, s, d)?);
                if eat(s, "]") {
                    return Some(Value::List(vs.into()));
                }
                eat(s, ",").then_some(())?;
            }
        }
        // An opaque sort's value (`T0!val!0`): one draw per distinct value.
        _ => {
            let mut depth = 0i32;
            let mut n = s.len();
            for (i, c) in s.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' | '}' | ',' if depth == 0 => {
                        n = i;
                        break;
                    }
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            let key = s[..n].trim().to_string();
            *s = &s[n..];
            if let Some(v) = d.opaque.get(&key) {
                return Some(v.clone());
            }
            let v = d.any(m, t);
            d.opaque.insert(key, v.clone());
            Some(v)
        }
    }
}

/// The codes of prove's quoted string at the front of `s` (`\u{..}` escapes, other characters as
/// themselves), and its length in `s`.
fn quoted(s: &str) -> Option<(Vec<u32>, usize)> {
    let mut out = Vec::new();
    let mut it = s.char_indices().skip(1);
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, i + 1)),
            '\\' => {
                let rest = s[i + 1..].strip_prefix("u{")?;
                let end = rest.find('}')?;
                out.push(u32::from_str_radix(&rest[..end], 16).ok()?);
                // `u{`, the digits and `}`.
                for _ in 0..end + 3 {
                    it.next();
                }
            }
            c => out.push(c as u32),
        }
    }
    None
}

/// A replay grants nothing (a contracted function is pure) and stops after `STEPS`.
/// A replay's or witness's capabilities: none; its steps so far; whether it checks the contracts
/// of calls made inside clauses (H101).
struct NoCaps(u64, bool);

impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, cap: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err(format!("a replay grants no capability ({cap})"))
    }

    fn tick(&mut self) -> Result<(), String> {
        self.0 += 1;
        match self.0 > STEPS {
            true => Err("the replay ran past its step limit".into()),
            false => Ok(()),
        }
    }

    fn clause_calls(&self) -> bool {
        self.1
    }
}

/// Each line's assumptions, as the human output names them.
fn assumed(l: &Line) -> Vec<String> {
    (l.assumes.iter())
        .map(|a| match (a.kind, a.status, a.weakest()) {
            ("contract", Some(s), None) => format!("`{}`'s contract ({})", a.name, s.word()),
            ("contract", Some(s), Some((g, w))) => format!(
                "`{}`'s contract ({}; rests on `{g}`'s contract: {})",
                a.name,
                s.word(),
                w.word()
            ),
            _ => uncontracted(a),
        })
        .collect()
}

/// An opaque call's or an unfolded body's assumption as shown: `` `g(..)` returns (opaque: a
/// `for` loop at f.kio:3:5) ``, `` `g`'s body (unfolded) ``.
pub fn uncontracted(a: &Assumed) -> String {
    match (a.kind, &a.why) {
        ("unfold", _) => format!("`{}`'s body (unfolded)", a.name),
        ("invariant", w) => format!(
            "invariant {} {} ({})",
            a.name,
            w.as_deref().unwrap_or(""),
            match a.status {
                Some(Status::Proved) => "proved",
                _ => "not established",
            }
        ),
        (_, Some(w)) => format!("`{}(..)` returns (opaque: {w})", a.name),
        _ => format!("`{}(..)` returns", a.name),
    }
}

/// `z3 4.15.3, rlimit N`, or with the count of the second attempt that answered `z3 4.15.3,
/// rlimit N (simplify)`.
pub fn solver_note(solver: &Solver, l: &Line) -> String {
    match (l.strategy, l.simplify_rlimit, l.rlimit) {
        (Some("simplify"), Some(n), _) => format!("z3 {}, rlimit {n} (simplify)", solver.version),
        (_, _, Some(n)) => format!("z3 {}, rlimit {n}", solver.version),
        _ => format!("z3 {}", solver.version),
    }
}

/// `lines` as `kio check --prove` prints them under their function's line: per obligation its
/// status, what it shows and where; under a status other than `proved` the source line with a
/// caret, the reason, the values and the test to paste, the hint; then its assumptions, on a line
/// of their own so no status line names another status.
pub fn human(src: &[(String, String)], solver: &Solver, lines: &[Line]) -> Vec<String> {
    const IND: &str = "                ";
    let mut out = Vec::new();
    if let Some(Some(Vacuity::Run { values, .. })) = lines.iter().map(|l| &l.vacuity).find(|v| v.is_some()) {
        let at = match values.is_empty() {
            true => String::new(),
            false => {
                let vs: Vec<String> = values.iter().map(|(p, v)| format!("{p} = {v}")).collect();
                format!(" at {}", vs.join(", "))
            }
        };
        out.push(format!("  assumptions hold together: witnessed by a run{at}"));
    }
    for l in lines {
        let mut head = format!("  {:<13} {} at {}", l.status.word(), l.what, loc(src, l.span));
        match l.status {
            Status::Proved => {
                head.push_str(&format!("  {}", solver_note(solver, l)));
            }
            Status::Refuted | Status::Unknown | Status::Contradictory => {
                if let Some(r) = &l.reason {
                    head.push_str(&format!(": {r}"));
                }
            }
        }
        out.push(head);
        if l.status != Status::Proved && l.status != Status::Contradictory {
            out.extend(snippet(src, l.span).into_iter().map(|s| format!("{IND}{s}")));
        }
        if !l.values.is_empty() {
            let vs: Vec<String> = l.values.iter().map(|(p, v)| format!("{p} = {v}")).collect();
            out.push(format!("{IND}values: {}", vs.join(", ")));
        }
        if let Some(h) = &l.hint {
            out.push(format!("{IND}hint: {h}"));
        }
        if let Some(t) = &l.test {
            out.push(format!("{IND}test (paste it; `kio test` fails on it):"));
            out.extend(t.lines().map(|x| format!("{IND}  {x}")));
        }
        if let Some(w) = &l.no_test {
            out.push(format!("{IND}no test: {w}"));
        }
        let a = assumed(l);
        if !a.is_empty() {
            out.push(format!("{IND}assumes {}", a.join(", ")));
        }
    }
    out
}

/// H102 (open_questions 1069): under a function with loops, one line saying termination is not
/// proved: each `proved` holds whenever the function returns.
pub fn termination(src: &[(String, String)], f: &str, loops: &[LoopRow]) -> Vec<String> {
    if loops.is_empty() {
        return Vec::new();
    }
    let at: Vec<String> = (loops.iter())
        .map(|l| {
            let (line, col) = lang::line_col(&src[(l.span.file as usize).min(src.len() - 1)].1, l.span.start);
            format!("{line}:{col}")
        })
        .collect();
    let (what, them) = match at.len() {
        1 => (format!("the loop at {} is", at[0]), "it"),
        _ => (format!("loops at {} are", at.join(", ")), "them"),
    };
    let name = f.rsplit("::").next().unwrap_or(f);
    vec![format!(
        "  {what} not proved to end (fuel bounds {them}): each `proved` holds whenever `{name}` returns"
    )]
}

/// A function's loops in `--json` (H102): `[{span, invariants, proved}]`, `proved` null for a
/// loop with no invariant.
pub fn loops_json(src: &[(String, String)], loops: &[LoopRow]) -> serde_json::Value {
    use serde_json::json;
    (loops.iter())
        .map(|l| {
            let (name, text) = &src[(l.span.file as usize).min(src.len() - 1)];
            let (line, col) = lang::line_col(text, l.span.start);
            json!({"span": {"file": name, "line": line, "col": col}, "invariants": l.invariants, "proved": l.proved})
        })
        .collect()
}

/// The source line `span` starts on, numbered, and a caret under the span (its first line).
fn snippet(src: &[(String, String)], span: Span) -> Vec<String> {
    let (_, text) = &src[(span.file as usize).min(src.len() - 1)];
    let (line, col) = lang::line_col(text, span.start);
    let start = text[..span.start.min(text.len())].rfind('\n').map_or(0, |i| i + 1);
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let shown = &text[start..end];
    let n = line.to_string();
    let pad = " ".repeat(n.len());
    let width = text[span.start.min(end)..span.end.clamp(span.start, end)]
        .chars()
        .count()
        .max(1);
    vec![
        format!("{pad} |"),
        format!("{n} | {}", shown.replace('\t', " ")),
        format!("{pad} | {}{}", " ".repeat(col - 1), "^".repeat(width)),
    ]
}

/// A counterexample's values as a list `[{name, value}]` in the order the line shows them, the
/// parameters' (RV3): `values`' object keeps no order.
pub fn values_ordered(l: &Line) -> serde_json::Value {
    let vs: Vec<_> = (l.values.iter())
        .map(|(p, v)| serde_json::json!({"name": p, "value": v}))
        .collect();
    serde_json::json!(vs)
}

/// `lines` in `kio check --json`'s `proofs.functions[].obligations[]` (contracts.md 3.5's
/// `proof` object, with what it shows and where).
pub fn json(src: &[(String, String)], solver: &Solver, lines: &[Line]) -> Vec<serde_json::Value> {
    use serde_json::json;
    (lines.iter())
        .map(|l| {
            let (name, text) = &src[(l.span.file as usize).min(src.len() - 1)];
            let (line, col) = lang::line_col(text, l.span.start);
            let assumes: Vec<_> = (l.assumes.iter())
                .map(|a| {
                    let rests: Vec<_> = (a.rests.iter())
                        .map(|(g, s)| json!({"name": g, "status": s.word()}))
                        .collect();
                    json!({"kind": a.kind, "name": a.name, "status": a.status.map(Status::word), "rests_on": rests, "why": a.why})
                })
                .collect();
            let values: serde_json::Map<String, serde_json::Value> =
                (l.values.iter()).map(|(p, v)| (p.clone(), json!(v))).collect();
            let mut o = json!({
                "kind": l.kind,
                "what": l.what,
                "clause": l.clause,
                "callee": l.callee,
                "status": l.status.word(),
                "reason": l.reason,
                "span": {"file": name, "line": line, "col": col},
                "hint": l.hint,
                "assumes": assumes,
                "obligation": l.hash,
                "solver": format!("z3 {}", solver.version),
                "rlimit": l.rlimit,
                "strategy": l.strategy,
                "simplify_rlimit": l.simplify_rlimit,
                "values": if l.status == Status::Refuted { json!(values) } else { serde_json::Value::Null },
                "values_ordered": if l.status == Status::Refuted { values_ordered(l) } else { serde_json::Value::Null },
                "test": l.test,
                "no_test": l.no_test,
                "vacuity": match &l.vacuity {
                    None => serde_json::Value::Null,
                    Some(Vacuity::Solver) => json!({"by": "solver", "values": null, "draw": null}),
                    Some(Vacuity::Run { draw, values }) => {
                        let vs: serde_json::Map<String, serde_json::Value> =
                            values.iter().map(|(p, v)| (p.clone(), json!(v))).collect();
                        json!({"by": "run", "values": vs, "draw": draw})
                    }
                },
            });
            if let Some((lp, k)) = l.invariant {
                o["loop"] = json!(lp);
                o["index"] = json!(k);
            }
            o
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_by_the_second_attempt_names_it_and_its_count() {
        let solver = prove::unpinned(std::path::Path::new("z3"));
        let mut l = Line::new("ensures", "ensures 1".into(), Span::default(), Status::Proved);
        (l.rlimit, l.strategy) = (Some(2_000), Some("plain"));
        assert_eq!(
            solver_note(&solver, &l),
            format!("z3 {}, rlimit 2000", prove::version())
        );
        (l.rlimit, l.strategy, l.simplify_rlimit) = (Some(5_000_001), Some("simplify"), Some(259_395));
        assert_eq!(
            solver_note(&solver, &l),
            format!("z3 {}, rlimit 259395 (simplify)", prove::version())
        );
    }

    fn read(t: &Ty, text: &str) -> (Option<Value>, Option<&'static str>) {
        let p = lang::check_files_for_tests(&[("main", "fn main() {}")], &lang::CapTable::v0()).unwrap();
        let m = lang::lower::lower_entry(&p, &lang::CapTable::v0(), "main");
        let mut d = Draw {
            rng: Rng::for_case(SEED, 0),
            size: 1,
            opaque: HashMap::new(),
            drew: false,
            alien: None,
        };
        let mut s = text;
        (parse(&m, t, &mut s, &mut d), d.alien)
    }

    #[test]
    fn a_wall_on_a_query_with_sequences_says_so() {
        let seq = limit_hint(
            WALL_CAP,
            "(declare-const v0 (Seq Int))\n(define-fun v1 () Int (seq.len v0))",
        );
        assert!(
            seq.starts_with("z3 searched for a counterexample holding a long `List`"),
            "{seq}"
        );
        let plain = limit_hint(WALL_CAP, "(declare-const v0 Int)");
        assert!(plain.contains("a fault of the machine"), "{plain}");
    }

    #[test]
    fn a_model_string_is_a_value_only_when_kio_can_hold_it() {
        let str = |s: &str| Some(Value::Str(s.into()));
        assert_eq!(read(&Ty::Str, "\"\\u{c3}\\u{a9}a\""), (str("éa"), None));
        assert_eq!(read(&Ty::Str, "\"\""), (str(""), None));
        // A lone continuation byte is no UTF-8; a character past 255 is no byte.
        assert_eq!(read(&Ty::Str, "\"\\u{80}\""), (None, Some("Str")));
        assert_eq!(read(&Ty::Str, "\"\\u{e9}\""), (None, Some("Str")));
        assert_eq!(
            read(&Ty::Bytes, "\"\\u{80}\""),
            (Some(Value::Bytes(vec![0x80].into())), None)
        );
        assert_eq!(read(&Ty::Bytes, "\"\\u{100}\""), (None, Some("Bytes")));
        let list = Ty::List(Box::new(Ty::Str));
        let want = Value::List(vec![Value::Str("a".into()), Value::Str("\"".into())].into());
        assert_eq!(read(&list, "[\"a\", \"\\u{22}\"]"), (Some(want), None));
        assert_eq!(read(&list, "[\"\\u{ff}\"]"), (None, Some("Str")));
    }
}
