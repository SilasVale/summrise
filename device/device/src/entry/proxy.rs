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
mod tests;
