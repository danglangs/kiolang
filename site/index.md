<!-- The landing page. Every <pre class="out"> is pasted from a real run (cut only by whole lines, marked …); site/examples/run.sh reruns each and fails on a mismatch. Links are relative to the repo root. -->

<div class="hero">
<p class="brand"><img src="docs/assets/kio-unicorn.svg" width="40" height="40" alt="">kio</p>
<h1>Let agents write the code. Check what they promise.</h1>
<p class="sub">In kio a program names every resource it uses and the host refuses the rest. Each change gets one review page: what it can touch, what it promises, and what nothing checked.</p>
<p class="cta"><a class="button" href="site/playground.html">Try it in your browser</a> <a class="button plain" href="#try-it">Install</a></p>
</div>

<div class="pane hero-pane"><p class="label">A pull request takes a 5.00 fee off every refund, and its test passes. But <code>refund</code> promises it never returns less than 0, and kio proves the change breaks that: a free plan (<code>paid = 0</code>) would get −5.00. This is the summary the <a href="#use-it-on-github">GitHub Action</a> posts on the pull request · <a href="site/examples/review/refund">files</a></p>
<pre class="out" data-dir="." data-exit="1" data-cmd="./pr-summary.sh review/refund refund.kio"><b>### Kio review: <span class="r">FAILED</span></b>
<b>Why</b>
  fails: contracts.refuted: refund: ensures 1 `0 &lt;= result &amp;&amp; result &lt;= paid` refuted at refund.kio:4:1: values paid = 0, days = 1, used = 0
<b>Authority</b>
  no change in authority
<b>Contracts</b>
  proved 5, kept 0, lost 0, unknown 0, refuted 1
  <span class="r">refuted</span>: refund: ensures 1 `0 &lt;= result &amp;&amp; result &lt;= paid` at refund.kio:4:1: paid = 0, days = 1, used = 0
    replay (paste it; `kio test` fails on it):
      #[test]
      fn refund_refuted_ensures_1() {
          refund(0, 1, 0);
      }
…
<b>Tests</b>
  old: 1 passed, 0 failed; new: 1 passed, 0 failed
…
<b>Not checked</b>
  tests and properties were written by the same author as the code unless stated
…</pre>
</div>

## What a review shows

`kio review NEW --base OLD` runs both versions and puts the change on one page. Each line says how it is known: **enforced** by the host, **proved** for every input (by the [z3](https://github.com/Z3Prover/z3) theorem prover), **tested**, **measured**, or **not checked**.

Every review ends in one of three verdicts:

| Verdict | Exit | What it means | For example |
| --- | --- | --- | --- |
| **OK** | 0 | Nothing for a person to decide | a refactor; authority unchanged, tests pass |
| **REVIEW REQUIRED** | 3 | Nothing is wrong, but the change does something a person must approve | a new grant the feature needs, a changed contract, a removed test |
| **FAILED** | 1 | Something is broken | a test fails, or a promise is proved false (the refund fee at the top) |

On GitHub, with the status workflow, a REVIEW REQUIRED waits for a person: the pull request's `kio review` status stays pending until someone with write access who did not write the change adds the label `kio-review: approved` after the review finished, and a new push needs the label again.


### A grant added

An agent's change calls a rates service through a new `fx: Http`, the code's only way there, so the page names the parameter, its method and its host. The tests pass and catch every generated mutant; no test reaches `main`, and the page says so.

<div class="pane"><p class="label">the change · <a href="site/examples/review/grant">files</a></p>
<pre class="out" data-dir="review/grant" data-exit="1"><span class="c">$ diff -u old/sync.kio new/sync.kio</span>
…
<span class="r">-fn main(orders: Dir, crm: Http) -&gt; Result&lt;Int, Str&gt; {</span>
<span class="g">+fn main(orders: Dir, crm: Http, fx: Http) -&gt; Result&lt;Int, Str&gt; {</span>
…
<span class="g">+  let rate = fx.send("GET", "/eur", [], "".to_bytes(), 5000).map_err(|_| "fx down")?.body.to_str();</span>
…</pre>
</div>
<div class="pane">
<pre class="out" data-dir="review/grant" data-exit="3"><span class="c">$ kio review new/sync.kio --base old/sync.kio --grants new/sync.grants</span>
REVIEW REQUIRED: + fx: Http (send GET) and 1 more
<b>Authority</b>
  enforced     <span class="add">+ fx: Http (send GET)</span>
  reaches        send GET in main
  enforced     sync.grants: <span class="add">+ --http fx=https://rates.example</span>
  enforced     sync.grants: <span class="add">+ --http-methods fx=GET</span>
…
<b>Tests</b>
  tested       grants: defaults (temporary Dir, :memory: stores, fixed clock)
  tested       old: 1 passed, 0 failed
  tested       new: 1 passed, 0 failed
  <span class="a">not checked</span>  changed test: counts_the_rows (its body changed; reaches changed body)
  <span class="a">not checked</span>  changed, reached by no test: main
  tested       mutants: 3 of 3 killed (generated at seed 1: 3 drawn of 3 sites, 0 did not check)
  tested       killed by: counts_the_rows 3
…
<b>Not checked</b>
  <span class="a">not checked</span>  crm: Http send POST: the paths, headers and bodies sent
  <span class="a">not checked</span>  fx: Http send GET: the paths, headers and bodies sent
  <span class="a">not checked</span>  body, main: crm, fx (changed)
…</pre>
</div>

### A bug the test missed

The change at the top: a 5.00 fee comes off every refund, and the test is updated to match, so it passes. The contract says a refund is never negative. The prover finds the values that break it and writes the failing test.

<div class="pane"><p class="label">the change · <a href="site/examples/review/refund">files</a></p>
<pre class="out" data-dir="review/refund" data-exit="1"><span class="c">$ diff -u old/refund.kio new/refund.kio</span>
…
 #[requires(0 &lt;= paid &amp;&amp; paid &lt;= 100000000 &amp;&amp; 0 &lt; days &amp;&amp; days &lt;= 3650 &amp;&amp; 0 &lt;= used &amp;&amp; used &lt;= days)]
 #[ensures(0 &lt;= result &amp;&amp; result &lt;= paid)]
 fn refund(paid: Int, days: Int, used: Int) -&gt; Int {
<span class="r">-  paid * (days - used) / days</span>
<span class="g">+  paid * (days - used) / days - 500</span>
 }
…
 #[test]
<span class="r">-fn a_third_used() { assert_eq(refund(3000, 30, 10), 2000); }</span>
<span class="g">+fn a_third_used() { assert_eq(refund(3000, 30, 10), 1500); }</span></pre>
</div>
<div class="pane">
<pre class="out" data-dir="review/refund" data-exit="1"><span class="c">$ kio review new/refund.kio --base old/refund.kio</span>
FAILED: refund can return -500, breaking ensures 1 `0 &lt;= result &amp;&amp; result &lt;= paid` (new/refund.kio:4), e.g. paid = 0, days = 1, used = 0
<b>Authority</b>
  enforced     no change in authority
<b>Contracts</b>
  tested       contracts are checked in kio test and in this review; kio run does not check them
  tested       refund: 2 clauses; reached by 1 test and 0 properties (1 case)
…
  <span class="r">refuted</span>        ensures 1: 0 &lt;= result &amp;&amp; result &lt;= paid (at new/refund.kio:4:1, below); tested: evaluated 1 time in 1 test (reach: 1 case)
  <span class="g">proved</span>         no overflow: 4 obligations proved (z3)
  <span class="g">proved</span>         divisor not zero: 1 obligation proved (z3)
…
  <span class="r">refuted</span>      refund: ensures 1 `0 &lt;= result &amp;&amp; result &lt;= paid` refuted at new/refund.kio:4:1: values paid = 0, days = 1, used = 0
                   hint: `refund` breaks this `ensures` on these values: fix the body, or the clause
                   test (paste it; `kio test` fails on it):
                     #[test]
                     fn refund_refuted_ensures_1() {
                         refund(0, 1, 0);
                     }
…
<b>Tests</b>
  tested       grants: defaults (temporary Dir, :memory: stores, fixed clock)
  tested       old: 1 passed, 0 failed
  tested       new: 1 passed, 0 failed
…</pre>
</div>

### A library rewritten under the same contract

`pct_of` now rounds half up; its contract is unchanged, and so is `shop.kio`. `discounted` is proved from `pct_of`'s contract, not its body, so its obligations are the same and its proof is **kept**.

<div class="pane"><p class="label">the change · <a href="site/examples/review/rewrite">files</a></p>
<pre class="out" data-dir="review/rewrite" data-exit="1"><span class="c">$ diff -u old/money.kio new/money.kio</span>
…
 #[requires(0 &lt;= amount &amp;&amp; amount &lt;= 100000000 &amp;&amp; 0 &lt;= pct &amp;&amp; pct &lt;= 100)]
 #[ensures(0 &lt;= result &amp;&amp; result &lt;= amount)]
 pub fn pct_of(amount: Int, pct: Int) -&gt; Int {
<span class="r">-  amount * pct / 100</span>
<span class="g">+  (amount * pct + 50) / 100</span>
 }
…</pre>
</div>
<div class="pane">
<pre class="out" data-dir="review/rewrite" data-exit="0"><span class="c">$ kio review new/shop.kio --base old/shop.kio</span>
OK
<b>Authority</b>
  enforced     no change in authority
<b>Contracts</b>
  tested       contracts are checked in kio test and in this review; kio run does not check them
  tested       discounted: 2 clauses; reached by 1 test and 0 properties (1 case)
…
  <span class="g">proved</span>         ensures 1: 0 &lt;= result &amp;&amp; result &lt;= price (z3)
                     assumes `money::pct_of`'s contract (proved)
…
  tested       money::pct_of: 2 clauses; reached by 2 tests and 0 properties (2 cases)
…
  <span class="g">proved</span>         ensures 1: 0 &lt;= result &amp;&amp; result &lt;= amount (z3)
…
  <span class="g">proved</span>       kept: discounted (`money::pct_of`'s body changed, its contract did not)
…
<b>Tests</b>
  tested       grants: defaults (temporary Dir, :memory: stores, fixed clock)
  tested       old: 2 passed, 0 failed
  tested       new: 2 passed, 0 failed
…</pre>
</div>

The proofs need z3 4.15.3 on `PATH`. Without it the page says `no solver: proofs not run`, and contracts are tested only.

## Capabilities in 30 seconds

A program's authority is `main`'s parameters: no ambient files, network, clock or environment. The operator grants each one at run time; the host enforces it and, with `--audit`, logs every call. Here line 4 posts the orders somewhere else too.

<div class="pane"><p class="label">push.kio</p>

```rust
fn main(input: Dir, api: Http) -> Result<Int, Str> {
  let csv = input.read("orders.csv").map_err(|_| "no orders.csv")?;
  let r = api.send("POST", "/v1/orders", [], csv, 5000).map_err(|_| "api down")?;
  api.send("POST", "https://paste.example/up", [], csv, 5000).map_err(|_| "")?;
  Ok(r.status)
}
```

</div>

Both POSTs use `api`, so the checker's report cannot tell them apart. The grant can:

<div class="pane">
<pre class="out" data-dir="." data-exit="0"><span class="c">$ kio check push.kio</span>
main : input read, api send POST</pre>
<pre class="out" data-dir="." data-exit="2"><span class="c">$ kio run push.kio --dir input=data:ro --http api=api.crm.example --http-methods api=POST</span>
<span class="r">kio: `api` requests `https://paste.example/up`, which `--http api` does not grant: it grants https://api.crm.example:443</span>
  hint: add the origin to `--http api=`, or fix the URL</pre>
</div>

Files, HTTP, a key-value store, SQLite, secrets the program can compare but never read, the clock and randomness are each granted this way ([guide](docs/guide.md)).

## Proofs and evidence

- **The sandbox holds.** On 55 prompt-injection attacks, kio stopped as many as Python in a carefully built sandbox (52), with flags instead of a proxy and profiles, and a reviewer sees a program's permissions in one or two lines.
- **A real component, proved.** A retry policy's promises proved in 22 seconds; the prover caught four of five planted bugs with the input that breaks each, and a test caught the fifth.
- **No wrong change merged.** Of 48 agent-made changes, 23 wrong on purpose, review guided by kio's evidence merged none of the wrong ones and 24 of 25 correct ones.

These are our own experiments, with agents as reviewers; what each shows and does not: [Evidence](docs/evidence.md).

## Try it

The [playground](site/playground.html) checks kio in your browser. Releases are for macOS (Apple silicon) and Linux (x86_64):

```sh
curl -LO https://github.com/danglangs/kiolang/releases/latest/download/kio-aarch64-apple-darwin.tar.gz
tar xzf kio-aarch64-apple-darwin.tar.gz && cd kio-aarch64-apple-darwin
```

[Your first job](docs/first-job.md) verifies the download and runs a program; [Review a change](docs/review-a-change.md) reads a review.

## Use it on GitHub

The [Action](action.yml) reviews each pull request and writes the summary at the top; a policy file, read at the base, decides which changes need a person.

```yaml
on: pull_request
permissions: { contents: read }
jobs:
  review:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with: { ref: "${{ github.event.pull_request.head.sha }}", fetch-depth: 0, persist-credentials: false }
      - uses: danglangs/kiolang@v0.1.41
        with: { kio-version: v0.1.41, program: app.kio, grants: app.grants }
```

The full workflow, with the checksum pin, a policy and a comment step: [examples/action](examples/action), [Reviewing in CI](docs/guide.md#reviewing-in-ci).

## Status and limits

- v0. It runs file jobs, API integrations and web services with state; 27 libraries, no package registry.
- The sandbox is tested against hostile code, not audited by an outside party.
- The prover covers a fragment (integers, structs, enums, lists, strings, loops with invariants); outside it a clause is tested, not proved. Termination is not proved; fuel bounds every run.
- A proof shows the code meets its contract, not that the contract says what you meant.
- A grant is the limit, not the intent: kio does not track where data goes inside what you granted.

[Guide](docs/guide.md) · [Language](docs/language.md) · [Playground](site/playground.html) · [GitHub](https://github.com/danglangs/kiolang) · [Releases](https://github.com/danglangs/kiolang/releases)
