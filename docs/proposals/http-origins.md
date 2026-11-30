# An `Http` grant over several origins

Proposal only; grant semantics and the caps.wit comment are the maintainer's. Context: A5 #13 (a5-findings.md:30, a feed
list of URLs) and LIB31 #127 (libs/FRICTION.md:135, high): an `Http` grant is one origin and `main`'s parameters are fixed
in code, so kio-web's monitor checks every target as a path on the one host granted as `target`, and monitoring N hosts
means N `Http` parameters written into checker.kio. Today (design.md "Http", open_questions #21, #157, #158): the host
builds every URL from the granted origin and the program's path; anything but a path is `Denied`; a redirect stays within
the origin; DNS is pinned per origin per run; `--http-methods` and `--http-header` are per grant.

**Guiding constraint: explicit bounded origin sets.** The operator names every origin the grant reaches, in the grants
file, before the run; the program chooses among them per request; the host checks each request, hop and lookup against
the set; the audit header lists the set and each line the origin used. A pattern (`*.example`) is not a set and is not
proposed: the authority report could not list what is reachable, a subdomain anyone registers would be inside the grant,
and no DNS pin can be made for a name not yet seen.

## Options

**A. A list in the flag.** `--http target=a.example,b.example` (comma-separated, each part what `--http` accepts today;
`http://` per origin under today's rules). The program names the origin as a URL in `path`:

```
# checker.grants
--http target=a.example,b.example,http://127.0.0.1:9000
```
```
let r = target.get("https://a.example/health")?;         // in the set: sent
let r = target.get("https://c.example/health")?;         // Err(Denied), nothing sent, audited denied
let r = target.get("/health")?;                          // a path on a set of two: Err(Denied) (which host?)
```

**B. A list file.** `--http target=list:targets.origins`, one origin per line, `#` comments, read once at start under the
grants file's refusals (open_questions #191: not inside a writable `--dir`, no other hard links, not a `--log`, store or
`--audit` file). The program side is A's.

```
# targets.origins: every host the monitor may reach
a.example
b.example
```

**C. Origin as an argument.** `get(origin, path)` or an `origin` field on `HttpRequest`, checked against the set. The
program side is explicit; caps.wit changes shape (`get`, `send`, `send-all`, `http-request`), the fake file format and
`--http-record` change, and every existing program and library (libs/httpjson) changes or gets a second method set.

**D. No host change: one grant per target.** The operator generates `--http t1=a.example --http t2=b.example` and a
`main(t1: Http, t2: Http, ..)` to match. The code is regenerated on every config change, the authority diff shows a new
grant per target, and a library (`httpjson::get(api: Http, ..)`) cannot take "the grant for this target" from a list,
since capabilities are not values (design.md "Open questions").

| | A: flag list | B: list file | C: argument | D: a grant per target |
|---|---|---|---|---|
| Host change | parse a list; `Origin` holds a set; URL in `path` resolved against it | A plus a file reader under the grants file's rules | A's set plus new functions | none |
| caps.wit | comment only (`resource http`: "one host" to "one or more origins") | same | `get`, `send`, `send-all`, `http-request` change | none |
| Programs today | unchanged: a path on a one-origin grant works as now | unchanged | every caller changes, or two method sets | N parameters, regenerated |
| What the reviewer reads | the grants file line: every origin on it | a second file in the diff, one origin per line | as A or B | N grant lines, N parameters |
| Scales to | tens of origins on one line | hundreds | as the set's form | a few |
| Accidental widening | none: a repeated `--http target=` stays refused (open_questions #190) | none | none | none |

## The grant, under A (or B)

| Question | Recommendation | Reason |
|---|---|---|
| Selecting the origin | A URL in `path` (`https://host[:port]/path`) whose scheme, host and port equal one origin of the set; a bare path is allowed only when the set has one origin (today's programs). A URL on a one-origin grant is allowed too (the host it names is the grant's) | no caps.wit shape change; libs/httpjson passes the string through unchanged; a URL outside the set is `Denied` as it is today |
| The set's bounds | 1 to 256 origins, each once (a repeat is refused at startup, "`b.example` is listed twice"); each parsed by `Origin::parse` as today | every list in kio is bounded; 256 covers a monitor and stays one reviewable line |
| `--http-methods name=` | one list for the set, as today | per-origin methods are two grants; a target set has one job |
| `--http-header name=` | refused at startup on a set of more than one origin: "`--http-header target` on 3 origins would send the key to each; grant the origin that needs it by itself" | the threat model (design.md "Http": an echoing origin hands the key over) multiplies by the set's size; no app needs it yet; a two-way door |
| Redirects | GET and HEAD, each hop rechecked against the set (not the request's origin), so `a.example` to `b.example` is followed when both are granted and to `c.example` is `Denied`; `MAX_REDIRECTS` and the `--calls` reservation per hop unchanged (#195) | a hop is allowed exactly where a request would be; the program could request `b.example` itself |
| DNS pinning | per origin per run: the pin in `Origin` becomes one per origin, at most one lookup per origin per run (#158's rule per origin); a failed lookup pins that origin empty for the run | a run over 30 targets makes 30 lookups, bounded by the set, never by request input |
| Authority report | the code's half is unchanged: `main : target get`, `probe : target send GET`; the checker cannot see which origin a runtime string names | the report describes what the code does with the grant; which origins the grant is, is the grants file's half (guide.md "Grants file": "both halves of the authority") |
| `kio check --grants`, the review page | the grant's line lists every origin: `target: Http https://a.example:443, https://b.example:443 (GET)`; a literal URL in the code whose origin is not in the set is refused at startup and by `kio check --grants`, as a literal method the grant lacks is (guide.md "Http") | a typo in a constant URL is caught before a request; a computed URL is checked per request, as `send *` is |
| `kio check --base` | unchanged: adding an origin to the grants file is not a code change, as changing the one host is not today | the grants file's diff shows it (A5 #7, R1d.7 makes that diff legible) |
| Audit | the header's grant `target` lists every origin: `"https://a.example:443 https://b.example:443 methods=GET,POST"`; each call line's `arg` is already the full URL sent, so it names the origin; a hop to another origin shows in `redirects` and the final URL as today | a reviewer sees which origin each request reached |
| Fakes in `kio test` | an entry's request line is `METHOD /path` (answers that path on any origin) or `METHOD https://host[:port]/path` (one origin); the fake answers whichever matches, bare paths first; `--http-record` writes the request line as the program gave it | a monitor test tells `a.example/health` from `b.example/health`; a fake stands in for whatever set the real grants file names, so a URL outside the set is unmatched, not `Denied`, as today no entry is `Denied` |
| `--io`, `--calls`, workers, limits | unchanged: a request is a request whatever its origin | |

Errors: `--http target=a.example,,b.example`: "empty origin at position 2"; `--http target=a.example,a.example`: "`a.example` is listed twice"; a 257th: "at most 256 origins; split the grant". Runtime: a bare path on a set is `Err(Denied)` and the audit line's `arg` is the path as given, so the operator sees why; the guide's `Http` section says "on a set, name the origin".

## Recommendation

**A now; B not yet; C and D no.** A is the smallest change that meets the constraint: the operator's one line names every
origin, every existing program and library works unchanged, caps.wit keeps its shape, and the audit already records the
URL sent. B waits for an app with more origins than one line holds comfortably (log it as an open question when A lands;
its reader is the grants file's). C buys an explicit argument at the price of every caller and the fake format. D is what
the monitor does today, and why it checks one host.

Task: a guest-host-todo entry (H57) for the host and `kio check --grants`; a T-task for the fake's URL entries; kio-web
LIB31 follow-up: conf/monitor.toml targets become URLs, checker.grants lists the hosts, FRICTION #127 closed.

## Done when

- host/tests/http_verbs.rs (beside the one-host tests): two local servers granted as one set: a URL on each is sent and
  answered; a third origin is `Denied` with nothing sent (the servers' logs) and audited `denied`; a bare path on the set
  is `Denied`, on a one-origin grant sent, and a URL on a one-origin grant sent; a repeated origin, an empty one and 257
  are refused at startup with the messages above; a redirect from the first server to the second is followed (one
  `redirects`), to a third origin `Denied`.
- host/tests/http_workers.rs: `lookups` is at most one per origin per run over `send_all` across both origins (the DNS
  pin pattern of H19); `--http-methods` applies to both origins; host/tests/http_header.rs: `--http-header` on the set is
  refused at startup, on a one-origin grant works as today.
- host/tests/audit.rs: the `start` line's grant `target` lists both origins; each call's `arg` is the URL sent.
- host/tests/grants_file.rs: `kio check --grants` lists every origin on the grant's line; a literal
  `target.get("https://c.example/x")` outside the set is refused with the message naming the set, by `kio check --grants`
  and `kio run` at startup.
- host/tests/kio_test.rs: a fake with `GET https://a.example/health` and `GET /health` entries answers each; `--http-record`
  keeps the request line as given.
- host/tests/differential.rs: interpreter and compiled agree on every outcome above.
- kio-web monitor: targets as URLs on two `target.py` ports granted as `--http target=http://127.0.0.1:P1,http://127.0.0.1:P2`;
  test.sh shows both checked and a third port `Denied`; README "One host" and FRICTION #127 closed.
- Docs: caps.wit's `resource http` comment; guide.md "Grants" row and "Http"; design.md "Http"; open_questions: the
  `--http-header` refusal, redirects across the set, the 256 cap, B deferred.

## Open for the maintainer

1. The origin in `path` as a URL (recommended: no caps.wit shape change) or as an argument (C).
2. `--http-header` on a set: refused (recommended) or allowed with the header sent to every origin.
3. A redirect to another origin of the set: followed (recommended) or `Denied` as off-origin today.
4. The cap: 256 origins (recommended), or B's list file at the same time.
