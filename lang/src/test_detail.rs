//! What a test's body states (H72): its string and integer literals, and each `assert` or
//! `assert_eq` it calls with the expected side's value when that is a literal.
use crate::ast::{Expr, ExprKind};
use crate::check::Program;
use crate::report::{walk_block, Node};

/// A literal of a test's body: an integer (`-1` and `b'a'` included) or a string, unescaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lit {
    Int(i64),
    Str(String),
}

/// One `assert` or `assert_eq` call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assert {
    /// `assert` or `assert_eq`.
    pub call: &'static str,
    /// `assert_eq`'s right side when it is a literal, else its left; `assert`'s condition's
    /// literal side when it is `a == b`. `None` when there is no such literal.
    pub expected: Option<Lit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Detail {
    /// Each literal of the body once, in source order (comments are not in the AST).
    pub literals: Vec<Lit>,
    /// Each call site in the body, in source order: one in a loop once, one in a function the
    /// test calls not at all.
    pub asserts: Vec<Assert>,
}

/// Function `test`'s detail, `None` if `p` has no such function.
pub fn detail(p: &Program, test: &str) -> Option<Detail> {
    let f = p.funcs.get(test)?;
    let mut d = Detail::default();
    // The integer under a `-` already taken as a negative literal.
    let mut negated = None;
    walk_block(&f.body, &mut |n| {
        let Node::Expr(e) = n else { return };
        if negated == Some(e.span) {
            return;
        }
        if let ExprKind::Unary("-", a) = &e.kind {
            negated = Some(a.span);
        }
        if let Some(l) = lit(e) {
            if !d.literals.contains(&l) {
                d.literals.push(l);
            }
        }
        let ExprKind::Call(callee, args) = &e.kind else {
            return;
        };
        // A local named `assert` hides the built-in; only a local's callee has a type.
        let call = match &callee.kind {
            ExprKind::Name(c) if !p.types.contains_key(&callee.span) && c == "assert" => "assert",
            ExprKind::Name(c) if !p.types.contains_key(&callee.span) && c == "assert_eq" => "assert_eq",
            _ => return,
        };
        let expected = match (call, args.as_slice()) {
            ("assert_eq", [a, b]) => lit(b).or_else(|| lit(a)),
            ("assert", [c, _]) => match &c.kind {
                ExprKind::Binary("==", a, b, _) => lit(b).or_else(|| lit(a)),
                _ => None,
            },
            _ => None,
        };
        d.asserts.push(Assert { call, expected });
    });
    Some(d)
}

fn lit(e: &Expr) -> Option<Lit> {
    match &e.kind {
        ExprKind::Int(n) => Some(Lit::Int(*n)),
        ExprKind::Unary("-", a) => match a.kind {
            ExprKind::Int(n) => Some(Lit::Int(n.wrapping_neg())),
            _ => None,
        },
        ExprKind::Str(s) => Some(Lit::Str(s.clone())),
        _ => None,
    }
}

/// Whether test `test` can fail on a value (H73): it returns a `Result`, or it or a function it
/// may run calls `assert` or `assert_eq`. A test that does neither and reaches no contract
/// passes whatever its code computes.
pub fn asserts(p: &Program, test: &str) -> bool {
    if p.sigs
        .get(test)
        .is_some_and(|s| matches!(s.ret, crate::check::Ty::Result(..)))
    {
        return true;
    }
    crate::report::reachable(p, [test]).iter().any(|k| {
        let Some(f) = p.funcs.get(k) else { return false };
        let mut found = false;
        walk_block(&f.body, &mut |n| {
            let Node::Expr(e) = n else { return };
            if let ExprKind::Call(callee, _) = &e.kind {
                found |= matches!(&callee.kind, ExprKind::Name(c) if !p.types.contains_key(&callee.span) && (c == "assert" || c == "assert_eq"));
            }
        });
        found
    })
}
