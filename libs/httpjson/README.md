# httpjson

A JSON API client over the `Http` you pass in: GET, POST, PUT, PATCH and DELETE of `Json` with headers and bearer auth, every non-2xx an error carrying its body, `Link` and cursor pagination, timeouts, and a `retryable` predicate for libs/retry's loop.

```rust
mod httpjson;

fn rename(api: Http, id: Str, name: Str) -> Result<Str, Str> {
  let c = httpjson::client();
  let path = "/items/" + httpjson::segment(id);
  let r = httpjson::patch(api, c, path, Json::obj().with("name", Json::Str(name)))
    .map_err(httpjson::err_to_str)?;               // "status 404: {"error":"no such item"}"
  Ok(r.json.get_str("name").unwrap_or(""))
}
```

## Use

`kio.deps` beside your program (then `kio deps pin app.kio`):

```
httpjson  path/to/libs/httpjson/httpjson.kio
```

[examples/issues.kio](examples/issues.kio) counts a tracker's open issues by label over every page, each GET retried with libs/retry, and posts the counts back; its tests run against a fake (`cd examples && kio test issues.kio --grants test.grants`).

## API

| Item | Meaning |
|---|---|
| `Client { headers, bearer, timeout_ms }` | headers sent on every request (`"name: value"`); `bearer` `""` or a token sent as `authorization: Bearer <token>`; `timeout_ms` 0 is the host's 10 s |
| `client()` | `accept: application/json`, no bearer, timeout 0 |
| `with_header(c, h)`, `with_headers(c, hs: List<Str>)`, `with_bearer(c, token)`, `with_timeout(c, ms)` | a changed copy (`with_headers` adds each in order) |
| `get(api, c, path)`, `delete(api, c, path)` | `-> Result<Reply, Error>` |
| `post`, `put`, `patch` `(api, c, path, body: Json)` | the body as `body_bytes(body)` with `content-type: application/json` |
| `body_bytes(j) -> Bytes` | exactly the bytes `post`, `put` and `patch` send for `j` (`j.to_json()`): what to hash or sign |
| `post_bytes(api, c, path, content_type, body: Bytes)` | POST exactly `body` with `content-type: <content_type>` (none for `""`): a signed body, or one that is not JSON; the reply as `post`'s |
| `get_text(api, c, path) -> Result<Raw, Error>` | GET whose 2xx body is kept as sent, JSON or not (a health check's `OK`); a non-2xx is `Status` as for `get` |
| `Raw { status, headers, body: Bytes }`, `decode_raw(Result<HttpResponse, HttpErr>)` | `get_text`'s reply and what it does with `send`'s result |
| `Reply { status, headers, json }` | a 2xx; an empty or blank body is `Json::Null` |
| `decode(Result<HttpResponse, HttpErr>)` | what the verbs do with `send`'s result, for a call you make yourself (a HEAD, a `send_all`) |
| `Error::Http(HttpErr)` | no answer (`Timeout`, `Unreachable`) or the host refused (`Denied`, `Invalid`, `TooLarge`) |
| `Error::Status(Failure { status, headers, body })` | any status outside 200-299; `body` `""` when not UTF-8 |
| `Error::Decode(status, why)` | a 2xx whose body is not UTF-8 JSON |
| `Error::Loop(path)` | pagination named a page it already fetched |
| `err_to_str(e)` | `timed out`, `status 404: <body, at most 200 bytes>`, `status 200: body is not JSON: ..`, `pagination repeats /x` |
| `err_json(e)` | a `Status`'s body as `Json` (the API's error object), else `None` |
| `retryable(e)` | `Timeout`, `Unreachable`, statuses 408, 429, 500, 502, 503, 504: libs/retry's `retryable_http` set |
| `segment(s)` | one path segment, url-encoded; `.` and `..` as `%2E`, `%2E%2E` |
| `param(path, name, value)` | `path` plus `?` or `&` and the encoded `name=value` |
| `header(headers, name)` | the first value by name, any case, trimmed |
| `link(headers, rel)` | the target of the first `link` header entry (RFC 8288, every `link` header) whose `rel` holds `rel`, any case |
| `to_path(uri, origin)` | a link target as a path: `/x` kept; `origin` + `/x` or `?q` without the origin; anything else `None` |
| `cursor(j, at)` | the value at field path `at` (`["meta", "next"]`): a non-empty `Str`, or a `Num` as text; else `None` |
| `follow_links(api, c, path, origin, max_pages)` | GET `path` then each `rel="next"` (through `to_path`): `Pages { replies, next }` |
| `follow_cursor(api, c, path, name, at, max_pages)` | GET `path` then `param(path, name, cursor)` while `cursor(json, at)` has one |

**Rules.**

- Each verb passes its method as a literal (through one private `send`), so a program's report names it (`api send GET POST`) and `--http-methods` is checked at startup. A call you make with `decode` and a computed method is `api send *`.
- `Pages.next` is the path not fetched when `max_pages` ran out (`None`: the last page was read), so a job can resume from it. A page fetched twice is `Err(Loop(path))`. Any error stops paging and is returned; the pages before it are lost, so page yourself (below) to keep them.
- An `Http` grant is one host: `to_path` drops a link to another origin (paging stops there) rather than fetch its path from the granted host. `origin` is the grant's (`https://api.example.com`, no trailing `/`); `""` accepts only `/path` links.
- A path is the program's to build: `"/items/" + id` with `id = "../admin"` reaches `/admin`. `segment` keeps any input in one segment, but an empty one is still empty (`/items/`): check it.
- 3xx: a real grant follows a redirect within the host for GET; any other 3xx is `Status`.

**Secrets.** `with_bearer` puts the token in the program. Prefer the host's `--http-header api=Authorization:env:API_AUTH`: the program never holds the key; sending an `authorization` header as well (a bearer) is then `Http(Invalid)`.

**Retries.** A closure cannot hold a capability, so neither retry nor httpjson can make the call for you, and `follow_*` do not retry. Retry a call in retry's loop with `retryable` as the predicate; to retry each page, page with `link` and `to_path` yourself (examples/issues.kio):

```rust
fn get_retrying(api: Http, c: httpjson::Client, path: Str, clock: Clock, rng: Rng) -> Result<httpjson::Reply, httpjson::Error> {
  let p = retry::policy();
  let mut st = retry::start(clock);
  loop {
    let err = match httpjson::get(api, httpjson::with_timeout(c, retry::timeout_ms(p, st, 2000, clock)), path) {
      Ok(r) => return Ok(r),
      Err(e) => e,
    };
    match retry::failed(p, st, err, httpjson::retryable, clock, rng) {
      retry::Next::Retry(next) => st = next,
      retry::Next::Stop(_, _) => return Err(err),
    }
  }
}
```

Retry a POST only when the API makes it idempotent (an idempotency-key header): a timeout may have been applied.

**Signing a body.** Sign the bytes you send: `let b = httpjson::body_bytes(j);`, sign or hash `b`, then `post_bytes(api, c, path, "application/json", b)` sends those bytes and no re-serialization.

Not done: `Retry-After` (a `Failure` keeps its headers for it), streaming, non-JSON bodies other than `get_text`'s and `post_bytes`'s, form bodies, response size limits below the host's 10 MB.

## Authority

httpjson takes only the `Http` passed in, and each function's line names the method it sends. From `kio check httpjson.kio` (authority.txt):

```
delete        : api send DELETE
follow_cursor : api send GET
follow_links  : api send GET
get           : api send GET
get_text      : api send GET
patch         : api send PATCH
post          : api send POST
post_bytes    : api send POST
put           : api send PUT
```

Everything else uses no capability. A program calling `get` and `post` gets `api send GET POST` and needs `--http-methods api=POST`.

## Cost

From `kio test --verbose`: a `get` with a small JSON reply about 35,000 fuel, a `post` about 38,000; three linked pages through `follow_links` about 100,000; parsing a `link` header about 17,000. examples/issues.kio's two pages, a retry and a post: about 116,000.

## Tests

`kio test tests.kio --grants tests.grants`: 35 tests (4 properties) against the fake [api.http](api.http), with `--http-record api=sent` to assert each request's exact bytes: every verb's method, headers and body; bearer and extra headers (`with_headers` in order); `get_text` on text, HTML, JSON, empty, 3xx, 4xx, 5xx and no answer; `decode_raw` on bytes that are not UTF-8 and at the 2xx edges; `post_bytes` sending exactly its bytes and content type, and `post` sending `body_bytes`; empty bodies; 4xx and 5xx with their bodies, a 3xx, a 2xx that is not JSON, timeout, unreachable, the host's refusals (no entry, a negative timeout, a framing header, another host) and which are retryable; both pagination styles to the end, cut at `max_pages` with `next`, a loop, a link to another origin, an error mid-way; properties: `segment` is one segment and decodes back, `param` adds exactly one pair, `link` finds what was written, `to_path` never leaves the host. Not testable through the fake: a body that is not UTF-8 (the fake file is UTF-8; `decode_raw` and `decode` are tested on one directly). [mutants](mutants): 10 wrong behaviours in the LIB32 additions, each failing a test (the code before has none written yet).
