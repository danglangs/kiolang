//! The compiled-kio runtime: heap objects, refcounts and (later) the builtins generated code
//! calls. Design: docs/codegen.md.
//!
//! - `desc`: type descriptors, the table codegen emits as data.
//! - `display`: a value as `kio run` prints it.
//! - `heap`: the allocator, size-class free lists over dlmalloc.
//! - `hmap`: `HashMap`'s table, lang/src/hmap.rs itself (one source for both paths).
//! - `json`: built-in JSON, parsed into and encoded from kio objects.
//! - `data`: a property's case or `init`'s value, read from the host's text (P18).
//! - `sort`, `digest`: `sort_by`'s merge sort; SHA-256, hex and `ct_eq`. lang's own files.
//! - `conv`: `Int.pow`, URL encoding and ISO dates; lang's own file too.
//! - `fmath`: `Float.ln` and `Float.exp`, lang's own file, so both paths give the same bits.
//! - `obj`: object layout, allocation, `inc`, `dec`, `unique`; the safe-to-call Rust layer.
//! - `abi`: the `extern "C"` functions generated code calls, over `u32` addresses (wasm32 only).
//! - `entry`: the `compiled` world's `run` export, and the entry codegen fills (wasm32 only).
//! - `caps`: capability calls over the world's imports, and `cabi_realloc` (wasm32 only).
//!
//! `no_std` + `alloc`. On wasm32 the allocator is `heap`'s free lists over dlmalloc (dlmalloc
//! alone with `test-heap`) and a panic is a Wasm trap; natively (tests) std supplies the
//! system allocator and the panic handler.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

extern crate alloc;
#[cfg(not(target_arch = "wasm32"))]
extern crate std;

pub mod coll;
#[path = "../../lang/src/conv.rs"]
pub mod conv;
pub mod data;
pub mod desc;
#[path = "../../lang/src/digest.rs"]
pub mod digest;
pub mod display;
pub mod float;
#[path = "../../lang/src/fmath.rs"]
pub mod fmath;
pub mod heap;
#[path = "../../lang/src/hmap.rs"]
pub mod hmap;
pub mod json;
pub mod obj;
#[path = "../../lang/src/sort.rs"]
pub mod sort;
pub mod text;

#[cfg(target_arch = "wasm32")]
mod abi;
#[cfg(target_arch = "wasm32")]
mod caps;
#[cfg(target_arch = "wasm32")]
mod entry;

#[cfg(test)]
mod coll_tests;
#[cfg(test)]
mod data_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod float_tests;
#[cfg(test)]
mod heap_tests;
#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;

#[cfg(all(target_arch = "wasm32", not(feature = "test-heap")))]
#[global_allocator]
static ALLOC: heap::Heap<dlmalloc::GlobalDlmalloc> = heap::Heap::new(dlmalloc::GlobalDlmalloc);

#[cfg(all(target_arch = "wasm32", feature = "test-heap"))]
#[global_allocator]
static ALLOC: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

/// A runtime bug or out of memory: the internal-error site, so it is never mistaken for a
/// program error.
#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    entry::rt_trap(entry::INTERNAL, 0, 0)
}

/// `KIO_RT_PAD` bytes of static data, set when the runtime is built (0 unless set): a test
/// builds runtimes whose heap starts later to check that startup's fuel does not move with it
/// (host/tests/startup_layout.rs, P13).
#[cfg(target_arch = "wasm32")]
#[used]
static PAD: [u8; pad_len()] = [1; pad_len()];

#[cfg(target_arch = "wasm32")]
const fn pad_len() -> usize {
    let s = match option_env!("KIO_RT_PAD") {
        Some(s) => s.as_bytes(),
        None => b"0",
    };
    let (mut n, mut i) = (0, 0);
    while i < s.len() {
        assert!(s[i].is_ascii_digit(), "KIO_RT_PAD is a number of bytes");
        n = n * 10 + (s[i] - b'0') as usize;
        i += 1;
    }
    n
}
