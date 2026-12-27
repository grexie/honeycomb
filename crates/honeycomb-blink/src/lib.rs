//! `honeycomb-blink` — Pure-Rust Blink-architecture web engine for Honeycomb.

pub mod bindings;
pub mod css;
pub mod dom;
pub mod esm;
pub mod html;
pub mod layout;
pub mod paint;
pub mod webgl_bindings;

use bindings::{dispatch_dom_event, install_dom_bindings, EventRegistry, ResourceFetcher};
use css::{compute_styles, ComputedStyle};
use dom::{Document, NodeId};
use html::parse_html;
use layout::{build_layout, LayoutBox};
use paint::paint_layout;
use webgl_bindings::CanvasRegistry;
use honeycomb_skia::{SkColor, SkImage, SkSurface};
use solid_v8::{Isolate, IsolateConfig, V8Error};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Complete Blink Web Page engine combining HTML5, CSS3, DOM, `solid-v8`, WebGL/2D Canvas, LayoutNG, and Skia Paint.
pub struct BlinkPage {
    pub doc: Rc<RefCell<Document>>,
    pub events: Rc<RefCell<EventRegistry>>,
    pub canvases: Rc<RefCell<CanvasRegistry>>,
    pub isolate: Isolate,
    pub external_stylesheets: Vec<String>,
    pub images: HashMap<String, SkImage>,
    pub styles: Vec<ComputedStyle>,
    pub layout_tree: Option<LayoutBox>,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub scroll_y: f32,
}

impl BlinkPage {
    pub fn new(width: u32, height: u32) -> Result<Self, V8Error> {
        let doc = Rc::new(RefCell::new(Document::new()));
        let events = Rc::new(RefCell::new(EventRegistry::default()));
        let canvases = Rc::new(RefCell::new(CanvasRegistry::default()));
        let mut isolate = Isolate::new(IsolateConfig::default())?;
        install_dom_bindings(
            &mut isolate,
            doc.clone(),
            events.clone(),
            canvases.clone(),
            (width, height),
        )?;
        Ok(Self {
            doc,
            events,
            canvases,
            isolate,
            external_stylesheets: Vec::new(),
            images: HashMap::new(),
            styles: Vec::new(),
            layout_tree: None,
            viewport_w: width.max(1),
            viewport_h: height.max(1),
            scroll_y: 0.0,
        })
    }

    pub fn set_fetcher(&mut self, fetcher: ResourceFetcher) {
        self.events.borrow_mut().fetcher = Some(fetcher);
    }

    pub fn set_interrupt_hook(&mut self, hook: Option<Rc<dyn Fn() -> bool>>) {
        self.events.borrow_mut().interrupt_hook = hook.clone();
        self.isolate.set_interrupt_hook(hook);
    }

    pub fn has_animation_frames(&self) -> bool {
        !self.events.borrow().raf_callbacks.is_empty()
    }

    pub fn tick_animation_frames(&mut self, timestamp_ms: f64) {
        let cbs = std::mem::take(&mut self.events.borrow_mut().raf_callbacks);
        let debug = std::env::var("HONEYCOMB_DEBUG_JS").is_ok();
        if debug && !cbs.is_empty() {
            eprintln!("[raf tick] t={timestamp_ms:.1}ms count={}", cbs.len());
        }
        for (_, cb) in cbs {
            let res = self.isolate.call_value(
                cb,
                solid_v8::JsValue::Undefined,
                &[solid_v8::JsValue::from_f64(timestamp_ms)],
            );
            if let Err(e) = res {
                if debug {
                    eprintln!("[raf err] {e}");
                }
            }
        }
        for _ in 0..8 {
            let _ = self.isolate.drain_microtasks();
            let _ = self.isolate.run_due_timers(50);
            let _ = self.isolate.drain_microtasks();
        }
        self.doc.borrow_mut().dirty = true;
    }

    pub fn add_stylesheet(&mut self, css: String) {
        self.external_stylesheets.push(css);
        self.doc.borrow_mut().dirty = true;
    }

    pub fn register_image(&mut self, src: String, image: SkImage) {
        self.images.insert(src, image);
        self.doc.borrow_mut().dirty = true;
    }

    pub fn stylesheet_hrefs(&self) -> Vec<String> {
        self.doc
            .borrow()
            .nodes
            .iter()
            .filter(|n| {
                if n.tag() != Some("link") {
                    return false;
                }
                if n.attr("disabled").is_some() {
                    return false;
                }
                let is_ss = n
                    .attr("rel")
                    .map(|r| r.split_whitespace().any(|w| w.eq_ignore_ascii_case("stylesheet")))
                    .unwrap_or(false);
                if !is_ss {
                    return false;
                }
                if let Some(media) = n.attr("media") {
                    if !css::eval_media_query(media, self.viewport_w as f32, self.viewport_h as f32) {
                        return false;
                    }
                }
                true
            })
            .filter_map(|n| n.attr("href").map(|s| s.to_string()))
            .collect()
    }

    pub fn image_srcs(&self) -> Vec<String> {
        let mut urls: Vec<String> = self
            .doc
            .borrow()
            .nodes
            .iter()
            .filter(|n| n.tag() == Some("img"))
            .filter_map(|n| n.attr("src").map(|s| s.to_string()))
            .collect();
        for st in &self.styles {
            if let Some(ref u) = st.mask_image {
                if !urls.contains(u) {
                    urls.push(u.clone());
                }
            }
        }
        urls
    }

    pub fn script_srcs(&self) -> Vec<(NodeId, String)> {
        let doc = self.doc.borrow();
        let mut sync_scripts = Vec::new();
        let mut deferred_scripts = Vec::new();
        for n in &doc.nodes {
            if n.tag() != Some("script") {
                continue;
            }
            if matches!(
                n.attr("type").map(|t| t.to_ascii_lowercase()).as_deref(),
                Some("application/ld+json" | "application/json" | "importmap")
            ) {
                continue;
            }
            if let Some(src) = n.attr("src") {
                if n.attr("defer").is_some() || n.attr("async").is_some() {
                    deferred_scripts.push((n.id, src.to_string()));
                } else {
                    sync_scripts.push((n.id, src.to_string()));
                }
            }
        }
        // HTML5 §4.12.1.1: parser-blocking scripts execute before deferred/async scripts.
        sync_scripts.extend(deferred_scripts);
        sync_scripts
    }

    pub fn exec_external_script(
        &mut self,
        nid: Option<NodeId>,
        code: &str,
        name: &str,
    ) -> Result<(), V8Error> {
        let is_module = nid
            .and_then(|id| {
                self.doc
                    .borrow()
                    .nodes
                    .get(id)
                    .and_then(|n| n.attr("type"))
                    .map(|t| t.eq_ignore_ascii_case("module"))
            })
            .unwrap_or(false)
            || esm::looks_like_es_module(code);
        self.doc.borrow_mut().current_script = nid;
        let res = if is_module {
            let fetcher = self.events.borrow().fetcher.clone();
            let mut loaded = std::collections::HashSet::new();
            esm::eval_es_module(&mut self.isolate, fetcher.as_ref(), &mut loaded, name, code)
        } else {
            self.isolate.eval(code, name).map(|_| ())
        };
        for _ in 0..8 {
            let _ = self.isolate.drain_microtasks();
            let _ = self.isolate.run_due_timers(50);
            let _ = self.isolate.drain_microtasks();
        }
        self.doc.borrow_mut().current_script = None;
        self.doc.borrow_mut().dirty = true;
        res
    }

    pub fn scroll_to_anchor(&mut self, fragment: &str) {
        self.ensure_layout();
        let target_id = fragment.trim_start_matches('#');
        let nid = self.doc.borrow().get_element_by_id(target_id);
        if let (Some(nid), Some(ref tree)) = (nid, &self.layout_tree) {
            if let Some(r) = tree.find_rect(nid) {
                self.scroll_y = r.y.max(0.0);
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport_w = width.max(1);
        self.viewport_h = height.max(1);
        self.isolate.set_global("innerWidth", solid_v8::JsValue::Smi(self.viewport_w as i32));
        self.isolate.set_global("innerHeight", solid_v8::JsValue::Smi(self.viewport_h as i32));
        let ros = self.events.borrow().resize_observers.clone();
        if !ros.is_empty() {
            if let Ok(entries) = self.isolate.heap.alloc(solid_v8::ObjectKind::Array(Vec::new()), None) {
                for cb in ros {
                    let _ = self.isolate.call_value(
                        cb,
                        solid_v8::JsValue::Undefined,
                        &[solid_v8::JsValue::Object(entries)],
                    );
                }
            }
        }
        let _ = dispatch_dom_event(
            &mut self.isolate,
            &self.doc,
            &self.events,
            &self.canvases,
            0,
            "resize",
        );
        self.doc.borrow_mut().dirty = true;
    }

    /// Loads HTML into a fresh DOM + fresh `solid-v8` Isolate, executes inline `<script>` blocks,
    /// and computes initial styles + layout.
    pub fn load_html(&mut self, html: &str, url: &str) -> Result<(), V8Error> {
        let parsed = parse_html(html, url);
        let scripts: Vec<String> = parsed
            .nodes
            .iter()
            .filter(|n| {
                n.tag() == Some("script")
                    && n.attr("src").is_none()
                    && !matches!(
                        n.attr("type").map(|t| t.to_ascii_lowercase()).as_deref(),
                        Some("application/ld+json" | "application/json" | "importmap")
                    )
            })
            .map(|n| parsed.text_content(n.id))
            .filter(|s| !s.trim().is_empty())
            .collect();

        let prev_storage = self.events.borrow().local_storage.clone();
        let prev_fetcher = self.events.borrow().fetcher.clone();
        let prev_hook = self.events.borrow().interrupt_hook.clone();
        self.doc = Rc::new(RefCell::new(parsed));
        self.events = Rc::new(RefCell::new(EventRegistry {
            local_storage: prev_storage,
            fetcher: prev_fetcher,
            interrupt_hook: prev_hook.clone(),
            ..Default::default()
        }));
        self.canvases = Rc::new(RefCell::new(CanvasRegistry::default()));
        self.isolate = Isolate::new(IsolateConfig::default())?;
        self.isolate.set_interrupt_hook(prev_hook);
        install_dom_bindings(
            &mut self.isolate,
            self.doc.clone(),
            self.events.clone(),
            self.canvases.clone(),
            (self.viewport_w, self.viewport_h),
        )?;
        self.external_stylesheets.clear();
        self.images.clear();
        self.scroll_y = 0.0;

        for (idx, code) in scripts.iter().enumerate() {
            let _ = self.isolate.eval(code, &format!("<script#{idx}>"));
        }
        let _ = self.isolate.run_pending_timers();
        self.ensure_layout();
        Ok(())
    }

    pub fn eval_js(&mut self, code: &str) -> Result<String, V8Error> {
        let v = self.isolate.eval(code, "<eval>")?;
        self.ensure_layout();
        Ok(self.isolate.to_string(&v))
    }

    pub fn ensure_layout(&mut self) {
        if self.doc.borrow().dirty || self.layout_tree.is_none() {
            let doc_ref = self.doc.borrow();
            let vw = self.viewport_w as f32;
            let vh = self.viewport_h as f32;
            self.styles = compute_styles(&doc_ref, &self.external_stylesheets, vw, vh);
            self.layout_tree = Some(build_layout(&doc_ref, &self.styles, &self.images, vw, vh));
            drop(doc_ref);
            self.doc.borrow_mut().dirty = false;
        }
    }

    /// Renders the current page into `surface` at logical `y_offset` and HiDPI `scale_factor`.
    pub fn render_into(&mut self, surface: &mut SkSurface, y_offset: f32, scale_factor: f32) {
        self.ensure_layout();
        let Some(ref tree) = self.layout_tree else { return };
        let doc_ref = self.doc.borrow();
        let bg = self
            .styles
            .get(tree.node_id)
            .map(|s| s.background_color)
            .filter(|c| c.a > 0)
            .unwrap_or(SkColor::WHITE);
        let canvas_imgs = self.canvases.borrow_mut().snapshot_images();
        // Sync any dynamically JS-loaded <img> elements into the page image cache
        {
            let ev = self.events.borrow();
            for (&nid, img) in &ev.loaded_images {
                if let Some(src) = doc_ref.nodes.get(nid).and_then(|n| n.attr("src")) {
                    if !self.images.contains_key(src) {
                        self.images.insert(src.to_string(), img.clone());
                    }
                }
            }
        }
        let pic = paint_layout(
            &doc_ref,
            &self.styles,
            &self.images,
            &canvas_imgs,
            tree,
            self.scroll_y,
            self.viewport_h as f32,
        );
        let mut canvas = surface.canvas();
        canvas.save();
        if scale_factor != 1.0 {
            canvas.scale(scale_factor, scale_factor);
        }
        canvas.clip_rect(honeycomb_skia::SkRect::from_xywh(
            0.0,
            y_offset,
            self.viewport_w as f32,
            self.viewport_h as f32,
        ));
        canvas.translate(0.0, y_offset);
        canvas.draw_rect(
            honeycomb_skia::SkRect::from_xywh(0.0, 0.0, self.viewport_w as f32, self.viewport_h as f32),
            &honeycomb_skia::SkPaint::fill(bg),
        );
        pic.replay(&mut canvas);
        canvas.restore();
    }

    /// Captures a full-document `SkPicture` snapshot `(picture, bg_color, max_scroll)`
    /// so the browser compositor can smoothly scroll and present frames even while JS is executing.
    pub fn snapshot_full_picture(&mut self) -> Option<(honeycomb_skia::SkPicture, SkColor, f32)> {
        self.ensure_layout();
        let tree = self.layout_tree.as_ref()?;
        let doc_ref = self.doc.borrow();
        let bg = self
            .styles
            .get(tree.node_id)
            .map(|s| s.background_color)
            .filter(|c| c.a > 0)
            .unwrap_or(SkColor::WHITE);
        let canvas_imgs = self.canvases.borrow_mut().snapshot_images();
        let pic = paint_layout(
            &doc_ref,
            &self.styles,
            &self.images,
            &canvas_imgs,
            tree,
            0.0,
            1_000_000.0,
        );
        let max_scroll = (tree.rect.height - self.viewport_h as f32).max(0.0);
        Some((pic, bg, max_scroll))
    }

    pub fn render_surface(&mut self) -> SkSurface {
        let mut surface = SkSurface::new(self.viewport_w, self.viewport_h);
        self.render_into(&mut surface, 0.0, 1.0);
        surface
    }

    pub fn hit_test(&mut self, x: f32, y: f32) -> Option<NodeId> {
        self.ensure_layout();
        self.layout_tree
            .as_ref()
            .and_then(|t| t.hit_test(x, y + self.scroll_y))
    }

    /// Clicks at viewport `(x, y)`. Returns optional `<a href="...">` link target to navigate to.
    pub fn click_at(&mut self, x: f32, y: f32) -> Option<String> {
        let hit = self.hit_test(x, y)?;
        self.click_node(hit)
    }

    pub fn click_selector(&mut self, selector: &str) -> bool {
        let found = self.doc.borrow().query_selector(selector);
        if let Some(nid) = found {
            let _ = self.click_node(nid);
            true
        } else {
            false
        }
    }

    pub fn click_node(&mut self, nid: NodeId) -> Option<String> {
        // Focus input if clicked
        let mut cur = Some(nid);
        let mut href = None;
        while let Some(id) = cur {
            let d = self.doc.borrow();
            if let Some(n) = d.nodes.get(id) {
                if n.tag() == Some("input") {
                    drop(d);
                    self.doc.borrow_mut().focused_node = Some(id);
                    self.doc.borrow_mut().dirty = true;
                    break;
                }
                if n.tag() == Some("a") {
                    if let Some(h) = n.attr("href") {
                        href = Some(h.to_string());
                    }
                }
                cur = n.parent;
            } else {
                break;
            }
        }
        let _ = dispatch_dom_event(
            &mut self.isolate,
            &self.doc,
            &self.events,
            &self.canvases,
            nid,
            "click",
        );
        self.ensure_layout();
        if let Some(nav) = self.events.borrow_mut().pending_nav.take() {
            return Some(nav);
        }
        href
    }

    pub fn type_into(&mut self, selector: &str, text: &str) -> bool {
        let Some(nid) = self.doc.borrow().query_selector(selector) else {
            return false;
        };
        let mut cur = self.doc.borrow().input_value(nid);
        cur.push_str(text);
        self.doc.borrow_mut().set_input_value(nid, cur);
        let _ = dispatch_dom_event(
            &mut self.isolate,
            &self.doc,
            &self.events,
            &self.canvases,
            nid,
            "input",
        );
        self.ensure_layout();
        true
    }

    pub fn scroll_by(&mut self, dy: f32) {
        let max_scroll = self
            .layout_tree
            .as_ref()
            .map(|t| (t.rect.height - self.viewport_h as f32).max(0.0))
            .unwrap_or(0.0);
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, max_scroll);
    }

    pub fn title(&self) -> String {
        self.doc.borrow().title()
    }

    pub fn url(&self) -> String {
        self.doc.borrow().url.clone()
    }

    pub fn dump_dom(&self) -> String {
        self.doc.borrow().outer_html(0)
    }

    pub fn console_logs(&self) -> &[String] {
        self.isolate.console_output()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_css_v8_dom_mutation_layout_and_paint() {
        let mut page = BlinkPage::new(800, 600).unwrap();
        page.load_html(
            r#"<!DOCTYPE html>
            <html>
            <head>
                <title>Honeycomb Test</title>
                <style>
                    :root { --accent: #f59e0b; }
                    body { background: #111827; color: #f9fafb; padding: 24px; }
                    .card { display: flex; gap: 12px; padding: 16px; background: var(--accent); border-radius: 12px; }
                </style>
            </head>
            <body>
                <h1 id="heading">Hello</h1>
                <div class="card">
                    <button id="btn">Click</button>
                    <span id="out">0</span>
                </div>
                <script>
                    let count = 0;
                    const btn = document.getElementById("btn");
                    const out = document.getElementById("out");
                    btn.addEventListener("click", () => {
                        count += 1;
                        out.textContent = "clicks:" + count;
                        document.title = "Clicked " + count;
                    });
                    document.getElementById("heading").textContent = "Honeycomb Ready";
                </script>
            </body>
            </html>"#,
            "https://honeycomb.test/",
        )
        .unwrap();

        assert_eq!(page.title(), "Honeycomb Test");
        assert!(page.dump_dom().contains("Honeycomb Ready"));

        assert!(page.click_selector("#btn"));
        assert!(page.click_selector("#btn"));
        assert_eq!(page.title(), "Clicked 2");
        assert!(page.dump_dom().contains("clicks:2"));

        let surface = page.render_surface();
        assert_eq!(surface.width, 800);
        assert_eq!(surface.height, 600);
        // Dark background pixel
        assert_eq!(surface.pixel(2, 2), SkColor::rgb(17, 24, 39));
        let png = surface.encode_png().unwrap();
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn renders_live_webgl_canvas_from_javascript() {
        let mut page = BlinkPage::new(128, 128).unwrap();
        let html = r#"<html><body style="margin:0;background:#000">
            <canvas id="gl" width="128" height="128"></canvas>
            <script>
                var c = document.getElementById('gl');
                var gl = c.getContext('webgl2');
                gl.clearColor(0.0, 0.0, 0.0, 1.0);
                gl.clear(gl.COLOR_BUFFER_BIT);
                var vs = gl.createShader(gl.VERTEX_SHADER);
                gl.shaderSource(vs, 'attribute vec2 p; void main(){ gl_Position = vec4(p, 0.0, 1.0); }');
                gl.compileShader(vs);
                var fs = gl.createShader(gl.FRAGMENT_SHADER);
                gl.shaderSource(fs, 'precision mediump float; void main(){ gl_FragColor = vec4(0.2, 0.9, 0.4, 1.0); }');
                gl.compileShader(fs);
                var prog = gl.createProgram();
                gl.attachShader(prog, vs);
                gl.attachShader(prog, fs);
                gl.linkProgram(prog);
                gl.useProgram(prog);
                var buf = gl.createBuffer();
                gl.bindBuffer(gl.ARRAY_BUFFER, buf);
                gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, 0, 1]), gl.STATIC_DRAW);
                var loc = gl.getAttribLocation(prog, 'p');
                gl.enableVertexAttribArray(loc);
                gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
                gl.drawArrays(gl.TRIANGLES, 0, 3);
            </script>
        </body></html>"#;
        page.load_html(html, "https://example.com").unwrap();
        let surf = page.render_surface();
        let mid = surf.pixel(64, 64);
        assert!(mid.g > 200 && mid.r < 80, "expected green WebGL triangle at center, got {:?}", mid);
    }
}
