# jobqueue

A durable job queue in one table of the `Db` you pass in: enqueue by an idempotency key, claim with a lease, done, retry with exponential backoff, dead after a limit, requeue. Extracted from kio-web's [examples/flow](https://github.com/danglangs/kio-web/tree/main/examples/flow) (F1.2-F1.4), which runs on it.

```rust
mod sqlmigrate;
mod jobqueue;

fn q() -> jobqueue::Queue { jobqueue::Queue { max_attempts: 3, ..jobqueue::queue("emails") } }

// One pass of a worker: every due job, claimed, attempted, recorded.
fn main(db: Db, now: Clock, api: Http) -> Result<Int, Str> {
    let mut n = 0;
    loop {
        let Some(job) = jobqueue::claim(db, q(), now.now_ms()).map_err(jobqueue::err_str)? else { break; };
        let r = api.send("POST", "/send", ["Idempotency-Key: " + job.id], job.body.to_bytes(), 2000);
        let failed = match r {
            Ok(resp) => if resp.status < 300 { None } else { Some("HTTP " + resp.status.to_str()) },
            Err(e) => Some(e.to_str()),
        };
        let recorded = match failed {
            None => jobqueue::done(db, q(), job),
            Some(why) => jobqueue::fail(db, q(), job, why, now.now_ms()),
        };
        recorded.map_err(jobqueue::err_str)?;
        n += 1;
    }
    Ok(n)
}
```

[examples/](examples): `migrate.kio` applies the schema (the only program holding `transaction`), `work.kio` is a CLI over an email queue (`add`, `work`, `counts`, `requeue`), both over the queue in `queue.kio`.

```
$ cd examples
$ kio run migrate.kio --db db=/tmp/emails.db
main                   : db query transaction
..
applied 1, 2
$ kio run work.kio --db db=/tmp/emails.db --clock now --value "cmd=add w1 welcome, ada"
main                : db exec exec_rows query, now now_ms, cmd get
..
queued w1
$ kio run work.kio --db db=/tmp/emails.db --clock now --value cmd=work
..
sent 1, failed 0
```

## Schema

`migrations(q, first)` is the table's schema as [libs/sqlmigrate](../sqlmigrate) migrations (jobqueue.kio declares `mod sqlmigrate;`, so your kio.deps pins sqlmigrate too), versions `first`, `first + 1`, .. named `<table>` and `<table>_last_error`. List them with your own in one list:

```rust
fn migrations() -> List<sqlmigrate::Migration> {
    let mut all = [sqlmigrate::Migration { version: 1, name: "users", sql: ["CREATE TABLE users (id TEXT PRIMARY KEY)"] }];
    all.extend(jobqueue::migrations(q(), 2));
    all
}
```

Steps are append only: a later version of this library adds a step at the next version and never edits one, so sqlmigrate's hashes stay valid. If one of your own migrations already holds that version, sqlmigrate's `check` refuses the list (versions must increase); give the new step a free version: `sqlmigrate::Migration { version: 9, ..jobqueue::migrations(q(), 2)[2] }`. A database migrated before LIB39 under names of your own keeps them by renaming (`sqlmigrate::Migration { name: "last_error", ..ms[1] }`, as kio-web flow does); otherwise sqlmigrate reports the step edited. Step 1 creates the table (`CREATE TABLE IF NOT EXISTS`), step 2 adds `last_error`, backfills it for jobs that failed before it existed, and indexes `(state, next_ms)`; for table `jobs` they are flow's F1.3 table and F1.4 migration byte for byte (a test holds the hashes). Check the schema per request with `sqlmigrate::is_current`, apply it at deploy with `sqlmigrate::migrate`.

## API

| Item | Meaning |
|---|---|
| `struct Queue { table, lease_ms, max_attempts, backoff_ms, max_backoff_ms }` | where the jobs live and how they are retried; `queue(table)` gives 30 s, 5, 1 s, 1 h |
| `check(q) -> Option<Str>` | the table a plain identifier (`[A-Za-z_][A-Za-z0-9_]*`, at most 64 bytes), `lease_ms` and `max_attempts` at least 1, `0 <= backoff_ms <= max_backoff_ms <= MAX_MS` |
| `limits_ok(q) -> Bool` | `check`'s numbers without the table name, loop-free: what `backoff` and `after_failure` require, and what a caller's `ensures` can promise of its queue (`#[ensures(jobqueue::limits_ok(result))]`) |
| `MAX_MS` | `4611686018427387903` (2^62 - 1): the largest `max_backoff_ms`, and the latest `now` `after_failure` takes, so `now + backoff` fits in an `Int` |
| `migrations(q, first) -> List<sqlmigrate::Migration>` | the schema (above) |
| `enqueue(db, q, id, body, now) -> Result<Bool, QErr>` | adds a pending job due `now`; `false` when `id` exists (nothing changes: the id is the idempotency key) |
| `enqueue_stmt(q, id, body, now) -> Result<Stmt, QErr>` | `enqueue`'s statement, `Stmt { sql, params }`, for your own `db.transaction` (below); no capability |
| `claim(db, q, now) -> Result<Option<Job>, QErr>` | the next due job (by `next_ms`, then arrival), claimed |
| `try_claim(db, q, id, seen, now) -> Result<Option<Job>, QErr>` | claims `id` only if it is due and still at `seen` attempts |
| `done(db, q, job) -> Result<Bool, QErr>` | the attempt succeeded |
| `fail(db, q, job, why, now) -> Result<Bool, QErr>` | the attempt failed: retry at `now + backoff(q, attempts)`, or dead at `max_attempts`; `why` becomes `last_error` |
| `after_failure(q, attempts, now) -> Outcome { state, next_ms }` | the decision `fail` records, pure: `Dead` exactly when `attempts >= max_attempts`, else `Retry`; `next_ms = now + backoff(q, attempts)`. Its contract: `requires limits_ok(q) && attempts >= 1 && now <= MAX_MS`; `ensures` the state is `Dead` or `Retry`, `Dead` exactly at the limit, and `now <= next_ms <= now + max_backoff_ms`. Checked on every call under test, and proved by `kio check jobqueue.kio --prove` through `backoff`'s contract |
| `requeue(db, q, id, now)`, `requeue_dead(db, q, now)` | a dead job (every dead job) back to pending, due now, attempts 0: `Bool` / how many |
| `get(db, q, id) -> Result<Option<Row>, QErr>`, `list(db, q, state, after, limit) -> Result<List<Row>, QErr>`, `counts(db, q) -> Result<Counts, QErr>` | reads; `list` pages by `Row.seq` (rowid) after `after`, `state` an `Option<State>`, `limit` 1-10,000 |
| `list_before(db, q, state, before, limit) -> Result<List<Row>, QErr>` | `list` newest first: jobs before `before` (from the newest when `before` is 0 or less); the next page is before the last row's `seq` |
| `backoff(q, attempts) -> Int` | `backoff_ms * 2^(attempts-1)`, at most `max_backoff_ms`. Its contract: `requires limits_ok(q) && attempts >= 0`; `ensures` the result is within `[backoff_ms, max_backoff_ms]`, is `backoff_ms` for `attempts <= 1`, and after that is `max_backoff_ms` or twice `backoff(q, attempts - 1)`. Its loop's two invariants, `backoff_ms <= d <= max_backoff_ms` and `d == backoff_ms` before the second iteration, are proved, and with them the first two `ensures`; the third is `tested` (it names `backoff` itself, whose body loops) |
| `Job { id, body, attempts, lease }` | a claim |
| `Row { seq, id, body, state, attempts, lease, lease_until, next_ms, received_ms, last_error }` | a job as stored |
| `State::Pending`, `Claimed`, `Retry`, `Done`, `Dead`; `states()`, `state_str`, `parse_state` | the stored texts are `pending` .. `dead`. `parse_state(s)` `ensures` a result's `state_str` is `s`, and it is `Some` exactly when some state's text is `s` (`tested`) |
| `Counts { pending, claimed, retry, done, dead }`; `QErr::Invalid(Str)`, `Db(DbErr)`; `err_str` | |

## Rules

- **States.** pending -> claimed -> done; claimed -> retry -> claimed; claimed -> dead (a failure at `max_attempts`, or a lease that expired at `max_attempts`); dead -> pending (`requeue`). A claimed job whose lease expired is due again; `claim` first marks dead the expired ones at the limit, so none is stranded.
- **A claim is one conditional `UPDATE .. RETURNING`**: the job must be due and still at the attempt count the caller saw, so of two workers one gets the job and the other `None`. It adds one to `attempts` and to `lease`, and sets `lease_until = now + lease_ms`.
- **Fencing.** `done` and `fail` change the job only `WHERE id = ? AND lease = ? AND state = 'claimed'`, so a worker whose lease expired (and was claimed again, or reaped) changes nothing and gets `false`. The lease only grows: `requeue` resets `attempts`, never `lease`, so a worker that lost the job before it died never matches a later claim (flow F1.3 found that bug when the lease was the attempt count).
- **`last_error`** is `why` from `fail`, or `lease expired` when a claim takes over or `claim` reaps an expired lease; `done` leaves it.
- **Outbox.** A job caused by a change commits with it: put `enqueue_stmt`'s statement in the change's `transaction` (the guide's outbox rule), and a crash loses neither or keeps both. The `transaction`'s count includes the job's row, 1 when `id` was new and 0 when it existed; that program holds `db transaction`.
  ```rust
  let s = jobqueue::enqueue_stmt(q(), "alert:" + id, body, now).map_err(jobqueue::err_str)?;
  db.transaction(["UPDATE targets SET state = ? WHERE id = ?", s.sql], [[SqlValue::Text(state), SqlValue::Text(id)], s.params]).map_err(|e| e.to_str())?;
  ```
- **Delivery is at least once.** A worker can do the job's effect, crash before `done`, and the job runs again once its lease expires. Make the effect idempotent by the job id: send it as the `Idempotency-Key`, or insert under it, as flow does. Pick `lease_ms` above the longest attempt (an `Http` call's timeout plus margin): an attempt that outlives its lease can run twice at once. A lease is measured in the `Clock`'s wall time, so a worker that stops without crashing outlives it too: a machine that sleeps mid-attempt wakes with every lease expired, and another worker takes the job (`lease expired`) while the first finishes its attempt; the first worker's `done` then changes nothing and returns `false`. Two workers never hold one lease at once: a repeat is always a claim over an expired lease (kio-web flow's two- and four-worker checks saw one in a laptop's maintenance sleep, LIB78).
- **Every function `check`s `q` first** and refuses with `QErr::Invalid` before any SQL, since the table name is put into the SQL text. A row whose `state` is none of the five (written by hand) is `Invalid`, never guessed.
- **Not done:** priorities, scheduled (future) enqueue, payload types other than `Str`, removing done jobs, a sleep between passes (kio has none: run the worker again, as flow's operator does).

## Authority

Only the `Db` it is passed ([authority.txt](authority.txt)):

```
claim : db exec exec_rows query
counts : db query
done : db exec
enqueue : db exec
fail : db exec
get : db query
list : db query
list_before : db query
requeue : db exec
requeue_dead : db exec
try_claim : db exec_rows
```

The rest use no capability. A program that only reads (`get`, `list`, `list_before`, `counts`) gets `db query` and runs on `--db name=path:ro`; the library never calls `transaction` itself (that is `sqlmigrate::migrate`'s, in your migrate program, and yours around `enqueue_stmt`).

## Cost

From `kio test --fuel-profile`: `enqueue` about 4,200 fuel, a `claim` that takes a job about 20,000 (a reap `UPDATE`, a `SELECT` of at most 5 candidates, the claim), `done` or `fail` about 3,300, `get` about 13,000; `check` about 490 of each call. Applying both steps on a new database about 130,000 (sqlmigrate's hashing). Under `kio test`, `kio review` and `kio run --contracts`, `parse_state`'s contract adds about 1,300 fuel a call, so a row read by `get`, `list` or `counts`; a plain `kio run` pays nothing.

## Tests

`kio test tests.kio`: 24 tests, 6 properties; libs/sqlmigrate comes through [kio.deps](kio.deps) beside jobqueue.kio. F1.2's reference model: generated enqueues, claims, claims of taken jobs at any seen count, attempts that succeed, fail or crash before recording, clock jumps and requeues; after every operation the table equals the model, attempts never pass the limit, every done job had a successful attempt; then, with the clock past every lease, nothing is stranded. Also: `enqueue_stmt` in a caller's `transaction` commits with the change, is idempotent there, and rolls back with it; `list_before` pages newest first; a stale completion changes nothing; the requeued-lease regression; due order; `last_error`; two queues in one database are independent; every `check` text and an invalid queue refused by every function; `limits_ok` agreeing with `check` on the numbers; `after_failure` at `MAX_MS`; `backoff` bounded, monotone and exact under its cap; `backoff`'s and `parse_state`'s contracts as the oracles of a property each (LIB69); the schema's statements and hashes for table `jobs`. Twenty-nine written mutants in [mutants](mutants), each failing a test (libs/check.sh runs them: [libs/README.md](../README.md#mutants)): the lease following attempts, no fence on `done`, the limit off by one, an unconditional claim, requeue of any state, `requeue_dead` resetting the lease or taking every job, `INSERT OR REPLACE`, no backoff cap, reaping one attempt late, no `lease expired`, an unrecorded failure, claim order, paging off by one, a count left at zero, any stored state read as pending; and for LIB32's additions, a statement's job due at 0, an existing id read as new, newest-first paging off by one, `before` 0 not meaning the newest, oldest-first order, the state filter ignored; for LIB39, step 2's version not after `first` and its name the table's; for H84, `limits_ok` without its bound on `max_backoff_ms`; for LIB69, each breaking a contract clause: `backoff` tripling or doubling once too often, `parse_state` reading every name as pending or not reading `dead`. They include the queue mutants kio-web flow's mutants files had before LIB25 (`kio review` does not mutate a dependency: [FRICTION.md](../FRICTION.md) 102).
