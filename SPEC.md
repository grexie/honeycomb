# Honeycomb — Technical Architecture & Specification

**Repository:** `github.com/grexie/honeycomb`  
**Language:** Pure Rust / Solid (zero C++ FFI, zero Chromium/Skia/V8 C++ binary deps, zero `winit`)  
**Runtime & UI:** `solid-core` (`wasip2` / Wasm Component Model) + `solid-ui` (`solid:ui/widgets@0.1.0` & `solid:ui/surface@0.1.0`)  
**Target Footprint:** `< 4 MB` stripped native executable (`opt-level = "z"`, fat LTO, zero heavy transitive crates)  

---

## 1. Vision & Design Principles

**Honeycomb** is a small, lightweight, embeddable, pure-Rust web browser built natively for the **Solid** ecosystem. It faithfully models the architecture and subsystem boundaries of **Chromium**, **Blink**, **Skia**, and **V8** as clean-room Rust/Solid engines—without linking C++ Chromium/CEF/V8 binaries or heavy third-party windowing frameworks.

### Core Goals
1. **Tiny & Easy to Install (`< 4 MB` native executable):** Single self-contained binary (`honeycomb`) with zero runtime system dependencies beyond standard OS frameworks (AppKit/CoreGraphics on macOS, User32/GDI32 on Windows, Wayland `wl_shm` on Linux).
2. **Chromium / Blink / Skia / V8 Architecture, 100% Pure Rust & Solid:** Clean subsystem isolation matching Chromium's Browser/Renderer/Network split, Blink's DOM/CSS/LayoutNG/Paint pipeline, Skia's 2D vector/raster/shader canvas, and V8's Isolate/Hidden-Class/Ignition/GC architecture.
3. **Solid-IR & Native Builds:** Compiles both as a portable WASI Preview 2 (`.solid`) component and to **Solid-IR** (`IrProgram`) + standalone native machine-code executables (via `solid-native-asm` ELF64/Mach-O/PE32+ or Cargo size-optimized release builds).
4. **Native `solid-ui` Integration:** Runs directly on `solid-ui`, extending `solid-ui` with pixel/compositor surfaces, rich input events, cursors, clipboard, direct OS native windows, and a zero-dependency headless RGBA surface backend.
5. **First-Class Headless & Embeddable Mode:** Runs completely headless (CI, servers, scraping, automated testing, CDP JSON-RPC) and embeds cleanly into Rust or C/FFI/Solid applications via `honeycomb-embed`.
6. **Reusable `solid-v8` Port:** V8-architecture JavaScript engine packaged as a standalone crate and `solid:v8/isolate@0.1.0` WIT interface, featuring both an Ignition register bytecode VM and a Solid-IR / WebAssembly compilation tier.

---

## 2. Workspace Layout

```text
honeycomb/
├── Cargo.toml                     # Workspace + <4MB release profile (opt-level="z", LTO, strip)
├── solid.toml                     # Solid manifest for `solid run` / `solid build` / `solid pkg`
├── SPEC.md                        # This specification
├── wit/
│   ├── v8.wit                     # solid:v8/isolate@0.1.0 WIT interface
│   └── honeycomb.wit              # solid:honeycomb/browser@0.1.0 WIT interface
├── scripts/
│   ├── build-solid.sh             # Builds .solid WASI P2 bundle, Solid-IR, and native binary
│   └── install.sh                 # Lightweight single-command installer
└── crates/
    ├── solid-v8/                  # V8 port for Solid (Isolate, Hidden Classes, Ignition VM, GC, Solid-IR/Wasm)
    ├── honeycomb-skia/            # Pure-Rust Skia 2D graphics, font/TTF rasterizer, and PNG codec
    ├── honeycomb-blink/           # Pure-Rust Blink HTML5, CSS3 cascade, DOM, V8 bindings, LayoutNG, Paint
    ├── honeycomb-chromium/        # Pure-Rust Chromium shell (Tabs, Navigation, HTTP/TLS, Chrome UI, CDP)
    ├── honeycomb-embed/           # Ergonomic Rust + C ABI embeddable WebView / Headless library
    ├── honeycomb-cli/             # `honeycomb` native desktop + headless + CDP + v8 + IR CLI (<4 MB)
    └── honeycomb-solid-guest/     # Pure `wasm32-wasip2` guest component for `solid run` / `solid pkg`
```

---

## 3. `solid-ui` Extensions (`solid-wasm/crates/solid-ui` & `wit/ui.wit`)

To support custom-rendered applications like Honeycomb without adding bloat, `solid-ui` is extended in place while remaining 100% backward-compatible with existing `solid:ui/widgets@0.1.0` consumers:

### 3.1 Feature Split for `< 4 MB` Native Builds
- `wasmtime-host` (default in `solid-wasm`): Wires `UiExtension` and `SolidUiNativePlugin` into `solid-core`/`wasmtime`.
- `native-os` (zero external crate dependencies): Links only `std` + direct OS system libraries so native Solid apps like Honeycomb do not pull `wasmtime`, `tokio`, or `winit` into their executable.

### 3.2 WIT Interfaces & Component ABI Versioning (`wit/ui.wit`)
- **Strict Component ABI Preservation:** Existing `solid:ui/widgets@0.1.0` enums (`widget-kind`, `event-kind`) and signatures remain **100% unmodified** so precompiled components importing `solid:ui/widgets@0.1.0` never suffer enum discriminant mismatches. Any future declarative widget extensions will ship under a versioned `solid:ui/widgets@0.2.0` interface.
- **`solid:ui/surface@0.1.0` (new versioned surface interface):**
  - `create-surface(title, width, height, headless) -> result<u64, string>`
  - `destroy-surface(window-id)`
  - `surface-info(window-id) -> surface-info` (`width`, `height`, `scale-factor`, `pixel-format`)
  - `present-rgba(window-id, width, height, rgba, dirty-rect)`
  - `read-rgba(window-id) -> list<u8>` (pixel readback for screenshots & testing)
  - `poll-input(window-id) -> option<input-event>` (pointer move/down/up, wheel, key down/up, text input, resize, focus/blur, close, modifier bitflags)
  - `set-title`, `set-cursor`, `get-clipboard`, `set-clipboard`

### 3.3 Direct OS & Headless Backends (Zero `winit`)
| Backend | Target | Implementation | External Crates |
| :--- | :--- | :--- | :---: |
| **`HeadlessSurfaceBackend`** | All OS / CI / WASI | In-memory RGBA8888 framebuffer, dirty-rect blitting, readback, synthetic input injection, virtual clipboard | `0` |
| **`MacOsSurfaceBackend`** | macOS (`aarch64` / `x86_64`) | Direct `libobjc` + `AppKit` (`NSApplication`, `NSWindow`, `SolidSurfaceView`, `NSEvent`, `NSCursor`, `NSPasteboard`) + `CoreGraphics` (`CGContextDrawImage`) | `0` |
| **`Win32SurfaceBackend`** | Windows | Direct `user32.dll` + `gdi32.dll` (`CreateWindowExW`, `PeekMessageW`, `StretchDIBits`) | `0` |
| **`LinuxWaylandSurfaceBackend`** | Linux | Direct Wayland socket client (`$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`) with automatic headless fallback | `0` |

---

## 4. `solid-v8` — V8 JavaScript Engine Ported to Solid

Modeled directly after V8's execution pipeline and embedding API, usable both inside Honeycomb and as a standalone Solid crate / `solid:v8/isolate@0.1.0` plugin.

### 4.1 Embedder API & Resource Limits
- **`Isolate` & `IsolateConfig`**: Enforces deterministic Solid-grade limits:
  - `max_fuel` (per-instruction bytecode metering)
  - `max_heap_objects` **and `max_heap_bytes`** (dual object-count + byte-based heap memory cap accounting for objects, slots, strings, arrays, maps, sets, and closures)
  - `max_call_depth` (stack overflow protection)
- **`HandleScope`, `Local<T>`, `Context`, `Script`**: Clean embedder boundary with host function callbacks (`NativeFn`) and `ObjectKind::HostData { tag, handle }` for Blink DOM bindings.

### 4.2 Execution Pipeline & Solid-IR Compilation Boundary
```text
JS Source
  │
  ▼
Scanner (lexer.rs) ──► Recursive-Descent + Pratt Parser (parser.rs) ──► AST (ast.rs)
                                                                           │
                       ┌───────────────────────────────────────────────────┴──────────────────────┐
                       ▼                                                                          ▼
        Tier 1: Ignition Bytecode VM (bytecode.rs / vm.rs)                         Tier 2: Solid-IR / Wasm AOT (solid_ir.rs)
        • Full dynamic ECMAScript semantics: objects,                              • Lowers statically-analyzable numeric /
          prototypes, closures, exceptions, dynamic                                  control-flow kernels to Solid-IR -> Wasm /
          property dispatch, Hidden Classes, GC                                      `SOLID01\0` -> `solid-native-asm`
        • Monomorphic Inline Cache (MapId -> slot)                                 • Explicit bailout to Tier 1 (or runtime
        • Per-instruction fuel + byte heap metering                                  helper ABI) for dynamic objects/closures/GC
```
- **Honest Compilation Boundary:** Arbitrary dynamic JavaScript (dynamic property lookup, closures, prototype mutation, `try`/`catch` unwinding, GC) requires runtime support and executes on the Ignition VM (Tier 1) or links against a `solid-v8` runtime helper ABI. Pure numeric/structured kernels lower directly to standalone zero-runtime `Solid-IR` → `.wasm` / native code (Tier 2), with **differential tests** verifying exact result parity between Ignition execution and compiled Solid-IR/Wasm execution.

### 4.3 ECMAScript & Builtin Support
- **Language:** `var`/`let`/`const`, array & object destructuring, functions, arrow functions, closures/upvalues, classes (`extends`, `constructor`, methods, `static`), `if`/`else`, `while`, `do..while`, `for`, `for..of`, `for..in`, `switch`, `try`/`catch`/`finally`/`throw`, template literals, spread/rest, optional chaining (`?.`), nullish coalescing (`??`), ternary, bitwise/compound operators, regex literals.
- **Builtins:** `Object`, `Array` (`map`, `filter`, `reduce`, `forEach`, `find`, `some`, `every`, `includes`, `indexOf`, `slice`, `splice`, `push`, `pop`, `shift`, `unshift`, `join`, `concat`, `reverse`, `sort`), `String`, `Number`, `Math`, `JSON` (`parse`/`stringify`), `Boolean`, `Date`, `Map`, `Set`, `RegExp`, `Promise`, `Error` hierarchy, `console`, `setTimeout`/`clearTimeout`/`queueMicrotask`, `parseInt`/`parseFloat`/`isNaN`/`isFinite`/`encodeURIComponent`/`decodeURIComponent`.

### 4.4 WIT Interface (`wit/v8.wit` — `solid:v8/isolate@0.1.0`)
Exposes `create-isolate`, `destroy-isolate`, `eval`, `call-global`, `compile-to-solid-ir`, `compile-to-solid-wasm`, `gc`, and `heap-stats`.

---

## 5. `honeycomb-skia` — Pure-Rust Skia 2D Graphics Engine

A zero-dependency Skia-modeled 2D rasterizer and graphics API designed for web rendering and crisp browser chrome:

| Type | Responsibility |
| :--- | :--- |
| **`SkSurface` / `SkBitmap`** | RGBA8888 pixel buffer with premultiplied/straight alpha blending, clipping bounds, and zero-copy handoff to `solid-ui`'s `present_rgba` |
| **`SkCanvas`** | Stateful 2D drawing context (`save`/`restore`, `translate`/`scale`/`rotate`/`concat`, `clip_rect`/`clip_rrect`, `draw_rect`, `draw_rrect`, `draw_circle`, `draw_line`, `draw_path`, `draw_text`, `draw_image`, `draw_shadow`, `draw_picture`) |
| **`SkPaint` & `SkShader`** | Fill/stroke styles, stroke width/cap/join, `BlendMode` (`SrcOver`, `Src`, `Clear`, `Multiply`), `SkColor`, linear & radial multi-stop gradients |
| **`SkPath`** | Vector path builder (`move_to`, `line_to`, `quad_to`, `cubic_to`, `add_rect`, `add_rrect`, `add_oval`, `close`) with analytic scanline antialiased coverage rasterization |
| **`SkPicture`** | Recorded display-list commands for Blink paint → Skia replay & dirty-rect invalidation |
| **`SkFont` & Text Engine** | Built-in scalable geometric/bitmap font covering ASCII + Latin-1 + UI glyphs (works identically headless/WASI with zero external font files) + pure-Rust `.ttf` outline loader (`cmap`/`head`/`loca`/`glyf`/`hmtx`) for system fonts when available |
| **PNG Codec (`png.rs`)** | Minimal pure-Rust RFC 1950/1951 PNG encoder (for headless screenshots) and PNG decoder (for `<img>` rendering), zero external image crates |

---

## 6. `honeycomb-blink` — Pure-Rust Blink Web Engine

Models Blink's full document lifecycle: **Parse → DOM → Style → LayoutNG → Paint → Hit-Test**.

### 6.1 HTML5 Parser (`html.rs`)
- Standards-inspired HTML5 tokenizer & tree builder: DOCTYPE, void elements (`br`, `hr`, `img`, `input`, `meta`, `link`, `area`, `base`, `col`, `embed`, `param`, `source`, `track`, `wbr`), implicit closure, comments, character references (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&nbsp;`, numeric `&#...;` / `&#x...;`), raw-text elements (`<style>`, `<script>`), and outerHTML/innerHTML serialization.

### 6.2 CSS3 Engine & Cascade (`css.rs`)
- **Selectors:** Tag, `#id`, `.class`, universal `*`, attribute (`[attr]`, `[attr=v]`, `[attr^=v]`, `[attr$=v]`, `[attr*=v]`), descendant, child (`>`), adjacent sibling (`+`), general sibling (`~`), pseudo-classes (`:root`, `:hover`, `:active`, `:focus`, `:first-child`, `:last-child`, `:nth-child(...)`, `:not(...)`).
- **Cascade:** Chromium-aligned UA stylesheet, author `<style>` & inline `style=""`, `@media` queries (viewport width/height, `prefers-color-scheme`), CSS custom properties (`--var` / `var(--var, fallback)`), `!important`, exact `(a, b, c)` specificity sorting, inheritance.
- **Units & Values:** `px`, `%`, `em`, `rem`, `vw`, `vh`, `auto`, `calc(...)`, named colors, `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`, `rgb()`/`rgba()`/`hsl()`, `linear-gradient()`/`radial-gradient()`.

### 6.3 DOM & Live `solid-v8` Bindings (`dom.rs`, `bindings.rs`)
- Live mutable DOM tree bridged directly to `solid-v8`:
  - `document`: `getElementById`, `querySelector`, `querySelectorAll`, `getElementsByTagName`, `getElementsByClassName`, `createElement`, `createTextNode`, `head`, `body`, `documentElement`, `title`, `URL`, `cookie`, `addEventListener`.
  - `Element`: `id`, `className`, `classList`, `tagName`, `innerHTML`, `outerHTML`, `textContent`, `value`, `getAttribute`/`setAttribute`/`removeAttribute`/`hasAttribute`, `appendChild`/`removeChild`/`insertBefore`/`replaceChild`, `children`/`parentNode`, `style` proxy, `getBoundingClientRect`, `click`, `focus`, `addEventListener`/`dispatchEvent`.
  - `window`: `innerWidth`, `innerHeight`, `devicePixelRatio`, `location`, `history`, `navigator`, `localStorage`, `sessionStorage`, `fetch`, `requestAnimationFrame`, `setTimeout`, `console`, `performance.now`.

### 6.4 LayoutNG-Style Layout Engine (`layout.rs`)
- **Formatting Contexts:** Block layout (margin collapsing, `margin: auto` centering, percentages, `box-sizing: border-box|content-box`), Inline layout (word wrapping, line boxes, font metrics, `inline-block`, `text-align`), Flexbox (`row`/`column`, `justify-content`, `align-items`, `flex-grow`/`shrink`/`basis`, `gap`, `flex-wrap`), CSS Grid (`grid-template-columns` with `px`/`fr`/`repeat()`, `gap`), and Positioned layout (`relative`, `absolute`, `fixed`, `z-index`).
- **Hit-Testing:** Exact geometric hit-test (`hit_test(x, y) -> Option<NodeId>`) for mouse hover, clicks, link navigation, form focus, and cursor changes.

### 6.5 Paint (`paint.rs`)
- Walks the layout tree in CSS stacking order, emitting `SkPicture` commands for backgrounds, gradients, borders, rounded corners, box shadows, text runs, images, inline `<svg>`, form controls (`<input>`, `<button>`), scrollbars, and focus rings.

---

## 7. `honeycomb-chromium` — Browser Shell, Networking & Headless CDP

Models Chromium's process/service boundaries:

1. **Browser & Tab Controller (`browser.rs`, `tab.rs`):**
   - Multi-tab management, navigation history (`back`, `forward`, `reload`), URL parser & relative resolver, built-in internal pages (`honeycomb://newtab`, `honeycomb://version`, `about:blank`), `data:` URIs, `file://` URLs, cookie jar, origin tracking.
2. **Browser Chrome (`chrome.rs`):**
   - Clean, lightweight vector-rendered chrome drawn via `honeycomb-skia` onto the `solid-ui` surface (tab strip, Back/Forward/Reload buttons, editable address bar with focus & text selection, loading bar, status bar). Automatically disabled in headless/embedded viewport-only mode.
3. **Network Service & Security (`net.rs`, `security.rs`):**
   - Pluggable `NetworkTransport` trait (so Solid embedders can inject `solid_core::NetworkTunnel` with SSRF filtering and byte metering!).
   - **Explicit Cross-Platform TLS Strategy:**
     - **macOS:** Native `NSURLSession` / `Security.framework` (strict system trust-store certificate validation, TLS 1.2/1.3, 0 KB binary overhead).
     - **Windows:** Native WinHTTP / SChannel (`winhttp.dll`, strict OS certificate store validation, 0 KB binary overhead).
     - **Linux:** Dynamic `libssl.so.3` (OpenSSL 3) / system TLS bridge for dynamic `< 4 MB` builds, plus an optional `--features rustls-tls` Cargo build mode for fully static/musl single-binary distribution.
   - **Strict Network Hardening:** Enforces strict TLS certificate validation (no silent ignore), bounded redirect count (max 10) with HTTPS→HTTP downgrade blocking, and **DNS rebinding / SSRF protection** (blocks loopback `127.0.0.0/8`, `::1`, RFC1918 private ranges, link-local `169.254.0.0/16`, `fc00::/7` from public web origins).
4. **Renderer Isolation & Origin Security (`security.rs`):**
   - **True Renderer Isolation:** Rather than relying solely on in-process Rust module boundaries, Honeycomb supports per-origin / per-tab isolation via:
     1. **Solid WASI Preview 2 Sandbox Workers (`CapabilityCeiling::sandboxed()`, `NetPolicy::Tunnel`/`Deny`, isolated `MemFs`, fuel/epoch/memory caps)** when running under Solid (`honeycomb-solid-guest`).
     2. **Dedicated OS renderer subprocess / sandboxed worker threads** with per-origin `Isolate` + `OriginContext` separation so untrusted sites cannot share JS heap, cookies, or storage.
   - **Web Security Model:** Enforces **Same-Origin Policy (SOP)** (`(scheme, host, port)` tuple checks for DOM/storage/cookies), **CORS** (`Access-Control-Allow-Origin`, preflight, credentials checks on `fetch`), **Content Security Policy (CSP)** (`default-src`, `script-src`, `style-src`, `img-src`, `connect-src`, `'unsafe-inline'` enforcement), and **Secure Contexts** (`https://`, `localhost`, `127.0.0.1`, `honeycomb://`).
5. **Chrome DevTools Protocol (`cdp.rs`) & Authenticated Access:**
   - Explicit CDP compatibility matrix: `Page.navigate`, `Page.captureScreenshot`, `Page.reload`, `Runtime.evaluate`, `DOM.getDocument`, `DOM.getOuterHTML`, `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`, `Emulation.setDeviceMetricsOverride`, `Security.getOriginInfo`.
   - Remote CDP server binds to `127.0.0.1` by default and requires **bearer token authentication** (`--cdp-token` / auto-generated 256-bit random token) on every request to prevent unauthorized local/remote browser takeover.

---

## 8. Conformance, Text Rendering, Fuzzing & Quality Gates

1. **JavaScript Conformance (Test262):** Automated Test262 harness runner publishing per-feature pass/skip/fail reports across ES5–ES2024 categories (`language/expressions`, `language/statements`, `built-ins/Array`, `built-ins/JSON`, `built-ins/Promise`, etc.).
2. **Web Compatibility (WPT):** Web Platform Tests subset runner (`dom/`, `html/`, `css/css-flexbox/`, `css/css-grid/`, `fetch/`, `content-security-policy/`) with tracked pass-rate scorecards in CI.
3. **Interpreter vs Compiled Solid-IR Differential Testing:** Randomized and corpus-driven differential tests comparing `solid-v8` Ignition VM execution against compiled Solid-IR / Wasm execution to guarantee bit-exact equivalence on compiled kernels.
4. **Text Rendering Roadmap (Unicode, BiDi & Font Fallback):** Built-in Latin/UI fallback font + pure-Rust TrueType `.ttf` parser in Phase 1, progressing to full Unicode UAX #9 bidirectional (BiDi) reordering, UAX #14 line breaking, OpenType `GSUB`/`GPOS` shaping, and OS font-fallback chains (CoreText / DirectWrite / Fontconfig).
5. **Continuous Parser Fuzzing:** Dedicated `cargo-fuzz` / libFuzzer targets for all untrusted input boundaries: HTML5 tokenizer/tree-builder, CSS3 parser/selector engine, `solid-v8` lexer/parser/bytecode compiler, PNG image decoder, and `.ttf` font parser — guaranteeing zero panics and bounded memory on arbitrary byte inputs.

---

## 8. Embedding, CLI, Solid-IR & Packaging

### 8.1 Embeddable Library (`honeycomb-embed`)
- **Rust API:**
  ```rust
  let mut browser = Honeycomb::headless(1280, 800)?;
  browser.goto("https://example.com")?;
  let title = browser.title();
  let sum = browser.eval_js("document.querySelectorAll('a').length")?;
  let png_bytes = browser.screenshot_png()?;
  ```
- **C ABI (`extern "C"`):** `hc_browser_new_headless`, `hc_browser_free`, `hc_browser_set_html`, `hc_browser_goto`, `hc_browser_eval_js`, `hc_browser_dump_dom`, `hc_browser_screenshot_png` — embeddable from C, C++, Swift, Go, Python, or Zig.

### 8.2 Unified `honeycomb` CLI (`< 4 MB` native binary)
```bash
honeycomb [url]                                         # Native desktop browser via solid-ui
honeycomb --headless <url> --screenshot page.png        # Headless screenshot
honeycomb --headless <url> --dump-dom                   # Render + execute JS + print DOM
honeycomb --headless <url> --eval "document.title"      # Evaluate JS in page context
honeycomb --cdp-port 9222                               # Headless DevTools JSON-RPC server
honeycomb v8 -e "const x = [1,2,3].map(n => n*2); x"    # Run JS directly on solid-v8
honeycomb compile-ir app.js -o app.solid [--emit-ir]    # Compile JS -> Solid-IR -> .solid / Wasm
```

### 8.3 Solid-IR, `.solid` & Native Builds
- **`crates/honeycomb-solid-guest`**: Compiles to `wasm32-wasip2` and packages into `honeycomb.solid` via `solid build` / `solid pkg` (`solid.toml`).
- **`solid-v8` Solid-IR tier**: Compiles JavaScript directly to Solid canonical IR (`solid-ir`) and valid `SOLID01\0` `.solid` Wasm artifacts that feed into `solid run` and `solid-native-asm` for zero-LLVM native machine-code executables.
- **Native Size Budget (`< 4 MB`):**
  - Zero `wasmtime` / `tokio` / `winit` / `wgpu` / `openssl` / `reqwest` / `serde` / `clap` bloat in the native `honeycomb` binary.
  - Release profile: `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
  - Target stripped binary size: **~0.8 – 2.0 MB** (strictly verified `< 4 MB`).

### 8.4 Installation (`scripts/install.sh`)
- Supports one-line installation to `~/.local/bin/honeycomb` (building from local checkout or downloading prebuilt release binary) plus `solid pkg` bundle installation.

---

## 9. Verification & Acceptance Criteria

1. **`solid-ui` Extensions:** Headless surface + input/clipboard unit tests pass in zero-dependency `native-os` mode AND full `solid-wasm` host mode.
2. **`solid-v8`:** Lexer, parser, Ignition bytecode VM, Hidden Classes/IC, GC, closures, classes, JSON, Promises, fuel metering, AND Solid-IR / `.wasm` / `.solid` emission all pass unit & integration tests.
3. **`honeycomb-skia`:** Antialiased paths, rounded rects, gradients, alpha blending, text rendering, and PNG round-trip encoding/decoding pass tests.
4. **`honeycomb-blink`:** HTML5 parsing, CSS3 cascade/variables/media queries, Block/Inline/Flexbox/Grid layout, DOM mutation from `solid-v8` scripts, hit-testing, and Skia painting pass end-to-end tests.
5. **`honeycomb-chromium` & `honeycomb-embed`:** Headless navigation, JS execution, click/type automation, PNG screenshot generation, C ABI, and CDP JSON-RPC commands verified end-to-end.
6. **Solid & Size Budget:** `wasm32-wasip2` guest builds cleanly into `honeycomb.solid`, Solid-IR compilation emits valid `.solid` artifacts, and stripped release `honeycomb` native executable is verified **< 4 MB**.
