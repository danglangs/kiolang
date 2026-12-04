//! L58: `#[invariant(e)]` before `while` and `for i in a..b`, checked by the interpreter at
//! every loop head.
use lang::eval::run_module;
use lang::lower::lower_entry;
use lang::{check, Caps, ClauseKind, RunErr, Value};

mod common;

/// No capabilities; `clause_calls` as given (H101's witness runs set it).
struct NoCaps(bool);
impl Caps for NoCaps {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }

    fn clause_calls(&self) -> bool {
        self.0
    }
}

struct Deadline(u32);
impl Caps for Deadline {
    fn has(&self, _: &str, _: &str) -> bool {
        false
    }

    fn call(&mut self, _: &str, _: &str, _: Vec<Value>) -> Result<Value, String> {
        Err("no capabilities granted".to_string())
    }

    fn tick(&mut self) -> Result<(), String> {
        self.0 = self.0.checked_sub(1).ok_or_else(|| "deadline exceeded".to_string())?;
        Ok(())
    }
}

fn rejects(src: &str, msg: &str, hint: &str, at: &str) {
    let diags = lang::check_files_for_tests(&[("main", src)], &common::caps()).expect_err("should be rejected");
    assert_eq!(diags.len(), 1, "{src}\n{diags:?}");
    let d = &diags[0];
    let found = (
        d.msg.as_str(),
        d.hint.as_deref().unwrap_or(""),
        &src[d.span.start..d.span.end],
    );
    assert_eq!(found, (msg, hint, at), "{src}");
}

fn run_with(src: &str, caps: impl Caps + 'static) -> Result<Value, RunErr> {
    let p = lang::check_files_for_tests(&[("main", src)], &common::caps()).unwrap_or_else(|d| panic!("{src}\n{d:?}"));
    let m = lower_entry(&p, &common::caps(), "main");
    let mut caps = caps;
    common::big_stack(move || run_module(&m, &mut caps))
}

fn run(src: &str) -> Result<Value, RunErr> {
    run_with(src, NoCaps(false))
}

/// The error of running `main`: its message and the source its span covers.
fn fails(src: &str) -> (String, String) {
    let e = run(src).expect_err("should fail");
    (e.msg, src[e.span.start..e.span.end].to_string())
}

#[test]
fn a_while_invariant_is_checked_on_entry_after_each_iteration_and_at_the_final_head() {
    let entry = "fn main() -> Int {
    let mut i = 0;
    #[invariant(i > 0)]
    while i < 5 { i += 1; }
    i
}";
    assert_eq!(
        fails(entry),
        (
            "contract violated: `invariant i > 0` of main, on entry\n  i = 0".to_string(),
            "#[invariant(i > 0)]".to_string()
        )
    );
    let middle = "fn main() -> Int {
    let mut i = 0;
    #[invariant(i <= 3)]
    while i < 5 { i += 1; }
    i
}";
    assert_eq!(
        fails(middle).0,
        "contract violated: `invariant i <= 3` of main, after iteration 4\n  i = 4"
    );
    // The head before the test that ends the loop is checked too.
    let last = "fn main() -> Int {
    let mut i = 0;
    #[invariant(i < 3)]
    while i < 3 { i += 1; }
    i
}";
    assert_eq!(
        fails(last).0,
        "contract violated: `invariant i < 3` of main, after iteration 3\n  i = 3"
    );
    // Held at every head: the value, with several invariants.
    let holds = "fn main() -> Int {
    let mut i = 0;
    let mut s = 0;
    #[invariant(i >= 0 && i <= 4)]
    #[invariant(s == i * 2)]
    while i < 4 { i += 1; s += 2; }
    s
}";
    assert_eq!(run(holds), Ok(Value::Int(8)));
}

#[test]
fn a_range_loops_variable_at_a_head_is_the_next_value() {
    // After the iteration with `i = n`, `s` is 0 + .. + n and `i` is n + 1.
    let sum = "fn main() -> Int {
    let mut s = 0;
    #[invariant(s == i * (i - 1) / 2)]
    for i in 0..5 { s += i; }
    s
}";
    assert_eq!(run(sum), Ok(Value::Int(10)));
    // `b` at the final head.
    let exit = "fn main() -> Int {
    let mut s = 0;
    #[invariant(i < 5)]
    for i in 2..5 { s += i; }
    s
}";
    assert_eq!(
        fails(exit).0,
        "contract violated: `invariant i < 5` of main, after iteration 3\n  i = 5"
    );
    // An empty range `5..3`: `i` is `a` at its only head (open_questions 1058).
    let empty = "fn main() -> Int {
    let mut s = 0;
    #[invariant(i == 5)]
    for i in 5..3 { s += i; }
    s
}";
    assert_eq!(run(empty), Ok(Value::Int(0)));
    assert_eq!(
        fails(&empty.replace("i == 5", "i == 3")).0,
        "contract violated: `invariant i == 3` of main, on entry\n  i = 5"
    );
}

#[test]
fn continue_is_checked_and_break_and_return_are_not() {
    let cont = "fn main() -> Int {
    let mut i = 0;
    let mut k = 0;
    #[invariant(k < 2)]
    while i < 5 {
        i += 1;
        if i < 4 { k += 1; continue; }
    }
    k
}";
    assert_eq!(
        fails(cont).0,
        "contract violated: `invariant k < 2` of main, after iteration 2\n  k = 2"
    );
    let brk = "fn main() -> Int {
    let mut k = 0;
    #[invariant(k == 0)]
    while true { k = 1; break; }
    k
}";
    assert_eq!(run(brk), Ok(Value::Int(1)));
    let ret = "fn f() -> Int {
    let mut k = 0;
    #[invariant(k == 0)]
    for i in 0..10 { k = i + 1; return k; }
    k
}
fn main() -> Int { f() }";
    assert_eq!(run(ret), Ok(Value::Int(1)));
}

#[test]
fn the_iteration_counts_for_an_outer_and_an_inner_loop_entered_twice() {
    let inner = "fn main() -> Int {
    let mut total = 0;
    for i in 0..3 {
        let mut j = 0;
        #[invariant(j < 2 || i < 1)]
        while j < 3 { j += 1; total += 1; }
    }
    total
}";
    assert_eq!(
        fails(inner).0,
        "contract violated: `invariant j < 2 || i < 1` of main, after iteration 2\n  j = 2\n  i = 1"
    );
    let outer = "fn main() -> Int {
    let mut total = 0;
    #[invariant(total < 5)]
    for i in 0..3 {
        let mut j = 0;
        while j < 3 { j += 1; total += 1; }
    }
    total
}";
    assert_eq!(
        fails(outer).0,
        "contract violated: `invariant total < 5` of main, after iteration 2\n  total = 6"
    );
}

#[test]
fn a_violation_shows_a_local_a_field_path_and_the_loop_variable() {
    let src = "struct P { n: Int }
fn main() -> Int {
    let mut p = P { n: 0 };
    let mut c = 0;
    #[invariant(p.n + c <= i)]
    for i in 0..3 { p.n = p.n + 1; c += 1; }
    c
}";
    assert_eq!(
        fails(src),
        (
            "contract violated: `invariant p.n + c <= i` of main, after iteration 1\n  p.n = 1\n  c = 1\n  i = 1"
                .to_string(),
            "#[invariant(p.n + c <= i)]".to_string()
        )
    );
    // In a closure, the function the closure is written in is named.
    let closure = "fn f() -> Int {
    let g = |n: Int| { let mut i = 0; #[invariant(i < 1)] while i < n { i += 1; } i };
    g(2)
}
fn main() -> Int { f() }";
    assert_eq!(
        fails(closure).0,
        "contract violated: `invariant i < 1` of f, after iteration 1\n  i = 1"
    );
}

#[test]
fn a_stop_inside_an_invariant_is_a_stopped_clause_and_a_limit_stays_the_limit() {
    let src = "fn main() -> Int {
    let xs: List<Int> = [];
    #[invariant(xs[i] >= 0)]
    for i in 0..1 { }
    1
}";
    let (msg, at) = fails(src);
    assert!(msg.starts_with("contract clause stopped: "), "{msg}");
    assert_eq!(at, "#[invariant(xs[i] >= 0)]");
    let slow = "fn slow(n: Int) -> Bool { let mut i = 0; while i < n { i += 1; } true }
fn main() -> Int {
    let mut k = 0;
    #[invariant(slow(1000))]
    while k < 1 { k += 1; }
    k
}";
    let e = run_with(slow, Deadline(50)).unwrap_err();
    assert_eq!(e.msg, "deadline exceeded");
    assert!(e.limit);
    assert_eq!(run_with(slow, Deadline(100_000)), Ok(Value::Int(1)));
}

#[test]
fn a_loop_in_a_function_a_clause_calls_is_checked_only_under_clause_calls() {
    let src = "fn count(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i < 2)]
    while i < n { i += 1; }
    i
}
#[ensures(result == count(n))]
fn f(n: Int) -> Int { n }
fn main() -> Int { f(3) }";
    assert_eq!(run(src), Ok(Value::Int(3)));
    let e = run_with(src, NoCaps(true)).unwrap_err();
    assert!(
        e.msg.contains("`invariant i < 2` of count, after iteration 2"),
        "{}",
        e.msg
    );
    // Called from the body, it is checked in every run.
    let body = src.replace("fn main() -> Int { f(3) }", "fn main() -> Int { count(3) }");
    assert!(fails(&body)
        .0
        .starts_with("contract violated: `invariant i < 2` of count, after iteration 2"));
}

#[test]
fn an_invariant_names_the_scope_at_the_loop() {
    // Parameters, earlier locals, outer loops' variables, constants, closures and calls; locals
    // named as clause words are those locals (open_questions 1064).
    let src = "const MAX: Int = 10;
fn small(n: Int) -> Bool { n <= MAX }
fn f(n: Int) -> Int {
    let result = 0;
    let old = 1;
    let requires = 2;
    let ensures = 3;
    let invariant = 4;
    let mut s = 0;
    for a in 0..2 {
        #[invariant(small(s) && a >= 0 && n > 0 && [s].all(|x| x >= result))]
        #[invariant(old + requires + ensures + invariant == 10)]
        for b in 0..n { s += 1; }
    }
    s
}
fn main() -> Int { f(3) }";
    assert_eq!(run(src), Ok(Value::Int(6)));
    // A test and a function taking a capability may hold one; it names no capability.
    let test = "fn main() {}
fn copy(d: Dir) -> Int { let mut i = 0; #[invariant(i <= 2)] while i < 2 { i += 1; } i }
#[test]
fn t() { let mut i = 0; #[invariant(i <= 2)] while i < 2 { i += 1; } assert(i == 2, \"two\"); }";
    lang::check_files_for_tests(&[("main", test)], &common::caps()).unwrap();
}

#[test]
fn an_invariant_is_a_pure_bool_as_a_clause_is() {
    let wrap = |inv: &str| {
        format!("fn main() {{\n    let mut i = 0;\n    #[invariant({inv})]\n    while i < 2 {{ i += 1; }}\n}}")
    };
    rejects(&wrap("i + 1"), "expected Bool, found Int", "", "i + 1");
    rejects(&wrap("j > 0"), "unknown name `j`", "did you mean `i`?", "j");
    let hint = "a clause is the condition itself: write the `Bool` expression";
    rejects(
        &wrap("{ assert(i >= 0, \"i\"); true }"),
        "`assert` is not allowed in an invariant",
        hint,
        "assert(i >= 0, \"i\")",
    );
    rejects(
        &wrap("{ assert_eq(i, i); true }"),
        "`assert_eq` is not allowed in an invariant",
        hint,
        "assert_eq(i, i)",
    );
    let in_test = |inv: &str| {
        format!("fn main() {{}}\n#[test]\nfn t() {{\n    let mut i = 0;\n    #[invariant({inv})]\n    while i < 2 {{ i += 1; }}\n}}")
    };
    rejects(
        &in_test("{ assume(i >= 0); true }"),
        "`assume` is not allowed in an invariant",
        hint,
        "assume(i >= 0)",
    );
    let hint = "use `match`, `is_some()`, `is_ok()` or `unwrap_or`";
    for (inv, name, at) in [
        ("Some(i).unwrap() >= 0", "unwrap", "Some(i).unwrap()"),
        ("Some(i).expect(\"i\") >= 0", "expect", "Some(i).expect(\"i\")"),
        ("Err(i).unwrap_err() >= 0", "unwrap_err", "Err(i).unwrap_err()"),
    ] {
        let src = in_test(inv).replace(
            "let mut i = 0;",
            "let mut i = 0;\n    let x: Result<Str, Int> = Err(0);",
        );
        let src = src.replace("Err(i).unwrap_err()", "x.unwrap_err()");
        let at = at.replace("Err(i).unwrap_err()", "x.unwrap_err()");
        rejects(&src, &format!("`{name}` is not allowed in an invariant"), hint, &at);
    }
    rejects(
        &wrap("[i].all(|x| { return x >= 0; })"),
        "`return` is not allowed in an invariant",
        "a clause is one `Bool` expression: write the condition, with `if` or `match` for cases",
        "return x >= 0;",
    );
    rejects(
        &wrap("[Some(i)].all(|x| { x? > 0 })"),
        "`?` is not allowed in an invariant",
        "a clause is one `Bool` expression: match on the `Option` or `Result` instead \
         (`match result { Some(v) => .., None => .. }`)",
        "x?",
    );
    // A `break` in one would leave the loop around it.
    let src = "fn main() {\n    for k in 0..2 {\n        let mut i = 0;\n        #[invariant({ break; true })]\n        while i < 2 { i += 1; }\n    }\n}";
    rejects(
        src,
        "`break` outside a loop",
        "use `return` to leave a function",
        "break;",
    );
    // `mod tests` is test code: refused outside tests, and a test's loops may call its helpers.
    let main = "mod tests;\nfn f() -> Int { let mut i = 0; #[invariant(tests::ok(i))] while i < 2 { i += 1; } i }\nfn main() { f(); }";
    let files = [("main", main), ("tests", "pub fn ok(n: Int) -> Bool { n >= 0 }")];
    let diags = lang::check_files_for_tests(&files, &common::caps()).expect_err("should be rejected");
    assert_eq!(diags[0].msg, "`tests::ok` is in `mod tests`; only tests may use it");
    assert_eq!(
        diags[0].hint.as_deref(),
        Some("move what non-test code needs out of `mod tests` into another module")
    );
    let test = "mod tests;\nfn main() {}\n#[test]\nfn t() { let mut i = 0; #[invariant(tests::ok(i))] while i < 2 { i += 1; } }";
    let files = [("main", test), ("tests", "pub fn ok(n: Int) -> Bool { n >= 0 }")];
    lang::check_files_for_tests(&files, &common::caps()).unwrap();
}

#[test]
fn every_new_refusal_with_its_hint() {
    let hint = "an invariant is checked only in tests: read what it needs into a local before the loop";
    rejects(
        "fn ok(d: Dir) -> Bool { true }\nfn main(out: Dir) {\n    let mut i = 0;\n    #[invariant(ok(out))]\n    while i < 2 { i += 1; }\n}",
        "an invariant cannot use a capability: `out` is a `Dir`",
        hint,
        "out",
    );
    rejects(
        "struct Env { out: Dir }\nfn f(env: Env) {\n    let mut i = 0;\n    #[invariant(i >= 0 && env.out == env.out)]\n    while i < 2 { i += 1; }\n}\nfn main() {}",
        "an invariant cannot use a capability: `env` is a `Env`",
        hint,
        "env",
    );
    rejects(
        "fn f(g: fn(Dir) -> Bool) {\n    let mut i = 0;\n    #[invariant({ let h = g; true })]\n    while i < 2 { i += 1; }\n}\nfn main() {}",
        "an invariant cannot use a capability: `g` is a `fn(Dir) -> Bool`",
        hint,
        "g",
    );
    let wrap = |inv: &str| {
        format!("fn main() {{\n    let mut n = 0;\n    #[invariant({inv})]\n    while n < 2 {{ n += 1; }}\n}}")
    };
    rejects(
        &wrap("result > 0"),
        "`result` is the return value, known only in `ensures`",
        "an invariant is about the loop's state: name the locals",
        "result",
    );
    rejects(
        &wrap("old(n) <= n"),
        "there is no `old(..)`",
        "copy the value into a local before the loop (`let n0 = n;`) and name that",
        "old",
    );
    rejects(
        "fn main() {\n    let xs = [1, 2];\n    #[invariant(true)]\n    for x in xs { }\n}",
        "an invariant needs a `for` over a range",
        "write `for i in 0..xs.len() { let x = xs[i]; .. }` and name `i` in the invariant",
        "#[invariant(true)]",
    );
    rejects(
        "fn main() {\n    #[invariant(true)]\n    loop { break; }\n}",
        "an invariant goes on a `while` or `for i in a..b` loop",
        "a `loop` has no test to hold before: write `while cond { .. }`",
        "#[invariant(true)]",
    );
    let hint = "put it on the line before `while` or `for`";
    rejects(
        "fn main() {\n    #[invariant(true)]\n    let x = 1;\n}",
        "an invariant goes on a loop",
        hint,
        "#[invariant(true)]",
    );
    rejects(
        "fn main() {\n    let x = 1;\n    #[invariant(x > 0)]\n}",
        "an invariant goes on a loop",
        hint,
        "#[invariant(x > 0)]",
    );
    rejects(
        "#[invariant(true)]\nfn f() {}\nfn main() {}",
        "an invariant goes on a loop inside a function",
        "a function's promise is `#[ensures(..)]`; an invariant goes before `while` or `for` in its body",
        "#[invariant(true)]",
    );
    rejects(
        "fn main() {\n    let mut i = 0;\n    #[invariant(true)]\n    #[derive(Debug)]\n    while i < 2 { i += 1; }\n}",
        "unknown attribute `#[derive(..)]`",
        "kio's attributes are `#[test]`, `#[requires(..)]`, `#[ensures(..)]` and `#[invariant(..)]`",
        "#[derive(Debug)]",
    );
    rejects(
        "fn main() {\n    let mut i = 0;\n    #[invariant(true)]\n    #[requires(i > 0)]\n    #[invariant(i >= 0)]\n    while i < 2 { i += 1; }\n}",
        "a contract clause goes on a function",
        "put it on the line before a function at the top level of a file",
        "#[requires(i > 0)]",
    );
    let hint = "move the loop into a function the clause calls";
    rejects(
        "#[ensures({ let mut i = 0; #[invariant(i >= 0)] while i < 2 { i += 1; } i == 2 })]\nfn f(n: Int) -> Int { n }\nfn main() {}",
        "an invariant inside a contract clause is never checked",
        hint,
        "#[invariant(i >= 0)]",
    );
    rejects(
        "fn main() {\n    let mut i = 0;\n    #[invariant({ let mut j = 0; #[invariant(j >= 0)] while j < 2 { j += 1; } j == 2 })]\n    while i < 2 { i += 1; }\n}",
        "an invariant inside a contract clause is never checked",
        hint,
        "#[invariant(j >= 0)]",
    );
}

#[test]
fn kio_check_notes_invariants_with_and_without_a_contract() {
    let src = "#[requires(n >= 0)]
#[ensures(result == n)]
fn f(n: Int) -> Int {
    let mut i = 0;
    #[invariant(i <= n)]
    #[invariant(i >= 0)]
    while i < n { i += 1; }
    i
}
fn g(n: Int) -> Int {
    let mut s = 0;
    #[invariant(s >= 0)]
    for i in 0..n { s += i; }
    s
}
fn main() -> Int { f(2) + g(3) }";
    let p = check(src, &common::caps()).unwrap();
    assert_eq!(
        lang::shown_report(&p),
        "main : none\nf    : none  (contract: 2 clauses, 2 invariants, checked in tests)\ng    : none  (1 invariant, checked in tests)"
    );
    assert!(lang::report(&p).lines().all(|l| !l.contains("invariant")));
}

#[test]
fn contract_clauses_list_invariants_by_loop() {
    let src = "#[ensures(result >= 0)]
fn f(n: Int) -> Int {
    let mut s = 0;
    let k = 1;
    #[invariant(s >= 0)]
    for i in 0..n {
        let mut j = 0;
        #[invariant(j <= i)]
        #[invariant(k == 1)]
        while j < i { j += 1; s += 1; }
    }
    let mut xs: List<Int> = [];
    #[invariant(xs.len() <= 3)]
    while xs.len() < 3 { xs.push(1); }
    s
}
fn main() -> Int { f(3) }";
    let p = check(src, &common::caps()).unwrap();
    let clauses = lang::contract_clauses(&p);
    let got: Vec<_> = clauses
        .iter()
        .map(|c| (c.kind, c.loop_index, c.index, c.text.as_str(), c.vacuous, c.ops.len()))
        .collect();
    assert_eq!(
        got,
        vec![
            (ClauseKind::Ensures, 0, 1, "result >= 0", false, 1),
            (ClauseKind::Invariant, 1, 1, "s >= 0", false, 1),
            (ClauseKind::Invariant, 2, 1, "j <= i", false, 1),
            (ClauseKind::Invariant, 2, 2, "k == 1", true, 1),
            (ClauseKind::Invariant, 3, 1, "xs.len() <= 3", false, 1),
        ]
    );
    assert_eq!(clauses[3].kind(), "invariant");
    // An invariant's operators are its own sites, not the body's.
    assert_eq!(lang::operators(&p, "f").len(), 2);
}
