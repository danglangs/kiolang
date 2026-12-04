#!/bin/sh
# Installs the oha that bench/apps/load.py is pinned to (REL8) and prints its path:
# tools/install-oha.sh [DIR], default $HOME/.kio/oha-<version>. Fetches the release binary from
# GitHub into a fresh directory and checks its sha256 against the pin below before it is run or
# moved. Linux x86_64 and macOS arm64.
set -eu
version=1.17.0
case "$(uname -s) $(uname -m)" in
"Linux x86_64") asset=oha-linux-amd64 pin=85c6eb98066b8c8bd513b2dd96fafd8f9863249ea653606bae1ca2e3a75c43d2 ;;
"Darwin arm64") asset=oha-macos-arm64 pin=2c58f2bac11ae23a12f6188a6723fd1882fa82f73d9874c2141eb78c222752c7 ;;
*)
    echo "no pinned oha for $(uname -s) $(uname -m)" >&2
    exit 1
    ;;
esac
dest=${1:-$HOME/.kio/oha-$version}

sha() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

if [ -f "$dest/oha" ] && [ "$(sha "$dest/oha")" = "$pin" ]; then
    echo "$dest/oha"
    exit 0
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "fetching $asset $version" >&2
curl -fsSL --retry 3 -o "$tmp/oha" "https://github.com/hatoo/oha/releases/download/v$version/$asset"
got=$(sha "$tmp/oha")
if [ "$got" != "$pin" ]; then
    echo "$asset has sha256 $got, pinned $pin" >&2
    exit 1
fi
chmod 755 "$tmp/oha"
mkdir -p "$dest"
mv "$tmp/oha" "$dest/oha"
echo "$dest/oha"
