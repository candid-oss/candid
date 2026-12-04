//! Candid's 「网络代理」 setting (设置 → 模型 → 来源) for the `candid` command and the MCP shell, as the App
//! applies it to every HTTP client: `system` (default) follows the macOS network settings, `direct` uses no proxy.
//!
//! The setting lives in the App's defaults domain `io.github.candid-oss.candid`, key `network.proxy`, and is read on each
//! request. Under `system` the route is what CFNetwork chooses for the URL with the current system settings
//! (`CFNetworkCopyProxiesForURL`), so the exceptions list and per-protocol proxies behave as in the App.
//! The frameworks are loaded with `dlopen` only when a client resolves a route, so `candid serve` never maps them.
//! A PAC file is not executed: such a route is taken as direct. `CANDID_PROXY` overrides the setting (tests,
//! scripts). Other systems read `http_proxy`/`no_proxy` from the environment.

use std::collections::HashMap;

#[cfg(target_os = "macos")]
#[path = "proxy/macos.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "proxy/environment.rs"]
mod system;

pub use system::app_preference;

pub const APP_DOMAIN: &str = "io.github.candid-oss.candid";
pub const DEFAULTS_KEY: &str = "network.proxy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyMode {
    System,
    Direct,
}

impl ProxyMode {
    /// Unknown or missing values mean `system`, as in the App.
    pub fn from_value(value: Option<&str>) -> ProxyMode {
        match value {
            Some("direct") => ProxyMode::Direct,
            _ => ProxyMode::System,
        }
    }

    pub fn current(env: &HashMap<String, String>) -> ProxyMode {
        if let Some(v) = env.get("CANDID_PROXY").filter(|v| !v.is_empty()) {
            return ProxyMode::from_value(Some(v));
        }
        ProxyMode::from_value(app_preference(APP_DOMAIN, DEFAULTS_KEY).as_deref())
    }
}

/// How a request reaches its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    /// HTTP proxy: the request line carries the absolute URL.
    Http { host: String, port: u16 },
    /// SOCKS5 without authentication.
    Socks { host: String, port: u16 },
}

pub fn route_for(mode: ProxyMode, url: &str) -> Route {
    match mode {
        ProxyMode::Direct => Route::Direct,
        ProxyMode::System => system::route(url),
    }
}

pub(crate) fn model_client(
    url: &str,
    timeout: std::time::Duration,
    pin_localhost: bool,
) -> Result<reqwest::blocking::ClientBuilder, String> {
    let builder = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    if pin_localhost {
        return Ok(builder.resolve_to_addrs("localhost", &[
            std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
            std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)),
        ]));
    }
    let mode = ProxyMode::current(&std::env::vars().collect());
    let proxy = match route_for(mode, url) {
        Route::Direct => return Ok(builder),
        Route::Http { host, port } => format!("http://{host}:{port}"),
        Route::Socks { host, port } => format!("socks5h://{host}:{port}"),
    };
    Ok(builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "proxy_configuration")?))
}

pub fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    h == "localhost" || h == "::1" || h.starts_with("127.") || h.ends_with(".localhost")
}

/// `no_proxy` matching for the non-macOS fallback: exact host, `.suffix`/`*.suffix`, or `*`.
pub fn bypassed(host: &str, no_proxy: &str) -> bool {
    let host = host.to_ascii_lowercase();
    no_proxy.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).any(|p| {
        if p == "*" {
            return true;
        }
        let suffix = p.trim_start_matches('*').trim_start_matches('.');
        host == suffix || host.ends_with(&format!(".{suffix}"))
    })
}

/// `http://user@host:port/` → (host, port).
pub fn parse_proxy_url(value: &str) -> Option<(String, u16)> {
    let rest = value.split_once("://").map(|(_, r)| r).unwrap_or(value);
    let rest = rest.split('/').next()?.rsplit('@').next()?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || rest.starts_with('[') => (h, p.parse().ok()?),
        _ => (rest, 80),
    };
    (!host.is_empty()).then(|| (host.trim_start_matches('[').trim_end_matches(']').to_string(), port))
}

#[cfg(any(test, not(target_os = "macos")))]
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split('/').next().unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or("");
    if let Some(stripped) = hostport.strip_prefix('[') {
        return stripped.split(']').next().unwrap_or("").to_string();
    }
    hostport.split(':').next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_defaults_to_system_and_reads_the_override() {
        assert_eq!(ProxyMode::from_value(None), ProxyMode::System);
        assert_eq!(ProxyMode::from_value(Some("direct")), ProxyMode::Direct);
        assert_eq!(ProxyMode::from_value(Some("bogus")), ProxyMode::System);
        let env = HashMap::from([("CANDID_PROXY".to_string(), "direct".to_string())]);
        assert_eq!(ProxyMode::current(&env), ProxyMode::Direct);
    }

    #[test]
    fn direct_mode_never_routes_through_a_proxy() {
        assert_eq!(route_for(ProxyMode::Direct, "http://example.invalid:8080/v1"), Route::Direct);
    }

    #[test]
    fn localhost_names_are_never_proxied() {
        // CFNetwork's own bypass on macOS; the explicit rule elsewhere.
        for url in ["http://localhost:1/x", "http://[::1]:9/"] {
            assert_eq!(route_for(ProxyMode::System, url), Route::Direct, "{url}");
        }
        assert!(is_loopback("127.0.0.1") && !is_loopback("example.com"));
    }

    #[test]
    fn proxy_urls_and_bypass_lists_parse() {
        assert_eq!(parse_proxy_url("http://user@proxy.example:3128/"), Some(("proxy.example".into(), 3128)));
        assert_eq!(parse_proxy_url("proxy.example"), Some(("proxy.example".into(), 80)));
        assert_eq!(parse_proxy_url(""), None);
        assert!(bypassed("nas.home.arpa", "localhost, .home.arpa"));
        assert!(bypassed("a.b", "*"));
        assert!(!bypassed("example.com", "ample.com"));
        assert_eq!(host_of("http://u@[::1]:9/x"), "::1");
        assert_eq!(host_of("http://nas.local:8080/v1"), "nas.local");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn missing_preferences_read_as_none() {
        assert_eq!(app_preference("io.github.candid-oss.candid.test-absent", DEFAULTS_KEY), None);
    }
}

