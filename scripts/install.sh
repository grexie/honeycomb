#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="${HONEYCOMB_INSTALL_DIR:-$HOME/.local/bin}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

mkdir -p "$INSTALL_DIR"

echo "==> Building lightweight Honeycomb native binary..."
cargo build --release --manifest-path "$ROOT/Cargo.toml" -p honeycomb-cli

BIN="$ROOT/target/release/honeycomb"
install -m 755 "$BIN" "$INSTALL_DIR/honeycomb"

SIZE_BYTES="$(wc -c < "$INSTALL_DIR/honeycomb" | tr -d ' ')"
SIZE_KB="$((SIZE_BYTES / 1024))"

echo "==> Installed honeycomb to $INSTALL_DIR/honeycomb (${SIZE_KB} KB)"
if [[ ":$PATH:" != *":$INSTALL_DIR:"* ]]; then
  echo "    Add $INSTALL_DIR to your PATH:"
  echo "    export PATH=\"$INSTALL_DIR:\$PATH\""
fi
echo "    Try: honeycomb --headless --eval '1 + 41'"
