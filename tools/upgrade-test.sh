#!/usr/bin/env bash
# REL1: release PREV's programs under the new kio. Extracts PREV's libs/ and kio-web's last commit
# at or before PREV's commit date into a scratch dir, then runs $KIO: `kio check` on every library
# and example, `kio test` on every library's, example's and kio-web's suite, and each kio-web app's
# test.sh (which tests the app's suite). Each failure is printed with its file; one that is not in
# tools/upgrade-test.covered (`PREV path reason -> upgrading.md line`, matched by a person to a
# "Breaking" line of docs/upgrading.md newer than PREV) exits 1.
# Usage: KIO=path/to/kio [KIO_WEB=path/to/kio-web] tools/upgrade-test.sh PREV
set -euo pipefail
prev=${1:?usage: KIO=path/to/kio [KIO_WEB=path/to/kio-web] tools/upgrade-test.sh PREV (a tag)}
repo=$(cd "$(dirname "$0")/.." && pwd)
KIO=${KIO:?set KIO=path/to/the new kio}
case $KIO in */*) KIO=$(cd "$(dirname "$KIO")" && pwd)/$(basename "$KIO") ;; esac
export KIO
web=${KIO_WEB:-$repo/../kio-web}
[ -d "$web/.git" ] || { echo "no kio-web clone at $web: set KIO_WEB=path/to/kio-web"; exit 2; }
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
kio() { "$KIO" "$@"; }

date=$(git -C "$repo" log -1 --format=%cI "$prev^{commit}")
webc=$(git -C "$web" rev-list -1 --before="$date" HEAD)
[ -n "$webc" ] || { echo "$web has no commit at or before $date"; exit 2; }
echo "$prev: kiolang $(git -C "$repo" rev-parse --short "$prev^{commit}") ($date), under $("$KIO" --version)"
echo "kio-web $(git -C "$web" log -1 --format='%h (%cI) %s' "$webc")"
echo "  (its last commit at or before $prev's date)"
git -C "$repo" archive "$prev" libs | tar -x -C "$scratch"
mkdir "$scratch/kio-web"
git -C "$web" archive "$webc" | tar -x -C "$scratch/kio-web"

steps=0 tests=0
: > "$scratch/fails"
# run PATH DIR CMD..: CMD in $scratch/DIR; a failure is recorded against PATH.
run() {
  local path=$1 dir=$2
  shift 2
  steps=$((steps + 1))
  if (cd "$scratch/$dir" && "$@") > "$scratch/out" 2>&1; then
    if [ "${1:-} ${2:-}" = "kio test" ]; then
      local n
      n=$(sed -n 's/^\([0-9]*\) passed, 0 failed$/\1/p' "$scratch/out" | tail -1)
      tests=$((tests + ${n:-0}))
    fi
  else
    echo "FAIL $path: $*"
    grep -v '^ok ' "$scratch/out" | head -15 | sed 's/^/    /'
    echo "$path" >> "$scratch/fails"
  fi
}

libs=0
for d in "$scratch"/libs/*/; do
  name=$(basename "$d") at=libs/$(basename "$d")
  [ -f "$d/$name.kio" ] || continue
  libs=$((libs + 1))
  run "$at/$name.kio" "$at" kio check "$name.kio"
  g=; [ -f "$d/tests.grants" ] && g="--grants tests.grants"
  run "$at/tests.kio" "$at" kio test tests.kio $g
  g=; [ -f "$d/examples/test.grants" ] && g="--grants test.grants"
  for ex in "$d"/examples/*.kio; do
    [ -f "$ex" ] || continue
    # A module without `main` that a sibling declares is checked through that sibling (libs/check.sh).
    if ! grep -qE '^(pub )?fn main\(' "$ex" && grep -qE "^mod $(basename "$ex" .kio);" "$d"/examples/*.kio; then
      continue
    fi
    run "$at/examples/$(basename "$ex")" "$at/examples" kio check "$(basename "$ex")"
    run "$at/examples/$(basename "$ex")" "$at/examples" kio test "$(basename "$ex")" $g
  done
done

for t in "$scratch"/kio-web/tests/*_test.kio; do
  run "kio-web/tests/$(basename "$t")" kio-web kio test "tests/$(basename "$t")"
done
apps=0
for d in "$scratch"/kio-web/examples/*/; do
  at=kio-web/examples/$(basename "$d")
  apps=$((apps + 1))
  if [ -f "$d/test.sh" ]; then
    run "$at/test.sh" "$at" ./test.sh
  else
    for f in "$d"/*.kio; do
      if grep -qE '^(pub )?fn main\(' "$f"; then run "$at/$(basename "$f")" "$at" kio check "$(basename "$f")"; fi
    done
  fi
done

covered=0 uncovered=0
while read -r path; do
  why=$(awk -v t="$prev" -v p="$path" '$1 == t && $2 == p { $1 = $2 = ""; print substr($0, 3); exit }' \
    "$repo/tools/upgrade-test.covered")
  if [ -n "$why" ]; then
    covered=$((covered + 1))
    echo "covered $path: $why"
  else
    uncovered=$((uncovered + 1))
    echo "UNCOVERED $path"
  fi
done < <(sort -u "$scratch/fails")
echo "$prev: $libs libraries, $apps kio-web apps, $steps steps ($tests tests passed in kio test runs);" \
  "$((covered + uncovered)) files failed: $covered covered, $uncovered uncovered"
if [ "$uncovered" -gt 0 ]; then
  echo "Each uncovered failure needs a Breaking line in docs/upgrading.md newer than $prev, then an entry in"
  echo "tools/upgrade-test.covered: \`$prev path reason -> the Breaking line\`. The Breaking lines newer than $prev:"
  awk -v v="## ${prev#v}" '$0 == v { exit } /^Breaking/ { print "  " $0 }' "$repo/docs/upgrading.md"
  exit 1
fi
