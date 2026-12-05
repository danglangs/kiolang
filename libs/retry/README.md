# retry

Exponential backoff with jitter, a try limit and a deadline, over the `Clock` and `Rng` you pass in. Under `--clock c=fixed:..` and `--rng r=seed:N` (and in `kio test`) the schedule is exact and no wall time passes.

## Use

`kio.deps` beside your program (then `kio deps pin app.kio` writes the hash):

```
retry  path/to/libs/retry/retry.kio
```

`attempt` runs your call, a closure or a named function that takes the `Http`, until it succeeds or the policy stops; you pass the `Http` beside it, and your line, not retry's, says what the call does (`fetch : api send GET`):

```rust
mod retry;

pub fn fetch(api: Http, path: Str, clock: Clock, rng: Rng) -> Result<Str, Str> {
  retry::attempt(|a| {
    let r = a.send("GET", path, [], "".to_bytes(), 2000)?;
    if r.status >= 200 && r.status < 300 { Ok(r.body.try_to_str().unwrap_or("")) } else { Err(HttpErr::Status(r.status)) }
  }, api, retry::policy(), clock, rng)
}
```

A caller that wants the state between tries (a per-try timeout cut to the deadline, its own error type or predicate) makes each try itself and asks `retry::failed` what comes next:

```rust
  let p = retry::policy();
  let mut st = retry::start(clock);
  loop {
    let err = match api.send("GET", path, [], "".to_bytes(), retry::timeout_ms(p, st, 2000, clock)) {
      Ok(r) => if r.status >= 200 && r.status < 300 { return Ok(r.body.try_to_str().unwrap_or("")); }
               else { HttpErr::Status(r.status) },
      Err(e) => e,
    };
    match retry::failed(p, st, err, retry::retryable_http, clock, rng) {
      retry::Next::Retry(next) => st = next,
      retry::Next::Stop(why, last) => return Err(err.to_str() + " after " + last.tries.to_str() + " tries (" + retry::reason_str(why) + ")"),
    }
  }
```

### Retrying many calls at once

To send many calls together (`send_all`, or httpjson's `get_text_all`) and retry the failures in rounds, ask `retry::decide` instead: `failed`'s answer from one clock reading, with nothing slept. Each call keeps its own `State`; after a round, every failure gets `decide(p, st, err, pred, now, rng)` with the same `now = clock.now_ms()`, the ones that `Retry` go in the next round, and the round sleeps the largest `last_wait_ms` once:

```rust
  let now = clock.now_ms();
  let mut wait = 0;
  for i in 0..failures.len() {
    match retry::decide(p, states[i], failures[i], retry::retryable_http, now, rng) {
      retry::Next::Retry(next) => { states[i] = next; wait = wait.max(next.last_wait_ms); },
      retry::Next::Stop(why, last) => done(i, why, last),   // call i stops here
    }
  }
  retry::sleep(clock, wait);
```

`decide` draws from `rng` exactly as `failed` does (`failed` is `decide` at `clock.now_ms()`, then the sleep), so a seeded schedule is the same either way. A call waits as long as the slowest wait of its round, never less than its own.

[examples/fetch.kio](examples/fetch.kio) is both forms with tests against a fake host (`cd examples && kio test fetch.kio --grants test.grants`).

## API

| Item | Meaning |
|---|---|
| `Policy { attempts, base_ms, factor, max_ms, jitter, deadline_ms }` | at most `attempts` tries (the first counts); the wait before retry `n` is `base_ms * factor^(n-1)`, at most `max_ms` and `MAX_WAIT_MS` (one day); every try starts before `start + deadline_ms` (0: no deadline) |
| `Jitter::None`, `Full`, `Equal` | the wait `w` as is; uniform in `0..=w`; uniform in `w/2..=w` |
| `policy() -> Policy` | 5 tries, 100 ms doubling to 10 s, `Full`, 30 s deadline |
| `check(Policy) -> Option<Str>` | `None`, or which field is out of range |
| `start(Clock) -> State` | before the first try; `State { tries, started_ms, waited_ms, last_wait_ms }` |
| `attempt<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http, Policy, Clock, Rng) -> Result<T, Str>` | runs `op(api)` until it succeeds or the policy stops (`retryable_http` decides, the backoff is slept on the clock); then the last error as text: `timed out after 5 tries, 1255 ms waiting (out of tries)` |
| `failed<E>(Policy, State, E, fn(E) -> Bool, Clock, Rng) -> Next` | after a failed try: `Stop(Fatal, st)` if the predicate says no, `Stop(Exhausted, st)` after `attempts` tries, `Stop(Deadline, st)` if the next try would start at or past the deadline (nothing slept); else sleeps the jittered wait and returns `Retry(next)` |
| `decide<E>(Policy, State, E, fn(E) -> Bool, now_ms: Int, Rng) -> Next` | `failed`'s answer at `now_ms` without the sleep: on `Retry(next)` the caller sleeps `next.last_wait_ms` (a round, its largest once); the same draws from `rng` as `failed` |
| `retryable_http(HttpErr) -> Bool` | `Unreachable`, `Timeout`, `Status` 408, 429, 500, 502, 503, 504 |
| `retryable_status(Int) -> Bool` | the same statuses, for a `send` response |
| `timeout_ms(Policy, State, Int, Clock) -> Int` | a per-try timeout (0: Http's 10 s) cut to the time left before the deadline, at least 1 |
| `remaining_ms(Policy, State, Clock) -> Option<Int>` | time left before the deadline |
| `backoff(Policy, Int) -> Int`, `delay(Policy, Int, Rng) -> Int` | retry `n`'s wait before and after jitter (overflow-safe) |
| `schedule(Policy, Rng) -> List<Int>` | the waits of a run that fails every try |
| `sleep(Clock, Int)` | sleeps any length, in the 60 s steps `Clock.sleep_ms` accepts |
| `reason_str(Reason) -> Str` | `not retryable`, `out of tries`, `deadline` |

Not done: `Retry-After`, a `Float` factor, a budget shared across calls (a `Kv` counter is the caller's).

## Authority

retry takes capabilities only as parameters and reaches nothing else: no `Dir`, `Kv` or `Log`, and on the `Http` given to `attempt` nothing of its own: `api via op` says it hands the `Http` to the function it is given and calls nothing on it itself; the caller's line names the method. What it can call, from `kio check retry.kio` (authority.txt):

```
attempt          : api via op, clock now_ms sleep_ms, rng int
decide           : rng int
delay            : rng int
failed           : clock now_ms sleep_ms, rng int
remaining_ms     : clock now_ms
schedule         : rng int
sleep            : clock sleep_ms
start            : clock now_ms
timeout_ms       : clock now_ms
```

`backoff`, `check`, `policy`, `retryable_http`, `retryable_status` and `reason_str` use no capability. A program using retry needs `--clock` and `--rng` grants; a `sleep_ms` never outlasts the run's `--timeout`.

## Tests

`kio test tests.kio`: 19 tests (3 properties), with the clock fixed at 2026-01-01 and `seed:1`. The schedule with `base_ms: 100, factor: 2, max_ms: 1000`:

| Retry | Backoff | Full jitter, seed 1 | Equal jitter, seed 1 |
|---|---|---|---|
| 1 | 100 | 69 | 55 |
| 2 | 200 | 120 | 166 |
| 3 | 400 | 322 | 241 |
| 4 | 800 | 744 | 555 |
| 5 | 1000 | 809 | 507 |

So a call that succeeds on the fourth try starts its tries at +0, +69, +189 and +511 ms; with no jitter and 6 tries an always-failing call tries at +0, +100, +300, +700, +1500, +2500; with a 1000 ms deadline it stops after the try at +700 without sleeping. The seeded values pin kio's `seed:1` stream: if kio changes it, those two columns change. `decide` gives each reason at the edges, draws seed 1's waits in order, and agrees with `failed` on every generated policy, state, predicate and seed (a property: the same `Next`, the same draws left, `failed`'s clock moved by exactly `last_wait_ms`). [mutants](mutants): `decide`'s deadline without the wait, its `waited_ms` not added, `failed` not sleeping, each killed. Mutations checked by hand (deadline `>=` to `>`, half the sleep, one try too many, jitter range off by one, sleep step past 60 s, no fatal check, no minimum timeout, 408 dropped): each fails a test.
