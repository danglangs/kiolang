# markdown

A CommonMark 0.31.2 subset to HTML, every text and attribute escaped. Raw HTML is never passed through: it shows as text. One file, `markdown.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)); the caller reads the Markdown and writes the page.

```rust
mod markdown;

let html = markdown::to_html("# Notes\n\nSome *emphasis* and a [link](https://example.com).");
// <h1>Notes</h1>\n<p>Some <em>emphasis</em> and a <a href="https://example.com">link</a>.</p>\n
```

[examples/site.kio](examples/site.kio) renders every `data/*.md` to a page:

```
$ cd examples && kio run site.kio --dir input=data:ro --dir out=/tmp/site
main : input list read, out write
...
Ok("notes.html")
```

## API

| Item | Meaning |
|---|---|
| `to_html(src: Str) -> Str` | the HTML, in the reference renderer's layout (`<p>..</p>\n`, `<hr />`, `<br />`, tight lists without `<p>`). Never fails: what is not Markdown is text |
| `escape(s: Str) -> Str` | `&` `<` `>` `"` `'` as `&amp;` `&lt;` `&gt;` `&quot;` `&#39;` (libs/template's `escape`), for text you put around the output |

## What it supports

| Blocks | Inlines |
|---|---|
| ATX (`#`) and setext (`===`, `---`) headings | backslash escapes |
| paragraphs, with lazy continuation lines | code spans |
| thematic breaks | `*` and `_` emphasis and strong, by the spec's delimiter rules |
| indented and fenced code (the info string's first word as `class="language-.."`) | inline links `[text](dest "title")`, `<dest>`, titles in `"`, `'` or `()` |
| block quotes, nested, with lazy lines | autolinks `<https://..>`, `<a@b.example>` |
| bullet and ordered lists (start number, tight or loose) | hard breaks (two spaces or `\` at a line end), soft breaks |

Tabs count to the next multiple of 4 columns. Containers nest 32 deep; a deeper `>` or list marker is text. For flanking, ASCII punctuation, Latin-1 and General Punctuation, currency signs and CJK symbols count as punctuation and NBSP and the space separators as whitespace; any other non-ASCII character counts as a letter (the spec uses all of Unicode's P and S classes).

Not supported, and shown as escaped text instead:

- raw HTML, inline or as a block: `<b>hi</b>` shows as `&lt;b&gt;hi&lt;/b&gt;`
- entity and character references: `&copy;` shows as written (`&amp;copy;`)
- reference links and their definitions: `[a][ref]` and `[ref]: /url` are text
- images: `![alt](src)` is `!` and then a link

## Links and safety

A link's destination with a scheme (`[A-Za-z][A-Za-z0-9+.-]*:` before any `/`, `?` or `#`) other than `http`, `https` or `mailto` (any case) is not linked: the link's text is rendered without `<a>`, and an autolink stays text. So `[x](javascript:alert(1))` and `[x](data:..)` render `x`. A destination is percent-encoded as the reference implementation does (every byte outside `A-Z a-z 0-9 ; / ? : @ & = + $ , - _ . ! ~ * ' ( ) #` and not a valid `%XX`), then escaped, so a tab or control character a browser would strip from a scheme reaches it as `%09`, never as a scheme.

Every byte of input reaches the output escaped or as part of a tag the renderer writes; the tests check that over generated documents dense in markup characters. What stays the page's job: a `<title>` or any text you add around the output (use `escape`), a Content-Security-Policy, and deciding whether relative links and `mailto:` are wanted.

## Conformance

[testdata/spec.json](testdata/spec.json) holds the 479 CommonMark 0.31.2 spec examples this renders exactly (their expected HTML with `'` written `&#39;`, the one escaping difference); [testdata/excluded.txt](testdata/excluded.txt) lists the other 173 with the reason: raw HTML (69), reference links (63), images (23), entities (14), schemes other than http/https/mailto (4).

## Cost

About 1,300 fuel an input byte for markup-dense text (9.6 KB of headings, emphasis, code, links and lists: 12.3M) and 220 for prose (9.9 KB: 2.2M), so `--listen`'s 10M a request renders about 7 KB of dense Markdown or 45 KB of prose; render once and keep the HTML. Deep nesting costs more per byte (100 nested list levels: 27M for 10 KB). Deciding whether a line is a lazy continuation re-reads its container at most 4 times; after that the container takes no more lazy lines, so work stays linear in the input.

## Tests

`kio test tests.kio --grants tests.grants` (`spec` is `testdata/`, read-only): 10 tests, 3 of them properties. The spec examples; escaping; raw HTML as text; scheme safety (`javascript:`, `JavaScript:`, `data:`, `vbscript:`, a tab inside a scheme, an entity or `%3A` for the colon); attributes that cannot be broken out of (`"` in a destination, a title, an info string); a whole document; bounded nesting. Properties: no `<` or `&` in the output that the renderer did not write and no `<a href` with an unsafe scheme, over generated token documents and over any text; plain text is one escaped paragraph.
