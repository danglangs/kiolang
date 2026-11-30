# jsonschema

Validate a `Json` value against a [JSON Schema](https://json-schema.org) subset (draft 2020-12 meanings): types, `enum`/`const`, numeric bounds, lengths, `required`, `properties`, `additionalProperties`, `items`. Every error is reported, each with a JSON pointer (RFC 6901) into the value. One file, `jsonschema.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)); the caller reads the schema and the value.

## Use it

```
# kio.deps beside your program
jsonschema  ../libs/jsonschema/jsonschema.kio
```

`kio deps pin app.kio`, then `mod jsonschema;` in the root.

```
let s = jsonschema::compile(schema_text.parse_json()?).map_err(|es| jsonschema::schema_errors_text(es))?;
let errs = jsonschema::validate(s, body.parse_json()?);
if errs.len() > 0 { return Err(jsonschema::errors_text(errs)); }
```

`examples/config.kio` checks a deploy config against its schema:

```
$ cd examples && kio run config.kio --dir input=data:ro
main      : input read
read_json : input read
...
Ok("config.json is valid: 2 services")
```

and on a bad one (from its tests):

```
3 problems in config.json
/region: "mars" is not one of ["eu","us"]
/services/1/port: 99999 is greater than the maximum 65535
/services/2: missing required property `port`
```

## API

| Item | Meaning |
|---|---|
| `compile(Json) -> Result<Schema, List<SchemaErr>>` | checks every keyword; all problems, not the first |
| `validate(Schema, Json) -> List<Error>` | every failure; empty when valid |
| `is_valid(Schema, Json) -> Bool` | |
| `errors_text(List<Error>) -> Str` | `<path>: <msg>` per line, the whole value as `(root)` |
| `schema_errors_text(List<SchemaErr>) -> Str` | `schema<at>: <msg>` per line |
| `pointer(List<Str>) -> Str` | `["a/b", "0"]` to `/a~1b/0` |
| `resolve(Json, Str) -> Option<Json>` | the value a pointer names |
| `struct Error { path: Str, schema_path: Str, msg: Str }` | `path` into the value (`""` the whole), `schema_path` to the keyword (`/properties/port/maximum`) |
| `struct SchemaErr { at: Str, msg: Str }` | `at` into the schema |
| `struct Schema { root: Json, nodes: .. }` | from `compile`: the keywords read once. `Schema { root: j, nodes: [] }` skips the checks, and malformed keywords are then ignored |

## Rules

| Keyword | Takes | Applies to |
|---|---|---|
| `type` | `null boolean integer number string array object`, or a list of them | any; `integer` is a whole number, `1.0` included |
| `enum`, `const` | a non-empty list of values; a value | any; compared as JSON: numbers by value (`1` = `1.0` = `1e0`), arrays in order, objects by keys and values |
| `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` | a number | numbers; `Int` against `Float` exactly (`9007199254740993` is above `9007199254740992.0`) |
| `minLength`, `maxLength` | an integer >= 0 | strings, in characters (Unicode scalar values) |
| `minItems`, `maxItems` | an integer >= 0 | arrays |
| `required` | distinct property names | objects; the error is at the object |
| `properties` | an object of schemas | objects |
| `additionalProperties` | a schema (`false`: no other keys; the error is at the extra key) | objects' keys not in `properties` |
| `items` | one schema | every element of an array |

`true` accepts everything and `false` nothing. `$schema`, `$id`, `$comment`, `title`, `description`, `default` and `examples` are allowed and ignored. **Every other keyword is a `SchemaErr`**: `$ref`, `pattern`, `format`, `allOf`/`anyOf`/`oneOf`/`not`, the list form of `items`, a typo such as `requird`. A validator that skipped them would accept values the schema's author meant to refuse.

Errors come in a fixed order: for each value, `type`, `enum`, `const`, bounds, lengths, `required`, then each key in key order (its `properties` schema or `additionalProperties`), each item in index order.

## Tests

`kio test tests.kio`: 14 tests. Each keyword passing and failing with its message, exact `Int`/`Float` comparison at 2^53 and the `Int` limits, character lengths, pointers with `~0`/`~1` and indexes, error order, every schema error; RFC 6901 section 5's examples for `resolve`. Two properties over generated `Json`: every error's `path` resolves in the value; every value passes `{"const": v}`, `{"enum": [null, v]}`, its own `type`, `true` and `{}`, and `false` gives one error.

## Cost

Validating 1,000 objects of 4 fields against the example's schema: 12.5M fuel (about 2,500 per value), so about 800 such objects fit `--listen`'s 10M fuel per request. `compile` of the example schema: 300k. `Map.get` on the value's objects is a third of it; reading the schema's keywords once in `compile` made validation 3.6x cheaper than reading them per value.
