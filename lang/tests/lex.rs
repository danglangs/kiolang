use lang::lex::{lex, Kind};
use lang::Span;

fn kinds(src: &str) -> Vec<Kind> {
    lex(src).unwrap().into_iter().map(|t| t.kind).collect()
}

fn ident(s: &str) -> Kind {
    Kind::Ident(s.to_string())
}

fn kw(s: &str) -> Kind {
    Kind::Keyword(s.to_string())
}

#[test]
fn identifiers() {
    assert_eq!(
        kinds("a _b C9 x_1"),
        [ident("a"), ident("_b"), ident("C9"), ident("x_1")]
    );
}

#[test]
fn keywords() {
    let src = "fn let mut if else while for in return match break continue true false struct enum";
    let toks = kinds(src);
    assert_eq!(toks.len(), 16);
    assert!(toks.iter().all(|k| matches!(k, Kind::Keyword(_))));
    assert_eq!(toks[0], kw("fn"));
    assert_eq!(toks[15], kw("enum"));
    assert_eq!(kinds("mod pub loop"), [kw("mod"), kw("pub"), kw("loop")]);
    assert_eq!(kinds("const"), [kw("const")]);
}

#[test]
fn reserved_words() {
    let src = "as async await box crate dyn extern impl move ref self Self \
               static super trait type unsafe use where yield abstract become do final macro \
               override priv typeof unsized virtual try gen union";
    let toks = kinds(src);
    assert_eq!(toks.len(), 33);
    assert!(toks.iter().all(|k| matches!(k, Kind::Reserved(_))));
    assert_eq!(kinds("impl"), [Kind::Reserved("impl".into())]);
    assert_eq!(kinds("implx"), [ident("implx")]);
}

#[test]
fn int_literals() {
    assert_eq!(
        kinds("0 42 9223372036854775807"),
        [Kind::Int(0), Kind::Int(42), Kind::Int(i64::MAX)]
    );
}

#[test]
fn int_too_large() {
    let d = lex("9223372036854775808").unwrap_err();
    assert_eq!(
        d.span,
        Span {
            start: 0,
            end: 19,
            file: 0
        }
    );
    assert!(d.msg.contains("does not fit"));
    assert_eq!(
        d.hint.as_deref(),
        Some("for Int's smallest, write `-9223372036854775808`")
    );
}

#[test]
fn str_literals() {
    assert_eq!(
        kinds(r#""" "a b" "x\ny\t\"\\" "é" "\r\0""#),
        [
            Kind::Str("".into()),
            Kind::Str("a b".into()),
            Kind::Str("x\ny\t\"\\".into()),
            Kind::Str("é".into()),
            Kind::Str("\r\0".into()),
        ]
    );
}

#[test]
fn bad_escape() {
    let d = lex(r#""a\qb""#).unwrap_err();
    assert_eq!(
        d.span,
        Span {
            start: 2,
            end: 4,
            file: 0
        }
    );
    assert_eq!(d.msg, "unknown escape `\\q`");
    assert_eq!(
        d.hint.as_deref(),
        Some("escapes are \\n \\r \\t \\0 \\\" \\\\ \\xHH (to 7f) \\u{..}")
    );
}

#[test]
fn unterminated_string() {
    let d = lex("let s = \"abc").unwrap_err();
    assert_eq!(
        d.span,
        Span {
            start: 8,
            end: 12,
            file: 0
        }
    );
    assert_eq!(d.msg, "unterminated string");
    assert_eq!(d.hint.as_deref(), Some("add a closing `\"`"));
    let d = lex("\"abc\\").unwrap_err();
    assert_eq!(d.msg, "unterminated string");
    assert_eq!(d.hint.as_deref(), Some("add a closing `\"`"));
}

#[test]
fn symbols() {
    let src = "( ) { } [ ] , ; : :: . .. -> => = += -= + - * / % == != < <= > >= && || ! ?";
    let toks = kinds(src);
    assert_eq!(toks.len(), 32);
    assert!(toks.iter().all(|k| matches!(k, Kind::Sym(_))));
    let names: Vec<_> = toks
        .iter()
        .map(|k| if let Kind::Sym(s) = k { *s } else { "" })
        .collect();
    assert_eq!(names.join(" "), src);
}

#[test]
fn symbols_without_spaces() {
    assert_eq!(
        kinds("a<=b==c::d"),
        [
            ident("a"),
            Kind::Sym("<="),
            ident("b"),
            Kind::Sym("=="),
            ident("c"),
            Kind::Sym("::"),
            ident("d")
        ]
    );
}

#[test]
fn range_is_int_dotdot_ident() {
    assert_eq!(kinds("0..n"), [Kind::Int(0), Kind::Sym(".."), ident("n")]);
}

fn float(x: f64) -> Kind {
    Kind::Float(x.to_bits())
}

#[test]
fn float_literals() {
    assert_eq!(kinds("1.5 2.0 0.25"), [float(1.5), float(2.0), float(0.25)]);
    assert_eq!(
        kinds("1e9 1.5e-3 2E+4 7e0"),
        [float(1e9), float(1.5e-3), float(2e4), float(7.0)]
    );
    assert_eq!(kinds("1e-400"), [float(0.0)]);
    assert_eq!(kinds("-1.5"), [Kind::Sym("-"), float(1.5)]);
    // Not floats: a range, a method on an `Int`, a field after a name, an `e` that is a name.
    assert_eq!(kinds("1..2"), [Kind::Int(1), Kind::Sym(".."), Kind::Int(2)]);
    assert_eq!(
        kinds("1.to_float()")[..3],
        [Kind::Int(1), Kind::Sym("."), ident("to_float")]
    );
    assert_eq!(kinds("x.5"), [ident("x"), Kind::Sym("."), Kind::Int(5)]);
    assert_eq!(kinds("xs.0"), [ident("xs"), Kind::Sym("."), Kind::Int(0)]);
    assert_eq!(kinds("1e"), [Kind::Int(1), ident("e")]);
    assert_eq!(kinds("1.5.to_str"), [float(1.5), Kind::Sym("."), ident("to_str")]);
}

#[test]
fn float_literal_errors() {
    let cases = [
        ("1.", 0, 2, "a `Float` literal needs a digit after `.`", "write `1.0`"),
        (
            "f(12.)",
            2,
            5,
            "a `Float` literal needs a digit after `.`",
            "write `12.0`",
        ),
        (".5", 0, 2, "a `Float` literal needs a digit before `.`", "write `0.5`"),
        (
            "x = .25;",
            4,
            7,
            "a `Float` literal needs a digit before `.`",
            "write `0.25`",
        ),
        (
            "1e309",
            0,
            5,
            "float literal does not fit in `Float` (f64)",
            "Float is f64: at most about 1.8e308",
        ),
    ];
    for (src, start, end, msg, hint) in cases {
        let d = lex(src).unwrap_err();
        assert_eq!((d.span.start, d.span.end), (start, end), "{src}");
        assert_eq!(d.msg, msg, "{src}");
        assert_eq!(d.hint.as_deref(), Some(hint), "{src}");
    }
}

#[test]
fn whitespace_and_comments() {
    assert_eq!(kinds("a // x \"y\n\t b // end"), [ident("a"), ident("b")]);
    assert_eq!(kinds("a / b"), [ident("a"), Kind::Sym("/"), ident("b")]);
}

#[test]
fn spans_are_byte_offsets() {
    let toks = lex("\"é\" x").unwrap();
    assert_eq!(
        toks[0].span,
        Span {
            start: 0,
            end: 4,
            file: 0
        }
    );
    assert_eq!(
        toks[1].span,
        Span {
            start: 5,
            end: 6,
            file: 0
        }
    );
}

#[track_caller]
fn rejects(src: &str, span: (usize, usize), msg: &str, hint: Option<&str>) {
    let d = lex(src).unwrap_err();
    assert_eq!(
        d.span,
        Span {
            start: span.0,
            end: span.1,
            file: 0
        }
    );
    assert_eq!(d.msg, msg);
    assert_eq!(d.hint.as_deref(), hint);
}

#[test]
fn rejects_reference() {
    rejects(
        "x: &Str",
        (3, 4),
        "kio has no references",
        Some("pass by value; use `Str` instead of `&str`"),
    );
}

/// `|` is a symbol; the parser decides whether it starts a closure. `||` stays one token.
#[test]
fn bar_and_double_bar() {
    use Kind::Sym;
    assert_eq!(kinds("|x| ||"), [Sym("|"), ident("x"), Sym("|"), Sym("||")]);
    assert_eq!(kinds("| |"), [Sym("|"), Sym("|")]);
}

#[test]
fn rejects_char_or_lifetime() {
    let msg = "kio has no chars or lifetimes";
    rejects("<'a>", (1, 2), msg, Some("use `Str`"));
    // L37: a char literal's hint is the byte literal (LIB9 gave its `Int`); the span is the literal.
    let char_hint = "for a byte, write `b'a'`; for text, a `Str`: `\"a\"`";
    rejects("'a'", (0, 3), msg, Some(char_hint));
    let quote = "for a byte, write `b'\"'`; for text, a `Str`: `\"\\\"\"`";
    rejects("x == '\"'", (5, 8), msg, Some(quote));
    let apostrophe = "for a byte, write `b'\\''`; for text, a `Str`: `\"'\"`";
    rejects("'\\''", (0, 4), msg, Some(apostrophe));
    let newline = "for a byte, write `b'\\n'`; for text, a `Str`: `\"\\n\"`";
    rejects("'\\n'", (0, 4), msg, Some(newline));
    rejects("'é'", (0, 4), msg, Some("use a `Str`: `\"é\"`"));
    // L49: a char literal written as a `\u{..}` or `\xHH` escape.
    rejects("'\\u{e9}'", (0, 8), msg, Some("use a `Str`: `\"é\"`"));
    rejects(
        "'\\x41'",
        (0, 6),
        msg,
        Some("for a byte, write `b'A'`; for text, a `Str`: `\"A\"`"),
    );
}

/// L37: `b'x'` is an `Int` token: an ASCII character or an escape.
#[test]
fn byte_literals() {
    let int = |src: &str| match kinds(src).as_slice() {
        [Kind::Int(n)] => *n,
        k => panic!("{src}: {k:?}"),
    };
    let cases = [
        ("b'a'", 97),
        ("b'0'", 48),
        ("b' '", 32),
        ("b'\"'", 34),
        ("b'~'", 126),
        ("b'\\n'", 10),
        ("b'\\r'", 13),
        ("b'\\t'", 9),
        ("b'\\\\'", 92),
        ("b'\\''", 39),
        ("b'\\\"'", 34),
        ("b'\\0'", 0),
        ("b'\\x00'", 0),
        ("b'\\x7f'", 127),
        ("b'\\xFF'", 255),
        ("b'\\xa0'", 160),
    ];
    for (src, n) in cases {
        assert_eq!(int(src), n, "{src}");
    }
    // The span is the whole literal; `b` alone and `ab'..'` are not byte literals.
    let toks = lex("x == b'\"'").unwrap();
    assert_eq!((toks[2].span.start, toks[2].span.end), (5, 9));
    assert_eq!(kinds("b[i] == b'\"'")[0], ident("b"));
    assert_eq!(kinds("b - b'0'"), [ident("b"), Kind::Sym("-"), Kind::Int(48)]);
    assert_eq!(kinds("-b'0'"), [Kind::Sym("-"), Kind::Int(48)]);
}

/// L37: what a byte literal cannot hold, at the exact span, with the fix.
#[test]
fn rejects_byte_literal() {
    let one = "a byte literal holds one ASCII character";
    rejects(
        "b'é'",
        (0, 5),
        one,
        Some("`é` is 2 bytes in UTF-8: write `\"é\".to_bytes()`; one byte is `b'\\xHH'`"),
    );
    rejects(
        "x = b'€' + 1",
        (4, 10),
        one,
        Some("`€` is 3 bytes in UTF-8: write `\"€\".to_bytes()`; one byte is `b'\\xHH'`"),
    );
    let esc = "byte escapes are \\n \\r \\t \\0 \\' \\\" \\\\ \\xHH";
    rejects("b'\\q'", (2, 4), "unknown escape `\\q`", Some(esc));
    let hex = "write two hex digits, `00` to `ff`: `b'\\x0a'`";
    rejects("b'\\xg0'", (2, 4), "`\\x` takes two hex digits", Some(hex));
    rejects("b'\\x1'", (2, 4), "`\\x` takes two hex digits", Some(hex));
    rejects("b'\\x+1'", (2, 4), "`\\x` takes two hex digits", Some(hex));
    let one_escape = "a byte literal is one character or one escape, as `b'\\x10'`";
    rejects(
        "b'\\x100'",
        (0, 8),
        "a byte literal holds one character",
        Some(one_escape),
    );
    rejects(
        "b''",
        (0, 3),
        "empty byte literal",
        Some("write one character: `b'a'`; a quote is `b'\\''`"),
    );
    rejects(
        "b'''",
        (0, 4),
        "a quote in a byte literal is escaped",
        Some("write `b'\\''`"),
    );
    rejects(
        "b'ab'",
        (0, 5),
        "a byte literal holds one character",
        Some("for several bytes, write `\"ab\".to_bytes()`"),
    );
    rejects("b'a", (0, 3), "unterminated byte literal", Some("add a closing `'`"));
    rejects("b'a\n'", (0, 3), "unterminated byte literal", Some("add a closing `'`"));
    rejects(
        "b'",
        (0, 2),
        "unterminated byte literal",
        Some("write one character: `b'a'`"),
    );
    rejects("b'\\", (0, 3), "unterminated byte literal", Some(esc));
    // Review F3: `\` before a line end is unterminated, not an unknown escape; a quote in the
    // suggested `Str` is escaped.
    rejects("b'\\\n'", (0, 3), "unterminated byte literal", Some(esc));
    rejects("b'\\\r\n'", (0, 3), "unterminated byte literal", Some(esc));
    rejects(
        "b'abc\"d'",
        (0, 8),
        "a byte literal holds one character",
        Some("for several bytes, write `\"abc\\\"d\".to_bytes()`"),
    );
    let tab = "a control character in a byte literal is escaped";
    rejects("b'\t'", (2, 3), tab, Some("write `b'\\t'`"));
    rejects("b'\u{7f}'", (2, 3), tab, Some("write `b'\\x7f'`"));
}

/// LIB9, L62: `-9223372036854775808` is one literal after a unary `-`; after an operand the hint
/// shows how to write it.
#[test]
fn smallest_int_literal() {
    assert_eq!(
        kinds("x = -9223372036854775808"),
        [ident("x"), Kind::Sym("="), Kind::Int(i64::MIN)]
    );
    assert_eq!(kinds("-9223372036854775808"), [Kind::Int(i64::MIN)]);
    let t = lex("f(- 9223372036854775808)").unwrap();
    assert_eq!((t[2].span.start, t[2].span.end), (2, 23));
    let msg = "integer literal does not fit in `Int` (i64)";
    let sub = "subtract Int's smallest in two steps: `- 9223372036854775807 - 1`";
    rejects("x -9223372036854775808", (3, 22), msg, Some(sub));
    let twice = "negating Int's smallest overflows: drop one `-`";
    rejects("- -9223372036854775808", (3, 22), msg, Some(twice));
    let paren = "put Int's smallest in parentheses: `(-9223372036854775808)`";
    rejects("-9223372036854775808.abs()", (1, 20), msg, Some(paren));
    assert_eq!(kinds("-9223372036854775808..0")[0], Kind::Int(i64::MIN));
    let max = "Int is 64-bit: at most 9223372036854775807";
    rejects("x = 9223372036854775809", (4, 23), msg, Some(max));
    let min = "for Int's smallest, write `-9223372036854775808`";
    rejects("x = 9223372036854775808", (4, 23), msg, Some(min));
}

/// L62: hex and binary `Int` literals, and `_` between digits.
#[test]
fn hex_binary_and_separators() {
    assert_eq!(
        kinds("0xEDB88320 0xff 0xFF_FF 0b1010 0b0 0x0 4_294_967_295 0_1"),
        [3988292384, 255, 65535, 10, 0, 0, 4294967295, 1].map(Kind::Int)
    );
    assert_eq!(kinds("0x7FFF_FFFF_FFFF_FFFF"), [Kind::Int(i64::MAX)]);
    assert_eq!(kinds("(-0x8000_0000_0000_0000)")[1], Kind::Int(i64::MIN));
    assert_eq!(
        kinds("-0b1000000000000000000000000000000000000000000000000000000000000000"),
        [Kind::Int(i64::MIN)]
    );
    assert_eq!(
        kinds("1_000.5 1e1_0 1_0.2_5e+0_1"),
        [float(1000.5), float(1e10), float(102.5)]
    );
    // A method call and a range still follow a literal.
    assert_eq!(kinds("0xff.abs()")[..3], [Kind::Int(255), Kind::Sym("."), ident("abs")]);
    assert_eq!(kinds("0x1..0b11"), [Kind::Int(1), Kind::Sym(".."), Kind::Int(3)]);
    let t = lex("x = 0x1F;").unwrap();
    assert_eq!((t[2].span.start, t[2].span.end), (4, 8));
}

#[test]
fn rejects_hex_binary_and_separators() {
    let past = "`0x8000000000000000` is past Int's largest, 0x7FFF_FFFF_FFFF_FFFF";
    rejects(
        "0x8000000000000000",
        (0, 18),
        past,
        Some("for Int's smallest, write `-0x8000000000000000`"),
    );
    let after = "subtract Int's smallest in two steps: `- 0x7FFF_FFFF_FFFF_FFFF - 1`";
    rejects("x -0x8000000000000000", (3, 21), past, Some(after));
    let paren = "put Int's smallest in parentheses: `(-0x8000000000000000)`";
    rejects("f(-0x8000000000000000.abs())", (3, 21), past, Some(paren));
    let ones = "`0xFFFF_FFFF_FFFF_FFFF` is past Int's largest, 0x7FFF_FFFF_FFFF_FFFF";
    rejects(
        "0xFFFF_FFFF_FFFF_FFFF",
        (0, 21),
        ones,
        Some("Int is signed 64-bit: as bits this is the Int `-1`"),
    );
    let big = "`0x1_0000_0000_0000_0000` is past Int's largest, 0x7FFF_FFFF_FFFF_FFFF";
    rejects(
        "0x1_0000_0000_0000_0000",
        (0, 23),
        big,
        Some("Int is 64-bit: at most 0x7FFF_FFFF_FFFF_FFFF"),
    );

    rejects(
        "x = 0xG1;",
        (4, 8),
        "`G` is not a hex digit",
        Some("hex digits are 0-9, a-f and A-F"),
    );
    rejects(
        "0b102",
        (0, 5),
        "`2` is not a binary digit",
        Some("binary digits are 0 and 1"),
    );
    rejects(
        "0b1a",
        (0, 4),
        "`a` is not a binary digit",
        Some("binary digits are 0 and 1"),
    );
    rejects(
        "0x;",
        (0, 2),
        "`0x` needs hex digits",
        Some("write at least one after it: `0x0`"),
    );
    rejects(
        "0b",
        (0, 2),
        "`0b` needs binary digits",
        Some("write at least one after it: `0b0`"),
    );
    rejects(
        "0x_",
        (0, 3),
        "`0x` needs hex digits",
        Some("write at least one after it: `0x0`"),
    );
    rejects(
        "0X1F",
        (0, 4),
        "a hex literal starts with a lowercase `0x`",
        Some("write `0x1F`"),
    );
    rejects(
        "0B101",
        (0, 5),
        "a binary literal starts with a lowercase `0b`",
        Some("write `0b101`"),
    );
    let octal = "kio has no octal literals";
    rejects("0o17", (0, 4), octal, Some("write it in hex or decimal: `0xF` or `15`"));
    rejects("0o9", (0, 3), octal, Some("write it in hex (`0x..`) or decimal"));
    let dot = "a hex literal is an `Int`, with no `.`";
    rejects("0x1.5", (0, 5), dot, Some("a `Float` is written in decimal, as `1.5`"));

    let fix = |s: &str| format!("`_` goes only between two digits: `{s}`");
    rejects("0x_1", (0, 4), "`_` cannot come right after `0x`", Some(&fix("0x1")));
    rejects("0b_1", (0, 4), "`_` cannot come right after `0b`", Some(&fix("0b1")));
    rejects("x = 1_;", (4, 6), "a number cannot end in `_`", Some(&fix("1")));
    rejects("0xF_", (0, 4), "a number cannot end in `_`", Some(&fix("0xF")));
    rejects(
        "1__0",
        (0, 4),
        "a number cannot have `_` twice in a row",
        Some(&fix("1_0")),
    );
    rejects(
        "0xF__F",
        (0, 6),
        "a number cannot have `_` twice in a row",
        Some(&fix("0xF_F")),
    );
    let dot = "`_` cannot be next to `.` in a number";
    rejects("1_.5", (0, 4), dot, Some(&fix("1.5")));
    rejects("1._5", (0, 4), dot, Some(&fix("1.5")));
    let e = "`_` cannot be next to `e` in a number";
    rejects("1e_3", (0, 4), e, Some(&fix("1e3")));
    rejects("1_e3", (0, 4), e, Some(&fix("1e3")));
    rejects("1.5e-_3", (0, 7), e, Some(&fix("1.5e-3")));
}

#[test]
fn rejects_block_comment() {
    rejects("a /* x */", (2, 4), "kio has no block comments", Some("use `//`"));
}

#[test]
fn rejects_other_character() {
    let hint = Some("remove it, or put it inside a string");
    rejects("a @ b", (2, 3), "unexpected character `@`", hint);
    rejects("a é", (2, 4), "unexpected character `é`", hint);
}

fn str_kind(s: &str) -> Kind {
    Kind::Str(s.to_string())
}

/// L44: `r"..."` and `r#"..."#` are a `Str` with no escapes, over lines, spanning the literal.
#[test]
fn raw_strings() {
    assert_eq!(kinds(r#"r"a""#), [str_kind("a")]);
    assert_eq!(kinds(r#"r"""#), [str_kind("")]);
    assert_eq!(kinds(r#"r"\n\q\""#), [str_kind(r"\n\q\")]);
    assert_eq!(kinds(r###"r#"{"a": "b"}"#"###), [str_kind(r#"{"a": "b"}"#)]);
    assert_eq!(kinds(r###"r##"a "# b"##"###), [str_kind(r##"a "# b"##)]);
    assert_eq!(kinds("r\"x\ny\""), [str_kind("x\ny")]);
    assert_eq!(kinds("r\"é\""), [str_kind("é")]);
    // It ends at the first `"` with its `#`s; `r`, `rx` and `br` stay identifiers.
    assert_eq!(kinds(r#"r"a" + "b""#), [str_kind("a"), Kind::Sym("+"), str_kind("b")]);
    assert_eq!(kinds("r + rx"), [ident("r"), Kind::Sym("+"), ident("rx")]);
    assert_eq!(kinds(r#"br"a""#), [ident("br"), str_kind("a")]);
    assert_eq!(kinds("x[r]"), [ident("x"), Kind::Sym("["), ident("r"), Kind::Sym("]")]);
    let toks = lex(r##"x(r#"é"#)"##).unwrap();
    assert_eq!(
        toks[2].span,
        Span {
            start: 2,
            end: 9,
            file: 0
        }
    );
    assert_eq!(toks[3].kind, Kind::Sym(")"));
}

/// L44: an unterminated raw string names its closing; `r#x` is not a raw identifier.
#[test]
fn rejects_raw_string() {
    let msg = "unterminated raw string";
    rejects(r#"x = r"abc"#, (4, 9), msg, Some("add a closing `\"`"));
    rejects(r##"r#"a" b"##, (0, 7), msg, Some("add a closing `\"#`"));
    rejects(r###"r##"a"# b"###, (0, 9), msg, Some("add a closing `\"##`"));
    let hint = "rename it; `r#` starts a raw string only as `r#\"..\"#`";
    rejects("let r#fn = 1;", (4, 6), "kio has no raw identifiers", Some(hint));
}

/// L49: `\u{..}` is a Unicode scalar value and `\xHH` an ASCII character, in a `Str` literal.
#[test]
fn unicode_and_hex_escapes() {
    assert_eq!(kinds(r#""\u{e9}""#), [str_kind("é")]);
    assert_eq!(
        kinds(r#""\u{0}\u{7F}\u{1F600}\u{10ffff}""#),
        [str_kind("\0\x7f\u{1f600}\u{10ffff}")]
    );
    assert_eq!(kinds(r#""\u{000041}b""#), [str_kind("Ab")]);
    assert_eq!(kinds(r#""\u{d7ff}\u{e000}""#), [str_kind("\u{d7ff}\u{e000}")]);
    assert_eq!(kinds(r#""a\x00\x1b[2J\x7F""#), [str_kind("a\0\x1b[2J\x7f")]);
    assert_eq!(
        kinds(r#""\x41\u{42}" + "c""#),
        [str_kind("AB"), Kind::Sym("+"), str_kind("c")]
    );
    // A raw string takes no escapes.
    assert_eq!(kinds(r#"r"\u{41}\x41""#), [str_kind(r"\u{41}\x41")]);
    let toks = lex(r#"x("é\u{e9}")"#).unwrap();
    assert_eq!((toks[2].span.start, toks[2].span.end), (2, 12));
    assert_eq!(toks[3].kind, Kind::Sym(")"));
}

/// L49: each malformed escape at its span, with the fix.
#[test]
fn rejects_unicode_and_hex_escapes() {
    let u = Some("write 1 to 6 hex digits in braces: `\\u{e9}`");
    rejects(r#""a\u41""#, (2, 4), "`\\u` takes hex digits in braces", u);
    rejects(r#""a\u{}""#, (2, 6), "`\\u{}` needs a hex digit", u);
    rejects(r#""\u{g1}""#, (4, 5), "`g` is not a hex digit", u);
    rejects(r#""\u{1_000}""#, (5, 6), "`_` is not a hex digit", u);
    rejects(r#""\u{1 }""#, (5, 6), "` ` is not a hex digit", u);
    rejects(r#""\u{é}""#, (4, 6), "`é` is not a hex digit", u);
    let close = Some("add a closing `}`: `\\u{e9}`");
    rejects(r#"x = "\u{41""#, (5, 10), "unterminated `\\u{` escape", close);
    rejects("\"\\u{41\nb\"", (1, 6), "unterminated `\\u{` escape", close);
    rejects("\"\\u{4", (1, 5), "unterminated `\\u{` escape", close);
    let last = Some("the last code point is `\\u{10ffff}`");
    rejects(
        r#""\u{0000041}""#,
        (1, 12),
        "`\\u{..}` takes at most 6 hex digits",
        last,
    );
    rejects(
        r#""\u{110000}""#,
        (1, 11),
        "`\\u{110000}` is above the last code point",
        last,
    );
    let pair = Some("a `Str` holds Unicode scalar values: write the code point a UTF-16 pair encodes, as `\\u{1f600}`");
    rejects(
        r#""\u{D800}""#,
        (1, 9),
        "`\\u{D800}` is a surrogate, not a character",
        pair,
    );
    rejects(
        r#""ok\u{dfff}""#,
        (3, 11),
        "`\\u{dfff}` is a surrogate, not a character",
        pair,
    );
    let x = Some("write two hex digits, `00` to `7f`: `\\x1b`");
    rejects(r#""\x4""#, (1, 3), "`\\x` takes two hex digits", x);
    rejects(r#""\xg0""#, (1, 3), "`\\x` takes two hex digits", x);
    rejects("\"\\xé1\"", (1, 3), "`\\x` takes two hex digits", x);
    rejects(
        r#""a\x80""#,
        (2, 6),
        "`\\x80` is not ASCII, and a `Str` is UTF-8 text",
        Some("for the code point, write `\\u{80}`; for the byte, a byte literal `b'\\x80'` or `Bytes`"),
    );
    rejects(
        r#""\xFF""#,
        (1, 5),
        "`\\xFF` is not ASCII, and a `Str` is UTF-8 text",
        Some("for the code point, write `\\u{ff}`; for the byte, a byte literal `b'\\xFF'` or `Bytes`"),
    );
}

/// L49: a byte literal takes `\xHH` to ff and refuses `\u{..}`: a code point is not one byte.
#[test]
fn byte_literal_refuses_unicode_escape() {
    assert_eq!(kinds(r"b'\xff' b'\x80'"), [Kind::Int(255), Kind::Int(128)]);
    let msg = "a byte literal holds one byte, not a `\\u{..}` code point";
    rejects(r"b'\u{41}'", (2, 8), msg, Some("write `b'\\x41'`"));
    rejects(
        r"b'\u{e9}'",
        (2, 8),
        msg,
        Some("`\\u{e9}` is 2 bytes in UTF-8: write `\"\\u{e9}\".to_bytes()`; one byte is `b'\\xHH'`"),
    );
    let one = Some("one byte is `b'\\xHH'`, `00` to `ff`");
    rejects(r"b'\u41'", (2, 4), msg, one);
    rejects(r"b'\u{d800}'", (2, 4), msg, one);
}
