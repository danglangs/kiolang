//! Built-in JSON compiled (C12): `Str.parse_json`, `Json.to_json` and the `Json` accessors over
//! kio objects. The twin of lang/src/json.rs, with the same grammar, numbers, escapes, error
//! messages and encoding; the differential and JSON fuzz tests hold them together.
//!
//! A `Json` is an enum object of the program's `Json` descriptor, its variants in declaration
//! order (`NULL`..`OBJ`). An `Obj`'s `Map<Str, Json>` is a `HashMap` object (`Desc::HashMap`),
//! so its keys keep insertion order (L45). `parse` finds that descriptor, and those of
//! `List<Json>` and `Map<Str, Json>`, through the result descriptor codegen passes, so a program
//! that parses has all three in its table.
//!
//! Parsing recurses once per container, at most `MAX_DEPTH` deep, so its stack is bounded.
//! Encoding loops with its own stack, since a value the program built may nest deeper.
//!
//! Ownership as coll.rs's: arguments are borrowed, results are new. A parse that fails frees
//! what it built. Every `unsafe fn` has the contract of `obj`, its `j` is a `Json`, and its
//! descriptor arguments are what it says.

use crate::desc::{self, Desc, Table};
use crate::obj::{self, from_slot, to_slot, HashMap, Header, Key, StrKey};
use alloc::vec::Vec;
use core::fmt::Write;

/// Containers may nest this deep; one more is an error.
pub const MAX_DEPTH: usize = 128;

pub const NULL: u32 = 0;
pub const BOOL: u32 = 1;
pub const NUM: u32 = 2;
pub const FLOAT: u32 = 3;
pub const STR: u32 = 4;
pub const ARR: u32 = 5;
pub const OBJ: u32 = 6;

/// A message and the byte offset it names.
type Error = (&'static str, usize);

/// The descriptors `Json` (payload slot 0 of variant 0 of enum `result`), `List<Json>` and
/// `Map<Str, Json>` (the payloads of its `Arr` and `Obj`). Panics unless `Json` has the slots
/// `make` writes: none for `Null`, one for each other variant.
fn json_descs(t: &Table, result: u32) -> (u32, u32, u32) {
    let variants = |d| match t.desc(d) {
        Desc::Enum { variants, .. } => &t.variants[variants.start as usize..][..variants.len as usize],
        d => panic!("{d:?} is not an enum"),
    };
    let json = t.slots[variants(result)[0].slots.start as usize];
    let vs = variants(json);
    assert!(vs.len() == 7 && vs[0].slots.len == 0 && vs[1..].iter().all(|v| v.slots.len == 1));
    (
        json,
        t.slots[vs[5].slots.start as usize],
        t.slots[vs[6].slots.start as usize],
    )
}

/// `s.parse_json()` as a `Result<Json, Str>` of descriptor `result`.
///
/// # Safety
/// The module's contract; `s` is a `Str`.
pub unsafe fn parse(t: &Table, result: u32, s: *mut Header) -> *mut Header {
    let (json, list, map) = json_descs(t, result);
    let mut p = Parser {
        t,
        // SAFETY: the caller's guarantee; `s` outlives the parse.
        b: unsafe { obj::bytes(s) },
        json,
        list,
        map,
        scratch: Vec::new(),
        keys: Vec::new(),
        made: 0,
    };
    let (v, slot) = match p.document() {
        Ok(j) => (0, j),
        Err((msg, at)) => {
            let mut e = alloc::string::String::new();
            let _ = write!(e, "{msg} at byte {at}");
            (1, to_slot(obj::new_bytes(desc::STR, e.as_bytes())))
        }
    };
    // Each variant of a `Result` has one slot; the result owns `slot`.
    obj::variant1(t, result, v, slot)
}

struct Parser<'a, 't> {
    t: &'a Table<'t>,
    b: &'a [u8],
    json: u32,
    list: u32,
    map: u32,
    /// A string with escapes, decoded.
    scratch: Vec<u8>,
    /// Keys made so far, by `key_slot` (64 slots, from the 17th key on, so a small document
    /// pays nothing): an object key equal to one here shares its `Str` (P19), so the field
    /// names of a list of records are one object each.
    keys: Vec<Option<StrKey>>,
    /// Keys made before `keys` has its slots.
    made: u32,
}

/// Owned `Json` slots, released if a parse fails before they are put in a list.
struct Items<'a, 't> {
    t: &'a Table<'t>,
    v: Vec<u64>,
}

impl Drop for Items<'_, '_> {
    fn drop(&mut self) {
        for &x in &self.v {
            // SAFETY: each is an owned `Json`.
            unsafe { obj::dec(self.t, from_slot(x)) };
        }
    }
}

/// Owned fields, released if a parse fails before they are put in a map.
struct Fields<'a, 't> {
    t: &'a Table<'t>,
    m: HashMap,
}

impl Drop for Fields<'_, '_> {
    fn drop(&mut self) {
        for &x in self.m.values() {
            // SAFETY: each is an owned `Json`.
            unsafe { obj::dec(self.t, from_slot(x)) };
        }
    }
}

/// `Parser::keys`'s slot for key bytes `b`: from the length and the first and last bytes.
#[inline(always)]
fn key_slot(b: &[u8]) -> usize {
    match (b.first(), b.last()) {
        (Some(&f), Some(&l)) => {
            let x = (b.len() as u32) << 16 | u32::from(f) << 8 | u32::from(l);
            (x.wrapping_mul(0x9E37_79B1) >> 26) as usize
        }
        _ => 0,
    }
}

impl<'a, 't> Parser<'a, 't> {
    fn document(&mut self) -> Result<u64, Error> {
        let (v, i) = self.value(self.ws(0), 0)?;
        let end = self.ws(i);
        if end != self.b.len() {
            // SAFETY: `v` is the owned `Json` just built.
            unsafe { obj::dec(self.t, from_slot(v)) };
            return Err(("expected end of input", end));
        }
        Ok(v)
    }

    #[inline(always)]
    fn byte(&self, i: usize) -> Option<u8> {
        self.b.get(i).copied()
    }

    /// The offset of the first byte from `i` on that is not whitespace; runs of spaces after a
    /// newline (indentation) are skipped 8 at a time.
    #[inline(always)]
    fn ws(&self, mut i: usize) -> usize {
        while let Some(&c) = self.b.get(i) {
            if c > b' ' {
                break;
            }
            match c {
                b' ' | b'\t' | b'\r' => i += 1,
                b'\n' => i = spaces(self.b, i + 1),
                _ => break,
            }
        }
        i
    }

    fn digit(&self, i: usize) -> bool {
        self.byte(i).is_some_and(|c| c.is_ascii_digit())
    }

    /// A new `Json` of variant `v` (not `Null`), owning `x`.
    #[inline(always)]
    fn make(&self, v: u32, x: u64) -> u64 {
        // SAFETY: `json_descs` checked that variant `v` has one slot, written here before the
        // object is shared.
        unsafe {
            let p = obj::alloc_unfilled(self.json, Some(v), 1);
            obj::field::<u64>(p, obj::ENUM_SLOTS).write(x);
            to_slot(p)
        }
    }

    /// The value at `i`, inside `depth` containers, and the offset after it.
    fn value(&mut self, i: usize, depth: usize) -> Result<(u64, usize), Error> {
        match self.byte(i) {
            Some(b'"') => {
                let (a, e, j) = self.string(i)?;
                let s = obj::new_bytes(desc::STR, self.text(a, e));
                Ok((self.make(STR, to_slot(s)), j))
            }
            Some(b'0'..=b'9' | b'-') => self.number(i),
            Some(b'{') => self.object(i, depth + 1),
            Some(b'[') => self.array(i, depth + 1),
            Some(b't') if self.b[i..].starts_with(b"true") => Ok((self.make(BOOL, 1), i + 4)),
            Some(b'f') if self.b[i..].starts_with(b"false") => Ok((self.make(BOOL, 0), i + 5)),
            // SAFETY: `json_descs` checked that `Null` has no slots.
            Some(b'n') if self.b[i..].starts_with(b"null") => {
                Ok((to_slot(unsafe { obj::alloc_unfilled(self.json, Some(NULL), 0) }), i + 4))
            }
            Some(b't') => Err(("expected 'true'", i)),
            Some(b'f') => Err(("expected 'false'", i)),
            Some(b'n') => Err(("expected 'null'", i)),
            _ => Err(("expected a value", i)),
        }
    }

    /// The offset after one or more digits at `i`.
    fn digits(&self, i: usize) -> Result<usize, Error> {
        if !self.digit(i) {
            return Err(("expected a digit", i));
        }
        let mut j = i;
        while self.digit(j) {
            j += 1;
        }
        Ok(j)
    }

    /// A number: `Num` without fraction or exponent if it fits `Int`, else `Float`.
    #[inline(always)]
    fn number(&self, i: usize) -> Result<(u64, usize), Error> {
        let neg = self.byte(i) == Some(b'-');
        let start = i + usize::from(neg);
        // The magnitude: 19 digits always fit a `u64`, and more never fit an `Int`. A leading
        // 0 ends the integer part.
        let mut m = 0u64;
        let mut j = start;
        match self.byte(j) {
            Some(b'0') => j += 1,
            Some(b'1'..=b'9') => {
                while let Some(c @ b'0'..=b'9') = self.byte(j) {
                    m = m.wrapping_mul(10).wrapping_add(u64::from(c - b'0'));
                    j += 1;
                }
            }
            _ => return Err(("expected a digit", j)),
        }
        if let Some(b'.' | b'e' | b'E') = self.byte(j) {
            return self.real(i, j);
        }
        let n = match neg {
            _ if j - start > 19 => None,
            false if m <= i64::MAX as u64 => Some(m as i64),
            true if m <= 1 << 63 => Some((m as i64).wrapping_neg()),
            _ => None,
        };
        match n {
            Some(n) => Ok((self.make(NUM, n as u64), j)),
            None => self.real(i, j),
        }
    }

    /// The `Float` whose text starts at `i`, its integer part ending at `j`.
    #[inline(never)]
    fn real(&self, i: usize, mut j: usize) -> Result<(u64, usize), Error> {
        if self.byte(j) == Some(b'.') {
            j = self.digits(j + 1)?;
        }
        if let Some(b'e' | b'E') = self.byte(j) {
            j += 1;
            if let Some(b'+' | b'-') = self.byte(j) {
                j += 1;
            }
            j = self.digits(j)?;
        }
        // SAFETY: the number's bytes are ASCII.
        let text = unsafe { core::str::from_utf8_unchecked(&self.b[i..j]) };
        let x: f64 = text.parse().expect("JSON number grammar");
        if !x.is_finite() {
            return Err(("number out of range", i));
        }
        Ok((self.make(FLOAT, x.to_bits()), j))
    }

    /// A parsed string's bytes: `b[a..e]` if it had no escapes (`a < e` or empty), else
    /// `scratch` (`a` past the input's end).
    #[inline(always)]
    fn text(&self, a: usize, e: usize) -> &[u8] {
        match self.b.get(a..e) {
            Some(s) => s,
            None => &self.scratch,
        }
    }

    /// The key of bytes `b` (`text`'s): the `keys` entry of its slot if it has these bytes, else
    /// a new one, which takes the slot.
    #[inline(always)]
    fn key(&mut self, a: usize, e: usize) -> StrKey {
        if self.keys.is_empty() && self.made < 16 {
            self.made += 1;
            return StrKey::from(self.text(a, e));
        }
        self.shared_key(a, e)
    }

    #[inline(never)]
    fn shared_key(&mut self, a: usize, e: usize) -> StrKey {
        if self.keys.is_empty() {
            self.keys.resize_with(64, || None);
        }
        let b = self.text(a, e);
        let slot = key_slot(b);
        if let Some(s) = &self.keys[slot] {
            if crate::text::bytes_eq(s, b) {
                return s.clone();
            }
        }
        let s = StrKey::from(b);
        self.keys[slot] = Some(s.clone());
        s
    }

    /// The string whose opening quote is at `i`: where its bytes are (`text`'s `a` and `e`),
    /// and the offset after its closing quote.
    #[inline(always)]
    fn string(&mut self, i: usize) -> Result<(usize, usize, usize), Error> {
        let j = plain(self.b, i + 1);
        if self.byte(j) == Some(b'"') {
            return Ok((i + 1, j, j + 1));
        }
        self.escaped(i, j)
    }

    /// `string` from `j`, the first byte after `i` that ends a plain run, on.
    #[inline(never)]
    fn escaped(&mut self, i: usize, mut j: usize) -> Result<(usize, usize, usize), Error> {
        self.scratch.clear();
        self.scratch.extend_from_slice(&self.b[i + 1..j]);
        loop {
            match self.byte(j) {
                None => return Err(("unterminated string starting", i)),
                Some(b'"') => return Ok((usize::MAX, usize::MAX, j + 1)),
                Some(b'\\') => {}
                Some(_) => return Err(("unescaped control character", j)),
            }
            if self.byte(j + 1) == Some(b'u') {
                let mut cp = self.hex4(j + 2)?;
                j += 6;
                if (0xd800..0xdc00).contains(&cp) {
                    if self.byte(j) != Some(b'\\') || self.byte(j + 1) != Some(b'u') {
                        return Err(("lone surrogate", j - 6));
                    }
                    let lo = self.hex4(j + 2)?;
                    if !(0xdc00..0xe000).contains(&lo) {
                        return Err(("lone surrogate", j - 6));
                    }
                    cp = 0x10000 + (cp - 0xd800) * 0x400 + (lo - 0xdc00);
                    j += 6;
                } else if (0xdc00..0xe000).contains(&cp) {
                    return Err(("lone surrogate", j - 6));
                }
                let c = char::from_u32(cp).expect("not a surrogate");
                self.scratch.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                let c = match self.byte(j + 1) {
                    Some(b'"') => b'"',
                    Some(b'\\') => b'\\',
                    Some(b'/') => b'/',
                    Some(b'b') => 8,
                    Some(b'f') => 12,
                    Some(b'n') => b'\n',
                    Some(b'r') => b'\r',
                    Some(b't') => b'\t',
                    _ => return Err(("invalid escape", j)),
                };
                self.scratch.push(c);
                j += 2;
            }
            let run = j;
            j = plain(self.b, j);
            self.scratch.extend_from_slice(&self.b[run..j]);
        }
    }

    /// The four hex digits at `i`, as a number.
    fn hex4(&self, i: usize) -> Result<u32, Error> {
        let mut n = 0;
        for k in 0..4 {
            match self.byte(i + k).and_then(|c| (c as char).to_digit(16)) {
                Some(d) => n = n * 16 + d,
                None => return Err(("expected 4 hex digits", i)),
            }
        }
        Ok(n)
    }

    /// The array whose `[` is at `i`; `depth` includes it.
    fn array(&mut self, i: usize, depth: usize) -> Result<(u64, usize), Error> {
        if depth > MAX_DEPTH {
            return Err(("nesting deeper than 128", i));
        }
        let mut items = Items {
            t: self.t,
            v: Vec::new(),
        };
        let mut j = self.ws(i + 1);
        if self.byte(j) != Some(b']') {
            loop {
                let (v, k) = self.value(j, depth)?;
                items.v.push(v);
                j = self.ws(k);
                match self.byte(j) {
                    Some(b']') => break,
                    Some(b',') => j = self.ws(j + 1),
                    _ => return Err(("expected ',' or ']'", j)),
                }
            }
        }
        let list = obj::new_list(self.list, core::mem::take(&mut items.v));
        Ok((self.make(ARR, to_slot(list)), j + 1))
    }

    /// The object whose `{` is at `i`; `depth` includes it. Keys keep the text's order; a
    /// repeated key keeps its first place and its last value.
    fn object(&mut self, i: usize, depth: usize) -> Result<(u64, usize), Error> {
        if depth > MAX_DEPTH {
            return Err(("nesting deeper than 128", i));
        }
        let mut fields = Fields {
            t: self.t,
            m: HashMap::new(),
        };
        // A bit per `key_slot` of the keys so far: a key whose bit is clear is new (P28).
        let mut seen = 0u64;
        let mut j = self.ws(i + 1);
        if self.byte(j) != Some(b'}') {
            loop {
                if self.byte(j) != Some(b'"') {
                    return Err(("expected a string key", j));
                }
                let (a, e, after) = self.string(j)?;
                let bit = 1 << key_slot(self.text(a, e));
                let key = Key::Str(self.key(a, e));
                j = self.ws(after);
                if self.byte(j) != Some(b':') {
                    return Err(("expected ':'", j));
                }
                let (v, after) = self.value(self.ws(j + 1), depth)?;
                if seen & bit == 0 {
                    seen |= bit;
                    fields.m.insert_new(key, v);
                } else if let Some(old) = fields.m.insert(key, v) {
                    // SAFETY: the replaced value was owned here.
                    unsafe { obj::dec(self.t, from_slot(old)) };
                }
                j = self.ws(after);
                match self.byte(j) {
                    Some(b'}') => break,
                    Some(b',') => j = self.ws(j + 1),
                    _ => return Err(("expected ',' or '}'", j)),
                }
            }
        }
        let map = obj::new_hash_map(self.map, core::mem::take(&mut fields.m));
        Ok((self.make(OBJ, to_slot(map)), j + 1))
    }
}

/// The offset of the first byte from `i` on that is not a space, skipping 8 at a time.
#[inline(always)]
fn spaces(b: &[u8], mut i: usize) -> usize {
    while let Some(w) = b.get(i..i + 8) {
        if w != b"        " {
            break;
        }
        i += 8;
    }
    i
}

/// The offset of the first byte from `i` on that ends a string's plain run: `"`, `\`, a
/// control byte, or the end. Eight bytes at a time while eight are left.
#[inline(always)]
fn plain(b: &[u8], mut i: usize) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;
    // A byte of `w` is zero exactly where the high bit of `has_zero(w)` is set, for the lowest
    // such byte (borrows only run upward, so the first match is exact).
    let has_zero = |w: u64| w.wrapping_sub(ONES) & !w & HIGH;
    while i + 8 <= b.len() {
        let w = u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
        // Bytes below 0x20: `w - 0x20` borrows into the high bit where the byte is below it.
        let low = w.wrapping_sub(ONES * 0x20) & !w & HIGH;
        let m = has_zero(w ^ (ONES * u64::from(b'"'))) | has_zero(w ^ (ONES * u64::from(b'\\'))) | low;
        if m != 0 {
            return i + (m.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while let Some(&c) = b.get(i) {
        if c == b'"' || c == b'\\' || c < 0x20 {
            break;
        }
        i += 1;
    }
    i
}

/// The variant and payload slot of `Json` `j`; the payload is 0 for `Null`.
unsafe fn parts(j: *mut Header) -> (u32, u64) {
    // SAFETY: the caller's guarantee; an enum has its variant at HEADER, and every `Json`
    // variant but `Null` has one slot.
    unsafe {
        let v = *obj::field::<u32>(j, obj::HEADER);
        (v, if v == NULL { 0 } else { obj::payload(j) })
    }
}

/// `Vec<u8>` as a `fmt::Write`, for numbers.
struct Out(Vec<u8>);

impl Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// An array or object being encoded: the items left, and whether one was written.
enum Frame<'m> {
    Arr(core::slice::Iter<'m, u64>, bool),
    Obj(crate::hmap::Iter<'m, Key, u64>, bool),
}

/// `j.to_json()` as a new `Str`: compact, object keys in insertion order.
///
/// # Safety
/// The module's contract.
pub unsafe fn encode(j: *mut Header) -> *mut Header {
    let mut out = Out(Vec::new());
    let mut stack: Vec<Frame> = Vec::new();
    let mut next = Some(j);
    loop {
        if let Some(p) = next.take() {
            // SAFETY: `p` is `j` or a `Json` inside it, which outlives this call unchanged.
            unsafe {
                let (v, x) = parts(p);
                match v {
                    NULL => out.0.extend_from_slice(b"null"),
                    BOOL => out.0.extend_from_slice(if x != 0 { b"true" } else { b"false" }),
                    NUM => out.0.extend_from_slice(crate::text::int_text(x as i64, &mut [0; 20])),
                    FLOAT => float(&mut out, f64::from_bits(x)),
                    STR => quote(&mut out.0, obj::bytes(from_slot(x))),
                    ARR => {
                        out.0.push(b'[');
                        stack.push(Frame::Arr(obj::elems(from_slot(x)).iter(), false));
                    }
                    OBJ => {
                        out.0.push(b'{');
                        let m = &*obj::field::<HashMap>(from_slot(x), obj::HEADER);
                        stack.push(Frame::Obj(m.iter(), false));
                    }
                    v => panic!("Json variant {v}"),
                }
            }
        }
        match stack.last_mut() {
            None => break,
            Some(Frame::Arr(items, written)) => match items.next() {
                Some(&x) => {
                    if core::mem::replace(written, true) {
                        out.0.push(b',');
                    }
                    next = Some(from_slot(x));
                }
                None => {
                    out.0.push(b']');
                    stack.pop();
                }
            },
            Some(Frame::Obj(items, written)) => match items.next() {
                Some((Key::Str(k), x)) => {
                    if core::mem::replace(written, true) {
                        out.0.push(b',');
                    }
                    quote(&mut out.0, k);
                    out.0.push(b':');
                    next = Some(from_slot(*x));
                }
                Some((Key::Int(_), _)) => panic!("an Int key in a Json object"),
                None => {
                    out.0.push(b'}');
                    stack.pop();
                }
            },
        }
    }
    obj::new_bytes(desc::STR, &out.0)
}

/// Rust's `{}`, with `.0` added when it has no `.`, `e` or `E`; NaN and infinities as `null`.
fn float(out: &mut Out, x: f64) {
    if !x.is_finite() {
        out.0.extend_from_slice(b"null");
        return;
    }
    let start = out.0.len();
    let _ = write!(out, "{x}");
    if !out.0[start..].iter().any(|c| matches!(c, b'.' | b'e' | b'E')) {
        out.0.extend_from_slice(b".0");
    }
}

/// A JSON string literal: `"` and `\` escaped, `\n` and `\t` by name, other control bytes as
/// `\u00XX`.
fn quote(out: &mut Vec<u8>, s: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let mut i = 0;
    loop {
        let j = plain(s, i);
        out.extend_from_slice(&s[i..j]);
        let Some(&c) = s.get(j) else { break };
        match c {
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', c]),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\t' => out.extend_from_slice(b"\\t"),
            _ => out.extend_from_slice(&[
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[usize::from(c >> 4)],
                HEX[usize::from(c & 15)],
            ]),
        }
        i = j + 1;
    }
    out.push(b'"');
}

/// `j.get(k)` as an `Option<Json>` of descriptor `opt`; `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `k` is a `Str`; `none` is null or a `None` of `opt`.
pub unsafe fn get(t: &Table, opt: u32, none: *mut Header, j: *mut Header, k: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (v, x) = parts(j);
        obj::option(t, opt, none, get_opt(v, x, k))
    }
}

/// `get`'s payload, a new reference, without the `Option` object (C8c1), on the `Json` as its
/// variant `v` and payload `x`, unboxed (C21).
///
/// # Safety
/// The module's contract for the `Json` that `v` and `x` are; `k` is a `Str`.
pub unsafe fn get_opt(v: u32, x: u64, k: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let found = match v {
            OBJ => field(x, k),
            _ => None,
        };
        found.inspect(|&f| obj::inc(from_slot(f)))
    }
}

/// The value at key `k` of the `Map<Str, Json>` `m`, borrowed. An unindexed map (at most 8
/// keys, as most objects are) is searched by length and bytes, without the probe's prefixes,
/// from the field after the last one found (P28).
///
/// # Safety
/// `m` is a `Map<Str, Json>` and `k` a `Str`, both outliving the value's use.
#[inline(always)]
unsafe fn field(m: u64, k: *mut Header) -> Option<u64> {
    // SAFETY: the caller's guarantee; `k` outlives the probe.
    unsafe {
        let m = &*obj::field::<HashMap>(from_slot(m), obj::HEADER);
        if m.indexed() {
            return m.get(&*Key::probe(k)).copied();
        }
        let k = obj::bytes(k);
        match k.len() < 8 {
            true => {
                let w = crate::text::tail_word(k);
                m.get_unindexed(|key| match key {
                    Key::Str(s) => s.len() == k.len() && crate::text::tail_word(s) == w,
                    Key::Int(_) => false,
                })
            }
            false => m.get_unindexed(|key| match key {
                Key::Str(s) => crate::text::bytes_eq(s, k),
                Key::Int(_) => false,
            }),
        }
        .copied()
    }
}

/// `j.at(i)` as an `Option<Json>` of descriptor `opt`; `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `none` is null or a `None` of `opt`.
pub unsafe fn at(t: &Table, opt: u32, none: *mut Header, j: *mut Header, i: i64) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (v, x) = parts(j);
        obj::option(t, opt, none, at_opt(v, x, i))
    }
}

/// `at`'s payload, a new reference, without the `Option` object (C8c1), on `v` and `x` as
/// `get_opt`'s.
///
/// # Safety
/// As `get_opt`.
pub unsafe fn at_opt(v: u32, x: u64, i: i64) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let found = match v {
            ARR => usize::try_from(i)
                .ok()
                .and_then(|i| obj::elems(from_slot(x)).get(i))
                .copied(),
            _ => None,
        };
        found.inspect(|&f| obj::inc(from_slot(f)))
    }
}

/// `as_str`, `as_int`, `as_float`, `as_bool`, `as_list` or `as_map` (by the variant `want`) as
/// an `Option` of descriptor `opt` holding a new reference to the payload; `as_float` also
/// takes a `Num`. `none` as `obj::option`'s.
///
/// # Safety
/// The module's contract; `opt` is `Option` of `want`'s payload type; `none` is null or a
/// `None` of it.
pub unsafe fn as_variant(t: &Table, opt: u32, none: *mut Header, j: *mut Header, want: u32) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (v, x) = parts(j);
        obj::option(t, opt, none, as_variant_opt(v, x, want))
    }
}

/// `j.get(k).and_then(|x| x.as_*())` (L31), on `v` and `x` as `get_opt`'s: the payload of
/// variant `want` of the value at `k`, as `as_variant_opt`'s.
///
/// # Safety
/// As `get_opt`.
pub unsafe fn get_as_opt(v: u32, x: u64, k: *mut Header, want: u32) -> Option<u64> {
    if v != OBJ {
        return None;
    }
    // SAFETY: the caller's guarantee; the value found outlives this call.
    unsafe {
        let (fv, fx) = parts(from_slot(field(x, k)?));
        as_variant_opt(fv, fx, want)
    }
}

/// The variants' names, for `with`'s error.
pub const NAMES: [&str; 7] = ["Null", "Bool", "Num", "Float", "Str", "Arr", "Obj"];

/// `j.with(k, val)` (L31) on `v` and `x` as `get_opt`'s, taking `x`'s reference and `val`'s
/// (a `Json` object): the `Obj`'s map, made unique, with `k` set to `val`. `None` if `j` is not
/// an `Obj`, the references untouched.
///
/// # Safety
/// As `get_opt`; `k` is a `Str`; `val` is a `Json` object.
pub unsafe fn with(t: &Table, v: u32, x: u64, k: *mut Header, val: u64) -> Option<*mut Header> {
    if v != OBJ {
        return None;
    }
    // SAFETY: the caller's guarantee; `unique` takes `x`'s reference and returns a map no one
    // else holds, which then owns `val`.
    unsafe {
        let m = obj::unique(t, from_slot(x));
        crate::coll::map_insert(t, m, to_slot(k), val);
        Some(m)
    }
}

/// `as_variant`'s payload (a new reference when it is an object) without the `Option` object
/// (C8c1), on `v` and `x` as `get_opt`'s.
///
/// # Safety
/// As `get_opt`.
pub unsafe fn as_variant_opt(v: u32, x: u64, want: u32) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe {
        match v {
            _ if v == want => {
                if matches!(v, STR | ARR | OBJ) {
                    obj::inc(from_slot(x));
                }
                Some(x)
            }
            NUM if want == FLOAT => Some((x as i64 as f64).to_bits()),
            _ => None,
        }
    }
}
