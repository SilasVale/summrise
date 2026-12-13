//! The CSRF-1 predicates: which writes must present an Origin, and which signed-in
//! paths may be reached from a cross-site page.
//!
//! Split from `forwarded.rs` by cluster. Everything here is pure: no I/O, no locks,
//! no clock.

use axum::http::{header, HeaderMap};

use crate::http::{PROXY_IDENTITY_HEADER, SESSION_COOKIE};

use super::origin::origin_matches;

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
pub(crate) fn csrf_origin_ok(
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
pub(crate) fn sign_in_origin_refused(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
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
pub(crate) fn login_link_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.trim().eq_ignore_ascii_case("cross-site")
                || value.trim().eq_ignore_ascii_case("same-site")
        })
}
