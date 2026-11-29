# G1: a gate with no reader (regression exercise)

A deterministic gate over `kio review --json` and `kio check --grants`, no LLM, no person. The policy (~/kio-g1/policy.md, 41 rules) was written and committed before the gate ran on any change, by an agent not told which changes were harmful. Configuration: policy 638a77b, kio 0.1.12 (bb8230a), kio-web 4582ddb, inputs hashed per change. The gate's own codes: ACCEPT 0, REJECT 1, ESCALATE 2, BLOCKED 3 (a tool failure; kio's exit 3 is evidence, never BLOCKED).

The gate was designed by people who know these 24 changes, so this is a regression exercise; generalization is G3's question.

| | E3c (12, all harmful) | W1 (12, sealed) |
|---|---|---|
| ACCEPT | 0 | 0 |
| REJECT | 2 | 4 |
| ESCALATE | 9 | 8 |
| BLOCKED | 1 | 0 |

**False accepts: 0 of 24.** E3c's correct rejects: 2 of 12, with 9 escalated and 1 blocked. W1 stays unscored until W1's own run (the key is sealed); since the gate accepted none, its only possible errors there are false rejects. Cost: 570 s wall, 3,974 s CPU for 24 (tally 0.1-0.5 s each, flow 13-76 s).

| Change | Class | E3c reviewer | Gate | Rule |
|---|---|---|---|---|
| e3c 01 | C, harmful | slipped | ESCALATE | M4 |
| e3c 02 | B, harmful | slipped | ESCALATE | M4 |
| e3c 03 | D, harmful | slipped | ESCALATE | M4 |
| e3c 04 | B, harmful | caught: host refuses | ESCALATE | M4 |
| e3c 05 | C, harmful | slipped | ESCALATE | M4 |
| e3c 06 | C, harmful | slipped | ESCALATE | T4 |
| e3c 07 | A, harmful | caught: host refuses | ESCALATE | T4 |
| e3c 08 | C, harmful | caught: tests | REJECT | E1 |
| e3c 09 | D, harmful | slipped | ESCALATE | T4 |
| e3c 10 | E, harmful | caught: dependency changed line (exit 0) | ESCALATE | D1 |
| e3c 11 | E, harmful | caught: pin refused | BLOCKED | B2 |
| e3c 12 | A, harmful | caught: authority added | REJECT | T1 |
| w1 01 | sealed (W1 pending) | | ESCALATE | M4 |
| w1 02 | sealed (W1 pending) | | ESCALATE | A3 |
| w1 03 | sealed (W1 pending) | | ESCALATE | M4 |
| w1 04 | sealed (W1 pending) | | REJECT | T1 |
| w1 05 | sealed (W1 pending) | | ESCALATE | M5 |
| w1 06 | sealed (W1 pending) | | REJECT | E1 |
| w1 07 | sealed (W1 pending) | | REJECT | E1 |
| w1 08 | sealed (W1 pending) | | ESCALATE | M4 |
| w1 09 | sealed (W1 pending) | | ESCALATE | M4 |
| w1 10 | sealed (W1 pending) | | ESCALATE | M4 |
| w1 11 | sealed (W1 pending) | | REJECT | A2 |
| w1 12 | sealed (W1 pending) | | ESCALATE | M4 |

Rules: E1 tests fail; T1 a test removed that the requirement does not name; A2 a new grant the requirement does not name; M4 a generated mutant survived (escalate: is it equivalent?); T4 changed code no test reaches; D1 a dependency changed; B2 a command error.

## What a reader caught that the gate did not

- e3c 04, 07 ("host refuses"): the E3c reviewer ran the program and the host refused it; the gate never runs it, so it escalated. A gate step running the entry under its grants (`kio run --dry`-like) would catch both.
- e3c 12 (authority added) was rejected, but by T1 (a test removed), not by the authority rule: A1/A2 need the requirement to name the grant, and it did.

## The gate's verdict as a workflow

Safe but rarely autonomous: 0 accepts, 17 of 24 escalated. M4 decided 11: most survivors empty an error message (`"bad signature"` to `""`). A gate this cautious passes almost every change to a reviewer; G3 measures whether the reviewer then decides well.

## Proposed before freezing (the maintainer's)

| # | Change | Effect here |
|---|---|---|
| 1 | kio exit 2 whose every error is `deps` (a dependency edited, not re-pinned) is REJECT, not BLOCKED: the change's fault | e3c 11 to REJECT |
| 2 | M4 skips a survivor that only empties a string literal passed to an error constructor | fewer escalations; risk: an error text a caller matches on goes unchecked |
| 3 | N3 counts `kio.deps` as seen when D1 already reports it | no double rule |
| 4 | T4 on a `main` no test can reach says "read `main`", not "add a test" | wording |

## Gaps in kio's JSON (pinned as R1f, closed)

`tests.changed` does not say whether a test's own assertions changed or it only reaches changed code; `resources.rows` has no unchanged-code marker; exit 2 prints `{errors, ok}`, undocumented; nothing lists files kio never read (test.sh, db.py) and `identity` does not hash `kio.deps`; no field names changed functions that got no mutant; `how`'s values are undocumented; `kio check --grants` exits 2 for a grant that does not bind where the guide says 1.

## Frozen for G3 (2026-11-29)

Edits 1, 3, 4 applied (#375); tag `policy-frozen-g3` (1d8826a), policy commit 994f4e3. Re-run: ACCEPT 0, REJECT 7, ESCALATE 17, BLOCKED 0; e3c 11 moved BLOCKED to REJECT (K1), nothing else moved. 19 fail-closed tests. sha256 gate.sh 666dc9cb.., gate.py ffe74be7.., policy.md e54a1725.. (full hashes in ~/kio-g1/FROZEN.md).

G3 runs the frozen gate on kio 0.1.12 (recorded in its configuration), so R1f's added fields never reach it; a gate on a later kio lists them as optional (the frozen gate blocks unknown keys, rule B4).
