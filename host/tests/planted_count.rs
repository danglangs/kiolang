//! C8c2c: on a test-heap runtime (`KIO_TEST_HEAP=1`) codegen's inline `inc` and `dec` call the
//! runtime, which checks each pointer. `KIO_TEST_PLANT_BAD_COUNT` (the `test-hooks` feature)
//! makes every inline `inc` change the word 4 bytes past the object, its descriptor, instead of
//! its count: a bad pointer the inline path would use silently. Its own file: the variable is
//! process-wide.

use kio_host::{Kio, Limits};

#[test]
fn a_planted_bad_inline_count_traps_on_the_test_heap() {
    // `t = s` copies a heap `Str`: one inline `inc`.
    let src = r#"fn main() -> Str { let s = "a" + "b"; let t = s; s + t }"#;
    let run = || Kio::new(Limits::default()).unwrap().run(src, vec![]);
    assert_eq!(run().unwrap().unwrap().value, "abab");
    std::env::set_var("KIO_TEST_PLANT_BAD_COUNT", "1");
    let planted = run();
    std::env::remove_var("KIO_TEST_PLANT_BAD_COUNT");
    if std::env::var_os("KIO_TEST_HEAP").is_some() {
        let e = format!("{:#}", planted.unwrap_err());
        // `checked`'s panic in `rt_inc`, called from the program's code.
        assert!(
            e.starts_with("compiled program trapped at an unknown error site")
                && e.contains("panic_fmt")
                && e.contains("rt_inc"),
            "{e}"
        );
    } else {
        // The release inline path bumps the descriptor and goes on: nothing checks it.
        println!("planted, normal heap: {planted:?}");
    }
}
