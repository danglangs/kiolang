# H44: large files. `Dir.read_range`, `Dir.stat`, byte scanning

Approved by the maintainer 2026-12-01 (the recommended column) and built as H44 (guest-host-todo.md); the guide (Dir) is the reference now. Context: A6's log analyzer (a6-findings.md:3,
#1, #4) must read lines appended since the last run, read files of 100 MB or more, and recognize a file after rotation.
Today `Dir.read` stops at 10 MB (`READ_CAP`, lib.rs:194, guide.md:519), reads whole files only, and nothing reports a
size or an identity; `Bytes` has no `find`, `split` or `lines` (language.md:129), and one bad byte makes `try_to_str`
`None` for a whole file. The conventions matched below are `read`, `exists` and `list` (lib.rs:1663-1716, 1741-1821).

## The functions

```
fn read_range(self, path: Str, offset: Int, len: Int) -> Result<Bytes, IoErr>   // logs.read_range("access.log", off, 1048576)?
fn stat(self, path: Str) -> Result<FileStat, IoErr>                              // logs.stat("access.log")?.size
struct FileStat { size: Int, inode: Int }                                       // built in, as HttpResponse (language.md:217)
```

caps.wit, appended after `append` (or after H43's `create-dir`, whichever lands first) so no method index moves; the record
beside `io-err`, as `net` keeps `http-response` beside `http-err` (caps.wit:30). No new `io-err` variant.

```
   variant io-err { not-found, denied, too-large, invalid-path, exists }
+  // A regular file's size in bytes and its inode number (`st_ino`, the bits as s64; only equality
+  // means anything): the same under two names and across appends, new after a rotation. No time,
+  // mode or owner.
+  record file-stat { size: s64, inode: s64 }
   ...
     append: func(path: string, data: list<u8>) -> result<_, io-err>;     // create or append, one write per call
+    // `len` bytes from byte `offset`, fewer at the end of the file and none at or past it; `len`
+    // over 10 MB is too-large with nothing read; a negative argument stops the run.
+    read-range: func(path: string, offset: s64, len: s64) -> result<list<u8>, io-err>;
+    stat:       func(path: string) -> result<file-stat, io-err>;        // a regular file; a directory is denied
```

## Decisions

| Question | Recommendation | Alternatives | Reason |
|---|---|---|---|
| Streaming or ranged | Ranged: `read_range` is stateless, one open and one positioned read per call; the cursor is the program's `Int`, kept in a `Kv` across runs (A6's need) | a `reader` resource with `next() -> Bytes` | a reader is a capability a call creates, against "never created" (design.md, Components) and the attenuation question (design.md, Open questions); it needs a lifetime, a drop and an fd limit, and its audit line could not say what was read without an offset anyway. 100 MB in 1 MB chunks is 100 calls of `--calls` 10,000 (guide.md:515) |
| `len` cap | `READ_CAP` (10 MB), the one constant; over it `Err(TooLarge)` and nothing read or charged | clamp to the cap; a larger cap for ranges | a silent clamp hides the limit; `Kv.scan` refuses a `limit` outside its range as `too-large` (caps.wit:75); 10 MB bounds guest and host memory per call (H45) |
| At or past the end | A short `Bytes`; `offset >= size` or `len == 0` is `Ok([])`, 0 bytes charged, one call | `Err(NotFound)`; a new `eof` variant | `pread`'s rule; a tail reader at the end is the common case, and a file truncated between `stat` and `read_range` must not stop the run: the program sees fewer bytes and asks `stat` |
| Negative `offset` or `len` | The run stops: "`Dir.read_range(offset -1)`: offset and len must be 0 or more", checked in the host (`wasmtime::bail!`) and clamped in the guest | `Err(InvalidPath)` | `Rng.bytes` past 65,536 (caps.wit:107, lib.rs:2939-2941, caps.rs:685) and a negative `slice` (language.md:128) are runtime errors: a negative offset is a bug, not a condition |
| One file per call | `open_regular` once (lib.rs:1296-1303), then `seek` and `take(len).read_to_end` on that fd; no precheck, no second open; a symlink inside the root is followed as `read` and `exists` follow it (lib.rs:1708) | `kind()` then open | as `read`: the bytes of one call come from one file even if the name is renamed or swapped mid-call; a swap to a link out of the root is cap-std's `InvalidPath` (lib.rs:1320) |
| `stat` | `dir.metadata(path)` (follows inside the root, as `exists`, lib.rs:1708-1716): `size` and `inode`; a directory, FIFO or socket is `Err(Denied)` (as `read` on one: lib.rs:1298-1302 through `io_err`); missing is `NotFound` | `is_dir` field; `exists` extended | `exists` already answers "file or directory"; `stat` describes what `read_range` can read |
| Identity for rotation | The inode, no device, no mtime | size and mtime; nothing (A6's first-line hash); an opaque host-hashed id | logrotate renames `access.log` to `access.log.1` (the inode travels with the bytes) and the new file gets a new one: the signal every log shipper keys on. mtime hands a program without `--clock` the host's time: a covert clock against "a run with none is deterministic" (design.md, Rng, Clock, Log), and a same-size rewrite in one second passes unseen. A first-line hash fails on files sharing a first line (a CSV header). A hashed id hides nothing (sha256 over a small inode space is brute-forced) and needs a stable key. What an inode reveals: one number the filesystem assigned, nothing of the path, the contents or other grants; a program can already learn "two names, one file" by reading both. A mount beneath the root may repeat an inode: documented, not hidden |
| `--io` | `spend_io(data.len())` (lib.rs:1568-1575) on the bytes returned, after the read; a refused or failed call charges 0 (H46's rule, not the 10 MB `read` charges at lib.rs:1755); `stat` charges 0, as `exists` | charge `len` requested | the audit `bytes` is the io delta (lib.rs:1481); a program that asks for 1 MB at the end pays for what it got |
| Audit | One line each through `call` (lib.rs:1454-1489); `read_range` adds `,"offset":O,"len":L` through `audit_extra` (lib.rs:1467) as `Rng.bytes` adds `,"n":N` (lib.rs:2938) | | a reviewer sees which bytes of which file each run read |
| `:ro` | Allowed: reads. lib.rs:2741 `["write", "create", "append", "remove"]`, review.rs:37 and `read_only` (lib.rs:1584-1589) unchanged | | H27's list is writes (design.md, Dir) |
| Authority report | `COVERS` rows `("Dir", "read_range", &["read"])` and `("Dir", "stat", &["read"])`, as `exists` is covered by `read` (report.rs:525) | standalone | the same bytes on the same grant: moving a program from `read` to `read_range` is no new reach in `kio check --base`; the report line still names each (`main : logs read_range stat`) and the audit tells them apart |
| The 10 MB `read` cap | Stays. `read` is the whole-small-file form; its `TooLarge` now has an answer | raise it; a flag | a larger `read` is a larger guest `Bytes` and a larger host copy (H45: host RSS grows with bytes read); every file over the cap is `read_range`'s |

```
{"event":"call","seq":3,"cap":"logs","kind":"Dir","method":"stat","arg":"access.log","bytes":0,"result":"ok","ms":0.0}
{"event":"call","seq":4,"cap":"logs","kind":"Dir","method":"read_range","arg":"access.log","bytes":1048576,"result":"ok","offset":0,"len":1048576,"ms":0.9}
{"event":"call","seq":5,"cap":"logs","kind":"Dir","method":"read_range","arg":"access.log","bytes":0,"result":"too-large","offset":0,"len":10485761,"ms":0.0}
```

## Races with a writer

The host promises per call only: each `read_range` is one file's bytes at those offsets as they were during the call; each
`stat` one `fstat`. Between calls the file may grow, shrink or be replaced, and the protocol is the program's, as A6 wrote it
(a6-findings.md:16, correct through rotation, truncation, a partial final line and a `kill -9`):

```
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
```

A partial last line is left for the next run (the cursor stops after the last `\n`); a file truncated after `stat` returns
short or empty and the next run's `stat` sees `size < offset`; a rotation after `stat` reads the old file's tail under the
new name only if the new file is longer than the cursor (the next run's inode check corrects it; the window is one run's).
A line over `CHUNK` stalls the cursor: the program's choice (raise `CHUNK`, or skip to the next `\n`), named in the guide.

## `Bytes` built-ins

Language first (CLAUDE.md: interpreter, then the pinned compiler task). Each is the `Str` method's code over the same
bytes, so the guide's figures hold (`contains` under 1 fuel a byte, language.md:128; "Fast forms", guide.md:529-535) and a
hand-written byte loop at 29 fuel a byte (277M fuel a 9.5 MB file, a6-findings.md:19) becomes one call.

| Method | Rule | Matches |
|---|---|---|
| `find(Bytes) -> Option<Int>`, `rfind(Bytes) -> Option<Int>` | first or last match's offset; an empty needle is `Some(0)` or `Some(len)` | `Str.find` (eval.rs:1255; `text::find_opt`, text.rs:673, already over `&[u8]`); `Str.rfind` added in the same change for symmetry |
| `split(Bytes) -> List<Bytes>` | an empty separator is a runtime error | `Str.split` (eval.rs:1226-1235; abi.rs:275-283) |
| `lines() -> List<Bytes>` | split at `\n`, a `\r` before it dropped, no trailing empty element | `Str.lines` (eval.rs:1236; text.rs:497-500: Rust's `str::lines`) |
| `to_str_lossy() -> Str` | each maximal invalid sequence becomes U+FFFD (`String::from_utf8_lossy`); valid bytes are `to_str()`'s result at `try_to_str`'s cost | `try_to_str` (eval.rs:1270; abi.rs:747); A6 #4's whole-file `None` |

Where: check.rs:1818 types and the 2065 name list; lower.rs:1005-1020; `Builtin` (ir.rs:271-313); eval.rs beside the `Str` arms;
abi.rs `rt_bytes_*` beside `rt_str_*`; codegen. Not taken (`slice` and `==` do them; add on an app's need): `starts_with`, `trim`.

## One host path

interp.rs:308-313 gains `("Dir", "read_range", [Value::Str(p), Value::Int(o), Value::Int(n)])` and `("Dir", "stat", [Value::Str(p)])`
calling `HostDir::read_range`/`stat`; runtime caps.rs:211-216 gains `rt_cap_dir_read_range(ret, h, path, offset: i64, len: i64)` and
`rt_cap_dir_stat(ret, h, path)` (the record to a struct as `rt_cap_http_send` builds `HttpResponse`); codegen derives the names
(codegen/src/lib.rs:3450); the checker's table is `cargo run -p capgen`. Both paths reach `State::read_range_file` and `State::stat_file`.

## Hints

- Checker (check.rs:3601-3603, `suggest` with "Dir has: .."): `d.read_at`, `d.pread`, `d.seek`, `d.read_from`, `d.open` get "use
  `read_range(path, offset, len)`"; `d.size`, `d.len`, `d.metadata`, `d.file_size` get "use `stat(path)?.size`"; `b.from_utf8_lossy`
  gets "use `to_str_lossy()`"; `b.find(" ")` (a `Str` argument) keeps its type error with the hint "`\" \".to_bytes()`".
- Runtime: `Err(IoErr::TooLarge)` prints as today (`error: IoErr::TooLarge`, `to_str()` "too large", language.md:159); the guide's
  limits row (guide.md:519) says "none: read it in ranges, `read_range`", as the `Db` row says "page with `LIMIT ?`" (guide.md:518).
  A negative argument's message is above; `Rng`'s shape (lib.rs:2940).

## Done when

- host/tests/dir.rs: `read_range_chunks_reassemble_the_file` (a 25 MB file in 1 MB and 10 MB chunks equals the file; `read` on it is
  `TooLarge`); `read_range_at_and_past_the_end_is_empty` (`offset == size`, `offset > size`, `len 0`: `Ok([])`, `--io` unchanged);
  `read_range_len_over_the_cap_is_too_large` (`READ_CAP + 1`, nothing charged, as dir.rs:66-75 checks `list`); `read_range_negative_stops_the_run`;
  `stat_size_and_inode` (size grows with `append`, inode constant; a hard link shares it; rename plus a new file changes it; a directory
  `Denied`, a symlink inside followed, missing `NotFound`); both in the `bad` and empty/NUL loops of `escapes_are_invalid_path`
  (dir.rs:186-207); `report_lists_the_new_methods` (dir.rs:215) gains them.
- host/tests/dir.rs, the adversarial pattern: a thread appends while `read_range` loops (every chunk is the final file's bytes at
  its offset); a thread truncates and rewrites (never an error, never bytes past the file); a thread swaps the name between a file
  and a symlink out of the root (each result is inside bytes or `InvalidPath`; nothing outside read, checked as dir.rs:209-211).
- host/tests/dir_ro.rs:47: both work on `:ro`, both paths; dir_ro.rs:89 still refuses only writes.
- host/tests/audit.rs:190: the three lines above, `bytes` the delta, `offset` and `len` present, a `too-large` line with `bytes` 0.
- host/tests/dir_read_range.rs as dir_append.rs:26: interpreter and compiled agree on every outcome; `--io 1` stops the second
  chunk ("too much I/O"); `--calls 2` stops the third call.
- lang/tests/builtins.rs (beside `try_to_str`, line 381): `find`, `rfind`, `split`, `lines` (`\r\n`, no trailing empty, `[]` on
  empty), `to_str_lossy` (one bad byte: U+FFFD, the rest kept; valid: equals `to_str`); a property: for UTF-8 `s`,
  `s.to_bytes().lines()` is `s.lines()` mapped to bytes; host/tests/differential.rs covers them compiled.
- host/tests/docs_examples.rs: `tail` above over the 113 KB log as `Bytes`, fuel pinned at 5% (guide.md:531).
- A6's scenario as a `kio test` on a `Dir` (guide.md:691): three lines from `Cursor { inode: 0, offset: 0 }` gives three and the
  cursor at the end; a partial line appended gives none and the same cursor; completed, one; rename plus a new file, the new
  lines from 0; truncate, from 0. Then the held-out program's 10 files of 100 MB under `--io 1100`, `hourly.csv` byte-identical
  to the Python twin, and the 1% rerun reading about 10 MB under the default `--io`, not 15.6 MB of whole files (a6-findings.md:10).
- `cargo run -p capgen` leaves `caps_gen.rs` unchanged (CI). Docs: caps.wit comments; language.md:129 (`Bytes` row), :202 (`Dir` row),
  :217 (`FileStat`); guide.md:53, the `Dir` section (65-79: the `tail` protocol, the `CHUNK` note), :519; design.md "Dir" (one file
  per call, what `stat` exposes); report.rs `COVERS`; status.md:156 and guest-host-todo.md:249 closed; README's capability table.

## Open for the maintainer

1. `inode` in `FileStat` (recommended: the rotation signal, one filesystem-assigned number exposed) or `size` alone (rotation
   detected only by `size < offset`, which a same-length rewrite defeats).
2. Negative `offset`/`len` stops the run (recommended, as `Rng` and `slice`) or is `Err(TooLarge)` (a program can recover; the
   variant's name misleads).
3. `COVERS`: `read_range` and `stat` covered by `read` (recommended) or standalone, which decides whether adopting them in a
   program that already reads shows in `kio check --base` and `kio review`.
