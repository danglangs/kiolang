# multipart

`multipart/form-data` (RFC 7578): the boundary of a request's `Content-Type`, the parts of its body (HTML forms, file uploads), and a body built from parts for a client posting files. One file, `multipart.kio`; it uses no other library.

## Authority

None ([authority.txt](authority.txt)): every function is pure. A program that uploads is charged with what it does with the parts (an `uploads write`, a `db exec`).

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
multipart  ../libs/multipart/multipart.kio
```

An upload form under `--listen` ([examples/upload.kio](examples/upload.kio)): each file is stored under its hash, never under the name the browser sent.

```
mod multipart;

fn upload(content_type: Str, body: Bytes, uploads: Dir) -> Result<Str, Str> {
  let b = multipart::boundary(content_type).map_err(multipart::err_text)?;
  let parts = multipart::parse(body, b).map_err(multipart::err_text)?;
  let title = multipart::field(parts, "title").unwrap_or("untitled");
  let mut saved: List<Str> = [];
  for f in multipart::files(parts) {
    if f.filename == Some("") && f.data.len() == 0 { continue; }  // a file input left empty
    let name = stored_name(f);                                     // sha256 + a checked extension
    if uploads.write(name, f.data).is_err() { return Err("could not save " + name); }
    saved.push(name);
  }
  Ok(title + ": " + saved.join(", "))
}

fn main(req: Incoming, res: Outgoing, uploads: Dir) -> Result<(), WebErr> {
  // GET: the form; POST: upload(req.header("content-type").unwrap_or(""), req.body(), uploads)
}
```

```
$ cd examples && mkdir -p uploads && kio run upload.kio --listen 127.0.0.1:8080 --dir uploads=uploads
main   : req body header_names header_values method, res send, uploads write
upload : uploads write
...
listening on http://127.0.0.1:8080
$ printf '\x89PNG\r\n\x1a\n' > pixel.png && curl -F title=holiday -F photo=@pixel.png http://127.0.0.1:8080/
holiday: 4c4b6a3be1314ab8.png
$ curl -H 'content-type: application/json' -d '{}' http://127.0.0.1:8080/
content type is `application/json`, not multipart/form-data
```

A client posting a file through libs/httpjson's `post_bytes` (or `Http.send`) builds the body and names the same boundary in its `content-type`:

```
let body = multipart::build([multipart::Part { name: "file", filename: Some("report.csv"), content_type: Some("text/csv"),
                                               headers: [], data: csv }], "=_kio-7c1f")?;
// content-type: multipart/form-data; boundary="=_kio-7c1f"
```

## API

| Item | Meaning |
|---|---|
| `boundary(content_type: Str) -> Result<Str, Error>` | the `boundary` parameter of a `multipart/form-data` content type (type and parameter names in any case), quoted or not; 1 to 70 RFC 2046 bchars (letters, digits, space and `'()+_,-./:=?`), not ending in a space |
| `parse(body: Bytes, boundary: Str) -> Result<List<Part>, Error>` | the parts, in order. The preamble before the first delimiter and the epilogue after `--boundary--` are dropped; spaces and tabs after a delimiter are allowed |
| `struct Part { name, filename: Option<Str>, content_type: Option<Str>, headers: List<Header>, data: Bytes }` | `name` and `filename` from the first `Content-Disposition` (`filename*`, RFC 5987 `UTF-8''..`, preferred when present), `content_type` the first `Content-Type`, `headers` every header in order, `data` exactly the bytes between the blank line and the next delimiter's CRLF |
| `struct Header { name, value }` | the name lowercased, the value without the spaces and tabs around it |
| `field(parts, name) -> Option<Str>` | the first part named `name` without a filename, its data as UTF-8; `None` when there is none or its data is not UTF-8 |
| `display_name(p: Part) -> Option<Str>` | the filename as a person reads it, `None` without one: browsers' three escapes undone (WHATWG: `%22` is `"`, `%0D` CR, `%0A` LF, uppercase; nothing else, so `%41` stays `%41`), the text after the last `/` or `\`, control characters (tab, CR, LF, DEL) dropped. May be `""`, `.` or `..` |
| `files(parts) -> List<Part>` | the parts with a filename (a file input left empty is one, with filename `""` and no data) |
| `build(parts, boundary) -> Result<Bytes, Error>` | a body: per part `Content-Disposition: form-data; name=".."; filename=".."` (`"` and `\` escaped, UTF-8 as is: RFC 7578 forbids `filename*`), `Content-Type` when set, then `headers` but any `Content-Disposition` or `Content-Type` among them; the close delimiter and a CRLF at the end |
| `struct Error { at, msg }`, `err_text(e)` | `msg` and, at a byte, `(at byte N)`: in the body for `parse`, in the boundary for a bad boundary byte; `at` is -1 otherwise |
| `MAX_HEADERS` | 8192: the most bytes of headers a part may have |

`parse` refuses, at the byte:

| Body | Error (`err_text`) |
|---|---|
| no delimiter at all | ``no delimiter `--b` in the body (the wrong boundary?)`` |
| no `--b--` before the end | ``no close delimiter `--b--` (at byte 48)``, or `the body ends after a delimiter, ..` |
| a delimiter line going on (`--bc`, `--b-`) | ``a delimiter goes on with `c` (the boundary occurs in a part's data, or is the wrong one) (at byte 3)`` |
| headers over 8192 bytes, or without a blank line after them | `part headers are over 8192 bytes (at byte 5)`, `part headers do not end with an empty line` |
| a header line without `:`, a name that is not a token (a folded line), a control byte but tab, bytes that are not UTF-8 | ``part header `X` has 0x00 (at byte 49)`` |
| no `Content-Disposition`, another kind than `form-data`, no `name` | ``a part without a name (`form-data; name=".."`) (at byte 26)`` |
| a parameter without `=`, an unclosed `"`, text after a closing `"` | ``parameter `name` opens a `"` it does not close (at byte 42)`` |
| a `filename*` that is not `UTF-8'lang'` and percent-encoded UTF-8 | ``filename* is not `UTF-8''` and percent-encoded UTF-8 (at byte 26)`` |

`build` refuses a bad boundary, a part whose data holds `--boundary` anywhere (``part `a`: its data holds `--XyZ`; pick another boundary``), a control byte but tab in a name, filename, content type or header value, and a header name that is not a token. A random boundary of 16 or more characters (`rng.bytes(12).to_base64url()`) does not occur in real data.

Names and filenames are what the browser sent: a filename may be `../../etc/passwd`, so never use one as a path (the example stores under a hash). Browsers write a `"` in a name as `%22`, CR and LF as `%0D` and `%0A` (WHATWG); `parse` returns those as sent and unescapes only RFC 7578's backslashes, and `Part.filename` stays the raw text. `display_name(p)` is the name to show (a `Content-Disposition` header, a log line): it decodes those three escapes, so `r%22é.txt` shows as `r"é.txt`. The escape is ambiguous: a file really called `r%22.txt` is sent as `r%22.txt` too, so no decoder can tell the two apart; `display_name` accepts that for names shown to people, and a name that must round-trip should be stored under a hash (as the example does) with `display_name` kept beside it. A `filename*` is percent-decoded by `parse` already and is not decoded again. The result is not a path: it can be `..` or empty, so check it before use as one. `Content-Transfer-Encoding` is not decoded (RFC 7578 deprecates it; browsers never send it). Nested `multipart/mixed` parts are returned as data.

## Cost

Linear in the body: one `Bytes.split` finds every delimiter (a two-way search since P21), and a part's headers are searched only in their first 8 KB. A browser's two-field form parses in about 70,000 fuel; a 100 KB upload in about 0.61 M and `build` of one in about 0.35 M, so `--listen`'s 10 M fuel a request holds roughly 1.5 MB of upload.

## Tests

`kio test tests.kio`: 21 tests, 4 of them properties. RFC 7578 section 4.5's example (as printed it lacks the close delimiter, refused; closed, one part) and section 4.6's as printed (closed after its first part: the rest is epilogue); a body as Chrome sends it (a UTF-8 text field and a PNG holding NUL, CRLF and `--`) and as Firefox sends it (a field and two files ending in their own newline); preamble, transport padding, epilogue, empty and repeated parts; quoted-string escapes, `filename*` over `filename`, UTF-8 filenames, parameter and header names in any case, the first `Content-Disposition`/`Content-Type` winning; every refusal above with its byte; headers of exactly 8192 bytes read and of 8193 refused; `build`'s exact bytes and each refusal; `display_name`: each escape, a literal `%41`, `%250D`, lowercase hex left alone, POSIX and Windows paths, control bytes, `filename*` not decoded twice. Properties: `display_name` of any string has no separator or control byte and a plain name is itself; build then parse gives back any parts whose data avoids the boundary; `parse` of random bytes, alone, after a delimiter or as a part's data, never traps, nor does a browser's body with any one byte changed. Two 100 KB tests carry the fuel above. [mutants](mutants): 57 wrong behaviours (bchars and length, quoted-string unescaping, case of names, header trimming and control bytes, offsets, the header cap, first-wins, `filename*`, the close delimiter, `build`'s escaping and refusals, `display_name`'s escapes, separators and control bytes), each failing a test.
