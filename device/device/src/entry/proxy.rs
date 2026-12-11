//! C3-4 S3: relay one Control-class browser request to the control plane, and answer the browser.
//!
//! The door's demultiplexer hands this module a request the matrix classified as Control in slice
//! C3-4, with an auth state present. The order is the security shape (exec-sheet §4.1): read the
//! bounded body, parse the cookies, verify the assertion offline, `check_origin` (D-S3, the device
//! first gate), build the inner `entry.request.v1`, self-check it with the protocol's closed
//! validator, and only then call upstream - over the same console channel and `ControlPlane` seam
//! the bootstrap calls use ([`super::upstream::http_request`]).
//!
//! The reply side is the only enforcement point in the chain: the protocol layer defines no reply
//! validator, so the defensive parse here - closed five fields, status range, header bounds, the
//! Q2 allowlist, recomputed `content-length` - is what keeps a malformed or hostile console answer
//! from reaching the browser. A refusal never carries the console's own words back: every upstream
//! failure maps to one closed code (§4.3).
//!
//! Audit: exactly one `entry_route` ingress row per attempt that actually called upstream (§4.4),
//! written after the outcome is known, with the mapped browser status and byte count. A refusal
//! before any upstream call writes no row - it never minted a relay, and `record` would refuse a
//! non-request-id trace anyway.

use std::time::Instant;

use axum::body::Body;
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::Response;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use summrise_protocol::{
    EntryCall, ENTRY_OP_HTTP_REQUEST, MAX_ENTRY_HTTP_BODY_BYTES, MAX_ENTRY_HTTP_REPLY_BYTES,
};

use super::audit::{record, Ingress};
use super::auth::{assertion_text, check_origin, random_hex, AuthError, CookieJar, EntryAuth};
use super::door::entry_error;
use super::routes::RouteId;
use super::upstream::{self, UpstreamError};
use crate::mcp::Audit;

/// The largest verifier-side (`EntryCall::validate`) inner body, re-exported for the derivation below.
const INNER_CAP: usize = MAX_ENTRY_HTTP_BODY_BYTES;

/// Allowance for every inner field except the encoded body, at its worst serialization:
/// schema/method/route/entry_device/request_id literals, a 2048-byte path, an 8192-byte query,
/// the 8192-byte header table, a 4096-byte assertion text, and all keys/quotes/separators.
const ENVELOPE_ALLOWANCE: usize = 16 * 1024;

/// The largest plaintext browser body the relay reads.
///
/// Derived backwards from the inner 8MiB cap: the padded-base64 body inflates by 4/3, so the
/// encoded budget is the cap minus the worst-case envelope allowance, and the plaintext budget is
/// three quarters of that. A body over this bound is refused (413) before any upstream call; the
/// protocol `validate()` self-check after construction remains the final word on the serialized
/// inner size (T8).
pub(crate) const MAX_ENTRY_PLAINTEXT_BYTES: usize = (INNER_CAP - ENVELOPE_ALLOWANCE) / 4 * 3;

/// The most response headers one reply may carry, and their largest serialized size (mirrors the
/// protocol's request-side header validate; T18).
const MAX_REPLY_HEADERS: usize = 32;
const MAX_REPLY_HEADERS_SERIALIZED: usize = 8192;

/// The longest padded-base64 text that can decode inside the reply cap.
const MAX_REPLY_BODY_B64_LEN: usize = MAX_ENTRY_HTTP_REPLY_BYTES.div_ceil(3) * 4;

/// The response headers an `entry.reply.v1` may carry to the browser (ruling Q2).
/// `content-length` is not copied from the reply - it is recomputed over the decoded body.
const REPLY_HEADER_ALLOWLIST: [&str; 6] = [
    "content-type",
    "cache-control",
    "etag",
    "location",
    "content-disposition",
    "www-authenticate",
];

/// Whether one browser request header is stripped before the inner build (ruling Q4):
/// the credential carriers and every `x-forwarded-*` claim. Everything else - `origin`
/// included - is forwarded under its lowercase name. (`accept-encoding` is forwarded here and
/// stripped by the console's dispatch, where the compression interaction lives; I-2.)
fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

/// Relay one classified Control/C3-4 request. See the module docs for the gate order.
pub(crate) async fn handle(
    auth: &EntryAuth,
    audit: &Audit,
    entry_device: &str,
    route: RouteId,
    request: Request<Body>,
) -> Response {
    let method = request.method().clone();
    let method_text = method.as_str().to_owned();
    let uri = request.uri().clone();
    let path = uri.path().to_owned();
    let query = uri.query().map(str::to_owned);
    let headers = request.headers().clone();

    // Read the bounded body first: the plaintext bound is derived from the inner cap above, and
    // an over-bound body is refused whole here, before cookies, verify or any upstream call.
    let body_bytes =
        match axum::body::to_bytes(request.into_body(), MAX_ENTRY_PLAINTEXT_BYTES).await {
            Ok(bytes) => bytes,
            Err(_) => {
                return entry_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "entry_body_too_large",
                    Some(route),
                )
            }
        };

    // Cookie gate, then offline verify. No refresh-then-retry (R8): an expired or bad assertion
    // is refused on the spot; the page re-probes /session itself.
    let jar = CookieJar::from_headers(&headers);
    let Some(cookie) = jar.assertion.clone() else {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    };
    let binding_body: Option<Value> = if body_bytes.is_empty() {
        None
    } else {
        serde_json::from_slice(&body_bytes).ok()
    };
    if let Err(error) = auth.verify(&cookie, &method_text, &path, binding_body) {
        return auth_refusal(&error, route);
    }

    // D-S3, the device first gate: a state-changing cookie request must be same-origin. This runs
    // after verify, on the cookie path only (`bearer=false`), and its outcome is never written
    // into the inner body or the audit row.
    if let Err(error) = check_origin(&method, &headers, &auth.allowed_hosts, &jar, false) {
        return auth_refusal(&error, route);
    }

    // The console re-verifies the assertion itself, so it needs the envelope JSON text - the
    // decoded envelope, never the cookie value. Only a just-verified cookie reaches this.
    let assertion = match assertion_text(&cookie) {
        Ok(text) => text,
        Err(error) => return auth_refusal(&error, route),
    };

    // Forward the browser's headers minus the Q4 strip set, names lowercase (axum already folds
    // them), repeated names combined as one list value.
    let mut inner_headers = Map::new();
    for (name, value) in headers.iter() {
        let name = name.as_str();
        if request_header_stripped(name) {
            continue;
        }
        let Ok(text) = value.to_str() else {
            continue;
        };
        match inner_headers.get_mut(name) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(text);
            }
            _ => {
                inner_headers.insert(name.to_owned(), Value::String(text.to_owned()));
            }
        }
    }

    let body_b64 = if body_bytes.is_empty() {
        Value::Null
    } else {
        Value::String(base64::engine::general_purpose::STANDARD.encode(&body_bytes))
    };
    let inner = json!({
        "schema": "entry.request.v1",
        "method": method_text,
        "route": route.as_str(),
        "path": path,
        "query": query,
        "headers": Value::Object(inner_headers),
        "body_b64": body_b64,
        "assertion": assertion,
        "entry_device": entry_device,
        "request_id": random_hex(16),
    });
    let request_id = inner["request_id"]
        .as_str()
        .expect("minted above")
        .to_owned();

    // Local self-check with the protocol's closed validator: exactly ten fields, header bounds,
    // path/query bounds and the serialized inner cap. A failure is a closed refusal with zero
    // upstream calls - headers are never silently truncated to fit (T17).
    let call = EntryCall::new(ENTRY_OP_HTTP_REQUEST, inner);
    if call.validate().is_err() {
        return entry_error(StatusCode::BAD_REQUEST, "bad_request", Some(route));
    }

    let started = Instant::now();
    let outcome = upstream::http_request(auth.control.as_ref(), call.body).await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    // From here the attempt reached upstream: exactly one ingress row, whatever the outcome.
    let (response, status, bytes) = match outcome {
        Err(UpstreamError::Unavailable) => closed(
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
            route,
        ),
        Err(UpstreamError::Timeout) => {
            closed(StatusCode::GATEWAY_TIMEOUT, "entry_upstream_timeout", route)
        }
        Err(UpstreamError::Refused(_)) => {
            closed(StatusCode::BAD_GATEWAY, "entry_upstream_refused", route)
        }
        Err(UpstreamError::Malformed) => {
            closed(StatusCode::BAD_GATEWAY, "entry_upstream_malformed", route)
        }
        Ok(reply) if !reply.ok => {
            // An entry-layer refusal (bad_assertion, route_mismatch, malformed, unknown_op...):
            // one closed 502, and the console's code never reaches the browser (T7/T13).
            closed(StatusCode::BAD_GATEWAY, "entry_upstream_refused", route)
        }
        Ok(reply) => match parse_reply(&reply.body).and_then(assemble) {
            Ok(assembled) => assembled,
            Err(()) => closed(StatusCode::BAD_GATEWAY, "entry_upstream_malformed", route),
        },
    };
    record(
        audit,
        Ingress {
            request_id: &request_id,
            target: "console",
            route,
            status,
            bytes,
            latency_ms,
        },
    )
    .await;
    response
}

/// The closed answer for an auth refusal, in the door's error shape with its route.
fn auth_refusal(error: &AuthError, route: RouteId) -> Response {
    let status = match error {
        AuthError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        AuthError::CrossOrigin => StatusCode::FORBIDDEN,
        AuthError::BadRequest => StatusCode::BAD_REQUEST,
        AuthError::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        AuthError::Upstream(UpstreamError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
        AuthError::Upstream(UpstreamError::Timeout) => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::UNAUTHORIZED,
    };
    entry_error(status, error.code(), Some(route))
}

/// One mapped upstream failure: the closed body the browser gets, its status, and its length
/// (the audit row's `bytes` - exactly what is sent back).
fn closed(status: StatusCode, code: &'static str, route: RouteId) -> (Response, u16, u64) {
    let mut body = serde_json::Map::new();
    body.insert("error".to_owned(), Value::String(code.to_owned()));
    body.insert("route".to_owned(), Value::String(route.as_str().to_owned()));
    body.insert("status".to_owned(), Value::from(status.as_u16()));
    let bytes = serde_json::to_vec(&Value::Object(body)).expect("the closed shape serializes");
    let len = bytes.len() as u64;
    let response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .expect("the closed answer builds");
    (response, status.as_u16(), len)
}

/// A defensively parsed `entry.reply.v1`.
struct ParsedReply {
    status: u16,
    headers: Map<String, Value>,
    body: Vec<u8>,
}

/// Parse one `entry.reply.v1` body whole, or refuse it whole (T18).
///
/// Closed five fields: `schema` must be `entry.reply.v1`; `status` a number in 100..=599;
/// `headers` an object of at most 32 lowercase-named entries serializing to at most 8192 bytes,
/// string values - with one unification: `content-length` may arrive as a JSON number, because
/// the console assembles it as one while every other allowlisted header is a string (m-2). The
/// device recomputes `content-length` over the decoded body either way and never trusts the
/// carried value. `body_b64` must be canonical padded base64 decoding inside the reply cap;
/// `truncated` must be a bool (its value changes nothing on this side beyond honest passthrough).
fn parse_reply(body: &Value) -> Result<ParsedReply, ()> {
    const FIELDS: [&str; 5] = ["schema", "status", "headers", "body_b64", "truncated"];
    let object = body.as_object().ok_or(())?;
    if object.len() != FIELDS.len() || FIELDS.iter().any(|field| !object.contains_key(*field)) {
        return Err(());
    }
    if object.get("schema").and_then(Value::as_str) != Some("entry.reply.v1") {
        return Err(());
    }
    let status = object.get("status").and_then(Value::as_u64).ok_or(())?;
    if !(100..=599).contains(&status) {
        return Err(());
    }
    let status = u16::try_from(status).map_err(|_| ())?;
    // Constructibility is implied by the range, but keep the refusal closed if that ever changes.
    StatusCode::from_u16(status).map_err(|_| ())?;

    let headers = object.get("headers").and_then(Value::as_object).ok_or(())?;
    if headers.len() > MAX_REPLY_HEADERS
        || serde_json::to_vec(headers)
            .map_or(true, |text| text.len() > MAX_REPLY_HEADERS_SERIALIZED)
    {
        return Err(());
    }
    for (name, value) in headers {
        let name_ok = !name.is_empty()
            && name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
            });
        let value_ok = value.is_string() || (name == "content-length" && value.as_u64().is_some());
        if !name_ok || !value_ok {
            return Err(());
        }
    }

    let encoded = object.get("body_b64").and_then(Value::as_str).ok_or(())?;
    if encoded.len() > MAX_REPLY_BODY_B64_LEN {
        return Err(());
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| ())?;
    // Canonical padded form only: the text must be exactly what the decoded bytes re-encode to,
    // which refuses padding-less or excess-bit spellings a lenient decoder might accept.
    if base64::engine::general_purpose::STANDARD.encode(&decoded) != encoded
        || decoded.len() > MAX_ENTRY_HTTP_REPLY_BYTES
    {
        return Err(());
    }
    if !object.get("truncated").is_some_and(Value::is_boolean) {
        return Err(());
    }
    Ok(ParsedReply {
        status,
        headers: headers.clone(),
        body: decoded,
    })
}

/// Assemble the browser response from a parsed reply: the Q2 allowlist only (every other header
/// is dropped, the reply stands - T15), and `content-length` recomputed over the actual,
/// possibly truncated, body (T14). A `truncated` reply passes its bytes through untouched and
/// gains no completeness claim.
fn assemble(parsed: ParsedReply) -> Result<(Response, u16, u64), ()> {
    let len = parsed.body.len() as u64;
    let mut builder = Response::builder().status(parsed.status);
    for name in REPLY_HEADER_ALLOWLIST {
        if let Some(Value::String(text)) = parsed.headers.get(name) {
            let value = HeaderValue::from_str(text).map_err(|_| ())?;
            builder = builder.header(name, value);
        }
    }
    builder = builder.header(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).expect("digits are a header value"),
    );
    let response = builder.body(Body::from(parsed.body)).map_err(|_| ())?;
    Ok((response, parsed.status, len))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::extract::ConnectInfo;
    use axum::http::HeaderMap;
    use serde_json::json;
    use summrise_protocol::{EntryReply, MAX_ENTRY_HTTP_BODY_BYTES};
    use tower::ServiceExt as _;

    use super::*;
    use crate::entry::test_support::{self, AuthDoor};
    use crate::entry::upstream::{fake::FakeControlPlane, UpstreamError};

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn reply_ok(
        status: u16,
        headers: Map<String, Value>,
        body: &[u8],
        truncated: bool,
    ) -> EntryReply {
        EntryReply::ok(json!({
            "schema": "entry.reply.v1",
            "status": status,
            "headers": Value::Object(headers),
            "body_b64": b64(body),
            "truncated": truncated,
        }))
    }

    fn header_map(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn browser(
        method: &str,
        path: &str,
        cookie: Option<String>,
        extra: &[(&str, String)],
        body: Vec<u8>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        for (name, value) in extra {
            builder = builder.header(*name, value.as_str());
        }
        builder.body(Body::from(body)).expect("a request")
    }

    async fn ask(door: &AuthDoor, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = request;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
        let response = door
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body")
            .to_vec();
        (status, headers, bytes)
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    /// T1: a valid cookie relays exactly once, with the closed inner shape, and the reply's
    /// status/body/allowlisted header reach the browser untouched.
    #[tokio::test]
    async fn t1_a_valid_cookie_relays_once_and_passes_the_reply_through() {
        let door = test_support::auth_door();
        let payload = br#"{"fleet":[]}"#;
        door.control.answer(vec![Ok(reply_ok(
            200,
            header_map(&[("content-type", json!("application/json"))]),
            payload,
            false,
        ))]);
        let cookie = door.live_cookie();
        let (status, headers, body) = ask(
            &door,
            browser(
                "GET",
                "/fleet",
                Some(cookie.clone()),
                &[("accept", "application/json".into())],
                Vec::new(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, payload);
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("application/json")
        );

        assert_eq!(door.control.calls(), 1);
        let seen = door.control.seen();
        let inner = &seen[0].body;
        assert_eq!(seen[0].op, ENTRY_OP_HTTP_REQUEST);
        assert_eq!(inner["schema"], "entry.request.v1");
        assert_eq!(inner["method"], "GET");
        assert_eq!(inner["route"], "fleet.list");
        assert_eq!(inner["path"], "/fleet");
        assert_eq!(inner["query"], Value::Null);
        assert_eq!(inner["body_b64"], Value::Null);
        let device = inner["entry_device"].as_str().expect("entry_device");
        assert_eq!(device.len(), 64);
        assert!(device
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        let rid = inner["request_id"].as_str().expect("request_id");
        assert_eq!(rid.len(), 32);
        assert!(rid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        // The assertion handed to the console is the envelope JSON text, not the cookie value.
        let assertion = inner["assertion"].as_str().expect("assertion text");
        assert!(assertion.starts_with('{'), "{assertion}");
        assert!(
            !assertion.contains(&cookie),
            "the cookie value itself is never forwarded"
        );
        assert_eq!(inner["headers"]["accept"], "application/json");
    }

    /// T2: no cookie is a closed refusal before any upstream call.
    #[tokio::test]
    async fn t2_no_cookie_is_refused_with_zero_upstream_calls() {
        let door = test_support::auth_door();
        let (status, _, body) = ask(&door, browser("GET", "/fleet", None, &[], Vec::new())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(text(&body).contains("entry_auth_required"));
        assert_eq!(door.control.calls(), 0);
    }

    /// T3: an expired or tampered assertion is refused (R8: no refresh-then-retry), calls==0.
    #[tokio::test]
    async fn t3_expired_and_tampered_assertions_are_refused_with_zero_calls() {
        let door = test_support::auth_door();
        for cookie in [door.expired_cookie(), door.tampered_cookie()] {
            let (status, _, _) = ask(
                &door,
                browser("GET", "/fleet", Some(cookie), &[], Vec::new()),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(door.control.calls(), 0);
    }

    /// T4 (D-S3): a state-changing cookie POST with no Origin and no Sec-Fetch-Site same-origin
    /// fallback is refused; a foreign origin is refused; the exact door origin, or the
    /// Sec-Fetch-Site fallback, is admitted.
    #[tokio::test]
    async fn t4_origin_gate_on_state_changing_requests() {
        let door = test_support::auth_door();
        door.control.answer(vec![
            Ok(reply_ok(200, header_map(&[]), b"one", false)),
            Ok(reply_ok(200, header_map(&[]), b"two", false)),
        ]);
        let post = |origin: Option<&str>, fetch: Option<&str>| {
            let cookie = door.live_cookie();
            let mut extra: Vec<(&str, String)> = vec![];
            // Leak-free owned pairs via the request builder below: emulate by collecting here.
            let owned: Vec<(String, String)> = origin
                .into_iter()
                .map(|o| ("origin".to_string(), o.to_string()))
                .chain(
                    fetch
                        .into_iter()
                        .map(|f| ("sec-fetch-site".to_string(), f.to_string())),
                )
                .collect();
            for (name, value) in &owned {
                extra.push((name.as_str(), value.clone()));
            }
            // `extra` borrows `owned` only until the request is built inside browser().
            browser("POST", "/tokens", Some(cookie), &extra, b"{}".to_vec())
        };
        // NOTE: `browser` consumes the pairs while `owned` is still alive in this closure scope
        // on each call (the request owns copies), so the borrow above is sound per call.
        let (status, _, _) = ask(&door, post(None, None)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "no Origin, no Sec-Fetch fallback"
        );
        let (status, _, _) = ask(&door, post(Some("https://evil.example"), None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "foreign origin");
        assert_eq!(door.control.calls(), 0);

        let (status, _, _) = ask(&door, post(Some("https://localhost"), None)).await;
        assert_eq!(status, StatusCode::OK, "the door's exact origin");
        let (status, _, _) = ask(&door, post(None, Some("same-origin"))).await;
        assert_eq!(status, StatusCode::OK, "the Sec-Fetch-Site fallback");
        assert_eq!(door.control.calls(), 2);
    }

    /// T5: the classification gate is unchanged for everything the relay does not take:
    /// Target 501, Refused 403, unknown 404, bad path 400 - all with zero upstream calls.
    #[tokio::test]
    async fn t5_classification_gate_for_non_relayed_rows() {
        let door = test_support::auth_door();
        let cookie = door.live_cookie();
        let (status, _, body) = ask(
            &door,
            browser("POST", "/mcp/x", Some(cookie.clone()), &[], b"{}".to_vec()),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert!(text(&body).contains("mcp.device"), "{}", text(&body));
        let (status, _, _) = ask(
            &door,
            browser(
                "GET",
                "/devices/abc/channel",
                Some(cookie.clone()),
                &[],
                Vec::new(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = ask(
            &door,
            browser("GET", "/nope", Some(cookie.clone()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, body) = ask(
            &door,
            browser("GET", "/fleet/%2e%2e", Some(cookie), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(text(&body).contains("entry_path_invalid"));
        assert_eq!(door.control.calls(), 0);
    }

    /// T6: without an auth state the C3-4 rows keep the closed 501 - no unauthenticated relay.
    #[tokio::test]
    async fn t6_no_auth_state_keeps_the_closed_501() {
        let state = test_support::state();
        let mut request = browser(
            "GET",
            "/fleet",
            Some("summrise_entry=whatever".into()),
            &[],
            Vec::new(),
        );
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
        let response = crate::entry::door::public_router(state)
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("JSON");
        assert_eq!(parsed["error"], "entry_not_routed");
        assert_eq!(parsed["route"], "fleet.list");
    }

    /// T7: upstream failures map to the closed browser codes; a bad reply is a whole 502; the
    /// console's own words never reach the browser.
    #[tokio::test]
    async fn t7_upstream_failure_mapping() {
        let door = test_support::auth_door();
        let mut wrong_schema = reply_ok(200, header_map(&[]), b"x", false);
        wrong_schema.body["schema"] = json!("entry.reply.v999");
        let mut unpadded = reply_ok(200, header_map(&[]), b"hello", false);
        unpadded.body["body_b64"] = json!("aGVsbG8");
        let mut missing_status = reply_ok(200, header_map(&[]), b"x", false);
        missing_status
            .body
            .as_object_mut()
            .expect("object")
            .remove("status");
        door.control.answer(vec![
            Err(UpstreamError::Unavailable),
            Err(UpstreamError::Timeout),
            Err(UpstreamError::Refused("bad_assertion".into())),
            Ok(EntryReply::refused("malformed")),
            Ok(wrong_schema),
            Ok(unpadded),
            Ok(missing_status),
        ]);
        let cookie = door.live_cookie();
        let cases = [
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "entry_upstream_unavailable",
            ),
            (StatusCode::GATEWAY_TIMEOUT, "entry_upstream_timeout"),
            (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
            (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
            (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
            (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
            (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
        ];
        for (want_status, want_code) in cases {
            let (status, _, body) = ask(
                &door,
                browser("GET", "/fleet", Some(cookie.clone()), &[], Vec::new()),
            )
            .await;
            assert_eq!(status, want_status, "{}", text(&body));
            let parsed: Value = serde_json::from_slice(&body).expect("JSON");
            assert_eq!(parsed["error"], want_code);
            assert_eq!(parsed["route"], "fleet.list");
            assert_eq!(parsed["status"], status.as_u16());
            assert!(
                !text(&body).contains("bad_assertion"),
                "console words never leak"
            );
            assert!(!text(&body).contains("/fleet"), "the path is never echoed");
            assert!(
                !text(&body).contains("summrise_entry"),
                "the cookie is never echoed"
            );
        }
        assert_eq!(door.control.calls(), cases.len());
    }

    /// T8: the plaintext bound is the derived constant - just inside relays with the serialized
    /// inner at/under 8MiB, just outside is a 413 before upstream.
    #[tokio::test]
    async fn t8_body_bound_just_inside_and_outside() {
        let door = test_support::auth_door();
        door.control
            .answer(vec![Ok(reply_ok(200, header_map(&[]), b"ok", false))]);
        let inside = vec![b'a'; MAX_ENTRY_PLAINTEXT_BYTES - 1024];
        let (status, _, _) = ask(
            &door,
            browser(
                "POST",
                "/tokens",
                Some(door.live_cookie()),
                &[("origin", "https://localhost".into())],
                inside,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let seen = door.control.seen();
        let serialized = serde_json::to_vec(&seen[0].body).expect("serializes");
        assert!(
            serialized.len() <= MAX_ENTRY_HTTP_BODY_BYTES,
            "{} over the inner cap",
            serialized.len()
        );

        let over = vec![b'a'; MAX_ENTRY_PLAINTEXT_BYTES + 1];
        let events_before = door.events().len();
        let (status, _, body) = ask(
            &door,
            browser(
                "POST",
                "/tokens",
                Some(door.live_cookie()),
                &[("origin", "https://localhost".into())],
                over,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(text(&body).contains("entry_body_too_large"));
        assert_eq!(
            door.control.calls(),
            1,
            "the over-bound body never reaches upstream"
        );
        assert_eq!(
            door.events().len(),
            events_before,
            "a pre-upstream refusal writes no row"
        );
    }

    /// T9: one ingress row per relayed attempt - success and refusal alike - joining on the
    /// request id, with the mapped status and the bytes actually sent back; no path/body/assertion.
    #[tokio::test]
    async fn t9_one_audit_row_per_relayed_attempt() {
        let door = test_support::auth_door();
        door.control.answer(vec![
            Ok(reply_ok(200, header_map(&[]), b"payload", false)),
            Err(UpstreamError::Refused("route_mismatch".into())),
        ]);
        let (status, _, body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let success_row = door.events()[0].clone();
        let seen = door.control.seen();
        assert_eq!(success_row["kind"], "entry_route");
        assert_eq!(success_row["trace"], seen[0].body["request_id"]);
        assert_eq!(success_row["route"], "fleet.list");
        assert_eq!(success_row["target"], "console");
        assert_eq!(success_row["status"], 200);
        assert_eq!(success_row["bytes"], body.len() as u64);
        assert!(success_row["latency_ms"].as_u64().is_some());
        let row_text = success_row.to_string();
        assert!(
            !row_text.contains("/fleet"),
            "no raw path in the row: {row_text}"
        );
        assert!(
            success_row.get("path").is_none()
                && success_row.get("body").is_none()
                && success_row.get("assertion").is_none()
        );

        let (status, _, error_body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let events = door.events();
        assert_eq!(events.len(), 2, "exactly one row per attempt");
        assert_eq!(events[1]["status"], 502);
        assert_eq!(events[1]["bytes"], error_body.len() as u64);
        assert_eq!(
            events[1]["trace"],
            door.control.seen()[1].body["request_id"]
        );
    }

    /// T10 (Q4/C-1): credential carriers and every x-forwarded-* claim are stripped from the
    /// inner headers; origin and ordinary headers are forwarded.
    #[tokio::test]
    async fn t10_request_header_filtering() {
        let door = test_support::auth_door();
        door.control
            .answer(vec![Ok(reply_ok(200, header_map(&[]), b"ok", false))]);
        let extra: Vec<(&str, String)> = vec![
            ("authorization", "Bearer secret-token".into()),
            ("x-forwarded-user", "mallory".into()),
            ("x-forwarded-proto", "https".into()),
            ("x-custom", "kept".into()),
            ("origin", "https://localhost".into()),
            ("accept", "application/json".into()),
        ];
        let (status, _, _) = ask(
            &door,
            browser(
                "GET",
                "/fleet",
                Some(door.live_cookie()),
                &extra,
                Vec::new(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let seen = door.control.seen();
        let headers = seen[0].body["headers"].as_object().expect("headers object");
        for stripped in [
            "authorization",
            "cookie",
            "host",
            "content-length",
            "x-forwarded-user",
            "x-forwarded-proto",
        ] {
            assert!(
                !headers.contains_key(stripped),
                "{stripped} reached the inner build"
            );
        }
        assert_eq!(headers["origin"], "https://localhost");
        assert_eq!(headers["accept"], "application/json");
        assert_eq!(headers["x-custom"], "kept");
    }

    /// T11: two overlapping relays get distinct request ids and their own replies (the in-flight
    /// cap itself is the console_entry layer's existing test - I1's downgraded lock face).
    #[tokio::test]
    async fn t11_concurrent_relays_do_not_cross() {
        let door = test_support::auth_door_with(
            FakeControlPlane::new().with_delay(std::time::Duration::from_millis(50)),
        );
        door.control.answer(vec![
            Ok(reply_ok(200, header_map(&[]), b"first", false)),
            Ok(reply_ok(200, header_map(&[]), b"second", false)),
        ]);
        let one = browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new());
        let two = browser("GET", "/tools", Some(door.live_cookie()), &[], Vec::new());
        let (a, b) = tokio::join!(ask(&door, one), ask(&door, two));
        assert_eq!(a.0, StatusCode::OK);
        assert_eq!(b.0, StatusCode::OK);
        let mut bodies = vec![text(&a.2), text(&b.2)];
        bodies.sort();
        assert_eq!(
            bodies,
            ["first", "second"],
            "each reply reached its own browser"
        );
        let seen = door.control.seen();
        assert_ne!(seen[0].body["request_id"], seen[1].body["request_id"]);
        let mut routes: Vec<&str> = seen
            .iter()
            .map(|c| c.body["route"].as_str().expect("route"))
            .collect();
        routes.sort();
        assert_eq!(routes, ["fleet.list", "tools.list"]);
        assert_eq!(door.events().len(), 2);
    }

    /// T12 (Q7): a handler's non-200 status passes through as the browser status, body intact.
    #[tokio::test]
    async fn t12_non_200_status_passes_through() {
        let door = test_support::auth_door();
        door.control.answer(vec![
            Ok(reply_ok(
                404,
                header_map(&[("content-type", json!("text/plain"))]),
                b"missing",
                false,
            )),
            Ok(reply_ok(401, header_map(&[]), b"denied", false)),
        ]);
        let (status, headers, body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, b"missing");
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/plain")
        );
        let (status, _, body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, b"denied");
    }

    /// T13 (Q1): a console route_mismatch refusal is a closed 502 - the literal never reaches
    /// the browser.
    #[tokio::test]
    async fn t13_route_mismatch_is_a_closed_502() {
        let door = test_support::auth_door();
        door.control
            .answer(vec![Ok(EntryReply::refused("route_mismatch"))]);
        let (status, _, body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let text = text(&body);
        assert!(text.contains("entry_upstream_refused"), "{text}");
        assert!(
            !text.contains("route_mismatch"),
            "the console code never leaks: {text}"
        );
    }

    /// T14 (Q6/R3): a truncated reply passes its cut body through with the status and allowlisted
    /// headers intact, content-length recomputed over the cut bytes - here the console's numeric
    /// content-length (m-2) is accepted and then overwritten.
    #[tokio::test]
    async fn t14_truncated_reply_passes_through_with_recomputed_length() {
        let door = test_support::auth_door();
        door.control.answer(vec![Ok(reply_ok(
            200,
            header_map(&[
                ("content-type", json!("text/plain")),
                ("content-length", json!(999)),
            ]),
            b"partial",
            true,
        ))]);
        let (status, headers, body) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"partial");
        assert_eq!(
            headers.get("content-length").and_then(|v| v.to_str().ok()),
            Some("7")
        );
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/plain")
        );
    }

    /// T15 (Q2/C-2): non-allowlisted reply headers are dropped, the reply stands; allowlisted
    /// ones (cache-control included, checked at the assembly seam below the door's no-store
    /// layer) pass.
    #[tokio::test]
    async fn t15_reply_header_allowlist_drops_and_keeps() {
        let door = test_support::auth_door();
        door.control.answer(vec![Ok(reply_ok(
            200,
            header_map(&[
                ("set-cookie", json!("summrise_entry=evil")),
                ("authorization", json!("Bearer evil")),
                ("x-custom", json!("dropped")),
                ("content-type", json!("application/json")),
            ]),
            b"{}",
            false,
        ))]);
        let (status, headers, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers.get("set-cookie").is_none(),
            "set-cookie never crosses"
        );
        assert!(headers.get("authorization").is_none());
        assert!(
            headers.get("x-custom").is_none(),
            "a non-allowlisted header is dropped, not fatal"
        );
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("application/json")
        );

        // Below the door layers, assembly keeps the full Q2 set with values intact.
        let parsed = parse_reply(
            &EntryReply::ok(json!({
                "schema": "entry.reply.v1",
                "status": 200,
                "headers": {
                    "content-type": "application/json",
                    "cache-control": "max-age=60",
                    "etag": "\"tag\"",
                    "location": "/elsewhere",
                    "content-disposition": "attachment",
                    "www-authenticate": "Bearer",
                    "x-other": "dropped"
                },
                "body_b64": b64(b"body"),
                "truncated": false,
            }))
            .body,
        )
        .expect("a well-formed reply parses");
        let (response, _, _) = assemble(parsed).expect("assembly");
        let kept = response.headers();
        for name in [
            "content-type",
            "cache-control",
            "etag",
            "location",
            "content-disposition",
            "www-authenticate",
        ] {
            assert!(kept.get(name).is_some(), "{name} kept");
        }
        assert!(kept.get("x-other").is_none());
    }

    /// T16: every pre-upstream refusal (no cookie, bad assertion, cross-origin) writes zero rows
    /// and makes zero calls.
    #[tokio::test]
    async fn t16_pre_upstream_refusals_write_no_audit_row() {
        let door = test_support::auth_door();
        let (status, _, _) = ask(&door, browser("GET", "/fleet", None, &[], Vec::new())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = ask(
            &door,
            browser(
                "GET",
                "/fleet",
                Some(door.tampered_cookie()),
                &[],
                Vec::new(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = ask(
            &door,
            browser(
                "POST",
                "/tokens",
                Some(door.live_cookie()),
                &[("origin", "https://evil.example".into())],
                b"{}".to_vec(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(door.control.calls(), 0);
        assert!(
            door.events().is_empty(),
            "no ingress row without an upstream attempt"
        );
    }

    /// T17: a 33rd forwarded header, or a header table serializing past 8192, is refused by the
    /// local validate with zero calls - never silently truncated.
    #[tokio::test]
    async fn t17_request_header_overflow_is_refused() {
        let door = test_support::auth_door();
        let many: Vec<(String, String)> = (0..33)
            .map(|i| (format!("x-h{i}"), "v".to_string()))
            .collect();
        let extra: Vec<(&str, String)> =
            many.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
        // `browser` copies the values into the request; `many` outlives the call below.
        let request = browser(
            "GET",
            "/fleet",
            Some(door.live_cookie()),
            &extra,
            Vec::new(),
        );
        let (status, _, _) = ask(&door, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(door.control.calls(), 0);

        let big = "a".repeat(9000);
        let (status, _, _) = ask(
            &door,
            browser(
                "GET",
                "/fleet",
                Some(door.live_cookie()),
                &[("x-big", big)],
                Vec::new(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(door.control.calls(), 0);
    }

    /// T18: reply header/status boundaries - 33 headers, an over-long header table, a non-lowercase
    /// name, a non-string value, and statuses 0/99/600 are each a whole closed 502; the legal
    /// criticals (32 headers, statuses 100 and 599) pass through.
    #[tokio::test]
    async fn t18_reply_boundaries() {
        let door = test_support::auth_door();
        let mut thirty_three = Map::new();
        for i in 0..33 {
            thirty_three.insert(format!("x-h{i}"), json!("v"));
        }
        let one = |reply: EntryReply| {
            door.control.answer(vec![Ok(reply)]);
        };
        one(reply_ok(200, thirty_three, b"x", false));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "33 reply headers");

        one(reply_ok(
            200,
            header_map(&[("x-big", json!("a".repeat(9000)))]),
            b"x",
            false,
        ));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "reply headers over 8192 serialized"
        );

        one(reply_ok(
            200,
            header_map(&[("Content-Type", json!("text/plain"))]),
            b"x",
            false,
        ));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "a non-lowercase reply header name"
        );

        one(reply_ok(
            200,
            header_map(&[("content-type", json!(123))]),
            b"x",
            false,
        ));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "a non-string reply header value"
        );

        let base = door.control.calls();
        for bad_status in [0u16, 99, 600] {
            one(reply_ok(bad_status, header_map(&[]), b"x", false));
            let (status, _, _) = ask(
                &door,
                browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_GATEWAY, "status {bad_status}");
        }
        assert_eq!(door.control.calls(), base + 3);

        let mut thirty_two = Map::new();
        thirty_two.insert("content-type".to_string(), json!("text/plain"));
        for i in 0..31 {
            thirty_two.insert(format!("x-h{i}"), json!("v"));
        }
        one(reply_ok(100, thirty_two, b"x", false));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status.as_u16(), 100, "a legal critical status passes");

        one(reply_ok(599, header_map(&[]), b"x", false));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status.as_u16(), 599);
    }
}
