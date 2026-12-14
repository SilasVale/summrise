//! `GET /ops/replay` — replay a recorded seq slice of the ops buffer.
//!
//! Registered in M0 as an explicit M2 stub; this module replaces only itself. The recorded
//! source is the same bounded [`OpsBuffer`] `/ops/query` and `/ops/events` read: replay never
//! dials a device and never invents a row, so a slice that starts before the retained window
//! answers its retained rows plus an explicit gap, and an empty slice is empty rather than an
//! error.
//!
//! The slice is named by seq, inclusive on both ends: `?from_seq=`/`?to_seq=` (either may be
//! omitted), optionally scoped by `?device=` and bounded by `?limit=` (the same clamp
//! `/ops/query` uses). Paging continues with `from_seq = last_seq + 1` under the same device
//! scope while `more` is true. `from_seq > to_seq` is an explicit `invalid_range`, never a
//! swapped or silently empty slice.
//!
//! Auth is not reimplemented here: the capability layer in `http.rs` already classifies
//! `/ops/replay` with every other `/ops/*` read (an operator principal plus a read grant plus
//! the stream flag) before this handler runs, and the handler only reads the viewer that gate
//! derived — the same division of labour as `query` and `events`. Redaction likewise follows
//! the viewer, never a request toggle.

use axum::extract::rejection::QueryRejection;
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
pub(crate) struct ReplayParams {
    /// Scope the slice to one device's retained rows.
    pub(crate) device: Option<String>,
    /// Inclusive lower seq bound of the slice; omitted replays from the oldest retained row.
    pub(crate) from_seq: Option<u64>,
    /// Inclusive upper seq bound of the slice; omitted replays to the newest retained row.
    pub(crate) to_seq: Option<u64>,
    /// Rows to return at most, clamped exactly like `/ops/query?limit=`.
    pub(crate) limit: Option<usize>,
}

/// The pure answer. Pure over the shared buffer, like `query::answer`, so slice, gap and
/// redaction behaviour are testable without a socket or a console configuration.
pub(crate) fn answer(
    buffer: &OpsBuffer,
    mode: OpsMode,
    viewer: &Viewer,
    params: &ReplayParams,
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
    let count = slice.events.len();
    let redacted = viewer.redacted();
    let events: Vec<Value> = slice
        .events
        .iter()
        .map(|row| redact_row(row, redacted))
        .collect();
    let frames: Vec<Value> = slice
        .events
        .iter()
        .map(|row| {
            let mut frame = OpsFrame::Event(redact_row(row, redacted)).into_value();
            frame["cursor"] = json!(Cursor::from_row(row).map(|c| c.to_header()));
            frame
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "events": events,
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
    params: Result<Query<ReplayParams>, QueryRejection>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(_) => return super::invalid_query(),
    };
    let buffer = app.ops.buffer.lock().unwrap_or_else(|p| p.into_inner());
    answer(&buffer, app.ops.mode, &viewer, &params)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::super::capability::{authorize, Refusal};
    use super::super::GapEvent;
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
            .expect("replay body is readable");
        (
            status,
            serde_json::from_slice(&bytes).expect("replay answers JSON"),
        )
    }

    fn seqs(value: &Value) -> Vec<u64> {
        value["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["seq"].as_u64().unwrap())
            .collect()
    }

    fn gap(from: u64, to: u64) -> GapEvent {
        GapEvent {
            from,
            to,
            count: (to - from + 1) as usize,
            reason: "broadcast_lag",
            source: "device_journal".to_owned(),
            boot: None,
            reread: None,
            coalesced: 0,
            prior_reasons: Vec::new(),
        }
    }

    #[tokio::test]
    async fn slice_returns_only_the_requested_seq_range_in_order() {
        let buffer = buffer_with(&[1, 2, 3, 4, 5, 6], "dev-a");
        let params = ReplayParams {
            device: Some("dev-a".to_owned()),
            from_seq: Some(2),
            to_seq: Some(4),
            ..ReplayParams::default()
        };
        let (status, value) =
            body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![2, 3, 4]);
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

        // An unbounded slice replays everything retained, oldest first.
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![1, 2, 3, 4, 5, 6]);
        assert!(value["from_seq"].is_null());
        assert!(value["to_seq"].is_null());

        // A slice past the newest retained row is empty, not an error and not a gap.
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(99),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), Vec::<u64>::new());
        assert!(value["last_cursor"].is_null());
        assert_eq!(value["gaps"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn limit_reports_more_and_paging_continues_from_last_cursor() {
        let buffer = buffer_with(&[1, 2, 3, 4, 5], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(2),
                limit: Some(2),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![2, 3]);
        assert_eq!(value["more"], true);
        assert_eq!(value["last_cursor"], "ops:device_journal:-:b1:dev-a:3");

        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(4),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![4, 5]);
        assert_eq!(value["more"], false);
    }

    #[tokio::test]
    async fn device_scope_never_replays_another_devices_rows() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=3 {
            buffer.push(&row(seq, "dev-a"));
            buffer.push(&row(seq, "dev-b"));
        }
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(2),
                to_seq: Some(3),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![2, 3]);
        assert!(value["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["device"] == "dev-a"));
    }

    #[tokio::test]
    async fn from_after_to_is_an_explicit_invalid_range() {
        let buffer = buffer_with(&[1, 2, 3], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                from_seq: Some(4),
                to_seq: Some(2),
                ..ReplayParams::default()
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
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(5),
                to_seq: Some(9),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![8, 9]);
        assert_eq!(value["gaps"][0]["reason"], "broadcast_lag");
        assert_eq!(value["gaps"][0]["from"], 5);
        assert_eq!(value["gaps"][0]["to"], 7);
        assert!(value["gaps"][0]["reread"].as_str().is_some());
    }

    #[tokio::test]
    async fn remembered_gaps_merge_and_ride_along_only_when_they_overlap_the_slice() {
        let mut buffer = buffer_with(&[1, 2, 3], "dev-a");
        buffer.push_gap(gap(1, 2));
        // Adjacent gaps from the same source fold into one range instead of two.
        buffer.push_gap(gap(3, 4));
        let gap_ranges = |value: &Value| -> Vec<(u64, u64)> {
            value["gaps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|gap| (gap["from"].as_u64().unwrap(), gap["to"].as_u64().unwrap()))
                .collect()
        };

        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                from_seq: Some(2),
                to_seq: Some(3),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(gap_ranges(&value), vec![(1, 4)]);

        // A window that starts after the remembered gap keeps it out.
        let (_, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                from_seq: Some(40),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(gap_ranges(&value), Vec::<(u64, u64)>::new());

        let (_, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams::default(),
        ))
        .await;
        assert_eq!(gap_ranges(&value), vec![(1, 4)]);
    }

    #[tokio::test]
    async fn a_window_entirely_before_the_buffer_is_the_exact_gap_and_no_events() {
        let buffer = buffer_with(&[8, 9, 10], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                from_seq: Some(2),
                to_seq: Some(3),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), Vec::<u64>::new());
        assert_eq!(value["count"], 0);
        assert!(value["last_cursor"].is_null());
        assert_eq!(value["gaps"].as_array().unwrap().len(), 1);
        assert_eq!(value["gaps"][0]["from"], 2);
        assert_eq!(value["gaps"][0]["to"], 3);
    }

    #[tokio::test]
    async fn the_boundary_gap_is_measured_against_the_scoped_stream() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&row(5, "dev-b"));
        buffer.push(&row(8, "dev-a"));
        buffer.push(&row(9, "dev-a"));
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                device: Some("dev-a".to_owned()),
                from_seq: Some(6),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![8, 9]);
        // dev-b's seq 5 is not dev-a's stream: the gap stops at dev-a's first retained seq - 1.
        assert_eq!(value["gaps"][0]["from"], 6);
        assert_eq!(value["gaps"][0]["to"], 7);
    }

    #[tokio::test]
    async fn more_is_false_when_the_slice_exactly_fills_the_limit() {
        let mut buffer = buffer_with(&[1, 2, 3], "dev-a");
        buffer.push_gap(gap(40, 42));
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &ReplayParams {
                limit: Some(3),
                ..ReplayParams::default()
            },
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seqs(&value), vec![1, 2, 3]);
        // `more` is a strict cut, not "the limit was reached".
        assert_eq!(value["more"], false);
        // A gap that sorts after the last event never moves the paging cursor.
        assert_eq!(value["last_cursor"], "ops:device_journal:-:b1:dev-a:3");
    }

    #[tokio::test]
    async fn redaction_follows_the_viewer_not_a_request_toggle() {
        let buffer = buffer_with(&[1], "dev-a");
        let params = ReplayParams {
            device: Some("dev-a".to_owned()),
            ..ReplayParams::default()
        };
        let (_, value) = body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
        assert_eq!(value["redacted"], true);
        assert_eq!(value["events"][0]["args"], "***");

        let full = Viewer {
            id: "op".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let (_, value) = body(answer(&buffer, OpsMode::Relay, &full, &params)).await;
        assert_eq!(value["redacted"], false);
        assert_eq!(value["events"][0]["args"], "srm_secret");
    }

    #[tokio::test]
    async fn off_mode_is_explicit_not_silent() {
        let buffer = buffer_with(&[1], "dev-a");
        let (status, value) = body(answer(
            &buffer,
            OpsMode::Off,
            &Viewer::default(),
            &ReplayParams::default(),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(value["error"], "ops_disabled");
    }

    #[test]
    fn replay_is_classified_by_the_same_ops_gate_as_query() {
        // The middleware (`ops_capability_gate`) is path-based: `/ops/replay` must sit in the
        // same class as `/ops/query` — a read grant plus the flag, never a health exemption.
        let viewer = Viewer::default();
        assert!(authorize(&viewer, "/ops/replay", OpsMode::Relay, false).is_ok());
        assert_eq!(
            authorize(&viewer, "/ops/replay", OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
        let no_view = Viewer {
            id: "probe".to_owned(),
            grants: vec![Viewer::HEARTBEAT.to_owned()],
        };
        assert_eq!(
            authorize(&no_view, "/ops/replay", OpsMode::Relay, false),
            Err(Refusal::NoView)
        );
        assert_eq!(
            authorize(&viewer, "/ops/query", OpsMode::Relay, false),
            authorize(&viewer, "/ops/replay", OpsMode::Relay, false),
        );
    }
}
