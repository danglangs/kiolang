# semver

[SemVer 2.0.0](https://semver.org) versions (parse, compare, format) and npm-style ranges (`^1.2`, `~1.2.3`, `>=1.0.0 <2`, `1.x || >=3.0.0-rc.1`) with `satisfies` and `max_satisfying`. One file, `semver.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)).

## Use it

```
# kio.deps beside your program
semver  ../libs/semver/semver.kio
```

`kio deps pin app.kio`, then `mod semver;` in the root. `examples/outdated.kio` reads `name range` lines and a registry of published versions:

```
$ cd examples && kio run outdated.kio --dir input=data:ro
main : input read
text : input read
...
Ok("left-pad ^1.1 -> 1.3.0\nkio-web ~0.4.2 -> 0.4.7  (latest release 0.5.0 is outside the range)\nchrono >=0.4.20 <0.5 -> 0.4.38\nserde 1.x || >=2.0.0-rc.1 -> 2.0.0-rc.2")
```

## API

| Item | Meaning |
|---|---|
| `struct Version { major, minor, patch: Int, pre: List<Str>, build: List<Str> }` | `pre`/`build`: the identifiers after `-`/`+` |
| `parse(Str) -> Result<Version, ParseErr>` | strict SemVer 2.0.0 (below) |
| `format(Version) -> Str` | `parse`'s inverse |
| `compare(a, b) -> Int` | -1, 0, 1 by precedence; build ignored (`==` does see it) |
| `sort(List<Version>) -> List<Version>` | ascending, stable |
| `bump_major`, `bump_minor`, `bump_patch(Version) -> Option<Version>` | lower parts 0, pre and build cleared; `None` past `Int` |
| `parse_range(Str) -> Result<Range, ParseErr>` | below |
| `format_range(Range) -> Str` | the desugared form, `>=1.2.0 <2.0.0-0 \|\| =3.0.0`; `parse_range` reads it back to the same `Range` |
| `satisfies(Version, Range) -> Bool` | |
| `max_satisfying(List<Version>, Range) -> Option<Version>` | the highest; the first of equals |
| `struct Range { sets: List<List<Comparator>> }` | OR of ANDs; an empty set is any release |
| `struct Comparator { op: Op, version: Version }`, `enum Op { Lt, Le, Eq, Ge, Gt }` | |
| `struct ParseErr { at: Int, msg: Str }`, `err_text(e)` | byte offset; `"<msg> (at byte N)"` |

## Rules

**Versions.** `MAJOR.MINOR.PATCH` without leading zeros and within `Int`; `-` then dot-separated identifiers of `0-9A-Za-z-`, numeric ones without leading zeros; `+` then build identifiers (leading zeros allowed). Nothing else: no `v` or `=` in front, no spaces. Precedence is semver.org section 11: a prerelease is below its release; identifiers left to right, numeric (by value, any length) below alphanumeric (ASCII order), a shorter list below a longer one it starts.

**Ranges**, as node-semver. Sets are separated by `||`, comparators in a set by spaces (`>= 1.2` with a space works). A version may be partial or use `x`, `X`, `*`; a prerelease or build needs all three parts.

| Range | Means |
|---|---|
| `1.2.3`, `=1.2.3` | `=1.2.3` |
| `1.2`, `1.2.x` | `>=1.2.0 <1.3.0-0` |
| `1`, `1.x` | `>=1.0.0 <2.0.0-0` |
| `*`, `x`, empty | any release |
| `^1.2.3`, `^1.2` | `>=1.2.3 <2.0.0-0`, `>=1.2.0 <2.0.0-0` |
| `^0.2.3`, `^0.0.3`, `^0.0`, `^0` | `>=0.2.3 <0.3.0-0`, `>=0.0.3 <0.0.4-0`, `>=0.0.0 <0.1.0-0`, `>=0.0.0 <1.0.0-0` |
| `~1.2.3`, `~1.2`, `~1` | `>=1.2.3 <1.3.0-0`, `>=1.2.0 <1.3.0-0`, `>=1.0.0 <2.0.0-0` |
| `>1.2`, `>=1.2`, `<1.2`, `<=1.2` | `>=1.3.0`, `>=1.2.0`, `<1.2.0-0`, `<1.3.0-0` |
| `>*`, `<*` | nothing |

`-0` is the lowest prerelease, so `<2.0.0-0` keeps out `2.0.0-alpha`. A version with a prerelease satisfies a set only if a comparator of that set names a prerelease of the same `major.minor.patch`: `^1.2.3-beta.2` takes `1.2.3-beta.4` but not `1.3.0-beta`, and `^1.0.0` takes no prerelease at all. Refused, at the byte: a hyphen range (`1.0.0 - 2.0.0`: write `>=1.0.0 <=2.0.0`), `~>`, an empty side of `||`, a single `|`, a `v`, a number after a wildcard (`1.x.3`).

## Tests

`kio test tests.kio`: 19 tests. semver.org's precedence chain (every pair), the regex page's 31 valid and 42 invalid strings, every desugaring above, the prerelease rule, each error's text and byte; 7 properties: `format`/`parse` and `format_range`/`parse_range` round trips, `compare` antisymmetric, `sort` orders every pair, a version satisfies `^v ~v =v >=v <=v` and not `>v <v`, `max_satisfying` is the greatest match, and parsing any text gives a value or an error inside it.

## Cost

About 10,700 fuel per `parse` of `1.22.333-rc.1+b5`, 43,000 per `parse_range` of `^1.2.3 || >=2.0.0-rc.1 <3`, 730 per `satisfies`: parse a range once (under `--listen`, in `init`) and test many versions. Under `--listen`'s 10M fuel per request, that is about 900 version parses.
