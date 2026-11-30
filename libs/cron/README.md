# cron

5-field cron expressions (lists, ranges, steps, names, `@daily` and the other macros), whether an instant matches, and the next and previous fire times, in UTC over Unix milliseconds. One file, `cron.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)). The library never reads the time: pass `now.now_ms()` from a `Clock` your `main` takes, so `--clock now=fixed:..` replays a run.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
cron  ../libs/cron/cron.kio
```

```
mod cron;

fn due(now: Clock, last_run: Int) -> Result<Bool, Str> {
  let c = cron::parse("*/15 9-17 * * MON-FRI").map_err(|e| cron::err_text(e))?;
  // Due when a fire time passed since the last run.
  Ok(cron::prev(c, now.now_ms() + 1).unwrap_or(0) > last_run)
}
```

[examples/schedule.kio](examples/schedule.kio) prints when a schedule last fired and fires next, formatting with [libs/datetime](../datetime):

```
$ cd examples && kio run schedule.kio --clock now=fixed:2026-11-27T17:50:00Z --value schedule='*/15 9-17 * * MON-FRI'
main : now now_ms, schedule get
...
Ok("now      2026-11-27T17:50:00Z Friday\nlast     2026-11-27T17:45:00Z Friday\nnext     2026-11-30T09:00:00Z Monday\nnext     2026-11-30T09:15:00Z Monday\nnext     2026-11-30T09:30:00Z Monday")
```

## API

| Item | Meaning |
|---|---|
| `parse(Str) -> Result<Cron, CronErr>` | below |
| `Cron { minutes, hours, days, months, weekdays, any_day, any_weekday }` | the allowed values of each field, ascending (weekdays 0-6, Sunday 0); `any_*` when that field starts with `*` |
| `CronErr { at, msg, hint }`, `err_text(e)` | `at` is the byte offset; `"<msg> (at byte N); <hint>"` |
| `matches(Cron, ms) -> Bool` | the minute holding `ms` matches (seconds and ms ignored) |
| `next(Cron, ms) -> Option<Int>` | the first minute start after `ms` that matches |
| `prev(Cron, ms) -> Option<Int>` | the last minute start before `ms` that matches |
| `upcoming(Cron, ms, n) -> List<Int>` | up to `n` fire times after `ms`, ascending |

`next` and `prev` are `None` only past the instants an `Int` of ms holds (years -292275055 to 292278994). They step by month and by allowed day, never minute by minute.

## Syntax

| Field | Values |
|---|---|
| minute | 0-59 |
| hour | 0-23 |
| day | 1-31 |
| month | 1-12 or `JAN`-`DEC` |
| weekday | 0-7 or `SUN`-`SAT` (0 and 7 are Sunday) |

Five fields split by spaces or tabs (the text may have leading and trailing whitespace). A field is a `,` list of items; an item is `*`, `N` or `A-B`, each with an optional `/S`; `A/S` runs from `A` to the field's maximum (`10/20` in minutes is 10, 30, 50). Names in any case, also as range ends (`MON-FRI`). Macros: `@yearly` and `@annually` (`0 0 1 1 *`), `@monthly` (`0 0 1 * *`), `@weekly` (`0 0 * * 0`), `@daily` and `@midnight` (`0 0 * * *`), `@hourly` (`0 * * * *`).

**The day rule** (Vixie cron, POSIX): when the day or the weekday field starts with `*`, a day must match both; when neither does, either. So `0 0 13 * FRI` fires every Friday and every 13th, `0 0 1-31 * FRI` every day, and `0 0 */1 * FRI` only on Fridays.

Refused, each at its byte with a hint: `L`, `W`, `#` and `?` (Quartz and other extensions; check the date in code instead), `@reboot` (not a time), another `@name`, 6 or 7 fields (no seconds or years), fewer than 5, a value out of range, a backwards range (`FRI-MON`; the hint splits it: `FRI-SAT,SUN-MON`), a step of 0 or one past the field's range (`*/60`), a name outside the month and weekday fields, an empty list item, and a schedule that can never fire because the day must match and no allowed month has that day (`0 0 30 2 *`, `0 0 31 4,6,9,11 *`).

## Depending on libs/datetime

cron's calendar is libs/datetime's: H. Hinnant's day algorithms, `days_in_month`, floored division. But a module cannot declare `mod datetime;` (only the root can), and a library that names `datetime::` without declaring it cannot be checked on its own (`kio check cron.kio`: "unknown module `datetime`"), so `libs/check.sh` could not produce its authority report ([FRICTION.md](../FRICTION.md) 94). cron.kio therefore carries those 45 lines itself, and the dependency moved to the tests: [kio.deps](kio.deps) beside tests.kio pins libs/datetime, and a property checks `matches` against a reference written with `datetime::from_unix_ms` and `datetime::weekday_of` over every `Int`; the vectors are written and printed with `datetime::parse` and `format_secs`. A program using cron needs only `cron` in its kio.deps; one that also formats dates (the example) lists both and declares both `mod`s in its root, since modules are flat.

## Tests

```
$ kio test tests.kio
18 passed, 0 failed
```

Vectors: every macro, lists, ranges, steps and names, Sunday as 0 and 7, month ends (31st skipping 30-day months and February), February 29th across 2096-2104 (2100 is not a leap year) and on a Sunday, the day rule both ways, seconds ignored, the `Int` bounds, every error's text and offset; properties over generated expressions and instants in 1900-2300: `next` is later, on a minute and a match, and nothing between it and now matches (by `prev(next) <= now` and a minute-by-minute scan of up to a day), `prev` the mirror, `matches` agrees with the libs/datetime reference, `upcoming` ascends (also clean at 1,500 cases, seed 11).

## Cost

`parse` about 60,000 fuel; `next` about 5,000-7,000 for daily and business-hours schedules, 43,000 for `0 0 29 2 *` (a leap day years away), so a `--listen` request can afford it.
