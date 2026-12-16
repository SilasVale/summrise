//! the web surface: sign-in, sessions, access headers and served pages.

use crate::common::{
    answer, answer_error, audit_lines, c1_assertions, connected_device, denial_lines, get,
    get_with_cookie, hex, next_json, post_json, post_json_bearer, post_token, router_env, send,
    send_bytes, send_text, send_with_headers, sign_in_cookie, signing_key, Fixture, TestServer,
    MINUTE_MS, OPERATOR_TOKEN,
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
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::UNIX_EPOCH;

/// C5c-4: silent Access and trusted-proxy operator identity retire. The flags that configured
/// them are gone, so naming one is an unknown argument (not a silently ignored value).
#[test]
fn retired_access_and_trusted_proxy_flags_are_unknown() {
    let base = [
        "--operator-token-file",
        "op.token",
        "--grant-key-file",
        "grant.key",
        "--data",
        "data",
    ];
    for (flag, value) in [
        ("--access-jwks", "jwks.json"),
        ("--access-aud", "aud"),
        ("--access-issuer", "https://team.cloudflareaccess.com"),
        ("--trusted-proxy", "100.85.163.159"),
    ] {
        let mut values = base.to_vec();
        values.extend([flag, value]);
        let parsed = summrise_console::Config::parse(values.iter().map(Into::into));
        assert!(
            matches!(
                parsed,
                Err(summrise_console::ConfigError::UnknownArgument(ref argument))
                    if argument == flag
            ),
            "{flag} must no longer be a console flag"
        );
    }
}

/// C5c-4: the silent Access/trusted-proxy operator retired. Neither `/session` report nor
/// `/logout` names an edge session, and a browser sign-out answers the empty object.
#[tokio::test]
async fn session_probe_has_no_access_report_and_logout_answers_empty() {
    let fixture = Fixture::new("no-access-report");

    let (status, body) = send(fixture.app(), get("/session", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], false);
    assert!(
        body.get("access").is_none(),
        "/session carries no Access report: {body}"
    );

    let cookie = sign_in_cookie(&fixture).await;
    let (status, _headers, body) = send_with_headers(
        fixture.app(),
        Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("the request builds"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["via"], "session");
    assert!(body.get("access").is_none(), "{body}");

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        Request::builder()
            .method("POST")
            .uri("/logout")
            .header(header::COOKIE, &cookie)
            .header(header::HOST, "console.test")
            .header(header::ORIGIN, "http://console.test")
            .body(Body::empty())
            .expect("the request builds"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}), "/logout answers an empty object");
    assert!(
        body.get("access_logout").is_none(),
        "no edge logout URL is named: {body}"
    );
    assert!(
        headers.get_all(header::SET_COOKIE).iter().any(|value| value
            .to_str()
            .is_ok_and(|cookie| cookie.starts_with("summrise_session=;"))),
        "the session cookie is still cleared"
    );
}

/// C5c-4 retired-behavior pin: a request carrying an Access assertion or the old trusted-proxy
/// header is just a request. It names no operator, mints no session and is audited as no Access
/// refusal — the only way in is an explicit credential presented to `/auth` or `/join`.
#[tokio::test]
async fn an_access_header_or_forwarded_user_never_becomes_an_operator() {
    let fixture = Fixture::new("retired-edge-headers");
    let with_edge_headers = |request: Request<Body>| {
        let (mut parts, body) = request.into_parts();
        parts.headers.insert(
            "cf-access-jwt-assertion",
            "eyJhbGciOiJSUzI1NiJ9.eyJlbWFpbCI6ImV2aWxAZXhhbXBsZS5jb20ifQ.x"
                .parse()
                .expect("a header value"),
        );
        parts.headers.insert(
            "x-forwarded-user",
            "operator@example.com".parse().expect("a header value"),
        );
        Request::from_parts(parts, body)
    };

    let (status, body) = send(fixture.app(), with_edge_headers(get("/session", None))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["authenticated"], false,
        "an edge header is not an identity: {body}"
    );
    assert!(body.get("access").is_none(), "{body}");

    let (status, _) = send(fixture.app(), with_edge_headers(get("/audit", None))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, headers, _) =
        send_text(fixture.app(), with_edge_headers(get("/next", None))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert!(headers.get(header::LOCATION).is_none());

    let (status, headers, _) = send_text(
        fixture.app(),
        with_edge_headers(post_json("/auth", json!({}))),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a header-only request mints no session"
    );

    let lines = audit_lines(&fixture);
    assert!(
        lines.iter().all(|line| line["detail"] != "access refused"),
        "the retired Access refusal is never audited: {lines:?}"
    );
}

/// C5c-4: `/health` no longer reports whether an Access trust was configured.
#[tokio::test]
async fn health_reports_no_access_configured_field() {
    let fixture = Fixture::new("health-no-access");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("access_configured").is_none(),
        "/health names no Access fact: {body}"
    );
}

/// A path the router does not own is a plain 404, whichever caller asks: a typo never becomes a
/// login wall and never redirects into a page the console no longer serves.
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

/// **THE ENTRY IS THE PAGE ORIGIN NOW (C5c-3).** The console mounts no page, no brand asset and no
/// `/events` stream, and the old page-shaped fallback is gone: every page-shaped path is a closed
/// 404 — no HTML, no `Location` into a page, no cookie.
#[tokio::test]
async fn the_console_serves_no_page_and_never_redirects_to_one() {
    let fixture = Fixture::new("no-page-surface");
    for path in [
        "/",
        "/?code=one-time",
        "/app",
        "/next",
        "/next?code=one-time",
        "/events",
        "/favicon.ico",
        "/assets/icon.png",
        "/assets/icon-16.png",
        "/assets/icon-32.png",
        // A typed path that the old fallback redirected to `/#<path>`.
        "/activity",
        "/device/abc",
    ] {
        let (status, headers, body) = send_text(fixture.app(), get(path, None)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{path}: the console serves no page and no page-shaped fallback"
        );
        assert!(
            headers.get(header::LOCATION).is_none(),
            "{path}: no redirect into a page"
        );
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{path}: a closed 404 mints no session"
        );
        assert!(
            body.is_empty(),
            "{path}: the closed answer has no body: {body}"
        );
    }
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

/// A sign-in leaves an audit line naming the way, and nothing about the credential. The typed
/// operator token is the console's only way in: Access left with C5c-4, login codes moved to the
/// hub entry's `/next`, and the console session itself retires in C5c-5.
#[tokio::test]
async fn each_way_in_writes_an_auth_line() {
    let fixture = Fixture::new("auth-audit");

    // The API's token exchange, whose session then reads the log.
    let session = fixture.authenticate().await;

    let (status, rows) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let details: Vec<&str> = rows
        .as_array()
        .expect("the audit is a list")
        .iter()
        .filter(|row| row["kind"] == "auth")
        .filter_map(|row| row["detail"].as_str())
        .collect();

    assert!(
        details.contains(&"token"),
        "the token sign-in is in the audit: {details:?}"
    );
    // The row names the way in, never the secret it came with.
    let text = rows.to_string();
    assert!(!text.contains(&hex(&OPERATOR_TOKEN)), "{text}");
}

/// C5c-2: the console no longer accepts a login code at `/auth`. A legacy `<data>/login.code`
/// left by an older build is not read (or spent): `{"code":…}` is refused like an absent token,
/// while the typed operator token remains the console's only way in.
#[tokio::test]
async fn a_console_login_code_is_no_longer_an_auth_credential() {
    let fixture = Fixture::new("login-code-retired");
    let data = &fixture.config.data;
    let code = "a".repeat(64);
    let login_code = data.join("login.code");
    fs::write(
        &login_code,
        json!({ "code": code, "expires_at_ms": fixture.now_ms() + 2 * MINUTE_MS }).to_string(),
    )
    .expect("the legacy login code file");
    let before = fs::read(&login_code).expect("the legacy file reads");

    let (status, headers, body) =
        send_with_headers(fixture.app(), post_json("/auth", json!({ "code": code }))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], "unauthorized", "{body}");
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a refused code sets no session cookie"
    );
    assert_eq!(
        fs::read(&login_code).expect("the legacy file reads"),
        before,
        "the legacy login.code is untouched (never spent, never rewritten)"
    );
    assert!(
        audit_lines(&fixture).is_empty(),
        "a refused code writes no auth audit row"
    );
    let denied = denial_lines(&fixture);
    assert_eq!(
        denied.last().map(|row| row["detail"].clone()),
        Some(json!("bad_operator_token")),
        "the refusal is a bad-token denial: {denied:?}"
    );

    // A typed token of the wrong shape is refused the same way.
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json("/auth", json!({ "token": "cd".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], "unauthorized", "{body}");
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert!(audit_lines(&fixture).is_empty());

    // The typed operator token is the only console credential left.
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        headers.get(header::SET_COOKIE).is_some(),
        "a valid typed token still sets the session cookie"
    );
    assert_eq!(
        audit_lines(&fixture).len(),
        1,
        "one auth row for the sign-in"
    );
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

#[tokio::test]
async fn no_console_answer_is_cacheable() {
    // A cached `/session` outlives a login, and a cached 404 or closed page path outlives a deploy:
    // every answer the console gives carries `Cache-Control: no-store`.
    let fixture = Fixture::new("no-store");

    // The console serves no page: the closed 404s are no-store too.
    for uri in ["/", "/app", "/next", "/events", "/favicon.ico"] {
        let (status, headers, _) = send_with_headers(fixture.app(), get(uri, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{uri} is no-store like every other answer"
        );
    }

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

    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/audit", &pair)).await;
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
    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/audit", &pair)).await;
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

/// The console refuses framing on the sign-in surface: a clickjacked token box is the one way this
/// small surface can leak the operator secret. The page half retired with the console page (C5c-3);
/// these rows stay until C5c-5 retires the console session.
#[tokio::test]
async fn the_console_refuses_framing_on_the_sign_in() {
    let fixture = Fixture::new("console-frame-sign-in");
    for (label, request) in [
        ("POST /auth", post_json("/auth", json!({}))),
        ("GET /session", get("/session", None)),
    ] {
        let (status, headers, _) = send_text(fixture.app(), request).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::UNAUTHORIZED,
            "{label}: {status}"
        );
        assert_eq!(
            headers
                .get("x-frame-options")
                .expect("the header")
                .to_str()
                .expect("ASCII"),
            "DENY",
            "{label}"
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
