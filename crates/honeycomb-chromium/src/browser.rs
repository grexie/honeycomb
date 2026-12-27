//! Chromium Browser Process & Tab Controller driving Blink, Skia, `solid-v8`, and `solid-ui`.

use crate::chrome::{draw_chrome, hit_test_chrome, ChromeAction, ChromeState, CHROME_HEIGHT};
use crate::net::{resolve_url, DefaultNetworkTransport, HttpRequest, NetworkTransport};
use crate::security::{ContentSecurityPolicy, Origin};
use honeycomb_blink::BlinkPage;
use honeycomb_skia::SkSurface;
use solid_ui::{
    create_surface_backend, CursorIcon, InputEvent, InputKind, MouseButton, SurfaceBackend,
};
use std::sync::Arc;
use std::time::Duration;

pub struct BrowserConfig {
    pub width: u32,
    pub height: u32,
    pub headless: bool,
    pub show_chrome: bool,
    pub initial_url: String,
    pub transport: Arc<dyn NetworkTransport>,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            width: 1200,
            height: 800,
            headless: true,
            show_chrome: false,
            initial_url: "honeycomb://newtab".to_string(),
            transport: Arc::new(DefaultNetworkTransport::default()),
        }
    }
}

pub struct Tab {
    pub page: BlinkPage,
    pub history: Vec<String>,
    pub history_idx: usize,
    pub origin: Origin,
    pub csp: ContentSecurityPolicy,
}

impl Tab {
    fn new(width: u32, height: u32) -> Result<Self, String> {
        let page = BlinkPage::new(width, height).map_err(|e| e.to_string())?;
        Ok(Self {
            page,
            history: Vec::new(),
            history_idx: 0,
            origin: Origin::opaque(),
            csp: ContentSecurityPolicy::default(),
        })
    }

    pub fn can_go_back(&self) -> bool {
        self.history_idx > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_idx + 1 < self.history.len()
    }
}

/// Top-level Honeycomb Browser instance (supports both Headless and Native `solid-ui` Windowed modes).
pub struct Browser {
    pub surface_backend: Arc<dyn SurfaceBackend>,
    pub window_id: u64,
    pub surface: SkSurface,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub show_chrome: bool,
    pub address_text: String,
    pub address_focused: bool,
    pub transport: Arc<dyn NetworkTransport>,
    pub running: bool,
}

impl Browser {
    pub fn new(config: BrowserConfig) -> Result<Self, String> {
        let backend = create_surface_backend(config.headless);
        let window_id = backend.create_surface("Honeycomb", config.width, config.height)?;
        let content_h = if config.show_chrome {
            (config.height as f32 - CHROME_HEIGHT).max(64.0) as u32
        } else {
            config.height
        };
        let tab = Tab::new(config.width, content_h)?;
        let mut browser = Self {
            surface_backend: backend,
            window_id,
            surface: SkSurface::new(config.width, config.height),
            tabs: vec![tab],
            active_tab: 0,
            show_chrome: config.show_chrome,
            address_text: config.initial_url.clone(),
            address_focused: false,
            transport: config.transport,
            running: true,
        };
        if !config.initial_url.is_empty() {
            let _ = browser.goto(&config.initial_url);
        }
        browser.render_and_present()?;
        Ok(browser)
    }

    pub fn active(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    pub fn active_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab]
    }

    fn content_y_offset(&self) -> f32 {
        if self.show_chrome { CHROME_HEIGHT } else { 0.0 }
    }

    fn content_height(&self) -> u32 {
        if self.show_chrome {
            (self.surface.height as f32 - CHROME_HEIGHT).max(64.0) as u32
        } else {
            self.surface.height
        }
    }

    pub fn goto(&mut self, raw_url: &str) -> Result<(), String> {
        let url = normalize_input_url(raw_url);
        let req = HttpRequest {
            method: "GET".to_string(),
            url: url.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            initiator_origin: None,
        };
        let resp = self.transport.fetch(&req)?;
        let csp = resp
            .header("content-security-policy")
            .map(ContentSecurityPolicy::parse)
            .unwrap_or_default();
        let final_url = resp.url.clone();
        let html = resp.body_text();

        let tab = self.active_mut();
        tab.origin = Origin::from_url(&final_url);
        tab.csp = csp;
        tab.page
            .load_html(&html, &final_url)
            .map_err(|e| e.to_string())?;
        if tab.history.is_empty() {
            tab.history.push(final_url.clone());
            tab.history_idx = 0;
        } else if tab.history.get(tab.history_idx) != Some(&final_url) {
            tab.history.truncate(tab.history_idx + 1);
            tab.history.push(final_url.clone());
            tab.history_idx = tab.history.len() - 1;
        }
        self.address_text = final_url;
        self.address_focused = false;
        self.sync_window_title();
        self.render_and_present()
    }

    pub fn set_html(&mut self, html: &str, base_url: &str) -> Result<(), String> {
        let tab = self.active_mut();
        tab.origin = Origin::from_url(base_url);
        tab.page
            .load_html(html, base_url)
            .map_err(|e| e.to_string())?;
        self.address_text = base_url.to_string();
        self.sync_window_title();
        self.render_and_present()
    }

    pub fn back(&mut self) -> Result<(), String> {
        let url = {
            let tab = self.active_mut();
            if !tab.can_go_back() {
                return Ok(());
            }
            tab.history_idx -= 1;
            tab.history[tab.history_idx].clone()
        };
        self.load_history_url(&url)
    }

    pub fn forward(&mut self) -> Result<(), String> {
        let url = {
            let tab = self.active_mut();
            if !tab.can_go_forward() {
                return Ok(());
            }
            tab.history_idx += 1;
            tab.history[tab.history_idx].clone()
        };
        self.load_history_url(&url)
    }

    pub fn reload(&mut self) -> Result<(), String> {
        let url = self.active().page.url();
        self.load_history_url(&url)
    }

    fn load_history_url(&mut self, url: &str) -> Result<(), String> {
        let req = HttpRequest {
            method: "GET".into(),
            url: url.to_string(),
            headers: Vec::new(),
            body: Vec::new(),
            initiator_origin: None,
        };
        let resp = self.transport.fetch(&req)?;
        let html = resp.body_text();
        let final_url = resp.url.clone();
        let tab = self.active_mut();
        tab.origin = Origin::from_url(&final_url);
        tab.page
            .load_html(&html, &final_url)
            .map_err(|e| e.to_string())?;
        self.address_text = final_url;
        self.sync_window_title();
        self.render_and_present()
    }

    pub fn new_tab(&mut self, url: &str) -> Result<(), String> {
        let tab = Tab::new(self.surface.width, self.content_height())?;
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.goto(url)
    }

    pub fn close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 {
            self.running = false;
            return;
        }
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
            self.address_text = self.active().page.url();
            self.sync_window_title();
            let _ = self.render_and_present();
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        self.surface.resize(width, height);
        let ch = self.content_height();
        for tab in &mut self.tabs {
            tab.page.resize(width, ch);
        }
        self.render_and_present()
    }

    pub fn eval_js(&mut self, code: &str) -> Result<String, String> {
        let out = self.active_mut().page.eval_js(code).map_err(|e| e.to_string())?;
        self.sync_window_title();
        self.render_and_present()?;
        Ok(out)
    }

    pub fn click_selector(&mut self, selector: &str) -> Result<bool, String> {
        let clicked = self.active_mut().page.click_selector(selector);
        self.render_and_present()?;
        Ok(clicked)
    }

    pub fn type_text(&mut self, selector: &str, text: &str) -> Result<bool, String> {
        let ok = self.active_mut().page.type_into(selector, text);
        self.render_and_present()?;
        Ok(ok)
    }

    pub fn title(&self) -> String {
        self.active().page.title()
    }

    pub fn url(&self) -> String {
        self.active().page.url()
    }

    pub fn dump_dom(&self) -> String {
        self.active().page.dump_dom()
    }

    pub fn render_and_present(&mut self) -> Result<(), String> {
        let y_off = self.content_y_offset();
        if self.show_chrome {
            let tab_meta: Vec<(String, bool)> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| (t.page.title(), i == self.active_tab))
                .collect();
            let state = ChromeState {
                tabs: &tab_meta,
                address_text: &self.address_text,
                address_focused: self.address_focused,
                can_go_back: self.active().can_go_back(),
                can_go_forward: self.active().can_go_forward(),
                is_secure: self.active().origin.is_secure_context(),
                width: self.surface.width as f32,
            };
            let mut canvas = self.surface.canvas();
            draw_chrome(&mut canvas, &state);
        }
        let active_idx = self.active_tab;
        self.tabs[active_idx]
            .page
            .render_into(&mut self.surface, y_off);
        self.surface_backend.present_rgba(
            self.window_id,
            self.surface.width,
            self.surface.height,
            &self.surface.pixels,
            None,
        )
    }

    pub fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        self.render_and_present()?;
        self.surface.encode_png()
    }

    pub fn render_rgba(&mut self) -> Result<Vec<u8>, String> {
        self.render_and_present()?;
        Ok(self.surface.pixels.clone())
    }

    fn sync_window_title(&self) {
        let page_title = self.active().page.title();
        let full = if page_title.is_empty() {
            "Honeycomb".to_string()
        } else {
            format!("{page_title} — Honeycomb")
        };
        let _ = self.surface_backend.set_title(self.window_id, &full);
    }

    pub fn handle_input(&mut self, ev: InputEvent) {
        let y_off = self.content_y_offset();
        match ev.kind {
            InputKind::Close => self.running = false,
            InputKind::Resize => {
                let _ = self.resize(ev.width, ev.height);
            }
            InputKind::PointerMove => {
                if ev.y >= y_off {
                    let hit = self.active_mut().page.hit_test(ev.x, ev.y - y_off);
                    let cursor = if let Some(nid) = hit {
                        let st = self.active().page.styles.get(nid);
                        if st.map(|s| s.cursor_pointer).unwrap_or(false) {
                            CursorIcon::Pointer
                        } else {
                            CursorIcon::Default
                        }
                    } else {
                        CursorIcon::Default
                    };
                    let _ = self.surface_backend.set_cursor(self.window_id, cursor);
                } else {
                    let _ = self.surface_backend.set_cursor(self.window_id, CursorIcon::Default);
                }
            }
            InputKind::PointerDown if ev.button == Some(MouseButton::Left) => {
                if self.show_chrome && ev.y < y_off {
                    match hit_test_chrome(ev.x, ev.y, self.tabs.len(), self.surface.width as f32) {
                        ChromeAction::Back => {
                            let _ = self.back();
                        }
                        ChromeAction::Forward => {
                            let _ = self.forward();
                        }
                        ChromeAction::Reload => {
                            let _ = self.reload();
                        }
                        ChromeAction::NewTab => {
                            let _ = self.new_tab("honeycomb://newtab");
                        }
                        ChromeAction::SelectTab(i) => {
                            if i < self.tabs.len() {
                                self.active_tab = i;
                                self.address_text = self.active().page.url();
                                self.address_focused = false;
                                self.sync_window_title();
                                let _ = self.render_and_present();
                            }
                        }
                        ChromeAction::CloseTab(i) => self.close_tab(i),
                        ChromeAction::FocusAddressBar => {
                            self.address_focused = true;
                            let _ = self.render_and_present();
                        }
                        ChromeAction::None => {}
                    }
                } else {
                    self.address_focused = false;
                    let base = self.active().page.url();
                    if let Some(href) = self.active_mut().page.click_at(ev.x, ev.y - y_off) {
                        let resolved = resolve_url(&base, &href);
                        let _ = self.goto(&resolved);
                    } else {
                        let _ = self.render_and_present();
                    }
                }
            }
            InputKind::Wheel => {
                self.active_mut().page.scroll_by(ev.delta_y * 24.0);
                let _ = self.render_and_present();
            }
            InputKind::KeyDown => {
                if self.address_focused {
                    match ev.key.as_str() {
                        "Enter" => {
                            let target = self.address_text.clone();
                            let _ = self.goto(&target);
                        }
                        "Backspace" => {
                            self.address_text.pop();
                            let _ = self.render_and_present();
                        }
                        "Escape" => {
                            self.address_focused = false;
                            self.address_text = self.active().page.url();
                            let _ = self.render_and_present();
                        }
                        _ => {}
                    }
                } else {
                    let focused = self.active().page.doc.borrow().focused_node;
                    if let Some(focused) = focused {
                        if ev.key == "Backspace" {
                            let mut v = self.active().page.doc.borrow().input_value(focused);
                            v.pop();
                            self.active().page.doc.borrow_mut().set_input_value(focused, v);
                            let _ = self.render_and_present();
                        }
                    }
                }
            }
            InputKind::TextInput => {
                if self.address_focused {
                    self.address_text.push_str(&ev.text);
                    let _ = self.render_and_present();
                } else {
                    let focused = self.active().page.doc.borrow().focused_node;
                    if let Some(focused) = focused {
                        let mut v = self.active().page.doc.borrow().input_value(focused);
                        v.push_str(&ev.text);
                        self.active().page.doc.borrow_mut().set_input_value(focused, v);
                        let _ = self.render_and_present();
                    }
                }
            }
            _ => {}
        }
    }

    /// Runs the native `solid-ui` interactive desktop event loop until the window closes.
    pub fn run_event_loop(&mut self) -> Result<(), String> {
        while self.running && self.surface_backend.pump_events() {
            while let Ok(Some(ev)) = self.surface_backend.poll_input(self.window_id) {
                self.handle_input(ev);
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        let _ = self.surface_backend.destroy_surface(self.window_id);
        Ok(())
    }
}

fn normalize_input_url(raw: &str) -> String {
    let t = raw.trim();
    if t.contains("://") || t.starts_with("about:") || t.starts_with("data:") {
        t.to_string()
    } else if std::path::Path::new(t).exists() {
        let abs = std::fs::canonicalize(t).unwrap_or_else(|_| std::path::PathBuf::from(t));
        format!("file://{}", abs.display())
    } else {
        format!("https://{t}")
    }
}
