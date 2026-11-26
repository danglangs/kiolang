# A6 findings: a log analyzer on 1 GB (kio 0.1.12, held out)

A fresh agent with the v0.1.12 binary and the public docs. Local repo ~/kio-a6, unpublished. The task as specified (10 files of 100 MB, incremental reads from an offset) **cannot be expressed in kio today**. The agent built a labelled workaround: the same generator, rotating at 9.5 MB (108 files, 1 GB). 40 tests; mutants killed 16/19 at stage 3.

| Measure | kio (workaround) | Python twin (sqlite3) |
|---|---|---|
| Wall, 1 GB | median 9.9 s (5 of 8 runs 9.6-9.9 s; 18.8, 24.4, 56.4 s, one 60 s timeout under load average 64) | 28.9-30.1 s |
| Peak RSS at 100 MB / 500 MB / 1 GB | 307 MB / 1.05 GB / 1.27 GB (guest peak 45 / 57 / 101 MB) | 43 / 133 / 248 MB |
| Bytes read, first run | 1,068,779,804 | |
| Bytes read, 1% appended (one rotation) | 15.6 MB: the new file plus the live file, each whole | |
| Correctness | `hourly.csv` byte-identical to the twin at 100 MB, 500 MB, 1 GB, after the 1% run, after a kill -9 and rerun | |
| Limits raised | `--fuel` 1e10 to 2e11 (30k fuel a line), `--timeout` 10 to 60 s, `--io` 100 to 2000 MB | |

Rotation, truncation, a partial final line and a restart all behave correctly, but identity rests on a first-line hash: kio has no stat or inode.

## Shortfalls, ranked by cost

| # | Shortfall | Evidence | Disposition |
|---|---|---|---|
| 1 | `Dir.read` stops at 10 MB with no flag; no read at an offset, no streaming, no size or stat | `access.log: too large`; guide.md:519 | Blocks the task. caps.wit: proposal for ranged reads and a size query (H44), maintainer's |
| 2 | Host memory grows with bytes read, outside `--memory`: reading and dropping 108 files of 9.5 MB reaches 1.15 GB RSS against a 101 MB guest | A6 notes/timed-stage4.txt | H45: find where the host keeps it; a fix that changes what `--memory` bounds is the maintainer's |
| 3 | 30k fuel a line; no way to see where fuel goes (12 throwaway programs to find `split(" ")` at 10k a line) | friction.md | P10: per-function fuel profile on `kio run` |
| 4 | One invalid UTF-8 byte makes `try_to_str` `None` for the whole file; `Bytes` has no `find`, `split` or `lines`, so a byte scan costs 277M fuel a file | friction.md | With H44's proposal: `Bytes.find`/`split` and a lossy decode (language built-ins, maintainer's) |
| 5 | `kio mcp` cannot serve a program; the workaround is JSON-RPC over `--listen` | README "There is no run tool" | #374: wait for a second app that needs it |
| 6 | A failed `TooLarge` read is still charged 10 MB to `--io`; `--io` counts `Db` parameters, undocumented | friction.md | H46: charge only bytes returned; document what `--io` counts |
| 7 | An `--listen`/`Incoming` `main` cannot be tested: tests cannot be granted `Incoming`/`Outgoing`, so review says "changed, reached by no test" | review-stage3.txt | #374 |
| 8 | `--db` under a missing directory: `unable to open database file`, no hint | friction.md | H46: hint naming the missing directory |
| 9 | Wall-time outliers (18-60 s) with no explanation from kio | timed-stage4.txt | #374: machine load (Spotlight on the data, load 64); no kio change |
