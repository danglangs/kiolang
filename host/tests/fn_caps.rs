//! L53: capability-taking function values run compiled as interpreted (a closure with a
//! capability parameter, a named function with a capability struct parameter passed as a
//! value, a verb through `op`), and the host fences each call against `main`'s resolved line.
use kio_host::kv::Store;
use kio_host::{Interp, Kio, Limits};
use std::sync::Arc;

/// A temporary directory holding `files`.
fn dir(files: &[(&str, &str)]) -> (tempfile::TempDir, cap_std::fs::Dir) {
    let t = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    let d = kio_host::open_dir(t.path()).unwrap();
    (t, d)
}

type Run = Result<String, String>;

/// `src` run both ways with `d: Dir` holding `files` and `store: Kv` in memory; the two must
/// agree.
fn both(src: &str, files: &[(&str, &str)]) -> Run {
    let run = |compiled: bool| -> Run {
        let (_t, d) = dir(files);
        let grants = vec![("d".to_string(), d)];
        let store = Arc::new(Store::memory(1 << 20));
        let r = if compiled {
            let mut k = Kio::new(Limits::default()).unwrap();
            k.grant_kvs(vec![("store".into(), store)]);
            k.run_with(src, grants, vec![]).unwrap()
        } else {
            let mut k = Interp::new(Limits::default()).unwrap();
            k.grant_kvs(vec![("store".into(), store)]);
            k.run_with(src, grants, vec![]).unwrap()
        };
        r.map(|o| o.value).map_err(|d| d[0].message.clone())
    };
    let c = run(true);
    assert_eq!(c, run(false), "compiled vs interpreted: {src}");
    c
}

/// A closure with a `Dir` parameter passed to a library-shaped `attempt`, called twice with
/// different arguments; a named function beside it; the closure captures a plain local.
#[test]
fn a_closure_with_a_capability_parameter() {
    let src = r#"
fn attempt<T>(op: fn(Dir, Str) -> Result<T, IoErr>, d: Dir, name: Str) -> Result<T, Str> {
  match op(d, name) { Ok(v) => Ok(v), Err(e) => match op(d, "fallback.txt") { Ok(v) => Ok(v), Err(_) => Err(e.to_str()) } }
}
fn size(d: Dir, name: Str) -> Result<Int, IoErr> { d.read(name).map(|b| b.len()) }
fn main(d: Dir, store: Kv) -> Str {
  let suffix = "!";
  let a = attempt(|x, n| x.read(n).map(|b| b.to_str() + suffix), d, "a.txt");
  let b = attempt(|x, n| x.read(n).map(|b| b.to_str() + suffix), d, "missing.txt");
  let c = attempt(size, d, "fallback.txt");
  let e = attempt(size, d, "nope");
  a.unwrap_or("?") + " " + b.unwrap_or("?") + " " + c.unwrap_or(0).to_str() + " " + e.unwrap_or(-1).to_str()
}"#;
    let out = both(src, &[("a.txt", "hello"), ("fallback.txt", "fb")]);
    assert_eq!(out, Ok("hello! fb! 2 2".to_string()));
    // Without the fallback: the error text through `Err`.
    let out = both(src, &[("a.txt", "hello")]);
    assert_eq!(out, Ok("hello! ? 0 -1".to_string()));
}

/// A named function taking a capability struct, passed as a value: the struct flattens to its
/// fields in the lifted call as in a signature; a closure with the same parameter type too.
#[test]
fn a_capability_struct_parameter_as_a_value() {
    let src = r#"
struct Env { d: Dir, store: Kv }
fn run<T>(op: fn(Env, Int) -> T, env: Env, n: Int) -> List<T> { [op(env, n), op(env, n + 1)] }
fn count(e: Env, n: Int) -> Int {
  let _w = e.store.set("n" + n.to_str(), n.to_str().to_bytes());
  match e.d.list("") { Ok(files) => files.len() + n, Err(_) => -1 }
}
fn main(d: Dir, store: Kv) -> Str {
  let xs = run(count, Env { d: d, store: store }, 10);
  let ys = run(|e, n| match e.store.get("n" + n.to_str()) { Ok(Some(b)) => b.to_str(), _ => "none" }, Env { d: d, store: store }, 10);
  xs.map(|x| x.to_str()).join(",") + " " + ys.join(",")
}"#;
    let out = both(src, &[("a", ""), ("b", "")]);
    assert_eq!(out, Ok("12,13 10,11".to_string()));
}

/// The host fences every call against `main`'s resolved line: a method the closure calls is
/// on it (the run passes), and hiding that method from the report stops the run as unexpected.
#[test]
fn the_fence_uses_the_resolved_line() {
    let src = r#"
fn with<T>(op: fn(Dir) -> T, d: Dir) -> T { op(d) }
fn main(d: Dir) -> Int { with(|x| match x.read("a.txt") { Ok(b) => b.len(), Err(_) => 0 }, d) }"#;
    let p = lang::check(src, &lang::CapTable::v0()).unwrap();
    assert_eq!(lang::report(&p), "main : d read\nwith : d via op");
    for compiled in [false, true] {
        let run = |hide: Option<(&str, &str)>| {
            let (_t, d) = dir(&[("a.txt", "abc")]);
            let grants = vec![("d".to_string(), d)];
            if compiled {
                let mut k = Kio::new(Limits::default()).unwrap();
                if let Some((c, m)) = hide {
                    k.hide_from_report(c, m);
                }
                k.run_with(src, grants, vec![]).map_err(|e| format!("{e:#}"))
            } else {
                let mut k = Interp::new(Limits::default()).unwrap();
                if let Some((c, m)) = hide {
                    k.hide_from_report(c, m);
                }
                k.run_with(src, grants, vec![]).map_err(|e| format!("{e:#}"))
            }
        };
        assert_eq!(run(None).unwrap().unwrap().value, "3");
        let stopped = run(Some(("d", "read"))).expect_err("stopped");
        assert!(stopped.contains("not in the authority report"), "{stopped}");
    }
}
