//! L52: `Option.or`, `Option.or_else`, `Result.or_else`, on both paths.

use kio_host::{Interp, Kio, Limits};

fn both(src: &str) -> String {
    let c = Kio::new(Limits::default())
        .unwrap()
        .run(src, vec![])
        .unwrap()
        .unwrap()
        .value;
    let i = Interp::new(Limits::default())
        .unwrap()
        .run(src, vec![])
        .unwrap()
        .unwrap()
        .value;
    assert_eq!(c, i, "compiled vs interpreted: {src}");
    c
}

#[test]
fn or_keeps_some() {
    let src = r#"fn main() -> Str {
          let a: Option<Str> = Some("a");
          let n: Option<Str> = None;
          let x = a.or(Some("b")).unwrap_or("-") + n.or(Some("b")).unwrap_or("-") + n.or(n).unwrap_or("-");
          x + n.or(a).or(Some("c")).unwrap_or("-")
        }"#;
    assert_eq!(both(src), "ab-a");
}

#[test]
fn or_evaluates_its_argument_even_for_some() {
    // The argument stops the run: `or` is eager, as Rust's.
    let src = r#"fn main() -> Int {
          let a: Option<Int> = Some(1);
          a.or(Some(1 / 0)).unwrap_or(0)
        }"#;
    let c = Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap();
    let i = Interp::new(Limits::default()).unwrap().run(src, vec![]).unwrap();
    assert!(c.is_err() && i.is_err(), "{c:?} {i:?}");
}

#[test]
fn option_or_else_calls_its_function_only_on_none() {
    let src = r#"fn main() -> Int {
          let a: Option<Int> = Some(1);
          let n: Option<Int> = None;
          let x = a.or_else(|| Some(1 / 0)).unwrap_or(0);
          let y = n.or_else(|| Some(10)).unwrap_or(0);
          let z = n.or_else(|| n).unwrap_or(7);
          x * 100 + y + z
        }"#;
    assert_eq!(both(src), "117");
}

#[test]
fn result_or_else_calls_its_function_only_on_err() {
    let src = r#"fn main() -> Str {
          let ok: Result<Int, Str> = Ok(1);
          let bad: Result<Int, Str> = Err("e");
          let a = ok.or_else(|e| Ok(1 / 0));
          let b: Result<Int, Int> = bad.or_else(|e| Err(e.len() + 40));
          let c: Result<Int, Str> = bad.or_else(|e| Ok(e.len()));
          a.unwrap_or(0).to_str() + b.err().unwrap_or(0).to_str() + c.unwrap_or(0).to_str()
        }"#;
    assert_eq!(both(src), "1411");
}

#[test]
fn or_else_captures() {
    let src = r#"fn main() -> Int {
          let k = 5;
          let n: Option<Int> = None;
          let r: Result<Int, Int> = Err(2);
          n.or_else(|| Some(k)).unwrap_or(0) + r.or_else(|e| Ok(e + k)).unwrap_or(0)
        }"#;
    assert_eq!(both(src), "12");
}
