# jsonschema

Validate a `Json` value against a [JSON Schema](https://json-schema.org) subset (draft 2020-12 meanings): types, `enum`/`const`, numeric bounds, lengths, `pattern`, `format` (`date`, `date-time`, `email`, `uri`), `required`, `properties`, `additionalProperties`, `items`, `allOf`/`anyOf`/`oneOf`/`not`, and `$ref` to the root's `$defs`. Every error is reported, each with a JSON pointer (RFC 6901) into the value. One file, `jsonschema.kio`.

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
config.json is valid: 2 services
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
| `is_email(Str) -> Bool` | the `email` format alone (below); libs/form's `Email` uses it |
| `property_path(Error) -> Str` | the error's `path`, but a missing `required` property at the pointer it would have (`/services/2/port`), for a report by field |
| `errors_text(List<Error>) -> Str` | `<path>: <msg>` per line, the whole value as `(root)` |
| `schema_errors_text(List<SchemaErr>) -> Str` | `schema<at>: <msg>` per line |
| `pointer(List<Str>) -> Str` | `["a/b", "0"]` to `/a~1b/0` |
| `resolve(Json, Str) -> Option<Json>` | the value a pointer names |
| `struct Error { path: Str, schema_path: Str, msg: Str }` | `path` into the value (`""` the whole), `schema_path` to the keyword (`/properties/port/maximum`) |
| `struct SchemaErr { at: Str, msg: Str }` | `at` into the schema |
| `struct Schema { root: Json, nodes: .. }` | from `compile`: the keywords read once. `Schema { root: j, nodes: [] }` skips the checks, and malformed keywords are then ignored, and builds the nodes again on every `validate` |

A compiled `Schema` can be an `init` value: a pattern's states are packed into `Int`s, so a two-property schema with `^[A-Za-z0-9_-]{3,64}$` is 4.4 KB encoded, about 105 K fuel a request to decode and free, against rebuilding its nodes in each `validate` from `Schema { root: j, nodes: [] }`.

## Rules

| Keyword | Takes | Applies to |
|---|---|---|
| `type` | `null boolean integer number string array object`, or a list of them | any; `integer` is a whole number, `1.0` included |
| `enum`, `const` | a non-empty list of values; a value | any; compared as JSON: numbers by value (`1` = `1.0` = `1e0`), arrays in order, objects by keys and values in any key order |
| `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` | a number | numbers; `Int` against `Float` exactly (`9007199254740993` is above `9007199254740992.0`) |
| `minLength`, `maxLength` | an integer >= 0 | strings, in characters (Unicode scalar values) |
| `minItems`, `maxItems` | an integer >= 0 | arrays |
| `pattern` | a regular expression in the subset below | strings; matched anywhere in the string (anchor with `^` and `$`) |
| `format` | `date`, `date-time`, `email` or `uri` | strings: RFC 3339 `full-date` (`2026-01-04`, a real day) and `date-time` (`2026-01-04T10:00:00.5+01:00`; `T` or `t`, `Z` or `z`, 1 to 9 fraction digits, seconds required, no leap second), as libs/datetime reads them. `email`: RFC 5321's mailbox without its rare forms, `local@domain`: the local part a dot-atom (letters, digits, ``!#$%&'*+-/=?^_`{\|}~``, dots between them; 1 to 64 bytes), the domain host name labels (letters, digits, `-` inside; 1 to 63 bytes each), 254 bytes in all; a quoted local part (`"a b"@x`), an address literal (`a@[1.2.3.4]`) and non-ASCII (`idn-email`) fail. `uri`: RFC 3986's URI with its characters checked, not its parts: a scheme (`https`, `urn`, `x+y`), `:`, then unreserved and reserved characters and `%HH`, one `#` at most, `[` `]` only in the authority (`http://[::1]/`); a relative reference (`/path`, `//host`) and non-ASCII (`iri`) fail. Any other format is a `SchemaErr` |
| `required` | distinct property names | objects; the error is at the object (`property_path` puts it at the property) |
| `properties` | an object of schemas | objects |
| `additionalProperties` | a schema (`false`: no other keys; the error is at the extra key) | objects' keys not in `properties` |
| `items` | one schema | every element of an array |
| `allOf`, `anyOf`, `oneOf` | a non-empty list of schemas | any: every one, at least one, exactly one passes. `allOf` reports each branch's errors (`schema_path` `/allOf/1/minimum`); `anyOf` and `oneOf` one error naming each failing branch's first error (`matches no schema of anyOf (0: expected string, got integer 5; 1: ..)`), or the branches that matched (`matches 2 schemas of oneOf (0, 1); it must match exactly one`) |
| `not` | a schema | any: the value must fail it |
| `$defs` | an object of schemas, at the root only | nothing by itself: the targets of `$ref` |
| `$ref` | `#/$defs/name` (`~1` for `/`, `~0` for `~` in the name) or `#` (the root) | any, beside the other keywords; errors under `/$ref`. A remote URI, another pointer, `$anchor` and `$dynamicRef` are `SchemaErr`s, so is a name `$defs` lacks |

`true` accepts everything and `false` nothing. `$schema`, `$id`, `$comment`, `title`, `description`, `default` and `examples` are allowed and ignored. **Every other keyword is a `SchemaErr`**: `if`/`then`/`else`, `multipleOf`, `patternProperties`, `uniqueItems`, other formats, the list form of `items`, `definitions` (the hint names `$defs`), a typo such as `requird`. A validator that skipped them would accept values the schema's author meant to refuse.

A type error shows a scalar value (`expected integer, got string "abc"`), and `pattern` and `format` errors the string, cut after 40 characters.

Errors come in a fixed order: for each value, `type`, `enum`, `const`, bounds, lengths, `pattern`, `format`, `required`, then each key in the value's order (its `properties` schema or `additionalProperties`), each item in index order, then `$ref`, `allOf`, `anyOf`, `oneOf`, `not`.

**`$ref` loops.** A `$ref` that leads back to itself on the same value, through `$ref`s and combinators with no `properties`, `additionalProperties` or `items` between (`{"$ref": "#"}`), would never end: `compile` refuses it at the `$ref`. Recursion through a property or item ends with the value, whose nesting `parse_json` caps at 128. A schema whose branches reach the same recursive definition twice per level (`{"allOf": [{"$ref": "#/$defs/t"}, {"$ref": "#/$defs/t"}]}` inside `t`'s properties) costs time exponential in the value's depth; fuel stops it.

### `pattern`

An ECMA-262 subset, refused at `compile` (with the character) outside it, so no pattern means something else here:

| Accepted | |
|---|---|
| `a`, `.`, `^`, `$` | a character; any but LF, CR, U+2028, U+2029; the start and end of the string |
| `[a-z_]`, `[^0-9]` | classes and ranges by code point; `-` first or last is itself |
| `\d` `\w` `\s` `\D` `\W` `\S` | ASCII digits and word characters; ECMA-262 white space and line ends (negated forms outside `[..]` only) |
| `\t` `\n` `\r` `\f` `\v` `\uXXXX`, `\` before punctuation | |
| `ab`, `a\|b`, `(..)`, `(?:..)` | groups nest up to 32 deep |
| `*` `+` `?` `{n}` `{n,}` `{n,m}` | counts up to 1,000; a lazy `?` after one matches the same strings |

Refused: back-references, lookaround, named groups, `\b`, `\x`, `\p{..}`, `\c`, flags, an unescaped lone `]` `{` `}`, and a pattern needing over 10,000 NFA states. Matching is a Thompson NFA run over the string's characters: time linear in the string for a given pattern, so `(a|a)*b` cannot blow up.

## Tests

`kio test tests.kio`: 34 tests. Each keyword passing and failing with its message, exact `Int`/`Float` comparison at 2^53 and the `Int` limits, character lengths, pointers with `~0`/`~1` and indexes, error order, every schema error; RFC 6901 section 5's examples for `resolve`. Two properties over generated `Json`: every error's `path` resolves in the value; every value passes `{"const": v}`, `{"enum": [null, v]}`, its own `type`, `true` and `{}`, and `false` gives one error. For LIB34: `date` and `date-time` valid and invalid forms (RFC 3339 section 5.8's examples), every `Int.iso_utc` instant is a date-time; each `pattern` construct and every refusal's message; a quoted literal matches exactly where `contains`, `starts_with`, `ends_with` and `==` say. For LIB38: each combinator passing and failing with its message, schema paths and order; a recursive tree through `$defs`, `#`, a `~1` name, a list 100 deep; every `$ref`, `$defs` and combinator schema error and loop; a property that `anyOf`/`allOf`/`oneOf`/`not` over `{"const": v}` mean what they say for any `v`; `email` and `uri` valid and invalid forms at their length limits. [mutants](mutants): 45, all killed.

## Cost

Validating 1,000 objects of 4 fields against the example's schema: 12.5M fuel (about 2,500 per value; LIB38's combinator checks added 5%: 11.5M to 12.2M for the service schema alone), so about 800 such objects fit `--listen`'s 10M fuel per request. `compile` of the example schema: 300k. `Map.get` on the value's objects is a third of it; reading the schema's keywords once in `compile` made validation 3.6x cheaper than reading them per value. `pattern` costs about 2,000 fuel a character of the string for a small pattern such as `^[A-Z]{3}-\d+$` (more for many states live at once); `format: date-time` about 6,000 a value. Compiling a pattern of 10,000 states costs about 36M fuel.
