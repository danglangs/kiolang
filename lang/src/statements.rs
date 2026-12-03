//! The SQL statements a function passes to a `Db` grant (H68): the string literals it gives a
//! statement method, and how many statement arguments are built at run time.
use crate::ast::{Expr, ExprKind};
use crate::check::{Program, Ty};
use crate::report::{leaf_of, origins, walk_block, Node};

/// The `Db` methods whose first argument is a statement (`transaction`s: a list of them).
const ONE: [&str; 3] = ["query", "exec", "exec_rows"];
const MANY: [&str; 2] = ["transaction", "transaction_rows"];

/// What function `function` passes as statements to `main`'s grant `grant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statements {
    pub function: String,
    /// Each string literal passed as a statement (a constant's text included), in source order,
    /// each once.
    pub literals: Vec<String>,
    /// The statement arguments that are not literals (a `transaction` list's elements counted
    /// one by one; a list that is not written out counts one).
    pub dynamic: usize,
}

/// For each of `funcs`, what it passes as statements on its own leaves bound to `main`'s
/// parameter `grant` (`origins`), in the order of `funcs`.
pub fn statements(p: &Program, grant: &str, funcs: &[String]) -> Vec<Statements> {
    let origins = origins(p);
    let mut out = Vec::new();
    for f in funcs {
        let mut s = Statements {
            function: f.clone(),
            literals: Vec::new(),
            dynamic: 0,
        };
        if let Some(func) = p.funcs.get(f) {
            walk_block(&func.body, &mut |n| {
                let Node::Expr(e) = n else { return };
                let ExprKind::Method(recv, m, args) = &e.kind else {
                    return;
                };
                let many = MANY.contains(&m.as_str());
                if !(many || ONE.contains(&m.as_str())) || p.types.get(&recv.span) != Some(&Ty::Cap("Db".into())) {
                    return;
                }
                let bound = leaf_of(p, recv)
                    .and_then(|d| origins.get(&(f.clone(), d)))
                    .is_some_and(|gs| gs.contains(grant));
                let Some(arg) = args.first().filter(|_| bound) else {
                    return;
                };
                match (many, &resolved(p, arg).kind) {
                    (true, ExprKind::List(items)) => items.iter().for_each(|i| one(p, i, &mut s)),
                    (true, _) => s.dynamic += 1,
                    (false, _) => one(p, arg, &mut s),
                }
            });
        }
        out.push(s);
    }
    out
}

/// `e`, or the value of the constant it names.
fn resolved<'a>(p: &'a Program, e: &'a Expr) -> &'a Expr {
    match &e.kind {
        ExprKind::Name(_) | ExprKind::Module(..) => (p.item_uses.get(&e.span))
            .and_then(|k| p.consts.get(k))
            .map_or(e, |c| &c.value),
        _ => e,
    }
}

/// One statement argument into `s`.
fn one(p: &Program, e: &Expr, s: &mut Statements) {
    match &resolved(p, e).kind {
        ExprKind::Str(t) if !s.literals.contains(t) => s.literals.push(t.clone()),
        ExprKind::Str(_) => {}
        _ => s.dynamic += 1,
    }
}
