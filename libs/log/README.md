# log

Structured log lines, JSON or logfmt, with levels, a threshold, context fields, redaction and request ids, written to a `Log` you pass in. One file, `log.kio`.

## Authority

Only what you pass ([authority.txt](authority.txt)): `write` and `debug`/`info`/`warn`/`error` call `out write` on your `Log`; `request_id` reads your request's headers and draws from your `Rng`, `request_id_of` only draws. Everything else is pure: `line` renders the text, so tests assert lines exactly.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
log  ../libs/log/log.kio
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

[examples/server.kio](examples/server.kio) is a `--listen` handler that logs one line per request, warn for a 4xx, with the client's `x-request-id` or a fresh one:

```
$ cd examples && kio run server.kio --listen 127.0.0.1:8080 --log out=- --rng rng --value level=info
main            : req header_names header_values method target, res send, out write, rng bytes, level get
log::request_id : req header_names header_values, rng bytes
...
listening on http://127.0.0.1:8080
req 1: level=info msg=request request_id=e61f1002d068a032 method=GET path=/health status=200
req 2: level=warn msg=request request_id=abc-123 method=GET path="/missing?q=1" status=404
req 3: level=warn msg=request request_id=2c65caf3a65f13f2 method=POST path=/health status=405
```

(`curl /health`, `curl -H 'x-request-id: abc-123' '/missing?q=1'`, `curl -X POST /health`; the host adds `req N: `.)

[examples/routed.kio](examples/routed.kio) does the same over libs/router: the handler takes a `router::Request` and the `Rng`, picks the id with `request_id_of` and sets it on its `router::Response`, so its test covers the id (`handle : rng bytes`).

## API

| Item | Meaning |
|---|---|
| `Level::Debug`, `Info`, `Warn`, `Error`; `Format::Json`, `Logfmt` | |
| `Field { key: Str, value: Json }` | built by `str`, `int`, `float`, `bool`, `json(key, v)`; `time(key, ms)` is `ms.iso_utc()` text (the number outside years 0000-9999) |
| `Logger { format, min, redact, fields }` | `logger(format, min)`: no context, `redact` = `sensitive()` |
| `with(l, fields)`, `redacting(l, names)` | a copy with context fields or redacted names appended |
| `enabled(l, level)` | `level` at or above `min` |
| `line(l, level, msg, fields) -> Option<Str>` | the rendered line, `None` below `min` (pure) |
| `write(out: Log, l, level, msg, fields) -> Result<(), LogErr>` | `out.write(line)`; nothing below `min` |
| `debug`, `info`, `warn`, `error(out, l, msg, fields)` | `write` at that level |
| `parse_level(s)`, `parse_format(s)`, `level_str(level)` | `debug info warn warning error` and `json logfmt`, any case; for a `--value` |
| `sensitive()` | `authorization cookie set-cookie password passwd secret token access_token refresh_token api_key apikey` |
| `REDACTED` | `"[REDACTED]"` |
| `valid_request_id(s)` | 1-128 bytes of `A-Z a-z 0-9 - _ . :` |
| `pick_request_id(given: Option<Str>, random: Bytes)` | `given` if valid, else `random` as hex |
| `request_id(req: Incoming, rng: Rng)` | the `x-request-id` header if valid, else 8 bytes of `rng` as 16 hex digits |
| `request_id_of(given: Option<Str>, rng: Rng)` | `request_id` from the header's value, for a handler holding a `router::Request` (or any request type): `log::request_id_of(router::header(r, "x-request-id"), rng)`; draws from `rng` only when `given` is missing or not valid |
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
20 passed, 0 failed
```

Exact lines for both formats, every value kind, quoting and escapes, key sanitizing, the threshold, repeated and reserved keys, redaction (flat, nested, context, empty list), request ids (`request_id_of` keeps a valid one and draws only otherwise, checked against a second `Rng` on the same seed); properties: no line holds a control byte or DEL, a JSON line parses back to its fields, a redacted value never appears in the line, a picked id is always valid. `kio test` gives a `Log` as a buffer shown only when a test fails, so lines are asserted through `line` (FRICTION 89); `writes_through_log` checks that writing succeeds. [mutants](mutants): 3 wrong behaviours in `request_id_of`, each failing a test (the code before LIB32 has none written yet).

## Cost

About 34,000 fuel per line with five fields (JSON; logfmt 28,000) and 1,500 below the threshold, so a `--listen` request (10M fuel) can log a few hundred lines. Rendering pushes bytes; the redaction check compares lengths before bytes (a `to_lowercase` per name doubled the cost: FRICTION 91).
