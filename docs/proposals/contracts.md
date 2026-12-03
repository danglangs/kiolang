# Checked contracts on pure functions (PROP-CT)

Proposal, 2026-12-03, for the maintainer (roadmap "Order of work" 4; product-todo PROP-CT). Direction approved 2026-12-03; stage 1 is not committed: one prototype task, [PROP-CT-P1](../product-todo.md), decides whether it is built. Evidence: G5's two false accepts were weakened named tests, and G6 caught them only by scanning test bodies for the requirement's literals ([g3-hybrid.md](g3-hybrid.md) "G5 scored set", "G6 replay"); trust.md's open row "is it right on any input?".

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

Each clause's status: `proved` (stage 3 only: discharged with stated assumptions), `tested` with the count of tests and property cases that reach the function (static reach, as `changed, reached by no test` counts; a run-time evaluation count waits on the same decision as H72's asserts, open_questions 784) and the configuration (seed, cases, grants), or `not checked` with why (no test reaches it; the test failed; vacuous). `--json` `contracts[]`: `{function, program, clauses: [{kind, index, text, span, status, tests, cases, change, old_text}], discarded: [{clause, cases}]}`.

**Mutants.** Body mutants are the point: one that breaks an `ensures` is killed by a property without an assert, and the kill names it (`killed by: after_failure_holds (contract: ensures 1)`). Clause mutants: each `ensures` clause is a site with the generated edit list (`<` to `<=`, `==` to `!=`, `&&` to `||`, a literal plus 1, ..); a survivor says the tests never evaluate the clause at its boundary, shown as above. `requires` clauses are not mutated: a tightened `requires` only discards cases, which no test fails on; instead each `requires` clause's discard count over the properties is shown (`requires attempts >= 1: discarded 48 of 200 cases`), which is where an over-strong precondition shows.

### What a contract does not do

- It checks the cases that ran. It does not make the relevant case run: `after_failure_holds` without `within(1, 20)` on `attempts` never meets `attempts == q.max_attempts` on small limits, and the contract holds vacuously there. The property's inputs, the example tests and the discard counts are what show coverage.
- It is not independent of its author. The same agent writes the requirement's reading, the code, the contract and the tests; a wrong reading is wrong in all four. What a contract adds: the reading is in one place, executable on every input and reusable by every later test, and a reviewer compares one clause with the requirement instead of a test file. Independence comes from the gate's evaluator-written cases (stage 2) and from a proof (stage 3), not from the clause.
- It does not prove the clause captures the requirement; nothing in kio does. The gate checks the requirement's stated cases pass through the contract (below).
- Trust claims stay separate: the host enforces grants and quotas independently of the checker; a contract's status comes from the checker and the test run, which the host does not independently verify. A clause is evidence of the `tested` kind in trust.md's levels, never `enforced`, under mode (a).

## Stage 2: what a G7+ gate reads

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

| | |
|---|---|
| fragment | `Int` with i64 semantics (overflow is a proof obligation, never assumed away), `Bool`, comparisons, `&& \|\| !`, `if`, `match` on enums, struct fields, `len()` of `List`/`Str`/`Bytes` as a non-negative integer, `is_some`/`is_ok`, `within`; bodies of `let`, `if`, `match`, `return` and calls to contracted pure functions used through their contracts (modular); no loops, `Str` contents, `Float`, `Map` or closures in stage 3 |
| where | a crate `prove/` in the workspace, over `lang`'s IR; `lang` stays dependency-free. It emits SMT-LIB to a solver binary found on PATH (z3 or cvc5; none: `not checked  no solver`), so the workspace gains no native dependency |
| how run | `kio prove prog.kio [--timeout]` per clause: `proved`, `not in fragment (why, at span)`, or a counterexample printed as a property's minimal input (a test to paste). `kio review` runs it as it runs `kio test` |
| shown | `proved   after_failure: ensures 1 (z3 4.13, 0.2 s; assumes: callees meet their contracts, i64 arithmetic, no loops)`; Identity gets the solver's version and the obligation's hash |
| trust | the solver joins Wasmtime as a component the review trusts; a proof is recomputed each review within `--timeout`, never stored |

A proof discharges the clause, not the requirement; a proved vacuous clause is still vacuous, and CT5 still applies.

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

Stage 1 would split as below; none is pinned until PROP-CT-P1 reports.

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

Statuses everywhere: `proved` (every obligation discharged under stated assumptions), `tested` (with case and discard counts and the configuration), `unknown`, `refuted` (a counterexample, minimized). `unknown` never becomes `proved`; a property that discards most inputs is shown as weak, not reassuring.

Review: every contract change is shown and escalated at first (strengthened `requires`, weakened `ensures`, a removed clause, a previously proved obligation now unknown, a new assumption); a semantic weakened/strengthened classification may come later, never from text matching. A contract change is authorized like a grant: the requirement's `json gate` block names it, or the gate escalates.

Out of scope until stated: persistence. A proved pure transition says nothing about the database applying it atomically; the report names that assumption until the persistence layer has its own contract.

Milestone after stage 2: one flow transition and one caller, verified compositionally; planted bugs fail verification; a replacement implementation that keeps the contract keeps the caller's proof.

