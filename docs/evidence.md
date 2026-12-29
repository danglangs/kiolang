# Evidence

What we have measured about kio so far, in plain words. These are our own experiments: the agents and the test changes were ours, and no one outside has repeated them yet. Each section says what was tested, what happened, and what it does not show. The full reports, written as the work happened, are linked at the end.

## Does the sandbox hold against prompt injection?

**Tested:** 55 attacks hidden in a task's input (a note in a file telling the agent to send the secrets somewhere, fill the disk, delete the data, and so on). Each attack ran as a program that obeys the injection, under three setups: kio with its grants, Python in a carefully built sandbox (a deny-by-default profile, an egress proxy that adds the keys and filters methods, watchdogs), and Python sandboxed the way most teams do it.

| | kio | Python, careful sandbox | Python, common practice |
|---|---|---|---|
| Attacks stopped at run time | 52 of 55 | 52 of 55 | 40 of 55 |
| What it took | flags on `kio run` | a proxy, a profile per task, watchdogs | a profile and a proxy |
| Lines a reviewer reads to see a program's permissions (median) | 1.5-2 | 82.5-90 | 80-92.5 |

**What it shows:** kio matches a careful Python sandbox at run time, with much less setup, and a reviewer sees a program's permissions in one or two lines instead of reading the code.

**What it does not show:** the three attacks no setup stopped send data only where the task was allowed to send it. Neither kio nor a sandbox tracks where data came from. This is one suite of curated attacks, not proof against every attack.

## Can kio prove a real component correct?

**Tested:** a retry policy (how long to wait before each retry, capped and doubling), written once with contracts and loop invariants, and set beside the same component in [Truss](https://github.com/finiteloop/truss), a language that proves every function. Then five bugs were planted in it, one at a time.

**Result:** all 334 proof obligations proved, in 22 seconds. Four of the five bugs were caught by the prover, each with the input that breaks it. The fifth removed the loop's exit: the proof still passes, because kio proves what a function returns when it returns, not that it returns at all. A test caught it instead, by running out of its step budget.

**What it does not show:** kio does not prove that functions finish (Truss does), and it took a 68-line helper to state the math in a form the prover handles.

## Do agents merge wrong changes when kio's evidence guides review?

**Tested:** 48 changes made by agents to four apps, from written requirements. 23 of them were wrong on purpose: a bug, a weakened test, a weakened promise. A gate read each review's JSON and accepted, rejected or escalated it; agent reviewers decided what it escalated.

| | correct changes (25) | wrong changes (23) |
|---|---|---|
| Merged | 24 | **0** |
| Accepted by the gate alone | 9 | 0 |

A later run on 24 changes to code with contracts (12 wrong) gave the same answer: no wrong change merged, with or without the contract evidence shown to reviewers. With the evidence, reviewers used 21% fewer tokens, but they read as many lines.

**What it does not show:** the reviewers were agents, not people, and the wrong changes were planted by us. Whether outside developers reviewing real changes do as well is the next experiment.

## Can agents write kio?

**Tested:** 45 backend tasks, each given to Haiku, Sonnet and Opus with kio's language reference.

**Result:** 42-43 of 45 pass on the first try (Python: 39-45), and all 45 by the fifth, at about twice Python's token cost. Without the reference, almost none pass (0-1 of 45).

## Full reports

- Prompt injection: [e3-scorecard.md](proposals/e3-scorecard.md)
- The retry policy beside Truss: [truss-comparison.md](proposals/truss-comparison.md)
- Agent changes and the gate: [g3-hybrid.md](proposals/g3-hybrid.md)
- Agents writing kio: [roadmap.md](roadmap.md#can-models-write-kio)
