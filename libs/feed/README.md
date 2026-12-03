# feed

Atom (RFC 4287) and RSS 2.0 documents from a feed and its entries, in the order given. Times go through datetime (RFC 3339 for Atom, RFC 822 for RSS, through `datetime::format_imf`), links are checked through url, and every text and attribute is XML-escaped. Uses datetime and url. One file, `feed.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)); the caller reads the threads and serves the document.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio` (adds datetime and url)
feed  ../libs/feed/feed.kio
```

A board's `/feed.xml`: its latest threads as Atom ([examples/board.kio](examples/board.kio), `cd examples && kio run board.kio --dir input=data:ro`).

```
mod feed;

fn feed_xml(threads: List<Thread>, now_ms: Int) -> Result<router::Response, router::Response> {
  let site = "https://board.example/";
  let f = feed::Feed { id: "tag:board.example,2026:feed", title: "The board", link: site, updated_ms: now_ms, author: Some("The board") };
  let es = threads.map(|t| feed::Entry {
    id: "tag:board.example,2026:thread-" + t.id.to_str(), title: t.title, link: site + "t/" + t.id.to_str(),
    updated_ms: t.updated_ms, summary: t.first_post, content_html: None });
  let xml = feed::atom(f, es).map_err(|e| router::text(500, feed::err_text(e)))?;
  Ok(router::respond(200, "application/atom+xml; charset=utf-8", xml.to_bytes()))
}
```

## API

| Item | Meaning |
|---|---|
| `struct Feed { id, title, link, updated_ms, author: Option<Str> }` | the feed: `id` any non-empty text kept as given (Atom wants an IRI such as `tag:board.example,2026:feed`; not checked), `link` its page (http or https), `updated_ms` Unix milliseconds |
| `struct Entry { id, title, link, updated_ms, summary: Option<Str>, content_html: Option<Str> }` | one entry; `summary` plain text, `content_html` HTML carried escaped |
| `atom(f, entries) -> Result<Str, Error>` | an Atom document: `<updated>` as `2026-11-29T12:00:00Z`, `<summary>`, `<content type="html">`, `<author><name>` |
| `rss(f, entries) -> Result<Str, Error>` | an RSS 2.0 document: `lastBuildDate` and `pubDate` as `Sun, 29 Nov 2026 12:00:00 GMT`, `<guid isPermaLink="false">` from the `id`, `<description>` the summary, `<content:encoded>` the HTML, `<dc:creator>` the author |
| `xml_escape(s) -> Str` | `&` `<` `>` `"` `'` as `&amp;` `&lt;` `&gt;` `&quot;` `&#39;`, and the characters XML 1.0 forbids dropped (below) |
| `struct Error { at: Option<Int>, msg }`, `err_text(e) -> Str` | `at` is the failing entry's index, `None` for the feed; `entry 2: link `ftp://x`: the scheme `ftp` is not http or https (at byte 0)`, `feed: id is empty` |

## Rules

- **Order.** Entries are written in the order given; the library does not sort or cut. Sort newest first and take the latest 20 before calling.
- **Refused, nothing written.** The feed is checked first, then each entry in order, each by id, link, time; the first failure is the error. An empty `id`. A `link` that `url::parse_http` refuses (not http or https, no host, user info). An `updated_ms` outside the years 0000 to 9999 (RSS: 0001 to 9999, as RFC 822 has no year 0), which RFC 3339 and RFC 822 cannot write (a far-future or negative `Int` is refused, not wrapped).
- **Time.** Milliseconds are dropped toward the past (`1999` is `00:00:01`). The epoch is `1970-01-01T00:00:00Z` and `Thu, 01 Jan 1970 00:00:00 GMT`.
- **Escaping.** Every text goes through `xml_escape`, every attribute value too (the `href`), so text cannot end an element or an attribute. Dropped as XML 1.0 `Char` forbids: the C0 controls except tab, LF and CR (U+0000 to U+0008, U+000B, U+000C, U+000E to U+001F) and U+FFFE and U+FFFF (a `Str` has no surrogates). DEL and the C1 controls are allowed by XML and kept. The links are checked by url and escaped, not normalized.
- **HTML.** `content_html` is escaped text the reader renders as HTML: a feed reader must sanitise it, so give it only HTML you trust (libs/markdown's output, libs/template's escaped output).
- **Atom author.** `author: None` writes no `<author>`; RFC 4287 wants one on the feed or on every entry, which readers tolerate. RSS writes `<dc:creator>` for each item from the feed's `author`.
- **RSS channel.** RSS requires a `<description>`; a `Feed` has none, so it is the title.

## Tests

`kio test tests.kio`: 15 tests. Both documents byte for byte; a strict well-formedness reader in the tests (tags nest and close, quotes balance, every `&` an entity, no forbidden byte; it refuses malformed text itself) over each output, a hostile text (`</title><x a="1">&'` and controls) in every field, and a 20-entry feed; Python's `xml.dom.minidom` parses the real thing in kio-web's test.sh. Escaping of each special character and of every forbidden C0 control, U+FFFE and U+FFFF with their neighbours (U+FFFD, U+FFBE, U+10000) kept; the epoch, 1969, 9999-12-31T23:59:59 and year 0 (Atom only), each month's name; the RSS dates over a spread of 18 instants, written before they moved to `datetime::format_imf` and unchanged since; refusals past year 9999 or before 0 (RSS: before 1), of `i64`'s limits, each non-http link, an empty id, with the index and the order the checks run; an entry with no summary or content; entries in the given order; ids as given. [mutants](mutants): 54, all killed. [examples/board.kio](examples/board.kio) has 2 more.

## Cost

Linear in the text: a 20-entry Atom feed (a 16-byte title and summary, a 20-byte HTML body, a 40-byte link each) measured 0.93 M fuel, about 46,000 an entry, of which `xml_escape` is about 3,000 a call (some 45 fuel a byte) and each link's `url::parse_http` about 7,000; the default `--listen` request has 10 M, so a latest-20 feed is about a tenth of it.
