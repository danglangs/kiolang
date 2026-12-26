//! L11's built-ins: Rust's edge cases for each, and the checker's rules for them. The
//! differential test runs these programs compiled too.

mod common;

use lang::{check, run, CapTable, Caps, RunErr, Value};

struct NoCaps;
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }
}

/// `main`'s value as `kio run` shows it, or the error's message and the text at its span.
fn exec(src: &'static str) -> Result<String, (String, String)> {
    let p = check(src, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    common::big_stack(move || match run(&p, &mut NoCaps) {
        Ok(v) => Ok(p.display(&v)),
        Err(RunErr { span, msg, .. }) => Err((msg, src[span.start..span.end].to_string())),
    })
}

fn shows(src: &'static str) -> String {
    exec(src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn fails(src: &'static str) -> (String, String) {
    exec(src).unwrap_err()
}

/// The checker's message and hint for `src`.
fn rejects(src: &str) -> (String, Option<String>) {
    let d = check(src, &CapTable::v0()).unwrap_err();
    (d[0].msg.clone(), d[0].hint.clone())
}

#[test]
fn sort_by_is_stable_and_takes_less() {
    let src = r#"
struct P { name: Str, age: Int }
fn main() -> List<Str> {
    let mut ps = [P { name: "a", age: 3 }, P { name: "b", age: 1 }, P { name: "c", age: 3 },
                  P { name: "d", age: 2 }, P { name: "e", age: 1 }];
    ps.sort_by(|x, y| x.age < y.age);
    ps.map(|p| p.name)
}"#;
    assert_eq!(shows(src), r#"["b", "e", "d", "a", "c"]"#);
    let src = r#"
fn desc(a: Int, b: Int) -> Bool { a > b }
fn main() -> List<Int> {
    let mut xs = [5, -1, 3, 3, 9, 0, 2, 8, 7, 1, 4];
    xs.sort_by(desc);
    xs
}"#;
    assert_eq!(shows(src), "[9, 8, 7, 5, 4, 3, 3, 2, 1, 0, -1]");
}

#[test]
fn sort_by_empty_one_and_places() {
    let src = r#"
struct S { xs: List<List<Int>> }
fn main() -> Str {
    let mut e: List<Int> = [];
    e.sort_by(|a, b| a < b);
    let mut one = [7];
    one.sort_by(|a, b| a < b);
    let mut s = S { xs: [[3, 1, 2], [9, 8]] };
    let keep = s;
    s.xs[0].sort_by(|a, b| a < b);
    s.xs[1].sort_by_key(|x| x);
    e.len().to_str() + " " + one[0].to_str() + " " + s.xs[0][0].to_str() + s.xs[0][2].to_str()
        + s.xs[1][0].to_str() + " " + keep.xs[0][0].to_str()
}"#;
    assert_eq!(shows(src), "0 7 138 3");
}

/// A `less` that is no order still gives a permutation, the same compiled (the differential
/// test runs this program both ways) and pinned here.
#[test]
fn sort_by_inconsistent_comparator() {
    let src = r#"
fn main() -> List<List<Int>> {
    let mut a = [5, 1, 4, 2, 8, 0, 3, 9, 7, 6, 11, 10];
    a.sort_by(|x, y| (x + y) % 3 == 0);
    let mut b = [1, 2, 3, 4, 5, 6, 7];
    b.sort_by(|x, y| true);
    let mut c = [3, 1, 2, 5, 4];
    c.sort_by(|x, y| x % 2 == 1);
    [a, b, c]
}"#;
    assert_eq!(
        shows(src),
        "[[8, 1, 5, 2, 4, 9, 3, 0, 7, 6, 10, 11], [7, 6, 5, 4, 3, 2, 1], [5, 1, 3, 2, 4]]"
    );
}

#[test]
fn sort_by_comparator_sees_its_own_copy() {
    let src = r#"
fn main() -> List<Int> {
    let mut xs = [3, 1, 2];
    let n = |a: Int, b: Int| xs.len() > 0 && a < b;
    xs.sort_by(n);
    xs.push(xs.len());
    xs
}"#;
    assert_eq!(shows(src), "[1, 2, 3, 3]");
}

#[test]
fn sort_by_error_in_comparator() {
    let src = r#"
fn main() -> List<Int> {
    let mut xs = [3, 0, 2];
    xs.sort_by(|a, b| 6 / a < 6 / b);
    xs
}"#;
    assert_eq!(fails(src), ("division by zero".to_string(), "6 / a".to_string()));
}

#[test]
fn sort_by_key_int_and_str() {
    let src = r#"
fn main() -> List<List<Str>> {
    let mut a = ["pear", "fig", "apple", "kiwi", "plum", "b"];
    a.sort_by_key(|s| s.len());
    let mut b = ["b", "a", "C", "ä", "", "aa"];
    b.sort_by_key(|s| s);
    let mut c: List<Str> = [];
    c.sort_by_key(|s| s.len());
    [a, b, c]
}"#;
    assert_eq!(
        shows(src),
        r#"[["b", "fig", "pear", "kiwi", "plum", "apple"], ["", "C", "a", "aa", "b", "ä"], []]"#
    );
    let src = r#"
fn main() -> List<Int> {
    let mut xs = [10, -3, 7, -10, 3];
    xs.sort_by_key(|x| if x < 0 { 0 - x } else { x });
    xs
}"#;
    assert_eq!(shows(src), "[-3, 3, 7, 10, -10]");
}

#[test]
fn reverse() {
    let src = r#"
fn main() -> List<List<Int>> {
    let mut a = [1, 2, 3];
    let keep = a;
    a.reverse();
    let mut b = [1, 2, 3, 4];
    b.reverse();
    let mut e: List<Int> = [];
    e.reverse();
    let mut n = [[1, 2], [3]];
    n[0].reverse();
    [a, keep, b, e, n[0]]
}"#;
    assert_eq!(shows(src), "[[3, 2, 1], [1, 2, 3], [4, 3, 2, 1], [], [2, 1]]");
}

#[test]
fn list_slice() {
    let src = r#"
fn main() -> List<List<Str>> {
    let xs = ["a", "b", "c"];
    [xs.slice(0, 3), xs.slice(1, 2), xs.slice(3, 3), xs.slice(0, 0), xs]
}"#;
    assert_eq!(shows(src), r#"[["a", "b", "c"], ["b"], [], [], ["a", "b", "c"]]"#);
    let src = "fn main() -> List<Int> { [1, 2, 3].slice(2, 1) }";
    let msg = "slice 2..1 out of bounds for length 3";
    assert_eq!(fails(src), (msg.to_string(), "[1, 2, 3].slice(2, 1)".to_string()));
    let src = "fn main() -> List<Int> { [1, 2, 3].slice(0, 4) }";
    assert_eq!(fails(src).0, "slice 0..4 out of bounds for length 3");
    let src = "fn main() -> List<Int> { [1, 2, 3].slice(-1, 2) }";
    assert_eq!(fails(src).0, "slice -1..2 out of bounds for length 3");
}

#[test]
fn join() {
    let src = r#"
fn main() -> List<Str> {
    let e: List<Str> = [];
    [["a", "b", "c"].join(", "), ["x"].join("-"), e.join("-"), ["a", "b"].join(""), ["", ""].join("é")]
}"#;
    assert_eq!(shows(src), r#"["a, b, c", "x", "", "ab", "é"]"#);
}

#[test]
fn int_and_float_min_max() {
    let src = r#"
fn main() -> List<Int> {
    let m = 0 - 9223372036854775807 - 1;
    [3.min(5), 3.max(5), (0 - 2).min(2), m.min(0), m.max(9223372036854775807), 4.min(4)]
}"#;
    assert_eq!(shows(src), "[3, 5, -2, -9223372036854775808, 9223372036854775807, 4]");
    let src = r#"
fn main() -> List<Float> {
    let nan = 0.0 / 0.0;
    let inf = 1.0 / 0.0;
    let z = 0.0;
    let nz = -0.0;
    [1.5.min(2.0), 1.5.max(2.0), nan.min(1.0), 1.0.min(nan), nan.max(2.0), 2.0.max(nan),
     nan.min(nan), z.min(nz), nz.min(z), z.max(nz), nz.max(z), inf.min(-inf), inf.max(3.0)]
}"#;
    assert_eq!(shows(src), "[1.5, 2, 1, 1, 2, 2, NaN, -0, -0, 0, 0, -inf, inf]");
}

#[test]
fn case_mapping() {
    let src = r#"
fn main() -> List<Str> {
    ["Hello, World!".to_lowercase(), "Hello, World!".to_uppercase(), "".to_lowercase(),
     "straße".to_uppercase(), "ΟΔΟΣ".to_lowercase(), "İ".to_lowercase(), "ǅ".to_uppercase(),
     "ﬁ".to_uppercase(), "123 ✓".to_uppercase()]
}"#;
    let want: Vec<String> = [
        "Hello, World!".to_lowercase(),
        "Hello, World!".to_uppercase(),
        String::new(),
        "straße".to_uppercase(),
        "ΟΔΟΣ".to_lowercase(),
        "İ".to_lowercase(),
        "ǅ".to_uppercase(),
        "ﬁ".to_uppercase(),
        "123 ✓".to_string(),
    ]
    .iter()
    .map(|s| format!("{s:?}"))
    .collect();
    assert_eq!(shows(src), format!("[{}]", want.join(", ")));
    assert_eq!(want[3], "\"STRASSE\"");
    assert_eq!(want[4], "\"οδος\"");
}

/// L61: every character a letter or digit in any script (Rust's `char::is_alphanumeric`).
#[test]
fn is_alphanumeric() {
    let cases = [
        ("abcXYZ09", true),
        ("a b", false),
        ("a-b", false),
        ("_", false),
        ("µs", true),
        ("é", true),
        ("e\u{301}", false),
        ("日本語", true),
        ("٣٤", true),
        ("Ⅻ", true),
        ("—", false),
        ("·", false),
        ("x·y", false),
        ("😀", false),
        ("a😀", false),
        ("", false),
    ];
    let list: Vec<String> = cases.iter().map(|(s, _)| format!("{s:?}.is_alphanumeric()")).collect();
    let src = format!("fn main() -> List<Bool> {{ [{}] }}", list.join(", "));
    let want: Vec<String> = cases.iter().map(|(_, b)| b.to_string()).collect();
    assert_eq!(shows(src.leak()), format!("[{}]", want.join(", ")));
    for (s, b) in cases {
        assert_eq!(!s.is_empty() && s.chars().all(char::is_alphanumeric), b, "{s:?}");
    }
}

#[test]
fn unwrap_or_else() {
    let src = r#"
fn len_or(e: Str) -> Int { e.len() }
fn main() -> List<Int> {
    let some: Option<Int> = Some(1);
    let none: Option<Int> = None;
    let ok: Result<Int, Str> = Ok(2);
    let err: Result<Int, Str> = Err("four");
    let k = 10;
    [some.unwrap_or_else(|| 1 / 0), none.unwrap_or_else(|| k + 1), ok.unwrap_or_else(|e| 1 / 0),
     err.unwrap_or_else(len_or), err.unwrap_or_else(|e| e.len() * k)]
}"#;
    assert_eq!(shows(src), "[1, 11, 2, 4, 40]");
    let src = r#"
fn main() -> List<Str> {
    let a: Option<List<Str>> = None;
    let b: Result<Str, Int> = Err(3);
    let c: Option<Str> = Some("s");
    let mut out = a.unwrap_or_else(|| []);
    out.push(b.unwrap_or_else(|n| n.to_str()));
    out.push(c.unwrap_or_else(|| "none"));
    out
}"#;
    assert_eq!(shows(src), r#"["3", "s"]"#);
    let src = "fn main() -> Int { let o: Option<Int> = None; o.unwrap_or_else(|| 1 / 0) }";
    assert_eq!(fails(src), ("division by zero".to_string(), "1 / 0".to_string()));
}

#[test]
fn bytes_extend() {
    let src = r#"
struct B { b: List<Bytes> }
fn main() -> List<Str> {
    let mut a = "ab".to_bytes();
    let keep = a;
    a.extend("cd".to_bytes());
    a.extend("".to_bytes());
    let mut e = "".to_bytes();
    e.extend(e);
    let mut s = "xy".to_bytes();
    s.extend(s);
    let mut n = B { b: ["1".to_bytes()] };
    n.b[0].extend("23".to_bytes());
    let mut big = "".to_bytes();
    let mut i = 0;
    while i < 100 { big.extend("0123456789".to_bytes()); i += 1; }
    [a.to_str(), keep.to_str(), e.to_str(), s.to_str(), n.b[0].to_str(), big.len().to_str()]
}"#;
    assert_eq!(shows(src), r#"["abcd", "ab", "", "xyxy", "123", "1000"]"#);
}

/// L65: `extend_back`'s copies, overlapping or not, and its errors.
#[test]
fn bytes_extend_back() {
    let src = r#"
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
    let mut big = "ab".to_bytes();
    big.extend_back(2, 300);
    [run.to_str(), lt.to_str(), keep.to_str(), eq.to_str(), gt.to_str(), zero.to_str(), n.b[0].to_str(),
     big.len().to_str(), big.slice(296, 302).to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["xaaaaaa", "abcbcbcbcb", "abc", "abcabc", "abcdefbc", "ab", "12121", "302", "ababab"]"#
    );
    let range = |a: &str, b: &str, c: &str| {
        format!("extend_back({a}, {b}) on length {c}: the distance must be 1 to the length and the count 0 or more")
    };
    let cases = [
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(0, 1); }",
            range("0", "1", "2"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(3, 1); }",
            range("3", "1", "2"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(-1, 1); }",
            range("-1", "1", "2"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(1, -1); }",
            range("1", "-1", "2"),
        ),
        (
            "fn main() { let mut b = \"\".to_bytes(); b.extend_back(1, 0); }",
            range("1", "0", "0"),
        ),
        (
            "fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(1, 2147483623); }",
            "extend_back(1, 2147483623) on length 2: the result would be over 2147483624 bytes".to_string(),
        ),
    ];
    for (src, msg) in cases {
        let at = &src[src.find("b.extend_back").unwrap()..src.rfind(';').unwrap()];
        assert_eq!(exec(src).unwrap_err(), (msg, at.to_string()), "{src}");
    }
    assert_eq!(
        rejects("fn main() { let b = \"ab\".to_bytes(); b.extend_back(1, 1); }"),
        (
            "cannot `extend_back` `b`, it is not `mut`".to_string(),
            Some("declare it with `let mut`".to_string())
        )
    );
    assert_eq!(
        rejects("fn main() { let mut b = \"ab\".to_bytes(); b.extend_back(1); }").0,
        "`extend_back` takes 2 arguments, found 1"
    );
}

/// FIPS 180 test vectors (NIST's examples), and lengths around the padding's block edge.
#[test]
fn sha256_vectors() {
    let hex = |m: &[u8]| lang::digest::to_hex(&lang::digest::sha256(m));
    let vectors: [(&[u8], &str); 4] = [
        (b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
        (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ),
    ];
    for (m, want) in vectors {
        assert_eq!(hex(m), want);
    }
    assert_eq!(
        hex(&vec![b'a'; 1_000_000]),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
    let edges = [
        (55, "d5e285683cd4efc02d021a5c62014694958901005d6f71e89e0989fac77e4072"),
        (56, "04c26261370ee7541549d16dee320c723e3fd14671e66a099afe0a377c16888e"),
        (63, "75220b47218278e656f2013bb8f0c455a25eaf01e86c64924e9d48d89776d6f2"),
        (64, "7ce100971f64e7001e8fe5a51973ecdfe1ced42befe7ee8d5fd6219506b5393c"),
        (65, "9537c5fdf120482f7d58d25e9ed583f52c02b4e304ea814db1633ad565aed7e9"),
        (119, "000b48d4edf0fa7bee3c6236ecd2785baa5db4eeb8bb54341b029e0d9fa5fb0c"),
        (120, "13f05a0b594787f5ecd315edc96141bd3243203d1b7d4f0836f37308b276ba98"),
    ];
    for (n, want) in edges {
        assert_eq!(hex(&vec![b'x'; n]), want, "{n} bytes");
    }
}

#[test]
fn sha256_and_hex_in_kio() {
    let src = r#"
fn main() -> List<Str> {
    let mut a = "a";
    while a.len() < 1000000 { a = a + a; }
    let million = a.slice(0, 1000000);
    ["".sha256().to_hex(), "abc".sha256().to_hex(), "abc".to_bytes().sha256().to_hex(),
     "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".sha256().to_hex(),
     "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu".sha256().to_hex(),
     million.sha256().to_hex(), "héllo".sha256().to_hex(), "abc".sha256().len().to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1", "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1", "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0", "3c48591d8d098a4538f5e013dfcf406e948eac4d3277b10bf614e295d6068179", "32"]"#
    );
}

#[test]
fn to_hex() {
    let src = r#"
fn main() -> List<Str> {
    let mut b = "".to_bytes();
    b.push(0); b.push(255); b.push(16); b.push(9); b.push(171);
    ["".to_bytes().to_hex(), b.to_hex(), "Az".to_bytes().to_hex()]
}"#;
    assert_eq!(shows(src), r#"["", "00ff1009ab", "417a"]"#);
}

/// L26: `Str.from_hex()`, `to_hex`'s inverse: an even number of hex digits, either case.
#[test]
fn from_hex() {
    let src = r#"
fn main() -> List<Str> {
    let mut b = "".to_bytes();
    b.push(0); b.push(255); b.push(16); b.push(9); b.push(171);
    let show = |o: Option<Bytes>| match o { Some(x) => x.len().to_str() + ":" + x.to_hex(), None => "none" };
    [show("".from_hex()), show("00fF1a".from_hex()), show("ABCDEF".from_hex()), show("abc".from_hex()),
     show("0g".from_hex()), show("0x00".from_hex()), show(" 00".from_hex()), show("é0".from_hex()),
     show(b.to_hex().from_hex()), (b.to_hex().from_hex() == Some(b)).to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["0:", "3:00ff1a", "3:abcdef", "none", "none", "none", "none", "none", "5:00ff1009ab", "true"]"#
    );
    let (msg, _) = rejects("fn main() { \"00\".to_bytes().from_hex(); }");
    assert_eq!(msg, "no method `from_hex` on Bytes");
}

/// L27: `Bytes.try_to_str()`: `Some` for UTF-8, `None` where `to_str()` stops the run.
#[test]
fn try_to_str() {
    let src = r#"
fn main() -> List<Str> {
    let show = |h: Str| match h.from_hex().unwrap_or("".to_bytes()).try_to_str() {
        Some(s) => "some:" + s,
        None => "none",
    };
    let t = "héllo €😀";
    [show(""), show("616263"), show(t.to_bytes().to_hex()),
     show("c0af"), show("e080af"), show("f08082ac"),
     show("80"), show("61bf"),
     show("eda080"), show("edbfbf"),
     show("c3"), show("e282"), show("f09f98"), show("e28241"),
     show("f4908080"), show("ff"),
     (t.to_bytes().try_to_str().unwrap_or("?") == t.to_bytes().to_str()).to_str()]
}"#;
    assert_eq!(
        shows(src),
        concat!(
            r#"["some:", "some:abc", "some:héllo €😀", "#,
            r#""none", "none", "none", "none", "none", "none", "none", "#,
            r#""none", "none", "none", "none", "none", "none", "true"]"#
        )
    );
    let (msg, _) = rejects("fn main() { \"a\".try_to_str(); }");
    assert_eq!(msg, "no method `try_to_str` on Str");
    let src = "fn main() -> Str { \"80\".from_hex().unwrap_or(\"\".to_bytes()).to_str() }";
    assert_eq!(fails(src).0, "invalid UTF-8");
}

/// H44: `Bytes.find`, `rfind`, `split`, `lines`, `to_str_lossy`, and `Str.rfind`.
#[test]
fn bytes_search_split_lines_lossy() {
    let src = r#"
fn main() -> List<Str> {
    let b = |s: Str| s.to_bytes();
    let o = |x: Option<Int>| match x { Some(i) => i.to_str(), None => "none" };
    let parts = |xs: List<Bytes>| "[" + xs.map(|x: Bytes| x.to_str_lossy()).join("|") + "]";
    let h = b("abcabcab");
    [o(h.find(b("ab"))), o(h.rfind(b("ab"))), o(h.find(b("cab"))), o(h.rfind(b("cab"))), o(h.find(b("x"))),
     o(h.find(b(""))), o(h.rfind(b(""))), o(b("").find(b(""))), o(b("").rfind(b("a"))), o(h.find(b("abcabcabc"))),
     o(b("aaaaaaaaaaaaaaaaaab").find(b("aaaaaaaaab"))), o(b("baaaaaaaaaaaaaaaaaa").rfind(b("baaaaaaaaa"))),
     o(b("xyz123456789xyz123456789").rfind(b("xyz123456789"))), o("aXbXc".rfind("X")), o("€a€".rfind("€")), o("abc".rfind("")),
     parts(b("a,b,,c,").split(b(","))), parts(b("").split(b(","))), parts(b("a--b---c").split(b("--"))),
     parts(b("one<sep-long>two<sep-long>").split(b("<sep-long>"))),
     parts(b("a\nb\r\nc\n\nd\r").lines()), parts(b("").lines()), parts(b("\n").lines()), parts(b("x\r\r\n").lines()),
     "61ff62".from_hex().unwrap_or(b("")).to_str_lossy(), "e282ac41c3".from_hex().unwrap_or(b("")).to_str_lossy(),
     "f08041".from_hex().unwrap_or(b("")).to_str_lossy(), b("héllo").to_str_lossy()]
}"#;
    assert_eq!(
        shows(src),
        concat!(
            r#"["0", "6", "2", "5", "none", "0", "8", "0", "none", "none", "9", "0", "12", "3", "4", "3", "#,
            r#""[a|b||c|]", "[]", "[a|b|-c]", "[one|two|]", "[a|b|c||d\r]", "[]", "[]", "[x\r]", "#,
            r#""a�b", "€A�", "��A", "héllo"]"#
        )
    );
    // The property: for UTF-8 text, `lines` on its bytes is `Str.lines` as bytes.
    let src = r#"
fn main() -> Bool {
    let texts = ["", "a", "\n", "\r\n", "a\r", "a\r\nb", "\n\na\n\r\r\n", "é\r\n€\n😀", "x\ry\nz\r\n\r\n"];
    texts.all(|t: Str| t.lines().map(|l: Str| l.to_bytes()) == t.to_bytes().lines())
        && texts.all(|t: Str| t.split("\n").map(|l: Str| l.to_bytes()) == t.to_bytes().split("\n".to_bytes()))
        && texts.all(|t: Str| t.to_bytes().to_str_lossy() == t)
}"#;
    assert_eq!(shows(src), "true");
    let src = "fn main() -> List<Bytes> { \"ab\".to_bytes().split(\"\".to_bytes()) }";
    assert_eq!(fails(src).0, "`split` needs a non-empty separator");
    let (msg, hint) = rejects("fn main() { let x = \"ab\".to_bytes().find(\" \"); }");
    assert_eq!(msg, "expected Bytes, found Str");
    assert_eq!(hint.as_deref(), Some("`find` on Bytes takes Bytes: `\" \".to_bytes()`"));
    let (_, hint) = rejects("fn main() { let x = \"ab\".to_bytes().from_utf8_lossy(); }");
    assert_eq!(hint.as_deref(), Some("use `to_str_lossy()`"));
    let (msg, _) = rejects("fn main() { \"a\".lines().to_str_lossy(); }");
    assert_eq!(msg, "no method `to_str_lossy` on List<Str>");
}

/// The byte search is linear: KMP against a brute force over every short pattern of two letters.
#[test]
fn bytes_find_matches_a_brute_force() {
    let brute = |h: &[u8], n: &[u8]| (0..=h.len().saturating_sub(n.len())).find(|&i| h[i..].starts_with(n));
    let rbrute = |h: &[u8], n: &[u8]| {
        (0..=h.len())
            .rev()
            .find(|&i| i + n.len() <= h.len() && h[i..].starts_with(n))
    };
    let words =
        |len: usize| (0..1u32 << len).map(move |m| (0..len).map(|i| b'a' + (m >> i & 1) as u8).collect::<Vec<u8>>());
    for hl in 0..9 {
        for h in words(hl) {
            for nl in 0..5 {
                for n in words(nl) {
                    let want = if n.len() > h.len() { None } else { brute(&h, &n) };
                    assert_eq!(lang::conv::find(&h, &n), want, "{h:?} {n:?}");
                    assert_eq!(lang::conv::rfind(&h, &n), rbrute(&h, &n), "{h:?} {n:?}");
                }
            }
        }
    }
}

#[test]
fn ct_eq() {
    let src = r#"
fn main() -> List<Bool> {
    ["abc".ct_eq("abc"), "abc".ct_eq("abd"), "abc".ct_eq("ab"), "".ct_eq(""), "".ct_eq("a"),
     "x".to_bytes().ct_eq("x".to_bytes()), "xy".to_bytes().ct_eq("yx".to_bytes()),
     "abc".sha256().ct_eq("abc".to_bytes().sha256())]
}"#;
    assert_eq!(shows(src), "[true, false, false, true, false, true, false, true]");
    assert!(lang::digest::ct_eq(b"", b""));
    assert!(!lang::digest::ct_eq(b"a", b"ab"));
    assert!(!lang::digest::ct_eq(b"ab", b"ac"));
}

#[test]
fn rejections() {
    let base = "fn main() { let mut xs = [1, 2]; let ys = [1]; let o: Option<Int> = None; let r: Result<Int, Str> = Ok(1); let b = \"\".to_bytes(); ";
    let cases: &[(&str, &str, &str)] = &[
        (
            "xs.sort_by(|a| true);",
            "`sort_by` takes a function of 2 parameters, found a closure of 1 parameters",
            "`List<Int>.sort_by` is declared as `sort_by(fn(Int, Int) -> Bool)`",
        ),
        ("xs.sort_by(|a, b| a - b);", "expected Bool, found Int", ""),
        (
            "xs.sort_by_key(|a| a > 0);",
            "`sort_by_key` needs a function returning Int or Str, found fn(Int) -> Bool",
            "`List<Int>.sort_by_key` is declared as `sort_by_key(fn(Int) -> K)`",
        ),
        (
            "ys.sort_by(|a, b| a < b);",
            "cannot `sort_by` `ys`, it is not `mut`",
            "declare it with `let mut`",
        ),
        (
            "ys.reverse();",
            "cannot `reverse` `ys`, it is not `mut`",
            "declare it with `let mut`",
        ),
        (
            "b.extend(b);",
            "cannot `extend` `b`, it is not `mut`",
            "declare it with `let mut`",
        ),
        (
            "xs.join(\",\");",
            "cannot join List<Int>",
            "join works on List<Str>; make one first: `xs.map(|x| x.to_str()).join(sep)`",
        ),
        (
            "o.unwrap_or_else(|x| 1);",
            "`unwrap_or_else` takes a function of 0 parameters, found a closure of 1 parameters",
            "`Option<Int>.unwrap_or_else` is declared as `unwrap_or_else(fn() -> Int) -> Int`",
        ),
        (
            "r.unwrap_or_else(|| 1);",
            "`unwrap_or_else` takes a function of 1 parameter, found a closure of 0 parameters",
            "`Result<Int, Str>.unwrap_or_else` is declared as `unwrap_or_else(fn(Str) -> Int) -> Int`",
        ),
        ("o.unwrap_or_else(|| \"s\");", "expected Int, found Str", ""),
        (
            "1.min(2.0);",
            "expected Int, found Float",
            "`Int.min` is declared as `min(Int) -> Int`",
        ),
        (
            "b.ct_eq(\"s\");",
            "expected Bytes, found Str",
            "`Bytes.ct_eq` is declared as `ct_eq(Bytes) -> Bool`",
        ),
        ("\"s\".to_hex();", "no method `to_hex` on Str", ""),
    ];
    for (body, msg, hint) in cases {
        let src = format!("{base}{body} }}");
        let (m, h) = rejects(&src);
        assert_eq!(m, *msg, "{body}");
        if !hint.is_empty() {
            assert_eq!(h.as_deref(), Some(*hint), "{body}");
        }
    }
    let src = "fn less(a: Str, b: Str) -> Bool { a < b }\nfn main() { let mut xs = [1]; xs.sort_by(less); }";
    let (m, h) = rejects(src);
    assert_eq!(
        m,
        "`sort_by` needs a function taking Int, Int, found fn(Str, Str) -> Bool"
    );
    assert_eq!(
        h.as_deref(),
        Some("`List<Int>.sort_by` is declared as `sort_by(fn(Int, Int) -> Bool)`")
    );
}

/// The shared merge sort against std's stable sort, on random lists with many ties, and the
/// questions it asks: each pair once at most per merge step, about n log n in all.
#[test]
fn merge_sort_matches_std() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for n in (0..70).chain([255, 256, 257, 1000]) {
        let keys: Vec<u64> = (0..n).map(|_| next() % (n as u64 / 3 + 1)).collect();
        let mut asked = 0;
        let order = lang::sort::sort_by(n, |a, b| {
            asked += 1;
            Ok::<_, ()>(keys[a] < keys[b])
        })
        .unwrap();
        let mut want: Vec<u32> = (0..n as u32).collect();
        want.sort_by_key(|&i| keys[i as usize]);
        assert_eq!(order, want, "{n} elements");
        let log = (usize::BITS - n.leading_zeros()) as usize;
        assert!(asked <= n * log + n, "{n} elements: {asked} questions");
    }
    // Sorted input costs one question per merge.
    let mut asked = 0;
    lang::sort::sort_by(1024, |a, b| {
        asked += 1;
        Ok::<_, ()>(a < b)
    })
    .unwrap();
    assert_eq!(asked, 1023);
}

/// Shapes the compiled path handles apart: a function parameter as `less`, captures, `()`
/// payloads, floats, a moved argument to `extend`.
#[test]
fn ownership_shapes() {
    let src = r#"
fn sorted(xs: List<Str>, less: fn(Str, Str) -> Bool) -> List<Str> {
    let mut ys = xs;
    ys.sort_by(less);
    ys
}
fn main() -> List<Str> {
    let suffix = "!";
    let xs = ["bb", "a", "ccc", "a"];
    let mut ys = sorted(xs, |a, b| a + suffix > b + suffix);
    ys.sort_by_key(|s| s.len() + suffix.len());
    let mut zs = xs;
    zs.sort_by_key(|s| s + suffix);
    ys.push(xs.join("+"));
    ys.push(zs.join("+"));
    ys
}"#;
    assert_eq!(shows(src), r#"["a", "a", "bb", "ccc", "bb+a+ccc+a", "a+a+bb+ccc"]"#);
    let src = r#"
fn main() -> List<Float> {
    let mut xs = [2.5, 0.0 / 0.0, -1.0, 1.0 / 0.0, 0.5];
    xs.sort_by(|a, b| a < b);
    let o: Option<()> = None;
    o.unwrap_or_else(|| ());
    let r: Result<Float, Str> = Err("x");
    xs.push(r.unwrap_or_else(|e| e.len().to_float()).max(0.5));
    xs
}"#;
    assert_eq!(shows(src), "[0.5, 2.5, NaN, -1, inf, 1]");
    let src = r#"
fn main() -> Str {
    let mut a = "ab".to_bytes();
    let more = "cd".to_bytes();
    a.extend(more);
    let mut parts = [a.to_hex(), "x"];
    parts.reverse();
    parts.slice(0, 1).join("") + parts[1]
}"#;
    assert_eq!(shows(src), "x61626364");
}

/// In a generic function, with `T` from the instance.
#[test]
fn generic_sort_by() {
    let src = r#"
fn sorted<T>(xs: List<T>, less: fn(T, T) -> Bool) -> List<T> {
    let mut ys = xs;
    ys.sort_by(less);
    ys.reverse();
    ys
}
fn main() -> Str {
    let a = sorted([3, 1, 2], |x, y| x < y);
    let b = sorted(["b", "c", "a"], |x, y| x < y);
    a[0].to_str() + b.join("")
}"#;
    assert_eq!(shows(src), "3cba");
}

/// L17: `Bool.to_str()`, as Rust's `to_string`.
#[test]
fn bool_to_str() {
    let src = r#"
fn flag(n: Int) -> Bool { n > 1 }
fn main() -> Str {
    let t = true;
    t.to_str() + "," + false.to_str() + "," + flag(1).to_str() + "," + (1 < 2 && flag(2)).to_str()
}"#;
    assert_eq!(shows(src), "true,false,false,true");
    let (msg, hint) = rejects("fn main() { true.to_str(1); }");
    assert_eq!(msg, "`to_str` takes 0 arguments, found 1");
    assert_eq!(hint.as_deref(), Some("`Bool.to_str` is declared as `to_str() -> Str`"));
}

/// L21: `Str.chars()`, one `Str` per Unicode scalar value, as Rust's `chars`.
#[test]
fn str_chars() {
    assert_eq!(
        shows(r#"fn main() -> List<Str> { "abc".chars() }"#),
        r#"["a", "b", "c"]"#
    );
    assert_eq!(shows(r#"fn main() -> List<Str> { "".chars() }"#), "[]");
    assert_eq!(shows(r#"fn main() -> List<Str> { "é".chars() }"#), r#"["é"]"#);
    assert_eq!(shows(r#"fn main() -> List<Str> { "日本".chars() }"#), r#"["日", "本"]"#);
    // A combining accent is its own scalar value (displayed escaped, as Rust's `{:?}`); an
    // emoji is one 4-byte character.
    let src = r#"fn main() -> List<Str> { "é🦀!".chars() }"#;
    assert_eq!(shows(src), r#"["e", "\u{301}", "🦀", "!"]"#);
    let src = r#"
fn main() -> Str {
    let s = "añ日🦀";
    let mut out = "";
    for c in s.chars() {
        out = out + c.len().to_str() + ",";
    }
    out + s.chars().len().to_str() + "," + s.chars().join("")
}"#;
    assert_eq!(shows(src), "1,2,3,4,4,añ日🦀");
    let (msg, hint) = rejects(r#"fn main() { "a".chars(1); }"#);
    assert_eq!(msg, "`chars` takes 0 arguments, found 1");
    assert_eq!(
        hint.as_deref(),
        Some("`Str.chars` is declared as `chars() -> List<Str>`")
    );
    let (msg, at) = fails(r#"fn main() -> Int { "abc".split("").len() }"#);
    assert_eq!(
        msg,
        "`split` needs a non-empty separator; to split into characters, use `s.chars()`"
    );
    assert_eq!(at, r#""abc".split("")"#);
}

/// L22: `for b in bytes`, each byte as an `Int` in order, over the value as the loop started.
#[test]
fn for_over_bytes() {
    let src = r#"
fn main() -> List<Int> {
    let mut out: List<Int> = [];
    for b in "".to_bytes() { out.push(b); }
    let mut bs = "".to_bytes();
    bs.push(0);
    bs.push(255);
    bs.push(7);
    for b in bs { out.push(b); }
    out
}"#;
    assert_eq!(shows(src), "[0, 255, 7]");
    // Other variables change inside the loop; the bytes themselves change too, but the loop
    // runs over the value it started with.
    let src = r#"
fn main() -> Str {
    let mut b = "aé".to_bytes();
    let mut sum = 0;
    let mut n = 0;
    for x in b {
        sum += x;
        n = n + 1;
        b.push(x);
    }
    sum.to_str() + "," + n.to_str() + "," + b.len().to_str()
}"#;
    assert_eq!(shows(src), "461,3,6");
    // `break`, `continue`, nesting, and an expression evaluated once.
    let src = r#"
fn bytes(n: Int) -> Bytes { let mut b = "".to_bytes(); for i in 0..n { b.push(i * 10); } b }
fn main() -> Str {
    let mut s = "";
    for x in bytes(6) {
        if x == 10 { continue; }
        if x == 40 { break; }
        for y in bytes(2) { s = s + (x + y).to_str() + " "; }
    }
    s
}"#;
    assert_eq!(shows(src), "0 10 20 30 30 40 ");
}

/// L29: checked arithmetic is `None` on overflow; `pow` and `abs` stop the run on it, as `+`.
#[test]
fn checked_arithmetic_pow_and_abs() {
    let src = r#"
fn main() -> List<Option<Int>> {
    let max = 9223372036854775807;
    let min = -max - 1;
    [max.checked_add(1), max.checked_add(0), min.checked_add(-1), min.checked_add(max),
     min.checked_sub(1), max.checked_sub(-1), 0.checked_sub(max),
     max.checked_mul(2), min.checked_mul(-1), min.checked_mul(1), (-3).checked_mul(4)]
}"#;
    assert_eq!(
        shows(src),
        "[None, Some(9223372036854775807), None, Some(-1), None, None, Some(-9223372036854775807), None, None, Some(-9223372036854775808), Some(-12)]"
    );
    let src = r#"
fn main() -> List<Int> {
    let max = 9223372036854775807;
    [2.pow(10), (-3).pow(3), 0.pow(0), 7.pow(0), 0.pow(9), 1.pow(max), (-1).pow(max), (-1).pow(max - 1),
     2.pow(62), (-2).pow(63), (-7).abs(), 7.abs(), 0.abs(), max.abs(), (-max).abs()]
}"#;
    assert_eq!(
        shows(src),
        "[1024, -27, 1, 1, 0, 1, -1, 1, 4611686018427387904, -9223372036854775808, 7, 7, 0, 9223372036854775807, 9223372036854775807]"
    );
    let overflow = |at: &str| (String::from("Int overflow"), at.to_string());
    assert_eq!(fails("fn main() -> Int { 2.pow(63) }"), overflow("2.pow(63)"));
    assert_eq!(
        fails("fn main() -> Int { 3.pow(9223372036854775807) }"),
        overflow("3.pow(9223372036854775807)")
    );
    assert_eq!(
        fails("fn main() -> Int { let min = -9223372036854775807 - 1; min.abs() }"),
        overflow("min.abs()")
    );
    assert_eq!(
        fails("fn main() -> Int { 2.pow(-1) }"),
        ("Int.pow(-1): the exponent must be 0 or more".into(), "2.pow(-1)".into())
    );
    let (msg, _) = rejects("fn main() -> Int { 1.checked_add(2) }");
    assert_eq!(msg, "expected Int, found Option<Int>");
}

/// L29: the bitwise methods, as Rust's on `i64`; a shift count outside 0 to 63 stops the run.
#[test]
fn bitwise_methods() {
    let src = r#"
fn main() -> List<Int> {
    let max = 9223372036854775807;
    let min = -max - 1;
    [12.bit_and(10), 12.bit_or(3), 12.bit_xor(10), 5.bit_xor(-1), min.bit_and(-1), max.bit_or(min),
     1.shl(0), 1.shl(63), 3.shl(62), max.shl(1), (-1).shl(63),
     min.shr(63), min.shr(1), max.shr(62), (-8).shr(1), (-1).shr(63), 8.shr(0)]
}"#;
    assert_eq!(
        shows(src),
        "[8, 15, 6, -6, -9223372036854775808, -1, 1, -9223372036854775808, -4611686018427387904, -2, -9223372036854775808, -1, -4611686018427387904, 1, -4, -1, 8]"
    );
    let shl = fails("fn main() -> Int { 1.shl(64) }");
    assert_eq!(
        shl,
        ("Int.shl(64): the count must be 0 to 63".into(), "1.shl(64)".into())
    );
    let shr = fails("fn main() -> Int { 1.shr(-1) }");
    assert_eq!(shr.0, "Int.shr(-1): the count must be 0 to 63");
    let big = fails("fn main() -> Int { let n = 4294967296; 1.shl(n) }");
    assert_eq!(big.0, "Int.shl(4294967296): the count must be 0 to 63");
}

/// L29: `url_decode` (`%XX` either case, `+` kept, `None` when not UTF-8 or a `%` lacks two
/// hex digits) and `url_encode` (all but RFC 3986 unreserved, uppercase).
#[test]
fn url_encoding() {
    let src = r#"
fn main() -> List<Option<Str>> {
    ["".url_decode(), "a+b%20c".url_decode(), "%C3%a9%2f%2F".url_decode(), "%zz".url_decode(), "%e9".url_decode(),
     "%".url_decode(), "%4".url_decode(), "ab%".url_decode(), "%41%".url_decode(), "%+1".url_decode(), "%00".url_decode(),
     "é ✓".url_decode()]
}"#;
    assert_eq!(
        shows(src),
        r#"[Some(""), Some("a+b c"), Some("é//"), None, None, None, None, None, None, None, Some("\0"), Some("é ✓")]"#
    );
    // `form_decode` (#320): `+` is a space first, so `%2B` stays a `+`.
    let src = r#"
fn main() -> List<Option<Str>> {
    ["a+b%20c".form_decode(), "%2B".form_decode(), "+%2b+".form_decode(), "q=a+%26+b".form_decode(),
     "".form_decode(), "%zz".form_decode(), "+%e9".form_decode(), "%+".form_decode()]
}"#;
    assert_eq!(
        shows(src),
        r#"[Some("a b c"), Some("+"), Some(" + "), Some("q=a & b"), Some(""), None, None, None]"#
    );
    let src = r#"
fn main() -> List<Str> {
    let all = "AZaz09-._~ !#\"$%&'()*+,/:;=?@[]é😀";
    [all.url_encode(), "".url_encode(), (all.url_encode().url_decode() == Some(all)).to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["AZaz09-._~%20%21%23%22%24%25%26%27%28%29%2A%2B%2C%2F%3A%3B%3D%3F%40%5B%5D%C3%A9%F0%9F%98%80", "", "true"]"#
    );
}

/// L29: `iso_utc` over years 0000 to 9999, and `parse_iso_utc`, its inverse, which also takes a
/// date alone.
#[test]
fn iso_dates() {
    let src = r#"
fn main() -> List<Str> {
    [0.iso_utc(), (-1).iso_utc(), 1767225600000.iso_utc(), 951782400000.iso_utc(), 1709164800000.iso_utc(),
     253402300799999.iso_utc(), (-62167219200000).iso_utc(), (-62135596800001).iso_utc(), 1234.iso_utc()]
}"#;
    assert_eq!(
        shows(src),
        r#"["1970-01-01T00:00:00.000Z", "1969-12-31T23:59:59.999Z", "2026-01-01T00:00:00.000Z", "2000-02-29T00:00:00.000Z", "2024-02-29T00:00:00.000Z", "9999-12-31T23:59:59.999Z", "0000-01-01T00:00:00.000Z", "0000-12-31T23:59:59.999Z", "1970-01-01T00:00:01.234Z"]"#
    );
    let src = r#"
fn main() -> List<Option<Int>> {
    ["1970-01-01".parse_iso_utc(), "1970-01-01T00:00:00.000Z".parse_iso_utc(), "2024-02-29".parse_iso_utc(),
     "9999-12-31T23:59:59.999Z".parse_iso_utc(), "0000-01-01".parse_iso_utc(), "1969-12-31T23:59:59.999Z".parse_iso_utc(),
     "2026-02-30".parse_iso_utc(), "2023-02-29".parse_iso_utc(), "1900-02-29".parse_iso_utc(), "2000-02-29".parse_iso_utc(),
     "2026-13-01".parse_iso_utc(), "2026-00-10".parse_iso_utc(), "2026-04-31".parse_iso_utc(), "2026-01-00".parse_iso_utc(),
     "2026-01-01T24:00:00.000Z".parse_iso_utc(), "2026-01-01T00:60:00.000Z".parse_iso_utc(), "2026-01-01T00:00:60.000Z".parse_iso_utc(),
     "2026-01-01T00:00:00Z".parse_iso_utc(), "2026-01-01T00:00:00.000".parse_iso_utc(), "2026-01-01 00:00:00.000Z".parse_iso_utc(),
     "2026-1-01".parse_iso_utc(), "+026-01-01".parse_iso_utc(), "2026-01-01T00:00:00.000+00:00".parse_iso_utc(), "".parse_iso_utc(),
     "2026-01-01T00:00:00.00aZ".parse_iso_utc(), "2026-01-01T00:00:00.000z".parse_iso_utc()]
}"#;
    assert_eq!(
        shows(src),
        "[Some(0), Some(0), Some(1709164800000), Some(253402300799999), Some(-62167219200000), Some(-1), \
         None, None, None, Some(951782400000), None, None, None, None, None, None, None, Some(1767225600000), None, None, None, None, Some(1767225600000), None, None, None]"
    );
    let src = r#"
fn main() -> Bool {
    let ts = [0, -1, 1, 951782400000, 1767225600123, 253402300799999, -62167219200000, 4102444800000];
    ts.all(|t| t.iso_utc().parse_iso_utc() == Some(t))
}"#;
    assert_eq!(shows(src), "true");
    let range = "outside years 0000 to 9999";
    let late = fails("fn main() -> Str { 253402300800000.iso_utc() }");
    assert_eq!(
        late,
        (
            format!("iso_utc of 253402300800000: {range}"),
            "253402300800000.iso_utc()".into()
        )
    );
    let early = fails("fn main() -> Str { (-62167219200001).iso_utc() }");
    assert_eq!(early.0, format!("iso_utc of -62167219200001: {range}"));
}

/// L29: `unwrap` and `expect` outside a test are refused at the call. LIB9: the hint names
/// let-else and `assert(false, msg)`, which work anywhere.
#[test]
fn unwrap_is_for_tests() {
    let hint = |pat: &str| {
        Some(format!(
            "use `?`, `match`, `unwrap_or`, or `let {pat}(x) = .. else {{ return .. }}`; to stop on purpose, `assert(false, msg)`"
        ))
    };
    let cases = [
        (
            "fn main() -> Int { Some(1).unwrap() }",
            "unwrap",
            "Some",
            "Some(1).unwrap()",
        ),
        (
            "fn main() -> Int { let r: Result<Int, Str> = Ok(1); r.expect(\"one\") }",
            "expect",
            "Ok",
            "r.expect(\"one\")",
        ),
        (
            "fn f(o: Option<Int>) -> Int { o.expect(\"x\") }\nfn main() -> Int { f(Some(1)) }",
            "expect",
            "Some",
            "o.expect(\"x\")",
        ),
    ];
    for (src, name, pat, at) in cases {
        let want = format!("`{name}` is for tests; a stopped run is a 500");
        assert_eq!(rejects(src), (want, hint(pat)), "{src}");
        let d = &check(src, &CapTable::v0()).unwrap_err()[0];
        assert_eq!(&src[d.span.start..d.span.end], at, "{src}");
    }
}

/// C16: `==` and `!=` on two `Str` literals where one is a single byte and the other starts
/// with it (compiled code compared the one-byte literal against its own byte, so `"b" == "bc"`
/// was `true`). Each case runs compiled too, in the differential harness.
#[test]
fn str_equality_against_a_one_byte_literal() {
    let cases = [
        ("fn main() -> Bool { \"b\" == \"bc\" }", "false"),
        ("fn main() -> Bool { \"bc\" == \"b\" }", "false"),
        ("fn main() -> Bool { \"b\" != \"bc\" }", "true"),
        ("fn main() -> Bool { \"bc\" != \"b\" }", "true"),
        ("fn main() -> Bool { \"b\" == \"b\" }", "true"),
        ("fn main() -> Bool { \"a\" == \"b\" }", "false"),
        ("fn main() -> Bool { \"\" == \"a\" }", "false"),
        ("fn main() -> Bool { \"a\" == \"\" }", "false"),
        ("fn main() -> Bool { let s = \"bc\"; \"b\" == s }", "false"),
        ("fn main() -> Bool { let s = \"bc\"; s != \"b\" }", "true"),
        ("fn main() -> Bool { let s = \"b\"; s == \"b\" }", "true"),
        ("fn main() -> Bool { !(\"b\" == \"prefix-shared-key-2\") }", "true"),
    ];
    for (src, want) in cases {
        assert_eq!(shows(src), want, "{src}");
    }
    // kiogen's program that found it: `v1` false made `f0` skip its `if` and return the tail.
    assert_eq!(shows(C16_FOUND), "-0.5");
}

const C16_FOUND: &str = r#"
enum K { Z, One(Int), Two(Int, Option<Int>) }
fn f0(p0: Int, p1: Int, p2: Int) -> Float {
    let mut v1: Bool = (!("b" == "prefix-shared-key-2"));
    if v1 {
        return ((if v1 {
        (-(if v1 {
            match K::One(p1) {
                K::One(0) => v1 = (((1 >= p0) || (Some(p1) == Some(p2))) || ((5 - (-8)) >= p0)),
                K::Z => v1 = (!(!(1e308 != 0.49999999999999994))),
                _ => {
                v1 = ((-(p2)) <= (("a\nb\n" + "a,b")).lines().len());
            },
            }
            0.5
        } else {
            (10.0 + (1.0 % 10.0))
        }))
    } else {
        (2.5 + (0.5 / 0.0))
    }) - (1e308 % 1.0));
    }
    ((0.0 / 0.0) % ((-0.0) - (-1.0)))
}
fn main() -> Float { f0(16, 2, 3) }
"#;

/// L31: each `SqlValue` variant through each accessor; `Some` only for its own variant.
#[test]
fn sql_value_accessors() {
    let src = r#"
fn main() -> List<Str> {
    let vs = [SqlValue::Null, SqlValue::Int(3), SqlValue::Float(2.5), SqlValue::Text("t"),
              SqlValue::Blob("b".to_bytes()), SqlValue::Int(-9223372036854775807 - 1), SqlValue::Text("")];
    let mut out: List<Str> = [];
    for v in vs {
        out.push(v.is_null().to_str() + " " + v.as_int().map(|n| n.to_str()).unwrap_or("-") + " "
            + v.as_float().map(|f| f.to_str()).unwrap_or("-") + " " + v.as_str().unwrap_or("-") + " "
            + v.as_bytes().map(|b| b.to_hex()).unwrap_or("-"));
    }
    out
}"#;
    assert_eq!(
        shows(src),
        r#"["true - - - -", "false 3 - - -", "false - 2.5 - -", "false - - t -", "false - - - 62", "false -9223372036854775808 - - -", "false - -  -"]"#
    );
    let src = r#"
fn main() -> List<Option<Float>> {
    [SqlValue::Int(3).as_float(), SqlValue::Float(3.0).as_float(), SqlValue::Text("3").as_float()]
}"#;
    assert_eq!(shows(src), "[None, Some(3), None]");
    let (msg, hint) = rejects("fn main() -> Bool { SqlValue::Null.is_null(1) }");
    assert_eq!(msg, "`is_null` takes 0 arguments, found 1");
    assert_eq!(hint.unwrap(), "`SqlValue.is_null` is declared as `is_null() -> Bool`");
    let (msg, hint) = rejects("fn main() -> Option<Int> { 3.as_int() }");
    assert_eq!(msg, "no method `as_int` on Int");
    assert!(!hint.unwrap().contains("as_int"));
}

/// L31: `Json::obj()` and `with`, chained, a key replaced; the receiver is not changed.
#[test]
fn json_builder() {
    let src = r#"
fn main() -> List<Str> {
    let j = Json::obj().with("id", Json::Num(7)).with("ok", Json::Bool(true));
    let k = j.with("id", Json::Str("x")).with("a", Json::Arr([Json::Null, Json::obj()]));
    let mut c = Json::obj();
    for i in 0..20 {
        c = c.with("k" + (i % 7).to_str(), Json::Num(i));
    }
    let mut d = Json::obj();
    for i in 0..20 {
        d = d.with("k" + i.to_str(), c);
    }
    [Json::obj().to_json(), j.to_json(), k.to_json(), c.to_json(), d.get("k19").unwrap_or(Json::Null).to_json(),
     d.as_map().unwrap_or(Map::new()).len().to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["{}", "{\"id\":7,\"ok\":true}", "{\"id\":\"x\",\"ok\":true,\"a\":[null,{}]}", "{\"k0\":14,\"k1\":15,\"k2\":16,\"k3\":17,\"k4\":18,\"k5\":19,\"k6\":13}", "{\"k0\":14,\"k1\":15,\"k2\":16,\"k3\":17,\"k4\":18,\"k5\":19,\"k6\":13}", "20"]"#
    );
}

/// L31: `with` on a `Json` that is not an object stops the run at the call, naming the variant.
#[test]
fn json_with_on_a_non_object() {
    let cases: [(&'static str, &str); 6] = [
        ("fn main() -> Json { Json::Null.with(\"a\", Json::Null) }", "Null"),
        ("fn main() -> Json { Json::Bool(true).with(\"a\", Json::Null) }", "Bool"),
        ("fn main() -> Json { Json::Num(1).with(\"a\", Json::Null) }", "Num"),
        ("fn main() -> Json { Json::Float(1.5).with(\"a\", Json::Null) }", "Float"),
        ("fn main() -> Json { Json::Str(\"s\").with(\"a\", Json::Null) }", "Str"),
        (
            "fn main() -> Json { let j = Json::obj().with(\"a\", Json::Arr([])); j.get(\"a\").unwrap_or(Json::Null).with(\"b\", j) }",
            "Arr",
        ),
    ];
    for (src, variant) in cases {
        let (msg, at) = fails(src);
        assert_eq!(msg, format!("`with` on a Json that is not an object: Json::{variant}"));
        assert!(
            at.ends_with(".with(\"a\", Json::Null)") || at.ends_with(".with(\"b\", j)"),
            "{at}"
        );
        assert!(at.starts_with("Json::") || at.starts_with("j.get"), "{at}");
    }
    let (msg, hint) = rejects("fn main() -> Int { 1.with(\"a\", Json::Null) }");
    assert_eq!(msg, "no method `with` on Int");
    assert!(!hint.unwrap().contains("`with`"));
    let (msg, hint) = rejects("fn main() -> Json { Json::obj().with(1, Json::Null) }");
    assert_eq!(msg, "expected Str, found Int");
    assert!(hint.is_none_or(|h| !h.is_empty()));
    let (msg, _) = rejects("fn main() -> Json { Json::obj().with(\"a\", 1) }");
    assert_eq!(msg, "expected Json, found Int");
    let (msg, hint) = rejects("fn main() -> Json { Json::obj(1) }");
    assert_eq!(msg, "`Json::obj` takes 0 arguments, found 1");
    assert_eq!(
        hint.unwrap(),
        "write `Json::obj()`, then add keys with `.with(key, value)`"
    );
    let (msg, hint) = rejects("fn main() -> Json { Json::obj }");
    assert_eq!(msg, "unknown variant `Json::obj`");
    assert_eq!(hint.unwrap(), "`Json::obj` is a function: write `Json::obj()`");
}

/// L31: each getter on a hit, a missing key, the wrong variant and a non-object.
#[test]
fn json_getters() {
    let src = r#"
fn main() -> List<Str> {
    let j = "{\"s\":\"x\",\"n\":3,\"f\":1.5,\"b\":false,\"l\":[1,{}],\"z\":null}".parse_json().unwrap_or(Json::Null);
    let mut out: List<Str> = [];
    for o in [j, Json::Arr([j]), Json::Null, Json::Str("s")] {
        for k in ["s", "n", "f", "b", "l", "z", "missing"] {
            out.push(k + ":" + o.get_str(k).unwrap_or("-") + "," + o.get_int(k).map(|n| n.to_str()).unwrap_or("-")
                + "," + o.get_float(k).map(|n| n.to_str()).unwrap_or("-")
                + "," + o.get_bool(k).map(|n| n.to_str()).unwrap_or("-")
                + "," + o.get_list(k).map(|n| Json::Arr(n).to_json()).unwrap_or("-"));
        }
    }
    out
}"#;
    let hit = r#""s:x,-,-,-,-", "n:-,3,3,-,-", "f:-,-,1.5,-,-", "b:-,-,-,false,-", "l:-,-,-,-,[1,{}]", "z:-,-,-,-,-", "missing:-,-,-,-,-""#;
    let miss = r#""s:-,-,-,-,-", "n:-,-,-,-,-", "f:-,-,-,-,-", "b:-,-,-,-,-", "l:-,-,-,-,-", "z:-,-,-,-,-", "missing:-,-,-,-,-""#;
    assert_eq!(shows(src), format!("[{hit}, {miss}, {miss}, {miss}]"));
    let (msg, hint) = rejects("fn main() -> Option<Str> { Json::Null.get_str(1) }");
    assert_eq!(msg, "expected Str, found Int");
    assert!(hint.is_none_or(|h| !h.is_empty()));
    let (msg, _) = rejects("fn main() -> Option<Int> { Json::Null.get_str(\"a\") }");
    assert_eq!(msg, "expected Option<Int>, found Option<Str>");
}

/// L31: `to_str` on every variant of the capability error enums.
#[test]
fn error_enums_to_str() {
    let src = r#"
fn main() -> List<Str> {
    [IoErr::NotFound.to_str(), IoErr::Denied.to_str(), IoErr::TooLarge.to_str(), IoErr::InvalidPath.to_str(),
     IoErr::Exists.to_str(),
     HttpErr::Denied.to_str(), HttpErr::Timeout.to_str(), HttpErr::TooLarge.to_str(), HttpErr::Status(404).to_str(),
     HttpErr::Status(-1).to_str(), HttpErr::Invalid.to_str(), HttpErr::Unreachable.to_str(),
     WebErr::AlreadySent.to_str(), WebErr::Invalid.to_str(),
     KvErr::TooLarge.to_str(), KvErr::Full.to_str(), KvErr::NotInt.to_str(), KvErr::Overflow.to_str(),
     DbErr::Invalid("near \"SELEC\": syntax error").to_str(), DbErr::Denied.to_str(), DbErr::Busy.to_str(),
     DbErr::TooLarge.to_str(), DbErr::Constraint("UNIQUE constraint failed: t.id").to_str(), DbErr::Invalid("").to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["not found", "denied", "too large", "invalid path", "already exists", "denied", "timed out", "too large", "status 404", "status -1", "invalid request", "unreachable", "already sent", "invalid response", "too large", "store full", "not an integer", "overflow", "invalid: near \"SELEC\": syntax error", "denied", "busy", "too large", "constraint: UNIQUE constraint failed: t.id", "invalid: "]"#
    );
    let src = r#"
fn describe(r: Result<Int, DbErr>) -> Str {
    match r { Ok(n) => n.to_str(), Err(e) => "db: " + e.to_str() }
}
fn main() -> Str { describe(Err(DbErr::Busy)) + "; " + describe(Ok(2)) }"#;
    assert_eq!(shows(src), "db: busy; 2");
    let (msg, _) = rejects("fn main() -> Str { WsErr::Closed.to_str() }");
    assert_eq!(msg, "no method `to_str` on WsErr");
}

/// L31b: `pad_start` in bytes, `Str.len()`'s unit, the last repetition cut; its errors.
#[test]
fn pad_start() {
    let src = r#"
fn main() -> List<Str> {
    ["7".pad_start(0, "0"), "7".pad_start(1, "0"), "7".pad_start(3, "0"), "abc".pad_start(2, "-"),
     "5".pad_start(6, "ab"), "5".pad_start(5, "ab"), "".pad_start(4, "xyz"), "é".pad_start(4, "0"),
     "x".pad_start(5, "é"), "é".pad_start(2, "é"), (-3).to_str().pad_start(4, "0")]
}"#;
    assert_eq!(
        shows(src),
        r#"["7", "7", "007", "abc", "ababa5", "abab5", "xyzx", "00é", "ééx", "é", "00-3"]"#
    );
    let cases: [(&'static str, &str, &str); 4] = [
        (
            "fn main() -> Str { \"7\".pad_start(-1, \"0\") }",
            "Str.pad_start(-1, ..): the width must be 0 to 2147483624",
            "\"7\".pad_start(-1, \"0\")",
        ),
        (
            "fn main() -> Str { let w = 3; \"7\".pad_start(w, \"\") }",
            "Str.pad_start: the fill must not be empty",
            "\"7\".pad_start(w, \"\")",
        ),
        (
            "fn main() -> Str { \"long\".pad_start(2, \"\") }",
            "Str.pad_start: the fill must not be empty",
            "\"long\".pad_start(2, \"\")",
        ),
        (
            "fn main() -> Str { \"x\".pad_start(4, \"é\") }",
            "Str.pad_start: the fill would be cut inside a character",
            "\"x\".pad_start(4, \"é\")",
        ),
    ];
    for (src, msg, at) in cases {
        assert_eq!(fails(src), (msg.to_string(), at.to_string()), "{src}");
    }
    let (msg, hint) = rejects("fn main() -> Str { \"7\".pad_start(\"0\", 3) }");
    assert_eq!(msg, "expected Int, found Str");
    assert!(hint.is_none_or(|h| !h.is_empty()));
    let (msg, hint) = rejects("fn main() -> Str { \"7\".pad_start(3) }");
    assert_eq!(msg, "`pad_start` takes 2 arguments, found 1");
    assert_eq!(
        hint.unwrap(),
        "`Str.pad_start` is declared as `pad_start(Int, Str) -> Str`"
    );
}

/// L31b: base64 and base64url, RFC 4648 section 10's vectors both ways, round trips of every
/// length 0 to 64, and each rejection.
#[test]
fn base64() {
    let src = r#"
fn main() -> List<Str> {
    let mut out: List<Str> = [];
    for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
        let e = s.to_bytes().to_base64();
        let u = s.to_bytes().to_base64url();
        let back = e.from_base64().and_then(|b| b.try_to_str()).unwrap_or("?");
        let back_url = u.from_base64url().and_then(|b| b.try_to_str()).unwrap_or("?");
        out.push(e + " " + u + " " + back + " " + back_url);
    }
    let mut b = "".to_bytes();
    out.push(b.to_base64() + "|" + b.to_base64url());
    for i in 0..3 { b.push(251 + i); }
    b.push(255);
    out.push(b.to_base64() + " " + b.to_base64url());
    out
}"#;
    assert_eq!(
        shows(src),
        r#"["   ", "Zg== Zg f f", "Zm8= Zm8 fo fo", "Zm9v Zm9v foo foo", "Zm9vYg== Zm9vYg foob foob", "Zm9vYmE= Zm9vYmE fooba fooba", "Zm9vYmFy Zm9vYmFy foobar foobar", "|", "+/z9/w== -_z9_w"]"#
    );
    let src = r#"
fn main() -> Int {
    let mut seed = 12345;
    let mut ok = 0;
    for n in 0..65 {
        let mut b = "".to_bytes();
        for _i in 0..n {
            seed = (seed * 1103515245 + 12345) % 2147483648;
            b.push(seed / 65536 % 256);
        }
        let e = b.to_base64();
        let u = b.to_base64url();
        if e.from_base64() == Some(b) && u.from_base64url() == Some(b) && e.len() == (n + 2) / 3 * 4
            && !u.contains("=") && e.replace("+", "-").replace("/", "_").replace("=", "") == u {
            ok += 1;
        }
    }
    ok
}"#;
    assert_eq!(shows(src), "65");
    let src = r#"
fn main() -> List<Bool> {
    [
        "Zg=".from_base64().is_none(), "Zg".from_base64().is_none(), "Zg===".from_base64().is_none(),
        "Z===".from_base64().is_none(), "====".from_base64().is_none(), "Zm9v Zg==".from_base64().is_none(),
        "Zm9v\n".from_base64().is_none(), "Zh==".from_base64().is_none(), "Zm9=".from_base64().is_none(),
        "Zm-v".from_base64().is_none(), "Zm_v".from_base64().is_none(), "Zg=a".from_base64().is_none(),
        "Zg==".from_base64url().is_none(), "Zm9+".from_base64url().is_none(), "Zm9/".from_base64url().is_none(),
        "Z".from_base64url().is_none(), "Zh".from_base64url().is_none(), "Zm9".from_base64url().is_none(),
        "Zm9v ".from_base64url().is_none(), "Zé==".from_base64().is_none(),
        "".from_base64() == Some("".to_bytes()), "".from_base64url() == Some("".to_bytes()),
        "Zm8".from_base64url() == Some("fo".to_bytes()),
    ]
}"#;
    assert_eq!(shows(src), format!("[{}]", ["true"; 23].join(", ")));
}

/// L35: `parse_iso_utc` also reads no fraction, 1 to 9 fraction digits (cut to milliseconds)
/// and a `+HH:MM`/`-HH:MM` offset (converted to UTC); every other form stays `None`.
#[test]
fn iso_dates_lenient() {
    let src = r#"
fn main() -> List<Str> {
    let forms = ["2026-11-20T10:00:00Z", "2026-11-20T10:00:00.1Z", "2026-11-20T10:00:00.12Z",
                 "2026-11-20T10:00:00.123Z", "2026-11-20T10:00:00.1239Z", "2026-11-20T10:00:00.123456789Z",
                 "2026-11-20T10:00:00+01:00", "2026-11-20T10:00:00-05:30", "2026-11-20T10:00:00+00:00",
                 "2026-11-20T10:00:00.5+23:59", "2026-11-20T10:00:00.999999999-23:59",
                 "2026-01-01T00:30:00+01:00", "2024-02-29T23:00:00-02:00", "1970-01-01T00:00:00.000Z",
                 "2026-11-20T10:00:00z", "2026-11-20T10:00:00+0100", "2026-11-20 10:00:00Z",
                 "2026-11-20T23:59:60Z", "2026-11-20T10:00:00.Z", "2026-11-20T10:00:00.1234567890Z",
                 "2026-11-20T10:00:00+24:00", "2026-11-20T10:00:00+01:60", "2026-11-20T10:00:00+1:00",
                 "2026-11-20T10:00:00", "2026-11-20T10:00:00Zx", "2026-11-20T10:00Z", "2026-11-20T10:00:00.1",
                 "2026-11-20T10:00:00.12a4Z", "2026-11-20T10:00:00+01:00Z", "2026-11-20T10:00:00 Z",
                 "2026-11-20Z", "2026-02-30T10:00:00Z"];
    forms.map(|f| match f.parse_iso_utc() { Some(t) => t.iso_utc(), None => "None" })
}"#;
    let want = [
        "2026-11-20T10:00:00.000Z",
        "2026-11-20T10:00:00.100Z",
        "2026-11-20T10:00:00.120Z",
        "2026-11-20T10:00:00.123Z",
        "2026-11-20T10:00:00.123Z",
        "2026-11-20T10:00:00.123Z",
        "2026-11-20T09:00:00.000Z",
        "2026-11-20T15:30:00.000Z",
        "2026-11-20T10:00:00.000Z",
        "2026-11-19T10:01:00.500Z",
        "2026-11-21T09:59:00.999Z",
        "2025-12-31T23:30:00.000Z",
        "2024-03-01T01:00:00.000Z",
        "1970-01-01T00:00:00.000Z",
    ];
    let shown: Vec<String> = (want.iter().map(|w| format!("{w:?}")))
        .chain(std::iter::repeat_n("\"None\"".to_string(), 18))
        .collect();
    assert_eq!(shows(src), format!("[{}]", shown.join(", ")));
    // Today's form gives the value it gave.
    let src = r#"
fn main() -> Bool {
    "2026-11-20T10:00:00.000Z".parse_iso_utc() == Some(1795168800000)
        && "2026-11-20T10:00:00Z".parse_iso_utc() == "2026-11-20T11:00:00.000+01:00".parse_iso_utc()
}"#;
    assert_eq!(shows(src), "true");
}

/// L35: `HttpResponse.header(name)`: the first `name: value` line whose name equals `name`
/// ignoring ASCII case, its value trimmed of spaces and tabs.
#[test]
fn response_header() {
    let src = r#"
fn main() -> List<Option<Str>> {
    let r = HttpResponse { status: 200, body: "".to_bytes(),
        headers: ["content-type: text/plain", "x-a:  one \t", "x-a: two", "empty:", "no colon", "x-url: http://h:1/é", "ab: c"] };
    [r.header("Content-Type"), r.header("X-A"), r.header("x-a"), r.header("empty"), r.header("no colon"),
     r.header("x-url"), r.header("missing"), r.header(""), r.header("a"), r.header("ab: c"),
     HttpResponse { status: 204, headers: [], body: "".to_bytes() }.header("x")]
}"#;
    assert_eq!(
        shows(src),
        r#"[Some("text/plain"), Some("one"), Some("one"), Some(""), None, Some("http://h:1/é"), None, None, None, None, None]"#
    );
    let (msg, hint) = rejects(
        r#"fn main() -> Int { let r = HttpResponse { status: 1, headers: [], body: "".to_bytes() }; r.header(1).len() }"#,
    );
    assert_eq!(msg, "expected Str, found Int");
    assert_eq!(
        hint.as_deref(),
        Some("`HttpResponse.header` is declared as `header(Str) -> Option<Str>`")
    );
}

/// Grants `req: Incoming` and `res: Outgoing`: a request with three headers.
struct Request;

impl Caps for Request {
    fn has(&self, name: &str, ty: &str) -> bool {
        matches!((name, ty), ("req", "Incoming") | ("res", "Outgoing"))
    }

    fn call(&mut self, cap: &str, method: &str, _: Vec<Value>) -> Result<Value, String> {
        let strs = |v: &[&str]| Value::List(v.iter().map(|s| Value::Str((*s).into())).collect::<Vec<_>>().into());
        match (cap, method) {
            ("req", "header_names") => Ok(strs(&["host", "x-n", "x-n"])),
            ("req", "header_values") => Ok(strs(&["example", "1", "2"])),
            _ => Err(format!("unsupported call `{cap}.{method}`")),
        }
    }
}

/// L35: `Incoming.header(name)` reads `header_names` and `header_values`: the first match
/// ignoring ASCII case. The differential test runs this program on its own request.
#[test]
fn incoming_header() {
    let src = r#"
fn main(req: Incoming, res: Outgoing) -> List<Option<Str>> {
    [req.header("X-N"), req.header("host"), req.header("HOST"), req.header("nope"), req.header("")]
}"#;
    let p = check(src, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let v = run(&p, &mut Request).unwrap_or_else(|e| panic!("{}", e.msg));
    assert_eq!(
        p.display(&v),
        r#"[Some("1"), Some("example"), Some("example"), None, None]"#
    );
    assert_eq!(lang::report(&p), "main : req header_names header_values");
    let (msg, hint) = rejects("fn main(req: Incoming, res: Outgoing) -> Int { req.headr(\"a\").len() }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        ("no method `headr` on Incoming", Some("did you mean `header`?"))
    );
}

/// L37: a byte literal is an `Int` wherever one goes: arithmetic, `==` on a `Bytes` element, a
/// `match` pattern, a `const`, `push`.
#[test]
fn byte_literals() {
    let src = r#"
const QUOTE: Int = b'"';
fn kind(c: Int) -> Str {
    match c {
        b',' => "comma",
        b'\n' | b'\r' => "eol",
        b'\x00' => "nul",
        _ => if c >= b'0' && c <= b'9' { "digit" } else { "other" },
    }
}
fn main() -> List<Str> {
    let line = "7,\"x\"\r\n".to_bytes();
    let mut out: List<Str> = [];
    for c in line {
        out.push(kind(c));
    }
    let mut b = "".to_bytes();
    b.push(b'h');
    b.push(b'\x69');
    b.push(b'\\');
    b.push(b'\'');
    out.push(b.to_str());
    out.push((b'7' - b'0').to_str());
    out.push((line[2] == QUOTE).to_str());
    out.push([b'\t', b'\xff', b'~'].map(|n| n.to_str()).join(" "));
    out
}"#;
    assert_eq!(
        shows(src),
        r#"["digit", "comma", "other", "other", "other", "eol", "eol", "hi\\'", "7", "true", "9 255 126"]"#
    );
    let (msg, _) = rejects("fn main() -> Str { b'a' }");
    assert_eq!(msg, "expected Str, found Int");
}

/// L39: `checked_pow` is `None` on overflow, as `checked_mul`; a negative exponent stops the
/// run, as `pow`'s does.
#[test]
fn checked_pow() {
    let src = r#"
fn main() -> List<Option<Int>> {
    let max = 9223372036854775807;
    [2.checked_pow(10), 2.checked_pow(62), 2.checked_pow(63), (-2).checked_pow(63), 0.checked_pow(0),
     1.checked_pow(max), (-1).checked_pow(max), 3.checked_pow(max), 10.checked_pow(18), 10.checked_pow(19)]
}"#;
    assert_eq!(
        shows(src),
        "[Some(1024), Some(4611686018427387904), None, Some(-9223372036854775808), Some(1), Some(1), Some(-1), None, Some(1000000000000000000), None]"
    );
    assert_eq!(
        fails("fn main() -> Option<Int> { 2.checked_pow(-1) }"),
        (
            "Int.checked_pow(-1): the exponent must be 0 or more".into(),
            "2.checked_pow(-1)".into()
        )
    );
}

/// L39: `cmp` is -1, 0 or 1; on `Str` by UTF-8 bytes, as `<`.
#[test]
fn cmp() {
    let src = r#"
fn main() -> List<Int> {
    let max = 9223372036854775807;
    let min = -max - 1;
    [1.cmp(2), 2.cmp(1), 3.cmp(3), min.cmp(max), max.cmp(min), (-1).cmp(0),
     "a".cmp("b"), "b".cmp("a"), "a".cmp("a"), "".cmp("a"), "ab".cmp("a"), "B".cmp("a"), "é".cmp("z"), "".cmp("")]
}"#;
    assert_eq!(shows(src), "[-1, 1, 0, -1, 1, -1, -1, 1, 0, -1, 1, -1, 1, 0]");
    let src = r#"
fn main() -> List<Str> {
    let mut xs = ["pear", "apple", "fig", "apple"];
    xs.sort_by(|a, b| a.len().cmp(b.len()) < 0 || (a.len() == b.len() && a.cmp(b) < 0));
    xs
}"#;
    assert_eq!(shows(src), r#"["fig", "pear", "apple", "apple"]"#);
    let (msg, hint) = rejects("fn main() -> Int { 1.cmp(\"a\") }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "expected Int, found Str",
            Some("`Int.cmp` is declared as `cmp(Int) -> Int`")
        )
    );
}

/// L39: `repeat` of a `Str`; a negative count, or a result over 2^31 - 1 bytes (as
/// `pad_start`'s width), stops the run.
#[test]
fn repeat() {
    let src = r#"
fn main() -> List<Str> {
    ["ab".repeat(3), "x".repeat(0), "".repeat(9223372036854775807), "é".repeat(2), "-".repeat(1)]
}"#;
    assert_eq!(shows(src), r#"["ababab", "", "", "éé", "-"]"#);
    assert_eq!(
        fails("fn main() -> Str { \"a\".repeat(-1) }"),
        (
            "Str.repeat(-1): the count must be 0 or more".into(),
            "\"a\".repeat(-1)".into()
        )
    );
    let size = |n: &str| format!("Str.repeat({n}): the result would be over 2147483624 bytes");
    assert_eq!(
        fails("fn main() -> Str { \"ab\".repeat(1073741824) }"),
        (size("1073741824"), "\"ab\".repeat(1073741824)".into())
    );
    assert_eq!(
        fails("fn main() -> Str { \"abc\".repeat(9223372036854775807) }"),
        (
            size("9223372036854775807"),
            "\"abc\".repeat(9223372036854775807)".into()
        )
    );
}

/// L64: `xs.repeat(n)`, a new list of `xs`'s elements `n` times; `xs` is unchanged, so the call
/// alone is refused. A negative count, or a result over 268435455 elements, stops the run.
#[test]
fn list_repeat() {
    let src = r#"
struct P { name: Str, tags: List<Str> }
struct R { a: List<Int>, b: List<Int>, zero: List<Int>, one: List<Str>, empty: List<Int>, huge: List<Str>,
           strs: List<Str>, lists: List<List<Str>>, ps: List<P>, keep: List<List<Str>> }
fn main() -> R {
    let keep = [["w"], ["x", "y"]];
    let mut lists = keep.repeat(2);
    lists[0].push("z");
    let mut ps = [P { name: "p".repeat(2), tags: ["t"] }].repeat(2);
    ps[1].tags.push("u");
    let e: List<Int> = [];
    let none: List<Str> = [];
    R { a: [0].repeat(3), b: [1, 2].repeat(2), zero: [7].repeat(0), one: ["s" + "t"].repeat(1), empty: e.repeat(5),
        huge: none.repeat(9223372036854775807), strs: ["a", "b".repeat(2)].repeat(2), lists: lists, ps: ps,
        keep: keep }
}"#;
    assert_eq!(
        shows(src),
        r#"R { a: [0, 0, 0], b: [1, 2, 1, 2], zero: [], one: ["st"], empty: [], huge: [], strs: ["a", "bb", "a", "bb"], lists: [["w", "z"], ["x", "y"], ["w"], ["x", "y"]], ps: [P { name: "pp", tags: ["t"] }, P { name: "pp", tags: ["t", "u"] }], keep: [["w"], ["x", "y"]] }"#
    );
    assert_eq!(
        fails("fn main() -> List<Int> { [1].repeat(-1) }"),
        (
            "List.repeat(-1): the count must be 0 or more".into(),
            "[1].repeat(-1)".into()
        )
    );
    let size = |n: &str| format!("List.repeat({n}): the result would be over 268435455 elements");
    assert_eq!(
        fails("fn main() -> List<Int> { [1, 2].repeat(134217728) }"),
        (size("134217728"), "[1, 2].repeat(134217728)".into())
    );
    assert_eq!(
        fails("fn main() -> List<Int> { [1].repeat(9223372036854775807) }"),
        (size("9223372036854775807"), "[1].repeat(9223372036854775807)".into())
    );
    let src = "fn main() -> Int {\n    let xs = [1];\n    xs.repeat(2);\n    xs.len()\n}";
    let d = check(src, &CapTable::v0()).unwrap_err();
    assert_eq!(
        (
            d[0].msg.as_str(),
            d[0].hint.as_deref(),
            &src[d[0].span.start..d[0].span.end]
        ),
        (
            "`List.repeat(..)` returns the repeated list and leaves its receiver as it is",
            Some("use the result: `let ys = xs.repeat(n);`"),
            "xs.repeat(2)"
        )
    );
    assert_eq!(
        rejects("fn main() -> List<Int> { [1].repeat(\"2\") }").0,
        "expected Int, found Str"
    );
}

/// L39: `find_any(set, from)`: the first index at or after `from` whose byte is in `set`;
/// `from` is 0 to the length.
#[test]
fn find_any() {
    let src = r#"
fn main() -> List<Option<Int>> {
    let b = "a,b\"c\r\n".to_bytes();
    let set = ",\"\r\n".to_bytes();
    let mut hi = "x".to_bytes();
    hi.push(b'\xff');
    [b.find_any(set, 0), b.find_any(set, 1), b.find_any(set, 2), b.find_any(set, 4), b.find_any(set, 6),
     b.find_any(set, 7), b.find_any("".to_bytes(), 0), b.find_any("z".to_bytes(), 0),
     "".to_bytes().find_any(set, 0), hi.find_any(hi.slice(1, 2), 0), b.find_any("cba".to_bytes(), 1)]
}"#;
    assert_eq!(
        shows(src),
        "[Some(1), Some(1), Some(3), Some(5), Some(6), None, None, None, None, Some(1), Some(2)]"
    );
    assert_eq!(
        fails("fn main() -> Option<Int> { \"ab\".to_bytes().find_any(\",\".to_bytes(), 3) }"),
        (
            "find_any from 3 out of bounds for length 2".into(),
            "\"ab\".to_bytes().find_any(\",\".to_bytes(), 3)".into()
        )
    );
    assert_eq!(
        fails("fn main() -> Option<Int> { \"ab\".to_bytes().find_any(\",\".to_bytes(), -1) }").0,
        "find_any from -1 out of bounds for length 2"
    );
    let (msg, hint) = rejects("fn main() -> Option<Int> { \"ab\".to_bytes().find_any(\",\".to_bytes()) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`find_any` takes 2 arguments, found 1",
            Some("`Bytes.find_any` is declared as `find_any(Bytes, Int) -> Option<Int>`")
        )
    );
}

/// L46: `utf8_valid_up_to()`, the longest valid UTF-8 prefix's length, as Rust's
/// `Utf8Error::valid_up_to`: truncated sequences, overlong and surrogate encodings, bytes that
/// never start a character.
#[test]
fn utf8_valid_up_to() {
    let src = r#"
fn h(s: Str) -> Bytes { s.from_hex().unwrap_or("".to_bytes()) }
fn main() -> List<Int> {
    [h("").utf8_valid_up_to(), "hé€😀".to_bytes().utf8_valid_up_to(), h("61c3").utf8_valid_up_to(),
     h("6162e282").utf8_valid_up_to(), h("f09f98").utf8_valid_up_to(), h("c080").utf8_valid_up_to(),
     h("61e08080").utf8_valid_up_to(), h("f0808080").utf8_valid_up_to(), h("eda080").utf8_valid_up_to(),
     h("616263ff").utf8_valid_up_to(), h("f4908080").utf8_valid_up_to(), h("c3a980").utf8_valid_up_to(),
     h("c3a9e282ac41").utf8_valid_up_to()]
}"#;
    assert_eq!(shows(src), "[0, 10, 1, 2, 0, 0, 1, 0, 0, 3, 0, 2, 6]");
}

/// L46: `to_be_bytes(n)` and `be_int(at, n)`: unsigned for `n` 1 to 7, two's complement at 8;
/// each round-trips.
#[test]
fn be_bytes() {
    let src = r#"
fn main() -> List<Str> {
    let mut out: List<Str> = [];
    for n in 1..9 {
        let top = if n == 8 { -1 } else { (1).shl(8 * n) - 1 };
        let b = top.to_be_bytes(n);
        out.push(n.to_str() + ":" + b.to_hex() + "=" + b.be_int(0, n).to_str());
    }
    let x = 1234567890123;
    let m = (-9223372036854775807 - 1).to_be_bytes(8);
    let mut pre = "ab".to_bytes();
    pre.extend(x.to_be_bytes(6));
    out.push(x.to_be_bytes(8).to_hex() + " " + m.to_hex() + " " + m.be_int(0, 8).to_str());
    out.push((-2).to_be_bytes(8).be_int(0, 8).to_str() + " " + pre.be_int(2, 6).to_str() + " " + pre.be_int(0, 1).to_str());
    out.push((0).to_be_bytes(3).to_hex() + " " + (258).to_be_bytes(2).to_hex() + " " + pre.be_int(7, 1).to_str());
    out
}"#;
    assert_eq!(
        shows(src),
        r#"["1:ff=255", "2:ffff=65535", "3:ffffff=16777215", "4:ffffffff=4294967295", "5:ffffffffff=1099511627775", "6:ffffffffffff=281474976710655", "7:ffffffffffffff=72057594037927935", "8:ffffffffffffffff=-1", "0000011f71fb04cb 8000000000000000 -9223372036854775808", "-2 1234567890123 97", "000000 0102 203"]"#
    );
    let cases = [
        (
            "fn main() -> Bytes { (256).to_be_bytes(1) }",
            "Int.to_be_bytes(1): 256 is not 0 to 256^1 - 1; `to_be_bytes(8)` takes any Int",
        ),
        (
            "fn main() -> Bytes { (-1).to_be_bytes(7) }",
            "Int.to_be_bytes(7): -1 is not 0 to 256^7 - 1; `to_be_bytes(8)` takes any Int",
        ),
        (
            "fn main() -> Bytes { (72057594037927936).to_be_bytes(7) }",
            "Int.to_be_bytes(7): 72057594037927936 is not 0 to 256^7 - 1; `to_be_bytes(8)` takes any Int",
        ),
        (
            "fn main() -> Bytes { (1).to_be_bytes(0) }",
            "Int.to_be_bytes(0): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Bytes { (1).to_be_bytes(9) }",
            "Int.to_be_bytes(9): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().be_int(0, 0) }",
            "Bytes.be_int(0, 0): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().be_int(0, 9) }",
            "Bytes.be_int(0, 9): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().be_int(1, 2) }",
            "Bytes.be_int(1, 2): out of bounds for length 2; check `at + n <= len()` first",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().be_int(-1, 1) }",
            "Bytes.be_int(-1, 1): out of bounds for length 2; check `at + n <= len()` first",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().be_int(2, 1) }",
            "Bytes.be_int(2, 1): out of bounds for length 2; check `at + n <= len()` first",
        ),
        (
            "fn main() -> Int { \"\".to_bytes().be_int(9223372036854775807, 8) }",
            "Bytes.be_int(9223372036854775807, 8): out of bounds for length 0; check `at + n <= len()` first",
        ),
    ];
    for (src, msg) in cases {
        let (m, at) = fails(src);
        assert_eq!(m, msg, "{src}");
        assert!(at.contains("to_be_bytes(") || at.contains("be_int("), "{src}: {at}");
    }
    let (msg, hint) = rejects("fn main() -> Int { \"ab\".to_bytes().be_int(0) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`be_int` takes 2 arguments, found 1",
            Some("`Bytes.be_int` is declared as `be_int(Int, Int) -> Int`")
        )
    );
}

/// L63: `to_le_bytes(n)` and `le_int(at, n)`, `be_int`'s rules with the byte order reversed;
/// each round-trips.
#[test]
fn le_bytes() {
    let src = r#"
fn main() -> List<Str> {
    let mut out: List<Str> = [];
    for n in [1, 4, 7, 8] {
        let top = if n == 8 { -1 } else { (1).shl(8 * n) - 1 };
        let b = top.to_le_bytes(n);
        out.push(n.to_str() + ":" + b.to_hex() + "=" + b.le_int(0, n).to_str());
    }
    let b = h("0102030405060780");
    out.push(b.le_int(0, 1).to_str() + " " + b.le_int(0, 4).to_str() + " " + b.le_int(1, 7).to_str() + " " + b.le_int(0, 8).to_str());
    let xs = [0, 1, 255, 258, 1234567890123, -2, 9223372036854775807, -9223372036854775807 - 1];
    let mut ok = true;
    for x in xs {
        ok = ok && x.to_le_bytes(8).le_int(0, 8) == x && x.to_le_bytes(8).reverse() == x.to_be_bytes(8);
        if x >= 0 && x < 65536 {
            ok = ok && x.to_le_bytes(2).le_int(0, 2) == x;
        }
    }
    out.push(ok.to_str() + " " + (258).to_le_bytes(3).to_hex());
    out
}

fn h(s: Str) -> Bytes {
    s.from_hex().unwrap_or("".to_bytes())
}"#;
    assert_eq!(
        shows(src),
        r#"["1:ff=255", "4:ffffffff=4294967295", "7:ffffffffffffff=72057594037927935", "8:ffffffffffffffff=-1", "1 67305985 36036519454311170 -9221395093405892095", "true 020100"]"#
    );
    let cases = [
        (
            "fn main() -> Bytes { (256).to_le_bytes(1) }",
            "Int.to_le_bytes(1): 256 is not 0 to 256^1 - 1; `to_le_bytes(8)` takes any Int",
        ),
        (
            "fn main() -> Bytes { (-1).to_le_bytes(7) }",
            "Int.to_le_bytes(7): -1 is not 0 to 256^7 - 1; `to_le_bytes(8)` takes any Int",
        ),
        (
            "fn main() -> Bytes { (1).to_le_bytes(0) }",
            "Int.to_le_bytes(0): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Bytes { (1).to_le_bytes(9) }",
            "Int.to_le_bytes(9): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().le_int(0, 0) }",
            "Bytes.le_int(0, 0): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().le_int(0, 9) }",
            "Bytes.le_int(0, 9): the byte count must be 1 to 8",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().le_int(1, 2) }",
            "Bytes.le_int(1, 2): out of bounds for length 2; check `at + n <= len()` first",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().le_int(-1, 1) }",
            "Bytes.le_int(-1, 1): out of bounds for length 2; check `at + n <= len()` first",
        ),
        (
            "fn main() -> Int { \"\".to_bytes().le_int(9223372036854775807, 8) }",
            "Bytes.le_int(9223372036854775807, 8): out of bounds for length 0; check `at + n <= len()` first",
        ),
    ];
    for (src, msg) in cases {
        let (m, at) = fails(src);
        assert_eq!(m, msg, "{src}");
        assert!(at.contains("to_le_bytes(") || at.contains("le_int("), "{src}: {at}");
    }
    let (msg, hint) = rejects("fn main() -> Int { \"ab\".to_bytes().le_int(0) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`le_int` takes 2 arguments, found 1",
            Some("`Bytes.le_int` is declared as `le_int(Int, Int) -> Int`")
        )
    );
}

/// L66: `crc32(crc)`, CRC-32/ISO-HDLC continuing from `crc`: the check value, empty input, 1 MB
/// of zeros and of 0xFF (zlib's `crc32`), and any split continuing to the whole's value.
#[test]
fn crc32() {
    let src = r#"
fn main() -> List<Str> {
    let mut z = (0).to_be_bytes(8);
    let mut f = (-1).to_be_bytes(8);
    for i in 0..17 {
        let a = z;
        z.extend(a);
        let b = f;
        f.extend(b);
    }
    let d = "The quick brown fox jumps over the lazy dog".to_bytes();
    let whole = d.crc32(0);
    let mut bad: List<Int> = [];
    for k in 0..d.len() + 1 {
        if d.slice(k, d.len()).crc32(d.slice(0, k).crc32(0)) != whole {
            bad.push(k);
        }
    }
    ["123456789".to_bytes().crc32(0).to_str(), "".to_bytes().crc32(0).to_str(), "".to_bytes().crc32(4294967295).to_str(),
     z.len().to_str() + " " + z.crc32(0).to_str(), f.len().to_str() + " " + f.crc32(0).to_str(),
     whole.to_str() + " " + bad.len().to_str()]
}"#;
    assert_eq!(
        shows(src),
        r#"["3421780262", "0", "4294967295", "1048576 2805525020", "1048576 2506861684", "1095738169 0"]"#
    );
    for (src, msg) in [
        (
            "fn main() -> Int { \"ab\".to_bytes().crc32(-1) }",
            "crc32 start -1 is not a CRC-32 (0 to 4294967295)",
        ),
        (
            "fn main() -> Int { \"ab\".to_bytes().crc32(4294967296) }",
            "crc32 start 4294967296 is not a CRC-32 (0 to 4294967295)",
        ),
    ] {
        let (m, at) = fails(src);
        assert_eq!(m, msg, "{src}");
        assert!(at.starts_with("\"ab\".to_bytes().crc32("), "{src}: {at}");
    }
    let (msg, hint) = rejects("fn main() -> Int { \"ab\".to_bytes().crc32() }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`crc32` takes 1 arguments, found 0",
            Some("`Bytes.crc32` is declared as `crc32(Int) -> Int`")
        )
    );
    let (msg, hint) = rejects("fn main() -> Int { \"ab\".crc32(0) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "no method `crc32` on Str",
            Some("`crc32` is on Bytes: `s.to_bytes().crc32(0)`")
        )
    );
}

/// L66: `conv::crc32` on random bytes split at every point agrees with a bit-at-a-time
/// reference, and with Python's `zlib.crc32(data, start)` for starts 0, 0xFFFFFFFF and
/// 0x12345678 (the vectors: `data(n)` below in Python, run once); a start outside 32 bits is
/// `None`.
#[test]
fn crc32_matches_a_reference_and_zlib() {
    use lang::conv::crc32;
    fn bitwise(b: &[u8], crc: u32) -> u32 {
        let mut c = !crc;
        for &x in b {
            c ^= u32::from(x);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn data(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }
    let zlib: [(usize, u32, u32, u32); 28] = [
        (0, 0x00000000, 0xFFFFFFFF, 0x12345678),
        (1, 0xEC6C9856, 0xC1918824, 0xB2A0550E),
        (2, 0xF0EC95AC, 0x4ECA78AC, 0x950280A7),
        (3, 0x5897CAF4, 0x5829EC19, 0xCF20FD69),
        (4, 0xA730DBDB, 0x798BFB38, 0x29198315),
        (5, 0xC9A47A2D, 0xF07972CF, 0xB5F6BCC2),
        (7, 0x85112D4D, 0xE7820DCC, 0x2EF0D9B9),
        (8, 0xE9E9DE68, 0x7334FEFE, 0x53920999),
        (9, 0x013DF2A8, 0x18CB19F9, 0xCB3D4BF5),
        (15, 0x805D779A, 0xA8718B82, 0xB1A21540),
        (16, 0x998666BD, 0x8AC2D217, 0xFFB1A215),
        (17, 0x879E4FC4, 0xB18E4186, 0x5FF553DA),
        (23, 0xA7989AD1, 0x2AC7416A, 0x54E99733),
        (24, 0x2FC78E6D, 0x73F9BBB2, 0x61307C34),
        (31, 0x2FCF895E, 0xB939DA11, 0x40073E6B),
        (32, 0x37F89E09, 0xD10D345B, 0x6124929D),
        (33, 0x01E3E3E8, 0x8460269A, 0xF6D768B9),
        (63, 0x77D7364C, 0x60821357, 0xE2C60A6C),
        (64, 0x0D15D778, 0x87674BB1, 0x36EEE68C),
        (65, 0xA6BE28C0, 0x448C2048, 0x1C55E5F4),
        (100, 0x31E819F8, 0x579F20CD, 0xA04A7D09),
        (255, 0x6842EC83, 0x633805D0, 0x9A1F54E9),
        (256, 0xF1B3CADE, 0x03DAB079, 0x5C261F20),
        (1000, 0xE319BA59, 0x1AED5226, 0x47C9716C),
        (4095, 0xA7D5EA59, 0x9CE8C0FB, 0x057358B0),
        (4096, 0x71193A13, 0x49FAC5FD, 0xA86DC67D),
        (4097, 0x887629AC, 0xCFFC052C, 0x22A5110F),
        (65537, 0x8B039076, 0x91F12C7A, 0x92775CCD),
    ];
    for (n, z0, z1, z2) in zlib {
        let d = data(n);
        for (start, want) in [(0, z0), (0xFFFF_FFFF, z1), (0x1234_5678, z2)] {
            assert_eq!(crc32(&d, start), Some(i64::from(want)), "zlib n {n} start {start:#x}");
            assert_eq!(bitwise(&d, start as u32), want, "bitwise n {n} start {start:#x}");
        }
    }
    let d = data(300);
    for n in [0, 1, 7, 8, 9, 15, 16, 17, 40, 300] {
        let b = &d[..n];
        let whole = crc32(b, 0).unwrap();
        assert_eq!(whole, i64::from(bitwise(b, 0)), "n {n}");
        for k in 0..=n {
            let first = crc32(&b[..k], 0).unwrap();
            assert_eq!(crc32(&b[k..], first), Some(whole), "n {n} split at {k}");
        }
    }
    for bad in [-1, 1 << 32, i64::MIN, i64::MAX] {
        assert_eq!(crc32(b"ab", bad), None, "{bad}");
    }
}

/// L46: `Bytes.reverse()` returns a new value; as a statement, which would do nothing, it is
/// refused with a hint.
#[test]
fn bytes_reverse() {
    let src = r#"
fn main() -> List<Str> {
    let b = "abc".to_bytes();
    let r = b.reverse();
    let mut c = "xy".to_bytes();
    c = c.reverse();
    [b.to_str(), r.to_str(), "".to_bytes().reverse().to_hex(), "z".to_bytes().reverse().to_str(), c.to_str(),
     r.reverse().to_str()]
}"#;
    assert_eq!(shows(src), r#"["abc", "cba", "", "z", "yx", "abc"]"#);
    let src = "fn main() -> Int {\n    let b = \"ab\".to_bytes();\n    b.reverse();\n    b.len()\n}";
    let d = check(src, &CapTable::v0()).unwrap_err();
    assert_eq!(
        (
            d[0].msg.as_str(),
            d[0].hint.as_deref(),
            &src[d[0].span.start..d[0].span.end]
        ),
        (
            "`Bytes.reverse()` returns the reversed bytes and leaves its receiver as it is",
            Some("use the result: `b = b.reverse();` (a `List`'s `reverse` changes it in place)"),
            "b.reverse()"
        )
    );
}

/// L46: `Str.byte_at(i)`, the byte at `i` without copying; out of range as `Bytes` indexing.
#[test]
fn str_byte_at() {
    let src = r#"
fn main() -> List<Int> {
    let s = "aé";
    let mut sum = 0;
    let mut i = 0;
    while i < s.len() { sum += s.byte_at(i); i += 1; }
    [s.byte_at(0), s.byte_at(1), s.byte_at(2), sum]
}"#;
    assert_eq!(shows(src), "[97, 195, 169, 461]");
    assert_eq!(
        fails("fn main() -> Int { \"ab\".byte_at(2) }"),
        ("index 2 out of bounds for length 2".into(), "\"ab\".byte_at(2)".into())
    );
    assert_eq!(
        fails("fn main() -> Int { \"\".byte_at(-1) }").0,
        "index -1 out of bounds for length 0"
    );
    let (msg, hint) = rejects("fn main() -> Int { \"ab\".byte_at(\"0\") }");
    assert_eq!(msg, "expected Int, found Str");
    assert!(hint.is_some_and(|h| h.contains("byte_at(Int) -> Int")));
}

/// L48: `x.within(lo, hi)` is `lo + ((x - lo) mod (hi - lo))`, a Euclidean remainder: in range
/// for every receiver, the smallest and largest `Int` included, for ranges spanning more than
/// `i64::MAX`, and `x` itself whenever `lo <= x < hi`.
#[test]
fn int_within() {
    let src = r#"
fn main() -> List<List<Int>> {
    let mn = -9223372036854775807 - 1;
    let mx = 9223372036854775807;
    let xs = [mn, mn + 1, -1, 0, 1, 7, mx - 1, mx];
    let ranges = [[0, 10], [-5, 5], [mn, mx], [-1, mx], [mn, 0], [mn, mn + 1], [3, 4], [-100, -90], [mn + 5, mx]];
    let mut out: List<List<Int>> = [];
    for r in ranges {
        let mut row: List<Int> = [];
        for x in xs {
            let v = x.within(r[0], r[1]);
            if v < r[0] || v >= r[1] || (x >= r[0] && x < r[1] && v != x) { return [[x, r[0], r[1], v]]; }
            row.push(v);
        }
        // At both ends of the range, and one past each: the ends are kept, the outside wraps.
        for x in [r[0], r[1] - 1] {
            if x.within(r[0], r[1]) != x { return [[x, r[0], r[1]]]; }
        }
        out.push(row);
    }
    let ends = [(-100).within(-100, -90), (-91).within(-100, -90), (-90).within(-100, -90), (-101).within(-100, -90),
                (mx - 1).within(-1, mx), (-1).within(-1, mx), mx.within(-1, mx), mn.within(mn + 5, mx), (mn + 5).within(mn + 5, mx)];
    out.push(ends);
    out
}"#;
    assert_eq!(
        shows(src),
        "[[2, 3, 9, 0, 1, 7, 6, 7], [2, 3, -1, 0, 1, -3, -4, -3], \
         [-9223372036854775808, -9223372036854775807, -1, 0, 1, 7, 9223372036854775806, -9223372036854775808], \
         [0, 1, -1, 0, 1, 7, 9223372036854775806, -1], \
         [-9223372036854775808, -9223372036854775807, -1, -9223372036854775808, -9223372036854775807, -9223372036854775801, -2, -1], \
         [-9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808, -9223372036854775808], \
         [3, 3, 3, 3, 3, 3, 3, 3], [-98, -97, -91, -100, -99, -93, -94, -93], \
         [9223372036854775802, 9223372036854775803, -1, 0, 1, 7, 9223372036854775806, -9223372036854775803], \
         [-100, -91, -100, -91, 9223372036854775806, -1, -1, 9223372036854775802, -9223372036854775803]]"
    );
    let cases = [
        (
            "fn main() -> Int { (3).within(5, 5) }",
            "Int.within(5, 5): the range is empty; give `within` a non-empty range `lo < hi`",
        ),
        (
            "fn main() -> Int { (3).within(10, -10) }",
            "Int.within(10, -10): the range is empty; give `within` a non-empty range `lo < hi`",
        ),
        (
            "fn main() -> Int { (3).within(9223372036854775807, -9223372036854775807 - 1) }",
            "Int.within(9223372036854775807, -9223372036854775808): the range is empty; give `within` a non-empty range `lo < hi`",
        ),
    ];
    for (src, msg) in cases {
        let (m, at) = fails(src);
        assert_eq!(m, msg, "{src}");
        assert!(at.contains(").within("), "{src}: {at}");
    }
    let (msg, hint) = rejects("fn main() -> Int { (3).within(10) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`within` takes 2 arguments, found 1",
            Some("`Int.within` is declared as `within(Int, Int) -> Int`")
        )
    );
    let (msg, hint) = rejects("fn main() -> Int { (3).within(0, \"9\") }");
    assert_eq!(msg, "expected Int, found Str");
    assert!(hint.is_some_and(|h| h.contains("within(Int, Int) -> Int")));
}

/// L48: `s.into_alphabet(chars)` maps each char to `chars`' char at (code point mod count):
/// the char count is kept and every char is in `chars`, for ASCII and multi-byte alphabets.
#[test]
fn str_into_alphabet() {
    let src = r#"
fn main() -> List<Str> {
    let s = "héllo😀€";
    [ "".into_alphabet("abc"), "hello world".into_alphabet("abc"), s.into_alphabet("abc"),
      s.into_alphabet("é€😀x"), "anything!".into_alphabet("z"), "ab".into_alphabet("ab"),
      "a\nb\tc".into_alphabet("0123456789"),
      (s.into_alphabet("é€😀x").chars().len() == s.chars().len()).to_str(),
      s.into_alphabet("é€😀x").chars().all(|c| "é€😀x".contains(c)).to_str() ]
}"#;
    assert_eq!(
        shows(src),
        r#"["", "ccaaaccaaab", "ccaaaba", "é€ééxéé", "zzzzzzzzz", "ba", "70899", "true", "true"]"#
    );
    assert_eq!(
        fails("fn main() -> Str { \"ab\".into_alphabet(\"\") }"),
        (
            "Str.into_alphabet(\"\"): the alphabet is empty; give `into_alphabet` at least one character".into(),
            "\"ab\".into_alphabet(\"\")".into()
        )
    );
    assert_eq!(
        fails("fn main() -> Str { \"\".into_alphabet(\"\") }").0,
        "Str.into_alphabet(\"\"): the alphabet is empty; give `into_alphabet` at least one character"
    );
    let (msg, hint) = rejects("fn main() -> Str { \"ab\".into_alphabet(1) }");
    assert_eq!(msg, "expected Str, found Int");
    assert!(hint.is_some_and(|h| h.contains("into_alphabet(Str) -> Str")));
    let (msg, hint) = rejects("fn main() -> Str { \"ab\".into_alphabet() }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`into_alphabet` takes 1 arguments, found 0",
            Some("`Str.into_alphabet` is declared as `into_alphabet(Str) -> Str`")
        )
    );
}

/// L42: `xs.extend(ys)` appends `ys` to a list place, in order; `ys` is unchanged, `xs.extend(xs)`
/// doubles it, and a place inside a struct or list changes only there.
#[test]
fn list_extend() {
    let src = r#"
struct Doc { items: List<Str> }
struct R { a: List<Int>, b: List<Int>, e: List<Int>, d: List<Int>, items: List<Str>, keep: List<Str>,
           nested: List<List<Int>>, inner: List<Int>, opts: List<Option<Str>> }
fn main() -> R {
    let mut a = [1];
    a.extend([2, 3]);
    let b = [4, 5];
    a.extend(b);
    a.extend([]);
    let mut e: List<Int> = [];
    e.extend(b);
    let mut d = [1, 2];
    d.extend(d);
    let mut docs = [Doc { items: ["x"] }];
    let keep = docs;
    docs[0].items.extend(["y".repeat(2), "z"]);
    let mut nested = [[1], [2]];
    let inner = nested[0];
    nested.extend([inner, [3]]);
    nested[2].push(9);
    let mut opts: List<Option<Str>> = [None];
    opts.extend([Some("o"), None]);
    R { a: a, b: b, e: e, d: d, items: docs[0].items, keep: keep[0].items, nested: nested, inner: inner, opts: opts }
}"#;
    assert_eq!(
        shows(src),
        r#"R { a: [1, 2, 3, 4, 5], b: [4, 5], e: [4, 5], d: [1, 2, 1, 2], items: ["x", "yy", "z"], keep: ["x"], nested: [[1], [2], [1, 9], [3]], inner: [1], opts: [None, Some("o"), None] }"#
    );
    assert_eq!(
        rejects("fn main() { let a = [1]; a.extend([2]); }"),
        (
            "cannot `extend` `a`, it is not `mut`".into(),
            Some("declare it with `let mut`".into())
        )
    );
    assert_eq!(
        rejects("fn main() { let mut a = [1]; a.extend([\"x\"]); }").0,
        "expected Int, found Str"
    );
    assert_eq!(
        rejects("fn main() -> List<Int> { let a = [1]; let b = [2]; a + b }"),
        (
            "`+` cannot be applied to List<Int> and List<Int>".into(),
            Some("append in place with `a.extend(b)`, `a` a `let mut` list".into())
        )
    );
    assert_eq!(
        rejects("fn main() { let mut a = [1]; a += [2]; }").1,
        Some("append in place with `a.extend(ys)`, `a` a `let mut` list".into())
    );
}

/// P21: `find_from(n, at)`: `find` in the bytes from `at` on, as an offset in the whole; `at` is
/// 0 to the length.
#[test]
fn find_from() {
    let src = r#"
fn main() -> List<Option<Int>> {
    let b = "ab--xab--yab".to_bytes();
    let d = "ab".to_bytes();
    let long = "--xab--yab".to_bytes();
    [b.find_from(d, 0), b.find_from(d, 1), b.find_from(d, 6), b.find_from(d, 11), b.find_from(d, 12),
     b.find_from("".to_bytes(), 5), b.find_from(long, 2), b.find_from(long, 3), b.find_from("b".to_bytes(), 2),
     b.find(long), b.rfind(d), b.rfind("ab--".to_bytes()), b.rfind("".to_bytes()), "".to_bytes().find_from(d, 0)]
}"#;
    assert_eq!(
        shows(src),
        "[Some(0), Some(5), Some(10), None, None, Some(5), Some(2), None, Some(6), Some(2), Some(10), Some(5), Some(12), None]"
    );
    assert_eq!(
        fails("fn main() -> Option<Int> { \"ab\".to_bytes().find_from(\"b\".to_bytes(), 3) }"),
        (
            "find_from at 3 out of bounds for length 2".into(),
            "\"ab\".to_bytes().find_from(\"b\".to_bytes(), 3)".into()
        )
    );
    assert_eq!(
        fails("fn main() -> Option<Int> { \"ab\".to_bytes().find_from(\"b\".to_bytes(), -1) }").0,
        "find_from at -1 out of bounds for length 2"
    );
    let (msg, hint) = rejects("fn main() -> Option<Int> { \"ab\".to_bytes().find_from(\"b\".to_bytes()) }");
    assert_eq!(
        (msg.as_str(), hint.as_deref()),
        (
            "`find_from` takes 2 arguments, found 1",
            Some("`Bytes.find_from` is declared as `find_from(Bytes, Int) -> Option<Int>`")
        )
    );
    let (_, hint) = rejects("fn main() -> Option<Int> { \"ab\".to_bytes().find_from(\"b\", 0) }");
    assert_eq!(
        hint.as_deref(),
        Some("`find_from` on Bytes takes Bytes: `\"b\".to_bytes()`")
    );
}

/// P21: `conv::find`, `find_from`, `rfind` and `split` (two-way) agree with a naive search on
/// every haystack up to 8 bytes and needle up to 4 over a 3-byte alphabet, where periodic
/// needles abound, and on long periodic and long-period needles.
#[test]
fn two_way_matches_naive() {
    use lang::conv::{find, find_from, rfind, split};
    fn naive(h: &[u8], n: &[u8]) -> Vec<usize> {
        (0..=h.len()).filter(|&i| h[i..].starts_with(n)).collect()
    }
    fn all(len: usize) -> Vec<Vec<u8>> {
        let mut out = vec![vec![]];
        for _ in 0..len {
            out = out
                .into_iter()
                .flat_map(|v| (b'a'..=b'c').map(move |c| [v.clone(), vec![c]].concat()))
                .collect();
        }
        out
    }
    let check = |h: &[u8], n: &[u8]| {
        let at = naive(h, n);
        assert_eq!(find(h, n), at.first().copied(), "find {h:?} {n:?}");
        assert_eq!(rfind(h, n), at.last().copied(), "rfind {h:?} {n:?}");
        for from in 0..=h.len() {
            assert_eq!(
                find_from(h, n, from),
                at.iter().copied().find(|&i| i >= from),
                "find_from {h:?} {n:?} {from}"
            );
        }
        if !n.is_empty() {
            let mut parts = vec![];
            let mut start = 0;
            for &i in &at {
                if i >= start {
                    parts.push(&h[start..i]);
                    start = i + n.len();
                }
            }
            parts.push(&h[start..]);
            assert_eq!(split(h, n), parts, "split {h:?} {n:?}");
        }
    };
    let needles: Vec<Vec<u8>> = (0..=4).flat_map(all).collect();
    for hl in 0..=8 {
        for h in all(hl) {
            for n in &needles {
                check(&h, n);
            }
        }
    }
    let periodic = b"abaabaabaabaabaabaab".repeat(3);
    let mut h = b"abaabaabaabaaba".repeat(20);
    h.extend_from_slice(&periodic);
    h.extend_from_slice(b"abaabaab");
    check(&h, &periodic);
    let long = b"\r\n------WebKitFormBoundary7MA4YWxkTrZu0gW";
    let mut h = b"\r\n----".repeat(50);
    h.extend_from_slice(long);
    h.extend_from_slice(&b"x\r\n------WebKit".repeat(9));
    h.extend_from_slice(long);
    check(&h, long);
}

/// L55: `Sha256` hashing `data` in the pieces `cuts` marks, against `data.sha256()`, for each
/// case `[len, cut, ..]` (cuts ascending; a repeated cut is an empty piece). The data is a
/// byte pattern of `len` bytes. `main` gives the cases that differ, and how many ran.
fn split_program(cases: &[Vec<usize>]) -> &'static str {
    let lists: Vec<String> = (cases.iter())
        .map(|c| format!("[{}]", c.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")))
        .collect();
    let src = format!(
        r#"
struct Out {{ bad: List<Int>, ran: Int }}
fn data(n: Int) -> Bytes {{
    let mut b = "".to_bytes();
    for i in 0..n {{ b.push((i * 31 + i / 7) % 256); }}
    b
}}
fn in_pieces(d: Bytes, cuts: List<Int>) -> Bytes {{
    let mut h = Sha256::new();
    let mut at = 0;
    for c in cuts {{ h = h.update(d.slice(at, c)); at = c; }}
    h.update(d.slice(at, d.len())).finish()
}}
fn main() -> Out {{
    let cases: List<List<Int>> = [{}];
    let mut bad: List<Int> = [];
    let mut i = 0;
    for c in cases {{
        let d = data(c[0]);
        if in_pieces(d, c.slice(1, c.len())) != d.sha256() {{ bad.push(i); }}
        i += 1;
    }}
    Out {{ bad: bad, ran: i }}
}}"#,
        lists.join(", ")
    );
    Box::leak(src.into_boxed_str())
}

#[test]
fn sha256_in_pieces_is_sha256_of_the_whole() {
    let mut cases: Vec<Vec<usize>> = vec![
        vec![0],
        vec![0, 0, 0],
        // Empty pieces at the start, middle and end; a piece of 147 bytes, over one block.
        vec![200, 0, 0, 3, 3, 150, 150, 200, 200],
        vec![64, 64],
        vec![129, 1, 129],
        vec![55, 54],
        vec![56, 55],
        // One byte at a time.
        [vec![130], (1..130).collect()].concat(),
    ];
    // Random pieces (SplitMix64, a fixed seed), lengths across the block and padding edges.
    let mut x: u64 = 0x5eed;
    let mut next = |n: usize| {
        x = x.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    for _ in 0..300 {
        let len = next(300);
        let mut cuts: Vec<usize> = (0..next(8)).map(|_| next(len + 1)).collect();
        cuts.sort();
        cases.push([vec![len], cuts].concat());
    }
    let want = format!("Out {{ bad: [], ran: {} }}", cases.len());
    assert_eq!(shows(split_program(&cases)), want);
}

#[test]
fn sha256_matches_rfc_6234() {
    let src = r#"
fn hex(h: Sha256) -> Str { h.finish().to_hex() }
fn main() -> List<Str> {
    let m448 = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_bytes();
    let m896 = "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu".to_bytes();
    let mut each = Sha256::new();
    for i in 0..m448.len() { each = each.update(m448.slice(i, i + 1)); }
    let mut a = Sha256::new();
    let thousand = "a".repeat(1000).to_bytes();
    for _ in 0..1000 { a = a.update(thousand); }
    [hex(Sha256::new()), hex(Sha256::new().update("abc".to_bytes())),
     hex(Sha256::new().update("ab".to_bytes()).update("c".to_bytes())), hex(each),
     hex(Sha256::new().update(m896.slice(0, 64)).update(m896.slice(64, m896.len()))), hex(a)]
}"#;
    let want = [
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
    ];
    let want: Vec<String> = want.iter().map(|h| format!("{h:?}")).collect();
    assert_eq!(shows(src), format!("[{}]", want.join(", ")));
}

#[test]
fn sha256_values_are_copied_and_compared() {
    let src = r#"
fn main() -> List<Bool> {
    let a = "first part, ".to_bytes();
    let h = Sha256::new().update(a);
    let h2 = h;
    let x = h.update("then x".to_bytes()).finish();
    let y = h2.update("then y".to_bytes()).finish();
    [x == "first part, then x".sha256(), y == "first part, then y".sha256(),
     h.finish() == a.sha256(), h.finish() == h.finish(), h2.finish() == a.sha256(),
     h == h2, h == Sha256::new().update("first ".to_bytes()).update("part, ".to_bytes()),
     h == h.update("".to_bytes()), h == Sha256::new(), h.finish().len() == 32]
}"#;
    assert_eq!(
        shows(src),
        "[true, true, true, true, true, true, true, true, false, true]"
    );
}

#[test]
fn sha256_rejections_teach() {
    let main = |body: &str| format!("fn main() -> Bytes {{\n    let h = Sha256::new();\n    {body}\n}}");
    let cases: [(&str, &str, &str); 9] = [
        (
            "h.update(\"text\").finish()",
            "",
            "`update` on Sha256 takes Bytes: `\"text\".to_bytes()`",
        ),
        (
            "let s = \"text\"; h.update(s).finish()",
            "",
            "`update` on Sha256 takes Bytes: `s.to_bytes()`",
        ),
        (
            "h.digest()",
            "no method `digest` on Sha256",
            "use `finish()` (`finish().to_hex()` for hex)",
        ),
        (
            "h.sum()",
            "no method `sum` on Sha256",
            "use `finish()` (`finish().to_hex()` for hex)",
        ),
        (
            "h.hexdigest()",
            "no method `hexdigest` on Sha256",
            "use `finish()` (`finish().to_hex()` for hex)",
        ),
        (
            "Sha256 {}.finish()",
            "`Sha256` has no fields",
            "start with `Sha256::new()`",
        ),
        (
            "h.update(\"x\".to_bytes());\n    h.finish()",
            "`Sha256.update(..)` returns the new state and leaves its receiver as it is",
            "use the result: `h = h.update(data);`",
        ),
        (
            "Sha256::new(1).finish()",
            "`Sha256::new` takes 0 arguments, found 1",
            "write `Sha256::new()`, then add input with `.update(bytes)`",
        ),
        (
            "Sha256::create().finish()",
            "unknown variant `Sha256::create`",
            "the only Sha256 function is `Sha256::new()`",
        ),
    ];
    for (body, msg, hint) in cases {
        let (m, h) = rejects(&main(body));
        if !msg.is_empty() {
            assert_eq!(m, msg, "{body}");
        }
        assert_eq!(h.as_deref(), Some(hint), "{body}");
    }
    let (m, h) = rejects("struct Sha256 { n: Int }\nfn main() {}");
    assert_eq!(
        (m.as_str(), h.as_deref()),
        ("`Sha256` is a built-in type", Some("rename your type"))
    );
    let (m, _) = rejects("fn main() -> Int { Sha256::new().state.len() }");
    assert_eq!(m, "no field `state` on Sha256");
    for param in ["h: Sha256", "hs: List<Sha256>", "o: Option<Sha256>"] {
        let (m, h) = rejects(&format!("fn main() {{}}\n#[test]\nfn p({param}) {{}}\n"));
        assert_eq!(
            m,
            "a test cannot generate `Sha256`: its state comes only from `Sha256::new()`"
        );
        assert_eq!(
            h.as_deref(),
            Some("take the input as `Bytes` and hash it: `Sha256::new().update(b)`")
        );
    }
}

/// L61: the 8-byte ASCII path agrees with Rust's on every ASCII byte at every position of a word,
/// and on words followed by non-ASCII text.
#[test]
fn is_alphanumeric_ascii_words() {
    let rust = |s: &str| !s.is_empty() && s.chars().all(char::is_alphanumeric);
    for c in 0u8..128 {
        for at in 0..17 {
            let mut s: Vec<u8> = b"aZ09bY18cX27dW36e".to_vec();
            s[at] = c;
            let s = String::from_utf8(s).unwrap();
            for t in [s.clone(), s.clone() + "é", s.clone() + "—"] {
                assert_eq!(lang::conv::is_alphanumeric(&t), rust(&t), "{t:?}");
            }
        }
    }
}
