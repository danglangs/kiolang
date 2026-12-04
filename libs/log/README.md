# log

Structured log lines, JSON or logfmt, with levels, a threshold, context fields, redaction and request ids, written to a `Log` you pass in. One file, `log.kio`.

## Authority

Only what you pass ([authority.txt](authority.txt)): `write` and `debug`/`info`/`warn`/`error` call `out write` on your `Log`; `request_id` and `request_id_of` draw from your `Rng`. Everything else is pure: `line` and `request_line` render the text, so tests assert lines exactly.

## Dependencies

[libs/router](../router): requests are `router::Request`s (log.kio declares `mod router;`), so your kio.deps pins router and the url library router declares too; `kio deps pin` adds them.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
log     ../libs/log/log.kio
router  ../libs/router/router.kio
url     ../libs/url/url.kio
```

```
mod log;

fn main(input: Dir, out: Log) -> Result<Str, IoErr> {
  let l = log::with(log::logger(log::Format::Logfmt, log::Level::Info), [log::str("job", "import")]);
  let names = input.list("")?;
  let _ = log::info(out, l, "listed", [log::int("files", names.len()), log::str("password", "x")]);
  Ok("done")
}
```

writes, for a directory of three files, `level=info msg=listed job=import files=3 password=[REDACTED]`.

[examples/server.kio](examples/server.kio) is a `--listen` handler over libs/router that logs one line per request (`request_line`: warn for a 4xx), with the client's `x-request-id` or a fresh one (`request_id`), set on the response too. The handler takes the `router::Request` and the `Rng`, so its tests cover the id and the line:

```
$ cd examples && kio run server.kio --listen 127.0.0.1:8080 --log out=- --rng rng --value level=info
main            : req body header_names header_values method target, res send, out write, rng bytes, level get
handle          : rng bytes
log::request_id : rng bytes
...
listening on http://127.0.0.1:8080
req 1: level=info msg=request request_id=e61f1002d068a032 method=GET path=/health status=200
req 2: level=warn msg=request request_id=abc-123 method=GET path=/missing status=404
req 3: level=warn msg=request request_id=2c65caf3a65f13f2 method=POST path=/health status=405
```

(`curl /health`, `curl -H 'x-request-id: abc-123' '/missing?q=1'`, `curl -X POST /health`; the host adds `req N: `.)

## API

| Item | Meaning |
|---|---|
| `Level::Debug`, `Info`, `Warn`, `Error`; `Format::Json`, `Logfmt` | |
| `Field { key: Str, value: Json }` | built by `str`, `int`, `float`, `bool`, `json(key, v)`; `time(key, ms)` is `ms.iso_utc()` text (the number outside years 0000-9999) |
| `Logger { format, min, redact, fields }` | `logger(format, min)`: no context, `redact` = `sensitive()` |
| `with(l, fields)`, `redacting(l, names)` | a copy with context fields or redacted names appended; `with` `ensures` the format, `min` and redacted names are `l`'s (`tested`) |
| `enabled(l, level)` | `level` at or above `min` |
| `line(l, level, msg, fields) -> Option<Str>` | the rendered line, `None` below `min` (pure). It `ensures` `Some` exactly when `enabled(l, level)`, and a logfmt line starts `level=<level> ` (both `proved` by `kio check log.kio --prove`) |
| `write(out: Log, l, level, msg, fields) -> Result<(), LogErr>` | `out.write(line)`; nothing below `min` |
| `debug`, `info`, `warn`, `error(out, l, msg, fields)` | `write` at that level |
| `parse_level(s)`, `parse_format(s)`, `level_str(level)` | `debug info warn warning error` and `json logfmt`, any case; for a `--value` |
| `sensitive()` | `authorization cookie set-cookie password passwd secret token access_token refresh_token api_key apikey` |
| `REDACTED` | `"[REDACTED]"` |
| `valid_request_id(s)` | 1-128 bytes of `A-Z a-z 0-9 - _ . :` |
| `pick_request_id(given: Option<Str>, random: Bytes)` | `given` if valid, else `random` as hex |
| `request_id(r: router::Request, rng: Rng)` | the `x-request-id` header if valid, else 8 bytes of `rng` as 16 hex digits; draws only then |
| `request_id_of(given: Option<Str>, rng: Rng)` | `request_id` from a header's value, for a request that is not a `router::Request` |
| `request_line(l, r: router::Request, res: router::Response) -> Option<Str>` | `line` with msg `request` and `method`, `path` (without the query, which may hold a token), `status`; warn for a 4xx, error for a 5xx, else info |
| `for_request(l, id)` | `with(l, [str("request_id", id)])` |

## Rules

- Order: `level`, `msg`, the logger's fields, then the call's. A repeated key keeps its first place and its last value, so a call overrides context. A field named `level` or `msg` is written as `fields.level` / `fields.msg`.
- JSON: `{"level":"info","msg":"..",..}`, each key and value as `to_json` writes it (a `Float` `2.0`, NaN and infinities `null`), and DEL as `\u007f`.
- logfmt: `level=info msg=.. k=v`. Key bytes outside `!`..`~`, `=` and `"` become `_` (an empty key is `_`). A value is a `Str` as is, a number by `to_str`, `true`/`false`, `null`, an array or object as its JSON; it is quoted when empty or holding a space, a control byte, DEL, `=` or `"`, and inside quotes `\` `"` LF CR tab are `\\` `\"` `\n` `\r` `\t` and other control bytes `\u00XX`.
- Neither format writes a control byte, so a line is one record. The host still escapes what it writes (exact set and an unescape recipe: [guide.md](../../docs/guide.md#rng-clock-log)): `\` as `\\`, and U+2028, U+2029, C1 and bidirectional controls as `\u{XX}`. A JSON line with an escape in it (`"say \"hi\""`) therefore reaches the file as `"say \\"hi\\""`. For JSON lines a reader parses as they are, grant `--log out=path:json`: each JSON line is written as it is (those characters inside strings as JSON escapes, the same value), and a logfmt line as a JSON string ([FRICTION.md](../FRICTION.md) 88).
- Redaction: a field whose key equals a `redact` name (ASCII case ignored), context fields included, is written as `"[REDACTED]"`; inside a `json` value, every object key at any depth (arrays included) the same. The message and values are never scanned: do not put secrets in `msg`. To log without redaction, `log::Logger { redact: [], ..l }`.
- A request id from `--rng rng=seed:N` is the same every run (per request number): fine for tests, but use `--rng rng` (OS randomness) in production if ids must not be guessed.

## Tests

```
$ kio test tests.kio
24 passed, 0 failed
```

Exact lines for both formats, every value kind, quoting and escapes, key sanitizing, the threshold, repeated and reserved keys, redaction (flat, nested, context, empty list), request ids (`request_id` from a `router::Request`'s header in any case, `request_id_of` keeps a valid one and draws only otherwise, checked against a second `Rng` on the same seed), `request_line`'s level at each status edge and its path without the query; properties: no line holds a control byte or DEL, a JSON line parses back to its fields, a redacted value never appears in the line, a picked id is always valid, and `with`'s and `line`'s contracts (with `logfmt_line`'s, a logfmt line starts `level=<level> msg=`) hold at every level against every threshold. `kio test` gives a `Log` as a buffer shown only when a test fails, so lines are asserted through `line` (FRICTION 89); `writes_through_log` checks that writing succeeds. [mutants](mutants): 11 wrong behaviours, each failing a test: 7 in `request_id_of`, `request_id` and `request_line`, and for LIB69 one per contract clause (`with` resetting `min`, `line` rendering below the threshold or logfmt as JSON, `lvl=` for `level=`); the code before LIB32 has none written yet.

## Cost

About 34,000 fuel per line with five fields (JSON; logfmt 28,000) and 1,500 below the threshold, so a `--listen` request (10M fuel) can log a few hundred lines. Rendering pushes bytes; the redaction check compares lengths before bytes (a `to_lowercase` per name doubled the cost: FRICTION 91). Under `kio test`, `kio review` and `kio run --contracts` the contracts add about 2,500 fuel a `with` (it compares the redacted names) and 1,400 a logfmt line (500 JSON); a plain `kio run` pays nothing.
