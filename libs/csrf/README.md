# csrf

Cross-site request forgery defences for `--listen` handlers: a token bound to the session that loaded a form, checked when the form posts back, and an `Origin`/`Referer` check against the origins you allow. Tokens are HMACs through an `Hmac` grant, so the key stays in the host. One file, `csrf.kio`; uses [router](../router) (its `Request`) and [url](../url) (origins, form bodies), pinned in [kio.deps](kio.deps).

## Authority

Only what you pass ([authority.txt](authority.txt)):

| Function | Uses |
|---|---|
| `token` | `key sign` |
| `check` | `key verify` |
| `same_origin`, `same_origin_host`, `submitted`, `safe`, `hidden_input`, `form_field`, `err_to_str` | none |

Issuing needs `sign`. A program that only checks tokens (another program serves the forms under the same key) runs with `--hmac key=env:CSRF_KEY:verify`; the host refuses a `:verify` grant to a program whose report shows `sign`, at startup, so such a program cannot mint tokens. One program that serves the form and takes the post, as most do, uses one key with both.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
csrf      ../libs/csrf/csrf.kio
router    ../libs/router/router.kio
url       ../libs/url/url.kio
```

With [libs/session](../session) ([examples/app.kio](examples/app.kio), with tests): the form carries a token for the session's id; the post must come from an allowed origin, with a live session and that session's token.

```
mod csrf;
mod router;
mod session;

fn form(sessions: Kv, clock: Clock, rng: Rng, key: Hmac, r: router::Request) -> Result<router::Response, session::SessionErr> {
  // load the session, or create one (and send its cookie)
  ...
  match csrf::token(key, s.id, clock.now_ms()) {
    Ok(t) => html("<form method=\"post\">" + csrf::hidden_input(t) + "..</form>"),
    Err(e) => refused(e),
  }
}

fn transfer(sessions: Kv, clock: Clock, key: Hmac, origin: Str, r: router::Request) -> Result<router::Response, session::SessionErr> {
  if let Err(e) = csrf::same_origin(r, [origin]) { return Ok(refused(e)); }
  let session::Loaded::Live(s) = session::load(sessions, session::store(), clock, router::header(r, "cookie").unwrap_or(""))? else {
    return Ok(router::text(403, "no session: load the form again\n"));
  };
  let fields = match router::form(r) { Ok(f) => f, Err(res) => return Ok(res) };  // parsed once
  if let Err(e) = csrf::check(key, s.id, csrf::submitted(r, fields).unwrap_or(""), clock.now_ms(), 3600000) { return Ok(refused(e)); }
  ...
}
```

```
$ cd examples && CSRF_KEY=a-long-random-secret kio run app.kio --listen 127.0.0.1:8080 --kv sessions=/tmp/sessions.kv \
    --clock clock --rng rng --hmac key=env:CSRF_KEY --value origin=http://127.0.0.1:8080
main             : req body header_names header_values method target, res send, sessions delete get swap, clock now_ms, rng bytes, key sign verify, origin get
csrf::check      : key verify
csrf::token      : key sign
...
$ curl -c jar http://127.0.0.1:8080/transfer
<form method="post" action="/transfer"><input type="hidden" name="csrf_token" value="1796238298770.pxHi2-DPODEQdUWzuJszs305Jzill5QyQYKtDep4NlI">..
$ curl -b jar -H 'Origin: http://127.0.0.1:8080' -d 'amount=5&csrf_token=1796238298770.pxHi..' http://127.0.0.1:8080/transfer
sent 5
$ curl -b jar -H 'Origin: https://evil.example' -d 'amount=5&csrf_token=..' http://127.0.0.1:8080/transfer
csrf: the request comes from `https://evil.example`, not an allowed origin
```

A JavaScript client sends the token in an `x-csrf-token` header instead of the form (render it into the page, read it from there).

## API

| Item | Meaning |
|---|---|
| `token(key: Hmac, session_id, now_ms) -> Result<Str, CsrfErr>` | `<issued>.<mac>`: `now_ms` in decimal and the unpadded base64url HMAC-SHA256 of `csrf\n<issued>\n<session_id>`. An empty session id or a negative `now_ms` is `Invalid` |
| `check(key: Hmac, session_id, token, now_ms, max_age_ms) -> Result<(), CsrfErr>` | `Ok` when `token` came from `token(key, session_id, t)` and `t <= now_ms < t + max_age_ms`. The MAC is compared in the host in constant time, before the time is read. Errors below |
| `same_origin(r: router::Request, allowed: List<Str>) -> Result<(), CsrfErr>` | `Ok` for a safe method. Otherwise the `Origin` header (or, without one, the `Referer`'s origin) must be one of `allowed`, compared as origins: scheme and host in any case, the default port the same as none (`HTTPS://App.Example:443` is `https://app.example`) |
| `same_origin_host(r: router::Request, scheme: Str) -> Result<(), CsrfErr>` | `same_origin` with one allowed origin, `<scheme>://<the request's Host header>`, for a server that cannot name its origin before it listens (`--listen 127.0.0.1:0`). `scheme` is how browsers reach the site: `http`, or `https` behind a TLS proxy; anything else is `Invalid`. A `Host` that is missing or not `name[:port]` is `Invalid`. Safe only where the `Host` is the site's own name (Rules) |
| `safe(method) -> Bool` | `GET`, `HEAD`, `OPTIONS`, exactly (methods are case-sensitive: `get` is checked) |
| `submitted(r: router::Request, form: List<url::Param>) -> Option<Str>` | the token the request sent: the `x-csrf-token` header (trimmed), else the first `csrf_token` field of `form`, the body as the handler parsed it (`router::form(r)`; `[]` for a body that is not a form), so the token and the fields come from one parse. For a multipart form, pass `[]` and `check` the token part read with [libs/multipart](../multipart), or wrap it in a `url::Param` |
| `hidden_input(token) -> Str` | `<input type="hidden" name="csrf_token" value="..">`, the value HTML-escaped |
| `form_field() -> Str`, `FIELD`, `HEADER` | `csrf_token`, `x-csrf-token` |
| `CsrfErr`, `err_to_str(e)` | below |

| `CsrfErr` | When | `err_to_str` |
|---|---|---|
| `Missing` | `check` got an empty token | `csrf: no token was sent` |
| `Malformed` | not `<1 to 15 digits>.<base64url>` | `csrf: the token is not one this library issues` |
| `Mismatch` | the MAC does not cover this session id and issue time under this key: another session's token, another key's, any changed byte | `csrf: the token was not issued for this session` |
| `Expired` | `now_ms` is `max_age_ms` or more after the issue time, or before it | `csrf: the token is expired; reload the form` |
| `VerifyOnly` | `token` on a key that may only verify (the host refuses such a program at startup, so this is a backstop) | `csrf: this Hmac grant may only verify (:verify); ..` |
| `NoOrigin` | an unsafe request with neither `Origin` nor `Referer` | `csrf: the request has neither Origin nor Referer` |
| `CrossOrigin(o)` | another origin, `Origin: null`, or a value that is not an http(s) origin (`o` as sent, or the `Referer`'s origin) | ``csrf: the request comes from `o`, not an allowed origin`` |
| `Invalid(why)` | the caller's mistake: an empty session id, a negative `now_ms`, an `allowed` entry that is not `https://host[:port]`, a `scheme` other than `http`/`https` (each checked on every call, safe methods too); also an unsafe request whose `Host` is not a host, for `same_origin_host` | `csrf: why` |

## Rules

- **When `SameSite=Lax` already suffices.** Browsers do not send a `SameSite=Lax` or `Strict` cookie (libs/session's and `cookie::attrs()`'s default) on a cross-site `POST`, `PUT`, `PATCH` or `DELETE`, so a forged form post arrives without the session and fails on its own. That is enough when every state change is one of those methods, the session cookie is Lax or Strict, and no sibling subdomain is untrusted (it is same-site, so its posts carry the cookie). Add these checks when one of those does not hold: a cookie with `SameSite=None` (a third-party embed), a login or other form that changes state without a session cookie, untrusted subdomains, or older browsers. `same_origin` alone is cheap and stops cross-origin posts from current browsers; the token adds a check that holds when `Origin` and `Referer` are both stripped (a privacy proxy), where `same_origin` refuses instead.
- **Never change state on a safe method.** `same_origin` passes `GET`, `HEAD` and `OPTIONS` unchecked, and a cross-site link or image can make a browser send a `GET` with a Lax cookie.
- **A token is bound to one session.** A token from another session, an attacker's own, is `Mismatch`. Rotating the session id at login (libs/session `rotate`) makes earlier tokens fail too, so the login page serves its form again; that also stops login CSRF.
- **A token expires.** Pick `max_age_ms` to fit a form left open (an hour in the example); an expired one says to reload. A token is not single-use: within its life it can be posted again, so make the action idempotent where a replay matters.
- **Origins.** `allowed` holds the scheme, host and port the site is served at (`https://app.example`, `http://127.0.0.1:8080`), not a path. Behind a proxy that terminates TLS the browser's origin is still `https://..`; list that.
- **`same_origin_host`: when the Host is the site's.** A forged post comes from the attacker's page, so its `Origin` names the attacker's site while the `Host` names the target's: they differ, and it is refused, like `same_origin`. It fails only where an attacker chooses the `Host` too: DNS rebinding (the attacker's name resolving to your server) gives `Host: evil.example` and `Origin: http://evil.example`, which match. A loopback `--listen` takes only `localhost`, `127.0.0.1`, `[::1]` and `--host` names, so there it holds; on another bind, name the site with `--host` (or use `same_origin`). Behind a proxy, it must pass the browser's `Host` on: one that rewrites it to the backend's address refuses every post (closed, not open). A rebound request also carries no cookie of your site, so the session and token checks still refuse it; `same_origin` with an allow-list stays the default. A loopback `--listen` behind a proxy takes only `localhost`, `127.0.0.1`, `[::1]` and `--host` names, so give it `--host <site>` or the listener answers 421 to every proxied request. If every post is refused naming your own origin, `scheme` (`http` vs `https`) or the proxy's `Host` is wrong.
- **Key.** A key of its own (`--hmac csrf=..`) is best. The MAC input starts with `csrf` and a line break, which a libs/cookie input (a cookie name, then `=` or `@`) and a JWT's (base64url and `.`) never contain, so sharing a key with libs/cookie or libs/jwt does not let one's MAC pass for another's.

Not done: per-response masking of the token (against BREACH, for a page that reflects attacker input into a compressed response next to the token; a new token each millisecond changes it per request anyway), `Sec-Fetch-Site`, a double-submit cookie (this library binds to a server-side session instead).

## Cost

About 10,000 fuel for a `token` and 6,500 for a `check` (each one host call), 29,000 for `same_origin` by `Origin` with one allowed origin (32,000 by `Referer`; each allowed origin is a URL parse), about the same for `same_origin_host` (the `Host` is one parse), 1,500 for `submitted` over parsed fields, so a `--listen` request's 10 M fuel is never short of them.

## Tests

`kio test tests.kio --grants tests.grants` (keys in testdata/, granted with `--hmac`, one `:verify`): 17 tests, 2 of them properties. `token` against MACs computed by Python's `hmac` (a session id holding a line break too); a round trip up to the last millisecond of `max_age_ms` on a `:verify` key, expired at it and before the issue time; another session, a prefix of the id, another key, a later issue time under the same MAC, a leading zero, a cut or padded MAC, each refused with its error; every malformed shape; `same_origin` by `Origin` (case, default port, `null`, a path, query or fragment, user info, `ftp:`, another port, scheme or subdomain), by `Referer` (path and query ignored, a host that only starts with the allowed one), Origin deciding over Referer, neither for unsafe methods (`post` and `get` in lower case included), safe methods never checked, bad `allowed` entries; `same_origin_host` against `Host` and scheme (default ports, IPv6, a `Referer`; another scheme, port, host or site, `null`, neither header refused; safe methods unchecked; a bad scheme or `Host` `Invalid`); `submitted` from the header first, then the parsed fields, never an unparsed body; `hidden_input` escaping. Properties: a token checks for its session until `max_age_ms` and never for another; any one changed byte never checks. [mutants](mutants): 36 wrong behaviours, each failing a test. [examples/app.kio](examples/app.kio) has 3 more over the form flow with libs/session: posting back, a cross-site post (by origin, without a token, with another session's), a form left open past the hour.
