# xml

Whether a text is a well-formed XML 1.0 document, and if not, the first error and its byte. No tree, no DTD, no namespaces: a check for what a program writes (a feed, a sitemap) or is given. One file, `xml.kio`.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)).

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
xml  ../libs/xml/xml.kio
```

```
mod xml;

fn checked(doc: Str) -> Result<Str, Str> {
  xml::check(doc).map_err(|e| "feed.xml: " + e.what + " (byte " + e.at.to_str() + ")")?;
  Ok(doc)
}
```

[examples/lint.kio](examples/lint.kio) checks each `.xml` file in a directory and names the line (`cd examples && kio run lint.kio --dir input=data:ro`):

```
config.xml:5: `</config>` closes `<db>` (byte 74)
feed.xml: ok
rss.xml:5: `&` starts no reference; write `&amp;` for a literal `&` (byte 87)
```

## API

| Item | Meaning |
|---|---|
| `check(text: Str) -> Result<(), XmlErr>` | `Ok` for a well-formed document, else its first error |
| `struct XmlErr { at: Int, what: Str }` | `at` the byte offset of the error, `what` names it: `` `</b>` closes `<a>` ``, `DOCTYPE is not supported` |

## Rules

XML 1.0 without a DTD:

- **One root element**, with only whitespace, comments and processing instructions before and after it. A leading byte order mark is allowed. The XML declaration (`<?xml ..?>`) only first in the document (after any byte order mark); its contents are not checked. A processing instruction whose target is `xml` in any case is refused anywhere else.
- **Tags.** Every start tag is closed by the end tag of its name (`</a >` may have space), or is an empty-element tag `<a/>`.
- **Attributes.** `name="value"` or `name='value'`, space around `=` allowed, a space between attributes, each name once per element. A value holds no `<`; its `&` starts a reference.
- **References**, in text and values: `&amp;` `&lt;` `&gt;` `&quot;` `&apos;`, and `&#N;` or `&#xH;` (lower-case `x`) naming a character XML allows. Any other entity is refused (there is no DTD to declare it), and so is a `&` that starts none.
- **Text** holds no `<` (write `&lt;`). `]]>` in text is not refused.
- **Comments** `<!-- .. -->` hold no `--`; **CDATA sections** `<![CDATA[ .. ]]>` only inside the root; **processing instructions** `<?target ..?>`.
- **`<!DOCTYPE`** is refused: "DOCTYPE is not supported". Any other `<!` that starts no comment or CDATA section is refused.
- **Names** start with an ASCII letter, `_`, `:` or any non-ASCII character, then those, digits, `-` and `.`.
- **Characters.** The C0 controls but tab, LF and CR, and U+FFFE and U+FFFF, are refused anywhere (`control character U+001B is not allowed in XML`). A `Str` is UTF-8 without surrogates, so nothing else needs checking.

**The first error** is the structural error a reader meets first, unless a forbidden character comes before it or at its byte. Something left open (an element, a tag, a value, a comment, a CDATA section, a processing instruction) is found at the end of the text: `at` is its length and `what` names where it began, `` `<b>` at byte 3 is not closed ``.

## Tests

`kio test tests.kio`: 16 tests. Each rule, valid and invalid, every invalid one asserting `at` and `what`: one root, tags matching (case-sensitive), attributes (unquoted, duplicate, unspaced, unclosed, `<` in a value), the five entities, decimal and hex references at each edge of `Char` (U+001F, U+D800, U+DFFF, U+FFFE, U+110000, an overflowing one), comments with `--`, CDATA in and outside the root, the declaration's place, DOCTYPE, names, every C0 control, which error comes first; 3 properties: every Atom and RSS document libs/feed writes from generated entries checks, text through `feed::xml_escape` checks in content and in both kinds of quoted value, and any text gives `Ok` or an error inside it. [mutants](mutants): 69, all killed. [examples/lint.kio](examples/lint.kio) has 2 more.

## Cost

Linear in the text: a 100 KB Atom feed from libs/feed (143 entries, each with a summary and an HTML body, so many `&lt;` references) checks in 12.7 M fuel, about 127 fuel a byte. Plain text costs about 57 a byte (two scans: forbidden characters, then markup); on top of that a reference about 500, a start and end tag pair about 3,200, an empty element with one attribute about 2,900. `--listen`'s 10 M fuel a request checks about 78 KB of such a feed.
