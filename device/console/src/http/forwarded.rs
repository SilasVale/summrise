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
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, HeaderValue, Request, StatusCode};
    use axum::response::Response;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use tower::ServiceExt;

    use crate::assertion;
    use crate::workspace::{PrincipalId, Role};

    use super::super::{lock, session::new_session, Console};

    async fn body_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    // ---- CSRF-1 (L34 pack): origin gate, Secure cookie mode, sign-in origin check ----
    //
    // RED-first per the task pack: these tests name the production functions
    // (`csrf_origin_ok`, `parse_allowed_origins`, `parse_secure_cookie`,
    // `secure_cookie`) that the fix must provide. Env parsing is tested only
    // through the pure parsers; integration fixtures inject `allowed_origins`
    // / `secure_cookie` into `Inner` instead of mutating process env.

    fn csrf_verb(verb: &str) -> axum::http::Method {
        verb.parse().expect("a method")
    }

    fn csrf_map(entries: &[(&'static str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in entries {
            headers.insert(
                name.parse::<axum::http::HeaderName>()
                    .expect("a header name"),
                value.parse().expect("a header value"),
            );
        }
        headers
    }

    const CSRF_COOKIE: &str = "summrise_session=00";
    const CSRF_EVIL_ORIGIN: &str = "https://evil.example";
    const CSRF_GOOD_ORIGIN: &str = "https://console.test";

    /// G-U1/G-U2: safe methods always pass; the state-changing set is exactly
    /// POST/PUT/PATCH/DELETE even though PUT/PATCH have no route today.
    #[test]
    fn csrf_pure_safe_methods_pass_and_state_changing_set_is_closed() {
        for verb in ["GET", "HEAD", "OPTIONS", "TRACE"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U1: {verb} is a safe method and must pass"
            );
        }
        for verb in ["PUT", "PATCH", "DELETE", "POST"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                !csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U2: {verb} with a foreign origin and a session cookie is refused"
            );
        }
    }

    /// G-U3/G-U4/G-U15/G-U18: no usable Origin for an ambient-credential write
    /// is a refusal, including the device-paradigm deviation D1 (a
    /// `Sec-Fetch-Site: same-origin` header does not rescue it) and the
    /// literal `null` origin.
    #[test]
    fn csrf_pure_missing_or_unusable_origin_is_refused() {
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("sec-fetch-site", "same-origin")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U3/D1: cookie POST without Origin is refused even with Sec-Fetch-Site: same-origin"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "null")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U4: the literal null origin never matches"
        );
        let mut headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_bytes(&[0xff, 0xfe]).expect("raw bytes"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U15: a non-UTF-8 Origin is refused"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U18: derivation without a Host header cannot match, so it refuses"
        );
    }

    /// G-U5/G-U6/G-U7/G-U16: comparison is whole-string, ASCII case-insensitive,
    /// trailing-slash tolerant, port-literal, and an env list replaces (never
    /// augments) host derivation.
    #[test]
    fn csrf_pure_origin_comparison_rules() {
        let allowed = [CSRF_GOOD_ORIGIN.to_owned()];
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "https://console.test/")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U5: a trailing slash on Origin is ignored"
        );
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "HTTPS://CONSOLE.TEST")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U6: comparison ignores ASCII case"
        );
        let ported = ["https://console.test:7738".to_owned()];
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_GOOD_ORIGIN)]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&ported),
                false,
                false
            ),
            "G-U7: ports compare literally; no default-port normalisation"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "console.test"),
            ("origin", "http://console.test"),
        ]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U16: the derived origin is not consulted when an env list is set"
        );
    }

    /// G-U8/G-U9/G-U10/G-U11: no ambient credential passes; a Bearer scheme
    /// (any case) exempts; a non-Bearer Authorization does not; a verified
    /// entry principal exempts (L2 Q5).
    #[test]
    fn csrf_pure_exemptions_and_no_ambient_pass() {
        let headers = csrf_map(&[]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U8: no cookie, no Access header, no proxy header: nothing to ride, gate passes"
        );
        for scheme in ["Bearer x", "bearer x", "BEARER x"] {
            let headers = csrf_map(&[
                ("cookie", CSRF_COOKIE),
                ("authorization", scheme),
                ("origin", CSRF_EVIL_ORIGIN),
            ]);
            assert!(
                csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
                "G-U9: {scheme} exempts even beside a cookie"
            );
        }
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("authorization", "Basic x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U10: a non-Bearer Authorization does not exempt"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, true, None, false, false),
            "G-U11: a verified entry principal exempts (extension present)"
        );
    }

    /// G-U12/G-U13/G-U14 plus the trusted-proxy trigger: ambient detection is
    /// existence-only across every Cookie header and the Access/proxy headers,
    /// and only when the corresponding feature is configured.
    #[test]
    fn csrf_pure_ambient_triggers() {
        let headers = csrf_map(&[
            ("cf-access-jwt-assertion", "x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, true, false),
            "G-U12: configured Access plus its header triggers the gate before any session exists"
        );
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U13: the same header with Access unconfigured is not ambient"
        );
        let headers = csrf_map(&[
            ("x-forwarded-user", "operator"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, true),
            "the proxy identity header triggers only when a trusted proxy is configured"
        );
        let mut headers = csrf_map(&[("origin", CSRF_EVIL_ORIGIN)]);
        headers.append("cookie", "unrelated=1".parse().expect("a header value"));
        headers.append(
            "cookie",
            "other=2; summrise_session=00"
                .parse()
                .expect("a header value"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U14: the session cookie in a second Cookie header still triggers"
        );
    }

    /// G-U17: host derivation carries the port and the forwarded-proto signal.
    #[test]
    fn csrf_pure_host_derivation() {
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("x-forwarded-proto", "https"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U17: derived https://h:8443 matches the Origin"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "without the https signal the derived scheme is http, so https Origin refuses"
        );
    }

    /// G-E1..G-E5: the allowed-origins env parser.
    #[test]
    fn csrf_allowed_origins_env_parsing() {
        assert_eq!(parse_allowed_origins(None).unwrap(), None, "G-E1");
        assert_eq!(
            parse_allowed_origins(Some(
                "  https://a.example , https://b.example:8443/ ".to_owned()
            ))
            .unwrap(),
            Some(vec![
                "https://a.example".to_owned(),
                "https://b.example:8443".to_owned()
            ]),
            "G-E2: trim each entry and strip the trailing slash"
        );
        for raw in ["", " , ", "   "] {
            assert_eq!(
                parse_allowed_origins(Some(raw.to_owned())).unwrap(),
                None,
                "G-E3: {raw:?} is unset semantics"
            );
        }
        let bare_host = parse_allowed_origins(Some("a.example".to_owned()));
        assert!(
            matches!(
                bare_host,
                Err(StartupError::EnvValue {
                    name: ALLOWED_ORIGINS_ENV,
                    ..
                })
            ),
            "G-E4: a bare host without scheme fails startup naming the env var: {bare_host:?}"
        );
        for raw in [
            "https://a.example/path",
            "https://a.example?x=1",
            "ftp://a.example",
            "https://",
        ] {
            assert!(
                matches!(
                    parse_allowed_origins(Some(raw.to_owned())),
                    Err(StartupError::EnvValue { .. })
                ),
                "G-E5: {raw} is not a bare scheme://authority origin"
            );
        }
    }

    /// G-SEC1: the Secure-cookie env parser is a closed three-state domain.
    #[test]
    fn csrf_secure_cookie_env_parsing() {
        assert_eq!(
            parse_secure_cookie(None).unwrap(),
            SecureCookieMode::Auto,
            "G-SEC1: unset is automatic"
        );
        assert_eq!(
            parse_secure_cookie(Some("1".to_owned())).unwrap(),
            SecureCookieMode::Always,
            "G-SEC1: 1 is always Secure"
        );
        assert_eq!(
            parse_secure_cookie(Some("0".to_owned())).unwrap(),
            SecureCookieMode::Never,
            "G-SEC1: 0 is the plaintext escape hatch"
        );
        assert!(
            matches!(
                parse_secure_cookie(Some("yes".to_owned())),
                Err(StartupError::EnvValue {
                    name: SECURE_COOKIE_ENV,
                    ..
                })
            ),
            "G-SEC1: any other value fails startup naming the env var"
        );
    }

    /// A console for the gate matrix: env-equivalent fields injected into
    /// `Inner` (never process env), both feature flags on, one live session.
    async fn csrf_console(
        allowed: Option<Vec<String>>,
        secure: SecureCookieMode,
    ) -> (Console, String) {
        let mut console = super::super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.allowed_origins = allowed;
            inner.secure_cookie = secure;
            inner.c1_assertions = true;
            inner.p3_principals = true;
        }
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        (console, format!("summrise_session={}", hex::encode(&token)))
    }

    #[derive(Clone, Copy, PartialEq)]
    enum CsrfCred {
        Cookie,
        None,
        Bearer,
    }

    /// The 32 write endpoints of the pack's D-COUNT enumeration (15 A + 8 B +
    /// 6 C + 3 D), as (method, path, credential shape).
    fn csrf_endpoints() -> Vec<(&'static str, String, CsrfCred)> {
        let id = "ab".repeat(32);
        let mid = "cd".repeat(32);
        let cookie = CsrfCred::Cookie;
        let mut table: Vec<(&'static str, String, CsrfCred)> = vec![
            // A: cookie-ambient with a JSON body (15)
            ("POST", format!("/fleet/{id}/name"), cookie),
            ("POST", format!("/fleet/{id}/connections"), cookie),
            ("POST", "/grants".to_owned(), cookie),
            ("POST", "/tokens".to_owned(), cookie),
            ("POST", "/workspace/policy".to_owned(), cookie),
            ("POST", "/workspace/grants".to_owned(), cookie),
            ("POST", "/workspace/services".to_owned(), cookie),
            ("POST", "/workspace/services/revoke".to_owned(), cookie),
            ("POST", "/workspace/shares".to_owned(), cookie),
            ("POST", "/workspace/shares/revoke".to_owned(), cookie),
            ("POST", "/workspace/mesh".to_owned(), cookie),
            ("POST", "/members/join-codes".to_owned(), cookie),
            ("POST", format!("/members/{mid}/role"), cookie),
            ("POST", "/mcp".to_owned(), cookie),
            ("POST", assertion::MINT_PATH.to_owned(), cookie),
            // B: cookie-ambient without a body (8)
            ("POST", "/logout".to_owned(), cookie),
            ("POST", "/enroll".to_owned(), cookie),
            ("POST", format!("/tokens/{id}/rotate"), cookie),
            ("POST", format!("/members/{mid}/remove"), cookie),
            ("DELETE", format!("/fleet/{id}"), cookie),
            ("DELETE", format!("/fleet/{id}/connections/conn1"), cookie),
            ("DELETE", format!("/tokens/{id}"), cookie),
            ("DELETE", "/workspace/mesh".to_owned(), cookie),
            // C: credential-shaped (6)
            ("POST", "/auth".to_owned(), cookie),
            ("POST", "/join".to_owned(), cookie),
            ("POST", "/devices".to_owned(), CsrfCred::None),
            ("POST", "/peer/resolve".to_owned(), cookie),
            ("POST", "/mcp/all".to_owned(), CsrfCred::Bearer),
            ("POST", format!("/mcp/{id}"), CsrfCred::Bearer),
            // D: ops (3)
            ("POST", "/ops/takeover".to_owned(), cookie),
            ("POST", "/ops/heartbeat".to_owned(), cookie),
            ("POST", "/ops/capability".to_owned(), cookie),
        ];
        table.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        table
    }

    fn csrf_request(
        method: &str,
        path: &str,
        cred: CsrfCred,
        cookie: &str,
        origin: Option<&str>,
        body: &str,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        request = match cred {
            CsrfCred::Cookie => request.header(header::COOKIE, cookie),
            CsrfCred::Bearer => request.header(header::AUTHORIZATION, "Bearer invalid-token"),
            CsrfCred::None => request,
        };
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        request
            .body(Body::from(body.to_owned()))
            .expect("a request")
    }

    async fn csrf_status_error(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let body = body_json(response).await;
        (status, body)
    }

    /// G-A1: a foreign Origin on an ambient-credential write is refused by the
    /// gate on every one of the 32 endpoints (the no-cookie and Bearer rows
    /// reach their handlers instead, proving the refusal is the gate's).
    #[tokio::test]
    async fn csrf_gate_refuses_foreign_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let endpoints = csrf_endpoints();
        assert_eq!(endpoints.len(), 32, "D-COUNT: the route enumeration is 32");
        for (method, path, cred) in &endpoints {
            let request = csrf_request(method, path, *cred, &cookie, Some(CSRF_EVIL_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (status, body) = csrf_status_error(response).await;
            if *cred == CsrfCred::Cookie {
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "G-A1 {method} {path}: {body}"
                );
                assert_eq!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path}"
                );
            } else {
                assert_ne!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path} carries no ambient credential, so the gate must not refuse it: {body}"
                );
            }
        }
    }

    /// G-A2: the matching Origin reaches the handler on every endpoint; the
    /// answer is whatever the handler says, never the gate's code.
    #[tokio::test]
    async fn csrf_gate_passes_matching_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        for (method, path, cred) in csrf_endpoints() {
            let request = csrf_request(method, &path, cred, &cookie, Some(CSRF_GOOD_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A2 {method} {path} must reach its handler: {body}"
            );
        }
    }

    /// G-A3: no Origin at all refuses every cookie-bearing write (D1), with
    /// the refusal carrying `Cache-Control: no-store` and no CORS grant.
    #[tokio::test]
    async fn csrf_gate_refuses_missing_origin_on_cookie_writes() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let mut checked = 0usize;
        for (method, path, cred) in csrf_endpoints() {
            if cred != CsrfCred::Cookie {
                continue;
            }
            checked += 1;
            let request = csrf_request(method, &path, cred, &cookie, None, "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let cache_control_missing_origin = response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let cors = response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN);
            let (status, body) = csrf_status_error(response).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "G-A3 {method} {path}");
            assert_eq!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A3 {method} {path}"
            );
            assert_eq!(
                cache_control_missing_origin.as_deref(),
                Some("no-store"),
                "the gate refusal is no-store (it sits outside the no_store layer)"
            );
            assert!(!cors, "the gate never writes a CORS grant");
        }
        assert_eq!(checked, 29, "every cookie-cred row of the 32 was exercised");
    }

    /// The four side-effect proofs: a refused write executes no handler.
    #[tokio::test]
    async fn csrf_refused_writes_execute_no_handler() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let router = console.router();

        // POST /logout refused -> the session is still authenticated.
        let request = csrf_request(
            "POST",
            "/logout",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("a request");
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "a refused cross-origin logout must not clear the session"
        );

        // Seed one token directly; refused rotate and delete leave it listed.
        let workspace_id = console.inner.workspace_id();
        let (meta, _secret) = lock(&console.inner.tokens)
            .create_for(
                crate::tokens::Draft {
                    name: "csrf-probe".to_owned(),
                    scope: crate::tokens::TokenScope::Device("ab".repeat(32)),
                    tools: vec!["files.read".to_owned()],
                    advertised_tools: std::collections::BTreeSet::new(),
                    allow_destructive: false,
                    expires_in_s: None,
                    grant_epoch: None,
                    role: None,
                },
                |_| true,
                1_000,
                &workspace_id,
            )
            .expect("the seed token mints");
        for (method, path) in [
            ("POST", format!("/tokens/{}/rotate", meta.id)),
            ("DELETE", format!("/tokens/{}", meta.id)),
        ] {
            let request = csrf_request(
                method,
                &path,
                CsrfCred::Cookie,
                &cookie,
                Some(CSRF_EVIL_ORIGIN),
                "",
            );
            let response = router.clone().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "G-A side-effect {method} {path}"
            );
            let listed = lock(&console.inner.tokens).list_for(&workspace_id);
            assert!(
                listed.iter().any(|token| token.id == meta.id),
                "the refused {method} {path} left the seed token in place"
            );
        }

        // POST /enroll refused -> no new outstanding code.
        let before = lock(&console.inner.codes).status(1_000).outstanding_codes;
        let request = csrf_request(
            "POST",
            "/enroll",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let after = lock(&console.inner.codes).status(1_000).outstanding_codes;
        assert_eq!(
            after, before,
            "a refused cross-origin enroll issues no code (state-count observable)"
        );
    }

    /// §5 observable change + the flag note: the gate precedes 405/404, so an
    /// unregistered method with a bad origin is the gate's 403, and the
    /// flag-off assertion route refuses by the gate before its absence shows.
    #[tokio::test]
    async fn csrf_gate_precedes_405_and_flag_off_404() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = csrf_request(
            "PUT",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "PUT is in the gated set: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));

        // Flag off is the real-console default; csrf_console turned it on, so
        // build the off case from a fresh console with only the session added.
        let mut off = super::super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut off.inner).expect("the test owns the console");
            inner.allowed_origins = Some(vec![CSRF_GOOD_ORIGIN.to_owned()]);
        }
        let (_session, token) = new_session(
            &off.inner,
            "token",
            &off.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let off_cookie = format!("summrise_session={}", hex::encode(&token));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "flag off + foreign origin: the gate refuses before the missing route: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_GOOD_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        // Measured, not assumed: with the flag off the path is unregistered, and
        // the merged page fallback answers its destination redirect (303 to
        // /#principal/assertion), not a JSON 404. The gate's part is only that
        // the request reached the router at all.
        assert_eq!(
            status,
            StatusCode::SEE_OTHER,
            "flag off + good origin reaches the router (page fallback redirect): {body}"
        );
        assert_ne!(body["error"], json!("csrf_origin_refused"));
    }

    /// G-B2/G-B4 (+ invalid-bearer shapes of G-B1/G-B3): Bearer API clients
    /// are never the gate's business. Valid-grant Bearer flows are covered by
    /// the pre-existing MCP/entry suites (G-SIGN7 / full-package run).
    #[tokio::test]
    async fn csrf_bearer_clients_pass_the_gate() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let bearer = format!("Bearer {}", hex::encode(&token));
        let token_body = json!({ "name": "bearer-probe", "tools": ["files.read"] }).to_string();

        // G-B2: session-token Bearer, no cookie, no Origin.
        let make_token_request = |bearer: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri("/tokens")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, bearer.to_owned())
                .body(Body::from(body.to_owned()))
                .expect("a request")
        };
        let mut request = make_token_request(&bearer, &token_body);
        let response = console
            .router()
            .oneshot(make_token_request(&bearer, &token_body))
            .await
            .expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B2: {body}");

        // G-B4: Bearer and cookie together, foreign Origin: Bearer wins (step 3).
        request
            .headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        request
            .headers_mut()
            .insert(header::ORIGIN, CSRF_EVIL_ORIGIN.parse().unwrap());
        let response = console.router().oneshot(request).await.expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B4: {body}");

        // G-B1/G-B3 shapes: the MCP doors with a Bearer and no Origin reach
        // their own authentication, never the gate.
        for path in ["/mcp/all".to_owned(), format!("/mcp/{}", "ab".repeat(32))] {
            let request = Request::builder()
                .method("POST")
                .uri(path.as_str())
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer invalid-token")
                .body(Body::from(
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
                ))
                .expect("a request");
            let response = console.router().oneshot(request).await.expect("answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "Bearer on {path} must not be gate-refused: {body}"
            );
        }
    }

    /// G-S1/G-S2/G-S3: safe methods are untouched, including the side-effect
    /// GET /next without a code (its source gate is the SIGN phase, below).
    #[tokio::test]
    async fn csrf_safe_methods_keep_todays_answers() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        // G-S1
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK, "G-S1");
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "G-S1"
        );
        // G-S2
        let request = Request::builder()
            .method("GET")
            .uri("/fleet")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "G-S2 reaches its handler"
        );
        // G-S3: /next without a code just redirects home, whatever the Origin.
        let request = Request::builder()
            .method("GET")
            .uri("/next")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(response.status(), StatusCode::FORBIDDEN, "G-S3");
        // OPTIONS is not state-changing: the router's own 405 stands.
        let request = csrf_request(
            "OPTIONS",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "OPTIONS passes the gate to the router"
        );
    }

    /// G-SEC2..G-SEC6/G-SEC8 over the real `/auth` Set-Cookie, plus the
    /// G-SEC7 mirror pair (set and clear agree under identical headers).
    #[tokio::test]
    async fn csrf_secure_cookie_modes_over_auth() {
        async fn auth_set_cookie(
            mode: SecureCookieMode,
            host: &str,
            proto: Option<&str>,
        ) -> String {
            let (console, _cookie) = csrf_console(None, mode).await;
            let request = Request::builder()
                .method("POST")
                .uri("/auth")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::HOST, host)
                .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
                .expect("a request");
            let mut request = request;
            if let Some(proto) = proto {
                request
                    .headers_mut()
                    .insert("x-forwarded-proto", proto.parse().unwrap());
            }
            let response = console.router().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "the auth itself succeeds"
            );
            response
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|value| value.to_str().ok())
                .expect("a session cookie")
                .to_owned()
        }
        let set = auth_set_cookie(SecureCookieMode::Auto, "console.example.com", None).await;
        assert!(set.contains("; Secure"), "G-SEC2 (RED on main): {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "localhost:7738", None).await;
        assert!(
            !set.contains("; Secure"),
            "G-SEC3 loopback dev fallback: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Auto, "127.0.0.1:7738", Some("https")).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC4 loopback with https signal: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Always, "localhost", None).await;
        assert!(set.contains("; Secure"), "G-SEC5: {set}");
        let set = auth_set_cookie(
            SecureCookieMode::Never,
            "console.example.com",
            Some("https"),
        )
        .await;
        assert!(!set.contains("; Secure"), "G-SEC6: {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "nas.lan", None).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC8: plaintext LAN hosts fail closed by design (operator sets env=0): {set}"
        );

        // G-SEC7: /auth set and /logout clear under the same headers agree.
        let (console, _unused) = csrf_console(
            Some(vec!["http://console.example.com".to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let set_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("set cookie")
            .to_owned();
        let token = body_json(response).await["token"]
            .as_str()
            .expect("the minted token")
            .to_owned();
        let request = Request::builder()
            .method("POST")
            .uri("/logout")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .header(header::COOKIE, format!("summrise_session={token}"))
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let clear_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("clear cookie")
            .to_owned();
        assert_eq!(
            set_cookie.contains("; Secure"),
            clear_cookie.contains("; Secure"),
            "G-SEC7 mirror pair: set={set_cookie} clear={clear_cookie}"
        );
        assert!(
            set_cookie.contains("; Secure"),
            "G-SEC7 pair is Secure here: {set_cookie}"
        );
    }

    /// G-SIGN1..G-SIGN4: credential-bearing sign-ins (no ambient cookie to
    /// trigger the gate) carry their own source check.
    #[tokio::test]
    async fn csrf_sign_in_handlers_refuse_cross_origin() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let good_token = json!({ "token": "11".repeat(32) }).to_string();

        // G-SIGN1: foreign Origin on /auth mints nothing.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert!(
            !response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN1 mints no session"
        );
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN1");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN1");

        // G-SIGN2: no Origin but a cross-site fetch marker.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN2");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN2");

        // G-SIGN3: neither marker, wrong token: today's shape stands.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "token": "00".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "G-SIGN3");
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-SIGN3");

        // G-SIGN4: foreign Origin on /join.
        let request = Request::builder()
            .method("POST")
            .uri("/join")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(json!({ "code": "whatever" }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN4");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN4");
    }

    /// G-SIGN5/G-SIGN6: a cross-site-framed /next refuses before spending the
    /// one-time code; the same code then redeems under a `none` navigation.
    #[tokio::test]
    async fn csrf_login_link_refuses_cross_site_without_spending() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let code = "a".repeat(64);
        crate::store::write_login_code(
            &console.inner.data,
            &crate::store::LoginCode {
                code: code.clone(),
                expires_at_ms: 9_999,
            },
        )
        .expect("the login code is written");
        let next = |site: &str| {
            Request::builder()
                .method("GET")
                .uri(format!("/next?code={code}"))
                .header("sec-fetch-site", site.to_owned())
                .body(Body::empty())
                .expect("a request")
        };
        let response = console
            .router()
            .oneshot(next("cross-site"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "G-SIGN5");
        // G-SIGN6: the code survived the refusal and redeems as a navigation.
        let response = console
            .router()
            .oneshot(next("none"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "G-SIGN6");
        assert!(
            response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN6 sets the session cookie"
        );
    }
}
