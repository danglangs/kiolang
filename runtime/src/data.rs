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
//!
//! P20: a container is made when it is opened and each part goes into it as it is read (a
//! struct's slot, a list's `Vec`, a map's entry), so no part is copied twice; a part that is an
//! `Int`, `Bool`, `()` or `Str` is made without a descriptor lookup, and a container's is looked
//! up once.

use crate::coll;
use crate::desc::{self, Desc, Table};
use crate::obj::{self, from_slot, to_slot, Header};
use alloc::vec::Vec;
use core::cell::Cell;
use core::ops::Range;

/// The bytes of an integer: 7 bits each, low first.
const W: usize = 10;

/// The most levels a value nests (each struct, enum, `List` and map one): `lang::init::MAX_DEPTH`,
/// which the host holds `init`'s value to; here it bounds the stack of open containers.
pub const MAX_DEPTH: usize = 1_000;

/// The value of descriptor `d` whose slot is slot `k` of `text`, as a slot (owned).
pub fn decode(t: &Table, d: u32, text: &[u8], k: u64) -> u64 {
    let r = Reader {
        t,
        b: text,
        room: Cell::new(text.len() / W),
    };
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
    /// Slots the open lists may still reserve room for: the text's slot count, which bounds a
    /// well-formed value's elements in all, so a text whose lists point back at each other
    /// reserves no more than that however deep it nests (P20 review F1).
    room: Cell<usize>,
}

/// A struct, enum variant, list or map being built: its parts' slots, part `i` read next.
struct Open<'a, 't> {
    into: Into<'t>,
    slots: &'a [[u8; W]],
    i: usize,
}

/// A container being built, and its parts' descriptors.
enum Into<'t> {
    /// A struct's or variant's new object, whose slot `i`, of descriptor `ds[i]`, is at byte
    /// `off + 8 i`.
    Obj(*mut Header, &'t [u32], usize),
    /// A list's descriptor, its elements' and the elements read, made into the `List` once all
    /// are read.
    List(u32, u32, Vec<u64>),
    /// A new map, its keys' and values' descriptors, and the key read last (a slot, owned),
    /// whose value is read next.
    Map(*mut Header, u32, u32, u64),
}

impl<'a, 't> Reader<'a, 't> {
    /// The integer at `pos`.
    fn int(&self, pos: usize) -> u64 {
        let w = &self.b[pos..pos.checked_add(W).expect("an offset")];
        word(w.try_into().expect("W bytes"))
    }

    /// The length at `pos`.
    fn len(&self, pos: u64) -> usize {
        usize::try_from(self.int(at(pos, 0))).expect("a length")
    }

    /// The `n` slots from `at` on.
    fn slots(&self, at: usize, n: usize) -> &'a [[u8; W]] {
        let end = n.checked_mul(W).and_then(|b| at.checked_add(b)).expect("a length");
        self.b[at..end].as_chunks::<W>().0
    }

    /// Where the bytes of the `Str`, `Bytes` or `Float` at `pos` are: a length, then that many.
    fn span(&self, pos: u64) -> Range<usize> {
        let n = self.len(pos);
        let start = at(pos, 1);
        let end = start.checked_add(n).filter(|&e| e <= self.b.len()).expect("a length");
        start..end
    }

    fn text(&self, pos: u64) -> &'a [u8] {
        &self.b[self.span(pos)]
    }

    /// The value of descriptor `d` whose slot holds `slot`: built in a loop, a container made
    /// when opened and filled as its parts are read, the containers it is in waiting below it.
    fn value(&self, d: u32, slot: u64) -> u64 {
        let c = match self.part(d, slot) {
            Ok(v) => return v,
            Err(c) => c,
        };
        let mut open: Vec<Open<'a, 't>> = Vec::with_capacity(8);
        open.push(self.open(d, c, slot));
        loop {
            let o = open.last_mut().expect("an open container");
            if let Some((pd, c, s)) = self.fill(o) {
                assert!(open.len() < MAX_DEPTH, "a value nests too deep");
                let child = self.open(pd, c, s);
                open.push(child);
                continue;
            }
            let v = match open.pop().expect("an open container").into {
                Into::Obj(p, ..) | Into::Map(p, ..) => to_slot(p),
                Into::List(d, _, elems) => to_slot(coll::list_new(d, elems)),
            };
            match open.last_mut() {
                Some(o) => self.put(o, v),
                None => return v,
            }
        }
    }

    /// `o`'s next parts read and put into it, until one is a container, whose descriptor (index
    /// and entry) and slot are returned, or none is left.
    fn fill(&self, o: &mut Open) -> Option<(u32, Desc, u64)> {
        while let Some(w) = o.slots.get(o.i) {
            let s = word(w);
            let pd = match &o.into {
                Into::Obj(_, ds, _) => ds[o.i],
                Into::List(_, e, _) => *e,
                Into::Map(_, k, v, _) => [*k, *v][o.i % 2],
            };
            o.i += 1;
            match self.part(pd, s) {
                Ok(v) => self.put(o, v),
                Err(c) => return Some((pd, c, s)),
            }
        }
        None
    }

    /// The value of descriptor `d` whose slot holds `slot` if it is a scalar, a string, `Bytes`
    /// or a `List<Int>`, made at once; for a container, its descriptor's entry.
    #[inline(always)]
    fn part(&self, d: u32, slot: u64) -> Result<u64, Desc> {
        // The scalars' and `Str`'s descriptors are fixed (desc.rs), so need no lookup.
        Ok(match d {
            desc::INT => slot,
            desc::STR => self.str(slot),
            desc::BOOL => u64::from(slot == 1),
            desc::UNIT => 0,
            _ => match self.t.desc(d) {
                Desc::Int => slot,
                Desc::Bool => u64::from(slot == 1),
                Desc::Unit => 0,
                Desc::Str => self.str(slot),
                Desc::Bytes => to_slot(obj::new_bytes(desc::BYTES, &unhex(self.text(slot)))),
                Desc::Float => {
                    let s = core::str::from_utf8(self.text(slot)).expect("ASCII");
                    s.parse::<f64>().expect("a float").to_bits()
                }
                Desc::List { elem: desc::INT } => self.ints(d, slot),
                c => return Err(c),
            },
        })
    }

    /// Container `d` (entry `c`) whose slot holds `slot`, opened: its parts' slots checked to be
    /// in the text, then the container made empty (a struct's or variant's slots zero).
    fn open(&self, d: u32, c: Desc, slot: u64) -> Open<'a, 't> {
        let t = self.t;
        let (into, slots) = match c {
            Desc::Record { slots, .. } => {
                let ds = t.slots(slots);
                let slots = self.slots(at(slot, 0), ds.len());
                (Into::Obj(obj::alloc(t, d, 0), ds, obj::HEADER), slots)
            }
            Desc::Enum { variants, .. } => {
                let v = u32::try_from(self.int(at(slot, 0))).expect("a variant");
                let ds = t.slots(t.variant(variants, v).slots);
                let slots = self.slots(at(slot, 1), ds.len());
                (Into::Obj(obj::alloc(t, d, v), ds, obj::ENUM_SLOTS), slots)
            }
            Desc::List { elem } => {
                let slots = self.slots(at(slot, 1), self.len(slot));
                let room = slots.len().min(self.room.get());
                self.room.set(self.room.get() - room);
                (Into::List(d, elem, Vec::with_capacity(room)), slots)
            }
            Desc::Map { key, value } | Desc::HashMap { key, value } => {
                let n = self.len(slot).checked_mul(2).expect("a length");
                let slots = self.slots(at(slot, 1), n);
                (Into::Map(coll::map_new(t, d), key, value, 0), slots)
            }
            c => panic!("{c:?} is not a container"),
        };
        Open { into, slots, i: 0 }
    }

    /// Part `o.i - 1`'s value `v` (owned), put into `o`'s container.
    fn put(&self, o: &mut Open, v: u64) {
        match &mut o.into {
            Into::Obj(p, ds, off) => {
                assert!(o.i <= ds.len());
                // SAFETY: `open` made `p` a struct or variant with a slot per descriptor in
                // `ds` after `off`, and part `o.i - 1` is one of them; `p` takes `v`.
                unsafe { obj::field::<u64>(*p, *off + 8 * (o.i - 1)).write(v) }
            }
            Into::List(.., elems) => elems.push(v),
            Into::Map(p, kd, _, key) => {
                if o.i % 2 == 1 {
                    *key = v;
                    return;
                }
                // SAFETY: `p` is the new map `open` made, so unique; `key` is the key before
                // `v`, of its key type, which `map_insert` reads and the map shares; it takes
                // `v`.
                unsafe {
                    coll::map_insert(self.t, *p, *key, v);
                    if self.t.is_ptr(*kd) {
                        obj::dec(self.t, from_slot(*key));
                    }
                }
            }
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
        let slots = self.slots(at(slot, 1), self.len(slot));
        to_slot(coll::list_new(d, slots.iter().map(word).collect()))
    }
}

/// The bytes whose hex digits (either case) are `h`.
fn unhex(h: &[u8]) -> Vec<u8> {
    fn digit(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => panic!("hex"),
        }
    }
    let (pairs, odd) = h.as_chunks::<2>();
    assert!(odd.is_empty(), "hex");
    pairs.iter().map(|&[x, y]| digit(x) << 4 | digit(y)).collect()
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
