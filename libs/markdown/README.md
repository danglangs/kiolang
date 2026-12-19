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
| `headings(src: Str) -> List<Heading>` | every heading `to_html` renders as `<h1>`-`<h6>`, in order: ATX and setext, inside quotes and list items too, never in code. From the renderer's own block parse, so the two cannot disagree |
| `Heading { level: Int, text: Str, start: Int, end: Int }` | `text` the heading's inline source as the renderer reads it (trimmed, closing `#`s dropped, a setext heading's lines joined by `\n`, CR and NUL as `to_html` reads them); `start..end` the bytes of its lines in `src`, line ends included, so the text under it is `src.slice(h.end, next.start)` |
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

Splitting a document into sections by heading (kio-web examples/search):

```rust
let hs = markdown::headings(md);
for k in 0..hs.len() {
  let end = if k + 1 < hs.len() { hs[k + 1].start } else { md.len() };
  index(hs[k].text, md.slice(hs[k].end, end));
}
```

## Links and safety

A link's destination with a scheme (`[A-Za-z][A-Za-z0-9+.-]*:` before any `/`, `?` or `#`) other than `http`, `https` or `mailto` (any case) is not linked: the link's text is rendered without `<a>`, and an autolink stays text. So `[x](javascript:alert(1))` and `[x](data:..)` render `x`. A destination is percent-encoded as the reference implementation does (every byte outside `A-Z a-z 0-9 ; / ? : @ & = + $ , - _ . ! ~ * ' ( ) #` and not a valid `%XX`), then escaped, so a tab or control character a browser would strip from a scheme reaches it as `%09`, never as a scheme.

Every byte of input reaches the output escaped or as part of a tag the renderer writes; the tests check that over generated documents dense in markup characters. What stays the page's job: a `<title>` or any text you add around the output (use `escape`), a Content-Security-Policy, and deciding whether relative links and `mailto:` are wanted.

## Conformance

[testdata/spec.json](testdata/spec.json) holds the 479 CommonMark 0.31.2 spec examples this renders exactly (their expected HTML with `'` written `&#39;`, the one escaping difference); [testdata/excluded.txt](testdata/excluded.txt) lists the other 173 with the reason: raw HTML (69), reference links (63), images (23), entities (14), schemes other than http/https/mailto (4).

## Cost

**At most N = 8,000 fuel a byte of any input** (P25, LIB55, P26), so a request's fuel for a post of at most B bytes is 8,000 x B plus the request's own (`--listen`'s 10M a request renders any 1,200 bytes). What a byte costs grows with nesting (up to 8 levels): a line is read at every level it reaches, most dearly a line indented by tabs that items strip column by column, and a blank line in a list 8 deep. Fuel per input byte, 4,000 bytes of each shape:

| Input | Fuel a byte |
|---|---|
| prose in lines of 70 / one long line | 115 / 58 |
| markup-dense text (headings, emphasis, code, links, lists) | 815 |
| the CommonMark examples, each alone | 1,066 |
| a list of one-word items (`- a`), empty items (`-`) | 1,443, 1,665 |
| runs of `*a` / `*_`; items of emphasis `- *a` / `- - *_` | 1,994 / 2,270; 2,634 / 2,597 |
| quotes 8 deep, a line then a lazy line / two lines then a lazy `]]` | 2,091 / 1,931 |
| lists 8 deep: `- ` x8 `a` per line / a lazy line after each | 2,412 / 3,612 |
| quotes and items mixed 8 deep (`> - ` x4 `a`), a lazy line after each | 2,720 |
| `[a](` repeated: each `](` reads ahead through up to 32 unclosed `(` | 3,076 |
| quotes 6-8 deep with an item and a quote inside, two lines, a lazy line (the costliest before P26: 12,236) | 3,208-3,334 |
| a list 8 deep, 200 blank lines, its content and a lazy line, repeated | 3,527 |
| quotes and items 8 deep, then a tabbed lazy line the items read as content | 5,516 |
| items opened and closed by tabbed lines, with lines after them (`\t- _`, `\t*`, `_`, ``+ ` ``): the costliest found | 5,876-6,199 |

The costliest shapes come from a search over the markup alphabet (list markers and quotes at depths 1-12, tabs, `*`, `_`, `[`, `](`, backticks, blank and lazy lines), 4 KB each, random then hill-climbed (three searches of six runs, about 220,000 shapes); the worst found is 6,199, so N leaves a quarter. Every shape found is linear in the input: a closing backtick run is searched for to the end at most once per paragraph, spaces before a line end are dropped as they are read, and whether a line is a lazy continuation is decided once for every level: the first container that asks reads its lines once, keeping the containers open and whether a paragraph is (`lazy_keep`), and each line carries the answer to the containers inside. tests.grants holds each test to 40M fuel: a property renders generated documents dense in nesting at 38M / N bytes each (4,750), so any that costs more than N a byte fails `libs/check.sh` (those generated cost under 4,000: the property fails at N = 3,000); the costly-shape tests (5.8 KB of the tabbed items, 6.5 KB of the quoted items' tabbed lazy lines, 10.8 KB of the deep quotes with items, 17.5 KB of the deep quotes' lazy brackets, 15 KB of a deep list's lazy lines, 9 KB of its blank lines, 16 KB of list, 12 KB of `*_`, 32 KB of backtick runs or hard breaks) fail when a change makes them dearer by a sixth to a half. `headings` is the block parse without rendering inlines: on kio-web search's 48 documents of kio's docs (1.1 MB) 42.5 M fuel against `to_html`'s 171.6 M (25%), on the board's posts 29% (86% on its 4 KB of tabbed list items, all block structure); the costliest shape costs it less than `to_html` (a test holds it to tests.grants' 40M at the size `to_html` takes 34.6M). Render once and keep the HTML; a server that takes untrusted Markdown sizes `--fuel` from its largest post and N.

## Tests

`kio test tests.kio --grants tests.grants` (`spec` is `testdata/`, read-only): 32 tests, 6 of them properties. The spec examples; escaping; raw HTML as text; scheme safety (`javascript:`, `JavaScript:`, `data:`, `vbscript:`, a tab inside a scheme, an entity or `%3A` for the colon); attributes that cannot be broken out of (`"` in a destination, a title, an info string); a whole document; bounded nesting (8 and 9 levels of quotes, lists and both); emphasis that does not cross a link's bounds; cases the cheaper paths must render as the general ones; lazy lines in nested containers, decided alike at every level; the costly shapes above, within tests.grants' fuel; headings (the costliest shape within the same fuel, ATX closing `#`s, setext, fences and indented code, quotes and items, the ninth level, offsets with LF, CRLF, lone CR and NUL). Properties: `headings` lists what `to_html` renders, as many, each `text` rendering as its `<hN>` and the offsets at line starts in order, over the 479 spec examples and generated documents dense in headings and what hides them; no `<` or `&` in the output that the renderer did not write and no `<a href` with an unsafe scheme, over generated token documents and over any text; every tag closed in order, over generated documents dense in emphasis and links; plain text is one escaped paragraph; generated documents dense in nesting render within N fuel a byte. [mutants](mutants): 47 wrong behaviours: of the cheaper paths (a short text's markup missed, spaces before a line end kept, a code span not found after a failed search, an opener left open between a match, a one-line item's lazy line or trim, DEL in a destination, an opener inside a link closed after it; lazy lines taken past a quote line or an item's content, a one-line document's item, lazy lines an item reads as content ending a paragraph as text), of deciding lazy lines once (a line that starts a block, a fence or an underline taken for a paragraph, a lazy line not read as an item's content; levels deciding again, a shortcut of lazy, blank or quoted lines turned off), of the nesting limit (a ninth level opened, by `parse` or on a line alone; a marker past it ending the paragraph), and of headings (a setext heading's lines, a quote's or item's lines counted from the wrong one, a heading alone at the container's start, headings in quotes or items left out, a line end or a CRLF miscounted), each failing a test.
