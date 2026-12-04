#!/usr/bin/env python3
"""Wait for a commit's push runs of the gating workflows; exit 0 only when every one succeeded (REL9).

    python3 tools/release-wait.py SHA [--workflows ci,libs,upgrade] [--minutes 60] [--every 60]
    python3 tools/release-wait.py --self-test

Each workflow's newest `push` run at SHA counts (a re-run replaces its attempt in place; a
pull_request run tests a merge commit, not SHA). Polls with `gh api` until every one completed,
one completed without success, or the minutes are spent. Prints `NAME: STATE URL` a workflow;
STATE is the conclusion, `pending` (still running at the deadline) or `missing` (no push run).
"""
import json
import subprocess
import sys
import time


def state(runs):
    """(state, url) of the newest run in a `workflow_runs` list."""
    if not runs:
        return "missing", "-"
    run = max(runs, key=lambda r: (r["created_at"], r["id"]))
    if run["status"] != "completed":
        return "pending", run["html_url"]
    return run["conclusion"] or "unknown", run["html_url"]


def done(states):
    """Whether waiting longer cannot change the verdict."""
    values = [s for s, _ in states.values()]
    return all(s == "success" for s in values) or any(s not in ("success", "pending", "missing") for s in values)


def runs(workflow, sha):
    out = subprocess.run(["gh", "api", f"repos/{{owner}}/{{repo}}/actions/workflows/{workflow}.yml/runs"
                          f"?head_sha={sha}&event=push&per_page=20"], capture_output=True, text=True, check=True)
    return json.loads(out.stdout)["workflow_runs"]


def wait(sha, workflows, minutes, every):
    deadline = time.time() + minutes * 60
    while True:
        states = {w: state(runs(w, sha)) for w in workflows}
        if done(states) or time.time() + every > deadline:
            return states
        print("waiting: " + ", ".join(f"{w} {s}" for w, (s, _) in states.items()), file=sys.stderr, flush=True)
        time.sleep(every)


def self_test():
    def r(i, created, status, conclusion=None):
        return {"id": i, "created_at": created, "status": status, "conclusion": conclusion, "html_url": f"u{i}"}

    cases = [
        ("none", state([]), ("missing", "-")),
        ("newest wins", state([r(1, "2026-01-01", "completed", "failure"), r(2, "2026-01-02", "completed", "success")]),
         ("success", "u2")),
        ("newest running", state([r(1, "2026-01-01", "completed", "success"), r(2, "2026-01-02", "in_progress")]),
         ("pending", "u2")),
        ("cancelled", state([r(3, "2026-01-01", "completed", "cancelled")]), ("cancelled", "u3")),
        ("all green", done({"a": ("success", ""), "b": ("success", "")}), True),
        ("one red", done({"a": ("failure", ""), "b": ("pending", "")}), True),
        ("one pending", done({"a": ("success", ""), "b": ("pending", "")}), False),
        ("one missing", done({"a": ("success", ""), "b": ("missing", "")}), False),
    ]
    failed = [(n, got, want) for n, got, want in cases if got != want]
    for n, got, want in failed:
        print(f"FAIL {n}: got {got!r}, want {want!r}", file=sys.stderr)
    print(f"{len(cases) - len(failed)} of {len(cases)} passed")
    return 1 if failed else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if not argv or argv[0].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    sha, rest = argv[0], argv[1:]
    opts = dict(zip(rest[::2], rest[1::2]))
    workflows = opts.get("--workflows", "ci,libs,upgrade").split(",")
    states = wait(sha, workflows, float(opts.get("--minutes", 60)), float(opts.get("--every", 60)))
    for w, (s, url) in states.items():
        print(f"{w}: {s} {url}")
    return 0 if all(s == "success" for s, _ in states.values()) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
