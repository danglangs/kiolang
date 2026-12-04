//! Contracts compiled (C30). The interpreter checks `Func::contract` around every call; compiled
//! code gets the same shape as IR: `compile` moves a contracted function's body to a new
//! function and makes the function itself a wrapper that checks each `requires`, calls the body,
//! binds `result` and checks each `ensures`, one `ExprKind::Contract` per clause. Every exit of
//! the body (the tail, `return`, `?`) returns to the wrapper, so every normal exit passes the
//! `ensures`; a body that stops never reaches them. `erase` drops every contract (`kio run`).

use crate::eval::violation_header;
use crate::ir::{Block, Check, Clause, Expr, ExprKind, Func, FuncId, LocalId, Module, Stmt, StmtKind, Ty};
use crate::Span;
use std::rc::Rc;

/// The suffix of the body function's name. Codegen enters no profile row for a call to it: the
/// wrapper keeps the function's name and its row, as the interpreter's one row per call.
pub const BODY: &str = "{body}";

/// Drops every contract: compiled code then checks nothing (`kio run`, `--listen`).
pub fn erase(m: &mut Module) {
    for f in &mut m.funcs {
        f.contract = None;
    }
}

/// Rewrites every contracted function into its wrapper and body (module doc). The wrapper keeps
/// its id, name and `Func::contract` (codegen's mark of a contracted function, whose callers
/// record the call site); the body is appended, named `<name>{body}`, with no contract.
pub fn compile(m: &mut Module) {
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

/// Clause `cl` of `f`, the `n`th of its kind, as a statement of the wrapper: the check, with
/// each shown path as the field reads it names from its slot.
fn check(m: &Module, f: &Func, cl: &Clause, requires: bool, n: usize) -> Stmt {
    let kind = if requires { "requires" } else { "ensures" };
    let shown = cl
        .shown
        .iter()
        .map(|(text, slot, fields)| {
            let mut x = local(f, *slot, cl.span);
            for &i in fields {
                let Ty::Struct(s) = &x.ty else {
                    unreachable!("a shown path steps through structs")
                };
                let ty = m.structs[s.0 as usize].fields[i as usize].1.clone();
                x = Expr {
                    kind: ExprKind::Field(Box::new(x), i),
                    ty,
                    span: cl.span,
                };
            }
            (Rc::from(text.as_str()), x)
        })
        .collect();
    let check = Check {
        cond: cl.cond.clone(),
        requires,
        header: violation_header(&f.name, kind, &cl.text).into(),
        row: format!("{}{{{kind} {n}}}", f.name).into(),
        shown,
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
