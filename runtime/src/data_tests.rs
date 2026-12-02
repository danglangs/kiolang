//! `data::decode` against the interpreter's values (P18): a `Json` value, an enum holding every
//! scalar, lists and maps, written by `lang::prop::encode` and read back here, encodes as the
//! interpreter's does; text that holds no value panics (a trap) without reading out of bounds;
//! nothing leaks.

use crate::json_tests::{JSON, T};
use crate::obj::{self, from_slot};
use crate::tests::lock;
use crate::{data, json};
use alloc::string::String;
use alloc::vec::Vec;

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
