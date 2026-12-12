# Proposal: the execution model, planned from two apps (EX1)

Status (2026-12-11): stage 1 done (H74, H75, H77, L55, C31a; filedrop on them). The flow `send_all` item is superseded by K worker processes (LIB75), monitor probes in `send_all` rounds (LIB72, LIB73); L19's trigger is restated in [next-2026-12.md](next-2026-12.md) section 3. Sections below are the plan as written.

What kio-web's flow (a worker draining a queue to a slow destination) and filedrop (uploads and downloads) need under
10x and 100x load that kio cannot do today, measured; the smallest set of mechanisms that meets it; what Truss does
for the same needs. Stage 1 is pinned (section 9). Every caps.wit change and every change to what a flag means is a
one-way door for the maintainer (section 7); nothing below assumes one.

Measured 2026-12-03 on kio 0.1.29 (6764a03), release, Apple M3 Max, 16 threads, under `nice -n 10` with other agents
building; the apps copied from kio-web main, run as their test.sh runs them (dest.py as the destination, curl as the
client). Fuel and peak memory are from `--json`'s `used` and the audit `end` line; wall is the shell's. Scripts and
the two measurement-only programs (worker_batch.kio, a `mixed` mode in dest.py) were scratch, not committed.

## 0. Today

```
kio run worker.kio        one instance, one thread: claim ─► POST (wait) ─► finish ─► claim ..      send_all: ≤ 64 at once
--listen                  request ─► fresh instance ─► main ─► send (flushes; main may go on)       2 workers per CPU, 100 queued
bodies                    request ≤ 1 MB (MAX_BODY, read before main starts)   Dir.read ≤ 10 MB, read_range any size in ≤ 10 MB pieces
                          response: one `send(status, headers, body)`           Http response ≤ 10 MB
```

Decided and kept ([concurrency.md](concurrency.md) decisions 1-8): no async, no `select`, tasks are separate instances
if ever, a task is a call of a named function, timeouts are host flags and arguments. `Clock.sleep_ms` (to 60 s a
call) and `send_all` (H16) landed since; L18 (`par_map`) and L19 (`scope { spawn }`) wait on a program that needs them.

## 1. What the two apps need, measured

### flow: the worker against a slow destination

dest.py `slow` answers each POST after 0.3 s; `mixed` (added for this measurement) stalls every 16th POST 2.5 s, past
the worker's `POST_TIMEOUT_MS` 2 s, so that job times out and is retried after its 1 s backoff. Today's test.sh queue is
10 jobs. `send_all N` is worker.kio with the POSTs of up to N claimed jobs issued as one `send_all` (40 lines, no other
change; claims and finishes stay per job). One pass is capped at 500 jobs by the worker.

| Queue | Worker | Destination | Wall | Fuel | Peak memory | Calls | Delivered |
|---|---|---|---|---|---|---|---|
| 10 (today) | serial | slow | 3.3 s | 0.45 M | 1.3 MB | 80 | 10, once each |
| 100 (10x) | serial | slow | 31.1 s | 3.7 M | 1.3 MB | 710 | 100 |
| 100 | serial | slow, the shipped `--timeout 20` | stopped at 20 s | | 1.3 MB | | 64 done, 1 `claimed` mid-POST (the destination had applied it), 35 pending; the next pass (11.3 s) POSTs it again under its key after the 3 s lease: 101 POSTs for 100 jobs |
| 1,000 (100x) | serial | slow | 312.8 s (passes of 500) | 36.2 M | 1.3 MB | 7,009 | 1,000 |
| 10 | `send_all` 64 | slow | 0.6 s | 0.48 M | 1.3 MB | 83 | 10 |
| 100 | `send_all` 16 | slow | 3.3 s | 3.9 M | 1.4 MB | 713 | 100 |
| 100 | `send_all` 64 | slow | 4.8 s | 4.5 M | 1.4 MB | 817 | 100; 13 of the first 64 `timed out` (dest.py's listen backlog is 5), retried after 1 s |
| 1,000 | `send_all` 16 | slow | 27.3 s | 38.0 M | 1.4 MB | 7,015 | 1,000 |
| 1,000 | `send_all` 64 | slow | 40.9 s (timeouts retried) | 46.8 M | 1.4 MB | 8,542 | 1,000 |
| 100 | serial | mixed | 43.8 s | 3.9 M | 1.3 MB | 752 | 100 (106 POSTs, 100 applied) |
| 100 | `send_all` 16 | mixed | 14.7 s | 4.2 M | 1.4 MB | 768 | 100 (106 POSTs, 100 applied) |

- Wall is the destination's latency, nothing else: serial is N x 0.3 s; `send_all` is N / width x the slowest of the
  batch. Fuel is 36-47 K a job (SQL and JSON through the host), memory flat: the guest never holds more than one
  job's bytes plus a batch's empty responses.
- `send_all` is already 10x at width 16. Width 64 overran the destination (its accept backlog), so the width is a
  number the operator or program picks below the destination's capacity, not a maximum to reach for.
- A batch waits for its slowest member: under `mixed`, one 2 s stall holds 15 jobs, and width 16 is 3x serial
  rather than 10x. A worker that finished each job as its POST returned (one task a job, width 16) would be about
  100 x 0.3 s / 16 + 6 x 2 s / 16 = 2.6 s: the gap L19 would close, 5x here, 0 under uniform latency.
- At the deadline the host stops the run mid-POST; the job stays `claimed` until its lease (3 s) and is POSTed again
  with the same `Idempotency-Key`, which the destination applied once (measured above: 106 POSTs, 100 applied). The
  at-least-once contract already is flow's cancellation protocol; what the program cannot do is stop claiming before
  the deadline, since it cannot see it.
- A pass is one run: `--calls` 10,000 bounds it at about 2,000 jobs (4 SQL calls and one POST each), `--timeout`
  at whatever the operator sets; the operator loops passes (cron). A worker that runs for a day is not one run.

### filedrop: uploads and downloads

conf `max_bytes`/`max_total` raised to 1,000,000 (their maximum) so the program refuses nothing; the host's limits are
the shipped ones (`--fuel 35000000` from server.grants; a request's 64 MB, 5 s, 1 MB body) unless the row says.

| Request | Size | Limits | Status | Fuel | Peak memory | `--io` | Wall |
|---|---|---|---|---|---|---|---|
| upload | 256 KB (today's `max_bytes`) | shipped | 201 | 22.9 M | 2.6 MB | 525 KB | 2.8 ms |
| upload | 900 KB | shipped | 500, `out of fuel (limit 35000000)` | 35 M | 5.2 MB | 922 KB | 3.1 ms |
| upload | 900 KB | `--fuel 500000000` | 201 | 79.7 M | 5.2 MB | 1.84 MB | 5.2 ms |
| upload | 2.5 MB (10x) | shipped | 413 from the host before `main` runs; no audit line | | | | 1.0 ms |
| upload | 25 MB (100x) | shipped | 413, the same | | | | 1.2 ms |
| download | 256 KB | shipped | 200 | 251 K | 1.6 MB | 525 KB | 2.0 ms |
| download | 2.5 MB (10x) | shipped | 200 | 251 K | 4.0 MB | 5.2 MB | 3.9 ms |
| download | 9 MB | shipped | 200 | 251 K | 10.8 MB | 18.9 MB | 10.4 ms |
| download | 9 MB | `--memory 8` | 500, `out of memory (limit 8 MB)`, after the host read all 9.4 MB | 189 K | 1.3 MB | 9.4 MB | 9.3 ms |
| download | 25 MB (100x) | shipped | 500: `Dir.read` is `TooLarge` over 10 MB | 242 K | 1.3 MB | 443 B | 1.1 ms |

- An upload's fuel is its hash: 86 fuel a byte (`Bytes.sha256`), so fuel grows with the file and the shipped budget
  holds about 400 KB. Everything else in a request is under 1 M.
- A download's fuel is flat (the host copies; the guest holds and hands over one `Bytes`) and its memory is the file:
  the whole body is in the guest, and `--io` counts it twice (read, then sent). Over `--memory` the host has already
  read the file when the guest fails to hold it.
- Neither direction can pass a file above 1 MB (in) or 10 MB (out) at all, whatever the flags say; nothing in the
  program is at fault, and `Dir.read_range` (H44) already reads the file side in pieces.

### The gaps

| Need | Today | Missing |
|---|---|---|
| flow: many deliveries in flight | `send_all` at a chosen width: 10x measured | nothing for stage 1; per-job completion (L19) when latency varies, estimated 5x more (above) |
| flow: stop before the deadline | the run dies mid-call; lease and idempotency key repair it | the deadline is invisible to the program (section 7, door 4) |
| flow: a long-lived worker | one pass is one run; the operator loops | nothing: a run has a budget by design |
| filedrop: a body larger than memory in | `Incoming.body()` whole, 1 MB cap in the host | a body spooled by the host, read in ranges, under an operator flag |
| filedrop: a body larger than memory out | `Outgoing.send` whole; `Dir.read` 10 MB | a response written in pieces, each a call |
| filedrop: the hash of such a body | `Bytes.sha256` on the whole value | an incremental hasher value |
| bounded queues | the host's: 100 requests queued, 1 s wait, `send_all` 64, `--kv-mb`/`--db-mb` for stored queues | nothing in the language: there are no tasks to feed |

## 2. Mechanisms considered

| Mechanism | Gives | Needed by | Verdict |
|---|---|---|---|
| `send_all` at a width (exists) | I/O overlap, 10x on flow | flow 10x and 100x | stage 1: the app changes (worker.kio) |
| Spooled request body, `body_len`, `body_range` | uploads bounded by a flag, guest memory bounded by the chunk | filedrop 10x, 100x | stage 1 (H74) |
| Response in pieces: `begin`, `write`, `end` | downloads of any size the file side allows, guest memory the chunk | filedrop 10x, 100x | stage 1 (H75) |
| `Sha256` hasher value | the hash of a body read in pieces | filedrop uploads | stage 1 (L55, C31) |
| L18 `List.par_map` | CPU fan-out in separate instances | no app: flow's work is I/O, filedrop hashes one upload at a time | waits, as pinned |
| L19 `scope { spawn f(caps..) }` | one task a job, each finishing on its own; a deadline per task | flow when latency varies: 14.7 s to ~2.6 s under `mixed` | waits; trigger pinned: a kio-web worker whose measured batch wall is 3x its per-item estimate |
| Cancellation token (Truss) or `Clock.deadline_ms` | a program stops claiming before the host stops it | flow, at the margin: one job a pass | not now (door 4); L19's per-task deadline is the place |
| Bounded channels (Truss) | backpressure between tasks | nothing: no tasks | not borrowed; the host's queues and `send_all`'s width bound today's programs |
| Mutex with an invariant (Truss) | shared state across tasks | nothing: `Kv.swap`/`add` and SQLite are the coordination, atomic in the host | not borrowed |
| A true stream to the client (SSE, model output) | first byte before `main` ends | neither app | later; `write` is spooled, section 3.2 |
| Wasm threads, async/await, actors | | | ruled out (concurrency.md) |

## 3. Stage 1

### 3.1 Request bodies: `--body-mb`, `Incoming.body_len`, `Incoming.body_range`

```
--body-mb N                              // a request body up to N MB (default 1: today's cap; at most 1024); over it 413 as today
req.body_len() -> Int                    // the body's bytes (0 with none)
req.body_range(offset: Int, len: Int) -> Bytes   // H44's rules: `len` bytes from `offset`, fewer at the end, [] at or past it
req.body()                               // unchanged; on a body over 10 MB a runtime error: "the body is N bytes; read it with body_range"
```

The host receives the body before the run starts, as today (the 10 s body window, so `--timeout` still excludes the
client), into memory up to 1 MB and past it into an unlinked file the host owns, gone when the request ends. The
program reads it in pieces: nothing in the guest is larger than `len`, and a second pass (hash first, then store) is a
second loop over the same bytes. `len` over 10 MB (`READ_CAP`) or a negative argument stops the run, as `read_range`'s
negative does; `--io` charges the bytes returned; the audit line carries `offset` and `len`, as `read_range`'s does.
`body_len` and `body_range` are covered by `body` in the authority report (`COVERS`), as `read_range` is by `read`.

```rust
const CHUNK: Int = 1048576;

// Hash the upload, then store it under the hash: two passes over the spooled body, CHUNK bytes in the guest at a time.
fn store_upload(req: Incoming, files: Dir, ext: Option<Str>) -> Result<Str, IoErr> {
  let n = req.body_len();
  let mut h = Sha256::new();
  let mut off = 0;
  while off < n { h = h.update(req.body_range(off, CHUNK)); off += CHUNK; }
  let name = match ext { Some(e) => h.finish().to_hex() + "." + e, None => h.finish().to_hex() };
  if files.exists(name)? { return Ok(name); }                       // the same bytes are one file, as today
  off = 0;
  while off < n { files.append(name, req.body_range(off, CHUNK))?; off += CHUNK; }
  Ok(name)
}
```
```
{"req":7,"event":"call","seq":3,"cap":"req","kind":"Incoming","method":"body_range","arg":"","bytes":1048576,"result":"ok","offset":0,"len":1048576,"ms":0.4}
```

filedrop's multipart form is parsed by libs/multipart over one `Bytes`; a streamed upload sends the file as the body
(`PUT /files` with the name in a header), so the library is untouched and the form route keeps its 1 MB. `append` is
one write a call, not atomic across calls, and `Dir` has no rename: filedrop appends under the hash after the hashing
pass and records the entry after the last chunk, so no download finds a partial file through the database; a second
upload of the same bytes landing while the first still appends sees `exists` and records an entry over a partial
file, the mirror of today's delete race (filedrop README "Shared bytes"); `Dir.rename` would close it (door 5).

### 3.2 Response bodies: `Outgoing.begin`, `write`, `end`

```
res.begin(status: Int, names: List<Str>, values: List<Str>) -> Result<(), WebErr>   // as send's first three; AlreadySent after send or begin
res.write(chunk: Bytes) -> Result<(), WebErr>                                         // Invalid before begin, AlreadySent after end
res.end() -> Result<(), WebErr>                                                       // hands the response to the connection, as send does; main may go on
```

Each `write` is one host call: the host appends the chunk to a spool it owns (memory to 1 MB, then an unlinked file,
bounded by `--io`, since every byte is charged) and returns at once; the program never waits on the client, so
`--timeout` keeps its meaning (the program's work, the client excluded) and no worker is held by a slow download.
`end`, or `main`'s return without it, sends status, headers and the spooled body with its `content-length`, as `send`
does today; a run that fails after `begin` sends nothing (the client gets a 500 or, after `end`, nothing new: as
today's "failed after its response was sent"). The connection's 60 s life today covers the drain; with spooled bodies
it becomes 60 s to `end` and then a no-progress limit while the body drains (a host constant, logged). `send` is then
`begin` + one `write` + `end`, and stays. `begin`, `write`, `end` are covered by `send` in the report.

```rust
// GET /files/:id: the file in CHUNK pieces; the guest holds one at a time.
fn download(db: Db, files: Dir, res: Outgoing, owner: Str, id: Int) -> Result<(), WebErr> {
  let Some(e) = filedrop::find(db, owner, id).unwrap_or(None) else { return router::send(res, missing(id)); };
  let size = match files.stat(e.stored) { Ok(st) => st.size, Err(x) => return router::send(res, broken(id, x)) };
  res.begin(200, ["content-type", "content-disposition", "content-security-policy"], [e.kind, filedrop::disposition(e.name), "sandbox"])?;
  let mut off = 0;
  while off < size {
    match files.read_range(e.stored, off, CHUNK) { Ok(b) => res.write(b)?, Err(_) => return Err(WebErr::Invalid) };
    off += CHUNK;
  }
  res.end()
}
```

A 100 MB download then costs about 200 MB of `--io` (read, then written) and about 100 calls of `--calls`; the
operator raises `--io` for a file server, as filedrop raises `--fuel`. Not offered: a chunk reaching the client before
`end` (a true stream): neither app needs it, and it is the one form that would put the client inside `--timeout`.

### 3.3 `Sha256`, an incremental hasher

```
Sha256::new() -> Sha256                  // a built-in struct; a value like any other (copied, compared, stored)
h.update(data: Bytes) -> Sha256          // the state after `data`; `Sha256::new().update(a).update(b).finish() == (a + b).sha256()`
h.finish() -> Bytes                      // 32 bytes
```

Pure, in the language (lang/src/digest.rs holds the state already), interpreter first, compiled through one runtime
export per method. Fuel is `sha256`'s, 86 a byte: a 25 MB upload hashes for 2.2 G fuel in about 60 ms (fuel-model.md's
`sha` probe), so a file server sets `--fuel` at about 100 x its largest upload; P22b (`sha256` in the host) would
remove that, and stays the maintainer's.

### 3.4 flow: no language change

worker.kio claims up to `WIDTH` jobs, POSTs them as one `send_all`, finishes each from its result (section 1's
measurement program). `WIDTH` is a constant the README explains against the destination's capacity (16 here: 64
overran dest.py), `LEASE_MS` stays above `POST_TIMEOUT_MS` plus a batch's bookkeeping, and the SIGKILL and two-worker
tests of test.sh hold unchanged, since claims and finishes are still per job.

## 4. Authority and limits, per stream

| | request body (`body_range`) | response (`write`) | `Sha256` | a `send_all` batch (today) |
|---|---|---|---|---|
| Authority | `req body` covers it; the report line names each method | `res send` covers it | none: pure | `dest send_all POST` |
| Grant | `--listen`, plus `--body-mb` for the size | `--listen` | | `--http`, `--http-methods` |
| Fuel | the copy into the guest, ~0 a byte | ~0 a byte | 86 a byte | ~40 K a job |
| Memory | the chunk; host: 1 MB plus a file | the chunk; host: 1 MB plus a file bounded by `--io` | 100 bytes of state | the responses, charged to `--io` as they arrive |
| `--timeout` | the body arrives before the run, as today | the program's work; the drain is outside the run, as today | | each request's `timeout_ms`, then the run's deadline |
| `--io` | bytes returned | bytes written | | request and response bytes |
| `--calls` | one a chunk | one a chunk, plus `begin` and `end` | | one a request |
| Audit | one line a chunk: `offset`, `len`, `bytes` | one line a chunk: `bytes`; `end` with the total | | one line a request, `"batch":k` |

## 5. What `kio review` shows

- The report: `main : req body body_len body_range, res begin end send write, ..` for a server that streams;
  `kio check --base` on filedrop moving to streams shows no new reach (`COVERS`), only the methods named, so the
  reviewer reads "the same bytes, in pieces" from the line and the audit, and `--body-mb` in the grants line.
- Resources per test (T3): a streamed download's fuel is flat where today's grows with memory; the gate's 2% threshold
  then compares chunks, not files, and filedrop's tests pin the chunk size.
- flow: `main : .. dest send_all POST` replaces `dest send POST`; the review page's test rows show the batch property
  (every job POSTed once per attempt, whatever the width) and the width constant's mutant (`WIDTH` 64) failing the
  backlog test.

## 6. Truss, for contrast

From finiteloop/truss docs/language, read 2026-12-03; quoted where a choice is compared, nothing claimed beyond the text.

| Need | Truss | kio | Borrowed? |
|---|---|---|---|
| A task | "`spawn(worker, value)` takes a named function and moves one transferable value into it. The worker must have a checked termination claim and no preconditions or process-wide effects such as `host_io`." (16-concurrency.md) | L19: a task is a call of a named function, capabilities only as arguments; a task may have effects, each on its own report line | the named-function rule is already kio's (concurrency.md decision 4); the no-effects rule is not: flow's task is an effect |
| Startup failure | "On startup failure, the caller gets the original argument back and decides whether to run the work sequentially" (16) | `send_all` over 64 is `Invalid` for every result and nothing is sent; an L19 spawn past `--tasks` should wait, not fail, so a value never depends on load | the shape (a program can always fall back) informs L19; not the API |
| Cancellation | "The worker can take a final `token: &Cancellation` parameter and declare `read(token)`. Call `request_cancellation(task)` to publish a flag. The worker polls it" (16) | the host ends a run at its deadline, preemptively; flow repairs with leases and idempotency keys | for L19: a cooperative check at a task's host calls fits kio's "no effect half done"; not in stage 1 (door 4) |
| Bounded queues | "`channel<Element>(capacity)` .. `try_send` .. `SendFull(value)` and `SendClosed(value)` return the value to the caller" (16) | the host's request queue (100, 1 s), `send_all`'s 64, `--body-mb`, the write spool under `--io`; flow's queue is SQLite | not borrowed: no tasks to connect |
| Shared state | "`mutex(initial, invariant)` checks the initial copyable record .. against a named, terminating read-only predicate" (16) | `Kv.swap`/`add`, SQLite's statements: atomic in the host, no shared memory | not borrowed; the invariant idea is PROP-CT's, on pure functions |
| Streams | "A stream can be larger than the memory you have available. Read into a buffer, process the bytes actually returned, and reuse the buffer for the next read. Use a separate limit when an application needs to cap the size of a file or message." (14-bytes-text-streams.md) | `body_range`/`read_range` loops with a short last piece; `--body-mb` is the separate limit | borrowed as the rule; the buffer is a copy each call (values, not loans), the `BufferedBytes` window is not |
| Slow clients | "The live app serves one request per TLS 1.3 connection. It holds two peer slots so a second client can read the counter while the first stalls." (17-http-service.md) | 2 workers a CPU, 100 queued, 503 past 1 s; bodies spooled so a slow client never holds a worker | nothing to borrow |

## 7. One-way doors, each with a recommendation

| # | Door | Recommendation | Why |
|---|---|---|---|
| 1 | caps.wit: `incoming.body-len`, `incoming.body-range` | yes, as H44's `read-range` (`len` to 10 MB, short at the end, negative stops the run) | the one way a request larger than the guest reaches a program; the report and audit already have the shape |
| 2 | caps.wit: `outgoing.begin`, `write`, `end`; `send` kept as the one-call form | yes, spooled (section 3.2), no byte to the client before `end` | bounds guest memory without putting the client inside `--timeout` or holding a worker; the true stream stays a later door |
| 3 | `body()` on a body over 10 MB is a runtime error (only reachable with `--body-mb` above 10) | yes | no program today can receive such a body; the message names `body_range` |
| 4 | `Clock.deadline_ms()` (or a `Value`) so a worker stops claiming before the deadline | **not now**: flow's lease and idempotency key already bound the loss to one job a pass; revisit with L19's per-task deadline | a caps.wit change for one job; an operator who wants a margin sets `--timeout` above the pass |
| 5 | `Dir.rename` so a spooled upload lands atomically under its hash | **not now**: filedrop appends under the hash and records the entry last, leaving the same-bytes race its delete already has; pin when a second app needs it | caps.wit; `write` already replaces atomically for files that fit |
| 6 | `--body-mb`: a new flag (today's constant, 1 MB, as its default) | yes | a limit the operator raises for one server, as `--io` or `--fuel`; refused above 1024 |
| 7 | `--timeout`, `--fuel`, `--io`, isolation | **unchanged**: nothing here moves them | the spool keeps the client outside the run; fuel still counts guest work; `--io` still counts every byte the host moves (a download twice) |

Two-way doors taken here and logged in open_questions.md: the spool's memory threshold (1 MB) and its unlinked file;
`CHUNK` 1 MB in the apps; the drain's no-progress constant; `Sha256` as a built-in struct with three methods.

## 8. Later stages and their triggers

| Stage | Builds | Trigger (measured, from an app) |
|---|---|---|
| 2 | L19 `scope { spawn deliver(dest, db, job) }`: one instance a task, width `--tasks`, a task's `timeout_ms` its deadline, results in spawn order, `"task":t` in audit lines | was: batch wall 3x the per-item estimate (met; closed without L19, [next-2026-12.md](next-2026-12.md)); now: neither `send_all` rounds nor K processes within 2x of it |
| 2b | a cooperative deadline for tasks (door 4, in L19's shape) | with L19 |
| 3 | L18 `par_map` | a data job whose CPU work is over 1 s single-threaded |
| 3b | a true stream: `write` reaching the client before `end`, the client inside the run's deadline | an app that serves SSE or model output |

## 9. Tasks

| Id | Where | Content |
|---|---|---|
| H74 | host | `--body-mb`, the spool, `Incoming.body_len`/`body_range`; `body()`'s error; audit, `--io`, `COVERS` (done 2026-12-03); filedrop's `PUT /files` (with H75's download) |
| H75 | host | `Outgoing.begin`/`write`/`end`, the response spool, the drain limit; filedrop's streamed download (waits: maintainer, door 2) |
| L55 | lang | `Sha256::new`/`update`/`finish`; interpreter first |
| C31a, C31b | codegen | the runtime exports and codegen for L55 (C31a, done); the derived imports of H74 and H75 both ways (interpreter and compiled agree; C31b) |
| kio-web | flow | superseded (open_questions 1120): K worker processes, 6.5 s at 16 against `send_all` 16's 14.7 s ([next-2026-12.md](next-2026-12.md)) |
| L19 | lang | unchanged, its trigger now the measured 3x |
