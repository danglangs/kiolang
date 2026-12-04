//! `kio check --prove` (H81, contracts.md 3.3): every obligation of each contracted function of
//! the root file, from prove/'s queries and the pinned solver, as `proved`, `refuted`,
//! `contradictory` or `unknown`. `proved` only on `unsat` with the function's assumptions
//! consistent; `refuted` only when the model, replayed as a call in the interpreter with
//! contracts on, shows that violation or stop; otherwise `unknown`, with its reason and the fix.

use lang::eval::{run_module, Caps, RunErr, Value, CLAUSE_STOPPED, CONTRACT_VIOLATED};
use lang::ir::{EnumRef, FuncId, Module, Ty};
use lang::prop::{case_entry, debug_literal, generate, size_of_case, Rng};
use lang::Span;
use prove::{Answer, Assumption, Kind, Obligation, Solver, Source};
use std::collections::HashMap;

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
    pub span: Span,
    pub status: Status,
    pub reason: Option<String>,
    pub hint: Option<String>,
    /// `(contract|opaque, function, its own status)`.
    pub assumes: Vec<(&'static str, String, Option<Status>)>,
    pub hash: Option<String>,
    pub rlimit: Option<u64>,
    pub values: Vec<(String, String)>,
    pub test: Option<String>,
}

impl Line {
    fn new(kind: &'static str, what: String, span: Span, status: Status) -> Line {
        Line {
            kind,
            what,
            clause: None,
            text: None,
            callee: None,
            span,
            status,
            reason: None,
            hint: None,
            assumes: Vec::new(),
            hash: None,
            rlimit: None,
            values: Vec::new(),
            test: None,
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
    /// The generic contracted functions, refused whole.
    generic: Vec<(String, Span)>,
    solver: &'a Solver,
    src: &'a [(String, String)],
    done: HashMap<String, Vec<Line>>,
}

/// Every contracted function, by key, with its first clause's span, in key order.
pub fn contracted(p: &lang::Program) -> Vec<(String, Span)> {
    let mut out: Vec<(String, Span)> = Vec::new();
    for c in lang::contract_clauses(p) {
        if !out.iter().any(|(f, _)| *f == c.function) {
            out.push((c.function, c.span));
        }
    }
    out
}

/// The root's contracted functions, by key, in source order.
pub fn roots(p: &lang::Program) -> Vec<(String, Span)> {
    let mut out: Vec<(String, Span)> = (contracted(p).into_iter())
        .filter(|(f, s)| s.file == 0 && !f.contains("::"))
        .collect();
    out.sort_by_key(|(_, s)| s.start);
    out
}

impl<'a> Prover<'a> {
    /// `None` when there is no contracted function.
    pub fn new(p: &lang::Program, solver: &'a Solver, src: &'a [(String, String)]) -> Option<Prover<'a>> {
        let (generic, plain): (Vec<_>, Vec<_>) = contracted(p).into_iter().partition(|(f, _)| p.generic(f));
        // Every non-generic function is lowered whichever is the entry.
        let entry = plain.first().map_or("", |(f, _)| f.as_str());
        let lowered = (!plain.is_empty()).then(|| lang::lower::lower_entry(p, &lang::CapTable::v0(), entry));
        Some(Prover {
            lowered,
            generic,
            solver,
            src,
            done: HashMap::new(),
        })
    }

    fn m(&self) -> &Module {
        self.lowered.as_ref().expect("a non-generic function was lowered")
    }

    /// Every line of function `name`, proved once.
    pub fn function(&mut self, name: &str) -> Vec<Line> {
        if let Some(l) = self.done.get(name) {
            return l.clone();
        }
        let generic = self.generic.iter().find(|(f, _)| f == name).map(|(_, s)| *s);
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

    fn prove(&mut self, f: FuncId) -> Vec<Line> {
        let os = match prove::obligations(self.m(), f) {
            Ok(os) => os,
            Err(refusals) => {
                return (refusals.into_iter())
                    .map(|r| {
                        let what = match r.why.starts_with("calls ") {
                            true => "a body call",
                            false => "not in fragment",
                        };
                        let mut l = Line::new("fragment", what.into(), r.span, Status::Unknown);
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
        let mut contradictory = false;
        for o in os.iter().filter(|o| o.kind == Kind::Vacuity) {
            let r = prove::run(self.solver, o, rlimit);
            match r.answer {
                Answer::Sat(_) => {}
                Answer::Unsat => {
                    contradictory = true;
                    let mut l = Line::new("assumptions", "the assumptions".into(), o.span, Status::Contradictory);
                    l.reason = Some(self.contradiction(&r.core));
                    l.hint = Some("a contradiction proves anything: fix the clause".into());
                    l.hash = Some(hex(&o.hash));
                    l.rlimit = r.rlimit;
                    l.assumes = self.assumes(o);
                    out.push(l);
                }
                Answer::Unknown(why) => consistent = Err(why),
            }
        }
        for o in os.iter().filter(|o| o.kind != Kind::Vacuity) {
            let mut l = self.line(f, o);
            l.hash = Some(hex(&o.hash));
            l.assumes = self.assumes(o);
            if contradictory {
                l.status = Status::Contradictory;
                l.reason = Some("its assumptions contradict (above)".into());
                out.push(l);
                continue;
            }
            let r = prove::run(self.solver, o, rlimit);
            l.rlimit = r.rlimit;
            match r.answer {
                Answer::Unsat => match &consistent {
                    Ok(()) => l.status = Status::Proved,
                    Err(why) => {
                        l.status = Status::Unknown;
                        l.reason = Some(format!(
                            "the solver could not tell whether its assumptions hold together: {why}"
                        ));
                        l.hint = Some(limit_hint(why));
                    }
                },
                Answer::Unknown(why) => {
                    l.status = Status::Unknown;
                    l.hint = Some(limit_hint(&why));
                    l.reason = Some(why);
                }
                Answer::Sat(model) => self.replay(f, o, &model, &r.calls, &mut l),
            }
            out.push(l);
        }
        out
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
                    format!("ensures {} `{}`", i + 1, c.ensures[*i as usize].text),
                    Some(i + 1),
                    None,
                )
            }
            Kind::CallRequires { callee, index } => {
                let g = self.m().funcs.iter().find(|g| g.name == *callee);
                text = (g.and_then(|g| g.contract.as_ref())).map(|k| k.requires[*index as usize].text.clone());
                let shown = text.as_ref().map_or(String::new(), |t| format!(" `{t}`"));
                (
                    "call_requires",
                    format!("call to `{callee}`: requires {}{shown}", index + 1),
                    Some(index + 1),
                    Some(callee.clone()),
                )
            }
            Kind::NoStop => ("no_overflow", "no overflow".to_string(), None, None),
            Kind::ClauseStop { requires, index } => {
                let k = if *requires { "requires" } else { "ensures" };
                (
                    "clause_overflow",
                    format!("no overflow in {k} {}", index + 1),
                    Some(index + 1),
                    None,
                )
            }
            Kind::Vacuity => unreachable!("answered apart"),
        };
        let mut l = Line::new(kind, what, o.span, Status::Unknown);
        (l.clause, l.callee, l.text) = (clause, callee, text);
        l
    }

    fn assumes(&mut self, o: &Obligation) -> Vec<(&'static str, String, Option<Status>)> {
        (o.assumes.iter())
            .map(|a| match a {
                Assumption::Contract { function } => {
                    let s = summary(&self.function(function));
                    ("contract", function.clone(), Some(s))
                }
                Assumption::Opaque { call } => ("opaque", call.clone(), None),
            })
            .collect()
    }

    /// Which clauses an unsat core names: `requires 1 and requires 3 contradict`.
    fn contradiction(&self, core: &[Source]) -> String {
        let parts: Vec<String> = (core.iter())
            .map(|s| match s {
                Source::Requires(i) => format!("requires {}", i + 1),
                Source::Contract { callee, span } => format!("`{callee}`'s contract at {}", loc(self.src, *span)),
            })
            .collect();
        match parts.as_slice() {
            [] => "the `requires` and the contracts it assumes contradict".into(),
            [one] => format!("{one} can never hold"),
            [init @ .., last] => format!("{} and {last} contradict", init.join(", ")),
        }
    }

    /// `l` from a `sat` answer: `refuted` when a call with the model's values, run in the
    /// interpreter with contracts on, shows the violation or stop `o` is about; else `unknown`.
    fn replay(&self, f: FuncId, o: &Obligation, model: &[(String, String)], calls: &[(String, String)], l: &mut Line) {
        let func = &self.m().funcs[f.0 as usize];
        let params: Vec<(String, Ty)> = (func.locals[..func.params as usize].iter())
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let mut entry = self.m().clone();
        entry.main = f;
        let mut met = false;
        for i in 0..TRIES {
            let mut d = Draw {
                rng: Rng::for_case(SEED, i),
                size: size_of_case(i as usize),
                opaque: HashMap::new(),
                drew: false,
            };
            let args: Vec<Value> = (params.iter())
                .map(|(n, t)| build(self.m(), t, n, model, &mut d))
                .collect();
            case_entry(&mut entry, &args);
            // Not `<f>::case`: the entry is no property, so a `requires` false in `f`'s body is a
            // violation, never a discarded case.
            let main = entry.main.0 as usize;
            entry.funcs[main].name = format!("{}#replay", func.name);
            let r = run_module(&entry, &mut NoCaps(0));
            entry.funcs.pop();
            entry.main = f;
            match r {
                Err(e) if self.shows(f, o, &e) => {
                    l.status = Status::Refuted;
                    l.values = (model.iter())
                        .map(|(p, v)| (p.clone(), at(self.m(), &params, &args, p).unwrap_or_else(|| v.clone())))
                        .collect();
                    l.hint = Some(refuted_hint(self.m(), f, o, self.src));
                    l.test = Some(test_text(self.m(), f, o, &args, self.src));
                    return;
                }
                Err(e) if self.own_requires(f, &e) => {}
                _ => met = true,
            }
            if !d.drew {
                break;
            }
        }
        l.status = Status::Unknown;
        let contracts: Vec<&(String, String)> = (calls.iter())
            .filter(|(g, _)| o.assumes.contains(&Assumption::Contract { function: g.clone() }))
            .collect();
        let opaque: Vec<&(String, String)> = (calls.iter())
            .filter(|(g, _)| o.assumes.contains(&Assumption::Opaque { call: g.clone() }))
            .collect();
        let base = "counterexample did not replay";
        let tested = "keep the function `tested`; its tests show what the proof could not";
        if !opaque.is_empty() && (!met || contracts.is_empty()) {
            // The model chose what an opaque clause call returns; the real call may not.
            let (text, names) = needs(&opaque);
            l.reason = Some(format!("{base}: it needs {text}, which the proof cannot rule out"));
            l.hint = Some(format!(
                "the proof knows nothing of `{}`'s result: state what the clause needs in a loop-free helper, or keep the function `tested`",
                names[0]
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
        } else {
            l.reason = Some(format!("{base}: the values drawn for the parts the solver leaves open (`Str`, `List`, `Bytes`) never matched its model ({TRIES} tries)"));
            l.hint = Some(tested.into());
        }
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
                violated(&g.name, "requires", &k.requires[*index as usize])
                    && e.call_site.is_some_and(|s| within(o.span, s) || within(s, o.span))
            }
            Kind::NoStop => e.msg == "Int overflow" && (within(o.span, e.span) || within(e.span, o.span)),
            Kind::ClauseStop { requires, index } => {
                let cl = if *requires { &c.requires } else { &c.ensures };
                e.span == cl[*index as usize].span && e.msg == format!("{CLAUSE_STOPPED}Int overflow")
            }
            Kind::Vacuity => false,
        }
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

/// Whether `inner` lies within `outer`.
fn within(inner: Span, outer: Span) -> bool {
    inner.file == outer.file && outer.start <= inner.start && inner.end <= outer.end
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

fn limit_hint(why: &str) -> String {
    if why.starts_with("rlimit") || why == "wall cap" {
        "the solver gave up within its limit: split the function, simplify the clause, or keep it `tested`".into()
    } else {
        "keep the function `tested`; its tests show what the proof could not".into()
    }
}

fn refuted_hint(m: &Module, f: FuncId, o: &Obligation, src: &[(String, String)]) -> String {
    let name = &m.funcs[f.0 as usize].name;
    match &o.kind {
        Kind::NoStop | Kind::ClauseStop { .. } => {
            let (_, text) = &src[(o.span.file as usize).min(src.len() - 1)];
            let op = text.get(o.span.start..o.span.end).unwrap_or("");
            let checked = match op.trim_start().chars().next() {
                Some('+') => "checked_add",
                Some('-') => "checked_sub",
                Some('*') => "checked_mul",
                _ => "",
            };
            match checked {
                "" => "add a `requires` bounding the operands".into(),
                c => format!("add a `requires` bounding the operands, or use `{c}`"),
            }
        }
        Kind::Ensures(_) => format!("`{name}` breaks this `ensures` on these values: fix the body, or the clause"),
        Kind::CallRequires { callee, .. } => {
            format!("establish `{callee}`'s `requires` before the call, or add it to `{name}`'s `requires`")
        }
        Kind::Vacuity => String::new(),
    }
}

/// The `#[test]` that shows the counterexample under `kio test`.
fn test_text(m: &Module, f: FuncId, o: &Obligation, args: &[Value], src: &[(String, String)]) -> String {
    let name = &m.funcs[f.0 as usize].name;
    let what = match &o.kind {
        Kind::Ensures(i) => format!("ensures_{}", i + 1),
        Kind::CallRequires { callee, index } => format!("requires_{}_of_{}", index + 1, callee.replace("::", "_")),
        Kind::NoStop | Kind::ClauseStop { .. } => {
            let (_, text) = &src[(o.span.file as usize).min(src.len() - 1)];
            format!("overflow_line_{}", lang::line_col(text, o.span.start).0)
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

/// A replay grants nothing (a contracted function is pure) and stops after `STEPS`.
struct NoCaps(u64);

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
}

/// Each line's assumptions, as the human output names them.
fn assumed(l: &Line) -> Vec<String> {
    (l.assumes.iter())
        .map(|(kind, name, status)| match (*kind, status) {
            ("contract", Some(s)) => format!("`{name}`'s contract ({})", s.word()),
            _ => format!("`{name}(..)` returns"),
        })
        .collect()
}

/// `lines` as `kio check --prove` prints them under their function's line: per obligation its
/// status, what it shows and where; under a status other than `proved` the source line with a
/// caret, the reason, the values and the test to paste, the hint; then its assumptions, on a line
/// of their own so no status line names another status.
pub fn human(src: &[(String, String)], solver: &Solver, lines: &[Line]) -> Vec<String> {
    const IND: &str = "                ";
    let mut out = Vec::new();
    for l in lines {
        let mut head = format!("  {:<13} {} at {}", l.status.word(), l.what, loc(src, l.span));
        match l.status {
            Status::Proved => {
                head.push_str(&format!("  z3 {}", solver.version));
                if let Some(n) = l.rlimit {
                    head.push_str(&format!(", rlimit {n}"));
                }
            }
            Status::Refuted => {}
            Status::Unknown | Status::Contradictory => {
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
        let a = assumed(l);
        if !a.is_empty() {
            out.push(format!("{IND}assumes {}", a.join(", ")));
        }
    }
    out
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

/// `lines` in `kio check --json`'s `proofs.functions[].obligations[]` (contracts.md 3.5's
/// `proof` object, with what it shows and where).
pub fn json(src: &[(String, String)], solver: &Solver, lines: &[Line]) -> Vec<serde_json::Value> {
    use serde_json::json;
    (lines.iter())
        .map(|l| {
            let (name, text) = &src[(l.span.file as usize).min(src.len() - 1)];
            let (line, col) = lang::line_col(text, l.span.start);
            let assumes: Vec<_> = (l.assumes.iter())
                .map(|(k, n, s)| json!({"kind": k, "name": n, "status": s.map(Status::word)}))
                .collect();
            let values: serde_json::Map<String, serde_json::Value> =
                (l.values.iter()).map(|(p, v)| (p.clone(), json!(v))).collect();
            json!({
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
                "values": if l.status == Status::Refuted { json!(values) } else { serde_json::Value::Null },
                "test": l.test,
            })
        })
        .collect()
}
