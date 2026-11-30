# `Log` lines a JSON-lines reader can use (H52)

libs/FRICTION.md 88: `log.write(s.to_json())` reaches the file as something other than JSON whenever the JSON holds a `\` (`{"msg":"say \"hi\""}` becomes `{"msg":"say \\"hi\\""}`) or a character JSON allows raw but the host escapes (U+2028 becomes `\u{2028}`, not ` `).

Today's escaping is specified in guide.md ("What a log line holds"), tested over every code point against the guide's table, with the guide's Python `unescape` run over every escaped character.

## The property every option keeps

No forgery: one `write` is one line (no raw LF or CR, nor U+2028/2029, which some readers break on), with no terminal control (C0, DEL, C1) and no bidirectional control (U+202A-E, U+2066-9) to reorder its display. Under `--listen` the request number is the host's, never the program's.

## Options

| | What a line is | Existing log bytes | Reversible | JSON reader |
|---|---|---|---|---|
| A. Spec only | today's escaping, documented | unchanged | yes, one rule (`unescape`) | must `unescape` first |
| B. `--log name=path:json` (opt-in) | a JSON value as written (tab/LF/CR between tokens as space, hidden characters in strings as `\uXXXX`, the same value); any other text as a JSON string | unchanged (new grants only) | the JSON value exactly; text and its JSON string (`hi`, `"hi"`) collide | `json.loads` each line |
| C. JSON-aware default | B's rule for lines that parse as JSON, today's for the rest | changes every JSON line holding `\` or a hidden character | no: `"a\nb"` (6 characters, JSON) and `"a` LF `b"` (text) write the same line, and a reader cannot tell which rule applied | `json.loads` lines that parse |
| D. Stop doubling `\` | `escape_shown`'s rule | changes every line holding `\` | no: `\n` text and LF write the same | still breaks on U+2028 etc. (`\u{2028}`) |
| E. JSON escapes in the default | ` ` for `\u{2028}` | changes lines holding a hidden character | yes | still breaks on `\` |

Tradeoffs:

- **No forgery**: holds in all five. A and B are tested (rng_clock_log.rs: every code point through `escape_line`; every code point inside four JSON shapes and adversarial lines through `json_line`, plus runs compiled and interpreted, the flag on stderr and a file, and `--listen`). C, D and E would need the same every-code-point test.
- **Readers**: B is the only option where a stock JSON-lines tool (jq, a log shipper) reads the file unchanged; A needs a 3-line unescape first.
- **Existing logs**: A and B change no byte of any existing grant's log; C, D and E are log format changes (the maintainer's call).
- **Audit log**: unaffected by every option. It has its own JSON encoder, and a `write`'s audit line records `"arg":"write"` and the byte count, never the text.

## Choices inside B (two-way doors, logged in open_questions.md)

- A `write` that is not one JSON value is written as a JSON string of its text, not refused: refusing needs a `LogErr` variant (caps.wit) or stops the run, and a log should not end a request. A reader that needs the distinction logs objects only.
- Under `--listen` a line is `{"req":N,"line":<value>}`: `req N: ` first would make the line not JSON, and dropping the number would let requests' lines mix untraceably.
- "One JSON value" is what serde_json parses: a number past f64, a lone surrogate escape (`"\ud800"`) or nesting past 128 is text.

## Recommendation

A and B, both done: the spec for today's lines, `:json` for JSON readers. Not C, D or E: each changes existing log bytes and C and D give up reversibility for no reader that B does not already serve.
