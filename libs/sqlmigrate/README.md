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
Ok("applied 1, 2, 3")
$ kio run migrate.kio --db db=/tmp/notes.db
...
Ok("up to date")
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
- Append only. A change to an applied migration (any byte of its name or SQL, a statement split or joined) is `Edited`: restore it and add a migration. Removing one is `Unknown`, which is also what an older program sees on a newer database.
- Not done: down migrations; timestamps (the audit log has each run, and the program has no clock); statements with parameters; more than 998 statements in one migration (a `transaction` takes at most 1,000).

## Authority

Only what it is passed ([authority.txt](authority.txt)):

```
sqlmigrate::applied : db query
sqlmigrate::migrate : db query transaction
sqlmigrate::plan    : db query
sqlmigrate::status  : db query
```

`check`, `hash` and the `_str` functions use no capability. A program that calls only `status`, `plan` or `applied` gets `main : db query` and can be granted `--db name=path:ro`; one that calls `migrate` adds `db transaction`.

## Cost

Two queries for `status` and `plan`, then one `transaction` per pending migration, plus a sha256 per listed migration. Three migrations on a new `:memory:` database: about 280,000 fuel for `migrate` (a `plan` inside it) and a second `migrate`.

## Tests

`kio test tests.kio`: 14 tests over fresh `:memory:` databases, 3 of them properties: applying the first k then all leaves the same tables and rows as applying all at once (and a third run applies nothing); any edit to a version, name or statement, or a different split of statements, changes the hash; `check` accepts exactly the positive, strictly increasing version lists.
