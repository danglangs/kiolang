# G3: the hybrid workflow, simulated

Harness and evidence: ~/kio-g3 (local). Rules: product-todo.md G3. Gates: kio `policy-frozen-g3` (1d8826a), Python `py-policy-frozen-g3` (v2 after the pilot's harness fix).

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
