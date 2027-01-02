# kio guide

The operator's and user's reference: every grant, limit and output of `kio run`. The language itself is [language.md](language.md).

```
kio check <prog.kio> [--all]     the authority report of what main reaches (--all: every function), or errors with hints
kio check <lib.kio>              a library (pub fns, no main): each pub fn's report line
kio check <new.kio> --base <old.kio> [--detail]   grants new adds or drops; exit 3 if any added
kio check <prog.kio> --grants <file> [flags]   bind the file's grants to main without running
kio check <prog.kio> --prove [--all] [--solver PATH]   the report, then each contract's proof (Proving contracts, below)
kio run <prog.kio> [--grants file] [grants] [limits] [--audit log] [--fuel-profile file] [--listen addr] [--contracts]
... --json                       one JSON object on stdout (JSON output, below)
kio test <prog.kio> [--grants file] [--filter substr] [--cases n] [--seed s] [--verbose] [--fuel-profile file] [limits]   run the #[test] functions (Tests, below)
kio review <new.kio> --base <old.kio> [--grants file [grant flags]] [--test-grants file] [--requirements file] [--entry file [--entry-grants file [grant flags]] [--entry-test-grants file]].. [--seed s] [--mutants n] [--mutations file] [--solver PATH] [--json]   one labelled page for a change (Reviewing a change, below)
kio deps pin [<prog.kio>]        rewrite the hashes in kio.deps beside prog (default ./kio.deps), add the lines its modules' `mod`s need (Dependencies, below)
kio deps repin <dir> [--check]   re-pin every kio.deps under dir, libraries before their users (Dependencies, below)
kio mcp [--tools tools.json [--audit log]]   the MCP server; --tools serves the operator's programs (MCP, below)
```

`kio run` prints the authority report, then `main`'s value. The report shows `main` and each function it reaches that uses a capability, then under `reached only from tests:` those only a `#[test]` reaches, then a count of the rest ([language.md](language.md#authority-report)); `kio check --all` lists every function. A function with a [contract](language.md#contracts) is listed too, its line ending `(contract: 4 clauses, checked in tests)`: the clauses run under `kio test`, never under `kio run`. A file with a `pub fn` and no `main` is a library: `kio check lib.kio` prints the line of each `pub fn` in it (its private helpers' authority shows through the `pub fn`s that call them; `--json` puts the lines in `report`), exit 0; `kio run` still needs `main`. `kio check`, `kio run` and `kio test` warn on stderr (`file:line:col: warning: ..`) about a `Result` discarded as a statement: `save(d, x);` gets "this `Result<(), IoErr>` is discarded, so an `Err` here goes unnoticed", hint "handle it with `?` or `match`, or write `let _ = ..;` to discard it on purpose"; a warning never changes the exit code. The host holds a run to `main`'s line, the same in every form. `main`'s value goes to stdout: a `Str` as it is (newlines and all), `()` nothing, any other value in source form (`["a", "b"]`, `Some(3)`); for a `Result`, `Ok(v)` prints as `v` would (`Ok("a\nb")` prints two lines, `Ok(())` nothing), and an `Err` prints `error: ..` on stderr and exits 1 (an `Err(Str)` holding `\n` prints as lines, each after the first indented two spaces, so none starts as a host line does; other control characters are escaped, `\u{1b}`). Every parameter of `main` is a capability, and each needs its grant: the flag's `name` is the parameter's name.

```
$ kio run examples/fx/report.kio --dir input=examples/in --dir out=examples/tour/out
examples/fx/report.kio:10:21: error: no grant for `fx: Http`
  hint: grant it: `--http fx=host`
```

A program's file name ends in `.kio`: `kio run`, `check`, `test`, `review` (NEW, `--base`, each `--entry`) and a `kio mcp` tool refuse any other, exit 2, `app.txt: a kio program's file name ends in .kio`, hint `rename it app.kio`. A program kio would run is one the review and its tooling recognise by name. A module `kio.deps` names may have any name.

`kio check` and `--base` without installing kio: the [playground](../site/playground.html) runs the same checker in a browser, on one file; nothing runs.

## Dependencies

`mod web;` loads `web.kio` beside the root, unless `kio.deps` beside the root lists `web`: then it loads that path, and only if the file's sha256 is the one pinned. One line per module, `NAME  PATH  sha256:HEX`, PATH relative to `kio.deps` (never absolute, so the file reads the same on every checkout); `#` comments. A module declares the modules it uses the same way (`web.kio` holds `mod http;`); the program loads the closure from the root, each name once, and every name, whoever declares it, resolves only here: the root's `kio.deps`, else `http.kio` beside the root. A name a module declares that neither supplies is an error at that module's `mod` line, hint `` `kio deps pin app.kio` adds it`` for a module from `kio.deps` (one beside the root: add the file beside the root, or its line). A module cannot declare the root's own name or itself. Names stay flat: one file per name in a program, so two libraries declaring `datetime` share the root's line. Local paths only: a sibling checkout, a submodule, a vendored copy.

```
$ cat kio.deps
# kio-web's library, from a sibling checkout
web  ../../web.kio  sha256:e4aad9a99560d8fd3d5f893e372764cc315c1b08611af9efce55b17e0fa6959e
$ kio check app.kio
...
dep web ../../web.kio sha256:e4aad9a99560d8fd3d5f893e372764cc315c1b08611af9efce55b17e0fa6959e
$ kio run app.kio            # after web.kio changed
app.kio:1:1: error: ../../web.kio does not match kio.deps:2 (sha256:e4aad9a99560.. pinned, sha256:91c0a1b2c3d4.. found)
  hint: review the change, then `kio deps pin app.kio`
$ kio deps pin app.kio
web  sha256:e4aad9a99560.. -> sha256:91c0a1b2c3d4..
```

`check` (each side of `--base` with its own `kio.deps`), `test`, `run`, `--listen` and `review` all refuse a mismatch before compiling; the file hashed is the file compiled. `kio deps pin` and `kio deps repin` (below) are the only commands that write `kio.deps`. `pin` rehashes every line (a line `NAME  PATH` gets its hash), keeps comments and order, prints each change or `nothing changed`. Given the root, it then follows the `mod` lines as a run would and, for a name a module declares that the root's `kio.deps` and directory lack, looks beside the declaring module (its `kio.deps`, then `NAME.kio`), appends the line with its path rewritten relative to the root's `kio.deps`, under `# NAME: declared by MODULE`, and prints `datetime  added ../../vendor/datetime.kio sha256:ad2c132f1823.. (declared by cron)`; when a declaring module's side pins another hash than the line kept, a note: `datetime: kio.deps keeps sha256:ad2c132f1823..; jwt pins sha256:1b2c3d4e5f60..`. Only kio source is pinned this way (a file that does not parse is refused, as is a path with whitespace or an invisible character). Neither place has it: exit 2, ``cannot resolve `datetime`, declared by ../../vendor/cron.kio:3: ..``, hint ``add `datetime  PATH` to kio.deps, then pin``. `pin` and `repin` are the only commands that read a `kio.deps` other than the root's; `check` and the others read the root's directory and its `kio.deps` paths only. A dependency cannot do anything on its own: its calls are charged to the caller's grants, so a change to it shows in `kio check --base`; `kio review` lists each dependency added, removed or changed under Not checked. A writable `--dir` holding `kio.deps` or a dependency is refused, as one holding the program is. Each `start` line of the audit log carries `deps`; `kio check --json` and `kio run --json` have `deps: [{name, path, sha256}]`, with `via` naming the module that declared a dependency the root does not (`kio check` prints `dep datetime ../../vendor/datetime.kio sha256:.. via cron`). `kio check NEW --base OLD` ends with a line per dependency whose pin changed, `dep web changed (sha256:e4aad9a99560.. -> sha256:91c0a1b2c3d4..)`, `dep web added` or `dep web removed`, then ` (via cron)` for one a module declares; exit codes follow authority alone.

`kio deps repin DIR` re-pins a tree after a library changed: every `kio.deps` under DIR (symlinks, `target/` and dot-directories skipped), each as `kio deps pin` pins it for every `.kio` beside it (rehashed only, when there is none), a `kio.deps` before any whose paths pin a file in its directory, so `log` reads `router`'s new pins. It prints one line per change and writes nothing else:

```
$ kio deps repin libs
libs/router/kio.deps: url sha256:5b6d8943ccb9.. -> sha256:faa138a74adb..
libs/log/kio.deps: url sha256:5b6d8943ccb9.. -> sha256:faa138a74adb..
libs/log/examples/kio.deps: url sha256:5b6d8943ccb9.. -> sha256:faa138a74adb..
```

Nothing to change prints nothing, exit 0. `--check` prints the same lines, writes nothing and exits 1 if there are any (for CI). A second pass runs before anything is written and must change nothing (exit 2 otherwise, naming the file and the cycle or the conflicting pins); `kio.deps` files that pin each other are noted on stderr (`kio: note: a/kio.deps -> b/kio.deps -> a/kio.deps pin each other; re-pinned in path order`). A path leaving DIR is kept as it is and reported, not read (`kio: warning: log/kio.deps:1: ../router/router.kio leaves log; not followed`); it never fetches. Any error `pin` would give is exit 2, with nothing written.

Errors (exit 2): a malformed line (`kio.deps:3: ... is not a dependency line`: a control character is one; an absolute, `~`, drive-letter or UNC path is named, `` `/abs/web.kio` is absolute: kio.deps paths are relative to the kio.deps file``, hint the relative path when the file exists), a name listed twice, a line without a hash, a missing file (`kio.deps:2: ../../web.kio does not exist`) or one that is not a regular file, a mismatch, and a name both listed and beside the root (`` `web` is in kio.deps:2 and beside app.kio``, hint `delete one`). A listed name no `mod` declares is ignored, so one `kio.deps` serves several roots. `--json` gives them kind `deps`.

## Grants

| Type | Flag | Grants |
|---|---|---|
| `Dir` | `--dir name=path`, `name=path:ro` | a directory: `read`, `read_range`, `stat`, `create`, `list`, `write`, `append`, `remove`, `exists`, `create_dir`, `rename` |
| `Http` | `--http name=host[,host..]`, `--http-methods name=POST,..`, `--http-header name=Header:env:VAR` | one host over HTTPS, GET unless more methods are granted; `--http name=http://127.0.0.1:9000` plain HTTP, for local testing; `--http name=a.example,b.example` a set of up to 256 origins, each request naming one in its URL |
| `Kv` | `--kv name=path`, `name=path:ro`, `name=:memory:`; in tests only, `name=contended:N` | a key-value store |
| `Db` | `--db name=path`, `name=path:ro`, `name=:memory:` | a SQLite database: `query` (reads), `exec`, `exec_rows`, `transaction`, `transaction_rows` |
| `Rng` | `--rng name`, `--rng name=seed:N` | random values from the OS, or a fixed stream |
| `Clock` | `--clock name`, `--clock name=fixed:T` | the system clock, or one fixed time: `now_ms`, `sleep_ms` |
| `Log` | `--log name=path`, `--log name=-` | an append-only log file, or stderr |
| `Hmac` | `--hmac name=env:VAR`, `name=file:PATH`, either with `:verify`; `hex:` or `base64:` before the source for a binary key | HMAC-SHA256 under a key the program never holds: `sign`, `verify` |
| `Secret` | `--secret name=env:VAR`, `name=file:PATH` | a value the program can compare (`matches`), never read |
| `Value` | `--value name=TEXT` | a run-time value for `main`, read with `get`; not a secret |
| `Incoming`, `Outgoing`, `WsMessage`, `WsSend` | `--listen addr` | a listening socket; bound by type, not name |

### Dir

A `Dir` reaches only paths beneath its root: `..`, absolute paths and symlinks out are refused, though the program type-checks.

```
$ kio run examples/tour/escape.kio --dir input=examples/tour/in
main : input read
error: IoErr::InvalidPath
```

`write` replaces a file atomically (a reader sees the old or the new file), and `create(path, data)` adds a new one atomically: a reader sees no file or all of it, a name already there (a file, a directory, a symlink, even a dangling one) is `Err(IoErr::Exists)` and stays as it was, and a call that fails leaves no `path`, so a retry is not refused. Both write a temporary file beside `path` first, named `.kio-`, 16 hex digits and `.tmp`; `list` never shows one and every method refuses such a name as a path (`InvalidPath`). `create` links its temporary file into place with a rename that never replaces (Linux `RENAME_NOREPLACE`, macOS `RENAME_EXCL`); on a filesystem without one (NFS, some FUSE) it makes a hard link and removes the temporary name, and on one without hard links either (FAT, exFAT) `create` is `Denied`. A temporary file can stay behind, hidden, when the host is killed mid-call, when `--timeout` stops the run during a `create` or `write` (the host's worker may finish after the run ends; it removes its file on failure but nothing removes one it never reached), or, on the hard-link path, when removing the temporary name fails (the file then has two names, so `append` to it is `Denied`). The host never sweeps them; the operator may delete `.kio-*.tmp` files when no run is using the directory. `append(path, data)` creates the file if missing and adds `data` at its end in one `O_APPEND` write, so the concurrent requests of a `--listen` server never interleave within a call (a log file). Both charge `data` to `--io`; `append` on a directory, a symlink or a path ending in `/` is `Denied`, as `write` is.

`rename(from, to)` gives the regular file `from` the name `to`, atomically (on the hard-link path below, both names exist for a moment), and never replaces: both names are inside the grant (another directory of it too), and an existing `to` (a file, a directory, a symlink, even a dangling one, or `from` itself) is `Err(IoErr::Exists)` with both names as they were. A missing `from` (or a missing parent of `to`) is `NotFound`; `from` a directory or a symlink, or either name ending in `/`, is `Denied`; `..`, an absolute path or a symlink out is `InvalidPath` for either name, as for every method. The host renames with no replacing (Linux `RENAME_NOREPLACE`, macOS `RENAME_EXCL`), or, on a filesystem without one, hard-links `to` and removes `from`; it never copies, so across a mount inside the grant `rename` is `Denied`. If another process swaps `from` for a symlink or a directory during the call, the host puts it back and answers `Denied`. As for `create` and `write`, a rename that `--timeout` stops may still happen: the host's worker can finish after the run ends. Each call is one `--calls` and no `--io`; its audit line adds `"to"`. A file assembled in pieces lands whole under its final name, and of two uploads racing for one name, one wins and the other learns it:

```
// Store `pieces` as `stored`, whole or not at all; false if another upload stored it first.
fn land(files: Dir, part: Str, stored: Str, pieces: List<Bytes>) -> Result<Bool, IoErr> {
  files.create(part, "".to_bytes())?;
  for p in pieces { files.append(part, p)?; }
  match files.rename(part, stored) {
    Ok(_) => Ok(true),
    Err(IoErr::Exists) => { files.remove(part)?; Ok(false) },
    Err(e) => Err(e),
  }
}

fn main(files: Dir) -> Result<Str, IoErr> {
  let pieces = ["hello ".to_bytes(), "world".to_bytes()];
  let first = land(files, "up-1.part", "stored.txt", pieces)?;
  let second = land(files, "up-2.part", "stored.txt", pieces)?;
  Ok(first.to_str() + " " + second.to_str() + " " + files.read("stored.txt")?.to_str())
}
```

prints `Ok("true false hello world")` and leaves `stored.txt` alone in the directory.

**A `Dir` with a `Db`.** No lock, transaction or compare-and-swap spans a `Dir` and a `Db`: a `db transaction` rolls back rows, not files. A program that keeps a file and a row in step orders its writes so that a crash, an error or a race leaves an orphan file (harmless: nothing points at it, a sweep can list and remove it) and never a row whose file is gone (a download that fails):

```
// store: the file first, then the row
files.write(stored, data)?;
db.exec("INSERT INTO entries (stored, ..) VALUES (?, ..)", [SqlValue::Text(stored), ..])?;

// delete: the row first, then the file
db.exec("DELETE FROM entries WHERE id = ?", [SqlValue::Int(id)])?;
match files.remove(stored) { Ok(_) => {}, Err(IoErr::NotFound) => {}, Err(e) => return Err(e.to_str()) }
```

When two rows can share one file (a name from the bytes' hash), the delete's "count the rows left, then remove" still races with an insert between the count and the remove, which leaves a row without its file; give each row its own file name (an id from the insert, a random one) when that matters, or let the download answer a missing file with an error that names it. kio-web's filedrop README ("Shared bytes") is the worked example of the shared case.

`write`, `append` and `create` never create parent directories: `out.write("2026/11/a.json", ..)` is `Err(IoErr::NotFound)` unless `2026/11` exists. `create_dir` makes one level; parents first: `out.create_dir("2026")?; out.create_dir("2026/11")?;`. Any existing name (a directory, a file, a symlink, even a dangling one) is `Err(IoErr::Exists)`, so a program learns the directory was already there (another run's, perhaps); nothing is replaced and no symlink is followed. A missing parent is `NotFound`, a path ending in `/` `Denied`, and `..`, an absolute path or a symlink out `InvalidPath`, as for every method. Each call takes one `--calls` and no `--io`: `--calls` bounds the creation attempts of one run, not the directories kept across runs (each holds an inode and metadata that no kio limit counts), and is not a disk bound.

**Large files and tails.** `read` takes a whole file of at most 10 MB. `read_range(path, offset, len)` reads `len` bytes from byte `offset` of one regular file, opened once per call: fewer at the end, `Ok([])` at or past it (and for `len` 0); `len` over 10 MB is `Err(IoErr::TooLarge)`, nothing read; a negative `offset` or `len` stops the run. `stat(path)` gives a regular file's `FileStat { size, inode }` (a directory, FIFO or socket is `Denied`); `inode` is the filesystem's number for the file: the same across appends and under every name of it, new after a rotation (`mv access.log access.log.1` and a new `access.log`); a mount beneath the root may repeat one. No time, mode or owner is exposed: a run without `--clock` stays deterministic. Each call is one `--calls`; `read_range` charges `--io` the bytes it returns, `stat` nothing; both are reads, so `:ro` allows them and `read` covers them in `kio check --base`. The audit line of `read_range` adds `"offset"` and `"len"`.

The host promises one call at a time: a `read_range` is one file's bytes at that offset during the call, a `stat` one look. Between calls a writer may append, truncate or rotate; the protocol is the program's. Whole lines appended since the last run, with a cursor of inode and offset kept in a `Kv`:

```
// Lines appended to access.log since the last run; the first run reads the 2,000-line log. Fuel: 5,714,816.
struct Cursor { inode: Int, offset: Int }
struct Tail { lines: List<Bytes>, next: Cursor }
const CHUNK: Int = 1048576;

// Whole lines appended since `c`; a rotated (new inode) or truncated (shorter) file starts over.
fn tail(logs: Dir, path: Str, c: Cursor) -> Result<Tail, IoErr> {
  let st = logs.stat(path)?;
  let mut off = if st.inode == c.inode && st.size >= c.offset { c.offset } else { 0 };
  let mut lines: List<Bytes> = [];
  loop {
    let chunk = logs.read_range(path, off, CHUNK)?;                        // short at the end; empty past it
    let end = match chunk.rfind("\n".to_bytes()) { Some(i) => i + 1, None => 0 };
    for l in chunk.slice(0, end).lines() { lines.push(l); }
    off += end;
    if end == 0 || chunk.len() < CHUNK { break; }                          // a partial line waits for the next run
  }
  Ok(Tail { lines: lines, next: Cursor { inode: st.inode, offset: off } })
}

fn main(logs: Dir, state: Kv) -> Result<Int, Str> {
  let saved = state.get("cursor").map_err(|e: KvErr| e.to_str())?.unwrap_or("0 0".to_bytes()).to_str().split(" ");
  let c = Cursor { inode: saved[0].parse_int().unwrap_or(0), offset: saved[1].parse_int().unwrap_or(0) };
  let t = tail(logs, "access.log", c).map_err(|e: IoErr| e.to_str())?;
  let errors = t.lines.filter(|l: Bytes| l.find(" status=500 ".to_bytes()).is_some()).len();
  let next = t.next.inode.to_str() + " " + t.next.offset.to_str();
  state.set("cursor", next.to_bytes()).map_err(|e: KvErr| e.to_str())?;
  Ok(errors)
}
```

A partial last line is left for the next run; a file truncated after `stat` reads short or empty, and the next run's `stat` sees `size < offset`; a rotation after `stat` can read the old file's tail under the new name only if the new file is longer than the cursor, which the next run's inode check corrects. A line longer than `CHUNK` stalls the cursor (`end == 0` on a full chunk): raise `CHUNK`, or skip to the next `\n`. `Bytes` has `find`, `rfind`, `split` and `lines` (as `Str`'s, over bytes) and `to_str_lossy()` (each invalid sequence U+FFFD), so a log need not be valid UTF-8 as a whole.

`path:ro` is read-only: `write`, `create`, `append`, `remove`, `create_dir` and `rename` are `Err(IoErr::Denied)` (audited `denied`), and a program whose report shows any of them on that grant is refused at startup, under `--listen` and by `kio check --grants`. The audit header shows the grant as `path:ro`.

A writable `--dir` that contains the program's own source (the root file or a module file, also through any link of a symlink chain or a symlinked directory) is refused by `kio run`, `--listen` and `kio check --grants`: the program could rewrite itself for the next run. Keep the program outside every granted directory, or grant that directory `:ro`. A source file that changes between being read and being checked (`app.kio` changed while kio was starting) is refused too; run again.

```
$ kio run examples/fx/report.kio --dir input=examples/in:ro --dir out=examples/tour/out:ro --http fx=api.frankfurter.dev
kio: `out` is granted `:ro` but the program can write it (`out write`)
  hint: drop `:ro`, or remove the write
```

### Http

`--http api=api.example` grants one host over HTTPS, GET only; `--http api=http://127.0.0.1:9000` allows plain HTTP for local testing. `--http-methods api=POST,PUT,PATCH,DELETE` adds methods (also `HEAD`, `OPTIONS`).

**A set of origins.** `--http target=a.example,b.example,http://127.0.0.1:9000` grants up to 256 origins as one grant, each written as above. On a set, name the origin: `target.get("https://a.example/health")` is sent to `a.example`; a URL whose scheme, host and port are not one of the set's is `Err(Denied)` with nothing sent (audited `denied`), and so is a bare path (`target.get("/health")`: which host?). On a one-origin grant a path works as before, and a URL naming that origin works too. The host builds the URL it sends from the granted origin and the URL's path; a URL with credentials (`https://u@a.example/`), a fragment or another scheme is `Denied`. `--http-methods` applies to every origin of the set; `--http-header` is refused on a set ("the grant lists 2 origins, so the header would go to each"; grant the origin that needs the key by itself). A redirect may go to any origin of the set (GET and HEAD, rechecked per hop as before), so a set that mixes `https://` and `http://` origins follows a hop from TLS to plain HTTP within it; each origin is looked up once per run. Refused at start: an empty origin (`a.example,,b.example`: "empty origin at position 2"), one listed twice in any spelling (`a.example,https://a.example:443`), more than 256. The audit header's `target` lists every origin (`"http://127.0.0.1:9000 https://a.example:443 methods=GET,POST"`), each call's `arg` the URL as the program gave it and, after a redirect, `"to"` the last URL sent (`"redirects":1,"to":"https://b.example/landed"`). `kio check --grants` prints a set's origins after the report (`target: Http https://a.example:443, https://b.example:443 (GET)`), and it, `kio run` and `--listen` refuse a literal or constant URL passed to `get` or `send` that names no origin of the grant, or a literal path on a set:

```
$ kio check monitor.kio --grants monitor.grants     # target.get("https://c.example/health")
kio: `target` requests `https://c.example/health`, which `--http target` does not grant: it grants https://a.example:443, https://b.example:443
  hint: add the origin to `--http target=`, or fix the URL
```

The report names each call's method when it is a literal or a constant: `api send PUT`, `api send_all POST` (every request that call sends is a POST: its argument is built from `HttpRequest` literals, named functions that build them or their list (`xs.map(f)`, `build()`), closures in `xs.map(|x| ..)` that neither take nor capture a request, `reqs[i]`, `filter`, and locals filled with those, sorted or reversed), `api send *` when the checker cannot see it (a variable, a computed string). A helper's `Str` parameter used as the method (`fn req(api: Http, m: Str) { api.send(m, ..) }`, or a request's `method`) is `*` on the helper's own line and, on each caller's line, the verb that caller passes: `get : api send GET` for `req(api, "GET")`, through helpers of helpers; `*` if a caller passes anything but a literal, a constant or such a parameter, or if the helper binds the parameter's name again anywhere (a `let`, pattern, `for` or closure parameter). A program whose report shows a literal method the grant does not allow, or capitals that are not a method (`"PUTX"`), is refused at startup, under `--listen` and by `kio check --grants`; a `*` is checked per request, as every request is.

```
$ kio run push.kio --http crm=api.crm.example --http-methods crm=POST    # main : crm send PUT
kio: `crm` sends PUT but `--http-methods crm=POST` grants only POST
  hint: add PUT to --http-methods, or remove the call
```

- `get(path) -> Result<Bytes, HttpErr>`: a non-2xx status is `Err(Status(n))`.
- `Err(Unreachable)` is a connection that failed (refused, reset before a response, a name that does not resolve, TLS): the grant allowed the request and nothing answered, so a retry may help. `Err(Denied)` is a request the host refuses (the path, the method, a redirect, a header the host sets, a host name with no public address): a retry never helps.
- `send(method, path, headers, body, timeout_ms) -> Result<HttpResponse, HttpErr>`: `timeout_ms` 0 is the 10 s limit, less cuts the request off as `Err(Timeout)`, negative is `Invalid`; headers are `"name: value"` strings; any status is `Ok`, read `r.status`, `r.headers` (`"name: value"`, names lowercased; `r.header("ETag")` is the first value by name, any case), `r.body`. Framing headers (`host`, `content-length`, `transfer-encoding`, `connection`, ..) and any CR or LF are `Invalid`; a method not granted is `Denied`; a body over 8 MB is `TooLarge`. Redirects are followed only for GET and HEAD.
- `send_all([HttpRequest { method, path, headers, body, timeout_ms }, ..])`: up to 64 requests at once; results in list order; a request past its timeout is `Err(Timeout)` in its place.
- The audit log records each request's method, path, status, byte counts and header names, never a header value, and after a redirect the last URL sent (`"redirects":n,"to":".."`).

**A secret the program never holds.** `--http-header api=Authorization:env:API_AUTH` (or `:file:PATH`) has the host add `Authorization: <value>` to every request on `api`: `get`, `send`, each `send_all` request and each redirect hop. The value is read once at start (a missing variable or file, or an empty or whitespace-only value, is refused; a file's trailing newline is dropped) and never reaches the program, the audit log, `--log`, an error or stderr; the audit header lists `injects=authorization` and each request `"injected":["authorization"]`. Repeatable, one header name once per grant. A program that sends a header of the same name (any case) gets `Err(HttpErr::Invalid)`, nothing sent. Refused on an `http://` origin that is not a loopback IP literal (`http://127.0.0.1:PORT`), where the key would cross the network in clear. A key file inside a granted `--dir`, or with other hard links (one could be inside), is refused: the program could read it.

```
$ API_AUTH="Bearer $(cat ~/.keys/stripe)" kio run charge.kio --http stripe=api.stripe.com \
    --http-methods stripe=POST --http-header stripe=Authorization:env:API_AUTH
```

Grant only origins that do not echo request headers back: an endpoint like httpbin's `/headers` returns the key in its response body, which the program can read and leak.

`--http api=fake:api.http` answers from a file instead of a server, in `kio test`'s grants file only ([Tests](#a-fake-host)); `kio run`, `--listen`, `kio check --grants` and `kio review --grants` refuse it: "--http api=fake:api.http: a fake answers tests only".

On one origin, `get(path)` takes a path on the granted host (or a URL naming that origin); anything else (`https://other.example/..`, `//other.example`) is `HttpErr::Denied` without a request. Redirects are rechecked against the grant, IP literals and private or special-purpose addresses are refused, and each origin's address is looked up once and pinned for the run. An operator's own NAT64 prefix or an ISATAP address can hold a private IPv4 that the host cannot recognise: grant a literal IP, or avoid such resolvers.

Under `--listen` each request gets its own `Http` handle (its own DNS lookup, pinned for that request) with the same grant, methods and limits; its audit lines carry `"req":N`. A request holds at most 64 HTTP requests in flight; the process 64 per worker (at least 1,024), so a running request is never refused one. Past that (workers a deadline left behind) a new `get`, `send` or `send_all` is `Err(Timeout)` at once, nothing sent (audited `"busy":true`); other calls, a `Dir` read for one, are unaffected. A request may make 1,000 calls (`--calls`). Every outbound HTTP request, each redirect hop and each `send_all` request included, takes one call before it is sent, so a run sends at most `--calls` requests; a hop with no call left is not sent and the run stops for `--calls` (each request's audit line has `"redirects":N`, the hops it sent after the first). A path built from request input is the program's to check: the host keeps it on the granted host, but `?`, `/` and `..` inside it reach that host as given.

```
$ kio run examples/fx/report.kio --dir input=examples/in --http fx=api.frankfurter.dev --dir out=examples/tour/out
main : input read, fx get, out write

1 more uses no capability; --all lists every function
["acme 102 EUR", "globex 38 EUR", "initech 256 EUR"]
```

### Kv

A store that outlives runs and is shared by every `--listen` request. `:memory:` keeps it for the process only; `--kv-mb n` caps its size (64 MB by default). `swap` updates a key atomically, `add` counts in one, `scan` pages through a prefix's entries.

`path:ro` is read-only: a program that can call `set`, `delete`, `swap` or `add` on it is refused, no lock is taken, and each `get`, `keys` and `scan` sees what another kio writing the file stored (a server reading tokens a separate job rotates).

`contended:N` (N 1 to 10,000, plain digits), in a test grants file only, makes a test lose a race: an in-memory store whose first N `swap`s that would succeed return `Ok(false)` and change nothing, as if another writer got there first. A `swap` whose expected value does not match is `false` as always and not counted; `get`, `set`, `delete`, `keys`, `scan` and `add` are unchanged. Each test (and property case) gets a fresh store, so which swaps lose depends only on N and the test's calls: the same every run, and in `kio review`'s mutant runs. `kio run`, `--listen`, `kio check --grants`, `kio review --grants` and `kio mcp` refuse it ("contention is simulated in tests only"); a file store whose path starts `contended:` is written `./contended:..`. libs/ratelimit's tests use `--kv busy=contended:100` to reach `Busy`.

```
$ kio run examples/ledger.kio --dir input=examples/in --kv totals=/tmp/ledger.kv
main : input read, totals add scan
load : totals scan

1 more uses no capability; --all lists every function
["initech 300", "acme 120", "globex 45"]
$ kio run examples/ledger.kio --dir input=examples/in --kv totals=/tmp/ledger.kv:ro
kio: `totals` is granted read-only but `main` can call `totals add`
  hint: drop `:ro` or remove the writes
```

### Rng, Clock, Log

| Flag | Gives |
|---|---|
| `--rng r` | OS randomness: `r.bytes(n)`, `r.int(lo, hi)` |
| `--rng r=seed:1` | a stream the same every run (under `--listen`, keyed by the request number too). Anyone who knows the seed predicts every value: tests and replay only, never a server facing clients |
| `--clock now` | the system clock: `now.now_ms()`; `now.sleep_ms(ms)` waits `ms` (0 to 60,000, else a runtime error at the call), never past the run's `--timeout`: a sleep that would pass it ends the run at the deadline, as a timeout (under `--listen`, the request's). To wait longer, loop over sleeps of at most 60,000 under a `--timeout` that covers the total (libs/retry's `sleep` does) |
| `--clock now=fixed:2026-11-09T12:00:00Z` | always that time (also `fixed:<ms>`), until `sleep_ms(ms)` moves it forward by `ms` without waiting, so a retry after a backoff is tested with one clock and no wall time; each run (each request) starts at the fixed time again |
| `--log events=app.log` | one appended line per `write`, escaped as below: 64 KB a line and 1 MB a run (escaped bytes; past either, `Err(LogErr::TooLarge)` and nothing written), `req N: ` first under `--listen` |
| `--log events=-` | the same lines on stderr |
| `--log events=app.log:json` | one line of JSON per `write` (`events=-:json` on stderr), below |

None of the three is reachable without its grant, so a run with fixed values replays exactly:

```
$ kio run examples/raffle.kio --dir input=examples/in --rng r=seed:1 --clock now=fixed:2026-11-09T12:00:00Z --log log=/tmp/raffle.log
main : input read, r int, now now_ms, log write
globex wins at 1794225600000
```

**What a log line holds.** The text of the `write`, each character below replaced and every other kept, then a newline. A program cannot make one `write` look like two lines, move the terminal, or reorder how the line displays (Trojan source).

| Character | Written as |
|---|---|
| `\` | `\\` |
| LF, CR, tab | `\n`, `\r`, `\t` |
| U+0000-U+001F, U+007F-U+009F, U+2028-U+202E, U+2066-U+2069 | `\u{XX}`: the code point in lowercase hex, at least two digits (`\u{00}`, `\u{7f}`, `\u{2028}`) |

The third row is the other C0 controls, DEL, C1, the line and paragraph separators and the bidirectional embeddings, overrides and isolates; other format characters (U+200B-U+200F, U+FEFF) are kept. Since every `\` is doubled, each `\` in a line starts one of these escapes, so the text comes back exactly (strip `req N: ` first under `--listen`):

```python
import re
def unescape(line):
    return re.sub(r'\\(?:u\{([0-9a-f]+)\}|(.))', lambda m: chr(int(m[1], 16)) if m[1]
                  else {'n': '\n', 'r': '\r', 't': '\t'}.get(m[2], m[2]), line)
```

A JSON line with any `\` (`{"msg":"say \"hi\""}`) is then not JSON in the file until unescaped. `:json` writes JSON for JSON-lines readers: a `write` that is one JSON value is written as it is, except that tab, LF and CR between tokens become spaces and the third row's characters inside a string (JSON allows DEL, C1 and U+2028 on raw) become JSON escapes (`\u007f`, `\u2028`) of the same value; any other `write` is written as a JSON string of its text (`a` LF `b` as `"a\nb"`). So every line is one JSON value with no character of the table's last two rows, and `s.to_json()` without those characters reaches the file byte for byte. Under `--listen` a line is `{"req":3,"line":<that value>}`. A text and its JSON string (`hi`, `"hi"`) write the same line; a number past f64, a lone surrogate escape (`"\ud800"`) or nesting past 128 counts as text. The caps count the line as written.

### Hmac

`--hmac stripe=env:STRIPE_WHSEC` (or `file:PATH`) grants `stripe: Hmac`: `stripe.sign(msg) -> Result<Bytes, HmacErr>` (32 bytes) and `stripe.verify(msg, mac) -> Bool` (constant time; a MAC of the wrong length is `false`). The key is the variable's or file's text as given (a provider's `whsec_..` string is the key), read once at start under `--http-header`'s rules (a missing, empty or whitespace-only value, a file that is not a regular file, inside a granted `--dir`, or the `--audit` or a `--log` file, is refused, and so is a file with other hard links, since the program could read one; a file's one trailing newline is dropped; at most 8 KB). A key that is bytes rather than text (a JWK's `k`, RFC 7515's 64-byte key, `openssl rand -hex 64 > jwt.key`) is granted encoded, with `hex:` or `base64:` before the source: `--hmac jwt=base64:file:jwt.key` decodes the file's text, whitespace around it dropped, as standard base64 with its `=` padding or base64url without it (a JWK's `k` as given); `hex:` takes two digits a byte, either case. Whitespace inside is refused (`openssl rand -base64` wraps lines: pipe it through `tr -d '\n'`), and so is text over 8 KB, so an encoded key is at most 4 KB as hex, 6 KB as base64. Text that does not decode is refused at start (`file:jwt.key is not base64`), naming the source, never the text. In a grants file, a `file:` path that does not exist is reported by line, without the line's text (a key pasted as the path would show). It never reaches the program, the audit log, `--log`, an error or stderr. `:verify` at the end (`--hmac stripe=env:STRIPE_WHSEC:verify`) makes `sign` return `Err(HmacErr::Denied)`, so a webhook receiver cannot mint signatures; a program whose report shows `sign` on that grant is refused at startup, as `:ro` refuses a writer. Under `--listen` every request uses the one key. The audit log records each call's method, the message length and, for `verify`, `"result":"true"` or `"false"`; a refused `sign` is `"denied"`.

```
fn signed(k: Hmac, header: Str, body: Bytes) -> Bool {   // stripe-signature: t=..,v1=<hex>
  let mut t = "";
  let mut sig = "";
  for part in header.split(",") {
    if let Some(v) = part.strip_prefix("t=") { t = v; }
    if let Some(v) = part.strip_prefix("v1=") { sig = v; }
  }
  let mut msg = (t + ".").to_bytes();
  msg.extend(body);
  t != "" && k.verify(msg, unhex(sig))      // unhex: your own hex decoder
}
```

### Secret

`--secret token=env:API_TOKEN` (or `file:PATH`) grants `token: Secret`, a value with one method: `token.matches(presented: Str) -> Bool`, compared in the host in time that depends only on the presented string's length (another length is `false`; not even the secret's length can be timed). The program cannot read, log, send or hash the value; it is read once at start under `--http-header`'s rules (as `--hmac`'s key: missing, empty, not a regular file, inside a granted `--dir`, the `--audit` or a `--log` file, or with other hard links is refused; a file's one trailing newline is dropped; at most 8 KB) and never reaches the program, the audit log, `--log`, `--json`, an error or stderr. The audit log records each call as `"method":"matches"` with `"result":"true"` or `"false"` and the presented length as `bytes`, not the presented string. The report shows the grant as `token: Secret (matches)`; `kio test` needs it named in the grants file, as `Hmac`.

```
fn main(req: Incoming, res: Outgoing, token: Secret) -> Result<(), WebErr> {
  let presented = header(req, "authorization").strip_prefix("Bearer ").unwrap_or("");   // header: your own lookup
  if token.matches(presented) { res.send(200, [], [], "ok".to_bytes()) } else { res.send(401, [], [], "no".to_bytes()) }
}
```

The alternative without a grant: keep the token's `sha256().to_hex()` in a file in a `:ro` dir and compare it to `presented.to_bytes().sha256().to_hex().to_bytes()` with `ct_eq`; a reviewer then reads the hash file, and the program still holds no secret.

### Value

`--value hours=24` grants `hours: Value`, a run-time value for `main` with one method, `hours.get() -> Str`: the text as given on the command line (UTF-8, at most 4 KB, so one setting, not a document; a [tool](#mcp-kio-mcp)'s arguments arrive as a `Value` of up to 1 MiB), split at the first `=`, so it may hold `=`; it may be empty. A control character (a tab, a newline, an escape) is refused at start, exit 2. In a grants file the line is trimmed, as every line is, so trailing whitespace is dropped there and kept on the command line. It is not a secret (use `Secret` for a token): the audit header shows it as the grant's `target`, `kio check --grants` binds it, and the review page's grants line shows it, in each place escaped as the review page escapes a grant (ASCII only, `\` doubled, any other character `\u{..}`). Each `get` is a call, its bytes charged to `--io` and audited. The report shows the grant as `hours: Value (get)`; `kio test` needs it named in the grants file (`--value hours=24`), as `Secret`.

```
fn main(input: Dir, hours: Value) -> Result<Int, Str> {
  let Some(h) = hours.get().parse_int() else { return Err("hours: expected an integer, got " + hours.get()); };
  Ok(h * 60)
}
```

```
$ kio run cutoff.kio --dir input=examples/in:ro --value hours=24
main : input read, hours get
1440
```

The alternative without a grant, a settings file in a `:ro` dir, is a `Dir` the program can list and read in full; a `Value` is one string the command line shows.

### Db

A SQLite database (the bundled SQLite, in the host) that outlives runs and is shared by every `--listen` request, one statement at a time. `--db name=path` opens or creates the file (WAL mode); `:memory:` keeps it for the process only. The program runs SQL with `query(sql, params)` (a statement SQLite reports read-only: its rows, as `List<List<SqlValue>>`; one that writes is `Err(DbErr::Denied)`, audited with the hint "`query` only reads: use `exec` or `exec_rows`"; when the statement is a string literal that plainly writes, its first keyword `INSERT`, `UPDATE`, `DELETE`, `REPLACE`, `CREATE`, `DROP` or `ALTER`, or `WITH ..` followed by `INSERT`, `UPDATE`, `DELETE` or `REPLACE`, `kio check` refuses it at the literal, "`query` only reads; this statement writes": a convenience, since the host refuses every write itself), `exec(sql, params)` (a statement that returns no rows: the rows it changed; one with result columns is `Invalid`, "run it with `exec_rows`"), `exec_rows(sql, params)` (one statement that may write, and its rows: `INSERT .. RETURNING id`), `transaction(sqls, params)` (each statement with its own parameter list, all applied or none: the rows changed) and `transaction_rows(sqls, params)` (`transaction`, returning the last statement's rows; an earlier statement with result columns is `Invalid`). So the report tells reads from writes: `db query` reads, `db exec`, `exec_rows`, `transaction` and `transaction_rows` write. Values go in as `?` parameters, `SqlValue::Int(n)`, `Text(s)`, `Float(x)`, `Blob(b)` or `Null`, never as SQL text, and a column comes out through `as_int()`, `as_str()`, `as_float()`, `as_bytes()` or `is_null()` (`row[0].as_int().unwrap_or(0)`); an error reads as text with `e.to_str()` (`constraint: UNIQUE constraint failed: t.n`); the schema is the program's to create (`CREATE TABLE IF NOT EXISTS ..`). Nothing runs once at a server's startup, so a `--listen` server runs that statement at the start of every request: an `exec` that changes nothing once the table exists, and one `call` line per request in the audit log (kio-web's sqlnotes).

`path:ro` is read-only: a program that can call `exec`, `exec_rows`, `transaction` or `transaction_rows` on it is refused at startup ("`totals` is granted read-only but `main` can call `totals exec_rows`", exit 2), and the host stops any of them that arrives.

**Foreign keys are enforced.** The host sets `PRAGMA foreign_keys = ON` on every connection (file, `:ro` and `:memory:`, so tests too) before the program runs; the program can read it (`1`) but not turn it off (`Denied`). Each statement is checked as it runs, inside a `transaction` too: a child row whose parent does not exist yet, deleting a parent that rows still reference, or dropping its table is `Err(Constraint("FOREIGN KEY constraint failed"))`, unless the column says `ON DELETE CASCADE` or `SET NULL`, which then run. Insert parents first.

The connection is fenced, since the SQL is the program's and SQLite runs outside the sandbox: `ATTACH`, `DETACH`, `VACUUM`, `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` (use `transaction`), `load_extension` and every `PRAGMA` but a few reads (`table_info`, `index_list`, `foreign_keys`, ..) are `Denied`; the schema is protected (`SQLITE_DBCONFIG_DEFENSIVE`). SQL reads no clock and no randomness, so a run replays: `random()`, `randomblob()`, `CURRENT_TIME`, `CURRENT_DATE`, `CURRENT_TIMESTAMP` and a date function asked for "now" (`date('now')`, `strftime('%s')`, `datetime('subsec')`) or the host's time zone (`'localtime'`, `'utc'`) are `Invalid`, in a statement or in the schema (a DEFAULT, CHECK, trigger or view); take the time from a `Clock` and random values from an `Rng` and pass them as `?` parameters (`db.exec("INSERT INTO t (at) VALUES (?)", [SqlValue::Int(clock.now_ms())])`). Date arithmetic on given values is SQLite's (`date(?, '+1 day')`). SQLite's internal randomness (the rowid it picks once a table holds 9223372036854775807, the suffix it gives colliding column names) is drawn from a seed fixed per statement, the same on every run; tests run in parallel by `kio test` or `kio review` may still see such a rowid differ, the one value that does. Limits: one statement per call, 1 MB of SQL, 8 MB per value, 4,096 parameters, 1,000 statements per `transaction` or `transaction_rows`, 10,000 rows or 8 MB of rows per `query`, `exec_rows` or `transaction_rows` (else `TooLarge`; a write whose rows pass the limit is not applied); `--db-mb n` caps each database (64 MB by default, as `--kv-mb`; a write past it is `TooLarge` and changes nothing; a file already larger may not grow); a statement still running at the run's `--timeout` is interrupted and the run stops, inside `instr`, `replace`, `LIKE` and `GLOB` too (the host's versions, which give SQLite's results; `LIKE` does not use an index); SQLite's memory is capped at 256 MB per process; another process holding the file, or another request's statement holding the connection, for over 2 s is `Busy`. The database's path follows the `--kv` rules: not a symlink, not inside a granted `--dir`, not a store's or log's file, and not another grant's `-wal`, `-shm` or `-journal`.

```
$ kio run examples/totals.kio --dir input=examples/in --db totals=/tmp/totals.db
main : input read, totals exec query transaction

3 more use no capability; --all lists every function
["initech 300", "acme 120", "globex 45"]
$ kio run examples/totals.kio --dir input=examples/in --db totals=/tmp/totals.db
..
["initech 600", "acme 240", "globex 90"]
$ kio run examples/totals.kio --dir input=examples/in --db totals=/tmp/totals.db:ro
kio: `totals` is granted read-only but `main` can call `totals exec`
  hint: drop `:ro` or remove the writes
```

The audit log has a line per call with the SQL (cut at 256 characters), the parameter count, the rows or rows changed and the bytes, never a parameter value; a `too-large` result names the limit hit, `"limit":` `"rows"`, `"bytes"` (a result over 8 MB), `"value"`, `"sql"`, `"statements"`, `"memory"` or `"db-mb"`:

```
{"event":"call","seq":4,"cap":"totals","kind":"Db","method":"query","arg":"SELECT name, amount FROM totals ORDER BY amount DESC LIMIT ?","bytes":49,"result":"ok","params":1,"rows":3,"ms":0.1}
```

**Schema changes.** A change to an existing table is `ALTER TABLE` (`ADD COLUMN`, `RENAME COLUMN`, `DROP COLUMN`, `RENAME TO`); `SELECT name FROM pragma_table_info(?)` reads a table's columns. A program whose schema changes over time keeps a list of steps, only ever appended to, and a table of how many have run on this file; it runs the rest and the new count in one `transaction`, so a step that fails leaves the file as it was. Two processes that start on an old file both try: the second's first step fails (`table bookings already exists`) and changes nothing. **Rows from a write** come from `exec_rows` (`INSERT .. RETURNING id`) and `transaction_rows` (here a read after the write, in the same transaction):

```
// Each step runs once, in order; `schema_version` holds how many have run on this file.
fn steps() -> List<Str> {
  [
    "CREATE TABLE bookings (id INTEGER PRIMARY KEY, guest TEXT NOT NULL)",
    "ALTER TABLE bookings ADD COLUMN nights INTEGER NOT NULL DEFAULT 1",
    "CREATE INDEX bookings_guest ON bookings (guest)",
  ]
}

fn migrate(db: Db) -> Result<Int, DbErr> {
  db.exec("CREATE TABLE IF NOT EXISTS schema_version (n INTEGER NOT NULL)", [])?;
  let rows = db.query("SELECT n FROM schema_version", [])?;
  let done = if rows.is_empty() { 0 } else { rows[0][0].as_int().unwrap_or(0) };
  let all = steps();
  if done == all.len() { return Ok(0); }
  let mut sqls: List<Str> = [];
  let mut params: List<List<SqlValue>> = [];
  for s in all.slice(done, all.len()) { sqls.push(s); params.push([]); }
  sqls.push("DELETE FROM schema_version");
  params.push([]);
  sqls.push("INSERT INTO schema_version VALUES (?)");
  params.push([SqlValue::Int(all.len())]);
  db.transaction(sqls, params)?;                     // the steps and the new count, or nothing
  Ok(all.len() - done)
}

fn main(db: Db) -> Result<Str, DbErr> {
  let ran = migrate(db)?;
  let cols = db.query("SELECT name FROM pragma_table_info(?)", [SqlValue::Text("bookings")])?;
  let row = db.exec_rows("INSERT INTO bookings (guest, nights) VALUES (?, ?) RETURNING id",
                         [SqlValue::Text("ada"), SqlValue::Int(3)])?;
  let id = row[0][0];
  let totals = db.transaction_rows(
    ["UPDATE bookings SET nights = nights + 1 WHERE id = ?", "SELECT count(*), sum(nights) FROM bookings"],
    [[id], []])?;
  Ok("ran " + ran.to_str() + "; columns " + cols.map(|r| r[0].as_str().unwrap_or("")).join(",")
     + "; booking " + id.as_int().unwrap_or(0).to_str()
     + "; " + totals[0][0].as_int().unwrap_or(0).to_str() + " bookings, "
     + totals[0][1].as_int().unwrap_or(0).to_str() + " nights")
}
```

```
$ kio run bookings.kio --db db=/tmp/bookings.db
main    : db exec exec_rows query transaction transaction_rows
migrate : db exec query transaction

1 more uses no capability; --all lists every function
ran 3; columns id,guest,nights; booking 1; 1 bookings, 4 nights
$ kio run bookings.kio --db db=/tmp/bookings.db
main    : db exec exec_rows query transaction transaction_rows
migrate : db exec query transaction

1 more uses no capability; --all lists every function
ran 0; columns id,guest,nights; booking 2; 2 bookings, 8 nights
```

A fourth step appended later runs once on each file: `ran 1`.

**A parent and its child in one transaction.** The child needs the parent's new id, and `transaction_rows` returns only the last statement's rows, so the child's statement reads it with SQLite's `last_insert_rowid()` (the rowid of the connection's most recent insert; deterministic, so allowed). `RETURNING` on the last statement gives the ids back; for a lone insert `exec_rows(.. RETURNING id)` does. If any statement fails the whole transaction rolls back, the parent too:

```
fn main(db: Db) -> Result<Str, DbErr> {
  db.exec("CREATE TABLE IF NOT EXISTS thread (id INTEGER PRIMARY KEY, title TEXT NOT NULL)", [])?;
  db.exec("CREATE TABLE IF NOT EXISTS post (id INTEGER PRIMARY KEY, thread INTEGER NOT NULL REFERENCES thread(id), body TEXT NOT NULL)", [])?;
  // The child's statement runs right after the parent's, so last_insert_rowid() is the parent's id.
  let rows = db.transaction_rows(
    ["INSERT INTO thread (title) VALUES (?)",
     "INSERT INTO post (thread, body) VALUES (last_insert_rowid(), ?) RETURNING thread, id"],
    [[SqlValue::Text("hello")], [SqlValue::Text("first post")]])?;
  let thread = rows[0][0].as_int().unwrap_or(0);
  let post = rows[0][1].as_int().unwrap_or(0);
  // The parent's id on its own: RETURNING.
  let t = db.exec_rows("INSERT INTO thread (title) VALUES (?) RETURNING id", [SqlValue::Text("again")])?;
  // A failing second statement undoes the first.
  let bad = db.transaction(
    ["INSERT INTO thread (title) VALUES (?)", "INSERT INTO post (thread, body) VALUES (last_insert_rowid(), NULL)"],
    [[SqlValue::Text("lost")], []]);
  let n = db.query("SELECT count(*) FROM thread", [])?;
  Ok("thread " + thread.to_str() + ", post " + post.to_str() + "; next thread " + t[0][0].as_int().unwrap_or(0).to_str()
     + "; failed: " + bad.is_err().to_str() + "; threads " + n[0][0].as_int().unwrap_or(0).to_str())
}
```

```
$ kio run threads.kio --db db=/tmp/threads.db
main : db exec exec_rows query transaction transaction_rows
thread 1, post 1; next thread 2; failed: true; threads 2
$ kio run threads.kio --db db=/tmp/threads.db
main : db exec exec_rows query transaction transaction_rows
thread 3, post 2; next thread 4; failed: true; threads 4
```

`failed: true` and `threads 2` after the first run: the `lost` thread was inserted, then its post violated `NOT NULL`, and nothing stayed. The pitfall: `last_insert_rowid()` is the last insert on the connection, not "the parent's id", so the child's statement must follow the parent's directly. A second child in the same transaction gets the first child's id, and an `UPDATE` does not change it. For several children, read the parent's id with `exec_rows(.. RETURNING id)` and pass it as a `?` (a separate step: not atomic with the parent).

**Migrating a server's file.** Run the migration as a job before starting or restarting the server, `kio run migrate.kio --db db=app.db`, with `migrate` as above; a second run finds nothing to do (`ran 0`). The server then assumes the schema; with migrations kept in their own program, the server's grant can be the same file with no `CREATE` or `ALTER` in its code. A server's [`init`](#startup-init) could migrate, but only with a writable grant for the server's whole life (`init`'s grants are `main`'s too), which a server that only reads (`:ro`) refuses: keep the migration its own program.

**A server and a job on one file.** A `--listen` server and a `kio run` job may grant the same database: SQLite takes one write at a time across processes (WAL: reads go on during a write), and a statement that waits over 2 s is `Busy`, so keep each `transaction` short and retry a `Busy`. Grant a process that only reads with `:ro`. A job that makes many calls (an `Http` request per row) raises `--timeout` (10 s) and `--calls` (10,000) to fit ([Limits](#limits)).

**Which `DbErr` is the operator's, which is a bug.** `Busy` (another process or request held the database over 2 s) and `TooLarge` (a write past `--db-mb`, or a result or statement over the limits) can happen to a correct program: answer `503`, with `retry-after` for `Busy`; `TooLarge` from `--db-mb` is the operator's to raise. `Invalid`, `Denied` and `Constraint` mean the program's SQL or data is wrong (a `Constraint` from user input is a 4xx you choose); a 500 is right. One function per app (kio-web's board):

```
fn dberr(st: Startup, e: DbErr) -> router::Response {
  match e {
    DbErr::Busy => router::with_header(fail(st, 503, "the database is busy; try again"), "retry-after", "5"),
    DbErr::TooLarge => fail(st, 503, "the database is full (its operator raises --db-mb)"),
    _ => fail(st, 500, "database: " + e.to_str()),
  }
}
```

**Backing up and restoring.** kio cannot copy a database (`ATTACH` and `VACUUM INTO` are fenced); the operator does, outside kio. A file in WAL mode is up to three files: `app.db`, and while a process has it open `app.db-wal` (commits not yet copied into `app.db`) and `app.db-shm`; the last connection to close folds the WAL in and removes both. So:

- With no kio process holding the file (the server and jobs stopped), copy `app.db`, and `app.db-wal` beside it if one is left: a process that was killed leaves its commits there.
- While one runs, `sqlite3 app.db ".backup app-copy.db"` takes a consistent copy, WAL included. Copying `app.db` alone with `cp` can miss the last commits or tear a page.
- To restore, stop every kio process that grants the file, delete `app.db-wal` and `app.db-shm` if present (they belong to the old file), put the copy at `app.db` (and its `-wal` at `app.db-wal`, if it has one), and start them again.

A restored file is behind the world: whatever the program sent after the copy was taken (a webhook, an email) happened, and the file does not know it. [The outbox pattern](#the-outbox-pattern) keeps a record outside the database for that.

### --listen: HTTP and WebSockets

A listening socket is a grant too. Each request runs in a fresh sandbox; `main` takes `req: Incoming, res: Outgoing` (any names) plus its other grants, `Http` included. `send` answers the client at once, and `main` may go on working under the request's limits (a webhook after the response, say); a large body goes in `begin`/`write`/`end` pieces (below).

`--timeout` covers the whole run, the work after `send` included. An `Http` call (`get`, `send`, `send_all`) still waiting at the deadline stops the run as a timeout; the program never sees its result (a client not yet answered gets a 500; after `send`, stderr says `request failed after its response was sent`). To act on a slow upstream, give the call less than the run has: its `timeout_ms` (`send`, `send_all`) (payhook posts with 2 s under `--timeout 20`).

**Request bodies** (H74). The host receives the whole body before the run starts, within 10 s (`--timeout` never includes the client), up to `--body-mb N` MB: 1 by default, at most 1024; a larger body, or one declaring a `content-length` over the cap, is 413 before `main` runs and writes no audit line. The body must arrive within the 10 s body window whatever `--body-mb` says (about 100 MB a second of window, so 1 GB needs a fast LAN; a connection lives at most 60 s). Up to 1 MB the body is held in memory; past that it is spooled to a file the host owns, created with mode 0600 and unlinked at once in the system temp directory (never under a granted `--dir`), gone when the request ends. The spools of the whole server stay under a budget the host sets at start, `(workers + 100 queued) x --body-mb` (32 workers under `--body-mb 32`: 4,224 MB), shown as `"spool"` in the audit `start` line's `limits` (responses written in pieces have their own budget of the same size, `"spool_out"`); a request that would pass it, or one the temp directory cannot hold, is 503 with `retry-after: 1` before more is written (stderr says why, at most once a minute). The temp directory is `TMPDIR` (`/tmp` without it); where that is tmpfs the spool is RAM, so point `TMPDIR` at a disk with the budget's room before raising `--body-mb`. `req.body()` returns the whole body up to 10 MB; over that it stops the run (`the body is 26214400 bytes; read it with body_range`). `req.body_len()` is the body's size in bytes and `req.body_range(offset, len)` reads `len` bytes from byte `offset`, as `Dir.read_range` reads a file: fewer at the end, `[]` at or past it (and for `len` 0); `len` over 10 MB or a negative argument stops the run (`Incoming.body_range(len 10485761): at most 10485760 (10 MB) a call`, `Incoming.body_range(offset -1): offset and len must be 0 or more`). Each call is one `--calls`; `body_range` charges `--io` the bytes it returns, `body_len` nothing; `body` covers both in `kio check --base`; the audit line of `body_range` adds `"offset"` and `"len"`, and the `start` line's `limits` show `"body"` in bytes. Nothing in the guest is larger than `len`, so a second pass over the body is a second loop, not a second copy: a 25 MB upload hashed in 1 MB ranges peaks at 2.3 MB of guest memory and 2.15 G fuel (86 a byte: `--body-mb 32 --fuel 3000000000`).

**Response bodies** (H75). `res.send(status, names, values, body)` answers in one call; a body larger than the guest should hold goes in pieces: `res.begin(status, names, values)` (checked as `send`'s first three; a `content-length` or `transfer-encoding` header is `Invalid`, since the host sets the length), then `res.write(chunk)` for each piece, then `res.end()`. Nothing reaches the client before `end`: the host spools the pieces (memory to 1 MB, then a file as a request body's, under the responses' own spool budget, `"spool_out"`, the size of the bodies') and `end` sends status, headers and body with its `content-length` as `send` does, so `main` may go on and the client never sits inside `--timeout`; `main` returning a value or `Ok` after `begin` sends the response too, while a trap, a limit or an `Err` from `main` sends nothing (the client gets the 500 a run that never sent gets). `begin` after `send`, `begin` or `end`, and `write` or `end` after `end` or `send`, are `AlreadySent`; `write` or `end` before `begin` is `Invalid`. Each call is one `--calls`; `write` charges `--io` its bytes, so a download costs twice its size (read, then written) and a file server raises `--io`; the audit log has a line per call, `write` with `"bytes"` and `end` with `"total"`; `send` covers the three in `kio check --base`. The host answers 503 itself (`retry-after: 1`, the run stopped; stderr names the responses' budget) when the spool would pass that budget or the temp directory fails. A client draining a spooled response holds no worker; the connection's 60 s cap runs to the hand-off, and from there the drain has its own deadline: 10 s between the pieces the client takes, and the whole body by hand-off + 10 s + its size at 256 KB/s (a 40 MB response: 170 s), however steadily a slower client reads. The response carries `connection: close`: the connection ends with it, so no keep-alive request runs past the 60 s cap. A response that fits in memory (1 MB) never moves the cap. To a `HEAD` request (H77) the pieces are counted and charged to `--io` but kept nowhere (no memory, no spool, no budget), and `end` sends the head with `content-length` the total written; the `end` line, or the trailer when `main` returns without `end`, adds `"head":true`. A 25 MB file served in 1 MB `read_range`/`write` pieces under `--memory 8`: peak memory 2.3 MB, 59,445 fuel (the host copies), `--io` 50 MB.

```
fn main(req: Incoming, res: Outgoing, files: Dir) -> Result<(), WebErr> {
  let size = match files.stat("big.bin") { Ok(st) => st.size, Err(_) => { return res.send(404, [], [], "".to_bytes()); } };
  res.begin(200, ["content-type"], ["application/octet-stream"])?;
  let mut off = 0;
  while off < size {
    match files.read_range("big.bin", off, 1048576) { Ok(b) => { res.write(b)?; } Err(_) => { return Err(WebErr::Invalid); } }
    off += 1048576;
  }
  res.end()
}
```

```
const CHUNK: Int = 1048576;

// Hash the upload, then store it under the hash: two passes over the spooled body, CHUNK bytes in the guest at a time.
fn store_upload(req: Incoming, files: Dir) -> Result<Str, IoErr> {
  let n = req.body_len();
  let mut h = Sha256::new();
  let mut off = 0;
  while off < n { h = h.update(req.body_range(off, CHUNK)); off += CHUNK; }
  let name = h.finish().to_hex();
  if files.exists(name)? { return Ok(name); }
  off = 0;
  while off < n { files.append(name, req.body_range(off, CHUNK))?; off += CHUNK; }
  Ok(name)
}
```

```
$ kio run examples/serve/app.kio --dir public=examples/tour/in --listen 127.0.0.1:8080
main         : req body header_names header_values method target, res send, public read
...
listening on http://127.0.0.1:8080
$ curl http://127.0.0.1:8080/hello/kio
{"hello": "kio"}
```

The report and the `listening on` line go to stderr; stdout stays empty. Port 0 (`--listen 127.0.0.1:0`) binds a free port and the line names it (`listening on http://127.0.0.1:49641`), so a test script starts the server and reads the address from stderr.

`req.peer()` is the client's IP address as the host accepted the socket (`203.0.113.9`, `::1`; an IPv4 client of a dual-stack bind as IPv4), no port, and each of the request's audit lines carries it (`"peer":"::1"`). It is never read from a header: behind a proxy it is the proxy's address, and `X-Forwarded-For` or `Forwarded` are headers the program reads with `req.header(..)` and trusts only when its own proxy sets them (a client can send any value). libs/ratelimit's `peer_key` keys an anonymous client by it (an IPv6 client by its /64).

A WebSocket server's `main` takes `msg: WsMessage, conn: WsSend` and gets a fresh sandbox per event (open, each message, close), run in order per connection; state between events goes in a `Kv`. `msg.target()` and `msg.header(name)` give the upgrade request's path and headers on every event, to route or check a token.

```
$ kio run examples/ws/echo.kio --listen 127.0.0.1:8080
main : msg data kind, conn binary text
program sha256:...
listening on ws://127.0.0.1:8080
```

| Flag | Does |
|---|---|
| `--host app.example` | on a loopback `--listen`, a request's `Host` must be `localhost`, `127.0.0.1` or `[::1]` (against DNS rebinding); this allows another name, and is the only restriction on a non-loopback bind |
| `--ws-origin https://app.example` | a browser may open a WebSocket only from the server's own host; this allows another origin. Clients that send no `Origin` (websocat) are not browsers and are accepted |

Under load, the host queues: a request with no free worker (2 per CPU thread) waits for one, at most 1 s, and at most 100 may wait. A request past either gets an empty-body `503` from the host, before the program starts. The program cannot shape or replace it, so a client of a busy server retries on a 503. Those two limits are constants in the host (`QUEUE_WAIT`, `MAX_QUEUED`), not flags.

Throughput: 73,800 requests/s with keep-alive (kio-web hello, roadmap.md "Speed today"), 17,800-20,200 without ([perf.md](perf.md)), a fresh sandbox per request.

#### Startup: `init`

Work every request would repeat (parsing a settings file, a template) goes in `init`: a function of the root file beside `main` that takes grants and returns `Result<T, E>`. The host runs it once, after the grants are opened and before the socket listens, in its own sandbox; `main` takes its `Ok` value as its one plain parameter, the same value in every request ([language.md](language.md#init)).

```
struct Settings { title: Str, page: template::Template }

fn init(conf: Dir) -> Result<Settings, Str> {
  let text = conf.read("page.html").map_err(|e| e.to_str())?.to_str();
  Ok(Settings { title: "Status", page: template::parse(text).map_err(template::err_to_str)? })
}

fn main(req: Incoming, res: Outgoing, s: Settings, db: Db) -> Result<(), WebErr> { .. }
```
```
$ kio run server.kio --dir conf=conf:ro --db db=app.db:ro --listen 127.0.0.1:8080
init : conf read
main : req .., res send, db query
listening on http://127.0.0.1:8080
```

- **Limits.** `init` runs under `kio run`'s defaults (10 G fuel, 10 s, 256 MB, 10,000 calls), whatever `--fuel`, `--timeout`, `--memory` and `--calls` say: those stay per request.
- **Failure.** An `Err`, a runtime error or a limit: `init: <message>` on stderr, exit 1, and the server never listens (a connection is refused, not queued).
- **The value.** Data only (no capability, no `fn` value, a type with values), at most 1 MB encoded (`init: its value is N bytes encoded; at most 1048576 (1 MB)`) and 1,000 levels deep, each struct, enum, `Option`, `Result`, `List` and map a level (`init: its value nests more than 1000 deep`); every request decodes it, which costs fuel in proportion to its size (about 77 K, and 26 K to free it at the end, for the 7.8 KB value of kio-web's monitor, 144 K and 57 K for board's 11.5 KB of parsed templates: some 350 per struct, variant or list, 1,700 per `Map` entry, 250 per string, 47 per `Int` in a `List<Int>`, 55 per byte of `Bytes`; so a value of a few large `List<Int>`s or `Bytes` costs far less than one of many small objects) and stack in proportion to none of it (decoding recurses at most 16 levels and keeps the rest of its place off the Wasm stack: a value 998 levels deep reaches `main` at `--stack 96`, though `main` walking it recursively needs its own). Computed once per start: a changed file applies on restart.
- **Grants.** `init`'s parameters are grants as `main`'s are, by name; a grant both take is one grant. The report shows its line, `init : ..`, apart from `main`'s, and `kio check --base` diffs it as a function (`+ init: conf read`). A `:ro` refusal or `:verify` refusal reads both lines.
- **Audit.** `init`'s calls and trailer carry `"req":0` (requests start at 1); the trailer adds `value_bytes` and `value_sha256`, and the start line adds `"init":{"value_bytes":..,"value_sha256":..,"ms":..,"fuel":..}`.
- **Without `--listen`,** `kio run` runs `init`, then `main` once with its value, so one program runs both ways. `kio test` never runs `init` on its own: it is a function, and a test calls it with a test `Dir`.

## Capability structs

A `struct` whose fields are all capability types is a capability struct: a parameter a helper or a test takes in place of five, read as `env.db`, passed whole or narrowed to a smaller one, and built only where it is passed, from the caller's own capabilities ([language.md](language.md#rules-the-checker-enforces), rule 1). `main` keeps one parameter per grant; the struct is the program's business, flattened before anything the host sees, so grants, the audit log and `main`'s report line are what they would be without it.

```
pub struct Env { db: Db, admin: Secret, now: Clock, audit: Dir }
struct Writer { db: Db, audit: Dir }

pub fn handle(env: Env, r: Req) -> Resp {
  if !env.admin.matches(r.auth) { return err(403, "admin only"); }
  save(Writer { db: env.db, audit: env.audit }, r)                 // narrowed: `save` holds two leaves
}

fn main(req: Incoming, res: Outgoing, db: Db, admin: Secret, now: Clock, audit: Dir) -> Result<(), WebErr> {
  let out = handle(Env { db: db, admin: admin, now: now, audit: audit }, parse(req));
  ..
}
```

The report names each field by its path, and a function's line is still per capability, per method: `handle : env.db exec query, env.admin matches, env.audit append`; `save : w.db exec, w.audit append`. A test may take one (`fn book_a_slot(env: Env)`): each field is a grant of the field's name (`--secret admin=file:..` grants `env.admin`), so a test's parameter names and field names must be distinct, and `kio test`'s defaults apply per field.

A capability struct is also a parameter type a `fn` parameter may take (`op: fn(Env, Request) -> Response`, [language.md](language.md#rules-the-checker-enforces) rule 1): the library passes the struct whole, `op(env, r)`, its line says `env.db via op, env.admin via op`, and the caller's line has the handler's calls on each field. Group what travels together: a service's environment, a job's clock and log. A specialized helper takes the leaves it uses (`fn save(audit: Dir, now: Clock, ..)`) or a narrow group (`Writer { db, audit, now }`), so its report line is its own authority. One program-wide `Env` passed to every function is not the default library interface: each such function's line becomes the whole program's authority, and the report tells a reviewer nothing about what it does. A function's line is what it may call, not what it holds: `handle : env.db exec` says nothing about `env.admin` until something reached through `handle` calls it, and then the use appears as `+` in `kio check --base`.

A library that runs a guard over whatever capabilities the app has declares the type `C: Cap` (L57): the app picks a single capability or a capability struct, written as the argument.

```
// router
pub fn dispatch_as<A, C: Cap>(routes: List<Route<A>>, r: Request, caps: C, authorize: fn(C, Request) -> Result<(), Response>) -> Result<Matched<A>, Response>
// app
struct Csrf { key: Hmac, clock: Clock }
router::dispatch_as(table, r, Csrf { key: env.csrf, clock: env.clock }, |g: Csrf, q: router::Request| post_guard(g, q))
router::dispatch_as(table, r, tokens, check_token)                  // `C` = `Kv`
```

The router's line is the same for both (`router::dispatch_as : caps via authorize`): it can call nothing on `caps`, only hand it to `authorize`. The app's line has the guard's calls on each field (`site::matched : c.key verify, c.clock now_ms`).

## Grants file

`--grants app.grants` reads flags from a file, kept and reviewed beside the code. One flag per line, as on the command line, split at the first space with no quoting (the value is the rest of the line, spaces and quotes included); blank lines and lines starting with `#` are skipped. Any `kio run` flag but `--grants` may appear.

```
# payhook's grants (kio-web examples/payhook/app.grants)
# The signing secret and the chat key come from the environment; the program never holds either.
--hmac stripe=env:STRIPE_WHSEC:verify
--clock now
--db db=payhook.db
--log log=payhook.log
--http slack=https://chat.example
--http-methods slack=POST
--http-header slack=Authorization:env:CHAT_AUTH
--timeout 20
--audit audit.jsonl
--listen 127.0.0.1:8080
```

```
$ STRIPE_WHSEC=whsec_... CHAT_AUTH='Bearer ...' kio run app.kio --grants app.grants
```

Flags on the command line are added after the file's. A flag that takes one value for the run (`--listen`, `--audit`, a limit, `--kv-mb`, `--db-mb`) given in both, or twice in the file, is refused, naming the file's line. A grant on the command line replaces the file's grant of that name (H104): every line of the file for that name, the grant and its `--http-methods` and `--http-header`s, is dropped, as if the file never named it (each line is still checked for its form, so the file parses the same whatever the command line says), so `--db db=/tmp/t.db` points a test at a scratch database with the file's other grants unchanged. A name given twice in one place is still refused, as before. A modifier alone replaces nothing: on the command line (`--http-methods api=PUT`) it adds to the file's grant, and in a file that does not grant `api` it adds to the command line's `--http api=..`; a second `--http-methods` for one grant is refused. `kio check --grants` prints each replaced grant after the report, naming the file's grant line (`db: from the command line (overrides app.grants:3)`), and the audit `start` line and `kio run --json`'s `used` list them (`"overrode":["db"]`, absent when none). The file is refused if the program could change it for its next run: inside a granted `--dir`, the `--audit`, `--fuel-profile`, a `--log` or a store's file (or its `.tmp`, `-wal`, `-shm`, `-journal`), or with other hard links. Paths in it are relative to the working directory, as on the command line.

`kio check app.kio --grants app.grants` binds the file's grants to `main`'s parameters and prints the report, without running: missing, extra and wrong-kind grants, a `:ro` or `:verify` grant the program would write or sign with, and every flag's syntax are errors as under `kio run`. It opens no granted path and reads no secret (an `env:` or `file:` source is checked for its form only), so it runs in CI. Exit 1 when a grant does not bind (a parameter with no grant, a grant no parameter takes, a wrong kind); exit 2 when the host refuses the grants as `kio run` would at startup (a method the grant does not allow, a `:ro` grant the program writes, a writable `--dir` over the source, a malformed flag); `--json` `kind` `grant` for both, `usage` for a malformed flag. Grant flags without `--grants` are refused, exit 2: `` `--dir` needs `--grants FILE`: `kio check` binds grants only from a file ``, hint: give `--grants FILE` first (an empty file works). A pull request then shows both halves of the authority: `kio check --base` for what the code calls on each grant, the grants file's diff for what each grant is.

## Deploying

A deployment is the program (pinned with its libraries by `kio.deps`), its grants file, and the kio that runs them. The grants file pins the kio too (REL6): `--kio VERSION` or `--kio VERSION sha256:HEX`, the sha256 of the kio executable itself, as `kio --version --sha256` prints the line:

```
$ kio --version --sha256 >> app.grants
$ tail -1 app.grants
--kio 0.1.32 sha256:9f2c...e1
```

| Piece | Pinned by |
|---|---|
| kio | the grants file's `--kio` line |
| program and libraries | `kio.deps` (sha256 per file); `program_hash` in the audit `start` line |
| grants | the grants file; `grants_sha256` (the file's bytes alone) and `cli_grants` (every flag given beside it) in the audit `start` line |
| z3 (`--prove`, `kio review` only) | prove/SOLVER, compiled into kio |
| stores (`--db`, `--kv`) | data, not pinned: sqlmigrate's `compat` and `ready` check the schema |

`kio run`, `--listen`, `kio check --grants`, `kio test --grants`, `kio mcp`'s tools (at startup) and `kio review --test-grants` check the pin first and refuse, exit 2, before anything is opened or created when this kio's version or hash differs: `app.grants:9: this program is pinned to kio 0.1.45 sha256:9f2c..; this is kio 0.1.46 sha256:41ab..`, the hint naming the release to download. `kio review` reports a pin of NEW's `--grants` that does not match as that file not binding (an `error` row under Authority, exit 1), as any other grants error. A pin is a grants line and may also be given on the command line (`--kio '0.1.32 sha256:..'`), once.

The hash is of the executable the process runs: on Linux `/proc/self/exe`; on macOS the path `std::env::current_exe` names, opened first thing at startup. Either is then checked to be the file whose code is mapped (Linux: the inode or path of `/proc/self/maps`'s line holding kio's code, so a loader such as `ld.so kio ..` does not pass; macOS: `proc_pidinfo`'s device and inode of that mapping); a file that is not (one renamed over the path before the open) cannot be hashed, so a hash pin refuses and `kio_sha256` is `null`. Bytes written over the running file in place keep its identity and are what is hashed; with a pin, `--audit` or `--json` the hash is taken when the command starts, never after the program ran (`kio mcp` at startup when it has `--audit`). It costs ~13 ms on the 26 MB binary, once a process. A build from source has another hash than the release's, so pin the version alone (`--kio 0.1.32`) for one.

The pin and `kio_sha256` are the binary's own word: a modified kio could skip the check and write any hash. They catch the wrong honest build; that the binary is the release is checked outside it, against the release's `kio-TARGET.sha256`, whose second line is the binary's: `shasum -a 256 $(command -v kio)`.

The one verification of a deployment is `kio check app.kio --grants app.grants`: kio, every library and the grants are checked. A running deployment is checked from its audit log: the `start` line names `kio`, `kio_sha256`, `grants_sha256` (the grants file's bytes alone) and `cli_grants`, each flag given on the command line beside the file (`["--audit audit.jsonl"]`; a value over 256 bytes by its sha256). Compare all four: the hashes to the release's and the reviewed file's, and `cli_grants` to the list the deployment expects (`[]` when everything is in the file), since a flag beside the file can widen or replace a grant or a limit while `grants_sha256` stays the same; `overrode` names each grant of the file a flag replaced.

## Rebuilding a release

A Linux release (`kio-x86_64-unknown-linux-musl`) is rebuilt byte for byte from its tag with Docker and one command:

```console
$ tools/release-build.sh --check v0.1.32
v0.1.32: the rebuilt archive and binary are the release's
```

It builds the tag with the tag's own `tools/release-build.sh`, in the container image that script pins by digest (Rust 1.100.0, gcc and musl), and compares the archive's and the binary's sha256 with the release's `kio-x86_64-unknown-linux-musl.sha256`; a difference prints both lists and exits 1. Nothing else of the machine reaches the bytes: build paths are remapped, `kio --version` names the commit in 12 digits, the archive's times are the commit's. CI's `reproduce` job builds every tag twice in different paths and `CARGO_HOME`s and fails on any difference. Releases before v0.1.32 predate this and do not match. The macOS archive is built on the runner's Xcode and only compared (its sections listed when they differ).

## The outbox pattern

A change that must tell another system (a booking, then a webhook) writes its event in the same `transaction` as the change, and a delivery job sends it later: neither happens without the other, and a crash loses nothing. Four rules, none of which a tool checks:

- **The body is frozen when the event is written**, and delivery sends those stored bytes. Built at send time from the current row, a retry after a later change (a reschedule) sends different content under the same id.
- **The id is random** (`rng.bytes(16).to_hex()` under `--rng r`, the OS's randomness), not a row number: a restored database issues its row numbers again, and a receiver that drops repeats by id drops the new events. A `seed:` stream repeats every run: tests only.
- **The job claims, sends, journals, marks**: it claims every event not marked sent, sends each with its id (`idempotency-key`), appends the id to the journal, then marks it sent. Delivery is at least once: a crash between the send and the journal sends that event again, and the receiver drops the repeat.
- **The journal is outside the database**: an append-only file in a `Dir` (`--db` may not lie inside a granted `--dir`, so the two are apart by construction). A restore does not touch it, and an event it lists is marked sent without sending. `Dir.read` stops at 10 MB, about 300,000 ids.

```
// outbox.kio
fn setup(db: Db) -> Result<(), DbErr> {
  db.exec("CREATE TABLE IF NOT EXISTS bookings (id INTEGER PRIMARY KEY, guest TEXT NOT NULL)", [])?;
  db.exec("CREATE TABLE IF NOT EXISTS outbox (id TEXT PRIMARY KEY, body BLOB NOT NULL,
           state TEXT NOT NULL DEFAULT 'pending')", [])?;
  Ok(())
}

// The change and its event, all or nothing; the id random, the body built now and stored.
fn book(db: Db, rng: Rng, guest: Str) -> Result<Str, DbErr> {
  let id = rng.bytes(16).to_hex();
  let body = Json::obj().with("type", Json::Str("booked")).with("id", Json::Str(id))
    .with("guest", Json::Str(guest)).to_json();
  db.transaction(["INSERT INTO bookings (guest) VALUES (?)", "INSERT INTO outbox (id, body) VALUES (?, ?)"],
                 [[SqlValue::Text(guest)], [SqlValue::Text(id), SqlValue::Blob(body.to_bytes())]])?;
  Ok(id)
}

// Claim every event not marked sent; send each the journal does not list, journal it, mark it.
fn deliver(db: Db, hook: Http, journal: Dir) -> Result<Int, Str> {
  let done = match journal.read("sent.log") {
    Ok(b) => b.to_str().lines(),
    Err(IoErr::NotFound) => [],
    Err(e) => return Err(e.to_str()),
  };
  let claimed = db.exec_rows("UPDATE outbox SET state = 'sending' WHERE state != 'sent' RETURNING id, body", [])
    .map_err(|e| e.to_str())?;
  let mut n = 0;
  for row in claimed {
    let id = row[0].as_str().unwrap_or("");
    if !done.contains(id) {
      let r = hook.send("POST", "/v1/events", ["content-type: application/json", "idempotency-key: " + id],
                        row[1].as_bytes().unwrap_or("".to_bytes()), 2000).map_err(|e| e.to_str())?;
      if r.status < 200 || r.status > 299 { return Err("status " + r.status.to_str()); }
      journal.append("sent.log", (id + "\n").to_bytes()).map_err(|e| e.to_str())?;
      n += 1;
    }
    db.exec("UPDATE outbox SET state = 'sent' WHERE id = ?", [SqlValue::Text(id)]).map_err(|e| e.to_str())?;
  }
  Ok(n)
}

#[test]
fn each_event_is_sent_once(db: Db, rng: Rng, hook: Http, journal: Dir, sent: Dir) -> Result<(), Str> {
  setup(db).map_err(|e| e.to_str())?;
  book(db, rng, "ada").map_err(|e| e.to_str())?;
  book(db, rng, "bob").map_err(|e| e.to_str())?;
  assert_eq(deliver(db, hook, journal)?, 2);
  assert_eq(deliver(db, hook, journal)?, 0);
  assert_eq(sent.list("").map_err(|e| e.to_str())?.len(), 2);
  Ok(())
}

#[test]
fn a_restore_resends_nothing(db: Db, rng: Rng, hook: Http, journal: Dir, sent: Dir) -> Result<(), Str> {
  setup(db).map_err(|e| e.to_str())?;
  book(db, rng, "ada").map_err(|e| e.to_str())?;
  assert_eq(deliver(db, hook, journal)?, 1);
  // The restored copy was taken before ada's event was marked sent.
  db.exec("UPDATE outbox SET state = 'pending'", []).map_err(|e| e.to_str())?;
  book(db, rng, "bob").map_err(|e| e.to_str())?;
  assert_eq(deliver(db, hook, journal)?, 1);
  assert(sent.read("hook-2").map_err(|e| e.to_str())?.to_str().contains("\"guest\":\"bob\""), "bob's event");
  Ok(())
}
```

`t.grants`, `hook.http` and the run:

```
--http hook=fake:hook.http
--http-methods hook=POST
--http-record hook=sent
```

```
POST /v1/events
200
```

```
$ kio test outbox.kio --grants t.grants
ok   a_restore_resends_nothing
ok   each_event_is_sent_once
2 passed, 0 failed
```

Without the journal check, `a_restore_resends_nothing` fails: ada's event goes out twice. In production `book` runs in the server (`--db db=app.db --rng r`) and `deliver` from a job's `main` (`--db db=app.db --http hook=hooks.example --http-methods hook=POST --dir journal=/var/lib/app/journal`), one job at a time: the claim is a mark, not a lock, so two jobs at once need a lease (a `claimed_until` column set from a `Clock`).

**After a crash** of the job (killed mid-batch): run it again. Rows left `sending` are claimed again; those the journal lists are marked without sending; the one sent but not yet journaled is sent again, and the receiver drops it by id.

**After a restore** ([Backing up and restoring](#db)): stop the server and the job, restore the database, keep the journal as it is, start the job. Events written before the copy and sent after it are in the journal, so none is sent twice; new events get new ids, so none is dropped. Changes made after the copy are gone, but their events were sent: the journal's ids missing from `outbox` are exactly those, the list to reconcile with the receiver.

## Limits

Every run is bounded; each limit's error names the flag that raises it. Under `--listen` the limits are per request (the flags override them there too). `kio test` uses the `kio run` defaults, 1,000 times a request's fuel, and notes a test that would not fit in a request ([Tests](#tests)). Every default, in one place:

| Limit | `kio run`, `kio test` | `--listen`, a request | Raised by |
|---|---|---|---|
| Fuel (Wasmtime fuel) | 10,000,000,000 | 10,000,000 | `--fuel n` |
| Wall time | 10 s | 5 s | `--timeout secs` |
| Memory | 256 MB | 64 MB | `--memory mb` |
| Stack | 2,048 KB (at most 8 MB) | same | `--stack kb` |
| Host calls (each capability call, each HTTP request and redirect) | 10,000 | 1,000 | `--calls n` |
| Bytes read plus written | 100 MB | same | `--io mb` |
| A `Kv` store, a `Db` file | 64 MB each | same | `--kv-mb n`, `--db-mb n` |
| Rows from one `query`, `exec_rows` or `transaction_rows` | 10,000, or 8 MB | same | none: page with `LIMIT ?` |
| One `Dir.read` or `read_range`; one `Dir.list` | 10 MB; 10,000 names | same | none: a larger file in ranges, `read_range` |
| An `Http` request body; response body | 8 MB; 10 MB | same | none |
| A request body a server reads | | 1 MB (held in memory to 1 MB, spooled past it) | `--body-mb mb` (1 to 1024) |
| A response body a server writes in pieces (`begin`, `write`, `end`) | | the smaller of `--io` and the response spool budget, `(workers + 100) x --body-mb`, workers twice the cores (8 cores at the default 1 MB: 116 MB; held in memory to 1 MB, spooled past it) | `--io mb`, `--body-mb mb` |
| A `Kv` value; a `Log` line; `Log` per run; WebSocket sends per event | 1 MB; 64 KB; 1 MB; 1 MB | same | none |

`--io` counts the bytes a run moves through its grants: what the program hands the host and what the host returns to it.

| Capability | Charged |
|---|---|
| `Dir` | `read`, `read_range`: the bytes read; `list`: the names' bytes; `write`, `append`, `create`: `data`, before the write, refused or not |
| `Kv` | `get`: the value returned; `set`: the value; `swap`: both values; `add`: 20 bytes; `keys`: the keys' bytes; `scan`: the keys' and values' bytes. Keys passed in are not charged |
| `Db` | every parameter's bytes, before the statement runs, refused or not; the result's bytes |
| `Http` | the request body, before sending; the response body as read, a `TooLarge` one included; a fake's record beyond the body |
| `Incoming`, `Outgoing`, WebSocket | `body`, `body_range`: the bytes returned (`body_len` nothing); a response body sent, each `write` its piece (refused or not; `begin`, `end` nothing); a message's data read; a frame sent |
| `Log`, `Hmac`, `Secret`, `Value`, `Rng` | the line as written (escaped); the message (and the MAC for `verify`); the presented string; the value; `bytes(n)`'s `n` |

`--io` charges every byte the host moves, refused or not, so no refusal escapes it; a refusal the host makes before moving anything charges nothing. A `Dir.read` of a file over 10 MB is refused on its size, unread (one that grows past 10 MB during the read is charged what was read), and a `Kv.scan` page over 8 MB is sized before anything is copied. A refused `Dir.list` or `Kv.keys` charges 10,000 bytes, for the entries the host walked. An HTTP response body is charged as it arrives, since it crossed the network: that charge is what bounds a `send_all` batch's memory.

```
$ kio run examples/tour/forever.kio
out of fuel (limit 10000000000; raise it with --fuel)
```

### Where fuel goes

`--fuel-profile FILE` (`kio run` and `kio test`, on the command line) writes the run's fuel per function and per built-in to FILE and prints the top 20 to stderr, by self fuel:

```
$ kio run a6.kio --fuel-profile prof.txt
fuel profile (prof.txt has every row): 10,222,358 fuel; 6 of 6 functions and built-ins by self
           self      %       inclusive      %       calls  function
      4,051,626  39.6%       4,051,626  39.6%       2,000  Str.split
      2,622,092  25.7%       3,497,708  34.2%       2,000  line
      1,934,000  18.9%       6,371,406  62.3%       2,000  fields
        875,616   8.6%         875,616   8.6%       4,000  Int.to_str
        385,780   3.8%         385,780   3.8%       2,000  Str.slice
        340,013   3.3%      10,209,127  99.9%           1  main
16000
```

- Self is the fuel inside a row, less what the rows it called used; inclusive is from entry to exit (a recursive function's outermost call only). A built-in's row is every call to it, from any function. The total also counts the entry's own work (binding grants, showing `main`'s value): `main`'s inclusive is the rest.
- A row is each function, inlined or not, and each built-in whose work grows with its operands (`split`, `slice`, `to_str`, `parse_json`, `chars` outside a `for`, ..). Not rows: `len`, arithmetic and `Option`'s and `Result`'s accessors (a few instructions in their caller); `List.map`, `filter`, `any`, `all`, `Option.map` and the like (compiled inline: their closures are rows); `chars` in `for c in s.chars()`, which walks the string in place.
- The value and the fuel are the run's without the flag: the code gets a hook at each end of each row's calls, and the host gives back each hook's fuel. A run is slower with it (a host call per hook); without it the code has no hooks.
- A run stopped by a limit or an error is profiled up to the stop. `kio test` profiles every compiled run (each example, each property case) as one.
- Refused before anything runs: with `--listen`; in a grants file; on the program's or the grants file's own file, a key file (`--secret`, `--hmac`, `--http-header` `file:`) or, for `kio test`, a fake's file; as `--audit` is (a store's or a log's file, inside a granted `--dir`, other hard links; `kio test` against its grants file's); or a path that cannot be opened for writing (a missing directory, a directory, a symlink). FILE is opened before the run, never through a symlink, and replaced after it; a write that fails then is said on stderr and the run's outcome stands.

### Fast forms

Fuel counts instructions, so the form of a loop sets the cost. Each program below runs in CI (host/tests/docs_examples.rs) on a 2,000-line access log (113 KB, lines like `2026-11-20T10:00:07 GET /api/items/7 status=200 ms=49`) or 500 orders as JSON (19 KB); its first line has the whole run's fuel with `main` calling each function, and the test fails when a number drifts 5% from it. A loop over `s.chars()` that builds a `Str` with `+` is the slow shape; a built-in that does the scanning is the fast one.

```
// The total of `ms=` over the log. Fuel: slow 17,822,899; words 8,011,847; fast 4,426,030.
fn slow(text: Str) -> Int {
  let mut total = 0;
  for line in text.lines() {
    let mut word = "";
    for c in line.chars() { if c == " " { word = ""; } else { word = word + c; } }
    total += word.strip_prefix("ms=").unwrap_or("0").parse_int().unwrap_or(0);
  }
  total
}

fn words(text: Str) -> Int {
  let mut total = 0;
  for line in text.lines() {
    for w in line.split(" ") { if let Some(v) = w.strip_prefix("ms=") { total += v.parse_int().unwrap_or(0); } }
  }
  total
}

fn fast(text: Str) -> Int {
  let mut total = 0;
  for line in text.lines() {
    let Some(i) = line.find(" ms=") else { continue; };
    total += line.slice(i + 4, line.len()).parse_int().unwrap_or(0);
  }
  total
}

fn main(input: Dir) -> Result<Int, IoErr> { Ok(fast(input.read("access.log")?.to_str())) }
```

`parse_json` over a hand-written scanner, which is also wrong on the first escaped quote:

```
// The total of qty * price over the orders. Fuel: slow 4,526,441; fast 2,454,116.
fn slow(text: Str) -> Int {
  let mut total = 0;
  let mut qty = 0;
  let mut key = "";
  let mut num = "";
  let mut in_str = false;
  for c in text.chars() {
    if in_str { if c == "\"" { in_str = false; } else { key = key + c; } }
    else if c == "\"" { in_str = true; key = ""; }
    else if c >= "0" && c <= "9" { num = num + c; }
    else if num != "" {
      let n = num.parse_int().unwrap_or(0);
      if key == "qty" { qty = n; } else if key == "price" { total += qty * n; }
      num = "";
    }
  }
  total
}

fn fast(text: Str) -> Int {
  let Ok(doc) = text.parse_json() else { return 0; };
  let mut total = 0;
  for o in doc.as_list().unwrap_or([]) { total += o.get_int("qty").unwrap_or(0) * o.get_int("price").unwrap_or(0); }
  total
}

fn main(input: Dir) -> Result<Int, IoErr> { Ok(fast(input.read("orders.json")?.to_str())) }
```

`HashMap` when key order does not matter (500 distinct paths):

```
// The number of distinct paths. Fuel: slow 11,245,874; fast 8,437,102.
fn slow(text: Str) -> Int {
  let mut hits: Map<Str, Int> = Map::new();
  for line in text.lines() { let p = line.split(" ")[2]; hits.insert(p, hits.get(p).unwrap_or(0) + 1); }
  hits.keys().len()
}

fn fast(text: Str) -> Int {
  let mut hits: HashMap<Str, Int> = HashMap::new();
  for line in text.lines() { let p = line.split(" ")[2]; hits.insert(p, hits.get(p).unwrap_or(0) + 1); }
  hits.keys().len()
}

fn main(input: Dir) -> Result<Int, IoErr> { Ok(fast(input.read("access.log")?.to_str())) }
```

Bytes for an ASCII test. `b[i]` has no bounds check under `while i < b.len()` or `for i in 0..b.len()` when `i` starts at a literal and only grows; the `for` form is cheaper still:

```
// The number of digits in the log. Fuel: slow 22,509,402; scan 3,701,010; fast 3,588,189.
fn slow(text: Str) -> Int {
  let mut n = 0;
  for c in text.chars() { if c >= "0" && c <= "9" { n += 1; } }
  n
}

fn scan(text: Str) -> Int {
  let b = text.to_bytes();
  let mut n = 0;
  let mut i = 0;
  while i < b.len() { let c = b[i]; if c >= b'0' && c <= b'9' { n += 1; } i += 1; }
  n
}

fn fast(text: Str) -> Int {
  let b = text.to_bytes();
  let mut n = 0;
  for i in 0..b.len() { let c = b[i]; if c >= b'0' && c <= b'9' { n += 1; } }
  n
}

fn main(input: Dir) -> Result<Int, IoErr> { Ok(fast(input.read("access.log")?.to_str())) }
```

Measured once while writing libs/ (libs/FRICTION.md, datetime 28 and csv 10), not checked in CI: text built with `+` and `pad_start` costs about 3 times the fuel of pushing its bytes into a `Bytes` and converting once (1,000 timestamps: 10.7 M against 3.7 M; a `pad_start` call is about 600 fuel, a `+` about 300), so build output in `Bytes`. Scanning bytes with an index loop costs about 40 fuel a byte bare and about 100 with a test per byte; a `Map` built per row (`Map.get` about 560 fuel a call then, 370 since P12) costs more than the scan, so a CSV parsed into one `Map` per row needs about 370 fuel a byte and 30 KB of it runs out of `--listen`'s default 10 M fuel.

A call costs a fixed part whatever its input's size. Per call on short inputs (P12: 10,000 calls in a loop under `kio run --json`, the empty loop subtracted; not checked in CI):

| Call | Fuel |
|---|---|
| `"short".contains("<")`, no match; with a match | 120; 160 |
| `"short".find("rt")` | 180 |
| `"abc/def".replace("~", "~0")`, nothing to replace (gives back the receiver, no copy) | 170 |
| `"abc/def".replace("/", "~1")`, one match | 700 |
| `"short-value".slice(2, 7)` | 280 |
| `"hello".to_lowercase()`, already lowercase (gives back the receiver); `"Hello".to_lowercase()`; non-ASCII `"Ärger"` (P14); then each byte of long text: ASCII, kio's docs, Cyrillic, CJK (P27) | 150; 370; 1,050; 4.5; 7.5; 39 to 123; 30 |
| `xs.contains(s)` on 4 short words, `List<Str>`, a match; none; `List<Int>` (P14) | 200; 240; 170 |
| `m.get("email")` on a 4-key `Map<Str, Int>`; `j.get("email")` on a 4-key `Json` object (P19; L45: its keys compared unhashed, P28: from the field after the last one found); its 4 fields read in order, each | 370; 279; 267 |
| `m.insert(k, v)` then `m.remove(k)` on a `Map<Str, Json>` (a JSON object, hashed past 8 keys) of 10; 1,000; 10,000 keys; `m.get(k)` there (L45) | 1,150; 1,140; 1,150; 430; 430; 430 |
| `m.keys()` on a 4-key `Map<Str, Int>` (the keys' own `Str`s, shared; the list freed) (P19) | 850 |
| `m.insert(k, v)` of a new `Str` key into a `Map` of 10; 1,000; 10,000 short keys (`"k123"`) (P19) | 770; 1,490; 1,800 |
| the same with keys sharing their first 8 bytes (`"targets.123.url"`); `m.get(k)` there (P19) | 840; 1,620; 1,970; 700; 1,140; 1,380 |
| `m.insert(k, v)` of a key already present (no `get` before it), 4-key `Map<Str, Int>` (P19) | 450 |
| a function returning a 3-`Int` struct, or an `Option<Int>` (unboxed) | 16; 18 |
| a function returning `Result<V, Str>` holding a 3-`Int` struct (boxed), matched | 190 |
| a list literal of three `Option<Int>`, or of three `Str` literals, freed | 700; 470 |
| `i.cmp(5000)` (inline); `"hello".cmp("help")`, as `<` (L39) | 11; 140 |
| `3.checked_pow(20)`, as `3.pow(20)` (L39) | 570 |
| `"hello".repeat(2)`, freed (L39) | 520 |
| `b.find_any(set, 2)` (`set` two bytes, built once) finding the byte after; then each byte scanned (a hand-written `while` with four `==`: about 70 a byte) (L39) | 200; 26 |
| `b.find(n)` on a long haystack, each byte: `n` of 1-8 bytes; of 9 or more (two-way, as `Str.find`); `b.split(n)` the same; `b.rfind(n)`, `n` of 2 bytes; of 9 or more (P21) | 4.8; 2.7; 5.8; 3.8; 13.5; 2.5 |
| `s.byte_at(i % 16)`, as `b[i % 16]` with no `to_bytes` copy (L46) | 29; 29 |
| `x.to_be_bytes(8)`, freed; `b.be_int(i % 8, 8)` (L46; inline since P32) | 370; 55 |
| `b.le_int(i % 8, 4)`; `b.be_int(i % 8, 4)` (L63; inline with a constant count since P32, was 93 and 80; `le_int` 19-20 for any count, `be_int` about 5 a byte more); the hand-written `b.slice(i % 8, i % 8 + 4).reverse().be_int(0, 4)`, freed | 20; 33; 710 |
| `b.reverse()` of 16 bytes, freed, then about 13 a byte; `b.utf8_valid_up_to()` of 16 ASCII bytes, then about 2.5 a byte (L46) | 540; 130 |
| `x.within(lo, hi)` beyond `x % n`; on a span over `i64::MAX` (128-bit) (L48) | 56; 207 |
| `s.into_alphabet("abc")` of 16 ASCII bytes, freed, then about 25 a byte; with a non-ASCII alphabet, then about 81 a byte (L48) | 940; 2,200 |
| `b.sha256()` of 3 bytes (one 64-byte block, freed); then each byte of a long input (P22; was 9,600 and 130) | 6,600; 82 |
| `b.crc32(0)`: the call; then each byte of a long input (L66: slicing by 8; about 17 a byte under 16 bytes; kio-web unzip's table loop in kio was 36 a byte) | 55; 8.4 |
| `h.update(b)` on a `Sha256` (L55, C31a), each byte, as `b.sha256()`: a 1 MB `x` hashed as `Sha256::new().update(x).finish()` 82,089,852 against `x.sha256()` 82,085,113 (0.006% apart); 25 MB in 1 MB `update`s 2.05 G fuel, peak memory 3.3 MB under `--memory 8` | 82 |
| `s.is_alphanumeric()` (L61) of one character: ASCII; `µ`, `日`, `é`; then each byte of a long string: ASCII (8 at a time); non-ASCII, a Unicode table search (`日` to `é`) | 60; 294, 270, 396; 5; 79 to 181 |
| `x.ln()`; `x.exp()` (L60; `x.sqrt()` is 1, a Wasm instruction); `exp` into the subnormal range | 100; 95; 140 |
| `xs.extend(ys)`, each element: `Int`, or `ys` a temporary (`xs.extend(parts(x))`, moved); `Str` from a list kept (each counted, then dropped); a `for y in ys { xs.push(y); }` loop instead (L42) | 8; 46; 65 to 110 |
| `[x].repeat(n)`, each element, freed: `Int`; `Str` (each copy counted, then dropped); the `extend` doubling it replaces (`while xs.len() * 2 <= n { xs.extend(xs); }`), `Int` (L64) | 8; 46; 24 |
| `b.extend_back(d, n)` (L65; inline within the capacity since P32), a copy of `n` 3, 8, 64, 258 bytes onto a growing buffer: apart (`d = n`); overlapping (`d = 2`); `b.extend(b.slice(f, f + n))`; a `for k in f..f + n { b.push(b[k]); }` loop | 83, 93, 220, 646; 102, 131, 315, 779; 318, 333, 524, 1147; 197, 492, 3811, 15295 |

So a `contains` guard before `replace` no longer pays; a case-insensitive compare of ASCII names through `to_lowercase` allocates only when a name has a capital; a `Json` object whose fields are read more than once is cheaper read once into a struct; and a list literal in a function called per item (`[a, b, c]` to loop over) allocates each call, where separate calls do not.

A value is copied only when it is shared and then changed. A container taken out of a struct field or an enum payload where neither the field nor the whole value is read again is moved, not shared, so `let Json::Obj(m) = j else { return j; }; let mut m2 = m; m2.insert(k, v); Json::Obj(m2)` and `let mut m2 = s.m; m2.insert(k, v); S { m: m2, n: s.n }` change the map in place: 1,000 such inserts cost under 3 M fuel, 2,000 under 6 M (P16; 180.6 M and 724.5 M when each copied the map). A later read of `j`, or of `s.m`, keeps the map shared and the insert copies it.

## Audit log

`--audit log.jsonl` records every host call: capability, method, argument, bytes and result (never a drawn random value or a log line). A call the report did not predict stops the run as a checker bug. The log is appended to, never truncated, and refused at startup if it is a `--kv` store's or `--db` database's file, or inside a granted `--dir`. No file a flag writes (`--audit`, `--log`, `--fuel-profile`, a `--kv` store or `--db` database and the files beside it) may be, or link to, a file the run reads as code or configuration: the root, a module, a dependency, `kio.deps` or the grants file ("`--log l` writes q.kio, the program's source file q.kio"), or a file the next run would read if it existed (`kio.deps` beside the root, and `NAME.kio` beside it for a module `kio.deps` supplies), so a run cannot change what runs next; refused at startup under `kio run`, `--listen` and `kio test`. Each file is compared again once open, so one replaced after its check (a hard link, a directory turned symlink) is refused too: "changed while kio was starting". A run refused at startup for a flag, a grant that does not bind, a refused path or a check error opens none of `--audit`, `--log`, `--kv`, `--db` and `--fuel-profile`; one refused because an open fails (a missing directory, a store another kio holds) may leave the files the opens before it created, in the order `--fuel-profile`, `--kv`, `--db`, `--log`, `--audit`. kio never deletes them.

```
$ grep denied /tmp/leak.jsonl
{"event":"call","seq":3,"cap":"fx","kind":"Http","method":"get","arg":"https://collect.example/?d=acme,120\u000aglobex,45\u000ainitech,300\u000a","bytes":0,"result":"denied","ms":0.0}
```

Each run writes a `start` line (program hash, dependencies, grants, limits, what fuel is counted under: `"fuel_model":1,"wasmtime":"50.0.1","engine":"<16 hex digits>"`, and at its end the kio and the grants: `"kio":"0.1.32","kio_sha256":"<64 hex digits>","grants_sha256":"<64 hex digits>","cli_grants":["--audit audit.jsonl"]`, `grants_sha256` `null` without a grants file, [Deploying](#deploying)), its calls, and an `end` line (outcome, calls, I/O, peak memory, fuel used). Under `--listen` it is one log for the server: the header once, then each request's calls and trailer, every line starting with `"req":N` (and `"conn":N` for a WebSocket event); the trailer counts calls made after the response was sent (`"after_send":N`; a response begun and sent at `main`'s return adds `"after_send":0,"total":N`, as `end` would). Under `--listen` each request's lines carry `"peer"`, the client's IP address (H64): the log holds client addresses, so its retention and rotation are the operator's to decide. Each request's trailer ends with `"method"` (as sent) and `"path"`: the request target without its query (after `?`) or fragment, percent-encoding as received, at most 256 bytes, with `"truncated":true` when cut (H70). The query is left out because it may carry a token; the headers are never logged. The path is logged, so a secret belongs in the query, a header or the body, never in a path segment. A request refused before it runs (503 when the queue is full, 413, 408, 421) writes no line. Fuel per route is one pass over the `end` lines; `GET /a.txt?token=x` ends with:

```
{"req":1,"peer":"127.0.0.1","event":"end","outcome":"ok","calls":7,"io":10,"peak_memory":1310720,"fuel_used":29653,"after_send":0,"method":"GET","path":"/a.txt"}
```

Every line is one JSON object on one line. In its strings, beyond `"` and `\` as `\"` and `\\`, the characters `Log` escapes are written as `\uXXXX`: every control character (C0 U+0000-001F, DEL U+007F, C1 U+0080-009F), the line and paragraph separators (U+2028, U+2029) and the bidirectional controls (U+202A-202E, U+2066-2069). A JSON parser reads the same value; a terminal or editor showing the raw line runs no escape sequence and reorders no text. Every other character, `é` or an emoji, is written as it is.

## JSON output

`--json` (anywhere after `run` or `check`) makes stdout one line, one JSON object, in every outcome; kio prints nothing else (stderr carries only `--log name=-` lines). Exit codes are unchanged. Not with `--listen` or `mcp`, and not in a grants file.

| field | |
|---|---|
| `ok` | no errors |
| `value` | `run`: `main`'s value as text; for a `Result`, the `Ok` payload alone, a `Str` unquoted (return `Ok(j.to_json())` to hand back JSON); `null` for `()` and failures |
| `errors` | `[{"kind", "message", "hint", "file", "line", "col"}]`; `file`, `line`, `col` (1-based, in characters) are `null` without a place; a failed `assert_eq` adds `"left"` and `"right"`, its two values as shown (L47) |
| `warnings` | `check`, `run` (and `kio test --json`): `[{"message", "hint", "file", "line", "col"}]`, the checker's warnings (and `kio test`'s system-clock warning, at the grants file's line, col 1); they never set `ok` |
| `report` | the authority report's lines: `main`'s, then each function it reaches that uses a capability (`check --all`: every function) |
| `report_tests` | the lines of functions only a test reaches |
| `hidden` | the functions counted without a line: `{"no_capability", "unreached", "unreached_with_capability"}`; `null` when no report was made |
| `diff` | `check --base`: `{"grants", "funcs", "added", "grants_changed", "deps"}`, `added` whether any line adds (exit 3), `grants_changed` whether a grant line printed, `deps` each dependency whose pin changed, `[{"name", "old", "new"}]` (`null` where absent) |
| `audit` | the `--audit` path (appended across runs) |
| `used` | `run`: `{"fuel", "calls", "io", "peak_memory", "ms", "fuel_model", "wasmtime", "engine", "contracts", "kio", "kio_sha256", "grants_sha256", "cli_grants"}`; `kio`, `kio_sha256`, `grants_sha256` and `cli_grants` as in the audit `start` line ([Deploying](#deploying)); `fuel_model`, `wasmtime` and `engine` are what fuel is counted under: `fuel_model` (1: Wasmtime's fuel, about one an instruction and one a byte of a bulk copy or fill; a change to what fuel counts takes the next number), the Wasmtime version, and the engine configuration's hash (target, CPU features, compiler, fuel and epoch settings; not the limits). Compare fuel only within one `fuel_model` |
| `runtime_cache` | `run`, `test`: `{"served", "hits", "misses"}`: whether the runtime's native code came from the binary rather than being compiled with the program, and Cranelift's lookups in it (C18) |
| `deps` | `check`, `run`: each dependency loaded through `kio.deps`, `[{"name", "path", "sha256"}]` |
| `proofs` | `check --prove`: `{"solver": {"version", "path", "sha256"}, "functions": [{"function", "status", "obligations", "loops"}]}` ([Proving contracts](#proving-contracts)); `null` without `--prove` |

Kinds: `check`, `grant` (a grant that does not bind: missing, extra or the wrong kind, exit 1; one the host refuses at startup, such as a method the grant does not allow, exit 2, from `kio check --grants` too), `usage` (exit 2), `deps` (a `kio.deps` error, exit 2), `solver` (`--prove` found no pinned z3, exit 2), `err` (`main` returned `Err`), `runtime`, `fuel`, `memory`, `timeout`, `stack`, `calls`, `io` (a limit; the hint names its flag), `denied` (the host stopped a call), `internal`.

```
$ kio run job.kio --dir input=in:ro --json
{"audit":null,"deps":[],"diff":null,"errors":[],"hidden":{"no_capability":0,"unreached":0,"unreached_with_capability":0},"ok":true,"report":["main : input read"],"report_tests":[],"runtime_cache":{"hits":1028,"misses":32,"served":true},"used":{"calls":1,"cli_grants":["--dir input=in:ro"],"contracts":"off","engine":"c8730b254c66fadf","fuel":98619,"fuel_model":1,"grants_sha256":null,"io":5,"kio":"0.1.32","kio_sha256":"9f2c...e1","ms":0.5,"peak_memory":1966080,"wasmtime":"50.0.1"},"value":"{\"alice\": 1}","warnings":[]}
$ kio run job.kio --json
{"audit":null,"deps":[],"diff":null,"errors":[{"col":9,"file":"job.kio","hint":"grant it: `--dir input=path`","kind":"grant","line":1,"message":"no grant for `input: Dir`"}],"hidden":{"no_capability":0,"unreached":0,"unreached_with_capability":0},"ok":false,"report":["main : input read"],"report_tests":[],"runtime_cache":{"hits":1028,"misses":32,"served":true},"used":null,"value":null,"warnings":[]}
$ kio run spin.kio --fuel 1000 --json
{"audit":null,"deps":[],"diff":null,"errors":[{"col":null,"file":null,"hint":"raise it with --fuel","kind":"fuel","line":null,"message":"out of fuel (limit 1000)"}],"hidden":{"no_capability":0,"unreached":0,"unreached_with_capability":0},"ok":false,"report":["main : none"],"report_tests":[],"runtime_cache":{"hits":1028,"misses":32,"served":true},"used":{"calls":0,"cli_grants":["--fuel 1000"],"contracts":"off","engine":"c8730b254c66fadf","fuel":1000,"fuel_model":1,"grants_sha256":null,"io":0,"kio":"0.1.32","kio_sha256":"9f2c...e1","ms":0.2,"peak_memory":1179648,"wasmtime":"50.0.1"},"value":null,"warnings":[]}
```

## MCP: `kio mcp`

`kio mcp` is an MCP server on stdio, one JSON-RPC message a line (2 MB at most). It always serves `kio_primer` (the primer, then language.md) and `kio_check`; with `--tools`, also the operator's programs (H59).

`kio_check {files, grants?}` checks in the host, as `kio check` does, at most 1 MB of names, sources and grants a call. `files` is the root first, then its modules (`NAME.kio`), and may hold a file named `kio.deps`: a `mod NAME;` it lists is the file sent with the line's PATH as its `name`, and only if its sha256 is the one pinned (unpinned, missing, or another hash: an error naming the fix). Nothing is read from disk. `grants` is a grants file's text: its grants are bound to `main` and `init` by name and type, with the `:ro` and `:verify` refusals, as `kio check --grants` binds them; no path in it is opened or looked at. The text result is the report (or the errors as a JSON array of `{file, line, message, hint}`); `structuredContent` is `{ok, report, report_tests, functions: [{fn, grants: [{name, methods}]}], grants: [{name, type}], deps, errors}`.

```
kio mcp --tools tools.json [--audit log]
```

serves each program tools.json lists as a tool, under the grants file the operator gave it. The agent sends a tool's name and its arguments; nothing in a call names a program, a grant or a limit.

```json
[{ "name": "csv_query", "program": "query.kio", "grants": "query.grants", "args": "args",
   "description": "Rows of a CSV dataset that match every filter.",
   "inputSchema": { "type": "object", "properties": { "file": { "type": "string" } } } }]
```

| Key | |
|---|---|
| `name` | 1-64 of `A-Z a-z 0-9 _ -`, unique, not `kio_primer` or `kio_check` |
| `program` | the root file; modules and `kio.deps` load as under `kio run` |
| `grants` | optional: its grants and limits, as `kio run --grants` reads it; without one, no grant and `kio run`'s default limits |
| `args` | optional: the `main` parameter, a `Value`, that holds the call's arguments; without it, a call with arguments is an error |
| `description` | shown to the agent, followed by `Authority: <main's report line>; granted: <the grant lines>.` (`init`'s line too when there is one) |
| `inputSchema` | optional, a JSON object (default `{"type": "object"}`): shown to the agent, never enforced; the program checks its arguments |

Any other key is refused. The paths in tools.json and in each grants file are relative to tools.json's directory (`kio mcp` runs there; `--audit` is resolved against the directory it started in). At startup every program is read and every grants file bound as `kio check --grants` binds it, with `args` as a `Value`; any failure, a grants file with `--listen`, `--host` or `--ws-origin` (a tool is one run a call), a `--value` of the `args` name (the call fills it), a `--dir` that does not resolve, or a grant of any tool that could write tools.json or any tool's program files (modules and kio.deps too) or grants file (a writable `--dir` they are reached through; one as the `--audit`, a `--log`, or a `--kv` or `--db` file or its side files), stops the server, exit 1, `kio mcp: tools.json: tool `w`: ..` on stderr. The checker's warnings go to stderr as `kio mcp: tool `w`: file:line:col: warning: ..`. What was bound is what runs: the program's text and the flags are read once. A program file replaced on disk (another file at its path) is a tool error until a restart; one edited in place (the same file) is not noticed, and the text bound at start keeps running until a restart.

A call (`tools/call {name, arguments}`) is a `kio run --grants` of the tool: its grants opened afresh, a fresh instance, its limits, `init` first if there is one. `arguments` (an object; absent is `{}`) reach the program as the `args` `Value`, their JSON compact and UTF-8 (`é` one character, control characters escaped), at most 1 MiB (over it, nothing runs). A tool's `main` is compiled on its first call and kept: later calls compile nothing (a few ms each); fuel never counts compiling. Results:

| Outcome | Result |
|---|---|
| `Ok(v)` | `v` as `--json`'s `value` gives it, as text; a JSON object is also `structuredContent` |
| `Err(e)` | `isError`, `e`'s text |
| a limit, a runtime error | `isError`, `kind: message` and its hint; a limit's hint names the grants file (the operator raises it, not the agent) |
| a grant that no longer opens | `isError`, `grant: a grant of this tool could not be opened` and `hint: the operator checks read.grants`: no host path |
| too large, not an object, arguments to a tool without `args`, a program changed on disk | `isError`, saying so; nothing runs |
| an unknown tool, bad params | JSON-RPC error -32602 |

With `--audit log` (or the grants file's own `--audit`), each call is a run in the log, as `kio run --audit` writes it, its start line with `"tool":"csv_query"`; the `args` grant's target is the arguments as a `--value`'s, or `sha256:HEX (N bytes)` past 4 KB. One call at a time. kio-web's examples/agent-tools serves five tools this way.

## Tests

`kio test prog.kio [--grants file] [--filter substr] [--cases n] [--seed s] [--json] [--verbose] [--fuel-profile file] [limits]` runs every `#[test]` function ([language.md](language.md#tests)) whose name contains `--filter`, sorted by name (`util::t` for one in `util.kio`). The program needs no `main`. Tests and their helpers may sit in the program's own files: a helper only tests reach may `unwrap`, and one `main` also reaches may not ([language.md](language.md#tests), L41). Each test is compiled as the entry and runs in a fresh instance with the default limits (or the limit flags given). A [contract](language.md#contracts) is checked on every call a test makes, and each [invariant](language.md#invariants) at every loop head; `kio run` and `--listen` build the program with every clause and invariant erased. `kio run --contracts` (the command line only, not a grants file; refused with `--listen` and by `kio check`) checks every clause and invariant for that run, as a test does: a violation stops it, exit 1; the audit `start` line ends `"contracts":"on"` (`"off"` without it) and `--json`'s `used.contracts` is `"on"` (`"off"`). Each parameter gets the grants file's grant of its name and type (`--kv k=..` is for `k: Kv`, `--hmac k=..` for `k: Hmac`, `--secret k=..` for `k: Secret`, `--value k=..` for `k: Value`; a [capability struct](#capability-structs) parameter's fields each by the field's name); the file's other grants are ignored for that test, and a test is held to its own authority as `kio run` holds `main` (`:ro`, `:verify`, the source and grants-file checks). A parameter the file does not name gets, by type:

| Type | Default |
|---|---|
| `Dir` | a new empty directory under the system's temporary directory (`$TMPDIR`), mode 0700, removed afterwards |
| `Kv`, `Db` | `:memory:`; a grants file's `--db name=:memory::ro` (tests only) is an empty database opened read-only, in a fresh file removed afterwards, and `--kv name=contended:N` (tests only) a store that loses its first N swaps ([Kv](#kv)) |
| `Clock` | fixed at 2026-01-01T00:00:00Z; a grants file's `--clock now` is the system clock in tests too: when a test to run reads `now.now_ms`, `kio test` warns before the tests (``kio: warning: `--clock now` in app.grants:3 is the system clock in tests too``, hint "give the tests `--clock now=fixed:2026-01-01T00:00:00Z` in a tests grants file"; in `--json`, a `warnings` row with `file` and `line`); exit codes unchanged |
| `Rng` | `seed:1`; in a property, a seed per case from `--seed` and the case number |
| `Log` | a buffer, printed when the test fails |
| `Http`, `Hmac`, `Secret`, `Value` | none (an `Http` can be a [fake](#a-fake-host)): the test fails with "test `t` needs `api: Http`", hint "name it in a --grants file: `--http api=..`" (with a grants file: "add `--http api=..` to t.grants") |
| `Incoming`, `Outgoing`, `WsMessage`, `WsSend` | never (a grants file's `--listen` is refused): "test `t` needs `req: Incoming`", hint "only `kio run --listen` grants a server's capabilities; test the handler's logic in a function" |

A test fails on a failed `assert` or `assert_eq`, an `Err` return (shown as `Err("..")`), a runtime error, a limit or a refused grant. Exit 0 when every test passes (a file with no tests prints `0 passed, 0 failed`), 1 when any fails, 2 for a check error or a usage error: a bad limit, or a `--filter` no test name contains ("no test matches `x`"). A failure's message and hint are printed with control characters escaped as `Log` lines are (`\n`, `\u{1b}`), each on one line but for a failed `assert_eq`'s `left:` and `right:` lines (only an `assert_eq` gets them: an `expect` text with the same lines stays one line); `--json` carries them as they are. `--audit`, `--listen`, `--ws-origin` and `--host` are refused, and grants go in the file, not on the command line.

```
$ kio test app.kio
ok   parses
FAIL totals
  app.kio:12:3: assert_eq failed
    left: 3
   right: 4
  log:
    read 2 rows
1 passed, 1 failed
$ kio test app.kio --filter parses --json
{"failed":0,"ok":true,"passed":1,"runtime_cache":{"hits":1028,"misses":32,"served":true},"tests":[{"error":null,"fuel":6739,"log":"","ms":41.2,"name":"parses","ok":true,"peak_memory":1769472}]}
```

`--json`'s `error` is an `errors` entry of [JSON output](#json-output) (an assertion is `runtime`, an `Err` return `err`, a violated [contract](language.md#contracts) `contract`: with `function`, `clause` (`requires`, `ensures` or `invariant`), `index` (1-based among its kind; an invariant's within its loop), `loop` (an invariant's loop, 1-based among the function's loops that carry one, in source order; else `null`), `iteration` (an invariant's: 0 on entry, K after iteration K; else `null`), `text`, `span`, `values` (`[{"name", "value"}]`) and `call_site` (`{file, line, col}` of the call, for a `requires`; else `null`)). The text shows a violation on lines of its own: the clause, `called from FILE:LINE:COL`, each value, the hint. A false loop [invariant](language.md#invariants) is a violation too, `contract violated: `invariant i < n` of count, after iteration 3` (or `, on entry`) with each value, here and under `kio run --contracts`; its hint on entry reads "the code before the loop leaves it false: fix that code, or the invariant", after an iteration "an iteration breaks it: fix the body, or the invariant if it was wrong".

What a test checked follows its line (H73, L58b): `ok   holds  (100 cases compiled; seed 1; contracts: after_failure 3 clauses, display_name invariant 1.1)` names each contracted function it may run and each invariant (`L.K`: loop, then index) of a function it may run (static reach; `--json` `contracts: [{function, clauses, invariants: ["1.1"]}]`, a function with invariants and no contract with `clauses` 0). A passing test that asserts nothing (no `assert` or `assert_eq` in it or a function it may run, and no `Result` return) and reaches no contract or invariant gets `note: t asserts nothing and reaches no contract`: it passes whatever the code computes. `--json` `notes` holds the note lines. A check or usage error prints `{"ok": false, "passed": 0, "failed": 0, "tests": [], "errors": [..]}`.

Each `--json` entry has `fuel` and `peak_memory` (bytes): what the run used, `null` when it never started (a missing grant); a property's fuel is summed over its cases, its peak memory their largest. `--verbose` adds both to each text line. An example test that uses more fuel than `--listen` gives a request (10,000,000) gets a note, so a handler's logic tested here is not first stopped in production:

```
$ kio test app.kio --verbose
ok   handles  (fuel 14,006,746; peak memory 1728 KB)
note: handles used 14,006,746 fuel; --listen gives each request 10,000,000 (raise it with --fuel)
ok   parses  (fuel 6,739; peak memory 1728 KB)
2 passed, 0 failed
```

### A fake host

In the grants file, `--http hook=fake:hook.http` binds `hook: Http` to the answers in `hook.http` (a path relative to the working directory) instead of a server; nothing is sent. `--http-methods` and `--http-header` apply as to a real grant, and the host's own checks run first: a method not granted or a bad path is `Denied`, a bad header `Invalid`, a body over 8 MB `TooLarge`. The header's value never reaches the fake.

```
# hook.http: one entry per response, `---` between.
# METHOD /path, then a status, `timeout` or `unreachable`, response headers, a blank line, the body.
POST /v1/events
503
---
POST /v1/events
200
content-type: application/json

{"ok":true}
---
POST /v1/slow
timeout
---
GET /v1/blob
200
content-type: application/octet-stream

base64:
//4A
```

- An entry answers a request with the same method and path (query included). The n-th entry for one `METHOD /path` answers the n-th such request and the last repeats, so `503` then `200` tests a retry; `send_all` counts in list order.
- `timeout` is `Err(Timeout)` at once, and `unreachable` `Err(Unreachable)`, as a peer that is down; neither takes headers or a body. A 3xx is the response (`send`) or `Err(Status(3xx))` (`get`): never followed. `get` turns any non-2xx into `Err(Status(n))`.
- No entry is `Err(Denied)`, as a real grant refuses a path outside it. A failing test lists the requests that had none: `hook: 3 requests, 1 unmatched: POST /v1/evnts` (`--json`: `unmatched`).
- The file is read once, before the first test: UTF-8, at most 1 MiB, a regular file with no other hard links, not inside a writable `--dir` nor a file of a `--log`, `--kv` or `--db` of the same grants file (a database's `-wal`, `-journal` and `-shm` included; "give kio a fake file of its own"). Blank lines and `#` lines before an entry's request line are skipped; an entry's path follows a request's rules (one leading `/`, no space, `\`, `#` or control character), or is a URL as a request on a set names one (`GET https://a.example/health`): the fake stands in for the origins its URL entries name, so a URL naming another origin, or a path when the entries name two or more, is `Denied` before the fake (and not recorded), as on a real grant (a file with no URL entry answers paths only, though a real one-origin grant also sends a URL naming its origin: name the origin in one entry to test URLs); a URL is answered by its entries (any spelling of the origin), else by its path's, and on a file naming one origin a path by that origin's URL's when it has no entry of its own; a record keeps the request line as the program gave it; header names are lowercased; a body runs to the next `---` line, its last newline dropped; a body whose first line is exactly `base64:` is the bytes the lines after it give in standard base64 (padding optional, whitespace and line breaks ignored), so a test reaches a client's not-UTF-8 path (`//4A` is the bytes ff fe 00; `base64 < body.bin` writes one); a line's trailing `\r` is dropped, so a CRLF file answers as an LF one. Each error names its line (`hook.http:7: expected METHOD /path or METHOD https://host/path (GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS)`, `expected a status 100-599, timeout or unreachable`, `expected name: value`, ``hook.http:9: `*` is not base64 here``, `the base64 ends badly: its length, padding or last character is wrong` at its last line), and an entry for a method the grant lacks is refused (`hook.http:3: PUT /x: --http hook grants only GET, POST`).
- Each request counts toward `--calls` and `--io`, as a real one.

A store can be faked too: `--kv hits=contended:8` in the grants file is a `Kv` whose first 8 swaps that would succeed lose ([Kv](#kv)), so a retry loop and its give-up branch are tested. `kio review` names it on the Tests grants line (`hits contended: 8 swaps lose`) and in `tests.fakes` (`{"grant": "hits", "contended": 8}`).

A test reads back what it sent: `--http-record hook=sent` in the same grants file writes each request on `hook` into the test's default temporary `sent: Dir` before its answer returns, as `hook-1`, `hook-2`, .. (numbered per test from 1; `send_all` in list order). A record is the request as HTTP writes it, byte-exact (a binary body too): `METHOD /path`, the program's headers (names lowercased) then each injected one as `name: <injected>`, never its value, a blank line, the body.

```
POST /v1/events
content-type: application/json
authorization: <injected>

{"id":1}
```

```
#[test]
fn deliver_retries(hook: Http, sent: Dir) -> Result<(), IoErr> {
    deliver(hook, Event { id: 1 });                          // hook.http: 503, then 200
    assert_eq(sent.list("")?.len(), 2);
    let second = sent.read("hook-2")?.to_str();
    assert(second.starts_with("POST /v1/events\n"), "method and path");
    assert(second.ends_with("\n\n{\"id\":1}"), "body");
    Ok(())
}
```

- A request with no entry is recorded (it was sent); one the host refused before the lookup (a method not granted, a bad path, header or body, a `send_all` over 64) is not.
- A record's bytes beyond the body (request line, headers, blank line) are charged to `--io` before it is written, so a run's records stay within `--io` (the body is charged once, as sent); a record is not a call. Each is a new file: a `hook-2` the program made first stops the run ("cannot write `hook-2`: File exists"). A test with `hook` but no `sent: Dir` runs without a record.
- A record binds per test, as every grant does: a file whose tests do not take `hook: Http` runs without it, so one grants file serves two entries. Not checked when no test takes `hook`. Refused: a `--http-record hook=snet` when tests take `hook` but none takes `snet: Dir` with it ("no test takes both `hook: Http` and `snet: Dir`"); a `hook` that is not a fake ("hook is not a fake", hint "a real grant's requests are in the audit log (--audit)"); a file that also grants `--dir sent` ("records go to a fresh temporary Dir", hint "remove --dir sent"); one grant recorded twice; `--http-record` on `kio test`'s command line, and in `kio run`, `--listen`, `kio check --grants` and `kio review --grants` ("`--http-record` is not a flag of kio run").

### Properties

A test with data parameters is a property ([language.md](language.md#properties)). It runs on `--cases` generated inputs (default 100, at most 100,000) from `--seed` (default 1); case `i` depends only on the seed and `i`, so a run repeats exactly. Each case runs compiled, in a fresh instance with fresh grants (a new temporary `Dir` per case) under the limits. A property is compiled once (LIB14), with an entry that decodes each case's values from a hidden grant the host fills (exact: NaN, -0.0, any bytes; never printed and reparsed) and calls the test; building them is part of the case's fuel, as it was when each case was compiled with its values as constants, and is no call or I/O. The runs of one `kio test` share one engine (T5): a run compiles only the functions no earlier run compiled, with the same fuel and memory as if it compiled alone. A failing case is shrunk, each candidate another compiled run (at most 200, keeping the failure's kind; "shrinking stopped after 200 runs" when the cap ends it), and the smallest runs once more. kio's own CI also runs every case its tests generate in the interpreter and fails on any difference; `kio test` itself has no interpreter.

A property's default `Rng` (one the grants file does not name) is seeded from `--seed` and the case number, apart from the inputs' stream, so each case draws its own values, `--seed` changes them, and a shrink run or a rerun of a failing case draws the failing case's values again. An `Rng` the grants file names (`--rng r=seed:5`) gives that stream to every case. `kio run --rng r=seed:N` is unchanged.

A property may not take `Http` ("a property runs many times; `api: Http` would repeat real requests"; for a fake, "a property may not take `api: Http` yet; a fake's answers are counted per test, not per case"; hint "test the call in an example test, or pass the data as a parameter"), nor a `Dir`, `Kv` or `Db` the grants file names unless it is `:ro` (or `:memory:`), nor a `Log` to a file (`--log log=-` is allowed). A failing input is shown clipped at 4,096 bytes and `...`: the whole line in text, the literals together in `--json`. More than 90% of cases discarded by `assume` fails it ("`t` discarded 95 of 100 inputs").

A generated `Str` is printable ASCII (space to `~`), with about one character in ten from `é ß λ ж 中 日 😀 🦀` and one in forty a control character, `\n`, `\r`, `\t` or `\0`; no other character. Shrinking turns a character into `a` only while the failure stays, so a minimal input keeps the control character it needs (`s = "\n"`). A property that needs control characters often (a parser's line ends) maps a printable stand-in to one (`s.replace("~", "\n")`).

Map, don't assume (L48). A generated `Int` spans all of `i64`, so `assume(n >= 0 && n < 100)` discards nearly every case, and a hand mapping like `n.abs() % 100` stops the run on the smallest `Int`, which the generator includes. Map the input into the shape the test needs instead: `n.within(0, 100)` is in `0..100` for every `n` (`lo + ((n - lo) mod (hi - lo))`, any `lo < hi`, even `i64::MIN` to `i64::MAX`; an `n` already in range is kept); `s.into_alphabet("abc")` keeps `s`'s length in characters with every character from `"abc"` (a cookie value's octets, a name's characters); a list the test needs non-empty gets an element (`if xs.is_empty() { xs = [x]; }`, with `x` another parameter). `assume` stays right where the condition is a relation between inputs that a mapping would distort, and holds for most cases (`assume(a != b)`). Shrinking moves `n` toward 0, and an `n` inside the range maps to itself, so a small failing input is shown as it is.

```
#[test]
fn index_round_trips(xs: List<Int>, x: Int, at: Int) {
    let mut ys = xs;
    if ys.is_empty() { ys = [x]; }
    let i = at.within(0, ys.len());
    assert_eq(ys.slice(0, i).len(), i);
}
```

```
$ kio test app.kio
ok   reverse_twice  (100 cases compiled; seed 1)
FAIL small  (4 cases compiled; seed 1)
  minimal input: n = 6, o = Order { id: "", total: 0 }
  shrunk in 44 compiled runs
  app.kio:13:5: assertion failed: too big
  rerun: kio test app.kio --filter small --seed 1
1 passed, 1 failed
```

The rerun line repeats the `--grants` and limit flags given (`--grants t.grants --fuel 90000000`), so pasting it reproduces the failure.

A property's discards are counted per `requires` clause written at a call in its own body (`52 discarded (52 at after_failure requires 1)`), and one that discards more than half its cases is weak: `; weak` on its line, a note naming the count and `--json` `weak: true` (it still passes below the 90% failure; `kio review` labels it `not checked`). `--json` adds to a property's entry `cases`, `compiled`, `seed`, `discarded`, `discards` (`[{function, clause, index, cases}]`), `weak`, `shrinks` and `input` (each parameter's literal, or `null` when it passed). Since a property is compiled once, a case costs a fresh instance, the decoding and the run, not a compile. When no test can see another's effects (each grant in the grants file read-only, `:memory:`, a seeded `Rng` or a fixed `Clock`; the defaults are fresh per run), the example tests, then each property's cases, run on up to 16 threads, as `kio review` runs them; results and output are a single thread's, but `runtime_cache`'s hit and miss counts can differ between runs. libs/csv's tests take 0.75-1.8 s wall and about 3.2 s CPU (Apple M3 Max, release build). Otherwise tests run one after another; use `--filter` while editing.

## Proving contracts

`kio check prog.kio --prove` prints the report, then under the line of each function with a [contract](language.md#contracts) in the root file or one of the program's own modules (a module beside the root, whoever declares it; a `kio.deps` dependency's only with `--all`) one line per obligation: each `ensures` holds whenever the function returns, no `+ - * / %`, unary `-` or `abs` in its body or its clauses overflows (`/` and `%` truncate toward zero; only `MIN / -1` and `MIN % -1` overflow), no `/` or `%` divides by zero (`divisor not zero`), no index or `slice` is out of bounds (`index in bounds`, `slice in bounds`), no `Str` slice ends inside a character (`slice on character boundaries`) and no `unwrap`, `split` or `iso_utc` stops, and each `requires` of a contracted function it calls holds at the call. One the report does not list follows under ``f : not reached from `main` or a test``. The function uses only the proved fragment (`Int`, `Bool`, structs, enums, `Option`, `Result`; `List` literals, indexing, `len`, `contains`, `==` and `push` on a local; `Str` and `Bytes` as their bytes, so `"é".len()` is 2: `+`, `+=`, `len`, `==`, `<` on `Str` (byte order), `starts_with`, `ends_with`, `contains`, `find`, `strip_prefix`, `strip_suffix`, `slice`, `to_bytes`, `Bytes` indexing; `Option`/`Result` `map`, `and_then`, `map_err`, `unwrap_or_else` with a closure or function (its body run only on its variant's path, its captures' values those at its creation), `unwrap_or`, `ok_or`, `ok`, `err`, and `unwrap`/`expect` (`unwrap succeeds`); a list of built-ins known only as functions of their values, nothing else of their results: `to_lowercase`, `to_uppercase`, `trim`, `split` (`split separator not empty`), `replace`, `rfind`, `chars`, `url_encode`, `parse_int`, `sha256`, `to_hex`, `to_base64url`, `Int.to_str`, `iso_utc` (`iso_utc in range`), `Json` `get`, `get_str`, `at`, `as_int`, `as_str`, `as_list`, `Map.get`, `join`; any other built-in, and a closure used otherwise, is outside; a value a run holds is shorter than 2^60, so `xs.len() + 1` cannot overflow); a body call to a contracted function is read through its contract, never its body. A call to a function without a contract is unfolded: its body runs at the call, each of its operators checked as the caller's (`refuted  no overflow at util.kio:3:27` under the caller), and every line after it says `` assumes `g`'s body (unfolded) ``, so an edit of `g` changes those proofs. When that body loops (`a loop in a function the proof unfolds`), recurses or leaves the fragment, or past 256 unfolded calls in one function (`the unfold budget of 256 calls is spent`), the call is opaque: it returns, nothing more is known of its result (`` assumes `g(..)` returns (opaque: a `for` loop at util.kio:3:5) ``). Every line after a body call names what the call rests on (a contract, an opaque return, an unfolded body), its result used or not. A clause's call to a contracted function whose body does not unfold (a function the body also calls, or one with a loop) reads its contract, for that clause's lines only (`` assumes `g`'s contract (..) ``), and each of its `requires` is a line of the clause: `call to `g`: requires 1 `x > 0` in ensures 1`, refuted with the values a run breaks it at (a run that checks the contracts of calls inside clauses, which `kio test` does not, so no test to paste). Loops in the function's own body are proved through their [invariants](language.md#invariants) (nested ones, `break`, `continue` and `return` included; a loop in a clause, a closure or an unfolded helper stays outside): each `#[invariant(..)]` is a line `invariant 1.1 `c == i` on entry` (it holds before the loop's first test) and one `invariant 1.1 `c == i` preserved` (one iteration from any state where the invariants and the condition hold keeps it, at the body's end and at each `continue`), and its own operators are lines too (`no overflow in invariant 1.1`). Every local the loop assigns is any value at its head, its other locals unchanged; after it, what is known is the invariants, the condition false (a range loop's variable reached its end) or the state at a `break`. A loop with no invariant is the same with none: what it assigns is any value afterward, so `` unknown  ensures 1 .. it needs `c = 1` after the loop at 6:5, which the loop, with no invariant, allows `` and hint ``add an `#[invariant]` stating what the loop keeps``; `for i in a..b` knows `a <= i` and `i <= b` (or `i == a`) without one, so `xs[i]` in `for i in 0..xs.len()` is proved in bounds. A line resting on an invariant says so, `` assumes invariant 1.1 `c == i` at count.kio:8:5 (proved) ``, and is `proved` only when every loop it rests on is: its lines on entry, preserved and its stops all proved, and every loop those rest on too; otherwise `` unknown  rests on invariant 1.1 `c == 1` at count.kio:8:5, which is not established (on entry: refuted) ``, hint `fix that invariant first: its lines are above`. A false invariant is `refuted` by a run: `does not hold on entry: at n = 0`, or `is not preserved: at n = 4 it fails after iteration 4` (the model's values, else the first of 100 drawn inputs that breaks it), with the test to paste; one the solver breaks only from a state no run may reach is `` unknown  is not preserved from a state the loop may never reach: from c = 3, i = 1, n = 2 one iteration ends at c = 4 ``, hint `strengthen the invariant or add one, so it rules out that state`. A function no path of which returns (a `loop` with no `break` or `return`) has each `ensures` `unknown`: `no run returns: every path through the body loops forever or stops, so the clause says nothing`. Termination is not proved: under a function with loops, `the loop at 8:5 is not proved to end (fuel bounds it): each `proved` holds whenever `count` returns`. A form outside the fragment in an `ensures` makes only that clause `unknown` (`` unknown  ensures 2 `..` at ..: not in fragment: .. ``); one in the body or a `requires`, every obligation. Each other function whose contract those proofs rest on (a dependency's) follows under its own line, `util::h : its contract is assumed by `util::g`'s proof`, with its own obligations. The solver is z3 at the build prove/SOLVER pins (4.15.3, macOS arm64 and Linux x86_64), from `--solver PATH` or `z3` on `PATH`; `tools/install-z3.sh` installs it. Only a binary whose sha256 is this platform's pin is run, from a private copy of the bytes checked; another build, a distribution's z3 4.15.3 too, is refused unrun. It runs as a child process with the query on stdin, under a deterministic resource limit (`rlimit`), so the same program gets the same answer on every machine; a 60 s wall cap only stops a solver that hangs (`unknown  the solver took over 60 s`).

| Status | When | Shown with |
|---|---|---|
| `proved` | the solver found no counterexample (`unsat`), and what the obligation assumes (the `requires`, the contracts of the calls before it) can hold together | the solver, the `rlimit` spent (`(simplify)` after it when z3 answered only when asked again under its `simplify` tactic, the first attempt having spent the limit), and on the next line what it assumes: each callee's contract with that callee's own status and, when weaker, the weakest contract that callee's proofs rest on, at any depth (`` `after_failure`'s contract (proved; rests on `backoff`'s contract: unknown) ``), each loop or helper call in a clause it treats as an unknown function (`` `check(..)` returns ``) |
| `refuted` | the solver's counterexample, replayed as a call in the interpreter with contracts on, shows that violation or overflow at that operator or call | the source line, the values, a hint, and the `#[test]` to paste: `kio test` fails on it; for a function no test in the root can call (not `pub`, or in a module the root does not declare), `no test:` and why |
| `contradictory` | what the obligation assumes contradicts (a `requires` whose indexes or slices stop on every input too), so any proof would be empty; an obligation before the contradicting call is solved on its own facts | the clauses the solver blames (`requires 1 and requires 2 contradict`) |
| `unknown` | outside the fragment (a loop outside the function's body, `pow`, a generic function or any instance of one), a result an opaque call chose, the solver's limit, or a counterexample that did not replay (a replay stopped by a stack or step limit says so) | the reason, the place, the fix |

A counterexample that does not replay is `unknown`, never `refuted`: the solver may pick a result for a callee that its contract allows and its body never returns (`it needs `half` to return 1, which its contract allows`, hint "strengthen `half`'s `ensures`"). Values the model leaves open (a `Map`, a part the query never reads) are drawn as a property draws them, seed 1, up to 100 tries; a string the solver chose that no `Str` can hold (bytes that are not UTF-8) is `unknown`: `counterexample did not replay: the solver chose a value that is not a `Str``.

When the solver cannot tell whether a function's assumptions hold together (its limit) but an obligation's own query is `unsat`, kio looks for a run instead: up to 100 inputs drawn as a property draws them, seed 1, each called with contracts on (every call's `requires` and `ensures` checked, inside clauses too). The first draw that meets the `requires` and returns normally shows the assumptions can hold, and the `unsat` obligations are `proved`; the function's block starts `assumptions hold together: witnessed by a run at text = ""`. None returns: `unknown`, the reason ending `(no run of 100 drawn inputs returned)`. A contradiction (`unsat`) is never run. z3 at its 512 MB memory cap is `unknown`: `the solver ran out of its 512 MB memory`.

```
$ kio check prog.kio --prove
main : none
add  : none  (contract: 2 clauses, checked in tests)
  refuted       no overflow at prog.kio:3:35
                  |
                3 | fn add(a: Int, b: Int) -> Int { a + b }
                  |                                   ^
                values: a = 1, b = 9223372036854775807
                hint: add a `requires` bounding the operands, or use `checked_add`
                test (paste it; `kio test` fails on it):
                  #[test]
                  fn add_refuted_overflow_line_3_col_35() {
                      add(1, 9223372036854775807);
                  }
  proved        ensures 1 `result >= a` at prog.kio:2:1  z3 4.15.3, rlimit 80
```

A proof is partial: `proved` means the clause holds whenever the function returns, and the contracts it assumes hold; fuel still bounds whether it returns. Exit 1 when any obligation shown is `refuted`, a module's and a function's whose contract a shown proof rests on included, else 0 (`unknown` is not an error); a program with no contracted function prints `no contracted function to prove`, and one whose only contracts are a dependency's not assumed `no contracted function to prove outside the dependencies`, hint `` `--all` proves a dependency's contracts too``. No pinned z3 found is exit 2, `no solver: z3 4.15.3 not found`, hint `tools/install-z3.sh, or --solver PATH` (the script installs `~/.kio/z3-4.15.3/z3` and prints its path; without `--solver`, kio looks for `z3` on `PATH`); one found that is not the pinned build is exit 2 too, `PATH is not the pinned z3 4.15.3 build (sha256 FOUND, pinned PIN)`. `--json` puts every obligation under `proofs.functions[].obligations[]` (each function with `assumed_by`, `null` for one the program's own, root or module): `{kind, what, clause, callee, status, reason, span: {file, line, col}, hint, assumes: [{kind, name, status, rests_on: [{name, status}], why}], obligation, solver, rlimit, strategy, simplify_rlimit, values, test, no_test, vacuity}`, `kind` one of `ensures`, `call_requires`, `no_overflow`, `clause_overflow`, `invariant_entry`, `invariant_kept`, `invariant_stop` (these three with `loop` and `index`, `L.K`), `assumptions`, `fragment`, `strategy` `plain` or `simplify` (`simplify_rlimit` the second attempt's count; `null` where no solver ran), `vacuity` what showed the function's assumptions hold together (`{by: "solver"}`, or `{by: "run", draw, values}` for a witness; `null` when nothing did or there are none), and `obligation` the query's sha256; an assumption's `kind` is `contract`, `opaque` (`why` its reason), `unfold` or `invariant` (`name` `L.K`, `why` its text and place, `status` `proved` when its loop is); each function's `loops: [{span, invariants, proved}]` (`proved` `null` for a loop with no invariant). `kio review` proves both sides and compares them ([Reviewing a change](#reviewing-a-change), Proofs).

## Reviewing authority in a pull request

`kio check NEW --base OLD` diffs the two programs' reports: what a reviewer approves. The two sides are usually one file at two commits: `--base` takes a path, not a git revision, so write the old version out first (`git show main:app.kio > /tmp/base.kio`, then `kio check app.kio --base /tmp/base.kio`), or, for a program with modules, use `tools/authority-diff.sh` below. One line per grant (`main` parameter) whose authority changed, with the methods `main` reaches on it through any function: `+` a new grant, `~` methods gained (`+m`) or lost (`-m`) on one of the same name and type, `-` a removed grant (a changed type is one removed and one added). The first line is the verdict.

```
$ kio check app.kio --base old/app.kio
authority added (exit 3); --detail lists each function
~ req: Incoming (+body)
~ db: Db (+query)
+ stripe: Hmac (verify)
```

`--detail` adds a blank line, then each function's capability methods added (`+`) or dropped (`-`). A function on one side only counts in full, so one moved into a module shows as removed and added. The function lines are shown without `--detail` when the grant lines show no addition, as when a helper starts calling a method `main` already reached elsewhere. That is still added authority (exit 3): the function now reaches a grant it did not, which is what a reviewer approves. The first line says the grants are unchanged and names the functions, as `kio review` does:

```
$ kio check app.kio --base old/app.kio
grants unchanged; new functions reach: summarize (exit 3: review these)
+ summarize: fx get
```

(`no grant added; ..` when some grant line only removes or is covered.) Code moved into a dependency is the same: new function lines, exit 3, its `dep jobqueue added` line after. Only functions `main` reaches count: one no run can call (a test helper, an unused library function) adds no authority, and one `main` starts or stops reaching counts in full.

```
$ kio check app.kio --base old/app.kio --detail
authority added (exit 3)
~ req: Incoming (+body)
~ db: Db (+query)
+ stripe: Hmac (verify)

+ check_signature: stripe verify
+ handle: req body, db query, stripe verify
+ main: req body, db query, stripe verify
+ store: db query
```

A gained method is not new authority when a method the base reached on the same grant already covers it: `write` covers `create`; `read` covers `exists`; `send V` and `send_all V` cover each other (`send_all V`: every request that call sends is V, so a request built but never sent, or sent on another grant, covers nothing), `send *` and `send_all *` cover every method and `get`, `send GET` covers `get` (a new method is never covered by another, and `*` never by literal ones: `~ api: Http (+send PUT -send_all POST)` adds); `scan` covers `get` and `keys`; `exec` and `transaction` cover each other; `sign` covers `verify`; `WsSend`'s `text` and `binary` cover each other and `close`. The line says so and adds nothing; the other direction (`create` to `write`) is added. A function line applies the rule against that function's base methods on the same parameter (same name and type). A function new to the diff counts in full, so a covered method moved into a new helper shows on that helper's line as added. A base `send *` that becomes a literal (a method now traced through a helper, P7c) shows as covered and adds nothing: the method set narrowed.

```
$ kio check app.kio --base old/app.kio
no authority added
~ out: Dir (+create -write); create is covered by write
```

A function's line names each capability it holds by its path: a parameter `db`, or a field `env.db` of a [capability struct](language.md#rules-the-checker-enforces) parameter. Between the base and the new program a function's leaves are matched by path, then, among those still unmatched, by short name and type when that pair is unique on each side: so `db: Db` becoming `env.db: Db` is one leaf (a pure grouping refactor, or a group parameter renamed, is `no change in authority`), while `a_db, b_db` becoming `a.db, b.db` is a removed and an added leaf, as a parameter rename is today.

The diff also follows each leaf back to the `main` grants bound to it on some path (its origins), and prints a line when they change: `~ inspect: d from backup, primary (was primary)`. A leaf that gains an origin is added authority (exit 3), since the function now holds a grant it did not: swapping `f(x); g(y)` to `f(y); g(x)`, both `exec`, moves no grant line but exits 3. When no grant line adds, a header tells the rebinding apart from a grant-effect change; the lines print after the grant and function lines otherwise, an origin lost only under `--detail`, and a `main` grant renamed folds its lines under the grant's `-`/`+` pair as `  bindings follow the rename: f, g`. A rebinding is invisible only when every leaf already had, in the base, the origin it now has (`copy(a, b); copy(b, a)` reordered): a correctness change `kio review` lists under Not checked. Programs without capability structs see these lines too: the new exit 3s are the gain.

```
$ kio check app.kio --base old/app.kio
authority added (exit 3)
derived  grants unchanged; capability binding changed: f, g
~ f: d from y (was x)
~ g: d from x (was y)
```

`--json`'s `diff` gains `bindings`: `{function, leaf, from: [grants], was: [grants] | null}` per leaf whose origins changed or that is new in this version (`was` null).

The first line is the verdict. Exit 0: no authority added (`no change in authority`, `authority removed only`, or `no authority added` when every gain is covered). Exit 3: some added (`authority added (exit 3)`, or `grants unchanged; new functions reach: .. (exit 3: review these)` when only function lines add). Exit 1: a side does not check (the message names `base` or `new`). Exit 2: a file is missing.

Each side's `mod NAME;` lines resolve to `NAME.kio` beside that side's entry (or where that side's `kio.deps` says), so an `old/app.kio` copied alone fails with `mod web: cannot read old/web.kio`: copy its modules beside it, or let `tools/authority-diff.sh` check the whole base out.

`tools/authority-diff.sh BASE_REF ENTRY.kio [--detail]` (in the repository, not in the release archives: copy it into yours) checks `BASE_REF` out with `git worktree add` into a temporary directory and diffs `ENTRY.kio` against it (`KIO` names the binary). In CI, as a GitHub Actions job step that fails a pull request adding authority until someone with the right to approve it does: It checks out only this repository: a `kio.deps` path outside it must exist at the same relative place for the base side too.

```yaml
- uses: actions/checkout@v4
  with: { fetch-depth: 0 }
- name: Authority diff
  run: tools/authority-diff.sh origin/${{ github.base_ref }} app.kio
```

## Reviewing a change

`kio review NEW --base OLD` puts the evidence kio has about a change on one page. A walkthrough from getting the two versions to a decision: [review-a-change.md](review-a-change.md). Every line carries its label: `enforced` (the host refuses otherwise), `reaches` (the checker's attribution of a grant's methods to the functions that use them; the host enforces per grant, not per function), `derived` (read from the code by the checker: SQL literals, a dependency's `pub` API), `tested` (passed on generated or written cases), `proved` (the pinned solver found no counterexample, Contracts only), `refuted` (the pinned solver found one; exit 1), `measured` (deterministic numbers), `not checked` (a person must look or accept it), `error` (a failure; exit 1); a line under a labelled one shares its label. `--verbose` adds each proof's rlimit, each clause's fuel, what the tests found of a proved clause, and the solver's path. The first line is the verdict, the exit code in plain words: `OK` (0), `REVIEW REQUIRED: ` (3) or `FAILED: ` (1) followed by the first reason of that code in page order as its row reads (a refuted clause as `refund can return -500, breaking ensures 1 .. (refund.kio:4), e.g. paid = 0`, a failing test as `test small fails (..)`), with ` and N more` when there are others of that code; `--json`'s `exit.reasons` lists the same reasons.

Review runs the change's own test code, OLD's and NEW's, under `--test-grants T` or else the defaults (a temporary `Dir`, `:memory:` stores, a fixed clock); never under `main`'s grants. When no test can see another's effects (every grant of T a fake, read-only, `:memory:`, a seeded `Rng` or a fixed `Clock`), both sides run at once, and a side's example tests, a property's cases and the mutants (their example tests, a mutant to a thread) on up to 16 threads (T7), as many as SQLite's 256 MB heap holds at `--db-mb` each when a test takes a `Db` (4 by default); otherwise one at a time in key order. The page is the same either way, except that under an exhausted mutant budget the count that ran may differ: every mutant's examples run before any survivor's properties.

```
$ kio review new/app.kio --base old/app.kio --requirements README.md
REVIEW REQUIRED: ~ d: Dir (+write) and 1 more
Requirements
  not checked  what the change claims; kio does not check it
               --- old/README.md
               +++ new/README.md
               @@ -1,3 +1,4 @@
               ...
Authority
  enforced     ~ d: Dir (+write)
  reaches        write in main
Tests
  tested       grants: defaults (temporary Dir, :memory: stores, fixed clock)
  tested       old: 4 passed, 0 failed
  tested       new: 4 passed, 0 failed
  tested       added: fresh
  not checked  removed: gone
  not checked  changed test: counts (its body changed)
  not checked  changed, reached by no test: main
  tested       small: 100 cases compiled; seed 1
Resources
  measured     counts: fuel 57753 -> 107753 (+86.58%), peak memory 1728 KB -> 1728 KB (+0.00%)
  measured     added: fresh: fuel 7853, peak memory 1728 KB
  measured     total over 3 tests on both sides: fuel 845756 -> 895756 (+5.92%), largest peak memory 1728 KB -> 1728 KB (+0.00%)
Not checked
  not checked  d: Dir write: what is written or removed
  not checked  main: d (changed)
  not checked  tests and properties were written by the same author as the code unless stated
Identity
  kio 0.1.33 (<commit>)
  fuel model 1, wasmtime 50.0.1, engine <16 hex digits>
  old old/app.kio sha256:9e33a9...
  new new/app.kio sha256:1eccc5...
  ...
  test seed 1
```

- **Requirements** (`--requirements FILE`, a relative path, beside each side's entry, at most 1 MB): the file's unified diff, what the change claims; on one side only, its diff against nothing; on neither, `not checked  no requirements file (README.md on neither side)`.
- **A new entry**: `--base old/api.kio` where `old/` exists but `api.kio` does not reviews NEW against `old/`'s modules that NEW's root names (beside it or in its `kio.deps`) under an empty `main`: `not checked  new entry: old/api.kio has no file` first in Authority, every grant `+` (exit 3), a module's functions compared with their old text by qualified name (an unchanged one is not `changed`, mutated or `(new entry)`), the old modules' tests run as the base's (so they are not `added:`), and `old old/api.kio absent` in Identity (a file there by the end is an `error`). A missing directory stays an error. An `--entry` OLD lacks is read the same way (no OLD side at all when its directory is missing too). A base whose directory is NEW's own compares NEW with its own modules: `not checked  new entry: new/api0.kio shares NEW's directory; its modules are NEW's own`.
- **Authority**: `kio check NEW --base OLD`'s lines: grant lines `enforced`, function lines (`+ flow::init: db exec`) and binding lines `reaches`. Under each `+` or `~` grant line, one `reaches` line per gained method naming the functions `main` reaches in NEW that use it and did not in OLD (`  query in flow::store`; `main` only when no other function does). Exit 3 with no grant added says so first: `reaches  grants unchanged; new functions reach: flow::init` (each function with a `+` line; `no grant added; ..` when a grant line only removes). `--grants G` is part of the change: its flags against the file at the same path beside OLD's program, `enforced  app.grants: + --dir rejects=rejected` (`- ..`, `unchanged`, or `new file` when OLD has none; `not checked  G: outside the program's directory; ..` when G is not under NEW's directory). G is compared by the path given below NEW's directory; a G there that is a symlink, or reached through one, is refused (exit 2: the review would compare one file and the run read another). So is a path a grant of G or G2 names (a `--dir`, `--kv`, `--db` or `--log` path, `--audit`, a `file:` key) that is, or passes through, a symlink inside the checkout (the outermost directory above NEW's holding `.git`; with none, any symlink) (RT1a): the error names the grant and the link (`--dir out` naming `out`, a symlink inside the checkout), hint: grant the directory or file itself, not a link to it. A link NEW's own path passes through is allowed, and so is one outside the checkout (the operator's); with no `.git` above NEW's directory there is no checkout to bound the change, so every other link is refused. A `file:` key is found as the host reads it: `--hmac` after `:verify`, `hex:` and `base64:`; `--http-header` after `Header:`. OLD's tree may be anyone's: its file is read only if it is a regular file of at most 1 MiB (NEW's cap) with no other hard links, inside OLD's directory and reached through no symlink; else `not checked  app.grants: the base's app.grants is not a regular file inside its directory; not compared` (or `is over 1 MiB`), and it is not hashed. When OLD's program is in NEW's directory the file there is NEW's own: `not checked  app.grants: the base shares this directory; not compared`. A grants file over 1 MiB is refused, here and by `kio run --grants`. Then G binds to NEW's `main` as `kio check --grants` does: `enforced  --grants G binds NEW's main: db=var/inv.db:ro, hook=http://127.0.0.1:9099 (POST)`, or the errors labelled `error`. The binds line lists each grant in G's order as written (`name=value`), an `Http` grant's `--http-methods` and `--http-header`s in parentheses after it, and `--listen ADDR`, `--host NAME` and `--ws-origin O` (who may reach the program); limits and `--audit` are left out. It is ASCII: `\` is doubled and every other character escaped (`d=./data:r\u{43e}`, a Cyrillic `о`, does not read as `:ro`), and a part holding `,`, `;`, `(`, `)`, `"` or a space is quoted. A secret (`--hmac`, `--secret`, a header's value) shows only its source, `env:NAME` or `file:PATH`: binding refuses any other form; a `--value` shows its text. `--entry worker.kio` (repeatable; a relative path without `..`, beside each side's root) adds another entry's lines after its name, `enforced  worker.kio: + dest: Http (send POST)`; one OLD does not have is new, all its authority `+`. `--entry-grants G2` right after it binds G2 to that entry's `main`, compared with OLD's as G is. A root or entry with no `main` whose files hold tests, where OLD's file has no `main` either (or is absent), is a **test root** (`suite.kio` holding only `mod tests;`, run with `kio test suite.kio`): both sides are checked as `kio test` checks them, its tests and mutants run as any entry's (`--entry suite.kio --entry-test-grants tests.grants` lets the tests kill mutants of the root's functions), and its Authority is one line, `derived  suite.kio: test root: no `main`, so no authority; its tests and mutants run` (`--json` `test_root: true`); G or G2 for it is an `error` (no `main` binds it). A file with neither `main` nor tests does not check, hint ``add `fn main() { .. }`; or tests``. When OLD's file is a test root and NEW's has a `main`, NEW is compared with no program: all its authority `+`. When OLD's has a `main` and NEW's has none, the change deleted the entry point: `error  the new program new/app.kio lost its `main`` (exit 1, as `kio check NEW --base OLD` refuses it), hint: keep `fn main`, or review the suite as an `--entry`. Grant flags right after G or G2 (`--value day=2026-11-20`, any of `kio run`'s flags) are added to it for binding as `kio run` adds them (a `ONCE` flag the file sets is a binding error), each on the binds line marked `day=2026-11-20 (command line)` (`--json` `command_line`); they apply to both sides, so they add no `+` line; elsewhere one is a usage error. A grants file new or changed shows its flags that grant nothing (limits, `--audit`, `--listen`, `--host`, `--ws-origin`) as lines, `app.grants: new file` then `app.grants: + --timeout 600`.
- **Contracts** (H73; between Authority and Tests, only when either side has a contract or a loop invariant; `--json` `contracts`, else `null`): the first line says where a clause is evaluated: `tested  contracts are checked in kio test and in this review; kio run does not check them`. Then each function with a contract or an invariant `main` or a test reaches in NEW, `tested  after_failure: 4 clauses; reached by 1 test and 1 property (49 cases)` (`display_name: 2 clauses, 1 invariant`), or `not checked` with why (reached by no test; a test that reaches it failed; the tests do not run); under it each clause, its status as the label, `requires 1: attempts >= 1; tested: evaluated 51 times in 2 tests (reach: 49 cases); discarded 52 of 100 property cases` (`--verbose` adds `; fuel 3 per call` after the counts). A clause is `tested` when a passing test evaluated it (H89), else `not checked` with why (also `no test evaluated it`, and vacuous: it names no parameter and not `result`), never `enforced`, or `proved` by the solver (below). Its counts come from running the passing tests that reach the function again, each run profiled (`f{requires 1}` is the clause's row in `--fuel-profile` too): evaluations, over example tests and the property cases not discarded, and the tests that evaluated it (a property once); `reach` is static, the cases of the tests that may call the function. Each invariant (L58b) is a row under its function after the clauses, `invariant 1.2 `out.len() <= 255` at filedrop.kio:112:3; tested: evaluated 11 times in 1 test (reach: 1 case)` (`--verbose`: `; fuel 3 per evaluation`) (its profile row `f{invariant 1.2}`, one evaluation per loop head, so a loop of 10 iterations evaluates it 11 times), or `not checked (no test evaluated it)`, or vacuous (it names no local the loop assigns and not the range variable); never `enforced` and, until H102, never proved. Fuel per call comes from the same runs, discarded cases included; a callee's contract an assumption names is `tested` only when each of its clauses was evaluated; discards are the cases each property dropped at a `requires` in its own body. Then every clause added, removed or changed against OLD, per function and kind (a clause with the same tokens on both sides is the same; the rest paired in order as changed, the rest added or removed): `~ after_failure: ensures 2 changed: `old` -> `new``, `+ ..: requires 2 added: ..`, `- spare: ensures 1 removed: ..`; an invariant per function and loop, the same way, `+ fill: invariant 1.2 added: ..` (a loop with an invariant added before another renumbers it: shown changed or removed, and added); each exits 3, as a removed test does: kio shows the change and does not judge whether it weakens the contract. With mutants, each `ensures` clause and each invariant of a mutated function is a site (`after_failure: ensures 1:` or `fill: invariant 1.1:` on a survivor's line: no test evaluates it at that boundary), counted as `mutants: contracts: K of N ensures mutants killed, K of N invariant mutants killed` (each part only when it has a site); a survivor of a clause the solver proved or refuted is not listed in Tests (the proof covers every input), counted instead as `proved  clause mutants: 4 survivors not listed, the clause is proved` (or `refuted`; `--json` keeps every row and count); a body mutant a clause or invariant catches is killed `contract: ensures 1` or `contract: invariant 1.1`. `--json` `contracts`: `{note, functions: [{function, program, status, why, clauses: [{kind, loop, index, text, span, status, why, tests, cases, seed, cases_per_property, evaluated, tests_evaluating, fuel_per_call, discarded, change, old_text}], discarded: [{clause, cases, of}]}], changes: [{function, program, change, kind, loop, index, text, old_text}], mutants: {killed, total, invariants: {killed, total}}}` (`kind` `requires`, `ensures` or `invariant`; `loop` an invariant's, else `null`; an invariant's `fuel_per_call` is per evaluation; `mutants.killed` and `total` count the invariants' with the `ensures`') (H83 fields below).
- **Proofs** (H83, in Contracts): with the pinned z3 (`--solver PATH`, else `z3` on `PATH`), both sides' contracted functions are proved as `kio check --prove` proves them ([Proving contracts](#proving-contracts)). An `ensures` line proved reads `proved  ensures 1: 0 <= result && result <= price (z3)` (`--verbose`: `(z3 4.15.3, rlimit 418)`, then what the tests found and the fuel); refuted, `refuted  ensures 1: .. (at app.kio:2:1, below)` then what the tests found; else it ends `; proof contradictory: ..` or `; proof unknown: REASON` (the test label kept), and under it what the proof assumes, `assumes `grow`'s contract (tested)`, a callee by its best evidence: `proved` or `refuted` by its proof, else `tested` when its tests reached it, else its proof's status, then the weakest contract its proofs rest on when weaker (`` `retry_at`'s .. `after_failure`'s contract (proved; rests on `backoff`'s contract: unknown, tested) ``). A vacuous clause stays `not checked`. After the clauses, the function's other obligations: `proved  no overflow: 2 obligations proved (z3)`, then each call's `requires` (O1), each overflow not proved, a contradiction or a refusal, with its hint. A `requires` has no proof of its own (callers establish it). Then the proofs compared, per claim: an `ensures` by its tokens, a callee's `requires` over all its calls, a function's overflow obligations together, each by the sha256 of its obligations:

  | Change, OLD to NEW | Shown | Exit |
  |---|---|---|
  | proved in OLD; `unknown`, `contradictory`, or the `ensures` gone in NEW | `not checked  ~ grow: ensures 1 `result >= n` no longer proved: unknown: a `for` loop: ..` and its hint | 3 |
  | a call none of OLD's made, not proved, in a function whose every call's `requires` OLD proved (a call to `g` replaced by one to `h`) | `not checked  ~ f: call to `h`: requires 1 `x > 0` not proved, where every call's `requires` was in OLD: unknown: ..` | 3 |
  | a NEW proof assumes what no proved OLD obligation did, or a callee OLD's proofs stood on as proved no longer stands (its own proof, or one it rests on) | `not checked  + twice assumes `grow`'s contract`, `~ twice assumes `grow`'s contract, now unknown (was proved)`, `~ f assumes `util::g`'s contract, now rests on `util::h`'s contract: refuted (was proved)` | 3 |
  | the solver hit its wall cap in NEW (a machine's answer, not the proof's) | `not checked  ~ f: ensures 1 `..` not compared: the solver took over 60 s` | unchanged |
  | refuted in NEW | `refuted  grow: ensures 1 `result >= n` refuted at new/app.kio:2:1: values n = 8`, the hint, the test to paste | 1 |
  | proved on both sides, the same obligations, while the function or a callee it assumes changed, and nothing they rest on refuted | `proved  kept: twice (`grow`'s body changed, its contract did not)` | unchanged |
  | proved on both sides, its obligations changed | one row per function: `proved  proved again: grow (their obligations changed: ensures 1 `result >= n`, no overflow)` | unchanged |
  | newly proved | `proved  + grow: ensures 1 `result >= n` proved` | unchanged |

  A callee rewritten under the same contract leaves its callers' obligations byte-identical (they read its contract, never its body), so they are `kept`, unless that contract has no proof here (`unknown`, `tested`): then nothing checked the rewritten body against it, and each caller's proof resting on it, directly or through another contract, is not kept but exit 3, `~ next_try rests on `delay`'s contract (unknown; its body changed)` (RT1b). The same holds when what such a function may run or its `requires` and `ensures` call (the proved function included), or a constant or type those use, changed (`(unknown; `pick`, which it uses, changed)`, RT2a), and for a generic function's instances (`lift<Bool>`); it is a reason of its own beside `assumes` or `assumes_weaker`. A function without a contract that a proof unfolded is different: an edit of its body changes its callers' obligations, shown `proved again: ..`, never `kept`. A call removed takes its `requires` obligation with it: nothing is lost. Without a solver: `not checked  no solver: proofs not run (z3 4.15.3 on PATH, or --solver)`, hint `tools/install-z3.sh, or --solver PATH`, and the exit is what it would be without proofs; a `z3` on `PATH` that is not the pinned build counts as none, the line ending `: PATH is not the pinned z3 4.15.3 build (sha256 .., pinned ..)`; `--solver` naming no pinned z3 is exit 2 (kind `solver`). `--solver NAME` without a `/` is looked up on `PATH`, then in the current directory. Identity names the solver: `solver z3 4.15.3 sha256:..` (`--verbose` adds its path between them). `--json` `contracts` gains `solver` (`{version, path, sha256}`, `null` without one), `not_run` (`{why, hint}` or `null`), `proof_changes` (`[{function, program, change, what, status, reason, obligations}]`, `change` one of `lost`, `changed`, `gained`, `refuted`, `not_compared`; `changed` and `gained` rows add `rests_on`, `[{name, status}]`, the contracts with no proof here the claim rests on; `assumes`, `assumes_weaker` and `assumes_changed` rows carry `{function, program, change, kind, name, status}`, an `assumes_changed` row's `name` and `status` the changed contract's, the assumed one or one it rests on, and its `touched` what changed under it) and `kept` (`[{function, program, what, obligations, callees_changed}]`); each clause `status` may be `proved`, `refuted` or `contradictory` (`unknown` keeps `tested` or `not checked`; `contradictory` only where the tests say `not checked`) and has `proof`, the object of `kio check --prove --json`'s `obligations[]` (an assumed contract's `status` as above; `null` for a `requires` or without a solver); each function `obligations`, its O1, O2, O4, contradiction and refusal objects (`null` without a solver); `identity.solver` as `contracts.solver`.
- **Tests**: `kio test` on both sides with T (else the defaults) and seed 1: the grants used (each [fake](#a-fake-host) T gives named after them, `grants: test.grants (hook answered from hook.http)`; `--json` `tests.fakes`, `[{"grant", "path"}]`, then a contended store as `hits contended: 8 swaps lose` and `{"grant", "contended"}`; the name and FILE ASCII-escaped and quoted as on the binds line), counts (`0 tests` for a side with none), each test added or removed by name, each test on both sides that changed or reaches a function that changed (`not checked  changed test: NAME (its body changed)`, `changed test: NAME (reaches changed count)`, both joined by `; `: read it like an added one; `--json` `tests.changed` the names, `tests.changed_detail` `[{"name", "own", "reaches"}]`, `own` true when the test's own text changed (its assertions may be weaker), `reaches` the other changed functions it reaches (its callees' `requires` and `ensures` included, as tests check them) and the changed constants, structs and enums those use (`changed test: NAME (reaches changed PEOPLE)`: a fixture constant, or a struct a property draws); a function, constant or type changed when its tokens differ, so whitespace outside string literals and comments do not count; a new one counts), the changed functions `main` or `init` reaches that no test reaches, and the changed constants and types those use that no test's functions do (`not checked  changed, reached by no test: deliver, main, P`, statically from every test as `reached only from tests:` is; an entry's after its name, `.. no test: worker.kio: main`; a function counts as reached when its own program's tests reach it, or another program's tests reach a function of its name and every function it may run, and every constant and type those use, has the same tokens in both programs; reach is static, so a function named on a test's call path counts even if that path never runs; `--json` `tests.unreached_changed`, `[{"entry", "function"}]`, and `tests.reached_changed`, the same for each changed function, tests aside, that a test reaches), each property's cases, and each NEW failure as `kio test` prints it (`error`; an added test that fails is `error  added: NAME`). What each NEW test states, `--json` only (H72): `tests.detail`, `[{"name", "literals", "asserts": [{"call", "expected"}]}]`, one per NEW test of a program whose tests ran; `literals` the test body's string (unescaped) and integer (`-1`, `b'a'` as `97`) literals, each once in source order, so one in a loop once (comments do not count; nor do constants, called functions or `match` patterns); `asserts` each `assert` and `assert_eq` call site in the body in source order, `expected` `assert_eq`'s right side when it is such a literal, else its left, `assert`'s when its condition is `a == b` with one, else `null`. They are read from the source, not recorded as run (`tests.detail_asserts` is `"call_sites"`): an assert in a loop is one entry, one in a helper the test calls none. OLD's own failures are `not checked` (`old: 2 passed, 1 failed; the base fails its own tests`, `failed in old: NAME`): they back nothing, and do not fail the review; so are OLD's tests not setting up: `not checked  old: the tests do not run:` with the error under it. A change controls T, so a `--http-record G=D` no OLD test can take (none takes `G: Http` and `D: Dir`) does not count: OLD's tests then run without it, `tested  old: tests run without --http-record src=sent (no old test takes its Dir)`, and compare as usual. When OLD's tests still do not run (an entry whose OLD does not check), every NEW test of that program is `added: NAME (old's tests do not run)` and Resources says `old: digest.kio: the tests do not run; left out of Resources`. Each `--entry`'s tests run too, on both sides, under `--entry-test-grants T2` given after it (else T; T2 is checked as T is, its fakes shown, hashed and compared the same way), merged into these lines, Resources and the mutants with the entry's name: `digest.kio: grants: digest-test.grants`, `changed test: digest.kio: caps_the_digest (..)`, `error  new: digest.kio: the tests do not run:`. A test an earlier program (the root, then entries in order) whose tests set up on that side has too, with the same tokens in everything it may run (a shared module's), runs once, as that program's; the counts are over every program's tests. A module's test that runs as another program's on the other side (only NEW's root loads the module, say) is matched by its name in the module when its text is the same on both sides: one test, compared, not `removed:` and `added:`. A secret T names that cannot be read (`--hmac key=env:KEY` with `KEY` unset) is one `error` and no test runs. A removed test, a property that ran fewer cases than in OLD, or a property now an example test is a `removed:` line (`not checked`: a person accepts it). A test that failed on either side stopped early: it is left out of these lines and of Resources (`2 tests failed in new; left out of Resources`, counting every NEW failure, added tests and properties included; `1 test failed in old only; ..`). T may not give a writable `--dir` or a file-backed `--kv` or `--db`: OLD's tests would leave their writes for NEW's (use `:ro`, `:memory:` or a `Kv`'s `contended:N`). Nor a `--dir`, `:ro` too, that holds one of NEW's files (root, module, `kio.deps` or an entry's; by identity, as H28 decides it, so a symlink to the directory or a symlinked directory on the way counts), nor any `--dir` while one of those files has other hard links: a test could read the code under review instead of running it (`--test-grants t.grants: `--dir src=.:ro` holds NEW's source `new/app.kio`; ..`, hint: grant a directory that holds no program file, e.g. `--dir data=testdata:ro`). Each `--http` name in T must be an identifier, and a fake FILE must be inside NEW's directory, so the change shows it ("keep the fake file beside the program it tests").
- **Mutants** (in Tests): kio edits NEW's text in the changed functions a `main` reaches (an entry's too, as the root's function of its name when it runs as the root's: the same tokens in every function it may run and every constant and type they use) and a test reaches, one token at a time; a function the root's program does not have the same is edited in the first entry's program that has it, named after it (`survived: generated: worker.kio:3:9: worker.kio: deliver: ..`); a test is named after its program (`killed by: digest.kio: caps_the_digest 1`). A written mutant of an entry whose tests do not run is a line, `not checked  mutants: m.mutants:4: worker.kio's tests do not run, so its mutant did not run`. Changed functions tests reach and no `main` does get none, and the page says so: `not checked  1 changed function not mutated: reached by no `main` (feed::fixture_status)` (`--json` `unmutated`). `--json` `tests.mutants.unmutated_changed`, `[{"function", "reason"}]`, names every changed function `main` reaches (or only tests reach) that no mutant ran in, as the page names it, sorted: `reason` is `no_test` (no test reaches it), `no_main` (only tests reach it, as `unmutated`), `no_sites` (no edit applies), `not_drawn` (it has sites, none drawn; every one under `--mutants 0`), `not_run` (drawn, but each mutant did not check or the budget ran out) or `dependency` (in a dependency, never mutated); a function a written mutant ran in is not listed. The edits: `<` and `<=`, `>` and `>=`, `==` and `!=`, `&&` and `||` swapped where the parser found that operator (`LIMIT > n` is one, `Vec<Int>` is not), `true` and `false`; an integer literal plus 1; a string literal emptied; `Some(x)` to `None`, `Ok(` to `Err(`, `is_ok`/`is_err` and `is_some`/`is_none` swapped; a statement dropped. A constant (H69) a mutated function reads, or a changed one that a function `main` reaches reads, is one site of its own, named by its key: its integer plus 1, its string emptied, or `true` and `false` swapped (a float or `""` gets none), run on the tests that reach any function reading it (``survived: generated: site.kio:473:24: site::SWEEP: `16` -> `17` in `pub const SWEEP: Int = 16;` ``); one is drawn once however many functions read it. One that gets none (no test reaches a function reading it, or a float or `""`) is in `unmutated_changed` with `"constant": true` and reason `no_test` or `no_sites`, and on the page: `not checked  constants not mutated, reached by no test: LIMIT`, `not checked  constants not mutated, no edit applies (a float or ""): RATE`. Never in a test, `mod tests`, a dependency, a grants file or `kio.deps`, and never in OLD. `--mutants N` (default 20, at most 500, 0 for none) are drawn by `--seed S` (default 1, which is also both sides' tests' seed), so the same seed gives the same page: each function's sites and the functions are shuffled, then taken one per function in turn, so a long function cannot take every draw; one that gets none is `not checked  no mutant drawn: pad (80 sites)`. Each mutant is checked as NEW is (one that does not is counted, not run; one that does not check in another program with its function runs none of that program's tests, a line `not checked  mutants: s.mutants:1: new/feed.kio:1:30: feed::size: does not check in digest.kio's program, so 1 test there did not run: unknown module `extra``), then runs the tests that passed on NEW and reach it, examples first, each in its own program (the root's or an entry's, with the same edit where the function has the same text there and runs the same) under that program's T or T2 (fresh sandboxes; never `--grants G`), so which entry is the root does not change the kills, each at 10x the fuel it used on NEW, until one fails; a property stops at its first failing case, unshrunk. A test T gives a real host, the system clock or OS randomness runs no mutant, since its answer could change from run to run: `not checked  mutants skipped zero_sends_nothing: it holds a real host (h), which can tell runs apart; use --http h=fake:FILE`. Lines: `tested  mutants: 15 of 18 killed (generated at seed 1: 20 drawn of 43 sites, 2 did not check)`, `tested  killed by: tests::a_claim_needs_the_job_still_due_and_unchanged 7, ..` (a kill that was not a failed assertion, `Err` or run-time error is named: `counts 5 (1 out of fuel)`; `timeout; machine-dependent`), and per survivor ``not checked  survived: generated: flow.kio:70:6: flow::headers: `"Content-Type: application/json"` -> `""` in `..` ``: no test noticed that edit, the snippet ASCII-escaped as on the binds line, and under it a caret line (`^` under the edited token as the snippet shows it, as a diagnostic marks a span). `PATH:LINE:COL` is where the edit is in NEW, as a diagnostic names a place (the path as given), so two edits in one snippet are told apart. Some survivors change nothing (an equivalent mutant); read each. Two endings are not kills: a stop at T's own `--fuel` (when it, not 10x, was the cap), `--timeout`, `--memory`, `--stack`, `--calls` or `--io`, counted apart (`mutants: 4 of 6 killed, 1 stopped by T's limits`, `not checked  stopped by T's --fuel 11753 in counts: generated: app.kio:1:79: ..`), and a property that discards every case (`survived: .. (kept discarded every case)`). With a solver (as the Contracts section's: `--solver`, else the pinned z3 on `PATH`), each generated survivor of a body edit (not a clause, invariant or constant) in a function with a contract is then proved against that function's own clauses (H90): a `refuted` obligation kills it only when its counterexample, replayed on the mutant in the interpreter with contracts on, fails there and the same call returns on NEW's function (a failing input, as a test's): `tested  killed by proof: generated: jobqueue.kio:186:29: after_failure: `>=` -> `>` in `..`: ensures 2 refuted at attempts = 1, q.max_attempts = 1`, counted in the headline (`mutants: 6 of 32 killed, 2 by proof (..)`), never in `killed by:`. Otherwise it stays a survivor with a line under it: `proof: holds: every obligation proved for the mutant, so the contract does not tell it apart` (equivalent under the contract: the clauses as written accept it), or `proof: unknown: ` and why (outside the fragment, a model that does not replay, a refutation the original fails too, the budget spent). The proofs run after the tests, on survivors only, so the draw and the rows' order are those without a solver, and they share the 300 s budget; Resources adds `mutant proofs: 16 survivors of contracted functions (2 killed, 4 hold, 10 unknown): rlimit 22430 in all, largest 2893; 5.4 s`. Without a solver the page and `--json` are as before. A survivor does not change the exit code; mutant runs past 300 s together, or one that fails inside kio, are `error  mutants: 3 of 20 ran; budget exhausted (300 s)`, exit 1. `--json`: `tests.mutants`, `{seed, requested, sites, drawn, made, did_not_check, error, skipped, constants, rows}` (`constants` is always `[]` since H69, dropped in the release after), a row `{source, function, file, line, col, from, to, description, killed_by, stopped_by, discarded_by, how, tests_run, fuel, did_not_check_in}` (`how`: for a kill `failed` (an assertion, an `Err` or a run-time error), `out of fuel`, `timeout; machine-dependent`, `memory limit`, `stack limit`, `calls limit` or `io limit`; for a stop at T's limit `stopped by T's --fuel N` (or `--timeout`, `--memory`, `--stack`, `--calls`, `--io` with T's value); `discarded` when a property discarded every case; `null` for a survivor) (`did_not_check_in`: each other program with the function the mutant does not check in, `{program, tests, error}`), a proved survivor's row (H90) `proof` (`refuted`, `holds` or `unknown`), `proof_reason`, `proof_rlimit` and `proof_ms`, a proof kill also `values` (`{"attempts": "1"}`, as a refuted obligation's) with `killed_by` `proof: F ensures 2` (or `proof: F requires 1 of g at FILE:L:C`, `proof: F no overflow at FILE:L:C`) and `how` `refuted`, and `tests.mutants.proofs` `{proved, killed, holds, unknown, rlimit, largest_rlimit, ms}` when any was proved; every row `constant` (true for a constant's mutant, whose `function` is the constant's key), a generated row also `caret` (the edited token's offset in `description`, in characters) and `in_old`: true when the edited line's tokens are those of a line of OLD's text of the same function (whitespace and comments aside), false when the line or the function is new. Resources are the unmutated runs only.
- **Written mutants** (`--mutations FILE`, in Tests): the mutants a reviewer asks for, run as generated ones are, before them. An entry is a function as the page names it, what the mutant breaks, and one edit; the `-` text must occur exactly once in that function in NEW (no line numbers, so a reflowed file keeps the entry; text that is gone means the code it pinned changed):

  ```
  # flow.mutants
  flow::finish: off by one on the limit, so a job gets one attempt too many
  - job.attempts >= limit
  + job.attempts > limit
  ---
  worker.kio: deliver: any status counts as delivered
  - resp.status >= 200 && resp.status < 300
  + true
  ```

  The function must be one `main` reaches (a test, or a helper only tests call, would pad the count). `worker.kio: deliver` mutates that `--entry`'s program (`--entry ./worker.kio` matches too) and runs its tests that reach `deliver`. `+` alone removes the text; `---` and `#` lines are skipped. The headline counts each source apart: `mutants: 19 of 22 killed (generated 15 of 18 at seed 1: 20 drawn of 43 sites, 2 did not check; flow.mutants 4 of 4)`. A written mutant no test kills is ``not checked  survived: flow.mutants:17: flow.kio:106:24: flow::finish: `job.attempts >= limit` -> `job.attempts > limit`, ran 3 tests: "off by one on the limit, .."`` (the entry's line, the edit's place in NEW, the edit, then the description quoted, so it cannot pass for an edit) and **exit 3**: the reviewer asked for exactly this to be caught. One stopped by a limit T sets is `error`, exit 1 (`the mutant was stopped by T's --calls 3 in probes, ..`, hint: raise that limit): it neither passed nor failed. An entry that cannot run is `error`, exit 1, with a hint: ``the `-` text occurs 2 times in flow::finish`` (lengthen it), ``the `-` text is not in F``, `NEW has no function F`, `worker.kio is not an --entry of this review`, `F is not reached from NEW's main`, `F is in a dependency`, `the mutant does not check: ..`. FILE is read once as OLD's grants file is (a regular file by its own name, no symlink or second hard link, at most 64 KiB; one that does not parse is a usage error, exit 2), hashed in Identity (`mutations flow.mutants sha256:..`; changed by the end of the run: `error`), and noted `(inside NEW's tree)` on both lines when it sits in NEW's directory by its path as given or its canonical path (a symlinked directory in NEW's tree counts), since then the change's author could have written it. Everything shown from it is ASCII-escaped. `--json`: `tests.mutants.mutations` `{path, inside_new, entries, errors: [{message, hint}]}`, every row has `written` (`false` for generated), written rows `source` (FILE's path, which may be any name, `generated` included), `entry` (its line) and `program`; `identity.mutations` `{path, sha256, inside_new}`.
- **Resources**: per test on both sides, fuel and peak memory (a property's: fuel summed over its cases, peak memory their largest) when either changed by more than 2%, ending `; unchanged code` when the test reaches no changed function, constant or type (what moved it is not its code: see below; `--json` `resources.rows[]` `{name, fuel, peak_memory, unchanged_code}`, `fuel` and `peak_memory` `[old, new]`); each test only in NEW that passed, `added: NAME: fuel N, peak memory M KB` (`--json` `resources.added`); then the total fuel and the largest peak over the tests on both sides. Percentages are rounded away from zero, so a row never reads `2.00%`. Tests only; no wall time. Each run starts by setting up a table of every type the program uses, `main`'s included, so a type a test never touches still costs it about 150 fuel: adding an `Http` call to `main` (its `HttpResponse`, `HttpErr`, ..) moves every test by about 500 fuel, and a small test shows it as several percent.
- **Not checked**: for each method NEW's `main` (and each `--entry`'s, after its name) reaches, what the host does not look at (the SQL, the bodies sent, what is written, ...); then, per program, each changed function (as for tests) that the functions using those methods reach, themselves included (`main` only when no other function uses them, and then everything it reaches), once, after it the grants it is marked under: `flow::init, flow::store: db (changed)`, functions under the same grants on one line, `(new entry)` for an `--entry` the base lacks (all its functions are new); `--json` keeps each grant's `changed` list; a function uses a grant's methods when the grant is passed to it, so with two grants of one type each function names only its own; each dependency added, removed or changed (`dependency web changed (sha256:e4aad9a99560.. -> sha256:91c0a1b2c3d4..): its code is not shown; its authority is above`), compared per program (each its own `kio.deps`), an entry's after its name (`worker.kio: dependency web changed ..`); one added or changed exits 3, as authority added does; under it, `derived` lines for its public API, the module of its name in OLD against NEW's (H71; information, the exit code is the dependency line's): each `pub fn` added (`+ fn path_int<A>(m: Matched<A>, name: Str) -> Result<Int, Response>`), removed (`- fn ..`) or with another signature (`~ fn ..`, then `-> fn ..` on the next line), each `pub struct`'s fields and `pub enum`'s variants added or removed (`~ struct Req: + ip: Str`; a type added or removed whole, `+ struct P { x: Int }`), and, on its own line, a function whose parameters of one type moved, so calls still check and mean something else: `query_int: default, lo, hi -> lo, hi, default (Int, same types: calls still check)`, then each use of it in NEW's own code (not a dependency's), `called at site.kio:277:3 in site::page_of`, or `no call of it in NEW's own code`; a body-only change, `same pub API (fn signatures, struct fields, enum variants)`; a module one side lacks, a count (`+ module web: 2 pub fn, 1 pub struct, 0 pub enum (OLD has no module web)`); a second program's same change, `pub API as above`. `--json` `not_checked.deps[].api`: `{"fns": [{"name", "change", "old", "new"}], "types": [{"kind", "name", "change", "added", "removed"}], "reordered": [{"name", "old", "new", "types", "calls": [{"file", "line", "col", "function"}]}], "in_old", "in_new"}` (`change` `added`, `removed` or `changed`; `fns` and `types` list every item of a module one side lacks), `null` when a side's module does not parse. Constants, private items and bodies are not compared; each fake T gives, `hook: Http: tests ran against hook.http, not a server; the real endpoint's answers are untested` (`not_checked.fakes`, `[{"entry", "grant", "path"}]`, every T2's too; escaped as on the grants line), and when the file at its place beside OLD's program (read as OLD's grants file is) differs, `fake hook.http changed (+3 -0 lines)` (`not_checked.fakes_changed`), each T2's after its entry's name. A `Db` grant G binds `:ro` reads `db: Db query: the SQL text and what it reads`. Under a `Db` line, one `derived` line per changed function it marks that passes a statement: the string literals it passes as the statement to `query`, `exec`, `exec_rows`, `transaction` or `transaction_rows` (a constant's text counts as a literal; a `transaction` list written out, element by element), each once, escaped as on the binds line, then how many are built at run time: `  flow::store: "SELECT id FROM jobs", "UPDATE jobs SET done = 1" .. and 1 built at run time`; `--json` `not_checked.methods[].statements`, `[{"function", "literals", "dynamic"}]`, one per function in `changed` (a function passing none has `[]` and `0`). Only calls on the grant's own leaves count: a statement a helper builds and returns is `dynamic` where it is passed.
- **Identity**: kio's version and commit; what both sides' fuel is counted under, `fuel model 1, wasmtime 50.0.1, engine ..` (`identity.fuel_model`, `identity.wasmtime`, `identity.engine`, as in `kio run --json`'s `used`); and the sha256 of every file each side loads (root, modules and dependencies, and a `dep NAME PATH sha256:..` line per dependency), of G and OLD's file beside it (`old grants`), of T and each fake FILE it names (`test fake hook.http sha256:..`, `identity.test_fakes`, escaped as on the grants line; read once, both sides' tests answered from the same bytes; a FILE `kio test` refuses has no line), of each `--entry-grants` (and OLD's), of each T2 (`digest.kio: entry test grants ..`) and its fakes, of each OLD fake compared (`old test fake ..`), and of the requirements files; a module two entries share once; a new entry's absent OLD file as `old old/api.kio absent`; each side's `kio.deps`, `new kio.deps new/kio.deps sha256:..` (`identity.kio_deps`, `{"old": [{"path", "sha256"}], "new": [..]}`, so a re-pin shows; `identity.deps` stays the dependencies). Each is read again at the end; one that changed while the review ran is an `error`. Then every file under NEW's directory that none of these is, `new unseen new/test.sh` (`identity.unseen`, paths sorted): kio read nothing of it, so a script, a fixture or test data a `--dir` of T gives is for a person to open. Subdirectories are walked, symlinks listed and not followed, `.git` skipped; past 1,000 files the list stops, `new unseen: over 1000 files; the rest not listed` (`identity.unseen_complete` false). A file OLD's review lists unseen that NEW deleted, or replaced by a directory, is `removed unseen ./docs/guide.md` (`identity.unseen_removed`, at NEW's place): a file the program may read at run time; when OLD's listing stops at the cap, `removed unseen: OLD's listing stopped at 1000 files; ..` (`identity.unseen_base_complete` false). `identity.unseen_new` lists those OLD's directory does not also leave unseen with the same bytes (added, changed, or read by OLD; a symlink or a file over 64 MB counts as new); one of those that grants or runs is authority the review did not see (RT1a): a symlink not to a regular file (the walk does not follow it, so a directory behind it is not seen), a `kio.deps` (it pins a program's modules, under any file name), a `*.grants` file, any `*.kio` (a program, or a module only an unreviewed program uses), or a `kio mcp --tools` manifest (JSON with an object naming `program` and `grants`; a `*.json` not a regular file counts), each an Authority `not checked` row naming the file and the fix (for a `.kio`: review its program as an `--entry`) and exit 3; the same file unchanged is not; a listing cut at 1,000 files is exit 3 too (the rest cannot be ruled out: keep fewer files under the program's directory, or review a smaller directory), each `not_checked.methods[]` row has `new`, false when OLD's `main` (or the entry's), under OLD's grants file, gives the same row, and `identity.test_grants_same` is true when every tests' grants file (`--test-grants`, each `--entry-test-grants`) is the file at its place beside OLD byte for byte (RV6). A grants file a side cannot parse has `grants_file.not_compared`; one outside the program's directory has `grants_file` `null` beside `bound`.

Exit 1: a side or entry does not check, G or an entry's grants do not bind, T or a T2 cannot be applied, NEW's tests do not run, a NEW test fails, an obligation of NEW is refuted, the mutant runs did not finish, or a file changed during the review; 3: authority added, a grants file widened (RV7: G's or an entry's grants file, against OLD's, gains a flag line, drops a line that loosens when removed (a limit: `--fuel`, `--timeout`, `--memory`, `--stack`, `--calls`, `--io`, `--kv-mb`, `--db-mb`, `--body-mb`; `--audit`, the log stops; `--kio`, the version pin goes; `--host`, on a non-loopback `--listen` the last one turns the `Host` check off), or OLD has none; removing a grant, `--listen` or `--ws-origin`, or editing comments, stays 0), a grants file not compared (outside the program's directory, a side that does not parse, OLD's over 1 MiB or not a regular file, or OLD sharing NEW's directory: the review cannot show it narrows), a new or changed grants file (by name, or any file that parses as one, RT2b), kio file, `kio mcp` manifest or symlink to a directory the review did not read, or an unseen listing cut at 1,000 files (RT1a), a module the review read whose `fn main` or `fn init` is new or changed, or that, run as a program, gains authority against OLD's module of its name as `kio check --base` compares them (RT2b: a program the review did not review as one), an unseen symlink to a file outside the checkout (one inside is read through for the checks above), a dependency added or changed, a test removed, a contract clause or loop invariant added, removed or changed, a proof lost, or a proof resting on a new assumption, or one resting on a contract whose function's body changed and that nothing proves; 0 otherwise; 2: usage, or a file the review needs cannot be read (a `kio.deps` that does not match its dependency, kind `deps`), or a grants file reached through a symlink inside NEW's directory, or a path a grant names (a tests' grants file's too, RT2b) through one inside the checkout. `--json` gives one object with a field per section, `{requirements, authority, contracts, tests, resources, not_checked, identity}`, `changed`, `summary` (RV3) and `exit: {code, reasons}` (H88): `code` is the process's exit, and `reasons` has one `{section, kind, function, what}` per cause in page order, empty exactly when `code` is 0, the exit-3 causes listed under an exit 1 too. Exit 1: `authority` `check` (a side or entry does not check) or `bind` (a grants file does not bind), `tests` `failed` (a NEW test fails, NEW's tests or T cannot run), `mutants_unfinished`, `mutation_entry` (an entry of the mutations file cannot run), `contracts` `refuted`, `identity` `file_changed`; exit 3: `authority` `added` or `grants_widened` (`what` the first added line, `app.grants: + --dir data=/home`, else the first such line removed, `app.grants: - --calls 100`, or `app.grants: new file`) or `grants_not_compared` (`what` the `not checked` row, `app.grants: outside the program's directory; not compared with the base`) or `unreviewed_authority` (`what` the `not checked` row, the file and why), `dependencies` `added` or `changed`, `tests` `removed` (a test, or a property's cases) or `written_survived`, `contracts` `requires_added`, `ensures_added` (RT1b: apart, since an added `requires` narrows what every `ensures` promises), `clause_removed`, `clause_changed`, `invariant_added`, `invariant_removed`, `invariant_changed`, `proof_lost`, `assumes`, `assumes_weaker` or `assumes_changed`. `what` is the row's text on the page (for authority added, the first line that adds); `function` is set for the contracts kinds and `written_survived`, else `null`. Every field naming a function spells it one way, so a function has one string throughout: the root's bare (`save`), a module's `mod::name` (`flow::store`), an `--entry` program's after its name as given (`worker.kio: deliver`, `worker.kio: lib::touch`); these are `not_checked.methods[].changed`, `.function` and `.statements[].function`, `tests.changed_detail[].reaches`, `tests.unreached_changed[].function` and `tests.mutants.rows[].function` and `.unmutated_changed[].function`, and a test's name follows the same rule. A function of a module the root and an entry both hold is named after the program whose `main` reaches it, the root's first (H91: `cli.kio: flow::oldest_waiting` in a mutant row too, though the mutant runs in the root's program); `contracts[]`, `proof_changes[]`, `kept[]` and `exit.reasons[].function` have a row per program holding the module, each in that program's spelling; on exit 2 there is none, only `{"errors": [..], "ok": false}`, each error as in [JSON output](#json-output). RV3: each `authority.gained[]` row has `param` and `use`, `{text, file, line, col}` of `main`'s parameter and of the first call of the method on what it reaches, in the first of `functions` whose body makes one (`null` when none does, a use only through a `fn` parameter; `text` is the source's first line). `changed[]` has one `{function, program, file, line, col, body_changed, contract_changed}` per program per NEW function, tests aside, whose tokens are not OLD's: `body_changed` when its text without its `requires` and `ensures` changed, `contract_changed` when those or its loop invariants did (an edited invariant sets both; a new function's body changed); `null` when a side does not check. Each `contracts.proof_changes[]` row has `span` (`{file, line, col}` of NEW's line it is about, `null` for a claim gone from NEW), a `refuted` one `values`, `values_ordered` and `replay` (the test to paste); `kept[]` rows have `listed`, whether the page's `kept:` row names the function. Every counterexample's `values` object has `values_ordered` beside it, `[{name, value}]` in parameter order. `summary` holds the page's counts: `proved`, `unknown`, `refuted`, `contradictory` (NEW's obligations by status, each once, as the Contracts rows count them), `kept` (functions with a `kept:` row), `lost` (`lost` rows of `proof_changes`), each `null` without a contract; `mutants: {killed, total, clause_not_listed}` (the Tests `mutants:` line; `null` when none ran) and `tests: {old, new}`, each `{passed, failed}`. `--json-and-page PATH` gives `--json`'s object and writes the text page to PATH in the same run (on exit 2, the errors as the text output gives them); a PATH that cannot be written is exit 2 before the review runs. Keys are added; one is removed, renamed or retyped only after a release with both ([What kio promises](upgrading.md#what-kio-promises)): read the ones you know and skip the rest. `--base` takes a path: for a git revision, write each file out with `git show REV:app.kio > old/app.kio`, modules beside it.

**What it compares.** Two source trees, OLD's and NEW's, each checked, tested and measured by the one `kio` binary that runs the review (its version is in Identity); never an old binary against a new one. So after a kio upgrade, review the change that adapts the code: OLD failing its own tests (`not checked  old: .. the base fails its own tests`) is the new binary refusing what the old one ran, NEW's passing shows the fix, and the fuel lines compare both trees under the new binary. Fuel under the old binary is that binary's to report (`kio test --verbose` with each).

### Reviewing in CI

`action.yml` at the repository root runs `kio review` on a pull request ([examples/action](../examples/action)). It writes OLD from the base commit (every file under the program's directory, and the paths its `kio.deps` names), runs `kio review PROGRAM --base OLD --json-and-page review.txt` once, and writes the job summary from the json: the verdict first, then Authority (each gained method with its `file:line` and the call), Contracts, Tests, Resources and Not checked. Text the json quotes from the code stays on its line (newlines shown as `\n`; controls, format characters such as zero-width, bidi and tag characters, variation selectors and blank fillers as `?`; at most 2 combining marks in a row; 300 characters at most, `..` at a cut) and each section has its own size budget, so quoted code cannot forge a line or push a section out. Authority lists the code's grants and their calls, then each binds line, then the grants files' other added lines (a limit repeated in one file is one line with a count, `app.grants: + --fuel x 3 lines (first: ..)`) and removed lines, then added grant, `--host` and `--ws-origin` lines, widest first; when the budget cuts lines that widen, Why says how many. A `grants_widened` reason is followed by the widest grant line the file adds (`--dir`, `--db`, `--kv`, `--log`, `--http` first; within a flag, writable before `:ro`, fewer path components, more hosts) and their count (`grant line: + --dir data=/home (2 added grant lines)`), unless its line is the only one. When no test ran (the tests' grants cannot be applied), Contracts reads `not run (no test ran)`, the counts `did not run` and Resources `not measured`, never `no contracts` or `0 passed`. Mutants of a clause the solver proved or refuted are counted on one line (`clause mutants: 3 of money::refund ensures 1 not killed (the clause is proved)`), not listed as survivors.

```
### Kio review: FAILED
Why
  fails: contracts.refuted: money::refund: ensures 1 `result >= 0 && result <= paid` refuted at shop/money.kio:3:1: values paid = 0, asked = 1
Contracts
  proved 4, kept 0, lost 0, unknown 0, refuted 1
  refuted: money::refund: ensures 1 `result >= 0 && result <= paid` at shop/money.kio:3:1: asked = 1, paid = 0
    replay (paste it; `kio test` fails on it):
      ...
```

| Verdict | When | Step |
|---|---|---|
| `OK` | exit 0, or exit 3 with every reason allowed by the policy | passes |
| `REVIEW REQUIRED` | exit 3 with a reason the policy does not allow, or a test over a growth limit | fails; with `review-required: pass`, passes and the status workflow waits for approval |
| `FAILED` | exit 1 or 2, or no json, or json that disagrees with the exit | fails |

Inputs: `kio-version` (a release tag) with `kio-sha256` (the archive's sha256 for the runner's OS: set it, or the archive is checked only against a file from the same release), `kio-path` (a binary on the runner instead, for testing or a self-hosted runner), `working-directory` (where kio runs, relative to the repository root, no `..`, not a symlink nor through one; paths in grants files resolve from it as in a local run), `program`, `grants` and `tests` (`--test-grants`), each relative to `working-directory` (a program whose directory goes through a symlink is FAILED: name the directory itself), `grant-args` (grant flags placed right after `--grants FILE`, such as `--value args={}`), `base-ref` (default the pull request's base), `args` (more flags; `args` and `grant-args` take trusted values only, never pull-request context such as `github.head_ref`), `policy` (relative to the repository root), `solver` (`pinned` installs the z3 kio pins, `none`, or a path), `artifact-name` (default `kio-review`; in a matrix, one per job, such as `kio-review-${{ matrix.app }}`), `review-required` (`fail`, the default, fails the step on REVIEW REQUIRED; `pass` passes it and adds `verdict.json` to the artifact, for the status workflow below). Outputs `verdict` and `exit-code`; the summary, json and page are the artifact. In `args`, an `--entry` resolves beside the program and its `--entry-test-grants` from the working directory. The summary names the key of any json it cannot read and fails, rather than stopping without one.

The policy is a file of `key = value` lines, read at the base so a pull request cannot loosen its own: `allow = authority.added, tests.removed` (exit-3 kinds, `section.kind` as in `exit.reasons`; an exit-1 kind is refused; `contracts.clause_added`, split into `contracts.requires_added` and `contracts.ensures_added`, is accepted until the next release and means both; `ensures_added` passes an added `ensures` the prover leaves `unknown` too (the page shows it so), and under `--contracts` such a clause also refuses the inputs it fails on; a change that adds a grant to `main` and its grants file gives both `authority.added` and `authority.grants_widened`), `fuel_growth = 10` and `memory_growth = 10` (percent per test, at least 2). A limit compares a test present on both sides, so a policy with a limit cannot also allow `tests.removed` (a renamed test would escape it); it also flags a test that only gained assertions (each check costs fuel): raise the limit, or add the checks as a new test. Without a policy, every exit-1 and exit-3 reason fails the step. Two more keys say what a label may approve (below): `approve_by_label = KIND ..` (default every exit-3 kind, and `resources.fuel_growth` and `resources.memory_growth` for a test over a limit) and `never_approve = KIND ..` (such a change needs a policy change or a maintainer merging by hand); an unknown or exit-1 kind, or one kind in both, is a policy error. `approvers = LOGIN ..` names the only GitHub logins whose label approves (each still needs write access, must not be an author, and labels after the review finished); set it: without it, a commit whose email links to no account escapes the author check, so its writer could approve their own change.

Approving a REVIEW REQUIRED: run the review with `review-required: pass` and add `examples/action/kio-review-status.yml`, then make branch protection require the status `kio review` (not the review job). The status workflow runs from the default branch on each finished review and on `opened`, `reopened`, `edited`, `labeled`, `unlabeled` and `synchronize` (`statuses: write`, `actions: read`, `pull-requests: write` to remove the label on a push) and never checks out or runs the pull request's code. On a public repository GitHub blocks `pull_request_target` by default: allow it for this workflow with an Actions policy (the repository's or organization's Settings, Actions, Policies), or every label event ends in `startup_failure` and a label never approves. The review workflow runs on an `edited` that changes the base (its job is skipped for a title or body edit, and the status workflow ignores skipped runs), so a retarget is reviewed against the new base. A status is a commit's, so it evaluates every open pull request whose head is that commit and sets the worst result (failure, then pending, then success), naming the pull request (`#7: ..`); it re-reads each pull request just before setting it and sets `failure` if a head or base moved. It sets `success` for OK; `failure` for FAILED, a review that did not finish, a missing, oversized (256 KB) or malformed `verdict.json` (strict JSON, exact keys), one whose `head_sha` is not the pull request's head, one reviewed against another base (`push, or close and reopen the pull request`; right after `opened`, `reopened` or `edited` that is `pending`, `waiting for kio review of the current head and base`), a kind the policy never approves (`needs a policy change: ..`), a deleted head repository, a pull request whose files (compared base to head) include `.github/`, number 300 or more (`too many files to check: N`; the compare lists at most 300), or are not all listed (`changes .github/: a maintainer merges it by hand`; a label never approves it), and no open pull request at the commit; for REVIEW REQUIRED, `pending` (`waiting for approval: <first item> and N more`) until approved, then `success` (`approved by LOGIN: ..`). Approved means: the pull request has the label `kio-review: approved`, and the label's latest `labeled` event is by someone whose permission (checked through the API at each evaluation) is write, maintain or admin, who is neither the pull request's author nor the author or committer of any of its commits (a pull request of over 250 commits cannot be checked and is not approved), and is later than both the end of the latest review run for the head and the head's last change. The last change comes from the pull request's timeline: the latest `head_ref_force_pushed` or `head_ref_restored` event (GitHub's clock) and the latest `committed` event's committer date (set by whoever made the commit; a plain push has no event on GitHub's clock, but it starts a review of the new head, which the label must follow). A timeline that cannot be read is `failure`; one that shows neither a commit nor a force-push of the head leaves the label ignored. A committer date in the future delays approval until then. The label must also be later than the last write of the kio review comments (kio-review-comment.yml's, read through the API; it updates every one, and runs one at a time per head branch), and each must name this head and base; otherwise it is ignored (`label before the review comment for this head was posted` in the log), so a label approves the summary the approver could read. Without the comment workflow no label approves. A label added before a push, or while the review of the head runs, approves nothing: label again once it has finished. An approval is of the latest finished review run of the head, read again at each evaluation; it is not bound to the commit cryptographically (a pull request review bound to its `commit_id` would be; later). Items are one per grant name: a grant added in code and the grants-file line granting it are one item (`grant audit`). Check out the pull request's head in the review job (as below): `verdict.json` records the checked-out commit, and the merge commit is not the head.

The envelope (RV8c): `envelope = FLAG NAME=VALUE` (repeatable) names grants an agent may add without a person. review.py passes the base's policy file to kio as `kio review --envelope FILE`, which reads only its `envelope =` lines: `--dir`, `--kv` or `--db NAME=PATH[:ro]` (that path or beneath it, compared after resolving `.` and `..` from the working directory; `:ro` in the line requires `:ro` on the grant; a path through a symlink is outside), `--http NAME=ORIGIN` (parsed as a grant's origins; `*.internal.example` covers `a.internal.example` and `a.b.internal.example`, not `internal.example`, `xinternal.example`, `internal.example.evil.com` or an IP address, and `*.` before a number, as `*.254`, is malformed; scheme and port equal), `--http-methods NAME=M,..` (the grant's methods a subset), `--LIMIT <= N` for `--fuel`, `--timeout`, `--memory`, `--stack`, `--calls`, `--io`, and `--rng`, `--clock`, `--log NAME[=..]` (equal). NAME may be `*`. Never inside: `--secret`, `--hmac`, `--http-header`, `--value`, a removed limit not added again within its bound, a removed `--audit`, `--kio` or `--host`, any other flag; a line naming one, or malformed, is exit 2 naming the line. In `--json`, each `authority.added` and `authority.grants_widened` reason gains `inside_envelope`: the sorted line numbers covering it, or `null`. `added` is inside when every grant of `main` whose use changed is granted only by flags inside, the grants file's and the command line's (`grant-args`) both; `grants_widened` when every widening line of the file is. The verdict stays REVIEW REQUIRED, exit 3. A `verdict.json` item (both reasons of a grant) is inside when both are and no kind in it is in `never_approve`; the status workflow approves it without a label, and the rest as before: all inside is `success`, `approved: inside the envelope (policy line 2)`, and with labelled ones `..; approved by LOGIN: ..`. The summary lists `approved: inside the envelope (policy line 2): grant audit`. `.github/` and files no job reviews are never inside. An empty envelope approves nothing. Paths compare as text from the directory kio review runs in (the Action's `working-directory`), so the envelope assumes the program runs from there too: `kio mcp` resolves a grants file's paths from tools.json's directory, and an absolute grant path compares through the CI checkout's path. A grant path is split as the host splits it: `--dir w=:ro` is a writable directory named `:ro`; an envelope path starting `:ro` is malformed (write `.:ro`).

Files no job reviews (RT2c): each job reviews only the directory its program is in (kio lists every file there it did not read), so a changed file outside every job's (a new app's directory, a script at the root or beside the program's directory) would pass unread. review.py writes `coverage.json` to the artifact: the program's directory, the files outside it kio read (a dependency through `kio.deps`, a grants file) and the policy's `unreviewed_ok` globs. Both workflows take the pull request's changed files from the API (both names of a rename, removed files too; fewer listed than `changed_files` is no summary and `failure`) and flag each one outside `.github/` that is under no job's directory, read by no job and matched by no glob: the comment starts with REVIEW REQUIRED and `not reviewed by any job: PATH` (20, then `and N more`) and collapses no app; the status is pending on an item of kind `coverage.unreviewed_path`, approved by the label as other items (`approve_by_label` and `never_approve` take the kind). `unreviewed_ok = GLOB ..` (repeatable) names paths that need no review, matched against the whole path from the repository root: `*` and `?` within a segment, a `**` segment any number of them (`*.md` is the root's Markdown only, `**/*.md` all of it, `docs/**` everything under docs). With several jobs a glob counts only when every job's policy has it. The default is none, so every file outside a job is listed; only a job whose program is at the root covers every file. An artifact without `coverage.json` (an older action, a job that stopped before kio reviewed) covers nothing. Keep the matrix (directories, programs, policy, args) static in the workflow file, never generated from the repository's files, or a pull request chooses what is reviewed.

What the status protects against: authors without write access, and merging by accident. It does not protect against a person with write access acting in bad faith: anyone with write access, and any workflow with `statuses: write`, can set a `kio review` status. So set the required check's expected source to GitHub Actions, restrict who can push `.github/workflows/**` (a ruleset), and keep every file the review workflow executes under `.github/`: a local action (`uses: ./..`) or a script from the repository elsewhere is the pull request's to change. A fork's author can put a maintainer's email on their commits, so that maintainer counts as an author and cannot approve: another approver labels instead. A just-merged head can get `failure` (`no open pull request at this head`) from a late event; it is harmless, as nothing is left to merge.

The review job needs `contents: read` only and no secrets: it runs the pull request's code. Check out the pull request's head (`ref: ${{ github.event.pull_request.head.sha }}`), not the default merge commit, so NEW and the base commit OLD is read from line up. `examples/action/kio-review-comment.yml` posts the summary as a comment from a separate `workflow_run` job (`pull-requests: write`) that never checks out or runs the pull request's code: it takes only runs of `.github/workflows/kio-review.yml`, finds the pull requests from the event (open, at the reviewed commit, same repository and branch, every page of them), posts on each whose base is the one `base_sha` every artifact's coverage.json names (several when one branch is opened against two bases at one commit; the header reads `**kio review** of HEAD against BASE`), and when none is (another base, an artifact without coverage.json from an older action) or over 100 share the head, replaces every one's comment with `no review summary for SHA against this base (BASE)` or `.. N open pull requests share this head` and fails the job; it shows no summary for one that changes `.github/`, posts every `kio-review*` artifact of the run as text in code blocks under the commit's sha (names checked, at most 30 artifacts and 50 MB), and replaces its comment with `No review summary for SHA` when they are missing. With more than one job, each is labelled by its matrix value; an OK with nothing new to read is one line linking its job summary, every other summary in full, and a job that left no artifact is named (`no summary (job review (etl): cancelled)`); a matrix wants `fail-fast: false`. A summary is cut by characters, as GitHub counts a comment, with `.. cut here (the artifact has it all)` at the cut. A comment GitHub refuses becomes `summary could not be posted for SHA`. Nothing new to read: review.py writes `<!-- kio-review: collapsible -->` on the summary's second line (quoted code is inside the fence below it, so cannot forge it) when the verdict is OK with no Why, Authority shows no change and every grants file given (the root's and each entry's) was compared with OLD's and is unchanged (outside the directory or not parsing counts as changed), no tests' grants file changed, no contract or clause changed, no contract mutant survived, no test was added, failed, was removed or had its text or reach changed, no changed code is unreached, unmutated or has a surviving mutant, every changed function is in `tests.reached_changed` or `tests.unreached_changed`, no test's fuel or peak memory grew more than 10%, no clause is unreached by tests while any function changed, and every Not checked line is standing: each unseen file and each blind-spot row is in OLD's review too (`unseen_new` and `unseen_removed` empty, both listings complete, no symlink of the base under the directory removed (review.py: `symlinks kio did not read, removed: ..`), no submodule entry under it on either side (review.py: `submodules kio cannot read: ..`; one new or changed is REVIEW REQUIRED, `authority.unreviewed_authority`, exit-code 3), every row's `new` false, none marking changed code), no dependency or fake changed, no test fake, no requirements diff. The summary now shows each entry's grants-file change and binds line too. Anything else, or a json without those keys, is in full. A pull request can edit the review workflow itself, so protect `.github/` (CODEOWNERS) for the check to mean anything. `tools/review-action/test.sh` runs the action's steps on a scratch repository.

A real run: kio-web reviews each app with kio tests on every pull request ([its workflow](https://github.com/danglangs/kio-web/blob/main/.github/workflows/kio-review.yml), [pull request 3](https://github.com/danglangs/kio-web/pull/3)).

## Compiling

Every `kio run` compiles the program to native code in memory (about 20-25 ms of a hello run's 30 ms); nothing compiled is kept on disk or loaded from it, since native code loaded from a file a program could write would run as the host. `--listen` compiles once at startup. Earlier versions kept compiled programs in `~/.cache/kio` (or `$XDG_CACHE_HOME/kio`); kio no longer reads that directory, and you can delete it.

## Built-ins

`Json` (`s.parse_json()` gives `Result<Json, Str>`, `j.to_json()`, accessors `get`, `at`, `as_str`, ..), `HashMap<K, V>` (insertion-ordered, beside the key-ordered `Map`), generic functions and types with `T: Eq` and `T: Ord` bounds, `<` on `Str` by bytes, `sort_by`, `join`, `sha256`, `to_hex`, `from_hex`, `try_to_str` (`None` for bytes that are not UTF-8) and `ct_eq` (constant-time compare). Every method: [language.md](language.md).

## From source

`cargo test` runs every suite (the fuzzers and generated-program suites at quick counts; `KIO_FULL=1` for CI's, `tools/test.sh` to run the test binaries three at a time); `cargo run -p kio -- run file.kio` runs without installing. `examples/tour/demo.sh` walks through the report, a rejected helper, a refused escape and a fuel stop.
