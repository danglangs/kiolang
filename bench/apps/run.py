#!/usr/bin/env python3
"""The apps gate (REL7, docs/perf.md "Apps"): fuel and peak memory per route of kio-web's board,
shortlinks and filedrop.

Each app, from kio-web at the commit bench/apps/baseline.json names, runs under
`kio run --listen 127.0.0.1:0 --audit` with a seeded `--rng`, a fixed `--clock` and fresh stores; a
fixed script of requests is sent one at a time, and each measured request's `fuel_used` and
`peak_memory` are read from its audit `end` line. Both are exact, so two runs agree to the unit.

  bench/apps/run.py [--update] [--kio PATH] [--kio-web PATH] [--rev REV] [--message TEXT] [--baseline PATH]

--kio-web is a kio-web clone holding the commit (default $KIO_WEB, else ../kio-web beside this
repo); --rev measures another commit (with --update, the baseline then names it). --message is the
commit message: `perf-ok: board/reply` or `perf-ok: all` waives growth on those rows, as
bench/gate.py. Exit 0 when every row passes, 1 otherwise.
"""
import argparse
import base64
import hashlib
import hmac
import http.client
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode

APPS = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(APPS))
BASELINE = os.path.join(APPS, "baseline.json")
TOLERANCE = 0.02
IDENTITY = ("fuel_model", "wasmtime", "engine")
CLOCK = "fixed:2026-11-09T12:00:00Z"
HOST = "127.0.0.1:8080"  # every request's Host (a loopback name; the port the app's conf names)
ORIGIN = "http://" + HOST
KEYS = {"BOARD_LOGIN_KEY": "bench-board-login", "BOARD_CSRF_KEY": "bench-board-csrf",
        "SHORTLINKS_KEY": "bench-shortlinks", "FILEDROP_LOGIN_KEY": "bench-filedrop-login"}
# Grants the script gives itself (fresh stores, the fixed clock and seed, the port); the rest of
# each app's server.grants (keys, limits, --body-mb) is kept.
OWN = ("--dir ", "--db ", "--kv ", "--clock ", "--rng ", "--log ", "--listen ")


def die(msg):
    sys.exit("bench/apps/run.py: " + msg)


class App:
    """One app's server, its store and the measured rows."""

    def __init__(self, kio, src, name, store):
        self.kio, self.name, self.store = kio, name, store
        self.dir = os.path.join(src, "examples", name)
        self.audit = os.path.join(store, "audit.log")
        self.rows, self.sent, self.cookies = [], 0, {}
        self.proc = None
        self.clock = "clock=" + CLOCK  # load.py: the system clock

    def grants(self, edits=()):
        """The app's server.grants less OWN, with each (file, old, new) of `edits` made in its conf."""
        conf = os.path.join(self.store, "conf")
        shutil.copytree(os.path.join(self.dir, "conf"), conf)
        for path, old, new in edits:
            text = open(os.path.join(conf, path)).read()
            if old not in text:
                die(f"{self.name}: conf/{path} has no `{old}`: the script needs updating for this kio-web")
            open(os.path.join(conf, path), "w").write(text.replace(old, new))
        kept = [l for l in open(os.path.join(self.dir, "server.grants")) if not l.startswith(OWN)]
        g = os.path.join(self.store, "server.grants")
        open(g, "w").write("".join(kept))
        return g

    def kio_run(self, args):
        r = subprocess.run([self.kio, "run"] + args, cwd=self.dir, capture_output=True, text=True,
                           env=os.environ | KEYS)
        if r.returncode != 0:
            die(f"{self.name}: kio run {' '.join(args)}: exit {r.returncode}\n{r.stdout}{r.stderr}")
        return r.stdout.strip()

    def token(self, *values):
        g = os.path.join(self.store, "token.grants")
        kept = [l for l in open(os.path.join(self.dir, "token.grants")) if not l.startswith(OWN)]
        open(g, "w").write("".join(kept))
        args = ["token.kio", "--grants", g, "--dir", "conf=" + os.path.join(self.store, "conf") + ":ro",
                "--clock", self.clock]
        for v in values:
            args += ["--value", v]
        return self.kio_run(args)

    def start(self, grants, extra):
        db = os.path.join(self.store, self.name + ".db")
        self.kio_run(["migrate.kio", "--db", "db=" + db])
        out = open(os.path.join(self.store, "server.out"), "w")
        cmd = [self.kio, "run", "server.kio", "--grants", grants,
               "--dir", "conf=" + os.path.join(self.store, "conf") + ":ro", "--db", "db=" + db,
               "--kv", "hits=:memory:", "--clock", self.clock, "--rng", "rng=seed:1",
               "--log", "out=" + os.path.join(self.store, "server.log"),
               "--audit", self.audit, "--listen", "127.0.0.1:0"] + extra
        t0 = time.monotonic()
        self.proc = subprocess.Popen(cmd, cwd=self.dir, stdout=out, stderr=subprocess.STDOUT, env=os.environ | KEYS)
        while time.monotonic() - t0 < 30:
            m = re.search(r"^listening on .*:(\d+)$", open(out.name).read(), re.M)
            if m:
                self.port = int(m.group(1))
                self.startup = time.monotonic() - t0  # to the `listening on` line, within the 5 ms poll
                return
            if self.proc.poll() is not None:
                break
            time.sleep(0.005)
        die(f"{self.name}: the server did not start:\n{open(out.name).read()}")

    def stop(self):
        if self.proc:
            self.proc.terminate()
            self.proc.wait()
            self.proc = None

    def req(self, row, method, path, want, body=b"", headers=None):
        """One request; `row` names a measured route (None: setup, not measured)."""
        h = {"Host": HOST} | (headers or {})
        if self.cookies:
            h["Cookie"] = "; ".join(f"{k}={v}" for k, v in sorted(self.cookies.items()))
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        c.request(method, path, body=body, headers=h)
        r = c.getresponse()
        data = r.read()
        c.close()
        self.sent += 1
        if r.status != want:
            die(f"{self.name} {method} {path}: status {r.status}, the script expects {want}: "
                f"{data[:300]!r}\n  hint: kio-web or kio changed what this route answers; update the script")
        for v in r.headers.get_all("set-cookie") or []:
            k, _, rest = v.partition("=")
            val = rest.split(";")[0]
            if "Max-Age=0" in v:
                self.cookies.pop(k, None)
            else:
                self.cookies[k] = val
        if row:
            self.rows.append((row, self.sent, r.status, path))
        return data.decode("utf-8", "replace")

    def measured(self):
        """Each row's fuel and peak memory, from its request's audit `end` line."""
        for _ in range(100):
            ends = {}
            for line in open(self.audit):
                if not line.endswith("\n"):
                    break  # being written
                e = json.loads(line)
                if e.get("event") == "end":
                    ends[e["req"]] = e
            if len(ends) >= self.sent:
                break
            time.sleep(0.05)
        else:
            die(f"{self.name}: {self.sent} requests sent, {len(ends)} `end` lines in the audit log")
        out = {}
        for row, n, status, path in self.rows:
            e = ends[n]
            if e.get("path") != path:
                die(f"{self.name}/{row}: request {n} was {path}, its audit `end` line names {e.get('path')}")
            out[f"{self.name}/{row}"] = {"status": status, "fuel": e["fuel_used"], "peak_memory": e["peak_memory"]}
        return out


def form(**fields):
    return urlencode(fields).encode(), {"Content-Type": "application/x-www-form-urlencoded", "Origin": ORIGIN}


def csrf_of(page):
    m = re.search(r'name="csrf_token" value="([^"]*)"', page)
    if not m:
        die("board: no csrf_token in the page: the script needs updating for this kio-web")
    return m.group(1)


def board(a):
    # A thread page of 20 posts needs 20 posts and an edit from one user under a fixed clock (no
    # refill): post_burst 21, so the 22nd spend is the 429.
    g = a.grants([("board.toml", "post_burst = 5", "post_burst = 21")])
    a.start(g, ["--kv", "sessions=" + os.path.join(a.store, "sessions.kv")])
    tok = a.token("sub=alice")
    t = csrf_of(a.req("login_form", "GET", "/login", 200))
    b, h = form(csrf_token=t, login_token=tok)
    a.req("login", "POST", "/login", 303, b, h)
    t = csrf_of(a.req("index", "GET", "/", 200))
    b, h = form(csrf_token=t, idem="%032x" % 1, title="Bench thread",
                body="Hello **world**, a [link](https://kio.example/) and `code`.\n\n- one\n- two\n")
    a.req("post", "POST", "/t", 303, b, h)
    for i in range(19):
        b, h = form(csrf_token=t, idem="%032x" % (i + 2), body=f"Reply {i} with *emphasis* and a list:\n\n1. a\n2. b\n")
        a.req("reply" if i == 0 else None, "POST", "/t/1", 303, b, h)
    a.req("thread", "GET", "/t/1", 200)
    b, h = form(csrf_token=t, body="edited *reply*")
    a.req("edit", "POST", "/p/2/edit", 303, b, h)
    b, h = form(csrf_token=t)
    a.req("delete", "POST", "/p/2/delete", 303, b, h)
    b, h = form(csrf_token=t, idem="%032x" % 99, body="one too many")
    a.req("429", "POST", "/t/1", 429, b, h)


def b64(x):
    return base64.urlsafe_b64encode(x).rstrip(b"=").decode()


def shortlinks(a):
    a.start(a.grants(), [])
    j = {"Content-Type": "application/json"}
    out = json.loads(a.req("create", "POST", "/api/links", 201, b'{"url": "https://example.com/docs?q=1#top"}', j))
    slug = out["slug"]
    a.req("redirect", "GET", "/" + slug, 301)
    a.req("stats", "GET", "/api/links/" + slug, 200)
    a.req("404", "GET", "/nope", 404)
    # A well-formed admin token signed with another key.
    m = b64(b'{"alg":"HS256","typ":"JWT"}') + "." + b64(json.dumps(
        {"iss": "shortlinks", "aud": "shortlinks-api", "sub": "ops", "role": "admin",
         "iat": 1794225600, "exp": 1794229200}).encode())
    forged = m + "." + b64(hmac.new(b"another key", m.encode(), hashlib.sha256).digest())
    a.req("refused_token", "DELETE", "/api/links/" + slug, 401, headers={"Authorization": "Bearer " + forged})


def filedrop(a):
    os.mkdir(os.path.join(a.store, "files"))
    a.start(a.grants(), ["--dir", "files=" + os.path.join(a.store, "files"),
                         "--kv", "sessions=" + os.path.join(a.store, "sessions.kv")])
    a.req(None, "POST", "/login", 200, headers={"Authorization": "Bearer " + a.token("sub=alice")})
    rng = random.Random(7)
    small, large = rng.randbytes(100 * 1024), rng.randbytes(2 * 1024 * 1024)
    bd = "kio-bench-boundary"
    body = (f'--{bd}\r\nContent-Disposition: form-data; name="file"; filename="small.bin"\r\n'
            f"Content-Type: application/octet-stream\r\n\r\n").encode() + small + f"\r\n--{bd}--\r\n".encode()
    a.req("upload_100k", "POST", "/files", 201, body, {"Content-Type": "multipart/form-data; boundary=" + bd})
    a.req("upload_2m", "PUT", "/files", 201, large, {"X-File-Name": "large.bin"})
    a.req("download_100k", "GET", "/files/1", 200)
    a.req("download_2m", "GET", "/files/2", 200)
    a.req("list", "GET", "/files", 200)
    a.req("delete", "DELETE", "/files/1", 204)


SCRIPTS = [("board", board), ("shortlinks", shortlinks), ("filedrop", filedrop)]


def identity(kio):
    r = subprocess.run([kio, "run", os.path.join(ROOT, "bench/kio/empty.kio"), "--json"], capture_output=True, text=True)
    u = json.loads(r.stdout)["used"]
    return {k: u[k] for k in IDENTITY}


def checkout(web, rev):
    """kio-web's vendor/ and the three apps at `rev`, in a new temporary directory."""
    src = tempfile.mkdtemp(prefix="kio-apps-")
    paths = ["vendor"] + [f"examples/{n}" for n, _ in SCRIPTS]
    tar = subprocess.run(["git", "-C", web, "archive", rev] + paths, capture_output=True)
    if tar.returncode != 0:
        shutil.rmtree(src)
        die(f"git archive {rev} in {web}: {tar.stderr.decode().strip()}\n"
            "  hint: fetch kio-web's history (`git -C KIO_WEB fetch`), or pass --kio-web")
    subprocess.run(["tar", "-x", "-C", src], input=tar.stdout, check=True)
    return src


def kio_web_commit(web, rev):
    sha = subprocess.run(["git", "-C", web, "rev-parse", rev + "^{commit}"], capture_output=True, text=True).stdout.strip()
    if not sha:
        die(f"kio-web commit {rev} not found in {web}\n  hint: pass --kio-web, or fetch its history")
    return sha


def measure(kio, web, rev):
    src = checkout(web, rev)
    try:
        rows = {}
        for name, script in SCRIPTS:
            store = os.path.join(src, "store-" + name)
            os.mkdir(store)
            a = App(kio, src, name, store)
            try:
                script(a)
                rows |= a.measured()
            finally:
                a.stop()
        return rows
    finally:
        shutil.rmtree(src)


def waived(message):
    rows = set()
    for m in re.finditer(r"perf-ok:[ \t]*([\w/]+(?:[ \t]*,[ \t]*[\w/]+)*)", message):
        rows |= {w.strip() for w in m.group(1).split(",")}
    return rows


def pct(old, new):
    return (new - old) / old if old else (0.0 if new == old else float("inf"))


def cell(old, new):
    return f"- -> {new}" if old is None else f"{old} -> {new} ({pct(old, new) * 100:+.1f}%)"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--update", action="store_true", help="rewrite the baseline")
    ap.add_argument("--kio", default=os.path.join(ROOT, "target/release/kio"))
    ap.add_argument("--kio-web", default=os.environ.get("KIO_WEB", os.path.join(os.path.dirname(ROOT), "kio-web")))
    ap.add_argument("--rev", help="kio-web commit to measure (default: the baseline's)")
    ap.add_argument("--message", default="", help="the commit message, for perf-ok:")
    ap.add_argument("--baseline", default=BASELINE)
    a = ap.parse_args()
    base = json.load(open(a.baseline)) if os.path.exists(a.baseline) else None
    if base is None and not (a.update and a.rev):
        die(f"{a.baseline} missing: run with --update --rev <kio-web commit>")
    rev = a.rev or base["kio_web"]
    sha = kio_web_commit(a.kio_web, rev)
    ident = identity(a.kio)
    version = subprocess.run([a.kio, "--version"], capture_output=True, text=True).stdout.strip()
    if not a.update and base.get("fuel_model") != ident["fuel_model"]:
        die(f"{a.baseline} has fuel model {base.get('fuel_model')}, this kio counts model {ident['fuel_model']}: "
            "fuel is not comparable\n  hint: run bench/apps/run.py --update and commit the baseline")
    new = measure(a.kio, a.kio_web, sha)

    if a.update:
        with open(a.baseline, "w") as f:
            json.dump({"kio": version, "kio_web": sha} | ident | {"rows": new}, f, indent=2)
            f.write("\n")
        print(f"wrote {os.path.relpath(a.baseline, ROOT)} ({version}, kio-web {sha[:12]}, {len(new)} rows)")
        return 0

    old = base["rows"]
    ok_rows = waived(a.message)
    failures, notes = [], []
    print(f"baseline: {base['kio']} (fuel model {base['fuel_model']}, wasmtime {base.get('wasmtime')}, engine "
          f"{base.get('engine')}); this run: {version} (wasmtime {ident['wasmtime']}, engine {ident['engine']}); "
          f"kio-web {sha[:12]}")
    if base.get("wasmtime") != ident["wasmtime"]:
        notes.append(f"Wasmtime {base.get('wasmtime')} -> {ident['wasmtime']}: its cost table may move fuel; "
                     "once reviewed, run bench/apps/run.py --update")
    print(f"{'row':<26} {'fuel old -> new (%)':<40} peak old -> new (%)")
    for row in list(new) + [r for r in old if r not in new]:
        o, n = old.get(row), new.get(row)
        if n is None:
            failures.append(f"{row}: in the baseline, not run: run bench/apps/run.py --update")
            continue
        print(f"{row:<26} {cell(o and o['fuel'], n['fuel']):<40} {cell(o and o['peak_memory'], n['peak_memory'])}")
        if o is None:
            failures.append(f"{row}: not in the baseline: run bench/apps/run.py --update")
            continue
        if o["status"] != n["status"]:
            failures.append(f"{row}: status {n['status']}, baseline {o['status']} (never waived)")
        for k in ("fuel", "peak_memory"):
            p = pct(o[k], n[k])
            if p > TOLERANCE and (row in ok_rows or "all" in ok_rows):
                notes.append(f"{row}: {k} +{p * 100:.1f}%: waived by perf-ok")
            elif p > TOLERANCE:
                failures.append(f"{row}: {k} {o[k]} -> {n[k]} (+{p * 100:.1f}%, over {TOLERANCE * 100:.0f}%): fix it, "
                                f"or waive with `perf-ok: {row}` in the commit message and bless with "
                                "`python3 bench/apps/run.py --update`")
            elif p < -TOLERANCE:
                notes.append(f"{row}: {k} {p * 100:.1f}%: run bench/apps/run.py --update to lock it in")
    for n in notes:
        print("note: " + n)
    if failures:
        print("failed:")
        for f in failures:
            print("  " + f)
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
