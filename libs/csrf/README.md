# csrf

Cross-site request forgery defences for `--listen` handlers: a token bound to the session that loaded a form, checked when the form posts back; before there is a session (a login or signup form), a token bound to a short-lived cookie instead, with nothing stored; and an `Origin`/`Referer` check against the origins you allow. Tokens are HMACs through an `Hmac` grant, so the key stays in the host. One file, `csrf.kio`; uses [cookie](../cookie) (the pre-session cookie; it uses [datetime](../datetime)), [router](../router) (its `Request`) and [url](../url) (origins, form bodies), pinned in [kio.deps](kio.deps).

## Authority

Only what you pass ([authority.txt](authority.txt)):

| Function | Uses |
|---|---|
| `token` | `key sign` |
| `check`, `check_pre` | `key verify` |
| `pre_token` | `key sign`, `rng bytes` |
| `same_origin`, `same_origin_host`, `submitted`, `safe`, `hidden_input`, `form_field`, `err_to_str` | none |

Issuing needs `sign`. A program that only checks tokens (another program serves the forms under the same key) runs with `--hmac key=env:CSRF_KEY:verify`; the host refuses a `:verify` grant to a program whose report shows `sign`, at startup, so such a program cannot mint tokens. One program that serves the form and takes the post, as most do, uses one key with both.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
csrf      ../libs/csrf/csrf.kio
cookie    ../libs/cookie/cookie.kio
datetime  ../libs/datetime/datetime.kio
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
  let session::Loaded::Live(s) = session::load(sessions, session::store(), clock, router::cookies(r))? else {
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

### Login and signup forms

Before login there is no session to bind a token to, and creating an anonymous one on `GET /login` costs a store record per visitor. `pre_token` binds the form to a cookie instead: a random nonce in a `__Host-csrf` cookie and, in the form, an HMAC over that nonce and the issue time. Nothing is stored; `check_pre` verifies the field against the cookie the post carries. After login, the session-bound `token` takes over (libs/session `create`, then `token(key, s.id, ..)` on each page).

```
fn login_form(clock: Clock, rng: Rng, key: Hmac) -> router::Response {
  match csrf::pre_token(key, rng, clock.now_ms()) {
    // add_header: a second `set-cookie` (clearing a dead session's cookie) can go in the same response
    Ok(p) => router::add_header(html("<form method=\"post\" action=\"/login\">" + csrf::hidden_input(p.field) + "..</form>"), "set-cookie", p.cookie),
    Err(e) => refused(e),
  }
}

fn login(clock: Clock, key: Hmac, origin: Str, r: router::Request) -> router::Response {
  if let Err(e) = csrf::same_origin(r, [origin]) { return refused(e); }
  let fields = match router::form(r) { Ok(f) => f, Err(res) => return res };
  let cookies = router::cookies(r);   // every Cookie header: a proxy may split them
  if let Err(e) = csrf::check_pre(key, cookies, csrf::submitted(r, fields).unwrap_or(""), clock.now_ms(), 3600000) { return refused(e); }
  // check the credentials, then session::create and its cookie
  ..
}
```

## API

| Item | Meaning |
|---|---|
| `token(key: Hmac, session_id, now_ms) -> Result<Str, CsrfErr>` | `<issued>.<mac>`: `now_ms` in decimal and the unpadded base64url HMAC-SHA256 of `csrf\n<issued>\n<session_id>`. An empty session id, or a `now_ms` negative or of 16 digits or more (after the year 33658, which `check` would read as `Malformed`), is `Invalid` |
| `check(key: Hmac, session_id, token, now_ms, max_age_ms) -> Result<(), CsrfErr>` | `Ok` when `token` came from `token(key, session_id, t)` and `t <= now_ms < t + max_age_ms`. The MAC is compared in the host in constant time, before the time is read. Errors below |
| `pre_token(key: Hmac, rng: Rng, now_ms) -> Result<PreToken, CsrfErr>` | `PreToken { cookie, field }`. `cookie`, the `Set-Cookie` value: `__Host-csrf=<nonce>; Path=/; Max-Age=3600; Secure; HttpOnly; SameSite=Strict`, `<nonce>` 16 bytes from `rng`, unpadded base64url (22 characters). `field`, the form's token: `<issued>.<mac>`, `now_ms` in decimal and the unpadded base64url HMAC-SHA256 of `csrf-pre\n<issued>\n<nonce>`. A `now_ms` negative or of 16 digits or more is `Invalid`, before the `Rng` is drawn from |
| `check_pre(key: Hmac, cookie_header, field, now_ms, max_age_ms) -> Result<(), CsrfErr>` | `Ok` when `field` came from the `pre_token` whose nonce is the first `__Host-csrf` cookie in `cookie_header` (the request's `Cookie` headers joined, `router::cookies(r)`; `router::header(r, "cookie")` reads only the first, and a proxy forwarding HTTP/2 cookie crumbs unjoined sends several), issued at `t` with `t <= now_ms < t + max_age_ms`. An empty `field` is `Missing`; no such cookie (or an empty one) `NoCookie`; a nonce that is not 16 bytes of base64url `Malformed`; then as `check`: `Malformed`, `Mismatch` (another cookie's, another key's, a session token, any changed byte), `Expired`. The MAC is compared in the host in constant time, before the time is read |
| `PRE_COOKIE`, `PRE_MAX_AGE_S` | `__Host-csrf`, `3600` (the cookie's `Max-Age`: a `max_age_ms` over an hour is cut short by the browser dropping the cookie, as `NoCookie`) |
| `same_origin(r: router::Request, allowed: List<Str>) -> Result<(), CsrfErr>` | `Ok` for a safe method. Otherwise the `Origin` header (or, without one, the `Referer`'s origin) must be one of `allowed`, compared as origins: scheme and host in any case, the default port the same as none (`HTTPS://App.Example:443` is `https://app.example`) |
| `same_origin_host(r: router::Request, scheme: Str) -> Result<(), CsrfErr>` | `same_origin` with one allowed origin, `<scheme>://<the request's Host header>`, for a server that cannot name its origin before it listens (`--listen 127.0.0.1:0`). `scheme` is how browsers reach the site: `http`, or `https` behind a TLS proxy; anything else is `Invalid`. A `Host` that is missing or not `name[:port]` is `Invalid`. Safe only where the `Host` is the site's own name (Rules) |
| `safe(method) -> Bool` | `GET`, `HEAD`, `OPTIONS`, exactly (methods are case-sensitive: `get` is checked) |
| `submitted(r: router::Request, form: List<url::Param>) -> Option<Str>` | the token the request sent: the `x-csrf-token` header (trimmed), else the first `csrf_token` field of `form`, the body as the handler parsed it (`router::form(r)`; `[]` for a body that is not a form), so the token and the fields come from one parse. For a multipart form, pass `[]` and `check` the token part read with [libs/multipart](../multipart), or wrap it in a `url::Param` |
| `hidden_input(token) -> Str` | `<input type="hidden" name="csrf_token" value="..">`, the value HTML-escaped |
| `form_field() -> Str`, `FIELD`, `HEADER` | `csrf_token`, `x-csrf-token` |
| `CsrfErr`, `err_to_str(e)` | below |

| `CsrfErr` | When | `err_to_str` |
|---|---|---|
| `Missing` | `check` or `check_pre` got an empty token | `csrf: no token was sent` |
| `Malformed` | not `<1 to 15 digits>.<base64url>` | `csrf: the token is not one this library issues` |
| `Mismatch` | the MAC does not cover this session id and issue time under this key: another session's token, another key's, any changed byte | `csrf: the token was not issued for this session` |
| `Expired` | `now_ms` is `max_age_ms` or more after the issue time, or before it | `csrf: the token is expired; reload the form` |
| `VerifyOnly` | `token` on a key that may only verify (the host refuses such a program at startup, so this is a backstop) | `csrf: this Hmac grant may only verify (:verify); ..` |
| `NoOrigin` | an unsafe request with neither `Origin` nor `Referer` | `csrf: the request has neither Origin nor Referer` |
| `CrossOrigin(o)` | another origin, `Origin: null`, or a value that is not an http(s) origin (`o` as sent, or the `Referer`'s origin) | ``csrf: the request comes from `o`, not an allowed origin`` |
| `NoCookie` | `check_pre` got a field but the request has no `__Host-csrf` cookie (cookies blocked, the cookie expired, or a post from a page this site did not serve) | `csrf: the form's cookie was not sent; load the form again (with cookies on)` |
| `Invalid(why)` | the caller's mistake: an empty session id, a `now_ms` negative or of 16 digits or more, an `allowed` entry that is not `https://host[:port]`, a `scheme` other than `http`/`https` (each checked on every call, safe methods too); also an unsafe request whose `Host` is not a host, for `same_origin_host` | `csrf: why` |

## Rules

- **When `SameSite=Lax` already suffices.** Browsers do not send a `SameSite=Lax` or `Strict` cookie (libs/session's and `cookie::attrs()`'s default) on a cross-site `POST`, `PUT`, `PATCH` or `DELETE`, so a forged form post arrives without the session and fails on its own. That is enough when every state change is one of those methods, the session cookie is Lax or Strict, and no sibling subdomain is untrusted (it is same-site, so its posts carry the cookie). Add these checks when one of those does not hold: a cookie with `SameSite=None` (a third-party embed), a login or other form that changes state without a session cookie, untrusted subdomains, or older browsers. `same_origin` alone is cheap and stops cross-origin posts from current browsers; the token adds a check that holds when `Origin` and `Referer` are both stripped (a privacy proxy), where `same_origin` refuses instead.
- **Never change state on a safe method.** `same_origin` passes `GET`, `HEAD` and `OPTIONS` unchecked, and a cross-site link or image can make a browser send a `GET` with a Lax cookie.
- **A token is bound to one session.** A token from another session, an attacker's own, is `Mismatch`. Rotating the session id at login (libs/session `rotate`) makes earlier tokens fail too, so the login page serves its form again; that also stops login CSRF.
- **Before a session: `pre_token`.** For login, signup and password-reset forms, posted by someone without a session. It stops login CSRF (a forged post logging the victim into the attacker's account): the forger can mint a pair for itself, but cannot put its nonce in the victim's browser, since only this origin sets a `__Host-` cookie (Secure, `Path=/`, no `Domain`), and `SameSite=Strict` keeps the cookie off a cross-site post. What it does not stop: script running on this origin (it reads the form and posts it), and a browser that does not enforce the `__Host-` prefix (all current ones do), where a sibling subdomain could set its own nonce. Keep `same_origin` in front of it. Once logged in, use the session's `token`: a pre-session token is bound to the browser, not to the user. A second form load (another tab) sets a new cookie, so the first tab's form is then `Mismatch`; reloading it fixes that. Over plain `http://` only `localhost` keeps a Secure cookie, so serve the site over https. Its safety rests on two things: the nonce is unpredictable, so give the program the OS random source (`--rng name`, never `--rng name=seed:N`, which repeats nonces across restarts); and only a secure page on this host can set a `__Host-` cookie, on any port, so an attacker-run https service on another port of the same hostname is inside the boundary.
- **A token expires.** Pick `max_age_ms` to fit a form left open (an hour in the example); an expired one says to reload. A token is not single-use: within its life it can be posted again, so make the action idempotent where a replay matters.
- **Origins.** `allowed` holds the scheme, host and port the site is served at (`https://app.example`, `http://127.0.0.1:8080`), not a path. Behind a proxy that terminates TLS the browser's origin is still `https://..`; list that.
- **`same_origin_host`: when the Host is the site's.** A forged post comes from the attacker's page, so its `Origin` names the attacker's site while the `Host` names the target's: they differ, and it is refused, like `same_origin`. It fails only where an attacker chooses the `Host` too: DNS rebinding (the attacker's name resolving to your server) gives `Host: evil.example` and `Origin: http://evil.example`, which match. A loopback `--listen` takes only `localhost`, `127.0.0.1`, `[::1]` and `--host` names, so there it holds; on another bind, name the site with `--host` (or use `same_origin`). Behind a proxy, it must pass the browser's `Host` on: one that rewrites it to the backend's address refuses every post (closed, not open). A rebound request also carries no cookie of your site, so the session and token checks still refuse it; `same_origin` with an allow-list stays the default. A loopback `--listen` behind a proxy takes only `localhost`, `127.0.0.1`, `[::1]` and `--host` names, so give it `--host <site>` or the listener answers 421 to every proxied request. If every post is refused naming your own origin, `scheme` (`http` vs `https`) or the proxy's `Host` is wrong.
- **Key.** A key of its own (`--hmac csrf=..`) is best. The MAC input starts with `csrf` (`csrf-pre` for a pre-session token) and a line break, which a libs/cookie input (a cookie name, then `=` or `@`) and a JWT's (base64url and `.`) never contain, so sharing a key with libs/cookie or libs/jwt does not let one's MAC pass for another's, and a session token never passes as a pre-session one or back, whatever the session id.

Not done: per-response masking of the token (against BREACH, for a page that reflects attacker input into a compressed response next to the token; a new token each millisecond changes it per request anyway), `Sec-Fetch-Site`, a pre-session token bound to an existing cookie (`pre_token` always draws a new nonce, so of two login forms open at once only the later posts), clearing the `__Host-csrf` cookie at login (it expires within the hour and authorizes nothing but a login form).

## Cost

About 12,000 fuel for a `token` and 7,500 for a `check` (each one host call), 31,000 for a `pre_token` (one `Rng` and one `Hmac` call; most of it libs/cookie building the `Set-Cookie` value) and 24,000 for a `check_pre` with two cookies in the header, 29,000 for `same_origin` by `Origin` with one allowed origin (32,000 by `Referer`; each allowed origin is a URL parse), about the same for `same_origin_host` (the `Host` is one parse), 1,500 for `submitted` over parsed fields, so a `--listen` request's 10 M fuel is never short of them.

## Tests

`kio test tests.kio --grants tests.grants` (keys in testdata/, granted with `--hmac`, one `:verify`): 26 tests, 3 of them properties. `token` against MACs computed by Python's `hmac` (a session id holding a line break too); a round trip up to the last millisecond of `max_age_ms` on a `:verify` key, expired at it and before the issue time; another session, a prefix of the id, another key, a later issue time under the same MAC, a leading zero, a cut or padded MAC, each refused with its error; every malformed shape; `same_origin` by `Origin` (case, default port, `null`, a path, query or fragment, user info, `ftp:`, another port, scheme or subdomain), by `Referer` (path and query ignored, a host that only starts with the allowed one), Origin deciding over Referer, neither for unsafe methods (`post` and `get` in lower case included), safe methods never checked, bad `allowed` entries; `same_origin_host` against `Host` and scheme (default ports, IPv6, a `Referer`; another scheme, port, host or site, `null`, neither header refused; safe methods unchecked; a bad scheme or `Host` `Invalid`); `submitted` from the header first, then the parsed fields, never an unparsed body; `hidden_input` escaping; `check_pre` against a MAC computed by Python's `hmac`, a session token for the nonce refused as a pre-session one and back, the `Set-Cookie` value's `__Host-` attributes exactly, a round trip up to the last millisecond among other cookies, no cookie (none, empty, another name or case), another nonce or key, the first of two cookies read, a later issue time, a changed or cut MAC, a nonce not 16 bytes of base64url, the cookie in a second `Cookie` header (read through `router::cookies`); a `now_ms` of 16 digits refused by `token` and `pre_token`, 15 nines issued and checked. Properties: a token checks for its session until `max_age_ms` and never for another; any one changed byte never checks; a pre-session token checks with its cookie until `max_age_ms` and never with another's. [mutants](mutants): 56 wrong behaviours, each failing a test. [examples/app.kio](examples/app.kio) has 4 more over the form flow with libs/session: posting back, a cross-site post (by origin, without a token, with another session's), a form left open past the hour, the session's cookie in a second `Cookie` header.
