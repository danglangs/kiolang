use kio_host::{Interp, Kio, Limits};

/// A run's value, or its first error as (message, start, end).
type Run = Result<String, (String, usize, usize)>;

/// Enough fuel for the interpreter's 3 M loop.
fn limits() -> Limits {
    Limits {
        fuel: 20_000_000_000,
        // fib and the loop take seconds unoptimized; more under a test-heap runtime or loaded CI.
        timeout_secs: 120,
        ..Limits::default()
    }
}

fn compiled(src: &str) -> Run {
    match Kio::new(limits()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

fn interpreted(src: &str) -> Run {
    match Interp::new(limits()).unwrap().run(src, vec![]).unwrap() {
        Ok(out) => Ok(out.value),
        Err(d) => Err((d[0].message.clone(), d[0].start as usize, d[0].end as usize)),
    }
}

/// Runs `src` both ways, asserts they agree, and returns the result.
fn both(src: &str) -> Run {
    let c = compiled(src);
    assert_eq!(c, interpreted(src), "compiled vs interpreted: {src}");
    c
}

fn value(src: &str) -> String {
    both(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))
}

fn error(src: &str) -> String {
    both(src).unwrap_err().0
}

#[test]
fn forty_plus_two_compiled() {
    let out = Kio::new(Limits::default())
        .unwrap()
        .run("fn main() -> Int { 40 + 2 }", vec![])
        .unwrap()
        .unwrap();
    assert_eq!((out.value.as_str(), out.failed), ("42", false));
}

#[test]
fn main_returns_int_bool_or_unit() {
    assert_eq!(value("fn main() -> Int { 40 + 2 }"), "42");
    assert_eq!(value("fn main() -> Bool { 1 < 2 }"), "true");
    assert_eq!(value("fn main() -> Bool { !true }"), "false");
    assert_eq!(value("fn main() { let x = 1; }"), "()");
    assert_eq!(value("fn main() -> () { () }"), "()");
}

#[test]
fn arithmetic_and_comparisons() {
    assert_eq!(value("fn main() -> Int { 7 - 10 * 2 / 3 % 4 }"), "5");
    assert_eq!(value("fn main() -> Int { -7 / 2 + -7 % 2 * 10 }"), "-13");
    assert_eq!(value("fn main() -> Int { -(3 - 5) }"), "2");
    assert_eq!(
        value("fn main() -> Int { -9223372036854775807 - 1 }"),
        "-9223372036854775808"
    );
    assert_eq!(
        value("fn main() -> Int { 3037000499 * 3037000499 }"),
        "9223372030926249001"
    );
    assert_eq!(
        value("fn main() -> Int { -1 * -9223372036854775807 }"),
        "9223372036854775807"
    );
    for (op, want) in [
        ("<", "true"),
        ("<=", "true"),
        (">", "false"),
        (">=", "false"),
        ("==", "false"),
        ("!=", "true"),
    ] {
        assert_eq!(value(&format!("fn main() -> Bool {{ -1 {op} 2 }}")), want);
    }
    assert_eq!(value("fn main() -> Bool { true == (1 < 2) }"), "true");
    assert_eq!(value("fn main() -> Bool { true != false }"), "true");
    assert_eq!(value("fn main() -> Bool { () == () }"), "true");
    assert_eq!(value("fn main() -> Bool { false || true && !false }"), "true");
}

#[test]
fn every_integer_error_matches() {
    let min = "(-9223372036854775807 - 1)";
    let max = "9223372036854775807";
    for e in [
        format!("{max} + 1"),
        format!("{min} + -1"),
        format!("{min} - 1"),
        format!("{max} - -1"),
        "0 - 9223372036854775807 - 2".to_string(),
        format!("{max} * 2"),
        format!("{min} * -1"),
        format!("-1 * {min}"),
        "3037000500 * 3037000500".to_string(),
        "-3037000500 * 3037000500".to_string(),
        format!("{min} / -1"),
        format!("{min} % -1"),
        format!("-{min}"),
    ] {
        assert_eq!(error(&format!("fn main() -> Int {{ {e} }}")), "Int overflow", "{e}");
    }
    for e in [
        "1 / 0",
        "1 % 0",
        "(-9223372036854775807 - 1) / 0",
        "(-9223372036854775807 - 1) % 0",
    ] {
        assert_eq!(error(&format!("fn main() -> Int {{ {e} }}")), "division by zero", "{e}");
    }
    // `+=` and `-=` report the statement's span.
    let add = "fn main() -> Int { let mut x = 9223372036854775807; x += 1; x }";
    assert_eq!(both(add).unwrap_err(), ("Int overflow".to_string(), 52, 59));
    assert_eq!(
        error("fn main() -> Int { let mut x = -9223372036854775807; x -= 2; x }"),
        "Int overflow"
    );
    // The error is at the inner operation, inside a call.
    assert_eq!(
        error("fn f(a: Int, b: Int) -> Int { a / b } fn main() -> Int { 1 + f(1, 0) }"),
        "division by zero"
    );
}

#[test]
fn short_circuit_skips_the_right_side() {
    let big = "fn big() -> Bool { 9223372036854775807 + 1 > 0 }";
    assert_eq!(value(&format!("{big} fn main() -> Bool {{ false && big() }}")), "false");
    assert_eq!(value(&format!("{big} fn main() -> Bool {{ true || big() }}")), "true");
    assert_eq!(
        error(&format!("{big} fn main() -> Bool {{ true && big() }}")),
        "Int overflow"
    );
    assert_eq!(
        error(&format!("{big} fn main() -> Bool {{ false || big() }}")),
        "Int overflow"
    );
}

#[test]
fn if_else_if_and_blocks() {
    let sign = "fn sign(n: Int) -> Int { if n < 0 { -1 } else if n == 0 { 0 } else { 1 } }";
    assert_eq!(
        value(&format!(
            "{sign} fn main() -> Int {{ sign(-5) * 100 + sign(0) * 10 + sign(7) }}"
        )),
        "-99"
    );
    assert_eq!(value("fn main() -> Int { let x = { let y = 2; y * 3 }; x }"), "6");
    assert_eq!(value("fn main() -> Int { let mut x = 1; if x > 0 { x = 5; } x }"), "5");
}

#[test]
fn fib_and_the_loop() {
    let fib = "fn fib(n: Int) -> Int { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }";
    assert_eq!(value(&format!("{fib} fn main() -> Int {{ fib(20) }}")), "6765");
    let lp = "fn main() -> Int { let mut s = 0; let mut i = 0; while i < 3000000 { s = s + i % 7; i += 1; } s }";
    assert_eq!(value(lp), "8999994");
}

#[test]
fn loops_break_continue_and_return() {
    // `continue` in `while` re-tests the condition; `break` leaves only the inner loop.
    let src = "fn main() -> Int {
        let mut s = 0; let mut i = 0;
        while i < 10 { i += 1; if i % 2 == 0 { continue; } s += i; }
        loop { s += 100; if s > 300 { break; } }
        for j in 0..10 { if j == 3 { continue; } if j == 6 { break; } s += j * 1000; }
        s
    }";
    assert_eq!(value(src), "12325");
    // `return` from inside nested loops, and in expression position.
    let find = "fn find(n: Int) -> Int {
        for a in 1..n { let mut b = 1; loop { if a * b == n { return a * 1000 + b; } if b > n { break; } b += 1; } }
        -1
    }";
    assert_eq!(
        value(&format!("{find} fn main() -> Int {{ find(35) * 10 + find(1) }}")),
        "10349"
    );
    let early = "fn f(x: Int) -> Int { let y = if x > 0 { x } else { return 0 - x; }; y * 10 }";
    assert_eq!(value(&format!("{early} fn main() -> Int {{ f(3) + f(-4) }}")), "34");
    assert_eq!(value("fn f() { return; } fn main() -> Int { f(); 1 }"), "1");
    assert_eq!(
        value("fn f(n: Int) -> Int { loop { return n; } } fn main() -> Int { f(9) }"),
        "9"
    );
    assert_eq!(
        value("fn f() -> Int { while true { return 1; } 2 } fn main() -> Int { f() }"),
        "1"
    );
}

#[test]
fn for_ranges() {
    // Bounds are evaluated once; an empty or backward range runs no pass.
    let src = "fn main() -> Int { let mut n = 3; let mut s = 0; for i in 0..n { n += 1; s += i; } s * 100 + n }";
    assert_eq!(value(src), "306");
    assert_eq!(
        value("fn main() -> Int { let mut s = 0; for i in 5..5 { s += 1; } for i in 5..-5 { s += 1; } s }"),
        "0"
    );
    assert_eq!(
        value("fn main() -> Int { let mut s = 0; for i in -3..3 { s += i; } s }"),
        "-3"
    );
    // The last pass's `i` is end - 1, so `i + 1` cannot overflow, even at the top.
    let top = "fn main() -> Int { let mut s = 0; for i in 9223372036854775805..9223372036854775807 { s += 1; } s }";
    assert_eq!(value(top), "2");
    assert_eq!(
        error("fn main() -> Int { let mut s = 0; for i in 0..1 / 0 { s += 1; } s }"),
        "division by zero"
    );
}

#[test]
fn shadowing_and_unit_locals() {
    let src = "fn main() -> Int { let x = 1; let x = x + 1; let b = x == 2; let x = if b { x * 10 } else { 0 }; x }";
    assert_eq!(value(src), "20");
    // A `()` parameter and local have no Wasm local; the parameters after them still line up.
    let unit = "fn f(u: (), a: Int, v: (), b: Bool) -> Int { let w = u; if b { a } else { 0 } }
        fn main() -> Int { let u = (); f(u, 7, (), true) }";
    assert_eq!(value(unit), "7");
}

#[test]
fn recursion_and_mutual_calls() {
    let src = "fn even(n: Int) -> Bool { if n == 0 { true } else { odd(n - 1) } }
        fn odd(n: Int) -> Bool { if n == 0 { false } else { even(n - 1) } }
        fn main() -> Bool { even(500) && !odd(10) }";
    assert_eq!(value(src), "true");
}

/// Decision 6: compiled code has no call counter; recursion stops at `--stack`.
#[test]
fn deep_recursion_is_a_stack_overflow() {
    // Wasm runs on this thread's stack, so it needs room above `--stack`, as `kio` gives it.
    let t = std::thread::Builder::new().stack_size(4 * kio_host::MAX_STACK);
    t.spawn(deep_recursion).unwrap().join().unwrap();
}

fn deep_recursion() {
    let src = "fn down(n: Int) -> Int { if n == 0 { 0 } else { 1 + down(n - 1) } } fn main() -> Int { down(10000000) }";
    let e = Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap_err();
    assert_eq!(e.to_string(), "stack overflow (limit 2048 KB; raise it with --stack)");
    // Within the interpreter's limit both agree.
    assert_eq!(value(&src.replace("10000000", "900")), "900");
}

#[test]
fn overflow_matches_the_interpreter() {
    let src = "fn main() -> Int { 9223372036854775807 + 1 }";
    assert_eq!(both(src).unwrap_err(), ("Int overflow".to_string(), 19, 42));
}

// Str and Bytes (C3b). Each ownership rule (docs/codegen.md, "Ownership") has a test whose
// program leaks ("compiled program leaked N objects") or reads freed memory without it.

#[test]
fn strings_and_bytes_values_and_builtins() {
    assert_eq!(value(r#"fn main() -> Str { "hi" }"#), "hi");
    assert_eq!(value(r#"fn main() -> Bytes { "hi!".to_bytes() }"#), "<3 bytes>");
    assert_eq!(value(r#"fn main() -> Str { "a" + 12.to_str() + "b" }"#), "a12b");
    let src = r#"fn main() -> Int {
        let s = "  héllo  ".trim();
        let mut n = s.len() * 1000 + s.to_bytes().len() * 100;
        if s.contains("ll") { n += 10; }
        if s.starts_with("hé") && !s.starts_with("e") { n += 1; }
        n
    }"#;
    assert_eq!(value(src), "6611");
    let src = r#"fn main() -> Bool { "ab" == "a" + "b" && "ab" != "ba" && "x".to_bytes() == "x".to_bytes() }"#;
    assert_eq!(value(src), "true");
    let src = r#"fn main() -> Str { let mut b = "".to_bytes(); for i in 0..40 { b.push(65 + i % 26); } b.to_str() }"#;
    assert_eq!(value(src), "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMN");
    assert_eq!(
        value(r#"fn main() -> Int { let b = "AZ".to_bytes(); b[0] * 1000 + b[1] }"#),
        "65090"
    );
}

/// L44: a raw string is a `Str` token, so both paths see the same value.
#[test]
fn raw_strings_agree() {
    let src = "fn main() -> Str { r#\"{\"a\": \"b\\n\"}\"# + r\"\\\" + r\"x\ny\" }";
    assert_eq!(value(src), "{\"a\": \"b\\n\"}\\x\ny");
    assert_eq!(value("fn main() -> Bool { r\"a\\tb\" == \"a\\\\tb\" }"), "true");
}

/// L49: `\u{..}` and `\xHH` escapes are decoded by the lexer, so both paths see the same value.
#[test]
fn unicode_and_hex_escapes_agree() {
    let src = r#"fn main() -> Str { "\u{e9}\x41\u{1F600}" + "\x7e" }"#;
    assert_eq!(value(src), "éA\u{1f600}~");
    let src = r#"fn main() -> Int { "\u{e9}\x00\u{10ffff}".len() * 1000 + "\x1b".to_bytes()[0] }"#;
    assert_eq!(value(src), "7027");
    assert_eq!(
        value(r#"fn main() -> Bool { "\u{e9}" == "é" && "\x0a" == "\n" }"#),
        "true"
    );
}

/// P9: `chars()` shares a pinned `Str` per ASCII character, `==` on `Str` has its own path
/// (inline against a one-byte literal), and an `Int`-keyed `insert` searches once.
#[test]
fn chars_equality_and_int_map_inserts_agree() {
    let src = r#"fn main() -> Str {
        let s = "axé日x!x";
        let mut n = 0;
        for c in s.chars() {
            if c == "x" { n += 1; }
            if "x" != c { n += 10; }
            if c == "é" || c == "日" { n += 100; }
            if c == "" || c == "xx" { n += 1000; }
            n += match c { "!" => 10000, "é" => 100000, _ => 0 };
        }
        let mut c = s.chars()[0];
        c = c + "z";
        let mut b = s.chars()[0].to_bytes();
        b.push(66);
        let cs = s.chars();
        n.to_str() + c + b.to_str() + cs[0] + cs[1] + cs.join("|")
            + ("a".to_bytes() == "a".to_bytes()).to_str() + (cs[3] == "日").to_str()
    }"#;
    assert_eq!(value(src), "110243azaBaxa|x|é|日|x|!|xtruetrue");
    let src = r#"fn main() -> Str {
        let mut m: Map<Int, List<Int>> = Map::new();
        for i in 0..50 { m.insert(i % 7, [i]); m.insert(i % 7 + 100, [i, i]); }
        let mut t: Map<Str, Int> = Map::new();
        for c in "hello world".chars() { t.insert(c, t.get(c).unwrap_or(0) + 1); }
        m.len().to_str() + m.get(3).unwrap_or([]).len().to_str() + m.get(103).unwrap_or([])[0].to_str()
            + t.get("l").unwrap_or(0).to_str() + t.keys().join("")
    }"#;
    assert_eq!(value(src), "141453 dehlorw");
}

#[test]
fn string_and_bytes_errors_match() {
    let src = r#"fn main() -> Int { let b = "ab".to_bytes(); b[2] }"#;
    assert_eq!(both(src).unwrap_err().0, "index 2 out of bounds for length 2");
    assert_eq!(
        error(r#"fn main() -> Int { "ab".to_bytes()[0 - 1] }"#),
        "index -1 out of bounds for length 2"
    );
    assert_eq!(
        error(r#"fn main() { let mut b = "".to_bytes(); b.push(256); }"#),
        "byte 256 out of range 0..=255"
    );
    assert_eq!(
        error(r#"fn main() -> Str { let mut b = "".to_bytes(); b.push(255); b.to_str() }"#),
        "invalid UTF-8"
    );
}

/// Reading a local is a copy (`rt_inc`): without it the first use frees the string.
#[test]
fn reading_a_local_twice() {
    let src = r#"fn main() -> Str { let s = 1.to_str() + "x"; let t = s + s; s + t + s }"#;
    assert_eq!(value(src), "1x1x1x1x");
}

/// An argument is the callee's, which drops its parameters when it returns.
#[test]
fn an_argument_is_the_callees() {
    let src = r#"fn f(s: Str, t: Str) -> Int { s.len() + t.len() }
        fn main() -> Int { let mut n = 0; let k = "ab"; for i in 0..10 { n += f(i.to_str() + "ab", k); } n + f(k, k) }"#;
    assert_eq!(value(src), "54");
}

/// Assignment drops the old value after evaluating the new one, which may read it.
#[test]
fn reassignment_in_a_loop() {
    let src = r#"fn main() -> Str { let mut s = ""; let mut t = "x"; for i in 0..30 { s = s + i.to_str(); t += s; t = "y"; } s + t }"#;
    assert_eq!(value(src), "01234567891011121314151617181920212223242526272829y");
}

/// A `let` in a loop body is dropped at the body's end, each pass.
#[test]
fn a_local_going_out_of_scope_in_a_loop() {
    let src = r#"fn main() -> Int { let mut n = 0; for i in 0..20 { let t = i.to_str(); let u = t + "-"; n += u.len(); } n }"#;
    assert_eq!(value(src), "50");
}

/// An expression statement's value, and the operands of `==` and of a builtin, are dropped.
#[test]
fn unused_values_are_dropped() {
    let src = r#"fn main() -> Int { let mut n = 0; for i in 0..20 { i.to_str(); if i.to_str() == "7" { n += 1; } n += i.to_str().to_bytes().len(); } n }"#;
    assert_eq!(value(src), "31");
}

/// `return` drops the locals of every scope it leaves, and the parameters.
#[test]
fn return_from_nested_blocks() {
    let src = r#"fn f(p: Str, n: Int) -> Int {
            let a = n.to_str();
            if n > 0 {
                let b = a + "x";
                while true { let c = b + p; if n > 1 { return c.len(); } return 0 - 1; }
            }
            a.len()
        }
        fn main() -> Int { f("p", 5) * 100 + f("p", 1) * 10 + f("p", 0) }"#;
    assert_eq!(value(src), "291");
}

/// `break` and `continue` drop the loop body's locals that are alive at that point.
#[test]
fn break_and_continue_out_of_a_loop() {
    let src = r#"fn main() -> Int {
        let mut n = 0; let mut i = 0; let keep = "k";
        loop {
            let s = i.to_str() + keep;
            i += 1;
            if i % 2 == 0 { continue; }
            let t = s + "t";
            if i > 9 { break; }
            n += t.len();
            while true { let u = t + "u"; if n > 0 { break; } }
        }
        n
    }"#;
    assert_eq!(value(src), "15");
}

/// An owned temporary (the left of `+`, a call's earlier argument, a builtin's receiver, an
/// indexed `Bytes`) is held in a hidden local that a `return` in a later operand drops.
#[test]
fn temporaries_survive_an_early_return() {
    let src = r#"fn g(a: Str, b: Int) -> Int { a.len() + b }
        fn cat(n: Int) -> Str { n.to_str() + if n > 5 { return "big"; } else { "!" } }
        fn call(n: Int) -> Int { g(n.to_str(), if n > 5 { return 0 - 1; } else { 1 }) }
        fn recv(n: Int) -> Bool { n.to_str().contains(if n > 5 { return false; } else { "1" }) }
        fn index(n: Int) -> Int { "ab".to_bytes()[if n > 5 { return 0 - 1; } else { 1 }] }
        fn main() -> Str {
            let mut s = "";
            for n in 0..10 {
                s = s + cat(n) + call(n).to_str();
                if recv(n) { s += "T"; }
                s += index(n).to_str();
                s += ",";
            }
            s
        }"#;
    assert_eq!(
        value(src),
        "0!298,1!2T98,2!298,3!298,4!298,5!298,big-1-1,big-1-1,big-1-1,big-1-1,"
    );
}

/// `push` copies a shared `Bytes` first (`c` has spare capacity, so the push would not copy
/// otherwise), and stores back the object it returns.
#[test]
fn bytes_push_copies_when_shared() {
    let src = r#"fn main() -> Int { let mut b = "ab".to_bytes(); b.push(1); let c = b; b.push(99); for i in 0..100 { b.push(i); } b.len() * 10 + c.len() }"#;
    assert_eq!(value(src), "1043");
}

/// `s = s + x` and `s += x` grow `s` in place only when it holds the only reference (C8b1): a
/// string shared by another local keeps its value.
#[test]
fn append_copies_a_shared_string() {
    let src = r#"fn main() -> Str { let mut s = ""; for i in 0..10 { s = s + i.to_str(); }
        let t = s; s = s + "x"; let u = s; s += "y"; t + "|" + u + "|" + s }"#;
    assert_eq!(value(src), "0123456789|0123456789x|0123456789xy");
}

/// `s = s + s`: each read of `s` holds its own reference, so the string is copied, never grown
/// under its own bytes. A part that reassigns `s` leaves the old value to the first read alone.
#[test]
fn append_of_itself() {
    let src = r#"fn main() -> Str { let mut s = 1.to_str(); for i in 0..5 { s = s + s; s += s; s = s + "-" + s; }
        let mut t = 0.to_str(); t = t + "c" + t + t;
        let mut u = 7.to_str(); u = u + "x"; u = u + if true { u = "z"; "q" } else { "w" } + u;
        s.len().to_str() + "|" + s.slice(0, 9) + "|" + t + "|" + u }"#;
    assert_eq!(value(src), "37449|1111-1111|0c00|7xqz");
}

/// A literal is pinned: appending to a local holding one copies it, and the literal is unchanged.
#[test]
fn append_to_a_literal_copies_it() {
    let src = r#"fn f() -> Str { let mut s = "lit"; s = s + "x"; s += "y"; s }
        fn main() -> Str { let a = f(); let b = f(); a + b + "lit" }"#;
    assert_eq!(value(src), "litxylitxylit");
}

/// `xs[i] += x` and `p.f += x` append to the element or field, unique after the place's walk;
/// a list sharing the element keeps its value.
#[test]
fn append_to_an_element_or_field() {
    let src = r#"struct P { s: Str }
        fn main() -> Str { let mut xs = [1.to_str()]; for i in 0..5 { xs[0] += i.to_str(); }
        let ys = xs; xs[0] += "!"; let z = xs[0]; xs[0] += "?";
        let mut p = P { s: "a" }; for i in 0..3 { p.s += i.to_str(); } let q = p; p.s += "!";
        ys[0] + "|" + z + "|" + xs[0] + "|" + q.s + "|" + p.s }"#;
    assert_eq!(value(src), "101234|101234!|101234!?|a012|a012!");
}

// List and Map (C3c). As above, each ownership rule has a test that leaks, frees too early or
// gives a wrong value without it.

#[test]
fn lists_and_maps_values_and_builtins() {
    let src = "fn main() -> Int { let xs = [3, 4, 5]; xs[0] * 100 + xs[2] * 10 + xs.len() }";
    assert_eq!(value(src), "353");
    let src = "fn main() -> Bool { let e: List<Int> = []; [1, 2] == [1, 2] && [1] != [2] && e.len() == 0 && [[true]] == [[true]] }";
    assert_eq!(value(src), "true");
    let src = r#"fn main() -> Str {
        let mut m: Map<Str, Int> = Map::new(); m.insert("b", 2); m.insert("a", 1); m.insert("c", 3); m.remove("c"); m.remove("zz");
        let ks = m.keys();
        let mut n: Map<Str, Int> = Map::new(); n.insert("a", 1); n.insert("b", 2);
        let mut e: Map<Int, ()> = Map::new(); e.insert(1, ()); e.remove(1);
        ks[0] + ks[1] + m.len().to_str() + if m == n { "T" } else { "F" } + e.len().to_str()
    }"#;
    assert_eq!(value(src), "ab2T0");
    let src = r#"fn main() -> Str {
        let parts = "a,b,,c".split(",");
        let lines = "x\ny\n".lines();
        let mut s = parts.len().to_str() + lines.len().to_str();
        for p in parts { s += "[" + p + "]"; }
        s + lines[1]
    }"#;
    assert_eq!(value(src), "42[a][b][][c]y");
    let src = r#"fn main() -> Int { let mut xs = [1, 2]; xs[1] += 40; xs[0] -= 10; let mut ss = ["a"]; ss[0] += "bc"; xs[0] + xs[1] + ss[0].len() }"#;
    assert_eq!(value(src), "36");
    let src = r#"fn main() -> Int { let mut b = ["".to_bytes()]; b[0].push(7); b[0].push(9); let c = b[0]; c[0] + c[1] + c.len() }"#;
    assert_eq!(value(src), "18");
}

#[test]
fn list_errors_match() {
    let index = "fn main() -> Int { let xs = [1, 2]; xs[2] }";
    assert_eq!(
        both(index).unwrap_err(),
        ("index 2 out of bounds for length 2".to_string(), 36, 41)
    );
    assert_eq!(
        error("fn main() -> Int { [1][0 - 1] }"),
        "index -1 out of bounds for length 1"
    );
    // A place write evaluates the indexes, then the value, then checks bounds outward.
    assert_eq!(
        error("fn main() { let mut xs = [1]; xs[5] = 1 / 0; }"),
        "division by zero"
    );
    let outer = "fn main() { let mut xs = [[1]]; xs[3][1 / 1] = 2; }";
    assert_eq!(
        both(outer).unwrap_err(),
        ("index 3 out of bounds for length 1".to_string(), 32, 37)
    );
    let inner = "fn main() { let mut xs = [[1]]; xs[0][4] = 2; }";
    assert_eq!(
        both(inner).unwrap_err(),
        ("index 4 out of bounds for length 1".to_string(), 32, 40)
    );
    // Bounds come before the overflow of `+=`, which reports the statement.
    assert_eq!(
        error("fn main() { let mut xs = [9223372036854775807]; xs[1] += 1; }"),
        "index 1 out of bounds for length 1"
    );
    let add = "fn main() { let mut xs = [9223372036854775807]; xs[0] += 1; }";
    assert_eq!(both(add).unwrap_err(), ("Int overflow".to_string(), 48, 59));
    assert_eq!(
        error("fn main() { let mut xs = [[1]]; xs[2].push(1 / 0); }"),
        "division by zero"
    );
    assert_eq!(
        error(r#"fn main() { let mut b = ["".to_bytes()]; b[0].push(300); }"#),
        "byte 300 out of range 0..=255"
    );
    assert_eq!(
        error(r#"fn main() -> Int { "a".split("").len() }"#),
        "`split` needs a non-empty separator; to split into characters, use `s.chars()`"
    );
}

/// A list literal takes its elements: dropping them after the push frees them inside the list.
#[test]
fn list_literal_takes_its_elements() {
    let src = r#"fn main() -> Str { let s = "s" + "t"; let xs = [s, 1.to_str() + "x", s]; xs[0] + xs[1] + xs[2] }"#;
    assert_eq!(value(src), "st1xst");
}

/// `xs[i]` is a new reference (the runtime's inc) and its list is dropped after the read.
#[test]
fn an_element_read_is_owned() {
    let src = r#"fn f() -> List<Str> { ["a" + "b", "c" + ""] }
        fn main() -> Str { let xs = f(); let s = xs[0]; let t = f()[1]; s + xs[0] + t }"#;
    assert_eq!(value(src), "ababc");
}

/// A place write copies a shared list first (`rt_unique`) and stores the copy back.
#[test]
fn element_write_copies_a_shared_list() {
    let src = "fn main() -> Int { let mut a = [1, 2]; let mut b = a; b[0] = 9; a[1] += 5; a[0] * 1000 + a[1] * 100 + b[0] * 10 + b[1] }";
    assert_eq!(value(src), "1792");
    let src = r#"fn main() -> Str { let mut a = ["x" + "y"]; let b = a; a[0] += "z"; a[0] = a[0] + "!"; a[0] + b[0] }"#;
    assert_eq!(value(src), "xyz!xy");
}

/// `xs[i][j] = v` makes each list on the path unique, and stores each back into its parent.
#[test]
fn nested_place_write() {
    let src = "fn main() -> Int {
        let mut xs = [[1, 2], [3, 4]];
        let ys = xs;
        let inner = xs[1];
        xs[1][0] = 9;
        xs[1][1] += 10;
        xs[0][0] = xs[1][0];
        xs[0][0] * 100000 + xs[1][0] * 10000 + xs[1][1] * 100 + ys[1][0] * 10 + inner[0]
    }";
    assert_eq!(value(src), "991433");
}

/// `push` copies a shared list, at the root or inside another list.
#[test]
fn push_through_a_shared_list() {
    let src = "fn main() -> Int {
        let mut a = [1]; let b = a; a.push(2);
        let mut xs = [[1], [2]]; let inner = xs[0]; xs[0].push(5); xs[0].push(6);
        let ys = xs; xs[1].push(7);
        a.len() * 10000 + b.len() * 1000 + xs[0].len() * 100 + inner.len() * 10 + ys[1].len()
    }";
    assert_eq!(value(src), "21311");
    // The pushed value becomes the list's.
    let src = r#"fn main() -> Str { let mut ss = [1.to_str()]; let tt = ss; ss.push(ss[0] + "x"); ss.push(tt[0]); ss[0] + ss[1] + ss[2] + tt[0] }"#;
    assert_eq!(value(src), "11x11");
}

/// `for x in xs` holds its own reference to the list, dropped on every way out of the loop,
/// and drops each element after its pass.
#[test]
fn for_over_a_list_releases_on_every_exit() {
    let src = r#"fn find(xs: List<Str>, w: Str) -> Int { let mut i = 0; for x in xs { if x == w { return i; } i += 1; } 0 - 1 }
        fn upto(xs: List<Str>, w: Str) -> Str { let mut s = ""; for x in xs { if x == w { break; } if x == "-" { continue; } s += x; } s }
        fn main() -> Str {
            let xs = ["a" + "", "-" + "", "b" + "", "c" + ""];
            let mut s = find(xs, "b").to_str() + find(xs, "z").to_str() + upto(xs, "c") + upto(xs, "q");
            for y in ["p" + "", "q" + ""] { s += y; }
            s
        }"#;
    assert_eq!(value(src), "2-1ababcpq");
}

/// A change to the list inside `for x in xs` copies it: the loop sees the list as it began.
#[test]
fn changing_the_list_inside_its_for() {
    let src = "fn main() -> Int { let mut xs = [1, 2, 3]; let mut n = 0; for x in xs { xs[2] = 100; xs.push(x); n += x; } n * 1000 + xs.len() * 100 + xs[2] }";
    assert_eq!(value(src), "6700");
}

/// `insert` takes the value and drops a value it replaces; `insert` and `remove` borrow the
/// key; `remove` drops the value; `keys` gives a new list that is dropped after use.
#[test]
fn map_insert_remove_and_keys_ownership() {
    let src = r#"fn main() -> Int {
        let mut m: Map<Str, Str> = Map::new();
        for i in 0..10 { m.insert(i.to_str() + "k", i.to_str() + "v"); m.insert(i.to_str() + "k", "v" + i.to_str()); }
        for i in 0..5 { m.remove(i.to_str() + "k"); }
        let mut n = 0;
        for i in 0..3 { n += m.keys().len(); n += m.keys()[0].len(); }
        let ms = [m]; let mut ms2 = ms; ms2[0].remove("9k");
        n * 100 + m.len() * 10 + ms2[0].len()
    }"#;
    assert_eq!(value(src), "2154");
}

#[test]
fn structs_enums_options_and_results() {
    let src = r#"struct P { x: Int, name: Str }
        enum Shape { Dot, Line(Int, Int), Named(Str) }
        fn area(s: Shape) -> Int { match s { Shape::Dot => 0, Shape::Line(a, b) => a * b, Shape::Named(n) => n.len() } }
        fn main() -> Str {
            let p = P { name: "pt" + "", x: 3 };
            let mut m: Map<Str, Int> = Map::new();
            m.insert("k", 4);
            let n = area(Shape::Line(p.x, 4)) + area(Shape::Dot) + area(Shape::Named(p.name));
            let a = "12".parse_int().unwrap_or(0) + "x".parse_int().unwrap_or(7) + m.get("k").unwrap_or(100) + m.get("j").unwrap_or(100);
            let r: Result<Int, Str> = Err("e" + "");
            let o: Option<Str> = None;
            let s: Option<Str> = Some("s" + "");
            let flags = [o.is_some(), o.is_none(), s.is_some(), r.is_err(), r.is_ok()];
            let mut t = "";
            for f in flags { if f { t += "1"; } else { t += "0"; } }
            n.to_str() + "," + a.to_str() + "," + r.unwrap_or(5).to_str() + p.name + o.unwrap_or("d") + s.unwrap_or("d") + t
        }"#;
    assert_eq!(value(src), "14,123,5ptds01110");
}

#[test]
fn main_returns_a_struct_enum_or_option() {
    let src = r#"struct P { x: Int, s: Str } fn main() -> P { P { x: 1, s: "a" + "b" } }"#;
    assert_eq!(value(src), r#"P { x: 1, s: "ab" }"#);
    assert_eq!(value("enum E { A, B(Int) } fn main() -> E { E::B(2) }"), "E::B(2)");
    assert_eq!(value("enum E { A, B(Int) } fn main() -> E { E::A }"), "E::A");
    assert_eq!(value("fn main() -> Option<Int> { None }"), "None");
    assert_eq!(value(r#"fn main() -> Option<Str> { Some("x" + "") }"#), r#"Some("x")"#);
}

/// A struct literal and a variant take their parts: the same `Str` stored twice is counted twice.
#[test]
fn struct_literal_and_variant_take_their_parts() {
    let src = r#"struct W { a: Str, b: Str }
        enum E { Two(Str, Str) }
        fn main() -> Str {
            let s = "x" + "y";
            let w = W { b: s, a: "p" + "q" };
            let v = W { a: s, b: s };
            let e = E::Two(s, s + "");
            match e { E::Two(c, d) => w.a + w.b + v.a + v.b + s + c + d }
        }"#;
    assert_eq!(value(src), "pqxyxyxyxyxyxy");
}

/// `w.s` is a new reference; a base that is not a local is dropped after the read.
#[test]
fn a_field_read_is_owned() {
    let src = r#"struct W { s: Str, n: Int }
        struct V { w: W }
        fn mk() -> W { W { s: "a" + "b", n: 1 } }
        fn main() -> Str { let w = mk(); let t = w.s; let u = mk().s; let v = V { w: mk() }; let x = v.w.s; t + w.s + u + x + v.w.n.to_str() }"#;
    assert_eq!(value(src), "abababab1");
}

/// A field write copies a shared struct (`rt_unique`), so the other copy is unchanged.
#[test]
fn field_write_copies_a_shared_struct() {
    let src = r#"struct P { x: Int, s: Str }
        fn main() -> Str {
            let mut a = P { x: 1, s: "s" + "" };
            let mut b = a;
            b.x = 2;
            b.s = "t" + "";
            a.s += "!";
            a.x -= 5;
            a.x.to_str() + a.s + b.x.to_str() + b.s
        }"#;
    assert_eq!(value(src), "-4s!2t");
}

/// Field and index steps mixed: each container on the path is made unique and stored back.
#[test]
fn nested_field_and_index_place() {
    let src = r#"struct In { v: List<Int>, n: Int }
        struct Out { ins: List<In>, name: Str }
        fn main() -> Str {
            let mut o = Out { ins: [In { v: [1, 2], n: 0 }, In { v: [3], n: 5 }], name: "o" + "" };
            let keep = o;
            let inner = o.ins[1];
            o.ins[1].n += 10;
            o.ins[0].v[1] = 7;
            o.ins[1].v.push(4);
            o.name = "p" + "";
            o.ins[0] = In { v: [o.ins[0].v[1]], n: o.ins[1].n };
            let k = o.ins[1].n * 1000 + o.ins[0].v[0] * 100 + o.ins[1].v.len() * 10 + keep.ins[1].n + inner.v.len() + keep.ins[0].v[1] + o.ins[0].n;
            k.to_str() + o.name + keep.name
        }"#;
    assert_eq!(value(src), "15743po");
}

/// Match bindings are new references, released at the end of their arm (here in a loop that
/// takes the arms in turn) and on a `return` from inside it.
#[test]
fn match_bindings_are_released() {
    let src = r#"enum T { Leaf(Str), Pair(Str, Str) }
        fn first(t: T) -> Str { match t { T::Pair(a, b) => { if a == "x" { return b; } a + b }, T::Leaf(s) => s } }
        fn main() -> Str {
            let mut out = "";
            for i in 0..4 {
                let t = if i % 2 == 0 { T::Pair(i.to_str() + "", "y" + "") } else { T::Leaf("l" + "") };
                match t { T::Pair(a, b) => { out += a; out += b; }, T::Leaf(s) => { out += s; } }
            }
            out + first(T::Pair("x" + "", "z" + "")) + first(T::Leaf("q" + "")) + first(T::Pair("m" + "", "n" + ""))
        }"#;
    assert_eq!(value(src), "0yl2ylzqmn");
}

/// The scrutinee is released when the match ends and on every exit from an arm: `break`,
/// `continue` and `return`.
#[test]
fn scrutinee_is_released_on_every_exit() {
    let src = r#"fn find(xs: List<Option<Str>>) -> Str {
            for x in xs { match x { Some(s) => { if s == "r" { return s + "!"; } }, None => {} } }
            "none"
        }
        fn main() -> Str {
            let xs = [Some("a" + ""), None, Some("b" + ""), Some("r" + ""), Some("c" + "")];
            let mut out = "";
            for x in xs {
                match x {
                    Some(s) => { if s == "b" { continue; } if s == "c" { break; } out += s; },
                    None => { out += "-"; },
                }
            }
            let mut i = 0;
            loop { i += 1; match Some(i.to_str() + "") { Some(s) => { if i == 3 { break; } out += s; }, None => {} } }
            out + find(xs) + find([None])
        }"#;
    assert_eq!(value(src), "a-r12r!none");
}

/// `?` returns early releasing every owned local; an `Err` rebuilt for the function's return
/// type holds its own reference to the error, and one of the same type is returned as is.
#[test]
fn question_mark_releases_and_keeps_the_error() {
    let src = r#"fn half(n: Int) -> Result<Int, Str> { if n % 2 == 0 { Ok(n / 2) } else { Err(n.to_str() + " is odd") } }
        fn quarter(n: Int) -> Result<Str, Str> { let keep = "k" + ""; let h = half(n)?; let q = half(h)?; Ok(keep + q.to_str()) }
        fn same(n: Int) -> Result<Int, Str> { let keep = "k" + ""; let r = half(n); let h = r?; Ok(h + keep.len()) }
        fn get(m: Map<Str, Str>, k: Str) -> Option<Int> { let keep = k + ""; let v = m.get(k)?; Some(v.len() + keep.len()) }
        fn show(r: Result<Str, Str>) -> Str { match r { Ok(s) => s, Err(e) => e } }
        fn main() -> Str {
            let mut m: Map<Str, Str> = Map::new();
            m.insert("a", "xyz" + "");
            let a = show(quarter(8)) + "," + show(quarter(3)) + "," + show(quarter(6));
            let b = same(4).unwrap_or(0) * 10 + same(5).unwrap_or(0);
            let c = get(m, "a").unwrap_or(0) * 10 + get(m, "b").unwrap_or(9);
            a + "," + b.to_str() + "," + c.to_str()
        }"#;
    assert_eq!(value(src), "k2,3 is odd,3 is odd,30,49");
}

/// `None` and payload-free variants are pinned statics: copied and dropped any number of times.
#[test]
fn pinned_variants_survive_any_number_of_drops() {
    let src = r#"enum C { Red, Green(Int) }
        fn id(c: C) -> C { c }
        fn main() -> Int {
            let mut n = 0;
            let none: Option<Str> = None;
            for i in 0..1000 {
                let a = C::Red; let b = id(a); let c = [b, C::Red, C::Green(i)];
                let o = none; let p = [o, None];
                if c[0] == C::Red && p[1] == none { n += 1; }
            }
            n
        }"#;
    assert_eq!(value(src), "1000");
}

/// `==` on structs and enums compares structure, not identity.
#[test]
fn struct_and_enum_equality() {
    let src = r#"struct P { x: Int, s: Str }
        enum E { A, B(Str, Option<Int>) }
        fn main() -> Str {
            let p = P { x: 1, s: "a" + "b" };
            let q = P { x: 1, s: "ab" };
            let e = E::B("x" + "", Some(2));
            let r = [p == q, p != q, e == E::B("x", Some(2)), e == E::B("x", None), e == E::A, E::A == E::A, Some(e) == Some(E::A)];
            let mut t = "";
            for f in r { if f { t += "1"; } else { t += "0"; } }
            t
        }"#;
    assert_eq!(value(src), "1010010");
}

/// Nested patterns: variants, literals and bindings at any depth, arms in order.
#[test]
fn nested_patterns() {
    let src = r#"enum E { A(Option<Int>, Str), B(Bool) }
        fn f(e: E) -> Str {
            match e {
                E::A(Some(0), _) => "zero",
                E::A(Some(n), "s") => "s" + n.to_str(),
                E::A(Some(n), t) => t + n.to_str(),
                E::A(None, t) => t,
                E::B(true) => "yes",
                E::B(_) => "no",
            }
        }
        fn main() -> Str {
            let mut out = f(E::A(Some(0), "q" + "")) + f(E::A(Some(4), "s" + "")) + f(E::A(Some(5), "t" + ""));
            out += f(E::A(None, "n" + "")) + f(E::B(true)) + f(E::B(false));
            if let Some(Some(x)) = Some(Some(7)) { out += x.to_str(); }
            let k = match 3 { 1 => "one", 3 => "three", _ => "many" };
            let l = match "b" + "" { "a" => out, _ => out + "." };
            k + l
        }"#;
    assert_eq!(value(src), "threezeros4t5nyesno7.");
}

/// `main`'s value and failed flag both ways: a `Result` that is `Err` fails and shows its error
/// alone (a `Str` bare); anything else shows as a value.
fn outcome(src: &str) -> (String, bool) {
    let c = Kio::new(limits()).unwrap().run(src, vec![]).unwrap().unwrap();
    let i = Interp::new(limits()).unwrap().run(src, vec![]).unwrap().unwrap();
    let (c, i) = ((c.value, c.failed), (i.value, i.failed));
    assert_eq!(c, i, "compiled vs interpreted: {src}");
    c
}

#[test]
fn main_returns_any_type() {
    let ok = |s: &str| (s.to_string(), false);
    let failed = |s: &str| (s.to_string(), true);
    assert_eq!(
        outcome(r#"fn main() -> Result<Int, Str> { Err("x" + "") }"#),
        failed("x")
    );
    assert_eq!(outcome(r#"fn main() -> Result<Int, Str> { Ok(3) }"#), ok("Ok(3)"));
    assert_eq!(outcome("fn main() -> Result<(), Str> { Ok(()) }"), ok("Ok(())"));
    assert_eq!(outcome("fn main() -> Result<Int, ()> { Err(()) }"), failed("()"));
    assert_eq!(outcome("fn main() -> Result<Int, Int> { Err(7) }"), failed("7"));
    assert_eq!(
        outcome(r#"fn main() -> Result<Int, List<Str>> { Err(["a" + "", "b"]) }"#),
        failed(r#"["a", "b"]"#)
    );
    let src = r#"enum E { Bad(Str) }
        fn f(n: Int) -> Result<Int, E> { if n > 1 { Err(E::Bad("big" + "")) } else { Ok(n) } }
        fn main() -> Result<Int, E> { let a = f(1)?; let b = f(a + 1)?; Ok(b) }"#;
    assert_eq!(outcome(src), failed(r#"E::Bad("big")"#));
    assert_eq!(
        outcome("fn main() -> Option<Result<Int, Int>> { Some(Err(1)) }"),
        ok("Some(Err(1))")
    );
    assert_eq!(
        outcome(r#"fn main() -> List<Str> { ["a" + "", "b"] }"#),
        ok(r#"["a", "b"]"#)
    );
    let src = r#"fn main() -> Map<Str, List<Int>> { let mut m: Map<Str, List<Int>> = Map::new(); m.insert("k", [1, 2]); m.insert("a", []); m }"#;
    assert_eq!(outcome(src), ok(r#"{"a": [], "k": [1, 2]}"#));
    assert_eq!(outcome("fn main() {}"), ok("()"));
}

/// The new `Str` methods, with Rust's edge cases: empty patterns, a whole-string match, and
/// `None` returned many times (pinned, never freed).
#[test]
fn str_ends_with_strip_find_replace() {
    let src = r#"fn show(o: Option<Str>) -> Str { match o { Some(s) => "[" + s + "]", None => "-" } }
        fn at(o: Option<Int>) -> Str { match o { Some(i) => i.to_str(), None => "-" } }
        fn main() -> Str {
            let s = "a,b,,c" + "";
            let mut out = "";
            for i in 0..3 { out += show(s.strip_prefix("x")) + at(s.find("z")) + show(s.strip_suffix("q")); }
            if s.ends_with(",c") && s.ends_with("") && !s.ends_with("b") { out += "E"; }
            out += show(s.strip_prefix("a,")) + show(s.strip_suffix(",c")) + show(s.strip_prefix("")) + show(s.strip_prefix(s));
            out += at(s.find(",")) + at(s.find("")) + at("héllo".find("l")) + at("".find(""));
            out += s.replace(",", ";") + "|" + s.replace(",,", "") + "|" + "ab".replace("", "-") + "|" + "aaa".replace("aa", "b") + "|" + s.replace("q", "r");
            out
        }"#;
    assert_eq!(
        value(src),
        "---------E[b,,c][a,b,][a,b,,c][]1030a;b;;c|a,bc|-a-b-|ba|a,b,,c"
    );
}

/// `contains` borrows the list and the value (each compared by `==`); `ok`, `err` and `ok_or`
/// borrow their receiver and argument and return new references, so every value here is used
/// again after them, and nothing leaks or is freed twice.
#[test]
fn contains_ok_err_ok_or_borrow() {
    let src = r#"struct P { s: Str }
        fn main() -> Str {
            let xs = [P { s: "a" + "" }, P { s: "b" + "" }];
            let k = P { s: "b" + "" };
            let mut out = "";
            for i in 0..3 {
                if xs.contains(k) && !xs.contains(P { s: "c" + "" }) && [[1], [2, 3]].contains([2, 3]) { out += "c"; }
            }
            let r: Result<Str, Str> = Ok("ok" + "");
            let e: Result<Str, Str> = Err("er" + "");
            let o: Option<Str> = Some("so" + "");
            let n: Option<Str> = None;
            let d = "dflt" + "";
            for i in 0..2 {
                out += r.ok().unwrap_or("-") + r.err().unwrap_or("-") + e.ok().unwrap_or("-") + e.err().unwrap_or("-");
                out += o.ok_or(d).unwrap_or("-") + n.ok_or(d).err().unwrap_or("-");
            }
            let t = o.ok_or(d);
            let u = n.ok_or(d);
            out + "," + r.ok().unwrap_or("") + e.err().unwrap_or("") + o.unwrap_or("") + d + t.unwrap_or("") + u.err().unwrap_or("") + k.s + xs[1].s
        }"#;
    assert_eq!(value(src), "cccok--ersodfltok--ersodflt,okersodfltsodfltbb");
}

/// `pop` moves the last element into the `Some` without another reference, so it is freed
/// once; on a shared list it copies first, at the root or below a field and an index.
#[test]
fn pop_moves_and_copies_a_shared_list() {
    let src = r#"struct B { xs: List<List<Str>> }
        fn main() -> Str {
            let mut xs = ["a" + "", "b" + "", "c" + ""];
            let ys = xs;
            let mut out = "";
            for i in 0..4 { match xs.pop() { Some(s) => { out += s; }, None => { out += "-"; } } }
            let mut b = B { xs: [["p" + "", "q" + ""]] };
            let c = b;
            let inner = b.xs[0];
            let q = b.xs[0].pop();
            xs.push("z" + "");
            xs.pop();
            out + q.unwrap_or("") + b.xs[0].len().to_str() + c.xs[0].len().to_str() + inner.len().to_str() + ys.len().to_str() + xs.len().to_str() + ys[2]
        }"#;
    assert_eq!(value(src), "cba-q12230c");
}

/// `sort` on a shared list copies it; `Int` sorts signed, `Str` by bytes.
#[test]
fn sort_copies_a_shared_list() {
    let src = r#"fn main() -> Str {
            let mut a = [3, -1, 2, -9223372036854775807 - 1, 0];
            let b = a;
            a.sort();
            let mut s = ["b" + "", "B", "a", "é", "", "ab"];
            let t = s;
            s.sort();
            let mut l = [[5, 1]];
            let m = l;
            l[0].sort();
            let mut out = "";
            for x in a { out += x.to_str() + " "; }
            for x in s { out += x + "."; }
            out + b[0].to_str() + t[0] + l[0][0].to_str() + m[0][0].to_str()
        }"#;
    assert_eq!(value(src), "-9223372036854775808 -1 0 2 3 .B.a.ab.b.é.3b15");
}

/// Floats the operator and method tests combine: signed zeros, NaN, infinities, the smallest
/// subnormal, the largest float, halves, and values around 2^63.
const FLOATS: &str = "[0.0, -0.0, 0.0 / 0.0, 1.0 / 0.0, -1.0 / 0.0, 5e-324, 1.7976931348623157e308, 0.1, 0.2,
    7.5, -2.0, 2.5, -2.5, 0.5, -0.5, 0.49999999999999994, 4503599627370495.5, 9223372036854775807.0,
    -9223372036854775808.0, 9223372036854774784.0, -9223372036854777856.0, 1e21, 1e-7, 2.7, -2.7]";

/// `to_str` is Rust's `{}`, at top level and nested; `main` may return a `Float`.
#[test]
fn float_to_str_matches_the_interpreter() {
    let tiny = format!("0.{}5", "0".repeat(323));
    for (e, want) in [
        ("1.0", "1"),
        ("0.1 + 0.2", "0.30000000000000004"),
        ("0.0 / 0.0", "NaN"),
        ("1.0 / 0.0", "inf"),
        ("-1.0 / 0.0", "-inf"),
        ("-0.0", "-0"),
        ("1e21", "1000000000000000000000"),
        ("1e-7", "0.0000001"),
        ("5e-324", &tiny),
    ] {
        assert_eq!(value(&format!("fn main() -> Str {{ ({e}).to_str() }}")), want);
        assert_eq!(value(&format!("fn main() -> Float {{ {e} }}")), want);
    }
    value(&format!("fn main() -> List<Float> {{ {FLOATS} }}"));
    let src = "struct P { x: Float }
               fn main() -> Map<Int, List<P>> {
                   let mut m: Map<Int, List<P>> = Map::new();
                   m.insert(1, [P { x: 0.1 + 0.2 }, P { x: -0.0 }]);
                   m
               }";
    assert_eq!(value(src), "{1: [P { x: 0.30000000000000004 }, P { x: -0 }]}");
    assert_eq!(value("fn main() -> Option<Float> { Some(-1.0 / 0.0) }"), "Some(-inf)");
}

/// Every operator on every pair: IEEE, as the interpreter's `f64`, including `%`.
#[test]
fn float_operators_on_every_pair() {
    let src = format!(
        "fn main() -> Str {{
            let xs = {FLOATS};
            let mut out = \"\";
            for a in xs {{
                for b in xs {{
                    out += (a + b).to_str() + \" \" + (a - b).to_str() + \" \" + (a * b).to_str() + \" \";
                    out += (a / b).to_str() + \" \" + (a % b).to_str() + \" \" + (-a).to_str() + \" \";
                    if a < b {{ out += \"<\"; }}
                    if a <= b {{ out += \"<=\"; }}
                    if a > b {{ out += \">\"; }}
                    if a >= b {{ out += \">=\"; }}
                    if a == b {{ out += \"==\"; }}
                    if a != b {{ out += \"!=\"; }}
                    out += \"\\n\";
                }}
            }}
            out
        }}"
    );
    let out = value(&src);
    assert_eq!(out.lines().count(), 625);
    assert!(out.starts_with("0 0 0 NaN NaN -0 <=>===\n"), "{}", &out[..40]);
}

/// `ln` and `exp` (lang/src/fmath.rs, L60) give the interpreter's bits: random finite floats over
/// the whole range (from their bits), over `exp`'s finite range and near 1. `to_str` is the
/// shortest round trip, so equal strings are equal bits.
#[test]
fn ln_and_exp_match_the_interpreter_bit_for_bit() {
    let mut s = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let mut xs = Vec::new();
    while xs.len() < 3000 {
        let u = next();
        let x = match xs.len() % 3 {
            0 => f64::from_bits(u),
            1 => -745.2 + 1455.0 * (u >> 11) as f64 / (1u64 << 53) as f64,
            _ => 0.9 + 0.2 * (u >> 11) as f64 / (1u64 << 53) as f64,
        };
        if x.is_finite() {
            xs.push(format!("{x:?}"));
        }
    }
    let src = format!(
        "fn main() -> List<Float> {{
            let mut out: List<Float> = [];
            for x in [{}] {{ out.push(x.ln()); out.push(x.exp()); }}
            out
        }}",
        xs.join(", ")
    );
    let out = value(&src);
    assert_eq!(out.matches(", ").count(), 5999);
}

/// The methods on every float: `round` halves away from zero (0.49999999999999994 is 0),
/// `to_int` is `None` past `Int` or for NaN and infinities.
#[test]
fn float_methods_match_the_interpreter() {
    let src = format!(
        "fn main() -> Str {{
            let mut out = \"\";
            for x in {FLOATS} {{
                out += x.to_str() + \": \" + x.abs().to_str() + \" \" + x.floor().to_str() + \" \" + x.ceil().to_str() + \" \";
                out += x.round().to_str() + \" \" + x.sqrt().to_str() + \" \";
                out += x.ln().to_str() + \" \" + x.exp().to_str() + \" \";
                out += x.to_int().unwrap_or(7).to_str() + \" \";
                if x.to_int().is_some() {{ out += \"some \"; }}
                if x.is_nan() {{ out += \"nan \"; }}
                if x.is_finite() {{ out += \"finite \"; }}
                if x.is_infinite() {{ out += \"infinite \"; }}
                out += x.to_str().parse_float().unwrap_or(1.5).to_str() + \"\\n\";
            }}
            out
        }}"
    );
    let out = value(&src);
    assert!(
        out.contains("\n0.49999999999999994: 0.49999999999999994 0 1 0 "),
        "{out}"
    );
    assert!(out.contains("\n2.5: 2.5 2 3 3 "), "{out}");
    assert!(out.contains("\n-2.5: 2.5 -3 -2 -3 "), "{out}");
    let ints = "fn main() -> List<Float> {
                    [0.to_float(), (-7).to_float(), 9007199254740993.to_float(),
                     9223372036854775807.to_float(), (-9223372036854775807 - 1).to_float()]
                }";
    assert_eq!(
        value(ints),
        "[0, -7, 9007199254740992, 9223372036854776000, -9223372036854776000]"
    );
    let src = r#"fn main() -> List<Option<Float>> {
            let mut out: List<Option<Float>> = [];
            for s in ["1.5", "-2", "+3", "1e3", ".5", "5.", "inf", "-infinity", "NaN", "1e400", "-0", "", " 1", "1,5", "0x1", "e3"] {
                out.push(s.parse_float());
            }
            out
        }"#;
    assert_eq!(
        value(src),
        "[Some(1.5), Some(-2), Some(3), Some(1000), Some(0.5), Some(5), Some(inf), Some(-inf), Some(NaN), Some(inf), Some(-0), None, None, None, None, None]"
    );
}

/// `==` on floats is IEEE, also inside containers (`rt_eq`), and a value holding a NaN is not
/// equal to itself.
#[test]
fn float_equality_is_ieee_in_containers() {
    for (e, want) in [
        ("nan == nan", "false"),
        ("nan != nan", "true"),
        ("0.0 == -0.0", "true"),
        ("[nan] == [nan]", "false"),
        ("[0.0] == [-0.0]", "true"),
        ("Some(nan) == Some(nan)", "false"),
        ("[nan].contains(nan)", "false"),
        ("[-0.0].contains(0.0)", "true"),
        ("{ let xs = [nan]; xs == xs }", "false"),
        ("{ let o = Some(1.5); o == o }", "true"),
    ] {
        assert_eq!(
            value(&format!("fn main() -> Bool {{ let nan = 0.0 / 0.0; {e} }}")),
            want,
            "{e}"
        );
    }
}

/// `+=` and `-=` on a `Float` local, element and field; a `Float` payload bound by `match`.
#[test]
fn float_places_and_patterns() {
    let src = "struct P { x: Float }
               enum E { A(Float), B }
               fn half(x: Float) -> Option<Float> { if x > 0.0 { Some(x / 2.0) } else { None } }
               fn main() -> Str {
                   let mut x = 1.0;
                   x += 0.5;
                   x -= 2.0;
                   let mut ps = [P { x: 1.0 }];
                   ps[0].x += 2.0;
                   let mut xs = [1.0, 2.0];
                   xs[1] -= 0.25;
                   let mut p = P { x: 0.1 };
                   p.x += 0.2;
                   let e = E::A(-0.0);
                   let y = match e { E::A(v) => v, E::B => 1.0 };
                   let z = match half(3.0) { Some(h) => h, None => 0.0 };
                   x.to_str() + \" \" + ps[0].x.to_str() + \" \" + xs[1].to_str() + \" \" + p.x.to_str() + \" \" + y.to_str() + \" \" + z.to_str() + \" \" + half(-1.0).unwrap_or(9.0).to_str()
               }";
    assert_eq!(value(src), "-0.5 3 1.75 0.30000000000000004 -0 1.5 9");
}

/// `slice` on `Str` and `Bytes`, and both of its errors with the interpreter's messages and
/// spans; the out-of-bounds message's length comes through the runtime's `EXTRA` site.
#[test]
fn slices_and_their_errors() {
    let src = r#"fn main() -> Str { "hello".slice(1, 3) + "|" + "aé".slice(1, 3) + "|" + "".slice(0, 0) + "|" + "hello".slice(5, 5) }"#;
    assert_eq!(value(src), "el|é||");
    let src = r#"fn main() -> Bool { "abc".to_bytes().slice(1, 3) == "bc".to_bytes() && "abc".to_bytes().slice(3, 3).len() == 0 }"#;
    assert_eq!(value(src), "true");
    for (call, msg) in [
        (r#""abc".slice(2, 4)"#, "slice 2..4 out of bounds for length 3"),
        (r#""abc".slice(3, 1)"#, "slice 3..1 out of bounds for length 3"),
        (r#""abc".slice(-1, 2)"#, "slice -1..2 out of bounds for length 3"),
        (
            r#""abc".slice(-9223372036854775807 - 1, 9223372036854775807)"#,
            "slice -9223372036854775808..9223372036854775807 out of bounds for length 3",
        ),
        (
            r#""abc".slice(0, 4294967296)"#,
            "slice 0..4294967296 out of bounds for length 3",
        ),
        (r#""aé".slice(0, 2)"#, "slice 0..2 is not on a character boundary"),
        (r#""aé".slice(2, 3)"#, "slice 2..3 is not on a character boundary"),
        (r#""é".slice(1, 3)"#, "slice 1..3 out of bounds for length 2"),
        (
            r#""abc".to_bytes().slice(1, 9)"#,
            "slice 1..9 out of bounds for length 3",
        ),
        (
            r#""abc".to_bytes().slice(2, 1)"#,
            "slice 2..1 out of bounds for length 3",
        ),
    ] {
        let src = format!("fn main() -> Int {{ {call}.len() }}");
        let (m, start, end) = both(&src).unwrap_err();
        assert_eq!((m.as_str(), &src[start..end]), (msg, call));
    }
}

/// A closure holds its own reference (+1) to each capture, released when the closure dies:
/// the captured value outlives the closure and the closure outlives its scope's locals.
#[test]
fn closure_copies_and_releases_its_captures() {
    let src = r#"fn make(s: Str) -> fn(Int) -> Str { let t = s + "!"; |n| t + n.to_str() }
        fn main() -> Str {
            let s = "a" + "b";
            let mut out = "";
            if true { let f = |x: Int| s + x.to_str(); out += f(1); }
            let g = make(s);
            out + s + g(2)
        }"#;
    assert_eq!(value(src), "ab1abab!2");
}

/// The callee of a call through a value is dropped after the call: a fresh closure from a
/// call, or one read from a list.
#[test]
fn callee_is_dropped_after_the_call() {
    let src = r#"fn adder(n: Int) -> fn(Str) -> Str { let p = n.to_str() + ":"; |s| p + s }
        fn main() -> Str {
            let fs = [adder(7), adder(8)];
            let mut out = "";
            for i in 0..3 { out += adder(i)("x" + "") + (fs[i % 2])("y" + ""); }
            out
        }"#;
    assert_eq!(value(src), "0:x7:y1:x8:y2:x7:y");
}

/// Closures in struct fields and lists, called after the locals they captured are gone.
#[test]
fn closures_stored_and_called_later() {
    let src = r#"struct Op { name: Str, run: fn(Str) -> Str }
        fn ops() -> List<Op> {
            let k = "k" + "";
            [Op { name: "add" + "", run: |x| x + k }, Op { name: "dup", run: |x| x + x }]
        }
        fn main() -> Str {
            let mut out = "";
            let os = ops();
            for op in os { out += op.name + "=" + (op.run)("a" + "") + " "; }
            let o = os[0];
            let fs: List<fn(Str) -> Str> = [o.run, |x| x];
            out + (fs[0])("b") + (os[1].run)("c")
        }"#;
    assert_eq!(value(src), "add=ak dup=aa bkcc");
}

/// A closure returning a closure: the inner one captures the outer's parameter and, through
/// the outer, a local of `main`.
#[test]
fn closure_returning_a_closure() {
    let src = r#"fn main() -> Str {
            let a = "a" + "";
            let add = |x: Str| |y: Str| x + y + a;
            let f = add("x" + "");
            let g = add("z" + "");
            let nested = |x: Str| { let b = "b" + ""; let h = |y: Str| x + y + a + b; h("1") };
            f("y" + "") + g("w") + add("p")("q") + nested("n" + "")
        }"#;
    assert_eq!(value(src), "xyazwapqan1ab");
}

/// A function used as a value is one pinned object: copied and dropped any number of times,
/// never freed, and displayed `<fn name>`; a closure displays `<closure>`.
#[test]
fn function_items_are_pinned() {
    let src = r#"fn double(x: Int) -> Int { x * 2 }
        fn main() -> Int {
            let mut n = 0;
            for i in 0..1000 { let f = double; let fs = [f, double]; let g = fs[1]; n += g(i) - f(i); n += (fs[0])(1); }
            n
        }"#;
    assert_eq!(value(src), "2000");
    let src = "fn double(x: Int) -> Int { x * 2 } fn main() -> List<fn(Int) -> Int> { [double] }";
    assert_eq!(value(src), "[<fn double>]");
    assert_eq!(value("fn f() {} fn main() -> fn() { f }"), "<fn f>");
    let src = r#"struct H { f: fn(Int) -> Int, g: Option<fn() -> Str> }
        fn main() -> H { let s = "s" + ""; H { f: |x| x, g: Some(|| s) } }"#;
    assert_eq!(value(src), "H { f: <closure>, g: Some(<closure>) }");
}

/// Each call through a closure gives the lifted function its own reference to each capture,
/// so a closure called many times keeps its captures and leaks nothing.
#[test]
fn closure_called_in_a_loop() {
    let src = r#"fn main() -> Int {
            let s = "abc" + "";
            let xs = [1, 2];
            let f = |i: Int| s.len() + xs.len() + i;
            let mut n = 0;
            for i in 0..1000 { n += f(i); }
            n + s.len()
        }"#;
    assert_eq!(value(src), "504503");
}

/// Captures and parameters of every kind of value: `()`, `Bool`, `Float`, and a closure.
#[test]
fn closures_over_scalars_and_unit() {
    let src = r#"fn main() -> Str {
            let u = ();
            let b = true;
            let x = 1.5;
            let inner = |n: Int| n + 1;
            let f = |v: (), y: Float| { let w = u; if b { (x + y).to_str() + inner(1).to_str() } else { "" } };
            let g = || f((), 2.0);
            g() + f(u, 0.25)
        }"#;
    assert_eq!(value(src), "3.521.752");
}

/// Recursion through `fn` values is bounded by `--stack`, as direct recursion.
#[test]
fn deep_recursion_through_values_is_a_stack_overflow() {
    let t = std::thread::Builder::new().stack_size(4 * kio_host::MAX_STACK);
    t.spawn(|| {
        let src = "fn spin(f: fn(Int) -> Int, n: Int) -> Int { if n == 0 { 0 } else { let g = |x: Int| spin(f, x); 1 + g(n - 1) } }
            fn main() -> Int { spin(|x| x, 10000000) }";
        let e = Kio::new(Limits::default()).unwrap().run(src, vec![]).unwrap_err();
        assert_eq!(e.to_string(), "stack overflow (limit 2048 KB; raise it with --stack)");
        assert_eq!(value(&src.replace("10000000", "300")), "300");
    })
    .unwrap()
    .join()
    .unwrap();
}

/// C9b: `map`, `filter`, `any` and `all` pass each element +1, which the function consumes:
/// the list keeps its own reference and is intact afterwards.
#[test]
fn list_builtins_pass_each_element_owned() {
    let src = r#"fn b(x: Bool) -> Str { if x { "true" } else { "false" } }
        fn main() -> Str {
            let xs = ["a" + "", "bb" + "", "ccc" + ""];
            let n = xs.map(|s| s.len());
            let any = xs.any(|s| s == "zz");
            let all = xs.all(|s| s.len() > 0);
            let f = xs.filter(|s| s.len() == 9);
            xs[0] + xs[1] + xs[2] + n[2].to_str() + b(any) + b(all) + f.len().to_str()
        }"#;
    assert_eq!(value(src), "abbccc3falsetrue0");
}

/// `filter` keeps an element with a reference of its own (the call consumed the one it was
/// given): both lists outlive each other's drop.
#[test]
fn filter_keeps_its_own_reference() {
    let src = r#"fn keep(xs: List<Str>) -> List<Str> { xs.filter(|s| s.len() > 1) }
        fn main() -> Str {
            let mut ys = ["x" + ""];
            if true { let xs = ["a" + "", "bb" + "", "ccc" + ""]; ys = keep(xs); }
            let zs = ys.filter(|s| true);
            ys = [];
            zs[0] + zs[1] + zs.len().to_str()
        }"#;
    assert_eq!(value(src), "bbccc2");
    let src = "fn main() -> List<List<Int>> { let xs = [[1], [2, 3], []]; xs.filter(|l| l.len() > 0) }";
    assert_eq!(value(src), "[[1], [2, 3]]");
}

/// `map`'s new list takes each result: nothing is left over when it is dropped.
#[test]
fn map_results_go_into_the_new_list() {
    let src = r#"fn main() -> Str {
            let xs = [1, 2, 3];
            let ys = xs.map(|x| x.to_str() + "!");
            let zs = ys.map(|s| [s, s]);
            ys[2] + zs[0][1] + zs.len().to_str()
        }"#;
    assert_eq!(value(src), "3!1!3");
}

/// The receiver and the function value are released on every path of every method: an empty
/// list, a short-circuiting `any`/`all`, each variant of `Option` and `Result`, and a receiver
/// made fresh for the call.
#[test]
fn receiver_and_function_are_released() {
    let src = r#"fn b(x: Bool) -> Str { if x { "true" } else { "false" } }
        fn main() -> Str {
            let k = "k" + "";
            let e: List<Str> = [];
            let xs = ["a" + "", "b" + ""];
            let mut out = "";
            out += e.map(|s| s + k).len().to_str() + e.filter(|s| s == k).len().to_str();
            out += b(e.any(|s| s == k)) + b(e.all(|s| s == k));
            out += b(xs.any(|s| s + k == "ak")) + b(xs.all(|s| s + k == "bk"));
            out += ["x" + ""].map(|s| s + k)[0] + ["y" + ""].filter(|s| s != k)[0];
            let some = Some("s" + "");
            let none: Option<Str> = None;
            out += some.map(|s| s + k).unwrap_or("") + none.map(|s| s + k).unwrap_or("-");
            out += some.and_then(|s| Some(s + k)).unwrap_or("") + none.and_then(|s| Some(s + k)).unwrap_or("-");
            let ok: Result<Str, Str> = Ok("o" + "");
            let err: Result<Str, Str> = Err("e" + "");
            out += ok.map(|s| s + k).unwrap_or("") + err.map(|s| s + k).unwrap_or("-");
            out += ok.map_err(|s| s + k).unwrap_or("") + err.map_err(|s| s + k).err().unwrap_or("");
            out += ok.and_then(|s| Ok(s + k)).unwrap_or("") + err.and_then(|s| Ok(s + k)).unwrap_or("-");
            out += Some("t" + "").map(|s| s + k).unwrap_or("");
            out
        }"#;
    assert_eq!(value(src), "00falsetruetruefalsexkysk-sk-ok-oekok-tk");
}

/// The variant a built-in does not call on is rebuilt as the result's type: the pinned `None`
/// of `Option<Str>`; a new `Err` of the result's descriptor holding its own reference to the
/// error; the receiver itself when the types are equal.
#[test]
fn untouched_variants_are_rebuilt() {
    let src = r#"fn main() -> List<Option<Str>> {
            let n: Option<Int> = None;
            let m = n.map(|x| x.to_str());
            [m, n.and_then(|x| Some(x.to_str())), m]
        }"#;
    assert_eq!(value(src), "[None, None, None]");
    let src = r#"fn main() -> Str {
            let mut out = "";
            let r: Result<Int, Str> = Err("bad" + "");
            let a = r.map(|x| x.to_str());
            let b = r.map(|x| x + 1);
            let c = r.and_then(|x| Ok([x]));
            if true { let d = r; }
            let s: Result<Int, Str> = Ok(4);
            let t = s.map_err(|e| e.len());
            out += a.err().unwrap_or("") + b.err().unwrap_or("") + c.err().unwrap_or("");
            match t { Ok(v) => { out += v.to_str(); } Err(_) => {} }
            out
        }"#;
    assert_eq!(value(src), "badbadbad4");
    let src = r#"fn main() -> Result<List<Int>, Str> { let r: Result<Int, Str> = Err("x" + ""); r.map(|x| [x]) }"#;
    assert_eq!(both(src), Ok("x".to_string()));
    // The reused `Err` outlives the receiver's local; the objects made after it would take
    // its memory if it had no reference of its own.
    let src = r#"fn g(n: Int) -> Result<Int, Str> { let r: Result<Int, Str> = Err(n.to_str() + "!"); r.map(|x| x + 1) }
        fn main() -> Str {
            let a = g(1);
            let b = g(2);
            let mut out = "";
            match a { Err(e) => { out += e; } Ok(_) => {} }
            match b { Err(e) => { out += e; } Ok(_) => {} }
            out
        }"#;
    assert_eq!(value(src), "1!2!");
}

/// A closure capturing a `Str`, called by `map` on 1,000 elements: each call gets its own
/// reference to the capture, and nothing leaks.
#[test]
fn map_with_a_capturing_closure_over_many_elements() {
    let src = r#"fn main() -> Int {
            let s = "abc" + "";
            let mut xs: List<Int> = [];
            for i in 0..1000 { xs.push(i); }
            let ys = xs.map(|x| s + x.to_str());
            let zs = ys.filter(|y| y.len() == 5).map(|y| y.len() + s.len());
            ys.len() + zs.len() + zs[0] + s.len()
        }"#;
    assert_eq!(value(src), "1101");
}

/// The interpreter's order: the receiver, then the function value once, then the calls in list
/// order; `any`/`all` stop early; an error inside the function has the function's span.
#[test]
fn functions_given_to_builtins_run_in_order() {
    assert_eq!(value("fn main() -> Bool { [1, 0].any(|x| 10 / x > 0) }"), "true");
    assert_eq!(value("fn main() -> Bool { [-1, 0].all(|x| 10 / x > 0) }"), "false");
    let src = "fn main() -> Bool { [0, 1].all(|x| 10 / x > 0) }";
    let (m, start, end) = both(src).unwrap_err();
    assert_eq!((m.as_str(), &src[start..end]), ("division by zero", "10 / x"));
    let src = "fn main() -> Int {
            let mut n = 1;
            let xs = [{ n = n * 10; n }, 0];
            xs.map({ n = n + 1; |x: Int| x + n })[0]
        }";
    assert_eq!(value(src), "21");
    // `?` in the function returns from the function; an exit while the function value is
    // evaluated releases the receiver.
    let src = r#"fn half(x: Int) -> Result<Int, Str> { if x % 2 == 0 { Ok(x / 2) } else { Err("odd" + "") } }
        fn f(r: Result<Int, Str>, stop: Bool) -> Result<Int, Str> {
            let xs = ["a" + ""];
            let ys = xs.map(if stop { return Err("stop" + ""); } else { |s: Str| s });
            r.and_then(|x| { let h = half(x)?; Ok(h + ys.len()) })
        }
        fn main() -> Str {
            let a = f(Ok(4), false);
            let b = f(Ok(3), false);
            let c = f(Ok(4), true);
            a.unwrap_or(0).to_str() + b.err().unwrap_or("") + c.err().unwrap_or("")
        }"#;
    assert_eq!(value(src), "3oddstop");
}

// Fewer reference counts (C8b2): last uses move, local operands are borrowed. Each test is a
// program that frees too early, frees twice or leaks if its rule is wrong.

/// A last use hands over the local's reference and zeroes the slot, so the scope's end and the
/// exits drop nothing: as an argument, a `let`, a block's tail, `return`, in one branch, and of
/// a parameter. New strings of the same size reuse a freed object's memory, so a second drop
/// of a moved local frees one of them.
#[test]
fn last_uses_move() {
    let src = r#"fn f(s: Str) -> Str { s + "!" }
        fn id(s: Str) -> Str { s }
        fn ret(s: Str) -> Str { let t = s + "?"; return t; }
        fn pick(a: Str, b: Str, first: Bool) -> Str { if first { a } else { b } }
        fn main() -> Str {
            let a = 1.to_str() + "a";
            let b = f(a);
            let r1 = 2.to_str() + "b";
            let c = id(b);
            let d = c;
            let r2 = 3.to_str() + "c";
            let e = { let x = d + "x"; x };
            let g = if e.len() > 0 { id(e) } else { e + "no" };
            let h = pick(g, r1 + "", true);
            ret(h) + r1 + r2
        }"#;
    assert_eq!(value(src), "1a!x?2b3c");
}

/// A read with a later use is a copy: before `a + b`, before `||`, a `match` arm or an `if`
/// branch that may read it, or in a pass of a loop when the local is declared outside it.
#[test]
fn reads_before_a_later_use_copy() {
    let src = r#"fn f(s: Str) -> Str { s + "!" }
        fn main() -> Str {
            let a = 1.to_str();
            let b = f(a);
            let c = a + b;
            let mut acc = "";
            for i in 0..3 { acc = acc + f(c); }
            let mut n = 0;
            while n < 20 { let t = f(acc); n += t.len(); }
            let k = if n > 100 { f(c) } else { c + "" };
            let d = 2.to_str();
            let both = f(d).len() > 5 || d.len() > 0;
            let e = 3.to_str();
            let arm = match f(e).len() { 2 => e + "m", _ => "" };
            let z = 4.to_str();
            let mut out = "";
            for i in 0..3 { out = out + f(z); }
            let mut j = 0;
            while j < 2 { out = out + f(z); j += 1; }
            let y = 5.to_str();
            let fy = f(y);
            let then = if fy.len() > 1 { y + "t" } else { "e" };
            acc + "|" + k + "|" + c + n.to_str() + arm + if both { "T" } else { "F" } + out + then
        }"#;
    assert_eq!(value(src), "11!!11!!11!!|11!|11!263mT4!4!4!4!4!5t");
}

/// `x = f(x)` moves `x` into the call and stores the result; `x += f(x)` and a place write
/// read `x` after the value, so a read of `x` in the value is a copy.
#[test]
fn assignments_and_place_writes_read_after_the_value() {
    let src = r#"fn f(s: Str) -> Str { s + "!" }
        fn sum(xs: List<Int>) -> Int { let mut n = 0; for x in xs { n += x; } n }
        fn main() -> Str {
            let mut s = 1.to_str();
            s = f(s);
            s += f(s);
            let mut xs = [1, 2];
            xs[0] = sum(xs);
            xs.push(sum(xs));
            let mut m: Map<Str, Str> = Map::new();
            m.insert(s, f(s));
            s + "|" + xs[0].to_str() + xs[2].to_str() + m.len().to_str()
        }"#;
    assert_eq!(value(src), "1!1!!|351");
}

/// A borrowed operand is the local itself, so a later operand must not reassign it, change it
/// in place or move it: then the local is evaluated as a copy instead.
#[test]
fn borrowed_operands_see_no_later_change() {
    let src = r#"fn f(s: Str) -> Str { s + "!" }
        fn g(xs: List<Str>) -> Int { xs.len() }
        fn main() -> Str {
            let a = 1.to_str();
            let e1 = a == f(a);
            let mut b = 2.to_str();
            let e2 = b == { b = 3.to_str(); b };
            let mut c = 4.to_str();
            let s = c + { c = c + "x"; c };
            let mut xs = [5.to_str()];
            let n = xs[{ xs = [6.to_str(), 7.to_str()]; 0 }];
            let mut ys = [8.to_str()];
            let k = ys.contains({ ys.push(9.to_str()); ys[1] });
            let zs = [1.to_str()];
            let m = zs.len() + g(zs);
            let tf = |b: Bool| if b { "T" } else { "F" };
            tf(e1) + tf(e2) + s + n + tf(k) + m.to_str()
        }"#;
    assert_eq!(value(src), "FF44x5F2");
}

/// Borrowed and not dropped: a local `match` scrutinee (whose arm reassigns it), the operand of
/// `?`, a called `fn` value, the receiver and function of `map`, a map key, and appended parts.
/// Each is used again afterwards, so a drop of the borrow frees it early.
#[test]
fn borrows_are_not_dropped() {
    let src = r#"fn first(o: Option<Str>) -> Option<Str> { let x = o?; let y = o?; Some(x + y) }
        fn main() -> Str {
            let mut o = Some(1.to_str());
            let m = match o { Some(v) => { o = None; v + "m" }, None => "" };
            let p = match o { Some(v) => v, None => 2.to_str() };
            let q = first(Some(3.to_str())).unwrap_or("");
            let k = 4.to_str();
            let f = |x: Str| x + k;
            let r = f(5.to_str()) + f(6.to_str());
            let xs = [7.to_str()];
            let g = |x: Str| x + "g";
            let ys = xs.map(g);
            let zs = xs.map(g);
            let key = 8.to_str() + "k";
            let mut mp: Map<Str, Int> = Map::new();
            mp.insert(key, 1);
            mp.insert(key, mp.get(key).unwrap_or(0) + 1);
            mp.remove(key);
            let t = 9.to_str();
            let mut s = "s" + "";
            s = s + t + t;
            s += t;
            m + p + q + r + ys[0] + zs[0] + xs[0] + key + mp.len().to_str() + s + t + k
        }"#;
    assert_eq!(value(src), "1m23354647g7g78k0s99994");
}

/// `len`, an index and `push` on `Bytes` are inline when in range and with room (C8b2); the
/// runtime grows the buffer and reports errors, also for a bad byte when there is room.
#[test]
fn bytes_inline_paths() {
    let src = r#"fn main() -> Int {
            let mut b = "".to_bytes();
            for i in 0..40 { b.push(i * 6); }
            let c = b;
            b.push(7);
            "héllo".len() * 1000000 + b.len() * 10000 + c.len() * 100 + b[39] + b[40]
        }"#;
    assert_eq!(value(src), "6414241");
    for (push, want) in [
        ("256", "byte 256 out of range 0..=255"),
        ("0 - 1", "byte -1 out of range 0..=255"),
    ] {
        let src = format!("fn main() {{ let mut b = \"\".to_bytes(); b.push(1); b.push({push}); }}");
        assert_eq!(error(&src), want);
    }
    let src = r#"fn main() -> Int { let mut b = "a".to_bytes(); b.push(1); b[2] }"#;
    assert_eq!(error(src), "index 2 out of bounds for length 2");
}

/// Parameters that take a reference stay owned (C8b4): stored in a list, returned, moved into
/// a `let mut` and changed, captured, passed on to an owned parameter. The caller's `a` and `xs`
/// are used afterwards, so a callee that kept or changed the caller's reference without its
/// own count would free or change them.
#[test]
fn parameters_taking_a_reference_stay_owned() {
    let src = r#"fn stored(s: Str) -> List<Str> { [s] }
        fn returned(s: Str) -> Str { s }
        fn moved(xs: List<Int>) -> List<Int> { let mut ys = xs; ys.push(9); ys }
        fn captured(s: Str) -> fn(Int) -> Str { |n: Int| s + n.to_str() }
        fn passed(s: Str) -> Str { returned(s) }
        fn main() -> Str {
            let a = 1.to_str() + "a";
            let l = stored(a);
            let b = returned(a);
            let xs = [1, 2];
            let ys = moved(xs);
            let f = captured(a);
            let c = passed(a);
            let n = xs.len() * 10 + ys.len();
            a + l[0] + b + n.to_str() + f(5) + c
        }"#;
    assert_eq!(value(src), "1a1a1a231a51a");
}

/// A borrowed parameter's argument whose local dies at the call (C8b4): the local's last use
/// is lent, not moved, and the local is dropped and emptied after the call; a local passed
/// twice is copied for the first (a later argument mentions it) and lent for the second.
#[test]
fn a_local_lent_at_its_last_use_dies_after_the_call() {
    let src = r#"fn len2(s: Str, t: Str) -> Int { s.len() * 10 + t.len() }
        fn main() -> Int {
            let n = { let s = 1.to_str() + "abc"; len2(s, s) };
            let a = 2.to_str() + "x";
            let m = len2(a, "yz");
            let k = if m > 0 { let b = 3.to_str(); len2(b, b + "q") } else { 0 };
            let mut j = 0;
            for i in 0..3 { let c = i.to_str() + "c"; j += len2(c, c); }
            n * 1000000 + m * 10000 + k * 100 + j
        }"#;
    assert_eq!(value(src), "44221266");
}

/// Temporaries lent to a borrowing callee are dropped after the call (C8b4): results of calls,
/// concatenations, list elements, fields, and a field read in place from a local.
#[test]
fn temporaries_lent_to_a_callee_are_dropped() {
    let src = r#"struct P { name: Str, tags: List<Str> }
        fn len2(s: Str, t: Str) -> Int { s.len() * 10 + t.len() }
        fn count(xs: List<Str>) -> Int { xs.len() }
        fn mk(n: Int) -> Str { n.to_str() + "m" }
        fn main() -> Int {
            let p = P { name: 1.to_str() + "p", tags: [2.to_str(), 3.to_str()] };
            let a = len2(mk(1), mk(22) + "x");
            let b = len2(p.name, p.tags[1]);
            let c = count(p.tags) + count([mk(3), mk(4)]) + count(P { name: "", tags: [] }.tags);
            let d = len2(p.name + p.name, p.name);
            a * 1000000 + b * 10000 + c * 100 + d
        }"#;
    assert_eq!(value(src), "24210442");
}

/// Recursion with borrowed parameters (C8b4): a tree folded with a borrowed separator, mutual
/// recursion passing a borrowed string down 300 calls, and a builder lending its tag.
#[test]
fn recursion_with_borrowed_parameters() {
    let src = r#"enum T { Leaf(Str), Node(List<T>) }
        fn build(d: Int, tag: Str) -> T {
            if d == 0 { T::Leaf(tag + d.to_str()) }
            else { T::Node([build(d - 1, tag), build(d - 1, tag + "r")]) }
        }
        fn size(t: T, sep: Str) -> Int {
            match t {
                T::Leaf(s) => s.len() + sep.len(),
                T::Node(kids) => { let mut n = 0; for k in kids { n += size(k, sep); } n }
            }
        }
        fn even(s: Str, n: Int) -> Bool { if n == 0 { s.len() > 0 } else { odd(s, n - 1) } }
        fn odd(s: Str, n: Int) -> Bool { if n == 0 { s.len() == 0 } else { even(s, n - 1) } }
        fn main() -> Int {
            let t = build(6, "t");
            let sep = ", " + "";
            let e = if even(sep, 300) { 1 } else { 0 };
            size(t, sep) * 10 + size(build(2, 1.to_str()), "") + e
        }"#;
    assert_eq!(value(src), "4493");
}

/// Functions with borrowed parameters called through values (C8b4): each table entry passes
/// its arguments owned and drops those the function borrows after the call; a borrowed
/// capture is passed without a new reference.
#[test]
fn borrowed_parameters_through_values() {
    let src = r#"fn len2(s: Str, t: Str) -> Int { s.len() * 10 + t.len() }
        fn main() -> Int {
            let f = len2;
            let a = 1.to_str() + "a";
            let x = f(a, a + "b") + f(2.to_str(), a);
            let k = 3.to_str() + "kk";
            let g = |s: Str| s.len() + k.len();
            let xs = [a, k, 4.to_str()];
            let lens = xs.map(g);
            let h = |n: Int| k.len() + n;
            let y = h(1) + h(2) + g(a + a);
            let any = xs.any(|s: Str| s == k);
            x * 10000 + lens[0] * 1000 + lens[1] * 100 + y + if any { 1 } else { 0 }
        }"#;
    assert_eq!(value(src), "355617");
}

/// A local lent in place must not be changed by a later argument (C8b4): then it is evaluated
/// as a copy before that argument runs, as the interpreter reads it.
#[test]
fn a_later_argument_cannot_change_a_lent_local() {
    let src = r#"struct P { name: Str }
        fn cat(a: Str, b: Str) -> Str { a + b }
        fn main() -> Str {
            let mut y = 1.to_str();
            let r = cat(y, { y = 2.to_str(); y });
            let mut p = P { name: 3.to_str() };
            let q = cat(p.name, { p = P { name: 4.to_str() }; p.name });
            r + y + q + p.name
        }"#;
    assert_eq!(value(src), "122344");
}

/// `for` over a borrowed parameter uses the caller's list (C8b4), also when the loop is left
/// by `return` or `break`.
#[test]
fn for_over_a_borrowed_parameter() {
    let src = r#"fn find(xs: List<Str>, w: Str) -> Int {
            let mut i = 0;
            for x in xs { if x == w { return i; } i += 1; }
            0 - 1
        }
        fn upto(xs: List<Str>, w: Str) -> Int {
            let mut n = 0;
            for x in xs { if x == w { break; } n += x.len(); }
            n
        }
        fn main() -> Int {
            let xs = [1.to_str(), 22.to_str(), 333.to_str()];
            find(xs, 22.to_str()) * 1000 + find(xs, "") * 100 + upto(xs, 333.to_str()) + xs.len()
        }"#;
    assert_eq!(value(src), "906");
}

/// Inline allocation (C8b5) reuses a freed block whose slots still hold the old object's
/// pointers. A part that exits before the others are written frees the new object, which must
/// find 0 in every pointer slot not yet written: here `r?` exits from a `P` whose `a` and `b`
/// were last a freed `P`'s, and from the `Ok` around it.
#[test]
fn a_reused_block_starts_with_empty_pointer_slots() {
    let src = r#"struct P { a: Str, b: Str, n: Int }
        fn mk(i: Int, r: Result<Str, Str>) -> Result<P, Str> {
            Ok(P { n: i, b: r?, a: "a" + i.to_str() })
        }
        fn main() -> Str {
            let mut out = "";
            for i in 0..40 {
                let p = P { a: "x" + i.to_str(), b: "y" + i.to_str(), n: i };
                out += p.a + p.b;
                let r: Result<Str, Str> = if i % 3 == 0 { Ok("b" + i.to_str()) } else { Err("e" + i.to_str()) };
                match mk(i, r) { Ok(q) => { out += q.a + q.b; }, Err(e) => { out += e; } }
            }
            out.len().to_str() + out.slice(0, 20)
        }"#;
    assert_eq!(value(src), "368x0y0a0b0x1y1e1x2y2e2");
}

/// Objects of several size classes and closures, built and dropped in turns so each reuses
/// blocks of the others' freed objects (inline allocation pops the free lists, C8b5).
#[test]
fn inline_allocation_reuses_blocks_of_every_class() {
    let src = r#"struct S1 { a: Str }
        struct S3 { a: Str, b: Int, c: Str }
        struct S6 { a: Int, b: Str, c: Int, d: Str, e: Int, f: Str }
        struct S8 { a: Str, b: Str, c: Str, d: Str, e: Str, f: Str, g: Str, h: Str }
        enum E { A(Str), B(Int, Str, Str), C }
        fn main() -> Int {
            let mut n = 0;
            for i in 0..200 {
                let s = i.to_str();
                let x1 = S1 { a: s + "" };
                let x3 = S3 { a: s, b: i, c: x1.a };
                let x6 = S6 { a: 1, b: s, c: 2, d: x3.c, e: 3, f: s + "!" };
                let x8 = S8 { a: s, b: s, c: s, d: s, e: s, f: s, g: s, h: x6.f };
                let e = if i % 3 == 0 { E::A(x8.h) } else if i % 3 == 1 { E::B(i, s, x8.a) } else { E::C };
                let k = i;
                let f = |m: Int| m + k + x6.b.len();
                n += match e { E::A(t) => t.len(), E::B(j, _, t) => j + t.len(), E::C => f(1) };
                n += x8.h.len() + x6.d.len() + f(0);
            }
            n
        }"#;
    assert_eq!(value(src), "35460");
}

// HashMap (C13): the `Map` tests above, on `HashMap`, plus insertion order, order-insensitive
// `==`, copy-on-write through a callee and keys built to collide.

#[path = "../../lang/tests/common/collide.rs"]
mod collide;

#[test]
fn hash_maps_values_and_builtins() {
    let src = r#"fn main() -> Str {
        let mut m: HashMap<Str, Int> = HashMap::new(); m.insert("b", 2); m.insert("a", 1); m.insert("c", 3); m.remove("c"); m.remove("zz");
        let ks = m.keys();
        let mut n: HashMap<Str, Int> = HashMap::new(); n.insert("a", 1); n.insert("b", 2);
        let mut e: HashMap<Int, ()> = HashMap::new(); e.insert(1, ()); e.remove(1);
        ks[0] + ks[1] + m.len().to_str() + if m == n { "T" } else { "F" } + e.len().to_str()
            + m.get("a").unwrap_or(9).to_str() + m.get("c").unwrap_or(9).to_str()
    }"#;
    assert_eq!(value(src), "ba2T019");
}

/// As `map_insert_remove_and_keys_ownership`, and the keys keep insertion order: a replaced
/// value keeps its key's place, a removed key loses it.
#[test]
fn hash_map_insert_remove_and_keys_ownership() {
    let src = r#"fn main() -> Str {
        let mut m: HashMap<Str, Str> = HashMap::new();
        for i in 0..10 { m.insert(i.to_str() + "k", i.to_str() + "v"); m.insert(i.to_str() + "k", "v" + i.to_str()); }
        for i in 0..5 { m.remove(i.to_str() + "k"); }
        m.insert("0k", "again");
        let mut n = 0;
        for i in 0..3 { n += m.keys().len(); n += m.keys()[0].len(); }
        let ms = [m]; let mut ms2 = ms; ms2[0].remove("9k");
        let ks = m.keys();
        (n * 100 + m.len() * 10 + ms2[0].len()).to_str() + ks[0] + ks[5] + m.get("0k").unwrap_or("-")
    }"#;
    assert_eq!(value(src), "24655k0kagain");
}

/// A callee changing its copy changes only the copy, in both kinds of value a map holds.
#[test]
fn hash_map_copy_on_write_through_a_callee() {
    let src = r#"fn grow(m: HashMap<Str, List<Int>>) -> HashMap<Str, List<Int>> {
            let mut n = m; n.insert("z", [9]); n.remove("a"); n.insert("a", [8]); n
        }
        fn count(m: HashMap<Int, Int>) -> Int { let mut n = m; for i in 0..100 { n.insert(i, i); } n.len() }
        fn main() -> List<HashMap<Str, List<Int>>> {
            let mut a: HashMap<Str, List<Int>> = HashMap::new();
            a.insert("a", [1]); a.insert("b", []);
            let mut c: HashMap<Int, Int> = HashMap::new(); c.insert(-1, 0);
            let k = count(c) + c.len();
            a.insert("n", [k]);
            [grow(a), a]
        }"#;
    assert_eq!(
        value(src),
        r#"[{"b": [], "n": [102], "z": [9], "a": [8]}, {"a": [1], "b": [], "n": [102]}]"#
    );
}

#[test]
fn hash_map_equality_ignores_order() {
    let src = r#"fn main() -> List<Bool> {
        let mut a: HashMap<Int, List<Str>> = HashMap::new();
        let mut b: HashMap<Int, List<Str>> = HashMap::new();
        for i in 0..20 { a.insert(i, [i.to_str()]); b.insert(19 - i, [(19 - i).to_str()]); }
        let mut c = b; c.insert(3, ["x"]);
        let mut d = b; d.remove(3);
        let mut e = d; e.insert(20, ["3"]);
        [a == b, a != b, a == c, a == d, a == e, d == d]
    }"#;
    assert_eq!(value(src), "[true, false, false, false, false, true]");
}

#[test]
fn hash_map_display_in_insertion_order() {
    let src = r#"fn main() -> HashMap<Str, List<Int>> { let mut m: HashMap<Str, List<Int>> = HashMap::new(); m.insert("k", [1, 2]); m.insert("a", []); m.insert("k", [3]); m }"#;
    assert_eq!(outcome(src), (r#"{"k": [3], "a": []}"#.to_string(), false));
    let src = "fn main() -> HashMap<Int, Option<Float>> { let mut m: HashMap<Int, Option<Float>> = HashMap::new(); m.insert(5, None); m.insert(-5, Some(0.0 / 0.0)); m }";
    assert_eq!(outcome(src), ("{5: None, -5: Some(NaN)}".to_string(), false));
}

/// Many inserts and removes: the table grows and compacts, and every key and value is freed
/// (each run checks no object is left).
#[test]
fn hash_map_grows_and_compacts() {
    let src = r#"fn main() -> Str {
        let mut m: HashMap<Str, Str> = HashMap::new();
        for i in 0..3000 { m.insert("key " + i.to_str(), i.to_str()); }
        for i in 0..2990 { m.remove("key " + i.to_str()); }
        let mut n: HashMap<Int, Int> = HashMap::new();
        for i in 0..3000 { n.insert(i * 7919, i); if i % 3 == 0 { n.remove((i - 3) * 7919); } }
        let ks = m.keys();
        ks[0] + ks[9] + m.len().to_str() + n.len().to_str() + n.get(2999 * 7919).unwrap_or(0).to_str()
    }"#;
    assert_eq!(value(src), "key 2990key 29991020012999");
}

/// C8c1: an unboxed enum (`Option`, `Result`, a one-slot user enum) in every position: returned,
/// passed owned and borrowed, stored in a list, a field and a map, captured, compared, displayed
/// by `main`, matched, `?`, nested (`Option<Option<Int>>`, `Some(None)`), assigned, popped,
/// iterated, and from every runtime operation that gives one. Each run checks no object is left.
#[test]
fn unboxed_enums_in_every_position() {
    let src = r#"struct P { o: Option<Str>, r: Result<Int, Str> }
        enum J { Null, N(Int), S(Str), L(List<J>) }
        enum C { Red, Green }
        fn some(s: Str) -> Option<Str> { Some(s + "!") }
        fn pass(o: Option<Str>, d: Str) -> Str { o.unwrap_or(d) }
        fn lent(o: Option<Str>) -> Int { match o { Some(s) => s.len(), None => -1 } }
        fn q(o: Option<Str>) -> Option<Int> { let s = o?; Some(s.len()) }
        fn r(x: Result<Str, Int>) -> Result<Int, Int> { let s = x?; Ok(s.len()) }
        fn show(j: J) -> Str { match j { J::Null => "null", J::N(n) => n.to_str(), J::S(s) => s, J::L(xs) => xs.map(show).join(",") } }
        fn main() -> Str {
            let k = "k" + "";
            let a = some(k);
            let b: Option<Str> = None;
            let p = P { o: a, r: Err("bad" + "") };
            let xs = [a, b, p.o, Some("z" + "")];
            let mut m: Map<Str, Option<Str>> = Map::new();
            m.insert("x", a);
            m.insert("y", b);
            let f = |d: Str| pass(a, d) + pass(b, d);
            let bad: Result<Int, Str> = Err("bad");
            let eq = if a == xs[0] && a != b && p.r == bad && xs[1] == b { "eq" } else { "ne" };
            let n = q(a).unwrap_or(-1) + q(b).unwrap_or(-1) + r(Ok("abc" + "")).unwrap_or(0) + r(Err(7)).unwrap_or(0);
            let nested: Option<Option<Int>> = Some(None);
            let deep = match nested { Some(Some(x)) => x, Some(None) => -2, None => -3 };
            let deeper = match Some(Some(5)) { Some(Some(x)) => x, _ => 0 };
            let mut c = Some("c" + "");
            c = None;
            c = Some("d" + "");
            let mut ys = ["p" + "", "q" + ""];
            let popped = ys.pop().unwrap_or("-") + ys.pop().unwrap_or("-") + ys.pop().unwrap_or("-");
            let mut count = 0;
            for o in xs { if o.is_some() { count += 1; } }
            let j = J::L([J::N(1), J::S("s" + ""), J::Null, J::L([])]);
            let js = [J::N(2), J::Null];
            let colors = [C::Red, C::Green, C::Red];
            let ceq = if C::Red == C::Green || colors[0] != C::Red { "x" } else { "" };
            let parsed = "12".parse_int().unwrap_or(0) + "x".parse_int().unwrap_or(-100)
                + "a-b".find("-").unwrap_or(-1) + "ab".strip_prefix("a").unwrap_or("?").len()
                + "1.5".parse_float().unwrap_or(0.0).to_int().unwrap_or(0);
            let ok: Result<Str, Str> = Ok("o" + "");
            let err: Result<Str, Str> = Err("e" + "");
            let conv = ok.ok().unwrap_or("-") + err.err().unwrap_or("-") + ok.err().unwrap_or("-")
                + a.ok_or("none").unwrap_or("-") + b.ok_or("none" + "").unwrap_or_else(|e| e + "!")
                + a.map(|s| s + s).unwrap_or("-") + b.and_then(|s| Some(s)).unwrap_or("-")
                + err.map_err(|e| e + e).unwrap_or_else(|e| e);
            let contains = if xs.contains(None) && !xs.contains(Some("w")) { "has" } else { "lacks" };
            f("D") + eq + n.to_str() + deep.to_str() + deeper.to_str() + c.unwrap_or("-")
                + popped + count.to_str() + show(j) + show(js[0]) + show(js[1]) + colors.len().to_str() + ceq
                + lent(p.o).to_str() + lent(xs[1]).to_str() + parsed.to_str() + conv + contains
                + m.get("x").unwrap_or(None).unwrap_or("-") + m.get("y").unwrap_or(Some("w")).unwrap_or("-")
                + m.get("z").unwrap_or(Some("w")).unwrap_or("-")
        }"#;
    assert_eq!(
        value(src),
        "k!Deq4-25dqp-31,s,null,2null32-1-85oe-k!none!k!k!-eehask!-w"
    );
    // Displayed by `main`: boxed for the runtime, every variant shape.
    assert_eq!(value("fn main() -> Option<Int> { Some(3) }"), "Some(3)");
    assert_eq!(value(r#"fn main() -> Result<Str, Int> { Err(4) }"#), "4");
    assert_eq!(
        value(r#"fn main() -> Result<Option<Str>, Str> { Ok(Some("s" + "")) }"#),
        r#"Ok(Some("s"))"#
    );
    assert_eq!(value("enum C { Red, Green } fn main() -> C { C::Green }"), "C::Green");
    assert_eq!(
        value("enum J { N(Int), S(Str) } fn main() -> J { J::S(\"x\" + \"\") }"),
        r#"J::S("x")"#
    );
    assert_eq!(value("fn main() -> Option<Option<Int>> { Some(None) }"), "Some(None)");
    assert_eq!(
        outcome(r#"fn main() -> Result<Int, Str> { let e: Result<Int, Str> = Err("no" + ""); let x = e?; Ok(x) }"#),
        ("no".into(), true)
    );
}

/// C8c1: an unboxed value whose variants carry a pointer or a scalar (`Result<Str, Int>`, a
/// `Json`-like enum) is dropped by its tag, so an `Int` payload is never treated as a pointer,
/// through every exit: scope end, `return`, `break`, `?`, reassignment, and a move.
#[test]
fn mixed_payload_enums_drop_by_tag() {
    let src = r#"enum J { Null, N(Int), S(Str) }
        fn pick(i: Int) -> Result<Str, Int> { if i % 2 == 0 { Ok("s" + i.to_str()) } else { Err(i * 1000003) } }
        fn early(i: Int) -> Int {
            let a = pick(i);
            let b = pick(i + 1);
            let j = if i == 0 { J::N(77) } else { J::S("t" + "") };
            if i == 0 { return 1; }
            match a { Ok(s) => s.len(), Err(n) => { let c = pick(3); n % 7 } }
        }
        fn run(i: Int) -> Result<Int, Int> {
            let a = pick(i);
            let mut j = J::N(i * 99991);
            j = J::S("x" + "");
            j = J::Null;
            let r = pick(i + 1)?;
            Ok(r.len() + early(i) + a.unwrap_or("").len())
        }
        fn main() -> Int {
            let mut total = 0;
            for i in 0..6 {
                total += run(i).unwrap_or(-1);
                if i == 4 { let z = pick(2); break; }
            }
            let moved = pick(1);
            let m2 = moved;
            total + m2.unwrap_or("").len()
        }"#;
    assert_eq!(value(src), "10");
    let src2 = src.replace(
        "fn main() -> Int {",
        "fn main() -> Int { let keep = pick(1); let kept = keep;",
    );
    assert_eq!(value(&src2), "10");
}

/// C21: every `Json` accessor on an unboxed receiver, passed as its tag and payload: a local, a
/// parameter, a field read, a list element, a match binding, a temporary (a call's result, a
/// nested `get` chain, a variant written out), each variant as the receiver (a scalar payload
/// is never a pointer), hits and misses. Each run checks no object is left.
#[test]
fn json_accessors_on_unboxed_receivers() {
    let src = r#"struct Doc { j: Json, n: Int }
        fn all(j: Json) -> Str {
            j.get("a").is_some().to_str() + j.at(0).is_some().to_str()
                + j.as_str().unwrap_or("-") + j.as_int().unwrap_or(-1).to_str()
                + j.as_float().unwrap_or(-0.5).to_str() + j.as_bool().unwrap_or(false).to_str()
                + j.as_list().unwrap_or([]).len().to_str() + j.as_map().unwrap_or(Map::new()).len().to_str() + "|"
        }
        fn doc() -> Json { "{\"a\": {\"b\": [1, \"two\", 3.5, true, null, {\"c\": \"deep\"}]}, \"k\": 7}".parse_json().unwrap_or(Json::Null) }
        fn main() -> Str {
            let j = doc();
            let d = Doc { j: doc(), n: 1 };
            let xs = [Json::Null, Json::Bool(true), Json::Num(5), Json::Float(2.5), Json::Str("s" + ""), Json::Arr([Json::Num(1)]), doc()];
            let mut out = "";
            for x in xs { out = out + all(x); }
            out = out + all(xs[4]) + all(d.j) + all(j);
            let chain = j.get("a").and_then(|a| a.get("b")).and_then(|b| b.at(5)).and_then(|c| c.get("c")).and_then(|s| s.as_str()).unwrap_or("?");
            let direct = doc().get("a").unwrap_or(Json::Null).get("b").unwrap_or(Json::Null).at(1).unwrap_or(Json::Null).as_str().unwrap_or("?");
            let k = match j.get("k") { Some(v) => v.as_int().unwrap_or(0) + v.as_float().unwrap_or(0.0).to_int().unwrap_or(0), None => -1 };
            let miss = d.j.get("zz").is_none() && d.j.at(0).is_none() && d.j.get("a").unwrap_or(Json::Null).at(-1).is_none()
                && d.j.get("a").unwrap_or(Json::Null).get("b").unwrap_or(Json::Null).at(99).is_none();
            let lit = Json::Str("lit" + "").as_str().unwrap_or("-") + Json::Num(3).as_float().unwrap_or(0.0).to_str();
            let field = d.j.get("k").unwrap_or(Json::Null).as_int().unwrap_or(0) + d.n;
            out + chain + direct + k.to_str() + miss.to_str() + lit + field.to_str()
        }"#;
    assert_eq!(
        value(src),
        "falsefalse--1-0.5false00|falsefalse--1-0.5true00|falsefalse-55false00|falsefalse--12.5false00|\
         falsefalses-1-0.5false00|falsetrue--1-0.5false10|truefalse--1-0.5false02|falsefalses-1-0.5false00|\
         truefalse--1-0.5false02|truefalse--1-0.5false02|deeptwo14truelit38"
    );
}

/// C8c1's review: `main` returning `Result<Option<Str>, Str>` stops at a `?` with unboxed
/// locals live.
#[test]
fn c8c1_review_main_result_err() {
    let src = r#"fn f(i: Int) -> Result<Option<Str>, Str> { if i > 2 { Err("too big " + i.to_str()) } else if i == 0 { Ok(None) } else { Ok(Some("v" + i.to_str())) } }
fn main() -> Result<Option<Str>, Str> {
    let a = f(0)?;
    let b = f(1)?;
    let held = Some("held" + "");
    let c = f(5)?;
    Ok(c)
}"#;
    assert_eq!(outcome(src), ("too big 5".into(), true));
}

/// C8c1's review programs, each run both ways with no object left.
#[test]
fn c8c1_review_programs() {
    let cases: [(&str, &str); 6] = [
        // loop exits (`let else`, `break`, `continue`, `?` in a `for`) with unboxed temporaries live.
        (
            r#"fn g(i: Int) -> Option<Str> { if i % 2 == 0 { Some("g" + i.to_str()) } else { None } }
fn h(i: Int) -> Result<Str, Str> { if i % 3 == 0 { Ok("h" + i.to_str()) } else { Err("eh" + i.to_str()) } }
fn pass(xs: List<Result<Str, Str>>) -> Result<Int, Str> {
    let mut n = 0;
    for x in xs {
        let held = "held" + n.to_str();
        let s = x?;
        n += s.len() + held.len();
    }
    Ok(n)
}
fn args(a: Option<Str>, b: Option<Str>, c: Option<Str>) -> Option<Str> { Some(a? + b? + c?) }
fn join3(i: Int) -> Option<Str> { Some(args(g(i), g(i + 2), g(i + 4))? + g(i)? + ("t" + "").strip_prefix("t")? + g(i + 1)?) }
fn main() -> Str {
    let mut out = "";
    for i in 0..8 {
        let keep = g(i);
        let Some(s) = g(i) else { out = out + "c"; continue; };
        let Ok(t) = h(i) else { if i > 5 { break; } out = out + "b"; continue; };
        let also = h(i + 1);
        out = out + s + t + also.unwrap_or("-") + keep.unwrap_or("?");
    }
    let mut k = 0;
    while k < 10 {
        let o = g(k);
        let r = h(k);
        match o { Some(s) => { if k == 6 { break; } out = out + s; } None => { k += 1; continue; } }
        match r { Ok(t) => { out = out + t; } Err(e) => { if k == 4 { k += 1; continue; } out = out + e; } }
        k += 1;
    }
    out = out + match pass([Ok("a" + ""), Ok("bb" + ""), Err("stop" + ""), Ok("cc" + "")]) { Ok(n) => n.to_str(), Err(e) => e };
    out = out + match pass([Ok("a" + ""), Ok("bb" + "")]) { Ok(n) => n.to_str(), Err(e) => e };
    out = out + join3(0).unwrap_or("-") + join3(1).unwrap_or("-") + join3(2).unwrap_or("-");
    out
}"#,
            "g0h0-g0cbcbcg6h6-g6cg0h0g2eh2g4stop13---",
        ),
        // literal and or-patterns inside `Option`, `Result` and `J` payloads, nested.
        (
            r#"fn cls(o: Option<Str>) -> Str { match o { Some("a") => "A", Some("b" | "c") => "BC", Some(s) => s, None => "N" } }
fn either(r: Result<Str, Str>) -> Str { match r { Ok(x) | Err(x) => x } }
fn nested(o: Option<Option<Int>>) -> Str { match o { Some(Some(1 | 2)) => "small", Some(Some(n)) => n.to_str(), Some(None) => "sn", None => "n" } }
enum J { Null, N(Int), S(Str) }
fn jj(j: J) -> Str { match j { J::Null | J::N(0) => "zero", J::N(n) => n.to_str(), J::S("x") | J::S("y") => "xy", J::S(s) => s } }
fn main() -> Str {
    let xs = [Some("a" + ""), Some("b" + ""), Some("c" + ""), Some("d" + ""), None];
    let mut out = "";
    for x in xs { out = out + cls(x); }
    out = out + either(Ok("ok" + "")) + either(Err("err" + ""));
    out = out + nested(Some(Some(1))) + nested(Some(Some(7))) + nested(Some(None)) + nested(None);
    let js = [J::Null, J::N(0), J::N(3), J::S("x" + ""), J::S("y" + ""), J::S("zz" + "")];
    for j in js { out = out + jj(j); }
    let pair: Result<Option<Str>, Option<Str>> = Err(Some("eo" + ""));
    out = out + match pair { Ok(Some(s)) | Err(Some(s)) => s, Ok(None) | Err(None) => "none" };
    let pair2: Result<Option<Str>, Option<Str>> = Ok(None);
    out = out + match pair2 { Ok(Some(s)) | Err(Some(s)) => s, Ok(None) | Err(None) => "none" };
    let w = Some("w" + "");
    out = out + match w { v => v.unwrap_or("?") };
    out + if let Some("w") = w { "yes" } else { "no" }
}"#,
            "ABCBCdNokerrsmall7snnzerozero3xyxyzzeononewyes",
        ),
        // `fn` values, `Bytes`, `List` and `Map` as payloads, `Option<fn>` in a struct field.
        (
            r#"fn inc(n: Int) -> Int { n + 1 }
fn dbl(n: Int) -> Int { n * 2 }
fn pick(i: Int) -> Option<fn(Int) -> Int> { if i == 0 { Some(inc) } else if i == 1 { Some(dbl) } else if i == 2 { let k = i * 10; Some(|x| x + k) } else { None } }
struct H { f: Option<fn(Int) -> Int>, name: Option<Str> }
fn main() -> Str {
    let mut out = "";
    for i in 0..4 {
        let f = pick(i);
        out = out + match f { Some(g) => g(3).to_str(), None => "-" };
        out = out + (f.unwrap_or(dbl))(5).to_str();
        let h = H { f: f, name: f.map(|g| "named" + "") };
        out = out + h.name.unwrap_or("anon") + match h.f { Some(g) => g(1).to_str(), None => "" };
    }
    let fs = [pick(0), pick(2), pick(3)];
    let applied = fs.map(|o| o.map(|g| g(100)));
    for a in applied { out = out + a.unwrap_or(0).to_str(); }
    let bo: Option<Bytes> = Some("ab".to_bytes());
    let lo: Option<List<Str>> = Some(["l" + "", "m" + ""]);
    let mo: Option<Map<Str, Int>> = Some(Map::new());
    out = out + bo.map(|b| b.len()).unwrap_or(0).to_str() + lo.map(|l| l.join("+")).unwrap_or("") + mo.map(|m| m.len()).unwrap_or(-1).to_str();
    let mut mm: Map<Str, Int> = Map::new();
    mm.insert("a", 1);
    let mo2 = Some(mm);
    let got = mo2.and_then(|m| m.get("a"));
    out + got.unwrap_or(0).to_str() + match lo { Some(l) => l[1], None => "" }
}"#,
            "46named2610named22325named21-10anon10112002l+m01m",
        ),
        // 64-variant enums with one `Str` (and one `Int`) payload: copied, compared, matched.
        (
            r#"enum Big { V0, V1, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16, V17, V18, V19, V20, V21, V22, V23, V24, V25, V26, V27, V28, V29, V30, V31, V32, V33, V34, V35, V36, V37, V38, V39, V40, V41, V42, V43, V44, V45, V46, V47, V48, V49, V50, V51, V52, V53, V54, V55, V56, V57, V58, V59, V60, V61, V62, V63(Str) }
enum Mix { W0, W1, W2, W3, W4, W5, W6, W7, W8, W9, W10, W11, W12, W13, W14, W15, W16, W17, W18, W19, W20, W21, W22, W23, W24, W25, W26, W27, W28, W29, W30, W31, W32, W33, W34, W35, W36, W37, W38, W39, W40, W41, W42, W43, W44, W45, W46, W47, W48, W49, W50, W51, W52, W53, W54, W55, W56, W57, W58, W59, W60, W61, W62(Int), W63(Str) }
fn show(b: Big) -> Str { match b { Big::V0 => "v0", Big::V62 => "v62", Big::V63(s) => s, _ => "other" } }
fn showm(m: Mix) -> Str { match m { Mix::W0 => "w0", Mix::W61 => "w61", Mix::W62(n) => n.to_str(), Mix::W63(s) => s, _ => "other" } }
fn main() -> Str {
    let xs = [Big::V0, Big::V62, Big::V63("sixty" + "three"), Big::V5];
    let ms = [Mix::W0, Mix::W61, Mix::W62(77), Mix::W63("w" + "63")];
    let mut out = "";
    for x in xs { let c = x; out = out + show(x) + show(c); }
    for m in ms { let c = m; out = out + showm(m) + showm(c) + (m == c).to_str(); }
    let moved = ms[3];
    let again = moved;
    out = out + showm(moved) + showm(again) + (xs[2] == Big::V63("sixtythree")).to_str() + (xs[0] == Big::V0).to_str() + (ms[2] == Mix::W62(77)).to_str();
    out
}"#,
            "v0v0v62v62sixtythreesixtythreeotherotherw0w0truew61w61true7777truew63w63truew63w63truetruetrue",
        ),
        // closures capturing unboxed values, passed through `fn` parameters 2,000 times; `HashMap<Str, Option<Str>>`.
        (
            r#"enum C { Red, Green }
enum J { Null, N(Int), S(Str) }
fn pick(i: Int) -> Option<C> { if i % 3 == 0 { None } else if i % 3 == 1 { Some(C::Red) } else { Some(C::Green) } }
fn show(o: Option<C>) -> Str { match o { Some(C::Red) => "r", Some(C::Green) => "g", None => "n" } }
fn lvl3(f: fn(Option<Str>) -> Option<Str>, o: Option<Str>) -> Option<Str> { f(o) }
fn lvl2(f: fn(Option<Str>) -> Option<Str>, o: Option<Str>) -> Option<Str> { lvl3(f, o).map(|s| s + "2") }
fn lvl1(f: fn(Option<Str>) -> Option<Str>, o: Option<Str>) -> Option<Str> { lvl2(f, lvl2(f, o)) }
fn main() -> Str {
    let mut out = "";
    for i in 0..6 { out = out + show(pick(i)) + (pick(i) == pick(i + 3)).to_str(); }
    let base = Some("b" + "");
    let j = J::S("cap" + "");
    let jn = J::N(4);
    let f = |o: Option<Str>| match o { Some(s) => Some(s + base.unwrap_or("") + match j { J::S(t) => t, _ => "" }), None => base };
    let g = |o: Option<Str>| o.and_then(|s| if s.len() > 12 { None } else { Some(s + match jn { J::N(n) => n.to_str(), _ => "" }) });
    let mut acc: Option<Str> = Some("" + "");
    let mut n = 0;
    for i in 0..2000 {
        acc = lvl1(f, acc);
        acc = g(acc);
        if acc.is_none() { n += 1; acc = Some("" + ""); }
        let tmp = lvl1(g, Some("x" + ""));
        if i % 500 == 0 { out = out + tmp.unwrap_or("-"); }
    }
    let mut hm: HashMap<Str, Option<Str>> = HashMap::new();
    for i in 0..300 {
        let k = "k" + (i % 7).to_str();
        let prev = hm.get(k).unwrap_or(None);
        hm.insert(k, Some(prev.map(|p| if p.len() > 5 { "" + "" } else { p + "." }).unwrap_or("s" + "")));
        if i % 11 == 0 { hm.remove(k); }
    }
    let mut keys = hm.keys();
    keys.sort();
    for k in keys { out = out + k + hm.get(k).unwrap_or(None).unwrap_or("N"); }
    out + n.to_str() + acc.unwrap_or("-")
}"#,
            "ntruertruegtruentruertruegtruex4242x4242x4242x4242k0..k1s.....k2s..k4.k5s....k6s1000",
        ),
        // `pop` loops over `List<Option<Str>>` and `List<Str>` with `let else` and `if let`.
        (
            r#"fn main() -> Str {
    let mut xs: List<Option<Str>> = [];
    for i in 0..50 { xs.push(if i % 3 == 0 { None } else { Some("v" + i.to_str()) }); }
    let mut out = "";
    let mut n = 0;
    loop {
        let Some(top) = xs.pop() else { break; };
        let held = Some("h" + "");
        match top { Some(s) => { if s.len() > 2 { n += 1; continue; } out = out + s; } None => { if n > 10 { break; } } }
        let again = xs.pop();
        if let Some(Some(s)) = again { out = out + s.len().to_str(); }
    }
    let mut ys = ["a" + "", "b" + "", "c" + ""];
    while ys.pop().is_some() { out = out + "p"; }
    let mut zs = [Some("z" + "")];
    while let_pop(zs).is_some() { out = out + "q"; zs.pop(); }
    out + n.to_str() + xs.len().to_str()
}
fn let_pop(zs: List<Option<Str>>) -> Option<Option<Str>> { if zs.len() == 0 { None } else { Some(zs[zs.len() - 1]) } }"#,
            "3333333333pppq1118",
        ),
    ];
    for (src, want) in cases {
        assert_eq!(value(src), want);
    }
}

/// 100,000 `Str` keys with one hash, inserted and looked up both ways within a time bound
/// (under a second each in a debug build). With chains only (`TREEIFY` raised), compiled runs
/// out of its 20 G fuel and the interpreter does not finish in 100 s.
#[test]
fn hash_map_colliding_keys_stay_fast() {
    let src = collide::colliding_program(317);
    let t = std::time::Instant::now();
    assert_eq!(compiled(&src), Ok(collide::colliding_result(317).to_string()));
    assert!(t.elapsed().as_secs() < 30, "compiled: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    assert_eq!(interpreted(&src), Ok(collide::colliding_result(317).to_string()));
    assert!(t.elapsed().as_secs() < 30, "interpreted: {:?}", t.elapsed());
}

/// L67: struct keys, every `HashMap` method, both ways: a key built inline, from a local, from a
/// field and from a generic instance; `get`, `insert` over an existing key, `remove`, `keys`,
/// iteration, display, `==` against a copy changed in a callee, a struct key holding a `Str`
/// that is also a value and a `HashMap` nested as a value.
#[test]
fn hash_map_struct_keys() {
    let src = r#"struct K { route: Int, name: Str, ok: Bool }
        struct P<T> { a: T, b: Int }
        struct W { k: K }
        fn bump(m: HashMap<K, Int>, k: K) -> HashMap<K, Int> { let mut m = m; m.insert(k, 99); m }
        fn main() -> Str {
          let mut m: HashMap<K, Int> = HashMap::new();
          m.insert(K { route: 1, name: "a", ok: true }, 10);
          m.insert(K { route: 2, name: "bbbbbbbbbbbbbbbbbbbb", ok: false }, 20);
          m.insert(K { route: 1, name: "a", ok: true }, 11);
          m.insert(K { route: 1, name: "a", ok: false }, 12);
          let k = K { route: 2, name: "bbbbbbbbbbbbbbbbbbbb", ok: false };
          let w = W { k: K { route: -9223372036854775807 - 1, name: "", ok: true } };
          m.insert(w.k, 30);
          let g = m.get(k).unwrap_or(-1) + m.get(w.k).unwrap_or(-1) + m.get(K { route: 3, name: "a", ok: true }).unwrap_or(-100);
          m.remove(K { route: 9, name: "z", ok: true });
          let n = bump(m, k);
          let mut o = m;
          o.remove(k);
          let mut s = "";
          for x in m.keys() { s = s + x.name + x.route.to_str() + if x.ok { "t" } else { "f" } + ","; }
          let mut q: HashMap<P<Str>, HashMap<K, List<Str>>> = HashMap::new();
          let mut inner: HashMap<K, List<Str>> = HashMap::new();
          inner.insert(k, [k.name]);
          q.insert(P { a: "x", b: 1 }, inner);
          q.insert(P { a: "x", b: 2 }, HashMap::new());
          q.remove(P { a: "x", b: 2 });
          let e: HashMap<K, Int> = HashMap::new();
          let f: HashMap<K, Int> = HashMap::new();
          s + "|" + g.to_str() + "|" + m.len().to_str() + o.len().to_str() + n.len().to_str()
            + "|" + if m == n { "eq" } else { "ne" } + if m == m { "eq" } else { "ne" } + if e == f { "eq" } else { "ne" }
            + "|" + q.get(P { a: "x", b: 1 }).unwrap_or(HashMap::new()).get(k).unwrap_or([]).len().to_str() + q.len().to_str()
        }"#;
    assert_eq!(
        value(src),
        "a1t,bbbbbbbbbbbbbbbbbbbb2f,a1f,-9223372036854775808t,|-50|434|neeqeq|11"
    );
    // Display shows each key as its struct.
    let src = r#"struct K { r: Int, s: Str }
        fn main() -> HashMap<K, Bool> { let mut m: HashMap<K, Bool> = HashMap::new(); m.insert(K { r: 2, s: "x" }, true); m.insert(K { r: 1, s: "y" }, false); m }"#;
    assert_eq!(value(src), r#"{K { r: 2, s: "x" }: true, K { r: 1, s: "y" }: false}"#);
}

/// L67's property: random keys `K { a, s, b }` (a few `Int`s with the extremes, `Str`s whose
/// hashes all collide (`colliding_parts`) or not, both `Bool`s), so many keys share a bucket and
/// buckets become sorted, under random inserts, removes and lookups on a map and on a copy; the
/// result, the map and the copy, compiled = interpreted. Under `KIO_TEST_HEAP=1` a leaked or
/// twice-freed key fails the run.
#[test]
fn hash_map_struct_keys_property() {
    let lit = |p: &[u8]| {
        let s = std::str::from_utf8(p).unwrap();
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let parts = lang::hmap::colliding_parts(2, 4);
    let mut strs: Vec<String> = Vec::new();
    for x in &parts[0] {
        for y in &parts[1] {
            strs.push(lit(&[&x[..], &y[..]].concat()));
        }
    }
    strs.extend(["\"\"", "\"a\"", "\"ab\"", "\"a longer string than twelve\""].map(String::from));
    let ints = ["0", "1", "-1", "9223372036854775807", "-9223372036854775807 - 1"];
    let mut state: u64 = 0x6b69_6f4c_3637;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    // The most keys of `m` with one hash at once, which must pass `TREEIFY` (a sorted bucket).
    let mut most = 0;
    for _ in 0..6 {
        let mut ops = Vec::new();
        let mut present = std::collections::HashSet::new();
        for i in 0..300 {
            let (a, si, b) = (next(ints.len()), next(strs.len()), next(2) == 1);
            let k = format!("K {{ a: {}, s: ss[{si}], b: {b} }}", ints[a]);
            let op = next(10);
            match op {
                0..=4 => _ = present.insert((a, si, b)),
                6 | 7 => _ = present.remove(&(a, si, b)),
                _ => {}
            }
            let same = |&&(x, y, z): &&(usize, usize, bool)| x == a && z == b && y < 16;
            most = most.max(present.iter().filter(same).count());
            ops.push(match op {
                0..=4 => format!("m.insert({k}, {i});"),
                5 => format!("c.insert({k}, {i});"),
                6 | 7 => format!("m.remove({k});"),
                8 => format!("sum = (sum * 31 + m.get({k}).unwrap_or(-1)) % 1000000007;"),
                _ => format!("if c == m {{ sum += 1; }} c = m; c.remove({k});"),
            });
        }
        let src = format!(
            "struct K {{ a: Int, s: Str, b: Bool }}
             struct R {{ sum: Int, m: HashMap<K, Int>, c: HashMap<K, Int>, ks: List<K> }}
             fn main() -> R {{
               let ss = [{}];
               let mut m: HashMap<K, Int> = HashMap::new();
               let mut c: HashMap<K, Int> = HashMap::new();
               let mut sum = 0;
               {}
               R {{ sum: sum, m: m, c: c, ks: m.keys() }}
             }}",
            strs.join(", "),
            ops.join("\n")
        );
        value(&src);
    }
    assert!(most > lang::hmap::TREEIFY, "{most}");
}

/// P16: a container taken out of an enum payload or a struct field at its last use, changed
/// and put back, changes in place: 2,000 inserts cost at most 2.2 times 1,000 (each was a
/// whole copy: 180.6 M fuel for 1,000 and 724.5 M for 2,000 through a `Json::Obj`).
#[test]
fn a_container_taken_from_a_payload_or_field_changes_in_place() {
    // Each shape's `f` and its `main` loop over `COUNT` inserts, returning the container's size.
    let shapes = [
        // libs/FRICTION.md 117: a `let`-else whose else block returns the scrutinee.
        "fn f(j: Json, k: Str) -> Json {
            let Json::Obj(m) = j else { return j; };
            let mut m2 = m;
            m2.insert(k, Json::Null);
            Json::Obj(m2)
        }
        fn main() -> Int {
            let mut j = Json::obj();
            for i in 0..COUNT { j = f(j, i.to_str()); }
            j.as_map().unwrap_or(Map::new()).len()
        }",
        // A `match` on a parameter no other arm reads.
        "fn f(j: Json, k: Str) -> Json {
            match j { Json::Obj(m) => { let mut m2 = m; m2.insert(k, Json::Null); Json::Obj(m2) } _ => Json::Null }
        }
        fn main() -> Int {
            let mut j = Json::obj();
            for i in 0..COUNT { j = f(j, i.to_str()); }
            j.as_map().unwrap_or(Map::new()).len()
        }",
        // A nested pattern, and an enum held as an object (two slots).
        "enum E { A(Map<Str, Int>, Int), B }
        fn f(o: Option<E>, k: Str) -> Option<E> {
            match o { Some(E::A(m, n)) => { let mut m2 = m; m2.insert(k, n); Some(E::A(m2, n + 1)) } _ => o }
        }
        fn main() -> Int {
            let mut o = Some(E::A(Map::new(), 0));
            for i in 0..COUNT { o = f(o, i.to_str()); }
            match o { Some(E::A(m, _)) => m.len(), _ => 0 }
        }",
        // Another binding of the arm read only in place (it would otherwise be borrowed).
        "enum E { A(List<Str>, Str), B }
        fn f(e: E) -> E {
            match e { E::A(xs, s) => { let mut ys = xs; ys.push(s + \"!\"); E::A(ys, \"y\") } E::B => E::B }
        }
        fn main() -> Int {
            let mut e = E::A([], \"x\");
            for i in 0..COUNT { e = f(e); }
            match e { E::A(xs, _) => xs.len(), E::B => 0 }
        }",
        // A field of an unboxed struct, the other read after it.
        "struct S { m: Map<Str, Json>, n: Int }
        fn f(s: S, k: Str) -> S { let mut m2 = s.m; m2.insert(k, Json::Null); S { m: m2, n: s.n + 1 } }
        fn main() -> Int {
            let mut s = S { m: Map::new(), n: 0 };
            for i in 0..COUNT { s = f(s, i.to_str()); }
            s.m.len()
        }",
        // A field of a struct held as an object (five slots), and a `List` in a local's field.
        "struct W { m: Map<Str, Int>, a: Int, b: Int, c: Int, xs: List<Int> }
        fn f(w: W, k: Str) -> W { let mut m2 = w.m; m2.insert(k, 1); W { m: m2, a: w.a, b: w.b, c: w.c, xs: w.xs } }
        fn main() -> Int {
            let mut w = W { m: Map::new(), a: 0, b: 0, c: 0, xs: [] };
            for i in 0..COUNT {
                w = f(w, i.to_str());
                let mut xs = w.xs;
                xs.push(i);
                w = W { m: w.m, a: w.a, b: w.b, c: w.c, xs: xs };
            }
            w.m.len() + w.xs.len()
        }",
    ];
    let fuel = |src: &str| {
        let mut kio = Kio::new(limits()).unwrap();
        let out = kio.run(src, vec![]).unwrap().unwrap();
        (out.value, kio.used().unwrap().fuel)
    };
    for shape in shapes {
        let (one, two) = (shape.replace("COUNT", "1000"), shape.replace("COUNT", "2000"));
        assert_eq!(compiled(&one), interpreted(&one), "{one}");
        let ((v1, f1), (_, f2)) = (fuel(&one), fuel(&two));
        assert!(v1 == "1000" || v1 == "2000", "{v1}: {one}");
        assert!(f2 as f64 <= 2.2 * f1 as f64, "{f1} then {f2} fuel: {shape}");
    }
}

/// P16: a part taken from a value that is shared is copied before it changes, so the other
/// holder sees no change; a released scrutinee drops its other parts.
#[test]
fn a_shared_payload_or_field_is_copied_before_it_changes() {
    let cases = [
        (
            r#"fn main() -> Str {
    let j = Json::obj().with("a", Json::Null);
    let k = j;
    let Json::Obj(m) = j else { return ""; };
    let mut m2 = m;
    m2.insert("b", Json::Null);
    k.to_json() + Json::Obj(m2).to_json()
}"#,
            r#"{"a":null}{"a":null,"b":null}"#,
        ),
        (
            r#"struct S { m: Map<Str, Int>, n: Int }
fn take(s: S) -> Map<Str, Int> { let mut m = s.m; m.insert("b", s.n); m }
fn main() -> Str {
    let mut m: Map<Str, Int> = Map::new();
    m.insert("a", 1);
    let s = S { m: m, n: 2 };
    let t = take(s);
    s.m.len().to_str() + t.len().to_str()
}"#,
            "12",
        ),
        (
            r#"struct W { m: Map<Str, Int>, a: Str, b: Int, c: Int, d: Int }
fn take(w: W) -> Map<Str, Int> { let mut m = w.m; m.insert(w.a, w.b); m }
fn main() -> Str {
    let mut m: Map<Str, Int> = Map::new();
    m.insert("a", 1);
    let w = W { m: m, a: "z" + "", b: 2, c: 3, d: 4 };
    let w2 = w;
    let t = take(w);
    let u = take(W { m: t, a: "y", b: 5, c: 0, d: 0 });
    w2.m.len().to_str() + t.len().to_str() + u.len().to_str() + w2.a
}"#,
            "123z",
        ),
        (
            r#"enum E { A(List<Str>, Str), B(Int) }
fn g(e: E) -> Str {
    match e { E::A(xs, s) => { let mut ys = xs; ys.push(s); ys.len().to_str() + ys[0] } E::B(n) => n.to_str() }
}
fn main() -> Str {
    let e = E::A(["x" + ""], "y" + "");
    let keep = e;
    let a = g(e);
    let b = g(E::B(7));
    let c = match keep { E::A(xs, _) => xs.len(), E::B(_) => 0 };
    a + b + c.to_str()
}"#,
            "2x71",
        ),
        (
            r#"fn main() -> Str {
    let mut out = "";
    for v in [Json::Str("a" + ""), Json::Num(1), Json::Obj(Map::new())] {
        let w = v;
        out = out + match w { Json::Str(s) => s + "!", Json::Num(n) => n.to_str(), _ => "o" };
    }
    out
}"#,
            "a!1o",
        ),
    ];
    for (src, want) in cases {
        assert_eq!(value(src), want);
    }
}

/// P16's review, kept by P17: a field read twice in one expression (each read before the last
/// copies; the operands are evaluated in codegen's order), a `?` exit between two fields taken
/// from a boxed struct parameter, and getters whose argument the caller keeps or does not.
#[test]
fn fields_moved_out_keep_order_and_exits() {
    let cases = [
        (
            r#"struct W { f: fn(Int) -> Int, xs: List<Int>, a: Str, b: Int, c: Int }
struct S { f: fn(Int) -> Int, xs: List<Int>, a: Str }
fn pair(x: List<Int>, y: List<Int>) -> Int { x.len() + y.len() }
fn main() -> Str {
  let k = 3;
  let w = W { f: |x| x + k, xs: [1, 2], a: "a" + "", b: 0, c: 0 };
  let s = S { f: |x| x * k, xs: [1, 2, 3], a: "s" + "" };
  let r1 = (w.f)((w.f)(1));
  let r2 = w.xs[w.xs.len() - 1];
  let r3 = w.a + w.a;
  let r4 = pair(w.xs, w.xs);
  let w2 = W { a: w.a, ..w };
  let q1 = (s.f)((s.f)(1));
  let q2 = s.xs[s.xs.len() - 1];
  let q3 = s.a + s.a;
  let q4 = pair(s.xs, s.xs);
  let s2 = S { a: s.a, f: s.f, xs: s.xs };
  r1.to_str() + r2.to_str() + r3 + r4.to_str() + w2.a + q1.to_str() + q2.to_str() + q3 + q4.to_str() + s2.a + (s2.f)(2).to_str()
}"#,
            "72aa4a93ss6s6",
        ),
        (
            r#"struct W { m: Map<Str, Int>, a: Str, b: Int, c: Int, d: List<Str> }
fn f(w: W, fail: Bool) -> Option<Int> {
  let mut m = w.m;
  m.insert("k", 1);
  let n = if fail { None } else { Some(1) }?;
  let d = w.d;
  Some(m.len() + d.len() + n + w.b)
}
fn g(w: W, fail: Bool) -> Option<Int> {
  let mut m = w.m;
  m.insert("k", 1);
  let n = if fail { None } else { Some(1) }?;
  Some(m.len() + n + w.d.len() + w.a.len())
}
fn main() -> Str {
  let w = W { m: Map::new(), a: "aa" + "", b: 3, c: 4, d: ["p" + "q"] };
  let r1 = f(w, false);
  let r2 = f(w, true);
  let r3 = g(w, true);
  let r4 = g(w, false);
  let w2 = w;
  let r5 = f(w2, false);
  r1.unwrap_or(-1).to_str() + r2.unwrap_or(-1).to_str() + r3.unwrap_or(-1).to_str() + r4.unwrap_or(-1).to_str() + r5.unwrap_or(-1).to_str() + w.m.len().to_str() + w.d.len().to_str()
}"#,
            "6-1-15601",
        ),
        (
            r#"struct P { name: Str, tags: List<Str>, n: Int }
struct W { name: Str, tags: List<Str>, n: Int, a: Int, b: Int }
fn name(p: P) -> Str { p.name }
fn wname(w: W) -> Str { w.name }
fn tags(p: P) -> List<Str> { p.tags }
fn both(w: W) -> Str { let t = w.tags; let n = w.name; n + t.len().to_str() }
fn main() -> Str {
  let p = P { name: "n" + "", tags: ["t" + ""], n: 1 };
  let w = W { name: "wn" + "", tags: ["t" + "", "u"], n: 1, a: 2, b: 3 };
  let mut acc = "";
  for i in 0..3 {
    acc += name(p);
    acc += wname(w);
    acc += tags(p).len().to_str();
    acc += both(w);
  }
  let moved = name(P { name: "m" + "", tags: [], n: 0 });
  let p2 = p;
  acc += name(p2);
  acc += both(w);
  acc + moved + p.name + w.name + p.tags.len().to_str()
}"#,
            "nwn1wn2nwn1wn2nwn1wn2nwn2mnwn1",
        ),
    ];
    for (src, want) in cases {
        assert_eq!(value(src), want);
    }
}

/// L45: a `Json` object keeps its keys in insertion order on both paths: `parse_json` keeps the
/// text's order (a repeated key its first place, last value), `with` and `insert` of a new key
/// append, replacing keeps the place, `remove` loses it; `keys()`, `to_json` and display follow
/// it, nested too; `==` ignores order. Other maps keep key order.
#[test]
fn json_objects_keep_insertion_order() {
    let src = r##"fn main() -> Str {
    let j = r#"{"b": 1, "a": {"z": 2, "y": [1, {"q": 1, "p": 2}]}, "b": 3, "_": []}"#.parse_json().unwrap_or(Json::Null);
    let k = j.with("c", Json::Null).with("b", Json::Num(9)).with("0", Json::Bool(true));
    let mut m: Map<Str, Json> = Map::new();
    m.insert("zz", Json::Num(1));
    m.insert("aa", Json::Num(2));
    m.insert("mm", Json::Num(4));
    m.remove("zz");
    m.insert("zz", Json::Num(3));
    m.insert("aa", Json::Num(5));
    let keys = match k.as_map() { Some(km) => km.keys().join(","), None => "" };
    let back = k.to_json().parse_json().unwrap_or(Json::Null).to_json() == k.to_json();
    k.to_json() + " " + Json::Obj(m).to_json() + " " + keys + " " + back.to_str()
}"##;
    assert_eq!(
        value(src),
        r#"{"b":9,"a":{"z":2,"y":[1,{"q":1,"p":2}]},"_":[],"c":null,"0":true} {"aa":5,"mm":4,"zz":3} b,a,_,c,0 true"#
    );
    let eq = r#"fn main() -> Str {
    let x = "{\"x\": 1, \"y\": {\"a\": 1, \"b\": 2}}".parse_json().unwrap_or(Json::Null);
    let y = "{\"y\": {\"b\": 2, \"a\": 1}, \"x\": 1}".parse_json().unwrap_or(Json::Null);
    let z = Json::obj().with("y", Json::obj().with("b", Json::Num(2)).with("a", Json::Num(1))).with("x", Json::Num(1));
    let w = x.with("x", Json::Num(2));
    (x == y).to_str() + (y == z).to_str() + (x == w).to_str() + " " + x.to_json() + " " + y.to_json()
}"#;
    assert_eq!(
        value(eq),
        r#"truetruefalse {"x":1,"y":{"a":1,"b":2}} {"y":{"b":2,"a":1},"x":1}"#
    );
    // Display (`main`'s value) follows insertion order too.
    let shown = value(r#"fn main() -> Json { Json::obj().with("b", Json::Num(1)).with("a", Json::Null) }"#);
    assert!(shown.find("\"b\"").unwrap() < shown.find("\"a\"").unwrap(), "{shown}");
    // Only `Map<Str, Json>` changes: other maps keep key order.
    let other = r#"fn main() -> Str {
    let mut m: Map<Str, Int> = Map::new();
    m.insert("b", 1);
    m.insert("a", 2);
    m.keys().join(",")
}"#;
    assert_eq!(value(other), "a,b");
}

/// L62: hex, binary and `_` literals, interpreted = compiled, at Int's ends, in constants and in
/// `match` patterns.
#[test]
fn hex_and_binary_literals() {
    let src = r#"const MASK: Int = 0xFFFF_FFFF;
const MIN: Int = -0x8000_0000_0000_0000;
const NEG: Int = -0b101;
fn kind(b: Int) -> Str {
    match b {
        0x00 | 0x1b | 0x1F => "control",
        0x7F | -0x8000_0000_0000_0000 => "edge",
        0x30 | 0x35 | 0x39 => "digit",
        0b1000001 => "A",
        _ => "other",
    }
}
fn main() -> Str {
    let xs = [0x7FFF_FFFF_FFFF_FFFF, -0x8000_0000_0000_0000, 0b0, MIN, -9223372036854775808, MASK, NEG, 0xEDB88320, 1_000_000];
    let ks = [0x1b, 0x7f, MIN, 0x35, 65, 66].map(|b| kind(b));
    xs.map(|x| x.to_str()).join(",") + " " + ks.join(",") + " " + (1_000.5 + 0.0).to_str()
}
"#;
    assert_eq!(
        value(src),
        "9223372036854775807,-9223372036854775808,0,-9223372036854775808,-9223372036854775808,4294967295,-5,3988292384,1000000 control,edge,edge,digit,A,other 1000.5"
    );
    assert_eq!(
        error("fn main() -> Int { 0x7FFF_FFFF_FFFF_FFFF + 0b1 }"),
        "Int overflow"
    );
    assert_eq!(
        error("fn main() -> Int { -0x8000_0000_0000_0000 - 0x1 }"),
        "Int overflow"
    );
}
