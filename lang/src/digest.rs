//! `sha256`, `Sha256`, `to_hex`, `from_hex` and `ct_eq` (L11, C14, L26, L55): one source for
//! the interpreter and the compiled runtime, which includes this file by path. `core` and
//! `alloc` only, no `unsafe`.

use alloc::string::String;
use alloc::vec::Vec;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// SHA-256 of `data` (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut s = Sha256::new();
    s.update(data);
    s.finish()
}

/// SHA-256 over input given in pieces (L55): the 8 words, the bytes hashed so far, and the
/// pending partial block, the first `len % 64` bytes of `block`.
#[derive(Clone, Debug)]
pub struct Sha256 {
    h: [u32; 8],
    len: u64,
    block: [u8; 64],
}

impl Default for Sha256 {
    fn default() -> Sha256 {
        Sha256::new()
    }
}

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256 {
            h: H0,
            len: 0,
            block: [0; 64],
        }
    }

    /// Hashes `data` after what came before.
    pub fn update(&mut self, mut data: &[u8]) {
        let fill = (self.len % 64) as usize;
        self.len = self.len.wrapping_add(data.len() as u64);
        if fill > 0 {
            let n = (64 - fill).min(data.len());
            self.block[fill..fill + n].copy_from_slice(&data[..n]);
            data = &data[n..];
            if fill + n < 64 {
                return;
            }
            compress(&mut self.h, &self.block);
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for b in blocks {
            compress(&mut self.h, b);
        }
        self.block[..rest.len()].copy_from_slice(rest);
    }

    /// The digest of everything hashed so far; the state is unchanged.
    pub fn finish(&self) -> [u8; 32] {
        let mut h = self.h;
        let rest = (self.len % 64) as usize;
        // The rest, 0x80, zeros, and the length in bits as a big-endian u64: one block or two.
        let mut tail = [0u8; 128];
        tail[..rest].copy_from_slice(&self.block[..rest]);
        tail[rest] = 0x80;
        let end = if rest < 56 { 64 } else { 128 };
        let bits = self.len.wrapping_mul(8);
        tail[end - 8..end].copy_from_slice(&bits.to_be_bytes());
        for b in tail[..end].as_chunks::<64>().0 {
            compress(&mut h, b);
        }
        let mut out = [0u8; 32];
        for (o, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
            *o = w.to_be_bytes();
        }
        out
    }

    /// The state as bytes: the 8 words and the length, big-endian, then the pending bytes. Two
    /// states that hashed the same input give the same bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let rest = (self.len % 64) as usize;
        let mut out = Vec::with_capacity(40 + rest);
        for w in self.h {
            out.extend_from_slice(&w.to_be_bytes());
        }
        out.extend_from_slice(&self.len.to_be_bytes());
        out.extend_from_slice(&self.block[..rest]);
        out
    }

    /// `to_bytes`' inverse; `None` for bytes it never gives.
    pub fn from_bytes(b: &[u8]) -> Option<Sha256> {
        let (words, rest) = b.split_first_chunk::<32>()?;
        let (len, pending) = rest.split_first_chunk::<8>()?;
        let len = u64::from_be_bytes(*len);
        if pending.len() as u64 != len % 64 {
            return None;
        }
        let mut s = Sha256::new();
        for (x, w) in s.h.iter_mut().zip(words.as_chunks::<4>().0) {
            *x = u32::from_be_bytes(*w);
        }
        s.len = len;
        s.block[..pending.len()].copy_from_slice(pending);
        Some(s)
    }
}

/// One 64-byte block (P22): the rounds unrolled 16 at a time with the names rotated rather than
/// moved, and the message schedule kept as 16 words updated in place, so every index is a
/// constant and the words stay in locals. Compiled to Wasm: 82 fuel a byte, was 130.
fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 16];
    for (x, c) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *x = u32::from_be_bytes(*c);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    // Round `j` of 16 with key `k`: `$d` becomes the new e and `$h` the new a.
    macro_rules! round {
        ($k:ident, $j:literal, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident) => {
            let t1 = $h
                .wrapping_add($e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25))
                .wrapping_add($g ^ ($e & ($f ^ $g)))
                .wrapping_add($k[$j])
                .wrapping_add(w[$j]);
            let t2 = ($a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22))
                .wrapping_add(($a & $b) | ($c & ($a | $b)));
            $d = $d.wrapping_add(t1);
            $h = t1.wrapping_add(t2);
        };
    }
    // The next 16 schedule words over the last 16, in order: w[j] becomes w[j + 16].
    macro_rules! schedule {
        ($($j:literal)*) => {$(
            let x = w[($j + 1) % 16];
            let y = w[($j + 14) % 16];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w[$j] = w[$j].wrapping_add(s0).wrapping_add(w[($j + 9) % 16]).wrapping_add(s1);
        )*};
    }
    for (i, k) in K.as_chunks::<16>().0.iter().enumerate() {
        if i > 0 {
            schedule!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        }
        round!(k, 0, a, b, c, d, e, f, g, hh);
        round!(k, 1, hh, a, b, c, d, e, f, g);
        round!(k, 2, g, hh, a, b, c, d, e, f);
        round!(k, 3, f, g, hh, a, b, c, d, e);
        round!(k, 4, e, f, g, hh, a, b, c, d);
        round!(k, 5, d, e, f, g, hh, a, b, c);
        round!(k, 6, c, d, e, f, g, hh, a, b);
        round!(k, 7, b, c, d, e, f, g, hh, a);
        round!(k, 8, a, b, c, d, e, f, g, hh);
        round!(k, 9, hh, a, b, c, d, e, f, g);
        round!(k, 10, g, hh, a, b, c, d, e, f);
        round!(k, 11, f, g, hh, a, b, c, d, e);
        round!(k, 12, e, f, g, hh, a, b, c, d);
        round!(k, 13, d, e, f, g, hh, a, b, c);
        round!(k, 14, c, d, e, f, g, hh, a, b);
        round!(k, 15, b, c, d, e, f, g, hh, a);
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *x = x.wrapping_add(y);
    }
}

/// `data` as lowercase hexadecimal, two digits per byte.
pub fn to_hex(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(data.len() * 2);
    for &b in data {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// The bytes `s` spells as hexadecimal digits, two a byte, either case; `None` for an odd
/// length or any other character (`to_hex`'s inverse).
pub fn from_hex(s: &[u8]) -> Option<Vec<u8>> {
    fn digit(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    }
    let (pairs, odd) = s.as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    pairs.iter().map(|&[a, b]| Some(digit(a)? << 4 | digit(b)?)).collect()
}

/// `a == b` in time that depends on the lengths only: different lengths are unequal at once;
/// equal lengths compare every byte, with no exit at the first difference.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= core::hint::black_box(x ^ y);
    }
    diff == 0
}
