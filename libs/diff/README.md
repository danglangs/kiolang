# diff

Line and word diffs (Myers' shortest edit script), unified output as `diff -u` writes it, and a patch apply that refuses any mismatch. Pure; one file, `diff.kio`.

## Authority

None ([authority.txt](authority.txt)): every function computes on the strings it is given.

## Use it

```
# kio.deps beside your program, then `kio deps pin app.kio`
diff  ../libs/diff/diff.kio
```

```
mod diff;

fn main(input: Dir) -> Result<Str, Str> {
  let old = input.read("old.toml").map_err(|e| e.to_str())?.to_str();
  let new = input.read("new.toml").map_err(|e| e.to_str())?.to_str();
  diff::unified(old, new, diff::opts()).map_err(|e| e.msg)
}
```

[examples/review.kio](examples/review.kio) prints the patch between two versions of a config file after checking that it rebuilds the new one:

```
$ cd examples && kio run review.kio --dir input=data:ro
main : input read
...
Ok("--- old/app.toml\n+++ new/app.toml\n@@ -1,4 +1,5 @@\n name = \"app\"\n-port = 8080\n+port = 9090\n workers = 4\n-log = \"info\"\n+log = \"debug\"\n+debug = true\n")
```

## API

A line keeps its `\n` (`split_lines("a\nb")` is `["a\n", "b"]`), so a missing final newline is a difference like any other and round-trips.

| Item | Meaning |
|---|---|
| `enum Op { Keep(Str), Del(Str), Add(Str) }` | a line (or word token) kept, deleted from `a`, added from `b` |
| `lines(a, b, max_edits) -> Result<List<Op>, DiffErr>` | a shortest edit script; in each change the deletions come before the additions |
| `words(a, b, max_edits)` | the same over tokens: each run of whitespace (space, tab, CR, LF) and each run of other characters |
| `word_text(ops) -> Str` | `git diff --word-diff=plain`'s form: `the [-quick-]{+slow+} brown` |
| `unified(a, b, o: Opts) -> Result<Str, DiffErr>` | `--- from`, `+++ to`, then hunks as GNU and BSD `diff -u` write them; `""` when equal |
| `struct Opts { context, max_edits, from, to }`, `opts()` | 3 lines of context, 1,000 edits, names `a` and `b` |
| `apply(patch, a) -> Result<Str, PatchErr>` | `a` with the patch applied; `""` (no change) gives `a` |
| `split_lines(s)` | the lines as above |
| `struct DiffErr { msg }`, `struct PatchErr { hunk, line, msg }`, `err_text(e)` | `hunk 2 (patch line 9): ..`; hunk 0 is the header |

Hunks: changes with at most `2 * context` unchanged lines between them share a hunk; a header is `@@ -start,len +start,len @@`, `,len` left out when 1, and an empty range starts at the line before it (`@@ -0,0 +1,2 @@`). A line without a final newline is followed by `\ No newline at end of file`.

`max_edits` (1 to 4,000, `MAX_EDITS`) caps the deleted plus added lines after the common prefix and suffix are set aside: past it, `more than 1000 lines differ (a: 2400 lines, b: 2390): raise max_edits or diff smaller pieces`. The cap is what bounds the work (below). Before the Myers pass, the lines one side has more copies of than the other are counted (each is an edit in every script); when they alone pass the cap the diff is refused at once, with the same error.

`apply` reads `unified`'s format: `---` and `+++` first (any names), then hunks. Each hunk's context and deleted lines must equal the input at the line its header names, newline included: no offset, no fuzz, hunks in order and not overlapping, line counts as the header says. A refusal names the hunk and the patch line:

```
hunk 1 (patch line 4): line 2 of the input is `TWO`, the patch expects `two`
hunk 1 (patch line 5): the input ends at line 2, the patch expects `three`
hunk 1 (patch line 5): line 3 of the input is `three` (no newline at end), the patch expects `three`
hunk 2 (patch line 6): hunks out of order or overlapping (starts at line 1)
patch line 1: expected `--- from` and `+++ to` lines first
```

Not supported: `git diff` headers (`diff --git`, `index`, modes), several files in one patch, renames, binary files, fuzzy or offset application.

## Cost

Measured with `kio test --verbose` on generated 40-byte lines: about 860 fuel a line to split; two identical 1,000-line files 2.6 M (about 2,600 a line); 1,000 lines with 10 changed lines (20 edits) 6.2 M; with 100 changed lines 17 M, of which the Myers pass is 10 M and writing the hunks 1.6 M; `apply` of that patch about 4 M. The Myers pass costs about (N + M) times D plus D squared, where D is the edits between the first and last change, and keeps D squared / 2 integers for the backtrack: every line different at D = 1,000 is 225 M fuel and 7 MB, at the 4,000 cap 3.4 G fuel and 87 MB. A diff refused by the count costs only the split and the count: 2,000 lines with 1,600 changed against a cap of 1,000 took 241 M fuel to refuse before LIB34, 16 M now (most of it building the test's texts). Lines that only moved (the same lines in another order) are not caught by the count and still run the pass to the cap. A `--listen` request's 10 M fuel holds a diff of a few hundred lines with a few changes; pass a smaller `max_edits` there.

## Tests

`kio test tests.kio`: 11 tests, 4 of them properties. Unified output equal to `diff -u --label a --label b` (macOS's BSD diff) for one change, two hunks, a merged hunk at exactly six lines apart, changes at both ends, an insertion, empty sides, and missing final newlines on either or both sides, each patch applying back; context 0 and names; Myers' ABCABBA/CBABAC at 5 edits; the cap's errors; every `apply` refusal. Properties over generated texts (lines from a small alphabet, so they repeat): `apply(unified(a, b), a) == b` at any context; the ops rebuild `a` and `b` and their edit count is `n + m - 2 * LCS` (a table on the side); `words` rebuilds both; a diff is refused exactly when its shortest script passes the cap, whether the count or the pass decides. [mutants](mutants): 17 wrong behaviours, each failing a test.
