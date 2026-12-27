//! The functions generated code calls. A pointer is a `u32` address in linear memory, 0 for
//! none; an `Int` or a slot value is an `i64`; a `Bool` is returned as 0 or 1. Each function
//! keeps `obj`'s contract if its arguments do, which codegen guarantees.
//!
//! The descriptor table is data codegen emits: a `RawTable` of five (address, length) pairs,
//! registered once with `rt_init` before any other call.
//!
//! Errors: a function that can fail takes the error site as its last argument and on failure
//! calls `rt_trap(site, a, b)` with the values the site's message needs, so it never returns an
//! error and codegen emits no check. Each such function has one kind of error.

use crate::desc::{RawTable, Table};
use crate::entry::{rt_trap, trap3, trap_texts, trap_texts_with};
use crate::obj::{self, Header};
use crate::{coll, conv, data, desc, display, float, json, text};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

/// The table, with its plans (C8b7), as the first `rt_init` read it; `descs` is empty before.
struct Registered(UnsafeCell<Table<'static>>);

// SAFETY: wasm32-unknown-unknown has one thread, and the runtime starts none.
unsafe impl Sync for Registered {}

static TABLE: Registered = Registered(UnsafeCell::new(Table {
    descs: &[],
    slots: &[],
    fields: &[],
    variants: &[],
    names: &[],
    plans: &[],
}));

/// The table, by reference: a runtime call reads only the parts it uses.
pub(crate) fn table() -> &'static Table<'static> {
    let t = registered();
    assert!(!t.descs.is_empty(), "rt_init was not called");
    t
}

fn registered() -> &'static Table<'static> {
    // SAFETY: written only by `rt_init`, the first runtime call, which holds no reference to
    // it meanwhile.
    unsafe { &*TABLE.0.get() }
}

/// The payload of the last `_u` operation's `Option` result (C8c1), which generated code reads
/// after the call.
struct Scratch(UnsafeCell<u64>);

// SAFETY: one thread, as `Registered`.
unsafe impl Sync for Scratch {}

static SCRATCH: Scratch = Scratch(UnsafeCell::new(0));

/// The address of the 8-byte word the `_u` operations write an `Option`'s payload to. Codegen
/// reads it from this body, which must stay a single `i32.const`.
#[no_mangle]
pub extern "C" fn rt_scratch() -> u32 {
    SCRATCH.0.get().expose_provenance() as u32
}

/// The contract state generated code keeps in two words (C30, docs/codegen.md "Contracts"):
/// the site of the call entering a contracted function, with `CONTRACT_DISCARD` set when the
/// call is written in the property's own body; and the site + 1 of the clause being evaluated,
/// or 0. `rt_trap` reads the second: a stop inside a clause is reported at the clause.
struct ContractState(UnsafeCell<[u32; 2]>);

// SAFETY: one thread, as `Registered`.
unsafe impl Sync for ContractState {}

static CONTRACT: ContractState = ContractState(UnsafeCell::new([0, 0]));

/// Set in the call-site word by a call written in the property's own body: a false `requires`
/// there discards the case.
pub const CONTRACT_DISCARD: u32 = 1 << 31;

/// The address of the contract state. Codegen reads it from this body, which must stay a single
/// `i32.const`.
#[no_mangle]
pub extern "C" fn rt_contract_state() -> u32 {
    CONTRACT.0.get().expose_provenance() as u32
}

/// The clause being evaluated, as its site + 1; 0 outside a clause.
pub(crate) fn clause() -> u32 {
    // SAFETY: one thread; generated code writes the word between runtime calls.
    unsafe { (*CONTRACT.0.get())[1] }
}

/// What a violation adds to its header: an invariant's iteration, then the values it shows,
/// `\n  <name> = <value>` each, until `rt_contract_fail` sends them.
struct Shown(UnsafeCell<Vec<u8>>);

// SAFETY: one thread, as `Registered`.
unsafe impl Sync for Shown {}

static SHOWN: Shown = Shown(UnsafeCell::new(Vec::new()));

/// A value a contract violation shows (C30): the path `name` (a `Str`) and its value `slot` of
/// descriptor `desc`, as `assert_eq` shows one, clipped; kept for the `rt_contract_fail` that
/// follows.
#[no_mangle]
pub unsafe extern "C" fn rt_contract_shown(name: u32, desc: u32, slot: i64) {
    // SAFETY: the group's contract.
    let mut v = unsafe { display::debug(table(), desc, slot as u64) };
    display::clip(&mut v);
    // SAFETY: one thread; nothing else holds the buffer.
    let out = unsafe { &mut *SHOWN.0.get() };
    out.extend_from_slice(b"\n  ");
    // SAFETY: the group's contract.
    out.extend_from_slice(unsafe { obj::bytes(ptr(name)) });
    out.extend_from_slice(b" = ");
    out.extend_from_slice(&v);
}

/// Where a false loop invariant was checked (C33): `, on entry` when `k` is 0, else `, after
/// iteration K`, the end of the violation's first line. Generated code sends it before the shown
/// values.
#[no_mangle]
pub extern "C" fn rt_contract_iteration(k: i64) {
    // SAFETY: one thread; nothing else holds the buffer.
    let out = unsafe { &mut *SHOWN.0.get() };
    if k == 0 {
        out.extend_from_slice(b", on entry");
        return;
    }
    out.extend_from_slice(b", after iteration ");
    // `k` counts iterations: at least 1, so its digits from the last.
    let (mut digits, mut n) = ([0u8; 20], k.unsigned_abs());
    let mut i = digits.len();
    while n > 0 {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    out.extend_from_slice(&digits[i..]);
}

/// A contract clause found false: the run stops at `site` with `header` (a `Str`) and the shown
/// values. For a `requires`, `discard` is its discard site + 1: the stop is there, as
/// `assume(false)`, when the call was written in the property's own body (`CONTRACT_DISCARD`),
/// else the message carries the call site + 1 as `a`, which the host prints as `called from`.
#[no_mangle]
pub unsafe extern "C" fn rt_contract_fail(header: u32, site: u32, discard: u32) -> ! {
    // SAFETY: one thread; generated code wrote the word before the call that entered the function.
    let call = unsafe { (*CONTRACT.0.get())[0] };
    if discard != 0 && call & CONTRACT_DISCARD != 0 {
        rt_trap(discard - 1, 0, 0)
    }
    // SAFETY: the group's contract.
    let mut m = unsafe { obj::bytes(ptr(header)) }.to_vec();
    // SAFETY: one thread; `rt_contract_shown` is done with the buffer.
    m.extend_from_slice(unsafe { &*SHOWN.0.get() });
    let a = match discard {
        0 => 0,
        _ => i64::from(call & !CONTRACT_DISCARD) + 1,
    };
    trap_texts_with(site, &[&m], a)
}

/// An `Option` result unboxed (C8c1): 1 for `Some`, with the payload (owned, as the boxed
/// result's would be) in the scratch word; 0 for `None`, with 0 there.
fn unboxed(v: Option<u64>) -> u32 {
    // SAFETY: one thread; the word is written here and read by generated code after the call.
    unsafe { *SCRATCH.0.get() = v.unwrap_or(0) };
    v.is_some() as u32
}

pub(crate) fn ptr(a: u32) -> *mut Header {
    core::ptr::with_exposed_provenance_mut(a as usize)
}

pub(crate) fn addr(p: *mut Header) -> u32 {
    p.expose_provenance() as u32
}

/// # Safety
/// `table` is the address of a `RawTable` whose arrays are valid, aligned, never written, and
/// keep `desc`'s invariants. A later call does nothing.
#[no_mangle]
pub unsafe extern "C" fn rt_init(table: u32) {
    // SAFETY: the caller's guarantee; Wasm memory starts at address 0. No reference to
    // `TABLE` is held across the write. The plans are leaked: they live as long as the table.
    unsafe {
        if !registered().descs.is_empty() {
            return;
        }
        let mut t = RawTable::read(0, table);
        t.plans = Box::leak(obj::plans(&t).into_boxed_slice());
        *TABLE.0.get() = t;
    }
}

/// A struct, variant `variant` of an enum, or a closure calling table entry `variant`, with
/// count 1 and every slot 0.
#[no_mangle]
pub extern "C" fn rt_alloc(desc: u32, variant: u32) -> u32 {
    addr(obj::alloc(table(), desc, variant))
}

/// The address of the free lists' heads (heap.rs), for generated code's inline allocation
/// (C8b5). Codegen reads it from this body, which must stay a single `i32.const`.
#[no_mangle]
pub extern "C" fn rt_heap_lists() -> u32 {
    crate::heap::lists().expose_provenance() as u32
}

/// The address of the live-object count (obj.rs), which generated code's inline allocation
/// adds to. Codegen reads it from this body, as `rt_heap_lists`'s.
#[no_mangle]
pub extern "C" fn rt_live_count() -> u32 {
    obj::live_count().expose_provenance() as u32
}

/// # Safety
/// `obj`'s contract.
#[no_mangle]
pub unsafe extern "C" fn rt_inc(p: u32) {
    // SAFETY: the caller's guarantee.
    unsafe { obj::inc(checked(p)) }
}

/// # Safety
/// `obj`'s contract.
#[no_mangle]
pub unsafe extern "C" fn rt_dec(p: u32) {
    // SAFETY: the caller's guarantee.
    unsafe { obj::dec(table(), checked(p)) }
}

/// # Safety
/// `obj`'s contract, and `p` is not 0.
#[no_mangle]
pub unsafe extern "C" fn rt_unique(p: u32) -> u32 {
    // SAFETY: the caller's guarantee.
    unsafe { addr(obj::unique(table(), ptr(p))) }
}

/// Objects allocated and not yet freed: 0 at the end of a run that did not trap.
#[no_mangle]
pub extern "C" fn rt_live() -> u32 {
    obj::live() as u32
}

// Values and built-in methods. Every argument is borrowed: the caller still owns it and decs it
// after the call (docs/codegen.md, "Ownership"). Every pointer result is new (+1), as is a
// pointer slot result (`rt_list_get`, `rt_option_unwrap_or`). A `desc` argument is the
// descriptor of the result, for results the runtime cannot name itself.
//
// # Safety (every function in this group and the next)
// `obj`'s contract, and each pointer is of the type its name says.

/// `[]` of descriptor `desc`, with room for `cap` elements; `rt_list_push` fills it.
#[no_mangle]
pub extern "C" fn rt_list_new(desc: u32, cap: u32) -> u32 {
    addr(coll::list_new(desc, alloc::vec::Vec::with_capacity(cap as usize)))
}

/// `Map::new()` or `HashMap::new()`, by descriptor `desc`. Each `rt_map_` function takes
/// either kind.
#[no_mangle]
pub extern "C" fn rt_map_new(desc: u32) -> u32 {
    addr(coll::map_new(table(), desc))
}

/// `a == b` on values of descriptor `desc`.
#[no_mangle]
pub unsafe extern "C" fn rt_eq(desc: u32, a: i64, b: i64) -> bool {
    // SAFETY: the group's contract.
    unsafe { coll::eq(table(), desc, a as u64, b as u64) }
}

/// `assert(cond, msg)` whose `cond` was false: the run stops at `site`, showing `msg` clipped.
#[no_mangle]
pub unsafe extern "C" fn rt_assert_fail(msg: u32, site: u32) {
    // SAFETY: the group's contract.
    let mut m = unsafe { obj::bytes(ptr(msg)) }.to_vec();
    display::clip(&mut m);
    trap_texts(site, &[&m])
}

/// `assert_eq(a, b)` on values of descriptor `desc`: nothing if they are equal (as `rt_eq`),
/// else the run stops at `site`, showing both.
#[no_mangle]
pub unsafe extern "C" fn rt_assert_eq(desc: u32, a: i64, b: i64, site: u32) {
    let t = table();
    // SAFETY: the group's contract.
    unsafe {
        if coll::eq(t, desc, a as u64, b as u64) {
            return;
        }
        let (l, r) = (display::debug(t, desc, a as u64), display::debug(t, desc, b as u64));
        trap_texts(site, &[&l, &r])
    }
}

/// `r.unwrap()` (`msg` 0) or `r.expect(msg)` on an `Err` whose payload `e` has descriptor
/// `desc`: the run stops at `site`, showing `e` (after `msg`), as `lang::eval::unwrap_error`.
#[no_mangle]
pub unsafe extern "C" fn rt_unwrap_err(desc: u32, e: i64, msg: u32, site: u32) {
    // SAFETY: the group's contract.
    unsafe {
        let e = display::debug(table(), desc, e as u64);
        if msg == 0 {
            trap_texts(site, &[&e])
        }
        let mut m = obj::bytes(ptr(msg)).to_vec();
        display::clip(&mut m);
        trap_texts(site, &[&m, &e])
    }
}

/// `a == b` on two `Str`s or two `Bytes`: `rt_eq` without the descriptor lookup (P9).
#[no_mangle]
pub unsafe extern "C" fn rt_str_eq(a: u32, b: u32) -> bool {
    // SAFETY: the group's contract.
    let (x, y) = unsafe { (obj::bytes(ptr(a)), obj::bytes(ptr(b))) };
    // One character, as `chars()` gives, without `bytes_eq`'s word loop.
    match (x, y) {
        ([p], [q]) => p == q,
        _ => a == b || text::bytes_eq(x, y),
    }
}

/// `a.cmp(b)` on two `Str`s by bytes, as Rust's `str`: -1, 0 or 1.
#[no_mangle]
pub unsafe extern "C" fn rt_str_cmp(a: u32, b: u32) -> i32 {
    // SAFETY: the group's contract.
    unsafe { text::bytes_cmp(obj::bytes(ptr(a)), obj::bytes(ptr(b))) as i32 }
}

/// `a + b` on `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_concat(a: u32, b: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::concat(ptr(a), ptr(b))) }
}

/// `a + b` on `Str` for `a = a + b`: takes `a`'s reference, borrows `b`, and returns the
/// result, which is `a` itself grown in place if that was its only reference.
#[no_mangle]
pub unsafe extern "C" fn rt_str_append(a: u32, b: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::append(table(), ptr(a), ptr(b))) }
}

#[no_mangle]
pub extern "C" fn rt_int_to_str(n: i64) -> u32 {
    addr(text::int_to_str(n))
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_len(s: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe { text::len(ptr(s)) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_to_bytes(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_bytes(ptr(s))) }
}

/// `s.to_bytes()` taking `s`'s reference: `s` itself when that was its only one (C8c4).
#[no_mangle]
pub unsafe extern "C" fn rt_str_to_bytes_owned(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_bytes_owned(table(), ptr(s))) }
}

/// `desc` is `List<Str>`. Error: an empty separator; `a` and `b` are 0.
#[no_mangle]
pub unsafe extern "C" fn rt_str_split(desc: u32, s: u32, sep: u32, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::split(desc, ptr(s), ptr(sep)) } {
        Ok(p) => addr(p),
        Err(_) => rt_trap(site, 0, 0),
    }
}

/// `desc` is `List<Str>`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_lines(desc: u32, s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::lines(desc, ptr(s))) }
}

/// `desc` is `List<Bytes>`; an empty separator traps at `site`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_split(desc: u32, b: u32, sep: u32, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::bytes_split(desc, ptr(b), ptr(sep)) } {
        Ok(p) => addr(p),
        Err(_) => rt_trap(site, 0, 0),
    }
}

/// `desc` is `List<Bytes>`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_lines(desc: u32, b: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::bytes_lines(desc, ptr(b))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_str_lossy(b: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_str_lossy(ptr(b))) }
}

/// `desc` is `List<Str>`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_chars(desc: u32, s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::chars(desc, ptr(s))) }
}

/// Compiled `for c in s.chars()` (P9): the character starting at byte `i`. Traps unless `i` is
/// a character boundary before the end.
#[no_mangle]
pub unsafe extern "C" fn rt_str_char(s: u32, i: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::char_at(ptr(s), i as usize)) }
}

/// Compiled `for c in s.chars()` (P9): the pinned `Str` of ASCII byte 0; byte `b`'s is
/// `b * text::CHAR1` bytes after it.
#[no_mangle]
pub extern "C" fn rt_str_ascii() -> u32 {
    addr(text::ascii(0))
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_trim(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::trim(ptr(s))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_contains(s: u32, sub: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { text::contains(ptr(s), ptr(sub)) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_starts_with(s: u32, prefix: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { text::starts_with(ptr(s), ptr(prefix)) }
}

/// `desc` is `Option<Int>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_parse_int(desc: u32, none: u32, s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::parse_int(table(), desc, ptr(none), ptr(s))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_ends_with(s: u32, suffix: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { text::ends_with(ptr(s), ptr(suffix)) }
}

/// `desc` is `Option<Str>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_strip_prefix(desc: u32, none: u32, s: u32, p: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::strip_prefix(table(), desc, ptr(none), ptr(s), ptr(p))) }
}

/// `desc` is `Option<Str>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_strip_suffix(desc: u32, none: u32, s: u32, p: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::strip_suffix(table(), desc, ptr(none), ptr(s), ptr(p))) }
}

/// `desc` is `Option<Int>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_find(desc: u32, none: u32, s: u32, sub: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::find(table(), desc, ptr(none), ptr(s), ptr(sub))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_replace(s: u32, from: u32, to: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::replace(ptr(s), ptr(from), ptr(to))) }
}

/// `desc` is `Option<Float>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_parse_float(desc: u32, none: u32, s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::parse_float(table(), desc, ptr(none), ptr(s))) }
}

/// `s.slice(a, b)`. Errors: out of bounds at `site`, with `a`, `b` and the length as the
/// message's third value (`trap3`); not on a character boundary at `boundary`, with `a`, `b`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_slice(s: u32, a: i64, b: i64, site: u32, boundary: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe {
        match text::slice(ptr(s), a, b) {
            Ok(p) => addr(p),
            Err(text::Err::CharBoundary) => rt_trap(boundary, a, b),
            Err(_) => trap3(site, a, b, text::len(ptr(s))),
        }
    }
}

/// `v.slice(a, b)`. Error: out of bounds, with `a`, `b` and the length as the message's third
/// value (`trap3`).
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_slice(v: u32, a: i64, b: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe {
        match text::bytes_slice(ptr(v), a, b) {
            Ok(p) => addr(p),
            Err(_) => trap3(site, a, b, text::len(ptr(v))),
        }
    }
}

#[no_mangle]
pub extern "C" fn rt_float_to_str(x: f64) -> u32 {
    addr(text::float_to_str(x))
}

/// `desc` is `Option<Int>`; `none` is its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_float_to_int(desc: u32, none: u32, x: f64) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(float::to_int(table(), desc, ptr(none), x)) }
}

#[no_mangle]
pub extern "C" fn rt_float_rem(a: f64, b: f64) -> f64 {
    float::rem(a, b)
}

#[no_mangle]
pub extern "C" fn rt_float_round(x: f64) -> f64 {
    float::round(x)
}

#[no_mangle]
pub extern "C" fn rt_float_ln(x: f64) -> f64 {
    crate::fmath::ln(x)
}

#[no_mangle]
pub extern "C" fn rt_float_exp(x: f64) -> f64 {
    crate::fmath::exp(x)
}

#[no_mangle]
pub unsafe extern "C" fn rt_bytes_len(b: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe { text::len(ptr(b)) }
}

/// Error: invalid UTF-8; `a` and `b` are 0.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_str(b: u32, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::to_str(ptr(b)) } {
        Ok(p) => addr(p),
        Err(_) => rt_trap(site, 0, 0),
    }
}

/// `b.to_str()` taking `b`'s reference: `b` itself when that was its only one (C8c4). Error:
/// invalid UTF-8; `a` and `b` are 0.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_str_owned(b: u32, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::to_str_owned(table(), ptr(b)) } {
        Ok(p) => addr(p),
        Err(_) => rt_trap(site, 0, 0),
    }
}

/// `b[i]`. Error: out of bounds; `a` is `i`, `b` the length.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_get(b: u32, i: i64, site: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe {
        match text::index(ptr(b), i) {
            Ok(n) => n,
            Err(_) => rt_trap(site, i, text::len(ptr(b))),
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_list_len(l: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe { coll::list_len(ptr(l)) }
}

/// `l[i]`. Error: out of bounds; `a` is `i`, `b` the length.
#[no_mangle]
pub unsafe extern "C" fn rt_list_get(l: u32, i: i64, site: u32) -> i64 {
    // SAFETY: the group's contract.
    match unsafe { coll::list_get(table(), ptr(l), i) } {
        Ok(v) => v as i64,
        Err(e) => index_trap(site, e),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_map_len(m: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe { coll::map_len(table(), ptr(m)) }
}

/// `desc` is `List<K>`.
#[no_mangle]
pub unsafe extern "C" fn rt_map_keys(desc: u32, m: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::map_keys(table(), ptr(m), desc)) }
}

/// `desc` is `Option<V>`, `none` its pinned `None`; `k` is an `Int` or a `Str` pointer.
#[no_mangle]
pub unsafe extern "C" fn rt_map_get(desc: u32, none: u32, m: u32, k: i64) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::map_get(table(), ptr(m), k as u64, desc, ptr(none))) }
}

/// `l.contains(v)`; `v` is a slot value of the element type.
#[no_mangle]
pub unsafe extern "C" fn rt_list_contains(l: u32, v: i64) -> bool {
    // SAFETY: the group's contract.
    unsafe { coll::list_contains(table(), ptr(l), v as u64) }
}

/// `r.ok()`: `desc` is `Option<T>`, `none` its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_result_ok(desc: u32, none: u32, r: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::result_variant(table(), ptr(r), 0, desc, ptr(none))) }
}

/// `r.err()`: `desc` is `Option<E>`, `none` its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_result_err(desc: u32, none: u32, r: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::result_variant(table(), ptr(r), 1, desc, ptr(none))) }
}

/// `o.ok_or(e)`: `desc` is `Result<T, E>`; `e` is a slot value of `E`.
#[no_mangle]
pub unsafe extern "C" fn rt_option_ok_or(desc: u32, o: u32, e: i64) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::option_ok_or(table(), ptr(o), e as u64, desc)) }
}

/// `o.unwrap_or(d)` on an `Option`.
#[no_mangle]
pub unsafe extern "C" fn rt_option_unwrap_or(o: u32, d: i64) -> i64 {
    // SAFETY: the group's contract.
    unsafe { unwrap_or(o, 1, d) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_option_is_some(o: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { variant(o) == 1 }
}

#[no_mangle]
pub unsafe extern "C" fn rt_option_is_none(o: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { variant(o) == 0 }
}

/// `r.unwrap_or(d)` on a `Result`.
#[no_mangle]
pub unsafe extern "C" fn rt_result_unwrap_or(r: u32, d: i64) -> i64 {
    // SAFETY: the group's contract.
    unsafe { unwrap_or(r, 0, d) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_result_is_ok(r: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { variant(r) == 0 }
}

#[no_mangle]
pub unsafe extern "C" fn rt_result_is_err(r: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { variant(r) == 1 }
}

/// `text.decode_data(k)` (P18, runtime/src/data.rs): the value of descriptor `desc` whose slot
/// is slot `k` of the `Str` `text`, as a slot.
#[no_mangle]
pub unsafe extern "C" fn rt_decode(desc: u32, text: u32, k: i64) -> i64 {
    // SAFETY: the group's contract; `text` is a `Str`, which outlives the call.
    unsafe { data::decode(table(), desc, obj::bytes(ptr(text)), k as u64) as i64 }
}

// Built-in JSON (runtime/src/json.rs).

/// `s.parse_json()`: `desc` is `Result<Json, Str>`.
#[no_mangle]
pub unsafe extern "C" fn rt_json_parse(desc: u32, s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(json::parse(table(), desc, ptr(s))) }
}

/// `j.to_json()`.
#[no_mangle]
pub unsafe extern "C" fn rt_json_encode(j: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(json::encode(ptr(j))) }
}

/// `j.get(k)`: `desc` is `Option<Json>`, `none` its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_json_get(desc: u32, none: u32, j: u32, k: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(json::get(table(), desc, ptr(none), ptr(j), ptr(k))) }
}

/// `j.at(i)`: `desc` is `Option<Json>`, `none` its pinned `None`.
#[no_mangle]
pub unsafe extern "C" fn rt_json_at(desc: u32, none: u32, j: u32, i: i64) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(json::at(table(), desc, ptr(none), ptr(j), i)) }
}

/// The `as_*` accessors: `desc` is `Option` of the payload type, `none` its pinned `None`.
macro_rules! json_as {
    ($($name:ident: $variant:ident),*) => {$(
        #[no_mangle]
        pub unsafe extern "C" fn $name(desc: u32, none: u32, j: u32) -> u32 {
            // SAFETY: the group's contract.
            unsafe { addr(json::as_variant(table(), desc, ptr(none), ptr(j), json::$variant)) }
        }
    )*};
}

json_as!(
    rt_json_as_str: STR,
    rt_json_as_int: NUM,
    rt_json_as_float: FLOAT,
    rt_json_as_bool: BOOL,
    rt_json_as_list: ARR,
    rt_json_as_map: OBJ
);

// Mutating methods and place writes. The container is the place's own object, which the caller
// has made unique (`rt_unique`) and stored back; it is changed in place. A value argument is
// consumed: the container owns it, except when the call traps. A key is borrowed.

/// `l[i] = v`. Error: out of bounds; `a` is `i`, `b` the length.
#[no_mangle]
pub unsafe extern "C" fn rt_list_set(l: u32, i: i64, v: i64, site: u32) {
    // SAFETY: the group's contract.
    if let Err(e) = unsafe { coll::list_set(table(), ptr(l), i, v as u64) } {
        index_trap(site, e)
    }
}

/// The address of `l[i]`'s `u64` slot, which generated code reads and writes: to make a
/// container on a place's path unique and store it back, or for `l[i] += v`. Valid until `l`
/// next changes. Error: out of bounds; `a` is `i`, `b` the length.
#[no_mangle]
pub unsafe extern "C" fn rt_list_at(l: u32, i: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { coll::list_slot(ptr(l), i) } {
        Ok(p) => p.expose_provenance() as u32,
        Err(e) => index_trap(site, e),
    }
}

/// `l.push(v)`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_push(l: u32, v: i64) {
    // SAFETY: the group's contract.
    unsafe { coll::list_push(ptr(l), v as u64) }
}

/// `l.sort()` on a `List<Int>` or `List<Str>`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_sort(l: u32) {
    // SAFETY: the group's contract.
    unsafe { coll::list_sort(table(), ptr(l)) }
}

/// `l.pop()`: `desc` is `Option<T>`, `none` its pinned `None`. The element moves into the
/// `Some`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_pop(desc: u32, none: u32, l: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::list_pop(table(), ptr(l), desc, ptr(none))) }
}

/// `b.push(n)`: returns the `Bytes` to store back in the place, `b` or a larger copy (`b` then
/// freed). Error: `n` outside 0..=255; `a` is `n`, `b` 0.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_push(b: u32, n: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::push(table(), ptr(b), n) } {
        Ok(p) => addr(p),
        Err(_) => rt_trap(site, n, 0),
    }
}

/// `m.insert(k, v)`.
#[no_mangle]
pub unsafe extern "C" fn rt_map_insert(m: u32, k: i64, v: i64) {
    // SAFETY: the group's contract.
    unsafe { coll::map_insert(table(), ptr(m), k as u64, v as u64) }
}

/// `m.remove(k)`.
#[no_mangle]
pub unsafe extern "C" fn rt_map_remove(m: u32, k: i64) {
    // SAFETY: the group's contract.
    unsafe { coll::map_remove(table(), ptr(m), k as u64) }
}

// A `HashMap` with struct keys (L67b): codegen calls these for its `len`, `keys`, `get`,
// `insert` and `remove`, so the `rt_map_` operations test nothing for struct keys.

#[no_mangle]
pub unsafe extern "C" fn rt_rec_map_len(m: u32) -> i64 {
    // SAFETY: the group's contract.
    unsafe { coll::rec_map_len(table(), ptr(m)) }
}

/// `desc` is `List<K>`.
#[no_mangle]
pub unsafe extern "C" fn rt_rec_map_keys(desc: u32, m: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::rec_map_keys(table(), ptr(m), desc)) }
}

/// `m.get(k)`, unboxed as `rt_map_get_u`; `k` is a struct pointer.
#[no_mangle]
pub unsafe extern "C" fn rt_rec_map_get_u(m: u32, k: i64) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { coll::rec_map_lookup(table(), ptr(m), k as u64) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_rec_map_insert(m: u32, k: i64, v: i64) {
    // SAFETY: the group's contract.
    unsafe { coll::rec_map_insert(table(), ptr(m), k as u64, v as u64) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_rec_map_remove(m: u32, k: i64) {
    // SAFETY: the group's contract.
    unsafe { coll::rec_map_remove(table(), ptr(m), k as u64) }
}

// Unboxed `Option` results (C8c1): each `_u` operation is its boxed namesake without the
// `Option` object, returning the tag and leaving the payload in `rt_scratch`'s word, so a hit
// allocates nothing. The boxed exports stay. A `Json` receiver comes unboxed too, as its variant and
// payload, a valid `Json` borrowed for the call (C21).

/// `m.get(k)`; `k` is an `Int` or a `Str` pointer.
#[no_mangle]
pub unsafe extern "C" fn rt_map_get_u(m: u32, k: i64) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { coll::map_lookup(table(), ptr(m), k as u64) })
}

/// `l.pop()` on a unique list: the element moves into the payload.
#[no_mangle]
pub unsafe extern "C" fn rt_list_pop_u(l: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { obj::list_mut(ptr(l)) }.pop())
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_parse_int_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::parse_int_opt(ptr(s)) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_parse_float_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::parse_float_opt(ptr(s)) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_strip_prefix_u(s: u32, p: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::strip_prefix_opt(ptr(s), ptr(p)) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_strip_suffix_u(s: u32, p: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::strip_suffix_opt(ptr(s), ptr(p)) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_find_u(s: u32, sub: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::find_opt(ptr(s), ptr(sub)) })
}

/// `s.from_hex()`: the payload is a new `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_from_hex_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::from_hex_opt(ptr(s)) })
}

/// `s.rfind(sub)`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_rfind_u(s: u32, sub: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::rfind_opt(ptr(s), ptr(sub)) })
}

/// `b.find(n)`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_find_u(b: u32, n: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::bytes_find_opt(ptr(b), ptr(n)) })
}

/// `b.rfind(n)`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_rfind_u(b: u32, n: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::bytes_rfind_opt(ptr(b), ptr(n)) })
}

/// `b.try_to_str()`: the payload is a new `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_try_to_str_u(b: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::try_to_str_opt(ptr(b)) })
}

/// `s.url_decode()`: the payload is a new `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_url_decode_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::url_decode_opt(ptr(s), false) })
}

/// `s.form_decode()`: the payload is a new `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_form_decode_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { text::url_decode_opt(ptr(s), true) })
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_url_encode(s: u32) -> u32 {
    // SAFETY: the group's contract.
    addr(text::new_str(&conv::url_encode(unsafe { obj::bytes(ptr(s)) })))
}

/// `s.pad_start(width, fill)` (L31b). Errors: a `width` outside 0 to `STR_MAX` at `negative`, with it; an
/// empty `fill` at `empty`; a cut inside a character at `cut`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_pad_start(s: u32, width: i64, fill: u32, negative: u32, empty: u32, cut: u32) -> u32 {
    // SAFETY: the group's contract.
    let (s, fill) = unsafe { (obj::bytes(ptr(s)), obj::bytes(ptr(fill))) };
    match conv::pad_start(s, width, fill) {
        Ok(b) => addr(obj::new_bytes(desc::STR, &b)),
        Err(conv::PadErr::Width) => rt_trap(negative, width, 0),
        Err(conv::PadErr::Fill) => rt_trap(empty, 0, 0),
        Err(conv::PadErr::Cut) => rt_trap(cut, 0, 0),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_base64(b: u32) -> u32 {
    // SAFETY: the group's contract.
    addr(text::new_str(&conv::to_base64(unsafe { obj::bytes(ptr(b)) }, false)))
}

#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_base64url(b: u32) -> u32 {
    // SAFETY: the group's contract.
    addr(text::new_str(&conv::to_base64(unsafe { obj::bytes(ptr(b)) }, true)))
}

/// `s.from_base64()`: the payload is a new `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_from_base64_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    let b = conv::from_base64(unsafe { obj::bytes(ptr(s)) }, false);
    unboxed(b.map(|b| obj::to_slot(obj::new_bytes(desc::BYTES, &b))))
}

/// `s.from_base64url()`: the payload is a new `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_from_base64url_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    let b = conv::from_base64(unsafe { obj::bytes(ptr(s)) }, true);
    unboxed(b.map(|b| obj::to_slot(obj::new_bytes(desc::BYTES, &b))))
}

/// `resp.header(name)` on `resp.headers` (L35): the payload is a new `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_headers_get_u(lines: u32, name: u32) -> u32 {
    // SAFETY: the group's contract: `lines` is a `List<Str>`, `name` a `Str`.
    unsafe {
        let name = obj::bytes(ptr(name));
        let lines = obj::elems(ptr(lines)).iter();
        let v = lines
            .map(|&l| obj::bytes(obj::from_slot(l)))
            .find_map(|l| conv::header_value(l, name));
        unboxed(v.map(|v| obj::to_slot(obj::new_bytes(desc::STR, v))))
    }
}

/// `req.header(name)` from `req.header_names()` and `req.header_values()` (L35): the payload
/// is a new `Str`.
#[no_mangle]
pub unsafe extern "C" fn rt_incoming_header_u(name: u32, names: u32, values: u32) -> u32 {
    // SAFETY: the group's contract: `name` is a `Str`, `names` and `values` `List<Str>`s.
    unsafe {
        let name = obj::bytes(ptr(name));
        let at = obj::elems(ptr(names))
            .iter()
            .position(|&n| obj::bytes(obj::from_slot(n)).eq_ignore_ascii_case(name));
        let v = at.and_then(|i| obj::elems(ptr(values)).get(i));
        unboxed(v.map(|&v| obj::to_slot(obj::new_bytes(desc::STR, conv::trim_ows(obj::bytes(obj::from_slot(v)))))))
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_parse_iso_utc_u(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(conv::parse_iso_utc(unsafe { obj::bytes(ptr(s)) }).map(|n| n as u64))
}

/// `ms.iso_utc()`. Error: outside years 0000 to 9999, with `ms`.
#[no_mangle]
pub extern "C" fn rt_int_iso_utc(ms: i64, site: u32) -> u32 {
    match conv::iso_utc(ms) {
        Some(s) => addr(text::new_str(&s)),
        None => rt_trap(site, ms, 0),
    }
}

/// `a.pow(b)`. Errors: a negative `b` at `negative`, with `b`; an overflow at `overflow`.
#[no_mangle]
pub extern "C" fn rt_int_pow(a: i64, b: i64, negative: u32, overflow: u32) -> i64 {
    if b < 0 {
        rt_trap(negative, b, 0)
    }
    conv::pow(a, b).unwrap_or_else(|| rt_trap(overflow, a, b))
}

/// `a.checked_add(b)`, `checked_sub`, `checked_mul`: the payload is the `Int`.
#[no_mangle]
pub extern "C" fn rt_int_checked_add_u(a: i64, b: i64) -> u32 {
    unboxed(a.checked_add(b).map(|n| n as u64))
}

#[no_mangle]
pub extern "C" fn rt_int_checked_sub_u(a: i64, b: i64) -> u32 {
    unboxed(a.checked_sub(b).map(|n| n as u64))
}

#[no_mangle]
pub extern "C" fn rt_int_checked_mul_u(a: i64, b: i64) -> u32 {
    unboxed(a.checked_mul(b).map(|n| n as u64))
}

/// `a.checked_pow(b)` (L39): the payload is the `Int`. Error: a negative `b` at `negative`, with it.
#[no_mangle]
pub extern "C" fn rt_int_checked_pow_u(a: i64, b: i64, negative: u32) -> u32 {
    if b < 0 {
        rt_trap(negative, b, 0)
    }
    unboxed(conv::pow(a, b).map(|n| n as u64))
}

/// `s.repeat(n)` (L39). Errors, with `n`: a negative `n` at `count`; a result over `STR_MAX`
/// bytes at `size`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_repeat(s: u32, n: i64, count: u32, size: u32) -> u32 {
    // SAFETY: the group's contract.
    let s = unsafe { obj::bytes(ptr(s)) };
    match conv::repeat(s, n) {
        Ok(b) => addr(obj::new_bytes(desc::STR, &b)),
        Err(conv::RepeatErr::Count) => rt_trap(count, n, 0),
        Err(conv::RepeatErr::Size) => rt_trap(size, n, 0),
    }
}

/// `b.find_any(set, from)` (L39): the payload is the index. Error: `from` outside 0 to
/// `b.len()` at `site`, with `from` and the length.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_find_any_u(b: u32, set: u32, from: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    let (b, set) = unsafe { (obj::bytes(ptr(b)), obj::bytes(ptr(set))) };
    match usize::try_from(from) {
        Ok(i) if i <= b.len() => unboxed(conv::find_any(b, set, i).map(|i| i as u64)),
        _ => rt_trap(site, from, b.len() as i64),
    }
}

/// `b.find_from(n, at)` (P21): the payload is the index. Error: `at` outside 0 to `b.len()` at
/// `site`, with `at` and the length.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_find_from_u(b: u32, n: u32, at: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    let (b, n) = unsafe { (obj::bytes(ptr(b)), obj::bytes(ptr(n))) };
    match usize::try_from(at) {
        Ok(i) if i <= b.len() => unboxed(text::bytes_find(&b[i..], n).map(|k| (i + k) as u64)),
        _ => rt_trap(site, at, b.len() as i64),
    }
}

/// `b.utf8_valid_up_to()` (L46).
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_utf8_valid_up_to(b: u32) -> i64 {
    // SAFETY: the group's contract.
    conv::utf8_valid_up_to(unsafe { obj::bytes(ptr(b)) }) as i64
}

/// `x.to_be_bytes(n)` (L46), a new `Bytes`. Errors, with `x` and `n`: `n` outside 1 to 8 at
/// `count`; `x` not fitting at `fit`.
#[no_mangle]
pub extern "C" fn rt_int_to_be_bytes(x: i64, n: i64, count: u32, fit: u32) -> u32 {
    match conv::to_be_bytes(x, n) {
        Ok(b) => addr(obj::new_bytes(desc::BYTES, &b)),
        Err(conv::BeErr::Count) => rt_trap(count, x, n),
        Err(_) => rt_trap(fit, x, n),
    }
}

/// `b.be_int(at, n)` (L46). Errors, with `at`, `n` and the length as the message's third value
/// (`trap3`): `n` outside 1 to 8 at `count`; out of bounds at `bounds`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_be_int(b: u32, at: i64, n: i64, count: u32, bounds: u32) -> i64 {
    // SAFETY: the group's contract.
    let b = unsafe { obj::bytes(ptr(b)) };
    match conv::be_int(b, at, n) {
        Ok(r) => r,
        Err(conv::BeErr::Count) => trap3(count, at, n, b.len() as i64),
        Err(_) => trap3(bounds, at, n, b.len() as i64),
    }
}

/// `x.to_le_bytes(n)` (L63), as `rt_int_to_be_bytes`.
#[no_mangle]
pub extern "C" fn rt_int_to_le_bytes(x: i64, n: i64, count: u32, fit: u32) -> u32 {
    match conv::to_le_bytes(x, n) {
        Ok(b) => addr(obj::new_bytes(desc::BYTES, &b)),
        Err(conv::BeErr::Count) => rt_trap(count, x, n),
        Err(_) => rt_trap(fit, x, n),
    }
}

/// `b.le_int(at, n)` (L63), as `rt_bytes_be_int`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_le_int(b: u32, at: i64, n: i64, count: u32, bounds: u32) -> i64 {
    // SAFETY: the group's contract.
    let b = unsafe { obj::bytes(ptr(b)) };
    match conv::le_int(b, at, n) {
        Ok(r) => r,
        Err(conv::BeErr::Count) => trap3(count, at, n, b.len() as i64),
        Err(_) => trap3(bounds, at, n, b.len() as i64),
    }
}

/// `b.crc32(crc)` (L66). Error: `crc` outside 0 to 0xFFFF_FFFF at `site`, with `crc`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_crc32(b: u32, crc: i64, site: u32) -> i64 {
    // SAFETY: the group's contract.
    conv::crc32(unsafe { obj::bytes(ptr(b)) }, crc).unwrap_or_else(|| rt_trap(site, crc, 0))
}

/// `x.within(lo, hi)` (L48). Error: `hi <= lo` at `site`, with `lo` and `hi`.
#[no_mangle]
pub extern "C" fn rt_int_within(x: i64, lo: i64, hi: i64, site: u32) -> i64 {
    conv::within(x, lo, hi).unwrap_or_else(|| rt_trap(site, lo, hi))
}

/// `s.into_alphabet(chars)` (L48), a new `Str`. Errors: an empty `chars` at `empty`; a result
/// over `STR_MAX` bytes at `size`.
#[no_mangle]
pub unsafe extern "C" fn rt_str_into_alphabet(s: u32, chars: u32, empty: u32, size: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { text::into_alphabet(ptr(s), ptr(chars)) } {
        Ok(r) => addr(r),
        Err(conv::AlphabetErr::Empty) => rt_trap(empty, 0, 0),
        Err(conv::AlphabetErr::Size) => rt_trap(size, 0, 0),
    }
}

/// `b.reverse()` (L46), a new `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_reverse(b: u32) -> u32 {
    // SAFETY: the group's contract.
    let r: alloc::vec::Vec<u8> = unsafe { obj::bytes(ptr(b)) }.iter().rev().copied().collect();
    addr(obj::new_bytes(desc::BYTES, &r))
}

#[no_mangle]
pub extern "C" fn rt_float_to_int_u(x: f64) -> u32 {
    unboxed(float::to_int_opt(x))
}

/// `j.get(k)`, the `Json` unboxed as its variant `v` and payload `x` (C21).
#[no_mangle]
pub unsafe extern "C" fn rt_json_get_u(v: u32, x: u64, k: u32) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { json::get_opt(v, x, ptr(k)) })
}

/// `j.at(i)`, the `Json` as `rt_json_get_u`'s.
#[no_mangle]
pub unsafe extern "C" fn rt_json_at_u(v: u32, x: u64, i: i64) -> u32 {
    // SAFETY: the group's contract.
    unboxed(unsafe { json::at_opt(v, x, i) })
}

/// The `as_*` accessors, the `Json` as `rt_json_get_u`'s.
macro_rules! json_as_u {
    ($($name:ident: $variant:ident),*) => {$(
        #[no_mangle]
        pub unsafe extern "C" fn $name(v: u32, x: u64) -> u32 {
            // SAFETY: the group's contract.
            unboxed(unsafe { json::as_variant_opt(v, x, json::$variant) })
        }
    )*};
}

json_as_u!(
    rt_json_as_str_u: STR,
    rt_json_as_int_u: NUM,
    rt_json_as_float_u: FLOAT,
    rt_json_as_bool_u: BOOL,
    rt_json_as_list_u: ARR,
    rt_json_as_map_u: OBJ
);

/// The `get_*` accessors (L31), the `Json` as `rt_json_get_u`'s.
macro_rules! json_get_as_u {
    ($($name:ident: $variant:ident),*) => {$(
        #[no_mangle]
        pub unsafe extern "C" fn $name(v: u32, x: u64, k: u32) -> u32 {
            // SAFETY: the group's contract.
            unboxed(unsafe { json::get_as_opt(v, x, ptr(k), json::$variant) })
        }
    )*};
}

json_get_as_u!(
    rt_json_get_str_u: STR,
    rt_json_get_int_u: NUM,
    rt_json_get_float_u: FLOAT,
    rt_json_get_bool_u: BOOL,
    rt_json_get_list_u: ARR
);

/// `j.with(k, val)` (L31): the `Json` as `rt_json_get_u`'s but owned, and `val` an owned `Json`
/// object; returns the `Obj`'s map, which takes both references. Error: `j` is not an `Obj`, at
/// `site` with the variant's name.
#[no_mangle]
pub unsafe extern "C" fn rt_json_with(v: u32, x: u64, k: u32, val: u64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { json::with(table(), v, x, ptr(k), val) } {
        Some(m) => addr(m),
        None => trap_texts(site, &[json::NAMES[v as usize].as_bytes()]),
    }
}

/// `e.to_str()` on variant `v` of capability error enum `e` (`conv::ERR_ENUMS`' index), its
/// payload `x` borrowed (L31).
#[no_mangle]
pub unsafe extern "C" fn rt_err_to_str(e: u32, v: u32, x: u64) -> u32 {
    let (e, v) = (e as usize, v as usize);
    let payload = match conv::err_payload_kind(e, v) {
        1 => conv::ErrPayload::Int(x as i64),
        // SAFETY: the group's contract: the payload is a `Str`.
        2 => conv::ErrPayload::Str(unsafe { obj::bytes(obj::from_slot(x)) }),
        _ => conv::ErrPayload::None,
    };
    addr(obj::new_bytes(desc::STR, &conv::err_to_str(e, v, payload)))
}

fn index_trap(site: u32, e: coll::Error) -> ! {
    let coll::Error::Index { index, len } = e;
    rt_trap(site, index, len as i64)
}

/// The variant number of enum object `p`.
///
/// # Safety
/// `p` is an enum object.
unsafe fn variant(p: u32) -> u32 {
    // SAFETY: the caller's guarantee; an enum has its variant after the header.
    unsafe { *obj::field::<u32>(ptr(p), obj::HEADER) }
}

/// The payload of `p` if it is variant `success`, else `d`; owned either way.
///
/// # Safety
/// `p` is an `Option` or `Result` object and `d` a value of its payload type.
unsafe fn unwrap_or(p: u32, success: u32, d: i64) -> i64 {
    let t = table();
    // SAFETY: the caller's guarantee; variant `success` has one slot.
    unsafe {
        let v = if variant(p) == success {
            obj::payload(ptr(p))
        } else {
            d as u64
        };
        let desc::Desc::Enum { variants, .. } = t.desc((*ptr(p)).desc) else {
            unreachable!("an Option or Result")
        };
        if t.is_ptr(t.slots(t.variant(variants, success).slots)[0]) {
            obj::inc(obj::from_slot(v));
        }
        v as i64
    }
}

// L11's built-ins (C14). Non-mutating ones keep the group's contract above; `reverse`,
// `extend`, `sort_by_key` and the sort's finish change a unique place, as the mutators do.

/// `l.slice(a, b)`, a new list of `l`'s descriptor. Error: out of bounds, with `a`, `b` and the
/// length as the message's third value (`trap3`).
#[no_mangle]
pub unsafe extern "C" fn rt_list_slice(l: u32, a: i64, b: i64, site: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe {
        match coll::list_slice(table(), ptr(l), a, b) {
            Some(p) => addr(p),
            None => trap3(site, a, b, coll::list_len(ptr(l))),
        }
    }
}

/// `l.repeat(n)` (L64). Errors, with `n`: a negative `n` at `count`; a result over `LIST_MAX`
/// elements at `size`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_repeat(l: u32, n: i64, count: u32, size: u32) -> u32 {
    // SAFETY: the group's contract.
    match unsafe { coll::list_repeat(table(), ptr(l), n) } {
        Ok(p) => addr(p),
        Err(conv::RepeatErr::Count) => rt_trap(count, n, 0),
        Err(conv::RepeatErr::Size) => rt_trap(size, n, 0),
    }
}

/// `l.join(sep)` on a `List<Str>`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_join(l: u32, sep: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(coll::list_join(ptr(l), ptr(sep))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_to_lowercase(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_lowercase(ptr(s))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_to_uppercase(s: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_uppercase(ptr(s))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_is_alphanumeric(s: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { text::is_alphanumeric(ptr(s)) }
}

/// `sha256()` of a `Str` or `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_sha256(p: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::sha256(ptr(p))) }
}

/// `Sha256::new()` (C31a): the state, a `Bytes` that is the `Sha256` value's one field.
#[no_mangle]
pub extern "C" fn rt_sha256_new() -> u32 {
    addr(text::sha256_new())
}

/// `h.update(data)`: a new state. `h` is a state `rt_sha256_new` or this gave.
#[no_mangle]
pub unsafe extern "C" fn rt_sha256_update(h: u32, data: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::sha256_update(ptr(h), ptr(data))) }
}

/// `h.finish()`: the digest, 32 bytes. `h` as `rt_sha256_update`'s.
#[no_mangle]
pub unsafe extern "C" fn rt_sha256_finish(h: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::sha256_finish(ptr(h))) }
}

#[no_mangle]
pub unsafe extern "C" fn rt_bytes_to_hex(b: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::to_hex(ptr(b))) }
}

/// `ct_eq` of two `Str`s or two `Bytes`.
#[no_mangle]
pub unsafe extern "C" fn rt_ct_eq(a: u32, b: u32) -> bool {
    // SAFETY: the group's contract.
    unsafe { text::ct_eq(ptr(a), ptr(b)) }
}

/// `l.reverse()`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_reverse(l: u32) {
    // SAFETY: the group's contract.
    unsafe { coll::list_reverse(ptr(l)) }
}

/// `l.extend(more)` on a unique list (L42). `more` is borrowed (emptied when unique), and is not `l`.
#[no_mangle]
pub unsafe extern "C" fn rt_list_extend(l: u32, more: u32) {
    // SAFETY: the group's contract.
    unsafe { coll::list_extend(table(), ptr(l), ptr(more)) }
}

/// `b.extend(more)`: returns the `Bytes` to store back in the place, as `rt_bytes_push`.
/// `more` is borrowed, and is not `b` (which is unique).
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_extend(b: u32, more: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe { addr(text::extend(table(), ptr(b), ptr(more))) }
}

/// `b.extend_back(dist, n)` (L65): returns the `Bytes` to store back, as `rt_bytes_push`.
/// Errors, with `dist`, `n` and the length (`trap3`): `dist` outside 1 to the length or `n`
/// negative at `range`; a result over `STR_MAX` bytes at `size`.
#[no_mangle]
pub unsafe extern "C" fn rt_bytes_extend_back(b: u32, dist: i64, n: i64, range: u32, size: u32) -> u32 {
    // SAFETY: the group's contract.
    unsafe {
        let len = text::len(ptr(b));
        match conv::extend_back_len(len as usize, dist, n) {
            Ok(_) => addr(text::extend_back(table(), ptr(b), dist as usize, n as usize)),
            Err(conv::RepeatErr::Count) => trap3(range, dist, n, len),
            Err(conv::RepeatErr::Size) => trap3(size, dist, n, len),
        }
    }
}

/// `l.sort_by_key(f)`, given `keys`, `f` of each element in order (a `List<Int>` or
/// `List<Str>`, borrowed).
#[no_mangle]
pub unsafe extern "C" fn rt_list_sort_by_key(l: u32, keys: u32) {
    // SAFETY: the group's contract.
    unsafe { coll::list_sort_by_key(table(), ptr(l), ptr(keys)) }
}

// `l.sort_by(less)`: generated code drives lang/src/sort.rs's merge sort, calling `less`
// itself between the steps, so the runtime never calls into the program. The sort is a plain
// allocation, not an object, owned by generated code from `rt_sort_new` to `rt_sort_finish`.

fn sort_state(s: u32) -> *mut crate::sort::MergeSort {
    core::ptr::with_exposed_provenance_mut(s as usize)
}

/// A sort of the indexes of list `l`.
#[no_mangle]
pub unsafe extern "C" fn rt_sort_new(l: u32) -> u32 {
    // SAFETY: the group's contract.
    let n = unsafe { coll::list_len(ptr(l)) } as usize;
    let s = alloc::boxed::Box::new(crate::sort::MergeSort::new(n));
    alloc::boxed::Box::into_raw(s).expose_provenance() as u32
}

/// The sort's next question, does element `a` go before element `b`, as `a << 32 | b`; -1
/// once sorted.
///
/// # Safety
/// `s` is a live sort from `rt_sort_new`, its last question answered.
#[no_mangle]
pub unsafe extern "C" fn rt_sort_next(s: u32) -> i64 {
    // SAFETY: the caller's guarantee.
    match unsafe { &mut *sort_state(s) }.question() {
        Some((a, b)) => ((a as i64) << 32) | b as i64,
        None => -1,
    }
}

/// The answer to the sort's last question: `less(a, b)`, 0 or 1.
///
/// # Safety
/// `s` is a live sort from `rt_sort_new` with a question pending.
#[no_mangle]
pub unsafe extern "C" fn rt_sort_answer(s: u32, less: u32) {
    // SAFETY: the caller's guarantee.
    unsafe { &mut *sort_state(s) }.answer(less != 0)
}

/// Puts the unique list `l` in the sorted order and frees the sort.
///
/// # Safety
/// `s` is a sort from `rt_sort_new` of `l`, done (`rt_sort_next` gave -1), freed here once.
#[no_mangle]
pub unsafe extern "C" fn rt_sort_finish(s: u32, l: u32) {
    // SAFETY: the caller's guarantee; `s` came from `Box::into_raw`.
    unsafe {
        let s = alloc::boxed::Box::from_raw(sort_state(s));
        coll::list_permute(ptr(l), &s.order());
    }
}

/// `ptr(p)` for `rt_inc` and `rt_dec`. On the test heap (C8c2b) a non-zero `p` must be an
/// object's header: 8-aligned, in memory above the stack, a descriptor in the table, and a
/// count that is pinned (a static: the runtime's or the program's) or, for an object in the
/// heap (from `__heap_base` on), not 0 or poisoned (`obj::inc`/`obj::dec` check that). So a
/// stale word taken for a pointer (a `()` payload, which `Masks::unit` trusts to be 0) traps
/// instead of being used. At the end of the file, so a release build's panic locations above
/// do not move.
#[inline(always)]
fn checked(p: u32) -> *mut Header {
    #[cfg(all(target_arch = "wasm32", feature = "test-heap"))]
    if p != 0 {
        extern "C" {
            // wasm-ld's start of static data, which follows the stack, and of the heap.
            static __global_base: u8;
            static __heap_base: u8;
        }
        let low = (&raw const __global_base).addr() as u64;
        let heap = (&raw const __heap_base).addr() as u64;
        let high = core::arch::wasm32::memory_size(0) as u64 * 65536;
        let a = p as u64;
        assert!(a.is_multiple_of(8) && a >= low && a + 8 <= high, "not an object");
        // SAFETY: 8 bytes inside memory.
        let h = unsafe { &*ptr(p) };
        assert!(
            (h.rc == obj::PINNED || a >= heap) && (h.desc as usize) < table().descs.len(),
            "not an object"
        );
    }
    ptr(p)
}

/// Present only in a test-heap runtime: codegen, finding it, routes its inline `inc`/`dec`
/// through `rt_inc`/`rt_dec`, so `checked` sees every count change (C8c2c).
#[cfg(feature = "test-heap")]
#[no_mangle]
pub extern "C" fn rt_test_heap() {}
