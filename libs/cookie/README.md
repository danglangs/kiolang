# cookie

HTTP cookies (RFC 6265): read a request's `Cookie` header, build `Set-Cookie` values that browsers will keep (the `__Host-`/`__Secure-` prefix and SameSite rules of RFC 6265bis checked before the header leaves), and sign values through an `Hmac` grant. One file, `cookie.kio`; it uses [datetime](../datetime) for `Expires` (pinned in [kio.deps](kio.deps)).

## Authority

Only what you pass ([authority.txt](authority.txt)):

| Function | Uses |
|---|---|
| `sign` | `key sign` |
| `verify` | `key verify` |
| `parse`, `get`, `set`, `clear`, `attrs`, `err_text` | none |

A program that only reads sessions reaches no `sign`, so it runs with `--hmac key=env:KEY:verify` and cannot mint one; the host refuses a `:verify` grant to a program whose report shows `sign`, at startup.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
cookie    ../libs/cookie/cookie.kio
datetime  ../libs/datetime/datetime.kio
```

A session flow ([examples/session.kio](examples/session.kio)): log in sets a signed cookie whose value carries its own expiry, each request reads it back, log out clears it.

```
mod cookie;

const NAME: Str = "__Host-session";

fn login(key: Hmac, clock: Clock, user: Str) -> Result<Str, Str> {
  let exp_s = clock.now_ms() / 1000 + 3600;
  let signed = cookie::sign(key, NAME, user.url_encode() + "~" + exp_s.to_str()).map_err(cookie::err_text)?;
  cookie::set(NAME, signed, cookie::Attrs { max_age: Some(3600), ..cookie::attrs() }).map_err(cookie::err_text)
}

fn whoami(key: Hmac, clock: Clock, header: Str) -> Result<Str, Str> {
  let Some(signed) = cookie::get(cookie::parse(header), NAME) else { return Err("no session"); };
  let Some(value) = cookie::verify(key, NAME, signed) else { return Err("bad session"); };
  // .. split `user~exp_s`, refuse it from exp_s on
}

fn logout() -> Result<Str, Str> { cookie::clear(NAME, cookie::attrs()).map_err(cookie::err_text) }
```

```
$ cd examples && KEY=a-long-random-secret kio run session.kio --hmac key=env:KEY --clock clock=fixed:2026-12-02T12:00:00Z --value header=
main           : key sign verify, clock now_ms, header get
...
Ok("__Host-session=demo~1796216400.bnSh1zsmgvpxjPBUSIlnFZEZ7MOG43dTS5IyDCXpMaM; Path=/; Max-Age=3600; Secure; HttpOnly; SameSite=Lax")
$ KEY=a-long-random-secret kio run session.kio --hmac key=env:KEY --clock clock=fixed:2026-12-02T12:10:00Z \
    --value 'header=theme=dark; __Host-session=demo~1796216400.bnSh1zsmgvpxjPBUSIlnFZEZ7MOG43dTS5IyDCXpMaM'
Ok("demo")
```

Under `--listen` the header is `req.header("cookie")` and the value goes out as a `set-cookie` header (with libs/router, `router::with_header(resp, "set-cookie", v)`).

## API

| Item | Meaning |
|---|---|
| `struct Cookie { name, value }` | one pair of a `Cookie` header |
| `parse(header: Str) -> List<Cookie>` | `name=value` pairs split on `;`, spaces and tabs around each name and value dropped, a value in `"` unquoted; in order, repeats kept. A pair without `=`, whose name is not a token or whose value is not cookie-octets, is skipped |
| `get(cs, name) -> Option<Str>` | the first value of `name` (names match exactly) |
| `enum SameSite { Strict, Lax, None }` | |
| `struct Attrs { path, domain: Option<Str>, max_age, expires_ms: Option<Int>, secure, http_only: Bool, same_site }`, `attrs()` | `attrs()` is `Path=/; Secure; HttpOnly; SameSite=Lax`, no expiry (a session cookie); change fields with `cookie::Attrs { max_age: Some(3600), ..cookie::attrs() }` |
| `set(name, value, a: Attrs) -> Result<Str, Error>` | one `Set-Cookie` value: `name=value; Path=..; Domain=..; Max-Age=..; Expires=..; Secure; HttpOnly; SameSite=..`, each present attribute in that order, `SameSite` always |
| `clear(name, a) -> Result<Str, Error>` | `set(name, "", a)` with `Max-Age=0` and no `Expires`; pass the path and domain it was set with, or the browser keeps it |
| `sign(key: Hmac, name, value) -> Result<Str, Error>` | `value.mac`: `mac` the unpadded base64url HMAC-SHA256 of `name=value` |
| `verify(key: Hmac, name, signed) -> Option<Str>` | the value, when the part after the last `.` is the MAC of `name=value` (compared in the host, constant time) |
| `struct Error { at, msg }`, `err_text(e)` | `msg` and, for a bad byte, `(at byte N)` in the name or value; `at` is -1 otherwise |
| `MAX_PAIR` | 4096 |

`set` refuses, with these messages:

| Rule | Error (`err_text`) |
|---|---|
| a name of token characters (RFC 9110: visible ASCII but `"(),/:;<=>?@[\]{}`), not empty | `cookie name has `=`, not a token character (at byte 1)`, `cookie name is empty` |
| a value of cookie-octets (visible ASCII but `"` `,` `;` `\`; no space) | `cookie value has 0x20; encode the value (url_encode, base64url) (at byte 1)` |
| name and value at most 4096 bytes together | `name and value are over 4096 bytes together; browsers drop the cookie` |
| `SameSite=None` only with `Secure` | `SameSite=None needs Secure; browsers refuse it without` |
| a name starting `__Secure-` (any case): `Secure` | `a `__Secure-` cookie needs Secure` |
| `__Host-` (any case): `Secure`, `Path=/`, no `Domain` | `a `__Host-` cookie needs Path=/`, `.. may not have a Domain` |
| a path starting `/`, without control characters or `;` | `path must start with `/`; ..`, `path has `;`` |
| a domain of letters, digits, `-` and `.` (a leading `.` dropped, as browsers do) | `domain has 0x20; a host name is ..` |
| `max_age` 0 or more | `max_age is negative; 0 deletes the cookie` |
| `expires_ms` in the years 1601 to 9999, sent as an IMF-fixdate in whole seconds (`Wed, 09 Jun 2021 10:18:14 GMT`) | `expires_ms is outside the years 1601 to 9999` |

A value that is not cookie-octets (JSON, spaces, non-ASCII) is encoded first: `s.url_encode()` and `url_decode()` back, or `to_bytes().to_base64url()`. A quoted value is not built: a `"` is refused, so what `set` writes `parse` reads back unchanged.

Signed values: the MAC covers the name, so a value signed for one cookie does not verify as another, and a name is a token (no `=`), so `name=value` is read one way. A signature never expires and cannot be revoked: put an expiry in the value (as the example does) and check it, and keep state that must be revoked on the server. The MAC input always holds a `=` and a JWT's signing input never does, so libs/jwt and this library can share a key without one's MAC passing for the other's; a key per purpose is still better.

Not supported: the `Partitioned` and `Priority` attributes, `Expires` parsing (a server never reads it), cookie jars (a client's matching of domain and path).

## Cost

About 20,000 fuel to `parse` a header of three cookies, 19,000 a `set` of `attrs()` (33,000 with `Expires`, which formats a date through datetime), 13,000 a `sign` and 10,000 a `verify` (each one host call), so a `--listen` request's 10 M fuel is never short of them.

## Tests

`kio test tests.kio --grants tests.grants` (keys in testdata/, granted with `--hmac`, one `:verify`): 18 tests, 3 of them properties. RFC 6265 section 3.1's `Set-Cookie` and `Cookie` examples (with `SameSite=Lax` added, which this library always sends), every refusal above with its byte, the prefixes in any case, IMF-fixdates at 1601, 9999, before 1970 and on a leap day; `sign` against MACs computed by Python's `hmac`, `verify` on a `:verify` grant, and each forgery refused (another key, another name, another value, a non-token name, a padded or cut MAC). Properties: `set` then `parse` gives the value back (and refuses a raw value at the bad byte); whatever `parse` returns, `set` accepts; any one changed byte of a signed value never verifies. [mutants](mutants): 37 wrong behaviours (token and octet sets, each prefix and SameSite rule, the cap, attribute order and padding, the date range, `parse`'s trimming, quotes and skipping, the MAC input, the last `.`), each failing a test.
