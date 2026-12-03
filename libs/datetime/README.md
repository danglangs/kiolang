# datetime

Civil dates and times over Unix milliseconds (proleptic Gregorian calendar, UTC), ISO 8601 / RFC 3339 text with offsets, and ISO 8601 durations. One file, `datetime.kio`.

## Authority

None. Every function is pure (`kio check datetime.kio` shows `none` for every `pub fn`). The library never reads the time: the current instant is `now.now_ms()` on a `Clock` the program's `main` takes, so `--clock now=fixed:..` replays a run exactly.

## Use it

```
# kio.deps beside your program
datetime  ../libs/datetime/datetime.kio
```

`kio deps pin app.kio` writes the hash; then `mod datetime;` in the root.

```
mod datetime;

fn main(now: Clock) -> Str {
  let t = now.now_ms();
  let next = datetime::add_months(datetime::date_of(t), 1);   // Jan 31 -> Feb 28/29
  datetime::format(t) + " " + datetime::format_date(next)
}
```

`examples/deadline.kio` takes a `Clock` and a `Value`:

```
$ cd examples && kio run deadline.kio --clock now=fixed:2026-01-31T09:30:00Z --value deadline=2026-02-14T17:00:00-05:00
main : now now_ms, deadline get
now      2026-01-31T09:30:00Z (Saturday)
deadline 2026-02-14T17:00:00.000-05:00 = 2026-02-14T22:00:00.000Z
left     P14DT12H30M
billing  2026-02-28 (Saturday)
```

## API

Types (fields are read anywhere; `Date`'s are `priv`, so one is built only by this library and its month and day always name a real day; the others are open literals):

| Type | Fields |
|---|---|
| `Date` | `year, month, day` |
| `DateTime` | `year, month, day, hour, minute, second, milli` (UTC) |
| `Zoned` | `ms` (the instant), `offset_min` (minutes east of UTC it is written in) |
| `ParseErr` | `at` (byte offset), `msg`; `err_text(e)` is `"<msg> (at byte N)"` |

Constants: `SECOND`, `MINUTE`, `HOUR`, `DAY`, `WEEK` (in ms), `MIN_YEAR`, `MAX_YEAR` (the years an `Int` of ms reaches: -292275055 to 292278994).

| Function | Does |
|---|---|
| `from_unix_ms(ms) -> DateTime` | total over every `Int` |
| `to_unix_ms(DateTime) -> Option<Int>` | `None` for an invalid field (hour 24, second 60, Feb 30) or past the `Int` range |
| `utc(y, mo, d, h, mi, s) -> Option<Int>` | the instant of a UTC civil time |
| `date(y, m, d) -> Option<Date>`, `is_valid(Date)` | checked construction; `is_valid` is false only for a year past `MIN_YEAR`..`MAX_YEAR`, which arithmetic can reach |
| `to_days(Date)`, `from_days(Int) -> Date` | days since 1970-01-01 (Hinnant's algorithms) |
| `date_of(ms)`, `date_part(DateTime) -> Option<Date>` | the UTC date; `date_part` is `None` for a `DateTime` naming no real day |
| `is_leap(y)`, `days_in_month(y, m)` (0 for a bad month), `day_of_year(Date)` (1..366) | |
| `weekday(Date)`, `weekday_of(ms)` | ISO: 1 Monday .. 7 Sunday; `weekday_name(n)`, `month_name(n)` |
| `add_days(Date, n)`, `days_between(a, b)`, `cmp_date(a, b)` (-1, 0, 1) | |
| `add_months(Date, n)`, `add_years(Date, n)` | the day clamped: 2024-01-31 + 1 month is 2024-02-29; 2024-02-29 + 1 year is 2025-02-28 |
| `add_months_ms(ms, n) -> Option<Int>` | the same, keeping the time of day |
| `start_of_day(ms)`, `start_of_month(ms) -> Option<Int>` | |
| `format(ms)` | `2026-11-29T12:00:00.000Z`: the text `Int.iso_utc()` gives for years 0000..9999, and total beyond (`+10000-01-01..`, `-0001-12-31..`) |
| `format_secs(ms)` | `2026-11-29T12:00:00Z` (ms dropped, toward the past) |
| `format_offset(ms, offset_min) -> Option<Str>`, `format_zoned(Zoned)` | local time and `+01:00`; offset 0 is `Z`; `None` outside -1439..=1439 |
| `format_date(Date)` | `2026-11-29` |
| `format_imf(ms) -> Option<Str>` | IMF-fixdate (RFC 9110 5.6.7; also RSS 2.0's RFC 822 date with a four-digit year): `Sun, 06 Nov 1994 08:49:37 GMT`, in UTC, ms dropped toward the past; `None` outside the years 0001 to 9999 (both forms write four digits, and year 0 has no RFC 822 spelling). `cookie` writes `Expires` and `feed` its RSS dates with it |
| `parse_imf(Str) -> Result<Int, ParseErr>` | that form only: exactly 29 bytes, case as written, `GMT` (no numeric zone, no RFC 850 or asctime form), a real date and time, and the weekday must be the date's; errors carry the byte |
| `parse(Str) -> Result<Int, ParseErr>`, `parse_zoned(Str) -> Result<Zoned, ParseErr>` | below |
| `parse_date(Str) -> Result<Date, ParseErr>` | `YYYY-MM-DD` only |
| `parse_local(Str, offset_min) -> Result<Int, ParseErr>` | as `parse`, a date-time without an offset read at `offset_min` (-1439..=1439; a bare date is midnight there); text with its own offset keeps it |
| `parse_date_time(Str) -> Result<Int, ParseErr>` | as `parse`, but a bare date is refused: a timestamp must hold a time |
| `parse_with(Str, ParseOpts) -> Result<Zoned, ParseErr>`, `parse_opts()` | both at once: `ParseOpts { assume_offset_min: Option<Int>, time_required: Bool }`; `parse_opts()` is `parse_zoned`'s reading |
| `parse_date_order(Str, order) -> Result<Date, ParseErr>` | `5/1/2026` as `dmy`, `mdy` or `ymd`: day and month 1 or 2 digits, a 4-digit year, `/`, `.` or `-` (the same twice) |
| `format_duration(ms)` | `PT0S`, `PT1.5S`, `P2DT3H4M5.006S`, `-PT1M` (days are 24 h; weeks, months and years never written) |
| `parse_duration(Str) -> Result<Int, ParseErr>` | `P2W`, `P1DT2H`, `PT90M`, `PT0.25S`, `-PT5M` |
| `div_floor(a, b)`, `mod_floor(a, b)` | floored division (kio's `/` and `%` truncate) |

### Parsing

`parse_zoned` reads RFC 3339 and the common ISO 8601 extended forms:

| Accepted | |
|---|---|
| `2026-11-29` | midnight UTC |
| `2026-11-29T10:00Z` | seconds optional |
| `2026-11-29T10:00:00.123456789Z` | 1 to 9 fraction digits after `.` or `,`, cut to ms |
| `2026-11-29t10:00:00z`, `2026-11-29 10:00:00+01:00` | `T`, `t` or a space; `Z` or `z` |
| `+01:00`, `+0100`, `+01` | offsets up to 23:59 |
| `+10000-01-01`, `-0001-12-31` | expanded years: a sign and 4 to 9 digits |

Refused, each with the byte it failed at: a date-time with no offset (a local time names no instant), `2026-02-30`, leap seconds (`:60`; Unix time has none), `24:00`, `-0000`, week and ordinal dates, the basic form (`20261129`), anything after the end. `parse_local` and `parse_with` accept a missing offset (and `time_required` refuses a bare date); the other rules are the same. Wider than `Str.parse_iso_utc` (which this library agrees with wherever both accept, a tested property) and it keeps the offset.

`parse_duration` takes units `W`, `D`, then after `T`: `H`, `M`, `S`, in that order, each at most once; only seconds take a fraction. `Y` and `M` before `T` are refused: months and years have no fixed length, use `add_months` on a date.

## Tests

```
$ kio test tests.kio
22 passed, 0 failed
```

Known vectors (epoch, leap days, 2038, `i64::MIN`/`MAX` as `-292275055-05-16T16:47:04.192Z`/`+292278994-08-17T07:12:55.807Z`, RFC 3339 section 5.8 examples, weekdays, clamping, every parse error's byte) `format_imf`/`parse_imf` (the RFC 9110 example both ways, the epoch, a leap day, years 1 and 9999 and the refused 0 and 10000, each refusal's byte) and properties: `from_unix_ms`/`to_unix_ms`, `format`/`parse`, `format_imf`/`parse_imf` over a spread of years and every day of a leap year, zoned text and durations round-trip over all of `Int`; `format` and `parse` agree with the built-ins `Int.iso_utc` and `Str.parse_iso_utc` on years 0000..9999; text order is time order; weekdays cycle; `add_months` clamps and inverts; a local time read at its offset (`parse_local`) is the instant `format_offset` wrote; `parse_date_order` reads each order and separator back. [mutants](mutants): 31, all killed.

## Cost

About 5,200 fuel per `format` (the built-in `iso_utc`: 950) and 6,000 per `parse` (`parse_iso_utc`: 830). Text is built by pushing bytes; `pad_start` and `+` cost twice as much.
