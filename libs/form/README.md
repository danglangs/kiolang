# form

A form described as data: each field's name, kind, whether it is required and its length in characters. `validate` reads the submitted fields (`url::Param`s, from `router::form` or `url::form_parse`) into typed values, or reports every failing field with a short message to show beside it, in the order of the fields; `echo` gives back what the user typed, to re-render the form; `idem_key` and `idem_of` make a post safe to send twice ("Resubmitting"). Uses url (`Param`, `parse_http` for `Url`) and jsonschema (its `email` rule, `is_email`). One file, `form.kio`.

**Authority: none**, but `idem_key`: the `Rng` passed in, for the key ([authority.txt](authority.txt)).

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio` (adds url and jsonschema)
form  ../libs/form/form.kio
```

A board's new-thread form, posted to a `--listen` handler: on success the values, otherwise the form again with what was typed and each message (libs/template escapes both).

```
mod form;
mod router;
mod url;
mod template;

fn fields() -> List<form::Field> {
  [form::Field { max_len: 120, ..form::field("title", form::Kind::Text) },
   form::Field { max_len: 4000, message: "write something to post", ..form::field("body", form::Kind::Lines) }]
}

fn start(page: template::Template, r: router::Request) -> Result<router::Response, router::Response> {
  let sent = router::form(r)?;                       // 415 or 400 from router
  match form::validate(fields(), sent) {
    Ok(v) => Ok(save(form::text(v, "title"), form::text(v, "body"))),
    Err(e) => {
      let typed = Json::obj().with("title", Json::Str(form::echo(sent, "title"))).with("body", Json::Str(form::echo(sent, "body")));
      let html = template::render(page, Json::obj().with("form", typed).with("errors", form::errors_json(e)))
        .map_err(|e| router::text(500, template::err_to_str(e)))?;
      Ok(router::respond(400, "text/html; charset=utf-8", html.to_bytes()))
    }
  }
}
```

```
<label>Title <input name="title" value="{{form.title}}"></label>
{{#errors.title}}<p class="error">{{errors.title}}</p>{{/errors.title}}
<label>Post <textarea name="body">{{form.body}}</textarea></label>
{{#errors.body}}<p class="error">{{errors.body}}</p>{{/errors.body}}
```

[examples/newthread.kio](examples/newthread.kio) does this for a posted body in a file:

```
$ cd examples && kio run newthread.kio --dir input=data:ro
...
<label>Title <input name="title" value="&lt;b&gt;Hi
there"></label>
<p class="error">holds a line break or control character</p>
<label>Post <textarea name="body"> </textarea></label>
<p class="error">write something to post</p>
```

## API

| Item | Meaning |
|---|---|
| `enum Kind { Text, Lines, Int(min, max), Email, Url, OneOf(List<Str>), Bool }` | below |
| `Field { name, kind, required: Bool, min_len: Int, max_len: Int, max_bytes: Option<Int>, many: Bool, message: Str }` | `min_len`, `max_len` in characters of the trimmed text (`Int` and `Bool` ignore them); `max_bytes`: its UTF-8 bytes, checked after the characters (`must be at most 6 bytes, not 9`), for text that goes on to something costing per byte; `many`: every value of the name; `message`: when not `""`, every error of the field says this instead |
| `field(name, kind) -> Field` | required, `min_len` 0, `max_len` `MAX_LEN` (1000), `max_bytes` `None`, one value, the library's messages; change the rest with `Field { max_len: 120, ..form::field(..) }` |
| `validate(List<Field>, List<url::Param>) -> Result<Values, Errors>` | each field read from the form; names not declared (`csrf_token`) ignored |
| `check(List<Field>) -> List<FieldError>` | the declaration's mistakes (below); `validate` reports only these when there are any |
| `has(Values, name) -> Bool` | false for an optional field not sent, or sent empty |
| `text(Values, name) -> Str` | a `Text`, `Lines`, `Email`, `Url` or `OneOf` field's value, trimmed; `""` when none |
| `int(Values, name) -> Int`, `checked(Values, name) -> Bool` | an `Int` field's value (0 when none), a `Bool`'s (false when unchecked) |
| `texts(Values, name) -> List<Str>`, `ints(Values, name) -> List<Int>` | a `many` field's values in order; `[]` when none |
| `FieldError { name, message }`, `Errors { list: List<FieldError> }` | one message per failing field, in the order of the fields; push your own for a check only the app can make (a title taken) |
| `error(Errors, name) -> Str` | the field's message; `""` when it passed |
| `errors_json(Errors) -> Json` | `{"title": "required", ..}`, failing fields only (the first message of a name), for `{{#errors.title}}..{{/errors.title}}` |
| `echo(List<url::Param>, name) -> Str` | the first value sent, raw (`""` when none): escape it as any text |
| `IDEM_FIELD` (`"idem"`), `idem_key(Rng) -> Str` | the hidden field's name; a random 128-bit key, 32 lowercase hex characters |
| `idem_of(List<url::Param>) -> Result<Str, Str>` | the key a post carries; `Err` (what to show, ending `reload it and post again`) when it is missing, not 32 characters or not lowercase hex. The first value of `idem`, read exactly (not trimmed) |

The typed accessors return the empty value for a name not declared, or one of another kind: test with `has` where it matters, and keep field names in one place (a `fields()` function).

## Resubmitting

A request can be killed after its transaction committed and before its answer: the user sees a cut connection, the post is saved, and posting again saves it twice. Put a key in the form when it is rendered, and let the database refuse the second:

```
// rendering: one key per page shown (`rng` is the Rng passed to main)
<input type="hidden" name="idem" value="{{idem}}">      // data.with("idem", Json::Str(form::idem_key(rng)))

// posting: the key in a UNIQUE column, written in the same transaction as the post
let key = form::idem_of(sent).map_err(|m| router::text(400, m))?;
match db.transaction_rows(["INSERT INTO posts (.., idem) VALUES (.., ?) RETURNING id"], [[.., SqlValue::Text(key)]]) {
  Ok(rows) => Ok(router::redirect(303, "/t/" + thread(rows))),
  Err(DbErr::Constraint(_)) => {                         // already posted: answer as for success
    let first = db.query("SELECT id, thread_id FROM posts WHERE idem = ?", [SqlValue::Text(key)])?;
    Ok(router::redirect(303, "/t/" + thread_of(first)))
  }
  Err(e) => Err(..),
}
```

- The column is nullable and `UNIQUE` (SQLite adds one to an existing table as a column and `CREATE UNIQUE INDEX`, which allows any number of `NULL`s): rows posted before it have none, and a migration needs no backfill.
- A key belongs to one rendered form. A repeat of that post carries the same key; a second, deliberate post is from a new page and has a new key. A refused post (400) shows its form with the key it came with, since nothing was saved.
- `Constraint` is also what a foreign key or `CHECK` raises: look the key up, and only when a row has it is the post a repeat; otherwise report the error as before.
- The key is not a token: keep the session and `csrf` checks. A repeat finds the post by its key, so answer it as the first request was answered (a redirect), never with the post's content.

Runnable end to end in kio-web's examples/board (`board::start`, `reply`, `saved`; its tests post each form twice).

## Rules

- **Reading.** A field reads the first value of its name, or with `many` every value in order; an empty value (after trimming) counts as not sent. A field not sent is `required` (a `Bool`: must be checked), or has no value. Every failing field is reported, one message each; a `many` field names its first failing item (`item 2: ..`).
- **Text.** Trimmed (Unicode whitespace); lengths count characters, not bytes (`😀` is one). `Text` is one line: any control character is refused (`holds a line break or control character`): C0 (below U+0020, tab and line breaks included), DEL, C1 (U+0080 to U+009F). `Lines` is a textarea: CRLF and CR become LF before trimming and counting, LF and tab are allowed, the other controls refused (`holds a control character`).
- **Kinds.** `Int(min, max)`: `-?[0-9]+` (no `+`, `.`, `e` or spaces inside), from `min` to `max` (`must be a whole number`, `must be 1 to 10`). `Email`: jsonschema's `email` format (RFC 5321's dot-atom `local@domain`, ASCII, 254 bytes), `must be an email address, like name@example.com`. `Url`: `url::parse_http` (http or https, a host, no user info): `must be a web address starting http:// or https://`. `OneOf(xs)`: exactly one of `xs` after trimming (`must be one of: free, pro`). `Bool`: a checkbox: `on`, `true`, `1` checked; `off`, `false`, `0`, empty or absent unchecked; anything else `must be on or off`. Lengths are checked before the format, and a value is kept as sent (trimmed); `Url` is not normalized.
- **Messages.** Short, lowercase, without the field's name, for beside the field: `required`, `must be at least 2 characters`, `must be at most 120 characters, not 121`. A field's `message` replaces all of them.
- **Declaration mistakes** (`check`, each `form: ..`): an empty or repeated name, `min_len` negative or above `max_len`, `max_bytes` below 1, `Int(min, max)` with `min > max`, `OneOf([])`, a `many` `Bool`.

## Tests

`kio test tests.kio`: 20 tests, 2 of them properties. Each kind at its boundaries: lengths at `min_len` and `max_len` in characters of 1 to 4 bytes, the default cap; `max_bytes` at its edge, under the character cap and over the byte cap, both over (characters reported), in `Lines`, a `many` item, ignored by `Int`, reported with other failing fields; every control class in `Text` and `Lines`, CRLF counted once; `Int` at its ends, `i64`'s limits, overflow, signs, decimals; `Email` through jsonschema's rule (its 64-byte local part); `Url` refusing other schemes, user info, no host; `OneOf` exactly; each checkbox value; required and optional of every kind; every failing field in order with undeclared names ignored; accessors of another kind or name; message overrides; repeated fields (the first wins, even empty; `many` in order, its failing item named); every declaration mistake and the edges that are fine; `echo`, `error`, `errors_json` (first message of a name); `idem_key` (32 lowercase hex, two keys differ) and `idem_of` (read back; missing, empty, 31 and 33 characters, a leading space, uppercase and each character just outside `0-9a-f` refused; the first of two keys read; each message names the fault). Properties: a valid form's values written back as a form (and through `url::query_build` and `form_parse`) validate to the same values, `text` is the echo trimmed; any subset of six failing fields is reported exactly. [mutants](mutants): 67, all killed. [examples/newthread.kio](examples/newthread.kio) has 1 more over the re-rendered page.

## Cost

Linear in the form's size times its fields: each field scans the parameters once, and each value's bytes a few times (trim, controls, length).
