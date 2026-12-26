//! P33: `xs[i] = v`, `+=` and `-=` on a `List` of `Int`, `Float` or `Bool` store inline, the
//! bounds checked in place. Compiled agrees with the interpreter on random stores, including
//! out-of-bounds indexes and aliased lists, and the inline store costs less than before.

use kio_host::{Interp, Kio, Limits};

type Run = Result<String, (String, usize, usize)>;

fn compiled(src: &str) -> (Run, u64) {
    let mut kio = Kio::new(Limits::default()).unwrap();
    let r = match kio.run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    };
    (r, kio.used().map_or(0, |u| u.fuel))
}

fn interpreted(src: &str) -> Run {
    match Interp::new(Limits::default()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

fn xorshift(seed: u64) -> impl FnMut(u64) -> u64 {
    let mut x = seed;
    move |n| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    }
}

/// Out-of-bounds stores of each element type, and an index error before an overflow: the
/// message and the span of the index's place, as the interpreter gives them.
#[test]
fn errors_agree() {
    let max = "9223372036854775807";
    for (ty, list, stmt, msg, span) in [
        (
            "Int",
            "[1, 2, 3]",
            "xs[3] = 9;",
            "index 3 out of bounds for length 3",
            "xs[3]",
        ),
        (
            "Int",
            "[1, 2, 3]",
            "xs[-1] = 9;",
            "index -1 out of bounds for length 3",
            "xs[-1]",
        ),
        (
            "Int",
            "[1, 2, 3]",
            "xs[k] += 1;",
            "index 9223372036854775807 out of bounds for length 3",
            "xs[k]",
        ),
        ("Int", "[1, 2, 3]", "xs[0 - k - 1] -= 1;", "", ""),
        (
            "Int",
            "[1, 2, 3]",
            "xs[5] += k;",
            "index 5 out of bounds for length 3",
            "xs[5]",
        ),
        ("Int", "[1, 2, k]", "xs[2] += k;", "", ""),
        (
            "Float",
            "[1.0]",
            "xs[1] = 2.0;",
            "index 1 out of bounds for length 1",
            "xs[1]",
        ),
        (
            "Float",
            "[1.0]",
            "xs[1] += 2.0;",
            "index 1 out of bounds for length 1",
            "xs[1]",
        ),
        (
            "Bool",
            "[]",
            "xs[0] = true;",
            "index 0 out of bounds for length 0",
            "xs[0]",
        ),
    ] {
        let src = format!("fn main() -> List<{ty}> {{ let k = {max}; let mut xs: List<{ty}> = {list}; {stmt} xs }}");
        let (c, _) = compiled(&src);
        assert_eq!(c, interpreted(&src), "{src}");
        let (got, a, b) = c.unwrap_err();
        if !msg.is_empty() {
            assert!(got.contains(msg), "{src}: {got}");
            assert_eq!(&src[a..b], span, "{src}");
        }
    }
}

/// Random programs (a seeded xorshift) of stores, `+=` and `-=` on `List<Int>`, `List<Float>`,
/// `List<Bool>` and a `List<List<Int>>`, with aliases taken now and then (`let ys = xs;` must
/// keep its value), indexes mostly in bounds and sometimes just outside or near `i64::MAX`;
/// each program's value compared both ways, a program stopping at its first error.
#[test]
fn random_stores_agree() {
    let mut next = xorshift(0x9e37_79b9_7f4a_7c15);
    let (mut values, mut errors) = (0, 0);
    for _ in 0..80 {
        let len = next(6) + 1;
        let mut body = String::from("let mut xs: List<Int> = [];\nlet mut fs: List<Float> = [];\n");
        body += "let mut bs: List<Bool> = [];\nlet mut ns: List<List<Int>> = [];\n";
        for _ in 0..len {
            body += &format!(
                "xs.push({}); fs.push({}.5); bs.push({});\n",
                next(20),
                next(9),
                next(2) == 0
            );
            body += "ns.push([0, 1, 2]);\n";
        }
        body += "let mut keep: List<List<Int>> = [];\nlet mut keepf: List<List<Float>> = [];\n";
        body += "let mut keepn: List<List<List<Int>>> = [];\n";
        for _ in 0..12 {
            let i = match next(100) {
                0 => -1,
                1 => len as i64 + next(2) as i64,
                2 => i64::MAX - next(2) as i64,
                _ => next(len) as i64,
            };
            let at = if next(4) == 0 {
                format!("let i = {i}; ")
            } else {
                String::new()
            };
            let ix = if at.is_empty() { i.to_string() } else { "i".into() };
            body += &match next(9) {
                0 => format!("{{ {at}xs[{ix}] = {}; }}\n", next(50)),
                1 => format!("{{ {at}xs[{ix}] += {}; }}\n", next(50)),
                2 => format!("{{ {at}xs[{ix}] -= {}; }}\n", next(50)),
                3 => format!("{{ {at}fs[{ix}] += {}.25; }}\n", next(9)),
                4 => format!("{{ {at}bs[{ix}] = {}; }}\n", next(2) == 0),
                5 => format!("{{ {at}ns[{ix}][{}] += 7; }}\n", next(4)),
                6 => "keep.push(xs);\n".into(),
                7 => "keepf.push(fs);\n".into(),
                _ => "keepn.push(ns);\n".into(),
            };
        }
        let src = format!(
            "struct R {{ a: List<List<Int>>, b: List<List<Float>>, c: List<Bool>, d: List<List<List<Int>>> }}\n\
             fn main() -> R {{\n{body}\
             keep.push(xs); keepf.push(fs); keepn.push(ns);\nR {{ a: keep, b: keepf, c: bs, d: keepn }}\n}}"
        );
        let (c, _) = compiled(&src);
        assert_eq!(c, interpreted(&src), "{src}");
        match c {
            Ok(_) => values += 1,
            Err(_) => errors += 1,
        }
    }
    eprintln!("{values} values, {errors} errors");
    assert!(values > 10 && errors > 10, "{values} values, {errors} errors");
}

/// `let ys = xs; xs[i] = v` copies `xs` first and leaves `ys` as it was, also in a loop and
/// through a struct field.
#[test]
fn aliases_unchanged() {
    let src = "struct S { xs: List<Int> }
    fn main() -> List<List<Int>> {
        let mut xs = [1, 2, 3];
        let ys = xs;
        xs[0] = 10;
        let mut s = S { xs: ys };
        let zs = s.xs;
        for i in 0..3 { s.xs[i] += i; }
        [xs, ys, s.xs, zs]
    }";
    let (c, _) = compiled(src);
    assert_eq!(c, interpreted(src));
    assert_eq!(c.unwrap(), "[[10, 2, 3], [1, 2, 3], [1, 3, 5], [1, 2, 3]]");
}

/// Fuel of one store in a loop of 1,000 (the loop alone subtracted).
fn fuel(decl: &str, store: &str) -> f64 {
    let rounds = 1000;
    let src = format!(
        "fn main() -> Int {{ {decl} let mut r = 0;
         while r < {rounds} {{ let i = r % 100; {store} r += 1; }} xs.len() }}"
    );
    let (c, fuel) = compiled(&src);
    assert_eq!(c, interpreted(&src), "{src}");
    fuel as f64 / rounds as f64
}

/// Measured: see the P33 entry in docs/compiler-todo.md. Each non-counted store is at least 10
/// fuel cheaper than before P33 (the runtime call); the counted store is unchanged.
#[test]
fn store_costs() {
    let ints = "let mut xs: List<Int> = []; for k in 0..100 { xs.push(k); }";
    let base = fuel(ints, "");
    let read = fuel(ints, "let s = xs[i];") - base;
    let mut costs = Vec::new();
    // Before P33: 44, 60, 45, 45, 65.
    for (decl, store, before) in [
        (ints, "xs[i] = r;", 44.0),
        (ints, "xs[i] += 1;", 60.0),
        (
            "let mut xs: List<Float> = []; for k in 0..100 { xs.push(0.5); }",
            "xs[i] = 1.5;",
            45.0,
        ),
        (
            "let mut xs: List<Bool> = []; for k in 0..100 { xs.push(false); }",
            "xs[i] = true;",
            45.0,
        ),
    ] {
        costs.push((store, before, fuel(decl, store) - base));
    }
    let strs = "let mut xs: List<Str> = []; for k in 0..100 { xs.push(\"a\"); }";
    let counted = fuel(strs, "xs[i] = \"b\";") - base;
    eprintln!("read {read}; counted {counted}; {costs:?}");
    for (store, before, c) in costs {
        assert!(c <= before - 10.0, "{store}: {c} against {before} before");
    }
    assert!(counted > 60.0, "a counted store keeps the runtime call: {counted}");
}
