//! Honeycomb Browser CLI — Native `solid-ui` Desktop Browser, Headless Automation,
//! Authenticated CDP Server, `solid-v8` Runner, and Solid-IR / `.solid` Compiler.
//!
//! Zero heavy CLI/runtime dependencies (`< 4 MB` stripped native binary).

use honeycomb_chromium::{serve_cdp, Browser, BrowserConfig};
use solid_v8::{Isolate, IsolateConfig, SolidIrModule};
use std::env;
use std::fs;
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = "Honeycomb 0.1.0 (Solid / Blink / Skia / solid-v8)";

fn print_help() {
    println!(
        r#"{VERSION}

USAGE:
  honeycomb [URL] [OPTIONS]                     Launch native desktop browser (solid-ui)
  honeycomb --headless [URL] [OPTIONS]          Run completely headless (screenshot / DOM / JS)
  honeycomb --cdp-port <PORT> [OPTIONS]         Start authenticated CDP JSON-RPC server
  honeycomb v8 [-e <CODE> | <FILE.js>]          Execute JavaScript on solid-v8
  honeycomb compile-ir <FILE.js | -e <CODE>>    Compile JS to Solid-IR / .wasm / .solid

OPTIONS:
  --headless                 Run without OS window (HeadlessSurfaceBackend)
  --width <PX>               Viewport width (default: 1200)
  --height <PX>              Viewport height (default: 800)
  --no-chrome                Hide browser toolbar/tabs (app/kiosk viewport mode)
  --html <MARKUP>            Load inline HTML markup directly
  --screenshot <PATH.png>    Render page and write PNG screenshot
  --dump-dom                 Print final serialized DOM after JS execution
  --eval <JS>                Evaluate JS expression in page context and print result
  --cdp-port <PORT>          Bind authenticated CDP server on 127.0.0.1:<PORT>
  --cdp-token <TOKEN>        Bearer token for CDP auth (auto-generated if omitted)
  --emit-ir                  Print canonical Solid-IR text (with compile-ir)
  --emit-wasm <PATH.wasm>    Write raw core WebAssembly binary (with compile-ir)
  -o, --output <PATH.solid>  Write SOLID01 .solid artifact (with compile-ir)
  -V, --version              Show version
  -h, --help                 Show this help
"#
    );
}

fn main() {
    if let Err(err) = run() {
        eprintln!("honeycomb: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("{VERSION}");
        return Ok(());
    }

    if let Some(first) = args.first().map(|s| s.as_str()) {
        if first == "v8" {
            return run_v8(&args[1..]);
        }
        if first == "compile-ir" {
            return run_compile_ir(&args[1..]);
        }
    }

    let mut headless = false;
    let mut show_chrome = true;
    let mut width = 1200u32;
    let mut height = 800u32;
    let mut url: Option<String> = None;
    let mut inline_html: Option<String> = None;
    let mut screenshot_path: Option<String> = None;
    let mut dump_dom = false;
    let mut eval_code: Option<String> = None;
    let mut cdp_port: Option<u16> = None;
    let mut cdp_token: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => headless = true,
            "--no-chrome" => show_chrome = false,
            "--dump-dom" => dump_dom = true,
            "--width" => {
                i += 1;
                width = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("expected integer after --width")?;
            }
            "--height" => {
                i += 1;
                height = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("expected integer after --height")?;
            }
            "--html" => {
                i += 1;
                inline_html = Some(args.get(i).cloned().ok_or("expected HTML after --html")?);
            }
            "--screenshot" => {
                i += 1;
                screenshot_path = Some(
                    args.get(i)
                        .cloned()
                        .ok_or("expected output path after --screenshot")?,
                );
            }
            "--eval" => {
                i += 1;
                eval_code = Some(args.get(i).cloned().ok_or("expected JS after --eval")?);
            }
            "--cdp-port" => {
                i += 1;
                cdp_port = Some(
                    args.get(i)
                        .and_then(|s| s.parse().ok())
                        .ok_or("expected port number after --cdp-port")?,
                );
                headless = true;
            }
            "--cdp-token" => {
                i += 1;
                cdp_token = Some(args.get(i).cloned().ok_or("expected token after --cdp-token")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' (try --help)"));
            }
            pos => {
                url = Some(pos.to_string());
            }
        }
        i += 1;
    }

    if headless {
        show_chrome = false;
    }

    let initial_url = if inline_html.is_some() {
        "about:blank".to_string()
    } else {
        url.unwrap_or_else(|| "honeycomb://newtab".to_string())
    };

    let mut browser = Browser::new(BrowserConfig {
        width,
        height,
        headless,
        show_chrome,
        initial_url,
        ..Default::default()
    })?;

    if let Some(html) = inline_html {
        browser.set_html(&html, "about:inline")?;
    }

    if let Some(js) = eval_code {
        let out = browser.eval_js(&js)?;
        println!("{out}");
    }

    if dump_dom {
        println!("{}", browser.dump_dom());
    }

    if let Some(path) = screenshot_path {
        let png = browser.screenshot_png()?;
        fs::write(&path, &png).map_err(|e| format!("failed to write screenshot '{path}': {e}"))?;
        eprintln!(
            "[honeycomb] wrote {}x{} screenshot to {} ({} bytes)",
            width,
            height,
            path,
            png.len()
        );
    }

    if let Some(port) = cdp_port {
        let token = cdp_token.unwrap_or_else(generate_ephemeral_token);
        println!("HONEYCOMB_CDP_TOKEN={token}");
        return serve_cdp(&mut browser, &format!("127.0.0.1:{port}"), &token);
    }

    if !headless {
        browser.run_event_loop()?;
    }
    Ok(())
}

fn run_v8(args: &[String]) -> Result<(), String> {
    let mut source = String::new();
    let mut filename = "<cli>".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-e" | "--eval" => {
                i += 1;
                source = args.get(i).cloned().ok_or("expected JS code after -e")?;
            }
            path => {
                filename = path.to_string();
                source = fs::read_to_string(path)
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
            }
        }
        i += 1;
    }
    if source.is_empty() {
        return Err("usage: honeycomb v8 [-e <CODE> | <FILE.js>]".into());
    }
    let mut iso = Isolate::new(IsolateConfig::default()).map_err(|e| e.to_string())?;
    let val = iso.eval(&source, &filename).map_err(|e| e.to_string())?;
    for line in iso.console_output() {
        println!("{line}");
    }
    if !matches!(val, solid_v8::JsValue::Undefined) {
        println!("{}", iso.to_string(&val));
    }
    Ok(())
}

fn run_compile_ir(args: &[String]) -> Result<(), String> {
    let mut source = String::new();
    let mut mod_name = "script".to_string();
    let mut emit_ir = false;
    let mut out_solid: Option<String> = None;
    let mut out_wasm: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-e" => {
                i += 1;
                source = args.get(i).cloned().ok_or("expected JS code after -e")?;
            }
            "--emit-ir" => emit_ir = true,
            "-o" | "--output" => {
                i += 1;
                out_solid = Some(args.get(i).cloned().ok_or("expected path after -o")?);
            }
            "--emit-wasm" => {
                i += 1;
                out_wasm = Some(args.get(i).cloned().ok_or("expected path after --emit-wasm")?);
            }
            path => {
                mod_name = std::path::Path::new(path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("script")
                    .to_string();
                source = fs::read_to_string(path)
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
            }
        }
        i += 1;
    }
    if source.is_empty() {
        return Err("usage: honeycomb compile-ir <FILE.js | -e <CODE>> [--emit-ir] [-o out.solid] [--emit-wasm out.wasm]".into());
    }
    let ir = SolidIrModule::compile_js(&source, &mod_name).map_err(|e| e.to_string())?;
    if emit_ir || (out_solid.is_none() && out_wasm.is_none()) {
        print!("{}", ir.to_ir_text());
    }
    if let Some(wp) = out_wasm {
        let wasm = ir.emit_core_wasm();
        fs::write(&wp, &wasm).map_err(|e| format!("failed to write '{wp}': {e}"))?;
        eprintln!("[solid-v8] emitted core wasm -> {wp} ({} bytes)", wasm.len());
    }
    if let Some(sp) = out_solid {
        let solid = ir.emit_solid_artifact();
        fs::write(&sp, &solid).map_err(|e| format!("failed to write '{sp}': {e}"))?;
        eprintln!("[solid-v8] emitted .solid artifact -> {sp} ({} bytes)", solid.len());
    }
    Ok(())
}

fn generate_ephemeral_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = process::id() as u128;
    let mut x = nanos ^ (pid << 64) ^ 0x9E37_79B9_7F4A_7C15_CAFE_BABE_1234_5678u128;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    format!("hc_{x:032x}")
}
