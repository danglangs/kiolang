//! `Float.ln` and `Float.exp` (lang/src/fmath.rs, L60): hand-checked values, the special cases,
//! and agreement with Rust's `f64::ln`/`exp` (the platform's libm, used here only as the
//! reference) within 1 ulp on 10^6 random inputs.

use lang::fmath::{exp, ln};

fn bits(x: f64) -> u64 {
    x.to_bits()
}

#[test]
fn hand_checked_values() {
    // Python's math.log and math.exp.
    assert_eq!(ln(1.0), 0.0);
    assert_eq!(ln(std::f64::consts::E), 1.0);
    assert_eq!(ln(2.0), std::f64::consts::LN_2);
    assert_eq!(ln(10.0), std::f64::consts::LN_10);
    assert_eq!(ln(2.5), 0.9162907318741551);
    assert_eq!(ln(1e-12), -27.631021115928547);
    assert_eq!(ln(5e-324), -744.4400719213812);
    assert_eq!(ln(f64::MAX), 709.782712893384);
    assert_eq!(exp(1.0), std::f64::consts::E);
    assert_eq!(exp(-1.0), 0.36787944117144233);
    assert_eq!(exp(10.0), 22026.465794806718);
    assert_eq!(exp(0.5), 1.6487212707001282);
    assert_eq!(exp(709.0), 8.218407461554972e307);
    assert_eq!(exp(-745.1), 5e-324);
}

#[test]
fn special_cases() {
    assert_eq!(bits(ln(0.0)), bits(f64::NEG_INFINITY));
    assert_eq!(bits(ln(-0.0)), bits(f64::NEG_INFINITY));
    assert_eq!(bits(ln(f64::INFINITY)), bits(f64::INFINITY));
    // A negative argument, -inf and a NaN with its sign bit set give the canonical NaN's bits.
    for x in [-1.0, -5e-324, f64::NEG_INFINITY, -f64::NAN] {
        assert_eq!(bits(ln(x)), bits(f64::NAN), "ln({x})");
    }
    assert!(ln(f64::NAN).is_nan());
    assert_eq!(bits(exp(0.0)), bits(1.0));
    assert_eq!(bits(exp(-0.0)), bits(1.0));
    assert_eq!(bits(exp(f64::INFINITY)), bits(f64::INFINITY));
    assert_eq!(bits(exp(f64::NEG_INFINITY)), bits(0.0));
    assert_eq!(bits(exp(710.0)), bits(f64::INFINITY));
    assert_eq!(bits(exp(f64::MAX)), bits(f64::INFINITY));
    assert_eq!(bits(exp(-746.0)), bits(0.0));
    assert_eq!(bits(exp(-f64::MAX)), bits(0.0));
    assert!(exp(709.78).is_finite());
    assert!(exp(f64::NAN).is_nan());
    assert_eq!(exp(1e-300), 1.0);
}

/// The distance in ulps between two finite floats of one sign, or both infinite or zero.
fn ulps(a: f64, b: f64) -> u64 {
    if a.is_nan() && b.is_nan() {
        return 0;
    }
    let key = |x: f64| {
        let i = x.to_bits() as i64;
        if i < 0 {
            i64::MIN - i
        } else {
            i
        }
    };
    key(a).abs_diff(key(b))
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[test]
fn within_one_ulp_of_rust_on_a_million_inputs() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut ln_off, mut exp_off, mut ln_max, mut exp_max) = (0, 0, 0, 0);
    for i in 0..1_000_000 {
        // Half over every positive bit pattern (subnormals to MAX), half over (0, 4).
        let x = match i % 2 {
            0 => f64::from_bits(rng.next() >> 1),
            _ => 4.0 * rng.unit(),
        };
        let d = ulps(ln(x), x.ln());
        ln_off += (d > 0) as u32;
        ln_max = ln_max.max(d);
        // Half over exp's finite range, half over (-1, 1).
        let y = match i % 2 {
            0 => -745.2 + 1455.0 * rng.unit(),
            _ => 2.0 * rng.unit() - 1.0,
        };
        let d = ulps(exp(y), y.exp());
        exp_off += (d > 0) as u32;
        exp_max = exp_max.max(d);
    }
    println!("ln: {ln_off} of 10^6 differ, at most {ln_max} ulp; exp: {exp_off} differ, at most {exp_max} ulp");
    assert!(ln_max <= 1 && exp_max <= 1, "ln {ln_max} ulp, exp {exp_max} ulp");
}
