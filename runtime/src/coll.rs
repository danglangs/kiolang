//! List, Map and HashMap operations, and structural equality. Semantics are the interpreter's.
//!
//! Ownership, per docs/codegen.md: a receiver is borrowed (codegen decs it after the call), and
//! so is an `Int` or `Str` key. A mutator (`list_set`, `push`, `insert`, `remove`) takes a
//! receiver the caller made `unique` and changes it in place. A value passed to `list_set`,
//! `push` or `insert` is owned by the container from then on, except when the call fails: then
//! nothing was consumed. Results are owned (+1). Whether a `u64` is a pointer comes from the
//! container's own descriptor, so callers pass no element types. A `map_` function takes a
//! `Map` or a `HashMap` (a "map"), which its descriptor tells apart.
//!
//! Every `unsafe fn` has the contract of `obj`, and its container argument has the type its
//! name says.

use crate::desc::{self, Desc, Table};
use crate::obj::{
    self, bytes, elems, elems_mut, field, from_slot, to_slot, HashMap, Header, Key, Map, MapBody, RecHashMap, RecKey,
};
use crate::text;
use alloc::vec::Vec;
use core::cell::Cell;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;

/// A program error. Codegen turns it into a `trap`: `index {index} out of bounds for length {len}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Index { index: i64, len: u64 },
}

const BODY: usize = 8;

unsafe fn map<'a>(p: *mut Header) -> &'a mut Map {
    // SAFETY: a `Map` object holds its `Map` at BODY.
    unsafe { &mut *field(p, BODY) }
}

unsafe fn map_body<'a>(p: *mut Header) -> &'a mut MapBody {
    // SAFETY: a `Map` object holds its `MapBody` at BODY.
    unsafe { &mut *field(p, BODY) }
}

unsafe fn hash_map<'a>(p: *mut Header) -> &'a mut HashMap {
    // SAFETY: a `HashMap` object holds its `HashMap` at BODY.
    unsafe { &mut *field(p, BODY) }
}

/// The element descriptor of list `p`.
unsafe fn elem(t: &Table, p: *mut Header) -> u32 {
    // SAFETY: `p` is live.
    match t.desc(unsafe { (*p).desc }) {
        Desc::List { elem } => elem,
        d => panic!("{d:?} is not a List"),
    }
}

/// The key and value descriptors of map `p`, and whether it is a `HashMap`.
unsafe fn kv(t: &Table, p: *mut Header) -> (u32, u32, bool) {
    // SAFETY: `p` is live.
    match t.desc(unsafe { (*p).desc }) {
        Desc::Map { key, value } => (key, value, false),
        Desc::HashMap { key, value } => (key, value, true),
        d => panic!("{d:?} is not a map"),
    }
}

/// The `Key` for slot value `v` of key type `key`; a `Str` gains a reference, which the key
/// holds, or is copied when it has spare room (`Key::shared`).
unsafe fn key_of(key: u32, v: u64) -> Key {
    match key {
        desc::INT => Key::Int(v as i64),
        // SAFETY: `v` is a live `Str`.
        desc::STR => unsafe { Key::shared(from_slot(v)) },
        k => panic!("descriptor {k} is not a key type"),
    }
}

/// `key_of` without the reference: a probe borrowing a `Str`, for a lookup only.
///
/// # Safety
/// `v` is a live key of type `key` and outlives the probe.
unsafe fn probe(key: u32, v: u64) -> ManuallyDrop<Key> {
    match key {
        // SAFETY: the caller's guarantee.
        desc::STR => unsafe { Key::probe(from_slot(v)) },
        _ => ManuallyDrop::new(unsafe { key_of(key, v) }),
    }
}

/// A slot value for a counted reference to `v`: `v` itself, inc'd if it is a pointer.
unsafe fn share(t: &Table, d: u32, v: u64) -> u64 {
    if t.is_ptr(d) {
        // SAFETY: a pointer slot holds a live object.
        unsafe { obj::inc(from_slot(v)) };
    }
    v
}

/// Drops the reference `v` holds, if it is a pointer.
unsafe fn release(t: &Table, d: u32, v: u64) {
    if t.is_ptr(d) {
        // SAFETY: a pointer slot holds an owned reference.
        unsafe { obj::dec(t, from_slot(v)) };
    }
}

fn at(index: i64, len: usize) -> Result<usize, Error> {
    match usize::try_from(index) {
        Ok(i) if i < len => Ok(i),
        _ => Err(Error::Index { index, len: len as u64 }),
    }
}

/// A list of descriptor `desc` owning `elems`' references.
pub fn list_new(desc: u32, elems: Vec<u64>) -> *mut Header {
    obj::new_list(desc, elems)
}

/// # Safety
/// `p` is a `List`.
pub unsafe fn list_len(p: *mut Header) -> i64 {
    // SAFETY: the caller's guarantee.
    unsafe { elems(p) }.len() as i64
}

/// `xs[i]`, owned: a pointer element gains a reference.
///
/// # Safety
/// `p` is a `List`.
pub unsafe fn list_get(t: &Table, p: *mut Header, i: i64) -> Result<u64, Error> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let l = elems(p);
        let v = l[at(i, l.len())?];
        Ok(share(t, elem(t, p), v))
    }
}

/// The slot of `xs[i]`, for a place write that descends through it or changes it in place.
/// Valid until the list next changes or is freed.
///
/// # Safety
/// `p` is a unique `List`.
pub unsafe fn list_slot(p: *mut Header, i: i64) -> Result<*mut u64, Error> {
    // SAFETY: the caller's guarantee.
    let l = unsafe { elems_mut(p) };
    let i = at(i, l.len())?;
    Ok(&mut l[i])
}

/// `xs[i] = v` on a unique list. The slot takes `v` before the old element is dec'd, so a `v`
/// that is (a reference to) the old element, which holds its own count, is never freed first.
///
/// # Safety
/// `p` is a unique `List`.
pub unsafe fn list_set(t: &Table, p: *mut Header, i: i64, v: u64) -> Result<(), Error> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let l = elems_mut(p);
        let i = at(i, l.len())?;
        let old = core::mem::replace(&mut l[i], v);
        release(t, elem(t, p), old);
        Ok(())
    }
}

/// `xs.push(v)` on a unique list.
///
/// # Safety
/// `p` is a unique `List`.
pub unsafe fn list_push(p: *mut Header, v: u64) {
    // SAFETY: the caller's guarantee.
    unsafe { obj::list_mut(p) }.push(v);
}

/// `xs.extend(more)` on a unique list, `more` borrowed: each of its elements is shared, in
/// order. A unique `more` (a temporary only the caller holds) gives them up instead, moved with
/// no count changed, and is left empty for the caller's `dec`.
///
/// # Safety
/// `p` is a unique `List`; `more` is a `List` of its type, and is not `p`.
pub unsafe fn list_extend(t: &Table, p: *mut Header, more: *mut Header) {
    // Codegen never passes the place itself (the walk copies it first); were it to, the
    // caller's `dec` would free `p`, so it stops the run instead.
    assert!(p != more);
    // SAFETY: the caller's guarantee; `p` and `more` are distinct, so the guard on `p` and the
    // slice or guard on `more` never alias.
    unsafe {
        if (*more).rc == 1 {
            let mut moved = core::mem::take(&mut *obj::list_mut(more));
            obj::list_mut(p).append(&mut moved);
            return;
        }
        let src = elems(more);
        obj::list_mut(p).extend_from_slice(src);
        if t.is_ptr(elem(t, p)) {
            for &v in src {
                // A pointer slot holds a live object.
                obj::inc(from_slot(v));
            }
        }
    }
}

/// An empty map of descriptor `desc`, a `Map` or a `HashMap`.
pub fn map_new(t: &Table, desc: u32) -> *mut Header {
    match t.desc(desc) {
        Desc::HashMap { key, .. } if obj::key_slots(t, key).is_some() => obj::new_rec_hash_map(desc, RecHashMap::new()),
        Desc::HashMap { .. } => obj::new_hash_map(desc, HashMap::new()),
        _ => obj::new_map(desc, Map::new()),
    }
}

/// # Safety
/// `p` is a map.
pub unsafe fn map_len(t: &Table, p: *mut Header) -> i64 {
    // SAFETY: the caller's guarantee.
    unsafe {
        match kv(t, p).2 {
            true => hash_map(p).len() as i64,
            false => map(p).len() as i64,
        }
    }
}

/// `m.keys()` as a `List` of descriptor `list_desc`, in key order (a `Map`) or insertion order
/// (a `HashMap`). A `Str` key's object is shared, not copied (P19).
///
/// # Safety
/// `p` is a map, and `list_desc` is the list of its key type.
pub unsafe fn map_keys(t: &Table, p: *mut Header, list_desc: u32) -> *mut Header {
    // A struct-key map has `rec_map_keys` (L67b).
    // SAFETY: `p` is live.
    assert!(matches!(unsafe { kv(t, p) }.0, desc::INT | desc::STR));
    let slot = |k: &Key| match k {
        Key::Int(n) => *n as u64,
        Key::Str(s) => {
            // SAFETY: the map keeps the object alive; the list holds a new reference.
            unsafe { obj::inc(s.object()) };
            to_slot(s.object())
        }
    };
    // SAFETY: the caller's guarantee.
    let keys = unsafe {
        match kv(t, p).2 {
            true => hash_map(p).keys().map(slot).collect(),
            false => map(p).keys().map(slot).collect(),
        }
    };
    debug_assert!(matches!(t.desc(list_desc), Desc::List { .. }));
    obj::new_list(list_desc, keys)
}

/// `m.get(k)` as an `Option<V>` object of descriptor `option_desc` (variant 0 `None`, 1
/// `Some`). `k` is an `Int` or a `Str` pointer, read not consumed. `Some` holds a new reference;
/// `none` as `obj::option`'s.
///
/// # Safety
/// `p` is a map; `k` is a key of its key type; `option_desc` is `Option` of its value type;
/// `none` is null or a `None` of it.
pub unsafe fn map_get(t: &Table, p: *mut Header, k: u64, option_desc: u32, none: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, option_desc, none, map_lookup(t, p, k)) }
}

/// `m.get(k)`'s value, a new reference, without the `Option` object (C8c1); `k` as `map_get`'s.
///
/// # Safety
/// `p` is a map; `k` is a key of its key type.
pub unsafe fn map_lookup(t: &Table, p: *mut Header, k: u64) -> Option<u64> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (key, value, hashed) = kv(t, p);
        let k = probe(key, k);
        let v = match hashed {
            true => hash_map(p).get(&k).copied(),
            false => {
                // Remember the entry for an `insert` of the same key (`MapBody::last`).
                let b = map_body(p);
                let e = b.map.get_key_value(&*k);
                b.last = e.map(|(k, v)| (NonNull::from(k), NonNull::from(v)));
                e.map(|(_, v)| v.get())
            }
        };
        v.map(|v| share(t, value, v))
    }
}

/// `xs.contains(v)`: `==` with each element. `v` is borrowed. A scalar, `Str` or `Bytes`
/// element is compared in the loop, with no call to `eq` per element; any other shares one
/// worklist across the elements (P14).
///
/// # Safety
/// `p` is a `List`; `v` a slot value of its element type.
pub unsafe fn list_contains(t: &Table, p: *mut Header, v: u64) -> bool {
    // SAFETY: the caller's guarantee; a `List<Str>` or `List<Bytes>` holds live objects.
    unsafe {
        let (d, xs) = (elem(t, p), elems(p));
        match t.desc(d) {
            Desc::Float => xs.iter().any(|&x| f64::from_bits(x) == f64::from_bits(v)),
            Desc::Str | Desc::Bytes => text::any_eq(xs, bytes(from_slot(v))),
            _ if !t.is_ptr(d) => xs.contains(&v),
            _ => {
                let mut work = Vec::new();
                xs.iter().any(|&x| eq_in(t, &mut work, d, x, v))
            }
        }
    }
}

/// `xs.sort()` on a unique `List<Int>` (signed) or `List<Str>` (by bytes); stable, as the
/// interpreter's `sort_by`.
///
/// # Safety
/// `p` is a unique `List<Int>` or `List<Str>`.
pub unsafe fn list_sort(t: &Table, p: *mut Header) {
    // SAFETY: the caller's guarantee; a `List<Str>` holds live `Str`s.
    unsafe {
        match elem(t, p) {
            desc::INT => elems_mut(p).sort_by_key(|&v| v as i64),
            desc::STR => elems_mut(p).sort_by(|&a, &b| text::bytes_cmp(bytes(from_slot(a)), bytes(from_slot(b)))),
            d => panic!("sort of a List of descriptor {d}"),
        }
    }
}

/// `xs.sort_by_key(f)` on a unique list, given `keys`, the list of `f`'s results (`Int` or
/// `Str`) in element order: the elements stably in key order (lang/src/sort.rs, as the
/// interpreter).
///
/// # Safety
/// `p` is a unique `List`; `keys` a `List<Int>` or `List<Str>` of the same length.
pub unsafe fn list_sort_by_key(t: &Table, p: *mut Header, keys: *mut Header) {
    // SAFETY: the caller's guarantee; a `List<Str>` holds live `Str`s.
    unsafe {
        let ks = elems(keys);
        let order = match elem(t, keys) {
            desc::INT => crate::sort::sort_by(ks.len(), |a, b| Ok::<_, ()>((ks[a] as i64) < (ks[b] as i64))),
            desc::STR => crate::sort::sort_by(ks.len(), |a, b| {
                let (x, y) = (bytes(from_slot(ks[a])), bytes(from_slot(ks[b])));
                Ok(text::bytes_cmp(x, y).is_lt())
            }),
            d => panic!("sort_by_key with keys of descriptor {d}"),
        };
        list_permute(p, &order.expect("keys compare"));
    }
}

/// Reorders unique list `p` so that position `k` holds what was at `order[k]`, a permutation.
///
/// # Safety
/// `p` is a unique `List` of `order.len()` elements.
pub unsafe fn list_permute(p: *mut Header, order: &[u32]) {
    // SAFETY: the caller's guarantee.
    let l = unsafe { elems_mut(p) };
    assert_eq!(l.len(), order.len(), "a permutation of the list");
    let sorted: Vec<u64> = order.iter().map(|&i| l[i as usize]).collect();
    l.copy_from_slice(&sorted);
}

/// `xs.reverse()` on a unique list.
///
/// # Safety
/// `p` is a unique `List`.
pub unsafe fn list_reverse(p: *mut Header) {
    // SAFETY: the caller's guarantee.
    unsafe { elems_mut(p) }.reverse();
}

/// `xs.slice(a, b)`: elements `a..b` as a new list of `p`'s descriptor, each shared; `None`
/// unless `0 <= a <= b <= len`.
///
/// # Safety
/// `p` is a `List`.
pub unsafe fn list_slice(t: &Table, p: *mut Header, a: i64, b: i64) -> Option<*mut Header> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let l = elems(p);
        let (x, y) = (usize::try_from(a).ok()?, usize::try_from(b).ok()?);
        if x > y || y > l.len() {
            return None;
        }
        let d = elem(t, p);
        let part = l[x..y].iter().map(|&v| share(t, d, v)).collect();
        Some(obj::new_list((*p).desc, part))
    }
}

/// `xs.repeat(n)` (L64): a new list of `p`'s descriptor, its elements `n` times in order, each
/// copy shared. The slots are copied in doubling blocks, a few `memory.copy`s (charged a fuel a
/// byte, 8 a slot), where a loop a slot costs more: Wasm offsets are not folded into its loads.
///
/// # Safety
/// `p` is a `List`.
pub unsafe fn list_repeat(t: &Table, p: *mut Header, n: i64) -> Result<*mut Header, crate::conv::RepeatErr> {
    // SAFETY: the caller's guarantee.
    unsafe {
        let src = elems(p);
        let len = crate::conv::list_repeat_len(src.len(), n)?;
        let mut out: Vec<u64> = Vec::with_capacity(len);
        if len > 0 {
            out.extend_from_slice(src);
            while out.len() < len {
                out.extend_from_within(..out.len().min(len - out.len()));
            }
            if t.is_ptr(elem(t, p)) {
                // `src`'s own references are the list's; every copy holds a new one.
                for &v in &out {
                    obj::inc(from_slot(v));
                }
            }
        }
        Ok(obj::new_list((*p).desc, out))
    }
}

/// `xs.join(sep)` on a `List<Str>`: a new `Str`.
///
/// # Safety
/// `p` is a `List<Str>`, `sep` a `Str`.
pub unsafe fn list_join(p: *mut Header, sep: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (l, sep) = (elems(p), bytes(sep));
        let parts = l.iter().map(|&v| bytes(from_slot(v)).len()).sum::<usize>();
        let mut out = Vec::with_capacity(parts + sep.len() * l.len().saturating_sub(1));
        for (i, &v) in l.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(sep);
            }
            out.extend_from_slice(bytes(from_slot(v)));
        }
        obj::new_bytes(desc::STR, &out)
    }
}

/// `xs.pop()` on a unique list, as an `Option<T>` of descriptor `option_desc`: the last
/// element moves into the `Some` (its reference is the `Some`'s now). `none` as `obj::option`'s.
///
/// # Safety
/// `p` is a unique `List`; `option_desc` is `Option` of its element type; `none` is null or a
/// `None` of it.
pub unsafe fn list_pop(t: &Table, p: *mut Header, option_desc: u32, none: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, option_desc, none, obj::list_mut(p).pop()) }
}

/// The payload of `Option` or `Result` object `p`, shared, if it is variant `v`.
///
/// # Safety
/// `p` is an `Option` or `Result`.
unsafe fn payload_if(t: &Table, p: *mut Header, v: u32) -> Option<u64> {
    // SAFETY: the caller's guarantee; each variant of these has one slot or none.
    unsafe {
        if *field::<u32>(p, BODY) != v {
            return None;
        }
        let (_, ds) = obj::record(t, p);
        Some(share(t, ds[0], *obj::slot(t, p, 0)))
    }
}

/// `r.ok()` (`v` 0) or `r.err()` (`v` 1) as an `Option` of descriptor `option_desc`, holding a
/// new reference to the payload; `none` as `obj::option`'s.
///
/// # Safety
/// `r` is a `Result`; `option_desc` is `Option` of the chosen variant's payload type; `none` is
/// null or a `None` of it.
pub unsafe fn result_variant(t: &Table, r: *mut Header, v: u32, option_desc: u32, none: *mut Header) -> *mut Header {
    // SAFETY: the caller's guarantee.
    unsafe { obj::option(t, option_desc, none, payload_if(t, r, v)) }
}

/// `o.ok_or(e)` as a `Result` of descriptor `result_desc`: `Ok` with a new reference to `o`'s
/// payload, or `Err` with a new reference to `e`, which is borrowed.
///
/// # Safety
/// `o` is an `Option`; `result_desc` is `Result` of its payload type and `e`'s type, a slot
/// value of which `e` is.
pub unsafe fn option_ok_or(t: &Table, o: *mut Header, e: u64, result_desc: u32) -> *mut Header {
    // SAFETY: the caller's guarantee; each variant of a `Result` has one slot.
    unsafe {
        let (v, x) = match payload_if(t, o, 1) {
            Some(x) => (0, x),
            None => (1, e),
        };
        let r = obj::alloc(t, result_desc, v);
        let (_, ds) = obj::record(t, r);
        *obj::slot(t, r, 0) = if v == 1 { share(t, ds[0], x) } else { x };
        r
    }
}

/// `m.insert(k, v)` on a unique map. The map owns `v`; an existing value is replaced and
/// dec'd. `k` is an `Int` or a `Str` pointer, read not consumed.
///
/// # Safety
/// `p` is a unique map; `k` is a key of its key type.
pub unsafe fn map_insert(t: &Table, p: *mut Header, k: u64, v: u64) {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (key, value, hashed) = kv(t, p);
        if hashed {
            // One search; the entry the last `get` found first (hmap.rs). A key already present
            // is found by a probe and kept.
            if let Some(old) = hash_map(p).insert_with(&probe(key, k), || key_of(key, k), v) {
                release(t, value, old);
            }
            return;
        }
        let b = map_body(p);
        // The entry the last `get` found, if it is this key: `last` is set only while it points
        // into `b.map`, and replacing a value through its `Cell` changes nothing else, so it
        // stays set.
        if let Some((lk, lv)) = b.last {
            if *lk.as_ref() == *probe(key, k) {
                release(t, value, lv.as_ref().replace(v));
                return;
            }
        }
        b.last = None;
        // One search (P9, P19): a key costs no copy to make (a `Str` key is a reference), so it
        // is made first; a key already present keeps its own, and the new one is dropped.
        if let Some(old) = b.map.insert(key_of(key, k), Cell::new(v)) {
            release(t, value, old.into_inner());
        }
    }
}

/// `m.remove(k)` on a unique map; an absent key does nothing.
///
/// # Safety
/// `p` is a unique map; `k` is a key of its key type.
pub unsafe fn map_remove(t: &Table, p: *mut Header, k: u64) {
    // SAFETY: the caller's guarantee.
    unsafe {
        let (key, value, hashed) = kv(t, p);
        let old = match hashed {
            true => hash_map(p).remove(&probe(key, k)),
            false => {
                let b = map_body(p);
                b.last = None;
                b.map.remove(&probe(key, k)).map(Cell::into_inner)
            }
        };
        if let Some(old) = old {
            release(t, value, old);
        }
    }
}

/// The table of `HashMap` `p`, whose keys are structs (L67), and the key struct's slot
/// descriptors. Any other map is a panic, which is a trap: its keys have the `map_` functions,
/// which test nothing for struct keys (L67b).
///
/// # Safety
/// `p` is a map, live for `'a`.
unsafe fn rec_map<'a, 't>(t: &Table<'t>, p: *mut Header) -> (&'a mut RecHashMap, &'t [u32], u32) {
    // SAFETY: the caller's guarantee; a `HashMap` of struct keys holds a `RecHashMap` at BODY
    // (`map_new`).
    unsafe {
        let (key, value, hashed) = kv(t, p);
        let slots = obj::key_slots(t, key).filter(|_| hashed);
        (&mut *field(p, BODY), slots.expect("a HashMap with struct keys"), value)
    }
}

/// `map_len` of a `HashMap` with struct keys.
///
/// # Safety
/// `p` is a map.
pub unsafe fn rec_map_len(t: &Table, p: *mut Header) -> i64 {
    // SAFETY: the caller's guarantee.
    unsafe { rec_map(t, p).0.len() as i64 }
}

/// `map_keys` of a `HashMap` with struct keys: each key's struct, shared.
///
/// # Safety
/// `p` is a map, and `list_desc` is the list of its key type.
pub unsafe fn rec_map_keys(t: &Table, p: *mut Header, list_desc: u32) -> *mut Header {
    let shared = |k: &RecKey| {
        // SAFETY: the map keeps the struct alive; the list holds a new reference.
        unsafe { obj::inc(k.object()) };
        to_slot(k.object())
    };
    // SAFETY: the caller's guarantee.
    let keys = unsafe { rec_map(t, p).0.keys().map(shared).collect() };
    debug_assert!(matches!(t.desc(list_desc), Desc::List { .. }));
    obj::new_list(list_desc, keys)
}

/// `map_lookup` of a `HashMap` with struct keys; `k` is a struct, read not consumed.
///
/// # Safety
/// `p` is a map; `k` is a key of its key type.
pub unsafe fn rec_map_lookup(t: &Table, p: *mut Header, k: u64) -> Option<u64> {
    // SAFETY: the caller's guarantee; `k` outlives the probe.
    unsafe {
        let (m, slots, value) = rec_map(t, p);
        let v = m.get(&RecKey::probe(from_slot(k), slots)).copied();
        v.map(|v| share(t, value, v))
    }
}

/// `map_insert` of a `HashMap` with struct keys: a new key shares `k`'s struct.
///
/// # Safety
/// `p` is a unique map; `k` is a key of its key type.
pub unsafe fn rec_map_insert(t: &Table, p: *mut Header, k: u64, v: u64) {
    // SAFETY: the caller's guarantee; `k` outlives the probe.
    unsafe {
        let (m, slots, value) = rec_map(t, p);
        let s = from_slot(k);
        if let Some(old) = m.insert_with(&RecKey::probe(s, slots), || RecKey::shared(s, slots), v) {
            release(t, value, old);
        }
    }
}

/// `map_remove` of a `HashMap` with struct keys.
///
/// # Safety
/// `p` is a unique map; `k` is a key of its key type.
pub unsafe fn rec_map_remove(t: &Table, p: *mut Header, k: u64) {
    // SAFETY: the caller's guarantee; `k` outlives the probe.
    unsafe {
        let (m, slots, value) = rec_map(t, p);
        if let Some(old) = m.remove(&RecKey::probe(from_slot(k), slots)) {
            release(t, value, old);
        }
    }
}

/// Structural `==` of two values of descriptor `d`, as slot values. A worklist, not recursion,
/// so a deep value costs heap, not stack.
///
/// # Safety
/// `a` and `b` are slot values of descriptor `d`.
pub unsafe fn eq(t: &Table, d: u32, a: u64, b: u64) -> bool {
    // SAFETY: the caller's guarantee.
    unsafe { eq_in(t, &mut Vec::new(), d, a, b) }
}

/// `eq` with the worklist `work`, whose contents are dropped first and whose room is kept.
///
/// # Safety
/// As `eq`.
unsafe fn eq_in(t: &Table, work: &mut Vec<(u32, u64, u64)>, d: u32, a: u64, b: u64) -> bool {
    work.clear();
    // The first pair outside the list: a `Str` or scalar needs no more, so `==` on one
    // allocates nothing (P9).
    // SAFETY: the caller's guarantee.
    if !unsafe { eq_one(t, work, d, a, b) } {
        return false;
    }
    while let Some((d, a, b)) = work.pop() {
        // SAFETY: each pair is slot values of its descriptor, by the caller and by induction.
        if !unsafe { eq_one(t, work, d, a, b) } {
            return false;
        }
    }
    true
}

/// Compares one pair, pushing the pairs its equality also needs.
unsafe fn eq_one(t: &Table, work: &mut Vec<(u32, u64, u64)>, d: u32, a: u64, b: u64) -> bool {
    let desc = t.desc(d);
    // Equal bits are equal values except for a `Float` (`NaN != NaN`; `-0.0 == 0.0`) and for one
    // object compared with itself, which may hold a NaN, as the interpreter's `Rc` does not
    // assume.
    if desc == Desc::Float {
        return f64::from_bits(a) == f64::from_bits(b);
    }
    // Scalars compare as their 64 bits: `from_slot` would truncate an `Int` to 32 on wasm32.
    if !t.is_ptr(d) {
        return a == b;
    }
    // SAFETY: `a` and `b` are live objects of `desc`.
    unsafe {
        let (a, b) = (from_slot(a), from_slot(b));
        match desc {
            Desc::Unit | Desc::Int | Desc::Bool | Desc::Float => unreachable!("a scalar"),
            Desc::Str | Desc::Bytes => a == b || text::bytes_eq(bytes(a), bytes(b)),
            // Shared references: `a` and `b` may be one object.
            Desc::List { elem } => {
                let (x, y) = (elems(a), elems(b));
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()).map(|(&x, &y)| (elem, x, y)));
                    true
                }
            }
            Desc::Map { value, .. } => {
                let (x, y) = (&*field::<Map>(a, BODY), &*field::<Map>(b, BODY));
                x.len() == y.len()
                    && x.iter().zip(y.iter()).all(|((kx, vx), (ky, vy))| {
                        work.push((value, vx.get(), vy.get()));
                        kx == ky
                    })
            }
            // The same keys, in any order, with equal values.
            Desc::HashMap { key, value } => {
                let mut pairs = |vx: &u64, vy: Option<&u64>| match vy {
                    Some(vy) => {
                        work.push((value, *vx, *vy));
                        true
                    }
                    None => false,
                };
                // Shared references: `a` and `b` may be one object.
                match obj::key_slots(t, key) {
                    None => {
                        let (x, y) = (&*field::<HashMap>(a, BODY), &*field::<HashMap>(b, BODY));
                        x.len() == y.len() && x.iter().all(|(k, vx)| pairs(vx, y.get(k)))
                    }
                    Some(_) => {
                        let (x, y) = (&*field::<RecHashMap>(a, BODY), &*field::<RecHashMap>(b, BODY));
                        x.len() == y.len() && x.iter().all(|(k, vx)| pairs(vx, y.get(k)))
                    }
                }
            }
            Desc::Record { slots, .. } => {
                for (i, &s) in t.slots(slots).iter().enumerate() {
                    work.push((s, *obj::slot(t, a, i), *obj::slot(t, b, i)));
                }
                true
            }
            Desc::Enum { variants, .. } => {
                let v = *field::<u32>(a, BODY);
                if v != *field::<u32>(b, BODY) {
                    return false;
                }
                for (i, &s) in t.slots(t.variant(variants, v).slots).iter().enumerate() {
                    work.push((s, *obj::slot(t, a, i), *obj::slot(t, b, i)));
                }
                true
            }
            Desc::Fn { .. } => panic!("functions have no equality"),
        }
    }
}
