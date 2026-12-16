//! response compression.

use crate::common::{get, Fixture, BODY_LIMIT};
use axum::body::Body;
use axum::http::header;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::Router;
use serde_json::json;
use serde_json::Value;
use tower::ServiceExt;

// ---- response compression: JSON on the wire, never a stream ------------------------------------

/// A response's status, headers and raw body bytes.
///
/// Compression is a wire fact, so this reads the body exactly as it arrived instead of parsing it
/// first: a test that decodes before it looks cannot see whether the wire was encoded at all.
async fn send_raw(app: Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .expect("the body is readable");
    (status, headers, bytes.to_vec())
}

fn get_accepting(uri: &str, session: Option<&str>, accept_encoding: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(uri)
        .header(header::ACCEPT_ENCODING, accept_encoding);
    if let Some(session) = session {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    builder.body(Body::empty()).expect("the request builds")
}

fn content_encoding(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
}

/// Whether `Vary` names `Accept-Encoding`, possibly among other fields.
fn vary_names_accept_encoding(headers: &HeaderMap) -> bool {
    headers.get_all(header::VARY).iter().any(|value| {
        value
            .to_str()
            .map(|value| {
                value
                    .split(',')
                    .any(|field| field.trim().eq_ignore_ascii_case("accept-encoding"))
            })
            .unwrap_or(false)
    })
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("the body is gzip");
    out
}

/// Stage one installer whose long version makes `GET /installer` a JSON answer bigger than the
/// compression floor: the facts name the filename and the version, so both carry the version.
fn write_big_installer(fixture: &Fixture) {
    let version = format!("2.0.0-{}", "a".repeat(100));
    let directory = fixture.config.data.join("installer");
    std::fs::create_dir_all(&directory).expect("the installer directory is creatable");
    std::fs::write(
        directory.join(format!("SummriseSetup-{version}.exe")),
        b"fixture-installer-bytes",
    )
    .expect("the fixture installer is written");
}

/// The console's JSON API is the payload this lane is about: a client that offers gzip gets gzip,
/// and what it decodes is byte-for-byte the identity answer.
#[tokio::test]
async fn compression_a_json_answer_is_gzipped_when_gzip_is_offered() {
    let fixture = Fixture::new("compression-gzip");
    let session = fixture.authenticate().await;
    write_big_installer(&fixture);
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/installer", Some(&session), "gzip"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "compressing does not make the answer cacheable"
    );
    let (_, _, identity) = send_raw(fixture.app(), get("/installer", Some(&session))).await;
    assert!(
        identity.len() > 256,
        "the fixture answer is over the compression floor: {} bytes",
        identity.len()
    );
    assert!(
        bytes.len() < identity.len(),
        "the encoding shrank nothing: {} -> {}",
        identity.len(),
        bytes.len()
    );
    assert_eq!(
        gunzip(&bytes),
        identity,
        "the gzip answer is the identity answer"
    );
    let value: Value = serde_json::from_slice(&identity).expect("the answer is JSON");
    assert_eq!(value["available"], json!(true));
    assert!(
        value["filename"]
            .as_str()
            .is_some_and(|name| name.starts_with("SummriseSetup-")),
        "the answer names the staged installer: {value}"
    );
}

/// A client that offers several codings gets the one this build can produce: gzip, which it also
/// offered. (brotli is not enabled for this layer; the page's own crate compresses the page in br.)
#[tokio::test]
async fn compression_a_json_answer_is_gzip_when_the_client_accepts_both() {
    let fixture = Fixture::new("compression-both");
    let session = fixture.authenticate().await;
    write_big_installer(&fixture);
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/installer", Some(&session), "gzip, br"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");

    let (_, _, identity) = send_raw(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(
        gunzip(&bytes),
        identity,
        "the gzip answer is the identity answer"
    );
}

/// A q-value is a preference, and q=0 is a refusal: it must fall back rather than encode anyway.
#[tokio::test]
async fn compression_a_quality_value_picks_the_coding_and_zero_refuses_it() {
    let fixture = Fixture::new("compression-quality");
    let session = fixture.authenticate().await;
    write_big_installer(&fixture);
    let (_, headers, _) = send_raw(
        fixture.app(),
        get_accepting("/installer", Some(&session), "gzip;q=0.5, br;q=0.9"),
    )
    .await;
    assert_eq!(
        content_encoding(&headers),
        Some("gzip"),
        "br is not a coding this layer produces, so the offered gzip is used"
    );

    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/installer", Some(&session), "gzip;q=0, br;q=0"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        content_encoding(&headers),
        None,
        "both refused means identity, not a coding the client said no to"
    );
    serde_json::from_slice::<Value>(&bytes).expect("the identity answer is plain JSON");
}

/// No `Accept-Encoding` is identity, by HTTP's rule: a server must not encode a body the client
/// never said it could decode.
#[tokio::test]
async fn compression_a_json_answer_is_identity_when_no_encoding_is_offered() {
    let fixture = Fixture::new("compression-identity");
    let (status, headers, bytes) = send_raw(fixture.app(), get("/session", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), None);
    serde_json::from_slice::<Value>(&bytes).expect("the answer is plain JSON");
}

/// A body too small to shrink is left alone even when the client accepts gzip: the coding's own
/// header would cost more than it saves.
#[tokio::test]
async fn compression_a_small_json_answer_is_left_identity() {
    let fixture = Fixture::new("compression-small");
    let (status, headers, bytes) =
        send_raw(fixture.app(), get_accepting("/session", None, "gzip")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        content_encoding(&headers),
        None,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice::<Value>(&bytes).expect("the answer is plain JSON");
}
