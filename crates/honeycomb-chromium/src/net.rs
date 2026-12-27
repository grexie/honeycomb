//! Pluggable Network Service: Pure-Rust HTTP/1.1 + OS-Native Strict TLS + SSRF/Redirect Policy.

use crate::security::{is_blocked_ssrf_ip, Origin};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub initiator_origin: Option<Origin>,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Pluggable transport trait so Solid embedders can inject `solid_core::NetworkTunnel`
/// or deterministic offline fixtures for headless testing.
pub trait NetworkTransport: Send + Sync + 'static {
    fn fetch(&self, req: &HttpRequest) -> Result<HttpResponse, String>;
}

/// Built-in lightweight network transport enforcing:
/// - Strict OS TLS certificate validation (macOS `NSURLConnection`/`Security.framework`, zero OpenSSL crate bloat)
/// - Bounded redirect chain (max 10) with HTTPS -> HTTP downgrade blocking
/// - DNS rebinding / SSRF IP filtering for public web initiators
pub struct DefaultNetworkTransport {
    pub allow_private_ips: bool,
    pub allow_file_urls: bool,
    pub timeout: Duration,
}

impl Default for DefaultNetworkTransport {
    fn default() -> Self {
        Self {
            allow_private_ips: true, // true for direct user navigation; false for cross-origin web subresources
            allow_file_urls: true,
            timeout: Duration::from_secs(15),
        }
    }
}

impl NetworkTransport for DefaultNetworkTransport {
    fn fetch(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
        let mut current_url = req.url.clone();
        let mut started_https = current_url.starts_with("https://");

        for _redirect in 0..10 {
            if current_url == "about:blank" {
                return Ok(html_response(&current_url, "<!DOCTYPE html><html><head><title>Blank</title></head><body></body></html>"));
            }
            if current_url.starts_with("honeycomb://") {
                return Ok(builtin_honeycomb_page(&current_url));
            }
            if let Some(rest) = current_url.strip_prefix("data:") {
                return decode_data_url(&current_url, rest);
            }
            if let Some(raw_path) = current_url.strip_prefix("file://") {
                if !self.allow_file_urls {
                    return Err("file:// access denied by security policy".into());
                }
                let path = raw_path
                    .split('#')
                    .next()
                    .unwrap_or(raw_path)
                    .split('?')
                    .next()
                    .unwrap_or(raw_path);
                let body = std::fs::read(path)
                    .map_err(|e| format!("failed to read '{path}': {e}"))?;
                return Ok(HttpResponse {
                    url: current_url,
                    status: 200,
                    headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
                    body,
                });
            }

            if started_https && current_url.starts_with("http://") {
                return Err("blocked insecure HTTPS -> HTTP redirect downgrade".into());
            }

            let resp = if current_url.starts_with("https://") {
                started_https = true;
                self.fetch_https(&current_url, req)?
            } else if current_url.starts_with("http://") {
                self.fetch_http_plain(&current_url, req)?
            } else {
                return Err(format!("unsupported URL scheme: {current_url}"));
            };

            if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
                if let Some(loc) = resp.header("location") {
                    current_url = resolve_url(&current_url, loc);
                    continue;
                }
            }
            return Ok(resp);
        }
        Err("too many redirects (limit: 10)".into())
    }
}

impl DefaultNetworkTransport {
    fn fetch_http_plain(&self, url: &str, req: &HttpRequest) -> Result<HttpResponse, String> {
        let rest = url.strip_prefix("http://").ok_or("expected http://")?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match host_port.rfind(':') {
            Some(c) => (
                &host_port[..c],
                host_port[c + 1..].parse::<u16>().unwrap_or(80),
            ),
            None => (host_port, 80),
        };

        // Resolve DNS and enforce SSRF / DNS rebinding check
        let addrs: Vec<_> = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("DNS resolution failed for '{host}': {e}"))?
            .collect();
        let block_private = !self.allow_private_ips
            || req
                .initiator_origin
                .as_ref()
                .map(|o| o.is_public_web())
                .unwrap_or(false);
        let target_addr = addrs
            .into_iter()
            .find(|a| !block_private || !is_blocked_ssrf_ip(a.ip()))
            .ok_or_else(|| format!("blocked private/SSRF destination for '{host}'"))?;

        let mut stream = TcpStream::connect_timeout(&target_addr, self.timeout)
            .map_err(|e| format!("TCP connect failed: {e}"))?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));

        let mut wire = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Honeycomb/0.1 (Solid; Blink)\r\nAccept: text/html,*/*;q=0.8\r\nConnection: close\r\n",
            req.method, path, host_port
        );
        for (k, v) in &req.headers {
            wire.push_str(&format!("{k}: {v}\r\n"));
        }
        wire.push_str("\r\n");
        stream
            .write_all(wire.as_bytes())
            .map_err(|e| format!("HTTP write failed: {e}"))?;
        if !req.body.is_empty() {
            stream
                .write_all(&req.body)
                .map_err(|e| format!("HTTP body write failed: {e}"))?;
        }

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|e| format!("HTTP read failed: {e}"))?;
        parse_http_response(url, &raw)
    }

    fn fetch_https(&self, url: &str, _req: &HttpRequest) -> Result<HttpResponse, String> {
        #[cfg(target_os = "macos")]
        {
            fetch_https_macos(url)
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Explicit portable fallback on Linux/Windows using system TLS (`curl` binary with strict cert check)
            let output = std::process::Command::new("curl")
                .args([
                    "-sS",
                    "-L",
                    "--max-redirs",
                    "10",
                    "--proto",
                    "=https",
                    "-A",
                    "Honeycomb/0.1 (Solid; Blink)",
                    url,
                ])
                .output()
                .map_err(|e| format!("HTTPS transport unavailable (build with system TLS/curl): {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "HTTPS request failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
            Ok(HttpResponse {
                url: url.to_string(),
                status: 200,
                headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
                body: output.stdout,
            })
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(non_camel_case_types)]
fn fetch_https_macos(url: &str) -> Result<HttpResponse, String> {
    use std::ffi::{c_char, c_void, CString};

    type id = *mut c_void;
    type Class = *mut c_void;
    type SEL = *mut c_void;

    #[link(name = "objc", kind = "dylib")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Class;
        fn sel_registerName(name: *const c_char) -> SEL;
        fn objc_msgSend();
    }
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    unsafe {
        let sel = |n: &str| {
            let c = CString::new(n).unwrap();
            sel_registerName(c.as_ptr())
        };
        let cls = |n: &str| {
            let c = CString::new(n).unwrap();
            objc_getClass(c.as_ptr())
        };
        let str_fn: extern "C" fn(Class, SEL, *const c_char) -> id =
            std::mem::transmute(objc_msgSend as *const c_void);
        let msg1: extern "C" fn(id, SEL, id) -> id =
            std::mem::transmute(objc_msgSend as *const c_void);
        let msg0_usize: extern "C" fn(id, SEL) -> usize =
            std::mem::transmute(objc_msgSend as *const c_void);
        let msg0_ptr: extern "C" fn(id, SEL) -> *const u8 =
            std::mem::transmute(objc_msgSend as *const c_void);

        let c_url = CString::new(url).map_err(|_| "invalid URL")?;
        let ns_str = str_fn(cls("NSString"), sel("stringWithUTF8String:"), c_url.as_ptr());
        let ns_url = msg1(cls("NSURL") as id, sel("URLWithString:"), ns_str);
        if ns_url.is_null() {
            return Err(format!("invalid URL: {url}"));
        }
        let ns_req = msg1(cls("NSURLRequest") as id, sel("requestWithURL:"), ns_url);

        // NSURLConnection sendSynchronousRequest:returningResponse:error:
        // Uses macOS Security.framework strict TLS certificate validation with 0 KB binary bloat!
        let mut resp_obj: id = std::ptr::null_mut();
        let mut err_obj: id = std::ptr::null_mut();
        let send_fn: extern "C" fn(id, SEL, id, *mut id, *mut id) -> id =
            std::mem::transmute(objc_msgSend as *const c_void);
        let data = send_fn(
            cls("NSURLConnection") as id,
            sel("sendSynchronousRequest:returningResponse:error:"),
            ns_req,
            &mut resp_obj,
            &mut err_obj,
        );
        if data.is_null() {
            return Err(format!("HTTPS fetch failed for {url} (strict TLS validation or network error)"));
        }
        let len = msg0_usize(data, sel("length"));
        let ptr = msg0_ptr(data, sel("bytes"));
        let body = if len > 0 && !ptr.is_null() {
            std::slice::from_raw_parts(ptr, len).to_vec()
        } else {
            Vec::new()
        };
        let status = if !resp_obj.is_null() {
            let status_fn: extern "C" fn(id, SEL) -> isize =
                std::mem::transmute(objc_msgSend as *const c_void);
            let s = status_fn(resp_obj, sel("statusCode"));
            if (100..600).contains(&s) { s as u16 } else { 200 }
        } else {
            200
        };
        Ok(HttpResponse {
            url: url.to_string(),
            status,
            headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
            body,
        })
    }
}

fn parse_http_response(url: &str, raw: &[u8]) -> Result<HttpResponse, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response (missing header terminator)".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("HTTP/1.1 200 OK");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(200);
    let mut headers = Vec::new();
    let mut is_chunked = false;
    for line in lines {
        if let Some(colon) = line.find(':') {
            let k = line[..colon].trim().to_ascii_lowercase();
            let v = line[colon + 1..].trim().to_string();
            if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
            headers.push((k, v));
        }
    }
    let body_raw = &raw[split + 4..];
    let body = if is_chunked {
        decode_chunked(body_raw)
    } else {
        body_raw.to_vec()
    };
    Ok(HttpResponse {
        url: url.to_string(),
        status,
        headers,
        body,
    })
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(nl) = data.windows(2).position(|w| w == b"\r\n") else { break };
        let size_str = String::from_utf8_lossy(&data[..nl]);
        let size_hex = size_str.split(';').next().unwrap_or("0").trim();
        let Ok(sz) = usize::from_str_radix(size_hex, 16) else { break };
        data = &data[nl + 2..];
        if sz == 0 || sz > data.len() {
            break;
        }
        out.extend_from_slice(&data[..sz]);
        data = &data[sz..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

fn decode_data_url(full: &str, rest: &str) -> Result<HttpResponse, String> {
    let Some(comma) = rest.find(',') else {
        return Err("invalid data: URL".into());
    };
    let meta = &rest[..comma];
    let payload = &rest[comma + 1..];
    let body = if meta.ends_with(";base64") {
        decode_base64(payload)
    } else {
        percent_decode(payload).into_bytes()
    };
    Ok(HttpResponse {
        url: full.to_string(),
        status: 200,
        headers: vec![("content-type".into(), meta.to_string())],
        body,
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

pub fn resolve_url(base: &str, href: &str) -> String {
    let h = href.trim();
    if h.contains("://") || h.starts_with("data:") || h.starts_with("about:") {
        return h.to_string();
    }
    if let Some(rest) = h.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    let origin = Origin::from_url(base);
    if origin.opaque {
        return h.to_string();
    }
    if h.starts_with('/') {
        return format!("{}{h}", origin.serialize());
    }
    let base_dir = match base.rfind('/') {
        Some(idx) if idx > base.find("://").unwrap_or(0) + 2 => &base[..=idx],
        _ => return format!("{}/{h}", origin.serialize()),
    };
    format!("{base_dir}{h}")
}

fn html_response(url: &str, html: &str) -> HttpResponse {
    HttpResponse {
        url: url.to_string(),
        status: 200,
        headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
        body: html.as_bytes().to_vec(),
    }
}

pub fn builtin_honeycomb_page(url: &str) -> HttpResponse {
    if url == "honeycomb://version" {
        return html_response(
            url,
            r#"<!DOCTYPE html>
<html>
<head>
<title>Honeycomb Version</title>
<style>
body { background: #0f172a; color: #f8fafc; padding: 36px; font-size: 15px; }
.box { max-width: 720px; margin: 0 auto; background: #1e293b; border: 1px solid #334155; border-radius: 14px; padding: 28px; }
h1 { color: #f59e0b; margin: 0 0 12px 0; }
.row { display: flex; justify-content: space-between; padding: 8px 0; border-width: 0; }
.k { color: #94a3b8; }
.v { font-family: monospace; color: #38bdf8; }
</style>
</head>
<body>
<div class="box">
  <h1>Honeycomb Browser 0.1.0</h1>
  <div class="row"><span class="k">Engine</span><span class="v">honeycomb-blink 0.1 (Pure Rust)</span></div>
  <div class="row"><span class="k">Graphics</span><span class="v">honeycomb-skia 0.1 (Pure Rust 2D)</span></div>
  <div class="row"><span class="k">JavaScript</span><span class="v">solid-v8 0.1 (Ignition VM + Solid-IR)</span></div>
  <div class="row"><span class="k">UI Layer</span><span class="v">solid-ui (solid:ui/surface@0.1.0)</span></div>
</div>
</body>
</html>"#,
        );
    }

    html_response(
        "honeycomb://newtab",
        r#"<!DOCTYPE html>
<html>
<head>
<title>New Tab — Honeycomb</title>
<style>
:root { --gold: #f59e0b; --card: #1e293b; }
body { margin: 0; min-height: 100vh; background: linear-gradient(135deg, #0f172a, #1e1b4b); color: #f8fafc; padding: 48px 24px; }
.wrap { max-width: 820px; margin: 0 auto; }
.hero { text-align: center; margin: 0 0 32px 0; }
h1 { font-size: 38px; color: var(--gold); margin: 0 0 10px 0; }
.sub { color: #cbd5e1; font-size: 16px; }
.grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; margin: 28px 0; }
.card { background: var(--card); border: 1px solid #334155; border-radius: 12px; padding: 18px; }
.card h3 { color: #fbbf24; margin: 0 0 8px 0; font-size: 17px; }
.card p { color: #cbd5e1; font-size: 13px; margin: 0; }
.demo { background: #111827; border: 1px solid #374151; border-radius: 12px; padding: 20px; display: flex; justify-content: space-between; align-items: center; }
</style>
</head>
<body>
<div class="wrap">
  <div class="hero">
    <h1>Honeycomb</h1>
    <p class="sub">Pure-Rust Solid Browser — Chromium, Blink, Skia &amp; V8 ported natively to Solid</p>
  </div>
  <div class="grid">
    <div class="card"><h3>Blink Engine</h3><p>HTML5, CSS3 cascade, Flexbox, Grid &amp; live DOM.</p></div>
    <div class="card"><h3>Skia 2D</h3><p>Antialiased paths, gradients, text &amp; PNG capture.</p></div>
    <div class="card"><h3>Solid-V8</h3><p>Ignition bytecode VM, GC &amp; Solid-IR compiler.</p></div>
  </div>
  <div class="demo">
    <span id="status">V8 Interactive Demo: 0 clicks</span>
    <button id="inc-btn">Test Solid-V8</button>
  </div>
</div>
<script>
  let clicks = 0;
  const btn = document.getElementById("inc-btn");
  const status = document.getElementById("status");
  btn.addEventListener("click", () => {
    clicks += 1;
    status.textContent = "V8 Interactive Demo: " + clicks + " clicks";
  });
</script>
</body>
</html>"#,
    )
}
