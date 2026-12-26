//! Proofs of contracts (contracts.md, stages 3-4). This module decides the fragment (3.1, H78):
//! whether one contracted function of the lowered IR, its body and its clauses, uses only forms a
//! proof can state. Every form outside it is a `Refusal` with its span, why, fix and scope. A call
//! in the body to a contracted function is used through its contract (3.4, H82): the callee's
//! clauses must be in the fragment, its body is never read. A call to an uncontracted function
//! (H93) is unfolded when its body is in the fragment and it does not recurse, else opaque. A
//! function named in its own clause at other arguments than its parameters is unfolded there
//! (H98), never read through its own contract.

use lang::ir::BinOp::*;
use lang::ir::{Block, Builtin, Expr, ExprKind, FuncId, LocalId, Module, Mut, PlaceStep, Stmt, StmtKind, Ty, UnOp};
use lang::Span;

mod solver;
mod vc;
pub use solver::{
    find, pinned_sha256, rlimit, run, run_capped, solve, unpinned, version, Answer, Run, Solver, Strategy, FIND_HINT,
    OUT_OF_MEMORY, WALL,
};
pub use vc::{identity, loops, obligations, Assumption, Kind, Loop, Name, Obligation, Source, Stop};

/// A form outside the fragment: where, why (the form, then the reason), the fix, and the part of
/// the function it is in, which decides what it blocks (open_questions 972).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub span: Span,
    pub why: String,
    pub hint: String,
    pub scope: Scope,
    /// Where the form is, when it is in a called function's clause: the refusal sits at the call.
    pub inner: Option<Span>,
}

/// Where a refusal is: the body (a called contract's clauses included) or a `requires` makes every
/// obligation of the function unknown; an `ensures` (0-based) only its own O3 and O4s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Body,
    Requires(u32),
    Ensures(u32),
}

/// The program functions a proof of `f` reads. A clause call (in `f`'s clauses, its callees'
/// clauses, or a helper they unfold) is to a helper unfolded when its body is in the fragment
/// (its own calls classified by the same rule), else opaque; a contracted function the body calls
/// is opaque in a callee's clause, the same term. In `f`'s own clauses (and what they unfold) a
/// call to contracted `g != f` is read through `g`'s contract (`through`, H101) when `g`'s clauses
/// are in the fragment and do not reach `f`; elsewhere it is classified as any helper. A body
/// call is through the callee's contract (`callees`), or to an uncontracted function unfolded
/// (`inline`: its body in the fragment, its contracted calls through their contracts, its other
/// calls by this rule) or opaque (`opaque_body`). Each opaque function with the first refusal that
/// kept it so. Every list in first-use order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Helpers {
    pub unfold: Vec<FuncId>,
    pub opaque: Vec<FuncId>,
    /// Why each of `opaque` that is not in `callees` is opaque.
    pub opaque_why: Vec<(FuncId, Refusal)>,
    pub callees: Vec<FuncId>,
    pub inline: Vec<FuncId>,
    pub opaque_body: Vec<(FuncId, Refusal)>,
    /// The contracted functions a call in `f`'s clauses reads through their contracts (H101).
    pub through: Vec<FuncId>,
}

// 3.1's refusal table: each row's reason and hint, as written there.
/// A loop in a helper a body or clause unfolds (H102): the proved function's own loops are encoded.
const LOOP: (&str, &str) = (
    "a loop in a function the proof unfolds: its invariant would be proved at every call",
    "give the function a contract, so callers read that, or keep it tested",
);
/// A loop written in a contract clause or an invariant (H102).
const CLAUSE_LOOP: (&str, &str) = (
    "a loop inside a contract clause",
    "move it into a function the clause calls",
);
/// A loop in a closure the body applies (H102, open_questions): inlined where it is applied.
const CLOSURE_LOOP: (&str, &str) = (
    "a loop in a closure: the proof reads a closure's body where it is applied",
    "move the loop into the function's body, or into a helper with a contract",
);
const RECURSION: (&str, &str) = (
    "the proof would assume what it proves",
    "keep the function `tested`; give it an `ensures` its callers can use (stage 4), or move the loop into a contracted helper",
);
const ARITH: (&str, &str) = (
    "not encoded yet (powers, shifts, bitwise and checked operations)",
    "rewrite with `+ - * / %` and comparisons, or keep the function tested",
);
const FLOAT_EQ: (&str, &str) = (
    "`NaN != NaN`; `Map`'s `==` ignores order while its iteration does not, so `==` is not equality to a solver",
    "keep it tested; compare the fields that matter",
);
const CONTENTS: (&str, &str) = (
    "contents are not in the fragment",
    "move the text work into a contracted helper and use its `ensures`",
);
const FIRST: (&str, &str) = (
    "not in the first fragment",
    "pass a closure or function only to `map`, `and_then`, `map_err` or `unwrap_or_else` on an `Option` or `Result`, or to `map`, `filter`, `all` or `any` on a `List` (`all`, `any` on `Bytes`); keep other uses in tested helpers",
);
/// A built-in outside H95's allowlist (contracts.md W.2, W3).
const BUILTIN: (&str, &str) = (
    "not among the built-ins a proof reads",
    "keep it in a tested helper whose `ensures` states what the function needs; the built-ins a proof reads are W3's list in contracts.md \"Widening the fragment\" W.2",
);
const SELF_CLAUSE: &str = "the clause restates the function it specifies";
const EMPTY: &str = "a type with no values is not a solver sort, and a proof over it says nothing";
/// A form neither table names (a capability call, `assert`, a conversion such as `to_str`).
const OTHER: (&str, &str) = (
    "not in the first fragment",
    "keep the function `tested`, or do this in a helper whose `ensures` states what the function needs",
);
/// A closure over a list of unknown length runs under a quantifier (H97): it may not call a
/// function, and under `all` or `any`, which may stop before an element, may not stop.
pub(crate) const QUANT: (&str, &str) = (
    "an element's call or stop under a quantifier is not an obligation a proof can pin",
    "give the list a known length (a literal or `push`es), or keep the closure to comparisons, `&&`, `||` and built-ins that cannot stop; else keep the function `tested`",
);
/// An `ensures` of a function no path of which returns (H102): it holds of no run.
pub const NEVER_RETURNS: (&str, &str) = (
    "no run returns: every path through the body loops forever or stops, so the clause says nothing (fuel bounds the loop)",
    "a loop with no `break` or `return` never ends: add one, or keep the function `tested`",
);
/// Unfolded calls per function, chains and repeats counted (open_questions 973).
pub const BUDGET: u32 = 256;
/// Why a call past the budget is opaque.
pub const SPENT: &str = "the unfold budget of 256 calls is spent";
pub(crate) const SPENT_HINT: &str =
    "give a helper on the chain an `ensures` stating what the caller needs, so the proof stops there";

/// Whether function `f`, its body, its clauses and the helpers its clauses call, is in the
/// fragment: `Err` holds every refusal, in source order.
pub fn fragment(m: &Module, f: FuncId) -> Result<(), Vec<Refusal>> {
    helpers(m, f).map(|_| ())
}

/// `fragment`, and on success the functions a proof of `f` reads.
pub fn helpers(m: &Module, f: FuncId) -> Result<Helpers, Vec<Refusal>> {
    let (h, rs) = walk(m, f);
    if rs.is_empty() {
        Ok(h)
    } else {
        Err(rs)
    }
}

/// The functions a proof of `f` reads, and every refusal in source order.
pub(crate) fn walk(m: &Module, f: FuncId) -> (Helpers, Vec<Refusal>) {
    let func = &m.funcs[f.0 as usize];
    let mut c = Classify {
        m,
        f,
        out: Helpers::default(),
        body: Vec::new(),
        clause: Vec::new(),
        contracts: Vec::new(),
        theirs: Vec::new(),
    };
    let mut w = Walk::new(m, f, false, Scope::Body);
    w.top = true;
    w.locals(f);
    w.block(&func.body);
    let mut out = std::mem::take(&mut w.out);
    // Each callee's clauses, which the proof states of its arguments: in the fragment, and their
    // helpers unfolded or opaque as `f`'s own.
    for (g, _) in &w.callees {
        out.extend(c.contracted(*g));
    }
    for (g, _) in &w.plain {
        c.body(*g);
    }
    // A call in an invariant (H102) is a clause's: unfolded or opaque, never `f` or a function
    // that reaches it.
    for (g, span) in std::mem::take(&mut w.inv_calls) {
        if g == f || reaches(m, g, f) {
            let name = &m.funcs[g.0 as usize].name;
            let form = match g == f {
                true => format!("a call to `{name}` in its own invariant"),
                false => format!("a call to `{name}` in an invariant, which calls `{}`", func.name),
            };
            out.push(Refusal {
                span,
                why: format!("{form}: {}", RECURSION.0),
                hint: format!(
                    "state the math in the invariant, or in a helper that does not call `{}`",
                    func.name
                ),
                scope: Scope::Body,
                inner: None,
            });
        } else {
            c.clause(g);
        }
    }
    let mut calls = Vec::new();
    let mut selfs = Vec::new();
    if let Some(k) = &func.contract {
        let clauses = (k.requires.iter().enumerate()).map(|(i, cl)| (Scope::Requires(i as u32), cl));
        let clauses = clauses.chain((k.ensures.iter().enumerate()).map(|(i, cl)| (Scope::Ensures(i as u32), cl)));
        for (scope, cl) in clauses {
            let mut w = Walk::new(m, f, true, scope);
            w.expr(&cl.cond);
            out.append(&mut w.out);
            selfs.append(&mut w.selfs);
            calls.extend(w.calls.into_iter().map(|(g, span)| (g, span, scope)));
        }
    }
    for (g, span, scope) in calls {
        let name = &m.funcs[g.0 as usize].name;
        let form = if g == f {
            // H98 (W5): at other arguments than its parameters `f` is unfolded there when its
            // body can be; never read through its own contract.
            let why = match selfs.contains(&span) {
                true => Some(String::new()),
                false => c.unfolds(f).map(|r| format!(" (its body has {r})")),
            };
            match why {
                Some(r) => format!("a call to `{name}` in its own clause{r}"),
                None => continue,
            }
        } else if !c.out.callees.contains(&g) && reaches(m, g, f) {
            format!("a call to `{name}`, which calls `{}`", func.name)
        } else {
            c.clause(g);
            // H101: an opaque `g`'s contract, read at the call, would read `f` through itself.
            if c.out.unfold.contains(&g) || !c.names(g) {
                continue;
            }
            format!("a call to `{name}`, whose contract names `{}`", func.name)
        };
        let hint = format!(
            "state the math in the clause, or in a helper that does not call `{}`",
            func.name
        );
        out.push(Refusal {
            span,
            why: format!("{form}: {SELF_CLAUSE}"),
            hint,
            scope,
            inner: None,
        });
    }
    // The helpers of the callees' clauses (a callee's own proof checks they do not call it back).
    let mut i = 0;
    while i < c.theirs.len() {
        c.clause(c.theirs[i]);
        i += 1;
    }
    out.sort_by_key(|r| (r.span.file, r.span.start, r.span.end));
    out.dedup();
    (c.out, out)
}

/// Decides, once per function, whether a proof unfolds it or treats it as opaque.
struct Classify<'a> {
    m: &'a Module,
    /// The function proved.
    f: FuncId,
    out: Helpers,
    /// Each uncontracted function a body reaches: why it is opaque, `None` when unfolded.
    body: Vec<(FuncId, Option<Refusal>)>,
    /// Each function a clause reaches, likewise.
    clause: Vec<(FuncId, Option<Refusal>)>,
    /// Each contracted function's clause refusals and clause calls.
    contracts: Vec<(FuncId, Vec<Refusal>, Vec<FuncId>)>,
    /// The functions the callees' clauses call.
    theirs: Vec<FuncId>,
}

impl Classify<'_> {
    /// The refusals in contracted `g`'s clauses, and its clause calls, walked once.
    fn clauses(&mut self, g: FuncId) -> (Vec<Refusal>, Vec<FuncId>) {
        if let Some((_, rs, calls)) = self.contracts.iter().find(|(h, ..)| *h == g) {
            return (rs.clone(), calls.clone());
        }
        let mut w = Walk::new(self.m, g, true, Scope::Body);
        w.locals(g);
        if let Some(k) = &self.m.funcs[g.0 as usize].contract {
            for cl in k.requires.iter().chain(&k.ensures) {
                w.expr(&cl.cond);
            }
        }
        let calls: Vec<FuncId> = w.calls.iter().map(|(h, _)| *h).collect();
        self.contracts.push((g, w.out.clone(), calls.clone()));
        (w.out, calls)
    }

    /// Contracted `g`, called from a body the proof reads: one of `callees`; its clause refusals.
    fn contracted(&mut self, g: FuncId) -> Vec<Refusal> {
        let (rs, calls) = self.clauses(g);
        if !self.out.callees.contains(&g) {
            self.out.callees.push(g);
            self.theirs.extend(calls);
        }
        rs
    }

    /// Uncontracted `g`, called from a body: unfolded, or opaque with the first refusal in its
    /// body (or in the clauses of a contracted function it calls).
    fn body(&mut self, g: FuncId) {
        if self.body.iter().any(|(h, _)| *h == g) {
            return;
        }
        let w = walk_body(self.m, g);
        let mut why = w.out.first().cloned();
        for (c, span) in &w.callees {
            if why.is_none() {
                // At the call, naming the callee and the form in its clause.
                why = self.clauses(*c).0.into_iter().next().map(|r| {
                    let form = r.why.split_once(": ").map_or(r.why.as_str(), |(f, _)| f);
                    let name = &self.m.funcs[c.0 as usize].name;
                    Refusal {
                        span: *span,
                        why: format!("calls `{name}`, whose clause has {form}: {}", r.why),
                        hint: format!("keep `{name}`'s clauses in the fragment, or give the caller a contract"),
                        scope: Scope::Body,
                        inner: Some(r.inner.unwrap_or(r.span)),
                    }
                });
            }
        }
        self.body.push((g, why.clone()));
        match why {
            Some(r) => self.out.opaque_body.push((g, r)),
            None => {
                self.out.inline.push(g);
                for (c, _) in &w.callees {
                    self.contracted(*c);
                }
                for (h, _) in &w.plain {
                    self.body(*h);
                }
            }
        }
    }

    /// Whether contracted `f`, called in its own clause at other arguments (H98), is unfolded there
    /// as a clause helper: `None` when it is (its body in the fragment; a contracted call in it
    /// read through the callee's contract, H101, never `f`'s own); else the form that keeps it
    /// from it. Never opaque: the call is then refused.
    fn unfolds(&mut self, f: FuncId) -> Option<String> {
        let w = walk_body(self.m, f);
        let form = |r: &Refusal| r.why.split_once(": ").map_or(r.why.clone(), |(f, _)| f.to_string());
        let why = w.out.first().map(form);
        if why.is_none() {
            self.clause(f);
        }
        why
    }

    /// Opaque `g`, when contracted (not `f`), its clauses in the fragment and not reaching `f`:
    /// read through its contract in `f`'s clauses (H101). An unfolded body says more than a
    /// contract, so a `g` that unfolds stays so.
    fn through(&mut self, g: FuncId) {
        if g == self.f || self.m.funcs[g.0 as usize].contract.is_none() {
            return;
        }
        let (rs, calls) = self.clauses(g);
        if rs.is_empty() && !self.names(g) {
            self.out.through.push(g);
            self.theirs.extend(calls);
        }
    }

    /// Whether contracted `g`'s clauses call `f`, or a function whose body reaches it (H101).
    fn names(&mut self, g: FuncId) -> bool {
        if self.m.funcs[g.0 as usize].contract.is_none() {
            return false;
        }
        let (_, calls) = self.clauses(g);
        calls.iter().any(|&c| c == self.f || reaches(self.m, c, self.f))
    }

    /// `g`, called from a clause: opaque when the body calls it through its contract; else
    /// unfolded, or opaque with the first refusal in its body; an unfolded body's calls classified
    /// by this rule. A contracted `g != f` left opaque, whose clauses are in the fragment and do
    /// not reach `f`, is also one of `through`: read so in `f`'s clauses (H101), its clauses'
    /// calls classified in turn; opaque in a callee's clause, as before.
    fn clause(&mut self, g: FuncId) {
        if self.clause.iter().any(|(h, _)| *h == g) {
            return;
        }
        if self.out.callees.contains(&g) {
            self.clause.push((g, None));
            self.out.opaque.push(g);
            self.through(g);
            return;
        }
        let w = walk_body(self.m, g);
        let why = w.out.first().cloned();
        self.clause.push((g, why.clone()));
        match why {
            Some(r) => {
                self.out.opaque.push(g);
                self.out.opaque_why.push((g, r));
                self.through(g);
            }
            None => {
                self.out.unfold.push(g);
                for (h, _) in w.plain.iter().chain(&w.callees) {
                    self.clause(*h);
                }
            }
        }
    }
}

/// `g`'s body walked by the body rules, its refusals in source order.
fn walk_body(m: &Module, g: FuncId) -> Walk<'_> {
    let mut w = Walk::new(m, g, false, Scope::Body);
    w.locals(g);
    w.block(&m.funcs[g.0 as usize].body);
    w.out.sort_by_key(|r| (r.span.file, r.span.start, r.span.end));
    w
}

struct Walk<'a> {
    m: &'a Module,
    f: FuncId,
    /// Walking a clause: calls are collected in `calls` (unfolded or opaque), not refused.
    clause: bool,
    /// Walking the proved function's own body (H102): its loops are encoded, a helper's refused.
    top: bool,
    /// The calls in the body's invariants, each a clause call (H102).
    inv_calls: Vec<(FuncId, Span)>,
    /// The expressions walked read `f`'s own locals (not a closure's).
    own: bool,
    /// Each call to `f` in its own clause at exactly its parameters, in order (H98): refused.
    selfs: Vec<Span>,
    /// Where the refusals are.
    scope: Scope,
    calls: Vec<(FuncId, Span)>,
    /// The contracted functions the body calls, each once, at its first call.
    callees: Vec<(FuncId, Span)>,
    /// The uncontracted functions the body calls (unfolded or opaque), at each call.
    plain: Vec<(FuncId, Span)>,
    /// Each `let` local bound to a closure or function value (H95): usable as a combinator's
    /// argument only.
    fns: Vec<(LocalId, Expr)>,
    out: Vec<Refusal>,
}

impl<'a> Walk<'a> {
    fn new(m: &'a Module, f: FuncId, clause: bool, scope: Scope) -> Self {
        Walk {
            m,
            f,
            clause,
            top: false,
            inv_calls: Vec::new(),
            own: true,
            selfs: Vec::new(),
            scope,
            calls: Vec::new(),
            callees: Vec::new(),
            plain: Vec::new(),
            fns: Vec::new(),
            out: Vec::new(),
        }
    }

    fn push(&mut self, span: Span, why: String, hint: String) {
        let scope = self.scope;
        let inner = None;
        self.out.push(Refusal {
            span,
            why,
            hint,
            scope,
            inner,
        });
    }

    fn refuse(&mut self, span: Span, form: impl std::fmt::Display, (why, hint): (&str, &str)) {
        self.push(span, format!("{form}: {why}"), hint.to_string());
    }

    /// `g`'s locals (its parameters first) and return type, each refused when it holds a type
    /// with no values.
    fn locals(&mut self, g: FuncId) {
        let func = &self.m.funcs[g.0 as usize];
        for l in &func.locals {
            self.empty(&l.ty, l.span);
        }
        self.empty(&func.ret, func.span);
    }

    /// Refuses `t` at `span` when it holds `!` or an enum with no variants (contracts.md 3.1).
    fn empty(&mut self, t: &Ty, span: Span) {
        if let Some(held) = void(self.m, t, &mut Vec::new()) {
            let ty = show(self.m, t);
            let form = if held == ty {
                format!("`{ty}`")
            } else {
                format!("`{ty}`, which holds `{held}`")
            };
            let hint = format!("give `{held}` a variant, or keep the function `tested`");
            self.push(span, format!("{form}: {EMPTY}"), hint);
        }
    }

    fn block(&mut self, b: &Block) {
        for s in &b.stmts {
            self.stmt(s);
        }
        if let Some(t) = &b.tail {
            self.expr(t);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            // A closure or function value bound by `let` is read where a combinator applies it.
            StmtKind::Let(l, e) if matches!(e.kind, ExprKind::Closure(..) | ExprKind::FnRef(_)) => {
                self.fns.push((*l, e.clone()));
            }
            StmtKind::Let(_, e) | StmtKind::Return(Some(e)) | StmtKind::Expr(e) => self.expr(e),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            // A `let` local bound to a closure keeps it: a combinator reads the closure bound.
            StmtKind::Assign(_, _, e) if matches!(e.ty, Ty::Fn(..)) => {
                self.refuse(s.span, "assigning a function value", FIRST);
            }
            StmtKind::Assign(place, op, e) => {
                for step in &place.steps {
                    if let PlaceStep::Index(i, span) = step {
                        self.refuse(*span, "indexing", CONTENTS);
                        self.expr(i);
                    }
                }
                // `+=` and `-=` on `Int` and `+=` on `Str` are encoded; every other operator is
                // refused here.
                match op {
                    None | Some(Add | Sub | Concat) => {}
                    Some(FAdd | FSub | FMul | FDiv | FRem) => self.refuse(s.span, "a `Float` operation", FLOAT_EQ),
                    Some(o) => {
                        let op = op_text(*o);
                        let why = format!("`{op}=`: only `+=` and `-=` are encoded");
                        self.push(s.span, why, format!("write it out: `x = x {op} e`"));
                    }
                }
                self.expr(e);
            }
            StmtKind::While(c, b, invs) => {
                self.looped(s.span, "a `while` loop", invs);
                self.expr(c);
                self.block(b);
            }
            StmtKind::Loop(b) => {
                self.looped(s.span, "a `loop`", &[]);
                self.block(b);
            }
            StmtKind::ForList(_, xs, b) => {
                self.looped(s.span, "a `for` loop", &[]);
                self.expr(xs);
                self.block(b);
            }
            StmtKind::ForRange(_, a, z, b, invs) => {
                self.looped(s.span, "a `for` loop", invs);
                self.expr(a);
                self.expr(z);
                self.block(b);
            }
        }
    }

    /// A loop (H102): encoded in the proved function's body, its invariants walked as clauses;
    /// refused in a clause, a helper or a closure.
    fn looped(&mut self, span: Span, form: &str, invs: &[lang::ir::Clause]) {
        if self.clause {
            return self.refuse(span, form, CLAUSE_LOOP);
        }
        if !self.top {
            let row = if self.own { LOOP } else { CLOSURE_LOOP };
            return self.refuse(span, form, row);
        }
        for inv in invs {
            let mut w = Walk::new(self.m, self.f, true, Scope::Body);
            w.expr(&inv.cond);
            self.out.append(&mut w.out);
            self.inv_calls.append(&mut w.calls);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Unit => {}
            ExprKind::Local(_) if matches!(e.ty, Ty::Fn(..)) => self.refuse(e.span, "a function value", FIRST),
            ExprKind::Local(_) => {}
            ExprKind::Unary(op, x) => {
                if *op == UnOp::FNeg {
                    self.refuse(e.span, "a `Float` operation", FLOAT_EQ);
                }
                self.expr(x);
            }
            ExprKind::Binary(op, a, b, at) => {
                let at = *at;
                match op {
                    Add | Sub | Mul | Div | Rem | And | Or => {}
                    Lt | Le | Gt | Ge => {}
                    Eq | Ne => {
                        if let Some(held) = unequal(self.m, &a.ty, &mut Vec::new()) {
                            let op = if *op == Eq { "==" } else { "!=" };
                            let ty = show(self.m, &a.ty);
                            let whole = matches!(a.ty, Ty::Float | Ty::Map(..) | Ty::HashMap(..))
                                || a.ty == Ty::Enum(self.m.json());
                            let form = if whole {
                                format!("`{op}` on `{ty}`")
                            } else {
                                format!("`{op}` on `{ty}`, which holds a `{held}`")
                            };
                            self.refuse(at, form, FLOAT_EQ);
                        }
                    }
                    Concat => {}
                    FAdd | FSub | FMul | FDiv | FRem | FLt | FLe | FGt | FGe => {
                        self.refuse(at, "a `Float` operation", FLOAT_EQ);
                    }
                }
                self.expr(a);
                self.expr(b);
            }
            ExprKind::If(c, then, els) => {
                self.expr(c);
                self.block(then);
                if let Some(x) = els {
                    self.expr(x);
                }
            }
            ExprKind::Block(b) => self.block(b),
            ExprKind::Call(g, args) => {
                let params = self.m.funcs[g.0 as usize].params as usize;
                let at = args.len() == params
                    && (args.iter().enumerate())
                        .all(|(i, a)| matches!(a.kind, ExprKind::Local(l) if l.0 as usize == i));
                if self.clause && self.own && *g == self.f && at {
                    self.selfs.push(e.span);
                }
                self.call(*g, e.span);
                self.exprs(args);
            }
            ExprKind::FnRef(_) => self.refuse(e.span, "a function value", FIRST),
            ExprKind::CallValue(c, args) => {
                self.refuse(e.span, "a call through a function value", FIRST);
                if !matches!(c.kind, ExprKind::Local(_)) {
                    self.expr(c);
                }
                self.exprs(args);
            }
            ExprKind::Closure(..) => self.refuse(e.span, "a closure", FIRST),
            ExprKind::CapCall(_, _, args) => {
                self.refuse(e.span, "a capability call", OTHER);
                self.exprs(args);
            }
            ExprKind::Builtin(b, recv, args) => {
                self.builtin(*b, e.span, &recv.ty);
                self.expr(recv);
                match applies(*b) {
                    Some(n) => self.fn_arg(&args[0], n),
                    None => self.exprs(args),
                }
            }
            ExprKind::Mutate(place, mu, args) => {
                // H94: `push` on a local, as a concatenation.
                if !(*mu == Mut::ListPush && place.steps.is_empty()) {
                    self.refuse(e.span, format!("`.{}()`", method(&format!("{mu:?}"))), CONTENTS);
                }
                for step in &place.steps {
                    if let PlaceStep::Index(i, _) = step {
                        self.expr(i);
                    }
                }
                self.exprs(args);
            }
            ExprKind::List(items) => {
                self.empty(&e.ty, e.span);
                self.exprs(items);
            }
            ExprKind::MapNew => self.refuse(e.span, "a new `Map`", CONTENTS),
            ExprKind::StructLit(_, fields) => {
                self.empty(&e.ty, e.span);
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            ExprKind::Field(x, _) | ExprKind::Try(x) => self.expr(x),
            ExprKind::Index(x, i) => {
                if !matches!(x.ty, Ty::Bytes | Ty::List(_)) {
                    let form = format!("indexing a `{}`", show(self.m, &x.ty));
                    self.refuse(e.span, form, FIRST);
                }
                self.expr(x);
                self.expr(i);
            }
            ExprKind::Variant(_, _, xs) => {
                self.empty(&e.ty, e.span);
                self.exprs(xs);
            }
            ExprKind::Match(s, arms) => {
                self.expr(s);
                for a in arms {
                    self.expr(&a.body);
                }
            }
            ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
                let name = if matches!(e.kind, ExprKind::Assert(..)) {
                    "assert"
                } else {
                    "assert_eq"
                };
                self.refuse(e.span, format!("`{name}`"), OTHER);
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Assume(x) => {
                self.refuse(e.span, "`assume`", OTHER);
                self.expr(x);
            }
            ExprKind::Contract(_) => self.refuse(e.span, "a compiled contract check", OTHER),
        }
    }

    fn exprs(&mut self, es: &[Expr]) {
        for x in es {
            self.expr(x);
        }
    }

    /// A call to program function `g`: in a clause, kept for unfolding (`walk`); in a body,
    /// through `g`'s contract, or unfolded or opaque when it has none; refused when it calls back.
    fn call(&mut self, g: FuncId, span: Span) {
        let callee = &self.m.funcs[g.0 as usize];
        for l in &callee.locals[..callee.params as usize] {
            self.empty(&l.ty, span);
        }
        self.empty(&callee.ret, span);
        if self.clause {
            self.calls.push((g, span));
            return;
        }
        let name = &self.m.funcs[g.0 as usize].name;
        let me = &self.m.funcs[self.f.0 as usize].name;
        if g == self.f {
            self.refuse(span, format!("a recursive call to `{me}`"), RECURSION);
        } else if reaches(self.m, g, self.f) {
            self.refuse(span, format!("a call to `{name}`, which calls `{me}`"), RECURSION);
        } else if self.m.funcs[g.0 as usize].contract.is_none() {
            self.plain.push((g, span));
        } else if !self.callees.iter().any(|(h, _)| *h == g) {
            self.callees.push((g, span));
        }
    }

    /// A combinator's function argument `a`, applied to `n` values (H95): a closure, a function,
    /// or a `let` local bound to one; the closure's body is read here, in this walk's context
    /// (its calls by the body or clause rules), a function as a call to it. Anything else is
    /// refused.
    fn fn_arg(&mut self, a: &Expr, n: usize) {
        let bound = match &a.kind {
            ExprKind::Local(l) => self.fns.iter().rev().find(|(x, _)| x == l).map(|(_, e)| e.clone()),
            _ => Some(a.clone()),
        };
        let (g, captured) = match bound.map(|b| b.kind) {
            Some(ExprKind::Closure(g, caps)) => (g, caps.len()),
            Some(ExprKind::FnRef(g)) if self.m.funcs[g.0 as usize].params as usize == n => return self.call(g, a.span),
            // A field, a call, a branch's value: which function runs is not known here.
            _ if matches!(a.ty, Ty::Fn(..)) => return self.refuse(a.span, "a function value", FIRST),
            _ => return self.expr(a),
        };
        if self.m.funcs[g.0 as usize].params as usize != captured + n {
            return self.refuse(a.span, "a closure", FIRST);
        }
        let mut w = Walk::new(self.m, self.f, self.clause, self.scope);
        w.own = false;
        w.locals(g);
        w.block(&self.m.funcs[g.0 as usize].body);
        self.out.append(&mut w.out);
        self.calls.append(&mut w.calls);
        self.plain.append(&mut w.plain);
        for c in w.callees {
            if !self.callees.iter().any(|(h, _)| *h == c.0) {
                self.callees.push(c);
            }
        }
    }

    fn builtin(&mut self, b: Builtin, span: Span, recv: &Ty) {
        use Builtin::*;
        let name = match format!("{b:?}") {
            n if n.ends_with("ErrToStr") => "to_str".to_string(),
            n => method(&n),
        };
        let form = format!("`.{name}()`");
        let row = match b {
            IntAbs | IntMin | IntMax | OptionIsSome | OptionIsNone | ResultIsOk | ResultIsErr | StrLen | BytesLen
            | ListLen => return,
            // H95: combinators as the `match` they abbreviate, unwraps with their stop.
            OptionMap | OptionAndThen | ResultMap | ResultMapErr | ResultAndThen | OptionUnwrapOrElse
            | ResultUnwrapOrElse | OptionUnwrapOr | ResultUnwrapOr | OptionOkOr | ResultOk | ResultErr
            | OptionUnwrap | OptionExpect | ResultUnwrap | ResultExpect | ResultUnwrapErr => return,
            // H97: unrolled over a known length, else quantified.
            ListMap | ListFilter | ListAny | ListAll | BytesAny | BytesAll => return,
            // H95: uninterpreted functions of their values.
            b if uninterpreted(b) => return,
            // H94: contents as byte strings and sequences.
            StrContains | StrStartsWith | StrEndsWith | StrFind | BytesFind | StrStripPrefix | StrStripSuffix
            | StrToBytes | StrSlice | BytesSlice => return,
            ListContains => match recv {
                Ty::List(x) => match unequal(self.m, x, &mut Vec::new()) {
                    None => return,
                    Some(held) => {
                        let ty = show(self.m, recv);
                        return self.refuse(span, format!("{form} on `{ty}`, which holds a `{held}`"), FLOAT_EQ);
                    }
                },
                _ => unreachable!("checked receiver"),
            },
            IntPow | IntCheckedPow | IntShl | IntShr | IntBitAnd | IntBitOr | IntBitXor | IntWithin | IntCheckedAdd
            | IntCheckedSub | IntCheckedMul => ARITH,
            IntToFloat | StrParseFloat | FloatToStr | FloatToInt | FloatAbs | FloatFloor | FloatCeil | FloatRound
            | FloatSqrt | FloatLn | FloatExp | FloatIsNan | FloatIsFinite | FloatIsInfinite | FloatMin | FloatMax => {
                return self.refuse(span, format!("{form}, a `Float` operation"), FLOAT_EQ);
            }
            _ => match recv {
                Ty::Str | Ty::Bytes | Ty::List(_) | Ty::Map(..) | Ty::HashMap(..) => {
                    let form = format!("{form} on `{}`", show(self.m, recv));
                    return self.refuse(span, form, BUILTIN);
                }
                _ => BUILTIN,
            },
        };
        self.refuse(span, form, row);
    }
}

/// For a combinator that applies its function argument (H95, H97), how many values it passes.
pub(crate) fn applies(b: Builtin) -> Option<usize> {
    use Builtin::*;
    match b {
        OptionMap | OptionAndThen | ResultMap | ResultMapErr | ResultAndThen | ResultUnwrapOrElse => Some(1),
        ListMap | ListFilter | ListAny | ListAll | BytesAny | BytesAll => Some(1),
        OptionUnwrapOrElse => Some(0),
        _ => None,
    }
}

/// The built-ins a proof reads as uninterpreted functions of their receiver and arguments (H95,
/// contracts.md W3): deterministic functions of their values, so the same arguments give the same
/// result and nothing more is known; `split` and `iso_utc` stop, each an obligation.
pub(crate) fn uninterpreted(b: Builtin) -> bool {
    use Builtin::*;
    matches!(
        b,
        StrToLowercase
            | StrToUppercase
            | StrTrim
            | StrSplit
            | StrReplace
            | StrRfind
            | StrChars
            | StrUrlEncode
            | StrParseInt
            | BytesSha256
            | BytesToHex
            | BytesToBase64Url
            | IntToStr
            | IntIsoUtc
            | JsonGet
            | JsonGetStr
            | JsonAt
            | JsonAsInt
            | JsonAsStr
            | JsonAsList
            | MapGet
            | ListJoin
    )
}

/// A built-in's method name from its variant, without the receiver's type: `StrStripPrefix` is
/// `strip_prefix`.
pub(crate) fn method(variant: &str) -> String {
    let i = variant[1..]
        .find(|c: char| c.is_ascii_uppercase())
        .map_or(variant.len(), |i| i + 1);
    let rest = &variant[i..];
    let mut out = String::new();
    for c in rest.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Whether `from`'s body calls `to`, directly or through the bodies it calls.
fn reaches(m: &Module, from: FuncId, to: FuncId) -> bool {
    let mut seen = vec![false; m.funcs.len()];
    let mut stack = vec![from];
    while let Some(g) = stack.pop() {
        if std::mem::replace(&mut seen[g.0 as usize], true) {
            continue;
        }
        let mut callees = Vec::new();
        callees_block(&m.funcs[g.0 as usize].body, &mut callees);
        if callees.contains(&to) {
            return true;
        }
        stack.extend(callees);
    }
    false
}

/// Every function a block calls or names (a call, a function value, a closure's lifted body).
fn callees_block(b: &Block, out: &mut Vec<FuncId>) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let(_, e) | StmtKind::Return(Some(e)) | StmtKind::Expr(e) => callees(e, out),
            StmtKind::Assign(p, _, e) => {
                for step in &p.steps {
                    if let PlaceStep::Index(i, _) = step {
                        callees(i, out);
                    }
                }
                callees(e, out);
            }
            StmtKind::While(c, b, _) => {
                callees(c, out);
                callees_block(b, out);
            }
            StmtKind::Loop(b) => callees_block(b, out),
            StmtKind::ForList(_, xs, b) => {
                callees(xs, out);
                callees_block(b, out);
            }
            StmtKind::ForRange(_, a, z, b, _) => {
                callees(a, out);
                callees(z, out);
                callees_block(b, out);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &b.tail {
        callees(t, out);
    }
}

fn callees(e: &Expr, out: &mut Vec<FuncId>) {
    let all = |xs: &[Expr], out: &mut Vec<FuncId>| xs.iter().for_each(|x| callees(x, out));
    match &e.kind {
        ExprKind::Call(g, args) => {
            out.push(*g);
            all(args, out);
        }
        ExprKind::FnRef(g) | ExprKind::Closure(g, _) => out.push(*g),
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => callees(x, out),
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            callees(a, out);
            callees(b, out);
        }
        ExprKind::If(c, then, els) => {
            callees(c, out);
            callees_block(then, out);
            if let Some(x) = els {
                callees(x, out);
            }
        }
        ExprKind::Block(b) => callees_block(b, out),
        ExprKind::CallValue(c, args) | ExprKind::Builtin(_, c, args) => {
            callees(c, out);
            all(args, out);
        }
        ExprKind::CapCall(_, _, xs) | ExprKind::List(xs) | ExprKind::Variant(_, _, xs) | ExprKind::Mutate(_, _, xs) => {
            all(xs, out)
        }
        ExprKind::StructLit(_, fs) => fs.iter().for_each(|(_, x)| callees(x, out)),
        ExprKind::Match(s, arms) => {
            callees(s, out);
            arms.iter().for_each(|a| callees(&a.body, out));
        }
        ExprKind::Contract(c) => callees(&c.cond, out),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Unit
        | ExprKind::Local(_)
        | ExprKind::MapNew => {}
    }
}

/// The type in `t` (itself or a part) whose `==` is not equality to a solver: `Float`, `Map`,
/// `HashMap` or `Json`.
fn unequal(m: &Module, t: &Ty, seen: &mut Vec<Ty>) -> Option<String> {
    match t {
        Ty::Float => Some("Float".into()),
        Ty::Map(..) => Some("Map".into()),
        Ty::HashMap(..) => Some("HashMap".into()),
        Ty::Enum(e) if *e == m.json() => Some("Json".into()),
        Ty::Option(x) | Ty::List(x) => unequal(m, x, seen),
        Ty::Result(a, b) => unequal(m, a, seen).or_else(|| unequal(m, b, seen)),
        Ty::Struct(_) | Ty::Enum(_) if seen.contains(t) => None,
        Ty::Struct(s) => {
            seen.push(t.clone());
            let fields = &m.structs[s.0 as usize].fields;
            fields.iter().find_map(|(_, x)| unequal(m, x, seen))
        }
        Ty::Enum(e) => {
            seen.push(t.clone());
            let variants = &m.enums[e.0 as usize].variants;
            variants.iter().flat_map(|(_, xs)| xs).find_map(|x| unequal(m, x, seen))
        }
        _ => None,
    }
}

/// The type in `t` (itself or a part a solver sort is built from) with no values: `!`, or an
/// enum with no variants. `Map` and the other opaque sorts are not looked into; a `List`'s
/// element is (its sort is a sequence of the element's).
fn void(m: &Module, t: &Ty, seen: &mut Vec<Ty>) -> Option<String> {
    match t {
        Ty::Never => Some("!".into()),
        Ty::Option(x) | Ty::List(x) => void(m, x, seen),
        Ty::Result(a, b) => void(m, a, seen).or_else(|| void(m, b, seen)),
        Ty::Struct(_) | Ty::Enum(_) if seen.contains(t) => None,
        Ty::Struct(s) => {
            seen.push(t.clone());
            let fields = &m.structs[s.0 as usize].fields;
            fields.iter().find_map(|(_, x)| void(m, x, seen))
        }
        Ty::Enum(e) => {
            seen.push(t.clone());
            let variants = &m.enums[e.0 as usize].variants;
            if variants.is_empty() {
                return Some(show(m, t));
            }
            variants.iter().flat_map(|(_, xs)| xs).find_map(|x| void(m, x, seen))
        }
        _ => None,
    }
}

/// A binary operator as written, for a compound assignment's refusal.
fn op_text(op: lang::ir::BinOp) -> &'static str {
    match op {
        Add | Concat | FAdd => "+",
        Sub | FSub => "-",
        Mul | FMul => "*",
        Div | FDiv => "/",
        Rem | FRem => "%",
        And => "&&",
        Or => "||",
        Lt | FLt => "<",
        Le | FLe => "<=",
        Gt | FGt => ">",
        Ge | FGe => ">=",
        Eq => "==",
        Ne => "!=",
    }
}

/// `t` as a program writes it.
pub(crate) fn show(m: &Module, t: &Ty) -> String {
    match t {
        Ty::Int => "Int".into(),
        Ty::Float => "Float".into(),
        Ty::Bool => "Bool".into(),
        Ty::Str => "Str".into(),
        Ty::Bytes => "Bytes".into(),
        Ty::Unit => "()".into(),
        Ty::Never => "!".into(),
        Ty::Struct(s) => m.structs[s.0 as usize].name.clone(),
        Ty::Enum(e) => m.enums[e.0 as usize].name.clone(),
        Ty::Cap(c) => m.caps[c.0 as usize].name.clone(),
        Ty::Option(x) => format!("Option<{}>", show(m, x)),
        Ty::Result(a, b) => format!("Result<{}, {}>", show(m, a), show(m, b)),
        Ty::List(x) => format!("List<{}>", show(m, x)),
        Ty::Map(k, v) => format!("Map<{}, {}>", show(m, k), show(m, v)),
        Ty::HashMap(k, v) => format!("HashMap<{}, {}>", show(m, k), show(m, v)),
        Ty::Fn(ps, r) => {
            let ps: Vec<String> = ps.iter().map(|p| show(m, p)).collect();
            format!("fn({}) -> {}", ps.join(", "), show(m, r))
        }
    }
}
