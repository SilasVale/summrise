//! the flag-gated rust shell pages.

use crate::common::{
    get_with_cookie, hex, matrix_request, post_json, probe, send_text, shell_flag,
    shell_login_request, sign_in_cookie, BodyRead, Fixture, OPERATOR_TOKEN,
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

/// A cookie-ambient `POST /shell/logout` from the console's own origin - the only shape in
/// which the handler's token check, not the origin gate, is the one that answers.
fn shell_logout_request(cookie: &str, form_body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/shell/logout")
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form_body.to_owned()))
        .expect("the request builds")
}

/// The csrf hex the signed-in shell echoes for this cookie, read off the rendered form.
fn shell_csrf_from(html: &str) -> String {
    let field = html.find("name=\"csrf\"").expect("the hidden csrf field");
    let rest = &html[field..];
    let value = rest.find("value=\"").expect("the csrf value") + "value=\"".len();
    let end = rest[value..].find('"').expect("a closed value") + value;
    rest[value..end].to_owned()
}

async fn shell_csrf_hex(fixture: &Fixture, cookie: &str) -> String {
    let (status, _, html) = send_text(fixture.app(), get_with_cookie("/shell", cookie)).await;
    assert_eq!(status, StatusCode::OK, "the signed-in shell renders");
    shell_csrf_from(&html)
}

/// The token bytes a `summrise_session=<hex>` cookie pair carries.
fn unhex_32(text: &str) -> [u8; 32] {
    assert_eq!(text.len(), 64, "a session token is 64 hex chars");
    let mut bytes = [0u8; 32];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).expect("hex is ASCII");
        bytes[index] = u8::from_str_radix(text, 16).expect("hex parses");
    }
    bytes
}

/// Whether `GET /session` with this cookie still answers `authenticated: true`.
async fn session_authenticated(fixture: &Fixture, cookie: &str) -> bool {
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", cookie)).await;
    assert_eq!(status, StatusCode::OK, "the session probe answers");
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    probe["authenticated"].as_bool().expect("a boolean")
}

#[tokio::test]
async fn rust_shell_is_absent_when_its_flag_is_off() {
    let _shell = shell_flag(false);
    let fixture = Fixture::new("rust-shell-off");
    // No cookie: the unmounted path is the page fallback's 303, not a shell document and not a
    // registered route (a registered path would name its methods in `Allow`). The form of the
    // absence is the fallback's, the same one the C1 mint row takes when its flag is off.
    let reply = probe(
        fixture.app(),
        matrix_request("GET", "/shell", None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::SEE_OTHER,
        "GET /shell is not a route while the flag is off"
    );
    assert_eq!(
        reply
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/#shell"),
        "the unmounted path falls to the page fallback"
    );
    assert!(
        reply.headers.get(header::ALLOW).is_none(),
        "a registered path would name its methods"
    );
    let body = String::from_utf8(reply.body).expect("the fallback is UTF-8");
    assert!(!body.contains("name=\"token\""), "no shell is rendered");
    for uri in ["/", "/app"] {
        let (status, _, page) =
            send_text(fixture.app(), matrix_request("GET", uri, None, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri} still serves");
        assert!(
            page.contains("id=\"root\""),
            "{uri} is still the React page"
        );
    }
}

#[tokio::test]
async fn rust_shell_serves_the_document_and_refuses_framing_when_flag_on() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-on");
    let (status, headers, html) =
        send_text(fixture.app(), matrix_request("GET", "/shell", None, None)).await;
    assert_eq!(status, StatusCode::OK);
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .expect("a content type");
    assert!(content_type.contains("text/html"), "{content_type}");
    assert_eq!(
        headers
            .get(header::X_FRAME_OPTIONS)
            .and_then(|value| value.to_str().ok()),
        Some("DENY"),
        "the credential-entry surface must not be frameable"
    );
    assert!(html.contains("<title>Summrise console</title>"));
    assert!(
        html.contains("name=\"token\""),
        "the signed-out shell is the login form"
    );
    assert!(
        !html.contains("name=\"csrf\""),
        "no csrf field exists before a session does"
    );

    // Signed in, the same document carries this session's csrf hidden field; signed out it
    // does not (asserted above on the same path).
    let cookie = sign_in_cookie(&fixture).await;
    let (status, _, signed_in) = send_text(fixture.app(), get_with_cookie("/shell", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let csrf = shell_csrf_from(&signed_in);
    assert_eq!(
        csrf.len(),
        64,
        "the hidden field is a session csrf hex: {csrf}"
    );
    assert!(
        csrf.chars().all(|c| c.is_ascii_hexdigit()),
        "the hidden field is hex: {csrf}"
    );
}

#[tokio::test]
async fn shell_login_form_sets_the_session_cookie_and_a_bad_token_sets_none() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-login");
    let good = shell_login_request(
        &format!("token={}", hex(&OPERATOR_TOKEN)),
        Some("http://console.test"),
        None,
    );
    let (status, headers, _) = send_text(fixture.app(), good).await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the form lands back on the shell"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/shell")
    );
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("the session cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");

    // The Secure bit is the shared construction's, not the shell's own judgement: under the
    // same headers `/auth`'s cookie carries the same bit.
    let mut auth = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    auth.headers_mut()
        .insert(header::HOST, "console.test".parse().expect("a host"));
    auth.headers_mut().insert(
        header::ORIGIN,
        "http://console.test".parse().expect("an origin"),
    );
    let (status, auth_headers, _) = send_text(fixture.app(), auth).await;
    assert_eq!(status, StatusCode::OK);
    let auth_cookie = auth_headers
        .get(header::SET_COOKIE)
        .expect("the /auth cookie")
        .to_str()
        .expect("a cookie is ASCII");
    assert_eq!(
        cookie.contains("; Secure"),
        auth_cookie.contains("; Secure"),
        "shell and /auth agree on Secure: {cookie} vs {auth_cookie}"
    );

    let bad = shell_login_request(
        &format!("token={}", "00".repeat(32)),
        Some("http://console.test"),
        None,
    );
    let (status, headers, body) = send_text(fixture.app(), bad).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a bad token sets no cookie"
    );
    let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
    assert_eq!(refused["error"], json!("unauthorized"));
}

#[tokio::test]
async fn shell_login_origin_gate_refuses_cross_origin_and_named_fetch_sites() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-login-origin");
    let good_token = format!("token={}", hex(&OPERATOR_TOKEN));
    let bad_token = format!("token={}", "00".repeat(32));

    // The sign-in mirror of the /auth predicate (CSRF-1 phase 2), judged before the credential:
    // a present Origin must match the expected set, and an absent one defers to Sec-Fetch-Site,
    // where only `same-origin` passes. Every refusal is the origin code, sets no cookie, and
    // mints nothing - even with the right token in the body.
    for (label, request) in [
        (
            "a foreign Origin",
            shell_login_request(&good_token, Some("https://evil.example"), None),
        ),
        (
            "no Origin and a cross-site fetch",
            shell_login_request(&good_token, None, Some("cross-site")),
        ),
        (
            "no Origin and a same-site fetch",
            shell_login_request(&good_token, None, Some("same-site")),
        ),
    ] {
        let (status, headers, body) = send_text(fixture.app(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} sets no cookie"
        );
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(refused["error"], json!("csrf_origin_refused"), "{label}");
    }

    // Past the origin gate, the credential decides: a matching Origin outranks a cross-site
    // fetch marker, and a same-origin marker reaches the credential check too - a bad token
    // is the credential's 401, never the origin code.
    for (label, request) in [
        (
            "no Origin and a same-origin fetch, bad token",
            shell_login_request(&bad_token, None, Some("same-origin")),
        ),
        (
            "a matching Origin over a cross-site fetch, bad token",
            shell_login_request(&bad_token, Some("http://console.test"), Some("cross-site")),
        ),
        (
            "neither marker, bad token",
            shell_login_request(&bad_token, None, None),
        ),
    ] {
        let (status, headers, body) = send_text(fixture.app(), request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} sets no cookie"
        );
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(refused["error"], json!("unauthorized"), "{label}");
    }

    // Neither marker with the right token is the non-browser path: it signs in.
    let (status, headers, _) =
        send_text(fixture.app(), shell_login_request(&good_token, None, None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "neither marker, good token");
    assert!(
        headers.get(header::SET_COOKIE).is_some(),
        "a session is minted"
    );
}

#[tokio::test]
async fn shell_logout_without_or_with_a_wrong_csrf_is_refused_and_the_session_survives() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout-refused");
    let cookie = sign_in_cookie(&fixture).await;
    for (label, form) in [
        ("no csrf field", "".to_owned()),
        ("a short csrf", "csrf=deadbeef".to_owned()),
        ("a wrong csrf", format!("csrf={}", "00".repeat(32))),
    ] {
        let (status, headers, body) =
            send_text(fixture.app(), shell_logout_request(&cookie, &form)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        // The token gate's code, not the origin gate's: the request carried a matching Origin,
        // so this refusal is the handler's own, and the two stay distinguishable on the wire.
        assert_eq!(refused["error"], json!("csrf_token_refused"), "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} clears nothing"
        );
        assert!(
            session_authenticated(&fixture, &cookie).await,
            "{label} leaves the session alive"
        );
    }
}

#[tokio::test]
async fn shell_logout_with_the_session_csrf_ends_the_session() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout");
    let cookie = sign_in_cookie(&fixture).await;
    let token = unhex_32(cookie.split('=').nth(1).expect("the cookie token"));
    let token_hash = hex(&Sha256::digest(token));
    let stored =
        fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the session store");
    assert!(
        stored.contains(&token_hash),
        "the session is stored: {stored}"
    );

    let csrf = shell_csrf_hex(&fixture, &cookie).await;
    let (status, headers, _) = send_text(
        fixture.app(),
        shell_logout_request(&cookie, &format!("csrf={csrf}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the form lands back on the shell"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/shell")
    );
    let cleared = headers
        .get(header::SET_COOKIE)
        .expect("the clearing cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cleared.starts_with("summrise_session=;"), "{cleared}");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    assert!(cleared.contains("HttpOnly"), "{cleared}");
    assert!(cleared.contains("SameSite=Lax"), "{cleared}");

    assert!(
        !session_authenticated(&fixture, &cookie).await,
        "the ended session is not a session"
    );
    let stored =
        fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the session store");
    assert!(
        !stored.contains(&token_hash),
        "the token hash is gone from the store"
    );
}

#[tokio::test]
async fn a_csrf_value_from_another_session_does_not_log_this_session_out() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout-foreign");
    let cookie_a = sign_in_cookie(&fixture).await;
    let cookie_b = sign_in_cookie(&fixture).await;
    assert_ne!(cookie_a, cookie_b, "two sign-ins are two sessions");
    let csrf_b = shell_csrf_hex(&fixture, &cookie_b).await;

    let (status, _, body) = send_text(
        fixture.app(),
        shell_logout_request(&cookie_a, &format!("csrf={csrf_b}")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
    assert_eq!(refused["error"], json!("csrf_token_refused"));
    assert!(
        session_authenticated(&fixture, &cookie_a).await,
        "A survives B's token"
    );
    assert!(
        session_authenticated(&fixture, &cookie_b).await,
        "B is untouched too"
    );
}

#[tokio::test]
async fn the_react_page_and_events_are_unchanged_with_the_rust_shell_on() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-alongside-react");
    for uri in ["/", "/app"] {
        let (status, _, page) =
            send_text(fixture.app(), matrix_request("GET", uri, None, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(
            page.contains("id=\"root\""),
            "{uri} is still the React workspace"
        );
        assert!(page.contains("<title>"), "{uri} still carries its title");
    }
    let reply = probe(
        fixture.app(),
        matrix_request("GET", "/events", None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::UNAUTHORIZED,
        "the shell flag opens no page gate"
    );
}
