//! Programs over small structs (C8c2 holds a struct of at most 4 fields unboxed): `R` (a
//! `Str`, a `List<Int>` and an `Int`), `P` (two `Int`s) and `N` (an `R`, a `P`, an
//! `Option<Str>` and a `Str`), with `Option<R>`, `List<R>` and `Option<Str>`; built (with
//! `..base` too), copied, passed to and returned from helpers, written by field and nested
//! field (`=`, `+=`, `push`), compared, displayed, matched, iterated and captured. Copies
//! must keep value semantics and counts must balance. Ported from the C8c2 review's
//! generator.
//!
//! Every program terminates: loops are `for` over at most 3 values, nested at most 3 deep,
//! and helpers call no helper.

use crate::Rng;

#[derive(Clone, Copy, PartialEq)]
enum T {
    Int,
    Str,
    R,
    P,
    N,
    /// `Option<R>`
    Or,
    /// `List<R>`
    Lr,
    /// `Option<Str>`
    Os,
    /// A closure `|z: Int| -> Str`, a local only.
    F,
}

impl T {
    fn name(self) -> &'static str {
        match self {
            T::Int => "Int",
            T::Str => "Str",
            T::R => "R",
            T::P => "P",
            T::N => "N",
            T::Or => "Option<R>",
            T::Lr => "List<R>",
            T::Os => "Option<Str>",
            T::F => unreachable!(),
        }
    }
}

/// Name, type, mutable.
type Scope = Vec<(String, T, bool)>;

struct G {
    rng: Rng,
    n: u32,
    in_helper: bool,
}

pub fn program(seed: u64) -> String {
    let mut g = G {
        rng: Rng::new(seed),
        n: 0,
        in_helper: false,
    };
    let mut src = String::from(
        "struct R { name: Str, xs: List<Int>, n: Int }\n\
         struct P { x: Int, y: Int }\n\
         struct N { r: R, p: P, o: Option<Str>, s: Str }\n\
         fn mk_r(s: Str, n: Int) -> R { R { name: s, xs: [n, n], n: n } }\n\
         fn mk_some(r: R) -> Option<R> { Some(r) }\n\
         fn mk_none() -> Option<R> { None }\n\
         fn mk_empty() -> List<R> { [] }\n\
         fn first(xs: List<R>) -> Option<R> { if xs.len() > 0 { Some(xs[0]) } else { None } }\n\
         fn show(r: R) -> Str { r.name + \":\" + r.xs.len().to_str() + \":\" + r.n.to_str() + \";\" }\n\
         fn shown(n: N) -> Str { show(n.r) + n.p.x.to_str() + n.p.y.to_str() + n.o.unwrap_or(\"_\") + n.s + \";\" }\n",
    );
    src += &g.func("h_r", &[("a", T::R), ("k", T::Int)], T::R);
    src += &g.func("h_p", &[("a", T::P)], T::P);
    src += &g.func("h_n", &[("a", T::N)], T::N);
    src += &g.func("h_str", &[("a", T::R), ("b", T::R)], T::Str);
    let mut scope = Scope::new();
    let n = 6 + g.rng.below(9) as usize;
    let body = g.stmts(&mut scope, 3, false, n);
    src += "fn main() -> Str {\n    let mut out: Str = \"\" + \"\";\n    ";
    src += &body.join("\n    ");
    src += "\n    out\n}\n";
    src
}

/// Needs no parentheses as an operand: starts with `(`, `"` or `[`, or is a name or digits.
fn simple(x: &str) -> bool {
    let first = x.chars().next().unwrap_or(' ');
    matches!(first, '(' | '"' | '[')
        || x.chars().all(|c| c.is_ascii_digit())
        || (!first.is_ascii_digit() && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

impl G {
    fn name(&mut self, p: &str) -> String {
        self.n += 1;
        format!("{p}{}", self.n)
    }

    fn int(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.rng.below((hi - lo + 1) as u64) as i64
    }

    fn pick(&mut self, xs: &[String]) -> String {
        self.rng.pick(xs).clone()
    }

    fn locals(scope: &Scope, t: T) -> Vec<String> {
        scope.iter().filter(|v| v.1 == t).map(|v| v.0.clone()).collect()
    }

    fn e(&mut self, t: T, scope: &Scope, d: i32) -> String {
        let x = self.e0(t, scope, d);
        if simple(&x) {
            x
        } else {
            format!("({x})")
        }
    }

    fn e0(&mut self, t: T, scope: &Scope, d: i32) -> String {
        if d <= 0 {
            return self.leaf(t, scope);
        }
        let d1 = d - 1;
        match t {
            T::Int => match self.rng.below(10) {
                0 => self.leaf(t, scope),
                1 => format!("{}.n", self.e(T::R, scope, d1)),
                2 => format!("{}.xs.len()", self.e(T::R, scope, d1)),
                3 => format!("{}.x", self.e(T::P, scope, d1)),
                4 => format!("{}.p.y", self.e(T::N, scope, d1)),
                5 => {
                    let a = self.e(T::Int, scope, d1);
                    format!("({a} + {})", self.e(T::Int, scope, d1))
                }
                6 => format!("{}.len()", self.e(T::Str, scope, d1)),
                7 => format!("{}.len()", self.e(T::Lr, scope, d1)),
                8 => format!("{}.r.n", self.e(T::N, scope, d1)),
                _ => {
                    let o = self.e(T::Or, scope, d1);
                    format!("match {o} {{ Some(q) => q.n, None => {} }}", self.int(-3, 3))
                }
            },
            T::Str => match self.rng.below(12) {
                0 => self.leaf(t, scope),
                1 => format!("{}.name", self.e(T::R, scope, d1)),
                2 => format!("{}.s", self.e(T::N, scope, d1)),
                3 => {
                    let n = self.e(T::N, scope, d1);
                    format!("{n}.o.unwrap_or({})", self.e(T::Str, scope, d1))
                }
                4 => {
                    let a = self.e(T::Str, scope, d1);
                    format!("({a} + {})", self.e(T::Str, scope, d1))
                }
                5 => format!("{}.to_str()", self.e(T::Int, scope, d1)),
                6 => format!("show({})", self.e(T::R, scope, d1)),
                7 => format!("{}.r.name", self.e(T::N, scope, d1)),
                8 => {
                    let a = self.e(T::R, scope, d1);
                    format!("({a} == {}).to_str()", self.e(T::R, scope, d1))
                }
                9 => format!("shown({})", self.e(T::N, scope, d1)),
                10 if !self.in_helper => {
                    let a = self.e(T::R, scope, d1);
                    format!("h_str({a}, {})", self.e(T::R, scope, d1))
                }
                _ => {
                    let o = self.e(T::Or, scope, d1);
                    format!(
                        "match {o} {{ Some(q) => q.name, None => {} }}",
                        self.e(T::Str, scope, d1)
                    )
                }
            },
            T::R => match self.rng.below(10) {
                0 => self.leaf(t, scope),
                1 => {
                    let s = self.e(T::Str, scope, d1);
                    let x = self.e(T::Int, scope, d1);
                    format!("R {{ name: {s}, xs: [{x}], n: {} }}", self.e(T::Int, scope, d1))
                }
                2 => {
                    let s = self.e(T::Str, scope, d1);
                    format!("mk_r({s}, {})", self.e(T::Int, scope, d1))
                }
                3 if !self.in_helper => {
                    let a = self.e(T::R, scope, d1);
                    format!("h_r({a}, {})", self.e(T::Int, scope, d1))
                }
                4 => {
                    let s = self.e(T::Str, scope, d1);
                    format!("R {{ name: {s}, ..{} }}", self.e(T::R, scope, d1))
                }
                5 => self.if_else(t, scope, d1),
                6 => {
                    let o = self.e(T::Or, scope, d1);
                    format!("match {o} {{ Some(q) => q, None => {} }}", self.e(T::R, scope, d1))
                }
                7 => format!("{}.r", self.e(T::N, scope, d1)),
                8 => {
                    let o = self.e(T::Or, scope, d1);
                    format!("{o}.unwrap_or({})", self.e(T::R, scope, d1))
                }
                _ => {
                    let n = self.e(T::Int, scope, d1);
                    let xs = self.e(T::R, scope, d1);
                    format!("R {{ n: {n}, xs: {xs}.xs, ..{} }}", self.e(T::R, scope, d1))
                }
            },
            T::P => match self.rng.below(5) {
                0 => self.leaf(t, scope),
                1 => {
                    let x = self.e(T::Int, scope, d1);
                    format!("P {{ x: {x}, y: {} }}", self.e(T::Int, scope, d1))
                }
                2 => format!("{}.p", self.e(T::N, scope, d1)),
                3 if !self.in_helper => format!("h_p({})", self.e(T::P, scope, d1)),
                _ => self.if_else(t, scope, d1),
            },
            T::N => match self.rng.below(5) {
                0 => self.leaf(t, scope),
                1 => {
                    let r = self.e(T::R, scope, d1);
                    let p = self.e(T::P, scope, d1);
                    let o = self.e(T::Os, scope, d1);
                    format!("N {{ r: {r}, p: {p}, o: {o}, s: {} }}", self.e(T::Str, scope, d1))
                }
                2 if !self.in_helper => format!("h_n({})", self.e(T::N, scope, d1)),
                3 => {
                    let r = self.e(T::R, scope, d1);
                    format!("N {{ r: {r}, ..{} }}", self.e(T::N, scope, d1))
                }
                _ => self.if_else(t, scope, d1),
            },
            T::Or => match self.rng.below(6) {
                0 => self.leaf(t, scope),
                1 => format!("mk_some({})", self.e(T::R, scope, d1)),
                2 | 5 => format!("first({})", self.e(T::Lr, scope, d1)),
                3 => self.if_else(t, scope, d1),
                _ => format!(
                    "{}.map(|q: R| R {{ name: q.name + \"m\", ..q }})",
                    self.e(T::Or, scope, d1)
                ),
            },
            T::Os => match self.rng.below(4) {
                0 => self.leaf(t, scope),
                1 => format!("Some({})", self.e(T::Str, scope, d1)),
                2 => format!("{}.o", self.e(T::N, scope, d1)),
                _ => format!("{}.map(|q: R| q.name)", self.e(T::Or, scope, d1)),
            },
            T::Lr => match self.rng.below(6) {
                0 => self.leaf(t, scope),
                1 => {
                    let a = self.e(T::R, scope, d1);
                    format!("[{a}, {}]", self.e(T::R, scope, d1))
                }
                2 => format!("{}.map(|q: R| mk_r(q.name + \"x\", q.n + 1))", self.e(T::Lr, scope, d1)),
                3 => format!("{}.filter(|q: R| q.n % 2 == 0)", self.e(T::Lr, scope, d1)),
                4 => format!("[{}.r]", self.e(T::N, scope, d1)),
                _ => self.if_else(t, scope, d1),
            },
            T::F => unreachable!(),
        }
    }

    fn if_else(&mut self, t: T, scope: &Scope, d: i32) -> String {
        let c = self.cond(scope, d);
        let a = self.e(t, scope, d);
        format!("if {c} {{ {a} }} else {{ {} }}", self.e(t, scope, d))
    }

    fn cond(&mut self, scope: &Scope, d: i32) -> String {
        match self.rng.below(5) {
            0 => format!("{}.is_some()", self.e(T::Or, scope, d)),
            1 => format!("{} % 2 == 0", self.e(T::Int, scope, d)),
            2 => {
                let a = self.e(T::R, scope, d);
                format!("{a} == {}", self.e(T::R, scope, d))
            }
            3 => {
                let a = self.e(T::N, scope, d);
                format!("{a} != {}", self.e(T::N, scope, d))
            }
            _ => {
                let s = self.e(T::Str, scope, d);
                format!("{s}.len() > {}", self.rng.below(6))
            }
        }
    }

    /// A literal of type `t`, or (65%) a local of that type.
    fn leaf(&mut self, t: T, scope: &Scope) -> String {
        let vs = Self::locals(scope, t);
        if !vs.is_empty() && self.rng.chance(65) {
            return self.pick(&vs);
        }
        match t {
            T::Int => self.int(-5, 9).to_string(),
            T::Str => format!("(\"{}\" + \"\")", self.rng.pick(&["a", "bb", "ccc", "", "dd"])),
            T::R => {
                let name = self.rng.pick(&["r", "s", ""]);
                let x = self.rng.below(4);
                format!("R {{ name: \"{name}\" + \"\", xs: [{x}], n: {} }}", self.int(-2, 5))
            }
            T::P => {
                let x = self.int(-2, 5);
                format!("P {{ x: {x}, y: {} }}", self.int(-2, 5))
            }
            T::N => {
                let r = self.leaf(T::R, scope);
                let p = self.leaf(T::P, scope);
                let o = self.rng.pick(&["None", "Some(\"o\" + \"\")"]);
                format!("N {{ r: {r}, p: {p}, o: {o}, s: \"n\" + \"\" }}")
            }
            T::Or => {
                if self.rng.chance(50) {
                    "mk_none()".into()
                } else {
                    format!("mk_some({})", self.leaf(T::R, scope))
                }
            }
            T::Os => self.rng.pick(&["None", "Some(\"q\" + \"\")"]).to_string(),
            T::Lr => {
                if self.rng.chance(50) {
                    "mk_empty()".into()
                } else {
                    format!("[{}]", self.leaf(T::R, scope))
                }
            }
            T::F => unreachable!(),
        }
    }

    fn stmts(&mut self, scope: &mut Scope, d: i32, in_loop: bool, n: usize) -> Vec<String> {
        (0..n).map(|_| self.stmt(scope, d, in_loop)).collect()
    }

    /// A block's statements in a copy of `scope`.
    fn block(&mut self, scope: &Scope, d: i32, in_loop: bool, n: usize) -> String {
        let mut inner = scope.clone();
        self.stmts(&mut inner, d, in_loop, n).join(" ")
    }

    fn append(&mut self, scope: &Scope, d: i32) -> String {
        format!("out = out + {};", self.e(T::Str, scope, d))
    }

    /// `if c { break; }` or `continue`, `c` reading `scope`.
    fn exit(&mut self, scope: &Scope) -> String {
        let c = self.cond(scope, 0);
        format!("if {c} {{ {} }}", self.rng.pick(&["break;", "continue;"]))
    }

    fn stmt(&mut self, scope: &mut Scope, d: i32, in_loop: bool) -> String {
        match self.rng.below(14) {
            0..=2 => {
                let t = *self
                    .rng
                    .pick(&[T::Int, T::Str, T::R, T::R, T::P, T::N, T::N, T::Or, T::Lr, T::Os]);
                let v = self.name("v");
                let mutable = self.rng.chance(60);
                let init = self.e(t, scope, d);
                scope.push((v.clone(), t, mutable));
                let m = if mutable { "mut " } else { "" };
                format!("let {m}{v}: {} = {init};", t.name())
            }
            3 => {
                let muts: Vec<(String, T)> = scope.iter().filter(|v| v.2).map(|v| (v.0.clone(), v.1)).collect();
                if muts.is_empty() {
                    return self.append(scope, d);
                }
                let (v, t) = self.rng.pick(&muts).clone();
                format!("{v} = {};", self.e(t, scope, d))
            }
            4 | 5 => self.field_write(scope, d),
            7 => {
                let c = self.cond(scope, d - 1);
                let n1 = 1 + self.rng.below(3) as usize;
                let a = self.block(scope, d - 1, in_loop, n1);
                let n2 = 1 + self.rng.below(2) as usize;
                let b = self.block(scope, d - 1, in_loop, n2);
                format!("if {c} {{ {a} }} else {{ {b} }}")
            }
            8 if d > 0 => {
                let i = self.name("i");
                let mut inner = scope.clone();
                inner.push((i.clone(), T::Int, false));
                let n = 1 + self.rng.below(3) as usize;
                let body = self.stmts(&mut inner, d - 1, true, n).join(" ");
                let exit = if self.rng.chance(60) {
                    format!(" {}", self.exit(&inner))
                } else {
                    String::new()
                };
                format!("for {i} in 0..{} {{ {body}{exit} }}", 1 + self.rng.below(3))
            }
            9 if d > 0 => {
                let q = self.name("q");
                let mut inner = scope.clone();
                inner.push((q.clone(), T::R, false));
                let n = 1 + self.rng.below(3) as usize;
                let body = self.stmts(&mut inner, d - 1, true, n).join(" ");
                let exit = if self.rng.chance(50) {
                    format!(" {}", self.exit(&inner))
                } else {
                    String::new()
                };
                format!("for {q} in {} {{ {body}{exit} }}", self.e(T::Lr, scope, d - 1))
            }
            10 => {
                let q = self.name("q");
                let mut inner = scope.clone();
                inner.push((q.clone(), T::R, false));
                let n = 1 + self.rng.below(2) as usize;
                let some = self.stmts(&mut inner, d - 1, in_loop, n).join(" ");
                let none = self.block(scope, d - 1, in_loop, 1);
                let o = self.e(T::Or, scope, d - 1);
                format!("match {o} {{ Some({q}) => {{ {some} }} None => {{ {none} }} }}")
            }
            11 => {
                // A closure capturing locals, called by later statements.
                let f = self.name("f");
                scope.push((f.clone(), T::F, false));
                let s = self.e(T::Str, scope, d - 1);
                format!(
                    "let {f} = |z: Int| {s} + z.to_str() + {}.name;",
                    self.e(T::R, scope, d - 1)
                )
            }
            12 => {
                let fs = Self::locals(scope, T::F);
                if fs.is_empty() {
                    return self.append(scope, d);
                }
                let f = self.pick(&fs);
                format!("out = out + {f}({});", self.e(T::Int, scope, 0))
            }
            13 if in_loop && self.rng.chance(30) => self.exit(scope),
            _ => self.append(scope, d),
        }
    }

    /// A write through a field of a mutable `R`, `P`, `N` or `List<R>` local.
    fn field_write(&mut self, scope: &Scope, d: i32) -> String {
        let muts: Vec<(String, T)> = scope
            .iter()
            .filter(|v| v.2 && matches!(v.1, T::R | T::P | T::N | T::Lr))
            .map(|v| (v.0.clone(), v.1))
            .collect();
        if muts.is_empty() {
            return self.append(scope, d);
        }
        let (v, t) = self.rng.pick(&muts).clone();
        let (i, s, r, p, o) = (T::Int, T::Str, T::R, T::P, T::Os);
        match (t, self.rng.below(9)) {
            (T::R, 0) => format!("{v}.name = {};", self.e(s, scope, d)),
            (T::R, 1) => format!("{v}.name += {};", self.e(s, scope, d)),
            (T::R, 2) => format!("{v}.n += {};", self.e(i, scope, d)),
            (T::R, 3) => format!("{v}.n = {};", self.e(i, scope, d)),
            (T::R, 4) => format!("{v}.xs.push({});", self.e(i, scope, d)),
            (T::R, 5) => format!("{v}.xs = [{}];", self.e(i, scope, d)),
            (T::R, 6) => format!("{v}.name = {v}.name + {v}.name;"),
            (T::R, _) => format!("{v}.xs.push({v}.xs.len());"),
            (T::P, 0..=2) => format!("{v}.x = {};", self.e(i, scope, d)),
            (T::P, 3..=5) => format!("{v}.y += {};", self.e(i, scope, d)),
            (T::P, _) => format!("{v}.x += {v}.y;"),
            (T::N, 0) => format!("{v}.r.name += {};", self.e(s, scope, d)),
            (T::N, 1) => format!("{v}.r.xs.push({});", self.e(i, scope, d)),
            (T::N, 2) => format!("{v}.r = {};", self.e(r, scope, d)),
            (T::N, 3) => format!("{v}.p.x = {};", self.e(i, scope, d)),
            (T::N, 4) => format!("{v}.p = {};", self.e(p, scope, d)),
            (T::N, 5) => format!("{v}.o = {};", self.e(o, scope, d)),
            (T::N, 6) => format!("{v}.s += {};", self.e(s, scope, d)),
            (T::N, 7) => format!("{v}.r.n += {v}.p.x;"),
            (T::N, _) => format!("{v}.s = {v}.r.name;"),
            (_, 0 | 1) => format!("{v}.push({});", self.e(r, scope, d)),
            (_, 2 | 3) => format!("if {v}.len() > 0 {{ {v}[0].name += {}; }}", self.e(s, scope, d)),
            (_, 4 | 5) => format!("if {v}.len() > 0 {{ {v}[0].xs.push({}); }}", self.e(i, scope, d)),
            (_, 6 | 7) => format!("if {v}.len() > 0 {{ {v}[0] = {}; }}", self.e(r, scope, d)),
            (_, _) => {
                format!("match {v}.pop() {{ Some(q) => {{ out = out + show(q); }} None => {{ out = out + \"pe\"; }} }}")
            }
        }
    }

    fn func(&mut self, name: &str, params: &[(&str, T)], ret: T) -> String {
        self.in_helper = true;
        let mut scope: Scope = params.iter().map(|&(p, t)| (p.to_string(), t, false)).collect();
        let ps: Vec<String> = params.iter().map(|(p, t)| format!("{p}: {}", t.name())).collect();
        let n = 2 + self.rng.below(4) as usize;
        let body = self.stmts(&mut scope, 2, false, n);
        let tail = self.e(ret, &scope, 2);
        let tail = match ret {
            T::R => format!("R {{ name: {tail}.name + out, ..{tail} }}"),
            T::N => format!("N {{ s: {tail}.s + out, ..{tail} }}"),
            T::Str => format!("{tail} + out"),
            _ => format!("P {{ x: {tail}.x + out.len(), y: {tail}.y }}"),
        };
        self.in_helper = false;
        format!(
            "fn {name}({}) -> {} {{\n    let mut out: Str = \"\" + \"\";\n    {}\n    {tail}\n}}\n",
            ps.join(", "),
            ret.name(),
            body.join("\n    ")
        )
    }
}
