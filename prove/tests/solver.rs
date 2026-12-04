//! H80: the solver run. Fake solvers (shell scripts) pin how output becomes an answer; the
//! pinned z3 (`KIO_Z3`) the unsat core, the model's mapping and the resource limit.

mod pinned;

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, CapTable};
use prove::{
    find, obligations, pinned_sha256, rlimit, run, run_capped, solve, unpinned, version, Answer, Kind, Name,
    Obligation, Solver, Source, Strategy,
};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn module(src: &str, name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(&[("main", src)], &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

fn obs(src: &str, name: &str) -> Vec<Obligation> {
    let (m, f) = module(src, name);
    let (os, refused) = obligations(&m, f).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    assert_eq!(refused, [], "{name}");
    os
}

const SRC: &str = "struct Job { id: Int, tries: Int }

#[requires(a >= 0 && b >= 0)]
#[ensures(result >= a)]
fn add(a: Int, b: Int) -> Int { a + b }

#[requires(x >= 0)]
#[requires(x < 0)]
fn two(x: Int) -> Int { x }

fn bump(j: Job, k: Option<Int>) -> Int {
    match k { Some(n) => j.tries + n, None => j.tries }
}
";

/// `add`'s O2, `a + b`: `sat`.
fn add_o2() -> Obligation {
    obs(SRC, "add").into_iter().find(|o| o.kind == Kind::NoStop).unwrap()
}

fn fakes() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("h80-fakes")
}

/// The fake z3 `name` of `FAKES`, run without the pin (`find` refuses it): `--version` prints the
/// pinned release, a run its script.
fn fake(name: &str) -> Solver {
    // All are written before any runs, so none is executed while open for writing.
    static WRITTEN: OnceLock<()> = OnceLock::new();
    WRITTEN.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(fakes()).unwrap();
        for (n, body) in FAKES {
            let p = fakes().join(n);
            let v = version();
            let s = format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Z3 version {v} - 64 bit'; exit 0; fi\n{body}\n"
            );
            std::fs::write(&p, s).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    });
    unpinned(&fakes().join(name))
}

/// A fake's script answering `$plain` to `(check-sat)` and `$tactic` to the second attempt.
macro_rules! answers {
    ($plain:literal, $tactic:literal) => {
        concat!(
            "while read -r l; do case \"$l\" in\n",
            "'(check-sat)') echo ",
            $plain,
            ";;\n",
            "'(check-sat-using (then simplify smt))') echo ",
            $tactic,
            ";;\n",
            "'(get-info :reason-unknown)') echo '(:reason-unknown \"canceled\")';;\n",
            "'(get-info :rlimit)') echo '(:rlimit 7)';;\n",
            "'(get-unsat-core)') echo '(n0)';;\n",
            "'(get-model)') echo '()';;\n",
            "esac; done"
        )
    };
}

/// Each fake's script after the `--version` line; builtins only, as the environment is empty.
const FAKES: [(&str, &str); 12] = [
    ("unsat", "echo unsat"),
    ("upper", "echo UNSAT"),
    ("garbage", "echo '(error \"line 1: oops\")'"),
    ("slow", "/bin/sleep 30\necho unsat"),
    ("crash", "echo unsat\nkill -9 $$"),
    ("fails", "echo unsat\nexit 3"),
    // z3's status at its `-memory` cap (H100).
    ("memory", "exit 101"),
    // `sat` at the query's end, then on `(get-model)` the model the test wrote beside it.
    (
        "model",
        "while read -r l; do [ \"$l\" = '(get-model)' ] && break; [ \"$l\" = '(check-sat)' ] && echo sat; done\nwhile read -r l; do echo \"$l\"; done < \"${0%/*}/model.txt\"",
    ),
    // H96: `(check-sat)` answers its first word, the second attempt its second; `unknown` spends
    // the limit (a count of 7 against the tests' `rlimit` 1); an unsat core is `(n0)`.
    ("limit-unsat", answers!("unknown", "unsat")),
    ("limit-unknown", answers!("unknown", "unknown")),
    ("unsat-sat", answers!("unsat", "sat")),
    ("sat-unsat", answers!("sat", "unsat")),
];

#[test]
fn unsat_only_when_the_first_line_is_exactly_unsat() {
    let o = add_o2();
    assert_eq!(solve(&fake("unsat"), &o, 1), Answer::Unsat);
    assert_eq!(solve(&fake("upper"), &o, 1), Answer::Unknown("UNSAT".into()));
    assert_eq!(
        solve(&fake("garbage"), &o, 1),
        Answer::Unknown("(error \"line 1: oops\")".into())
    );
}

#[test]
fn a_query_at_the_limit_is_asked_once_more_with_simplify() {
    let o = add_o2();
    // The second attempt's `unsat` answers, its count kept apart from the first's.
    let r = run(&fake("limit-unsat"), &o, 1);
    assert_eq!(r.answer, Answer::Unsat);
    assert_eq!(
        (r.strategy, r.rlimit, r.simplify_rlimit),
        (Strategy::Simplify, Some(7), Some(7))
    );
    // `unknown` both ways keeps the first reason.
    let r = run(&fake("limit-unknown"), &o, 1);
    assert_eq!(r.answer, Answer::Unknown("rlimit 1 reached".into()));
    assert_eq!((r.strategy, r.simplify_rlimit), (Strategy::Plain, Some(7)));
    assert_eq!(r, run(&fake("limit-unknown"), &o, 1));
    // A `Vacuity` query's core under the second attempt is read as the first's.
    let v = &obs(SRC, "two")[0];
    let r = run(&fake("limit-unsat"), v, 1);
    assert_eq!((r.answer, r.core), (Answer::Unsat, vec![Source::Requires(0)]));
}

#[test]
fn the_second_attempt_never_turns_a_plain_answer_around() {
    let o = add_o2();
    // Only a spent limit asks again: a plain `unsat` or `sat` is the answer whatever the
    // second attempt would say.
    let r = run(&fake("unsat-sat"), &o, 1);
    assert_eq!(
        (r.answer, r.strategy, r.simplify_rlimit),
        (Answer::Unsat, Strategy::Plain, None)
    );
    let r = run(&fake("sat-unsat"), &o, 1);
    assert!(matches!(r.answer, Answer::Sat(_)), "{r:?}");
    assert_eq!((r.strategy, r.simplify_rlimit), (Strategy::Plain, None));
    // Nor a reason other than the limit (the fake's first line is not an answer).
    assert_eq!(run(&fake("garbage"), &o, 1).simplify_rlimit, None);
}

#[test]
fn a_killed_or_failing_child_is_never_unsat() {
    let o = add_o2();
    let a = solve(&fake("crash"), &o, 1);
    assert!(matches!(&a, Answer::Unknown(w) if w.contains("unsat")), "{a:?}");
    let a = solve(&fake("fails"), &o, 1);
    assert!(matches!(&a, Answer::Unknown(w) if w.contains("unsat")), "{a:?}");
}

#[test]
fn exit_101_is_the_memory_cap() {
    let o = add_o2();
    let r = run(&fake("memory"), &o, 1);
    assert_eq!(
        r.answer,
        Answer::Unknown("the solver ran out of its 512 MB memory".into())
    );
    assert_eq!(r.simplify_rlimit, None);
}

#[test]
fn the_wall_cap_kills_a_child_that_runs_past_it() {
    let o = add_o2();
    let wall = std::time::Duration::from_secs(2);
    let t = std::time::Instant::now();
    let a = run_capped(&fake("slow"), &o, 1, wall).answer;
    assert_eq!(a, Answer::Unknown("wall cap".into()));
    let took = t.elapsed();
    assert!(took >= wall && took < wall * 2, "{took:?}");
}

#[test]
fn a_model_maps_back_to_parameter_paths() {
    // The fake answers `sat`, then a model in z3's layout naming the query's generated names.
    let os = obs(SRC, "bump");
    let o = os.iter().find(|o| o.kind == Kind::NoStop).unwrap();
    let gen = |want: &Name| o.names.iter().find(|(_, n)| n == want).map(|(g, _)| g.clone()).unwrap();
    let job = gen(&Name::Struct {
        name: "Job".into(),
        fields: vec!["id".into(), "tries".into()],
    });
    let some = gen(&Name::Variant("Some".into()));
    let (j, k) = (gen(&Name::Param("j".into())), gen(&Name::Param("k".into())));
    let model = format!(
        "(\n  (define-fun {k} () T1\n    ({some} (- 3)))\n  (define-fun {j} () T0\n    ({job} 7 9223372036854775807))\n)\n"
    );
    let s = fake("model");
    std::fs::write(fakes().join("model.txt"), &model).unwrap();
    let want = vec![
        ("j.id".to_string(), "7".to_string()),
        ("j.tries".into(), "9223372036854775807".into()),
        ("k".into(), "Some(-3)".into()),
    ];
    let Answer::Sat(mut got) = solve(&s, o, 1) else {
        panic!()
    };
    got.sort();
    assert_eq!(got, want);

    // H94: strings in SMT-LIB 2.6's spelling (`""` a quote, `\u{..}` an escape) become `\u{..}`
    // codes past printable ASCII; sequences become lists.
    let src = "#[ensures(s.len() + xs.len() >= 0)]\nfn f(s: Str, xs: List<Int>) -> Int { 0 }\n";
    let os = obs(src, "f");
    let o = os.iter().find(|o| o.kind == Kind::Ensures(0)).unwrap();
    let gen = |p: &str| {
        (o.names.iter())
            .find(|(_, n)| *n == Name::Param(p.into()))
            .map(|(g, _)| g.clone())
            .unwrap()
    };
    let (sv, xv) = (gen("s"), gen("xs"));
    let model = format!(
        "(\n  (define-fun {sv} () String\n    \"\\u{{5c}}u{{41}}\"\"\\u{{c3}}\\u{{a9}}\")\n  (define-fun {xv} () (Seq Int)\n    (seq.++ (seq.unit 1) (seq.++ (seq.unit (- 2)) (as seq.empty (Seq Int)))))\n)\n"
    );
    std::fs::write(fakes().join("model.txt"), &model).unwrap();
    let Answer::Sat(mut got) = solve(&s, o, 1) else {
        panic!()
    };
    got.sort();
    let want = vec![
        ("s".to_string(), "\"\\u{5c}u{41}\\u{22}\\u{c3}\\u{a9}\"".to_string()),
        ("xs".into(), "[1, -2]".into()),
    ];
    assert_eq!(got, want);
}

#[test]
fn find_names_a_missing_path_and_refuses_any_binary_but_the_pinned_build() {
    let v = version();
    let missing = Path::new("/nonexistent/z3");
    assert_eq!(
        find(Some(missing)),
        Err(format!("no solver: z3 {v} not found at /nonexistent/z3"))
    );
    // A script printing the pinned version is not the pinned build: refused unrun.
    fake("unsat");
    let p = fakes().join("unsat");
    let sha: String = (lang::digest::sha256(&std::fs::read(&p).unwrap()).iter())
        .map(|b| format!("{b:02x}"))
        .collect();
    let pin = pinned_sha256().expect("CI's platforms are pinned");
    assert_eq!(
        find(Some(&p)),
        Err(format!(
            "{} is not the pinned z3 {v} build (sha256 {sha}, pinned {pin})",
            p.display()
        ))
    );
    assert_eq!(prove::FIND_HINT, "tools/install-z3.sh, or --solver PATH");
}

#[test]
fn the_pinned_z3_runs_from_a_private_copy() {
    let Some(z3) = pinned::z3() else { return };
    assert_eq!(Some(z3.binary_sha256.as_str()), pinned_sha256());
    // Each `find` copies the verified bytes; the copy goes with the last clone.
    let s = find(Some(&z3.path)).unwrap();
    assert_eq!(solve(&s, &add_o2(), rlimit()), solve(z3, &add_o2(), rlimit()));
}

#[test]
fn the_pinned_z3_finds_models_cores_and_its_limit() {
    let Some(z3) = pinned::z3() else { return };
    assert_eq!(z3.version, version());
    assert_eq!(z3.binary_sha256.len(), 64);
    // `a + b` past i64: the model's values overflow.
    let Answer::Sat(m) = solve(z3, &add_o2(), rlimit()) else {
        panic!()
    };
    let get = |p: &str| m.iter().find(|(k, _)| k == p).unwrap().1.parse::<i128>().unwrap();
    assert!(
        get("a") >= 0 && get("b") >= 0 && get("a") + get("b") > i64::MAX as i128,
        "{m:?}"
    );
    // A struct's fields and an `Option`'s variant, as z3 prints them.
    let o = obs(SRC, "bump").into_iter().find(|o| o.kind == Kind::NoStop).unwrap();
    let Answer::Sat(m) = solve(z3, &o, rlimit()) else {
        panic!()
    };
    let paths: Vec<&str> = m.iter().map(|(p, _)| p.as_str()).collect();
    assert!(paths.contains(&"j.tries") && paths.contains(&"k"), "{m:?}");
    let k = &m.iter().find(|(p, _)| p == "k").unwrap().1;
    assert!(k.starts_with("Some(") && !k.contains("c0"), "{m:?}");
    // Two contradictory `requires`: the core names both.
    let v = &obs(SRC, "two")[0];
    assert_eq!(v.kind, Kind::Vacuity);
    let r = run(z3, v, rlimit());
    assert_eq!(r.answer, Answer::Unsat);
    assert_eq!(r.core, [Source::Requires(0), Source::Requires(1)]);
    // A spent resource limit is `unknown`, the same on every run.
    let o = &obs(SRC, "add")[2];
    assert_eq!(o.kind, Kind::Ensures(0));
    let a = run(z3, o, 1);
    assert_eq!(a.answer, Answer::Unknown("rlimit 1 reached".into()));
    assert_eq!((a.strategy, a.simplify_rlimit.is_some()), (Strategy::Plain, true));
    assert_eq!(a, run(z3, o, 1));
}
