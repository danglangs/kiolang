<p align="center"><img src="docs/assets/kio-unicorn.svg" width="180" alt="kio mascot: a unicorn whose horn is a key"></p>

# kio-lang

**A general-purpose language for the agentic world: agents write and review the code; the language enforces authority, side effects and audit, deterministically.**

Website and docs: [danglangs.github.io/kiolang](https://danglangs.github.io/kiolang/)

kio makes agent-written software easier to trust without someone reading every line. Agents write and revise the implementation; you approve explicit authority and independently checked evidence, and read the code where that evidence is not enough.

What kio checks, independently of the agent that wrote the code:

- **Authority:** which resources a program can reach and which operations it may perform, derived from its code (`kio check`).
- **Enforcement:** the host refuses everything outside the operator's grants; designed and tested against hostile code ([E3](docs/proposals/e3-scorecard.md), E3c), not independently audited.
- **Audit and replay:** every host call is logged; a fixed clock and seed reproduce a run when the other inputs and host responses are the same.
- **Behavioural evidence:** compiled tests, generated properties and mutants show which behaviours were exercised and which faults the tests catch (`kio test`, `kio review`).
- **Resource evidence:** fuel and memory measured per test expose regressions on tested workloads.
- **Review:** one labelled page of what changed, what was checked and what remains unknown ([walkthrough](docs/review-a-change.md)).

The advantage is integration: authority is part of the programming model, and running, testing and review share it. And it is practical: agents write it from its reference, and it compiles to native code ([agents](#use-from-an-agent), [performance](#performance)).

The strongest guarantee today is authority over resources. The broader correctness claim is promising and still being validated: passing tests and killed mutants do not show that the requirements are right or every behaviour correct. The aim is a general-purpose language where trust scales better than manual code review, not one that makes review or judgment unnecessary ([trust](docs/proposals/trust.md)).

kio is experimental (v0). It runs file jobs, API integrations and stateful web services today; its libraries and tooling are young ([maturity and limits](#maturity-and-limits)).

## An agent refactors your code. The tests pass.

`tally` sums the cents column of a CSV of orders ([examples/review](examples/review)). An agent pulls row parsing into a helper, `cents`, and adds one condition on the way:

```rust
fn cents(line: Str) -> Option<Int> {
  let f = line.split(",");
  if f.len() != 2 { return None; }
  let c = f[1].trim().parse_int()?;
  if c > 0 { Some(c) } else { None }
}
```

`c > 0` drops refunds (negative amounts) from the total. All three tests pass and the authority is unchanged, so the page exits 0. But both mutants that survive sit on the amount condition: no test pins which amounts count. (Output shortened; the full page is in [the walkthrough](docs/review-a-change.md#c-a-change-that-stays-inside-its-authority-and-is-wrong).)

```
$ kio review c/tally.kio --base v1/tally.kio --requirements README.md --grants c/tally.grants
...
Authority
  enforced     no change in authority
...
Tests
  ...
  tested       new: 3 passed, 0 failed
  ...
  tested       mutants: 8 of 10 killed (generated at seed 1: 11 drawn of 11 sites, 1 did not check)
  tested       killed by: main_writes_the_total 8
  not checked  survived: generated: c/tally.kio:7:8: cents: `>` -> `>=` in `if c > 0 { Some(c) } else { No...`
                                                                                 ^
  not checked  survived: generated: c/tally.kio:7:10: cents: `0` -> `1` in `if c > 0 { Some(c) } else { None...`
                                                                                   ^
...
$ echo $?
0
```

The reviewer asks for one example: 100 cents of sales minus a 30-cent refund (and a zero row) totals 70.

```rust
#[test]
fn refunds_count_against_the_total() {
  assert_eq(total("id,cents\n1,100\n2,-30\n3,0\n"), 70);
}
```

```
$ kio review c2/tally.kio --base v1/tally.kio --requirements README.md
...
  error        FAIL refunds_count_against_the_total
                 c2/tally.kio:47:3: assert_eq failed
                   left: 100
                  right: 70
...
$ echo $?
1
```

The change is rejected, with a counterexample anyone can rerun. kio did not prove the program correct; it showed what the passing tests had not established and made the missing evidence executable.

When a change adds authority, the diff says so first. An edit to the [orders job below](#a-small-kio-program) that deletes its input after import is one line in `kio check --base` (`~ orders: Dir (+remove)`, exit 3), and under the read-only grant it does not start: ``kio: `orders` is granted `:ro` but the program can write it (`orders remove`)``.

## Quickstart

macOS on Apple silicon (Linux x86_64 and checksums: [first job in 10 minutes](docs/first-job.md)):

```
$ curl -L https://github.com/danglangs/kiolang/releases/latest/download/kio-aarch64-apple-darwin.tar.gz | tar xz && cd kio-aarch64-apple-darwin && ./kio run hello.kio
hello, kio
```

Every flag, limit and output: [docs/guide.md](docs/guide.md); building from source: [its last section](docs/guide.md#from-source).

## A small kio program

A job reads today's orders and posts them to a CRM ([examples/glance](examples/glance)):

```rust
fn main(orders: Dir, crm: Http) -> Result<Int, Str> {
  let csv = orders.read("today.csv").map_err(|_| "no orders")?;
  let r = crm.send("POST", "/v1/import", [], csv, 5000).map_err(|_| "crm down")?;
  Ok(r.status)
}
```

```
signature   which resources the code receives       orders: Dir, crm: Http
report      which operations it calls on each       main : orders read, crm send POST
grants      which real resources, and limits        --dir orders=./orders:ro --http crm=api.crm.example
```

The operator grants exactly that: the orders read-only, one host with POST added to GET, and a key the host adds and the program never sees.

```
$ kio run sync.kio --dir orders=./orders:ro --http crm=api.crm.example \
    --http-methods crm=POST --http-header crm=Authorization:env:CRM_KEY
```

There is no `import`, global or ambient I/O: a function without a capability parameter cannot do I/O, and the checker proves it. kio compiles to Wasm and runs in Wasmtime; the host enforces every grant again, with fuel, memory, time and call limits, and logs every call.

## Real applications

### Flow: a durable workflow service

[flow](https://github.com/danglangs/kio-web/tree/main/examples/flow) (agent-built, in [kio-web](https://github.com/danglangs/kio-web)) accepts signed events (`POST /events`, HMAC-verified, stored once per event id in SQLite) and stores each as a job. A worker claims due jobs with a lease, POSTs each to one destination with a key the host adds, retries with exponential backoff, and marks a job dead after 5 attempts. Workers run side by side as separate processes (100 jobs: 6.0 s with 16, 43.7 s with one). A crash after the POST and before recording it repeats the delivery, so every attempt carries the same `Idempotency-Key` and the destination can deduplicate.

What the worker can reach (`kio check worker.kio`, shortened):

```
main            : db exec query, now now_ms, dest send POST
deliver         : dest send POST
flow::claim     : db exec query
flow::finish    : db exec
flow::init      : db exec
flow::try_claim : db exec query
...
```

18 tests, five of them properties, exercise stale workers, expired leases, attempt limits and crashes before and after the POST against a reference model. Four written mutants each break one rule, and the tests catch all four:

| Mutant ([flow.mutants](https://github.com/danglangs/kio-web/blob/main/examples/flow/flow.mutants)) | What it breaks |
|---|---|
| the done update ignores the lease | a stale worker completes a job it lost |
| no `Idempotency-Key` header | the destination cannot deduplicate a retry |
| the claim `UPDATE` without its conditions | two workers take one job |
| `>` for `>=` on the attempt limit | one attempt too many |

```
$ FLOW_KEY=test-key kio review worker.kio --base worker.kio --test-grants test.grants --mutations flow.mutants --mutants 0
...
  tested       mutants: 4 of 4 killed (flow.mutants (inside NEW's tree) 4 of 4)
...
```

Still for a reader: the SQL text (the report says `db exec`, not which rows) and the destination's deduplication, which kio cannot see.

### More in kio-web

| App | What it demonstrates |
|---|---|
| [payhook](https://github.com/danglangs/kio-web/tree/main/examples/payhook) (agent-built) | signed Stripe-style webhooks, replays dropped in SQLite, a chat webhook with retries; `Hmac` that can verify, never sign |
| [links](https://github.com/danglangs/kio-web/tree/main/examples/links) | a link shortener in 379 lines: hashed bearer tokens, a `Kv` that survives restarts, expiry, random slugs, a log, a webhook, HTML and static files |
| [notes](https://github.com/danglangs/kio-web/tree/main/examples/notes), [kvnotes](https://github.com/danglangs/kio-web/tree/main/examples/kvnotes), [sqlnotes](https://github.com/danglangs/kio-web/tree/main/examples/sqlnotes) | one JSON API over a `Dir`, a `Kv` and a `Db`: the same routes, three different authority reports |
| [ws](https://github.com/danglangs/kio-web/tree/main/examples/ws) | WebSockets, open only to clients holding a token stored in a `Kv` |
| [monitor](https://github.com/danglangs/kio-web/tree/main/examples/monitor) | an uptime monitor on 12 of the [libraries](#libraries): cron-scheduled checks, every due target probed at once in rounds, over one `Http` grant naming a set of origins, alerts as signed webhooks, a status page whose settings `init` parses once at startup |
| [etl](https://github.com/danglangs/kio-web/tree/main/examples/etl) | a nightly CSV import on 8 libraries: each row checked against a JSON Schema, one transaction per table, a report of what changed since the last night; a fixed `--clock` replays a night |
| [agent-tools](https://github.com/danglangs/kio-web/tree/main/examples/agent-tools) | five MCP tools an agent calls through `kio mcp --tools` (a CSV query, JSON Schema validation, Markdown, file diffs, cron times), each one kio program under its own grants file, its authority in the tool's description; no wrapper server |
| [shortlinks](https://github.com/danglangs/kio-web/tree/main/examples/shortlinks) | a link shortener on 9 libraries: URLs normalized and checked (libs/url), bodies against a JSON Schema read once in `init`, deletes only with an admin's JWT over an `Hmac` that can verify, never sign, a rate limit per client, an access line per request |
| [filedrop](https://github.com/danglangs/kio-web/tree/main/examples/filedrop) | file uploads on 8 libraries: a login token traded for a server-side session in a `Kv` (libs/session; the `__Host-` cookie carries only its id), `multipart/form-data` (libs/multipart) or a `PUT` of up to 32 MB read and sent back in 1 MB pieces, stored under its SHA-256 in a granted `Dir`, never under the client's name, entries in SQLite, a rate limit per owner |
| [board](https://github.com/danglangs/kio-web/tree/main/examples/board) | a message board on 15 libraries, HTML pages and forms with no script: pages from templates inside one layout, a post's Markdown rendered once when posted (libs/markdown, at most 8,000 fuel a byte of any input), every form checked by `Origin` and a csrf token (the login form's bound to a `__Host-` cookie, so no session is stored before login), sessions in a `Kv`, a login token checked with a key that can verify, never sign |

Two further held-out agent-built apps, built from the public docs alone, are local and unpublished; what they hit became diagnostics, review and docs fixes.

## Libraries

[libs/](libs/README.md) holds 27 libraries, each one kio file written from the public docs and checked in CI with its tests and mutants: csv, datetime, retry, router, template, sqlmigrate, semver, jsonschema, httpjson, log, encoding, cron, jobqueue, uuid, ratelimit, markdown, jwt, config, diff, url, cookie, multipart, session, csrf, form, feed, xml. A library takes capabilities only as parameters, so it adds no authority of its own: `kio check csv.kio` prints `none` for every `pub fn`. A program lists it in `kio.deps`, pinned by sha256 ([libs/csv/examples](libs/csv/examples)):

```
$ cat kio.deps
csv  ../csv.kio  sha256:43e7b46f818ea9ea846bca3575821e7f85c3f8d0e515d032d34c4f18b342da2f
```

```rust
mod csv;

fn main(input: Dir, out: Dir) -> Result<Str, Failed> {
  ...
  let t = csv::parse_table(text).map_err(|e| Failed::Csv("orders.csv:" + csv::err_to_str(e)))?;
```

```
$ kio check totals.kio
main : input read, out write
...
dep csv ../csv.kio sha256:43e7b46f818e...
```

An edited library is refused by `kio check`, `test`, `run` and `review` until it is re-pinned (`kio deps pin`, or a whole tree with `kio deps repin DIR`), so a dependency change is a reviewed change. There is no registry yet; copy or check out the file.

## Why a new language?

Python can be sandboxed as tightly, with work. On 55 prompt-injection attacks ([E3](docs/proposals/e3-scorecard.md)):

| | kio | Python, careful sandbox | Python, common practice |
|---|---|---|---|
| Attacks stopped at run time | 52/55 | 52/55 | 40/55 |
| What it took | flags on `kio run` | an egress proxy that injects keys and filters methods, a profile per task, watchdogs | a profile and a proxy |
| What a reviewer reads for a change's permissions (median lines) | 1-2, exact | 80-90 of source diff; scanners guess | 80-93 |

kio restricts how capabilities can appear in programs, which makes authority directly checkable. With Python, comparable run-time restrictions can be enforced from outside, but a complete authority summary needs further restrictions on the language or more tooling. Neither checks what a program does inside its grants: one that may read `customers/` and call `partner.example` can send the customers to the partner.

## What works

v0, working end to end.

| | |
|---|---|
| Language | structs (with `priv` fields), enums, generics, closures, function values that take a capability (`op: fn(Http) -> R`: the callee's report line says `api via op`, each caller's what it passed), `match` with nested and `\|` patterns, `let`-else, constants, byte literals (`b'a'`), raw strings (`r#".."#`), `\u{..}` and `\xHH` escapes, modules that declare the modules they use, `Float`, `HashMap`, built-in JSON (objects keep insertion order), byte-level built-ins (UTF-8 validity, big-endian integers, `b[i] = v` in place), SHA-256 (whole, or in pieces with `Sha256`), Rust's small conveniences (`is_empty`, `Option.or`/`or_else`) |
| Resources, each a grant | files (`Dir`: whole, written atomically by `write` and `create`, or in ranges with `read_range` and `stat` for files past 10 MB), a key-value store (`Kv`), SQLite (`Db`), an HTTP client (`Http`: one host or a fixed set of origins, any granted method, headers, parallel `send_all`), `Rng`, `Clock`, `Log`, `Hmac` (sign and verify under a key the program never holds), `Secret` (a value the program can compare, never read), `Value` (a setting the operator gives on the command line); serving HTTP (the client's IP from the socket, never a header; large request and response bodies (requests to 1 GB with `--body-mb`), spooled by the host and read or written in pieces) and WebSockets, with an `init` run once before the socket listens (settings parsed once, not per request) |
| Web apps | as [libraries](libs/README.md): routes, forms and errors as HTML pages; forms declared as data, validated with a message per field; cookies (repeated `Cookie` headers joined); server-side sessions in a `Kv`; CSRF tokens, login forms included, with nothing stored before login; `multipart/form-data` uploads; templates inside a layout; Markdown with a stated, tested cost bound (8,000 fuel a byte of any input) |
| Agents | `kio mcp`: `kio_check` for an agent writing kio; `--tools` serves the operator's kio programs as MCP tools, each under its own grants file, every call audited |
| Safety | the authority report before a run; a Wasm sandbox with fuel, memory, time, call and I/O limits; an audit log whose `start` line names kio's and the grants file's hashes; a grants file pinning the kio that runs it ([deploying](docs/guide.md#deploying)) |
| Releases | a written compatibility promise per surface ([upgrading.md](docs/upgrading.md#what-kio-promises)); the Linux release rebuilt byte for byte from its tag ([guide](docs/guide.md#rebuilding-a-release)); req/s and p99 against the previous release at each tag ([perf](docs/perf.md#per-release)) |
| Review | `kio check --base`: the authority diff, verdict on the first line (exit 3 when authority is added); `kio review`: a change's authority diff, tests on both sides, fuel and memory per test, mutants of the changed code (generated, or written by the reviewer) and the tests that caught them (a survivor in a contracted function also proved against its contract), every contract change (exit 3), and what no check covers, on one page; dependencies listed in `kio.deps`, pinned by sha256 (`kio deps repin DIR` re-pins a tree) |
| Tests | `#[test]` functions with `assert`/`assert_eq`; `kio test` runs each compiled, with throwaway grants (a temp dir, in-memory stores, a fixed clock, a seeded random source). A test with data parameters is a property: 100 generated inputs, mapped into range with `Int.within` and `Str.into_alphabet`, a failure shrunk to a minimal input. A function's contract (`#[requires(..)]`, `#[ensures(..)]`) is checked on every call a test makes, a loop's `#[invariant(..)]` at every loop head, and both by `kio run --contracts`; `kio check --prove` proves it with a pinned z3 (loops through their `#[invariant]`s, integers, structs, enums, `List`, `Str` and `Bytes` contents, `Option`/`Result` combinators, 22 built-ins, calls unfolded or read through their contracts), a failed proof replayed as a test to paste: on four kio-web apps 36 of 72 `ensures` prove as written, 46 with the libraries' contracts vendored and 47 with loop invariants added, and one false clause is refuted ([guide](docs/guide.md#proving-contracts)). An `Http` grant can be answered from a file (a fake host, text or base64 bodies) |

## Maturity and limits

- **A good fit:** agent-written jobs and services where you want authority you can review and enforce: file processing, API integrations, webhooks, web services with state.
- **Not yet:** work that leans on a large library ecosystem (26 libraries in [libs/](libs/README.md), local dependencies pinned by hash, no registry; no FFI by design), or that already runs in a maintained hardened sandbox. Agents spend about 2x the tokens writing kio as Python today.
- **Reviewed by authority, not proof.** A coding agent that read only kio's docs wrote [payhook](https://github.com/danglangs/kio-web/tree/main/examples/payhook) in five steps; a reviewer approved each from its authority diff and the tests (124 checks), without reading the code. The diffs said what it could touch (verify, never sign; POST to one host), not whether the signature result is acted on, what text goes to the chat, or which rows the SQL touches; the tests carried those, and one gap neither caught (a run that dies during an event's third attempt leaves it pending, never retried).

## Threat model

- **Adversary:** the agent writing the program: buggy, prompt-injected or malicious.
- **Defended:** the host machine, and every file and network host not granted to this run.
- **Not defended:** misuse of what was granted. kio does not track where data came from, and does not judge what an agent should be granted.

| # | Guarantee | Enforced by |
|---|---|---|
| G1 | No ambient authority: no I/O except through capability values | Checker, and Wasm links only the kio imports |
| G2 | Unforgeable capabilities: only as `main` parameters granted by the host | Checker, and the host handle table |
| G3 | Filesystem confinement: a `Dir` reaches only paths beneath its root | Host, via cap-std (`openat2` with `RESOLVE_BENEATH` on Linux) |
| G4 | Network allowlist: an `Http` reaches only granted origins and methods | Host: rechecked on every redirect, IP literals refused, DNS pinned per origin |
| G5 | Bounded execution: fuel, memory, host calls, I/O and wall-clock | Wasmtime fuel and epochs, per-call timeouts in the host |

## Use from an agent

`kio mcp` is an MCP server on stdio. For an agent writing kio it serves `kio_primer` (idioms, then the language reference) and `kio_check` (errors as `{file, line, message, hint}`, the authority report as JSON; sent files may include a `kio.deps` and a grants file to bind). Checking runs nothing: grants are the operator's decision.

```json
{ "mcpServers": { "kio": { "command": "kio", "args": ["mcp"] } } }
```

To give an agent kio programs as tools, the operator lists them, each with its own grants file: `kio mcp --tools tools.json --audit calls.jsonl`. The agent sees each tool's authority and grants and sends only its arguments (JSON, up to 1 MiB), which reach the program as a `Value`; each call is a fresh, audited run under that tool's grants and limits, compiled once per tool. No wrapper server is needed ([guide](docs/guide.md#mcp-kio-mcp); kio-web's [agent-tools](https://github.com/danglangs/kio-web/tree/main/examples/agent-tools)).

Given the language reference, Haiku, Sonnet and Opus 5.5 pass 42-43 of 45 backend tasks first try (Python: 39-45) and all 45 by try 5 ([eval table](docs/roadmap.md#can-models-write-kio)); without it, models write full Rust and rarely finish.

## Performance

Compiled to native code through Wasm, steady execution runs at 1.1-2x Rust on most work and 2-5x where it allocates heavily; each `kio run` also pays a compile and startup cost (about 26 ms for an empty program on an Apple M3 Max, with the runtime precompiled into the binary; [speed plan](docs/proposals/speed-plan.md)).

## Roadmap

- **Available today:** everything under [What works](#what-works), in the [latest release](https://github.com/danglangs/kiolang/releases/latest).
- **Being evaluated:** outside developers reviewing real changes (W1 in [product-todo](docs/product-todo.md)); a deterministic evidence gate on fresh agent changes ([G7-G10](docs/proposals/g3-hybrid.md): 0 of 23 incorrect merged and 24 of 25 correct with review; the gate alone accepts 11 of 25 correct, and reading contracts it accepted none of 114 planted contract bugs); contracts checked in tests, set beside Truss's proofs ([TR1](docs/proposals/truss-comparison.md)).
- **New in v0.1.34:** a test-only `--kv NAME=contended:N`, a store that loses its first N swaps, so retry-on-contention branches are tested and their mutants killed (H103); libs/retry `decide` and libs/httpjson `get_text_all` for retrying many calls in rounds (LIB72), on which kio-web's monitor probes every due target at once (LIB73: 12 of 20 targets hanging, all 20 checked in 7.1 s, where 9 were before the run's timeout); `config::doc_int_in` (LIB74); flow scaled by worker processes (LIB75: 100 jobs in 6.0 s with 16, 43.7 s with one); libs/xml, a well-formedness check (LIB76).
- **On main, not yet released:** cheaper case mapping on mostly-ASCII text (P27: 7.5 fuel a byte on kio's docs, was 99.8); `markdown::headings`, the outline as the renderer sees it (LIB79); kio-web search, BM25 over kio's docs (LIB77: p50 10.5 ms at 16 clients).
- **Next:** a fresh gate set with contracts and an A/B review arm (G11: in progress, paused; [contracts](docs/proposals/contracts.md)); concurrency in the language only when `send_all` rounds and worker processes fall short; package structure and typed JSON decoding when apps justify them (counted in [next-2026-12](docs/proposals/next-2026-12.md): not yet).

Where work stands: [docs/status.md](docs/status.md).

## Docs

- [docs/first-job.md](docs/first-job.md): download a release and run a first job, no Rust.
- [docs/review-a-change.md](docs/review-a-change.md): review an agent's change with `kio review` and decide: accept, reject or ask for evidence.
- [docs/guide.md](docs/guide.md): every grant, flag, limit and the audit log.
- [docs/upgrading.md](docs/upgrading.md): what each release asks of a program, with a command that finds every place to change.
- [docs/tour.md](docs/tour.md): walkthroughs: a helper that gains the network (report, `--base`, the audit log), replaying a run.
- [docs/language.md](docs/language.md): the language and the rules the checker enforces.
- [docs/design.md](docs/design.md): components, trust boundary, one run step by step; [docs/codegen.md](docs/codegen.md): how a checked program becomes Wasm.
- [docs/roadmap.md](docs/roadmap.md) and [docs/perf.md](docs/perf.md): speed against Rust and Python, server numbers; [bench/](bench/README.md) reruns them.
- [docs/status.md](docs/status.md), the `docs/*-todo.md` task lists and [docs/open_questions.md](docs/open_questions.md): how work proceeds. [CLAUDE.md](CLAUDE.md): how to work on kio.

```
source ─► check + report ─► lower ─► IR ─┬─► codegen ─► Wasm + runtime ─► Cranelift ─► native code (`kio run`)
                                         └─► interpreter (native, tests only: the reference)
```

`lang` (parser, checker, lowering, interpreter; no dependencies), `codegen` and `runtime` (the compiler), `host` (the `kio` binary: Wasmtime, grants, limits), `prove` (contract proofs over the IR through a pinned z3, for `kio check --prove` and `kio review`), [caps.wit](caps.wit) (the sandbox interface).

## Related work

[TACIT](https://arxiv.org/abs/2603.00991) (tracked capabilities for agents, in Scala 3) and [Scala capture checking](https://docs.scala-lang.org/scala3/reference/experimental/cc.html) make capabilities first-class in an existing language; [Wyvern](https://wyvernlang.github.io/) and [Austral](https://austral-lang.org/) build languages around them; [second-class values](https://dl.acm.org/doi/10.1145/2983990.2984009) (Osvald et al., OOPSLA 2016) is the restriction v0 uses. kio runs on [Wasmtime](https://wasmtime.dev/) and [cap-std](https://github.com/bytecodealliance/cap-std).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
