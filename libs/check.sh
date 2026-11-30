#!/bin/sh
# Checks every library in libs/ (see libs/README.md): its tests, each example's check and
# tests, and its own authority report against the committed authority.txt.
# Usage: KIO=path/to/kio libs/check.sh [name..]
set -u
KIO=${KIO:-kio}
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
no() { echo "FAIL $1"; fail=1; }

if [ $# -gt 0 ]; then libs="$*"; else libs=$(ls -d */ 2>/dev/null | tr -d /); fi
[ -n "$libs" ] || echo "no libraries"
for name in $libs; do
  echo "== $name"
  [ -f "$name/$name.kio" ] || { no "$name: no $name.kio"; continue; }
  [ -f "$name/tests.kio" ] || { no "$name: no tests.kio"; continue; }
  [ -f "$name/README.md" ] || no "$name: no README.md"
  "$KIO" test "$name/tests.kio" || no "$name: kio test tests.kio"
  examples=$(ls "$name"/examples/*.kio 2>/dev/null)
  [ -n "$examples" ] || { no "$name: no examples/*.kio"; continue; }
  for ex in $examples; do
    # Run from the example's directory: paths in its grants file are relative to it.
    g=; [ -f "$name/examples/test.grants" ] && g="--grants test.grants"
    if ! (cd "$name/examples" && "$KIO" check "$(basename "$ex")") 2> "$tmp/err"; then
      cat "$tmp/err" >&2
      no "$name: kio check $ex"
      # The library changed since the example pinned it: say how to re-pin.
      grep -q "does not match kio.deps" "$tmp/err" &&
        echo "  re-pin after reviewing the change: (cd libs/$name/examples && $KIO deps pin $(basename "$ex"))"
    fi
    (cd "$name/examples" && "$KIO" test "$(basename "$ex")" $g) || no "$name: kio test $ex"
  done
  # The library's own report (each `pub fn`), spaces squeezed.
  "$KIO" check "$name/$name.kio" | tr -s ' ' > "$tmp/$name.txt"
  diff -u "$name/authority.txt" "$tmp/$name.txt" ||
    no "$name: authority changed; review it, then: $KIO check libs/$name/$name.kio | tr -s ' ' > libs/$name/authority.txt"
done
exit $fail
