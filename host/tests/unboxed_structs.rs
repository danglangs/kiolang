//! C8c2: a struct of at most 4 fields is held as one Wasm value per field outside slots, boxed
//! on entry to a slot, a capture, `==`, display or a runtime operation. Every program runs
//! compiled and interpreted and must agree.

use kio_host::{Interp, Kio, Limits};

type Run = Result<String, (String, usize, usize)>;

fn limits() -> Limits {
    Limits {
        fuel: 20_000_000_000,
        ..Limits::default()
    }
}

fn compiled(src: &str) -> Run {
    match Kio::new(limits()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

fn interpreted(src: &str) -> Run {
    match Interp::new(limits()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

fn both(src: &str) -> Run {
    let c = compiled(src);
    assert_eq!(c, interpreted(src), "compiled vs interpreted: {src}");
    c
}

fn value(src: &str) -> String {
    both(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))
}

fn error(src: &str) -> (String, usize, usize) {
    both(src).unwrap_err()
}

/// Every position of an unboxed struct: returned, passed owned and lent, stored in a list, a
/// map and a field, read back from each, captured, compared, assigned whole and by field
/// (`=`, `+=` on `Int`, `Float` and `Str`), nested places through a boxed field, matched,
/// iterated, popped, through `Option`/`Result`, passed to a closure and through `map`.
#[test]
fn unboxed_structs_in_every_position() {
    let src = r#"struct P { x: Int, y: Int }
        struct Q { name: Str, n: Int, ok: Bool, f: Float }
        struct U { u: (), s: Str }
        struct Big { a: Int, b: Int, c: Int, d: Int, e: Int }
        struct Nest { p: P, q: Q, o: Option<Str>, big: Big }
        fn mk(i: Int) -> P { P { x: i, y: i * 2 } }
        fn sum(p: P) -> Int { p.x + p.y }
        fn take(q: Q) -> Str { q.name + q.n.to_str() }
        fn pass(q: Q) -> Q { q }
        fn bump(q: Q) -> Q { let mut r = q; r.n += 1; r.name += "!"; r.f += 0.25; r }
        fn main() -> Str {
            let p = mk(3);
            let q = Q { name: "a" + "b", n: 1, ok: true, f: 1.5 };
            let q2 = bump(pass(q));
            let xs = [p, mk(1)];
            let mut m: Map<Str, P> = Map::new();
            m.insert("k", p);
            let got = m.get("k").unwrap_or(P { x: 0, y: 0 });
            let f = |d: Int| p.x + q2.n + d;
            let eq = if p == xs[0] && p != xs[1] && q != q2 && (Q { name: "ab", n: 1, ok: true, f: 1.5 } == q) { "eq" } else { "ne" };
            let mut n = Nest { p: p, q: q, o: Some("o" + ""), big: Big { a: 1, b: 2, c: 3, d: 4, e: 5 } };
            n.p.x = 10;
            n.q.name += "c";
            n.big.e += 1;
            let np = n.p;
            let total = sum(p) + sum(xs[1]) + got.y + f(1) + np.x + n.q.n + n.big.e;
            let mut s = P { x: 1, y: 2 };
            s.x += 5;
            s.y = s.x * 2;
            s = P { x: s.y, y: 0 };
            let u = U { u: (), s: "u" + "" };
            let matched = match Some(q2) { Some(v) => v.name + v.f.to_str(), None => "" };
            let mut acc = 0;
            for e in xs { acc += e.x; }
            let mut ys = [mk(7)];
            let popped = ys.pop().unwrap_or(P { x: -1, y: -1 });
            let r: Result<P, Str> = Ok(mk(4));
            let ok = r.unwrap_or(P { x: 0, y: 0 }).x;
            let mapped = xs.map(|e: P| mk(e.x + 1)).filter(|e: P| e.y > 2).len();
            let unit = if u.u == () { "()" } else { "" };
            take(q2) + eq + total.to_str() + "/" + s.x.to_str() + u.s + matched + acc.to_str() + popped.y.to_str()
                + ok.to_str() + n.o.unwrap_or("-") + n.q.name + mapped.to_str() + unit
        }"#;
    assert_eq!(value(src), "ab!2eq41/12uab!1.754144oabc2()");
}

/// A struct with pointer fields: moved into an owned parameter, lent to one read in place,
/// captured, moved by a last use, returned, and released on every exit (scope end, `return`,
/// `break`, `continue`, `?`); the live count is 0 after each program.
#[test]
fn pointer_fields_moved_borrowed_and_captured() {
    let src = r#"struct R { name: Str, xs: List<Int>, n: Int }
        fn own(r: R) -> List<Str> { [r.name] }
        fn lent(r: R) -> Int { r.name.len() + r.xs.len() + r.n }
        fn ret(r: R) -> R { r }
        fn early(r: R, i: Int) -> Int {
            let keep = ret(r);
            if i == 0 { return keep.n; }
            let mut total = 0;
            for k in 0..3 {
                let copy = R { name: keep.name + k.to_str(), xs: keep.xs, n: k };
                if k == 1 { continue; }
                if k == 2 { break; }
                total += copy.name.len() + lent(copy);
            }
            total + keep.xs.len()
        }
        fn q(r: R) -> Option<Int> { let first: Option<Int> = if r.xs.len() > 0 { Some(r.xs[0]) } else { None }; let v = first?; Some(v + r.n) }
        fn main() -> Str {
            let a = R { name: "a" + "", xs: [1, 2], n: 3 };
            let b = a;
            let c = ret(b);
            let f = |s: Str| c.name + s + c.xs.len().to_str();
            let owned = own(c).len();
            let l = lent(c);
            let e = early(c, 0) + early(c, 1);
            let mut d = c;
            d.name = d.name + "d";
            d.xs.push(9);
            d.n = 0;
            let g = R { name: "g" + "", xs: [], n: 1 };
            f("f") + owned.to_str() + l.to_str() + e.to_str() + d.name + d.xs.len().to_str() + q(c).unwrap_or(-1).to_str() + q(g).unwrap_or(-1).to_str() + q(d).unwrap_or(-1).to_str()
        }"#;
    assert_eq!(value(src), "af21611ad34-11");
}

/// A struct result of `main`, and structs inside values, display as the interpreter does; a
/// `()` field and a boxed enum field included.
#[test]
fn structs_display_boxed() {
    assert_eq!(
        value("struct P { x: Int, y: Int } fn main() -> P { P { x: 1, y: 2 } }"),
        "P { x: 1, y: 2 }"
    );
    assert_eq!(
        value(
            r#"struct U { u: (), s: Str, o: Option<Int>, f: Float } fn main() -> U { U { u: (), s: "s" + "", o: Some(1), f: 0.5 } }"#
        ),
        r#"U { u: (), s: "s", o: Some(1), f: 0.5 }"#
    );
    assert_eq!(
        value(r#"struct P { x: Int, y: Int } fn main() -> List<P> { let p = P { x: 1, y: 2 }; [p, P { x: 3, ..p }] }"#),
        "[P { x: 1, y: 2 }, P { x: 3, y: 2 }]"
    );
    assert_eq!(
        value(r#"struct P { x: Int, y: Int } fn main() -> Option<P> { let p = P { x: 1, y: 2 }; Some(p) }"#),
        "Some(P { x: 1, y: 2 })"
    );
    assert_eq!(
        value(r#"struct E {} fn main() -> List<E> { let e = E {}; [e, E {}] }"#),
        "[E, E]"
    );
}

/// An overflow in `s.f += e` reports the statement, as the interpreter does; an index through a
/// struct's list field reports the index.
#[test]
fn field_write_errors_match() {
    let src = "struct P { x: Int, xs: List<Int> } fn main() -> Int { let mut s = P { x: 9223372036854775807, xs: [1] }; s.x += 1; s.x }";
    let (m, start, end) = error(src);
    assert_eq!(m, "Int overflow");
    assert_eq!(&src[start..end], "s.x += 1;");
    let src =
        "struct P { x: Int, xs: List<Int> } fn main() -> Int { let mut s = P { x: 1, xs: [1] }; s.xs[3] = 1; s.x }";
    let (m, start, end) = error(src);
    assert_eq!(m, "index 3 out of bounds for length 1");
    assert_eq!(&src[start..end], "s.xs[3]");
}

/// `Result<Str, ()>`: a `()` payload is always 0, so a count change on the payload needs no tag
/// test (C8c1 review); the value still boxes, matches, displays and passes `?` as before.
#[test]
fn unit_payloads_are_zero() {
    let src = r#"fn f(i: Int) -> Result<Str, ()> { if i == 0 { Err(()) } else { Ok("s" + i.to_str()) } }
        fn g(i: Int) -> Result<Int, ()> { let s = f(i)?; Ok(s.len()) }
        fn main() -> Str {
            let xs = [f(0), f(1), f(2)];
            let mut out = "";
            for x in xs { out = out + match x { Ok(s) => s, Err(u) => "-" }; }
            let a = f(0);
            let b = a;
            let eq = if b == f(0) && f(1) != f(2) { "eq" } else { "ne" };
            out + eq + g(0).unwrap_or(-1).to_str() + g(5).unwrap_or(-1).to_str() + b.is_err().to_str()
        }"#;
    assert_eq!(value(src), "-s1s2eq-12true");
    assert_eq!(value("fn main() -> Result<Str, ()> { Err(()) }"), "()");
    assert_eq!(
        value("enum E { A(()), B(Str) } fn main() -> List<E> { let a = E::A(()); [a, E::B(\"b\" + \"\"), E::A(())] }"),
        r#"[E::A(()), E::B("b"), E::A(())]"#
    );
}

/// Generic instances, struct update, a recursive fold returning a struct (bench's `tree`), a
/// struct through a `fn` value and `sort_by`, and a 5-field struct beside a small one.
#[test]
fn generics_update_recursion_and_function_values() {
    let src = r#"struct Pair<T> { a: T, b: T }
        struct Stats { sum: Int, leaves: Int, depth: Int }
        enum Tree { Leaf(Int), Node(List<Tree>) }
        fn swap<T>(p: Pair<T>) -> Pair<T> { Pair { a: p.b, b: p.a } }
        fn fold(t: Tree) -> Stats {
            match t {
                Tree::Leaf(v) => Stats { sum: v, leaves: 1, depth: 0 },
                Tree::Node(kids) => {
                    let mut s = Stats { sum: 0, leaves: 0, depth: 0 };
                    for k in kids {
                        let c = fold(k);
                        s.sum += c.sum;
                        s.leaves += c.leaves;
                        if c.depth + 1 > s.depth { s.depth = c.depth + 1; }
                    }
                    s
                }
            }
        }
        fn apply(f: fn(Pair<Int>) -> Pair<Int>, p: Pair<Int>) -> Pair<Int> { f(p) }
        fn main() -> Str {
            let p = swap(Pair { a: "x" + "", b: "y" + "" });
            let q = swap(Pair { a: 1, b: 2 });
            let r = Pair { a: 7, ..q };
            let t = Tree::Node([Tree::Leaf(1), Tree::Node([Tree::Leaf(2), Tree::Leaf(3)]), Tree::Leaf(4)]);
            let s = fold(t);
            let g = apply(swap, r);
            let h = apply(|x: Pair<Int>| Pair { a: x.a * 10, b: x.b }, g);
            let mut ps = [Pair { a: 3, b: 0 }, Pair { a: 1, b: 0 }, Pair { a: 2, b: 0 }];
            ps.sort_by(|x: Pair<Int>, y: Pair<Int>| x.a < y.a);
            let order = ps.map(|x: Pair<Int>| x.a.to_str()).join("");
            p.a + p.b + q.a.to_str() + r.a.to_str() + r.b.to_str() + s.sum.to_str() + s.leaves.to_str() + s.depth.to_str() + g.a.to_str() + h.a.to_str() + order
        }"#;
    assert_eq!(value(src), "yx2711042110123");
}

/// C8c2's review programs (2026-11-10), each run both ways: value semantics across copies (a
/// write to one copy, by field, nested field, element, `+=` or `push`, leaves every other
/// copy, element, map value and capture as it was: v01, v02, v04, v16, w10, x03, y06, y08),
/// reference counts across moves, operand order, loops and self-reassignment (v03, w01, y07,
/// y09), and `()` payloads, which `Masks::unit` trusts to be 0 (v07).
#[test]
fn c8c2_review_programs() {
    let cases: [(&str, &str); 13] = [
        // v01_copy_local_then_write
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
struct P { x: Int, y: Int }
struct N { p: P, r: R, o: Option<Str> }
fn main() -> Str {
    let a = R { name: "a" + "", xs: [1, 2], n: 1 };
    let mut b = a;
    b.name = "b" + "";
    b.xs.push(3);
    b.n = 2;
    let mut c = a;
    c.name += "c";
    c.xs[0] = 9;
    let mut n = N { p: P { x: 1, y: 2 }, r: a, o: Some("o" + "") };
    let mut m = n;
    m.p.x = 7;
    m.r.name += "m";
    m.r.xs.push(5);
    m.o = None;
    a.name + a.xs.len().to_str() + a.n.to_str() + "|" + b.name + b.xs.len().to_str() + b.n.to_str() + "|" + c.name + c.xs[0].to_str()
      + "|" + n.p.x.to_str() + n.r.name + n.r.xs.len().to_str() + n.o.unwrap_or("-") + "|" + m.p.x.to_str() + m.r.name + m.r.xs.len().to_str() + m.o.unwrap_or("-")
}"#,
            "a21|b32|ac9|1a2o|7am3-",
        ),
        // v02_copy_into_list_map_capture_call
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn take(r: R) -> Int { r.xs.len() + r.name.len() }
fn keep(r: R) -> R { r }
fn main() -> Str {
    let mut a = R { name: "a" + "", xs: [1], n: 1 };
    let xs = [a];
    let mut m: Map<Str, R> = Map::new();
    m.insert("k", a);
    let f = || a.name + a.xs.len().to_str();
    let t = take(a);
    let k = keep(a);
    a.name += "A";
    a.xs.push(2);
    a.n = 5;
    let o = Some(a);
    a.name = "z" + "";
    a.xs.push(3);
    let got = m.get("k").unwrap_or(R { name: "-", xs: [], n: 0 });
    xs[0].name + xs[0].xs.len().to_str() + "|" + got.name + got.xs.len().to_str() + "|" + f() + "|" + t.to_str() + "|" + k.name + k.xs.len().to_str()
      + "|" + match o { Some(r) => r.name + r.xs.len().to_str(), None => "-" } + "|" + a.name + a.xs.len().to_str() + a.n.to_str()
}"#,
            "a1|a1|a1|2|a1|aA2|z35",
        ),
        // v04_str_field_append_shared
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn main() -> Str {
    let mut a = R { name: "a" + "", xs: [], n: 0 };
    let b = a;
    a.name += "1";
    a.name += a.name;
    let c = a;
    a.name = a.name + "2" + a.name;
    let xs = [a];
    a.name += "3";
    a.name = "p" + a.name;
    b.name + "|" + c.name + "|" + xs[0].name + "|" + a.name
}"#,
            "a|a1a1|a1a12a1a1|pa1a12a1a13",
        ),
        // v16_list_of_structs_places
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
struct H { rs: List<R>, m: Map<Str, R> }
fn main() -> Str {
    let mut rs = [R { name: "a" + "", xs: [1], n: 0 }, R { name: "b" + "", xs: [], n: 1 }];
    let snap = rs;
    rs[0].name += "!";
    rs[0].xs.push(2);
    rs[1].n = 9;
    rs[1] = R { name: "c" + "", ..rs[1] };
    let mut h = H { rs: rs, m: Map::new() };
    let hs = h;
    h.rs[0].xs.push(3);
    h.m.insert("k", rs[0]);
    h.rs.push(snap[1]);
    let got = h.m.get("k").unwrap_or(R { name: "-", xs: [], n: 0 });
    snap[0].name + snap[0].xs.len().to_str() + snap[1].n.to_str() + rs[0].name + rs[0].xs.len().to_str() + rs[1].name + rs[1].n.to_str()
      + h.rs[0].xs.len().to_str() + hs.rs[0].xs.len().to_str() + h.rs.len().to_str() + hs.rs.len().to_str() + got.name + got.xs.len().to_str() + hs.m.len().to_str()
}"#,
            "a11a!2c93232a!20",
        ),
        // w10_deep_places
        (
            r#"struct A { b: B, s: Str }
struct B { c: C, xs: List<Int> }
struct C { d: D, name: Str }
struct D { x: Int, ys: List<Str> }
fn main() -> Str {
    let mut a = A { b: B { c: C { d: D { x: 1, ys: [] }, name: "c" + "" }, xs: [] }, s: "a" + "" };
    let snap = a;
    a.b.c.d.x = 5;
    a.b.c.d.ys.push("y" + "");
    a.b.c.name += "!";
    a.b.xs.push(1);
    a.s += "?";
    let mut b = a.b;
    b.c.d.x += 10;
    let c = b.c;
    let d = c.d;
    a.b.c.d.x += d.x;
    snap.b.c.d.x.to_str() + snap.b.c.d.ys.len().to_str() + snap.b.c.name + snap.b.xs.len().to_str() + snap.s + "|" + a.b.c.d.x.to_str() + a.b.c.d.ys.len().to_str() + a.b.c.name + a.b.xs.len().to_str() + a.s + "|" + b.c.d.x.to_str() + c.d.x.to_str() + d.x.to_str() + d.ys[0]
}"#,
            "10c0a|201c!1a?|151515y",
        ),
        // x03_capture_then_append
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn main() -> Str {
    let mut a = R { name: "a" + "", xs: [1], n: 1 };
    let f = || a.name + a.xs.len().to_str();
    a.name += "b";
    a.xs.push(2);
    let g = || a.name;
    a.name += a.name;
    a.name += "c";
    let xs = [a];
    a.name += "d";
    let h = |s: Str| { let mut c = a; c.name += s; c.name += c.name; c.name };
    a.name += "e";
    f() + "|" + g() + "|" + xs[0].name + "|" + h("h" + "") + "|" + a.name + a.xs.len().to_str()
}"#,
            "a1|ab|ababc|ababcdhababcdh|ababcde2",
        ),
        // y06_big_small_boundary
        (
            r#"struct Small { xs: List<Int>, name: Str }
struct Inner { x: Int, s: Str }
struct Big { a: Small, b: Small, inner: Inner, e: Int, f: Str }
struct Wrap { big: Big, small: Small }
fn main() -> Str {
    let s = Small { xs: [1], name: "s" + "" };
    let big = Big { a: s, b: s, inner: Inner { x: 1, s: "i" + "" }, e: 0, f: "f" + "" };
    let mut w = Wrap { big: big, small: s };
    let snap = w;
    w.big.a.xs.push(2);
    w.big.b.name += "b";
    w.big.inner.x = 7;
    w.big.inner.s += "!";
    w.big.e += 1;
    w.big.f = w.big.f + w.big.inner.s;
    w.small.xs.push(3);
    w.small.name = w.big.a.name + w.big.b.name;
    let mut b2 = w.big;
    b2.a.xs.push(4);
    b2.e += 10;
    snap.big.a.xs.len().to_str() + snap.big.b.name + snap.big.inner.x.to_str() + snap.big.e.to_str() + snap.small.xs.len().to_str() + "|"
      + w.big.a.xs.len().to_str() + w.big.b.name + w.big.inner.x.to_str() + w.big.inner.s + w.big.e.to_str() + w.big.f + w.small.xs.len().to_str() + w.small.name + "|"
      + b2.a.xs.len().to_str() + b2.e.to_str() + s.xs.len().to_str() + s.name
}"#,
            "1s101|2sb7i!1fi!2ssb|3111s",
        ),
        // y08_generic_nested_pairs
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
struct Pair<T> { a: T, b: T }
fn swap<T>(p: Pair<T>) -> Pair<T> { Pair { a: p.b, b: p.a } }
fn main() -> Str {
    let r = R { name: "r" + "", xs: [1], n: 1 };
    let q = R { name: "q" + "", xs: [], n: 2 };
    let pp = Pair { a: Pair { a: r, b: q }, b: Pair { a: q, b: r } };
    let sw = swap(pp);
    let mut ps = [Pair { a: r, b: q }, Pair { a: q, b: r }];
    ps[0].a.name += "x";
    ps[0].a.xs.push(5);
    ps[1] = swap(ps[1]);
    let op: Option<Pair<R>> = Some(ps[0]);
    let mut inner = sw.a;
    inner.b.name += "y";
    pp.a.a.name + sw.a.a.name + sw.b.b.name + ps[0].a.name + ps[0].a.xs.len().to_str() + ps[1].a.name + match op { Some(p) => p.a.name + p.b.name, None => "-" } + inner.b.name + sw.a.b.name + r.name + r.xs.len().to_str()
}"#,
            "rqqrx2rrxqryrr1",
        ),
        // v03_moves_then_reread
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn two(a: Str, b: Str) -> Str { a + b }
fn main() -> Str {
    let s = R { name: "s" + "", xs: [1, 2, 3], n: 0 };
    let d = two(s.name, s.name) + s.xs.len().to_str();
    let t = R { name: "t" + "", xs: [], n: 1 };
    let mut out = "";
    for i in 0..3 {
        out = out + t.name + i.to_str();
    }
    let u = R { name: "u" + "", xs: [4], n: 2 };
    let v = if u.n > 1 { u.name } else { "no" + "" };
    let w = R { name: "w" + "", xs: [5], n: 3 };
    let ws = [w.name, w.name + "2"];
    let x = R { name: "x" + "", xs: [6], n: 4 };
    let y = R { name: x.name, xs: x.xs, n: x.n };
    d + out + v + ws.join(",") + y.name + y.xs.len().to_str()
}"#,
            "ss3t0t1t2uw,w2x1",
        ),
        // w01_operand_order_moves
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn g(a: R, b: R) -> Str { a.name + b.name + a.xs.len().to_str() + b.xs.len().to_str() }
fn h(s: Str, r: R) -> Str { s + r.name }
fn k(r: R, s: Str) -> Str { r.name + s }
fn main() -> Str {
    let s = R { name: "s" + "", xs: [1], n: 0 };
    let a = g(s, s);
    let t = R { name: "t" + "", xs: [1, 2], n: 0 };
    let b = h(t.name, t);
    let u = R { name: "u" + "", xs: [1, 2, 3], n: 0 };
    let c = k(u, u.name);
    let v = R { name: "v" + "", xs: [], n: 0 };
    let d = [v.name, v.name, g(v, v)];
    let w = R { name: "w" + "", xs: [], n: 0 };
    let e = [w, w, R { name: "x", ..w }];
    a + b + c + d.join("") + e.len().to_str() + e[2].name
}"#,
            "ss11ttuuvvvv003x",
        ),
        // y07_moves_in_loops
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
fn consume(r: R) -> Str { let l = [r]; l[0].name }
fn main() -> Str {
    let r = R { name: "r" + "", xs: [1], n: 0 };
    let mut out = "";
    for i in 0..3 { if i == 2 { out = out + consume(r); } else { out = out + r.name; } }
    let s = R { name: "s" + "", xs: [], n: 0 };
    loop { let x = s.name; out = out + x; break; }
    let t = R { name: "t" + "", xs: [], n: 0 };
    let mut i = 0;
    while i < 2 { let u = R { name: t.name + i.to_str(), ..t }; out = out + consume(u); i += 1; }
    let v = R { name: "v" + "", xs: [], n: 0 };
    for q in [v, v] { out = out + consume(q) + q.name; }
    out + r.name + s.name + t.name + v.name
}"#,
            "rrrst0t1vvvvrstv",
        ),
        // y09_loop_self_reassign
        (
            r#"struct R { name: Str, xs: List<Int>, n: Int }
struct N { r: R, o: Option<Str>, s: Str }
fn main() -> Str {
    let mut s = R { name: "s" + "", xs: [0], n: 0 };
    let mut out = "";
    for i in 0..3 { let x = s.name; s = R { name: x + "a", xs: s.xs, n: i }; s.xs.push(i); out = out + x; }
    for i in 0..3 { s = R { name: s.name + "b", xs: s.xs, n: s.n + 1 }; }
    let mut n = N { r: s, o: Some("o" + ""), s: "n" + "" };
    for i in 0..2 { n = N { r: R { name: n.r.name + "c", ..n.r }, o: n.o, s: n.s + n.r.name.len().to_str() }; n.r.xs.push(9); }
    let mut t = s;
    let mut i = 0;
    while i < 3 { let keep = t; t = R { name: keep.name + t.name, xs: keep.xs, n: t.n }; if i == 1 { t = keep; } i += 1; }
    out + s.name + s.xs.len().to_str() + s.n.to_str() + n.r.name + n.r.xs.len().to_str() + n.o.unwrap_or("-") + n.s + t.name.len().to_str() + t.xs.len().to_str()
}"#,
            "ssasaasaaabbb45saaabbbcc6on78284",
        ),
        // v07_unit_payloads
        (
            r#"enum E { A(()), B(Str), C(Int) }
enum F { U(()), S(Str) }
fn f(i: Int) -> Result<(), Str> { if i == 0 { Ok(()) } else { Err("e" + i.to_str()) } }
fn g(i: Int) -> Result<Str, ()> { if i == 0 { Err(()) } else { Ok("g" + i.to_str()) } }
fn h(i: Int) -> Option<()> { if i == 0 { None } else { Some(()) } }
fn e(i: Int) -> E { if i == 0 { E::A(()) } else if i == 1 { E::B("b" + "") } else { E::C(i) } }
fn k(i: Int) -> F { if i == 0 { F::U(()) } else { F::S("s" + "") } }
fn thru(i: Int) -> Result<Int, Str> { let u = f(i)?; Ok(1) }
fn main() -> Str {
    let mut out = "";
    for i in 0..3 {
        out = out + match f(i) { Ok(u) => "ok", Err(s) => s };
        out = out + g(i).unwrap_or("-");
        out = out + match h(i) { Some(u) => "u", None => "n" };
        out = out + match e(i) { E::A(u) => "A", E::B(s) => s, E::C(n) => n.to_str() };
        out = out + match k(i) { F::U(u) => "U", F::S(s) => s };
        out = out + thru(i).unwrap_or(-1).to_str();
    }
    let a = e(0); let b = a; let c = e(1); let d = c;
    let xs = [a, b, c, d, e(2)];
    let eq = if a == b && c == d && a != c && f(0) == f(0) && g(0) == g(0) && g(1) != g(2) && h(0) == h(0) && h(1) == h(1) { "eq" } else { "ne" };
    let ks = [k(0), k(1), k(0)];
    let mut m: Map<Str, Result<Str, ()>> = Map::new();
    m.insert("x", g(0)); m.insert("y", g(1));
    out + eq + xs.len().to_str() + ks.len().to_str() + m.get("x").unwrap_or(Ok("?" + "")).unwrap_or("E") + m.get("y").unwrap_or(Err(())).unwrap_or("E")
}"#,
            "ok-nAU1e1g1ubs-1e2g2u2s-1eq53Eg1",
        ),
    ];
    for (src, want) in cases {
        assert_eq!(value(src), want, "{src}");
    }
}
