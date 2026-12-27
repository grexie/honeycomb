#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
mkdir -p dist

echo "==> [1/3] Building Honeycomb size-optimized native executable (< 4 MB target)..."
cargo build --release -p honeycomb-cli
cp target/release/honeycomb dist/honeycomb
ls -lh dist/honeycomb

echo "==> [2/3] Building Honeycomb portable WASI Preview 2 (wasm32-wasip2) guest..."
cargo build --manifest-path crates/honeycomb-solid-guest/Cargo.toml \
  --target wasm32-wasip2 --release

WASM_OUT="crates/honeycomb-solid-guest/target/wasm32-wasip2/release/honeycomb-solid-guest.wasm"
if command -v solid >/dev/null 2>&1; then
  echo "==> [3/3] Wrapping .solid artifact with solid build..."
  solid build "$WASM_OUT" -o dist/honeycomb-guest.solid --name honeycomb
  ls -lh dist/honeycomb-guest.solid
else
  echo "==> [3/3] solid CLI not in PATH; copied raw wasip2 component to dist/honeycomb-guest.wasm"
  cp "$WASM_OUT" dist/honeycomb-guest.wasm
fi

echo "==> Done! Artifacts in $ROOT/dist/"
