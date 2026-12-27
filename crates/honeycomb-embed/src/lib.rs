//! `honeycomb-embed` — Embeddable Rust & C ABI for the Honeycomb Browser.
//!
//! Embed Honeycomb headless or windowed inside any Rust, C, C++, Swift, Go, Python, or Solid app.

use honeycomb_chromium::{Browser, BrowserConfig, NetworkTransport};
use std::ffi::{c_char, CStr, CString};
use std::sync::Arc;

pub use honeycomb_chromium::{HttpRequest, HttpResponse};
pub use solid_v8::{Isolate, IsolateConfig, SolidIrModule};

/// High-level embeddable Honeycomb browser controller.
pub struct Honeycomb {
    inner: Browser,
}

impl Honeycomb {
    /// Creates a completely headless browser instance (zero OS window required).
    pub fn headless(width: u32, height: u32) -> Result<Self, String> {
        let cfg = BrowserConfig {
            width,
            height,
            headless: true,
            show_chrome: false,
            initial_url: "about:blank".into(),
            ..Default::default()
        };
        Ok(Self {
            inner: Browser::new(cfg)?,
        })
    }

    /// Creates a native desktop windowed browser using `solid-ui`'s direct OS backend.
    pub fn windowed(width: u32, height: u32, show_chrome: bool, url: &str) -> Result<Self, String> {
        let cfg = BrowserConfig {
            width,
            height,
            headless: false,
            show_chrome,
            initial_url: url.to_string(),
            ..Default::default()
        };
        Ok(Self {
            inner: Browser::new(cfg)?,
        })
    }

    /// Creates an embedded browser with a custom [`NetworkTransport`] (e.g. `solid_core::NetworkTunnel`).
    pub fn with_transport(
        width: u32,
        height: u32,
        headless: bool,
        transport: Arc<dyn NetworkTransport>,
    ) -> Result<Self, String> {
        let cfg = BrowserConfig {
            width,
            height,
            headless,
            show_chrome: !headless,
            initial_url: "about:blank".into(),
            transport,
        };
        Ok(Self {
            inner: Browser::new(cfg)?,
        })
    }

    pub fn goto(&mut self, url: &str) -> Result<(), String> {
        self.inner.goto(url)
    }

    pub fn set_html(&mut self, html: &str, base_url: &str) -> Result<(), String> {
        self.inner.set_html(html, base_url)
    }

    pub fn eval_js(&mut self, script: &str) -> Result<String, String> {
        self.inner.eval_js(script)
    }

    pub fn click(&mut self, selector: &str) -> Result<bool, String> {
        self.inner.click_selector(selector)
    }

    pub fn type_text(&mut self, selector: &str, text: &str) -> Result<bool, String> {
        self.inner.type_text(selector, text)
    }

    pub fn title(&self) -> String {
        self.inner.title()
    }

    pub fn url(&self) -> String {
        self.inner.url()
    }

    pub fn dump_dom(&self) -> String {
        self.inner.dump_dom()
    }

    pub fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        self.inner.screenshot_png()
    }

    pub fn render_rgba(&mut self) -> Result<Vec<u8>, String> {
        self.inner.render_rgba()
    }

    pub fn run_event_loop(&mut self) -> Result<(), String> {
        self.inner.run_event_loop()
    }

    pub fn browser_mut(&mut self) -> &mut Browser {
        &mut self.inner
    }
}

// ============================================================================
// C ABI for Embedding in C / C++ / Swift / Go / Python / Zig
// ============================================================================

#[no_mangle]
pub extern "C" fn hc_browser_new_headless(width: u32, height: u32) -> *mut Honeycomb {
    match Honeycomb::headless(width, height) {
        Ok(b) => Box::into_raw(Box::new(b)),
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// `ptr` must be a valid pointer returned by [`hc_browser_new_headless`] or null.
#[no_mangle]
pub unsafe extern "C" fn hc_browser_free(ptr: *mut Honeycomb) {
    if !ptr.is_null() {
        drop(Box::from_raw(ptr));
    }
}

/// # Safety
/// `ptr`, `html`, and `base_url` must be valid non-null pointers (null-terminated UTF-8 C strings).
#[no_mangle]
pub unsafe extern "C" fn hc_browser_set_html(
    ptr: *mut Honeycomb,
    html: *const c_char,
    base_url: *const c_char,
) -> i32 {
    if ptr.is_null() || html.is_null() || base_url.is_null() {
        return -1;
    }
    let b = &mut *ptr;
    let Ok(h) = CStr::from_ptr(html).to_str() else { return -2 };
    let Ok(u) = CStr::from_ptr(base_url).to_str() else { return -2 };
    if b.set_html(h, u).is_ok() { 0 } else { -3 }
}

/// # Safety
/// `ptr` and `script` must be valid non-null pointers. Caller frees returned string via [`hc_string_free`].
#[no_mangle]
pub unsafe extern "C" fn hc_browser_eval_js(
    ptr: *mut Honeycomb,
    script: *const c_char,
) -> *mut c_char {
    if ptr.is_null() || script.is_null() {
        return std::ptr::null_mut();
    }
    let b = &mut *ptr;
    let Ok(code) = CStr::from_ptr(script).to_str() else {
        return std::ptr::null_mut();
    };
    match b.eval_js(code) {
        Ok(res) => CString::new(res)
            .map(|c| c.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// `s` must be a pointer returned by `hc_browser_eval_js` or null.
#[no_mangle]
pub unsafe extern "C" fn hc_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_rust_and_c_abi_roundtrip() {
        let mut hc = Honeycomb::headless(640, 480).unwrap();
        hc.set_html("<html><body><div id='msg'>init</div></body></html>", "https://app.local/")
            .unwrap();
        let out = hc
            .eval_js("document.getElementById('msg').textContent = 'embedded!'; document.getElementById('msg').textContent")
            .unwrap();
        assert_eq!(out, "embedded!");
        let png = hc.screenshot_png().unwrap();
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");

        unsafe {
            let raw = hc_browser_new_headless(320, 240);
            assert!(!raw.is_null());
            let html = CString::new("<p id='p'>ok</p>").unwrap();
            let base = CString::new("https://c.local/").unwrap();
            assert_eq!(hc_browser_set_html(raw, html.as_ptr(), base.as_ptr()), 0);
            let expr = CString::new("document.getElementById('p').textContent").unwrap();
            let res_ptr = hc_browser_eval_js(raw, expr.as_ptr());
            assert!(!res_ptr.is_null());
            assert_eq!(CStr::from_ptr(res_ptr).to_str().unwrap(), "ok");
            hc_string_free(res_ptr);
            hc_browser_free(raw);
        }
    }
}
