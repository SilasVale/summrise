//! operator-token sessions and logout.

use crate::common::{
    get, hex, post_json, send, send_with_headers, Fixture, DAY_MS, OPERATOR_TOKEN, START_MS,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use serde_json::json;

/// `POST` with an empty body, as the page's best-effort logout sends it.
fn post(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("POST").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

#[tokio::test]
async fn a_wrong_operator_token_is_401() {
    let fixture = Fixture::new("wrong-token");

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        !headers.contains_key(header::WWW_AUTHENTICATE),
        "the sign-in form is not a bearer door; a challenge would name a scheme it does not take"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"]
        .as_str()
        .expect("a refused sign-in says what to type");
    assert!(message.contains("that token was not accepted"), "{message}");
    assert!(
        message.contains("64 hex characters") && message.contains("--operator-token-file"),
        "the sentence names the value and where it lives: {message}"
    );
}

#[tokio::test]
async fn the_operator_token_yields_a_session_that_expires_in_a_month() {
    let fixture = Fixture::new("right-token");

    let (status, body) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let session = body["token"].as_str().expect("a session token");
    assert_eq!(session.len(), 64, "a session token is 32 bytes of hex");
    assert_ne!(session, hex(&OPERATOR_TOKEN), "a session is not the secret");
    assert_eq!(body["expires_at_ms"], json!(START_MS + 30 * DAY_MS));
}

#[tokio::test]
async fn an_expired_session_is_401() {
    let fixture = Fixture::new("expired-session");
    let session = fixture.authenticate().await;

    let (status, _) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the session starts out valid");

    fixture.advance_ms(30 * DAY_MS);
    let (status, body) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn operator_routes_refuse_a_missing_or_malformed_session() {
    let fixture = Fixture::new("no-session");

    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(fixture.app(), get("/fleet", Some("not-a-token"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(fixture.app(), get("/fleet", Some(&"ab".repeat(32)))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a well-formed token that was never issued is not a session"
    );
}

#[tokio::test]
async fn logout_ends_only_the_session_that_presented_its_token() {
    let fixture = Fixture::new("logout-one-session");
    let first = fixture.authenticate().await;
    let second = fixture.authenticate().await;
    assert_ne!(first, second, "two sign-ins are two sessions");

    let (status, body) = send(fixture.app(), post("/logout", Some(&first))).await;
    assert_eq!(status, StatusCode::OK);
    // The console cookie is ours; without Access there is no edge session to end, and the answer
    // says so instead of inventing a URL.
    assert!(body["access_logout"].is_null(), "{body}");

    let (status, body) = send(fixture.app(), get("/fleet", Some(&first))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the logged-out token is gone"
    );
    assert_eq!(body, json!({ "error": "unauthorized" }));

    // A second logout is 401 because the extractor refuses the token: it was removed from the
    // in-memory list, not merely marked. A flag would answer 204 again here.
    let (status, _) = send(fixture.app(), post("/logout", Some(&first))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the session left the list"
    );

    let (status, _) = send(fixture.app(), get("/fleet", Some(&second))).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the other operator session still works"
    );
}

#[tokio::test]
async fn logout_without_a_session_is_401() {
    let fixture = Fixture::new("logout-no-session");

    let (status, body) = send(fixture.app(), post("/logout", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));

    let (status, _) = send(fixture.app(), post("/logout", Some("not-a-token"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
