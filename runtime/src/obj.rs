//! Heap objects and their reference counts.
//!
//! Layout, in bytes; every object is 8-aligned and a slot is 8 bytes:
//!
//! ```text
//! Record      [rc u32][desc u32][slot 0]..[slot n-1]
//! Enum        [rc][desc][variant u32][0 u32][slot 0]..     the slots of that variant
//! Str, Bytes  [rc][desc][len u32][cap u32][bytes; cap]
//! List        [rc][desc][ListBody: elements, len, cap]
//! Map         [rc][desc][Map]
//! HashMap     [rc][desc][HashMap]
//! Fn          [rc][desc][table index u32][0 u32][capture 0]..
//! ```
//!
//! A slot or element holds an `Int` as its bits, a `Bool` as 0 or 1, `()` as 0, and a pointer
//! as its address, zero-extended.
//!
//! Invariants, which every caller keeps:
//! - A pointer is 0 (no object, such as a cleared local) or the address of a live object made
//!   here or a pinned static.
//! - `rc` is the number of references. `PINNED` marks a static: never counted, never freed. A
//!   count cannot reach `PINNED` on wasm32: that takes 2^32 references in 4 GiB.
//! - `desc` indexes the `Table` every function is given and matches the object's layout.
//! - Every pointer slot and element holds 0 or an owned reference.
//!
//! Each `unsafe fn` here has the one contract: its pointers keep these invariants for `t`.

use crate::desc::{self, Desc, Kind, Plan, Slice, Table};
use crate::heap;
use crate::hmap::{self, HashKey};
use alloc::alloc::{handle_alloc_error, Layout};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::Cell;
use core::mem::{align_of, size_of, ManuallyDrop};
use core::ptr::{self, NonNull};

pub const PINNED: u32 = u32::MAX;

#[repr(C)]
pub struct Header {
    pub rc: u32,
    pub desc: u32,
}

/// A `Map` key, as the interpreter's. A `Str` key holds a counted reference to a `Str` object,
/// which a count above one keeps from changing (P19). Ordered as a derived `Ord` would (`Int`
/// before `Str`), with `Str`s compared by their bytes: the prefixes of bytes 0..8 and 8..12
/// first, then 8 bytes at a time.
#[derive(Debug, Clone)]
pub enum Key {
    Int(i64),
    Str(StrKey),
}

impl Key {
    /// A key that borrows `Str` object `s` for a lookup (C8b4): a `get` or a `remove` counts
    /// and copies nothing.
    ///
    /// # Safety
    /// `s` is a live `Str` that outlives the probe, and the probe is only compared with, never
    /// put in a map: the `ManuallyDrop` keeps it from dropping a reference it does not hold.
    pub unsafe fn probe(s: *mut Header) -> ManuallyDrop<Key> {
        // SAFETY: the caller's guarantee.
        ManuallyDrop::new(Key::Str(unsafe { StrKey::of(s) }))
    }

    /// The key for `Str` object `s`, holding a new reference to it: no bytes are copied. A `Str`
    /// with spare room past 8 bytes (one built by appends) is copied instead, so a map does not
    /// keep that room alive.
    ///
    /// # Safety
    /// `s` is a live `Str`.
    pub unsafe fn shared(s: *mut Header) -> Key {
        // SAFETY: the caller's guarantee; a `Str`'s `len` and `cap` are at 8 and 12.
        unsafe {
            if *field::<u32>(s, 12) - *field::<u32>(s, 8) > 8 {
                return Key::Str(StrKey::from(bytes(s)));
            }
            inc(s);
            Key::Str(StrKey::of(s))
        }
    }
}

/// A `Str` key: its object `s`, whose reference the key holds (`Key::shared`, `From`, `Clone`)
/// and drops, or, inside `Key::probe`'s `ManuallyDrop`, borrows. A counted `Str` is never
/// changed in place (every in-place change needs a count of one), so the bytes, and the key's
/// place in its map, stay fixed while the key lives. `pre` is `prefix` of bytes 0..8 and `pre2`
/// of bytes 8..12, its top half (a `u32`, so a `Key` stays 16 bytes on wasm32, as before P19): most
/// comparisons in a map's search end there, without reading the object (C8b5, P19).
#[cfg(target_arch = "wasm32")]
const _: () = assert!(size_of::<Key>() == 16);

pub struct StrKey {
    pre: u64,
    pre2: u32,
    s: NonNull<Header>,
}

impl StrKey {
    /// The key of `s`, holding no reference of its own.
    ///
    /// # Safety
    /// `s` is a live `Str`.
    unsafe fn of(s: *mut Header) -> StrKey {
        // SAFETY: the caller's guarantee; a live object is not null.
        unsafe {
            let b = bytes(s);
            StrKey {
                pre: prefix(b),
                pre2: match b.get(8..12) {
                    Some(w) => u32::from_be_bytes([w[0], w[1], w[2], w[3]]),
                    None if b.len() > 8 => (prefix(&b[8..]) >> 32) as u32,
                    None => 0,
                },
                s: NonNull::new_unchecked(s),
            }
        }
    }

    /// The `Str` object, which the key keeps alive.
    pub fn object(&self) -> *mut Header {
        self.s.as_ptr()
    }
}

/// The first 8 bytes of `b` (zero-padded) as a big-endian number. Keys whose prefixes differ
/// order as the prefixes do: at the first differing byte either both have a byte there, or the
/// shorter has ended (a 0 against a nonzero byte), which makes it a prefix of the other and so
/// smaller. Equal prefixes say nothing (`"a"` and `"a\0"`): compare the bytes.
/// A key of 8 bytes or more is read as one word (P12); a shorter one byte by byte, which costs
/// less than a byte swap (Wasm has none) up to about 5 bytes.
fn prefix(b: &[u8]) -> u64 {
    if let Some(w) = b.first_chunk::<8>() {
        return u64::from_be_bytes(*w);
    }
    let mut p = 0;
    for (i, &c) in b.iter().enumerate() {
        p |= u64::from(c) << (56 - 8 * i);
    }
    p
}

/// A key holding a new `Str` object of bytes `b`.
impl From<&[u8]> for StrKey {
    fn from(b: &[u8]) -> StrKey {
        // SAFETY: a new `Str`, whose one reference the key takes.
        unsafe { StrKey::of(new_str(b)) }
    }
}

impl core::ops::Deref for StrKey {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: the object is live while the key is (`StrKey`).
        unsafe { bytes(self.s.as_ptr()) }
    }
}

impl Drop for StrKey {
    fn drop(&mut self) {
        // `dec` for an object holding no pointers, which needs no `Table`.
        // SAFETY: the key holds a reference to a live `Str` (a probe never drops).
        unsafe { dec_bytes(self.s.as_ptr()) }
    }
}

impl Clone for StrKey {
    fn clone(&self) -> StrKey {
        // SAFETY: the object is live while the key is, and the clone holds a new reference.
        unsafe { inc(self.s.as_ptr()) };
        StrKey {
            pre: self.pre,
            pre2: self.pre2,
            s: self.s,
        }
    }
}

impl core::fmt::Debug for StrKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

impl Ord for Key {
    #[inline(always)]
    fn cmp(&self, other: &Key) -> core::cmp::Ordering {
        match (self, other) {
            (Key::Int(a), Key::Int(b)) => a.cmp(b),
            // Branches, not `then`: most comparisons end at `pre`, with nothing else read.
            (Key::Str(a), Key::Str(b)) if a.pre != b.pre => a.pre.cmp(&b.pre),
            (Key::Str(a), Key::Str(b)) if a.pre2 != b.pre2 => a.pre2.cmp(&b.pre2),
            (Key::Str(a), Key::Str(b)) => after_prefixes(a, b),
            (Key::Int(_), Key::Str(_)) => core::cmp::Ordering::Less,
            (Key::Str(_), Key::Int(_)) => core::cmp::Ordering::Greater,
        }
    }
}

/// The order of two keys with equal prefixes: their first 12 bytes, or all of the shorter, are
/// equal (`prefix`'s argument, for each prefix), so a key of at most 12 bytes is a prefix of
/// the other and the lengths decide (P12, P19).
#[inline(always)]
fn after_prefixes(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    match a.len().min(b.len()) <= 12 {
        true => a.len().cmp(&b.len()),
        false => crate::text::bytes_cmp(&a[12..], &b[12..]),
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        match (self, other) {
            (Key::Int(a), Key::Int(b)) => a == b,
            (Key::Str(a), Key::Str(b)) => {
                a.pre == b.pre
                    && a.pre2 == b.pre2
                    && a.len() == b.len()
                    && (a.len() <= 12 || crate::text::bytes_eq(&a[12..], &b[12..]))
            }
            _ => false,
        }
    }
}

impl Eq for Key {}

impl HashKey for Key {
    fn hash(&self) -> u64 {
        match self {
            Key::Int(n) => hmap::hash_int(*n),
            Key::Str(s) => hmap::hash_bytes(s),
        }
    }
}

/// A struct key of a `HashMap` (L67): a counted reference to a struct object each of whose
/// slots is an `Int`, a `Bool` or a `Str` (`key_slots`), with the struct's slot descriptors, so
/// keys compare, hash and drop without a `Table`. A counted struct is never changed in place (as
/// a `Str`, `StrKey`), nor are its `Str`s while it holds them, so the key's fields, and its place
/// in its map, stay fixed while it lives. Ordered field by field in declaration order: an `Int`
/// numerically, a `Bool` as 0 and 1, a `Str` by its bytes.
pub struct RecKey {
    s: NonNull<Header>,
    /// `n` descriptors in the run's `Table::slots`, which outlives every map.
    slots: NonNull<u32>,
    n: u32,
}

impl RecKey {
    /// The key for struct `s`, of slot descriptors `slots`, holding a new reference to it.
    ///
    /// # Safety
    /// `s` is a live struct whose slots are `slots`, which `key_slots` accepted, and the table
    /// holding `slots` outlives the key.
    pub unsafe fn shared(s: *mut Header, slots: &[u32]) -> RecKey {
        // SAFETY: the caller's guarantee.
        unsafe {
            inc(s);
            RecKey::of(s, slots)
        }
    }

    /// A key that borrows struct `s` for a lookup: it counts nothing.
    ///
    /// # Safety
    /// As `shared`, and `s` outlives the probe, which is only compared with, never put in a
    /// map: the `ManuallyDrop` keeps it from dropping a reference it does not hold.
    pub unsafe fn probe(s: *mut Header, slots: &[u32]) -> ManuallyDrop<RecKey> {
        // SAFETY: the caller's guarantee.
        ManuallyDrop::new(unsafe { RecKey::of(s, slots) })
    }

    /// # Safety
    /// As `shared`.
    unsafe fn of(s: *mut Header, slots: &[u32]) -> RecKey {
        // SAFETY: a live object and a slice are not null.
        unsafe {
            RecKey {
                s: NonNull::new_unchecked(s),
                slots: NonNull::new_unchecked(slots.as_ptr().cast_mut()),
                n: slots.len() as u32,
            }
        }
    }

    /// The struct object, which the key keeps alive.
    pub fn object(&self) -> *mut Header {
        self.s.as_ptr()
    }

    fn slots(&self) -> &[u32] {
        // SAFETY: `n` descriptors of a table that outlives the key (`shared`).
        unsafe { core::slice::from_raw_parts(self.slots.as_ptr(), self.n as usize) }
    }

    /// Slot `i`'s value.
    fn word(&self, i: usize) -> u64 {
        assert!(i < self.n as usize);
        // SAFETY: the struct is live while the key is, and has `n` slots.
        unsafe { *field::<u64>(self.s.as_ptr(), HEADER + 8 * i) }
    }

    /// The bytes of `Str` slot value `w`.
    fn str(w: u64) -> &'static [u8] {
        // SAFETY: a `Str` slot of a live key's struct holds a live `Str`, unchanged while the
        // key lives; the slice is used only while both keys being compared or hashed live.
        unsafe { bytes(from_slot(w)) }
    }
}

impl Clone for RecKey {
    fn clone(&self) -> RecKey {
        // SAFETY: the struct is live while the key is, and the clone holds a new reference.
        unsafe { inc(self.s.as_ptr()) };
        RecKey {
            s: self.s,
            slots: self.slots,
            n: self.n,
        }
    }
}

impl Drop for RecKey {
    fn drop(&mut self) {
        // SAFETY: the key holds a reference to a live struct of these slots (a probe never
        // drops).
        unsafe { dec_key_struct(self.s.as_ptr(), self.slots()) }
    }
}

impl core::fmt::Debug for RecKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "RecKey({:?})", self.s)
    }
}

impl Ord for RecKey {
    fn cmp(&self, other: &RecKey) -> core::cmp::Ordering {
        debug_assert!(self.slots() == other.slots());
        for (i, &d) in self.slots().iter().enumerate() {
            let (a, b) = (self.word(i), other.word(i));
            let o = match d {
                desc::STR if a == b => core::cmp::Ordering::Equal,
                desc::STR => crate::text::bytes_cmp(RecKey::str(a), RecKey::str(b)),
                _ => (a as i64).cmp(&(b as i64)),
            };
            if o.is_ne() {
                return o;
            }
        }
        core::cmp::Ordering::Equal
    }
}

impl PartialOrd for RecKey {
    fn partial_cmp(&self, other: &RecKey) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for RecKey {
    fn eq(&self, other: &RecKey) -> bool {
        debug_assert!(self.slots() == other.slots());
        self.slots().iter().enumerate().all(|(i, &d)| {
            let (a, b) = (self.word(i), other.word(i));
            a == b || (d == desc::STR && crate::text::bytes_eq(RecKey::str(a), RecKey::str(b)))
        })
    }
}

impl Eq for RecKey {}

/// As the interpreter's: each field's hash (a `Bool` as the `Int` 0 or 1), mixed in order.
impl HashKey for RecKey {
    fn hash(&self) -> u64 {
        let field = |(i, &d): (usize, &u32)| match d {
            desc::STR => hmap::hash_bytes(RecKey::str(self.word(i))),
            _ => hmap::hash_int(self.word(i) as i64),
        };
        hmap::hash_fields(self.slots().iter().enumerate().map(field))
    }
}

/// The slot descriptors of key type `key` if it is a struct, which can be a `HashMap` key only
/// if it has a slot and each is an `Int`, a `Bool` or a `Str` (the checker's rule, L67; another
/// struct is a panic, which is a trap); `None` for any other type.
#[inline(never)]
pub fn key_slots<'t>(t: &Table<'t>, key: u32) -> Option<&'t [u32]> {
    if key == desc::INT || key == desc::STR {
        return None;
    }
    let Desc::Record { slots, .. } = t.desc(key) else {
        return None;
    };
    let slots = t.slots(slots);
    assert!(
        !slots.is_empty() && slots.iter().all(|&d| matches!(d, desc::INT | desc::BOOL | desc::STR)),
        "descriptor {key} is not a key type"
    );
    Some(slots)
}

/// Whether key type `key` is a struct, by `key_slots`: a `bool`, so `desc_plan` sets up no stack
/// frame for `key_slots`' result, which would cost fuel at every start (L67b).
#[inline(never)]
pub fn rec_key(t: &Table, key: u32) -> bool {
    key_slots(t, key).is_some()
}

/// `dec` of a struct key's object, whose slots are `slots` (`key_slots`), which needs no
/// `Table`: its `Str`s are dropped as `dec_bytes` does.
///
/// # Safety
/// `p` is a live struct of slots `slots` whose reference the caller holds.
unsafe fn dec_key_struct(p: *mut Header, slots: &[u32]) {
    // SAFETY: the caller's guarantee; a struct's slots start at HEADER, and its size is that of
    // `alloc`.
    unsafe {
        if release(p) {
            for (i, &d) in slots.iter().enumerate() {
                if d == desc::STR {
                    dec_bytes(from_slot(*field::<u64>(p, HEADER + 8 * i)));
                }
            }
            free_memory(p, HEADER + 8 * slots.len());
        }
    }
}

pub type List = Vec<u64>;
/// Values are `Cell`s so that a value `coll::map_get` found may be replaced later through a
/// pointer taken from a shared search (`MapBody::last`).
pub type Map = BTreeMap<Key, Cell<u64>>;
pub type HashMap = hmap::HashMap<Key, u64>;
/// A `HashMap` with struct keys (L67): the same object layout, with this table at HEADER.
pub type RecHashMap = hmap::HashMap<RecKey, u64>;
const _: () =
    assert!(size_of::<HashMap>() == size_of::<RecHashMap>() && align_of::<HashMap>() == align_of::<RecHashMap>());

/// How a `List` object holds its elements: the parts of a `Vec<u64>`, in a layout fixed here
/// (`Vec`'s own is not), so generated code may read them. On wasm32 the elements' address is
/// at byte 8 of the object, `len` at 12 and `cap` at 16; codegen reads `len` and the elements
/// and, for a `push` with room, writes an element and `len`.
#[repr(C)]
pub struct ListBody {
    ptr: *mut u64,
    len: usize,
    cap: usize,
}

#[cfg(target_arch = "wasm32")]
const _: () = assert!(
    HEADER + core::mem::offset_of!(ListBody, ptr) == 8
        && HEADER + core::mem::offset_of!(ListBody, len) == 12
        && HEADER + core::mem::offset_of!(ListBody, cap) == 16
);

/// A `Map` object's body: the map, then the entry `coll::map_get` last found in it (C8b6), so
/// `m.insert(k, m.get(k)..)` searches once. The map is first, so `field::<Map>(p, HEADER)` reads
/// it.
#[repr(C)]
pub struct MapBody {
    pub map: Map,
    /// The key and value of an entry of `map`, or `None`. Set only by `map_get`; cleared before
    /// anything else that may change `map` other than through a value's `Cell` (an insert that
    /// does not hit it, a remove), so while set both point into `map`'s live nodes.
    pub last: Option<(NonNull<Key>, NonNull<Cell<u64>>)>,
}

pub(crate) const HEADER: usize = 8;
pub(crate) const ENUM_SLOTS: usize = 16;
pub(crate) const BYTES_DATA: usize = 16;
// conv::STR_MAX is the longest `Str` whose object `layout` accepts on a 32-bit memory.
const _: () = assert!(crate::conv::STR_MAX as usize + BYTES_DATA == (i32::MAX as usize) & !7);
const _: () = assert!(
    HEADER.is_multiple_of(align_of::<ListBody>())
        && HEADER.is_multiple_of(align_of::<MapBody>())
        && HEADER.is_multiple_of(align_of::<HashMap>())
);

impl ListBody {
    fn of(v: List) -> ListBody {
        let mut v = core::mem::ManuallyDrop::new(v);
        ListBody {
            ptr: v.as_mut_ptr(),
            len: v.len(),
            cap: v.capacity(),
        }
    }
}

/// The `ListBody` of `List` object `p`.
///
/// # Safety
/// `p` is a `List`.
unsafe fn body(p: *mut Header) -> *mut ListBody {
    // SAFETY: the caller's guarantee.
    unsafe { field(p, HEADER) }
}

/// The elements of `List` `p`.
///
/// # Safety
/// `p` is a `List` that outlives `'a` unchanged.
pub unsafe fn elems<'a>(p: *mut Header) -> &'a [u64] {
    // SAFETY: the caller's guarantee; `ptr` and `len` are a `Vec`'s.
    unsafe {
        let b = &*body(p);
        core::slice::from_raw_parts(b.ptr, b.len)
    }
}

/// The elements of `List` `p`, to change.
///
/// # Safety
/// `p` is a `List` that outlives `'a`, and nothing else reads or changes its elements
/// meanwhile.
pub unsafe fn elems_mut<'a>(p: *mut Header) -> &'a mut [u64] {
    // SAFETY: the caller's guarantee; `ptr` and `len` are a `Vec`'s.
    unsafe {
        let b = &*body(p);
        core::slice::from_raw_parts_mut(b.ptr, b.len)
    }
}

/// `List` `p`'s elements as the `Vec` they are, to change its length; written back when the
/// guard drops.
///
/// # Safety
/// `p` is a `List` that outlives `'a`, and nothing else reads or changes it meanwhile.
pub unsafe fn list_mut<'a>(p: *mut Header) -> ListMut<'a> {
    // SAFETY: the caller's guarantee; the parts are a `Vec`'s, which the guard owns until it
    // puts them back.
    unsafe {
        let b = &*body(p);
        ListMut {
            body: body(p),
            v: core::mem::ManuallyDrop::new(Vec::from_raw_parts(b.ptr, b.len, b.cap)),
            _p: core::marker::PhantomData,
        }
    }
}

/// `list_mut`'s guard.
pub struct ListMut<'a> {
    body: *mut ListBody,
    v: core::mem::ManuallyDrop<List>,
    _p: core::marker::PhantomData<&'a mut List>,
}

impl core::ops::Deref for ListMut<'_> {
    type Target = List;
    fn deref(&self) -> &List {
        &self.v
    }
}

impl core::ops::DerefMut for ListMut<'_> {
    fn deref_mut(&mut self) -> &mut List {
        &mut self.v
    }
}

impl Drop for ListMut<'_> {
    fn drop(&mut self) {
        // SAFETY: `body` is the list's, which this guard's `list_mut` contract keeps for us;
        // the `Vec` moves back into it.
        unsafe {
            self.body
                .write(ListBody::of(core::mem::ManuallyDrop::take(&mut self.v)))
        }
    }
}

/// A slot's value for pointer `p`.
pub fn to_slot(p: *mut Header) -> u64 {
    p.expose_provenance() as u64
}

/// The pointer a slot holds.
pub fn from_slot(v: u64) -> *mut Header {
    ptr::with_exposed_provenance_mut(v as usize)
}

/// The field at byte `off` of `p`.
///
/// # Safety
/// `off` is inside `p`'s object and the field there is a `T`.
pub unsafe fn field<T>(p: *mut Header, off: usize) -> *mut T {
    // SAFETY: the caller's guarantee keeps the result inside the object.
    unsafe { p.cast::<u8>().add(off).cast() }
}

/// Slot `i` of a struct or of an enum variant.
///
/// # Safety
/// `p` is a struct or enum with more than `i` slots.
pub unsafe fn slot(t: &Table, p: *mut Header, i: usize) -> *mut u64 {
    // SAFETY: the caller's guarantee; `record` reads only the header and variant.
    unsafe {
        let (off, slots) = record(t, p);
        assert!(i < slots.len());
        field(p, off + 8 * i)
    }
}

fn layout(size: usize) -> Layout {
    match Layout::from_size_align(size, 8) {
        Ok(l) => l,
        Err(_) => too_large(),
    }
}

/// Out of line, so `layout`'s callers set up no frame for the message (P28).
#[cold]
#[inline(never)]
fn too_large() -> ! {
    panic!("an object larger than isize::MAX")
}

/// A fresh object of `size` bytes, `rc` 1. The bytes after the header are uninitialized for
/// the caller to write: a record's slots, a `List`'s or `Map`'s body, a copy's bytes, or a
/// `Str`'s or `Bytes`' header and the bytes below its `len` (those above it are never read).
fn new(size: usize, desc: u32) -> *mut Header {
    let layout = layout(size);
    // SAFETY: `size` is at least HEADER, so not zero.
    let p = unsafe { heap::alloc(layout) }.cast::<Header>();
    if p.is_null() {
        handle_alloc_error(layout);
    }
    // SAFETY: a fresh allocation of at least HEADER bytes, 8-aligned.
    unsafe { p.write(Header { rc: 1, desc }) };
    live_add(1);
    p
}

/// A struct, variant `variant` of an enum, or a closure calling table entry `variant`, every
/// slot 0. Fill the slots with `slot`.
pub fn alloc(t: &Table, desc: u32, variant: u32) -> *mut Header {
    let (off, n, is_enum) = match t.desc(desc) {
        Desc::Record { slots, .. } => (HEADER, slots.len, false),
        Desc::Enum { variants, .. } => (ENUM_SLOTS, t.variant(variants, variant).slots.len, true),
        Desc::Fn { slots, .. } => (ENUM_SLOTS, slots.len, true),
        d => panic!("rt_alloc of {d:?}"),
    };
    let size = off + 8 * n as usize;
    let p = new(size, desc);
    // SAFETY: `p` has `size` bytes, 8-aligned.
    unsafe { heap::zero(field(p, HEADER), size - HEADER) };
    if is_enum {
        // SAFETY: an enum object has its variant at HEADER.
        unsafe { field::<u32>(p, HEADER).write(variant) };
    }
    p
}

/// A struct (`variant` `None`) or variant `variant` of enum `desc` with `n` slots, which are
/// not written: `alloc` without the zeroing and the descriptor lookup, for a caller that has
/// read the descriptor and writes every slot (P24).
///
/// # Safety
/// `n` is the slot count of `desc`'s record or of its variant `variant`, and the caller writes
/// each slot before the object is read, shared or freed: it is reachable only from the caller
/// until the last write.
#[inline(never)]
pub unsafe fn alloc_unfilled(desc: u32, variant: Option<u32>, n: usize) -> *mut Header {
    let off = if variant.is_some() { ENUM_SLOTS } else { HEADER };
    let p = new(off + 8 * n, desc);
    if let Some(v) = variant {
        // SAFETY: `p` is an enum object, with room for the variant and the padding word before
        // its slots.
        unsafe {
            field::<u32>(p, HEADER).write(v);
            field::<u32>(p, HEADER + 4).write(0);
        }
    }
    p
}

/// Variant `variant` of enum `desc`, which has one slot, holding `v` (the object owns it): as
/// `alloc` then `slot(.., 0)`, without the zeroing and the second descriptor lookup (C8b6).
pub fn variant1(t: &Table, desc: u32, variant: u32, v: u64) -> *mut Header {
    let Desc::Enum { variants, .. } = t.desc(desc) else {
        panic!("variant1 of {:?}", t.desc(desc))
    };
    assert!(t.variant(variants, variant).slots.len == 1);
    let p = new(ENUM_SLOTS + 8, desc);
    // SAFETY: `p` has room for the variant, the padding word and one slot.
    unsafe {
        field::<u32>(p, HEADER).write(variant);
        field::<u32>(p, HEADER + 4).write(0);
        field::<u64>(p, ENUM_SLOTS).write(v);
    }
    p
}

/// Slot 0 of an enum object whose variant has a slot.
///
/// # Safety
/// `p` is an enum whose variant has a slot.
pub unsafe fn payload(p: *mut Header) -> u64 {
    // SAFETY: the caller's guarantee.
    unsafe { *field::<u64>(p, ENUM_SLOTS) }
}

/// An `Option` of descriptor `opt` (variant 0 `None`, 1 `Some` with one slot): `Some(v)`
/// taking `v`'s reference, or `none`, a pinned `None` of `opt` (no allocation), or a new `None`
/// if `none` is null.
///
/// # Safety
/// `none` is null or a `None` of `opt`; `v` is a slot value of `Some`'s payload type.
pub unsafe fn option(t: &Table, opt: u32, none: *mut Header, v: Option<u64>) -> *mut Header {
    match v {
        Some(v) => variant1(t, opt, 1, v),
        None if none.is_null() => alloc(t, opt, 0),
        None => {
            // SAFETY: the caller's guarantee.
            unsafe { inc(none) };
            none
        }
    }
}

/// A `Str` or `Bytes` (by `desc`) holding a copy of `b`.
pub fn new_bytes(desc: u32, b: &[u8]) -> *mut Header {
    new_bytes_cap(desc, b, b.len())
}

/// `new_bytes(desc::STR, b)` in its caller: the JSON parser's strings and keys (P28).
#[inline(always)]
pub fn new_str(b: &[u8]) -> *mut Header {
    bytes_object(desc::STR, b, b.len())
}

/// Like `new_bytes`, with room for `cap` bytes (at least `b.len()`) before it must grow.
pub fn new_bytes_cap(desc: u32, b: &[u8], cap: usize) -> *mut Header {
    bytes_object(desc, b, cap)
}

/// `new_bytes_cap`'s body.
#[inline(always)]
fn bytes_object(desc: u32, b: &[u8], cap: usize) -> *mut Header {
    assert!(desc == desc::STR || desc == desc::BYTES);
    assert!(cap >= b.len());
    let len = u32::try_from(b.len()).expect("over 4 GiB");
    let cap = u32::try_from(cap).expect("over 4 GiB");
    let p = new(BYTES_DATA + cap as usize, desc);
    // SAFETY: `p` has `len` and `cap` at 8 and 12, then room for `cap` >= `len` bytes: the
    // first `len` are written here, the rest are never read.
    unsafe {
        field::<u32>(p, 8).write(len);
        field::<u32>(p, 12).write(cap);
        ptr::copy_nonoverlapping(b.as_ptr(), field(p, BYTES_DATA), b.len());
    }
    p
}

/// `Str` or `Bytes` `p`, which has no other reference, moved to a buffer with room for `cap`
/// bytes (at least its length); `p` is freed.
///
/// # Safety
/// The module's contract; `p` is a `Str` or `Bytes` with count 1.
pub unsafe fn regrow(p: *mut Header, cap: usize) -> *mut Header {
    // SAFETY: the caller's guarantee; nothing else refers to `p`, so freeing it is ours.
    unsafe {
        assert!((*p).rc == 1);
        let q = new_bytes_cap((*p).desc, bytes(p), cap);
        free_memory(p, BYTES_DATA + *field::<u32>(p, 12) as usize);
        q
    }
}

/// Room for the `len` bytes of a `Str` or `Bytes` that `adopt` turns into one: the address
/// of its data, after space for the header. For `cabi_realloc` (runtime/src/caps.rs), so a
/// string the host returns lands in its object with no copy.
pub fn bytes_room(len: usize) -> *mut u8 {
    let layout = layout(BYTES_DATA + len);
    // SAFETY: the size is at least BYTES_DATA, so not zero.
    let p = unsafe { heap::alloc(layout) };
    if p.is_null() {
        handle_alloc_error(layout);
    }
    // SAFETY: inside the allocation.
    unsafe { p.add(BYTES_DATA) }
}

/// The `Str` or `Bytes` (by `desc`) holding the `len` bytes at `data`, count 1.
///
/// # Safety
/// `data` came from `bytes_room(len)`, its bytes are initialized (UTF-8 for a `Str`), and it
/// is adopted once.
pub unsafe fn adopt(desc: u32, data: *mut u8, len: usize) -> *mut Header {
    assert!(desc == desc::STR || desc == desc::BYTES);
    let n = u32::try_from(len).expect("over 4 GiB");
    // SAFETY: `bytes_room` left BYTES_DATA bytes before `data`, 8-aligned.
    unsafe {
        let p = data.sub(BYTES_DATA).cast::<Header>();
        p.write(Header { rc: 1, desc });
        field::<u32>(p, 8).write(n);
        field::<u32>(p, 12).write(n);
        live_add(1);
        p
    }
}

/// A `Str`'s or `Bytes`' contents.
///
/// # Safety
/// `p` is a `Str` or `Bytes`, and outlives `'a` unchanged.
pub unsafe fn bytes<'a>(p: *mut Header) -> &'a [u8] {
    // SAFETY: the caller's guarantee and the layout.
    unsafe { core::slice::from_raw_parts(field(p, BYTES_DATA), *field::<u32>(p, 8) as usize) }
}

/// A `List` with descriptor `desc`, owning its elements' references.
pub fn new_list(desc: u32, v: List) -> *mut Header {
    let p = new(HEADER + size_of::<ListBody>(), desc);
    // SAFETY: room for a `ListBody` at HEADER, aligned (asserted above).
    unsafe { body(p).write(ListBody::of(v)) };
    p
}

/// A `Map` with descriptor `desc`, owning its values' references.
pub fn new_map(desc: u32, m: Map) -> *mut Header {
    let p = new(HEADER + size_of::<MapBody>(), desc);
    // SAFETY: room for a `MapBody` at HEADER, aligned (asserted above).
    unsafe { field::<MapBody>(p, HEADER).write(MapBody { map: m, last: None }) };
    p
}

/// A `HashMap` with descriptor `desc`, owning its values' references.
pub fn new_hash_map(desc: u32, m: HashMap) -> *mut Header {
    let p = new(HEADER + size_of::<HashMap>(), desc);
    // SAFETY: room for a `HashMap` at HEADER, aligned (asserted above).
    unsafe { field::<HashMap>(p, HEADER).write(m) };
    p
}

/// A `HashMap` with struct keys, of descriptor `desc`, owning its values' references.
pub fn new_rec_hash_map(desc: u32, m: RecHashMap) -> *mut Header {
    let p = new(HEADER + size_of::<RecHashMap>(), desc);
    // SAFETY: room for a `RecHashMap` at HEADER, aligned (asserted above).
    unsafe { field::<RecHashMap>(p, HEADER).write(m) };
    p
}

/// Adds a reference.
///
/// # Safety
/// The module's contract.
pub unsafe fn inc(p: *mut Header) {
    if p.is_null() {
        return;
    }
    // SAFETY: a live object, so its header is readable and, unless pinned, writable.
    unsafe {
        let rc = (*p).rc;
        check_live(rc);
        if rc != PINNED {
            (*p).rc = rc + 1;
        }
    }
}

/// Drops a reference, freeing what only it kept alive.
///
/// # Safety
/// The module's contract.
pub unsafe fn dec(t: &Table, p: *mut Header) {
    // SAFETY: the caller's guarantee.
    unsafe {
        if !release(p) {
            return;
        }
        // An object holding no pointers (a `Str`, an `Option<Int>`, a struct of numbers) is
        // freed here, without `free`'s work list (C8b7).
        if !t.plans.is_empty() {
            let pl = plan(t.plans, p);
            match pl.kind {
                Kind::Record | Kind::Variant if pl.mask == 0 => return free_memory(p, pl.size as usize),
                Kind::Bytes => return free_memory(p, BYTES_DATA + *field::<u32>(p, 12) as usize),
                _ => {}
            }
        }
        free(t, p);
    }
}

/// `dec` of a `Str` or `Bytes`, which needs no `Table`: a `Map`'s `Str` key drops its object
/// here (`StrKey`).
///
/// # Safety
/// `p` is a live `Str` or `Bytes` whose reference the caller holds.
pub(crate) unsafe fn dec_bytes(p: *mut Header) {
    // SAFETY: the caller's guarantee; the layout as `dec`'s `Kind::Bytes`.
    unsafe {
        if release(p) {
            free_memory(p, BYTES_DATA + *field::<u32>(p, 12) as usize);
        }
    }
}

/// Drops a reference without freeing; true if it was the last, so the caller must `free`.
///
/// # Safety
/// The module's contract.
unsafe fn release(p: *mut Header) -> bool {
    if p.is_null() {
        return false;
    }
    // SAFETY: as in `inc`.
    unsafe {
        let rc = (*p).rc;
        check_live(rc);
        if rc == PINNED {
            return false;
        }
        (*p).rc = rc - 1;
        rc == 1
    }
}

/// The plan of each descriptor, then of each enum variant in `t.variants` order: what
/// `Table::plans` holds (C8b7).
pub fn plans(t: &Table) -> Vec<Plan> {
    let n = t.descs.len() as u32;
    let descs = t.descs.iter().map(|&d| match d {
        Desc::Enum { variants, .. } => Plan {
            mask: u64::from(variants.len),
            size: n + variants.start,
            kind: Kind::Enum,
        },
        d => desc_plan(t, d),
    });
    let variants = t.variants.iter().map(|v| slots_plan(t, Kind::Variant, v.slots));
    descs.chain(variants).collect()
}

/// The plan of an object of descriptor `d` other than an enum.
fn desc_plan(t: &Table, d: Desc) -> Plan {
    let kind = match d {
        Desc::Record { slots, .. } => return slots_plan(t, Kind::Record, slots),
        Desc::Fn { slots, .. } => return slots_plan(t, Kind::Variant, slots),
        Desc::Enum { .. } => unreachable!("an enum's plan is its variant's"),
        Desc::Str | Desc::Bytes => Kind::Bytes,
        Desc::List { elem } => match t.desc(elem) {
            Desc::Str | Desc::Bytes => Kind::ListOfBytes,
            _ if leaf(t, elem) => Kind::ListOfLeaves,
            _ if t.is_ptr(elem) => Kind::ListOfPtrs,
            _ => Kind::List,
        },
        Desc::Map { value, .. } if t.is_ptr(value) => Kind::MapOfPtrs,
        Desc::Map { .. } => Kind::Map,
        Desc::HashMap { key, value } if rec_key(t, key) => match t.is_ptr(value) {
            true => Kind::RecHashMapOfPtrs,
            false => Kind::RecHashMap,
        },
        Desc::HashMap { value, .. } if t.is_ptr(value) => Kind::HashMapOfPtrs,
        Desc::HashMap { .. } => Kind::HashMap,
        Desc::Unit | Desc::Int | Desc::Bool | Desc::Float => Kind::Scalar,
    };
    Plan { mask: 0, size: 0, kind }
}

/// Whether `d` is a struct, or an enum each of whose variants is, of at most 64 slots none of
/// which is a pointer (`Option<Int>`, a struct of numbers).
fn leaf(t: &Table, d: u32) -> bool {
    let plain = |kind, s| {
        let p = slots_plan(t, kind, s);
        p.kind == kind && p.mask == 0
    };
    match t.desc(d) {
        Desc::Record { slots, .. } => plain(Kind::Record, slots),
        Desc::Enum { variants, .. } => (0..variants.len).all(|v| plain(Kind::Variant, t.variant(variants, v).slots)),
        _ => false,
    }
}

/// The plan of a struct (`Record`), or a variant or closure (`Variant`), whose slots have the
/// descriptors `s`.
fn slots_plan(t: &Table, kind: Kind, s: Slice) -> Plan {
    let ds = t.slots(s);
    let off = if kind == Kind::Record { HEADER } else { ENUM_SLOTS };
    let size = (off + 8 * ds.len()) as u32;
    if ds.len() > 64 {
        return Plan {
            mask: 0,
            size,
            kind: Kind::Wide,
        };
    }
    let mask = ds
        .iter()
        .enumerate()
        .filter(|&(_, &d)| t.is_ptr(d))
        .fold(0, |m, (i, _)| m | 1 << i);
    Plan { mask, size, kind }
}

/// Object `p`'s plan, its variant's if it is an enum.
///
/// # Safety
/// `p` is live, and `plans` are its table's.
#[inline]
unsafe fn plan(plans: &[Plan], p: *mut Header) -> Plan {
    // SAFETY: `p` is live; an enum has its variant at HEADER.
    unsafe {
        let pl = plans[(*p).desc as usize];
        if pl.kind != Kind::Enum {
            return pl;
        }
        let v: u32 = *field(p, HEADER);
        assert!(u64::from(v) < pl.mask);
        plans[(pl.size + v) as usize]
    }
}

/// `plan`'s fields, read in place rather than copied (C29).
///
/// # Safety
/// As `plan`.
#[inline(always)]
unsafe fn plan_of(plans: &[Plan], p: *mut Header) -> (u64, u32, Kind) {
    // SAFETY: `p` is live; an enum has its variant at HEADER.
    unsafe {
        let pl = &plans[(*p).desc as usize];
        if pl.kind != Kind::Enum {
            return (pl.mask, pl.size, pl.kind);
        }
        let v: u32 = *field(p, HEADER);
        assert!(u64::from(v) < pl.mask);
        let pl = &plans[(pl.size + v) as usize];
        (pl.mask, pl.size, pl.kind)
    }
}

#[cold]
#[inline(never)]
fn not_an_object() -> ! {
    panic!("an object's plan is an enum's or a scalar's")
}

/// Frees `p`, whose count `release` took to 0, and every object only it kept alive. A
/// worklist, not recursion, so a deep value costs heap, not stack.
///
/// One plan per object (C8b7): a record's pointer slots are the set bits of its mask, and its
/// size is the plan's, so this loop, most of freeing a large value, reads no descriptors.
///
/// The live count and the heap's `freed` are updated once, at the end (C29).
///
/// # Safety
/// The module's contract, and `p` has no references left.
unsafe fn free(t: &Table, mut p: *mut Header) {
    // The first child that dies is freed next; the others wait in `work`, which allocates only
    // if an object has two.
    let mut work = Vec::new();
    // Objects freed, and bytes listed for `heap::add_freed`.
    let mut n: isize = 0;
    let mut bytes = 0;
    // Native test tables have no plans: work them out for this call.
    let made;
    let plans = if t.plans.is_empty() {
        made = plans(t);
        &made[..]
    } else {
        t.plans
    };
    loop {
        let mut next: *mut Header = ptr::null_mut();
        // SAFETY: `p` is unreferenced, so its children and memory are ours to release.
        unsafe {
            let mut child = |c| {
                if release(c) {
                    if next.is_null() {
                        next = c;
                    } else {
                        work.push(c);
                    }
                }
            };
            let (mask, plan_size, kind) = plan_of(plans, p);
            let size = match kind {
                Kind::Record | Kind::Variant => {
                    let off = if kind == Kind::Record { HEADER } else { ENUM_SLOTS };
                    let mut m = mask;
                    while m != 0 {
                        child(from_slot(*field::<u64>(p, off + 8 * m.trailing_zeros() as usize)));
                        m &= m - 1;
                    }
                    plan_size as usize
                }
                Kind::Wide => {
                    let (off, slots) = record(t, p);
                    for (i, &d) in slots.iter().enumerate() {
                        if t.is_ptr(d) {
                            child(from_slot(*field::<u64>(p, off + 8 * i)));
                        }
                    }
                    plan_size as usize
                }
                Kind::Bytes => BYTES_DATA + *field::<u32>(p, 12) as usize,
                Kind::List | Kind::ListOfBytes | Kind::ListOfLeaves | Kind::ListOfPtrs => {
                    if kind == Kind::ListOfPtrs {
                        elems(p).iter().for_each(|&v| child(from_slot(v)));
                    } else if kind == Kind::ListOfBytes {
                        // Dying elements that hold nothing are freed here rather than queued
                        // in `work` (C8b6: a list of words grew `work` every few words).
                        for &v in elems(p) {
                            let c = from_slot(v);
                            if release(c) {
                                n += 1;
                                bytes += free_quiet(c, BYTES_DATA + *field::<u32>(c, 12) as usize);
                            }
                        }
                    } else if kind == Kind::ListOfLeaves {
                        let (k, b) = free_leaves(plans, p);
                        n += k;
                        bytes += b;
                    }
                    // The `Vec`'s buffer, freed as `Vec` would (layout `[u64; cap]`, valid
                    // since `Vec` allocated it), without the call through `alloc::alloc`.
                    let b = body(p).read();
                    if b.cap != 0 {
                        bytes += heap::dealloc_quiet(b.ptr.cast(), 8 * b.cap);
                    }
                    HEADER + size_of::<ListBody>()
                }
                Kind::Map | Kind::MapOfPtrs => {
                    if kind == Kind::MapOfPtrs {
                        (*field::<Map>(p, HEADER))
                            .values()
                            .for_each(|v| child(from_slot(v.get())));
                    }
                    ptr::drop_in_place(field::<MapBody>(p, HEADER));
                    HEADER + size_of::<MapBody>()
                }
                Kind::HashMap | Kind::HashMapOfPtrs => {
                    if kind == Kind::HashMapOfPtrs {
                        (*field::<HashMap>(p, HEADER))
                            .values()
                            .for_each(|&v| child(from_slot(v)));
                    }
                    ptr::drop_in_place(field::<HashMap>(p, HEADER));
                    HEADER + size_of::<HashMap>()
                }
                // Each key's struct is dropped with the table (`RecKey`), its `Str`s with it.
                Kind::RecHashMap | Kind::RecHashMapOfPtrs => {
                    free_rec_hash_map(p, kind == Kind::RecHashMapOfPtrs, &mut work);
                    HEADER + size_of::<RecHashMap>()
                }
                Kind::Enum | Kind::Scalar => not_an_object(),
            };
            n += 1;
            bytes += free_quiet(p, size);
        }
        p = if next.is_null() {
            match work.pop() {
                Some(c) => c,
                None => break,
            }
        } else {
            next
        };
    }
    live_add(-n);
    heap::add_freed(bytes);
}

/// `free`'s part for a `HashMap` with struct keys: each value whose last reference this was goes
/// on `work` when `ptrs` (its values are pointers), then the table is dropped, and so each key
/// (`RecKey`). Out of line, so `free`'s loop does not grow (L67b).
///
/// # Safety
/// `p` is such a `HashMap` being freed.
#[inline(never)]
unsafe fn free_rec_hash_map(p: *mut Header, ptrs: bool, work: &mut Vec<*mut Header>) {
    // SAFETY: the caller's guarantee: `p` is unreferenced, so its values are ours to release.
    unsafe {
        if ptrs {
            for &v in (*field::<RecHashMap>(p, HEADER)).values() {
                let c = from_slot(v);
                if release(c) {
                    work.push(c);
                }
            }
        }
        ptr::drop_in_place(field::<RecHashMap>(p, HEADER));
    }
}

/// `free`'s part for a `ListOfLeaves`: its dying elements, which hold no pointers, freed in
/// place rather than queued in `work` (P12: queueing a second one allocated `work`, about 150
/// fuel). The objects and bytes listed, for `free`'s counts. Out of line, so `free`'s loop over
/// other objects is not made longer.
///
/// # Safety
/// `p` is a `ListOfLeaves` being freed.
#[inline(never)]
unsafe fn free_leaves(plans: &[Plan], p: *mut Header) -> (isize, usize) {
    let (mut n, mut bytes) = (0, 0);
    // SAFETY: the caller's guarantee; a dying element is ours to free.
    unsafe {
        for &v in elems(p) {
            let c = from_slot(v);
            if release(c) {
                n += 1;
                bytes += free_quiet(c, plan_of(plans, c).1 as usize);
            }
        }
    }
    (n, bytes)
}

/// `p` if this is its only reference, else a copy with count 1 sharing (inc'ing) its
/// children. Takes `p`'s reference either way. A pinned static is always copied.
///
/// # Safety
/// The module's contract, and `p` is not 0.
pub unsafe fn unique(t: &Table, p: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee; `p` is shared, so the `dec` frees nothing.
    unsafe {
        let rc = (*p).rc;
        check_live(rc);
        if rc == 1 {
            return p;
        }
        let q = copy(t, p);
        dec(t, p);
        q
    }
}

/// A shallow copy of `p` with count 1; each child gains a reference.
unsafe fn copy(t: &Table, p: *mut Header) -> *mut Header {
    // SAFETY: `p` is live; `q` is fresh with `p`'s size and descriptor.
    unsafe {
        let size = size(t, p);
        let desc = (*p).desc;
        if let Desc::Str | Desc::Bytes = t.desc(desc) {
            // Only the bytes below `len` are initialized; the copy keeps the capacity.
            return new_bytes_cap(desc, bytes(p), size - BYTES_DATA);
        }
        let q = new(size, desc);
        match t.desc(desc) {
            Desc::List { .. } => body(q).write(ListBody::of(elems(p).to_vec())),
            Desc::Map { .. } => field::<MapBody>(q, HEADER).write(MapBody {
                map: (*field::<Map>(p, HEADER)).clone(),
                last: None,
            }),
            // Each key gains a reference to its struct (`RecKey::clone`).
            Desc::HashMap { key, .. } if key_slots(t, key).is_some() => {
                field::<RecHashMap>(q, HEADER).write((*field::<RecHashMap>(p, HEADER)).clone())
            }
            Desc::HashMap { .. } => field::<HashMap>(q, HEADER).write((*field::<HashMap>(p, HEADER)).clone()),
            _ => ptr::copy_nonoverlapping(field::<u8>(p, HEADER), field(q, HEADER), size - HEADER),
        }
        ptrs(t, q, |c| inc(c));
        q
    }
}

/// Calls `f` with each pointer `p` holds: slots, elements and map values.
unsafe fn ptrs(t: &Table, p: *mut Header, mut f: impl FnMut(*mut Header)) {
    // SAFETY: `p` is live and laid out as its descriptor says.
    unsafe {
        match t.desc((*p).desc) {
            Desc::List { elem } if t.is_ptr(elem) => elems(p).iter().for_each(|&v| f(from_slot(v))),
            Desc::Map { value, .. } if t.is_ptr(value) => {
                (*field::<Map>(p, HEADER)).values().for_each(|v| f(from_slot(v.get())))
            }
            Desc::HashMap { key, value } if t.is_ptr(value) && key_slots(t, key).is_some() => {
                (*field::<RecHashMap>(p, HEADER))
                    .values()
                    .for_each(|&v| f(from_slot(v)))
            }
            Desc::HashMap { value, .. } if t.is_ptr(value) => {
                (*field::<HashMap>(p, HEADER)).values().for_each(|&v| f(from_slot(v)))
            }
            Desc::Record { .. } | Desc::Enum { .. } | Desc::Fn { .. } => {
                let (off, slots) = record(t, p);
                for (i, &d) in slots.iter().enumerate() {
                    if t.is_ptr(d) {
                        f(from_slot(*field::<u64>(p, off + 8 * i)))
                    }
                }
            }
            _ => {}
        }
    }
}

/// A struct's, enum variant's or closure's first slot offset and slot descriptors.
pub(crate) unsafe fn record<'t>(t: &Table<'t>, p: *mut Header) -> (usize, &'t [u32]) {
    // SAFETY: the caller's guarantee.
    unsafe { record_of(t, t.desc((*p).desc), p) }
}

/// `record`, given `p`'s descriptor `d`.
unsafe fn record_of<'t>(t: &Table<'t>, d: Desc, p: *mut Header) -> (usize, &'t [u32]) {
    // SAFETY: `p` is live; an enum has its variant at HEADER.
    unsafe {
        match d {
            Desc::Record { slots, .. } => (HEADER, t.slots(slots)),
            Desc::Enum { variants, .. } => (ENUM_SLOTS, t.slots(t.variant(variants, *field(p, HEADER)).slots)),
            Desc::Fn { slots, .. } => (ENUM_SLOTS, t.slots(slots)),
            d => panic!("{d:?} has no slots"),
        }
    }
}

/// The object's size in bytes, as allocated.
unsafe fn size(t: &Table, p: *mut Header) -> usize {
    // SAFETY: `p` is live and laid out as its descriptor says.
    unsafe {
        match t.desc((*p).desc) {
            Desc::Str | Desc::Bytes => BYTES_DATA + *field::<u32>(p, 12) as usize,
            Desc::List { .. } => HEADER + size_of::<ListBody>(),
            Desc::Map { .. } => HEADER + size_of::<MapBody>(),
            Desc::HashMap { .. } => HEADER + size_of::<HashMap>(),
            Desc::Record { .. } | Desc::Enum { .. } | Desc::Fn { .. } => {
                let (off, slots) = record(t, p);
                off + 8 * slots.len()
            }
            d @ (Desc::Unit | Desc::Int | Desc::Bool | Desc::Float) => panic!("{d:?} is not an object"),
        }
    }
}

// Every build counts live objects, for the leak check at the end of a run (pinned statics are
// never allocated, so never counted). Test builds also poison freed objects without reusing
// them, so a use after free fails `check_live`. Under Miri memory is really freed: Miri
// catches the use itself.

#[cfg(not(test))]
static LIVE: core::sync::atomic::AtomicIsize = core::sync::atomic::AtomicIsize::new(0);

// Per thread in native tests, as `heap::FREED`: tests run in parallel, and each checks that
// its own objects are freed.
#[cfg(test)]
std::thread_local!(static LIVE: core::cell::Cell<isize> = const { core::cell::Cell::new(0) });

/// Objects allocated and not yet freed.
pub fn live() -> isize {
    #[cfg(test)]
    return LIVE.with(core::cell::Cell::get);
    #[cfg(not(test))]
    LIVE.load(core::sync::atomic::Ordering::Relaxed)
}

/// The live count's address: an `isize`, which generated code's inline allocation adds 1 to.
pub fn live_count() -> *const isize {
    #[cfg(test)]
    return LIVE.with(|c| c.as_ptr().cast_const());
    #[cfg(not(test))]
    LIVE.as_ptr()
}

fn live_add(n: isize) {
    #[cfg(test)]
    return LIVE.with(|c| c.set(c.get() + n));
    #[cfg(not(test))]
    LIVE.fetch_add(n, core::sync::atomic::Ordering::Relaxed);
}

#[cfg(all(any(test, feature = "test-heap"), not(miri)))]
const POISON: u8 = 0xdb;

fn check_live(_rc: u32) {
    #[cfg(all(any(test, feature = "test-heap"), not(miri)))]
    assert!(_rc != 0 && _rc != u32::from_ne_bytes([POISON; 4]), "use after free");
}

unsafe fn free_memory(p: *mut Header, size: usize) {
    live_add(-1);
    #[cfg(all(any(test, feature = "test-heap"), not(miri)))]
    // SAFETY: `p` owns `size` bytes, now never reused.
    unsafe {
        ptr::write_bytes(p.cast::<u8>(), POISON, size)
    };
    #[cfg(not(all(any(test, feature = "test-heap"), not(miri))))]
    // SAFETY: `p` was allocated by `new` (or `bytes_room`) with this size.
    unsafe {
        heap::dealloc(p.cast(), layout(size))
    };
}

/// `free_memory` without its counts (C29): the bytes listed, for `heap::add_freed`. The caller
/// takes the object off the live count.
#[inline(always)]
unsafe fn free_quiet(p: *mut Header, size: usize) -> usize {
    #[cfg(all(any(test, feature = "test-heap"), not(miri)))]
    // SAFETY: `p` owns `size` bytes, now never reused.
    unsafe {
        ptr::write_bytes(p.cast::<u8>(), POISON, size);
        heap::listed(size)
    }
    #[cfg(not(all(any(test, feature = "test-heap"), not(miri))))]
    // SAFETY: `p` was allocated by `new` (or `bytes_room`) with `layout(size)`: this size,
    // alignment 8.
    unsafe {
        heap::dealloc_quiet(p.cast(), size)
    }
}
