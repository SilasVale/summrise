//! The origin half of the forwarded-request gate: the edge's scheme signal,
//! the host it names, the one expected origin derived from the request, and the
//! match against the configured list.
//!
//! Split from `forwarded.rs` by cluster. Everything here is a pure request-shape
//! decision: no I/O, no locks, no clock.

use axum::http::{header, HeaderMap};

use crate::config::StartupError;
use crate::http::ALLOWED_ORIGINS_ENV;

/// Whether the edge signalled HTTPS for this request. The header is
/// unauthenticated, so it may widen nothing on its own: CSRF-1 uses it only
/// to pick the derived expected origin's scheme and to lift the loopback
/// exception in [`secure_cookie`].
pub(super) fn forwarded_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

/// Parse `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` into whole origins.
///
/// Entries are comma-separated, trimmed, and stored without a trailing
/// slash (the scheme lowercased). An all-empty value is "unset" and derives
/// from the request Host instead. Any malformed entry — a bare host with no
/// scheme, a path/query/fragment, a non-http(s) scheme, a wildcard — fails
/// startup: the error text is the only guard against an operator writing a
/// host-only list the device door would have accepted.
pub(in crate::http) fn parse_allowed_origins(
    value: Option<String>,
) -> Result<Option<Vec<String>>, StartupError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut origins = Vec::new();
    for part in value.split(',') {
        let item = part.trim().trim_end_matches('/');
        if item.is_empty() {
            continue;
        }
        if !valid_allowed_origin(item) {
            return Err(StartupError::EnvValue {
                name: ALLOWED_ORIGINS_ENV,
                value: item.to_owned(),
            });
        }
        let (scheme, authority) = item.split_once("://").expect("validated above");
        origins.push(format!("{}://{authority}", scheme.to_ascii_lowercase()));
    }
    if origins.is_empty() {
        Ok(None)
    } else {
        Ok(Some(origins))
    }
}

/// One configured origin: `http(s)://authority`, authority non-empty and
/// free of whitespace and the `/ \ @ ? # *` metacharacters, total length
/// bounded. Ports ride inside the authority, literally.
fn valid_allowed_origin(item: &str) -> bool {
    if item.is_empty() || item.len() > 261 {
        return false;
    }
    let Some((scheme, authority)) = item.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    !authority.is_empty()
        && !authority.contains(|c: char| {
            c.is_whitespace() || matches!(c, '/' | '\\' | '@' | '?' | '#' | '*')
        })
}

/// The host part of a Host header value, lowercased, port and brackets
/// removed — the device door's `normalized_host` semantics restated for the
/// loopback test. A bare IPv6 literal keeps its colons.
fn normalized_host_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let host = if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        &rest[..end]
    } else {
        match value.rsplit_once(':') {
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
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Whether this request's Host names loopback (`localhost`, `127.0.0.1`,
/// `::1`), so automatic Secure mode can keep plain-HTTP local development
/// working. A missing Host is not loopback: the default stays fail-closed.
pub(super) fn is_loopback_host(headers: &HeaderMap) -> bool {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(normalized_host_name)
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

/// The one expected origin derived from this request when no env list is
/// set: `{scheme}://{host}` from the raw Host header (port included, a
/// wildcard Host refused) and the forwarded-proto signal. A cross-site
/// form's Origin is the attacker's full origin, so flipping the scheme can
/// never turn a foreign origin into this derived one; production edges in
/// front of a public name should still set the env list (§4.2).
fn derived_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty() || host.contains('*') || host.chars().any(|c: char| c.is_whitespace()) {
        return None;
    }
    let scheme = if forwarded_https(headers) {
        "https"
    } else {
        "http"
    };
    Some(format!("{scheme}://{host}"))
}

/// Whether this request's `Origin` is one the console expects: an exact
/// whole-string, ASCII-case-insensitive match (trailing slash dropped,
/// ports literal) against the env list when set, else the derived origin.
/// `Origin: null` and an unreadable Origin header never match.
pub(super) fn origin_matches(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let origin = origin.trim().trim_end_matches('/');
    if let Some(allowed) = allowed.filter(|list| !list.is_empty()) {
        return allowed
            .iter()
            .any(|expected| origin.eq_ignore_ascii_case(expected.trim_end_matches('/')));
    }
    derived_origin(headers).is_some_and(|expected| origin.eq_ignore_ascii_case(&expected))
}
