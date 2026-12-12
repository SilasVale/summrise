//! `GET /ops/frames/pack` — pack one bounded seq slice of the ops buffer as a frame sequence.
//!
//! Registered in M0 as an explicit M2 stub; this module replaces only itself. The recorded source
//! is the same bounded [`OpsBuffer`] `/ops/query`, `/ops/events` and `/ops/replay` read: the pack
//! never dials a device and never invents a frame, so an empty window is an empty pack rather
//! than an error, and a slice that starts before the retained window answers its retained frames
//! plus an explicit gap.
//!
//! The slice is named by seq, inclusive on both ends, exactly as `/ops/replay` names it:
//! `?from_seq=`/`?to_seq=` (either may be omitted), optionally scoped by `?device=` and bounded
//! by `?limit=` (the same clamp `/ops/query` uses). Paging continues with
//! `from_seq = last_seq + 1` under the same device scope while `more` is true. `from_seq > to_seq`
//! is an explicit `invalid_range`, never a swapped or silently empty pack.
//!
//! Auth is not reimplemented here: the capability layer in `http.rs` already classifies
//! `/ops/frames/pack` with every other `/ops/*` read (an operator principal plus a read grant plus
//! the stream flag) before this handler runs, and the handler only reads the viewer that gate
//! derived — the same division of labour as `query`, `events` and `replay`. Redaction likewise
//! follows the viewer, never a request toggle.

use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::AppState;
use super::{
    redact_row, Cursor, OpsBuffer, OpsFrame, OpsMode, Viewer, DEFAULT_QUERY_LIMIT, MAX_QUERY_LIMIT,
};

#[derive(Debug, Default, Deserialize)]
pub(crate) struct PackParams {
    /// Scope the pack to one device's retained rows.
    pub(crate) device: Option<String>,
    /// Inclusive lower seq bound of the slice; omitted packs from the oldest retained row.
    pub(crate) from_seq: Option<u64>,
    /// Inclusive upper seq bound of the slice; omitted packs to the newest retained row.
    pub(crate) to_seq: Option<u64>,
    /// Frames to return at most, clamped exactly like `/ops/query?limit=`.
    pub(crate) limit: Option<usize>,
}

/// The pure answer. Pure over the shared buffer, like `replay::answer`, so slice, gap and
/// redaction behaviour are testable without a socket or a console configuration. Unlike replay,
/// a pack carries frames only: each retained row of the slice becomes one event frame with its
/// cursor, oldest first, and the gaps that bound or overlap the slice ride along separately.
pub(crate) fn answer(
    buffer: &OpsBuffer,
    mode: OpsMode,
    viewer: &Viewer,
    params: &PackParams,
) -> Response {
    if !mode.streams_enabled() {
        return super::ops_disabled();
    }
    if let (Some(from), Some(to)) = (params.from_seq, params.to_seq) {
        if from > to {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_range",
                    "from_seq": from,
                    "to_seq": to,
                })),
            )
                .into_response();
        }
    }
    let limit = params
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    let slice = buffer.replay_slice(
        params.device.as_deref(),
        params.from_seq,
        params.to_seq,
        limit,
    );
    let redacted = viewer.redacted();
    let frames: Vec<Value> = slice
        .events
        .iter()
        .map(|row| {
            let mut frame = OpsFrame::Event(redact_row(row, redacted)).into_value();
            frame["cursor"] = json!(Cursor::from_row(row).map(|c| c.to_header()));
            frame
        })
        .collect();
    let count = frames.len();
    (
        StatusCode::OK,
        Json(json!({
            "frames": frames,
            "from_seq": params.from_seq,
            "to_seq": params.to_seq,
            "count": count,
            "more": slice.more,
            "last_cursor": slice.last_cursor,
            "gaps": slice.gaps,
            "dropped": buffer.dropped(),
            "retained": buffer.len(),
            "redacted": redacted,
            "viewer": viewer.id,
        })),
    )
        .into_response()
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    Query(params): Query<PackParams>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    let buffer = app.ops.buffer.lock().unwrap_or_else(|p| p.into_inner());
    answer(&buffer, app.ops.mode, &viewer, &params)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::super::capability::{authorize, Refusal};
    use super::*;

    fn row(seq: u64, device: &str) -> Value {
        json!({
            "source": "device_journal", "boot": "b1", "seq": seq,
            "kind": "agent.step", "device": device, "args": "srm_secret"
        })
    }

    fn buffer_with(seqs: &[u64], device: &str) -> OpsBuffer {
        let mut buffer = OpsBuffer::new();
        for seq in seqs {
            buffer.push(&row(*seq, device));
        }
        buffer
    }

    async fn body(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("pack body is readable");
        (
            status,
            serde_json::from_slice(&bytes).expect("pack answers JSON"),
        )
    }

    fn frame_seqs(value: &Value) -> Vec<u64> {
        value["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame["event"]["seq"].as_u64().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn slice_packs_only_the_requested_seq_range_in_order() {
        let buffer = buffer_with(&[1, 2, 3, 4, 5, 6], "dev-a");
        let params = PackParams {
            device: Some("dev-a".to_owned()),
            from_seq: Some(2),
            to_seq: Some(4),
            ..PackParams::default()
        };
        let (status, value) =
            body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![2, 3, 4]);
        assert_eq!(value["count"], 3);
        assert_eq!(value["more"], false);
        assert_eq!(value["from_seq"], 2);
        assert_eq!(value["to_seq"], 4);
        assert_eq!(value["last_cursor"], "ops:device_journal:-:b1:dev-a:4");
        assert_eq!(
            value["frames"][0]["cursor"],
            "ops:device_journal:-:b1:dev-a:2"
        );
        assert_eq!(value["frames"][0]["event"]["seq"], 2);

        // An unbounded pack takes everything retained, oldest first.
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                device: Some("dev-a".to_owned()),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![1, 2, 3, 4, 5, 6]);
        assert!(value["from_seq"].is_null());
        assert!(value["to_seq"].is_null());
    }

    #[tokio::test]
    async fn an_empty_window_is_an_empty_pack_not_an_error() {
        // Nothing retained at all.
        let buffer = OpsBuffer::new();
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams::default(),
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), Vec::<u64>::new());
        assert_eq!(value["count"], 0);
        assert!(value["last_cursor"].is_null());
        assert_eq!(value["gaps"].as_array().unwrap().len(), 0);

        // A slice past the newest retained row, and a device with no rows, are empty too.
        let buffer = buffer_with(&[1, 2, 3], "dev-a");
        for params in [
            PackParams {
                from_seq: Some(99),
                ..PackParams::default()
            },
            PackParams {
                device: Some("dev-none".to_owned()),
                ..PackParams::default()
            },
        ] {
            let (status, value) =
                body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(frame_seqs(&value), Vec::<u64>::new());
            assert!(value["last_cursor"].is_null());
            assert_eq!(value["gaps"].as_array().unwrap().len(), 0);
        }
    }

    #[tokio::test]
    async fn limit_reports_more_and_paging_continues_from_last_cursor() {
        let buffer = buffer_with(&[1, 2, 3, 4, 5], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(2),
                limit: Some(2),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![2, 3]);
        assert_eq!(value["more"], true);
        assert_eq!(value["last_cursor"], "ops:device_journal:-:b1:dev-a:3");

        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(4),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![4, 5]);
        assert_eq!(value["more"], false);
    }

    #[tokio::test]
    async fn device_scope_never_packs_another_devices_frames() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=3 {
            buffer.push(&row(seq, "dev-a"));
            buffer.push(&row(seq, "dev-b"));
        }
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(2),
                to_seq: Some(3),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![2, 3]);
        assert!(value["frames"]
            .as_array()
            .unwrap()
            .iter()
            .all(|frame| frame["event"]["device"] == "dev-a"));
    }

    #[tokio::test]
    async fn from_after_to_is_an_explicit_invalid_range() {
        let buffer = buffer_with(&[1, 2, 3], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                from_seq: Some(4),
                to_seq: Some(2),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(value["error"], "invalid_range");
        assert_eq!(value["from_seq"], 4);
        assert_eq!(value["to_seq"], 2);
    }

    #[tokio::test]
    async fn a_slice_starting_before_the_window_carries_an_explicit_gap() {
        let buffer = buffer_with(&[8, 9, 10], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &PackParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(5),
                to_seq: Some(9),
                ..PackParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_seqs(&value), vec![8, 9]);
        assert_eq!(value["gaps"][0]["reason"], "broadcast_lag");
        assert_eq!(value["gaps"][0]["from"], 5);
        assert_eq!(value["gaps"][0]["to"], 7);
        assert!(value["gaps"][0]["reread"].as_str().is_some());
    }

    #[tokio::test]
    async fn redaction_follows_the_viewer_not_a_request_toggle() {
        let buffer = buffer_with(&[1], "dev-a");
        let params = PackParams {
            device: Some("dev-a".to_owned()),
            ..PackParams::default()
        };
        let (_, value) = body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
        assert_eq!(value["redacted"], true);
        assert_eq!(value["frames"][0]["event"]["args"], "***");

        let full = Viewer {
            id: "op".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let (_, value) = body(answer(&buffer, OpsMode::Relay, &full, &params)).await;
        assert_eq!(value["redacted"], false);
        assert_eq!(value["frames"][0]["event"]["args"], "srm_secret");
    }

    #[tokio::test]
    async fn off_mode_is_explicit_not_silent() {
        let buffer = buffer_with(&[1], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Off,
            &Viewer::default(),
            &PackParams::default(),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(value["error"], "ops_disabled");
    }

    #[test]
    fn pack_is_classified_by_the_same_ops_gate_as_query() {
        // The middleware (`ops_capability_gate`) is path-based: `/ops/frames/pack` must sit in the
        // same class as `/ops/query` — a read grant plus the flag, never a health exemption.
        let viewer = Viewer::default();
        assert!(authorize(&viewer, "/ops/frames/pack", OpsMode::Relay, false).is_ok());
        assert_eq!(
            authorize(&viewer, "/ops/frames/pack", OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
        let no_view = Viewer {
            id: "probe".to_owned(),
            grants: vec![Viewer::HEARTBEAT.to_owned()],
        };
        assert_eq!(
            authorize(&no_view, "/ops/frames/pack", OpsMode::Relay, false),
            Err(Refusal::NoView)
        );
        assert_eq!(
            authorize(&viewer, "/ops/query", OpsMode::Relay, false),
            authorize(&viewer, "/ops/frames/pack", OpsMode::Relay, false),
        );
    }
}
