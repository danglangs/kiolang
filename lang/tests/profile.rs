//! P10: the profile's accounting.

use lang::ir::Builtin;
use lang::profile::{builtin_name, Profile, Row};

fn row(p: &Profile, name: &str) -> Row {
    p.rows().into_iter().find(|(n, _)| *n == name).unwrap().1
}

#[test]
fn self_and_inclusive() {
    let mut p = Profile::default();
    let (main, f, g) = (p.row("main"), p.row("f"), p.row("g"));
    p.enter(main, 0);
    p.enter(f, 10);
    p.enter(f, 15); // f recursing
    p.enter(g, 20);
    p.exit(g, 50);
    p.exit(f, 60);
    p.exit(f, 70);
    p.exit(main, 100);
    assert_eq!(
        row(&p, "g"),
        Row {
            calls: 1,
            own: 30,
            inclusive: 30
        }
    );
    // Inclusive once, from the outer call: 60; self is 60 less g's 30.
    assert_eq!(
        row(&p, "f"),
        Row {
            calls: 2,
            own: 30,
            inclusive: 60
        }
    );
    assert_eq!(
        row(&p, "main"),
        Row {
            calls: 1,
            own: 40,
            inclusive: 100
        }
    );
    assert_eq!(p.rows().iter().map(|(_, r)| r.own).sum::<u64>(), 100);
}

#[test]
fn a_stopped_run_and_bad_hooks() {
    let mut p = Profile::default();
    let (main, f) = (p.row("main"), p.row("f"));
    p.enter(main, 0);
    p.enter(f, 5);
    p.exit(main, 6); // not the innermost: ignored
    p.enter(99, 7); // no such row: ignored
    p.exit(f, 4); // before its entry: ignored
    p.finish(20);
    assert_eq!(
        row(&p, "f"),
        Row {
            calls: 1,
            own: 15,
            inclusive: 15
        }
    );
    assert_eq!(
        row(&p, "main"),
        Row {
            calls: 1,
            own: 5,
            inclusive: 20
        }
    );
    let mut all = Profile::default();
    all.merge(&p);
    all.merge(&p);
    assert_eq!(
        row(&all, "main"),
        Row {
            calls: 2,
            own: 10,
            inclusive: 40
        }
    );
    assert_eq!(
        all.table(40, "fuel", Some(1)),
        "40 fuel; 1 of 2 functions and built-ins by self\n           self      %       inclusive      %       calls  function\n             30  75.0%              30  75.0%           2  f\n"
    );
}

#[test]
fn built_in_names() {
    assert_eq!(builtin_name(Builtin::StrSplit), "Str.split");
    assert_eq!(builtin_name(Builtin::JsonGetStr), "Json.get_str");
    assert_eq!(builtin_name(Builtin::IoErrToStr), "IoErr.to_str");
    assert_eq!(builtin_name(Builtin::StrFromBase64Url), "Str.from_base64_url");
}
