# ratelimit

Rate limits per key for `--listen` handlers: a token bucket (a burst, then a steady rate) or a fixed window (so many per minute), state in a `Kv` you pass, time from a `Clock` you pass. One file, `ratelimit.kio`.

## Authority

Only what you pass ([authority.txt](authority.txt)): `allow` and `allow_or_refuse` read the `Clock` once and calls `get` and `swap` on the `Kv`; `sweep` calls `scan` and `swap`. `step`, the decision itself, is pure, so the arithmetic is tested without a store.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
ratelimit  ../libs/ratelimit/ratelimit.kio
```

```
mod ratelimit;

fn main(req: Incoming, res: Outgoing, hits: Kv, clock: Clock) -> Result<(), WebErr> {
  let l = ratelimit::token_bucket(5, 1, 1000);          // 5 at once, then 1 a second
  let key = req.header("x-api-key").unwrap_or("-");
  match ratelimit::allow(hits, clock, l, key) {
    Ok(d) => if d.ok { res.send(200, [], [], "ok".to_bytes()) }
             else { res.send(429, ["retry-after"], [ratelimit::retry_after_secs(d).to_str()], "".to_bytes()) },
    Err(e) => res.send(503, [], [], ratelimit::err_to_str(e).to_bytes()),
  }
}
```

[examples/server.kio](examples/server.kio) is that handler with a stricter bucket per client address for callers without a key, and tests:

```
$ cd examples && kio run server.kio --listen 127.0.0.1:8080 --kv hits=:memory: --clock clock
main             : req header_names header_values peer, res send, hits get swap, clock now_ms
handle           : hits get swap, clock now_ms
ratelimit::allow : kv get swap, clock now_ms
...
listening on http://127.0.0.1:8080
```

Six `curl -i -H 'x-api-key: k1'` in a row: five `200` with `x-ratelimit-remaining` 4 to 0, then `429` with `retry-after: 1`.

A key from what the request says (an API key, a verified token, a user id) must be verified before limiting by it, or a caller picks a fresh bucket per request. Without one, key by the client's address: `ratelimit::peer_key(req.peer())`, the socket's IP as the host saw it (an IPv6 client by its /64, since one host may send from any address of it). Behind a proxy `req.peer()` is the proxy's address, the same for every client: key by `X-Forwarded-For` only when your own proxy sets it.

## API

| Item | Meaning |
|---|---|
| `token_bucket(burst, rate, per_ms) -> Limit` | holds `burst` tokens; `rate` come back every `per_ms`, continuously (GCRA); a call takes one |
| `fixed_window(limit, window_ms) -> Limit` | `limit` calls per window `[k*window_ms, (k+1)*window_ms)` of Unix time; up to `2*limit` can pass around a window's edge |
| `with_prefix(l, prefix)` | the Kv keys are `prefix + key`; `PREFIX` (`"ratelimit:"`) by default. Give each limit of a program its own |
| `check(l) -> Option<Str>` | why `l` is refused: `burst` and `rate` 1 to 1,000,000, `per_ms` 1 ms to 365 days, a non-empty prefix |
| `allow(kv, clock, l, key) -> Result<Decision, RlErr>` | the decision for one call now; stored when allowed, nothing written when refused |
| `Decision { ok, retry_after_ms, remaining }` | `retry_after_ms`: 0 when `ok`, else exactly how long until the same call is allowed (1 ms earlier it is still refused); `remaining`: calls still allowed at this instant |
| `allow_or_refuse(kv, clock, l, key) -> Result<Decision, RlErr>` | `allow` with `Busy` turned into a refusal: `Decision { ok: false, retry_after_ms: 1000, remaining: 0 }`; a store error or an invalid limit is still `Err` |
| `refuse_busy(r) -> Result<Decision, RlErr>` | the mapping alone: `Err(Busy)` becomes that refusal, everything else is returned as it is |
| `retry_after_secs(d)` | `retry_after_ms` rounded up to seconds, for `retry-after` |
| `peer_key(peer) -> Str` | the key for a client address from `req.peer()`: IPv4 as it is, IPv6 its /64 network (`2001:db8:1:2::/64`; groups lowercase without leading zeros, none compressed); other text as it is |
| `step(l, state: Option<Bytes>, now_ms) -> Result<Step, RlErr>` | the pure decision: `Step { d, state }`, `state` what to store (`None`: nothing) |
| `sweep(kv, clock, l) -> Result<Int, RlErr>` | deletes the entries under `l.prefix` that are idle (a bucket full again, a past window); how many |
| `RlErr`: `Kv(KvErr)`, `Invalid(Str)`, `Busy`; `err_to_str(e)` | a store error (a key over 1,024 bytes with its prefix is `Kv(TooLarge)`, a full store `Kv(Full)`); a refused limit or a clock before 1970; 8 lost `swap`s in a row ([Contention](#contention)) |

State per key is one short text value: a bucket's theoretical arrival time (in ms times `rate`), a window's `"<window>:<count>"`. A value that does not read as one is treated as no state and replaced.

## Races and processes

Within one store every decision is atomic per key: `allow` reads, decides and `swap`s, and re-reads when another request changed the key in between, so concurrent requests of one `--listen` server never let more through than the limit. A `Kv` file is held by one kio process at a time, and `:memory:` is per process, so N server processes enforce N separate limits: divide the limit by N, or put the limit in the one process that faces clients.

The store keeps one entry per key ever seen. `--kv-mb` caps it (a full store makes `allow` an error: the example answers 503 rather than letting traffic through); run `sweep` now and then (a separate job on the same file, or a request to an admin route) to drop idle entries.

## Contention

`allow` reads a key, decides and `swap`s; when another request changed the key in between, the `swap` fails and `allow` reads again. After 8 lost `swap`s in a row it gives `Err(Busy)`. That happens only when very many requests hit one key at once: 64 to 128 clients behind one address, keyed by `peer_key(req.peer())`, made 14 to 25 of about 2,100 requests `Busy` in the A1 load test. It is not a fault of the store.

A key that hot is over its limit in practice, so answer it as a refusal: 429 with `retry-after: 1`, not a 5xx (a 503 says the service is broken, and a client or proxy may retry at once or count it against health). `allow_or_refuse` does that: `Busy` becomes `Decision { ok: false, retry_after_ms: 1000, remaining: 0 }`. The wait is a fixed second, not exact as a plain refusal's (`remaining` is 0, as for any refusal). Nothing was written for the lost call, so a refused call never uses up a token. Store errors (`Kv`) and invalid limits stay `Err`: those are 503s.

```
match ratelimit::allow_or_refuse(hits, clock, l, key) {
  Ok(d) => if d.ok { handle() } else { res.send(429, ["retry-after"], [ratelimit::retry_after_secs(d).to_str()], "".to_bytes()) },
  Err(e) => res.send(503, [], [], ratelimit::err_to_str(e).to_bytes()),
}
```

`allow` keeps returning `Busy` for a caller that wants to decide (fail open, say).

## Cost

`allow` about 6,400 fuel when it allows (8,300 for a fixed window), 3,900 when it refuses; `step` about 3,000. `sweep` about 5,000 an entry, so one `--listen` request (10M fuel) sweeps about 2,000.

## Tests

`kio test tests.kio --grants tests.grants`: 19 tests, 4 of them properties on `step`. Exact decisions under kio test's fixed clock moved by `sleep_ms`: burst then refill, rates above one per period with waits rounded up, window edges, a refusal writing nothing, prefixes and keys apart, unreadable state, lost `swap`s through stores that lose them (tests.grants' `--kv lossy=contended:2` and `busy=contended:100`): a lost one tried again, 8 lost in a row `Busy`, and `allow_or_refuse`'s refusal; `refuse_busy` directly, and the other results passing through, every `check` message and error, `sweep` (and its paging past 1,000). Properties: `retry_after_ms` is exact; a bucket never allows more than `burst + span*rate/per_ms` in any span; a window never more than `limit`; `remaining` is the number of calls that then pass at the same instant. `peer_key` on IPv4, IPv6 in every `::` position and case, and text that is not an address; [mutants](mutants) (19, two of them on contention) cover it.

`peer_key("")` is `""`: where there is no socket (an embedder's `Kio::run_web`) every caller shares one bucket. `peer_key` normalizes only what `peer()` returns; text taken from a header is not trusted and is normalized only if it is plain IPv6 (`2001:DB8::1` and `2001:db8:0:0:0:0:0:1` agree; `::ffff:1.2.3.4` does not equal `1.2.3.4`).
