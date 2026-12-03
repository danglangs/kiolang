#!/bin/sh
# Checks every library in libs/ (see libs/README.md): its tests, each example's check and
# tests, its own authority report against the committed authority.txt, and its written mutants.
# Usage: KIO=path/to/kio libs/check.sh [-j N] [--changed] [name..]
# Libraries run N at a time (default: half the cores), each printed whole, in order. --changed
# skips a library whose files, kio binary and tier are those of its last green run (stamps in
# $CARGO_TARGET_DIR or target/, libs-check/). KIO_FULL=1 (CI) runs every mutant; otherwise each
# mutant is applied but only every 3rd is checked and tested (B1).
set -u
KIO=${KIO:-kio}
case $KIO in */*) KIO=$(cd "$(dirname "$KIO")" && pwd)/$(basename "$KIO") ;; esac
stamps=${CARGO_TARGET_DIR:-$(dirname "$0")/../target}
case $stamps in /*) ;; *) stamps=$(pwd)/$stamps ;; esac
cd "$(dirname "$0")"
self=$(pwd)/check.sh
case ${KIO_FULL:-} in "" | 0) every=3 tier=quick ;; *) every=1 tier=full ;; esac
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
# The written mutants of library $1 (libs/$1/mutants, kio review's --mutations format): each is
# applied to a copy of the library, which must still check, and must fail tests.kio ($2: its
# grants flag). The `-` text must occur once in the named function (`$1::f`); a function runs from
# its `fn` line to the next line starting with `}` (one line when that line ends with `}`).
mutants() {
  n=$1
  [ -d "$tmp/libs" ] || cp -R . "$tmp/libs"
  rm -rf "$tmp/m" && mkdir "$tmp/m"
  # One file per entry and part: N.line, N.func, N.desc, N.from, N.to.
  if ! awk -v d="$tmp/m" -v at="libs/$n/mutants" '
    function put(what, text) { printf "%s", text > (d "/" k "." what); close(d "/" k "." what) }
    function bad(w) { print at ":" NR ": expected " w " (header `lib::f: what it breaks`, `- text`, `+ text`; `---` between)" > "/dev/stderr"; err = 1; exit 1 }
    { sub(/[ \t\r]+$/, "") }
    $0 == "" || /^#/ || (part == 0 && $0 == "---") { next }
    part == 0 {
      i = index($0, ": ")
      if (i < 2 || substr($0, 1, i - 1) ~ /[ \t]/ || substr($0, i + 2) ~ /^[ \t]*$/) bad("`function: what it breaks`")
      k++; put("line", NR); put("func", substr($0, 1, i - 1)); put("desc", substr($0, i + 2)); part = 1; next
    }
    part == 1 { if (substr($0, 1, 2) != "- " || length($0) < 3) bad("a `- ` line with the text"); put("from", substr($0, 3)); part = 2; next }
    part == 2 {
      if ($0 == "+") t = ""; else if (substr($0, 1, 2) == "+ ") t = substr($0, 3); else bad("a `+ ` line")
      put("to", t); part = 0; next
    }
    END { if (!err && part != 0) { NR++; bad(part == 1 ? "a `- ` line" : "a `+ ` line") } }
  ' "$n/mutants"; then no "$n: mutants: does not parse"; return; fi
  total=0 killed=0 skipped=0
  while [ -f "$tmp/m/$((total + 1)).line" ]; do
    total=$((total + 1))
    e="$tmp/m/$total"
    where="libs/$n/mutants:$(cat "$e.line")"
    func=$(cat "$e.func")
    case "$func" in "$n::"*[!A-Za-z0-9_]* | "$n::") no "$where: $func is not a function name"; continue ;; "$n::"*) ;;
      *) no "$where: $func is not a function of $n (write it \`$n::name\`)"; continue ;; esac
    # Apply the edit; print the line of the library it falls on, or why it does not apply.
    line=$(LIB=$n FN=${func#"$n::"} FROM=$(cat "$e.from") TO=$(cat "$e.to") OUT="$tmp/mutated.kio" awk '
      BEGIN { lib = ENVIRON["LIB"]; fn = ENVIRON["FN"]; from = ENVIRON["FROM"]; to = ENVIRON["TO"]; out = ENVIRON["OUT"] }
      { l[NR] = $0 }
      !in_fn && !done_fn && $0 ~ ("^(pub )?fn " fn "[(<]") { in_fn = 1; start = NR; if ($0 ~ /}$/) { in_fn = 0; done_fn = 1; stop = NR } ; next }
      in_fn && /^}/ { in_fn = 0; done_fn = 1; stop = NR }
      END {
        if (!start) { print lib ".kio has no function " fn; exit 1 }
        if (!stop) stop = NR
        for (i = start; i <= stop; i++) { s = l[i]; while ((j = index(s, from)) > 0) { c++; hit = i; s = substr(s, j + length(from)) } }
        if (c != 1) { print "the `-` text occurs " (c + 0) " times in " lib "::" fn " (lengthen it until it occurs once)"; exit 1 }
        j = index(l[hit], from); l[hit] = substr(l[hit], 1, j - 1) to substr(l[hit], j + length(from))
        for (i = 1; i <= NR; i++) print l[i] > out
        print hit
      }' "$n/$n.kio")
    if [ $? -ne 0 ]; then no "$where: $line"; continue; fi
    edit="$n.kio:$line: $func: \`$(cat "$e.from")\` -> \`$(cat "$e.to")\`"
    if [ $(((total - 1) % every)) -ne 0 ]; then skipped=$((skipped + 1)); continue; fi
    cp "$tmp/mutated.kio" "$tmp/libs/$n/$n.kio"
    if ! (cd "$tmp/libs/$n" && "$KIO" check "$n.kio") > /dev/null 2> "$tmp/err"; then
      no "$where: $edit: the mutant does not check:"; sed 's/^/  /' "$tmp/err" | head -5
    elif (cd "$tmp/libs/$n" && "$KIO" test tests.kio $2) > /dev/null 2>&1; then
      no "$where: survived: $edit: \"$(cat "$e.desc")\"; add a test that fails on it"
    else
      killed=$((killed + 1))
    fi
    cp "$n/$n.kio" "$tmp/libs/$n/$n.kio"
  done
  if [ $skipped -eq 0 ]; then echo "$n: mutants: $killed of $total killed"
  else echo "$n: mutants: $killed of $((total - skipped)) killed ($skipped of $total sampled out; KIO_FULL=1 runs all)"; fi
}
rebuild() { echo "$KIO ($("$KIO" --version)) predates this checkout's compiler: rebuild it (cargo build --release -p kio) and run again"; }

# What a green run of library $1 depends on: this script, kio, the tier and the library's files
# (its kio.deps pin every library it uses).
key() {
  { cat "$self"; echo "$KIO_SUM $tier"; find "$1" -type f | LC_ALL=C sort | xargs shasum -a 256; } |
    shasum -a 256 | cut -c1-64
}

# One library: its tests, mutants, examples and authority report; exit 1 on a FAIL.
one() {
  name=$1
  echo "== $name"
  [ -f "$name/$name.kio" ] || { no "$name: no $name.kio"; return; }
  [ -f "$name/tests.kio" ] || { no "$name: no tests.kio"; return; }
  [ -f "$name/README.md" ] || no "$name: no README.md"
  # Run from the library's directory: paths in tests.grants are relative to it.
  g=; [ -f "$name/tests.grants" ] && g="--grants tests.grants"
  tested=1
  (cd "$name" && "$KIO" test tests.kio $g) || { no "$name: kio test tests.kio $g"; tested=; }
  # Every test must pass before a failing one can count as a kill.
  if [ -f "$name/mutants" ]; then
    if [ -n "$tested" ]; then mutants "$name" "$g"; else echo "$name: mutants not run: the tests fail"; fi
  fi
  examples=$(ls "$name"/examples/*.kio 2>/dev/null)
  [ -n "$examples" ] || { no "$name: no examples/*.kio"; return; }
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
        echo "  re-pin after reviewing the change: $KIO deps repin libs"
    else
      cat "$tmp/err" >&2
    fi
    (cd "$name/examples" && "$KIO" test "$(basename "$ex")" $g) || no "$name: kio test $ex"
  done
  # The library's own report (each `pub fn`), spaces squeezed, without the `dep` lines after it
  # (kio.deps pins those). A kio built before this checkout's compiler is named instead of
  # authority.txt.
  if ! "$KIO" check "$name/$name.kio" > "$tmp/out" 2> "$tmp/err"; then
    cat "$tmp/err" >&2
    if stale; then no "$name: kio check $name.kio; $(rebuild)"; else no "$name: kio check $name.kio"; fi
    return
  fi
  cat "$tmp/err" >&2
  sed '/^$/,$d' "$tmp/out" | tr -s ' ' > "$tmp/$name.txt"
  if ! diff -u "$name/authority.txt" "$tmp/$name.txt"; then
    if stale; then
      no "$name: authority differs; $(rebuild)"
    else
      no "$name: authority changed; review it, then: $KIO check libs/$name/$name.kio | sed '/^\$/,\$d' | tr -s ' ' > libs/$name/authority.txt"
    fi
  fi
  if [ $fail -eq 0 ]; then mkdir -p "$stamps/libs-check" && key "$name" > "$stamps/libs-check/$name"; fi
}

if [ "${1:-}" = --one ]; then one "$2"; exit $fail; fi
jobs=$(($(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2) / 2)) changed=
while [ $# -gt 0 ]; do
  case $1 in
    -j) jobs=$2; shift 2 ;;
    -j*) jobs=${1#-j}; shift ;;
    --changed) changed=1; shift ;;
    *) break ;;
  esac
done
[ "$jobs" -ge 1 ] 2>/dev/null || jobs=1
if [ $# -gt 0 ]; then libs="$*"; else libs=$(ls -d */ 2>/dev/null | tr -d /); fi
[ -n "$libs" ] || echo "no libraries"
KIO_SUM=$(shasum -a 256 < "$(command -v "$KIO" || echo "$KIO")" | cut -c1-64)
export KIO KIO_SUM
# Every kio.deps under libs/ current first (H63), in one line.
"$KIO" deps repin . --check > "$tmp/pins" 2>&1
case $? in
  0) ;;
  1) no "stale pins in $(sed -n 's|^\./\([^:]*\): .*|libs/\1|p' "$tmp/pins" | sort -u | tr '\n' ' '); review the changes, then: $KIO deps repin libs" ;;
  *) cat "$tmp/pins" >&2; no "$KIO deps repin libs --check" ;;
esac
todo=
for name in $libs; do
  if [ -n "$changed" ] && [ -f "$stamps/libs-check/$name" ] && [ -d "$name" ] &&
    [ "$(key "$name")" = "$(cat "$stamps/libs-check/$name")" ]; then
    echo "== $name: unchanged since its last green run"
  else
    todo="$todo $name"
  fi
done
mkdir "$tmp/out"
for name in $todo; do echo "$name"; done |
  xargs -P "$jobs" -I{} sh -c 'sh "$0" --one "$1" > "$2/$1.log" 2>&1; echo $? > "$2/$1.status"' "$self" {} "$tmp/out" &
for name in $todo; do
  while [ ! -f "$tmp/out/$name.status" ]; do sleep 0.2; done
  cat "$tmp/out/$name.log"
  [ "$(cat "$tmp/out/$name.status")" = 0 ] || fail=1
done
wait
exit $fail
