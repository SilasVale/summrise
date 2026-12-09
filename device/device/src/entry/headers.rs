//! Proxy-header hygiene and `Host` validation for the public entry door.
//!
//! The console believes `x-forwarded-user` from exactly one configured peer; a door that believed
//! it from anyone would let a caller name itself. So the public door strips every identity-bearing
//! proxy header, and re-inserts only the two it accepts when the request really came from the
//! configured proxy. The `Host` allowlist is the DNS-rebinding guard: a browser reaching the device
//! by any other name is refused before a handler runs.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::door::DoorState;

/// Every header that could carry a caller's claimed identity through a proxy.
///
/// The list is deliberately the whole family: a header not listed here would reach the inner
/// service unchecked, and the inner service is the loopback one that trusts a peer address.
const STRIPPED: &[&str] = &[
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-user",
    "x-real-ip",
    "cf-connecting-ip",
    "cf-access-jwt-assertion",
    "x-summrise-panel",
    "x-summrise-console-grant",
];

/// The two headers the configured proxy may speak.
const TRUSTED: &[&str] = &["x-forwarded-user", "x-forwarded-proto"];

/// Strip every identity header, then re-insert the two the trusted proxy owns.
///
/// `peer` is the TCP peer of this request, never a header. Only an exact address match trusts.
pub(crate) fn sanitize(headers: &mut HeaderMap, trusted_proxy: Option<IpAddr>, peer: IpAddr) {
    let trusted = trusted_proxy == Some(peer);
    let kept: Vec<(HeaderName, HeaderValue)> = if trusted {
        TRUSTED
            .iter()
            .filter_map(|name| {
                let name = HeaderName::from_static(name);
                headers.get(&name).map(|value| (name, value.clone()))
            })
            .collect()
    } else {
        Vec::new()
    };
    for name in STRIPPED {
        headers.remove(*name);
    }
    for (name, value) in kept {
        headers.insert(name, value);
    }
}

/// The `Host` header normalized for the allowlist: port stripped, brackets removed, lowercase.
///
/// `9vh.summrise.internal:7738` and `9VH.Summrise.Internal` are the same name; `[::1]:7738` is
/// `::1`. Anything that is not a plausible host is `None`.
pub(crate) fn normalized_host(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let host = if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        &rest[..end]
    } else {
        match value.rsplit_once(':') {
            // A port is digits after the last colon and no colon before it; otherwise the whole
            // value is the host (a bare IPv6 literal keeps its colons).
            Some((host, port))
                if !host.contains(':')
                    && !port.is_empty()
                    && port.bytes().all(|b| b.is_ascii_digit()) =>
            {
                host
            }
            _ => value,
        }
    };
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// This request's host, normalized, or `None` when the header is absent or unreadable.
pub(crate) fn request_host(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(normalized_host)
}

/// Whether an `allowed_hosts` entry is usable: one host, no scheme, path, port or whitespace.
pub(crate) fn valid_allowed_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.contains(|c: char| {
            c.is_whitespace() || c == '/' || c == '\\' || c == '@' || c == '?' || c == '#'
        })
}

/// The gate: a request whose `Host` is not on the allowlist is 421 and reaches no handler.
pub(crate) async fn host_gate(
    State(state): State<DoorState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    match request_host(request.headers()) {
        Some(host) if state.allowed_hosts.iter().any(|allowed| allowed == &host) => {
            next.run(request).await
        }
        _ => refusal(StatusCode::MISDIRECTED_REQUEST, "host_not_allowed"),
    }
}

/// The hygiene layer: strip claimed identity before any handler sees the request.
pub(crate) async fn hygiene(
    State(state): State<DoorState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    sanitize(request.headers_mut(), state.trusted_proxy, peer.ip());
    next.run(request).await
}

/// A closed refusal: a code, never the request path or a header value.
pub(crate) fn refusal(status: StatusCode, code: &'static str) -> Response {
    (status, axum::Json(json!({ "error": code }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `Host` comparison is on the name, not on the spelling: a port is not part of it and
    /// case is folded. A bracketed IPv6 literal keeps its address without the brackets.
    #[test]
    fn the_host_normalization_strips_a_port_and_folds_case() {
        assert_eq!(
            normalized_host("9VH.Summrise.Internal:7738").as_deref(),
            Some("9vh.summrise.internal")
        );
        assert_eq!(
            normalized_host("9vh.summrise.internal").as_deref(),
            Some("9vh.summrise.internal")
        );
        assert_eq!(normalized_host("[::1]:7738").as_deref(), Some("::1"));
        assert_eq!(
            normalized_host("127.0.0.1:7738").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(normalized_host("::1").as_deref(), Some("::1"));
        assert_eq!(normalized_host(""), None);
        assert_eq!(normalized_host("   "), None);
    }

    /// An allowlist entry is one host: not a URL, a path or a host:port pair.
    #[test]
    fn an_allowed_host_is_one_bare_host() {
        assert!(valid_allowed_host("9vh.summrise.internal"));
        assert!(valid_allowed_host("127.0.0.1"));
        for bad in [
            "",
            "https://9vh.summrise.internal",
            "9vh.summrise.internal/panel",
            "a b",
        ] {
            assert!(!valid_allowed_host(bad), "{bad:?}");
        }
    }
}
