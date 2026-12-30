#!/usr/bin/env python3
"""The release throughput gate (REL8, docs/perf.md "Per release"): requests a second and p99 of
kio-web's board, shortlinks and filedrop under the previous release's kio and the candidate.

Each measurement starts a fresh server as bench/apps/run.py does (seeded rng, fresh stores, the
app's server.grants), from kio-web at the old release's commit (the apps both kios run), on the
system clock with the rate limits opened (under the fixed clock no bucket refills), sends the setup
requests, then runs `oha` at one concurrency on one route: a warm-up, then the measured run. The two
kios alternate on every measurement, the first of the pair swapped each round, so a change in the
machine's load reaches both.

  bench/apps/load.py --old v0.1.30 --new v0.1.31          # two releases, downloaded
  bench/apps/load.py --old previous --new target/release/kio

--old/--new: a kio binary's path, a release tag (vX.Y.Z: its archive for this machine downloaded
into --downloads and checked against its .sha256 before anything in it runs), or for --old
`previous`, the highest release tag in this repo below --new's version.

Exit 0 when every row passes; 1 on a regression: a row where the old kio was steady and the new one's
median req/s is under 0.90x, its median p99 over 1.25x the old's, or over 5% of its responses are 429
or 503; 3 when the run is inconclusive: no regression, but on some row the old kio itself was not
steady (its rounds' req/s spread past 1.25x max/min, p99 past 1.5x, or over 5% 429/503), so the
machine was too noisy to measure and the run should be repeated; 2 on a usage or setup error.

  bench/apps/load.py --self-test     # the classification on recorded runs (bench/apps/load-samples.json)
"""
import argparse
import hashlib
import json
import os
import platform
import random
import re
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile

import run
from run import App, ROOT, csrf_of, form

OHA_VERSION = "1.17.0"
REPO = "https://github.com/danglangs/kiolang"
RPS_MIN, P99_MAX = 0.90, 1.25
# The old kio's own max/min across rounds on a row, past which the runner was too noisy to compare:
# REL8's quiet run 47347626468 reached 1.12 (req/s) and 1.13 (p99), the noisy runs' failing rows 1.53 and 2.56.
SPREAD_RPS, SPREAD_P99 = 1.25, 1.5
BIG = "100000"
BUSY_MAX = 0.05
EXIT_REGRESSION, EXIT_INCONCLUSIVE = 1, 3
CREATE = b'{"url": "https://example.com/docs?q=1#top"}'


def die(msg):
    print("bench/apps/load.py: " + msg, file=sys.stderr)
    sys.exit(2)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def target():
    t = {("Darwin", "arm64"): "aarch64-apple-darwin", ("Linux", "x86_64"): "x86_64-unknown-linux-musl"}
    m = t.get((platform.system(), platform.machine()))
    if not m:
        die(f"no kio release is built for {platform.system()} {platform.machine()}: pass --old and --new as paths")
    return m


def download(tag, dest):
    """The release `tag`'s kio for this machine, its archive checked against its .sha256 first."""
    name = f"kio-{target()}"
    d = os.path.join(dest, tag)
    os.makedirs(d)
    for f in (name + ".tar.gz", name + ".tar.gz.sha256"):
        url = f"{REPO}/releases/download/{tag}/{f}"
        r = subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", os.path.join(d, f), url], capture_output=True, text=True)
        if r.returncode != 0:
            die(f"{url}: {r.stderr.strip()}\n  hint: is {tag} a published release with a {target()} archive?")
    archive = os.path.join(d, name + ".tar.gz")
    want = open(archive + ".sha256").read().split()
    got = sha256(archive)
    if len(want) != 2 or want[0] != got or want[1] != name + ".tar.gz":
        die(f"{tag}: {name}.tar.gz has sha256 {got}; its .sha256 says {' '.join(want)!r}: not run")
    with tarfile.open(archive) as t:
        m = t.getmember(f"{name}/kio")
        if not m.isreg():
            die(f"{tag}: {name}/kio in the archive is not a regular file")
        with t.extractfile(m) as src, open(os.path.join(d, "kio"), "wb") as out:
            shutil.copyfileobj(src, out)
    os.chmod(os.path.join(d, "kio"), 0o755)
    return os.path.join(d, "kio")


def version(kio):
    out = subprocess.run([kio, "--version"], capture_output=True, text=True).stdout.strip()
    m = re.match(r"kio (\d+)\.(\d+)\.(\d+)", out)
    if not m:
        die(f"{kio} --version printed {out!r}, not `kio X.Y.Z`")
    return out, tuple(int(x) for x in m.groups())


def published(tag):
    """Whether `tag` is a published release with this machine's archive (a draft's assets are 404)."""
    url = f"{REPO}/releases/download/{tag}/kio-{target()}.tar.gz.sha256"
    return subprocess.run(["curl", "-fsSLI", "--retry", "3", "-o", os.devnull, url], capture_output=True).returncode == 0


def previous(below):
    """The highest published release tag vX.Y.Z of this repo below version `below` (a draft is skipped)."""
    tags = subprocess.run(["git", "-C", ROOT, "tag", "-l", "v*"], capture_output=True, text=True).stdout.split()
    vs = sorted(tuple(int(x) for x in m.groups()) for t in tags if (m := re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", t)))
    older = [v for v in vs if v < below]
    if not older:
        die(f"no release tag below {'.'.join(map(str, below))} in {ROOT}\n  hint: fetch the tags (`git fetch --tags`), or pass --old vX.Y.Z")
    for v in reversed(older):
        tag = "v" + ".".join(map(str, v))
        if published(tag):
            return tag
        print(f"{tag} is not a published release (a draft?): compared with the one before it", flush=True)
    die(f"no published release below {'.'.join(map(str, below))}\n  hint: pass --old vX.Y.Z or a path")


def web_rev(web, old):
    """The kio-web commit both kios must run: the old release's (kio-web's last commit at or before
    the tag, as tools/upgrade-test.sh picks it), or for an old kio given as a path the apps gate's."""
    if not re.fullmatch(r"v\d+\.\d+\.\d+", old):
        return json.load(open(run.BASELINE))["kio_web"]
    date = subprocess.run(["git", "-C", ROOT, "log", "-1", "--format=%cI", old], capture_output=True, text=True).stdout.strip()
    if not date:
        die(f"tag {old} not in {ROOT}\n  hint: fetch the tags (`git fetch --tags`), or pass --rev")
    rev = subprocess.run(["git", "-C", web, "rev-list", "-1", "--before=" + date, "HEAD"], capture_output=True, text=True).stdout.strip()
    if not rev:
        die(f"{web} has no commit at or before {old}'s date {date}\n  hint: pass --kio-web, or fetch its history")
    return rev


def rss_kb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    return int(out) if out else 0


# Each route: (app, route, setup). `setup(app)` starts the server and sends what the route
# needs, and returns the request oha repeats: (method, path, headers, oha body args, status).

def open_limits(a, conf, limits, extra):
    """Starts the server with the conf's rate limits opened as kio-web's board/load.sh opens them
    (100,000 a second, the most the apps take), on the system clock: under the fixed one no bucket
    refills."""
    a.clock = "clock"
    lines = open(os.path.join(a.dir, "conf", conf)).read().splitlines()
    edits = []
    for k, v in limits:
        line = next((l for l in lines if l.startswith(k + " =")), None)
        if line is None:
            die(f"{a.name}: conf/{conf} has no `{k} =` line: the script needs updating for this kio-web")
        edits.append((conf, line, f"{k} = {v}"))
    a.start(a.grants(edits), extra)


def board_login(a, user):
    """Logs `user` in, as a new visitor; the form token of their session."""
    a.cookies = {}
    t = csrf_of(a.req(None, "GET", "/login", 200))
    b, h = form(csrf_token=t, login_token=a.token("sub=" + user))
    a.req(None, "POST", "/login", 303, b, h)
    return csrf_of(a.req(None, "GET", "/", 200))


def board_server(a):
    open_limits(a, "board.toml", [("burst", BIG), ("per_s", BIG), ("post_burst", BIG), ("post_every_s", "1")],
                ["--kv", "sessions=" + os.path.join(a.store, "sessions.kv")])
    t = board_login(a, "alice")
    b, h = form(csrf_token=t, idem="%032x" % 0, title="Bench thread", body="Hello **world**, a [link](https://kio.example/) and `code`.\n")
    a.req(None, "POST", "/t", 303, b, h)
    return t


def board_index(a):
    board_server(a)
    return "GET", "/", {}, None, 200


def board_reply(a):
    # Each reply needs its own form key (`idem`): a repeated one is answered as already posted. oha
    # picks a line of the -Z file at random for each request; the file has 10 lines a request the
    # warm-up's rate predicts (at most 1,000,000), so about 5% of keys repeat, alike for both kios.
    # A user may post 100,000 times (post_burst's most), so the measured run is another user's.
    def reply(t):
        return "POST", "/t/1", form()[1], ("lines", lambda i: form(csrf_token=t, idem="%032x" % i,
                                                             body="A reply with *emphasis* and a list:\n\n1. a\n2. b\n")[0]), 303
    a.after_warmup = lambda: reply(board_login(a, "bob"))
    return reply(board_server(a))


def shortlinks_server(a):
    open_limits(a, "shortlinks.toml", [(k, BIG) for k in ("client_burst", "client_per_s", "anon_burst", "anon_per_s")], [])


def shortlinks_redirect(a):
    shortlinks_server(a)
    slug = json.loads(a.req(None, "POST", "/api/links", 201, CREATE, {"Content-Type": "application/json"}))["slug"]
    return "GET", "/" + slug, {}, None, 301


def shortlinks_create(a):
    shortlinks_server(a)
    return "POST", "/api/links", {"Content-Type": "application/json"}, ("data", CREATE), 201


def filedrop_server(a):
    os.mkdir(os.path.join(a.store, "files"))
    open_limits(a, "filedrop.toml", [(k, BIG) for k in ("user_burst", "user_per_s", "anon_burst", "anon_per_s")],
                ["--dir", "files=" + os.path.join(a.store, "files"), "--kv", "sessions=" + os.path.join(a.store, "sessions.kv")])
    a.req(None, "POST", "/login", 200, headers={"Authorization": "Bearer " + a.token("sub=alice")})


def multipart():
    bd = "kio-bench-boundary"
    body = (f'--{bd}\r\nContent-Disposition: form-data; name="file"; filename="small.bin"\r\n'
            f"Content-Type: application/octet-stream\r\n\r\n").encode() + random.Random(7).randbytes(100 * 1024) + f"\r\n--{bd}--\r\n".encode()
    return body, {"Content-Type": "multipart/form-data; boundary=" + bd}


def filedrop_download(a):
    filedrop_server(a)
    a.req(None, "POST", "/files", 201, *multipart())
    return "GET", "/files/1", {}, None, 200


def filedrop_upload(a):
    filedrop_server(a)
    body, h = multipart()
    return "POST", "/files", h, ("data", body), 201


ROUTES = [("board", "index", board_index), ("board", "reply", board_reply),
          ("shortlinks", "redirect", shortlinks_redirect), ("shortlinks", "create", shortlinks_create),
          ("filedrop", "download_100k", filedrop_download), ("filedrop", "upload_100k", filedrop_upload)]


class Oha:
    def __init__(self, path, tmp):
        self.path, self.tmp = path, tmp
        try:
            out = subprocess.run([path, "--version"], capture_output=True, text=True).stdout.strip()
        except OSError:
            out = ""
        if out != "oha " + OHA_VERSION:
            die(f"--oha {path}: {out or 'not found'}, the gate is pinned to oha {OHA_VERSION}\n"
                f"  hint: tools/install-oha.sh installs it and prints its path")

    def run(self, a, req, conc, secs, lines_from=0, lines=0):
        """One oha run; its JSON result."""
        method, path, headers, body, status = req
        cmd = [self.path, "--no-tui", "--output-format", "json", "-z", f"{secs}s", "-c", str(conc), "-w",
               "-t", "30s", "-m", method, "--host", run.HOST]
        h = dict(headers)
        if a.cookies:
            h["Cookie"] = "; ".join(f"{k}={v}" for k, v in sorted(a.cookies.items()))
        for k, v in h.items():
            cmd += ["-H", f"{k}: {v}"]
        f = os.path.join(self.tmp, "body")
        if body and body[0] == "data":
            open(f, "wb").write(body[1])
            cmd += ["-D", f]
        elif body:
            with open(f, "wb") as out:
                for i in range(lines_from, lines_from + lines):
                    out.write(body[1](i) + b"\n")
            cmd += ["-Z", f]
        cmd.append(f"http://127.0.0.1:{a.port}{path}")
        r = subprocess.run(cmd, capture_output=True, text=True)
        if r.returncode != 0:
            die(f"{a.name} {method} {path}: oha exit {r.returncode}\n{r.stderr}")
        res = json.loads(r.stdout)
        codes = {int(k): v for k, v in res["statusCodeDistribution"].items()}
        # Under load the apps refuse a few requests by design: a 429 with `retry-after: 1` when the
        # rate-limit store is too contended to decide (one client address here), a 503 when the
        # database stayed busy. Allowed, up to BUSY_MAX of the responses, and reported.
        # Over BUSY_MAX of them is judged by classify (a noisy machine or a regression), not here.
        busy = codes.get(429, 0) + codes.get(503, 0)
        if set(codes) - {status, 429, 503} or res.get("errorDistribution"):
            die(f"{a.name} {method} {path} at c={conc}: statuses {codes}, errors {res.get('errorDistribution')}; "
                f"every response must be {status}, 429 or 503\n  hint: a refused request "
                "measures nothing; run the route's setup by hand and update it in this script")
        res["busy"] = busy
        return res


def measure(kio, oha, src, setup, app, conc, opts):
    """One fresh server: startup, idle RSS, a warm-up, the measured run, RSS after it."""
    store = tempfile.mkdtemp(prefix=f"{app}-", dir=opts.store or src)
    a = App(kio, src, app, store)
    try:
        req = setup(a)
        idle = rss_kb(a.proc.pid)
        w = oha.run(a, req, conc, opts.warmup, 0, 50_000)
        if getattr(a, "after_warmup", None):
            req = a.after_warmup()
        lines = min(1_000_000, 10 * int(w["summary"]["requestsPerSec"] * opts.duration) + 1000)
        r = oha.run(a, req, conc, opts.duration, 50_000, lines)
        return {"rps": r["summary"]["requestsPerSec"], "p99": r["latencyPercentiles"]["p99"],
                "requests": sum(r["statusCodeDistribution"].values()), "busy": r["busy"],
                "startup": a.startup, "idle_rss": idle, "loaded_rss": rss_kb(a.proc.pid)}
    finally:
        a.stop()
        shutil.rmtree(store)


def ratio(old, new):
    return new / old if old else float("inf")


def spread(xs):
    return max(xs) / min(xs) if min(xs) > 0 else float("inf")


def classify(samples):
    """(regressions, unsteady): a gate miss on a row whose old kio was steady is a regression; every
    row whose old kio was not steady is listed in unsteady, with its misses, and decides nothing."""
    regressions, unsteady = [], []
    for k in dict.fromkeys(tuple(s["key"]) for w in ("old", "new") for s in samples[w]):
        old = [s for s in samples["old"] if tuple(s["key"]) == k]
        new = [s for s in samples["new"] if tuple(s["key"]) == k]
        row = f"{k[0]}/{k[1]} c={k[2]}"
        busy = lambda ss: max(s["busy"] / s["requests"] for s in ss) if ss else 0
        noise = []
        if len(old) < 2:
            noise.append(f"{len(old)} round(s) of the old kio, so its steadiness is unknown")
        if len(old) > 1 and spread([s["rps"] for s in old]) > SPREAD_RPS:
            noise.append(f"old req/s {spread([s['rps'] for s in old]):.2f}x max/min over rounds (over {SPREAD_RPS:.2f}x)")
        if len(old) > 1 and spread([s["p99"] for s in old]) > SPREAD_P99:
            noise.append(f"old p99 {spread([s['p99'] for s in old]):.2f}x max/min over rounds (over {SPREAD_P99:.2f}x)")
        if busy(old) > BUSY_MAX:
            noise.append(f"old 429/503 {busy(old):.0%} of a run's responses (over {BUSY_MAX:.0%})")
        misses = []
        if old and new:
            ro, rn = (statistics.median(s["rps"] for s in ss) for ss in (old, new))
            po, pn = (statistics.median(s["p99"] for s in ss) * 1000 for ss in (old, new))
            if ratio(ro, rn) < RPS_MIN:
                misses.append(f"req/s {ro:,.0f} -> {rn:,.0f}, {ratio(ro, rn):.2f}x the old kio's (under {RPS_MIN:.2f}x)")
            if ratio(po, pn) > P99_MAX:
                misses.append(f"p99 {po:.2f} -> {pn:.2f} ms, {ratio(po, pn):.2f}x the old kio's (over {P99_MAX:.2f}x)")
        if busy(new) > BUSY_MAX:
            misses.append(f"new 429/503 {busy(new):.0%} of a run's responses (over {BUSY_MAX:.0%})")
        if noise:
            unsteady.append(f"{row}: " + "; ".join(noise) + ("; misses: " + "; ".join(misses) if misses else ""))
        else:
            regressions += [f"{row}: {m}" for m in misses]
    return regressions, unsteady


def verdict(regressions, unsteady):
    return EXIT_REGRESSION if regressions else EXIT_INCONCLUSIVE if unsteady else 0


def self_test():
    """The classification of recorded runs: REL8's quiet one, the dry runs' noisy ones."""
    def load(rows):
        return [{"key": r[:3], "rps": r[3], "p99": r[4], "requests": r[5], "busy": r[6]} for r in rows]
    recorded = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "load-samples.json")))
    runs = {r: {w: load(v[w]) for w in ("old", "new")} for r, v in recorded.items()}
    quiet = runs["47347626468"]
    slower = {"old": quiet["old"], "new": [dict(s, rps=s["rps"] * 0.8) if s["key"][1] == "create" else s for s in quiet["new"]]}
    refused = {"old": quiet["old"], "new": [dict(s, busy=s["requests"] // 10) if s["key"][1] == "reply" else s for s in quiet["new"]]}
    # A regression on a steady row stands even when another row is noisy.
    mixed = {"old": [dict(s, rps=s["rps"] * (2 if i % 2 else 1)) if s["key"][1] == "index" else s
                     for i, s in enumerate(slower["old"])], "new": slower["new"]}
    first = next(i for i, s in enumerate(quiet["old"]) if s["key"] == ["shortlinks", "create", 64])
    busy_old = {"old": [dict(s, busy=s["requests"] // 11) if i == first else s for i, s in enumerate(quiet["old"])],
                "new": quiet["new"]}
    cases = [("quiet REL8 run 47347626468", quiet, 0),
             ("quiet run, old create c=64 refused 9% in one round", busy_old, EXIT_INCONCLUSIVE),
             ("noisy dry run 47361120131", runs["47361120131"], EXIT_INCONCLUSIVE),
             ("noisy dry run 47372936109", runs["47372936109"], EXIT_INCONCLUSIVE),
             ("run 47369674110: one round, old create c=64 refused 9%", runs["47369674110"], EXIT_INCONCLUSIVE),
             ("steady old, new create 0.8x", slower, EXIT_REGRESSION),
             ("steady old, new reply refuses 10%", refused, EXIT_REGRESSION),
             ("steady create regressed, index noisy", mixed, EXIT_REGRESSION)]
    failed = 0
    for name, samples, want in cases:
        got = verdict(*classify(samples))
        if got != want:
            failed += 1
            print(f"FAIL {name}: exit {got}, want {want}: {classify(samples)}", file=sys.stderr)
    print(f"{len(cases) - failed} of {len(cases)} passed")
    return 1 if failed else 0


def report(a, kios, sha, samples):
    """The Markdown report, the regressions and the unsteady rows."""
    med = lambda which, key, *k: statistics.median(s[key] for s in samples[which] if s["key"][:len(k)] == k)
    lines = [f"Old: {kios['old']['version']} ({kios['old']['from']}); new: {kios['new']['version']} ({kios['new']['from']}); "
             f"kio-web {sha[:12]}; {platform.system()} {platform.machine()}, {os.cpu_count()} CPUs; "
             f"{a.rounds} rounds, oha {OHA_VERSION}, {a.warmup} s warm-up, {a.duration} s measured; "
             f"stores in {a.store or 'the kio-web checkout'}; medians.", "",
             "| Row | c | req/s old | req/s new | ratio | p99 old | p99 new | ratio |", "|---|---|---|---|---|---|---|---|"]
    for app, route, _ in ROUTES:
        if app not in a.apps:
            continue
        for c in a.conc:
            k = (app, route, c)
            ro, rn = med("old", "rps", *k), med("new", "rps", *k)
            po, pn = med("old", "p99", *k) * 1000, med("new", "p99", *k) * 1000
            rr, pr = ratio(ro, rn), ratio(po, pn)
            lines.append(f"| {app}/{route} | {c} | {ro:,.0f} | {rn:,.0f} | {rr:.2f}x | {po:.2f} ms | {pn:.2f} ms | {pr:.2f}x |")
    lines += ["", "| App | startup old | startup new | idle RSS old | idle RSS new | RSS after load old | RSS after load new |",
              "|---|---|---|---|---|---|---|"]
    for app in [x for x in ("board", "shortlinks", "filedrop") if x in a.apps]:
        v = {(w, key): med(w, key, app) for w in ("old", "new") for key in ("startup", "idle_rss", "loaded_rss")}
        lines.append(f"| {app} | {v['old', 'startup'] * 1000:.0f} ms | {v['new', 'startup'] * 1000:.0f} ms | "
                     f"{v['old', 'idle_rss'] / 1024:.1f} MB | {v['new', 'idle_rss'] / 1024:.1f} MB | "
                     f"{v['old', 'loaded_rss'] / 1024:.1f} MB | {v['new', 'loaded_rss'] / 1024:.1f} MB |")
    return "\n".join(lines) + "\n", *classify(samples)


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    ap = argparse.ArgumentParser()
    ap.add_argument("--old", required=True, help="a kio path, a release tag, or `previous`")
    ap.add_argument("--new", required=True, help="a kio path or a release tag")
    ap.add_argument("--oha", default="oha")
    ap.add_argument("--kio-web", default=os.environ.get("KIO_WEB", os.path.join(os.path.dirname(ROOT), "kio-web")))
    ap.add_argument("--rev", help="the kio-web commit (default: the old release's, see web_rev)")
    ap.add_argument("--downloads", help="an empty directory for the release archives (default: a temporary one)")
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--store", help="make each server's fresh store under this directory (default: the kio-web checkout)")
    ap.add_argument("--duration", type=int, default=20, help="seconds measured")
    ap.add_argument("--warmup", type=int, default=3, help="seconds of warm-up")
    ap.add_argument("--conc", default="12,64", help="concurrencies, comma separated")
    ap.add_argument("--apps", default="board,shortlinks,filedrop")
    ap.add_argument("--report", help="write the Markdown report here too")
    ap.add_argument("--json", help="write every sample here")
    a = ap.parse_args()
    a.conc = [int(c) for c in a.conc.split(",")]
    a.apps = a.apps.split(",")

    work = tempfile.mkdtemp(prefix="kio-load-")
    dl = a.downloads or os.path.join(work, "downloads")
    if os.path.exists(dl) and os.listdir(dl):
        die(f"--downloads {dl} is not empty: archives go in a fresh directory")
    kios, src = {}, None
    try:
        oha = Oha(a.oha, work)
        for which in ("new", "old"):
            spec = getattr(a, which)
            if spec == "previous" and which == "old":
                spec = previous(kios["new"]["v"])
            path = download(spec, dl) if re.fullmatch(r"v\d+\.\d+\.\d+", spec) else os.path.abspath(spec)
            out, v = version(path)
            kios[which] = {"path": path, "version": out, "v": v, "from": spec}
        sha = run.kio_web_commit(a.kio_web, a.rev or web_rev(a.kio_web, kios["old"]["from"]))
        src = run.checkout(a.kio_web, sha)
        samples = {"old": [], "new": []}
        print(f"old {kios['old']['version']}, new {kios['new']['version']}, kio-web {sha[:12]}", flush=True)
        for rnd in range(a.rounds):
            for app, route, setup in ROUTES:
                if app not in a.apps:
                    continue
                for c in a.conc:
                    for which in (("old", "new") if rnd % 2 == 0 else ("new", "old")):
                        s = measure(kios[which]["path"], oha, src, setup, app, c, a)
                        s["key"] = (app, route, c)
                        samples[which].append(s)
                        print(f"round {rnd + 1} {app}/{route} c={c} {which}: {s['rps']:,.0f} req/s, "
                              f"p99 {s['p99'] * 1000:.2f} ms, {s['requests']} requests ({s['busy']} 429 or 503)", flush=True)
        text, regressions, unsteady = report(a, kios, sha, samples)
    except SystemExit as e:
        if isinstance(e.code, str):  # run.py's die: a setup error, not a slower kio
            print(e.code, file=sys.stderr)
            return 2
        raise
    finally:
        shutil.rmtree(work)
        if src:
            shutil.rmtree(src)
    if a.json:
        json.dump({"kio": {w: {k: v for k, v in kios[w].items() if k != "v"} for w in kios}, "kio_web": sha,
                   "samples": samples}, open(a.json, "w"), indent=1)
    if regressions:
        text += ("\nRegression:\n\n" + "".join(f"- {f}\n" for f in regressions) +
                 "\nThe new kio is slower than the previous release on these rows, whose old kio was steady, measured "
                 "in the same rounds on this machine. Find the cause: bench/apps/run.py shows whether fuel or memory a "
                 "request grew (the guest's work); if not, the time is the host's (startup of an instance, I/O, the "
                 "listener). A row near its bound may be noise: rerun the job once, and if it fails again, fix it "
                 "before release.\n")
    if unsteady:
        text += ("\nInconclusive: the old kio was not steady on these rows, so this machine was too noisy to compare "
                 "them; re-run the job (this is not a regression).\n\n" + "".join(f"- {f}\n" for f in unsteady))
    print(text)
    if a.report:
        open(a.report, "w").write(text)
    return verdict(regressions, unsteady)


if __name__ == "__main__":
    sys.exit(main())
