//! `Int.pow`, URL encoding and ISO dates (L29); error texts, `pad_start` and base64 (L31): one source for the interpreter and the compiled
//! runtime, which includes this file by path. `core` and `alloc` only, no `unsafe`.

use alloc::string::String;
use alloc::vec::Vec;

/// `a.pow(b)`: `None` on overflow; `b` is 0 or more (the caller checks).
pub fn pow(a: i64, b: i64) -> Option<i64> {
    // Squaring: once the base overflows with bits of `b` left, the result would too.
    let (mut r, mut base, mut e) = (1i64, a, b);
    while e > 0 {
        if e & 1 == 1 {
            r = r.checked_mul(base)?;
        }
        e >>= 1;
        if e > 0 {
            base = base.checked_mul(base)?;
        }
    }
    Some(r)
}

/// `%XX` (either case) as its byte; `None` on a `%` without two hex digits after it. `+` stays.
pub fn url_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(crate::digest::from_hex(hex)?[0]);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    Some(out)
}

/// A query string's or form body's decoding: `+` is a space, then `url_decode` (`%2B` is `+`).
pub fn form_decode(s: &[u8]) -> Option<Vec<u8>> {
    let spaced: Vec<u8> = s.iter().map(|&b| if b == b'+' { b' ' } else { b }).collect();
    url_decode(&spaced)
}

/// Every byte outside RFC 3986's unreserved set (`A-Z a-z 0-9 - . _ ~`) as `%XX`, uppercase.
pub fn url_encode(s: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &b in s {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(DIGITS[(b >> 4) as usize] as char);
            out.push(DIGITS[(b & 15) as usize] as char);
        }
    }
    out
}

const DAY_MS: i64 = 86_400_000;

/// Days from 1970-01-01 to `y-m-d`, proleptic Gregorian (Hinnant's `days_from_civil`).
const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The first and last millisecond `iso_utc` shows: 0000-01-01 and 9999-12-31T23:59:59.999Z.
pub const ISO_MIN_MS: i64 = days_from_civil(0, 1, 1) * DAY_MS;
pub const ISO_MAX_MS: i64 = days_from_civil(10_000, 1, 1) * DAY_MS - 1;

/// Unix milliseconds `ms` as `YYYY-MM-DDTHH:MM:SS.mmmZ`; `None` outside years 0000 to 9999.
pub fn iso_utc(ms: i64) -> Option<String> {
    if !(ISO_MIN_MS..=ISO_MAX_MS).contains(&ms) {
        return None;
    }
    // Hinnant's `civil_from_days`: eras of 400 years from 0000-03-01.
    let (z, t) = (ms.div_euclid(DAY_MS) + 719_468, ms.rem_euclid(DAY_MS));
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let mut s = String::with_capacity(24);
    let mut put = |n: i64, width: u32, after: char| {
        for k in (0..width).rev() {
            s.push((b'0' + (n / 10i64.pow(k) % 10) as u8) as char);
        }
        s.push(after);
    };
    put(y, 4, '-');
    put(m, 2, '-');
    put(d, 2, 'T');
    put(t / 3_600_000, 2, ':');
    put(t / 60_000 % 60, 2, ':');
    put(t / 1000 % 60, 2, '.');
    put(t % 1000, 3, 'Z');
    Some(s)
}

/// `iso_utc`'s inverse, read leniently (L35): `YYYY-MM-DD` (midnight UTC), or
/// `YYYY-MM-DDTHH:MM:SS`, then an optional `.` and 1 to 9 digits (cut to milliseconds), then `Z`
/// or an offset `+HH:MM`/`-HH:MM` (converted to UTC). `None` for anything else: an invalid day
/// (`2026-02-30`), a leap second, lowercase `z`, `+0100`, a space for `T`.
pub fn parse_iso_utc(s: &[u8]) -> Option<i64> {
    let num = |at: usize, width: usize| -> Option<i64> {
        let digits = s.get(at..at + width)?;
        (digits.iter()).try_fold(0, |n, &c| c.is_ascii_digit().then(|| n * 10 + i64::from(c - b'0')))
    };
    let at = |i: usize, c: u8| s.get(i) == Some(&c);
    if s.len() < 10 || !(at(4, b'-') && at(7, b'-')) {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&m) || !(1..=days[m as usize - 1]).contains(&d) {
        return None;
    }
    let day = days_from_civil(y, m, d) * DAY_MS;
    if s.len() == 10 {
        return Some(day);
    }
    if !(at(10, b'T') && at(13, b':') && at(16, b':')) {
        return None;
    }
    let (h, min, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if h > 23 || min > 59 || sec > 59 {
        return None;
    }
    // The fraction's first three digits, padded with zeros, are the milliseconds.
    let (mut i, mut ms) = (19, 0);
    if at(i, b'.') {
        let n = s[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if !(1..=9).contains(&n) {
            return None;
        }
        for k in 0..3 {
            ms = ms * 10 + if k < n { i64::from(s[i + 1 + k] - b'0') } else { 0 };
        }
        i += 1 + n;
    }
    let offset = match &s[i..] {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let o = (oh * 60 + om) * 60_000;
            if *sign == b'+' {
                o
            } else {
                -o
            }
        }
        _ => return None,
    };
    // An offset can move the instant past `iso_utc`'s years: `None`, so `iso_utc` of a parsed
    // value never traps.
    Some(day + ((h * 60 + min) * 60 + sec) * 1000 + ms - offset).filter(|t| (ISO_MIN_MS..=ISO_MAX_MS).contains(t))
}

/// A header line's value (L35): `line` is `name: value` (`HttpResponse.headers`); the value
/// when the name before the first `:` equals `name` ignoring ASCII case, trimmed of spaces and
/// tabs.
pub fn header_value<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let colon = line.iter().position(|&c| c == b':')?;
    line[..colon]
        .eq_ignore_ascii_case(name)
        .then(|| trim_ows(&line[colon + 1..]))
}

/// `s` without leading and trailing spaces and tabs (HTTP's optional whitespace).
pub fn trim_ows(s: &[u8]) -> &[u8] {
    let ows = |c: &u8| *c == b' ' || *c == b'\t';
    let start = s.iter().position(|c| !ows(c)).unwrap_or(s.len());
    let end = s.iter().rposition(|c| !ows(c)).map_or(start, |e| e + 1);
    &s[start..end]
}

/// The capability error enums with `to_str` (L31); the runtime numbers them in this order.
pub const ERR_ENUMS: [&str; 5] = ["IoErr", "HttpErr", "WebErr", "KvErr", "DbErr"];

/// Each enum's variant texts, in declaration order (caps.wit); language.md lists them.
const ERR_TEXTS: [&[&str]; 5] = [
    &["not found", "denied", "too large", "invalid path", "already exists"],
    &[
        "denied",
        "timed out",
        "too large",
        "status",
        "invalid request",
        "unreachable",
    ],
    &["already sent", "invalid response"],
    &["too large", "store full", "not an integer", "overflow"],
    &["invalid", "denied", "busy", "too large", "constraint"],
];

/// A payload, as `err_to_str` shows it.
pub enum ErrPayload<'a> {
    None,
    Int(i64),
    Str(&'a [u8]),
}

/// What variant `v` of enum `e` (`ERR_ENUMS`' index) holds: 1 for `HttpErr::Status`'s `Int`,
/// 2 for `DbErr::Invalid`'s and `Constraint`'s message, else 0.
pub fn err_payload_kind(e: usize, v: usize) -> u8 {
    match (e, v) {
        (1, 3) => 1,
        (4, 0 | 4) => 2,
        _ => 0,
    }
}

/// `to_str` of variant `v` of enum `e`: its text, then an `Int` payload after a space or a
/// message after `: ` (`status 404`, `constraint: UNIQUE constraint failed: t.id`).
pub fn err_to_str(e: usize, v: usize, payload: ErrPayload) -> Vec<u8> {
    let mut out = ERR_TEXTS[e][v].as_bytes().to_vec();
    match payload {
        ErrPayload::None => {}
        ErrPayload::Int(n) => out.extend_from_slice(alloc::format!(" {n}").as_bytes()),
        ErrPayload::Str(s) => {
            out.extend_from_slice(b": ");
            out.extend_from_slice(s);
        }
    }
    out
}

/// Why `s.pad_start(width, fill)` stopped the run (L31b).
#[derive(Debug, PartialEq)]
pub enum PadErr {
    /// `width` is negative.
    Width,
    /// `fill` is empty.
    Fill,
    /// The last repetition of `fill` would be cut inside a character.
    Cut,
}

/// The longest `Str` `pad_start` and `repeat` build: the largest 8-aligned allocation a 32-bit
/// memory allows (2^31 - 8) less the runtime's 16-byte object header (runtime obj.rs asserts
/// it), so a longer one is their size error rather than a refused allocation.
pub const STR_MAX: i64 = 2147483624;
/// `pad_start`'s errors; `{a}` is the width.
pub const PAD_WIDTH: &str = "Str.pad_start({a}, ..): the width must be 0 to 2147483624";
pub const PAD_FILL: &str = "Str.pad_start: the fill must not be empty";
pub const PAD_CUT: &str = "Str.pad_start: the fill would be cut inside a character";

/// `s.pad_start(width, fill)` (L31b): `fill` repeated in front of `s` until the result is
/// `width` bytes (`Str.len()`'s unit), the last repetition cut, as JavaScript's `padStart`; `s`
/// when it is already that long. `fill` is UTF-8, so a cut is refused unless it falls on a
/// character boundary.
pub fn pad_start(s: &[u8], width: i64, fill: &[u8]) -> Result<Vec<u8>, PadErr> {
    if !(0..=STR_MAX).contains(&width) {
        return Err(PadErr::Width);
    }
    if fill.is_empty() {
        return Err(PadErr::Fill);
    }
    let Some(n) = (width as usize).checked_sub(s.len()) else {
        return Ok(s.to_vec());
    };
    // A UTF-8 continuation byte is `10xxxxxx`.
    if fill.get(n % fill.len()).is_some_and(|&c| c & 0xC0 == 0x80) {
        return Err(PadErr::Cut);
    }
    let mut out: Vec<u8> = fill.iter().copied().cycle().take(n).collect();
    out.extend_from_slice(s);
    Ok(out)
}

/// L39's errors; `{a}` is the argument, `{b}` the receiver's length.
pub const CHECKED_POW_NEGATIVE: &str = "Int.checked_pow({a}): the exponent must be 0 or more";
pub const REPEAT_COUNT: &str = "Str.repeat({a}): the count must be 0 or more";
pub const REPEAT_SIZE: &str = "Str.repeat({a}): the result would be over 2147483624 bytes";
pub const FIND_ANY_FROM: &str = "find_any from {a} out of bounds for length {b}";

pub enum RepeatErr {
    Count,
    Size,
}

/// `s.repeat(n)` (L39): `s` `n` times, at most `STR_MAX` bytes, as `pad_start`'s width.
pub fn repeat(s: &[u8], n: i64) -> Result<Vec<u8>, RepeatErr> {
    if n < 0 {
        return Err(RepeatErr::Count);
    }
    if s.is_empty() {
        return Ok(Vec::new());
    }
    match (s.len() as u64).checked_mul(n as u64) {
        // `n` is then under 2^31, so it fits a 32-bit `usize`.
        Some(len) if len <= STR_MAX as u64 => Ok(s.repeat(n as usize)),
        _ => Err(RepeatErr::Size),
    }
}

/// The longest `List` `repeat` builds (L64): the largest 8-aligned allocation a 32-bit memory
/// allows (2^31 - 8) in 8-byte slots, so a longer one is its size error rather than a refused
/// allocation.
pub const LIST_MAX: i64 = 268435455;
/// `List.repeat`'s errors; `{a}` is the count.
pub const LIST_REPEAT_COUNT: &str = "List.repeat({a}): the count must be 0 or more";
pub const LIST_REPEAT_SIZE: &str = "List.repeat({a}): the result would be over 268435455 elements";

/// The length of `xs.repeat(n)` (L64) for a list of `len` elements, at most `LIST_MAX`.
pub fn list_repeat_len(len: usize, n: i64) -> Result<usize, RepeatErr> {
    if n < 0 {
        return Err(RepeatErr::Count);
    }
    match (len as u64).checked_mul(n as u64) {
        Some(total) if total <= LIST_MAX as u64 => Ok(total as usize),
        _ => Err(RepeatErr::Size),
    }
}

/// `Bytes.extend_back`'s errors (L65); `{a}` is the distance, `{b}` the count, `{c}` the length.
pub const EXTEND_BACK_RANGE: &str =
    "extend_back({a}, {b}) on length {c}: the distance must be 1 to the length and the count 0 or more";
pub const EXTEND_BACK_SIZE: &str = "extend_back({a}, {b}) on length {c}: the result would be over 2147483624 bytes";

/// The length after `b.extend_back(dist, n)` (L65) on `len` bytes, at most `STR_MAX`. `Count`:
/// `dist` outside 1 to `len` or `n` negative.
pub fn extend_back_len(len: usize, dist: i64, n: i64) -> Result<usize, RepeatErr> {
    if dist < 1 || dist as u64 > len as u64 || n < 0 {
        return Err(RepeatErr::Count);
    }
    match (len as u64).checked_add(n as u64) {
        Some(total) if total <= STR_MAX as u64 => Ok(total as usize),
        _ => Err(RepeatErr::Size),
    }
}

/// `b.find_any(set, from)` (L39): the first index at or after `from` whose byte is in `set`.
/// `from` is 0 to `b.len()` (the caller checks).
pub fn find_any(b: &[u8], set: &[u8], from: usize) -> Option<usize> {
    // One bit a byte value: 32 bytes to clear, where a `[bool; 256]` costs 256 fuel to fill.
    let mut bits = [0u64; 4];
    for &c in set {
        bits[usize::from(c >> 6)] |= 1 << (c & 63);
    }
    let hit = |c: u8| bits[usize::from(c >> 6)] >> (c & 63) & 1 == 1;
    b[from..].iter().position(|&c| hit(c)).map(|i| from + i)
}

/// `a.cmp(b)` as -1, 0 or 1.
pub fn cmp<T: Ord + ?Sized>(a: &T, b: &T) -> i64 {
    match a.cmp(b) {
        core::cmp::Ordering::Less => -1,
        core::cmp::Ordering::Equal => 0,
        core::cmp::Ordering::Greater => 1,
    }
}

/// L46's errors. `to_be_bytes`: `{a}` the value, `{b}` the count; `be_int`: `{a}` the offset,
/// `{b}` the count, `{c}` the length.
pub const TO_BE_COUNT: &str = "Int.to_be_bytes({b}): the byte count must be 1 to 8";
pub const TO_BE_FIT: &str = "Int.to_be_bytes({b}): {a} is not 0 to 256^{b} - 1; `to_be_bytes(8)` takes any Int";
pub const BE_INT_COUNT: &str = "Bytes.be_int({a}, {b}): the byte count must be 1 to 8";
pub const BE_INT_BOUNDS: &str = "Bytes.be_int({a}, {b}): out of bounds for length {c}; check `at + n <= len()` first";
/// L63's, the same with the little-endian names.
pub const TO_LE_COUNT: &str = "Int.to_le_bytes({b}): the byte count must be 1 to 8";
pub const TO_LE_FIT: &str = "Int.to_le_bytes({b}): {a} is not 0 to 256^{b} - 1; `to_le_bytes(8)` takes any Int";
pub const LE_INT_COUNT: &str = "Bytes.le_int({a}, {b}): the byte count must be 1 to 8";
pub const LE_INT_BOUNDS: &str = "Bytes.le_int({a}, {b}): out of bounds for length {c}; check `at + n <= len()` first";

pub enum BeErr {
    Count,
    Fit,
    Bounds,
}

/// `x.to_be_bytes(n)` (L46): the low `n` bytes of `x`, big-endian. `n` is 1 to 8; below 8, `x`
/// must be 0 to 2^(8n) - 1 (unsigned), at 8 any `Int` (two's complement).
pub fn to_be_bytes(x: i64, n: i64) -> Result<Vec<u8>, BeErr> {
    if !(1..=8).contains(&n) {
        return Err(BeErr::Count);
    }
    if n < 8 && !(0..1i64 << (8 * n)).contains(&x) {
        return Err(BeErr::Fit);
    }
    Ok(x.to_be_bytes()[8 - n as usize..].to_vec())
}

/// `b.be_int(at, n)` (L46): bytes `at` to `at + n` big-endian, unsigned for `n` 1 to 7, signed
/// (two's complement) for 8.
pub fn be_int(b: &[u8], at: i64, n: i64) -> Result<i64, BeErr> {
    Ok(int_bytes(b, at, n)?.iter().fold(0u64, |r, &c| r << 8 | u64::from(c)) as i64)
}

/// `x.to_le_bytes(n)` (L63): `to_be_bytes` with the bytes reversed, least significant first.
pub fn to_le_bytes(x: i64, n: i64) -> Result<Vec<u8>, BeErr> {
    let mut b = to_be_bytes(x, n)?;
    b.reverse();
    Ok(b)
}

/// `b.le_int(at, n)` (L63): `be_int` with the bytes read least significant first.
pub fn le_int(b: &[u8], at: i64, n: i64) -> Result<i64, BeErr> {
    Ok(int_bytes(b, at, n)?.iter().rfold(0u64, |r, &c| r << 8 | u64::from(c)) as i64)
}

/// The `n` bytes from `at` that `be_int` and `le_int` read, or their error.
fn int_bytes(b: &[u8], at: i64, n: i64) -> Result<&[u8], BeErr> {
    if !(1..=8).contains(&n) {
        return Err(BeErr::Count);
    }
    let n = n as usize;
    match usize::try_from(at) {
        Ok(at) if at <= b.len() && b.len() - at >= n => Ok(&b[at..at + n]),
        _ => Err(BeErr::Bounds),
    }
}

/// `b.utf8_valid_up_to()` (L46): the length of the longest valid UTF-8 prefix, as Rust's
/// `Utf8Error::valid_up_to` (`b.len()` when all of it is valid).
pub fn utf8_valid_up_to(b: &[u8]) -> usize {
    match core::str::from_utf8(b) {
        Ok(_) => b.len(),
        Err(e) => e.valid_up_to(),
    }
}

/// L66's error: `{a}` is the start given.
pub const CRC32_START: &str = "crc32 start {a} is not a CRC-32 (0 to 4294967295)";

/// CRC-32/ISO-HDLC's tables for slicing by 8: `CRC32[0]` is the byte-at-a-time table (reflected
/// polynomial 0xEDB88320), `CRC32[k][i]` is `CRC32[k - 1][i]` run on through one zero byte.
static CRC32: [[u32; 256]; 8] = crc32_tables();

const fn crc32_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let c = t[k - 1][i];
            t[k][i] = (c >> 8) ^ t[0][(c & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

/// `b.crc32(crc)` (L66): CRC-32/ISO-HDLC (zip's, gzip's, PNG's; zlib's `crc32(crc, b)`) of `b`
/// continuing from `crc`, 0 to start; `None` for a `crc` outside 0 to 0xFFFF_FFFF.
#[inline]
pub fn crc32(b: &[u8], crc: i64) -> Option<i64> {
    let mut c = !u32::try_from(crc).ok()?;
    // Two 8-byte steps a pass: compiled to Wasm, the loop's own cost is shared by 16 bytes.
    let (pairs, rest) = b.as_chunks::<16>();
    for w in pairs {
        let (x, y) = w.split_at(8);
        c = crc32_8(crc32_8(c, x), y);
    }
    let (eights, rest) = rest.as_chunks::<8>();
    for w in eights {
        c = crc32_8(c, w);
    }
    for &x in rest {
        c = CRC32[0][((c ^ u32::from(x)) & 0xff) as usize] ^ (c >> 8);
    }
    Some(i64::from(!c))
}

/// One slicing-by-8 step: `c` run on through the 8 bytes of `w`.
#[inline(always)]
fn crc32_8(c: u32, w: &[u8]) -> u32 {
    let t = &CRC32;
    let lo = u32::from_le_bytes([w[0], w[1], w[2], w[3]]) ^ c;
    let hi = u32::from_le_bytes([w[4], w[5], w[6], w[7]]);
    t[7][(lo & 0xff) as usize]
        ^ t[6][(lo >> 8 & 0xff) as usize]
        ^ t[5][(lo >> 16 & 0xff) as usize]
        ^ t[4][(lo >> 24) as usize]
        ^ t[3][(hi & 0xff) as usize]
        ^ t[2][(hi >> 8 & 0xff) as usize]
        ^ t[1][(hi >> 16 & 0xff) as usize]
        ^ t[0][(hi >> 24) as usize]
}

/// L48's errors. `within`: `{a}` is `lo`, `{b}` is `hi`.
pub const WITHIN_EMPTY: &str = "Int.within({a}, {b}): the range is empty; give `within` a non-empty range `lo < hi`";
pub const ALPHABET_EMPTY: &str =
    "Str.into_alphabet(\"\"): the alphabet is empty; give `into_alphabet` at least one character";
pub const ALPHABET_SIZE: &str =
    "Str.into_alphabet: the result would be over 2147483624 bytes; map a shorter text, or use an ASCII alphabet";

/// `x.within(lo, hi)` (L48): `lo + ((x - lo) mod (hi - lo))`, a Euclidean remainder, so every
/// `x` gives a value in `lo..hi` and one already there is returned unchanged; `None` if
/// `hi <= lo`. `x - lo` and the span may exceed `i64::MAX`, so they are taken in 128 bits
/// unless both fit.
pub fn within(x: i64, lo: i64, hi: i64) -> Option<i64> {
    if hi <= lo {
        return None;
    }
    // `r < n`, so `lo + r < hi`.
    if let (Some(n), Some(d)) = (hi.checked_sub(lo), x.checked_sub(lo)) {
        return Some(lo + d.rem_euclid(n));
    }
    let (x, lo, hi) = (i128::from(x), i128::from(lo), i128::from(hi));
    Some((lo + (x - lo).rem_euclid(hi - lo)) as i64)
}

pub enum AlphabetErr {
    Empty,
    Size,
}

/// `s.into_alphabet(chars)` (L48): each char of `s` replaced by `chars`' char at (its code point
/// mod `chars`' char count). The result has as many chars as `s`, at most `STR_MAX` bytes.
pub fn into_alphabet(s: &str, chars: &str) -> Result<String, AlphabetErr> {
    if chars.is_empty() {
        return Err(AlphabetErr::Empty);
    }
    if chars.is_ascii() {
        // One byte a char, so never longer than `s`; an ASCII `s` maps byte for byte.
        let a = chars.as_bytes();
        if s.is_ascii() {
            let b: Vec<u8> = s.bytes().map(|c| a[usize::from(c) % a.len()]).collect();
            return Ok(String::from_utf8(b).unwrap_or_default());
        }
        return Ok(s.chars().map(|c| char::from(a[c as usize % a.len()])).collect());
    }
    let a: Vec<char> = chars.chars().collect();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(a[c as usize % a.len()]);
        if out.len() as i64 > STR_MAX {
            return Err(AlphabetErr::Size);
        }
    }
    Ok(out)
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `b.to_base64()` (RFC 4648 section 4, padded) or, if `url`, `b.to_base64url()` (section 5,
/// without padding).
pub fn to_base64(b: &[u8], url: bool) -> String {
    let abc = if url { BASE64_URL } else { BASE64 };
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = (chunk.iter().enumerate()).fold(0u32, |n, (i, &c)| n | (u32::from(c) << (16 - 8 * i)));
        // One byte gives 2 characters, two give 3, three give 4.
        for i in 0..=chunk.len() {
            out.push(abc[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
        if !url {
            for _ in chunk.len()..3 {
                out.push('=');
            }
        }
    }
    out
}

/// `to_base64`'s inverse, strict: `None` on a character outside the alphabet (whitespace
/// included), padding that is missing or wrong (`url`: any `=`), or non-zero bits after the
/// last byte.
pub fn from_base64(s: &[u8], url: bool) -> Option<Vec<u8>> {
    let sextet = |c: u8| -> Option<u32> {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' if !url => 62,
            b'/' if !url => 63,
            b'-' if url => 62,
            b'_' if url => 63,
            _ => return None,
        };
        Some(u32::from(v))
    };
    let body = match url {
        true => s,
        false if !s.len().is_multiple_of(4) => return None,
        false => {
            let pad = s.iter().rev().take(2).take_while(|&&c| c == b'=').count();
            &s[..s.len() - pad]
        }
    };
    if body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
    for chunk in body.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= sextet(*c)? << (18 - 6 * i);
        }
        let bytes = chunk.len() - 1;
        // The bits below the last whole byte must be zero.
        if n & ((1 << (24 - 8 * bytes)) - 1) != 0 {
            return None;
        }
        out.extend_from_slice(&n.to_be_bytes()[1..=bytes]);
    }
    Some(out)
}

/// `Bytes.split` with an empty separator (H44).
pub const EMPTY_BYTES_SEPARATOR: &str = "`split` needs a non-empty separator";

/// `Bytes.find` (H44): the offset of the first match of `n` in `h`, `Some(0)` for an empty `n`.
/// Linear in both lengths whatever the bytes: `TwoWay`, as `Str.find` (P21).
pub fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    match n {
        [] => Some(0),
        [c] => h.iter().position(|b| b == c),
        _ => TwoWay::new(n).find(h, n),
    }
}

/// `Bytes.find_from(n, at)` (P21): `find` in `h[at..]`, as an offset in `h`; `at` is 0 to the
/// length (`FIND_FROM_AT` otherwise, checked by the caller).
pub fn find_from(h: &[u8], n: &[u8], at: usize) -> Option<usize> {
    find(&h[at..], n).map(|i| at + i)
}

/// `Bytes.find_from` with `at` outside 0 to the length: `{a}` is `at`, `{b}` the length.
pub const FIND_FROM_AT: &str = "find_from at {a} out of bounds for length {b}";

/// `Bytes.rfind`: the offset of the last match, `Some(h.len())` for an empty `n`.
pub fn rfind(h: &[u8], n: &[u8]) -> Option<usize> {
    match n {
        [] => Some(h.len()),
        [c] => h.iter().rposition(|b| b == c),
        _ => TwoWay::new(n).rfind(h, n),
    }
}

/// Two-way string matching (Crochemore-Perrin), core's `str::find` searcher over bytes: no
/// table, linear whatever the bytes, and a window whose far-end byte is not in the needle
/// skipped whole. `crit`/`crit_back`: the critical factorization for each direction; `period`:
/// the needle's period, exact unless `long`, then a lower bound and no memory is kept; `set`:
/// one bit for each needle byte value mod 64.
struct TwoWay {
    crit: usize,
    crit_back: usize,
    period: usize,
    set: u64,
    long: bool,
}

impl TwoWay {
    /// `n` is not empty.
    fn new(n: &[u8]) -> TwoWay {
        let fwd = |i: usize| n[i];
        let (c0, p0) = max_suffix(n.len(), fwd, false, 0);
        let (c1, p1) = max_suffix(n.len(), fwd, true, 0);
        let (crit, period) = if c0 > c1 { (c0, p0) } else { (c1, p1) };
        if n[..crit] == n[period..period + crit] {
            let back = |i: usize| n[n.len() - 1 - i];
            let (b0, _) = max_suffix(n.len(), back, false, period);
            let (b1, _) = max_suffix(n.len(), back, true, period);
            let set = byteset(&n[..period]);
            TwoWay {
                crit,
                crit_back: n.len() - b0.max(b1),
                period,
                set,
                long: false,
            }
        } else {
            let period = crit.max(n.len() - crit) + 1;
            TwoWay {
                crit,
                crit_back: crit,
                period,
                set: byteset(n),
                long: true,
            }
        }
    }

    fn has(&self, b: u8) -> bool {
        self.set >> (b & 63) & 1 != 0
    }

    /// The first match of `n` (the needle this was built for) in `h`.
    fn find(&self, h: &[u8], n: &[u8]) -> Option<usize> {
        // `mem`: a prefix of `n` this long is known to match at `pos` (not `long` only).
        let (mut pos, mut mem) = (0, 0);
        'search: while pos + n.len() <= h.len() {
            let w = &h[pos..pos + n.len()];
            if !self.has(w[n.len() - 1]) {
                pos += n.len();
                mem = 0;
                continue;
            }
            let start = if self.long { self.crit } else { self.crit.max(mem) };
            for i in start..n.len() {
                if n[i] != w[i] {
                    pos += i - self.crit + 1;
                    mem = 0;
                    continue 'search;
                }
            }
            let stop = if self.long { 0 } else { mem };
            for i in (stop..self.crit).rev() {
                if n[i] != w[i] {
                    pos += self.period;
                    if !self.long {
                        mem = n.len() - self.period;
                    }
                    continue 'search;
                }
            }
            return Some(pos);
        }
        None
    }

    /// The last match of `n` in `h`: `find` mirrored.
    fn rfind(&self, h: &[u8], n: &[u8]) -> Option<usize> {
        // `mem`: the window's bytes from here on are known to match (not `long` only).
        let (mut end, mut mem) = (h.len(), n.len());
        'search: while end >= n.len() {
            let w = &h[end - n.len()..end];
            if !self.has(w[0]) {
                end -= n.len();
                mem = n.len();
                continue;
            }
            let crit = if self.long {
                self.crit_back
            } else {
                self.crit_back.min(mem)
            };
            for i in (0..crit).rev() {
                if n[i] != w[i] {
                    end -= self.crit_back - i;
                    mem = n.len();
                    continue 'search;
                }
            }
            let stop = if self.long { n.len() } else { mem };
            for i in self.crit_back..stop {
                if n[i] != w[i] {
                    end -= self.period;
                    mem = self.period;
                    continue 'search;
                }
            }
            return Some(end - n.len());
        }
        None
    }
}

/// One bit for each byte value mod 64 in `b`.
fn byteset(b: &[u8]) -> u64 {
    b.iter().fold(0, |s, &c| s | 1 << (c & 63))
}

/// The maximal suffix of `x(0)..x(len)` in lexical order (reversed if `greater`): its start and
/// period, stopping once the period is `known` (core's `maximal_suffix`).
fn max_suffix(len: usize, x: impl Fn(usize) -> u8, greater: bool, known: usize) -> (usize, usize) {
    let (mut left, mut right, mut offset, mut period) = (0, 1, 0, 1);
    while right + offset < len {
        let (a, b) = (x(right + offset), x(left + offset));
        if (a < b && !greater) || (a > b && greater) {
            right += offset + 1;
            offset = 0;
            period = right - left;
        } else if a == b {
            if offset + 1 == period {
                right += offset + 1;
                offset = 0;
            } else {
                offset += 1;
            }
        } else {
            left = right;
            right += 1;
            offset = 0;
            period = 1;
        }
        if period == known {
            break;
        }
    }
    (left, period)
}

/// `Bytes.split(sep)`, `sep` not empty: the parts between non-overlapping matches, left to
/// right, as `str::split`'s; the searcher built once.
pub fn split<'a>(h: &'a [u8], sep: &[u8]) -> Vec<&'a [u8]> {
    let tw = TwoWay::new(sep);
    let mut parts = Vec::new();
    let mut start = 0;
    while let Some(k) = tw.find(&h[start..], sep) {
        parts.push(&h[start..start + k]);
        start += k + sep.len();
    }
    parts.push(&h[start..]);
    parts
}

/// `Bytes.lines()`: `str::lines` over bytes: split at `\n`, one `\r` before it dropped, no final
/// empty line.
pub fn lines(h: &[u8]) -> impl Iterator<Item = &[u8]> {
    h.split_inclusive(|&b| b == b'\n').map(|l| match l.strip_suffix(b"\n") {
        Some(l) => l.strip_suffix(b"\r").unwrap_or(l),
        None => l,
    })
}

/// `Str.is_alphanumeric()` (L61): `s` is non-empty and every character is alphanumeric, as Rust's
/// `char::is_alphanumeric` (Unicode Alphabetic or Numeric). ASCII is tested 8 bytes at a time.
pub fn is_alphanumeric(s: &str) -> bool {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;
    // Per byte of an ASCII word, the high bit set when the byte is at least `c`.
    let ge = |w: u64, c: u8| (w + (0x80 - c as u64) * ONES) & HIGH;
    let b = s.as_bytes();
    let mut i = 0;
    for chunk in b.as_chunks::<8>().0 {
        let w = u64::from_le_bytes(*chunk);
        if w & HIGH != 0 {
            break;
        }
        // `| 0x20` folds `A-Z` onto `a-z` and moves nothing else into `a-z`.
        let l = w | (0x20 * ONES);
        if (ge(w, b'0') & !ge(w, b':')) | (ge(l, b'a') & !ge(l, b'{')) != HIGH {
            return false;
        }
        i += 8;
    }
    !b.is_empty() && s[i..].chars().all(char::is_alphanumeric)
}
