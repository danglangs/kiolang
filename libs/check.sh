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
# Whether $KIO was built from a commit whose compiler (lang, host, runtime, codegen, caps.wit)
# differs from this checkout's: its report can then differ for that reason alone.
stale() {
  c=$("$KIO" --version 2>/dev/null | sed -n 's/^kio [^ ]* (\([0-9a-f]*\))$/\1/p')
  [ -n "$c" ] && git cat-file -e "$c^{commit}" 2>/dev/null &&
    ! git diff --quiet "$c" HEAD -- ../lang ../host ../runtime ../codegen ../caps.wit 2>/dev/null
}
rebuild() { echo "$KIO ($("$KIO" --version)) predates this checkout's compiler: rebuild it (cargo build --release -p kio) and run again"; }

if [ $# -gt 0 ]; then libs="$*"; else libs=$(ls -d */ 2>/dev/null | tr -d /); fi
[ -n "$libs" ] || echo "no libraries"
for name in $libs; do
  echo "== $name"
  [ -f "$name/$name.kio" ] || { no "$name: no $name.kio"; continue; }
  [ -f "$name/tests.kio" ] || { no "$name: no tests.kio"; continue; }
  [ -f "$name/README.md" ] || no "$name: no README.md"
  # Run from the library's directory: paths in tests.grants are relative to it.
  g=; [ -f "$name/tests.grants" ] && g="--grants tests.grants"
  (cd "$name" && "$KIO" test tests.kio $g) || no "$name: kio test tests.kio $g"
  examples=$(ls "$name"/examples/*.kio 2>/dev/null)
  [ -n "$examples" ] || { no "$name: no examples/*.kio"; continue; }
  for ex in $examples; do
    # A module without `main` that a sibling declares is checked and tested through that sibling.
    stem=$(basename "$ex" .kio)
    users=$(grep -lE "^mod $stem;" $examples)
    if [ -n "$users" ] && ! grep -qE '^(pub )?fn main\(' "$ex"; then
      echo "$ex: a module, checked through" $(for u in $users; do basename "$u"; done)
      continue
    fi
    # Run from the example's directory: paths in its grants file are relative to it.
    g=; [ -f "$name/examples/test.grants" ] && g="--grants test.grants"
    if ! (cd "$name/examples" && "$KIO" check "$(basename "$ex")") 2> "$tmp/err"; then
      cat "$tmp/err" >&2
      no "$name: kio check $ex"
      # The library changed since the example pinned it: say how to re-pin.
      grep -q "does not match kio.deps" "$tmp/err" &&
        echo "  re-pin after reviewing the change: (cd libs/$name/examples && $KIO deps pin $(basename "$ex"))"
    else
      cat "$tmp/err" >&2
    fi
    (cd "$name/examples" && "$KIO" test "$(basename "$ex")" $g) || no "$name: kio test $ex"
  done
  # The library's own report (each `pub fn`), spaces squeezed. A kio built before this checkout's
  # compiler is named instead of authority.txt.
  if ! "$KIO" check "$name/$name.kio" > "$tmp/out" 2> "$tmp/err"; then
    cat "$tmp/err" >&2
    if stale; then no "$name: kio check $name.kio; $(rebuild)"; else no "$name: kio check $name.kio"; fi
    continue
  fi
  cat "$tmp/err" >&2
  tr -s ' ' < "$tmp/out" > "$tmp/$name.txt"
  if ! diff -u "$name/authority.txt" "$tmp/$name.txt"; then
    if stale; then
      no "$name: authority differs; $(rebuild)"
    else
      no "$name: authority changed; review it, then: $KIO check libs/$name/$name.kio | tr -s ' ' > libs/$name/authority.txt"
    fi
  fi
done
exit $fail
