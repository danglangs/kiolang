//! H78: the fragment (contracts.md 3.1). One test per row of the refusal table, asserting each
//! refusal's place, why and hint; the forms accepted; libs/jobqueue's `backoff`. Body calls: calls.rs.

use lang::ir::{FuncId, Module};
use lang::lower::lower_entry;
use lang::{check_files_for_tests, line_col, CapTable};
use prove::{fragment, helpers, Refusal};

const LOOP: &str = "a loop in a function the proof unfolds: its invariant would be proved at every call";
const LOOP_HINT: &str = "give the function a contract, so callers read that, or keep it tested";
const REC_HINT: &str =
    "keep the function `tested`; give it an `ensures` its callers can use (stage 4), or move the loop into a contracted helper";
const ARITH: &str = "not encoded yet (powers, shifts, bitwise and checked operations)";
const ARITH_HINT: &str = "rewrite with `+ - * / %` and comparisons, or keep the function tested";
const EQ: &str =
    "`NaN != NaN`; `Map`'s `==` ignores order while its iteration does not, so `==` is not equality to a solver";
const EQ_HINT: &str = "keep it tested; compare the fields that matter";
const CONTENTS: &str = "contents are not in the fragment";
const CONTENTS_HINT: &str = "move the text work into a contracted helper and use its `ensures`";
const FIRST_HINT: &str = "pass a closure or function only to `map`, `and_then`, `map_err` or `unwrap_or_else` on an `Option` or `Result`, or to `map`, `filter`, `all` or `any` on a `List` (`all`, `any` on `Bytes`); keep other uses in tested helpers";
const BUILTIN: &str = "not among the built-ins a proof reads";
const BUILTIN_HINT: &str = "keep it in a tested helper whose `ensures` states what the function needs; the built-ins a proof reads are W3's list in contracts.md \"Widening the fragment\" W.2";

/// `files` checked and lowered, with function `name` as the entry.
fn module(files: &[(&str, &str)], name: &str) -> (Module, FuncId) {
    let p = check_files_for_tests(files, &CapTable::v0()).unwrap_or_else(|d| panic!("{d:?}"));
    let m = lower_entry(&p, &CapTable::v0(), name);
    (m.clone(), m.main)
}

/// Each refusal of `name` in one-file program `src`: its line and column, the source it spans
/// (trimmed), why and hint.
fn refused(src: &str, name: &str) -> Vec<(usize, usize, String, String, String)> {
    let (m, f) = module(&[("main", src)], name);
    let rs = fragment(&m, f).expect_err("refused");
    rs.into_iter().map(|r| show(src, r)).collect()
}

fn show(src: &str, r: Refusal) -> (usize, usize, String, String, String) {
    assert!(!r.hint.is_empty());
    let (line, col) = line_col(src, r.span.start);
    let text = src[r.span.start..r.span.end].trim().to_string();
    (line, col, text, r.why, r.hint)
}

fn row(
    line: usize,
    col: usize,
    text: &str,
    form: &str,
    why: &str,
    hint: &str,
) -> (usize, usize, String, String, String) {
    (line, col, text.into(), format!("{form}: {why}"), hint.into())
}

#[test]
fn loops_are_encoded_in_the_body_and_refused_elsewhere() {
    // H102: the proved function's own loops (nested, `break`, `loop`) are in the fragment.
    let body = "#[ensures(result >= 0)]
fn f(n: Int) -> Int {
    let mut i = 0;
    while i < n { i = i + 1; for j in 0..3 { if j == 1 { break; } } }
    loop { break; }
    i
}
";
    let (m, f) = module(&[("main", body)], "f");
    assert_eq!(fragment(&m, f), Ok(()));
    // In a helper a clause unfolds: opaque, with the reason.
    let helper = "fn g(n: Int) -> Int {
    let mut i = 0;
    while i < n { i = i + 1; }
    i
}
#[ensures(result == g(n))]
fn f(n: Int) -> Int { n }
";
    let (m, f) = module(&[("main", helper)], "f");
    let h = helpers(&m, f).expect("in the fragment");
    let (_, r) = &h.opaque_why[0];
    let r = show(helper, r.clone());
    assert_eq!((r.0, r.1), (3, 5));
    assert!(r.2.starts_with("while"));
    assert_eq!(
        (r.3.as_str(), r.4.as_str()),
        (format!("a `while` loop: {LOOP}").as_str(), LOOP_HINT)
    );
    // In a clause, and in a closure the body applies.
    let clause = "#[ensures({ let mut i = 0; loop { break; } result == i })]
fn f(n: Int) -> Int { 0 }
";
    assert_eq!(
        refused(clause, "f"),
        [row(
            1,
            28,
            "loop { break; }",
            "a `loop`",
            "a loop inside a contract clause",
            "move it into a function the clause calls"
        )]
    );
    let closure = "#[ensures(result >= 0)]
fn f(x: Option<Int>) -> Int {
    x.map(|v| { let mut i = v; while i > 0 { i = i - 1; } i }).unwrap_or(0)
}
";
    let rs = refused(closure, "f");
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(
        (rs[0].3.as_str(), rs[0].4.as_str()),
        (
            "a `while` loop: a loop in a closure: the proof reads a closure's body where it is applied",
            "move the loop into the function's body, or into a helper with a contract"
        )
    );
}

#[test]
fn recursion_and_a_call_cycle_are_refused_at_the_call() {
    let src = "#[requires(n >= 0)]
fn f(n: Int) -> Int { if n == 0 { 0 } else { f(n - 1) + 1 } }

#[requires(n >= 0)]
fn g(n: Int) -> Int { h(n) }

fn h(n: Int) -> Int { if n > 0 { g(n - 1) } else { 0 } }
";
    let why = "the proof would assume what it proves";
    assert_eq!(
        refused(src, "f"),
        [row(2, 46, "f(n - 1)", "a recursive call to `f`", why, REC_HINT)]
    );
    assert_eq!(
        refused(src, "g"),
        [row(5, 23, "h(n)", "a call to `h`, which calls `g`", why, REC_HINT)]
    );
}

#[test]
fn pow_is_refused_at_the_method_and_division_is_not() {
    let src = "#[requires(b > 0)]
fn f(a: Int, b: Int) -> Int { a / b + a % b + a.pow(2) }
";
    assert_eq!(
        refused(src, "f"),
        [row(2, 47, "a.pow(2)", "`.pow()`", ARITH, ARITH_HINT),]
    );
}

#[test]
fn equality_on_a_map_or_a_float_and_float_operations_are_refused() {
    let src = "struct P { x: Float }

#[ensures(result)]
fn f(m: Map<Str, Int>, n: Map<Str, Int>) -> Bool { m == n }

#[ensures(result)]
fn g(p: P, q: P) -> Bool { p != q }

#[ensures(result > 0.0)]
fn h(x: Float) -> Float { x + 1.0 }
";
    assert_eq!(
        refused(src, "f"),
        [row(4, 54, "==", "`==` on `Map<Str, Int>`", EQ, EQ_HINT)]
    );
    assert_eq!(
        refused(src, "g"),
        [row(7, 30, "!=", "`!=` on `P`, which holds a `Float`", EQ, EQ_HINT)]
    );
    // The clause's `>` and the body's `+`.
    let rs = refused(src, "h");
    assert_eq!(rs.len(), 2, "{rs:?}");
    assert_eq!(rs[0], row(9, 18, ">", "a `Float` operation", EQ, EQ_HINT));
    assert_eq!(rs[1], row(10, 29, "+", "a `Float` operation", EQ, EQ_HINT));
}

#[test]
fn str_and_list_contents_outside_h94_are_refused() {
    // `+`, `len`, indexing, `find` and `slice` are encoded (H94), `trim` and `rfind` uninterpreted
    // (H95); `Bytes.to_str`, `List.slice`, `push` on a field and `contains` on floats are not.
    let src = "struct R { xs: List<Int> }

#[requires(xs.len() > 0)]
fn f(s: Str, t: Str, xs: List<Int>, b: Bytes, fs: List<Float>) -> Int {
    let u = s + t;
    let v = u.trim();
    let w = s.rfind(t);
    let z = b.to_str();
    let ys = xs.slice(0, 1);
    let mut r = R { xs: xs };
    r.xs.push(1);
    let c = fs.contains(1.0);
    xs[0] + v.len() + b[0]
}
";
    assert_eq!(
        refused(src, "f"),
        [
            row(8, 13, "b.to_str()", "`.to_str()` on `Bytes`", BUILTIN, BUILTIN_HINT),
            row(
                9,
                14,
                "xs.slice(0, 1)",
                "`.slice()` on `List<Int>`",
                BUILTIN,
                BUILTIN_HINT
            ),
            row(11, 5, "r.xs.push(1)", "`.push()`", CONTENTS, CONTENTS_HINT),
            row(
                12,
                13,
                "fs.contains(1.0)",
                "`.contains()` on `List<Float>`, which holds a `Float`",
                EQ,
                EQ_HINT
            ),
        ]
    );
}

#[test]
fn closures_and_function_values_are_refused() {
    let src = "#[ensures(result >= n)]
fn f(n: Int) -> Int {
    let add = |x: Int| x + 1;
    add(n)
}
";
    // H95: the closure is refused where it is used other than by a combinator.
    let why = "not in the first fragment";
    assert_eq!(
        refused(src, "f"),
        [row(4, 5, "add(n)", "a call through a function value", why, FIRST_HINT)]
    );
}

#[test]
fn a_clause_calling_its_own_function_is_refused() {
    let src = "#[ensures(result == f(n))]
fn f(n: Int) -> Int { n }

#[ensures(result == twice(n))]
fn g(n: Int) -> Int { n + n }

fn twice(n: Int) -> Int { g(n) }
";
    let why = "the clause restates the function it specifies";
    assert_eq!(
        refused(src, "f"),
        [row(
            1,
            21,
            "f(n)",
            "a call to `f` in its own clause",
            why,
            "state the math in the clause, or in a helper that does not call `f`"
        )]
    );
    assert_eq!(
        refused(src, "g"),
        [row(
            4,
            21,
            "twice(n)",
            "a call to `twice`, which calls `g`",
            why,
            "state the math in the clause, or in a helper that does not call `g`"
        )]
    );
}

#[test]
fn a_form_no_table_names_is_refused() {
    let src = "#[ensures(result >= 0)]
fn f(n: Int) -> Int {
    assert(n >= 0, \"negative\");
    n
}
";
    assert_eq!(
        refused(src, "f"),
        [row(
            3,
            5,
            "assert(n >= 0, \"negative\")",
            "`assert`",
            "not in the first fragment",
            "keep the function `tested`, or do this in a helper whose `ensures` states what the function needs"
        )]
    );
}

#[test]
fn two_refusals_in_one_function_are_both_reported() {
    let src = "#[requires(b != 0)]
fn f(a: Int, b: Int) -> Int {
    let x = a.shl(b);
    a.pow(2) + x
}
";
    let rs = refused(src, "f");
    assert_eq!(rs.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), [(3, 13), (4, 5)]);
    assert_eq!(rs[0].3, format!("`.shl()`: {ARITH}"));
    assert_eq!(rs[1].3, format!("`.pow()`: {ARITH}"));
}

const QUEUE: &str =
    "struct Queue { lease_ms: Int, max_attempts: Int, backoff_ms: Int, max_backoff_ms: Int, table: Str }

enum State { Pending, Retry, Dead }

fn limits_ok(q: Queue) -> Bool {
    q.lease_ms >= 1 && q.max_attempts >= 1 && q.backoff_ms >= 0 && q.backoff_ms <= q.max_backoff_ms
}

fn named(q: Queue) -> Bool {
    let mut i = 0;
    while i < q.table.len() { i = i + 1; }
    i > 0
}

#[requires(limits_ok(q) && named(q))]
#[ensures(result >= q.backoff_ms)]
fn first(q: Queue) -> Int { q.backoff_ms.max(0).min(q.max_backoff_ms) }

#[ensures(result != State::Pending || s == State::Pending)]
fn next(s: State, dead: Bool) -> State {
    match s {
        State::Pending => if dead { State::Dead } else { State::Pending },
        State::Retry => { let t = if dead { State::Dead } else { State::Retry }; return t; }
        State::Dead => State::Dead,
    }
}

fn main_like(q: Queue) -> Option<Int> {
    let mut d = q.backoff_ms * 2 - -q.lease_ms;
    d = d + 1;
    if limits_ok(q) && q.table == \"jobs\" && q.table.len() > 0 { Some(d) } else { None }
}
";

#[test]
fn limits_ok_and_a_match_only_function_are_accepted() {
    for name in ["limits_ok", "next"] {
        let (m, f) = module(&[("main", QUEUE)], name);
        assert_eq!(fragment(&m, f), Ok(()), "{name}");
    }
}

#[test]
fn a_clause_unfolds_a_helper_in_the_fragment_and_keeps_the_rest_opaque() {
    let (m, f) = module(&[("main", QUEUE)], "first");
    let h = helpers(&m, f).expect("in the fragment");
    let names = |ids: &[FuncId]| -> Vec<String> { ids.iter().map(|g| m.funcs[g.0 as usize].name.clone()).collect() };
    assert_eq!(names(&h.unfold), ["limits_ok"]);
    assert_eq!(names(&h.opaque), ["named"]);
}

#[test]
fn a_body_call_to_an_uncontracted_function_is_unfolded_or_opaque() {
    // `main_like`: `let mut`, assignment, unary `-`, `==` and `len` on `Str` pass; `limits_ok` is
    // unfolded (H93).
    let (m, f) = module(&[("main", QUEUE)], "main_like");
    let h = helpers(&m, f).expect("in the fragment");
    let names = |ids: &[FuncId]| -> Vec<String> { ids.iter().map(|g| m.funcs[g.0 as usize].name.clone()).collect() };
    assert_eq!(names(&h.inline), ["limits_ok"]);
    assert!(h.opaque_body.is_empty());
}

/// libs/jobqueue, its root, and sqlmigrate, which it declares.
fn jobqueue() -> (String, Vec<(&'static str, String)>) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../libs");
    let read = |p: String| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let src = read(format!("{dir}/jobqueue/jobqueue.kio"));
    let files = vec![
        ("jobqueue", src.clone()),
        ("sqlmigrate", read(format!("{dir}/sqlmigrate/sqlmigrate.kio"))),
    ];
    (src, files)
}

#[test]
fn jobqueues_backoff_is_refused_at_its_own_call() {
    let (src, files) = jobqueue();
    let refs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let (m, f) = module(&refs, "backoff");
    let rs: Vec<_> = fragment(&m, f)
        .expect_err("loop")
        .into_iter()
        .map(|r| show(&src, r))
        .collect();
    // LIB69's clause naming `backoff` at `attempts - 1` (W5: its body loops, so it cannot unfold
    // there); the loop itself is encoded since H102.
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(
        (rs[0].0, rs[0].1, rs[0].2.as_str()),
        (119, 72, "backoff(q, attempts - 1)")
    );
    assert!(
        rs[0]
            .3
            .starts_with("a call to `backoff` in its own clause (its body has a `for` loop)"),
        "{}",
        rs[0].3
    );
}

#[test]
fn lang_has_no_dependency() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../lang/Cargo.toml")).unwrap();
    assert!(!toml.contains("dependencies"), "{toml}");
}
