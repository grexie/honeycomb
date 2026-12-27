//! Origin Security Model: Same-Origin Policy (SOP), Secure Contexts, CORS, CSP,
//! and DNS Rebinding / SSRF IP Protection.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Web Origin tuple `(scheme, host, port)` per RFC 6454 / WHATWG URL Standard.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub opaque: bool,
}

impl Origin {
    pub fn opaque() -> Self {
        Self {
            scheme: String::new(),
            host: String::new(),
            port: 0,
            opaque: true,
        }
    }

    pub fn from_url(url: &str) -> Self {
        let lower = url.trim();
        let Some(scheme_end) = lower.find("://") else {
            return Self::opaque();
        };
        let scheme = lower[..scheme_end].to_ascii_lowercase();
        let rest = &lower[scheme_end + 3..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let default_port = match scheme.as_str() {
            "https" | "wss" => 443,
            "http" | "ws" => 80,
            _ => 0,
        };
        let (host, port) = if let Some(colon) = host_port.rfind(':') {
            if let Ok(p) = host_port[colon + 1..].parse::<u16>() {
                (host_port[..colon].to_ascii_lowercase(), p)
            } else {
                (host_port.to_ascii_lowercase(), default_port)
            }
        } else {
            (host_port.to_ascii_lowercase(), default_port)
        };
        if host.is_empty() && scheme != "honeycomb" {
            return Self::opaque();
        }
        Self {
            scheme,
            host,
            port,
            opaque: false,
        }
    }

    pub fn is_same_origin(&self, other: &Self) -> bool {
        if self.opaque || other.opaque {
            return false;
        }
        self.scheme == other.scheme && self.host == other.host && self.port == other.port
    }

    pub fn is_secure_context(&self) -> bool {
        if self.opaque {
            return false;
        }
        matches!(self.scheme.as_str(), "https" | "wss" | "honeycomb")
            || self.host == "localhost"
            || self.host == "127.0.0.1"
            || self.host == "::1"
    }

    pub fn is_public_web(&self) -> bool {
        !self.opaque
            && matches!(self.scheme.as_str(), "http" | "https")
            && !matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1")
    }

    pub fn serialize(&self) -> String {
        if self.opaque {
            return "null".to_string();
        }
        let default = match self.scheme.as_str() {
            "https" => 443,
            "http" => 80,
            _ => 0,
        };
        if self.port == 0 || self.port == default {
            format!("{}://{}", self.scheme, self.host)
        } else {
            format!("{}://{}:{}", self.scheme, self.host, self.port)
        }
    }
}

/// Returns true if `ip` is a loopback, RFC1918 private, link-local, or non-global address
/// that must be blocked for DNS rebinding / SSRF protection from public origins.
pub fn is_blocked_ssrf_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64.0.0/10
        || (o[0] == 169 && o[1] == 254)         // Cloud metadata 169.254.169.254
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let segs = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segs[0] & 0xfe00) == 0xfc00 // Unique local fc00::/7
        || (segs[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
}

/// Enforces CORS response headers for cross-origin subresource / `fetch` reads.
pub fn check_cors(request_origin: &Origin, target_origin: &Origin, response_headers: &[(String, String)]) -> bool {
    if request_origin.is_same_origin(target_origin) {
        return true;
    }
    let acao = response_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("access-control-allow-origin"))
        .map(|(_, v)| v.trim());
    match acao {
        Some("*") => true,
        Some(allowed) => allowed.eq_ignore_ascii_case(&request_origin.serialize()),
        None => false,
    }
}

/// Content Security Policy (CSP) parser and directive enforcer.
#[derive(Debug, Clone, Default)]
pub struct ContentSecurityPolicy {
    pub directives: HashMap<String, Vec<String>>,
}

impl ContentSecurityPolicy {
    pub fn parse(header: &str) -> Self {
        let mut directives = HashMap::new();
        for part in header.split(';') {
            let mut toks = part.split_whitespace();
            if let Some(name) = toks.next() {
                let sources: Vec<String> = toks.map(|s| s.to_ascii_lowercase()).collect();
                directives.insert(name.to_ascii_lowercase(), sources);
            }
        }
        Self { directives }
    }

    pub fn allows_inline_script(&self) -> bool {
        let sources = self
            .directives
            .get("script-src")
            .or_else(|| self.directives.get("default-src"));
        match sources {
            None => true,
            Some(list) => list.iter().any(|s| s == "'unsafe-inline'"),
        }
    }

    pub fn allows_url(&self, directive: &str, page_origin: &Origin, target_url: &str) -> bool {
        let sources = self
            .directives
            .get(directive)
            .or_else(|| self.directives.get("default-src"));
        let Some(list) = sources else {
            return true;
        };
        let target_origin = Origin::from_url(target_url);
        for src in list {
            match src.as_str() {
                "'none'" => return false,
                "*" => return true,
                "'self'" if page_origin.is_same_origin(&target_origin) => return true,
                "https:" if target_origin.scheme == "https" => return true,
                "data:" if target_url.starts_with("data:") => return true,
                other if target_url.starts_with(other) => return true,
                _ => {}
            }
        }
        false
    }
}
