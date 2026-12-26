//! L66: `Bytes.crc32` compiled agrees with the interpreter, its errors included (message and
//! span), and costs at most 8.5 fuel a byte on long input
//! (slicing by 8: 8 table loads and xors for 8 bytes).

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

/// A start outside 0 to 2^32 - 1, as a literal and from a local, both ways.
#[test]
fn errors_agree() {
    for (arg, shown) in [
        ("-1", "-1"),
        ("4294967296", "4294967296"),
        ("k", "4294967296"),
        ("-k", "-4294967296"),
    ] {
        let src = format!("fn main() -> Int {{ let k = 4294967296; let b = \"abc\".to_bytes(); b.crc32({arg}) }}");
        let (c, _) = compiled(&src);
        assert_eq!(c, interpreted(&src), "{src}");
        let (msg, a, b) = c.unwrap_err();
        assert_eq!(
            msg,
            format!("crc32 start {shown} is not a CRC-32 (0 to 4294967295)"),
            "{src}"
        );
        assert_eq!(&src[a..b], format!("b.crc32({arg})"), "{src}");
    }
}

/// Every length 0 to 40 and every start split, both ways: the slicing-by-8 steps and the byte
/// tail meet at each boundary.
#[test]
fn splits_agree() {
    let src = "fn main() -> List<Int> {
        let mut b = \"\".to_bytes();
        for i in 0..40 { b.push((i * 37 + 11) % 256); }
        let mut r: List<Int> = [];
        for n in 0..41 {
            let d = b.slice(0, n);
            for k in 0..n + 1 { r.push(d.slice(k, n).crc32(d.slice(0, k).crc32(4294967295))); }
        }
        r
    }";
    let (c, _) = compiled(src);
    assert_eq!(c, interpreted(src));
}

/// Fuel of one `crc32` of `n` bytes, the loop around it subtracted.
fn fuel(n: usize) -> f64 {
    let rounds = 20;
    let run = |body: &str| {
        let src = format!(
            "fn main() -> Int {{ let b = \"x\".repeat({n}).to_bytes(); let mut s = 0; let mut r = 0;
             while r < {rounds} {{ {body} r += 1; }} s + b.len() }}"
        );
        let (c, fuel) = compiled(&src);
        assert_eq!(c, interpreted(&src), "{src}");
        fuel
    };
    (run("s = s.bit_xor(b.crc32(r));") - run("")) as f64 / rounds as f64
}

/// Measured: see the L66 entry in docs/lang-todo.md.
#[test]
fn fuel_a_byte() {
    let mut costs = Vec::new();
    for n in [0, 1, 7, 8, 9, 4095, 1 << 20] {
        costs.push((n, fuel(n)));
    }
    eprintln!("{costs:?}");
    for (n, c) in costs {
        // Measured 55 a call, about 17 a byte of the tail under 8, 8.44 a byte on 1 MB.
        let most = if n < 16 { 60.0 + 18.0 * n as f64 } else { 8.5 * n as f64 };
        assert!(c <= most, "{n} bytes: {c}, at most {most}");
    }
}
