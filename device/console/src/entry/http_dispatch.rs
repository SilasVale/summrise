//! The `http.request` half of the entry door (C3-4): the forwardable route table, the
//! classification that checks a claimed route, and the dispatch that runs one inner page
//! request through this console's own router.
//!
//! The assertion is re-verified here against the console's root key, the credential headers
//! are stripped, and exactly one `entry_route` audit row is written per dispatch. The bootstrap
//! operations and the stream half stay in [`super`].

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request};
use axum::Router;
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use summrise_protocol::{EntryReply, MAX_ENTRY_HTTP_REPLY_BYTES};
use tower::ServiceExt as _;

use crate::http::AppState;

use super::verify_assertion;

/// The routes an `http.request` may forward to: the control-plane rows of the entry matrix
/// (C3-4) that this console's router also serves, minus the C3-3 browser-auth flow
/// (`/auth`, `/next`, `/logout`), which stays on the bootstrap operations exclusively.
/// The claimed route name is checked against the console's own classification of the
/// method+path (lead ruling Q1); the router remains the thing that actually serves it.
const FORWARDABLE_ROUTES: &[(&str, &str, &str)] = &[
    ("enroll.create", "POST", "/enroll"),
    ("devices.register", "POST", "/devices"),
    ("mesh.status", "GET", "/mesh"),
    ("fleet.mesh", "GET", "/fleet/:id/mesh"),
    ("fleet.list", "GET", "/fleet"),
    ("fleet.rename", "POST", "/fleet/:id/name"),
    ("fleet.connections.list", "GET", "/fleet/:id/connections"),
    ("fleet.connections.save", "POST", "/fleet/:id/connections"),
    (
        "fleet.connections.remove",
        "DELETE",
        "/fleet/:id/connections/:connection",
    ),
    ("fleet.tools", "GET", "/fleet/:id/tools"),
    ("fleet.remove", "DELETE", "/fleet/:id"),
    ("tools.list", "GET", "/tools"),
    ("grants.create", "POST", "/grants"),
    ("tokens.list", "GET", "/tokens"),
    ("tokens.create", "POST", "/tokens"),
    ("tokens.revoke", "DELETE", "/tokens/:id"),
    ("tokens.rotate", "POST", "/tokens/:id/rotate"),
    ("workspace.read", "GET", "/workspace"),
    ("workspace.policy", "POST", "/workspace/policy"),
    ("workspace.grants", "POST", "/workspace/grants"),
    ("workspace.grant.revoke", "POST", "/workspace/grants/revoke"),
    ("mcp.aggregate", "POST", "/mcp/all"),
    ("audit.list", "GET", "/audit"),
    ("installer.facts", "GET", "/installer"),
    ("installer.download", "GET", "/installer/download"),
    ("audit.export", "GET", "/audit/export"),
    ("audit.source", "GET", "/audit/source"),
    ("audit.day", "GET", "/audit/day"),
    ("audit.join", "GET", "/audit/join"),
    ("journal.read", "GET", "/journal/read"),
    ("journal.day", "GET", "/journal/day"),
    ("denials.list", "GET", "/denials"),
    ("ops.query", "GET", "/ops/query"),
    ("ops.events", "GET", "/ops/events"),
    ("ops.capability", "POST", "/ops/capability"),
    ("ops.heartbeat", "POST", "/ops/heartbeat"),
    ("ops.replay", "GET", "/ops/replay"),
    ("ops.frames.pack", "GET", "/ops/frames/pack"),
    ("ops.health", "GET", "/ops/health"),
    ("ops.takeover", "POST", "/ops/takeover"),
    ("activity.shot", "GET", "/activity/shot/:device/:id"),
];

/// The path's segments: `/fleet/x` is `["fleet", "x"]`, `/` is empty.
fn path_segments(path: &str) -> Vec<&str> {
    if path == "/" {
        Vec::new()
    } else {
        path[1..].split('/').collect()
    }
}

/// Classify one method+path pair against [`FORWARDABLE_ROUTES`], most specific row first
/// (fewest `:name` segments, as the entry door's own classifier does). `None` means no
/// forwardable row names this pair, or two rows tie - both are answered as a mismatch.
fn classify_forwardable(method: &str, path: &str) -> Option<&'static str> {
    let actual = path_segments(path);
    let mut best: Option<(&'static str, usize)> = None;
    for &(id, row_method, template) in FORWARDABLE_ROUTES {
        if row_method != method {
            continue;
        }
        let pattern = path_segments(template);
        if pattern.len() != actual.len() {
            continue;
        }
        let mut params = 0usize;
        let mut matches = true;
        for (expected, segment) in pattern.iter().zip(actual.iter()) {
            if expected.starts_with(':') {
                // An empty segment (a doubled slash) names no parameter value.
                if segment.is_empty() {
                    matches = false;
                    break;
                }
                params += 1;
            } else if expected != segment {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        match best {
            None => best = Some((id, params)),
            Some((_best_id, best_params)) if params < best_params => best = Some((id, params)),
            Some((best_id, best_params)) if params == best_params && best_id != id => {
                return None;
            }
            _ => {}
        }
    }
    best.map(|(id, _)| id)
}

/// Whether one inner request header may be forwarded (ruling Q4). The stripped names are the
/// ones that could let the entry device present a *different* identity than the verified
/// assertion: Access outranks the entry identity, so a forwarded `authorization` or `cookie`
/// would let the device's claim become the highest-priority identity on the request.
/// `accept-encoding` is stripped for a second reason, accounted at the match below: it is the
/// one deliberate addition to Q4's literal list, and Q2's closed reply allowlist is why.
pub(super) fn http_header_forwarded(name: &str) -> bool {
    // The Access assertion header rides with `authorization`: it outranks the entry
    // identity in `identity_from`, so forwarding it would let the device's claim become
    // the highest-priority (owner) identity instead of the verified assertion's.
    // `accept-encoding`: the entry dispatch runs this same router, whose outermost
    // CompressionLayer takes the forwarded offer up on a JSON answer over its size
    // floor - and the reply allowlist (ruling Q2) has no `content-encoding` to name
    // that coding, so the entry device would receive compressed bytes labelled as
    // identity. Stripping the offer keeps both rulings true at once: the inner answer
    // stays identity and its absent coding header stays honest. Direct requests never
    // pass through here, so their CompressionLayer offers are untouched.
    name != crate::access::ACCESS_HEADER
        && !matches!(
            name,
            "authorization" | "cookie" | "host" | "content-length" | "accept-encoding"
        )
        && !name.starts_with("x-forwarded-")
}

/// The response headers an `entry.reply.v1` may carry (ruling Q2). `set-cookie` and
/// `authorization` are never on it; a header outside the allowlist is dropped, never a
/// refusal of the whole reply. `content-length` is not copied from the response - it is
/// recomputed over the body actually returned when the reply is assembled.
const REPLY_HEADER_ALLOWLIST: [&str; 6] = [
    "content-type",
    "cache-control",
    "etag",
    "location",
    "content-disposition",
    "www-authenticate",
];

/// The allowlisted subset of one response's headers, as the reply's header map.
pub(super) fn reply_headers(headers: &HeaderMap) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for name in REPLY_HEADER_ALLOWLIST {
        if let Some(value) = headers.get(name) {
            if let Ok(text) = value.to_str() {
                out.insert(name.to_owned(), Value::String(text.to_owned()));
            }
        }
    }
    out
}

/// Standard padded base64: the alphabet `entry.request.v1`'s `body_b64` decoding accepts,
/// so the reply encodes in the same dialect it decodes.
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let triple = ((chunk[0] as u32) << 16) | ((second as u32) << 8) | third as u32;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Assemble one `entry.reply.v1` body. The serialized inner text - base64 inflation
/// included - never exceeds [`MAX_ENTRY_HTTP_REPLY_BYTES`]: the raw body is cut until the
/// whole reply fits, and `truncated` says so (ruling Q6). Status and the allowlisted
/// headers survive a truncation; `content-length` always names the body actually carried.
pub(super) fn entry_reply_body(
    status: u16,
    mut headers: serde_json::Map<String, Value>,
    mut bytes: Vec<u8>,
    mut truncated: bool,
) -> Value {
    loop {
        headers.insert("content-length".to_owned(), json!(bytes.len()));
        let body = json!({
            "schema": "entry.reply.v1",
            "status": status,
            "headers": Value::Object(headers.clone()),
            "body_b64": base64_encode(&bytes),
            "truncated": truncated,
        });
        let len = serde_json::to_vec(&body).map_or(usize::MAX, |text| text.len());
        if len <= MAX_ENTRY_HTTP_REPLY_BYTES || bytes.is_empty() {
            return body;
        }
        // Removing k raw bytes removes ~4k/3 encoded characters, so cutting three quarters
        // of the excess (at least one byte) converges in a step or two.
        let cut = ((len - MAX_ENTRY_HTTP_REPLY_BYTES) * 3 / 4).max(1);
        bytes.truncate(bytes.len().saturating_sub(cut));
        truncated = true;
    }
}

/// `http.request`: dispatch one inner page request, then write the dispatch's one audit row.
///
/// The row (ruling Q3) is written on every outcome of this arm - refusal included - with
/// kind `entry_route` (the device ingress row's kind, so the two records join on the shared
/// request id in `trace`), the claiming entry device, the verified principal as `actor`
/// when the assertion verified, and for a refusal the closed code as `detail`. Rows the
/// routed handler writes itself are its own affair and do not count against the one.
pub(super) async fn http_request(router: &Router, app: &AppState, body: &Value) -> EntryReply {
    let entry_device = body
        .get("entry_device")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let request_id = body
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let (reply, actor) = http_dispatch(router, app, body).await;
    let (status, detail) = if reply.ok {
        (
            reply
                .body
                .get("status")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u16,
            None,
        )
    } else {
        (
            0,
            reply
                .body
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    };
    audit_http_dispatch(
        app,
        &entry_device,
        &request_id,
        status,
        detail.as_deref(),
        actor.as_deref(),
    )
    .await;
    reply
}

/// The one `entry_route` audit row an http dispatch writes (ruling Q3): the claiming
/// entry device, the shared request id as `trace`, the router status when answered or the
/// closed refusal code as `detail` when refused, and the verified principal's hex as
/// `actor` when the assertion verified.
pub(super) async fn audit_http_dispatch(
    app: &AppState,
    entry_device: &str,
    request_id: &str,
    status: u16,
    detail: Option<&str>,
    actor: Option<&str>,
) {
    app.audit
        .append(&crate::audit::Entry {
            ts_ms: (app.now)(),
            kind: "entry_route",
            device_id: Some(entry_device),
            status,
            detail,
            tool: None,
            token_id: None,
            caller: None,
            txn: None,
            machine_seq: None,
            trace: Some(request_id),
            actor,
        })
        .await;
}

/// Run one validated `http.request` body through the router, or refuse it at the entry layer.
///
/// The order is the security shape and each step fails closed with its own code: the
/// assertion is re-verified against this console's root key (the device's claim of an
/// identity is evidence, not proof - and no holder proof is consulted, ruling Q9), the
/// encoded body must decode, and the claimed route must be the route this console itself
/// classifies for the method+path. Only then is a request built - with the credential
/// headers stripped (ruling Q4), so the verified assertion, carried as the entry extension,
/// is the one identity the handlers can see; under that identity a POST needs no session
/// CSRF token because the signature-and-window check above is the credential (ruling Q5,
/// entry branch only). Whatever status the router then answers is carried back (ruling Q7).
/// Returns the reply and, when the assertion verified, the principal's hex for the audit row.
pub(super) async fn http_dispatch(
    router: &Router,
    app: &AppState,
    body: &Value,
) -> (EntryReply, Option<String>) {
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    let (Some(method), Some(claimed_route), Some(path), Some(assertion)) = (
        text("method"),
        text("route"),
        text("path"),
        text("assertion"),
    ) else {
        // `validate` in `handle` already closed this shape; unreachable in practice.
        return (EntryReply::refused("malformed"), None);
    };
    let principal = match verify_assertion(app, assertion, (app.now)()) {
        Ok(principal) => principal,
        Err(code) => return (EntryReply::refused(code), None),
    };
    let actor = principal.principal.as_hex();
    let request_bytes = match body.get("body_b64") {
        None | Some(Value::Null) => Vec::new(),
        // An empty encoded body is a legal empty body (ruling Q8); the captures decoder
        // insists on at least one chunk, so empty is answered before it is consulted.
        Some(Value::String(text)) if text.is_empty() => Vec::new(),
        Some(Value::String(text)) => match crate::captures::decode_base64(text) {
            Some(bytes) => bytes,
            None => return (EntryReply::refused("malformed"), Some(actor)),
        },
        Some(_) => return (EntryReply::refused("malformed"), Some(actor)),
    };
    if classify_forwardable(method, path) != Some(claimed_route) {
        return (EntryReply::refused("route_mismatch"), Some(actor));
    }
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let uri = match body.get("query").and_then(Value::as_str) {
        Some(query) if !query.is_empty() => format!("{path}?{query}"),
        _ => path.to_owned(),
    };
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(headers) = body.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            if !http_header_forwarded(name) {
                continue;
            }
            let Some(value) = value.as_str() else {
                continue;
            };
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                builder = builder.header(name, value);
            }
        }
    }
    let mut request = match builder.body(Body::from(request_bytes)) {
        Ok(request) => request,
        Err(_) => return (EntryReply::refused("malformed"), Some(actor)),
    };
    request.extensions_mut().insert(principal);
    let response = match router.clone().oneshot(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    };
    let status = response.status();
    let headers = reply_headers(response.headers());
    // Collect at most the reply cap of raw bytes: a body past it cannot fit the serialized
    // cap either way, so the prefix collected here is all the assembly step can carry.
    let mut stream = response.into_body().into_data_stream();
    let mut raw: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) => {
                // A body that ends in error is partial: say so rather than claim it whole.
                truncated = true;
                break;
            }
        };
        if raw.len() + chunk.len() > MAX_ENTRY_HTTP_REPLY_BYTES {
            let keep = MAX_ENTRY_HTTP_REPLY_BYTES - raw.len();
            raw.extend_from_slice(&chunk[..keep]);
            truncated = true;
            break;
        }
        raw.extend_from_slice(&chunk);
    }
    (
        EntryReply::ok(entry_reply_body(status.as_u16(), headers, raw, truncated)),
        Some(actor),
    )
}
