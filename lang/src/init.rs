//! `init` (L36, H58): the entry that runs it once and gives its value as text, and that text
//! read back into a value.
//!
//! The host runs `init` compiled, in its own instance. `entry` wraps it so the run's value is
//! `Ok(text)`, `text` the `Ok` value written as below, or `init`'s own `Err`. The host reads the
//! text back with `value` and passes it to every run of `main` as a property's case is passed
//! (`prop::encode`, decoded by `prop::data_entry`'s IR).
//!
//! The text: an `Int` in decimal, a `Bool` 0 or 1, a `Str` the hex of its bytes, `Bytes` their
//! hex, a `Float` as `Float.to_str` shows it, each followed by `;`; a `()` nothing; a `List` its
//! length, then each element; a map its length, then each key and value; a struct each field;
//! an enum its variant's index, then each payload. So it holds no `"` or `\`, and `Ok(text)`
//! is shown as written.

use crate::eval::{Key, Value};
use crate::hmap::HashMap;
use crate::ir::*;
use crate::Span;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Makes `m`'s entry, `init`, a function a new entry calls with the same capabilities: the new
/// entry returns `Ok(text)` for `init`'s `Ok(v)`, `text` `v` written as the module's doc says,
/// and `init`'s `Err(e)` as it is.
pub fn entry(m: &mut Module) {
    let init = m.main;
    let f = &m.funcs[init.0 as usize];
    let (span, name) = (f.span, format!("{}#entry", f.name));
    let Ty::Result(value, err) = f.ret.clone() else {
        unreachable!("the checker made `init` return a `Result`")
    };
    let mut locals: Vec<Local> = f.locals[..f.params as usize].to_vec();
    let caps = locals.len() as u32;
    let (v, e) = (LocalId(caps), LocalId(caps + 1));
    locals.push(local(span, "init#v", (*value).clone()));
    locals.push(local(span, "init#e", (*err).clone()));
    let mut enc = Encoders { span, made: Vec::new() };
    let x = |id: LocalId, ty: &Ty| expr(span, ExprKind::Local(id), ty.clone());
    let ret = Ty::Result(Box::new(Ty::Str), err.clone());
    let text = enc.encode(m, &value, x(v, &value));
    let arms = vec![
        Arm {
            pat: Pat::Variant(0, vec![Pat::Bind(v)]),
            body: expr(span, ExprKind::Variant(EnumRef::Result, 0, vec![text]), ret.clone()),
        },
        Arm {
            pat: Pat::Variant(1, vec![Pat::Bind(e)]),
            body: expr(
                span,
                ExprKind::Variant(EnumRef::Result, 1, vec![x(e, &err)]),
                ret.clone(),
            ),
        },
    ];
    let args = (0..caps).map(|i| x(LocalId(i), &locals[i as usize].ty)).collect();
    let call = expr(span, ExprKind::Call(init, args), m.funcs[init.0 as usize].ret.clone());
    let body = Block {
        stmts: vec![],
        tail: Some(Box::new(expr(span, ExprKind::Match(Box::new(call), arms), ret.clone()))),
    };
    m.funcs.push(Func {
        name,
        locals,
        params: caps,
        ret,
        body,
        contract: None,
        span,
    });
    m.main = FuncId(m.funcs.len() as u32 - 1);
}

fn expr(span: Span, kind: ExprKind, ty: Ty) -> Expr {
    Expr { kind, ty, span }
}

fn local(span: Span, name: &str, ty: Ty) -> Local {
    Local {
        name: name.into(),
        ty,
        span,
    }
}

/// One `init#encN(v: T) -> Str` per type `T` met, made once (a recursive type's calls itself).
struct Encoders {
    span: Span,
    made: Vec<(Ty, FuncId)>,
}

impl Encoders {
    fn e(&self, kind: ExprKind, ty: Ty) -> Expr {
        expr(self.span, kind, ty)
    }

    fn str(&self, s: &str) -> Expr {
        self.e(ExprKind::Str(s.into()), Ty::Str)
    }

    fn concat(&self, a: Expr, b: Expr) -> Expr {
        self.e(
            ExprKind::Binary(BinOp::Concat, Box::new(a), Box::new(b), self.span),
            Ty::Str,
        )
    }

    fn builtin(&self, b: Builtin, recv: Expr, args: Vec<Expr>, ty: Ty) -> Expr {
        self.e(ExprKind::Builtin(b, Box::new(recv), args), ty)
    }

    /// `n.to_str() + ";"`
    fn int(&self, n: Expr) -> Expr {
        let s = self.builtin(Builtin::IntToStr, n, vec![], Ty::Str);
        self.concat(s, self.str(";"))
    }

    /// `x` written: `""` for `()`, else a call of its type's encoder.
    fn encode(&mut self, m: &mut Module, ty: &Ty, x: Expr) -> Expr {
        if *ty == Ty::Unit {
            return self.str("");
        }
        let f = match self.made.iter().find(|(t, _)| t == ty) {
            Some((_, f)) => *f,
            None => self.make(m, ty),
        };
        self.e(ExprKind::Call(f, vec![x]), Ty::Str)
    }

    /// Makes the function writing a `ty`.
    fn make(&mut self, m: &mut Module, ty: &Ty) -> FuncId {
        // Made empty first, so a recursive type's encoder can call itself.
        m.funcs.push(Func {
            name: format!("init#enc{}", self.made.len()),
            locals: vec![local(self.span, "v", ty.clone())],
            params: 1,
            ret: Ty::Str,
            body: Block {
                stmts: vec![],
                tail: None,
            },
            contract: None,
            span: self.span,
        });
        let id = FuncId(m.funcs.len() as u32 - 1);
        self.made.push((ty.clone(), id));
        let span = self.span;
        let v = || expr(span, ExprKind::Local(LocalId(0)), ty.clone());
        let mut extra: Vec<Local> = Vec::new();
        let mut stmts = Vec::new();
        let tail = match ty {
            Ty::Int => self.int(v()),
            Ty::Bool => {
                let then = Block {
                    stmts: vec![],
                    tail: Some(Box::new(self.str("1;"))),
                };
                self.e(
                    ExprKind::If(Box::new(v()), then, Some(Box::new(self.str("0;")))),
                    Ty::Str,
                )
            }
            Ty::Float => {
                let s = self.builtin(Builtin::FloatToStr, v(), vec![], Ty::Str);
                self.concat(s, self.str(";"))
            }
            Ty::Str | Ty::Bytes => {
                let bytes = match ty {
                    Ty::Str => self.builtin(Builtin::StrToBytes, v(), vec![], Ty::Bytes),
                    _ => v(),
                };
                let hex = self.builtin(Builtin::BytesToHex, bytes, vec![], Ty::Str);
                self.concat(hex, self.str(";"))
            }
            Ty::Struct(s) => {
                let fields = m.structs[s.0 as usize].fields.clone();
                let mut out = self.str("");
                for (k, (_, t)) in fields.iter().enumerate() {
                    let field = self.e(ExprKind::Field(Box::new(v()), k as u32), t.clone());
                    let part = self.encode(m, t, field);
                    out = self.concat(out, part);
                }
                out
            }
            Ty::Option(_) | Ty::Result(..) | Ty::Enum(_) => {
                let payloads: Vec<Vec<Ty>> = match ty {
                    Ty::Option(t) => vec![vec![], vec![(**t).clone()]],
                    Ty::Result(t, e) => vec![vec![(**t).clone()], vec![(**e).clone()]],
                    Ty::Enum(e) => m.enums[e.0 as usize]
                        .variants
                        .iter()
                        .map(|(_, ts)| ts.clone())
                        .collect(),
                    _ => unreachable!(),
                };
                // `match v { V0(a, b) => "0;" + enc(a) + enc(b), .. }`
                let mut arms = Vec::new();
                for (i, ts) in payloads.iter().enumerate() {
                    let mut binds = Vec::new();
                    let mut out = self.str(&format!("{i};"));
                    for t in ts {
                        let id = LocalId(1 + extra.len() as u32);
                        extra.push(local(self.span, "p", t.clone()));
                        binds.push(Pat::Bind(id));
                        let part = self.encode(m, t, self.e(ExprKind::Local(id), t.clone()));
                        out = self.concat(out, part);
                    }
                    arms.push(Arm {
                        pat: Pat::Variant(i as u32, binds),
                        body: out,
                    });
                }
                self.e(ExprKind::Match(Box::new(v()), arms), Ty::Str)
            }
            Ty::List(t) | Ty::Map(_, t) | Ty::HashMap(_, t) => {
                // `let mut out = n.to_str() + ";"; for x in v { out += enc(x) } out`, a map's
                // keys from `v.keys()`, each followed by `enc(v.get(k))`'s value.
                let (out, x) = (LocalId(1), LocalId(2));
                let (len, each) = match ty {
                    Ty::List(_) => (Builtin::ListLen, (**t).clone()),
                    Ty::Map(k, _) | Ty::HashMap(k, _) => (Builtin::MapLen, (**k).clone()),
                    _ => unreachable!(),
                };
                extra.push(local(self.span, "out", Ty::Str));
                extra.push(local(self.span, "x", each.clone()));
                let n = self.builtin(len, v(), vec![], Ty::Int);
                stmts.push(self.stmt(StmtKind::Let(out, self.int(n))));
                let xv = self.e(ExprKind::Local(x), each.clone());
                let mut parts = vec![self.encode(m, &each, xv.clone())];
                let list = match ty {
                    Ty::List(_) => v(),
                    _ => {
                        let got = self.builtin(Builtin::MapGet, v(), vec![xv], Ty::Option(t.clone()));
                        let y = LocalId(3);
                        extra.push(local(self.span, "y", (**t).clone()));
                        let some = self.encode(m, t, self.e(ExprKind::Local(y), (**t).clone()));
                        let arms = vec![
                            Arm {
                                pat: Pat::Variant(1, vec![Pat::Bind(y)]),
                                body: some,
                            },
                            Arm {
                                pat: Pat::Wild,
                                body: self.str(""),
                            },
                        ];
                        parts.push(self.e(ExprKind::Match(Box::new(got), arms), Ty::Str));
                        self.builtin(Builtin::MapKeys, v(), vec![], Ty::List(Box::new(each.clone())))
                    }
                };
                let place = || Place {
                    root: out,
                    steps: vec![],
                };
                let body = Block {
                    stmts: (parts.into_iter())
                        .map(|p| self.stmt(StmtKind::Assign(place(), Some(BinOp::Concat), p)))
                        .collect(),
                    tail: None,
                };
                stmts.push(self.stmt(StmtKind::ForList(x, list, body)));
                self.e(ExprKind::Local(out), Ty::Str)
            }
            Ty::Unit => self.str(""),
            Ty::Cap(_) | Ty::Fn(..) | Ty::Never => unreachable!("the checker made init's value data"),
        };
        let f = &mut m.funcs[id.0 as usize];
        f.locals.extend(extra);
        f.body = Block {
            stmts,
            tail: Some(Box::new(tail)),
        };
        id
    }

    fn stmt(&self, kind: StmtKind) -> Stmt {
        Stmt { kind, span: self.span }
    }
}

/// The value of type `ty` that `entry`'s `text` writes, or `None` if `text` is not one.
/// `structs` and `enums` are the module's, which `ty` names by id.
/// Read past `MAX_DEPTH` levels or `MAX_BYTES` it stops there, before building more.
pub fn value(structs: &[StructDef], enums: &[EnumDef], ty: &Ty, text: &str) -> Result<Value, Unread> {
    let mut r = Reader {
        structs,
        enums,
        text,
        at: 0,
        depth: 0,
        size: 0,
        over: None,
    };
    match (r.value(ty), r.over) {
        (_, Some(over)) => Err(over),
        (Some(v), None) if r.at == text.len() => Ok(v),
        _ => Err(Unread::Malformed),
    }
}

/// Why `value` gave no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// It nests more than `MAX_DEPTH` levels.
    Deep,
    /// It takes more than `MAX_BYTES` encoded (`prop::encode`): each value at least a slot,
    /// a `Str` or `Bytes` its bytes too.
    Large,
    /// The text is not a value of the type.
    Malformed,
}

/// The most bytes `init`'s value takes encoded (`prop::encode`): a `Kv` value's cap.
pub const MAX_BYTES: usize = 1 << 20;

/// The bytes of a slot in `prop::encode`'s layout.
const SLOT: usize = 10;

/// The most levels a value of `init` nests (each struct, enum, `Option`, `Result`, `List` and
/// map one): the host reads, encodes and drops it recursively, on its own stack; compiled
/// `main`'s decoder (runtime/src/data.rs) keeps the same bound on its open containers.
pub const MAX_DEPTH: usize = 1_000;

/// Whether `v` nests more than `MAX_DEPTH` levels, as `value` counts them; walked with a stack of
/// its own, so any depth is safe to ask about.
pub fn too_deep(v: &Value) -> bool {
    let mut todo = vec![(v, 0)];
    while let Some((v, d)) = todo.pop() {
        let parts: Vec<&Value> = match v {
            Value::List(xs) => xs.iter().collect(),
            Value::Map(m) => m.values().collect(),
            Value::HashMap(m) => m.values().collect(),
            Value::Struct(_, xs) | Value::Enum(_, _, xs) => xs.iter().collect(),
            _ => continue,
        };
        if d + 1 > MAX_DEPTH {
            return true;
        }
        todo.extend(parts.into_iter().map(|p| (p, d + 1)));
    }
    false
}

struct Reader<'a> {
    structs: &'a [StructDef],
    enums: &'a [EnumDef],
    text: &'a str,
    at: usize,
    /// Levels open now, and the fewest bytes the value read so far takes encoded.
    depth: usize,
    size: usize,
    /// Set once past `MAX_DEPTH` or `MAX_BYTES`: the read stops.
    over: Option<Unread>,
}

impl<'a> Reader<'a> {
    fn value(&mut self, ty: &Ty) -> Option<Value> {
        self.grow(SLOT)?;
        let scalar = matches!(ty, Ty::Int | Ty::Bool | Ty::Unit | Ty::Float | Ty::Str | Ty::Bytes);
        if scalar {
            return self.level(ty);
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.over = Some(Unread::Deep);
            return None;
        }
        let v = self.level(ty);
        self.depth -= 1;
        v
    }

    /// Counts `n` more bytes of the encoding; `None` past `MAX_BYTES`.
    fn grow(&mut self, n: usize) -> Option<()> {
        self.size = self.size.saturating_add(n);
        if self.size > MAX_BYTES {
            self.over = Some(Unread::Large);
            return None;
        }
        Some(())
    }

    /// The text up to the next `;`, which is skipped.
    fn part(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..)?;
        let end = rest.find(';')?;
        self.at += end + 1;
        Some(&rest[..end])
    }

    fn int(&mut self) -> Option<i64> {
        self.part()?.parse().ok()
    }

    fn len(&mut self) -> Option<usize> {
        usize::try_from(self.int()?).ok()
    }

    /// Bytes as hex, counted before they are decoded.
    fn hex(&mut self) -> Option<Vec<u8>> {
        let hex = self.part()?;
        self.grow(hex.len() / 2)?;
        crate::digest::from_hex(hex.as_bytes())
    }

    /// A length of `n` parts of `each` slots: counted before any is read.
    fn count(&mut self, each: usize) -> Option<usize> {
        let n = self.len()?;
        let need = n.saturating_mul(each * SLOT);
        if need > MAX_BYTES - self.size.min(MAX_BYTES) {
            self.over = Some(Unread::Large);
            return None;
        }
        Some(n)
    }

    fn values(&mut self, tys: &[Ty]) -> Option<Vec<Value>> {
        tys.iter().map(|t| self.value(t)).collect()
    }

    /// The value of type `ty` at the reader's place, one level.
    fn level(&mut self, ty: &Ty) -> Option<Value> {
        Some(match ty {
            Ty::Int => Value::Int(self.int()?),
            Ty::Bool => match self.part()? {
                "0" => Value::Bool(false),
                "1" => Value::Bool(true),
                _ => return None,
            },
            Ty::Unit => Value::Unit,
            Ty::Float => Value::Float(self.part()?.parse().ok()?),
            Ty::Str => Value::Str(String::from_utf8(self.hex()?).ok()?.into()),
            Ty::Bytes => Value::Bytes(Rc::new(self.hex()?)),
            Ty::Struct(s) => {
                let tys: Vec<Ty> = self.structs[s.0 as usize]
                    .fields
                    .iter()
                    .map(|(_, t)| t.clone())
                    .collect();
                Value::Struct(*s, self.values(&tys)?)
            }
            Ty::Option(t) => match self.int()? {
                0 => Value::Enum(EnumRef::Option, 0, vec![]),
                1 => Value::Enum(EnumRef::Option, 1, vec![self.value(t)?]),
                _ => return None,
            },
            Ty::Result(t, e) => match self.int()? {
                0 => Value::Enum(EnumRef::Result, 0, vec![self.value(t)?]),
                1 => Value::Enum(EnumRef::Result, 1, vec![self.value(e)?]),
                _ => return None,
            },
            Ty::Enum(e) => {
                let i = usize::try_from(self.int()?).ok()?;
                let tys = &self.enums[e.0 as usize].variants.get(i)?.1;
                Value::Enum(EnumRef::User(*e), i, self.values(tys)?)
            }
            Ty::List(t) => {
                let n = self.count(1)?;
                let xs = (0..n).map(|_| self.value(t)).collect::<Option<Vec<_>>>()?;
                Value::List(Rc::new(xs))
            }
            Ty::Map(k, t) | Ty::HashMap(k, t) => {
                let n = self.count(2)?;
                let (mut sorted, mut hashed) = (BTreeMap::new(), HashMap::new());
                for _ in 0..n {
                    let key = match self.value(k)? {
                        Value::Int(n) => Key::Int(n),
                        Value::Str(s) => Key::Str(s.to_string()),
                        _ => return None,
                    };
                    let v = self.value(t)?;
                    match ty {
                        Ty::Map(..) => _ = sorted.insert(key, v),
                        _ => _ = hashed.insert(key, v),
                    }
                }
                match ty {
                    Ty::Map(..) => Value::Map(Rc::new(sorted)),
                    _ => Value::HashMap(Rc::new(hashed)),
                }
            }
            Ty::Cap(_) | Ty::Fn(..) | Ty::Never => return None,
        })
    }
}
