# Proposal: a dependable release line (REL3-REL10)

Roadmap order 6. Upgrade tests are done (REL1, REL2). This plans the rest: what kio promises across releases, a release anyone can rebuild and a deployment anyone can verify, performance numbers a deployer can rely on, and releases that publish themselves. Read 2026-12-04 at 2fc3823 (v0.1.31). Tasks: product-todo.md REL3-REL10. Doors: open_questions 943-949.

Status (2026-12-04): REL3-REL8 and REL10 done (results in product-todo.md); REL9 built and in v0.1.32, done when v0.1.32's release run publishes it (its first run left a draft: `load` inconclusive; re-run in progress). Sections below are the plan as written; the 52 breaks counted in section 1 include Unreleased's one (H91), so 51 in the releases.

## 1. Compatibility

### What broke, 0.1.6 to 0.1.31

Counted from upgrading.md's Breaking lines (bold items before 0.1.18), one per cause. Fuel moves are listed there but never counted as breaks.

| Surface | Breaks | Releases | Shape |
|---|---|---|---|
| Language and built-ins | 8 | 0.1.9, .12, .14 (2), .15 (2), .18, .30 | 4 refused at check (root `fn init`, `mod tests` calls, a `Db.query` write literal, a type named `Sha256`); 4 silent (`Json` key order, `parse_iso_utc`, two property-input changes) |
| Capability behaviour (caps.wit, host) | 6 | 0.1.6 (2), .14, .20, .21, .22 | caps.wit itself broke once (`HttpErr::Unreachable`, 0.1.6), its 6 later changes additive; the rest: `Db.query` writes, SQL clock functions, fake-file `base64:`, Rust `kio_host::Request`, `Dir.create` on FAT |
| CLI flags | 0 | | none removed or renamed in 26 releases; about 10 added |
| Exit codes | 4 | 0.1.7, .12, .30, .31 | all `kio check --base` / `kio review` gaining an exit 3 or 1 cause |
| Text output and diagnostics | 10 | 0.1.10, .14, .20 (3), .30 (3), .31 (2) | a page's lines, a message's wording, stderr warnings |
| `--json` | 6 | 0.1.29, .30 (2), .31 (2), Unreleased | 1 key changed type; 4 changed values (names, enum strings); 1 only for a script comparing the whole key set |
| Audit lines | 3 | 0.1.21, .30 (2) | all keys added at the end; broke only readers matching a whole line or its last key, none reading by key |
| libs/ APIs and output | 15 | 0.1.15 to 0.1.31 (10 releases) | 8 APIs (a signature, an enum variant, a struct field, a new dependency), 4 behaviour or messages, 3 Markdown output; each bites only on re-vendoring (`kio.deps` pins by sha256) |
| **All** | **52** | 19 of 26 releases (Unreleased's 1 included in 52) | 7 releases broke nothing (0.1.8, .11, .13, .16, .17, .23, .25) |

The surfaces that scripts and operators depend on most (flags, caps.wit, audit keys) were the most stable without any promise; the churn is in text pages, `--json` values and libraries.

### The promise (recommended; door 943)

Written as a short section at the top of upgrading.md, enforced by REL3 and REL4.

| Surface | 0.1.x (now) | From 0.2 |
|---|---|---|
| CLI flags, grants-file lines | never removed or renamed without one release of a warning naming the replacement; meaning of a flag kept (execution-guarantee changes stay the maintainer's) | same |
| caps.wit | additive; a new error variant is a break and needs a Breaking line | additive only within 0.2.x |
| Language | a break needs a Breaking line with a grep; a program that checked and now behaves differently without a check error says how it shows (audit `result`, `Err`, output) | breaks only in 0.3; silent ones need a release of a checker warning first |
| `--json` (run, check, test, review) | keys only added; a key removed, renamed or retyped needs a one-release window (old and new both present) | same; readers read by key and ignore unknown keys |
| Audit lines | keys only added, never removed, renamed or retyped; order not promised | same |
| Exit codes | a new cause of an existing code is a Breaking line; codes never change meaning | same |
| Text pages, messages, hints | not promised; changes listed under upgrading.md's "Scripts" as notes, not counted as breaks | same |
| libs/ | may break with a Breaking line; pinned by sha256, so nothing breaks until re-vendored | semver per library (libs/semver exists) once a second team publishes one |
| Fuel and peak memory | not promised; a move over 1% listed (release-notes.md already requires it) | same |

**What counts as breaking:** a program that checked stops checking; the same program, input and grants give a different result, `Err` or exit code; a promised key or flag removed, renamed or retyped. **Announced** by a Breaking line in upgrading.md tagged with its surface (REL3), with a grep and the fix. **Tested** by the upgrade test (REL1, REL2) for programs, and by REL4's surface goldens for flags, `--json` and audit keys. **Deprecation window:** one release, for flags, `--json` keys and audit keys only; none for the language or libs in 0.1.x.

## 2. Reproducible builds and deployments

### Can a third party rebuild a release byte for byte? Linux from REL5, macOS reported

| Input | Pinned today | Gap | Fix (REL5) |
|---|---|---|---|
| Rust | 1.100.0 (rust-toolchain.toml, release.yml) | none | |
| Crates | `cargo build --locked` | the runtime's inner `cargo build` (codegen/build.rs) has no `--locked` | add it |
| Target | named per job | none | |
| C compiler (libsqlite3-sys bundled, ring) | apt's on `ubuntu-latest`, Xcode on `macos-latest` | moves with the runner image | Linux: build in a container pinned by digest (`rust:1.100.0-alpine3.22`, its gcc and musl) |
| Paths | none | panic strings carry `$CARGO_HOME/registry/src/..` and the checkout path, outer build and runtime.wasm | `--remap-path-prefix` for both builds (the inner one sets its own `CARGO_ENCODED_RUSTFLAGS`) |
| `KIO_COMMIT` | `git rev-parse --short` | length depends on the clone's object count (a shallow clone can print fewer digits) | `--short=12` |
| runtime.cache | deterministic by design (one thread, sorted; host/build.rs) | unmeasured | measured in REL5 |
| Archive | `tar -czf` | mtimes, owner, order, gzip header time | `SOURCE_DATE_EPOCH` = the tag commit's time, `--sort=name --owner=0 --group=0 --mtime`, `gzip -n` |
| macOS binary | | not notarized or signed (#232); signing would make bytes differ by design | best effort: compare, list differing sections |

Done in REL5 (2026-12-04) as the last column says, plus: `KIO_COMMIT` passed in by the build (the container has no git); the archive written in a second pinned image (GNU tar, `gzip -n`); C paths by `-ffile-prefix-map`; on macOS `-Wl,-oso_prefix` (Apple's ld hashes object paths into `LC_UUID`). runtime.cache measured: two macOS builds in different paths and `CARGO_HOME`s give the same binary. Decisions: open_questions 959-965.

**Recommended (door 949):** the Linux musl binary and archive are the reproducible reference: `tools/release-build.sh` in a digest-pinned container, a CI job building every tag twice in different paths and `CARGO_HOME`s, and a release publishing only when both sha256s match. macOS is compared and reported, not required.

### What a deployment needs pinned

| Piece | Pinned by today | Gap |
|---|---|---|
| kio binary | the operator; the archive's `.sha256` | nothing ties a program or grants file to a kio; the audit `start` line names no kio version |
| Program and libraries | `kio.deps` (sha256 per file); `program_hash` in the audit start line | none |
| Grants | the grants file, the operator's | its hash is not in the audit start line |
| z3 (only `--prove` and `kio review`) | prove/SOLVER, compiled in; only that build runs | none |
| Stores (`--db`, `--kv`) | data, not pinned | sqlmigrate's `compat`/`ready` checks the schema |

**Recommended (REL6):** a grants-file line (and flag) `--kio VERSION sha256:HEX` that `kio check --grants` and `kio run` refuse before opening any grant when the running binary differs; releases publish the binary's sha256 beside the archive's; the audit `start` line gains `kio`, `kio_sha256` and `grants_sha256`. The one-command verification is then the existing `kio check app.kio --grants app.grants`: kio, every library and the grants are checked; a running deployment is checked from its audit log. Not a new command: a pin is a grants line, as a grant is.

## 3. Performance baselines

| Measured today | Where | Gated |
|---|---|---|
| 18 compute programs: fuel, peak memory, printed result | bench/gate.py, CI every push | yes, 2% |
| `--listen` hello and bookings vs Rust twins, CPU a request | bench/listen, `listen-bench` by hand (C24: 160-165 µs, 19 k req/s on 4 vCPU) | no |
| board under load: p50/p95 per route, fuel per request | kio-web board/load.sh, A1 once (16x25: reply p95 4.8 ms, 0.67 M fuel) | no |
| shortlinks, filedrop | nothing per request | no |
| board, shortlinks, filedrop: fuel and peak memory per route (REL7, since 2026-12-04) | bench/apps/run.py, CI `perf-apps` every push | yes, 2% |

A deployer of board, shortlinks or filedrop wants per route: req/s and p99 at a stated concurrency, fuel a request (sizes `--fuel`), peak memory a request (sizes `--memory`), idle and loaded RSS, startup to listening.

**Recommended (door 948):** two gates, split by what is exact.

| Gate | Measures | When, where | Fails when |
|---|---|---|---|
| REL7, apps fuel and memory | fuel and peak memory per route of board, shortlinks, filedrop (a fixed request script, seeded `Rng`, fixed `Clock`, one client), from the audit `end` lines; kio-web at a commit the baseline names | every push, ubuntu-latest (exact, load-free like gate.py) | a route grows over 2% (`perf-ok:` waiver as gate.py) |
| REL8, apps throughput | req/s and p99 per app at c=12 and c=64, idle and loaded RSS, startup | each release tag (and by hand), ubuntu-latest 4 vCPU; the previous release and the candidate interleaved in 5 rounds on one runner, since absolute times move with load (perf.md) | candidate median req/s under 0.90x or p99 over 1.25x the previous release's |

Each release's REL8 row is appended to perf.md "Per release", so the numbers a deployer reads are from a stated machine and kio version.

## 4. Releases

Before REL9: `release.yml` built, ran first-job.md, and left a draft with an empty body; publishing was by hand. From REL9 its `publish` job publishes on green and otherwise leaves a draft naming each failure ([release-notes.md](../release-notes.md#tagging-and-publishing); first real publish at v0.1.32). **v0.1.13 to v0.1.29 (17 releases) were unpublished drafts with empty bodies** (published 2026-12-04 by REL10) (not only v0.1.22-v0.1.29); v0.1.12 and earlier, v0.1.30 and v0.1.31 are published. Each draft has its 4 assets. status.md's "each release's contents in its GitHub notes" is false for 17 of 32.

**Recommended (door 946):** the workflow publishes. The notes are the annotated tag's message (headline and changes, written at tagging) followed by upgrading.md's section for that version; a lightweight tag or a missing section stops it. It publishes only when, for the tagged commit, the `ci`, `libs` and `upgrade` workflows concluded success, the REL5 Linux rebuild matches and REL8 passes (an inconclusive REL8 run blocks too, saying re-run); otherwise the draft stays, its body naming why.

**Recommended (door 945):** publish the 17 drafts, notes from upgrading.md's section and one line saying they were published 2026-12 from the draft CI built at the tag, `--latest=false`, each asset's sha256 checked against its `.sha256` first. The tags and changelog are already public; a user pinning v0.1.25 cannot download it today. Deleting them instead would leave tags with no binaries.

## 5. Order

REL10 (drafts) and REL3 (promise, lint) first, docs and scripts only; then REL5 (reproducible) and REL4 (goldens); REL9 (publish) needs REL5; REL6, REL7, REL8 after, REL7 before REL8.
