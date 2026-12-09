//! The public router and its TLS listener.
//!
//! The router is the static page plus `/entry/identity`, and nothing else: no loopback route is
//! ever merged into it. The listener accepts TLS, then hands each connection to hyper with the
//! router; a plaintext connection fails the handshake and is dropped without an HTTP answer.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Extension};
use axum::http::{header, HeaderValue, Request};
use axum::middleware;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use rustls::ServerConfig;
use summrise_console_page::{static_router, StaticPage};
use summrise_mesh::Identity;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use super::identity;
use super::EntryError;

/// Everything the public router's handlers and layers read.
#[derive(Clone)]
pub struct DoorState {
    /// The secret-free page the door serves.
    pub page: Arc<StaticPage>,
    /// This device's mesh identity, the signer of `/entry/identity`.
    pub identity: Arc<Identity>,
    /// SHA-256 of the leaf certificate's SubjectPublicKeyInfo.
    pub spki_sha256: [u8; 32],
    /// The `Host` values the door answers.
    pub allowed_hosts: Arc<Vec<String>>,
    /// The one peer whose forwarded identity headers are believed.
    pub trusted_proxy: Option<std::net::IpAddr>,
}

/// The public router: the page, the identity document, and the guards in front of both.
pub(crate) fn public_router(state: DoorState) -> Router {
    let identity = Router::new()
        .route("/entry/identity", get(identity::identity_document))
        .with_state(state.clone());
    static_router(Arc::clone(&state.page))
        .merge(identity)
        // Outermost first: every answer, including a refusal, carries the store policy; the host
        // gate runs before a handler; the hygiene layer runs before the handler too, so nothing
        // downstream can see a claimed identity.
        .layer(middleware::from_fn(no_store))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            super::headers::host_gate,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            super::headers::hygiene,
        ))
}

/// `cache-control: no-store` on every public answer: nothing here is cacheable.
async fn no_store(request: Request<axum::body::Body>, next: middleware::Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A running entry door.
#[derive(Debug)]
pub struct EntryDoor {
    /// The address actually bound (a configured port 0 becomes a real port).
    ///
    /// Read by the door's tests, which connect to it; production only logs it from `serve`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for EntryDoor {
    fn drop(&mut self) {
        // The door lives exactly as long as its owner's serve loop; dropping the handle stops the
        // listener rather than leaving it accepting after the caller is gone.
        self.task.abort();
    }
}

/// Bind and serve the TLS door, returning the address and the accept task.
pub(crate) async fn serve(
    bind: SocketAddr,
    tls: Arc<ServerConfig>,
    router: Router,
) -> Result<EntryDoor, EntryError> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|source| EntryError::Bind {
            address: bind,
            source,
        })?;
    let address = listener.local_addr().map_err(|source| EntryError::Bind {
        address: bind,
        source,
    })?;
    let acceptor = TlsAcceptor::from(tls);
    eprintln!("summrise-device: entry door listening on https://{address}");
    let task = tokio::spawn(async move {
        loop {
            let (tcp, peer) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    // A transient accept error (a file-descriptor limit, a reset) is not a reason
                    // to stop being a door; a permanent one keeps failing and keeps logging.
                    eprintln!("summrise-device: entry accept error: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };
            let acceptor = acceptor.clone();
            // The peer address is per connection, so the extension is layered per connection; a
            // request can never name its own address.
            let service = router
                .clone()
                .layer(Extension(ConnectInfo(peer)))
                .map_request(|request: Request<Incoming>| request.map(axum::body::Body::new));
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    // Plaintext, a wrong protocol, or a client that gave up: there is no HTTP
                    // answer to give on a connection that never became TLS.
                    return;
                };
                let connection = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), TowerToHyperService::new(service))
                    .with_upgrades();
                if let Err(error) = connection.await {
                    eprintln!("summrise-device: entry connection error: {error}");
                }
            });
        }
    });
    Ok(EntryDoor { address, task })
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use axum::body::Body;
    use axum::http::{HeaderMap, StatusCode};
    use serde_json::Value;

    use super::*;
    use crate::entry::{
        headers as header_rules, identity, serve_entry, test_support, EntryConfig, EntryError,
    };

    /// A loopback port nothing is listening on right now.
    fn free_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        listener.local_addr().expect("an address").port()
    }

    /// **THE FLAG-OFF PROCESS IS UNCHANGED.** No certificate is read (the path does not exist), no
    /// listener is created: `serve_entry` answers `None`.
    #[tokio::test]
    async fn an_unconfigured_door_reads_nothing_and_binds_nothing() {
        let dir = test_support::temp_dir("off");
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            tls_cert_file: Some(dir.join("missing.pem")),
            ..EntryConfig::default()
        };
        let door = serve_entry(&config).await.expect("off is not an error");
        assert!(door.is_none(), "no public_bind, no door");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A HALF-CONFIGURED DOOR IS REFUSED BEFORE IT BINDS.** The operator asked for a public
    /// listener; silently serving only the loopback API would be the wrong half.
    #[tokio::test]
    async fn the_door_does_not_start_without_a_certificate_and_key() {
        let dir = test_support::temp_dir("half-door");
        let port = free_port();
        let mut config = test_support::config(&dir);
        config.entry.public_bind = Some(SocketAddr::from(([127, 0, 0, 1], port)));
        let error = serve_entry(&config)
            .await
            .expect_err("a half door is refused");
        assert!(matches!(error, EntryError::MissingCertificate), "{error:?}");
        // Nothing was bound: the port is still free for a real listener.
        let probe =
            std::net::TcpListener::bind(("127.0.0.1", port)).expect("nothing bound the port");
        drop(probe);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A door with a certificate and key but no Host allowlist is refused too: without it the
    /// DNS-rebinding guard would be absent.
    #[tokio::test]
    async fn the_door_does_not_start_without_allowed_hosts() {
        let dir = test_support::temp_dir("no-hosts");
        let (cert, key) = test_support::write_fixtures(&dir);
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            public_bind: Some("127.0.0.1:0".parse().expect("an address")),
            tls_cert_file: Some(cert),
            tls_key_file: Some(key),
            ..EntryConfig::default()
        };
        let error = serve_entry(&config)
            .await
            .expect_err("a door with no Host allowlist is refused");
        assert!(matches!(error, EntryError::MissingHosts), "{error:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The whole configuration path: a `Config` with entry facts starts the real door, and it
    /// answers over TLS.
    #[tokio::test]
    async fn a_configured_door_starts_and_serves() {
        let dir = test_support::temp_dir("served");
        let (cert, key) = test_support::write_fixtures(&dir);
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            public_bind: Some("127.0.0.1:0".parse().expect("an address")),
            tls_cert_file: Some(cert),
            tls_key_file: Some(key),
            allowed_hosts: vec!["localhost".to_owned()],
            ..EntryConfig::default()
        };
        let door = serve_entry(&config)
            .await
            .expect("the door starts")
            .expect("the door is configured");
        let answer = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **THE HOST ALLOWLIST IS THE DNS-REBINDING GUARD.** Only an allowed `Host` reaches a
    /// handler; the port is not part of the name and the case is folded, but a suffix is not a
    /// match.
    #[tokio::test]
    async fn a_host_outside_the_allowlist_is_refused_with_421() {
        let door = test_support::start().await;
        for host in ["localhost", "LOCALHOST:7738"] {
            let answer = test_support::https(door.address, &test_support::get(host, "/")).await;
            assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK", "{host}");
        }
        for host in ["evil.example", "localhost.evil"] {
            let answer = test_support::https(door.address, &test_support::get(host, "/")).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 421 Misdirected Request",
                "{host}"
            );
        }
    }

    /// **THE DOCUMENT IS THE DEVICE'S SIGNATURE OVER THE TLS SESSION'S KEY.** The signature
    /// verifies with the device identity and the pinned SPKI digest is the fixture certificate's.
    #[tokio::test]
    async fn the_identity_document_verifies_against_the_device_key() {
        let door = test_support::start().await;
        let nonce = "ab".repeat(16);
        let answer = test_support::https(
            door.address,
            &test_support::get("localhost", &format!("/entry/identity?nonce={nonce}")),
        )
        .await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
        let lower = answer.to_ascii_lowercase();
        assert!(!lower.contains("\r\nserver:"), "no Server header");
        assert!(lower.contains("cache-control: no-store"));
        let document: Value =
            serde_json::from_str(test_support::body(&answer)).expect("the document is JSON");
        assert_eq!(document["schema"], "entry.identity.v1");
        assert_eq!(document["device_id"], door.identity.public_hex());
        assert_eq!(document["tls"]["mode"], "direct");
        assert_eq!(
            document["tls"]["spki_sha256"],
            test_support::FIXTURE_SPKI_SHA256
        );
        assert_eq!(document["host"], "localhost");
        assert_eq!(document["nonce"], nonce);
        let canonical = identity::canonical_message(
            document["device_id"].as_str().expect("device id"),
            "direct",
            document["tls"]["spki_sha256"].as_str(),
            "localhost",
            &nonce,
            document["issued_at_ms"].as_u64().expect("a timestamp"),
        );
        let signature: [u8; 64] =
            summrise_mesh::keys::hex_decode(document["signature"].as_str().expect("a signature"))
                .expect("hex")
                .try_into()
                .expect("an Ed25519 signature is 64 bytes");
        door.identity
            .verify(canonical.as_bytes(), &signature)
            .expect("the device signed the document");
    }

    /// **THE NONCE IS THE CALLER'S AND IS BOUNDED.** Missing, non-hex, too short, too long, upper
    /// case and repeated are all refused with one closed code, never echoed.
    #[tokio::test]
    async fn the_identity_document_refuses_a_missing_or_unbounded_nonce() {
        let door = test_support::start().await;
        let valid = "ab".repeat(16);
        let cases = [
            ("/entry/identity".to_owned(), "nonce_required"),
            ("/entry/identity?nonce=".to_owned(), "nonce_invalid"),
            (
                format!("/entry/identity?nonce={}", "a".repeat(31)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={}", "a".repeat(129)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={}", "A".repeat(32)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={valid}&nonce={valid}"),
                "nonce_invalid",
            ),
        ];
        for (path, code) in cases {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", &path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 400 Bad Request",
                "{path}"
            );
            assert!(
                test_support::body(&answer).contains(code),
                "{path}: {}",
                test_support::body(&answer)
            );
        }
    }

    /// **THE PAGE DIRECTORY OVERRIDE KEEPS ITS CONTRACT.** A configured directory is served; an
    /// unreadable one is a 500, never a silent fallback to the embedded page.
    #[tokio::test]
    async fn a_page_dir_override_is_served_and_an_unreadable_dir_is_an_error() {
        let dir = test_support::temp_dir("page-dir");
        std::fs::write(dir.join("index.html"), "CUSTOM-PAGE").expect("the custom page");
        let page = Arc::new(StaticPage::new("", "").with_page_dir(Some(dir.clone())));
        let answer = static_router(page)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the static router answers");
        assert_eq!(answer.status(), StatusCode::OK);
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("a body");
        assert_eq!(&body[..], b"CUSTOM-PAGE");

        let missing =
            Arc::new(StaticPage::new("", "").with_page_dir(Some(dir.join("does-not-exist"))));
        let answer = static_router(missing)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the static router answers");
        assert_eq!(
            answer.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "an unreadable directory is an error, not a fallback"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **NO DEVICE API IS PUBLIC.** Every loopback path the brief names is a 404 on the public
    /// door, and the panel token's only carrier (its meta tag) is never rendered.
    #[tokio::test]
    async fn the_public_router_serves_no_device_api_route() {
        let door = test_support::start().await;
        for path in ["/api/state", "/api/health", "/panel", "/mcp", "/ops/frames"] {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 404 Not Found",
                "{path}"
            );
        }
        let page = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert!(
            !page.contains("summrise-panel"),
            "the panel token is served only by the loopback page"
        );
    }

    /// **THE PUBLIC ROUTES AND THE LOOPBACK ROUTES SHARE EXACTLY ONE NAME, AND IT IS THE PAGE.**
    /// `/` is the React page on the public door and the panel on the loopback one; the public
    /// handler is the page's, proven by its version stamp and by the panel token's absence.
    #[tokio::test]
    async fn the_public_door_never_reaches_a_loopback_handler() {
        let door = test_support::start().await;
        let page = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert_eq!(test_support::status(&page), "HTTP/1.1 200 OK");
        assert!(
            test_support::body(&page).contains("console-version"),
            "the public / is the built React page"
        );
        assert!(
            !test_support::body(&page).contains("summrise-panel"),
            "never the loopback panel"
        );
        for path in ["/panel", "/api/state", "/mcp"] {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 404 Not Found",
                "{path}"
            );
        }
        let public = [
            "/",
            "/app",
            "/favicon.ico",
            "/assets/icon.png",
            "/entry/identity",
        ];
        let shared: Vec<&str> = crate::http::LOOPBACK_ROUTES
            .iter()
            .copied()
            .filter(|route| public.contains(route))
            .collect();
        assert_eq!(
            shared,
            vec!["/"],
            "only / is named by both routers, and the public one serves the page there"
        );
    }

    /// The probe answers one line per header, so a test can see exactly what the inner service saw.
    async fn probe(headers: HeaderMap) -> String {
        [
            "x-forwarded-user",
            "x-forwarded-proto",
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ]
        .iter()
        .map(|name| {
            format!(
                "{name}={:?}",
                headers.get(*name).and_then(|value| value.to_str().ok())
            )
        })
        .collect::<Vec<_>>()
        .join(";")
    }

    /// One request through the hygiene layer with every identity header set.
    async fn hygiene_request(trusted: Option<IpAddr>, peer: IpAddr) -> String {
        let mut state = test_support::state();
        state.trusted_proxy = trusted;
        let app = Router::new()
            .route("/probe", get(probe))
            .layer(middleware::from_fn_with_state(state, header_rules::hygiene));
        let request = Request::builder()
            .uri("/probe")
            .header("x-forwarded-user", "alice")
            .header("x-forwarded-proto", "https")
            .header("cf-access-jwt-assertion", "jwt")
            .header("x-summrise-panel", "token")
            .header("x-summrise-console-grant", "grant")
            .header("forwarded", "for=1.2.3.4")
            .extension(ConnectInfo(SocketAddr::from((peer, 1234))))
            .body(Body::empty())
            .expect("a request");
        let answer = app.oneshot(request).await.expect("the probe answers");
        String::from_utf8(
            axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("a body")
                .to_vec(),
        )
        .expect("ASCII")
    }

    /// **A CLAIMED IDENTITY IS STRIPPED FROM THE PUBLIC DOOR.** An arbitrary peer gets none of
    /// the proxy headers, whatever it sends.
    #[tokio::test]
    async fn client_identity_headers_are_stripped_from_the_public_door() {
        let answer = hygiene_request(None, IpAddr::from([100, 64, 0, 9])).await;
        for name in [
            "x-forwarded-user",
            "x-forwarded-proto",
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ] {
            assert!(
                answer.contains(&format!("{name}=None")),
                "{name} reached the inner service: {answer}"
            );
        }
    }

    /// **ONLY THE CONFIGURED PROXY IS BELIEVED, AND ONLY FOR TWO HEADERS.** The same request from
    /// the trusted address keeps `x-forwarded-user`/`-proto` and still loses the rest.
    #[tokio::test]
    async fn forwarded_identity_is_believed_only_from_the_trusted_proxy() {
        let proxy = IpAddr::from([100, 85, 163, 159]);
        let answer = hygiene_request(Some(proxy), proxy).await;
        assert!(
            answer.contains("x-forwarded-user=Some(\"alice\")"),
            "{answer}"
        );
        assert!(
            answer.contains("x-forwarded-proto=Some(\"https\")"),
            "{answer}"
        );
        for name in [
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ] {
            assert!(answer.contains(&format!("{name}=None")), "{answer}");
        }

        // The same headers from a different peer are all dropped.
        let answer = hygiene_request(Some(proxy), IpAddr::from([100, 64, 0, 9])).await;
        assert!(answer.contains("x-forwarded-user=None"), "{answer}");
    }
}
