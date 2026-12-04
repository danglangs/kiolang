//! Proofs of contracts (contracts.md, stages 3-4). This module decides the fragment (3.1, H78):
//! whether one contracted function of the lowered IR, its body and its clauses, uses only forms a
//! proof can state. Every form outside it is a `Refusal` with its span, why and the fix. A call in
//! the body is used through its callee's contract (3.4, H82): the callee's clauses must be in the
//! fragment, its body is never read.

use lang::ir::BinOp::*;
use lang::ir::{Block, Builtin, Expr, ExprKind, FuncId, Module, PlaceStep, Stmt, StmtKind, Ty, UnOp};
use lang::Span;

mod solver;
mod vc;
pub use solver::{
    find, pinned_sha256, rlimit, run, run_capped, solve, unpinned, version, Answer, Run, Solver, FIND_HINT, WALL,
};
pub use vc::{identity, obligations, Assumption, Kind, Name, Obligation, Source};

/// A form outside the fragment: where, why (the form, then the reason), and the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub span: Span,
    pub why: String,
    pub hint: String,
}

/// The program functions `f`'s clauses (and its callees' clauses) call, in first-use order: those
/// whose body is in the fragment, which a proof unfolds, and the rest, which it treats as opaque
/// functions; and the contracted functions `f`'s body calls, used through their contracts. A
/// callee a clause also calls is the same opaque term there, never unfolded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Helpers {
    pub unfold: Vec<FuncId>,
    pub opaque: Vec<FuncId>,
    pub callees: Vec<FuncId>,
}

// 3.1's refusal table: each row's reason and hint, as written there.
const LOOP: (&str, &str) = (
    "a loop needs an invariant, which kio cannot state yet",
    "keep the function `tested`; give it an `ensures` its callers can use (stage 4), or move the loop into a contracted helper",
);
const RECURSION: (&str, &str) = ("the proof would assume what it proves", LOOP.1);
const ARITH: (&str, &str) = (
    "not encoded yet (truncating division and its zero divisor; shifts)",
    "rewrite with `+ - *` and comparisons, or keep the function tested",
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
    "`match` instead of `unwrap`; keep closures in tested helpers",
);
const SELF_CLAUSE: &str = "the clause restates the function it specifies";
const EMPTY: &str = "a type with no values is not a solver sort, and a proof over it says nothing";
/// A form neither table names (a capability call, `assert`, a conversion such as `to_str`).
const OTHER: (&str, &str) = (
    "not in the first fragment",
    "keep the function `tested`, or do this in a helper whose `ensures` states what the function needs",
);

/// Whether function `f`, its body, its clauses and the helpers its clauses call, is in the
/// fragment: `Err` holds every refusal, in source order.
pub fn fragment(m: &Module, f: FuncId) -> Result<(), Vec<Refusal>> {
    helpers(m, f).map(|_| ())
}

/// `fragment`, and on success the helpers `f`'s clauses call, to unfold or to treat as opaque.
pub fn helpers(m: &Module, f: FuncId) -> Result<Helpers, Vec<Refusal>> {
    let func = &m.funcs[f.0 as usize];
    let mut w = Walk::new(m, f, false);
    w.locals(f);
    w.block(&func.body);
    if let Some(c) = &func.contract {
        w.clause = true;
        for cl in c.requires.iter().chain(&c.ensures) {
            w.expr(&cl.cond);
        }
    }
    let mut out = Helpers {
        callees: std::mem::take(&mut w.callees),
        ..Helpers::default()
    };
    let mut calls = std::mem::take(&mut w.calls);
    // Each callee's clauses, which the proof states of its arguments: in the fragment, and their
    // helpers unfolded or opaque as `f`'s own.
    let mut theirs = Vec::new();
    for &g in &out.callees {
        let mut c = Walk::new(m, g, true);
        c.locals(g);
        if let Some(k) = &m.funcs[g.0 as usize].contract {
            for cl in k.requires.iter().chain(&k.ensures) {
                c.expr(&cl.cond);
            }
        }
        w.out.append(&mut c.out);
        theirs.append(&mut c.calls);
    }
    let mine = calls.len();
    calls.append(&mut theirs);
    for (i, (g, span)) in calls.into_iter().enumerate() {
        let name = &m.funcs[g.0 as usize].name;
        if out.callees.contains(&g) {
            if !out.opaque.contains(&g) {
                out.opaque.push(g);
            }
        } else if i < mine && (g == f || reaches(m, g, f)) {
            let form = if g == f {
                format!("a call to `{name}` in its own clause")
            } else {
                format!("a call to `{name}`, which calls `{}`", func.name)
            };
            let hint = format!(
                "state the math in the clause, or in a helper that does not call `{}`",
                func.name
            );
            w.out.push(Refusal {
                span,
                why: format!("{form}: {SELF_CLAUSE}"),
                hint,
            });
        } else if !out.unfold.contains(&g) && !out.opaque.contains(&g) {
            let mut h = Walk::new(m, g, false);
            h.locals(g);
            h.block(&m.funcs[g.0 as usize].body);
            if h.out.is_empty() && h.callees.is_empty() {
                &mut out.unfold
            } else {
                &mut out.opaque
            }
            .push(g);
        }
    }
    if w.out.is_empty() {
        return Ok(out);
    }
    w.out.sort_by_key(|r| (r.span.file, r.span.start, r.span.end));
    w.out.dedup();
    Err(w.out)
}

struct Walk<'a> {
    m: &'a Module,
    f: FuncId,
    /// Walking a clause: calls are collected in `calls` (unfolded or opaque), not refused.
    clause: bool,
    calls: Vec<(FuncId, Span)>,
    /// The contracted functions the body calls, each once.
    callees: Vec<FuncId>,
    out: Vec<Refusal>,
}

impl<'a> Walk<'a> {
    fn new(m: &'a Module, f: FuncId, clause: bool) -> Self {
        Walk {
            m,
            f,
            clause,
            calls: Vec::new(),
            callees: Vec::new(),
            out: Vec::new(),
        }
    }

    fn refuse(&mut self, span: Span, form: impl std::fmt::Display, (why, hint): (&str, &str)) {
        self.out.push(Refusal {
            span,
            why: format!("{form}: {why}"),
            hint: hint.to_string(),
        });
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
            self.out.push(Refusal {
                span,
                why: format!("{form}: {EMPTY}"),
                hint: format!("give `{held}` a variant, or keep the function `tested`"),
            });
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
            StmtKind::Let(_, e) | StmtKind::Return(Some(e)) | StmtKind::Expr(e) => self.expr(e),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Assign(place, op, e) => {
                for step in &place.steps {
                    if let PlaceStep::Index(i, span) = step {
                        self.refuse(*span, "indexing", CONTENTS);
                        self.expr(i);
                    }
                }
                // Only `+=` and `-=` on `Int` are encoded; every other operator is refused here.
                match op {
                    None | Some(Add | Sub) => {}
                    Some(Concat) => self.refuse(s.span, "`+=` on `Str`", CONTENTS),
                    Some(FAdd | FSub | FMul | FDiv | FRem) => self.refuse(s.span, "a `Float` operation", FLOAT_EQ),
                    Some(o) => {
                        let op = op_text(*o);
                        self.out.push(Refusal {
                            span: s.span,
                            why: format!("`{op}=`: only `+=` and `-=` are encoded"),
                            hint: format!("write it out: `x = x {op} e`"),
                        });
                    }
                }
                self.expr(e);
            }
            StmtKind::While(c, b) => {
                self.refuse(s.span, "a `while` loop", LOOP);
                self.expr(c);
                self.block(b);
            }
            StmtKind::Loop(b) => {
                self.refuse(s.span, "a `loop`", LOOP);
                self.block(b);
            }
            StmtKind::ForList(_, xs, b) => {
                self.refuse(s.span, "a `for` loop", LOOP);
                self.expr(xs);
                self.block(b);
            }
            StmtKind::ForRange(_, a, z, b) => {
                self.refuse(s.span, "a `for` loop", LOOP);
                self.expr(a);
                self.expr(z);
                self.block(b);
            }
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Unit
            | ExprKind::Local(_) => {}
            ExprKind::Unary(op, x) => {
                if *op == UnOp::FNeg {
                    self.refuse(e.span, "a `Float` operation", FLOAT_EQ);
                }
                self.expr(x);
            }
            ExprKind::Binary(op, a, b, at) => {
                let at = *at;
                match op {
                    Add | Sub | Mul | And | Or => {}
                    Div => self.refuse(at, "`/`", ARITH),
                    Rem => self.refuse(at, "`%`", ARITH),
                    Lt | Le | Gt | Ge if a.ty == Ty::Str => {
                        self.refuse(at, "an order on `Str`", CONTENTS);
                    }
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
                    Concat => self.refuse(at, "`+` on `Str`", CONTENTS),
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
                self.call(*g, e.span);
                self.exprs(args);
            }
            ExprKind::FnRef(_) => self.refuse(e.span, "a function value", FIRST),
            ExprKind::CallValue(c, args) => {
                self.refuse(e.span, "a call through a function value", FIRST);
                self.expr(c);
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
                self.exprs(args);
            }
            ExprKind::Mutate(place, mu, args) => {
                self.refuse(e.span, format!("`.{}()`", method(&format!("{mu:?}"))), CONTENTS);
                for step in &place.steps {
                    if let PlaceStep::Index(i, _) = step {
                        self.expr(i);
                    }
                }
                self.exprs(args);
            }
            ExprKind::List(items) => {
                self.refuse(e.span, "a `List` literal", CONTENTS);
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
                let form = format!("indexing a `{}`", show(self.m, &x.ty));
                match x.ty {
                    Ty::Str | Ty::Bytes | Ty::List(_) => self.refuse(e.span, form, CONTENTS),
                    _ => self.refuse(e.span, form, FIRST),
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

    /// A call to program function `g`: in a clause, kept for unfolding (`helpers`); in a body,
    /// used through `g`'s contract, refused when `g` has none or calls back.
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
            self.out.push(Refusal {
                span,
                why: format!("calls `{name}`, which has no contract"),
                hint: format!("add `#[ensures]` to `{name}` stating what `{me}` needs"),
            });
        } else if !self.callees.contains(&g) {
            self.callees.push(g);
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
            IntPow | IntCheckedPow | IntShl | IntShr | IntBitAnd | IntBitOr | IntBitXor | IntWithin | IntCheckedAdd
            | IntCheckedSub | IntCheckedMul => ARITH,
            IntToFloat | StrParseFloat | FloatToStr | FloatToInt | FloatAbs | FloatFloor | FloatCeil | FloatRound
            | FloatSqrt | FloatIsNan | FloatIsFinite | FloatIsInfinite | FloatMin | FloatMax => {
                return self.refuse(span, format!("{form}, a `Float` operation"), FLOAT_EQ);
            }
            OptionMap | OptionAndThen | ResultMap | ResultMapErr | ResultAndThen | ListMap | ListFilter | ListAny
            | ListAll | BytesAny | BytesAll | OptionUnwrapOrElse | ResultUnwrapOrElse | OptionUnwrap | OptionExpect
            | ResultUnwrap | ResultExpect | ResultUnwrapErr => FIRST,
            _ => match recv {
                Ty::Str | Ty::Bytes | Ty::List(_) | Ty::Map(..) | Ty::HashMap(..) => {
                    let form = format!("{form} on `{}`", show(self.m, recv));
                    return self.refuse(span, form, CONTENTS);
                }
                _ => OTHER,
            },
        };
        self.refuse(span, form, row);
    }
}

/// A built-in's method name from its variant, without the receiver's type: `StrStripPrefix` is
/// `strip_prefix`.
fn method(variant: &str) -> String {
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
            StmtKind::While(c, b) => {
                callees(c, out);
                callees_block(b, out);
            }
            StmtKind::Loop(b) => callees_block(b, out),
            StmtKind::ForList(_, xs, b) => {
                callees(xs, out);
                callees_block(b, out);
            }
            StmtKind::ForRange(_, a, z, b) => {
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
/// enum with no variants. `List`, `Map` and the other opaque sorts are not looked into.
fn void(m: &Module, t: &Ty, seen: &mut Vec<Ty>) -> Option<String> {
    match t {
        Ty::Never => Some("!".into()),
        Ty::Option(x) => void(m, x, seen),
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
