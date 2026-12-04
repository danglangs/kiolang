//! The pinned z3 for tests: `KIO_Z3` names it (tools/install-z3.sh). Without it the solver's
//! answers are skipped with one note per test binary; under CI its absence fails.

use prove::{find, rlimit, run, Answer, Obligation, Solver};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

pub fn z3() -> Option<&'static Solver> {
    static Z3: OnceLock<Option<Solver>> = OnceLock::new();
    Z3.get_or_init(|| {
        let Some(p) = std::env::var_os("KIO_Z3") else {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI installs z3: KIO_Z3=$(tools/install-z3.sh)"
            );
            // Past the test harness's capture, so a passing run shows it.
            let note = "note: KIO_Z3 is not set, so the solver's answers are not checked (tools/install-z3.sh)\n";
            let _ = std::io::stderr().write_all(note.as_bytes());
            return None;
        };
        Some(find(Some(Path::new(&p))).unwrap_or_else(|e| panic!("KIO_Z3: {e}")))
    })
    .as_ref()
}

/// `o`'s answer from the pinned z3 as `sat`, `unsat` or `unknown: why`, the same on a second run
/// with the same resource count; `None` without a solver.
#[allow(dead_code)]
pub fn answer(o: &Obligation) -> Option<String> {
    let s = z3()?;
    let a = run(s, o, rlimit());
    let b = run(s, o, rlimit());
    assert_eq!(a, b, "two runs of {:?}\n{}", o.kind, o.query);
    assert!(a.rlimit.is_some(), "{a:?}");
    Some(match a.answer {
        Answer::Unsat => "unsat".into(),
        Answer::Sat(_) => "sat".into(),
        Answer::Unknown(why) => format!("unknown: {why}"),
    })
}
