#!/bin/sh
# Installs the z3 that prove/ is pinned to (prove/SOLVER) and prints its path, for KIO_Z3 or
# `--solver`: tools/install-z3.sh [DIR], default $HOME/.kio/z3-<version>. Fetches the release
# archive from GitHub, checks its sha256 and the binary's against the pins, and takes only bin/z3
# out of it. macOS arm64 and Linux x86_64 (glibc 2.39 or later).
set -eu
pins="$(cd "$(dirname "$0")/.." && pwd)/prove/SOLVER"
version=$(awk '$1 == "z3" { print $2 }' "$pins")
case "$(uname -s) $(uname -m)" in
"Darwin arm64") asset=arm64-osx-13.7.6 ;;
"Linux x86_64") asset=x64-glibc-2.39 ;;
*)
    echo "no pinned z3 for $(uname -s) $(uname -m): kio proves only with the builds prove/SOLVER pins" >&2
    exit 1
    ;;
esac
zip_sha=$(awk -v a="$asset" '$1 == "sha256" && $2 == a { print $3 }' "$pins")
bin_sha=$(awk -v a="$asset" '$1 == "sha256" && $2 == a { print $4 }' "$pins")
dest=${1:-$HOME/.kio/z3-$version}

sha() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

if [ -f "$dest/z3" ] && [ "$(sha "$dest/z3")" = "$bin_sha" ]; then
    echo "$dest/z3"
    exit 0
fi

# A fresh empty directory for the download; nothing in the archive runs but the checked binary.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
name=z3-$version-$asset
echo "fetching $name.zip" >&2
curl -fsSL --retry 3 -o "$tmp/$name.zip" "https://github.com/Z3Prover/z3/releases/download/z3-$version/$name.zip"
got=$(sha "$tmp/$name.zip")
if [ "$got" != "$zip_sha" ]; then
    echo "$name.zip has sha256 $got, pinned $zip_sha" >&2
    exit 1
fi
unzip -p "$tmp/$name.zip" "$name/bin/z3" >"$tmp/z3"
got=$(sha "$tmp/z3")
if [ "$got" != "$bin_sha" ]; then
    echo "$name/bin/z3 has sha256 $got, pinned $bin_sha" >&2
    exit 1
fi
chmod 755 "$tmp/z3"
mkdir -p "$dest"
mv "$tmp/z3" "$dest/z3"
echo "$dest/z3"
