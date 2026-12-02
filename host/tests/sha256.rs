//! P22: `sha256` compiled, interpreted and by the sha2 crate (independent of lang/src/digest.rs,
//! which the interpreter and the runtime share) agree on random inputs of every length around
//! the block edges and on a few large ones.

use kio_host::{Interp, Kio, Limits};
use sha2::{Digest, Sha256};

fn compiled(src: &str) -> String {
    match Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => out.value,
        Err(d) => panic!("compiled: {}", d[0].message),
    }
}

fn interpreted(src: &str) -> String {
    match Interp::new(Limits::default()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => out.value,
        Err(d) => panic!("interpreted: {}", d[0].message),
    }
}

fn reference(data: &[u8]) -> String {
    lang::digest::to_hex(&Sha256::digest(data))
}

/// xorshift64: the same inputs every run.
fn bytes(seed: &mut u64, n: usize) -> Vec<u8> {
    (0..n)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed as u8
        })
        .collect()
}

#[test]
fn random_inputs_agree_with_a_reference() {
    let mut seed = 0x9e37_79b9_7f4a_7c15;
    let mut inputs: Vec<Vec<u8>> = (0..=200).map(|n| bytes(&mut seed, n)).collect();
    for n in [255, 256, 1000, 1024, 4095, 4096, 65537] {
        inputs.push(bytes(&mut seed, n));
    }
    let hexes: Vec<String> = inputs
        .iter()
        .map(|d| format!("\"{}\"", lang::digest::to_hex(d)))
        .collect();
    let src = format!(
        "fn main() -> Str {{ [{}].map(|h: Str| h.from_hex().unwrap_or(\"\".to_bytes()).sha256().to_hex()).join(\",\") }}",
        hexes.join(", ")
    );
    let want: Vec<String> = inputs.iter().map(|d| reference(d)).collect();
    let got = compiled(&src);
    assert_eq!(got, interpreted(&src));
    assert_eq!(got.trim_matches('"').split(',').collect::<Vec<_>>(), want);
}

/// A million bytes and a `Str` (its UTF-8 bytes) of 300,000, built in the program.
#[test]
fn large_inputs_agree_with_a_reference() {
    let src = r#"fn main() -> Str { "a".repeat(1000000).sha256().to_hex() + "," + "hé·".repeat(50000).to_bytes().sha256().to_hex() }"#;
    let want = format!(
        "{},{}",
        reference(&[b'a'; 1_000_000]),
        reference("hé·".repeat(50000).as_bytes())
    );
    assert_eq!(
        want.split(',').next(),
        Some("cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0")
    );
    let got = compiled(src);
    assert_eq!(got, interpreted(src));
    assert_eq!(got.trim_matches('"'), want);
}
