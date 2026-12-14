//! The session cookie: how it is minted and cleared, and when it earns `Secure`.
//!
//! Split from `forwarded.rs` by cluster: the mode parsed from the environment, the
//! per-request decision over the forwarded scheme and host, and the two header values.

use axum::http::{HeaderMap, HeaderValue};

use crate::auth::SESSION_LIFETIME_MS;
use crate::config::StartupError;
use crate::hex;
use crate::http::{Inner, SECURE_COOKIE_ENV, SESSION_COOKIE};

use super::origin::{forwarded_https, is_loopback_host};

/// How the session cookie earns its `Secure` attribute (CSRF-1 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecureCookieMode {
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
pub(crate) fn parse_secure_cookie(value: Option<String>) -> Result<SecureCookieMode, StartupError> {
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

/// Whether the session cookie minted or cleared for this request carries
/// `Secure` (CSRF-1 §8, replacing the old proto-only `secure_request`).
///
/// Auto is secure by default — an edge that forgets `x-forwarded-proto`, and
/// any future direct-TLS deployment, get the attribute — with one exception:
/// a loopback Host with no HTTPS signal keeps plain-HTTP local development
/// working. A plaintext LAN deployment therefore fails closed (browsers
/// refuse the cookie) until the operator sets `SECURE_COOKIE_ENV=0`.
pub(crate) fn secure_cookie(inner: &Inner, headers: &HeaderMap) -> bool {
    match inner.secure_cookie {
        SecureCookieMode::Always => true,
        SecureCookieMode::Never => false,
        SecureCookieMode::Auto => forwarded_https(headers) || !is_loopback_host(headers),
    }
}

pub(crate) fn session_cookie(token: &[u8; 32], secure: bool) -> HeaderValue {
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
pub(crate) fn clear_session_cookie(secure: bool) -> HeaderValue {
    let mut cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a valid Set-Cookie")
}
