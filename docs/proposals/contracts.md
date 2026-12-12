# Checked contracts on pure functions (PROP-CT)

Status (2026-12-11): stage 1 released in v0.1.30 (L54, C30, H73, C32); stages 3-4 released in v0.1.31, done to their milestone (H78-H85, H87: "Stages 3-4 plan", "Stages 3-4 result"); stage 2: replays G9 and G10 done (CT1-CT8 kept per 2.6, 0 incorrect accepted; [g3-hybrid.md](g3-hybrid.md)), a fresh set G11 (with an A/B review arm, approved 2026-12-11) in progress, paused on the maintainer's spend; H88, H89 released in v0.1.31, H92 (contracts of a program's own modules proved) released in v0.1.32, H90 (survivors killed by proof: 0 on R1 and libs) released in v0.1.33; the fragment widened in v0.1.32 (H93-H99, W1-W6 done, "Widening the fragment"): G10's R1 from 0 to 31 of 72 `ensures` proved, 10 of 26 contracts wholly, 1 refuted; beyond it ("Beyond the fragment"): H100 and LIB69 released in v0.1.32 (R1 36 of 72; R1+L 42), H101 released in v0.1.33 (R1+L 46 of 72, 13 wholly, as predicted), loop invariants (D12, "Beyond the fragment" B.5): L58, C33, L58b released in v0.1.33 (checked in tests, compiled), H102 released in v0.1.33 (proving them; R1+L still 46 of 72 app `ensures` with loops as havoc, library `log::with` 1 and `parse_state` 1 newly proved), LIB70 measured before v0.1.33 (invariants written into R1+L: 47 of 72, not the predicted 51; "Loops measured"), LIB71 released in v0.1.33 (jobqueue `backoff`'s two invariants: its `ensures` 1-2 proved); stage 5 not planned. Sections before "Stages 3-4 plan" are the proposal as written; where a later plan differs, the later plan holds.

Proposal, 2026-12-03, for the maintainer (roadmap "Order of work" 4; product-todo PROP-CT). Direction approved 2026-12-03; stage 1 was built after the prototype [PROP-CT-P1](../product-todo.md) ("P1 result"). Evidence: G5's two false accepts were weakened named tests, and G6 caught them only by scanning test bodies for the requirement's literals ([g3-hybrid.md](g3-hybrid.md) "G5 scored set", "G6 replay"); trust.md's open row "is it right on any input?".

## The problem

Today the only statement of what a function must do is its tests. Both are written by the same agent, and a test can be weaker than the requirement without anything noticing: g5s07 dropped the `Admin` case, g5s11 asserted `413 || 400`, g5s41 compared order-insensitively. A mutant survives only when a test would have failed; a property asserts only what its author wrote down. What is missing is a statement of the requirement on the function itself, in a place a reviewer, a property run and later a solver can all read.

```
today      requirement (prose) ─► agent ─► code + tests        reviewer compares prose with tests, by hand
proposed   requirement (prose) ─► agent ─► code + contract + tests
                                           kio test: every call checks the contract; a property needs no assert
                                           kio review: each clause's status; a clause removed or changed is shown
                                           gate: the requirement's cases must pass through the contract
```

A contract makes the specification explicit, executable and reusable. It is not independent of its author: see "What a contract does not do".

## Execution modes, decided first

Where a clause is evaluated decides what a clause means to a reader, so it comes before syntax.

| Mode | A violated `ensures` in production | Fuel in production | What `ensures` means to a reader |
|---|---|---|---|
| (a) test only: `kio test`, properties, `kio review`'s runs and mutants; `kio run` and `--listen` compile the program with every clause erased | nothing; the wrong value flows on | 0 | tested on the inputs that ran |
| (b) always: every call checks, `kio run` too | the run (or request) stops with the clause and values, as a runtime error does | per call, every call | enforced at runtime, with a bill |
| (c) a flag: `kio run --contracts` turns (a) into (b) for that run, recorded in the audit header | the operator's choice | the operator's choice | tested, or enforced where the header says so |

(b) is the only mode under which a clause is a guarantee a person can rely on without reading the tests, and the only one that changes what a running program does: a `requires` the caller breaks turns a wrong answer into a 500, and a clause over a list is a per-call cost on a hot path. kio-web's apps have no operator who asked for that, and the fuel bill is unmeasured. (a) costs nothing in production and nothing in trust that was there before, but it must be impossible to mistake an `ensures` for an enforced guarantee.

**Recommendation: (a) for stage 1, with (c) as its switch, and the mode visible everywhere a clause is shown:**

| Where | What says the clause ran only under test |
|---|---|
| `kio check` report | a function with a contract prints `(contract: 2 clauses, checked in tests)` after its line; `kio check --contracts` lists each clause |
| `kio review` | every contract line is labelled `tested`, never `enforced`; the section's first line is `tested  contracts are checked in kio test and in this review; kio run does not check them` |
| `kio run --json` | `used.contracts: "off"` (`"on"` under `--contracts`) |
| audit header | `contracts: off` / `on` |
| language.md, guide.md | "A contract is checked when tests run. `kio run` does not evaluate it unless `--contracts` is given." |

Changing the default to (b) later is additive for programs (a passing suite stays passing) and a one-way door for operators (fuel and failure behaviour), so it is listed below.

## Stage 1: runtime-checked contracts on pure functions

### Scope

A contract goes on a **pure function**: a named `fn` (not `main`, `init`, a test or a closure) with no capability parameter and no capability-taking `fn` parameter. By rule 1 such a function reaches no capability, so a clause's evaluation has no side effect and no authority, and the report's lines do not change. A function with a capability keeps its contract-free shape: factor the decision out, as flow's example below does.

### Syntax

Every kio program parses as Rust, so a clause is an attribute, as Rust's verification tools write them (kio's only attribute today is `#[test]`):

```
#[requires(attempts >= 1 && q.max_attempts >= 1)]
#[ensures(result == State::Dead || result == State::Retry)]
#[ensures((result == State::Dead) == (attempts >= q.max_attempts))]
pub fn after_failure(q: Queue, attempts: Int) -> State {
  if attempts >= q.max_attempts { State::Dead } else { State::Retry }
}
```

| Rule | |
|---|---|
| position | any number of `#[requires(e)]` and `#[ensures(e)]` directly before a top-level `fn`; `#[test]` and a contract on one function is refused |
| `e` | an expression of type `Bool` over the parameters, `result` (in `ensures` only: the return value, whole), constants, literals, operators, built-in methods, and calls to pure functions of the program (no capability parameter, transitively nothing else is reachable) |
| not in `e` | `assert`, `assert_eq`, `assume`, `unwrap`, `expect`, `unwrap_err`, a closure capturing nothing is allowed (`xs.all(\|x\| x >= 0)`), a test or `mod tests` function, `result` in `requires` |
| `old(..)` | none: kio's parameters are immutable, so a parameter named in `ensures` is its value at entry; `result` and `old` are reserved inside a clause only |
| `Result`/`Option` returns | `result` is the whole value: `match result { Ok(ms) => .., Err(e) => .. }`; no sugar in stage 1 |
| arithmetic | kio's: `Int` is i64 and overflows stop; a clause is written with `checked_add` or a range where it could overflow; no mathematical-integer reading |
| contracts inside a clause | calls made while a clause is evaluated check no contract (so `ensures result <= f(x)` with `f` contracted does not recurse) |

The alternative, built-in statements at the top of the body (`requires(x > 0);`, `ensures(|result| result >= 0);`), also parses as Rust and adds no attribute; it puts the contract inside the body, where mutants and "changed function" tracing already look, and separates it from the signature a reader and review compare. Attributes are recommended.

### Semantics

A contracted function `f` lowers to a wrapper around its body, so every exit (`return`, `?`, the tail) passes the `ensures` checks, and no new IR node is needed beyond one that reports the violation:

```
fn f(p..) -> R {
  contract_check(Requires, 0, <e0>, [p..]);        // each requires, in order
  let result = f{body}(p..);
  contract_check(Ensures, 1, <e1>, [p.., result]); // each ensures, in order
  result
}
```

| Case | Behaviour |
|---|---|
| a `requires` false at a call from the body of a function or an example test | the run stops: a contract violation (below) naming the call site |
| a `requires` false at a call written directly in a property's own body (or a closure in it) | the case is discarded, as `assume(false)` is, counted in `discarded`; the 90% rule applies; "map, don't assume" applies: map the input into the precondition |
| a `requires` false deeper (the callee's callee) in a property | a violation: the body under test made an invalid call |
| an `ensures` false when the function returns normally | a violation naming the function and the clause |
| the body stops (runtime error, limit) | no `ensures` is evaluated; the stop is reported as today, so a predicate failure is never confused with resource exhaustion |
| a runtime error inside a clause (`xs[i]` out of range, overflow) | `contract clause stopped: ..` at the clause, a third kind, never reported as a violation |
| fuel, memory | a clause's evaluation is charged to the run as any code; a limit stop inside a clause is a limit stop |

Cost (estimate; P1 measures): a comparison clause is a call wrapper (~10 ns) plus the comparison, under 20 fuel; `after_failure`'s three clauses under 60 fuel on a function that costs ~30, so tests of a hot pure function can double in fuel. A clause with `all` over a list is O(n) per call. `kio test --verbose` and review's Resources show it; `kio run` pays nothing under mode (a).

### The diagnostic

A violation is a runtime error at the clause's span, with the clause as written, every parameter the clause names (and `result`), printed as `assert_eq` prints values and cut at 4,096 bytes, and where it was called from:

```
FAIL fail_marks_dead  (7 cases compiled; seed 1)
  minimal input: q = Queue { max_attempts: 3, .. }, attempts = 3
  jobqueue.kio:98:1: contract violated: `ensures (result == State::Dead) == (attempts >= q.max_attempts)` of after_failure
    result = Retry
    attempts = 3
    q.max_attempts = 3
  hint: the body returned a value the contract excludes; fix the body, or the clause if the requirement changed
  rerun: kio test jobqueue.kio --filter fail_marks_dead --seed 1
```

For `requires`: `` contract violated: `requires attempts >= 1` of after_failure, called from flow.kio:91:20 `` with hint `the caller must establish it: check before the call, or weaken the clause`. `--json`: `error.kind: "contract"`, `{"function", "clause": "requires"|"ensures", "index", "text", "span", "values": [{"name", "value"}], "call_site"}`.

### Properties with a contract as the oracle

A property needs no assertion when the function it calls carries its contract:

```
#[test]
fn after_failure_holds(q: Queue, attempts: Int) {
  let qq = Queue { max_attempts: attempts.within(1, 10), ..q };
  after_failure(qq, attempts.within(1, 20));   // the contract is the assertion
}
```

`kio test` prints what was checked: `ok   after_failure_holds  (100 cases compiled; seed 1; contracts: after_failure 3 clauses)`. A test that asserts nothing and reaches no contracted function gets a note (`note: after_failure_holds asserts nothing and reaches no contract`), so an empty property cannot pass for evidence. The requirement's example cases stay example tests: a property shows the contract holds on generated inputs, an example shows a stated case runs.

### `kio review`

A **Contracts** section between Authority and Tests (`--json` `contracts`), listing every contracted function `main` or a test reaches, in NEW and OLD:

```
Contracts
  tested       contracts are checked in kio test and in this review; kio run does not check them
  tested       after_failure: 3 clauses; reached by 2 tests and 1 property (100 cases)
  tested         + ensures (result == State::Dead) == (attempts >= q.max_attempts)   (added)
  not checked  backoff: 2 clauses; reached by no test
  not checked  ~ parse_imf: ensures changed: `e.at <= 29` -> `e.at < 29`
  not checked  - spend: ensures result.cents == b.cents - amount   (removed: the promise is gone)
  not checked  + spend: requires amount < 1000   (added requires: callers must now establish it)
  not checked  vacuous: total: ensures true names no parameter and not `result`
  tested       mutants: contracts: 5 of 6 ensures mutants killed
  not checked  survived: contract: after_failure: `>=` -> `>` in ensures 1: no test calls it at attempts == q.max_attempts
```

Decidable classification, by clause text with tokens compared as mutants compare functions (whitespace and comments do not count), per function on both sides:

| Change | Classified as | Label, exit |
|---|---|---|
| an `ensures` clause in NEW, not in OLD | strengthened (the promise grew) | `tested` or `not checked` by its status; exit unchanged |
| a `requires` clause in OLD, not in NEW | strengthened (accepts more) | the same |
| an `ensures` clause in OLD, not in NEW | **weakened** | `not checked`, exit 3 (as a removed test) |
| a `requires` clause in NEW, not in OLD | **weakened** (demands more of callers) | `not checked`, exit 3 |
| a clause whose text differs and is paired to the other side's clause of the same kind and index | **changed**, shown `old -> new`; kio does not judge implication | `not checked`, exit 3 |
| a contracted function reached by no test in NEW | newly unchecked | `not checked` |

Each clause's status: `proved` (stage 3 only: discharged with stated assumptions), `tested` with the count of tests and property cases that reach the function (static reach, as `changed, reached by no test` counts; since H89, `tested` needs a passing test to have evaluated the clause, the count beside it) and the configuration (seed, cases, grants), or `not checked` with why (no test reaches it; the test failed; vacuous). `--json` `contracts[]`: `{function, program, clauses: [{kind, index, text, span, status, tests, cases, change, old_text}], discarded: [{clause, cases}]}`.

**Mutants.** Body mutants are the point: one that breaks an `ensures` is killed by a property without an assert, and the kill names it (`killed by: after_failure_holds (contract: ensures 1)`). Clause mutants: each `ensures` clause is a site with the generated edit list (`<` to `<=`, `==` to `!=`, `&&` to `||`, a literal plus 1, ..); a survivor says the tests never evaluate the clause at its boundary, shown as above. `requires` clauses are not mutated: a tightened `requires` only discards cases, which no test fails on; instead each `requires` clause's discard count over the properties is shown (`requires attempts >= 1: discarded 48 of 200 cases`), which is where an over-strong precondition shows.

### What a contract does not do

- It checks the cases that ran. It does not make the relevant case run: `after_failure_holds` without `within(1, 20)` on `attempts` never meets `attempts == q.max_attempts` on small limits, and the contract holds vacuously there. The property's inputs, the example tests and the discard counts are what show coverage.
- It is not independent of its author. The same agent writes the requirement's reading, the code, the contract and the tests; a wrong reading is wrong in all four. What a contract adds: the reading is in one place, executable on every input and reusable by every later test, and a reviewer compares one clause with the requirement instead of a test file. Independence comes from the gate's evaluator-written cases (stage 2) and from a proof (stage 3), not from the clause.
- It does not prove the clause captures the requirement; nothing in kio does. The gate checks the requirement's stated cases pass through the contract (below).
- Trust claims stay separate: the host enforces grants and quotas independently of the checker; a contract's status comes from the checker and the test run, which the host does not independently verify. A clause is evidence of the `tested` kind in trust.md's levels, never `enforced`, under mode (a).

## Stage 2: what a G7+ gate reads

Superseded by "Stage 2 plan (2026-12-04)" below (its CT1-CT8 replace these).

The gate's expectations come from the requirement, written by the evaluator before any patch, as G6's case lists do; never from matching the delivered `ensures` text, which can be equivalent and spelled differently, or present and vacuous (a `requires` that excludes the hard inputs).

A requirement block names a function, its cases and what must hold, in the requirement's words and literals:

```
Contract: jobqueue::after_failure(q, attempts)
  must: a job at the limit is dead, below it retried
  cases: (max_attempts 3, attempts 3) -> Dead; (3, 2) -> Retry; (1, 1) -> Dead
  property: at least 100 generated cases reach it
```

What the gate reads from `kio review --json` and decides:

| Rule | Reads | Escalates when |
|---|---|---|
| CT1 presence | `contracts[].function` | the named function has no `ensures` clause |
| CT2 cases through the contract | the evaluator's cases, run as a generated test file against NEW (`kio test`, as T6's expectation mutants run) | a case is discarded by `requires` (vacuity: the requirement's inputs must satisfy the precondition) or fails |
| CT3 coverage | `clauses[].status`, `cases`, `discarded[]` | status not `tested`/`proved`; fewer cases than the block asks; a `requires` discarding over 50% of a property's cases |
| CT4 weakening | `clauses[].change` | any `weakened` or `changed` clause on a function the requirement names, unless the requirement block says so |
| CT5 non-vacuity | `clauses[]` | an `ensures` naming neither `result` nor a parameter; every `ensures` clause a literal |

What the gate cannot see stays with the reviewer brief: whether the clause means what the prose means (g5s41's "in order" has no literal; a contract `result == sorted(xs)` would, but only if the agent wrote one).

## Stage 3: a proved fragment

Superseded by "Stages 3-4 plan (2026-12-04)" below where they differ (`within`, the `kio prove` command, PR1).

| | |
|---|---|
| fragment | `Int` with i64 semantics (overflow is a proof obligation, never assumed away), `Bool`, comparisons, `&& \|\| !`, `if`, `match` on enums, struct fields, `len()` of `List`/`Str`/`Bytes` as a non-negative integer, `is_some`/`is_ok`, `within`; bodies of `let`, `if`, `match`, `return` and calls to contracted pure functions used through their contracts (modular); no loops, `Str` contents, `Float`, `Map` or closures in stage 3 |
| where | a crate `prove/` in the workspace, over `lang`'s IR; `lang` stays dependency-free. It emits SMT-LIB to a solver binary found on PATH (z3 or cvc5; none: `not checked  no solver`), so the workspace gains no native dependency |
| how run | `kio prove prog.kio [--timeout]` per clause: `proved`, `not in fragment (why, at span)`, or a counterexample printed as a property's minimal input (a test to paste). `kio review` runs it as it runs `kio test` |
| shown | `proved   after_failure: ensures 1 (z3 4.13, 0.2 s; assumes: callees meet their contracts, i64 arithmetic, no loops)`; Identity gets the solver's version and the obligation's hash |
| trust | the solver joins Wasmtime as a component the review trusts; a proof is recomputed each review within `--timeout`, never stored |

A proof discharges the clause, not the requirement; a proved clause that names neither `result` nor a parameter still says nothing, and CT5 still applies.

## Interpreter first, then the compiler

The interpreter lands the wrapper lowering, the violation and discard semantics and the diagnostic; `kio test` runs compiled, so until the compiler task lands, a contracted program is refused by `kio test` with `contracts are not compiled yet` (the differential harness runs both). The compiler task compiles the one new node as `AssertEq` is compiled (a trap with a site number and the shown values), with mode (a)'s erasure as a lowering switch so `kio run` builds the program without wrappers.

## Examples from real code

**A counter that must not go negative** (trust.md's F1 question, in `priv` style):

```
pub struct Balance { priv cents: Int }

#[requires(cents >= 0)]
#[ensures(result.cents == cents)]
pub fn balance(cents: Int) -> Balance { Balance { cents: cents } }

#[requires(amount >= 0)]
#[ensures(result.is_some() == (amount <= b.cents))]
#[ensures(match result { Some(r) => r.cents == b.cents - amount && r.cents >= 0, None => true })]
pub fn withdraw(b: Balance, amount: Int) -> Option<Balance> {
  if amount > b.cents { return None; }
  Some(Balance { cents: b.cents - amount })
}

#[test]
fn withdraw_holds(c: Int, a: Int) { withdraw(balance(c.within(0, 1000000)), a.within(0, 1000000)); }
```

`priv` keeps the invariant inside the module; the contract states it where a reviewer reads it. The mutant `>` to `>=` in the body fails `withdraw_holds` on `amount == b.cents`.

**A parser** (libs/datetime `parse_imf`, which reads exactly the form `format_imf` writes):

```
#[ensures(match result { Ok(ms) => format_imf(ms) == Some(s), Err(e) => e.at >= 0 && e.at <= 29 })]
pub fn parse_imf(s: Str) -> Result<Int, ParseErr> { .. }
```

The round-trip property the library's tests state on 100 generated days becomes the function's own clause, checked on every `parse_imf` call any test makes (feed's included), and on every error: the byte offset is inside the fixed-length form. The cost is one `format_imf` (~5,200 fuel) per successful parse under test.

**flow's job-state transition** (kio-web examples/flow; libs/jobqueue `fail` decides `dead` or `retry` and `next_ms` inline with its `UPDATE`). The decision moves into a pure function the `Db` function calls:

```
pub struct Outcome { state: State, next_ms: Int }

#[requires(check(q).is_none() && attempts >= 1)]
#[ensures(result.state == State::Dead || result.state == State::Retry)]
#[ensures((result.state == State::Dead) == (attempts >= q.max_attempts))]
#[ensures(result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms)]
pub fn after_failure(q: Queue, attempts: Int, now: Int) -> Outcome {
  let state = if attempts >= q.max_attempts { State::Dead } else { State::Retry };
  Outcome { state: state, next_ms: now + backoff(q, attempts) }
}

#[requires(check(q).is_none() && attempts >= 1)]
#[ensures(result >= q.backoff_ms && result <= q.max_backoff_ms)]
pub fn backoff(q: Queue, attempts: Int) -> Int { .. }
```

guide.md's written mutant for flow (`job.attempts >= limit` to `>`, "a job gets one attempt too many") is killed by the second `ensures` on any property case with `attempts == max_attempts`, with no assertion written for it. `fail` itself keeps `db exec` on its line and no contract; its test is the `Db` test it has today.

## Deliberately not borrowed from Truss

Read: the Truss README and docs/language/09-writing-contracts.md, 12-testing.md (finiteloop/truss, 2026-12-03).

| Truss | kio | Why |
|---|---|---|
| `requires`/`ensures`/`result`, the diagnostic that blames the caller for a `requires` and the body for an `ensures` | borrowed | the vocabulary every verification tool shares; the two blames are the two fixes |
| contracts on parsers describing the result for every input (`FrameLength.read`) | borrowed as the `parse_imf` shape | a parser's contract is its oracle at the input boundary |
| proof as the default (`truss check` "checks types, contracts, and proofs at the source level"; a provider "must provably satisfy all the claims in the contract"; `terminates`, README) | not borrowed | kio's termination and resource answers are fuel and limits, enforced by the host; proof is opt-in per clause (stage 3) and labelled, as trust.md's assurance levels require |
| `package.proof` files shipped with a provider, replayed by the consumer | not borrowed | another artifact to keep in sync and trust; `kio review` recomputes every line each run, and a proof under `--timeout` is cheap enough to recompute |
| `contract` / `implementation` blocks (one contract, many providers) | not borrowed | kio has no traits or `impl` (language.md "Not in v0"); a contract sits on the function |
| `effects { read(x), write(x) }` ("the write effect grants mutation", 09-writing-contracts.md) | not borrowed | in kio authority is a parameter and a grant, read off the signature and enforced by the host; what Truss's effects cover beyond that is not claimed here |
| `old(..)`, `snapshot`, `&mutable` | not borrowed | kio copies values; a parameter in `ensures` is its entry value |
| `to_natural` (unbounded arithmetic in proofs) | not borrowed | a clause uses kio's i64; an overflow is a stop, in a clause as in a body, and a proof obligation in stage 3 |

## One-way doors for the maintainer

| Door | Options | Tradeoff | Recommendation |
|---|---|---|---|
| execution mode | (a) tests only; (b) always; (c) `--contracts` flag | (b) is a guarantee with a fuel bill and a new way for a request to fail; (a) is evidence only and must say so everywhere | **(a) with (c) as the switch, default off**; visibility rules above; revisit the default with P1's fuel numbers |
| syntax | attributes `#[requires(..)]`, `#[ensures(..)]`; or built-in statements at the top of the body | attributes keep the contract beside the signature and parse as Rust; statements add no attribute but live inside the body | **attributes**; `requires`, `ensures`, `result`, `old`, `invariant` reserved (the last two unused, kept for a later form) |
| `old(..)` in `ensures` | none; or reserve | parameters are immutable, so `old(p)` is `p` | **none**; `old` reserved inside a clause only, so a later mutable form can add it without breaking a program |
| exit code of review | a weakened or changed clause exits 3 (as a removed test); or 0 with a `not checked` line | 3 makes a gate stop on lost evidence; 0 leaves it to the brief | **3** |
| `requires` in a property's direct call | discard (as `assume`); or fail | discard makes a contract usable as a property's filter; fail makes every violation loud | **discard**, with the count shown and the 90% rule; a violation deeper in the body fails |
| caps.wit | none expected | a clause reaches no capability by construction | none |

## Candidate tasks (not pinned; decided from P1)

Stage 1 would split as below; none is pinned until PROP-CT-P1 reports. Since done: L54, H73 and C30 in v0.1.30; PR1 became H78-H85 ("Stages 3-4 plan").

| Id | Where | Content |
|---|---|---|
| L54 | lang | parse `#[requires]`/`#[ensures]`; check scope (pure function, `Bool`, `result` only in `ensures`, no test-only calls); reserved names; the wrapper lowering and one IR node `Contract { kind, index, cond, shown }`; the interpreter's violation, discard and clause-stop semantics; the diagnostic with values and call site; `kio check`'s `(contract: N clauses, checked in tests)`. Done: check.rs refusals with hints; eval tests for every row of the semantics table; differential corpus programs |
| H73 | host | `kio test`: the discard rule for direct calls, the `contracts:` note per test, the "asserts nothing and reaches no contract" note, `--json` `error.kind: "contract"`; `kio review`'s Contracts section, classification table, clause status by reach, `ensures` mutant sites, `requires` discard counts, exit 3; `--contracts` on `kio run` with the audit header and `used.contracts`. Done: review.rs fixtures for every line above; a weakened clause exits 3 |
| C30 | codegen | compile `Contract` as `AssertEq` is compiled (trap site, shown values through the runtime's display); the lowering switch erasing clauses for `kio run` without `--contracts`; harness and test-heap runs of the eval tests. Done: compiled = interpreted on every contract corpus program; a violation under the test heap frees what it allocated |
| PR1 | prove/ | stage 3's crate and `kio prove`; waits on stage 1 in use in two libraries |

PROP-CT-P1 (pinned in [product-todo.md](../product-todo.md)): contracts on `after_failure` and `backoff` above, interpreter only, with 2-3 planted bugs flow's current tests pass; the measure is whether the contract catches them and whether the review page reads clearer.

## P1 result

PROP-CT-P1, 2026-12-03, branch `ct-p1`. Interpreter only: `#[requires]`/`#[ensures]` parsed (lex.rs, parse.rs), checked (check.rs: pure function, `Bool`, `result` in `ensures` only, no `assert`/`assume`/`unwrap`, no test or `mod tests` call, hints on each), lowered as data on `ir::Func` (`Func::contract`: each clause an expression over the parameters and a `result` slot, with the paths it names), checked by the interpreter around every call (eval.rs `contracted`: `requires` before the body, `ensures` on normal return, a stop inside a clause is `contract clause stopped`, a clause evaluates no contract, a false `requires` at a call written in the property's own body discards the case). No new IR node, no codegen or host change: compiled code ignores `Func::contract`, so `kio test` and `kio review` on the branch run the program with every clause erased (mode (a)'s production behaviour, applied to tests too until C30; the differential harness excludes contracted programs for the same reason). The interpreter runs through `lang`'s test harness (`lang/tests/contracts.rs`: 11 tests for the semantics table and refusals; `p1_measure`, an ignored test that runs a property of `libs/jobqueue/tests.kio` in the interpreter for 100 cases at seed 1 and prints verdicts and steps). libs/jobqueue gained `Outcome`, `after_failure` and the contracts above; `fail` calls `after_failure`; `backoff`'s `requires` is `attempts >= 0`, not the proposal's `>= 1`: `backoff_doubles_to_its_cap` calls `backoff(d, 0)` and documents it, so the proposal's clause excluded a tested input (a clause too strong shows at once, as a violation or a discard). jobqueue's 27 tests, its 8 sampled mutants, examples and authority pass; kio-web flow's tests (worker 27, app 29, cli 3, migrate 6) pass unchanged against the new jobqueue on a scratch copy.

**Bugs planted** (scratch copies of the contracted jobqueue.kio, never committed), each run three ways: `kio test tests.kio` compiled (jobqueue's 27 tests), flow's `kio test` compiled (worker, app, cli, migrate; vendored jobqueue repinned), and `after_failure_holds` in the interpreter, a property that calls `after_failure(qq, attempts.within(1, 20), now)` with `max_attempts` in 1..10 and asserts nothing:

| Bug | Edit in jobqueue.kio | jobqueue tests | flow tests | contract (100 cases) |
|---|---|---|---|---|
| B1 limit off by one | `if attempts >= q.max_attempts` -> `if attempts > q.max_attempts` | 5 fail | 10 fail | **3 violations** of `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)`: `result.state = Retry, attempts = 1, q.max_attempts = 1` |
| B2 backoff cap + 1 | `return q.max_backoff_ms;` -> `return q.max_backoff_ms + 1;` | 2 fail | **0 fail** | **35 violations** of `backoff`'s `ensures result >= q.backoff_ms && result <= q.max_backoff_ms`: `result = 3600001, q.max_backoff_ms = 3600000` |
| B3 next_ms from the attempt before | `backoff(q, attempts)` -> `backoff(q, attempts - 1)` in `after_failure` | 3 fail | 4 fail | 0: `result.next_ms` stays within `[now, now + max_backoff_ms]` |
| B4 a hard cap of 5 attempts | `attempts >= q.max_attempts` -> `attempts >= q.max_attempts \|\| attempts >= 5` | **0 fail** | **0 fail** | **9 violations** of ensures 2: `result.state = Dead, attempts = 5, q.max_attempts = 7` |
| B5 backoff's attempt capped at 10 | `backoff(q, attempts)` -> `backoff(q, attempts.min(10))` | **0 fail** | **0 fail** | 0: a bound clause does not fix the value |

The entry's three candidates (B1-B3) are all killed by jobqueue's own tests, which were written with a mutants file; B2 passes flow's tests (the app's view of the library). The two bugs every test passes are a hidden constant (B4, caught by the contract on the first generated case with `max_attempts > 5`) and a capped argument (B5, caught by nothing: the clause bounds `next_ms`, the bug is a wrong value inside the bound; `ensures result.next_ms == now + backoff(q, attempts)` would catch it and restates the body). So on a well-tested library the contract added one catch in five; against app-level tests, two in five. The `requires` clauses discarded nothing: the property maps its inputs into the precondition.

**Cost** (interpreter steps per `after_failure` call over 100 cases; compiled fuel of the same body for scale: `after_failure` 49 self, `backoff` 420, 469 inclusive; one step is 3.7-4.9 fuel on these two functions):

| Clause | Steps per call | Fuel, estimated |
|---|---|---|
| body only (`after_failure` inclusive, with `backoff`) | 99.5 | 469 (measured) |
| `requires check(q).is_none() && attempts >= 1` | +137, of which `check(q)` 130 | ~600 |
| `requires attempts >= 1` alone | +3 | ~15 |
| `ensures result.state == State::Dead \|\| result.state == State::Retry` | +4.8 | ~20 |
| `ensures (result.state == State::Dead) == (attempts >= q.max_attempts)` | +7 | ~30 |
| `ensures result.next_ms >= now && result.next_ms <= now + q.max_backoff_ms` | +9 | ~40 |
| all four on `after_failure` | +158 (x2.6) | ~700 |
| plus `backoff`'s two (`check(q)` again) | +144 more: 401 in all (x4.0) | ~1,900 in all |
| all six without `check(q)` in either `requires` | ~+38 (x1.4) | ~170 |

The proposal's estimate (three comparison clauses under 60 fuel) holds for comparison clauses (~90). A call in a clause is the cost: `check(q)` walks the table name and is evaluated twice per `fail` (once per contracted function). `kio test --verbose` and review's Resources would show it; H73 should also show each clause's cost so a reviewer sees a clause that doubles a function.

**Review, B4, as a reader sees it today** (`kio review tests.kio --base ../current/tests.kio` on the library; flow's `kio review worker.kio --base ..` reads the same way with `not checked  dependency jobqueue (via schema) changed (..): its code is not shown`):

```
Tests
  tested       old: 27 passed, 0 failed
  tested       new: 27 passed, 0 failed
  not checked  1 changed function not mutated: reached by no `main` (jobqueue::after_failure)
Resources
  measured     no test changed by more than 2%
```

Nothing on the page points at the limit. **With the contract**, composed from the interpreter's real output in the proposal's format (H73 would print it; the values and counts are the run's):

```
Contracts
  tested       contracts are checked in kio test and in this review; kio run does not check them
  error        after_failure: 4 clauses; reached by 1 test and 1 property (100 cases): 9 cases violate
  error          ensures (result.state == State::Dead) == (attempts >= q.max_attempts)
                   jobqueue.kio:168:1: contract violated, minimal input: limit = 7, attempts = 5
                   result.state = Dead
                   attempts = 5
                   q.max_attempts = 7
  tested       backoff: 2 clauses; reached by 2 tests and 2 properties (200 cases)
```

**Recommendation: pin L54, C30 and H73, in that order, C30 before anything merges.** Reasons: (1) the contract caught a bug no test did (B4) and one the app's tests did not (B2), with the clause and values naming the boundary, which the review page today cannot; (2) the semantics in the proposal's table all held in the interpreter, including discard, every-exit `ensures`, the third kind and no contract inside a clause, with 11 tests; (3) the cost is as estimated for comparison clauses, and the one surprise (a call in a clause) is visible and avoidable. Against: on code with mutant-checked tests the gain was one bug in five, and a bound clause misses value bugs (B3, B5): the proposal's "What a contract does not do" should say so with these two. What the prototype changes in the pins: L54 keeps `Func::contract` as data (no new IR node; the wrapper is the interpreter's `enter`), carries the `requires` call site in `RunErr::call_site`, and needs an error kind so that a limit stop inside a clause stays a limit stop (today the clause wraps it as `contract clause stopped`); C30 compiles `Func::contract` as a prologue and epilogue of the function with mode (a)'s erasure switch, and until it lands `kio test` on a contracted program must refuse with `contracts are not compiled yet` rather than erase silently as this branch did (L54 refuses); H73 adds the clause cost per function. The jobqueue change and the interpreter code stay on the branch for L54 to inherit.

## Stages 4 and 5: composition (added 2026-12-03, from the maintainer's review)

Stages 1-3 make a function's promise explicit, tested and, for a fragment, proved. Composition is what they are for: a caller relies on a callee's checked promise without reading its body.

| Stage | What | Rule |
|---|---|---|
| 4. Across calls | the verifier proves a caller establishes each callee's `requires`, uses the callee's `ensures` after the call, and proves the caller's own `ensures`; it never re-reads the callee's body | a call to a function without a supported contract makes the caller's result `unknown`, never `proved` |
| 5. Bound to the library used | evidence names the implementation's source hash, its contract, the contracts of its dependencies and the verification semantics' version; `kio.deps` pins carry it | a source or dependency change invalidates evidence unless the new implementation re-satisfies the same contract; a source hash alone is not conformance |

Statuses everywhere: `proved` (every obligation discharged under stated assumptions), `tested` (with case and discard counts and the configuration), `unknown`, `refuted` (a counterexample, minimized), `contradictory` (the assumptions contradict, 3.3). `unknown` never becomes `proved`; a property that discards most inputs is shown as weak, not reassuring.

Review: every contract change is shown and escalated at first (strengthened `requires`, weakened `ensures`, a removed clause, a previously proved obligation now unknown, a new assumption); a semantic weakened/strengthened classification may come later, never from text matching. A contract change is authorized like a grant: the requirement's `json gate` block names it, or the gate escalates.

Out of scope until stated: persistence. A proved pure transition says nothing about the database applying it atomically; the report names that assumption until the persistence layer has its own contract.

Milestone (reached in H84, before stage 2: "Stages 3-4 result"): one flow transition and one caller, verified compositionally; planted bugs fail verification; a replacement implementation that keeps the contract keeps the caller's proof.


## Stages 3-4 plan (2026-12-04)

Plans the proved fragment (stage 3) and composition (stage 4) from TR1's lessons ([truss-comparison.md](truss-comparison.md)): loops stay out, every refused form says why and names the fix, fuel stays beside any proof, a caller reads only its callees' contracts. Supersedes the "Stage 3" table above where they differ (`within`, the `kio prove` command, PR1). Tasks H78-H85, all done, and H87's output fixes ([guest-host-todo.md](../guest-host-todo.md)); the doors in 3.7 were taken on recommendation (open_questions 860-864), the maintainer may reverse them.

### 3.1 The first fragment

The unit is one contracted function of the lowered IR (`lang::lower`'s `Module`, what the interpreter and codegen both run), so a proof is about the code that runs, constants inlined and struct updates and `let`-else desugared.

| In the fragment | Meaning in the proof |
|---|---|
| `Int` values, literals, `+ - *`, unary `-`, `abs`, `min`, `max` | integers in `[-2^63, 2^63-1]`; each `+ - * -x abs` is an obligation that its result is in range. kio stops on overflow, so a value that exists is the exact one: nothing wraps, so no bit-vectors are needed |
| `Bool`, `&& \|\| !` (short-circuit), `== != < <= > >=` on `Int` and `Bool` | exact |
| enums: user enums, `Option`, `Result`, with fragment or opaque payloads; construction, `match`, `if let`, `is_some`/`is_none`/`is_ok`/`is_err`, `==` | algebraic datatypes; a variant's tag is its constructor |
| structs: literal, field read, `==` | record datatypes |
| `List<T>`: literal, `len`, `xs[i]`, `contains`, `==`, `push` on a local (H94) | `(Seq T)`; `xs[i]` an O2/O4 `0 <= i < len` |
| `Str`, `Bytes`: literal, `+`, `+=`, `len`, `==`, `< <= > >=` on `Str`, `starts_with`, `ends_with`, `contains`, `find`, `strip_prefix`, `strip_suffix`, `to_bytes`, `b[i]`, `slice` (H94) | SMT strings whose characters are bytes (a literal its UTF-8 bytes as codes, so `"é".len() == 2`); `str.<` is byte order; a `Str` value is asserted UTF-8 (a regular-expression membership), a `Bytes` value bytes; `b[i]` an O2/O4 in bounds, `slice(a, b)` one that `0 <= a <= b <= len` and, on `Str`, one that neither end is a byte `0x80-0xBF`; a value a run holds is shorter than 2^60 (open_questions 989-995, 997) |
| `Option`/`Result` `map`, `and_then`, `map_err`, `unwrap_or_else` with a closure or function (passed directly or through a `let`), `unwrap_or`, `ok_or`, `ok`, `err`, `unwrap`, `expect`, `unwrap_err` (H95) | the `match` each abbreviates: a closure's body inlined with its captures' values at its creation, run only on its variant's path; any other argument evaluated on every path; `unwrap` an O2 that the value is the variant it unwraps (open_questions 1002-1003) |
| `Str` `to_lowercase`, `to_uppercase`, `trim`, `split`, `replace`, `rfind`, `chars`, `url_encode`, `parse_int`; `Bytes` `sha256`, `to_hex`, `to_base64url`; `Int` `to_str`, `iso_utc`; `Json` `get`, `get_str`, `at`, `as_int`, `as_str`, `as_list`; `Map`/`HashMap` `get`; `List<Str>` `join` (H95) | an uninterpreted function of receiver and arguments, its result a kio value of its type and nothing more; `split`'s empty separator and `iso_utc` outside years 0000-9999 each an O2/O4 (open_questions 1004-1006) |
| body: `let`, `let mut` with assignment to a local, `if`, `match`, `return`, `?` | one path condition per return |
| loops in the proved function's body (H102): `while`, `for i in a..b`, `for x in xs`, `loop`, nested, with `break`, `continue`, `return` | each `#[invariant]` an O5 (holds on entry) and an O6 (one iteration from a havocked head where the invariants and the condition hold keeps it, at the body's end and each `continue`), its operators O4-shaped stops; every local the loop assigns fresh at the head, the others unchanged; after it the exit (`!cond`) joined with each `break`'s state. No invariant: the same with none (havoc). A range loop's counter is known `a <= i` and `i <= b \|\| i == a`. A `proved` resting on a loop needs that loop proved (the greatest set whose O5, O6 and stops are proved and rest only on the set). Termination not proved |
| a call inside a clause | the callee's definition when its body is in the fragment (unfolded); otherwise an uninterpreted function of its arguments (pure, no capability, deterministic), and for a contracted callee in the function's own clauses its contract (H101: a fact of that clause's obligations and the vacuity query only, each callee `requires` an O4 of the clause) |
| a call inside a body | stage 3: refused ("stage 4"); stage 4: the callee's contract (3.4); a callee without a contract unfolded, or opaque when its body is not (H93, W1) |

Not in the fragment, each a `not in fragment` diagnostic at the form's span; the function's every obligation is then `unknown`, never partly proved (H93 narrows this to the clause the form is in, "Widening the fragment" W1):

| Form | Why (the message) | Fix (the hint) |
|---|---|---|
| a loop in a helper the body or a clause unfolds (H102; before it, any loop) | a loop in a function the proof unfolds: its invariant would be proved at every call | give the function a contract, so callers read that, or keep it tested |
| a loop in a clause or an invariant; in a closure | a loop inside a contract clause; a loop in a closure: the proof reads a closure's body where it is applied | move it into a function the clause calls; move the loop into the function's body, or into a helper with a contract |
| recursion, a call cycle | the proof would assume what it proves | the same |
| `pow`, `shl`, `shr`, bit operations, `within`, `checked_*` (`/`, `%` before H99) | not encoded yet (powers, shifts, bitwise and checked operations) | rewrite with `+ - * / %` and comparisons, or keep the function tested |
| `==` on `Float`, `Map`, `HashMap`, `Json` (or a type holding one); any `Float` operation | `NaN != NaN`; `Map`'s `==` ignores order while its iteration does not, so `==` is not equality to a solver | keep it tested; compare the fields that matter |
| mutation H94 does not encode (`push` on a field, `insert`, `extend`), `Map::new` | contents are not in the fragment | move the text work into a contracted helper and use its `ensures` |
| a built-in outside H95's list (`repeat`, `pad_start`, `Bytes.to_str`, `List.slice`, ...) | not among the built-ins a proof reads | keep it in a tested helper whose `ensures` states what the function needs; the built-ins a proof reads are W3's list in contracts.md "Widening the fragment" W.2 |
| a closure or `fn` value used other than as a combinator's argument, a call through one | not in the first fragment | pass a closure or function only to `map`, `and_then`, `map_err` or `unwrap_or_else` on an `Option` or `Result`, or to `map`, `filter`, `all` or `any` on a `List` (`all`, `any` on `Bytes`); keep other uses in tested helpers |
| over a list of unknown length (H97), a closure that calls a function, or under `all`/`any` can stop | an element's call or stop under a quantifier is not an obligation a proof can pin | give the list a known length (a literal or `push`es), or keep the closure to comparisons, `&&`, `\|\|` and built-ins that cannot stop; else keep the function `tested` |
| a clause of `f` calling `f`, directly or through a helper | the clause restates the function it specifies | state the math in the clause, or in a helper that does not call `f` |

**Spec-only model functions: not in stages 3-4.** A clause that needs a name for its math calls an ordinary loop-free pure function (a "spec helper"), which the prover unfolds; the self-call refusal above keeps a clause from restating its own function, which was TR1's point. What Truss's `delay` adds beyond that is a recursive definition (doubling), and recursion is out of this fragment, so a model-function form would buy nothing until loops or recursion enter. It is new syntax (a one-way door, D3), so it waits for the stage that needs it.

```
fn limits_ok(q: Queue) -> Bool {          // a spec helper: loop-free, unfolded where a clause calls it
    q.lease_ms >= 1 && q.max_attempts >= 1 && q.backoff_ms >= 0 && q.backoff_ms <= q.max_backoff_ms
}
```

`check(q).is_none()` in today's clauses stays legal but opaque: `check` has a loop, so a proof knows `check(q)` only as a value, the same at every use, and cannot learn `q.backoff_ms >= 0` from it.

### 3.2 Obligations and where the solver runs

For a function `f` with `requires` R1..Rn, `ensures` E1..Em and body B:

| Obligation | Goal | Assumes |
|---|---|---|
| O1 call `requires` (stage 4) | at each body call to `g`, each of `g`'s `requires` on the arguments | R1..Rn, the path to the call, earlier calls' contracts |
| O2 no stop | each `+ - * -x abs` in B in range; a `?` or `match` needs nothing (the checker proved exhaustiveness) | the same, to that point, and B's earlier operators in range |
| O3 `ensures` | each Ek on every return | R1..Rn, the return's path, every call's contract on it |
| O4 clause stops | each clause's own arithmetic in range (`now + q.max_backoff_ms`), and that of each helper it unfolds, at the operator in the helper | the earlier `requires` |
| vacuity | R1..Rn, every call's contract and the background facts together are satisfiable (`sat` is the good answer); one query per function with a `requires` or a body call | nothing more |

A clause is a fact read over the mathematical integers: `kio run` evaluates no clause without `--contracts`, so no operator in a clause, in a helper it unfolds or in a callee's clause is assumed in range by any obligation but its own O4 (a callee's are the callee's O4s). A body operator is, after its O2: kio stops on overflow, so a value the body computed is in range. A call's contract is assumed as "`g`'s `requires` imply its `ensures`" on the call's path, never the `requires` alone: without `--contracts` nothing stops a call whose O1 fails.

Every proof also assumes, and prints: callees meet their contracts (whatever their own status, which is shown beside it); an opaque call in a clause returns; `Int` is i64 with stops; **a callee returns at all** (partial correctness: fuel stays the bound on termination, as TR1's B5 showed a proved `terminates` was not one).

Each obligation is one query, `assumptions and path and not goal`: `unsat` is `proved`; `sat` is a candidate counterexample (3.3); anything else is `unknown`. Names in the query are generated (`v12`, `f3`); no identifier or literal text from the program reaches the solver, only integers and generated symbols. The text is deterministic, so its sha256 is the obligation's identity.

| Where the solver lives | Dependency | Trust in `proved` | Reproducible |
|---|---|---|---|
| (A) a new crate `prove/` (std and `lang` only) building the queries; an external SMT solver run as a child process, one exact pinned release | an install-time binary, no crate; absent or another version: every obligation `unknown  no solver` | a widely used solver's `unsat`, on queries the crate's tests pin | yes: the solver's deterministic resource limit (`rlimit`), not wall time, decides `unknown`; a wall cap only kills a stuck process (then `unknown`) |
| (B) a solver library linked into `kio` (C++ build) | a native dependency in every release build, per platform | the same | the same |
| (C) a decision procedure written in Rust (linear integers, uninterpreted functions, datatypes) | none | thousands of new lines carrying the strongest label kio prints | yes |
| (D) (A) now, a second solver on the same text later as a cross-check | as (A) | (A), then two solvers agreeing | as (A) |

**Recommendation: (A), z3 at one exact release** (D2), path from `--solver` or `z3` on `PATH`, the binary's sha256 matched to the platform's pin in prove/SOLVER and a private copy of the checked bytes run. (C) puts `proved` on the least-reviewed code in the tree; (B) builds a C++ engine into the security boundary's binary for no gain over a child process. The child reads only stdin (the query) and writes only stdout; it gets no grant, file or network from kio, runs under its own memory cap, and its answer is trusted only as far as the label: `proved` on `unsat`, nothing on `sat` until replayed. `lang` is unchanged; the solver joins Wasmtime as a component the review names (version and binary hash on the Identity line). A proof is recomputed on every run, never stored (stage 5 binds it to `kio.deps`). Pinned (H80): z3 4.15.3 and `rlimit` 5000000 in prove/SOLVER, installed by `tools/install-z3.sh`.

### 3.3 Statuses

| Status | When | Shown with |
|---|---|---|
| `proved` | the solver returned `unsat` for the obligation, and `sat` for its function's vacuity query, and (H102) every loop whose invariant its query states is proved | the solver and version, the `rlimit` used, and every assumption: each callee whose contract was used with that callee's own status (`assumes backoff's contract (tested)`), each opaque clause call (`check(q) returns`). These two are the only assumptions an obligation carries (`Assumption::{Contract, Opaque}`); a helper's arithmetic is an O4, not an assumption |
| `contradictory` | the function's vacuity query is `unsat`: its `requires` and the contracts it assumes contradict; an obligation is `contradictory` when its own facts (what ran before it) contradict, so its `unsat` says nothing; one before the contradicting call is solved on its own facts | each clause the solver's unsat core names (`requires 1 and requires 3 contradict`, `backoff's contract at 172:44`), hint "a contradiction proves anything: fix the clause"; never the word `proved` |
| `tested` | not proved; evaluated by a passing test (H73's status; evaluated rather than reached since H89) | cases, discards, seed |
| `unknown` | not in fragment, a call to an uncontracted function, `rlimit` or wall cap, no solver, or a counterexample that did not replay | the reason, the span, the hint; never the word `proved` |
| `refuted` | `sat`, and the model's values, replayed as a test in the interpreter with contracts on, show that violation (or that stop, for O2/O4) | the values as a property's minimal input, and the test to paste |

A model that does not replay (the solver chose a callee result the real callee never returns) is `unknown`: "counterexample did not replay: it needs `backoff` to return -1, which its contract allows; strengthen `backoff`'s `ensures`". Opaque values in a replay (a `Str` field) come from the property generator under a fixed seed, 100 tries, the model's fragment values held; none meeting the `requires` is the same `unknown`. A clause's status is the best evidence it has: `refuted` (by proof or a failing test) over `proved` over `tested` over `unknown` (`contradictory` ranks as `unknown`); the page shows proof and test evidence side by side. A function's line carries its O1, O2 and O4 obligations: a clause can be `proved` ("whenever `f` returns") beside a `refuted  no overflow` on the same function.

```
after_failure : none  (contract: 4 clauses; z3 4.15.3)
  proved    ensures 2 `(result.state == State::Dead) == (attempts >= q.max_attempts)`  assumes backoff's contract (tested)
  refuted   no overflow at jobqueue.kio:172:38 `now + backoff(q, attempts)`: now = 9223372036854775807, q.backoff_ms = 1
            hint: add a `requires` bounding `now`, or use `checked_add`
backoff : none  (contract: 2 clauses)
  unknown   not in fragment: a `for` loop at jobqueue.kio:107:5; tested by 2 tests and 2 properties (200 cases)
            hint: its callers use its `ensures`; a loop needs an invariant, which kio cannot state yet
```

### 3.4 Stage 4: across calls

| Body of `f` calls | The proof |
|---|---|
| `g` with a contract | establishes each of `g`'s `requires` (O1) and assumes `g`'s `ensures` on the term `g(args)`; never reads `g`'s body, whatever its fragment or status. The same term in a clause (`ensures result.next_ms == now + backoff(q, attempts)`) is the same value: `g` is pure and deterministic |
| `g` without a contract (a program function; built-ins in 3.1 are modelled) | every obligation of `f` is `unknown  calls g (span), which has no contract`, hint "add `#[ensures]` to `g` stating what `f` needs" |
| `g` in a cycle with `f` | `unknown  recursion` (3.1) |

An obligation's identity hashes the verification semantics' version, `f`'s lowered body and clauses, the contracts of the functions it calls and the bodies of the helpers its clauses unfold, the name and signature of each function whose contract or result it trusts (so swapping `check(q)` for `validate(q)` changes it, though the query text does not), and never a callee's body. So a callee rewritten under the same contract leaves every caller's obligations byte-identical: the review shows `kept`, and the recomputed answer is the same by construction of the query (stage 5 will name the implementation's hash beside it). A callee whose contract changed changes its callers' obligations, which are recomputed and shown changed.

### 3.5 `kio review`, `kio check` and the gate

`kio check --prove` (D1) prints 3.3's block after each contracted function. `kio review` runs the same on both sides when a solver is found, else one line `not checked  no solver: proofs not run (z3 4.15.3 on PATH, or --solver)`, and the Contracts section adds per clause the proof status, its assumptions and, per function, O1/O2/O4 lines.

| Change, OLD to NEW | Shown | Exit |
|---|---|---|
| an obligation `proved` in OLD is `unknown`, `contradictory` or gone in NEW | `not checked  ~ after_failure: ensures 2 no longer proved: <reason>` | 3 (lost evidence, as a removed test) |
| a new assumption (an opaque clause call, a callee's contract newly assumed, a callee whose status fell from `proved`) | `not checked  + after_failure assumes check(q) returns` | 3 |
| a `refuted` obligation | `error`, the values and the test | 1, as a failing test |
| a callee's body changed, its contract and the caller's obligations not | `proved  kept: after_failure (backoff's body changed, its contract did not)` | unchanged |
| newly `proved` | `proved  + ...` | unchanged |

`--json`: `contracts[].clauses[].status` gains `"proved"`, `"refuted"` and `"contradictory"` (`"tested"`, `"not checked"` as H73); a new `proof` object per clause and per O1/O2/O4 obligation: `{status: "proved"|"unknown"|"refuted"|"vacuous", reason, span, hint, assumes: [{kind: "contract"|"opaque"|"unfold", name, status, why}], obligation: "<sha256>", solver, rlimit, values, test}`; `contracts[].kept[]`. The gate (stage 2's CT rules) reads them: CT3 accepts `proved`; a requirement block may say `proof: required` for a function, escalating unless every obligation is `proved` and no assumed callee is below `tested`; a lost proof (exit 3 above) escalates as CT4 does. Those gate rules are pinned with stage 2's gate work, not here ("Stage 2 plan": CT4, CT7).

### 3.6 Milestone

On libs/jobqueue and kio-web flow (vendored jobqueue):

1. jobqueue: `limits_ok(q)` (3.1) in `after_failure`'s and `backoff`'s `requires` in place of `check(q).is_none()` (the table name is irrelevant to both; `valid(q)` still checks it at the `Db` boundary). Expected first finding: O2 `refuted` on `now + backoff(q, attempts)` for `now` near 2^63, which no test reaches; the fix is a `requires` bounding `now` and `max_backoff_ms`. Both are contract changes, escalated by review and authorized by this milestone (D4).
2. `after_failure` proved through `backoff`'s contract (stage 4); `backoff` `unknown` (its loop) and `tested`.
3. The caller: a pure `flow::retry_at(attempts: Int, now: Int, limit: Int) -> Option<Int>` (None when the job is dead, else the next due time), built on `schema::queue()` (given `#[ensures(jobqueue::limits_ok(result))]`, proved by unfolding on its literal) and `after_failure`, used by flow's worker or tests; its `ensures`: `result.is_none() == (attempts >= limit)` and the `Some` time within `[now, now + max_backoff_ms]`. Proved from `after_failure`'s and `queue`'s contracts only.
4. Planted bugs on scratch copies, each `refuted` with replayed values: B1 (`>=` to `>` in `after_failure`), B4 (`|| attempts >= 5`), `retry_at` returning `Some` for a dead job, `retry_at` calling `after_failure(.., attempts - 1, ..)` (O1: `requires attempts >= 1` not established at `attempts = 1`). One control that must come out `unknown`, not `refuted`: `after_failure`'s upper-bound `ensures` dropped, so `retry_at`'s bound has nothing to stand on while the real code still meets it.
5. Replacements: `backoff` rewritten under the same contract (another loop form): `after_failure`'s and `retry_at`'s obligations byte-identical, shown `kept`; `after_failure` rewritten as a `match` under the same contract: re-proved, `retry_at` `kept`.

Recorded: obligations and their solver time and `rlimit`, lines of spec and of helper added, the effort beside TR1's, review pages for 4 and 5, and what stays `tested` only (B3, B5-style value bugs inside a bound: a proof discharges the clause, not the requirement).

### 3.7 One-way doors (taken on recommendation, 2026-12-03)

| Door | Options | Tradeoff | Recommendation |
|---|---|---|---|
| D1 command | `kio check --prove` (and review runs it); a new `kio prove`; `kio test --prove` | a flag on the static command adds no command and fits "proofs are static"; `kio prove` is easier to find; `test` would mix runs and proofs | **`kio check --prove`**, plus `--solver PATH` on check and review; review proves whenever a solver is found |
| D2 solver | (A)-(D) in 3.2 | 3.2 | **(A), z3 at one exact release**, `tools/install-z3.sh` fetching it with a pinned sha256; a second solver (D) later |
| D3 model functions | none in stages 3-4, spec helpers unfolded; later `#[spec] fn` (an attribute, parses as Rust, erased from runs, not callable from bodies); later a `model fn` keyword | no syntax until recursion needs it; an attribute keeps every program Rust-parsable | **none now; `#[spec]` when recursion enters the fragment** |
| D4 jobqueue's contracts change | `requires limits_ok(q)` and bounds on `now`/`max_backoff_ms` replace `check(q).is_none()` (published library, callers outside the repo may break their `requires`); or keep `check(q)` and prove less | the proof needs facts `check`'s loop hides; a stated bound on time is the honest contract | **change them**, in a release noted in upgrading.md |
| D5 labels and exits | `proved`/`refuted` as review labels and JSON statuses, a lost proof or new assumption exit 3, `refuted` exit 1; or proof only in a separate section with its own exit | one status per clause is what a gate and a reader compare; exit 3 matches every other lost evidence | **as 3.5** |

## Stages 3-4 result (H84, 2026-12-03)

3.6 on libs/jobqueue and kio-web flow, z3 4.15.3, `rlimit` 5000000 per obligation (the most any used: 3,733). Tests: host/tests/prove_milestone.rs on tests/fixtures/milestone (flow's `retry_at` and `schema::queue` beside libs/jobqueue).

**First finding.** With `requires limits_ok(q) && attempts >= 1` alone, the prover refuted ensures 3's own `now + q.max_backoff_ms` (O4) at `q.max_backoff_ms = 9223372036854764010, now = 11798`, a queue `check` accepted: under `--contracts` the clause stops. The body's `now + backoff(q, attempts)` (O2) overflows too (`now = 2^63 - 1` and the default queue), but its model chose a `backoff` result the loop never returns, so it was `unknown  did not replay`, not `refuted`. No test reached either (the property draws `now < 10^12`). The fix: `pub const MAX_MS = 2^62 - 1`; `limits_ok` bounds `max_backoff_ms <= MAX_MS` (and `check` refuses more, so the two agree), `after_failure` requires `now <= MAX_MS`. The bound sits in `limits_ok` rather than `after_failure` so that a caller proves it from a queue's `ensures limits_ok(result)` (open_questions 902).

| Function | Obligations | Status | `rlimit` (sum) | `kio check --prove` |
|---|---|---|---|---|
| jobqueue `after_failure` | O1 `backoff`'s `requires`, O2, ensures 1-3, O4 | 6 proved, assuming `backoff`'s contract | 9,450 | 0.09 s (whole file) |
| jobqueue `backoff` | | `unknown` (its `for`); `tested` in review (2 properties, 1 example) | | |
| flow `schema::queue` | ensures 1 (`limits_ok` unfolded on the literal) | proved | 152 | 0.06 s |
| flow `retry_at` | O1 `after_failure`'s `requires`, ensures 1-2, O4 | 4 proved, assuming `queue`'s contract (proved) and `after_failure`'s (proved, resting on `backoff`'s: unknown, its loop, and tested) | 10,951 | 0.13 s |

Planted on scratch copies (`kio check ROOT --prove`, exit 1 for each bug):

| Bug | Result | Replayed values |
|---|---|---|
| B1 `>` for `>=` in `after_failure` | refuted ensures 2 | `max_attempts = 1, attempts = 1` |
| B4 `\|\| attempts >= 5` | refuted ensures 2 | `max_attempts = 6, attempts = 5` |
| `retry_at` returns `Some` for a dead job | refuted ensures 1 | `attempts = 1, limit = 1` |
| `retry_at` calls `after_failure(.., attempts - 1, ..)` | refuted O1 (`attempts >= 1`) | `attempts = 1, limit = 1` |
| the first finding again: `now <= MAX_MS` dropped | refuted O4 in ensures 3 | `max_backoff_ms = 4611686018427376106, now = 4611686018427399702` |
| control: `after_failure`'s ensures 3 dropped | `unknown` ensures 2 of `retry_at`: "did not replay: it needs `jobqueue::after_failure` to return .. `next_ms: -1`, which their contracts allow"; exit 0 | |

Replacements (`kio review new/flow.kio --base old/flow.kio`, exit 0, nothing lost): `backoff` as a `while` loop: every `after_failure` and `retry_at` obligation byte-identical, the page `proved  kept: jobqueue::after_failure (`jobqueue::backoff`'s body changed, its contract did not)`; `after_failure` as a `match`: its 6 obligations changed and proved again (`proved  ~ .. proved again: its obligation changed`), `retry_at`'s byte-identical, `proved  kept: retry_at (`jobqueue::after_failure`'s body changed, its contract did not)`.

Spec added: jobqueue 4 lines (`limits_ok`, `MAX_MS`) and two `requires` edited; flow 4 clauses and the queue as a literal (3 lines for 1); no proof lines (TR1's Truss version: 21). Effort: jobqueue 2 runs (the finding, then the bound), `retry_at` proved on its first run, against TR1's ~38 calls for Truss v1 (with TR1's familiarity bias). Stays `tested` only: anything inside `backoff` (TR1's B2, over the cap, and B4, a wrong delay under it) and a value bug inside a proved bound: `after_failure` with `backoff(q, attempts - 1)` keeps all 6 proofs and fails 3 tests and the model property. A proof discharges the clause, not the requirement.

## Stage 2 plan (2026-12-04)

Plans the gate reading contracts. Supersedes "Stage 2: what a G7+ gate reads" above (its CT1-CT5) and 3.5's last paragraph. Tasks: H88-H90 in [guest-host-todo.md](../guest-host-todo.md), G9-G11 in [product-todo.md](../product-todo.md). Doors in 2.8, taken on recommendation (open_questions 928-930); two-way choices in 931-934.

### 2.1 What the saved sets can show

No change of G5's 42 or G7's 48 carries a contract (kio 0.1.29). From the saved `kio review --json`, the G8 replay records and the NEW trees (a function is pure when no parameter has a capability type or a struct holding one):

| | G7's 48 | G5's 42 |
|---|---|---|
| changes adding lines to a pure function (a sampled mutant on a NEW line) | 31 (15 correct, 16 incorrect) | 25 (13 / 12) |
| ESCALATE with M4 deciding (correct / incorrect) | 20 (10 / 10) | 17 (8 / 9) |
| of those, every kept survivor in a pure function | 1 (g7s22, correct: `shortlinks::read`) | 3 (g5s06, g5s29 correct; g5s31 incorrect, its defect in `site::login`, a `Db` function) |
| of those, some kept survivors in a pure function | 4 (g7s02, g7s10, g7s14 correct; g7s36 incorrect) | 2 (g5s30 correct; g5s01 incorrect) |
| behaviour bugs whose defect is in a pure function | 1 of 6 (g7s28 `site::me`, added by the change) | 2 of 6 (g5s14 `site::shown`, added; g5s32 `site::page_of`) |
| requirements whose cases call a function directly | 2 of 48 (g7s11, g7s21) | 2 of 42 (G6's lists: g5s01, g5s43) |

The changes do touch pure helpers (rendering, parsing, deciding), but what keeps the gate from accepting sits in capability-taking functions (15 of G7's 20 M4 escalations have no kept survivor in a pure function), most defects do too, and the requirements state HTTP cases, so a block naming a function has little to attach to. A replay measures safety (the rules move nothing they should not; planted contract changes are caught), not value. Value needs requirements that name a pure decision function, as flow's `retry_at` is (3.6): a fresh set, which is spend (G11).

One hazard is already live: kio since H73/H83 exits 3 on any contract change, lost proof or new assumption, and G8's X3 REJECTs an exit 3 it cannot explain. The first change carrying a contract to reach the G8 gate is rejected for it. G9 fixes that first.

### 2.2 What a requirement states

A `contracts` key in the `json gate` block, written by the evaluator from the prose before any patch exists, as G6's case lists are:

~~~
```json gate
{"authorized_grants": {..}, "tests": {..}, "checks": ["test.sh"],
 "contracts": {"flow::retry_at": {
   "must": "a job at its limit gets no retry time; any other gets one no earlier than now",
   "cases": [{"case": "attempts 3 of limit 3: none", "call": "flow::retry_at(3, 1000, 3)", "expect": "None"},
             {"case": "attempts 1 of limit 3: a time at or after now", "call": "flow::retry_at(1, 1000, 3).is_some()", "expect": "true"}],
   "evidence": "tested",
   "min_cases": 100,
   "change": [{"kind": "requires", "change": "added"}]}}}
```
~~~

| Field | Rule (B8 otherwise) |
|---|---|
| key | the function as `kio review --json` spells it (H76: `module::name`, `PROG: name`); occurs in the prose as a whole word |
| `must` | a verbatim quote of the prose: what the reviewer compares the clause with; the gate never reads it |
| `cases[]` | `case` verbatim in the prose; `call` a kio expression calling the key's function over literals and the app's public constructors and constants; `expect` a kio expression of the same type. Each literal of `call` and `expect` occurs in `case` (as T6's fragments must) |
| `evidence` | `tested` or `proved`: what CT4 demands |
| `min_cases` | property cases that must evaluate the function (default 100) |
| `change` | the contract changes the requirement authorizes on that function, as `(kind, change)` pairs from review's `contracts.changes[]` vocabulary (`added`, `removed`, `changed`); never clause text |

The gate never compares a delivered clause's text with anything: an equivalent clause can be spelled differently, and a present clause can be vacuous. What counts is that the evaluator's cases run through the delivered contract (CT2, CT3) and the clause's evidence (CT4). Whether the clause means `must` stays the reviewer's (g5s41's "in order" has no literal).

### 2.3 What the gate reads

From `kio review --json` (H73, H83) and `kio test --json` (H73):

| Field | Rules |
|---|---|
| `contracts.functions[]`: `function`, `status`, `why`, `discarded[]` (`clause`, `cases`, `of`) | CT1, CT4, CT8 |
| `contracts.functions[].clauses[]`: `kind`, `index`, `status` (`tested`, `not checked`, `proved`, `refuted`, `contradictory`), `why`, `cases`, `proof` (`status`, `assumes[]` `{kind, name, status}`, `obligation`) | CT1, CT4, CT6, CT8 |
| `contracts.functions[].obligations[]` (O1, O2, O4, vacuity): `kind`, `status` | CT4, CT6, CT8 |
| `contracts.changes[]` `{function, change, kind, index}` | CT5, X3 |
| `contracts.proof_changes[]` `{function, change: lost, assumes, assumes_weaker, refuted, gained, changed}` | CT6, CT7, X3 |
| `contracts.not_run`, `identity.solver` | CT4 (`proved` needs a solver run) |
| review exit (1 on `refuted`, 3 on any contract change or lost proof) | E1, X3 |
| `kio test --json` on the gate's case file: per test pass, or `error.kind` (`contract` with `clause`, `call_site`; `assert`; runtime) | CT2, CT3 |

New in kio (2.7; H88, H89 and H90 done): H88 `exit.reasons[]` (why review exits 1 or 3, so X3 does not go stale with each new section); H89 `clauses[].evaluated` and `tests_evaluating` (run-time counts from the profiled rerun H73 already makes; `cases` stays static reach, row 814, under which a property reaching a function only through an untaken branch read `tested by 100 cases`); H90 a surviving body mutant of a contracted function checked by the prover, killed when refuted and replayed.

### 2.4 The rules

Fail-closed (they decide from G9 on):

| Id | Class | Fires when |
|---|---|---|
| X3 (fixed) | REJECT | review exits 3 and neither the G8 causes nor a `contracts.changes[]` row nor a `proof_changes[]` row `lost`/`assumes`/`assumes_weaker` explains it (H88's `reasons` replace the reconstruction when present) |
| CT1 presence | ESCALATE | a function the block names is absent from `contracts.functions[]`, or has no `ensures` clause |
| CT2 a stated case fails | REJECT | the gate's case file (below) fails a case by `assert_eq` (`wrong`), by an `ensures` of the named function, or by a `requires` whose call site is not in the case file (the body made an invalid call) |
| CT3 a stated case does not run | ESCALATE | a case stops at the named function's own `requires` (the precondition excludes an input the requirement states), a clause stops, a runtime error, or the case file does not check (the function's name or signature changed) |
| CT4 evidence | ESCALATE | `tested`: an `ensures` of the function with status other than `tested`/`proved`, fewer than `min_cases` property cases (H89's `evaluated` once present), or a property marked weak. `proved`: an `ensures` or obligation not `proved`, an assumption whose status is not `proved` or `tested`, or `contracts.not_run` set |
| CT5 contract change | ESCALATE | a `contracts.changes[]` row on any function, unless it is on a function the block names and is `added` (the requirement asked for the contract) or its `(kind, change)` is in that function's `change` |
| CT6 refuted | REJECT | any clause, obligation or `proof_changes[]` row `refuted` in NEW (review also exits 1: CT6 names the cause on the page) |
| CT7 lost proof | ESCALATE | a `proof_changes[]` row `lost`, `assumes` or `assumes_weaker`, on any function; no discharge in stage 2 |
| CT8 vacuous | ESCALATE | on a named function: an `ensures` `not checked` as vacuous, anything `contradictory`, or a `requires` discarding more than half its property cases (`discarded[].cases / of`) |

Invariant U: `unknown` is never evidence. No rule discharges on a clause that is `not checked` or whose proof is `unknown`, and `unknown` alone escalates nothing unless the block asks for `proved` (CT4).

**CT2/CT3 mechanism.** Per named function, the gate writes one `#[test]` per case (`assert_eq(CALL, EXPECT)`) into a file beside NEW's test root on a scratch copy of NEW, importing as the app's suite does, and runs `kio test FILE --json` (tests check contracts; no grant: the function is pure). As T6's expectation mutants, it costs one `kio test` per change (~1 s).

Deciding order: G1 G2 **CT6** E1 E2 X3 X0 A1* Q1 K2 **CT2** T1 M2 M3 P1 P2 P3 | A3 A4 A5 D1 T2 T3 T4 T5 T6 **CT1 CT3 CT4 CT5 CT7 CT8** M4 M5 N1 N2 N3 Q2 K3 P4 P5 P6 P7.

Shadow (computed and recorded per change, never deciding, until G11 measures them on labels nobody designed them from):

| Id | Would discharge | Condition |
|---|---|---|
| S-DIR | CT5 on a row | the row is an `ensures` `added` or a `requires` `removed` (a conjunct added to the promise, or one dropped from the demand: stronger by construction, not by reading text) |
| S-M4 | M4 survivors inside a named function | CT1-CT8 silent for it, `evidence: proved`, and every survivor there is, under H90, `holds` (the contract and every stated case accept the mutant: the requirement as written does not tell it apart) |

Less review rather than no review: the reviewer brief gains one line for an escalated change: a function that passed CT1-CT4 is listed as "its contract holds on the requirement's cases with the stated evidence; read each clause against `must`, not the body". G11 measures it by lines read and tokens per review.

### 2.5 Replay plan

Each step reports as G8's replay did: per set, the decision before and after, correct and incorrect accepted with Clopper-Pearson intervals, each moved change by id with its rule; labels from `results.json` only, the saved trees verified by hash.

| Step | What runs | Predicted on G7's 48 (G5's 42) | Cost |
|---|---|---|---|
| R0 current kio (G9) | `kio review` of today's kio over the 90 saved trees under G8's rules plus the X3 fix and CT1-CT8; the requirements' blocks unchanged (no `contracts`) | CT rules move 0 of 48 (0 of 42): no tree has a contract. kio drift: H76 clears N1 on g7s41 and g5s45 (both correct, N1 their only rule): G7 10 -> 11 of 25 correct accepted, G5 7 -> 8 of 23; 0 incorrect. Any other move is drift, named with its cause | CPU only: 90 gate runs, ~1.5-3 h wall under `nice -n 10`, one at a time |
| R1 contracted base (G10) | an evaluator agent writes contracts on the four base apps' pure functions (app files only: a vendored file would move its `kio.deps` pin and fire D1), at each set's base commit (its CONFIG.json), from the base code and README alone, before reading any of the 90 requirements; each saved patch applied on that base (`git apply --3way`; a conflict is "not replayable", listed); G9's gate on each | at most g7s22 (g5s06, g5s29) moves to ACCEPT, if a clause on `read` kills its survivors; of the incorrect changes at most g5s32 is caught by a base contract (the one defect in a pure function that a base already had: `page_of`'s lost lower bound); a correct change whose requirement changes a contracted promise moves to ESCALATE or REJECT, each named: the cost a `change` field would have authorized | one agent, ~3 M tokens; CPU as R0 |
| R2 scripted plants (G10) | on R1's tree of each correct change that reaches a contracted function, scripted edits, one at a time: an `ensures` removed; a `requires` added that excludes a stated case; an `ensures` replaced by a vacuous one; a clause's operator changed; a body bug (`>=` to `>`) with the `ensures` it breaks removed; a callee's `ensures` dropped so a caller's proof is lost. A `contracts` block per contracted function, written by the R1 evaluator from the README before its clauses, gives CT1-CT4 their cases | every plant ESCALATE or REJECT by the rule its kind names; 0 accepted | no agent; CPU per plant as one gate run |
| R3 fresh set (G11) | 24 new changes whose requirements name a contracted pure function; S-DIR and S-M4 judged against its labels | not predicted: no saved change resembles them | ~40 M tokens: waits on the maintainer (spend) |

### 2.6 What would justify keeping it

| Kept | When |
|---|---|
| CT1-CT8 and the X3 fix (fail-closed) | R0: the CT rules move 0 of the 90; R1: no correct change newly rejected except where its requirement changed a contracted promise (each named); R2: 0 plants accepted, each stopped by its own rule. Failing any, the rule is revised and the step re-run before G11 |
| stage 2 as approval evidence (G11) | on the fresh set's changes whose requirement names a contract: 0 incorrect accepted by the gate and 0 merged with review; every incorrect change whose defect is inside a contracted function stopped by a gate rule, not by the reviewer; and either gate-alone correct accepts at least 3 above G8's policy on the same set, or reviewer lines read per escalated change at most 70% of G7's (~480) |
| a shadow rule | its recomputed decisions over G11 accept 0 incorrect changes |

If G11 shows neither gain, stage 2 stays fail-closed only and this section records "no approval value shown": contracts then help the reviewer (3.3's page), not the gate.

### 2.7 Where each part lives

| kio (host) | gate policy (~/kio-g5 harness) |
|---|---|
| the Contracts section and its `--json` fields (H73, H83): statuses, proofs, changes, exits | the `contracts` block, its B8 checks, CT1-CT8, the X3 fix, the deciding order, the shadow rules |
| H88: `--json` `exit: {code, reasons: [{section, kind, function?, what}]}` | the case file CT2/CT3 write and run; reading `kio test --json` errors |
| H89: per-clause run-time counts; `tested` means evaluated | thresholds (`min_cases`, the 50% discard bound) |
| H90: mutants killed by proof (`killed_by: "proof: .."`, `how: "refuted"`) or `proof: "holds"` | B4's key list regenerated over today's kio (the `contracts` shapes) |
| no new rule about requirements: kio never reads a requirement block | the reviewer brief line; the replays R0-R2; the fresh set |

### 2.8 Doors

| Door | Options | Tradeoff | Recommendation |
|---|---|---|---|
| D6 review's exit reasons (H88; published `--json`) | a `reasons` list; or gates reconstruct causes from fields | reconstructing went stale once already (2.1's hazard); a list is one more field to keep exact | **the list**, one entry per cause of the exit, tested per cause |
| D7 a mutant killed by a proof (H90; changes what `killed` means) | killed only when the counterexample replays on the mutant in the interpreter; or no proof kills | a replayed counterexample is a failing input as a test's is; it can kill a mutant no test reached | **kill on replay only**, labelled `how: "refuted"` with the values; `holds` and `unknown` stay survivors |
| D8 what `tested` means (H89) | run-time evaluations; or static reach (before H89) | static reach calls a clause on an untaken branch `tested by 100 cases`; counts cost the profiled rerun H73 already makes | **run-time**: a clause evaluated 0 times is `not checked (no test evaluated it)`; static reach stays in `cases` |
| spend: G11's fresh set | ~24 changes (~40 M tokens at G7's 1.7 M a change); 48 (~80 M); none | without it the replays show safety only (2.1) | **24, after G9 and G10 pass**; waits on the maintainer as spend |

## Widening the fragment (2026-12-04)

G10's R1 put 26 contracts (72 `ensures`, 2 `requires`) on kio-web's four apps; `kio check --prove` proved none: all 322 obligation lines were refusals. This section measures what blocks each contract, picks the encodings that stay sound under kio's semantics, and orders them by what they unlock. Tasks H93-H95 ([guest-host-todo.md](../guest-host-todo.md)); doors D9, D10 (open_questions 969-970).

### W.1 What blocks each contract (measured)

`kio check ROOT --prove --json` (this branch, z3 4.15.3) on a scratch copy of R1 (`~/kio-g5` g10/r1/apps at b272fc2; roots board/server.kio, filedrop/server.kio, flow/app.kio, shortlinks/server.kio) and on libs/jobqueue. kio's refusals stop at a closure (its body is not read) and at a call to a function without a contract (the callee is not read), so a scratch program (not in the repo) ran `prove::fragment` over everything behind them: closures and function values, the clauses of called contracted functions, and uncontracted callees, transitively. That found 2,020 more refusals, 1,873 inside callees (1,182 in config's parser, behind both `settings`).

Each refusal is one reason:

| Reason | Forms |
|---|---|
| CALL | a body call to a program function without a contract |
| LIST | `List` literal, indexing, `contains` |
| LISTQ | `map`, `all`, `any`, `filter` on a `List` (or `Bytes`) and the closure passed |
| OPT | `Option`/`Result` `map`, `map_err`, `unwrap_or`, `err`, `ok_or` and the closure passed |
| STR | `Str`/`Bytes` contents with byte meaning: `+`, `slice`, `starts_with`, `ends_with`, `contains`, `find`, `rfind`, `strip_prefix`, `to_bytes`, `Bytes` indexing |
| BUILTIN | other pure built-ins: `to_lowercase`, `trim`, `split`, `replace`, `chars`, `url_encode`, `sha256`, `to_hex`, `Int.to_str`, `iso_utc`, `Json.get_str`, `Map.get`, `join`, `parse_int` |
| SELF | a function named in its own clause |
| DIV | `/`, `%` |
| LOOP | `for`, `while`, `loop` |
| MUT | `push`, `insert`, `extend`, `Map::new` |
| REC, FLOAT, ARITH, FNVAL | recursion, `Float`, `checked_*`, a call through a function value (only inside callees) |

An uncontracted callee can be **unfolded** (its body read, so its reasons count) or **unfolded or opaque** (unfolded when its body is in the fragment, else an uninterpreted function: W1, recommended). The per-contract table uses the second; the column after it adds what unfolding everything would drag in. The last column predicts each `ensures` after W1-W6, by reading each clause against the code: P proved, R refuted, L needs a loop's meaning, N needs a library function's meaning (behind loops), A needs a model of a built-in.

| Contract | `ensures` | Blocked by (unfold or opaque) | + if every callee unfolded | After W1-W6 |
|---|---|---|---|---|
| board `board::reply_form` | 3 | CALL LIST | | 3 P |
| board `board::settings` | 7 | CALL OPT STR | ARITH BUILTIN DIV FLOAT FNVAL LIST LOOP MUT REC | 7 P |
| board `board::thread_form` | 3 | CALL LIST | | 3 P |
| board `board::when` | 3 (+1 req) | BUILTIN DIV SELF STR | | 3 A |
| board `site::access` | 3 | CALL LIST OPT STR | BUILTIN DIV FLOAT LISTQ LOOP MUT REC | 3 N |
| board `site::secure` | 3 | CALL | BUILTIN LISTQ LOOP MUT | 1 P, 2 L |
| board `site::user_of` | 1 | BUILTIN | | 1 P |
| filedrop `filedrop::display_name` | 5 | BUILTIN LIST LISTQ LOOP OPT STR | | 5 L |
| filedrop `filedrop::disposition` | 4 | BUILTIN LISTQ LOOP MUT STR | | 4 L |
| filedrop `filedrop::extension` | 2 | BUILTIN CALL LISTQ LOOP OPT STR | | 2 L |
| filedrop `filedrop::served_type` | 2 | BUILTIN LIST OPT | | 2 P |
| filedrop `filedrop::stored_name` | 2 | BUILTIN LISTQ OPT STR | | 1 P, 1 A |
| filedrop `filedrop::valid_type` | 1 | BUILTIN CALL LISTQ LOOP STR | | 1 L |
| filedrop `site::limit_for` | 2 | CALL | | 2 P |
| filedrop `site::refused_limit` | 2 | CALL | | 2 P |
| flow `flow::backoff_ms` | 4 (+1 req) | CALL SELF | LOOP | 4 L |
| flow `flow::headers` | 2 | LIST SELF STR | | 2 P |
| flow `flow::states` | 2 | CALL LIST LISTQ OPT | LOOP | 1 P, 1 L |
| flow `schema::migrations` | 2 | CALL LIST LISTQ | STR | 2 P |
| flow `schema::queue` | 2 | CALL | | 2 P |
| shortlinks `shortlinks::link_url` | 4 | BUILTIN CALL OPT STR | DIV LIST LOOP MUT | 4 N |
| shortlinks `shortlinks::origin` | 2 | BUILTIN OPT STR | | 1 P, 1 R |
| shortlinks `shortlinks::settings` | 5 | BUILTIN CALL OPT STR | ARITH DIV FLOAT FNVAL LIST LOOP MUT REC | 3 P, 2 N |
| shortlinks `shortlinks::slug_of` | 3 | BUILTIN CALL DIV LISTQ STR | | 3 A |
| shortlinks `shortlinks::valid_slug` | 1 | BUILTIN CALL LIST LISTQ LOOP STR | | 1 L |
| shortlinks `site::limit_for` | 2 | CALL | | 2 P |

Per reason: the contracts it touches, and those it alone blocks (lifting it alone puts them in the fragment):

| Reason | Touches (unfold or opaque) | Alone blocks | Touches (unfold all) | Alone blocks |
|---|---|---|---|---|
| CALL | 18 | 5 | 18 | 4 |
| STR | 14 | 0 | 15 | 0 |
| BUILTIN | 13 | 1 | 16 | 1 |
| OPT | 10 | 0 | 10 | 0 |
| LIST | 9 | 0 | 12 | 0 |
| LISTQ | 9 | 0 | 11 | 0 |
| LOOP | 5 | 0 | 12 | 0 |
| SELF | 3 | 0 | 3 | 0 |
| DIV | 2 | 0 | 6 | 0 |
| MUT | 1 | 0 | 6 | 0 |
| REC, FLOAT, ARITH, FNVAL | 0 | 0 | 3, 3, 2, 2 | 0 |

Greedy order (each step lifts the reason that puts the most contracts in the fragment; the count is cumulative): unfold or opaque CALL 5, LIST 7, BUILTIN 8, OPT 9, STR 14, LISTQ 17, LOOP 21, SELF 23, DIV 25, MUT 26; unfolding everything CALL 4, LIST 6, BUILTIN 7, OPT 8, STR 9, LISTQ 11, LOOP 16, MUT 18, DIV 20, SELF 23, then REC, FLOAT, ARITH, FNVAL to 26. Only six contracts are blocked by one reason; the rest need three or four widenings together, so the tasks below group them.

libs/: 2 contracted functions, both jobqueue: `after_failure` proved (3 `ensures`, 6 obligations), `backoff` unknown (LOOP, its own `for`). No widening here changes that; libs is a regression corpus, not a source of unlocks.

### W.2 The widenings

Each keeps H85's rules: a clause is read over the integers and its operators' ranges are only its own O4s; a body operator is a fact only after its O2; a call's contract is `requires => ensures` on its path; every new stop a run can make is an obligation (O2 in a body, O4 in a clause), never assumed away; a counterexample counts only replayed.

**W1 CALL: uncontracted callees unfolded or opaque.** A body call to a pure function without a contract is unfolded (its body run symbolically at the call, as a clause helper is) when its body is in the fragment, not recursive and within a budget (64 unfolded calls per function; 256 since H96); else it is an uninterpreted function of its arguments with the assumption `g returns (opaque: <first reason>)`, as an opaque clause call is today (row 830's undo). Clause helpers unfold through uncontracted callees the same way (replaces row 838; a helper calling a contracted function stays opaque, row 850). With it, a refusal blocks only what reads it: one in the body or in a `requires` makes every obligation unknown, one in an `ensures` only that clause's O3 and O4s (row 840: no `ensures` assumes another). Soundness: an unfolded callee's operators run, so each is an O2 at its own span, reported under the caller (the callee has no contract to own it); an opaque result is a function of the arguments (pure, deterministic: the checker's purity) with `Int` results in range (row 859); partial correctness, as for contracted callees. The obligation hash covers each unfolded body (3.4's rule for clause helpers), so a callee edit changes the caller's obligations and review shows "proved again", never `kept`. Cost: unfolding grows the query by the callee's size; the budget turns the rest opaque. Unlocks 4 contracts, 8 `ensures` (`limit_for` twice, `refused_limit`, `queue`).

**W2 LIST and STR: sequences, `Str` and `Bytes` as byte strings.** `List<T>` is `(Seq T)`: a literal `seq.++` of `seq.unit`s, `len` `seq.len`, `xs[i]` `seq.nth` with an O2/O4 `0 <= i < len`, `contains(x)` `seq.contains xs (seq.unit x)`, `==` as now (refused for element types whose `==` is not equality), `push` on a `let mut` local outside a loop a concatenation. `Str` and `Bytes` are SMT strings whose characters are bytes: a literal is its UTF-8 bytes, each byte one character, written as `str.from_code` integers (no program text reaches the solver, 3.2), so `len` counts bytes as kio does (`"é".len() == 2`); `+`, `==`, `<` (code-point order on bytes is kio's byte order), `starts_with`, `ends_with`, `contains` (a byte substring of UTF-8 is a character substring), `find` (`str.indexof`, a byte offset, `Some(0)` for `""` as in kio), `strip_prefix`, `to_bytes` (identity), `Bytes` indexing (`str.to_code (str.at b i)` with its range O2) and `slice(a, b)` (`str.substr`, O2/O4 `0 <= a <= b <= len` and, for `Str`, both ends on a character boundary: the byte there is not `0x80-0xBF`). Not exact, so left to W3: `rfind`, `replace`, `split`, `trim`, `chars`, case mapping. Soundness: parameters range over all SMT strings, a superset of UTF-8 byte strings, and every encoded operation means on byte strings what kio's does, so a proof over the superset holds for kio's values; a model holding a character over 255 or bytes that are not UTF-8 is no kio value and does not replay (`unknown`). Cost: z3's sequence solver; the logic becomes `ALL` (D9). Probes on R1's shapes (rlimit, budget 5,000,000; H84's largest 3,733): `reply_form`'s list of one struct 96, `headers`' two-element `contains` 132, `migrations`' structs holding `Seq` fields with `map` unrolled 621, `settings`' prefix 82; `origin`'s false clause found `sat` at 29,663. Unlocks with W1: 6 contracts, 16 `ensures` (adds `reply_form`, `thread_form`, and with W1's per-clause refusal `headers`' ensures 1 and `migrations`' ensures 2).

**W3 OPT and BUILTIN: combinators inlined, pure built-ins uninterpreted.** `x.map(f)`, `and_then`, `map_err`, `unwrap_or_else` with a closure or function value argument are the `match` they abbreviate, the closure's body inlined with its captures as they were at the closure's creation (kio copies captures); the closure body is in the clause's or body's context (its arithmetic O4 or O2, its calls by the clause or body rules). `unwrap_or(d)`, `ok_or(e)`, `err()`, `ok()` likewise, with the argument evaluated before the call on every path (its O2 is unconditional: kio evaluates arguments eagerly); `unwrap`/`expect` an O2 that the value is `Some`/`Ok`. A closure or function value used any other way stays refused. Every other built-in on an allowlist is an uninterpreted function of its receiver and arguments (`FunKey::Builtin`), with each of its runtime errors as an O2/O4 where the fragment can state it (`split`: separator not empty; `iso_utc`: `ms` within its range; `Json` accessors: none) and refused where it cannot (`repeat`, `pad_start`: size caps); built-ins are deterministic functions of their values, so congruence is sound, and `==` on `Json` or `Map` stays refused, so no fact equates two values kio would not. Cost: none beyond UF. Unlocks with W1-W2: 9 contracts, 30 `ensures`, 1 refuted (`board::settings` 7, `served_type` 2, `user_of`, `origin` 1, `shortlinks::settings` 3); the refutation is `shortlinks::origin` ensures 2, false for a `Url` not made by `parse_http` (z3: `scheme = "?"`): a real finding, fixed by a `requires` or a weaker clause.

**W4 LISTQ: `map`/`all`/`any`/`filter` with a closure (H97).** Unrolled when the receiver's length is a constant on the path (built from a literal, `push`es or an unfolded callee returning one); else `all`/`any` as a bounded quantifier over indices, `map` an uninterpreted result with `len` equal and a quantified element fact, `filter` uninterpreted. Each element's closure stops are O2/O4s guarded by the earlier elements' results (`all` stops at the first `false`). Risk: quantifiers make z3 incomplete (`rlimit`, so `unknown`, deterministic); unrolling only for constant lengths is exact. Unlocks 10 contracts, 34 `ensures` (ensures 1 of `stored_name`, `states` and `migrations`, ensures 3 of `secure`, whose `with_header` then unfolds).
Built (H97): unrolled over the elements of the term the encoder built (a literal, `push`es, a concatenation, an `ite` of one length, `Bytes` from a literal), element `k`'s closure on the path where `all`/`any` reach it; else the closure's body is encoded once at a bound element and let-bound inside each quantifier. `all`/`any` over a `List` quantify over its elements (`seq.contains`), not its indices: z3 4.15.3's model finder gives up on an index quantifier over a `Seq String` (open_questions 1016); over `Bytes`, over indices. `map` and `filter` are one function per closure body, of the list and the values the body reads (`map`: the list's length, element `i` the body at element `i`; `filter`: no longer than the list). Under `map` and `filter` a body's stops are obligations at every element; under `all`/`any` a body that can stop, and under any of them one that calls a function, is refused (open_questions 1017).

**W5 SELF: a function in its own clause at other arguments (H98).** When the call's arguments are not exactly the parameters and the body is in the fragment and not recursive, unfold the body there (exact: the clause states a relation, such as `headers` depending only on `job.id`); otherwise keep the refusal (the clause restates the function, TR1). Never assume the function's own contract at the other arguments: that is induction without a measure and can prove false clauses. Predicted 11 contracts, 35 `ensures` (measured after H98: 10 and 31, below) (`headers`' ensures 2).
Built (H98): "the parameters" is syntactic (each argument the parameter's own local, in order; open_questions 1029); a body that cannot unfold (a loop, recursion, a contracted call) keeps the refusal, naming why (1030); a helper calling `f` stays refused (1031).

**W6 DIV: `/` and `%` (H99).** Truncating toward zero from SMT's Euclidean `div`: `tdiv(a, b) = ite(a >= 0, ite(b > 0, div(a, b), -div(a, -b)), ite(b > 0, -div(-a, b), div(-a, -b)))`, `a % b = a - b * tdiv(a, b)` (z3 checked `-7 / 2 = -3`, `-7 % 2 = -1`, the remainder's sign and bound: rlimit 12,519); an O2/O4 `b != 0` and `!(a == MIN && b == -1)` for both (kio's `checked_div`/`checked_rem`). A divisor that is not a constant is nonlinear: expect `unknown`. Unlocks no `ensures` on R1 (both clauses with `/` or `%` also need a built-in model); 2 more contracts in the fragment.

Not recommended now: **loops as havoc** (a loop's assigned locals unconstrained after it, its operators' O2s `unknown`): sound, but of R1's 20 loop-bound clauses none states a fact the code outside the loop decides. **Facts about built-ins** (`len(to_hex(b)) = 2 * len(b)`, `iso_utc`'s format): each a hand-written axiom that must match the runtime, a new trusted base; 7 clauses need them.

### W.3 Order, unlocks and the ceiling

R1 predicted, cumulative; libs stays 3 of 4 `ensures` (1 of 2 contracts) throughout:

| After | In the fragment (of 26) | `ensures` proved (of 72) | Contracts wholly proved | Refuted |
|---|---|---|---|---|
| before H93 | 0 | 0 | 0 | 0 |
| H93 (W1) | 5 | 8 | 4 | 0 |
| H94 (W2) | 7 | 16 | 6 | 0 |
| H95 (W3) | 14 | 30 | 9 | 1 |
| H95 measured | 13 | 21 | 7 | 1 |
| H96 measured (query cost) | 13 | 27 | 8 | 1 |
| H97 measured (W4) | 16 | 30 | 9 | 1 |
| W4 | 17 | 34 | 10 | 1 |
| H98 measured (W5) | 17 | 31 | 10 | 1 |
| W5 | 19 | 35 | 11 | 1 |
| W6 | 21 | 35 | 11 | 1 |
| H99 measured (W6) | 19 | 31 | 10 | 1 |

Measured after H93 (z3 4.15.3): 5 in the fragment, 8 `ensures` proved, 4 contracts wholly proved, 0 refuted, as predicted; largest `rlimit` 2,283. After H94: 7 in the fragment, 16 `ensures` proved, 6 contracts wholly proved, 0 refuted, as predicted; largest `rlimit` 221,641 (`site::secure` ensures 3, `unknown`: its model's `Bytes` held a character past 255), none at the limit. W2 differs from its text above in one rule: a `Str` value is asserted UTF-8, so a proof may rest on UTF-8's shape (`s.starts_with("a")` makes `s.slice(0, 1)` end on a boundary) and a model's strings replay (open_questions 989). After H95: 13 wholly in the fragment (14 with `link_url`, whose ensures 2 alone is refused), 21 `ensures` proved, 7 contracts wholly proved, 1 refuted (`shortlinks::origin` ensures 2, replayed at `u.scheme = "?"`, `u.host = None`, `u.port = Some(30248)`: `"?://:30248"` holds `?`); 9 predicted `ensures` missed, all at the solver's limit, none refuted or wrong: `board::settings` 2-7 and `shortlinks::settings` 4-5 reach `rlimit` 5,000,000 (`read` unfolds 14 `int_in`s, past the 64-call budget from `posts_per_page` on, and each query holds every error text's concatenation; ensures 2 is `unsat` at 5.39 M alone), and `shortlinks::settings` 1 is `unsat` at 30,548 but its vacuity query (`origin`'s contract at two calls) needs 46 M to find a model, so every line of it is `unknown`. `served_type` is not wholly proved: nothing says `split` returns an element, so `split(";")[0]`'s index is `unknown` (as the H95 spec's own test requires). Largest answered `rlimit` 4,867,275; 16 queries at the limit; no 60 s wall. Folding constructor tests and selectors of known values (exact, open_questions 1007) took `board::settings` ensures 1 from the limit to 25,327.

After H96 (a query that spends `rlimit` asked once more under `(then simplify smt)`, 256 unfolds): 27 `ensures` proved, 8 contracts wholly proved (`board::settings`, its 2-7 `unsat` at 240,438-801,090 on the second attempt; 3, 4, 6, 7 need `read` unfolded whole), 0 lost, no 60 s wall; R1's wall time 46 s to 95 s. `shortlinks::settings` 1, 4, 5 stay `unknown`: each is `unsat` (4-5 on the second attempt), but its vacuity query (`origin`'s contract at two calls) is `sat` only at 46.5 M, and dropping identical facts does not help (open_questions 1014). W4-W6 are re-measured from 27.

After H97 (W4): 16 contracts wholly in the fragment (17 with `link_url`, as predicted), 30 `ensures` proved (predicted H96's 27 + 4: `states` 1, `migrations` 1, `secure` 3 proved), 9 contracts wholly proved (adds `migrations`; W.3's 10 counted `served_type`, `unknown` since H95), 1 refuted as before, 0 lost, no 60 s wall; R1's wall time 33 s to 41 s; the largest new answer `rlimit` 10,586 (`secure` 3). Missed: `stored_name` ensures 1, `unsat` at 1,423 but its vacuity query (`extension`'s contract, whose `chars().all(..)` is a quantifier over a `Seq Str` of `rfind`/`slice`/`to_lowercase` results) reaches the limit, so every line of it is `unknown`.

After H98 (W5): 31 `ensures` proved (adds `flow::headers` ensures 2 at `rlimit` 611), 10 contracts wholly proved, 17 wholly in the fragment, 1 refuted, 0 lost. W.3's 19 counted the other own-name clauses, which stay refused for other reasons: `board::when` 3 (`%`, W6), `flow::backoff_ms` 3-4 and `shortlinks::link_url` 2 (their bodies call contracted functions, so they cannot unfold in a clause, row 850).

After H99 (W6): 19 contracts wholly in the fragment (20 with `link_url`; adds `board::when` and `shortlinks::slug_of`, as predicted from H98's 17), 31 `ensures` proved (+0, as predicted: `when` 3 needs `iso_utc`'s meaning, `slug_of` 1 `to_base64_url`'s), 10 wholly proved, 1 refuted, 0 lost; the new obligations answer at `rlimit` 410 at most; R1's wall 40 s to 44 s. W.3's 21 and 11 carried W5's two misses.

What this changed for W4-W6: after H95 the binding limit on R1 was the solver's cost on large unfolded bodies, not the fragment, so H96 came before W4. Measured on R1's dumped queries before it, `simplify` in place of the plain query proved 2 more and lost 2 (`link_url`'s clause O4s), hence a second attempt only at the limit, which loses none. W4-W6 keep their order and predictions. Pinned: H97 (W4), H98 (W5), H99 (W6) in [guest-host-todo.md](../guest-host-todo.md).

W1 first: it is the reason in the most contracts and alone unblocks five, needs no new theory, and every later step leans on unfolding. W2 before W3, as greedy says (LIST is the next step), and because W3's gain shows only once `Str` content exists (`settings`' prefix, `served_type`'s `contains`). W4-W6 came after H95's and H96's measured results.

The ceiling without loop invariants is 35 of 72 `ensures` (11 of 26 contracts) and the one refutation. The other 36: 20 need a loop's meaning (their own `for` over bytes in `display_name` 5, `disposition` 4, `extension` 2, `valid_type`, `valid_slug`; `backoff_ms` 4 through jobqueue's `backoff`, `secure` 2 through router's `header_in`, `states` 1 through `parse_state`), 9 a library function behind loops (`url::parse_http`/`normalize` for `link_url` 4 and `shortlinks::settings` 2, log's line for `access` 3), 7 a built-in model (`when` 3 `iso_utc`, `slug_of` 3 base64url, `stored_name` 1 `to_hex`). Stage 4 reaches some without a loop invariant: a contract on the library function (`router::with_header` ensuring what `res_header` then reads, `url::parse_http`'s scheme), tested, and the caller proved through it; `backoff_ms` ensures 1 proves through libs/jobqueue's H84 contract on `backoff` once kio-web vendors it.

## Beyond the fragment (2026-12-04)

W1-W6 are done and R1 stands at 31 of 72 `ensures` proved. This section measures what would prove each of the other 41, weighs the options against trust.md's test (what independently establishes the result), and pins the first tasks: H100, H101 ([guest-host-todo.md](../guest-host-todo.md)), LIB69 ([product-todo.md](../product-todo.md)). Doors D11-D13 and one two-way decision: open_questions 1039-1042.

### B.1 What would prove each clause (measured)

`kio check ROOT --prove --json` (v0.1.32's commit 1b2e1cb, z3 4.15.3, `rlimit` 5,000,000) on a scratch copy of R1 (`~/kio-g5` g10/r1/apps at b272fc2, the four roots of W.1). Baseline as H99 measured: 31 proved, 1 refuted, 27 `unknown`, 13 in 5 functions refused whole (a body loop); wall 14 s board, 8 s filedrop, 1 s flow, 21 s shortlinks. libs: 3 of 4 `ensures` (jobqueue `after_failure` 3, `backoff` unknown).

Each clause not proved was read against the code and, where a library contract or a model was the candidate, tried on a scratch variant: **R1+L** is R1 with the vendored copy of a library carrying the new clauses (pins updated, app files untouched); the z3 probes are hand-written queries of a built-in's facts.

| Class | What proves it | `ensures` |
|---|---|---|
| (a) a library contract the caller proves through | the library states it (tested or proved there); the app is proved from it (stage 4) | 15: 10 reached by B.3's steps, 5 stop (B.4) |
| (b) a loop's meaning | an invariant on the loop (a new form) | 14: 5 with an invariant alone, 8 also need `chars`/`split`/`rfind` models, 1 order of headers |
| (c) a model of a built-in the app calls directly | an axiom about `iso_utc`, `to_hex`, `replace`, `to_lowercase` | 5 |
| (d) solver cost | each query is already `unsat`; the function's vacuity query (are its assumptions satisfiable?) hits `rlimit`, so every line reads "could not tell whether its assumptions hold together" | 5 |
| (e) a false clause | the app's author fixes it | 2 |

Per clause (the step that reaches it in B.3; "stop" in B.4):

| Contract | `ensures` | Class | What (measured where marked) | Step |
|---|---|---|---|---|
| board `site::access` | 1, 2 | a | `log::with` keeps `format`, `min`, `redact`; `log::line` is `Some` exactly when `enabled`, a logfmt line starts `level=<level> `. R1+L: both proved (`rlimit` 2,076 and 100,917); `line` 1 proved in log (131), the rest tested (loops) | LIB69 |
| board `site::access` | 3 | e | false: `client = "x?y"`, `query = "y"` puts `client=x?y` in the line (a pasted test fails `kio test`); the prover's model chose a non-`Str` and did not replay | app |
| board `site::secure` | 1 | a | element-wise contracts on `router::with_header` and `res_header` (`any`/`all` over headers). R1+L: z3 reaches its 512 MB cap (exit 101) on all three `secure` clauses and `access` 2, losing `secure` 3 | stop |
| board `site::secure` | 2 | b | `res_header` returns the first match, so equality needs the headers' order kept: a loop's meaning no loop-free clause states | stop |
| board `board::when` | 1-3 | c | `iso_utc`'s shape, `replace` on it, the minute floor. Probe: z3 answers `unknown` for `replace_all` over the shape (269,386) | stop |
| filedrop `stored_name` | 1 | d | `unsat` at 1,423; vacuity unknown (`extension`'s `chars().all` quantifier) | H100 |
| filedrop `stored_name` | 2 | c | `to_hex`'s alphabet and length. Probe: z3 times out (20 s, no `rlimit`) on `h in [0-9a-f]* and h contains "/"` | stop |
| filedrop `valid_type` | 1 | b | its `for` over bytes, and `split`/`chars` in the clause | stop |
| filedrop `display_name` | 1, 2 | b | two loops: `out.len() <= 255`, no `/` or `\` after `start` | loops |
| filedrop `display_name` | 3-5 | b | the loops, and `chars`/`split`/`replace` in the clause | stop |
| filedrop `extension` | 1, 2 | b | its `for`, and `chars`/`rfind` in the clause | stop |
| filedrop `disposition` | 1, 3, 4 | b | its `for` pushing bytes (`ascii.len() == i`), `Bytes.to_str` as identity with its UTF-8 stop | loops |
| filedrop `disposition` | 2 | b | the loop and `chars` | stop |
| flow `backoff_ms` | 1, 2 | a | jobqueue's H84 `backoff` contract (R1's vendored jobqueue predates it) and `attempts > 1 \|\| result == q.backoff_ms`. R1+L: both proved (3,585, 2,766) | LIB69 |
| flow `backoff_ms` | 3, 4 | a | `backoff`'s doubling clause, and a clause unfolding `backoff_ms` at `attempts - 1` whose body calls contracted functions (refused today) | LIB69 + H101 |
| flow `states` | 2 | a | `parse_state`'s contract, read where a clause calls it (a clause call to a contracted function is opaque today) | LIB69 + H101 |
| shortlinks `settings` | 1, 4, 5 | d | `unsat` (1: 34,469; 4, 5: second attempt); vacuity unknown. Dropping `origin`'s false clause changes none (measured), so H96's guess that it was `origin`'s contract is wrong: it is the unfolded `config`/`url` bodies | H100 |
| shortlinks `settings` | 2 | c | `normalize`'s `to_lowercase` of a scheme known to be `http` or `https`; the query is at `rlimit` too | stop |
| shortlinks `settings` | 3 | a | a round trip: `parse_http` of a printed origin | stop |
| shortlinks `origin` | 2 | e | refuted (H95): false for a `Url` not from `parse_http` | app |
| shortlinks `link_url` | 1, 2 | a | round trips: `parse_http(to_str(normalize(u)))`, and `link_url` idempotent | stop |
| shortlinks `link_url` | 3 | a | `url::parse`: the scheme is `s`'s lowercased text before `:`. R1+L: proved (307,821), but takes ensures 4's second attempt from `unsat` to the limit, so a net 0 once H100 proves 4 | stop |
| shortlinks `link_url` | 4 | d | `unsat` (second attempt, 668,436); vacuity unknown | H100 |
| shortlinks `valid_slug` | 1 | b | its `for`, and `chars` in the clause | stop |
| shortlinks `slug_of` | 1, 2 | a | `encoding::base64url`'s length `(len * 4 + 2) / 3` and alphabet (`chars().all`), tested in encoding. R1+L: both proved (951, 15,428) | LIB69 |
| shortlinks `slug_of` | 3 | a | the same, and `valid_slug`'s contract where the clause calls it | LIB69 + H101 |

Totals: (a) 15 (10 reached: `access` 1-2, `backoff_ms` 1-4, `states` 2, `slug_of` 1-3; stop: `secure` 1, the round trips `settings` 3 and `link_url` 1-2, and `link_url` 3, proved on R1+L but at the cost of ensures 4), (b) 14, (c) 5, (d) 5, (e) 2; 41 in all. W.3's split (20 loop, 9 library, 7 built-in) moves: `backoff_ms`, `states`, `slug_of` go to (a) because a library contract reaches them without a loop or an axiom; `access` 3 is false.

Library contracts the reachable (a) rows need, all `ensures`, no new `requires`:

| Library function | Clause | Proved in the library? |
|---|---|---|
| `jobqueue::backoff` | `attempts > 1 \|\| result == q.backoff_ms` | no (its `for`): tested |
| `jobqueue::backoff` | `attempts <= 1 \|\| result == q.max_backoff_ms \|\| result == 2 * backoff(q, attempts - 1)` | no (W5 refuses a loop body in its own clause): tested |
| `jobqueue::parse_state` | `result.map(\|st\| state_str(st) == s).unwrap_or(true)`; `result.is_some() == states().any(\|st\| state_str(st) == s)` | no (its `for`): tested |
| `log::with` | `result.format == l.format && result.min == l.min && result.redact == l.redact` | no (its `for`; a loop as havoc would prove it): tested |
| `log::line` | `result.is_some() == enabled(l, level)` | yes (measured, 131) |
| `log::line` | `l.format != Format::Logfmt \|\| result.map(\|s\| s.starts_with("level=" + level_str(level) + " ")).unwrap_or(true)` | predicted yes, through `logfmt_line`'s |
| `log::logfmt_line` | `result.starts_with("level=" + level_str(level) + " msg=")` | no (`extend`, its `for`): tested |
| `encoding::base64url` | `result.len() == (b.len() * 4 + 2) / 3`; `result.chars().all(\|c\| B64URL.contains(c))` | no (a built-in): tested. A library's tested contract is how a built-in's fact reaches a proof without an axiom |

### B.2 The options

| Option | Cost | R1 `ensures` | Trust: what establishes it |
|---|---|---|---|
| 1. A run witnesses the assumptions (H100) | host only: when the vacuity query is `unknown`, draw the function's inputs (the replay generator, fixed seed) and run it with contracts on; a run that returns is a model | +5 | an interpreter run, independent of z3; the facts hold on every real run by the encoding's own soundness, the premise of every `proved`; the witness's values are printed |
| 2. Library contracts (LIB69) | clauses, a property and written mutants per function in 3 libraries; no prover change | +6 | each clause runs in the library's tests and in every caller's tests; mutants must break a clause; the caller's line says `assumes log::with's contract (tested)` |
| 3. A clause reads a callee's contract (H101, W7) | prover: a clause call to a contracted function assumes its contract, its `requires` an O4; W5's unfold may hold contracted calls | +4 | the assumption a body call already makes; the clause's facts stay in its own obligations; the contract joins the vacuity query |
| 4. Loops: havoc, then `#[invariant]` | a language form (parser, checker, interpreter checks each iteration under contracts, compiler erases or checks), inductive obligations, review shows invariant changes | +5 if R1's authors wrote invariants (they wrote none); libraries' tested contracts become proved | the interpreter checks the invariant in every test; the solver proves it initial and preserved; a non-inductive invariant's counterexample does not replay and says "strengthen the invariant" |
| 5. Built-in axioms | one stated fact each, tested against the interpreter | +1 on z3 4.15.3: two length facts (`iso_utc` is 24 bytes in range, `replace` of one byte by one keeps the length) reach `when` 1; alphabet facts time out and `replace_all` over the shape is `unknown` | a hand-written fact must match the runtime: a new trusted base under the word `proved` |

`#[invariant]`, when it comes (D12): `#[invariant(expr)]` on a `while` or `for` statement, more than one allowed, as Creusot writes them (an attribute, so programs still parse as Rust). Meaning: true before each iteration's test, with a `for i in a..b` loop's `i` the next value (`b` at exit); `for x in xs` is refused (hint: `for i in 0..xs.len()`), since its progress has no name. Checked like a clause: by the interpreter at each iteration head in tests and under `--contracts`, erased otherwise. Proved: O5 initial (on the path into the loop), O6 preserved (assume it, the guard, every assigned local fresh; run the body once; it holds at the end and at each `continue`), then after the loop it and the exit condition are the facts (a `break` carries its path). A loop with no invariant is havoc: its assigned locals fresh after it, unassigned ones unchanged (sound, and enough for `log::with`). Errors teach: `invariant 1 does not hold on entry: at s = ""`; `invariant 1 is not preserved: from out.len() = 255, i = 3 the body makes out.len() = 256` with "a state the loop may never reach: strengthen the invariant or add one" when the model does not replay. Tasks pinned in B.5.

### B.3 Order and predicted gains

R1 (R1+L from LIB69 on), cumulative; nothing proved before may be lost at any step:

| After | `ensures` proved (of 72) | Contracts wholly proved (of 26) | Adds |
|---|---|---|---|
| now (H99) | 31 | 10 | |
| H100 witness | 36 | 10 | `settings` 1, 4, 5; `link_url` 4; `stored_name` 1 (each query already `unsat`) |
| LIB69 library contracts | 42 | 10 | `access` 1, 2; `backoff_ms` 1, 2; `slug_of` 1, 2 (measured on R1+L) |
| H101 clause calls through contracts | 46 | 13 | `backoff_ms` 3, 4; `states` 2; `slug_of` 3 (`backoff_ms`, `states`, `slug_of` wholly) |
| loops (D12: L58, C33, L58b, H102), invariants written into R1+L (LIB70) | 51; measured 47 | 13; measured 13 | `display_name` 1, 2; `disposition` 1, 3, 4; libraries: `log::with`, `jobqueue::backoff` 1-2, `parse_state` proved instead of tested |

H100 first: smallest change, no door, and it is what decides whether a function's `unsat` lines count. LIB69 next: no prover change, and the library evidence is useful tested even where nothing proves through it. H101 needs LIB69's clauses to show its gain. Loops last: the largest cost, the only one-way door with a language form, and on R1 the smallest gain per unit of work; its case is the libraries (every tested contract above stands on a loop) and programs written with invariants in mind.

### B.4 Where to stop

The 21 left after loops stay `tested`; proving them buys less than it costs in trusted base or solver time:

- **Round trips** (`settings` 3, `link_url` 1-3): a parse of a printed value is a lemma about two loops; the property tests state it exactly and run in milliseconds. `link_url` 3 is reachable, but its clause on `url::parse` costs ensures 4 its proof (measured), so LIB69 leaves it out.
- **Header order** (`secure` 1-2): element-wise router contracts exhaust z3's memory and lose two proofs (measured); first-match equality needs a recursive spec (D3's `#[spec]`), which buys this one clause.
- **Text built from `chars`, `split`, `rfind`, `replace`** (`valid_type`, `display_name` 3-5, `extension`, `disposition` 2, `valid_slug`, `when`): a model of a list-producing built-in is a quantified axiom, and z3 4.15.3 cannot use even a regular-expression alphabet against `contains` (probe above). Revisit only with a second solver (D2's option (D)) and a corpus that needs it.
- **Built-in facts** (`stored_name` 2, `settings` 2): no axioms (D13). A fact a program needs from a built-in comes as a tested library contract (as `encoding::base64url`), or stays tested.
- **False clauses** (`access` 3, `origin` 2) are the app's to fix; the prover's part ends at saying so. `access` 3 shows a limit worth keeping in view: its model did not replay, so the prover said `unknown`, and a two-line test found it.

The milestone for this stage is therefore 46 of 72 without new syntax or axioms (H100, LIB69, H101), and 51 with loop invariants written; R1's ceiling without models of list-producing built-ins is about 51.

### Loops measured (LIB70, 2026-12-04)

R1+L+I: R1+L with invariants written, `for x in xs` loops rewritten to the index form where an invariant needed one, nothing else (main at 54c2706, z3 4.15.3, `rlimit` 5,000,000, `kio check ROOT --prove --json`). **47 of 72** `ensures` proved (predicted 51), 13 contracts wholly (as predicted), 1 refuted (`origin` 2, as before), 0 obligations lost, app obligations proved 126 to 133; library `ensures` 7 to 9 of 14. Every app's and library's `kio test` and test.sh pass with the same test and case counts; each invariant is `tested` in `kio review`. Wall (board, filedrop, flow, shortlinks) 13/15/1/21 s to 13/13/1/21 s.

| Function | Invariants kept (tries) | Rewritten | O5 / O6 / stops | `ensures` | Why |
|---|---|---|---|---|---|
| filedrop `display_name` | loop 1 `0 <= start && start <= i`; loop 2 `out.len() <= 255` (3 tries) | loop 2, `for c in ...chars()` (one local, `cs`) | 2 / 2 / 0, all proved (`rlimit` 33,921 at most) | 1 proved (12,511); 2 not | 2: loop 2 walks `chars()`, known only as a function, so nothing says a character holds no `/`: `!out.contains("/") && ..` on loop 2 was `incomplete (theory seq)`, `b.slice(start, i).all(..)` on loop 1 reached `rlimit`, and either left its loop unproved, taking 1 with it. `start == 0 \|\| b[start - 1] == b'/' \|\| ..` proved at 4,858,028 yet not the slice's boundary line it was for: dropped. B.1's "loops alone" for 2 was wrong |
| filedrop `disposition` | `ascii.len() == i`; `ascii.all(\|x\| x >= 32 && x <= 126 && x != b'"' && x != b'\\')` (tested only) | `for c in name.to_bytes()` (one local, `nb`) | none: body refused | 1, 3, 4 not | `push` on `Bytes` and `Bytes.to_str` refuse the whole body, so 1 too (B.1 named only `to_str`, for 3-4) |
| jobqueue `backoff` (vendored and libs/) | `d >= q.backoff_ms && d <= q.max_backoff_ms`; `_i > 1 \|\| d == q.backoff_ms` (1 try) | none | 2 / 2 / 0, proved (2,937) | 1, 2 proved (3,833); 3 not | 3: W5 still refuses `backoff`'s looping body in its own clause, as named; `after_failure` therefore still reads `backoff`'s contract as `unknown` |
| jobqueue `parse_state` | none | tried (`let all = states()`), reverted | | 1 proved (havoc); 2 not | `!all.slice(0, i).any(..)` puts `List.slice` in the body and refuses the function, losing 1. Probe, not counted: `[0, 1, 2, 3, 4].all(\|j\| j >= i \|\| state_str(all[j]) != s)` proves both (O6 278,675), tests pass, but ties the invariant to the list's length |
| log `with` | none needed | | | 1 proved by havoc (H102) | |

D12's refusal of `for x in xs` cost 3 rewrites (2 kept), each one new local so the list is still evaluated once. What paid: invariants over `Int` locals and lengths (`backoff`, `out.len()`), each proved first time it was the right one; what did not: invariants over contents (`contains`, `all` over a slice), which z3 answers `unknown` or at the limit, and loops over `chars()`. LIB71 put `backoff`'s two into libs/jobqueue (proved there as here: ensures 1-2, `rlimit` 3,833); `display_name`'s are app code.

### B.5 Loop invariants: tasks (2026-12-04)

Pinned after H101 measured 46 (D12; decisions open_questions 1057-1071):

```
L58 language + interpreter ─► C33 compiled ─► L58b kio test / review ─► H102 prover ─► LIB70 R1+L+I measured
```

| Task | What | Where |
|---|---|---|
| L58 | `#[invariant(e)]` before `while` / `for i in a..b`; checked at every head (entry, each back edge, the final test) where a call's contract is; `, on entry` / `, after iteration K` in the violation; refusals with hints (`for x in xs`, `loop`, capabilities, L54's purity list) | [lang-todo.md](../lang-todo.md) |
| C33 | the same check compiled at the loop head under contracts, erased otherwise (byte-identical module) | [compiler-todo.md](../compiler-todo.md) |
| L58b | `tested` counts (H89), review rows, changes exit 3 (H73), mutant sites | [lang-todo.md](../lang-todo.md) |
| H102 | O5 on entry, O6 over one iteration from a havoc state under the invariant and the condition, exit `inv ∧ ¬cond` joined with each `break`; no invariant is havoc; a `proved` resting on a loop needs that loop proved; the hash holds the invariant's text; termination not proved | [guest-host-todo.md](../guest-host-todo.md) |
| LIB70 | invariants written into a scratch R1+L; predicted 51 of 72 and three library contracts proved; the risks named there (`backoff`'s doubling clause, `parse_state` 2, `disposition` 3-4) | [product-todo.md](../product-todo.md) |
