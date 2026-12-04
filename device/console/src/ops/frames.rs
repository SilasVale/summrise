//! `GET /ops/frames` — M1-T1's capability-gated WebSocket relay for the frame plane.
//!
//! The route is already registered by M0-T4 (`http.rs` is never reopened): it delegates here. The
//! frame plane is separate from the event plane so high-rate pixels cannot starve approvals
//! (backend §3). Every decision is checked against the `/ops` capability namespace and audited by
//! the M0-T4 middleware before this handler runs; the pure [`gate`] check is repeated here as a
//! second line of defence and is what the tests exercise directly.
//!
//! Wire contract (master §6 / backend §11) is a JSON text frame:
//! `{"frame":{frame_id,ts,seq,keyframe,gen,w,h,codec,bytes,data},"transport",...,"label",...}`
//! with optional explicit `gap` and `degraded.reason`. Client → relay: `{keyframe:true}` /
//! `{pause:true|false}` / `{target:"id"}`. A missing managed pack arrives as `empty_state:E6`.
//! No frame bytes ever ride the event channel, and a redacted viewer gets a blanked frame.

#![allow(dead_code)] // The upstream device feed is attached by the M1 wiring, not by this module.

use std::sync::OnceLock;

use axum::extract::ws::Message;
use axum::extract::{Extension, Query, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::super::AppState;
use super::capability::{self, Refusal};
use super::{is_ops_path, not_implemented, OpsMode, Viewer};

/// Mirror of the device's encoded-frame ceiling. Both sides enforce it; the relay never trusts a
/// sender to have applied its own bound.
pub(crate) const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// One subscriber's frame queue. A full queue emits one `gap` and keeps the connection.
pub(crate) const FRAME_SUBSCRIBER_CAPACITY: usize = 256;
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

/// The in-module bounded relay hub. It is process-local and forgets everything on restart, like the
/// console's other live streams; a device feed publishes into it and each WS viewer subscribes.
static FRAME_HUB: OnceLock<broadcast::Sender<Value>> = OnceLock::new();

pub(crate) fn hub() -> &'static broadcast::Sender<Value> {
    FRAME_HUB.get_or_init(|| broadcast::channel(FRAME_SUBSCRIBER_CAPACITY).0)
}

/// Publish one frame message. `0` receivers is a success with no subscribers, not a failure.
pub(crate) fn publish(message: Value) -> usize {
    hub().send(message).unwrap_or(0)
}

pub(crate) fn publish_e6() -> usize {
    publish(e6_message())
}

/// Why a frame message was refused at the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameRejection {
    Malformed(&'static str),
    Overrun { bytes: usize },
    Refused(Refusal),
}

/// Only `/ops` paths may reach the frame gate; legacy paths take the ordinary pass-through, and a
/// viewer without a read grant or with the flag off is refused explicitly.
pub(crate) fn gate(viewer: &Viewer, mode: OpsMode, path: &str) -> Result<(), Refusal> {
    if !is_ops_path(path) {
        return Err(Refusal::NoView);
    }
    capability::authorize(viewer, path, mode, false)
}

/// Validate the exact frame-message contract before relaying: the required fields and their types,
/// and the encoded ceiling. Fields the device left absent (`gap`, `degraded`) stay absent.
pub(crate) fn normalize(message: &Value) -> Result<Value, FrameRejection> {
    let frame = message
        .get("frame")
        .ok_or(FrameRejection::Malformed("frame"))?;
    for key in [
        "frame_id", "ts", "seq", "keyframe", "gen", "w", "h", "codec", "bytes", "data",
    ] {
        if frame.get(key).is_none() {
            return Err(FrameRejection::Malformed(key));
        }
    }
    frame
        .get("frame_id")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("frame_id"))?;
    frame
        .get("ts")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("ts"))?;
    frame
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("seq"))?;
    frame
        .get("keyframe")
        .and_then(Value::as_bool)
        .ok_or(FrameRejection::Malformed("keyframe"))?;
    frame
        .get("gen")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("gen"))?;
    for key in ["w", "h"] {
        frame
            .get(key)
            .and_then(Value::as_u64)
            .ok_or(FrameRejection::Malformed(key))?;
    }
    frame
        .get("codec")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("codec"))?;
    let bytes = frame
        .get("bytes")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("bytes"))? as usize;
    if bytes > ENCODED_FRAME_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes });
    }
    frame
        .get("data")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("data"))?;
    message
        .get("transport")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("transport"))?;
    message
        .get("label")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("label"))?;
    Ok(message.clone())
}

/// Redaction at publish, never at render: a redacted viewer receives a blank frame plus an explicit
/// `redacted[]` list and `blank: true`, so the UI can show a placeholder instead of a dead image.
pub(crate) fn relay_frame(viewer: &Viewer, message: &Value) -> Result<Value, FrameRejection> {
    let mut out = normalize(message)?;
    let redacted = viewer.redacted();
    let map = out
        .as_object_mut()
        .ok_or(FrameRejection::Malformed("envelope"))?;
    if redacted {
        if let Some(frame) = map.get_mut("frame").and_then(Value::as_object_mut) {
            frame.insert("data".to_owned(), json!(""));
            frame.insert("bytes".to_owned(), json!(0));
        }
        map.insert("blank".to_owned(), json!(true));
        map.insert("redacted".to_owned(), json!(["frame.data"]));
    }
    map.insert("viewer".to_owned(), json!(viewer.id));
    map.insert("transport_gate".to_owned(), json!("ops_view_granted"));
    Ok(out)
}

/// A polled tier must say so in the label; the UI never labels a 1.5 s poll as live.
pub(crate) fn is_live_label(label: &str) -> bool {
    !label.starts_with("polled, not live")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Keyframe,
    Pause(bool),
    Target(String),
}

pub(crate) fn parse_control(message: &Value) -> Option<Control> {
    if message.get("keyframe") == Some(&json!(true)) {
        return Some(Control::Keyframe);
    }
    if let Some(pause) = message.get("pause").and_then(Value::as_bool) {
        return Some(Control::Pause(pause));
    }
    message
        .get("target")
        .and_then(Value::as_str)
        .map(|target| Control::Target(target.to_owned()))
}

/// A target switch moves ownership, so it needs the takeover grant; a keyframe or pause request is
/// read-only. Grant checks happen again at use time, not only at subscribe (backend §5).
pub(crate) fn authorize_control(viewer: &Viewer, control: &Control) -> Result<(), Refusal> {
    match control {
        Control::Target(_) if !viewer.can(Viewer::TAKEOVER) => {
            Err(Refusal::Missing(Viewer::TAKEOVER))
        }
        _ => Ok(()),
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FrameParams {
    pub(crate) target: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) codec: Option<String>,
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
    if let Some(codec) = params.codec.as_deref() {
        if !matches!(codec, "h264" | "jpeg") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unsupported_codec", "codec": codec })),
            )
                .into_response();
        }
    }

    let Some(upgrade) = upgrade else {
        return not_implemented(FRAMES_PATH);
    };
    let viewer_id = viewer.id.clone();

    upgrade.protocols([PROTOCOL]).on_upgrade(move |mut socket| async move {
        let mut incoming = hub().subscribe();
        let hello = json!({
            "hello": {
                "route": FRAMES_PATH,
                "viewer": viewer_id,
                "redacted": viewer.redacted(),
                "queued": FRAME_SUBSCRIBER_CAPACITY,
                "target": params.target,
                "protocol": PROTOCOL,
            }
        });
        if socket.send(Message::Text(hello.to_string())).await.is_err() {
            return;
        }
        let mut paused = false;
        loop {
            tokio::select! {
                next = incoming.recv() => match next {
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
                        match relay_frame(&viewer, &value) {
                            Ok(frame) => {
                                if socket.send(Message::Text(frame.to_string())).await.is_err() {
                                    break;
                                }
                            }
                            Err(rejection) => {
                                let gap = json!({
                                    "gap": { "reason": "relay_rejected", "detail": rejection.code() }
                                });
                                if socket.send(Message::Text(gap.to_string())).await.is_err() {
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
                        match control {
                            Control::Pause(value) => paused = value,
                            Control::Keyframe | Control::Target(_) => {
                                publish(json!({ "control": control.wire(), "viewer": viewer_id }));
                            }
                        }
                        let ack = json!({ "control": control.wire(), "applied": true });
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
    })
}

impl Control {
    fn wire(&self) -> &'static str {
        match self {
            Self::Keyframe => "keyframe",
            Self::Pause(_) => "pause",
            Self::Target(_) => "target",
        }
    }
}

impl FrameRejection {
    fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "frame_malformed",
            Self::Overrun { .. } => "frame_overrun",
            Self::Refused(refusal) => refusal.code(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Value {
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

    #[test]
    fn frame_message_schema_is_enforced() {
        let ok = normalize(&message()).unwrap();
        assert_eq!(ok["frame"]["frame_id"], "dev:1:7");
        assert_eq!(ok["frame"]["bytes"], 4096);
        assert_eq!(ok["transport"], "webcodecs-h264");
        assert!(ok.get("gap").is_none());
        assert!(ok.get("degraded").is_none());

        let mut missing = message();
        missing["frame"].as_object_mut().unwrap().remove("gen");
        assert_eq!(normalize(&missing), Err(FrameRejection::Malformed("gen")));
        let mut wrong_type = message();
        wrong_type["frame"]["seq"] = json!("seven");
        assert_eq!(
            normalize(&wrong_type),
            Err(FrameRejection::Malformed("seq"))
        );
    }

    #[test]
    fn encoded_ceiling_is_enforced_at_the_relay_too() {
        let mut over = message();
        over["frame"]["bytes"] = json!(ENCODED_FRAME_CEILING_BYTES + 1);
        assert_eq!(
            normalize(&over),
            Err(FrameRejection::Overrun {
                bytes: ENCODED_FRAME_CEILING_BYTES + 1
            })
        );
        let mut edge = message();
        edge["frame"]["bytes"] = json!(ENCODED_FRAME_CEILING_BYTES);
        assert!(normalize(&edge).is_ok());
    }

    #[test]
    fn gap_and_degraded_are_forwarded_explicitly() {
        let mut degraded = message();
        degraded["gap"] = json!({ "from_seq": 7, "to_seq": 8, "count": 2, "reason": "frame-gap" });
        degraded["degraded"] = json!({ "reason": "memory-pressure", "transport": "ws-jpeg" });
        let out = normalize(&degraded).unwrap();
        assert_eq!(out["gap"]["reason"], "frame-gap");
        assert_eq!(out["degraded"]["reason"], "memory-pressure");
    }

    #[test]
    fn capability_gate_covers_only_ops_and_refuses_a_narrow_viewer() {
        let viewer = Viewer::default();
        assert!(gate(&viewer, OpsMode::Relay, FRAMES_PATH).is_ok());
        assert_eq!(
            gate(&viewer, OpsMode::Off, FRAMES_PATH),
            Err(Refusal::Disabled)
        );
        assert_eq!(
            gate(&viewer, OpsMode::Relay, "/events"),
            Err(Refusal::NoView)
        );
        let none = Viewer {
            id: "narrow".to_owned(),
            grants: Vec::new(),
        };
        assert_eq!(
            gate(&none, OpsMode::Relay, FRAMES_PATH),
            Err(Refusal::NoView)
        );
        assert_eq!(Refusal::NoView.code(), "capability_refused");
    }

    #[test]
    fn redacted_viewers_get_a_blank_frame_with_an_explicit_marker() {
        let redacted = Viewer::default();
        assert!(redacted.redacted());
        let out = relay_frame(&redacted, &message()).unwrap();
        assert_eq!(out["frame"]["data"], "");
        assert_eq!(out["frame"]["bytes"], 0);
        assert_eq!(out["blank"], true);
        assert_eq!(out["redacted"][0], "frame.data");

        let full = Viewer {
            id: "full".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let out = relay_frame(&full, &message()).unwrap();
        assert_eq!(out["frame"]["data"], "AAAA");
        assert!(out.get("blank").is_none());
    }

    #[test]
    fn fallback_labels_distinguish_live_from_polling() {
        assert!(is_live_label("live · WebCodecs H.264"));
        assert!(is_live_label("live · WS JPEG"));
        assert!(!is_live_label("polled, not live · 1.5 s"));
    }

    #[test]
    fn control_messages_are_typed_and_takeover_is_gated() {
        assert_eq!(
            parse_control(&json!({"keyframe": true})),
            Some(Control::Keyframe)
        );
        assert_eq!(
            parse_control(&json!({"pause": true})),
            Some(Control::Pause(true))
        );
        assert_eq!(
            parse_control(&json!({"target": "p1"})),
            Some(Control::Target("p1".to_owned()))
        );
        assert_eq!(parse_control(&json!({"mode": "live"})), None);
        let viewer = Viewer::default();
        assert!(authorize_control(&viewer, &Control::Keyframe).is_ok());
        assert_eq!(
            authorize_control(&viewer, &Control::Target("p1".to_owned())),
            Err(Refusal::Missing(Viewer::TAKEOVER))
        );
    }

    #[test]
    fn missing_pack_is_an_e6_empty_state_with_no_dead_button() {
        let message = e6_message();
        assert_eq!(message["empty_state"]["key"], "E6");
        assert_eq!(message["empty_state"]["code"], "E6-no-managed-chrome");
        assert!(!message["empty_state"]["remedy"]
            .as_str()
            .unwrap()
            .is_empty());
        assert!(message["empty_state"]["detail"]
            .as_str()
            .unwrap()
            .contains("No managed Chrome pack"));
        publish_e6();
    }
}
