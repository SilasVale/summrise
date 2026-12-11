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
use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_protocol::principal::{AssertionEnvelope, Audience, Policy, ProofEnvelope, Role};
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, EntryStreamFrame, EntryStreamUp, ResolveRequest,
    ResolveRequestV1, ServiceName, ServiceRef, StreamKind, UriScheme, ENTRY_CALL_VERSION,
    ENTRY_OP_EXCHANGE, ENTRY_OP_HTTP_REQUEST, ENTRY_OP_REFRESH, ENTRY_OP_ROUTE_GRANT,
    MAX_ENTRY_HTTP_REPLY_BYTES,
};
use tower::ServiceExt as _;

use crate::assertion::{self, Caller, MintRequest};
use crate::http::AppState;
use crate::router::{
    issue_route_for, route, GrantRefusal, ResolveDevice, ResolveScope, RouteDecision, RouteInput,
    TargetGrantInput, PEER_ROUTE_TTL_MS,
};
use crate::workspace::{Principal, PrincipalId, Role as ConsoleRole};
use crate::{auth, hex};

/// The future one entry call answers with.
pub(crate) type EntryFuture = Pin<Box<dyn Future<Output = EntryReply> + Send>>;

/// The dispatch the device channel calls: the channel's authenticated device id, one entry
/// call in, one bounded reply out. The caller id is a channel fact (the mesh-authenticated
/// peer that opened the socket), never anything the frame body claims: it is the only source
/// a signed route may name as its caller.
pub(crate) type EntryHandler = Arc<dyn Fn(String, EntryCall) -> EntryFuture + Send + Sync>;

/// The future one stream call answers with: `None` once the stream opened (its frames ride the
/// sink), or the one unary refusal taken before it opened.
pub(crate) type EntryStreamFuture = Pin<Box<dyn Future<Output = Option<EntryReply>> + Send>>;

/// Where one opened stream's frames go, one at a time, in order. `true` means the frame was
/// taken; `false` means the sink is dead (the pump's receiver dropped or the socket closed) and
/// the stream must stop and drop its inner body at once - no terminal retry, no drain (ruling
/// I1, L519).
pub(crate) type EntryStreamSink =
    Arc<dyn Fn(EntryStreamFrame) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// The stream dispatch: the channel's authenticated device id, one `stream.request` call and
/// the sink its frames ride, in; the pre-open refusal when there is one, out.
pub(crate) type EntryStreamHandler =
    Arc<dyn Fn(String, EntryCall, EntryStreamSink) -> EntryStreamFuture + Send + Sync>;

/// The upstream receive arm's installed shape: the stream's registered feed key when the id
/// named a registered stream, and the decoded upstream frame.
pub(crate) type EntryStreamUpHandler = Arc<dyn Fn(Option<&FeedKey>, &EntryStreamUp) + Send + Sync>;

/// Open streams the console side admits at once: the stream half of the device entry
/// `MAX_IN_FLIGHT=16` cap (ruling ④, shared value; the device crate's `MAX_IN_FLIGHT` in
/// `device/device/src/console_entry.rs` is the truth source on that side, and the protocol
/// crate defines no numeric copy - this mirror is the console-side enforcement of the same cap).
pub(crate) const MAX_ENTRY_STREAM_IN_FLIGHT: usize = 16;

/// One registered stream's feed identity: the hub target a `stream.request` named (its
/// `?target=` query), carried as an owned key so the receive arm can ask that target's feed
/// once. The `stream_id -> FeedKey` registration itself is the channel layer's local table
/// (built by the N3 same-shape registry; this slice only registers the passthrough key).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FeedKey(String);

impl FeedKey {
    pub(crate) fn new(target: &str) -> Self {
        Self(target.to_owned())
    }

    pub(crate) fn target(&self) -> &str {
        &self.0
    }
}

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
///
/// The route-grant flag is read here, once, at install: production answers exactly
/// [`crate::router::route_grant_on`]'s process read, and the tests inject the pure value
/// through [`handler_with_route_flag`] instead of mutating the process environment.
// The test seam only: production installs all three arms together through [`install`], so the
// lib target has no caller and would otherwise warn.
#[cfg(test)]
pub(crate) fn handler(router: Router, app: AppState, enabled: bool) -> EntryHandler {
    build_handlers(router, app, enabled, crate::router::route_grant_on()).unary
}

/// [`handler`] with the route-grant flag value supplied: the flag-gate seam the entry tests
/// pin, so no test mutates the process env to reach the signed-route arm.
pub(crate) fn handler_with_route_flag(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
) -> EntryHandler {
    Arc::new(move |caller, call| {
        let router = router.clone();
        let app = Arc::clone(&app);
        Box::pin(async move { handle(router, app, enabled, route_on, caller, call).await })
    })
}

/// The three dispatches one installed entry door runs: the unary arm, the stream arm, and the
/// upstream receive arm. One build shares one stream in-flight budget across the arms it makes.
pub(crate) struct EntryHandlers {
    pub(crate) unary: EntryHandler,
    pub(crate) stream: EntryStreamHandler,
    pub(crate) stream_up: EntryStreamUpHandler,
}

/// Build every entry dispatch over one router and app, with the route-grant flag supplied.
///
/// The stream in-flight budget is one `Semaphore` per build: the cap is per installed door
/// (ruling ④), not a process global, so two doors in one test process do not starve each other.
pub(crate) fn build_handlers(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
) -> EntryHandlers {
    let unary = handler_with_route_flag(router.clone(), Arc::clone(&app), enabled, route_on);
    let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_ENTRY_STREAM_IN_FLIGHT));
    let stream = {
        let router = router.clone();
        let app = Arc::clone(&app);
        let in_flight = Arc::clone(&in_flight);
        Arc::new(move |caller, call, sink| {
            let router = router.clone();
            let app = Arc::clone(&app);
            let in_flight = Arc::clone(&in_flight);
            Box::pin(stream_request(
                router, app, enabled, caller, call, sink, in_flight,
            )) as EntryStreamFuture
        })
    };
    let stream_up = app.entry_stream_up_handler();
    EntryHandlers {
        unary,
        stream,
        stream_up,
    }
}

/// Install every entry dispatch on a channel registry: the one production wiring point.
///
/// The unary, stream and upstream arms are built together so they share one stream in-flight
/// budget; installing them separately would hand out two caps for one door.
pub(crate) fn install(
    channels: &crate::channels::ChannelRegistry,
    router: Router,
    app: AppState,
    enabled: bool,
) {
    let built = build_handlers(router, app, enabled, crate::router::route_grant_on());
    channels.set_entry(built.unary);
    channels.install_entry_stream(built.stream, built.stream_up);
}

/// Answer one entry call, or refuse it before any operation reads the body.
async fn handle(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
    caller: String,
    call: EntryCall,
) -> EntryReply {
    if !enabled {
        return EntryReply::refused("entry_not_enabled");
    }
    // Step 0 for the route arm: both flags gate before the body is read at all - a flag-off
    // route ask is refused without parsing or signing anything.
    if call.op == ENTRY_OP_ROUTE_GRANT && !route_on {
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
        ENTRY_OP_ROUTE_GRANT => route_grant(&app, &caller, &call.body).await,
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

/// What opening one stream settled: the inner response to carry, or the one pre-open refusal.
enum StreamOpen {
    /// The inner request answered: its status is the audit row's status and its body is the
    /// frame source. Response headers have no carrying place in the frozen frame shape
    /// (ruling ②), so they are not forwarded - the S3 stop this slice registers.
    Opened {
        status: StatusCode,
        actor: String,
        body: Body,
    },
    /// The stream never opened: one unary refusal, and the actor only when the assertion
    /// verified before the refusal.
    Refused {
        reply: EntryReply,
        actor: Option<String>,
    },
}

/// `stream.request`: open one inner stream through [`stream_dispatch`], then carry its body to
/// `sink` as frames.
///
/// Exactly one `entry_route` row is written at open or at the pre-open refusal, never per
/// chunk (§1.4). The in-flight permit is held for the whole stream, so the shared device
/// `MAX_IN_FLIGHT=16` cap counts open streams, not only opening ones (ruling ④).
///
/// Frame discipline (ruling ②): `seq` starts at 0 and increases by one per frame; a chunk
/// carries `body_b64` and no code; a normal end sends exactly one `end`; an inner error or an
/// over-cap chunk sends exactly one `error` and nothing after it. A failed sink send stops the
/// stream at once and drops the inner body - no terminal retry storm, no draining the tail
/// (ruling I1, L519).
async fn stream_request(
    router: Router,
    app: AppState,
    enabled: bool,
    _caller: String,
    call: EntryCall,
    sink: EntryStreamSink,
    in_flight: Arc<tokio::sync::Semaphore>,
) -> Option<EntryReply> {
    if !enabled {
        return Some(EntryReply::refused("entry_not_enabled"));
    }
    let entry_device = call
        .body
        .get("entry_device")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let request_id = call
        .body
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Err(error) = call.validate() {
        let code = match error {
            EntryCallError::UnsupportedVersion => "unsupported_version",
            EntryCallError::UnknownOp => "unknown_op",
            EntryCallError::Malformed => "malformed",
        };
        // A stream refused at the shape layer is still a dispatch refusal (ruling Q3): one row,
        // with no verified actor, exactly as the http arm's validate refusal writes it.
        audit_http_dispatch(&app, &entry_device, &request_id, 0, Some(code), None).await;
        return Some(EntryReply::refused(code));
    }
    let Ok(_permit) = in_flight.try_acquire_owned() else {
        // The shared cap: one unary refusal and zero stream frames (R-N2-8).
        audit_http_dispatch(
            &app,
            &entry_device,
            &request_id,
            0,
            Some("too_many_in_flight"),
            None,
        )
        .await;
        return Some(EntryReply::refused("too_many_in_flight"));
    };
    match stream_dispatch(&router, &app, &call.body).await {
        StreamOpen::Refused { reply, actor } => {
            let code = reply
                .body
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned);
            audit_http_dispatch(
                &app,
                &entry_device,
                &request_id,
                0,
                code.as_deref(),
                actor.as_deref(),
            )
            .await;
            Some(reply)
        }
        StreamOpen::Opened {
            status,
            actor,
            body,
        } => {
            audit_http_dispatch(
                &app,
                &entry_device,
                &request_id,
                status.as_u16(),
                None,
                Some(&actor),
            )
            .await;
            let mut stream = body.into_data_stream();
            let mut seq: u64 = 0;
            while let Some(chunk) = stream.next().await {
                let frame = match chunk {
                    Ok(bytes) => EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Chunk,
                        seq,
                        body_b64: Some(base64_encode(&bytes)),
                        code: None,
                    },
                    Err(_) => EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Error,
                        seq,
                        body_b64: None,
                        code: Some("malformed".to_owned()),
                    },
                };
                if frame.kind == StreamKind::Error {
                    // One error terminal, then stop: returning drops the inner stream, and no
                    // end frame can follow.
                    let _ = sink(frame).await;
                    return None;
                }
                if frame.validate().is_err() {
                    // Over the per-chunk cap: refuse, never truncate (ruling ③). The prefix
                    // already sent is not rolled back; one error terminal takes this slot.
                    let _ = sink(EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Error,
                        seq,
                        body_b64: None,
                        code: Some("malformed".to_owned()),
                    })
                    .await;
                    return None;
                }
                if !sink(frame).await {
                    // The sink died (pump receiver dropped or socket closed): stop pulling and
                    // drop the inner body here - no retry, no drain (ruling I1).
                    return None;
                }
                seq += 1;
            }
            let _ = sink(EntryStreamFrame {
                v: ENTRY_CALL_VERSION,
                kind: StreamKind::End,
                seq,
                body_b64: None,
                code: None,
            })
            .await;
            None
        }
    }
}

/// The security half of `stream.request`: the same order as [`http_dispatch`] up to the inner
/// request, with the literal route table replaced by the L911 admission.
///
/// The assertion is re-verified here (one verification per open, U-C36-12), the encoded body
/// decodes, and the claimed route is admitted by mirroring http's non-empty shape - the stream
/// closed set is the downstream N3 handler's business, not a literal table in this door
/// (L911 exemption, R-N2-3). Credential headers are stripped exactly as http strips them, the
/// verified principal is the request's one extension identity, and the router answers.
async fn stream_dispatch(router: &Router, app: &AppState, body: &Value) -> StreamOpen {
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    let (Some(method), Some(claimed_route), Some(path), Some(assertion)) = (
        text("method"),
        text("route"),
        text("path"),
        text("assertion"),
    ) else {
        // `validate` in the arm already closed this shape; unreachable in practice.
        return StreamOpen::Refused {
            reply: EntryReply::refused("malformed"),
            actor: None,
        };
    };
    let principal = match verify_assertion(app, assertion, (app.now)()) {
        Ok(principal) => principal,
        Err(code) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused(code),
                actor: None,
            }
        }
    };
    let actor = principal.principal.as_hex();
    let request_bytes = match body.get("body_b64") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(text)) if text.is_empty() => Vec::new(),
        Some(Value::String(text)) => match crate::captures::decode_base64(text) {
            Some(bytes) => bytes,
            None => {
                return StreamOpen::Refused {
                    reply: EntryReply::refused("malformed"),
                    actor: Some(actor),
                }
            }
        },
        Some(_) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused("malformed"),
                actor: Some(actor),
            }
        }
    };
    // L911: admission mirrors http's non-empty route shape, not its literal table. `validate`
    // already refuses an empty claimed route; this guard keeps the mirror explicit.
    if claimed_route.is_empty() {
        return StreamOpen::Refused {
            reply: EntryReply::refused("route_mismatch"),
            actor: Some(actor),
        };
    }
    // `/ops/frames` is WebSocket-only: the router answers a plain GET with 501, so the stream
    // half reads the same frame hub a viewer socket reads. The target is the request's
    // `?target=` query - the key the channel registration already carries - resolved through
    // the registry's own fixed-target rule. A request the WS door would serve list-only, or
    // refuse, keeps the route's ordinary answer (the branch falls through).
    if claimed_route == "ops.frames" && method == "GET" && path == "/ops/frames" {
        if let Some(opened) = frames_stream(app, body, &actor).await {
            return opened;
        }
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
        Err(_) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused("malformed"),
                actor: Some(actor),
            }
        }
    };
    request.extensions_mut().insert(principal);
    let response = match router.clone().oneshot(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    };
    StreamOpen::Opened {
        status: response.status(),
        actor,
        body: response.into_body(),
    }
}

/// The `/ops/frames` stream half: subscribe to the named target's frame hub and carry its
/// broadcast messages as stream chunks.
///
/// `None` means no hub applies (the request names no target and no fixed target is configured),
/// so the caller falls through to the route's ordinary answer. A subscription the registry
/// refuses is the one unary refusal; an opened one is a body that ends after E6.
async fn frames_stream(app: &AppState, body: &Value, actor: &str) -> Option<StreamOpen> {
    let requested = body.get("query").and_then(Value::as_str).and_then(|query| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "target" && !value.is_empty()).then(|| value.to_owned())
        })
    });
    match app
        .ops_frames_registry()
        .entry_subscription(app, requested.as_deref())?
    {
        Ok(subscription) => Some(StreamOpen::Opened {
            status: StatusCode::OK,
            actor: actor.to_owned(),
            body: Body::from_stream(subscription.into_stream()),
        }),
        Err(code) => Some(StreamOpen::Refused {
            reply: EntryReply::refused(code),
            actor: Some(actor.to_owned()),
        }),
    }
}

/// The `cursor` a validated stream request carries (a payload byte offset), if any.
///
/// The protocol layer already judged its type (`u64`) and the closed field set; this read only
/// registers the value for the N3 registry - mapping it onto an inner `?from=` is N8's slice,
/// never this one's (U-C36-5).
pub(crate) fn stream_cursor(body: &Value) -> Option<u64> {
    body.get("cursor").and_then(Value::as_u64)
}

/// What one upstream stream frame did at the receive arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamUpOutcome {
    /// A registered `{keyframe: true}` was forwarded to its feed exactly once.
    Forwarded,
    /// Unknown kind, wrong shape, bad version, no owning stream, or a registered feed that is
    /// gone: nothing forwarded.
    Ignored,
    /// `{pause}`/`{target}` on a registered stream: known and recorded, but no hub state is
    /// invented before ruling ⑥ refines their semantics (C2 half-gate).
    RegisteredNoForward,
}

/// Receive one upstream stream frame: judge its kind and forward at most once.
///
/// `key` is the registered feed of the stream the frame's id named, or `None` when the id owns
/// no stream. The body is a one-member object from the closed set: `{keyframe: true}` asks the
/// feed once; `{pause: bool}` and `{target: "..."}` are known kinds with zero forwarding until
/// ruling ⑥ defines their hub landing; anything else forwards nothing.
pub(crate) fn stream_up_receive(
    key: Option<&FeedKey>,
    up: &EntryStreamUp,
    forward: &dyn Fn(&FeedKey) -> bool,
) -> StreamUpOutcome {
    if up.v != ENTRY_CALL_VERSION || up.validate().is_err() {
        return StreamUpOutcome::Ignored;
    }
    let Some(key) = key else {
        return StreamUpOutcome::Ignored;
    };
    let Some(body) = up.body.as_object() else {
        return StreamUpOutcome::Ignored;
    };
    if body.len() != 1 {
        return StreamUpOutcome::Ignored;
    }
    if body.get("keyframe").and_then(Value::as_bool) == Some(true) {
        // The feed's own answer is the outcome: a registered target whose feed is gone
        // forwarded nothing, and claiming `Forwarded` would hide that.
        return if forward(key) {
            StreamUpOutcome::Forwarded
        } else {
            StreamUpOutcome::Ignored
        };
    }
    if body.get("pause").is_some_and(Value::is_boolean) {
        return StreamUpOutcome::RegisteredNoForward;
    }
    if body.get("target").is_some_and(Value::is_string) {
        return StreamUpOutcome::RegisteredNoForward;
    }
    StreamUpOutcome::Ignored
}

/// Whether a holder proof is bound to the device resolution settled on: the proof's signed
/// target must be exactly `mcp:<resolved>`. One function for the named and the null-target
/// asks alike - the same code, the same refusal, the same zero-issuance path - so the named
/// form's binding stays directly testable behind [`summrise_protocol::EntryCall::validate`]'s
/// earlier same-shaped check.
pub(crate) fn check_proof_binding(proof_target: &str, resolved: &str) -> Result<(), &'static str> {
    if proof_target == format!("mcp:{resolved}") {
        Ok(())
    } else {
        Err("bad_proof")
    }
}

/// `route.grant`: verify the caller's credential, resolve exactly one holder of the asked
/// service, and sign one route to it through the router's only signer.
///
/// The gate order is the security argument and does not move: the assertion is verified
/// (root signature first, then workspace/window/current-epoch, then the hash-bound holder
/// proof and its freshness) before any field of it is believed; resolution settles the one
/// target; only then is the proof bound to that target, the signed audience matched against
/// it, and the asked service narrowed by the assertion's own service list. `target: null`
/// means "resolve exactly one for me", never "all of them": the aggregate `POST /mcp/all`
/// door is the Control plane's own fan-out and never constructs this path, and a route grant
/// names one target and one service by shape. Every refusal is one closed code, no `route`
/// key, no second audit row, and no field value echoed back.
async fn route_grant(app: &AppState, caller: &str, body: &Value) -> EntryReply {
    let now_ms = (app.now)();
    let Some(service_text) = body
        .get("service")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return EntryReply::refused("malformed");
    };
    let Some(svc) = ServiceName::parse(&service_text).ok() else {
        return EntryReply::refused("malformed");
    };
    let named_target = body
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // The shapes were closed by `validate`; a parse failure here is the same malformed answer.
    let Ok(assertion) = body
        .get("assertion")
        .ok_or(())
        .and_then(|value| AssertionEnvelope::from_value(value).map_err(|_| ()))
    else {
        return EntryReply::refused("malformed");
    };
    let Ok(proof) = body
        .get("proof")
        .ok_or(())
        .and_then(|value| ProofEnvelope::from_value(value).map_err(|_| ()))
    else {
        return EntryReply::refused("malformed");
    };

    // Gate (iii), D1-D4: what the root signed, bound to this holder, still fresh.
    let verified = match verify_credential(app, &assertion, &proof, now_ms) {
        Ok(verified) => verified,
        Err(code) => return EntryReply::refused(code),
    };
    let claims = &verified.assertion.assertion;

    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let workspace_id = workspace.id;

    // Gate (iv): resolve exactly one. A named target is filtered to itself before the router
    // sees it (its proof binding is not consulted when it is not even a holder); a null
    // target resolves over every current holder and only an exactly-one answer signs.
    let holders = app.channels.route_service(&workspace_id, &svc);
    let holders4: Vec<String> = match &named_target {
        Some(target) => {
            if holders.contains(target) {
                vec![target.clone()]
            } else {
                return EntryReply::refused("not_resolved");
            }
        }
        None => holders,
    };
    let devices: Vec<ResolveDevice> = app
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&workspace_id)
        .into_iter()
        .map(|device| ResolveDevice {
            id: device.id,
            name: device.name,
        })
        .collect();
    let allowed: Vec<String> = devices.iter().map(|device| device.id.clone()).collect();
    let request = ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Mcp,
        svc.clone(),
    )));
    let permits = |id: &str| workspace.permits_device(id);
    let decision = route(RouteInput {
        request: &request,
        scope: &ResolveScope {
            workspace_epoch: workspace.grant_epoch,
            // The verified credential's own epoch, never a stand-in: 0 would skip the
            // router's stale check and the workspace value would mask a D2 miss.
            credential_epoch: claims.grant_epoch,
            allowed: &allowed,
            devices: &devices,
        },
        holders: &holders4,
        permits: &permits,
        revoked: &|id: &str| app.revocations().is_revoked(id),
    });
    let resolved = match decision {
        RouteDecision::Resolved(reply) => match reply.device {
            Some(device) => device,
            None => return EntryReply::refused("not_resolved"),
        },
        _ => return EntryReply::refused("not_resolved"),
    };

    // Gate (ii): both sides are trusted now - the proof verified above, the target resolved.
    if let Err(code) = check_proof_binding(&verified.proof.proof.target, &resolved) {
        return EntryReply::refused(code);
    }

    // Gate (iii), D5: the signed audience must name this resolution. A service audience must
    // name the asked service exactly (stricter than the device verifier's door-prefix match),
    // and a strict policy admits only an assertion narrowed to this one device.
    let audience_ok = if claims.policy == Policy::Strict {
        matches!(&claims.audience, Audience::Device(id) if id == &resolved)
    } else {
        match &claims.audience {
            Audience::Workspace => true,
            Audience::Device(id) => id == &resolved,
            Audience::Service(name) => name == &svc,
        }
    };
    if !audience_ok {
        return EntryReply::refused("bad_proof");
    }

    // Gate (i): the asked service must be inside the assertion's narrowing list. An absent
    // list narrows nothing on the device side, but this issuer fails closed: no list, no
    // route - the caller asks its console for a credential that names the service.
    let service_ok = matches!(&claims.services, Some(list) if list.contains(&svc));
    if !service_ok {
        return EntryReply::refused("service_denied");
    }

    // The route names where to dial: the target's own broker registration, read now. No
    // broker view or an empty/stale answer signs nothing - exactly the peer door's rule,
    // with this door's one closed refusal in place of its silent fallback.
    let Some(broker) = app.mesh_broker.clone() else {
        return EntryReply::refused("not_resolved");
    };
    let registered = match summrise_mesh::lookup_candidates(
        &broker,
        &resolved,
        now_ms,
        std::time::Duration::from_secs(3),
        &app.mesh_broker_trust,
    )
    .await
    {
        Ok(registered) => registered,
        Err(_) => return EntryReply::refused("not_resolved"),
    };
    let candidates: Vec<summrise_protocol::route::RouteCandidate> = registered
        .iter()
        .take(summrise_protocol::route::MAX_ROUTE_CANDIDATES)
        .map(|candidate| {
            let kind = match candidate.kind {
                summrise_mesh::rendezvous::CandidateKind::Udp => {
                    summrise_protocol::route::CandidateKind::Udp
                }
                summrise_mesh::rendezvous::CandidateKind::Tcp => {
                    summrise_protocol::route::CandidateKind::Tcp
                }
            };
            summrise_protocol::route::RouteCandidate::new(kind, &candidate.addr)
        })
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default();
    if candidates.is_empty() {
        return EntryReply::refused("not_resolved");
    }

    // One-shot id from the console's one CSPRNG, exactly as the peer door mints it; never
    // the proof's nonce, which keys replay on the holder side, not route identity.
    let id = hex::encode(&auth::random_32()[..8]);
    let workspace_hex = workspace_id.as_hex();
    let issued = issue_route_for(
        TargetGrantInput {
            target: &resolved,
            service: ServiceRef::new(UriScheme::Mcp, svc),
            workspace: &workspace_hex,
            caller,
            grant_epoch: workspace.grant_epoch,
            id: &id,
            candidates: &candidates,
            now_ms,
            // The peer route's lifetime, by the router's one constant: 30s at issue, under
            // the wire's 60s ceiling. The body carries no ttl and none is taken from it.
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &app.grant_key,
    );
    match issued {
        Ok(envelope) => match serde_json::to_value(&envelope) {
            Ok(route) => EntryReply::ok(json!({ "route": route })),
            Err(_) => EntryReply::refused("wire"),
        },
        Err(refusal) => EntryReply::refused(match refusal {
            GrantRefusal::NotResolved => "not_resolved",
            GrantRefusal::WrongDoor => "wrong_door",
            GrantRefusal::TooManyCandidates => "too_many_candidates",
            GrantRefusal::BadTtl => "bad_ttl",
            GrantRefusal::Wire(_) => "wire",
        }),
    }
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
    check_assertion(app, &envelope, now_ms, false)
}

/// The one root-signature / workspace / window pass both entry verifiers share.
///
/// `require_current_epoch` is the route door's addition: only there is an assertion whose
/// grant epoch is not the workspace's current epoch refused whole (a lower epoch is stale, a
/// higher one is a signed fact this console has not adopted - neither mints a route). The
/// identity-mapping caller keeps its existing byte-for-byte answer without the epoch term.
fn check_assertion(
    app: &AppState,
    envelope: &AssertionEnvelope,
    now_ms: u64,
    require_current_epoch: bool,
) -> Result<EntryPrincipal, &'static str> {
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
        .clone();
    if envelope.assertion.workspace != workspace.id.as_hex() {
        return Err("workspace_mismatch");
    }
    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if now_ms.saturating_add(skew) < envelope.assertion.issued_at_ms {
        return Err("not_yet_valid");
    }
    if now_ms.saturating_sub(skew) >= envelope.assertion.expires_at_ms {
        return Err("expired");
    }
    if require_current_epoch && envelope.assertion.grant_epoch != workspace.grant_epoch {
        return Err("bad_assertion");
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

/// One credential the route door verified: both envelopes, kept so the gates below read the
/// signed facts, never a re-parse.
pub(crate) struct VerifiedCredential {
    /// The root-signed assertion envelope (D1/D2 passed).
    pub(crate) assertion: AssertionEnvelope,
    /// The holder proof envelope (D3/D4 passed).
    pub(crate) proof: ProofEnvelope,
}

/// Verify a presented credential for the route door: the root half through
/// [`check_assertion`] (with the current-epoch term), then the holder half.
///
/// Order inside the holder half matters: the proof's `assertion_hash` is compared to the
/// hash of this assertion's canonical message and root signature hex first - so a proof made
/// for another assertion of the same holder dies here - and only then is the holder's
/// signature over the proof checked against the holder key the assertion names. A proof
/// older than one clock skew from now is refused with the same code. The proof's nonce is
/// not stored (no replay ledger on this door yet) and its `request_hash` is not compared:
/// there is no MCP request at this door to bind it to.
fn verify_credential(
    app: &AppState,
    assertion: &AssertionEnvelope,
    proof: &ProofEnvelope,
    now_ms: u64,
) -> Result<VerifiedCredential, &'static str> {
    let _principal = check_assertion(app, assertion, now_ms, true)?;
    let claims = &assertion.assertion;
    let signed = &proof.proof;

    let mut hasher = Sha256::new();
    hasher.update(claims.canonical_message().as_bytes());
    hasher.update(b"\n");
    hasher.update(assertion.signature.as_bytes());
    if signed.assertion_hash != hex::encode(&hasher.finalize()) {
        return Err("bad_proof");
    }
    let holder_bytes = hex::decode_32(&claims.holder).ok_or("bad_proof")?;
    let holder_key = VerifyingKey::from_bytes(&holder_bytes).map_err(|_| "bad_proof")?;
    let proof_signature = hex::decode_64(&proof.signature).ok_or("bad_proof")?;
    holder_key
        .verify_strict(
            signed.canonical_message().as_bytes(),
            &Signature::from_bytes(&proof_signature),
        )
        .map_err(|_| "bad_proof")?;

    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if signed.issued_at_ms.abs_diff(now_ms) > skew {
        return Err("bad_proof");
    }

    Ok(VerifiedCredential {
        assertion: assertion.clone(),
        proof: proof.clone(),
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
        console_inner(None)
    }

    /// [`console`] with a mesh broker configured, for the route arm's candidate lookup.
    fn console_with_broker(broker: &str) -> (Console, TempDir) {
        console_inner(Some(broker.to_owned()))
    }

    fn console_inner(mesh_broker: Option<String>) -> (Console, TempDir) {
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
            mesh_broker,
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

    /// The channel caller every entry test presents: a fixed 64-hex device id. The exchange
    /// arm never reads it; the route arm signs it as `caller`, byte for byte.
    fn caller_id() -> String {
        "55".repeat(32)
    }

    fn exchange_body(holder: &str, token: &str) -> Value {
        json!({ "holder": holder, "credential": { "token": token } })
    }

    #[tokio::test]
    async fn an_entry_exchange_signs_one_assertion_for_the_holder() {
        let (console, _dir) = console();
        let holder = holder();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder, &"11".repeat(32))),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder(), "x")),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("entry_not_enabled"));
    }

    #[tokio::test]
    async fn an_unknown_entry_op_is_refused_before_its_body_is_read() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let mut call = EntryCall::new(ENTRY_OP_EXCHANGE, json!({}));
        call.op = "auth.logout".to_owned();
        assert_eq!(
            handler(caller_id(), call).await,
            EntryReply::refused("unknown_op")
        );
    }

    #[tokio::test]
    async fn a_bad_credential_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_EXCHANGE,
                exchange_body(&holder(), &"33".repeat(32)),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({
                    "holder": holder(),
                    "refresh": crate::hex::encode(&token),
                    "revoke": false,
                }),
            ),
        )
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
        let signed_in = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder, &"11".repeat(32))),
        )
        .await;
        assert!(signed_in.ok);
        let refresh = signed_in.body["refresh"].as_str().unwrap().to_owned();
        let rotated = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": refresh, "revoke": false }),
            ),
        )
        .await;
        assert!(rotated.ok, "a live refresh rotates: {rotated:?}");
        assert_ne!(rotated.body["refresh"], refresh, "one-time rotation");
        let revoked = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": true }),
            ),
        )
        .await;
        assert_eq!(revoked, EntryReply::ok(json!({ "revoked": true })));
        let after = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": false }),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_EXCHANGE,
                exchange_body(&holder(), &"11".repeat(32)),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&assertion, None),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&forged.to_string(), None),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("bad_assertion"));
    }

    #[tokio::test]
    async fn an_http_entry_request_with_undecodable_body_b64_is_malformed() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&assertion, Some("!!not-base64!!")),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/tokens",
                    None,
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                ),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
        // `auth.login` is a bootstrap operation, never an http forward.
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "POST",
                    "auth.login",
                    "/auth",
                    None,
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                ),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
    }

    /// R8 (N9): `activity.shot` is on the forwardable closed set, so its claim reaches the
    /// router and its PNG comes back whole; the C3_6 streaming rows are not forwardable through
    /// `http.request`, so impersonating them is still a mismatch.
    #[tokio::test]
    async fn an_activity_shot_http_request_is_forwarded_and_streaming_rows_are_not() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&handler).await;
        // A scripted inner router: the real shot handler reads the capture store, so the
        // dispatch seam is proven with the same path answering a known PNG.
        let png = b"\x89PNG\r\n\x1a\nscripted-inner";
        let scripted = Router::new().route(
            "/activity/shot/:device/:id",
            axum::routing::get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    axum::body::Bytes::from_static(png),
                )
            }),
        );
        let request_id = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let (reply, actor) = http_dispatch(
            &scripted,
            &app,
            &http_call(
                &assertion,
                "GET",
                "activity.shot",
                "/activity/shot/dev1/id1",
                None,
                request_id,
            ),
        )
        .await;
        assert!(reply.ok, "the shot row forwards: {reply:?}");
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        assert_eq!(reply.body["status"], 200);
        assert_eq!(reply.body["truncated"], false);
        assert_eq!(reply.body["headers"]["content-type"], "image/png");
        assert!(actor.is_some(), "the assertion verified");
        let delivered =
            crate::captures::decode_base64(reply.body["body_b64"].as_str().expect("body_b64"))
                .expect("the scripted PNG decodes");
        assert_eq!(delivered, png);

        for route in ["terminal.stream", "events.stream", "ops.frames"] {
            let (reply, _) = http_dispatch(
                &scripted,
                &app,
                &http_call(
                    &assertion,
                    "GET",
                    route,
                    "/activity/shot/dev1/id1",
                    None,
                    request_id,
                ),
            )
            .await;
            assert_eq!(reply, EntryReply::refused("route_mismatch"), "{route}");
        }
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
        let answered = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/fleet",
                    None,
                    "cccccccccccccccccccccccccccccccc",
                ),
            ),
        )
        .await;
        assert!(answered.ok, "the answered call: {answered:?}");
        let refused = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/tokens",
                    None,
                    "dddddddddddddddddddddddddddddddd",
                ),
            ),
        )
        .await;
        assert_eq!(refused, EntryReply::refused("route_mismatch"));
        // A body `validate` refuses before the arm runs is a refusal too: one row,
        // the closed code, and no actor - nothing was verified.
        let malformed = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "",
                    "/fleet",
                    None,
                    "ffffffffffffffffffffffffffffffff",
                ),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "POST",
                    "fleet.rename",
                    &format!("/fleet/{device}/name"),
                    Some(&payload),
                    "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                ),
            ),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_HTTP_REQUEST, body),
        )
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

    // ---- `route.grant` (C3-5 S1b): the four gates -------------------------------------------

    use ed25519_dalek::{Signer as _, SigningKey};
    use summrise_protocol::principal::{
        HolderProof, PrincipalAssertion, ASSERTION_VERSION, PROOF_VERSION,
    };
    use summrise_protocol::route::RouteGrantEnvelope;

    /// The console root key the test console loaded from its `grant.key` ("22" x 32 hex).
    fn root_key() -> SigningKey {
        SigningKey::from_bytes(&[0x22; 32])
    }

    /// The holder key every route proof here is made with (its public half is `holder()`).
    fn holder_key() -> SigningKey {
        SigningKey::from_bytes(&[0x33; 32])
    }

    /// The mesh peer id a seed names: device ids on this door are raw Ed25519 public keys.
    fn device_id_of(seed: u8) -> String {
        crate::hex::encode(
            SigningKey::from_bytes(&[seed; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    fn svc(name: &str) -> ServiceName {
        ServiceName::parse(name).expect("a service name")
    }

    /// A claim set the test console's root signs and accepts as-is: current epoch, in-window,
    /// workspace audience under the open policy, narrowed to the two terminal services.
    fn base_claims(app: &AppState) -> PrincipalAssertion {
        PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: app.workspace_id().as_hex(),
            principal: PrincipalId::OWNER.as_hex(),
            role: Role::Operator,
            services: Some(vec![svc("terminal.read"), svc("terminal.create")]),
            grant_epoch: 1,
            issued_at_ms: NOW - 60_000,
            expires_at_ms: NOW - 60_000 + 3_600_000,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: holder(),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        }
    }

    /// The §3 binding: SHA-256 over the canonical claims, one newline, the root signature hex.
    fn assertion_hash_of(claims: &PrincipalAssertion, signature: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(signature.as_bytes());
        crate::hex::encode(&hasher.finalize())
    }

    fn sign_claims(claims: &PrincipalAssertion) -> AssertionEnvelope {
        let signature = root_key().sign(claims.canonical_message().as_bytes());
        AssertionEnvelope {
            assertion: claims.clone(),
            signature: crate::hex::encode(&signature.to_bytes()),
        }
    }

    /// One holder proof over `claims`, correctly bound and signed by `key`.
    fn proof_for(
        claims: &PrincipalAssertion,
        envelope: &AssertionEnvelope,
        target: &str,
        issued_at_ms: u64,
        key: &SigningKey,
    ) -> ProofEnvelope {
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: assertion_hash_of(claims, &envelope.signature),
            nonce: "bb".repeat(16),
            issued_at_ms,
            target: target.to_owned(),
            request_hash: "cc".repeat(32),
        };
        let signature = key.sign(proof.canonical_message().as_bytes());
        ProofEnvelope {
            proof,
            signature: crate::hex::encode(&signature.to_bytes()),
        }
    }

    fn route_body(
        service: &str,
        named: Option<&str>,
        envelope: &AssertionEnvelope,
        proof: &ProofEnvelope,
    ) -> Value {
        json!({
            "schema": "entry.route.v1",
            "service": service,
            "target": named,
            "assertion": envelope.to_value(),
            "proof": proof.to_value(),
        })
    }

    /// The fully valid ask: `terminal.read`, bound to `target`, holder-fresh at `NOW`.
    fn valid_route_body(app: &AppState, named: Option<&str>, proof_target: &str) -> Value {
        let claims = base_claims(app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(&claims, &envelope, proof_target, NOW, &holder_key());
        route_body("terminal.read", named, &envelope, &proof)
    }

    fn flip_first_hex(text: &str) -> String {
        let mut chars = text.chars();
        let first = chars.next().expect("non-empty hex");
        let replacement = if first == 'a' { 'b' } else { 'a' };
        format!("{replacement}{}", chars.collect::<String>())
    }

    fn assert_route_refused(reply: &EntryReply, code: &str) {
        assert!(!reply.ok, "refused: {reply:?}");
        assert_eq!(reply.body["error"], json!(code), "{reply:?}");
        assert!(
            reply.body.get("route").is_none(),
            "no route on refusal: {reply:?}"
        );
    }

    fn assert_route_signed(reply: &EntryReply) -> RouteGrantEnvelope {
        assert!(reply.ok, "signed: {reply:?}");
        RouteGrantEnvelope::from_value(&reply.body["route"]).expect("a v1 route envelope")
    }

    /// The route-flag-on dispatch over `console`, with caller presented per call.
    fn route_handler(console: &Console, route_on: bool) -> EntryHandler {
        handler_with_route_flag(console.router(), console.app(), true, route_on)
    }

    /// Register one device in the workspace registry and bring its channel online serving
    /// `services`: the two facts resolution reads, through the channels test seam.
    async fn register_and_online(app: &AppState, seed: u8, services: &[&str]) -> String {
        let id = device_id_of(seed);
        app.devices
            .lock()
            .unwrap()
            .register(&id, &id, None, &[seed; 32], NOW)
            .expect("the device registers");
        app.channels
            .test_bring_online(&app.workspace_id(), &id, services)
            .await;
        id
    }

    /// A broker holding one fresh candidate for the 0x44 target, at the test clock.
    async fn broker_url_with_target_candidate() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a broker listener");
        let addr = listener.local_addr().expect("the broker's address");
        tokio::spawn(async move {
            axum::serve(listener, summrise_mesh::Broker::new().router())
                .await
                .expect("the test broker serves");
        });
        let url = format!("http://{addr}");
        let peer = summrise_mesh::Identity::from_private_bytes([0x44; 32]);
        let candidate = summrise_mesh::rendezvous::Candidate::new(
            summrise_mesh::rendezvous::CandidateKind::Udp,
            "127.0.0.1:51820",
            NOW,
        );
        summrise_mesh::Rendezvous::with_clock(peer, vec![candidate], 30_000, move || NOW)
            .register(&url)
            .await
            .expect("the target registers at the broker");
        url
    }

    /// A console whose 0x44 device is registered and online on both terminal services.
    /// With `with_candidate`, the broker view also names a way to dial it (signable); without,
    /// every gate before the candidate lookup still runs (refusal tests).
    async fn route_online(with_candidate: bool) -> (Console, TempDir, String) {
        let (console, dir) = if with_candidate {
            let url = broker_url_with_target_candidate().await;
            console_with_broker(&url)
        } else {
            console()
        };
        let target =
            register_and_online(&console.app(), 0x44, &["terminal.read", "terminal.create"]).await;
        (console, dir, target)
    }

    #[tokio::test]
    async fn route_grant_flag_off_refuses_before_any_parsing() {
        let (console, _dir) = console();
        let app = console.app();
        let target = device_id_of(0x44);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, false)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "entry_not_enabled");
    }

    #[tokio::test]
    async fn route_grant_named_target_signs_route_for_the_channel_caller() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        let handler = route_handler(&console, true);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_ROUTE_GRANT, body.clone()),
        )
        .await;
        let route = assert_route_signed(&reply);
        let grant = &route.route_grant;
        // The caller is the channel's device id and nothing the body claimed.
        assert_eq!(grant.caller, caller_id());
        assert_eq!(grant.target, target);
        assert_eq!(grant.workspace, app.workspace_id().as_hex());
        assert_eq!(grant.grant_epoch, 1);
        assert_eq!(grant.service.name.as_str(), "terminal.read");
        assert_eq!(grant.candidates.len(), 1, "{route:?}");
        assert_eq!(grant.candidates[0].addr, "127.0.0.1:51820");
        // TTL O1: the peer selection value exactly, not merely a range.
        assert_eq!(grant.expires_at_ms - grant.issued_at_ms, 30_000);
        // Signed by the console root every device pins.
        let signature = crate::hex::decode_64(&route.signature).expect("signature hex");
        root_key()
            .verifying_key()
            .verify_strict(
                route.canonical_message().as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&signature),
            )
            .expect("the console grant key signed the route");
        // The same body over another channel carries that channel's caller.
        let other_caller = device_id_of(0x66);
        let reply = handler(
            other_caller.clone(),
            EntryCall::new(ENTRY_OP_ROUTE_GRANT, body),
        )
        .await;
        assert_eq!(assert_route_signed(&reply).route_grant.caller, other_caller);
    }

    #[tokio::test]
    async fn route_grant_null_target_resolves_the_one_online_holder() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_eq!(assert_route_signed(&reply).route_grant.target, target);
    }

    #[tokio::test]
    async fn route_grant_signs_service_inside_the_assertion_services() {
        let (console, _dir, _target) = route_online(true).await;
        let app = console.app();
        let target = device_id_of(0x44);
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.create", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        let route = assert_route_signed(&reply);
        assert_eq!(route.route_grant.service.name.as_str(), "terminal.create");
    }

    #[tokio::test]
    async fn route_grant_rejects_service_outside_the_assertion_services() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.services = Some(vec![svc("files.read")]);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.create", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "service_denied");
    }

    #[tokio::test]
    async fn route_grant_rejects_when_the_assertion_narrows_to_no_services() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.services = None;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "service_denied");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_flipped_assertion_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let mut envelope = sign_claims(&claims);
        envelope.signature = flip_first_hex(&envelope.signature);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_assertion");
    }

    #[tokio::test]
    async fn route_grant_rejects_synthetic_fixture_signatures() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let mut envelope = sign_claims(&claims);
        envelope.signature = "ef".repeat(64);
        let mut proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.signature = "ef".repeat(64);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_assertion");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_flipped_proof_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let mut proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.signature = flip_first_hex(&proof.signature);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_assertion_hash_mismatch_with_valid_holder_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        // Holder signs a proof whose hash names a *different* assertion: signature valid,
        // binding wrong. Only the hash comparison kills it.
        let mut other = claims.clone();
        other.nonce = "dd".repeat(16);
        let other_envelope = sign_claims(&other);
        let mut proof = proof_for(
            &other,
            &other_envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.proof.assertion_hash = assertion_hash_of(&other, &other_envelope.signature);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_same_holder_other_assertion_proof() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        // A complete, valid proof for another assertion of the same holder, transplanted.
        let mut other = claims.clone();
        other.nonce = "dd".repeat(16);
        let other_envelope = sign_claims(&other);
        let proof = proof_for(
            &other,
            &other_envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_proof_signed_by_another_key() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let wrong_key = SigningKey::from_bytes(&[0x77; 32]);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &wrong_key,
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_stale_proof() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW - 600_000,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_workspace_mismatch() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.workspace = "99".repeat(16);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "workspace_mismatch");
    }

    #[tokio::test]
    async fn route_grant_rejects_an_expired_assertion() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.issued_at_ms = NOW - 3_600_000;
        claims.expires_at_ms = NOW - 600_000;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "expired");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_not_yet_valid_assertion() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.issued_at_ms = NOW + 360_000;
        claims.expires_at_ms = NOW + 360_000 + 3_600_000;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_yet_valid");
    }

    #[tokio::test]
    async fn route_grant_rejects_stale_and_future_grant_epochs() {
        let (console, _dir) = console();
        let app = console.app();
        app.workspace.lock().unwrap().grant_epoch = 2;
        for epoch in [1u64, 3u64] {
            let mut claims = base_claims(&app);
            claims.grant_epoch = epoch;
            let envelope = sign_claims(&claims);
            let proof = proof_for(
                &claims,
                &envelope,
                &format!("mcp:{}", device_id_of(0x44)),
                NOW,
                &holder_key(),
            );
            let body = route_body(
                "terminal.read",
                Some(&device_id_of(0x44)),
                &envelope,
                &proof,
            );
            let reply = route_handler(&console, true)(
                caller_id(),
                EntryCall::new(ENTRY_OP_ROUTE_GRANT, body),
            )
            .await;
            assert_route_refused(&reply, "bad_assertion");
        }
    }

    #[tokio::test]
    async fn route_grant_null_target_ambiguous_holders_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        register_and_online(&app, 0x45, &["terminal.read"]).await;
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_null_target_policy_denied_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        app.workspace.lock().unwrap().policy = Some(crate::workspace::WorkspacePolicy::Strict);
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_policy_denied_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        app.workspace.lock().unwrap().policy = Some(crate::workspace::WorkspacePolicy::Strict);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_not_a_holder_is_not_resolved() {
        let (console, _dir, _target) = route_online(false).await;
        let app = console.app();
        let named = device_id_of(0x46);
        let body = valid_route_body(&app, Some(&named), &format!("mcp:{named}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_with_second_holder_signs_the_named_one() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        register_and_online(&app, 0x45, &["terminal.read"]).await;
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_eq!(assert_route_signed(&reply).route_grant.target, target);
    }

    #[tokio::test]
    async fn route_grant_null_target_rejects_proof_for_another_device() {
        let (console, _dir, _target) = route_online(false).await;
        let app = console.app();
        let other = device_id_of(0x46);
        let body = valid_route_body(&app, None, &format!("mcp:{other}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_named_proof_mismatch_is_malformed_through_the_handle() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let other = device_id_of(0x46);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{other}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "malformed");
    }

    #[test]
    fn route_grant_check_proof_binding_rejects_a_mismatched_target_directly() {
        let target = device_id_of(0x44);
        assert_eq!(
            check_proof_binding(&format!("mcp:{}", device_id_of(0x46)), &target),
            Err("bad_proof")
        );
        assert_eq!(
            check_proof_binding(&format!("mcp:{target}"), &target),
            Ok(())
        );
    }

    #[tokio::test]
    async fn route_grant_rejects_an_other_device_audience() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.audience = Audience::Device(device_id_of(0x46));
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_an_other_service_audience() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.audience = Audience::Service(svc("files.read"));
        claims.services = Some(vec![svc("files.read"), svc("terminal.read")]);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_workspace_audience_under_strict_policy_is_refused() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.policy = Policy::Strict;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_without_broker_candidates_is_not_resolved() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_closed_body_extra_field_is_malformed() {
        let (console, _dir) = console();
        let app = console.app();
        let target = device_id_of(0x44);
        let mut body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        body.as_object_mut()
            .unwrap()
            .insert("ttl_ms".into(), json!(60_000));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "malformed");
    }

    // --- C3-6 N2: stream.request dispatch (l432 R-N2-1..8, 11, 12; R-N2-3 per
    // the L911 route-admission exemption: mirror http non-empty, no literal table) ---

    fn stream_body(assertion: &str, route: &str, path: &str, request_id: &str) -> Value {
        http_call(assertion, "GET", route, path, None, request_id)
    }

    fn collecting_sink() -> (
        EntryStreamSink,
        Arc<std::sync::Mutex<Vec<EntryStreamFrame>>>,
    ) {
        let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = Arc::clone(&frames);
        (
            Arc::new(move |frame| {
                let held = Arc::clone(&held);
                Box::pin(async move {
                    held.lock().unwrap().push(frame);
                    true
                })
            }),
            frames,
        )
    }

    fn stream_handlers(
        router: Router,
        app: &AppState,
    ) -> (EntryStreamHandler, EntryStreamUpHandler) {
        let built = build_handlers(router, Arc::clone(app), true, false);
        (built.stream, built.stream_up)
    }

    fn scripted_router(items: Vec<Result<axum::body::Bytes, std::io::Error>>) -> Router {
        let slot = Arc::new(std::sync::Mutex::new(Some(items)));
        Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                async move {
                    let items = slot.lock().unwrap().take().expect("one scripted call");
                    let stream = futures_util::stream::iter(items);
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        )
    }

    fn chunk_frame(seq: u64, body: &[u8]) -> EntryStreamFrame {
        EntryStreamFrame {
            v: summrise_protocol::ENTRY_CALL_VERSION,
            kind: StreamKind::Chunk,
            seq,
            body_b64: Some(base64_encode(body)),
            code: None,
        }
    }

    /// The frame discipline a stream sink observes, asserted from the frames alone: every sent
    /// frame is one the protocol's own `validate()` accepts, `seq` is dense from 0, and exactly
    /// one terminal frame (`end` or `error`) closes the stream as its last frame - an `error`
    /// terminal is never followed by an `end`.
    fn assert_stream_frame_discipline(frames: &[EntryStreamFrame]) {
        assert!(!frames.is_empty(), "a stream sends at least one frame");
        for (index, frame) in frames.iter().enumerate() {
            assert!(
                frame.validate().is_ok(),
                "frame {index} passes EntryStreamFrame::validate(): {frame:?}"
            );
            assert_eq!(
                frame.seq, index as u64,
                "seq is dense from 0 (frame {index}): {frames:?}"
            );
        }
        let terminals: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.kind != StreamKind::Chunk)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(terminals.len(), 1, "exactly one terminal frame: {frames:?}");
        assert_eq!(
            terminals[0],
            frames.len() - 1,
            "nothing is sent after the terminal: {frames:?}"
        );
        if frames[terminals[0]].kind == StreamKind::Error {
            assert!(
                !frames.iter().any(|frame| frame.kind == StreamKind::End),
                "an error terminal is never followed by an end: {frames:?}"
            );
        }
    }

    #[tokio::test]
    async fn stream_sends_three_sse_chunks_in_order_then_one_end() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _ = AtomicUsize::new(0);
        let _ = Ordering::Relaxed;
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        // Gated inner: first chunk immediate, the tail waits on the test's gate,
        // so a drained (collect-then-send) implementation cannot pass.
        let (gate_tx, gate_rx) =
            tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
        let slot = Arc::new(std::sync::Mutex::new(Some(gate_rx)));
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                async move {
                    let rx = slot.lock().unwrap().take().expect("one gated call");
                    struct State {
                        first: Option<Result<axum::body::Bytes, std::io::Error>>,
                        rx: tokio::sync::mpsc::Receiver<Result<axum::body::Bytes, std::io::Error>>,
                    }
                    let state = State {
                        first: Some(Ok(axum::body::Bytes::from_static(b"one\n"))),
                        rx,
                    };
                    let stream = futures_util::stream::unfold(state, |mut state| async move {
                        if let Some(item) = state.first.take() {
                            Some((item, state))
                        } else {
                            state.rx.recv().await.map(|item| (item, state))
                        }
                    });
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let call = EntryCall::new(
            summrise_protocol::ENTRY_OP_STREAM_REQUEST,
            stream_body(
                &assertion,
                "events.stream",
                "/stream-test",
                "11111111111111111111111111111111",
            ),
        );
        let task = tokio::spawn(stream_handler(caller_id(), call, sink));
        // The first chunk must arrive while the inner tail is still gated.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        loop {
            if !frames.lock().unwrap().is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "first chunk precedes inner end (no drain)"
            );
            tokio::task::yield_now().await;
        }
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"two\n")))
            .await
            .unwrap();
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"three\n")))
            .await
            .unwrap();
        drop(gate_tx);
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("the stream completes")
            .expect("the stream task joins");
        assert_eq!(outcome, None, "an opened stream sends no unary reply");
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            4,
            "three chunks and exactly one end: {frames:?}"
        );
        assert_eq!(frames[0], chunk_frame(0, b"one\n"));
        assert_eq!(frames[1], chunk_frame(1, b"two\n"));
        assert_eq!(frames[2], chunk_frame(2, b"three\n"));
        assert_eq!(
            frames[3],
            EntryStreamFrame {
                v: summrise_protocol::ENTRY_CALL_VERSION,
                kind: StreamKind::End,
                seq: 3,
                body_b64: None,
                code: None,
            }
        );
    }

    #[tokio::test]
    async fn assertion_failure_sends_zero_stream_frames() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        forged["signature"] =
            Value::String(format!("{}{rest}", if first == "0" { "1" } else { "0" }));
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"x"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &forged.to_string(),
                    "events.stream",
                    "/stream-test",
                    "22222222222222222222222222222222",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, Some(EntryReply::refused("bad_assertion")));
        assert!(frames.lock().unwrap().is_empty(), "zero stream frames");
    }

    #[tokio::test]
    async fn route_admission_mirrors_http_non_empty_per_l911() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"data: 1\n\n"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        // Empty route: refused at the shape layer, zero frames (mirror http).
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "",
                    "/stream-test",
                    "33333333333333333333333333333333",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        assert!(frames.lock().unwrap().is_empty());
        // A non-empty route outside the http forwardable table is admitted:
        // L911 admits mirror-http-non-empty, no literal closed table.
        let (sink, frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "terminal.stream",
                    "/stream-test",
                    "44444444444444444444444444444444",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(
            opened, None,
            "the stream opened: admitted by non-empty route"
        );
        assert_eq!(frames.lock().unwrap().len(), 2, "one chunk and one end");
    }

    #[tokio::test]
    async fn inner_stream_error_yields_exactly_one_error_terminal() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"a")),
            Err(std::io::Error::other("boom")),
            Ok(axum::body::Bytes::from_static(b"b")),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "55555555555555555555555555555555",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            2,
            "one chunk then exactly one error: {frames:?}"
        );
        assert_eq!(frames[0], chunk_frame(0, b"a"));
        assert_eq!(
            frames[1],
            EntryStreamFrame {
                v: summrise_protocol::ENTRY_CALL_VERSION,
                kind: StreamKind::Error,
                seq: 1,
                body_b64: None,
                code: Some("malformed".to_owned()),
            }
        );
    }

    #[test]
    fn stream_up_positive_forwards_once_unknown_kind_and_ownerless_forward_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (calls_fwd, seen_fwd) = (Arc::clone(&calls), Arc::clone(&seen));
        let forward = move |key: &FeedKey| {
            calls_fwd.fetch_add(1, Ordering::SeqCst);
            seen_fwd.lock().unwrap().push(key.target().to_owned());
            true
        };
        let key = FeedKey::new("cdp-1");
        let up = |body: Value| EntryStreamUp {
            v: summrise_protocol::ENTRY_CALL_VERSION,
            body,
        };
        // Positive: registered {keyframe:true} forwards exactly once.
        assert_eq!(
            stream_up_receive(Some(&key), &up(json!({"keyframe": true})), &forward),
            StreamUpOutcome::Forwarded
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(seen.lock().unwrap().as_slice(), ["cdp-1"]);
        // Unknown kind, wrong shape and ownerless: zero forwards.
        for (label, owner, body) in [
            ("unknown kind", Some(&key), json!({"bogus": true})),
            ("wrong value type", Some(&key), json!({"keyframe": "x"})),
            ("ownerless", None, json!({"keyframe": true})),
            ("non-object body", Some(&key), json!(["keyframe"])),
        ] {
            assert_eq!(
                stream_up_receive(owner, &up(body), &forward),
                StreamUpOutcome::Ignored,
                "{label} forwards nothing"
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1, "still exactly one forward");
        // {pause}/{target} on a registered stream: registered, zero forwarded (C2 half-gate).
        for body in [json!({"pause": true}), json!({"target": "cdp-2"})] {
            assert_eq!(
                stream_up_receive(Some(&key), &up(body), &forward),
                StreamUpOutcome::RegisteredNoForward
            );
        }
        // A registered stream whose feed is gone forwarded nothing: the feed's answer is the
        // outcome, never a claimed Forwarded.
        let closed = |_: &FeedKey| false;
        assert_eq!(
            stream_up_receive(Some(&key), &up(json!({"keyframe": true})), &closed),
            StreamUpOutcome::Ignored,
            "a closed feed is not Forwarded"
        );
        assert_eq!(
            stream_up_receive(None, &up(json!({"pause": true})), &forward),
            StreamUpOutcome::Ignored,
            "ownerless pause is not registered"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn chunk_over_cap_refused_never_truncated() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        // Exactly at the cap: the frame validates and is delivered whole, never truncated.
        // The payload length is derived from the frame's own serialized overhead, so the
        // boundary is the protocol constant's, never a hardcoded number.
        let base = serde_json::to_vec(&chunk_frame(0, b""))
            .expect("the frame serializes")
            .len();
        let pad = summrise_protocol::MAX_ENTRY_STREAM_CHUNK_BYTES - base;
        assert_eq!(
            pad % 4,
            0,
            "a real base64 payload is 4-aligned and fills the cap exactly: {pad}"
        );
        let at_cap = vec![b'x'; pad / 4 * 3];
        assert_eq!(
            base64_encode(&at_cap).len(),
            pad,
            "the encoded payload is exactly the cap's remainder"
        );
        let router = scripted_router(vec![Ok(axum::body::Bytes::from(at_cap.clone()))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "61616161616161616161616161616161",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        {
            // The guard's own scope ends before the next await: a held lock across one is
            // exactly what the next case would trip on.
            let frames = frames.lock().unwrap();
            assert_eq!(frames.len(), 2, "exactly one chunk and one end");
            assert_eq!(
                frames[0],
                chunk_frame(0, &at_cap),
                "the at-cap chunk is intact, never truncated"
            );
            assert_eq!(
                frames[1],
                EntryStreamFrame {
                    v: summrise_protocol::ENTRY_CALL_VERSION,
                    kind: StreamKind::End,
                    seq: 1,
                    body_b64: None,
                    code: None,
                },
                "exactly one end, no error terminal"
            );
            assert_eq!(
                serde_json::to_vec(&frames[0])
                    .expect("the frame serializes")
                    .len(),
                summrise_protocol::MAX_ENTRY_STREAM_CHUNK_BYTES,
                "the accepted chunk sits exactly on the per-chunk cap"
            );
            assert_stream_frame_discipline(&frames);
        }
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"ok")),
            Ok(axum::body::Bytes::from(vec![b'x'; 1_600_000])),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "66666666666666666666666666666666",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            2,
            "prefix chunk, then the refusal terminal: {frames:?}"
        );
        assert_eq!(
            frames[0],
            chunk_frame(0, b"ok"),
            "the prefix is intact, not truncated"
        );
        assert_eq!(frames[1].kind, StreamKind::Error);
        assert_eq!(frames[1].code.as_deref(), Some("malformed"));
        assert_eq!(frames[1].seq, 1);
        assert_eq!(frames[1].body_b64, None, "the terminal carries no body");
        assert!(
            frames.iter().all(|frame| frame.kind != StreamKind::End),
            "no end after the error terminal: {frames:?}"
        );
        assert_stream_frame_discipline(&frames);
    }

    #[tokio::test]
    async fn stream_open_writes_exactly_one_audit_row() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let principal =
            verify_assertion(&app, &assertion, NOW).expect("the minted assertion verifies");
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"a")),
            Ok(axum::body::Bytes::from_static(b"b")),
            Ok(axum::body::Bytes::from_static(b"c")),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, _frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "77777777777777777777777777777777",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(opened, None);
        let (sink, _frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "",
                    "/stream-test",
                    "88888888888888888888888888888888",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        let rows = app.audit.newest_blocking(100);
        let for_trace = |trace: &str| {
            rows.iter()
                .filter(|row| row["kind"] == "entry_route" && row["trace"] == trace)
                .collect::<Vec<_>>()
        };
        let opened_rows = for_trace("77777777777777777777777777777777");
        assert_eq!(
            opened_rows.len(),
            1,
            "one row for three chunks: {opened_rows:?}"
        );
        assert_eq!(opened_rows[0]["status"], 200);
        assert_eq!(opened_rows[0]["actor"], principal.principal.as_hex());
        assert_eq!(opened_rows[0]["device_id"], "cd".repeat(32));
        let refused_rows = for_trace("88888888888888888888888888888888");
        assert_eq!(refused_rows.len(), 1, "validate refusal writes one row");
        assert_eq!(refused_rows[0]["status"], 0);
        assert_eq!(refused_rows[0]["detail"], "malformed");
        assert!(
            refused_rows[0]
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "no verified actor on a validate refusal"
        );
        // A stream refused at verification writes its one row too, actorless.
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        forged["signature"] =
            Value::String(format!("{}{rest}", if first == "0" { "1" } else { "0" }));
        let (sink, _frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &forged.to_string(),
                    "events.stream",
                    "/stream-test",
                    "dddddddddddddddddddddddddddddddd",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("bad_assertion")));
        let rows = app.audit.newest_blocking(100);
        let verify_rows: Vec<_> = rows
            .iter()
            .filter(|row| {
                row["kind"] == "entry_route" && row["trace"] == "dddddddddddddddddddddddddddddddd"
            })
            .collect();
        assert_eq!(
            verify_rows.len(),
            1,
            "one row for a verification refusal: {verify_rows:?}"
        );
        assert_eq!(verify_rows[0]["status"], 0);
        assert_eq!(verify_rows[0]["detail"], "bad_assertion");
        assert!(
            verify_rows[0]
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "no verified actor on a verification refusal"
        );
    }

    #[tokio::test]
    async fn stream_open_over_inflight_cap_refused() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let entered = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(MAX_ENTRY_STREAM_IN_FLIGHT + 1));
        let (entered_h, barrier_h) = (Arc::clone(&entered), Arc::clone(&barrier));
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let entered_h = Arc::clone(&entered_h);
                let barrier_h = Arc::clone(&barrier_h);
                async move {
                    entered_h.fetch_add(1, Ordering::SeqCst);
                    barrier_h.wait().await;
                    axum::http::Response::builder()
                        .status(200)
                        .body(Body::from("x"))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        let mut tasks = Vec::new();
        for index in 0..MAX_ENTRY_STREAM_IN_FLIGHT {
            let request_id = format!("{index:032x}");
            let (sink, _frames) = collecting_sink();
            let call = EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(&assertion, "events.stream", "/stream-test", &request_id),
            );
            tasks.push(tokio::spawn(stream_handler(caller_id(), call, sink)));
        }
        // All sixteen are inside the router, holding permits.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while entered.load(Ordering::SeqCst) < MAX_ENTRY_STREAM_IN_FLIGHT {
            assert!(
                tokio::time::Instant::now() < deadline,
                "sixteen streams entered"
            );
            tokio::task::yield_now().await;
        }
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "99999999999999999999999999999999",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(
            refused,
            Some(EntryReply::refused("too_many_in_flight")),
            "the seventeenth stream is refused at the shared cap"
        );
        assert!(
            frames.lock().unwrap().is_empty(),
            "zero frames for the refused stream"
        );
        barrier.wait().await;
        for task in tasks {
            let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
                .await
                .expect("opens complete")
                .expect("open tasks join");
            assert_eq!(outcome, None);
        }
        assert_eq!(entered.load(Ordering::SeqCst), MAX_ENTRY_STREAM_IN_FLIGHT);
    }

    #[tokio::test]
    async fn sink_closed_mid_stream_stops_and_drops_inner() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let dropped = Arc::new(AtomicBool::new(false));
        let (gate_tx, gate_rx) =
            tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(2);
        let slot = Arc::new(std::sync::Mutex::new(Some(gate_rx)));
        let dropped_h = Arc::clone(&dropped);
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                let dropped_h = Arc::clone(&dropped_h);
                async move {
                    let rx = slot.lock().unwrap().take().expect("one gated call");
                    struct State {
                        first: Option<Result<axum::body::Bytes, std::io::Error>>,
                        rx: tokio::sync::mpsc::Receiver<Result<axum::body::Bytes, std::io::Error>>,
                        _flag: DropFlag,
                    }
                    let state = State {
                        first: Some(Ok(axum::body::Bytes::from_static(b"one"))),
                        rx,
                        _flag: DropFlag(dropped_h),
                    };
                    let stream = futures_util::stream::unfold(state, |mut state| async move {
                        if let Some(item) = state.first.take() {
                            Some((item, state))
                        } else {
                            state.rx.recv().await.map(|item| (item, state))
                        }
                    });
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        // Scripted sink: the second send reports the sink dead (I1).
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_h = Arc::clone(&attempts);
        let sink: EntryStreamSink = Arc::new(move |frame| {
            let attempts_h = Arc::clone(&attempts_h);
            Box::pin(async move {
                let _ = frame;
                attempts_h.fetch_add(1, Ordering::SeqCst) == 0
            })
        });
        let task = tokio::spawn(stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                ),
            ),
            sink,
        ));
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while attempts.load(Ordering::SeqCst) < 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the first chunk was sent"
            );
            tokio::task::yield_now().await;
        }
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"two")))
            .await
            .unwrap();
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("the stream stops when the sink dies, without draining the tail")
            .expect("the stream task joins");
        assert_eq!(outcome, None);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "one delivered chunk, one refused send, no terminal retry storm"
        );
        assert!(
            dropped.load(Ordering::SeqCst),
            "the inner stream was dropped"
        );
    }

    #[tokio::test]
    async fn stream_cursor_registered_passthrough() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"x"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let mut body = stream_body(
            &assertion,
            "events.stream",
            "/stream-test",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
        body.as_object_mut()
            .unwrap()
            .insert("cursor".to_owned(), json!(42));
        assert_eq!(
            stream_cursor(&body),
            Some(42),
            "the validated cursor passes through"
        );
        let (sink, frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_STREAM_REQUEST, body),
            sink,
        )
        .await;
        assert_eq!(
            opened, None,
            "a cursor stream opens; ?from= mapping stays N8"
        );
        {
            let frames = frames.lock().unwrap();
            assert_eq!(frames.len(), 2);
            assert_stream_frame_discipline(&frames);
        }
        // A cursor of the wrong type is refused by the frame-shape layer, zero frames.
        let mut bad = stream_body(
            &assertion,
            "events.stream",
            "/stream-test",
            "cccccccccccccccccccccccccccccccc",
        );
        bad.as_object_mut()
            .unwrap()
            .insert("cursor".to_owned(), json!("42"));
        assert_eq!(stream_cursor(&bad), None);
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_STREAM_REQUEST, bad),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        assert!(frames.lock().unwrap().is_empty());
    }

    // --- S2: the `/ops/frames` stream half reads the frame hub ---

    /// One `stream.request` body for the WS-only frames route, with its `?target=` query.
    fn frames_body(assertion: &str, query: Option<&str>, request_id: &str) -> Value {
        let mut body = stream_body(assertion, "ops.frames", "/ops/frames", request_id);
        body["query"] = match query {
            Some(query) => json!(query),
            None => Value::Null,
        };
        body
    }

    /// The JSON one stream chunk carried, decoded from its base64 body.
    fn chunk_json(frame: &EntryStreamFrame) -> Value {
        let bytes = crate::captures::decode_base64(
            frame.body_b64.as_deref().expect("a chunk carries a body"),
        )
        .expect("the chunk body is base64");
        serde_json::from_slice(&bytes).expect("the chunk body is JSON")
    }

    #[tokio::test]
    async fn frames_stream_relays_hub_messages_and_ends_after_e6() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let task = tokio::spawn(stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "77777777777777777777777777777777",
                ),
            ),
            sink,
        ));
        // The handler takes its subscription asynchronously: a broadcast with no receiver
        // drops a message, so a publish waits for the viewer count it creates.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while registry.counts().viewers != 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the frame subscription is taken"
            );
            tokio::task::yield_now().await;
        }
        registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        registry.publish_test("t1", json!({ "gap": { "reason": "relay_rejected" } }));
        registry.publish_test(
            "t1",
            json!({
                "empty_state": { "code": "E6-no-managed-chrome", "key": "E6" },
                "transport": "none",
                "label": "no managed Chrome pack",
            }),
        );
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("E6 ends the stream")
            .expect("the stream task joins");
        assert_eq!(outcome, None, "an opened stream sends no unary reply");
        let frames = frames.lock().unwrap();
        assert_stream_frame_discipline(&frames);
        assert_eq!(
            frames.len(),
            4,
            "two hub messages, E6 and one end: {frames:?}"
        );
        assert_eq!(chunk_json(&frames[0])["frame"]["frame_id"], "dev:1:7");
        assert_eq!(chunk_json(&frames[1])["gap"]["reason"], "relay_rejected");
        assert_eq!(
            chunk_json(&frames[2])["empty_state"]["key"],
            "E6",
            "E6 is relayed verbatim"
        );
        assert_eq!(frames[3].kind, StreamKind::End);
        assert_eq!(
            registry.counts().viewers,
            0,
            "the subscription is released with the body"
        );
    }

    #[tokio::test]
    async fn frames_stream_refuses_when_the_hub_is_full() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let held = registry.fill_test_viewers(&app, "t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "88888888888888888888888888888888",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("viewer_limit")));
        assert!(
            frames.lock().unwrap().is_empty(),
            "a refused stream sends no frames"
        );
        drop(held);
    }

    #[tokio::test]
    async fn frames_stream_without_a_resolvable_target_keeps_the_route_answer() {
        let (console, _dir) = console();
        let app = console.app();
        // No target named and no fixed target configured: the WS door would be list-only, and
        // the stream half has no hub to read, so the caller keeps the route's ordinary answer.
        assert!(
            frames_stream(&app, &json!({ "query": null }), caller_id().as_str())
                .await
                .is_none()
        );
        // An invalid target is refused by that same route answer, not turned into a hub read.
        assert!(frames_stream(
            &app,
            &json!({ "query": "target=a/b" }),
            caller_id().as_str()
        )
        .await
        .is_none());
    }
}
