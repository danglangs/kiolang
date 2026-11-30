# uuid

RFC 9562 UUIDs: v4 (random) and v7 (time-ordered), parse, format, compare, nil and max. One file, `uuid.kio`.

## Authority

Only what you pass ([authority.txt](authority.txt)): `v4` draws 16 bytes from your `Rng`; `v7` and `next_v7` read your `Clock` once and draw 10 bytes. Everything else is pure, including `v4_from`, `v7_from` and `next_v7_at`, which take the time and random bytes as values for tests and replay.

Grant the OS's randomness (`--rng rng`) for ids anyone outside may see: under `--rng rng=seed:N` every id is predictable to whoever knows the seed.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
uuid  ../libs/uuid/uuid.kio
```

```
mod uuid;

fn main(clock: Clock, rng: Rng) -> Str {
  uuid::to_str(uuid::v7(clock, rng))
}
```

[examples/ids.kio](examples/ids.kio) issues a batch of v7 ids that sort by creation within one millisecond, and a v4 token:

```
$ cd examples && kio run ids.kio --clock clock=fixed:2026-11-29T12:00:00Z --rng rng=seed:7
main          : clock now_ms, rng bytes
...
token cec5fdef-3742-4c03-99fc-116ba7fa2ee5
01a2272d-2600-719e-a3b9-65429844e496
01a2272d-2600-719e-a3b9-65429844e497
01a2272d-2600-719e-a3b9-65429844e498
```

## API

| Item | Meaning |
|---|---|
| `struct Uuid { bytes: Bytes }` | 16 bytes, big-endian; build it with the functions here (a literal is not checked) |
| `nil()`, `max()` | all zero bits, all one bits |
| `v4(rng: Rng)` | 122 random bits, version 4 |
| `v7(clock: Clock, rng: Rng)` | `clock.now_ms()` as the 48-bit timestamp (clamped to 0..2^48), 74 random bits, version 7 |
| `next_v7(prev, clock, rng)` | a v7 strictly greater than `prev` (RFC 9562 6.2, method 2): a fresh `v7` once the clock is past `prev`'s millisecond (or when `prev` is not a v7); otherwise `prev` plus 1 in its random bits, carrying into the next millisecond. Thread it through a batch to get ids in creation order |
| `v4_from(random)`, `v7_from(ms, random)`, `next_v7_at(prev, ms, random)` | the same from values: 16 random bytes; `ms` in 0..2^48 (`MAX_MS`) and 10 bytes laid over bytes 6-15; `None` otherwise. Version and variant bits are overwritten |
| `version(u) -> Int`, `variant(u) -> Variant` | byte 6's high nibble; `Ncs`, `Rfc`, `Microsoft`, `Future` from byte 8 |
| `unix_ms(u) -> Option<Int>` | a v7's timestamp, `None` for another version |
| `from_bytes(b) -> Option<Uuid>` | 16 bytes, any version |
| `to_str(u)`, `urn(u)` | `919108f7-52d1-4320-9bac-f847db4148a8`, `urn:uuid:919108f7-..` |
| `parse(s) -> Result<Uuid, UuidErr>` | the 36-character form, either case, optionally after `urn:uuid:` (any case) |
| `compare(a, b) -> Int`, `less(a, b)` | -1/0/1 by unsigned bytes, the order of `to_str`; v7s by time. `ids.sort_by(uuid::less)`. `==` is equality |
| `struct UuidErr { at, msg }`, `err_text(e)` | byte offset in the input; `"<msg> (at byte N)"` |

`parse` is strict: hex digits and hyphens at 8, 13, 18 and 23 only. Its errors:

```
expected a hex digit (at byte 6)
misplaced `-`: expected 8-4-4-4-12 hex digits, as 01234567-89ab-cdef-0123-456789abcdef (at byte 7)
32 hex digits without hyphens: write them 8-4-4-4-12 (at byte 8)
braces are not part of a UUID: drop `{` and `}` (at byte 0)
unexpected text after the UUID (at byte 36)
```

v7 within one millisecond: `v7` alone gives random order among ids of the same millisecond (a fixed clock gives only those). `next_v7` orders them, but each `--listen` request is a fresh sandbox, so ordering across requests holds only by the clock's millisecond. `next_v7`'s increment by 1 makes the next id of a batch guessable from the last; use `v4` where an id must not be guessed.

## Cost

About 1,300 fuel a `v4`, 2,300 a `v7`, 6,200 a `next_v7`, 4,800 a `to_str` and 8,300 a `parse`.

## Tests

`kio test tests.kio`: 14 tests, 5 of them properties. RFC 9562 appendix vectors (versions 1, 3, 4, 5, 6, 7, 8; the v7 rebuilt from its timestamp and random bits, the v4 from its random bits), nil and max, every parse error with its offset, the carry in `next_v7_at`; properties: `parse` inverts `to_str`, its uppercase and `urn`; `v4_from`/`v7_from` set version and variant and keep every other bit; `unix_ms` inverts `v7_from`; an earlier millisecond sorts first whatever the random bits; `compare` agrees with text order; `next_v7_at` is strictly greater.
