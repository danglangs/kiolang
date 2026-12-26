//! L64: `List.repeat` compiled agrees with the interpreter, on plain and counted elements and
//! its errors, and costs a bulk copy (8 fuel a slot) for `Int` elements.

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

/// `Int`, `Str`, `List<Str>` and struct elements; `n` 0 and 1; an empty receiver; copies then
/// changed apart from the receiver and from each other.
const PROGRAM: &str = r#"
struct P { name: Str, tags: List<Str> }
struct R { a: List<Int>, b: List<Int>, zero: List<Str>, one: List<Str>, empty: List<Int>, strs: List<Str>,
           lists: List<List<Str>>, keep: List<List<Str>>, ps: List<P>, again: List<P> }
fn words(n: Int) -> List<Str> {
    let mut out: List<Str> = [];
    for i in 0..n { out.push("w" + i.to_str()); }
    out
}
fn main() -> R {
    let keep = [words(1), words(2)];
    let mut lists = keep.repeat(3);
    lists[0].push("z");
    lists[5][1] = "y";
    let mut ps = [P { name: "p".repeat(2), tags: words(1) }].repeat(2);
    ps[1].tags.push("u");
    let again = ps.repeat(2);
    ps[0].name = "q";
    let e: List<Int> = [];
    let strs = words(2).repeat(2);
    R { a: [0].repeat(3), b: [1, 2].repeat(2), zero: words(3).repeat(0), one: words(1).repeat(1),
        empty: e.repeat(7), strs: strs.repeat(1), lists: lists, keep: keep, ps: ps, again: again }
}
"#;

#[test]
fn agrees_with_the_interpreter() {
    let (c, _) = compiled(PROGRAM);
    assert_eq!(c, interpreted(PROGRAM));
    let v = c.unwrap();
    assert!(
        v.contains(r#"a: [0, 0, 0], b: [1, 2, 1, 2], zero: [], one: ["w0"], empty: []"#),
        "{v}"
    );
    assert!(
        v.contains(r#"lists: [["w0", "z"], ["w0", "w1"], ["w0"], ["w0", "w1"], ["w0"], ["w0", "y"]], keep: [["w0"], ["w0", "w1"]]"#),
        "{v}"
    );
    assert!(
        v.contains(r#"ps: [P { name: "q", tags: ["w0"] }, P { name: "pp", tags: ["w0", "u"] }]"#),
        "{v}"
    );
}

#[test]
fn errors_agree() {
    let size = "List.repeat(134217728): the result would be over 268435455 elements";
    for (src, msg) in [
        (
            "fn main() -> List<Str> { [\"a\"].repeat(-1) }",
            "List.repeat(-1): the count must be 0 or more",
        ),
        ("fn main() -> List<Int> { [1, 2].repeat(134217728) }", size),
    ] {
        let (c, _) = compiled(src);
        assert_eq!(c, interpreted(src), "{src}");
        let (m, a, b) = c.unwrap_err();
        assert_eq!((m.as_str(), &src[a..b]), (msg, &src[25..src.len() - 2]), "{src}");
    }
}

/// The fuel `main` uses building `n` elements of `elem` (`0` or `"w"`) by `repeat`, or with
/// the `extend`-doubling it replaces.
fn fuel(how: &str, elem: &str, n: usize) -> u64 {
    let body = match how {
        "repeat" => format!("let xs = [{elem}].repeat(n); xs.len()"),
        _ => format!("let mut xs = [{elem}]; while xs.len() * 2 <= n {{ xs.extend(xs); }} xs.len()"),
    };
    let src = format!("fn main() -> Int {{ let n = {n}; {body} }}");
    let (r, fuel) = compiled(&src);
    assert_eq!(r, interpreted(&src), "{src}");
    fuel
}

/// Measured (fuel an element, the list freed): `Int` by `repeat` 8 (`memory.copy`, a fuel a
/// byte), by `extend` doubling 24; `Str` 46 and 61 (each copy's count raised, then dropped).
#[test]
fn fuel_per_element() {
    for (elem, max) in [("0", 10.0), ("\"w\"", 50.0)] {
        let per = |how: &str| (fuel(how, elem, 1 << 16) - fuel(how, elem, 1)) as f64 / f64::from(1 << 16);
        let (repeat, doubling) = (per("repeat"), per("doubling"));
        eprintln!("{elem}: repeat {repeat}, extend doubling {doubling}");
        assert!(repeat < max && repeat < doubling, "{elem}");
    }
}
