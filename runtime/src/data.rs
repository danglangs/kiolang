//! A value read from `lang::prop::data_entry`'s layout (P18): `text.decode_data(k)`, which a
//! property's case and `init`'s value reach `main` through, built as kio objects directly from
//! the value's descriptor. The twin of `lang::prop::decode`, the interpreter's, with the same
//! layout (its doc), the same reads and the same values.
//!
//! The text is the host's (`prop::encode`), so text that holds no value of the descriptor is a
//! host bug: a panic, which is a trap. Every read is bounds-checked, a `Str` is cut only at
//! character boundaries, and a value nests at most `MAX_DEPTH` levels. The containers being
//! built are kept on a heap stack of their own, not the Wasm stack (P18 review F1), so a deep
//! value takes no more stack than a flat one. Ownership as coll.rs's: the result is new.

use crate::coll;
use crate::desc::{self, Desc, Table};
use crate::obj::{self, from_slot, to_slot};
use alloc::vec::Vec;
use core::ops::Range;

/// The bytes of an integer: 7 bits each, low first.
const W: usize = 10;

/// The most levels a value nests (each struct, enum, `List` and map one): `lang::init::MAX_DEPTH`,
/// which the host holds `init`'s value to; here it bounds the stack of open containers.
pub const MAX_DEPTH: usize = 1_000;

/// The value of descriptor `d` whose slot is slot `k` of `text`, as a slot (owned).
pub fn decode(t: &Table, d: u32, text: &[u8], k: u64) -> u64 {
    let r = Reader { t, b: text };
    r.value(d, r.int(at(0, usize::try_from(k).expect("a slot"))))
}

/// The offset of slot `k` of the value at `pos`. In `usize`: a `u64` `checked_mul` is a
/// 128-bit multiply on wasm32.
fn at(pos: u64, k: usize) -> usize {
    let pos = usize::try_from(pos).expect("an offset");
    k.checked_mul(W).and_then(|o| pos.checked_add(o)).expect("an offset")
}

struct Reader<'a, 't> {
    t: &'a Table<'t>,
    b: &'a [u8],
}

/// A struct, enum variant, list or map being built: its parts are read in turn, each value kept
/// on `value`'s `vals` from `base` on, and it is made once all `n` are there.
struct Open<'t> {
    d: u32,
    /// The variant, for an enum.
    v: u32,
    parts: Parts<'t>,
    /// The container's own offset, and the slot of its first part there.
    pos: u64,
    first: usize,
    n: usize,
    /// Parts read so far.
    i: usize,
    base: usize,
}

/// The descriptor of each part.
#[derive(Clone, Copy)]
enum Parts<'t> {
    /// A struct's fields or a variant's payload.
    Each(&'t [u32]),
    /// A list's elements.
    Same(u32),
    /// A map's keys and values, alternating.
    Pairs(u32, u32),
}

impl Parts<'_> {
    /// The descriptor of part `i`.
    fn of(&self, i: usize) -> u32 {
        match *self {
            Parts::Each(slots) => slots[i],
            Parts::Same(d) => d,
            Parts::Pairs(k, v) => [k, v][i % 2],
        }
    }
}

impl<'t> Reader<'_, 't> {
    /// The integer at `pos`.
    fn int(&self, pos: usize) -> u64 {
        let w = &self.b[pos..pos.checked_add(W).expect("an offset")];
        word(w.try_into().expect("W bytes"))
    }

    /// The length at `pos`.
    fn len(&self, pos: u64) -> usize {
        usize::try_from(self.int(at(pos, 0))).expect("a length")
    }

    /// Where the bytes of the `Str`, `Bytes` or `Float` at `pos` are: a length, then that many.
    fn span(&self, pos: u64) -> Range<usize> {
        let n = self.len(pos);
        let start = at(pos, 1);
        let end = start.checked_add(n).filter(|&e| e <= self.b.len()).expect("a length");
        start..end
    }

    fn text(&self, pos: u64) -> &[u8] {
        &self.b[self.span(pos)]
    }

    /// The value of descriptor `d` whose slot holds `slot`: built in a loop, a container's parts
    /// read before the container is made.
    fn value(&self, d: u32, slot: u64) -> u64 {
        if let Some(v) = self.leaf(d, slot) {
            return v;
        }
        let mut open: Vec<Open<'t>> = Vec::with_capacity(8);
        let mut vals: Vec<u64> = Vec::with_capacity(64);
        open.push(self.open(d, slot, 0));
        loop {
            // The top container's next parts, until one is a container itself or none is left.
            // Its fields in locals while the loop runs.
            let o = open.last_mut().expect("an open container");
            let (parts, pos, first, n, mut i) = (o.parts, o.pos, o.first, o.n, o.i);
            let child = loop {
                if i == n {
                    break None;
                }
                let (pd, s) = (parts.of(i), self.int(at(pos, first + i)));
                i += 1;
                if pd == desc::INT {
                    vals.push(s);
                    continue;
                }
                match self.leaf(pd, s) {
                    Some(v) => vals.push(v),
                    None => break Some(self.open(pd, s, vals.len())),
                }
            };
            o.i = i;
            if let Some(c) = child {
                assert!(open.len() < MAX_DEPTH, "a value nests too deep");
                open.push(c);
                continue;
            }
            let o = open.pop().expect("an open container");
            let v = self.finish(&o, &mut vals);
            if open.is_empty() {
                return v;
            }
            vals.push(v);
        }
    }

    /// The value of descriptor `d` whose slot holds `slot` if it is a scalar, a string or a
    /// `List<Int>`, made at once; `None` for a container.
    fn leaf(&self, d: u32, slot: u64) -> Option<u64> {
        Some(match self.t.desc(d) {
            Desc::Int => slot,
            Desc::Bool => u64::from(slot == 1),
            Desc::Unit => 0,
            Desc::Str => self.str(slot),
            Desc::Bytes => {
                let b = crate::digest::from_hex(self.text(slot)).expect("hex");
                to_slot(obj::new_bytes(desc::BYTES, &b))
            }
            Desc::Float => {
                let s = core::str::from_utf8(self.text(slot)).expect("ASCII");
                s.parse::<f64>().expect("a float").to_bits()
            }
            Desc::List { elem: desc::INT } => self.ints(d, slot),
            _ => return None,
        })
    }

    /// Container `d` whose slot holds `slot`, opened: its parts' values will follow `base` on
    /// `value`'s `vals`.
    fn open(&self, d: u32, slot: u64, base: usize) -> Open<'t> {
        let t = self.t;
        let (v, parts, first, n) = match t.desc(d) {
            Desc::Record { slots, .. } => (0, Parts::Each(t.slots(slots)), 0, slots.len as usize),
            Desc::Enum { variants, .. } => {
                let v = u32::try_from(self.int(at(slot, 0))).expect("a variant");
                let payload = t.slots(t.variant(variants, v).slots);
                (v, Parts::Each(payload), 1, payload.len())
            }
            Desc::List { elem } => (0, Parts::Same(elem), 1, self.len(slot)),
            Desc::Map { key, value } | Desc::HashMap { key, value } => {
                let n = self.len(slot).checked_mul(2).expect("a length");
                (0, Parts::Pairs(key, value), 1, n)
            }
            d => panic!("{d:?} is not a container"),
        };
        Open {
            d,
            v,
            parts,
            pos: slot,
            first,
            n,
            i: 0,
            base,
        }
    }

    fn str(&self, slot: u64) -> u64 {
        let r = self.span(slot);
        // The text is a `Str`, so a cut that splits no character is UTF-8.
        assert!(
            boundary(self.b, r.start) && boundary(self.b, r.end),
            "a character boundary"
        );
        to_slot(obj::new_bytes(desc::STR, &self.b[r]))
    }

    /// A `List<Int>`: its slots read in one pass.
    fn ints(&self, d: u32, slot: u64) -> u64 {
        let n = self.len(slot);
        let start = at(slot, 1);
        let end = n.checked_mul(W).and_then(|b| start.checked_add(b)).expect("a length");
        let slots = &self.b[start..end];
        to_slot(coll::list_new(d, slots.as_chunks::<W>().0.iter().map(word).collect()))
    }

    /// Container `o` made from its parts' values, the last `o.n` of `vals`, which it takes.
    fn finish(&self, o: &Open, vals: &mut Vec<u64>) -> u64 {
        let t = self.t;
        let parts = &vals[o.base..];
        assert_eq!(parts.len(), o.n, "every part read");
        let p = match o.parts {
            Parts::Each(_) => {
                // A struct's slots follow its header, a variant's its variant word.
                let off = match t.desc(o.d) {
                    Desc::Record { .. } => obj::HEADER,
                    _ => obj::ENUM_SLOTS,
                };
                let p = obj::alloc(t, o.d, o.v);
                for (i, &x) in parts.iter().enumerate() {
                    // SAFETY: `alloc` made a struct of `o.d` or variant `o.v` of it, whose
                    // slots, `o.n` of them after `off`, `parts` are one each; `p` owns `x`.
                    unsafe { obj::field::<u64>(p, off + 8 * i).write(x) };
                }
                p
            }
            Parts::Same(_) => coll::list_new(o.d, parts.to_vec()),
            Parts::Pairs(key, _) => {
                let p = coll::map_new(t, o.d);
                for kv in parts.as_chunks::<2>().0 {
                    // SAFETY: `p` is the new map of `o.d`, so unique; `kv[0]` is a key of its key
                    // type, which `map_insert` reads and the map shares; it takes `kv[1]`.
                    unsafe {
                        coll::map_insert(t, p, kv[0], kv[1]);
                        if t.is_ptr(key) {
                            obj::dec(t, from_slot(kv[0]));
                        }
                    }
                }
                p
            }
        };
        vals.truncate(o.base);
        to_slot(p)
    }
}

/// The integer in the `W` bytes `w`: 7 bits each, low first, bits past 64 dropped. The low 8
/// bytes are read as one word and their 7-bit groups packed in three steps (pairs into 14 bits,
/// quads into 28, all into 56), rather than byte by byte.
fn word(w: &[u8; W]) -> u64 {
    let lo = u64::from_le_bytes(w[..8].try_into().expect("W bytes"));
    let x = (lo & 0x007f_007f_007f_007f) | (lo & 0x7f00_7f00_7f00_7f00) >> 1;
    let x = (x & 0x0000_3fff_0000_3fff) | (x & 0x3fff_0000_3fff_0000) >> 2;
    let x = (x & 0x0000_0000_0fff_ffff) | (x & 0x0fff_ffff_0000_0000) >> 4;
    x | u64::from(w[8] & 0x7f) << 56 | u64::from(w[9]) << 63
}

/// Whether byte `i` of `b` starts a character or ends `b`.
fn boundary(b: &[u8], i: usize) -> bool {
    b.get(i).is_none_or(|&c| (c as i8) >= -0x40)
}
