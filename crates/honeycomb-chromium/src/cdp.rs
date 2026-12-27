//! Authenticated Chrome DevTools Protocol (CDP) JSON-RPC automation server (zero external crates).
//!
//! Supported CDP compatibility matrix:
//! - `Page.navigate`, `Page.reload`, `Page.captureScreenshot`
//! - `Runtime.evaluate`
//! - `DOM.getDocument`, `DOM.getOuterHTML`
//! - `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`
//! - `Emulation.setDeviceMetricsOverride`
//! - `Security.getOriginInfo`

use crate::browser::Browser;
use crate::net::encode_base64;
use solid_ui::{InputEvent, MouseButton};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

/// Handles a single JSON-RPC CDP request payload against `browser` and returns JSON response.
pub fn dispatch_cdp_json(browser: &mut Browser, body: &str) -> String {
    let id = extract_json_int(body, "id").unwrap_or(1);
    let method = extract_json_str(body, "method").unwrap_or_default();

    let result: Result<String, String> = match method.as_str() {
        "Page.navigate" => {
            let url = extract_json_str(body, "url").unwrap_or_else(|| "about:blank".into());
            browser
                .goto(&url)
                .map(|_| format!(r#"{{"url":"{}"}}"#, escape_json(&browser.url())))
        }
        "Page.reload" => browser.reload().map(|_| "{}".to_string()),
        "Page.captureScreenshot" => browser
            .screenshot_png()
            .map(|png| format!(r#"{{"data":"{}"}}"#, encode_base64(&png))),
        "Runtime.evaluate" => {
            let expr = extract_json_str(body, "expression").unwrap_or_default();
            browser.eval_js(&expr).map(|val| {
                format!(
                    r#"{{"result":{{"type":"string","value":"{}"}}}}"#,
                    escape_json(&val)
                )
            })
        }
        "DOM.getDocument" => Ok(format!(
            r#"{{"root":{{"nodeId":0,"documentURL":"{}","title":"{}"}}}}"#,
            escape_json(&browser.url()),
            escape_json(&browser.title())
        )),
        "DOM.getOuterHTML" => Ok(format!(
            r#"{{"outerHTML":"{}"}}"#,
            escape_json(&browser.dump_dom())
        )),
        "Input.dispatchMouseEvent" => {
            let x = extract_json_int(body, "x").unwrap_or(0) as f32;
            let y = extract_json_int(body, "y").unwrap_or(0) as f32;
            browser.handle_input(InputEvent::pointer_down(
                browser.window_id,
                x,
                y,
                MouseButton::Left,
                0,
            ));
            Ok("{}".to_string())
        }
        "Input.dispatchKeyEvent" => {
            let text = extract_json_str(body, "text").unwrap_or_default();
            if !text.is_empty() {
                browser.handle_input(InputEvent::text_input(browser.window_id, &text));
            }
            Ok("{}".to_string())
        }
        "Emulation.setDeviceMetricsOverride" => {
            let w = extract_json_int(body, "width").unwrap_or(1280).max(1) as u32;
            let h = extract_json_int(body, "height").unwrap_or(800).max(1) as u32;
            browser.resize(w, h).map(|_| "{}".to_string())
        }
        "Security.getOriginInfo" => {
            let origin = &browser.active().origin;
            Ok(format!(
                r#"{{"origin":"{}","secureContext":{}}}"#,
                escape_json(&origin.serialize()),
                origin.is_secure_context()
            ))
        }
        other => Err(format!("unsupported CDP method '{other}'")),
    };

    match result {
        Ok(res_json) => format!(r#"{{"id":{id},"result":{res_json}}}"#),
        Err(err) => format!(
            r#"{{"id":{id},"error":{{"code":-32000,"message":"{}"}}}}"#,
            escape_json(&err)
        ),
    }
}

/// Starts a token-authenticated HTTP/JSON-RPC CDP automation server bound to `bind_addr`.
pub fn serve_cdp(browser: &mut Browser, bind_addr: &str, token: &str) -> Result<(), String> {
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("failed to bind CDP server on {bind_addr}: {e}"))?;
    eprintln!("[honeycomb-cdp] listening on http://{bind_addr}/json/rpc (Bearer token required)");

    for stream in listener.incoming().flatten() {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        if reader.read_line(&mut req_line).is_err() {
            continue;
        }
        let mut content_len = 0usize;
        let mut auth_ok = false;
        let expected_auth = format!("Bearer {token}");
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse().unwrap_or(0).min(4 * 1024 * 1024);
                } else if k.trim().eq_ignore_ascii_case("authorization") {
                    auth_ok = constant_time_eq(v.trim().as_bytes(), expected_auth.as_bytes());
                }
            }
        }
        let mut stream = stream;
        if !auth_ok {
            let body = r#"{"error":"unauthorized: missing or invalid Bearer token"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            continue;
        }
        let mut body_bytes = vec![0u8; content_len];
        let _ = reader.read_exact(&mut body_bytes);
        let body_str = String::from_utf8_lossy(&body_bytes);
        let resp = dispatch_cdp_json(browser, &body_str);
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            resp.len(),
            resp
        );
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let pos = json.find(&pat)?;
    let rest = &json[pos + pat.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    if !after.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = after[1..].chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(esc) = chars.next() {
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn extract_json_int(json: &str, key: &str) -> Option<i64> {
    let pat = format!("\"{key}\"");
    let pos = json.find(&pat)?;
    let rest = &json[pos + pat.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let num: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    num.parse().ok()
}
