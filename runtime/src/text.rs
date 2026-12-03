//! `Str` and `Bytes` operations, with the interpreter's results and errors (lang/src/eval.rs).
//!
//! Every function borrows its pointer arguments and returns a new object with count 1 (or a
//! plain value). A `Str` always holds valid UTF-8: only `new_str`, `to_str` and these
//! operations make one, so `str_of` need not check.
//!
//! An `Err` is a program error: codegen turns it into a `trap` with the site's message.
//! Nothing here panics on a program's input.
//!
//! Each `unsafe fn` here has the contract of `obj`'s: its pointers keep the `obj` invariants for
//! `t`, and each is a `Str` or `Bytes` as the function says.

use crate::desc::{self, Table};
use crate::obj::{self, to_slot, Header, List};
use alloc::string::ToString;

/// Why an operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Err {
    /// `split` with an empty separator.
    EmptySeparator,
    /// `to_str` of bytes that are not UTF-8.
    InvalidUtf8,
    /// A `Bytes` index outside `0..len`.
    OutOfBounds,
    /// A `push` of an `Int` outside `0..=255`.
    ByteRange,
    /// A `slice(a, b)` unless `0 <= a <= b <= len`.
    SliceBounds,
    /// A `Str.slice(a, b)` in bounds whose `a` or `b` is inside a character.
    CharBoundary,
}

/// A `Str` holding a copy of `s`.
pub fn new_str(s: &str) -> *mut Header {
    obj::new_bytes(desc::STR, s.as_bytes())
}

/// A `Bytes` holding a copy of `b`.
pub fn new_bytes(b: &[u8]) -> *mut Header {
    obj::new_bytes(desc::BYTES, b)
}

/// A `Str`'s contents.
///
/// # Safety
/// `p` is a `Str` that outlives `'a` unchanged.
unsafe fn str_of<'a>(p: *mut Header) -> &'a str {
    // SAFETY: the caller's guarantee; a `Str` is UTF-8 (module doc).
    unsafe { core::str::from_utf8_unchecked(obj::bytes(p)) }
}

/// `len` of a `Str` or `Bytes`, in bytes.
///
/// # Safety
/// The module's contract.
pub unsafe fn len(p: *mut Header) -> i64 {
    // SAFETY: the caller's guarantee.
    unsafe { obj::bytes(p).len() as i64 }
}

/// Structural equality of two `Str`s or two `Bytes`.
///
/// # Safety
/// The module's contract; `a` and `b` are both `Str` or both `Bytes`.
pub unsafe fn eq(a: *mut Header, b: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { bytes_eq(obj::bytes(a), obj::bytes(b)) }
}

/// `a == b`, 8 bytes at a time while 8 are left, then byte by byte (C8b2): on wasm32 `[u8]`'s
/// own `==` is `memcmp`, a loop over single bytes.
pub fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && {
        let i = same_words(a, b);
        a[i..].iter().zip(&b[i..]).all(|(p, q)| p == q)
    }
}

/// Whether one of `xs`, the elements of a `List<Str>` or `List<Bytes>`, has the bytes of `v`.
/// A `v` under 8 bytes is read as one `tail_word` once, and each element of its length
/// compared with it as one word (P14).
///
/// # Safety
/// The module's contract; each of `xs` is a live `Str` or `Bytes`.
pub(crate) unsafe fn any_eq(xs: &[u64], v: &[u8]) -> bool {
    // SAFETY: the caller's guarantee.
    let each = |x: u64| unsafe { obj::bytes(obj::from_slot(x)) };
    match v.len() < 8 {
        true => {
            let w = tail_word(v);
            xs.iter().any(|&x| {
                let b = each(x);
                b.len() == v.len() && tail_word(b) == w
            })
        }
        false => xs.iter().any(|&x| bytes_eq(each(x), v)),
    }
}

/// `a.cmp(b)` by bytes: 8 at a time while 8 are left in both, then byte by byte, so a short
/// string that differs early costs no more than `memcmp`. In an unequal word the lowest
/// differing byte (the word is little-endian) is the first: Wasm has no byte swap, so this
/// finds it with `ctz` rather than comparing big-endian words.
pub fn bytes_cmp(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    let n = a.len().min(b.len());
    let mut i = same_words(a, b);
    if i + 8 <= n {
        let (p, q) = (word(a, i), word(b, i));
        let at = (p ^ q).trailing_zeros() / 8 * 8;
        return ((p >> at) & 0xff).cmp(&((q >> at) & 0xff));
    }
    while i < n {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
        i += 1;
    }
    a.len().cmp(&b.len())
}

/// The offset of the first 8-byte word where `a` and `b` differ, else of the first byte after
/// the whole words both have: every byte before it is equal.
fn same_words(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0;
    while i + 8 <= n && word(a, i) == word(b, i) {
        i += 8;
    }
    i
}

/// The 8 bytes of `s` at `i`, little-endian (byte `i` lowest).
fn word(s: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(s[i..i + 8].try_into().expect("8 bytes"))
}

/// `a + b` on `Str`s.
///
/// # Safety
/// The module's contract.
pub unsafe fn concat(a: *mut Header, b: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee; `p` has room for both, `a`'s bytes then `len`.
    unsafe {
        let (a, b) = (obj::bytes(a), obj::bytes(b));
        let len = a.len() + b.len();
        let p = obj::new_bytes_cap(desc::STR, a, len);
        core::ptr::copy_nonoverlapping(b.as_ptr(), obj::field(p, obj::BYTES_DATA + a.len()), b.len());
        *obj::field::<u32>(p, 8) = u32::try_from(len).expect("over 4 GiB");
        p
    }
}

/// The capacity to grow to for `needed` bytes from capacity `cap`: at least double, so a run
/// of appends copies O(final length) bytes in all.
fn grown(needed: usize, cap: usize) -> usize {
    // Doubling stops at 1 GiB: twice that would not fit a `Layout` on wasm32.
    needed.max(cap.saturating_mul(2).min(1 << 30)).max(16)
}

/// `a + b` on `Str`s for `a = a + b`, taking `a`'s reference and borrowing `b`. If this is
/// `a`'s only reference, `b` is appended to `a` itself (in its spare capacity, or after moving
/// it to a buffer at least twice as large); otherwise (shared or pinned) the result is a new
/// `Str` with room to grow, and `a` is dropped. Returns the result, count 1.
///
/// `a` and `b` may be one object: it is then copied, never grown under `b`, and dropped once
/// copied, so the caller may hold one reference or two.
///
/// # Safety
/// The module's contract.
pub unsafe fn append(t: &Table, a: *mut Header, b: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee; `a` has `len` and `cap` at 8 and 12 and `cap` bytes of
    // room. `b` stays live and unchanged until its bytes are copied: only an `a` with count 1,
    // which is then not `b`, is written before that, and `a` is freed after.
    unsafe {
        let add = obj::bytes(b);
        let len = *obj::field::<u32>(a, 8) as usize;
        let cap = *obj::field::<u32>(a, 12) as usize;
        let needed = len.checked_add(add.len()).expect("over 4 GiB");
        let len32 = u32::try_from(needed).expect("over 4 GiB");
        if (*a).rc == 1 && a != b {
            let a = if needed <= cap {
                a
            } else {
                obj::regrow(a, grown(needed, cap))
            };
            copy_bytes(add, obj::field(a, obj::BYTES_DATA + len));
            *obj::field::<u32>(a, 8) = len32;
            a
        } else {
            // `a` is dropped after `b`'s bytes are copied: it may be `b` (C8b2).
            let q = obj::new_bytes_cap(desc::STR, obj::bytes(a), grown(needed, len));
            copy_bytes(add, obj::field(q, obj::BYTES_DATA + len));
            *obj::field::<u32>(q, 8) = len32;
            obj::dec(t, a);
            q
        }
    }
}

/// Copies `src` to `dst`. Up to 8 bytes as at most two loads and stores of a fixed size
/// (overlapping when the length is between), so no `memory.copy`, which Wasmtime makes a call
/// out of the module: slow for the one character `s = s + c` appends (C20); a longer copy is
/// `copy_nonoverlapping`.
///
/// # Safety
/// `dst` is valid for `src.len()` bytes and does not overlap `src`.
unsafe fn copy_bytes(src: &[u8], dst: *mut u8) {
    let (n, p) = (src.len(), src.as_ptr());
    // SAFETY: the caller's guarantee; each copy is within the first `n` bytes of both.
    unsafe {
        match n {
            0 => {}
            1 => *dst = *p,
            2..=3 => {
                core::ptr::copy_nonoverlapping(p, dst, 2);
                core::ptr::copy_nonoverlapping(p.add(n - 2), dst.add(n - 2), 2);
            }
            4..=8 => {
                core::ptr::copy_nonoverlapping(p, dst, 4);
                core::ptr::copy_nonoverlapping(p.add(n - 4), dst.add(n - 4), 4);
            }
            _ => core::ptr::copy_nonoverlapping(p, dst, n),
        }
    }
}

/// The capacity of a `Bytes` that `to_bytes` makes from a `Str` under 16 bytes: `push`'s first
/// growth, so one `push` does not regrow it (C8c4).
pub const BYTES_START: usize = 16;

/// `Str.to_bytes()`.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_bytes(s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let b = unsafe { obj::bytes(s) };
    obj::new_bytes_cap(desc::BYTES, b, b.len().max(BYTES_START))
}

/// `Str.to_bytes()` taking `s`'s reference (C8c4): if it is the only one, `s` becomes the
/// `Bytes` (the layouts are one: only the descriptor word changes); otherwise (shared or
/// pinned) the result is `to_bytes`'s copy and `s` is dropped.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_bytes_owned(t: &Table, s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee; with count 1 nothing else sees the descriptor change.
    unsafe {
        if (*s).rc == 1 {
            (*s).desc = desc::BYTES;
            return s;
        }
        let b = to_bytes(s);
        obj::dec(t, s);
        b
    }
}

/// `Bytes.to_str()`; `InvalidUtf8` unless the bytes are UTF-8.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_str(b: *mut Header) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee.
    match core::str::from_utf8(unsafe { obj::bytes(b) }) {
        Ok(s) => Ok(new_str(s)),
        Err(_) => Err(Err::InvalidUtf8),
    }
}

/// `Bytes.try_to_str()`'s payload, a new `Str` (`to_str`'s check), without the `Option` object.
///
/// # Safety
/// The module's contract.
pub unsafe fn try_to_str_opt(b: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { to_str(b) }.ok().map(to_slot)
}

/// `Str.url_decode()`'s payload (`form_decode()`'s when `form`), a new `Str` (conv.rs), when
/// the decoded bytes are UTF-8.
///
/// # Safety
/// The module's contract.
pub unsafe fn url_decode_opt(s: *mut Header, form: bool) -> Option<u64> {
    let decode = if form {
        crate::conv::form_decode
    } else {
        crate::conv::url_decode
    };
    // SAFETY: the caller's guarantee.
    let b = decode(unsafe { obj::bytes(s) })?;
    core::str::from_utf8(&b).ok().map(|s| to_slot(new_str(s)))
}

/// `Bytes.to_str()` taking `b`'s reference (C8c4): the bytes are checked as `to_str`'s; if the
/// reference is the only one, `b` becomes the `Str`, otherwise the result is a copy and `b` is
/// dropped. On `InvalidUtf8` the reference stays the caller's (which traps).
///
/// # Safety
/// The module's contract.
pub unsafe fn to_str_owned(t: &Table, b: *mut Header) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee; with count 1 nothing else sees the descriptor change.
    unsafe {
        if core::str::from_utf8(obj::bytes(b)).is_err() {
            return Err(Err::InvalidUtf8);
        }
        if (*b).rc == 1 {
            (*b).desc = desc::STR;
            return Ok(b);
        }
        let s = obj::new_bytes(desc::STR, obj::bytes(b));
        obj::dec(t, b);
        Ok(s)
    }
}

/// `Int.to_str()`.
pub fn int_to_str(n: i64) -> *mut Header {
    obj::new_bytes(desc::STR, int_text(n, &mut [0; 20]))
}

/// `n` in decimal, as `{}` writes it, in the end of `buf`, without `core::fmt` (C8b6). 20 bytes
/// hold `i64::MIN`: a sign and 19 digits.
pub fn int_text(n: i64, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    let mut m = n.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (m % 10) as u8;
        m /= 10;
        if m == 0 {
            break;
        }
    }
    if n < 0 {
        i -= 1;
        buf[i] = b'-';
    }
    &buf[i..]
}

/// `Float.to_str()`: Rust's `{}`, as the interpreter's `to_string`.
pub fn float_to_str(x: f64) -> *mut Header {
    new_str(&x.to_string())
}

/// `Str.parse_float()`: an `Option<Float>` with descriptor `opt` (the payload as its bits), as
/// Rust's `f64::from_str`. `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn parse_float(t: &Table, opt: u32, none: *mut Header, s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, opt, none, parse_float_opt(s)) }
}

/// `parse_float`'s payload (the bits) without the `Option` object (C8c1).
///
/// # Safety
/// The module's contract.
pub unsafe fn parse_float_opt(s: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).parse::<f64>().ok().map(f64::to_bits) }
}

/// Offsets `a..b` as a range within `len`; `SliceBounds` unless `0 <= a <= b <= len`.
fn range(a: i64, b: i64, len: usize) -> Result<core::ops::Range<usize>, Err> {
    match (usize::try_from(a), usize::try_from(b)) {
        (Ok(x), Ok(y)) if x <= y && y <= len => Ok(x..y),
        _ => Err(Err::SliceBounds),
    }
}

/// `Str.slice(a, b)`: bytes `a..b` as a new `Str`; `SliceBounds`, then `CharBoundary` if either
/// end splits a character.
///
/// # Safety
/// The module's contract.
pub unsafe fn slice(s: *mut Header, a: i64, b: i64) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee.
    let s = unsafe { str_of(s) };
    s.get(range(a, b, s.len())?).map(new_str).ok_or(Err::CharBoundary)
}

/// `Bytes.slice(a, b)`: bytes `a..b` as a new `Bytes`; `SliceBounds`.
///
/// # Safety
/// The module's contract.
pub unsafe fn bytes_slice(p: *mut Header, a: i64, b: i64) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee.
    let v = unsafe { obj::bytes(p) };
    Ok(new_bytes(&v[range(a, b, v.len())?]))
}

/// A `List` (descriptor `list`, of `Str`) of new `Str`s.
fn strs<'a>(list: u32, parts: impl Iterator<Item = &'a str>) -> *mut Header {
    obj::new_list(list, parts.map(|s| to_slot(new_str(s))).collect::<List>())
}

/// `Str.split(sep)`: a `List<Str>` with descriptor `list`. `EmptySeparator` if `sep` is empty.
///
/// # Safety
/// The module's contract; `list` is the descriptor of `List<Str>`.
pub unsafe fn split(list: u32, s: *mut Header, sep: *mut Header) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let sep = str_of(sep);
        if sep.is_empty() {
            return Err(Err::EmptySeparator);
        }
        let s = str_of(s);
        Ok(match *sep.as_bytes() {
            [c] => split_byte(list, desc::STR, s.as_bytes(), c),
            _ if sep.len() <= SHORT => split_short(list, desc::STR, s.as_bytes(), sep.as_bytes()),
            _ => strs(list, s.split(sep)),
        })
    }
}

/// `Bytes.split(sep)` (H44): a `List<Bytes>` with descriptor `list`, `Str.split`'s parts over
/// bytes. `EmptySeparator` if `sep` is empty.
///
/// # Safety
/// The module's contract; `list` is the descriptor of `List<Bytes>`.
pub unsafe fn bytes_split(list: u32, b: *mut Header, sep: *mut Header) -> Result<*mut Header, Err> {
    // SAFETY: the caller's guarantee.
    let (b, sep) = unsafe { (obj::bytes(b), obj::bytes(sep)) };
    Ok(match *sep {
        [] => return Err(Err::EmptySeparator),
        [c] => split_byte(list, desc::BYTES, b, c),
        _ if sep.len() <= SHORT => split_short(list, desc::BYTES, b, sep),
        _ => {
            let parts = crate::conv::split(b, sep);
            obj::new_list(list, parts.into_iter().map(|p| to_slot(new_bytes(p))).collect::<List>())
        }
    })
}

/// `Bytes.lines()` (H44): a `List<Bytes>` with descriptor `list`, `Str.lines`' rule over bytes
/// (`lang::conv::lines`): split at `\n`, found 8 bytes at a time, one `\r` before it dropped, no
/// final empty line.
///
/// # Safety
/// The module's contract; `list` is the descriptor of `List<Bytes>`.
pub unsafe fn bytes_lines(list: u32, b: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let s = unsafe { obj::bytes(b) };
    let mut parts = List::new();
    let mut start = 0;
    each_byte(s, b'\n', |i| {
        let end = if i > start && s[i - 1] == b'\r' { i - 1 } else { i };
        parts.push(to_slot(new_bytes(&s[start..end])));
        start = i + 1;
    });
    if start < s.len() {
        parts.push(to_slot(new_bytes(&s[start..])));
    }
    obj::new_list(list, parts)
}

/// `Bytes.find(n)`'s payload (H44).
///
/// # Safety
/// The module's contract.
pub unsafe fn bytes_find_opt(b: *mut Header, n: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    let (h, n) = unsafe { (obj::bytes(b), obj::bytes(n)) };
    bytes_find(h, n).map(|i| i as u64)
}

/// The first match of `n` in `h`: `find_short` for a needle of 1 to `SHORT` bytes, else
/// `lang::conv::find` (two-way, as `str::find`; P21).
pub fn bytes_find(h: &[u8], n: &[u8]) -> Option<usize> {
    match n.len() {
        1..=SHORT => find_short(h, n),
        _ => crate::conv::find(h, n),
    }
}

/// `Bytes.rfind(n)`'s payload (H44).
///
/// # Safety
/// The module's contract.
pub unsafe fn bytes_rfind_opt(b: *mut Header, n: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { crate::conv::rfind(obj::bytes(b), obj::bytes(n)).map(|i| i as u64) }
}

/// `Str.rfind(sub)`'s payload (H44).
///
/// # Safety
/// The module's contract.
pub unsafe fn rfind_opt(s: *mut Header, sub: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).rfind(str_of(sub)).map(|i| i as u64) }
}

/// `Bytes.to_str_lossy()` (H44): a new `Str`, each maximal invalid sequence U+FFFD.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_str_lossy(b: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    new_str(&alloc::string::String::from_utf8_lossy(unsafe { obj::bytes(b) }))
}

/// `split` at the one-byte separator `c` (C8b6): the list sized once by counting `c` first,
/// and `c` found 8 bytes at a time; each part an object of descriptor `elem`. For a `Str`, `c`
/// is ASCII (a one-byte `Str`), and an ASCII byte in UTF-8 is always a whole character, so these
/// are `str::split`'s parts, and each is UTF-8.
fn split_byte(list: u32, elem: u32, s: &[u8], c: u8) -> *mut Header {
    let mut n = 1;
    each_byte(s, c, |_| n += 1);
    let mut parts = List::with_capacity(n);
    let mut start = 0;
    each_byte(s, c, |i| {
        parts.push(to_slot(obj::new_bytes(elem, &s[start..i])));
        start = i + 1;
    });
    parts.push(to_slot(obj::new_bytes(elem, &s[start..])));
    obj::new_list(list, parts)
}

/// `split` at a separator of 2 to `SHORT` bytes (C20): each match found by `find_short`, so no
/// searcher is built; each part an object of descriptor `elem`. A match of a UTF-8 separator in
/// UTF-8 text starts and ends at character boundaries, so a `Str`'s parts are `str::split`'s,
/// each UTF-8.
fn split_short(list: u32, elem: u32, s: &[u8], sep: &[u8]) -> *mut Header {
    let mut parts = List::new();
    let mut start = 0;
    while let Some(k) = find_short(&s[start..], sep) {
        parts.push(to_slot(obj::new_bytes(elem, &s[start..start + k])));
        start += k + sep.len();
    }
    parts.push(to_slot(obj::new_bytes(elem, &s[start..])));
    obj::new_list(list, parts)
}

/// The longest needle `find_short` takes: `contains`, `find` and `split` with a needle of at
/// most this many bytes scan for it directly instead of building core's two-way searcher,
/// whose setup costs more than the scan on short strings (C20).
const SHORT: usize = 8;

/// The offset of the first match of `n` (1 to `SHORT` bytes) in `h`: the bytes equal to `n`'s
/// first found 8 at a time (the last fewer than 8 as one `tail_word`), each followed by the
/// rest of `n` (under 8 bytes) compared as one word. A haystack under 8 bytes takes its own
/// path with no loop over words, whose setup costs more than the search there (P12).
fn find_short(h: &[u8], n: &[u8]) -> Option<usize> {
    if h.len() < 8 {
        let mut m = tail_equal(h, 0, n[0]);
        if n.len() == 1 {
            return (m != 0).then(|| (m.trailing_zeros() / 8) as usize);
        }
        while m != 0 {
            let k = (m.trailing_zeros() / 8) as usize;
            if k + n.len() > h.len() {
                return None;
            }
            if rest_eq(h, n, k) {
                return Some(k);
            }
            m &= m - 1;
        }
        return None;
    }
    let starts = &h[..(h.len() + 1).checked_sub(n.len())?];
    let rest = tail_word(&n[1..]);
    let mut i = 0;
    while i < starts.len() {
        let mut m = match i + 8 <= starts.len() {
            true => bytes_equal(word(starts, i), n[0]),
            false => tail_equal(starts, i, n[0]),
        };
        while m != 0 {
            let k = i + (m.trailing_zeros() / 8) as usize;
            if n.len() == 1 || tail_word(&h[k + 1..k + n.len()]) == rest {
                return Some(k);
            }
            m &= m - 1;
        }
        i += 8;
    }
    None
}

/// Whether `h` from `k + 1` starts with `n[1..]` (under 8 bytes), compared as one word.
#[inline(always)]
fn rest_eq(h: &[u8], n: &[u8], k: usize) -> bool {
    tail_word(&h[k + 1..k + n.len()]) == tail_word(&n[1..])
}

const LOW7: u64 = 0x7f7f_7f7f_7f7f_7f7f;

/// A mask with the high bit set in each byte of `w` equal to `c`, exactly: `(x & LOW7) + LOW7`
/// sets it in each byte of `x` whose low 7 bits are not all 0, without carrying into the next.
fn bytes_equal(w: u64, c: u8) -> u64 {
    let x = w ^ (u64::from(c) * 0x0101_0101_0101_0101);
    !(((x & LOW7) + LOW7) | x | LOW7)
}

/// `bytes_equal` of the bytes of `s` from `i` as one `tail_word`, the padding's bytes cleared;
/// 0 unless 1 to 7 bytes are left from `i`.
fn tail_equal(s: &[u8], i: usize, c: u8) -> u64 {
    match s.len().checked_sub(i) {
        Some(r @ 1..8) => bytes_equal(tail_word(&s[i..]), c) & (u64::MAX >> (64 - 8 * r)),
        _ => 0,
    }
}

/// `s`, fewer than 8 bytes, as a little-endian word, zero-padded: two loads that may overlap
/// (P12), where a loop over the bytes costs about 25 fuel a byte.
fn tail_word(s: &[u8]) -> u64 {
    let n = s.len();
    assert!(n < 8);
    let two = |a: usize| u64::from(u16::from_le_bytes(*s[a..].first_chunk().expect("2 bytes")));
    let four = |a: usize| u64::from(u32::from_le_bytes(*s[a..].first_chunk().expect("4 bytes")));
    match n {
        0 => 0,
        1 => u64::from(s[0]),
        2..4 => two(0) | two(n - 2) << (8 * (n - 2)),
        _ => four(0) | four(n - 4) << (8 * (n - 4)),
    }
}

/// Calls `f` with the offset of each byte of `s` equal to `c`, in order: 8 bytes at a time
/// while 8 are left, then the rest as one `tail_word`.
fn each_byte(s: &[u8], c: u8, mut f: impl FnMut(usize)) {
    let mut i = 0;
    while i + 8 <= s.len() {
        let mut m = bytes_equal(word(s, i), c);
        while m != 0 {
            f(i + (m.trailing_zeros() / 8) as usize);
            m &= m - 1;
        }
        i += 8;
    }
    let mut m = tail_equal(s, i, c);
    while m != 0 {
        f(i + (m.trailing_zeros() / 8) as usize);
        m &= m - 1;
    }
}

/// `Str.lines()`: a `List<Str>` with descriptor `list`. As Rust's `lines`: splits at `\n`,
/// drops one trailing `\r` per line and no final empty line.
///
/// # Safety
/// The module's contract; `list` is the descriptor of `List<Str>`.
pub unsafe fn lines(list: u32, s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { strs(list, str_of(s).lines()) }
}

/// `Str.chars()`: a `List<Str>` with descriptor `list`, one `Str` per Unicode scalar value.
///
/// # Safety
/// The module's contract; `list` is the descriptor of `List<Str>`.
pub unsafe fn chars(list: u32, s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let s = unsafe { str_of(s) };
    let v: List = if s.is_ascii() {
        let base = to_slot(ascii(0));
        s.bytes()
            .map(|b| base + u64::from(b) * size_of::<Char1>() as u64)
            .collect()
    } else {
        let mut v = List::with_capacity(s.chars().count());
        v.extend(s.char_indices().map(|(i, c)| match c.is_ascii() {
            true => to_slot(ascii(c as u8)),
            false => to_slot(new_str(&s[i..i + c.len_utf8()])),
        }));
        v
    };
    obj::new_list(list, v)
}

/// A one-byte `Str`, pinned like a literal: `chars()` shares these rather than allocating one
/// per ASCII character (P9). Never written: `inc`, `dec` and `unique` leave a pinned object
/// alone, and a `Str` is changed in place only at count 1.
#[repr(C, align(8))]
struct Char1([u32; 4], [u8; 8]);
const _: () = assert!(core::mem::offset_of!(Char1, 1) == obj::BYTES_DATA);

static ASCII: [Char1; 128] = {
    let mut t = [const { Char1([obj::PINNED, desc::STR, 1, 1], [0; 8]) }; 128];
    let mut i = 0;
    while i < 128 {
        t[i].1[0] = i as u8;
        i += 1;
    }
    t
};

/// Bytes from one pinned ASCII `Str` to the next: compiled `for c in s.chars()` takes byte
/// `b`'s as `ascii(0) + b * CHAR1` (P9; codegen/src/lib.rs `CHAR1`).
pub const CHAR1: usize = size_of::<Char1>();
const _: () = assert!(CHAR1 == 24);

/// The pinned `Str` holding ASCII byte `b`.
pub fn ascii(b: u8) -> *mut Header {
    (&raw const ASCII[b as usize]).cast::<Header>().cast_mut()
}

/// The character of `s` starting at byte `i`, as `chars()` gives it: compiled
/// `for c in s.chars()` calls this for each non-ASCII character instead of building the list
/// (P9). Traps (a slice panic) unless `i` is a character boundary before the end.
///
/// # Safety
/// The module's contract.
pub unsafe fn char_at(s: *mut Header, i: usize) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let s = unsafe { str_of(s) };
    let c = s[i..].chars().next().expect("before the end");
    match c.is_ascii() {
        true => ascii(c as u8),
        false => new_str(&s[i..i + c.len_utf8()]),
    }
}

/// `Str.trim()`: Unicode whitespace off both ends.
///
/// # Safety
/// The module's contract.
pub unsafe fn trim(s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { new_str(str_of(s).trim()) }
}

/// `Str.contains(sub)`.
///
/// # Safety
/// The module's contract.
pub unsafe fn contains(s: *mut Header, sub: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { search(s, sub).is_some() }
}

/// `Str.starts_with(prefix)`.
///
/// # Safety
/// The module's contract.
pub unsafe fn starts_with(s: *mut Header, prefix: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).starts_with(str_of(prefix)) }
}

/// `Str.parse_int()`: an `Option<Int>` with descriptor `opt`, as Rust's `i64::from_str`: an
/// optional `+` or `-` then digits, nothing else. `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn parse_int(t: &Table, opt: u32, none: *mut Header, s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, opt, none, parse_int_opt(s)) }
}

/// `parse_int`'s payload without the `Option` object (C8c1).
///
/// # Safety
/// The module's contract.
pub unsafe fn parse_int_opt(s: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).parse::<i64>().ok().map(|n| n as u64) }
}

/// `Str.ends_with(suffix)`.
///
/// # Safety
/// The module's contract.
pub unsafe fn ends_with(s: *mut Header, suffix: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).ends_with(str_of(suffix)) }
}

/// `Str.strip_prefix(p)`: an `Option<Str>` with descriptor `opt`; `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn strip_prefix(t: &Table, opt: u32, none: *mut Header, s: *mut Header, p: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, opt, none, strip_prefix_opt(s, p)) }
}

/// `strip_prefix`'s payload, a new `Str`, without the `Option` object (C8c1).
///
/// # Safety
/// The module's contract.
pub unsafe fn strip_prefix_opt(s: *mut Header, p: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).strip_prefix(str_of(p)).map(|r| to_slot(new_str(r))) }
}

/// `Str.strip_suffix(p)`: an `Option<Str>` with descriptor `opt`; `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn strip_suffix(t: &Table, opt: u32, none: *mut Header, s: *mut Header, p: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, opt, none, strip_suffix_opt(s, p)) }
}

/// `strip_suffix`'s payload, a new `Str`, without the `Option` object (C8c1).
///
/// # Safety
/// The module's contract.
pub unsafe fn strip_suffix_opt(s: *mut Header, p: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { str_of(s).strip_suffix(str_of(p)).map(|r| to_slot(new_str(r))) }
}

/// `Str.find(sub)`: the byte offset of the first match, an `Option<Int>` with descriptor `opt`;
/// `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn find(t: &Table, opt: u32, none: *mut Header, s: *mut Header, sub: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, opt, none, find_opt(s, sub)) }
}

/// `find`'s payload without the `Option` object (C8c1).
///
/// # Safety
/// The module's contract.
pub unsafe fn find_opt(s: *mut Header, sub: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe { search(s, sub).map(|i| i as u64) }
}

/// The offset of the first match of `sub` in `s`, as `str::find`: `find_short` for a needle of
/// 1 to `SHORT` bytes.
///
/// # Safety
/// The module's contract.
unsafe fn search(s: *mut Header, sub: *mut Header) -> Option<usize> {
    // SAFETY: the caller's guarantee.
    let (s, sub) = unsafe { (str_of(s), str_of(sub)) };
    match sub.len() {
        1..=SHORT => find_short(s.as_bytes(), sub.as_bytes()),
        _ => find_long(s, sub),
    }
}

/// `str::find`, out of line so that `search`'s callers do not set up its searcher's frame
/// (P12).
#[inline(never)]
fn find_long(s: &str, sub: &str) -> Option<usize> {
    s.find(sub)
}

/// `Str.replace(from, to)`: every non-overlapping match, left to right; an empty `from`
/// matches before each char and at the end, as Rust's. With no match the result is `s` itself,
/// one more reference (a `Str` is never changed in place while shared); a `from` of 1 to `SHORT`
/// bytes is found by `find_short` and the result built in one allocation (P12).
///
/// # Safety
/// The module's contract.
pub unsafe fn replace(s: *mut Header, from: *mut Header, to: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let (h, f, t) = unsafe { (str_of(s), str_of(from), str_of(to)) };
    if f.is_empty() {
        return new_str(&h.replace(f, t));
    }
    // SAFETY: the caller's guarantee.
    let Some(first) = (unsafe { search(s, from) }) else {
        // SAFETY: `s` is live; the caller owns the new reference.
        unsafe { obj::inc(s) };
        return s;
    };
    if f.len() > SHORT {
        return new_str(&h.replace(f, t));
    }
    let (h, f, t) = (h.as_bytes(), f.as_bytes(), t.as_bytes());
    let mut n = 1;
    let mut i = first + f.len();
    while let Some(k) = find_short(&h[i..], f) {
        n += 1;
        i += k + f.len();
    }
    let len = (h.len() - n * f.len())
        .checked_add(n.checked_mul(t.len()).expect("over 4 GiB"))
        .expect("over 4 GiB");
    let data = obj::bytes_room(len);
    // SAFETY: `data` has room for `len` bytes, which are the parts between matches and `n`
    // copies of `t`, written in order. Matches of UTF-8 `f` in UTF-8 `h` start and end at
    // character boundaries, so the result is UTF-8.
    unsafe {
        let (mut from, mut at, mut k) = (0, 0, first);
        loop {
            copy_bytes(&h[from..k], data.add(at));
            at += k - from;
            copy_bytes(t, data.add(at));
            at += t.len();
            from = k + f.len();
            match find_short(&h[from..], f) {
                Some(j) => k = from + j,
                None => break,
            }
        }
        copy_bytes(&h[from..], data.add(at));
        obj::adopt(desc::STR, data, len)
    }
}

/// `bytes[i]`; `OutOfBounds` unless `0 <= i < len`.
///
/// # Safety
/// The module's contract; `b` is a `Bytes`.
pub unsafe fn index(b: *mut Header, i: i64) -> Result<i64, Err> {
    // SAFETY: the caller's guarantee.
    let b = unsafe { obj::bytes(b) };
    usize::try_from(i)
        .ok()
        .and_then(|i| b.get(i))
        .map(|&x| i64::from(x))
        .ok_or(Err::OutOfBounds)
}

/// `bytes.push(n)`; `ByteRange` unless `0 <= n <= 255`. Returns the `Bytes` to store back: `b`
/// itself if it had room, else a larger copy (capacity doubled, so pushes cost O(1) amortized)
/// and `b` freed.
///
/// `b` must be unshared: the caller has called `obj::unique` on it (as for every mutation), so
/// this owns its reference. On `Err`, `b` is untouched and still owned.
///
/// # Safety
/// The module's contract; `b` is a `Bytes` with count 1.
pub unsafe fn push(t: &Table, b: *mut Header, n: i64) -> Result<*mut Header, Err> {
    let n = u8::try_from(n).map_err(|_| Err::ByteRange)?;
    // SAFETY: the caller's guarantee; `len` and `cap` are at 8 and 12, with `cap` bytes of room.
    unsafe {
        debug_assert!((*b).rc == 1);
        let len = *obj::field::<u32>(b, 8);
        let cap = *obj::field::<u32>(b, 12);
        let b = if len < cap {
            b
        } else {
            let cap = (cap as usize * 2).max(16).max(len as usize + 1);
            let q = obj::new_bytes_cap(desc::BYTES, obj::bytes(b), cap);
            obj::dec(t, b);
            q
        };
        *obj::field::<u8>(b, obj::BYTES_DATA + len as usize) = n;
        *obj::field::<u32>(b, 8) = len + 1;
        Ok(b)
    }
}

/// `Str.to_lowercase()`: Rust's Unicode mapping.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_lowercase(s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { ascii_case(s, b'A').unwrap_or_else(|| new_str(&str_of(s).to_lowercase())) }
}

/// `s.into_alphabet(chars)` (L48), a new `Str`.
///
/// # Safety
/// The module's contract.
pub unsafe fn into_alphabet(s: *mut Header, chars: *mut Header) -> Result<*mut Header, crate::conv::AlphabetErr> {
    // SAFETY: the caller's guarantee.
    let (s, chars) = unsafe { (str_of(s), str_of(chars)) };
    crate::conv::into_alphabet(s, chars).map(|r| new_str(&r))
}

/// `Str.to_uppercase()`: Rust's Unicode mapping.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_uppercase(s: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { ascii_case(s, b'a').unwrap_or_else(|| new_str(&str_of(s).to_uppercase())) }
}

const HIGH: u64 = 0x8080_8080_8080_8080;
const ONES: u64 = 0x0101_0101_0101_0101;

/// The case mapping of `s` if it is all ASCII, where Rust's Unicode mapping is the ASCII one:
/// the 26 letters from `from` (`b'A'` or `b'a'`) have their 0x20 bit flipped. With no such
/// letter the result is `s` itself, one more reference, as `replace` with no match; else one
/// allocation, filled a word at a time (P14). `None` if a byte is not ASCII.
///
/// # Safety
/// The module's contract.
unsafe fn ascii_case(s: *mut Header, from: u8) -> Option<*mut Header> {
    // The high bit of each byte of ASCII `w` that is one of the letters: adding `0x80 - from`
    // sets it from `from` on, adding `0x80 - from - 26` from just past the last letter. No byte
    // carries into the next (the largest sum is 0x7f + 0x3f).
    let from = u64::from(from);
    let letters = |w: u64| w.wrapping_add((0x80 - from) * ONES) & !w.wrapping_add((0x80 - from - 26) * ONES) & HIGH;
    // SAFETY: the caller's guarantee.
    let h = unsafe { obj::bytes(s) };
    let (whole, rest) = h.split_at(h.len() / 8 * 8);
    let last = tail_word(rest);
    let (mut all, mut any) = (last, letters(last));
    for i in (0..whole.len()).step_by(8) {
        let w = word(whole, i);
        all |= w;
        any |= letters(w);
    }
    if all & HIGH != 0 {
        return None;
    }
    if any == 0 {
        // SAFETY: `s` is live; the caller owns the new reference.
        unsafe { obj::inc(s) };
        return Some(s);
    }
    let data = obj::bytes_room(h.len());
    // SAFETY: `data` has room for `h.len()` bytes, written in order: each word of `whole`, then
    // `rest.len()` bytes of `last`. ASCII mapped to ASCII is UTF-8.
    unsafe {
        for i in (0..whole.len()).step_by(8) {
            let w = word(whole, i);
            data.add(i)
                .cast::<[u8; 8]>()
                .write_unaligned((w ^ (letters(w) >> 2)).to_le_bytes());
        }
        copy_bytes(
            &(last ^ (letters(last) >> 2)).to_le_bytes()[..rest.len()],
            data.add(whole.len()),
        );
        Some(obj::adopt(desc::STR, data, h.len()))
    }
}

/// `sha256()` of a `Str` or `Bytes`: a new `Bytes` of 32.
///
/// # Safety
/// The module's contract.
pub unsafe fn sha256(p: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    new_bytes(&crate::digest::sha256(unsafe { obj::bytes(p) }))
}

/// `Sha256::new()` (L55, C31a): the state as `digest::Sha256::to_bytes` gives it, the one field
/// of a `Sha256` value, so a `Sha256` is one object freed as any `Bytes`.
pub fn sha256_new() -> *mut Header {
    new_bytes(&crate::digest::Sha256::new().to_bytes())
}

/// The state `h` holds.
///
/// # Safety
/// `h` is a `Bytes` that `sha256_new` or `sha256_update` gave.
unsafe fn sha256_state(h: *mut Header) -> crate::digest::Sha256 {
    // SAFETY: the caller's guarantee.
    match crate::digest::Sha256::from_bytes(unsafe { obj::bytes(h) }) {
        Some(s) => s,
        None => panic!("not a Sha256 state"),
    }
}

/// `h.update(data)`: a new state, `h` unchanged.
///
/// # Safety
/// The module's contract; `h` as `sha256_state`.
pub unsafe fn sha256_update(h: *mut Header, data: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let mut s = unsafe { sha256_state(h) };
    s.update(unsafe { obj::bytes(data) });
    new_bytes(&s.to_bytes())
}

/// `h.finish()`: a new `Bytes` of 32.
///
/// # Safety
/// The module's contract; `h` as `sha256_state`.
pub unsafe fn sha256_finish(h: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    new_bytes(&unsafe { sha256_state(h) }.finish())
}

/// `Bytes.to_hex()`: lowercase, two digits a byte.
///
/// # Safety
/// The module's contract.
pub unsafe fn to_hex(p: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    new_str(&crate::digest::to_hex(unsafe { obj::bytes(p) }))
}

/// `Str.from_hex()`'s payload, a new `Bytes` (digest.rs), without the `Option` object.
///
/// # Safety
/// The module's contract.
pub unsafe fn from_hex_opt(s: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    crate::digest::from_hex(unsafe { obj::bytes(s) }).map(|b| to_slot(new_bytes(&b)))
}

/// `ct_eq` of two `Str`s or two `Bytes` (digest.rs).
///
/// # Safety
/// The module's contract.
pub unsafe fn ct_eq(a: *mut Header, b: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { crate::digest::ct_eq(obj::bytes(a), obj::bytes(b)) }
}

/// `bytes.extend(more)`. Returns the `Bytes` to store back, as `push`: `b` itself if it had
/// room, else a larger copy (at least doubled) and `b` freed. `more` is borrowed and is not `b`.
///
/// # Safety
/// The module's contract; `b` is a `Bytes` with count 1, `more` another `Bytes`.
pub unsafe fn extend(t: &Table, b: *mut Header, more: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee; `len` and `cap` are at 8 and 12, with `cap` bytes of room.
    unsafe {
        debug_assert!((*b).rc == 1 && b != more);
        let add = obj::bytes(more);
        let len = *obj::field::<u32>(b, 8) as usize;
        let cap = *obj::field::<u32>(b, 12) as usize;
        let needed = len.checked_add(add.len()).expect("over 4 GiB");
        let len32 = u32::try_from(needed).expect("over 4 GiB");
        let b = if needed <= cap {
            b
        } else {
            let q = obj::new_bytes_cap(desc::BYTES, obj::bytes(b), grown(needed, cap));
            obj::dec(t, b);
            q
        };
        core::ptr::copy_nonoverlapping(add.as_ptr(), obj::field(b, obj::BYTES_DATA + len), add.len());
        *obj::field::<u32>(b, 8) = len32;
        b
    }
}
