# Requirement: a failed job's next state (TR1)

Written before either implementation; both were written from this text alone.

A job queue has settings:

- `max_attempts`: at least 1.
- `base_ms`: the first retry delay, at least 0.
- `max_backoff_ms`: the cap on any delay, at least `base_ms` and below 2^62.

After attempt number `attempts` (at least 1; the attempt that just failed is counted) fails at time
`now` (milliseconds, at least 0 and below 2^62), the queue computes:

1. `backoff(attempts)`: `base_ms * 2^(attempts - 1)`, capped at `max_backoff_ms`. So
   `backoff(1) = base_ms`, and `backoff(n + 1) = min(2 * backoff(n), max_backoff_ms)`. It is never
   above `max_backoff_ms` and never below `base_ms`. It must not overflow for any `attempts`
   (including very large ones).
2. `after_failure(attempts, now)`: the job's next state and next attempt time.
   - The state is `Dead` exactly when `attempts >= max_attempts`, otherwise `Retry`.
   - The next attempt time is `now + backoff(attempts)`, so it lies in `[now, now + max_backoff_ms]`.

Pure: no clock, no storage, no randomness. Invalid settings or inputs are the caller's error.

## Change R1 (applied after the first version)

Add `min_delay_ms` to the settings (at least 0, at most `max_backoff_ms`): no delay is below it.
`backoff(attempts)` becomes `max(min_delay_ms, min(base_ms * 2^(attempts - 1), max_backoff_ms))`,
so the next attempt time lies in `[now + min_delay_ms, now + max_backoff_ms]`. No jitter.
