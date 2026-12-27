//! `honeycomb-chromium` — Pure-Rust Chromium-architecture browser shell for Solid.

pub mod browser;
pub mod cdp;
pub mod chrome;
pub mod net;
pub mod security;

pub use browser::{Browser, BrowserConfig, Tab};
pub use cdp::{dispatch_cdp_json, serve_cdp};
pub use net::{DefaultNetworkTransport, HttpRequest, HttpResponse, NetworkTransport};
pub use security::{check_cors, is_blocked_ssrf_ip, ContentSecurityPolicy, Origin};

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn headless_browser_navigation_cdp_and_security() {
        let mut browser = Browser::new(BrowserConfig::default()).unwrap();
        assert_eq!(browser.url(), "honeycomb://newtab");
        assert!(browser.title().contains("Honeycomb"));
        assert!(browser.active().origin.is_secure_context());

        // Test interactive Solid-V8 click on built-in newtab page
        assert!(browser.click_selector("#inc-btn").unwrap());
        assert!(browser.dump_dom().contains("1 clicks"));

        // Test CDP JSON-RPC dispatch
        let eval_resp = dispatch_cdp_json(
            &mut browser,
            r#"{"id":7,"method":"Runtime.evaluate","params":{"expression":"1 + 41"}}"#,
        );
        assert!(eval_resp.contains(r#""value":"42""#));

        let shot = dispatch_cdp_json(
            &mut browser,
            r#"{"id":8,"method":"Page.captureScreenshot","params":{}}"#,
        );
        assert!(shot.contains(r#""data":"iVBOR"#)); // PNG base64 magic!

        // Security checks: SSRF, Origin, CSP, CORS
        assert!(is_blocked_ssrf_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(is_blocked_ssrf_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(!is_blocked_ssrf_ip(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));

        let o1 = Origin::from_url("https://example.com/a");
        let o2 = Origin::from_url("https://example.com:443/b");
        let o3 = Origin::from_url("http://example.com/a");
        assert!(o1.is_same_origin(&o2));
        assert!(!o1.is_same_origin(&o3));
        assert!(o1.is_secure_context());
        assert!(!o3.is_secure_context());

        let csp = ContentSecurityPolicy::parse("default-src 'self'; script-src 'none'");
        assert!(!csp.allows_inline_script());
        assert!(csp.allows_url("img-src", &o1, "https://example.com/logo.png"));
        assert!(!csp.allows_url("img-src", &o1, "https://evil.test/x.png"));
    }
}
