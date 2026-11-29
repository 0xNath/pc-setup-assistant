#!/usr/bin/env bash
# Builds the release files from the static binary (run tools/build-static.sh first):
#   dist/pc-setup-assistant_<v>_amd64.deb         Debian, Ubuntu, Mint...
#   dist/pc-setup-assistant-<v>-1.x86_64.rpm      Fedora, openSUSE...
#   dist/pc-setup-assistant-<v>-1-x86_64.pkg.tar.zst  Arch, Manjaro, EndeavourOS...
#   dist/pc-setup-assistant-x86_64-linux          any other distribution (NixOS...)
#   dist/SHA256SUMS
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
MTIME="${MTIME:-$(git log -1 --format=%cI)}"
BIN=target/x86_64-unknown-linux-musl/release/pc-setup-assistant
[ -x "$BIN" ] || { echo "missing $BIN: run tools/build-static.sh first" >&2; exit 1; }
ENGINE="$(command -v podman || command -v docker)"
# nfpm v2.43.0, pinned by digest.
NFPM=docker.io/goreleaser/nfpm@sha256:b1bb74fdc031569ab86ea6ff9260390eb4bc825510c9212c40de2e02d8434f31
rm -rf dist && mkdir -p dist/stage
cp "$BIN" packaging/pc-setup-assistant.desktop README.md LICENSE dist/stage/
touch -d "$MTIME" dist/stage/*
for fmt in deb rpm archlinux; do
  "$ENGINE" run --rm -e VERSION="$VERSION" -e SOURCE_DATE_EPOCH="$(date -d "$MTIME" +%s)" -v "$ROOT:/src:Z" -w /src "$NFPM" \
    package --config packaging/nfpm.yaml --packager "$fmt" --target dist/ >/dev/null
done
cp "$BIN" dist/pc-setup-assistant-x86_64-linux
touch -d "$MTIME" dist/pc-setup-assistant-x86_64-linux
rm -rf dist/stage
(cd dist && sha256sum -- * > SHA256SUMS)
ls -la dist
