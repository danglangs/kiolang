# template

HTML templates with escaping on by default: a Mustache subset. Parse once, render many times with `Json` data or a `Map<Str, Str>`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)); the caller reads the template and writes the page.

```rust
mod template;

let t = template::parse("<h1>{{title}}</h1>{{#items}}<li>{{name}}</li>{{/items}}{{^items}}<p>none</p>{{/items}}")?;
let html = template::render(t, doc)?;       // doc: Json, e.g. from parse_json()
```

[examples/page.kio](examples/page.kio) renders `data/page.html` with `data/notes.json` (`cd examples && kio run page.kio --dir input=data:ro --dir out=/tmp/page`).

## API

| Item | Meaning |
|---|---|
| `parse(src: Str) -> Result<Template, TplErr>` | the template's nodes, or the first error |
| `render(t: Template, data: Json) -> Result<Str, TplErr>` | `data` is the outermost context |
| `render_map(t: Template, data: Map<Str, Str>) -> Result<Str, TplErr>` | `render` with every value a string |
| `render_in(layout: Template, page: Template, data: Json) -> Result<Str, TplErr>` | `page` rendered with `data`, then `layout` with the same `data`, its one slot (Layouts, below) holding the page's output |
| `escape(s: Str) -> Str` | `&` `<` `>` `"` `'` as `&amp;` `&lt;` `&gt;` `&quot;` `&#39;` |
| `err_to_str(e: TplErr) -> Str` | `LINE:COL: message` |
| `struct TplErr { line: Int, col: Int, msg: Str }` | 1-based line and column (in characters) of the tag's `{{` |
| `struct Template { nodes: List<Node> }`, `enum Node`, `struct Tag` | the parsed form; build one only with `parse` |

## Tags

| Tag | Renders |
|---|---|
| `{{name}}` | the value, escaped |
| `{{{name}}}` | the value as is: only for HTML you trust |
| `{{#name}}..{{/name}}` | a non-empty list: the body per element, the element as the innermost context; an object: once, inside it; `true`, a non-empty string or any number (0 too): once, the value as the context; `false`, `null`, `""`, `[]` or a missing name: nothing |
| `{{^name}}..{{/name}}` | the body when `{{#name}}` would render nothing |
| `{{! text }}` | nothing |

Spaces inside the braces are ignored (`{{ name }}`). A name is `.` (the current context) or dotted segments of letters, digits, `_` and `-` (`user.home.city`); its first segment is looked up from the innermost context outward, the rest inside what that found. A later segment of digits indexes a list from 0 (`rows.0.name`; no leading zero); an index past the end is missing, so `{{#xs.0}}<h2>Rejects</h2>{{/xs.0}}` shows a heading once above a non-empty list. Any other step into a list is an error (`xs.name`), not an empty section. Values: a string as is, a number by `to_str`, `true`/`false`, `null` as nothing.

Strict where Mustache is lenient: a variable whose name is not in the data is an error (a typo would otherwise render as nothing); a name that may be absent goes in a section, `{{#note}}{{note}}{{/note}}`. A variable naming a list or object is an error too.

Not supported: partials (one level of layout instead), lambdas, changing the delimiters (so a literal `{{` in the output comes from data: `{{lb}}` with `"lb": "{{"`), `{{& name}}` (use `{{{name}}}`), and Mustache's removal of lines holding only a section tag: such a line leaves its line end in the output.

## Layouts

A layout is a template with one slot, `{{content}}` (or `{{{content}}}`), outside every section. `render_in(layout, page, data)` renders the page, then the layout with the page's output in the slot as is: the page escaped its values, so they are escaped once, not twice. Both see the same `data` (the user, a form token, the title), so each page needs neither its own copy of the frame nor a second data object.

```rust
let layout = template::parse("<title>{{title}}</title><main>{{content}}</main>")?;
let html = template::render_in(layout, thread_page, data)?;
```

The slot is the page's output even when `data` has a `content` (the page still reads it). Errors: no slot (`1:1: the layout has no `{{content}}` slot for the page`), a second one (at it, naming the first's line), one inside a section (at it); the page's render errors are at the page's tags, the layout's at the layout's.

## What escaping protects

The five characters cover two places in a page:

- element text: `<p>{{body}}</p>`
- a quoted attribute value, `"` or `'`: `<a title="{{t}}">`

It does **not** make these safe; never put a value there unless you have checked it yourself:

- an unquoted attribute, `<a title={{t}}>`: a space ends it
- a URL, `href="{{u}}"` or `src`: `javascript:alert(1)` has nothing to escape; allow only `https:` (or your own paths) before rendering
- event-handler attributes (`onclick="{{x}}"`), `<script>`, `<style>`, `style="..."`: JavaScript and CSS have their own escaping
- an HTML comment, a tag or attribute name
- anything through `{{{ }}}`

## Errors

Parse errors are at the tag's `{{`: a tag never closed (`}}`, or `}}}` after `{{{`), a name that is not one (`{{}}`, `{{a b}}`, `{{&a}}`), a section never closed (at its opening tag), `{{/b}}` closing another section, a close with nothing open. Render errors are at the tag: a missing name (an index past the end included), a list or object where text belongs, a step into a list that is not an index.

```
page.html:2:11: `body` is not in the data; to make it optional, wrap it: `{{#body}}..{{/body}}`
3:1: `{{/a}}` closes `{{#b}}` (line 2); close that first with `{{/b}}`
```

## Cost

`parse` about 400 fuel per template byte; keep the `Template` and render it again. `render` about 170 fuel per output byte for a list of objects (1,000 items of 6 tags, 186 KB of HTML: 31M fuel), of which a third is `escape` (about 40 fuel a byte for a value with nothing to escape, about 150 for one that has). Under `--listen`'s 10M fuel per request that is a page of about 60 KB ([FRICTION.md](../FRICTION.md)). `render_in` costs the two renders and a pass over the layout's nodes: a 95-byte layout and 37-byte page about 28,000, no more than rendering the page and then the layout with it.

## Tests

`kio test tests.kio`: 26 tests, 6 of them properties (an index reads the element, or is missing past the end): no `<` in a value reaches the output (a variable and a list section, against any `<`-free template text), `escape` round-trips and leaves none of the five characters, a reused `Template` renders the same as a fresh one, text without `{{` renders as itself, `render_in` equals rendering the page and then the layout with it in a raw slot. Layouts: escaped once, `{{{content}}}`, a `content` in the data, an empty page, and each slot error at its tag (in a section, an inverted one, two deep). [mutants](mutants): 18, for list indexing and layouts, all killed.
