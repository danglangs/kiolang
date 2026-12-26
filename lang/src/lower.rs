//! Lowering: a checked `Program` to an `ir::Module`.
//!
//! Every type comes from the checker, which records the type of each expression by its span
//! (`Program::types`); lowering only resolves names to ids and indexes. It assumes the program
//! checked, so an unexpected shape is a bug in lowering, not in the program.

// `ExprKind`, `PatKind` and `StmtKind` are the AST's; the IR's are written `ir::`.
use crate::ast::{self, ExprKind, PatKind, StmtKind};
use crate::check::{self, builtin, key, shape, variant, CapTable, Program};
use crate::ir::{self, *};
use crate::Span;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// Lowers `p`, which `check` built with `caps`, with `main` as the entry.
pub fn lower(p: &Program, caps: &CapTable) -> Module {
    lower_entry(p, caps, "main")
}

/// Like `lower`, with function `entry` (`main` or a test's key) as `Module::main`. Of the test
/// functions, only `entry` is lowered: no function calls a test.
pub fn lower_entry(p: &Program, caps: &CapTable, entry: &str) -> Module {
    let sorted = |keys: Vec<&String>| {
        let mut keys: Vec<String> = keys.into_iter().cloned().collect();
        keys.sort();
        keys
    };
    // A generic function becomes one function per instance, made when a use is lowered.
    let lowered = |k: &&String| p.sigs[*k].tparams.is_empty() && (!p.funcs[*k].test || *k == entry);
    let funcs = sorted(p.funcs.keys().filter(lowered).collect());
    // So is a generic type: one struct or enum per instance, made when its type is lowered.
    let plain = |k: &&String| p.tparams[*k].is_empty();
    // The capability structs (`KvEntry`) at fixed ids, in table order, then `Sha256`; then the
    // program's. A capability struct (L32) is no type here: its parameters are flattened to its
    // fields.
    let mut structs: Vec<String> = caps.structs.iter().map(|s| s.name.clone()).collect();
    structs.push("Sha256".to_string());
    structs.extend(sorted(
        (p.structs.keys())
            .filter(|k| !structs.contains(k) && plain(k) && !p.is_group(k))
            .collect(),
    ));
    // The capability error enums, then `Json`, at fixed ids; then the program's.
    let mut enums: Vec<String> = caps.enums.iter().map(|e| e.name.clone()).collect();
    enums.push("Json".to_string());
    enums.extend(sorted(
        p.enums.keys().filter(|k| !enums.contains(k) && plain(k)).collect(),
    ));
    let structs: Vec<check::Ty> = structs.into_iter().map(|k| check::Ty::Struct(k, Vec::new())).collect();
    let enums: Vec<check::Ty> = enums.into_iter().map(|k| check::Ty::Enum(k, Vec::new())).collect();
    let ids = Ids {
        funcs: index(&funcs),
        structs: Types::new(structs),
        enums: Types::new(enums),
        caps: index(&caps.caps.iter().map(|c| c.name.clone()).collect::<Vec<_>>()),
        groups: (p.structs.keys().filter(|k| p.is_group(k)))
            .map(|k| (k.clone(), p.fields[k].iter().map(|(_, t)| t.clone()).collect()))
            .collect(),
        lifted: RefCell::new(Vec::new()),
        instances: RefCell::new(HashMap::new()),
        pending: RefCell::new(Vec::new()),
        closures: Cell::new(0),
    };
    let mut lowered: Vec<Func> = funcs.iter().map(|k| ids.func(p, caps, k, Vec::new())).collect();
    // Lowering an instance can find more; `check` proved there are finitely many.
    for next in 0.. {
        let item = ids.pending.borrow().get(next).cloned();
        let Some((index, k, args)) = item else { break };
        let binds = p.sigs[&k].tparams.iter().cloned().zip(args).collect();
        let f = ids.func(p, caps, &k, binds);
        ids.lifted.borrow_mut()[index] = Some(f);
    }
    lowered.extend(
        ids.lifted
            .take()
            .into_iter()
            .map(|f| f.expect("lifted closure or instance")),
    );
    // A type's parts can name more instances; `check` proved there are finitely many. Display
    // shows an instance's name without its type arguments, as Rust's derived `Debug` does.
    let (mut structs, mut enums) = (Vec::new(), Vec::new());
    loop {
        let s = ids.structs.list.borrow().get(structs.len()).cloned();
        let e = ids.enums.list.borrow().get(enums.len()).cloned();
        match (s, e) {
            // `Sha256`'s state (`digest::Sha256::to_bytes`) is a field no program can name.
            (Some(check::Ty::Struct(ref k, _)), _) if k == "Sha256" => structs.push(StructDef {
                fields: vec![("state".to_string(), Ty::Bytes)],
                name: k.clone(),
            }),
            (Some(ref ty @ check::Ty::Struct(ref k, _)), _) => structs.push(StructDef {
                fields: (check::fields_of(&p.fields, &p.tparams, ty).iter())
                    .map(|(n, t)| (n.clone(), ids.held(t)))
                    .collect(),
                name: k.clone(),
            }),
            (_, Some(ref ty @ check::Ty::Enum(ref k, _))) => enums.push(EnumDef {
                variants: (shape(&p.variants, &p.tparams, ty).1.iter())
                    .map(|(n, ts)| (n.clone(), ts.iter().map(|t| ids.held(t)).collect()))
                    .collect(),
                name: k.clone(),
            }),
            (None, None) => break,
            _ => unreachable!("structs and enums"),
        }
    }
    Module {
        funcs: lowered,
        structs,
        enums,
        caps: (caps.caps.iter())
            .map(|c| CapDef {
                name: c.name.clone(),
                methods: (c.methods.iter())
                    .map(|(n, ps, r)| (n.clone(), ps.iter().map(|t| ids.ty(t)).collect(), ids.ty(r)))
                    .collect(),
            })
            .collect(),
        main: FuncId(ids.funcs[entry]),
    }
}

fn index(keys: &[String]) -> HashMap<String, u32> {
    keys.iter().enumerate().map(|(i, k)| (k.clone(), i as u32)).collect()
}

/// The structs or enums of the module: each type, generic ones by instance, and its id.
struct Types {
    list: RefCell<Vec<check::Ty>>,
    ids: RefCell<HashMap<check::Ty, u32>>,
}

impl Types {
    fn new(list: Vec<check::Ty>) -> Types {
        let ids = list.iter().enumerate().map(|(i, t)| (t.clone(), i as u32)).collect();
        Types {
            list: RefCell::new(list),
            ids: RefCell::new(ids),
        }
    }

    /// The id of `ty`, which holds no type parameter; a new one if it is a new instance.
    fn id(&self, ty: &check::Ty) -> u32 {
        if let Some(&i) = self.ids.borrow().get(ty) {
            return i;
        }
        let mut list = self.list.borrow_mut();
        list.push(ty.clone());
        let i = list.len() as u32 - 1;
        self.ids.borrow_mut().insert(ty.clone(), i);
        i
    }
}

/// The id of every function, struct, enum and capability, by key.
struct Ids {
    funcs: HashMap<String, u32>,
    structs: Types,
    enums: Types,
    caps: HashMap<String, u32>,
    /// The field types of each capability struct, by key: a `fn` type's capability struct
    /// parameter is one parameter per field (L53), as a function's is (L32).
    groups: HashMap<String, Vec<check::Ty>>,
    /// Closures lifted to functions and instances of generic functions, which follow the
    /// named ones in the order they are found; `None` until lowered.
    lifted: RefCell<Vec<Option<Func>>>,
    /// The id of each instance, by generic function key and type arguments.
    instances: RefCell<HashMap<(String, Vec<check::Ty>), FuncId>>,
    /// Every instance: its index in `lifted`, key and type arguments.
    pending: RefCell<Vec<(usize, String, Vec<check::Ty>)>>,
    /// Closures lifted so far from the function being lowered, for their names.
    closures: Cell<u32>,
}

impl Ids {
    /// A slot after the named functions, filled once its function is lowered.
    fn reserve(&self) -> (usize, FuncId) {
        let mut lifted = self.lifted.borrow_mut();
        lifted.push(None);
        let index = lifted.len() - 1;
        (index, FuncId((self.funcs.len() + index) as u32))
    }

    /// The instance of generic function `k` for type arguments `args`, which hold no type
    /// parameter; lowered later if new.
    fn instance(&self, k: &str, args: Vec<check::Ty>) -> FuncId {
        let id = (k.to_string(), args);
        if let Some(f) = self.instances.borrow().get(&id) {
            return *f;
        }
        let (index, f) = self.reserve();
        self.pending.borrow_mut().push((index, id.0.clone(), id.1.clone()));
        self.instances.borrow_mut().insert(id, f);
        f
    }

    fn ty(&self, t: &check::Ty) -> Ty {
        let inner = |t| Box::new(self.held(t));
        match t {
            check::Ty::Int => Ty::Int,
            check::Ty::Float => Ty::Float,
            check::Ty::Bool => Ty::Bool,
            check::Ty::Str => Ty::Str,
            check::Ty::Bytes => Ty::Bytes,
            check::Ty::Unit => Ty::Unit,
            check::Ty::Struct(..) => Ty::Struct(StructId(self.structs.id(t))),
            check::Ty::Enum(..) => Ty::Enum(EnumId(self.enums.id(t))),
            check::Ty::Option(t) => Ty::Option(inner(t)),
            check::Ty::Result(t, e) => Ty::Result(inner(t), inner(e)),
            check::Ty::List(t) => Ty::List(inner(t)),
            // A `Json` object's map keeps insertion order (L45): every `Map<Str, Json>` is
            // represented as an insertion-ordered map.
            check::Ty::Map(k, v) if **k == check::Ty::Str && **v == check::json() => Ty::HashMap(inner(k), inner(v)),
            check::Ty::Map(k, v) => Ty::Map(inner(k), inner(v)),
            check::Ty::HashMap(k, v) => Ty::HashMap(inner(k), inner(v)),
            check::Ty::Cap(c) => Ty::Cap(CapId(self.caps[c])),
            check::Ty::Fn(ps, r) => Ty::Fn(ps.iter().flat_map(|t| self.flat(t)).collect(), inner(r)),
            check::Ty::Never => Ty::Never,
            check::Ty::Param(t) | check::Ty::CapParam(t) => unreachable!("type parameter `{t}` outside an instance"),
            check::Ty::Group(g) => unreachable!("capability struct `{g}` is flattened to its fields"),
        }
    }

    /// A parameter type of a `fn` type: a capability struct is its fields' types (L53).
    fn flat(&self, t: &check::Ty) -> Vec<Ty> {
        match t {
            check::Ty::Group(g) => self.groups[g].iter().map(|t| self.held(t)).collect(),
            t => vec![self.held(t)],
        }
    }

    /// The type of a part of a value, or of a local. Only a diverging expression, such as
    /// `Some({ return x; })`, gives `!` to one; that value never exists, so any type will do.
    fn held(&self, t: &check::Ty) -> Ty {
        match t {
            check::Ty::Never => Ty::Unit,
            t => self.ty(t),
        }
    }

    /// Function `k`, or its instance for `binds` (each type parameter and its type), named
    /// like `first<Int>`.
    fn func(&self, p: &Program, caps: &CapTable, k: &str, binds: Vec<(String, check::Ty)>) -> Func {
        let (f, sig) = (&p.funcs[k], &p.sigs[k]);
        let name = match binds.is_empty() {
            true => k.to_string(),
            false => {
                let args: Vec<String> = binds.iter().map(|(_, t)| t.to_string()).collect();
                format!("{k}<{}>", args.join(", "))
            }
        };
        self.closures.set(0);
        let mut l = Lowerer {
            p,
            caps,
            ids: self,
            module: check::module_of(k),
            owner: name.clone(),
            binds,
            locals: Vec::new(),
            scope: Vec::new(),
            groups: Vec::new(),
        };
        // A capability struct parameter is one parameter per field, in field order (L32): a
        // test's by the field's short name, which `kio test` grants; any other's by its path.
        for (param, ty) in f.params.iter().zip(&sig.params) {
            // An instance's `C: Cap` may be a capability struct (L57): flattened as one.
            let ty = l.subst(ty);
            let check::Ty::Group(g) = &ty else {
                l.bind(&param.name, &ty, param.span);
                continue;
            };
            let leaves = (p.fields[g].iter())
                .map(|(field, t)| {
                    let name = if f.test {
                        field.clone()
                    } else {
                        format!("{}.{field}", param.name)
                    };
                    l.slot(name, l.ids.held(t), param.span)
                })
                .collect();
            l.groups.push((&param.name, leaves));
        }
        let params = l.locals.len() as u32;
        let body = l.block(&f.body);
        let ret = self.ty(&l.subst(&sig.ret));
        let contract = (!f.contract.is_empty()).then(|| Box::new(l.contract(f, &sig.ret)));
        Func {
            name,
            locals: l.locals,
            params,
            ret,
            body,
            contract,
            span: f.span,
        }
    }
}

/// The parameter paths clause `e` names, as written: `q`, `q.max_attempts`, `result.state`.
fn named_paths<'a>(e: &'a ast::Expr, out: &mut Vec<(&'a str, Vec<&'a str>)>) {
    fn path(e: &ast::Expr) -> Option<(&str, Vec<&str>)> {
        match &e.kind {
            ExprKind::Name(n) => Some((n, Vec::new())),
            ExprKind::Field(base, f) => {
                let (root, mut steps) = path(base)?;
                steps.push(f);
                Some((root, steps))
            }
            _ => None,
        }
    }
    if let Some(p) = path(e) {
        if !out.contains(&p) {
            out.push(p);
        }
        return;
    }
    match &e.kind {
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Field(x, _) => named_paths(x, out),
        ExprKind::Binary(_, a, b, _) | ExprKind::Index(a, b) => {
            named_paths(a, out);
            named_paths(b, out);
        }
        ExprKind::If(c, then, els) => {
            named_paths(c, out);
            then.stmts.iter().for_each(|s| stmt_paths(s, out));
            then.tail.iter().for_each(|t| named_paths(t, out));
            els.iter().for_each(|x| named_paths(x, out));
        }
        ExprKind::IfLet(_, x, then, els) => {
            named_paths(x, out);
            then.stmts.iter().for_each(|s| stmt_paths(s, out));
            then.tail.iter().for_each(|t| named_paths(t, out));
            els.iter().for_each(|x| named_paths(x, out));
        }
        ExprKind::Block(b) => {
            b.stmts.iter().for_each(|s| stmt_paths(s, out));
            b.tail.iter().for_each(|t| named_paths(t, out));
        }
        ExprKind::Call(f, args) => {
            named_paths(f, out);
            args.iter().for_each(|a| named_paths(a, out));
        }
        ExprKind::Method(recv, _, args) => {
            named_paths(recv, out);
            args.iter().for_each(|a| named_paths(a, out));
        }
        ExprKind::List(xs) => xs.iter().for_each(|x| named_paths(x, out)),
        ExprKind::StructLit(_, inits, base) => {
            inits.iter().for_each(|(_, x)| named_paths(x, out));
            base.iter().for_each(|x| named_paths(x, out));
        }
        ExprKind::Module(_, x) => named_paths(x, out),
        ExprKind::Match(x, arms) => {
            named_paths(x, out);
            arms.iter().for_each(|a| named_paths(&a.body, out));
        }
        ExprKind::Closure(_, body) => named_paths(body, out),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::Name(_)
        | ExprKind::Path(..)
        | ExprKind::Turbofish(..) => {}
    }
}

fn stmt_paths<'a>(s: &'a ast::Stmt, out: &mut Vec<(&'a str, Vec<&'a str>)>) {
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::Expr(init) => named_paths(init, out),
        StmtKind::LetElse { init, els, .. } => {
            named_paths(init, out);
            els.stmts.iter().for_each(|s| stmt_paths(s, out));
        }
        StmtKind::Return(Some(x)) => named_paths(x, out),
        _ => {}
    }
}

/// The literal that constant `c` stands for; `check_consts` accepted it.
fn constant(c: &ast::Const) -> ir::ExprKind {
    match &c.value.kind {
        ExprKind::Int(n) => ir::ExprKind::Int(*n),
        ExprKind::Float(x) => ir::ExprKind::Float(f64::from_bits(*x)),
        ExprKind::Str(s) => ir::ExprKind::Str(s.as_str().into()),
        ExprKind::Bool(b) => ir::ExprKind::Bool(*b),
        ExprKind::Unary(_, x) => match x.kind {
            ExprKind::Int(n) => ir::ExprKind::Int(-n),
            ExprKind::Float(x) => ir::ExprKind::Float(-f64::from_bits(x)),
            _ => unreachable!("checked constant"),
        },
        _ => unreachable!("checked constant"),
    }
}

/// Lowers one function.
struct Lowerer<'a> {
    p: &'a Program,
    caps: &'a CapTable,
    ids: &'a Ids,
    /// The module of the function.
    module: &'a str,
    /// The name of the function, or of the one a closure is in, for closure names.
    owner: String,
    /// The type arguments of the instance being lowered; empty for a function not generic.
    binds: Vec<(String, check::Ty)>,
    locals: Vec<Local>,
    /// Names in scope, innermost last.
    scope: Vec<(&'a str, LocalId)>,
    /// Each capability struct parameter: its name and the slot of each field, in field order.
    /// A function has one parameter of a name, and nothing else can bind a capability struct.
    groups: Vec<(&'a str, Vec<LocalId>)>,
}

impl<'a> Lowerer<'a> {
    /// A new slot for `name`, which shadows any earlier one.
    fn bind(&mut self, name: &'a str, ty: &check::Ty, span: Span) -> LocalId {
        self.bind_ty(name, self.ids.held(ty), span)
    }

    fn bind_ty(&mut self, name: &'a str, ty: Ty, span: Span) -> LocalId {
        let id = self.slot(name.to_string(), ty, span);
        self.scope.push((name, id));
        id
    }

    /// A new slot that no name in scope reaches.
    fn slot(&mut self, name: String, ty: Ty, span: Span) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(Local { name, ty, span });
        id
    }

    /// The slot of field `name` of the capability struct parameter `base` names.
    fn leaf(&self, base: &ast::Expr, k: &str, name: &str) -> LocalId {
        let ExprKind::Name(g) = &base.kind else {
            unreachable!("checked capability struct");
        };
        let i = self.p.fields[k]
            .iter()
            .position(|(n, _)| n == name)
            .expect("checked field");
        self.groups
            .iter()
            .find(|(n, _)| n == g)
            .expect("checked capability struct")
            .1[i]
    }

    /// The slot of the capability `e` names: a parameter, or a field of a capability struct.
    fn cap_local(&self, e: &'a ast::Expr) -> LocalId {
        match &e.kind {
            ExprKind::Name(name) => self.lookup(name),
            ExprKind::Field(base, name) => match self.checked(base.span) {
                check::Ty::Group(k) => self.leaf(base, &k, name),
                _ => unreachable!("checked capability receiver"),
            },
            _ => unreachable!("checked capability receiver"),
        }
    }

    /// A call's arguments: a capability struct argument (a parameter passed whole, or a
    /// literal) is one argument per field, in field order (L32).
    fn args(&mut self, args: &'a [ast::Expr]) -> Vec<Expr> {
        let mut out = Vec::new();
        for a in args {
            let check::Ty::Group(k) = self.checked(a.span) else {
                out.push(self.expr(a));
                continue;
            };
            let fields = &self.p.fields[&k];
            let inits = match &a.kind {
                ExprKind::StructLit(_, inits, _) => inits,
                ExprKind::Module(_, inner) => match &inner.kind {
                    ExprKind::StructLit(_, inits, _) => inits,
                    _ => unreachable!("checked capability struct argument"),
                },
                ExprKind::Name(g) => {
                    let ids = &self
                        .groups
                        .iter()
                        .find(|(n, _)| n == g)
                        .expect("checked capability struct")
                        .1;
                    for (id, (_, t)) in ids.iter().zip(fields) {
                        out.push(Expr {
                            kind: ir::ExprKind::Local(*id),
                            ty: self.ids.ty(t),
                            span: a.span,
                        });
                    }
                    continue;
                }
                _ => unreachable!("checked capability struct argument"),
            };
            for (f, _) in fields {
                let (_, x) = inits.iter().find(|(n, _)| n == f).expect("checked field");
                out.push(self.expr(x));
            }
        }
        out
    }

    fn lookup(&self, name: &str) -> LocalId {
        self.local(name).expect("checked name")
    }

    /// The local `name`, if one is in scope; else `name` is a function.
    fn local(&self, name: &str) -> Option<LocalId> {
        self.scope.iter().rev().find(|(n, _)| *n == name).map(|(_, id)| *id)
    }

    /// Function `k` named by the expression at `span`: the instance the checker recorded
    /// there, for a generic function.
    fn func(&self, span: Span, k: &str) -> FuncId {
        match self.p.instances.get(&span) {
            Some((g, args)) => self.ids.instance(g, args.iter().map(|t| self.subst(t)).collect()),
            None => FuncId(self.ids.funcs[k]),
        }
    }

    /// `ty` in the instance being lowered.
    fn subst(&self, ty: &check::Ty) -> check::Ty {
        check::subst(ty, &self.binds)
    }

    /// The checker's type of the expression or `let` at `span`, in this instance.
    fn checked(&self, span: Span) -> check::Ty {
        self.subst(&self.p.types[&span])
    }

    fn block(&mut self, b: &'a ast::Block) -> Block {
        let mark = self.scope.len();
        let block = self.stmts(&b.stmts, b.tail.as_deref());
        self.scope.truncate(mark);
        block
    }

    /// `stmts` then `tail`. A `let`-else becomes a `match` whose pattern arm runs the statements
    /// after it, with its bindings, and whose `_` arm runs its else block.
    fn stmts(&mut self, stmts: &'a [ast::Stmt], tail: Option<&'a ast::Expr>) -> Block {
        let mut out = Vec::new();
        for (i, s) in stmts.iter().enumerate() {
            let StmtKind::LetElse { pat, init, els, .. } = &s.kind else {
                out.push(self.stmt(s));
                continue;
            };
            let scrut = self.expr(init);
            let els = self.block(els);
            let pat = self.pat(pat, &self.checked(init.span));
            let rest = self.stmts(&stmts[i + 1..], tail);
            let ty = rest.tail.as_ref().map_or(Ty::Unit, |t| t.ty.clone());
            let body = |b: Block| Expr {
                kind: ir::ExprKind::Block(b),
                ty: ty.clone(),
                span: s.span,
            };
            let arms = vec![
                Arm { pat, body: body(rest) },
                Arm {
                    pat: Pat::Wild,
                    body: body(els),
                },
            ];
            let m = Expr {
                kind: ir::ExprKind::Match(Box::new(scrut), arms),
                ty: ty.clone(),
                span: s.span,
            };
            return match ty {
                Ty::Unit => {
                    out.push(Stmt {
                        kind: ir::StmtKind::Expr(m),
                        span: s.span,
                    });
                    Block { stmts: out, tail: None }
                }
                _ => Block {
                    stmts: out,
                    tail: Some(Box::new(m)),
                },
            };
        }
        let tail = tail.map(|t| Box::new(self.expr(t)));
        Block { stmts: out, tail }
    }

    fn stmt(&mut self, s: &'a ast::Stmt) -> Stmt {
        let kind = match &s.kind {
            StmtKind::LetElse { .. } => unreachable!("lowered by `stmts`"),
            StmtKind::Let { name, init, .. } => {
                let init = self.expr(init);
                ir::StmtKind::Let(self.bind(name, &self.checked(s.span), s.span), init)
            }
            StmtKind::Assign { target, op, value } => {
                let place = self.place(target);
                let op = match *op {
                    "=" => None,
                    _ => Some(match (*op, self.checked(target.span)) {
                        ("-=", check::Ty::Float) => BinOp::FSub,
                        ("-=", _) => BinOp::Sub,
                        (_, check::Ty::Str) => BinOp::Concat,
                        (_, check::Ty::Float) => BinOp::FAdd,
                        _ => BinOp::Add,
                    }),
                };
                ir::StmtKind::Assign(place, op, self.expr(value))
            }
            StmtKind::Return(value) => ir::StmtKind::Return(value.as_ref().map(|e| self.expr(e))),
            StmtKind::While { cond, body, invariants } => {
                let invariants = self.invariants(invariants);
                ir::StmtKind::While(self.expr(cond), self.block(body), invariants)
            }
            StmtKind::Loop { body } => ir::StmtKind::Loop(self.block(body)),
            StmtKind::For {
                name,
                iter,
                body,
                invariants,
            } => {
                let mark = self.scope.len();
                let kind = match iter {
                    ast::Iter::List(xs) if matches!(self.checked(xs.span), check::Ty::Bytes) => {
                        self.for_bytes(name, xs, body)
                    }
                    ast::Iter::List(xs) => {
                        let xs = self.expr(xs);
                        let check::Ty::List(t) = self.checked(xs.span) else {
                            unreachable!("checked list");
                        };
                        let x = self.bind(name, &t, s.span);
                        ir::StmtKind::ForList(x, xs, self.block(body))
                    }
                    ast::Iter::Range(a, b) => {
                        let (a, b) = (self.expr(a), self.expr(b));
                        let i = self.bind(name, &check::Ty::Int, s.span);
                        let invariants = self.invariants(invariants);
                        ir::StmtKind::ForRange(i, a, b, self.block(body), invariants)
                    }
                };
                self.scope.truncate(mark);
                kind
            }
            StmtKind::Break => ir::StmtKind::Break,
            StmtKind::Continue => ir::StmtKind::Continue,
            StmtKind::Expr(e) => ir::StmtKind::Expr(self.expr(e)),
        };
        Stmt { kind, span: s.span }
    }

    /// `for b in bytes` as `{ let t = bytes; for i in 0..t.len() { let b = t[i]; body } }`:
    /// `bytes` is evaluated once, and the loop sees it as it was when the loop started.
    fn for_bytes(&mut self, name: &'a str, bytes: &'a ast::Expr, body: &'a ast::Block) -> ir::StmtKind {
        let span = bytes.span;
        let (int, bytes_ty) = (self.ids.ty(&check::Ty::Int), self.ids.ty(&check::Ty::Bytes));
        let value = self.expr(bytes);
        let t = self.bind_ty("{for bytes}", bytes_ty.clone(), span);
        let i = self.bind_ty("{for index}", int.clone(), span);
        let read = |x: LocalId, ty: &Ty| Expr {
            kind: ir::ExprKind::Local(x),
            ty: ty.clone(),
            span,
        };
        let len = Expr {
            kind: ir::ExprKind::Builtin(Builtin::BytesLen, Box::new(read(t, &bytes_ty)), Vec::new()),
            ty: int.clone(),
            span,
        };
        let get = Expr {
            kind: ir::ExprKind::Index(Box::new(read(t, &bytes_ty)), Box::new(read(i, &int))),
            ty: int.clone(),
            span,
        };
        let b = self.bind(name, &check::Ty::Int, span);
        let mut inner = self.block(body);
        inner.stmts.insert(
            0,
            Stmt {
                kind: ir::StmtKind::Let(b, get),
                span,
            },
        );
        let zero = Expr {
            kind: ir::ExprKind::Int(0),
            ty: int,
            span,
        };
        let stmts = vec![
            Stmt {
                kind: ir::StmtKind::Let(t, value),
                span,
            },
            Stmt {
                kind: ir::StmtKind::ForRange(i, zero, len, inner, Vec::new()),
                span,
            },
        ];
        let block = Expr {
            kind: ir::ExprKind::Block(Block { stmts, tail: None }),
            ty: self.ids.ty(&check::Ty::Unit),
            span,
        };
        ir::StmtKind::Expr(block)
    }

    /// An assignment target or a mutating method's receiver: a local, then fields and indexes.
    fn place(&mut self, e: &'a ast::Expr) -> Place {
        match &e.kind {
            ExprKind::Name(name) => Place {
                root: self.lookup(name),
                steps: Vec::new(),
            },
            ExprKind::Field(base, name) => {
                let mut place = self.place(base);
                let field = self.field(base.span, name);
                place.steps.push(PlaceStep::Field(field));
                place
            }
            ExprKind::Index(base, index) => {
                let mut place = self.place(base);
                place.steps.push(PlaceStep::Index(self.expr(index), e.span));
                place
            }
            _ => unreachable!("checked place"),
        }
    }

    /// `f`'s contract (L54): the parameters are bound; `result` gets the next slot.
    fn contract(&mut self, f: &'a ast::Fn, ret: &check::Ty) -> Contract {
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        let result = self.bind("result", &self.subst(ret), f.span);
        for c in &f.contract {
            // `result` is out of scope in `requires`: the checker refused it there.
            let clause = self.clause(&c.expr, &c.text, c.span);
            match c.requires {
                true => requires.push(clause),
                false => ensures.push(clause),
            }
        }
        Contract {
            requires,
            ensures,
            result,
        }
    }

    /// A loop's invariants (L58), over the locals in scope at the loop.
    fn invariants(&mut self, invariants: &'a [ast::Invariant]) -> Vec<Clause> {
        (invariants.iter())
            .map(|v| self.clause(&v.expr, &v.text, v.span))
            .collect()
    }

    /// Condition `e`, written `text` at `span`, and each local path it names (`shown`).
    fn clause(&mut self, e: &'a ast::Expr, text: &str, span: Span) -> Clause {
        let cond = self.expr(e);
        let mut paths = Vec::new();
        named_paths(e, &mut paths);
        let shown = paths
            .into_iter()
            .filter_map(|(root, steps)| {
                let slot = self.local(root)?;
                let mut ty = self.locals[slot.0 as usize].ty.clone();
                let mut fields = Vec::new();
                for step in &steps {
                    let Ty::Struct(s) = ty else { return None };
                    let def = self.ids.structs.list.borrow()[s.0 as usize].clone();
                    let all = check::fields_of(&self.p.fields, &self.p.tparams, &def);
                    let i = all.iter().position(|(n, _)| n == step)?;
                    ty = self.ids.held(&all[i].1);
                    fields.push(i as u32);
                }
                let text = std::iter::once(root).chain(steps).collect::<Vec<_>>().join(".");
                Some((text, slot, fields))
            })
            .collect();
        Clause {
            cond,
            text: text.to_string(),
            span,
            shown,
        }
    }

    /// The index of field `name` in the struct that the expression at `base` has.
    fn field(&self, base: Span, name: &str) -> u32 {
        let check::Ty::Struct(s, _) = self.checked(base) else {
            unreachable!("checked field");
        };
        self.p.fields[&s]
            .iter()
            .position(|(n, _)| n == name)
            .expect("checked field") as u32
    }

    /// The enum of a value of type `ty`, and the index of its variant `v`.
    fn variant(&self, ty: &check::Ty, v: &str) -> Option<(EnumRef, u32)> {
        let (i, _) = variant(&shape(&self.p.variants, &self.p.tparams, ty).1, v)?;
        let en = match ty {
            check::Ty::Option(_) => EnumRef::Option,
            check::Ty::Result(..) => EnumRef::Result,
            check::Ty::Enum(..) => EnumRef::User(EnumId(self.ids.enums.id(ty))),
            _ => unreachable!("only enums have variants"),
        };
        Some((en, i as u32))
    }

    fn exprs(&mut self, es: &'a [ast::Expr]) -> Vec<Expr> {
        es.iter().map(|e| self.expr(e)).collect()
    }

    fn expr(&mut self, e: &'a ast::Expr) -> Expr {
        let ty = &self.checked(e.span);
        let kind = match &e.kind {
            ExprKind::Int(n) => ir::ExprKind::Int(*n),
            ExprKind::Float(x) => ir::ExprKind::Float(f64::from_bits(*x)),
            ExprKind::Str(s) => ir::ExprKind::Str(s.as_str().into()),
            ExprKind::Bool(b) => ir::ExprKind::Bool(*b),
            ExprKind::Unit => ir::ExprKind::Unit,
            ExprKind::Name(name) if builtin(name).is_some() => self.variant_value(ty, name, &[]),
            ExprKind::Name(_) if matches!(ty, check::Ty::Group(_)) => {
                unreachable!("a capability struct stands only as an argument or a field read's base")
            }
            ExprKind::Name(name) => match self.local(name) {
                Some(x) => ir::ExprKind::Local(x),
                None => match self.p.consts.get(&*key(self.module, name)) {
                    Some(c) => constant(c),
                    None => ir::ExprKind::FnRef(self.func(e.span, &key(self.module, name))),
                },
            },
            ExprKind::Turbofish(name, _) => ir::ExprKind::FnRef(self.func(e.span, &key(self.module, name))),
            ExprKind::Unary(op, x) => {
                let op = match *op {
                    "-" if *ty == check::Ty::Float => UnOp::FNeg,
                    "-" => UnOp::Neg,
                    _ => UnOp::Not,
                };
                ir::ExprKind::Unary(op, Box::new(self.expr(x)))
            }
            ExprKind::Binary(op, a, b, op_span) => {
                let float = self.checked(a.span) == check::Ty::Float;
                let op = match *op {
                    "+" if float => BinOp::FAdd,
                    "-" if float => BinOp::FSub,
                    "*" if float => BinOp::FMul,
                    "/" if float => BinOp::FDiv,
                    "%" if float => BinOp::FRem,
                    "<" if float => BinOp::FLt,
                    "<=" if float => BinOp::FLe,
                    ">" if float => BinOp::FGt,
                    ">=" if float => BinOp::FGe,
                    "+" if *ty == check::Ty::Str => BinOp::Concat,
                    "+" => BinOp::Add,
                    "-" => BinOp::Sub,
                    "*" => BinOp::Mul,
                    "/" => BinOp::Div,
                    "%" => BinOp::Rem,
                    "<" => BinOp::Lt,
                    "<=" => BinOp::Le,
                    ">" => BinOp::Gt,
                    ">=" => BinOp::Ge,
                    "==" => BinOp::Eq,
                    "!=" => BinOp::Ne,
                    "&&" => BinOp::And,
                    "||" => BinOp::Or,
                    _ => unreachable!("checked operator"),
                };
                ir::ExprKind::Binary(op, Box::new(self.expr(a)), Box::new(self.expr(b)), *op_span)
            }
            ExprKind::If(cond, then, els) => ir::ExprKind::If(
                Box::new(self.expr(cond)),
                self.block(then),
                els.as_ref().map(|x| Box::new(self.expr(x))),
            ),
            ExprKind::Block(b) => ir::ExprKind::Block(self.block(b)),
            ExprKind::Call(callee, args) => self.call(ty, callee, args),
            ExprKind::Method(recv, name, args) => self.method(recv, name, args, ty),
            ExprKind::Field(base, name) => match self.checked(base.span) {
                check::Ty::Group(k) => ir::ExprKind::Local(self.leaf(base, &k, name)),
                _ => {
                    let field = self.field(base.span, name);
                    ir::ExprKind::Field(Box::new(self.expr(base)), field)
                }
            },
            ExprKind::Index(base, index) => ir::ExprKind::Index(Box::new(self.expr(base)), Box::new(self.expr(index))),
            ExprKind::List(items) => ir::ExprKind::List(self.exprs(items)),
            ExprKind::StructLit(_, inits, base) => self.struct_lit(ty, inits, base.as_deref()),
            ExprKind::Path(_, v) => self.variant_value(ty, v, &[]),
            ExprKind::Module(m, inner) => match &inner.kind {
                ExprKind::StructLit(_, inits, base) => self.struct_lit(ty, inits, base.as_deref()),
                ExprKind::Path(_, v) => self.variant_value(ty, v, &[]),
                ExprKind::Name(name) if self.p.consts.contains_key(&format!("{m}::{name}")) => {
                    constant(&self.p.consts[&format!("{m}::{name}")])
                }
                ExprKind::Name(name) | ExprKind::Turbofish(name, _) => {
                    ir::ExprKind::FnRef(self.func(e.span, &format!("{m}::{name}")))
                }
                _ => unreachable!("checked module path"),
            },
            ExprKind::Match(scrut, arms) => self.match_expr(scrut, arms),
            ExprKind::IfLet(pat, scrut, then, els) => {
                let scrut = self.expr(scrut);
                let mark = self.scope.len();
                let pat = self.pat(pat, &self.checked(scrut.span));
                let then = Expr {
                    kind: ir::ExprKind::Block(self.block(then)),
                    ty: self.ids.ty(ty),
                    span: then.span,
                };
                self.scope.truncate(mark);
                let els = match els {
                    Some(x) => self.expr(x),
                    None => Expr {
                        kind: ir::ExprKind::Unit,
                        ty: Ty::Unit,
                        span: e.span,
                    },
                };
                let arms = vec![
                    Arm { pat, body: then },
                    Arm {
                        pat: Pat::Wild,
                        body: els,
                    },
                ];
                ir::ExprKind::Match(Box::new(scrut), arms)
            }
            ExprKind::Try(x) => ir::ExprKind::Try(Box::new(self.expr(x))),
            ExprKind::Closure(params, body) => self.closure(e.span, ty, params, body),
        };
        Expr {
            kind,
            ty: self.ids.ty(ty),
            span: e.span,
        }
    }

    fn call(&mut self, ty: &check::Ty, callee: &'a ast::Expr, args: &'a [ast::Expr]) -> ir::ExprKind {
        let k = match &callee.kind {
            ExprKind::Name(name) if builtin(name).is_some() => return self.variant_value(ty, name, args),
            ExprKind::Name(name) if self.local(name).is_none() && name == "assume" => {
                let [a] = args else { unreachable!("checked assume") };
                return ir::ExprKind::Assume(Box::new(self.expr(a)));
            }
            ExprKind::Name(name) if self.local(name).is_none() && (name == "assert" || name == "assert_eq") => {
                let [a, b] = args else { unreachable!("checked assert") };
                let (a, b) = (Box::new(self.expr(a)), Box::new(self.expr(b)));
                return match name.as_str() {
                    "assert" => ir::ExprKind::Assert(a, b),
                    _ => ir::ExprKind::AssertEq(a, b),
                };
            }
            ExprKind::Name(name) if self.local(name).is_none() => key(self.module, name).into_owned(),
            ExprKind::Turbofish(name, _) => key(self.module, name).into_owned(),
            ExprKind::Path(en, _) if en == "Map" || en == "HashMap" => return ir::ExprKind::MapNew,
            ExprKind::Path(en, _) if en == "Sha256" => {
                let unit = ir::Expr {
                    kind: ir::ExprKind::Unit,
                    ty: Ty::Unit,
                    span: callee.span,
                };
                return ir::ExprKind::Builtin(Builtin::Sha256New, Box::new(unit), Vec::new());
            }
            // An empty `Json::Obj`.
            ExprKind::Path(en, v) if en == "Json" && v == "obj" => {
                let m = check::Ty::Map(Box::new(check::Ty::Str), Box::new(ty.clone()));
                let map = ir::Expr {
                    kind: ir::ExprKind::MapNew,
                    ty: self.ids.ty(&m),
                    span: callee.span,
                };
                let (en, i) = self.variant(ty, "Obj").expect("Json's Obj");
                return ir::ExprKind::Variant(en, i, vec![map]);
            }
            ExprKind::Path(_, v) => return self.variant_value(ty, v, args),
            ExprKind::Module(m, inner) => match &inner.kind {
                ExprKind::Name(name) | ExprKind::Turbofish(name, _) => format!("{m}::{name}"),
                ExprKind::Path(_, v) => return self.variant_value(ty, v, args),
                _ => unreachable!("checked callee"),
            },
            _ => return ir::ExprKind::CallValue(Box::new(self.expr(callee)), self.args(args)),
        };
        ir::ExprKind::Call(self.func(callee.span, &k), self.args(args))
    }

    /// Lifts the closure at `span`, of type `ty`, to a new function whose parameters are its
    /// captures, then its own; the closure value copies the captured locals.
    fn closure(
        &mut self,
        span: Span,
        ty: &check::Ty,
        params: &'a [ast::ClosureParam],
        body: &'a ast::Expr,
    ) -> ir::ExprKind {
        let check::Ty::Fn(tys, ret) = ty else {
            unreachable!("checked closure");
        };
        let mut inner = Lowerer {
            p: self.p,
            caps: self.caps,
            ids: self.ids,
            module: self.module,
            owner: self.owner.clone(),
            binds: self.binds.clone(),
            locals: Vec::new(),
            scope: Vec::new(),
            groups: Vec::new(),
        };
        let names = &self.p.captures[&span];
        let mut captured = Vec::new();
        for name in names {
            let x = self.lookup(name);
            let local = &self.locals[x.0 as usize];
            // The checker refuses this; a capability in a closure would carry authority.
            assert!(!matches!(local.ty, Ty::Cap(_)), "closure captures capability `{name}`");
            inner.bind_ty(name, local.ty.clone(), local.span);
            captured.push(x);
        }
        for (p, t) in params.iter().zip(tys) {
            let check::Ty::Group(g) = t else {
                inner.bind(&p.name, t, p.span);
                continue;
            };
            let leaves = (self.p.fields[g].iter())
                .map(|(field, t)| inner.slot(format!("{}.{field}", p.name), self.ids.held(t), p.span))
                .collect();
            inner.groups.push((&p.name, leaves));
        }
        let n = self.ids.closures.get();
        self.ids.closures.set(n + 1);
        let (index, id) = self.ids.reserve();
        let nparams = inner.locals.len() as u32;
        let body = inner.expr(body);
        let f = Func {
            name: format!("{}::{{closure#{n}}}", self.owner),
            locals: inner.locals,
            params: nparams,
            ret: self.ids.ty(ret),
            body: Block {
                stmts: Vec::new(),
                tail: Some(Box::new(body)),
            },
            contract: None,
            span,
        };
        self.ids.lifted.borrow_mut()[index] = Some(f);
        ir::ExprKind::Closure(id, captured)
    }

    /// `E::V(args)`, `Some(x)` and the like, where `ty` is the value's enum type.
    fn variant_value(&mut self, ty: &check::Ty, v: &str, args: &'a [ast::Expr]) -> ir::ExprKind {
        let (en, i) = self.variant(ty, v).expect("checked variant");
        ir::ExprKind::Variant(en, i, self.exprs(args))
    }

    /// Fields keep source order, which is evaluation order. With `..base`, as Rust: the written
    /// fields in order, then `base` once into a new local, then the other fields read from it.
    /// A written field that is not a literal goes to a local first, so that it runs before
    /// `base`; the base's last use is a move into its local, and each field read a copy.
    fn struct_lit(
        &mut self,
        ty: &check::Ty,
        inits: &'a [(String, ast::Expr)],
        base: Option<&'a ast::Expr>,
    ) -> ir::ExprKind {
        let check::Ty::Struct(k, _) = ty else {
            unreachable!("checked struct literal");
        };
        let fields = &self.p.fields[k];
        let index = |name: &str| fields.iter().position(|(n, _)| n == name).expect("checked field") as u32;
        let id = StructId(self.ids.structs.id(ty));
        let Some(base) = base else {
            let inits = inits.iter().map(|(name, x)| (index(name), self.expr(x))).collect();
            return ir::ExprKind::StructLit(id, inits);
        };
        let declared = check::fields_of(&self.p.fields, &self.p.tparams, ty);
        let (mut stmts, mut out) = (Vec::new(), Vec::new());
        let mark = self.scope.len();
        let local = |l: &mut Self, ty: Ty, value: Expr, stmts: &mut Vec<Stmt>| {
            let (span, x) = (value.span, l.bind_ty("{struct update}", ty.clone(), value.span));
            stmts.push(Stmt {
                kind: ir::StmtKind::Let(x, value),
                span,
            });
            Expr {
                kind: ir::ExprKind::Local(x),
                ty,
                span,
            }
        };
        for (name, x) in inits {
            let (i, x) = (index(name), self.expr(x));
            let literal = matches!(
                x.kind,
                ir::ExprKind::Int(_) | ir::ExprKind::Float(_) | ir::ExprKind::Bool(_) | ir::ExprKind::Str(_)
            );
            let x = match literal {
                true => x,
                false => local(self, self.ids.held(&declared[i as usize].1), x, &mut stmts),
            };
            out.push((i, x));
        }
        let b = self.expr(base);
        let b = local(self, self.ids.ty(ty), b, &mut stmts);
        for (i, (_, t)) in declared.iter().enumerate() {
            if !out.iter().any(|(j, _)| *j == i as u32) {
                let read = ir::ExprKind::Field(Box::new(b.clone()), i as u32);
                out.push((
                    i as u32,
                    Expr {
                        kind: read,
                        ty: self.ids.held(t),
                        span: base.span,
                    },
                ));
            }
        }
        self.scope.truncate(mark);
        ir::ExprKind::Block(Block {
            stmts,
            tail: Some(Box::new(Expr {
                kind: ir::ExprKind::StructLit(id, out),
                ty: self.ids.ty(ty),
                span: base.span,
            })),
        })
    }

    /// `o.or(x)` is `{ let a = o; let b = x; match a { None => b, _ => a } }` (`x` is evaluated
    /// even when `o` is `Some`, as Rust's); `o.or_else(f)` is `match o { Some(v) => Some(v),
    /// None => f() }`, and on a `Result` `match r { Ok(v) => Ok(v), Err(e) => f(e) }`, the arm
    /// rebuilt at the result's type `out`.
    fn or_else(&mut self, recv: &'a ast::Expr, name: &str, args: &'a [ast::Expr], out: &check::Ty) -> ir::ExprKind {
        let rt = self.checked(recv.span);
        let span = recv.span;
        let mark = self.scope.len();
        let local = |id: LocalId, ty: &Ty| Expr {
            kind: ir::ExprKind::Local(id),
            ty: ty.clone(),
            span,
        };
        let (recv_ir, rty, oty) = (self.expr(recv), self.ids.ty(&rt), self.ids.ty(out));
        if name == "or" {
            let arg = self.expr(&args[0]);
            let a = self.bind_ty("{or receiver}", rty.clone(), span);
            let b = self.bind_ty("{or other}", rty.clone(), span);
            let (_, none) = self.variant(&rt, "None").expect("Option's None");
            let stmts = vec![
                Stmt {
                    kind: ir::StmtKind::Let(a, recv_ir),
                    span,
                },
                Stmt {
                    kind: ir::StmtKind::Let(b, arg),
                    span,
                },
            ];
            let arms = vec![
                Arm {
                    pat: Pat::Variant(none, Vec::new()),
                    body: local(b, &rty),
                },
                Arm {
                    pat: Pat::Wild,
                    body: local(a, &rty),
                },
            ];
            let tail = Expr {
                kind: ir::ExprKind::Match(Box::new(local(a, &rty)), arms),
                ty: oty,
                span,
            };
            self.scope.truncate(mark);
            return ir::ExprKind::Block(Block {
                stmts,
                tail: Some(Box::new(tail)),
            });
        }
        let (keep, run, inner, arg_ty) = match &rt {
            check::Ty::Option(t) => ("Some", "None", (**t).clone(), None),
            check::Ty::Result(t, e) => ("Ok", "Err", (**t).clone(), Some((**e).clone())),
            _ => unreachable!("checked or_else"),
        };
        let f = self.expr(&args[0]);
        let (en, keep_i) = self.variant(&rt, keep).expect("checked variant");
        let (_, run_i) = self.variant(&rt, run).expect("checked variant");
        let v = self.bind("{or_else value}", &inner, span);
        let vty = self.ids.held(&inner);
        let rebuilt = Expr {
            kind: ir::ExprKind::Variant(en, keep_i, vec![local(v, &vty)]),
            ty: oty.clone(),
            span,
        };
        let keep_arm = Arm {
            pat: Pat::Variant(keep_i, vec![Pat::Bind(v)]),
            body: rebuilt,
        };
        self.scope.truncate(mark);
        let (pat, call_args) = match &arg_ty {
            None => (Pat::Variant(run_i, Vec::new()), Vec::new()),
            Some(e) => {
                let ev = self.bind("{or_else error}", e, span);
                let ety = self.ids.held(e);
                self.scope.truncate(mark);
                (Pat::Variant(run_i, vec![Pat::Bind(ev)]), vec![local(ev, &ety)])
            }
        };
        let call = Expr {
            kind: ir::ExprKind::CallValue(Box::new(f), call_args),
            ty: oty.clone(),
            span,
        };
        ir::ExprKind::Match(Box::new(recv_ir), vec![keep_arm, Arm { pat, body: call }])
    }

    fn method(&mut self, recv: &'a ast::Expr, name: &str, args: &'a [ast::Expr], out: &check::Ty) -> ir::ExprKind {
        use check::Ty as T;
        let mutation = match (&self.checked(recv.span), name) {
            // L35: the name first, then the two calls, each audited as the program wrote it.
            (T::Cap(c), "header") if c == "Incoming" => {
                let methods = &self.caps.caps[self.ids.caps[c] as usize].methods;
                let at = |m: &str| methods.iter().position(|(n, ..)| n == m).expect("caps.wit") as u32;
                let (names, values) = (at("header_names"), at("header_values"));
                let local = self.cap_local(recv);
                let strs = self.ids.ty(&T::List(Box::new(T::Str)));
                let call = |m| Expr {
                    kind: ir::ExprKind::CapCall(local, m, Vec::new()),
                    ty: strs.clone(),
                    span: recv.span,
                };
                let name = self.expr(&args[0]);
                return ir::ExprKind::Builtin(Builtin::IncomingHeader, Box::new(name), vec![call(names), call(values)]);
            }
            (T::Struct(s, _), "header") if s == "HttpResponse" => {
                let headers = Expr {
                    kind: ir::ExprKind::Field(Box::new(self.expr(recv)), self.field(recv.span, "headers")),
                    ty: self.ids.ty(&T::List(Box::new(T::Str))),
                    span: recv.span,
                };
                return ir::ExprKind::Builtin(Builtin::HeadersGet, Box::new(headers), self.exprs(args));
            }
            (T::Cap(c), _) => {
                let methods = &self.caps.caps[self.ids.caps[c] as usize].methods;
                let m = methods.iter().position(|(n, ..)| n == name).expect("checked method");
                return ir::ExprKind::CapCall(self.cap_local(recv), m as u32, self.exprs(args));
            }
            // L52: `or`, `or_else` are the `match` a program would write.
            (T::Option(_) | T::Result(..), "or" | "or_else") => return self.or_else(recv, name, args, out),
            // L50: `is_empty()` is `len() == 0`.
            (T::Str | T::Bytes | T::List(_) | T::Map(..) | T::HashMap(..), "is_empty") => {
                let len = match self.checked(recv.span) {
                    T::Str => Builtin::StrLen,
                    T::Bytes => Builtin::BytesLen,
                    T::List(_) => Builtin::ListLen,
                    _ => Builtin::MapLen,
                };
                let int = self.ids.ty(&T::Int);
                let len = Expr {
                    kind: ir::ExprKind::Builtin(len, Box::new(self.expr(recv)), Vec::new()),
                    ty: int.clone(),
                    span: recv.span,
                };
                let zero = Expr {
                    kind: ir::ExprKind::Int(0),
                    ty: int,
                    span: recv.span,
                };
                return ir::ExprKind::Binary(BinOp::Eq, Box::new(len), Box::new(zero), recv.span);
            }
            (T::Bool, "to_str") => {
                let lit = |s: &str| Expr {
                    kind: ir::ExprKind::Str(s.into()),
                    ty: self.ids.ty(&T::Str),
                    span: recv.span,
                };
                let no = Expr {
                    kind: ir::ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(Box::new(lit("false"))),
                    }),
                    ty: self.ids.ty(&T::Str),
                    span: recv.span,
                };
                let yes = Block {
                    stmts: Vec::new(),
                    tail: Some(Box::new(lit("true"))),
                };
                return ir::ExprKind::If(Box::new(self.expr(recv)), yes, Some(Box::new(no)));
            }
            (T::List(_), "push") => Mut::ListPush,
            (T::List(_), "sort") => Mut::ListSort,
            (T::List(_), "pop") => Mut::ListPop,
            (T::List(_), "sort_by") => Mut::ListSortBy,
            (T::List(_), "sort_by_key") => Mut::ListSortByKey,
            (T::List(_), "reverse") => Mut::ListReverse,
            (T::Bytes, "extend") => Mut::BytesExtend,
            (T::Bytes, "extend_back") => Mut::BytesExtendBack,
            (T::List(_), "extend") => Mut::ListExtend,
            (T::Bytes, "push") => Mut::BytesPush,
            (T::Map(..) | T::HashMap(..), "insert") => Mut::MapInsert,
            (T::Map(..) | T::HashMap(..), "remove") => Mut::MapRemove,
            (recv_ty, _) => {
                let b = match (recv_ty, name) {
                    (T::Int, "to_str") => Builtin::IntToStr,
                    (T::Str, "len") => Builtin::StrLen,
                    (T::Str, "to_bytes") => Builtin::StrToBytes,
                    (T::Str, "split") => Builtin::StrSplit,
                    (T::Str, "lines") => Builtin::StrLines,
                    (T::Str, "chars") => Builtin::StrChars,
                    (T::Str, "trim") => Builtin::StrTrim,
                    (T::Str, "contains") => Builtin::StrContains,
                    (T::Str, "starts_with") => Builtin::StrStartsWith,
                    (T::Str, "parse_int") => Builtin::StrParseInt,
                    (T::Str, "ends_with") => Builtin::StrEndsWith,
                    (T::Str, "strip_prefix") => Builtin::StrStripPrefix,
                    (T::Str, "strip_suffix") => Builtin::StrStripSuffix,
                    (T::Str, "find") => Builtin::StrFind,
                    (T::Str, "replace") => Builtin::StrReplace,
                    (T::List(_), "contains") => Builtin::ListContains,
                    (T::Bytes, "len") => Builtin::BytesLen,
                    (T::Bytes, "to_str") => Builtin::BytesToStr,
                    (T::Bytes, "try_to_str") => Builtin::BytesTryToStr,
                    (T::Str, "rfind") => Builtin::StrRfind,
                    (T::Bytes, "find") => Builtin::BytesFind,
                    (T::Bytes, "rfind") => Builtin::BytesRfind,
                    (T::Bytes, "split") => Builtin::BytesSplit,
                    (T::Bytes, "lines") => Builtin::BytesLines,
                    (T::Bytes, "to_str_lossy") => Builtin::BytesToStrLossy,
                    (T::List(_), "len") => Builtin::ListLen,
                    (T::Map(..) | T::HashMap(..), "len") => Builtin::MapLen,
                    (T::Map(..) | T::HashMap(..), "keys") => Builtin::MapKeys,
                    (T::Map(..) | T::HashMap(..), "get") => Builtin::MapGet,
                    (T::Option(_), "unwrap_or") => Builtin::OptionUnwrapOr,
                    (T::Option(_), "is_some") => Builtin::OptionIsSome,
                    (T::Option(_), "is_none") => Builtin::OptionIsNone,
                    (T::Result(..), "unwrap_or") => Builtin::ResultUnwrapOr,
                    (T::Result(..), "is_ok") => Builtin::ResultIsOk,
                    (T::Result(..), "is_err") => Builtin::ResultIsErr,
                    (T::Result(..), "ok") => Builtin::ResultOk,
                    (T::Result(..), "err") => Builtin::ResultErr,
                    (T::Option(_), "ok_or") => Builtin::OptionOkOr,
                    (T::Int, "to_float") => Builtin::IntToFloat,
                    (T::Str, "parse_float") => Builtin::StrParseFloat,
                    (T::Float, "to_str") => Builtin::FloatToStr,
                    (T::Float, "to_int") => Builtin::FloatToInt,
                    (T::Float, "abs") => Builtin::FloatAbs,
                    (T::Float, "floor") => Builtin::FloatFloor,
                    (T::Float, "ceil") => Builtin::FloatCeil,
                    (T::Float, "round") => Builtin::FloatRound,
                    (T::Float, "sqrt") => Builtin::FloatSqrt,
                    (T::Float, "ln") => Builtin::FloatLn,
                    (T::Float, "exp") => Builtin::FloatExp,
                    (T::Float, "is_nan") => Builtin::FloatIsNan,
                    (T::Float, "is_finite") => Builtin::FloatIsFinite,
                    (T::Float, "is_infinite") => Builtin::FloatIsInfinite,
                    (T::Str, "slice") => Builtin::StrSlice,
                    (T::Bytes, "slice") => Builtin::BytesSlice,
                    (T::Option(_), "map") => Builtin::OptionMap,
                    (T::Option(_), "and_then") => Builtin::OptionAndThen,
                    (T::Result(..), "map") => Builtin::ResultMap,
                    (T::Result(..), "map_err") => Builtin::ResultMapErr,
                    (T::Result(..), "and_then") => Builtin::ResultAndThen,
                    (T::List(_), "map") => Builtin::ListMap,
                    (T::List(_), "filter") => Builtin::ListFilter,
                    (T::List(_), "any") => Builtin::ListAny,
                    (T::List(_), "all") => Builtin::ListAll,
                    (T::Bytes, "any") => Builtin::BytesAny,
                    (T::Bytes, "all") => Builtin::BytesAll,
                    (T::Str, "parse_json") => Builtin::StrParseJson,
                    (T::Enum(k, _), "as_int") if k == "SqlValue" => Builtin::SqlAsInt,
                    (T::Enum(k, _), "as_float") if k == "SqlValue" => Builtin::SqlAsFloat,
                    (T::Enum(k, _), "as_str") if k == "SqlValue" => Builtin::SqlAsStr,
                    (T::Enum(k, _), "as_bytes") if k == "SqlValue" => Builtin::SqlAsBytes,
                    (T::Enum(k, _), "is_null") if k == "SqlValue" => Builtin::SqlIsNull,
                    (T::Enum(k, _), "to_str") => match k.as_str() {
                        "IoErr" => Builtin::IoErrToStr,
                        "HttpErr" => Builtin::HttpErrToStr,
                        "WebErr" => Builtin::WebErrToStr,
                        "KvErr" => Builtin::KvErrToStr,
                        "DbErr" => Builtin::DbErrToStr,
                        _ => unreachable!("checked error enum"),
                    },
                    (T::Enum(..), "with") => Builtin::JsonWith,
                    (T::Enum(..), "get_str") => Builtin::JsonGetStr,
                    (T::Enum(..), "get_int") => Builtin::JsonGetInt,
                    (T::Enum(..), "get_float") => Builtin::JsonGetFloat,
                    (T::Enum(..), "get_bool") => Builtin::JsonGetBool,
                    (T::Enum(..), "get_list") => Builtin::JsonGetList,
                    (T::Enum(..), "to_json") => Builtin::JsonToJson,
                    (T::Enum(..), "get") => Builtin::JsonGet,
                    (T::Enum(..), "at") => Builtin::JsonAt,
                    (T::Enum(..), "as_str") => Builtin::JsonAsStr,
                    (T::Enum(..), "as_int") => Builtin::JsonAsInt,
                    (T::Enum(..), "as_float") => Builtin::JsonAsFloat,
                    (T::Enum(..), "as_bool") => Builtin::JsonAsBool,
                    (T::Enum(..), "as_list") => Builtin::JsonAsList,
                    (T::Enum(..), "as_map") => Builtin::JsonAsMap,
                    (T::List(_), "slice") => Builtin::ListSlice,
                    (T::List(_), "join") => Builtin::ListJoin,
                    (T::Int, "min") => Builtin::IntMin,
                    (T::Int, "max") => Builtin::IntMax,
                    (T::Float, "min") => Builtin::FloatMin,
                    (T::Float, "max") => Builtin::FloatMax,
                    (T::Str, "to_lowercase") => Builtin::StrToLowercase,
                    (T::Str, "to_uppercase") => Builtin::StrToUppercase,
                    (T::Str, "is_alphanumeric") => Builtin::StrIsAlphanumeric,
                    (T::Option(_), "unwrap_or_else") => Builtin::OptionUnwrapOrElse,
                    (T::Result(..), "unwrap_or_else") => Builtin::ResultUnwrapOrElse,
                    (T::Bytes, "sha256") => Builtin::BytesSha256,
                    (T::Str, "sha256") => Builtin::StrSha256,
                    (T::Bytes, "to_hex") => Builtin::BytesToHex,
                    (T::Str, "from_hex") => Builtin::StrFromHex,
                    (T::Bytes, "ct_eq") => Builtin::BytesCtEq,
                    (T::Str, "ct_eq") => Builtin::StrCtEq,
                    (T::Int, "checked_add") => Builtin::IntCheckedAdd,
                    (T::Int, "checked_sub") => Builtin::IntCheckedSub,
                    (T::Int, "checked_mul") => Builtin::IntCheckedMul,
                    (T::Int, "pow") => Builtin::IntPow,
                    (T::Int, "abs") => Builtin::IntAbs,
                    (T::Int, "bit_and") => Builtin::IntBitAnd,
                    (T::Int, "bit_or") => Builtin::IntBitOr,
                    (T::Int, "bit_xor") => Builtin::IntBitXor,
                    (T::Int, "shl") => Builtin::IntShl,
                    (T::Int, "shr") => Builtin::IntShr,
                    (T::Str, "url_decode") => Builtin::StrUrlDecode,
                    (T::Str, "form_decode") => Builtin::StrFormDecode,
                    (T::Str, "url_encode") => Builtin::StrUrlEncode,
                    (T::Str, "pad_start") => Builtin::StrPadStart,
                    (T::Bytes, "to_base64") => Builtin::BytesToBase64,
                    (T::Bytes, "to_base64url") => Builtin::BytesToBase64Url,
                    (T::Str, "from_base64") => Builtin::StrFromBase64,
                    (T::Str, "from_base64url") => Builtin::StrFromBase64Url,
                    (T::Int, "iso_utc") => Builtin::IntIsoUtc,
                    (T::Str, "parse_iso_utc") => Builtin::StrParseIsoUtc,
                    (T::Option(_), "unwrap") => Builtin::OptionUnwrap,
                    (T::Option(_), "expect") => Builtin::OptionExpect,
                    (T::Result(..), "unwrap") => Builtin::ResultUnwrap,
                    (T::Result(..), "expect") => Builtin::ResultExpect,
                    (T::Int, "checked_pow") => Builtin::IntCheckedPow,
                    (T::Int, "cmp") => Builtin::IntCmp,
                    (T::Str, "cmp") => Builtin::StrCmp,
                    (T::Str, "repeat") => Builtin::StrRepeat,
                    (T::List(_), "repeat") => Builtin::ListRepeat,
                    (T::Bytes, "find_any") => Builtin::BytesFindAny,
                    (T::Bytes, "find_from") => Builtin::BytesFindFrom,
                    (T::Bytes, "utf8_valid_up_to") => Builtin::BytesUtf8ValidUpTo,
                    (T::Int, "to_be_bytes") => Builtin::IntToBeBytes,
                    (T::Bytes, "be_int") => Builtin::BytesBeInt,
                    (T::Int, "to_le_bytes") => Builtin::IntToLeBytes,
                    (T::Bytes, "le_int") => Builtin::BytesLeInt,
                    (T::Bytes, "crc32") => Builtin::BytesCrc32,
                    (T::Bytes, "reverse") => Builtin::BytesReverse,
                    (T::Str, "byte_at") => Builtin::StrByteAt,
                    (T::Int, "within") => Builtin::IntWithin,
                    (T::Str, "into_alphabet") => Builtin::StrIntoAlphabet,
                    (T::Result(..), "unwrap_err") => Builtin::ResultUnwrapErr,
                    (T::Struct(k, _), "update") if k == "Sha256" => Builtin::Sha256Update,
                    (T::Struct(k, _), "finish") if k == "Sha256" => Builtin::Sha256Finish,
                    _ => unreachable!("checked method"),
                };
                return ir::ExprKind::Builtin(b, Box::new(self.expr(recv)), self.exprs(args));
            }
        };
        // The place's indexes come before the arguments.
        let place = self.place(recv);
        ir::ExprKind::Mutate(place, mutation, self.exprs(args))
    }

    fn match_expr(&mut self, scrut: &'a ast::Expr, arms: &'a [ast::Arm]) -> ir::ExprKind {
        let scrut = self.expr(scrut);
        let st = self.checked(scrut.span);
        let arms = (arms.iter())
            .map(|arm| {
                let mark = self.scope.len();
                let pat = self.pat(&arm.pat, &st);
                let body = self.expr(&arm.body);
                self.scope.truncate(mark);
                Arm { pat, body }
            })
            .collect();
        ir::ExprKind::Match(Box::new(scrut), arms)
    }

    /// Pattern `p` on a scrutinee of type `st`, binding its names in new slots.
    fn pat(&mut self, p: &'a ast::Pat, st: &check::Ty) -> Pat {
        match &p.kind {
            PatKind::Wild => Pat::Wild,
            PatKind::Int(n) => Pat::Int(*n),
            PatKind::Str(s) => Pat::Str(s.clone()),
            PatKind::Bool(b) => Pat::Bool(*b),
            PatKind::Name(n) => match self.variant(st, n) {
                Some((_, i)) => Pat::Variant(i, Vec::new()),
                None => Pat::Bind(self.bind(n, st, p.span)),
            },
            PatKind::Module(_, inner) => self.pat(inner, st),
            PatKind::Variant(_, v, parts) => {
                let (_, i) = self.variant(st, v).expect("checked variant");
                let payload = &shape(&self.p.variants, &self.p.tparams, st).1[i as usize].1;
                Pat::Variant(i, parts.iter().zip(payload).map(|(q, ty)| self.pat(q, ty)).collect())
            }
            PatKind::Or(alts) => {
                let mark = self.scope.len();
                let mut out = vec![self.pat(&alts[0], st)];
                let bound = self.scope[mark..].to_vec();
                for alt in &alts[1..] {
                    // Lowered with new slots, then renamed to the first alternative's.
                    let (scope, locals) = (self.scope.len(), self.locals.len());
                    let mut q = self.pat(alt, st);
                    let to: Vec<(LocalId, LocalId)> = (self.scope.drain(scope..))
                        .map(|(n, id)| (id, bound.iter().find(|(m, _)| *m == n).expect("checked alternative").1))
                        .collect();
                    self.locals.truncate(locals);
                    rename(&mut q, &to);
                    out.push(q);
                }
                Pat::Or(out)
            }
        }
    }
}

/// Replaces each binding's slot in `p` by its image under `to`.
fn rename(p: &mut Pat, to: &[(LocalId, LocalId)]) {
    match p {
        Pat::Bind(id) => *id = to.iter().find(|(from, _)| from == id).expect("renamed").1,
        Pat::Variant(_, ps) | Pat::Or(ps) => ps.iter_mut().for_each(|q| rename(q, to)),
        Pat::Wild | Pat::Int(_) | Pat::Str(_) | Pat::Bool(_) => {}
    }
}
