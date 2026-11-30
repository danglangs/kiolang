# A startup step for `--listen`

Proposal only; what `--timeout`, `--fuel`, `--memory` and a fresh instance per request mean is the maintainer's, so each
option below says exactly what it changes. Context: LIB31 #129 (libs/FRICTION.md:137): the monitor's server re-reads and
re-parses monitor.toml (~590 K fuel) and status.html (~330 K) on every request, 0.9 M of a request's 1.0-1.6 M; A4 #4
(a4-findings.md:21): a server has no place to run a migration, so the guide says run migrate.kio before the server
(guide.md "Migrating a server's file"), which the monitor and flow do. Today (design.md "One run, step by step"): under
`--listen` steps 1-3 run once (check, compile, open the grants), each request runs steps 4-9 in a fresh instance under
`Limits::web` (10 M fuel, 5 s, 64 MB, 1,000 calls), overridden by the flags; state across requests is a `Kv` or `Db`
(design.md "Where state lives").

## Options

**A. An `init` entry.** A program may define `fn init(..grants..) -> Result<T, E>`; the host runs it once at startup, in
its own instance, after the grants are opened and before the socket is bound; `main` takes its `Ok` value as one plain
parameter (the only non-capability parameter `main` may have, and only when `init` exists), the same value in every
request. The instance is dropped; the value crosses as bytes the host keeps and each request decodes (LIB14's encoding,
open_questions #410: a host-only `Value` grant and IR decoders, no caps.wit change).

```
struct Settings { title: Str, targets: List<Target>, page: template::Template }

fn init(conf: Dir) -> Result<Settings, Str> {                   // once, at startup
  let s = monitor::load(conf)?;
  let page = template::parse(conf.read("status.html")?.to_str())?;
  Ok(Settings { title: s.title, targets: s.targets, page: page })
}

fn main(req: Incoming, res: Outgoing, s: Settings, db: Db, hits: Kv, clock: Clock) -> Result<(), WebErr> {
  site::serve(req, res, s, db, hits, clock)                      // no conf: Dir any more
}
```
```
$ kio run server.kio --grants server.grants
init : conf read
main : req body header_names header_values method target, res send, db query, hits get swap, clock now_ms
listening on http://127.0.0.1:8080
```

**B. Precomputed into a `Value`.** No host change: a settings program prints the parsed form as JSON and the operator
passes it as `--value settings=..`; or the host runs it, `--value settings=init:settings.kio`, under the `kio run`
defaults, and the text becomes the grant.

```
$ kio run server.kio --grants server.grants --value settings="$(kio run settings.kio --dir conf=conf:ro)"
```

Each request still parses the JSON (`Json.parse`, cheaper than TOML but a parse), `Value` is one `Str` of at most 4 KB
(guide.md "Value": "one setting, not a document"; the monitor's template alone is 2 KB), the type is the program's to
re-validate per request, and the shell step is outside the server's audit log.

**C. Migrate as today, plus a cache.** The first request parses and stores the parsed form in `--kv cache=:memory:`; later
requests `get` and decode it. No host change. The library types need a byte encoding (`template::Template` has none), the
decode is per request, the first request pays the parse, and the cache is shared mutable state written by request code: a
bug in one request's write changes every later request, which a reviewer must rule out by reading the code.

```
let s = match cache.get("settings")? { Some(b) => Settings::from_bytes(b)?, None => { let s = load(conf)?; cache.set("settings", s.to_bytes())?; s } };
```

**D. A memory image.** Run `init` in the instance, snapshot its linear memory, start each request from a copy-on-write
copy. Zero per-request cost, but each request starts from memory the program's own code laid out (heap, globals), not from
the runtime's pristine image: a different isolation statement, and Wasmtime work (pre-instantiation, pooling) that touches
the memory model (design.md "Memory model"). Named so it is not proposed by accident; a speed follow-on if A's decode shows.

| | A: `init` | B: `Value` | C: `Kv` cache | D: memory image |
|---|---|---|---|---|
| Per-request cost | one decode: ~1.9 K fuel plus ~400 per non-scalar value (#411), so a few K for the monitor's settings against 920 K today | a JSON parse, tens of K | a decode the library writes; the first request a full parse | none |
| Host change | an entry, a startup run, the encoded value, a checker rule | none, or `init:` as a `Value` source | none | instance snapshots |
| caps.wit | none | none | none | none |
| `--fuel`, `--timeout`, `--memory` | **unchanged: per request.** `init` runs once under the `kio run` defaults (10 G fuel, 10 s, 256 MB, 10,000 calls), fixed, not raised by the flags | unchanged | unchanged | unchanged per request; `init`'s cost is paid once |
| Isolation | **per request unchanged** (a fresh instance); new: one immutable value, computed by the program at startup, copied into every request as an argument | unchanged; the value is operator text | unchanged by the host; the program shares state through a `Kv` as any server does today | **changed:** requests start from program-made memory |
| Determinism | a request is `f(request, value, grants)`; the value is fixed for the server's life and recomputed at restart (a changed conf applies on restart, as operators expect of settings) | as today | depends on whether the cache is warm: equal only if the code is right | as A |
| Audit | `init`'s calls as `"req":0` (requests start at 1), its trailer with `value_bytes` and `value_sha256`; the `start` line gains `"init":{"fuel":..,"ms":..,"value_sha256":..}` | the header shows the value as the grant's `target` (not for secrets; fine for settings) | `cache` calls on every line, as any `Kv` | as A |
| Authority report | `init : conf read` as its own line; `main` loses `conf`; `kio check --base` diffs `init` as an entry (`+ init: conf read`), so a migration moved into `init` shows as startup authority | unchanged | unchanged | as A |
| Failure | `init` returns `Err`, traps, or hits its limits: the server does not start, exit 1, `init: <message>`; no socket bound, no request served, nothing to roll back | the settings program fails in the shell | the first request 500s; every request until one succeeds | as A |
| `kio run`, `kio test` | `kio run` runs `init` then `main` once, so one program serves both ways; `init` is a function, so a test calls it with a test `Dir` | as today | as today | |
| Fits migrations? | only with a writable grant to the server for its life (`init : db transaction` on `--db db=..:ro` is refused as any write on `:ro`); the monitor keeps the server read-only on purpose, so migrate.kio stays separate | no | no | as A |

The value: a plain data type (no capability, no `fn` value; the checker's rule for `fn` types, language.md), encoded at most
1 MB (a `Kv` value's cap; over it "init's value is N bytes; at most 1 MB"). `init` may take any grant `main` could; its
report line is its own, so a reviewer sees startup authority apart from request authority. Only one `init`, and it is
refused under `kio test` as an entry (it is a function there). `--listen` with WebSockets: the same value to every event.

## Recommendation

**A.** It removes the monitor's 0.9 M fuel per request without changing one operator-facing meaning: `--fuel`, `--timeout`
and `--memory` stay per request, every request stays a fresh instance, and the only new thing a reviewer must read is one
more report line, `init : conf read`, whose grants and startup limits are fixed and logged. B is possible today for one
small setting and is what `Value` is for; it does not carry a template. C makes the reviewer trust request code's cache
discipline, the opposite of what a fresh instance buys. D changes the isolation statement for speed A does not need yet.

Migrations stay in their own program (guide.md "Migrating a server's file"): `init` makes that possible only at the cost of
a writable grant for the server's life, which the two apps that have one (monitor, flow) refuse by design. A startup-only
grant (`--db db=app.db:init-rw`, writable to `init`, `:ro` to `main`) is the one addition that would change that; not
proposed until an app asks.

Task: a lang-todo entry (L36: `init`'s signature and the one plain parameter of `main`, the checker's rules, interpreter
first) and a guest-host-todo entry (H58: the startup run, its limits, the encoding, audit, `kio check --base`); kio-web
LIB31 follow-up: server.kio moves `monitor::load` and `template::parse` into `init`, FRICTION #129 closed.

## Done when

- lang/tests: `init` typed and reported; `main` with a plain parameter and no `init`, two plain parameters, a capability or
  `fn` in `init`'s `Ok` type, two `init`s: each an error at the span with a hint ("`main` takes `s: Settings`: add
  `fn init(..) -> Result<Settings, E>`", "init's value is passed to every request: no capability inside it"); the
  interpreter runs `init` then `main`.
- host/tests/listen.rs: a server with `init(conf: Dir)` and `main(req, res, s: Settings)`: `conf read` appears once in the
  audit log as `"req":0` and never under a request; 100 requests answer from the same value; a conf change with no restart
  changes nothing, a restart picks it up; `init` returning `Err`, trapping, out of fuel (a loop) and over 10 s (`sleep_ms`
  on a clock) each exit 1 with `init: ..` before the socket is bound (connect refused); a 1 MB + 1 value refused.
- host/tests/listen.rs: `--fuel 1000000` under `--listen` still bounds each request only; `init` of 50 M fuel starts.
- host/tests/check.rs and authority_diff.rs: `init : conf read` on its own line; `kio check --base` against a program
  without `init` shows `+ init: conf read` and `~ main: ..` losing `conf`; `kio check --grants` binds `init`'s grants.
- host/tests/differential.rs: interpreter and compiled agree on `init` plus `main` under `kio run`.
- kio-web monitor: server.kio with `init`; `/` under 400 K fuel and `/api/targets` under 150 K (1,567,711 and 1,018,223
  today), the numbers in README "Cost"; test.sh unchanged in what it checks; FRICTION #129 closed.
- Docs: guide.md "--listen" (the step, its limits, the value's cap), "Migrating a server's file" (why migrate stays
  separate), language.md (`init`, `main`'s plain parameter), design.md "One run, step by step" (step 3b) and "Where state
  lives" (a row: "the server's life, computed once: `init`'s value"), open_questions: the fixed startup limits, `"req":0`,
  the 1 MB cap, the startup-only grant deferred.

## Open for the maintainer

1. `init`'s limits: the `kio run` defaults, fixed (recommended: one startup budget to reason about, no new flag), or
   `--init-fuel`/`--init-timeout`.
2. The value reaching `main` as a plain parameter (recommended: tests already call handlers with plain settings values)
   or as a `Value`-like capability with `get() -> T`.
3. A startup-only grant mode for migrations in `init`: deferred (recommended) or pinned with this task.
4. `kio run` without `--listen` running `init` then `main` (recommended: one program, two modes) or `init` under
   `--listen` only.
