//! The control plane's half of the entry door's calls (C3-3 bootstrap, C3-4 http).
//!
//! The entry device cannot mint an assertion - only this console holds the workspace root key -
//! so the two bootstrap moments arrive here as [`EntryCall`] frames on the device's own channel:
//! `auth.exchange` (a typed token or login code becomes an assertion and a refresh token) and
//! `auth.refresh` (a refresh token becomes a fresh assertion, or is revoked). The exchange and
//! revoke are answered by running the console's *existing* `/auth` and `/logout` handlers through
//! the router with [`tower::ServiceExt::oneshot`], so the entry meets exactly the handlers,
//! extractors and layers a direct request would - never a parallel copy of them.
//!
//! `http.request` (C3-4) carries one inner page request. This console re-verifies the
//! assertion against its own root key, checks the claimed route against its own forwardable
//! enumeration (the claim is never believed on its own), runs the request through the same
//! router under the verified entry identity, and answers one bounded `entry.reply.v1`.
//! Exactly one `entry_route` audit row is written per http dispatch, joined to the entry
//! device's ingress row by the shared request id.
//!
//! **The assertion is the only thing that leaves.** The reply carries the signed assertion and a
//! refresh token; the console session token is the refresh token, so revoking it on sign-out is
//! the same `end_session` a browser logout runs. A refusal is one closed code and nothing else.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::Router;
use ed25519_dalek::Signature;
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use summrise_protocol::principal::{AssertionEnvelope, Role};
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, ENTRY_OP_EXCHANGE, ENTRY_OP_HTTP_REQUEST,
    ENTRY_OP_REFRESH, MAX_ENTRY_HTTP_REPLY_BYTES,
};
use tower::ServiceExt as _;

use crate::assertion::{self, Caller, MintRequest};
use crate::http::AppState;
use crate::workspace::{Principal, PrincipalId, Role as ConsoleRole};
use crate::{auth, hex};

/// The future one entry call answers with.
pub(crate) type EntryFuture = Pin<Box<dyn Future<Output = EntryReply> + Send>>;

/// The dispatch the device channel calls: one entry call in, one bounded reply out.
pub(crate) type EntryHandler = Arc<dyn Fn(EntryCall) -> EntryFuture + Send + Sync>;

/// The identity an entry handler verified, inserted into the request it runs.
///
/// It is insertable only by this module - a header can never produce it - and it ranks below
/// Access and above an ordinary session in [`crate::http`]'s identity read.
#[derive(Clone, Debug)]
pub(crate) struct EntryPrincipal {
    /// The email the assertion named, when it named one.
    pub(crate) email: Option<String>,
    /// The workspace role the assertion claimed.
    pub(crate) role: ConsoleRole,
    /// The member it claimed to be.
    pub(crate) principal: PrincipalId,
}

/// The one dispatch for entry frames, capturing the router it runs handlers through.
pub(crate) fn handler(router: Router, app: AppState, enabled: bool) -> EntryHandler {
    Arc::new(move |call| {
        let router = router.clone();
        let app = Arc::clone(&app);
        Box::pin(async move { handle(router, app, enabled, call).await })
    })
}

/// Answer one entry call, or refuse it before any operation reads the body.
async fn handle(router: Router, app: AppState, enabled: bool, call: EntryCall) -> EntryReply {
    if !enabled {
        return EntryReply::refused("entry_not_enabled");
    }
    if let Err(error) = call.validate() {
        let code = match error {
            EntryCallError::UnsupportedVersion => "unsupported_version",
            EntryCallError::UnknownOp => "unknown_op",
            EntryCallError::Malformed => "malformed",
        };
        // An http call refused here never reaches its arm, but it is still a dispatch
        // refusal (ruling Q3): it writes its one `entry_route` row, with no verified
        // actor - the body that failed validation names no trusted principal.
        if call.op == ENTRY_OP_HTTP_REQUEST {
            let claimed = |name: &str, hex_len: usize| {
                let text = call
                    .body
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if text.len() == hex_len {
                    text.to_owned()
                } else {
                    String::new()
                }
            };
            let entry_device = claimed("entry_device", 64);
            let request_id = claimed("request_id", 32);
            audit_http_dispatch(&app, &entry_device, &request_id, 0, Some(code), None).await;
        }
        return EntryReply::refused(code);
    }
    match call.op.as_str() {
        ENTRY_OP_EXCHANGE => exchange(&router, &app, &call.body).await,
        ENTRY_OP_REFRESH => refresh(&router, &app, &call.body).await,
        ENTRY_OP_HTTP_REQUEST => http_request(&router, &app, &call.body).await,
        // `validate` closed the set; this arm is the compiler's exhaustive answer, not a policy.
        _ => EntryReply::refused("unknown_op"),
    }
}

/// What one oneshot request answered.
struct Answer {
    status: StatusCode,
    body: String,
}

/// Run one request through the real router with an entry identity in its extensions.
async fn run(
    router: &Router,
    method: Method,
    path: &str,
    entry: Option<EntryPrincipal>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Answer {
    let mut builder = Request::builder().method(method).uri(path);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let text = body.map(|body| body.to_string()).unwrap_or_default();
    let mut request = builder.body(Body::from(text)).expect("a request");
    if let Some(entry) = entry {
        request.extensions_mut().insert(entry);
    }
    let response = match router.clone().oneshot(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    };
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Answer { status, body }
}

/// `auth.exchange`: redeem the operator's credential, then sign one assertion for the holder.
async fn exchange(router: &Router, app: &AppState, body: &Value) -> EntryReply {
    let Some(holder) = holder(body) else {
        return EntryReply::refused("malformed");
    };
    let Some(credential) = body.get("credential").and_then(Value::as_object) else {
        return EntryReply::refused("malformed");
    };
    if credential.len() != 1 {
        return EntryReply::refused("malformed");
    }
    let request = if let Some(token) = credential.get("token") {
        json!({ "token": token })
    } else if let Some(code) = credential.get("code") {
        json!({ "code": code })
    } else {
        return EntryReply::refused("malformed");
    };
    let answer = run(router, Method::POST, "/auth", None, None, Some(request)).await;
    if answer.status != StatusCode::OK {
        return EntryReply::refused("bad_credential");
    }
    let value: Value = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let Some(refresh) = value.get("token").and_then(Value::as_str) else {
        return EntryReply::refused("bad_credential");
    };
    let expires_at_ms = value
        .get("expires_at_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // The session `/auth` just created names the identity to mint for; an exchange whose
    // session cannot be found signs nothing rather than falling back to any other identity.
    let Some((role, principal)) = identity_for_refresh(app, refresh) else {
        return EntryReply::refused("bad_credential");
    };
    mint(app, &holder, refresh, expires_at_ms, role, principal)
}

/// `auth.refresh`: rotate the console session and sign a fresh assertion, or revoke it.
async fn refresh(router: &Router, app: &AppState, body: &Value) -> EntryReply {
    let Some(holder) = holder(body) else {
        return EntryReply::refused("malformed");
    };
    let Some(presented) = body
        .get("refresh")
        .and_then(Value::as_str)
        .filter(|refresh| is_hex(refresh, 64))
    else {
        return EntryReply::refused("malformed");
    };
    let revoke = body.get("revoke").and_then(Value::as_bool).unwrap_or(false);
    let token = hex::decode_32(presented);
    let token_hash = token.map(|token| crate::http::hash_of(&token));
    let session = token_hash.and_then(|hash| {
        let now = (app.now)();
        app.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|session| {
                constant_time_eq(&hash, &session.token_hash) && now < session.expires_at_ms
            })
            .cloned()
    });
    let Some(session) = session else {
        return EntryReply::refused("bad_refresh");
    };
    if revoke {
        // An assertion, when the entry could still read one, names the operator being signed out:
        // it is verified here for the record and never trusted for the revocation itself (the
        // refresh hash is what ends the session).
        if let Some(text) = body.get("assertion").and_then(Value::as_str) {
            if let Err(code) = verify_assertion(app, text, (app.now)()) {
                return EntryReply::refused(code);
            }
        }
        // The console session is the refresh token: ending it here is the whole revocation.
        return match end_session(app, &session.token_hash) {
            Ok(()) => EntryReply::ok(json!({ "revoked": true })),
            Err(_) => EntryReply::refused("revoke_failed"),
        };
    }
    // One-time rotation: the new session replaces the old before the old is answered with.
    let (next, next_token) = new_session_for(app, &session).await;
    if let Err(error) = end_session(app, &session.token_hash) {
        eprintln!("summrise-console: the rotated entry session could not be ended: {error}");
    }
    let reply = mint(
        app,
        &holder,
        &hex::encode(&next_token),
        next.expires_at_ms,
        session.role,
        session.principal,
    );
    // The router's `/logout` half is unused on a rotation; keep the parameter honest.
    let _ = router;
    reply
}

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
fn http_header_forwarded(name: &str) -> bool {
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
fn reply_headers(headers: &HeaderMap) -> serde_json::Map<String, Value> {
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
fn base64_encode(bytes: &[u8]) -> String {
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
fn entry_reply_body(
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
async fn http_request(router: &Router, app: &AppState, body: &Value) -> EntryReply {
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
async fn audit_http_dispatch(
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
async fn http_dispatch(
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

/// The role and principal of the live session a refresh token names, if any.
fn identity_for_refresh(app: &AppState, refresh: &str) -> Option<(ConsoleRole, PrincipalId)> {
    let token = hex::decode_32(refresh)?;
    let hash = crate::http::hash_of(&token);
    let now = (app.now)();
    app.sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .find(|session| constant_time_eq(&hash, &session.token_hash) && now < session.expires_at_ms)
        .map(|session| (session.role, session.principal))
}

/// Mint one assertion for `holder` from the session's facts.
fn mint(
    app: &AppState,
    holder: &str,
    refresh: &str,
    credential_expires_at_ms: u64,
    role: ConsoleRole,
    principal: PrincipalId,
) -> EntryReply {
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let now = (app.now)();
    let caller = Caller {
        principal: Principal {
            workspace: workspace.id,
            role,
            principal,
        },
        services: None,
        allow_destructive: false,
        device_scope: None,
        credential_expires_at_ms: Some(credential_expires_at_ms),
    };
    let request = MintRequest {
        holder: holder.to_owned(),
        audience: "workspace".to_owned(),
        ttl_ms: None,
    };
    match assertion::mint(&app.grant_key, &caller, &request, &workspace, now) {
        Ok(minted) => {
            let assertion = serde_json::to_string(&minted.envelope.to_value()).unwrap_or_default();
            EntryReply::ok(json!({
                "assertion": assertion,
                "refresh": refresh,
                "expires_at_ms": minted.envelope.assertion.expires_at_ms,
                "principal_id": minted.envelope.assertion.principal,
                "workspace": minted.envelope.assertion.workspace,
                "role": minted.envelope.assertion.role.as_str(),
                "epoch": minted.envelope.assertion.grant_epoch,
            }))
        }
        Err(refusal) => EntryReply::refused(refusal.code()),
    }
}

/// One new console session with the same facts as `old`.
async fn new_session_for(app: &AppState, old: &auth::Session) -> (auth::Session, [u8; 32]) {
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .id;
    crate::http::new_session(app, "entry", &workspace, old.role, old.principal).await
}

/// End one console session by token hash, persisting the removal first.
fn end_session(app: &AppState, token_hash: &[u8; 32]) -> Result<(), String> {
    crate::http::end_session(app, token_hash)
}

/// The holder key the assertion is signed for: 64 lowercase hex.
fn holder(body: &Value) -> Option<String> {
    body.get("holder")
        .and_then(Value::as_str)
        .filter(|holder| is_hex(holder, 64))
        .map(str::to_owned)
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn constant_time_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

/// Verify one assertion envelope against this console's own workspace root key.
///
/// The holder proof is not checked here: the entry already checked it offline before forwarding,
/// and this is an identity mapping for the handler that runs next, not an authorization decision.
/// The root signature, the workspace and the validity window are.
pub(crate) fn verify_assertion(
    app: &AppState,
    text: &str,
    now_ms: u64,
) -> Result<EntryPrincipal, &'static str> {
    if text.len() > 4096 {
        return Err("malformed");
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    let envelope = AssertionEnvelope::from_value(&value).map_err(|_| "malformed")?;
    let signature = hex::decode_64(&envelope.signature).ok_or("malformed")?;
    app.grant_key
        .verifying_key()
        .verify_strict(
            envelope.canonical_message().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| "bad_assertion")?;
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .id
        .as_hex();
    if envelope.assertion.workspace != workspace {
        return Err("workspace_mismatch");
    }
    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if now_ms.saturating_add(skew) < envelope.assertion.issued_at_ms {
        return Err("not_yet_valid");
    }
    if now_ms.saturating_sub(skew) >= envelope.assertion.expires_at_ms {
        return Err("expired");
    }
    let role = match envelope.assertion.role {
        Role::Member => ConsoleRole::Member,
        Role::Operator => ConsoleRole::Operator,
        Role::Admin => ConsoleRole::Admin,
    };
    let principal = PrincipalId::from_hex(&envelope.assertion.principal).ok_or("malformed")?;
    Ok(EntryPrincipal {
        email: None,
        role,
        principal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, OpsPolicy};
    use crate::http::Console;

    const NOW: u64 = 1_700_000_000_000;

    /// A unique directory under the system temp directory, removed on drop.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-console-entry-{}-{}-{label}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A real console over a fresh data directory, with the entry listener on.
    fn console() -> (Console, TempDir) {
        let dir = TempDir::new("entry");
        let token = dir.path().join("operator.token");
        let key = dir.path().join("grant.key");
        std::fs::write(&token, "11".repeat(32)).unwrap();
        std::fs::write(&key, "22".repeat(32)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&token, &key] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let config = Config {
            operator_token_file: token,
            grant_key_file: key,
            data: dir.path().to_path_buf(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
            version: "entry-test".to_owned(),
            entry_listener: true,
        };
        let console = Console::load_with_clock(&config, || NOW).expect("the console loads");
        // A fresh workspace has epoch 0 and an epoch-bearing assertion never does: the console
        // bumps it at install time. The test states the post-install fact directly.
        console.app().workspace.lock().unwrap().grant_epoch = 1;
        (console, dir)
    }

    /// A real Ed25519 point: an arbitrary hex string is not one, and the mint says so.
    fn holder() -> String {
        crate::hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x33; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    fn exchange_body(holder: &str, token: &str) -> Value {
        json!({ "holder": holder, "credential": { "token": token } })
    }

    #[tokio::test]
    async fn an_entry_exchange_signs_one_assertion_for_the_holder() {
        let (console, _dir) = console();
        let holder = holder();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder, &"11".repeat(32)),
        ))
        .await;
        assert!(reply.ok, "a valid operator token signs in: {reply:?}");
        let assertion: Value =
            serde_json::from_str(reply.body["assertion"].as_str().expect("assertion"))
                .expect("json");
        assert_eq!(assertion["assertion"]["holder"], holder);
        assert_eq!(
            assertion["assertion"]["workspace"],
            console.app().workspace_id().as_hex()
        );
        assert_eq!(reply.body["refresh"].as_str().map(str::len), Some(64));
        assert_eq!(
            reply.body["expires_at_ms"],
            assertion["assertion"]["expires_at_ms"]
        );
        // The assertion really verifies against this console's own root key.
        let principal = verify_assertion(
            &console.app(),
            reply.body["assertion"].as_str().unwrap(),
            NOW,
        )
        .expect("the console verifies what it signed");
        assert!(matches!(
            principal.role,
            ConsoleRole::Admin | ConsoleRole::Operator
        ));
    }

    #[tokio::test]
    async fn an_entry_call_is_refused_when_the_listener_is_off() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), false);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), "x"),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("entry_not_enabled"));
    }

    #[tokio::test]
    async fn an_unknown_entry_op_is_refused_before_its_body_is_read() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let mut call = EntryCall::new(ENTRY_OP_EXCHANGE, json!({}));
        call.op = "auth.logout".to_owned();
        assert_eq!(handler(call).await, EntryReply::refused("unknown_op"));
    }

    #[tokio::test]
    async fn a_bad_credential_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), &"33".repeat(32)),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("bad_credential"));
    }

    #[tokio::test]
    async fn the_entry_extension_is_believed_after_access_and_before_a_session() {
        let (console, _dir) = console();
        let app = console.app();
        let entry = EntryPrincipal {
            email: None,
            role: ConsoleRole::Operator,
            principal: PrincipalId::OWNER,
        };
        let headers = axum::http::HeaderMap::new();
        let (operator, _) = app.identity_from(&headers, None, Some(&entry));
        assert_eq!(operator.expect("the entry is an identity").via, "entry");
        // A header alone is not: the trusted-proxy list is empty, so x-forwarded-user means nothing.
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-forwarded-user", "someone".parse().unwrap());
        let (operator, _) = app.identity_from(&headers, None, None);
        assert!(operator.is_none(), "a header never makes an operator");
        // An entry identity outranks a session cookie (the brief's order: Access, entry, session).
        assert_eq!(
            app.identity_from(&headers, None, Some(&entry))
                .0
                .expect("the entry still wins")
                .via,
            "entry"
        );
    }

    /// A member's verified session mints a member assertion for that member - never an
    /// owner's. The role and principal in the assertion come from the session the refresh
    /// token named, so no session can be widened by passing through the entry.
    #[tokio::test]
    async fn a_member_session_mints_a_member_assertion_never_an_owner_one() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let member = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
        let (_session, token) = crate::http::new_session(
            &app,
            "token",
            &app.workspace_id(),
            ConsoleRole::Member,
            member,
        )
        .await;
        let reply = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({
                "holder": holder(),
                "refresh": crate::hex::encode(&token),
                "revoke": false,
            }),
        ))
        .await;
        assert!(reply.ok, "a live member refresh answers: {reply:?}");
        assert_eq!(reply.body["role"], "member");
        assert_eq!(reply.body["principal_id"], member.as_hex());
        assert_ne!(
            reply.body["principal_id"],
            PrincipalId::OWNER.as_hex(),
            "a member session must never mint an owner assertion"
        );
        let principal = verify_assertion(
            &app,
            reply.body["assertion"].as_str().expect("assertion"),
            NOW,
        )
        .expect("the console verifies what it signed");
        assert_eq!(principal.role, ConsoleRole::Member);
        assert_eq!(principal.principal, member);
    }

    /// The exchange is the only bootstrap: a session it created can be revoked by refresh.
    #[tokio::test]
    async fn a_refresh_rotates_the_console_session_and_a_revoke_ends_it() {
        let (console, _dir) = console();
        let app = console.app();
        let router = console.router();
        let handler = handler(router, Arc::clone(&app), true);
        let holder = holder();
        let signed_in = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder, &"11".repeat(32)),
        ))
        .await;
        assert!(signed_in.ok);
        let refresh = signed_in.body["refresh"].as_str().unwrap().to_owned();
        let rotated = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": refresh, "revoke": false }),
        ))
        .await;
        assert!(rotated.ok, "a live refresh rotates: {rotated:?}");
        assert_ne!(rotated.body["refresh"], refresh, "one-time rotation");
        let revoked = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": true }),
        ))
        .await;
        assert_eq!(revoked, EntryReply::ok(json!({ "revoked": true })));
        let after = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": false }),
        ))
        .await;
        assert_eq!(after, EntryReply::refused("bad_refresh"));
    }

    // --- C3-4 S2 RED tests (cont-c34-s2) -------------------------------------
    // These pin only the contract the merged S1 wire format and the golden
    // fixture decide: dispatch through the real router under the verified
    // assertion, the `entry.reply.v1` reply shape, the closed refusal codes
    // `verify_assertion` already returns, and undecodable `body_b64`.
    // The remaining rulings (route classification, header allowlists, the single
    // audit row, truncation) are pinned by the tests further below.

    /// One inner `entry.request.v1` body, field-for-field as S1 validates it.
    fn http_body(assertion: &str, body_b64: Option<&str>) -> Value {
        http_call(
            assertion,
            "GET",
            "fleet.list",
            "/fleet",
            body_b64,
            "0123456789abcdef0123456789abcdef",
        )
    }

    /// One inner `entry.request.v1` body with the request line spelled out.
    fn http_call(
        assertion: &str,
        method: &str,
        route: &str,
        path: &str,
        body_b64: Option<&str>,
        request_id: &str,
    ) -> Value {
        json!({
            "schema": "entry.request.v1",
            "method": method,
            "route": route,
            "path": path,
            "query": null,
            "headers": { "accept": "application/json" },
            "body_b64": body_b64,
            "assertion": assertion,
            "entry_device": "cd".repeat(32),
            "request_id": request_id,
        })
    }

    /// A real assertion minted the way the entry mints one: by exchange.
    async fn minted_assertion(handler: &EntryHandler) -> String {
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), &"11".repeat(32)),
        ))
        .await;
        assert!(reply.ok, "the exchange mints: {reply:?}");
        reply.body["assertion"]
            .as_str()
            .expect("an assertion")
            .to_owned()
    }

    #[tokio::test]
    async fn an_http_entry_request_is_dispatched_through_the_router_with_the_verified_assertion() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&assertion, None),
        ))
        .await;
        assert!(
            reply.ok,
            "a valid http entry request is answered: {reply:?}"
        );
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        assert_eq!(reply.body["status"], 200);
        assert_eq!(reply.body["truncated"], false);
        let content_type = reply.body["headers"]["content-type"]
            .as_str()
            .expect("the fixture reply carries content-type");
        assert!(
            content_type.contains("application/json"),
            "fleet.list answers JSON: {content_type}"
        );
        // An empty fleet answers `[]`, whose padded base64 is `W10=`.
        assert_eq!(reply.body["body_b64"], "W10=");
    }

    #[tokio::test]
    async fn an_http_entry_request_with_a_forged_assertion_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        let flipped = format!("{}{rest}", if first == "0" { "1" } else { "0" });
        forged["signature"] = Value::String(flipped);
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&forged.to_string(), None),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("bad_assertion"));
    }

    #[tokio::test]
    async fn an_http_entry_request_with_undecodable_body_b64_is_malformed() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&assertion, Some("!!not-base64!!")),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("malformed"));
    }

    // --- C3-4 S2 refusal-path tests (lead rulings Q1/Q2/Q3/Q4/Q5/Q6) -----------

    /// Q1: the claimed route must be the route this console itself classifies for the
    /// method+path - a well-formed claim naming a different route is refused, and the
    /// C3-3 browser-auth flow is not on the http forwardable face at all.
    #[tokio::test]
    async fn an_http_request_whose_claimed_route_disagrees_with_the_path_is_refused() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        // `/tokens` classifies as tokens.list, whatever the claim says.
        let reply = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "GET",
                "fleet.list",
                "/tokens",
                None,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
        // `auth.login` is a bootstrap operation, never an http forward.
        let reply = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "POST",
                "auth.login",
                "/auth",
                None,
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            ),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
    }

    /// Q2: set-cookie (and authorization, and any non-allowlisted header) never crosses
    /// in a reply; allowlisted headers do. Dropping a header is not a refusal.
    #[test]
    fn reply_headers_carry_the_allowlist_and_drop_set_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        headers.insert("etag", "\"v1\"".parse().unwrap());
        headers.insert("location", "/next".parse().unwrap());
        headers.insert("set-cookie", "session=d0notforward".parse().unwrap());
        headers.insert("authorization", "Bearer d0notforward".parse().unwrap());
        headers.insert("x-custom", "d0notforward".parse().unwrap());
        let filtered = reply_headers(&headers);
        assert_eq!(filtered["content-type"], "application/json");
        assert_eq!(filtered["etag"], "\"v1\"");
        assert_eq!(filtered["location"], "/next");
        for dropped in ["set-cookie", "authorization", "x-custom"] {
            assert!(
                !filtered.contains_key(dropped),
                "{dropped} must not cross in a reply"
            );
        }
    }

    /// Q4: credential-carrying and proxy-claiming inner headers are stripped before
    /// forwarding; an ordinary header is not.
    #[test]
    fn http_header_forwarding_strips_credential_and_proxy_headers() {
        for stripped in [
            "authorization",
            "cookie",
            "host",
            "content-length",
            "cf-access-jwt-assertion",
            "x-forwarded-user",
            "x-forwarded-for",
        ] {
            assert!(!http_header_forwarded(stripped), "{stripped} is stripped");
        }
        assert!(http_header_forwarded("accept"));
        assert!(http_header_forwarded("content-type"));
    }

    /// Q6: an over-cap body is cut until the serialized reply fits the cap, with the
    /// status and headers kept and `truncated` set.
    #[test]
    fn entry_reply_body_truncates_to_the_serialized_cap() {
        let raw = vec![b'x'; MAX_ENTRY_HTTP_REPLY_BYTES];
        let body = entry_reply_body(200, serde_json::Map::new(), raw, false);
        assert_eq!(body["schema"], "entry.reply.v1");
        assert_eq!(body["status"], 200);
        assert_eq!(body["truncated"], true);
        let serialized = serde_json::to_vec(&body).expect("serializes");
        assert!(
            serialized.len() <= MAX_ENTRY_HTTP_REPLY_BYTES,
            "the reply fits the cap: {}",
            serialized.len()
        );
    }

    /// Q3: each http dispatch - answered or refused at the entry layer - writes exactly
    /// one `entry_route` audit row, joined by the request id, naming the entry device,
    /// carrying the verified principal as actor and the router status or refusal code.
    #[tokio::test]
    async fn http_dispatch_writes_one_entry_route_row_per_call() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&handler).await;
        let principal =
            verify_assertion(&app, &assertion, NOW).expect("the minted assertion verifies");
        let answered = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "GET",
                "fleet.list",
                "/fleet",
                None,
                "cccccccccccccccccccccccccccccccc",
            ),
        ))
        .await;
        assert!(answered.ok, "the answered call: {answered:?}");
        let refused = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "GET",
                "fleet.list",
                "/tokens",
                None,
                "dddddddddddddddddddddddddddddddd",
            ),
        ))
        .await;
        assert_eq!(refused, EntryReply::refused("route_mismatch"));
        // A body `validate` refuses before the arm runs is a refusal too: one row,
        // the closed code, and no actor - nothing was verified.
        let malformed = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "GET",
                "",
                "/fleet",
                None,
                "ffffffffffffffffffffffffffffffff",
            ),
        ))
        .await;
        assert_eq!(malformed, EntryReply::refused("malformed"));

        let rows = app.audit.newest_blocking(100);
        let entry_rows: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"] == "entry_route")
            .collect();
        assert_eq!(
            entry_rows.len(),
            3,
            "one row per dispatch, refusals included: {entry_rows:?}"
        );
        let answered_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "cccccccccccccccccccccccccccccccc")
            .expect("the answered call's row");
        assert_eq!(answered_row["device_id"], "cd".repeat(32));
        assert_eq!(answered_row["status"], 200);
        assert_eq!(answered_row["actor"], principal.principal.as_hex());
        let refused_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "dddddddddddddddddddddddddddddddd")
            .expect("the refused call's row");
        assert_eq!(refused_row["detail"], "route_mismatch");
        assert_eq!(refused_row["actor"], principal.principal.as_hex());
        let malformed_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "ffffffffffffffffffffffffffffffff")
            .expect("the malformed call's row");
        assert_eq!(malformed_row["detail"], "malformed");
        assert!(
            malformed_row
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "nothing verified, so no actor: {malformed_row:?}"
        );
    }

    /// Q5: under the verified assertion a POST dispatches with no session cookie and no
    /// CSRF token - the entry identity branch is the credential. (The rename names a
    /// device the fresh console does not hold; the handler's own status is the answer's
    /// business, the entry layer's is only that it answered at all.)
    #[tokio::test]
    async fn an_http_post_dispatches_under_the_assertion_without_a_session() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let device = "ef".repeat(32);
        let payload = base64_encode(b"{\"name\":\"renamed\"}");
        let reply = handler(EntryCall::new(
            ENTRY_OP_HTTP_REQUEST,
            http_call(
                &assertion,
                "POST",
                "fleet.rename",
                &format!("/fleet/{device}/name"),
                Some(&payload),
                "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            ),
        ))
        .await;
        assert!(reply.ok, "the entry layer answered: {reply:?}");
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        // Reached the handler authenticated, not bounced as anonymous (401) or as a
        // session POST missing its CSRF token (403): the verified assertion is the
        // credential on the entry branch.
        let status = reply.body["status"].as_u64().expect("a router status");
        assert!(
            status != 401 && status != 403,
            "the POST ran under the assertion, not refused: {reply:?}"
        );
    }

    /// I-2: a forwarded `accept-encoding` must not let the shared router's
    /// CompressionLayer encode the inner body. The reply's closed header
    /// allowlist carries no `content-encoding`, so coding bytes would reach
    /// the entry device (and through it the browser) wearing identity's
    /// clothes. The strip is the minimal surface: `accept-encoding` alone is
    /// dropped; an ordinary header still forwards.
    #[tokio::test]
    async fn an_http_entry_reply_over_the_compression_floor_stays_identity_without_a_coding_header()
    {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let mut body = http_call(
            &assertion,
            "GET",
            "tools.list",
            "/tools",
            None,
            "abababababababababababababababab",
        );
        body["headers"]["accept-encoding"] = json!("gzip");
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            body,
        ))
        .await;
        assert!(reply.ok, "the entry layer answered: {reply:?}");
        assert_eq!(reply.body["status"], 200, "{reply:?}");
        assert!(
            reply.body["headers"].get("content-encoding").is_none(),
            "an identity body carries no coding header: {:?}",
            reply.body["headers"]
        );
        let encoded = reply.body["body_b64"]
            .as_str()
            .expect("the reply carries a body");
        let decoded =
            crate::captures::decode_base64(encoded).expect("the reply body is padded base64");
        assert!(
            decoded.len() > 256,
            "the catalogue clears the compression floor: {} bytes",
            decoded.len()
        );
        let value: Value = serde_json::from_slice(&decoded).expect(
            "the reply body is the plain JSON its headers describe, not unnamed coding bytes",
        );
        assert!(
            value.as_array().is_some_and(|tools| !tools.is_empty()),
            "the tools catalogue answers as a non-empty array: {value}"
        );
        // The mechanism, pinned: the coding offer is the one header stripped
        // here; an ordinary header still forwards.
        assert!(
            !http_header_forwarded("accept-encoding"),
            "the entry layer must not forward the browser's offered codings"
        );
        assert!(
            http_header_forwarded("accept"),
            "only the coding offer is stripped, ordinary headers still forward"
        );
    }
}
