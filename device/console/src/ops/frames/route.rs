//! The registered `/ops/frames` route and the `Inner` entry-door arms beside it: the
//! pre-upgrade capability, mode, codec and target decisions, then the upgrade into the
//! viewer socket. Extracted from `frames.rs`; the socket loop lives in `viewer`, the hub
//! in `hub`, and the wire decisions in `wire`.

use std::sync::Arc;

use axum::extract::{Extension, Query, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::super::super::AppState;
use super::super::capability::{self, Refusal};
use super::super::{not_implemented, Viewer};
use super::upstream::resolve_panel_target;
use super::{
    feed_for, feed_refusal, gate, serve_viewer_socket, FeedRegistry, FrameParams, GrantSigning,
    TargetRefusal, FRAMES_PATH, PROTOCOL,
};

impl super::super::super::Inner {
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
