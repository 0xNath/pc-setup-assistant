#!/usr/bin/env bash
# Builds one fully static binary (musl) that runs on every x86-64 Linux distribution.
# Uses podman (or docker) so nothing needs to be installed on your system.
#   tools/build-static.sh   →   target/x86_64-unknown-linux-musl/release/pc-setup-assistant
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ENGINE="$(command -v podman || command -v docker || true)"
if [ -z "$ENGINE" ]; then
  echo "Needs podman or docker. Alternatively: rustup target add x86_64-unknown-linux-musl," >&2
  echo "install musl-gcc (musl / musl-tools), then: cargo build --release --target x86_64-unknown-linux-musl" >&2
  exit 1
fi
OUT="$ROOT/target/x86_64-unknown-linux-musl"
mkdir -p "$OUT" "$ROOT/target/.musl-cargo-registry"
"$ENGINE" run --rm \
  -v "$ROOT:/src:ro,Z" -v "$OUT:/out:Z" -v "$ROOT/target/.musl-cargo-registry:/usr/local/cargo/registry:Z" \
  -e CARGO_TARGET_DIR=/out -w /src docker.io/library/rust:1-alpine \
  sh -c 'apk add -q musl-dev && cargo build --release --locked -p pc-setup-assistant'
file "$OUT/release/pc-setup-assistant" 2>/dev/null || ls -la "$OUT/release/pc-setup-assistant"
