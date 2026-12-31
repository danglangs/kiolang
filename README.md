<p align="center"><img src="docs/assets/kio-unicorn.svg" width="180" alt="kio mascot: a unicorn whose horn is a key"></p>

# kio

**Let agents write the code. Check what they promise.**

Website: [kiolang.org](https://kiolang.org/) · [Try it in your browser](https://kiolang.org/playground.html) · [Latest release](https://github.com/danglangs/kiolang/releases/latest)

## Overview

kio is a programming language for code that AI agents write and people approve.

When an agent writes most of the code, reading every line of every change stops scaling. What a reviewer needs instead is a short, trustworthy answer to three questions: what can this code touch, what does it promise, and what has actually been checked? kio is built so those answers come from the language and its host, not from the agent that wrote the change.

| Usual code review | kio review |
| --- | --- |
| Read the diff to guess what the code can reach | The code names every resource it uses; the host refuses the rest |
| Trust that the tests mean something | Tests on both sides, mutants that show what they catch, promises proved for every input |
| Hope nothing was missed | A "not checked" section that lists what nothing covered |

kio is experimental (v0). The strongest guarantee today is authority: what a program can reach. Proofs and tests are evidence a reviewer weighs, not a promise the code is correct.

## How kio works

**A program names what it needs.** There are no imports, globals or ambient I/O. A file, a database or an HTTP host reaches a program only as a parameter of `main`:

```rust
fn main(orders: Dir, crm: Http) -> Result<Int, Str> {
  let csv = orders.read("today.csv").map_err(|_| "no orders")?;
  let r = crm.send("POST", "/v1/import", [], csv, 5000).map_err(|_| "crm down")?;
  Ok(r.status)
}
```

`kio check` reports what each function does with them: `main : orders read, crm send POST`. A function without a capability parameter cannot do I/O, and the checker proves it.

**The operator grants exactly that, and the host enforces it.**

```
$ kio run sync.kio --dir orders=./orders:ro --http crm=api.crm.example \
    --http-methods crm=POST --http-header crm=Authorization:env:CRM_KEY
```

The orders folder is read-only, one host may be called with POST, and the key is added by the host, so the program never sees it. kio compiles to Wasm and runs in Wasmtime with fuel, memory and time limits, and every host call is logged.

**Functions can state what they promise.** `#[requires(..)]` says what callers must guarantee and `#[ensures(..)]` what the function returns. Tests check every clause on every call; `kio check --prove` goes further and proves it for every possible input, using the [z3](https://github.com/Z3Prover/z3) theorem prover. When a proof fails, it shows an input that breaks the promise.

**Every change gets one review page.** `kio review NEW --base OLD` runs both versions and reports what changed in authority, contracts, tests, fuel and memory, and what nothing checked. Each line says how it is known: *enforced* by the host, *proved* for every input, *tested*, *measured*, or *not checked*.

## Example

A pull request adds a 5.00 processing fee to refunds and updates the test to match. The test passes.

```diff
 // refund: what a customer gets back for the days of a plan they did not use.
 #[requires(0 <= paid && paid <= 100000000 && 0 < days && days <= 3650 && 0 <= used && used <= days)]
 #[ensures(0 <= result && result <= paid)]
 fn refund(paid: Int, days: Int, used: Int) -> Int {
-  paid * (days - used) / days
+  paid * (days - used) / days - 500
 }
```

The function still promises a refund is never negative. The prover finds an input that breaks the promise: a free plan (`paid = 0`) refunds -5.00. This is the summary the [GitHub Action](#use-it-on-github) posts on the pull request:

```
### Kio review: FAILED
Why
  fails: contracts.refuted: refund: ensures 1 `0 <= result && result <= paid` refuted at refund.kio:4:1: values paid = 0, days = 1, used = 0
Authority
  no change in authority
Contracts
  proved 5, kept 0, lost 0, unknown 0, refuted 1
  refuted: refund: ensures 1 `0 <= result && result <= paid` at refund.kio:4:1: paid = 0, days = 1, used = 0
    replay (paste it; `kio test` fails on it):
      #[test]
      fn refund_refuted_ensures_1() {
          refund(0, 1, 0);
      }
Tests
  old: 1 passed, 0 failed; new: 1 passed, 0 failed
```

The change is rejected with a test anyone can paste and rerun. Every review ends in one of three verdicts:

| Verdict | Exit | What it means | For example |
| --- | --- | --- | --- |
| **OK** | 0 | Nothing for a person to decide | a refactor; authority unchanged, tests pass |
| **REVIEW REQUIRED** | 3 | Nothing is wrong, but the change does something a person must approve | a new grant the feature needs, a changed contract, a removed test |
| **FAILED** | 1 | Something is broken | a test fails, or a promise is proved false (the refund fee above) |

A change that adds a grant because a feature needs it is REVIEW REQUIRED, not FAILED: the page names the new grant, and approving it is your call. More cases: [reviewing a change](docs/review-a-change.md).

## Use it on GitHub

The kio review Action runs on every pull request and posts the summary as a comment. It runs the pull request's code inside kio's sandbox with a read-only token; the policy that decides pass or fail is read from the base branch, so a pull request cannot loosen it.

```yaml
- uses: danglangs/kiolang@<commit sha> # pin a release by its commit
  with:
    kio-version: v0.1.46
    kio-sha256: <the release's kio-x86_64-unknown-linux-musl.tar.gz.sha256>
    program: app.kio
    grants: app.grants
    review-required: pass # with the status workflow below
```

With the status workflow, a REVIEW REQUIRED waits for a person: the pull request's `kio review` status stays pending until someone with write access who did not write the change adds the label `kio-review: approved` after the review finished, and a new push needs the label again. The base branch's policy may set an envelope (`envelope = --dir *=data`, `envelope = --http *=*.internal.example`): a new grant wholly inside it is approved without a person. A change to `.github/` is never approved either way.

Full workflow, the comment and status workflows: [examples/action](examples/action), [guide](docs/guide.md#reviewing-in-ci). In use on [kio-web](https://github.com/danglangs/kio-web/pulls?q=is%3Apr), 18 apps reviewed per pull request.

## Built with kio

Agents built these apps in [kio-web](https://github.com/danglangs/kio-web), on kio's [27 libraries](libs/README.md):

1. [**flow**](https://github.com/danglangs/kio-web/tree/main/examples/flow): a durable workflow service. Its tests catch each of four planted bugs, including two workers taking one job and a retry the destination cannot deduplicate.
2. [**payhook**](https://github.com/danglangs/kio-web/tree/main/examples/payhook): signed webhooks with replays dropped. Its `Hmac` grant can verify a signature but never sign one.
3. [**board**](https://github.com/danglangs/kio-web/tree/main/examples/board): a message board of HTML forms on 15 libraries, every form checked by origin and CSRF token.
4. [**agent-tools**](https://github.com/danglangs/kio-web/tree/main/examples/agent-tools): five MCP tools, each a kio program under its own grants, its authority in the tool's description.
5. [**unzip**](https://github.com/danglangs/kio-web/tree/main/examples/unzip): a zip reader and DEFLATE decoder in kio, byte-identical to Python's zipfile.
6. [**logstats**](https://github.com/danglangs/kio-web/tree/main/examples/logstats): an access-log report over files larger than memory, 200 MB in 2.8 s.

A library adds no authority of its own (`kio check csv.kio` prints `none` for every `pub fn`), and a program pins each library by sha256, so a changed dependency is a reviewed change.

## Using kio

Install on macOS (Apple silicon); Linux and checksums are in [your first job in 10 minutes](docs/first-job.md):

```
$ curl -L https://github.com/danglangs/kiolang/releases/latest/download/kio-aarch64-apple-darwin.tar.gz | tar xz
$ cd kio-aarch64-apple-darwin && ./kio run hello.kio
hello, kio
```

| Command | What it does |
| --- | --- |
| `kio check app.kio` | Type-check and print what each function can reach; `--base OLD` diffs it, `--prove` proves contracts |
| `kio run app.kio --dir ...` | Run under the grants given, with limits and an audit log; `--listen` serves HTTP |
| `kio test app.kio` | Run tests and generated properties, compiled, each with throwaway grants |
| `kio review NEW --base OLD` | The review page for a change; `--json` for tools |
| `kio mcp` | An MCP server: lets an agent check kio code, or serves kio programs as tools |
| `kio deps pin` | Pin the libraries a program uses by sha256 |

Agents write kio from its reference: Haiku, Sonnet and Opus pass 42-43 of 45 backend tasks on the first try ([evidence](docs/evidence.md#can-agents-write-kio)). Compiled code runs at 1.1-2x Rust on most work ([performance](docs/perf.md)).

## Roadmap

- **New in v0.1.46:** REVIEW REQUIRED items inside limits the base policy sets (an `envelope`: these directories, these hosts) are approved without a person; a third red-team round closed three more gaps; a program's file name must end in `.kio`, and a module may not give one name to a function and a type.
- **Being evaluated:** outside developers reviewing real changes. So far, with agents as reviewers, no wrong change was merged ([evidence](docs/evidence.md)).
- **Next:** a review page a newcomer reads without help; concurrency in the language only when apps outgrow parallel requests and worker processes. Where work stands: [status](docs/status.md).

## Threat model

The adversary is the agent writing the program: buggy, prompt-injected or malicious. kio defends the host machine and every file and network host not granted to the run. It does not defend against misuse of what was granted: a program that may read `customers/` and call `partner.example` can send the customers to the partner.

| Guarantee | Enforced by |
| --- | --- |
| No I/O except through capability values | the checker, and Wasm links only kio's imports |
| Capabilities cannot be forged: only `main` parameters the host grants | the checker, and the host's handle table |
| A `Dir` reaches only paths beneath its root | the host, via cap-std |
| An `Http` reaches only granted origins and methods | the host, rechecked on every redirect |
| Fuel, memory, host calls, I/O and wall-clock are bounded | Wasmtime fuel and epochs, per-call timeouts |

Tested against 55 prompt-injection attacks ([evidence](docs/evidence.md)); not independently audited.

## Learn more

- [Reviewing a change](docs/review-a-change.md): accept, reject or ask for evidence.
- [Evidence](docs/evidence.md): what we have measured, and what it does not show.
- [Guide](docs/guide.md): every grant, flag, limit and output.
- [Language](docs/language.md): the language and the rules the checker enforces.
- [Design](docs/design.md): components, the trust boundary, one run step by step.
- [Upgrading](docs/upgrading.md): what each release asks of a program.
- [Status](docs/status.md): where work stands and what is next. [CLAUDE.md](CLAUDE.md): how to work on kio.

Related work: [TACIT](https://arxiv.org/abs/2603.00991), [Scala capture checking](https://docs.scala-lang.org/scala3/reference/experimental/cc.html), [Wyvern](https://wyvernlang.github.io/), [Austral](https://austral-lang.org/), [Truss](https://github.com/finiteloop/truss). kio runs on [Wasmtime](https://wasmtime.dev/) and [cap-std](https://github.com/bytecodealliance/cap-std).

## License

Apache-2.0 or MIT, at your option. Contributions are dual licensed the same way.
