#!/usr/bin/env python3
"""Print a release's notes: the annotated tag's message, then docs/upgrading.md's section (REL9).

    python3 tools/release-notes.py vX.Y.Z [--repo OWNER/NAME] [--upgrading FILE] [--message-file FILE]
    python3 tools/release-notes.py --latest vX.Y.Z    # `true` when no v* tag is higher, else `false`
    python3 tools/release-notes.py --self-test

Exit 1, naming why, on a lightweight or missing tag, a missing or empty section, or a
tools/upgrading-check.py failure. The section's relative links point at the tag's docs/.
--message-file stands in for the tag's message (release.yml's dry run: the tags up to v0.1.31
carry only their name).
"""
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
RELATIVE = re.compile(r"\]\((?!https?:|mailto:)([^)\s]+)\)")


def git(*args):
    return subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True).stdout


def tag_message(tag, ref_line):
    """ref_line: `git for-each-ref` of refs/tags/TAG as `TYPE\\0CONTENTS\\0SIGNATURE`."""
    if not ref_line:
        return None, f"no tag `{tag}`"
    kind, contents, signature = ref_line.split("\0", 2)
    if kind != "tag":
        return None, f"`{tag}` is a lightweight tag\n  hint: `git tag -d {tag}`, then `git tag -a {tag} -F notes.md`"
    if signature and contents.endswith(signature):
        contents = contents[: -len(signature)]
    lines = contents.strip().split("\n")
    if lines[0].strip() == tag:  # a `-m vX.Y.Z` subject: the title already says it
        lines = lines[1:]
    message = "\n".join(lines).strip()
    if not message:
        return None, f"`{tag}`'s message is empty\n  hint: the headline and changes, `git tag -a {tag} -F notes.md`"
    return message, None


def section(text, version):
    """The lines under `## VERSION` up to the next `## `, blank edges stripped; None when absent."""
    out = None
    for line in text.split("\n"):
        if line.startswith("## "):
            if out is not None:
                break
            if line[3:].strip() == version:
                out = []
        elif out is not None:
            out.append(line)
    return None if out is None else "\n".join(out).strip()


def absolute_links(body, base):
    """`](guide.md#x)` to `](BASE/guide.md#x)`, `](#x)` to `](BASE/upgrading.md#x)`."""
    return RELATIVE.sub(lambda m: "](" + base + ("upgrading.md" if m.group(1).startswith("#") else "") + m.group(1) + ")", body)


def notes(tag, message, body, repo):
    version = tag[1:]
    base = f"https://github.com/{repo}/blob/{tag}/docs/"
    anchor = re.sub(r"[^a-z0-9 -]", "", version.lower()).replace(" ", "-")
    return (f"{message}\n\n**Upgrading** (details and greps: [docs/upgrading.md, {version}]"
            f"({base}upgrading.md#{anchor})):\n\n{absolute_links(body, base)}\n")


def is_latest(tag, tags):
    key = lambda t: tuple(int(x) for x in TAG.match(t).groups())
    return all(key(t) <= key(tag) for t in tags if TAG.match(t))


def build(tag, repo, upgrading, message_file=None):
    if not TAG.match(tag):
        return None, f"`{tag}` is not a release tag\n  hint: vX.Y.Z"
    check = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "upgrading-check.py"), upgrading],
                           capture_output=True, text=True)
    if check.returncode != 0:
        return None, f"tools/upgrading-check.py failed:\n{check.stderr.strip()}"
    if message_file:
        with open(message_file, encoding="utf-8") as f:
            message, err = tag_message(tag, "tag\0" + f.read() + "\0")
    else:
        message, err = tag_message(tag, git("for-each-ref", f"refs/tags/{tag}",
                                            "--format=%(objecttype)%00%(contents)%00%(contents:signature)").rstrip("\n"))
    if err:
        return None, err
    with open(upgrading, encoding="utf-8") as f:
        body = section(f.read(), tag[1:])
    if not body:
        what = "is empty" if body == "" else "is missing"
        return None, (f"{os.path.relpath(upgrading, ROOT)}'s `## {tag[1:]}` section {what}\n"
                      f"  hint: rename `## Unreleased` to `## {tag[1:]}` in the release commit")
    return notes(tag, message, body, repo), None


def self_test():
    cases = []
    sig = "-----BEGIN PGP SIGNATURE-----\nx\n-----END PGP SIGNATURE-----\n"
    cases.append(("annotated", tag_message("v1.2.3", "tag\0Head.\n\n- a\n\0"), ("Head.\n\n- a", None)))
    cases.append(("subject is the tag", tag_message("v1.2.3", "tag\0v1.2.3\n\nHead.\n\0")[0], "Head."))
    cases.append(("signature dropped", tag_message("v1.2.3", f"tag\0Head.\n{sig}\0{sig}")[0], "Head."))
    cases.append(("lightweight", "lightweight" in tag_message("v1.2.3", "commit\0subj\n\0")[1], True))
    cases.append(("missing tag", tag_message("v1.2.3", "")[1], "no tag `v1.2.3`"))
    cases.append(("empty message", "empty" in tag_message("v1.2.3", "tag\0v1.2.3\n\0")[1], True))
    doc = "# Upgrading\n\n## Unreleased\n\n- u\n\n## 1.2.3\n\n- a [g](guide.md#x)\n\nNone breaking.\n\n## 1.2.2\n\n- b\n"
    cases.append(("section", section(doc, "1.2.3"), "- a [g](guide.md#x)\n\nNone breaking."))
    cases.append(("last section", section(doc, "1.2.2"), "- b"))
    cases.append(("no section", section(doc, "1.2.4"), None))
    cases.append(("no prefix match", section("## 1.2.30\n\nx\n", "1.2.3"), None))
    base = "https://github.com/o/r/blob/v1/docs/"
    cases.append(("links", absolute_links("[g](guide.md#x) [a](#y) [w](https://e.org/a.md)", base),
                  f"[g]({base}guide.md#x) [a]({base}upgrading.md#y) [w](https://e.org/a.md)"))
    want = ("Head.\n\n**Upgrading** (details and greps: [docs/upgrading.md, 1.2.3]"
            "(https://github.com/o/r/blob/v1.2.3/docs/upgrading.md#123)):\n\n- b\n")
    cases.append(("notes", notes("v1.2.3", "Head.", "- b", "o/r"), want))
    tags = ["v0.1.9", "v0.1.31", "v0.2.0-rc1", "v0.1.30", "nightly"]
    cases.append(("latest", is_latest("v0.1.32", tags), True))
    cases.append(("not latest", is_latest("v0.1.30", tags), False))
    cases.append(("numeric order", is_latest("v0.1.10", ["v0.1.9"]), True))
    cases.append(("bad tag", "not a release tag" in build("0.1.32", "o/r", "")[1], True))
    failed = [(n, got, want) for n, got, want in cases if got != want]
    for n, got, want in failed:
        print(f"FAIL {n}: got {got!r}, want {want!r}", file=sys.stderr)
    print(f"{len(cases) - len(failed)} of {len(cases)} passed")
    return 1 if failed else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if len(argv) == 2 and argv[0] == "--latest":
        print("true" if is_latest(argv[1], git("tag", "--list", "v*").split()) else "false")
        return 0
    if not argv or argv[0].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    tag, rest = argv[0], argv[1:]
    opts = dict(zip(rest[::2], rest[1::2]))
    repo = opts.get("--repo") or os.environ.get("GITHUB_REPOSITORY", "danglangs/kiolang")
    text, err = build(tag, repo, opts.get("--upgrading") or os.path.join(ROOT, "docs", "upgrading.md"),
                      opts.get("--message-file"))
    if err:
        print(f"release-notes: {err}", file=sys.stderr)
        return 1
    sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
