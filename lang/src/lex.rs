use crate::{Diag, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Ident(String),
    Keyword(String),
    /// A Rust keyword kio does not use; the parser rejects it by name.
    Reserved(String),
    Int(i64),
    /// The bits of an `f64`, so that tokens stay `Eq`.
    Float(u64),
    Str(String),
    Sym(&'static str),
    /// An attribute, as `#[name]` or `#![name]`, any arguments shown as `(..)`: `#[derive(Debug)]`
    /// is `#[derive(..)]`. A contract clause `#[requires(e)]` or `#[ensures(e)]`, or a loop
    /// invariant `#[invariant(e)]` (L58), is `#[requires]`, `#[ensures]` or `#[invariant]`
    /// followed by the tokens of `(e)]`. The parser accepts these four.
    Attr(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub span: Span,
}

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "if", "else", "while", "for", "in", "loop", "return", "match", "break", "continue", "true",
    "false", "struct", "enum", "mod", "pub", "const",
];

const RESERVED: &[&str] = &[
    "as", "async", "await", "box", "crate", "dyn", "extern", "impl", "move", "ref", "self", "Self", "static", "super",
    "trait", "type", "unsafe", "use", "where", "yield", "abstract", "become", "do", "final", "macro", "override",
    "priv", "typeof", "unsized", "virtual", "try", "gen", "union",
];

// Two-character symbols come first so that `==` wins over `=`.
const SYMBOLS: &[&str] = &[
    "::", "..", "->", "=>", "+=", "-=", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "{", "}", "[", "]", ",", ";",
    ":", ".", "=", "+", "-", "*", "/", "%", "<", ">", "!", "?", "|",
];

const HINT_STR: &str = "add a closing `\"`";

const STR_ESCAPES: &str = "escapes are \\n \\r \\t \\0 \\\" \\\\ \\xHH (to 7f) \\u{..}";

/// The error for `^`, `~`, `<<`, `>>`, and `&` or `|` between operands.
pub(crate) const BITWISE: &str = "kio has no bitwise operators";

/// The hint for bitwise operator `op`: the logical operator it may have meant, and the `Int`
/// method that does it (L29).
pub(crate) fn bitwise_hint(op: &str) -> &'static str {
    match op {
        "&" => "for logical and, use `&&`; for bits, use `a.bit_and(b)`",
        "|" => "for logical or, use `||`; for bits, use `a.bit_or(b)`",
        "<<" => "use `a.shl(n)`",
        ">>" => "use `a.shr(n)`",
        "~" => "use `a.bit_xor(-1)`",
        _ => "use `a.bit_xor(b)`",
    }
}

fn err(start: usize, end: usize, msg: &str, hint: Option<&str>) -> Diag {
    Diag {
        span: Span { start, end, file: 0 },
        msg: msg.to_string(),
        hint: hint.map(str::to_string),
    }
}

/// Errors `lex_all` steps over at most; the next one ends lexing, so hostile input cannot make
/// the error list large.
const MAX_STEPPED: usize = 100;

fn step_over(errs: &mut Vec<Diag>, d: Diag) -> Result<(), Diag> {
    if errs.len() >= MAX_STEPPED {
        return Err(d);
    }
    errs.push(d);
    Ok(())
}

/// The character escape `\c` stands for, as in a string.
fn unescape(c: char) -> Option<char> {
    match c {
        'n' => Some('\n'),
        't' => Some('\t'),
        'r' => Some('\r'),
        '0' => Some('\0'),
        '\'' | '"' | '\\' => Some(c),
        _ => None,
    }
}

/// How `c` is written between quotes `q` in kio source.
fn escaped(c: char, q: char) -> String {
    match c {
        '\n' => "\\n".to_string(),
        '\t' => "\\t".to_string(),
        '\r' => "\\r".to_string(),
        '\0' => "\\0".to_string(),
        '\\' => "\\\\".to_string(),
        _ if c == q => format!("\\{c}"),
        _ if c.is_ascii_control() => format!("\\x{:02x}", c as u32),
        _ => c.to_string(),
    }
}

/// The hint for char literal `'c'`: a byte literal for an ASCII character, else a `Str`.
fn char_hint(c: Option<char>) -> String {
    let Some(c) = c else {
        return "use `Str`".to_string();
    };
    let text = escaped(c, '"');
    if c.is_ascii() {
        format!(
            "for a byte, write `b'{}'`; for text, a `Str`: `\"{text}\"`",
            escaped(c, '\'')
        )
    } else {
        format!("use a `Str`: `\"{text}\"`")
    }
}

/// The value of the two hex digits after the `\x` at `at`, if two are there.
fn hex2(src: &str, at: usize) -> Option<u8> {
    let h = src.get(at + 2..at + 4)?;
    match h.bytes().all(|c| c.is_ascii_hexdigit()) {
        true => u8::from_str_radix(h, 16).ok(),
        false => None,
    }
}

/// L49: the `\xHH` escape at `at` in a `Str` literal, 00 to 7f so that a `Str` stays UTF-8, as
/// its character and the index after it.
fn str_hex_escape(src: &str, at: usize) -> Result<(char, usize), Diag> {
    let Some(v) = hex2(src, at) else {
        let hint = "write two hex digits, `00` to `7f`: `\\x1b`";
        return Err(err(at, at + 2, "`\\x` takes two hex digits", Some(hint)));
    };
    if v > 0x7f {
        let text = &src[at..at + 4];
        let msg = format!("`{text}` is not ASCII, and a `Str` is UTF-8 text");
        let hint =
            format!("for the code point, write `\\u{{{v:x}}}`; for the byte, a byte literal `b'{text}'` or `Bytes`");
        return Err(err(at, at + 4, &msg, Some(&hint)));
    }
    Ok((char::from(v), at + 4))
}

const U_HINT: &str = "write 1 to 6 hex digits in braces: `\\u{e9}`";
const LAST_CODE_POINT: &str = "the last code point is `\\u{10ffff}`";

/// L49: the `\u{H..H}` escape at `at`, a Unicode scalar value, as its character and the index
/// after it.
fn unicode_escape(src: &str, at: usize) -> Result<(char, usize), Diag> {
    let b = src.as_bytes();
    if b.get(at + 2) != Some(&b'{') {
        return Err(err(at, at + 2, "`\\u` takes hex digits in braces", Some(U_HINT)));
    }
    let digits = at + 3;
    let mut j = digits;
    while b.get(j).is_some_and(u8::is_ascii_hexdigit) {
        j += 1;
    }
    match src[j..].chars().next() {
        Some('}') => {}
        None | Some('"' | '\'' | '\n' | '\r') => {
            let hint = "add a closing `}`: `\\u{e9}`";
            return Err(err(at, j, "unterminated `\\u{` escape", Some(hint)));
        }
        Some(c) => {
            let msg = format!("`{}` is not a hex digit", escaped(c, '"'));
            return Err(err(j, j + c.len_utf8(), &msg, Some(U_HINT)));
        }
    }
    let end = j + 1;
    let text = &src[at..end];
    let v = match j - digits {
        0 => return Err(err(at, end, "`\\u{}` needs a hex digit", Some(U_HINT))),
        7.. => {
            let msg = "`\\u{..}` takes at most 6 hex digits";
            return Err(err(at, end, msg, Some(LAST_CODE_POINT)));
        }
        _ => u32::from_str_radix(&src[digits..j], 16).expect("hex"),
    };
    if (0xd800..=0xdfff).contains(&v) {
        let msg = format!("`{text}` is a surrogate, not a character");
        let hint = "a `Str` holds Unicode scalar values: write the code point a UTF-16 pair encodes, as `\\u{1f600}`";
        return Err(err(at, end, &msg, Some(hint)));
    }
    match char::from_u32(v) {
        Some(c) => Ok((c, end)),
        None => {
            let msg = format!("`{text}` is above the last code point");
            Err(err(at, end, &msg, Some(LAST_CODE_POINT)))
        }
    }
}

const BYTE_ESCAPES: &str = "byte escapes are \\n \\r \\t \\0 \\' \\\" \\\\ \\xHH";

/// L37: the byte literal `b'..'` at `start`, as its value and the index after it: an ASCII
/// character other than a control character, or an escape of `BYTE_ESCAPES`.
fn byte_lit(src: &str, start: usize) -> Result<(i64, usize), Diag> {
    let body = start + 2;
    let mut cs = src[body..].chars();
    let (value, end) = match (cs.next(), cs.next()) {
        (None | Some('\n'), _) => {
            let hint = "write one character: `b'a'`";
            return Err(err(start, body, "unterminated byte literal", Some(hint)));
        }
        (Some('\''), Some('\'')) => {
            let msg = "a quote in a byte literal is escaped";
            return Err(err(start, body + 2, msg, Some("write `b'\\''`")));
        }
        (Some('\''), _) => {
            let hint = "write one character: `b'a'`; a quote is `b'\\''`";
            return Err(err(start, body + 1, "empty byte literal", Some(hint)));
        }
        (Some('\\'), Some('x')) => match hex2(src, body) {
            Some(v) => (v, body + 4),
            None => {
                let hint = "write two hex digits, `00` to `ff`: `b'\\x0a'`";
                return Err(err(body, body + 2, "`\\x` takes two hex digits", Some(hint)));
            }
        },
        // L49: a code point is not one byte.
        (Some('\\'), Some('u')) => {
            let (hint, end) = match unicode_escape(src, body) {
                Ok((c, end)) if c.is_ascii() => (format!("write `b'\\x{:02x}'`", c as u32), end),
                Ok((c, end)) => {
                    let text = &src[body..end];
                    let n = c.len_utf8();
                    let hint = format!(
                        "`{text}` is {n} bytes in UTF-8: write `\"{text}\".to_bytes()`; one byte is `b'\\xHH'`"
                    );
                    (hint, end)
                }
                Err(_) => ("one byte is `b'\\xHH'`, `00` to `ff`".to_string(), body + 2),
            };
            let msg = "a byte literal holds one byte, not a `\\u{..}` code point";
            return Err(err(body, end, msg, Some(&hint)));
        }
        // A line end after `\` is no escape: the literal is unterminated.
        (Some('\\'), None | Some('\n' | '\r')) => {
            return Err(err(start, body + 1, "unterminated byte literal", Some(BYTE_ESCAPES)));
        }
        (Some('\\'), Some(e)) => match unescape(e) {
            Some(c) => (c as u8, body + 2),
            None => {
                let msg = format!("unknown escape `\\{e}`");
                return Err(err(body, body + 1 + e.len_utf8(), &msg, Some(BYTE_ESCAPES)));
            }
        },
        (Some(c), _) if !c.is_ascii() => {
            let n = c.len_utf8();
            let close = usize::from(src.as_bytes().get(body + n) == Some(&b'\''));
            let msg = "a byte literal holds one ASCII character";
            let hint = format!("`{c}` is {n} bytes in UTF-8: write `\"{c}\".to_bytes()`; one byte is `b'\\xHH'`");
            return Err(err(start, body + n + close, msg, Some(&hint)));
        }
        (Some(c), _) if c.is_ascii_control() => {
            let hint = format!("write `b'{}'`", escaped(c, '\''));
            return Err(err(
                body,
                body + 1,
                "a control character in a byte literal is escaped",
                Some(&hint),
            ));
        }
        (Some(c), _) => (c as u8, body + 1),
    };
    if src.as_bytes().get(end) == Some(&b'\'') {
        return Ok((i64::from(value), end + 1));
    }
    // `b'ab'`: up to the closing quote on the line, if there is one.
    let line = src[end..].find('\n').map_or(src.len(), |j| end + j);
    match src[end..line].find('\'') {
        Some(j) => {
            let text = &src[body..end + j];
            let hint = match text.contains('\\') {
                true => format!(
                    "a byte literal is one character or one escape, as `b'{}'`",
                    &src[body..end]
                ),
                false => {
                    let text: String = text.chars().map(|c| escaped(c, '"')).collect();
                    format!("for several bytes, write `\"{text}\".to_bytes()`")
                }
            };
            Err(err(
                start,
                end + j + 1,
                "a byte literal holds one character",
                Some(&hint),
            ))
        }
        None => Err(err(start, end, "unterminated byte literal", Some("add a closing `'`"))),
    }
}

/// The index after the run of digits at `i`.
/// L44: the number of `#` in the raw string opening `r#..#"` at `i`, if one is there.
fn raw_hashes(bytes: &[u8], i: usize) -> Option<usize> {
    let hashes = bytes[i + 1..].iter().take_while(|&&c| c == b'#').count();
    (bytes.get(i + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

fn digits(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    i
}

/// L62: the end of the number text at `i`, for an error's span: letters, digits and `_`, and a
/// `.`, or a sign after `e`, that a digit or `_` follows.
fn lit_end(bytes: &[u8], mut i: usize) -> usize {
    loop {
        match bytes.get(i) {
            Some(c) if c.is_ascii_alphanumeric() || *c == b'_' => i += 1,
            Some(b'.') if bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit() || *c == b'_') => i += 2,
            Some(b'+' | b'-')
                if matches!(bytes[i - 1], b'e' | b'E')
                    && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit() || *c == b'_') =>
            {
                i += 2
            }
            _ => return i,
        }
    }
}

/// L62: the error for a `_` at `at` in the number at `start` that is not between two digits
/// (`digit` says which bytes are digits; `prefix` is the length of `0x` or `0b`, or 0).
fn sep_err(src: &str, start: usize, at: usize, digit: fn(&u8) -> bool, prefix: usize) -> Diag {
    let bytes = src.as_bytes();
    let end = lit_end(bytes, start);
    let msg = match (bytes.get(at - 1), bytes.get(at + 1)) {
        _ if prefix > 0 && at == start + prefix => format!("`_` cannot come right after `{}`", &src[start..at]),
        (_, Some(b'_')) | (Some(b'_'), _) => "a number cannot have `_` twice in a row".to_string(),
        (Some(b'.'), _) | (_, Some(b'.')) => "`_` cannot be next to `.` in a number".to_string(),
        (Some(b'e' | b'E' | b'+' | b'-'), _) | (_, Some(b'e' | b'E')) if prefix == 0 => {
            "`_` cannot be next to `e` in a number".to_string()
        }
        _ => "a number cannot end in `_`".to_string(),
    };
    // The literal with each `_` that is not between two digits dropped.
    let mut fixed = src[start..start + prefix].to_string();
    let text = &bytes[start + prefix..end];
    for (k, c) in text.iter().enumerate() {
        let keep =
            *c != b'_' || (fixed.bytes().last().is_some_and(|l| digit(&l)) && text.get(k + 1).is_some_and(digit));
        if keep {
            fixed.push(*c as char);
        }
    }
    let hint = format!("`_` goes only between two digits: `{fixed}`");
    err(start, end, &msg, Some(&hint))
}

/// L62: the index after the digits at `i`, with a `_` only between two digits.
fn sep_digits(src: &str, start: usize, mut i: usize, digit: fn(&u8) -> bool, prefix: usize) -> Result<usize, Diag> {
    let bytes = src.as_bytes();
    while let Some(c) = bytes.get(i) {
        if digit(c) {
            i += 1;
        } else if *c == b'_' && i > start + prefix && bytes.get(i + 1).is_some_and(digit) && digit(&bytes[i - 1]) {
            i += 2;
        } else if *c == b'_' {
            return Err(sep_err(src, start, i, digit, prefix));
        } else {
            break;
        }
    }
    Ok(i)
}

/// Whether the last token is a unary `-` (one that no operand comes before) and not the second of
/// `- -`, which would negate `Int`'s smallest.
fn unary_minus(tokens: &[Token]) -> bool {
    match tokens {
        [.., before, last] => last.kind == Kind::Sym("-") && !ends_operand(before) && before.kind != Kind::Sym("-"),
        [last] => last.kind == Kind::Sym("-"),
        [] => false,
    }
}

/// L62: the `Int` value `v` (`None` past `u64`) of the literal `start..end`, pushed as a token. 2^63
/// is `Int`'s smallest right after a unary `-`, which it joins, unless a method call follows (`-x.f()`
/// is `-(x.f())`); above `i64::MAX` it is an error.
fn push_int(src: &str, start: usize, end: usize, v: Option<u64>, tokens: &mut Vec<Token>) -> Result<(), Diag> {
    let text = &src[start..end];
    let span = |start| Span { start, end, file: 0 };
    let min = 1u64 << 63;
    match v {
        Some(n) if n < min => {
            tokens.push(Token {
                kind: Kind::Int(n as i64),
                span: span(start),
            });
            return Ok(());
        }
        Some(n)
            if n == min && unary_minus(tokens) && (!src[end..].starts_with('.') || src[end..].starts_with("..")) =>
        {
            let minus = tokens.pop().expect("a `-`");
            tokens.push(Token {
                kind: Kind::Int(i64::MIN),
                span: span(minus.span.start),
            });
            return Ok(());
        }
        _ => {}
    }
    let hex = text.starts_with("0x") || text.starts_with("0b");
    let max = if hex {
        "0x7FFF_FFFF_FFFF_FFFF"
    } else {
        "9223372036854775807"
    };
    // The `-` before the literal: after an operand, after another `-`, or unary.
    let minus = match tokens.as_slice() {
        [.., before, last] if last.kind == Kind::Sym("-") && before.kind == Kind::Sym("-") => "--",
        [.., before, last] if last.kind == Kind::Sym("-") && ends_operand(before) => "a-",
        [.., last] if last.kind == Kind::Sym("-") => "-",
        _ => "",
    };
    let hint = match (v, minus) {
        (Some(n), "a-") if n == min => format!("subtract Int's smallest in two steps: `- {max} - 1`"),
        (Some(n), "--") if n == min => "negating Int's smallest overflows: drop one `-`".to_string(),
        (Some(n), "-") if n == min => format!("put Int's smallest in parentheses: `(-{text})`"),
        (Some(n), _) if n == min => format!("for Int's smallest, write `-{text}`"),
        (Some(n), _) if hex => format!("Int is signed 64-bit: as bits this is the Int `{}`", n as i64),
        _ => format!("Int is 64-bit: at most {max}"),
    };
    let msg = match hex {
        true => format!("`{text}` is past Int's largest, 0x7FFF_FFFF_FFFF_FFFF"),
        false => "integer literal does not fit in `Int` (i64)".to_string(),
    };
    Err(err(start, end, &msg, Some(&hint)))
}

/// L62: the hex (`0x`) or binary (`0b`) literal at `start`, pushed as a token; the index after it.
fn radix_lit(src: &str, start: usize, tokens: &mut Vec<Token>) -> Result<usize, Diag> {
    let bytes = src.as_bytes();
    let p = bytes[start + 1];
    let mut end = start + 2;
    while bytes.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        end += 1;
    }
    let body = &src[start + 2..end];
    let fix = |prefix: &str| format!("write `{prefix}{body}`");
    match p {
        b'X' => {
            return Err(err(
                start,
                end,
                "a hex literal starts with a lowercase `0x`",
                Some(&fix("0x")),
            ))
        }
        b'B' => {
            return Err(err(
                start,
                end,
                "a binary literal starts with a lowercase `0b`",
                Some(&fix("0b")),
            ))
        }
        b'o' | b'O' => {
            let hint = match u64::from_str_radix(&body.replace('_', ""), 8) {
                Ok(n) => format!("write it in hex or decimal: `0x{n:X}` or `{n}`"),
                Err(_) => "write it in hex (`0x..`) or decimal".to_string(),
            };
            return Err(err(start, end, "kio has no octal literals", Some(&hint)));
        }
        _ => {}
    }
    let (radix, name, digit): (u32, &str, fn(&u8) -> bool) = match p {
        b'x' => (16, "hex", u8::is_ascii_hexdigit),
        _ => (2, "binary", |c| matches!(c, b'0' | b'1')),
    };
    if let Some(c) = body.bytes().find(|c| *c != b'_' && !digit(c)) {
        let c = c as char;
        let msg = format!("`{c}` is not a {name} digit");
        let hint = match radix {
            16 => "hex digits are 0-9, a-f and A-F",
            _ => "binary digits are 0 and 1",
        };
        return Err(err(start, end, &msg, Some(hint)));
    }
    if !body.bytes().any(|c| digit(&c)) {
        let msg = format!("`{}` needs {name} digits", &src[start..start + 2]);
        let hint = format!("write at least one after it: `{}0`", &src[start..start + 2]);
        return Err(err(start, end, &msg, Some(&hint)));
    }
    let after = sep_digits(src, start, start + 2, digit, 2)?;
    debug_assert_eq!(after, end);
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        let msg = format!("a {name} literal is an `Int`, with no `.`");
        let hint = "a `Float` is written in decimal, as `1.5`";
        return Err(err(start, lit_end(bytes, end), &msg, Some(hint)));
    }
    let v = u64::from_str_radix(&body.replace('_', ""), radix).ok();
    push_int(src, start, end, v, tokens)?;
    Ok(end)
}

/// The number literal at `start`, pushed as a token; the index after it. L62: hex and binary
/// `Int`s, and `_` between digits.
fn number(src: &str, start: usize, tokens: &mut Vec<Token>) -> Result<usize, Diag> {
    let bytes = src.as_bytes();
    if bytes[start] == b'0' && matches!(bytes.get(start + 1), Some(b'x' | b'b' | b'o' | b'X' | b'B' | b'O')) {
        return radix_lit(src, start, tokens);
    }
    let dec: fn(&u8) -> bool = u8::is_ascii_digit;
    let sep = |at| sep_err(src, start, at, dec, 0);
    let mut i = sep_digits(src, start, start, dec, 0)?;
    let mut float = false;
    if bytes.get(i) == Some(&b'.') {
        match bytes.get(i + 1) {
            Some(c) if c.is_ascii_digit() => {
                i = sep_digits(src, start, i + 1, dec, 0)?;
                float = true;
            }
            Some(b'_') if bytes.get(i + 2).is_some_and(u8::is_ascii_digit) => return Err(sep(i + 1)),
            // `0..n` is a range, `1.to_float()` a method call.
            Some(c) if *c == b'.' || *c == b'_' || c.is_ascii_alphabetic() => {}
            _ => {
                let hint = format!("write `{}.0`", &src[start..i]);
                let msg = "a `Float` literal needs a digit after `.`";
                return Err(err(start, i + 1, msg, Some(&hint)));
            }
        }
    }
    if let Some(b'e' | b'E') = bytes.get(i) {
        let sign = usize::from(matches!(bytes.get(i + 1), Some(b'+' | b'-')));
        match bytes.get(i + 1 + sign) {
            Some(c) if c.is_ascii_digit() => {
                i = sep_digits(src, start, i + 1 + sign, dec, 0)?;
                float = true;
            }
            Some(b'_') => return Err(sep(i + 1 + sign)),
            _ => {}
        }
    }
    let text = src[start..i].replace('_', "");
    if float {
        let x: f64 = text.parse().expect("a float literal");
        if !x.is_finite() {
            let hint = "Float is f64: at most about 1.8e308";
            return Err(err(start, i, "float literal does not fit in `Float` (f64)", Some(hint)));
        }
        tokens.push(Token {
            kind: Kind::Float(x.to_bits()),
            span: Span { start, end: i, file: 0 },
        });
    } else {
        push_int(src, start, i, text.parse::<u64>().ok(), tokens)?;
    }
    Ok(i)
}

/// Whether `t` can end an operand, so that a `.` after it is a field access, as in `x.0`.
fn ends_operand(t: &Token) -> bool {
    match &t.kind {
        Kind::Ident(_) | Kind::Int(_) | Kind::Float(_) | Kind::Str(_) => true,
        Kind::Keyword(k) => k == "true" || k == "false",
        Kind::Sym(s) => matches!(*s, ")" | "]" | "}" | "?"),
        Kind::Reserved(_) | Kind::Attr(_) => false,
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diag> {
    let mut errs = Vec::new();
    let toks = lex_all(src, &mut errs);
    match errs.into_iter().next() {
        Some(d) => Err(d),
        None => toks,
    }
}

/// Like `lex`, stepping over the errors it can: `&` and `&mut` (dropped), a char literal (read
/// as a `Str`), a lifetime (dropped) and a block comment (skipped). Those are pushed to `errs`;
/// any other error ends lexing as `Err`.
pub fn lex_all(src: &str, errs: &mut Vec<Diag>) -> Result<Vec<Token>, Diag> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let c = bytes[i];
        let kind = match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                step_over(errs, err(i, i + 2, "kio has no block comments", Some("use `//`")))?;
                i = src[i + 2..].find("*/").map_or(src.len(), |j| i + 2 + j + 2);
                continue;
            }
            // After an operand, `a & b` is a bitwise and, not a reference.
            b'&' if bytes.get(i + 1) != Some(&b'&') && tokens.last().is_some_and(ends_operand) => {
                step_over(errs, err(i, i + 1, BITWISE, Some(bitwise_hint("&"))))?;
                i += 1;
                continue;
            }
            b'&' if bytes.get(i + 1) != Some(&b'&') => {
                step_over(
                    errs,
                    err(
                        i,
                        i + 1,
                        "kio has no references",
                        Some("pass by value; use `Str` instead of `&str`"),
                    ),
                )?;
                i += 1;
                // `&mut x` reads on as `x`.
                let j = src.len() - src[i..].trim_start().len();
                let word_end = bytes
                    .get(j + 3)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
                if src[j..].starts_with("mut") && !word_end {
                    i = j + 3;
                }
                continue;
            }
            b'\'' => {
                const MSG: &str = "kio has no chars or lifetimes";
                let mut cs = src[i + 1..].chars();
                let lit = match (cs.next(), cs.next(), cs.next()) {
                    (Some('\\'), Some(c), Some('\'')) => Some((2 + c.len_utf8(), unescape(c))),
                    (Some('\\'), Some(e @ ('u' | 'x')), _) => {
                        let lit = match e {
                            'u' => unicode_escape(src, i + 1),
                            _ => str_hex_escape(src, i + 1),
                        };
                        lit.ok()
                            .filter(|&(_, end)| bytes.get(end) == Some(&b'\''))
                            .map(|(c, end)| (end - i, Some(c)))
                    }
                    (Some(c), Some('\''), _) if c != '\\' && c != '\'' => Some((c.len_utf8() + 1, Some(c))),
                    _ => None,
                };
                let Some((n, ch)) = lit else {
                    // A lifetime `'a` is dropped.
                    step_over(errs, err(i, i + 1, MSG, Some("use `Str`")))?;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    continue;
                };
                step_over(errs, err(i, i + 1 + n, MSG, Some(&char_hint(ch))))?;
                // A char literal reads on as a `Str`.
                i += 1 + n;
                Kind::Str(String::new())
            }
            b'.' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) && !tokens.last().is_some_and(ends_operand) => {
                let end = digits(bytes, i + 1);
                let hint = format!("write `0{}`", &src[start..end]);
                return Err(err(
                    start,
                    end,
                    "a `Float` literal needs a digit before `.`",
                    Some(&hint),
                ));
            }
            b'0'..=b'9' => {
                i = number(src, start, &mut tokens)?;
                continue;
            }
            b'b' if bytes.get(i + 1) == Some(&b'\'') => {
                let (n, end) = byte_lit(src, i)?;
                i = end;
                Kind::Int(n)
            }
            // L44: a raw string `r"..."` or `r#"..."#` (any number of `#`): no escapes; it ends at
            // the first `"` followed by as many `#` as it opened with.
            b'r' if raw_hashes(bytes, i).is_some() => {
                let hashes = raw_hashes(bytes, i).unwrap_or(0);
                let body = i + 2 + hashes;
                let close = format!("\"{}", "#".repeat(hashes));
                let Some(n) = src[body..].find(&close) else {
                    let hint = format!("add a closing `{close}`");
                    return Err(err(start, src.len(), "unterminated raw string", Some(&hint)));
                };
                i = body + n + close.len();
                Kind::Str(src[body..body + n].to_string())
            }
            b'r' if bytes.get(i + 1) == Some(&b'#')
                && bytes.get(i + 2).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                let hint = "rename it; `r#` starts a raw string only as `r#\"..\"#`";
                return Err(err(start, i + 2, "kio has no raw identifiers", Some(hint)));
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &src[start..i];
                if KEYWORDS.contains(&word) {
                    Kind::Keyword(word.to_string())
                } else if RESERVED.contains(&word) {
                    Kind::Reserved(word.to_string())
                } else {
                    Kind::Ident(word.to_string())
                }
            }
            b'"' => {
                let mut text = String::new();
                let mut chars = src[i + 1..].chars();
                i += 1;
                loop {
                    let Some(ch) = chars.next() else {
                        return Err(err(start, src.len(), "unterminated string", Some(HINT_STR)));
                    };
                    i += ch.len_utf8();
                    match ch {
                        '"' => break,
                        '\\' => {
                            let Some(esc) = chars.next() else {
                                return Err(err(start, src.len(), "unterminated string", Some(HINT_STR)));
                            };
                            i += esc.len_utf8();
                            match esc {
                                'n' => text.push('\n'),
                                't' => text.push('\t'),
                                'r' => text.push('\r'),
                                '0' => text.push('\0'),
                                '"' => text.push('"'),
                                '\\' => text.push('\\'),
                                // L49: `\u{..}` and `\xHH`; the `\` and the letter are ASCII.
                                'u' | 'x' => {
                                    let (c, end) = match esc {
                                        'u' => unicode_escape(src, i - 2)?,
                                        _ => str_hex_escape(src, i - 2)?,
                                    };
                                    text.push(c);
                                    i = end;
                                    chars = src[i..].chars();
                                }
                                _ => {
                                    let msg = format!("unknown escape `\\{esc}`");
                                    return Err(err(i - 1 - esc.len_utf8(), i, &msg, Some(STR_ESCAPES)));
                                }
                            }
                        }
                        _ => text.push(ch),
                    }
                }
                tokens.push(Token {
                    kind: Kind::Str(text),
                    span: Span { start, end: i, file: 0 },
                });
                continue;
            }
            _ => match SYMBOLS.iter().find(|s| src[i..].starts_with(**s)) {
                Some(s) => {
                    i += s.len();
                    Kind::Sym(s)
                }
                None => {
                    let ch = src[i..].chars().next().unwrap_or(' ');
                    // An attribute `#[..]` or `#![..]` is one token, to its matching `]`.
                    let inner = bytes.get(i + 1) == Some(&b'!');
                    let open = i + 1 + usize::from(inner);
                    if ch == '^' || ch == '~' {
                        let op = if ch == '^' { "^" } else { "~" };
                        return Err(err(i, i + 1, BITWISE, Some(bitwise_hint(op))));
                    }
                    if ch != '#' || bytes.get(open) != Some(&b'[') {
                        let msg = format!("unexpected character `{ch}`");
                        return Err(err(
                            i,
                            i + ch.len_utf8(),
                            &msg,
                            Some("remove it, or put it inside a string"),
                        ));
                    }
                    let name: String = src[open + 1..]
                        .trim_start()
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    // A contract clause's or an invariant's expression is lexed as code:
                    // `#[requires]`, then `(`, the expression's tokens, `)` and `]`.
                    if !inner && matches!(name.as_str(), "requires" | "ensures" | "invariant") {
                        let name_at = open + 1 + (src[open + 1..].len() - src[open + 1..].trim_start().len());
                        i = name_at + name.len();
                        Kind::Attr(format!("#[{name}]"))
                    } else {
                        // Arguments are kept as `(..)`, so `#[test(x)]` is not `#[test]`.
                        let rest = src[open + 1..].trim_start()[name.len()..].trim_start();
                        let args = if rest.starts_with(']') { "" } else { "(..)" };
                        let mut depth = 0;
                        i = open;
                        while i < bytes.len() {
                            depth += i32::from(bytes[i] == b'[') - i32::from(bytes[i] == b']');
                            i += 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Kind::Attr(format!("#{}[{name}{args}]", if inner { "!" } else { "" }))
                    }
                }
            },
        };
        tokens.push(Token {
            kind,
            span: Span { start, end: i, file: 0 },
        });
    }
    Ok(tokens)
}
