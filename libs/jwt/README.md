# jwt

HS256 JSON Web Tokens (RFC 7519 over RFC 7515's compact form): sign, issue with an expiry, verify with `exp`/`nbf`/`iat`, issuer and audience checks. One file, `jwt.kio`. The HMAC key is a grant (`--hmac`): the program, this library included, never holds it.

## Authority

Only what you pass ([authority.txt](authority.txt)):

| Function | Uses |
|---|---|
| `sign` | `key sign` |
| `issue` | `key sign`, `clock now_ms` |
| `verify` | `key verify`, `clock now_ms` |
| `verify_at` | `key verify` |
| `rules`, `err_text` | none |

A service that only checks tokens reaches no `sign`, so it runs with `--hmac key=env:KEY:verify` and cannot mint one; the host refuses a `:verify` grant to a program whose report shows `sign`, at startup. A program that both logs in and checks (as [examples/session.kio](examples/session.kio)) needs the signing grant. A key that is bytes, such as a JWK's `k`, is granted encoded: `--hmac key=base64:file:key.txt` (or `hex:`); tests.kio checks RFC 7515 A.1's token under its key that way.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
jwt  ../libs/jwt/jwt.kio
```

```
mod jwt;

fn main(key: Hmac, clock: Clock, token: Value) -> Result<Str, Str> {
  let claims = jwt::verify(key, clock, token.get(), jwt::rules()).map_err(jwt::err_text)?;
  claims.get_str("sub").ok_or("no sub")
}
```

```
$ cd examples && KEY=your-256-bit-secret kio run session.kio --hmac key=env:KEY --clock clock --value token=
main           : key sign verify, clock now_ms, token get
...
Ok("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOiJhcGkiLCJleHAiOjE3OTU5NTQ1MDAsImlhdCI6MTc5NTk1MzYwMCwiaXNzIjoiYXV0aC5leGFtcGxlIiwic3ViIjoiZGVtbyJ9.Zdy..")
```

The key is the variable's text as given (guide, Hmac), so it must be UTF-8: a key shared as raw random bytes (a JWK `k`) cannot be granted as is ([FRICTION.md](../FRICTION.md) 113).

## API

| Item | Meaning |
|---|---|
| `sign(key, claims: Json) -> Result<Str, JwtErr>` | header `{"alg":"HS256","typ":"JWT"}`, payload `claims.to_json()` (keys in the object's order); `claims` must be an object |
| `issue(key, clock, claims, ttl_s)` | `sign` with `iat` = now and `exp` = now + `ttl_s` seconds (1 to 31,536,000), replacing any the claims hold |
| `verify(key, clock, token, r: Rules) -> Result<Json, JwtErr>` | the claims of a valid token; reads the clock once |
| `verify_at(key, now_ms, token, r)` | the same at a given time, for tests and replay |
| `struct Rules { leeway_s, require_exp, issuer, audience }`, `rules()` | 60 s leeway, `exp` optional, no `iss`/`aud` check; set fields with `jwt::Rules { audience: Some("api"), ..jwt::rules() }` |
| `enum JwtErr`, `err_text(e)` | below |

`verify` checks, in order, each failure ending it:

| Check | Error (`err_text`) |
|---|---|
| at most 16,384 bytes (`MAX_TOKEN`), three `.`-separated segments | `malformed token: ..` |
| the header is unpadded base64url of a UTF-8 JSON object with a string `alg` | `malformed token: header is not ..` |
| `alg` is exactly `HS256` | `alg `none`: unsigned tokens are refused`, `alg `RS256` is refused: only HS256 is accepted` |
| no `crit` header (no extension is understood: RFC 7515 4.1.11) | `malformed token: header `crit` ..` |
| the signature is 32 bytes and `key.verify` accepts it (constant time, in the host) | `bad signature` |
| only now: the payload is a JSON object | `malformed token: payload is not ..` |
| `exp`, `nbf`, `iat`, when present, are numbers of seconds (integer or fractional) | `claim: `exp` must be a number of seconds` |
| `now < exp + leeway` | `token expired` |
| `now + leeway >= nbf` | `token not valid yet (nbf)` |
| `now + leeway >= iat` | `token issued in the future (iat)` |
| `require_exp`: `exp` present | `claim: `exp` is required` |
| `issuer`: `iss` equals it | `claim: `iss` is not `..`` |
| `audience`: `aud` equals it, or is an array holding it | `claim: `aud` does not include `..`` |

Times compare in milliseconds (a fractional `exp` keeps whole milliseconds); a leeway below 0 counts as 0. `JwtErr::Denied` (`sign` on a `:verify` grant) exists for completeness: the host refuses such a program before it runs. Base64url is the built-in strict decoder, libs/encoding's unpadded rule (a library cannot load another: [FRICTION.md](../FRICTION.md) 97).

Not supported: other algorithms (RS256, ES256, EdDSA need keys kio does not grant), JWE, JWK sets and `kid` selection, nested tokens.

## Cost

About 16,000 fuel a `sign` and 30,000 a `verify` of jwt.io's example token (each includes one host call), so a `--listen` request's 10 M fuel holds about 300 verifications.

## Tests

`kio test tests.kio --grants tests.grants` (keys in testdata/, granted with `--hmac`, one `:verify`): 14 tests, 3 of them properties. jwt.io's HS256 example verifies, and `sign` of its claims gives jwt.io's token back (the claims keep their order), while the same claims in key order, signed by Python's `hmac`, verify too; RFC 7515 A.1's header and payload bytes (CRLFs included) signed with a text key verify before `exp` and expire at `exp + leeway` to the millisecond, and the RFC's own token (its key is binary) is a bad signature; every error above, each time rule at the leeway's edge, a fractional `exp`, a verify-only grant. Properties: `sign` then `verify` gives the claims back; any one changed character of a token is refused; validity is monotone in time around `exp + leeway`. [mutants](mutants): 16 wrong behaviours (alg, `crit`, signature, each time rule, `aud`, `iss`, leeway, the cap, rounding, padding, `issue`'s expiry), each failing a test.
