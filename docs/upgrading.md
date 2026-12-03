# Upgrading

What a program, a grants file or a script must change for each release, newest first, with a command that finds each place to look. Run them from the program's directory. To see what an upgrade changed in a program's tests and authority, `kio review new/app.kio --base old/app.kio` under the new binary compares the two trees ([guide](guide.md#reviewing-a-change)); an old tree failing its own tests there is the upgrade's doing.

## Unreleased

- `--listen` with `--audit` (H70): each request's `end` line gains `"method"` and `"path"` (the target without its query or fragment, at most 256 bytes), and `"truncated":true` when the path was cut, after the existing keys. A script reading `end` lines by key needs no change; one matching the whole line or its last key does.

## 0.1.29

- libs/session (LIB60): `sweep(kv, st, clock, after, limit)` deletes one page of expired or unparseable records and returns `Swept { deleted, looked, next }`; nothing existing changes. Call it a few records at a time from the login handler (README), so a store of abandoned sessions does not fill. A program pinning session re-pins: `kio deps repin .`.
- libs/sqlmigrate (LIB61): new `compat(db, ms) -> Result<Compat, MigErr>` (`Current`, `Behind(ids)`, `Ahead(ids)`, `Diverged(why)`) and `ready(db, ms, tolerate)`, true on `Current` or on `Ahead` of only the versions in `tolerate`; `is_current` is unchanged. A server that used `is_current` as its per-request gate can switch to `ready(db, ms, [])` (same answer, plus `Diverged` on an edited migration) and later list the additive migrations it runs beside (README "Deploy order"). A program pinning sqlmigrate (or jobqueue, which uses it) re-pins: `kio deps repin .`.
- libs/ratelimit (LIB62): new `allow_or_refuse(kv, clock, l, key)` is `allow` with `Busy` (8 lost swaps on a very hot key) turned into a refusal `Decision { ok: false, retry_after_ms: 1000, remaining: 0 }`, and `refuse_busy(r)` the mapping alone; `allow` is unchanged. A handler that answered `Busy` with a 503 can use `allow_or_refuse` and answer 429 with `retry-after` (README "Contention"). A program pinning ratelimit re-pins: `kio deps repin .`.
- `kio review` (H67): a root or `--entry` with tests and no `main` is a test root: its tests and mutants run, and its Authority is one `test root` line. An empty `fn main() {}` kept only so review would accept a test suite can go; with it, the page is unchanged. The review of the change removing it reports `lost its `main`` (exit 1), as it does for any file that loses `main`; review the next change against a base without it. To find them: `grep -rln '^fn main() {}' --include='*.kio' .`.
- `kio review --json` (H68): `not_checked.methods[]` of a `Db` gains `statements` (`[{"function", "literals", "dynamic"}]`, the page a `derived` line per function under the grant's line), each generated mutant row `in_old`; `tests.mutants.constants` entries change from names to `{"name", "used_by"}`. A script reading `constants` as strings reads `.name`: `grep -rn 'constants' --include='*.py' --include='*.sh' --include='*.jq' .`. Exit codes and every other field unchanged.
- libs/router (LIB64): new `dispatch_checked(routes, r, authorize)`, `dispatch_as` without the `Kv`: `authorize: fn(Request) -> Result<(), Response>` runs once for a `protected` match. Nothing existing changes. Use it for a guard that needs an `Hmac`, a `Clock` or several capabilities: compute the caller or session first and capture it in the closure. Re-vendor router and `kio deps repin .` to use it.
- Function values taking capabilities (L53): a parameter may have type `fn(Http, ..) -> R`, given a function name, a closure or the function's own such parameter; its line says `api via op`, each caller's line what it passed. Additive: no program that checked before changes meaning or report. Three hints changed: "function values cannot take or return capabilities" is now "a `fn` type taking a capability may be only a parameter's type" (a type anywhere but a parameter), "function values cannot return capabilities" (`fn() -> Dir`) or "a function taking a capability is a value only as an argument" (`let f = load;`); a closure capturing a capability where a `fn(Dir, ..)` parameter expects it hints "use the closure's own parameter `a` for it, and pass `d` where the capability `a` receives is passed"; a type argument `T = fn(Dir)` is "`T` cannot be `fn(Dir)`: it takes a capability".
- `kio review` (H69): constants are mutated. A constant a mutated function reads, or a changed constant, is one generated site (``survived: generated: site.kio:473:24: site::SWEEP: `16` -> `17` in ..``), so a review can show one more survivor and its draw can differ; pin the value with a test at its boundary. The `constants are not mutated` line is gone; `--json` `tests.mutants.constants` is always `[]` and goes in the next release; every row gains `constant`; a constant that gets no mutant is in `unmutated_changed` with `"constant": true` (`no_test`, `no_sites`). A script reading `constants` reads rows with `"constant": true`. Exit codes unchanged.

Breaking for a program writing a full `router::Route { .. }` or `router::Matched { .. }` literal: add `protected: false` (L53; `grep -rn 'Route {\|Matched {' --include=*.kio .`), or a script reading `kio review --json`'s `tests.mutants.constants` as strings (H68; grep above).

## 0.1.28

- libs/form (LIB58): `Field` gains `max_bytes: Option<Int>` (a limit on UTF-8 bytes beside `max_len`'s characters). A `form::Field { .. }` written out in full needs `max_bytes: None`; one built with `..form::field(..)` needs nothing. To find them: `grep -rn 'form::Field {' --include='*.kio' . | grep -v '\.\.'`. Re-pin with `kio deps repin .`.
- libs/feed (LIB59): a new library, Atom and RSS documents (`feed::atom`, `feed::rss`, `feed::xml_escape`); nothing existing changes. Add `feed  ../libs/feed/feed.kio` to `kio.deps` and `kio deps pin app.kio` (it adds datetime and url).
- libs/markdown (P26): a lazy continuation line is decided once for every level, so the bound falls to **N = 8,000 fuel a byte** (LIB55's costliest 12,236 -> 3,208; the costliest found now 6,199). Output changes only where the levels used to disagree about a lazy line, about 1% of generated deeply nested documents and none of the CommonMark examples: any number of lazy lines in one container continue it (a quote of five list items, each with a lazy line, ended its fifth item early), and a line after a lazy line is placed by what the levels inside made of it (`>>>===` `a` `>>>===` `a`: the last `a` follows the quotes). To find them: documents with lines quoted or listed more than one level deep followed by lines without their markers.
- libs/form (LIB57), new: a form declared as data (`Field`, `Kind`), `validate` into typed values or every failing field's message, `echo` for re-rendering. It declares `mod url;` and `mod jsonschema;`: `kio deps pin app.kio` adds them.
- libs/jsonschema: `is_email` is `pub` (form uses jsonschema's email rule); behaviour unchanged. A program pinning jsonschema re-pins: `kio deps repin .`.

Breaking for a program writing a full `form::Field { .. }` literal: add `max_bytes: None` (LIB58; grep above); breaking for a program comparing rendered Markdown byte for byte on deeply nested documents with lazy lines (P26; 1.2% of generated documents nested 1-12 deep).

## 0.1.27

- libs/markdown states and tests a cost bound (P25): any input at most 40,000 fuel a byte, deeply nested quotes with lazy lines 125,279 -> 30,463; output unchanged. A server rendering untrusted Markdown sizes `--fuel` from it (or from post length).
- libs/ (LIB54): csrf `pre_token(key, rng, now_ms)` and `check_pre(key, cookie_header, field, now_ms, max_age_ms)`: a login or signup form's token bound to a nonce in a short-lived `__Host-csrf` cookie, so a form before login needs no session record. `CsrfErr` gains `NoCookie`: a `match` on `CsrfErr` without a `_` arm needs one more arm (`err_to_str` needs none); to find them: `grep -rn 'CsrfErr::Invalid' --include='*.kio' .`. csrf now declares `mod cookie;`, so a program using csrf pins cookie and datetime too: `kio deps pin app.kio` adds them; re-pin with `kio deps repin .`.
- libs/markdown (LIB55): **quotes and list items nest at most 8 deep** (was 32), so the bound falls to **N = 16,000 fuel a byte** (the costliest found 30,463 -> 12,236). A `>` or list marker that would open a ninth level is text of the eighth and continues its paragraph: `>>
- libs/ (LIB56): router `cookies(r)` joins every `Cookie` header (a proxy forwarding HTTP/2 cookie crumbs unjoined sends several; `header(r, "cookie")` reads the first only); pass it to session `load`, csrf `check_pre` and cookie `parse`. To find the places: `grep -rn 'header(r[a-z0-9_]*, "cookie")\|header("cookie")' --include='*.kio' .`. `add_header(res, name, value)` appends (two `set-cookie` in one response), and `errors_with` keeps a repeated header repeated. csrf `token`/`pre_token` refuse a `now_ms` of 16 digits or more as `Invalid` (a token `check` already refused). Re-pin with `kio deps repin .`.

Breaking for a program matching `CsrfErr` exhaustively (LIB54: `NoCookie`), or one comparing rendered Markdown byte for byte where quotes or lists nest deeper than 8 (LIB55); greps above.

## 0.1.26

- libs/ (LIB52): what the kio-web board hand-rolled. csrf: `same_origin_host(r, scheme)` (Origin or Referer against the request's own `Host`, for `--listen :0`), and **`submitted(r)` becomes `submitted(r, form)`**: it reads the header, else the `csrf_token` of fields the handler already parsed, and no longer parses the body itself. Change `csrf::submitted(r)` to `csrf::submitted(r, fields)` with `fields` from `router::form(r)` (`[]` for a body that is not a form); to find callers: `grep -rn 'csrf::submitted(' --include='*.kio' .`. router: `form(r)` (a urlencoded body's fields, 415 or 400), `html_error(status, title)`, `error_message(res)` and `errors_with(page)` (its errors as HTML or the app's page). template: `render_in(layout, page, data)`. url: `form_parse(body)`. Re-pin with `kio deps repin .`.
- libs/ (LIB53): markdown's emphasis no longer crosses a link's bounds, as CommonMark: an opener inside a link's text is closed only inside it, so `[*a](/u) b*` renders `<a href="/u">*a</a> b*` (was `<a href="/u"><em>a</a> b</em>`, mis-nested HTML) and `*a [*b](/u) c*` renders `<em>a <a href="/u">*b</a> c</em>`. Only text with a `*` or `_` left open inside a link and a matching one after it renders differently. To find such text in a program's Markdown: `grep -rnE '\[[^]]*[*_][^]]*\]\([^)]*\).*[*_]' --include='*.md' .`. Re-pin with `kio deps repin .`.
- An `init` value decodes for less fuel on each request (P24: kio-web board's 248 K to 144 K, a struct 747 to 375 an element); nothing to change.

Breaking for a program calling `csrf::submitted` (LIB52), or one comparing rendered Markdown byte for byte where emphasis crosses a link (LIB53); greps above.

## 0.1.25

- `Option.or`, `Option.or_else` and `Result.or_else` (L52; each is the `match` a program would write), and a `kio.deps` line with an absolute path now says so, with the relative path as the hint (H66; exit 2 as before). Not breaking: a struct field or function named `or` or `or_else` is unaffected.
- libs/ (LIB50): a new library, csrf: tokens bound to a session id with a maximum age (`token`, `check`, through an `Hmac` grant), an `Origin`/`Referer` check (`same_origin`), `submitted` and `hidden_input`. It uses router and url, so a program adding it pins three lines (`kio deps pin app.kio` adds the two it declares).
- libs/markdown renders for less fuel (P23: a list of words 4,306 to 1,455 a byte, prose 156 to 114; three inputs that grew faster than their length are linear); output byte-identical. A vendored copy is re-pinned with `kio deps repin .`.

None breaking.

## 0.1.24

- libs/ (LIB48): a new library, session: server-side sessions over a `Kv` grant (a random id in a `__Host-` cookie; idle and absolute timeouts; `rotate` at login, `destroy` at logout; a stale `save` is `Conflict`). It uses cookie and datetime, so a program adding it pins three lines (`kio deps pin app.kio` adds the two it declares). No other library changed.
- `Bytes.any(f)`, `Bytes.all(f)` and `b[i] = v` (also `+=`, `-=`) on a `let mut` `Bytes` place (L51), as `List` has them: each byte an `Int` 0-255; a stored value outside 0-255 is a runtime error as `push`'s, an index out of range the error `b[i]` gives. Both were check errors ("no method `any` on Bytes", "cannot assign to a byte"), so no program changes meaning. Hand-built replacements keep working; to find them: `grep -rnE '\.slice\(0, [a-z_]+\);|for [a-z_]+ in .*to_bytes\(\) \{ if' --include='*.kio' .`. libs/: tests of encoding, cookie, multipart, semver and log use them (library sources and APIs unchanged).
- libs/ (LIB49): session's `load` returns `Result<Loaded, SessionErr>` with `enum Loaded { None, Refused, Live(Session) }`, not `Result<Option<Session>, _>`: `None` is no cookie of the store's name, `Refused` a cookie naming no live session (unknown, expired, logged out, not an id). `Some(s)` becomes `session::Loaded::Live(s)` and `None` becomes `_` (or `Loaded::None` and `Loaded::Refused` apart). New `ends_at(st, s) -> Int`, the millisecond a session ends. To find callers: `grep -rn -A4 'session::load' --include='*.kio' . | grep -E 'Some\(|None|is_some|unwrap_or'` lists the matches on its result; `?` and `.is_some()` on it stop checking too. Re-pin with `kio deps repin .`.

Breaking for a program calling `session::load` (LIB49; grep above).

## 0.1.23

- `is_empty() -> Bool` on `Str`, `Bytes`, `List`, `Map` and `HashMap` (L50), exactly `len() == 0`; a struct field or function named `is_empty` is unaffected. `grep -rn 'len() == 0' --include='*.kio' .` finds code that may switch.
- libs/ (LIB47): multipart gains `display_name(p: Part) -> Option<Str>` (the filename as shown: browsers' `%22`, `%0D`, `%0A` undone, the last `/` or `\` segment, control characters dropped), API added, none removed. A vendored copy is re-pinned with `kio deps repin .`. guide.md's `Dir` section says how to order file and row writes.
- `\xHH` (`00` to `7f`) and `\u{..}` escapes in `Str` literals (L49): `"\x1b"`, `"\u{e9}"`. Both were refused as unknown escapes, so no program changes meaning; `\x80` and above in a `Str` and `b'\u{..}'` are errors whose hints name the fix.
- New built-ins (L48): `Int.within(lo, hi)` and `Str.into_alphabet(chars)`, for mapping a property's generated input instead of discarding it with `assume` (guide.md "Properties"). A program defining a function of either name is unaffected (a method never collides with a function). Hand mappings keep working; to find them: `grep -rnE 'abs\(\) %|mod_floor\(|% [a-z_.()]+ \+ [a-z_.()]+\) %|url_encode\(\)\.replace' --include='*.kio' .`. libs/: the tests of datetime, encoding and cookie use them (library sources and APIs unchanged).

None breaking.

## 0.1.22

- libs/ (LIB46): APIs added, none removed. cookie gains `sign_until(key, name, value, expires_ms)` and `verify_at(key, name, signed, now_ms)` (the expiry inside the signed text, so an app no longer splits `value~exp` itself; a value from `sign` does not verify through `verify_at`, nor the reverse, so sessions issued with `sign` end when an app switches); config gains `doc_str_list` and `doc_str_list_opt`. A vendored copy is re-pinned with `kio deps repin .`.
- `sha256()` on `Bytes` and `Str` costs about 82 fuel a byte, was 130 (P22: the compression loop unrolled); results unchanged. A `--fuel` raised for hashing can come down by a third.
- `Dir.create` is atomic (H65): it writes a temporary file and links it into place only if the name is free, so a reader sees no file or all of it, and a failed call leaves nothing (it could leave a partial file that every later `create` refused as `Exists`). On a filesystem with neither an exclusive rename nor hard links (FAT, exFAT) `create` is now `Denied`. `list` no longer shows the temporary file of a `write` or `create` in flight, and a path naming one (`.kio-`, 16 hex digits, `.tmp`, in any case) is `InvalidPath`; a program using such a name: `grep -rniE '\.kio-[0-9a-f]{16}\.tmp' --include='*.kio' .`.

Breaking for a program naming a file like a host temporary file, or creating files on FAT or exFAT (H65; grep above).

## 0.1.21

- `Bytes.find`, `rfind` and `split` with a needle of 9 or more bytes, and `rfind` with any, cost what `Str.find` does (P21: two-way search, about 2.7 fuel a byte for `find`, was 35; `rfind` 43 to 2.5-13.5); results unchanged. New built-in `Bytes.find_from(n, at)`: `find` from offset `at` on, without copying the rest.
- `Incoming.peer() -> Str` (H64, a caps.wit change): the client's IP address under `--listen`, from the accepted socket, never a header. Programs need no change. A `--listen` request's audit lines gain `"peer":"<ip>"` right after `"req":N`; a script matching those lines exactly: `grep -rn '"req":' --include='*.sh' --include='*.py' .`. Rust code building `kio_host::Request` adds the `peer` field (`String::new()` for none). libs/ratelimit gains `peer_key(peer)` (an IPv6 client keyed by its /64), and its example keys callers without an API key per address instead of one shared bucket.
- Privacy (H64): a `--listen` audit log now records each request's client IP address on every one of its lines; an operator with retention duties rotates or prunes it.

Breaking for a script matching a `--listen` audit line exactly after `"req":N,`, or Rust code building `kio_host::Request` (H64; grep above).

## 0.1.20

- `kio check NEW --base OLD` (H60): the verdict line (`authority added (exit 3)`, `no change in authority`, ..) moves from the last line to the first; when no grant line adds but functions do (a helper reaching a method `main` already had, code moved into a dependency), it reads `grants unchanged; new functions reach: f, g (exit 3: review these)` (`no grant added; ..` when a grant line only removes). Exit codes are unchanged. `--json` `diff` gains `grants_changed` (whether a grant line printed); `added` is unchanged. A script reading the last line: `grep -rnE 'check .*--base|authority-diff|tail -1' --include='*.sh' --include='*.yml' --include='*.yaml' .`.
- Diagnostics (L47). A failed `assert_eq` now reads `assert_eq failed`, then `  left: <a>` and ` right: <b>` on lines of their own, values unquoted (was ``assert_eq failed: left `<a>`, right `<b>` ``), compiled and interpreted, in `kio test`, `kio run` and `kio review` and in `--json`'s `message` (with `\n`); `--json`'s error for it adds `left` and `right`. A script or test matching the old text: `grep -rn 'left \`' --include='*.sh' --include='*.py' --include='*.rs' --include='*.kio' .`. New warning: a module's `pub fn` whose signature names a private struct or enum of that module ("`mk` is pub but returns private `Q`"); mark the type `pub` (a warning: exit codes unchanged). Errors that changed text: `map_err(E::V)` now says "`E::V` is a variant, not a function value" (was "takes 1 arguments, found 0"); a refused constant's uses are no longer reported as unknown names; the closure-captures-capability hint names a capability struct.
- Fake host files (H61): an entry's body whose first line is exactly `base64:` is now decoded as base64 (a bad one refuses the file, naming its line); a fake that meant that text literally: `grep -rnx 'base64:\r\?' --include='*.http' .`. `kio test` warns before the tests when its grants file's `--clock name` (not `fixed:`) is read by a test to run; exit codes unchanged; `--json` `warnings` may hold that row (`col` 1, at the grants file's line).
- An `init` value and a property's case decode for less fuel (P20: a `Str` 417 to 300, a struct of one `Int` 909 to 740, kio-web monitor's value 143 K to 120 K a request); what fuel counts is unchanged. libs/jsonschema packs a pattern's states into `Int`s, so a compiled `Schema` is smaller (link.schema.json 29,401 to 4,413 bytes encoded) and cheap enough to keep as an `init` value; its API is unchanged. A vendored copy is re-pinned with `kio deps repin .`.
- libs/ (LIB43): new library cookie (`Cookie` headers, `Set-Cookie` values, signed values over an `Hmac`); it declares `mod datetime;`, so a program using it pins both (`kio deps pin app.kio` adds datetime). Nothing else changes. libs/check.sh names the count (`occurs 0 times`) when a mutant's text is not in its function.
- `kio run` (H62): a `main` returning `Result` prints its `Ok` payload as a `main` returning the payload's type would: `Ok("a\nb")` now prints `a`, then `b` (raw, two lines), `Ok(42)` prints `42`, `Ok(Some(1))` prints `Some(1)`. `Err` (stderr, exit 1) and `--json`'s `value` are unchanged. A script unwrapping `Ok("..")` from stdout: `grep -rn 'Ok(' --include='*.sh' --include='*.py' --include='*.md' .`.
- `kio deps repin DIR [--check]` (H63): re-pins every `kio.deps` under DIR, libraries before their users, one line per change; `--check` exits 1 when a pin is stale. libs/check.sh runs it first. `kio deps pin` is unchanged. Re-pinning a vendored copy is now `kio deps repin .` at the top of the tree.
- libs/ (LIB44): new library multipart (`multipart/form-data` bodies parsed and built: uploads under `--listen`, files posted by a client); it uses no other library. Nothing else changes.

Breaking for a script reading `kio check --base`'s last line (H60; exit codes unchanged), one matching `assert_eq`'s old one-line text (L47), a fake body that is literally `base64:` (H61), or one matching `Ok(` in `kio run`'s output (H62); greps above.

## 0.1.19

- New built-ins (L46): `Bytes.utf8_valid_up_to()`, `Int.to_be_bytes(n)`, `Bytes.be_int(at, n)`, `Bytes.reverse()` and `Str.byte_at(i)`; `Str.rfind` (there since L11) is now documented. A program defining a function of one of these names is unaffected (a method never collides with a function). `b.reverse();` on `Bytes` as a statement, which would do nothing, is a check error: `b = b.reverse();`. Hand-written versions keep working; to find them: `grep -rnE 'shr\(40 - 8|\* 256 \+|to_str_lossy\(\)\.to_bytes|rfind\("/"\.to_bytes|b: Bytes, col' --include='*.kio' .`. libs/: encoding, url, uuid and markdown use them (APIs unchanged); a vendored copy is re-pinned with `kio deps pin`.
- libs/ (LIB42): APIs added, none removed. url gains `normalize` (RFC 3986 section 6.2.2) and `parse_http`; router gains `redirect(status, location)` and `unauthorized_because(scheme, realm, msg)`. One message changed: url's `parse` of text with no `:` now says ``expected a scheme such as `https:` ..`` at byte 0 (it said what was wrong with the text as a relative path, as ``a space is not allowed in the path``); a test matching the old text: `grep -rn 'not allowed in the path' --include='*.kio' .`. A vendored url or router is re-pinned with `kio deps pin` (with router, log and httpjson above url).

Breaking for a script matching url's `parse` error for text with no `:` (LIB42; grep above).

## 0.1.18

- **`Json` objects keep insertion order** (L45): `parse_json` keeps the text's order, `with` or `insert` of a new key puts it last, and `to_json`, `keys()` and display follow that order; every `Map<Str, Json>` (a `Json::Obj`'s payload, or one a program builds) now iterates in insertion order, not key order. `==` is unchanged (order-insensitive). Output that relied on sorted keys changes: expected `to_json` text in tests, a signature or hash over it, a `keys()` loop, and `to_json` text compared as a canonical form (two equal objects built or sent in different orders now give different text: compare the `Json` values with `==`). Find them: `grep -rnE 'to_json\(|Map<Str, Json>|as_map\(|Json::Obj' --include='*.kio' .`; where sorted order matters, sort the keys (`let mut ks = m.keys(); ks.sort();`). libs/: config `format` writes keys in the document's order (tables still after plain keys); jsonschema reports errors in the value's and the schema's key order, and its `enum`/`const` now compare objects in any key order (they compared the key lists in order, which sorted maps made the same); jwt `sign` signs the claims in their order. Re-pin a vendored copy with `kio deps pin`.
- **libs/ use each other's types (LIB39); breaking for a program using log, jobqueue or httpjson.** Each now declares its dependency: log `mod router;`, jobqueue `mod sqlmigrate;`, httpjson `mod retry;`, so a program vendoring one vendors that one too and re-pins (`kio deps pin app.kio` adds the line). log: `request_id(r: router::Request, rng)` replaces `request_id(req: Incoming, rng)` (pass `router::request(req)`; its report loses `req header_names header_values`), `request_id_of` stays for other request types, `request_line(l, r, res)` is new; find calls: `grep -rn 'log::request_id(' --include='*.kio' .`. jobqueue: `migrations(q, first) -> List<sqlmigrate::Migration>` (versions `first`, `first + 1`, names `<table>`, `<table>_last_error`) replaces `migrations(q) -> List<List<Str>>`; a database migrated under other names keeps them by renaming (`sqlmigrate::Migration { name: "last_error", ..ms[1] }`), or sqlmigrate reports it edited: `grep -rn 'jobqueue::migrations(' --include='*.kio' .`. httpjson: `get_retrying`, `follow_links_retrying`, `follow_cursor_retrying` (a `retry::Policy`, `Clock`, `Rng`) are new; `retryable` now delegates to retry's set (unchanged answers for every `Error` httpjson returns).
- **libs/url (LIB40); router and httpjson use it.** A new library: RFC 3986 `parse`, `to_str`, `resolve`, percent and form encoding, query parameters. router declares `mod url;` (its `query`), httpjson too (`to_path`, `segment`, `param`), so a program using router, log or httpjson vendors libs/url and re-pins (`kio deps pin app.kio` adds the line); until then `kio check` refuses the missing module. router's `query` 400 body names why and where: ``query parameter `a`: the decoded bytes are not UTF-8 (at byte 2)`` (was ``query parameter `a` is not valid percent-encoding``); a client or test matching the old text: `grep -rn 'is not valid percent-encoding' .` (path parameters keep theirs). httpjson's `to_path` parses an absolute link: the scheme and host match in any case, a fragment is dropped, and a link with user info or that RFC 3986 refuses (a raw space) is not followed: `grep -rn 'httpjson::to_path\|follow_links' --include='*.kio' .`.

Breaking: `Json` object key order (L45, above); for libs/ users, log's `request_id` and jobqueue's `migrations` (LIB39), url pinned beside router and httpjson and router's query 400 text (LIB40).

## 0.1.17

- Raw string literals (L44): `r".."` and `r#".."#` are a `Str`. A program that wrote an identifier `r` directly before a string (`r"a"`), refused before, now reads a raw string; `r#x` is refused as "kio has no raw identifiers". Nothing to change.
- libs/ (LIB38): APIs added, none removed. jsonschema now compiles `allOf`, `anyOf`, `oneOf`, `not`, `$ref` (to `#/$defs/name` or `#`), root `$defs` and `format` `email`/`uri`, which were `SchemaErr`s; a schema with them that a program kept out because `compile` refused it now validates. The supported-keyword list in its messages grows; a script matching it: `grep -rn 'supported: ' --include='*.sh' --include='*.py' .`. cron gains `matches_at`, `next_at`, `prev_at`, `upcoming_at` (a fixed UTC offset). A vendored copy is re-pinned with `kio deps pin`.
- `kio mcp --tools tools.json [--audit log]` (H59) serves kio programs as MCP tools; an operator server wrapping `kio run --value args=..` (as kio-web's serve.py did) can be replaced by a tools.json naming each program, its grants file and `"args"`: `grep -rln 'kio.*run.*--value' --include='*.py' --include='*.js' .`. A call's arguments reach the program as a `Value` of up to 1 MiB of UTF-8 JSON (a `--value` holds 4 KB). A tool whose writable grants could reach tools.json or any tool's program, module, `kio.deps` or grants file stops the server at startup, as does a tool `--dir` that does not resolve. `kio mcp` alone is unchanged, but for `kio_check`: a file named `kio.deps` in `files` is now read as pins, not checked as kio (it never checked); its result adds `structuredContent`, an optional `grants` argument binds a grants file's text, and a missing module's hint names `files`. A client matching "expected a known tool name" for an unknown tool: the message is now ``unknown tool `NAME` `` (same code, -32602).

None breaking.

## 0.1.16

- A property's case and `init`'s value are decoded by the runtime (P18): a case's fuel and a request's under `init` fall (the monitor's value 331 K to 141 K); decoding no longer uses Wasm stack in proportion to the value's depth (a value 998 levels deep reaches `main` at `--stack 96`); `--fuel-profile` shows one `Str.decode_data` row where it showed `case#rd` and `case#decN`. What fuel counts is unchanged; a script matching those rows: `grep -rn 'case#' --include='*.sh' --include='*.py' .`.
- A helper only tests reach may `unwrap`, `expect`, `unwrap_err` and call into `mod tests` (L41): programs refused before now check; a helper `main` or `init` also reaches is refused as before. A `tests.kio`-under-`suite.kio` layout kept only for this can fold back into the program's files; nothing to change.
- `List.extend(List<T>)` (L42): a new method name. `+` on two lists stays an error, its hint now `a.extend(b)`; a script matching the old hint (`` `+` works on two Int, two Float or two Str ``) for lists: `grep -rn 'works on two Int' --include='*.sh' --include='*.py' .`.
- A module may declare the modules it uses (L43): `mod datetime;` in a module file, refused before ("`mod` is only allowed in the root file"), now loads `datetime` for the program, resolved through the root's `kio.deps` or beside the root as before. Nothing to change: every root's `mod` lines load as they did. A root may now drop the lines only its modules need, once those modules declare them; `kio deps pin ROOT` adds a `kio.deps` line for a name a module declares from beside that module. `kio check` prints `via m` after such a dependency, `--json` `deps[].via`; libs/cron declares `mod datetime;`, so a program using a vendored cron re-pins and pins datetime too (`kio deps pin app.kio` adds it). The "unknown module" hint now reads "declare it with `mod m;` in this file or the root". A file declaring the root's own name (`mod app;` in or under app.kio), which loaded the root a second time, or a module declaring itself is now refused: delete the line (`grep -rn "^mod " --include=*.kio .`).

None breaking.

## 0.1.15

- `Dir.read_range(path, offset, len)` and `Dir.stat(path)` (H44), and `Bytes.find`, `rfind`, `split`, `lines`, `to_str_lossy` and `Str.rfind`: new names. A program with its own `struct FileStat` must rename it (the name is now built in, as `KvEntry` is): `grep -rn 'FileStat' --include='*.kio' .`. A file over 10 MB that `read` refuses can now be read in ranges.
- `--hmac` takes a binary key encoded (H56): `hex:` or `base64:` before `env:VAR` or `file:PATH` (`--hmac jwt=base64:file:jwt.key`, a JWK's `k` as given). Every existing form reads its key as before; a key kept as text only because `--hmac` refused bytes (a hex string both sides agreed to use as the key) is still that text: switch both sides to the decoded bytes, or leave it. A script that matches the `--hmac` usage error: it gains a clause naming the forms.
- Store opens (H55): a run refused at startup leaves every existing `--kv` and `--db` file byte-identical (no compaction, tail trim or WAL switch happens until every grant has opened), and a key file (`--hmac`, `--secret`, `--http-header ..:file:`) that is one of a store's files or side files (`.tmp`, `-wal`, `-shm`, `-journal`) is refused at start. A `:ro` `--kv` reader takes an empty or cut-short file as an empty store. Nothing to change unless a key file has such a name beside a store.
- `priv` struct fields (L38) are new: `struct T { priv a: Int }`. `priv` was already a reserved word, so no program used it as a name; programs without it check as before. In libs/, `csv::Table` and `datetime::Date` adopt it: build them with `csv::parse_table` or the new `csv::table(header, rows)`, and `datetime::date` (a literal outside the library is now refused); `datetime::date_part` returns `Option<Date>` (`None` for a `DateTime` naming no real day). Find uses: `grep -rnE 'csv::Table \{|datetime::Date \{|date_part' --include='*.kio' .`.
- A grants file's `--hmac`, `--secret` or `--http-header` line whose `file:` path does not exist is reported as "app.grants:3: nothing at the `file:` path given", no longer quoting the line and the path tried (a key pasted as the path was printed). `--dir` and fake-file lines keep their message.
- `--http name=a.example,b.example` grants a set of origins (H57); a request on a set names the origin in a URL. On a one-origin grant, a literal or constant URL passed to `get` or `send` that names another origin is now refused at start (it was `Denied` per request), and a URL naming the granted origin is now sent (it was `Denied`). Find them: `grep -rnE '\.(get|send)\([^)]*"https?://' --include='*.kio' .`. Scripts matching the audit header's `Http` `target` see one origin as before; a fake's `target` is now `fake` (was `https://fake:443`). A fake file's request-line error now reads `expected METHOD /path or METHOD https://host/path (..)`. `kio check --grants` prints a line per set after the report; a one-origin grant's output is unchanged. An audit call line after a redirect gains `"to"`, the last URL sent, beside `"redirects"`.
- Byte literals (L37): `b'a'` is an `Int` (97), so `b[i] == 34` can read `b[i] == b'"'`; nothing to change. A char literal `'a'` is still an error, its hint now `b'a'`; a script matching the old hint text: `grep -rn "byte as an" --include='*.sh' --include='*.py' .`.
- New built-ins (L39): `Int.checked_pow`, `Int.cmp`, `Str.cmp`, `Str.repeat`, `Bytes.find_any(set, from)` and, in tests, `Result.unwrap_err`. Hand-written versions keep working; to find them: `grep -rnE "fn (cmp|compare|cmp_int|cmp_str)\b|pad_start\(([0-9]+), \"(.)\"|else \{ (return )?assert\(false" --include='*.kio' .`.
- `pad_start`'s largest width is 2147483624, was 2147483647 (L39 review): a width between them, which could not be built anyway, is now the width error ("the width must be 0 to 2147483624") rather than out of memory; a script matching the old text: `grep -rn 2147483647 --include='*.sh' --include='*.py' .`.
- **`init` is an entry** (L36, H58): a function named `init` in the root file now runs once before `main` (under `--listen`, before the socket listens), so it must take capabilities only and return `Result<T, E>`, and its `Err` stops the program. A root `init` that was a plain helper is refused or, if it fits, runs once more at start: rename it (`setup`). A module's `init` is unaffected. Find them: `grep -rnE '^\s*(pub )?fn init\b' --include='*.kio' .`. `kio check`'s report shows its line first (`init : ..`), and `--base` diffs it. A `main` parameter that is not a capability, refused before, is now `init`'s value: the error's hint changed. The audit log of a program with `init` gains its lines (`"req":0`) and an `init` field on the start line.
- Non-test code can no longer call or name a function of `mod tests` (L40): "`tests::f` is in `mod tests`; only tests may use it". Move what `main` needs into another module: `grep -rn 'tests::' --include='*.kio' .`.
- Fuel falls where a container taken out of an enum payload or struct field is changed (P16, P17: it now changes in place when unique; 1,000 inserts through `let Json::Obj(m) = j else ..` 180.6 M to 2.9 M); other programs' fuel is unchanged. What fuel counts is unchanged.
- libs/ (LIB32, LIB34): APIs added, none removed; two messages change: a jsonschema type error names the value (`got string "abc"`), and config `parse_doc` places an inline table's key at its value, not at the `{`. A vendored copy is re-pinned with `kio deps pin`.

None breaking in the language but two: a root `fn init` and non-test code naming `mod tests` (above); a program using libs/csv or libs/datetime: the `priv` line above.

## 0.1.14

- A literal HTTP method passed to a helper is now on the caller's report line (P7c), so `--http-methods` checks it before the run starts, as a direct `api.send("PATCH", ..)` already was: a program that relied on a per-request `Denied` for such a call is refused at start (kio-web's http test builds the method at run time to keep testing the per-request refusal) (#432).
- `kio test`: a property is compiled once and each case decodes its inputs (LIB14): suites run several times faster, and each case's fuel in `--json`/`--verbose` grows by about 1.9k plus ~400 per non-scalar input. What fuel counts is unchanged (#411).
- Audit log strings (H54) write DEL, C1 (U+0080-009F), U+2028-202E and U+2066-2069 as `\uXXXX`, as they already did C0: every parsed value is unchanged; only the bytes of a line holding one of those characters change. A script that matches raw audit bytes rather than parsing JSON: `grep -rn 'audit' --include='*.sh' --include='*.py' .`.
- Startup (P13) reserves 512 B to 8.7 KB of the initial heap so its fuel no longer depends on the runtime's data layout: the empty program uses 6,109 fuel (was 6,352), other runs shift within 0.02%, and a program within one page (64 KB) of its `--memory` limit may now stop out of memory. What fuel and `--memory` count is unchanged; a run sized that tightly: raise `--memory` by 1 MB.
- **`Db` SQL cannot read the clock or randomness** (H49): `random()`, `randomblob()`, `CURRENT_TIME`, `CURRENT_DATE`, `CURRENT_TIMESTAMP`, a date function with no time value or `'now'`/`'subsec'` as one (`date('now')`, `strftime('%s')`, `unixepoch()`), and the `'localtime'`/`'utc'` modifiers are now `Err(DbErr::Invalid(..))`, in a statement or when a schema's DEFAULT, CHECK, trigger, view or generated column uses them (an existing database with `DEFAULT CURRENT_TIMESTAMP` refuses inserts that rely on the default). Read the time from a `Clock` grant and random values from an `Rng` and pass them as `?` parameters; give such a column its value explicitly. Date arithmetic on given values is unchanged. A table whose rowid reached 9223372036854775807, or a `CREATE TABLE .. AS` with five or more columns of one name, now gets the same rowids and names on every run. Find them: `grep -rniE 'random|current_(time|date)|now|localtime|utc' --include='*.kio' --include='*.sql' .`.
- **Properties draw different inputs** (LIB11): a generated `Str` now holds `\n`, `\r`, `\t` or `\0` at about one character in forty, so a seed generates different `Str` contents than 0.1.13 did (lengths and every other value are unchanged). A property that assumed printable text, such as one joining fields with `\n`, may now fail: strip or map control characters in the test, or fix the code if it should take them. A shrunk failure keeps only the control characters it needs. Find them: `grep -rln '#\[test\]' --include='*.kio' .`, then the properties with a `Str` in their parameters.
- **A property's default `Rng` draws per case** (LIB11): seeded from `--seed` and the case number, not `seed:1` in every case. A property asserting `seed:1`'s values now fails; example tests and `kio run --rng r=seed:N` keep their streams.
- **Warnings on stderr** (LIB16): `kio check`, `kio run` and `kio test` print `file:line:col: warning: ..` on stderr for a `Result` discarded as a statement (`save(d, x);`), and `--json` gains `warnings`. The exit code and stdout are unchanged; a script that treats any stderr output as failure, or captures `kio run`'s stderr: `grep -rnE 'kio (check|run|test).*2>' --exclude='*.kio' .`. Fix the program with `?`, `match`, or `let _ = ..;` to discard on purpose.
- What fuel is counted under (H40): `kio run --json`'s `used` and the audit log's `start` line gain `fuel_model` (1), `wasmtime` and `engine`; `kio review`'s Identity gains a `fuel model 1, wasmtime .., engine ..` line after `kio ..` (`identity.fuel_model`, `wasmtime`, `engine` in `--json`). Fuel is unchanged. Scripts that match the audit header or Identity lines by position or exactly: `grep -rnE 'event":"start|kio review' --include='*.sh' --include='*.py' .`. A bench/gate.py baseline without `fuel_model` is refused: `python3 bench/gate.py --update`.
- `kio test` runs tests, and a property's cases, on up to 16 threads when no grant in the grants file can carry state between runs (as `kio review` does since T7). Results and output are unchanged; `--json`'s `runtime_cache` hit and miss counts can vary from run to run.
- `kio check lib.kio` on a file with a `pub fn` and no `main` (LIB10) prints each `pub fn`'s report line and exits 0, where 0.1.13 refused it for having no `main`; `kio run` still needs `main`.
- A run refused at startup (a flag, grant, path or check error, a `--listen` address in use) creates no `--db`, `--kv`, `--log`, `--audit` or `--fuel-profile` file (H50); 0.1.13 could create them before refusing.
- `--log name=path:json` (H52) is a new opt-in suffix: one JSON value per line for JSON-lines readers. Plain `--log` lines are byte-for-byte unchanged.
- Fuel is lower for programs that declare an unused module (P11, about 6k less a run) and for short `replace`, `contains`, `find` and `Map.get` calls (P12); no action, but a fuel golden may need updating.

Breaking: the items in bold above.

## 0.1.13

- `--io` (H46): a `Dir.read` or `Kv.scan` refused before anything is read now charges 0, not up to 10 MB; a file that grows past the cap mid-read is charged the bytes read. A run near its `--io` limit can only get further. `--db` under a missing directory names it (`the directory nope does not exist`, hint `mkdir -p nope`): scripts matching `unable to open database file` change.
- `kio check` (P7b): `send_all` reports concrete verbs in more shapes (`send_all(build())`, `reqs[i]`, `xs.map(|p| HttpRequest {..})`, `filter`/`sort_by`/`reverse` on a followed list) instead of `*`. `--http-methods` startup refusals follow the report, so a program refused under `api=GET` because of `send_all *` may now start. `kio check --base` and `kio review` lines for such programs change from `*` to verbs.
- `--fuel-profile FILE` (P10) is a new flag on `kio run` and `kio test`.
- `Dir.create_dir(path)` (H43) is a new method: one directory, the parent must exist, any existing name is `Exists`. On a `:ro` grant it is refused as `write` is. A program adding it shows `~ out: Dir (+create_dir)` in `kio check --base` (no other method covers it).
- `kio review --json` gains fields (R1f): `tests.changed_detail`, `resources.rows[].unchanged_code`, `tests.mutants.unmutated_changed`, `identity.kio_deps`, `identity.unseen`, `identity.unseen_complete`; no field renamed or removed. A consumer that refuses unknown keys must allow these. The text page's Identity gains `old kio.deps ..`/`new kio.deps ..` and `new unseen PATH` lines: `grep -rn 'kio review' --include='*.sh' --include='*.py' .` for scripts that match Identity lines exactly.

None breaking.

## 0.1.12

- **`parse_iso_utc` accepts more** (L35): `2026-11-20T10:00:00Z` (no fraction), 1-9 fraction digits, and `+HH:MM`/`-HH:MM` offsets now give `Some` (UTC), where 0.1.11 gave `None`; a date an offset carries outside years 0000-9999 is `None`. A program that relied on `None` to reject those forms: `grep -rn 'parse_iso_utc' --include='*.kio' .`.
- **`kio review` exit codes** (R1d): a base file missing from an existing directory is now a new entry (exit 3, every grant added), not exit 2; OLD's tests failing to set up is `not checked`, not exit 1. Scripts that treat 2 or 1 from review as "cannot review": `grep -rn 'kio review' --exclude='*.kio' .`.
- `--http-record` binds per test (T8): a grants file whose tests do not take the recorded `Http` now runs instead of being refused.
- `kio review --json`: mutant rows gain `did_not_check_in`, `authority` gains `command_line`; existing fields unchanged. Fuel unchanged.

Breaking: the items in bold above.

## 0.1.11

- Fuel is the same or lower on every program (C29: freeing a large value, up to 4% less); no action.

None breaking.

## 0.1.10

- **`kio review`'s page reads differently** (R1c): a caret line (unlabelled, `^` under the edited token) follows each generated survivor; Not checked grant lines lose their `(changed: f, g)` suffix, and each changed function is named once on its own line, `f, g: grant1, grant2 (changed)` (`(new entry)` for an `--entry` the base lacks); a Resources row whose test reaches no changed function ends `; unchanged code`. Scripts that parse the text page: `grep -rn 'kio review' --exclude='*.kio' .`; read `--json` instead, whose Not checked and Resources rows are unchanged (mutant rows gain `caret`).

Breaking: the items in bold above.

## 0.1.9

- **`kio check` refuses a literal write passed to `Db.query`** (L34): `db.query("INSERT ..")` (also `UPDATE`, `DELETE`, `REPLACE`, `CREATE`, `DROP`, `ALTER`, and `WITH .. INSERT|UPDATE|DELETE|REPLACE`) is a check error at the SQL, "`query` only reads; this statement writes". Such a call has been refused at run time since 0.1.6; it now fails before running. Find them: `grep -rnE 'query\([[:space:]]*"[[:space:]]*(INSERT|UPDATE|DELETE|REPLACE|CREATE|DROP|ALTER|WITH)' --include='*.kio' .` (misses SQL split over lines or held in a variable, which the host still refuses at run time). Fix: `exec`, or `exec_rows` for `RETURNING`.
- Fuel is back to 0.1.7's on most programs (C27): 0.1 to 1.1% less than 0.1.8; no action.

Breaking: the items in bold above.

## 0.1.8

- Programs that do not call the new built-ins use 0.1 to 1.1% more fuel (a larger runtime). A test or a `--listen` request within 1% of its `--fuel` may stop: `grep -rn -- '--fuel' .` lists where a limit is set. The next release wins it back (C27).

None breaking.

## 0.1.7

- **`kio check --base` and `kio review` exit 3 when a function gains a `main` grant it did not hold** (capability groups), printed under `derived  grants unchanged; capability binding changed` as `~ f: d from y (was x)`. A change that swaps same-typed grants between functions exited 0 on 0.1.6. Scripts and CI that read the exit code: `grep -rnE 'kio (check|review)' --exclude='*.kio' .`. Fix: none needed if 3 already means "a person looks"; otherwise read the binding lines.

Breaking: the items in bold above.

## 0.1.6

- **`Db.query` only reads.** A statement that writes (`INSERT`, `UPDATE`, `DELETE`, `REPLACE`, `CREATE`, ..., `RETURNING` included) is `Err(DbErr::Denied)`. An app's own error handling can hide it (a 500 or a 404 where the write was); the audit log has it as `"method":"query"`, `"result":"denied"` and the hint "`query` only reads: use `exec` or `exec_rows`". Find the calls:

  ```
  grep -rniE 'query\([[:space:]]*"[[:space:]]*(INSERT|UPDATE|DELETE|REPLACE|CREATE|DROP|ALTER)' --include='*.kio' .
  grep -rni 'RETURNING' --include='*.kio' .
  ```

  SQL held in a variable or a `query(` split over lines is missed: `grep -rn '\.query(' --include='*.kio' .` lists every call to read. Fix: `exec` for a write without rows, `exec_rows` for `INSERT .. RETURNING`, `transaction_rows` for a read after a write in one transaction.

- **`HttpErr::Unreachable`.** A refused or reset connection, a name that does not resolve or a TLS failure was `Err(Denied)` and is now `Err(Unreachable)`. A `match` on `HttpErr` without `_` stops checking ("missing `Err(HttpErr::Unreachable)`"). One with `_` checks, and those failures move silently from the `Denied` arm to `_`: different text, retries or status codes, which no compile error shows. Find each arm that handled them:

  ```
  grep -rn 'HttpErr::Denied\|Denied =>' --include='*.kio' .
  ```

  Fix: an `Unreachable` arm wherever `Denied` meant "the peer is down" (a retry helps); `Denied` now means only the grant refused the request (a retry never helps). A fake host file answers `unreachable` to test it ([guide](guide.md#a-fake-host)).

Breaking: the items in bold above.
