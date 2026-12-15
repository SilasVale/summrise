//! The hub entry's browser Origin policy.
//!
//! Production entries sit behind a TLS reverse proxy: the public origin is `https://<allowed_host>`
//! and nothing else. A loopback entry (a local/test hub, or the C5c-6 browser hub fixture) speaks
//! plain HTTP on a loopback literal, so `http://<loopback-host>[:port]` is accepted **only** when
//! the allowlisted host is itself one of `localhost`, `127.0.0.1` or `::1`/`[::1]`. A public
//! hostname never gets an HTTP origin, and an opaque `null`, foreign host, userinfo or path is
//! refused everywhere.

use super::auth::AuthError;

/// Whether `origin` is one of the allowlisted origins for this door.
pub(crate) fn origin_allowed_for(origin: &str, allowed_hosts: &[String]) -> bool {
    let origin = origin.trim_end_matches('/');
    allowed_hosts
        .iter()
        .any(|host| origin_matches_host(origin, host.trim_end_matches('/')))
}

/// Whether `host` is one of the loopback literals that may be reached over plaintext HTTP.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.trim_matches(|c| c == '[' || c == ']'),
        "localhost" | "127.0.0.1" | "::1"
    )
}

/// One allowlisted host against one Origin: `https://<host>` always; `http://<host>[:port]` only
/// for a loopback literal host.
fn origin_matches_host(origin: &str, host: &str) -> bool {
    if let Some(named) = origin.strip_prefix("https://") {
        return named.eq_ignore_ascii_case(host);
    }
    let Some(named) = origin.strip_prefix("http://") else {
        return false;
    };
    if !is_loopback_host(host) {
        return false;
    }
    // The authority must be exactly the allowlisted loopback host with an optional numeric port:
    // no userinfo, path, query or fragment.
    if named.contains('@') || named.contains('/') || named.contains('?') || named.contains('#') {
        return false;
    }
    let (named_host, port) = split_authority(named);
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    normalize_host(&named_host).eq_ignore_ascii_case(normalize_host(host))
}

/// Split `host[:port]` / `[v6][:port]` into its host (brackets kept for IPv6) and optional port.
fn split_authority(authority: &str) -> (String, Option<&str>) {
    if let Some(rest) = authority.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((inside, after)) => {
                let host = format!("[{inside}]");
                if after.is_empty() {
                    (host, None)
                } else if let Some(port) = after.strip_prefix(':') {
                    (host, Some(port))
                } else {
                    (host, Some("invalid"))
                }
            }
            None => (authority.to_owned(), Some("invalid")),
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host.to_owned(), Some(port)),
        _ => (authority.to_owned(), None),
    }
}

fn normalize_host(host: &str) -> &str {
    host.trim_matches(|c| c == '[' || c == ']')
}

/// Apply the door's origin policy to a presented `Origin` header value.
pub(crate) fn check_origin(origin: &str, allowed_hosts: &[String]) -> Result<(), AuthError> {
    if origin_allowed_for(origin, allowed_hosts) {
        Ok(())
    } else {
        Err(AuthError::CrossOrigin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public() -> Vec<String> {
        vec!["console.saisi.online".to_owned()]
    }

    fn loopback() -> Vec<String> {
        vec![
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
            "[::1]".to_owned(),
        ]
    }

    #[test]
    fn a_public_host_keeps_https_only() {
        assert!(origin_allowed_for(
            "https://console.saisi.online",
            &public()
        ));
        assert!(origin_allowed_for(
            "https://CONSOLE.saisi.online/",
            &public()
        ));
        assert!(!origin_allowed_for(
            "http://console.saisi.online",
            &public()
        ));
        assert!(!origin_allowed_for(
            "https://console.saisi.online:8443",
            &public()
        ));
        assert!(!origin_allowed_for("https://evil.example", &public()));
        assert!(!origin_allowed_for("null", &public()));
        assert!(!origin_allowed_for(
            "http://console.saisi.online@evil.example",
            &public()
        ));
    }

    #[test]
    fn a_loopback_host_also_accepts_plaintext_http_with_an_optional_port() {
        for origin in [
            "http://localhost",
            "http://localhost:7736",
            "http://127.0.0.1:7736",
            "http://[::1]:7736",
            "http://[::1]",
            "https://localhost",
        ] {
            assert!(origin_allowed_for(origin, &loopback()), "{origin}");
        }
        // A loopback allowlist only names loopback origins: a foreign host or userinfo is refused.
        for origin in [
            "http://evil.example:7736",
            "http://localhost@evil.example",
            "http://localhost:notaport",
            "http://localhost/path",
            "null",
            "http://localhost.evil.example",
        ] {
            assert!(!origin_allowed_for(origin, &loopback()), "{origin}");
        }
        // An IPv6 allowlist without brackets matches the bracketed origin authority.
        assert!(origin_allowed_for("http://[::1]:7736", &["::1".to_owned()]));
    }
}
