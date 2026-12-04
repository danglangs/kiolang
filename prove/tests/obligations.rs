//! H79: obligations for one function (contracts.md 3.2). Golden query texts for six functions
//! (prove/tests/obligations/*.smt2; `KIO_BLESS=1` rewrites them), the text and hash unchanged
//! under renaming and across runs, no program identifier or literal in any query.

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
mod pinned;

use prove::{obligations, Assumption, Kind, Obligation};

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

/// Each obligation: its kind, where it points and the source there, its assumptions, its query.
fn dump(src: &str, os: &[Obligation]) -> String {
    let mut out = String::new();
    for o in os {
        let (line, col) = line_col(src, o.span.start);
        let at = &src[o.span.start..o.span.end];
        out.push_str(&format!(
            "; {:?} {line}:{col} `{at}` {:?}\n{}\n",
            o.kind, o.assumes, o.query
        ));
    }
    out
}

const SRC: &str = "enum Shape { Dot, Square(Int), Rect(Int, Int) }

struct Job { id: Int, name: Str, tries: Int }

fn ok(j: Job) -> Bool { j.tries >= 0 && j.tries <= 10 }

fn double(n: Int) -> Int { n * 2 }

#[requires(a >= 0 && b >= 0)]
#[ensures(result >= a)]
fn add(a: Int, b: Int) -> Int { a + b }

#[requires(s != Shape::Dot)]
#[ensures(result >= 0)]
fn area(s: Shape) -> Int {
    match s {
        Shape::Dot => 0,
        Shape::Square(n) => if n < 0 { 0 } else { n },
        Shape::Rect(w, h) => { if w < 0 || h < 0 { return 0; } w.min(h) }
    }
}

#[ensures(result.is_none() || x.is_some())]
fn bump(x: Option<Int>) -> Option<Int> {
    let n = x?;
    if n > 100 { return None; }
    Some(n + 1)
}

#[requires(ok(j))]
#[ensures(result.id == j.id && result.tries == j.tries + 1)]
fn retry(j: Job) -> Job {
    let mut k = j;
    k.tries += 1;
    k
}

#[requires(j.name.len() > 0)]
#[ensures(result.name == j.name && result.name.len() > 0)]
fn reset(j: Job) -> Job { Job { id: j.id, name: j.name, tries: 0 } }

#[requires(double(n) > 0)]
#[ensures(result > 1)]
fn twice(n: Int) -> Int { n * 2 }
";

#[test]
fn golden_queries() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/obligations");
    for name in ["add", "area", "bump", "retry", "reset", "twice"] {
        let got = dump(SRC, &obs(SRC, name));
        let path = format!("{dir}/{name}.smt2");
        if std::env::var_os("KIO_BLESS").is_some() {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(&path, &got).unwrap();
        }
        let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(got, want, "{name}: KIO_BLESS=1 rewrites prove/tests/obligations");
    }
}

#[test]
fn kinds_and_assumptions() {
    let kinds = |name| {
        obs(SRC, name)
            .into_iter()
            .map(|o| (o.kind, o.assumes))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds("add"),
        [
            (Kind::Vacuity, vec![]),
            (Kind::NoStop, vec![]),
            (Kind::Ensures(0), vec![])
        ]
    );
    // `ok`, the `requires`' helper, unfolded: every obligation after it names its body.
    let ok = || vec![Assumption::Unfold { function: "ok".into() }];
    assert_eq!(
        kinds("retry"),
        [
            (Kind::Vacuity, ok()),
            (Kind::NoStop, ok()),
            (
                Kind::ClauseStop {
                    requires: false,
                    index: 0
                },
                ok()
            ),
            (Kind::Ensures(0), ok()),
        ]
    );
    // `double`'s `*` is unfolded and checked as an O4 of the `requires`, at its span in `double`.
    let r0 = Kind::ClauseStop {
        requires: true,
        index: 0,
    };
    let double = || {
        vec![Assumption::Unfold {
            function: "double".into(),
        }]
    };
    assert_eq!(
        kinds("twice"),
        [
            (Kind::Vacuity, double()),
            (r0.clone(), double()),
            (Kind::NoStop, double()),
            (Kind::Ensures(0), double())
        ]
    );
    let o4 = &obs(SRC, "twice")[1];
    assert_eq!(line_col(SRC, o4.span.start), (7, 30));
}

/// The words a query may hold beside generated names and numerals.
const WORDS: &[&str] = &[
    "set-logic",
    "ALL",
    "declare-sort",
    "declare-datatypes",
    "declare-fun",
    "declare-const",
    "define-fun",
    "assert",
    "check-sat",
    "set-option",
    ":produce-unsat-cores",
    "!",
    ":named",
    "Int",
    "Bool",
    "true",
    "false",
    "and",
    "or",
    "not",
    "=>",
    "ite",
    "=",
    "distinct",
    "<",
    "<=",
    ">",
    ">=",
    "+",
    "-",
    "*",
    "_",
    "is",
    // H94: strings of bytes and sequences; `""` the one string literal.
    "String",
    "Seq",
    "\"\"",
    "as",
    "str.from_code",
    "str.to_code",
    "str.++",
    "str.len",
    "str.at",
    "str.substr",
    "str.contains",
    "str.prefixof",
    "str.suffixof",
    "str.indexof",
    "str.<",
    "str.<=",
    "seq.empty",
    "seq.unit",
    "seq.++",
    "seq.len",
    "seq.nth",
    "seq.contains",
    "str.in_re",
    "re.*",
    "re.union",
    "re.++",
    "re.range",
];

/// Whether every token of `q` is a command, a generated name or a numeral.
fn only_generated(q: &str) -> Result<(), String> {
    for t in q
        .split(|c: char| c == '(' || c == ')' || c.is_whitespace())
        .filter(|t| !t.is_empty())
    {
        let generated = t.len() > 1 && "vfTcsn".contains(&t[..1]) && t[1..].bytes().all(|b| b.is_ascii_digit());
        if !(generated || WORDS.contains(&t) || t.bytes().all(|b| b.is_ascii_digit())) {
            return Err(format!("`{t}` in\n{q}"));
        }
    }
    Ok(())
}

#[test]
fn no_identifier_or_literal_reaches_a_query() {
    let src = "struct Job { id: Int, name: Str }

fn named(j: Job) -> Bool {
    let mut i = 0;
    while i < j.name.len() { i = i + 1; }
    i > 0
}

#[requires(named(j))]
#[ensures(result == (j.name == \"a) (assert false\"))]
fn is_a(j: Job) -> Bool {
    match j.name { \"a) (assert false\" => true, \"b\" => false, _ => j.id == 0 - 1 }
}
";
    let os = obs(src, "is_a");
    assert_eq!(os.len(), 3, "{}", dump(src, &os));
    assert_eq!(os[0].kind, Kind::Vacuity);
    assert_eq!(os[2].assumes, [Assumption::Opaque { call: "named".into() }]);
    for o in &os {
        assert!(
            !o.query.replace("\"\"", "").contains('"') && !o.query.contains("assert false"),
            "{}",
            o.query
        );
        only_generated(&o.query).unwrap();
    }
    for name in ["add", "area", "bump", "retry", "reset", "twice"] {
        for o in obs(SRC, name) {
            only_generated(&o.query).unwrap();
        }
    }
}

#[test]
fn renaming_keeps_every_query_and_hash_and_two_runs_agree() {
    let renamed = SRC
        .replace("Shape", "Form")
        .replace("Square", "Sq")
        .replace("Job", "Task")
        .replace("tries", "attempts")
        .replace("fn ok(j", "fn valid(j")
        .replace("ok(j))", "valid(j))")
        .replace("double", "dbl")
        .replace("(x: Option", "(input: Option")
        .replace("x?", "input?")
        .replace("x.is_some", "input.is_some")
        .replace("(n: Int)", "(m: Int)")
        .replace("dbl(n)", "dbl(m)")
        .replace("{ n * 2 }", "{ m * 2 }");
    assert!(renamed.contains("fn valid(j: Task)") && renamed.contains("input?"));
    for name in ["add", "area", "bump", "retry", "reset", "twice"] {
        let a = obs(SRC, name);
        let b = obs(SRC, name);
        let c = obs(&renamed, name);
        assert_eq!(a.len(), c.len(), "{name}");
        for ((x, y), z) in a.iter().zip(&b).zip(&c) {
            assert_eq!((&x.query, x.hash), (&y.query, y.hash), "{name}: two runs");
            assert_eq!(x.query, z.query, "{name}: renamed");
            // An unfolded helper's name is in the identity (`unfold NAME SHA256`, H93).
            assert_eq!(x.hash == z.hash, x.assumes.is_empty(), "{name}: renamed");
        }
    }
    // No assumption: the version line, an empty line, the query.
    let mut bytes = b"kio-vc 5\n\n".to_vec();
    let o = &obs(SRC, "add")[0];
    bytes.extend_from_slice(o.query.as_bytes());
    assert_eq!(o.hash, lang::digest::sha256(&bytes));
}

#[test]
fn limits_ok_has_none_and_two_ensures_have_theirs() {
    let src = "struct Queue { lease_ms: Int, max_attempts: Int, backoff_ms: Int, max_backoff_ms: Int, table: Str }

fn limits_ok(q: Queue) -> Bool {
    q.lease_ms >= 1 && q.max_attempts >= 1 && q.backoff_ms >= 0 && q.backoff_ms <= q.max_backoff_ms
}

#[requires(limits_ok(q))]
#[ensures(result >= q.backoff_ms)]
#[ensures(result <= q.max_backoff_ms + 1)]
fn first(q: Queue, n: Int) -> Int { if n > 0 { q.backoff_ms + 1 } else { q.backoff_ms } }
";
    // Comparisons and `&&` add no obligation; only `+ - * -x abs` and clauses do.
    assert_eq!(obs(src, "limits_ok").len(), 0);
    let os = obs(src, "first");
    assert_eq!(os[0].kind, Kind::Vacuity);
    let os = &os[1..];
    let got: Vec<(Kind, String)> = os
        .iter()
        .map(|o| (o.kind.clone(), src[o.span.start..o.span.end].to_string()))
        .collect();
    assert_eq!(
        got,
        [
            (Kind::NoStop, "+".to_string()),
            (Kind::Ensures(0), "#[ensures(result >= q.backoff_ms)]".into()),
            (
                Kind::ClauseStop {
                    requires: false,
                    index: 1
                },
                "+".into()
            ),
            (Kind::Ensures(1), "#[ensures(result <= q.max_backoff_ms + 1)]".into()),
        ]
    );
    let unfold = Assumption::Unfold {
        function: "limits_ok".into(),
    };
    assert!(os
        .iter()
        .all(|o| o.assumes == [unfold.clone()] && o.function == "first"));
}

#[test]
fn refusals_pass_through() {
    let src = "#[ensures(result >= 0)]
fn f(n: Int) -> Int { let mut i = 0; while i < n { i = i + n.pow(2); } i }
";
    let (m, f) = module(src, "f");
    let rs = obligations(&m, f).expect_err("a power");
    assert_eq!(rs, prove::fragment(&m, f).unwrap_err());
}

#[test]
fn golden_answers() {
    // The pinned z3's answer to each obligation, in `obligations` order (Vacuity first). `add`
    // and `twice` overflow near 2^62 (`a + b`, `n * 2`); every other query holds.
    let want: [(&str, &[&str]); 6] = [
        ("add", &["sat", "sat", "unsat"]),
        ("area", &["sat", "unsat"]),
        ("bump", &["unsat", "unsat"]),
        ("retry", &["sat", "unsat", "unsat", "unsat"]),
        ("reset", &["sat", "unsat"]),
        ("twice", &["sat", "sat", "sat", "unsat"]),
    ];
    for (name, want) in want {
        let got: Option<Vec<String>> = obs(SRC, name).iter().map(pinned::answer).collect();
        if let Some(got) = got {
            assert_eq!(got, want, "{name}");
        }
    }
}
