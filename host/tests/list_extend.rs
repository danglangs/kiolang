//! L42: `List.extend` compiled agrees with the interpreter, on the shared and the moved path,
//! and costs fuel per element appended, below a `push` loop's.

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

/// A temporary argument (moved), a local and a field (shared), the place itself, a place
/// inside a list of structs; afterwards the source and the target change apart.
const PROGRAM: &str = r#"
struct Doc { items: List<Str> }
struct R { a: List<Int>, d: List<Int>, docs: List<Doc>, keep: List<Doc>, src: List<Str>, dst: List<Str>,
           nested: List<List<Str>>, inner: List<Str> }
fn words(n: Int) -> List<Str> {
    let mut out: List<Str> = [];
    for i in 0..n { out.push("w" + i.to_str()); }
    out
}
fn main() -> R {
    let mut a = [1];
    a.extend([2, 3]);
    a.extend([]);
    let mut d = [1, 2];
    d.extend(d);
    let mut docs = [Doc { items: ["x"] }, Doc { items: words(2) }];
    let keep = docs;
    docs[0].items.extend(docs[1].items);
    docs[1].items.extend(docs[1].items);
    docs[0].items.extend(words(3));
    let mut src = ["s".repeat(2)];
    let mut dst = ["d"];
    dst.extend(src);
    src.push("t");
    dst[1] = "z";
    let mut nested = [words(1)];
    let inner = nested[0];
    nested.extend([inner, words(2)]);
    nested[1].push("pushed");
    R { a: a, d: d, docs: docs, keep: keep, src: src, dst: dst, nested: nested, inner: inner }
}
"#;

#[test]
fn agrees_with_the_interpreter() {
    let (c, _) = compiled(PROGRAM);
    assert_eq!(c, interpreted(PROGRAM));
    let v = c.unwrap();
    assert!(v.contains(r#"items: ["x", "w0", "w1", "w0", "w1", "w2"]"#), "{v}");
    assert!(v.contains(r#"src: ["ss", "t"], dst: ["d", "z"]"#), "{v}");
    assert!(
        v.contains(r#"nested: [["w0"], ["w0", "pushed"], ["w0", "w1"]], inner: ["w0"]"#),
        "{v}"
    );
}

/// The fuel `main` uses appending `n` elements of `elem` (`Int` or `Str`) by `extend` from a
/// list the caller keeps (shared), by `extend` from a temporary (moved), or by a `push` loop.
fn fuel(how: &str, elem: &str, n: usize) -> u64 {
    let make = match elem {
        "Int" => "let mut ys: List<Int> = []; for i in 0..n { ys.push(i); } ys",
        _ => "let mut ys: List<Str> = []; for i in 0..n { ys.push(\"w\"); } ys",
    };
    let body = match how {
        "shared" => "let ys = make(n); xs.extend(ys); xs.len() + ys.len()",
        "moved" => "xs.extend(make(n)); xs.len()",
        "make" => "let ys = make(n); xs.len() + ys.len()",
        _ => "let ys = make(n); for y in ys { xs.push(y); } xs.len() + ys.len()",
    };
    let src = format!(
        "fn make(n: Int) -> List<{elem}> {{ {make} }}\nfn main() -> Int {{ let n = {n}; let mut xs: List<{elem}> = []; {body} }}"
    );
    let (r, fuel) = compiled(&src);
    assert_eq!(r, interpreted(&src), "{src}");
    fuel
}

/// Measured (fuel an element, building the list subtracted): `Int` 8 either way (a copy of the
/// slots), `Str` 8 moved and 46 shared (each count raised, then dropped with the list), a
/// `push` loop 65 and 110.
#[test]
fn fuel_per_element() {
    for (elem, shared_max) in [("Int", 10.0), ("Str", 50.0)] {
        let per = |how: &str| (fuel(how, elem, 10_000) - fuel(how, elem, 0)) as f64 / 10_000.0;
        let make = per("make");
        let (shared, moved, push) = (per("shared") - make, per("moved") - make, per("push") - make);
        eprintln!("{elem}: shared {shared}, moved {moved}, push loop {push}");
        assert!(moved < 10.0 && shared < shared_max && shared < push / 2.0, "{elem}");
    }
}
