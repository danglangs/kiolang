//! P10: `--fuel-profile`. A profiled run gives the same result and uses the same fuel as an
//! unprofiled one; compiled code and the interpreter profile the same calls; A6's hot spot,
//! `split` on a line's tail, is the top line.

use kio_host::{Interp, Kio, Limits};
use lang::profile::{Profile, Row};
use std::collections::BTreeMap;
use std::process::Command;

/// A6's shape: each line's tail split at spaces.
const SPLIT: &str = r#"
fn line(i: Int) -> Str {
    "2026-11-26T10:00:00Z host" + i.to_str() + " GET /api/items/" + i.to_str() + " 200 512 0.004 agent=curl/8.1 ref=-"
}

fn fields(l: Str) -> Int {
    let tail = l.slice(21, l.len());
    let parts = tail.split(" ");
    parts.len()
}

fn main() -> Int {
    let mut n = 0;
    for i in 0..2000 {
        n += fields(line(i));
    }
    n
}
"#;

/// Calls of every kind: direct, inlined (`twice`), recursive, through a `fn` value, closures
/// given to built-ins and to `sort_by`, `?`, built-ins, `for c in s.chars()`.
const MIXED: &str = r#"
struct P { name: Str, n: Int }

fn twice(x: Int) -> Int { x * 2 }

fn fib(n: Int) -> Int {
    if n < 2 { return n; }
    fib(n - 1) + fib(n - 2)
}

fn apply(f: fn(Int) -> Int, x: Int) -> Int { f(x) }

fn parse(s: Str) -> Result<Int, Str> {
    let n = s.trim().parse_int().ok_or("not a number")?;
    Ok(twice(n))
}

fn vowels(s: Str) -> Int {
    let mut n = 0;
    for c in s.chars() {
        if "aeiou".contains(c) { n += 1; }
    }
    n
}

fn klen(s: Str) -> Option<Int> {
    let j = s.parse_json().ok()?;
    Some(j.get("k")?.as_list()?.len())
}

fn main() -> Int {
    let mut total = fib(12) + apply(twice, 3) + apply(|x: Int| x + 1, 4);
    let xs = [5, 3, 9, 1, 7, 2];
    let ys = xs.map(|x: Int| twice(x)).filter(|x: Int| x > 4);
    total += ys.len();
    let mut ps = [P { name: "b", n: 2 }, P { name: "a", n: 1 }, P { name: "c", n: 3 }];
    ps.sort_by(|a: P, b: P| a.name < b.name);
    total += ps[0].n;
    for s in [" 12", "x", "40 "] {
        total += parse(s).unwrap_or(0);
    }
    total += klen("{\"k\": [1, 2, 3]}").unwrap_or(0);
    total + vowels("profiling is where fuel goes")
}
"#;

/// No built-ins: the interpreter's steps stand in for fuel, so the shares can be compared.
const PURE: &str = r#"
fn fib(n: Int) -> Int {
    if n < 2 { return n; }
    fib(n - 1) + fib(n - 2)
}

fn sum(n: Int) -> Int {
    let mut s = 0;
    let mut i = 0;
    while i < n {
        if i % 3 == 0 { s += i; } else { s -= 1; }
        i += 1;
    }
    s
}

fn main() -> Int {
    fib(20) + sum(60000)
}
"#;

fn limits() -> Limits {
    Limits {
        fuel: 20_000_000_000,
        ..Limits::default()
    }
}

/// `src` compiled: its value (or first error) and fuel, unprofiled, then profiled with the
/// profile.
fn compiled(src: &str, limits: Limits) -> ((String, u64), (String, u64), Profile) {
    let run = |profile: bool| {
        let mut k = Kio::new(limits).unwrap();
        if profile {
            k.fuel_profile();
        }
        let value = match k.run(src, vec![]) {
            Ok(Ok(o)) => o.value,
            Ok(Err(d)) => d[0].message.clone(),
            Err(e) => k.explain(&e).unwrap_or_else(|| format!("{e:#}")),
        };
        ((value, k.used().unwrap().fuel), k.take_profile())
    };
    let (plain, none) = run(false);
    assert!(none.is_none(), "no profile unless asked");
    let (profiled, p) = run(true);
    (plain, profiled, p.expect("a profile"))
}

fn interpreted(src: &str) -> (String, Profile) {
    let mut i = Interp::new(limits()).unwrap();
    i.fuel_profile();
    let value = i.run(src, vec![]).unwrap().unwrap().value;
    (value, i.take_profile().expect("a profile"))
}

fn calls(p: &Profile) -> BTreeMap<String, u64> {
    p.rows().into_iter().map(|(n, r)| (n.to_string(), r.calls)).collect()
}

fn row(p: &Profile, name: &str) -> Row {
    p.rows()
        .into_iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no row {name}"))
        .1
}

#[test]
fn a_profile_changes_no_result_and_no_fuel() {
    for src in [SPLIT, MIXED, PURE] {
        let (plain, profiled, _) = compiled(src, limits());
        assert_eq!(plain, profiled, "{src}");
    }
    // A run stopped by its fuel stops at the same point, with every call it was in closed.
    let few = Limits {
        fuel: 3_000_000,
        ..limits()
    };
    let (plain, profiled, p) = compiled(SPLIT, few);
    assert_eq!(plain, profiled);
    assert!(plain.0.starts_with("out of fuel"), "{plain:?}");
    let selves: u64 = p.rows().iter().map(|(_, r)| r.own).sum();
    assert_eq!(row(&p, "main").inclusive, selves);
    assert!(selves <= 3_000_000 && 3_000_000 - selves < 20_000, "{selves}");
    // A runtime error too.
    let err = "fn f(xs: List<Int>) -> Int { xs[9] }\nfn main() -> Int { f([1]) }";
    let (plain, profiled, p) = compiled(err, limits());
    assert_eq!(plain, profiled);
    assert_eq!(row(&p, "f").calls, 1);
}

#[test]
fn split_on_a_lines_tail_is_the_top_line() {
    let (_, (_, fuel), p) = compiled(SPLIT, limits());
    let rows = p.rows();
    assert_eq!(rows[0].0, "Str.split", "{}", p.table(fuel, "fuel", None));
    assert_eq!(rows[0].1.calls, 2000);
    // Self and inclusive add up: main's inclusive is every row's self, and the run's fuel
    // is that plus the entry's own work (granting, showing the value).
    let selves: u64 = rows.iter().map(|(_, r)| r.own).sum();
    assert_eq!(row(&p, "main").inclusive, selves);
    assert!(fuel - selves < 20_000, "{fuel} {selves}");
    let fields = row(&p, "fields");
    assert_eq!(
        fields.inclusive,
        fields.own + row(&p, "Str.split").inclusive + row(&p, "Str.slice").inclusive
    );
}

#[test]
fn the_interpreter_profiles_the_same_calls() {
    for src in [SPLIT, MIXED, PURE] {
        let (_, (value, _), c) = compiled(src, limits());
        let (v, i) = interpreted(src);
        assert_eq!(value, v);
        assert_eq!(calls(&c), calls(&i), "{src}");
    }
    let (_, _, c) = compiled(MIXED, limits());
    let calls = calls(&c);
    // Inlined, recursive, through a value, in built-ins, `sort_by`'s comparator.
    for (name, n) in [
        ("twice", 9),
        ("fib", 465),
        ("apply", 2),
        ("parse", 3),
        ("Str.parse_int", 3),
    ] {
        assert_eq!(calls.get(name), Some(&n), "{name}: {calls:?}");
    }
    assert!(!calls.contains_key("Str.chars"), "walked in place: {calls:?}");
}

/// The tolerance: on code without built-ins, each row's share of self cost in the interpreter
/// (steps) is within 10 percentage points of its share of fuel compiled. Built-ins run
/// natively in the interpreter and cost no steps, so with them only the calls agree.
#[test]
fn the_interpreter_shares_agree_on_kio_code() {
    let (_, (_, fuel), c) = compiled(PURE, limits());
    let (_, i) = interpreted(PURE);
    let steps = row(&i, "main").inclusive;
    for name in ["fib", "sum", "main"] {
        let share_c = row(&c, name).own as f64 * 100.0 / fuel as f64;
        let share_i = row(&i, name).own as f64 * 100.0 / steps as f64;
        assert!(
            (share_c - share_i).abs() <= 10.0,
            "{name}: compiled {share_c:.1}%, interpreted {share_i:.1}%"
        );
    }
}

#[test]
fn kio_run_writes_the_profile_and_prints_the_top_20() {
    let dir = tempfile_dir("run");
    let prog = dir.join("a6.kio");
    std::fs::write(&prog, SPLIT).unwrap();
    let out_file = dir.join("prof.txt");
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kio"))
            .arg("run")
            .arg(&prog)
            .args(args)
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (code, stdout, stderr) = run(&["--fuel-profile", out_file.to_str().unwrap()]);
    assert_eq!((code, stdout.as_str()), (0, "16000\n"), "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert!(
        lines[0].starts_with("fuel profile (") && lines[0].contains("fuel; 6 of 6"),
        "{stderr}"
    );
    assert!(lines[1].ends_with("calls  function"), "{stderr}");
    assert!(lines[2].ends_with("2,000  Str.split"), "{stderr}");
    let file = std::fs::read_to_string(&out_file).unwrap();
    assert!(
        file.lines()
            .next()
            .unwrap()
            .ends_with(" fuel; 6 of 6 functions and built-ins by self"),
        "{file}"
    );
    assert_eq!(file.lines().nth(2), lines.get(2).copied());
    // Refused: with --listen, on the program's own file, from kio check.
    let (code, _, stderr) = run(&["--fuel-profile", "p.txt", "--listen", "127.0.0.1:0"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("`--fuel-profile` profiles one run; `--listen` serves many"),
        "{stderr}"
    );
    let (code, _, stderr) = run(&["--fuel-profile", prog.to_str().unwrap()]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("is the same file as") && stderr.contains("hint: write the profile to its own file"),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(&prog).unwrap(), SPLIT);
}

#[test]
fn kio_test_profiles_every_run() {
    let dir = tempfile_dir("test");
    let prog = dir.join("a6.kio");
    let tests = "\n#[test]\nfn counts() {\n    assert_eq(fields(line(1)), 8);\n}\n\n#[test]\nfn many(n: Int) {\n    assume(n >= 0 && n < 50);\n    assert_eq(fields(line(n)), 8);\n}\n";
    std::fs::write(&prog, format!("{SPLIT}{tests}")).unwrap();
    let out_file = dir.join("prof.txt");
    let o = Command::new(env!("CARGO_BIN_EXE_kio"))
        .arg("test")
        .arg(&prog)
        .args(["--cases", "20", "--fuel-profile", out_file.to_str().unwrap()])
        .output()
        .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.ends_with("2 passed, 0 failed\n"), "{stdout}");
    assert!(stderr.starts_with("fuel profile of every run ("), "{stderr}");
    let file = std::fs::read_to_string(&out_file).unwrap();
    // Each example and compiled case is a run; `counts` once, `many` per case.
    assert!(file.lines().any(|l| l.ends_with(" 1  counts")), "{file}");
    assert!(file.lines().any(|l| l.ends_with(" 20  many")), "{file}");
    assert!(file.contains("  Str.split\n"), "{file}");
}

fn tempfile_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("kio-p10-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn kio(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_kio"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code().unwrap(), text(&o.stdout), text(&o.stderr))
}

/// F1: the profile is never a key file `kio run` reads (`--secret`, `--hmac`, `--http-header`).
#[test]
fn kio_run_never_writes_the_profile_over_a_key_file() {
    let dir = tempfile_dir("keys");
    std::fs::write(
        dir.join("p.kio"),
        "fn main(token: Secret) -> Bool { token.matches(\"x\") }",
    )
    .unwrap();
    std::fs::write(dir.join("key.txt"), "s3cret\n").unwrap();
    let args = [
        "run",
        "p.kio",
        "--secret",
        "token=file:key.txt",
        "--fuel-profile",
        "key.txt",
    ];
    let (code, stdout, stderr) = kio(&dir, &args);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stderr.contains("`key.txt` is the `--fuel-profile` file"), "{stderr}");
    assert_eq!(std::fs::read_to_string(dir.join("key.txt")).unwrap(), "s3cret\n");
}

/// F2: `kio test` holds the profile to `kio run`'s rules against its grants file.
#[test]
fn kio_test_holds_the_profile_to_the_grants_files_rules() {
    let dir = tempfile_dir("test-rules");
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("t.kio"), "#[test]\nfn t() {\n    assert_eq(1, 1);\n}\n").unwrap();
    std::fs::write(dir.join("key.txt"), "s3cret\n").unwrap();
    std::fs::write(dir.join("store.kv"), "").unwrap();
    std::fs::write(dir.join("other.txt"), "kept\n").unwrap();
    std::fs::hard_link(dir.join("other.txt"), dir.join("link.txt")).unwrap();
    std::fs::write(
        dir.join("t.grants"),
        "--dir d=data\n--kv k=store.kv\n--secret s=file:key.txt\n--log l=app.log\n",
    )
    .unwrap();
    for (file, why) in [
        ("data/prof.txt", "is inside `--dir d`"),
        ("store.kv", "is the same file as `--kv k`"),
        ("key.txt", "is the same file as --secret s key.txt"),
        ("app.log", "is the same file as `--log l`"),
        ("link.txt", "has another hard link"),
        ("t.grants", "is the same file as --grants t.grants"),
    ] {
        let (code, stdout, stderr) = kio(&dir, &["test", "t.kio", "--grants", "t.grants", "--fuel-profile", file]);
        assert_eq!(code, 2, "{file}: {stdout}{stderr}");
        assert!(stderr.contains(why), "{file}: {stderr}");
        assert!(stdout.is_empty(), "{file}: no test ran: {stdout}");
    }
    assert!(!dir.join("data/prof.txt").exists());
    assert_eq!(std::fs::read_to_string(dir.join("key.txt")).unwrap(), "s3cret\n");
    assert_eq!(std::fs::read(dir.join("store.kv")).unwrap(), b"");
    assert_eq!(std::fs::read_to_string(dir.join("other.txt")).unwrap(), "kept\n");
}

/// F3: a profile file that cannot be written stops the run before it starts.
#[test]
fn an_unwritable_profile_stops_before_the_run() {
    let dir = tempfile_dir("unwritable");
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::create_dir_all(dir.join("a_dir")).unwrap();
    std::fs::write(dir.join("target.txt"), "kept\n").unwrap();
    std::os::unix::fs::symlink(dir.join("target.txt"), dir.join("link")).unwrap();
    let src = "fn main(out: Dir) -> Result<(), IoErr> { out.append(\"ran\", \"x\".to_bytes()) }\n\n#[test]\nfn t() {\n    assert_eq(1, 1);\n}\n";
    std::fs::write(dir.join("p.kio"), src).unwrap();
    for file in ["missing/prof.txt", "a_dir", "link"] {
        let (code, stdout, stderr) = kio(&dir, &["run", "p.kio", "--dir", "out=out", "--fuel-profile", file]);
        assert_eq!(code, 2, "{file}: {stdout}{stderr}");
        assert!(stderr.contains(&format!("--fuel-profile {file}")), "{file}: {stderr}");
        assert!(!dir.join("out/ran").exists(), "{file}: the program ran");
        let (code, stdout, stderr) = kio(&dir, &["test", "p.kio", "--fuel-profile", file]);
        assert_eq!(code, 2, "{file}: {stdout}{stderr}");
        assert!(stdout.is_empty(), "{file}: no test ran: {stdout}");
    }
    assert_eq!(std::fs::read_to_string(dir.join("target.txt")).unwrap(), "kept\n");
    // A writable one is replaced after the run.
    std::fs::write(dir.join("prof.txt"), "x".repeat(10_000)).unwrap();
    let (code, _, stderr) = kio(
        &dir,
        &["run", "p.kio", "--dir", "out=out", "--fuel-profile", "prof.txt"],
    );
    assert_eq!(code, 0, "{stderr}");
    let file = std::fs::read_to_string(dir.join("prof.txt")).unwrap();
    assert!(file.contains("  main\n") && !file.contains('x'), "{file}");
}
