//! The v1 wire contract for the frame plane: validation, classification, per-viewer
//! relay and the client-to-relay control messages. Extracted from `frames.rs` so the
//! feed, registry and socket plumbing stay separate from the encoding decisions the
//! tests exercise directly.

use serde_json::{json, Value};

use super::super::capability::{self, Refusal};
use super::super::{is_ops_path, OpsMode, Viewer};

use super::{ENCODED_FRAME_CEILING_BYTES, FRAME_DATA_CEILING_BYTES, MESSAGE_CEILING_BYTES};

/// Why a frame message was refused at the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameRejection {
    Malformed(&'static str),
    Overrun { bytes: usize },
    Refused(Refusal),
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
    let data = frame
        .get("data")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("data"))?;
    if data.len() > FRAME_DATA_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes: data.len() });
    }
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

/// The v1 envelope is a tagged union. Classify before validating: a control ack, a `gap` or an
/// `empty_state` is NOT a frame, and treating it as one is exactly what produced the real-device
/// `gap{reason:"relay_rejected",detail:"frame_malformed"}` after a `{"keyframe":true}` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WireKind {
    Frame,
    Gap,
    EmptyState,
    Control,
    Malformed(&'static str),
}

pub(crate) fn classify(value: &Value) -> WireKind {
    if value.get("empty_state").is_some() {
        return WireKind::EmptyState;
    }
    if value.get("gap").is_some() {
        return WireKind::Gap;
    }
    if value.get("frame").is_some() {
        return WireKind::Frame;
    }
    if value.get("control").is_some() || value.get("applied").is_some() {
        return WireKind::Control;
    }
    WireKind::Malformed("envelope")
}

/// One decision for both the upstream feed and the viewer socket. `None` means "deliberately not a
/// frame": pass nothing to the hub and emit no gap. Explicit gaps and E6 states pass through
/// verbatim; only a genuine frame goes through the schema gate and per-viewer redaction.
pub(crate) fn relay_message(
    viewer: &Viewer,
    value: &Value,
) -> Result<Option<Value>, FrameRejection> {
    match classify(value) {
        WireKind::Control => Ok(None),
        WireKind::Gap | WireKind::EmptyState => Ok(Some(value.clone())),
        WireKind::Frame => relay_frame(viewer, value).map(Some),
        WireKind::Malformed(key) => Err(FrameRejection::Malformed(key)),
    }
}

pub(crate) fn malformed_gap(rejection: &FrameRejection) -> Value {
    json!({ "gap": { "reason": "relay_rejected", "detail": rejection.code() } })
}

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

/// A polled tier must say so in the label; the UI never labels a 1.5 s poll as live.
pub(crate) fn is_live_label(label: &str) -> bool {
    !label.starts_with("polled, not live")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Keyframe,
    ListTargets,
    Pause(bool),
    Target(String),
}

pub(crate) fn parse_control(message: &Value) -> Option<Control> {
    if message.get("keyframe") == Some(&json!(true)) {
        return Some(Control::Keyframe);
    }
    if message.get("list_targets") == Some(&json!(true)) {
        return Some(Control::ListTargets);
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

/// Parse one upstream message under the hub's per-message ceiling. `gap` and `empty_state` are
/// relayed without `normalize`, so the bound is on the raw text, before classification.
pub(super) fn bounded_upstream(text: &str) -> Result<Value, FrameRejection> {
    if text.len() > MESSAGE_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes: text.len() });
    }
    serde_json::from_str(text).map_err(|_| FrameRejection::Malformed("json"))
}

#[cfg(test)]
mod tests {
    use super::super::tests::message;
    use super::super::FRAMES_PATH;
    use super::*;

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
    fn a_message_is_bounded_by_its_wire_size_not_its_reported_byte_count() {
        let mut frame = message();
        // The payload string is bounded on its own: a sender that reports one byte must not be
        // able to park an unbounded base64 string in the hub.
        frame["frame"]["data"] = json!("A".repeat(FRAME_DATA_CEILING_BYTES + 1));
        frame["frame"]["bytes"] = json!(1u64);
        assert!(matches!(
            normalize(&frame),
            Err(FrameRejection::Overrun { .. })
        ));
        // The largest legal payload plus its envelope fits one queue slot, and the worst case is
        // asserted from the message size, not from the decoded frame size.
        frame["frame"]["data"] = json!("A".repeat(FRAME_DATA_CEILING_BYTES));
        assert!(normalize(&frame).is_ok());
        assert!(
            serde_json::to_string(&frame).expect("a frame").len() <= MESSAGE_CEILING_BYTES,
            "the envelope headroom covers the worst-case frame"
        );
        // Non-frame messages (`gap`, `empty_state`) are bounded before they are parsed.
        assert!(bounded_upstream(&"x".repeat(MESSAGE_CEILING_BYTES + 1)).is_err());
        assert!(bounded_upstream(&message().to_string()).is_ok());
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
    fn a_control_echo_is_never_a_frame_and_emits_no_malformed_gap() {
        let ack = json!({ "control": "keyframe", "applied": true, "viewer": "m1t3" });
        assert_eq!(classify(&ack), WireKind::Control);
        assert_eq!(relay_message(&Viewer::default(), &ack), Ok(None));
        // An E6 envelope also carries a placeholder `frame`; E6 must still win over the schema.
        assert_eq!(classify(&e6_message()), WireKind::EmptyState);
        assert!(relay_message(&Viewer::default(), &e6_message())
            .unwrap()
            .is_some());
        assert_eq!(
            classify(&json!({"gap":{"count":2,"reason":"relay_lag"}})),
            WireKind::Gap
        );
    }
}
