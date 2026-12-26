# kio libraries

Libraries written in kio, each a single module used through `kio.deps`. A library takes capabilities only as parameters, so its authority is its report, and a program that uses it is charged with whatever it calls.

| Library | What | Authority |
|---|---|---|
| [csv](csv) | RFC 4180 parse and write, header rows to `Map<Str, Str>` | none |
| [datetime](datetime) | civil dates, ISO 8601 with offsets, durations, IMF-fixdate (`format_imf`, `parse_imf`: HTTP and RSS dates) | none |
| [retry](retry) | backoff, jitter, try limit, deadline | the `Clock` and `Rng` passed in |
| [router](router) | routes, 404/405/400, query, JSON, form bodies (`form`), redirects, 401 challenges with a reason, middleware for `--listen`, its errors as HTML or the app's page (`errors_with`, `html_error`), every `Cookie` header joined (`cookies`), repeated `set-cookie` (`add_header`), a `protected` route's guard run by the router (`dispatch_as` with a `Kv`, `dispatch_checked` with a closure over data); uses url | the `Incoming`/`Response` passed to `request`/`send` |
| [template](template) | HTML templates (a Mustache subset), escaped by default, a page inside a layout (`render_in`) | none |
| [sqlmigrate](sqlmigrate) | ordered SQL migrations with a hashed `schema_migrations` table; a read-only status; `compat`/`ready` tell behind from ahead and run beside migrations the program names | `db query`; `migrate` adds `db transaction` |
| [semver](semver) | SemVer 2.0.0 versions, npm-style ranges, `satisfies`, `max_satisfying` | none |
| [jsonschema](jsonschema) | validate `Json` against a JSON Schema subset (`allOf`/`anyOf`/`oneOf`/`not`, local `$ref` to `$defs`, `pattern` as a linear-time NFA, `format` date, date-time, email and uri), errors as JSON pointers | none |
| [httpjson](httpjson) | JSON API client: verbs, bearer, status errors with the body, `Link`/cursor pagination, GETs and pages retried through retry; text replies (`get_text`) and exact bodies (`post_bytes`); uses retry and url | the `Http` passed in, one method per function; a retrying GET adds the `Clock` and `Rng` |
| [log](log) | structured lines (JSON or logfmt), levels, redaction, request ids and access lines for a `router::Request`; uses router | the `Log` passed to `write`; `request_id`, `request_id_of`: the `Rng` |
| [encoding](encoding) | hex, base64url padded or not, RFC 3986 segment/query encoding, UTF-8 checks, constant-time compares, errors with offsets | none |
| [cron](cron) | 5-field cron expressions, macros, `next`/`prev` fire times in UTC or at a fixed offset; tested against datetime | none |
| [jobqueue](jobqueue) | a durable job queue in one table: enqueue by key (also as a statement for your own `transaction`), leased claims, retry with backoff, dead, requeue, paging either way; its schema as sqlmigrate migrations; uses sqlmigrate | the `Db` passed in: `exec`, `exec_rows`, `query` (never `transaction`) |
| [uuid](uuid) | RFC 9562 v4 and v7 (ordered within a millisecond by `next_v7`), parse, format, compare, nil and max | the `Rng` (and for v7 the `Clock`) passed in |
| [ratelimit](ratelimit) | token bucket and fixed window per key for `--listen`, exact `retry_after_ms`, atomic per key through `swap`, `allow_or_refuse` for a contended key as a 429 | the `Kv` (`get swap`; `sweep`: `scan swap`) and `Clock` passed in |
| [markdown](markdown) | CommonMark subset to HTML (479 spec examples exact) with GFM tables (GFM's 8 examples exact, as cmark-gfm renders them), raw HTML shown as text, only http/https/mailto linked, emphasis kept inside a link; containers nest at most 8 deep; a stated, tested cost bound of 8,000 fuel a byte of any input; `headings` lists the headings it renders, with byte offsets; `to_html_with`: GitHub's heading ids and, for trusted sources only, raw HTML passed through (550 spec examples exact) | none |
| [jwt](jwt) | HS256 JSON Web Tokens: sign, issue with an expiry, verify `alg`, `exp`/`nbf`/`iat` with a leeway, `iss`, `aud`; the key stays in the host | the `Hmac` passed in (`sign` to issue, `verify` to check, so a checker runs on `:verify`) and the `Clock` |
| [config](config) | TOML 1.0 to `Json` (every toml-test 1.0 case), errors at line and column, `format` back to TOML, `get_int`/`get_str`/`get_bool` (and `_opt`) naming the key, through arrays (`targets.1.name`), at its line and column with `parse_doc`, array elements included; `doc_str_list` places a bad element | none |
| [diff](diff) | Myers line and word diffs, unified output as `diff -u` writes it, a patch apply that refuses any mismatch; an edit cap bounds the work | none |
| [url](url) | RFC 3986 parse, format and `resolve` (every section 5.4 example), `normalize` (section 6.2.2), `parse_http` (http(s), a host, no user info), percent and form encoding, query parameters and form bodies (`form_parse`) in order with repeats; errors at the byte | none |
| [cookie](cookie) | RFC 6265 `Cookie` headers parsed, `Set-Cookie` values built with the `__Host-`/`__Secure-` prefix and SameSite rules checked, IMF-fixdate `Expires` (through datetime's `format_imf`), values signed and verified through an `Hmac`, with an expiry inside the signed text (`sign_until`, `verify_at`) | the `Hmac` passed to `sign`/`sign_until` (`sign`) or `verify`/`verify_at` (`verify`, so a reader runs on `:verify`) |
| [multipart](multipart) | RFC 7578 `multipart/form-data`: the boundary of a `Content-Type`, parts (name, filename with `filename*`, content type, headers, exact bytes) parsed linearly with errors at the byte, `field`/`files`, `display_name` (WHATWG escapes undone, last path segment, no control bytes), `build` for a client refusing a boundary found in the data | none |
| [session](session) | server-side sessions: a random 128-bit id in a `__Host-` cookie (only its hash a Kv key), data and times in the store, idle and absolute timeouts, a touch at most once a minute, `load` (from every `Cookie` header, `router::cookies`) tells no cookie from a refused one (`Loaded`), `ends_at`, `save` and `rotate` against concurrent change (`Conflict`), rotate at login, destroy at logout, `sweep` of abandoned sessions; uses cookie | the `Kv` (`create`, `rotate`, `save`: `swap`; `load`: `get swap delete`; `destroy`: `delete`; `sweep`: `scan delete`), `Clock` and `Rng` passed in |
| [csrf](csrf) | CSRF defences for `--listen`: a token bound to the session id and its issue time (HMAC through an `Hmac`), checked with a maximum age, each refusal its own error; before a session (login, signup), a token bound to a random nonce in a short-lived `__Host-` cookie, nothing stored (`pre_token`, `check_pre`); `same_origin` by `Origin`, else `Referer`, against allowed origins, or against the request's own `Host` (`same_origin_host`, for `--listen :0`); safe methods unchecked; the token from an `x-csrf-token` header or the parsed form, a hidden input; uses cookie, router and url | the `Hmac` passed to `token`, `pre_token` (`sign`) or `check`, `check_pre` (`verify`, so a checker runs on `:verify`); `pre_token`: the `Rng` |
| [form](form) | a form declared as data (text, lines, int ranges, email, URL, one of, checkbox; required, lengths in characters, many values), `validate` into typed values or every failing field's message in order, `echo` for re-rendering; `idem_key`/`idem_of`: a hidden key per rendered form, so a post sent twice is saved once (README "Resubmitting"); uses url and jsonschema's email rule | `idem_key`: the `Rng` passed in |
| [feed](feed) | Atom (RFC 4287) and RSS 2.0 documents from a feed and its entries in the order given: RFC 3339 and RFC 822 times through datetime (years 0000 to 9999, RSS 0001 to 9999, else refused), links http(s) only through url, refused with the entry's index, every text and attribute escaped by `xml_escape` (the characters XML 1.0 forbids dropped); uses datetime and url | none |
| [xml](xml) | an XML 1.0 well-formedness check (no DTD): the first error's byte and what it is | none |

## Layout

```
libs/<name>/
  <name>.kio        the library: one flat module, its API `pub`
  tests.kio         `mod <name>;` and #[test]s, run by `kio test tests.kio`
  tests.grants      optional: grants for tests.kio (a read-only `Db`, a fake `Http`), paths relative to libs/<name>/
  mutants           optional: written mutants of <name>.kio that tests.kio must kill (Mutants, below)
  README.md         the API, its authority, its rules and cost
  authority.txt     `kio check <name>.kio`: each `pub fn`'s line, committed
  examples/
    <prog>.kio      a program with `main` (and tests) that uses the library
    <shared>.kio    optional: a module (no `main`) that sibling programs declare with `mod`
    test.grants     optional: grants for the examples' tests
    kio.deps        `<name>  ../<name>.kio  sha256:..`
    data/           what the example reads
```

`tests.kio` loads the library beside it, so it needs no `kio.deps`. Its tests see only `pub` items.

## Using a library

Copy or check out the library file (a submodule, a vendored copy, a sibling checkout), then beside your program:

```
$ cat kio.deps
csv  ../kiolang/libs/csv/csv.kio
$ kio deps pin app.kio
csv  none -> sha256:43e7b46f818e..
```

and in the program `mod csv;`, then `csv::parse_table(text)`. `kio check`, `test`, `run` and `review` refuse the file once it no longer matches the pin; review the change, then `kio deps pin` again (`kio deps repin DIR` for every program under DIR). A library stays one file and may declare the libraries it uses (`mod datetime;` in cron.kio and cookie.kio; session uses cookie, csrf cookie, router and url, log router, router url, jobqueue sqlmigrate, httpjson retry and url, form url and jsonschema, feed datetime and url, each named in its README); `libs/<name>/kio.deps` pins them for `kio check <name>.kio` and `kio test tests.kio` alike. Your program loads them too, pinned in your root's `kio.deps`: `kio deps pin app.kio` adds the line from beside the library, `datetime  added ../kiolang/libs/datetime/datetime.kio sha256:ad2c132f1823.. (declared by cron)` ([guide](../docs/guide.md#dependencies)).

## What is checked

`libs/check.sh` (CI: [.github/workflows/libs.yml](../.github/workflows/libs.yml)), for each `libs/<name>/`:

1. `kio test tests.kio` (with `--grants tests.grants` when there is one), from `libs/<name>/`: every test passes.
2. For each `examples/*.kio`: `kio check` (which also checks the `kio.deps` pin against the library) and `kio test` (with `examples/test.grants` when there is one). A file without `main` that a sibling declares (`mod shared;`) is checked and tested through that sibling.
3. `kio check <name>.kio` (each `pub fn`'s report line, spaces squeezed) equals `authority.txt`, so a change to what a library may touch fails CI until `authority.txt` is updated in the same change.
4. When there is a `mutants` file and step 1 passed: each mutant, applied to a copy of `libs/`, still checks (`kio check <name>.kio`) and fails `kio test tests.kio` (Mutants, below).

```
KIO=target/release/kio libs/check.sh            # every library, half the cores' worth at a time (-j N)
KIO=target/release/kio libs/check.sh csv        # one
KIO=target/release/kio libs/check.sh --changed  # those changed since their last green run
```

Locally every mutant is applied but only every third is checked and tested; `KIO_FULL=1` (CI) runs them all. `--changed` keys a library's last green run on its files, the kio binary, the tier and check.sh itself (stamps under `target/libs-check/`, or `$CARGO_TARGET_DIR`'s).

After editing `<name>.kio`, every pin of it is stale: in each example, and in each library that declares it and the ones above. check.sh first runs `kio deps repin . --check` and names the stale files in one line; `kio check` refuses each example ("does not match kio.deps"). Review the change, then re-pin the tree in one go, libraries before their users:

```
kio deps repin libs
```

If `authority.txt` differs, check.sh prints the command that regenerates it; the diff is the authority change a reviewer approves. When `$KIO` was built from a commit whose compiler (`lang`, `host`, `runtime`, `codegen`, `caps.wit`) differs from the checkout's (`kio --version`'s commit), it says to rebuild kio instead.

## Mutants

A `mutants` file names wrong behaviours the tests must catch, in `kio review --mutations` format ([guide](../docs/guide.md), Written mutants): per entry `<name>::function: what it breaks`, a `- ` line (text that occurs once in that function) and a `+ ` line (`+` alone deletes); `#` lines and `---` between entries are skipped.

```
jobqueue::done: a done update ignores the lease, so a stale worker completes a job it lost
- WHERE id = ? AND lease = ? AND state = 'claimed'
+ WHERE id = ? AND (lease = ? OR 1) AND state = 'claimed'
```

check.sh applies each to a copy of the library and runs `tests.kio`; a test must fail. It fails on a survivor, naming the entry's line and the edit's: ``FAIL libs/jobqueue/mutants:56: survived: jobqueue.kio:202: jobqueue::list: `WHERE rowid > ?` -> `WHERE rowid >= ?`: "paging repeats .."; add a test that fails on it``. Also an entry whose text is missing or occurs twice in the function, a function the library lacks, and a mutant that does not check. A function runs from its `fn` line to the next line starting with `}` (one line when its `fn` line ends with `}`). The author writes both the tests and this file, so read it with the tests. `kio review` does not mutate a dependency ([FRICTION.md](FRICTION.md) 102): a program using the library gets this evidence through the pin.

## Writing one

Libraries are written from the public docs only (README, [guide](../docs/guide.md), [language](../docs/language.md), [primer](../docs/primer.md)), as an outside author would. Every friction met on the way (a missing built-in, a misleading diagnostic, a `kio.deps` limit, a test gap, a cost surprise) is a row in [FRICTION.md](FRICTION.md) with a minimal repro and the fix it suggests.
