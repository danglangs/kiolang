#!/bin/sh
# usage: tools/review-action/install-kio.sh TAG [SHA256] -> prints the kio binary's path
#
# Fetches kio's release archive for this runner (Linux x86_64 or macOS arm64) from the TAG
# release into a fresh directory under RUNNER_TEMP, checks the archive's sha256 (against SHA256
# when given, else the release's own .sha256 file) and the binary's, and extracts only the binary.
set -eu
tag=$1
want=${2:-}
case $tag in
v[0-9]*.[0-9]*.[0-9]*) ;;
*) echo "kio-version: \`$tag\` is not a release tag such as v0.1.40" >&2; exit 1 ;;
esac
case $tag in *[!v0-9.]*) echo "kio-version: \`$tag\` is not a release tag such as v0.1.40" >&2; exit 1 ;; esac
case "$(uname -s) $(uname -m)" in
"Linux x86_64") target=x86_64-unknown-linux-musl ;;
"Darwin arm64") target=aarch64-apple-darwin ;;
*) echo "no kio release for $(uname -s) $(uname -m): use kio-path" >&2; exit 1 ;;
esac
sha() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}
name=kio-$target
url=https://github.com/danglangs/kiolang/releases/download/$tag
dir=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/kio.XXXXXX")
echo "fetching $url/$name.tar.gz" >&2
curl -fsSL --retry 3 -o "$dir/$name.tar.gz" "$url/$name.tar.gz"
curl -fsSL --retry 3 -o "$dir/$name.sha256" "$url/$name.sha256"
# $name.sha256: the archive's line, then the binary's (`HEX  kio-TARGET/kio`).
pinned=$(awk -v f="$name.tar.gz" '$2 == f { print $1 }' "$dir/$name.sha256")
bin=$(awk -v f="$name/kio" '$2 == f { print $1 }' "$dir/$name.sha256")
if [ -n "$want" ]; then
    case $want in
    *[!0-9a-f]*) echo "kio-sha256: want 64 lowercase hex digits" >&2; exit 1 ;;
    esac
    [ ${#want} = 64 ] || { echo "kio-sha256: want 64 lowercase hex digits" >&2; exit 1; }
    pinned=$want
fi
got=$(sha "$dir/$name.tar.gz")
if [ -z "$pinned" ] || [ "$got" != "$pinned" ]; then
    echo "$name.tar.gz has sha256 $got, expected ${pinned:-a line in $name.sha256}" >&2
    exit 1
fi
mkdir "$dir/x"
tar -xzf "$dir/$name.tar.gz" -C "$dir/x" "$name/kio"
got=$(sha "$dir/x/$name/kio")
if [ -z "$bin" ] || [ "$got" != "$bin" ]; then
    echo "$name/kio has sha256 $got, expected ${bin:-a line in $name.sha256}" >&2
    exit 1
fi
echo "$dir/x/$name/kio"
