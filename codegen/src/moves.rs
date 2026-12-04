//! Last uses (C8b2): which reads of a local may move its reference rather than copy it.
//!
//! A read of a pointer local is a **move** when, after it, nothing reads the local's value on
//! any path: the function returns, the local's scope ends, or a plain `x = e` overwrites it
//! first. Codegen then hands over the local's reference and zeroes the slot (`FuncGen::expr`),
//! so the decs at the scope's end and on every exit find 0, a no-op.
//!
//! A backward pass over each function's IR in evaluation order, keeping the set of locals whose
//! value may still be read (live). Branches (`if`, `&&`, `||`, `match` arms) are analysed each
//! from the set after them and joined. Loops are conservative: inside a loop, every local the
//! loop mentions and does not declare is live at the end of a pass, and at `break` and
//! `continue`, so a read of a local declared outside a loop is never a move from inside it.
//!
//! P16: each field of a struct local is also tracked on its own, so `s.f` moves that
//! field when neither `s` nor `s.f` is read after it; and a `match` arm after whose bindings its
//! scrutinee local is dead releases the scrutinee there, so a part bound from a unique value is
//! unique.

use crate::Shapes;
use lang::ir::{self, Expr, ExprKind, LocalId, Pat, PlaceStep, StmtKind};
use std::collections::HashSet;

pub(crate) struct Moves {
    /// The reads (`ExprKind::Local` nodes, by address) that may move. The base of a field read
    /// `s.f` of a struct local is here when the read moves that field and codegen can: a
    /// pointer field, or an object in an unboxed struct's field local (`FuncGen::field`,
    /// `slot_expr`).
    pub reads: HashSet<*const Expr>,
    /// The arms after whose bindings their scrutinee, a local holding a reference, is never
    /// read again.
    pub released: HashSet<*const ir::Arm>,
}

/// The moves of `f`.
pub(crate) fn moves(f: &ir::Func, sh: &Shapes) -> Moves {
    // A local's fields, if any, get ids after the locals'.
    let mut next = f.locals.len() as u32;
    let field_ids = f
        .locals
        .iter()
        .map(|l| {
            let n = sh.nfields(&l.ty) as u32;
            next += n;
            (next - n, n)
        })
        .collect();
    let mut a = Analysis {
        sh,
        field_ids,
        size: next as usize,
        moves: Moves {
            reads: HashSet::new(),
            released: HashSet::new(),
        },
        loops: Vec::new(),
    };
    let mut live = Live::new(a.size);
    a.block(&f.body, &mut live);
    a.moves
}

/// A set of locals, by id.
#[derive(Clone)]
struct Live(Vec<u64>);

impl Live {
    fn new(n: usize) -> Live {
        Live(vec![0; n.div_ceil(64)])
    }
    fn insert(&mut self, id: LocalId) {
        self.0[id.0 as usize / 64] |= 1 << (id.0 % 64);
    }
    fn remove(&mut self, id: LocalId) {
        self.0[id.0 as usize / 64] &= !(1 << (id.0 % 64));
    }
    fn contains(&self, id: LocalId) -> bool {
        self.0[id.0 as usize / 64] & (1 << (id.0 % 64)) != 0
    }
    fn union(&mut self, other: &Live) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
    fn clear(&mut self) {
        self.0.iter_mut().for_each(|w| *w = 0);
    }
}

struct Analysis<'f> {
    sh: &'f Shapes<'f>,
    /// For each local, the first id of its fields and how many (0 unless a struct).
    field_ids: Vec<(u32, u32)>,
    /// Locals and fields: the size of a `Live`.
    size: usize,
    moves: Moves,
    /// For each enclosing loop, innermost last: what is live at the end of a pass.
    loops: Vec<Live>,
}

impl Analysis<'_> {
    /// The id of field `f` of local `id`, if `id` is a struct.
    fn field_id(&self, id: LocalId, f: u32) -> Option<LocalId> {
        let (first, n) = self.field_ids[id.0 as usize];
        (n > 0).then_some(LocalId(first + f))
    }

    /// Whether `id` or a field of it may still be read.
    fn any_live(&self, id: LocalId, live: &Live) -> bool {
        let (first, n) = self.field_ids[id.0 as usize];
        live.contains(id) || (first..first + n).any(|v| live.contains(LocalId(v)))
    }

    /// The local `e` reads, if it is a struct.
    fn struct_local(&self, e: &Expr) -> Option<LocalId> {
        match e.kind {
            ExprKind::Local(id) if self.field_ids[id.0 as usize].1 > 0 => Some(id),
            _ => None,
        }
    }

    /// `id` and its fields, set or declared here: dead before.
    fn kill(&self, id: LocalId, live: &mut Live) {
        let (first, n) = self.field_ids[id.0 as usize];
        live.remove(id);
        (first..first + n).for_each(|v| live.remove(LocalId(v)));
    }

    /// `live` is the set after `b` on entry and the set before it on return; so for each below.
    fn block(&mut self, b: &ir::Block, live: &mut Live) {
        if let Some(t) = &b.tail {
            self.expr(t, live);
        }
        for s in b.stmts.iter().rev() {
            self.stmt(s, live);
        }
    }

    fn stmt(&mut self, s: &ir::Stmt, live: &mut Live) {
        match &s.kind {
            StmtKind::Let(id, init) => {
                self.kill(*id, live);
                self.expr(init, live);
            }
            // Indexes, then the value, then the walk from the root, which reads it.
            StmtKind::Assign(place, _, value) if !place.steps.is_empty() => {
                live.insert(place.root);
                self.expr(value, live);
                self.indexes(place, live);
            }
            // The value, then the old value dropped: dead before the store.
            StmtKind::Assign(place, None, value) => {
                self.kill(place.root, live);
                self.expr(value, live);
            }
            // The value, then the old value read.
            StmtKind::Assign(place, Some(_), value) => {
                live.insert(place.root);
                self.expr(value, live);
            }
            StmtKind::Return(value) => {
                live.clear();
                if let Some(e) = value {
                    self.expr(e, live);
                }
            }
            // The head (each invariant's check, C33, then the condition) runs each pass, but a
            // `break` or `continue` in it is the enclosing loop's, as in codegen.
            StmtKind::While(cond, body, invs) => {
                let head: Vec<&Expr> = invs.iter().map(|c| &c.cond).chain([cond]).collect();
                let end = self.loop_live(live, &head, body, None);
                self.loops.push(end.clone());
                let mut l = end.clone();
                self.block(body, &mut l);
                self.loops.pop();
                l.union(&end);
                self.exprs_ref(&head, &mut l);
                live.union(&l);
            }
            StmtKind::Loop(body) => {
                let end = self.loop_live(live, &[], body, None);
                self.loops.push(end.clone());
                let mut l = end.clone();
                self.block(body, &mut l);
                self.loops.pop();
                live.union(&l);
                live.union(&end);
            }
            // The iterable (or the bounds) once before the loop; `x` set at each pass.
            StmtKind::ForList(x, xs, body) => {
                self.for_body(*x, body, &[], live);
                self.expr(xs, live);
            }
            StmtKind::ForRange(i, a, b, body, invs) => {
                self.for_body(*i, body, invs, live);
                self.expr(b, live);
                self.expr(a, live);
            }
            StmtKind::Break | StmtKind::Continue => {
                *live = self.loops.last().expect("checked loop").clone();
            }
            StmtKind::Expr(e) => self.expr(e, live),
        }
    }

    /// A `for` loop's passes; a range loop's head checks its invariants (C33) with `x` set.
    fn for_body(&mut self, x: LocalId, body: &ir::Block, invs: &[ir::Clause], live: &mut Live) {
        let head: Vec<&Expr> = invs.iter().map(|c| &c.cond).collect();
        let end = self.loop_live(live, &head, body, Some(x));
        self.loops.push(end.clone());
        let mut l = end.clone();
        self.block(body, &mut l);
        self.loops.pop();
        live.union(&l);
        live.union(&end);
        self.exprs_ref(&head, live);
        self.kill(x, live);
    }

    /// What is live at the end of a pass of a loop over `head` (its invariants' checks and
    /// condition) and `body` that `after` follows: `after`, and every local the loop mentions
    /// but does not declare (`x` is the `for` loop's own).
    fn loop_live(&self, after: &Live, head: &[&Expr], body: &ir::Block, x: Option<LocalId>) -> Live {
        let (mut used, mut declared) = (Live::new(self.size), Live::new(self.size));
        let mut see = |id: LocalId, decl: bool| match decl {
            true => declared.insert(id),
            false => used.insert(id),
        };
        for e in head {
            each_local(e, &mut see);
        }
        each_local_block(body, &mut see);
        if let Some(x) = x {
            declared.insert(x);
        }
        let mut end = after.clone();
        for (e, (u, d)) in end.0.iter_mut().zip(used.0.iter().zip(&declared.0)) {
            *e |= u & !d;
        }
        end
    }

    fn indexes(&mut self, place: &ir::Place, live: &mut Live) {
        for step in place.steps.iter().rev() {
            if let PlaceStep::Index(i, _) = step {
                self.expr(i, live);
            }
        }
    }

    fn exprs(&mut self, xs: &[Expr], live: &mut Live) {
        for x in xs.iter().rev() {
            self.expr(x, live);
        }
    }

    fn exprs_ref(&mut self, xs: &[&Expr], live: &mut Live) {
        for x in xs.iter().rev() {
            self.expr(x, live);
        }
    }

    fn expr(&mut self, e: &Expr, live: &mut Live) {
        match &e.kind {
            ExprKind::Local(id) => {
                if !self.any_live(*id, live) && self.sh.owns(&e.ty) {
                    self.moves.reads.insert(e);
                }
                live.insert(*id);
            }
            // A field of a struct local is read as a local of its own.
            ExprKind::Field(x, f) if self.struct_local(x).is_some() => {
                let id = self.struct_local(x).expect("checked");
                let v = self.field_id(id, *f).expect("a struct");
                let movable = match self.sh.fields(&x.ty) {
                    Some(_) => self.sh.owns(&e.ty),
                    None => self.sh.is_ptr(&e.ty),
                };
                if !live.contains(id) && !live.contains(v) && movable {
                    self.moves.reads.insert(&**x);
                }
                live.insert(v);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Unit
            | ExprKind::FnRef(_)
            | ExprKind::MapNew => {}
            ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => {
                self.expr(x, live)
            }
            // The right side runs only on some paths.
            ExprKind::Binary(ir::BinOp::And | ir::BinOp::Or, a, b, _) => {
                let mut r = live.clone();
                self.expr(b, &mut r);
                live.union(&r);
                self.expr(a, live);
            }
            ExprKind::Binary(_, a, b, _)
            | ExprKind::Index(a, b)
            | ExprKind::Assert(a, b)
            | ExprKind::AssertEq(a, b) => {
                self.expr(b, live);
                self.expr(a, live);
            }
            // The shown values are read only when the clause is false, before the run stops.
            ExprKind::Contract(c) => {
                for (_, x) in c.shown.iter().rev() {
                    self.expr(x, live);
                }
                self.expr(&c.cond, live);
            }
            ExprKind::If(cond, then, els) => {
                let mut t = live.clone();
                self.block(then, &mut t);
                if let Some(els) = els {
                    self.expr(els, live);
                }
                live.union(&t);
                self.expr(cond, live);
            }
            ExprKind::Block(b) => self.block(b, live),
            ExprKind::Call(_, args) | ExprKind::List(args) | ExprKind::Variant(_, _, args) => self.exprs(args, live),
            ExprKind::CallValue(callee, args) => {
                self.exprs(args, live);
                self.expr(callee, live);
            }
            ExprKind::Closure(_, captured) => captured.iter().for_each(|&id| live.insert(id)),
            ExprKind::CapCall(cap, _, args) => {
                live.insert(*cap);
                self.exprs(args, live);
            }
            ExprKind::Builtin(_, recv, args) => {
                self.exprs(args, live);
                self.expr(recv, live);
            }
            // Indexes, then arguments, then the walk from the root.
            ExprKind::Mutate(place, _, args) => {
                live.insert(place.root);
                self.exprs(args, live);
                self.indexes(place, live);
            }
            ExprKind::StructLit(_, inits) => {
                for (_, x) in inits.iter().rev() {
                    self.expr(x, live);
                }
            }
            // One arm runs, after the scrutinee; a binding is set before its arm's body.
            ExprKind::Match(scrut, arms) => {
                let mut joined = Live::new(self.size);
                for arm in arms {
                    let mut l = live.clone();
                    self.expr(&arm.body, &mut l);
                    binds(&arm.pat, &mut |id| self.kill(id, &mut l));
                    let dead = |s| self.sh.owns(&scrut.ty) && !self.any_live(s, &l);
                    if matches!(scrut.kind, ExprKind::Local(s) if dead(s)) {
                        self.moves.released.insert(arm);
                    }
                    joined.union(&l);
                }
                *live = joined;
                self.expr(scrut, live);
            }
        }
    }
}

/// Calls `f` with each local `p` binds.
pub(crate) fn binds(p: &Pat, f: &mut impl FnMut(LocalId)) {
    match p {
        Pat::Bind(id) => f(*id),
        Pat::Variant(_, ps) => ps.iter().for_each(|p| binds(p, f)),
        // Every alternative binds the same locals.
        Pat::Or(alts) => binds(&alts[0], f),
        Pat::Wild | Pat::Int(_) | Pat::Str(_) | Pat::Bool(_) => {}
    }
}

/// Whether `e` reads, writes or declares local `id` anywhere in it.
pub(crate) fn mentions(e: &Expr, id: LocalId) -> bool {
    let mut found = false;
    each_local(e, &mut |l, _| found |= l == id);
    found
}

/// Calls `f` with every local `e` mentions, and whether that mention declares it (`let`, a
/// `for` variable, a pattern's binding).
fn each_local(e: &Expr, f: &mut impl FnMut(LocalId, bool)) {
    match &e.kind {
        ExprKind::Local(id) => f(*id, false),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Unit
        | ExprKind::FnRef(_)
        | ExprKind::MapNew => {}
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => each_local(x, f),
        ExprKind::Contract(c) => {
            each_local(&c.cond, f);
            c.shown.iter().for_each(|(_, x)| each_local(x, f));
        }
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            each_local(a, f);
            each_local(b, f);
        }
        ExprKind::If(cond, then, els) => {
            each_local(cond, f);
            each_local_block(then, f);
            if let Some(els) = els {
                each_local(els, f);
            }
        }
        ExprKind::Block(b) => each_local_block(b, f),
        ExprKind::Call(_, args) | ExprKind::List(args) | ExprKind::Variant(_, _, args) => {
            args.iter().for_each(|x| each_local(x, f))
        }
        ExprKind::CallValue(callee, args) | ExprKind::Builtin(_, callee, args) => {
            each_local(callee, f);
            args.iter().for_each(|x| each_local(x, f));
        }
        ExprKind::Closure(_, captured) => captured.iter().for_each(|&id| f(id, false)),
        ExprKind::CapCall(cap, _, args) => {
            f(*cap, false);
            args.iter().for_each(|x| each_local(x, f));
        }
        ExprKind::Mutate(place, _, args) => {
            each_local_place(place, f);
            args.iter().for_each(|x| each_local(x, f));
        }
        ExprKind::StructLit(_, inits) => inits.iter().for_each(|(_, x)| each_local(x, f)),
        ExprKind::Match(scrut, arms) => {
            each_local(scrut, f);
            for arm in arms {
                binds(&arm.pat, &mut |id| f(id, true));
                each_local(&arm.body, f);
            }
        }
    }
}

fn each_local_place(place: &ir::Place, f: &mut impl FnMut(LocalId, bool)) {
    f(place.root, false);
    for step in &place.steps {
        if let PlaceStep::Index(i, _) = step {
            each_local(i, f);
        }
    }
}

fn each_local_block(b: &ir::Block, f: &mut impl FnMut(LocalId, bool)) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let(id, init) => {
                each_local(init, f);
                f(*id, true);
            }
            StmtKind::Assign(place, _, value) => {
                each_local_place(place, f);
                each_local(value, f);
            }
            StmtKind::Return(value) => value.iter().for_each(|e| each_local(e, f)),
            StmtKind::While(cond, body, invs) => {
                invs.iter().for_each(|c| each_local(&c.cond, f));
                each_local(cond, f);
                each_local_block(body, f);
            }
            StmtKind::Loop(body) => each_local_block(body, f),
            StmtKind::ForList(x, xs, body) => {
                each_local(xs, f);
                f(*x, true);
                each_local_block(body, f);
            }
            StmtKind::ForRange(i, a, b, body, invs) => {
                each_local(a, f);
                each_local(b, f);
                f(*i, true);
                invs.iter().for_each(|c| each_local(&c.cond, f));
                each_local_block(body, f);
            }
            StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Expr(e) => each_local(e, f),
        }
    }
    if let Some(t) = &b.tail {
        each_local(t, f);
    }
}

/// Borrowed locals (C8b4, C8c8): for each function, which of its locals are borrowed, by
/// `LocalId`. A borrowed local holds a reference that is someone else's, so the function
/// neither drops nor moves it: a borrowed parameter is passed without an `rt_inc`, the caller
/// keeping its reference across the call; a borrowed `for` variable is the list's slot, kept by
/// the loop's reference to the list (a change to the list inside the body copies it, since the
/// loop holds it); a borrowed `match` binding is the scrutinee's part, kept by the scrutinee
/// local.
///
/// A pointer parameter is borrowed when its function reads it only where codegen uses a local
/// in place, without a reference of its own: an operand of a runtime operation, `==` or `+`, an
/// index or field base, a `match` scrutinee, the operand of `?`, a called `fn` value, the
/// receiver and function of a built-in taking one, a map key, the iterable of `for`, or an
/// argument for another borrowed parameter. A read anywhere else (a `let`, a return or a
/// block's value, an element, an owned argument, a capture) takes a reference, which an owned
/// parameter can hand over (a move) and a borrowed one would have to add; and a parameter that
/// is assigned or changed in place (a place write, a mutation, `+=`) stays owned, since that
/// drops or replaces the reference. Arguments for borrowed parameters are borrowed reads, so
/// this is a fixpoint: every pointer parameter starts borrowed and loses it when its function
/// reads it elsewhere, until nothing changes. A field of a struct parameter read where a
/// reference is taken, at that field's last use (`Moves::reads`), makes the parameter owned
/// (P16): the field then moves out, so a container taken from it and changed is unique; so does
/// a `match` on a parameter with an arm that releases it (`Moves::released`) and binds a part
/// read where a reference is taken (and then every binding of that arm is owned). P17: the
/// field only when it is a pointer (what `FuncGen::field` moves), and either only when some call
/// may pass the parameter a value the caller does not keep (`unique_args`); otherwise the part
/// is copied either way and an owned parameter would only add the caller's `inc` and the
/// callee's drop.
///
/// A `for` variable is borrowed under the same reading rule. A `match` binding is, when also
/// its scrutinee is a local that cannot change while the arm runs: a borrowed local itself, or
/// one no arm's body mentions (only the function's own code can assign, move or change a local,
/// and only the arm runs). Neither takes part in the fixpoint: a call sees only parameters.
pub(crate) fn borrowed(m: &ir::Module, sh: &Shapes) -> Vec<Vec<bool>> {
    let mv: Vec<Moves> = m.funcs.iter().map(|f| moves(f, sh)).collect();
    let unique = unique_args(m, &mv);
    let mut b: Vec<Vec<bool>> = m
        .funcs
        .iter()
        .map(|f| {
            let mut v: Vec<bool> = f.locals[..f.params as usize].iter().map(|l| sh.owns(&l.ty)).collect();
            v.resize(f.locals.len(), false);
            v
        })
        .collect();
    loop {
        let mut changed = false;
        for (i, f) in m.funcs.iter().enumerate() {
            let mut u = Uses {
                borrowed: &b,
                f,
                sh,
                moves: &mv[i],
                unique: &unique[i],
                owned: Live::new(f.locals.len()),
                for_vars: Vec::new(),
                bindings: Vec::new(),
            };
            u.block(&f.body);
            let Uses {
                owned,
                for_vars,
                bindings,
                ..
            } = u;
            let lent = &mut b[i];
            for (p, l) in lent.iter_mut().enumerate().take(f.params as usize) {
                if *l && owned.contains(LocalId(p as u32)) {
                    *l = false;
                    changed = true;
                }
            }
            let in_place = |id: LocalId| sh.owns(&f.locals[id.0 as usize].ty) && !owned.contains(id);
            for x in for_vars {
                lent[x.0 as usize] = in_place(x);
            }
            // In program order: a binding's scrutinee is declared, so decided, before it.
            for (id, s, mentioned) in bindings {
                lent[id.0 as usize] = in_place(id) && (lent[s.0 as usize] || !mentioned);
            }
        }
        if !changed {
            return b;
        }
    }
}

/// For each function's parameters, whether a call may pass one a value the caller does not
/// keep (P17): an argument that is not a read of a local live after it. Every parameter of
/// `main` and of a function used as a value or closure, whose callers are not all seen here.
fn unique_args(m: &ir::Module, mv: &[Moves]) -> Vec<Vec<bool>> {
    let mut u: Vec<Vec<bool>> = m.funcs.iter().map(|f| vec![false; f.params as usize]).collect();
    u[m.main.0 as usize].fill(true);
    for (f, moves) in m.funcs.iter().zip(mv) {
        each_expr_block(&f.body, &mut |e| match &e.kind {
            ExprKind::Call(g, args) => {
                for (x, unique) in args.iter().zip(&mut u[g.0 as usize]) {
                    let kept = matches!(x.kind, ExprKind::Local(_)) && !moves.reads.contains(&(x as *const Expr));
                    *unique |= !kept;
                }
            }
            ExprKind::FnRef(g) | ExprKind::Closure(g, _) => u[g.0 as usize].fill(true),
            _ => {}
        });
    }
    u
}

/// Calls `f` with every expression in `b`.
fn each_expr_block(b: &ir::Block, f: &mut impl FnMut(&Expr)) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let(_, e) | StmtKind::Expr(e) => each_expr(e, f),
            StmtKind::Assign(place, _, value) => {
                each_expr_place(place, f);
                each_expr(value, f);
            }
            StmtKind::Return(value) => value.iter().for_each(|e| each_expr(e, f)),
            StmtKind::While(cond, body, invs) => {
                invs.iter().for_each(|c| each_expr(&c.cond, f));
                each_expr(cond, f);
                each_expr_block(body, f);
            }
            StmtKind::Loop(body) => each_expr_block(body, f),
            StmtKind::ForList(_, xs, body) => {
                each_expr(xs, f);
                each_expr_block(body, f);
            }
            StmtKind::ForRange(_, a, b, body, invs) => {
                each_expr(a, f);
                each_expr(b, f);
                invs.iter().for_each(|c| each_expr(&c.cond, f));
                each_expr_block(body, f);
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &b.tail {
        each_expr(t, f);
    }
}

fn each_expr_place(place: &ir::Place, f: &mut impl FnMut(&Expr)) {
    for step in &place.steps {
        if let PlaceStep::Index(i, _) = step {
            each_expr(i, f);
        }
    }
}

fn each_expr(e: &Expr, f: &mut impl FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Local(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Unit
        | ExprKind::FnRef(_)
        | ExprKind::MapNew
        | ExprKind::Closure(..) => {}
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Assume(x) => each_expr(x, f),
        ExprKind::Contract(c) => {
            each_expr(&c.cond, f);
            c.shown.iter().for_each(|(_, x)| each_expr(x, f));
        }
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) | ExprKind::Assert(a, b) | ExprKind::AssertEq(a, b) => {
            each_expr(a, f);
            each_expr(b, f);
        }
        ExprKind::If(cond, then, els) => {
            each_expr(cond, f);
            each_expr_block(then, f);
            if let Some(els) = els {
                each_expr(els, f);
            }
        }
        ExprKind::Block(b) => each_expr_block(b, f),
        ExprKind::Call(_, args)
        | ExprKind::List(args)
        | ExprKind::Variant(_, _, args)
        | ExprKind::CapCall(_, _, args) => args.iter().for_each(|x| each_expr(x, f)),
        ExprKind::CallValue(callee, args) | ExprKind::Builtin(_, callee, args) => {
            each_expr(callee, f);
            args.iter().for_each(|x| each_expr(x, f));
        }
        ExprKind::Mutate(place, _, args) => {
            each_expr_place(place, f);
            args.iter().for_each(|x| each_expr(x, f));
        }
        ExprKind::StructLit(_, inits) => inits.iter().for_each(|(_, x)| each_expr(x, f)),
        ExprKind::Match(scrut, arms) => {
            each_expr(scrut, f);
            arms.iter().for_each(|arm| each_expr(&arm.body, f));
        }
    }
}

/// The locals of a function that are read where a reference is taken, or assigned or changed
/// in place.
struct Uses<'b> {
    borrowed: &'b [Vec<bool>],
    f: &'b ir::Func,
    sh: &'b Shapes<'b>,
    moves: &'b Moves,
    /// This function's parameters, from `unique_args`.
    unique: &'b [bool],
    owned: Live,
    /// The `for` variables declared, in program order.
    for_vars: Vec<LocalId>,
    /// The `match` bindings whose scrutinee is a read of a local, in program order: the
    /// binding, the scrutinee's local, and whether an arm's body mentions that local.
    bindings: Vec<(LocalId, LocalId, bool)>,
}

impl Uses<'_> {
    /// Whether a part moved out of local `id` can be its only reference: not a parameter whose
    /// every caller keeps the argument (P17).
    fn may_be_unique(&self, id: LocalId) -> bool {
        self.unique.get(id.0 as usize) != Some(&false)
    }

    /// `e` where its value is taken: a read of a local there takes a reference.
    fn owned(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Local(id) => self.owned.insert(*id),
            // A pointer field moved out of a struct local (`FuncGen::field`).
            ExprKind::Field(x, _)
                if self.sh.is_ptr(&e.ty)
                    && self.moves.reads.contains(&(&**x as *const Expr))
                    && matches!(x.kind, ExprKind::Local(id) if self.may_be_unique(id)) =>
            {
                self.owned(x)
            }
            _ => self.inner(e),
        }
    }

    /// `e` where a read of a local is used in place.
    fn borrowed(&mut self, e: &Expr) {
        if !matches!(e.kind, ExprKind::Local(_)) {
            self.inner(e);
        }
    }

    fn inner(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Local(id) => self.owned.insert(*id),
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Unit
            | ExprKind::FnRef(_)
            | ExprKind::MapNew => {}
            ExprKind::Unary(_, x) | ExprKind::Assume(x) => self.owned(x),
            // The shown values are passed to the runtime as `assert_eq`'s are.
            ExprKind::Contract(c) => {
                self.owned(&c.cond);
                c.shown.iter().for_each(|(_, x)| self.borrowed(x));
            }
            ExprKind::Field(x, _) | ExprKind::Try(x) => self.borrowed(x),
            // On pointers only `==`, `!=` and `+`, which borrow; the rest are on scalars.
            ExprKind::Binary(_, a, b, _)
            | ExprKind::Index(a, b)
            | ExprKind::Assert(a, b)
            | ExprKind::AssertEq(a, b) => {
                self.borrowed(a);
                self.borrowed(b);
            }
            ExprKind::If(cond, then, els) => {
                self.owned(cond);
                self.block(then);
                if let Some(els) = els {
                    self.owned(els);
                }
            }
            ExprKind::Block(b) => self.block(b),
            ExprKind::Call(f, args) => {
                for (x, &lent) in args.iter().zip(&self.borrowed[f.0 as usize]) {
                    match lent {
                        true => self.borrowed(x),
                        false => self.owned(x),
                    }
                }
            }
            ExprKind::List(args) | ExprKind::Variant(_, _, args) => args.iter().for_each(|x| self.owned(x)),
            ExprKind::StructLit(_, inits) => inits.iter().for_each(|(_, x)| self.owned(x)),
            ExprKind::CallValue(callee, args) => {
                self.borrowed(callee);
                args.iter().for_each(|x| self.owned(x));
            }
            ExprKind::Closure(_, captured) => captured.iter().for_each(|&id| self.owned.insert(id)),
            ExprKind::CapCall(_, _, args) => args.iter().for_each(|x| self.borrowed(x)),
            ExprKind::Builtin(_, recv, args) => {
                self.borrowed(recv);
                args.iter().for_each(|x| self.borrowed(x));
            }
            ExprKind::Mutate(place, op, args) => {
                self.place(place);
                let key = matches!(
                    op,
                    ir::Mut::MapInsert | ir::Mut::MapRemove | ir::Mut::ListSortBy | ir::Mut::ListSortByKey
                );
                for (i, x) in args.iter().enumerate() {
                    match key && i == 0 {
                        true => self.borrowed(x),
                        false => self.owned(x),
                    }
                }
            }
            ExprKind::Match(scrut, arms) => {
                self.borrowed(scrut);
                if let ExprKind::Local(s) = scrut.kind {
                    let mentioned = arms.iter().any(|arm| mentions(&arm.body, s));
                    for arm in arms {
                        binds(&arm.pat, &mut |id| self.bindings.push((id, s, mentioned)));
                    }
                }
                arms.iter().for_each(|arm| self.owned(&arm.body));
                // P16: an arm that releases the scrutinee local and takes a reference to a part
                // of it moves that part out, so the scrutinee is owned, and the arm's other
                // bindings too (a borrowed one would keep the scrutinee).
                if let ExprKind::Local(s) = scrut.kind {
                    for arm in arms {
                        let mut taken = false;
                        binds(&arm.pat, &mut |id| {
                            taken |= self.sh.owns(&self.f.locals[id.0 as usize].ty) && self.owned.contains(id)
                        });
                        if taken && self.moves.released.contains(&(arm as *const ir::Arm)) && self.may_be_unique(s) {
                            self.owned.insert(s);
                            binds(&arm.pat, &mut |id| self.owned.insert(id));
                        }
                    }
                }
            }
        }
    }

    /// A place written or changed: its root is replaced or made unique.
    fn place(&mut self, place: &ir::Place) {
        self.owned.insert(place.root);
        for step in &place.steps {
            if let PlaceStep::Index(i, _) = step {
                self.owned(i);
            }
        }
    }

    fn block(&mut self, b: &ir::Block) {
        for s in &b.stmts {
            match &s.kind {
                StmtKind::Let(_, init) => self.owned(init),
                // `x += y` borrows `y`; a place's `+=` evaluates it as an operand.
                StmtKind::Assign(place, op, value) => {
                    self.place(place);
                    match *op == Some(ir::BinOp::Concat) && place.steps.is_empty() {
                        true => self.borrowed(value),
                        false => self.owned(value),
                    }
                }
                StmtKind::Return(value) => value.iter().for_each(|e| self.owned(e)),
                StmtKind::While(cond, body, invs) => {
                    invs.iter().for_each(|c| self.owned(&c.cond));
                    self.owned(cond);
                    self.block(body);
                }
                StmtKind::Loop(body) => self.block(body),
                StmtKind::ForList(x, xs, body) => {
                    self.borrowed(xs);
                    self.for_vars.push(*x);
                    self.block(body);
                }
                StmtKind::ForRange(_, a, b, body, invs) => {
                    self.owned(a);
                    self.owned(b);
                    invs.iter().for_each(|c| self.owned(&c.cond));
                    self.block(body);
                }
                StmtKind::Break | StmtKind::Continue => {}
                StmtKind::Expr(e) => self.owned(e),
            }
        }
        if let Some(t) = &b.tail {
            self.owned(t);
        }
    }
}
