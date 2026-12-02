//! `data::decode` against the interpreter's values (P18): a `Json` value, an enum holding every
//! scalar, lists and maps, written by `lang::prop::encode` and read back here, encodes as the
//! interpreter's does; text that holds no value panics (a trap) without reading out of bounds;
//! nothing leaks; a cyclic text traps at the depth bound with room reserved once (P20 review F1).

use crate::json_tests::{JSON, T};
use crate::obj::{self, from_slot};
use crate::tests::lock;
use crate::{data, json};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use core::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::alloc::{GlobalAlloc, Layout, System};

/// `src`'s JSON written as a case and decoded by the runtime, encoded again.
fn round_trip(src: &str) -> (String, String) {
    let v = lang::json::parse(src, lang::ir::EnumId(0)).unwrap();
    let text = lang::prop::encode(core::slice::from_ref(&v));
    let j = from_slot(data::decode(&T, JSON, text.as_bytes(), 0));
    // SAFETY: `j` is the new `Json`.
    let e = unsafe { json::encode(j) };
    // SAFETY: `e` is a new `Str`, `j` owned here.
    let got = unsafe { String::from_utf8(obj::bytes(e).to_vec()).unwrap() };
    unsafe {
        obj::dec(&T, e);
        obj::dec(&T, j);
    }
    (got, lang::json::encode(&v))
}

#[test]
fn decodes_as_the_interpreter() {
    let _l = lock();
    let before = obj::live();
    for src in [
        "null",
        "true",
        "-9223372036854775808",
        "9223372036854775807",
        "2.5e300",
        "-0.0",
        "\"h\\u00e9llo \\ud83d\\ude00 \\\"q\\\"\"",
        "[]",
        "{}",
        "[1, [2, [3, []]], {\"a\": {\"b\": null}}, false, 0.1]",
        "{\"z\": 1, \"a\": [true, \"x\"], \"\": -1}",
    ] {
        let (got, want) = round_trip(src);
        assert_eq!(got, want, "{src}");
    }
    assert_eq!(obj::live(), before);
}

#[test]
fn depth_bound_is_the_hosts() {
    assert_eq!(data::MAX_DEPTH, lang::init::MAX_DEPTH);
}

/// Objects already built when a decode panics are not freed: a panic is a trap, which ends the
/// instance and its memory with it.
#[test]
fn text_without_a_value_traps() {
    let _l = lock();
    let v = lang::json::parse("{\"k\": [1, \"\u{e9}t\u{e9}\", 2.5]}", lang::ir::EnumId(0)).unwrap();
    let text = lang::prop::encode(core::slice::from_ref(&v));
    let b = text.as_bytes();
    let mut bad: Vec<Vec<u8>> = (0..b.len()).map(|n| b[..n].to_vec()).collect();
    // A `Str` cut inside a character: its length one less.
    let at = text.find("\u{e9}t").unwrap();
    let mut cut = b.to_vec();
    cut[at - 10] -= 1;
    bad.push(cut);
    // The value's slot pointing past the end.
    let mut tag = b.to_vec();
    tag[..10].copy_from_slice(&[0x7f; 10]);
    bad.push(tag);
    for t in bad {
        let r = std::panic::catch_unwind(|| data::decode(&T, JSON, &t, 0));
        assert!(r.is_err(), "{t:?}");
    }
}

/// Bytes allocated on the measuring thread since `peak_from_now`, and their most. Only that
/// thread counts: tests running in parallel allocate through the same allocator.
struct Counting;
static IN_USE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
std::thread_local!(static MEASURED: Cell<bool> = const { Cell::new(false) });

fn measured() -> bool {
    MEASURED.try_with(Cell::get).unwrap_or(false)
}

// SAFETY: `System`'s, counting the bytes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if measured() {
            let n = IN_USE.fetch_add(l.size() as isize, Relaxed) + l.size() as isize;
            PEAK.fetch_max(n, Relaxed);
        }
        // SAFETY: the caller's contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if measured() {
            IN_USE.fetch_sub(l.size() as isize, Relaxed);
        }
        // SAFETY: the caller's contract.
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Start counting this thread's allocations from zero; the peak counts from here.
fn peak_from_now() -> isize {
    IN_USE.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    MEASURED.with(|m| m.set(true));
    0
}

/// `n` in the layout's `W` bytes.
fn word(n: u64) -> [u8; 10] {
    core::array::from_fn(|k| (n >> (7 * k)) as u8 & 0x7f)
}

/// P20 review F1: a text whose long list's elements each point back at the list's own `Json`
/// opens 1,000 containers before the depth bound; the lists open meanwhile reserve room for no
/// more slots than the text holds in all (80 MB on a 200 KB text when each reserved its own),
/// so the trap is the depth bound's, not memory's.
#[test]
fn a_cyclic_text_reserves_room_once() {
    let _l = lock();
    let n = 20_000u64;
    // The root slot -> `Json::Arr` at 10 -> its list at 30, whose every element -> 10.
    let mut b = Vec::new();
    for w in [10, u64::from(json::ARR), 30, n] {
        b.extend_from_slice(&word(w));
    }
    for _ in 0..n {
        b.extend_from_slice(&word(10));
    }
    let base = peak_from_now();
    let r = std::panic::catch_unwind(|| data::decode(&T, JSON, &b, 0));
    let peak = (PEAK.load(Relaxed) - base) as usize;
    MEASURED.with(|m| m.set(false));
    let err = r.expect_err("a cyclic text traps");
    let msg = err.downcast_ref::<&str>().copied().unwrap_or_default();
    assert_eq!(msg, "a value nests too deep");
    assert!(peak < 4 * b.len(), "{peak} bytes for a {}-byte text", b.len());
}
