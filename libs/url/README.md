# url

RFC 3986 URLs: `parse` an absolute URL into its parts, `to_str` it back, `resolve` a reference against a base (section 5, dot segments removed), `normalize` it (section 6.2.2), `parse_http` for http(s) URLs with a host and no user info, percent-encoding of a component, `application/x-www-form-urlencoded` encoding, and query parameters in order with repeats kept. Errors name the byte and what was expected. One file, `url.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)).

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
url  ../libs/url/url.kio
```

```
mod url;

fn next_page(page: Str, href: Str) -> Result<Str, url::Error> {
  let t = url::resolve(url::parse(page)?, href)?;                 // "?page=2" against the page
  let q = url::query_parse(t.query.unwrap_or(""));
  Ok(url::query_get(q, "page").unwrap_or("1"))
}
```

[examples/links.kio](examples/links.kio) makes a page's links absolute, drops fragments and `utm_*` parameters, and marks links to another origin:

```
$ cd examples && kio run links.kio --dir input=data:ro
main : input read
...
here https://docs.example.com/guide/api/client.html
here https://docs.example.com/guide/start/faq.html?q=a+b
..
skip bad link.html: a space is not allowed in the path: expected a letter, a digit, one of `-._~!$&'()*+,;=:@/` or `%XX` (at byte 3)
```

httpjson (`to_path`, `segment`, `param`) and router (`query`) use url: a program using either pins url too (`kio deps pin` adds the line).

## API

| Item | Meaning |
|---|---|
| `Url { scheme, user: Str, host: Option<Str>, port: Option<Int>, path, query: Option<Str>, fragment: Option<Str> }` | `host` is `None` without a `//` authority (`mailto:a@b`); `user` is `""` without `user@`; the rest as written (still percent-encoded) |
| `Error { at, msg }`, `err_text(e)` | `at` is the byte offset in the input; `"<msg> (at byte N)"` |
| `parse(Str) -> Result<Url, Error>` | an absolute URL (below) |
| `parse_http(Str) -> Result<Url, Error>` | `parse`, then refused at the byte unless `http` or `https` with a non-empty host and no user info: ``the scheme `ftp` is not http or https``, ``expected `//` and a host after `http:` ``, ``expected a host after `//` ``, ``user info (`bank.example@`) is refused: it hides which host the URL reaches`` |
| `normalize(Url) -> Url` | RFC 3986 section 6.2.2 (and 6.2.3 for http, https, ws, wss): below. Idempotent, also through `to_str` and `parse` |
| `to_str(Url) -> Str` | `parse`'s inverse: `parse(to_str(u)) == Ok(u)` for every parsed `u` |
| `target(Url) -> Str` | the request target: the path (`/` when empty) and `?query`, no fragment |
| `resolve(base: Url, ref: Str) -> Result<Url, Error>` | RFC 3986 section 5.2.2 (strict); `ref` may be relative or absolute; errors at bytes of `ref` |
| `encode_component(Str) -> Str` | every byte but `A-Z a-z 0-9 - . _ ~` as `%XX` (the built-in `url_encode`) |
| `decode_component(Str) -> Result<Str, Error>` | `%XX` in either case; `+` stays `+` |
| `form_encode(Str) -> Str` | every byte but `A-Z a-z 0-9 * - . _` as `%XX`, a space as `+` (the WHATWG urlencoded serializer) |
| `form_decode(Str) -> Result<Str, Error>` | `+` is a space, then as `decode_component` (`%2B` is `+`) |
| `Param { name, value }` | one query parameter, decoded |
| `query_parse(Str) -> List<Param>` | split on `&`, empty parts skipped, each at its first `=` (none: value `""`), both sides form-decoded leniently: a bad `%` stays, bytes that are not UTF-8 become U+FFFD (as URLSearchParams); never fails |
| `query_parse_strict(Str) -> Result<List<Param>, Error>` | the same, refusing what `form_decode` refuses: `parameter `a`: <why> (at byte N)` |
| `form_parse(body: Bytes) -> Result<List<Param>, Error>` | an `application/x-www-form-urlencoded` body (a form post) as `query_parse_strict` reads a query; raw bytes that are not UTF-8 are `body is not UTF-8 (at byte N)` (libs/router's `form` checks the content-type first) |
| `query_get(List<Param>, name) -> Option<Str>` | the first value |
| `query_build(List<Param>) -> Str` | `name=value` joined by `&`, each `form_encode`d; `query_parse` reads it back to the same list |

## Rules

**`parse`** reads RFC 3986's generic syntax and refuses at the byte: no scheme (a relative reference: use `resolve`), a character a part does not allow (the message lists what it does: a space, `<`, `"`, a second `#`, a second `@`), a `%` without two hex digits, a non-ASCII character (percent-encode it), a port past 65535 or not digits, and a bracketed host that is not an IPv6 address (hex groups, at most one `::`, an IPv4 tail). Text with no `:` is refused as missing its scheme first, whatever else is wrong with it (`not a url`). The scheme and host are lowercased; an empty port (`a:`) and empty user info (`@a`) read as none, the only text `to_str` does not give back. Nothing else is normalized by `parse`: `%7e` stays (not `~`), `:443` on `https` stays (an origin compare sees a different port), dot segments in a parsed path stay (`resolve` removes them from what it builds).

**`normalize`** is for comparing or storing a URL (a cache key, an allow list, a link): scheme and host lowercased, every `%xx` uppercased and those encoding an unreserved byte (`A-Z a-z 0-9 - . _ ~`) decoded, in every part; dot segments removed from the path (after decoding, so `%2E%2E` is `..`); for http, https, ws and wss the default port (80, 443) dropped and an empty path with a host written `/`. Nothing else changes: `+` and `%2F` stay, a query's parameter order stays, an IPv6 address is not compressed, no IDNA mapping, no trailing-slash or `www.` guesses. An http(s) caller writes `url::normalize(url::parse_http(s)?)`.

**`resolve`** is section 5.2.2's strict algorithm with section 5.2.4's dot-segment removal: `http:g` against an `http` base is `http:g`, and `../` above the root stops there (`../../../g` against `http://a/b/c/d;p` is `http://a/g`). Every normal and abnormal example of section 5.4 passes. Without an authority a result path starting `//` is written `/.//` by `to_str` (section 5.3's ambiguity), so it parses back with that `/.`.

**Encodings.** `encode_component` is for a path segment, a query name or value, or a fragment: it keeps only unreserved bytes, so it is safe in any of them. Query strings are form-encoded both ways (`+` is a space, as HTML forms, URLSearchParams and most servers read them); `decode_component` leaves `+` alone, for a path. `query_build` writes a space as `+` and `~` as `%7E`, as URLSearchParams does, so re-building a parsed query may change its bytes, not its parameters.

**Refused**, each by design:

| What | Why |
|---|---|
| a relative reference in `parse` | it means nothing without a base: `resolve(base, ref)` |
| IDNA (`bücher.example`) | Unicode mapping tables and punycode are large and change; write the `xn--` form (`xn--bcher-kva.example`) |
| IPv6 zone ids (`[fe80::1%25eth0]`) and IPvFuture (`[v1.x]`) | a zone names an interface on one machine, meaningless to another; IPvFuture has no registered use |
| scheme-specific parsing of non-hierarchical schemes | `mailto:`, `urn:`, `data:` parse by the generic syntax into `path` (and `query`), untouched; nothing splits an address list or a media type |
| WHATWG's lenient parsing (backslashes, tabs and spaces stripped, `http:example.com` as `http://example.com`) | a URL that RFC 3986 refuses is refused, at the byte, rather than guessed at |

## Tests

```
$ kio test tests.kio
21 passed, 0 failed
```

Every RFC 3986 section 5.4 normal and abnormal example; resolution against an empty path, a base without an authority, absolute and network-path references; parts, case and `to_str` of URLs with user, port, IPv6 (8 valid and 16 invalid forms), `mailto:`, `urn:`, `file:///`; every error with its byte; components, forms and query parameters lenient and strict; `normalize` on each part, each default port and a hand-built `Url`; each `parse_http` refusal with its message. Properties: `decode_component(encode_component(s)) == Ok(s)`, the same for forms, `query_parse(query_build(ps)) == ps`, `parse(to_str(u)) == Ok(u)` for whatever parses, a resolved path holds no dot segment and parses back, `normalize` of URLs built from escapes in either case, dot segments and ports is idempotent (also through `to_str`) with none of them left, whatever `parse_http` accepts is http(s) with a host and no user info. `form_parse` of bodies (repeats, empty parts, a bad `%` and raw bytes that are not UTF-8 at their byte). [mutants](mutants): 50 wrong behaviours, each failing a test.

## Cost

From `kio test --verbose`: `parse` of a 64-byte URL with port, query and fragment about 21,000 fuel (about 330 a byte: each byte's class is a call); `parse` of `http://a/b/c/d;p?q` about 12,000; `resolve` of `../../g?y#s` against it about 27,000; `query_parse` of four parameters about 16,000; `form_parse` of a 103-byte form of three fields about 26,000 (through `router::form`, with its header read). `parse_http` costs `parse` and about 500 more. `normalize` of a URL with nothing to change (no `%`, no `.` in the path) about 3,000; of `https://Example.COM:443/a/./b/../%7euser/c?x=%3d1&y=2#Frag` about 30,000 (a byte loop over each part holding a `%`, and the dot-segment pass). A `--listen` request's 10 M fuel parses some 30,000 bytes of URLs.
