//! The session cookie and its Secure mode.

use super::*;
use crate::http::SECURE_COOKIE_ENV;

/// G-SEC1: the Secure-cookie env parser is a closed three-state domain.
#[test]
fn csrf_secure_cookie_env_parsing() {
    assert_eq!(
        parse_secure_cookie(None).unwrap(),
        SecureCookieMode::Auto,
        "G-SEC1: unset is automatic"
    );
    assert_eq!(
        parse_secure_cookie(Some("1".to_owned())).unwrap(),
        SecureCookieMode::Always,
        "G-SEC1: 1 is always Secure"
    );
    assert_eq!(
        parse_secure_cookie(Some("0".to_owned())).unwrap(),
        SecureCookieMode::Never,
        "G-SEC1: 0 is the plaintext escape hatch"
    );
    assert!(
        matches!(
            parse_secure_cookie(Some("yes".to_owned())),
            Err(StartupError::EnvValue {
                name: SECURE_COOKIE_ENV,
                ..
            })
        ),
        "G-SEC1: any other value fails startup naming the env var"
    );
}

/// G-SEC2..G-SEC6/G-SEC8 over the real `/auth` Set-Cookie, plus the
/// G-SEC7 mirror pair (set and clear agree under identical headers).
#[tokio::test]
async fn csrf_secure_cookie_modes_over_auth() {
    async fn auth_set_cookie(mode: SecureCookieMode, host: &str, proto: Option<&str>) -> String {
        let (console, _cookie) = csrf_console(None, mode).await;
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, host)
            .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
            .expect("a request");
        let mut request = request;
        if let Some(proto) = proto {
            request
                .headers_mut()
                .insert("x-forwarded-proto", proto.parse().unwrap());
        }
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "the auth itself succeeds"
        );
        response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("a session cookie")
            .to_owned()
    }
    let set = auth_set_cookie(SecureCookieMode::Auto, "console.example.com", None).await;
    assert!(set.contains("; Secure"), "G-SEC2 (RED on main): {set}");
    let set = auth_set_cookie(SecureCookieMode::Auto, "localhost:7738", None).await;
    assert!(
        !set.contains("; Secure"),
        "G-SEC3 loopback dev fallback: {set}"
    );
    let set = auth_set_cookie(SecureCookieMode::Auto, "127.0.0.1:7738", Some("https")).await;
    assert!(
        set.contains("; Secure"),
        "G-SEC4 loopback with https signal: {set}"
    );
    let set = auth_set_cookie(SecureCookieMode::Always, "localhost", None).await;
    assert!(set.contains("; Secure"), "G-SEC5: {set}");
    let set = auth_set_cookie(
        SecureCookieMode::Never,
        "console.example.com",
        Some("https"),
    )
    .await;
    assert!(!set.contains("; Secure"), "G-SEC6: {set}");
    let set = auth_set_cookie(SecureCookieMode::Auto, "nas.lan", None).await;
    assert!(
        set.contains("; Secure"),
        "G-SEC8: plaintext LAN hosts fail closed by design (operator sets env=0): {set}"
    );

    // G-SEC7: /auth set and /logout clear under the same headers agree.
    let (console, _unused) = csrf_console(
        Some(vec!["http://console.example.com".to_owned()]),
        SecureCookieMode::Auto,
    )
    .await;
    let request = Request::builder()
        .method("POST")
        .uri("/auth")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::HOST, "console.example.com")
        .header(header::ORIGIN, "http://console.example.com")
        .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
        .expect("a request");
    let response = console.router().oneshot(request).await.expect("answers");
    assert_eq!(response.status(), StatusCode::OK);
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("set cookie")
        .to_owned();
    let token = body_json(response).await["token"]
        .as_str()
        .expect("the minted token")
        .to_owned();
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::HOST, "console.example.com")
        .header(header::ORIGIN, "http://console.example.com")
        .header(header::COOKIE, format!("summrise_session={token}"))
        .body(Body::empty())
        .expect("a request");
    let response = console.router().oneshot(request).await.expect("answers");
    assert_eq!(response.status(), StatusCode::OK);
    let clear_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("clear cookie")
        .to_owned();
    assert_eq!(
        set_cookie.contains("; Secure"),
        clear_cookie.contains("; Secure"),
        "G-SEC7 mirror pair: set={set_cookie} clear={clear_cookie}"
    );
    assert!(
        set_cookie.contains("; Secure"),
        "G-SEC7 pair is Secure here: {set_cookie}"
    );
}
