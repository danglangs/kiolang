# config

TOML 1.0.0 to `Json` and back, with errors at a line and column and lookups that name the missing or mistyped key. Pure; one file, `config.kio`. Every TOML 1.0.0 case of the toml-test suite (v1.5.0: 182 valid, 371 invalid) gives the expected result.

## Authority

None ([authority.txt](authority.txt)). The file comes from your `Dir` (or `Value`, or a request body); this library only reads the text you pass.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
config  ../libs/config/config.kio
```

```
mod config;

fn main(conf: Dir) -> Result<Int, Str> {
  let text = conf.read("app.toml").map_err(|e| e.to_str())?.to_str();
  let doc = config::parse(text).map_err(config::err_text)?;
  config::get_int(doc, "server.port")
}
```

[examples/settings.kio](examples/settings.kio) loads [data/app.toml](examples/data/app.toml) into a struct through `parse_doc`, each mistake reported at its line (``app.toml: line 9, column 8: `route.1.path` must be a string, found an integer``):

```
$ cd examples && kio run settings.kio --dir conf=data:ro
main : conf read
...
notes on 127.0.0.1:8080, routes /notes /notes/:id
```

## API

| Item | Meaning |
|---|---|
| `parse(text: Str) -> Result<Json, ConfigErr>` | the document as a `Json` object |
| `struct ConfigErr { line, col, msg }`, `err_text(e)` | 1-based, the column in bytes: `line 4, column 1: `server.port` is defined twice` |
| `format(doc: Json) -> Result<Str, Str>` | an object as TOML that `parse` reads back equal |
| `get(doc, "a.b") -> Option<Json>` | the value at a dotted path (split on `.`; no quoting); a step of digits indexes an array: `targets.1.name` is the second `[[targets]]`'s `name` |
| `required(doc, path) -> Result<Json, Str>` | `missing key `a.b`` |
| `get_int`, `get_str`, `get_bool` `(doc, path) -> Result<T, Str>` | as `required`, or ``server.port` must be an integer, found a string`` |
| `get_int_opt`, `get_str_opt`, `get_bool_opt` `(doc, path) -> Result<Option<T>, Str>` | `None` when nothing is at `path`, else as `get_int`..; a default is `get_int_opt(doc, p)?.unwrap_or(2000)` |
| `parse_doc(text) -> Result<Doc, ConfigErr>` | `parse`, keeping where each key was written: `struct Doc { json, text, at }` (`at`: a path to its byte offset) |
| `doc_required`, `doc_int`, `doc_str`, `doc_bool`, `doc_int_opt`, `doc_str_opt`, `doc_bool_opt` `(d, path) -> Result<T, ConfigErr>` | the lookups above, the error at the value's line and column, or for a missing key at its table's: `line 9, column 14: `targets.1.timeout_ms` must be an integer, found a string` |
| `doc_str_list`, `doc_str_list_opt` `(d, path) -> Result<List<Str>, ConfigErr>` (`_opt`: `Option<List<Str>>`) | an array of strings; an element that is not a string is an error at that element (`line 7, column 8: `files.types.2` must be a string, found an integer`), a value that is not an array at the value (`` `files.types` must be an array of strings, found a string ``), a missing key as above |
| `err_at(d, path, msg) -> ConfigErr` | your own check's error at `path`'s place: `err_at(d, "server.port", "must be 1 to 65535")` |
| `doc_int_in(d, path, default, lo, hi) -> Result<Int, ConfigErr>` | `doc_int_opt` with a default and a range, `lo` to `hi` inclusive: ``line 3, column 8: `server.port` must be 1 to 65535`` (a missing key out of range, its default, at its table) |
| `bad(d, path, msg) -> ConfigErr` | `err_at` naming the key: `bad(d, "server.port", "is taken")` is ``line 3, column 8: `server.port` is taken`` |

A `Doc`'s errors land on the value: of `key = value`, of a key in a header's table, of an array element (`dates.1`) or a key inside an inline table, at any depth. Otherwise they land on the nearest thing the path reaches: a missing key on the header of its table (`[[targets]]` of element 1) or on the inline table or array holding it, an index past an array's end on the array, anything else on line 1, column 1. A key holding `.` (quoted) cannot be named by a path, so it, and anything inside it, is never a lookup's place. `parse_doc` reads each value once, placing it as it goes: about 15% more than `parse` for `key = value` lines (1,000 keys: 26.4 M fuel against 22.9 M) and about 3,300 fuel more an array element (a 1,000-string array: 6.8 M against 3.6 M), most of it the `Map` insert of its place.

TOML to `Json`:

| TOML | `Json` |
|---|---|
| table, inline table, dotted keys | `Obj` |
| array, array of tables | `Arr` (mixed types allowed, as TOML 1.0) |
| basic, literal and multi-line strings | `Str`, escapes decoded (`\b \t \n \f \r \" \\ \uXXXX \UXXXXXXXX`), a line-ending `\` trimming as TOML says |
| integer (`1_000`, `0xff`, `0o17`, `0b101`) | `Num`; outside 64 bits an error |
| float (`1.5`, `6e-3`, `inf`, `nan`) | `Float` |
| boolean | `Bool` |
| offset or local date-time, date, time | `Str`: as written, with `T` and `Z` uppercase and a space separator written `T` (`1979-05-27 07:32:00z` is `"1979-05-27T07:32:00Z"`); dates and times are checked (Feb 29 only in leap years, hour 0-23, offsets to ±23:59) |

The rules TOML adds are errors at the offending line: a key or table defined twice, a value extended (an inline table or array, `a = {}` then `[a.b]`), a table made with dotted keys reopened by a header, dotted keys adding to a table a header made, `[a]` after `[[a]]` and the reverse, a newline in an inline table or a trailing comma there, control characters in strings or comments, leading zeros, `_` not between digits, a sign on `0x`. A leading UTF-8 byte order mark is skipped. Text that is not UTF-8 never reaches `parse` (it takes a `Str`; read with `try_to_str`).

`format` writes plain keys first (keys quoted unless `A-Za-z0-9_-`), then each sub-table as `[a.b]` and each non-empty array of only objects as `[[a.b]]`, in the object's order (a parsed document's own); other arrays and objects inside them inline. Floats keep a `.0` (`2.0`), infinities and NaN are `inf`/`-inf`/`nan`. `Null` has no TOML form: ``a[0]` is null, which TOML cannot write``. A date read as a string is written back as a string.

## Cost

About 1,450 fuel a byte for a typical config (examples/data/app.toml, 470 bytes: 681 K fuel for the whole run, `parse_doc` and the lookups) and 2,000 for dense `key = 1` lines (1,000 keys: 22.9 M; 1,000 `[[t]]` tables of two keys: 64.7 M, `parse_doc` 79.1 M); linear in the size, so a `--listen` request's 10 M fuel parses about 5 to 8 KB. `format` of 1,000 keys about 6 M. The document is kept flat while parsing and built into `Json` once: changing a nested `Json` key by key copied each map on the way, quadratic (1,000 keys in one table took 227 M fuel: [FRICTION.md](../FRICTION.md) 117).

## Tests

`kio test tests.kio --grants tests.grants` (`--dir cases=testdata:ro`): 18 tests, 5 of them properties. [testdata/toml-test.json](testdata/toml-test.json) holds toml-test v1.5.0's TOML 1.0.0 cases (`files-toml-1.0.0`; built by [testdata/gen.py](testdata/gen.py), MIT licence in [testdata/LICENSE-toml-test](testdata/LICENSE-toml-test)): all 182 valid ones equal their expected JSON (date-time fractions compared without trailing zeros, as toml-test does) and all 371 invalid ones are refused, 10 of them because they are not UTF-8 ([testdata/excluded.txt](testdata/excluded.txt) lists none left out). Unit tests: each error's line, column and text; every value form; tables, arrays of tables, inline and quoted keys; the lookups, paths through arrays, optional lookups, a `Doc`'s lookup errors at values, headers, inline tables and dotted keys, array elements and keys inside inline tables at any depth, after every string form, `err_at`, `doc_int_in` at each bound and `bad`, `doc_str_list` at each element; `format`'s layout. Properties: `parse(format(doc)) == doc` (and `parse_doc`'s `json`) over generated documents (any keys and strings, nested tables, arrays of tables, mixed arrays, floats incl. infinities); an error lands on its line wherever it is; a `Doc`'s lookup error names the line of a generated array element's value or header, and the line and column of each element of a multi-line array; `doc_int_in` returns a value in its range and names the key and range otherwise. [mutants](mutants): 48 wrong behaviours, each failing a test.
