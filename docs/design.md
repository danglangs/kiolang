# Design

## Three layers of assurance

| Layer | Question it answers | Where | Status |
|---|---|---|---|
| Static: checker and report | What can this program touch? | `lang` | Done: `main : input read, out create` |
| Enforced: host and limits | Can it touch anything else? | host, Wasmtime | Done: G1 to G5, fuel and every quota |
| Recorded: audit log | What did it touch, this run? | host | Done: `kio run --audit log.jsonl`; under `--listen`, one log with each line's request number |

Each layer holds without the one above it. Run-time resource confinement (grants, limits, audit) holds whatever the checker or codegen get wrong: wrong generated Wasm stays inside Wasmtime and the host's grants. It does not make the per-function authority report correct, or the program's behaviour right; those depend on the checker and compiler. The log records every call even if the program is hostile, because the host writes it. The log also checks the checker: every logged call must appear in the report, so a call the report did not predict is flagged as a checker bug. Per-function authority is a static report for review; runtime enforcement is program-wide, the `(grant, method)` set of `main`'s line.

## Components

```
 Agent writes          HOST (Rust, trusted)                              SANDBOX (Wasmtime)
┌──────────────┐   ┌───────────────────────────────────────┐   ┌────────────────────────────┐
│ .kio source: │──▶│ check ─► report ─► lower ─► IR        │   │ program.wasm + runtime     │
│ records, fns,│   │   │ accept/reject         └─► codegen ─┼──▶│ (refcounts, Str, List,     │
│ cap params   │   │   ▼ errors back to agent    + Cranelift│   │ Map), as native code       │
└──────────────┘   │                                       │   │                            │
                   │ host functions: dir.read, http.get,   │◀──┼─ the only way out: imports │
                   │ send, trap; check every handle, path, │   │   from caps.wit            │
                   │ quota; write the audit log            │   └────────────────────────────┘
                   └───────────────────────────────────────┘
```

| Component | Trusted | Role |
|---|---|---|
| `.kio` source | No | Business logic. Capabilities are opaque values that can be passed and called, never created. |
| Checker | Host attack surface | Accepts or rejects the program against the capability table and emits the authority report. Runs in the host (decided 2026-11-06), once per run or once per server. Its correctness decides the report, not what the sandbox lets through. |
| Lowering and codegen | Host attack surface | Turn the checked program into an IR, then Wasm, linked with the runtime. A bug can give a wrong answer, not an escape: the sandbox and the host still enforce every grant. |
| Runtime | No more than the program | Refcounted values, strings, collections, `Json` and `HashMap` (one table source, lang/src/hmap.rs, shared with the interpreter), in the same module as the program. Small blocks come from size-class free lists over dlmalloc ([codegen.md](codegen.md) "How it is built" 18, 20). |
| Interpreter | Not shipped | Runs the IR natively in tests only: the reference compiled code must match (differential tests). |
| `caps.wit` | Yes | Declares every function that crosses the sandbox wall. Changing it is a security-review event. |
| Wasmtime | Yes | In-process sandbox. No ambient file, network, env or clock. Fuel, memory, stack and epoch limits. |
| Host functions | Yes | The only code that touches real resources. Each call validates the handle, its scope and quotas. |

The native parser, checker and compiler process untrusted source inside the host process, so they are part of the host's attack surface, bounded by budgets (a `match` work cap and a shared per-program cap, [open_questions](open_questions.md) #58; `kio_check` refuses over 1 MB, `MAX_SOURCE`; a `RUN_STACK` thread, `host/src/config.rs`). Everything runs in one OS process, the `kio` binary. The sandbox is a memory wall inside the process. For production, add OS-level isolation as well: a container or VM, plus seccomp.

## Crates

- `lang`: parser, checker, lowering to IR, interpreter. No I/O, no dependencies. All language tests run natively.
- `runtime`: compiled kio's runtime library, `no_std`, built to one core module (`compiled` world).
- `codegen`: IR to Wasm, appended to the runtime and wrapped as a component.
- `host`: the `kio` binary. Wasmtime, grants, limits, host functions, the audit log, `--listen`, `kio mcp` and its tools.
- `tools/capgen` generates the checker's capability table from `caps.wit`; `tools/kiogen` generates programs for differential tests; `bench/` holds the benchmarks.

## Files and who owns them

| File | Written by | Read by | When |
|---|---|---|---|
| `caps.wit` | you, by hand, rarely | build step | at build |
| capability table (Rust) | generated from `caps.wit` by `tools/capgen` (checked in, CI diffs it) | checker, in the host | at build |
| runtime and host Rust bindings | generated from `caps.wit` by wit-bindgen and Wasmtime's `bindgen!` | rustc | at build |
| `prog.kio` | the agent | checker, then compiler, in the host | every run |
| grants (`--dir name=path`) | the operator | host | every run |

Adding a method to `caps.wit` regenerates the capability table, the runtime's import stub and the host trait. The host no longer compiles until the method is implemented. The three cannot drift.

`caps.wit` is one file for the whole toolchain. It says what a `Dir` *can* do. A grant says which directory *this run* gets. The program says which roles it *needs*. Three layers, three owners.

## One run, step by step

```
kio run prog.kio --dir input=/srv/jobs/42/in --dir out=/srv/jobs/42/out
```

| Step | What happens | Where |
|---|---|---|
| 1 | Host reads the files, parses and checks them against the capability table. On reject it prints the diagnostics; nothing has run. | host, native |
| 2 | Host lowers the program to IR (a capability struct parameter becomes one parameter per field, a field read the field's local, a literal its fields: below the checker nothing knows the struct existed), generates its Wasm, appends it to the runtime and compiles the module to native code with Cranelift, in memory: native code is never loaded from disk (open_questions #75). The runtime's functions come compiled from the binary itself (host/src/runtime_cache.rs, C18 prototype), so Cranelift compiles the program's own | host, native |
| 3 | Host opens each granted directory with cap-std and builds the handle table `{0: input, 1: out}` | host, native |
| 3b | With `init` (L36, H58): the host compiles it as its own component, runs it once in its own instance under `kio run`'s default limits with the grants it names (its calls audited as `"req":0`), and keeps its `Ok` value encoded (`lang::init`'s text read back, then LIB14's encoding, at most 1 MB). An `Err`, a runtime error or a limit stops here: exit 1, nothing listens. Each run of `main` decodes the value from a host-only `Value` (`lang::prop::data_entry`: the runtime builds it from its descriptor, `rt_decode`, P18), so it starts from the runtime's pristine image as before | host, then the sandbox |
| 4 | Host binds each grant to the `main` parameter of the same name (host/src/grants.rs): a missing, unknown, repeated or mistyped grant is an error and no code runs | host, native |
| 5 | Host instantiates the module with fuel, memory, stack and epoch limits, binds its imports to the host functions, and calls `run([dir(0), dir(1)])`, the grants in parameter order | wall crossed, into the sandbox |
| 6 | Compiled `main` runs. On `input.read("invoices.csv")` it calls the import `dir.read(0, "invoices.csv")` | wall crossed, out of the sandbox |
| 7 | Host looks up handle 0, checks its kind, charges the call quota, checks the call is on `main`'s report line, resolves the path beneath the root, enforces the size limit, reads, returns bytes | host, native |
| 8 | Compiled code continues. Steps 6 and 7 repeat per capability call. A runtime error calls the `trap` import with its site; the host turns it into the error's message and span. | sandbox |
| 9 | `run` returns `main`'s value printed. The host prints the report to stderr (when `main` takes capabilities) and the value (nothing for `()` or `Ok(())`; `Err(e)` as `error: e` on stderr), sets the exit status and drops the handle table. | host |

`kio check prog.kio` is step 1 only. The MCP tool `kio_check` is the same. Under `--listen`, steps 1 to 3b run once at startup, before the socket listens; each request or WebSocket event runs steps 4 to 9 in a fresh instance. Every startup refusal that needs no open (H50: flags, the grants bound as in step 4, refused paths, under `--listen` the address bound) comes before the first `--fuel-profile`, `--kv`, `--db`, `--log` or `--audit` open, so such a run creates or changes no file. An open that fails is refused after the opens before it: their new files remain (open_questions #417), and no existing store or database has changed: each `--kv` and `--db` open first only opens, locks and reads, and the first write to an existing file (a store's header, cut tail or compaction, a database's switch to WAL) runs once every open has succeeded (H55; SQLite still rolls back a hot journal as it reads, #467). kio deletes no file at startup.

## The host

**Handle table.** A per-run vector of opened resources. The guest sees indices. An unknown index or a wrong kind is a denied call. Because the table holds only what was granted, guessing a different index gains nothing.

**Dir.** Opened once with cap-std at grant time. Only regular files are read, created, written or removed; anything else is `denied`. `create_dir` (H43) makes one directory: cap-std resolves the parent beneath the root and issues one `mkdirat`, which never follows a symlink at the last name, so there is no check before the act and an existing name of any kind (a symlink swapped in after the walk too) is `exists`. `list` returns regular files and directories only. `read_range` (H44) opens the file once and reads at most `len` bytes after one seek on that descriptor, so each call's bytes come from one file whatever happens to the name; `stat` is one `fstatat` following symlinks inside the root and exposes a regular file's size and inode only (no times, which would be a clock, no mode or owner). Between calls the program sees a writer's appends, truncations and rotations and keeps its own cursor (guide.md, Dir). `write` writes a temp file with an unpredictable name beside the target and renames it over, so readers never see a partial file. `append` (H34) opens with `O_APPEND` and issues one `write` per call, so the kernel places each call's bytes at the end whole and concurrent `--listen` requests never interleave within a call; a short write is `denied`, not retried (open_questions #289). A file with another hard link is `denied` to `append` (checked on the open file): `write` replaces by rename, but `append` changes the file in place, so a link could reach a file outside the grant (#207). `--audit` and `--log` refuse a file with another hard link for the same reason. Every path from the guest is resolved relative to that open directory, which refuses absolute paths, `..` above the root and symlinks that lead out. On Linux this is `openat2` with `RESOLVE_BENEATH`. `--dir name=path:ro` (H27) is enforced twice, as `:verify`: a program whose report shows `write`, `create`, `append`, `remove` or `create_dir` on the grant is refused at startup (`read_range` and `stat` read), and the host returns `denied` for any that arrives anyway. A writable `--dir` that contains the program's root file or a module file is refused (H28): the program could rewrite itself for the next run; a `:ro` dir is granted. Whether a file is inside a granted dir is decided by the identity (device, inode) of the directory opened for the grant, never by its path again, and a program file counts as inside every dir that holds a link of the symlink chain to it or a dir symlink it is reached through (H29). Each source file is opened once to read it, and startup refuses when the file a path names at the check is not the file read (H29b). The library (`Kio::run_files`, `Server`) makes the H27 and H28 refusals itself (`Kio::run_files`, `Server`; not `Interp`, the test oracle).

**Http.** A grant names one host (`--http`), or a fixed set of up to 256 origins (`--http t=a.example,b.example`, H57), and its methods (`--http-methods`; GET always, for every origin of the set). The host builds every URL itself from a granted origin and the program's path (on a set, the program names the origin in a URL; the host matches its scheme, host and port against the set and sends to the granted spelling), checks the method and headers before anything is sent (a method outside GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS, a header with a control character or one that frames the connection, such as `host`, `content-length` or `transfer-encoding`, is `invalid`), follows a redirect only for GET and HEAD and only to an origin of the grant, refuses IP-literal hosts unless explicitly granted, and pins DNS resolution per origin for the run. A pattern (`*.example`) is not a set: the operator lists every origin, so the audit header and `kio check --grants` can name what is reachable. `--http-header` is refused on a set (the key would go to every origin). Request bodies are capped at 8 MB, responses at 10 MB, a request at 10 s. A connection that fails (refused, reset before or during a response, DNS, TLS) is `unreachable`, while `denied` means outside the grant (H38): a program's retry logic can tell a peer that is down from a request the grant would never allow. `send_all` runs its requests on worker threads at once and returns them in list order; the audit log holds the method, path, status, byte counts and header names of each request, never a header value (H16, H16b, [open_questions](open_questions.md) #148-150). `--http-header` (S1) has the host add a header, read once at start from the environment or a file, to every request and redirect hop on the grant; the value lives only in the host (a `Secret` whose `Debug` is `<redacted>`), and a program header of the same name is `invalid`. Threat model: the program cannot read the key, but an origin that echoes request headers back hands it over in a response; such origins must not be granted. `http://` origins other than a loopback IP literal are refused, and so is a key file inside a granted `--dir`. The value is not zeroized in memory (a core dump holds it), as for the rest of the host's state. Under `--listen` every request's run gets its own handle on each `Http` grant, with its own pinned DNS answer. HTTP workers come from a pool of their own: a run holds at most 64 (`BATCH_MAX`; past it a call waits for the run's own to end, until its deadline), the process at most 1,024 (`MAX_HTTP_WORKERS`) or, serving, 64 per worker (`size_http_pool`), so a live run is never refused; past it a new request or batch is `timeout` at once, nothing sent, audited `busy`. File, store and database workers have their own pool (`MAX_WORKERS`, 256), so HTTP load never fails a `Dir` read (H19, #157-160).

**Kv.** `--kv name=:memory:` or a file: one store per grant, shared by every request; mutations go to an append-only log the host owns and locks, compacted when it grows ([open_questions](open_questions.md) #41-46). `--kv name=path:ro` is a reader: refused at startup to a program whose report shows a write on it, and any write that reaches the host stops the run. It takes no lock; before each `get`, `keys` and `scan` it applies the whole, checksummed records the writer appended since, and replays the file from the start when the path names a new inode (a compaction's rename) or the file shrank; a replay that finds the file corrupt is not repeated until the file changes (#119-122, #139). `scan` pages through a prefix's entries and `add` counts under the store's lock, storing decimal text (K2, #138).

**Rng, Clock, Log.** Time, randomness and a program log are grants like any other, so a run with none is deterministic and one with fixed values (`--rng r=seed:1`, `--clock now=fixed:..`) replays. `Rng`: the OS's bytes (`getrandom`), or ChaCha20 keyed by the seed with the request number as the stream (0 for `kio run`), so a seeded server replays only under the same request order; `int` is rejection sampling in the host, the same for both paths; the guest refuses a count over 65,536 or an empty range as a runtime error at the call, and the host refuses it again. `Clock`: `now_ms`, coarse by design, every call's value audited; `sleep_ms` (H36) waits in the host for 0 to 60,000 ms (the guest and the host both check the range, as `Rng`'s), never past the run's deadline: a longer wait sleeps until the deadline and stops the run as a timeout, so under `--listen` a sleep counts against the request and no sleep outlives a run. A `fixed:` clock does not wait: the run's handle moves forward by `ms`, so a backoff is tested with one clock. `Log`: one file opened once per process to append (`O_APPEND`, `O_NOFOLLOW`), one write per line under a lock, every control character escaped, 64 KB a line and 1 MB a run; its path is refused under the audit log's rules (not a store, not inside a granted dir, not another log's file). The audit log records each call's count, range, value or byte length, never a drawn value or a line (#140-144).

**Hmac.** `--hmac name=env:VAR|file:PATH[:verify]` (H22): HMAC-SHA256 in the host (RFC 2104 over lang/src/digest.rs's SHA-256, no new dependency; RFC 4231 vectors), under a key read once at start by the same code and rules as `--http-header` (`read_secret`: a regular file, a bounded read, not inside a granted `--dir`, not the audit or a log file; empty refused) and kept in a `Secret`, so it never reaches the program, an error, the audit log or Debug output. `verify` recomputes the MAC and compares with `ct_eq` (constant time for equal lengths; another length is `false` at once, which reveals only the length). `:verify` is enforced twice: a program whose report shows `sign` on the grant is refused at startup, and the host returns `denied` for a `sign` that arrives anyway. A key file with other hard links is refused (S1 too): one could be inside a granted `--dir`. The message's bytes count toward `--io`. The audit log has the method, the message length and the result (`true`/`false`, `denied`), never a MAC. A program that holds the `Hmac` can still sign anything (an oracle); `:verify` is the grant for a receiver (#177-179).

**Secret.** `--secret name=env:VAR|file:PATH` (H33): a value read once at start by `--hmac`'s code and rules (`secret`, `read_secret`), kept in a `Secret` (Debug `<redacted>`), with one method, `matches(presented) -> bool`, compared with `ct_eq` in the host. Nothing in caps.wit returns the value or anything derived from it, so the program cannot read, log, send or hash it; the audit line has the method, the result and the presented length (`bytes`), not the presented string. A program that holds the `Secret` is still an oracle for guesses, one call each, counted by `--calls` and `--io`.

**Value.** `--value name=TEXT` (H35): a run-time value for `main` (a threshold, a date, a mode), with one method, `get() -> string`. The host keeps it as given (UTF-8, at most 4 KB, no control characters, else refused at start) and shows it in the audit header, `kio check --grants` and the review page's grants line, escaped as that line escapes every grant (ASCII only, `\` doubled), so a reviewer reads the value the run had and no character passes for another. A program that reads a setting from a `:ro` `Dir` instead reads a directory the reviewer must open; a `Value` is one string on the command line. Not for a token: a `Secret` is compared and never read.

**Db.** `--db name=path`, `path:ro` or `:memory:`: one SQLite connection per grant (the bundled SQLite via `rusqlite`), shared by every request behind a mutex. The SQL is the program's and SQLite runs on the host outside Wasm fuel, so the connection is fenced (host/src/db.rs): an authorizer refuses `ATTACH`, `DETACH`, transactions and savepoints (only `transaction` opens one), every `PRAGMA` but a few reads, `load_extension`, and on `:ro` every write; `SQLITE_DBCONFIG_DEFENSIVE`, no trusted schema, no attached databases (`SQLITE_LIMIT_ATTACHED` 0, which also closes `VACUUM INTO`), SQLite's limits lowered (1 MB of SQL, 8 MB values, 4,096 parameters), a progress handler, every 1,000 VDBE ops (`PROGRESS_OPS`), that interrupts a statement at the run's deadline, a process-wide hard heap limit (256 MB) over the in-memory temp store, and a 2 s busy timeout, for another process's lock and for the shared connection alike (the progress handler only runs between VDBE steps, so `instr`, `replace`, `LIKE` and `GLOB` are replaced by ports that check the deadline every 64 KB scanned, `register_scans`, `SCAN_CHECK`; a call waits for the shared connection at most the busy timeout, then gets `Busy`). No SQL reads the clock or randomness (H49): `random`, `randomblob` and `CURRENT_*` are refused by the authorizer and replaced by refusals, the date functions by ones that refuse "now" and the time zone and call SQLite's own on a private connection (`register_pure`), connections open on a VFS whose clock fails, and SQLite's PRNG is seeded before every statement from a per-grant counter (a stream per statement, the same on every run). Results are capped at 10,000 rows and 8 MB; parameter and result bytes are charged to `--io`. `query` runs only a statement `sqlite3_stmt_readonly` reports read-only, checked after preparing and before anything runs, so the report tells reads from writes (H37; `exec_rows` and `transaction_rows` are the writes that return rows, `INSERT .. RETURNING`). A `:ro` grant is refused to a program whose report shows `exec`, `exec_rows`, `transaction` or `transaction_rows` on it, and the host stops any of them that arrives. Path rules as a `Kv` file (not a symlink, not inside a granted dir, not another store's or log's file; SQLite's `-wal`, `-shm` and `-journal` count as the database's). The audit log records the SQL (cut at 256 characters), the parameter count, rows or rows changed and bytes, never a parameter value (#151-155).

**Audit under `--listen`.** One log per server: the header (grants with their kinds, limits) once at startup, then each request's call lines and trailer, every line starting with `"req":N` (numbered as runs start) then, for an HTTP request, `"peer":"<client IP>"` (H64) or, for a WebSocket event, `"conn":N`. The log therefore holds client addresses, personal data in many jurisdictions; it is append-only, and its retention and rotation are the operator's. Each line is one write under a lock, so concurrent requests never interleave mid-line (#123). A trailer of a run that sent a response has `"after_send":N`, the calls made after it (#147).

**Serving.** `--listen` binds `Incoming`/`Outgoing` (HTTP) or `WsMessage`/`WsSend` (WebSockets) to `main`'s parameters by type, whatever their names. On a loopback bind a request's `Host` must be `localhost`, `127.0.0.1`, `[::1]` or a `--host` name (DNS rebinding); a WebSocket upgrade from a browser needs a same-host `Origin` or `--ws-origin`. `Incoming.peer()` is the accepted socket's IP as the host saw it, never a header (H64). The upgrade request's target and headers are kept for the connection's life and read by every event through `WsMessage.target`/`header` (WS1b). `Outgoing.send` hands the response to the client at once; `main` runs on in the same sandbox, under the request's limits and holding its worker, and a failure after the send reaches only stderr and the audit log (H18, #146). `WsSend` frames are written after the run. Hyper and Tokio read and write the sockets; a run goes straight to one of the server's own threads (`RUN_STACK`, at most one per worker, started as needed and kept), never onto a Tokio thread, so a handler that spins until its deadline holds only its worker (H41, #350).

**Limits.** Wasmtime fuel bounds instructions. Epoch interruption bounds wall-clock, because fuel does not tick while a host call waits on a slow server. Each host call also has its own timeout and the run has a host-call count and total I/O byte budget.

**Tests and review.** `kio test` compiles each test as an entry and runs it in a fresh sandbox through `kio run`'s own checks, with throwaway grants (a temporary `Dir`, `:memory:` stores, a fixed clock, a seeded `Rng`) or a test grants file. Its runs share one engine with Cranelift's incremental cache in memory (T5), so a run compiles only the functions no earlier run did; a property is compiled once, its cases' values decoded from a host-only grant (LIB14); each run still gets its own store, instance and grants, and runs that cannot see each other's effects go on up to 16 threads (LIB11). An `Http` there may be a fake, answered by the host from a file behind the same method, header and path checks, so nothing is sent. A function's contract clauses are compiled into these builds and erased from `kio run`'s, `--listen`'s and `kio mcp`'s unless `kio run --contracts` (C30, H73). `kio review` runs both sides' tests under those test grants, never `main`'s, and refuses test grants that would carry OLD's writes into NEW's or reach NEW's own source files. Its mutants are NEW's text with one edit, built in memory from the bytes it hashed, checked like any program and run as tests; nothing is written to NEW's tree.

**MCP tools.** `kio mcp --tools tools.json` (H59) serves the operator's programs to an agent. The trust boundary is `kio run`'s: everything a tool can reach is in tools.json and the grants file it names, both the operator's, read and bound once at startup, none writable by any tool's grants (the authority `tools/list` shows is the checker's); a call carries only a tool name and its arguments. The arguments are data: compact JSON (every control character escaped), at most 1 MiB, granted to the one `Value` parameter tools.json names, host-only (no flag gives one that large), read and audited as a `--value` is. Each call takes `kio run --grants`'s own path (every refusal, the grants opened afresh, a fresh store and instance, the grants file's limits), on an engine kept per tool with `main` compiled once (`Kio::keep_compiled`, keyed by the files' text). `kio_check` stays outside any sandbox and reads nothing from disk: `kio.deps` and the files it pins come in the call, and a grants file's text is bound by name and type only.

## Limits

Defaults per run, or per request or WebSocket event under `--listen` (fuel 10 million, 64 MB, 5 s, 1,000 calls: `Limits::web`); each can be overridden by a `kio run` flag. A server also bounds slow clients: each connection lives at most 60 s, keep-alive requests included (until it becomes a WebSocket, or to the hand-off of a response written in pieces: that body drains under its own deadline, 10 s between the pieces the client takes (`DRAIN_IDLE`) and all of it by hand-off + 10 s + its size at 256 KB/s (`MIN_DRAIN_RATE`), and the connection closes after it; H75), headers within 10 s, a keep-alive connection with no request for 30 s closed (`IDLE`), the body within 10 s more (up to `--body-mb`, 1 MB by default; from 1 MB and a byte it is spooled to an unlinked file in the system temp directory, so the process holds about 1 MB of it; every spool together under `(workers + queued) x --body-mb`, past which a request is 503: H74; a response written in pieces spools past 1 MB under `--io` and a second budget of the same size for responses, so a draining response never takes a body's room, and the host answers 503 itself when it would pass: H75), headers to about 64 KB (hyper checks after each read, so one large read can reach about 114 KB), 1,000 connections, two runs alive per connection (one answering, one still working after its response: #156), 100 requests queued. A WebSocket closes on a message over 1 MB (1009), over 64 KB of events waiting (1008), 5 minutes without a frame (1000), or a failed run (1011); its sends are written after each run, within 10 s. Exceeding one stops the run with an error naming the limit.

| Limit | Default | Flag | Bounds |
|---|---|---|---|
| Fuel | 10 billion | `--fuel` | Wasm instructions, so infinite loops end; a typical program uses under 5 million |
| Memory | 256 MB | `--memory` (MB) | guest linear memory |
| Wasm stack | 2 MB | `--stack` (KB, at most 8 MB) | recursion: about 43,000 calls of a small function (87,000 of one whose only recursion is itself, inlined into itself once: C8c3), 21,000 through a loop |
| Wall clock | 10 s | `--timeout` | slow hosts and long runs |
| Host calls | 10,000 | `--calls` | capability calls (1,000 per request under `--listen`); at most 256 timed-out file, store or database calls may still be finishing at once, process-wide (`MAX_WORKERS`; HTTP has its own pool, above) |
| I/O | 100 MB total, 10 MB per read | `--io` | bytes read and written |

## Where the checker runs

Decided 2026-11-06, done in C5: in the host. The host already holds every grant and enforces every limit, so a second check inside the sandbox adds no safety, and checking there cost the sandbox's memory and fuel on every request (open_questions #33). The sandbox receives compiled code only. Adversarial source is then parsed outside the sandbox, so the front end must never panic or recurse without bound: the host runs it on a large stack, and the program generator (compiler C6) fuzzes it.

The host never relies on the checker for safety. The handle table and host functions enforce every guarantee on their own. The checker exists for early, readable rejection and for the authority report.

## Where state lives

| Lifetime | Where | How a program reaches it |
|---|---|---|
| One run or request | guest memory | `let mut`, `List`, `Map`: the language |
| The server's life, computed once | host memory, the value encoded | `init`'s `Ok` value (L36): `main`'s parameter, the same immutable value in every request; recomputed at restart |
| Across requests, or across messages on one connection | host memory | `Kv` granted `--kv name=:memory:`: one map per grant, shared by every request (K1); `Db` granted `--db name=:memory:` (H17) |
| Across restarts | a file, a directory or another service | `Kv` granted `--kv name=path` (an append-only log the host owns and locks; other processes may read it with `path:ro`), `Db` granted `--db name=path` (a SQLite file; `path:ro` for a reader), `Dir` (flat files), or a network capability |

Only the first is in the language. Every other tier is a capability: named in `main`, granted by the operator, enforced and logged by the host, like any other I/O. A fresh sandbox per request is what makes the second tier necessary; other languages keep it in process globals, which kio does not have.

## Memory model

Value semantics without a garbage collector or lifetimes. The interpreter is the reference: later optimizations, and the compiler, must not change what a program observes; the tests that pin copy behavior and the differential harness are what make them safe.

| Step | Change | Observable behavior |
|---|---|---|
| v0 | every assignment, argument and container read clones | reference |
| copy on write (done) | values share storage with a reference count; any write to shared storage, including `x.f = v` and `xs[i] = v`, copies it first | unchanged |
| last-use moves, borrowed parameters (done, C8b2, C8b4) | a variable's last use moves its storage instead of sharing it; a callee that only reads a parameter borrows it | unchanged |
| `&mut` parameters | a callee changes the caller's value; shared storage is still copied first | new feature |

No stored references and no shared mutable objects means no cycles, so reference counting never leaks. Compiled code uses the same model: the runtime holds the counts, codegen inserts the increments and decrements ([codegen.md](codegen.md), Ownership), and every differential test checks that no object is left alive.

`&mut` rules:
- **No escape.** Parameters only: never stored, returned or put in a container. It cannot outlive the call.
- **No overlap.** First version: an `&mut` argument is a whole local or a forwarded `&mut` parameter, and all arguments in one call have distinct roots. Field and index arguments (`&mut xs[i]`) wait until overlap checking is defined.

Linked structures use indexes into a `List`. Copies stay implicit, as in Swift's value types. Hylo's explicit-copy default is not adopted, because switching later would change existing programs.

Lowering turns a checked `Program` into `ir::Module`, with every name resolved to an index; the interpreter and the compiler both run it.

## Open questions

- **Attenuation.** `dir.sub("invoices")` would let `main` hand a helper less than it has. It conflicts with "caps are parameters only" because it returns a cap. Options: allow it only in argument position, or make the host mint sub-handles. Deferred to v1.
- **Relaxing second-class caps.** Storing caps in records would need flow analysis in the checker. Not until there is a program that needs it.
- **Grant format.** CLI flags, or the same flags one per line in a grants file (`--grants`, P4; guide.md "Grants file").
