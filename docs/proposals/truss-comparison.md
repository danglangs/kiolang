# kio and Truss on one component (TR1)

2026-12-03. Truss: [finiteloop/truss](https://github.com/finiteloop/truss) at `c994ebd1fff91283482e9e2dc60bd666aae9a1d3` (Truss 1.0.0). kio: main at `f491cfb` (0.1.29, contracts L54/C30/H73/C32). One agent (Opus 5.5) wrote both, in one session, from [the requirement](truss-comparison/requirement.md), which was saved first.

**Read the effort numbers with this bias:** the author knows kio and had just read libs/jobqueue's `after_failure`/`backoff` and their contracts; Truss was new (its README, chapters 1, 4, 7, 9, 10, 12, the package-author skill and fixtures were read for this task). Effort below is the author's tool calls and wall time per language, not a controlled study.

## The component

flow's job-state transition: `backoff(attempts)` = `base * 2^(attempts-1)` capped at `max_backoff`, never overflowing; `after_failure(attempts, now)` = `Dead` exactly when `attempts >= max_attempts`, else `Retry`, next time `now + backoff`, so within `[now, now + max_backoff]`. Change R1: a `min_delay` floor on every delay.

| | kio | Truss |
|---|---|---|
| Files | [kio/retry.kio](truss-comparison/kio/retry.kio), [kio/tests.kio](truss-comparison/kio/tests.kio) | contract [retry.truss](truss-comparison/truss/packages/tr1/retry/1.0.0/retry.truss), provider [retry_loop.truss](truss-comparison/truss/packages/tr1/retry-loop/1.0.0/retry_loop.truss), app [main.truss](truss-comparison/truss/main.truss) |
| Spec form | `#[requires]`/`#[ensures]` on each function; doubling as a recursive clause (`result == (2 * doubled(s, attempts - 1)).min(cap)`) | `contract` with a ranked `model function delay` (the math, separate from the code); one `ensures` per function |
| Evidence | a property (100 cases) whose oracle is the contracts, plus one example test | `truss check` proves every clause, trap freedom and `terminates` for all inputs meeting `requires`; loop invariants and a ranked lemma (`delay_stays`) in the proof |
| API | `Settings` struct | scalar parameters: a model-function call in a clause takes named places, not record fields (`delay(s.base_ms, ..)` is refused) |

## Measurements

Lines are non-blank, non-comment. Spec: clauses, model functions and spec-only helpers (`valid`, `LIMIT`). Proof: lemma, invariants, `proof {}` blocks, a private helper's contract needed by the proof.

| | kio v1 | Truss v1 | kio R1 | Truss R1 |
|---|---|---|---|---|
| Types | 3 | 2 | 3 | 2 |
| Specification | 12 | 20 | 15 | 22 |
| Implementation | 12 | 20 | 15 | 25 |
| Proof | 0 | 21 | 0 | 24 |
| Tests | 18 (1 property, 1 example) | 8 (examples in `main`) | 21 | 9 |
| Effort, first version | 3 tool calls, ~1 min | ~38 tool calls, ~5 min | | |
| Effort, change R1 (lines +/-) | | | 1 call, ~1 min (30) | 2 calls, ~1 min (44); 1 failed try |
| What is checked | clauses on every call in tests: 100 generated cases (attempts < 80, now < 10^12) + 1 example | every clause for every admitted input; no overflow or trap; termination; callers' `requires` at compile time | same | same |
| Check time | `kio test` 0.17 s | `truss check` 1.6 s | | |
| Run cost, 10 M `after_failure` calls | 0.17 s (612 fuel a call); `--contracts` 0.83 s (2,572 fuel a call, x4.2) | 0.36 s native; contracts erased | | |
| Toolchain setup | `cargo build --release -p kio` from a warm target: 55 s | `tools/install-truss.sh`: failed on the default rustc (1.88 nightly, `slice_as_chunks` unstable); with Rust 1.99.1: 90 s wall, 186 s CPU, 3.2 GB peak RSS (bootstrap, two self-hosted builds, proof replay, byte-identical rebuild) | | |

Of Truss v1's ~38 calls, ~30 went to finding forms its checker does not accept, each reported only as `invalid function declaration` or `malformed or unsupported proof expression` at the declaration or clause, with no hint: a model function outside a `contract` block; records inside one; `to`/`from` as parameter names; a second `ensures` on one function; a model call with a record field argument; `result.state == Dead` inside an `if` (a `match` works); a non-ranked model function calling a ranked one (R1). Once the forms were accepted, the proof itself (invariants, the lemma, two `unfold`s) passed on the first run. kio's 3 calls had no refusal. Both first drafts looped ~2^64 times for `base = 0`; the `d == 0` exit was added to both (2 more calls) after reading the Truss draft's loop, not from a tool (B5 below).

## Planted bugs

Same edit in both, on the R1 version. kio: `kio test tests.kio`, and `kio review new/tests.kio --base old/tests.kio` (a `main` added for review). Truss: `truss check .` (and `truss run .`).

| Bug | kio `kio test` | kio `kio review` | Truss `truss check` |
|---|---|---|---|
| B1 limit `>=` -> `>` | caught: property and example, `ensures (result.state == State::Dead) == (attempts >= s.max_attempts)`, `attempts = 5, s.max_attempts = 5` | exit 1, the violation on the page | caught: "postcondition is not established on every return" at the `match result.state` clause, "returning here" at the exit |
| B2 backoff one over its cap (`min(cap + 1)` / `d = cap + 1`) | caught: `doubled`'s bound, `result = 5001` | exit 1 | caught: "loop invariant is not preserved", `base <= d and d <= cap` |
| B3 hard cap of 5 attempts inside the limit | caught by the property only (the example passes): `attempts = 5, s.max_attempts = 9` | exit 1 | caught: postcondition, the `match` clause |
| B4 (extra) value inside the bounds: attempt capped at 10 for the delay | caught by the property: `ensures result.next_ms == now + backoff(s, attempts)` | exit 1 | caught: postcondition, the `delay` clause |
| B5 (extra, not functional) drop the `d == 0` early exit: `base = 0` loops ~2^64 times | caught by the example only: out of fuel (10^10) | (not run) | **accepted**: `terminates` is proved; the example run did not finish in 2 min |

`kio review --mutants 500` on the final kio version (base: v1): 33 sites, 28 killed, every body mutant among them (the example killed 26: 23 by a clause, 3 out of fuel; the property 2, by a clause); survivors: `LIMIT` + 1 (the 2^62 boundary is not tested) and 4 clause weakenings (`&&` -> `||`, `>` -> `>=` inside a clause), which no test can fail. Truss has no mutation tool; its evidence for the same question is the proof.

## Conclusion

On this component both toolchains caught all three required bugs and B4. The difference is what stands behind "caught":

- **Truss is stronger** where it proves: every clause for every input in the precondition, overflow and termination included, at no run cost; the doubling is specified by a model function independent of the code, where kio's clauses restate it (`doubled` names itself, `next_ms == now + backoff(..)` repeats the body); a caller's `requires` is checked at compile time (`main` calling `backoff(.., 0)`: "call precondition is not established", pointing at the clause). kio's evidence is 100 cases in bounded ranges plus one example.
- **kio is stronger** in cost to write and change (3 calls against ~38 here, with the familiarity bias above), in clause expressiveness (structs, several `ensures`, `==` on enums and `Bool`), in diagnostics (each violation names the clause, the values and a fix; Truss named no reason for a refused form), in setup (55 s against 90 s and 3.2 GB), and on B5: proved termination did not stop a 2^64-step loop, while fuel failed the example that reached it.

What kio should take, by contracts.md stage:

| Stage | Take | Measured reason |
|---|---|---|
| 3 (proved fragment) | spec-only model functions, so a clause states the math instead of calling the function it specifies; ranked definitions with `unfold` | kio's clauses here restate the body; Truss's `delay` is 6 lines and caught B4 by proof |
| 3 | loops stay out of the first fragment, as planned | `backoff` needed 3 invariants, a decreasing measure and a 14-line ranked lemma: 24 of Truss's lines are proof for 25 of code |
| 3 | every refusal says why and names the fix ("not in fragment (why, at span)") | ~30 of Truss's 38 calls went to unexplained refusals |
| 3 | keep fuel beside any termination proof | B5: termination proved, run unbounded in practice |
| 4 (across calls) | Truss's contract/provider split as the model: the caller (`main`) used only the contract, its `requires` checked statically | as specified in contracts.md stage 4; Truss does it today |
| 5 (bound to the library) | the lock's separate digests for contract and provider (`contract Retry tr1/retry 1.0.0 <manifest> <source>`, `provider ..`) | the shape stage 5's evidence needs; not exercised further here |

Not measured: token counts (only tool calls and wall time), a second author, a larger component, Truss's `proof update`/`package.proof` replay for a published provider, Linux.

## TR2: the same component, proved (2026-12-28, kio 0.1.40)

TR1's R1 kio version, copied to [kio-prove/](truss-comparison/kio-prove/retry.kio) and changed only to be proved: two `#[invariant]`s on `doubled`'s loop, and the clauses that called `doubled` or `backoff` now call `delay`, a loop-free spec helper stating the requirement's closed form, `min(base_ms * 2^(attempts - 1), max_backoff_ms)`. Body and tests unchanged; a 2-line `main.kio` (`mod retry;`) for `kio check`. Same author and bias as TR1; Truss numbers are TR1's, not re-run.

| | kio TR2 (proved) | Truss R1 (TR1) |
|---|---|---|
| Types | 3 | 2 |
| Specification | 83 (TR1's 15, plus `delay`: 68, one branch per power of two) | 22 |
| Implementation | 15 | 25 |
| Proof | 2 (invariants) | 24 |
| Tests | 21 (unchanged) | 9 |
| Effort, from TR1's R1 to proved | 17 tool calls, ~10 min (3 calls were tool plumbing; ~4 min was prover runs); 2 failed spec forms | ~38 calls, ~5 min (first version), then R1 2 calls |
| What is checked | `kio check --prove`: every clause and invariant for every input meeting `requires`, no overflow, no index out of bounds, every call's `requires` (334 obligations, all proved); `kio test` as TR1 | every clause for every admitted input; no overflow or trap; termination; callers' `requires` |
| Check time | `kio check --prove` 22 s (max rlimit 1,611,342, `doubled`'s ensures 3; invariant 1.2 preserved 402,811); `kio test` 0.19 s | `truss check` 1.6 s |
| B1 limit `>=` -> `>` | prove: refuted, ensures 1 of `after_failure`, `max_attempts = 2, attempts = 2`; test: both fail | caught |
| B2 one over the cap | prove: refuted, invariant 1.1 not preserved at `base_ms = 2, max_backoff_ms = 3, attempts = 2` (132 lines resting on it unknown); test: both fail, the invariant | caught |
| B3 hard cap of 5 attempts | prove: refuted, ensures 1, `max_attempts = 23, attempts = 22`; test: the property only | caught |
| B4 attempt capped at 10 for the delay | prove: refuted, ensures 2 (`delay`), `attempts = 16`; test: the property only | caught |
| B5 drop the `d == 0` exit | prove: all 334 proved, exit 0 (partial correctness); test: the example out of fuel | accepted (`terminates` proved) |

Obligations per function: `doubled` 197, `backoff` 66, `after_failure` 71. 318 of the 334 are overflow lines for operators inside clauses and invariants, 295 of them `delay`'s (its 62 multiplications, at each of the 4 clauses that unfold it). Each refuted line came with the values and a test to paste.

What is still unproved, and why:
- Termination: `doubled`'s loop is "not proved to end (fuel bounds it)", by design; B5 shows the same gap as Truss's from the other side (kio's proof passes, fuel stops the run).
- The spec costs 68 lines where Truss's ranked `delay` is 6: the fragment has no recursion or `pow`, so 2^k is one branch per k. Two shorter forms (a 63-entry table of powers, with `/` and without) left the loop's step, `delay(i + 1)` from `delay(i)`, unknown: z3 spent its rlimit (5,000,000) on `base_ms * p` with `p` indexed, which is nonlinear; the chain is linear and proves in 0.4-1.6 M.
