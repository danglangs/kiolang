#!/bin/sh
# Reruns every <pre class="out"> block on the landing page (site/index.md) and
# fails if the pasted lines no longer match: each run of lines between "…" cuts
# must appear in order, unchanged, and the exit code must be the block's data-exit. A block with
# data-cmd runs that command and shows no command line.
# KIO=path/to/kio KIO_Z3=$(tools/install-z3.sh) site/examples/run.sh
set -u
cd "$(dirname "$0")"
PATH="$(dirname "${KIO_Z3:-z3}"):$PATH" KIO="${KIO:-kio}" exec python3 - ../index.md <<'PY'
import html, os, re, shlex, subprocess, sys

page = open(sys.argv[1], encoding="utf-8").read()
blocks = re.findall(r'<pre class="out" data-dir="([^"]*)" data-exit="(\d+)"(?: data-cmd="([^"]*)")?>(.*?)</pre>', page, re.S)
bad = 0
for d, code, cmd, body in blocks:
    lines = html.unescape(re.sub(r"<[^>]+>", "", body)).split("\n")
    cmd = html.unescape(cmd) or lines.pop(0)[2:]
    while cmd.endswith("\\"):
        cmd = cmd[:-1] + lines.pop(0).strip()
    argv = shlex.split(cmd)
    if argv[0] == "kio":
        argv[0] = os.environ["KIO"]
    p = subprocess.run(argv, cwd=d, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    got = p.stdout.rstrip("\n").split("\n")
    # pasted lines split at the cuts; a cut at either end leaves an empty chunk
    chunks = [[]]
    for l in lines:
        if l == "…":
            chunks.append([])
        else:
            chunks[-1].append(l)
    ok, at = True, 0
    for i, c in enumerate(chunks):
        if not c:
            continue
        found = next((j for j in range(at, len(got) - len(c) + 1) if got[j:j + len(c)] == c), None)
        if found is None or (i == 0 and found != 0) or (i == len(chunks) - 1 and found + len(c) != len(got)):
            ok = False
            break
        at = found + len(c)
    if p.returncode != int(code):
        ok = False
    print(("ok    " if ok else "FAIL  ") + f"{d}: {cmd} (exit {p.returncode})")
    if not ok:
        bad += 1
        print("  page has:\n    " + "\n    ".join(lines) + "\n  run gives:\n    " + "\n    ".join(got))
print(f"{len(blocks)} blocks, {bad} failed")
sys.exit(1 if bad else 0)
PY
