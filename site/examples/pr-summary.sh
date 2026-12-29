#!/bin/sh
# The job summary the GitHub Action (action.yml) writes for the change in DIR (old/ to new/):
# a scratch git repository with OLD as the base commit and NEW as the head, then review.py as
# action.yml runs it. usage: KIO=path/to/kio pr-summary.sh DIR PROGRAM
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$here/$1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git init -q -b main "$work/repo"
cd "$work/repo"
cp -R "$src/old/." .
git add -A && git -c user.name=x -c user.email=x@example.invalid commit -qm base && git branch base
git rm -rq . && cp -R "$src/new/." .
git add -A && git -c user.name=x -c user.email=x@example.invalid commit -qm head
code=0
RV_KIO=${KIO:-kio} RV_PROGRAM=$2 RV_BASE=base RV_OUT=$work/out RV_SOLVER=$(command -v z3 || true) \
    python3 -I "$here/../../tools/review-action/review.py" 2>/dev/null >"$work/summary.md" || code=$?
# Shown as GitHub renders the markdown: the heading, then the code block's lines without the fences.
grep -v -e '^```' -e '^$' "$work/summary.md"
exit $code
