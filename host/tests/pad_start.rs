//! L31b: `pad_start`'s width is bounded the same way compiled and interpreted (adversarial
//! review: a width of 2^32 or more returned the text unchanged compiled while the interpreter
//! allocated it, and 2^31 to 2^32 trapped at no error site).

use kio_host::{Interp, Kio, Limits};

type Run = Result<String, (String, usize, usize)>;

fn compiled(src: &str) -> Run {
    match Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

fn interpreted(src: &str) -> Run {
    match Interp::new(Limits::default()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

#[test]
fn widths_outside_the_range_fail_both_ways() {
    for w in ["-1", "2147483648", "3000000000", "4294967300", "9223372036854775807"] {
        let src = format!("fn main() -> Str {{ \"ab\".pad_start({w}, \"x\") }}");
        let c = compiled(&src);
        assert_eq!(c, interpreted(&src), "{w}");
        let (msg, start, end) = c.expect_err(w);
        assert_eq!(
            msg,
            format!("Str.pad_start({w}, ..): the width must be 0 to 2147483624")
        );
        assert_eq!(&src[start..end], format!("\"ab\".pad_start({w}, \"x\")"));
    }
}

#[test]
fn widths_in_range_agree() {
    for w in ["0", "2", "5"] {
        let src = format!("fn main() -> Str {{ \"ab\".pad_start({w}, \"xy\") }}");
        assert_eq!(compiled(&src), interpreted(&src), "{w}");
    }
}

/// L39 review F1: a result just under 2^31 bytes passed the size check, but its object (the
/// 16-byte header added, 8-aligned) is a layout the runtime refuses, so with memory to spare
/// the run stopped at "an unknown error site". The cap leaves room for the header: such a
/// request is the size error, compiled under a 4000 MB memory as interpreted.
#[test]
fn near_the_cap_is_the_size_error() {
    let run = |src: &str| {
        let big = Limits {
            memory: 4000 << 20,
            ..Limits::default()
        };
        match Kio::new(big).unwrap().run(src, vec![]).unwrap() {
            Ok(out) => Ok(out.value),
            Err(d) => Err(d[0].message.clone()),
        }
    };
    for n in ["2147483647", "2147483641", "2147483625"] {
        let src = format!("fn main() -> Int {{ \"a\".repeat({n}).len() }}");
        let want = format!("Str.repeat({n}): the result would be over 2147483624 bytes");
        assert_eq!(run(&src), Err(want.clone()), "{n}");
        assert_eq!(interpreted(&src).map_err(|e| e.0), Err(want), "{n}");
        let src = format!("fn main() -> Int {{ \"\".pad_start({n}, \"a\").len() }}");
        let want = format!("Str.pad_start({n}, ..): the width must be 0 to 2147483624");
        assert_eq!(run(&src), Err(want), "{n}");
    }
}
