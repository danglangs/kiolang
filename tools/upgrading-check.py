#!/usr/bin/env python3
"""Lint docs/upgrading.md's release sections and print breaks per surface (REL3).

From the Unreleased section on, each break is one line `Breaking [SURFACE] ..`; a released
section from 0.1.32 on has those lines or `None breaking.`. Sections 0.1.6-0.1.31 predate the
tags: their counts are HISTORY (release-line.md section 1). Exit 1 on a malformed section.

    python3 tools/upgrading-check.py [FILE]     # default docs/upgrading.md
    python3 tools/upgrading-check.py --self-test
"""
import os
import re
import sys

SURFACES = ["lang", "caps", "cli", "exit", "json", "audit", "libs"]
# Text pages and messages: counted as breaks before the promise, a `Scripts:` note since.
HISTORY_ONLY = ["text"]
HINT = "hint: start each break on its own line as `Breaking [SURFACE] ..`, SURFACE one of " + ", ".join(
    SURFACES) + "; a text page or message change goes on a `Scripts:` line; a section with no break says `None breaking.`"

# Breaks per surface of 0.1.6-0.1.31, one per cause (release-line.md section 1).
HISTORY = {
    "0.1.6": {"caps": 2},
    "0.1.7": {"exit": 1},
    "0.1.8": {},
    "0.1.9": {"lang": 1},
    "0.1.10": {"text": 1},
    "0.1.11": {},
    "0.1.12": {"lang": 1, "exit": 1},
    "0.1.13": {},
    "0.1.14": {"lang": 2, "caps": 1, "text": 1},
    "0.1.15": {"lang": 2, "libs": 1},
    "0.1.16": {},
    "0.1.17": {},
    "0.1.18": {"lang": 1, "libs": 2},
    "0.1.19": {"libs": 1},
    "0.1.20": {"caps": 1, "text": 3},
    "0.1.21": {"caps": 1, "audit": 1},
    "0.1.22": {"caps": 1},
    "0.1.23": {},
    "0.1.24": {"libs": 1},
    "0.1.25": {},
    "0.1.26": {"libs": 2},
    "0.1.27": {"libs": 2},
    "0.1.28": {"libs": 2},
    "0.1.29": {"json": 1, "libs": 1},
    "0.1.30": {"lang": 1, "exit": 1, "text": 3, "json": 2, "audit": 2, "libs": 1},
    "0.1.31": {"exit": 1, "text": 2, "json": 2, "libs": 2},
}

PREAMBLE = {"What kio promises"}  # headings allowed before the first release section
VERSION = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
TAGGED = re.compile(r"^Breaking \[([a-z]+)\] ")


def vkey(v):
    return tuple(int(x) for x in VERSION.match(v).groups())


def check(text):
    """Returns (sections, errors): sections [(name, {surface: n})] in file order."""
    errors = []
    sections = []  # [name, start line, [(line no, line)]]
    for no, line in enumerate(text.split("\n"), 1):
        if line.startswith("## ") and not sections and line[3:] in PREAMBLE:
            continue
        if line.startswith("## "):
            sections.append([line[3:], no, []])
        elif line.startswith("#") and sections and not line.startswith("###"):
            errors.append((no, f"`{line}` is not a release heading", "hint: `## X.Y.Z` or `## Unreleased`"))
        elif sections:
            sections[-1][2].append((no, line))
    out = []
    prev = None
    seen = set()
    for i, (name, start, lines) in enumerate(sections):
        if name == "Unreleased":
            if i != 0:
                errors.append((start, "`## Unreleased` is not the first section", "hint: newest first"))
        elif not VERSION.match(name):
            errors.append((start, f"`## {name}` is not a release heading", "hint: `## X.Y.Z` or `## Unreleased`"))
            continue
        else:
            if name in seen:
                errors.append((start, f"`## {name}` appears twice", "hint: one section a release"))
            elif prev and vkey(name) >= vkey(prev):
                errors.append((start, f"`## {name}` follows `## {prev}`", "hint: sections run newest first"))
            seen.add(name)
            prev = name
        if name in HISTORY:
            # Untagged history: the counts are HISTORY's; the text only has to agree on zero.
            none = any(l.strip() == "None breaking." for _, l in lines)
            if none != (not HISTORY[name]):
                errors.append((start, f"`## {name}`'s `None breaking.` disagrees with HISTORY in tools/upgrading-check.py",
                               "hint: correct the map or the section"))
            out.append((name, dict(HISTORY[name])))
            continue
        counts = {}
        none = None
        for no, l in lines:
            if l.strip() == "None breaking.":
                none = no
                continue
            if "Breaking" not in l:
                continue
            m = TAGGED.match(l)
            if not m:
                errors.append((no, "a Breaking line without a surface tag", HINT))
            elif m.group(1) not in SURFACES:
                errors.append((no, f"unknown surface `{m.group(1)}`", HINT))
            else:
                counts[m.group(1)] = counts.get(m.group(1), 0) + 1
        if none and counts:
            errors.append((none, f"`## {name}` says `None breaking.` and has Breaking lines", HINT))
        if name != "Unreleased" and not none and not any("Breaking" in l for _, l in lines):
            errors.append((start, f"`## {name}` has neither Breaking lines nor `None breaking.`", HINT))
        out.append((name, counts))
    missing = sorted(set(HISTORY) - seen, key=vkey)
    if missing:
        errors.append((1, "no section for " + ", ".join(missing), "hint: HISTORY names releases the file must keep"))
    return out, errors


def table(sections):
    releases = [(n, c) for n, c in sections if n != "Unreleased"]
    rows = [["Surface", "Breaks", "Releases"]]
    for s in SURFACES[:4] + HISTORY_ONLY + SURFACES[4:]:
        where = []
        for n, c in reversed(sections):
            k = c.get(s, 0)
            if k:
                where.append(n + (f" ({k})" if k > 1 else ""))
        label = s + (" (0.1.x only; now Scripts:)" if s in HISTORY_ONLY else "")
        rows.append([label, str(sum(c.get(s, 0) for _, c in sections)), ", ".join(where)])
    total = sum(sum(c.values()) for _, c in sections)
    broke = sum(1 for _, c in releases if c)
    unrel = sum(sum(c.values()) for n, c in sections if n == "Unreleased")
    quiet = [n for n, c in reversed(releases) if not c]
    rows.append(["all", str(total), f"{broke} of {len(releases)} releases ({releases[-1][0]}-{releases[0][0]})"
                 + (f", plus {unrel} Unreleased" if unrel else "") + "; none in " + ", ".join(quiet)])
    w = [max(len(r[i]) for r in rows) for i in range(2)]
    return "\n".join(f"{r[0]:<{w[0]}}  {r[1]:>{w[1]}}  {r[2]}" for r in rows)


def run(path):
    with open(path, encoding="utf-8") as f:
        sections, errors = check(f.read())
    for no, msg, hint in errors:
        print(f"{path}:{no}: {msg}\n  {hint}", file=sys.stderr)
    if errors:
        return 1
    print(table(sections))
    return 0


def self_test(path):
    with open(path, encoding="utf-8") as f:
        real = f.read()
    head, rest = real.split("\n## Unreleased\n", 1)
    rest = rest.split("\n## ", 1)[1]

    def with_new(section):
        return head + "\n## Unreleased\n\n" + section + "\n## " + rest

    # Planted sections use the version after the newest real one, so the test never ages out.
    newest = re.search(r"^(\d+)\.(\d+)\.(\d+)$", rest.split("\n", 1)[0])
    v = f"{newest[1]}.{newest[2]}.{int(newest[3]) + 1}"

    cases = [
        ("tagged", f"## {v}\n\n- a change.\n\nBreaking [json] for a script matching `x`.\n", None),
        ("none", f"## {v}\n\n- a change.\n\nNone breaking.\n", None),
        ("untagged", f"## {v}\n\n- a change.\n\nBreaking for a script matching `x`.\n", "without a surface tag"),
        ("inline", f"## {v}\n\n- a change. Breaking for a script.\n\nNone breaking.\n", "without a surface tag"),
        ("unknown tag", f"## {v}\n\nBreaking [text] for a page line.\n", "unknown surface `text`"),
        ("neither", f"## {v}\n\n- a change.\n", "neither Breaking lines nor"),
        ("both", f"## {v}\n\nBreaking [cli] x.\n\nNone breaking.\n", "and has Breaking lines"),
        ("bad heading", f"## v{v}\n\nNone breaking.\n", "is not a release heading"),
        ("order", "## 0.1.30\n\nNone breaking.\n", "` follows `## 0.1.30`"),
    ]
    planted = real[:real.index("## Unreleased")].count("\n") + 1
    failed = 0
    for name, section, want in cases:
        sections, errors = check(with_new(section))
        msgs = [m for _, m, _ in errors]
        ok = (not errors) if want is None else any(want in m for m in msgs)
        if want is not None and ok:
            # The line number points into the planted section; a tag error names the tags.
            no, msg, hint = next(e for e in errors if want in e[1])
            ok = no > planted and ("Breaking" not in section or "lang, caps" in hint)
        if not ok:
            failed += 1
            print(f"FAIL {name}: {errors}", file=sys.stderr)
    base = table(check(real)[0])
    had, of = map(int, re.search(r"(\d+) of (\d+) releases", base).groups())
    sections, _ = check(with_new(f"## {v}\n\nBreaking [cli] x.\n\nBreaking [cli] y.\n"))
    t = table(sections)
    if not re.search(rf"^cli +\d+  .*{re.escape(v)} \(2\)$", t, re.M) or f"{had + 1} of {of + 1} releases" not in t:
        failed += 1
        print("FAIL counts:\n" + t, file=sys.stderr)
    print(f"{len(cases) + 1 - failed} of {len(cases) + 1} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    default = os.path.join(root, "docs", "upgrading.md")
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test(default))
    sys.exit(run(sys.argv[1] if len(sys.argv) > 1 else default))
