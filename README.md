# Honeycomb

**Lightweight, pure-Rust web browser built natively for Solid — Chromium, Blink, Skia, and V8 architectures with zero C++ FFI and a `< 4 MB` native executable.**

See [SPEC.md](SPEC.md) for the complete technical architecture, security model, conformance roadmap, and WIT contracts.

## Quick Install

```bash
chmod +x scripts/install.sh
./scripts/install.sh
```

## Usage

```bash
# Native desktop browser (direct OS bindings via solid-ui — macOS AppKit, Win32, Linux Wayland)
honeycomb https://example.com

# Completely headless (screenshots, DOM inspection, JS execution)
honeycomb --headless honeycomb://newtab --screenshot out.png --dump-dom
honeycomb --headless --html "<h1 id='x'>Hi</h1>" --eval "document.getElementById('x').textContent"

# Authenticated Chrome DevTools Protocol (CDP) server
honeycomb --cdp-port 9222

# Run JavaScript directly on solid-v8
honeycomb v8 -e "const xs = [1, 2, 3].map(n => n * 10); JSON.stringify(xs)"

# Compile JS kernels via solid-v8 -> Solid-IR / .wasm / .solid
honeycomb compile-ir -e "function add(a, b) { return a + b; } add(20, 22);" --emit-ir -o add.solid
```

## Embedding in Rust

```rust
use honeycomb_embed::Honeycomb;

let mut hc = Honeycomb::headless(1280, 800)?;
hc.set_html("<html><body><button id='go'>Run</button></body></html>", "https://app.local/")?;
let png = hc.screenshot_png()?;
```

## Building Portable `.solid` & Native Artifacts

```bash
chmod +x scripts/build-solid.sh
./scripts/build-solid.sh
solid run dist/honeycomb-guest.solid
```
