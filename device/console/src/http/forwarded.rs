//! Forwarded-request metadata and the CSRF-1 gate: the edge's `x-forwarded-proto`
//! signal, the origin the console expects, the predicate that decides whether a
//! write must present one, and the session cookie whose `Secure` attribute
//! depends on both.
//!
//! Split from `http.rs` as the forwarding/origin cluster: the contiguous block
//! from `forwarded_https` to `clear_session_cookie`. The router in `http.rs`
//! still owns every path registration; this module owns only the request-shape
//! decisions. It reaches into the parent read-only for the session cookie's
//! name, the trusted-proxy identity header and the two env var names.

use axum::http::{header, HeaderMap, HeaderValue};

use crate::auth::SESSION_LIFETIME_MS;
use crate::config::StartupError;
use crate::hex;

use super::{Inner, ALLOWED_ORIGINS_ENV, PROXY_IDENTITY_HEADER, SECURE_COOKIE_ENV, SESSION_COOKIE};

/// Whether the edge signalled HTTPS for this request. The header is
/// unauthenticated, so it may widen nothing on its own: CSRF-1 uses it only
/// to pick the derived expected origin's scheme and to lift the loopback
/// exception in [`secure_cookie`].
fn forwarded_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

/// How the session cookie earns its `Secure` attribute (CSRF-1 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SecureCookieMode {
    /// `SUMMRISE_CONSOLE_SECURE_COOKIE=1`: always `Secure`.
    Always,
    /// `=0`: never `Secure`, the plaintext-deployment escape hatch. Loading
    /// this mode warns once at startup.
    Never,
    /// Unset: `Secure` by default, except plain-HTTP loopback development.
    Auto,
}

/// Parse `SUMMRISE_CONSOLE_SECURE_COOKIE`: unset is automatic, `1`/`0` are
/// the two forced modes, and anything else fails startup naming the var.
pub(super) fn parse_secure_cookie(value: Option<String>) -> Result<SecureCookieMode, StartupError> {
    match value.as_deref().map(str::trim) {
        None => Ok(SecureCookieMode::Auto),
        Some("1") => Ok(SecureCookieMode::Always),
        Some("0") => Ok(SecureCookieMode::Never),
        Some(other) => Err(StartupError::EnvValue {
            name: SECURE_COOKIE_ENV,
            value: other.to_owned(),
        }),
    }
}

/// Parse `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` into whole origins.
///
/// Entries are comma-separated, trimmed, and stored without a trailing
/// slash (the scheme lowercased). An all-empty value is "unset" and derives
/// from the request Host instead. Any malformed entry — a bare host with no
/// scheme, a path/query/fragment, a non-http(s) scheme, a wildcard — fails
/// startup: the error text is the only guard against an operator writing a
/// host-only list the device door would have accepted.
pub(super) fn parse_allowed_origins(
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
fn is_loopback_host(headers: &HeaderMap) -> bool {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(normalized_host_name)
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

/// Whether the session cookie minted or cleared for this request carries
/// `Secure` (CSRF-1 §8, replacing the old proto-only `secure_request`).
///
/// Auto is secure by default — an edge that forgets `x-forwarded-proto`, and
/// any future direct-TLS deployment, get the attribute — with one exception:
/// a loopback Host with no HTTPS signal keeps plain-HTTP local development
/// working. A plaintext LAN deployment therefore fails closed (browsers
/// refuse the cookie) until the operator sets `SECURE_COOKIE_ENV=0`.
pub(super) fn secure_cookie(inner: &Inner, headers: &HeaderMap) -> bool {
    match inner.secure_cookie {
        SecureCookieMode::Always => true,
        SecureCookieMode::Never => false,
        SecureCookieMode::Auto => forwarded_https(headers) || !is_loopback_host(headers),
    }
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
fn origin_matches(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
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

/// Whether any ambient credential rides this request (existence only; the
/// handler still verifies the value): the session cookie in any Cookie
/// header segment, a configured Access assertion header, or a configured
/// trusted proxy's identity header.
fn has_ambient_credential(
    headers: &HeaderMap,
    access_configured: bool,
    trusted_proxy_configured: bool,
) -> bool {
    let cookie = headers.get_all(header::COOKIE).iter().any(|value| {
        value.to_str().is_ok_and(|text| {
            text.split(';').any(|part| {
                part.trim()
                    .strip_prefix(SESSION_COOKIE)
                    .is_some_and(|rest| rest.starts_with('='))
            })
        })
    });
    cookie
        || (access_configured && headers.contains_key(crate::access::ACCESS_HEADER))
        || (trusted_proxy_configured && headers.contains_key(PROXY_IDENTITY_HEADER))
}

/// The CSRF-1 predicate, in order: safe methods pass; a verified entry
/// principal passes (L2 Q5 — the dispatch is itself the authentication); a
/// Bearer Authorization passes (a browser cross-site request cannot forge
/// the custom header); with no ambient credential there is nothing to ride,
/// so the request passes; otherwise the Origin must match, and a missing
/// or unreadable Origin refuses — deliberately stricter than the device
/// door, which lets `Sec-Fetch-Site: same-origin` stand in (pack D1).
///
/// Pure: no I/O, no locks, no clock. `origin_gate` is its only caller beside
/// the tests.
pub(super) fn csrf_origin_ok(
    method: &axum::http::Method,
    headers: &HeaderMap,
    has_entry_principal: bool,
    allowed: Option<&[String]>,
    access_configured: bool,
    trusted_proxy_configured: bool,
) -> bool {
    use axum::http::Method;
    if matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    ) {
        return true;
    }
    if has_entry_principal {
        return true;
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split_whitespace()
                .next()
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        });
    if bearer {
        return true;
    }
    if !has_ambient_credential(headers, access_configured, trusted_proxy_configured) {
        return true;
    }
    origin_matches(headers, allowed)
}

/// CSRF-1 phase 2 for the credential-bearing sign-ins (`/auth`, `/join`):
/// an Origin present must match the expected set; absent that, a
/// `Sec-Fetch-Site` present must say `same-origin` (`none` does not pass —
/// these are fetch POSTs, not navigations); with neither marker the caller
/// is not a browser riding ambient authority and the credential in the body
/// decides, as today (the entry exchange arrives exactly this way).
pub(super) fn sign_in_origin_refused(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
    if headers.contains_key(header::ORIGIN) {
        return !origin_matches(headers, allowed);
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        return !site.trim().eq_ignore_ascii_case("same-origin");
    }
    false
}

/// CSRF-1 phase 2 for `GET /next?code=…`: only a top-level navigation
/// (`none`, `same-origin`, or no marker) may redeem the code. A cross-site
/// or same-site fetch marker refuses before the code is spent.
pub(super) fn login_link_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.trim().eq_ignore_ascii_case("cross-site")
                || value.trim().eq_ignore_ascii_case("same-site")
        })
}

pub(super) fn session_cookie(token: &[u8; 32], secure: bool) -> HeaderValue {
    let mut cookie = format!(
        "{SESSION_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        hex::encode(token),
        SESSION_LIFETIME_MS / 1000
    );
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a valid Set-Cookie")
}

/// The clear mirrors [`session_cookie`]'s attributes, `Secure` included: a clear that drops them is
/// a different cookie in every browser that checks.
pub(super) fn clear_session_cookie(secure: bool) -> HeaderValue {
    let mut cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a valid Set-Cookie")
}
