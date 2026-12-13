//! `GET /ops/frames` — M1-T4's capability-gated WebSocket relay for the frame plane.
//!
//! The route is already registered by M0-T4 (`http.rs` is never reopened): it delegates here. The
//! frame plane is separate from the event plane so high-rate pixels cannot starve approvals
//! (backend §3). Every decision is checked against the `/ops` capability namespace and audited by
//! the M0-T4 middleware before this handler runs; the pure [`gate`] check is repeated here as a
//! second line of defence and is what the tests exercise directly.
//!
//! M1-T1 only built the subscriber side; this module now also owns the upstream feed: the console
//! dials the device's `ws://…/ops/frames` (capability token on the handshake), validates every
//! incoming message against the v1 contract and publishes it into one bounded hub. The relay never
//! diagnoses its own control echo as a device frame — that was the observed
//! `relay_rejected/frame_malformed`.
//!
//! Wire contract (master §6 / backend §11) is a JSON text frame:
//! `{"frame":{frame_id,ts,seq,keyframe,gen,w,h,codec,bytes,data},"transport",...,"label",...}`
//! with optional explicit `gap` and `degraded.reason`. Client → relay: `{keyframe:true}` /
//! `{pause:true|false}` / `{target:"id"}`. A missing managed pack arrives as `empty_state:E6`.
//! No frame bytes ever ride the event channel, and a redacted viewer gets a blanked frame.

#![allow(dead_code)] // The upstream device feed is attached by the M1 wiring, not by this module.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use axum::extract::ws::{close_code, CloseFrame, Message};
use axum::extract::{Extension, Query, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

use super::super::AppState;
use super::capability::{self, Refusal};
use super::{not_implemented, Viewer};

pub(crate) mod wire;

use wire::bounded_upstream;
/// The wire-validation cluster, re-exported so existing `frames::` call sites are unchanged.
pub(crate) use wire::{
    authorize_control, classify, gate, malformed_gap, normalize, parse_control, relay_message,
    Control, FrameRejection, WireKind,
};

pub(crate) mod upstream;

pub(crate) mod hub;

use upstream::resolve_panel_target;
/// The upstream feed configuration cluster, re-exported so `frames::` paths are unchanged.
pub(crate) use upstream::{
    feed_for, feed_refusal, Credential, FeedConfig, FeedError, FrameFeedSettings, FrameParams,
    GrantSigning, CONSOLE_GRANT_HEADER, DEVICE_TOKEN_HEADER,
};

/// The registry/feed hub cluster, re-exported so `frames::` paths are unchanged.
#[allow(unused_imports)]
pub(crate) use hub::{
    BindRefusal, Feed, FeedCounts, FeedRegistry, FeedSubscription, TargetError, TargetView,
    UpstreamControl,
};

/// Mirror of the device's encoded-frame ceiling. Both sides enforce it; the relay never trusts a
/// sender to have applied its own bound.
pub(crate) const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// A frame's `data` is base64 of the encoded bytes, so the largest legal string is 4/3 the ceiling,
/// rounded up. Bounding the string (not only the reported `bytes`) is what makes the budget real: a
/// sender that under-reports `bytes` must not be able to put an unbounded payload in the hub.
pub(crate) const FRAME_DATA_CEILING_BYTES: usize = ENCODED_FRAME_CEILING_BYTES.div_ceil(3) * 4;
/// Room for the frame envelope (ids, geometry, codec, transport, label) around `data`.
const FRAME_ENVELOPE_HEADROOM_BYTES: usize = 64 * 1024;
/// The largest message the hub may ever hold. `gap` and `empty_state` are relayed without
/// `normalize`, so the upstream text itself is checked against this before it is parsed.
pub(crate) const MESSAGE_CEILING_BYTES: usize =
    FRAME_DATA_CEILING_BYTES + FRAME_ENVELOPE_HEADROOM_BYTES;
/// One feed's frame queue budget. A slow viewer lags only its own receiver; the feed keeps
/// publishing to the others.
pub(crate) const FEED_BYTE_BUDGET: usize = 16 * 1024 * 1024;
/// One feed's queue, sized by bytes rather than messages: the worst case is bounded at compile
/// time from the largest admitted message, and a full ring drops the oldest message for a slow
/// receiver (`relay_lag`), never for the feed.
pub(crate) const FEED_QUEUE_SLOTS: usize = FEED_BYTE_BUDGET / MESSAGE_CEILING_BYTES;
/// At most this many device screencasts (one feed each) are relayed at once.
pub(crate) const MAX_FEEDS: usize = 4;
/// At most this many viewers share one feed.
pub(crate) const MAX_VIEWERS_PER_FEED: usize = 8;
/// At most this many viewer sockets hold a subscription.
pub(crate) const MAX_VIEWERS_TOTAL: usize = 16;
/// How long a device target list is reused. The list is live state, so it is short; it is also the
/// rate limit for device calls, because every viewer asks through this one cache.
pub(crate) const TARGET_LIST_TTL: Duration = Duration::from_secs(2);
/// One device target-list read is bounded: a hung panel route must not hold a viewer socket.
const TARGET_LIST_TIMEOUT: Duration = Duration::from_secs(2);
/// Bound the message a target list can become.
pub(crate) const MAX_TARGETS_LISTED: usize = 64;
/// Bound on one target-list response body. The device's list is a handful of entries, so a body
/// past this is not a list worth parsing: the read is cut instead of buffered without limit.
pub(crate) const MAX_TARGET_LIST_BYTES: usize = 256 * 1024;
/// Bound on one cached target title or url. They are live page state shown as a label, not a
/// channel for an arbitrary string, so the cache holds a bounded prefix.
pub(crate) const MAX_TARGET_FIELD_CHARS: usize = 512;
/// A target switch can start a new cast on the device, so one viewer connection may switch at
/// most this often. A refused switch changes nothing: the binding and its stream stay as they
/// were.
pub(crate) const SWITCH_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// Retry backoff for a dropped device stream: 1, 2, 4, 8, 16, 30 s, then 30 s.
const RETRY_DELAYS_MS: [u64; 6] = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000];
// A slot must hold one message, and raising a limit must not silently raise the worst-case memory.
const _: () = assert!(FEED_QUEUE_SLOTS >= 1);
const _: () = assert!(MAX_FEEDS * FEED_QUEUE_SLOTS * MESSAGE_CEILING_BYTES <= 64 * 1024 * 1024);
/// One pending keyframe per feed is the whole policy: a second request while one is pending is
/// coalesced onto it, because the pending keyframe already satisfies it.
const UPSTREAM_CONTROL_SLOTS: usize = 1;
pub(crate) const FRAMES_PATH: &str = "/ops/frames";
const PROTOCOL: &str = "ops.frames.v1";

/// The E6 empty state relayed verbatim from the device. The UI swaps the viewport for an install
/// hint; there is no button that can be pressed to no effect.
pub(crate) fn e6_message() -> Value {
    json!({
        "empty_state": {
            "code": "E6-no-managed-chrome",
            "key": "E6",
            "detail": "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
            "remedy": "How to install",
        },
        "transport": "none",
        "label": "no managed Chrome pack",
    })
}

impl super::super::Inner {
    /// The frame relay registry, for the entry stream half: `ops_frames` is this module's own
    /// field of `Inner`, and the entry dispatch (outside the `http` module tree) cannot name it.
    pub(crate) fn ops_frames_registry(&self) -> &Arc<FeedRegistry> {
        &self.ops_frames
    }

    /// The entry door's upstream receive arm (C3-6 N2 half-gate, ruling C2): a registered
    /// stream's `{keyframe}` asks that target's feed once through
    /// [`FeedRegistry::request_keyframe_for`]; `{pause}`/`{target}` register with zero
    /// forwarding - no hub state is invented here, and an unregistered stream forwards nothing.
    /// The arm lives on `Inner` here because `ops_frames` is this module's own field; the entry
    /// dispatch installs it whole.
    pub(crate) fn entry_stream_up_handler(&self) -> crate::entry::EntryStreamUpHandler {
        let registry = Arc::clone(&self.ops_frames);
        Arc::new(move |key, up| {
            let forward =
                |feed: &crate::entry::FeedKey| registry.request_keyframe_for(feed.target());
            crate::entry::stream_up_receive(key, up, &forward);
        })
    }
}

/// Why a requested target was refused before any device work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetRefusal {
    /// Not `^[A-Za-z0-9._-]{1,128}$`.
    Invalid,
    /// The configured upstream names one target and this is a different one.
    Fixed,
}

/// Why a viewer could not take a subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubscribeError {
    Target(TargetRefusal),
    Config(FeedError),
    FeedLimit,
    ViewerLimit,
}

impl SubscribeError {
    /// The WS error code this refusal is sent as.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Target(TargetRefusal::Invalid) => "target_invalid",
            Self::Target(TargetRefusal::Fixed) => "target_fixed",
            Self::Config(error) => error.code(),
            Self::FeedLimit => "feed_limit",
            Self::ViewerLimit => "viewer_limit",
        }
    }
}

/// The target alphabet: it excludes every URI delimiter (`/ ? # & = @ :` and space), so a target
/// can only ever be one query value appended to the configured base.
pub(crate) fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 128
        && target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The device URL for one target: the configured base is kept verbatim (scheme, authority, path and
/// every other query pair); only a `target` pair is replaced. A target never contributes a host or
/// a path.
pub(crate) fn target_url(base: &str, target: &str) -> Result<String, TargetRefusal> {
    if !valid_target(target) {
        return Err(TargetRefusal::Invalid);
    }
    let uri: axum::http::Uri = base.parse().map_err(|_| TargetRefusal::Invalid)?;
    let (scheme, authority) = match (uri.scheme(), uri.authority()) {
        (Some(scheme), Some(authority)) => (scheme.clone(), authority.clone()),
        _ => return Err(TargetRefusal::Invalid),
    };
    let mut query: Vec<String> = uri
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| pair.split('=').next() != Some("target"))
        .map(str::to_owned)
        .collect();
    query.push(format!("target={target}"));
    let path_and_query: axum::http::uri::PathAndQuery =
        format!("{}?{}", uri.path(), query.join("&"))
            .parse()
            .map_err(|_| TargetRefusal::Invalid)?;
    axum::http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query(path_and_query)
        .build()
        .map(|uri| uri.to_string())
        .map_err(|_| TargetRefusal::Invalid)
}

/// The device HTTP origin for the target list: the configured upstream's scheme (`ws` -> `http`,
/// `wss` -> `https`) and authority, with the panel route's fixed path. Nothing from a request
/// contributes to it, and the upstream's own path and query are dropped: the list is not the
/// frames route.
pub(crate) fn http_base(upstream: &str) -> Option<axum::http::Uri> {
    let uri: axum::http::Uri = upstream.parse().ok()?;
    let scheme = match uri.scheme_str()? {
        "ws" => "http",
        "wss" => "https",
        _ => return None,
    };
    let authority = uri.authority()?.clone();
    axum::http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query("/api/panel/browser")
        .build()
        .ok()
}

/// How one device-feed attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedSignal {
    /// The stream ended. `connected` says the handshake succeeded during this attempt, which is
    /// what resets the backoff and starts a new outage.
    Closed { connected: bool },
    /// E6: the device has no managed pack. Forwarded once, never retried.
    Terminal,
}

/// Retry backoff after a dropped device stream: 1, 2, 4, 8, 16, 30 s and then 30 s.
fn retry_delay(attempt: u32) -> std::time::Duration {
    let index = (attempt as usize).min(RETRY_DELAYS_MS.len() - 1);
    std::time::Duration::from_millis(RETRY_DELAYS_MS[index])
}

/// One target's device feed task: dial, publish, and on a dropped stream publish one explicit gap
/// per outage and retry with a capped backoff, so viewers get a gap rather than silence. E6 is
/// terminal. It ends when the last viewer's drop aborts it.
fn spawn_device_feed(
    feed: Arc<Feed>,
    config: FeedConfig,
    mut control: mpsc::Receiver<UpstreamControl>,
    registry: Weak<FeedRegistry>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut attempt = 0u32;
        let mut reported = false;
        loop {
            // The same receiver is reused across retries, so a queued keyframe survives a
            // reconnect instead of dying with the old socket.
            let detail = match device_feed(&config, &feed, &mut control).await {
                Ok(FeedSignal::Terminal) => {
                    // The E6 was published before this return, and the entry must not outlive the
                    // task: retire it now, while old viewers finish closing on their own.
                    if let Some(registry) = registry.upgrade() {
                        registry.retire(&feed);
                    }
                    return;
                }
                Ok(FeedSignal::Closed { connected }) => {
                    if connected {
                        attempt = 0;
                        reported = false;
                    }
                    "upstream_unreachable"
                }
                Err(error) => error.code(),
            };
            // One gap per outage: the first failure, or the first after a live connection. A
            // retry inside the same outage stays silent.
            if !reported {
                feed.publish(json!({
                    "gap": { "reason": "relay_rejected", "detail": detail }
                }));
                reported = true;
            }
            tokio::time::sleep(retry_delay(attempt)).await;
            attempt = attempt.saturating_add(1);
        }
    })
}

/// Dial the device frame stream and publish every valid v1 message to `hub`. Bounded by the hub's
/// byte-sized channel; a slow viewer gets `relay_lag` rather than stalling this loop (backend §6).
pub(crate) async fn device_feed(
    config: &FeedConfig,
    feed: &Feed,
    control: &mut mpsc::Receiver<UpstreamControl>,
) -> Result<FeedSignal, FeedError> {
    let publish = |message: Value| feed.publish(message);
    // `into_client_request` mints the Sec-WebSocket-Key/Version a bare `Request::builder` would
    // omit; the device's axum upgrade rejects a client that leaves them out.
    let mut request = config
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| FeedError::Handshake)?;
    request
        .headers_mut()
        .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
    match &config.credential {
        Credential::PanelToken(token) => {
            request.headers_mut().insert(
                DEVICE_TOKEN_HEADER,
                token.parse().map_err(|_| FeedError::Handshake)?,
            );
            // The device's `/ops/frames` uses the same loopback panel-token gate as its other reads;
            // the console's capability token is that boot's panel token, never a new store (§5).
            request.headers_mut().insert(
                "x-summrise-panel",
                token.parse().map_err(|_| FeedError::Handshake)?,
            );
        }
        Credential::ConsoleGrant(signer) => {
            // One fresh envelope per attempt: the device admits a nonce once, so a reconnect must
            // sign again rather than replay the envelope that just closed.
            let envelope = signer.fresh().map_err(|_| FeedError::Signing)?;
            let text = serde_json::to_string(&envelope).map_err(|_| FeedError::Signing)?;
            request.headers_mut().insert(
                CONSOLE_GRANT_HEADER,
                text.parse().map_err(|_| FeedError::Signing)?,
            );
        }
    }
    let (socket, _) = connect_async(request).await.map_err(|error| match error {
        // A 403 is the device saying "this credential is not acceptable": report it as a
        // credential failure, not as an unreachable upstream.
        tokio_tungstenite::tungstenite::Error::Http(response)
            if response.status().as_u16() == StatusCode::FORBIDDEN.as_u16() =>
        {
            FeedError::Refused
        }
        _ => FeedError::Handshake,
    })?;
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            message = stream.next() => {
                let Some(message) = message else { break };
                let text = match message {
                    Ok(UpstreamMessage::Text(text)) => text,
                    Ok(_) => continue,
                    Err(_) => break,
                };
                let value = match bounded_upstream(text.as_str()) {
                    Ok(value) => value,
                    Err(rejection) => {
                        publish(malformed_gap(&rejection));
                        continue;
                    }
                };
                match classify(&value) {
                    // A control echo is not a frame. Dropping it here is the malformed-gap fix.
                    WireKind::Control => continue,
                    WireKind::Gap => {
                        publish(value);
                    }
                    WireKind::EmptyState => {
                        // E6 is terminal: mark it BEFORE publishing, so a viewer that subscribes
                        // concurrently either receives this E6 or is rebound to a fresh feed -
                        // never joins this one after the only message it will ever send.
                        feed.terminal.store(true, Ordering::SeqCst);
                        publish(value);
                        return Ok(FeedSignal::Terminal);
                    }
                    WireKind::Frame => match normalize(&value) {
                        Ok(frame) => {
                            publish(frame);
                        }
                        Err(rejection) => {
                            publish(malformed_gap(&rejection));
                        }
                    },
                    WireKind::Malformed(key) => {
                        publish(malformed_gap(&FrameRejection::Malformed(key)));
                    }
                }

            }
            // A queued viewer request goes out on the same socket. A failed write ends this
            // attempt, so the retry loop publishes `upstream_unreachable` like any dropped stream.
            request = control.recv() => {
                let Some(request) = request else { break };
                if sink.send(request.message()).await.is_err() {
                    return Err(FeedError::Handshake);
                }
            }
        }
    }
    Ok(FeedSignal::Closed { connected: true })
}

/// The registered GET route. A plain GET keeps the M0 `not_implemented` answer (the frame channel is
/// WebSocket-only); an upgrade enters the bounded, capability-gated relay.
pub(crate) async fn handle(
    State(app): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Query(params): Query<FrameParams>,
    headers: axum::http::HeaderMap,
    upgrade: Option<WebSocketUpgrade>,
) -> Response {
    let has_bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("Bearer ") && value.len() > 7);
    if let Err(refusal) = gate(&viewer, app.ops.mode, FRAMES_PATH) {
        return refusal.into_response();
    }
    if capability::authorize(&viewer, FRAMES_PATH, app.ops.mode, has_bearer).is_err() {
        return Refusal::NoView.into_response();
    }
    // The mode is a pre-upgrade decision: only `live` is served here, and an absent mode is the
    // default. `""` is refused, the same rule the device applies (device/device/src/http.rs).
    if let Some(mode) = params.mode.as_deref() {
        if mode != "live" {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unsupported_mode", "mode": mode })),
            )
                .into_response();
        }
    }
    if let Some(codec) = params.codec.as_deref() {
        if !matches!(codec, "h264" | "jpeg") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unsupported_codec", "codec": codec })),
            )
                .into_response();
        }
    }

    // The requested target is a pre-upgrade decision too: the alphabet is checked here, and a
    // fixed upstream refuses a different target with 409 before any viewer socket opens.
    let registry = app.ops_frames.clone();
    match registry.validate_request(params.target.as_deref()) {
        Ok(_) => {}
        Err(TargetRefusal::Invalid) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "target_invalid" })),
            )
                .into_response()
        }
        Err(TargetRefusal::Fixed) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "target_fixed" })),
            )
                .into_response()
        }
    }

    // A plain GET keeps M0's explicit `not_implemented` answer even when the upgrade is absent;
    // only a WebSocket subscriber needs an upstream feed and its device credential.
    // A configured device is resolved once, through this workspace's registry: the panel's own
    // route and loopback gate are untouched, and no second authz pass or call record is added.
    if let Err(error) = resolve_panel_target(&app) {
        return error.into_response();
    }
    let Some(upgrade) = upgrade else {
        return not_implemented(FRAMES_PATH);
    };
    // The upstream and its credential are startup facts. A request that names either is refused
    // before a viewer socket opens: a viewer must never appear live on a feed it chose.
    let signing = GrantSigning {
        key: Arc::new(app.grant_key.clone()),
        now: app.now.clone(),
        epoch: {
            let app = app.clone();
            Arc::new(move || app.workspace().grant_epoch)
        },
    };
    if let Err(error) = feed_for(app.ops_frames.settings(), &params, &headers, &signing) {
        return feed_refusal(error);
    }

    // One device screencast per target: the registry fans each upstream feed out to its viewers
    // and owns every feed's lifecycle.
    upgrade
        .protocols([PROTOCOL])
        .on_upgrade(move |socket| serve_viewer_socket(socket, viewer, params, registry, signing))
}

/// Per-viewer socket loop. Split out of the handler so the whole device-feed → hub → WS-client path
/// is unit-testable without constructing the console's full `AppState`.
pub(crate) async fn serve_viewer_socket(
    mut socket: axum::extract::ws::WebSocket,
    viewer: Viewer,
    params: FrameParams,
    registry: Arc<FeedRegistry>,
    signing: GrantSigning,
) {
    // Revalidate: the handler already refused an invalid target before the upgrade, but a direct
    // caller gets the same explicit refusal instead of a silent close.
    let requested = match registry.validate_request(params.target.as_deref()) {
        Ok(target) => target,
        Err(refusal) => {
            let code = match refusal {
                TargetRefusal::Invalid => "target_invalid",
                TargetRefusal::Fixed => "target_fixed",
            };
            let _ = socket
                .send(Message::Text(json!({ "error": code }).to_string()))
                .await;
            return;
        }
    };
    let mut subscription = match requested {
        None => None,
        Some(target) => {
            // A viewer-chosen target must be on the device's machine-scope list before any feed
            // dials it: the console is the enforcement point, because the device's cast route
            // checks no ownership. A fixed upstream is exempt (configuration, not a choice).
            if let Err(refusal) = registry.bind_allowed(&target).await {
                let _ = socket
                    .send(Message::Text(
                        json!({ "error": refusal.code() }).to_string(),
                    ))
                    .await;
                return;
            }
            match registry.subscribe(&target, &signing) {
                Ok(subscription) => Some(subscription),
                Err(error) => {
                    if matches!(
                        error,
                        SubscribeError::FeedLimit | SubscribeError::ViewerLimit
                    ) {
                        // A limit is a policy close, not a retryable upstream failure.
                        let _ = socket
                            .send(Message::Text(json!({ "error": error.code() }).to_string()))
                            .await;
                        let frame = CloseFrame {
                            code: close_code::POLICY,
                            reason: error.code().into(),
                        };
                        let _ = socket.send(Message::Close(Some(frame))).await;
                    } else {
                        let gap = json!({
                            "gap": { "reason": "relay_rejected", "detail": error.code() }
                        });
                        let _ = socket.send(Message::Text(gap.to_string())).await;
                    }
                    return;
                }
            }
        }
    };
    let viewer_id = viewer.id.clone();
    let mut bound_target = subscription.as_ref().map(|s| s.feed().target().to_owned());
    let mut generation = subscription.as_ref().map(FeedSubscription::generation);
    let mut feed = subscription.as_ref().map(|s| s.feed().clone());
    let hello = json!({
        "hello": {
            "route": FRAMES_PATH,
            "viewer": viewer_id,
            "redacted": viewer.redacted(),
            "queued": FEED_QUEUE_SLOTS,
            "target": bound_target,
            "gen": generation,
            "protocol": PROTOCOL,
        }
    });
    if socket.send(Message::Text(hello.to_string())).await.is_err() {
        return;
    }
    let mut paused = false;
    // Per connection, not per feed: the device cast a switch may start belongs to this viewer.
    let mut last_switch: Option<Instant> = None;
    loop {
        tokio::select! {
            next = recv_next(&mut subscription) => match next {
                Ok(value) => {
                    if value.get("empty_state").is_some() {
                        if socket.send(Message::Text(value.to_string())).await.is_err() {
                            break;
                        }
                        break; // E6: hand the UI the empty state, then close cleanly.
                    }
                    if paused {
                        continue;
                    }
                    match relay_message(&viewer, &value) {
                        Ok(Some(frame)) => {
                            if socket.send(Message::Text(frame.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) => {} // a control echo is not a frame: neither relay nor gap.
                        Err(rejection) => {
                            if socket
                                .send(Message::Text(malformed_gap(&rejection).to_string()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    let gap = json!({
                        "gap": { "count": count, "reason": "relay_lag" }
                    });
                    if socket.send(Message::Text(gap.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            client = socket.recv() => match client {
                Some(Ok(Message::Text(text))) => {
                    let value = serde_json::from_str::<Value>(text.as_str()).unwrap_or(Value::Null);
                    let Some(control) = parse_control(&value) else { continue };
                    // Duplex actions are checked again at use time, not only at subscribe (§5).
                    if let Err(refusal) = authorize_control(&viewer, &control) {
                        let refusal = json!({
                            "error": refusal.code(),
                            "required": Viewer::TAKEOVER,
                        });
                        if socket.send(Message::Text(refusal.to_string())).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    // The ack reports what actually happened: a keyframe is only applied if the
                    // feed queued it (never a hub publish - that made the relay read its own ack
                    // as a malformed device frame), and a target moves only when the connection
                    // really rebinds.
                    let ack = match control {
                        Control::Pause(value) => {
                            paused = value;
                            json!({ "control": "pause", "applied": true })
                        }
                        Control::ListTargets => match registry.list_targets().await {
                            Ok(targets) => {
                                let available: Vec<Value> = targets
                                    .iter()
                                    .map(|target| target.to_json(viewer.redacted()))
                                    .collect();
                                json!({
                                    "targets": {
                                        "available": available,
                                        "current": bound_target,
                                    }
                                })
                            }
                            Err(error) => json!({ "targets": { "error": error.code() } }),
                        },
                        Control::Keyframe => match &feed {
                            Some(feed) => json!({
                                "control": "keyframe",
                                "applied": feed.request_keyframe(),
                            }),
                            None => json!({
                                "control": "keyframe",
                                "applied": false,
                                "reason": "unbound",
                            }),
                        },
                        Control::Target(target) => {
                            // In-band switch: the connection's binding moves; the old feed stays
                            // for its other viewers. Takeover was checked above. A viewer-chosen
                            // target must be on the device's list before it dials; a fixed
                            // upstream is configuration, not a choice.
                            if target.is_empty() {
                                json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_invalid",
                                })
                            } else if bound_target.as_deref() == Some(target.as_str()) {
                                json!({
                                    "control": "target",
                                    "applied": true,
                                    "target": target,
                                    "gen": generation,
                                })
                            } else if registry.settings().target().is_some() {
                                json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_fixed",
                                })
                            } else if last_switch
                                .is_some_and(|at| at.elapsed() < SWITCH_MIN_INTERVAL)
                            {
                                let mut ack = json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_switch_rate_limited",
                                    "next": crate::mcp::next_step(
                                        "wait_and_retry",
                                        "a target switch may start a new cast on the device; wait a second and send the same switch again",
                                    ),
                                });
                                ack["next"]["retry_after_ms"] =
                                    json!(SWITCH_MIN_INTERVAL.as_millis() as u64);
                                ack
                            } else {
                                match registry.bind_allowed(&target).await {
                                    Err(refusal) => json!({
                                        "control": "target",
                                        "applied": false,
                                        "reason": refusal.code(),
                                    }),
                                    Ok(()) => match registry.subscribe(&target, &signing) {
                                        Ok(next) => {
                                            let next_gen = next.generation();
                                            // Replace in this same iteration: recv_next reads the
                                            // new receiver from the next one, so no frame of the
                                            // old target can arrive after this ack.
                                            drop(subscription.replace(next));
                                            feed = subscription
                                                .as_ref()
                                                .map(|subscription| subscription.feed().clone());
                                            bound_target = Some(target.clone());
                                            generation = Some(next_gen);
                                            last_switch = Some(Instant::now());
                                            json!({
                                                "control": "target",
                                                "applied": true,
                                                "target": target,
                                                "gen": next_gen,
                                            })
                                        }
                                        Err(error) => json!({
                                            "control": "target",
                                            "applied": false,
                                            "reason": error.code(),
                                        }),
                                    },
                                }
                            }
                        }
                    };
                    if socket.send(Message::Text(ack.to_string())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_)))
                | Some(Ok(Message::Binary(_))) => {}
                Some(Err(_)) => break,
            },
        }
    }
}

/// The next frame for a bound viewer. An unbound (list-only) socket has no feed, so this never
/// resolves and the select stays on the client arm.
async fn recv_next(
    subscription: &mut Option<FeedSubscription>,
) -> Result<Value, broadcast::error::RecvError> {
    match subscription {
        Some(subscription) => subscription.receiver.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Mutex;

    use ed25519_dalek::SigningKey;

    /// An isolated feed hub with no device task: the bounded-queue and E6 shape tests need only the
    /// hub, and a per-test instance is why they no longer serialise against each other.
    pub(super) fn test_feed() -> Arc<Feed> {
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, _rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        Arc::new(Feed {
            target: "t1".to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        })
    }

    pub(super) fn message() -> Value {
        json!({
            "frame": {
                "frame_id": "dev:1:7", "ts": 1_700_000_000_007u64, "seq": 7u64,
                "keyframe": true, "gen": 1u64, "w": 1920u64, "h": 1080u64,
                "codec": "h264", "bytes": 4096u64, "data": "AAAA",
            },
            "transport": "webcodecs-h264",
            "label": "live · WebCodecs H.264",
        })
    }

    /// The signing context tests use: a fixed grant key and a fixed clock. Shared with the
    /// `upstream` tests, whose cluster owns the type this builds.
    pub(super) fn signing() -> GrantSigning {
        GrantSigning {
            key: Arc::new(SigningKey::from_bytes(&[0x22; 32])),
            now: Arc::new(|| 1_700_000_000_000),
            epoch: Arc::new(|| 1),
        }
    }

    fn device_frame(seq: u64, tag: &str) -> Value {
        json!({
            "frame": {
                "frame_id": format!("{tag}:{seq}"), "ts": 1_700_000_000_000u64 + seq,
                "seq": seq, "keyframe": true, "gen": 1u64, "w": 390u64, "h": 844u64,
                "codec": "jpeg", "bytes": 4u64, "data": "QUJD",
            },
            "transport": "ws-jpeg", "label": "live · WS JPEG",
        })
    }

    /// A mock device WS endpoint: counts connections, emits `frames` on each, and records the
    /// close when the console drops the feed.
    #[derive(Default)]
    struct DeviceWitness {
        connections: AtomicUsize,
        closed: AtomicUsize,
        controls: Mutex<Vec<Value>>,
        by_target: Mutex<HashMap<String, usize>>,
        list_requests: AtomicUsize,
        list_tokens: Mutex<Vec<String>>,
    }

    async fn mock_device(
        frames: Vec<Value>,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        mock_device_with_targets(frames, vec!["t1".to_owned()]).await
    }

    /// How the mock device's panel target-list route answers one request.
    #[derive(Clone)]
    enum ListBehavior {
        /// The normal answer: one row per target id.
        Targets(Vec<String>),
        /// The same answer after a delay, so a test can observe the in-flight state.
        SlowTargets(Vec<String>, std::time::Duration),
        /// A non-2xx answer.
        Status(u16),
        /// A raw 200 body.
        Body(String),
    }

    async fn mock_device_with_targets(
        frames: Vec<Value>,
        targets: Vec<String>,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        mock_device_full(frames, ListBehavior::Targets(targets)).await
    }

    async fn mock_device_full(
        frames: Vec<Value>,
        list_behavior: ListBehavior,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::response::IntoResponse;
        use axum::routing::get;
        use axum::Router;

        let witness = Arc::new(DeviceWitness::default());
        let route_witness = witness.clone();
        let list_witness = witness.clone();
        let device = Router::new()
            .route(
                "/ops/frames",
                get(move |upgrade: WebSocketUpgrade, uri: axum::http::Uri| {
                    let witness = route_witness.clone();
                    let frames = frames.clone();
                    async move {
                        let target = uri
                            .query()
                            .unwrap_or_default()
                            .split('&')
                            .find_map(|pair| {
                                let (key, value) = pair.split_once('=')?;
                                (key == "target").then(|| value.to_owned())
                            })
                            .unwrap_or_default();
                        upgrade
                            .protocols([PROTOCOL])
                            .on_upgrade(move |mut socket| async move {
                                witness.connections.fetch_add(1, Ordering::SeqCst);
                                *witness.by_target.lock().unwrap().entry(target).or_default() += 1;
                                for frame in frames {
                                    if socket.send(Message::Text(frame.to_string())).await.is_err()
                                    {
                                        break;
                                    }
                                }
                                // Record viewer control requests forwarded upstream, then hold the
                                // socket until the console closes it: that close is the evidence the
                                // feed task really stopped.
                                while let Some(Ok(message)) = socket.recv().await {
                                    if let Message::Text(text) = message {
                                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                                            witness.controls.lock().unwrap().push(value);
                                        }
                                    }
                                }
                                witness.closed.fetch_add(1, Ordering::SeqCst);
                            })
                    }
                }),
            )
            // The panel read the console proxies: the same loopback listener, a plain JSON list.
            .route(
                "/api/panel/browser",
                get(move |headers: axum::http::HeaderMap| {
                    let witness = list_witness.clone();
                    let behavior = list_behavior.clone();
                    async move {
                        witness.list_requests.fetch_add(1, Ordering::SeqCst);
                        if let Some(token) = headers
                            .get("x-summrise-panel")
                            .and_then(|value| value.to_str().ok())
                        {
                            witness.list_tokens.lock().unwrap().push(token.to_owned());
                        }
                        let targets = match &behavior {
                            ListBehavior::Targets(targets)
                            | ListBehavior::SlowTargets(targets, _) => targets.clone(),
                            _ => Vec::new(),
                        };
                        let available: Vec<Value> = targets
                            .iter()
                            .map(|id| {
                                json!({
                                    "id": id,
                                    "title": format!("Title {id}"),
                                    "url": format!("https://{id}.test/"),
                                    "type": "page",
                                })
                            })
                            .collect();
                        match behavior {
                            ListBehavior::Targets(_) => {
                                axum::Json(json!({ "targets": available })).into_response()
                            }
                            ListBehavior::SlowTargets(_, delay) => {
                                tokio::time::sleep(delay).await;
                                axum::Json(json!({ "targets": available })).into_response()
                            }
                            ListBehavior::Status(status) => (
                                axum::http::StatusCode::from_u16(status).expect("a test status"),
                                "",
                            )
                                .into_response(),
                            ListBehavior::Body(body) => {
                                (axum::http::StatusCode::OK, body).into_response()
                            }
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback mock device");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, device).await;
        });
        (port, witness, server)
    }

    fn registry_for(port: u16) -> Arc<FeedRegistry> {
        FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames")),
            Some("device-token".to_owned()),
            None,
        ))
    }

    async fn wait_for(mut condition: impl FnMut() -> bool, what: &str) {
        for _ in 0..500 {
            if condition() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    type ViewerClient = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// A real viewer WS server around `serve_viewer_socket`, so a control test drives the same
    /// socket loop the console runs without constructing the full `AppState`.
    async fn viewer_client(
        registry: Arc<FeedRegistry>,
        viewer: Viewer,
        params: FrameParams,
    ) -> (ViewerClient, tokio::task::JoinHandle<()>) {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::routing::get;
        use axum::Router;

        let viewer_route = Router::new().route(
            "/ops/frames",
            get(move |upgrade: WebSocketUpgrade| {
                let registry = registry.clone();
                let viewer = viewer.clone();
                let params = params.clone();
                async move {
                    upgrade.protocols([PROTOCOL]).on_upgrade(move |socket| {
                        serve_viewer_socket(socket, viewer, params, registry, signing())
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback viewer socket");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, viewer_route).await;
        });
        let mut request = format!("ws://127.0.0.1:{port}/ops/frames")
            .as_str()
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
        let (client, _) = connect_async(request).await.expect("the viewer upgrades");
        (client, server)
    }

    async fn next_json(client: &mut ViewerClient) -> Value {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .expect("a relayed message within the bound")
            .expect("the viewer stream is open")
            .expect("a viewer message");
        serde_json::from_str(message.into_text().unwrap().as_str()).unwrap()
    }

    async fn next_json_within(
        client: &mut ViewerClient,
        window: std::time::Duration,
    ) -> Option<Value> {
        let message = tokio::time::timeout(window, client.next())
            .await
            .ok()??
            .ok()?;
        serde_json::from_str(message.into_text().unwrap().as_str()).ok()
    }

    #[tokio::test]
    async fn keyframe_requests_coalesce_and_report_a_closed_feed() {
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, mut control_rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        let feed = Arc::new(Feed {
            target: "t1".to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        });
        // One slot: the second request is coalesced onto the pending one, not queued again.
        assert!(feed.request_keyframe());
        assert!(feed.request_keyframe());
        assert_eq!(control_rx.recv().await, Some(UpstreamControl::Keyframe));
        assert!(
            control_rx.try_recv().is_err(),
            "exactly one keyframe was queued"
        );
        drop(control_rx);
        assert!(
            !feed.request_keyframe(),
            "a closed feed cannot apply a request"
        );
    }

    #[tokio::test]
    async fn keyframe_control_reaches_the_device_upstream() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry,
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        let hello = next_json(&mut client).await;
        assert_eq!(hello["hello"]["protocol"], PROTOCOL);
        assert_eq!(hello["hello"]["target"], "t1");
        assert!(hello["hello"]["gen"].as_u64().expect("a generation") > 0);
        assert_eq!(hello["hello"]["queued"], FEED_QUEUE_SLOTS);

        client
            .send(UpstreamMessage::Text(
                json!({ "keyframe": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let ack = next_json(&mut client).await;
        assert_eq!(ack["control"], "keyframe");
        assert_eq!(ack["applied"], true);

        wait_for(
            || !witness.controls.lock().unwrap().is_empty(),
            "the keyframe on the device upstream",
        )
        .await;
        assert_eq!(
            *witness.controls.lock().unwrap(),
            vec![json!({ "keyframe": true })]
        );
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_control_ack_is_honest_in_fixed_mode() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames?target=cdp-1")),
            Some("device-token".to_owned()),
            None,
        ));
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::REDACTED.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), operator, FrameParams::default()).await;
        assert_eq!(next_json(&mut client).await["hello"]["protocol"], PROTOCOL);

        client
            .send(UpstreamMessage::Text(
                json!({ "target": "cdp-1" }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let same = next_json(&mut client).await;
        assert_eq!(same["control"], "target");
        assert_eq!(same["applied"], true);
        assert_eq!(same["target"], "cdp-1");
        assert!(same["gen"].as_u64().expect("a generation") > 0);

        client
            .send(UpstreamMessage::Text(
                json!({ "target": "cdp-2" }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        assert_eq!(
            next_json(&mut client).await,
            json!({ "control": "target", "applied": false, "reason": "target_fixed" })
        );

        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the single device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn in_band_target_switch_needs_takeover_and_moves_the_subscription() {
        let frames = vec![
            device_frame(0, "a"),
            device_frame(1, "b"),
            device_frame(2, "c"),
        ];
        let (port, witness, device_server) =
            mock_device_with_targets(frames, vec!["t1".to_owned(), "t2".to_owned()]).await;
        let registry = registry_for(port);
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::VIEW.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            operator,
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        let hello = next_json(&mut client).await;
        let first_gen = hello["hello"]["gen"].as_u64().expect("a generation");
        assert_eq!(hello["hello"]["target"], "t1");

        // A viewer without the takeover grant is refused and keeps the old binding.
        let (mut plain, plain_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut plain).await["hello"]["target"], "t1");
        plain
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let refusal = loop {
            let message = next_json(&mut plain).await;
            if message.get("error").is_some() {
                break message;
            }
        };
        assert_eq!(
            refusal,
            json!({ "error": "capability_refused", "required": Viewer::TAKEOVER })
        );
        plain
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let listed = loop {
            let message = next_json(&mut plain).await;
            if message.get("targets").is_some() {
                break message;
            }
        };
        assert_eq!(listed["targets"]["current"], "t1");
        assert_eq!(
            witness.by_target.lock().unwrap().get("t2"),
            None,
            "a refused switch never dials the device"
        );
        drop(plain);
        plain_server.abort();
        wait_for(
            || {
                registry.counts()
                    == FeedCounts {
                        feeds: 1,
                        viewers: 1,
                    }
            },
            "the refused viewer's subscription to drop",
        )
        .await;

        client
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["control"], "target");
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t2");
        let second_gen = ack["gen"].as_u64().expect("a generation");
        assert!(second_gen > first_gen, "a switch is a new generation");
        wait_for(
            || witness.by_target.lock().unwrap().get("t2") == Some(&1),
            "the t2 device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            },
            "the old target's feed is released by the switch"
        );
        // Frames after the ack come from the new subscription only: the mock replays a:0, b:1,
        // c:2 on every connection, so a leaked old receiver would deliver the old remainder too.
        for expected in ["a:0", "b:1", "c:2"] {
            let frame = next_json(&mut client).await;
            assert_eq!(frame["frame"]["frame_id"], expected);
        }
        assert!(
            next_json_within(&mut client, std::time::Duration::from_millis(250))
                .await
                .is_none(),
            "no old-target frame follows the switch ack"
        );

        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn switch_rate_limit_refuses_a_second_switch_without_changing_state() {
        let frames = vec![
            device_frame(0, "a"),
            device_frame(1, "b"),
            device_frame(2, "c"),
        ];
        let (port, witness, device_server) = mock_device_with_targets(
            frames,
            vec!["t1".to_owned(), "t2".to_owned(), "t3".to_owned()],
        )
        .await;
        let registry = registry_for(port);
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::VIEW.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            operator,
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], "t1");

        // The first switch is allowed and moves the binding to t2.
        client
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t2");
        assert!(
            ack.get("next").is_none(),
            "a switch that applied names no next step: {ack}"
        );
        let switched_gen = ack["gen"].as_u64().expect("a generation");

        // A second switch inside the interval is refused with a code...
        client
            .send(UpstreamMessage::Text(json!({ "target": "t3" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let mut relayed = Vec::new();
        let refusal = loop {
            let message = next_json(&mut client).await;
            if let Some(frame) = message.get("frame") {
                relayed.push(frame["frame_id"].as_str().expect("a frame id").to_owned());
            } else if message.get("control").is_some() {
                break message;
            }
        };
        // The whole refusal is compared, not its fields one by one: a client acts on this exact
        // shape, so an extra key in the ack or inside `next` (and any changed value) must fail.
        assert_eq!(
            refusal,
            json!({
                "control": "target",
                "applied": false,
                "reason": "target_switch_rate_limited",
                "next": {
                    "action": "wait_and_retry",
                    "hint": "a target switch may start a new cast on the device; wait a second and send the same switch again",
                    "retry_after_ms": SWITCH_MIN_INTERVAL.as_millis() as u64,
                },
            })
        );

        // ...it neither dials the new target nor replaces the subscription...
        assert_eq!(
            witness.by_target.lock().unwrap().get("t3"),
            None,
            "a refused switch never dials the device"
        );
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        // ...and the t2 stream keeps relaying in order from where it was: no restart at a:0.
        while relayed.len() < 3 {
            let message = next_json(&mut client).await;
            if let Some(frame) = message.get("frame") {
                relayed.push(frame["frame_id"].as_str().expect("a frame id").to_owned());
            }
        }
        assert_eq!(relayed, ["a:0", "b:1", "c:2"]);

        // The binding is still t2, as the target list reports.
        client
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let listed = loop {
            let message = next_json(&mut client).await;
            if message.get("targets").is_some() {
                break message;
            }
        };
        assert_eq!(listed["targets"]["current"], "t2");

        // After the interval the same switch is allowed.
        tokio::time::sleep(SWITCH_MIN_INTERVAL + std::time::Duration::from_millis(100)).await;
        client
            .send(UpstreamMessage::Text(json!({ "target": "t3" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t3");
        assert!(ack["gen"].as_u64().expect("a generation") > switched_gen);
        wait_for(
            || witness.by_target.lock().unwrap().get("t3") == Some(&1),
            "the t3 device connection",
        )
        .await;

        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn two_viewers_share_one_feed_and_one_device_connection() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut first = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        let mut second = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 2
            }
        );
        assert!(Arc::ptr_eq(first.feed(), second.feed()));
        assert!(second.generation() > first.generation());
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the single device connection",
        )
        .await;
        // One hub fans the same frame to both viewers.
        first.feed().publish(device_frame(0, "shared"));
        assert_eq!(
            first.receiver.try_recv().expect("the first viewer")["frame"]["frame_id"],
            "shared:0"
        );
        assert_eq!(
            second.receiver.try_recv().expect("the second viewer")["frame"]["frame_id"],
            "shared:0"
        );
        drop(first);
        drop(second);
        server.abort();
    }

    #[tokio::test]
    async fn last_viewer_leaving_removes_the_feed_and_stops_the_device_task() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let subscription = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the first device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        drop(subscription);
        assert_eq!(registry.counts(), FeedCounts::default());
        wait_for(
            || witness.closed.load(Ordering::SeqCst) == 1,
            "the device WS close",
        )
        .await;

        // A later viewer redials instead of reusing the removed feed.
        let again = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 2,
            "the second device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );
        drop(again);
        server.abort();
    }

    #[tokio::test]
    async fn the_feed_is_keyed_by_the_fixed_target() {
        let (port, _witness, server) = mock_device(Vec::new()).await;
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames?target=cdp-1")),
            Some("device-token".to_owned()),
            None,
        ));
        let first = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        let second = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        assert_eq!(first.feed().target(), "cdp-1");
        assert!(Arc::ptr_eq(first.feed(), second.feed()));
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 2
            }
        );
        drop(first);
        drop(second);
        server.abort();
    }

    /// The whole wired path: a device-style WS stream → console upstream feed → bounded hub →
    /// console viewer socket → a real WS client. The device crate cannot be a console test
    /// dependency, so the mock emits the exact envelope `ops_frames::FramePublisher` produces; that
    /// producer itself is pinned by its own device-side tests.
    #[tokio::test]
    async fn device_stream_reaches_a_ws_client_through_the_relay_without_a_malformed_gap() {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::routing::get;
        use axum::Router;

        let tag = format!("e2e-{}", std::process::id());
        let device_tag = tag.clone();
        let device = Router::new()
            .route(
                "/ops/frames",
                get(move |upgrade: WebSocketUpgrade| {
                    let tag = device_tag.clone();
                    async move {
                        upgrade
                            .protocols([PROTOCOL])
                            .on_upgrade(move |mut socket| async move {
                                let _ = socket
                                    .send(Message::Text(device_frame(0, &tag).to_string()))
                                    .await;
                                // The exact ack that used to become `relay_rejected/frame_malformed`.
                                let _ = socket
                                    .send(Message::Text(
                                        json!({"applied": true, "control": "keyframe"}).to_string(),
                                    ))
                                    .await;
                                let _ = socket
                                    .send(Message::Text(device_frame(1, &tag).to_string()))
                                    .await;
                                let _ = socket.send(Message::Close(None)).await;
                            })
                    }
                }),
            )
            // The target list membership is checked against before the feed dials.
            .route(
                "/api/panel/browser",
                get(|| async { axum::Json(json!({ "targets": [{ "id": "t1" }] })) }),
            );
        let device_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback device stream");
        let device_port = device_listener.local_addr().unwrap().port();
        let device_server = tokio::spawn(async move { axum::serve(device_listener, device).await });

        // The registry is this test's own: the fixed upstream is the mock device, so no other
        // test's frames can reach this viewer and no process-global hub is involved.
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{device_port}/ops/frames")),
            Some("device-token".to_owned()),
            None,
        ));
        let viewer_registry = registry.clone();
        let viewer = Router::new().route(
            "/ops/frames",
            get(move |upgrade: WebSocketUpgrade| {
                let registry = viewer_registry.clone();
                async move {
                    upgrade.protocols([PROTOCOL]).on_upgrade(move |socket| {
                        serve_viewer_socket(
                            socket,
                            Viewer::default(),
                            FrameParams {
                                target: Some("t1".to_owned()),
                                ..FrameParams::default()
                            },
                            registry,
                            signing(),
                        )
                    })
                }
            }),
        );
        let viewer_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback viewer socket");
        let viewer_port = viewer_listener.local_addr().unwrap().port();
        let viewer_server = tokio::spawn(async move { axum::serve(viewer_listener, viewer).await });

        let mut viewer_request = format!("ws://127.0.0.1:{viewer_port}/ops/frames")
            .as_str()
            .into_client_request()
            .unwrap();
        viewer_request
            .headers_mut()
            .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
        let (mut client, _) = connect_async(viewer_request)
            .await
            .expect("the viewer upgrades");
        // Subscribe before the feed publishes, so neither frame can be missed.
        let hello = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .expect("a hello")
            .unwrap()
            .unwrap();
        let hello: Value = serde_json::from_str(hello.into_text().unwrap().as_str()).unwrap();
        assert_eq!(hello["hello"]["protocol"], PROTOCOL);
        // The viewer's target is echoed honestly in hello; the feed itself is the configured one.
        assert_eq!(hello["hello"]["target"], "t1");
        // The viewer's subscription is the only one, and it started the registry's device feed.
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        let mut frames = Vec::new();
        let mut gaps = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline && frames.len() < 2 {
            let Some(Ok(event)) =
                tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
                    .await
                    .expect("a relayed message within the bound")
            else {
                break;
            };
            let text = event.into_text().unwrap();
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            if value.get("gap").is_some() {
                gaps.push(value.clone());
            }
            // Only this test's tagged frames count; a gap is collected separately.
            if value["frame"]["frame_id"]
                .as_str()
                .is_some_and(|id| id.starts_with(&format!("{tag}:")))
            {
                frames.push(value);
            }
        }
        assert_eq!(
            frames.len(),
            2,
            "both device frames must reach the WS client"
        );
        assert_eq!(frames[0]["frame"]["frame_id"], format!("{tag}:0"));
        assert_eq!(frames[1]["frame"]["frame_id"], format!("{tag}:1"));
        assert!(
            gaps.iter()
                .all(|gap| gap["gap"]["reason"] != "relay_rejected"),
            "the control ack must not be rejected as frame_malformed: {gaps:?}"
        );
        device_server.abort();
        viewer_server.abort();
    }

    #[test]
    fn target_url_is_built_from_the_configured_base_only() {
        let base = "ws://127.0.0.1:7738/ops/frames?mode=live&target=old&x=1";
        assert_eq!(
            target_url(base, "cdp-1").expect("a valid target"),
            "ws://127.0.0.1:7738/ops/frames?mode=live&x=1&target=cdp-1"
        );
        // No query on the base: the path is kept and exactly one pair is added.
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", "cdp-1").unwrap(),
            "ws://127.0.0.1:7738/ops/frames?target=cdp-1"
        );
        // The target is a query value only: it can never move the host or the path.
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", "evil.example").unwrap(),
            "ws://127.0.0.1:7738/ops/frames?target=evil.example"
        );
        // A base that is not an absolute URI is refused, never guessed.
        assert_eq!(
            target_url("/ops/frames", "cdp-1"),
            Err(TargetRefusal::Invalid)
        );
    }

    #[test]
    fn invalid_targets_are_refused() {
        for bad in ["", "a/b", "a?b", "a#b", "a@b", "ws://x", "a b"] {
            assert!(!valid_target(bad), "{bad:?}");
            assert_eq!(
                target_url("ws://127.0.0.1:7738/ops/frames", bad),
                Err(TargetRefusal::Invalid),
                "{bad:?}"
            );
        }
        let long = "a".repeat(129);
        assert!(!valid_target(&long));
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", &long),
            Err(TargetRefusal::Invalid)
        );
        for good in ["cdp-1", "A_z.9"] {
            assert!(valid_target(good), "{good:?}");
        }
        assert!(valid_target(&"a".repeat(128)));
    }

    #[test]
    fn retry_delay_grows_and_caps() {
        let seconds: Vec<u64> = (0..8)
            .map(|attempt| retry_delay(attempt).as_secs())
            .collect();
        assert_eq!(seconds, vec![1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[tokio::test]
    async fn two_viewers_with_different_targets_receive_only_their_target() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut first = registry.subscribe("t1", &signing()).expect("a t1 feed");
        let mut second = registry.subscribe("t2", &signing()).expect("a t2 feed");
        wait_for(
            || {
                let by_target = witness.by_target.lock().unwrap();
                by_target.get("t1") == Some(&1) && by_target.get("t2") == Some(&1)
            },
            "one device connection per target",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 2,
                viewers: 2
            }
        );
        first.feed().publish(device_frame(0, "only-t1"));
        second.feed().publish(device_frame(0, "only-t2"));
        assert_eq!(
            first.receiver.try_recv().expect("the t1 frame")["frame"]["frame_id"],
            "only-t1:0"
        );
        assert_eq!(
            second.receiver.try_recv().expect("the t2 frame")["frame"]["frame_id"],
            "only-t2:0"
        );
        assert!(
            first.receiver.try_recv().is_err(),
            "t1's viewer never receives t2's frame"
        );
        assert!(second.receiver.try_recv().is_err());
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            2,
            "two targets are two device connections, never one shared"
        );
        drop(first);
        drop(second);
        server.abort();
    }

    #[tokio::test]
    async fn an_unbound_socket_gets_a_null_target_and_starts_no_feed() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), Viewer::default(), FrameParams::default()).await;
        let hello = next_json(&mut client).await;
        assert_eq!(hello["hello"]["target"], Value::Null);
        assert_eq!(hello["hello"]["gen"], Value::Null);
        assert_eq!(hello["hello"]["queued"], FEED_QUEUE_SLOTS);
        assert_eq!(registry.counts(), FeedCounts::default());
        assert_eq!(witness.connections.load(Ordering::SeqCst), 0);
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn e6_is_terminal_for_the_feed_and_closes_viewers() {
        let (port, witness, device_server) = mock_device(vec![e6_message()]).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], "t1");
        assert_eq!(next_json(&mut client).await["empty_state"]["key"], "E6");
        // The relay closes the viewer after E6, and the subscription goes with it.
        let closed = tokio::time::timeout(std::time::Duration::from_secs(2), client.next()).await;
        assert!(closed.is_ok(), "the viewer socket closes after E6");
        wait_for(
            || registry.counts() == FeedCounts::default(),
            "the feed to be removed",
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            1,
            "E6 is terminal and never retried"
        );
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn feed_and_viewer_limits_are_enforced() {
        let (port, _witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut held = Vec::new();
        for index in 0..MAX_FEEDS {
            held.push(
                registry
                    .subscribe(&format!("t{index}"), &signing())
                    .expect("a feed"),
            );
        }
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: MAX_FEEDS,
                viewers: MAX_FEEDS
            }
        );
        assert_eq!(
            registry.subscribe("t-overflow", &signing()).err(),
            Some(SubscribeError::FeedLimit)
        );
        // One feed admits MAX_VIEWERS_PER_FEED viewers, no more.
        for _ in 1..MAX_VIEWERS_PER_FEED {
            held.push(registry.subscribe("t0", &signing()).expect("a viewer"));
        }
        assert_eq!(
            registry.subscribe("t0", &signing()).err(),
            Some(SubscribeError::ViewerLimit)
        );
        // The total cap refuses even a feed with room of its own.
        while registry.counts().viewers < MAX_VIEWERS_TOTAL {
            held.push(registry.subscribe("t2", &signing()).expect("a viewer"));
        }
        assert_eq!(
            registry.subscribe("t3", &signing()).err(),
            Some(SubscribeError::ViewerLimit)
        );
        assert_eq!(registry.counts().feeds, MAX_FEEDS);
        drop(held);
        assert_eq!(registry.counts(), FeedCounts::default());
        server.abort();
    }

    #[tokio::test]
    async fn a_terminal_feed_is_retired_and_a_new_binding_gets_e6_again() {
        let (port, witness, device_server) = mock_device(vec![e6_message()]).await;
        let registry = registry_for(port);
        let bind = || {
            viewer_client(
                registry.clone(),
                Viewer::default(),
                FrameParams {
                    target: Some("t1".to_owned()),
                    ..FrameParams::default()
                },
            )
        };
        let (mut first, first_server) = bind().await;
        assert_eq!(next_json(&mut first).await["hello"]["target"], "t1");
        assert_eq!(next_json(&mut first).await["empty_state"]["key"], "E6");
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), first.next()).await;
        // The entry is gone as soon as the task ends: it does not wait for the last viewer.
        wait_for(
            || registry.counts().feeds == 0,
            "the terminal feed to be retired",
        )
        .await;

        // A viewer binding after E6 must get the honest terminal state itself, never join the
        // task-less feed and wait in "connecting" forever.
        let (mut second, second_server) = bind().await;
        assert_eq!(next_json(&mut second).await["hello"]["target"], "t1");
        assert_eq!(
            next_json(&mut second).await["empty_state"]["key"],
            "E6",
            "a new binding re-asks the device instead of joining a dead feed"
        );
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            2,
            "the terminal answer came from a fresh device connection"
        );
        first_server.abort();
        second_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_list_is_fetched_cached_and_bounded() {
        let targets: Vec<String> = (0..100).map(|index| format!("t{index}")).collect();
        let (port, witness, server) = mock_device_with_targets(Vec::new(), targets).await;
        let registry = registry_for(port);
        let first = registry.list_targets().await.expect("the device list");
        assert_eq!(first.len(), MAX_TARGETS_LISTED, "the message is bounded");
        assert_eq!(first[0].id, "t0");
        // Inside the TTL the answer is the cache: a picker poll is not a device call.
        let second = registry.list_targets().await.expect("the cached list");
        assert_eq!(first, second);
        assert_eq!(witness.list_requests.load(Ordering::SeqCst), 1);
        assert_eq!(
            *witness.list_tokens.lock().unwrap(),
            vec!["device-token".to_owned()],
            "the panel token is a header from configuration"
        );
        server.abort();
    }

    #[tokio::test]
    async fn target_list_is_byte_bounded_and_a_failure_is_not_cached() {
        // A failed read is not cached: the device coming back must be seen at once.
        let (port, witness, server) = mock_device_full(Vec::new(), ListBehavior::Status(503)).await;
        let registry = registry_for(port);
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        assert_eq!(
            witness.list_requests.load(Ordering::SeqCst),
            2,
            "a failure is never cached"
        );
        server.abort();

        // An oversized body is cut while it streams in, not buffered to completion.
        let huge = format!(
            "{{\"targets\":[{}]}}",
            " ".repeat(MAX_TARGET_LIST_BYTES + 1)
        );
        let (port, _witness, server) = mock_device_full(Vec::new(), ListBehavior::Body(huge)).await;
        let registry = registry_for(port);
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        server.abort();

        // Every cached string is bounded, not only the number of targets.
        let body = json!({ "targets": [{
            "id": "t1",
            "title": "x".repeat(MAX_TARGET_FIELD_CHARS + 100),
            "url": "https://example.test/".repeat(1_000),
        }] })
        .to_string();
        let (port, _witness, server) = mock_device_full(Vec::new(), ListBehavior::Body(body)).await;
        let registry = registry_for(port);
        let listed = registry.list_targets().await.expect("the device list");
        assert_eq!(listed[0].title.chars().count(), MAX_TARGET_FIELD_CHARS);
        assert_eq!(listed[0].url.chars().count(), MAX_TARGET_FIELD_CHARS);
        server.abort();
    }

    #[tokio::test]
    async fn the_target_cache_is_not_locked_across_the_device_read() {
        let (port, witness, server) = mock_device_full(
            Vec::new(),
            ListBehavior::SlowTargets(vec!["t1".to_owned()], std::time::Duration::from_millis(500)),
        )
        .await;
        let registry = registry_for(port);
        // Two viewers ask at once: one device read serves both, and neither blocks the cache.
        let first = tokio::spawn({
            let registry = registry.clone();
            async move { registry.list_targets().await }
        });
        let second = tokio::spawn({
            let registry = registry.clone();
            async move { registry.list_targets().await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            registry.target_cache.try_lock().is_ok(),
            "the cache mutex is free while the 2 s device read is in flight"
        );
        assert_eq!(
            witness.list_requests.load(Ordering::SeqCst),
            1,
            "the second caller waits for the first fetch instead of adding one"
        );
        assert_eq!(first.await.unwrap().expect("the list")[0].id, "t1");
        assert_eq!(second.await.unwrap().expect("the cached list")[0].id, "t1");
        assert_eq!(witness.list_requests.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn target_list_message_is_redacted_per_viewer() {
        let (port, _witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let full = Viewer {
            id: "full".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), full, FrameParams::default()).await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], Value::Null);
        client
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer asks for the list");
        let listed = next_json(&mut client).await;
        assert_eq!(listed["targets"]["available"][0]["id"], "t1");
        assert_eq!(listed["targets"]["available"][0]["title"], "Title t1");
        assert_eq!(listed["targets"]["current"], Value::Null);

        // A redacted viewer gets the ids alone: titles and urls are live page state.
        let (mut redacted, redacted_server) =
            viewer_client(registry, Viewer::default(), FrameParams::default()).await;
        assert!(next_json(&mut redacted).await["hello"]["redacted"]
            .as_bool()
            .unwrap());
        redacted
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the redacted viewer asks for the list");
        let listed = next_json(&mut redacted).await;
        assert_eq!(listed["targets"]["available"][0]["id"], "t1");
        assert!(listed["targets"]["available"][0].get("title").is_none());
        assert!(listed["targets"]["available"][0].get("url").is_none());
        drop(client);
        drop(redacted);
        viewer_server.abort();
        redacted_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_not_in_the_device_list_is_refused_and_never_dialed() {
        // The mock device lists only t1.
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t2".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        // No hello: the refusal comes before a subscription exists.
        assert_eq!(
            next_json(&mut client).await,
            json!({ "error": "target_not_allowed" })
        );
        assert_eq!(witness.connections.load(Ordering::SeqCst), 0);
        assert_eq!(registry.counts(), FeedCounts::default());
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[test]
    fn http_base_is_derived_from_the_configured_upstream_only() {
        assert_eq!(
            http_base("ws://127.0.0.1:7738/ops/frames?target=cdp-1")
                .unwrap()
                .to_string(),
            "http://127.0.0.1:7738/api/panel/browser"
        );
        assert_eq!(
            http_base("wss://device.test/ops/frames")
                .unwrap()
                .to_string(),
            "https://device.test/api/panel/browser"
        );
        assert_eq!(http_base("http://127.0.0.1:1/ops/frames"), None);
        assert_eq!(http_base("not a url"), None);
    }

    #[tokio::test]
    async fn entry_subscription_stream_reports_a_counted_lag_then_continues() {
        let registry = FeedRegistry::new(FrameFeedSettings::new(None, None, None));
        registry.install_test_feed("t1");
        let subscription = registry
            .subscribe("t1", &signing())
            .expect("a subscription");
        // Fill the ring past its capacity before anything reads: the loss is counted, not
        // silently skipped (the ring's exact size is tokio's, so only "some loss" is pinned).
        for _ in 0..20 {
            registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        }
        let mut stream = Box::pin(subscription.into_stream());
        let first = stream.next().await.expect("a chunk").expect("bytes");
        let gap: Value = serde_json::from_slice(&first).expect("the gap is JSON");
        assert!(
            gap["gap"]["count"].as_u64().is_some_and(|count| count >= 1),
            "the gap counts what was lost: {gap}"
        );
        assert_eq!(gap["gap"]["reason"], "relay_lag");
        let second = stream.next().await.expect("a chunk").expect("bytes");
        let message: Value = serde_json::from_slice(&second).expect("a message is JSON");
        assert_eq!(message["frame"]["frame_id"], "dev:1:7");
    }

    #[tokio::test]
    async fn entry_subscription_stream_ends_after_e6() {
        let registry = FeedRegistry::new(FrameFeedSettings::new(None, None, None));
        registry.install_test_feed("t1");
        let subscription = registry
            .subscribe("t1", &signing())
            .expect("a subscription");
        registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        registry.publish_test("t1", e6_message());
        let mut stream = Box::pin(subscription.into_stream());
        let first = stream.next().await.expect("a chunk").expect("bytes");
        let message: Value = serde_json::from_slice(&first).expect("a message is JSON");
        assert_eq!(message["frame"]["frame_id"], "dev:1:7");
        let second = stream.next().await.expect("a chunk").expect("bytes");
        let e6: Value = serde_json::from_slice(&second).expect("E6 is JSON");
        assert_eq!(e6, e6_message(), "E6 is relayed verbatim");
        assert!(
            stream.next().await.is_none(),
            "nothing follows the terminal E6"
        );
    }
}
