#!/bin/sh
# Build a release archive and its SHA-256 files:
#   tools/release-build.sh [TARGET]   (default: the host's)
# writes dist/kio-TARGET.tar.gz, dist/kio-TARGET.tar.gz.sha256 (the archive's) and
# dist/kio-TARGET.sha256 (the archive's and the binary's, `kio-TARGET/kio`); no version in the
# name, so releases/latest/download/kio-TARGET.tar.gz is a stable link. The archive holds the
# `kio` binary (runtime.wasm is embedded by codegen's build.rs; nothing else is needed at run
# time), hello.kio and examples/first-job, for docs/first-job.md.
#
#   tools/release-build.sh --check vX.Y.Z
# rebuilds the tag's Linux archive with the tag's own copy of this script and compares both
# sha256 with the release's kio-x86_64-unknown-linux-musl.sha256 (docs/guide.md "Rebuilding a
# release").
#
# Reproducible (REL5, open_questions 949): x86_64-unknown-linux-musl is built in IMAGE and
# archived in TAR_IMAGE, both pinned by digest, so its bytes depend only on the commit. Build
# paths are remapped (to /kio, /cargo, /rustup, /target; in Rust, C and runtime.wasm alike),
# `kio --version` names KIO_COMMIT (12 hex digits) and the archive's times are the commit's
# (SOURCE_DATE_EPOCH). Other targets are built on the host the same way, best effort.
# KIO_BUILD_DIR and KIO_CARGO_HOME move the Linux build inside its container (CI's `reproduce`).
set -eu
cd "$(dirname "$0")/.."

# rust:1.100.0-alpine3.22, linux/amd64: Rust, gcc and musl-dev in the image's own layers.
IMAGE=rust@sha256:2827d3db328757faaede0bbba12f4f9680fb0674cd23d9168721734a206ddb19
# debian:bookworm-slim of 2026-11-23, linux/amd64: GNU tar and gzip.
TAR_IMAGE=debian@sha256:311f7a192fd9a92b165a86b32fa3aae9005b11849bfb1db2d4fd784559ee464f
LINUX=x86_64-unknown-linux-musl
REPO=https://github.com/danglangs/kiolang

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi
}

# cargo build TARGET into TARGET_DIR with every build path remapped.
cargo_build() {
  ws=$(pwd -P)
  mkdir -p "$2"
  td=$(cd "$2" && pwd -P)
  ch=${CARGO_HOME:-$HOME/.cargo}
  rh=${RUSTUP_HOME:-$HOME/.rustup}
  # The last matching prefix wins, and the target dir may be inside the workspace.
  CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037' "--remap-path-prefix=$ch=/cargo" \
    "--remap-path-prefix=$rh=/rustup" "--remap-path-prefix=$ws=/kio" "--remap-path-prefix=$td=/target")
  CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS%?}
  # Apple's ld hashes the object paths of its debug map into LC_UUID, before rustc strips them.
  case $1 in *-apple-*) CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' "$CARGO_ENCODED_RUSTFLAGS" "-Clink-arg=-Wl,-oso_prefix,$td/") ;; esac
  CFLAGS="-ffile-prefix-map=$ch=/cargo -ffile-prefix-map=$ws=/kio -ffile-prefix-map=$td=/target"
  export CARGO_ENCODED_RUSTFLAGS CFLAGS
  cargo build --release --locked -p kio --target "$1" --target-dir "$td"
}

if [ "${1:-}" = --in-container ]; then
  # Inside IMAGE: build, then hand the target dir back to the caller's user.
  trap 'chown -R "$4" "$3"' EXIT
  rustup target add wasm32-unknown-unknown
  cargo_build "$2" "$3"
  exit
fi

if [ "${1:-}" = --check ]; then
  tag=${2:?usage: tools/release-build.sh --check vX.Y.Z}
  git rev-parse -q --verify "refs/tags/$tag" >/dev/null || git fetch -q origin "refs/tags/$tag:refs/tags/$tag"
  # Under the checkout, which Docker on macOS shares with its VM.
  dir=$(pwd -P)/target/check-$tag
  rm -rf "$dir"
  mkdir -p "$dir"
  git archive "$tag" | tar -x -C "$dir"
  KIO_COMMIT=$(git rev-parse --short=12 "$tag^{commit}") \
    SOURCE_DATE_EPOCH=$(git log -1 --format=%ct "$tag^{commit}") \
    "$dir/tools/release-build.sh" "$LINUX"
  curl -fsSL "$REPO/releases/download/$tag/kio-$LINUX.sha256" >"$dir/published.sha256"
  if diff "$dir/published.sha256" "$dir/dist/kio-$LINUX.sha256"; then
    echo "$tag: the rebuilt archive and binary are the release's"
    rm -rf "$dir"
  else
    echo "$tag: differs from the release (<: published, >: rebuilt in $dir/dist)" >&2
    exit 1
  fi
  exit
fi

target=${1:-$(rustc -vV | sed -n 's/^host: //p')}
name=kio-$target
KIO_COMMIT=${KIO_COMMIT:-$(git rev-parse --short=12 HEAD)}
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct HEAD)}
export KIO_COMMIT SOURCE_DATE_EPOCH

if [ "$target" = "$LINUX" ]; then
  # The workspace mounted at KIO_BUILD_DIR, the target dir inside it.
  dir=${KIO_BUILD_DIR:-/kio}
  docker run --rm --platform linux/amd64 -v "$(pwd -P):$dir" -w "$dir" \
    -e KIO_COMMIT -e SOURCE_DATE_EPOCH -e CARGO_HOME="${KIO_CARGO_HOME:-/usr/local/cargo}" \
    "$IMAGE" sh tools/release-build.sh --in-container "$target" target/release-linux "$(id -u):$(id -g)"
  out=target/release-linux/$target/release/kio
else
  cargo_build "$target" "${CARGO_TARGET_DIR:-target}"
  out=${CARGO_TARGET_DIR:-target}/$target/release/kio
fi

rm -rf "dist/$name" "dist/$name.tar.gz" "dist/$name.tar.gz.sha256" "dist/$name.sha256"
mkdir -p "dist/$name"
cp "$out" LICENSE-APACHE LICENSE-MIT examples/tour/hello.kio "dist/$name/"
cp -R examples/first-job "dist/$name/first-job"
cd dist
# Names sorted, owner 0, every time the commit's, modes free of the umask, no gzip time or name.
flags="--sort=name --owner=0 --group=0 --numeric-owner --mtime=@$SOURCE_DATE_EPOCH --mode=u+rw,go=rX --format=gnu"
if [ "$target" = "$LINUX" ]; then
  docker run --rm --platform linux/amd64 --network none -v "$(pwd -P):/dist" -w /dist \
    --user "$(id -u):$(id -g)" "$TAR_IMAGE" sh -c "tar $flags -cf - $name | gzip -n >$name.tar.gz"
elif tar --version 2>/dev/null | grep -q GNU; then
  tar $flags -cf - "$name" | gzip -n >"$name.tar.gz"
else
  # bsdtar (macOS): the same entries from a sorted list, the times set on the files.
  stamp=$(date -u -r "$SOURCE_DATE_EPOCH" +%Y%m%d%H%M.%S)
  TZ=UTC find "$name" -exec touch -h -t "$stamp" {} +
  chmod -R u+rw,go=rX "$name"
  find "$name" | LC_ALL=C sort >"$name.list"
  COPYFILE_DISABLE=1 tar --no-xattrs --uid 0 --gid 0 --uname '' --gname '' -n -T "$name.list" -cf - |
    gzip -n >"$name.tar.gz"
  rm "$name.list"
fi
sha256 "$name.tar.gz" >"$name.tar.gz.sha256"
sha256 "$name.tar.gz" "$name/kio" >"$name.sha256"
cat "$name.sha256"
