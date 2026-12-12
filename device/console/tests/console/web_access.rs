//! the web surface: sign-in, sessions, access headers and served pages.

use crate::common::{
    answer, answer_error, audit_lines, c1_assertions, connected_device, from_peer, get,
    get_with_cookie, hex, next_json, post_json, post_json_bearer, post_token, router_env, send,
    send_bytes, send_text, send_with_headers, sign_in_cookie, signing_key, Fixture, TestServer,
    ACCESS_AUDIENCE, ACCESS_ISSUER, MINUTE_MS, OPERATOR_TOKEN,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;
use summrise_console::LoginCode;
use summrise_console::ACCESS_HEADER;
use tower::ServiceExt;

const ACCESS_KEY_PEM: &str = include_str!("../fixtures/access-test-key.pem");

/// The header a configured reverse proxy sets after it authenticated the operator.
fn forwarded_user(request: Request<Body>, login: &str) -> Request<Body> {
    let (mut parts, body) = request.into_parts();
    parts.headers.insert(
        "x-forwarded-user",
        login.parse().expect("the login is a header value"),
    );
    Request::from_parts(parts, body)
}

// ---- the root and the login link ----------------------------------------------------------------

#[tokio::test]
async fn the_root_is_the_react_workspace_unless_a_login_code_is_riding_on_it() {
    let fixture = Fixture::new("root-react");

    let (status, _, page) = send_text(fixture.app(), get("/", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("id=\"root\""),
        "the root is the React workspace"
    );

    // `--login-link` puts a one-time code in the query; the `/next` shim redeems it, so that
    // request must keep going there with the query intact.
    let (status, headers, _) = send_text(fixture.app(), get("/?code=one-time", None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/next?code=one-time")
    );
}

#[tokio::test]
async fn the_served_tool_catalogue_is_the_registry() {
    // The page fetches /tools instead of carrying a copy; this is the route it fetches. The list must be
    // the device's own registry — 38 tools, same order, same sentences — or the grant form would offer
    // a surface the device does not have (or miss one it does).
    let fixture = Fixture::new("page-tools");
    let session = fixture.authenticate().await;
    let (status, tools) = send(fixture.app(), get("/tools", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let served: Vec<&str> = tools
        .as_array()
        .expect("a list")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    let declared: Vec<&str> = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| tool.name)
        .collect();
    assert_eq!(served, declared, "the console serves the device's registry");
    for tool in tools.as_array().expect("a list") {
        let name = tool["name"].as_str().expect("a name");
        let expected = summrise_core::registry::tool(name).expect("the tool is in the registry");
        assert_eq!(tool["description"], expected.description, "{name}");
        assert_eq!(tool["destructive"], expected.destructive, "{name}");
    }

    // The React page fetches this route; there is no second copy of the registry in the console.
}

#[tokio::test]
async fn the_tool_catalogue_is_not_served_without_an_operator() {
    let fixture = Fixture::new("page-tools-gate");
    let (status, _) = send(fixture.app(), get("/tools", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_react_page_is_served_as_one_embedded_html_file() {
    let fixture = Fixture::new("page-react");
    // `/app` is the React page during the migration; it is one file and carries no data of its own.
    let (status, _, page) = send_text(fixture.app(), get("/app", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("id=\"root\""));
    assert!(page.contains("<title>Summrise console"));
}

#[tokio::test]
async fn the_session_probe_says_what_it_made_of_the_access_header() {
    let fixture = Fixture::new("session-access-report");

    let (status, body) = send(fixture.app(), get("/session", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["access"]["configured"], false);
    assert_eq!(body["access"]["header"], false);

    // A header that is present but cannot be verified must not read as "no header": the page's
    // sentence differs, and so does the thing the operator should do about it.
    let request = Request::builder()
        .method("GET")
        .uri("/session")
        .header("cf-access-jwt-assertion", "not-a-jwt")
        .body(Body::empty())
        .expect("the request builds");
    let (status, body) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access"]["configured"], false);
    assert_eq!(body["access"]["header"], true);
}

/// Cloudflare Access is the identity in front of the console. An operator the edge already
/// authenticated was never given a token to type, so a verified header on the login-link shim must
/// mint the same session cookie the React page reads.
#[tokio::test]
async fn a_verified_access_request_signs_in_without_a_token() {
    let fixture = Fixture::with_access("access-sign-in");
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");

    let (status, headers, _) = send_text(fixture.app(), request).await;

    assert_eq!(status, StatusCode::SEE_OTHER);
    let cookie = headers
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("the answer sets the session it just minted");
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
}

/// Signing out behind Access has to end the edge's session too: the page cannot, so a request that
/// carried an Access assertion is answered with the edge's logout URL. A token-or-cookie-only
/// sign-out gets `null` even on an Access-configured console: the edge never owned that session, and
/// Cloudflare's logout would be a dead end. Without Access there is no edge session at all.
#[tokio::test]
async fn signing_out_names_the_edge_logout_only_when_the_request_carried_access() {
    let with_edge = Fixture::with_access("sign-out-edge");
    let cookie = sign_in_cookie(&with_edge).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(with_edge.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    let url = body["access_logout"]
        .as_str()
        .expect("the edge logout is named");
    assert!(url.ends_with("/cdn-cgi/access/logout"), "{url}");

    // The same console, the same Access configuration, but this sign-out carries a session alone: it
    // never came through the edge, so the answer must not name an edge session to end.
    let cookie = sign_in_cookie(&with_edge).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(with_edge.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    assert!(body["access_logout"].is_null(), "{body}");

    let plain = Fixture::new("sign-out-plain");
    let cookie = sign_in_cookie(&plain).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(plain.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    assert!(body["access_logout"].is_null(), "{body}");
}

/// The middleware mints only for GET `/next`; a POST carrying a verified Access header is not an
/// identity. The old page's test for this died with the page, and the guard it proved is still live.
#[tokio::test]
async fn a_post_carrying_only_an_access_header_mints_nothing() {
    let fixture = Fixture::with_access("access-post");
    let request = Request::builder()
        .method("POST")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");

    let (_, headers, _) = send_text(fixture.app(), request).await;

    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a POST must not mint a session"
    );
}

/// A header that does not verify is not an identity: the request goes to the React page signed out,
/// and nothing is minted for whoever sent it.
#[tokio::test]
async fn an_access_header_that_does_not_verify_signs_nothing_in() {
    let fixture = Fixture::with_access("access-refused");
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, "not-a-jwt")
        .body(Body::empty())
        .expect("the request builds");

    let (status, headers, _) = send_text(fixture.app(), request).await;

    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/")
    );
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a refused identity mints nothing"
    );
}

/// `--login-link` prints `<page>?code=…` and promises two minutes' way in. The page has to spend
/// that code, or the only recovery left when Access misbehaves is a secret in a file on the host.
#[tokio::test]
async fn an_unknown_path_is_a_plain_404() {
    let fixture = Fixture::new("not-found");
    // Unauthenticated: the 404 is the same answer whoever asks, so a typo never becomes a login wall.
    let (status, headers, body) = send_text(fixture.app(), get("/next/no-such-page", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        None,
        "there is no fallback page: {body}"
    );
    assert!(body.is_empty(), "the path is not echoed: {body}");
}

#[tokio::test]
async fn a_login_link_code_signs_in_exactly_once() {
    let fixture = Fixture::new("login-link");
    let code = LoginCode {
        code: "a".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");
    let uri = format!("/next?code={}", code.code);

    let (status, headers, _) = send_text(fixture.app(), get(&uri, None)).await;

    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "a link signs in and redirects"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/"),
        "the code leaves the URL with the redirect, and the React page is where it lands"
    );
    let cookie = headers
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("the link mints a session");
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    let pair = cookie.split(';').next().expect("the name=value pair");

    // The session the link bought is an operator session, not just a cookie: the probe says so.
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", pair)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    // A link is one use: a second visit says so instead of minting another session.
    let (status, headers, _) = send_text(fixture.app(), get(&uri, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::SET_COOKIE).is_none());
}

/// A code that does not match is refused like an expired one, and no session is minted.
#[tokio::test]
async fn a_login_link_that_does_not_match_is_refused() {
    let fixture = Fixture::new("login-link-refused");
    let code = LoginCode {
        code: "b".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");

    let (status, headers, body) =
        send_text(fixture.app(), get("/next?code=not-the-code", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("not accepted"), "{body}");
    assert!(headers.get(header::SET_COOKIE).is_none());
}

/// `/session` is a probe a client can call with the sign-in cookie; before this it could only see a
/// bearer token, so `via: "session"` was unreachable and a signed-in browser read as signed out.
#[tokio::test]
async fn the_session_probe_sees_a_sign_in_cookie() {
    let fixture = Fixture::new("session-probe-cookie");
    let cookie = sign_in_cookie(&fixture).await;
    let request = Request::builder()
        .method("GET")
        .uri("/session")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("the request builds");

    let (status, body) = send(fixture.app(), request).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["via"], "session");
}

/// Every way in leaves an audit line naming the way, and nothing about the credential. The console
/// could not previously answer "did the edge deliver the header?" from its own record — a question
/// that cost an operator an hour when the old page fell back to the token box.
#[tokio::test]
async fn each_way_in_writes_an_auth_line() {
    let fixture = Fixture::with_access("auth-audit");

    // 1. Cloudflare Access: a verified assertion and no cookie.
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");
    send_text(fixture.app(), request).await;

    // 2. The API's token exchange, whose session then reads the log.
    let session = fixture.authenticate().await;

    // 3. A `--login-link` code.
    let code = LoginCode {
        code: "f".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");
    send_text(
        fixture.app(),
        get(&format!("/next?code={}", code.code), None),
    )
    .await;

    let (status, rows) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let details: Vec<&str> = rows
        .as_array()
        .expect("the audit is a list")
        .iter()
        .filter(|row| row["kind"] == "auth")
        .filter_map(|row| row["detail"].as_str())
        .collect();

    for way in ["access", "token", "login-link"] {
        assert!(
            details.contains(&way),
            "a {way} sign-in is in the audit: {details:?}"
        );
    }
    // The row names the way in, never the secret it came with.
    let text = rows.to_string();
    assert!(!text.contains(&hex(&OPERATOR_TOKEN)), "{text}");
    assert!(!text.contains(&code.code), "{text}");
}

/// `/health` is what a supervisor and a human check first; whether Access is configured is the fact
/// that explains why the page behaves the way it does, and it is not a secret.
#[tokio::test]
async fn health_says_whether_access_is_configured() {
    let plain = Fixture::new("health-no-access");
    let (status, body) = send(plain.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access_configured"], false);

    let trusted = Fixture::with_access("health-access");
    let (status, body) = send(trusted.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access_configured"], true);
}

/// The page reads `features.service_uri` from this answer to decide whether the aggregate `device`
/// argument accepts `mcp://<service>` (ADR `arch-a3-namespace-design.md` N3). It is a versioned
/// capability number, not a boolean: `1` is the first version, and a page ignores a number it does
/// not know. An answer without the member is the older-console path, which the page's own test
/// covers (`App.test.tsx`, "sends the bare service name when the console does not advertise the
/// URI capability").
#[tokio::test]
async fn health_advertises_the_service_uri_capability() {
    // The P4 router flag adds an optional member to this same answer; hold the process-wide
    // lock so this test pins the flag-off shape whatever else runs in parallel.
    let _env = router_env();
    // The C1 mint flag is process-wide too: a parallel suite may hold it on (adding the
    // `assertion` member), so this test pins it off under its own lock rather than
    // asserting the whole features object.
    let _c1 = c1_assertions(false);
    let fixture = Fixture::new("health-features");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    for (field, want) in [
        ("service_uri", 1),
        ("cutover", 0),
        ("data_plane", 0),
        ("presence_view", 1),
        ("control_ack", 1),
    ] {
        assert_eq!(
            body["features"][field],
            json!(want),
            "the page compares the versioned number for {field}: {body}"
        );
    }
    assert!(
        body["features"].get("resolve").is_none(),
        "the router member stays absent while its flag is explicitly off: {body}"
    );
    // Adding a member is the compatible direction: every field an older client reads is still
    // there, under the same name.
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
            body.get(field).is_some(),
            "the older field {field} is gone: {body}"
        );
    }
}

/// P4-4: `features.resolve` is the router's capability member - present as the versioned number
/// `1` only while `SUMMRISE_P4_ROUTER` is exactly `1`, absent otherwise. A page that does not see
/// it keeps today's behavior, and `service_uri` is unaffected either way.
#[tokio::test]
async fn the_health_capability_is_absent_only_when_the_flag_is_explicitly_zero() {
    let env = router_env();
    let fixture = Fixture::new("health-resolve-feature");
    let features = || async {
        let (status, body) = send(fixture.app(), get("/health", None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["features"].clone()
    };

    env.set(false);
    let off = features().await;
    assert!(
        off.get("resolve").is_none(),
        "an explicit `0` advertises no router capability: {off}"
    );
    assert_eq!(off["service_uri"], json!(1));

    env.set(true);
    let on = features().await;
    assert_eq!(on["resolve"], json!(1), "the flag on advertises it: {on}");
    assert_eq!(on["service_uri"], json!(1));

    // The door's own parse: anything but exactly `0` is on, unset included.
    std::env::set_var("SUMMRISE_P4_ROUTER", "true");
    let truthy = features().await;
    assert_eq!(truthy["resolve"], json!(1), "\"true\" is not `0`: {truthy}");
    std::env::remove_var("SUMMRISE_P4_ROUTER");
    let unset = features().await;
    assert!(
        unset.get("resolve") == Some(&json!(1)),
        "unset is the default-on state: {unset}"
    );
}

/// C1: `features.assertion` is the page's capability member for the holder start - present as the
/// versioned number `1` only while `SUMMRISE_C1_ASSERTIONS` is on (the mint route is mounted), and
/// absent otherwise. A page that does not see it never starts a holder, so the default console
/// keeps its cookie path byte for byte.
#[tokio::test]
async fn health_advertises_the_principal_assertion_capability() {
    let off = c1_assertions(false);
    let fixture = Fixture::new("health-assertion-feature-off");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["features"].get("assertion").is_none(),
        "the flag off advertises no assertion capability: {body}"
    );
    assert_eq!(body["features"]["service_uri"], json!(1));
    drop(fixture);
    drop(off);

    let _on = c1_assertions(true);
    let fixture = Fixture::new("health-assertion-feature-on");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["features"]["assertion"],
        json!(1),
        "the flag on advertises it: {body}"
    );
}

#[tokio::test]
async fn the_session_store_keeps_at_most_thirty_two_sessions() {
    let fixture = Fixture::new("session-cap");
    let mut newest = String::new();
    for _ in 0..=32 {
        let (status, headers, _) = send_text(
            fixture.app(),
            post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        newest = headers
            .get(header::SET_COOKIE)
            .expect("a session cookie")
            .to_str()
            .expect("a cookie is ASCII")
            .to_owned();
    }

    let text = fs::read_to_string(fixture.config.data.join("sessions.json"))
        .expect("the sessions file is written");
    let rows: Vec<Value> = serde_json::from_str(&text).expect("the file is JSON");
    assert_eq!(rows.len(), 32, "the store is bounded");

    let cookie = newest.split(';').next().expect("the name=value pair");
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(
        probe["authenticated"],
        json!(true),
        "the newest session is the one kept: {body}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_session_file_is_readable_only_by_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("session-mode");
    let _ = sign_in_cookie(&fixture).await;

    let mode = fs::metadata(fixture.config.data.join("sessions.json"))
        .expect("the sessions file exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "a session hash is credential-grade");
}

/// A one-time code must not outlive itself in the recovery copy: minting a second link must not
/// leave the first code on disk, and spending one must clear a leftover copy from an older build.
#[tokio::test]
async fn a_login_code_leaves_no_recovery_copy() {
    let fixture = Fixture::new("login-code-backup");
    let data = &fixture.config.data;
    let first = LoginCode {
        code: "d".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    let second = LoginCode {
        code: "e".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(data, &first).expect("the first code is written");
    summrise_console::write_login_code(data, &second).expect("the second code is written");

    let backup = data.join("login.json.bak");
    assert!(
        !backup.exists(),
        "the previous code must not survive in a copy"
    );

    fs::write(&backup, "a leftover from an older build").expect("the leftover exists");
    let (status, _, _) = send_text(
        fixture.app(),
        get(&format!("/next?code={}", second.code), None),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(!backup.exists(), "spending the code removes the copy too");
}

#[tokio::test]
async fn no_console_answer_is_cacheable() {
    // A cached page outlives a deploy and a cached `/session` outlives a login: both were possible
    // while these routes carried no `Cache-Control`.
    let fixture = Fixture::new("no-store");

    // The page is HTML, so it is read off the response rather than through the JSON helper.
    let response = fixture
        .app()
        .oneshot(get("/", None))
        .await
        .expect("the page is served");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "the page is the build, and a cached copy outlives a deploy"
    );

    // The login-link shim is an answer too, and a cached redirect outlives the code it spends.
    let shim = fixture
        .app()
        .oneshot(get("/next", None))
        .await
        .expect("the shim is served");
    assert_eq!(shim.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        shim.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );

    for (uri, request) in [
        ("/session", get("/session", None)),
        ("/health", get("/health", None)),
    ] {
        let (status, headers, _) = send_with_headers(fixture.app(), request).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{uri} is an answer for one request"
        );
    }
}

#[tokio::test]
async fn the_fleet_namespace_is_the_operators_and_the_device_namespace_is_not() {
    let fixture = Fixture::new("fleet-split");
    let key = signing_key(0x11);
    let (id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;

    let (status, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list.as_array()
            .expect("a list")
            .iter()
            .any(|device| device["id"] == json!(id)),
        "the operator's list is under /fleet: {list}"
    );

    // `/devices` is the device namespace: a registration POST and a channel. An operator GET there
    // is not a route — and, more to the point, it is inside Cloudflare Access's bypass prefix, so
    // the page must never call it with an operator identity.
    let (status, _) = send(fixture.app(), get("/devices", Some(&session))).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/name"),
            &session,
            json!({ "name": "the renamed canary" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    assert_eq!(renamed["name"], json!("the renamed canary"));

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert!(
        list.as_array()
            .expect("a list")
            .iter()
            .all(|device| device["id"] != json!(id)),
        "the removed device is gone from the fleet list"
    );
}

#[tokio::test]
async fn a_saved_connection_is_per_device_and_carries_no_credential() {
    let fixture = Fixture::new("saved-connections");
    let key = signing_key(0x21);
    let (id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;

    let (status, saved) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/connections"),
            &session,
            json!({
                "name": "the db host",
                "kind": "ssh",
                "host": "db.internal",
                "port": 22,
                "user": "operator"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "save: {saved}");
    let connection_id = saved["id"].as_str().expect("an id").to_owned();
    assert_eq!(saved["host"], json!("db.internal"));

    // A preset that cannot become a session is refused now, not when the operator is waiting for a
    // prompt: an ssh preset with no host is the shape the device would reject later.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/connections"),
            &session,
            json!({ "name": "no host", "kind": "ssh", "port": 22, "user": "operator" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A device that does not exist has no list to read or write.
    let (status, _) = send(
        fixture.app(),
        get("/fleet/not-a-device/connections", Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, list) = send(
        fixture.app(),
        get(&format!("/fleet/{id}/connections"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1, "{list}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{id}/connections/{connection_id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(
        fixture.app(),
        get(&format!("/fleet/{id}/connections"), Some(&session)),
    )
    .await;
    assert!(list.as_array().expect("a list").is_empty(), "{list}");
}

/// The manual UI canary: serves the real page with one registered device and prints the URL and the
/// operator token for a browser to sign in with. It is `#[ignore]`d because it waits for a process
/// outside this test; CI skips it.
#[tokio::test]
#[ignore = "manual UI canary: waits for a browser"]
async fn the_console_page_canary() {
    let fixture = Fixture::new("console-page-canary");
    // A real clock, so the card's expiry sentence is the one an operator would see rather than the
    // fixture's 1970 epoch.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_millis() as u64;
    fixture.clock.store(now, Ordering::Relaxed);
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0xf1)).await;

    println!("UI CANARY URL http://127.0.0.1:{}/", server.addr.port());
    println!("UI CANARY DEVICE {device_id}");
    println!("UI CANARY TOKEN {}", hex(&OPERATOR_TOKEN));

    tokio::time::sleep(Duration::from_secs(300)).await;
}

/// A real Access assertion for the fixture team, expiring `seconds` from now. Signed with the same
/// throwaway key the pinned JWKS publishes, so `Access::verify` is what accepts it.
fn access_token(seconds: u64) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some("test-key".to_owned());
    let key = jsonwebtoken::EncodingKey::from_rsa_pem(ACCESS_KEY_PEM.as_bytes())
        .expect("the fixture key loads");
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs()
        + seconds;
    let claims = json!({
        "aud": ACCESS_AUDIENCE,
        "iss": ACCESS_ISSUER,
        "exp": exp,
        "email": "operator@example.test",
    });
    jsonwebtoken::encode(&header, &claims, &key).expect("the token is signed")
}

/// The JSON sign-in is the page's door too: it sets the same page cookie, and a request carrying only
/// that cookie is an operator session. This is what keeps a bearer out of the page's JavaScript and a
/// reload from asking for the 64-character operator token again.
#[tokio::test]
async fn the_api_sign_in_sets_the_session_cookie_and_a_cookie_alone_is_a_session() {
    let fixture = Fixture::new("api-signin-cookie");
    let (status, headers, _) = send_text(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("the sign-in sets the page cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(
        cookie.contains("Path=/"),
        "the page and its JSON API share one cookie: {cookie}"
    );
    let pair = cookie
        .split(';')
        .next()
        .expect("the name=value pair")
        .to_owned();

    // No Authorization header in anything below: the cookie is the credential.
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", &pair)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/fleet", &pair)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an operator route accepts the cookie alone"
    );

    let logout = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, pair.as_str())
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, headers, _) = send_text(fixture.app(), logout).await;
    assert_eq!(status, StatusCode::OK);
    let cleared = headers
        .get(header::SET_COOKIE)
        .expect("the sign-out clears the cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/fleet", &pair)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the ended session is not a session"
    );
}

#[tokio::test]
async fn the_session_cookie_is_secure_by_default_except_plain_loopback() {
    let fixture = Fixture::new("session-cookie-secure");
    let mut request = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    request.headers_mut().insert(
        axum::http::HeaderName::from_static("x-forwarded-proto"),
        axum::http::HeaderValue::from_static("https"),
    );
    let (status, headers, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(cookie.contains("Secure"), "{cookie}");

    // CSRF-1 G-SEC2/G-SEC8: automatic mode is Secure by default now, even with
    // no forwarded-proto signal and no Host to recognise as loopback. A
    // plaintext deployment that loses the cookie sets
    // SUMMRISE_CONSOLE_SECURE_COOKIE=0 (the startup-warned escape hatch).
    let (status, headers, _) = send_text(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(
        cookie.contains("Secure"),
        "automatic mode fails closed without an https signal: {cookie}"
    );

    // The one automatic exception: plain-HTTP loopback development (G-SEC3).
    let mut request = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    request
        .headers_mut()
        .insert(header::HOST, "localhost:7738".parse().unwrap());
    let (status, headers, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(
        !cookie.contains("Secure"),
        "plain loopback development keeps working without Secure: {cookie}"
    );
}

#[tokio::test]
async fn the_console_refuses_framing_on_the_page_and_the_sign_in() {
    let fixture = Fixture::new("rust-page-frame");
    for uri in ["/", "/next"] {
        let (status, headers, _) = send_text(fixture.app(), get(uri, None)).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::SEE_OTHER,
            "{uri}: {status}"
        );
        assert_eq!(
            headers
                .get("x-frame-options")
                .expect("the header")
                .to_str()
                .expect("ASCII"),
            "DENY",
            "{uri}"
        );
    }
}

/// The operator's own scope is `["*"]`, and the proxy must read that as a wildcard: an exact
/// comparison here silently refused every grantless `tools/call` while the page had already stopped
/// signing grants.
#[tokio::test]
async fn an_operator_mcp_call_without_a_grant_reaches_the_device() {
    let fixture = Fixture::new("mcp-operator-scope");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xe4)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id,
            "request": {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "files.read", "arguments": { "path": "notes.txt" } }
            }
        }),
    );
    let call = tokio::spawn(async move { send_with_headers(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("files.read"),
        "the frame carries the call, not a refusal: {frame}"
    );
    answer(
        &mut device,
        &frame,
        json!({
            "content": [{ "type": "text", "text": "hello" }],
            "isError": false,
        }),
    )
    .await;

    let (status, _, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["content"][0]["text"], json!("hello"));
}

/// A token that already consents is never asked again: a device answering -32002 to it is refusing
/// for its own reasons, and the console must not stall the caller for the whole deadline.
#[tokio::test]
async fn a_consenting_token_is_not_asked_for_approval() {
    let fixture = Fixture::new("approval-consenting");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xca)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "trusted", &["terminal.create"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 65,
        "method": "tools/call",
        "params": { "name": "terminal.create", "arguments": { "kind": "pty" } },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"], call, "{frame}");
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 65, "error": { "code": -32002, "message": "the device refuses this one" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
}

/// A token that did not consent to destruction is refused immediately, with a sentence that says
/// how to authorize it. There is no ninety-second hold for the operator to answer.
#[tokio::test]
async fn a_destructive_call_without_token_consent_is_refused_immediately() {
    let fixture = Fixture::new("approval-no-consent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xcb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "cautious",
            &["terminal.create"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 66,
        "method": "tools/call",
        "params": { "name": "terminal.create", "arguments": { "kind": "pty" } },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 66, "error": { "code": -32002, "message": "'terminal.create' is destructive and needs approval" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("does not allow destructive calls")),
        "{body}"
    );
}

/// A refused Access token leaves a line. "Was the edge's header there, and did the console accept
/// it?" must be answerable from the audit, not only from the sign-in page.
#[tokio::test]
async fn a_refused_access_token_is_audited() {
    let fixture = Fixture::with_access("access-refusal-audited");
    let mut request = get("/next", None);
    request.headers_mut().insert(
        "cf-access-jwt-assertion",
        "not-a-jwt".parse().expect("a header value"),
    );
    let (status, _, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    let lines = audit_lines(&fixture);
    let refused = lines
        .iter()
        .find(|line| line["kind"] == "auth" && line["status"] == 401)
        .unwrap_or_else(|| panic!("a refusal line: {lines:#?}"));
    assert_eq!(refused["detail"], "access refused");
}

#[tokio::test]
async fn the_conventional_favicon_path_answers_with_the_icon() {
    // A browser asks for /favicon.ico on every page it opens; a 404 there is a console error on
    // every page that does not declare an icon.
    let fixture = Fixture::new("favicon");
    let response = fixture
        .app()
        .oneshot(get("/favicon.ico", None))
        .await
        .expect("the icon is served");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/png")
    );
}

#[tokio::test]
async fn a_session_survives_a_console_restart() {
    // Every deploy used to sign the operator out, because sessions were memory only. A session is
    // written to `<data>/sessions.json` now, and the token itself never is.
    let fixture = Fixture::new("session-restart");
    let cookie = sign_in_cookie(&fixture).await;

    let restarted = fixture.restart();
    let (status, _, body) =
        send_text(restarted.router(), get_with_cookie("/session", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(
        probe["authenticated"],
        json!(true),
        "the restarted console accepts the cookie: {body}"
    );

    // The session file holds hashes, not tokens.
    let file =
        std::fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the file");
    assert!(
        !file.contains(&cookie["summrise_session=".len()..]),
        "{file}"
    );
    assert!(file.contains("token_hash"), "{file}");
}

#[tokio::test]
async fn a_session_expires_after_its_lifetime() {
    let fixture = Fixture::new("session-expiry");
    let cookie = sign_in_cookie(&fixture).await;

    // One minute short of the month: the session still works.
    fixture.advance_ms(30 * 24 * 60 * 60 * 1000 - 60_000);
    let (_, _, body) = send_text(fixture.app(), get_with_cookie("/session", &cookie)).await;
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    // A minute past it: the session is no longer an identity.
    fixture.advance_ms(120_000);
    let (_, _, body) = send_text(fixture.app(), get_with_cookie("/session", &cookie)).await;
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(false), "{body}");
}

/// A tailnet deployment trusts one address to say who the operator is. The same header from any
/// other peer is only a string, and the token is still the way in: the flag removes a password,
/// not the identity check.
#[tokio::test]
async fn a_trusted_proxy_names_the_operator_and_only_from_its_own_address() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    const ELSEWHERE: Ipv4Addr = Ipv4Addr::new(100, 79, 123, 140);
    let fixture = Fixture::with_trusted_proxy("proxy-identity", PROXY);

    // Through the proxy: no token, and the page is already signed in as the name it sent.
    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(true));
    assert_eq!(body["via"], json!("proxy"));
    assert_eq!(body["email"], json!("operator@example.com"));

    // A real route opens on the same word, not only the probe the page asks first.
    let (status, devices) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        devices.as_array().map(Vec::is_empty),
        Some(true),
        "the proxy's identity passed the extractor, not just the probe"
    );

    // The same header from another peer proves nothing, even on a console that trusts a proxy.
    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            ELSEWHERE,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["authenticated"],
        json!(false),
        "the address is what makes the claim, not the header"
    );

    let (status, _) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            ELSEWHERE,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Without the flag the header is an ordinary string: a console that was never told to trust one
/// cannot be talked into trusting one.
#[tokio::test]
async fn a_console_without_a_trusted_proxy_does_not_believe_the_header() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    let fixture = Fixture::new("proxy-unconfigured");

    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(false));

    let (status, _) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// An empty name is not a person: a proxy that authenticated nobody says so by sending nothing.
#[tokio::test]
async fn an_empty_forwarded_user_is_not_an_identity() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    let fixture = Fixture::with_trusted_proxy("proxy-empty", PROXY);

    let (status, body) = send(
        fixture.app(),
        from_peer(forwarded_user(get("/session", None), "   "), PROXY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(false));
}

// ---- the release installer the console was given ---------------------------------------------

/// The bytes a test installer carries: not JSON, so a route that parsed them would fail loudly.
const INSTALLER_BYTES: &[u8] = b"MZ\x90\x00summrise setup fixture";

/// Place one installer in the fixture's data directory, exactly where the deployment puts it.
fn write_installer(data: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let directory = data.join("installer");
    fs::create_dir_all(&directory).expect("the installer directory is creatable");
    let path = directory.join(name);
    fs::write(&path, bytes).expect("the fixture installer is written");
    path
}

/// Set a fixture's modification time. The selection rule is the newest mtime, and a test that
/// depended on the filesystem clock ticking between two writes would be a race.
fn set_modified(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("the fixture opens for its mtime");
    file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .expect("the fixture's mtime is settable");
}

/// `/installer` states the file, its version from the filename and the hash of the bytes it would
/// serve; `/installer/download` serves exactly those bytes, as an attachment, behind the operator's
/// session and under the console's `no-store`.
#[tokio::test]
async fn the_installer_routes_report_and_serve_the_file_the_console_was_given() {
    let fixture = Fixture::new("installer-facts");
    let session = fixture.authenticate().await;
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, headers, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["available"], json!(true), "{body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.3.9.exe"));
    assert_eq!(
        body["version"],
        json!("0.3.9"),
        "the version is the filename's, never the bytes'"
    );
    assert_eq!(body["size_bytes"], json!(INSTALLER_BYTES.len()));
    let digest = Sha256::digest(INSTALLER_BYTES);
    assert_eq!(
        body["sha256"],
        json!(hex(&digest)),
        "the hash is over the bytes the download serves"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "an installer's facts are as fresh as the directory"
    );

    let (status, headers, bytes) =
        send_bytes(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, INSTALLER_BYTES, "the download is the exact file");
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some("attachment; filename=\"SummriseSetup-0.3.9.exe\"")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    // One file was read twice: the facts and the bytes describe the same answer.
    assert_eq!(body["size_bytes"], json!(bytes.len()));
}

/// No installer directory is the normal state of a console whose deployment has not staged one:
/// the facts say so and the download is a JSON 404, never a 500 or an empty file.
#[tokio::test]
async fn with_no_installer_the_routes_say_so_instead_of_failing() {
    let fixture = Fixture::new("installer-missing");
    let session = fixture.authenticate().await;

    let (status, _, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "available": false }));

    let (status, headers, body) =
        send_with_headers(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "error": "no_installer" }));
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "a refusal is never what a browser shows after the operator signs in"
    );
}

/// Two staged releases are one answer: the newest modification time wins, even when its filename
/// would sort or compare older, and the download serves that same file.
#[tokio::test]
async fn the_newest_installer_by_mtime_is_the_one_both_routes_answer_with() {
    let fixture = Fixture::new("installer-newest");
    let session = fixture.authenticate().await;
    let older = write_installer(
        &fixture.config.data,
        "SummriseSetup-9.9.9.exe",
        b"the older release",
    );
    let newer = write_installer(
        &fixture.config.data,
        "SummriseSetup-0.0.1.exe",
        b"the newer release",
    );
    set_modified(&older, 1_000);
    set_modified(&newer, 2_000);

    let (status, _, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.0.1.exe"));
    assert_eq!(body["version"], json!("0.0.1"));
    assert_eq!(body["size_bytes"], json!(b"the newer release".len()));

    let (status, _, bytes) =
        send_bytes(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"the newer release");
}

/// Both routes are the operator's: an unauthenticated read of either gets no facts and no bytes.
#[tokio::test]
async fn the_installer_routes_need_the_operator_session() {
    let fixture = Fixture::new("installer-auth");
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, _, body) = send_with_headers(fixture.app(), get("/installer", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], json!("unauthorized"));

    let (status, _, _) = send_bytes(fixture.app(), get("/installer/download", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
