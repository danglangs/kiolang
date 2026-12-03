# sqlmigrate

Ordered SQL migrations over the `Db` you pass in. Each migration runs in its own transaction with its row in a `schema_migrations` table, which records a hash of it; an edited, removed or out-of-order migration is refused before anything is written. Reading the state needs only `query`, so a status program runs on a read-only grant.

```rust
mod sqlmigrate;

fn migrations() -> List<sqlmigrate::Migration> {
  [
    sqlmigrate::Migration { version: 1, name: "notes", sql: ["CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)"] },
    sqlmigrate::Migration { version: 2, name: "note_titles", sql: [
      "ALTER TABLE notes ADD COLUMN title TEXT NOT NULL DEFAULT ''",
      "CREATE INDEX notes_title ON notes (title)",
    ] },
  ]
}

fn main(db: Db) -> Result<Str, Str> {
  let done = sqlmigrate::migrate(db, migrations()).map_err(sqlmigrate::err_to_str)?;
  Ok("applied " + done.map(|v| v.to_str()).join(", "))
}
```

[examples/](examples) has two programs over one schema module ([schema/migrations.kio](examples/schema/migrations.kio), pinned in kio.deps beside them): `migrate.kio` applies, `status.kio` only reads.

```
$ cd examples
$ kio run migrate.kio --db db=/tmp/notes.db
main                : db query transaction
...
applied 1, 2, 3
$ kio run migrate.kio --db db=/tmp/notes.db
...
up to date
$ kio run status.kio --db db=/tmp/notes.db:ro
main                : db query
...
1 notes: applied
2 note_titles: applied
3 tags: applied
nothing to apply
$ kio run migrate.kio --db db=/tmp/notes.db:ro
kio: `db` is granted read-only but `main` can call `db transaction`
```

A `:ro` grant needs the file to exist, so the first `status.kio` on a new path is refused ("run it once first"); run `migrate.kio` first, or `status.kio` without `:ro`.

## API

| Item | Meaning |
|---|---|
| `struct Migration { version: Int, name: Str, sql: List<Str> }` | each `sql` entry one statement, no `?` parameters |
| `check(ms) -> Option<MigErr>` | the list alone: versions positive and increasing, a name, at least one non-empty statement each |
| `hash(m) -> Str` | sha256 hex over the version, the name and each statement, each with its length |
| `applied(db) -> Result<List<Applied>, DbErr>` | the table's rows by version, `Applied { version, name, hash }`; none when there is no table |
| `status(db, ms) -> Result<List<Row>, MigErr>` | every listed migration and every recorded row, by version: `Row { version, name, state }` |
| `is_current(db, ms) -> Result<Bool, DbErr>` | whether the table records exactly the listed versions (versions only: it does not see an edited migration); `ready` is the gate that can also run ahead of migrations |
| `compat(db, ms) -> Result<Compat, MigErr>` | where the database stands against the list: `Current`; `Behind(ids)` (the program's versions not yet applied); `Ahead(ids)` (applied versions above the program's last, all of its own applied with equal hashes); `Diverged(why)` (a hash differs, a pending version below an applied one, an unlisted applied version below the program's last) |
| `ready(db, ms, tolerate) -> Result<Bool, MigErr>` | true on `Current`, or on `Ahead(ids)` with every id in `tolerate`; false otherwise |
| `plan(db, ms) -> Result<List<Migration>, MigErr>` | the dry run: what `migrate` would apply, or the first refusal |
| `migrate(db, ms) -> Result<List<Int>, MigErr>` | applies the plan in order; the versions applied |
| `status_str(rows)`, `plan_str(ms)`, `state_str(s)`, `err_to_str(e)` | text, one line per row |
| `State::Applied`, `Pending`, `Edited`, `Unknown`, `OutOfOrder` | same hash; not applied and above every applied version; applied with another hash; recorded but not in the list; not applied but below an applied version |
| `MigErr::Invalid(index, why)`, `Edited(v, name)`, `Unknown(v, name)`, `OutOfOrder(v, highest)`, `Db(v, DbErr)` | `Db(0, e)` is reading the table |

## Rules

- The table: `schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL)`, created by the first migration's transaction. `status`, `plan` and `applied` never write, not even the table.
- `migrate` refuses an `Edited`, `Unknown` or `OutOfOrder` state (the first by version) before writing anything; an invalid list is refused before reading.
- Each migration is one `transaction`: `CREATE TABLE IF NOT EXISTS schema_migrations ..`, the `INSERT` of its row, then its statements. A failing statement rolls back that migration only: `Err(Db(v, e))` means every migration before `v` is applied and `v` changed nothing.
- Two processes migrating one file: SQLite takes one write at a time; the second inserts a version the first recorded, the primary key refuses it, and its transaction changes nothing ("applied by another process meanwhile; run again").
- Two processes writing one file: a write that waits over 2 s is `Busy`, and `migrate` stops at that migration with nothing of it applied ("migration v not applied: another writer holds the database: run again").
- Append only. A change to an applied migration (any byte of its name or SQL, a statement split or joined) is `Edited`: restore it and add a migration. Removing one is `Unknown`, which is also what an older program sees on a newer database.
- `is_current` compares versions alone (two queries, no hashing), so a server or job can check the schema on every request: false when a listed migration is missing or the table has one the list lacks. An edited migration still reads current; `plan` and `migrate` refuse it, so run them at deploy (migrate.kio) and `is_current` per request.
- Not done: down migrations; timestamps (the audit log has each run, and the program has no clock); statements with parameters; more than 998 statements in one migration (a `transaction` takes at most 1,000).

## Deploy order

`is_current` is false for a database one migration ahead, so the old server is refused on every request between `migrate.kio` and the restart. `compat` and `ready` let a program say which later migrations it runs beside:

```rust
fn tolerate() -> List<Int> { [] }   // this release: none

pub fn ready(db: Db) -> Bool { sqlmigrate::ready(db, migrations(), tolerate()).unwrap_or(false) }
```

The library does not judge SQL: it cannot tell a nullable `ADD COLUMN` from a `DROP COLUMN`, so the program's author states in code which later versions it can run beside, and the list is what a reviewer reads. In order:

1. Release N tolerates the next additive migration before it exists: `tolerate() = [5]` where 5 will be a nullable or defaulted `ADD COLUMN` (a reviewer sees the promise in the diff).
2. Run `migrate.kio` from release N+1: the database is `Ahead([5])`, and release N still serves (`ready` is true).
3. Restart on release N+1 (`Current`); in its next release drop 5 from `tolerate`.

A migration nothing tolerated (a `DROP`, a rename, a `NOT NULL` column without a default) has a window instead: from `migrate.kio` until the restart the old servers answer 503 (`ready` false, `Ahead`), so migrate and restart together, or stop the old servers first. `Behind` is the other way round (a new server on an unmigrated database): run `migrate.kio`. `Diverged` never resolves itself: an edited migration, or a database from another branch.

## Adopting an existing database

A database created before migrations (a program that ran `CREATE TABLE IF NOT EXISTS ..` on start) is adopted by making migration 1 that same statement, byte for byte, with `IF NOT EXISTS`: on the old database it changes nothing and is only recorded, rows kept; on a new one it creates the table. Every later change is a new migration as usual.

```rust
const JOBS: Str = "CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, state TEXT NOT NULL)";   // the old program's DDL

fn migrations() -> List<sqlmigrate::Migration> {
  [
    sqlmigrate::Migration { version: 1, name: "jobs", sql: [JOBS] },
    sqlmigrate::Migration { version: 2, name: "jobs_error", sql: ["ALTER TABLE jobs ADD COLUMN error TEXT NOT NULL DEFAULT ''"] },
  ]
}
```

Only creation can be made idempotent this way: a later `ALTER TABLE ADD COLUMN` fails if run twice, and it is the record in `schema_migrations` that makes it run once. If the old schema differs between databases, migration 1 must be what every one of them already has; reconcile the rest in migration 2.

## Authority

Only what it is passed ([authority.txt](authority.txt)):

```
sqlmigrate::applied    : db query
sqlmigrate::compat     : db query
sqlmigrate::is_current : db query
sqlmigrate::migrate    : db query transaction
sqlmigrate::plan       : db query
sqlmigrate::ready      : db query
sqlmigrate::status     : db query
```

`check`, `hash` and the `_str` functions use no capability. A program that calls only `status`, `plan`, `compat`, `ready`, `is_current` or `applied` gets `main : db query` and can be granted `--db name=path:ro`; one that calls `migrate` adds `db transaction`.

## Cost

Two queries for `status` and `plan`, then one `transaction` per pending migration, plus a sha256 per listed migration. Three migrations on a new `:memory:` database: about 280,000 fuel for `migrate` (a `plan` inside it) and a second `migrate`. On the migrated database, `plan` is about 122,000 fuel and `is_current` about 11,600 (two queries, no sha256).

## Tests

`kio test tests.kio --grants tests.grants`: 23 tests over fresh `:memory:` databases, 3 of them properties; two run `is_current`, `status`, `plan`, `compat` and `ready` on the read-only `ro` that tests.grants grants. Among them: `compat`'s four verdicts, `ready` with `tolerate` partial and full, and a changed hash `Diverged` even when its version is tolerated (10 written mutants in [mutants](mutants)); `is_current` behind, current, ahead and on an edited migration; adopting a database from before migrations with its rows kept; `Busy` text; applying the first k then all leaves the same tables and rows as applying all at once (and a third run applies nothing); any edit to a version, name or statement, or a different split of statements, changes the hash; `check` accepts exactly the positive, strictly increasing version lists.
