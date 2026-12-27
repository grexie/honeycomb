//! Portable WASI Preview 2 (`wasm32-wasip2`) Honeycomb guest component.
//!
//! Runs inside a metered, sandboxed `solid-core` worker (`solid run honeycomb.solid`)
//! with zero OS windowing dependencies, rendering HTML/CSS/JS via Blink + Skia + `solid-v8`
//! and emitting DOM / JS results / PNG dimensions deterministically.

use honeycomb_blink::BlinkPage;
use solid_v8::{Isolate, IsolateConfig, SolidIrModule};
use std::env;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("render");

    match cmd {
        "v8" => {
            let code = args
                .get(1)
                .map(|s| s.as_str())
                .unwrap_or("const nums = [1, 2, 3, 4]; nums.reduce((a, b) => a + b, 0)");
            let mut iso = Isolate::new(IsolateConfig::default()).expect("solid-v8 isolate");
            match iso.eval(code, "<solid-guest>") {
                Ok(v) => {
                    for line in iso.console_output() {
                        println!("{line}");
                    }
                    println!("{}", iso.to_string(&v));
                }
                Err(e) => eprintln!("solid-v8 error: {e}"),
            }
        }
        "compile-ir" => {
            let code = args
                .get(1)
                .map(|s| s.as_str())
                .unwrap_or("function add(a, b) { return a + b; } add(20, 22);");
            let ir = SolidIrModule::compile_js(code, "guest").expect("compile-ir");
            print!("{}", ir.to_ir_text());
        }
        _ => {
            let html = args.get(1).map(|s| s.as_str()).unwrap_or(
                r#"<!DOCTYPE html><html><head><title>Honeycomb Solid Guest</title></head><body><h1 id="t">Honeycomb WASI P2</h1><script>document.getElementById("t").textContent = "Honeycomb WASI P2 Ready";</script></body></html>"#,
            );
            let mut page = BlinkPage::new(800, 600).expect("blink page");
            page.load_html(html, "honeycomb://solid-guest")
                .expect("load_html");
            let surface = page.render_surface();
            let png = surface.encode_png().expect("encode_png");
            println!("title={}", page.title());
            println!("dom={}", page.dump_dom());
            println!("png_bytes={}", png.len());
        }
    }
}
