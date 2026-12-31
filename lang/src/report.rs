use crate::ast::*;
use crate::check::{fn_cap, key, module_of, Program, Ty};
use crate::Span;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A use of a capability leaf: a method it may call, or the leaf passed to a capability-taking
/// `fn` parameter `op` (L53) at `pos`, a parameter position of `op`'s type (`0`, or `0.db` for a
/// field of a capability struct parameter), with the verb passed for each `Str` position of
/// `op`. What `op` does with it is resolved at each caller, which names the function.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Method(String),
    Via {
        op: String,
        pos: String,
        verbs: Vec<(usize, String)>,
    },
}

/// Uses reachable on each capability leaf, keyed by (function, leaf path). A leaf is a
/// capability parameter (`d`) or a field of a capability struct parameter (`env.db`). A closure
/// written as the argument of a capability-taking `fn` parameter is a function here too, keyed
/// by `closure_key`, its capability parameters its leaves (L53).
type Uses = BTreeMap<(String, String), BTreeSet<Use>>;

/// The call graph read for authority, one set of maps every derivation shares (L32): each
/// capability method a function calls on one of its own leaves, and each call edge from a
/// function to another with its binding map, each leaf of the callee that receives a leaf of the
/// caller. A leaf argument binds a capability parameter; a capability struct passed whole binds
/// each field to the same field; a literal binds each field to the leaf written for it. An edge
/// also carries the verb passed for each `Str` parameter of the callee (P7c): an HTTP method's
/// verb `$m` is the callee's fixed parameter `m` (`fixed_strs`), read per call as that verb.
/// And the function passed for each capability-taking `fn` parameter of the callee (L53).
#[derive(Default)]
struct Edges {
    direct: Vec<(String, String, Use)>,
    calls: Vec<Call>,
    /// Each closure written as a `fn` argument: its key, its leaves and its parameter names.
    closures: Vec<ClosureInfo>,
}

/// A capability-taking closure's key, its leaves (path and type) and its parameter names.
type ClosureInfo = (String, Vec<(String, String)>, Vec<String>);

struct Call {
    from: String,
    to: String,
    map: Map,
    verbs: Vec<(String, String)>,
    /// Each capability-taking `fn` parameter of the callee and what the call passes for it.
    fns: Vec<(String, FnArg)>,
}

/// What a call passes for a capability-taking `fn` parameter: a named function by key, a
/// closure literal by `closure_key`, or the caller's own parameter of that type, resolved at
/// the caller's callers in turn.
enum FnArg {
    Named(String),
    Closure(String),
    Param(String),
}

/// A call edge's binding map: each `(callee leaf, caller leaf)`.
type Map = Vec<(String, String)>;

/// A closure written in function `name` as the argument of a capability-taking `fn` parameter
/// (L53): its body's uses are its own, resolved into each caller's line.
struct CapClosure {
    span: Span,
    key: String,
    /// Its parameter names, in order.
    params: Vec<String>,
    leaves: Vec<(String, String)>,
    /// Its `Str` parameters no binding in its body shadows: a verb read from one is `$m`.
    fixed: BTreeSet<String>,
}

/// The key of the closure at `span` in function `name`: no function is named like it.
fn closure_key(name: &str, span: Span) -> String {
    format!("{name}{{closure {}}}", span.start)
}

fn is_closure_key(k: &str) -> bool {
    k.contains('{')
}

/// The closures of function `f` (named `name`) that take a capability, in source order.
fn cap_closures(p: &Program, name: &str, f: &Fn) -> Vec<CapClosure> {
    let mut out = Vec::new();
    walk_block(&f.body, &mut |n| {
        let Node::Expr(x) = n else { return };
        let (ExprKind::Closure(ps, body), Some(ty @ Ty::Fn(tys, _))) = (&x.kind, p.types.get(&x.span)) else {
            return;
        };
        if !fn_cap(ty) {
            return;
        }
        let names: Vec<&str> = ps.iter().map(|q| q.name.as_str()).collect();
        let mut bound = BTreeSet::new();
        walk(body, &mut |n| match n {
            Node::Let(x, _) | Node::Bind(x) => _ = bound.insert(x),
            Node::Assign(t, _, _) => bound.extend(root(t)),
            Node::Expr(_) | Node::Loop(..) => {}
        });
        let fixed = (names.iter().zip(tys))
            .filter(|(q, t)| **t == Ty::Str && !bound.contains(**q))
            .map(|(q, _)| q.to_string())
            .collect();
        out.push(CapClosure {
            span: x.span,
            key: closure_key(name, x.span),
            params: names.iter().map(|q| q.to_string()).collect(),
            leaves: crate::check::leaves(&p.fields, &names, tys),
            fixed,
        });
    });
    out
}

/// Whether `inner` lies inside closure span `outer`, the closure's own node excluded.
fn inside(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.start <= inner.start && inner.end <= outer.end && outer != inner
}

fn edges(p: &Program) -> Edges {
    let mut e = Edges::default();
    for (name, f) in &p.funcs {
        let closures = cap_closures(p, name, f);
        for c in &closures {
            e.closures.push((c.key.clone(), c.leaves.clone(), c.params.clone()));
        }
        let f_fixed = fixed_strs(p, name);
        walk_block(&f.body, &mut |n| {
            let Node::Expr(x) = n else { return };
            // A node inside a capability-taking closure is that closure's (the innermost);
            // the fixed `Str` parameters in scope are the function's and each enclosing one's.
            let enclosing: Vec<&CapClosure> = closures.iter().filter(|c| inside(c.span, x.span)).collect();
            let owner = enclosing
                .iter()
                .max_by_key(|c| c.span.start)
                .map_or(name.as_str(), |c| c.key.as_str());
            let mut fixed = f_fixed.clone();
            fixed.extend(enclosing.iter().flat_map(|c| c.fixed.iter().map(String::as_str)));
            match &x.kind {
                ExprKind::Method(recv, m, args) => {
                    let Some(d) = leaf_of(p, recv) else { return };
                    let ty = match p.types.get(&recv.span) {
                        Some(Ty::Cap(t)) => t.as_str(),
                        _ => "",
                    };
                    let http = ty == "Http";
                    let mut direct = |d: String, m: String| e.direct.push((owner.to_string(), d, Use::Method(m)));
                    match (http, m.as_str(), args.first()) {
                        // L35: built in over these two.
                        (false, "header", _) if ty == "Incoming" => {
                            direct(d.clone(), "header_names".into());
                            direct(d, "header_values".into());
                        }
                        (true, "send", Some(v)) => direct(d, format!("send {}", verb(p, &fixed, v))),
                        (true, "send_all", Some(l)) => {
                            for v in send_all_verbs(p, f, &fixed, l) {
                                direct(d.clone(), format!("send_all {v}"));
                            }
                        }
                        _ => direct(d, m.clone()),
                    }
                }
                ExprKind::Call(callee, args) => {
                    // `op(api, "POST", ..)` through a capability-taking `fn` parameter (L53):
                    // each leaf passed is used `via op` at that position, with the verbs.
                    if let (ExprKind::Name(op), Some(Ty::Fn(tys, _)), None) =
                        (&callee.kind, p.types.get(&callee.span), p.item_uses.get(&callee.span))
                    {
                        let mut verbs = Vec::new();
                        for (j, (arg, ty)) in args.iter().zip(tys).enumerate() {
                            if *ty == Ty::Str {
                                verbs.push((j, verb(p, &fixed, arg)));
                            }
                        }
                        for (j, (arg, ty)) in args.iter().zip(tys).enumerate() {
                            let bound = match ty {
                                Ty::Cap(_) | Ty::CapParam(_) => {
                                    leaf_of(p, arg).map(|d| (j.to_string(), d)).into_iter().collect()
                                }
                                Ty::Group(k) => group_arg(p, k, &j.to_string(), arg),
                                _ => Vec::new(),
                            };
                            for (pos, d) in bound {
                                let via = Use::Via {
                                    op: op.clone(),
                                    pos,
                                    verbs: verbs.clone(),
                                };
                                e.direct.push((owner.to_string(), d, via));
                            }
                        }
                        return;
                    }
                    // `Some(x)` and the like are calls on names that are not functions. A
                    // generic function's parameter `c: C` with `C: Cap` (L57) is what the
                    // argument is in this instance: a capability leaf, or a capability struct
                    // whose fields bind `c.key` to the caller's leaves (`uses_at` reads `c`'s
                    // uses for them).
                    let Some(g) = callee_key(name, callee) else { return };
                    let (Some(g_fn), Some(sig)) = (p.funcs.get(&g), p.sigs.get(&g)) else {
                        return;
                    };
                    let (mut map, mut verbs, mut fns) = (Vec::new(), Vec::new(), Vec::new());
                    for ((arg, param), ty) in args.iter().zip(&g_fn.params).zip(&sig.params) {
                        let ty = match ty {
                            Ty::CapParam(_) => p.types.get(&arg.span).unwrap_or(ty),
                            _ => ty,
                        };
                        match ty {
                            Ty::Cap(_) | Ty::CapParam(_) => {
                                map.extend(leaf_of(p, arg).map(|d| (param.name.clone(), d)))
                            }
                            Ty::Group(k) => map.extend(group_arg(p, k, &param.name, arg)),
                            Ty::Str => verbs.push((param.name.clone(), verb(p, &fixed, arg))),
                            _ if fn_cap(ty) => fns.extend(fn_arg(p, name, arg).map(|a| (param.name.clone(), a))),
                            _ => {}
                        }
                    }
                    if !map.is_empty() {
                        e.calls.push(Call {
                            from: owner.to_string(),
                            to: g,
                            map,
                            verbs,
                            fns,
                        });
                    }
                }
                _ => {}
            }
        });
    }
    e
}

/// What `arg`, written in function `name` for a capability-taking `fn` parameter, is: the
/// checker allows exactly a function name, a closure literal or the function's own parameter.
fn fn_arg(p: &Program, name: &str, arg: &Expr) -> Option<FnArg> {
    if let ExprKind::Closure(..) = &arg.kind {
        return Some(FnArg::Closure(closure_key(name, arg.span)));
    }
    if let Some(k) = p.item_uses.get(&arg.span).filter(|k| p.funcs.contains_key(*k)) {
        return Some(FnArg::Named(k.clone()));
    }
    match &arg.kind {
        ExprKind::Name(op) => Some(FnArg::Param(op.clone())),
        // Any other shape would leave a `via` unresolved: the checker admits none.
        k => unreachable!("a capability-taking `fn` argument is a function name, a closure or a parameter, not {k:?}"),
    }
}

/// The leaf of `h` (a function by key, or a closure of `closures`) at position `pos` of its
/// parameters, and its parameter names: `0` is its first parameter, `0.db` that parameter's
/// field `db`.
fn leaf_at(p: &Program, closures: &[ClosureInfo], h: &str, pos: &str) -> Option<(String, Vec<String>)> {
    let names: Vec<String> = match p.funcs.get(h) {
        Some(f) => f.params.iter().map(|q| q.name.clone()).collect(),
        None => closures.iter().find(|(k, _, _)| k == h)?.2.clone(),
    };
    let (j, field) = pos.split_once('.').map_or((pos, None), |(j, f)| (j, Some(f)));
    let name = names.get(j.parse::<usize>().ok()?)?;
    let leaf = match field {
        Some(f) => format!("{name}.{f}"),
        None => name.clone(),
    };
    Some((leaf, names))
}

/// The binding map of a capability struct `k` argument `arg` to parameter `param` of the callee:
/// a parameter passed whole binds field to field, a literal each field to its written leaf.
fn group_arg(p: &Program, k: &str, param: &str, arg: &Expr) -> Map {
    let inits = match (&arg.kind, p.types.get(&arg.span)) {
        (ExprKind::Name(g), Some(Ty::Group(_))) => {
            return (p.fields[k].iter())
                .map(|(f, _)| (format!("{param}.{f}"), format!("{g}.{f}")))
                .collect()
        }
        (ExprKind::StructLit(_, inits, _), Some(Ty::Group(_))) => inits,
        (ExprKind::Module(_, inner), Some(Ty::Group(_))) => match &inner.kind {
            ExprKind::StructLit(_, inits, _) => inits,
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    (inits.iter())
        .filter_map(|(f, x)| leaf_of(p, x).map(|d| (format!("{param}.{f}"), d)))
        .collect()
}

/// What a program may do: per function, each capability parameter that calls something with the
/// methods it may call (in parameter order); and `main`'s parameters as `(name, type)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authority {
    pub funcs: BTreeMap<String, Vec<(String, BTreeSet<String>)>>,
    pub main: Vec<(String, String)>,
}

/// One line per function: its capability parameters and the methods they may call, including
/// through helpers. Reads the checked AST only.
pub fn report(p: &Program) -> String {
    print(&authority(p))
}

/// `entry_authority` printed as `report` prints: one line, `main : ..`.
pub fn entry_report(p: &Program, entry: &str) -> String {
    print(&entry_authority(p, entry))
}

/// A library's report (LIB10): `authority`'s line for each `pub fn` of the root file, which has
/// no `main`; private helpers and modules' functions are left out.
pub fn library_report(p: &Program) -> String {
    let mut a = authority(p);
    a.funcs.retain(|k, _| !k.contains("::") && p.funcs[k].public);
    let width = a.funcs.keys().map(|n| n.len()).max().unwrap_or(0) + 1;
    lines(a.funcs.iter(), width, |k| contract_note(p, k)).join("\n")
}

fn print(a: &Authority) -> String {
    let width = a.funcs.keys().map(|n| n.len()).max().unwrap_or(0) + 1;
    lines(a.funcs.iter(), width, |_| String::new()).join("\n")
}

type Line<'a> = (&'a String, &'a Vec<(String, BTreeSet<String>)>);

/// `name : uses`, the name padded to `width`, then `note(name)`.
fn lines<'a>(
    funcs: impl Iterator<Item = Line<'a>>,
    width: usize,
    note: impl std::ops::Fn(&str) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, params) in funcs {
        let used = if params.is_empty() {
            "none".to_string()
        } else {
            uses_str(params)
        };
        lines.push(format!("{name:<width$}: {used}{}", note(name)));
    }
    lines
}

/// What `kio check` says after the line of a function with a contract (L54): the clauses are
/// evaluated under `kio test`, never by `kio run`. Empty for a function without one.
/// With invariants (L58): `(contract: 4 clauses, 2 invariants, ..)`, or `(2 invariants, ..)`.
fn contract_note(p: &Program, k: &str) -> String {
    let f = &p.funcs[k];
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if !f.contract.is_empty() {
        parts.push(format!("contract: {}", plural(f.contract.len(), "clause")));
    }
    match invariant_count(f) {
        0 => {}
        n => parts.push(plural(n, "invariant")),
    }
    match parts.is_empty() {
        true => String::new(),
        false => format!("  ({}, checked in tests)", parts.join(", ")),
    }
}

/// The report `kio check` prints (P8), as parts. `report` prints every function and is what the
/// host checks a run against; this view is never checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    /// `main`'s line, then each function `main` reaches that uses a capability, has a contract
    /// or has an invariant (L58).
    pub main: Vec<String>,
    /// Each function only a test reaches that uses a capability, has a contract or has an
    /// invariant (test functions are left out).
    pub tests: Vec<String>,
    /// Functions reached, from `main` or a test, that use no capability and have no contract
    /// and no invariant.
    pub no_capability: usize,
    /// Functions nothing reaches, and how many of them use a capability.
    pub unreached: usize,
    pub unreached_with_capability: usize,
}

impl Shown {
    /// The lines; then, after a blank line, `reached only from tests:` and its lines; then, after
    /// a blank line, a count of the rest.
    pub fn text(&self) -> String {
        let mut out = self.main.clone();
        if !self.tests.is_empty() {
            out.extend(["".into(), "reached only from tests:".into()]);
            out.extend(self.tests.iter().cloned());
        }
        let mut rest = Vec::new();
        let (quiet, unreached, caps) = (self.no_capability, self.unreached, self.unreached_with_capability);
        if quiet > 0 {
            rest.push(format!(
                "{quiet} more use{} no capability",
                if quiet == 1 { "s" } else { "" }
            ));
        }
        if unreached > 0 {
            let with = match caps {
                0 => String::new(),
                n => format!(" ({n} use{} a capability)", if n == 1 { "s" } else { "" }),
            };
            rest.push(format!(
                "{unreached} {} unreached{with}",
                if unreached == 1 { "is" } else { "are" }
            ));
        }
        if !rest.is_empty() {
            out.extend(["".into(), format!("{}; --all lists every function", rest.join(", "))]);
        }
        out.join("\n")
    }
}

/// `shown(p).text()`: what `kio check` prints.
pub fn shown_report(p: &Program) -> String {
    shown(p).text()
}

/// `init` (L36) and `main`, each function they reach that uses a capability or has a contract
/// (L54) or an invariant (L58), each only a test reaches that does, and counts of the rest.
pub fn shown(p: &Program) -> Shown {
    let a = authority(p);
    let from_main = reachable(p, ENTRIES);
    let from_tests = reachable(p, p.funcs.iter().filter(|(_, f)| f.test).map(|(k, _)| k.as_str()));
    let (mut main, mut tests, mut s) = (Vec::new(), Vec::new(), Shown::default());
    let entries = usize::from(p.has_init());
    for line @ (k, params) in &a.funcs {
        match (from_main.contains(k), from_tests.contains(k)) {
            _ if k == "init" && p.has_init() => main.insert(0, line),
            _ if k == "main" => main.insert(entries, line),
            (false, false) => {
                s.unreached += 1;
                s.unreached_with_capability += usize::from(!params.is_empty());
            }
            _ if params.is_empty() && p.funcs[k].contract.is_empty() && invariant_count(&p.funcs[k]) == 0 => {
                s.no_capability += 1
            }
            (true, _) => main.push(line),
            (false, true) => tests.push(line),
        }
    }
    let width = main.iter().chain(&tests).map(|(n, _)| n.len()).max().unwrap_or(0) + 1;
    s.main = lines(main.into_iter(), width, |k| contract_note(p, k));
    s.tests = lines(tests.into_iter(), width, |k| contract_note(p, k));
    s
}

/// The functions the host calls: `main`, and `init` before it (L36). A root `init` that is not
/// an entry (a test) is no function `authority` lists, so it reaches nothing here.
pub(crate) const ENTRIES: [&str; 2] = ["init", "main"];

/// Every function a call of `roots` may run, `roots` included. A function counts once a reached
/// body names it, called or not: as a value passed, returned or stored in a struct, list or map,
/// in a closure (called or not) or in dead code, under any type arguments. A name is taken as the
/// checker resolved it; one it did not record (a local holding a function value, say) is taken as
/// the function of that spelling in the body's own module, as the checker would resolve it. A
/// module path `web::f` names only `web::f`, never the caller's own `f`.
pub fn reachable<'a>(p: &Program, roots: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let generic = |s: &Span| p.instances.get(s).map(|(g, _)| g.as_str());
    reach(&|k| p.funcs.get(k), &generic, &p.item_uses, roots, false)
}

/// `reachable`, also through each reached function's `requires` and `ensures` (its loop
/// invariants are in its body): what a call may run with contracts checked, as a test runs.
pub fn reachable_with_contracts<'a>(p: &Program, roots: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let generic = |s: &Span| p.instances.get(s).map(|(g, _)| g.as_str());
    reach(&|k| p.funcs.get(k), &generic, &p.item_uses, roots, true)
}

/// `reachable` before a `Program` exists (the checker's L41 rule): `func` gives each function's
/// body by key, `generic` the generic function a span names, as `Program::instances`; with
/// `contracts`, its `requires` and `ensures` too.
pub(crate) fn reach<'f, 'a>(
    func: &dyn std::ops::Fn(&str) -> Option<&'f Fn>,
    generic: &dyn std::ops::Fn(&Span) -> Option<&'f str>,
    item_uses: &HashMap<Span, String>,
    roots: impl IntoIterator<Item = &'a str>,
    contracts: bool,
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<String> = roots.into_iter().map(String::from).collect();
    while let Some(k) = todo.pop() {
        let Some(f) = func(&k) else { continue };
        if !seen.insert(k.clone()) {
            continue;
        }
        let module = module_of(&k);
        // The inner name of each `web::f` seen: resolved by its `Module` expression, not here.
        let mut pathed = HashSet::new();
        let mut visit = |n: Node| {
            let Node::Expr(e) = n else { return };
            todo.extend(generic(&e.span).map(String::from));
            let resolved = item_uses.get(&e.span);
            todo.extend(resolved.cloned());
            match &e.kind {
                ExprKind::Name(g) | ExprKind::Turbofish(g, _) if resolved.is_none() && !pathed.contains(&e.span) => {
                    todo.push(key(module, g).into_owned())
                }
                ExprKind::Module(m, inner) => {
                    if let ExprKind::Name(g) | ExprKind::Turbofish(g, _) = &inner.kind {
                        pathed.insert(inner.span);
                        todo.push(format!("{m}::{g}"));
                    }
                }
                _ => {}
            }
        };
        walk_block(&f.body, &mut visit);
        if contracts {
            f.contract.iter().for_each(|c| walk(&c.expr, &mut visit));
        }
    }
    seen
}

/// The constants, structs and enums the functions `funcs` name, by key: each constant one reads,
/// each struct or enum in its signature or the type of an expression in its body, and those a
/// struct's fields or an enum's payloads hold, in turn.
pub fn items_used<'a>(p: &Program, funcs: impl IntoIterator<Item = &'a String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut tys: Vec<Ty> = Vec::new();
    for k in funcs {
        let Some(f) = p.funcs.get(k) else { continue };
        let s = f.span;
        let inside = |t: &crate::Span| t.file == s.file && t.start >= s.start && t.end <= s.end;
        let consts = (p.item_uses.iter()).filter(|(t, item)| inside(t) && p.consts.contains_key(*item));
        out.extend(consts.map(|(_, item)| item.clone()));
        tys.extend(p.types.iter().filter(|(t, _)| inside(t)).map(|(_, ty)| ty.clone()));
        if let Some(sig) = p.sigs.get(k) {
            tys.extend(sig.params.iter().cloned());
            tys.push(sig.ret.clone());
        }
    }
    while let Some(t) = tys.pop() {
        match t {
            Ty::Group(k) => _ = out.insert(k),
            Ty::Struct(k, args) | Ty::Enum(k, args) => {
                tys.extend(args);
                if out.insert(k.clone()) {
                    tys.extend(p.fields.get(&k).into_iter().flatten().map(|(_, t)| t.clone()));
                    tys.extend(p.variants.get(&k).into_iter().flatten().flat_map(|(_, ts)| ts.clone()));
                }
            }
            Ty::Option(a) | Ty::List(a) => tys.push(*a),
            Ty::Result(a, b) | Ty::Map(a, b) | Ty::HashMap(a, b) => tys.extend([*a, *b]),
            Ty::Fn(ps, r) => {
                tys.extend(ps);
                tys.push(*r);
            }
            _ => {}
        }
    }
    out
}

/// RT3a: whether a call to function `key` can pass it a function value: a parameter's type
/// holds a function type, directly or in a struct's field, an enum's payload or an element, or
/// is a type parameter, which an instance may fix to one.
pub fn takes_fn(p: &Program, key: &str) -> bool {
    let mut seen = HashSet::new();
    (p.sigs.get(key)).is_some_and(|s| s.params.iter().any(|t| holds_fn(p, t, true, &mut seen)))
}

/// Whether a value of `ty` can hold a function. In a field or payload (`top` false), a type
/// parameter is the type's own, so its type arguments say.
fn holds_fn<'a>(p: &'a Program, ty: &'a Ty, top: bool, seen: &mut HashSet<&'a str>) -> bool {
    let mut walk = |t| holds_fn(p, t, top, seen);
    match ty {
        Ty::Fn(..) => true,
        Ty::Param(_) => top,
        Ty::Option(t) | Ty::List(t) => walk(t),
        Ty::Result(t, e) | Ty::Map(t, e) | Ty::HashMap(t, e) => walk(t) || walk(e),
        Ty::Struct(_, args) | Ty::Enum(_, args) if args.iter().any(&mut walk) => true,
        Ty::Struct(k, _) | Ty::Enum(k, _) => {
            let fields = p.fields.get(k).into_iter().flatten().map(|(_, t)| t);
            let payloads = p.variants.get(k).into_iter().flatten().flat_map(|(_, ts)| ts);
            seen.insert(k) && fields.chain(payloads).any(|t| holds_fn(p, t, false, seen))
        }
        _ => false,
    }
}

/// Each comparison and logical operator in function `key`'s body (`<`, `<=`, `>`, `>=`, `==`,
/// `!=`, `&&`, `||`): the span of its left operand, of its right, and the operator.
pub fn operators(p: &Program, key: &str) -> Vec<(crate::Span, crate::Span, &'static str)> {
    let mut out = Vec::new();
    let Some(f) = p.funcs.get(key) else { return out };
    // An invariant's operators are its own sites, as a clause's (`ContractClause::ops`).
    let mut inside = Vec::new();
    walk_block(&f.body, &mut |n| {
        if let Node::Loop(invs, ..) = n {
            inside.extend(invs.iter().map(|v| v.span));
        }
    });
    walk_block(&f.body, &mut |n| {
        if let Node::Expr(Expr {
            kind: ExprKind::Binary(op @ ("<" | "<=" | ">" | ">=" | "==" | "!=" | "&&" | "||"), l, r, _),
            ..
        }) = n
        {
            if !inside
                .iter()
                .any(|v| v.file == l.span.file && v.start <= l.span.start && l.span.end <= v.end)
            {
                out.push((l.span, r.span, *op));
            }
        }
    });
    out
}

/// What a `ContractClause` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClauseKind {
    Requires,
    Ensures,
    /// A loop invariant (L58).
    Invariant,
}

/// A contract clause (H73) or a loop invariant (L58), as `kio test` and `kio review` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractClause {
    /// The function's key.
    pub function: String,
    pub kind: ClauseKind,
    /// An invariant's loop: 1-based among the function's loops that carry one, in source
    /// order of their keyword, an outer loop before its inner ones. 0 for a clause.
    pub loop_index: usize,
    /// 1-based among the function's clauses of its kind, in source order; an invariant's
    /// within its loop.
    pub index: usize,
    /// The clause as written.
    pub text: String,
    /// The whole attribute, as a violation reports it.
    pub span: crate::Span,
    /// It names no parameter and not `result`, so it says nothing about the call; an
    /// invariant: no local the loop assigns and not the range loop's variable.
    pub vacuous: bool,
    /// Each comparison and logical operator in it, as `operators`: where a clause mutant edits.
    pub ops: Vec<(crate::Span, crate::Span, &'static str)>,
}

impl ContractClause {
    pub fn kind(&self) -> &'static str {
        match self.kind {
            ClauseKind::Requires => "requires",
            ClauseKind::Ensures => "ensures",
            ClauseKind::Invariant => "invariant",
        }
    }
}

/// Each loop of `f` that carries an invariant (L58), in source order of its keyword (an outer
/// loop before its inner ones): its invariants, a range loop's variable, and its body.
fn invariant_loops(f: &Fn) -> Vec<(&[Invariant], Option<&str>, &Block)> {
    let mut out = Vec::new();
    walk_block(&f.body, &mut |n| match n {
        Node::Loop(invs, var, body) if !invs.is_empty() => out.push((invs, var, body)),
        _ => {}
    });
    out
}

/// The comparison and logical operators in `e`, and the names it reads.
fn clause_parts(e: &Expr) -> (Vec<(crate::Span, crate::Span, &'static str)>, Vec<&str>) {
    let (mut ops, mut names) = (Vec::new(), Vec::new());
    walk(e, &mut |n| {
        let Node::Expr(e) = n else { return };
        match &e.kind {
            ExprKind::Binary(op @ ("<" | "<=" | ">" | ">=" | "==" | "!=" | "&&" | "||"), l, r, _) => {
                ops.push((l.span, r.span, *op))
            }
            ExprKind::Name(x) => names.push(x.as_str()),
            _ => {}
        }
    });
    (ops, names)
}

/// Every contract clause of `p`, by function key, each function's in source order, then its
/// invariants (L58), by loop.
pub fn contract_clauses(p: &Program) -> Vec<ContractClause> {
    let mut keys: Vec<&String> = p.funcs.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for k in keys {
        let f = &p.funcs[k];
        let (mut requires, mut ensures) = (0, 0);
        for c in &f.contract {
            let n = if c.requires { &mut requires } else { &mut ensures };
            *n += 1;
            let (ops, names) = clause_parts(&c.expr);
            let named = |x: &&str| *x == "result" || f.params.iter().any(|q| q.name == *x);
            out.push(ContractClause {
                function: k.clone(),
                kind: if c.requires {
                    ClauseKind::Requires
                } else {
                    ClauseKind::Ensures
                },
                loop_index: 0,
                index: *n,
                text: c.text.clone(),
                span: c.span,
                vacuous: !names.iter().any(named),
                ops,
            });
        }
        for (l, (invs, var, body)) in invariant_loops(f).into_iter().enumerate() {
            let assigned = assigned(body);
            for (i, v) in invs.iter().enumerate() {
                let (ops, names) = clause_parts(&v.expr);
                let live = |x: &&str| Some(*x) == var || assigned.contains(x);
                out.push(ContractClause {
                    function: k.clone(),
                    kind: ClauseKind::Invariant,
                    loop_index: l + 1,
                    index: i + 1,
                    text: v.text.clone(),
                    span: v.span,
                    vacuous: !names.iter().any(live),
                    ops,
                });
            }
        }
    }
    out
}

/// The locals block `b` assigns or changes with a method (`push`, `insert`, ..), by their root
/// name.
fn assigned(b: &Block) -> BTreeSet<&str> {
    const CHANGES: [&str; 10] = [
        "push",
        "pop",
        "insert",
        "remove",
        "extend",
        "extend_back",
        "sort",
        "sort_by",
        "sort_by_key",
        "reverse",
    ];
    let mut out = BTreeSet::new();
    walk_block(b, &mut |n| match n {
        Node::Assign(t, _, _) => out.extend(root(t)),
        Node::Expr(Expr {
            kind: ExprKind::Method(recv, m, _),
            ..
        }) if CHANGES.contains(&m.as_str()) => out.extend(root(recv)),
        _ => {}
    });
    out
}

/// How many invariants `f`'s loops carry (L58).
fn invariant_count(f: &Fn) -> usize {
    invariant_loops(f).iter().map(|(invs, ..)| invs.len()).sum()
}

/// `hook send POST PUT, log write`: an `Http` method's verbs follow it once; `via op` comes
/// after the methods (L53).
fn uses_str(params: &[(String, BTreeSet<String>)]) -> String {
    let parts: Vec<String> = params
        .iter()
        .map(|(d, ms)| {
            let mut words = vec![d.as_str()];
            let mut last = "";
            let (vias, methods): (Vec<&String>, Vec<&String>) = ms.iter().partition(|m| m.starts_with("via "));
            for m in methods.into_iter().chain(vias) {
                let (name, verb) = split_verb(m);
                if name != last {
                    words.push(name);
                    last = name;
                }
                words.extend(verb);
            }
            words.join(" ")
        })
        .collect();
    parts.join(", ")
}

/// `send PUT` is (`send`, `PUT`); a method without a verb is itself.
fn split_verb(m: &str) -> (&str, Option<&str>) {
    m.split_once(' ').map_or((m, None), |(n, v)| (n, Some(v)))
}

/// What `new` changes in `old`'s authority; every list is empty when nothing changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthorityDiff {
    /// One line per grant (`main` parameter) whose authority changed, in `new`'s order, then the
    /// removed ones: `+ stripe: Hmac (verify)` for a new grant, with the methods `main` reaches on
    /// it through any function; `~ db: Db (+query -get)` for methods gained and lost on a grant
    /// of the same name and type; `- x: Dir (read)`. A grant whose type changed is one removed
    /// and one added.
    pub grants: Vec<String>,
    /// Per function by name, the capability methods added (`+ handle: env.admin matches`) and
    /// dropped (`- ..`), each leaf by its path. A function on one side only counts in full;
    /// leaves are matched across the versions by `match_leaves`.
    pub funcs: Vec<String>,
    /// Per leaf of each function `main` reaches, its origins (the `main` grants bound to it on
    /// some path) where they changed, in `new`'s order (L32).
    pub bindings: Vec<Binding>,
    /// Some line adds authority.
    pub added: bool,
    /// Some grant line adds authority.
    pub grant_added: bool,
    /// Some binding adds authority: a leaf gained an origin no grant line shows as new.
    pub binding_added: bool,
}

/// A leaf of a function whose origins changed, or a leaf new in this version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub function: String,
    pub leaf: String,
    /// The `main` grants bound to it now; never empty.
    pub from: Vec<String>,
    /// Those bound in the base; `None` for a leaf new in this version.
    pub was: Option<Vec<String>>,
    /// It gained an origin that is not a new grant (one a `+` grant line already shows).
    pub adds: bool,
    /// Its change is a `main` grant renamed: an origin removed from `main` for one added.
    pub renamed: bool,
}

impl Binding {
    /// `~ f: d from y (was x)`; nothing for a new leaf.
    pub fn line(&self) -> Option<String> {
        let was = self.was.as_ref()?;
        Some(format!(
            "~ {}: {} from {} (was {})",
            self.function,
            self.leaf,
            self.from.join(", "),
            was.join(", ")
        ))
    }
}

impl AuthorityDiff {
    /// The header over binding lines when they add and no grant line does: what tells a
    /// rebinding apart from a grant-effect change.
    pub fn binding_header(&self) -> Option<String> {
        if !self.binding_added || self.grant_added {
            return None;
        }
        let grants = if self.grants.is_empty() {
            "grants unchanged"
        } else {
            "no grant added"
        };
        let mut names: Vec<&str> = (self.bindings.iter().filter(|b| b.adds))
            .map(|b| b.function.as_str())
            .collect();
        names.dedup();
        Some(format!("{grants}; capability binding changed: {}", names.join(", ")))
    }

    /// The functions whose binding lines are folded under a grant's `-`/`+` pair (a rename).
    pub fn renamed(&self) -> Option<String> {
        let mut names: Vec<&str> = (self.bindings.iter().filter(|b| b.renamed))
            .map(|b| b.function.as_str())
            .collect();
        names.dedup();
        (!names.is_empty()).then(|| format!("  bindings follow the rename: {}", names.join(", ")))
    }

    /// The binding lines shown: those that add always; the rest (an origin lost, a gain a `+`
    /// grant line covers) with `detail` or when no grant line shows anything.
    pub fn binding_lines(&self, detail: bool) -> Vec<String> {
        let all = detail || self.grants.is_empty();
        (self.bindings.iter())
            .filter(|b| !b.renamed && (b.adds || all))
            .filter_map(Binding::line)
            .collect()
    }

    /// The lines `kio check --base` prints: one per changed grant (a rename's folded bindings
    /// under them); then, with `detail` or when those lines do not show every addition, a blank
    /// line and one per changed function; then the binding lines, under their header when they
    /// add and no grant line does. And whether the function lines are included.
    pub fn lines(&self, detail: bool) -> (Vec<String>, bool) {
        let funcs = detail || (self.added && !self.grant_added) || self.grants.is_empty();
        let mut out = self.grants.clone();
        out.extend(self.renamed());
        if funcs && !self.funcs.is_empty() {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.extend(self.funcs.iter().cloned());
        }
        let bindings = self.binding_lines(detail);
        if !bindings.is_empty() {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.extend(self.binding_header().map(|h| format!("derived  {h}")));
            out.extend(bindings);
        }
        (out, funcs)
    }

    /// What `kio check --base` prints on stdout: `lines`, then whether authority was added
    /// (exit 3), only removed, or covered.
    pub fn text(&self, detail: bool) -> String {
        if self.grants.is_empty() && self.funcs.is_empty() && self.bindings.iter().all(|b| b.was.is_none()) {
            return "no change in authority".into();
        }
        let (mut out, funcs) = self.lines(detail);
        let last = if !self.added {
            // A gain a base method covers (P6) is shown but adds nothing; judged by the lines printed.
            match out.iter().any(|l| l.contains(" is covered by ")) {
                true => "no authority added",
                false => "authority removed only",
            }
        } else if funcs || self.funcs.is_empty() {
            "authority added (exit 3)"
        } else {
            "authority added (exit 3); --detail lists each function"
        };
        out.push(last.into());
        out.join("\n")
    }
}

/// The leaves of one function matched across two versions: each leaf of `new` with the leaf of
/// `old` it is, if any, in `new`'s order. First by identical path; then, among the leaves still
/// unmatched on both sides, by (short name, type) when that pair is unique among the unmatched
/// on each side. For a program without groups both passes reduce to the parameter name.
pub fn match_leaves(old: &[(String, String)], new: &[(String, String)]) -> Vec<(String, Option<String>)> {
    let short = |path: &str| path.rsplit('.').next().unwrap_or_default().to_string();
    let mut old_left: Vec<&(String, String)> = old.iter().collect();
    let mut out: Vec<(String, Option<String>)> = new.iter().map(|(n, _)| (n.clone(), None)).collect();
    for (n, _) in new {
        if let Some(i) = old_left.iter().position(|(o, _)| o == n) {
            out.iter_mut().find(|(m, _)| m == n).unwrap().1 = Some(old_left.remove(i).0.clone());
        }
    }
    let unmatched: Vec<&(String, String)> = (new.iter())
        .filter(|(n, _)| out.iter().any(|(m, o)| m == n && o.is_none()))
        .collect();
    for (n, ty) in &unmatched {
        let key = (short(n), ty);
        if unmatched.iter().filter(|(m, t)| (short(m), t) == key).count() != 1 {
            continue;
        }
        let olds: Vec<usize> = (old_left.iter().enumerate())
            .filter(|(_, (o, t))| (short(o), t) == key)
            .map(|(i, _)| i)
            .collect();
        if let [i] = olds[..] {
            out.iter_mut().find(|(m, _)| m == n).unwrap().1 = Some(old_left.remove(i).0.clone());
        }
    }
    out
}

/// Every capability method with the methods that cover it: a gained method that a covering
/// one already reached on the same grant (or function parameter) in the base is not new
/// authority (P6, open_questions #208). Every caps.wit method is listed; `[]` is standalone
/// (`create_dir` too: no other method makes a directory, H43; `rename` too: it removes one name
/// and makes another, which no one method covers, H86).
/// An `Http` method carries its verb (P7, #219): a verb is covered by the same verb or `*` on
/// a covering method, and by `*` on its own; `*` only by `*`. `get` is `GET`.
pub const COVERS: &[(&str, &str, &[&str])] = &[
    ("Dir", "read", &[]),
    ("Dir", "create", &["write"]),
    ("Dir", "list", &[]),
    ("Dir", "write", &[]),
    ("Dir", "remove", &[]),
    ("Dir", "exists", &["read"]),
    ("Dir", "append", &["write"]),
    ("Dir", "create_dir", &[]),
    ("Dir", "read_range", &["read"]),
    ("Dir", "stat", &["read"]),
    ("Dir", "rename", &[]),
    ("Http", "get", &["send", "send_all"]),
    ("Http", "send", &["send_all"]),
    ("Http", "send_all", &["send"]),
    ("Incoming", "method", &[]),
    ("Incoming", "target", &[]),
    ("Incoming", "header_names", &[]),
    ("Incoming", "header_values", &[]),
    ("Incoming", "body", &[]),
    ("Incoming", "peer", &[]),
    ("Incoming", "body_len", &["body"]),
    ("Incoming", "body_range", &["body"]),
    ("Outgoing", "send", &[]),
    ("Outgoing", "begin", &["send"]),
    ("Outgoing", "write", &["send"]),
    ("Outgoing", "end", &["send"]),
    ("Kv", "get", &["scan"]),
    ("Kv", "set", &[]),
    ("Kv", "delete", &[]),
    ("Kv", "keys", &["scan"]),
    ("Kv", "swap", &[]),
    ("Kv", "scan", &[]),
    ("Kv", "add", &[]),
    ("WsMessage", "kind", &[]),
    ("WsMessage", "conn", &[]),
    ("WsMessage", "data", &[]),
    ("WsMessage", "target", &[]),
    ("WsMessage", "header", &[]),
    ("WsSend", "text", &["binary"]),
    ("WsSend", "binary", &["text"]),
    ("WsSend", "close", &["text", "binary"]),
    ("Rng", "bytes", &[]),
    ("Rng", "int", &[]),
    ("Clock", "now_ms", &[]),
    ("Clock", "sleep_ms", &[]),
    ("Log", "write", &[]),
    ("Db", "query", &["exec_rows", "transaction_rows"]),
    ("Db", "exec", &["transaction", "exec_rows", "transaction_rows"]),
    ("Db", "exec_rows", &["transaction_rows"]),
    ("Db", "transaction", &["exec", "exec_rows", "transaction_rows"]),
    ("Db", "transaction_rows", &["exec_rows"]),
    ("Hmac", "sign", &[]),
    ("Hmac", "verify", &["sign"]),
    ("Secret", "matches", &[]),
    ("Value", "get", &[]),
];

/// Of `gains` on a capability of type `ty` (`None`: nothing is covered), whether any is
/// uncovered by `base`, and a note for each covered one: `create is covered by write`.
fn split_gains(ty: Option<&str>, gains: &BTreeSet<String>, base: &BTreeSet<String>) -> (bool, Vec<String>) {
    let mut uncovered = false;
    let mut notes = Vec::new();
    for m in gains {
        let (name, verb) = split_verb(m);
        let verb = verb.or((ty == Some("Http") && name == "get").then_some("GET"));
        let mut by: Vec<String> = Vec::new();
        if verb.is_some_and(|v| v != "*") && name != "get" {
            by.push(format!("{name} *"));
        }
        let row = COVERS.iter().find(|(t, n, _)| Some(*t) == ty && *n == name);
        for c in row.map_or(&[][..], |(_, _, by)| by) {
            match verb {
                Some(v) => by.extend([format!("{c} {v}"), format!("{c} *")]),
                None => by.push(c.to_string()),
            }
        }
        by.dedup();
        match by.iter().find(|c| base.contains(*c)) {
            Some(c) => notes.push(format!("{m} is covered by {c}")),
            None => uncovered = true,
        }
    }
    (uncovered, notes)
}

/// `; a is covered by b, ..`, or nothing.
fn notes_str(notes: &[String]) -> String {
    if notes.is_empty() {
        String::new()
    } else {
        format!("; {}", notes.join(", "))
    }
}

/// The capability type of leaf `d` of function `f`.
fn param_ty(p: &Program, f: &str, d: &str) -> Option<String> {
    p.funcs
        .contains_key(f)
        .then(|| p.leaves(f))?
        .into_iter()
        .find(|(e, _)| e == d)
        .map(|(_, t)| t)
}

/// The authority `new` has that `old` lacks, and the reverse. A gained method covered by one
/// the base reached on the same grant (or function parameter) carries a note and adds nothing.
/// Only functions `main` reaches count (P8): code no run can call adds no authority.
pub fn report_diff(old_p: &Program, new_p: &Program) -> AuthorityDiff {
    let (old, new) = (main_authority(old_p), main_authority(new_p));
    let mut diff = AuthorityDiff::default();
    for g @ (d, ty) in &new.main {
        let ms = reached(&new, d);
        if !old.main.contains(g) {
            diff.grants.push(format!("+ {d}: {ty}{}", in_parens(ms)));
            diff.grant_added = true;
            continue;
        }
        let was = reached(&old, d);
        let gains: BTreeSet<String> = ms.difference(&was).cloned().collect();
        let (uncovered, notes) = split_gains(Some(ty), &gains, &was);
        let gained: Vec<String> = gains.iter().map(|m| format!("+{m}")).collect();
        let lost: Vec<String> = was.difference(&ms).map(|m| format!("-{m}")).collect();
        if !gained.is_empty() || !lost.is_empty() {
            diff.grant_added |= uncovered;
            let items = in_parens([gained, lost].concat());
            diff.grants.push(format!("~ {d}: {ty}{items}{}", notes_str(&notes)));
        }
    }
    diff.added = diff.grant_added;
    for (d, ty) in old.main.iter().filter(|g| !new.main.contains(g)) {
        diff.grants.push(format!("- {d}: {ty}{}", in_parens(reached(&old, d))));
    }
    let only_in = |a: &Authority, b: &Authority| -> Vec<String> {
        (a.main.iter().filter(|g| !b.main.contains(g)))
            .map(|(d, _)| d.clone())
            .collect()
    };
    let (new_grants, removed_grants) = (only_in(&new, &old), only_in(&old, &new));
    let (old_origins, new_origins) = (origins(old_p), origins(new_p));
    // Rename candidates: the binding's index, its leaf's type and its (lost, gained) grants.
    let mut candidates: Vec<(usize, String, (String, String))> = Vec::new();
    let none = Vec::new();
    let names: BTreeSet<&String> = old.funcs.keys().chain(new.funcs.keys()).collect();
    for name in names {
        let (o, n) = (
            old.funcs.get(name).unwrap_or(&none),
            new.funcs.get(name).unwrap_or(&none),
        );
        let leaves = |p: &Program| match p.funcs.contains_key(name.as_str()) {
            true => p.leaves(name),
            false => Vec::new(),
        };
        let (ol, nl) = (leaves(old_p), leaves(new_p));
        let matched = match_leaves(&ol, &nl);
        // Each leaf of a side with the matching leaf of the other, in the side's order.
        let partner = |sign: char, d: &str| -> Option<String> {
            match sign {
                '+' => matched.iter().find(|(m, _)| m == d)?.1.clone(),
                _ => matched
                    .iter()
                    .find(|(_, o)| o.as_deref() == Some(d))
                    .map(|(m, _)| m.clone()),
            }
        };
        for (sign, a, b) in [('+', n, o), ('-', o, n)] {
            let (mut only, mut notes, mut uncovered) = (Vec::new(), Vec::new(), false);
            for (d, ms) in a {
                let other = partner(sign, d);
                let theirs = other
                    .as_ref()
                    .and_then(|e| b.iter().find(|(f, _)| f == e))
                    .map(|(_, t)| t);
                let ms: BTreeSet<String> = ms
                    .iter()
                    .filter(|m| !theirs.is_some_and(|t| t.contains(*m)))
                    .cloned()
                    .collect();
                if ms.is_empty() {
                    continue;
                }
                if sign == '+' {
                    // Covered only by the base's methods on a leaf of the same type.
                    let ty = param_ty(new_p, name, d)
                        .filter(|t| other.as_ref().and_then(|e| param_ty(old_p, name, e)).as_ref() == Some(t));
                    let (u, n) = split_gains(ty.as_deref(), &ms, theirs.unwrap_or(&BTreeSet::new()));
                    uncovered |= u;
                    notes.extend(n);
                }
                only.push((d.clone(), ms));
            }
            if !only.is_empty() {
                diff.added |= uncovered;
                diff.funcs
                    .push(format!("{sign} {name}: {}{}", uses_str(&only), notes_str(&notes)));
            }
        }
        // (c) The origins of each leaf `main` reaches, against its matched leaf's in the base.
        if ENTRIES.contains(&name.as_str()) {
            continue;
        }
        for (leaf, old_leaf) in &matched {
            let Some(from) = new_origins.get(&(name.clone(), leaf.clone())) else {
                continue;
            };
            let was = old_leaf
                .as_ref()
                .and_then(|o| old_origins.get(&(name.clone(), o.clone())));
            if was.is_some_and(|w| w == from) {
                continue;
            }
            let (gained, lost): (Vec<&String>, Vec<&String>) = match was {
                Some(w) => (from.difference(w).collect(), w.difference(from).collect()),
                None => (Vec::new(), Vec::new()),
            };
            let adds = gained.iter().any(|g| !new_grants.contains(*g));
            // A rename candidate: one grant removed from `main` for one added, of this leaf's
            // type; decided below, over every leaf of that type.
            if let ([lost], [gained]) = (lost.as_slice(), gained.as_slice()) {
                if removed_grants.contains(*lost) && new_grants.contains(*gained) {
                    let ty = param_ty(new_p, name, leaf).unwrap_or_default();
                    candidates.push((diff.bindings.len(), ty, ((*lost).clone(), (*gained).clone())));
                }
            }
            diff.binding_added |= adds;
            diff.bindings.push(Binding {
                function: name.clone(),
                leaf: leaf.clone(),
                from: from.iter().cloned().collect(),
                was: was.map(|w| w.iter().cloned().collect()),
                adds,
                renamed: false,
            });
        }
    }
    // The mapping is a rename only when it is forced: every candidate leaf of one type swaps the
    // same (removed, added) pair. Two pairs of one type could as well be a crossed rebinding,
    // which no line forces a reading of: those lines print, and count as an addition.
    for (i, ty, _) in &candidates {
        let pairs: BTreeSet<&(String, String)> = (candidates.iter())
            .filter(|(_, t, _)| t == ty)
            .map(|(_, _, p)| p)
            .collect();
        let forced = pairs.len() == 1;
        diff.bindings[*i].renamed = forced;
        diff.bindings[*i].adds |= !forced;
        diff.binding_added |= !forced;
    }
    diff.added |= diff.binding_added;
    diff
}

/// The origins of each leaf of each function `main` reaches: the `main` grants bound to it on
/// some path, read forward along the edge maps (`passed`); `main`'s own leaves are the grants.
pub fn origins(p: &Program) -> BTreeMap<(String, String), BTreeSet<String>> {
    let mut out = all_origins(p);
    out.retain(|(f, _), _| !is_closure_key(f));
    out
}

/// `origins`, with the leaves of closures written as `fn` arguments (keyed by `closure_key`).
fn all_origins(p: &Program) -> BTreeMap<(String, String), BTreeSet<String>> {
    let e = edges(p);
    let uses = uses(p, &e);
    let mut out: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for (d, _) in grants(p) {
        for leaf in passed_in(p, &e, &uses, &d) {
            out.entry(leaf).or_default().insert(d.clone());
        }
    }
    out
}

/// `authority` of the functions `main` and `init` reach (P8).
fn main_authority(p: &Program) -> Authority {
    let mut a = authority(p);
    let from_main = reachable(p, ENTRIES);
    a.funcs.retain(|k, _| from_main.contains(k));
    a
}

/// The functions `main` reaches whose report line has one of `methods` on a parameter `main`'s
/// parameter `grant` is passed to (`passed`), `main`'s own `grant` included, in key order.
pub fn users(p: &Program, grant: &str, methods: &[&str]) -> Vec<String> {
    let a = main_authority(p);
    let to = passed(p, grant);
    let uses = |f: &String, params: &[(String, BTreeSet<String>)]| {
        (params.iter()).any(|(d, ms)| to.contains(&(f.clone(), d.clone())) && methods.iter().any(|m| ms.contains(*m)))
    };
    a.funcs
        .iter()
        .filter(|(f, ps)| uses(f, ps))
        .map(|(f, _)| f.clone())
        .collect()
}

/// Where `main`'s parameter `grant` is declared (`init`'s when `main` takes none of that name):
/// the span of `name: Type` (RV3).
pub fn grant_span(p: &Program, grant: &str) -> Option<Span> {
    let declared = |f: &str| p.funcs.get(f)?.params.iter().find(|x| x.name == grant).map(|x| x.span);
    declared("main").or_else(|| declared("init").filter(|_| p.has_init()))
}

/// The first call of capability method `method` (a verb after its name ignored) on a leaf
/// `main`'s parameter `grant` reaches (`passed`), in the first of `funcs` whose own body makes
/// one; `None` when none does (a use only through a `fn` parameter, L53) (RV3).
pub fn first_use(p: &Program, grant: &str, method: &str, funcs: &[String]) -> Option<Span> {
    let name = match method.split(' ').next().unwrap_or(method) {
        // L35: `header` is these two.
        "header_names" | "header_values" => "header",
        n => n,
    };
    let to = passed(p, grant);
    for f in funcs {
        let Some(func) = p.funcs.get(f) else { continue };
        let mut first: Option<Span> = None;
        walk_block(&func.body, &mut |n| {
            let Node::Expr(x) = n else { return };
            if let ExprKind::Method(recv, m, _) = &x.kind {
                let ours = m == name && leaf_of(p, recv).is_some_and(|d| to.contains(&(f.clone(), d)));
                if ours && first.is_none_or(|s| x.span.start < s.start) {
                    first = Some(x.span);
                }
            }
        });
        if first.is_some() {
            return first;
        }
    }
    None
}

/// Each `(function, leaf)` `main`'s parameter `grant` reaches, `("main", grant)` included: the
/// closure of the edge maps from it, as `uses` charges methods.
fn passed(p: &Program, grant: &str) -> BTreeSet<(String, String)> {
    let e = edges(p);
    let uses = uses(p, &e);
    passed_in(p, &e, &uses, grant)
}

/// `passed`, over edges `e` and their resolved `uses`: a leaf a callee passes to its `fn`
/// parameter `op` reaches the function or closure the call binds `op` to, at that position
/// (L53), and from a closure's leaf on through the calls in its body; a parameter passed on is
/// resolved where the caller's own caller binds it. A closure's key is `closure_key`'s, which
/// `origins` leaves out (its uses are the caller's line).
fn passed_in(p: &Program, e: &Edges, uses: &Uses, grant: &str) -> BTreeSet<(String, String)> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<(String, String)> = ENTRIES.map(|f| (f.to_string(), grant.to_string())).to_vec();
    while let Some(fd) = todo.pop() {
        if !seen.insert(fd.clone()) {
            continue;
        }
        for c in e.calls.iter().filter(|c| c.from == fd.0) {
            for (to, _) in c.map.iter().filter(|(_, from)| *from == fd.1) {
                // `c.key` of a `c: C` fixed to a capability struct (L57) reaches `c`.
                let leaf = match to.split_once('.') {
                    Some((c_leaf, _)) if cap_param(p, &c.to, c_leaf) => c_leaf.to_string(),
                    _ => to.clone(),
                };
                todo.push((c.to.clone(), leaf));
                for u in uses_at(uses, &c.to, to).iter().flatten() {
                    let Use::Via { op, pos, .. } = u else { continue };
                    let Some((_, FnArg::Named(h) | FnArg::Closure(h))) = c.fns.iter().find(|(n, _)| n == op) else {
                        continue;
                    };
                    if let Some((leaf, _)) = leaf_at(p, &e.closures, h, pos) {
                        todo.push((h.clone(), leaf));
                    }
                }
            }
        }
    }
    seen
}

/// The key of the function a call in function `name` names as `callee`, if it names one.
fn callee_key(name: &str, callee: &Expr) -> Option<String> {
    match &callee.kind {
        ExprKind::Name(g) | ExprKind::Turbofish(g, _) => Some(key(module_of(name), g).into_owned()),
        ExprKind::Module(m, inner) => match &inner.kind {
            ExprKind::Name(g) | ExprKind::Turbofish(g, _) => Some(format!("{m}::{g}")),
            _ => None,
        },
        _ => None,
    }
}

/// The methods `main` and `init` reach on grant `d`, through any function.
fn reached(a: &Authority, d: &str) -> BTreeSet<String> {
    (ENTRIES.iter().flat_map(|f| a.funcs.get(*f)).flatten())
        .filter(|(e, _)| e == d)
        .flat_map(|(_, ms)| ms.iter().cloned())
        .collect()
}

/// ` (a b)`, or nothing for no items.
fn in_parens(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().collect();
    if items.is_empty() {
        String::new()
    } else {
        format!(" ({})", items.join(" "))
    }
}

/// The structure `report` prints.
pub fn authority(p: &Program) -> Authority {
    let mut uses = uses(p, &edges(p));
    let mut a = Authority::default();
    // A test is not `main`'s authority: no function calls one.
    for name in p.funcs.iter().filter(|(_, f)| !f.test).map(|(k, _)| k) {
        a.funcs.insert(name.clone(), own_uses(&mut uses, p, name));
    }
    a.main = grants(p);
    a
}

/// The grants: `main`'s capability parameters, then each of `init`'s that `main` does not take.
fn grants(p: &Program) -> Vec<(String, String)> {
    if !p.funcs.contains_key("main") {
        return Vec::new();
    }
    let mut out = p.main_params();
    for g in p.init_params() {
        if !out.iter().any(|(n, _)| *n == g.0) {
            out.push(g);
        }
    }
    out
}

/// The authority of function `entry` (a test's key, or `main`) as `authority` gives `main`'s:
/// its line alone, named `main`, and its leaves as `main`'s parameters, each by its short name
/// (a capability struct's field is a grant of the field's name; rule 8 keeps them distinct). The
/// host checks a test's grants and calls against it as it checks `main`'s.
pub fn entry_authority(p: &Program, entry: &str) -> Authority {
    let mut a = Authority::default();
    let short = |path: &str| path.rsplit('.').next().unwrap_or_default().to_string();
    let line = (own_uses(&mut uses(p, &edges(p)), p, entry).into_iter())
        .map(|(d, ms)| (short(&d), ms))
        .collect();
    a.funcs.insert("main".into(), line);
    // A property's data parameters are generated inputs, not grants.
    a.main = p.test_leaves(entry);
    a
}

/// The capability leaves of function `name` that call something, with the methods, in
/// parameter then field order.
fn own_uses(uses: &mut Uses, p: &Program, name: &str) -> Vec<(String, BTreeSet<String>)> {
    let mut params = Vec::new();
    for (d, _) in p.leaves(name) {
        if let Some(ms) = uses.remove(&(name.to_string(), d.clone())).filter(|ms| !ms.is_empty()) {
            // A verb from this function's own parameter could be any: `*` (P7c). A leaf
            // passed to a `fn` parameter `op` is `via op`, whatever the position (L53).
            let words = ms.iter().map(|m| match m {
                Use::Method(m) => passed_verb(m, &[]),
                Use::Via { op, .. } => format!("via {op}"),
            });
            params.push((d, words.collect()));
        }
    }
    params
}

/// Method `m` (or a bare verb) with a verb `$x`, a fixed parameter of the callee, replaced by the
/// verb a call passes for `x` in `verbs`, `*` if none is recorded.
fn passed_verb(m: &str, verbs: &[(String, String)]) -> String {
    subst_verb(m, verbs, false)
}

/// `passed_verb`; with `keep`, a `$x` not in `verbs` stays as it is (another function's
/// parameter, filled in by its callers).
fn subst_verb(m: &str, verbs: &[(String, String)], keep: bool) -> String {
    let (name, v) = match m.rsplit_once(' ') {
        Some((name, v)) => (Some(name), v),
        None => (None, m),
    };
    let Some(x) = v.strip_prefix('$') else {
        return m.to_string();
    };
    let v = match verbs.iter().find(|(p, _)| p == x) {
        Some((_, v)) => v.as_str(),
        None if keep => return m.to_string(),
        None => "*",
    };
    name.map_or(v.to_string(), |name| format!("{name} {v}"))
}

/// The `Str` parameters of function `k` whose value inside it is always what the call passed
/// (P7c): parameters cannot be assigned, and none of these names is bound again anywhere in
/// the body (a `let`, pattern, `for` or closure parameter), so each use of the name in the
/// body, closures included, reads the parameter.
fn fixed_strs<'a>(p: &'a Program, k: &str) -> BTreeSet<&'a str> {
    let (Some(f), Some(sig)) = (p.funcs.get(k), p.sigs.get(k)) else {
        return BTreeSet::new();
    };
    let mut bound = BTreeSet::new();
    walk_block(&f.body, &mut |n| match n {
        Node::Let(x, _) | Node::Bind(x) => _ = bound.insert(x),
        Node::Assign(t, _, _) => bound.extend(root(t)),
        Node::Expr(_) | Node::Loop(..) => {}
    });
    (f.params.iter().zip(&sig.params))
        .filter(|(d, t)| **t == Ty::Str && !bound.contains(d.name.as_str()))
        .map(|(d, _)| d.name.as_str())
        .collect()
}

/// The uses of each capability leaf of each function, through helpers too: the fixpoint of
/// `effects(f) ⊇ map_s(effects(g))` over the edge maps. A leaf's `via op` use in a callee is
/// what the call's argument for `op` does with that position (L53): a named function's or a
/// closure's uses of its own leaf there, with the verbs passed, or `via op2` when the caller
/// passes its own parameter `op2` on, resolved at its callers in turn.
fn uses(p: &Program, e: &Edges) -> Uses {
    let mut uses = Uses::new();
    for name in p.funcs.keys() {
        for (d, _) in p.leaves(name) {
            uses.insert((name.clone(), d), BTreeSet::new());
        }
    }
    for (k, leaves, _) in &e.closures {
        for (d, _) in leaves {
            uses.insert((k.clone(), d.clone()), BTreeSet::new());
        }
    }
    for (f, d, m) in &e.direct {
        if let Some(set) = uses.get_mut(&(f.clone(), d.clone())) {
            set.insert(m.clone());
        }
    }
    // Sets only grow and are bounded by the method names, parameter names and verbs, so this
    // stops.
    let mut grown = true;
    while grown {
        grown = false;
        for c in &e.calls {
            for (to, from) in &c.map {
                let Some(ms) = uses_at(&uses, &c.to, to) else {
                    continue;
                };
                let mut found = Vec::new();
                for m in ms {
                    match m {
                        Use::Method(m) => found.push(Use::Method(passed_verb(&m, &c.verbs))),
                        Use::Via { op, pos, verbs } => {
                            let verbs: Vec<(usize, String)> =
                                verbs.iter().map(|(j, v)| (*j, passed_verb(v, &c.verbs))).collect();
                            found.extend(resolve_via(p, e, &uses, c, &op, &pos, &verbs));
                        }
                    }
                }
                if let Some(set) = uses.get_mut(&(c.from.clone(), from.clone())) {
                    for m in found {
                        grown |= set.insert(m);
                    }
                }
            }
        }
    }
    uses
}

/// Whether `name` is a parameter of function `f` of type `C`, a type parameter `C: Cap` (L57).
fn cap_param(p: &Program, f: &str, name: &str) -> bool {
    let (Some(func), Some(sig)) = (p.funcs.get(f), p.sigs.get(f)) else {
        return false;
    };
    (func.params.iter().zip(&sig.params)).any(|(q, t)| q.name == name && matches!(t, Ty::CapParam(_)))
}

/// The uses of leaf `leaf` of function (or closure) `f`. A leaf `c.key` that `f` does not have
/// is a field of a parameter `c: C`, `C: Cap`, that a call fixes to a capability struct (L57):
/// `c` is one leaf whose uses are each `via op` at a position of `op`'s type, so the field's
/// uses are `c`'s at that position's field (`0` becomes `0.key`).
fn uses_at(uses: &Uses, f: &str, leaf: &str) -> Option<BTreeSet<Use>> {
    if let Some(ms) = uses.get(&(f.to_string(), leaf.to_string())) {
        return Some(ms.clone());
    }
    let (c, field) = leaf.rsplit_once('.')?;
    let ms = uses.get(&(f.to_string(), c.to_string()))?;
    let at = |u: &Use| match u {
        Use::Via { op, pos, verbs } => Use::Via {
            op: op.clone(),
            pos: format!("{pos}.{field}"),
            verbs: verbs.clone(),
        },
        m => m.clone(),
    };
    Some(ms.iter().map(at).collect())
}

/// The uses a caller's leaf gains from being passed, through call `c`, to the callee's
/// capability-taking parameter `op` at `pos` with `verbs` (by position): what the argument
/// bound to `op` does with that position. A closure's verb from a fixed parameter of the
/// function it is written in stays `$m`, for that function's callers to fill in.
fn resolve_via(
    p: &Program,
    e: &Edges,
    uses: &Uses,
    c: &Call,
    op: &str,
    pos: &str,
    verbs: &[(usize, String)],
) -> Vec<Use> {
    let Some((_, arg)) = c.fns.iter().find(|(name, _)| name == op) else {
        return Vec::new();
    };
    let (h, keep) = match arg {
        FnArg::Param(op2) => {
            return vec![Use::Via {
                op: op2.clone(),
                pos: pos.to_string(),
                verbs: verbs.to_vec(),
            }]
        }
        FnArg::Named(h) => (h, false),
        FnArg::Closure(h) => (h, true),
    };
    let Some((leaf, names)) = leaf_at(p, &e.closures, h, pos) else {
        return Vec::new();
    };
    let named: Vec<(String, String)> = (verbs.iter())
        .filter_map(|(j, v)| names.get(*j).map(|n| (n.clone(), v.clone())))
        .collect();
    (uses_at(uses, h, &leaf).iter().flatten())
        .map(|u| match u {
            Use::Method(m) => Use::Method(subst_verb(m, &named, keep)),
            via => via.clone(),
        })
        .collect()
}

/// The verb `e` names when the checker can see it, a string literal or a constant, else `*`.
/// A verb is capital letters (the host refuses any other as `Invalid`), so another literal is
/// `*` too and a report's words stay unambiguous. A parameter `m` in `fixed` (`fixed_strs` of
/// the function `e` is in) is `$m`: each call's own verb for it (P7c).
fn verb(p: &Program, fixed: &BTreeSet<&str>, e: &Expr) -> String {
    if let ExprKind::Name(x) = &e.kind {
        if fixed.contains(x.as_str()) && !p.item_uses.contains_key(&e.span) && p.types.get(&e.span) == Some(&Ty::Str) {
            return format!("${x}");
        }
    }
    let lit = match &e.kind {
        ExprKind::Name(_) | ExprKind::Module(..) => p
            .item_uses
            .get(&e.span)
            .and_then(|k| p.consts.get(k))
            .map(|c| &c.value.kind),
        k => Some(k),
    };
    match lit {
        Some(ExprKind::Str(s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase()) => s.clone(),
        _ => "*".into(),
    }
}

/// The verbs a `send_all` of `arg`, in function `home`, may send (#220): what `list_verbs`
/// finds, or `*` if any is unseen or there is none.
fn send_all_verbs<'a>(p: &'a Program, home: &'a Fn, fixed: &BTreeSet<&'a str>, arg: &'a Expr) -> BTreeSet<String> {
    let mut cx = Cx {
        p,
        home,
        fixed: fixed.clone(),
        verbs: BTreeSet::new(),
        fns: BTreeSet::new(),
        locals: BTreeSet::new(),
    };
    cx.list_verbs(arg);
    if cx.verbs.is_empty() || cx.verbs.contains("*") {
        return BTreeSet::from(["*".to_string()]);
    }
    cx.verbs
}

/// The verbs found for one `send_all`, and the functions and locals already followed.
struct Cx<'a> {
    p: &'a Program,
    home: &'a Fn,
    fixed: BTreeSet<&'a str>,
    verbs: BTreeSet<String>,
    fns: BTreeSet<&'a str>,
    locals: BTreeSet<(&'a str, bool)>,
}

impl<'a> Cx<'a> {
    fn star(&mut self) {
        self.verbs.insert("*".into());
    }

    /// A call of function `k` with `args` (P7c): `fn_verbs` of `k`, except that a request
    /// `k`'s own body builds with a fixed `Str` parameter of `k` as its method has the verb
    /// this call passes for it. Not shared through `fns`: another call may pass another verb.
    /// A function `k`'s body names, `k` itself included, is read by `fn_verbs`, where a
    /// parameter's verb is `*`.
    fn call_verbs(&mut self, k: &'a str, args: &'a [Expr]) {
        let p = self.p;
        if p.sigs[k].params.iter().any(|t| carries(p, t, &mut BTreeSet::new())) {
            return self.star();
        }
        let fixed = fixed_strs(p, k);
        let (mut raw, mut named) = (BTreeSet::new(), Vec::new());
        walk_block(&p.funcs[k].body, &mut |n| {
            body_verbs(p, &fixed, n, &mut raw, &mut named)
        });
        let mut seen = BTreeSet::new();
        for g in named {
            fn_verbs(p, g, &mut raw, &mut seen);
        }
        let passed: Vec<(String, String)> = (p.funcs[k].params.iter().zip(args))
            .map(|(d, a)| (d.name.clone(), verb(p, &self.fixed, a)))
            .collect();
        self.verbs.extend(raw.iter().map(|v| passed_verb(v, &passed)));
    }

    /// A `List<HttpRequest>`: a list literal of requests, `xs.map(f)` with `f` a named function
    /// or a closure literal, what a named function returns, `ys.filter(..)` of one, or a local
    /// of `home`; `*` for anything else.
    fn list_verbs(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::List(items) => items.iter().for_each(|e| self.request_verbs(e)),
            ExprKind::Method(_, m, args) if m == "map" && args.len() == 1 => {
                match (named_fn(self.p, &args[0]), &args[0].kind) {
                    (Some(f), _) => fn_verbs(self.p, f, &mut self.verbs, &mut self.fns),
                    (None, ExprKind::Closure(..)) => {
                        closure_verbs(self.p, &self.fixed, &args[0], &mut self.verbs, &mut self.fns)
                    }
                    _ => self.star(),
                }
            }
            // A subset of the receiver's requests.
            ExprKind::Method(recv, m, args) if m == "filter" && args.len() == 1 => self.list_verbs(recv),
            ExprKind::Call(callee, args) => match named_fn(self.p, callee) {
                Some(f) => self.call_verbs(f, args),
                None => self.star(),
            },
            ExprKind::Name(n) if !self.p.item_uses.contains_key(&e.span) => self.local_verbs(n, true),
            _ => self.star(),
        }
    }

    /// An `HttpRequest`: a literal's `method` (or its base's), what a named function returns,
    /// `xs[i]` of a list, or a local of `home`; `*` for anything else.
    fn request_verbs(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::StructLit(_, fields, base) => match (fields.iter().find(|(f, _)| f == "method"), base) {
                (Some((_, v)), _) => _ = self.verbs.insert(verb(self.p, &self.fixed, v)),
                (None, Some(b)) => self.request_verbs(b),
                (None, None) => self.star(),
            },
            ExprKind::Call(callee, args) => match named_fn(self.p, callee) {
                Some(f) => self.call_verbs(f, args),
                None => self.star(),
            },
            ExprKind::Index(list, _) => self.list_verbs(list),
            ExprKind::Name(n) if !self.p.item_uses.contains_key(&e.span) => self.local_verbs(n, false),
            _ => self.star(),
        }
    }

    /// Local `name` of `home` (a `List<HttpRequest>` if `list`, else an `HttpRequest`): every
    /// `let name = ..`, assignment to it or into it, and `name.push(..)` in `home`, whichever
    /// variable of that name each is. `*` if a parameter or a pattern, `for` or closure binds the
    /// name, or another method that could add a request is called on it (`sort_by`,
    /// `sort_by_key`, `reverse` and `filter` cannot). Values are copied, so nothing else can
    /// change it.
    fn local_verbs(&mut self, name: &'a str, list: bool) {
        if !self.locals.insert((name, list)) {
            return;
        }
        if self.home.params.iter().any(|d| d.name == name) {
            return self.star();
        }
        enum Src<'a> {
            Whole(&'a Expr),
            Elem(&'a Expr),
            Verb(&'a Expr),
            Star,
        }
        let p = self.p;
        let mut found = Vec::new();
        walk_block(&self.home.body, &mut |n| match n {
            Node::Let(n, init) if n == name => found.push(Src::Whole(init)),
            Node::Bind(n) if n == name => found.push(Src::Star),
            Node::Assign(target, op, value) if root(target) == Some(name) => {
                let src = match &target.kind {
                    _ if op != "=" => Src::Star,
                    ExprKind::Name(_) => Src::Whole(value),
                    ExprKind::Index(b, _) if list && matches!(b.kind, ExprKind::Name(_)) => Src::Elem(value),
                    ExprKind::Field(_, f) if f == "method" => Src::Verb(value),
                    _ => return,
                };
                found.push(src);
            }
            Node::Expr(e) => {
                let ExprKind::Method(recv, m, args) = &e.kind else {
                    return;
                };
                if !matches!(&recv.kind, ExprKind::Name(n) if n == name) {
                    return;
                }
                let carry = |a: &Expr| p.types.get(&a.span).is_none_or(|t| carries(p, t, &mut BTreeSet::new()));
                match (m.as_str(), args.as_slice()) {
                    ("push", [v]) if list => found.push(Src::Elem(v)),
                    ("sort_by" | "sort_by_key" | "reverse" | "filter", _) if list => {}
                    _ if args.iter().any(carry) => found.push(Src::Star),
                    _ => {}
                }
            }
            _ => {}
        });
        for src in found {
            match src {
                Src::Whole(e) if list => self.list_verbs(e),
                Src::Whole(e) | Src::Elem(e) => self.request_verbs(e),
                Src::Verb(v) => _ = self.verbs.insert(verb(p, &self.fixed, v)),
                Src::Star => self.star(),
            }
        }
    }
}

/// The local a place (`x`, `x.f`, `x[i].f`) is rooted at.
fn root(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Name(n) => Some(n),
        ExprKind::Field(b, _) | ExprKind::Index(b, _) => root(b),
        _ => None,
    }
}

/// Adds the verbs of every `HttpRequest` function `k` may return: its body's `HttpRequest`
/// literals and assignments to a `method`, and those of every named function it names. An
/// `HttpRequest` can come only from those or from a parameter: `*` if a parameter could carry
/// one (an `HttpRequest`, a function or a type parameter, or a type holding one).
fn fn_verbs<'a>(p: &'a Program, k: &'a str, verbs: &mut BTreeSet<String>, seen: &mut BTreeSet<&'a str>) {
    if !seen.insert(k) {
        return;
    }
    if p.sigs[k].params.iter().any(|t| carries(p, t, &mut BTreeSet::new())) {
        verbs.insert("*".into());
        return;
    }
    let mut named = Vec::new();
    walk_block(&p.funcs[k].body, &mut |n| {
        body_verbs(p, &BTreeSet::new(), n, verbs, &mut named)
    });
    for g in named {
        fn_verbs(p, g, verbs, seen);
    }
}

/// As `fn_verbs`, for closure literal `c`: a closure can also get a request from what it
/// captures, so `*` if a captured local, or a parameter, could carry one. A method from a
/// parameter in `fixed` of the function it is written in is that parameter's `$m` (P7c).
fn closure_verbs<'a>(
    p: &'a Program,
    fixed: &BTreeSet<&str>,
    c: &'a Expr,
    verbs: &mut BTreeSet<String>,
    seen: &mut BTreeSet<&'a str>,
) {
    let carry = |e: &Expr| p.types.get(&e.span).is_none_or(|t| carries(p, t, &mut BTreeSet::new()));
    let (ExprKind::Closure(_, body), Some(Ty::Fn(params, _)), Some(captures)) =
        (&c.kind, p.types.get(&c.span), p.captures.get(&c.span))
    else {
        verbs.insert("*".into());
        return;
    };
    // Each capture is used by its name at least once in the body, so a carrying one is seen.
    let mut captured = false;
    walk(body, &mut |n| {
        if let Node::Expr(e) = n {
            captured |= matches!(&e.kind, ExprKind::Name(x) if captures.contains(x)) && carry(e);
        }
    });
    if captured || params.iter().any(|t| carries(p, t, &mut BTreeSet::new())) {
        verbs.insert("*".into());
        return;
    }
    let mut named = Vec::new();
    walk(body, &mut |n| body_verbs(p, fixed, n, verbs, &mut named));
    for g in named {
        fn_verbs(p, g, verbs, seen);
    }
}

/// One node of a body as `fn_verbs` reads it: the verbs of a request literal or of an
/// assignment to a request's `method` (`fixed` as for `verb`), and the function the node names,
/// into `named`.
fn body_verbs<'a>(
    p: &'a Program,
    fixed: &BTreeSet<&str>,
    n: Node<'a>,
    verbs: &mut BTreeSet<String>,
    named: &mut Vec<&'a str>,
) {
    match n {
        Node::Expr(e) => {
            if let (ExprKind::StructLit(_, fields, _), true) = (&e.kind, is_request(p, e)) {
                verbs.extend(
                    fields
                        .iter()
                        .filter(|(f, _)| f == "method")
                        .map(|(_, v)| verb(p, fixed, v)),
                );
            }
            named.extend(named_fn(p, e));
        }
        Node::Assign(target, op, value) => {
            if let ExprKind::Field(base, f) = &target.kind {
                if f == "method" && is_request(p, base) {
                    verbs.insert(if op == "=" { verb(p, fixed, value) } else { "*".into() });
                }
            }
        }
        Node::Let(..) | Node::Bind(_) | Node::Loop(..) => {}
    }
}

fn is_request(p: &Program, e: &Expr) -> bool {
    matches!(p.types.get(&e.span), Some(Ty::Struct(n, _)) if n == "HttpRequest")
}

/// The function `e` names (called or as a value), as the checker resolved it.
fn named_fn<'a>(p: &'a Program, e: &Expr) -> Option<&'a str> {
    p.item_uses
        .get(&e.span)
        .map(String::as_str)
        .filter(|k| p.funcs.contains_key(*k))
}

/// Whether a value of type `t` could hold an `HttpRequest` or make one (a function, or a type
/// parameter that may be either).
fn carries(p: &Program, t: &Ty, seen: &mut BTreeSet<String>) -> bool {
    match t {
        Ty::Fn(..) | Ty::Param(_) => true,
        Ty::Struct(k, args) | Ty::Enum(k, args) => {
            if k == "HttpRequest" || args.iter().any(|a| carries(p, a, seen)) {
                return true;
            }
            if !seen.insert(k.clone()) {
                return false;
            }
            let fields = p.fields.get(k).into_iter().flatten().map(|(_, t)| t);
            let payloads = p.variants.get(k).into_iter().flatten().flat_map(|(_, ts)| ts);
            fields.chain(payloads).any(|t| carries(p, t, seen))
        }
        Ty::Option(a) | Ty::List(a) => carries(p, a, seen),
        Ty::Result(a, b) | Ty::Map(a, b) | Ty::HashMap(a, b) => carries(p, a, seen) || carries(p, b, seen),
        _ => false,
    }
}

/// `main`'s literal HTTP verbs, as `(parameter, verb)` in report order: what the host checks
/// against `--http-methods` at start (P7). `*` is left to the per-request check.
pub fn main_http_verbs(a: &Authority) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (d, ms) in ENTRIES.iter().flat_map(|f| a.funcs.get(*f)).flatten() {
        for m in ms {
            if let (_, Some(v)) = split_verb(m) {
                if v != "*" {
                    out.push((d.clone(), v.to_string()));
                }
            }
        }
    }
    out
}

/// The paths or URLs the code passes to `get` or `send` on an `Http` leaf as a string literal or
/// a constant, in the functions `main` reaches, each with every `main` grant bound to that leaf:
/// `(grant, path)`, sorted. The host checks each against the grant's origins (H57); any other
/// path is checked per request.
pub fn main_http_paths(p: &Program) -> Vec<(String, String)> {
    let from = all_origins(p);
    let mut out = BTreeSet::new();
    for name in reachable(p, ["main"]) {
        let Some(f) = p.funcs.get(&name) else { continue };
        // A call inside a closure with a capability parameter is on that closure's leaf (L53).
        let closures = cap_closures(p, &name, f);
        walk_block(&f.body, &mut |n| {
            let Node::Expr(x) = n else { return };
            let owner = (closures.iter().filter(|c| inside(c.span, x.span)))
                .max_by_key(|c| c.span.start)
                .map_or(name.as_str(), |c| c.key.as_str());
            let ExprKind::Method(recv, m, args) = &x.kind else {
                return;
            };
            let at = match m.as_str() {
                "get" => 0,
                "send" => 1,
                _ => return,
            };
            if p.types.get(&recv.span) != Some(&Ty::Cap("Http".into())) {
                return;
            }
            let (Some(d), Some(arg)) = (leaf_of(p, recv), args.get(at)) else {
                return;
            };
            let lit = match &arg.kind {
                ExprKind::Name(_) | ExprKind::Module(..) => (p.item_uses.get(&arg.span))
                    .and_then(|k| p.consts.get(k))
                    .map(|c| &c.value.kind),
                k => Some(k),
            };
            let Some(ExprKind::Str(s)) = lit else { return };
            for g in from.get(&(owner.to_string(), d)).into_iter().flatten() {
                out.insert((g.clone(), s.clone()));
            }
        });
    }
    out.into_iter().collect()
}

/// The HTTP methods a request may use; the host refuses any other as `Invalid`.
pub const HTTP_METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// What `walk_block` visits: each expression; each assignment `target op value`, and each
/// `let name = init`, before the expressions in it; each other name bound (a pattern, a
/// `for` variable, a closure parameter); and each `while` and `for` loop, before anything in
/// it: its invariants (L58), a range loop's variable, and its body.
pub(crate) enum Node<'a> {
    Expr(&'a Expr),
    Assign(&'a Expr, &'a str, &'a Expr),
    Let(&'a str, &'a Expr),
    Bind(&'a str),
    Loop(&'a [Invariant], Option<&'a str>, &'a Block),
}

/// Calls `visit` with `Node::Bind` for each name `pat` binds.
fn bind_pat<'a>(pat: &'a Pat, visit: &mut dyn FnMut(Node<'a>)) {
    match &pat.kind {
        PatKind::Name(n) => visit(Node::Bind(n)),
        PatKind::Variant(_, _, ps) | PatKind::Or(ps) => ps.iter().for_each(|q| bind_pat(q, visit)),
        PatKind::Module(_, q) => bind_pat(q, visit),
        PatKind::Wild | PatKind::Int(_) | PatKind::Str(_) | PatKind::Bool(_) => {}
    }
}

/// Calls `visit` on every expression in the block, outer before inner.
pub(crate) fn walk_block<'a>(b: &'a Block, visit: &mut dyn FnMut(Node<'a>)) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let { name, init, .. } => {
                visit(Node::Let(name, init));
                walk(init, visit);
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => walk(e, visit),
            StmtKind::Assign { target, op, value } => {
                visit(Node::Assign(target, op, value));
                walk(target, visit);
                walk(value, visit);
            }
            StmtKind::LetElse { pat, init, els, .. } => {
                bind_pat(pat, visit);
                walk(init, visit);
                walk_block(els, visit);
            }
            StmtKind::Loop { body } => walk_block(body, visit),
            StmtKind::While { cond, body, invariants } => {
                visit(Node::Loop(invariants, None, body));
                invariants.iter().for_each(|v| walk(&v.expr, visit));
                walk(cond, visit);
                walk_block(body, visit);
            }
            StmtKind::For {
                name,
                iter,
                body,
                invariants,
            } => {
                let var = matches!(iter, Iter::Range(..)).then_some(name.as_str());
                visit(Node::Loop(invariants, var, body));
                visit(Node::Bind(name));
                match iter {
                    Iter::List(e) => walk(e, visit),
                    Iter::Range(a, b) => {
                        walk(a, visit);
                        walk(b, visit);
                    }
                }
                invariants.iter().for_each(|v| walk(&v.expr, visit));
                walk_block(body, visit);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &b.tail {
        walk(t, visit);
    }
}

fn walk<'a>(e: &'a Expr, visit: &mut dyn FnMut(Node<'a>)) {
    visit(Node::Expr(e));
    match &e.kind {
        // A closure's body is charged to the function it is written in. It can reach no
        // capability (the checker refuses a capture of one), so this only keeps the report an
        // upper bound should that rule ever fail.
        // `web::Row { b: d.read("a") }` is a module path around a struct literal: walk into it.
        ExprKind::Unary(_, a) | ExprKind::Try(a) | ExprKind::Field(a, _) | ExprKind::Module(_, a) => walk(a, visit),
        ExprKind::Closure(ps, a) => {
            ps.iter().for_each(|q| visit(Node::Bind(&q.name)));
            walk(a, visit);
        }
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) => {
            walk(a, visit);
            walk(b, visit);
        }
        ExprKind::If(c, then, els) => {
            walk(c, visit);
            walk_block(then, visit);
            if let Some(els) = els {
                walk(els, visit);
            }
        }
        ExprKind::IfLet(pat, s, then, els) => {
            bind_pat(pat, visit);
            walk(s, visit);
            walk_block(then, visit);
            if let Some(els) = els {
                walk(els, visit);
            }
        }
        ExprKind::Block(b) => walk_block(b, visit),
        ExprKind::Call(f, args) => {
            walk(f, visit);
            args.iter().for_each(|a| walk(a, visit));
        }
        ExprKind::Method(r, _, args) => {
            walk(r, visit);
            args.iter().for_each(|a| walk(a, visit));
        }
        ExprKind::List(items) => items.iter().for_each(|a| walk(a, visit)),
        ExprKind::StructLit(_, fields, base) => {
            fields.iter().for_each(|(_, v)| walk(v, visit));
            base.iter().for_each(|b| walk(b, visit));
        }
        ExprKind::Match(s, arms) => {
            walk(s, visit);
            for a in arms {
                bind_pat(&a.pat, visit);
                walk(&a.body, visit);
            }
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::Name(_)
        | ExprKind::Turbofish(..)
        | ExprKind::Path(..) => {}
    }
}

/// The capability leaf `e` names, by its path, as the checker resolved it: a parameter `d`, or
/// a field `env.db` of a capability struct parameter. The checker records a capability type
/// only for a name bound to a parameter of the function it is in (rule 1), so a local, closure
/// parameter, pattern binding or loop variable that shadows the parameter's name is not charged
/// to it (P5).
pub(crate) fn leaf_of(p: &Program, e: &Expr) -> Option<String> {
    match (&e.kind, p.types.get(&e.span)?) {
        (ExprKind::Name(d), Ty::Cap(_) | Ty::CapParam(_)) => Some(d.clone()),
        (ExprKind::Field(base, f), Ty::Cap(_)) => match (&base.kind, p.types.get(&base.span)?) {
            (ExprKind::Name(g), Ty::Group(_)) => Some(format!("{g}.{f}")),
            _ => None,
        },
        _ => None,
    }
}
