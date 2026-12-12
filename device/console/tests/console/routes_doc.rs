//! the documented-routes matrix against docs/CONSOLE-ROUTES.md.

use crate::common::{
    c1_assertions, http_status, matrix_request, probe, registration_body, shell_flag,
    shell_login_request, signing_key, BodyRead, Fixture, TestServer,
};
use axum::http::header;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

// ---- the documented auth matrix --------------------------------------------------------------
//
// `docs/CONSOLE-ROUTES.md` is the map of this surface: 73 method+path pairs, each with one auth
// class. These tests read that table at compile time and drive every row, so a re-gated route or a
// new row without a probe is a red test instead of a doc that quietly stopped being true.

/// The console's route document, included at compile time: the matrix is the doc's own table, not
/// a copy that could drift from it.
const CONSOLE_ROUTES_DOC: &str = include_str!("../../../../docs/CONSOLE-ROUTES.md");

/// A plausible value for a path parameter: the probe must reach the gate, not a path rejection.
const MATRIX_DEVICE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The auth class one documented row names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Public,
    CredentialInBody,
    OneTimeCode,
    Operator,
    OperatorAdmin,
    OperatorRole,
    OperatorOps,
    OperatorTakeover,
    OperatorPage,
    DeviceToken,
    FleetToken,
    DeviceTokenOrGrant,
    Heartbeat,
    C1Mint,
}

impl Door {
    /// Read one `Auth` cell. Longer phrases are tested first (`device token or grant` contains
    /// `device token`), and a cell no door claims fails the test: a class the doc adds must be
    /// taught to this matrix, never skipped.
    fn from_cell(cell: &str) -> Option<Self> {
        if cell.contains("public") {
            Some(Door::Public)
        } else if cell.contains("C1 mint") {
            Some(Door::C1Mint)
        } else if cell.contains("credential in body") {
            Some(Door::CredentialInBody)
        } else if cell.contains("one-time code in query") {
            Some(Door::OneTimeCode)
        } else if cell.contains("heartbeat") {
            Some(Door::Heartbeat)
        } else if cell.contains("fleet token") {
            Some(Door::FleetToken)
        } else if cell.contains("device token or grant") {
            Some(Door::DeviceTokenOrGrant)
        } else if cell.contains("device token") {
            Some(Door::DeviceToken)
        } else if cell.contains("page gate") {
            Some(Door::OperatorPage)
        } else if cell.contains("ops view grant") {
            Some(Door::OperatorOps)
        } else if cell.contains("takeover") {
            Some(Door::OperatorTakeover)
        } else if cell.contains("operator role") {
            Some(Door::OperatorRole)
        } else if cell.contains("admin") {
            Some(Door::OperatorAdmin)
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
    // The P3-5 routes are flag-gated at load; the matrix must prove them, not their 404 fallback.
    std::env::set_var("SUMMRISE_P3_PRINCIPALS", "1");
    // The C1 mint is flag-gated too; the flag-off half is the test right below.
    let _c1 = c1_assertions(true);
    // The Rust shell mounts only under its flag; the flag-off half is
    // `rust_shell_is_absent_when_its_flag_is_off` below.
    let _shell = shell_flag(true);
    let fixture = Fixture::new("route-auth-matrix");
    let session = fixture.authenticate().await;
    let rows = documented_route_rows();

    // The doc opens by saying how many pairs it describes; the table is the assertion.
    assert_eq!(rows.len(), 73, "the doc names 73 method+path pairs");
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
        if let Some(reason) = exercise_documented_row(&fixture, &session, row).await {
            unverified.push(format!("{}: {reason}", row.label()));
        }
    }
    assert!(
        unverified.is_empty(),
        "UNVERIFIED rows are not done:\n{}",
        unverified.join("\n")
    );
}

/// The flag-off half of the C1 row: the doc still documents it, but the router mounts nothing.
///
/// The path is not merely a handler answering 404: it falls to the console's page-shaped
/// fallback, and a registered path would answer 405 to the wrong method and name its methods in
/// `Allow`. Both are asserted, so "absent" means absent from the router.
#[tokio::test]
async fn the_c1_mint_row_is_absent_when_its_flag_is_off() {
    let _c1 = c1_assertions(false);
    let fixture = Fixture::new("route-auth-matrix-c1-off");
    let row = documented_route_rows()
        .into_iter()
        .find(|row| row.door == Door::C1Mint)
        .expect("the doc names the C1 mint");
    for method in ["POST", "PUT"] {
        let reply = probe(
            fixture.app(),
            matrix_request(method, &row.uri(), None, None),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::SEE_OTHER,
            "{} {method} is not a route",
            row.label()
        );
        assert_eq!(
            reply
                .headers
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/#principal/assertion"),
            "{} {method} falls to the page fallback",
            row.label()
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "{} {method}: a registered path would name its methods",
            row.label()
        );
    }
}

/// Drive one documented row. Every branch asserts the class the doc names; a row that cannot be
/// exercised in-process returns the reason instead of passing silently.
async fn exercise_documented_row(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
) -> Option<&'static str> {
    let uri = row.uri();
    match row.door {
        Door::Public => verify_public(fixture, row, &uri).await,
        Door::CredentialInBody => verify_credential_in_body(fixture, row).await,
        Door::OneTimeCode => verify_one_time_code(fixture, row, &uri).await,
        Door::Operator
        | Door::OperatorAdmin
        | Door::OperatorOps
        | Door::OperatorTakeover
        | Door::OperatorPage
        | Door::Heartbeat => verify_operator(fixture, session, row, &uri).await,
        Door::OperatorRole => verify_operator_role(fixture, session, row, &uri).await,
        Door::DeviceToken => verify_device_token(fixture, session, row, &uri).await,
        Door::FleetToken | Door::DeviceTokenOrGrant => {
            verify_mcp_door(fixture, session, row, &uri).await
        }
        Door::C1Mint => verify_c1_mint(fixture, session, row, &uri).await,
    }
}

/// A public row answers without any credential, and answers the shape the doc promises.
async fn verify_public(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let reply = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, None),
        BodyRead::Read,
    )
    .await;
    match row.path.as_str() {
        "/next" => {
            // The doc said 302; the shim is `Redirect::to`, which is 303 See Other (the doc is
            // fixed with this evidence).
            assert_eq!(
                reply.status,
                StatusCode::SEE_OTHER,
                "{} goes home",
                row.label()
            );
            assert_eq!(
                reply
                    .headers
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok()),
                Some("/"),
                "{}",
                row.label()
            );
        }
        "/" | "/app" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let page = String::from_utf8(reply.body).expect("the page is UTF-8");
            assert!(
                page.contains("id=\"root\""),
                "{} is the React workspace",
                row.label()
            );
        }
        "/favicon.ico" | "/assets/icon.png" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert_eq!(
                reply
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some("image/png"),
                "{}",
                row.label()
            );
            assert!(
                reply.body.starts_with(b"\x89PNG"),
                "{} is a PNG",
                row.label()
            );
            if row.path == "/assets/icon.png" {
                // The icon handler sets a day-long public cache, but the console-wide `no_store`
                // layer is the last word (the doc said `public, max-age=86400`; behavior wins).
                assert_eq!(
                    reply
                        .headers
                        .get(header::CACHE_CONTROL)
                        .and_then(|value| value.to_str().ok()),
                    Some("no-store"),
                    "the console-wide layer owns the icon's cache too"
                );
            }
        }
        "/health" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let health = reply.json();
            for field in [
                "status",
                "devices",
                "online",
                "uptime_s",
                "access_configured",
                "max_queued_frames",
                "version",
            ] {
                assert!(
                    health.get(field).is_some(),
                    "/health names {field}: {health}"
                );
            }
        }
        "/session" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let probe_body = reply.json();
            assert_eq!(
                probe_body["authenticated"],
                json!(false),
                "{} says who nobody is",
                row.label()
            );
            assert_eq!(probe_body["access"]["configured"], json!(false));
            assert_eq!(probe_body["access"]["header"], json!(false));
        }
        "/ops/health" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert!(
                reply.json().is_object(),
                "{} is a JSON diagnostic",
                row.label()
            );
        }
        "/shell" => {
            // The signed-out shell: the token form, and nothing a session would know — no
            // csrf field exists before a session does (the signed-in half is the shell tests).
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert!(
                reply
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.contains("text/html")),
                "{} is HTML",
                row.label()
            );
            let page = String::from_utf8(reply.body).expect("the shell is UTF-8");
            assert!(
                page.contains("<title>Summrise console</title>"),
                "{} is the shell document",
                row.label()
            );
            assert!(
                page.contains("name=\"token\""),
                "{} carries the sign-in form",
                row.label()
            );
            assert!(
                !page.contains("name=\"csrf\""),
                "{} names no csrf field while signed out",
                row.label()
            );
        }
        other => panic!("a public row with no probe: {other}"),
    }
    None
}

/// A credential-in-body row needs no session, but a bad body is refused, never accepted.
async fn verify_credential_in_body(fixture: &Fixture, row: &DocRow) -> Option<&'static str> {
    match row.path.as_str() {
        "/auth" => {
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/auth", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                empty.status,
                StatusCode::UNAUTHORIZED,
                "{} refuses an empty credential",
                row.label()
            );
            let wrong = probe(
                fixture.app(),
                matrix_request(
                    "POST",
                    "/auth",
                    None,
                    Some(json!({ "token": "00".repeat(32) })),
                ),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                wrong.status,
                StatusCode::UNAUTHORIZED,
                "{} refuses a bad operator token",
                row.label()
            );
            assert_eq!(
                wrong.json()["error"],
                json!("unauthorized"),
                "{}",
                row.label()
            );
        }
        "/devices" => {
            // The body IS the credential: no session exists yet. An empty body is refused by the
            // shape, a well-shaped one by the signature, and a correctly signed one by the
            // one-time code. None of them mints a device.
            let key = signing_key(0x77);
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                empty.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{} refuses an empty body",
                row.label()
            );

            let mut bad_signature = registration_body(&key, &"0".repeat(64), fixture.now_ms());
            bad_signature["signature"] = json!("00".repeat(64));
            let refused = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(bad_signature)),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{} refuses a bad signature",
                row.label()
            );
            assert_eq!(
                refused.json()["error"],
                json!("bad_signature"),
                "{}",
                row.label()
            );

            let unknown_code = registration_body(&key, &"0".repeat(64), fixture.now_ms());
            let refused = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(unknown_code)),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{} refuses an unknown one-time code",
                row.label()
            );
            assert_eq!(
                refused.json()["error"],
                json!("unknown_code"),
                "{}",
                row.label()
            );
        }
        "/join" => {
            // The join code is the credential: no session exists yet, and a missing or unknown
            // code mints no principal.
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/join", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert!(
                empty.status.is_client_error(),
                "{} refuses a missing code",
                row.label()
            );
            let unknown = probe(
                fixture.app(),
                matrix_request(
                    "POST",
                    "/join",
                    None,
                    Some(json!({ "code": "00".repeat(32) })),
                ),
                BodyRead::Read,
            )
            .await;
            assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", row.label());
            assert_eq!(unknown.json()["error"], json!("join_code_denied"));
        }
        "/shell/auth" => {
            // The shell form's credential, in the form's own encoding: an empty or wrong token
            // is refused as a credential, never accepted, and mints no cookie. The origin half
            // of the predicate is `shell_login_origin_gate_refuses_cross_origin_and_named_fetch_sites`.
            for (label, form) in [
                ("an empty form", "".to_owned()),
                ("a wrong token", format!("token={}", "00".repeat(32))),
            ] {
                let reply = probe(
                    fixture.app(),
                    shell_login_request(&form, None, None),
                    BodyRead::Read,
                )
                .await;
                assert_eq!(
                    reply.status,
                    StatusCode::UNAUTHORIZED,
                    "{} refuses {label}",
                    row.label()
                );
                assert_eq!(
                    reply.json()["error"],
                    json!("unauthorized"),
                    "{} refuses {label} as a credential, not as an origin",
                    row.label()
                );
                assert!(
                    reply.headers.get(header::SET_COOKIE).is_none(),
                    "{} sets no cookie for {label}",
                    row.label()
                );
            }
        }
        other => panic!("a credential-in-body row with no probe: {other}"),
    }
    None
}

/// The one-time-code row: no code goes home, an unknown code is a 401.
async fn verify_one_time_code(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let no_code = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        no_code.status,
        StatusCode::SEE_OTHER,
        "{} with no code goes home",
        row.label()
    );
    assert_eq!(
        no_code
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/"),
        "{}",
        row.label()
    );

    let unknown = probe(
        fixture.app(),
        matrix_request(
            row.method,
            &format!("{uri}?code={}", "0".repeat(64)),
            None,
            None,
        ),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an unknown code",
        row.label()
    );
    None
}

/// The body a signed-in probe sends: the real shape where the handler reads one, `{}` elsewhere.
fn operator_body(row: &DocRow) -> Option<Value> {
    match row.path.as_str() {
        "/workspace/policy" => Some(json!({ "policy": "open" })),
        "/workspace/grants" => Some(json!({ "device_id": MATRIX_DEVICE })),
        "/grants" => Some(json!({ "device_id": MATRIX_DEVICE, "tools": [], "expires_in_s": 60 })),
        "/mcp" => Some(json!({ "device_id": MATRIX_DEVICE, "request": {} })),
        _ if row.method == "POST" => Some(json!({})),
        _ => None,
    }
}

/// An `OperatorSession` row: anonymous is 401, and a real session is not refused as anonymous.
async fn verify_operator(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    // The SSE answers never end: their row is proven at the status line, not by reading.
    let read = if matches!(
        row.path.as_str(),
        "/events" | "/ops/events" | "/terminal/:device/:session/stream"
    ) {
        BodyRead::Drop
    } else {
        BodyRead::Read
    };

    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    // `/logout` ends the session it is given: hand it a fresh one so the rows after it still run.
    let session = if row.path == "/logout" {
        fixture.authenticate().await
    } else {
        session.to_owned()
    };
    let signed_in = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(&session), operator_body(row)),
        read,
    )
    .await;
    assert_ne!(
        signed_in.status,
        StatusCode::UNAUTHORIZED,
        "{} accepts an operator session (got {})",
        row.label(),
        signed_in.status
    );
    if row.door == Door::OperatorAdmin {
        // This workspace's principal is its admin; the doc's second line must not refuse it.
        assert_ne!(
            signed_in.status,
            StatusCode::FORBIDDEN,
            "{} passes the admin line for this workspace's admin (got {})",
            row.label(),
            signed_in.status
        );
    }
    None
}

/// A row that needs the operator role: a member session is authenticated but read-only.
///
/// The member is a real one: a join code minted by the admin session, spent on `/join`.
async fn verify_operator_role(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let read = if matches!(row.path.as_str(), "/terminal/:device/:session/stream") {
        BodyRead::Drop
    } else {
        BodyRead::Read
    };
    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    let admin = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(session), operator_body(row)),
        read,
    )
    .await;
    assert_ne!(
        admin.status,
        StatusCode::UNAUTHORIZED,
        "{} accepts a session (got {})",
        row.label(),
        admin.status
    );

    // Read-only is not enough for a service call: the operator line answers 403.
    let member = fixture.member_session().await;
    let refused = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(&member), operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::FORBIDDEN,
        "{} refuses a member session (got {})",
        row.label(),
        refused.status
    );
    None
}

/// A device-token row: the channel takes a machine's token, so an operator session is refused too.
///
/// The channel is a real WebSocket upgrade, which a tower `oneshot` cannot carry (axum's extractor
/// needs hyper's upgrade state): this is the one row driven over a loopback listener.
async fn verify_device_token(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let server = TestServer::start(&fixture.console).await;
    for (credential, bearer) in [
        ("no credential", None),
        ("an operator session", Some(session)),
    ] {
        let mut request = format!("ws://{}{uri}", server.addr)
            .into_client_request()
            .expect("a websocket request");
        if let Some(token) = bearer {
            request.headers_mut().insert(
                tungstenite::http::header::AUTHORIZATION,
                format!("Bearer {token}").parse().expect("a header value"),
            );
        }
        let error = tokio_tungstenite::connect_async(request)
            .await
            .expect_err("a bad credential is refused before the upgrade");
        assert_eq!(
            http_status(&error),
            Some(401),
            "{} refuses {credential}: the channel takes a device token",
            row.label()
        );
    }
    None
}

/// An MCP door: no bearer and an operator session are both refused; these doors take a
/// device/fleet token (or a grant).
async fn verify_mcp_door(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    for (credential, bearer) in [("no bearer", None), ("an operator session", Some(session))] {
        let reply = probe(
            fixture.app(),
            matrix_request("POST", uri, bearer, Some(json!({}))),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "{} refuses {credential}: it takes a device/fleet token",
            row.label()
        );
    }
    None
}

/// The C1 mint row: the gate takes one authority, and only a verified caller reaches the handler.
///
/// The flag-on half lives here; the flag-off half is
/// [`the_c1_mint_row_is_absent_when_its_flag_is_off`]. The token half of the dual read is proved in
/// `workspace.rs` (`a_token_backed_request_projects_its_services_and_a_session_omits_them`).
async fn verify_c1_mint(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, Some(json!({}))),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    // A session passes the gate; the empty mint body is then refused by its shape, never as
    // anonymous.
    let signed_in = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(session), Some(json!({}))),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        signed_in.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{} accepts a session and refuses an empty mint body: {}",
        row.label(),
        signed_in.json()
    );
    None
}

/// The router's method set per path is the doc's too: an undocumented method is a 405 whose
/// `Allow` header names exactly the documented ones. Together with the matrix above (every doc row
/// is registered) this pins the 73 pairs as a set, not just a count.
#[tokio::test]
async fn the_router_has_exactly_the_documented_methods_for_each_path() {
    let _c1 = c1_assertions(true);
    let _shell = shell_flag(true);
    let fixture = Fixture::new("route-method-matrix");
    let session = fixture.authenticate().await;
    let rows = documented_route_rows();

    let mut documented: std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<&'static str>,
    > = std::collections::BTreeMap::new();
    for row in &rows {
        documented.entry(row.uri()).or_default().insert(row.method);
    }

    let mut unverified = Vec::new();
    for (uri, methods) in &documented {
        if uri.starts_with("/ops/") && uri.as_str() != "/ops/health" {
            // The ops capability gate answers every /ops/* method before the router can report a
            // 405, and its stream mode is process-global environment in this test binary: no
            // in-process probe can ask the router here.
            unverified.push(format!(
                "PUT {uri}: the ops gate answers before method matching"
            ));
            continue;
        }
        // `/events` is wrapped by the page operator gate for every method, so the wrong-method
        // probe needs a session to reach the router's 405.
        let request = if uri.as_str() == "/events" {
            matrix_request("PUT", uri, Some(&session), None)
        } else {
            matrix_request("PUT", uri, None, None)
        };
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

    let expected_unverified: Vec<String> = documented
        .keys()
        .filter(|uri| uri.starts_with("/ops/") && uri.as_str() != "/ops/health")
        .map(|uri| format!("PUT {uri}: the ops gate answers before method matching"))
        .collect();
    assert_eq!(
        unverified, expected_unverified,
        "only the gated ops paths stay unproven"
    );
}

/// The router is the list: every path the two routers register is in the doc. The runtime probes
/// above prove the other direction, so together the doc and the routers name the same pairs.
#[test]
fn every_registered_route_path_is_documented() {
    /// The value of the private `assertion::MINT_PATH`, read from its own source: the mint is
    /// mounted through that constant behind a flag, so a literal scan cannot see it otherwise.
    fn c1_mint_path() -> &'static str {
        const SOURCE: &str = include_str!("../../src/assertion.rs");
        const MARKER: &str = "const MINT_PATH: &str = \"";
        let start = SOURCE.find(MARKER).expect("assertion.rs defines MINT_PATH") + MARKER.len();
        let end = start + SOURCE[start..].find('"').expect("a closed literal");
        &SOURCE[start..end]
    }

    /// One of the shell module's three path constants, read from `http/shell.rs` the same way:
    /// the shell routes are mounted through those constants behind their flag, in this file's
    /// sibling module, so a literal scan of `http.rs` alone cannot see them either.
    fn shell_path(name: &str) -> String {
        const SOURCE: &str = include_str!("../../src/http/shell.rs");
        let marker = format!("const {name}: &str = \"");
        let start = SOURCE
            .find(&marker)
            .unwrap_or_else(|| panic!("shell.rs defines {name}"))
            + marker.len();
        let end = start + SOURCE[start..].find('"').expect("a closed literal");
        SOURCE[start..end].to_owned()
    }

    fn registered_paths(source: &str) -> std::collections::BTreeSet<String> {
        let mut paths = std::collections::BTreeSet::new();
        let mut rest = source;
        while let Some(index) = rest.find(".route(") {
            rest = rest[index + ".route(".len()..].trim_start();
            if rest.starts_with("assertion::MINT_PATH") {
                // Flag-gated: mounted only when `SUMMRISE_C1_ASSERTIONS=1`. The runtime halves are
                // `every_documented_route_enforces_its_documented_auth_class` (on) and
                // `the_c1_mint_row_is_absent_when_its_flag_is_off` (off).
                paths.insert(c1_mint_path().to_owned());
            } else if let Some(shell_rest) = rest.strip_prefix("shell::") {
                // Flag-gated: mounted only when `SUMMRISE_CONSOLE_RUST_PAGE=1`. The runtime
                // halves are `every_documented_route_enforces_its_documented_auth_class` (on)
                // and `rust_shell_is_absent_when_its_flag_is_off` (off).
                for name in ["SHELL_PATH", "SHELL_LOGIN_PATH", "SHELL_LOGOUT_PATH"] {
                    if shell_rest.starts_with(name) {
                        paths.insert(shell_path(name));
                    }
                }
            } else if let Some(literal) = rest.strip_prefix('"') {
                let end = literal.find('"').expect("a closed path literal");
                paths.insert(literal[..end].to_owned());
            }
        }
        paths
    }

    let control = registered_paths(include_str!("../../src/http.rs"));
    let page = registered_paths(include_str!("../../../console-page/src/lib.rs"));
    let registered: std::collections::BTreeSet<String> = control.union(&page).cloned().collect();
    let documented: std::collections::BTreeSet<String> = documented_route_rows()
        .into_iter()
        .map(|row| row.path)
        .collect();
    assert_eq!(
        registered, documented,
        "the routers and docs/CONSOLE-ROUTES.md name the same paths"
    );
    assert_eq!(registered.len(), 69, "73 method+path pairs over 69 paths");
}
