//! Contracts compiled (C30). The interpreter checks `Func::contract` around every call; compiled
//! code gets the same shape as IR: `compile` moves a contracted function's body to a new
//! function and makes the function itself a wrapper that checks each `requires`, calls the body,
//! binds `result` and checks each `ensures`, one `ExprKind::Contract` per clause. Every exit of
//! the body (the tail, `return`, `?`) returns to the wrapper, so every normal exit passes the
//! `ensures`; a body that stops never reaches them. Each loop invariant becomes its check in
//! place of its condition, which codegen compiles at the loop head (C33). `erase` drops every
//! contract and invariant (`kio run`).

use crate::eval::violation_header;
use crate::ir::{
    Block, Check, Clause, Expr, ExprKind, Func, FuncId, Local, LocalId, Module, PlaceStep, Stmt, StmtKind, StructDef,
    Ty,
};
use crate::Span;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The suffix of the body function's name. Codegen enters no profile row for a call to it: the
/// wrapper keeps the function's name and its row, as the interpreter's one row per call.
pub const BODY: &str = "{body}";

/// Drops every contract and every loop's invariants: compiled code then checks nothing and
/// keeps no iteration count (`kio run`, `--listen`).
pub fn erase(m: &mut Module) {
    for f in &mut m.funcs {
        f.contract = None;
        loops(&mut f.body, &mut |invs| invs.clear());
    }
}

/// Rewrites every contracted function into its wrapper and body (module doc). The wrapper keeps
/// its id, name and `Func::contract` (codegen's mark of a contracted function, whose callers
/// record the call site); the body is appended, named `<name>{body}`, with no contract.
pub fn compile(m: &mut Module) {
    invariants(m);
    for i in 0..m.funcs.len() {
        let Some(c) = m.funcs[i].contract.clone() else { continue };
        let body_id = FuncId(m.funcs.len() as u32);
        let f = &mut m.funcs[i];
        let empty = Block {
            stmts: Vec::new(),
            tail: None,
        };
        let body = Func {
            name: format!("{}{BODY}", f.name),
            locals: f.locals.clone(),
            params: f.params,
            ret: f.ret.clone(),
            body: std::mem::replace(&mut f.body, empty),
            contract: None,
            span: f.span,
        };
        let f = &m.funcs[i];
        let args = (0..f.params).map(|p| local(f, LocalId(p), f.span)).collect();
        let call = Expr {
            kind: ExprKind::Call(body_id, args),
            ty: f.ret.clone(),
            span: f.span,
        };
        let mut stmts: Vec<Stmt> = (c.requires.iter().enumerate())
            .map(|(i, cl)| check(m, f, cl, true, i + 1))
            .collect();
        stmts.push(Stmt {
            kind: StmtKind::Let(c.result, call),
            span: f.span,
        });
        stmts.extend((c.ensures.iter().enumerate()).map(|(i, cl)| check(m, f, cl, false, i + 1)));
        let tail = Some(Box::new(local(f, c.result, f.span)));
        m.funcs[i].body = Block { stmts, tail };
        m.funcs.push(body);
    }
}

fn local(f: &Func, id: LocalId, span: Span) -> Expr {
    Expr {
        kind: ExprKind::Local(id),
        ty: f.locals[id.0 as usize].ty.clone(),
        span,
    }
}

/// Clause `cl` of `f`, the `n`th of its kind, as a statement of the wrapper: the check.
fn check(m: &Module, f: &Func, cl: &Clause, requires: bool, n: usize) -> Stmt {
    let kind = if requires { "requires" } else { "ensures" };
    let check = Check {
        cond: cl.cond.clone(),
        requires,
        header: violation_header(&f.name, kind, &cl.text).into(),
        row: format!("{}{{{kind} {n}}}", f.name).into(),
        shown: shown(&m.structs, &f.locals, cl),
        iteration: None,
    };
    Stmt {
        kind: StmtKind::Expr(Expr {
            kind: ExprKind::Contract(Box::new(check)),
            ty: Ty::Unit,
            span: cl.span,
        }),
        span: cl.span,
    }
}

/// Each shown path of `cl` as the field reads it names from its slot.
fn shown(structs: &[StructDef], locals: &[Local], cl: &Clause) -> Vec<(Rc<str>, Expr)> {
    let shown = cl.shown.iter().map(|(text, slot, fields)| {
        let mut x = Expr {
            kind: ExprKind::Local(*slot),
            ty: locals[slot.0 as usize].ty.clone(),
            span: cl.span,
        };
        for &i in fields {
            let Ty::Struct(s) = &x.ty else {
                unreachable!("a shown path steps through structs")
            };
            let ty = structs[s.0 as usize].fields[i as usize].1.clone();
            x = Expr {
                kind: ExprKind::Field(Box::new(x), i),
                ty,
                span: cl.span,
            };
        }
        (Rc::from(text.as_str()), x)
    });
    shown.collect()
}

/// The function a closure is written in, by its key (`f` for `f::{closure#0}`): an invariant's
/// header and row name it, as the interpreter's (open_questions 1072).
fn owner(name: &str) -> &str {
    name.split("::{closure#").next().unwrap_or(name)
}

/// Each loop invariant (C33) as its check, in place of its condition: L58's header without the
/// iteration, the row `f{invariant L.K}` (L the loop's place among the loops of `f` and its
/// closures that carry one, in source order, an outer loop first: `report::contract_clauses`'s
/// numbering; K the invariant's within it), and a hidden `Int` local per loop, its iteration
/// count, which codegen keeps.
fn invariants(m: &mut Module) {
    // Each loop's first invariant, which comes before any inner loop's, by owner.
    let mut heads: BTreeMap<String, Vec<(u32, usize)>> = BTreeMap::new();
    for f in &mut m.funcs {
        let at = heads.entry(owner(&f.name).to_string()).or_default();
        loops(&mut f.body, &mut |invs| {
            at.extend(invs.first().map(|c| (c.span.file, c.span.start)))
        });
    }
    heads.values_mut().for_each(|v| {
        v.sort();
        v.dedup();
    });
    let Module { funcs, structs, .. } = m;
    for f in funcs {
        let Func { name, body, locals, .. } = f;
        let name = owner(name);
        loops(body, &mut |invs| {
            let Some(first) = invs.first() else { return };
            let l = heads[name].partition_point(|&h| h < (first.span.file, first.span.start)) + 1;
            let count = LocalId(locals.len() as u32);
            locals.push(Local {
                name: "{iteration}".to_string(),
                ty: Ty::Int,
                span: first.span,
            });
            for (k, inv) in invs.iter_mut().enumerate() {
                let check = Check {
                    cond: inv.cond.clone(),
                    requires: false,
                    header: violation_header(name, "invariant", &inv.text).into(),
                    row: format!("{name}{{invariant {l}.{}}}", k + 1).into(),
                    shown: shown(structs, locals, inv),
                    iteration: Some(count),
                };
                inv.cond = Expr {
                    kind: ExprKind::Contract(Box::new(check)),
                    ty: Ty::Unit,
                    span: inv.span,
                };
            }
        });
    }
}

/// Calls `f` on the invariants of every `while` and range `for` in `b`, an outer loop first.
fn loops(b: &mut Block, f: &mut dyn FnMut(&mut Vec<Clause>)) {
    for s in &mut b.stmts {
        match &mut s.kind {
            StmtKind::Let(_, e) | StmtKind::Expr(e) => expr_loops(e, f),
            StmtKind::Assign(place, _, e) => {
                for step in &mut place.steps {
                    if let PlaceStep::Index(i, _) = step {
                        expr_loops(i, f);
                    }
                }
                expr_loops(e, f);
            }
            StmtKind::Return(e) => e.iter_mut().for_each(|e| expr_loops(e, f)),
            StmtKind::While(cond, body, invs) => {
                f(invs);
                expr_loops(cond, f);
                loops(body, f);
            }
            StmtKind::ForRange(_, a, z, body, invs) => {
                f(invs);
                expr_loops(a, f);
                expr_loops(z, f);
                loops(body, f);
            }
            StmtKind::Loop(body) => loops(body, f),
            StmtKind::ForList(_, xs, body) => {
                expr_loops(xs, f);
                loops(body, f);
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &mut b.tail {
        expr_loops(t, f);
    }
}

/// `loops` over the blocks inside `e`. A closure's body is a function of its own; a clause
/// holds no invariant.
fn expr_loops(e: &mut Expr, f: &mut dyn FnMut(&mut Vec<Clause>)) {
    match &mut e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Unit
        | ExprKind::Local(_)
        | ExprKind::FnRef(_)
        | ExprKind::Closure(..)
        | ExprKind::MapNew
        | ExprKind::Contract(_) => {}
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => expr_loops(x, f),
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            expr_loops(a, f);
            expr_loops(b, f);
        }
        ExprKind::If(c, then, els) => {
            expr_loops(c, f);
            loops(then, f);
            els.iter_mut().for_each(|e| expr_loops(e, f));
        }
        ExprKind::Block(b) => loops(b, f),
        ExprKind::Call(_, xs) | ExprKind::CapCall(_, _, xs) | ExprKind::List(xs) | ExprKind::Variant(_, _, xs) => {
            xs.iter_mut().for_each(|e| expr_loops(e, f))
        }
        ExprKind::CallValue(x, xs) | ExprKind::Builtin(_, x, xs) => {
            expr_loops(x, f);
            xs.iter_mut().for_each(|e| expr_loops(e, f));
        }
        ExprKind::Mutate(place, _, xs) => {
            for step in &mut place.steps {
                if let PlaceStep::Index(i, _) = step {
                    expr_loops(i, f);
                }
            }
            xs.iter_mut().for_each(|e| expr_loops(e, f));
        }
        ExprKind::StructLit(_, fields) => fields.iter_mut().for_each(|(_, e)| expr_loops(e, f)),
        ExprKind::Match(x, arms) => {
            expr_loops(x, f);
            arms.iter_mut().for_each(|a| expr_loops(&mut a.body, f));
        }
    }
}
