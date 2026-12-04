# Writing release notes

Each GitHub release's notes, and its section in [upgrading.md](upgrading.md), have these parts:

1. One line: what the release is for.
2. The changes, one bullet each: what a user can now do or must know.
3. **Upgrading**, always present (`None breaking.` when so). One entry per change a program, a grants file or a script could notice:
   - what changed, and how a program finds out: a check error, an `Err` it did not get before, a different exit code, different output;
   - a command that lists every place to look (`grep -rnE '..' --include='*.kio' .`), and what it misses (SQL in a variable, a call split over lines);
   - the fix.

   Each break is its own line, `Breaking [SURFACE] ..`, SURFACE one of `lang`, `caps`, `cli`, `exit`, `json`, `audit`, `libs` ([the promise](upgrading.md#what-kio-promises)); a text page, message or hint change goes on a `Scripts:` line instead. `python3 tools/upgrading-check.py` checks it.

Always check, and write an entry for each that applies:

| Change | Why it needs an entry |
|---|---|
| A new variant of an enum programs match (`HttpErr`, `DbErr`, `IoErr`, ..) | A `match` without `_` stops checking, which the checker names; a `_` arm takes the new case silently, so the cases that used to reach another arm (`Denied`) now reach `_`. Name the old variant and grep for its arms |
| A method that now refuses what it accepted | The program gets an `Err` its error handling may hide (a 500, a 404). Grep for the calls; name the audit line's `result` and `hint` |
| An exit code of `kio check`, `test` or `review` | CI scripts that treat 3 or 1 as failure change verdict |
| Fuel or peak memory moved over 1% on the bench gate | A test or `--listen` request near its `--fuel` or `--memory` may stop |
| A default limit or a grant's meaning | Name the flag that restores the old behaviour, if any |

## Tagging and publishing

1. The release commit, on main, renames upgrading.md's `## Unreleased` to `## X.Y.Z` (`python3 tools/upgrading-check.py` passes). Wait for its `ci`, `libs` and `upgrade` runs.
2. Write `notes.md`: parts 1 and 2 above, short (the details and the Upgrading entries come from upgrading.md). `git tag -a vX.Y.Z -F notes.md && git push origin vX.Y.Z`. `python3 tools/release-notes.py vX.Y.Z` prints the notes as they will be published: the tag's message, then the section, its links pointing at the tag's docs/.
3. release.yml (`publish`, REL9) uploads the archives and both sha256 files to a draft, then publishes it, Latest only when no `v*` tag is higher, if `build`, the Linux `reproduce` (the macOS one is reported in the body, not blocking) and `load` passed and the commit's `push` runs of `ci`, `libs` and `upgrade` succeeded (waiting up to 60 minutes for them). A lightweight tag, a tag message that is only its name, or a missing section also stop it.
4. When it stops, the draft's body names each failure and the job is red. A `load` that is inconclusive (the previous release itself unsteady on the runner, [perf.md](perf.md#per-release)) says re-run, not regression. Fix or re-run what failed, then "Re-run failed jobs" on the release run: it checks again, rewrites the draft's body and publishes. A failure needing a new commit needs a new version.

A dry run, `gh workflow run release.yml --ref main -f commit=SHA [-f tag=vX.Y.Z] [-f message="$(cat notes.md)"]`, does the same against a draft `dry-run-RUN_ID` (no tag is made) and prints the publish command instead of running it; `gh release delete dry-run-RUN_ID --yes` afterwards.
