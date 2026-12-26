//! L65: `Bytes.extend_back` compiled agrees with the interpreter, on fixed and random copies and
//! its errors, and costs less than the slice and `push`-loop forms it replaces.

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

/// `dist` 1, `dist < len`, `dist == len`, `dist > len`, `len` 0; a shared receiver (copied
/// first), a field in a list, and growth past the capacity.
const PROGRAM: &str = r#"
struct B { b: List<Bytes> }
fn main() -> List<Str> {
    let mut run = "xa".to_bytes();
    run.extend_back(1, 5);
    let mut lt = "abc".to_bytes();
    let keep = lt;
    lt.extend_back(2, 7);
    let mut eq = "abc".to_bytes();
    eq.extend_back(3, 3);
    let mut gt = "abcdef".to_bytes();
    gt.extend_back(5, 2);
    let mut zero = "ab".to_bytes();
    zero.extend_back(2, 0);
    let mut n = B { b: ["12".to_bytes()] };
    n.b[0].extend_back(2, 3);
    let mut big = "abc".to_bytes();
    let mut i = 0;
    while i < 20 { big.extend_back(3, 7 * i); big.push(i); i += 1; }
    [run.to_str(), lt.to_str(), keep.to_str(), eq.to_str(), gt.to_str(), zero.to_str(), n.b[0].to_str(),
     big.len().to_str(), big.sha256().to_hex()]
}
"#;

#[test]
fn agrees_with_the_interpreter() {
    let (c, _) = compiled(PROGRAM);
    assert_eq!(c, interpreted(PROGRAM));
    let v = c.unwrap();
    assert!(
        v.starts_with(r#"["xaaaaaa", "abcbcbcbcb", "abc", "abcabc", "abcdefbc", "ab", "12121", "1353""#),
        "{v}"
    );
}

#[test]
fn errors_agree() {
    let range = "the distance must be 1 to the length and the count 0 or more";
    for (src, msg) in [
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(0, 1); }",
            format!("extend_back(0, 1) on length 2: {range}"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(3, 1); }",
            format!("extend_back(3, 1) on length 2: {range}"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(1, -1); }",
            format!("extend_back(1, -1) on length 2: {range}"),
        ),
        (
            "fn main() { let mut b = \"\".to_bytes(); b.extend_back(1, 0); }",
            format!("extend_back(1, 0) on length 0: {range}"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(1, 2147483623); }",
            "extend_back(1, 2147483623) on length 2: the result would be over 2147483624 bytes".to_string(),
        ),
    ] {
        let (c, _) = compiled(src);
        assert_eq!(c, interpreted(src), "{src}");
        let (m, a, b) = c.unwrap_err();
        let at = &src[src.find("b.extend_back").unwrap()..src.rfind(';').unwrap()];
        assert_eq!((m.as_str(), &src[a..b]), (msg.as_str(), at), "{src}");
    }
}

/// Random copies (a seeded xorshift), each program's result compared both ways; a copy may
/// overlap, be empty, or fail.
#[test]
fn random_copies_agree() {
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    for _ in 0..20 {
        let mut body = String::from("let mut b = \"\".to_bytes();\n");
        let mut len = 0;
        for _ in 0..next(6) + 1 {
            body += &format!("b.push({});\n", next(256));
            len += 1;
        }
        for _ in 0..40 {
            let (dist, n) = match next(20) {
                // Now and then out of range: the program stops there.
                0 => (len + 1, 1),
                _ => (next(len.min(300)) + 1, next(270)),
            };
            body += &format!("b.extend_back({dist}, {n});\nb.push({});\n", next(256));
            len += n + 1;
        }
        let src = format!("fn main() -> Str {{\n{body}b.sha256().to_hex() + \" \" + b.len().to_str()\n}}");
        let (c, _) = compiled(&src);
        assert_eq!(c, interpreted(&src), "{src}");
    }
}

/// The fuel a copy of `len` bytes from `dist` back costs, by `how`, appended to one buffer
/// `rounds` times (the loop alone subtracted; growth amortized alike for every form).
fn fuel(how: &str, dist: usize, len: usize) -> f64 {
    let copy = match how {
        "extend_back" => format!("b.extend_back({dist}, {len});"),
        "slice" => format!("let f = b.len() - {dist}; b.extend(b.slice(f, f + {len}));"),
        "loop" => format!("let f = b.len() - {dist}; for k in f..f + {len} {{ b.push(b[k]); }}"),
        _ => String::new(),
    };
    let rounds = 1000;
    let src = format!(
        "fn main() -> Int {{ let mut b = \"x\".repeat(300).to_bytes(); let mut r = 0;
         while r < {rounds} {{ {copy} r += 1; }} b.len() }}"
    );
    let (c, fuel) = compiled(&src);
    assert_eq!(c, interpreted(&src), "{src}");
    fuel as f64 / rounds as f64
}

/// Measured (fuel a copy; overlapping is `dist` 2): see the L65 entry in docs/lang-todo.md.
#[test]
fn cheaper_than_slice_and_loop() {
    for len in [3, 8, 64, 258] {
        let base = fuel("none", 1, len);
        let per = |how: &str, dist: usize| fuel(how, dist, len) - base;
        let (back, slice, lp) = (per("extend_back", len), per("slice", len), per("loop", len));
        let (back2, lp2) = (per("extend_back", 2), per("loop", 2));
        eprintln!("len {len}: apart: extend_back {back}, slice {slice}, loop {lp}; overlapping: extend_back {back2}, loop {lp2}");
        assert!(back < slice && back < lp && back2 < lp2, "len {len}");
    }
}
