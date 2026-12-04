//! Obligations (contracts.md 3.2, H79): for one function in the fragment, each thing a proof must
//! show, as an SMT-LIB 2 query `assumptions and path and not goal`, `unsat` when it holds.
//!
//! The function is executed symbolically, without forking: each value is a term, each branch
//! runs under its path condition and the branches join with `ite`. `Int` is the mathematical
//! integers; each `+ - * -x abs` adds an obligation that its result is in i64's range. In the
//! body, once passed, it is also a fact, guarded by its path (kio stops on overflow, so a value
//! the body computed is in range). A clause is read over the mathematical integers and its
//! operators' ranges are never facts: `kio run` does not evaluate clauses unless `--contracts`,
//! so nothing stops at them. Names are generated: `@v3` while encoding, renamed `v0 v1 ..` (`T`
//! sorts, `c` constructors, `s` selectors, `f` functions) in the order each query first uses them.
//!
//! A call in the body (stage 4, H82) to a contracted function is an uninterpreted function of its
//! arguments, the same term a clause call denotes: an O1 per callee `requires` at the call, and
//! the fact that the callee's `requires` imply its `ensures` of it. Only the callee's clauses are
//! read, so its body never reaches a query. A body call to an uncontracted function (H93) runs its
//! body at the call, in body mode (its operators O2s of the caller, then facts), or is an opaque
//! function assumed to return; unfolded bodies are named in the obligation's identity.
//!
//! `List<T>` is `(Seq T)`; `Str` and `Bytes` are SMT strings whose characters are bytes (H94), a
//! literal its UTF-8 bytes as `str.from_code` codes, so no program text reaches a query. A query
//! ranges over every SMT string, a superset of kio's values, and each operation encoded means on
//! byte strings exactly what kio's does; every way one stops (an index or slice out of bounds, a
//! `Str` slice off a character boundary) is an O2 or O4 at its span, a fact only after it.
//!
//! `map`, `filter`, `all` and `any` with a closure (H97) are unrolled over a list whose elements
//! the encoder built, each element's closure inlined where the interpreter runs it; over any other
//! list the closure's body is read once under a quantifier.

use crate::{show, walk, Helpers, Refusal, Scope, BUDGET, QUANT, SPENT};
use lang::digest::sha256;
use lang::ir::{
    BinOp, Block, Builtin, Clause, Expr, ExprKind, FuncId, LocalId, Module, Pat, Place, PlaceStep, Stmt, StmtKind, Ty,
    UnOp,
};
use lang::Span;
use std::collections::{HashMap, HashSet};

/// What an obligation shows. Clause indexes are 0-based, into `Contract::requires` or `ensures`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// O1 (stage 4, H82): `callee`'s `requires` number `index` at a call.
    CallRequires { callee: String, index: u32 },
    /// O2: an operator in the body does not stop (`Obligation::stop` says how it would).
    NoStop,
    /// O3: `ensures` number `index` holds whenever the function returns.
    Ensures(u32),
    /// O4: an operator in a clause, or in a helper the clause unfolds (the span is then in the
    /// helper), does not stop.
    ClauseStop { requires: bool, index: u32 },
    /// An O4 (H101): `callee`'s `requires` number `index` at a call in the function's clause
    /// (`requires` or not, number `clause`), or in what that clause unfolds.
    ClauseCallRequires {
        callee: String,
        index: u32,
        requires: bool,
        clause: u32,
    },
    /// O5 (H102): invariant `index` (0-based) of loop `loop` (1-based, `L` of `L.K`) holds when the
    /// loop is entered.
    InvariantEntry { r#loop: u32, index: u32 },
    /// O6 (H102): it holds again at the head after one iteration, from any head state where the
    /// loop's invariants and its condition hold: at the body's end and at each `continue`.
    InvariantKept { r#loop: u32, index: u32 },
    /// An operator in the invariant, or in a helper it unfolds, does not stop, at entry or at a
    /// back edge (`Obligation::stop` says how it would).
    InvariantStop { r#loop: u32, index: u32 },
    /// The function's assumptions (`requires`, callees' contracts, opaque results, background
    /// facts) are satisfiable: here `sat` is the good answer. On `unsat` every other obligation of
    /// the function is `vacuous`, never `proved`; the query names each clause's assertion, so an
    /// unsat core (`Obligation::blame`) says which ones contradict.
    Vacuity,
}

/// How the operator of an O2 or O4 would stop a run: the interpreter's error there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// `Int overflow`.
    Overflow,
    /// `index I out of bounds for length N` (`List` or `Bytes` indexing).
    Index,
    /// `slice A..B out of bounds for length N`.
    Slice,
    /// `slice A..B is not on a character boundary` (`Str`).
    Boundary,
    /// `called `unwrap` on `None`` (or on an `Err` value; `unwrap_err` on an `Ok` value).
    Unwrap,
    /// `expect`'s own message, at the call.
    Expect,
    /// `split` with an empty separator.
    Separator,
    /// `iso_utc` of a time outside years 0000 to 9999.
    IsoRange,
    /// `division by zero` (`/` or `%`).
    Divisor,
}

impl Stop {
    /// Whether a run's error message `msg` is this stop.
    pub fn shows(self, msg: &str) -> bool {
        let bounds = msg.contains(" out of bounds for length ");
        match self {
            Stop::Overflow => msg == "Int overflow",
            Stop::Index => msg.starts_with("index ") && bounds,
            Stop::Slice => msg.starts_with("slice ") && bounds,
            Stop::Boundary => msg.starts_with("slice ") && msg.ends_with(" is not on a character boundary"),
            Stop::Unwrap => {
                msg.starts_with("called `unwrap` on ") || msg.starts_with("called `unwrap_err` on an `Ok` value")
            }
            // The program's own text: the span (the call's) tells it apart.
            Stop::Expect => true,
            Stop::Separator => msg.starts_with("`split` needs a non-empty separator"),
            Stop::IsoRange => msg.starts_with("iso_utc of ") && msg.ends_with(": outside years 0000 to 9999"),
            Stop::Divisor => msg == "division by zero",
        }
    }

    /// What the obligation shows, as a report line names it.
    pub fn what(self) -> &'static str {
        match self {
            Stop::Overflow => "no overflow",
            Stop::Index => "index in bounds",
            Stop::Slice => "slice in bounds",
            Stop::Boundary => "slice on character boundaries",
            Stop::Unwrap | Stop::Expect => "unwrap succeeds",
            Stop::Separator => "split separator not empty",
            Stop::IsoRange => "iso_utc in range",
            Stop::Divisor => "divisor not zero",
        }
    }
}

/// What a proof of an obligation takes on trust, beside `requires` and `Int`'s stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assumption {
    /// A callee meets its contract (stage 4, H82).
    Contract { function: String },
    /// An opaque call returns: `call` is the callee.
    Opaque { call: String },
    /// The proof read this function's body, unfolded at a call: not trusted, but an edit of the
    /// body changes the obligation (its identity holds the body's hash).
    Unfold { function: String },
    /// Invariant `index` (0-based) of `function`'s loop `loop` (1-based) holds at every head of
    /// it (H102): proved only when that loop's O5, O6 and invariant stops are (open_questions
    /// 1067), which the caller decides.
    Invariant {
        function: String,
        r#loop: u32,
        index: u32,
        text: String,
    },
}

/// What a `Vacuity` query's named assertion `n<k>` states: `Obligation::blame[k]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The function's `requires` number `index`.
    Requires(u32),
    /// `callee`'s `requires` imply its `ensures`, at the call at `span`.
    Contract { callee: String, span: Span },
    /// The function's `requires` number `index` passes `stop` (an index, slice, unwrap, `split`
    /// or `iso_utc` stop) on its path: a `requires` that stops on every input admits none
    /// (open_questions 999).
    Stops(u32, Stop),
    /// Invariant `index` (0-based) of loop `loop` holds at its head (H102), the attribute at `span`.
    Invariant { r#loop: u32, index: u32, span: Span },
}

/// What a generated name in a query stands for, so a model reads in the program's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name {
    /// A parameter of the function.
    Param(String),
    /// A struct's constructor: the struct and its fields, in order.
    Struct { name: String, fields: Vec<String> },
    /// Any other constructor: `Some`, `Ok`, `Shape::Rect`, `()`.
    Variant(String),
    /// The result of a call to the named function: a value the model chooses, within the
    /// callee's contract (or anything, for an opaque call), which a replay cannot force.
    Call(String),
    /// A local's value at a head of the loop at `at` (H102): any value its invariants allow.
    Head { local: String, at: Span },
    /// That local's value when one iteration from that head ends (an O6's next state).
    Next { local: String, at: Span },
}

#[derive(Debug, Clone)]
pub struct Obligation {
    pub function: String,
    pub kind: Kind,
    /// For `NoStop` and `ClauseStop`, how the run would stop; `Overflow` for the other kinds.
    pub stop: Stop,
    pub span: Span,
    /// Where a run reports this obligation's stop or violation: an operator's whole expression
    /// (the interpreter points there, L56), else `span`.
    pub at: Span,
    pub assumes: Vec<Assumption>,
    /// Why each `Opaque` callee in `assumes` is opaque: the first refusal that kept it so.
    pub why: Vec<(String, Refusal)>,
    /// For a `Vacuity` query, what each named assertion states; empty for the others.
    pub blame: Vec<Source>,
    /// The built-ins the query applies (H95), by method name, in first-use order: a model's
    /// result for one need not be the built-in's, so a counterexample may not replay.
    pub builtins: Vec<String>,
    pub query: String,
    /// The query of its facts alone, without its path and goal (empty for `Vacuity`): `sat` when
    /// what it assumes holds together, whatever the function's other facts.
    pub facts: String,
    /// The parameters, constructors and call results among the query's names, in first-use order.
    pub names: Vec<(String, Name)>,
    /// sha256 of `"kio-vc 5\n"`, one line per assumption naming the function it trusts and its
    /// signature, or the function unfolded and its body's hash (`identity`), an empty line, and
    /// `query`: the obligation's identity.
    pub hash: [u8; 32],
}

const HEADER: &str = "(set-logic ALL)\n";
const MIN: &str = "(- 9223372036854775808)";
const MAX: &str = "9223372036854775807";
/// 2^60: every `Str`, `Bytes` and `List` a run holds is shorter (open_questions 997).
const LEN: &str = "1152921504606846976";

/// Every obligation of `f`: its `Vacuity` query (when it assumes a `requires` or a callee's
/// contract), then in evaluation order each `requires`' O4s, the body's O1s and O2s, then per
/// `ensures` its O4s and its O3. `Err` is `fragment`'s refusals when one is in the body or a
/// `requires`; else beside the obligations the refusals in `ensures` clauses, whose O3 and O4s are
/// not built (no `ensures` assumes another).
#[allow(clippy::type_complexity)]
pub fn obligations(m: &Module, f: FuncId) -> Result<(Vec<Obligation>, Vec<Refusal>), Vec<Refusal>> {
    let (h, refused) = walk(m, f);
    if refused.iter().any(|r| !matches!(r.scope, Scope::Ensures(_))) {
        return Err(refused);
    }
    let func = &m.funcs[f.0 as usize];
    let mut e = Enc::new(m, h);
    e.loops = loops(m, f);
    let mut env = vec![None; func.locals.len()];
    for (p, slot) in env.iter_mut().enumerate().take(func.params as usize) {
        let v = e.declare(&func.locals[p].ty);
        e.meaning.insert(v.clone(), Name::Param(func.locals[p].name.clone()));
        *slot = Some(v);
    }
    let no = Vec::new();
    let (requires, ensures) = func.contract.as_ref().map_or((&no, &no), |c| (&c.requires, &c.ensures));
    for (i, cl) in requires.iter().enumerate() {
        e.group = Group::Requires(i as u32);
        let mut fr = Frame::new(f, env.clone(), Mode::Clause(true, i as u32), "true".into());
        let v = e.expr(&mut fr, &cl.cond).expect("a clause has a value");
        e.fact_from(v, None, Some(Source::Requires(i as u32)));
    }
    e.group = Group::Body;
    let mut fr = Frame::new(f, env.clone(), Mode::Body, "true".into());
    if let Some(v) = e.block(&mut fr, &func.body) {
        fr.rets.push((fr.pc.clone(), v));
    }
    if let Some(c) = func.contract.as_ref().filter(|c| !c.ensures.is_empty()) {
        let (returned, result) = e.merge(fr.rets, &func.ret);
        e.real.insert(result.clone());
        env[c.result.0 as usize] = Some(result);
        for (i, cl) in ensures.iter().enumerate() {
            if refused.iter().any(|r| r.scope == Scope::Ensures(i as u32)) {
                continue;
            }
            // H102: no path returns (a loop with no `break` or `return`): the clause holds of no
            // run, which proves nothing, so it is `unknown` with the reason (open_questions 1106).
            if returned == "false" {
                e.refused.push(Refusal {
                    span: cl.span,
                    why: crate::NEVER_RETURNS.0.to_string(),
                    hint: crate::NEVER_RETURNS.1.to_string(),
                    scope: Scope::Ensures(i as u32),
                    inner: None,
                });
                continue;
            }
            let group = Group::Ensures(i as u32);
            e.group = group;
            let mut fr = Frame::new(f, env.clone(), Mode::Clause(false, i as u32), returned.clone());
            let goal = e.expr(&mut fr, &cl.cond).expect("a clause has a value");
            e.pending.push(Pending {
                kind: Kind::Ensures(i as u32),
                stop: Stop::Overflow,
                span: cl.span,
                at: cl.span,
                group,
                point: e.seq,
                path: returned.clone(),
                goal,
            });
        }
    }
    // The encoder's refusals (H97): in the body or a `requires` the function's, in an `ensures` that
    // clause's alone, as `fragment`'s.
    let mut refused = refused;
    let late = std::mem::take(&mut e.refused);
    if late.iter().any(|r| !matches!(r.scope, Scope::Ensures(_))) {
        refused.extend(late);
        refused.sort_by_key(|r| (r.span.file, r.span.start, r.span.end));
        refused.dedup();
        return Err(refused);
    }
    for r in late {
        if let Scope::Ensures(i) = r.scope {
            e.pending.retain(|p| p.group != Group::Ensures(i));
        }
        if !refused.contains(&r) {
            refused.push(r);
        }
    }
    refused.sort_by_key(|r| (r.span.file, r.span.start, r.span.end));
    let vacuity = e.vacuity(&func.name, func.span);
    let os = (vacuity.into_iter())
        .chain(e.pending.iter().map(|p| e.query(&func.name, p)))
        .collect();
    Ok((os, refused))
}

/// Where a fact or obligation arises, which decides the facts an obligation assumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// True of the names it mentions wherever they exist: parameter ranges, `len >= 0`.
    Always,
    Requires(u32),
    Body,
    Ensures(u32),
    /// A clause call's contract (H101), in the `requires` (or not) number `.1`: a fact of that
    /// clause's own obligations after it, and of the `Vacuity` query, never of another's.
    Call(bool, u32),
    /// Only the `Vacuity` query reads it: a `requires`' index and slice stops passed.
    Stops,
}

/// Whether a fact from `fg` at `fseq` holds where an obligation from `og` at `point` is checked:
/// what ran before it. `ensures` are not assumed of each other; `requires` are, in order.
fn before((fg, fseq): (Group, u32), (og, point): (Group, u32)) -> bool {
    use Group::*;
    match (fg, og) {
        (Always, _) => true,
        (Requires(j), Requires(i)) => j < i || (j == i && fseq < point),
        (Requires(_), _) => true,
        (Body, Body) => fseq < point,
        (Body, Ensures(_)) => true,
        (Ensures(j), Ensures(i)) => j == i && fseq < point,
        (Call(true, j), Requires(i)) | (Call(false, j), Ensures(i)) => j == i && fseq < point,
        _ => false,
    }
}

struct Fact {
    group: Group,
    seq: u32,
    text: String,
    tag: Option<Assumption>,
    /// The clause it states, for a `Vacuity` query's blame.
    source: Option<Source>,
}

struct Pending {
    kind: Kind,
    stop: Stop,
    span: Span,
    at: Span,
    group: Group,
    point: u32,
    path: String,
    goal: String,
}

enum Decl {
    /// `(declare-sort T 0)`
    Sort,
    /// A datatype: its constructors' text, `((c0 (s0 Int)) (c1))`.
    Data(String),
    /// `(declare-fun ..)`, `(declare-const ..)` or `(define-fun ..)`, as text.
    Fun(String),
    Value(String),
}

struct Item {
    /// The names it declares: a sort, or a datatype's sort, constructors and selectors.
    names: Vec<String>,
    decl: Decl,
    tag: Option<Assumption>,
}

/// What is being evaluated; an unfolded helper's body takes the mode of the clause that calls it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Body,
    /// A clause: `requires` or not, its index.
    Clause(bool, u32),
    /// A callee's clause, stated of a body call's arguments: its arithmetic is the callee's own
    /// (its O4s), and the caller reads it over the mathematical integers. Also an invariant read
    /// at a loop's head (H102), where it is assumed, not checked.
    Callee,
    /// An invariant checked (H102): loop `L` (1-based), invariant `index` (0-based); its stops are
    /// `InvariantStop` obligations, never facts.
    Invariant(u32, u32),
}

struct Frame {
    f: FuncId,
    env: Vec<Option<String>>,
    mode: Mode,
    /// The path condition: `"false"` once every path has returned.
    pc: String,
    /// Each return so far: its path and value.
    rets: Vec<(String, String)>,
    /// Paths that left so far by `return`, `?`, `break` or `continue`: a join after one takes
    /// its branches' own paths.
    left: usize,
    /// The loops being encoded (H102), innermost last: each one's `break` and `continue` states.
    exits: Vec<Exits>,
}

/// A path and its locals.
type State = (String, Vec<Option<String>>);

/// The states a loop's body left by `break` and by `continue` (H102).
#[derive(Default)]
struct Exits {
    breaks: Vec<State>,
    conts: Vec<State>,
}

impl Frame {
    fn new(f: FuncId, env: Vec<Option<String>>, mode: Mode, pc: String) -> Frame {
        Frame {
            f,
            env,
            mode,
            pc,
            rets: Vec::new(),
            left: 0,
            exits: Vec::new(),
        }
    }

    fn dead(&self) -> bool {
        self.pc == "false"
    }
}

/// A constructor's name and its selectors' names.
type Ctor = (String, Vec<String>);

#[derive(PartialEq)]
enum FunKey {
    Call(FuncId),
    /// An allowlisted built-in (H95) at its receiver's and arguments' types.
    Builtin(Builtin, Vec<Ty>),
    /// `map` or `filter` (H97) over a list of unknown length, a function of the list and the other
    /// values its closure's body reads (their sorts, the list's first), one per body: its value at
    /// the bound element with its names and those values numbered in order (`canon`), so two
    /// closures that compute the same term are one function.
    Apply(Builtin, String, String),
}

/// A closure or function value (H95): a closure's lifted function and its captures' values at
/// its creation, or a program function. Held in a frame as a token `#k<n>`, never in a query.
#[derive(Clone)]
enum FnVal {
    Closure(FuncId, Vec<String>),
    Named(FuncId),
}

struct Enc<'a> {
    m: &'a Module,
    /// What the proof reads of each called function (`unfold`, `callees`, `inline`, ...).
    h: Helpers,
    /// Calls unfolded so far, against `BUDGET`.
    spent: u32,
    /// What each body call rests on, where it was made (its group and the sequence number it took):
    /// a contract, an opaque function's return, an unfolded body. Every obligation checked after it
    /// names it, whether or not the call's result reaches its query (a call may stop the run).
    events: Vec<(Group, u32, Assumption)>,
    /// Why each opaque function a query may call is opaque, the first reason met.
    why: Vec<(String, Refusal)>,
    items: Vec<Item>,
    /// Each defined term, to its name.
    defs: HashMap<(String, String), String>,
    /// Each defined name, to its term: a constructor test or selector of a constructor or `ite`
    /// term is folded by SMT's own identities (`fold`).
    terms: HashMap<String, String>,
    /// Each fold made, by its term.
    folds: HashMap<String, String>,
    sorts: Vec<(Ty, String)>,
    /// Each datatype's constructors and their selectors.
    ctors: Vec<(Ty, Vec<Ctor>)>,
    funs: Vec<(FunKey, String)>,
    /// Each built-in function's name, its line in the obligation's identity, its method name.
    builtins: Vec<(String, String, String)>,
    /// The closure and function values made so far, by token number.
    fnvals: Vec<FnVal>,
    /// Terms of values that exist wherever their names do (parameters, call results, `result`
    /// once returned, their parts): an `Int` part of one is in range, in a clause too.
    real: HashSet<String>,
    n: u32,
    seq: u32,
    group: Group,
    facts: Vec<Fact>,
    pending: Vec<Pending>,
    /// Generated names a model may show: parameters and constructors.
    meaning: HashMap<String, Name>,
    /// Forms only the encoder can refuse (H97: a closure under a quantifier that calls or stops).
    refused: Vec<Refusal>,
    /// Each program function called so far, by name, in order.
    called: Vec<String>,
    /// Each value name's sort: a defined or declared name, a quantifier's bound element.
    sort_of: HashMap<String, String>,
    /// The names bound inside a quantifier already built (its element, index and lets): never a
    /// value outside it.
    bound: HashSet<String>,
    /// Each contracted call's result term the body made on every path (H101): a clause call that is
    /// the same term reads nothing more, the body's O1s and contract fact already cover it.
    made: HashSet<String>,
    /// The proved function's loops (H102), by the loop statement's span.
    loops: Vec<Loop>,
    /// How many loops' bodies are being encoded.
    depth: u32,
}

impl<'a> Enc<'a> {
    fn new(m: &'a Module, h: Helpers) -> Self {
        Enc {
            m,
            h,
            spent: 0,
            events: Vec::new(),
            why: Vec::new(),
            items: Vec::new(),
            defs: HashMap::new(),
            terms: HashMap::new(),
            folds: HashMap::new(),
            sorts: Vec::new(),
            ctors: Vec::new(),
            funs: Vec::new(),
            builtins: Vec::new(),
            fnvals: Vec::new(),
            real: HashSet::new(),
            n: 0,
            seq: 0,
            group: Group::Always,
            facts: Vec::new(),
            pending: Vec::new(),
            meaning: HashMap::new(),
            refused: Vec::new(),
            called: Vec::new(),
            sort_of: HashMap::new(),
            bound: HashSet::new(),
            made: HashSet::new(),
            loops: Vec::new(),
            depth: 0,
        }
    }

    fn fresh(&mut self, class: char) -> String {
        self.n += 1;
        format!("@{class}{}", self.n)
    }

    fn fact(&mut self, text: String, tag: Option<Assumption>) {
        self.fact_from(text, tag, None);
    }

    fn fact_from(&mut self, text: String, tag: Option<Assumption>, source: Option<Source>) {
        self.push_fact(self.group, text, tag, source);
    }

    fn fact_in(&mut self, group: Group, text: String, tag: Option<Assumption>) {
        self.push_fact(group, text, tag, None);
    }

    fn push_fact(&mut self, group: Group, text: String, tag: Option<Assumption>, source: Option<Source>) {
        if text == "true" {
            return;
        }
        self.facts.push(Fact {
            group,
            seq: self.seq,
            text,
            tag,
            source,
        });
        self.seq += 1;
    }

    /// An obligation `goal` on path `path`, unless the same one is already pending (a helper
    /// unfolded twice with the same arguments in one clause).
    fn obligation(&mut self, (kind, stop): (Kind, Stop), (span, at): (Span, Span), path: String, goal: String) {
        let same = |p: &Pending| p.kind == kind && p.stop == stop && p.span == span && p.path == path && p.goal == goal;
        if self.pending.iter().any(same) {
            return;
        }
        self.pending.push(Pending {
            kind,
            stop,
            span,
            at,
            group: self.group,
            point: self.seq,
            path,
            goal,
        });
    }

    // ---- sorts

    fn sort(&mut self, t: &Ty) -> String {
        match t {
            Ty::Int => return "Int".into(),
            Ty::Bool => return "Bool".into(),
            Ty::Str | Ty::Bytes => return "String".into(),
            Ty::List(x) => return format!("(Seq {})", self.sort(x)),
            Ty::Never => unreachable!("refused by the fragment: no value has type `!`"),
            _ => {}
        }
        if let Some((_, s)) = self.sorts.iter().find(|(x, _)| x == t) {
            return s.clone();
        }
        let s = self.fresh('T');
        self.sorts.push((t.clone(), s.clone()));
        let Some(variants) = self.variants(t) else {
            self.items.push(Item {
                names: vec![s.clone()],
                decl: Decl::Sort,
                tag: None,
            });
            return s;
        };
        // Named before the fields' sorts, so a recursive type finds itself.
        let mut cs = Vec::new();
        for (i, v) in variants.iter().enumerate() {
            let c = self.fresh('c');
            self.meaning.insert(c.clone(), self.ctor_name(t, i));
            let sels = v.iter().map(|_| self.fresh('s')).collect();
            cs.push((c, sels));
        }
        self.ctors.push((t.clone(), cs.clone()));
        let mut body = String::new();
        let mut names = vec![s.clone()];
        for ((c, sels), tys) in cs.into_iter().zip(&variants) {
            body.push_str(&format!(" ({c}"));
            names.push(c);
            for (sel, ty) in sels.into_iter().zip(tys) {
                body.push_str(&format!(" ({sel} {})", self.sort(ty)));
                names.push(sel);
            }
            body.push(')');
        }
        self.items.push(Item {
            names,
            decl: Decl::Data(format!("({})", &body[1..])),
            tag: None,
        });
        s
    }

    /// A datatype's variants and their payload types; `None` for an opaque type.
    fn variants(&self, t: &Ty) -> Option<Vec<Vec<Ty>>> {
        Some(match t {
            Ty::Unit => vec![vec![]],
            Ty::Struct(s) => vec![self.m.structs[s.0 as usize]
                .fields
                .iter()
                .map(|(_, t)| t.clone())
                .collect()],
            Ty::Enum(e) => self.m.enums[e.0 as usize]
                .variants
                .iter()
                .map(|(_, xs)| xs.clone())
                .collect(),
            Ty::Option(x) => vec![vec![], vec![(**x).clone()]],
            Ty::Result(a, b) => vec![vec![(**a).clone()], vec![(**b).clone()]],
            _ => return None,
        })
    }

    /// What constructor `i` of datatype `t` is called in the program.
    fn ctor_name(&self, t: &Ty, i: usize) -> Name {
        Name::Variant(match t {
            Ty::Struct(s) => {
                let d = &self.m.structs[s.0 as usize];
                let fields = d.fields.iter().map(|(f, _)| f.clone()).collect();
                return Name::Struct {
                    name: d.name.clone(),
                    fields,
                };
            }
            Ty::Enum(e) => {
                let d = &self.m.enums[e.0 as usize];
                format!("{}::{}", d.name, d.variants[i].0)
            }
            Ty::Option(_) => ["None", "Some"][i].into(),
            Ty::Result(..) => ["Ok", "Err"][i].into(),
            _ => "()".into(),
        })
    }

    fn ctor(&mut self, t: &Ty, i: u32) -> String {
        self.sort(t);
        let (_, cs) = self.ctors.iter().find(|(x, _)| x == t).expect("a datatype");
        cs[i as usize].0.clone()
    }

    /// Selector `j` of variant `i` applied to `x`, and the field's type.
    fn sel(&mut self, t: &Ty, i: u32, j: usize, x: &str) -> (String, Ty) {
        self.sort(t);
        let (_, cs) = self.ctors.iter().find(|(x, _)| x == t).expect("a datatype");
        let (c, s) = (cs[i as usize].0.clone(), cs[i as usize].1[j].clone());
        let ty = self.variants(t).expect("a datatype")[i as usize][j].clone();
        let sort = self.sort(&ty);
        (self.fold(&format!("({s} {x})"), &sort, (&c, Some(j))), ty)
    }

    /// Whether `x`, a value of datatype `t`, is variant `i`.
    fn is(&mut self, t: &Ty, i: u32, x: &str) -> String {
        let c = self.ctor(t, i);
        self.fold(&format!("((_ is {c}) {x})"), "Bool", (&c, None))
    }

    /// `term`, a test of constructor `c` (`j` `None`) or its selector `j` applied to the last
    /// name in `term`, with SMT's identities: of `c`'s own term its argument, of another
    /// constructor's `false`, of `(ite b p q)` the `ite` of each. Exact, so a query means the
    /// same with or without it; it saves the solver unfolding a value it was handed whole.
    fn fold(&mut self, term: &str, sort: &str, (c, j): (&str, Option<usize>)) -> String {
        if let Some(v) = self.folds.get(term) {
            return v.clone();
        }
        let x = term[..term.len() - 1]
            .rsplit(' ')
            .next()
            .expect("an operand")
            .to_string();
        let shape = match self.terms.get(&x) {
            Some(t) => parts(t),
            None if self.ctors.iter().any(|(_, cs)| cs.iter().any(|(k, _)| *k == x)) => vec![x.clone()],
            None => Vec::new(),
        };
        let head = &term[..term.len() - 1 - x.len()];
        let v = match (shape.first().map(String::as_str), j) {
            (Some("ite"), _) if shape.len() == 4 => {
                let a = self.fold(&format!("{head}{})", shape[2]), sort, (c, j));
                let b = self.fold(&format!("{head}{})", shape[3]), sort, (c, j));
                self.chain(&[shape[1].clone()], &[a, b], sort)
            }
            (Some(k), None) if self.is_ctor(k) => (k == c).to_string(),
            (Some(k), Some(j)) if k == c => shape[1 + j].clone(),
            _ => self.def(sort, term.to_string()),
        };
        self.folds.insert(term.to_string(), v.clone());
        v
    }

    fn is_ctor(&self, k: &str) -> bool {
        self.ctors.iter().any(|(_, cs)| cs.iter().any(|(c, _)| c == k))
    }

    fn unit(&mut self) -> String {
        self.ctor(&Ty::Unit, 0)
    }

    // ---- values

    /// A name for `term`, defined once per sort and text.
    fn def(&mut self, sort: &str, term: String) -> String {
        if !term.starts_with('(') {
            return term;
        }
        let key = (sort.to_string(), term);
        if let Some(v) = self.defs.get(&key) {
            return v.clone();
        }
        let v = self.fresh('v');
        self.sort_of.insert(v.clone(), sort.to_string());
        self.items.push(Item {
            names: vec![v.clone()],
            decl: Decl::Value(format!("(define-fun {v} () {sort} {})", key.1)),
            tag: None,
        });
        self.terms.insert(v.clone(), key.1.clone());
        self.defs.insert(key, v.clone());
        v
    }

    /// A new unconstrained value of type `t` (a parameter), a kio value (`kind_of`).
    fn declare(&mut self, t: &Ty) -> String {
        let sort = self.sort(t);
        let v = self.fresh('v');
        self.sort_of.insert(v.clone(), sort.clone());
        self.items.push(Item {
            names: vec![v.clone()],
            decl: Decl::Value(format!("(declare-const {v} {sort})")),
            tag: None,
        });
        if let Some(fact) = self.kind_of(&v, t) {
            self.fact_in(Group::Always, fact, None);
        }
        self.real.insert(v.clone());
        v
    }

    /// What every kio value `v` of type `t` is, beyond its sort: an `Int` is in i64's range, a
    /// `Bytes` a string of bytes, a `Str` the bytes of UTF-8 (so a model's strings are values a
    /// replay can pass, and a proof may rest on UTF-8's shape).
    fn kind_of(&self, v: &str, t: &Ty) -> Option<String> {
        let re = match t {
            Ty::Int => return Some(range(v)),
            Ty::Bytes => "(re.* (re.range (str.from_code 0) (str.from_code 255)))".to_string(),
            Ty::Str => {
                let r = |a: u32, b: u32| format!("(re.range (str.from_code {a}) (str.from_code {b}))");
                let c = r(0x80, 0xbf);
                let seqs = [
                    r(0, 0x7f),
                    format!("(re.++ {} {c})", r(0xc2, 0xdf)),
                    format!("(re.++ {} {} {c})", r(0xe0, 0xe0), r(0xa0, 0xbf)),
                    format!("(re.++ {} {c} {c})", r(0xe1, 0xec)),
                    format!("(re.++ {} {} {c})", r(0xed, 0xed), r(0x80, 0x9f)),
                    format!("(re.++ {} {c} {c})", r(0xee, 0xef)),
                    format!("(re.++ {} {} {c} {c})", r(0xf0, 0xf0), r(0x90, 0xbf)),
                    format!("(re.++ {} {c} {c} {c})", r(0xf1, 0xf3)),
                    format!("(re.++ {} {} {c} {c})", r(0xf4, 0xf4), r(0x80, 0x8f)),
                ];
                format!("(re.* (re.union {}))", seqs.join(" "))
            }
            _ => return None,
        };
        Some(format!("(str.in_re {v} {re})"))
    }

    fn and(&mut self, a: &str, b: &str) -> String {
        match (a, b) {
            ("true", x) | (x, "true") => x.into(),
            ("false", _) | (_, "false") => "false".into(),
            _ => self.def("Bool", format!("(and {a} {b})")),
        }
    }

    fn not(&mut self, a: &str) -> String {
        match a {
            "true" => "false".into(),
            "false" => "true".into(),
            _ => self.def("Bool", format!("(not {a})")),
        }
    }

    fn or(&mut self, xs: &[String]) -> String {
        let xs: Vec<&String> = xs.iter().filter(|x| *x != "false").collect();
        match xs.as_slice() {
            [] => "false".into(),
            [x] => (*x).clone(),
            _ if xs.iter().any(|x| *x == "true") => "true".into(),
            _ => {
                let all: Vec<&str> = xs.iter().map(|x| x.as_str()).collect();
                self.def("Bool", format!("(or {})", all.join(" ")))
            }
        }
    }

    /// `vals[i]` where `conds[i]` holds first, the last value otherwise.
    fn chain(&mut self, conds: &[String], vals: &[String], sort: &str) -> String {
        let mut acc = vals.last().expect("a value").clone();
        for i in (0..vals.len() - 1).rev() {
            let (c, v) = (&conds[i], &vals[i]);
            acc = if *v == acc {
                acc
            } else if sort == "Bool" && v == "true" {
                self.or(&[c.clone(), acc])
            } else if sort == "Bool" && acc == "false" {
                self.and(c, v)
            } else {
                self.def(sort, format!("(ite {c} {v} {acc})"))
            };
        }
        acc
    }

    /// Whether any path returned, and the value returned, of `rets`.
    fn merge(&mut self, rets: Vec<(String, String)>, ty: &Ty) -> (String, String) {
        let (pcs, vals): (Vec<String>, Vec<String>) = rets.into_iter().unzip();
        if vals.is_empty() {
            return ("false".into(), self.declare(ty));
        }
        let sort = self.sort(ty);
        (self.or(&pcs), self.chain(&pcs, &vals, &sort))
    }

    /// An operator's result, `term`, over the mathematical integers: an obligation that it is in
    /// range (O2 in the body, O4 in a clause or a helper it unfolds; none in a callee's clause,
    /// whose O4s are the callee's), and in the body only, the fact that it is. A clause's
    /// operator is not evaluated without `--contracts`, so its range is never a fact.
    /// `span` is the operator's, `at` where a run reports its stop.
    fn op(&mut self, fr: &Frame, term: String, spans: (Span, Span)) -> String {
        let v = self.def("Int", term);
        self.guard(fr, &fr.pc, range(&v), spans, Stop::Overflow);
        v
    }

    /// `x / y` or `x % y` (`op`) on `Int`, truncating toward zero as `i64::checked_div` does: the
    /// run stops first on `y == 0`, then on `MIN / -1` (`Int overflow`), each an O2 or O4 at the
    /// operator, a fact after it in the body. SMT's `div` is Euclidean, so the quotient is built
    /// from it on the operands' magnitudes, the remainder as `x - y * q`.
    fn divide(&mut self, fr: &Frame, op: BinOp, x: &str, y: &str, spans: (Span, Span)) -> String {
        self.guard(fr, &fr.pc, format!("(not (= {y} 0))"), spans, Stop::Divisor);
        let min_by_minus_one = format!("(not (and (= {x} {MIN}) (= {y} (- 1))))");
        self.guard(fr, &fr.pc, min_by_minus_one, spans, Stop::Overflow);
        let q = self.def(
            "Int",
            format!(
                "(ite (>= {x} 0) (ite (> {y} 0) (div {x} {y}) (- (div {x} (- {y})))) \
                 (ite (> {y} 0) (- (div (- {x}) {y})) (div (- {x}) (- {y}))))"
            ),
        );
        match op {
            BinOp::Div => q,
            _ => self.def("Int", format!("(- {x} (* {y} {q}))")),
        }
    }

    /// `goal`, which the run checks on path `path` (within `fr`'s) and stops with `stop` where it
    /// fails: an O2 in the body, then a fact on `fr`'s path; an O4 in a clause, never a fact; nothing
    /// in a callee's clause (its O4s are the callee's).
    fn guard(&mut self, fr: &Frame, path: &str, goal: String, spans: (Span, Span), stop: Stop) {
        let kind = match fr.mode {
            Mode::Body => Kind::NoStop,
            Mode::Clause(requires, index) => Kind::ClauseStop { requires, index },
            Mode::Invariant(l, index) => Kind::InvariantStop { r#loop: l, index },
            Mode::Callee => return,
        };
        self.obligation((kind, stop), spans, path.to_string(), goal.clone());
        if fr.mode == Mode::Body {
            self.fact(implies(&fr.pc, &goal), None);
        }
        if let (Mode::Clause(true, i), false) = (fr.mode, stop == Stop::Overflow) {
            self.push_fact(Group::Stops, implies(path, &goal), None, Some(Source::Stops(i, stop)));
        }
    }

    /// Part `v` of value `of`, on `fr`'s path: when `of` exists (any value in the body, a `real`
    /// term in a clause), so does `v`, and it is a kio value there (`kind_of`). Skipped when an
    /// earlier fact every later obligation assumes already says so on every path.
    fn part(&mut self, fr: &Frame, of: &str, v: &str, ty: &Ty) {
        if self.real.contains(of) {
            self.real.insert(v.to_string());
        } else if fr.mode != Mode::Body {
            return;
        }
        let Some(r) = self.kind_of(v, ty) else {
            return;
        };
        let pc = fr.pc.as_str();
        let known = self
            .facts
            .iter()
            .any(|f| f.text == r && (f.group == self.group || !matches!(f.group, Group::Ensures(_))));
        if !known {
            self.fact(implies(pc, &r), None);
        }
    }

    /// A `Str` literal: its UTF-8 bytes, each a `str.from_code`, so the text never reaches a query.
    fn lit(&mut self, s: &str) -> String {
        let codes: Vec<String> = s.bytes().map(|b| format!("(str.from_code {b})")).collect();
        match codes.as_slice() {
            [] => "\"\"".into(),
            [one] => self.def("String", one.clone()),
            _ => self.def("String", format!("(str.++ {})", codes.join(" "))),
        }
    }

    /// A sequence of `items` of element type `t`: `(as seq.empty ..)` or units concatenated.
    fn seq(&mut self, t: &Ty, items: &[String]) -> String {
        let sort = self.sort(&Ty::List(Box::new(t.clone())));
        let units: Vec<String> = items.iter().map(|x| format!("(seq.unit {x})")).collect();
        let term = match units.as_slice() {
            [] => format!("(as seq.empty {sort})"),
            [one] => one.clone(),
            _ => format!("(seq.++ {})", units.join(" ")),
        };
        self.def(&sort, term)
    }

    fn fun(&mut self, key: FunKey, args: &[Ty], ret: &Ty, tag: Option<Assumption>) -> String {
        if let Some((_, f)) = self.funs.iter().find(|(k, _)| *k == key) {
            return f.clone();
        }
        let sorts: Vec<String> = args.iter().map(|t| self.sort(t)).collect();
        let r = self.sort(ret);
        let f = self.fresh('f');
        self.items.push(Item {
            names: vec![f.clone()],
            decl: Decl::Fun(format!("(declare-fun {f} ({}) {r})", sorts.join(" "))),
            tag,
        });
        self.funs.push((key, f.clone()));
        f
    }

    // ---- evaluation

    fn block(&mut self, fr: &mut Frame, b: &Block) -> Option<String> {
        for s in &b.stmts {
            if fr.dead() {
                return None;
            }
            self.stmt(fr, s);
        }
        if fr.dead() {
            return None;
        }
        match &b.tail {
            Some(t) => self.expr(fr, t),
            None => Some(self.unit()),
        }
    }

    fn stmt(&mut self, fr: &mut Frame, s: &Stmt) {
        match &s.kind {
            StmtKind::Let(l, e) => {
                if let Some(v) = self.expr(fr, e) {
                    fr.env[l.0 as usize] = Some(v);
                }
            }
            StmtKind::Expr(e) => {
                self.expr(fr, e);
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.expr(fr, e),
                    None => Some(self.unit()),
                };
                if let Some(v) = v {
                    fr.rets.push((fr.pc.clone(), v));
                    fr.pc = "false".into();
                    fr.left += 1;
                }
            }
            StmtKind::Assign(place, op, e) => {
                let Some(v) = self.expr(fr, e) else { return };
                let new = match op {
                    None => v,
                    Some(o) => {
                        let old = self.read(fr, place);
                        let sym = match o {
                            BinOp::Add => "+",
                            BinOp::Sub => "-",
                            BinOp::Concat => {
                                let new = self.def("String", format!("(str.++ {old} {v})"));
                                return self.assign(fr, place, new);
                            }
                            _ => unreachable!("refused by the fragment: only `+=` and `-=`"),
                        };
                        self.op(fr, format!("({sym} {old} {v})"), (s.span, s.span))
                    }
                };
                self.assign(fr, place, new);
            }
            StmtKind::While(..) | StmtKind::Loop(_) | StmtKind::ForList(..) | StmtKind::ForRange(..) => {
                self.looped(fr, s)
            }
            StmtKind::Break | StmtKind::Continue => {
                let state = (fr.pc.clone(), fr.env.clone());
                let ex = fr.exits.last_mut().expect("the checker puts `break` in a loop");
                match s.kind {
                    StmtKind::Break => ex.breaks.push(state),
                    _ => ex.conts.push(state),
                }
                fr.pc = "false".into();
                fr.left += 1;
            }
        }
    }

    /// A loop of the proved function's body (H102, contracts.md B.5): its invariants checked on
    /// entry (O5) on the path into it; every local it assigns, and a range loop's counter, a fresh
    /// value `h` (havoc), the other locals unchanged; the invariants assumed at `h` (the head fact,
    /// which every obligation after it rests on); one iteration run from `h` where the condition
    /// holds, the invariants checked again where it ends and at each `continue` (O6); after it,
    /// the normal exit (the condition false at `h`) joined with each `break`'s state. A loop with
    /// no invariant is the same with none: havoc.
    fn looped(&mut self, fr: &mut Frame, s: &Stmt) {
        debug_assert!(
            fr.mode == Mode::Body,
            "the fragment encodes the proved function's loops only"
        );
        let m = self.m;
        let locals = &m.funcs[fr.f.0 as usize].locals;
        let none: &[Clause] = &[];
        let (body, invs) = match &s.kind {
            StmtKind::While(_, b, invs) | StmtKind::ForRange(.., b, invs) => (b, invs.as_slice()),
            StmtKind::ForList(_, _, b) | StmtKind::Loop(b) => (b, none),
            _ => unreachable!("a loop"),
        };
        // Evaluated once, on the path into the loop.
        let (mut range, mut list) = (None, None);
        match &s.kind {
            StmtKind::ForRange(i, a, z, ..) => {
                let Some(a) = self.expr(fr, a) else { return };
                let Some(z) = self.expr(fr, z) else { return };
                range = Some((*i, a, z));
            }
            StmtKind::ForList(x, xs, _) => {
                if self.expr(fr, xs).is_none() {
                    return;
                }
                list = Some(*x);
            }
            _ => {}
        }
        let l = (self.loops.iter())
            .find(|x| x.span == s.span)
            .and_then(|x| x.number)
            .unwrap_or(0);
        let pc0 = fr.pc.clone();
        let mut entry = fr.env.clone();
        if let Some((i, a, _)) = &range {
            entry[i.0 as usize] = Some(a.clone());
        }
        // O5, and the invariants' own stops on entry.
        self.check(fr.f, l, invs, &entry, &pc0, true);
        // The head: havoc.
        let mut head = fr.env.clone();
        let mut fresh = Vec::new();
        for x in assigned(s) {
            if head[x.0 as usize].is_some() {
                let v = self.declare(&locals[x.0 as usize].ty);
                self.meaning
                    .insert(v.clone(), head_name(&locals[x.0 as usize].name, s.span));
                head[x.0 as usize] = Some(v);
                fresh.push(x);
            }
        }
        let mut counter = None;
        if let Some((i, a, z)) = &range {
            // kio's counter: `a` at the first head, `max(a, b)` at the last (open_questions 1070).
            let n = self.declare(&Ty::Int);
            self.meaning
                .insert(n.clone(), head_name(&locals[i.0 as usize].name, s.span));
            let lo = self.def("Bool", format!("(<= {a} {n})"));
            let hi = self.def("Bool", format!("(<= {n} {z})"));
            let first = self.def("Bool", format!("(= {n} {a})"));
            let hi = self.or(&[hi, first]);
            let fact = self.and(&lo, &hi);
            self.fact(implies(&pc0, &fact), None);
            head[i.0 as usize] = Some(n.clone());
            counter = Some((*i, n));
        }
        // The head fact: each invariant at `h`, read as a clause (over the integers, no stop).
        let function = m.funcs[fr.f.0 as usize].name.clone();
        for (k, inv) in invs.iter().enumerate() {
            let mut fi = Frame::new(fr.f, head.clone(), Mode::Callee, pc0.clone());
            let t = self.expr(&mut fi, &inv.cond).expect("an invariant has a value");
            let tag = Assumption::Invariant {
                function: function.clone(),
                r#loop: l,
                index: k as u32,
                text: inv.text.clone(),
            };
            let source = Source::Invariant {
                r#loop: l,
                index: k as u32,
                span: inv.span,
            };
            self.fact_from(implies(&pc0, &t), Some(tag), Some(source));
        }
        // The condition at `h`, once: its O2s on the head's path.
        fr.env = head;
        let cond = match (&s.kind, &range) {
            (StmtKind::While(c, ..), _) => match self.expr(fr, c) {
                Some(c) => c,
                None => return,
            },
            (_, Some((_, _, z))) => {
                let n = &counter.as_ref().expect("a range loop's counter").1;
                self.def("Bool", format!("(< {n} {z})"))
            }
            // Another element, or not: `for x in xs` knows nothing of its count.
            _ if list.is_some() => self.declare(&Ty::Bool),
            _ => "true".into(),
        };
        let (pc_head, env_head) = (fr.pc.clone(), fr.env.clone());
        if let Some(x) = list {
            let v = self.declare(&locals[x.0 as usize].ty);
            fr.env[x.0 as usize] = Some(v);
        }
        // One iteration.
        fr.pc = self.and(&pc_head, &cond);
        fr.exits.push(Exits::default());
        self.depth += 1;
        self.block(fr, body);
        self.depth -= 1;
        let ex = fr.exits.pop().expect("pushed above");
        let mut backs = ex.conts;
        if !fr.dead() {
            backs.push((fr.pc.clone(), fr.env.clone()));
        }
        if !invs.is_empty() && !backs.is_empty() {
            let (path, mut env) = self.join_states(fr.f, &backs);
            if let Some((i, n)) = &counter {
                env[i.0 as usize] = Some(self.def("Int", format!("(+ {n} 1)")));
            }
            for x in fresh.iter().chain(counter.iter().map(|(i, _)| i)) {
                if let Some(v) = env[x.0 as usize].clone().filter(|v| v.starts_with('@')) {
                    let at = s.span;
                    let local = locals[x.0 as usize].name.clone();
                    self.meaning.entry(v).or_insert(Name::Next { local, at });
                }
            }
            // O6, and the invariants' stops at the head the iteration reaches.
            self.check(fr.f, l, invs, &env, &path, false);
        }
        // After the loop: the normal exit (none for `loop`) or a `break`.
        let mut outs = Vec::new();
        if !matches!(s.kind, StmtKind::Loop(_)) {
            let nc = self.not(&cond);
            outs.push((self.and(&pc_head, &nc), env_head));
        }
        outs.extend(ex.breaks);
        outs.retain(|(pc, _)| pc != "false");
        if outs.is_empty() {
            fr.pc = "false".into();
            return;
        }
        (fr.pc, fr.env) = self.join_states(fr.f, &outs);
    }

    /// The invariants `invs` of loop `l` checked at state `env` on `path`: on entry (O5) or where
    /// an iteration ends (O6). Each is evaluated only where the earlier ones held, as the
    /// interpreter checks them in order; its stops are `InvariantStop` obligations.
    fn check(&mut self, f: FuncId, l: u32, invs: &[Clause], env: &[Option<String>], path: &str, entry: bool) {
        let mut path = path.to_string();
        for (k, inv) in invs.iter().enumerate() {
            let k = k as u32;
            let mut fi = Frame::new(f, env.to_vec(), Mode::Invariant(l, k), path.clone());
            let t = self.expr(&mut fi, &inv.cond).expect("an invariant has a value");
            let kind = match entry {
                true => Kind::InvariantEntry { r#loop: l, index: k },
                false => Kind::InvariantKept { r#loop: l, index: k },
            };
            self.obligation((kind, Stop::Overflow), (inv.span, inv.span), path.clone(), t.clone());
            path = self.and(&path, &t);
        }
    }

    /// The states `outs` joined: either path, and each local the `ite` of its values by path
    /// (the paths exclude each other); a local some state lacks is gone.
    fn join_states(&mut self, f: FuncId, outs: &[State]) -> State {
        let m = self.m;
        let locals = &m.funcs[f.0 as usize].locals;
        let conds: Vec<String> = outs.iter().map(|(pc, _)| pc.clone()).collect();
        let pc = self.or(&conds);
        let mut env = vec![None; outs[0].1.len()];
        for (k, slot) in env.iter_mut().enumerate() {
            let vals: Option<Vec<String>> = outs.iter().map(|(_, e)| e[k].clone()).collect();
            if let Some(vals) = vals {
                let sort = self.sort(&locals[k].ty);
                *slot = Some(self.chain(&conds, &vals, &sort));
            }
        }
        (pc, env)
    }

    /// `place = new`: the root local holds its old value with that part replaced.
    fn assign(&mut self, fr: &mut Frame, place: &Place, new: String) {
        let root = place.root.0 as usize;
        let ty = self.m.funcs[fr.f.0 as usize].locals[root].ty.clone();
        let old = fr.env[root].clone().expect("assigned before use");
        fr.env[root] = Some(self.update(&old, &ty, &place.steps, new));
    }

    /// The length of `v`, a `Str`, `Bytes` or `List` (`t`): at most `MAX` wherever it exists.
    /// The length of `v`, a `Str`, `Bytes` or `List` (`t`): at most `MAX` wherever it exists; below
    /// `LEN` where `v` is a value a run holds (a `real` term, or the body's on its path), as every
    /// value a run holds is (open_questions 997).
    fn len(&mut self, fr: &Frame, t: &Ty, v: &str) -> String {
        let f = if matches!(t, Ty::List(_)) { "seq.len" } else { "str.len" };
        let n = self.def("Int", format!("({f} {v})"));
        self.always(format!("(<= 0 {n} {MAX})"));
        let bound = format!("(< {n} {LEN})");
        if self.real.contains(v) {
            self.always(bound);
        } else if fr.mode == Mode::Body {
            self.fact(implies(&fr.pc, &bound), None);
        }
        n
    }

    /// `fact` in the `Always` group, once.
    fn always(&mut self, fact: String) {
        if !self.facts.iter().any(|x| x.group == Group::Always && x.text == fact) {
            self.fact_in(Group::Always, fact, None);
        }
    }

    fn read(&mut self, fr: &Frame, place: &Place) -> String {
        let root = place.root.0 as usize;
        let mut ty = self.m.funcs[fr.f.0 as usize].locals[root].ty.clone();
        let mut v = fr.env[root].clone().expect("assigned before use");
        for step in &place.steps {
            let PlaceStep::Field(i) = step else {
                unreachable!("refused by the fragment")
            };
            (v, ty) = self.sel(&ty, 0, *i as usize, &v);
        }
        v
    }

    /// `old` of type `ty` with the part at `steps` replaced by `new`.
    fn update(&mut self, old: &str, ty: &Ty, steps: &[PlaceStep], new: String) -> String {
        let Some((PlaceStep::Field(i), rest)) = steps.split_first() else {
            return new;
        };
        let fields = self.variants(ty).expect("a struct").remove(0);
        let mut args = Vec::new();
        for j in 0..fields.len() {
            let (part, fty) = self.sel(ty, 0, j, old);
            args.push(if j == *i as usize {
                self.update(&part, &fty, rest, new.clone())
            } else {
                part
            });
        }
        let c = self.ctor(ty, 0);
        let sort = self.sort(ty);
        self.def(&sort, format!("({c} {})", args.join(" ")))
    }

    fn exprs(&mut self, fr: &mut Frame, es: &[Expr]) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for e in es {
            out.push(self.expr(fr, e)?);
        }
        Some(out)
    }

    /// `e`'s value, or `None` when every path through it returned.
    fn expr(&mut self, fr: &mut Frame, e: &Expr) -> Option<String> {
        if fr.dead() {
            return None;
        }
        Some(match &e.kind {
            ExprKind::Int(i) => int(*i),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Str(s) => self.lit(s),
            ExprKind::Float(_) => self.declare(&e.ty),
            ExprKind::Unit => self.unit(),
            ExprKind::Local(l) => fr.env[l.0 as usize].clone().expect("assigned before use"),
            ExprKind::Unary(op, x) => {
                let x = self.expr(fr, x)?;
                match op {
                    UnOp::Neg => self.op(fr, format!("(- {x})"), (e.span, e.span)),
                    UnOp::Not => self.not(&x),
                    UnOp::FNeg => unreachable!("refused by the fragment"),
                }
            }
            ExprKind::Binary(BinOp::And, a, b, _) => return self.short(fr, a, b, true),
            ExprKind::Binary(BinOp::Or, a, b, _) => return self.short(fr, a, b, false),
            ExprKind::Binary(op, a, b, at) => {
                let x = self.expr(fr, a)?;
                let y = self.expr(fr, b)?;
                // `Str` order is byte order, a prefix first: `str.<` on byte strings.
                let order = match op {
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge if a.ty == Ty::Str => {
                        let f = if matches!(op, BinOp::Lt | BinOp::Gt) {
                            "str.<"
                        } else {
                            "str.<="
                        };
                        let (l, r) = if matches!(op, BinOp::Lt | BinOp::Le) {
                            (&x, &y)
                        } else {
                            (&y, &x)
                        };
                        Some(format!("({f} {l} {r})"))
                    }
                    _ => None,
                };
                if let Some(t) = order {
                    return Some(self.def("Bool", t));
                }
                if *op == BinOp::Concat {
                    return Some(self.def("String", format!("(str.++ {x} {y})")));
                }
                if matches!(op, BinOp::Div | BinOp::Rem) {
                    return Some(self.divide(fr, *op, &x, &y, (*at, e.span)));
                }
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::Eq | BinOp::Ne => "=",
                    _ => unreachable!("refused by the fragment"),
                };
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul => self.op(fr, format!("({sym} {x} {y})"), (*at, e.span)),
                    BinOp::Ne => {
                        let eq = self.def("Bool", format!("(= {x} {y})"));
                        self.not(&eq)
                    }
                    _ => self.def("Bool", format!("({sym} {x} {y})")),
                }
            }
            ExprKind::If(c, then, els) => {
                let x = self.expr(fr, c)?;
                let nx = self.not(&x);
                let (pc0, env0, n0) = (fr.pc.clone(), fr.env.clone(), fr.left);
                fr.pc = self.and(&pc0, &x);
                let v = self.block(fr, then);
                let first = (std::mem::replace(&mut fr.pc, self.and(&pc0, &nx)), fr.env.clone(), v);
                fr.env = env0;
                let v = match els {
                    Some(x) => self.expr(fr, x),
                    None => Some(self.unit()),
                };
                let second = (fr.pc.clone(), fr.env.clone(), v);
                return self.join(fr, pc0, n0, vec![x, nx], vec![first, second], &e.ty);
            }
            ExprKind::Block(b) => return self.block(fr, b),
            ExprKind::Call(g, args) => {
                let vals = self.exprs(fr, args)?;
                let tys: Vec<Ty> = args.iter().map(|a| a.ty.clone()).collect();
                self.call_fn(fr, *g, &tys, vals, &e.ty, e.span)
            }
            ExprKind::Closure(g, captured) => {
                let caps = captured
                    .iter()
                    .map(|l| fr.env[l.0 as usize].clone().expect("assigned before use"));
                self.fnval(FnVal::Closure(*g, caps.collect()))
            }
            ExprKind::FnRef(g) => self.fnval(FnVal::Named(*g)),
            ExprKind::Builtin(b, recv, args) => {
                let r = self.expr(fr, recv)?;
                let mut tys = vec![recv.ty.clone()];
                tys.extend(args.iter().map(|a| a.ty.clone()));
                let args = self.exprs(fr, args)?;
                let test = |s: &mut Self, i| s.is(&recv.ty, i, &r);
                match b {
                    Builtin::IntAbs => self.op(fr, format!("(ite (< {r} 0) (- {r}) {r})"), (e.span, e.span)),
                    Builtin::IntMin => self.def("Int", format!("(ite (<= {r} {0}) {r} {0})", args[0])),
                    Builtin::IntMax => self.def("Int", format!("(ite (>= {r} {0}) {r} {0})", args[0])),
                    Builtin::OptionIsNone | Builtin::ResultIsOk => test(self, 0),
                    Builtin::OptionIsSome | Builtin::ResultIsErr => test(self, 1),
                    Builtin::StrLen | Builtin::BytesLen | Builtin::ListLen => self.len(fr, &recv.ty, &r),
                    Builtin::StrToBytes => r,
                    Builtin::StrContains => self.def("Bool", format!("(str.contains {r} {})", args[0])),
                    Builtin::StrStartsWith => self.def("Bool", format!("(str.prefixof {} {r})", args[0])),
                    Builtin::StrEndsWith => self.def("Bool", format!("(str.suffixof {} {r})", args[0])),
                    Builtin::ListContains => self.def("Bool", format!("(seq.contains {r} (seq.unit {}))", args[0])),
                    // A byte offset; `""` is found at 0.
                    Builtin::StrFind | Builtin::BytesFind => {
                        let k = self.def("Int", format!("(str.indexof {r} {} 0)", args[0]));
                        let found = self.def("Bool", format!("(>= {k} 0)"));
                        self.option(&e.ty, &found, k)
                    }
                    Builtin::StrStripPrefix | Builtin::StrStripSuffix => {
                        let p = &args[0];
                        let (n, m) = (self.len(fr, &recv.ty, &r), self.len(fr, &recv.ty, p));
                        let (test, rest) = match b {
                            Builtin::StrStripPrefix => ("prefixof", format!("(str.substr {r} {m} (- {n} {m}))")),
                            _ => ("suffixof", format!("(str.substr {r} 0 (- {n} {m}))")),
                        };
                        let found = self.def("Bool", format!("(str.{test} {p} {r})"));
                        let rest = self.def("String", rest);
                        self.option(&e.ty, &found, rest)
                    }
                    // In bounds first, then (`Str`) both ends where a character starts: a byte
                    // that is not `0x80-0xBF`, or the end.
                    Builtin::StrSlice | Builtin::BytesSlice => {
                        let (a, z) = (&args[0], &args[1]);
                        let n = self.len(fr, &recv.ty, &r);
                        let inside = self.def("Bool", format!("(and (<= 0 {a}) (<= {a} {z}) (<= {z} {n}))"));
                        let pc = fr.pc.clone();
                        self.guard(fr, &pc, inside.clone(), (e.span, e.span), Stop::Slice);
                        if recv.ty == Ty::Str {
                            let starts = |x: &str| format!("(not (<= 128 (str.to_code (str.at {r} {x})) 191))");
                            let goal = self.def("Bool", format!("(and {} {})", starts(a), starts(z)));
                            let path = self.and(&pc, &inside);
                            self.guard(fr, &path, goal, (e.span, e.span), Stop::Boundary);
                        }
                        self.def("String", format!("(str.substr {r} {a} (- {z} {a}))"))
                    }
                    // H95: each as the `match` it abbreviates; a function argument runs only on
                    // its variant's path, any other argument was evaluated above, on every path.
                    Builtin::ListMap
                    | Builtin::ListFilter
                    | Builtin::ListAny
                    | Builtin::ListAll
                    | Builtin::BytesAny
                    | Builtin::BytesAll => self.listq(fr, *b, &recv.ty, &r, &args[0], &e.ty, e.span),
                    b if crate::applies(*b).is_some() => self.combinator(fr, *b, &recv.ty, &r, &args[0], &e.ty, e.span),
                    Builtin::OptionUnwrapOr | Builtin::ResultUnwrapOr => {
                        let i = if matches!(recv.ty, Ty::Option(_)) { 1 } else { 0 };
                        let (is, v) = self.unpack(fr, &recv.ty, &r, i);
                        self.ite(&e.ty, &is, v.expect("a payload"), args[0].clone())
                    }
                    Builtin::OptionOkOr => {
                        let (is, v) = self.unpack(fr, &recv.ty, &r, 1);
                        let ok = self.construct(&e.ty, 0, v.into_iter().collect());
                        let err = self.construct(&e.ty, 1, vec![args[0].clone()]);
                        self.ite(&e.ty, &is, ok, err)
                    }
                    Builtin::ResultOk | Builtin::ResultErr => {
                        let i = if *b == Builtin::ResultOk { 0 } else { 1 };
                        let (is, v) = self.unpack(fr, &recv.ty, &r, i);
                        self.option(&e.ty, &is, v.expect("a payload"))
                    }
                    // An O2 that the value is the variant unwrapped, then its payload.
                    Builtin::OptionUnwrap
                    | Builtin::OptionExpect
                    | Builtin::ResultUnwrap
                    | Builtin::ResultExpect
                    | Builtin::ResultUnwrapErr => {
                        let i = match b {
                            Builtin::OptionUnwrap | Builtin::OptionExpect | Builtin::ResultUnwrapErr => 1,
                            _ => 0,
                        };
                        let stop = match b {
                            Builtin::OptionExpect | Builtin::ResultExpect => Stop::Expect,
                            _ => Stop::Unwrap,
                        };
                        let is = self.is(&recv.ty, i, &r);
                        let pc = fr.pc.clone();
                        self.guard(fr, &pc, is, (e.span, e.span), stop);
                        self.unpack(fr, &recv.ty, &r, i).1.expect("a payload")
                    }
                    b if crate::uninterpreted(*b) => self.builtin_fun(fr, *b, &tys, &r, &args, &e.ty, e.span),
                    _ => unreachable!("refused by the fragment"),
                }
            }
            ExprKind::StructLit(s, fields) => {
                let mut vals = vec![String::new(); fields.len()];
                for (i, x) in fields {
                    vals[*i as usize] = self.expr(fr, x)?;
                }
                let ty = Ty::Struct(*s);
                self.construct(&ty, 0, vals)
            }
            ExprKind::Variant(_, i, xs) => {
                let vals = self.exprs(fr, xs)?;
                self.construct(&e.ty, *i, vals)
            }
            ExprKind::List(items) => {
                let vals = self.exprs(fr, items)?;
                let Ty::List(t) = &e.ty else {
                    unreachable!("a list literal is a `List`")
                };
                self.seq(t, &vals)
            }
            ExprKind::Index(x, i) => {
                let v = self.expr(fr, x)?;
                let k = self.expr(fr, i)?;
                let n = self.len(fr, &x.ty, &v);
                let inside = self.def("Bool", format!("(and (<= 0 {k}) (< {k} {n}))"));
                let pc = fr.pc.clone();
                self.guard(fr, &pc, inside, (e.span, e.span), Stop::Index);
                match &x.ty {
                    Ty::List(t) => {
                        let sort = self.sort(t);
                        let el = self.def(&sort, format!("(seq.nth {v} {k})"));
                        self.part(fr, &v, &el, t);
                        el
                    }
                    _ => self.def("Int", format!("(str.to_code (str.at {v} {k}))")),
                }
            }
            // `push` on a local (the fragment admits no other place).
            ExprKind::Mutate(place, _, args) => {
                let vals = self.exprs(fr, args)?;
                let root = place.root.0 as usize;
                let ty = self.m.funcs[fr.f.0 as usize].locals[root].ty.clone();
                let old = fr.env[root].clone().expect("assigned before use");
                let sort = self.sort(&ty);
                fr.env[root] = Some(self.def(&sort, format!("(seq.++ {old} (seq.unit {}))", vals[0])));
                self.unit()
            }
            ExprKind::Field(x, i) => {
                let v = self.expr(fr, x)?;
                let (p, ty) = self.sel(&x.ty, 0, *i as usize, &v);
                self.part(fr, &v, &p, &ty);
                p
            }
            ExprKind::Match(s, arms) => {
                let t = self.expr(fr, s)?;
                let (pc0, env0, n0) = (fr.pc.clone(), fr.env.clone(), fr.left);
                let mut rest = "true".to_string();
                let (mut guards, mut outs) = (Vec::new(), Vec::new());
                for arm in arms {
                    let (cond, binds) = self.pat(fr.f, &arm.pat, &t, &s.ty);
                    let taken = self.and(&rest, &cond);
                    let nc = self.not(&cond);
                    rest = self.and(&rest, &nc);
                    fr.pc = self.and(&pc0, &taken);
                    fr.env = env0.clone();
                    for (l, v) in binds {
                        let ty = self.m.funcs[fr.f.0 as usize].locals[l.0 as usize].ty.clone();
                        self.part(fr, &t, &v, &ty);
                        fr.env[l.0 as usize] = Some(v);
                    }
                    let v = self.expr(fr, &arm.body);
                    outs.push((fr.pc.clone(), fr.env.clone(), v));
                    guards.push(taken);
                }
                return self.join(fr, pc0, n0, guards, outs, &e.ty);
            }
            ExprKind::Try(x) => {
                let v = self.expr(fr, x)?;
                let (ok, fail) = match x.ty {
                    Ty::Option(_) => (1, 0),
                    _ => (0, 1),
                };
                let is_ok = self.is(&x.ty, ok, &v);
                let not_ok = self.not(&is_ok);
                let ret = self.m.funcs[fr.f.0 as usize].ret.clone();
                let back = match x.ty {
                    Ty::Option(_) => self.construct(&ret, 0, vec![]),
                    _ => {
                        let (err, _) = self.sel(&x.ty, 1, 0, &v);
                        self.construct(&ret, fail, vec![err])
                    }
                };
                let at = self.and(&fr.pc, &not_ok);
                fr.rets.push((at, back));
                fr.left += 1;
                fr.pc = self.and(&fr.pc.clone(), &is_ok);
                let (p, ty) = self.sel(&x.ty, ok, 0, &v);
                self.part(fr, &v, &p, &ty);
                p
            }
            _ => unreachable!("refused by the fragment: {:?}", e.kind),
        })
    }

    /// A closure or function value's token.
    fn fnval(&mut self, v: FnVal) -> String {
        self.fnvals.push(v);
        format!("#k{}", self.fnvals.len() - 1)
    }

    /// The closure or function value a token `#k<n>` stands for.
    fn fnval_at(&self, f: &str) -> FnVal {
        let k: usize = f.strip_prefix("#k").and_then(|n| n.parse().ok()).unwrap_or_else(|| {
            unreachable!("refused by the fragment: a function argument that is not a closure or function")
        });
        self.fnvals[k].clone()
    }

    /// Whether `r` (an `Option` or `Result`, `ty`) is variant `i`, and its payload when that
    /// variant has one: a part of `r`, a kio value on the path where it is that variant.
    fn unpack(&mut self, fr: &Frame, ty: &Ty, r: &str, i: u32) -> (String, Option<String>) {
        let is = self.is(ty, i, r);
        if self.variants(ty).expect("a datatype")[i as usize].is_empty() {
            return (is, None);
        }
        let (p, pty) = self.sel(ty, i, 0, r);
        let path = self.and(&fr.pc, &is);
        self.part(&Frame::new(fr.f, Vec::new(), fr.mode, path), r, &p, &pty);
        (is, Some(p))
    }

    /// `a` where `c`, else `b`, of type `ty`.
    fn ite(&mut self, ty: &Ty, c: &str, a: String, b: String) -> String {
        if a == b {
            return a;
        }
        let sort = self.sort(ty);
        self.def(&sort, format!("(ite {c} {a} {b})"))
    }

    /// `r.b(f)` (H95), `r` of type `ty` and `f` a closure or function value's token, the result of
    /// type `out`: the `match` it abbreviates, `f` applied on its variant's path only, so its
    /// operators' obligations and facts are on that path.
    #[allow(clippy::too_many_arguments)]
    fn combinator(&mut self, fr: &Frame, b: Builtin, ty: &Ty, r: &str, f: &str, out: &Ty, span: Span) -> String {
        use Builtin as B;
        let fv = self.fnval_at(f);
        // The variant `f` runs on: `Some`, `Ok`, `Err`, `None`.
        let run = match b {
            B::OptionMap | B::OptionAndThen | B::ResultMapErr | B::ResultUnwrapOrElse => 1,
            _ => 0,
        };
        let (is, v) = self.unpack(fr, ty, r, run);
        let path = self.and(&fr.pc, &is);
        let y = self.apply_fn(fr, &fv, v.into_iter().collect(), path, span);
        let other = |s: &mut Self, i: u32| s.unpack(fr, ty, r, i).1.expect("a payload");
        let (then, els) = match b {
            B::OptionMap => (self.construct(out, 1, vec![y]), self.construct(out, 0, vec![])),
            B::OptionAndThen => (y, self.construct(out, 0, vec![])),
            B::ResultMap => {
                let e = other(self, 1);
                (self.construct(out, 0, vec![y]), self.construct(out, 1, vec![e]))
            }
            B::ResultAndThen => {
                let e = other(self, 1);
                (y, self.construct(out, 1, vec![e]))
            }
            B::ResultMapErr => {
                let x = other(self, 0);
                (self.construct(out, 1, vec![y]), self.construct(out, 0, vec![x]))
            }
            B::OptionUnwrapOrElse => (y, other(self, 1)),
            _ => (y, other(self, 0)),
        };
        self.ite(out, &is, then, els)
    }

    /// `fv(vals)` on `path` (within `fr`'s, in its mode): a closure's body inlined with its
    /// captures' values, a function called as a call at `span` is.
    fn apply_fn(&mut self, fr: &Frame, fv: &FnVal, vals: Vec<String>, path: String, span: Span) -> String {
        let m = self.m;
        match fv {
            FnVal::Named(g) => {
                let callee = &m.funcs[g.0 as usize];
                let tys: Vec<Ty> = callee.locals[..callee.params as usize]
                    .iter()
                    .map(|l| l.ty.clone())
                    .collect();
                let view = Frame::new(fr.f, Vec::new(), fr.mode, path);
                self.call_fn(&view, *g, &tys, vals, &callee.ret, span)
            }
            FnVal::Closure(g, caps) => {
                let lifted = &m.funcs[g.0 as usize];
                let mut env = vec![None; lifted.locals.len()];
                for (slot, v) in env.iter_mut().zip(caps.iter().cloned().chain(vals)) {
                    *slot = Some(v);
                }
                let mut h = Frame::new(*g, env, fr.mode, path);
                if let Some(v) = self.block(&mut h, &lifted.body) {
                    h.rets.push((h.pc.clone(), v));
                }
                self.merge(h.rets, &lifted.ret).1
            }
        }
    }

    /// `r.b(f)` (H97), `r` a `List` or `Bytes` (`ty`), `f` a closure or function value's token, the
    /// result of type `out`: unrolled when `r`'s elements are known on the path, as lang's
    /// `with_fn` runs them; else under a quantifier (`quantified`).
    #[allow(clippy::too_many_arguments)]
    fn listq(&mut self, fr: &Frame, b: Builtin, ty: &Ty, r: &str, f: &str, out: &Ty, span: Span) -> String {
        use Builtin as B;
        let fv = self.fnval_at(f);
        let Some(xs) = self.known(ty, r) else {
            return self.quantified(fr, b, ty, r, &fv, out, span);
        };
        // Element `k` runs on the path where every earlier one let the run reach it: `all` stops at
        // the first `false`, `any` at the first `true`.
        let mut path = fr.pc.clone();
        let mut ys = Vec::new();
        for x in &xs {
            if path == "false" {
                break;
            }
            let y = self.apply_fn(fr, &fv, vec![x.clone()], path.clone(), span);
            path = match b {
                B::ListAll | B::BytesAll => self.and(&path, &y),
                B::ListAny | B::BytesAny => {
                    let ny = self.not(&y);
                    self.and(&path, &ny)
                }
                _ => path,
            };
            ys.push(y);
        }
        match b {
            B::ListAll | B::BytesAll => {
                let mut acc = "true".to_string();
                for y in ys.iter().rev() {
                    acc = self.and(y, &acc);
                }
                acc
            }
            B::ListAny | B::BytesAny => self.or(&ys),
            B::ListMap => {
                let Ty::List(t) = out else {
                    unreachable!("`map` returns a `List`")
                };
                self.seq(t, &ys)
            }
            _ => {
                let Ty::List(t) = ty else {
                    unreachable!("`filter` is on a `List`")
                };
                let sort = self.sort(ty);
                let empty = format!("(as seq.empty {sort})");
                let mut kept = Vec::new();
                for (x, y) in xs.iter().zip(&ys) {
                    let one = self.seq(t, std::slice::from_ref(x));
                    kept.push(self.ite(ty, y, one, empty.clone()));
                }
                match kept.as_slice() {
                    [] => self.def(&sort, empty),
                    [one] => one.clone(),
                    _ => self.def(&sort, format!("(seq.++ {})", kept.join(" "))),
                }
            }
        }
    }

    /// The elements of `r` (a `List` or `Bytes`, `ty`) when the term the encoder built for it
    /// fixes how many there are: a literal, `push`es, a concatenation of those, or an `ite` of two
    /// of one length; `Bytes` from a literal's codes. `None` otherwise.
    fn known(&mut self, ty: &Ty, r: &str) -> Option<Vec<String>> {
        let t = self.terms.get(r).cloned().unwrap_or_else(|| r.to_string());
        let p = parts(&t);
        let list = matches!(ty, Ty::List(_));
        match (p[0].as_str(), list) {
            ("as", true) if p.get(1).map(String::as_str) == Some("seq.empty") => Some(Vec::new()),
            ("seq.unit", true) => Some(vec![p[1].clone()]),
            ("\"\"", false) => Some(Vec::new()),
            ("str.from_code", false) if p[1].bytes().all(|b| b.is_ascii_digit()) => Some(vec![p[1].clone()]),
            ("seq.++", true) | ("str.++", false) => {
                let mut out = Vec::new();
                for q in &p[1..] {
                    out.extend(self.known(ty, q)?);
                }
                Some(out)
            }
            ("ite", _) if p.len() == 4 => {
                let (a, b) = (self.known(ty, &p[2])?, self.known(ty, &p[3])?);
                if a.len() != b.len() {
                    return None;
                }
                let el = match ty {
                    Ty::List(x) => (**x).clone(),
                    _ => Ty::Int,
                };
                Some(
                    (a.into_iter().zip(b))
                        .map(|(x, y)| self.ite(&el, &p[1], x, y))
                        .collect(),
                )
            }
            _ => None,
        }
    }

    /// `r.b(f)` (H97) over a list of unknown length: the closure's body encoded once at a bound
    /// element `x` (of a `List`, any element; of `Bytes`, the byte at index `0 <= i < len`), its
    /// terms let-bound inside each quantifier. `all` is `forall x`, `any` `exists x`; `map` and
    /// `filter` are functions of the list, one per closure body (`canon`): `map`'s result has the
    /// list's length and element `i` the body's value at element `i`, `filter`'s is no longer than
    /// the list. Every element runs under `map` and `filter`, so each stop in the body is an
    /// obligation at every element, assuming only what the body showed before it at that element;
    /// its facts follow every obligation. `all` and `any` may stop before an element, so a body that
    /// can stop is refused there; a body that calls a function is refused under any of them. A
    /// callee's clause (no obligations, read over the integers) is read whole.
    #[allow(clippy::too_many_arguments)]
    fn quantified(&mut self, fr: &Frame, b: Builtin, ty: &Ty, r: &str, fv: &FnVal, out: &Ty, span: Span) -> String {
        use Builtin as B;
        let bytes = *ty == Ty::Bytes;
        let el = match ty {
            Ty::List(x) => (**x).clone(),
            _ => Ty::Int,
        };
        let n = self.len(fr, ty, r);
        let (i, x) = (self.fresh('i'), self.fresh('x'));
        let sort = self.sort(&el);
        self.sort_of.insert(i.clone(), "Int".into());
        self.sort_of.insert(x.clone(), sort.clone());
        let elem = if bytes {
            format!("(str.to_code (str.at {r} {i}))")
        } else {
            format!("(seq.nth {r} {i})")
        };
        // What every element is, where the list is a value a run holds.
        let real = self.real.contains(r);
        let kind = match real || fr.mode == Mode::Body {
            true if bytes => Some(format!("(<= 0 {x} 255)")),
            true => self.kind_of(&x, &el),
            false => None,
        };
        if real {
            self.real.insert(x.clone());
        }
        let (items0, facts0, pending0, called0) = (
            self.items.len(),
            self.facts.len(),
            self.pending.len(),
            self.called.len(),
        );
        let y = self.apply_fn(
            &Frame::new(fr.f, Vec::new(), fr.mode, "true".into()),
            fv,
            vec![x.clone()],
            "true".into(),
            span,
        );
        let pending = self.pending.split_off(pending0);
        let facts = self.facts.split_off(facts0);
        // Each term the body defined that reads `x`, in order, taken out of the query's items: it
        // is let-bound where a quantifier needs it.
        let mut dep: Vec<(String, String)> = Vec::new();
        let mut reads: HashSet<String> = HashSet::from([x.clone()]);
        let mut k = items0;
        while k < self.items.len() {
            let name = self.items[k].names[0].clone();
            match self.terms.get(&name) {
                Some(t) if symbols(t).any(|s| reads.contains(s)) => {
                    dep.push((name.clone(), t.clone()));
                    // Bound inside a quantifier: no model value to read.
                    self.meaning.remove(&name);
                    reads.insert(name);
                    self.items.remove(k);
                }
                _ => k += 1,
            }
        }
        self.bound.extend(reads.iter().cloned());
        self.bound.insert(i.clone());
        // The refusals: a call, or under `all`/`any` a stop (a callee's clause has neither).
        if fr.mode != Mode::Callee {
            let stops = matches!(b, B::ListAll | B::ListAny | B::BytesAll | B::BytesAny);
            let what = if let Some(name) = self.called.get(called0) {
                Some(format!("calls `{name}`"))
            } else if stops && !pending.is_empty() {
                Some(format!("can stop ({})", pending[0].stop.what()))
            } else {
                None
            };
            if let Some(what) = what {
                let m = crate::method(&format!("{b:?}"));
                let scope = match self.group {
                    Group::Requires(i) => Scope::Requires(i),
                    Group::Ensures(i) => Scope::Ensures(i),
                    _ => Scope::Body,
                };
                let of = if bytes { "`Bytes`" } else { "list" };
                self.refused.push(Refusal {
                    span,
                    why: format!(
                        "`.{m}()` over a {of} of unknown length, its closure {what}: {}",
                        QUANT.0
                    ),
                    hint: QUANT.1.to_string(),
                    scope,
                    inner: None,
                });
                return self.declare(out);
            }
        }
        let range = format!("(and (<= 0 {i}) (< {i} {n}))");
        // `t` inside the lets of the terms it reads, innermost last.
        let lets = |t: &str| -> String {
            let mut need: HashSet<String> = symbols(t).map(String::from).collect();
            let mut used = Vec::new();
            for (v, d) in dep.iter().rev() {
                if need.contains(v) {
                    need.extend(symbols(d).map(String::from));
                    used.push((v, d));
                }
            }
            let mut s = t.to_string();
            for (v, d) in used {
                s = format!("(let (({v} {d})) {s})");
            }
            s
        };
        // Over a `List`, `x` ranges over its elements: z3 4.15.3 finds no model of a quantifier over
        // the indices of a `Seq String` even where one is plain (open_questions 1016). Over `Bytes`,
        // `i` over its indices, `x` the byte there.
        let (binder, guard) = match bytes {
            true => (format!("(({i} Int))"), range.clone()),
            false => (format!("(({x} {sort}))"), format!("(seq.contains {r} (seq.unit {x}))")),
        };
        let wrap = |t: &str| match bytes {
            true => format!("(let (({x} {elem})) {})", lets(t)),
            false => lets(t),
        };
        let forall = |t: &str| format!("(forall {binder} (=> {guard} {}))", wrap(t));
        let given = |hyps: Vec<&str>, t: &str| -> String {
            match hyps.as_slice() {
                [] => t.to_string(),
                [h] => format!("(=> {h} {t})"),
                _ => format!("(=> (and {}) {t})", hyps.join(" ")),
            }
        };
        // Each stop at element `i`, on its path there, given what the body showed before it there.
        for p in &pending {
            let mut hyps: Vec<&str> = kind.iter().map(String::as_str).collect();
            hyps.extend(
                (facts.iter())
                    .filter(|f| f.seq < p.point && f.group != Group::Stops)
                    .map(|f| f.text.as_str()),
            );
            let goal = given(hyps, &implies(&p.path, &p.goal));
            let goal = self.def("Bool", forall(&goal));
            self.obligation((p.kind.clone(), p.stop), (p.span, p.at), fr.pc.clone(), goal);
        }
        // Then what the body showed, at every element (on `fr`'s path). A fact true wherever its
        // names exist stays so when it does not read `x`; one that does holds at every element,
        // a fact of this group (a query keeps an `Always` fact only when it needs every name).
        for f in facts {
            let closed = !symbols(&f.text).any(|s| reads.contains(s));
            let q = forall(&given(kind.iter().map(String::as_str).collect(), &f.text));
            match f.group {
                Group::Always if closed => self.always(f.text),
                Group::Always => self.push_fact(self.group, q, f.tag, f.source),
                g => self.push_fact(g, implies(&fr.pc, &q), f.tag, f.source),
            }
        }
        match b {
            // Every element is a kio value where `kind` is known: exact there.
            B::ListAll | B::BytesAll => self.def("Bool", forall(&given(kind.iter().map(String::as_str).collect(), &y))),
            B::ListAny | B::BytesAny => {
                let at = match &kind {
                    Some(k) => format!("(and {k} {y})"),
                    None => y.clone(),
                };
                self.def("Bool", format!("(exists {binder} (and {guard} {}))", wrap(&at)))
            }
            _ => {
                // A function of the list and of every value the body reads besides its element (a
                // capture, or an enclosing quantifier's element): the same body text with other
                // values is the same function at other arguments.
                let text = lets(&y);
                let free: Vec<String> = (symbols(&text).map(String::from))
                    .filter(|s| self.sort_of.contains_key(s) && !self.bound.contains(s))
                    .fold(Vec::new(), |mut out, s| {
                        if !out.contains(&s) {
                            out.push(s);
                        }
                        out
                    });
                let mut sorts = vec![self.sort(ty)];
                sorts.extend(free.iter().map(|s| self.sort_of[s].clone()));
                // The element, each argument and the names bound inside, each by its role (review
                // C1: `|x| x - k` and `|x| k - x` are two functions).
                let body = canon(&text, &x, &free, &self.bound);
                let key = FunKey::Apply(b, format!("{} -> {}", sorts.join(" "), self.sort(out)), body);
                let f = match self.funs.iter().find(|(k, _)| *k == key) {
                    Some((_, f)) => f.clone(),
                    None => {
                        let f = self.fresh('f');
                        let r = self.sort(out);
                        let decl = Decl::Fun(format!("(declare-fun {f} ({}) {r})", sorts.join(" ")));
                        self.items.push(Item {
                            names: vec![f.clone()],
                            decl,
                            tag: None,
                        });
                        self.funs.push((key, f.clone()));
                        // What `filter` keeps is not known: a model's choice may not replay
                        // (row 1006).
                        if b == B::ListFilter {
                            let line = format!("filter {}\n", show(self.m, ty));
                            self.builtins.push((f.clone(), line, "filter".into()));
                        }
                        f
                    }
                };
                let sort = self.sort(out);
                let mut args = vec![r.to_string()];
                args.extend(free);
                let v = self.def(&sort, format!("({f} {})", args.join(" ")));
                let m = self.def("Int", format!("(seq.len {v})"));
                if b == B::ListMap {
                    self.fact(format!("(= {m} {n})"), None);
                    let at = format!(
                        "(forall (({i} Int)) (=> {range} (let (({x} {elem})) {})))",
                        lets(&format!("(= (seq.nth {v} {i}) {y})"))
                    );
                    self.fact(at, None);
                } else {
                    self.fact(format!("(<= {m} {n})"), None);
                }
                v
            }
        }
    }

    /// Allowlisted built-in `b` (H95) of receiver `r` and `args` (types `tys`, the receiver's
    /// first), result type `ty`: an uninterpreted function of them, a kio value; first, each way
    /// it stops as an obligation (`split`'s empty separator, `iso_utc` out of range).
    #[allow(clippy::too_many_arguments)]
    fn builtin_fun(
        &mut self,
        fr: &Frame,
        b: Builtin,
        tys: &[Ty],
        r: &str,
        args: &[String],
        ty: &Ty,
        span: Span,
    ) -> String {
        let pc = fr.pc.clone();
        match b {
            Builtin::StrSplit => {
                let goal = self.def("Bool", format!("(not (= {} \"\"))", args[0]));
                self.guard(fr, &pc, goal, (span, span), Stop::Separator);
            }
            Builtin::IntIsoUtc => {
                let (lo, hi) = (int(lang::conv::ISO_MIN_MS), int(lang::conv::ISO_MAX_MS));
                let goal = self.def("Bool", format!("(<= {lo} {r} {hi})"));
                self.guard(fr, &pc, goal, (span, span), Stop::IsoRange);
            }
            _ => {}
        }
        let key = FunKey::Builtin(b, tys.to_vec());
        let new = !self.funs.iter().any(|(k, _)| *k == key);
        let f = self.fun(key, tys, ty, None);
        if new {
            let ps: Vec<String> = tys.iter().map(|t| show(self.m, t)).collect();
            let line = format!("builtin {b:?}({}) -> {}\n", ps.join(", "), show(self.m, ty));
            self.builtins.push((f.clone(), line, crate::method(&format!("{b:?}"))));
        }
        let mut all = vec![r.to_string()];
        all.extend(args.iter().cloned());
        let sort = self.sort(ty);
        let v = self.def(&sort, format!("({f} {})", all.join(" ")));
        if let Some(fact) = self.kind_of(&v, ty) {
            self.always(fact);
        }
        v
    }

    /// The call `g(vals)` (argument types `tys`, result `ty`) at `span` on `fr`'s path: in the body
    /// through `g`'s contract when it has one; else unfolded within the budget, or opaque.
    fn call_fn(&mut self, fr: &Frame, g: FuncId, tys: &[Ty], vals: Vec<String>, ty: &Ty, span: Span) -> String {
        let m = self.m;
        let callee = &m.funcs[g.0 as usize];
        self.called.push(callee.name.clone());
        let body = fr.mode == Mode::Body;
        if body && self.h.callees.contains(&g) {
            return self.call(fr, g, tys, vals, ty, span);
        }
        if let (Mode::Clause(requires, clause), true) = (fr.mode, self.h.through.contains(&g)) {
            return self.clause_call(fr, (requires, clause), g, tys, vals, ty, span);
        }
        let (unfold, why) = match body {
            true => (&self.h.inline, &self.h.opaque_body),
            false => (&self.h.unfold, &self.h.opaque_why),
        };
        let mut why = why.iter().find(|(h, _)| *h == g).map(|(_, r)| r.clone());
        if unfold.contains(&g) {
            if self.spent < BUDGET {
                return self.unfold(fr, g, vals);
            }
            why = Some(Refusal {
                span,
                why: SPENT.to_string(),
                hint: crate::SPENT_HINT.to_string(),
                scope: Scope::Body,
                inner: None,
            });
        }
        if let Some(r) = why.filter(|_| !self.why.iter().any(|(n, _)| *n == callee.name)) {
            self.why.push((callee.name.clone(), r));
        }
        // A body call runs: every later obligation rests on its returning, its result
        // used or not.
        if body {
            let call = callee.name.clone();
            self.event(Assumption::Opaque { call });
        }
        self.apply(g, tys, vals, ty)
    }

    /// `g(vals)` with `g`'s body run at the call in `fr`'s mode (a body's: each operator an O2 of
    /// the caller, then a fact; a clause's: an O4 of the clause), counted against the budget and
    /// recorded, so every obligation after it names `g`'s body.
    fn unfold(&mut self, fr: &Frame, g: FuncId, vals: Vec<String>) -> String {
        self.spent += 1;
        let function = self.m.funcs[g.0 as usize].name.clone();
        self.event(Assumption::Unfold { function });
        let m = self.m;
        let callee = &m.funcs[g.0 as usize];
        let mut env = vec![None; callee.locals.len()];
        for (slot, v) in env.iter_mut().zip(vals) {
            *slot = Some(v);
        }
        let mut h = Frame::new(g, env, fr.mode, fr.pc.clone());
        if let Some(v) = self.block(&mut h, &callee.body) {
            h.rets.push((h.pc.clone(), v));
        }
        self.merge(h.rets, &callee.ret).1
    }

    /// A body call resting on `a`, recorded for every obligation after it.
    fn event(&mut self, a: Assumption) {
        self.events.push((self.group, self.seq, a));
        self.seq += 1;
    }

    /// What a proof assumes of contracted function `g`.
    fn contract(&self, g: FuncId) -> Assumption {
        Assumption::Contract {
            function: self.m.funcs[g.0 as usize].name.clone(),
        }
    }

    /// The term `g(vals)`: an uninterpreted function of the arguments, a kio value. A
    /// callee the body calls is assumed to meet its contract, any other to return.
    fn apply(&mut self, g: FuncId, tys: &[Ty], vals: Vec<String>, ty: &Ty) -> String {
        let tag = if self.h.callees.contains(&g) {
            self.contract(g)
        } else {
            Assumption::Opaque {
                call: self.m.funcs[g.0 as usize].name.clone(),
            }
        };
        let f = self.fun(FunKey::Call(g), tys, ty, Some(tag));
        let sort = self.sort(ty);
        let v = if vals.is_empty() {
            f
        } else {
            self.def(&sort, format!("({f} {})", vals.join(" ")))
        };
        if let Some(fact) = self.kind_of(&v, ty) {
            self.fact_in(Group::Always, fact, None);
        }
        let name = self.m.funcs[g.0 as usize].name.clone();
        self.meaning.insert(v.clone(), Name::Call(name));
        self.real.insert(v.clone());
        v
    }

    /// A body call to contracted `g` (3.4): per `requires` an O1 at the call; then the fact that,
    /// on the call's path, `g`'s `requires` imply its `ensures` of the result. The `requires` are
    /// not facts: without `--contracts` nothing stops a call whose O1 fails, so a later
    /// obligation may use `g`'s `ensures` only where it shows the `requires` itself. `g`'s body is
    /// not read. The checker puts contracts on pure functions only, so `g(vals)` is a function
    /// of its arguments.
    fn call(&mut self, fr: &Frame, g: FuncId, tys: &[Ty], vals: Vec<String>, ty: &Ty, span: Span) -> String {
        let m = self.m;
        let callee = &m.funcs[g.0 as usize];
        let c = callee
            .contract
            .as_ref()
            .expect("the fragment admits contracted callees only");
        let result = self.apply(g, tys, vals.clone(), ty);
        // Inside a loop a call is made from a head state, not from the parameters (H102).
        if fr.pc == "true" && self.depth == 0 {
            self.made.insert(result.clone());
        }
        let mut env = vec![None; callee.locals.len()];
        for (slot, v) in env.iter_mut().zip(vals) {
            *slot = Some(v);
        }
        env[c.result.0 as usize] = Some(result.clone());
        let mut given = fr.pc.clone();
        for (i, cl) in c.requires.iter().enumerate() {
            let mut cf = Frame::new(g, env.clone(), Mode::Callee, fr.pc.clone());
            let goal = self.expr(&mut cf, &cl.cond).expect("a clause has a value");
            let kind = Kind::CallRequires {
                callee: callee.name.clone(),
                index: i as u32,
            };
            self.obligation((kind, Stop::Overflow), (span, span), fr.pc.clone(), goal.clone());
            given = self.and(&given, &goal);
        }
        // After the O1s, which do not rest on it: every later obligation does, its result used or
        // not (H87's status of `g`, refuted included, then shows on them).
        self.event(self.contract(g));
        let mut holds = "true".to_string();
        for cl in &c.ensures {
            let mut cf = Frame::new(g, env.clone(), Mode::Callee, fr.pc.clone());
            let e = self.expr(&mut cf, &cl.cond).expect("a clause has a value");
            holds = self.and(&holds, &e);
        }
        if holds != "true" {
            let tag = self.contract(g);
            let source = Source::Contract {
                callee: callee.name.clone(),
                span,
            };
            self.fact_from(implies(&given, &holds), Some(tag), Some(source));
        }
        result
    }

    /// A call to contracted `g` in clause `clause` (`requires` or not, its index) of the function,
    /// or in what that clause unfolds (H101): the term `g(vals)`, the same a body call denotes;
    /// per `g` `requires` an O4 of the clause on its path to the call, never a fact; then the fact
    /// that, on that path, `g`'s `requires` imply its `ensures`, in `Group::Call`: assumed by that
    /// clause's later obligations and the `Vacuity` query only (a clause has no path in the body,
    /// and `kio run` evaluates no clause), tagged `Contract` so each shows it.
    #[allow(clippy::too_many_arguments)]
    fn clause_call(
        &mut self,
        fr: &Frame,
        (requires, clause): (bool, u32),
        g: FuncId,
        tys: &[Ty],
        vals: Vec<String>,
        ty: &Ty,
        span: Span,
    ) -> String {
        let m = self.m;
        let callee = &m.funcs[g.0 as usize];
        let c = callee.contract.as_ref().expect("`through` holds contracted functions");
        let result = self.apply(g, tys, vals.clone(), ty);
        if self.made.contains(&result) {
            return result;
        }
        // Outside this clause's obligations the term is opaque, for the reason `g` is.
        let why = self.h.opaque_why.iter().find(|(h, _)| *h == g).map(|(_, r)| r.clone());
        if let Some(r) = why.filter(|_| !self.why.iter().any(|(n, _)| *n == callee.name)) {
            self.why.push((callee.name.clone(), r));
        }
        let mut env = vec![None; callee.locals.len()];
        for (slot, v) in env.iter_mut().zip(vals) {
            *slot = Some(v);
        }
        env[c.result.0 as usize] = Some(result.clone());
        let mut given = fr.pc.clone();
        for (i, cl) in c.requires.iter().enumerate() {
            let mut cf = Frame::new(g, env.clone(), Mode::Callee, fr.pc.clone());
            let goal = self.expr(&mut cf, &cl.cond).expect("a clause has a value");
            let kind = Kind::ClauseCallRequires {
                callee: callee.name.clone(),
                index: i as u32,
                requires,
                clause,
            };
            self.obligation((kind, Stop::Overflow), (span, span), fr.pc.clone(), goal.clone());
            given = self.and(&given, &goal);
        }
        let mut holds = "true".to_string();
        for cl in &c.ensures {
            let mut cf = Frame::new(g, env.clone(), Mode::Callee, fr.pc.clone());
            let e = self.expr(&mut cf, &cl.cond).expect("a clause has a value");
            holds = self.and(&holds, &e);
        }
        if holds != "true" {
            let tag = self.contract(g);
            let source = Source::Contract {
                callee: callee.name.clone(),
                span,
            };
            self.push_fact(
                Group::Call(requires, clause),
                implies(&given, &holds),
                Some(tag),
                Some(source),
            );
        }
        result
    }

    /// `Some(v)` of option type `ty` where `found`, else `None`.
    fn option(&mut self, ty: &Ty, found: &str, v: String) -> String {
        let none = self.construct(ty, 0, vec![]);
        let some = self.construct(ty, 1, vec![v]);
        let sort = self.sort(ty);
        self.def(&sort, format!("(ite {found} {some} {none})"))
    }

    fn construct(&mut self, ty: &Ty, i: u32, vals: Vec<String>) -> String {
        let c = self.ctor(ty, i);
        if vals.is_empty() {
            return c;
        }
        let sort = self.sort(ty);
        self.def(&sort, format!("({c} {})", vals.join(" ")))
    }

    /// `a && b` (`and`) or `a || b`: `b` runs only on the path that needs it.
    fn short(&mut self, fr: &mut Frame, a: &Expr, b: &Expr, and: bool) -> Option<String> {
        let x = self.expr(fr, a)?;
        let nx = self.not(&x);
        let (pc0, env0, n0) = (fr.pc.clone(), fr.env.clone(), fr.left);
        let (run, skip) = if and { (&x, &nx) } else { (&nx, &x) };
        let skipped = (self.and(&pc0, skip), env0, Some((!and).to_string()));
        fr.pc = self.and(&pc0, run);
        let v = self.expr(fr, b);
        let ran = (fr.pc.clone(), fr.env.clone(), v);
        let (guards, outs) = if and {
            (vec![x.clone(), nx], vec![ran, skipped])
        } else {
            (vec![x.clone(), nx], vec![skipped, ran])
        };
        self.join(fr, pc0, n0, guards, outs, &Ty::Bool)
    }

    /// Joins the branches `outs` (each its final path, locals and value), taken under `guards`
    /// from path `pc0`, when `n0` returns had been seen before them.
    fn join(
        &mut self,
        fr: &mut Frame,
        pc0: String,
        n0: usize,
        guards: Vec<String>,
        outs: Vec<(String, Vec<Option<String>>, Option<String>)>,
        ty: &Ty,
    ) -> Option<String> {
        let live: Vec<usize> = (0..outs.len()).filter(|&i| outs[i].0 != "false").collect();
        if live.is_empty() {
            fr.pc = "false".into();
            return None;
        }
        let returned = fr.left > n0;
        let conds: Vec<String> = if returned {
            live.iter().map(|&i| outs[i].0.clone()).collect()
        } else {
            live.iter().map(|&i| guards[i].clone()).collect()
        };
        fr.pc = if returned { self.or(&conds) } else { pc0 };
        let m = self.m;
        let locals = &m.funcs[fr.f.0 as usize].locals;
        for k in 0..fr.env.len() {
            let vals: Option<Vec<String>> = live.iter().map(|&i| outs[i].1[k].clone()).collect();
            fr.env[k] = match vals {
                Some(vals) => {
                    let sort = self.sort(&locals[k].ty);
                    Some(self.chain(&conds, &vals, &sort))
                }
                None => None,
            };
        }
        let vals: Vec<String> = live.iter().map(|&i| outs[i].2.clone().expect("a live value")).collect();
        let sort = self.sort(ty);
        Some(self.chain(&conds, &vals, &sort))
    }

    /// Whether `t` of type `ty` matches `p`, and the locals it binds.
    fn pat(&mut self, f: FuncId, p: &Pat, t: &str, ty: &Ty) -> (String, Vec<(lang::ir::LocalId, String)>) {
        match p {
            Pat::Wild => ("true".into(), vec![]),
            Pat::Bind(l) => ("true".into(), vec![(*l, t.to_string())]),
            Pat::Int(i) => (self.def("Bool", format!("(= {t} {})", int(*i))), vec![]),
            Pat::Bool(true) => (t.to_string(), vec![]),
            Pat::Bool(false) => (self.not(t), vec![]),
            Pat::Str(s) => {
                let v = self.lit(s);
                (self.def("Bool", format!("(= {t} {v})")), vec![])
            }
            Pat::Variant(i, ps) => {
                let mut cond = if self.variants(ty).expect("a datatype").len() == 1 {
                    "true".to_string()
                } else {
                    self.is(ty, *i, t)
                };
                let mut binds = Vec::new();
                for (j, sub) in ps.iter().enumerate() {
                    let (x, xty) = self.sel(ty, *i, j, t);
                    let (c, b) = self.pat(f, sub, &x, &xty);
                    cond = self.and(&cond, &c);
                    binds.extend(b);
                }
                (cond, binds)
            }
            Pat::Or(alts) => {
                let mut conds = Vec::new();
                let mut binds = Vec::new();
                for a in alts {
                    let (c, b) = self.pat(f, a, t, ty);
                    conds.push(c);
                    binds.push(b);
                }
                let cond = self.or(&conds);
                let mut out = Vec::new();
                for (l, _) in binds[0].clone() {
                    let vals: Vec<String> = binds
                        .iter()
                        .map(|b| {
                            b.iter()
                                .find(|(x, _)| *x == l)
                                .expect("each alternative binds it")
                                .1
                                .clone()
                        })
                        .collect();
                    let lty = self.m.funcs[f.0 as usize].locals[l.0 as usize].ty.clone();
                    let sort = self.sort(&lty);
                    out.push((l, self.chain(&conds, &vals, &sort)));
                }
                (cond, out)
            }
        }
    }

    // ---- queries

    fn query(&self, function: &str, p: &Pending) -> Obligation {
        let facts = (self.facts.iter())
            .filter(|f| f.group != Group::Always && before((f.group, f.seq), (p.group, p.point)))
            .collect();
        let mut tail = Vec::new();
        if p.path != "true" {
            tail.push(p.path.clone());
        }
        tail.push(format!("(not {})", p.goal));
        let mut events: Vec<Assumption> = (self.events.iter())
            .filter(|(g, seq, _)| before((*g, *seq), (p.group, p.point)))
            .map(|u| u.2.clone())
            .collect();
        // An invariant's own lines hash its text (H102, open_questions 1107), where an O5 states
        // no head fact of it: an edit never leaves them `kept`. Not an assumption of theirs.
        let own = match p.kind {
            Kind::InvariantEntry { r#loop, index }
            | Kind::InvariantKept { r#loop, index }
            | Kind::InvariantStop { r#loop, index } => (self.loops.iter())
                .find(|x| x.number == Some(r#loop))
                .and_then(|x| x.invariants.get(index as usize))
                .map(|(text, _)| Assumption::Invariant {
                    function: function.to_string(),
                    r#loop,
                    index,
                    text: text.clone(),
                }),
            _ => None,
        };
        let stated = (own.as_ref()).is_some_and(|a| {
            (self.facts.iter())
                .filter(|f| before((f.group, f.seq), (p.group, p.point)))
                .any(|f| f.tag.as_ref() == Some(a))
        });
        events.extend(own.clone());
        let mut o = self.assemble(function, p.kind.clone(), p.span, facts, tail, false, &events);
        if let Some(a) = own.filter(|_| !stated) {
            o.assumes.retain(|x| *x != a);
        }
        o.stop = p.stop;
        let facts = (self.facts.iter())
            .filter(|f| f.group != Group::Always && before((f.group, f.seq), (p.group, p.point)))
            .collect();
        o.facts = self
            .assemble(function, p.kind.clone(), p.span, facts, Vec::new(), false, &events)
            .query;
        o.at = p.at;
        o
    }

    /// `Kind::Vacuity` (contracts.md 3.3): every fact an obligation may take on trust, the
    /// `requires` and callees' contracts named, and no goal. `None` when there is no such clause,
    /// as the background facts are satisfiable together.
    fn vacuity(&self, function: &str, span: Span) -> Option<Obligation> {
        if self.facts.iter().all(|f| f.source.is_none()) {
            return None;
        }
        let facts = (self.facts.iter())
            .filter(|f| matches!(f.group, Group::Requires(_)) || f.source.is_some())
            .collect();
        let events: Vec<Assumption> = (self.events.iter())
            .filter(|u| !matches!(u.0, Group::Ensures(_)))
            .map(|u| u.2.clone())
            .collect();
        Some(self.assemble(function, Kind::Vacuity, span, facts, Vec::new(), true, &events))
    }

    /// The query asserting `facts`, the `Always` facts on the names they reach, then `tail`; with
    /// `named`, each fact with a source as `n<k>` for an unsat core. `events`: what the body calls
    /// made before it rest on.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        &self,
        function: &str,
        kind: Kind,
        span: Span,
        facts: Vec<&Fact>,
        tail: Vec<String>,
        named: bool,
        events: &[Assumption],
    ) -> Obligation {
        let mut asserts: Vec<&Fact> = facts;
        let mut tags = Vec::new();
        for f in &asserts {
            tags.extend(f.tag.clone());
        }
        let mut needed: HashSet<String> = HashSet::new();
        for f in &asserts {
            needed.extend(symbols(&f.text).map(String::from));
        }
        for t in &tail {
            needed.extend(symbols(t).map(String::from));
        }
        let mut kept = vec![false; self.items.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (i, it) in self.items.iter().enumerate().rev() {
                if !kept[i] && it.names.iter().any(|n| needed.contains(n)) {
                    kept[i] = true;
                    changed = true;
                    let text = match &it.decl {
                        Decl::Sort => "",
                        Decl::Data(t) | Decl::Fun(t) | Decl::Value(t) => t,
                    };
                    needed.extend(symbols(text).map(String::from));
                }
            }
        }
        // A fact true wherever its names exist, when they are in the query.
        for f in self.facts.iter().filter(|f| f.group == Group::Always) {
            if symbols(&f.text).all(|s| needed.contains(s)) {
                asserts.push(f);
            }
        }
        asserts.sort_by_key(|f| f.seq);

        let mut text = String::from(HEADER);
        if named {
            text.push_str("(set-option :produce-unsat-cores true)\n");
        }
        let kept: Vec<&Item> = self
            .items
            .iter()
            .zip(&kept)
            .filter(|(_, k)| **k)
            .map(|(i, _)| i)
            .collect();
        for it in &kept {
            if let Decl::Sort = it.decl {
                text.push_str(&format!("(declare-sort {} 0)\n", it.names[0]));
            }
        }
        let data: Vec<(&String, &String)> = kept
            .iter()
            .filter_map(|it| match &it.decl {
                Decl::Data(d) => Some((&it.names[0], d)),
                _ => None,
            })
            .collect();
        if !data.is_empty() {
            let heads: Vec<String> = data.iter().map(|(s, _)| format!("({s} 0)")).collect();
            let bodies: Vec<&str> = data.iter().map(|(_, d)| d.as_str()).collect();
            text.push_str(&format!(
                "(declare-datatypes ({}) ({}))\n",
                heads.join(" "),
                bodies.join(" ")
            ));
        }
        for it in &kept {
            if let Decl::Fun(t) = &it.decl {
                text.push_str(t);
                text.push('\n');
            }
        }
        for it in &kept {
            if let Decl::Value(t) = &it.decl {
                text.push_str(t);
                text.push('\n');
            }
        }
        let mut blame = Vec::new();
        for f in &asserts {
            match &f.source {
                Some(src) if named => {
                    text.push_str(&format!("(assert (! {} :named n{}))\n", f.text, blame.len()));
                    blame.push(src.clone());
                }
                _ => text.push_str(&format!("(assert {})\n", f.text)),
            }
        }
        for t in &tail {
            text.push_str(&format!("(assert {t})\n"));
        }
        text.push_str("(check-sat)\n");
        let (query, renamed) = rename(&text);
        let names = (renamed.into_iter())
            .filter_map(|(old, new)| Some((new, self.meaning.get(&old)?.clone())))
            .collect();

        let mut assumes = Vec::new();
        for t in kept
            .iter()
            .filter_map(|it| it.tag.clone())
            .chain(tags)
            .chain(events.iter().cloned())
        {
            if !assumes.contains(&t) {
                assumes.push(t);
            }
        }
        // A term whose contract the query states is not also opaque (H101: a clause call's).
        let stated: Vec<Assumption> = assumes.clone();
        assumes.retain(|a| match a {
            Assumption::Opaque { call } => !stated.contains(&Assumption::Contract { function: call.clone() }),
            _ => true,
        });
        let why = (assumes.iter())
            .filter_map(|a| match a {
                Assumption::Opaque { call } => self.why.iter().find(|(n, _)| n == call).cloned(),
                _ => None,
            })
            .collect();
        let mut bytes = b"kio-vc 5\n".to_vec();
        for a in &assumes {
            bytes.extend_from_slice(identity(self.m, a).as_bytes());
        }
        // Each built-in the query applies, by name: two of one signature are one query text.
        let mut builtins = Vec::new();
        for it in &kept {
            if let Some((_, line, name)) = self.builtins.iter().find(|(f, ..)| *f == it.names[0]) {
                bytes.extend_from_slice(line.as_bytes());
                if !builtins.contains(name) {
                    builtins.push(name.clone());
                }
            }
        }
        bytes.push(b'\n');
        bytes.extend_from_slice(query.as_bytes());
        Obligation {
            function: function.to_string(),
            kind,
            stop: Stop::Overflow,
            span,
            at: span,
            facts: String::new(),
            assumes,
            why,
            blame,
            builtins,
            hash: sha256(&bytes),
            query,
            names,
        }
    }
}

/// An assumption's line in the hash: what it trusts, the function's name and signature. The
/// query states a callee's contract and an opaque call's arguments, never which function they
/// belong to, so swapping one opaque helper for another of the same shape changes only this. An
/// unfolded function's line is its name and its body's hash, so any edit of the body changes it
/// (review never shows `kept` across one).
pub fn identity(m: &Module, a: &Assumption) -> String {
    let (what, name) = match a {
        Assumption::Contract { function } => ("contract", function),
        Assumption::Opaque { call } => ("opaque", call),
        Assumption::Invariant {
            function,
            r#loop,
            index,
            text,
        } => return format!("invariant {function} {}.{} {text}\n", r#loop, index + 1),
        Assumption::Unfold { function } => {
            let body = (m.funcs.iter())
                .find(|g| g.name == *function)
                .map_or(String::new(), |g| body_text(m, &g.body));
            let h: String = sha256(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            return format!("unfold {function} {h}\n");
        }
    };
    let sig = match m.funcs.iter().find(|g| g.name == *name) {
        Some(g) => {
            let ps: Vec<String> = g.locals[..g.params as usize].iter().map(|l| show(m, &l.ty)).collect();
            format!("({}) -> {}", ps.join(", "), show(m, &g.ret))
        }
        None => String::new(),
    };
    format!("{what} {name}{sig}\n")
}

/// A lowered body's debug text, without its spans (moving a function in its file is no edit of
/// it) and with each function, struct, enum and capability id replaced by its name (ids shift as
/// declarations are added). A `LocalId` stays: it is the body's own, and names repeat under
/// shadowing.
fn body_text(m: &Module, b: &Block) -> String {
    let text = format!("{b:?}");
    let name = |kind: &str, n: usize| -> Option<String> {
        match kind {
            "FuncId(" => m.funcs.get(n).map(|g| g.name.clone()),
            "StructId(" => m.structs.get(n).map(|d| d.name.clone()),
            "EnumId(" => m.enums.get(n).map(|d| d.name.clone()),
            _ => m.caps.get(n).map(|d| d.name.clone()),
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    loop {
        let found = ["Span {", "FuncId(", "StructId(", "EnumId(", "CapId("]
            .into_iter()
            .filter_map(|k| rest.find(k).map(|i| (i, k)))
            .min();
        let Some((i, kind)) = found else {
            break;
        };
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if kind == "Span {" {
            let end = rest.find('}').map_or(rest.len(), |j| j + 1);
            out.push_str("Span");
            rest = &rest[end..];
        } else {
            let end = rest.find(')').map_or(rest.len(), |j| j + 1);
            let n: Option<usize> = rest[kind.len()..end - 1].parse().ok();
            match n.and_then(|n| name(kind, n)) {
                Some(x) => out.push_str(&format!("{kind}{x})")),
                None => out.push_str(&rest[..end]),
            }
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

/// A term's head and operands, each a name, an atom or a parenthesized term: `(ite b p q)` is
/// `[ite, b, p, q]`; a bare name is itself alone.
fn parts(t: &str) -> Vec<String> {
    let Some(inner) = t.strip_prefix('(').and_then(|t| t.strip_suffix(')')) else {
        return vec![t.to_string()];
    };
    let (mut out, mut depth, mut cur) = (Vec::new(), 0, String::new());
    for ch in inner.chars() {
        match ch {
            ' ' if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn int(i: i64) -> String {
    if i < 0 {
        format!("(- {})", (i as i128).unsigned_abs())
    } else {
        i.to_string()
    }
}

fn range(v: &str) -> String {
    format!("(<= {MIN} {v} {MAX})")
}

fn implies(pc: &str, t: &str) -> String {
    if pc == "true" {
        t.to_string()
    } else {
        format!("(=> {pc} {t})")
    }
}

/// `text`, a closure body's term at element `x`, with each name replaced by its role: `x` by `#x`,
/// the value passed as argument `k` (`free[k]`) by `#ak`, and every other name bound inside it
/// (a let, an inner quantifier's) by `#bk`, `k` counting from 0 in order of first appearance. Two
/// bodies with one text are one function of the element and the arguments, whichever names their
/// encodings drew.
fn canon(text: &str, x: &str, free: &[String], bound: &HashSet<String>) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('@') {
        out.push_str(&rest[..i]);
        let end = rest[i + 1..]
            .find(|c: char| c == '(' || c == ')' || c.is_whitespace())
            .map_or(rest.len(), |j| i + 1 + j);
        let tok = &rest[i..end];
        if tok == x {
            out.push_str("#x");
        } else if let Some(k) = free.iter().position(|f| f == tok) {
            out.push_str(&format!("#a{k}"));
        } else if bound.contains(tok) {
            let k = seen.iter().position(|t| *t == tok).unwrap_or_else(|| {
                seen.push(tok);
                seen.len() - 1
            });
            out.push_str(&format!("#b{k}"));
        } else {
            out.push_str(tok);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The generated names in `text`.
fn symbols(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c == '(' || c == ')' || c.is_whitespace())
        .filter(|t| t.starts_with('@'))
}

/// `text` with each generated name `@<class><n>` renamed `<class><k>`, `k` counting each class
/// from 0 in order of first appearance; and each rename, in that order.
fn rename(text: &str) -> (String, Vec<(String, String)>) {
    let mut map: HashMap<&str, String> = HashMap::new();
    let mut order = Vec::new();
    let mut counts: HashMap<char, u32> = HashMap::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('@') {
        out.push_str(&rest[..i]);
        let end = rest[i + 1..]
            .find(|c: char| c == '(' || c == ')' || c.is_whitespace())
            .map_or(rest.len(), |j| i + 1 + j);
        let tok = &rest[i..end];
        let name = map.entry(tok).or_insert_with(|| {
            let class = tok[1..].chars().next().expect("a class");
            let n = counts.entry(class).or_insert(0);
            *n += 1;
            order.push((tok.to_string(), format!("{class}{}", *n - 1)));
            format!("{class}{}", *n - 1)
        });
        out.push_str(name);
        rest = &rest[end..];
    }
    out.push_str(rest);
    (out, order)
}

/// A loop of a function's body (H102): the statement's span, its number `L` when it carries an
/// invariant (1-based in source order of the keyword, an outer loop before its inner ones, as
/// L58 names it), and each invariant's text and attribute span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loop {
    pub span: Span,
    pub number: Option<u32>,
    pub invariants: Vec<(String, Span)>,
}

/// Every loop in `f`'s own body (not a closure's), in source order, outer before inner.
pub fn loops(m: &Module, f: FuncId) -> Vec<Loop> {
    let mut out: Vec<Loop> = Vec::new();
    let mut n = 0;
    visit_block(&m.funcs[f.0 as usize].body, &mut |x| {
        let Node::Stmt(s) = x else { return };
        let invs: &[Clause] = match &s.kind {
            StmtKind::While(.., invs) | StmtKind::ForRange(.., invs) => invs,
            StmtKind::Loop(_) | StmtKind::ForList(..) => &[],
            _ => return,
        };
        let number = (!invs.is_empty()).then(|| {
            n += 1;
            n
        });
        let invariants = invs.iter().map(|c| (c.text.clone(), c.span)).collect();
        out.push(Loop {
            span: s.span,
            number,
            invariants,
        });
    });
    out
}

/// A local's value at a loop's head.
fn head_name(local: &str, at: Span) -> Name {
    Name::Head {
        local: local.to_string(),
        at,
    }
}

/// The locals loop `s` assigns (open_questions 1076): the root of each assignment and of each
/// mutating method's receiver, in its condition and body, nested loops included, closures (other
/// functions) not; those declared inside it left out (each iteration sets them first). Sorted.
fn assigned(s: &Stmt) -> Vec<LocalId> {
    let (mut set, mut inside) = (Vec::new(), Vec::new());
    let mut note = |x: Node| match x {
        Node::Stmt(st) => match &st.kind {
            StmtKind::Assign(p, ..) => set.push(p.root),
            StmtKind::Let(l, _) | StmtKind::ForRange(l, ..) | StmtKind::ForList(l, ..) => inside.push(*l),
            _ => {}
        },
        Node::Expr(e) => match &e.kind {
            ExprKind::Mutate(p, ..) => set.push(p.root),
            ExprKind::Match(_, arms) => {
                for a in arms {
                    pat_locals(&a.pat, &mut inside);
                }
            }
            _ => {}
        },
    };
    match &s.kind {
        StmtKind::While(c, b, _) => {
            visit_expr(c, &mut note);
            visit_block(b, &mut note);
        }
        StmtKind::ForRange(_, _, _, b, _) | StmtKind::ForList(_, _, b) | StmtKind::Loop(b) => visit_block(b, &mut note),
        _ => unreachable!("a loop"),
    }
    set.retain(|l| !inside.contains(l));
    set.sort_by_key(|l| l.0);
    set.dedup();
    set
}

fn pat_locals(p: &Pat, out: &mut Vec<LocalId>) {
    match p {
        Pat::Bind(l) => out.push(*l),
        Pat::Variant(_, ps) | Pat::Or(ps) => ps.iter().for_each(|q| pat_locals(q, out)),
        _ => {}
    }
}

/// What `visit_block` visits.
enum Node<'a> {
    Stmt(&'a Stmt),
    Expr(&'a Expr),
}

/// Calls `visit` on each statement and expression of `b`, outer before inner, in source order;
/// a closure's body is another function's, not visited. A loop's invariants are visited before
/// its body.
fn visit_block<'a>(b: &'a Block, visit: &mut dyn FnMut(Node<'a>)) {
    for s in &b.stmts {
        visit(Node::Stmt(s));
        match &s.kind {
            StmtKind::Let(_, e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => visit_expr(e, visit),
            StmtKind::Assign(p, _, e) => {
                for step in &p.steps {
                    if let PlaceStep::Index(i, _) = step {
                        visit_expr(i, visit);
                    }
                }
                visit_expr(e, visit);
            }
            StmtKind::While(c, body, invs) => {
                invs.iter().for_each(|v| visit_expr(&v.cond, visit));
                visit_expr(c, visit);
                visit_block(body, visit);
            }
            StmtKind::ForRange(_, a, z, body, invs) => {
                visit_expr(a, visit);
                visit_expr(z, visit);
                invs.iter().for_each(|v| visit_expr(&v.cond, visit));
                visit_block(body, visit);
            }
            StmtKind::ForList(_, xs, body) => {
                visit_expr(xs, visit);
                visit_block(body, visit);
            }
            StmtKind::Loop(body) => visit_block(body, visit),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &b.tail {
        visit_expr(t, visit);
    }
}

fn visit_expr<'a>(e: &'a Expr, visit: &mut dyn FnMut(Node<'a>)) {
    visit(Node::Expr(e));
    let all = |xs: &'a [Expr], visit: &mut dyn FnMut(Node<'a>)| xs.iter().for_each(|x| visit_expr(x, visit));
    match &e.kind {
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => visit_expr(x, visit),
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            visit_expr(a, visit);
            visit_expr(b, visit);
        }
        ExprKind::If(c, then, els) => {
            visit_expr(c, visit);
            visit_block(then, visit);
            if let Some(x) = els {
                visit_expr(x, visit);
            }
        }
        ExprKind::Block(b) => visit_block(b, visit),
        ExprKind::Call(_, xs) | ExprKind::CapCall(_, _, xs) | ExprKind::List(xs) | ExprKind::Variant(_, _, xs) => {
            all(xs, visit)
        }
        ExprKind::CallValue(c, xs) | ExprKind::Builtin(_, c, xs) => {
            visit_expr(c, visit);
            all(xs, visit);
        }
        ExprKind::Mutate(p, _, xs) => {
            for step in &p.steps {
                if let PlaceStep::Index(i, _) = step {
                    visit_expr(i, visit);
                }
            }
            all(xs, visit);
        }
        ExprKind::StructLit(_, fs) => fs.iter().for_each(|(_, x)| visit_expr(x, visit)),
        ExprKind::Match(x, arms) => {
            visit_expr(x, visit);
            arms.iter().for_each(|a| visit_expr(&a.body, visit));
        }
        ExprKind::Contract(c) => visit_expr(&c.cond, visit),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Unit
        | ExprKind::Local(_)
        | ExprKind::FnRef(_)
        | ExprKind::Closure(..)
        | ExprKind::MapNew => {}
    }
}
