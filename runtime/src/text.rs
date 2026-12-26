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
use core::mem::MaybeUninit;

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
pub(crate) fn tail_word(s: &[u8]) -> u64 {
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
    unsafe { case_map(s, b'A') }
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
    unsafe { case_map(s, b'a') }
}

/// `Str.is_alphanumeric()` (L61): lang's `conv::is_alphanumeric`, shared with the interpreter.
///
/// # Safety
/// The module's contract.
pub unsafe fn is_alphanumeric(s: *mut Header) -> bool {
    // SAFETY: the caller's guarantee.
    crate::conv::is_alphanumeric(unsafe { str_of(s) })
}

const HIGH: u64 = 0x8080_8080_8080_8080;
const ONES: u64 = 0x0101_0101_0101_0101;

/// The high bit of each byte of ASCII `w` that is one of the 26 letters from `from` (`b'A'` or
/// `b'a'`): adding `0x80 - from` sets it from `from` on, adding `0x80 - from - 26` from just past
/// the last letter. No byte carries into the next (the largest sum is 0x7f + 0x3f). Shifted right
/// by 2 it is the 0x20 bit that maps each letter to the other case.
fn letters(w: u64, from: u8) -> u64 {
    let from = u64::from(from);
    w.wrapping_add((0x80 - from) * ONES) & !w.wrapping_add((0x80 - from - 26) * ONES) & HIGH
}

/// Below this many bytes a string takes `ascii_case`, or else Rust's `str` mapping, whose fixed
/// costs are lower than `case_map`'s (P27: `"Hello"` 186 fuel against 367, `"Ärger"` 914 against
/// 1,175; even near 30 bytes; open_questions 1147).
const CASE_SHORT: usize = 32;

/// The case mapping of `s` if it is all ASCII, as `case_map` gives it: the letters from `from`
/// have their 0x20 bit flipped; with no such letter the result is `s` itself, one more
/// reference; else one allocation, filled a word at a time (P14). `None` if a byte is not ASCII.
///
/// # Safety
/// The module's contract.
unsafe fn ascii_case(s: *mut Header, from: u8) -> Option<*mut Header> {
    // SAFETY: the caller's guarantee.
    let h = unsafe { obj::bytes(s) };
    let (whole, rest) = h.split_at(h.len() / 8 * 8);
    let last = tail_word(rest);
    let (mut all, mut any) = (last, letters(last, from));
    for i in (0..whole.len()).step_by(8) {
        let w = word(whole, i);
        all |= w;
        any |= letters(w, from);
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
                .write_unaligned((w ^ (letters(w, from) >> 2)).to_le_bytes());
        }
        copy_bytes(
            &(last ^ (letters(last, from) >> 2)).to_le_bytes()[..rest.len()],
            data.add(whole.len()),
        );
        Some(obj::adopt(desc::STR, data, h.len()))
    }
}

/// `to_lowercase` (`from == b'A'`) or `to_uppercase` (`b'a'`) of `s`, Rust's Unicode mapping
/// (P14, P27). A string under `CASE_SHORT` bytes takes `ascii_case` or Rust's `str` mapping.
/// Otherwise ASCII goes a word at a time (the letters from `from` get their 0x20 bit flipped),
/// and a character the `SAME*` tables do not show unchanged goes through Rust's `char` mapping,
/// which is how `str::to_lowercase` and `str::to_uppercase` map each character. The unchanged
/// prefix is scanned without writing; with nothing changed the result is `s` itself, one more
/// reference, as `replace` with no match. The one exception is lowercase `Σ`, whose mapping
/// depends on its neighbours (final sigma): a string holding one is lowercased by
/// `str::to_lowercase` whole (open_questions 1146).
///
/// # Safety
/// The module's contract.
unsafe fn case_map(s: *mut Header, from: u8) -> *mut Header {
    // SAFETY: the caller's guarantee.
    let t = unsafe { str_of(s) };
    let h = t.as_bytes();
    if h.len() < CASE_SHORT {
        // SAFETY: the caller's guarantee.
        return unsafe { ascii_case(s, from) }.unwrap_or_else(|| {
            new_str(&if from == b'A' {
                t.to_lowercase()
            } else {
                t.to_uppercase()
            })
        });
    }
    let mut m = [0; 12];
    let mut i = 0;
    'scan: loop {
        i += unchanged_words(&h[i..], from);
        if i == h.len() {
            // SAFETY: `s` is live; the caller owns the new reference.
            unsafe { obj::inc(s) };
            return s;
        }
        // The word at `i` holds a letter from `from` or a non-ASCII byte.
        if word_or_tail(&h[i..]) & HIGH == 0 {
            break;
        }
        while h[i] < 0x80 {
            if letters(u64::from(h[i]), from) != 0 {
                break 'scan;
            }
            i += 1;
        }
        while i < h.len() && h[i] >= 0x80 {
            let n = utf8_len(h[i]);
            if !same(h[i], h[i + 1], from) {
                let c = decode_at(t, i, n);
                if from == b'A' && c == 'Σ' {
                    return new_str(&t.to_lowercase());
                }
                if map_char(c, n, from, &mut m) != Ok(c) {
                    break 'scan;
                }
            }
            i += n;
        }
    }
    // From the first change on, every piece is written: `o` bytes of `p`, with room for `cap`,
    // and `cap - o >= h.len() - i` (the rest copied as it is fits). The room is rounded up to
    // whole words so a last word of ASCII is one store.
    // Recent mappings of non-ASCII characters, by code point modulo 64 (a Cyrillic or Greek
    // alphabet nearly fits): `c` in the high half, its mapping in the low. Slot `j` is written
    // once bit `j` of `filled` is set; not zeroed, since fuel counts `memory.fill` by the byte
    // (open_questions 1148).
    let mut cache = [MaybeUninit::<u64>::uninit(); 64];
    let mut filled = 0u64;
    let mut sigma_checked = false;
    let mut cap = h.len().next_multiple_of(8);
    let mut p = obj::new_bytes_cap(desc::STR, &h[..i], cap);
    let mut o = i;
    while i < h.len() {
        // SAFETY: `p` is ours alone with room for `cap` bytes after BYTES_DATA; each write below
        // is within it by the invariant (checked before a mapping longer than its source), or
        // checked against `cap` (the last word).
        unsafe {
            let d = obj::field::<u8>(p, obj::BYTES_DATA);
            let mut k = 0;
            for w in h[i..].as_chunks::<8>().0 {
                let w = u64::from_le_bytes(*w);
                if w & HIGH != 0 {
                    break;
                }
                d.add(o + k)
                    .cast::<[u8; 8]>()
                    .write_unaligned((w ^ (letters(w, from) >> 2)).to_le_bytes());
                k += 8;
            }
            i += k;
            o += k;
            let rest = &h[i..];
            if rest.len() < 8 {
                let w = tail_word(rest);
                if w & HIGH == 0 {
                    let w = (w ^ (letters(w, from) >> 2)).to_le_bytes();
                    if cap - o >= 8 {
                        d.add(o).cast::<[u8; 8]>().write_unaligned(w);
                    } else {
                        copy_bytes(&w[..rest.len()], d.add(o));
                    }
                    o += rest.len();
                    break;
                }
            }
            // The word at `i` holds a non-ASCII byte: the ASCII bytes before it, then each
            // character up to the next ASCII byte.
            while h[i] < 0x80 {
                *d.add(o) = h[i] ^ (letters(u64::from(h[i]), from) >> 2) as u8;
                i += 1;
                o += 1;
            }
            // The scan saw no `Σ` before the first change: once the rest has none either,
            // no character here needs its neighbours.
            if from == b'A' && !sigma_checked {
                sigma_checked = true;
                if has_sigma(&h[i..]) {
                    obj::field::<u32>(p, 8).write(o as u32);
                    obj::dec_bytes(p);
                    return new_str(&t.to_lowercase());
                }
            }
            while i < h.len() && h[i] >= 0x80 {
                let b = h[i];
                let n = utf8_len(b);
                let mut src = &h[i..i + n];
                if !same(b, h[i + 1], from) {
                    let c = decode_at(t, i, n);
                    let j = c as usize % 64;
                    // Read only when bit `j` of `filled` says slot `j` was written.
                    let e = (filled >> j & 1 != 0).then(|| cache[j].assume_init());
                    let x = match e {
                        Some(e) if e >> 32 == u64::from(u32::from(c)) => char::from_u32(e as u32).expect("a character"),
                        _ => match map_char(c, n, from, &mut m) {
                            Ok(x) => {
                                cache[j].write(u64::from(u32::from(c)) << 32 | u64::from(u32::from(x)));
                                filled |= 1 << j;
                                x
                            }
                            Err(k) => {
                                src = &m[..k];
                                c
                            }
                        },
                    };
                    if x != c {
                        src = x.encode_utf8(&mut m).as_bytes();
                    }
                }
                let need = o + src.len() + (h.len() - i - n);
                if need > cap {
                    cap = need.max(cap + cap / 2);
                    obj::field::<u32>(p, 8).write(o as u32);
                    p = obj::regrow(p, cap);
                }
                copy_bytes(src, obj::field::<u8>(p, obj::BYTES_DATA).add(o));
                i += n;
                o += src.len();
            }
        }
    }
    // SAFETY: `p` is ours with `o` bytes written, valid UTF-8: unchanged bytes come in whole
    // characters and each change is a whole character's (or ASCII byte's) mapping.
    unsafe { obj::field::<u32>(p, 8).write(o as u32) };
    p
}

/// Whether `h`, which starts at a character, holds `Σ` (0xce 0xa3): a word at a time, each word
/// with a 0xa3 byte checked exactly (`str::contains` costs about 12 fuel a byte, this about 2).
fn has_sigma(h: &[u8]) -> bool {
    let at = |a: usize, b: usize| (a.max(1)..b).any(|k| h[k] == 0xa3 && h[k - 1] == 0xce);
    let a3 = |w: u64| {
        let x = w ^ (0xa3 * ONES);
        x.wrapping_sub(ONES) & !x & HIGH != 0
    };
    let mut i = 0;
    for w in h.as_chunks::<8>().0 {
        if a3(u64::from_le_bytes(*w)) && at(i, i + 8) {
            return true;
        }
        i += 8;
    }
    // Zero padding is not 0xa3.
    a3(tail_word(&h[i..])) && at(i, h.len())
}

/// The 8 bytes at the start of `h`, or all of them (zero-padded) if fewer.
fn word_or_tail(h: &[u8]) -> u64 {
    match h.first_chunk::<8>() {
        Some(w) => u64::from_le_bytes(*w),
        None => tail_word(h),
    }
}

/// The length of `h`'s leading run of ASCII words with no letter from `from`: 8-byte words, and
/// the last few bytes as one word when every word before them is in the run.
fn unchanged_words(h: &[u8], from: u8) -> usize {
    let mut n = 0;
    for w in h.as_chunks::<8>().0 {
        let w = u64::from_le_bytes(*w);
        if (w & HIGH) | letters(w, from) != 0 {
            return n;
        }
        n += 8;
    }
    let w = tail_word(&h[n..]);
    if (w & HIGH) | letters(w, from) == 0 {
        n = h.len();
    }
    n
}

/// The length of the UTF-8 sequence that lead byte `b` starts.
fn utf8_len(b: u8) -> usize {
    if b < 0xe0 {
        2
    } else if b < 0xf0 {
        3
    } else {
        4
    }
}

/// The character of `n` bytes at `i` in `t`, a character boundary.
fn decode_at(t: &str, i: usize, n: usize) -> char {
    let h = t.as_bytes();
    if n == 2 {
        // SAFETY: a valid 2-byte sequence encodes a character.
        unsafe { char::from_u32_unchecked(u32::from(h[i] & 0x1f) << 6 | u32::from(h[i + 1] & 0x3f)) }
    } else {
        t[i..].chars().next().expect("a character")
    }
}

/// `c` (`n` bytes) lowercased (`from == b'A'`) or uppercased: `Ok` with the character when the
/// mapping is one (`c` itself if unchanged), else `Err` with its length as UTF-8 in `buf`. A
/// character already lowercase (uppercase) maps to itself (`case_mapping_keeps_cased`); `SAME2`
/// has already answered for 2 bytes.
fn map_char(c: char, n: usize, from: u8, buf: &mut [u8; 12]) -> Result<char, usize> {
    if from == b'A' {
        if n > 2 && c.is_lowercase() {
            return Ok(c);
        }
        one_or_more(c.to_lowercase(), buf)
    } else {
        if n > 2 && c.is_uppercase() {
            return Ok(c);
        }
        one_or_more(c.to_uppercase(), buf)
    }
}

/// The one character of `m`, or all of them as UTF-8 in `buf` and their length.
fn one_or_more(mut m: impl ExactSizeIterator<Item = char>, buf: &mut [u8; 12]) -> Result<char, usize> {
    if m.len() == 1 {
        return Ok(m.next().expect("one character"));
    }
    let mut k = 0;
    for x in m {
        k += x.encode_utf8(&mut buf[k..]).len();
    }
    Err(k)
}

/// Characters each mapping leaves unchanged, by UTF-8 bytes. 2 bytes: one bit a character, by
/// lead byte, for lowercase (`SAME2[0]`) and uppercase (`SAME2[1]`). 3 bytes: blocks of 64 that
/// both leave unchanged, by lead and second byte; 4 bytes from `0xf0`: blocks of 4096. Bits for
/// byte pairs no valid UTF-8 has are set or not, never read. `case_tables_as_std`
/// (text_tests.rs) recomputes them from Rust's tables.
pub(crate) const SAME2: [[u64; 32]; 2] = [
    [
        0,
        0,
        u64::MAX,
        0xffff_ffff_8080_0000,
        0x55aa_aaaa_aaaa_aaaa,
        0xd4aa_aaaa_aaaa_ab55,
        0xee51_2d2a_4e24_3129,
        0xaa29_aaaa_b555_524f,
        0x93fa_aaaa_aaaa_aaaa,
        0xffff_ffff_ffff_aa85,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        0x7fba_ffff_ffff_ffff,
        0xffff_f004_0001_28bf,
        0x196f_aaaa_aaff_7fff,
        0xffff_0000_0000_0000,
        0xaaaa_aaaa_ffff_ffff,
        0xaaaa_aaaa_aaaa_abfe,
        0xaaaa_aaaa_aaaa_d554,
        0x0001_aaaa_aaaa_aaaa,
        0xffff_ffff_ff80_0000,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
    ],
    [
        0,
        0,
        0xffdf_ffff_ffff_ffff,
        0x0080_0000_7fff_ffff,
        0xab55_5555_5555_5555,
        0x2b55_5555_5555_54aa,
        0x5dae_ded5_b1db_eed6,
        0x55d2_5555_4aaa_a49f,
        0x6ff5_5557_5555_5555,
        0xcf59_6084_e520_557a,
        0xffff_ffff_9ffb_e072,
        u64::MAX,
        u64::MAX,
        0xc775_ffff_ffff_ffdf,
        0x0000_0fff_fffe_ffff,
        0xf6d0_5555_551c_8000,
        0x0000_ffff_ffff_ffff,
        0x5555_5555_0000_0000,
        0x5555_5555_5555_57fd,
        0x5555_5555_5555_2aab,
        0xffff_5555_5555_5555,
        0x0000_0001_ffff_ffff,
        0xffff_ffff_ffff_ff00,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        u64::MAX,
    ],
];
pub(crate) const SAME3: [u64; 16] = [
    0xffff_ffff_ff80_1801,
    0x009b_ffff_ffff_3ff3,
    0xffe0_ffff_fff3_ff8f,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    0xffff_9fff_09ff_ffff,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    u64::MAX,
    0xcfff_efff_ffff_ffff,
];
pub(crate) const SAME4: u64 = 0xffff_ffff_9fbc_7bf8;

/// Whether lowercasing (`from == b'A'`) or uppercasing leaves the character with lead byte `b`
/// and next byte `b1` unchanged, by the tables; false when they do not say.
fn same(b: u8, b1: u8, from: u8) -> bool {
    match b {
        0xc2..=0xdf => SAME2[usize::from(from == b'a')][usize::from(b & 31)] >> (b1 & 63) & 1 != 0,
        0xe0..=0xef => SAME3[usize::from(b & 15)] >> (b1 & 63) & 1 != 0,
        0xf0 => SAME4 >> (b1 & 63) & 1 != 0,
        _ => false,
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

/// `bytes.extend_back(dist, n)` (L65), checked by the caller (`conv::extend_back_len`): `n`
/// bytes appended, byte `len + i` a copy of byte `len - dist + i`. Returns the `Bytes` to store
/// back, as `push`. A copy longer than `dist` repeats: the bytes are copied in chunks from
/// `len - dist`, each as long as what lies between that and the end so far (`dist`, then
/// doubling), so a chunk never overlaps itself or reads a byte not yet written.
///
/// # Safety
/// The module's contract; `b` is a `Bytes` with count 1.
pub unsafe fn extend_back(t: &Table, b: *mut Header, dist: usize, n: usize) -> *mut Header {
    // SAFETY: the caller's guarantee; `len` and `cap` are at 8 and 12, with `cap` bytes of room.
    // Every chunk reads `[from, from + k)` and writes `[at, at + k)` with `from + k <= at` and
    // `at + k <= needed <= cap`.
    unsafe {
        debug_assert!((*b).rc == 1);
        let len = *obj::field::<u32>(b, 8) as usize;
        let cap = *obj::field::<u32>(b, 12) as usize;
        assert!(1 <= dist && dist <= len);
        let needed = len.checked_add(n).expect("over 4 GiB");
        let len32 = u32::try_from(needed).expect("over 4 GiB");
        let b = if needed <= cap {
            b
        } else {
            let q = obj::new_bytes_cap(desc::BYTES, obj::bytes(b), grown(needed, cap));
            obj::dec(t, b);
            q
        };
        let data = obj::field::<u8>(b, obj::BYTES_DATA);
        let from = len - dist;
        let mut at = len;
        while at < needed {
            // `at - from` is a multiple of `dist`, so the chunk continues the pattern.
            let k = (at - from).min(needed - at);
            core::ptr::copy_nonoverlapping(data.add(from), data.add(at), k);
            at += k;
        }
        *obj::field::<u32>(b, 8) = len32;
        b
    }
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
