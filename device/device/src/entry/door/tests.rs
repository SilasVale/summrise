use std::net::IpAddr;

use axum::body::Body;
use axum::http::HeaderMap;
use serde_json::{json, Value};

use super::*;
use crate::config::role_file::HubEntryConfig;
use crate::config::RoleConfig;
use crate::entry::stream::{RelayLimits, StreamEnd, ViewerCaps};
use crate::entry::upstream::fake::FakeControlPlane;
use crate::entry::{headers as header_rules, identity, serve_entry, test_support, EntryError};
use tower::ServiceExt as _;

/// **A NODE HAS NO HUB ENTRY.** The role decides: a node reads no entry facts and binds no
/// listener; `serve_entry` answers `None` without touching the loopback port.
#[tokio::test]
async fn a_node_never_binds_the_hub_entry() {
    let dir = test_support::temp_dir("off");
    let mut config = test_support::config(&dir);
    config.role = RoleConfig::default();
    let door = serve_entry(
        &config,
        test_support::test_facts(Arc::new(FakeControlPlane::new())),
        None,
        None,
        None,
    )
    .await
    .expect("a node is not an error");
    assert!(door.is_none(), "a node starts no hub entry");
    std::fs::remove_dir_all(&dir).ok();
}

/// **A HALF HUB ENTRY IS REFUSED BEFORE IT BINDS.** A hub names at least one allowed Host; without
/// it the DNS-rebinding guard would be absent.
#[tokio::test]
async fn the_entry_does_not_start_without_allowed_hosts() {
    let dir = test_support::temp_dir("no-hosts");
    let mut config = test_support::config(&dir);
    config.role.hub_entry = HubEntryConfig {
        bind: "127.0.0.1:0".parse().expect("an address"),
        ..HubEntryConfig::default()
    };
    let error = serve_entry(
        &config,
        test_support::test_facts(Arc::new(FakeControlPlane::new())),
        None,
        None,
        None,
    )
    .await
    .expect_err("a hub entry with no Host allowlist is refused");
    assert!(matches!(error, EntryError::MissingHosts), "{error:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// **A NON-LOOPBACK ENTRY BIND IS REFUSED.** TLS is the reverse proxy's; the entry binds loopback
/// only, and the defense-in-depth check refuses a non-loopback value before anything binds.
#[tokio::test]
async fn the_entry_does_not_start_on_a_non_loopback_bind() {
    let dir = test_support::temp_dir("non-loopback");
    let mut config = test_support::config(&dir);
    config.role.hub_entry.bind = "0.0.0.0:0".parse().expect("an address");
    let error = serve_entry(
        &config,
        test_support::test_facts(Arc::new(FakeControlPlane::new())),
        None,
        None,
        None,
    )
    .await
    .expect_err("a non-loopback entry is refused");
    assert!(matches!(error, EntryError::NonLoopback(_)), "{error:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Browser hardening rides every answer, refusals included.
#[tokio::test]
async fn every_entry_answer_carries_the_security_headers() {
    let door = test_support::start().await;
    for path in ["/", "/nope"] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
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

/// The embedded page is served at `/` over the loopback HTTP listener (no TLS, no page dir).
#[tokio::test]
async fn a_configured_door_starts_and_serves() {
    let door = test_support::start().await;
    let answer = test_support::http(door.address, &test_support::get("localhost", "/")).await;
    assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
    assert!(
        test_support::body(&answer).contains("console-version"),
        "the embedded page is served"
    );
}

/// **THE ENTRY IS THE PAGE ORIGIN (C5c-3).** The embedded React page is served at `/` and `/app`
/// with its version stamp (never the build placeholder), and the brand mark at the four paths a
/// browser asks for; the console serves none of these.
#[tokio::test]
async fn the_page_and_its_assets_are_served_at_the_entry_origin() {
    let door = test_support::start().await;
    let marker = r#"<meta name="console-version" content=""#;
    for path in ["/", "/app"] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK", "{path}");
        let content_type = test_support::header(&answer, "content-type").unwrap_or("");
        assert!(
            content_type.starts_with("text/html"),
            "{path}: content-type {content_type}"
        );
        let body = test_support::body(&answer);
        assert!(body.contains(r#"id="root""#), "{path}: the React root");
        let at = body.find(marker).expect("the version meta");
        let claim = &body[at + marker.len()..];
        let claim = &claim[..claim.find('"').expect("a closed content attribute")];
        assert_ne!(
            claim, "__CONSOLE_VERSION__",
            "{path}: the entry stamps the build version into the meta"
        );
        assert!(
            !body.contains(r#"name="summrise-panel""#),
            "{path}: the page, not the loopback panel"
        );
    }
    for path in [
        "/favicon.ico",
        "/assets/icon.png",
        "/assets/icon-16.png",
        "/assets/icon-32.png",
    ] {
        let raw = test_support::http_raw(
            door.address,
            &test_support::request("localhost", "GET", path, ""),
        )
        .await;
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("an HTTP head and body");
        let head = String::from_utf8_lossy(&raw[..split]);
        let body = &raw[split + 4..];
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{path}: {head}");
        assert!(
            head.lines().any(|line| {
                line.split_once(':').is_some_and(|(key, value)| {
                    key.eq_ignore_ascii_case("content-type")
                        && value.trim().starts_with("image/png")
                })
            }),
            "{path}: image/png in {head}"
        );
        assert!(body.starts_with(b"\x89PNG\r\n\x1a\n"), "{path}: a PNG body");
    }
}

/// **THE HOST ALLOWLIST IS THE DNS-REBINDING GUARD.** Only an allowed `Host` reaches a
/// handler; the port is not part of the name and the case is folded, but a suffix is not a
/// match.
#[tokio::test]
async fn a_host_outside_the_allowlist_is_refused_with_421() {
    let door = test_support::start().await;
    for host in ["localhost", "LOCALHOST:7738"] {
        let answer = test_support::http(door.address, &test_support::get(host, "/")).await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK", "{host}");
    }
    for host in ["evil.example", "localhost.evil", "console.saisi.online"] {
        let answer = test_support::http(door.address, &test_support::get(host, "/")).await;
        assert_eq!(
            test_support::status(&answer),
            "HTTP/1.1 421 Misdirected Request",
            "{host}"
        );
    }
}

/// **THE DOCUMENT IS THE DEVICE'S SIGNATURE IN PROXY MODE.** The hub entry speaks loopback HTTP
/// behind the reverse proxy, so the document reports `mode: "proxy"` and a null key pin; the
/// signature verifies with the device identity over the proxy-mode canonical message.
#[tokio::test]
async fn the_identity_document_verifies_against_the_device_key() {
    let door = test_support::start().await;
    let nonce = "ab".repeat(16);
    let answer = test_support::http(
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
    assert_eq!(document["tls"]["mode"], "proxy");
    assert!(document["tls"]["spki_sha256"].is_null(), "{document}");
    assert_eq!(document["host"], "localhost");
    assert_eq!(document["nonce"], nonce);
    let canonical = identity::canonical_message(
        document["device_id"].as_str().expect("device id"),
        "proxy",
        None,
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
        let answer = test_support::http(door.address, &test_support::get("localhost", &path)).await;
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

/// **NO DEVICE API IS PUBLIC.** The loopback API's names are not routes on the public door:
/// unknown ones are the closed 404, and the two that are matrix rows now (`/mcp`,
/// `/mcp`) answer their row's 501 - never a device API answer. The panel token's only
/// carrier (its meta tag) is never rendered.
#[tokio::test]
async fn the_public_router_serves_no_device_api_route() {
    let door = test_support::start().await;
    for path in ["/api/state", "/api/health", "/api/panel"] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(
            test_support::status(&answer),
            "HTTP/1.1 404 Not Found",
            "{path}"
        );
    }
    // S4 mounts the three MCP rows as the hub's own doors: this fixture carries no MCP state,
    // so POST `/mcp` answers the closed hub-without-control gate, never the loopback MCP service
    // and never the old 501 placeholder. The rows' auth shapes are `entry::mcp`'s.
    let answer = ask(&door, "POST", "/mcp", "").await;
    assert_eq!(status_code(&answer), 503, "/mcp");
    let body = json_body(&answer);
    assert_eq!(body["error"], "unavailable", "/mcp");
    assert!(body.get("route").is_none(), "/mcp");
    let page = test_support::http(door.address, &test_support::get("localhost", "/")).await;
    assert!(
        !page.contains(r#"name="summrise-panel""#),
        "the panel token is served only by the loopback page"
    );
}

/// **THE PUBLIC ROUTES AND THE LOOPBACK ROUTES SHARE ONLY THE PAGE AND THE TWO SCOPE PROBES**
/// (plus `/events`, mounted on both listeners with different gates and scope, pinned by the
/// S3b entry tests). `/` is the React page on the public door and the panel on the loopback one;
/// the public handler is the page's, proven by its version stamp and by the panel token's
/// absence.
#[tokio::test]
async fn the_public_door_never_reaches_a_loopback_handler() {
    let door = test_support::start().await;
    let page = test_support::http(door.address, &test_support::get("localhost", "/")).await;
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
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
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
        "/health",
        "/session",
        "/entry/identity",
    ];
    let shared: Vec<&str> = crate::http::LOOPBACK_ROUTES
        .iter()
        .copied()
        .filter(|route| public.contains(route))
        .collect();
    assert_eq!(
        shared,
        vec!["/", "/session", "/health"],
        "only the page and the two scope probes share a name; each listener answers its own scope"
    );
    // No local runtime route is served at the hub entry: every local `/api/*`, `/helper` path
    // and the local `/mcp` door is unknown here and answers the closed 404. The seven S4b J rows
    // are hub-entry matrix rows; a state-less fixture (no read state) answers the closed 503
    // gate, never the local device journal or a relay. `/denials` is retired: no matrix row, so
    // it answers the unknown-route 404 on every door. (`/events` is the one runtime route both
    // listeners mount: hub aggregate behind the cookie gate, local self-only behind the local
    // gate; neither reaches the other's handler.)
    for path in ["/api/panel", "/helper", "/denials"] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(
            test_support::status(&answer),
            "HTTP/1.1 404 Not Found",
            "{path}"
        );
        assert_eq!(json_body(&answer)["error"], "entry_route_unknown", "{path}");
    }
    for path in [
        "/audit",
        "/audit/export",
        "/audit/source",
        "/audit/day",
        "/audit/join",
        "/journal/read",
        "/journal/day",
    ] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(
            test_support::status(&answer),
            "HTTP/1.1 503 Service Unavailable",
            "{path}"
        );
        assert_eq!(
            json_body(&answer)["error"],
            "unavailable",
            "a state-less hub fixture answers the closed read gate, never a relay: {path}: {answer}"
        );
    }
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

/// C5c-4: header hygiene is not an identity. Even when the loopback peer is the configured
/// trusted proxy (so `x-forwarded-user` survives the strip as a header), the hub entry signs in
/// nobody from it and `cf-access-jwt-assertion` is never a credential. The only way in is the
/// explicit `/auth` exchange.
#[tokio::test]
async fn access_and_forwarded_headers_do_not_sign_in_at_the_hub_entry() {
    let mut auth_door = test_support::auth_door();
    auth_door.state.trusted_proxy = Some("127.0.0.1".parse().expect("an address"));
    let door = crate::entry::door::serve(
        "127.0.0.1:0".parse().expect("an address"),
        crate::entry::door::public_router(auth_door.state.clone()),
    )
    .await
    .expect("the door binds");

    let headers = "x-forwarded-user: operator@example.com\r\n\
                   cf-access-jwt-assertion: not-a-jwt\r\n";
    let answer = test_support::http(
        door.address,
        &format!("GET /session HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status_code(&answer), 200);
    let session = json_body(&answer);
    assert_eq!(
        session["authenticated"], false,
        "an edge header is not an identity: {session}"
    );
    assert!(session.get("access").is_none(), "{session}");
    assert!(
        test_support::header(&answer, "set-cookie")
            .is_some_and(|value| value.contains("Max-Age=0")),
        "the signed-out probe only clears cookies: {answer}"
    );

    let page = test_support::http(
        door.address,
        &format!("GET / HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status_code(&page), 200);
    assert!(
        test_support::header(&page, "set-cookie").is_none(),
        "loading the page with edge headers mints no session: {page}"
    );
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

/// One request over loopback HTTP against the running entry.
async fn ask(door: &test_support::StartedDoor, method: &str, path: &str, body: &str) -> String {
    test_support::http(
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
/// rows - the C3-4 ones included - and target rows answer 501 `entry_not_routed`, each carrying
/// its matrix id. The C3-4 rows keep 501 here precisely because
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
                // S4 mounted the three MCP rows (`mcp.aggregate` is Control-class but served by
                // the hub MCP door; `mcp.proxy`/`mcp.device` are Target-class and no longer the
                // S1 browser relay). Their closed gate is asserted by `the_mcp_rows_*` below.
                && !matches!(
                    route.id.as_str(),
                    "mcp.aggregate" | "mcp.proxy" | "mcp.device"
                )
                // S4b mounted the seven J rows: with no read state they answer the closed read
                // gate (503 `unavailable`, no matrix id in the body), asserted by
                // `the_public_door_never_reaches_a_loopback_handler` above.
                && !crate::entry::reads::is_read_route(route.id.as_str())
    }) {
        let path = concrete(route.path);
        let answer = ask(&door, route.method.as_str(), &path, "").await;
        let body = json_body(&answer);
        assert_eq!(body["route"], route.id.as_str(), "{path}");
        match route.class {
            RouteClass::Control | RouteClass::Target | RouteClass::Enroll => {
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
    let answer = ask(&door, "POST", "/grants", "{}").await;
    assert_eq!(json_body(&answer)["route"], "grants.create");
    assert!(
        !test_support::body(&answer).contains("/grants"),
        "{}",
        test_support::body(&answer)
    );
}

/// **S5 P4: THE DEVICE CHANNEL IS AN UNKNOWN PATH AT THE ENTRY.** The row and its `Refused` class
/// retired with the console channel stack; whatever the credential, the old path is the door's
/// closed 404 `entry_route_unknown`, never an upgrade, never a route id or a token echoed.
#[tokio::test]
async fn the_retired_device_channel_is_a_plain_404_at_entry() {
    let door = test_support::start().await;
    for (label, request) in [
        (
            "anonymous",
            "GET /devices/abc/channel HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        ),
        (
            "bearer",
            "GET /devices/abc/channel HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer summrise-secret\r\nConnection: close\r\n\r\n",
        ),
    ] {
        let answer = test_support::http(door.address, request).await;
        assert_eq!(status_code(&answer), 404, "{label}: {answer}");
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_route_unknown", "{label}: {body}");
        assert!(body.get("route").is_none(), "{label}: {body}");
        assert!(!answer.contains("summrise-secret"), "{label}");
        assert!(
            !answer.to_ascii_lowercase().contains("upgrade"),
            "{label}: no channel is opened"
        );
    }
}

/// **C5e: THE INSTALLER ROWS RETIRED WITH THE CONSOLE.** `/installer` and
/// `/installer/download` were the console's last two owned rows; with the crate gone the entry
/// answers its ordinary closed unknown-route 404, never a facts document, a download, a
/// redirect or a 501.
#[tokio::test]
async fn the_retired_installer_routes_are_a_plain_404_at_entry() {
    let door = test_support::start().await;
    for path in ["/installer", "/installer/download"] {
        for (label, request) in [
            (
                "anonymous",
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
            ),
            (
                "bearer",
                format!(
                    "GET {path} HTTP/1.1\r\nHost: localhost\r\n\
                     Authorization: Bearer summrise-secret\r\nConnection: close\r\n\r\n"
                ),
            ),
        ] {
            let answer = test_support::http(door.address, &request).await;
            assert_eq!(status_code(&answer), 404, "{path} {label}: {answer}");
            let body = json_body(&answer);
            assert_eq!(
                body["error"], "entry_route_unknown",
                "{path} {label}: {body}"
            );
            assert!(body.get("route").is_none(), "{path} {label}: {body}");
            assert!(!answer.contains("SummriseSetup"), "{path} {label}");
            assert!(
                !answer.to_ascii_lowercase().contains("content-disposition"),
                "{path} {label}"
            );
        }
    }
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
                let answer = test_support::http_raw(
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
    assert_eq!(health["role"], "hub");
    assert_eq!(health["scope"], "hub");

    let session = json_body(&ask(&door, "GET", "/session", "").await);
    assert_eq!(session["authenticated"], false);
    assert_eq!(session["via"], "entry");
    assert_eq!(session["scope"], "hub");
    assert!(
        session.get("access").is_none(),
        "the signed-out session carries no Access report: {session}"
    );
}

/// **THE MCP PATH AT THE ENTRY IS THE HUB MCP DOOR, NOT THE LOOPBACK MCP SERVICE.** A direct
/// fixture with no MCP state answers the closed `503 unavailable` gate: never the loopback
/// install-token server's handshake, never the old relay 501, never a JSON-RPC result.
#[tokio::test]
async fn the_mcp_path_is_the_hub_mcp_door_not_the_loopback_mcp_service() {
    let door = test_support::start().await;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let answer = ask(&door, "POST", "/mcp", body).await;
    assert_eq!(status_code(&answer), 503);
    let parsed = json_body(&answer);
    assert_eq!(parsed["error"], "unavailable");
    assert!(test_support::header(&answer, "mcp-session-id").is_none());
    assert!(parsed.get("result").is_none());
    assert!(parsed.get("jsonrpc").is_none());
    assert!(parsed.get("route").is_none());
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
        let answer = test_support::http(door.address, &request).await;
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
    for path in ["/events", "/terminal/dev1/sess1/stream"] {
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
    let first = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    let second = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(Arc::ptr_eq(&first, &second));
    assert!(registry.evict(&FeedKey::Terminal {
        device: "dev-ops".to_owned(),
        session: "sess-ops".to_owned()
    }));
    let third = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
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
        FeedKey::Terminal {
            device: "dev2".to_owned(),
            session: "sess2".to_owned(),
        },
    ];
    let unique: HashSet<&FeedKey> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len(), "the four keys are distinct");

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
    let (ended, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(opener);
    registry.finish_open(&FeedKey::Terminal {
        device: "dev-ops".to_owned(),
        session: "sess-ops".to_owned(),
    });
    assert!(ended.subscribe(&caps).is_some());
    ended.end(StreamEnd::UpstreamEnd);
    assert!(ended.is_ended());
    assert!(ended.subscribe(&caps).is_none());
    let (replacement, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(opener);
    assert!(!Arc::ptr_eq(&ended, &replacement));
    assert!(replacement.subscribe(&caps).is_some());

    // (b) full is not ended and is not evicted: the held viewer keeps its slot.
    let small = RelayLimits {
        viewers_per_feed: 1,
        ..RelayLimits::default()
    };
    let full_key = FeedKey::Terminal {
        device: "dev-full".to_owned(),
        session: "sess-full".to_owned(),
    };
    let (full, opener) = registry.get_or_create_or_open(full_key.clone(), small);
    assert!(opener);
    registry.finish_open(&full_key);
    let held = full.subscribe(&caps).expect("the first viewer");
    assert!(full.subscribe(&caps).is_none());
    assert!(!full.is_ended(), "a full feed is not a terminal one");
    let used = caps.used();
    let (same, opener) = registry.get_or_create_or_open(full_key, small);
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
    let first = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    let second = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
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
    let (feed, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(opener);
    let (again, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(!opener, "the key is already opening");
    assert!(Arc::ptr_eq(&feed, &again));
    registry.finish_open(&FeedKey::Terminal {
        device: "dev-ops".to_owned(),
        session: "sess-ops".to_owned(),
    });
    let (after, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(!opener, "a live feed is not reopened");
    assert!(Arc::ptr_eq(&feed, &after));

    let foreign = StreamRegistry::default().get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(!registry.evict_if_same(
        &FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned()
        },
        &foreign
    ));
    let still = registry.get_or_create(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(
        Arc::ptr_eq(&feed, &still),
        "a foreign cleanup deleted nothing"
    );

    assert!(registry.evict_if_same(
        &FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned()
        },
        &feed
    ));
    let (fresh, opener) = registry.get_or_create_or_open(
        FeedKey::Terminal {
            device: "dev-ops".to_owned(),
            session: "sess-ops".to_owned(),
        },
        limits,
    );
    assert!(opener, "an evicted key opens again");
    assert!(!Arc::ptr_eq(&feed, &fresh));
}

/// **NO-STORE STAYS ON EVERY ANSWER.** The hub entry sets `cache-control: no-store` on the page,
/// probes and refusals alike (the icon's own public policy does not win).
#[tokio::test]
async fn no_store_stays_on_every_answer() {
    let door = test_support::auth_door();
    for path in ["/health", "/assets/icon.png", "/nope"] {
        let request = Request::builder()
            .method("GET")
            .uri(path)
            .header("host", "localhost")
            .header("connection", "close")
            .body(Body::empty())
            .expect("a request");
        let response = door
            .router()
            .layer(Extension(ConnectInfo(SocketAddr::from((
                [127, 0, 0, 1],
                1234,
            )))))
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{path}"
        );
    }
}

/// **THE HUB ENTRY'S `POST /devices` IS THE ONE PRE-ASSERTION ROUTE.** Until the control mount
/// arms it, the row stays the matrix's closed 501; a bad path is still the closed 400.
#[tokio::test]
async fn the_hub_entry_control_rows_are_closed_until_mounted() {
    let door = test_support::start().await;
    let answer = ask(&door, "POST", "/devices", "").await;
    assert_eq!(status_code(&answer), 501, "{answer}");
    assert_eq!(json_body(&answer)["route"], "devices.register");
    let answer = ask(&door, "GET", "/devices/abc/channel", "").await;
    assert_eq!(
        status_code(&answer),
        404,
        "{answer}: the channel row retired in S5 P4"
    );
    let answer = ask(&door, "GET", "/api/panel", "").await;
    assert_eq!(status_code(&answer), 404, "{answer}");
}

/// One direct dispatch through the door's own demultiplexer (no listener), for the MCP-row
/// dispatch tests: the row class must never decide who serves an MCP id.
async fn dispatch_answer(state: DoorState, method: &str, path: &str, body: &str) -> (u16, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost")
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .expect("a valid request");
    let response = dispatch_with(state, request).await;
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a response body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A state-less MCP gate state: role and control only, with the ingress audit in a temp dir.
fn gate_mcp_state(role: crate::config::Role) -> Arc<crate::entry::mcp::McpState> {
    let dir = test_support::temp_dir("door-mcp-gate");
    Arc::new(crate::entry::mcp::McpState::new(
        role,
        None,
        Arc::new(crate::mcp::Audit::new(&dir)),
        Arc::new(crate::entry::mcp::audit::NoAudit),
        Arc::from("test"),
        Arc::from("aa".repeat(32)),
        Arc::from("07".repeat(16)),
        Some(("07".repeat(16), 1)),
        crate::principal::ReplayLog::new(),
        None,
        None,
        None,
        None,
        Arc::new(|| 1_700_000_000_000),
    ))
}

/// All three MCP rows (`mcp.aggregate`, `mcp.proxy`, `mcp.device`) are dispatched by id before
/// their matrix class and answer the closed gate with zero audit rows: a hub without control is
/// `503 unavailable`, and none of the three is the old Control/Target relay 501.
#[tokio::test]
async fn every_mcp_row_answers_the_hub_without_control_gate_and_never_relays() {
    for path in [
        "/mcp",
        "/mcp/all",
        "/mcp/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ] {
        let mut state = test_support::state();
        state.mcp = Some(gate_mcp_state(crate::config::Role::Hub));
        let (status, body) = dispatch_answer(state, "POST", path, "{}").await;
        assert_eq!(status, 503, "{path}");
        assert_eq!(body, json!({"error":"unavailable"}), "{path}");
    }
    for path in ["/mcp", "/mcp/all", "/mcp/x"] {
        let state = test_support::state();
        let (status, body) = dispatch_answer(state, "POST", path, "{}").await;
        assert_eq!(
            status, 503,
            "{path}: state-less fixture is still the hub-without-control gate"
        );
        assert_eq!(body, json!({"error":"unavailable"}), "{path}");
    }
}

/// A non-hub door refuses all three MCP rows with `403 hub_only` before auth, body, control,
/// audit or dial - both with a state-less fixture and with an explicit node MCP state.
#[tokio::test]
async fn every_mcp_row_is_hub_only_on_a_node_door() {
    for path in ["/mcp", "/mcp/all", "/mcp/x"] {
        let mut state = test_support::state();
        state.role = Role::Node;
        let (status, body) = dispatch_answer(state, "POST", path, "{}").await;
        assert_eq!(status, 403, "{path}");
        assert_eq!(body, json!({"error":"hub_only"}), "{path}");

        let mut state = test_support::state();
        state.role = Role::Node;
        state.mcp = Some(gate_mcp_state(crate::config::Role::Node));
        let (status, body) = dispatch_answer(state, "POST", path, "{}").await;
        assert_eq!(status, 403, "{path}");
        assert_eq!(body, json!({"error":"hub_only"}), "{path}");
    }
}

/// Dispatch is by matrix id, not class: `mcp.aggregate` is Control-class in the matrix and still
/// reaches the MCP door (its 503 names no route and is not `entry_not_routed`); `/mcp/all` is the
/// aggregate row, not `/mcp/:id`, and `/mcp/:id` extracts its path wire id.
#[tokio::test]
async fn mcp_rows_dispatch_by_id_before_matrix_class() {
    for path in [
        "/mcp/all",
        "/mcp/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ] {
        let mut state = test_support::state();
        state.mcp = Some(gate_mcp_state(crate::config::Role::Hub));
        let (status, body) = dispatch_answer(state, "POST", path, "{}").await;
        assert_eq!(status, 503, "{path}");
        assert_eq!(body["error"], "unavailable", "{path}");
        assert!(
            body.get("route").is_none(),
            "{path} reached the MCP door, not the class fallback"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// C5c-1: the hub entry signs in through the real control identity, with no console link.
// ---------------------------------------------------------------------------------------------

/// Every file named `name` under `dir`, recursively: does this data dir hold one?
fn files_named(dir: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().and_then(|file| file.to_str()) == Some(name) {
                found.push(path);
            }
        }
    }
    found
}

/// The `name=value` pairs of every `Set-Cookie` header in a raw HTTP answer.
fn set_cookie_pairs(answer: &str) -> Vec<String> {
    test_support::header_values(answer, "set-cookie")
        .into_iter()
        .map(|cookie| cookie.split(';').next().unwrap_or("").to_owned())
        .collect()
}

/// One raw GET carrying an explicit `Cookie` header.
fn get_with_cookies(path: &str, cookie: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    )
}

/// One raw POST carrying an explicit `Cookie` header and the same-origin `Origin`.
fn post_with_cookies(path: &str, cookie: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nOrigin: https://localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn write_operator_token(door: &test_support::ControlDoor, token: &str) {
    let path = door.data.join("operator.token");
    std::fs::write(&path, format!("{token}\n")).expect("operator.token");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod operator.token 0600");
    }
}

fn now_ms() -> u64 {
    u64::try_from(crate::http::now_ms()).unwrap_or(0)
}

/// Decode one `summrise_entry` assertion cookie value back to its envelope.
fn decode_entry_assertion(encoded: &str) -> summrise_protocol::AssertionEnvelope {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .expect("the cookie is base64url");
    let value: Value = serde_json::from_slice(&bytes).expect("the cookie is assertion JSON");
    summrise_protocol::AssertionEnvelope::from_value(&value).expect("an assertion envelope")
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).expect("hex"))
        .collect()
}

/// Prove one entry assertion was signed by the hub's epoch subkey.
fn verify_entry_assertion(
    door: &test_support::ControlDoor,
    envelope: &summrise_protocol::AssertionEnvelope,
) {
    use ed25519_dalek::Verifier as _;
    let raw: [u8; 64] = hex_bytes(&envelope.signature)
        .try_into()
        .expect("a 64-byte signature");
    let signature = ed25519_dalek::Signature::from_bytes(&raw);
    door.subkey
        .verifying_key()
        .verify(
            envelope.assertion.canonical_message().as_bytes(),
            &signature,
        )
        .expect("the epoch subkey signed the entry assertion");
}

/// **C5c-0 ACCEPTANCE FIXTURE (green on C5c-1).**
///
/// A hub entry with the hub role and **no console link** signs a browser in at `POST /auth` with
/// the typed operator token, through the real opened control identity (operator token custody +
/// root/subkey chain + refresh custody) — no scripted fake reply, no console process. It then
/// answers `GET /session` from its own offline verification and serves the embedded page, while
/// no data dir holds the console's `sessions.json`: only `entry-sessions.json` (hash-only) does.
#[tokio::test]
async fn a_console_less_entry_signs_in_serves_the_page_and_writes_no_sessions_json() {
    let door = test_support::control_door().await;
    // Premise: this is the hub role, with no console link, token or hub origin configured anywhere.
    assert_eq!(door.config.role.role, Role::Hub);
    assert!(
        door.config.hub_origin.is_none()
            && !door.config.data.join("console-token.json").exists()
            && !door.config.data.join("console.json").exists(),
        "the fixture must premise no console link or credential files"
    );

    // The operator's typed token at the hub's custody path (`<data>/operator.token`).
    let token = "6b".repeat(32);
    write_operator_token(&door, &token);

    // Explicit sign-in: the real control identity mints the assertion and the refresh row.
    let body = json!({ "token": token }).to_string();
    let answer = door.call("POST", "/auth", None, &body).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let cookies = set_cookie_pairs(&answer);
    assert_eq!(
        cookies.len(),
        2,
        "one assertion cookie, one refresh cookie: {cookies:?}"
    );
    let raw_cookies = test_support::header_values(&answer, "set-cookie");
    for cookie in &raw_cookies {
        assert!(cookie.contains("HttpOnly"), "HttpOnly: {cookie}");
        assert!(cookie.contains("Secure"), "Secure: {cookie}");
        assert!(cookie.contains("SameSite=Lax"), "SameSite=Lax: {cookie}");
        assert!(cookie.contains("Path=/"), "Path=/: {cookie}");
    }
    assert!(cookies.iter().any(|c| c.starts_with("summrise_entry=")));
    assert!(cookies
        .iter()
        .any(|c| c.starts_with("summrise_entry_refresh=")));
    assert!(
        !test_support::body(&answer).contains("assertion"),
        "the assertion never comes back to the page: {answer}"
    );

    // Cookie `/session`: answered offline by the entry's own verification, no console.
    let answer = test_support::http(
        door.address,
        &get_with_cookies("/session", &cookies.join("; ")),
    )
    .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let session = json_body(&answer);
    assert_eq!(session["authenticated"], true, "{session}");
    assert_eq!(session["via"], "entry", "{session}");
    assert_eq!(session["scope"], "hub", "{session}");
    assert_eq!(session["role"], "admin", "{session}");
    assert_eq!(session["principal_id"], "00".repeat(16), "{session}");
    assert_eq!(session["workspace"], door.workspace, "{session}");

    // The page is the entry's embedded static role.
    let answer = test_support::http(door.address, &test_support::get("localhost", "/")).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    assert!(
        test_support::header(&answer, "content-type")
            .is_some_and(|value| value.contains("text/html")),
        "the entry serves the HTML page: {answer}"
    );
    assert!(
        test_support::body(&answer).contains("id=\"root\""),
        "the page skeleton carries its root mount point"
    );

    // No console session store anywhere; the entry's own hash-only store is the only record.
    let console_sessions = files_named(&door.data, "sessions.json");
    assert!(
        console_sessions.is_empty(),
        "the entry must not create the console's sessions.json: {console_sessions:?}"
    );
    let entry_sessions = files_named(&door.data, "entry-sessions.json");
    assert_eq!(
        entry_sessions.len(),
        1,
        "the entry keeps entry-sessions.json: {entry_sessions:?}"
    );
    let sessions_text = std::fs::read_to_string(&entry_sessions[0]).expect("entry-sessions.json");
    assert!(
        sessions_text.contains("entry.sessions.v1"),
        "{sessions_text}"
    );
    assert!(sessions_text.contains("refresh_hash"), "{sessions_text}");
    let refresh = cookies
        .iter()
        .find_map(|cookie| cookie.strip_prefix("summrise_entry_refresh="))
        .expect("a refresh cookie");
    assert!(
        !sessions_text.contains(refresh),
        "entry-sessions.json keeps hashes only: {sessions_text}"
    );
    assert!(
        files_named(&door.data, "login.code").is_empty(),
        "no login code is involved in a typed-token sign-in"
    );
}

/// A one-time login code signs in through the entry exchange and through `/next` (the C5c-2
/// route is already wired), spends once, and mints the owner facts under the epoch subkey.
#[tokio::test]
async fn a_login_code_signs_in_through_the_entry_exchange_and_the_next_route() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let custody = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"));
    let code_path = door.data.join("control/login.code");

    // A wrong code is refused with no cookie and does not burn the waiting code.
    let first = custody.mint(&workspace, now_ms()).expect("a login code");
    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "code": "00".repeat(32) }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie on a refusal"
    );
    assert!(
        code_path.exists(),
        "a wrong code leaves the waiting code in place"
    );

    // The real code signs in once at POST /auth with owner facts minted by the control role.
    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "code": first.code }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let cookies = set_cookie_pairs(&answer);
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    let encoded = cookies
        .iter()
        .find_map(|cookie| cookie.strip_prefix("summrise_entry="))
        .expect("an assertion cookie");
    let envelope = decode_entry_assertion(encoded);
    assert_eq!(
        envelope.assertion.role,
        summrise_protocol::principal::Role::Admin
    );
    assert_eq!(envelope.assertion.principal, "00".repeat(16));
    assert_eq!(envelope.assertion.workspace, door.workspace);
    assert_eq!(envelope.assertion.holder, door.holder);
    verify_entry_assertion(&door, &envelope);
    assert!(!code_path.exists(), "a spent code is removed");

    // Replay is refused and sets no cookie.
    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "code": first.code }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(set_cookie_pairs(&answer).is_empty());

    // `/next?code=` redeems once with 303 `/` and the two cookies; a replay is refused.
    let second = custody
        .mint(&workspace, now_ms())
        .expect("a second login code");
    let raw = test_support::get("localhost", &format!("/next?code={}", second.code));
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    assert_eq!(
        test_support::header(&answer, "location"),
        Some("/"),
        "{answer}"
    );
    let redeemed = set_cookie_pairs(&answer);
    assert_eq!(redeemed.len(), 2, "{redeemed:?}");
    let raw = test_support::get("localhost", &format!("/next?code={}", second.code));
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie on a replay"
    );
    assert!(!code_path.exists());
}

/// The entry's refresh cookie rotates through the control identity once; the old credential is
/// shared inside the entry's grace window and never sent upstream again; logout clears both
/// cookies, drops the entry row and revokes the control refresh row.
#[tokio::test]
async fn a_refresh_cookie_rotates_once_at_the_entry_and_logout_revokes_at_control() {
    use summrise_control::identity::{RefreshCustody, REFRESH_FILE};
    let door = test_support::control_door().await;
    let token = "6c".repeat(32);
    write_operator_token(&door, &token);
    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "token": token }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let cookies = set_cookie_pairs(&answer);
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    let refresh = cookies
        .iter()
        .find(|cookie| cookie.starts_with("summrise_entry_refresh="))
        .expect("a refresh cookie")
        .clone();
    let refresh_value = refresh
        .strip_prefix("summrise_entry_refresh=")
        .expect("the refresh value")
        .to_owned();
    let rows = |door: &test_support::ControlDoor| -> Vec<summrise_control::identity::RefreshRow> {
        RefreshCustody::open(door.data.join("control"))
            .expect("the custody opens")
            .rows()
            .expect("the rows read")
    };
    let before = rows(&door);
    assert_eq!(before.len(), 1);
    assert_eq!(
        before[0].refresh_hash,
        RefreshCustody::hash_refresh(&refresh_value),
        "control holds the hash of the entry's refresh cookie"
    );
    assert!(
        !std::fs::read_to_string(door.data.join("control").join(REFRESH_FILE))
            .expect("refresh.json")
            .contains(&refresh_value),
        "plaintext refresh never persisted"
    );
    let expires_before = before[0].expires_at_ms;

    // No assertion cookie: the entry refreshes through control and rotates its own row once.
    let answer = test_support::http(door.address, &get_with_cookies("/session", &refresh)).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let rotated = json_body(&answer);
    assert_eq!(rotated["authenticated"], true, "{rotated}");
    assert_eq!(rotated["role"], "admin", "{rotated}");
    assert_eq!(rotated["via"], "entry", "{rotated}");
    let fresh = set_cookie_pairs(&answer);
    assert_eq!(
        fresh.len(),
        2,
        "a rotation sets the fresh assertion and refresh: {fresh:?}"
    );
    let fresh_assertion = fresh
        .iter()
        .find(|cookie| cookie.starts_with("summrise_entry="))
        .expect("the fresh assertion")
        .clone();
    let fresh_refresh = fresh
        .iter()
        .find(|cookie| cookie.starts_with("summrise_entry_refresh="))
        .expect("the fresh refresh")
        .clone();
    let fresh_value = fresh_refresh
        .strip_prefix("summrise_entry_refresh=")
        .expect("the fresh value")
        .to_owned();
    assert_ne!(fresh_value, refresh_value);
    let envelope = decode_entry_assertion(
        fresh_assertion
            .strip_prefix("summrise_entry=")
            .expect("the fresh assertion value"),
    );
    assert_eq!(envelope.assertion.holder, door.holder);
    assert_eq!(
        envelope.assertion.role,
        summrise_protocol::principal::Role::Admin
    );
    verify_entry_assertion(&door, &envelope);
    let after = rows(&door);
    assert_eq!(after.len(), 1, "control keeps one row through the rotation");
    assert_eq!(
        after[0].refresh_hash,
        RefreshCustody::hash_refresh(&fresh_value),
        "control holds only the rotated hash"
    );
    assert_eq!(
        after[0].expires_at_ms, expires_before,
        "rotation preserves the session window"
    );

    // The old refresh cookie is inside the entry's grace window: authenticated, no new rotation.
    let answer = test_support::http(door.address, &get_with_cookies("/session", &refresh)).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let shared = json_body(&answer);
    assert_eq!(shared["authenticated"], true, "{shared}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "a shared refresh sets no cookie"
    );
    assert_eq!(rows(&door)[0].refresh_hash, after[0].refresh_hash);

    // Logout: clears both cookies, drops the entry row and revokes the control refresh row.
    let raw = post_with_cookies(
        "/logout",
        &format!("{fresh_assertion}; {fresh_refresh}"),
        "",
    );
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    assert_eq!(
        json_body(&answer),
        json!({}),
        "logout answers the empty object (no edge logout URL)"
    );
    let cleared = set_cookie_pairs(&answer);
    assert_eq!(cleared.len(), 2, "both cookies are cleared: {cleared:?}");
    assert!(
        cleared.iter().all(|pair| pair.ends_with('=')),
        "{cleared:?}"
    );
    assert!(
        rows(&door).is_empty(),
        "logout revokes the control refresh row"
    );
    let sessions_text = std::fs::read_to_string(door.data.join("entry-sessions.json"))
        .expect("entry-sessions.json");
    assert!(
        !sessions_text.contains("refresh_hash"),
        "logout drops the entry row: {sessions_text}"
    );
    // The old refresh cookie no longer signs in: the entry row is gone.
    let answer =
        test_support::http(door.address, &get_with_cookies("/session", &fresh_refresh)).await;
    let state = json_body(&answer);
    assert_eq!(state["authenticated"], false, "{state}");
}

/// A member assertion stays a member (never rewritten to admin or the owner principal), admin
/// control rows refuse it by role, a foreign-workspace assertion is refused by the entry pin, and
/// a login code minted for another workspace is refused at the exchange without being burned.
#[tokio::test]
async fn a_member_stays_a_member_and_foreign_workspace_credentials_are_refused_at_the_entry() {
    let door = test_support::control_door().await;

    let member = door.cookie(summrise_protocol::principal::Role::Member);
    let answer = test_support::http(
        door.address,
        &get_with_cookies("/session", &format!("summrise_entry={member}")),
    )
    .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let session = json_body(&answer);
    assert_eq!(session["authenticated"], true, "{session}");
    assert_eq!(session["role"], "member", "{session}");
    assert_eq!(session["principal_id"], "11".repeat(16), "{session}");
    let token_body = json!({
        "name": "ops",
        "device_id": "00".repeat(32),
        "tools": ["state.get"],
        "allow_destructive": false,
    })
    .to_string();
    let answer = door
        .call("POST", "/tokens", Some(&member), &token_body)
        .await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(
        json_body(&answer)["error"],
        "workspace_policy_denied",
        "{answer}"
    );

    // An assertion for another workspace is refused by the entry's workspace pin.
    let foreign = door.foreign_cookie(summrise_protocol::principal::Role::Admin);
    let answer = test_support::http(
        door.address,
        &get_with_cookies("/session", &format!("summrise_entry={foreign}")),
    )
    .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let session = json_body(&answer);
    assert_eq!(session["authenticated"], false, "{session}");

    // A login code minted for another workspace is refused at the exchange and left unburned.
    let foreign_workspace = summrise_control::workspace::WorkspaceId::from_seed(9);
    let foreign_code = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"))
        .mint(&foreign_workspace, now_ms())
        .expect("a foreign login code");
    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "code": foreign_code.code }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(set_cookie_pairs(&answer).is_empty());
    assert!(
        door.data.join("control/login.code").exists(),
        "a foreign-workspace code is not burned"
    );
    assert!(
        files_named(&door.data, "sessions.json").is_empty(),
        "no console session file is created on any refusal"
    );
}

/// The page's `/` forwards a `?code=` query to `/next`; following that link redeems the code once
/// with the two entry cookies and lands on `/`. A non-code query stays on the page.
#[tokio::test]
async fn the_root_forwards_a_login_code_query_to_next_and_signs_in_once() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let minted = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"))
        .mint(&workspace, now_ms())
        .expect("a login code");
    let code_path = door.data.join("control/login.code");

    let forwarded = format!("/?code={}", minted.code);
    let answer =
        test_support::http(door.address, &test_support::get("localhost", &forwarded)).await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    let expected_next = format!("/next?code={}", minted.code);
    assert_eq!(
        test_support::header(&answer, "location"),
        Some(expected_next.as_str()),
        "{answer}"
    );
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "the forwarding root sets no cookie: {answer}"
    );
    assert!(
        code_path.exists(),
        "forwarding is not a spend: the waiting code stays"
    );

    let next = format!("/next?code={}", minted.code);
    let answer = test_support::http(door.address, &test_support::get("localhost", &next)).await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    assert_eq!(
        test_support::header(&answer, "location"),
        Some("/"),
        "{answer}"
    );
    let cookies = set_cookie_pairs(&answer);
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    for cookie in test_support::header_values(&answer, "set-cookie") {
        assert!(cookie.contains("HttpOnly"), "HttpOnly: {cookie}");
        assert!(cookie.contains("Secure"), "Secure: {cookie}");
        assert!(cookie.contains("SameSite=Lax"), "SameSite=Lax: {cookie}");
        assert!(cookie.contains("Path=/"), "Path=/: {cookie}");
    }
    assert!(cookies
        .iter()
        .any(|cookie| cookie.starts_with("summrise_entry=")));
    assert!(cookies
        .iter()
        .any(|cookie| cookie.starts_with("summrise_entry_refresh=")));
    assert!(!code_path.exists(), "the followed link spends the code");

    let answer = test_support::http(door.address, &test_support::get("localhost", "/?v=1")).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    assert!(
        test_support::header(&answer, "content-type")
            .is_some_and(|value| value.contains("text/html")),
        "a non-code query is the page: {answer}"
    );
    assert!(
        test_support::body(&answer).contains("id=\"root\""),
        "the page skeleton is served"
    );
}

/// Q2: `/next` with no code (or an empty code) is a plain `303 /`: no cookie, no exchange, and a
/// waiting login code is left untouched.
#[tokio::test]
async fn a_next_without_a_code_redirects_to_the_page() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let minted = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"))
        .mint(&workspace, now_ms())
        .expect("a waiting login code");
    let code_path = door.data.join("control/login.code");
    let before = std::fs::read(&code_path).expect("the waiting code file");

    for path in ["/next", "/next?code="] {
        let answer = test_support::http(door.address, &test_support::get("localhost", path)).await;
        assert_eq!(status_code(&answer), 303, "{path}: {answer}");
        assert_eq!(
            test_support::header(&answer, "location"),
            Some("/"),
            "{path}: {answer}"
        );
        assert!(
            set_cookie_pairs(&answer).is_empty(),
            "{path} sets no cookie: {answer}"
        );
    }
    assert_eq!(
        std::fs::read(&code_path).expect("the waiting code file"),
        before,
        "the waiting login code is untouched"
    );
    assert_eq!(minted.code.len(), 64);
}

/// A wrong code at `/next` is refused without a cookie or a redirect and leaves the waiting code
/// unspent; the real code then redeems it once.
#[tokio::test]
async fn a_wrong_code_at_next_is_refused_and_leaves_the_waiting_code_unspent() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let minted = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"))
        .mint(&workspace, now_ms())
        .expect("a login code");
    let code_path = door.data.join("control/login.code");

    let wrong = "00".repeat(32);
    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={wrong}")),
    )
    .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert_eq!(
        json_body(&answer)["error"],
        "entry_auth_required",
        "{answer}"
    );
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie on a wrong code: {answer}"
    );
    assert!(
        test_support::header(&answer, "location").is_none(),
        "no redirect on a refusal: {answer}"
    );
    assert!(
        code_path.exists(),
        "a wrong code leaves the waiting code in place"
    );

    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={}", minted.code)),
    )
    .await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    assert_eq!(
        test_support::header(&answer, "location"),
        Some("/"),
        "{answer}"
    );
    let cookies = set_cookie_pairs(&answer);
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    assert!(!code_path.exists(), "the real code is spent once");
}

/// The TTL is pinned to two minutes (`120_000` ms): a code minted just past its lifetime is
/// refused and removed, a fresh one expires at `now + 120_000`, and a redeemed code cannot
/// replay.
#[tokio::test]
async fn an_expired_or_replayed_code_at_next_is_refused_without_a_cookie() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let custody = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"));
    let code_path = door.data.join("control/login.code");

    assert_eq!(
        summrise_control::config::LOGIN_CODE_TTL_MS,
        120_000,
        "the default login-code lifetime is two minutes"
    );
    let expired = custody
        .mint(&workspace, now_ms().saturating_sub(120_001))
        .expect("an expired login code");
    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={}", expired.code)),
    )
    .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie on an expired code: {answer}"
    );
    assert!(
        !code_path.exists(),
        "an expired code is removed so it cannot replay"
    );

    let now = now_ms();
    let fresh = custody.mint(&workspace, now).expect("a fresh login code");
    assert_eq!(
        fresh.expires_at_ms,
        now.saturating_add(120_000),
        "the mint carries the two-minute TTL"
    );
    let stored: Value =
        serde_json::from_slice(&std::fs::read(&code_path).expect("the waiting login code"))
            .expect("login.code is JSON");
    assert_eq!(stored["expires_at_ms"], json!(now + 120_000));
    assert_eq!(stored["workspace"], json!(door.workspace));

    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={}", fresh.code)),
    )
    .await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    assert_eq!(set_cookie_pairs(&answer).len(), 2, "{answer}");
    assert!(!code_path.exists());
    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={}", fresh.code)),
    )
    .await;
    assert_eq!(status_code(&answer), 401, "a replay is refused: {answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie on a replay: {answer}"
    );
}

/// A cross-site `GET /next` or `POST /auth` carrying a login code is refused before the spend:
/// the waiting code survives, the same-origin request then redeems it, and a cross-site attempt
/// can never have consumed another waiting code either.
#[tokio::test]
async fn a_cross_site_next_or_auth_code_is_refused_before_spend() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let custody = summrise_control::identity::LoginCodeCustody::new(door.data.join("control"));
    let code_path = door.data.join("control/login.code");

    let first = custody.mint(&workspace, now_ms()).expect("a first code");
    let cross_site_next = format!(
        "GET /next?code={} HTTP/1.1\r\nHost: localhost\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
        first.code
    );
    let answer = test_support::http(door.address, &cross_site_next).await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(
        json_body(&answer)["error"],
        "entry_cross_origin",
        "{answer}"
    );
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie cross-site: {answer}"
    );
    assert!(
        test_support::header(&answer, "location").is_none(),
        "no redirect cross-site: {answer}"
    );
    assert!(code_path.exists(), "a cross-site GET spends nothing");

    let body = json!({ "code": first.code }).to_string();
    let cross_site_post = door.request("POST", "/auth", None, Some("https://evil.test"), &body);
    let answer = test_support::http(door.address, &cross_site_post).await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(
        json_body(&answer)["error"],
        "entry_cross_origin",
        "{answer}"
    );
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "no cookie cross-site: {answer}"
    );
    assert!(code_path.exists(), "a cross-site POST spends nothing");

    let answer = door.call("POST", "/auth", None, &body).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    assert_eq!(set_cookie_pairs(&answer).len(), 2, "{answer}");
    assert!(
        !code_path.exists(),
        "the same-origin POST spent the untouched code"
    );

    let second = custody.mint(&workspace, now_ms()).expect("a second code");
    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={}", second.code)),
    )
    .await;
    assert_eq!(status_code(&answer), 303, "{answer}");
    assert_eq!(
        test_support::header(&answer, "location"),
        Some("/"),
        "{answer}"
    );
    assert_eq!(set_cookie_pairs(&answer).len(), 2, "{answer}");
}

/// A member's join code is never an exchange credential: `/next` and `POST /auth` refuse it with
/// no cookie, no `login.code` is written, no refresh row is minted and no owner/admin cookie
/// appears; the join code itself still redeems as `Member`.
#[tokio::test]
async fn a_member_join_code_never_signs_in_and_never_mints_the_owner() {
    let door = test_support::control_door().await;
    let workspace = summrise_control::workspace::WorkspaceId::from_hex(&door.workspace)
        .expect("the fixture workspace id");
    let control_dir = door.data.join("control");
    let mut joins =
        summrise_control::joins::JoinCodes::load(&control_dir).expect("the join-code store loads");
    let (join_code, _) = joins
        .issue(
            now_ms(),
            &workspace,
            summrise_control::workspace::Role::Member,
        )
        .expect("a member join code");

    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", &format!("/next?code={join_code}")),
    )
    .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "a join code sets no cookie at /next: {answer}"
    );
    assert!(
        test_support::header(&answer, "location").is_none(),
        "a join code never redirects a sign-in: {answer}"
    );

    let answer = door
        .call(
            "POST",
            "/auth",
            None,
            &json!({ "code": join_code }).to_string(),
        )
        .await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert!(
        set_cookie_pairs(&answer).is_empty(),
        "a join code sets no cookie at /auth: {answer}"
    );

    let rows = summrise_control::identity::RefreshCustody::open(&control_dir)
        .expect("refresh custody opens")
        .rows()
        .expect("refresh rows read");
    assert!(
        rows.is_empty(),
        "a join code never mints a control refresh row: {rows:?}"
    );
    assert!(
        !control_dir.join("login.code").exists(),
        "a join code never writes a login code"
    );
    assert!(
        files_named(&door.data, "sessions.json").is_empty(),
        "no console session file is created"
    );

    let role = joins
        .redeem(&join_code, now_ms(), &workspace)
        .expect("the join code still redeems");
    assert_eq!(role, summrise_control::workspace::Role::Member);
}

// ---------------------------------------------------------------------------------------------
// Group-host entry mode (slice 2b)
// ---------------------------------------------------------------------------------------------

/// **THE GROUP HOST HAS NO OPERATOR PAGE.** Production hub boot (`http::serve`) selects
/// [`crate::entry::EntryMode::GroupHost`]: the entry mounts the three MCP doors, the
/// pre-assertion `/devices` row and `/health`, and nothing else. The operator page (`/`, `/app`,
/// brand assets), sign-in/session routes (`/auth`, `/next`, `/logout`, `/session`),
/// `/entry/identity`, `/events`, the browser call door (`/entry/mcp`), the control mount and the
/// page matrix rows all answer the closed `404 entry_route_unknown` and set no cookie.
#[tokio::test]
async fn the_group_host_entry_serves_mcp_devices_and_health_only() {
    let fixture = test_support::open_hub_fixture("group-host-entry", |_| {});
    let config = fixture.config;
    let runtime = fixture.runtime;
    let data = config.data.clone();
    let door = crate::entry::serve_entry_with_mcp_mode(
        &config,
        runtime.auth,
        Some(runtime.control_state),
        None,
        Some(std::sync::Arc::clone(&runtime.audit_index)),
        crate::entry::mcp::McpWiring::default(),
        crate::entry::EntryMode::GroupHost,
    )
    .await
    .expect("the group-host entry binds")
    .expect("a hub binds the entry");

    // No operator session store is opened or created for a group host.
    assert!(
        files_named(&data, "entry-sessions.json").is_empty(),
        "a group host creates no operator entry-session store"
    );

    // /health stays open and reports the hub facts without any credential.
    let answer = test_support::http(
        door.address,
        &test_support::get("localhost", "/health"),
    )
    .await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let health = json_body(&answer);
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["entry"], true, "{health}");
    assert_eq!(health["role"], "hub", "{health}");
    assert_eq!(health["scope"], "hub", "{health}");
    assert!(set_cookie_pairs(&answer).is_empty(), "{answer}");
    assert_eq!(
        test_support::header(&answer, "x-frame-options"),
        Some("DENY")
    );
    assert_eq!(
        test_support::header(&answer, "cache-control"),
        Some("no-store")
    );

    // Every retired operator route is closed: never a page, redirect, login shape or cookie.
    let closed: &[(&str, &str)] = &[
        ("GET", "/"),
        ("GET", "/app"),
        ("GET", "/favicon.ico"),
        ("GET", "/assets/icon.png"),
        ("GET", "/auth"),
        ("POST", "/auth"),
        ("GET", "/next"),
        ("GET", "/next?code=deadbeef"),
        ("POST", "/logout"),
        ("GET", "/session"),
        ("GET", "/events"),
        (
            "GET",
            "/entry/identity?nonce=0123456789abcdef0123456789abcdef",
        ),
        ("GET", "/fleet"),
        ("GET", "/audit"),
        ("GET", "/workspace"),
        ("POST", "/principal/assertion"),
        ("POST", "/entry/mcp"),
        (
            "GET",
            "/terminal/00112233445566778899aabbccddeeff/session-1/stream",
        ),
    ];
    for (method, path) in closed {
        let body = if *method == "POST" { "{}" } else { "" };
        let answer = test_support::http(
            door.address,
            &test_support::request("localhost", method, path, body),
        )
        .await;
        assert_eq!(
            status_code(&answer),
            404,
            "{method} {path} is closed on the group host: {answer}"
        );
        let answer_body = test_support::body(&answer);
        assert!(
            answer_body.contains("entry_route_unknown"),
            "{method} {path} carries the closed code: {answer_body}"
        );
        assert!(
            !answer_body.contains("console-version"),
            "{method} {path} serves no page bytes: {answer_body}"
        );
        assert!(
            !answer_body.contains("authenticated"),
            "{method} {path} serves no session/login shape: {answer_body}"
        );
        assert!(
            set_cookie_pairs(&answer).is_empty(),
            "{method} {path} sets no cookie: {answer}"
        );
    }

    // The MCP doors are mounted and gated: without a credential each is the MCP door's closed
    // 401 (never the router's 404), and none sets a cookie.
    let post_json = |path: &str, body: &str| {
        format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    for path in [
        "/mcp",
        "/mcp/all",
        "/mcp/00112233445566778899aabbccddeeff",
    ] {
        let answer = test_support::http(door.address, &post_json(path, "{}")).await;
        assert_eq!(
            status_code(&answer),
            401,
            "POST {path} is mounted and token-gated: {answer}"
        );
        assert!(
            set_cookie_pairs(&answer).is_empty(),
            "POST {path} sets no cookie: {answer}"
        );
        assert!(
            !test_support::body(&answer).contains("entry_route_unknown"),
            "POST {path} is a mounted row, not the closed fallback: {answer}"
        );
    }

    // The pre-assertion enrollment row stays available on the private host entry: a malformed
    // body is the preauth handler's 4xx, never the router's closed 404.
    let answer = test_support::http(door.address, &post_json("/devices", "{}")).await;
    assert!(
        (400..500).contains(&status_code(&answer)),
        "POST /devices is mounted outside the assertion gate: {answer}"
    );
    assert!(
        !test_support::body(&answer).contains("entry_route_unknown"),
        "POST /devices is the preauth row, not the closed fallback: {answer}"
    );
    assert!(set_cookie_pairs(&answer).is_empty(), "{answer}");

    // The Host allowlist and the security headers still guard the group host.
    let answer = test_support::http(
        door.address,
        &test_support::get("evil.example", "/health"),
    )
    .await;
    assert_eq!(
        status_code(&answer),
        421,
        "the Host gate still refuses a foreign Host: {answer}"
    );
    assert!(
        test_support::body(&answer).contains("host_not_allowed"),
        "the Host gate answers its closed code: {answer}"
    );
    assert!(set_cookie_pairs(&answer).is_empty(), "{answer}");
}
