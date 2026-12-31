#!/usr/bin/env python3
"""RV1: the review step of action.yml. Writes OLD's files from git, runs `kio review` once for
the json and the text page (`--json-and-page`, RV3), writes the job summary from the json, and
applies the policy.

Environment (action.yml sets it from the inputs): RV_KIO, RV_WORKDIR (where kio runs, relative
to the repository root; empty for the root), RV_PROGRAM, RV_GRANTS, RV_TESTS (each relative to
RV_WORKDIR), RV_GRANT_ARGS (placed right after --grants), RV_BASE (a git revision), RV_ARGS,
RV_POLICY (relative to the repository root), RV_SOLVER (a z3 path, or empty), RV_ARTIFACT (the
artifact's name, for the footer), RV_OUT (a fresh directory for summary.md, review.json,
review.txt, and with `pass` verdict.json), RV_REVIEW_REQUIRED (`fail`, the default, or `pass`).
GITHUB_STEP_SUMMARY and GITHUB_OUTPUT as GitHub sets them; each is optional.

Exit 0 when the verdict is OK, 1 otherwise (REVIEW REQUIRED, FAILED, or kio could not review).
With RV_REVIEW_REQUIRED=pass, REVIEW REQUIRED exits 0 too and verdict.json says what needs
approval, for kio-review-status.yml (RV8b). Any json shape it does not know is FAILED, never a
traceback (RV5).
"""

import json
import math
import os
import posixpath
import re
import shlex
import shutil
import subprocess
import sys
import unicodedata

# exit.reasons kinds, as section.kind (guide.md, Reviewing a change). An exit-1 kind cannot be
# allowed: it is a failure, not a change to approve.
EXIT3 = {
    "authority.added",
    "authority.grants_widened",
    "authority.grants_not_compared",
    "authority.unreviewed_authority",
    "dependencies.added",
    "dependencies.changed",
    "tests.removed",
    "tests.written_survived",
    "contracts.requires_added",
    "contracts.ensures_added",
    "contracts.clause_removed",
    "contracts.clause_changed",
    "contracts.invariant_added",
    "contracts.invariant_removed",
    "contracts.invariant_changed",
    "contracts.proof_lost",
    "contracts.assumes",
    "contracts.assumes_weaker",
    "contracts.assumes_changed",
}
# Kinds a policy may still name, for one release (upgrading.md), each meaning the kinds it was split
# into; an older kio's reason of that kind is allowed too.
RENAMED = {"contracts.clause_added": {"contracts.requires_added", "contracts.ensures_added"}}
# A test over a policy growth limit (REVIEW REQUIRED without an exit-3 reason): its kind for approval.
GROWTH_KINDS = {"resources.fuel_growth", "resources.memory_growth"}
# RT2c: a changed file no job's review covers; the workflows give it, from coverage.json.
UNREVIEWED = "coverage.unreviewed_path"
# An `unreviewed_ok` glob: path segments of these characters, `*` and `?` within a segment, `**` a
# whole segment (any number of them). The workflows check the same grammar.
GLOB = re.compile(r"(?!/)(?!.*//)(?!.*/$)(?!(.*/)?\.\.?(/|$))(?!(.*/)?[^/]*(\*\*[^/]|[^/]\*\*))[A-Za-z0-9_.*?/-]{1,200}")
EXIT1 = {
    "authority.check",
    "authority.bind",
    "tests.failed",
    "tests.mutants_unfinished",
    "tests.mutation_entry",
    "contracts.refuted",
    "identity.file_changed",
}
LIST_CAP = 20  # lines per list before "and N more"
SURVIVORS = 5  # surviving mutants shown
FIELD_CAP = 300  # characters of one field from the json
LINE_CAP = 400  # characters of one summary line
# Characters per section, so no section can push another out (60,000 in all; a PR comment holds
# 65,536). Not checked gets the most: what no check covers is the last thing to lose.
BUDGET = {"Why": 10000, "Authority": 9000, "Contracts": 9000, "Tests": 8000, "Resources": 4000, "Not checked": 12000}
# Shown as `?` in text the review quotes (see safe()): blank letters and fillers, beside every
# control, format, private, unassigned or surrogate character and line or paragraph separator.
HIDDEN = {0x034F, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x2800, 0x3164, 0xFFA0, 0xFFFC}
# Grants-file flags that grant a capability (review.rs GRANT_FLAGS), the widest first (a path, a
# store, a host, a secret), and those that set a limit or pin the version.
WIDE = ["--dir", "--db", "--kv", "--log", "--http", "--http-methods", "--http-header", "--secret", "--hmac"]
GRANT_FLAGS = {"--dir", "--http", "--http-methods", "--http-header", "--kv", "--db", "--rng", "--clock", "--log", "--hmac", "--secret", "--value"}
LIMIT_FLAGS = {"--fuel", "--timeout", "--memory", "--stack", "--calls", "--io", "--kv-mb", "--db-mb", "--body-mb", "--kio"}
# Server flags that may repeat and say who may connect: listed one a line, after the grants.
SERVER_FLAGS = {"--host", "--ws-origin"}
# A removed line of these widens (review.rs loosens_when_removed).
LOOSENS = LIMIT_FLAGS | {"--audit", "--host"}
REV = re.compile(r"[0-9a-f]{40}|[0-9a-f]{64}")


class Stop(Exception):
    """kio could not review, or the setup is wrong: the step fails with this message."""


class Shape(Exception):
    """The json has a shape this script does not know."""


def part(where, fn, *args):
    """FN(*ARGS); a json shape FN cannot read becomes Shape naming WHERE and the key."""
    try:
        return fn(*args)
    except Shape as e:
        raise Shape(f"{where}: {e}") from None
    except KeyError as e:
        raise Shape(f"{where}: no key {e.args[0]!r}") from None
    except (TypeError, AttributeError, IndexError, ValueError) as e:
        raise Shape(f"{where}: {type(e).__name__}: {e}") from None


def git(*args, binary=False):
    r = subprocess.run(["git", *args], capture_output=True)
    if r.returncode != 0:
        raise Stop(f"git {' '.join(args)}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout if binary else r.stdout.decode()


def safe_rel(path):
    """A repository path that stays inside the tree, or None."""
    p = posixpath.normpath(path)
    if p.startswith("/") or p == ".." or p.startswith("../") or "/.git/" in f"/{p}/":
        return None
    return p


def write_blob(rev, path, dest):
    """`git show REV:PATH` into DEST/PATH when PATH is a regular file at REV."""
    for entry in git("ls-tree", "-z", "--full-tree", rev, "--", path).split("\0"):
        if not entry:
            continue
        meta, name = entry.split("\t", 1)
        mode, kind, sha = meta.split()
        if kind == "blob" and mode in ("100644", "100755") and name == path:
            out = os.path.join(dest, name)
            os.makedirs(os.path.dirname(out), exist_ok=True)
            with open(out, "wb") as f:
                f.write(git("cat-file", "blob", sha, binary=True))
            return True
    return False


def gitlinks(rev, root):
    """The submodule entries (mode 160000) under ROOT at REV, as (path, commit): kio cannot see
    one, since a checkout without submodules leaves an empty directory there (R13)."""
    spec = [root] if root else []
    out = []
    for entry in git("ls-tree", "-r", "-z", "--full-tree", rev, "--", *spec).split("\0"):
        if entry:
            meta, name = entry.split("\t", 1)
            mode, _, sha = meta.split()
            if mode == "160000":
                out.append((name, sha))
    return out


def write_old(rev, program, dest):
    """OLD at REV: every regular file under the program's directory (modules, kio.deps, grants,
    test fakes, requirements), then each path the directory's kio.deps names. Symlinks and
    submodules are skipped; a path leaving the tree is skipped. Returns the symlinks skipped
    under the directory, so one NEW removed is said (kio cannot see it)."""
    root = posixpath.dirname(program)
    os.makedirs(os.path.join(dest, root), exist_ok=True)
    spec = [root] if root else []
    listing = git("ls-tree", "-r", "-z", "--full-tree", rev, "--", *spec)
    links = []
    for entry in listing.split("\0"):
        if not entry:
            continue
        meta, name = entry.split("\t", 1)
        mode, kind, sha = meta.split()
        if mode == "120000":
            links.append(name)
        if kind != "blob" or mode not in ("100644", "100755") or safe_rel(name) != name:
            continue
        out = os.path.join(dest, name)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with open(out, "wb") as f:
            f.write(git("cat-file", "blob", sha, binary=True))
    deps = os.path.join(dest, root, "kio.deps")
    if os.path.isfile(deps):
        with open(deps, encoding="utf-8", errors="replace") as f:
            for line in f:
                fields = line.split("#", 1)[0].split()
                if len(fields) >= 2:
                    p = safe_rel(posixpath.join(root, fields[1]))
                    if p and not os.path.exists(os.path.join(dest, p)):
                        write_blob(rev, p, dest)
    return links


def resolve_base(rev):
    """REV (a commit id or a valid ref name) as a commit, fetched from origin when the checkout
    lacks it."""
    ok = not rev.startswith("-") and (
        REV.fullmatch(rev)
        or subprocess.run(["git", "check-ref-format", "--allow-onelevel", rev], capture_output=True).returncode == 0
    )
    if not ok:
        raise Stop(f"base-ref `{clean(rev)}`: want a commit id or a ref name")
    if subprocess.run(["git", "cat-file", "-e", f"{rev}^{{commit}}"], capture_output=True).returncode != 0:
        git("fetch", "--no-tags", "--depth=1", "--", "origin", rev)
        rev = "FETCH_HEAD"
    return git("rev-parse", "--verify", "--end-of-options", f"{rev}^{{commit}}").strip()


def read_policy(path, rev):
    """PATH as it is at REV (the base), so a pull request cannot loosen its own policy: `key =
    value` lines, `allow = KIND, ..` (repeatable), `fuel_growth = PERCENT`, `memory_growth =
    PERCENT`, `approve_by_label = KIND ..`, `never_approve = KIND ..` and `approvers = LOGIN ..`
    (RV8b; repeatable), `unreviewed_ok = GLOB ..` (RT2c; repeatable), `envelope = FLAG ..` (RV8c;
    repeatable, kio reads them); `#` comments. Returns (allow, limits, note, label, approvers, ok,
    never, text), LABEL the kinds a label may approve, APPROVERS the logins whose label may (None:
    anyone with write access), OK the globs of paths no job needs to review, NEVER the kinds no label
    or envelope approves, TEXT the file's bytes at the base (None: no policy there), for `kio review
    --envelope`."""
    allow, limits, label, never, approvers, ok = set(), {}, None, set(), None, []
    every = EXIT3 | GROWTH_KINDS | {UNREVIEWED}
    if not path:
        return allow, limits, None, every, None, ok, never, None
    if safe_rel(path) != path:
        raise Stop(f"policy `{path}`: want a path relative to the repository root")
    r = subprocess.run(["git", "show", f"{rev}:{path}"], capture_output=True)
    if r.returncode != 0:
        return allow, limits, f"policy {path} is not in the base; the defaults apply until it is merged", every, None, ok, never, None
    lines = r.stdout.decode("utf-8", errors="replace").splitlines()
    for n, line in enumerate(lines, 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        key, eq, value = (s.strip() for s in line.partition("="))
        where = f"policy {path}:{n}"
        if not eq:
            raise Stop(f"{where}: `{line}` is not `key = value`")
        if key == "allow":
            for kind in (k.strip() for k in value.split(",")):
                if kind in EXIT1:
                    raise Stop(f"{where}: {kind} is a failure (kio exits 1); a policy cannot allow it")
                if kind in RENAMED:
                    allow |= RENAMED[kind]
                elif kind not in EXIT3:
                    raise Stop(f"{where}: unknown kind `{kind}`; one of {', '.join(sorted(EXIT3))}")
                allow.add(kind)
        elif key in ("fuel_growth", "memory_growth"):
            try:
                pct = float(value)
            except ValueError:
                pct = math.nan
            if not math.isfinite(pct):
                raise Stop(f"{where}: {key} wants a percent, got `{value}`")
            if pct < 2:
                raise Stop(f"{where}: {key} below 2: kio lists only tests that moved by more than 2%")
            limits[key] = pct
        elif key in ("approve_by_label", "never_approve"):
            kinds = set()
            for kind in (k for k in re.split(r"[\s,]+", value) if k):
                if kind in EXIT1:
                    raise Stop(f"{where}: {kind} is a failure (kio exits 1); a label cannot approve it")
                if kind not in every | set(RENAMED):
                    raise Stop(f"{where}: unknown kind `{kind}`; one of {', '.join(sorted(every))}")
                kinds |= RENAMED.get(kind, {kind})
            if not kinds:
                raise Stop(f"{where}: {key} names no kind")
            if key == "never_approve":
                never |= kinds
            else:
                label = (label or set()) | kinds
        elif key == "approvers":
            logins = [x for x in re.split(r"[\s,]+", value) if x]
            bad = [x for x in logins if not re.fullmatch(r"[A-Za-z0-9-]{1,39}", x)]
            if bad or not logins:
                raise Stop(f"{where}: approvers wants GitHub logins, got `{clean(value)}`")
            approvers = sorted(set(approvers or []) | {x.lower() for x in logins})
        elif key == "unreviewed_ok":
            globs = [x for x in re.split(r"[\s,]+", value) if x]
            bad = [x for x in globs if not GLOB.fullmatch(x)]
            if bad or not globs:
                raise Stop(f"{where}: unreviewed_ok wants globs of repository paths such as `*.md` or `docs/**`, got `{clean(value)}`")
            ok += [g for g in globs if g not in ok]
        elif key == "envelope":
            if not value:
                raise Stop(f"{where}: envelope wants a grant, such as `--dir data=data:ro`")
        else:
            raise Stop(f"{where}: unknown key `{key}`; one of allow, fuel_growth, memory_growth, approve_by_label, never_approve, approvers, unreviewed_ok, envelope")
    if limits and "tests.removed" in allow:
        # A growth limit covers tests on both sides; a renamed test is removed and added.
        raise Stop(f"policy {path}: a growth limit with `allow = tests.removed` is void (rename a test and it is not compared); drop one")
    if label and label & never:
        raise Stop(f"policy {path}: {', '.join(sorted(label & never))} in both approve_by_label and never_approve; drop one")
    return allow, limits, None, (every if label is None else label) - never, approvers, ok, never, r.stdout


# --- the summary, from the json ---------------------------------------------------------------

def clean(s):
    """One field of the review (it quotes PR code) on one line: newlines escaped, controls,
    zero-width and bidi characters stripped, at most FIELD_CAP characters (`..` at a cut)."""
    s = str(s).replace("\r", "\\r").replace("\n", "\\n").replace("\t", " ")
    s = safe(s)
    return s if len(s) <= FIELD_CAP else s[: FIELD_CAP - 2] + ".."


def safe(s, keep=""):
    """S with each control, format (zero-width, bidi, tag), private, unassigned or surrogate
    character, line or paragraph separator, variation selector or blank filler not in KEEP as `?`,
    and at most 2 combining marks in a row (a longer run: one `?`)."""
    out, marks = [], 0
    for ch in s:
        o, cat = ord(ch), unicodedata.category(ch)
        if ch in keep:
            out.append(ch)
            marks = 0
        elif cat[0] == "C" or cat in ("Zl", "Zp") or o in HIDDEN or 0x180B <= o <= 0x180F or 0xFE00 <= o <= 0xFE0F or 0xE0100 <= o <= 0xE01EF:
            out.append("?")
            marks = 0
        elif cat in ("Mn", "Me"):
            marks += 1
            if marks <= 2:
                out.append(ch)
            elif marks == 3:
                out.append("?")
        else:
            out.append(ch)
            marks = 0
    return "".join(out)


def lines_of(s):
    """A multi-line field, each line cleaned."""
    return [clean(x) for x in str(s).split("\n")]


def at(span):
    if span and span.get("file"):
        return clean(f"{span['file']}:{span.get('line')}:{span.get('col')}")
    return None


def line_at(span):
    """`file:line` of a span, or None."""
    if span and span.get("file"):
        return clean(f"{span['file']}:{span.get('line')}")
    return None


def capped(lines, indent="  "):
    if len(lines) <= LIST_CAP:
        return lines
    return lines[:LIST_CAP] + [f"{indent}.. and {len(lines) - LIST_CAP} more (the page has them all)"]


def pct(old, new):
    if not old:
        return "new"
    v = (new - old) * 100 / old
    r = math.ceil(abs(v) * 100) / 100  # away from zero, as the page rounds
    return f"{'-' if v < 0 else '+'}{r:.2f}%"


def kb(b):
    return f"{int(b) // 1024} KB"


def error_line(e):
    if isinstance(e, dict):
        where = at(e)
        msg = lines_of(e.get("message", ""))
        out = [f"error: {where + ': ' if where else ''}{msg[0]}"] + [f"  {m}" for m in msg[1:]]
        if e.get("hint"):
            out.append(f"  hint: {clean(e['hint'])}")
        return out
    return [f"error: {clean(e)}"]


def authority(d):
    return [x for x, _ in authority_rows(d)]


def authority_rows(d):
    """Authority's lines, each with the number of grants-file lines it shows added. In order: errors,
    the code's grants (with their calls), each file's status and binds line, then the grants
    files' lines: added grants, other added lines, removed lines. Only the code's and status lines
    are under LIST_CAP; a grants file's lines are cut only by the section's budget, and a cut
    added line is counted in Why (summary)."""
    a = d.get("authority") or {}
    errors = []
    for e in (a.get("errors") or []) + (a.get("grant_errors") or []):
        for x in error_line(e):
            if x not in errors:
                errors.append(x)
    code, status, plus, other, minus = [], [], [], [], []
    if a.get("new_entry"):
        code.append("new entry: the base has no file at this path")

    def grant_lines(src, prefix=""):
        lines = []
        gained = {}
        for g in src.get("gained") or []:
            gained.setdefault(g["grant"], []).append(g)
        for g in src.get("grants") or []:
            name = g[2:].split(":", 1)[0]
            rows = gained.get(name, [])
            param = line_at(rows[0].get("param")) if rows else None
            lines.append(prefix + clean(g) + (f" at {param}" if param else ""))
            for x in rows:
                use = x.get("use")
                where = f" at {line_at(use)}: {clean(use.get('text'))}" if line_at(use) else ""
                lines.append(f"{prefix}    {clean(x['method'])} in {clean(', '.join(x['functions']))}{where}")
        if not src.get("grants"):
            lines += [prefix + clean(f) for f in src.get("funcs") or []]
        return lines

    def grants_file(src, p=""):
        """The grants file's change from OLD's and what it binds, of the root or an entry (prefix P)."""
        gf = src.get("grants_file")
        if gf:
            path = f"{p}{clean(gf.get('path'))}"
            diff = gf.get("diff")
            if gf.get("not_compared"):
                status.append(f"{path}: not compared: {clean(gf['not_compared'])}")
            elif isinstance(diff, list):
                groups = {}
                for x in diff:
                    key = (str(x)[:1], flag_of(x)) if flag_of(x) else (None, len(groups))
                    groups.setdefault(key, []).append(x)
                for (sign, flag), xs in groups.items():
                    if sign is None:
                        status.extend(f"{path}: {clean(x)}" for x in xs)
                        continue
                    one = flag in GRANT_FLAGS or flag in SERVER_FLAGS
                    to = plus if sign == "+" and one else other if sign == "+" else minus
                    n = 1 if sign == "+" or flag in LOOSENS else 0  # a line that widens
                    if one or len(xs) <= 2:
                        to.extend((f"{path}: {clean(x)}", n, wideness(x)) for x in xs)
                    else:  # a repeated single-value line: one line with a count
                        to.append((f"{path}: {sign} {clean(flag)} x {len(xs)} lines (first: {clean(xs[0])})", n * len(xs), None))
            else:  # `new file`
                status.append(f"{path}: {clean(diff or 'not compared')}")
        elif src.get("bound") is not None:  # kio gives `null` for a file outside the program's directory
            status.append(f"{p}grants file: not compared with the base (outside the program's directory)")
        if src.get("bound"):
            status.append(f"{p}grants bind main: " + clean(", ".join(src["bound"])))

    code += grant_lines(a) or ([] if errors else ["no change in authority"])
    grants_file(a)
    for e in a.get("entries") or []:
        p = f"{clean(e.get('entry'))}: "
        if e.get("new_entry"):
            code.append(p + "new entry")
        if e.get("test_root"):
            code.append(p + "test root, no main")
        code += grant_lines(e, p)
        grants_file(e, p)
    # Other added and removed lines are few (single-value flags collapse; removals are the base's),
    # so they go before the grant lines, which a pull request can add without bound; those widest
    # first.
    plus.sort(key=lambda r: r[2])
    return [(x, 0) for x in capped(errors + code) + capped(status)] + [r[:2] for r in other + minus + plus]


def wideness(line):
    """A sort key of a `+` grants diff line, the widest first: by flag (WIDE, then other grants,
    then server flags); within a path grant, writable before `:ro`, then fewer path components
    (`/` widest); within `--http`, more hosts first. Ties keep file order (a stable sort)."""
    flag = flag_of(line)
    rank = WIDE.index(flag) if flag in WIDE else len(WIDE) + (flag in SERVER_FLAGS)
    value = str(line).split(" ", 2)[2] if str(line).count(" ") >= 2 else ""
    target = value.split("=", 1)[1] if "=" in value else value
    if flag in ("--dir", "--db", "--kv", "--log"):
        ro = target.endswith(":ro")
        path = target[:-3] if ro else target
        return (rank, ro, len([c for c in path.split("/") if c not in ("", ".")]))
    if flag == "--http":
        return (rank, False, -len(target.split(",")))
    return (rank, False, 0)


def flag_of(line):
    """The flag of a grants diff line (`+ --dir x=y` -> `--dir`), or None."""
    m = re.match(r"[+-] (\S+)", str(line))
    return m.group(1) if m else None


def contracts(d):
    c = d.get("contracts")
    if c is None:
        if (d.get("authority") or {}).get("errors"):
            return ["not run (see Authority)"]
        if not tests_ran(d):  # kio's `null` is also "the tests did not run"
            return ["not run (no test ran)"]
        return ["no contract or invariant on either side"]
    out = []
    shown = set()  # (function, program, what): an obligation a clause and the list both hold
    unclear, unchecked = [], []
    for fn in c.get("functions") or []:
        name = fn["function"]
        for cl in fn.get("clauses") or []:
            if cl.get("status") == "not checked":
                why = f": {clean(cl['why'])}" if cl.get("why") else ""
                unchecked.append(f"not checked: {clean(name)}: {clean(cl['kind'])} {clean(cl['index'])} `{clean(cl['text'])}`{why}")
        for p in [cl.get("proof") for cl in fn.get("clauses") or []] + (fn.get("obligations") or []):
            key = (name, fn.get("program"), (p or {}).get("what"))
            if p and p.get("status") in ("unknown", "contradictory") and key not in shown:
                shown.add(key)
                unclear.append(f"{clean(p['status'])}: {clean(name)}: {clean(p['what'])} at {at(p.get('span'))}: {clean(p.get('reason') or '')}")

    # The functions the page shows `kept:`, with the claims whose callee changed.
    kept = {}
    for k in c.get("kept") or []:
        if k.get("listed") and k.get("callees_changed"):
            row = kept.setdefault((k["function"], k.get("program")), [[], set()])
            row[0].append(k["what"].split(" `")[0])
            row[1].update(k["callees_changed"])
    changes = c.get("proof_changes") or []
    n = d.get("summary") or {}
    counts = clean(f"proved {n.get('proved')}, kept {n.get('kept')}, lost {n.get('lost')}, unknown {n.get('unknown')}, refuted {n.get('refuted')}")
    if n.get("contradictory"):
        counts += clean(f", contradictory {n['contradictory']}")
    if c.get("not_run"):
        out.append(f"proofs not run: {clean(c['not_run'].get('why'))}")
    else:
        out.append(counts)

    for ch in changes:
        if ch["change"] == "refuted":
            values = ", ".join(f"{clean(v['name'])} = {clean(v['value'])}" for v in ch.get("values_ordered") or [])
            out.append(f"refuted: {clean(ch['function'])}: {clean(ch['what'])} at {at(ch.get('span'))}" + (f": {values}" if values else ""))
            if ch.get("replay"):
                out.append("  replay (paste it; `kio test` fails on it):")
                out += [f"    {t}" for t in lines_of(ch["replay"])]
    out += unclear

    for ch in c.get("changes") or []:
        place = clean(f"{ch['loop']}.{ch['index']}" if ch.get("loop") is not None else ch.get("index"))
        kind = clean(ch["kind"])
        if ch["change"] == "added":
            out.append(f"clause added: {clean(ch['function'])}: {kind} {place} `{clean(ch.get('text'))}`")
        elif ch["change"] == "removed":
            out.append(f"clause removed: {clean(ch['function'])}: {kind} {place} `{clean(ch.get('old_text'))}`")
        else:
            out.append(f"clause changed: {clean(ch['function'])}: {kind} {place} `{clean(ch.get('old_text'))}` -> `{clean(ch.get('text'))}`")

    for ch in changes:
        f, kind = clean(ch["function"]), ch["change"]
        # RT2a (H4): a proof resting on a contract with no proof says so.
        rests = "".join(f", rests on `{clean(r.get('name'))}`'s contract ({clean(r.get('status'))})" for r in ch.get("rests_on") or [])
        if kind == "lost":
            out.append(f"lost: {f}: {clean(ch.get('what'))}: {clean(ch.get('reason') or ch.get('status'))}")
        elif kind == "gained":
            out.append(f"newly proved: {f}: {clean(ch.get('what'))}{rests}")
        elif kind == "changed":
            out.append(f"proved again, obligation changed: {f}: {clean(ch.get('what'))}{rests}")
        elif kind == "not_compared":
            out.append(f"not compared: {f}: {clean(ch.get('what'))}: {clean(ch.get('reason') or '')}")
        elif kind == "assumes":
            # An opaque call has no status: none is printed.
            st = f" ({clean(ch['status'])})" if ch.get("status") is not None else ""
            out.append(f"new assumption: {f} assumes `{clean(ch.get('name'))}`'s {clean(ch.get('kind'))}{st}")
        elif kind == "assumes_weaker":
            out.append(f"weaker assumption: {f} assumes `{clean(ch.get('name'))}`'s {clean(ch.get('kind'))}, now {clean(ch.get('status'))}")
        elif kind == "assumes_changed":
            name, under = ch.get("name"), ch.get("touched")
            what = "its body changed" if not under or under == str(name).split("<")[0] else f"`{clean(under)}`, which it uses, changed"
            if ch.get("fn_value"):  # RT3a: both can be passed a function value, so any change counts
                what = f"`{clean(str(name).split('<')[0])}` and `{f}` can be passed a function value: `{clean(under)}` changed"
            out.append(f"rests on changed code: {f} rests on `{clean(name)}`'s contract ({clean(ch.get('status'))}; {what})")
    for (f, _), (whats, callees) in kept.items():
        callees = ", ".join(f"`{x}`" for x in sorted(callees))
        out.append(f"kept: {clean(f)}: {clean(', '.join(whats))} ({clean(callees)} changed, the contract did not)")
    m = c.get("mutants")
    if m and m.get("total"):
        out.append(f"contract mutants: {clean(m['killed'])} of {clean(m['total'])} killed")
    return capped(out + unchecked)


def tests_ran(d):
    """Whether the tests ran on both sides: no setup error and both sides counted."""
    t = d.get("tests")
    n = (d.get("summary") or {}).get("tests") or {}
    return t is not None and not t.get("setup_error") and n.get("old") is not None and n.get("new") is not None


def clause_status(d):
    """(function, "ensures 1") -> the clause's status in NEW."""
    out = {}
    for fn in (d.get("contracts") or {}).get("functions") or []:
        for cl in fn.get("clauses") or []:
            if cl.get("loop") is None:
                out[(fn["function"], f"{cl['kind']} {cl['index']}")] = cl.get("status")
    return out


def tests(d):
    t = d.get("tests")
    if t is None:
        return ["did not run (see Authority)"]
    out = []
    if t.get("setup_error"):
        out += error_line(t["setup_error"])
    n = (d.get("summary") or {}).get("tests") or {}
    def count(side):
        c = n.get(side)
        return f"{c.get('passed')} passed, {c.get('failed')} failed" if c is not None else "did not run"
    out.append(clean(f"old: {count('old')}; new: {count('new')}"))
    for side in (t.get("old") or {}, t.get("new") or {}):
        for e in side.get("errors") or []:
            out += error_line(e)
    for f in t.get("failures") or []:
        e = f.get("error") or {}
        msg = lines_of(e["message"]) if e.get("message") else []
        out.append(f"FAIL {clean(f['name'])}" + (f" at {at(e)}" if at(e) else "") + (f": {msg[0]}" if msg else ""))
        out += [f"  {m}" for m in msg[1:]]
    if t.get("added"):
        out.append("added: " + clean(", ".join(t["added"])))
    if t.get("removed"):
        out.append("removed: " + clean(", ".join(t["removed"])))
    for c in t.get("changed_detail") or []:
        why = ["own text changed"] if c.get("own") else []
        if c.get("reaches"):
            why.append("reaches changed " + ", ".join(c["reaches"]))
        out.append(f"changed: {clean(c['name'])}" + (f" ({clean('; '.join(why))})" if why else ""))
    unreached = [u["function"] for u in t.get("unreached_changed") or []]
    if unreached:
        out.append("changed, reached by no test: " + clean(", ".join(unreached)))
    m = t.get("mutants")
    if m:
        if m.get("error"):
            out += error_line(m["error"])
        rows = m.get("rows") or []
        n = (d.get("summary") or {}).get("mutants") or {}
        out.append(clean(f"mutants: {n.get('killed')} of {n.get('total')} killed (seed {m.get('seed')}; {m.get('drawn')} drawn of {m.get('sites')} sites" + (f", {m['did_not_check']} did not check" if m.get("did_not_check") else "") + ")"))
        survivors = [r for r in rows if not r.get("killed_by")]
        # A mutant of a clause the solver proved or refuted weakens a claim already settled:
        # one line per clause, not a survivor row each.
        settled = clause_status(d)
        by_clause = {}
        for r in survivors:
            st = settled.get((r.get("function"), r.get("clause"))) if r.get("clause") else None
            if st in ("proved", "refuted"):
                by_clause.setdefault((r.get("function"), r.get("clause"), st), []).append(r)
        survivors = [r for r in survivors if not any(r in v for v in by_clause.values())]
        for (f, cl, st), rs in by_clause.items():
            out.append(f"clause mutants: {len(rs)} of {clean(f)} {clean(cl)} not killed (the clause is {st})")
        for r in survivors[:SURVIVORS]:
            src = "written" if r.get("written") else r.get("source", "generated")
            proof = f"; proof: {clean(r['proof'])}" if r.get("proof") else ""
            out.append(f"survived ({clean(src)}): {clean(r.get('file'))}:{clean(r.get('line'))}:{clean(r.get('col'))}: {clean(r.get('function'))}: {clean(r.get('description'))}{proof}")
        if len(survivors) > SURVIVORS:
            out.append(f"  .. and {len(survivors) - SURVIVORS} more survived (the page has them all)")
        for u in m.get("unmutated_changed") or []:
            out.append(f"not mutated: {clean(u['function'])} ({clean(u.get('reason'))})")
    return capped(out)


def resources(d, limits):
    r = d.get("resources")
    if r is None:
        return ["not measured"], []
    if d.get("tests") is not None and not tests_ran(d):
        return ["not measured (no test ran on a side)"], []
    out, over = [], []
    if r.get("failed"):
        out.append(f"{clean(r['failed'])} test(s) failed in new; left out")
    for row in r.get("rows") or []:
        (fo, fn), (mo, mn) = row["fuel"], row["peak_memory"]
        line = f"{clean(row['name'])}: fuel {int(fo)} -> {int(fn)} ({pct(fo, fn)}), peak memory {kb(mo)} -> {kb(mn)} ({pct(mo, mn)})"
        if row.get("unchanged_code"):
            line += "; unchanged code"
        for key, old, new in (("fuel_growth", fo, fn), ("memory_growth", mo, mn)):
            lim = limits.get(key)
            if lim is not None and old and (new - old) * 100 / old > lim:
                line += f"; over the policy's {key} {lim:g}%"
                over.append(f"policy {key} {lim:g}%: {clean(row['name'])} {pct(old, new)}")
        out.append(line)
    if not r.get("rows"):
        out.append("no test changed by more than 2%")
    for a in r.get("added") or []:
        out.append(f"added: {clean(a['name'])}: fuel {clean(a.get('fuel'))}, peak memory {kb(a.get('peak_memory') or 0)}")
    tot = r.get("total")
    if tot:
        (fo, fn), (mo, mn) = tot["fuel"], tot["peak_memory"]
        out.append(f"total over {clean(r.get('tests'))} tests: fuel {int(fo)} -> {int(fn)} ({pct(fo, fn)}), largest peak memory {kb(mo)} -> {kb(mn)}")
    return capped(out), over


def not_checked(d):
    nc = d.get("not_checked") or {}
    out = []
    unseen = (d.get("identity") or {}).get("unseen") or []
    if (d.get("identity") or {}).get("test_grants_same") is False:
        out.append("tests grants files: changed since the base (what the tests may reach)")
    if unseen:
        out.append("files kio did not read: " + ", ".join(clean(u) for u in unseen[:LIST_CAP]) + (f" .. and {len(unseen) - LIST_CAP} more" if len(unseen) > LIST_CAP else ""))
    removed = (d.get("identity") or {}).get("unseen_removed") or []
    if removed:
        out.append("files kio did not read, removed: " + ", ".join(clean(u) for u in removed[:LIST_CAP]) + (f" .. and {len(removed) - LIST_CAP} more" if len(removed) > LIST_CAP else ""))
    for m in nc.get("methods") or []:
        if "grant" in m:
            p = f"{clean(m['entry'])}: " if m.get("entry") else ""
            line = f"{p}{clean(m['grant'])}: {clean(m['type'])} {clean(', '.join(m['methods']))}: {clean(m['what'])}"
            if m.get("changed"):
                line += f" (changed code using it: {clean(', '.join(m['changed']))})"
        elif "leaf" in m:
            # A leaf bound to two or more grants of one type; `function` carries the entry.
            line = f"{clean(m['function'])}: {clean(m['leaf'])} from {clean(', '.join(m['from']))}: {clean(m['what'])}"
            if m.get("changed"):
                line += f" (changed: {clean(', '.join(m['changed']))})"
        else:
            raise Shape(f"a methods row with neither grant nor leaf (keys {clean(', '.join(sorted(m)))})")
        out.append(line)
    for dep in nc.get("deps") or []:
        p = f"{clean(dep['entry'])}: " if dep.get("entry") else ""
        old, new = dep.get("old"), dep.get("new")
        if old and new:
            what = clean(f"changed (sha256:{old[:12]}.. -> sha256:{new[:12]}..)")
        else:
            what = "added" if new else "removed"
        via = f" (via {clean(dep['via'])})" if dep.get("via") else ""
        out.append(f"{p}dependency {clean(dep['name'])}{via} {what}: its code is not shown")
    for f in nc.get("fakes") or []:
        p = f"{clean(f['entry'])}: " if f.get("entry") else ""
        if "path" in f:  # a `{grant, contended}` row is a test store, on the grants line
            out.append(f"{p}{clean(f['grant'])}: Http: tests ran against {clean(f['path'])}, not a server; the real endpoint's answers are untested")
    for f in nc.get("fakes_changed") or []:
        p = f"{clean(f['entry'])}: " if f.get("entry") else ""
        out.append(f"{p}fake {clean(f['path'])} changed (+{clean(f.get('added'))} -{clean(f.get('removed'))} lines)")
    req = d.get("requirements")
    if req and req.get("diff"):
        out.append(f"requirements {clean(req.get('new') or req.get('old'))}: what the change claims")
        out += capped([f"  {clean(x)}" for x in req["diff"][2:]], "    ")
    if nc.get("author"):
        out.append(clean(nc["author"]))
    return capped(out)


# Line 2 of an OK summary whose every line OLD's review also gives (RV6): the PR comment shows it
# on one line. Only review.py writes line 2; text from the review is inside the fence below it.
COLLAPSIBLE = "<!-- kio-review: collapsible -->"


# A test whose fuel or peak memory grew by more than this percent is something to read, with or
# without a policy limit (fuel is deterministic).
GROWTH = 10


def grants_same(a):
    """The root's or an entry's grants file, when one is given, compared with OLD's and unchanged."""
    if a.get("bound") is None and a.get("grants_file") is None:
        return True
    gf = a.get("grants_file")
    return isinstance(gf, dict) and gf.get("diff") == [] and gf.get("not_compared") is None


def grew(old, new):
    return new > old * (1 + GROWTH / 100) if old else new > 0


def collapsible(d):
    """True when nothing in D (an OK review's json) is new to read: Authority and every grants
    file unchanged, no contract, clause or test text change, no test added, removed or failed, none grew more than
    GROWTH% or left changed code unreached or unkilled, no unseen file removed, and every Not checked line standing (OLD's
    review gives it too, per kio's `new` and `unseen_new`). Anything this does not know keeps the
    summary in full."""
    a = d["authority"]
    entries = a.get("entries") or []
    allowed = {"no change in authority"}
    for e in [a] + entries:
        p = "" if e is a else f"{clean(e.get('entry'))}: "
        if e.get("bound"):
            allowed.add(f"{p}grants bind main: " + clean(", ".join(e["bound"])))
        if e is not a and e.get("test_root"):
            allowed.add(f"{p}test root, no main")
    lines = authority(d)
    if a.get("added") or "no change in authority" not in lines or not all(x in allowed for x in lines):
        return False
    if not all(grants_same(x) for x in [a] + entries):
        return False
    c = d.get("contracts")
    if c is not None and (c.get("not_run") or c.get("proof_changes") or c.get("changes")):
        return False
    cm = (c or {}).get("mutants") or {}
    if cm.get("total") and cm.get("killed") != cm.get("total"):
        return False
    t = d.get("tests")
    if t is None or t.get("setup_error") or t.get("failures") or t.get("removed") or t.get("unreached_changed"):
        return False
    # An added test, and what it costs, are lines OLD's review does not give.
    if t.get("added") or (d.get("resources") or {}).get("added"):
        return False
    # Every changed function is one a test reaches or one kio lists unreached; any other (one
    # only a root kio does not walk from runs) keeps the summary in full.
    accounted = {r.get("function") for r in (t.get("reached_changed") or []) + (t.get("unreached_changed") or [])}
    if d.get("changed") and (t.get("reached_changed") is None or any(f.get("function") not in accounted for f in d["changed"])):
        return False
    # A test whose text changed is read like an added one.
    if t.get("changed_detail") or any(side.get("errors") for side in (t.get("old") or {}, t.get("new") or {})):
        return False
    m = t.get("mutants") or {}
    if m.get("error") or m.get("unmutated_changed") or any(not r.get("killed_by") for r in m.get("rows") or []):
        return False
    # A clause no test reaches may be newly so when any code changed: kio does not compare it.
    unreached = any(cl.get("status") == "not checked" for fn in (c or {}).get("functions") or [] for cl in fn.get("clauses") or [])
    if unreached and d.get("changed") != []:
        return False
    for row in (d.get("resources") or {}).get("rows") or []:
        if grew(*row["fuel"]) or grew(*row["peak_memory"]):
            return False
    i = d.get("identity") or {}
    if i.get("unseen_complete") is not True or i.get("unseen_base_complete") is not True:
        return False
    if i.get("unseen_new") != [] or i.get("unseen_removed") != [] or i.get("test_grants_same") is not True:
        return False
    nc = d.get("not_checked") or {}
    if any(r.get("new") is not False or r.get("changed") for r in nc.get("methods") or []):
        return False
    if nc.get("deps") or any("path" in f for f in nc.get("fakes") or []) or nc.get("fakes_changed"):
        return False
    return not (d.get("requirements") or {}).get("diff")


def fence(text):
    """A code fence longer than any backtick run in TEXT, so the text cannot close it."""
    run = max((len(m) for m in re.findall(r"`+", text)), default=0)
    return "`" * max(3, run + 1)


def section(title, lines):
    """TITLE and its lines, each at most LINE_CAP characters, within the section's budget; and how
    many of LINES it shows."""
    out, used = [title], len(title)
    for n, x in enumerate(lines):
        x = f"  {x}"
        if len(x) > LINE_CAP:
            x = x[: LINE_CAP - 2] + ".."
        if used + len(x) + 1 > BUDGET[title]:
            out.append(f"  .. {len(lines) - n} more lines (the page has them all)")
            return out, n
        out.append(x)
        used += len(x) + 1
    return out, len(lines)


def footer(d, artifact):
    i = d.get("identity") or {}
    solver = (i.get("solver") or {}).get("version")
    if d.get("contracts") is None and not (d.get("authority") or {}).get("errors"):
        solver = ", no contracts" if tests_ran(d) else ", contracts not run"
    else:
        solver = f", z3 {clean(solver)}" if solver else ", no solver"
    return f"kio {clean(i.get('kio'))} ({clean(i.get('commit'))}){solver}; the full page and json are in the {clean(artifact)} artifact"


def summary(verdict, why, d, limits, artifact="kio-review", links_removed=(), subs=()):
    """LINKS_REMOVED: the base's symlinks under the directory that NEW removed (write_old). SUBS:
    the submodule entries under it on either side (gitlinks)."""
    try:
        mark = verdict == "OK" and not why and not links_removed and not subs and d is not None and part("collapsible", collapsible, d)
    except Shape:  # a shape it does not know: in full
        mark = False
    body = []
    if d is not None:
        rows = part("Authority", authority_rows, d)
        auth, shown = section("Authority", [x for x, _ in rows])
        cut = sum(n for _, n in rows[shown:])
        if cut:
            why = why + [f"Authority cut: {cut} widening grants-file line{'s' if cut > 1 else ''} not shown (the page has them all)"]
        res, _ = part("Resources", resources, d, limits)
        body = auth
        for title, lines in (
            ("Contracts", part("Contracts", contracts, d)),
            ("Tests", part("Tests", tests, d)),
            ("Resources", res),
            ("Not checked", part("Not checked", not_checked, d)
             + (["symlinks kio did not read, removed: " + ", ".join(clean(x) for x in links_removed)] if links_removed else [])
             + (["submodules kio cannot read: " + ", ".join(clean(x) for x in subs)] if subs else [])),
        ):
            body += section(title, lines)[0]
        body.append(part("identity", footer, d, artifact))
    body = (section("Why", [clean(w) for w in why])[0] if why else []) + body
    text = "\n".join(body)
    f = fence(text)
    head = f"### Kio review: {verdict}\n" + (COLLAPSIBLE + "\n" if mark else "")
    return f"{head}\n{f}text\n{text}\n{f}\n"


def grant_line(d, kind, what):
    """For a `grants_widened` reason, a line under it naming the widest grant line the file adds
    (WIDE's order, then the file's) and how many it adds, unless the reason's line is the only one:
    kio names the file's first added line, which may be a limit or a narrow grant. On a line of its
    own, so a long reason cannot cut it."""
    if kind != "authority.grants_widened" or not isinstance(what, str):
        return []
    a = d.get("authority") or {}
    for p, e in [("", a)] + [(f"{x.get('entry')}: ", x) for x in a.get("entries") or []]:
        gf = e.get("grants_file") or {}
        head = f"{p}{gf.get('path')}: "
        diff = gf.get("diff")
        if not gf or not isinstance(diff, list) or not what.startswith(head):
            continue
        added = [x for x in diff if str(x).startswith("+ ") and flag_of(x) in GRANT_FLAGS]
        if not added or added == [what[len(head):]]:
            return []
        best = min(added, key=wideness)
        return [f"  grant line: {clean(best)} ({len(added)} added grant line{'s' if len(added) > 1 else ''})"]
    return []


def verdict(d, code, allow, limits):
    """(verdict, why lines, ok, failing), FAILING the (kind, what, inside) of each reason that fails,
    INSIDE the envelope lines kio says cover it (RV8c), else None."""
    if code not in (0, 1, 3):
        raise Stop(f"kio review exited {code}: not an exit code a review gives (0, 1 or 3)")
    reasons = (d.get("exit") or {}).get("reasons")
    if not isinstance(reasons, list) or (code == 0) != (not reasons):
        raise Stop(f"kio review exited {code} but its json gives {len(reasons or [])} reasons")
    why, failing = [], []
    for r in reasons:
        kind = f"{r.get('section')}.{r.get('kind')}"
        tag = "allowed by policy" if kind in allow and code != 1 else "fails"
        why.append(f"{tag}: {clean(kind)}: {clean(r.get('what'))}")
        why += grant_line(d, kind, r.get("what"))
        if tag == "fails":
            failing.append((kind, str(r.get("what")), envelope_lines(r.get("inside_envelope"))))
    _, over = resources(d, limits)
    why += [f"fails: {o}" for o in over]
    failing += [(f"resources.{o.split()[1]}", o, None) for o in over]
    if code == 1:
        return "FAILED", why, False, failing
    if failing:
        return "REVIEW REQUIRED", why, False, failing
    return "OK", why, True, failing


def envelope_lines(v):
    """A reason's `inside_envelope` (RV8c): its line numbers, or None for null, absent or any
    other shape."""
    ok = isinstance(v, list) and v and all(type(n) is int and n > 0 for n in v)
    return sorted(set(v)) if ok else None


def approval_items(failing, label, never):
    """verdict.json's items (RV8b): one per grant name, so a grant added in code and the grants-file
    line granting it are one item, keyed `grant NAME` (after an entry's prefix); any other reason is
    an item of its own. Approvable when a label may approve every kind in it (LABEL). Inside the
    envelope (RV8c, `inside_envelope`: the policy lines) only when every reason in it is and no kind
    in it is in NEVER."""
    items = {}
    for kind, what, inside in failing:
        key = f"{kind}: {what}"
        if kind == "authority.added":
            m = re.match(r"(.*?)\+ ([A-Za-z_][A-Za-z0-9_]*): ", what)
            key = f"{m.group(1)}grant {m.group(2)}" if m else key
        elif kind == "authority.grants_widened":
            m = re.match(r"(.*?)\S+: \+ (--[a-z-]+) ([A-Za-z_][A-Za-z0-9_]*)(=| |$)", what)
            key = f"{m.group(1)}grant {m.group(3)}" if m and m.group(2) in GRANT_FLAGS else key
        it = items.setdefault(clean(key), {"kind": [], "what": [], "approvable": True, "inside": set()})
        it["kind"].append(kind)
        it["what"].append(clean(what))
        it["approvable"] = it["approvable"] and kind in label
        ok = it["inside"] is not None and inside and kind not in never
        it["inside"] = it["inside"] | set(inside) if ok else None
    return [{"key": k, "kind": ", ".join(x["kind"]), "what": "; ".join(x["what"]), "approvable": x["approvable"],
             "inside_envelope": sorted(x["inside"]) if x["inside"] else None}
            for k, x in items.items()]


def policy_lines(ns):
    """`policy line 3` or `policy lines 3, 5`."""
    return f"policy line{'s' if len(ns) > 1 else ''} {', '.join(map(str, ns))}"


def link_in(path):
    """The first prefix of the repository path PATH that is a symlink, or None."""
    parts = [x for x in path.split("/") if x not in ("", ".")]
    for i in range(1, len(parts) + 1):
        if os.path.islink("/".join(parts[:i])):
            return "/".join(parts[:i])
    return None


def workdir(wd):
    """The working-directory input as a repository path ('' for the root): relative, no `..`,
    a directory inside the checkout, through no symlink (RT3b: the directory reviewed is the one named)."""
    if wd in ("", "."):
        return ""
    if wd.startswith("/") or ".." in wd.split("/") or safe_rel(wd) is None:
        raise Stop(f"working-directory `{clean(wd)}`: want a path relative to the repository root, without `..`")
    root = os.path.realpath(".")
    real = os.path.realpath(wd)
    if not os.path.isdir(wd) or not real.startswith(root + os.sep):
        raise Stop(f"working-directory `{clean(wd)}`: not a directory inside the checkout")
    link = link_in(wd)
    if link:
        raise Stop(f"working-directory `{clean(wd)}`: `{clean(link)}` is a symlink; name the directory itself")
    return posixpath.normpath(wd)


def main():
    env = os.environ
    # A path to kio or z3 made absolute before the chdir below, so a file in the pull request's
    # working-directory cannot stand in for them; a bare name is looked up on PATH.
    kio, program = env["RV_KIO"], env["RV_PROGRAM"]
    kio = os.path.abspath(kio) if "/" in kio else kio
    solver = env.get("RV_SOLVER", "")
    solver = os.path.abspath(solver) if "/" in solver else solver
    out_dir = os.path.abspath(env["RV_OUT"])
    shutil.rmtree(out_dir, ignore_errors=True)
    os.makedirs(out_dir)
    if git("rev-parse", "--show-prefix").strip():
        raise Stop("run from the repository's root: `working-directory`, `policy` and OLD's paths are relative to it")
    wd = workdir(env.get("RV_WORKDIR", ""))
    if not program or safe_rel(program) != program or not os.path.isfile(os.path.join(wd, program)):
        where = f"working-directory {wd}" if wd else "the repository root"
        raise Stop(f"program `{clean(program)}`: not a file under the checkout (a path relative to {where})")
    repo_program = posixpath.join(wd, program)
    link = link_in(posixpath.dirname(repo_program))
    if link:
        raise Stop(f"program `{clean(program)}`: its directory goes through a symlink, `{clean(link)}`; name the directory itself")
    if env.get("RV_GRANT_ARGS") and not env.get("RV_GRANTS"):
        raise Stop("grant-args: set grants too (they follow --grants)")
    if not env.get("RV_BASE"):
        raise Stop("base-ref is empty: outside a pull request, set it to the revision to compare against")
    base = resolve_base(env["RV_BASE"])
    mode = env.get("RV_REVIEW_REQUIRED") or "fail"
    if mode not in ("fail", "pass"):
        raise Stop(f"review-required `{clean(mode)}`: want fail or pass")
    allow, limits, note, label, approvers, ok_globs, never, policy = read_policy(env.get("RV_POLICY", ""), base)
    head = git("rev-parse", "--verify", "HEAD^{commit}").strip()
    # RT2c: what this job reviews, for the workflows' check that every changed file has a job: the
    # program's directory, which kio walks for unseen files, as given (no symlink on it; "" the root).
    root = os.path.realpath(".")
    covered = posixpath.normpath(posixpath.dirname(repo_program) or ".")
    covered = "" if covered == "." else covered
    old_root = os.path.join(out_dir, "base")
    links = write_old(base, repo_program, old_root)
    # Removed: no symlink or file at its place now (an empty directory a submodule leaves, R13).
    links_removed = [x for x in links if not (os.path.islink(x) or os.path.isfile(x))]
    # The directory's tree as git holds it.
    old_subs, new_subs = gitlinks(base, covered), gitlinks("HEAD", covered)
    subs = sorted({x for x, _ in old_subs + new_subs})
    subs_new = [x for x, sha in new_subs if (x, sha) not in old_subs]

    # kio runs from the working directory, so grants files' paths resolve as in a local run.
    if wd:
        os.chdir(wd)
    argv = [kio, "review", program, "--base", os.path.join(old_root, repo_program)]
    if env.get("RV_GRANTS"):
        argv += ["--grants", env["RV_GRANTS"]] + shlex.split(env.get("RV_GRANT_ARGS", ""))
    if env.get("RV_TESTS"):
        argv += ["--test-grants", env["RV_TESTS"]]
    if solver:
        argv += ["--solver", solver]
    if policy is not None:
        # RV8c: kio decides which reasons the base's envelope covers.
        envelope = os.path.join(out_dir, "policy-base")
        with open(envelope, "wb") as f:
            f.write(policy)
        argv += ["--envelope", envelope]
    argv += shlex.split(env.get("RV_ARGS", ""))

    # One run: the json on stdout, the page to review.txt (RV3).
    argv += ["--json-and-page", os.path.join(out_dir, "review.txt")]
    print("+ " + " ".join(shlex.quote(a) for a in argv), file=sys.stderr)
    r = subprocess.run(argv, capture_output=True)
    with open(os.path.join(out_dir, "review.json"), "wb") as f:
        f.write(r.stdout)
    sys.stderr.write(r.stderr.decode(errors="replace"))

    try:
        d = json.loads(r.stdout)
    except ValueError:
        d = None
    if not isinstance(d, dict):
        raise Stop(f"kio review exited {r.returncode} without parsable json")
    if r.returncode == 2 or "exit" not in d:
        lines = part("errors", lambda: [x for e in d.get("errors") or [] for x in error_line(e)])
        raise Stop(f"kio review exited {r.returncode}: it could not review the change", lines)
    code = part("exit", lambda: d["exit"].get("code"))
    if code != r.returncode:
        raise Stop(f"kio review exited {r.returncode} but its json says {clean(code)}")
    # Written only once kio has reviewed: a job that stopped earlier covers nothing.
    cover = {"head_sha": head, "base_sha": base, "working_directory": covered,
             "files": part("identity", outside_files, d, covered, root),
             "unreviewed_ok": ok_globs, "approvable": UNREVIEWED in label}
    with open(os.path.join(out_dir, "coverage.json"), "w", encoding="utf-8") as f:
        json.dump(cover, f)
    v, why, ok, failing = part("exit.reasons", verdict, d, r.returncode, allow, limits)
    code = r.returncode
    # A submodule entry new or changed under the directory is authority kio never read (R13).
    kind = "authority.unreviewed_authority"
    for x in subs_new:
        what = f"{clean(x)}: a submodule, new or changed, that kio cannot read; commit the files themselves"
        tag = "allowed by policy" if kind in allow else "fails"
        why.append(f"{tag}: {kind}: {what}")
        if tag == "fails":
            failing.append((kind, what, None))
            if v == "OK":
                v, ok, code = "REVIEW REQUIRED", False, 3
    # RV8c: kio-review-status.yml approves an item inside the envelope without a label.
    items = approval_items(failing, label, never) if v == "REVIEW REQUIRED" and mode == "pass" else []
    why += [f"approved: inside the envelope ({policy_lines(i['inside_envelope'])}): {i['key']}" for i in items if i["inside_envelope"]]
    if note:
        why.append(note)
    finish(out_dir, summary(v, why, d, limits, env.get("RV_ARTIFACT") or "kio-review", links_removed, subs), v, code)
    if mode == "fail":
        return 0 if ok else 1
    # RV8b: kio-review-status.yml decides a REVIEW REQUIRED. It uses this file only when head_sha
    # and base_sha are the pull request's, as the API gives them.
    word = {"OK": "ok", "REVIEW REQUIRED": "review_required", "FAILED": "failed"}[v]
    with open(os.path.join(out_dir, "verdict.json"), "w", encoding="utf-8") as f:
        json.dump({"verdict": word, "head_sha": head, "base_sha": base, "items": items, "approvers": approvers}, f)
    return 1 if v == "FAILED" else 0


def outside_files(d, top, root):
    """The repository paths (symlinks resolved, from ROOT, the checkout's real path) of NEW's files
    kio read outside TOP, the program's directory (a dependency, a grants file at the job's root),
    run from the working directory: the review shows each, or names it not compared. At most 500,
    sorted; the rest are not covered."""
    i = d.get("identity") or {}
    rows = list(i.get("new") or []) + list((i.get("kio_deps") or {}).get("new") or [])
    for k in ("grants", "test_grants", "entry_grants", "entry_test_grants", "test_fakes"):
        x = i.get(k)
        rows += x if isinstance(x, list) else [x] if x else []
    out = set()
    for r in rows:
        p = r.get("path") if isinstance(r, dict) else None
        if not isinstance(p, str) or p.startswith("/"):
            continue
        p = os.path.relpath(os.path.realpath(p), root)
        if safe_rel(p) == p and top and not p.startswith(top + "/"):
            out.add(p)
    return sorted(out)[:500]


def finish(out_dir, text, v, code):
    with open(os.path.join(out_dir, "summary.md"), "w", encoding="utf-8") as f:
        f.write(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a") as f:
            f.write(f"verdict={v}\nexit-code={code}\n")
    sys.stdout.write(text)


if __name__ == "__main__":
    out_dir = os.path.abspath(os.environ.get("RV_OUT") or ".")  # before main's chdir
    try:
        sys.exit(main())
    except Exception as e:  # fail closed, with a summary, never a traceback
        if isinstance(e, Stop):
            msg, detail = e.args[0], (e.args[1] if len(e.args) > 1 else [])
        elif isinstance(e, Shape):
            msg, detail = f"kio review's json has a shape this action does not read: {e}", []
        else:
            msg, detail = f"review.py stopped: {type(e).__name__}: {e}", []
        msg = clean(msg)
        print(f"::error::kio review: {msg}", file=sys.stderr)
        if os.environ.get("RV_OUT") and os.path.isdir(out_dir):
            finish(out_dir, summary("FAILED", [msg] + detail, None, {}), "FAILED", 2)
        sys.exit(1)
