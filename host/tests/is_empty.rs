//! L50: `is_empty()` on Str, Bytes, List, Map and HashMap is `len() == 0`, on both paths.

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
fn is_empty_per_type() {
    let src = r#"struct S { is_empty: Bool }
        fn is_empty() -> Bool { false }
        fn main() -> Str {
          let mut l: List<Int> = [];
          let mut m: Map<Str, Int> = Map::new();
          let mut h: HashMap<Str, Int> = HashMap::new();
          let mut b = "".to_bytes();
          let mut out = "";
          out = out + "".is_empty().to_str() + "a".is_empty().to_str();
          out = out + b.is_empty().to_str() + l.is_empty().to_str() + m.is_empty().to_str() + h.is_empty().to_str();
          b.push(1); l.push(1); m.insert("k", 1); h.insert("k", 1);
          out = out + b.is_empty().to_str() + l.is_empty().to_str() + m.is_empty().to_str() + h.is_empty().to_str();
          let s = S { is_empty: true };
          out + s.is_empty.to_str() + is_empty().to_str()
        }"#;
    assert_eq!(both(src), "truefalsetruetruetruetruefalsefalsefalsefalsetruefalse");
}
