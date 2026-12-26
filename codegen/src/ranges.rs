//! What an `Int` can hold (P29): an `Int` `+` or `-` skips its overflow check where its operands'
//! ranges show the exact result fits in an `i64`.
//!
//! A range `(lo, hi)` holds every value an expression can yield without stopping the run. A
//! local's range (`locals`) covers every value written to it anywhere in the function (a
//! parameter's: its argument's, for an inlined call), so it holds at every read whatever the
//! path. Conditions add facts (`facts`): in the body of `while x < e`, `if x < e` and on the
//! right of `x < e &&`, `x`'s value is below `e`'s greatest. Codegen keeps a fact until a
//! statement that writes its local, as bounds.rs does; the bound is a number taken when the
//! condition ran, so a later write to a local `e` reads does not matter.

use crate::bounds::{self, Write};
use lang::ir::{self, BinOp, Builtin, Expr, ExprKind, LocalId, Ty};

pub(crate) type Range = (i64, i64);
pub(crate) const FULL: Range = (i64::MIN, i64::MAX);

/// `(lo, hi)` in `i128`, clamped to `i64`: a result past it stops the run, so yields nothing.
fn clamp(lo: i128, hi: i128) -> Range {
    let c = |x: i128| x.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    (c(lo), c(hi))
}

/// Whether `a op b` (`+` or `-`) cannot overflow for any operands in `ra` and `rb`.
pub(crate) fn fits(op: BinOp, ra: Range, rb: Range) -> bool {
    let (lo, hi) = arith(op, ra, rb);
    lo >= i64::MIN as i128 && hi <= i64::MAX as i128
}

fn arith(op: BinOp, (alo, ahi): Range, (blo, bhi): Range) -> (i128, i128) {
    let (alo, ahi, blo, bhi) = (alo as i128, ahi as i128, blo as i128, bhi as i128);
    match op {
        BinOp::Add => (alo + blo, ahi + bhi),
        _ => (alo - bhi, ahi - blo),
    }
}

fn hull(a: Range, b: Range) -> Range {
    (a.0.min(b.0), a.1.max(b.1))
}

fn meet(a: Range, b: Range) -> Range {
    // Empty only where no value reaches the code; any range is then sound.
    let r = (a.0.max(b.0), a.1.min(b.1));
    if r.0 <= r.1 {
        r
    } else {
        a
    }
}

/// Per local of `f`, a range holding every value it is given: the least one holding each
/// write's value, found by iterating from no values; a local still growing after a few rounds
/// gets `FULL`. A parameter starts with `seed`'s range, else `FULL`. A non-`Int` local: `FULL`.
pub(crate) fn locals(f: &ir::Func, seed: &[Range]) -> Vec<Range> {
    let mut writes = Vec::new();
    bounds::block_writes(&f.body, &mut |id, w| writes.push((id, w)));
    // A local only codegen writes (an invariant's iteration count) may hold any `Int`.
    let written: Vec<bool> = (0..f.locals.len())
        .map(|i| writes.iter().any(|(id, _)| id.0 as usize == i))
        .collect();
    let mut r: Vec<Option<Range>> = f
        .locals
        .iter()
        .enumerate()
        .map(|(i, l)| match (l.ty == Ty::Int, i < f.params as usize) {
            (true, true) => Some(seed.get(i).copied().unwrap_or(FULL)),
            (true, false) if written[i] => None,
            _ => Some(FULL),
        })
        .collect();
    let mut round = 0;
    loop {
        let mut grew = vec![false; r.len()];
        for &(id, w) in &writes {
            let local = |l: LocalId| r[l.0 as usize];
            let v = match w {
                Write::Set(e) => of_opt(e, &local),
                // `i` takes `a`, counts below `b`, and is `b` at an invariant's last check.
                Write::Range(a, b) => match (of_opt(a, &local), of_opt(b, &local)) {
                    (Some(a), Some(b)) => Some(hull(a, b)),
                    _ => None,
                },
                Write::Add(_) | Write::Elem | Write::Other => Some(FULL),
            };
            let i = id.0 as usize;
            let new = match (r[i], v) {
                (Some(old), Some(v)) => Some(hull(old, v)),
                (old, v) => old.or(v),
            };
            if new != r[i] {
                r[i] = new;
                grew[i] = true;
            }
        }
        if !grew.contains(&true) {
            break;
        }
        round += 1;
        if round >= 4 {
            for (x, g) in r.iter_mut().zip(&grew) {
                if *g {
                    *x = Some(FULL);
                }
            }
        }
    }
    r.into_iter().map(|x| x.unwrap_or(FULL)).collect()
}

/// The range of `Int` expression `e`, given each local's (`local`).
pub(crate) fn of(e: &Expr, local: &impl Fn(LocalId) -> Range) -> Range {
    of_opt(e, &|l| Some(local(l))).unwrap_or(FULL)
}

/// As `of`, where `None` is a local with no value yet (while `locals` iterates): an expression
/// reading one has none either.
fn of_opt(e: &Expr, local: &impl Fn(LocalId) -> Option<Range>) -> Option<Range> {
    if e.ty != Ty::Int {
        return Some(FULL);
    }
    let r = match &e.kind {
        ExprKind::Int(n) => (*n, *n),
        ExprKind::Local(id) => return local(*id),
        ExprKind::Unary(ir::UnOp::Neg, x) => {
            let (lo, hi) = of_opt(x, local)?;
            clamp(-(hi as i128), -(lo as i128))
        }
        ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), a, b, _) => {
            let (lo, hi) = arith(*op, of_opt(a, local)?, of_opt(b, local)?);
            clamp(lo, hi)
        }
        // A remainder is smaller than the divisor and has the dividend's sign.
        ExprKind::Binary(BinOp::Rem, a, b, _) => {
            let (alo, _) = of_opt(a, local)?;
            let (blo, bhi) = of_opt(b, local)?;
            let m = (blo as i128).abs().max((bhi as i128).abs()) - 1;
            match m < 0 {
                // `% 0` stops the run.
                true => FULL,
                false => clamp(if alo >= 0 { 0 } else { -m }, m),
            }
        }
        // `Bytes` elements.
        ExprKind::Index(b, _) if b.ty == Ty::Bytes => (0, 255),
        ExprKind::Builtin(b, recv, args) => {
            let arg = |i: usize| of_opt(&args[i], local);
            match b {
                // A length is a 32-bit count.
                Builtin::BytesLen | Builtin::StrLen | Builtin::ListLen => (0, u32::MAX as i64),
                Builtin::IntCmp => (-1, 1),
                Builtin::IntAbs => (0, i64::MAX),
                Builtin::IntMin | Builtin::IntMax => {
                    let (x, y) = (of_opt(recv, local)?, arg(0)?);
                    match b {
                        Builtin::IntMin => (x.0.min(y.0), x.1.min(y.1)),
                        _ => (x.0.max(y.0), x.1.max(y.1)),
                    }
                }
                // `x.within(lo, hi)` is in `lo..hi`.
                Builtin::IntWithin => {
                    let (lo, hi) = (arg(0)?, arg(1)?);
                    (lo.0, hi.1.saturating_sub(1).max(lo.0))
                }
                // Not negative if either operand is not: at most that operand.
                Builtin::IntBitAnd => match (of_opt(recv, local)?, arg(0)?) {
                    ((xlo, xhi), (ylo, yhi)) if xlo >= 0 && ylo >= 0 => (0, xhi.min(yhi)),
                    ((xlo, xhi), _) if xlo >= 0 => (0, xhi),
                    (_, (ylo, yhi)) if ylo >= 0 => (0, yhi),
                    _ => FULL,
                },
                // Two values not negative: below the power of two above both.
                Builtin::IntBitOr | Builtin::IntBitXor => match (of_opt(recv, local)?, arg(0)?) {
                    ((xlo, xhi), (ylo, yhi)) if xlo >= 0 && ylo >= 0 => {
                        let m = xhi.max(yhi) as u64;
                        (0, u64::MAX.checked_shr(m.leading_zeros()).unwrap_or(0) as i64)
                    }
                    _ => FULL,
                },
                // Arithmetic: toward 0 for `x >= 0`, toward -1 below; by a known count, exact.
                Builtin::IntShr => {
                    let (lo, hi) = of_opt(recv, local)?;
                    match arg(0)? {
                        (k, k2) if k == k2 && (0..64).contains(&k) => (lo >> k, hi >> k),
                        _ => (lo.min(0), hi.max(0)),
                    }
                }
                // By a known count, of values not negative that keep their high bits.
                Builtin::IntShl => {
                    let (lo, hi) = of_opt(recv, local)?;
                    match arg(0)? {
                        (k, k2) if k == k2 && (0..64).contains(&k) && lo >= 0 && hi <= i64::MAX >> k => {
                            (lo << k, hi << k)
                        }
                        _ => FULL,
                    }
                }
                _ => FULL,
            }
        }
        _ => FULL,
    };
    Some(r)
}

/// The facts `(x, range)` that `cond` being true gives, where `cond` or an operand of its `&&`s
/// compares local `x` with an expression: `x < e`, `x <= e`, `x > e`, `x >= e`, `x == e`, either
/// way round. Dropped where `cond` or `rest` (run after it, before the code using the facts) may
/// write `x`. `local` is what is known before `cond` runs.
pub(crate) fn facts(cond: &Expr, rest: &[&Expr], local: &impl Fn(LocalId) -> Range, out: &mut Vec<(LocalId, Range)>) {
    let mut found = Vec::new();
    conjuncts(cond, local, &mut found);
    let kept = |&(x, _): &(LocalId, Range)| {
        !bounds::expr_writes(cond, x, x) && !rest.iter().any(|e| bounds::expr_writes(e, x, x))
    };
    out.extend(found.into_iter().filter(kept));
}

fn conjuncts(cond: &Expr, local: &impl Fn(LocalId) -> Range, out: &mut Vec<(LocalId, Range)>) {
    let ExprKind::Binary(op, a, b, _) = &cond.kind else {
        return;
    };
    if *op == BinOp::And {
        conjuncts(a, local, out);
        conjuncts(b, local, out);
        return;
    }
    if a.ty != Ty::Int {
        return;
    }
    // `e > x` as `x < e`.
    let (op, x, e) = match (&a.kind, &b.kind) {
        (ExprKind::Local(x), _) => (*op, *x, &**b),
        (_, ExprKind::Local(x)) => match op {
            BinOp::Lt => (BinOp::Gt, *x, &**a),
            BinOp::Le => (BinOp::Ge, *x, &**a),
            BinOp::Gt => (BinOp::Lt, *x, &**a),
            BinOp::Ge => (BinOp::Le, *x, &**a),
            op => (*op, *x, &**a),
        },
        _ => return,
    };
    let (lo, hi) = of(e, local);
    let r = match op {
        // `x < e` with `e` at most `hi`: `x` at most `hi - 1`; `e` = MIN: never true.
        BinOp::Lt => (i64::MIN, hi.saturating_sub(1)),
        BinOp::Le => (i64::MIN, hi),
        BinOp::Gt => (lo.saturating_add(1), i64::MAX),
        BinOp::Ge => (lo, i64::MAX),
        BinOp::Eq => (lo, hi),
        _ => return,
    };
    out.push((x, r));
}

/// `x`'s range: its own (`locals`), not negative if `nonneg` says so, and each fact on it.
pub(crate) fn local(x: LocalId, own: &[Range], nonneg: &[bool], facts: &[(LocalId, Range)]) -> Range {
    let mut r = own[x.0 as usize];
    if nonneg.get(x.0 as usize) == Some(&true) {
        r = meet(r, (0, i64::MAX));
    }
    for &(y, f) in facts {
        if y == x {
            r = meet(r, f);
        }
    }
    r
}

/// The length facts (P30) `(xs, k)`, each saying `xs.len() >= k` for a `List` or `Bytes` local
/// `xs`, that `cond` evaluating to `holds` gives: when true, from `cond` or an operand of its
/// `&&`s; when false, from `cond` or an operand of its `||`s (`!` flips). Each comparison is
/// `xs.len()` with an `Int` expression `e`, either way round, and `k` is a number taken from
/// `e`'s range (`local`: what is known while `cond` runs): `len >= e`, `len == e` and a false
/// `len < e` or `len != e` give `len >= e >= lo`; `len > e` and a false `len <= e` give
/// `len >= lo + 1`. Since `k` is a number, a later write to a local `e` reads does not matter.
/// Dropped where `cond` or `rest` (run after it, before the code using the facts) may change
/// `xs`'s length or rebind it (`bounds::expr_len_writes`); only the function's own code can.
pub(crate) fn len_facts(
    cond: &Expr,
    holds: bool,
    rest: &[&Expr],
    local: &impl Fn(LocalId) -> Range,
    out: &mut Vec<(LocalId, i64)>,
) {
    let mut found = Vec::new();
    len_parts(cond, holds, local, &mut found);
    let kept = |&(x, _): &(LocalId, i64)| {
        !bounds::expr_len_writes(cond, x) && !rest.iter().any(|e| bounds::expr_len_writes(e, x))
    };
    out.extend(found.into_iter().filter(kept));
}

fn len_parts(cond: &Expr, holds: bool, local: &impl Fn(LocalId) -> Range, out: &mut Vec<(LocalId, i64)>) {
    let (op, a, b) = match &cond.kind {
        ExprKind::Unary(ir::UnOp::Not, x) => return len_parts(x, !holds, local, out),
        ExprKind::Binary(op, a, b, _) => (*op, &**a, &**b),
        _ => return,
    };
    // Both operands of a true `&&` or a false `||` are evaluated and hold as `holds`.
    match (op, holds) {
        (BinOp::And, true) | (BinOp::Or, false) => {
            len_parts(a, holds, local, out);
            len_parts(b, holds, local, out);
            return;
        }
        _ => {}
    }
    if a.ty != Ty::Int {
        return;
    }
    // `e < xs.len()` as `xs.len() > e`.
    let (op, x, e) = match (len_local(a), len_local(b)) {
        (Some(x), _) => (op, x, b),
        (_, Some(x)) => match op {
            BinOp::Lt => (BinOp::Gt, x, a),
            BinOp::Le => (BinOp::Ge, x, a),
            BinOp::Gt => (BinOp::Lt, x, a),
            BinOp::Ge => (BinOp::Le, x, a),
            op => (op, x, a),
        },
        _ => return,
    };
    let lo = of(e, local).0;
    let k = match (op, holds) {
        (BinOp::Ge | BinOp::Eq, true) | (BinOp::Lt | BinOp::Ne, false) => lo,
        (BinOp::Gt, true) | (BinOp::Le, false) => lo.saturating_add(1),
        _ => return,
    };
    if k > 0 {
        out.push((x, k));
    }
}

/// `xs` when `e` is `xs.len()` on a `List` or `Bytes` local `xs`.
fn len_local(e: &Expr) -> Option<LocalId> {
    match &e.kind {
        ExprKind::Builtin(Builtin::ListLen | Builtin::BytesLen, xs, _) => match xs.kind {
            ExprKind::Local(xs) => Some(xs),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `xs[i]` is in bounds for local `xs` where `facts` hold and `i` is in range `ri`:
/// `0 <= lo` and `hi < k` for some fact `xs.len() >= k`, so `0 <= i <= hi < k <= xs.len()`.
pub(crate) fn len_ok(xs: LocalId, ri: Range, facts: &[(LocalId, i64)]) -> bool {
    ri.0 >= 0 && facts.iter().any(|&(y, k)| y == xs && ri.1 < k)
}
