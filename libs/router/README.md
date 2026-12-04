# router

Request routing for `kio run --listen` handlers: method and path patterns (`/jobs/:id`, `/files/*path`), 404/405/400 answered for you, query parsing, JSON bodies and responses, and middleware as plain functions. Pure over its own `Request`/`Response`; two adapters touch the host.

```rust
mod router;

enum Act { List, Show }

fn handle(r: router::Request, jobs: Kv) -> Result<router::Response, router::Response> {
    let routes = [router::get("/jobs", Act::List), router::get("/jobs/:id", Act::Show)];
    let m = router::route(routes, r)?;               // Err: 404, 405 with `allow`, or 400
    match m.action {
        Act::List => list(r, jobs),
        Act::Show => show(jobs, router::param_int(m, "id")?),
    }
}

fn main(req: Incoming, res: Outgoing, jobs: Kv) -> Result<(), WebErr> {
    let r = router::request(req);
    router::send(res, handle(r, jobs).unwrap_or_else(|e| e))
}
```

Every error the library gives is a `Response`, so handlers returning `Result<Response, Response>` use `?` throughout and `main` sends either side. Errors are JSON (`{"error": msg}`); an HTML app adds `router::after(s, router::errors_with(router::html_error))` (or its own page function) first, and every one of them, its own `error`s included, becomes a page with the same status and headers.

## Use

`kio.deps` beside your app (path relative to it), then `kio deps pin app.kio`:

```
router  path/to/libs/router/router.kio
url     path/to/libs/url/url.kio
```

router.kio declares `mod url;` ([libs/url](../url): `query` is `url::query_parse_strict`); `kio deps pin` adds it.

[examples/app.kio](examples/app.kio) is a jobs API over a `Kv` with middleware; `KIO=kio examples/test.sh` runs it under `--listen` and checks 24 requests with curl (two `Cookie` headers joined, two `Set-Cookie` in one response); `kio test app.kio` asserts its route table has no `problems`. `kio test tests.kio` runs the library's 45 tests (2 properties).

## Authority

Only the two adapters call a capability; everything else is pure. `dispatch_as` and `around` take the capabilities the caller chooses (`caps: C`, `C: Cap`: one capability or a capability struct) and hand them to the guard or handler they are given, calling nothing on them themselves (`via`). From `kio check router.kio` (every `pub fn`; authority.txt):

```
around           : caps via next
dispatch_as      : caps via authorize
dispatch_checked : none
request          : req body header_names header_values method target
send             : res send
```

A handler's line is its own: `show : jobs get`, `list : jobs scan`; the guard's too (`authorize : tokens get`), and the app's line has both. Routes, middleware and dispatch add nothing to any line.

## API

| Function | Does |
|---|---|
| `request(req)`, `send(res, r)` | host `Incoming` to `Request`; `Response` to `Outgoing` |
| `parse(method, target, names, values, body)` | a `Request` from raw parts (tests; header names lowercased, target split at the first `?`) |
| `get`, `post`, `put`, `patch`, `delete`, `any` `(pattern, action)` | a `Route<A>`; `any` matches every method |
| `protected(route)` | the route marked for `dispatch_as`'s guard (`Route.protected`, `Matched.protected`) |
| `match_path(pattern, path)` | raw (encoded) params or `None` |
| `dispatch(routes, r) -> Outcome<A>` | `Found(Matched)`, `NotFound`, `NotAllowed(methods)` or `BadPath(param)` |
| `found(outcome)`, `route(routes, r)` | `Ok(Matched)` or the error `Response` (404; 405 + `allow`; 400) |
| `dispatch_as(routes, r, caps: C, authorize: fn(C, Request) -> Result<(), Response>)`, `C: Cap` | `route`, then `authorize(caps, r)` once when the match is `protected`, its `Err` the answer; an open route never calls it, so no handler branch can forget the check |
| `dispatch_checked(routes, r, authorize: fn(Request) -> Result<(), Response>)` | as `dispatch_as` with no capability: `authorize(r)` runs once for a `protected` match, its `Err` the answer; the guard is a closure over data the app computed first |
| `param(m, name)`, `param_int(m, name)` | a path parameter, decoded (`""` if absent); as `Int` or a 400 |
| `problems(routes)` | table mistakes as messages: no leading `/`, empty or repeated name, `*` not last, a shadowed route. Assert `[]` in a test |
| `query(r)` | `Map<Str, List<Str>>`, form-decoded, repeats kept in order; on bad encoding a 400 naming the parameter, why and the byte: ``query parameter `a`: the decoded bytes are not UTF-8 (at byte 2)`` |
| `first(q, name)`, `query_int(q, name, default, lo, hi)` | first value; an `Int` in `lo..=hi` or a 400 |
| `query_int_within(q, name, default, lo, hi)` | as `query_int` with `Option<Int>` bounds, `None` open (a cursor: `Some(0), None`) |
| `header(r, name)`, `res_header(res, name)` | first value of a request's or a response's header, any case |
| `cookies(r) -> Str` | every `Cookie` header's value, trimmed, blank ones skipped, joined with `; ` (`""` for none): what libs/cookie `parse`, csrf `check_pre` and session `load` take. A proxy forwarding HTTP/2 cookie crumbs unjoined sends several `Cookie` headers; `header(r, "cookie")` reads only the first, so a cookie in another is unseen |
| `bearer(r)` | the token of `authorization: Bearer <t>` (scheme any case, trimmed), `None` if absent, empty or another scheme |
| `unauthorized(realm)` | 401 `{"error": "a valid bearer token is required"}` with `www-authenticate: Bearer` (plus `realm=".."` unless `""`) |
| `unauthorized_because(scheme, realm, msg)` | 401 `{"error": msg}` with `www-authenticate: <scheme> realm="..", error_description=".."` (each omitted when `""`), RFC 9110 quoted-strings: `"` and `\` escaped, a control character other than tab a space. For a presented credential refused (`token refused: token expired`) |
| `redirect(status, location)` | 301, 302, 303, 307 or 308 with `location` and the text body `redirecting to <location>`; any other status is a 500 naming it, which the caller's test sees. A `location` with CR or LF is refused by the host at `send` |
| `json_body(r)`, `str_field(j, k)`, `int_field(j, k)` | body as `Json`, fields, or a 400 saying why |
| `form(r) -> Result<List<url::Param>, Response>` | an `application/x-www-form-urlencoded` body's fields in order, repeats kept (`url::form_parse`): a 415 for any other content-type (parameters such as `charset` allowed, any case), a 400 `form parameter `a`: <why> (at byte N)` or `form body is not UTF-8 (at byte N)`. Parse once and pass the list on (`csrf::submitted(r, fields)`) |
| `json`, `text`, `respond`, `error(status, msg)`, `no_content()` | responses; `error` is `{"error": msg}` |
| `with_header(res, name, value)`, `add_header(res, name, value)` | `with_header` sets a header, replacing every one of that name (any case); `add_header` appends one after any of that name, for a header sent once per value: two cookies are two `set-cookie` headers, `add_header(add_header(res, "set-cookie", a), "set-cookie", b)`, which the host sends as given. Names are lowercased |
| `html_error(status, title) -> Response` | `<!doctype html>`, `<title>` and `<h1>` each `<status> <title>`, `title` escaped (`&<>"'`), `text/html; charset=utf-8` |
| `error_message(res) -> Option<Str>` | the message of a response `error` made: status 400 or more, `content-type: application/json`, a body exactly `{"error": <string>}`; `None` otherwise; the type must be exactly `application/json`, so an error re-typed with a `charset` parameter stays JSON under `errors_with` |
| `errors_with(page: fn(Int, Str) -> Response)` | `after` middleware: each response `error_message` reads becomes `page(status, msg)` with the error's other headers (`allow`, `www-authenticate`; a repeated one, such as two `set-cookie`, kept repeated) set on it; anything else passes. `errors_with(html_error)`, or a closure rendering the app's own page. Add it before other `after` middleware (they run in order). A mixed HTML and JSON app turns JSON API errors into pages too: keep one stack per kind |
| `stack()`, `before(s, f)`, `after(s, f)`, `run_before(s, r)`, `run_after(s, r, res)` | middleware |
| `around(s, r, caps: C, next: fn(C, Request) -> Response)`, `C: Cap` | `before` on `r`, then `next(caps, r2)` (skipped by an early answer), then `after`: the handler with its capability in the middle of the stack |
| `max_body(n)`, `require_json`, `trim_slash`, `preflight(origin, methods)` | `before` middleware: 413, 415, `/a/` as `/a`, CORS preflight 204 |
| `nosniff`, `cors(origin)` | `after` middleware |

**Matching.** First route in list order wins. Segments compare exactly (case-sensitive; `/jobs/` is not `/jobs`, unless `trim_slash` runs). `:name` matches one non-empty segment; a last `*name` matches the rest, possibly empty, slashes included. HEAD matches GET routes. Params are `url_decode`d (`+` stays `+`); a `%2F` in `:id` decodes to `/`, and a `*path` may hold `..`: check before using it as a file name.

**Middleware.** `before`: `fn(Request) -> Result<Request, Response>`, in order, `Err` answers early. `after`: `fn(Request, Response) -> Response`, in order, on every response (an early one included). A function value holds no capability (rule 1); one that needs some takes them as a parameter and the router hands them in: `dispatch_as` runs the guard for every `protected` route, `around` runs the handler between the two halves. An auth check against a `Kv`:

```rust
fn authorize(tokens: Kv, r: router::Request) -> Result<(), router::Response> {
    let Some(t) = router::bearer(r) else { return Err(router::unauthorized("")); };
    match tokens.get("token:" + t.sha256().to_hex()) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(router::unauthorized("")),
        Err(_) => Err(router::error(503, "token store unavailable")),
    }
}
```

Then the table marks what it guards and the stack wraps the handler:

```rust
let routes = [router::get("/jobs", Act::List), router::protected(router::post("/jobs", Act::Create))];
fn handle(tokens: Kv, r: router::Request) -> router::Response {
    match router::dispatch_as(routes, r, tokens, authorize) { Ok(m) => .., Err(e) => e }
}
let mw = router::after(router::before(router::stack(), router::max_body(65536)), router::nosniff);
router::send(res, router::around(mw, r, tokens, handle))
```

`handle`'s line is its own (`tokens get`, through `authorize`); the router's say `caps via authorize` and `caps via next`.

**Which guard.**

- `dispatch_as` with the capabilities the guard needs: one (`tokens` above) or a capability struct written as the argument. A guard that checks a form token needs an `Hmac` and a `Clock`:

  ```rust
  pub struct Csrf { key: Hmac, clock: Clock }
  fn post_guard(c: Csrf, r: router::Request) -> Result<(), router::Response> { .. csrf::check(c.key, .., c.clock.now_ms(), ..) .. }
  router::dispatch_as(table, r, Csrf { key: env.csrf, clock: env.clock }, post_guard)
  ```

  The router's line stays `caps via authorize`; the app's has the guard's calls on each field (`matched : c.key verify, c.clock now_ms`), and only protected routes do that work.
- `dispatch_checked` when every route needs what the guard checks anyway (a verified caller that picks the rate-limit bucket and the log's client, a session that renders every page): the app computes it before routing and the guard is a closure over the result, plain data:

  ```rust
  let who = verify(key, clock, r);                       // Option<Caller>: the Hmac and Clock are used here
  let m = router::dispatch_checked(routes, r, |q: router::Request| match who {
      Some(_) => Ok(()),
      None => Err(router::unauthorized("jobs")),
  })?;
  ```

  The guard has no capability (`dispatch_checked : none`); the work shows on `verify`'s line. The refusal still comes from the router, after the 404 and 405 and before any handler.
- An app may also guard in its own code: `let m = router::route(table, r)?; if m.protected { guard(key, clock, r)?; }`. Nothing in the router then makes the check, so every dispatch must write it.

**Cost.** One non-matching route costs about 3,600 fuel; a 30-route table missed entirely about 120,000 (1.2% of a request's 10,000,000).

## Compared with kio-web

kio-web's [web.kio](https://github.com/danglangs/kio-web/blob/main/web.kio) routes by hand-written `route`/`dispatch`/`query`/`decode`, with JSON errors in `api.kio`. Code lines (no blanks or comments):

| Part | kio-web | router | Difference |
|---|---|---|---|
| Request adapter | 11 | 19 | `send` included; target split at the first `?` (kio-web drops text after a second `?`) |
| Matching + table | 60 | 100 | 405 with `allow` (kio-web: 404), decoded params (kio-web: raw), empty `:id` refused, `problems()` (30 lines), no `protected` |
| Query | 47 | 30 | built-in `form_decode` replaces a hand decoder; repeats kept (kio-web: last wins) |
| JSON in/out | 60 (api.kio, with paging) | 30 | no paging helper; `query_int` covers bounds |
| Middleware | 0 | 56 | new |
| **Total** | **178** | **235** | |

The library is longer; apps get shorter. kio-web's sqlnotes routes five paths in 18 lines (table and dispatch), plus a 4-line `match` per handler to turn `api::int_param` or `api::str_fields` into an early return (5 of them, 20 lines). The example here routes six in 16 lines, and each of those early returns is a `?`. The primer's hand-routed `--listen` program (`docs/primer.md`, HTTP handler: its own `query`, `error` and a `match` on method and split path) is 35 lines; the same behaviour with router is 23, and adds a 405, decoded query values and a 400 for a non-UTF-8 body.
