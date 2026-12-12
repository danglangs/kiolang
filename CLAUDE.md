# Working on kio

kio is a capability-typed language for code AI agents write: the code names what it needs (`input: Dir`), the operator grants it (`--dir input=/data`), nothing else is reachable. Goal: a general-purpose language for the agentic world, where agents write and review code with people minimally in the loop: the language and host enforce authority, side effects, audit, sandboxing and observability out of the box and deterministically; near-native, memory and capability safe.

**Start here:** [docs/status.md](docs/status.md) (where work stands, what is next, what waits on the maintainer).

## Where things are

| Question | File |
|---|---|
| The language | docs/language.md |
| Every flag and grant, by example | docs/guide.md |
| Architecture, trust boundary, state, memory model | docs/design.md |
| The sandbox interface (the one hand-written contract) | caps.wit |
| Tasks: language, host, web, compiler | docs/{lang,guest-host,web-support,compiler}-todo.md |
| Decisions taken without review, and how to undo each | docs/open_questions.md |
| Speed, gaps, direction | docs/roadmap.md, docs/perf.md |

```
lang/    parser, checker, lowering to IR, interpreter (the test oracle). No dependencies.
host/    the `kio` binary: check, compile, run in Wasmtime; grants, limits, audit log, --listen, mcp, test, review
runtime/ compiled kio's runtime library (no_std), built to runtime.wasm
codegen/ IR to Wasm, appended to runtime.wasm, wrapped as a `compiled` component
prove/   contract proofs over lang's IR (contracts.md stages 3-4): fragment, SMT-LIB obligations, the pinned z3 run (prove/SOLVER). `lang` only; `kio check --prove` and `kio review` use it.
tools/capgen  generates lang/src/caps_gen.rs from caps.wit
```

## Principles

- **Every construct earns trust.** Ask of each new feature: what important decision can a person now make confidently without reading the implementation, and what independently establishes that confidence (the checker, the host, a reproducible run; not another agent)? A feature that cannot answer waits ([trust.md](docs/proposals/trust.md)).
- **Every resource is a grant.** A directory, host, socket or store is a capability: a `main` parameter, granted on the command line, enforced and logged by the host. For a new feature, first ask "is this a grant?"; prefer a capability and a `kio run` flag over a new command, mode or construct.
- **The host is the security boundary.** It enforces every rule itself and never trusts compiled code or the checker.
- **Errors teach.** Every diagnostic says what is wrong, at the exact span, with a hint naming the fix, as rustc does. Tests assert hints.
- **The interpreter is the reference** for the compiler and its test oracle (native only, never shipped from C5): compiled code must match it. A language feature lands in the interpreter first, and its compiler task is pinned before the language task counts as done.

## How to work

1. **Pin before building.** A task in a `*-todo.md` states signatures, rules, error cases and "Done:" tests before any code. Split anything that spans two passes or grows large. Exception: a fix for an undisclosed security finding is pinned in a private, untracked file; its commit adds the `*-todo.md` entry with spec and result.
2. **Delegate scoped work.** Well-pinned, mechanical tasks go to a cheaper model; shape-setting or subtle work (IR, codegen, security reviews) to a stronger one. Workers report ambiguities; they do not settle design.
3. **Review every diff** before it is committed or pushed. Iterate on code later tasks inherit. Security-relevant changes get an independent adversarial review.
4. **Decide two-way doors yourself.** Pick one, continue, and log it in docs/open_questions.md: question, choice, how to undo.
5. **Ask the maintainer only about one-way doors:** changes to caps.wit, language semantics programs would rely on, a new dependency in `lang`, anything published. Ask with a small diagram or example and a recommendation.
6. **Commit per task** with the task id in the message. Record a one-line result (with numbers, for performance work) in the task entry, and update docs/status.md.
7. **Docs before every push:** re-read README and docs for anything the change made stale.

## Style

- **Code:** minimal and easy to review line by line. Straightforward control flow; only the abstractions the task needs. Comments only where they add information.
- **Docs:** shorter still. Concrete decisions and acceptance criteria; no filler, no restating other docs.
- **Talking to the maintainer:** short. Tables, small ASCII diagrams and examples over prose. A decision request gives the options, the tradeoff and a recommendation.

## Rules

- Commits use the repo's configured git identity; never change `user.email`. No `Co-Authored-By` or AI-attribution lines in commits or PRs.
- Stage named files; never `git commit -a` or `git add .` while other work is in the tree.
- Releasing: the release commit renames upgrading.md's `## Unreleased` to `## X.Y.Z`; once its `ci`, `libs` and `upgrade` runs are green, `git tag -a vX.Y.Z -F notes.md` (headline and changes, [docs/release-notes.md](docs/release-notes.md#tagging-and-publishing)) and push the tag; release.yml publishes, or leaves a draft naming what failed.
- Never hand-edit `lang/src/caps_gen.rs`: `cargo run -p capgen` (CI checks it).
- Parallel agents use separate `CARGO_TARGET_DIR`s, and never build a crate another agent is editing.

## Build and test

```
rustup target add wasm32-unknown-unknown
cargo fmt --check && cargo clippy --all-targets -- -D warnings && tools/test.sh   # quick loop (~2 min; first lints docs/upgrading.md)
KIO_FULL=1 cargo test                   # full loop: the heavy suites at CI's counts
KIO=target/release/kio libs/check.sh --changed   # changed libraries, a third of the mutants; KIO_FULL=1: all
cargo clippy -p runtime --target wasm32-unknown-unknown --features test-heap -- -D warnings
cargo build --release -p kio            # target/release/kio
KIO_TEST_HEAP=1 cargo test ...          # compiled code on the test-heap runtime (poisoned frees, checked counts)
KIO_Z3=$(tools/install-z3.sh) cargo test ...   # install-z3.sh fetches once to ~/.kio/z3-4.15.3/z3 and prints the path; the prover's solver tests (and the surface golden's proof keys): skipped without the pinned z3, failed under CI
KIO_Z3=$(tools/install-z3.sh) cargo test -p prove   # the solver's answers (skipped without KIO_Z3; CI requires it)
KIO_BLESS=1 KIO_Z3=$(tools/install-z3.sh) cargo test -p kio --test surface   # record an added flag or key in host/tests/surface.golden; a removed one needs a `Breaking [TAG]` line in upgrading.md
```

kio-web (github.com/danglangs/kio-web) has its own tests: `KIO=path/to/kio ./test.sh`.

**Keep the loop fast and lean** (wall time and machine load both count):

- A new `CARGO_TARGET_DIR` starts as a copy-on-write clone of a warm one, never empty: `cp -c -p -R <warm target> <new target>` (APFS, instant). `-p` keeps the artifacts' build times: without it they look newer than sources written before the copy and cargo skips the rebuild (an L53 merge ran 39 tests against a stale `lang`). Only kio's own crates then rebuild (measured: 3 crates, 61 s, against a full Wasmtime build).
- Builds and tests run under `nice -n 10`; at most two agents build at once.
- Delete a task's target dir when the task is done.
- Do not run the same suite twice for one change without a reason; a docs-only change needs no build.

Gotchas: on macOS `sed -i ''` and there is no `timeout`; after a `sed` edit run `cargo fmt`; a shell `EXIT` trap under `set -e` needs `wait $pid || true`.
