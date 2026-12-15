//! The local entry's gate: loopback peer, loopback `Host` allowlist and same-origin on
//! state-changing browser requests.
//!
//! The local entry is the device's own loopback listener (`127.0.0.1:<device port>`), and the
//! local-workspace trust boundary is the proof: one operator at this machine, no sign-in, no
//! cookie and no panel token. Scope is a property of the listener, never of a header or token.
//!
//! Three checks, in order, each a closed code:
//! 1. **Peer** — the TCP peer must be loopback (`403 loopback_only`). This is the one check that
//!    keeps a remote caller out even if a reverse proxy forwards to the local port.
//! 2. **Host** — the normalized `Host` must be `127.0.0.1`, `localhost` or `::1`
//!    (`421 host_not_allowed`). A DNS name resolving to this machine cannot reach the local
//!    entry (the DNS-rebinding guard), and a proxy forwarding a public hostname is refused.
//! 3. **Same-origin on state-changing methods** — a `POST`/`PUT`/`PATCH`/`DELETE` on a browser
//!    route must carry this local origin in `Origin`, or — when a browser omits `Origin` —
//!    `Sec-Fetch-Site: same-origin` (`403 origin_not_allowed`). A cross-site form or fetch
//!    cannot make the local entry act on the operator's behalf.
//!
//! Programmatic doors (`/mcp`, `/helper`, `/api/state`, `/api/authorize`) keep their own bearer
//! gates and are not browser routes: the outer loopback/Host layer still covers them, the
//! same-origin layer does not (a non-browser client sends no `Origin`).

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::entry::headers;

use super::{error_response, AppState};

/// The closed refusals of the local gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalRefusal {
    /// The TCP peer is not on this machine.
    Remote,
    /// The `Host` header is not a loopback name.
    Host,
    /// A state-changing browser request came from another origin.
    Origin,
}

impl IntoResponse for LocalRefusal {
    fn into_response(self) -> Response {
        match self {
            LocalRefusal::Remote => {
                error_response(StatusCode::FORBIDDEN, "loopback_only", None).into_response()
            }
            LocalRefusal::Host => {
                error_response(StatusCode::MISDIRECTED_REQUEST, "host_not_allowed", None)
                    .into_response()
            }
            LocalRefusal::Origin => {
                error_response(StatusCode::FORBIDDEN, "origin_not_allowed", None).into_response()
            }
        }
    }
}

/// Whether `headers`' `Host` normalizes to a loopback name: `127.0.0.1`, `localhost` or `::1`.
///
/// A missing or malformed `Host` is refused: every HTTP/1.1 browser request carries one, and
/// HTTP/1.0 has no business on the local entry.
pub(super) fn local_host_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = headers::request_host(headers) else {
        return false;
    };
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1")
}

/// Whether a state-changing browser request carries this local origin (or a browser's same-origin
/// fetch metadata when `Origin` is omitted).
pub(super) fn same_origin(port: u16, method: &Method, headers: &HeaderMap) -> bool {
    if !matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return true;
    }
    match headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        Some(origin) => {
            let origin = origin.trim_end_matches('/');
            [
                format!("http://127.0.0.1:{port}"),
                format!("http://localhost:{port}"),
                format!("http://[::1]:{port}"),
            ]
            .iter()
            .any(|allowed| origin.eq_ignore_ascii_case(allowed))
        }
        // No Origin at all: a browser that says same-origin may pass; anything else (including no
        // metadata) is refused, because a cookie-less cross-site form has no origin marker either.
        None => headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|site| site.eq_ignore_ascii_case("same-origin")),
    }
}

/// The gate as one pure decision: peer, then Host, then same-origin on state-changing methods.
pub(super) fn local_gate(
    peer: SocketAddr,
    port: u16,
    headers: &HeaderMap,
    method: &Method,
) -> Result<(), LocalRefusal> {
    if !peer.ip().is_loopback() {
        return Err(LocalRefusal::Remote);
    }
    if !local_host_allowed(headers) {
        return Err(LocalRefusal::Host);
    }
    if !same_origin(port, method, headers) {
        return Err(LocalRefusal::Origin);
    }
    Ok(())
}

/// Outer layer over the whole local router: loopback peer and loopback `Host`.
///
/// Runs before every route, probe and fallback. The per-handler peer checks stay as defense in
/// depth; a handler cannot be reached through this layer from off the machine or under a public
/// hostname.
pub(super) async fn local_entry_gate(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    if !peer.ip().is_loopback() {
        return LocalRefusal::Remote.into_response();
    }
    if !local_host_allowed(request.headers()) {
        return LocalRefusal::Host.into_response();
    }
    let _ = app;
    next.run(request).await
}

/// Layer over the browser/local-runtime routes: the outer checks plus same-origin on
/// state-changing methods. Programmatic bearer doors are mounted outside this layer.
pub(super) async fn local_browser_gate(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    match local_gate(peer, app.port, request.headers(), request.method()) {
        Ok(()) => next.run(request).await,
        Err(refusal) => refusal.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn loopback(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).expect("a header name"),
                HeaderValue::from_str(value).expect("a header value"),
            );
        }
        map
    }

    #[test]
    fn the_local_gate_is_loopback_then_host_then_origin() {
        let local = loopback(7737);
        let host = headers(&[("host", "127.0.0.1:7737")]);

        // Loopback + loopback Host + GET: allowed.
        assert_eq!(local_gate(local, 7737, &host, &Method::GET), Ok(()));
        // A remote peer is the first refusal, even with a loopback Host.
        assert_eq!(
            local_gate(
                SocketAddr::from(([192, 0, 2, 10], 7737)),
                7737,
                &host,
                &Method::GET
            ),
            Err(LocalRefusal::Remote)
        );
        // A public Host (the reverse proxy forwarding a hub hostname) is refused with 421.
        let public = headers(&[("host", "console.saisi.online")]);
        assert_eq!(
            local_gate(local, 7737, &public, &Method::GET),
            Err(LocalRefusal::Host)
        );
        // Missing Host is refused too.
        assert_eq!(
            local_gate(local, 7737, &HeaderMap::new(), &Method::GET),
            Err(LocalRefusal::Host)
        );
        // localhost and ::1 are loopback hosts; a port is ignored.
        assert_eq!(
            local_gate(
                local,
                7737,
                &headers(&[("host", "localhost:7737")]),
                &Method::GET
            ),
            Ok(())
        );
        assert_eq!(
            local_gate(
                local,
                7737,
                &headers(&[("host", "[::1]:7737")]),
                &Method::GET
            ),
            Ok(())
        );
    }

    #[test]
    fn state_changing_requests_need_the_local_origin() {
        let local = loopback(7737);
        let host = headers(&[("host", "127.0.0.1:7737")]);
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            // No Origin and no Sec-Fetch-Site: refused (a cross-site form sends neither).
            assert_eq!(
                local_gate(local, 7737, &host, &method),
                Err(LocalRefusal::Origin),
                "{method}"
            );
            // Sec-Fetch-Site same-origin: a browser omitting Origin is allowed.
            let mut fetch = host.clone();
            fetch.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
            assert_eq!(local_gate(local, 7737, &fetch, &method), Ok(()), "{method}");
            // A cross-site fetch is refused.
            let mut cross = host.clone();
            cross.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
            assert_eq!(
                local_gate(local, 7737, &cross, &method),
                Err(LocalRefusal::Origin),
                "{method}"
            );
            // Exact local Origin is allowed; foreign, null and https variants are refused.
            for allowed in [
                "http://127.0.0.1:7737",
                "http://localhost:7737",
                "http://[::1]:7737",
            ] {
                let mut own = host.clone();
                own.insert(header::ORIGIN, HeaderValue::from_str(allowed).unwrap());
                assert_eq!(
                    local_gate(local, 7737, &own, &method),
                    Ok(()),
                    "{method} {allowed}"
                );
            }
            for foreign in [
                "https://console.saisi.online",
                "http://127.0.0.1:7738",
                "http://192.168.1.4:7737",
                "null",
            ] {
                let mut other = host.clone();
                other.insert(header::ORIGIN, HeaderValue::from_str(foreign).unwrap());
                assert_eq!(
                    local_gate(local, 7737, &other, &method),
                    Err(LocalRefusal::Origin),
                    "{method} {foreign}"
                );
            }
            // GET is never origin-checked.
            assert_eq!(local_gate(local, 7737, &host, &Method::GET), Ok(()));
        }
    }
}
