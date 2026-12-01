//! Environment proxy settings for targets without the macOS system adapter.
use super::{bypassed, host_of, is_loopback, parse_proxy_url, Route};
use std::collections::HashMap;

pub(super) fn route(url: &str) -> Route {
    let host = host_of(url);
    if is_loopback(&host) {
        return Route::Direct;
    }
    let env: HashMap<String, String> = std::env::vars().collect();
    let get = |k: &str| env.get(k).or_else(|| env.get(&k.to_uppercase())).cloned().unwrap_or_default();
    if bypassed(&host, &get("no_proxy")) {
        return Route::Direct;
    }
    match parse_proxy_url(&get("http_proxy")) {
        Some((h, p)) => Route::Http { host: h, port: p },
        None => Route::Direct,
    }
}

pub fn app_preference(_domain: &str, _key: &str) -> Option<String> {
    None
}
