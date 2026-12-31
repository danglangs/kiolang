# kio language reference

kio uses a subset of Rust syntax, so every kio program parses as Rust. Types and semantics are kio's own: there are no references or ownership, and values are copied. The Rust compiler is never involved. kio's checker and compiler read the source.

## One screen of kio

```
struct Row { name: Str, amount: Int }

fn parse_row(line: Str) -> Option<Row> {
  let parts = line.split(",");
  if parts.len() != 2 { return None; }
  Some(Row { name: parts[0], amount: parts[1].parse_int()? })
}

fn total(rows: List<Row>) -> Int {
  let mut sum = 0;
  for r in rows { sum = sum + r.amount; }
  sum
}

fn load(d: Dir, name: Str) -> Result<List<Row>, IoErr> {
  let text = d.read(name)?.to_str();
  let mut rows: List<Row> = [];
  for line in text.lines() {
    let Some(r) = parse_row(line) else { continue; };
    rows.push(r);
  }
  Ok(rows)
}

fn main(input: Dir, out: Dir) -> Result<(), IoErr> {
  let rows = load(input, "invoices.csv")?;
  out.create("total.txt", total(rows).to_str().to_bytes())
}
```

## The language

| Area | Contents |
|---|---|
| Scalars | `Int` (i64), `Float` (f64), `Bool`, `Str`, `Bytes`, `()` |
| Containers | `List<T>`, `Map<K, V>` (key `Int` or `Str`, in key order; `Map<Str, Json>`, a JSON object, in insertion order), `HashMap<K, V>` (the same keys, or a struct of `Int`, `Str` and `Bool` fields; in insertion order) |
| Errors | `Option<T>`, `Result<T, E>`, `?` |
| JSON | `Json`, built in: `enum Json { Null, Bool(Bool), Num(Int), Float(Float), Str(Str), Arr(List<Json>), Obj(Map<Str, Json>) }` |
| Hashing | `Bytes.sha256()`; `Sha256`, a built-in struct with no fields, for input that comes in pieces |
| User types | `struct`, and `enum` with payloads, generic or not (`struct Page<T>`); a type may contain itself only through `List`, `Map` or `HashMap`; struct update `P { x: 1, ..p }`; `priv` fields, built and changed only in their module |
| Constants | `const MAX: Int = 64;` at the top level: an `Int`, `Float`, `Bool` or `Str` literal |
| Control | `if`, `if let`, `let`-else, `while`, `loop`, `for x in list`, `for i in 0..n`, `for b in bytes` (each byte an `Int` 0..=255), `match`, `break`, `continue`, `return`; `#[invariant(e)]` before a `while` or `for i in a..b` ([Invariants](#invariants)) |
| Functions | free functions, recursion, generic functions `fn f<T>(..)`, function values of type `fn(T, ..) -> R`, closures; a `fn` parameter may take a capability (`op: fn(Http) -> R`, rule 1) |
| Capabilities | `Dir`, `Http`, `Kv`, `Incoming`, `Outgoing`, `WsMessage`, `WsSend`, `Rng`, `Clock`, `Log`, `Db`, `Hmac`, `Secret`, `Value`, generated from `caps.wit` |

A program cannot declare a type with one of these names (`` `Value` is a built-in type ``, hint `rename your type`); a library whose enum wants one calls it something else (`Val`):

<!-- reserved-names -->
```
Option Result Map HashMap Json Sha256
IoErr HttpErr WebErr KvErr WsErr LogErr DbErr HmacErr
SqlValue FileStat HttpResponse HttpRequest KvEntry
Dir Http Incoming Outgoing Kv WsMessage WsSend Rng Clock Log Db Hmac Secret Value
```

A type that contains itself does so through a container; a direct field or payload is refused:

```
enum Kind { One, Many(List<Kind>) }   // ok: the list may be empty
enum Kind { One, Many(Kind) }         // error: enum `Kind` contains itself
                                      // hint: use indexes into a `List` instead
```

Everything else is rejected with a message that names the kio alternative, for example `&str` (use `Str`), `Vec` (use `List`), `format!` (use `+` and `to_str()`), `if let .. && ..` (nest an `if`), `impl`, traits, bounds other than `Eq`, `Ord` and `Cap` (`T: Clone`), `use`, nested modules, tuples (`let (a, b) = ..`: a struct or one `let` per value; `for (k, v) in m`: loop over `m.keys()` and `get`), globals, `unsafe`, bitwise operators (`^`, `|`, `&`, `<<`, `>>`, `~`: arithmetic or `Bytes`).

## Semantics

- **Values are copied.** Assignment and argument passing never share state. Only `let mut` locals change: `x = v`, `x += v`, `x -= v`, `x.f = v`, `xs[i] = v` (a `List` or `Bytes`), `m.insert(k, v)`, `xs.push(v)`, `xs.extend(ys)`, `b.extend_back(d, n)`, `m.remove(k)`. A function changes its caller's data only by returning a new value. `for x in xs` (a `List` or `Bytes`) iterates over `xs` as it was when the loop started.
- **`loop { .. }`** repeats until `break`; `continue` and `return` work as in Rust. A `loop` with no `break` never finishes normally, so `fn f() -> Int { loop { return 1; } }` needs no tail. `break` takes no value: use a `let mut` and `break`.
- **Statements end in `;`**, as in Rust. A block's last expression has no `;` and is the block's value. `if`, `while`, `loop`, `for` and `match` used as statements need no `;`. `if` chains with `else if`.
- **Types are explicit where they cannot be read off the value.** `[]`, `Map::new()`, `HashMap::new()` and `None` need a declared or expected type: `let mut rows: List<Row> = [];`. Another branch of an `if` or `match` gives one: `let a = if c { None } else { Some(1) };` and `match k { 0 => None, _ => s.parse_int() }` need no annotation; so does a later element of a list: `[None, Some("a")]`.
- **Operators.** `+ - * / %` on `Int` or on `Float`, `+` on `Str`, `== !=` on two values of one type, structurally (structs, enums, `Option`, `Result`, `List`, `Map`, `HashMap` included, a `HashMap`'s regardless of order; capabilities have no equality), `< <= > >=` on `Int`, `Float` or `Str` (`Str` by its UTF-8 bytes, a prefix first, as Rust's `str` and `sort()`: `"B" < "a"`, not locale-aware), `&& || !` on `Bool`; unary `-` on `Int` or `Float`, before any expression (`-x`, `-(a + b)`, `0 - -x`), binding tighter than `*` and looser than a method call (`-s.len()` is `-(s.len())`; negating the smallest `Int` is an overflow error). On `Int`, `/` and `%` truncate toward zero, as in Rust; bitwise operations are methods (`a.bit_xor(b)`, `a.shl(n)`, below). `Int` and `Float` never mix: `1 + 2.0` is an error; convert with `.to_float()` or `.to_int()`.
- **Number literals.** An `Int` is decimal `42`, hex `0xEDB88320` (digits in either case) or binary `0b1010`. `_` may separate digits in any number literal (`4_294_967_295`, `0xFF_FF`, `1_000.5`), only between two digits: `0x_1`, `1_`, `1__0`, `1_.5` and `1e_3` are errors. An `Int` literal above `i64::MAX` is an error (`0x8000000000000000` "is past Int's largest, 0x7FFF_FFFF_FFFF_FFFF"), except the smallest `Int` written right after a unary `-`: `-9223372036854775808`, `-0x8000_0000_0000_0000`, also in a `const` or a pattern (not after an operand, as `a -9223372036854775808`, after another `-`, or before a method call: `(-0x8000_0000_0000_0000).abs()`). There is no octal `0o`, no uppercase `0X` or `0B`, and no hex `Float`.
- **`Float` is Rust's `f64`.** Literals `1.5`, `2.0`, `1e9`, `1.5e-3` (`1.` and `.5` are errors). Arithmetic gives IEEE results and never stops the run: `1.0 / 0.0` is `inf`, `0.0 / 0.0` is `NaN`. `==` is IEEE: `NaN != NaN` and `0.0 == -0.0`, also inside structs, enums and lists. A `Float` is not a map key and cannot be matched: compare with `<` or `==`.
- **Runtime errors stop the run:** `Int` overflow, `Int` division by zero, an out-of-bounds index, invalid UTF-8 in `to_str`, a shift count outside 0 to 63, a negative `pow` exponent, `iso_utc` outside years 0000 to 9999, `unwrap` or `expect` on `None` or `Err` (in a test), `Rng.bytes` with a count outside 0 to 65,536 or `Rng.int` with an empty range. Deep recursion stops the run with "stack overflow": `--stack` sets the limit, 2 MB by default (about 40,000 calls of a small function), at most 8 MB. Nothing wraps or panics silently.
- **`match` is exhaustive.** A pattern is `_`, a name (binds the value), an `Int`, `Str` or `Bool` literal, a variant whose parts are patterns, at any depth: `Err(IoErr::Exists)`, `Some(Some(x))`, `Shape::Line(1, _)`, or alternatives `P1 | P2` (`()` is not a pattern: `Ok(_)`, not `Ok(())`), anywhere a pattern goes (`"GET" | "HEAD"`, `Some(1 | 2)`, `Ok(x) | Err(x)`, a leading `|` allowed), tried left to right. Every alternative binds the same names with the same types. Arms are tried in order; a name binds at most once per pattern. Every value must match some arm (`Int` and `Str` need a `_` or name at that position) and every arm must match some value no earlier arm does, else "unreachable arm"; a top-level alternative that earlier arms and alternatives already cover is "unreachable alternative". A match too large to check is rejected: split it. An arm may be `return`, `break` or `continue` (`None => break,`); it has type `Never`. An arm may be an assignment (`Some(x) => n += x,`, `_ => p.x = 1,`), the block `{ n += x; }` of type `()`.
- **`if let PAT = e { .. } else { .. }`** runs the block with `PAT`'s names bound when `e` matches, else the else branch. Without `else` its type is `()`. It chains with `else if` and `else if let`. It need not be exhaustive.
- **`let PAT = e else { .. };`** binds `PAT`'s names for the rest of the block when `e` matches; otherwise it runs the else block, whose last statement must be `return`, `break` or `continue` (a nested `if` that returns on every branch does not count). `PAT` must be refutable ("this pattern always matches": write `let`), its names are not `mut` and not in scope in the else block, and `let PAT: T = e else` takes a type as `let` does. A pattern other than a name in `let` needs the `else`.
- **`Str` is UTF-8.** `len()` counts bytes, in constant time. Literal escapes: `\n \r \t \0 \" \\`, `\xHH` for an ASCII character (`00` to `7f`: `"\x1b[0m"`) and `\u{H..H}` for a Unicode scalar value (1 to 6 hex digits, not a surrogate: `"\u{e9}"`, `"\u{1F600}"`); `\x80` and above is an error, as a `Str` is UTF-8 (the byte is `b'\x80'` or `Bytes`). A raw string `r".."` or `r#".."#` (any number of `#`) takes no escapes and ends at the first `"` followed by as many `#` as it opened with: `r#"{"file": "a.csv"}"#`. Any string may span lines.
- **Byte literals.** `b'a'` is the `Int` of one ASCII character (97), for comparing and pushing bytes: `b[i] == b','`, `out.push(b'\n')`, `c - b'0'`, a `match` pattern or a `const`. Escapes `\n \r \t \0 \' \" \\` and `\xHH` (`b'\xff'` is 255); `b'\u{..}'` is an error, a code point not being one byte. A non-ASCII character (`b'é'`: two bytes; `"é".to_bytes()`), a control character written raw, an empty literal or two characters are errors. There is no char type: `'a'` is an error whose hint names `b'a'` and `"a"`.
- **Deterministic.** No ambient clock or randomness: time and random values come only through a `Clock` or `Rng` parameter, which the operator can fix (`--clock now=fixed:..`, `--rng r=seed:1`) to replay a run. A `Db`'s SQL reads neither (`random()`, `CURRENT_TIMESTAMP`, `date('now')` are refused): pass the values as parameters. `Map` iterates in key order, `HashMap` and a JSON object's `Map<Str, Json>` in insertion order.
- **Comments:** `//` only.
- **Reserved words.** All Rust keywords not used by kio are reserved and cannot be names.
- **Type names start uppercase.** `struct Point`, `enum Status`. A lowercase name before `::` is a module, as in `web::text`.
- **One name, one top-level item.** Within one module, every `fn`, `struct`, `enum` and `const` has its own name (Go's rule): `struct Usable` beside `fn Usable` is refused at the second, "`Usable` is already declared as a struct at app.kio:1", hint "rename one of them: a function and a type in one module cannot share a name" (L68). Items of different modules may share one (`a::Usable`, `b::Usable`), as may a `mod` and an item (`mod feed;` beside `fn feed`); type parameters and locals keep their own scopes.
- **Function values.** A function's name not followed by `(` is a value of type `fn(T, ..) -> R` (`fn(T)` returns `()`), usable wherever a type is: parameters, returns, locals, fields, payloads, `List` and `Option` elements. `f(x)` calls a local or parameter `f` of `fn` type; a local hides a function of the same name, as in Rust. `(e)(x)` calls any expression of `fn` type, as in `(r.handler)(req)`. Functions have no equality and are not `Map` keys; `main` is not a value. One prints as `<fn name>`.

  ```
  struct Route { path: Str, handler: fn(Request) -> Response }
  fn dispatch(routes: List<Route>, req: Request) -> Response {
    for r in routes { if r.path == req.path { return (r.handler)(req); } }
    not_found()
  }
  ```
- **Closures.** `|x: Int| x + n`, `|a, b| { .. }` and `|| e` are values of `fn` type. A parameter without a type takes it from the expected `fn` type (of a parameter, field, annotated `let`, list element or assigned place); with none, write it. The return type is the body's. Every outer local the body uses is copied into the closure when it is created: a later change to the local is not seen, and the closure cannot assign to it ("`n` is captured by copy and cannot be assigned"). `return` returns from the closure; `break` and `continue` cannot leave it. `||` after a value is logical or; where an expression starts it begins a closure with no parameters. A closure has no `-> T` and no `move`. One prints as `<closure>`.
- **At most 999 parameters** per function, and per closure counting the locals it captures (Wasm's limit is 1,000; a function value takes itself too). Past that: "pass a struct instead".

  ```
  fn adder(n: Int) -> fn(Int) -> Int { |x| x + n }
  let ops: List<fn(Int) -> Int> = [adder(1), |x| x * k];
  ```
- **Function values that take a capability.** A parameter may have type `fn(Http, Str) -> R` (any capability or capability struct among the parameters, no capability in the return): the callee hands the capability in at each call, `op(api, "GET")`, so a library can run the caller's code with the caller's authority. Only a parameter of a named function has such a type (not `main`, `init` or a test; not a local, field, return or type argument), and what is passed for it is exactly a function's name, a closure written as the argument (its capability parameters are its own, it still captures none), or the enclosing function's own such parameter passed on. Rule 1 has the refusals; the authority report resolves each use at the caller ([Authority report](#authority-report), `via`).

  ```
  fn attempt<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http, clock: Clock) -> Result<T, Str> { .. op(api) .. }
  fn fetch(api: Http, clock: Clock) -> Result<Bytes, Str> { attempt(|a| a.get("/x"), api, clock) }
  ```
- **Generic functions.** Type parameters are uppercase names after the function's name. In the body a `T` is opaque: it can be passed, returned, held in `List<T>`, `Option<T>`, `Result` or as a `Map` value, and matched by a name or `_`; it has no methods, operators or literals, and `==` only with a bound (below), so take a function for what the code needs (`add: fn(T, T) -> T`). At a call each type parameter comes from the arguments, where it first appears (a later one must agree: "`T` is Int here but Str at argument 2"), then from the expected type; arguments that need a type (`None`, `[]`, `Map::new()`, a closure) are checked after the others, so `or(None, 5)` works. Otherwise write it: `empty::<Int>()`. A generic function used as a value needs its types fixed by `::<..>` or an expected `fn` type. A type parameter is never a capability (rule 1), unless declared `Cap` (below). Each distinct list of type arguments makes one copy of the function, named `first<Int>` (a value prints `<fn first<Int>>`); recursion that keeps changing them (`f<T>` calling `f<List<T>>`) is refused: "this generic function instantiates without end".

  ```
  fn first<T>(xs: List<T>) -> Option<T> { if xs.is_empty() { None } else { Some(xs[0]) } }
  fn apply<T, U>(f: fn(T) -> U, x: T) -> U { f(x) }
  let a = first(["x"]);                       // T = Str
  let xs: List<Int> = empty();                // T from the expected type
  let n = apply(|x| x + 1, 41);               // T from 41, then U from the closure
  let f: fn(List<Int>) -> Option<Int> = first;
  ```
- **Generic structs and enums.** Type parameters as on functions; a use names every argument (`Page<Int>`, `web::Tree<Str>`). A literal or variant takes its type arguments from its values, then from the expected type, as a call does; `Tree::Leaf` alone needs one: "cannot infer `T` for `Tree::Leaf`". A literal, variant or generic call whose values leave a type parameter open is checked after the other arguments, as `None` is, so `set(Page { items: [], next: None }, true)` and `let b: Box<Box<Option<Int>>> = Box { v: Box { v: None } };` work. There is no `Box::<Int> { .. }`: write the type on the `let`. Fields, field writes and patterns have the instance's types. `==` works on an instance whose arguments allow it (`Page<Int>`, or `Page<T>` where `T: Eq`). A type argument is never a capability. A type may contain itself only through `List`, `Map` or `HashMap`, in every instance (`struct X { w: W<X> }` is refused when `W<T>` holds a `T`). Each instance is its own type, printed without its arguments, as Rust's `Debug` does: `Page { items: [1], next: None }`. A type whose fields keep growing its arguments (`struct S<T> { s: List<S<List<T>>> }`) is refused once used: "generic type `S` instantiates without end". At most 64 instances of one generic function or type, each type argument at most 256 types. `Option` and `Result` stay built in.

  ```
  struct Page<T> { items: List<T>, next: Option<Int> }
  enum Tree<T> { Leaf, Node(List<Tree<T>>, T) }
  let p = Page { items: [1, 2], next: None };     // Page<Int>
  let t: Tree<Str> = Tree::Leaf;
  fn first<T>(p: Page<T>) -> Option<T> { if p.items.is_empty() { None } else { Some(p.items[0]) } }
  ```
- **Bounds.** `T: Eq` and `T: Ord` (or `T: Eq + Ord`, the same as `Ord`) on a function's, struct's or enum's type parameter, and `C: Cap` on a function's only, alone (L57, rule 1); no other bound exists (`T: Clone`: "only `Eq`, `Ord` and `Cap` bounds exist", kio values are always copied and displayable). In the body, `T: Eq` allows `==`, `!=` and `List<T>.contains`, also on types built from `T` (`List<T>`, `Page<T>`); `T: Ord` adds `< <= > >=` and `List<T>.sort()`. Every type argument must satisfy its bound, at a call (inferred or `::<..>`), a function value, a literal or variant, and a type written anywhere: `Eq` holds for every type `==` accepts (none holding a function); `Ord` only for `Int` and `Str` (not `Float`, IEEE; not structs or enums): "`Point` is not `Ord`: `max` needs `T: Ord`". A bounded type parameter satisfies the same bound where it is passed on (`Ord` also satisfies `Eq`); an unbounded one gets "add the bound: `U: Ord`". `Cap` neither implies nor is implied by `Eq` or `Ord` ("a `Cap` type parameter takes no other bound"). `Map<T, V>` and `HashMap<T, V>` still need a key type written out: a bound does not make `T` a key.

  ```
  fn dedup<T: Eq>(xs: List<T>) -> List<T> {
    let mut out: List<T> = [];
    for x in xs { if !out.contains(x) { out.push(x); } }
    out
  }
  fn max<T: Ord>(xs: List<T>) -> Option<T> { .. }   // max([1.5]): `Float` is not `Ord`
  struct Set<T: Ord> { items: List<T> }              // fn f<U>(s: Set<U>): add the bound `U: Ord`
  ```
- **Struct update.** `P { x: 1, ..p }` is a new `P` with the fields written and every other field from `p`, as in Rust: the written fields run in order, then `p` once. The base is a `P` (of a generic struct, the same instance: its type arguments are inferred with the fields'), and comes last; it may be any expression, and every field may be written. `p` itself is unchanged (values are copied).
- **Constants.** `const MAX: Int = 64;` (or `pub const`) at the top level of a file: an `Int`, `Float`, `Bool` or `Str`, whose value is a literal of that type (`-1` and `-0.5` too), not an expression or another constant. A use is replaced by the literal when the program is checked, so there is no global state. `MAX` in its file, `web::MAX` from another (if `pub`). A function, type or other constant of the file cannot have its name; a local may shadow it. A constant cannot be assigned or be a pattern (`x => if x == MAX { .. }` instead). A constant of another type (`const R: List<Str> = ..`) is refused at its type, and its uses are not reported again.
- **Modules.** `mod web;` loads `web.kio`; its `pub` items are used as `web::f`, `web::T`, `web::MAX`. Any file may declare the modules it uses (L43); the program's modules are the closure from the root, one file per name program-wide, each loaded once; a file declaring a name twice is refused (``duplicate `mod web;` ``), as is declaring the root's own name or the module itself. A module may use any loaded module's `pub` items the same way (cycles are fine) but not the root's. A module's `pub` function whose signature names a private struct or enum of that module is a warning at the type, "`mk` is pub but returns private `Q`: callers cannot name its type", hint "mark it `pub struct Q`" (callers can use the value, not write its type). A `kio.deps` beside the root can load a module from another path, pinned by its sha256 ([guide.md](guide.md#dependencies)).
- **`priv` fields.** `pub struct Table { priv header: List<Str>, priv rows: List<Map<Str, Str>> }`: a field marked `priv` is read anywhere (`t.rows`), but outside the struct's module a literal of the struct (`csv::Table { .. }`, with or without `..base`) is refused, "cannot build `csv::Table` outside `csv`: its field `header` is `priv`", and so is a write to the field or inside it (`t.rows = ..`, `t.rows[0] = ..`, `t.rows.push(..)`), "cannot change `rows` outside `csv`: it is a `priv` field of `csv::Table`". Both hints name the module's constructors, the `pub fn`s returning a `Table`, `Option<Table>` or `Result<Table, E>`. Inside the module, `priv` changes nothing, so a library keeps an invariant by building the struct only in functions that check it. A `#[test]` outside the module cannot generate one ("a test cannot generate `csv::Table`"; take its parts and call the constructor). `priv` may mark any field of any struct, except a capability struct's ("capability struct field `d` cannot be `priv`"); kio has no struct patterns, so reading is the only use outside. It is a check only: the lowered program, the run and the authority report are the same without it.

## Built-ins

| Type | Methods |
|---|---|
| `Bool` | `to_str() -> Str` (`"true"` or `"false"`) |
| `Int` | `to_str() -> Str`, `to_float() -> Float`, `min(Int) -> Int`, `max(Int) -> Int`, `checked_add(Int)`, `checked_sub(Int)`, `checked_mul(Int)`, `checked_pow(Int)`, all `-> Option<Int>` (`None` on overflow; a negative exponent is a runtime error), `pow(Int) -> Int` and `abs() -> Int` (an overflow, or a negative exponent, is a runtime error, as `+`), `cmp(Int) -> Int` (-1, 0 or 1), `bit_and(Int)`, `bit_or(Int)`, `bit_xor(Int)`, `shl(Int)`, `shr(Int)`, all `-> Int` (kio has no bitwise operators; `shr` is arithmetic, `shl` drops the high bits, as Rust's on `i64`; a count outside 0 to 63 is a runtime error), `iso_utc() -> Str` (Unix milliseconds, as `Clock.now_ms()`, as `2026-01-01T00:00:00.000Z`; outside years 0000 to 9999 a runtime error), `to_be_bytes(Int) -> Bytes` (`x.to_be_bytes(n)`: the low `n` bytes big-endian, `n` 1 to 8; below 8 `x` must be 0 to 256^n - 1, at 8 any `Int` as two's complement; else a runtime error naming both; `Bytes.be_int` reads them back), `to_le_bytes(Int) -> Bytes` (the same, least significant byte first; `Bytes.le_int` reads them back), `within(Int, Int) -> Int` (`x.within(lo, hi)`: a value in `lo..hi` for every `x`, `lo + ((x - lo) mod (hi - lo))` with a Euclidean remainder, so an `x` already in `lo..hi` is returned unchanged, without overflow for any `x` and any `lo < hi`; `hi <= lo` is a runtime error naming both; for mapping a property's generated input, guide.md "Properties") |
| `Float` | `to_str() -> Str` (as Rust's `{}`: `1`, `0.30000000000000004`, `NaN`, `inf`, `-0`), `to_int() -> Option<Int>` (toward zero; `None` if NaN, infinite or out of range), `abs()`, `floor()`, `ceil()`, `round()` (half away from zero), `sqrt()`, `ln()` (`0.0` gives `-inf`, a negative `x` NaN), `exp()` (`inf` past about 709.78, `0` below about -745.13), all `-> Float` (`ln` and `exp` give the same bits on every platform and in compiled code: kio's own port of musl's, never the system's libm), `is_nan() -> Bool`, `is_finite() -> Bool`, `is_infinite() -> Bool`, `min(Float) -> Float`, `max(Float) -> Float` (as Rust's: a NaN is ignored unless both are; `-0.0` is below `0.0`) |
| `Str` | `len() -> Int`, `is_empty() -> Bool` (`len() == 0`, as on `Bytes`, `List`, `Map` and `HashMap`), `split(Str) -> List<Str>` (an empty separator is a runtime error), `lines() -> List<Str>`, `chars() -> List<Str>` (each Unicode scalar value as a one-character `Str`, as Rust's `chars`; a `for c in s.chars()` loop over ASCII text costs about 51 fuel a character (a non-ASCII character about 350: it allocates its `Str`), `for b in s.to_bytes()` about 29 and `contains` about 2-6 a byte searched (under 1 when the match comes early) plus about 120 a call, so scan bytes for an ASCII check), `trim() -> Str`, `contains(Str) -> Bool`, `starts_with(Str) -> Bool`, `ends_with(Str) -> Bool`, `strip_prefix(Str) -> Option<Str>`, `strip_suffix(Str) -> Option<Str>`, `find(Str) -> Option<Int>` and `rfind(Str) -> Option<Int>` (the first or last match's byte offset), `byte_at(Int) -> Int` (the byte at that offset, 0-255, as `s.to_bytes()[i]` without the copy; out of range a runtime error as `b[i]`), `into_alphabet(Str) -> Str` (`s.into_alphabet(chars)`: each character of `s` replaced by `chars`' character at (its code point mod `chars`' character count), so the length in characters is kept and every character is in `chars`; an empty `chars` is a runtime error; for mapping a property's generated input), `replace(Str, Str) -> Str`, `parse_int() -> Option<Int>`, `parse_float() -> Option<Float>` (as Rust's `f64::from_str`: `1e3`, `inf`, `NaN`), `parse_json() -> Result<Json, Str>` (below), `slice(Int, Int) -> Str` (byte offsets as Rust's `&s[a..b]`; out of range, `a > b`, negative or not on a character boundary is a runtime error), `to_bytes() -> Bytes`, `from_hex() -> Option<Bytes>` (`Bytes.to_hex`'s inverse: an even number of `0-9a-fA-F` digits, else `None`), `to_lowercase() -> Str`, `to_uppercase() -> Str` (Rust's Unicode mapping: `"straße"` to `"STRASSE"`), `is_alphanumeric() -> Bool` (every character a letter or digit in any script, as Rust's `char::is_alphanumeric`: `"µs"`, `"日本"` and `"٣"` are, `"a-b"`, `"·"` and `""` are not; for splitting words), `sha256() -> Bytes` (of its UTF-8 bytes), `ct_eq(Str) -> Bool` (as `Bytes.ct_eq`), `url_decode() -> Option<Str>` (`%XX` in either case to its byte, `+` kept; `None` for a `%` without two hex digits or bytes that are not UTF-8), `form_decode() -> Option<Str>` (a query string's or form body's: `+` is a space, then as `url_decode`, so `%2B` is `+`), `url_encode() -> Str` (every byte but `A-Z a-z 0-9 - . _ ~` as `%XX`, uppercase), `parse_iso_utc() -> Option<Int>` (`Int.iso_utc`'s inverse, read leniently: `YYYY-MM-DD` for midnight UTC, or `YYYY-MM-DDTHH:MM:SS` with no fraction or 1 to 9 fraction digits (cut to milliseconds), then `Z` or an offset `+HH:MM`/`-HH:MM`, converted to UTC: `2026-11-20T10:00:00+01:00` is `2026-11-20T09:00:00.000Z`; `None` for anything else: `2026-02-30`, a leap second, lowercase `z`, `+0100`, a space for `T`), `pad_start(Int, Str) -> Str` (`"7".pad_start(3, "0")` is `"007"`: the fill repeated in front until the result is that many bytes, the last repetition cut, as JavaScript's `padStart`; unchanged when already as long; a width outside 0 to 2147483624, an empty fill, or a cut inside a fill's character is a runtime error), `repeat(Int) -> Str` (`"ab".repeat(3)` is `"ababab"`; a negative count or a result over 2147483624 bytes is a runtime error), `cmp(Str) -> Int` (-1, 0 or 1, by UTF-8 bytes as `<`: for `sort_by` and orderings), `from_base64() -> Option<Bytes>`, `from_base64url() -> Option<Bytes>` (strict: `None` for a character outside the alphabet, whitespace, padding `from_base64` lacks or `from_base64url` has, or non-zero bits after the last byte) |
| `Bytes` | `b[i] -> Int` (0-255), `b[i] = v` on a `let mut` place, also `+=` and `-=` (`v` 0-255, else a runtime error naming it, as `push`; `i` out of range the error `b[i]` gives; the index is checked first), `any(fn(Int) -> Bool) -> Bool` and `all(fn(Int) -> Bool) -> Bool` (each byte as an `Int` 0-255, stopping at the first that decides, as `List`'s), `len() -> Int`, `is_empty() -> Bool`, `push(Int)` (0-255), `slice(Int, Int) -> Bytes` (as `Str.slice`, without the boundary rule), `to_str() -> Str` (bytes that are not UTF-8 stop the run), `try_to_str() -> Option<Str>` (`None` for bytes that are not UTF-8: a request body, a file), `extend(Bytes)`, `extend_back(Int, Int)` (`b.extend_back(dist, n)`: appends `n` bytes, each the byte `dist` before it, so with `n > dist` the copy repeats, as an LZ77 match means it; `dist` outside 1 to `len()` or a negative `n` is a runtime error naming both and the length; compiled, about 130 fuel a call and 2 a byte), `sha256() -> Bytes` (32 bytes), `crc32(Int) -> Int` (`b.crc32(crc)`: CRC-32/ISO-HDLC, zip's, gzip's and PNG's, as zlib's `crc32(crc, b)`, continuing from `crc`, 0 to start, so `b.crc32(a.crc32(0)) == (a + b).crc32(0)`; a `crc` outside 0 to 4294967295 is a runtime error), `to_hex() -> Str` (lowercase), `to_base64() -> Str` (RFC 4648, `+/`, padded with `=`), `to_base64url() -> Str` (`-_`, no padding), `ct_eq(Bytes) -> Bool` (`==` taking the same time wherever the bytes differ: different lengths are unequal at once, equal lengths compare every byte; for secrets such as tokens and MACs), `find(Bytes) -> Option<Int>` and `rfind(Bytes) -> Option<Int>` (the first or last match's offset; an empty needle is `Some(0)` or `Some(len)`), `split(Bytes) -> List<Bytes>` (as `Str.split`; an empty separator stops the run), `lines() -> List<Bytes>` (as `Str.lines`: split at `\n`, a `\r` before it dropped, no trailing empty element), `to_str_lossy() -> Str` (each maximal invalid sequence becomes U+FFFD; a log that is not all UTF-8), `find_from(Bytes, Int) -> Option<Int>` (`b.find_from(n, at)`: `find` from offset `at` on, the offset counted from the start; `at` outside 0 to `len()` is a runtime error; a scanner's next match without copying the rest), `find_any(Bytes, Int) -> Option<Int>` (`b.find_any(set, from)`: the first index at or after `from` whose byte is one of `set`'s, `None` if none; `from` outside 0 to `len()` is a runtime error; a scanner's next delimiter, about 26 fuel a byte scanned against 70 for a hand-written loop), `utf8_valid_up_to() -> Int` (the length of the longest prefix that is valid UTF-8, `len()` when all of it is, as Rust's `Utf8Error::valid_up_to`: where a decoder's error points), `be_int(Int, Int) -> Int` (`b.be_int(at, n)`: `n` bytes from `at` big-endian, unsigned for `n` 1 to 7, signed for 8; `n` outside 1 to 8 or `at + n` past the end a runtime error), `le_int(Int, Int) -> Int` (the same, least significant byte first: a little-endian field such as zip's), `reverse() -> Bytes` (a new value, the bytes in reverse order; unlike `List.reverse` it leaves `b` as it is, so `b.reverse();` alone is a check error) |
| `Option<T>` | `unwrap_or(T) -> T`, `is_some() -> Bool`, `is_none() -> Bool`, `ok_or(E) -> Result<T, E>`, `map(fn(T) -> U) -> Option<U>`, `and_then(fn(T) -> Option<U>) -> Option<U>`, `or(Option<T>) -> Option<T>` (the argument is evaluated either way), `or_else(fn() -> Option<T>) -> Option<T>` (called only on `None`), `unwrap_or_else(fn() -> T) -> T`, `unwrap() -> T`, `expect(Str) -> T` (tests only, below) |
| `Result<T, E>` | `unwrap_or(T) -> T`, `is_ok() -> Bool`, `is_err() -> Bool`, `ok() -> Option<T>`, `err() -> Option<E>`, `map(fn(T) -> U) -> Result<U, E>`, `map_err(fn(E) -> F) -> Result<T, F>`, `and_then(fn(T) -> Result<U, E>) -> Result<U, E>`, `or_else(fn(E) -> Result<T, F>) -> Result<T, F>` (called only on `Err`; in a closure, `Ok(x)` keeps the error type `E` and `Err(x)` the value type `T`), `unwrap_or_else(fn(E) -> T) -> T`, `unwrap() -> T`, `expect(Str) -> T`, `unwrap_err() -> E` (tests only: an `Err`, or for `unwrap_err` an `Ok`, stops with its value shown) |
| `List<T>` | `xs[i]`, `len() -> Int`, `is_empty() -> Bool`, `push(T)`, `extend(List<T>)` (appends in order; `+` on lists is an error naming it; compiled, 8 fuel an element, more for counted elements unless the argument is a temporary), `pop() -> Option<T>`, `contains(T) -> Bool`, `sort()` (`List<Int>` and `List<Str>`, bytes order, stable), `map(fn(T) -> U) -> List<U>`, `filter(fn(T) -> Bool) -> List<T>`, `any(fn(T) -> Bool) -> Bool`, `all(fn(T) -> Bool) -> Bool`, `sort_by(fn(T, T) -> Bool)` (`less(a, b)`: `a` goes first; stable), `sort_by_key(fn(T) -> K)` (`K` `Int` or `Str`; stable), `reverse()`, `slice(Int, Int) -> List<T>` (as `Str.slice`), `repeat(Int) -> List<T>` (a new list of the elements `n` times in order, as `Str.repeat`: a negative `n` or a result over 268,435,455 elements is a runtime error; compiled, 8 fuel an element, more for counted elements), `join(Str) -> Str` (`List<Str>` only) |
| `Map<K, V>` | `Map::new()`, `len() -> Int`, `is_empty() -> Bool`, `get(K) -> Option<V>`, `insert(K, V)`, `remove(K)`, `keys() -> List<K>` (in key order; for `Map<Str, Json>` in insertion order, below) |
| `HashMap<K, V>` | as `Map`, with `HashMap::new()`; `keys()` in insertion order |
| `Json` | `get(Str) -> Option<Json>` (an `Obj`'s field), `at(Int) -> Option<Json>` (an `Arr`'s element), `as_str() -> Option<Str>`, `as_int() -> Option<Int>`, `as_float() -> Option<Float>` (a `Float`, or a `Num` converted), `as_bool() -> Option<Bool>`, `as_list() -> Option<List<Json>>`, `as_map() -> Option<Map<Str, Json>>`, each `None` for another variant; `get_str(Str) -> Option<Str>`, `get_int`, `get_float`, `get_bool`, `get_list` (`j.get(k).and_then(\|x\| x.as_*())` in one call: `None` for a missing key, another variant or a `j` that is not an `Obj`); `Json::obj() -> Json` (an empty `Obj`), `with(Str, Json) -> Json` (a copy with the key set, replaced if present; on a `Json` that is not an `Obj` a runtime error naming its variant); `to_json() -> Str` |
| `SqlValue` | `as_int() -> Option<Int>`, `as_float() -> Option<Float>`, `as_str() -> Option<Str>` (a `Text`), `as_bytes() -> Option<Bytes>` (a `Blob`), each `None` for another variant (no conversion: `SqlValue::Int(3).as_float()` is `None`); `is_null() -> Bool` |
| `Sha256` | `Sha256::new() -> Sha256`, `update(Bytes) -> Sha256` (a new value, the state after the bytes; the receiver is unchanged, so `h.update(b);` alone is a check error: `h = h.update(b);`), `finish() -> Bytes` (32 bytes; the state is unchanged). `Sha256::new().update(a).update(b).finish()` is the `sha256()` of `a`'s bytes followed by `b`'s, for every split. A value like any other: copied (`let h2 = h;` then each goes on alone), compared, stored; no fields (`Sha256 { .. }` is an error), and a property cannot take one |
| `IoErr`, `HttpErr`, `WebErr`, `KvErr`, `DbErr` | `to_str() -> Str`: the texts below |

The methods taking `fn(..)` take any function value: a name (`json::as_str`), a closure or a local. A variant with a payload is not one: `r.map_err(E::V)` is refused ("`E::V` is a variant, not a function value"), hint `|e| E::V(e)`. A closure written as the argument gets its parameter type from the receiver and its return type from its body: `xs.filter(|x| x > 0).map(|x| x * 2)`. In one given to `and_then`, `?` returns the closure's `None` or `Err`, and `Ok(x)` takes the receiver's error type; `None` or `Err(e)` alone need a typed closure (`let f: fn(Str) -> Option<Int> = |s| ..`). The receiver is evaluated, then the function, then each call in list order; `any` and `all` stop at the first value that decides, as Rust's; `unwrap_or_else` calls only on `None` or `Err`. `sort_by_key` calls its function once per element, in order, then sorts by the keys. `sort_by` is a merge sort that takes the right run's element only when `less(right, left)`: a `less` that is no order (`<=`, or one that is random) still gives a permutation, the same on every run. A `List`'s `push`, `pop`, `sort`, `sort_by`, `sort_by_key`, `reverse` and `extend`, a `Bytes`' `push`, `extend` and `extend_back`, a map's `insert` and `remove`, and `=`, `+=` and `-=` on an element (`xs[i]`, `b[i]`) change a `let mut` place (`xs`, `s.items[i]`, `s.data[i]`).

**`unwrap`, `expect` and `unwrap_err` are for tests** (L29, L39, L41): only in test code: a `#[test]` function (a property and its closures too), `mod tests`, or a function only tests reach. A function `main` or `init` reaches (called, as a value or in a closure, as `kio check`'s report counts reach, below) is not test code, nor is one nothing reaches; so `fn num(s: Str) -> Int { s.parse_int().unwrap() }` beside the tests that call it checks until `main` calls it too. Only test code may call or name a function of `mod tests` (L40: "`tests::th` is in `mod tests`; only tests may use it"). Elsewhere they are a check error at the call, "`unwrap` is for tests; a stopped run is a 500", hinting `?`, `match`, `unwrap_or`, let-else, or `assert(false, msg)` to stop on purpose. In a test, `None` or `Err` stops it: its FAIL names the call and says "called `unwrap` on `None`", "called `unwrap` on an `Err` value: \"no\"", or `expect`'s message (then `: ` and the `Err` value); `unwrap_err` on `Ok(v)` says "called `unwrap_err` on an `Ok` value: " and `v`.

**`HashMap`.** The same keys, methods, copying and rules as `Map` (`m.insert` on a shared map copies it first), and a different type: no conversion either way. A key may also be a struct, or a generic struct's instance, with at least one field and each field `Int`, `Str` or `Bool` (L67): `HashMap<K, Int>` with `struct K { route: Int, ms: Int }`. Two such keys are the same key when `==` says so, field by field; any other key type is refused: "`K` cannot be a HashMap key". Iteration (`keys()`, display) is in insertion order: replacing a value keeps its key's place, a removed key loses it, and inserting it again puts it last. `==` ignores order: the same keys with equal values. The hash is fixed (an `Rng` grant never seeds it), so keys can be chosen to collide; a bucket of more than 8 is kept sorted, so even then each operation takes O(log n). Use `HashMap` for lookups by key (faster), `Map` when key order matters.

**JSON.** `Json` is a built-in enum, like `Option`: no user type may be named `Json`, and its variants are matched and built as any enum's (`Json::Num(1)`). `s.parse_json()` reads RFC 8259 JSON. A number without fraction or exponent that fits `Int` is `Num`, any other `Float`; a number too large for `Float` (`1e999`) is an error. Strings take every escape, `\uXXXX` and surrogate pairs (a lone surrogate is an error). A repeated key keeps its first place and its last value. Containers nest at most 128 deep. An error names the byte offset: `"expected ',' or '}' at byte 17"`. `j.to_json()` is compact, with object keys in insertion order; in strings it escapes `"`, `\`, `\n`, `\t` and other control bytes as `\u00XX`; a `Float` is written as `to_str` writes it, with `.0` added when that has no `.` or `e` (`2.0`, `1e300` as 301 digits and `.0`), and NaN and infinities as `null`. `s.parse_json()` of `j.to_json()` gives back `j` for every `j` without NaN or infinities.

```
let doc = "{\"name\": \"kio\", \"tags\": [\"a\", \"b\"]}".parse_json()?;
let name = doc.get_str("name").unwrap_or("?");
let tags = doc.get_list("tags").unwrap_or([]);
let out = Json::Arr([Json::Num(1), Json::Float(2.5), Json::Null]).to_json();   // [1,2.5,null]
let reply = Json::obj().with("id", Json::Num(7)).with("ok", Json::Bool(true)).to_json();   // {"id":7,"ok":true}
```

**A JSON object keeps insertion order** (L45), as JavaScript's and Python's do: every `Map<Str, Json>`, the type of `Json::Obj`'s payload, built by `parse_json`, `Json::obj()`, `with` or `Map::new()`, iterates (`keys()`, `to_json`, display) in the order its keys were first inserted. `parse_json` keeps the text's order; `with` or `insert` of a new key puts it last, of a key already present keeps its place; `remove` drops the place, so inserting the key again puts it last. `==` ignores the order: `{"a":1,"b":2}` equals `{"b":2,"a":1}`. Other maps, `Map<Str, Int>` or `Map<Str, Option<Json>>`, stay in key order. Lookups on a small object (up to 8 keys) compare the keys in order without hashing; a larger one is hashed, as a `HashMap`.

```
let j = "{\"b\": 1, \"a\": 2}".parse_json()?.with("c", Json::Null).with("b", Json::Num(3));
j.to_json()   // {"b":3,"a":2,"c":null}
```

**Error texts.** `to_str` on a capability error is short, lowercase and stable; a payload follows (`status 404`, `invalid: near "SELEC": syntax error`).

| Enum | Variant: text |
|---|---|
| `IoErr` | `NotFound`: not found, `Denied`: denied, `TooLarge`: too large, `InvalidPath`: invalid path, `Exists`: already exists |
| `HttpErr` | `Denied`: denied, `Timeout`: timed out, `TooLarge`: too large, `Status(n)`: status *n*, `Invalid`: invalid request, `Unreachable`: unreachable |
| `WebErr` | `AlreadySent`: already sent, `Invalid`: invalid response |
| `KvErr` | `TooLarge`: too large, `Full`: store full, `NotInt`: not an integer, `Overflow`: overflow |
| `DbErr` | `Invalid(m)`: invalid: *m*, `Denied`: denied, `Busy`: busy, `TooLarge`: too large, `Constraint(m)`: constraint: *m* |

## Tests

`#[test]` before a top-level `fn`, in the root or a module file, marks a test; kio's other attributes are the contract clauses `#[requires(..)]` and `#[ensures(..)]` ([Contracts](#contracts)) and the loop invariant `#[invariant(..)]` ([Invariants](#invariants)). A test takes no type parameters, returns `()` or `Result<(), E>` (an `Err` fails it), and its parameters are capabilities, which the runner grants (a capability struct's fields each by the field's name, so a test's parameter names and field names must be distinct: "test `t` names `db` twice: `env.db` and `db`"), or data, which it generates (a property, below). No code calls a test or names it as a value. `kio test` runs them, compiled, each with its own grants ([guide.md](guide.md#tests)); it needs no `main`; `kio run` does, and so does `kio check` unless the file is a library (a `pub fn`, no `main`: [guide.md](guide.md)).

`assert(cond: Bool, msg: Str)` and `assert_eq(a, b)` (two values of one type that `==` accepts) are built-in functions, usable anywhere; no function may take their names. Both arguments are evaluated, as in any call; then a false `cond` stops the run with `assertion failed: <msg>`, and unequal values with `assert_eq failed`, then `  left: <a>` and ` right: <b>` on lines of their own, as Rust's `assert_eq!` (each unquoted, as `kio run` prints a nested value: `"a"`, `[1, 2]`, `P { x: 1 }`; a message or value past 4,096 bytes is cut there and ends `...`), at the call. A local named `assert` hides the built-in, as it hides a function.

```
fn total(xs: List<Int>) -> Int { let mut t = 0; for x in xs { t += x; } t }

#[test]
fn total_adds() {
    assert_eq(total([1, 2, 3]), 6);
    assert(total([]) == 0, "empty list");
}
```

### Properties

A test whose parameters include data is a property: `kio test` generates them ([guide.md](guide.md#properties)). A parameter is a capability or any type without a function in it: `Int`, `Float`, `Bool`, `Str`, `Bytes`, `List`, `Map`, `HashMap`, `Option`, `Result`, structs and enums (`f: fn(Int) -> Int`: "a test cannot take `fn(Int) -> Int`", hint "build it inside the test"), with some value (not an enum without variants: "a test cannot take `Never`: it has no values"), and at most 4,096 values for all of a test's data parameters together at the largest size, counting each struct field, enum payload, container slot and byte (`List<Order>` with 10 fields is 353, a `Bytes` 33; more: "`t`'s data parameters have up to N values together; a property may have at most 4096", hint "build large values inside the test"). Generated `Int`s include 0, ±1, `i64::MIN` and `i64::MAX`; `Float`s 0.0, -0.0, NaN and ±inf; `Str`s printable ASCII, a few multi-byte characters and now and then `\n`, `\r`, `\t` or `\0` ([guide.md](guide.md#properties)); lengths grow with the case up to 32. `assume(cond: Bool)`, only in a test's own body ("`assume` is only for tests"), discards the case when `cond` is false. A failing case is shrunk (`Int` toward 0, lists by dropping elements, enums toward the first variant) and shown as literals.

```
#[test]
fn sort_keeps_length(xs: List<Int>, n: Int) {
    assume(n >= 0);
    let mut ys = xs;
    ys.push(n);
    ys.sort();
    assert_eq(ys.len(), xs.len() + 1);
}
```

### Contracts

A **contract** states on a function what its callers must establish and what it promises back, where a reviewer reads the signature; tests then check it on every call. `#[requires(e)]` and `#[ensures(e)]`, any number, directly before a top-level `fn` (root or module file):

```
#[requires(limits_ok(q) && attempts >= 1 && now <= MAX_MS)]
#[ensures(result.state == State::Dead || result.state == State::Retry)]
#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]
#[ensures(result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms)]
pub fn after_failure(q: Queue, attempts: Int, now: Int) -> Outcome { .. }
```

| Rule | |
|---|---|
| where | a pure function: not `main`, `init` or a test ("a test has no contract", hint "put the contract on the function the test calls"), with no capability parameter and no parameter of a `fn` type that takes one ("a contract goes on a pure function: `f` takes `d: Dir`", hint "factor the decision into a function without capabilities and put the contract there"). By rule 1 a clause then reaches no capability, so evaluating it has no effect and no authority |
| `e` | one `Bool` expression over the parameters, `result` (in `ensures` only: the return value, whole; in `requires`: "`result` is the return value, known only in `ensures`"), constants, literals, operators, built-in methods, closures (`xs.all(\|x\| x >= 0)`) and calls to the program's functions. A parameter's value in `ensures` is its value at entry: values are copied, so there is no `old(..)` |
| not in `e` | `assert`, `assert_eq`, `assume` ("`assert` is not allowed in a contract clause"), `unwrap`, `expect`, `unwrap_err`, `return`, `?` (both leave the function: match on the `Option` or `Result` instead), a call into `mod tests` (even from a function only tests reach), a test function |
| arithmetic | kio's: an `Int` overflow or an index out of range inside a clause stops the run as "contract clause stopped: ..", a third kind, never reported as a violation; a limit (fuel, memory, the deadline, the call depth) hit inside a clause is that limit's error |
| nesting | a call made while a clause is evaluated checks no contract, so `#[ensures(result <= bound(n))]` with `bound` contracted does not recurse |

A contracted function cannot name a parameter with one of the names reserved inside a clause (`result` is the return value; the others are kept for later forms and refused with a hint: "`invariant` is reserved in a contract clause", hint "an invariant is an attribute on a loop: `#[invariant(..)]` before `while` or `for`"); outside a clause, an invariant included, they are ordinary names:

<!-- clause-reserved-names -->
```
requires ensures result old invariant
```

**What runs when.** Each `requires` is checked before the body, each `ensures` after it returns normally (every exit: the tail, `return`, `?`), with `result` bound; a body that stops evaluates no `ensures`, so a stop is never confused with a broken promise. A false clause is a runtime error at the clause, naming the function, the clause as written and the value of each parameter path and `result` it names, as `assert_eq` prints values:

```
jobqueue.kio:179:1: contract violated: `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)` of after_failure
  result.state = State::Retry
  attempts = 3
  q.max_attempts = 3
```

A `requires` false at a call blames the caller: the error adds `called from <span>` of the call, on a line of its own after the clause; `--json` gives it as an error of kind `contract` with the clause and values ([guide.md](guide.md#tests)). At a call written directly in a property's own body (or a closure in it) a false `requires` discards the case instead, as `assume(false)` does: the contract is the property's filter and oracle, so a property that calls a contracted function needs no `assert` of its own. Deeper in the body under test it is a violation: the code made an invalid call.

A contract is **checked in tests, not enforced in production**: `kio test` and `kio review` evaluate every clause on every call; `kio run`, `--listen` and a `kio mcp` tool build the program with every clause erased, so they pay nothing and check nothing (`kio run --contracts` checks them for that run, recorded as `"contracts":"on"` in the audit start line and `used.contracts` in `--json`; H73). So an `ensures` is evidence of the `tested` kind, never a guarantee the host enforces; `kio check --prove` proves a function's clauses for every input (its loops through their invariants, below), reading a contracted callee through its contract and an uncontracted one through its body ([guide](guide.md#proving-contracts) lists the fragment), evidence of the `proved` kind, still not enforced. `kio check` says so after the function's line: `after_failure : none  (contract: 4 clauses, checked in tests)`. Compiled code checks a clause as the interpreter does (C30): the same message, values and span both ways, every corpus program agreeing. Under test the clauses cost fuel: a wrapper around the function (~40 fuel per call) and each clause its expression's cost (an `Int` comparison a few fuel; `==` on an enum 1 since C32; a call in a clause that call).

### Invariants

An **invariant** states what a loop keeps true, where a reviewer reads the loop; tests then check it at every pass. `#[invariant(e)]`, one or more, each on its own line directly before a `while` or a `for i in a..b`, in any function body (a test, `main`, `init`, a function taking a capability, a closure):

```
fn sum_below(n: Int) -> Int {
    let mut s = 0;
    #[invariant(s == i * (i - 1) / 2)]
    for i in 0..n { s += i; }
    s
}
```

| Rule | |
|---|---|
| `e` | one `Bool` expression over the scope at the loop: parameters, every local declared before it, outer loops' variables, the range loop's own variable, constants, literals, operators, built-in methods, closures and calls to the program's functions. A local named `result`, `old`, `requires`, `ensures` or `invariant` is that local |
| not in `e` | as a clause: `assert`, `assert_eq`, `assume`, `unwrap`, `expect`, `unwrap_err`, `return`, `?` ("`?` is not allowed in an invariant", the clause's hints), a call into `mod tests` outside test code; `break` and `continue` (they would leave a loop around it) |
| arithmetic, limits | as a clause: a runtime error inside one is "contract clause stopped: ..", never a violation; a limit is that limit's error |
| nesting | checked wherever a call's contract is: not while a clause is evaluated (a loop in a function a clause calls) |
| proof | in a contracted function's own body, `kio check --prove` proves each invariant holds on entry and is preserved by one iteration, and reads the loop through it; a loop without one is any values of what it assigns ([guide](guide.md#proving-contracts)). Termination is not proved |

| Refused | Message | Hint |
|---|---|---|
| a capability named (`out: Dir`, a capability struct, a `fn` value taking one) | "an invariant cannot use a capability: `out` is a `Dir`" | "an invariant is checked only in tests: read what it needs into a local before the loop" |
| `result`, no local of that name | "`result` is the return value, known only in `ensures`" | "an invariant is about the loop's state: name the locals" |
| `old(..)`, no local of that name | "there is no `old(..)`" | "copy the value into a local before the loop (`let n0 = n;`) and name that" |
| on `for x in xs` | "an invariant needs a `for` over a range" | "write `for i in 0..xs.len() { let x = xs[i]; .. }` and name `i` in the invariant" |
| on `loop` | "an invariant goes on a `while` or `for i in a..b` loop" | "a `loop` has no test to hold before: write `while cond { .. }`" |
| before another statement, or nothing | "an invariant goes on a loop" | "put it on the line before `while` or `for`" |
| before an item | "an invariant goes on a loop inside a function" | "a function's promise is `#[ensures(..)]`; an invariant goes before `while` or `for` in its body" |
| inside a clause or another invariant | "an invariant inside a contract clause is never checked" | "move the loop into a function the clause calls" |

**What runs when.** Each invariant is evaluated at every loop head, before the condition is tested: on entry, after each iteration that ends normally or by `continue`, and once more before the test that ends the loop. `break` and `return` leave without a check; a body that stops evaluates none. In `for i in a..b` (`a` and `b` evaluated once), `i` at a head is the value the next iteration would take: `a` on entry, `n + 1` after the iteration with `i = n`, so `b` at the final head, or `a` when the range is empty with `a > b`. A false invariant stops the run at it, naming the function (a closure's: the one it is written in), how many iterations of this entry of the loop completed (an inner loop counts from 1 each time it is entered) and each local path it names:

```
prog.kio:5:5: contract violated: `invariant i < n` of count, after iteration 3
  i = 3
  n = 3
```

(`, on entry` before the first iteration.) As a contract, an invariant is checked in tests, never enforced: `kio check` notes it after the function's line, `count : none  (1 invariant, checked in tests)`, or `(contract: 4 clauses, 2 invariants, checked in tests)`. Compiled code checks them wherever it checks contracts (C33): `kio test`, `kio review`'s runs and `kio run --contracts`; `kio run`, `--listen` and `kio mcp` erase them, with no cost left in the loop. `kio check --prove` does not read them yet: a contracted function whose body loops stays `unknown`.

## Capabilities

The checker's capability table is generated from [caps.wit](../caps.wit). Today:

| Type | Methods |
|---|---|
| `Dir` | `read(Str) -> Result<Bytes, IoErr>`, `create(Str, Bytes) -> Result<(), IoErr>` (new file only, atomically: absent or whole), `list(Str) -> Result<List<Str>, IoErr>` (`""` is the root; sorted names, a directory's ending in `/`), `write(Str, Bytes) -> Result<(), IoErr>` (create or replace atomically), `append(Str, Bytes) -> Result<(), IoErr>` (create or append, one write per call, so concurrent appends never interleave), `remove(Str) -> Result<(), IoErr>` (one regular file), `exists(Str) -> Result<Bool, IoErr>`, `create_dir(Str) -> Result<(), IoErr>` (one new directory; the parent must exist; any existing name is `Exists`), `read_range(Str, Int, Int) -> Result<Bytes, IoErr>` (path, offset, len: at most `len` bytes of one regular file from byte `offset`, fewer at the end, none at or past it; `len` over 10 MB is `TooLarge`; a negative offset or len stops the run), `stat(Str) -> Result<FileStat, IoErr>` (a regular file's size and inode; a directory is `Denied`), `rename(Str, Str) -> Result<(), IoErr>` (from, to: one regular file, atomically; an existing `to` is `Exists`, never replaced) |
| `Http` | `get(Str) -> Result<Bytes, HttpErr>` (a non-2xx status is `Err(Status(n))`), `send(Str, Str, List<Str>, Bytes, Int) -> Result<HttpResponse, HttpErr>` (method, path, `"name: value"` headers, body, `timeout_ms`; every status is `Ok`), `send_all(List<HttpRequest>) -> List<Result<HttpResponse, HttpErr>>` (the requests issued at once; results in list order) |
| `Kv` | `get(Str) -> Result<Option<Bytes>, KvErr>`, `set(Str, Bytes) -> Result<(), KvErr>`, `delete(Str) -> Result<(), KvErr>` (a missing key is fine), `keys(Str) -> Result<List<Str>, KvErr>` (keys with that prefix, sorted by bytes), `swap(Str, Option<Bytes>, Option<Bytes>) -> Result<Bool, KvErr>`, `scan(Str, Option<Str>, Int) -> Result<List<KvEntry>, KvErr>` (prefix, the key to start after, at most how many: entries in key order), `add(Str, Int) -> Result<Int, KvErr>` (the new value) |
| `Incoming` | `method() -> Str`, `target() -> Str` (`/path?query` as sent), `header_names() -> List<Str>` (lowercase), `header_values() -> List<Str>`, `body() -> Bytes` (the whole body; over 10 MB a runtime error naming `body_range`), `body_len() -> Int`, `body_range(offset: Int, len: Int) -> Bytes` (`Dir.read_range`'s rules: fewer at the end, `[]` at or past it; `len` over 10 MB or a negative argument a runtime error; H74), `peer() -> Str` (the client's IP as the host accepted the socket, no port: `203.0.113.9`, `::1`, an IPv4-mapped address as IPv4; never a header, so behind a proxy the proxy's), and built in over the two lists `header(Str) -> Option<Str>` (the first value whose name equals the argument ignoring ASCII case; both calls audited); one per request under `--listen` |
| `Outgoing` | `send(Int, List<Str>, List<Str>, Bytes) -> Result<(), WebErr>` (status, header names, header values, body; once per request; the client gets it at once, and `main` may go on working after it); `begin(Int, List<Str>, List<Str>) -> Result<(), WebErr>` (`send`'s first three, the body to follow in pieces), `write(Bytes) -> Result<(), WebErr>` (one piece, spooled by the host; nothing reaches the client before `end`), `end() -> Result<(), WebErr>` (sends the response with its `content-length`; `main` returning after `begin` sends it too, and a trap, a limit or an `Err` from `main` sends nothing) |
| `WsMessage` | `kind() -> Str` (`"open"`, `"text"`, `"binary"` or `"close"`), `conn() -> Int` (the connection's id, unique per server run), `data() -> Bytes` (empty for open and close), `target() -> Str` and `header(Str) -> Option<Str>` (the upgrade request's `/path?query` as sent, and a header's first value, its name in any case; the same for every event of the connection) |
| `WsSend` | `text(Str) -> Result<(), WsErr>`, `binary(Bytes) -> Result<(), WsErr>`, `close(Int) -> Result<(), WsErr>`; written to the connection, in order, after `main` returns |
| `Rng` | `bytes(Int) -> Bytes` (0 to 65,536 of them), `int(Int, Int) -> Int` (uniform in `lo..hi`, `lo < hi`, no modulo bias); an argument outside those is a runtime error. `--rng name` is the OS's randomness; `--rng name=seed:N` a stream the same every run (under `--listen`, keyed by the request number too): predictable to anyone who knows the seed, so for tests and replay only, never a server facing clients |
| `Clock` | `now_ms() -> Int`: milliseconds since the Unix epoch; `sleep_ms(Int)`: waits that long (0 to 60,000, else a runtime error), never past the run's `--timeout`, which ends the run first. `--clock name` is the system clock; `--clock name=fixed:<ms>` or `fixed:2026-11-09T12:00:00Z` always that time, which `sleep_ms` moves forward without waiting |
| `Log` | `write(Str) -> Result<(), LogErr>`: one line to `--log name=path` (appended) or `--log name=-` (stderr), `\`, LF, CR and tab escaped as `\\`, `\n`, `\r`, `\t`, and other control characters, U+2028, U+2029 and the bidirectional controls as `\u{XX}`; under `--listen` prefixed `req N: ` (the exact set and how to reverse it: [guide](guide.md#rng-clock-log)). `:json` (`--log name=path:json`) writes each line as one JSON value instead. Not the audit log |
| `Db` | `query(Str, List<SqlValue>) -> Result<List<List<SqlValue>>, DbErr>` (one statement with its `?` parameters that SQLite reports read-only: the rows, columns in `SELECT` order; a statement that writes is `Err(Denied)`, and a string literal that plainly writes, such as `"INSERT .."`, is a check error), `exec(Str, List<SqlValue>) -> Result<Int, DbErr>` (a statement that returns no rows: the rows it changed), `exec_rows(Str, List<SqlValue>) -> Result<List<List<SqlValue>>, DbErr>` (one statement that may write, and its rows: `INSERT .. RETURNING`), `transaction(List<Str>, List<List<SqlValue>>) -> Result<Int, DbErr>` (each statement with its own parameter list, all or nothing: the rows changed in all), `transaction_rows(List<Str>, List<List<SqlValue>>) -> Result<List<List<SqlValue>>, DbErr>` (`transaction`, returning the last statement's rows; an earlier statement with result columns is `Err(Invalid)`). One SQLite database, `--db name=path` (a file, created if missing, WAL mode), `--db name=path:ro` (read-only: a program that can call `exec`, `exec_rows`, `transaction` or `transaction_rows` on it is refused at startup) or `--db name=:memory:`; under `--listen` one connection shared by every request, a statement at a time |
| `Hmac` | `sign(Bytes) -> Result<Bytes, HmacErr>` (the 32-byte HMAC-SHA256), `verify(Bytes, Bytes) -> Bool` (message, MAC: constant time; a MAC of another length is `false`). The key is the host's (`--hmac name=env:VAR` or `file:PATH`); the program never holds it. `:verify` at the end of the grant makes `sign` `Err(Denied)` |
| `Secret` | `matches(Str) -> Bool` (whether the presented string is the value, compared in the host in constant time; another length is `false` at once). The value is the host's (`--secret name=env:VAR` or `file:PATH`); the program can compare it and nothing else |
| `Value` | `get() -> Str`: the text the operator gave (`--value name=TEXT`: UTF-8, at most 4 KB, no control characters, may be empty; a `kio mcp --tools` call's arguments: compact JSON up to 1 MiB). Not a secret: the audit header, `kio check --grants` and `kio review` show it |

`IoErr` is `NotFound`, `Denied`, `TooLarge`, `InvalidPath` or `Exists` (`create`, `create_dir` or `rename`'s `to` on an existing name). `HttpErr` is `Denied` (the path, method or redirect is outside the grant), `Unreachable` (the connection failed: refused, reset before a response, a name that does not resolve, TLS), `Timeout`, `TooLarge` (a request body over 8 MB or a response over 10 MB), `Status(Int)` (`get` on a non-2xx) or `Invalid` (a method that is not `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS` in capitals; a header without `: `, with a control character, or naming `host`, `content-length`, `transfer-encoding`, `connection`, `upgrade`, `te`, `trailer`, `keep-alive` or `proxy-*`; more than 64 headers or one over 8 KB; a `send_all` of more than 64 requests). `HttpResponse { status: Int, headers: List<Str>, body: Bytes }` (each header one `"name: value"` string, the name lowercased, in the order received; `r.header(name) -> Option<Str>` is the value of the first whose name (all before the first `:`) equals `name` ignoring ASCII case, trimmed of spaces and tabs) and `HttpRequest { method: Str, path: Str, headers: List<Str>, body: Bytes, timeout_ms: Int }` are built-in structs. `KvErr` is `TooLarge` (a key outside 1 to 1,024 bytes, a value over 1 MB, `keys` matching over 10,000, a `scan` limit outside 1 to 1,000, an `after` over 1,024 bytes or a page over 8 MB), `Full` (the store would pass `--kv-mb`), `NotInt` (`add` on a value that is not an `Int`'s text) or `Overflow` (`add` past 64 bits; the store is unchanged). `KvEntry { key: Str, value: Bytes }` is the built-in struct `scan` returns. `FileStat { size: Int, inode: Int }` is the built-in struct `Dir.stat` returns: `size` in bytes, `inode` the filesystem's number for the file (the same across appends and under every name of it, new after a rotation; only equality means anything). `WebErr` is `AlreadySent` (`send` or `begin` after `send`, `begin` or `end`; `write` or `end` after `end` or `send`) or `Invalid` (a status outside 200-599, a header with CR or LF, lists of unequal length; for `begin` a `content-length` or `transfer-encoding` header too, since the host sets the length; `write` or `end` before `begin`). `WsErr` is `Closed` (after this run's `close`, on the close event, or once the connection closed), `TooLarge` (past 1 MB sent in one run) or `Invalid` (a close code other than 1000-1003, 1007-1013 or 3000-4999). `LogErr` is `TooLarge` (a line over 64 KB once escaped, or one that would take the run past 1 MB of lines; nothing is written). `SqlValue` is `Null`, `Int(Int)`, `Float(Float)`, `Text(Str)` or `Blob(Bytes)`: a `?` parameter or a column (SQLite's own types; a `Float` NaN is stored as `Null`, as SQLite does). `HmacErr` is `Denied` (`sign` on a `:verify` grant). `DbErr` is `Invalid(Str)` (SQLite's message: bad SQL with the byte offset, two statements in one call, a parameter count that does not match, a statement under `exec` or `transaction`, or before the last of `transaction_rows`, that would return rows), `Denied` (a statement the host refuses: `ATTACH`, `DETACH`, `VACUUM`, every `PRAGMA` but the reads `table_info`, `table_xinfo`, `index_list`, `index_info`, `foreign_key_list`, `foreign_keys`, `data_version` and `page_size`, `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` outside `transaction`, `load_extension`, any write on a `:ro` database, or a statement under `query` that SQLite does not report read-only), `Busy` (another process held the database, or another request's statement held the connection, for over 2 seconds), `TooLarge` (a result over 10,000 rows or 8 MB, a text or blob over 8 MB, SQL over 1 MB, over 4,096 parameters, over 1,000 statements in a `transaction`, a statement needing more memory than SQLite may use, or a write past `--db-mb`) or `Constraint(Str)` (a `UNIQUE`, `PRIMARY KEY`, `NOT NULL`, `CHECK` or `FOREIGN KEY` constraint failed, or a trigger ran `RAISE(ABORT, msg)`: SQLite's message, such as `UNIQUE constraint failed: notes.title`, `CHECK constraint failed: c > 0` or `msg`; an insert repeating a primary key is the usual idempotency check).

`--http api=host` grants GET only (`get` and `send("GET", ..)`); `--http-methods api=POST,PUT` adds methods, and a method not granted is `Denied`. `--http api=a.example,b.example` grants a set of origins, and each request names one in its URL (`api.get("https://a.example/x")`); on one origin a path is enough. A redirect within the grant is followed for GET and HEAD (5 at most, each hop checked against the grant); any other redirect is the response the program sees, `location` among its headers. A request, hops included, takes at most 10 s. `send_all` issues its requests at once and answers in list order whatever finished first, so a program's value never depends on timing except through `Timeout`. `timeout_ms` (`send`'s last argument, an `HttpRequest`'s field) 0 means the 10 s, a smaller value cuts that one request off as `Err(Timeout)` (at its position in `send_all`); a negative one is `Err(Invalid)` from `send`. Each request counts toward `--calls` and `--io`; the audit log has a line per request with the header names, never a value.

```
let r = api.send("POST", "/notes", ["content-type: application/json", "authorization: Bearer " + token], body.to_json().to_bytes(), 0)?;
if r.status != 201 { return Err("status " + r.status.to_str()); }
let pages = api.send_all([HttpRequest { method: "GET", path: "/a", headers: [], body: "".to_bytes(), timeout_ms: 2000 },
                          HttpRequest { method: "GET", path: "/b", headers: [], body: "".to_bytes(), timeout_ms: 2000 }]);
```

SQL text is the program's, so a query built by concatenating input is an injection the program wrote on purpose: pass values as `?` parameters (`db.query("SELECT body FROM notes WHERE id = ?", [SqlValue::Int(id)])`), never as text. A `Str` in SQL is single-quoted; a double-quoted `"name"` is an identifier (SQLite's legacy fallback to a string is off). The schema is the program's to create (`CREATE TABLE IF NOT EXISTS ..`); foreign keys are enforced.

A WebSocket server is `fn main(msg: WsMessage, conn: WsSend, ..)` under `--listen`: each event of a connection runs `main` in a fresh sandbox, one at a time and in order; state between events goes in a `Kv`. A failed run closes the connection with 1011; the `close` event still runs. A browser page may connect only from the server's own host or an origin granted with `--ws-origin`.

`swap(k, old, new)` sets `k` to `new` (`None` deletes it) only if its value is `old` (`None`: absent), atomically, and returns whether it did. Concurrent requests use it to claim ids or replace records without losing updates: read, compute, `swap`, retry on `false`. To count, `add(k, n)` adds `n` to the integer at `k` (absent: 0) atomically and returns the sum, stored as the text `Int.to_str()` writes, so `get` and JSON read it; a value in any other form (`"01"`, `"+1"`, `" 1"`) is `NotInt`. `scan(prefix, after, limit)` returns the entries whose key starts with `prefix` and is greater than `after` (by bytes), in key order, at most `limit` of them; the next page passes the last key as `after`, and a page shorter than `limit` is the last.

## Rules the checker enforces

1. **Capabilities are parameters only.** A capability is a capability type (`Dir`, `Db`, ..) or a **capability struct**: a `struct` with at least one field, every field a capability type. A capability can be received as a parameter, have a method called on it, or be passed whole as an argument; a capability struct can also have a field read, `env.db`, which is a capability wherever a capability name may stand. A capability struct is built only by a literal that is a whole argument, each value a capability parameter of the caller or a field of one: `handle(Env { db: db, now: now }, r)`, `save(Writer { db: env.db, audit: env.audit }, r)`. `main` takes capability types only (its parameters are the grants), but for `init`'s value (rule 3); a `#[test]` may take a capability struct, and each field is then a grant of the field's name and type. These are rejected, for both kinds:

   ```
   let d = input;                     // bound to a local ("capability `input` bound to local `d`"; `let d = env.db;` the same)
   struct Job { dir: Dir, n: Int }    // a struct mixes capabilities and data; `struct Job { dirs: List<Dir> }` nests one
   fn pick(a: Dir, b: Dir) -> Dir     // returned
   let dirs = [input, out];           // put in a list
   fn f(x: Option<Dir>)               // nested in a type
   let e = Env { db: db, now: now };  // a capability struct built outside an argument
   struct Env<T> { db: Db }           // a capability struct cannot be generic, or hold another capability struct
   ```

   A capability struct has no equality, no display, no methods and no pattern: it is never a value. Lowering flattens it to its fields, so the host, the runtime and the audit log see a program of plain capability parameters; the report names each field by its path (`handle : env.db exec query, env.admin matches`). Group what travels together; a specialized helper takes the leaves it uses, so its report line is its own authority ([guide.md](guide.md#capability-structs)).

   A `fn` type may name a capability or a capability struct among its parameters, `op: fn(Http, Str) -> R`, only as the whole type of a parameter of a named function (not `main`, `init` or a test), and its return holds no capability: `fn() -> Dir` is "function values cannot return capabilities"; `List<fn(Dir)>`, a field, a local, a return type or `fn(fn(Dir))` is "a `fn` type taking a capability may be only a parameter's type"; `Route<fn(Db) -> R>` is "`A` cannot be `fn(Db) -> R`: it takes a capability". A value of such a type is exactly a function's name, a closure literal written as the argument, or the enclosing function's own parameter of that type passed on; anything else (`let f = get_x;`, `[op]`, `Some(op)`, a field) is "a function taking a capability is a value only as an argument", and an argument that is none of the three (`if c { f } else { g }`) is refused, so every call `op(..)` resolves to known code at each caller. `op` can be called (`op(api, "GET")`, its capability arguments the caller's own, as for any call) and passed on, and nothing else: no `==`, no capture by a closure ("closure captures `op`, which takes a capability").

   A closure cannot capture a capability: "closure captures capability `out`". Written as the argument of a `fn(Dir, ..)` parameter, the closure already has a capability parameter: the hint says to use it, and to pass `out` where that parameter's capability is passed. Elsewhere, code that needs a capability is a named function that takes it as a parameter; the hint names that, and, for code calling one helper many times with the same capabilities, a capability struct passed to a named function (`call(Env { db: db, log: log }, ..)`).

   A type parameter is never a capability, however it would be fixed (`id(d)`, `id::<Dir>`, `Box<Dir>`, an expected type): "`T` cannot be `Dir`: capabilities are parameters only", unless declared `Cap`. A generic function takes a capability as a parameter of its own type (`fn keep<T>(d: Dir, x: T)`), so every copy of it has the same authority and the report lists it once.

   A function's type parameter declared `C: Cap` (L57) is a capability whose type the caller chooses, so a library can take a guard over whatever capabilities an app has: `fn dispatch_as<A, C: Cap>(routes: List<A>, r: Request, caps: C, authorize: fn(C, Request) -> Result<(), Response>)`. `C` is the whole type of a parameter, or a parameter type of a capability-taking `fn` type; nowhere else ("`C` is a capability (`C: Cap`): it may be only a parameter's type"). A `C` value is opaque: it is passed whole, to a parameter of type `C` (or another generic's `D: Cap`) or into a call of a `fn(.., C, ..)` parameter, and nothing else: no method or field ("`caps` has type `C`, a capability `dispatch_as` does not know: no methods or fields"), and rule 1's refusals for a local, a capture, a collection or `==`. A caller fixes `C` to a capability or a capability struct: a parameter, a capability struct's field, a capability struct parameter, or a capability struct literal written as the argument (`dispatch_as(table, r, Csrf { key: env.csrf, clock: env.clock }, guard)`), inferred or written (`::<Int, Csrf>`); anything else is "`Int` is not `Cap`: `router::dispatch_as` needs `C: Cap`". Each distinct `C` is one copy of the function, as for any type argument. `Cap` is not on a struct or an enum (a struct of capabilities is a capability struct), and a function taking a `C` has no contract (it is not pure).

   So a function's authority is exactly its capability parameters, and the report is read off the signatures. A function value or closure carries none: one that takes a capability is handed it at each call, by a function whose own line says so (`attempt : api via op`). The report lists named functions only; a closure's body is part of the function it is written in, and a closure with a capability parameter is charged to the function that passes it.

2. **Capabilities cannot be constructed.** There is no literal, constructor or cast that produces a `Dir`. Only the host provides them, as arguments to `main`.

3. **`main` is the entry point, and `init` runs once before it.** `main`'s capability parameters, with `init`'s, are the program's whole authority. Their names are what the operator binds with `--dir name=path`, `--http`, `--kv`, `--db`, `--rng`, `--clock`, `--log`; under `--listen`, `Incoming`, `Outgoing`, `WsMessage` and `WsSend` are bound by type, whatever the names. It may return any type: `kio run` prints it (a `Str` as it is, `()` nothing, anything else in source form); a `Result`'s `Ok(v)` prints as `v` would, and an `Err` goes to stderr and exits 1. A test (`#[test]`) is not an entry point of the program; `kio test` runs it.

   <a id="init"></a>`fn init(..) -> Result<T, E>` in the root file (L36) takes grants only (not `Incoming`, `Outgoing`, `WsMessage` or `WsSend`: no request exists yet), is not generic and not a test. The host runs it once (under `--listen`, before the socket listens; under `kio run`, before `main`), and `main` takes its `Ok` value as its one parameter that is not a capability, of type `T` exactly; `main` may also leave it out. `T` is data: no capability, no `fn` value inside it. An `Err` stops the program before `main` runs. A grant both take has one type. Elsewhere `init` is a function like any other: a test calls it. A module's `init` is not an entry.

   ```
   fn init(conf: Dir) -> Result<Settings, Str> { .. }                  // once
   fn main(req: Incoming, res: Outgoing, s: Settings) -> Result<(), WebErr> { .. }
   ```

   Refused: `fn main(s: Settings)` with no `init` ("`main` takes `s: Settings`: add `fn init(..) -> Result<Settings, E>`"), two plain parameters, a plain parameter of another type than `T`, `init` returning anything but a `Result`, a `T` holding a capability or a function ("init's value is passed to every request: no capability inside it").

4. **`?` needs matching error types.** `d.read(x)?` inside a function returning `Result<_, IoErr>` is fine. Inside one returning `Option` or a different error type it is rejected. No implicit conversion.

## Authority report

One line per function: each capability parameter with the methods it may call, including through helpers and recursion. A capability passed to a helper is charged with the helper's calls. The report describes possible authority, not an execution trace. An `Http` call names its method when it is a literal or a constant (`api send PUT`, `api send_all POST`) and `*` when the checker cannot see it (`api send *`); a helper's `Str` parameter used as the method shows each caller's literal on that caller's line; [guide.md](guide.md#http) has the rules.

A leaf passed to a `fn` parameter is `via` that parameter, after the leaf's own methods: `attempt : api via op, clock now_ms sleep_ms` says `attempt` calls nothing on `api` itself and hands it to whatever it is given for `op` (`via first second` for two such parameters). Each caller's line resolves it to what the caller passed: the named function's methods on that parameter, a closure's own calls (`fetch : api get`), or `via op2` when the caller passes its own `fn` parameter on, resolved at its callers in turn. A verb through `op` follows the same rules (`op(api, "POST")` is `send POST` on the caller's line). `main`, `init` and a test take no such parameter, so their lines never say `via`: the host fences each call against a line that names every method. `--base`, `kio review` and `users` follow `via` to the named function.

A parameter `c: C` of a type parameter `C: Cap` (L57) is one leaf, so the generic's line is the same for every copy (`dispatch_as : caps via authorize`). At each call the copy's `C` makes the argument a leaf or a capability struct of leaves, and `via` resolves as above, field by field: with `C` = `Csrf { key: Hmac, clock: Clock }` and the guard `|g: Csrf, q| post_guard(g, q)`, the caller's line is `c.key verify, c.clock now_ms`.

`kio check` shows `init` (if any) and `main`, then each function they reach that uses a capability; then, under `reached only from tests:`, each one only a `#[test]` reaches (a helper in `mod tests`); then a count of the rest: reached functions that use no capability, and unreached ones (with how many of those use a capability). A function is reached when a reached body names it at all, as the checker resolves the name (`web::f` is never the root's `f`): called, passed or stored as a value, in a closure, in dead code, in any generic instance. Test functions themselves are left out. `kio check --all` prints every function's line, as below; `--base` compares only what `main` and `init` reach, and each grant's methods across both.

```
$ kio check app.kio
main : input read, out create
load : d read

2 more use no capability; --all lists every function
$ kio check app.kio --all
load      : d read
main      : input read, out create
parse_row : none
total     : none
```

## Errors you will see

```
error: `summarize` has no capability parameter but calls `Dir.read`
  pass a `Dir` in, or move the read to the caller

error: capability `input` bound to local `d`
  pass `input` directly instead

error: cannot return `Dir` from `pick`
  capabilities are parameters only

error: a function taking a capability is a value only as an argument
  pass `get_x` where a `fn(Http, ..)` parameter is, or call it

error: a `fn` type taking a capability may be only a parameter's type
  capabilities, and the functions that take them, are parameters only (rule 1)

error: cannot infer `T`
  write `empty::<Int>(..)`

error: closure captures capability `out`
  no function value can hold a capability: use `out` outside the closure, in a `for` loop or a direct call to a function that takes `out: Dir`; or pass the capabilities in a struct, `struct Env { out: Dir, .. }`, to a named function

error: closure captures capability `api`
  use the closure's own parameter `a` for it, and pass `api` where the capability `a` receives is passed

error: `?` on `Result<Bytes, IoErr>` in a function returning `Option<Int>`
  change the return type or `match` on the result

error: no method `delete` on `Dir`
  Dir has: read, create, list, write, remove, exists

error: kio has no references
  use `Str` instead of `&str`

warning: this `Result<(), IoErr>` is discarded, so an `Err` here goes unnoticed
  handle it with `?` or `match`, or write `let _ = ..;` to discard it on purpose
```

A warning never stops a program: it prints on stderr and the exit code is unchanged.

## Not in v0

- Attenuation: deriving a narrower cap, such as a sub-directory. First candidate for v1.
- Traits and `impl`.
- Tuples.
- `use` and nested modules.
- Globals (`static`); constants are literals only.
