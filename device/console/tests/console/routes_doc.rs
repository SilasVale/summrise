//! the documented-routes matrix against docs/CONSOLE-ROUTES.md.

use crate::common::{
    audit_lines, denial_lines, matrix_request, probe, with_entry_principal, BodyRead, Fixture,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use serde_json::json;

// ---- the documented auth matrix --------------------------------------------------------------
//
// `docs/CONSOLE-ROUTES.md` is the map of this surface: 3 method+path pairs, each with one auth
// class. These tests read that table at compile time and drive every row, so a re-gated route or a
// new row without a probe is a red test instead of a doc that quietly stopped being true.

/// The console's route document, included at compile time: the matrix is the doc's own table, not
/// a copy that could drift from it.
const CONSOLE_ROUTES_DOC: &str = include_str!("../../../../docs/CONSOLE-ROUTES.md");

/// A plausible value for a path parameter: the probe must reach the gate, not a path rejection.
const MATRIX_DEVICE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The eight console J rows T4b retired: the hub entry serves the seven (`/audit*`, `/journal*`,
/// `/audit/join`) in-process and `/denials` is retired there too. None is registered or documented
/// on the console.
const RETIRED_J_PATHS: [&str; 8] = [
    "/audit",
    "/audit/export",
    "/audit/source",
    "/audit/day",
    "/audit/join",
    "/journal/read",
    "/journal/day",
    "/denials",
];

/// The auth class one documented row names. C5c-5 retired the credential-in-body class with
/// `/auth` and `/join`, and S5 P4 retired the device-channel `device token` class with the
/// channel stack; the surviving three rows are public or entry-principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Public,
    Operator,
}

impl Door {
    /// Read one `Auth` cell. A cell no door claims fails the test: a class the doc adds must be
    /// taught to this matrix, never skipped.
    fn from_cell(cell: &str) -> Option<Self> {
        if cell.contains("public") {
            Some(Door::Public)
        } else if cell.contains("OperatorSession") {
            Some(Door::Operator)
        } else {
            None
        }
    }
}

/// One row of the doc's route tables.
struct DocRow {
    method: &'static str,
    path: String,
    door: Door,
}

impl DocRow {
    fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    /// The template with every parameter filled in.
    fn uri(&self) -> String {
        self.path
            .split('/')
            .map(|segment| match segment {
                ":device" | ":id" => MATRIX_DEVICE,
                ":session" => "session-1",
                ":connection" => "connection-1",
                other => other,
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// Every route row in the doc, in the order it is printed.
fn documented_route_rows() -> Vec<DocRow> {
    let mut rows = Vec::new();
    for line in CONSOLE_ROUTES_DOC.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() < 3 {
            continue;
        }
        let method = match cells[0] {
            "GET" => "GET",
            "POST" => "POST",
            "DELETE" => "DELETE",
            _ => continue,
        };
        let path = cells[1].trim_matches('`');
        assert!(path.starts_with('/'), "a route row names a path: {line}");
        let door = Door::from_cell(cells[2]).unwrap_or_else(|| {
            panic!("the doc names an auth class this matrix does not know: {line}")
        });
        rows.push(DocRow {
            method,
            path: path.to_owned(),
            door,
        });
    }
    rows
}

#[tokio::test]
async fn every_documented_route_enforces_its_documented_auth_class() {
    let fixture = Fixture::new("route-auth-matrix");
    let rows = documented_route_rows();

    // The doc opens by saying how many pairs it describes; the table is the assertion.
    assert_eq!(rows.len(), 3, "the doc names 3 method+path pairs");
    let mut seen = std::collections::BTreeSet::new();
    for row in &rows {
        assert!(
            seen.insert((row.method, row.path.clone())),
            "duplicate row: {}",
            row.label()
        );
    }

    let mut unverified = Vec::new();
    for row in &rows {
        if let Some(reason) = exercise_documented_row(&fixture, row).await {
            unverified.push(format!("{}: {reason}", row.label()));
        }
    }
    assert!(
        unverified.is_empty(),
        "UNVERIFIED rows are not done:\n{}",
        unverified.join("\n")
    );
}

/// The entry door's namespace is not a console page destination (2.0.50): with the console page
/// gone (C5c-3) every path under `/entry/*` is a plain 404 like every other unknown path — never a
/// redirect into a page.
///
/// The device's entry door owns `/entry/*`; the console owns none of it, and the page has no
/// destination there. A path that merely *looks* like one must still be a plain 404: the page
/// fetches `/entry/identity?nonce=<32 hex>` during boot and treats exactly 404 as
/// `not-entry-origin`. Answered by the page-shaped fallback instead (303 → `/#entry/identity`),
/// the browser follows the redirect to the HTML page, the page reads a 200 document as
/// `entry_identity_invalid` and `main.tsx` replaces the whole `<App/>` — sign-in form included —
/// with the identity warning. The deployed console answered that URL with a 303 before this
/// fix, and the 2.0.50 page ships the boot read.
#[tokio::test]
async fn the_entry_namespace_is_never_a_page_destination() {
    let fixture = Fixture::new("entry-namespace-not-a-page");
    let nonce = "0123456789abcdef0123456789abcdef";
    let identity_read = format!("/entry/identity?nonce={nonce}");
    for path in [
        "/entry",
        "/entry/identity",
        identity_read.as_str(),
        "/entry/mcp",
        "/entry/call",
        "/entry/anything/nested",
    ] {
        let reply = probe(
            fixture.app(),
            matrix_request("GET", path, None),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{path}: the entry namespace is not a console page, so it must not be redirected"
        );
        assert!(
            reply.headers.get(header::LOCATION).is_none(),
            "{path}: a page fallback answer redirects the boot read into the page"
        );
        assert!(
            reply.body.is_empty(),
            "{path}: the honest answer has no body, got {:?}",
            String::from_utf8_lossy(&reply.body)
        );
    }
}

/// Drive one documented row. Every branch asserts the class the doc names; a row that cannot be
/// exercised in-process returns the reason instead of passing silently.
async fn exercise_documented_row(fixture: &Fixture, row: &DocRow) -> Option<&'static str> {
    let uri = row.uri();
    match row.door {
        Door::Public => verify_public(fixture, row, &uri).await,
        Door::Operator => verify_operator(fixture, row, &uri).await,
    }
}

/// A public row answers without any credential, and answers the shape the doc promises.
async fn verify_public(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let reply = probe(
        fixture.app(),
        matrix_request(row.method, uri, None),
        BodyRead::Read,
    )
    .await;
    match row.path.as_str() {
        "/health" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let health = reply.json();
            let mut members: Vec<&str> = health
                .as_object()
                .expect("a JSON object")
                .keys()
                .map(String::as_str)
                .collect();
            members.sort_unstable();
            assert_eq!(
                members,
                ["devices", "status", "uptime_s", "version"],
                "/health is the reduced diagnostic shape: {health}"
            );
            for retired in [
                "online",
                "presence_window_ms",
                "control_pending",
                "control_stuck",
                "max_queued_frames",
                "features",
                "access_configured",
            ] {
                assert!(
                    health.get(retired).is_none(),
                    "/health no longer names {retired}: {health}"
                );
            }
        }
        other => panic!("a public row with no probe: {other}"),
    }
    None
}

/// An `OperatorSession` row: anonymous is 401, and the in-process entry principal the entry
/// dispatch verified opens the route (or is refused for a reason other than missing identity, such
/// as `/installer/download` with no staged installer answering `no_installer`).
async fn verify_operator(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    let signed_in = probe(
        fixture.app(),
        with_entry_principal(matrix_request(row.method, uri, None)),
        BodyRead::Read,
    )
    .await;
    assert_ne!(
        signed_in.status,
        StatusCode::UNAUTHORIZED,
        "{} accepts the entry principal (got {})",
        row.label(),
        signed_in.status
    );
    None
}

/// The router's method set per path is the doc's too: an undocumented method is a 405 whose
/// `Allow` header names exactly the documented ones. Together with the matrix above (every doc row
/// is registered) this pins the 3 pairs as a set, not just a count.
#[tokio::test]
async fn the_router_has_exactly_the_documented_methods_for_each_path() {
    let fixture = Fixture::new("route-method-matrix");
    let rows = documented_route_rows();

    let mut documented: std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<&'static str>,
    > = std::collections::BTreeMap::new();
    for row in &rows {
        documented.entry(row.uri()).or_default().insert(row.method);
    }

    for (uri, methods) in &documented {
        let request = matrix_request("PUT", uri, None);
        let reply = probe(fixture.app(), request, BodyRead::Read).await;
        assert_eq!(
            reply.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "PUT {uri} is not a route"
        );
        let allow = reply
            .headers
            .get(header::ALLOW)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_else(|| panic!("a 405 names what it allows: PUT {uri}"));
        // `get()` answers HEAD too; the doc names the methods a person or client calls.
        let allowed: std::collections::BTreeSet<&str> = allow
            .split(',')
            .map(str::trim)
            .filter(|method| *method != "HEAD")
            .collect();
        let expected: std::collections::BTreeSet<&str> = methods.iter().copied().collect();
        assert_eq!(
            allowed, expected,
            "the router's methods for {uri} ({allow}) are the doc's"
        );
    }
}

/// The router is the list: every path the assembled router registers is in the doc. The runtime
/// probes above prove the other direction, so together the doc and the routers name the same
/// pairs. The registered list comes from `Console::registered_route_paths`, which reads the
/// same tables the routers are built from — no source text is scanned, so splitting a router
/// across files cannot silently change what this contract sees.
#[test]
fn every_registered_route_path_is_documented() {
    let registered: std::collections::BTreeSet<String> =
        summrise_console::Console::registered_route_paths()
            .into_iter()
            .map(str::to_owned)
            .collect();
    let documented: std::collections::BTreeSet<String> = documented_route_rows()
        .into_iter()
        .map(|row| row.path)
        .collect();
    assert_eq!(
        registered, documented,
        "the routers and docs/CONSOLE-ROUTES.md name the same paths"
    );
    // The page role (`/`, `/app`, `/favicon.ico`, `/assets/icon*`, `/events`) and the console
    // `/next` row were removed in C5c-3: the entry is the page origin and `/next` is the entry's.
    for removed in [
        "/",
        "/app",
        "/favicon.ico",
        "/assets/icon.png",
        "/assets/icon-16.png",
        "/assets/icon-32.png",
        "/events",
        "/next",
    ] {
        assert!(
            !registered.contains(removed),
            "{removed} left the console in C5c-3 but is still registered"
        );
        assert!(
            !documented.contains(removed),
            "{removed} left the console in C5c-3 but is still documented"
        );
    }
    // T4b retired the eight console J rows: the hub entry is the only J origin.
    for removed in RETIRED_J_PATHS {
        assert!(
            !registered.contains(removed),
            "{removed} left the console in T4b but is still registered"
        );
        assert!(
            !documented.contains(removed),
            "{removed} left the console in T4b but is still documented"
        );
    }
    // C5c-5 retired the four console session rows: the hub entry is where a browser signs in.
    for removed in ["/auth", "/session", "/logout", "/join"] {
        assert!(
            !registered.contains(removed),
            "{removed} left the console in C5c-5 but is still registered"
        );
        assert!(
            !documented.contains(removed),
            "{removed} left the console in C5c-5 but is still documented"
        );
    }
    // S5 P4 retired the device channel with the console channel stack.
    assert!(
        !registered.contains("/devices/:id/channel"),
        "/devices/:id/channel left the console in S5 P4 but is still registered"
    );
    assert!(
        !documented.contains("/devices/:id/channel"),
        "/devices/:id/channel left the console in S5 P4 but is still documented"
    );
    assert_eq!(registered.len(), 3, "3 method+path pairs over 3 paths");
}

/// T4b: the retired console J rows are absent from this router, not merely undocumented. The hub
/// entry serves the seven in-process; `/denials` is retired. On the console each answers the
/// closed unknown-route 404 with no `Allow` and no body.
#[tokio::test]
async fn the_retired_j_routes_are_not_mounted_here() {
    let fixture = Fixture::new("retired-j-absent");
    for path in RETIRED_J_PATHS {
        let reply = probe(
            fixture.app(),
            matrix_request("GET", path, None),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "GET {path} must not be a console route (got {})",
            reply.status
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "GET {path}: a registered path would name its methods"
        );
        assert!(
            reply.body.is_empty(),
            "GET {path}: the retired row is a closed 404, got {:?}",
            String::from_utf8_lossy(&reply.body)
        );
    }
}

/// **S5 P4: THE DEVICE CHANNEL IS RETIRED FROM THE CONSOLE.** `GET /devices/:id/channel` was the
/// machine's WebSocket channel; the console opens no channel and relays no entry frame now. The
/// path is a plain closed 404 — with no credential, with a bearer, and with a WebSocket upgrade
/// handshake (never a 101): empty body, no `Allow`, no `Location`, and no denial or audit line.
#[tokio::test]
async fn the_retired_device_channel_is_not_mounted_here() {
    let fixture = Fixture::new("retired-device-channel-absent");
    for (label, request) in [
        (
            "anonymous GET",
            Request::builder()
                .method("GET")
                .uri("/devices/abc/channel")
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "bearer GET",
            Request::builder()
                .method("GET")
                .uri("/devices/abc/channel")
                .header(header::AUTHORIZATION, format!("Bearer {}", "cd".repeat(32)))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "WebSocket upgrade",
            Request::builder()
                .method("GET")
                .uri("/devices/abc/channel")
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .expect("a request"),
        ),
    ] {
        let reply = probe(fixture.app(), request, BodyRead::Read).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{label}: the retired device channel is a closed 404"
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "{label}: a registered path would name its methods"
        );
        assert!(
            reply.headers.get(header::LOCATION).is_none(),
            "{label}: the retired route does not redirect"
        );
        assert!(
            reply.headers.get(header::UPGRADE).is_none()
                && reply.headers.get("sec-websocket-accept").is_none(),
            "{label}: no channel is opened"
        );
        assert!(
            reply.body.is_empty(),
            "{label}: the closed answer has no body"
        );
    }
    assert!(
        audit_lines(&fixture).is_empty(),
        "the retired path writes no audit line: {:?}",
        audit_lines(&fixture)
    );
    assert!(
        denial_lines(&fixture).is_empty(),
        "the retired path writes no denial line: {:?}",
        denial_lines(&fixture)
    );
}

/// **C5c-5: THE CONSOLE KEEPS NO BROWSER SESSION.** `/auth`, `/session`, `/logout` and `/join` are
/// retired from the console: the hub entry is where a browser signs in, and `/join` (member
/// redemption) is retired per Q1. Absent from the registered paths, absent from the route doc, and
/// every one answers the closed 404 with no `Allow` header — not a refusal that names methods.
#[tokio::test]
async fn the_retired_session_routes_are_not_mounted_here() {
    const RETIRED: [(&str, &str); 4] = [
        ("POST", "/auth"),
        ("GET", "/session"),
        ("POST", "/logout"),
        ("POST", "/join"),
    ];
    let registered: std::collections::BTreeSet<String> =
        summrise_console::Console::registered_route_paths()
            .into_iter()
            .map(str::to_owned)
            .collect();
    let documented: std::collections::BTreeSet<String> = documented_route_rows()
        .into_iter()
        .map(|row| row.path)
        .collect();
    for (_, path) in RETIRED {
        assert!(
            !registered.contains(path),
            "{path} left the console in C5c-5 but is still registered"
        );
        assert!(
            !documented.contains(path),
            "{path} left the console in C5c-5 but docs/CONSOLE-ROUTES.md still documents it"
        );
    }

    let fixture = Fixture::new("retired-session-routes-absent");
    for (method, path) in RETIRED {
        let body = (method == "POST").then(|| json!({ "token": "00".repeat(32) }));
        let reply = probe(
            fixture.app(),
            matrix_request(method, path, body),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{method} {path} must not be a console route any more"
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "{method} {path}: a registered path would name its methods"
        );
        assert!(
            reply.headers.get(header::LOCATION).is_none(),
            "{method} {path}: a retired route does not redirect"
        );
        assert!(
            reply.headers.get(header::SET_COOKIE).is_none(),
            "{method} {path}: a retired route mints no cookie"
        );
        assert!(
            reply.body.is_empty(),
            "{method} {path}: the closed answer has no body"
        );
    }
}

/// The 34 control pairs over 30 paths that C3b moved to `summrise-control` are gone from this
/// router, not merely undocumented: absent from `Console::registered_route_paths()`, absent from
/// the route doc, and every one answers as a non-route (404 or the page-shaped 303 fallback) with
/// no `Allow` header. The control role mounts them; the console must not keep a shadow copy.
#[tokio::test]
async fn the_moved_control_routes_are_not_mounted_here() {
    const MOVED_PATHS: [&str; 30] = [
        "/principal/assertion",
        "/enroll",
        "/enroll/status",
        "/devices",
        "/grants",
        "/tokens",
        "/tokens/:id",
        "/tokens/:id/rotate",
        "/fleet",
        "/fleet/:id",
        "/fleet/:id/name",
        "/fleet/:id/connections",
        "/fleet/:id/connections/:connection",
        "/fleet/:id/mesh",
        "/mesh",
        "/tools",
        "/workspace",
        "/workspace/policy",
        "/workspace/grants",
        "/workspace/grants/revoke",
        "/workspace/mesh",
        "/members",
        "/members/join-codes",
        "/members/:id/role",
        "/members/:id/remove",
        "/peer/resolve",
        "/workspace/services",
        "/workspace/services/revoke",
        "/workspace/shares",
        "/workspace/shares/revoke",
    ];
    const MOVED_PAIR_COUNT: usize = 34;

    let registered: std::collections::BTreeSet<String> =
        summrise_console::Console::registered_route_paths()
            .into_iter()
            .map(str::to_owned)
            .collect();
    let documented: std::collections::BTreeSet<String> = documented_route_rows()
        .into_iter()
        .map(|row| row.path)
        .collect();
    for path in MOVED_PATHS {
        assert!(
            !registered.contains(path),
            "{path} moved to summrise-control but the console still registers it"
        );
        assert!(
            !documented.contains(path),
            "{path} moved to summrise-control but docs/CONSOLE-ROUTES.md still documents it"
        );
    }
    assert_eq!(
        MOVED_PATHS.len(),
        30,
        "the 34 moved method+path pairs covered {MOVED_PAIR_COUNT} pairs over 30 paths"
    );

    let fixture = Fixture::new("moved-routes-absent");
    for path in MOVED_PATHS {
        let uri = path
            .split('/')
            .map(|segment| match segment {
                ":device" | ":id" | ":connection" => MATRIX_DEVICE,
                other => other,
            })
            .collect::<Vec<_>>()
            .join("/");
        let reply = probe(
            fixture.app(),
            matrix_request("GET", &uri, None),
            BodyRead::Read,
        )
        .await;
        assert!(
            matches!(reply.status, StatusCode::NOT_FOUND | StatusCode::SEE_OTHER),
            "GET {uri} must not be a console route (got {}): moved pairs live in summrise-control",
            reply.status
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "GET {uri}: a registered path would name its methods"
        );
    }
}
