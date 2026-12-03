# session

Server-side sessions for `--listen` handlers: the cookie carries only a random id, and the data, the times and revocation live in a `Kv` you pass. A signed cookie (libs/cookie `sign_until`) gives stateless sessions that cannot be revoked before they expire; this one ends at logout, at an idle timeout and at an absolute one. One file, `session.kio`; uses [cookie](../cookie) (and its [datetime](../datetime)).

## Authority

Only what you pass ([authority.txt](authority.txt)): `create` and `rotate` draw 16 bytes from the `Rng`, read the `Clock` and `swap` a new key into the `Kv`; `load` reads the `Clock` and calls `get`, `swap` (a touch) and `delete` (an expired or unreadable record); `save` calls `swap`; `destroy` calls `delete`; `sweep` reads the `Clock` and calls `scan` and `delete`. No `set` or `keys`. A route that only reads a session still holds `get swap delete`, since a load touches and expires.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
session   ../libs/session/session.kio
cookie    ../libs/cookie/cookie.kio
datetime  ../libs/datetime/datetime.kio
```

Login and logout ([examples/app.kio](examples/app.kio), with tests):

```
mod session;

fn login(kv: Kv, clock: Clock, rng: Rng, cookie: Str, user: Str) -> Result<Str, session::SessionErr> {
  let st = session::store();
  // A new id either way: an anonymous session keeps its data under it, the old id is deleted.
  let c = match session::load(kv, st, clock, cookie)? {
    session::Loaded::Live(s) => session::rotate(kv, st, clock, rng, s, s.data.with("user", Json::Str(user)))?,
    _ => session::create(kv, st, clock, rng, Json::obj().with("user", Json::Str(user)))?,
  };
  Ok(c.set_cookie)                                    // send as `set-cookie`
}

fn logout(kv: Kv, clock: Clock, cookie: Str) -> Result<Str, session::SessionErr> {
  let st = session::store();
  match session::load(kv, st, clock, cookie)? {
    session::Loaded::Live(s) => session::destroy(kv, st, s),   // deleted: a copied cookie is worth nothing now
    _ => session::clear_cookie(st),
  }
}
```

`cookie` is the request's `Cookie` headers joined, `router::cookies(r)` ([libs/router](../router)): a proxy forwarding HTTP/2 cookie crumbs unjoined sends several, and `req.header("cookie")` reads only the first, so a session cookie in another is not seen (`None`, and the user looks logged out).

```
$ cd examples && kio run app.kio --listen 127.0.0.1:8080 --kv sessions=/tmp/sessions.kv --clock clock --rng rng
main             : req body header_names header_values method target, res send, sessions delete get swap, clock now_ms, rng bytes
...
session::load    : kv delete get swap, clock now_ms
session::save    : kv swap
```

## API

| Item | Meaning |
|---|---|
| `Store { name, prefix, idle_ms, absolute_ms }`, `store()` | the cookie's name (a `__Host-` name), the Kv keys' prefix, the timeouts; `store()` is `__Host-session`, `session:`, 30 minutes idle, 12 hours absolute. Change one with `session::Store { idle_ms: 600000, ..session::store() }` |
| `check(st) -> Option<Str>` | why `st` is refused: a name without `__Host-` or not a cookie token, an empty prefix, `idle_ms` outside 2 minutes to 365 days, `absolute_ms` outside `idle_ms` to 365 days. Every call below checks first (`Invalid`) |
| `create(kv, st, clock, rng, data: Json) -> Result<Created, SessionErr>` | a new session holding `data`: 16 random bytes as its id (22 characters of base64url) |
| `Created { session, set_cookie }` | the session, and the `Set-Cookie` value: `__Host-session=<id>; Path=/; Secure; HttpOnly; SameSite=Lax` (`cookie::attrs()`, no `Max-Age`: the browser drops it on close, the server ends it at the timeouts) |
| `load(kv, st, clock, cookie_header) -> Result<Loaded, SessionErr>` | the session the header's `st.name` cookie names (`cookie_header`: every `Cookie` header joined, `router::cookies(r)`), as `enum Loaded { None, Refused, Live(Session) }`: `None` when the header has no cookie of that name, `Refused` when it has one naming no live session (an id that is not one, an unknown id, a logged-out or expired session, an unreadable record; the last two are deleted), `Live(s)` otherwise. A server that serves anonymous callers but answers a bad cookie with 401 "log in again" matches on it, with no second parse of the header. Writes `seen_ms` only when it is a minute old or more (`TOUCH_MS`), so a busy session costs a write a minute, not a write a request |
| `ends_at(st, s) -> Int` | the millisecond `s` ends: the earlier of `s.seen_ms + idle_ms` and `s.created_ms + absolute_ms`; a later `load` moves the idle end, so it is the end if nothing touches the session again. For a cookie's `Expires` or a "logged in until" line. No host call |
| `Session { id, created_ms, seen_ms, data, stored }` | `data` is yours; `stored` is the record as read, what `save` and `rotate` compare against. Never log a `Session`: its `id` is the credential |
| `save(kv, st, s, data) -> Result<Session, SessionErr>` | stores `data`; `Conflict` when the record changed since `s` was loaded (another request saved, rotated or destroyed it), so no write is lost silently. Returns the session as written, for a second save |
| `rotate(kv, st, clock, rng, s, data) -> Result<Created, SessionErr>` | after login (or any privilege change): a new id holding `data`, the old record deleted; `created_ms` carried over, so rotating never extends the absolute timeout. `Conflict`, and nothing changed, when `s` is stale |
| `destroy(kv, st, s) -> Result<Str, SessionErr>` | deletes the record; the `Set-Cookie` value that clears the cookie (`Max-Age=0`) |
| `clear_cookie(st) -> Result<Str, SessionErr>` | that clearing value alone, for a logout without a session |
| `sweep(kv, st, clock, after: Option<Str>, limit) -> Result<Swept, SessionErr>` | one page of the store: `limit` (1 to 1000, else `Invalid`) records after the key `after` (`None`: from the start); each past its absolute or idle limit, and each that does not parse, is deleted. A live record is not touched. `Swept { deleted, looked, next }`: `next` is the last key looked at, to pass as `after`, and `None` when the page was short (the end) |
| `SessionErr`: `Kv(KvErr)`, `Invalid(Str)`, `Conflict`, `Busy`; `err_to_str(e)` | a store error (data over 1 MB is `Kv(TooLarge)`, a full store `Kv(Full)`); a refused `Store`; a stale `save` or `rotate`; 8 touches in a row lost to other requests |

## Rules

- **The cookie is the id and nothing else.** 128 random bits are not guessable, and an id the store does not hold is `Refused`, so a forged one gets nothing. It is not signed: a MAC would only spare a `get` for a forged id and adds a key to keep and rotate; the store lookup is the check. Use an `Rng` from the OS (`--rng rng`), never `seed:` outside tests.
- **The id is never a Kv key.** The key is `prefix` + the id's SHA-256 in hex, since `--audit` records every call's key: an audit log or a copy of the store holds no live id. `load` refuses an id of the wrong shape before reading the store.
- **Idle and absolute timeouts.** A session ends `idle_ms` after its last touch or `absolute_ms` after `create`, at that millisecond. A touch happens at most once a minute, so with steady use a session may go idle up to a minute before `idle_ms` after its last request; that is why `idle_ms` is at least 2 minutes.
- **Rotate or restart at login.** A visitor's id from before login (one an attacker could have planted or read) is deleted by `rotate`, so it is `Refused` afterwards (session fixation). `rotate` keeps `created_ms`, so it fits a change of privilege inside one session (an anonymous session that logs in, a step-up to admin): the absolute end does not move. A fresh login over a live session that was already someone's (a new token, another owner) wants `destroy` then `create`: a new id, and `absolute_ms` counted from now. `examples/app.kio` does both: rotate when the session holds no user, destroy and create when it does.
- **Concurrent requests.** Every write is a `swap` against the record as read: a `save` from a stale session is `Conflict` rather than overwriting another request's change; load again and redo the change. A touch that loses a race re-reads.
- **CSRF.** `SameSite=Lax` keeps the cookie off cross-site `POST`s in current browsers; a state-changing `GET` still needs its own check, and a form its token and origin check ([libs/csrf](../csrf)).
- **The store grows** by one record per session, and an abandoned session's record stays until a load finds it expired or a `sweep` passes it: a login that is never followed by a request, a browser closed for good. Size the store with `--kv-mb` (about 8,300 records at `--kv-mb 1`); a full store makes `create` a `Kv(Full)` error, so every login is a 503.
- **Sweep from the server.** A `Kv` file has one writer process (a second `kio run --kv` beside the server stops with "in use by another process"), so a sweep job cannot run beside it: sweep inside the handlers, a few records per login. `create` or `rotate` is the place, since the store grows only there:

```
fn login(kv: Kv, clock: Clock, rng: Rng, ...) -> Result<Str, session::SessionErr> {
  let st = session::store();
  // 16 records from a random point (a fixed start would look at the same oldest records every time).
  let from = rng.bytes(8).to_hex();                      // keys are hex digests: a random hex prefix is a random point
  session::sweep(kv, st, clock, Some(st.prefix + from), 16)?;
  ...
}
```

  A page past the last key is empty (`next: None`); the next login's random start finds the rest. For one process that can keep a cursor (a loop in `init`'s state, a field in a `Kv` key of another prefix), pass the last `next` back instead, and restart from `None` when it is `None`.

## Cost

With a small `data`: `create` about 49,000 fuel, `load` about 50,000 (59,000 when it touches), `save` about 30,000: under 1% of a `--listen` request's 10M each.

## Tests

`kio test tests.kio`: 27 tests under kio test's fixed clock (moved by `sleep_ms`) and `seed:1` Rng: create and load; ids 16 random bytes, only their hash a key; no cookie or another cookie name is `None`, ids that are not ids, a forged id, a logged-out, expired or unreadable one are `Refused`, nothing written for a forged one; `ends_at` at the idle and the absolute limit, and the session gone at it; idle and absolute expiry at the exact millisecond, the record deleted; `sweep` deleting by either limit at the exact millisecond and the unparseable, keeping live records and keys under another prefix, resuming from `next` to the end, its limit bounds and a thousand-record page; a load writes `seen_ms` at most once a minute and returns what it wrote; a busy session still ends at 12 hours; save, save again, save keeps the times; a concurrent save, and a save after destroy, is `Conflict`; rotate moves the data to a new id, deletes the old, keeps `created_ms`; a stolen pre-login id is `None` after rotate; a stale rotate changes nothing; destroy; unreadable records; two stores apart by prefix and name; every `check` message; error texts; data over 1 MB. [mutants](mutants) (47) cover them. [examples/app.kio](examples/app.kio) has 6 more over the login flow.
