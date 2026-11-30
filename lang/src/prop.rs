//! Property tests (T2): a `#[test]` with data parameters runs on generated inputs. This module
//! generates them, shrinks a failing case, shows a value as a literal and builds the entry that
//! runs one case. Deterministic: a seed gives the same values everywhere, from its own generator.

use crate::eval::{Key, Value};
use crate::hmap::HashMap;
use crate::ir::*;
use crate::Span;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The longest generated `Str`, `Bytes`, `List` or map, reached as the case index grows.
pub const MAX_SIZE: usize = 32;

/// Container nesting from which a recursive enum variant is no longer chosen. Each level of
/// nesting also divides a container's length by 4, so at this depth containers are empty.
const MAX_DEPTH: usize = 4;

/// SplitMix64: small, fast and the same on every platform.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    /// The generator of case `i` of a run seeded `seed`: each case has its own stream, so a
    /// case's input does not depend on how many cases run.
    pub fn for_case(seed: u64, i: u64) -> Rng {
        let mut r = Rng(seed ^ i.wrapping_mul(0xA076_1D64_78BD_642F));
        r.next_u64();
        r
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n`, `n > 0`.
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// A number in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as i64
    }
}

/// The seed of a property's default `Rng` grant in case `i` of a run seeded `seed`: a stream
/// per case, apart from the one its inputs are drawn from.
pub fn rng_seed(seed: u64, i: u64) -> u64 {
    Rng::for_case(seed ^ 0x5EED_5EED_5EED_5EED, i).next_u64()
}

/// The size of case `i`: it bounds lengths, and grows with the case index up to `MAX_SIZE`.
pub fn size_of_case(i: usize) -> usize {
    i.min(MAX_SIZE)
}

/// A value of `ty` for a case of size `size`: `Int` mixes small values, the boundaries (0, ±1,
/// `i64::MIN`, `i64::MAX`) and wide ones; `Float` finite values and 0.0, -0.0, NaN, ±inf; `Str`
/// printable ASCII with some multi-byte characters and a few control characters; `Bytes` any
/// byte; enum variants uniformly.
pub fn generate(m: &Module, ty: &Ty, rng: &mut Rng, size: usize) -> Value {
    gen(m, ty, rng, size, 0)
}

const INT_BOUNDS: [i64; 5] = [0, 1, -1, i64::MIN, i64::MAX];
const FLOAT_SPECIALS: [f64; 5] = [0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
const MULTI_BYTE: [char; 8] = ['é', 'ß', 'λ', 'ж', '中', '日', '😀', '🦀'];
const CONTROL: [char; 4] = ['\n', '\r', '\t', '\0'];

fn gen(m: &Module, ty: &Ty, r: &mut Rng, size: usize, depth: usize) -> Value {
    // A length at this depth: up to `size` at the top, a quarter of that one level down.
    let cap = size >> (2 * depth).min(63);
    match ty {
        Ty::Int => Value::Int(match r.below(10) {
            0..=3 => r.range(-10, 10),
            4 | 5 => INT_BOUNDS[r.below(INT_BOUNDS.len())],
            6 | 7 => r.range(-1_000_000, 1_000_000),
            _ => r.next_u64() as i64,
        }),
        Ty::Float => Value::Float(match r.below(10) {
            0 | 1 => FLOAT_SPECIALS[r.below(FLOAT_SPECIALS.len())],
            2..=4 => r.range(-10, 10) as f64,
            5..=7 => (r.next_u64() as f64 / u64::MAX as f64 - 0.5) * 2000.0,
            _ => loop {
                let x = f64::from_bits(r.next_u64());
                if x.is_finite() {
                    break x;
                }
            },
        }),
        Ty::Bool => Value::Bool(r.below(2) == 1),
        Ty::Unit => Value::Unit,
        Ty::Str => {
            let n = r.below(cap + 1);
            let char = |r: &mut Rng| match r.below(40) {
                0..=3 => MULTI_BYTE[r.below(MULTI_BYTE.len())],
                4 => CONTROL[r.below(CONTROL.len())],
                _ => char::from(r.range(0x20, 0x7e) as u8),
            };
            Value::Str((0..n).map(|_| char(r)).collect::<String>().into())
        }
        Ty::Bytes => {
            let n = r.below(cap + 1);
            Value::Bytes(Rc::new((0..n).map(|_| r.next_u64() as u8).collect()))
        }
        Ty::List(t) => {
            let n = r.below(cap + 1);
            Value::List(Rc::new((0..n).map(|_| gen(m, t, r, size, depth + 1)).collect()))
        }
        Ty::Map(k, v) => {
            let n = r.below(cap + 1);
            let mut map = BTreeMap::new();
            for _ in 0..n {
                let key = key(gen(m, k, r, size, depth + 1));
                map.insert(key, gen(m, v, r, size, depth + 1));
            }
            Value::Map(Rc::new(map))
        }
        Ty::HashMap(k, v) => {
            let n = r.below(cap + 1);
            let mut map = HashMap::new();
            for _ in 0..n {
                let key = key(gen(m, k, r, size, depth + 1));
                map.insert(key, gen(m, v, r, size, depth + 1));
            }
            Value::HashMap(Rc::new(map))
        }
        Ty::Option(t) => match r.below(2) {
            0 => Value::Enum(EnumRef::Option, 0, vec![]),
            _ => Value::Enum(EnumRef::Option, 1, vec![gen(m, t, r, size, depth)]),
        },
        Ty::Result(t, e) => match r.below(2) {
            0 => Value::Enum(EnumRef::Result, 0, vec![gen(m, t, r, size, depth)]),
            _ => Value::Enum(EnumRef::Result, 1, vec![gen(m, e, r, size, depth)]),
        },
        Ty::Struct(s) => {
            let fields = &m.structs[s.0 as usize].fields;
            Value::Struct(*s, fields.iter().map(|(_, t)| gen(m, t, r, size, depth)).collect())
        }
        Ty::Enum(e) => {
            let variants = &m.enums[e.0 as usize].variants;
            let mut choices: Vec<usize> = (0..variants.len()).collect();
            if depth >= MAX_DEPTH {
                let base: Vec<usize> = (choices.iter().copied())
                    .filter(|&i| !variants[i].1.iter().any(|t| mentions(m, t, *e, &mut vec![])))
                    .collect();
                if !base.is_empty() {
                    choices = base;
                }
            }
            let i = choices[r.below(choices.len())];
            let payload = variants[i].1.iter().map(|t| gen(m, t, r, size, depth)).collect();
            Value::Enum(EnumRef::User(*e), i, payload)
        }
        Ty::Cap(_) | Ty::Fn(..) | Ty::Never => unreachable!("checked: a test parameter is generable"),
    }
}

/// A map key from a generated `Int` or `Str`.
fn key(v: Value) -> Key {
    match v {
        Value::Int(n) => Key::Int(n),
        Value::Str(s) => Key::Str(s.to_string()),
        _ => unreachable!("checked key"),
    }
}

/// Whether `ty` holds enum `e`, through any struct, enum or container; `seen` are the structs
/// and enums already looked into.
fn mentions(m: &Module, ty: &Ty, e: EnumId, seen: &mut Vec<Ty>) -> bool {
    match ty {
        Ty::Enum(x) if *x == e => true,
        Ty::Option(t) | Ty::List(t) => mentions(m, t, e, seen),
        Ty::Result(a, b) | Ty::Map(a, b) | Ty::HashMap(a, b) => mentions(m, a, e, seen) || mentions(m, b, e, seen),
        Ty::Struct(_) | Ty::Enum(_) if seen.contains(ty) => false,
        Ty::Struct(s) => {
            seen.push(ty.clone());
            let fields = &m.structs[s.0 as usize].fields;
            fields.iter().any(|(_, t)| mentions(m, t, e, seen))
        }
        Ty::Enum(x) => {
            seen.push(ty.clone());
            let variants = &m.enums[x.0 as usize].variants;
            variants.iter().flat_map(|(_, ts)| ts).any(|t| mentions(m, t, e, seen))
        }
        _ => false,
    }
}

/// The values one step smaller than `v` of type `ty`, smallest first: `Int` toward 0, `Float`
/// toward 0.0, `Str`, `Bytes`, `List` and maps by dropping elements then shrinking each,
/// structs field by field, enums toward the first variant, then by their payload.
pub fn shrink(m: &Module, ty: &Ty, v: &Value) -> Vec<Value> {
    candidates(m, ty, v.clone()).collect()
}

/// A lazy sequence of smaller values.
type Smaller<'a, T> = Box<dyn Iterator<Item = T> + 'a>;

/// `shrink`, made one candidate at a time: shrinking takes only as many as it runs, so its
/// host work is bounded by its runs times the value's size, not the size squared.
fn candidates<'a>(m: &'a Module, ty: &'a Ty, v: Value) -> Smaller<'a, Value> {
    match (ty, v) {
        (_, Value::Int(n)) => Box::new(shrink_int(n).into_iter().map(Value::Int)),
        (_, Value::Float(x)) => Box::new(shrink_float(x).into_iter().map(Value::Float)),
        (_, Value::Bool(true)) => Box::new(std::iter::once(Value::Bool(false))),
        (_, Value::Str(s)) => {
            let chars: Rc<Vec<char>> = Rc::new(s.chars().collect());
            let each = seq(chars, |c: &char| -> Smaller<'a, char> {
                Box::new((*c != 'a').then_some('a').into_iter())
            });
            Box::new(each.map(|cs| Value::Str(cs.into_iter().collect::<String>().into())))
        }
        (_, Value::Bytes(b)) => {
            let each = seq(b, |b: &u8| -> Smaller<'a, u8> {
                Box::new((*b != 0).then_some(0).into_iter())
            });
            Box::new(each.map(|b| Value::Bytes(Rc::new(b))))
        }
        (Ty::List(t), Value::List(xs)) => {
            let each = seq(xs, move |x: &Value| candidates(m, t, x.clone()));
            Box::new(each.map(|xs| Value::List(Rc::new(xs))))
        }
        (Ty::Map(_, t) | Ty::HashMap(_, t), v @ (Value::Map(_) | Value::HashMap(_))) => {
            let (entries, hashed): (Vec<(Key, Value)>, bool) = match &v {
                Value::Map(map) => (map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(), false),
                Value::HashMap(map) => (map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(), true),
                _ => unreachable!(),
            };
            let smaller = move |(k, v): &(Key, Value)| -> Smaller<'a, (Key, Value)> {
                let k = k.clone();
                Box::new(candidates(m, t, v.clone()).map(move |v| (k.clone(), v)))
            };
            let map = move |es: Vec<(Key, Value)>| match hashed {
                false => Value::Map(Rc::new(es.into_iter().collect())),
                true => {
                    let mut map = HashMap::new();
                    for (k, v) in es {
                        map.insert(k, v);
                    }
                    Value::HashMap(Rc::new(map))
                }
            };
            Box::new(seq(Rc::new(entries), smaller).map(map))
        }
        (Ty::Struct(s), Value::Struct(_, vs)) => {
            let tys: Vec<&'a Ty> = m.structs[s.0 as usize].fields.iter().map(|f| &f.1).collect();
            let s = *s;
            Box::new(parts(m, tys, vs).map(move |vs| Value::Struct(s, vs)))
        }
        (_, Value::Enum(en, i, vs)) => {
            let variants = Rc::new(variants(m, ty));
            let firsts = {
                let variants = variants.clone();
                (0..i).map(move |j| Value::Enum(en, j, variants[j].iter().map(|t| minimal(m, t)).collect()))
            };
            let payload = parts(m, variants[i].clone(), vs).map(move |vs| Value::Enum(en, i, vs));
            Box::new(firsts.chain(payload))
        }
        _ => Box::new(std::iter::empty()),
    }
}

/// The payload types of each variant of the enum `ty`, `Option` and `Result` included.
fn variants<'a>(m: &'a Module, ty: &'a Ty) -> Vec<Vec<&'a Ty>> {
    match ty {
        Ty::Option(t) => vec![vec![], vec![&**t]],
        Ty::Result(t, e) => vec![vec![&**t], vec![&**e]],
        Ty::Enum(e) => m.enums[e.0 as usize]
            .variants
            .iter()
            .map(|v| v.1.iter().collect())
            .collect(),
        _ => unreachable!("an enum value has an enum type"),
    }
}

/// `vs` with one part, of type `tys[i]`, one step smaller: each part in order.
fn parts<'a>(m: &'a Module, tys: Vec<&'a Ty>, vs: Vec<Value>) -> Smaller<'a, Vec<Value>> {
    let vs = Rc::new(vs);
    Box::new((0..vs.len()).flat_map(move |i| {
        let vs = vs.clone();
        candidates(m, tys[i], vs[i].clone()).map(move |c| {
            let mut next = vs.to_vec();
            next[i] = c;
            next
        })
    }))
}

/// `xs` shorter (empty, either half, then each element dropped), then with one element one
/// step smaller.
fn seq<'a, T: Clone + 'a>(xs: Rc<Vec<T>>, smaller: impl Fn(&T) -> Smaller<'a, T> + 'a) -> Smaller<'a, Vec<T>> {
    let n = xs.len();
    if n == 0 {
        return Box::new(std::iter::empty());
    }
    let halves = {
        let xs = xs.clone();
        (0..if n >= 4 { 2 } else { 0 }).map(move |h| match h {
            0 => xs[n / 2..].to_vec(),
            _ => xs[..n / 2].to_vec(),
        })
    };
    let drops = {
        let xs = xs.clone();
        (0..if n >= 2 { n } else { 0 }).map(move |i| {
            let mut ys = xs.to_vec();
            ys.remove(i);
            ys
        })
    };
    let each = (0..n).flat_map(move |i| {
        let xs = xs.clone();
        smaller(&xs[i]).map(move |c| {
            let mut ys = xs.to_vec();
            ys[i] = c;
            ys
        })
    });
    Box::new(std::iter::once(Vec::new()).chain(halves).chain(drops).chain(each))
}

/// 0, then `n` minus each of `n / 2`, `n / 4`, ... 1: halfway to 0, then ever closer to `n`.
/// A negative `n` tries `-n` after 0. Never `n` itself.
fn shrink_int(n: i64) -> Vec<i64> {
    let mut out = vec![0];
    if n < 0 && n != i64::MIN {
        out.push(-n);
    }
    let mut d = n / 2;
    while d != 0 {
        out.push(n - d);
        d /= 2;
    }
    out.dedup();
    out.retain(|&c| c != n);
    out
}

/// 0.0, then (for a finite value) its integer part and its half.
fn shrink_float(x: f64) -> Vec<f64> {
    let mut out = vec![0.0];
    if x.is_finite() {
        out.extend([x.trunc(), x / 2.0]);
    }
    out.retain(|y| y.to_bits() != x.to_bits());
    out.dedup_by(|a, b| a.to_bits() == b.to_bits());
    out
}

/// The smallest value of `ty`: 0, empty, `false`, `None`, the first variant.
fn minimal(m: &Module, ty: &Ty) -> Value {
    match ty {
        Ty::Int => Value::Int(0),
        Ty::Float => Value::Float(0.0),
        Ty::Bool => Value::Bool(false),
        Ty::Str => Value::Str("".into()),
        Ty::Bytes => Value::Bytes(Rc::default()),
        Ty::List(_) => Value::List(Rc::default()),
        Ty::Map(..) => Value::Map(Rc::default()),
        Ty::HashMap(..) => Value::HashMap(Rc::default()),
        Ty::Option(_) => Value::Enum(EnumRef::Option, 0, vec![]),
        Ty::Result(t, _) => Value::Enum(EnumRef::Result, 0, vec![minimal(m, t)]),
        Ty::Struct(s) => {
            let fields = &m.structs[s.0 as usize].fields;
            Value::Struct(*s, fields.iter().map(|(_, t)| minimal(m, t)).collect())
        }
        // Recursion goes through a container, which is empty here, so this ends.
        Ty::Enum(e) => {
            let payload = &m.enums[e.0 as usize].variants[0].1;
            Value::Enum(EnumRef::User(*e), 0, payload.iter().map(|t| minimal(m, t)).collect())
        }
        _ => Value::Unit,
    }
}

/// Shrinks `case` (one value per type in `tys`), on which `fails` is true, until no one-step
/// smaller case fails: each parameter in turn, taking the first smaller value that still fails
/// and starting over from it. Calls `fails` at most `max` times. Returns the case and the calls.
pub fn minimize(
    m: &Module,
    tys: &[Ty],
    mut case: Vec<Value>,
    max: usize,
    mut fails: impl FnMut(&[Value]) -> bool,
) -> (Vec<Value>, usize) {
    let mut runs = 0;
    'smaller: loop {
        for i in 0..case.len() {
            for c in candidates(m, &tys[i], case[i].clone()) {
                if runs == max {
                    break 'smaller;
                }
                let mut next = case.clone();
                next[i] = c;
                runs += 1;
                if fails(&next) {
                    case = next;
                    continue 'smaller;
                }
            }
        }
        break;
    }
    (case, runs)
}

/// `v` as a kio literal, with the names declared in `m`: `Order { id: "a", total: 3 }`,
/// `Some(1)`, `[1, 2]`, `"hi".to_bytes()`, `0.0 / 0.0` for NaN. A map, which has no literal,
/// shows as `kio run` prints it: `{1: "a"}`.
pub fn debug_literal(m: &Module, v: &Value) -> String {
    let list = |vs: &[Value]| vs.iter().map(|v| debug_literal(m, v)).collect::<Vec<_>>().join(", ");
    let entries = |es: Vec<(&Key, &Value)>| {
        let es: Vec<String> = (es.into_iter())
            .map(|(k, v)| format!("{}: {}", debug_literal(m, &k.to_value()), debug_literal(m, v)))
            .collect();
        format!("{{{}}}", es.join(", "))
    };
    match v {
        Value::Int(i64::MIN) => "-9223372036854775807 - 1".to_string(),
        Value::Int(n) => n.to_string(),
        Value::Float(x) => float_literal(*x),
        Value::Bool(b) => b.to_string(),
        Value::Str(s) => str_literal(s),
        Value::Bytes(b) => match std::str::from_utf8(b) {
            Ok(s) if !s.chars().any(|c| c.is_control()) => format!("{}.to_bytes()", str_literal(s)),
            _ => format!("\"{}\".from_hex().unwrap_or(\"\".to_bytes())", crate::digest::to_hex(b)),
        },
        Value::Unit => "()".to_string(),
        Value::List(vs) => format!("[{}]", list(vs)),
        Value::Map(map) => entries(map.iter().collect()),
        Value::HashMap(map) => entries(map.iter().collect()),
        Value::Struct(s, vs) => {
            let s = &m.structs[s.0 as usize];
            let fields: Vec<_> = (s.fields.iter().zip(vs))
                .map(|((f, _), v)| format!("{f}: {}", debug_literal(m, v)))
                .collect();
            match fields.is_empty() {
                true => format!("{} {{}}", s.name),
                false => format!("{} {{ {} }}", s.name, fields.join(", ")),
            }
        }
        Value::Enum(en, i, vs) => {
            let variant = match en {
                EnumRef::User(e) => {
                    let e = &m.enums[e.0 as usize];
                    format!("{}::{}", e.name, e.variants[*i].0)
                }
                EnumRef::Option => ["None", "Some"][*i].to_string(),
                EnumRef::Result => ["Ok", "Err"][*i].to_string(),
            };
            match vs.is_empty() {
                true => variant,
                false => format!("{variant}({})", list(vs)),
            }
        }
        _ => crate::eval::debug(m, v),
    }
}

/// A `Float` as a literal kio reads: `1.0`, `-0.0`, `1.0e300`; NaN and ±inf as divisions.
fn float_literal(x: f64) -> String {
    if x.is_nan() {
        return "0.0 / 0.0".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "1.0 / 0.0" } else { "-1.0 / 0.0" }.to_string();
    }
    let s = format!("{x:?}");
    match s.find('e') {
        Some(e) if !s[..e].contains('.') => format!("{}.0{}", &s[..e], &s[e..]),
        _ => s,
    }
}

/// `s` quoted with kio's escapes.
fn str_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Name and type of each data parameter of `m`'s entry, a test: a property's inputs.
pub fn inputs(m: &Module) -> Vec<(String, Ty)> {
    let f = &m.funcs[m.main.0 as usize];
    (f.locals[..f.params as usize].iter())
        .filter(|l| !matches!(l.ty, Ty::Cap(_)))
        .map(|l| (l.name.clone(), l.ty.clone()))
        .collect()
}

/// Makes `m`'s entry, a test with data parameters, a function that a new entry calls with
/// `args` (one per data parameter, in order) and its own capability parameters, which the new
/// entry takes by the same names: a case runs as any `main` does, interpreted or compiled.
pub fn case_entry(m: &mut Module, args: &[Value]) {
    let test = m.main;
    let f = &m.funcs[test.0 as usize];
    let span = f.span;
    let params = &f.locals[..f.params as usize];
    let mut locals: Vec<Local> = params.iter().filter(|l| matches!(l.ty, Ty::Cap(_))).cloned().collect();
    let caps = locals.len() as u32;
    let mut b = Build {
        locals: &mut locals,
        stmts: Vec::new(),
        span,
    };
    let (mut cap, mut arg) = (0, args.iter());
    let mut call = Vec::new();
    for p in params {
        call.push(match p.ty {
            Ty::Cap(_) => {
                cap += 1;
                Expr {
                    kind: ExprKind::Local(LocalId(cap - 1)),
                    ty: p.ty.clone(),
                    span,
                }
            }
            _ => b.literal(m, arg.next().expect("one value per data parameter"), &p.ty),
        });
    }
    let ret = f.ret.clone();
    let body = Block {
        stmts: b.stmts,
        tail: Some(Box::new(Expr {
            kind: ExprKind::Call(test, call),
            ty: ret.clone(),
            span,
        })),
    };
    let name = format!("{}::case", f.name);
    m.funcs.push(Func {
        name,
        locals,
        params: caps,
        ret,
        body,
        span,
    });
    m.main = FuncId(m.funcs.len() as u32 - 1);
}

/// The name of the `Value` parameter through which `data_entry`'s entry reads its case.
/// Not an identifier, so no program's parameter has it.
pub const CASE_INPUT: &str = "case#in";

/// Like `case_entry`, but compiled once for every case (LIB14): the new entry takes one more
/// parameter, `CASE_INPUT: Value`, whose text is a case `encode`d, and decodes the values from
/// it in IR before calling the test. `encode` and the decoders agree on this layout, every
/// integer `W` bytes of 7 bits each, low first. A value's slot holds an `Int` itself, a `Bool`
/// as 0 or 1, a `Unit` as 0, and any other value's offset, where it is:
/// - `Str` a length, then its text; `Bytes` the same of its hex; `Float` of its shortest
///   round-trip text (`NaN`, `-0.0`, `inf` included);
/// - `List` a length, then each element's slot; a map a length, then each key's and value's;
/// - a struct each field's slot; an enum its variant, then each payload's slot;
/// - the whole: each data parameter's slot first, in order.
///
/// So the text is ASCII but for the `Str`s' own, and a `Str` is a slice of it.
pub fn data_entry(m: &mut Module) {
    let test = m.main;
    let value = m
        .caps
        .iter()
        .position(|c| c.name == "Value")
        .expect("Value is a capability");
    let get = m.caps[value]
        .methods
        .iter()
        .position(|x| x.0 == "get")
        .expect("Value has get");
    let f = &m.funcs[test.0 as usize];
    let (span, ret, name) = (f.span, f.ret.clone(), format!("{}::case", f.name));
    let params: Vec<Local> = f.locals[..f.params as usize].to_vec();
    let mut locals: Vec<Local> = params.iter().filter(|l| matches!(l.ty, Ty::Cap(_))).cloned().collect();
    let caps = locals.len() as u32;
    let local = |name: &str, ty| Local {
        name: name.into(),
        ty,
        span,
    };
    let (input, text, buf) = (LocalId(caps), LocalId(caps + 1), LocalId(caps + 2));
    locals.push(local(CASE_INPUT, Ty::Cap(CapId(value as u32))));
    locals.push(local("case#text", Ty::Str));
    locals.push(local("case#buf", Ty::Bytes));
    let mut d = Decoders {
        span,
        rd: None,
        made: Vec::new(),
    };
    // `let text = input.get(); let buf = text.to_bytes();`
    let get = d.e(ExprKind::CapCall(input, get as u32, vec![]), Ty::Str);
    let bytes = d.builtin(Builtin::StrToBytes, d.local(text, Ty::Str), vec![], Ty::Bytes);
    let stmts = vec![d.stmt(StmtKind::Let(text, get)), d.stmt(StmtKind::Let(buf, bytes))];
    let args = |d: &Decoders, at| vec![d.local(text, Ty::Str), d.local(buf, Ty::Bytes), at];
    let (mut cap, mut data) = (0, 0);
    let mut call = Vec::new();
    for p in &params {
        call.push(match p.ty {
            Ty::Cap(_) => {
                cap += 1;
                d.local(LocalId(cap - 1), p.ty.clone())
            }
            _ => {
                let slot = d.read(m, d.local(buf, Ty::Bytes), d.int(W * data));
                data += 1;
                d.value(m, &p.ty, args(&d, slot))
            }
        });
    }
    let body = Block {
        stmts,
        tail: Some(Box::new(d.e(ExprKind::Call(test, call), ret.clone()))),
    };
    m.funcs.push(Func {
        name,
        locals,
        params: caps + 1,
        ret,
        body,
        span,
    });
    m.main = FuncId(m.funcs.len() as u32 - 1);
}

/// The bytes of an integer in `data_entry`'s layout: 7 bits each, 70 in all.
const W: i64 = 10;

/// `values`, one per data parameter, in `data_entry`'s layout (a `Value`'s text).
pub fn encode(values: &[Value]) -> String {
    let w = W as usize;
    let mut buf = vec![0; w * values.len()];
    for (i, v) in values.iter().enumerate() {
        let slot = put(&mut buf, v);
        buf[w * i..w * i + w].copy_from_slice(&int(slot));
    }
    String::from_utf8(buf).expect("ASCII and whole `Str`s")
}

/// `n` in `W` bytes of 7 bits, low first.
fn int(n: i64) -> [u8; W as usize] {
    std::array::from_fn(|k| ((n as u64) >> (7 * k)) as u8 & 0x7f)
}

/// `v`'s slot, its parts and itself written to `buf` first unless it is an `Int`, `Bool` or `()`.
fn put(buf: &mut Vec<u8>, v: &Value) -> i64 {
    // A node: `head`, then its parts' slots; where it starts.
    fn node(buf: &mut Vec<u8>, head: Option<i64>, parts: Vec<i64>) -> i64 {
        let at = buf.len() as i64;
        head.into_iter()
            .chain(parts)
            .for_each(|n| buf.extend_from_slice(&int(n)));
        at
    }
    fn bytes(buf: &mut Vec<u8>, b: &[u8]) -> i64 {
        let at = node(buf, Some(b.len() as i64), vec![]);
        buf.extend_from_slice(b);
        at
    }
    fn all(buf: &mut Vec<u8>, vs: &[Value]) -> Vec<i64> {
        vs.iter().map(|v| put(buf, v)).collect()
    }
    fn pairs(buf: &mut Vec<u8>, kvs: Vec<(Value, Value)>) -> i64 {
        let parts = kvs.iter().flat_map(|(k, v)| [put(buf, k), put(buf, v)]).collect();
        node(buf, Some(kvs.len() as i64), parts)
    }
    match v {
        Value::Int(n) => *n,
        Value::Bool(b) => i64::from(*b),
        Value::Unit => 0,
        Value::Float(x) => bytes(buf, format!("{x:?}").as_bytes()),
        Value::Str(s) => bytes(buf, s.as_bytes()),
        Value::Bytes(b) => bytes(buf, crate::digest::to_hex(b).as_bytes()),
        Value::List(vs) => {
            let parts = all(buf, vs);
            node(buf, Some(vs.len() as i64), parts)
        }
        // In `case_entry`'s order, so a `HashMap` is built in the same insertion order.
        Value::Map(map) => pairs(buf, map.iter().map(|(k, v)| (k.to_value(), v.clone())).collect()),
        Value::HashMap(map) => pairs(buf, map.iter().map(|(k, v)| (k.to_value(), v.clone())).collect()),
        Value::Struct(_, vs) => {
            let parts = all(buf, vs);
            node(buf, None, parts)
        }
        Value::Enum(_, i, vs) => {
            let parts = all(buf, vs);
            node(buf, Some(*i as i64), parts)
        }
        Value::Cap(_) | Value::Fn(_) | Value::Closure(..) => unreachable!("a case holds data only"),
    }
}

/// The functions `data_entry` adds: `case#rd(buf, at)`, the integer at `at`, and one
/// `case#decN(text, buf, at) -> T` per type `T` met, made once (a recursive type's calls
/// itself); `buf` is `text.to_bytes()`.
struct Decoders {
    span: Span,
    rd: Option<FuncId>,
    made: Vec<(Ty, FuncId)>,
}

impl Decoders {
    fn e(&self, kind: ExprKind, ty: Ty) -> Expr {
        Expr {
            kind,
            ty,
            span: self.span,
        }
    }

    fn local(&self, id: LocalId, ty: Ty) -> Expr {
        self.e(ExprKind::Local(id), ty)
    }

    fn int(&self, n: i64) -> Expr {
        self.e(ExprKind::Int(n), Ty::Int)
    }

    fn bin(&self, op: BinOp, a: Expr, b: Expr, ty: Ty) -> Expr {
        self.e(ExprKind::Binary(op, Box::new(a), Box::new(b)), ty)
    }

    fn add(&self, a: Expr, b: Expr) -> Expr {
        self.bin(BinOp::Add, a, b, Ty::Int)
    }

    fn builtin(&self, b: Builtin, recv: Expr, args: Vec<Expr>, ty: Ty) -> Expr {
        self.e(ExprKind::Builtin(b, Box::new(recv), args), ty)
    }

    fn stmt(&self, kind: StmtKind) -> Stmt {
        Stmt { kind, span: self.span }
    }

    fn new_local(&self, name: &str, ty: Ty) -> Local {
        Local {
            name: name.into(),
            ty,
            span: self.span,
        }
    }

    /// `case#rd(buf, at)`.
    fn read(&mut self, m: &mut Module, buf: Expr, at: Expr) -> Expr {
        let rd = self.rd_fn(m);
        self.e(ExprKind::Call(rd, vec![buf, at]), Ty::Int)
    }

    /// `fn case#rd(buf: Bytes, at: Int) -> Int { buf[at] | buf[at + 1].shl(7) | .. | buf[at + 9].shl(63) }`
    fn rd_fn(&mut self, m: &mut Module) -> FuncId {
        if let Some(f) = self.rd {
            return f;
        }
        let (buf, at) = (LocalId(0), LocalId(1));
        let mut sum: Option<Expr> = None;
        for k in 0..W {
            let i = self.add(self.local(at, Ty::Int), self.int(k));
            let byte = self.e(
                ExprKind::Index(Box::new(self.local(buf, Ty::Bytes)), Box::new(i)),
                Ty::Int,
            );
            let part = match k {
                0 => byte,
                _ => self.builtin(Builtin::IntShl, byte, vec![self.int(7 * k)], Ty::Int),
            };
            sum = Some(match sum {
                None => part,
                Some(s) => self.builtin(Builtin::IntBitOr, s, vec![part], Ty::Int),
            });
        }
        let params = vec![self.new_local("buf", Ty::Bytes), self.new_local("at", Ty::Int)];
        let id = self.func(m, "case#rd", Ty::Int, params);
        m.funcs[id.0 as usize].body.tail = sum.map(Box::new);
        self.rd = Some(id);
        id
    }

    /// A new function `name(params) -> ret` with an empty body.
    fn func(&self, m: &mut Module, name: &str, ret: Ty, params: Vec<Local>) -> FuncId {
        m.funcs.push(Func {
            name: name.into(),
            params: params.len() as u32,
            locals: params,
            ret,
            body: Block {
                stmts: vec![],
                tail: None,
            },
            span: self.span,
        });
        FuncId(m.funcs.len() as u32 - 1)
    }

    /// The value of type `ty` whose slot holds `args[2]`: the slot itself for an `Int`, `Bool`
    /// or `()`, else `case#decN(text, buf, at)`, `args` those three.
    fn value(&mut self, m: &mut Module, ty: &Ty, mut args: Vec<Expr>) -> Expr {
        match ty {
            Ty::Int => args.pop().expect("three"),
            Ty::Bool => self.bin(BinOp::Eq, args.pop().expect("three"), self.int(1), Ty::Bool),
            Ty::Unit => self.e(ExprKind::Unit, Ty::Unit),
            _ => self.decode(m, ty, args),
        }
    }

    /// `case#decN(text, buf, at)`, `args` those three: the value of type `ty` at offset `at`.
    fn decode(&mut self, m: &mut Module, ty: &Ty, args: Vec<Expr>) -> Expr {
        let f = match self.made.iter().find(|(t, _)| t == ty) {
            Some((_, f)) => *f,
            None => self.dec_fn(m, ty),
        };
        self.e(ExprKind::Call(f, args), ty.clone())
    }

    /// Makes the function decoding a `ty`.
    fn dec_fn(&mut self, m: &mut Module, ty: &Ty) -> FuncId {
        // Made empty first, so a recursive type's decoder can call itself.
        let params = vec![
            self.new_local("text", Ty::Str),
            self.new_local("buf", Ty::Bytes),
            self.new_local("at", Ty::Int),
        ];
        let id = self.func(m, &format!("case#dec{}", self.made.len()), ty.clone(), params);
        self.made.push((ty.clone(), id));
        let (text, buf, at) = (LocalId(0), LocalId(1), LocalId(2));
        let b = |s: &Self| s.local(buf, Ty::Bytes);
        let at_plus = |s: &Self, k: Expr| s.add(s.local(at, Ty::Int), k);
        // The integer in slot `k` from `at`: `rd(buf, at + W * k)`.
        let slot = |s: &mut Self, m: &mut Module, k: Expr| {
            let off = s.bin(BinOp::Mul, s.int(W), k, Ty::Int);
            let p = at_plus(s, off);
            s.read(m, b(s), p)
        };
        // The part of type `t` in slot `k`.
        let part = |s: &mut Self, m: &mut Module, t: &Ty, k: Expr| {
            let off = slot(s, m, k);
            let args = vec![s.local(text, Ty::Str), b(s), off];
            s.value(m, t, args)
        };
        // `text.slice(at + W, at + W + rd(buf, at))`
        let str = |s: &mut Self, m: &mut Module| {
            let n = slot(s, m, s.int(0));
            let (start, end) = (at_plus(s, s.int(W)), at_plus(s, s.int(W)));
            s.builtin(
                Builtin::StrSlice,
                s.local(text, Ty::Str),
                vec![start, s.add(end, n)],
                Ty::Str,
            )
        };
        let mut extra = Vec::new();
        let mut stmts = Vec::new();
        let tail = match ty {
            Ty::Str => str(self, m),
            // `str.from_hex().unwrap_or("".to_bytes())`
            Ty::Bytes => {
                let hex = str(self, m);
                let parsed = self.builtin(Builtin::StrFromHex, hex, vec![], Ty::Option(Box::new(Ty::Bytes)));
                let empty = self.e(ExprKind::Str("".into()), Ty::Str);
                let empty = self.builtin(Builtin::StrToBytes, empty, vec![], Ty::Bytes);
                self.builtin(Builtin::OptionUnwrapOr, parsed, vec![empty], Ty::Bytes)
            }
            Ty::Float => {
                let text = str(self, m);
                let parsed = self.builtin(Builtin::StrParseFloat, text, vec![], Ty::Option(Box::new(Ty::Float)));
                let zero = self.e(ExprKind::Float(0.0), Ty::Float);
                self.builtin(Builtin::OptionUnwrapOr, parsed, vec![zero], Ty::Float)
            }
            Ty::Struct(s) => {
                let fields = m.structs[s.0 as usize].fields.clone();
                let mut inits = Vec::new();
                for (k, (_, t)) in fields.iter().enumerate() {
                    inits.push((k as u32, part(self, m, t, self.int(k as i64))));
                }
                self.e(ExprKind::StructLit(*s, inits), ty.clone())
            }
            Ty::Option(_) | Ty::Result(..) | Ty::Enum(_) => {
                let en = match ty {
                    Ty::Option(_) => EnumRef::Option,
                    Ty::Result(..) => EnumRef::Result,
                    Ty::Enum(e) => EnumRef::User(*e),
                    _ => unreachable!(),
                };
                let vars: Vec<Vec<Ty>> = variants(m, ty)
                    .into_iter()
                    .map(|v| v.into_iter().cloned().collect())
                    .collect();
                let tag = LocalId(3);
                extra.push(self.new_local("tag", Ty::Int));
                let init = slot(self, m, self.int(0));
                stmts.push(self.stmt(StmtKind::Let(tag, init)));
                // `if tag == 0 { V0(..) } else if .. else { Vlast(..) }`, built from the last.
                let mut chain: Option<Expr> = None;
                for (i, payload) in vars.iter().enumerate().rev() {
                    let args = (payload.iter().enumerate())
                        .map(|(k, t)| part(self, m, t, self.int(k as i64 + 1)))
                        .collect();
                    let v = self.e(ExprKind::Variant(en, i as u32, args), ty.clone());
                    chain = Some(match chain {
                        None => v,
                        Some(rest) => {
                            let cond = self.bin(BinOp::Eq, self.local(tag, Ty::Int), self.int(i as i64), Ty::Bool);
                            let then = Block {
                                stmts: vec![],
                                tail: Some(Box::new(v)),
                            };
                            self.e(ExprKind::If(Box::new(cond), then, Some(Box::new(rest))), ty.clone())
                        }
                    });
                }
                chain.expect("an enum with a variant")
            }
            Ty::List(t) | Ty::Map(_, t) | Ty::HashMap(_, t) => {
                // `let mut xs = []; for i in 0..rd(buf, at) { xs.push(part(i + 1)) } xs`, a map's
                // key in slot `2i + 1` and value in `2i + 2`.
                let (xs, i) = (LocalId(3), LocalId(4));
                extra.push(self.new_local("xs", ty.clone()));
                extra.push(self.new_local("i", Ty::Int));
                let init = match ty {
                    Ty::List(_) => self.e(ExprKind::List(vec![]), ty.clone()),
                    _ => self.e(ExprKind::MapNew, ty.clone()),
                };
                stmts.push(self.stmt(StmtKind::Let(xs, init)));
                let iv = |s: &Self| s.local(i, Ty::Int);
                let (op, args) = match ty {
                    Ty::List(_) => {
                        let k = self.add(iv(self), self.int(1));
                        (Mut::ListPush, vec![part(self, m, t, k)])
                    }
                    Ty::Map(kt, _) | Ty::HashMap(kt, _) => {
                        let two_i = self.bin(BinOp::Mul, self.int(2), iv(self), Ty::Int);
                        let (k1, k2) = (self.add(two_i.clone(), self.int(1)), self.add(two_i, self.int(2)));
                        (Mut::MapInsert, vec![part(self, m, kt, k1), part(self, m, t, k2)])
                    }
                    _ => unreachable!(),
                };
                let place = Place {
                    root: xs,
                    steps: vec![],
                };
                let push = self.stmt(StmtKind::Expr(self.e(ExprKind::Mutate(place, op, args), Ty::Unit)));
                let n = slot(self, m, self.int(0));
                let body = Block {
                    stmts: vec![push],
                    tail: None,
                };
                stmts.push(self.stmt(StmtKind::ForRange(i, self.int(0), n, body)));
                self.local(xs, ty.clone())
            }
            Ty::Int | Ty::Bool | Ty::Unit => unreachable!("held in its slot"),
            Ty::Cap(_) | Ty::Fn(..) | Ty::Never => unreachable!("a property's input is data"),
        };
        let f = &mut m.funcs[id.0 as usize];
        f.locals.extend(extra);
        f.body = Block {
            stmts,
            tail: Some(Box::new(tail)),
        };
        id
    }
}

/// The statements and locals that build a case's values.
struct Build<'a> {
    locals: &'a mut Vec<Local>,
    stmts: Vec<Stmt>,
    span: Span,
}

impl Build<'_> {
    fn expr(&self, kind: ExprKind, ty: Ty) -> Expr {
        Expr {
            kind,
            ty,
            span: self.span,
        }
    }

    /// A new local of type `ty`, set to `init`.
    fn local(&mut self, ty: &Ty, init: Expr) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: format!("case#{}", id.0),
            ty: ty.clone(),
            span: self.span,
        });
        let kind = StmtKind::Let(id, init);
        self.stmts.push(Stmt { kind, span: self.span });
        id
    }

    /// `op(args)` on local `id`, as a statement.
    fn mutate(&mut self, id: LocalId, op: Mut, args: Vec<Expr>) {
        let place = Place {
            root: id,
            steps: vec![],
        };
        let e = self.expr(ExprKind::Mutate(place, op, args), Ty::Unit);
        self.stmts.push(Stmt {
            kind: StmtKind::Expr(e),
            span: self.span,
        });
    }

    /// An expression with value `v` of type `ty`; a `Bytes` or map is built in a local first.
    fn literal(&mut self, m: &Module, v: &Value, ty: &Ty) -> Expr {
        let kind = match (ty, v) {
            (_, Value::Int(n)) => ExprKind::Int(*n),
            (_, Value::Float(x)) => ExprKind::Float(*x),
            (_, Value::Bool(b)) => ExprKind::Bool(*b),
            (_, Value::Str(s)) => ExprKind::Str(s.clone()),
            (_, Value::Unit) => ExprKind::Unit,
            // `"00ff".from_hex().unwrap_or("".to_bytes())`: one constant, whatever the bytes.
            (_, Value::Bytes(bs)) => {
                let str = |s: String| self.expr(ExprKind::Str(s.into()), Ty::Str);
                let hex = str(crate::digest::to_hex(bs));
                let option = Ty::Option(Box::new(Ty::Bytes));
                let parsed = self.expr(ExprKind::Builtin(Builtin::StrFromHex, Box::new(hex), vec![]), option);
                let empty = self.expr(
                    ExprKind::Builtin(Builtin::StrToBytes, Box::new(str(String::new())), vec![]),
                    Ty::Bytes,
                );
                ExprKind::Builtin(Builtin::OptionUnwrapOr, Box::new(parsed), vec![empty])
            }
            (Ty::List(t), Value::List(vs)) => ExprKind::List(vs.iter().map(|v| self.literal(m, v, t)).collect()),
            (Ty::Map(k, t) | Ty::HashMap(k, t), Value::Map(_) | Value::HashMap(_)) => {
                let entries: Vec<(Value, Value)> = match v {
                    Value::Map(map) => map.iter().map(|(k, v)| (k.to_value(), v.clone())).collect(),
                    Value::HashMap(map) => map.iter().map(|(k, v)| (k.to_value(), v.clone())).collect(),
                    _ => unreachable!(),
                };
                let init = self.expr(ExprKind::MapNew, ty.clone());
                let id = self.local(ty, init);
                for (key, val) in entries {
                    let args = vec![self.literal(m, &key, k), self.literal(m, &val, t)];
                    self.mutate(id, Mut::MapInsert, args);
                }
                ExprKind::Local(id)
            }
            (Ty::Struct(s), Value::Struct(_, vs)) => {
                let fields = &m.structs[s.0 as usize].fields;
                let inits = (fields.iter().zip(vs).enumerate())
                    .map(|(i, ((_, t), v))| (i as u32, self.literal(m, v, t)))
                    .collect();
                ExprKind::StructLit(*s, inits)
            }
            (_, Value::Enum(en, i, vs)) => {
                let tys = variants(m, ty);
                let payload = tys[*i].iter().zip(vs).map(|(t, v)| self.literal(m, v, t)).collect();
                ExprKind::Variant(*en, *i as u32, payload)
            }
            _ => unreachable!("a generated value of its type"),
        };
        self.expr(kind, ty.clone())
    }
}

/// A case's values with nothing shared, so they can move to the thread that runs the case.
#[derive(Debug, Clone, PartialEq)]
pub struct Case(Vec<Owned>);

#[derive(Debug, Clone, PartialEq)]
enum Owned {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Bytes(Vec<u8>),
    Unit,
    List(Vec<Owned>),
    Map(Vec<(Key, Owned)>),
    HashMap(Vec<(Key, Owned)>),
    Struct(StructId, Vec<Owned>),
    Enum(EnumRef, usize, Vec<Owned>),
}

impl Case {
    /// `values`, generated or shrunk: data only, no function or capability.
    pub fn new(values: &[Value]) -> Case {
        Case(values.iter().map(owned).collect())
    }

    pub fn values(&self) -> Vec<Value> {
        self.0.iter().map(shared).collect()
    }
}

fn owned(v: &Value) -> Owned {
    let each = |vs: &[Value]| vs.iter().map(owned).collect();
    match v {
        Value::Int(n) => Owned::Int(*n),
        Value::Float(x) => Owned::Float(*x),
        Value::Bool(b) => Owned::Bool(*b),
        Value::Str(s) => Owned::Str(s.to_string()),
        Value::Bytes(b) => Owned::Bytes(b.to_vec()),
        Value::Unit => Owned::Unit,
        Value::List(vs) => Owned::List(each(vs)),
        Value::Map(m) => Owned::Map(m.iter().map(|(k, v)| (k.clone(), owned(v))).collect()),
        Value::HashMap(m) => Owned::HashMap(m.iter().map(|(k, v)| (k.clone(), owned(v))).collect()),
        Value::Struct(s, vs) => Owned::Struct(*s, each(vs)),
        Value::Enum(e, i, vs) => Owned::Enum(*e, *i, each(vs)),
        Value::Cap(_) | Value::Fn(_) | Value::Closure(..) => unreachable!("a case holds data only"),
    }
}

fn shared(o: &Owned) -> Value {
    let each = |os: &[Owned]| os.iter().map(shared).collect::<Vec<_>>();
    match o {
        Owned::Int(n) => Value::Int(*n),
        Owned::Float(x) => Value::Float(*x),
        Owned::Bool(b) => Value::Bool(*b),
        Owned::Str(s) => Value::Str(s.as_str().into()),
        Owned::Bytes(b) => Value::Bytes(Rc::new(b.clone())),
        Owned::Unit => Value::Unit,
        Owned::List(os) => Value::List(Rc::new(each(os))),
        Owned::Map(es) => Value::Map(Rc::new(es.iter().map(|(k, o)| (k.clone(), shared(o))).collect())),
        Owned::HashMap(es) => {
            let mut map = HashMap::new();
            for (k, o) in es {
                map.insert(k.clone(), shared(o));
            }
            Value::HashMap(Rc::new(map))
        }
        Owned::Struct(s, os) => Value::Struct(*s, each(os)),
        Owned::Enum(e, i, os) => Value::Enum(*e, *i, each(os)),
    }
}
