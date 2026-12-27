//! Display: a value as `kio run` prints it, matching the interpreter's `Program::display`.
//!
//! A top-level `Str` is bare; everything else is its source form, with nested strings quoted
//! as Rust's `{:?}`, `Bytes` as `<N bytes>`, a struct as `Name { f: v }` (no braces when it has
//! no fields), an enum as `Name::Variant(a, b)`, and `Option` and `Result` as `Some(x)`, `None`,
//! `Ok(x)`, `Err(x)`, and a function as `<fn f>` or `<closure>`. A work stack, not recursion,
//! so a deep value costs heap, not stack.

use crate::desc::{self, Desc, Table};
use crate::obj::{self, field, from_slot, to_slot, HashMap, Header, Key, Map, RecHashMap, HEADER};
use alloc::vec::Vec;
use core::fmt::Write;

/// What is left to print.
enum Item<'a> {
    /// A value of descriptor `.0`, held as slot `.1`.
    Val(u32, u64),
    Text(&'a [u8]),
    /// A string, quoted and escaped.
    Quoted(&'a [u8]),
}

/// A fresh `Str` showing the value `slot` of descriptor `desc`; `slot` is not consumed.
///
/// # Safety
/// `slot` holds a value of `desc`, keeping the module's contract (`obj`) for `t`.
pub unsafe fn display(t: &Table, desc: u32, slot: u64) -> *mut Header {
    let mut out = Vec::new();
    // SAFETY: the caller's guarantee.
    unsafe {
        if desc == desc::STR {
            out.extend_from_slice(obj::bytes(from_slot(slot)));
        } else {
            write_value(t, desc, slot, &mut out);
        }
    }
    obj::new_bytes(desc::STR, &out)
}

/// `main`'s value as `run` reports it: whether it failed (a `Result` that is `Err`), and a
/// fresh `Str` showing the `Err`'s payload alone if so (as the interpreter path does, so
/// `Err("bad")` reads `bad`), else the value. `slot` is not consumed.
///
/// # Safety
/// As `display`.
pub unsafe fn outcome(t: &Table, desc: u32, slot: u64) -> (*mut Header, bool) {
    if let Desc::Enum { name, .. } = t.desc(desc) {
        let p = from_slot(slot);
        // SAFETY: the caller's guarantee; an enum has its variant at HEADER, and a `Result`'s
        // `Err` has one slot.
        unsafe {
            if t.name(name) == b"Result" && *field::<u32>(p, HEADER) == 1 {
                let (_, ds) = obj::record(t, p);
                return (display(t, ds[0], *obj::slot(t, p, 0)), true);
            }
        }
    }
    // SAFETY: the caller's guarantee.
    (unsafe { display(t, desc, slot) }, false)
}

/// The most bytes of an `assert` message, or of each value an `assert_eq` shows, that a failure
/// prints (lang's `eval::ASSERT_TEXT_MAX`).
pub const ASSERT_TEXT_MAX: usize = 4096;

/// Clips the UTF-8 text `s` as lang's `eval::clip` does: past `ASSERT_TEXT_MAX` bytes, cut back
/// to a character boundary and `...` added.
pub fn clip(s: &mut Vec<u8>) {
    if s.len() <= ASSERT_TEXT_MAX {
        return;
    }
    let mut end = ASSERT_TEXT_MAX;
    while end > 0 && s[end] & 0xC0 == 0x80 {
        end -= 1;
    }
    s.truncate(end);
    s.extend_from_slice(b"...");
}

/// The value `slot` of descriptor `desc` as an `assert_eq` failure shows it: nested (a `Str`
/// quoted), clipped.
///
/// # Safety
/// As `display`.
pub unsafe fn debug(t: &Table, desc: u32, slot: u64) -> Vec<u8> {
    let mut out = Vec::new();
    // SAFETY: the caller's guarantee.
    unsafe { write_value(t, desc, slot, &mut out) };
    clip(&mut out);
    out
}

/// # Safety
/// As `display`.
unsafe fn write_value(t: &Table, desc: u32, slot: u64, out: &mut Vec<u8>) {
    let mut work = alloc::vec![Item::Val(desc, slot)];
    while let Some(item) = work.pop() {
        match item {
            Item::Text(s) => out.extend_from_slice(s),
            Item::Quoted(s) => quote(s, out),
            // SAFETY: the caller's guarantee covers every value reached from the root.
            Item::Val(d, v) => unsafe { expand(t, d, v, out, &mut work) },
        }
    }
}

/// Prints a leaf, or pushes what a container prints, last first.
///
/// # Safety
/// As `display`.
unsafe fn expand<'a>(t: &Table<'a>, d: u32, v: u64, out: &mut Vec<u8>, work: &mut Vec<Item<'a>>) {
    let mut write = |args: core::fmt::Arguments| Utf8(out).write_fmt(args).unwrap();
    // SAFETY: `v` is a value of `d`; a pointer is a live object laid out as `d` says.
    unsafe {
        let p = from_slot(v);
        match t.desc(d) {
            Desc::Unit => write(format_args!("()")),
            Desc::Int => write(format_args!("{}", v as i64)),
            Desc::Bool => write(format_args!("{}", v != 0)),
            Desc::Float => write(format_args!("{}", f64::from_bits(v))),
            Desc::Str => quote(obj::bytes(p), out),
            Desc::Bytes => write(format_args!("<{} bytes>", obj::bytes(p).len())),
            Desc::List { elem } => {
                work.push(Item::Text(b"]"));
                let items = obj::elems(p).iter().map(|&e| (elem, e));
                separated(work, items.rev(), |work, (d, e)| work.push(Item::Val(d, e)));
                work.push(Item::Text(b"["));
            }
            Desc::Map { key, value } => entries(
                work,
                key,
                value,
                (*field::<Map>(p, HEADER)).iter().rev().map(|(k, v)| (k, v.get())),
            ),
            Desc::HashMap { key, value } => hash_entries(t, work, key, value, p),
            Desc::Record { name, slots } => {
                let (off, ds) = obj::record(t, p);
                if !ds.is_empty() {
                    work.push(Item::Text(b" }"));
                    let fields = (0..ds.len()).rev();
                    separated(work, fields, |work, i| {
                        work.push(Item::Val(ds[i], *field(p, off + 8 * i)));
                        work.push(Item::Text(b": "));
                        work.push(Item::Text(t.field_name(slots, i)));
                    });
                    work.push(Item::Text(b" { "));
                }
                work.push(Item::Text(t.name(name)));
            }
            Desc::Enum { name, variants } => {
                let (off, ds) = obj::record(t, p);
                let variant = t.variant(variants, *field(p, HEADER));
                if !ds.is_empty() {
                    work.push(Item::Text(b")"));
                    let fields = (0..ds.len()).rev();
                    separated(work, fields, |work, i| {
                        work.push(Item::Val(ds[i], *field(p, off + 8 * i)))
                    });
                    work.push(Item::Text(b"("));
                }
                work.push(Item::Text(t.name(variant.name)));
                if !matches!(t.name(name), b"Option" | b"Result") {
                    work.push(Item::Text(b"::"));
                    work.push(Item::Text(t.name(name)));
                }
            }
            // `d` may be a `fn` type's, which has no name: the object's own has it.
            Desc::Fn { .. } => {
                let Desc::Fn { name, .. } = t.desc((*p).desc) else {
                    panic!("a fn value that is not a function object")
                };
                work.push(Item::Text(t.name(name)));
            }
        }
    }
}

/// Pushes a map's `{k: v, ..}`, its entries given last first.
fn entries<'a>(work: &mut Vec<Item<'a>>, key: u32, value: u32, items: impl Iterator<Item = (&'a Key, u64)>) {
    work.push(Item::Text(b"}"));
    separated(work, items, |work, (k, e)| {
        work.push(Item::Val(value, e));
        work.push(Item::Text(b": "));
        work.push(match k {
            Key::Int(n) => Item::Val(key, *n as u64),
            Key::Str(s) => Item::Quoted(s),
        });
    });
    work.push(Item::Text(b"{"));
}

/// `entries` of `HashMap` `p`; a struct key (L67) shows as its struct. Out of line, so `expand`
/// does not grow (L67b).
///
/// # Safety
/// `p` is a `HashMap` of key descriptor `key`, live while its items are shown.
#[inline(never)]
unsafe fn hash_entries<'a>(t: &Table, work: &mut Vec<Item<'a>>, key: u32, value: u32, p: *mut Header) {
    if obj::key_slots(t, key).is_none() {
        // SAFETY: the caller's guarantee; such a map holds a `HashMap`.
        let items = unsafe { (*field::<HashMap>(p, HEADER)).iter().rev() };
        return entries(work, key, value, items.map(|(k, &v)| (k, v)));
    }
    // SAFETY: the caller's guarantee; a map of struct keys holds a `RecHashMap`.
    let items = unsafe { (*field::<RecHashMap>(p, HEADER)).iter().rev() };
    work.push(Item::Text(b"}"));
    separated(work, items, |work, (k, &e)| {
        work.push(Item::Val(value, e));
        work.push(Item::Text(b": "));
        work.push(Item::Val(key, to_slot(k.object())));
    });
    work.push(Item::Text(b"{"));
}

/// Pushes `items` (given last first) with `, ` between them, so they pop in order.
fn separated<'a, I>(
    work: &mut Vec<Item<'a>>,
    items: impl Iterator<Item = I>,
    mut push: impl FnMut(&mut Vec<Item<'a>>, I),
) {
    for (n, item) in items.enumerate() {
        if n > 0 {
            work.push(Item::Text(b", "));
        }
        push(work, item);
    }
}

/// `s` as Rust's `{:?}` prints a `str`, which is what the interpreter does.
fn quote(s: &[u8], out: &mut Vec<u8>) {
    let s = core::str::from_utf8(s).expect("a Str is UTF-8");
    write!(Utf8(out), "{s:?}").unwrap();
}

/// `fmt::Write` onto bytes.
struct Utf8<'a>(&'a mut Vec<u8>);

impl Write for Utf8<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}
