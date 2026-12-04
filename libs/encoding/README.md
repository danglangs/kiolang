# encoding

Hex, base64url (RFC 4648 section 5, padded or not), RFC 3986 percent-encoding for a path segment and for a query part, UTF-8 validation with the first bad offset, and constant-time compares of encoded secrets. One file, `encoding.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)).

The built-ins already encode and decode (`Bytes.to_hex`, `to_base64url`, `Str.from_hex`, `from_base64url`, `url_encode`, `url_decode`, `Bytes.try_to_str`, `ct_eq`); this library adds what they leave out: where and why a decode failed, padded base64url, the two RFC 3986 contexts, query strings, and Rust's `Utf8Error` shape. Decoders call the built-in first and scan only when it says `None`.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
encoding  ../libs/encoding/encoding.kio
```

```
mod encoding;

fn link(name: Str, sum: Bytes) -> Str {
  "/files/" + encoding::encode_segment(name) + "?" +
    encoding::query_string([encoding::Pair { key: "etag", value: encoding::base64url(sum.slice(0, 9)) }])
}
```

[examples/manifest.kio](examples/manifest.kio) lists a directory: each file's URL path, sha256, a short ETag, and whether it is UTF-8:

```
$ cd examples && kio run manifest.kio --dir input=data:ro
main : input list read
...
/files/latin1.txt  sha256:9e4efed0..  etag:nk7-0P8dvPNy  not utf-8 at byte 3
/files/read%20me.txt  sha256:5891b5b5..  etag:WJG1tSLV3wht  utf-8
```

## API

| Item | Meaning |
|---|---|
| `DecodeErr { at, msg }`, `err_text(e)` | `at` is the byte offset in the input; `"<msg> (at byte N)"` |
| `hex(Bytes) -> Str` | lowercase |
| `from_hex(Str) -> Result<Bytes, DecodeErr>` | either case; a non-hex character at its byte, else an odd length at the last digit |
| `base64url(Bytes)`, `base64url_padded(Bytes)` | `-_` alphabet, without and with `=`. `base64url(b)` `ensures` its length is `(b.len() * 4 + 2) / 3` and every character is `A-Z a-z 0-9 - _` (`tested`: a caller's proof reads these facts of the built-in through it) |
| `from_base64url(Str) -> Result<Bytes, DecodeErr>` | padded or not, strict (below) |
| `encode_segment(Str) -> Str` | one path segment: keeps `A-Z a-z 0-9 - . _ ~ ! $ & ' ( ) * + , ; = : @` |
| `encode_query(Str) -> Str` | one query key or value: keeps `A-Z a-z 0-9 - . _ ~ ! $ ' ( ) * , ; : @ / ?` |
| `decode(Str) -> Result<Str, DecodeErr>` | `%XX` in either case; `+` stays `+` |
| `Pair { key, value }`, `query_string(List<Pair>) -> Str` | `k=v&k=v`, each part `encode_query` |
| `parse_query(Str) -> Result<List<Pair>, DecodeErr>` | split on `&`, empty parts skipped, `+` is a space, no `=` is value `""` |
| `Utf8Err { valid_up_to, len }`, `check_utf8(Bytes) -> Result<Str, Utf8Err>` | as Rust's `Utf8Error`: bytes before `valid_up_to` are valid; `len` 1-3 is the bad sequence, 0 when the input ends inside a character |
| `ct_eq(Bytes, Bytes)` | `Bytes.ct_eq` |
| `ct_eq_hex(given: Str, expected: Bytes)`, `ct_eq_base64url(given, expected)` | whether the text encodes `expected`, compared with `ct_eq`; malformed text or another length is `false` |

## Rules

- Every other byte is `%XX`, uppercase, so a segment never holds `/` `?` `#` or a space, and a query part never holds `&` `=` `+` `#` or a space. A space is `%20` in both: `+` means a space only in a query, so it is encoded there and read as a space by `parse_query` (as HTML forms and URLSearchParams read it), while `decode` keeps it.
- `from_base64url` refuses, at the byte: a character outside `A-Z a-z 0-9 - _` (`+` and `/` with the hint that the text is standard base64), text after `=`, a lone last character (one character encodes no byte), padding where the last group is complete or that does not fill it (`Zg==` and `Zg` are fine, `Zg=` is not), and non-zero bits after the last byte (section 3.5: `Zh` is refused, `Zg` is `f`). Standard base64 (`+/`) is the built-in `from_base64`.
- `decode` and `parse_query` report a `%` without two hex digits at the `%`, and bytes that are not UTF-8 at the input byte the first bad byte came from (`%41%42%C3%28` at byte 6).
- `check_utf8` refuses what Rust's `str::from_utf8` refuses: stray continuation bytes, overlong forms (`C0 80`, `E0 80 80`), surrogates (`ED A0 80`), code points past U+10FFFF (`F4 90 80 80`, `F5`..`FF`).
- The compare in `ct_eq_hex`/`ct_eq_base64url` takes the same time wherever the bytes differ; decoding and the length check take time by length, which is not secret for a MAC or a token hash.
- A short random URL-safe id (a slug, a nonce) is the built-ins, `rng.bytes(n).to_base64url()`: `ceil(4n/3)` characters of `A-Z a-z 0-9 - _`, no padding, `8n` bits. With `k` ids issued, a new one collides with probability about `k / 2^(8n)` (6 bytes, 8 characters: one in 28 billion after 10,000); a guesser needs about `2^(8n) / k` tries per hit. encoding has no `random_id`: it would be the same one line, and an `Rng` parameter would give encoding an authority it does not need.

## Tests

```
$ kio test tests.kio
19 passed, 0 failed
```

RFC 4648 section 10 vectors (base16, and base64 as base64url padded and not), the two characters base64url changes, RFC 3986's segment and query sets, every error with its offset, Unicode table 3-7's boundaries and each invalid form; properties: hex, base64url (padded and not) and both percent encoders round-trip, a query string parses back to its pairs, `from_base64url` agrees with the built-in on any unpadded text and on cut valid encodings, `check_utf8` agrees with `try_to_str` and its prefix and bad sequence are what it says, `ct_eq_hex` is equality, `base64url`'s contract holds. [mutants](mutants): standard base64 and a stray character, each failing its clauses (LIB69; the code before it has none written yet).

## Cost

Percent-encoding is a byte loop: about 200 fuel a byte (a 15-byte file name ~3,700; the built-in `url_encode` ~1,650). Decoding valid input costs what the built-in does plus a call; an error's scan about 200 fuel a byte. `check_utf8` on invalid bytes scans at about 64 fuel a byte. Under `kio test`, `kio review` and `kio run --contracts`, `base64url`'s alphabet clause adds about 400 fuel a character of output (30 KB in: 15.8 M); a plain `kio run` pays nothing.
