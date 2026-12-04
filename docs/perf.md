# Performance

Server and startup numbers. Compute benchmarks against Rust and Python, and the latest HTTP figure (73,800 req/s with keep-alive after C8b4, kio-web hello), are in [roadmap.md](roadmap.md) "Speed today".

## Compiled (C5, 2026-11-09)

Since C5 `kio run` and `--listen` run compiled code. Measured on an Apple Silicon Mac (16 cores), release builds, before (3f82d33, the interpreter guest) and after back to back, two rounds each, with another agent's build using most cores (load average 13-15): treat differences under 2x as approximate. Server: `kio run examples/serve/app.kio --listen`, `GET /hello/kio` (route and JSON), 20,000 requests per `ab` run, zero failed.

| | before (interpreter guest) | after (compiled) |
|---|---|---|
| `kio run` hello, wall | 5 ms | 29-31 ms (S3: every run compiles; no cache) |
| `kio run` primer (invoices.kio), wall | 6 ms | 30-38 ms |
| `kio check` primer | 5-9 ms | 3-8 ms |
| `--listen` startup to listening | 0.93-0.96 s | 0.16-0.18 s |
| idle `--listen` RSS after one request | 66-67 MB | 28-29 MB |
| `Server::handle` median (p99), serve example | 168-172 µs (450-620 µs) | 32 µs (39-81 µs) |
| `ab -c 12`, no keep-alive | 15,200-17,600 req/s, p99 7-10 ms | 17,800-20,200 req/s, p99 6-10 ms |
| `ab -c 12 -k` | 26,700-26,900 req/s, p99 2-3 ms | 43,000-53,400 req/s, p99 1-2 ms |
| fuel, one serve request | 1.79 M | 0.13 M |
| release binary | 34.5 MB | 24.3 MB |

- Every `kio run` compiles the runtime and program with Cranelift (about 25 ms). C5 to S3 cached the native code in `~/.cache/kio` (8 ms runs); S3 removed it, since loaded native code runs as the host and a program could plant it (open_questions #75).
- `--listen` compiles once on one thread: a parallel compile starts in about 30 ms but leaves about 20 MB more resident on macOS (W13d). On a quiet machine, before this change: startup 27 ms, idle RSS 49 MB, `ab -k` 60,600 req/s, no keep-alive 21,400 req/s.
- Without keep-alive the ceiling is still opening a TCP connection per request; with keep-alive, a request costs about 0.2 ms in all.
- The instance pool holds at least one instance per worker, its limits counted from the component (open_questions #135). Before, it counted core instances as if a component had one (it has three), so keep-alive clients past 21 got 503s (`ab -k -n 3000`, 16 cores: c=32 29 failed, c=64 416; with `--audit` 2,444 and 2,422); now 0 at c=32 and c=64, with or without `--audit`, RSS unchanged.
- Fuel defaults: 10 billion per `kio run` (a few seconds of compiled compute; fib(35) uses 1.1 billion), 10 million per request: see open_questions #76.
- `cargo test --release --test serve -- --nocapture` prints the `Server::handle` median; `cargo test --release --test idle_rss -- --nocapture` prints idle RSS.

## `--listen` request cost (C17, 2026-11-19)

Apple M3 Max, release, load 22-36 from other agents' builds. Five interleaved rounds; each runs every build on both workloads: 30,000 `ab -k -c 12` requests after 3,000 to warm up, server CPU time from `ps` (getrusage) over the 30,000. Hello is kio-web's `GET /hello/kio`; JSON is the speed plan's `POST /bookings` (parse, validate four fields, 201 with JSON). Best (mean) of five.

The absolute figures below depend on load: CPU a request falls as load rises on macOS (C23, 2026-11-20: at load 6-7 the C17 binary measures 135 µs for JSON, main 135, Rust 14.7; with 24 CPU hogs main measures 68). Compare builds only within interleaved rounds, and quote the in-process probe at 1 thread (JSON 30 µs) as the load-independent figure.

| Build | hello CPU a request | JSON CPU a request | hello req/s | JSON req/s |
|---|---|---|---|---|
| before (main, e0410e4) | 120 µs (131) | 139 µs (147) | 45.9 k | 40.9 k |
| `table_keep_resident` only | 112 (124) | 126 (134) | 50.1 k | 46.7 k |
| heap change only | 91 (96) | 84 (92) | 56.0 k | 56.8 k |
| C17 (both) | 82 (90) | 84 (88) | 52.4 k | 49.2 k |

- A request's peak memory: hello 1.9 MB to 1.25 MB, JSON 2.1 to 1.25 MB, the initial memory: neither grows it. 64 KB chunks put a fresh chunk per size class past the initial memory; with 8 KB chunks and 128 KB of free initial heap (`--initial-heap`) both fit.
- macOS: Wasmtime resets a slot's memory by mapping fresh zero pages over it whatever `linear_memory_keep_resident` says (the option is Linux-only), so the memory option does nothing here; the speed plan's -30% from it was `table_keep_resident`, set in the same scratch build. Less memory touched is what saves the `mmap` at drop and the page faults.
- Idle RSS of the JSON server (`ps`, 2 s after the last request; two runs each): after one request 39-41 MB before and after; after 20 k requests at `-c 12` 42-45 MB both; then 20 k at `-c 64` 48-51 MB both. On Linux each slot a burst used keeps up to the initial memory resident (1.25 MB; slots used are at most the 2-per-core workers), so up to about 40 MB more on 16 cores: measured with the Linux numbers.
- A handler whose first allocation is over about 150 KB forfeits the donated 128 KB (dlmalloc's `try_donate_preexisting` is one-shot) and grows memory at once, as before C17; no safety impact.
- Linux, measured (C24, 4 vCPU runner): memory reset (`reset_with_pagemap`, copying the dirty pages of the kept 1.25 MB back) is 32 µs of a 160-165 µs request and instantiation 26-29 µs; peak RSS 51-53 MB. Tuning both is C28 (#322, #323).

## Regression gate

The baseline is CI's (Linux x86_64, the Rust pinned in rust-toolchain.toml: the runtime is compiled by it, so another Rust changes fuel). Fuel counts the program's work from `run` on, not Wasmtime's memory initialization (free on Linux, a page-padded copy elsewhere; #268), so the same Rust gives the same numbers on every OS.

CI's `perf` job runs `bench/gate.py` on every push and pull request: each `bench/kio` program once (the empty program is the `startup` row), with run.py's inputs and limits, compared with `bench/baseline.json`. Two rows have no Rust or Python twin and are gated only (bench/gate.py `ROWS`): `chars`, a 100-character `chars()` loop, and `map_insert`, 1,000 inserts of new `Str` keys (P9). Compiled `for c in s.chars()` builds no list: 53 fuel a character over 100 ASCII characters, 51 over 1,000 (startup subtracted; a byte loop about 29).

| Gated | Fails when |
|---|---|
| fuel (`used.fuel`, counted exactly, so load-free) | grows over 2% |
| peak memory (`used.peak_memory`) | grows over 2% |
| the printed number | differs at all (never waived) |
| the row set | a row is missing from the baseline or from the run |
| the fuel model (`used.fuel_model`, H40) | differs from the baseline's, or the baseline has none: refused before any row runs, with the update command as the hint |

Time (`ms`) is printed, not gated: runners are noisy. A row shrinking over 2% prints a note, and so does a baseline from another Wasmtime version (its cost table may move fuel; the engine hash is printed, not compared, since it differs per target and fuel does not).

- Update: `python3 bench/gen_data.py && python3 bench/gate.py --update`, then commit `bench/baseline.json` (it records the `kio --version` it came from, its `fuel_model`, `wasmtime` and `engine`).
- Waive: name the rows in the commit message (a push's head commit; a pull request's title or body): `perf-ok: fib, tree` or `perf-ok: all`. Then update the baseline, or the next push fails again.
- Locally: `python3 bench/gate.py [--kio PATH] [--message TEXT] [--baseline PATH]`; about 1.5 s on an Apple Silicon Mac after the release build.

## Apps

CI's `perf-apps` job runs `bench/apps/run.py` on every push and pull request (REL7, open_questions 948): kio-web's board, shortlinks and filedrop, at the commit `bench/apps/baseline.json` names, each under `kio run --listen 127.0.0.1:0 --audit` with `--rng rng=seed:1`, `--clock clock=fixed:2026-11-09T12:00:00Z`, fresh stores and the app's own server.grants otherwise; a fixed script of requests sent one at a time (board's conf with `post_burst = 21`, so the 22nd post or edit is the 429); each row's fuel and peak memory read from its request's audit `end` line. Two runs agree to the unit. Rows, status and the gate as gate.py's above (2%, `perf-ok: board/reply` or `perf-ok: all`, the fuel model refused when it differs); the status is never waived. About 4 s after the release build.

Baseline (kio 0.1.31 at 09b51f7, kio-web dd74cca, fuel model 1, Wasmtime 50.0.1):

| Row | Status | Fuel | Peak memory |
|---|---|---|---|
| board/login_form | 200 | 732,109 | 1.31 MB |
| board/login | 303 | 902,409 | 1.31 MB |
| board/index | 200 | 819,295 | 1.31 MB |
| board/post | 303 | 933,259 | 1.31 MB |
| board/reply | 303 | 909,146 | 1.31 MB |
| board/thread | 200 | 2,131,341 | 1.38 MB |
| board/edit | 303 | 879,185 | 1.31 MB |
| board/delete | 303 | 837,788 | 1.31 MB |
| board/429 | 429 | 866,451 | 1.31 MB |
| shortlinks/create | 201 | 543,876 | 1.25 MB |
| shortlinks/redirect | 301 | 174,125 | 1.25 MB |
| shortlinks/stats | 200 | 197,743 | 1.25 MB |
| shortlinks/404 | 404 | 168,625 | 1.25 MB |
| shortlinks/refused_token | 401 | 172,741 | 1.25 MB |
| filedrop/upload_100k | 201 | 9,242,411 | 1.75 MB |
| filedrop/upload_2m | 201 | 172,410,156 | 2.31 MB |
| filedrop/download_100k | 200 | 258,627 | 1.38 MB |
| filedrop/download_2m | 200 | 260,470 | 2.31 MB |
| filedrop/list | 200 | 268,700 | 1.25 MB |
| filedrop/delete | 204 | 242,469 | 1.25 MB |

Setup requests are sent and not rows: filedrop's login, board's posts 3-20 (the thread page shows 20). Upload 100 KB is a multipart form, 2 MB a `PUT` (a form is at most 1 MB); both hash the bytes (about 86 fuel a byte).

- Update: `python3 bench/apps/run.py --update` (the baseline's kio-web commit; `--rev REV` moves it), then commit `bench/apps/baseline.json`.
- Locally: `python3 bench/apps/run.py [--kio PATH] [--kio-web PATH] [--message TEXT]`; `--kio-web` defaults to `$KIO_WEB`, else `../kio-web`.

## Per release

The release workflow's `load` job runs `bench/apps/load.py` at each `v*` tag and on `workflow_dispatch` (REL8, open_questions 948, 987, 988): requests a second and p99 of kio-web's board, shortlinks and filedrop under the candidate (the tag's Linux build) and the previous release (downloaded, its archive checked against its `.sha256` before it runs), on one ubuntu-latest runner. Per app a read and a write route (board index and reply, shortlinks redirect and create, filedrop download and upload of 100 KB), each at `oha -c 12` and `-c 64`: a fresh server, 3 s of warm-up, 20 s measured. Five rounds; within a round the two kios alternate on every measurement, the first swapped each round. kio-web is at the previous release's commit, on the system clock with the apps' rate limits opened (100,000 a second). Startup to listening, idle RSS and RSS after load are reported, not gated.

| Gated (medians of 5 rounds, per row) | Regression (exit 1) when |
|---|---|
| req/s | under 0.90x the previous release's |
| p99 | over 1.25x the previous release's |
| 429/503 (the apps' answer when a store is contended) | over 5% of one of the new kio's runs |
| statuses | anything but the route's status, 429 or 503: the gate stops, exit 2 |

A row counts only when the previous release itself was steady on it: its 5 rounds within 1.25x max/min in req/s and 1.5x in p99, and none of its runs over 5% 429/503. Otherwise the row is unsteady and, without a regression on a steady row, the run is **inconclusive** (exit 3): the runner was too noisy, re-run it (open_questions 1028). REL8's quiet run reached 1.12x and 1.13x; three noisy runs on 2026-12-04 reached 2.36x and 3.54x, failing rows no steady kio would. `bench/apps/load.py --self-test` classifies those four runs (bench/apps/load-samples.json).

- The report is the job summary and the `load` artifact (`load.md`, every sample in `load.json`).
- Locally: `python3 bench/apps/load.py --old v0.1.30 --new v0.1.31 --oha "$(tools/install-oha.sh)"` (a path for either; `--old previous`; `--rounds`, `--duration`, `--apps` for a quick look). About 50 minutes for the whole run. On a loaded machine p99 moves by 2x between two runs of one binary: compare only on an idle runner.
- Dispatch: `gh workflow run release.yml --ref BRANCH -f old=v0.1.30 -f new=v0.1.31` (both default: this run's build against the release below its version).

### v0.1.31 against v0.1.30

CI, release.yml `load` job (run 47347626468, 2026-12-04, ubuntu-latest): no row near the gate; startup and memory unchanged.

Old: kio 0.1.30 (a858f53) (v0.1.30); new: kio 0.1.31 (a60cd5a) (v0.1.31); kio-web dd8b3725ae89; Linux x86_64, 4 CPUs; 5 rounds, oha 1.17.0, 3 s warm-up, 20 s measured; medians.

| Row | c | req/s old | req/s new | ratio | p99 old | p99 new | ratio |
|---|---|---|---|---|---|---|---|
| board/index | 12 | 1,015 | 1,004 | 0.99x | 19.62 ms | 19.90 ms | 1.01x |
| board/index | 64 | 1,017 | 1,009 | 0.99x | 71.39 ms | 72.29 ms | 1.01x |
| board/reply | 12 | 799 | 805 | 1.01x | 22.53 ms | 22.69 ms | 1.01x |
| board/reply | 64 | 798 | 801 | 1.00x | 96.24 ms | 89.57 ms | 0.93x |
| shortlinks/redirect | 12 | 1,226 | 1,221 | 1.00x | 14.58 ms | 14.92 ms | 1.02x |
| shortlinks/redirect | 64 | 1,233 | 1,250 | 1.01x | 59.15 ms | 58.53 ms | 0.99x |
| shortlinks/create | 12 | 1,099 | 1,069 | 0.97x | 18.08 ms | 18.42 ms | 1.02x |
| shortlinks/create | 64 | 1,097 | 1,089 | 0.99x | 66.87 ms | 71.43 ms | 1.07x |
| filedrop/download_100k | 12 | 794 | 778 | 0.98x | 22.68 ms | 23.53 ms | 1.04x |
| filedrop/download_100k | 64 | 793 | 796 | 1.00x | 89.27 ms | 88.88 ms | 1.00x |
| filedrop/upload_100k | 12 | 584 | 589 | 1.01x | 30.85 ms | 30.02 ms | 0.97x |
| filedrop/upload_100k | 64 | 671 | 673 | 1.00x | 118.70 ms | 105.23 ms | 0.89x |

| App | startup old | startup new | idle RSS old | idle RSS new | RSS after load old | RSS after load new |
|---|---|---|---|---|---|---|
| board | 2675 ms | 2700 ms | 58.3 MB | 59.6 MB | 68.3 MB | 69.7 MB |
| shortlinks | 1774 ms | 1783 ms | 44.8 MB | 46.2 MB | 55.4 MB | 56.7 MB |
| filedrop | 1697 ms | 1711 ms | 45.8 MB | 47.1 MB | 55.9 MB | 57.3 MB |

## Interpreter guest (until C5)

History: the guest, wizer and the pre-initialized checked program no longer exist (C5).

Measured 2026-11-05 with ApacheBench on an Apple Silicon Mac, 12 cores, 32 GB, `kio` built in release. Server: `kio run examples/serve/app.kio --listen`, the kio-web example (route match and JSON, or a 2.7 KB file through a `Dir` grant). 20,000 requests per run, keep-alive off, zero failed requests in every run.

| Concurrency | Route + JSON (req/s) | Mean | p99 |
|---|---|---|---|
| 1 | 1,590 | 0.63 ms | 1 ms |
| 12 | 6,210 | 1.9 ms | 2 ms |
| 64 | 6,070 | 11 ms | 19 ms |

With keep-alive (`ab -k`) at concurrency 12: 24,100 req/s, p99 1 ms. So without keep-alive the ceiling is opening a TCP connection per request, not kio.

File serving at concurrency 12 (before W13b): 5,880 req/s, p99 2 ms. Host memory stayed at about 14 MB before W13b. Idle `--listen` RSS (macOS, `ps`, after the first request): about 11 MB at 2866620, 91-100 MB from W13b (footprint dirty 87 MB), about 53 MB after W13d (dirty 43 MB). Cause: startup allocates and frees about 90 MB (wizer's run on a parallel, optimizing Cranelift compile, then the in-process `precompile_component`), and macOS malloc keeps those freed pages resident and dirty (`vmmap`: MALLOC_SMALL (empty) 53 MB; `malloc_zone_pressure_relief`, a dropped engine, a thread that exits and `mi_collect` do not return them; a C test shows the same allocator keeps them only for this allocation pattern). Fix: do not allocate it. The wizer run uses an unoptimized single-pass engine (it only runs `init`; the output is recompiled) and both compiles are single-threaded on throwaway engines. Startup to listening goes from about 0.18 s to 0.61 s (single-threaded compile). The remaining ~40 MB over the old 11 is the one single-thread compile's peak. `cargo test --release --test idle_rss -- --nocapture` prints idle RSS.

Each request gets a fresh sandbox. The program is checked once at startup (W13b): the guest is pre-initialized with the checked program, so `Server::handle` takes a median of 175 µs on the serve example (500 µs when each request re-checked), at the cost of about 150 ms more startup. Throughput levels off at the core count, as expected for synchronous handlers run on a worker pool; extra concurrency only queues.

What this implies:
- The per-request sandbox is not the bottleneck at these rates; a fresh, isolated instance per request costs well under a millisecond.
- The next win is per-request work inside the guest. P2 (copy-on-write) and P3 (lowering; the interpreter on the IR is 3x faster) are done; the compiler replaced the interpreter at C5. Compute benchmarks against Rust and Python: docs/roadmap.md.
