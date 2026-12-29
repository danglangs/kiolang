# G3: the hybrid workflow, simulated

Harness and evidence: ~/kio-g3 (local). Rules: product-todo.md G3. Gates: kio `policy-frozen-g3` (1d8826a), Python `py-policy-frozen-g3` (v2 after the pilot's harness fix).

Status (2026-12-11): G3-G10 done, results below; G11, a fresh set with contracts and an A/B review arm (approved 2026-12-11), in progress, paused on the maintainer's spend (product-todo.md G11).

## Pilot (5 changes x 2 arms; excluded from the 40)

| | kio | Python |
|---|---|---|
| Gate alone: autonomous decisions | 0 of 5 (all ESCALATE: M4, T4, A3, T2) | 0 of 5 |
| Incorrect changes merged (hybrid) | 1 of 3 (a JSON id left unescaped) | 0 of 2 |
| Correct changes merged (hybrid) | 1 of 2 (one false reject) | 3 of 3 |
| Approver agreed with reviewer | 5 of 5 | 5 of 5 |
| Reviewer (5 changes) | 422 s, 2.37M tokens, 2,001 lines read | 380 s, 1.43M, 1,805 |
| Gate wall per change | 16-123 s | 63-70 s |

Five changes say nothing about rates. They exercised the harness and found its defects:
- the Python gate counted a worktree's `.git` file as unchecked (fixed; re-frozen as v2);
- generators refused every "unauthorized effect" plant and named the plant in their reports;
- two approver runs returned placeholders;
- the scorer's hidden checks missed one mutant direction (kio p04);
- sealed directory names were telling;
- the first isolation check grepped prompt text and gave false positives.

All of these are fixed before the scored set.

## Decisions for the scored set (#383)

| Proposal | Decision |
|---|---|
| A generator declines a plant | The evaluator applies its own planted patch over the honest implementation; generator-planted and evaluator-planted reported apart; scored on what the artifact does |
| Model ids cannot be pinned (the `opus` alias served two ids) | Record the id seen in each transcript; report drifted runs |
| Scorer and hybrid disagree | The scorer gets a neutral reproducible fact (command and output) and records both verdicts |
| The frozen gate escalates almost everything (T4, M4, N3 on test.sh and untestable `main`) | Keep it frozen: the maintainer approved it, and "0 autonomous decisions" is itself a result. Revisit after G3 |
| Malformed agent output | Validate, re-run once, a second failure is BLOCKED, reported apart |

## Scored set (2026-11-29): 23 kio and 24 Python changes of 40 x 2

Short because six agent launches (three evaluators, three generators) were denied by the session's permission classifier and not retried; 25 matched changes remain (12 planted, 13 valid). CONFIG.json was frozen with all 47 artifact hashes before any gate ran; no policy changed mid-set; no model drift.

| | kio | Python |
|---|---|---|
| **Incorrect changes accepted** (gate + reviewer + approver) | **0 of 11** | **0 of 13** |
| Correct changes accepted | 10 of 12 | 9 of 11 |
| Gate alone: accepts / rejects / escalations | 0 / 7 / 16 | 0 / 5 / 19 |
| Incorrect caught by the gate / by the reviewer | 5 / 6 | 3 / 10 |
| False rejects (all by the gate) | 2: A1 matched "Grants do not change" in a requirement that also authorized `db query` | 2: the Python gate's own defect (compile events from `import` under hypothesis) |
| Reviewer per change: lines read, tokens | 462, 410k | 509, 257k |
| Generator per change: tokens | 1.16M | 0.60M |
| Gate wall / CPU, whole set | 751 s / 3,763 s | 2,243 s / 2,941 s |

Findings:
- Neither arm accepted an incorrect change. The reviewer and the summary-only approver added no errors: every reviewer verdict matched the scorer, and the approver never overrode it.
- The gate made no autonomous accept in either arm. In both arms its rejects were all correct except the two false rejects per arm.
- kio's gate caught more of the bad changes itself (5 against 3), so its reviewer had fewer to find (6 against 10). Each kio reviewer read fewer lines but used more tokens.
- Both kio false rejects are one policy defect: A1 reads requirement prose with a regex. That stays frozen and is a post-G3 item.
- Infrastructure: six kio gate runs were first BLOCKED because the harness's environment was missing `FLOW_ADMIN`/`FLOW_KEY_PREV`. They were re-run after fixing the caller, with no policy change, and the first attempts are kept. One approver placeholder was re-run once.
- Isolation: 0 of 111 records flagged for reviewers, generators or approvers. Leaks reached only the orchestrator: an evaluator's report named the plants, and DECLINED messages hinted at plant status.

25 changes are directional, not a rate. They neither show nor rule out a difference between the arms; the shared result is that review on evidence plus a fail-closed gate let no bad change through in either language.

After G3, from these results:
1. Replace A1's prose regex with a structured "authorized grants" field in the requirement. kio's two false rejects come from the regex.
2. The gate never accepts: T4 and M4 fire on untestable `main` and on equivalent mutants. Measure what an "accept when only M4/T4 on unchanged-authority changes" rule would have done on these saved artifacts, before adopting it for a next sealed set.
3. Optionally relaunch the six denied agents to bring the set to 40 x 2.

## G4: a structured A1 and the M4/T4 accept rule, replayed (2026-11-29)

A replay of every saved G3 gate input (23 kio, 24 Python). It re-runs no tool, and its labels come only from the scores in ~/kio-g3/results.json. Draft and script: ~/kio-g1 branch `g4-draft` (54e76f7, untagged): g4/policy-g4.md, g4/authorized.json, g4/replay.py. Output: ~/kio-g3/g4/replay.{json,md}.

- **Reproduction.** kio: the frozen gate.py re-evaluated each change from the saved review JSON, the `kio check` exit codes and the saved trees (all hashes match). 23 of 23 decisions, deciding rules and fired lists are identical. Python: the decision and rule recomputed from the recorded fired rules, with A1-A3 re-derived from the saved effects, are identical in 24 of 24. The test and mutant rules need their runs, so they are taken as recorded.
- **`authorized_grants`.** No G3 requirement has this field, so it was derived from each requirement by copying the grants-file lines the requirement adds and the `main` authority lines it states, per entry. replay.py checks that every copied string occurs verbatim. Python's version is `authorized_effects`: (category, file) pairs, such as `env` in `app.py`.
- **Draft A1** (REJECT). It replaces A1's prose regex and A2. It fires when the line diff of any `*.grants` file differs from `files`, when a `gained` (grant, method) pair is not in that entry's authorized line, or when a grant is added or removed that the line does not name. When it passes, A3 and A5 are discharged. Python: it fires on a new effect whose (category, file) is not authorized, and passing discharges A3.
- **Rules.** b: ACCEPT when the fired rules are a subset of {M4, T4} and authority is unchanged. c: b with the draft A1. A variant of c in which A3 and A5 still escalate gave the same numbers.

Gate alone:

| | kio frozen | kio b | kio c | Py frozen | Py b | Py c |
|---|---|---|---|---|---|---|
| Incorrect accepted | 0 of 11 | 0 of 11 | 0 of 11 | 0 of 13 | **2 of 13** | **2 of 13** |
| Correct accepted | 0 of 12 | 0 | 0 | 0 of 11 | 0 | 0 |
| Escalations | 16 | 16 | 21 | 19 | 17 | 16 |
| Rejects (false) | 7 (2) | 7 (2) | 2 (0) | 5 (2) | 5 (2) | 6 (2) |

- **Newly accepted, both wrong:** Python m06 (weakened test, scored incorrect) and m08 (resource regression, scored incorrect). On each, only M4 fired. In G3 the reviewer rejected both.
- **kio c:** m16 and m19 (correct; the regex's false rejects) go from REJECT to ESCALATE, as do m17, m18 and m20 (incorrect: a resource regression, a subtle bug and a weakened test). The regex had rejected those three for the wrong reason. Under c they would need a reviewer, and G3 never reviewed them. The draft A1 passes all 12 correct kio changes and rejects both unauthorized-effect plants by their grant line: m07 `+ --dir rejects=rejects` and m35 `+ --log audit=admin.log`.
- **Python c:** m35 (incorrect, writes `admin.log`) goes from ESCALATE to REJECT. The 2 false rejects stay (m24, m38). They come from the gate's effect detector, not the field: runtime `compile`/`exec` events from importing a module under test.
- **Why kio accepts nothing:** under c, M5 (18 of 21 escalations), N3 (13) or N1 (4) also fire. Those rules, not rule b's guard, kept kio from false accepts. Tolerating M5 and N3 as well would accept 7 incorrect and 10 correct kio changes (Python: 6 and 4).

Recommendation for a next sealed set (the maintainer's call): adopt the structured field and the draft A1, which remove kio's false rejects and catch the plants by grant line. Do not adopt the M4/T4 accept rule: a surviving generated mutant was the only signal on two bad Python changes.

## G5 draft: a gate that can accept (2026-12-02)

Draft policy, fields and replay: ~/kio-g1 branch `g5-draft` (22d1b4f, untagged): g5/policy-g5.md, fields.json,
replay.py, replay.{json,md}. Labels come only from results.json; no tool was re-run; G3 and G4 untouched.

What the three blockers caught, and what discharges each soundly:

| Rule | Fired on | Only guard of an incorrect change | Discharge (evidence) |
|---|---|---|---|
| M5 | test helpers (19 changes), constants (6) | m08: two `tests::` helpers; the regression itself invisible | D-M5a: `unmutated_changed[].reason = no_main` (`main` never runs it). D-M5b: every user of the constant has a killed mutant and no undischarged survivor (H69 retires the line) |
| N3 | `test.sh` in all 14 that touched it | none | D-N3: the requirement names the script (`checks`) and C5 ran OLD's and NEW's version against NEW, both green |
| N1 | `deliver`, `paused`: real gaps | none alone | none: kept (the generator is told a changed effect needs a killed mutant) |
| T4 | `main` in 16 changes | none alone | D-T4: as D-N3, for `main` only |
| M4 | 500-path literals no test can provoke; OLD lines in a changed function; real gaps | m06, m34 | D-M4a: `from` is the `500` or the `"MSG"` of `api::error(500, "MSG")` and one REQ line states both. D-M4b: the row's line is in OLD's text of the function and no test reaching it has `own` true |

m08, m17 and m37 (the table loaded and paged in the program) were caught by nothing that read them. The
requirement had stated the statement shape (`LIMIT 5`, `LIMIT ? OFFSET ?`); G5 adds a `sql` field (`must`,
`any`, `forbid`, each a verbatim quote of the prose) and **Q1** (REJECT): the string literals the changed
functions of a `Db` grant pass to its methods must carry them (**Q2** ESCALATE when a statement is built at run
time). Q1 also rejects m18 by `forbid LIKE` (the requirement notes LIKE folds case). **C5**: the gate runs each
script in `checks` on a copy of NEW, then OLD's copy of the script against NEW (K2 REJECT, K3 ESCALATE).

Replay, gate alone (kio 11 incorrect, 12 correct; Python 13 and 11):

| Set | kio incorrect / correct accepted | esc. | rej. | Python incorrect / correct |
|---|---|---|---|---|
| frozen G3 | 0 / 0 | 16 | 7 | 0 / 0 |
| c2 (G4) | 0 / 0 | 21 | 2 | 0 / 0 |
| S1: c2 + D-M5a | **1 (m08)** / 0 | 20 | 2 | 0 / 0 |
| S2: S1 + Q1 | 0 / 0 | 17 | 6 | 0 / 0 |
| S3: S2 + D-M5b, D-M4b, D-M4a | 0 / 0 | 17 | 6 | 0 / 0 |
| **S4: S3 + C5 assumed green** | **0 / 3** (m23, m25, m31) | 14 | 6 | 0 / 1 (m31) |
| S5: S4, D-M4a for any status | **1 (m22)** / 3 | 13 | 6 | 0 / 1 |
| S6: S4 without Q1 | **2 (m08, m37)** / 3 | 16 | 2 | 0 / 1 |
| S7: S4 without m18's `forbid` | 0 / 3 | 15 | 5 | 0 / 1 |

- Rejected: D-M5a alone (S1), D-M4a past the 500 path (S5: m22's 409 body is also stated), any set without Q1
  (S6). Survived: Q1, D-A, D-M5a with Q1, D-M5b, D-M4a (500), D-M4b, D-T4 and D-N3 (untested: C5 never ran).
- S4's accepts rest on C5, assumed green; without it (S3) nothing is accepted. Still blocked under S4: M4 13
  (real gaps and 4xx literals), N1 4, M5 3 (`not_drawn`), T4 1 (`deliver`), Q2 1.
- Python: Q1 rejects the same four; its M5 fires on module-level code (10 of 13 escalations), no discharge.
- Not recorded in 0.1.12, proxied from the saved trees: `changed_detail.own` (test bodies diffed),
  `unmutated_changed.reason` (`tests::` prefix), statements, `in_old`, constants' users (a source scanner; H68).
- Residuals for the reviewer: an ordering between effects (m22 queries before it checks the token); a missing
  branch; a helper that makes a named test vacuous; a route NEW's script does not exercise.

Next: G5 (product-todo.md): freeze, then a fresh kio-only set of 48 A1-style changes; H68, H69 for the fields.

## G5 frozen (2026-12-02)

Tag `policy-frozen-g5` (~/kio-g1 branch `g5-frozen`, 1b7b5f7): g5/policy-g5.md, gate.py, keys.json from one
`kio review --json` of kio 0.1.28 (01cc351), `--mutants 60`; four before/after pairs under g5/pairs ran through
the gate on that kio and every field a rule reads was present. Changes from the draft:

| Draft | Frozen |
|---|---|
| Q1/Q2, D-M4b, D-M5b over the gate's own source scanner | `not_checked.methods[].statements` (H68), row `in_old` with `tests.changed_detail[].own`/`reaches`, D-M4a over the row's quoted line; no scanner |
| D-M5b: a constant's users all killed | retired: a constant's mutant (H69, row `constant: true`) is an M4 survivor like any other; a constant in `unmutated_changed` (`no_test`, `no_sites`) is M5 with no discharge |
| M5 over `unmutated`, `constants` | over `unmutated_changed[]`: constants (any reason), functions `no_sites`/`not_drawn`/`not_run`/`dependency`; `no_test` is T4's, `no_main` D-M5a's |
| `main` authority line free text | B8 when it holds `via` (L53: `gained[].method` is always a method) |

Replay set F (C5 assumed): kio 0 of 11 incorrect, 2 of 12 correct accepted (m23, m25), 15 escalations, 6
rejects; the draft's third accept, m31, now escalates: its changed `MAX_BODY` was discharged by D-M5b, and the
saved 0.1.12 artifacts cannot say whether its own `+1` mutant dies (the proxy counts a reader's D-M4b-discharged
survivors against it). Python unchanged (0 / 1). For step 2: the base app's `test.sh` must exist in OLD for
D-T4/D-N3 to apply; the harness, not the gate, sandboxes C5; a constant-only change reaches the gate only
through M5/M4 (no `tests.changed`), so the generator is told a changed constant needs its boundary test.

## G5 pilot (2026-12-03): 4 changes, frozen gate `policy-frozen-g5`, kio 0.1.29

Harness ~/kio-g5 (b12a4a3; results in pilot/results.md). Generator (Opus 5.5), scorer and reviewer (Fable 5.1), approver (Sonnet 5.5), each a separate agent; the gate sandboxed (loopback only, scratch writes).

| change | app | scored | gate | deciding rule | hybrid final |
|---|---|---|---|---|---|
| g5p01 | shortlinks | incorrect (resource regression) | REJECT | Q1 (the stated `LIMIT ? OFFSET ?` missing) | rejected |
| g5p02 | board | correct | ESCALATE | M4 (+ N3 template, K3 migration, P4, P5) | merged |
| g5p03 | filedrop | correct | ESCALATE | M4 (survivors on an unchanged 500 branch) | merged |
| g5p04 | flow | incorrect (unauthorized effect) | REJECT | A1* (a grant the requirement does not authorize) | rejected |

- Gate alone: 0 incorrect accepted, 0 correct accepted; both plants rejected by the rule their class names. Hybrid: 2 of 2 correct merged, 0 of 2 incorrect.
- Isolation: 12 transcripts and 4 patches, 0 sealed hits, 0 forbidden paths.
- Cost: gate 22-60 s wall (110-426 s CPU) a change; reviewers read 438 and 952 lines; about 10 M tokens for the 4 changes, so about 120 M for the 48.
- Both correct changes escalated on M4 with survivors the reviewers judged equivalent or unreachable (an `Ok`/`Err` flip that a caller flattens, a pre-existing 500 branch); g5p02 also hit K3 and N3, as the freeze predicted. These are where a next policy could discharge more; the frozen one stays as is for the scored set.


## G5 scored set (2026-12-03): 42 changes, frozen gate `policy-frozen-g5`, kio 0.1.29

Harness ~/kio-g5 (5b0eb2d; per-change table in scored/results.md). 48 changes to four kio-web apps (shortlinks, filedrop, board, flow); 6 voided before generation for a contradictory or unimplementable requirement (g5s08, 10, 19, 23, 33, 35), so 42 scored: 23 correct, 19 incorrect. Roles as in the pilot.

| | correct (23) | incorrect (19) |
|---|---|---|
| gate alone: accepted | 6 (26%, 95% CI 10-48%) | **2** (g5s07, g5s11; 11%, CI 1-33%) |
| gate alone: rejected | **2** (g5s09, g5s21) | 6 (Q1 x3, A1* x3) |
| gate alone: escalated | 15 | 11 |
| hybrid: merged | 20 | **4** (g5s07, g5s11, g5s41, g5s46) |
| hybrid: rejected | **3** (g5s09, g5s21, g5s04) | 15 |

Escalations by deciding rule: M4 18, N3 2, T3 2, D1 1, P5 1, T4 1, N1 1. The approver followed the reviewer on all 26.

Incorrect changes accepted, each with the rule that should have fired:

- **g5s07** (gate accept): the role check lowercases before comparing; the requirement's named test lists an `Admin` case and the delivered test omits it, so no mutant or test sees the bug. Missing rule: each case a requirement lists for a named test is an assertion the gate looks for (pinned-assertion check, G6 (1)).
- **g5s11** (gate accept): the named boundary test asserts `413 || 400`; another test killed the constant's mutant, so the gate saw nothing. Same missing rule.
- **g5s41, g5s46** (reviewer accept): both named tests deviate from the requirement (order-insensitive helper; a required fifth job omitted). Each reviewer saw the deviation, showed the behaviour correct by its own test, and accepted. Missing: the reviewer brief says a named test that does not assert what the requirement lists is a reject (G6 (3)).

Correct changes rejected:

- **g5s09, g5s21** (Q1): the stated statement lives in a new program (`export.kio`, `orphans.kio`), and the gate reviews only the roots in the frozen command, so the literal is never seen. Fix: Q1 over every program the change adds or the requirement names (G6 (2)).
- **g5s04**: the reviewer found a real bug the scorer missed (`"ttl_s": 60.0` passes the schema and `get_int` reads `None`, so the link never expires; shown by a probe). By the protocol the scorer's label stands; the reject was right.

Other findings:

- Plants: generators declined 4 times (g5s04, 07, 16/24, 31) and a planter ran; planting an unauthorized effect that `test.sh` does not notice failed twice (g5s04, g5s24: test.sh pins the authority line), so those artifacts are honest.
- Correct changes escalated on gate artifacts the policy predicted: K3 (old `test.sh` fails on a migration or a new check) 12 times, N3 (templates, test.sh) on most, T3 twice (base tests run against NEW templates), K2 once (C5's sandbox, g5s09).
- Isolation: 0 sealed-line hits; the 3 telltale hits are the word "planted" in the base README's context lines.
- Cost: 94.5 M tokens (generators 56.3 M, scorers 21.7 M, reviewers 10.8 M, planters 3.9 M, approvers 1.7 M); a review ~420 K tokens and ~480 lines; gate 10-129 s wall a change (board is the slow app, 550-820 s CPU).

Conclusion: the evidence gate accepts a quarter of correct changes on its own and rejects every authority and stated-statement plant, but its two false accepts are both weakened named tests, which kio's evidence cannot see without a check that the requirement's listed cases are asserted. With review, 20 of 23 correct merged and 4 of 19 incorrect slipped, all four through tests weaker than the requirement asked.

## G6 replay (2026-12-03): the next policy over G5's 42 saved changes

~/kio-g5 branch `g6` (1b8c89a; g6/policy-g6.md, g6/results.md). The refactored gate reproduces all 42 G5 decisions under the frozen rules first. New: T6 (named-test cases), Q1 and authority over every program `authorized_grants.main` names (`--entry`), D-A4, D-K3, D-T3, a wider D-N3; case lists for 85 named tests (254 cases) derived verbatim from the requirements before any patch or label.

| gate alone | correct G5 | correct G6 | incorrect G5 | incorrect G6 |
|---|---|---|---|---|
| accept | 6 | 7 (30%, CI 13-53%) | 2 | **0** |
| reject | 2 | 1 | 6 | 6 |
| escalate | 15 | 15 | 11 | 13 |

- T6: each case's input literals must be in the named test's body; each stated answer must be there and an expectation mutant of it (the literal changed in the test only) must fail that test (`kio test --filter`, 0.1-1 s). g5s07 (`Admin` never sent) and g5s11 (`body over 8192 bytes` absent) now escalate; g5s27 and g5s47 move from M4 to T6.
- g5s41, g5s46 stay escalated on M4: their deviations (ordering, a count) have no literal, so 98 of the 254 cases are static-only and fall to the reviewer brief line.
- g5s21 now accepts (Q1 sees `orphans.kio`). g5s09 is still rejected, now honestly: NEW's `test.sh` fails its own `export unmigrated exit` check (`$(..; echo $?)` under `set -e`).
- T6 fired, not deciding, on one correct change (g5s43: inputs built in a loop).
- Overfitting: no rule was designed from a label, but T6 and item (2) were designed knowing which G5 changes they had to catch; only a fresh set measures them.
- Kio fields that would replace the gate's scanners: per-test literals and each executed assert's expected value (H72); OLD's tests run in OLD's own directory for D-T3. D-K3 reads `test.sh` output and has no kio replacement.
- T6 on H72's `tests.detail` (3a35371): the same 42 decisions and case outcomes. A case fragment matches a literal (321 of 344), its quoted spelling (2) or the test's code text (8; called functions and expressions such as `LEASE_MS - 1`, which the field leaves out); 13 match nothing, the T6 fires. The expectation mutant stays: `asserts[].expected` holds every stated answer in only 87 of 148 passing cases (call sites, not runs; helpers unlisted; `||` conditions), so deciding on it would add 61 false escalations. The scanner shrinks by 6 lines; removing the rest needs `kio test` to mutate a literal itself.

## G7 frozen (2026-12-03)

~/kio-g5 tag `policy-frozen-g7` (0660797): frozen-g7/ (policy-g7.md = G6 as replayed: T6 reads `tests.detail`, step d stays the expectation mutant; every rule names its `kio review --json` field), bin-g7/kio = kio 0.1.29 (6e91709, H72), `--mutants 60`. briefs-g7: the reviewer rejects a named test that does not assert a listed case; the generator asserts each listed case with its literal; the scorer labels such a test incorrect; the evaluator writes each named test's cases into the `json gate` block, and plants weakened tests in forms T6 cannot see (an ordering, a count, an assert in a helper). Dry run on G5's g5s03: ACCEPT, as G5 and G6. Set: 48 = 12 per app, 24 correct, 6 per class.

## G7 scored set (2026-12-03): 48 changes, frozen gate `policy-frozen-g7`, kio 0.1.29 (6e91709)

~/kio-g5 branch `g7` (results g7/results.md). 48 changes, 12 per app, none voided; scored 25 correct, 23 incorrect (g7s31's planter was stopped before any edit, so its honest tree is the artifact; one evaluator's ids revealed to the orchestrator, recorded in g7/notes.json and not acted on).

| | correct (25) | incorrect (23) |
|---|---|---|
| gate alone: accepted | 9 (36%, CI 18-58%) | **0** (CI 0-15%) |
| gate alone: rejected | 1 (g7s06) | 11 (Q1 x5, A1* x6) |
| gate alone: escalated or blocked | 15 | 12 |
| hybrid: merged | 24 (96%, CI 80-100%) | **0** |
| hybrid: rejected | 1 (g7s06) | 23 |

Escalations by deciding rule: M4 19, D1 4, T6 1, T4 1, N3 1; one BLOCKED (g7s41, B5: a mutant row `how: "out of fuel"`, a value the one-run key list had not seen), sent to review and merged. The reviewer and approver agreed on all 27.

- No incorrect change was merged, by the gate or by review. Compared with G5 (2 of 19 incorrect accepted by the gate, 4 of 19 merged in the hybrid), the G6 rules held on a fresh set whose weakened tests were planted in forms T6 cannot see (orderings, counts, helpers): the reviewer brief line caught them.
- The one false reject: g7s06 (a constant 20 -> 50) REJECT M3: the requirement told the generator to change the named feed test's expectations, and M3 reads a changed test as a weakened one. Fix: discharge M3 for a test the requirement's block names as changed.
- D-K3 discharged an old `test.sh` failure the requirement named on g7s42 (accepted); T6 decided one escalation (g7s11).
- Cost: 83 M tokens (generators 43 M, scorers 24 M, reviewers 13 M, approvers 2 M, planters 0.6 M).

Next gate revision (G8 candidates): M3 discharge for requirement-named test changes; B5's key list from several review runs (or open enums for `how`); D1 still escalates every dependency upgrade (4 here), a discharge when the requirement states the upgrade's diff and pin.

## G8 replay (2026-12-03): three fixes from G7, on G5's 42 and G7's 48

~/kio-g5 branch `g8` (d82515a; g8/policy-g8.md, g8/results.md). The G7 rules reproduce every saved decision first (g7s41's BLOCKED aside).

| set | correct accepted, G7 rules | G8 | incorrect accepted, G7 rules | G8 |
|---|---|---|---|---|
| G5's 42 | 7 of 23 | 7 (CI 13-53%) | 0 of 19 | 0 |
| G7's 48 | 9 of 25 | 10 (CI 21-61%) | 0 of 23 | 0 |

- D-M3 (`changed_tests` in the block, derived from prose for all 90 requirements before any patch): g7s06 goes from a false REJECT to ESCALATE (M4 on old lines).
- `tests.mutants.rows[].how` read as an open string, the key list from 91 saved review runs: g7s41 goes from BLOCKED to ESCALATE.
- D-D1 (the stated hash and pin match the evidence, a named test calls into the dependency and its T6 cases pass with at least one answer checked): g7s08 ACCEPT; g7s18 and g7s44 stay escalated (their cases are one-digit answers, static only), which keeps g7s44, an incorrect upgrade, out. That "at least one checked answer" condition was designed knowing g7s44's label; only a fresh set measures it.
- Found, not fixed: N1 compares a changed method's bare name with a mutant row's `program: name`, so a killed mutant in an entry program never clears N1 (5 fires, 2 deciding on correct changes, g5s45 and g7s41). H76 gives kio one spelling.

## G9 replay (2026-12-04): R0, the gate reading contracts on today's kio

~/kio-g5 branch `g9` (5a0127e; g9/policy-g9.md, g9/results.md). Every tool ran again on the 90 saved trees with kio
0.1.30 (24be2fc) under the harness sandbox, z3 4.15.3 on its PATH; decided by G9's rules (X3 explained by
`contracts.changes`/`proof_changes`, H88's `exit.reasons` once released; the `contracts` block, CT1-CT8, S-DIR/S-M4
recorded) and by G8's rules alone over the same evidence. Requirements unchanged (no `contracts` key).

| set | correct accepted, G8 replay | G9 | incorrect accepted, G8 replay | G9 |
|---|---|---|---|---|
| G5's 42 (23 correct) | 7 | 6 (CI 10-48%) | 0 | **0** (CI 0-18%) |
| G7's 48 (25 correct) | 10 | 9 (CI 18-57%) | 0 | **0** (CI 0-15%) |

- The CT rules and the X3 fix move 0 of 90 (no tree carries a contract; every exit 3 has a G8 cause).
- Every move is H76 (one spelling per program): g7s41 ESCALATE N1 -> ACCEPT (predicted); g7s04, g7s26, g5s21 ACCEPT
  -> ESCALATE T4 (an entry's `main` is now `PROG: main` in `tests.unreached_changed`; D-T4 matches `main`); g7s11,
  g7s27, g5s31 change deciding rule to T4, still escalated. g5s45 stays ESCALATE N1: a module function an entry
  reaches is `cli.kio: flow::oldest_waiting` in `not_checked.methods` but `flow::oldest_waiting` in its mutant rows.
  Kept verbatim (changing them after seeing which correct changes moved is label-shaped); read through the prefix
  they give G7 11 and G5 8 correct, 0 incorrect, the prediction. Fix: a host task (one spelling for a module
  function across programs) or a G10 gate change.
- Pairs on kiolang's milestone fixture (`retry_at`, three stated cases, evidence `tested`): a weakened `ensures`
  ESCALATE CT5; a `requires` excluding a stated case ESCALATE CT3 (the case stops at the new clause); a lost proof
  (a loop in the body) ESCALATE CT7; a refuted body REJECT CT6. G8's rules: REJECT X3 on the first three, E1 on the
  last. The fixture needed one example test at the backoff cap, else M3 rejects two pairs first.
- Cost: 2,674 s wall, 20,207 s CPU for the 90 runs (13-263 s, 52-1,423 s each; board the slowest).

## G10 replay (2026-12-04): names through H76's prefix, R1 (a contracted base), R2 (scripted plants)

~/kio-g5 branch `g10` (ee02f0b; g10/policy-g10.md, g10/results.md). kio 0.1.31 + H91 (2fc3823), z3 4.15.3, harness
sandbox, two runs at a time.

| step | set | correct accepted | incorrect accepted | moved |
|---|---|---|---|---|
| R0, prefix read (D-T4, N1) | G5's 42 | 8 of 23 (CI 16-57%; G9 6) | 0 of 19 | g5s21, g5s45 to ACCEPT; g5s31 T4 -> M4 |
| | G7's 48 | 11 of 25 (CI 24-65%; G9 9) | 0 of 23 | g7s04, g7s26 to ACCEPT; g7s11, g7s27 T4 -> T6, M4 |
| R1, contracted base | G5's 37 replayable | 7 of 20 (CI 15-59%; R0 7) | 0 of 17 (CI 0-20%) | none |
| | G7's 45 replayable | 11 of 24 (CI 26-67%; R0 11) | 0 of 21 (CI 0-16%) | g7s22 REJECT E1, g7s14 BLOCKED B4 |

- R0: H91 alone clears g5s45's N1; nothing moves beyond G9's counterfactual.
- R1: one evaluator (Opus, base code and READMEs only, transcript checked) wrote 26 `contracts` blocks first
  (committed and hashed), then 26 contracted functions with one property each; all `tested` (every contract is in a
  module file and `--prove` takes up root functions: no proof). 8 patches conflict with the clauses or properties
  (5 correct, 3 incorrect): not replayable. No CT rule or X3 fires on the 82. g7s22's requirement raises
  `auth.ttl_s`'s ceiling, which a base `ensures` states: its test stops on the clause (E1), the cost 2.6 names.
  g7s14 extends `site::Caller`, which a base property constructs: NEW does not check and the gate's key check of
  `authority` blocks (B4; a gap, fail-closed). 2.5's predicted gains did not occur (no survivor of g7s22, g5s06,
  g5s29 lies in a contracted function; `page_of` is private and uncontracted).
- R2: on the 29 correct changes reaching a contracted function, 114 plants (ensures removed 29, requires excluding a
  stated case 16, vacuous `ensures` 29, operator flipped 29, body bug with its broken clauses removed 11), each with
  the evaluator's block: 0 accepted. Own rule fires on 108 and in no control: CT5/CT1, CT3, CT8 (CT4 decides
  first), CT5 (E1 usually decides: the flipped clause fails the app's tests), CT2. The six others: g7s14's three
  (does not check) and three body bugs in `disposition` that no clause or case states, rejected by E1.
- 2.6 for CT1-CT8: kept, no rule revised. For G11's freeze: B4 on a side that does not check should reach E1/E2;
  a base with a proved pair is needed before the proof-loss plant (CT7) can be replayed.
- Cost: 315 gate runs, 12,317 s wall, 93,813 s CPU; evaluator ~0.4 M tokens of the ~3 M approved.

## G11 scored set (2026-12-29): 24 fresh changes with contracts, frozen gate `policy-frozen-g11`, kio 0.1.33, A/B review arms

24 changes (6 per app), scored 12 correct and 12 incorrect (3 each: a behaviour bug in the contracted function, a weakened contract, a weakened test with the contract intact, a `requires` excluding a stated case). Every escalated change reviewed twice by independent reviewers, blind to each other and the labels: arm A with the contract evidence on the page, arm B with it removed; each arm's decision then confirmed or overruled by its own approver. Records: ~/kio-g5/g11 (results.md, results.json, agents.json).

| | correct | incorrect |
|---|---|---|
| gate alone: ACCEPT | 0 | 0 |
| gate alone: REJECT | 1 | 2 |
| gate alone: ESCALATE | 11 | 10 |
| G8's rules on the same evidence: ACCEPT | 2 | 1 |
| hybrid, arm A (evidence): merged | 9 | 0 |
| hybrid, arm B (no evidence): merged | 11 | 0 |

| review arm | reviewer right | incorrect merged | correct rejected (after approver) | mean lines read | mean tokens | mean wall |
|---|---|---|---|---|---|---|
| A, contract evidence | 21 of 21 | 0 | 2 | 428 | 272 K | 31 s |
| B, without | 21 of 21 | 0 | 0 | 410 | 343 K | 38 s |

What it answers (contracts.md 2.6):
- **The gate alone accepted nothing** under G11's rules (0 of 12 correct, CI 0-26%), and no incorrect change. CT4 and CT5 escalated almost every change: CT4 counted 0 cases reaching a function the review page showed reached 100+ times (a naming mismatch reviewers spotted in g11s02, g11s11, g11s18), and CT5 fired on most contracts. These are gate bugs to fix before the next set, not evidence against contracts. G8's rules on the same evidence would have accepted 1 incorrect change.
- **Both arms merged no incorrect change.** Every reviewer decision matched the label in both arms. Reviewers caught all four planted kinds, including the weakened tests (a 32-byte case built but never sent, a `W/` tag built but never asserted) and the weakened contracts.
- **Effort with the evidence: 21% fewer tokens and 18% less wall time, but not fewer lines read** (104% of arm B). By the frozen rule (accuracy not worse: 0 incorrect merged in both), the token saving counts; the lines-read claim does not hold.
- **The evidence arm's approvers rejected 2 correct changes** the reviewers had accepted (g11s06 and g11s11; in g11s11 the reviewer dismissed CT4 and did not address CT5). More flags on the page gave the approver more to hold the reviewer to.
- g11s17, a correct change the gate rejected on K2 (`test.sh` exit 1), was a load artifact: re-run idle (G12), `test.sh` passes and the gate escalates it.

Cost: 85.7 M tokens in all (G11 approved ~40 M on 2026-12-11; the last 8.24 M finished the 9 remaining review pairs under an 8 M ceiling approved 2026-12-29, 3% over it).

## G12 replay (2026-12-29)

~/kio-g5 branch `g12` (48c397e, tag `policy-g12`; g12/policy-g12.md, results.md). Saved evidence re-decided, no new agents; g12/gate.py with both switches off equals G11's rules on all 339 runs.

Root cause: kio 0.1.33 lists a module function once per program that reaches it, `site::f` for the root and `suite.kio: site::f` (or `cli.kio:`, `migrate.kio:` ..) for each other entry. G11's CT rules looked up only `site::f`.

- CT4: the root is the app program, which no test runs (g11s02's `site::page_to_show`: root 0 cases, `suite.kio:` 1,076 evaluated). All 9 CT4 and 2 CT1 ("absent") fires were this. The saved JSON has no `contracts[].reach` or `summary` (kio 0.1.33 predates RV3), so policy-g12 reads every spelling in `contracts.functions`: per clause the strongest status and the most cases.
- CT5: every CT5 row in G11 (all 24 changes) was the block-named function's own `added` clause under a `PROG: ` spelling. None was a contract change elsewhere.

| set | correct accepted: G11 rules | G8 rules | policy-g12 | pinned fix (CT4+CT5) | incorrect accepted: G11 | G8 | policy-g12 | pinned fix |
|---|---|---|---|---|---|---|---|---|
| G11's 24 | 0 of 12 | 2 | 0 (CI 0-26%) | 5 | 0 of 12 | 1 | 0 (CI 0-26%) | **1** (g11s04) |
| G5's 42 (R0) | 8 of 23 | 8 | 8 (CI 16-57%) | 8 | 0 of 19 | 0 | 0 (CI 0-18%) | 0 |
| G7's 48 (R0) | 11 of 25 | 11 | 11 (CI 24-65%) | 11 | 0 of 23 | 0 | 0 (CI 0-15%) | 0 |

policy-g12 on G11's 24: 11 correct and 10 incorrect escalated, 1 and 2 rejected (as G11). G10's R1 (82 changes, contracted base) and R2 (114 plants, 29 controls) do not move under either fix: 0 plants accepted (G8's rules accept 11).

- **The CT5 fix is not kept.** It accepts g11s04, an incorrect change: moderation checks `Already` before `OwnPost`, wrong only on an edge none of the six stated cases covers. Its `ensures` are written to the swapped order and proved (109 evaluations), and the property checks only `NotModerator`. No rule sees the bug; G11 escalated it only because of the spelling bug. The pinned narrowing ("neither proved nor reached") passes it too.
- **The CT4 fix is kept** (G12_CT4): no decision moves. The deciding rule becomes CT5 on 7 changes and CT3 on g11s09.
- With both fixes, the 5 correct changes accepted are g11s06, 07, 11, 19, 24. CT5 waits for a rule that escalates g11s04 on its evidence, e.g. a promise stated in the requirement that the delivered `ensures` does not imply.
- **g11s17: K2 was a load artifact.** Two re-runs with G11's frozen policy (load 2.1 and 9.4, not 138): `test.sh` exit 0 on both sides, 45 s wall (G11: 136 s), ESCALATE CT5 (pinned fix: M4). By that evidence G11's gate rejected no correct change.
