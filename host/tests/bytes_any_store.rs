//! L51: `Bytes.any`/`all` and `b[i] = v`, compiled and interpreted, which must agree, errors
//! at the same span.

use kio_host::{Interp, Kio, Limits};

type Run = Result<String, (String, String)>;

fn run(src: &str, compiled: bool) -> Run {
    let out = if compiled {
        Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap()
    } else {
        Interp::new(Limits::default()).unwrap().run(src, vec![]).unwrap()
    };
    out.map(|o| o.value).map_err(|d| {
        let at = src[d[0].start as usize..d[0].end as usize].to_string();
        (d[0].message.clone(), at)
    })
}

fn both(src: &str) -> Run {
    let c = run(src, true);
    assert_eq!(c, run(src, false), "compiled vs interpreted: {src}");
    c
}

fn value(src: &str) -> String {
    both(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))
}

/// The error and the text at its span, of `main`'s body `body`.
fn error(body: &str) -> (String, String) {
    let src = format!("fn main() {{ let z = 0; let mut b = \"abc\".to_bytes(); {body} }}");
    both(&src).unwrap_err()
}

#[test]
fn any_and_all() {
    let src = r#"fn big(x: Int) -> Bool { x > 127 }
        fn b(x: Bool) -> Str { if x { "t" } else { "f" } }
        fn main() -> Str {
            let e = "".to_bytes();
            let s = "a\u{ff}".to_bytes();
            let k = 97;
            let f = |x: Int| x == k;
            let g = big;
            b(e.any(|x| true)) + b(e.all(|x| false))
                + b(s.any(|x| x == k)) + b(s.all(|x| x == k))
                + b(s.any(f)) + b(s.all(g)) + b(s.any(big)) + b(s.all(|x| x >= 0 && x <= 255))
                + b("zz".to_bytes().any(f))
        }"#;
    assert_eq!(value(src), "fttftfttf");
}

#[test]
fn any_and_all_stop_at_the_deciding_byte() {
    // `10 / (x - 98)` divides by zero at `b`, after `a` decides.
    let p = |m: &str, x: &str| format!("fn main() -> Bool {{ \"{x}\".to_bytes().{m}(|x| 10 / (x - 98) < 0) }}");
    assert_eq!(value(&p("any", "ab")), "true");
    assert_eq!(value(&p("all", "cb")), "false");
    let src = p("all", "ab");
    assert_eq!(both(&src).unwrap_err().0, "division by zero");
}

#[test]
fn byte_stores() {
    let src = r#"struct S { b: Bytes, n: Int }
        struct T { s: S }
        fn main() -> Str {
            let mut b = "abc".to_bytes();
            b[0] = 65;
            b[2] += 1;
            b[1] -= 32;
            let mut c = b;
            c[0] = 0;
            let mut xs = [b, "xyz".to_bytes()];
            let ys = xs;
            xs[1][0] = 88;
            let mut s = S { b: "pq".to_bytes(), n: 1 };
            let s2 = s;
            s.b[1] = 255;
            let mut t = T { s: S { b: "uv".to_bytes(), n: 2 } };
            t.s.b[0] -= 1;
            let mut l = "".to_bytes();
            for x in b { l.push(x); b[0] = x; }
            b.to_str() + c[0].to_str() + xs[1].to_str() + ys[1].to_str() + s.b[1].to_str()
                + s2.b[1].to_str() + t.s.b.to_str() + l.to_str()
        }"#;
    assert_eq!(value(src), "dBd0Xyzxyz255113tvABd");
}

#[test]
fn byte_store_errors() {
    let oob = |i: &str| (format!("index {i} out of bounds for length 3"), String::new());
    let at = |(m, a): (String, String), s: &str| (m, a.replace(s, ""));
    assert_eq!(at(error("b[3] = 1;"), "b[3]"), oob("3"));
    assert_eq!(at(error("b[0 - 1] = 1;"), "b[0 - 1]"), oob("-1"));
    assert_eq!(at(error("b[3] = 300;"), "b[3]"), oob("3"));
    assert_eq!(at(error("b[3] += 1;"), "b[3]"), oob("3"));
    let range = |v: &str, stmt: &str| (format!("byte {v} out of range 0..=255"), stmt.to_string());
    assert_eq!(error("b[0] = 256;"), range("256", "b[0] = 256;"));
    assert_eq!(error("b[0] = 0 - 1;"), range("-1", "b[0] = 0 - 1;"));
    assert_eq!(error("b[2] += 157;"), range("256", "b[2] += 157;"));
    assert_eq!(error("b[0] -= 98;"), range("-1", "b[0] -= 98;"));
    let max = "b[0] += 9223372036854775807;";
    assert_eq!(error(max), ("Int overflow".to_string(), max.to_string()));
    // The value runs before the bounds check, as for a list.
    assert_eq!(error("b[5] = 1 / z;").0, "division by zero");
    // A failed store changes nothing: the error stops the run, so only a copy could show it.
    let src = r#"fn main() -> Str { let b = "abc".to_bytes(); let mut c = b; c[0] = 120; b.to_str() + c.to_str() }"#;
    assert_eq!(value(src), "abcxbc");
}
