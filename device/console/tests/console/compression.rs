//! response compression.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, bearer, connected_device, get, next_json,
    raw_get, seed_audit_file, signing_key, tool_result, Fixture, TestServer, BODY_LIMIT, START_MS,
};
use axum::body::Body;
use axum::http::header;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::Router;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;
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

/// Seed a JSON answer bigger than the compression floor (the audit read is a console JSON route;
/// the `/tools` catalogue moved to the control role with C3).
fn seed_big_audit(fixture: &Fixture) {
    let lines: Vec<Value> = (0..40)
        .map(|index| {
            json!({
                "ts_ms": START_MS + index as u64,
                "kind": "auth",
                "status": 200,
            })
        })
        .collect();
    seed_audit_file(fixture, "audit.jsonl", &lines);
}

/// The console's JSON API is the payload this lane is about: a client that offers gzip gets gzip,
/// and what it decodes is byte-for-byte the identity answer.
#[tokio::test]
async fn compression_a_json_answer_is_gzipped_when_gzip_is_offered() {
    let fixture = Fixture::new("compression-gzip");
    let session = fixture.authenticate().await;
    seed_big_audit(&fixture);
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/audit?limit=100", Some(&session), "gzip"),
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
    let (_, _, identity) = send_raw(fixture.app(), get("/audit?limit=100", Some(&session))).await;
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
    assert!(!value
        .as_array()
        .expect("the audit page is a list")
        .is_empty());
}

/// A client that offers several codings gets the one this build can produce: gzip, which it also
/// offered. (brotli is not enabled for this layer; the page's own crate compresses the page in br.)
#[tokio::test]
async fn compression_a_json_answer_is_gzip_when_the_client_accepts_both() {
    let fixture = Fixture::new("compression-both");
    let session = fixture.authenticate().await;
    seed_big_audit(&fixture);
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/audit?limit=100", Some(&session), "gzip, br"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");

    let (_, _, identity) = send_raw(fixture.app(), get("/audit?limit=100", Some(&session))).await;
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
    seed_big_audit(&fixture);
    let (_, headers, _) = send_raw(
        fixture.app(),
        get_accepting("/audit?limit=100", Some(&session), "gzip;q=0.5, br;q=0.9"),
    )
    .await;
    assert_eq!(
        content_encoding(&headers),
        Some("gzip"),
        "br is not a coding this layer produces, so the offered gzip is used"
    );

    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/audit?limit=100", Some(&session), "gzip;q=0, br;q=0"),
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

/// The terminal stream is the one long-lived body: it must stay uncompressed and unbuffered. The
/// test proves both: no `Content-Encoding`, and the event arrives on the open connection (which
/// never ends on its own) while the device side is still parked.
#[tokio::test]
async fn compression_an_sse_stream_is_never_compressed() {
    let fixture = Fixture::new("compression-sse");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x51)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let headers = format!("{}Accept-Encoding: gzip, br\r\n", bearer(&session));
    let stream = raw_get(&server, &path, &headers, "uncompressed-output");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "uncompressed-output", "cursor": 20, "alive": true })),
        )
        .await;
        // The stream reads again at once; leaving it parked is what a quiet session looks like.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    let head = body.to_ascii_lowercase();
    assert!(
        head.contains("content-type: text/event-stream"),
        "the stream is still a stream: {body}"
    );
    assert!(
        !head.contains("content-encoding"),
        "an SSE answer is never compressed: {body}"
    );
    assert!(body.contains("uncompressed-output"), "{body}");
}

/// The aggregate MCP door is a JSON endpoint (it refuses a stream-only client): its answer is
/// compressed like any other JSON, and decodes to the same MCP result.
#[tokio::test]
async fn compression_the_aggregate_mcp_door_compresses_its_json() {
    let fixture = Fixture::new("compression-mcp");
    let (device_id, _device_token) = fixture.register(&signing_key(0x52)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let mut request = aggregate_request(
        &token,
        json!({"jsonrpc": "2.0", "id": 7, "method": "initialize"}),
    );
    request.headers_mut().insert(
        header::ACCEPT_ENCODING,
        "gzip".parse().expect("a header value"),
    );
    let (status, headers, bytes) = send_raw(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");

    let value: Value = serde_json::from_slice(&gunzip(&bytes)).expect("the decoded answer is JSON");
    assert_eq!(value["id"], json!(7));
    assert_eq!(
        value["result"]["serverInfo"]["name"],
        json!("summrise-console")
    );
}

/// A 304 has no body, so it has nothing to encode; it must keep its validator and `no-store`, and
/// never grow a `Content-Encoding` for a body it does not have.
#[tokio::test]
async fn compression_a_304_keeps_its_validator_and_no_store_without_an_encoding() {
    let fixture = Fixture::new("compression-304");
    let (status, headers, _) = send_raw(fixture.app(), get_accepting("/", None, "gzip")).await;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(header::ETAG)
        .expect("the page carries a validator")
        .to_str()
        .expect("the validator is ASCII")
        .to_owned();

    let request = Request::builder()
        .uri("/")
        .header(header::ACCEPT_ENCODING, "gzip")
        .header(header::IF_NONE_MATCH, etag.clone())
        .body(Body::empty())
        .expect("the request builds");
    let (status, headers, bytes) = send_raw(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty(), "a 304 carries no body");
    assert_eq!(content_encoding(&headers), None);
    assert_eq!(
        headers
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok()),
        Some(etag.as_str())
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
}
