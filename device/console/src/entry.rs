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
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_protocol::principal::{AssertionEnvelope, Audience, Policy, ProofEnvelope, Role};
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, EntryStreamFrame, EntryStreamUp, ResolveRequest,
    ResolveRequestV1, ServiceName, ServiceRef, UriScheme, ENTRY_OP_EXCHANGE, ENTRY_OP_HTTP_REQUEST,
    ENTRY_OP_REFRESH, ENTRY_OP_ROUTE_GRANT,
};
use tower::ServiceExt as _;

use crate::http::AppState;
use crate::router::{
    issue_route_for_configured, route, GrantRefusal, ResolveDevice, ResolveScope, RouteDecision,
    RouteInput, TargetGrantInput, PEER_ROUTE_TTL_MS,
};
use crate::workspace::{PrincipalId, Role as ConsoleRole};
use crate::{auth, hex};

mod bootstrap;

use bootstrap::{exchange, refresh};

mod http_dispatch;

use http_dispatch::{audit_http_dispatch, http_request};

mod route_grant;

use route_grant::route_grant;

mod verify;

pub(crate) use verify::{verify_assertion, verify_credential};

mod stream;

use stream::stream_request;
pub(crate) use stream::{stream_cursor, stream_up_receive};

#[cfg(test)]
mod tests_http;

#[cfg(test)]
mod tests_stream;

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

#[cfg(test)]
mod tests {
    use super::stream::frames_stream;
    use super::*;
    use crate::config::{Config, OpsPolicy};
    use crate::http::Console;
    use summrise_protocol::StreamKind;

    pub(crate) const NOW: u64 = 1_700_000_000_000;

    /// A unique directory under the system temp directory, removed on drop.
    pub(crate) struct TempDir(std::path::PathBuf);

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
    pub(crate) fn console() -> (Console, TempDir) {
        console_inner(None, false)
    }

    /// [`console`] with a mesh broker configured, for the route arm's candidate lookup.
    pub(crate) fn console_with_broker(broker: &str) -> (Console, TempDir) {
        console_inner(Some(broker.to_owned()), false)
    }

    /// [`console_with_broker`] with an epoch subkey configured: the route arm mints with it.
    pub(crate) fn console_with_subkey_and_broker(broker: &str) -> (Console, TempDir) {
        console_inner(Some(broker.to_owned()), true)
    }

    /// The epoch subkey `console_with_subkey` configures: its private seed.
    pub(crate) const SUBKEY_SEED: [u8; 32] = [0x45; 32];

    fn console_inner(mesh_broker: Option<String>, with_subkey: bool) -> (Console, TempDir) {
        let dir = TempDir::new("entry");
        let token = dir.path().join("operator.token");
        let key = dir.path().join("grant.key");
        std::fs::write(&token, "11".repeat(32)).unwrap();
        std::fs::write(&key, "22".repeat(32)).unwrap();
        // A new workspace opens at epoch 1, so the configured certificate names epoch 1: the
        // console chain-checks it here, at load, exactly as a deployment would.
        let subkey = if with_subkey {
            let key_file = dir.path().join("subkey.key");
            let certificate_file = dir.path().join("subkey.json");
            std::fs::write(&key_file, "45".repeat(32)).unwrap();
            let certificate = summrise_protocol::sign_subkey(
                &ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]),
                1,
                &ed25519_dalek::SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
                NOW,
            );
            std::fs::write(
                &certificate_file,
                serde_json::to_vec(&certificate).expect("the certificate is JSON"),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            Some(crate::SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch: 0,
            })
        } else {
            None
        };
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
            subkey,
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
    pub(crate) fn holder() -> String {
        crate::hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x33; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    /// The channel caller every entry test presents: a fixed 64-hex device id. The exchange
    /// arm never reads it; the route arm signs it as `caller`, byte for byte.
    pub(crate) fn caller_id() -> String {
        "55".repeat(32)
    }

    pub(crate) fn exchange_body(holder: &str, token: &str) -> Value {
        json!({ "holder": holder, "credential": { "token": token } })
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

    /// One inner `entry.request.v1` body with the request line spelled out.
    pub(crate) fn http_call(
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
    pub(crate) async fn minted_assertion(handler: &EntryHandler) -> String {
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

    pub(crate) fn stream_body(assertion: &str, route: &str, path: &str, request_id: &str) -> Value {
        http_call(assertion, "GET", route, path, None, request_id)
    }

    pub(crate) fn collecting_sink() -> (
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

    pub(crate) fn stream_handlers(
        router: Router,
        app: &AppState,
    ) -> (EntryStreamHandler, EntryStreamUpHandler) {
        let built = build_handlers(router, Arc::clone(app), true, false);
        (built.stream, built.stream_up)
    }

    /// The frame discipline a stream sink observes, asserted from the frames alone: every sent
    /// frame is one the protocol's own `validate()` accepts, `seq` is dense from 0, and exactly
    /// one terminal frame (`end` or `error`) closes the stream as its last frame - an `error`
    /// terminal is never followed by an `end`.
    pub(crate) fn assert_stream_frame_discipline(frames: &[EntryStreamFrame]) {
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
