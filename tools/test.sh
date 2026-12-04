#!/bin/sh
# `cargo test` with its test binaries run N at a time (default 3) instead of one after another
# (B1); each binary's output is kept and printed when it fails. Same binaries, same tests.
# Usage: tools/test.sh [-j N] [cargo test options, e.g. -p kio] [-- test binary options]
set -u
jobs=3
case ${1:-} in -j) jobs=$2; shift 2 ;; -j*) jobs=${1#-j}; shift ;; esac
cargo_args= bin_args= rest=
for a in "$@"; do
  if [ -n "$rest" ]; then bin_args="$bin_args '$a'"; elif [ "$a" = -- ]; then rest=1; else cargo_args="$cargo_args '$a'"; fi
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# docs/upgrading.md follows its promise (REL3); CI runs this too.
python3 "$(dirname "$0")/upgrading-check.py" > /dev/null || exit 1
# One line per test binary: its package directory, then the executable.
# A build that fails fails the loop (a pipeline's status is its last command's), with cargo's
# own error text.
if ! eval "cargo test --no-run --message-format=json $cargo_args" > "$tmp/build.json"; then
  eval "cargo test --no-run $cargo_args"
  echo "build failed"; exit 1
fi
grep '"reason":"compiler-artifact"' "$tmp/build.json" | grep -E '"profile":\{[^}]*"test":true' | grep -v '"executable":null' |
  sed -E 's/.*"manifest_path":"([^"]*)\/Cargo.toml".*"executable":"([^"]*)".*/\1 \2/' > "$tmp/bins"
[ -s "$tmp/bins" ] || { echo "no test binaries"; exit 1; }
export bin_args
start=$(date +%s)
i=0
while read -r dir exe; do i=$((i + 1)); echo "$i $dir $exe"; done < "$tmp/bins" |
  xargs -P "$jobs" -L 1 sh -c '
    cd "$1" && eval "\"$2\" $bin_args" > "'"$tmp"'/$0.log" 2>&1
    s=$?; echo $s > "'"$tmp"'/$0.status"
    r=$(sed -n "s/^test result: ok\. \([^;]*\);.*/\1/p" "'"$tmp"'/$0.log" | tail -1)
    b=$(basename "$1")/$(basename "$2" | sed "s/-[0-9a-f]*$//")
    [ $s -eq 0 ] && echo "ok   $b: $r" || echo "FAIL $b (exit $s)"'
fail=0 passed=0 failed=0
for st in "$tmp"/*.status; do
  n=$(basename "$st" .status)
  if [ "$(cat "$st")" != 0 ]; then fail=1; echo "---- $n: $(sed -n "${n}p" "$tmp/bins")"; cat "$tmp/$n.log"; fi
  p=$(sed -n 's/^test result: [^.]*\. \([0-9]*\) passed; \([0-9]*\) failed.*/\1 \2/p' "$tmp/$n.log" | tail -1)
  set -- $p
  passed=$((passed + ${1:-0})) failed=$((failed + ${2:-0}))
done
echo "$(wc -l < "$tmp/bins" | tr -d ' ') binaries, $passed passed, $failed failed, $(($(date +%s) - start)) s"
exit $fail
