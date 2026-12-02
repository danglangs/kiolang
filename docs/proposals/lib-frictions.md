# Library frictions that need the maintainer (LIB13)

From writing csv, router, datetime and retry from the public docs (libs/FRICTION.md, 44 rows). Two-way items are LIB9-LIB12. These change language semantics or published behaviour, so each is the maintainer's.

| # | Question | Seen in | Options | Recommendation |
|---|---|---|---|---|
| 1 | Byte literals | csv, datetime: scanners full of `34`, `44`, `48` | (a) `b'"'` as an `Int` literal; (b) a `const` idiom in docs only | (a): small, local, no new type |
| 2 | Library invariants | csv `Table`, datetime `Date { month: 13 }` | (a) `priv` fields: readable outside, built only inside the module; (b) nothing | (a): a library can't keep an invariant today. Done: L38 |
| 3 | A function value that takes a capability | retry (`retry(\|\| api.get(..))` impossible), router (auth middleware) | (a) `fn(Http) -> T` values allowed, capability passed at the call, never captured; (b) keep the loop pattern | (a) later, after a second need; capture stays forbidden. Biggest gap (retry: high) |
| 4 | `main -> Result<Str, E>` output | csv, datetime: `Ok("a\nb")` printed escaped | (a) print `Ok`'s `Str` raw, `Err` to stderr with exit 1; (b) keep | (a), noted in upgrading.md |
| 5 | Built-ins | retry `checked_pow`; router `unwrap_err`/`fail(msg)` in tests; csv find-next-of-bytes | add each (interpreter first, compiled task pinned) | add `checked_pow`, `unwrap_err` (tests only, like `unwrap`), `Bytes.find_any` |
| 6 | Constrained property inputs | csv, retry, datetime: `assume` drops 74-100% of cases | (a) a range annotation on a property parameter; (b) a generator helper | (a) shape to be proposed; (b) meanwhile documented |
| 7 | `seed:` `Rng` stream stability | retry's golden schedules | (a) stable across versions, documented; (b) unstable | (a): replays and goldens rely on it |
