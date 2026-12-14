use std::net::IpAddr;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use serde_json::Value;

use super::*;
use crate::entry::stream::{RelayLimits, StreamEnd, ViewerCaps};
use crate::entry::{
    headers as header_rules, identity, serve_entry, test_support, tls, EntryConfig, EntryError,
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
    let probe = std::net::TcpListener::bind(("127.0.0.1", port)).expect("nothing bound the port");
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
/// The key file is a credential: a mode others can read is a startup refusal.
#[cfg(unix)]
#[tokio::test]
async fn an_insecure_key_file_is_refused_at_startup() {
    use std::os::unix::fs::PermissionsExt;
    let dir = test_support::temp_dir("key-mode");
    let (cert, key) = test_support::write_fixtures(&dir);
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644))
        .expect("the widened mode");
    assert!(matches!(
        tls::load(&cert, &key),
        Err(tls::TlsError::InsecureKey { .. })
    ));
}

/// Browser hardening rides every answer, refusals included.
#[tokio::test]
async fn every_entry_answer_carries_the_security_headers() {
    let door = test_support::start().await;
    for path in ["/", "/nope"] {
        let answer = test_support::https(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(
            test_support::header(&answer, "x-frame-options"),
            Some("DENY")
        );
        assert_eq!(
            test_support::header(&answer, "x-content-type-options"),
            Some("nosniff")
        );
        assert_eq!(
            test_support::header(&answer, "referrer-policy"),
            Some("no-referrer")
        );
        assert!(test_support::header(&answer, "content-security-policy")
            .expect("a CSP")
            .contains("frame-ancestors 'none'"));
    }
}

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

/// Sign the page directory at `dir` (which already holds `index.html`) with a throwaway
/// root → epoch-1 subkey chain, and return the trust a door pins for it.
fn signed_page_fixture(dir: &std::path::Path) -> summrise_console_page::manifest::PageTrust {
    use ed25519_dalek::SigningKey;
    use summrise_console_page::manifest::{
        sha256_hex, sign_manifest, sign_subkey, ManifestFile, PageTrust,
    };
    let root = SigningKey::from_bytes(&[7u8; 32]);
    let subkey = SigningKey::from_bytes(&[9u8; 32]);
    let cert = sign_subkey(&root, 1, &subkey.verifying_key());
    std::fs::write(
        dir.join(summrise_console_page::manifest::SUBKEY_FILE),
        serde_json::to_string(&cert).expect("cert json"),
    )
    .expect("write subkey cert");
    let index = std::fs::read(dir.join("index.html")).expect("fixture index");
    let manifest = sign_manifest(
        &subkey,
        "test",
        1_700_000_000_000,
        1,
        vec![ManifestFile {
            path: "index.html".to_owned(),
            sha256: sha256_hex(&index),
        }],
    );
    std::fs::write(
        dir.join(summrise_console_page::manifest::MANIFEST_FILE),
        serde_json::to_string(&manifest).expect("manifest json"),
    )
    .expect("write manifest");
    PageTrust {
        root_public_key: root.verifying_key().to_bytes(),
        min_epoch: 0,
    }
}

/// **THE PAGE DIRECTORY OVERRIDE KEEPS ITS CONTRACT — NOW SIGNED (C2/B5).** A configured
/// directory whose manifest chain verifies is served; an unreadable one is a 500, never a
/// silent fallback to the embedded page, and a tampered one is refused the same way.
#[tokio::test]
async fn a_page_dir_override_is_served_and_an_unreadable_dir_is_an_error() {
    let dir = test_support::temp_dir("page-dir");
    std::fs::write(dir.join("index.html"), "CUSTOM-PAGE").expect("the custom page");
    let trust = signed_page_fixture(&dir);
    let page = Arc::new(
        StaticPage::new("", "")
            .with_page_dir(Some(dir.clone()))
            .with_page_trust(Some(trust.clone())),
    );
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

    // Tampering after signing is refused at request time — 500, never the
    // embedded page and never the tampered bytes.
    std::fs::write(dir.join("index.html"), "TAMPERED").expect("tamper");
    let page = Arc::new(
        StaticPage::new("", "")
            .with_page_dir(Some(dir.clone()))
            .with_page_trust(Some(trust)),
    );
    let answer = static_router(page)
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
        "a tampered directory page is an error, not a fallback"
    );

    let missing = Arc::new(StaticPage::new("", "").with_page_dir(Some(dir.join("does-not-exist"))));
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

/// **NO DEVICE API IS PUBLIC.** The loopback API's names are not routes on the public door:
/// unknown ones are the closed 404, and the two that are matrix rows now (`/mcp`,
/// `/ops/frames`) answer their row's 501 - never a device API answer. The panel token's only
/// carrier (its meta tag) is never rendered.
#[tokio::test]
async fn the_public_router_serves_no_device_api_route() {
    let door = test_support::start().await;
    for path in ["/api/state", "/api/health", "/api/panel"] {
        let answer = test_support::https(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(
            test_support::status(&answer),
            "HTTP/1.1 404 Not Found",
            "{path}"
        );
    }
    // N7 mounted `GET /ops/frames`: its 501 with `auth=None` is still asserted by
    // `c36_placeholders_still_answer_501`, its gate faces by `entry::frames`.
    for (method, path, route) in [("POST", "/mcp", "mcp.proxy")] {
        let answer = ask(&door, method, path, "").await;
        assert_eq!(status_code(&answer), 501, "{path}");
        assert_eq!(json_body(&answer)["route"], route, "{path}");
    }
    let page = test_support::https(door.address, &test_support::get("localhost", "/")).await;
    assert!(
        !page.contains(r#"name="summrise-panel""#),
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
        !test_support::body(&page).contains(r#"name="summrise-panel""#),
        "never the loopback panel"
    );
    for path in ["/api/panel", "/api/state", "/mcp"] {
        let answer = test_support::https(door.address, &test_support::get("localhost", path)).await;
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

/// The status code of a raw HTTP answer.
fn status_code(answer: &str) -> u16 {
    test_support::status(answer)
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .expect("a status line")
}

/// The JSON body of a raw HTTP answer.
fn json_body(answer: &str) -> Value {
    serde_json::from_str(test_support::body(answer)).expect("a JSON body")
}

/// One concrete path for a matrix pattern: every `:name` segment becomes `x`.
fn concrete(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|segment| {
            if segment.starts_with(':') {
                "x"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// One request over TLS against the running door.
async fn ask(door: &test_support::StartedDoor, method: &str, path: &str, body: &str) -> String {
    test_support::https(
        door.address,
        &test_support::request("localhost", method, path, body),
    )
    .await
}

/// **AN UNKNOWN PATH IS A CLOSED 404.** Not a 501 (nothing is known), not a 403 (nothing is
/// refused), and never a device-local handler: `/api/panel` and `/api/state` are the loopback
/// surface's names and the public door does not have them.
#[tokio::test]
async fn unknown_paths_are_404_and_never_501_or_403() {
    let door = test_support::start().await;
    for path in [
        "/nope",
        "/fleet/x/y",
        "/tokens/x/rotate/again",
        "/api/panel",
        "/api/state",
    ] {
        let answer = ask(&door, "GET", path, "").await;
        assert_eq!(status_code(&answer), 404, "{path}");
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_route_unknown", "{path}");
        assert_eq!(body["status"], 404, "{path}");
        assert!(body.get("route").is_none(), "{path}: {body}");
    }
}

/// **EVERY KNOWN NON-LOCAL ROW ANSWERS ONE CLOSED CODE ON THIS DOOR.** This door is started
/// without an auth state (`test_support::start`), so the C3-4 relay never engages: Control
/// rows - the C3-4 ones included - and target rows answer 501 `entry_not_routed`, the refused
/// row 403, each carrying its matrix id. The C3-4 rows keep 501 here precisely because
/// `auth=None` must never relay unauthenticated; with auth present their relay is covered by
/// `entry::proxy`'s T1-T18 tests through this same router.
#[tokio::test]
async fn known_unrouted_routes_answer_one_closed_code() {
    use crate::entry::routes::{RouteClass, MATRIX};

    let door = test_support::start().await;
    for route in MATRIX.iter().filter(|route| {
        route.class != RouteClass::Local
                // N6 mounted `GET /events`: the row answers from its handler now, so it leaves
                // this placeholder sweep (its 501 with `auth=None` is still asserted by
                // `c36_placeholders_still_answer_501`, its non-501 faces by `entry::events`).
                && route.id.as_str() != "events.stream"
                // N8 mounted `GET /terminal/:device/:session/stream` for the same reason.
                && route.id.as_str() != "terminal.stream"
                // N7 mounted `GET /ops/frames` for the same reason.
                && route.id.as_str() != "ops.frames"
                // N9 mounted `GET /activity/shot/:device/:id` for the same reason.
                && route.id.as_str() != "activity.shot"
    }) {
        let path = concrete(route.path);
        let answer = ask(&door, route.method.as_str(), &path, "").await;
        let body = json_body(&answer);
        assert_eq!(body["route"], route.id.as_str(), "{path}");
        match route.class {
            RouteClass::Refused => {
                assert_eq!(status_code(&answer), 403, "{path}");
                assert_eq!(body["error"], "entry_route_refused", "{path}");
            }
            RouteClass::Control | RouteClass::Target => {
                assert_eq!(status_code(&answer), 501, "{path}");
                assert_eq!(body["error"], "entry_not_routed", "{path}");
            }
            RouteClass::Local => unreachable!("filtered"),
        }
    }
}

/// **NO ERROR ANSWER REFLECTS THE REQUEST PATH.** A script-shaped path or suffix is never
/// echoed (the encoded forms are refused by the strict path rule before any handler), and a
/// known route's answer names only its matrix id.
#[tokio::test]
async fn no_error_answer_reflects_the_request_path() {
    let door = test_support::start().await;
    for path in [
        "/x%3Csvg%2Fonload%3D1%3Ey",
        "/tokens/%3Cscript%3Ealert(1)%3C%2Fscript%3E",
    ] {
        let answer = ask(&door, "GET", path, "").await;
        assert_eq!(status_code(&answer), 400, "{path}");
        let body = test_support::body(&answer);
        assert!(!body.contains('<') && !body.contains('>'), "{path}: {body}");
        assert!(
            !body.contains("svg") && !body.contains("script") && !body.contains(path),
            "{path}: {body}"
        );
        assert_eq!(json_body(&answer)["error"], "entry_path_invalid", "{path}");
    }
    let answer = ask(&door, "POST", "/mcp", "{}").await;
    assert_eq!(json_body(&answer)["route"], "mcp.proxy");
    assert!(
        !test_support::body(&answer).contains("/mcp"),
        "{}",
        test_support::body(&answer)
    );
}

/// **THE DEVICE CHANNEL IS REFUSED WHATEVER THE CREDENTIAL.** A bearer token changes nothing:
/// the class belongs to the route, and the refusal never starts an upgrade or echoes the token.
#[tokio::test]
async fn the_device_channel_is_refused_at_entry_even_with_a_bearer() {
    let door = test_support::start().await;
    let request = "GET /devices/abc/channel HTTP/1.1\r\nHost: localhost\r\n\
                       Authorization: Bearer summrise-secret\r\nConnection: close\r\n\r\n";
    let answer = test_support::https(door.address, request).await;
    assert_eq!(status_code(&answer), 403);
    let body = json_body(&answer);
    assert_eq!(body["error"], "entry_route_refused");
    assert_eq!(body["route"], "devices.channel");
    assert!(
        !answer.contains("summrise-secret"),
        "the credential is not echoed"
    );
    assert!(
        !answer.to_ascii_lowercase().contains("upgrade"),
        "no channel is opened"
    );
}

/// **THE LOCAL SET IS EXACTLY THE MATRIX'S LOCAL ROWS.** Every local row is served, no
/// non-local row is (whatever its class), and the two entry-local probes answer their
/// documented shapes.
#[tokio::test]
async fn the_local_route_set_is_exactly_the_matrix_local_rows() {
    use crate::entry::routes::{RouteClass, MATRIX};

    let door = test_support::start().await;
    let nonce = "ab".repeat(16);
    let mut served = std::collections::BTreeSet::new();
    for route in MATRIX {
        let mut path = concrete(route.path);
        if route.id.as_str() == "entry.identity" {
            path = format!("{path}?nonce={nonce}");
        }
        if route.class == RouteClass::Local {
            if matches!(route.path, "/favicon.ico" | "/assets/icon.png") {
                // Binary assets: the status line is text, the body is not.
                let answer = test_support::https_raw(
                    door.address,
                    &test_support::request("localhost", route.method.as_str(), &path, ""),
                )
                .await;
                assert!(
                    answer.starts_with(b"HTTP/1.1 200 OK"),
                    "{path}: {}",
                    String::from_utf8_lossy(&answer[..answer.len().min(64)])
                );
            } else {
                let answer = ask(&door, route.method.as_str(), &path, "").await;
                assert_eq!(status_code(&answer), 200, "{path}");
            }
            served.insert(route.path);
        } else {
            let answer = ask(&door, route.method.as_str(), &path, "").await;
            assert_ne!(status_code(&answer), 200, "{path} is not local");
        }
    }
    let expected: std::collections::BTreeSet<&str> = [
        "/",
        "/app",
        "/favicon.ico",
        "/assets/icon.png",
        "/health",
        "/session",
        "/entry/identity",
    ]
    .into_iter()
    .collect();
    assert_eq!(served, expected, "no extra local route");

    let health = json_body(&ask(&door, "GET", "/health", "").await);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["entry"], true);
    assert!(health["version"].is_string(), "{health}");
    assert!(health["uptime_s"].is_u64(), "{health}");
    assert_eq!(health["control_plane"]["configured"], false);

    let session = json_body(&ask(&door, "GET", "/session", "").await);
    assert_eq!(session["authenticated"], false);
    assert_eq!(session["via"], "entry");
    assert_eq!(session["access"]["configured"], false);
    assert_eq!(session["access"]["header"], false);
}

/// **THE MCP PATH AT THE ENTRY IS THE TARGET ROUTE, NOT THE LOOPBACK MCP SERVICE.** It answers
/// the closed 501 with its matrix id, no MCP session header and no JSON-RPC result. (Target
/// rows are C3-5's and stay unrelayed by S3 on every door, auth or not; the auth-present
/// relay of the C3-4 control rows is `entry::proxy`'s T1-T18.)
#[tokio::test]
async fn the_mcp_path_is_the_entry_target_route_not_the_loopback_mcp_service() {
    let door = test_support::start().await;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let answer = ask(&door, "POST", "/mcp", body).await;
    assert_eq!(status_code(&answer), 501);
    let parsed = json_body(&answer);
    assert_eq!(parsed["error"], "entry_not_routed");
    assert_eq!(parsed["route"], "mcp.proxy");
    assert!(test_support::header(&answer, "mcp-session-id").is_none());
    assert!(parsed.get("result").is_none());
    assert!(parsed.get("jsonrpc").is_none());
}

/// **A PREFLIGHT IS NEVER A CORS GRANT.** No answer carries `access-control-allow-*`, and an
/// OPTIONS that reaches no row is the ordinary closed 404.
#[tokio::test]
async fn an_options_preflight_gets_no_cors_grant() {
    let door = test_support::start().await;
    for path in ["/", "/health", "/fleet", "/mcp"] {
        let request = format!(
            "OPTIONS {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\n\
                 Access-Control-Request-Method: POST\r\n\
                 Access-Control-Request-Headers: authorization\r\nConnection: close\r\n\r\n"
        );
        let answer = test_support::https(door.address, &request).await;
        for header in [
            "access-control-allow-origin",
            "access-control-allow-methods",
            "access-control-allow-headers",
            "access-control-allow-credentials",
        ] {
            assert!(
                test_support::header(&answer, header).is_none(),
                "{path}: {header}: {answer}"
            );
        }
        assert_eq!(status_code(&answer), 404, "{path}");
        assert_eq!(json_body(&answer)["error"], "entry_route_unknown", "{path}");
    }
}

/// **THE UNMOUNTED C3_6 ROWS STILL ANSWER THE CLOSED 501.** Mounted by the N5 framework, each
/// row answers exactly what the fallback answered before - the same status, code, matrix id
/// and no-store policy - so the two pre-existing 501 sweeps stay green beside this one. The
/// shot row left this sweep with N9; its `auth=None` 501 is pinned by the N9 test.
#[tokio::test]
async fn c36_placeholders_still_answer_501() {
    let door = test_support::start().await;
    for (path, route) in [
        ("/events", "events.stream"),
        ("/ops/frames", "ops.frames"),
        ("/terminal/dev1/sess1/stream", "terminal.stream"),
    ] {
        let answer = ask(&door, "GET", path, "").await;
        assert_eq!(status_code(&answer), 501, "{path}");
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_not_routed", "{path}");
        assert_eq!(body["route"], route, "{path}");
        assert_eq!(body["status"], 501, "{path}");
        assert_eq!(
            test_support::header(&answer, "cache-control"),
            Some("no-store"),
            "{path}"
        );
    }
}

/// **A WRONG METHOD ON A MOUNTED ROW STAYS THE CLOSED 404.** Mounting `GET /events` must not
/// turn `POST /events` into axum's own 405: the door's method-not-allowed fallback runs the
/// matrix demultiplexer, which knows no row for that method and answers `entry_route_unknown`.
#[tokio::test]
async fn c36_wrong_method_stays_closed_404() {
    let door = test_support::start().await;
    for path in [
        "/events",
        "/ops/frames",
        "/terminal/dev1/sess1/stream",
        "/activity/shot/dev1/id1",
    ] {
        let answer = ask(&door, "POST", path, "").await;
        assert_eq!(status_code(&answer), 404, "{path}");
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_route_unknown", "{path}");
        assert!(body.get("route").is_none(), "{path}: {body}");
    }
}

/// **ONE KEY, ONE FEED.** The registry hands the same `Arc` to every caller of a key, and an
/// evicted key is rebuilt as a different feed.
#[test]
fn registry_same_key_shares_one_feed() {
    let registry = StreamRegistry::default();
    let limits = RelayLimits::default();
    let first = registry.get_or_create(FeedKey::Events, limits);
    let second = registry.get_or_create(FeedKey::Events, limits);
    assert!(Arc::ptr_eq(&first, &second));
    assert!(registry.evict(&FeedKey::Events));
    let third = registry.get_or_create(FeedKey::Events, limits);
    assert!(!Arc::ptr_eq(&first, &third));
}

/// **KEYS DO NOT CROSS INSTANCES.** A terminal key is per (device, session), and the two
/// singleton routes are keys of their own: no two distinct keys share a feed.
#[test]
fn registry_keys_do_not_cross_sessions() {
    use std::collections::HashSet;

    let keys = [
        FeedKey::Terminal {
            device: "dev1".to_owned(),
            session: "sess1".to_owned(),
        },
        FeedKey::Terminal {
            device: "dev1".to_owned(),
            session: "sess2".to_owned(),
        },
        FeedKey::Terminal {
            device: "dev2".to_owned(),
            session: "sess1".to_owned(),
        },
        FeedKey::Events,
        FeedKey::OpsFrames,
    ];
    let unique: HashSet<&FeedKey> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len(), "the five keys are distinct");

    let registry = StreamRegistry::default();
    let limits = RelayLimits::default();
    let feeds: Vec<_> = keys
        .iter()
        .cloned()
        .map(|key| registry.get_or_create(key, limits))
        .collect();
    for (index, feed) in feeds.iter().enumerate() {
        for (other, other_feed) in feeds.iter().enumerate().skip(index + 1) {
            assert!(
                !Arc::ptr_eq(feed, other_feed),
                "keys {index} and {other} must not alias"
            );
        }
    }
}

/// **A REFUSED SUBSCRIBE HAS TWO CAUSES, AND ONLY ONE IS TERMINAL.** An ended feed is replaced
/// through the registry's open path; a full feed is not evicted - its live viewers stay - and
/// the registry keeps handing out the same feed.
#[test]
fn registry_resubscribe_distinguishes_ended_vs_full() {
    let registry = StreamRegistry::default();
    let caps = Arc::new(ViewerCaps::new(16));
    let limits = RelayLimits::default();

    // (a) terminal: replaced exactly once by the open path.
    let (ended, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(opener);
    registry.finish_open(&FeedKey::Events);
    assert!(ended.subscribe(&caps).is_some());
    ended.end(StreamEnd::UpstreamEnd);
    assert!(ended.is_ended());
    assert!(ended.subscribe(&caps).is_none());
    let (replacement, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(opener);
    assert!(!Arc::ptr_eq(&ended, &replacement));
    assert!(replacement.subscribe(&caps).is_some());

    // (b) full is not ended and is not evicted: the held viewer keeps its slot.
    let small = RelayLimits {
        viewers_per_feed: 1,
        ..RelayLimits::default()
    };
    let (full, opener) = registry.get_or_create_or_open(FeedKey::OpsFrames, small);
    assert!(opener);
    registry.finish_open(&FeedKey::OpsFrames);
    let held = full.subscribe(&caps).expect("the first viewer");
    assert!(full.subscribe(&caps).is_none());
    assert!(!full.is_ended(), "a full feed is not a terminal one");
    let used = caps.used();
    let (same, opener) = registry.get_or_create_or_open(FeedKey::OpsFrames, small);
    assert!(!opener);
    assert!(Arc::ptr_eq(&full, &same));
    assert_eq!(caps.used(), used, "the held viewer was not evicted");
    assert_eq!(full.viewers(), 1);
    drop(held);
    assert_eq!(caps.used(), used - 1);
}

/// **THE VIEWER CAP IS PROCESS-WIDE, NOT PER FEED.** Sixteen viewers spread over two feeds use
/// the one `ViewerCaps`; the seventeenth is refused wherever it asks, and a released slot is
/// acquirable again.
#[test]
fn viewer_caps_bound_across_feeds() {
    let registry = StreamRegistry::default();
    let limits = RelayLimits {
        viewers_per_feed: 64,
        ..RelayLimits::default()
    };
    let first = registry.get_or_create(FeedKey::Events, limits);
    let second = registry.get_or_create(FeedKey::OpsFrames, limits);
    let caps = Arc::new(ViewerCaps::new(16));
    let mut viewers = Vec::new();
    for index in 0..16 {
        let feed = if index % 2 == 0 { &first } else { &second };
        viewers.push(feed.subscribe(&caps).expect("a viewer under the cap"));
    }
    assert!(first.subscribe(&caps).is_none(), "the process cap is full");
    assert!(second.subscribe(&caps).is_none(), "the cap is shared");
    drop(viewers.pop().expect("one viewer"));
    assert!(
        first.subscribe(&caps).is_some(),
        "a released slot is reusable"
    );
}

/// **A CLONE SHARES THE STREAM STATE.** `DoorState` is cloned per request; the registry and
/// the caps must be the same process-wide values behind the clone.
#[test]
fn door_state_clone_shares_registry() {
    let state = test_support::state();
    let clone = state.clone();
    assert!(Arc::ptr_eq(&state.feeds, &clone.feeds));
    assert!(Arc::ptr_eq(&state.viewer_caps, &clone.viewer_caps));
}

/// **ONE OPENER PER KEY, AND CLEANUP OBEYS POINTER EQUALITY.** While a key is opening only its
/// first caller is the opener; a finished feed stays shared; a cleanup for a foreign feed
/// removes nothing, and the same feed's cleanup removes exactly its own registration.
#[test]
fn registry_open_once_is_atomic() {
    let registry = StreamRegistry::default();
    let limits = RelayLimits::default();
    let (feed, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(opener);
    let (again, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(!opener, "the key is already opening");
    assert!(Arc::ptr_eq(&feed, &again));
    registry.finish_open(&FeedKey::Events);
    let (after, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(!opener, "a live feed is not reopened");
    assert!(Arc::ptr_eq(&feed, &after));

    let foreign = StreamRegistry::default().get_or_create(FeedKey::Events, limits);
    assert!(!registry.evict_if_same(&FeedKey::Events, &foreign));
    let still = registry.get_or_create(FeedKey::Events, limits);
    assert!(
        Arc::ptr_eq(&feed, &still),
        "a foreign cleanup deleted nothing"
    );

    assert!(registry.evict_if_same(&FeedKey::Events, &feed));
    let (fresh, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
    assert!(opener, "an evicted key opens again");
    assert!(!Arc::ptr_eq(&feed, &fresh));
}

// ---- N9: the /activity/shot unary relay ---------------------------------

use summrise_protocol::EntryReply;

/// A small PNG-shaped payload: the signature plus arbitrary bytes the relay must not touch.
const SHOT_PNG: &[u8] = b"\x89PNG\r\n\x1a\nN9-shot-fixture";

fn shot_b64(bytes: &[u8]) -> String {
    crate::mcp::BASE64.encode(bytes)
}

/// One `entry.reply.v1` as the console would assemble it.
fn shot_reply_ok(
    status: u16,
    headers: &[(&str, Value)],
    body: &[u8],
    truncated: bool,
) -> EntryReply {
    let headers: serde_json::Map<String, Value> = headers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    EntryReply::ok(json!({
        "schema": "entry.reply.v1",
        "status": status,
        "headers": Value::Object(headers),
        "body_b64": shot_b64(body),
        "truncated": truncated,
    }))
}

/// One GET through the public router, with a cookie when given.
fn shot_request(path: &str, cookie: Option<String>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("GET")
        .uri(path)
        .header("host", "localhost");
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    builder.body(Body::empty()).expect("a request")
}

/// One request through an auth door's real router: (status, headers, body).
async fn ask_auth(
    door: &test_support::AuthDoor,
    request: Request<Body>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = request;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
    let response = door
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body")
        .to_vec();
    (status, headers, body)
}

fn answer_header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn answer_text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

/// R1: a PNG answer is relayed whole - status, type, the console's cache policy and bytes -
/// and it is the one upstream call.
#[tokio::test]
async fn r1_a_png_shot_is_relayed_with_its_headers_and_bytes() {
    let door = test_support::auth_door();
    door.control.answer(vec![Ok(shot_reply_ok(
        200,
        &[
            ("content-type", json!("image/png")),
            ("cache-control", json!("private, max-age=60")),
            ("content-length", json!(SHOT_PNG.len())),
        ],
        SHOT_PNG,
        false,
    ))]);
    let (status, headers, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, SHOT_PNG);
    assert_eq!(
        answer_header(&headers, "content-type").as_deref(),
        Some("image/png")
    );
    assert_eq!(
        answer_header(&headers, "cache-control").as_deref(),
        Some("private, max-age=60")
    );
    assert_eq!(door.control.calls(), 1);
}

/// R2: a truncated answer is refused whole and never delivers half a PNG.
#[tokio::test]
async fn r2_a_truncated_shot_is_refused_without_delivering_half_a_png() {
    let door = test_support::auth_door();
    door.control.answer(vec![Ok(shot_reply_ok(
        200,
        &[("content-type", json!("image/png"))],
        SHOT_PNG,
        true,
    ))]);
    let (status, _, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(!body.starts_with(b"\x89PNG"), "no PNG prefix is delivered");
    assert!(answer_text(&body).contains("entry_upstream_truncated"));
}

/// R3: the reply shape is closed - each broken field is one 502 malformed.
#[tokio::test]
async fn r3_a_malformed_reply_is_refused_whole() {
    let door = test_support::auth_door();
    let good = json!({
        "schema": "entry.reply.v1",
        "status": 200,
        "headers": {},
        "body_b64": shot_b64(SHOT_PNG),
        "truncated": false,
    });
    let mut bad_schema = good.clone();
    bad_schema["schema"] = json!("entry.reply.v2");
    let mut bad_status = good.clone();
    bad_status["status"] = json!("200");
    let mut bad_b64 = good.clone();
    bad_b64["body_b64"] = json!("!!not-base64!!");
    let mut bad_length = good.clone();
    bad_length["headers"] = json!({ "content-length": SHOT_PNG.len() + 1 });
    for body in [bad_schema, bad_status, bad_b64, bad_length] {
        door.control.answer(vec![Ok(EntryReply::ok(body))]);
        let (status, _, answer) = ask_auth(
            &door,
            shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(
            answer_text(&answer).contains("entry_upstream_malformed"),
            "{}",
            answer_text(&answer)
        );
    }
}

/// R3: an upstream that cannot answer keeps its distinct statuses, and a refusal (a closed
/// upstream code or `ok=false`) is one 502 that never echoes the console's code.
#[tokio::test]
async fn r3_upstream_failures_keep_their_closed_codes() {
    let door = test_support::auth_door();
    door.control.answer(vec![
        Err(UpstreamError::Unavailable),
        Err(UpstreamError::Timeout),
        Err(UpstreamError::Refused("bad_assertion".to_owned())),
        Ok(EntryReply::refused("route_mismatch")),
    ]);
    let (status, _, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(answer_text(&body).contains("entry_upstream_unavailable"));
    let (status, _, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert!(answer_text(&body).contains("entry_upstream_timeout"));
    for _ in 0..2 {
        let (status, _, body) = ask_auth(
            &door,
            shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let text = answer_text(&body);
        assert!(text.contains("entry_upstream_refused"), "{text}");
        assert!(!text.contains("bad_assertion"), "{text}");
        assert!(!text.contains("route_mismatch"), "{text}");
    }
}

/// R4: the gates refuse before any call - an unconfigured door keeps the closed 501
/// (GU-N9-3 A, the N6/N7/N8 precedent), and no, expired, tampered or other-workspace
/// cookies are the closed 401.
#[tokio::test]
async fn r4_the_auth_gates_refuse_before_any_call() {
    let unconfigured = test_support::start().await;
    let answer = ask(&unconfigured, "GET", "/activity/shot/dev1/id1", "").await;
    assert_eq!(status_code(&answer), 501);
    let body = json_body(&answer);
    assert_eq!(body["error"], "entry_not_routed");
    assert_eq!(body["route"], "activity.shot");

    let door = test_support::auth_door();
    for cookie in [
        None,
        Some(door.expired_cookie()),
        Some(door.tampered_cookie()),
        Some(door.foreign_cookie()),
    ] {
        let (status, _, body) =
            ask_auth(&door, shot_request("/activity/shot/dev1/id1", cookie)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(answer_text(&body).contains("entry_auth_required"));
    }
    assert_eq!(door.control.calls(), 0);
}

/// R4: a good cookie relays exactly once with the ten-field inner body, and no browser
/// header is forwarded.
#[tokio::test]
async fn r4_the_inner_body_is_the_ten_field_request_with_no_forwarded_header() {
    let door = test_support::auth_door();
    door.control.answer(vec![Ok(shot_reply_ok(
        200,
        &[("content-type", json!("image/png"))],
        SHOT_PNG,
        false,
    ))]);
    let cookie = door.live_cookie();
    let (status, _, _) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(cookie.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(door.control.calls(), 1);
    let seen = door.control.seen();
    assert_eq!(seen[0].op, ENTRY_OP_HTTP_REQUEST);
    let inner = &seen[0].body;
    assert_eq!(inner["schema"], "entry.request.v1");
    assert_eq!(inner["method"], "GET");
    assert_eq!(inner["route"], "activity.shot");
    assert_eq!(inner["path"], "/activity/shot/dev1/id1");
    assert_eq!(inner["query"], Value::Null);
    assert_eq!(inner["headers"], json!({}));
    assert_eq!(inner["body_b64"], Value::Null);
    let cookie_value = cookie.split_once('=').expect("name=value").1;
    assert_eq!(
        inner["assertion"],
        assertion_text(cookie_value).expect("the envelope text")
    );
    let device = inner["entry_device"].as_str().expect("entry_device");
    assert_eq!(device.len(), 64);
    assert!(device
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
    let request_id = inner["request_id"].as_str().expect("request_id");
    assert_eq!(request_id.len(), 32);
    assert!(request_id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
}

/// R5: an upstream 404 is passed through verbatim - status, body and type.
#[tokio::test]
async fn r5_an_upstream_404_passes_through_verbatim() {
    let door = test_support::auth_door();
    let payload = br#"{"error":"shot_not_found"}"#;
    door.control.answer(vec![Ok(shot_reply_ok(
        404,
        &[("content-type", json!("application/json"))],
        payload,
        false,
    ))]);
    let (status, headers, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, payload);
    assert_eq!(
        answer_header(&headers, "content-type").as_deref(),
        Some("application/json")
    );
}

/// R6: a segment that could smuggle a separator is refused with zero calls; a doubled
/// slash never reaches the mounted route and keeps the matrix's strict-path answer.
#[tokio::test]
async fn r6_a_smuggled_separator_is_refused_before_any_call() {
    let door = test_support::auth_door();
    let cookie = door.live_cookie();
    let (status, _, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id%2F1", Some(cookie.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let answer = answer_text(&body);
    assert!(answer.contains("entry_path_invalid"), "{answer}");
    let parsed: Value = serde_json::from_str(&answer).expect("a JSON body");
    assert_eq!(parsed["route"], "activity.shot", "{answer}");
    let (status, _, body) =
        ask_auth(&door, shot_request("/activity/shot//id1", Some(cookie))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer_text(&body).contains("entry_path_invalid"));
    assert_eq!(door.control.calls(), 0);
}

/// R9: every non-shot answer keeps the door's no-store, the shot answer keeps its own.
#[tokio::test]
async fn r9_no_store_stays_on_every_other_answer() {
    let door = test_support::auth_door();
    let (status, headers, _) = ask_auth(
        &door,
        Request::builder()
            .uri("/health")
            .header("host", "localhost")
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer_header(&headers, "cache-control").as_deref(),
        Some("no-store")
    );
    // The page icon asks for a public max-age of its own; the entry's no-store still wins.
    let (status, headers, _) = ask_auth(
        &door,
        Request::builder()
            .uri("/assets/icon.png")
            .header("host", "localhost")
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer_header(&headers, "cache-control").as_deref(),
        Some("no-store")
    );
}

/// R10: a 100KiB PNG (a serialized reply over 64KiB) is relayed whole.
#[tokio::test]
async fn r10_a_large_png_passes_the_reply_cap() {
    let door = test_support::auth_door();
    let mut big = SHOT_PNG.to_vec();
    big.resize(100 * 1024, 0x5a);
    door.control.answer(vec![Ok(shot_reply_ok(
        200,
        &[("content-type", json!("image/png"))],
        &big,
        false,
    ))]);
    let (status, _, body) = ask_auth(
        &door,
        shot_request("/activity/shot/dev1/id1", Some(door.live_cookie())),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), big.len());
    assert_eq!(body, big);
}
