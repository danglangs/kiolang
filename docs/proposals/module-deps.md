# Module dependencies (MD): a module names the modules it uses

Status: option A taken and done as L43 (docs/lang-todo.md), 2026-12-01. Proposed 2026-12-01. A one-way door: `mod` in a non-root file is language, and what `kio.deps` must list is a rule programs and CI rely on. Follows [packages.md](packages.md) (PK1, `kio.deps`).

## The need

Modules are flat and only the root declares them ([language.md](../language.md) Modules), so a root declares every module its modules use, and a library cannot use another.

| Evidence | Repro | Cost |
|---|---|---|
| libs/FRICTION.md 97 (cron; cited as 94 by cron.kio, rows 131 and 151 before a renumbering) | `pub fn year_of(ms: Int) -> Int { datetime::from_unix_ms(ms).year }` alone: `kio check c.kio` is "unknown module `datetime`", hint "declare it with `mod datetime;` in the root file"; with `mod datetime;` in c.kio, loaded from a root that declares it too: "`mod` is only allowed in the root file", hint "declare `mod datetime;` in t2.kio" (it already is) | cron.kio repeats 45 lines of datetime (`div_floor`, `mod_floor`, `is_leap`, `days_in_month`, Hinnant's `to_days`/`from_days`) and a property in tests.kio checks the copy against the original, through a `kio.deps` beside tests.kio |
| 85 (httpjson) | `follow_links`/`follow_cursor` cannot retry: using libs/retry would put `mod retry;` in every root | examples/issues.kio `open_issues`: 12 lines of paging around `get_retrying` where `follow_links_retrying(api, c, .., p, clock, rng)` would be one call |
| 80 (F1.4) | kio-web `cli.kio` declares `mod router;` though it serves nothing: flow.kio's `ingest` returns `router::Response` | a dependency loaded and shown in `deps` for nothing the program does |
| 131 (monitor) | kio-web examples/monitor/migrate.kio calls `sqlmigrate::migrate(db, monitor::migrations())` and declares `config`, `cron`, `sqlmigrate`, `jobqueue`, `monitor`: 5 of its 10 code lines; checker.kio 9 `mod` lines, server.kio 11, suite.kio 17 | every program carries monitor.kio's dependency list; a change to monitor.kio's imports edits five roots |
| 151 (etl) | examples/etl/migrate.kio declares eight modules, six of them libraries etl.kio uses for other things: 8 of its 13 code lines | the same, with `kio.deps` lines a program never reaches |

What the operator and reviewer need stays what PK1 gave them: every file a program loads is pinned in one `kio.deps` they see in the diff, and the report charges every call a library makes to the caller's grants.

## Constraints

1. `kio.deps` pins by sha256 cover every file loaded; the file hashed is the file compiled.
2. The authority report names every function reached, `lib::f : ..`, as today; `--base` diffs them.
3. No ambient authority: a module still takes capabilities only as parameters. Nothing here touches the sandbox.
4. `kio check lib.kio` (LIB10) keeps working for a library alone, including one that uses another library.
5. No registry, no fetching: local files, as PK1.
6. No program that checks today stops checking.

## Today

```
app.kio:   mod config;  mod cron;  mod sqlmigrate;  mod jobqueue;  mod monitor;
                                                                       |
monitor.kio: uses config::, cron::, sqlmigrate::, jobqueue::  (may not declare them)
kio.deps:    config .. cron .. sqlmigrate .. jobqueue ..  (one line per file loaded)
```

The host reads the root's `mod` lines (`host/src/main.rs` `with_modules`), loads each from `kio.deps` or beside the root, and hands the files to the checker, which refuses `mod` outside file 0 (`lang/src/check.rs` `declared_modules`) and resolves `m::f` against the set of declared names, program-wide.

## Options

The examples use kio-web's monitor: `migrate.kio` calls `sqlmigrate::migrate` and `monitor::migrations`; `monitor.kio` uses `config`, `cron`, `sqlmigrate`, `jobqueue`; `cron.kio` (libs/cron) wants `datetime`. Vendored copies live in `vendor/`.

### A. `mod x;` in any file; the root's `kio.deps` pins every file (recommended)

A module declares the modules it uses with the same `mod x;` the root writes. The program's modules are the closure of these declarations from the root; each name is one file, program-wide. Resolution and pins stay where PK1 put them: a name is loaded from the root's `kio.deps` if listed, else `x.kio` beside the root; anything else is an error whose fix is `kio deps pin`, which adds the missing line by looking beside the declaring module (its `kio.deps`, then `x.kio`). `check`, `test`, `run` and `review` never read a file outside the root's directory and the root's `kio.deps` paths, as today.

```
migrate.kio   mod sqlmigrate;  mod monitor;                 (was 5 lines)
monitor.kio   mod config;  mod cron;  mod sqlmigrate;  mod jobqueue;
cron.kio      mod datetime;                                 (libs/cron, replacing 45 copied lines)

kio.deps (beside migrate.kio, written by `kio deps pin migrate.kio`)
  sqlmigrate  ../../vendor/sqlmigrate.kio  sha256:af93..
  monitor is beside migrate.kio: not listed
  config      ../../vendor/config.kio      sha256:9cd0..
  cron        ../../vendor/cron.kio        sha256:e733..
  jobqueue    ../../vendor/jobqueue.kio    sha256:..
  # datetime: declared by cron
  datetime    ../../vendor/datetime.kio    sha256:ad2c..
```

| Aspect | |
|---|---|
| A program writes | `mod` for the modules it names itself. It may keep every line it has today. |
| A library writes | `mod datetime;` and `datetime::from_unix_ms(..)`. `kio check cron.kio` resolves `datetime` through `libs/cron/kio.deps`, the file tests.kio already uses (constraint 4). |
| Pins | The root's `kio.deps` lists every file loaded, transitive ones too (constraint 1): `check` prints `dep datetime ../../vendor/datetime.kio sha256:ad2c.. via cron`, `--json` `deps` gains `via`, the audit log's `start` line carries it as any dep. A declared name with no pin and no file beside the root is an error, at the `mod` line: `../../vendor/cron.kio:3:1: error: cron declares `mod datetime;` but kio.deps has no `datetime` and there is no datetime.kio beside migrate.kio`, hint "`kio deps pin migrate.kio` adds it". |
| `kio deps pin` | Rehashes as today, then for each declared name the root's `kio.deps` lacks and no file beside the root supplies: the path from the `kio.deps` beside the declaring module, else `x.kio` beside it, rewritten relative to the root's `kio.deps`; appends `# datetime: declared by cron` and the line; prints `datetime  added ../../vendor/datetime.kio sha256:ad2c.. (declared by cron)`. Neither found: `cannot resolve `datetime`, declared by ../../vendor/cron.kio:3: no ../../vendor/datetime.kio and no line in ../../vendor/kio.deps`, hint "add `datetime  PATH` to kio.deps, then pin", exit 2. Still the only command that writes `kio.deps`; the only command that reads a `kio.deps` other than the root's. |
| Report | Unchanged: flat names, so `cron::next : ..` and `datetime::..` lines appear exactly as when the root declared them; a library's calls are charged to the caller (constraints 2, 3). `kio check cron.kio` filters to cron's `pub fn`s, so `authority.txt` does not change when a dependency arrives. |
| Collisions | One name, one file per program. Two libraries declaring `datetime` share the root's pin; the program's author chooses it. `kio deps pin` says when a declaring module's own pin differs from the one kept: `datetime: kio.deps keeps sha256:ad2c.. (cron's); jwt pins sha256:1b2c..`, so a disagreement is visible when the pin is written. A library's `mod util;` takes the name `util` program-wide; a root with its own util.kio wins (beside the root), and pin prints the same note. Two versions of one module in one program: not possible, as today (below). |
| Diagnostics | "`mod` is only allowed in the root file" goes. New: the unpinned-transitive error and pin's two messages above; `duplicate `mod x;`` stays per file; `unknown module` in a module keeps its hint, now "declare it with `mod datetime;` in this file or the root". `kio mcp` and the playground receive files from the client: a module's `mod` line names what to send, as the root's does. |
| Migration | Nothing breaks: every root `mod` line resolves as today, and a module may still use a module only the root declared (two-way door, below). Roots then delete the lines their modules now carry; `kio deps pin` adds nothing when every name is already pinned. cron.kio's change alters its hash: each program re-pins, as for any library edit. |
| `kio check --base` | As today per pin: `dep datetime added (via cron)` when a library starts depending on another, `dep datetime changed (..)`, `dep datetime removed`. A transitive library that reaches a capability shows in the caller's lines (`~ monitor::due: +clock now_ms`); one that does not shows only as a `dep` line, which is what it is. |

Variant A' (the "module's own directory's `kio.deps`" reading of A): `check` resolves cron's `mod datetime;` through `vendor/kio.deps` at load time, no root line. Rejected: that `kio.deps` is not pinned by anything, so a file the reviewer never sees steers what loads; two libraries pinning `datetime` differently have no arbiter at check time; review must read N files to know what a program loads. Pin time is where the declaring side's `kio.deps` is consulted, and the root's file keeps the record.

### B. A library ships its own `kio.deps`; pins chain

cron.kio comes with `libs/cron/kio.deps` pinning `datetime`; the loader follows the chain: the root pins cron, cron's file pins datetime.

```
migrate.kio   mod sqlmigrate;  mod monitor;         monitor.kio  mod cron; ..
kio.deps      cron  ../../vendor/cron.kio  sha256:..  (datetime not here)
vendor/kio.deps   datetime  datetime.kio  sha256:..   (travels with cron)
```

| Aspect | |
|---|---|
| Writes | Program as A. A library: `mod datetime;` plus a `kio.deps` beside it, required. |
| Pins | The root pins cron.kio, not `vendor/kio.deps`; constraint 1 fails unless the root also pins every library's `kio.deps` (`cron.deps  ../../vendor/kio.deps  sha256:..`), at which point the root lists every file anyway, in a second format. Vendoring a single `.kio` (kio-web's `vendor/`) stops working: the library's `kio.deps` paths were written for libs/'s tree. |
| Report | As A once loaded. |
| Collisions | cron and jwt pin `datetime` to different hashes: whose wins is decided at check time by a rule the reviewer must know; the program cannot choose without editing a vendored file. |
| Diagnostics | A mismatch names a `kio.deps` the program's author did not write. |
| Migration | None breaks; libraries each gain a required file. |
| `--base` | Each side walks its chain; `dep` lines as A. |

B is A with the root's record spread over N files. Its one merit, the library's pin travelling with it, A keeps by reading that file at pin time.

### C. `use` paths, no `mod` lines, resolved by `kio.deps`

`use datetime;` (or no declaration: any `x::` resolves when `kio.deps` lists `x`).

| Aspect | |
|---|---|
| Writes | A program: nothing, or `use`. A library: `use datetime;` or nothing. |
| Pins | As A, if the root's `kio.deps` lists the closure; but the closure is now found by scanning every file for `x::`, so a typo `datetine::` is "unknown module" with no line to point at. |
| Report | As A. |
| Collisions | As A. |
| Diagnostics | Without a declaration, "unknown module" cannot say where to declare it; `kio mcp` and the playground cannot tell which files the client should send. |
| Migration | `mod` lines become redundant or refused: a language change for every program. |
| `--base` | As A. |

language.md lists `use` under Not in v0 and open_questions 24 keeps names qualified; C adds a construct that decides nothing a reviewer needs. Rejected.

### D. Flat modules kept; `kio deps` writes the root's `mod` lines

`kio deps pin` adds `mod datetime;` to migrate.kio when a module uses `datetime::`.

| Aspect | |
|---|---|
| Writes | A program: the generated lines (5 of 10 lines stay `mod`). A library: `datetime::f(..)` with no declaration, so `kio check cron.kio` still fails unless the checker takes names from a `kio.deps` beside the library (C for libraries). |
| Pins, report, `--base` | As today. |
| Collisions | As today. |
| Diagnostics | A tool edits `.kio` source; a root that is not up to date fails with the hint to run it. |
| Migration | None breaks. |

Does not meet constraint 4 and keeps the lists in every root. Rejected.

## Comparison

| | Language change | Files `check` reads | Pins in one file | `kio check lib.kio` | Vendoring one `.kio` | Collision decided by |
|---|---|---|---|---|---|---|
| A | `mod` in any file | root dir + root's `kio.deps` paths (as today) | yes | yes | yes | the program's `kio.deps` line |
| A' | same | + each library's `kio.deps`, unpinned | no | yes | with a rewritten `kio.deps` beside the copy | load order |
| B | same | + each library's `kio.deps`, pinned or not | no | yes | with a rewritten `kio.deps` beside the copy | a chain rule |
| C | `use`, or implicit names | as A | yes | yes | yes | as A |
| D | none | as today | yes | no | yes | as today |

## Recommendation: A

Rules, written to be pinned as a task:

| Rule | |
|---|---|
| Declaration | `mod x;` is an item in any file. A file declares a name once (`duplicate `mod x;``). The program's modules are the closure from the root, loaded breadth-first, each once; a cycle (`a` declares `b`, `b` declares `a`) is fine, as uses already are. |
| Visibility | A module may use any module the program loads, as today (declared by the root or any module). Two-way door: a later rule may require each file to declare what it uses; logged in open_questions when A lands. |
| Resolution (`check`, `test`, `run`, `--listen`, `review`, `mcp`) | For every declared name, in this order: the root's `kio.deps` line; `x.kio` beside the root; else error (exit 2, kind `deps`, at the declaring `mod` line) with hint `kio deps pin ROOT`. A name both listed and beside the root is the PK1 error, whichever file declared it. Nothing else is read. |
| `kio deps pin ROOT` | Rehash every line; then resolve each unpinned declared name through the declaring module's directory (`kio.deps` beside it, then `x.kio` beside it), path rewritten relative to the root's `kio.deps`; append `# x: declared by m` and the line; print each addition, a note per name whose declaring side pins a different hash than the one kept, and `nothing changed` otherwise. Unresolvable: error with the hint `add `x  PATH` to kio.deps, then pin`. Idempotent. |
| Report and `--json` | `dep x PATH sha256:HEX via m` for a name the root does not declare (`via`: the first declaring module in load order); `--json` `deps[].via` (absent for the root's). `--base`: `dep x added (via m)`. The authority lines are unchanged. |
| Audit log, review | `start` carries every dep, as today. `kio review` lists dependencies added, removed or changed under Not checked, transitive ones too, and Identity keeps a line per file. |
| Host boundary | A writable `--dir` holding any loaded file or the root's `kio.deps` is refused, as today; the set of loaded files is the same closure. |
| Library layout (libs/README.md) | A library stays one file. It may declare other libraries; `libs/<name>/kio.deps` (already beside tests.kio) pins them for `kio check <name>.kio` and `kio test tests.kio` alike. libs/check.sh's steps need no change. |

Why this earns trust: the question a reviewer answers, "what does this program load, and is it what was reviewed?", keeps one source, the root's `kio.deps` in the diff, and now the roots stop restating the libraries' import lists, so a change to what a library uses shows as one `dep .. added (via lib)` line rather than an edit to five roots. The decision what a program loads moves no further from the operator: `pin` proposes a line from the library's side, the diff shows it, and `check` refuses anything not in the file.

### Not now

- Two versions of one module in one program (an alias in `kio.deps`, `datetime2  PATH  sha256:..` named in source as `datetime2::`): no library has needed it, and a flat name per program is what makes `lib::f` lines readable.
- A library of several files with private modules: a library's `mod util;` takes `util` program-wide; the first need decides between a prefix convention and nested names.
- A check-time note when a library's own pin differs from the root's (`dep datetime .. (cron pinned sha256:..)`): reads an unpinned file at check time for an advisory line; the pin-time note covers it until review wants it.
- Requiring each file to declare what it uses.

### Done (when approved)

- lang: `mod` in a module file checks; `duplicate `mod x;`` in one file refused; the root-only error and its text gone; a module using a module only another module declared.
- host: a transitive module loaded through the root's `kio.deps` and one through `x.kio` beside the root; the unpinned-transitive error at the module's `mod` span with its hint; a cycle and a name declared twice (root and module, two modules) load once; `--json` `deps[].via`, the `dep .. via m` line, `--base` `dep x added (via m)`, `removed` when a library drops a declaration; review's Not checked line for a transitive change and Identity's file line; the audit log's `start` deps; the writable-dir refusal for a transitive file; `mcp` check with a module's `mod` line.
- `kio deps pin`: adds a line from the declaring module's `kio.deps`, from a file beside it, rewrites the path relative to the root's `kio.deps`, is idempotent, prints the disagreement note, errors with the hint when neither is found; never reads beyond those two places.
- libs: cron.kio declares `mod datetime;` and drops its 45 lines; `kio check cron.kio`'s `authority.txt` unchanged; the tests.kio property comparing the copy goes; libs/README.md's "Using a library" and cron/README.md's "Depending on libs/datetime" rewritten; rows 80, 85, 97, 131, 151 closed in FRICTION.md's header. httpjson's `follow_links_retrying` on retry is a follow-up LIB task, not part of this.
- kio-web: monitor's and etl's roots keep only the `mod` lines they use (migrate.kio 5 to 2, etl's 8 to 2); `kio deps pin` adds `datetime` for cron; `./test.sh` passes.
- Docs: language.md Modules; guide.md Dependencies (the resolution order, `pin`'s additions, `via`); upgrading.md (no breaking change: a note that roots may shed lines).
