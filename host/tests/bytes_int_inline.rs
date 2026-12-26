//! P32: `le_int`/`be_int` with a constant count load inline, and `extend_back` copies inline
//! when the capacity suffices. Compiled agrees with the interpreter on random reads, including
//! every error (message and span), and the inline read costs less than four indexed loads.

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

/// Each error once, inline (a constant count) and through the runtime (a count in a local or
/// out of 1 to 8): the message and the span of the call.
#[test]
fn errors_agree() {
    for m in ["le_int", "be_int"] {
        let oob = |at: &str, n: u32| {
            format!("Bytes.{m}({at}, {n}): out of bounds for length 5; check `at + n <= len()` first")
        };
        let count = |at: &str, n: u32| format!("Bytes.{m}({at}, {n}): the byte count must be 1 to 8");
        let max = "9223372036854775807";
        for (at, n, msg) in [
            ("-1", "4", oob("-1", 4)),
            ("2", "4", oob("2", 4)),
            ("5", "1", oob("5", 1)),
            ("-9223372036854775807 - 1", "8", oob("-9223372036854775808", 8)),
            (max, "2", oob(max, 2)),
            // `len - n - at` would wrap here: the check must not subtract `at`.
            (max, "8", oob(max, 8)),
            ("9223372036854775806", "7", oob("9223372036854775806", 7)),
            ("0", "0", count("0", 0)),
            ("9", "9", count("9", 9)),
            ("0", "k", count("0", 9)),
        ] {
            let src = format!("fn main() -> Int {{ let k = 9; let b = \"abcde\".to_bytes(); b.{m}({at}, {n}) }}");
            let (c, _) = compiled(&src);
            assert_eq!(c, interpreted(&src), "{src}");
            let (got, a, b) = c.unwrap_err();
            assert_eq!(got, msg, "{src}");
            assert_eq!(&src[a..b], format!("b.{m}({at}, {n})"), "{src}");
        }
    }
}

/// Random reads (a seeded xorshift) of every count 1 to 8 at offsets around both ends, constant
/// counts and counts in a local, on random bytes (top bits set, so 8-byte reads go negative);
/// each program's values compared both ways, a program stopping at its first error.
#[test]
fn random_reads_agree() {
    let mut next = xorshift(0x2545_f491_4f6c_dd1d);
    let (mut values, mut errors) = (0, 0);
    for _ in 0..80 {
        let len = next(24);
        let mut body = String::from("let mut b = \"\".to_bytes();\n");
        for _ in 0..len {
            body += &format!("b.push({});\n", next(256));
        }
        body += "let mut r: List<Int> = [];\n";
        for _ in 0..8 {
            let m = if next(2) == 0 { "le_int" } else { "be_int" };
            let n = next(8) + 1;
            // Mostly in bounds (ending at the end now and then); rarely just before the start,
            // just past the end, or near `i64::MAX`.
            let at = match next(100) {
                _ if len < n => next(3) as i64 - 1,
                0 => -(next(3) as i64) - 1,
                1 => (len - n + 1 + next(2)) as i64,
                2 => (len - n) as i64,
                3 => i64::MAX - next(8) as i64,
                _ => next(len - n + 1) as i64,
            };
            match next(4) {
                0 => body += &format!("let k = {n}; r.push(b.{m}({at}, k));\n"),
                _ => body += &format!("r.push(b.{m}({at}, {n}));\n"),
            }
        }
        let src = format!("fn main() -> List<Int> {{\n{body}r\n}}");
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

/// A read where a length guard and the offset's range show it in bounds skips the check (no
/// error site is reachable) and still agrees.
#[test]
fn guarded_reads_agree() {
    let src = "fn main() -> Int {
        let b = \"abcdefghij\".to_bytes();
        let mut s = 0;
        if b.len() >= 10 { for i in 0..3 { s = s + b.le_int(i, 8) % 1000 + b.be_int(i + 4, 4); } }
        s
    }";
    let (c, _) = compiled(src);
    assert_eq!(c, interpreted(src));
}

/// Fuel of one read in a loop of 1,000 (the loop alone subtracted).
fn fuel(read: &str) -> f64 {
    let rounds = 1000;
    let src = format!(
        "fn main() -> Int {{ let b = \"x\".repeat(300).to_bytes(); let mut s = 0; let mut r = 0;
         while r < {rounds} {{ let i = r % 100; {read} r += 1; }} s }}"
    );
    let (c, fuel) = compiled(&src);
    assert_eq!(c, interpreted(&src), "{src}");
    fuel as f64 / rounds as f64
}

/// Measured: see the P32 entry in docs/compiler-todo.md.
#[test]
fn cheaper_than_indexed_loads() {
    let base = fuel("");
    let four =
        fuel("s = s.bit_xor(b[i].bit_or(b[i + 1].shl(8)).bit_or(b[i + 2].shl(16)).bit_or(b[i + 3].shl(24)));") - base;
    let mut costs = Vec::new();
    for m in ["le_int", "be_int"] {
        for n in [2, 4, 8] {
            costs.push((m, n, fuel(&format!("s = s.bit_xor(b.{m}(i, {n}));")) - base));
        }
    }
    eprintln!("four indexed loads {four}; {costs:?}");
    for (m, n, c) in costs {
        assert!(c < four, "{m} {n}: {c} against {four}");
    }
}
