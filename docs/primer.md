# kio by example

kio is Rust syntax without references, traits, tuples or macros: values are copied, and everything a program touches (files, hosts, stores) is a parameter of `main`. Each snippet below is a whole program that passes `kio check`; copy the shape. The reference is [language.md](language.md);

## Rust habits that kio rejects

| Rust | kio |
|---|---|
| `&str`, `String`, `Vec<T>`, `HashMap` from std | `Str`, `List<T>`, `Map<K, V>` (key order) or `HashMap<K, V>` (insertion order) |
| `format!("{} {}", a, n)` | `a + " " + n.to_str()` |
| `s.chars().nth(i)`, `s[i..j]` | `s.chars()[i]` (a one-character `Str`), `s.slice(i, j)` (byte offsets) |
| `x as f64`, `x as i64` | `x.to_float()`, `f.to_int().unwrap_or(0)` |
| `.iter().map(..).collect()` | `xs.map(..)`, `xs.filter(..)` directly on the `List` |
| `for (k, v) in &m` | `for k in m.keys() { let v = m.get(k).unwrap_or(0); .. }` |
| tuples, `(a, b)` | a `struct` |
| `impl`, traits, `println!`, `use` | free functions; `main` returns the output |
| `let v = vec![]` | `let mut v: List<Int> = [];` (empty values need a type) |
| `.unwrap()`, `.expect(..)` | `?`, `unwrap_or(..)`, `let Some(x) = .. else { .. };` or `match` |
| `x.len() as i64`, `usize` | everything is `Int` |
| `break value` | a `let mut` set before `break` |
| a closure that captures a client, `move \|\| client.get(..)` | the closure takes it as a parameter, `\|a\| a.get(..)`, and the capability is passed beside it (below) |

## Lines and counts

```
struct Count { word: Str, n: Int }

fn main(input: Dir) -> Result<Str, IoErr> {
  let text = input.read("words.txt")?.to_str();
  let mut counts: Map<Str, Int> = Map::new();
  for line in text.lines() {
    let w = line.trim().to_lowercase();
    if w == "" { continue; }
    counts.insert(w, counts.get(w).unwrap_or(0) + 1);
  }
  let mut rows: List<Count> = [];
  for w in counts.keys() { rows.push(Count { word: w, n: counts.get(w).unwrap_or(0) }); }
  rows.sort_by(|a, b| a.n > b.n || (a.n == b.n && a.word < b.word));
  Ok(rows.map(|r| r.word + " " + r.n.to_str()).join("\n"))
}
```

## Parse rows, skip bad ones

```
struct Row { name: Str, cents: Int }

fn parse(line: Str) -> Option<Row> {
  let f = line.split(",");
  if f.len() != 2 { return None; }
  Some(Row { name: f[0].trim(), cents: f[1].trim().parse_int()? })
}

fn money(cents: Int) -> Str {
  let c = cents % 100;
  (cents / 100).to_str() + "." + (if c < 10 { "0" } else { "" }) + c.to_str()
}

fn main(input: Dir) -> Result<Str, IoErr> {
  let lines = input.read("rows.csv")?.to_str().lines();
  let mut total = 0;
  let mut bad = 0;
  for line in lines.slice(1, lines.len()) {          // skip the header
    let Some(r) = parse(line) else { bad += 1; continue; };
    total += r.cents;
  }
  Ok("total " + money(total) + "\nbad " + bad.to_str())
}
```

## Several error types: one enum and `map_err`

`?` needs the function's error type exactly; there is no `From`.

```
enum Failed { Io(IoErr), Json(Str), Kv(KvErr) }

fn main(input: Dir, state: Kv) -> Result<Str, Failed> {
  let text = input.read("orders.json").map_err(|e| Failed::Io(e))?.to_str();
  let doc = text.parse_json().map_err(|e| Failed::Json(e))?;
  let n = doc.as_list().unwrap_or([]).len();
  let seen = state.add("orders", n).map_err(|e| Failed::Kv(e))?;
  Ok(n.to_str() + " new, " + seen.to_str() + " total")
}
```

## JSON in and out

```
fn total(order: Json) -> Int {
  let mut t = 0;
  for item in order.get_list("items").unwrap_or([]) {
    let qty = item.get_int("qty").unwrap_or(0);
    let price = item.get_int("price").unwrap_or(0);
    t += qty * price;
  }
  t
}

fn main(input: Dir) -> Result<Str, IoErr> {
  let text = input.read("orders.json")?.to_str();
  let Ok(doc) = text.parse_json() else { return Ok("bad json"); };
  let mut out: List<Json> = [];
  for order in doc.as_list().unwrap_or([]) {
    out.push(Json::obj().with("id", order.get("id").unwrap_or(Json::Null)).with("total", Json::Num(total(order))));
  }
  Ok(Json::Arr(out).to_json())
}
```

## Files out

```
fn main(input: Dir, out: Dir) -> Result<Str, IoErr> {
  let mut n = 0;
  for name in input.list("")? {
    if !name.ends_with(".txt") { continue; }
    let body = input.read(name)?.to_str().to_uppercase();
    out.write(name, body.to_bytes())?;              // create or replace
    n += 1;
  }
  Ok(n.to_str() + " files")
}
```

## HTTP client: `get`, then `send` with a status check

```
enum Failed { Http(HttpErr), Json(Str), Status(Int) }

fn main(api: Http) -> Result<Str, Failed> {
  let body = api.get("/items?page=1").map_err(|e| Failed::Http(e))?.to_str();
  let items = body.parse_json().map_err(|e| Failed::Json(e))?.as_list().unwrap_or([]);
  let summary = Json::obj().with("count", Json::Num(items.len()));
  let r = api.send("POST", "/summary", ["content-type: application/json"],
                   summary.to_json().to_bytes(), 0).map_err(|e| Failed::Http(e))?;
  if r.status != 200 && r.status != 201 { return Err(Failed::Status(r.status)); }
  // A header by name, any case; "2026-11-20T10:00:00+01:00" or "..00.123456Z" read as UTC ms.
  let at = r.header("x-created-at").and_then(|t| t.parse_iso_utc()).unwrap_or(0);
  Ok("posted " + items.len().to_str() + " at " + at.to_str())
}
```

## Behaviour that uses a capability: a `fn(Http)` parameter

A closure never captures a capability; a function takes one as a parameter of type `fn(Http) -> R` and is handed the capability to pass in. The callee's report line says `api via op`; the caller's says what its closure did.

```
fn twice<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http) -> Result<T, HttpErr> {
  match op(api) { Ok(v) => Ok(v), Err(_) => op(api) }
}

fn main(api: Http) -> Result<Int, HttpErr> {
  twice(|a| a.get("/items").map(|b| b.len()), api)    // main : api get, twice : api via op
}
```

Such a value is only ever a parameter: not stored in a `let`, a field or a `List`, and not returned. libs/retry's `attempt` and libs/router's `dispatch_as` take one.

## Kv: state between runs

```
fn main(input: Dir, store: Kv) -> Result<Str, KvErr> {
  let Ok(text) = input.read("event.txt") else { return Ok("no event"); };
  let key = "user:" + text.to_str().trim();
  let seen = match store.get(key)? {
    Some(b) => b.to_str().parse_int().unwrap_or(0),
    None => 0,
  };
  store.set(key, (seen + 1).to_str().to_bytes())?;
  let mut users: List<Str> = [];
  for k in store.keys("user:")? { users.push(k.strip_prefix("user:").unwrap_or(k)); }
  Ok(users.join(","))
}
```

## Db: schema, parameters, reading columns

```
fn main(db: Db) -> Result<Str, DbErr> {
  db.exec("CREATE TABLE IF NOT EXISTS items (name TEXT PRIMARY KEY, qty INTEGER NOT NULL)", [])?;
  db.exec("INSERT INTO items (name, qty) VALUES (?, ?) ON CONFLICT(name) DO UPDATE SET qty = qty + excluded.qty",
          [SqlValue::Text("apple"), SqlValue::Int(3)])?;
  let rows = db.query("SELECT name, qty FROM items WHERE qty > ? ORDER BY name", [SqlValue::Int(0)])?;
  Ok(rows.map(|r| r[0].as_str().unwrap_or("") + " " + r[1].as_int().unwrap_or(0).to_str()).join("\n"))
}
```

## HTTP handler (`--listen`)

`main` runs once per request. Route on method and path; send one response.

```
struct Reply { status: Int, body: Json }

fn query(target: Str, key: Str) -> Option<Str> {
  let q = target.split("?");
  if q.len() < 2 { return None; }
  for pair in q[1].split("&") {
    if let Some(v) = pair.strip_prefix(key + "=") { return Some(v); }
  }
  None
}

fn error(status: Int, msg: Str) -> Reply {
  Reply { status: status, body: Json::obj().with("error", Json::Str(msg)) }
}

fn route(req: Incoming, store: Kv) -> Result<Reply, KvErr> {
  let path = req.target().split("?")[0];
  let parts = path.split("/");                       // "/notes/7" is ["", "notes", "7"]
  match req.method() {
    "GET" => if path == "/count" {
      let n = store.add("hits", 1)?;
      let who = query(req.target(), "who").unwrap_or("anon");
      Ok(Reply { status: 200, body: Json::obj().with("hits", Json::Num(n)).with("who", Json::Str(who)) })
    } else { Ok(error(404, "not found")) },
    "POST" => if parts.len() == 3 && parts[1] == "notes" {
      let Some(id) = parts[2].parse_int() else { return Ok(error(404, "not found")); };
      if req.header("x-token").is_none() { return Ok(error(401, "no token")); }
      let Ok(body) = req.body().to_str().parse_json() else { return Ok(error(400, "bad json")); };
      store.set("note:" + id.to_str(), body.to_json().to_bytes())?;
      Ok(Reply { status: 201, body: body })
    } else { Ok(error(404, "not found")) },
    _ => Ok(error(405, "method not allowed")),
  }
}

fn main(req: Incoming, res: Outgoing, store: Kv) -> Result<(), WebErr> {
  let r = route(req, store).unwrap_or(error(500, "store failed"));
  res.send(r.status, ["content-type"], ["application/json"], r.body.to_json().to_bytes())
}
```

## Tests: `#[test]`, `assert`, `assert_eq`

A test is a top-level function marked `#[test]`; `kio test` runs each one. `assert` takes a message; `assert_eq` prints both values when they differ. A test returns `()` or `Result<(), E>`. Its capability parameters are granted fresh; data parameters make it a property, run on 100 generated inputs (`assume(cond)` skips one), and a failure is shrunk to a minimal input.

```
struct Row { name: Str, qty: Int }

fn parse(line: Str) -> Option<Row> {
  let f = line.split(",");
  if f.len() != 2 { return None; }
  Some(Row { name: f[0].trim(), qty: f[1].trim().parse_int()? })
}

#[test]
fn parses_a_row() {
  assert_eq(parse("apple, 3"), Some(Row { name: "apple", qty: 3 }));
  assert(parse("apple").is_none(), "one field is not a row");
}

#[test]
fn parses_any_row(name: Str, qty: Int) {
  assume(!name.contains(","));
  assert_eq(parse(name + "," + qty.to_str()), Some(Row { name: name.trim(), qty: qty }));
}

#[test]
fn reads_the_file(input: Dir) -> Result<(), IoErr> {
  input.write("rows.csv", "a,1".to_bytes())?;
  assert_eq(input.read("rows.csv")?.to_str(), "a,1");
  Ok(())
}

fn main(input: Dir) -> Result<Int, IoErr> {
  let rows = input.read("rows.csv")?.to_str().lines().filter(|l| parse(l).is_some());
  Ok(rows.len())
}
```

## Characters and bytes

```
fn is_digit(c: Int) -> Bool { c >= b'0' && c <= b'9' }

fn main(input: Dir) -> Result<Str, IoErr> {
  let s = input.read("code.txt")?.to_str();
  let b = s.to_bytes();
  let mut digits = 0;
  for i in 0..b.len() { if is_digit(b[i]) { digits += 1; } }
  let mut depth = 0;
  for c in s.chars() {
    match c { "(" => depth += 1, ")" => depth -= 1, _ => {} }
  }
  Ok(digits.to_str() + " " + depth.to_str())
}
```

## Fast forms

Fuel for a whole run over a 113 KB log or 19 KB of JSON ([guide.md](guide.md#fast-forms) has the programs):

| Slow | Fast | Fuel |
|---|---|---|
| `for c in line.chars()` building a word with `+` | `line.split(" ")` with `strip_prefix("ms=")`; `line.find(" ms=")` with `slice` | 17.8M → 8.0M → 4.6M |
| a hand-written JSON scanner | `text.parse_json()`, `get_int("qty")` | 4.5M → 2.5M |
| `Map` for counts | `HashMap` when key order does not matter | 11.6M → 8.7M |
| `for c in s.chars()` for an ASCII test | `let b = s.to_bytes();` then `while i < b.len() { b[i] .. }`; `for i in 0..b.len()` | 23.1M → 6.4M → 4.2M |
