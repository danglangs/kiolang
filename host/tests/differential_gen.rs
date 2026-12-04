//! Generated programs (tools/kiogen) give the same result compiled as interpreted: kiogen's
//! general programs, its programs over one-slot enums with pointer payloads (`enums`) and its
//! programs over small structs (`structs`).
//! `KIO_GEN_N` programs (250 under `KIO_FULL=1`, else 50) from seed `KIO_GEN_SEED` (default
//! fixed) on; a mismatch prints the seed and the source, so `KIO_GEN_SEED=<seed> KIO_GEN_N=1`
//! reruns it alone.

#[path = "common/tier.rs"]
mod tier;

use kio_host::{Interp, Kio, Limits, MAX_STACK};
use kiogen::Features;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The displayed value and failed flag, or the first error as (message, span).
type Run = Result<(String, bool), (String, usize, usize)>;

/// As in differential.rs: limit stops are not compared (decision 6), so they are `None`.
fn finish(r: wasmtime::Result<Run>) -> Option<Run> {
    let is_limit = |m: &str| {
        ["out of fuel", "stack overflow", "evaluation is too deep"]
            .iter()
            .any(|l| m.contains(l))
    };
    match r {
        Ok(Err((m, _, _))) if is_limit(&m) => None,
        Err(e) if is_limit(&format!("{e:#}")) => None,
        Err(e) => Some(Err((format!("host error: {e:#}"), 0, 0))),
        Ok(r) => Some(r),
    }
}

fn limits() -> Limits {
    Limits {
        fuel: 2_000_000_000,
        ..Limits::default()
    }
}

fn compiled(src: &str) -> Option<Run> {
    finish(Kio::new(limits()).unwrap().run(src, vec![]).map(|r| {
        r.map(|o| (o.value, o.failed))
            .map_err(|d| (d[0].message.clone(), d[0].start as usize, d[0].end as usize))
    }))
}

fn interpreted(src: &str) -> Option<Run> {
    finish(Interp::new(limits()).unwrap().run(src, vec![]).map(|r| {
        r.map(|o| (o.value, o.failed))
            .map_err(|d| (d[0].message.clone(), d[0].start as usize, d[0].end as usize))
    }))
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |v| v.parse().expect(name))
}

fn generated(program: fn(u64) -> String) {
    let n = env("KIO_GEN_N", tier::tier(50, 250));
    let first = env("KIO_GEN_SEED", 0x6b69_6f00);
    let caps = lang::CapTable::v0();
    let (mut values, mut errors, mut limited) = (0, 0, 0);
    // Programs with an invariant (C33), and runs stopped by one.
    let (mut invariants, mut violated) = (0, 0);
    for seed in first..first + n {
        let src = program(seed);
        invariants += src.contains("#[invariant(") as usize;
        let fail = |what: String| -> ! { panic!("seed {seed}: {what}\n{src}") };
        if let Err(d) = lang::check(&src, &caps) {
            let line = src[..d[0].span.start].lines().count();
            let at = &src[d[0].span.start..d[0].span.end];
            fail(format!(
                "the checker rejects it (a generator bug): {} at line {line}, `{at}`",
                d[0].msg
            ));
        }
        let c = match catch_unwind(AssertUnwindSafe(|| compiled(&src))) {
            Ok(c) => c,
            Err(p) => fail(format!("codegen panicked: {:?}", p.downcast_ref::<String>())),
        };
        // Stopped by a limit compiled: the native interpreter, which has no fuel, is not run.
        let Some(c) = c else {
            limited += 1;
            continue;
        };
        match (Some(c), interpreted(&src)) {
            (Some(c), Some(i)) if c != i => fail(format!("compiled: {c:?}\ninterpreted: {i:?}")),
            (Some(Ok(_)), Some(_)) => values += 1,
            (Some(Err((m, ..))), Some(_)) => {
                errors += 1;
                violated += m.starts_with("contract violated: `invariant") as usize;
            }
            _ => limited += 1,
        }
    }
    println!("{n} programs from seed {first}: {values} values, {errors} runtime errors ({violated} violated an invariant), {limited} stopped by a limit; {invariants} with an invariant");
    assert!(values >= n / 3, "too few programs ran to a value");
}

/// Wasm runs on this thread's stack, so it needs room above `--stack`, as `kio` gives it.
fn on_big_stack(program: fn(u64) -> String) {
    let t = std::thread::Builder::new().stack_size(4 * MAX_STACK);
    t.spawn(move || generated(program)).unwrap().join().unwrap();
}

#[test]
fn generated_programs_agree() {
    on_big_stack(|seed| kiogen::program(seed, &Features::default()));
}

#[test]
fn generated_enum_programs_agree() {
    on_big_stack(kiogen::enums::program);
}

#[test]
fn generated_struct_programs_agree() {
    on_big_stack(kiogen::structs::program);
}

#[test]
fn same_seed_same_source() {
    let f = Features::default();
    for seed in 0..20 {
        assert_eq!(kiogen::program(seed, &f), kiogen::program(seed, &f));
    }
    assert_ne!(kiogen::program(1, &f), kiogen::program(2, &f));
    assert_eq!(kiogen::enums::program(7), kiogen::enums::program(7));
    assert_ne!(kiogen::enums::program(1), kiogen::enums::program(2));
    assert_eq!(kiogen::structs::program(7), kiogen::structs::program(7));
    assert_ne!(kiogen::structs::program(1), kiogen::structs::program(2));
}
