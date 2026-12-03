# A1: one application through maintenance

Subject: kio-web's board (HTML forms, sessions, csrf, Markdown, Db, rate limits; 15 libraries, 429 lines of app before A1). Five changes, each a commit on kio-web branch `a1`, `test.sh` (board's and the root's) green after each. kio 0.1.28 at kiolang 371e0b0, release build, Apple M3 Max. Time is one agent's wall time, writing and verifying (a human would take longer; ratios between steps are the useful part).

## Per step

| Step | Commit | App lines (+/-) | Vendored | Tests added | `kio check --base` | `kio review` mutants | Time | Needed a kio change? |
|---|---|---|---|---|---|---|---|---|
| 1 Edit, delete, moderate (migration 2) | deb980b | board.kio +50/-4, site.kio +110/-8, templates +19/-3, conf +2 | 0 | 3 kio tests (24), 12 e2e checks (92); CSRF property over 8 routes | exit 3: `~ db (+exec); exec is covered by transaction_rows`, 14 functions newly reach `db` | 18/20 killed (after the workaround in row 211) | ~12 min | no; review needed an empty `main` in suite.kio (211) |
| 2 Upgrade (re-vendor; a breaking router release) | 5b53feb | site.kio 8 lines, kio.deps 1 | re-vendor to main: 0 lines (all 23 files already current); router2.kio +3/-3 vs router.kio | 1 test changed (400 -> 404), rate-limit test fixed | exit 0, `dep router changed` | 15/20; survivors showed the per-poster limit was never tested | ~6 min | no (212: a reorder the checker cannot see) |
| 3 Concurrency (load.sh) | 245a5b8 | site.kio +7/-1 | 0 | load.sh/load.py (197 lines), a small run in the root test.sh | exit 0 | 0/6: the new branch is reachable only under contention (214) | ~10 min | no; library behaviour (213) worked around |
| 4 Failures and recovery (failures.py) | cebe05c | board.kio +13, site.kio +11/-3 | 0 | 2 kio tests (26; one fills a 1 MB test database), failures.py 20 checks | exit 3: `board::not_ready`, `sqlmigrate::status` newly `db query` | 8/19 (Busy untestable in kio test; old `reason` strings) | ~10 min | no |
| 5 Abandoned sessions swept at login | 0cd551e | site.kio +30 | 0 | 1 kio test (27) | exit 3: `~ sessions: Kv (+scan)`, only `site::sweep` | 12/19, survivors equivalent or boundary | ~8 min | a library change is the right fix (220); worked around by parsing libs/session's record |

App size after A1 (code lines): board.kio 169, site.kio 384, mains 24: 577 (429 before, +34%); templates 78 (64); tests.kio 618 (477); plus load.sh/load.py 197 and failures.py 160.

## What each step showed

**1. Requirement change.** Migration 2 (`ALTER TABLE posts ADD COLUMN` x3) kept every existing post (a kio test migrates a version-1 database holding posts). Every write is one `UPDATE` whose `WHERE` repeats the check (author, not deleted, not hidden), so a request that loses a race changes nothing (409). The authority diff was exact and small: the server gained `db exec`, which `kio check` itself says is covered by `transaction_rows`, and the new writers are named (`board::edit`, `delete`, `hide`). What it cannot show, by design: *who* reaches them. The author and moderator checks are application logic, visible only by reading `site::editable` and `site::moderate`; the review's mutants then test them (13 kills by the new author test). The checker caught the one slip (a local hiding a helper's name) with a hint naming the fix. Templates are listed `unseen` in review; the rule that keeps a hidden post's HTML from non-moderators lives in site.kio, not the template, so the tests reach it.

**2. Upgrade.** Re-vendoring every library to kiolang main was a no-op: all 23 vendored files matched (the vendored copies were current as of LIB58). The simulated breaking release (vendor/router2.kio, board only, through its `kio.deps`; the other six apps keep router.kio) had two changes: a rename (`param_int` -> `path_int`, now 404 for a non-integer id) and a reorder of three `Int` parameters of `query_int`. The rename failed `kio check` with "did you mean `path_int`?"; `kio deps pin` named the new hash and noted csrf and log pin the old router beside them. The reorder type-checked; `pages_of_posts` caught it (`?page=2` refused as "from 1 to 1"); test.sh's e2e did not page and would not have. The behaviour change (404) failed one assertion. Unplanned: `kio review`'s surviving mutant "per_poster dropped" showed the per-poster limit had never been tested (the per-address bucket produced the expected 429); fixed in the test.

**3. Concurrency.** load.sh: N users log in through the form, then all at once run M rounds of index, reply to one thread, thread page; then K sessions of one user race to edit and delete one post. Three runs each:

| Run | Requests | Wall | 429 | 503 | Lost replies | p50 / p95 / max ms, reply | thread page |
|---|---|---|---|---|---|---|---|
| 16 x 25 | 1,265 | 0.24 s | 1 | 0 | 0 | 3.4 / 4.8 / 7.1 | 2.7 / 4.0 / 5.4 |
| 64 x 10 | ~2,100 | 0.41 s | 8-15 | 0 | 0 | 13.2 / 16.4 / 22.0 | 12.0 / 15.0 / 18.9 |
| 128 x 5 | ~2,200 | 0.44 s | 8-14 | 0-1 (host queue) | 0 | 24.0 / 28.4 / 34.9 | 22.9 / 27.0 / 32.3 |
| 16 x 10, shipped limits | 545 | 0.09 s | 488 | 0 | 0 | 2.8 / 4.7 / 6.2 | 2.3 / 4.1 / 6.0 |

Fuel per request (audit `fuel_used`, joined to the access line): login form 0.58 M, login 0.71 M, index 0.69 M, a reply 0.67 M, a 20-post thread page 1.64 M, edit 0.68 M, delete 0.66 M, a 429 0.52-0.58 M; flat across load. Thread counts always matched rows; the raced post was deleted exactly once, the other racers 404 or 409. What broke: at 64 clients, 14-25 requests per run were 503 "rate limit store: the key changed under 8 tries" (libs/ratelimit's `Busy`; every client is one address, as behind a proxy). Board now answers `Busy` as a 429 with `retry-after: 1`; after that the only 5xx left is the host's own queue 503 (an empty body after 1 s without a worker), once in nine 128-client runs, undocumented in guide.md. With the shipped limits, 89% of requests are 429: one address is one bucket.

**4. Failures.** failures.py, each on fresh files:

| Failure | Before A1 the user saw | Now |
|---|---|---|
| Database at `--db-mb` | 500 "database: too large" | 503 "the board's database is full; nothing was saved"; pages load; a deletion makes room |
| Database held 4 s by another process | 500 "database: busy" after 2 s | 503 "busy; nothing was saved", `retry-after: 5`; pages load (WAL) |
| SIGKILL under 16 writers, restart | cut connections | same; every reply answered 303 kept, counts match, `integrity_check` ok, sessions kept; 1 of 16 cut replies was saved anyway, so a resubmit duplicates it |
| migrate.kio stopped after migration 1 (`--calls 2`) | 503 "run migrate.kio first" | same, "behind this program's"; the re-run applies 2 and pages serve at once |
| Old server, migrated database | 503 "run migrate.kio first" (wrong) | 503 "a newer version ran migrate.kio; run that version" |
| Session store full (`--kv-mb 1`, 8,300 logins) | 503 "session store: store full" on login; pages and users unaffected | same |

Nothing corrupted or lost silently. Each version serves only its own schema, so every deploy has a window of 503s between migrate.kio and the restart (217).

**5. Chosen from 1-4: abandoned sessions.** Step 4 showed the session store only grows: libs/session deletes a record only when its cookie comes back expired. The obvious fix, a sweep job, is impossible beside the server: a `Kv` file has one writer process (`kio run --kv s=sessions.kv` is refused "in use by another process"). So the sweep moved into the server: each login (the only writer of new records) scans 16 records from a random point of the store and deletes the expired and unreadable. The authority diff said exactly that: `~ sessions: Kv (+scan)`, reached only through `site::sweep`. Cost: login 0.71 -> 0.89 M fuel. The price is coupling: board parses libs/session's private record format (220).

## What held

- **Authority diffs were always right and always small.** Five changes, three exit 3s, each naming the one method gained and the functions that gained it; the two exit 0s were true. No step needed a grant change; server.grants is unchanged through A1.
- **The checker caught every name-level break** (a renamed library function, a shadowed helper), each with a hint naming the fix.
- **Correctness under concurrency came from SQLite and conditional writes**, not from anything kio-specific; kio did not get in the way. No lost or double-counted posts in about 18,000 requests over the twelve recorded load runs.
- **Failures degraded to clear pages**; the host's limits (`--db-mb`, `--kv-mb`, `--calls`) made each failure reproducible in seconds.
- **`kio review`'s mutants found real test gaps twice** (the untested per-poster limit in step 2, fixed; the untested 409 path in step 1, left: load.sh reaches it, `kio test` cannot) once its tests were reachable.

## What broke or cost

| # | Friction (libs/FRICTION.md) | Kind | Worked around |
|---|---|---|---|
| 211 | review cannot use a main-less test root | tool | `fn main() {}` in suite.kio |
| 212 | a same-typed parameter reorder type-checks; review shows no dependency API diff | language/tool | a test caught it |
| 213 | ratelimit `Busy` under one hot key became 503s | library | board maps it to 429 |
| 214 | contention untestable in `kio test` | tool | load.sh, outside review |
| 215 | audit `end` lines lack method and path | host | join with the access log |
| 216 | the host's queue 503 is undocumented | docs | none needed |
| 217 | exact-schema check forbids rolling deploys | library | message says which way |
| 218 | guide does not say which `DbErr`s are operational | docs | board's `dberr` |
| 219 | no idempotent form posts | library | none (a duplicate is possible) |
| 220 | sessions never swept; a `Kv` file has one writer | library/host | login sweeps, parsing session's record |

No language, host or library code was changed in A1. Two of the ten (213, 220) changed the app's design to work around a library; one (220) is high: without step 5 the board would stop taking logins once enough browsers abandon sessions, and the clean fix (a sweep in libs/session, or a shared `Kv`) is a kiolang change.

## Verdict

The restrictions stayed workable. Across five realistic changes the capability model never forced a redesign, never needed a new grant, and its authority diff was an accurate, one-line summary of each change's new power that a reviewer could approve without reading the implementation. Where the board hurt, it was not the restrictions but what surrounds them: a library that does not finish its job (sessions, rate limits, migrations across versions), a single-writer `Kv` that rules out the usual side job, and review tooling that needed a workaround to see the tests and cannot see contention or a dependency's API. Those are fixable without loosening anything; 220 and 217 are the ones a real deployment would meet first.
