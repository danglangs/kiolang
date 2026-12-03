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
notes.html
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
| thematic breaks | `*` and `_` emphasis and strong, by the spec's delimiter rules (not across a link's bounds: `[*a](/u) b*` is `<a href="/u">*a</a> b*`) |
| indented and fenced code (the info string's first word as `class="language-.."`) | inline links `[text](dest "title")`, `<dest>`, titles in `"`, `'` or `()` |
| block quotes, nested, with lazy lines | autolinks `<https://..>`, `<a@b.example>` |
| bullet and ordered lists (start number, tight or loose) | hard breaks (two spaces or `\` at a line end), soft breaks |

Tabs count to the next multiple of 4 columns. Containers (quotes and list items) nest at most 8 deep: a `>` or list marker that would open a ninth level is text of the eighth, and does not end its paragraph (`>>>>>>>>> a` is eight quotes around `<p>&gt; a</p>`). CommonMark sets no limit; none of its examples nests deeper than 4. For flanking, ASCII punctuation, Latin-1 and General Punctuation, currency signs and CJK symbols count as punctuation and NBSP and the space separators as whitespace; any other non-ASCII character counts as a letter (the spec uses all of Unicode's P and S classes).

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

**At most N = 16,000 fuel a byte of any input** (P25, LIB55), so a request's fuel for a post of at most B bytes is 16,000 x B plus the request's own (`--listen`'s 10M a request renders any 600 bytes). The bound is that high only for containers nested deep: what a byte costs grows with nesting (up to 8 levels), and most of all where a lazy line follows lines quoted 6-8 deep with an item or quote inside, whose re-reads go as deep again at every level. Fuel per input byte, 4,000 bytes of each shape:

| Input | Fuel a byte |
|---|---|
| prose in lines of 70 / one long line | 111 / 51 |
| markup-dense text (headings, emphasis, code, links, lists) | 910 |
| the CommonMark examples, each alone | 1,060 |
| a list of one-word items (`- a`), empty items (`-`) | 1,480, 1,540 |
| runs of `*a` / `*_`; items of emphasis `- *a` / `- - *_` | 1,990 / 2,270; 2,680 / 2,620 |
| lists 8 deep: `- ` x8 `a` per line / a lazy line after each | 2,670 / 5,090 |
| `[a](` repeated: each `](` reads ahead through up to 32 unclosed `(` | 3,080 |
| quotes and items mixed 8 deep (`> - ` x4 `a`), a lazy line after each | 4,340 |
| quotes 8 deep, a line then a lazy line / two lines then a lazy `]]`, repeated | 7,870 / 8,660 |
| quotes 6-8 deep with an item and a quote inside, two lines, a lazy line, repeated: the costliest found | 12,000-12,240 |

The costliest shapes come from a search over the markup alphabet (list markers and quotes at depths 1-12, tabs, `*`, `_`, `[`, `](`, backticks, blank and lazy lines), 4 KB each, random then hill-climbed (three searches of six runs, about 230,000 shapes); the worst found is 12,236, so N leaves a quarter. At 32 levels (before LIB55) the worst was 30,463. Every shape found is linear in the input: a closing backtick run is searched for to the end at most once per paragraph, spaces before a line end are dropped as they are read, and deciding whether a line is a lazy continuation re-reads its container at most 4 times (after that the container takes no more lazy lines), each re-read only as deep as its last block. tests.grants holds each test to 40M fuel: a property renders generated documents dense in nesting at 38M / N bytes each (2,375), so any that costs more than N a byte fails `libs/check.sh` (those generated cost under 6,000: the property fails at N = 4,000); the costly-shape tests (2.9 KB of the deep quotes with items, 4.2 KB of the deep quotes' lazy brackets, 13 KB of a deep list's lazy lines, 16 KB of list, 12 KB of `*_`, 32 KB of backtick runs or hard breaks) fail when a change makes them dearer by a tenth to a half. Render once and keep the HTML; a server that takes untrusted Markdown sizes `--fuel` from its largest post and N.

## Tests

`kio test tests.kio --grants tests.grants` (`spec` is `testdata/`, read-only): 23 tests, 5 of them properties. The spec examples; escaping; raw HTML as text; scheme safety (`javascript:`, `JavaScript:`, `data:`, `vbscript:`, a tab inside a scheme, an entity or `%3A` for the colon); attributes that cannot be broken out of (`"` in a destination, a title, an info string); a whole document; bounded nesting (8 and 9 levels of quotes, lists and both); emphasis that does not cross a link's bounds; cases the cheaper paths must render as the general ones; lazy lines in nested containers; the costly shapes above, within tests.grants' fuel. Properties: no `<` or `&` in the output that the renderer did not write and no `<a href` with an unsafe scheme, over generated token documents and over any text; every tag closed in order, over generated documents dense in emphasis and links; plain text is one escaped paragraph; generated documents dense in nesting render within N fuel a byte. [mutants](mutants): 37 wrong behaviours: of the cheaper paths (a short text's markup missed, spaces before a line end kept, a code span not found after a failed search, an opener left open between a match, a one-line item's lazy line or trim, DEL in a destination, an opener inside a link closed after it; a re-read that skips its last block, lazy lines taken past a quote line or an item's content, a wrong answer kept on a line, a one-line document's item; a shortcut of the deep re-reads or lazy lines turned off), and of the nesting limit (a ninth level opened, by `parse` or on a line alone; a marker past it ending the paragraph), each failing a test.
