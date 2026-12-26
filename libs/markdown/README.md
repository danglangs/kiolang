# markdown

A CommonMark 0.31.2 subset, with GFM tables, to HTML, every text and attribute escaped. `to_html` never passes raw HTML through: it shows as text. `to_html_with` can give headings GitHub's ids and, for a trusted source only, pass raw HTML through. One file, `markdown.kio`.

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
| `to_html_with(src: Str, o: Options) -> Str` | `to_html` and what `o` turns on; `to_html(src)` is `to_html_with(src, Options { ids: false, raw_html: false })`, byte for byte |
| `Options { ids: Bool, raw_html: Bool }` | `ids`: each heading `<hN id="slug">` (below); `raw_html`: CommonMark's HTML blocks and inline raw HTML pass through, **for a trusted source only** (below) |
| `headings(src: Str) -> List<Heading>` | every heading `to_html` renders as `<h1>`-`<h6>`, in order: ATX and setext, inside quotes and list items too, never in code. From the renderer's own block parse, so the two cannot disagree |
| `Heading { level: Int, text: Str, start: Int, end: Int, id: Str }` | `text` the heading's inline source as the renderer reads it (trimmed, closing `#`s dropped, a setext heading's lines joined by `\n`, CR and NUL as `to_html` reads them); `start..end` the bytes of its lines in `src`, line ends included, so the text under it is `src.slice(h.end, next.start)`; `id` the id `ids` gives it (without `raw_html`) |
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

**Tables** (GFM 0.29's extension, rendered as cmark-gfm renders them): a paragraph's last line is the header when the next line is a delimiter row with as many cells (`---`, `:--` left, `--:` right, `:-:` center, between `|`s; the lines before the header stay a paragraph, a `\|` there written `|` as cmark-gfm writes it). Rows follow until a blank line or a line that starts another block (a quote, list item, heading, fence, rule or indented code; a `|` alone); a row needs no `|`, and a line of raw HTML is a row (shown as text, where cmark-gfm would start an HTML block). Cells are trimmed and rendered as inlines; `\|` is a `|` in a cell, in code spans too; a short row gets empty cells, a long one loses its extra ones; alignment is `align="left|right|center"` on `<th>` and `<td>`, and a table without rows has no `<tbody>`. As cmark-gfm does, a paragraph is asked once: when its first delimiter row does not match, no later one starts a table. Two differences from cmark-gfm: a table has at most 64 columns (a wider delimiter row starts none, which bounds the empty cells a row is padded with; see Cost), and a list whose item ends in a table without rows stays tight (cmark-gfm makes it loose).

```
| Flag | Means |        <table>
|:-----|------:|   ->   <thead>\n<tr>\n<th align="left">Flag</th>\n<th align="right">Means</th>\n</tr>\n</thead>
| `-v` | more  |        <tbody>\n<tr>\n<td align="left"><code>-v</code></td>\n<td align="right">more</td>\n</tr>\n</tbody>\n</table>
```

Tabs count to the next multiple of 4 columns. Containers (quotes and list items) nest at most 8 deep: a `>` or list marker that would open a ninth level is text of the eighth, and does not end its paragraph (`>>>>>>>>> a` is eight quotes around `<p>&gt; a</p>`). CommonMark sets no limit; none of its examples nests deeper than 4. For flanking, ASCII punctuation, Latin-1 and General Punctuation, currency signs and CJK symbols count as punctuation and NBSP and the space separators as whitespace; any other non-ASCII character counts as a letter (the spec uses all of Unicode's P and S classes).

Not supported, and shown as escaped text instead:

- raw HTML, inline or as a block: `<b>hi</b>` shows as `&lt;b&gt;hi&lt;/b&gt;` (but with `raw_html`, below)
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

## Heading ids

With `ids`, each heading gets GitHub's anchor, as kio's site (site/build.py) writes them: the heading's text as rendered (a link's text, code without its backticks, emphasis without its markers, tags dropped), lowercased; letters and digits of any script, `-` and `_` kept, a space or line end to `-`, anything else dropped. A repeat gets `-1`, `-2`, .. in document order, in quotes and list items too; a heading of punctuation only gets `id=""`.

```rust
markdown::to_html_with("# Tests\n## `kio test` -- flags!\n# Tests", markdown::Options { ids: true, raw_html: false })
// <h1 id="tests">Tests</h1>\n<h2 id="kio-test----flags"><code>kio test</code> -- flags!</h2>\n<h1 id="tests-1">Tests</h1>\n
```

`headings(src)` gives each its `id` from the same function. As build.py, a repeat may equal another heading's own slug (`# a-1`, `# a`, `# a` gives `a-1`, `a`, `a-1`), where GitHub would move on to `a-2`.

## Trusted raw HTML

> **`ids` on user input:** a post's `# config` becomes `id="config"`, which can collide with the page's own ids or shadow a global the page leaves undefined (`window.config`). GitHub prefixes user content's ids (`user-content-`); do the same when the source is not yours.

> **`raw_html` is for a source you trust, such as your own docs. Never turn it on for user input:** a post's `<script>` or `<img onerror=..>` then reaches the page as written. A server that renders what users write calls `to_html`.

With `raw_html`, CommonMark's HTML blocks pass through as written: kinds 1-5 (`<pre>`, `<script>`, `<style>`, `<textarea>`; `<!--`; `<?`; `<!X`; `<![CDATA[`) to the line that holds their end, kinds 6 (a block tag such as `<div>` or `<table>`) and 7 (any whole tag alone on its line) to a blank line. Kinds 1-6 end a paragraph, kind 7 does not; nor does kind 7 start a block where a lazy line may continue a paragraph (`> a\n<x>` is one quoted paragraph, as CommonMark 0.31.2 and commonmark.js read it; cmark-gfm 0.29 starts a block). Inline, tags, closing tags, comments, processing instructions, declarations and CDATA pass through. A line that starts an HTML block ends a table (in `to_html` it is a row). What stays: a link's scheme check (`[x](javascript:..)` is still `x`), escaping of text and code, and the nesting limit. `headings` reads without raw HTML: a heading inside a `<pre>` block is listed there though `to_html_with` shows it raw.

## Links and safety

A link's destination with a scheme (`[A-Za-z][A-Za-z0-9+.-]*:` before any `/`, `?` or `#`) other than `http`, `https` or `mailto` (any case) is not linked: the link's text is rendered without `<a>`, and an autolink stays text. So `[x](javascript:alert(1))` and `[x](data:..)` render `x`. A destination is percent-encoded as the reference implementation does (every byte outside `A-Z a-z 0-9 ; / ? : @ & = + $ , - _ . ! ~ * ' ( ) #` and not a valid `%XX`), then escaped, so a tab or control character a browser would strip from a scheme reaches it as `%09`, never as a scheme.

Every byte of input reaches the output escaped or as part of a tag the renderer writes; the tests check that over generated documents dense in markup characters. What stays the page's job: a `<title>` or any text you add around the output (use `escape`), a Content-Security-Policy, and deciding whether relative links and `mailto:` are wanted.

## Conformance

[testdata/spec.json](testdata/spec.json) holds the 479 CommonMark 0.31.2 spec examples this renders exactly (their expected HTML with `'` written `&#39;`, the one escaping difference); [testdata/excluded.txt](testdata/excluded.txt) lists the other 173 with the reason: raw HTML (69), reference links (63), images (23), entities (14), schemes other than http/https/mailto (4). With `raw_html`, 550 of the 652 are exact: the 479 and the 71 in [testdata/spec-raw.json](testdata/spec-raw.json) (the 69 of raw HTML, and 31 and 201, which hold some); the other 102 need reference links (62), images (23), entities (13) or other schemes (4). [testdata/gfm-tables.json](testdata/gfm-tables.json) holds the GFM spec 0.29-gfm's 8 table examples (198-205, from cmark-gfm's test/spec.txt at 0.29.0.gfm.13), all exact.

Tables were also compared with cmark-gfm 0.29.0.gfm.13 (`-e table`) on 36,000 generated documents dense in table lines, pipes, delimiter fragments and containers (1,621 with tables): every one renders as cmark-gfm does but 49 where a list holds an item ending in a table without rows (the tightness difference above) and 18 that differ without tables too (the library's CommonMark 0.31.2 rules against cmark-gfm's 0.29). The 35 tables of kio's site (307 rows) render as cmark-gfm renders them, byte for byte.

Raw HTML was also compared with cmark-gfm 0.29.0.gfm.13 (`--unsafe -e table`) on 9,000 generated documents dense in tags, block starts and ends, quotes and containers: 97 differ, each in one of these ways: a lazy line of kind 7 (above); a comment or declaration that CommonMark 0.31.2 reads differently from 0.29 (`<!-- a -- b -->`, `<!x ..>`); cmark skipping every `<!` construct after one comment fails to close, or a processing instruction with `?` before its `?>`; an HTML block of kind 1-5 left open at a list item's end, whose trailing blank lines are dropped here as a fence's are; images.

## Cost

**At most N = 8,000 fuel a byte of any input** (P25, LIB55, P26; LIB81 for tables), so a request's fuel for a post of at most B bytes is 8,000 x B plus the request's own (`--listen`'s 10M a request renders any 1,200 bytes). What a byte costs grows with nesting (up to 8 levels): a line is read at every level it reaches, most dearly a line indented by tabs that items strip column by column, and a blank line in a list 8 deep. Fuel per input byte, 4,000 bytes of each shape:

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
| tables: rows `\| c \| d \|` / cells with emphasis, code and links | 601 / 1,370 |
| tables 8 deep in quotes / in a list, a row a line | 869 / 779 |
| a table of 64 columns, rows of one cell (63 empty ones each) / in quotes 8 deep | 2,336 / 1,290 |
| two-line tables in items opened and closed by tabbed lines (`\t- a`, `\t  :-`, ...) | 4,904 |
| delimiter rows whose counts never match / 65 columns (no table) | 92 / 1,156 |

With both of `to_html_with`'s options (LIB82) a byte costs at most N too, measured on the same shapes and on raw HTML's: ids add 0-4% where there are few headings (the tabbed items 5,971 -> 6,065, the quoted ones 5,566 -> 5,694) and up to 2x where every line is one (`# a` lines 1,387 -> 2,640: each heading's text rendered again for its slug, numbered in a map); raw HTML changes only lines and text with a `<`:

| Input, with ids and raw HTML | Fuel a byte |
|---|---|
| comments, instructions, declarations or CDATA left open, inline / as a block | 410-714 / 27-29 |
| lines of `<x` in a paragraph / quoted 8 deep | 1,880 / 2,573 |
| items of `<t` (`- <t`) / of `<div>` | 2,433 / 1,559 |
| tables whose cells hold tags and comments | 840 |
| items opened and closed by tabbed lines holding `<t` lines (`\t- _`, `\t<t`, `_`, ``+ ` ``) | 4,955 |
| items of an empty heading then a lazy `<t` line (`- # `, `<t`): the costliest found | 5,707 |

A search over the markup alphabet with tags, comments and their ends, quotes and block tags added (12,000 shapes, three runs, both options on) found none above the tabbed items. A comment, instruction, declaration or CDATA that never ends is searched for past a start only up to its end's last place in the paragraph (`raw_ends`), so text of many `<!--` costs about what other text does (16 KB: 13M; read to the end from each start, 66M to 345M); a quoted attribute value needs no such bound, as each start brings the quote the search stops at. tests.grants holds `cost_with_both_options_is_within_n` (generated documents dense in nesting and raw HTML, at 38M / N bytes) and the left-open shapes (16 KB each) to 40M.

The costliest shapes come from a search over the markup alphabet (list markers and quotes at depths 1-12, tabs, `*`, `_`, `[`, `](`, backticks, blank and lazy lines), 4 KB each, random then hill-climbed (three searches of six runs, about 220,000 shapes); the worst found is 6,199, so N leaves a quarter. Every shape found is linear in the input: a closing backtick run is searched for to the end at most once per paragraph, spaces before a line end are dropped as they are read, and whether a line is a lazy continuation is decided once for every level: the first container that asks reads its lines once, keeping the containers open and whether a paragraph is (`lazy_keep`), and each line carries the answer to the containers inside. Tables cost little more than the paragraphs they were: a paragraph is asked for a table once, a header's cells are counted only when a delimiter row comes, and a short row's empty cells are one string built once a table for each cell count (64 columns at most, so a 2-byte row writes at most 63 cells); with tables the costliest shapes cost 0-2% more (tabbed items 5,889 -> 5,961), and a search over the alphabet with `|`, `:-`, `-:`, `\|` and delimiter rows added (4,500 shapes) found none above the tabbed items. tests.grants holds each test to 40M fuel: a property renders generated documents dense in nesting at 38M / N bytes each (4,750), so any that costs more than N a byte fails `libs/check.sh` (those generated cost under 4,000: the property fails at N = 3,000); the costly-shape tests (5.8 KB of the tabbed items, 6.5 KB of the quoted items' tabbed lazy lines, 10.8 KB of the deep quotes with items, 17.5 KB of the deep quotes' lazy brackets, 15 KB of a deep list's lazy lines, 9 KB of its blank lines, 16 KB of list, 12 KB of `*_`, 32 KB of backtick runs or hard breaks, 13 KB of a 64-column table padded, 6.9 KB of tables in tabbed items) fail when a change makes them dearer by a sixth to a half. `headings` is the block parse without rendering inlines: on kio-web search's 48 documents of kio's docs (1.1 MB) 42.5 M fuel against `to_html`'s 171.6 M (25%), on the board's posts 29% (86% on its 4 KB of tabbed list items, all block structure); the costliest shape costs it less than `to_html` (a test holds it to tests.grants' 40M at the size `to_html` takes 34.6M). Each heading's `id` (LIB82) adds 6% (kio-web search's testdata/docs: 73.5 M -> 77.9 M, `to_html` 211 M). Render once and keep the HTML; a server that takes untrusted Markdown sizes `--fuel` from its largest post and N.

## Tests

`kio test tests.kio --grants tests.grants` (`spec` is `testdata/`, read-only): 49 tests, 9 of them properties. The spec examples, CommonMark's and GFM's tables; tables as cmark-gfm renders them (paragraphs before them, alignments, what ends them, lazy lines and asked-once in quotes, items, 8 deep, 64 columns, padding); escaping; raw HTML as text; scheme safety (`javascript:`, `JavaScript:`, `data:`, `vbscript:`, a tab inside a scheme, an entity or `%3A` for the colon); attributes that cannot be broken out of (`"` in a destination, a title, an info string); a whole document; bounded nesting (8 and 9 levels of quotes, lists and both); emphasis that does not cross a link's bounds; cases the cheaper paths must render as the general ones; lazy lines in nested containers, decided alike at every level; the costly shapes above, within tests.grants' fuel; headings (the costliest shape within the same fuel, ATX closing `#`s, setext, fences and indented code, quotes and items, the ninth level, offsets with LF, CRLF, lone CR and NUL). With `to_html_with` (LIB82): the 550 spec examples and GFM's tables with raw HTML; HTML blocks of each kind, where they end, what they interrupt, lazy lines, in quotes, items and 8 deep, after a table and in a cell; inline raw HTML, what is not, code spans and emphasis around it, links still checked; heading ids (GitHub's cases, any script, repeats in quotes and items, none in code, empty, a tag in a heading), `Heading.id`; raw HTML left open within its fuel; the costliest shape with both options. Properties: `headings` lists what `to_html` renders, as many, each `text` rendering as its `<hN>` and the offsets at line starts in order, over the 479 spec examples and generated documents dense in headings and what hides them; no `<` or `&` in the output that the renderer did not write and no `<a href` with an unsafe scheme, over generated token documents and over any text; every tag closed in order, over generated documents dense in emphasis and links; plain text is one escaped paragraph; generated documents dense in nesting render within N fuel a byte, also with both options and raw HTML's starts and ends; text without `<` renders with `raw_html` as `to_html` renders it; `ids` only adds ids (without them the output is `to_html`'s), each `headings`' id and of anchor characters. [mutants](mutants): 95 wrong behaviours: of the cheaper paths (a short text's markup missed, spaces before a line end kept, a code span not found after a failed search, an opener left open between a match, a one-line item's lazy line or trim, DEL in a destination, an opener inside a link closed after it; lazy lines taken past a quote line or an item's content, a one-line document's item, lazy lines an item reads as content ending a paragraph as text), of deciding lazy lines once (a line that starts a block, a fence or an underline taken for a paragraph, a lazy line not read as an item's content; levels deciding again, a shortcut of lazy, blank or quoted lines turned off), of the nesting limit (a ninth level opened, by `parse` or on a line alone; a marker past it ending the paragraph), and of headings (a setext heading's lines, a quote's or item's lines counted from the wrong one, a heading alone at the container's start, headings in quotes or items left out, a line end or a CRLF miscounted) and of tables (alignment, a trailing `|`, an indented delimiter row, `\|` splitting or kept, the leading `|`, a lazy header's whitespace, 65 columns, what ends a table, a lazy delimiter row, asking a paragraph more than once, the header, the paragraph before it, a table taken for a paragraph by the lazy-line pass, padding from the wrong column, `<tbody>` without rows) and of `to_html_with` (an HTML block of kind 7 interrupting a paragraph or starting where a lazy line may, a block start taken as lazy or as a table row, a one-line item's block taken for text, tag names in their case, where kinds 1-7 end, in the lazy-line pass too, the left-open bound off or recomputed, `<!-->`, attributes without whitespace or with `=` unquoted, a block tag missing; ids keeping tags, entities or dropping other scripts, repeats unnumbered, a heading's raw HTML ignored), each failing a test.
