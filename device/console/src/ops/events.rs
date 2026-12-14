//! `GET /ops/events` — the M0 snapshot + resume seam for the event channel.
//!
//! M0 introduces no new transport (master §3.4): this GET publishes the same `snapshot`, event and
//! `gap` frames the staged WSS will stream, using `?since=` and `Last-Event-ID` as the cursor doors.
//! The M3 WebSocket handler replaces the transport, not the frame vocabulary or this logic.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Extension, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::AppState;
use super::{redact_row, Cursor, OpsBuffer, OpsFrame, OpsMode, Viewer};

#[derive(Debug, Default, Deserialize)]
pub(crate) struct EventParams {
    pub(crate) device: Option<String>,
    pub(crate) run: Option<String>,
    pub(crate) call: Option<String>,
    /// Legacy value interpreted as `call`, never as a run filter.
    pub(crate) trace: Option<String>,
    pub(crate) since: Option<String>,
}

pub(crate) fn answer(
    buffer: &OpsBuffer,
    mode: OpsMode,
    viewer: &Viewer,
    params: &EventParams,
    last_event_id: Option<&str>,
    running: &[Value],
) -> Response {
    if !mode.streams_enabled() {
        return super::ops_disabled();
    }
    let raw = params
        .since
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(last_event_id.filter(|s| !s.trim().is_empty()));
    let malformed = raw.is_some_and(|s| Cursor::parse(s).is_none());
    let cursor = raw.and_then(Cursor::parse);
    let mut resume = if malformed {
        super::Resume {
            rejected_cursor: true,
            ..super::Resume::default()
        }
    } else {
        buffer.resume(
            cursor.as_ref(),
            params.device.as_deref(),
            super::OPS_SUBSCRIBER_CAPACITY,
        )
    };

    // `?call=` joins on `trace.call` per call; a legacy `trace=` value is a call, never a run.
    let call = params.call.as_deref().or(params.trace.as_deref());
    resume.events.retain(|row| {
        let named = |key: &str, expected: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .is_some_and(|v| v == expected)
        };
        params.run.as_deref().is_none_or(|run| named("run", run))
            && call.is_none_or(|call| named("call", call))
            && params
                .device
                .as_deref()
                .is_none_or(|device| named("device", device) || named("device_id", device))
    });

    let redacted = viewer.redacted();
    let snapshot_events: Vec<Value> = resume
        .events
        .iter()
        .map(|row| redact_row(row, redacted))
        .collect();
    let mut frames: Vec<Value> = resume
        .events
        .iter()
        .map(|row| {
            let mut frame = OpsFrame::Event(redact_row(row, redacted)).into_value();
            frame["cursor"] = json!(Cursor::from_row(row).map(|c| c.to_header()));
            frame
        })
        .collect();
    frames.extend(
        resume
            .gaps
            .iter()
            .cloned()
            .map(|g| OpsFrame::Gap(g).into_value()),
    );

    let source_states = json!({
        "device": if params.device.is_some() && mode == OpsMode::Off { "down" } else { "live" },
        "host": "reported",
        "relay": if mode == OpsMode::Relay { "up" } else { "down" },
    });
    let snapshot = json!({
        "events": snapshot_events,
        "running": running,
        "cursor": resume.new_cursor,
        "source_states": source_states,
        "gaps": resume.gaps,
    });
    (
        axum::http::StatusCode::OK,
        Json(json!({
            "snapshot": snapshot,
            "frames": frames,
            "more": resume.more,
            "rejected_cursor": resume.rejected_cursor,
            "redacted": redacted,
            "viewer": viewer.id,
            "transport": "http-snapshot",
        })),
    )
        .into_response()
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    params: Result<Query<EventParams>, QueryRejection>,
    headers: HeaderMap,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(_) => return super::invalid_query(),
    };
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok());
    let running = app.running.current((app.now)());
    let buffer = app.ops.buffer.lock().unwrap_or_else(|p| p.into_inner());
    answer(
        &buffer,
        app.ops.mode,
        &viewer,
        &params,
        last_event_id,
        &running,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seq: u64) -> Value {
        json!({"source":"device_journal","boot":"b1","seq":seq,"device":"dev-a","kind":"agent.step","body":"xoxb-secret"})
    }

    async fn body(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("events body is readable");
        serde_json::from_slice(&bytes).expect("events answers JSON")
    }

    #[tokio::test]
    async fn open_emits_snapshot_then_cursor_tagged_frames() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&row(1));
        buffer.push(&row(2));
        let value = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &EventParams {
                device: Some("dev-a".to_owned()),
                ..EventParams::default()
            },
            None,
            &[json!({"id":"call-1"})],
        ))
        .await;
        assert_eq!(value["snapshot"]["events"].as_array().unwrap().len(), 2);
        assert_eq!(
            value["snapshot"]["cursor"],
            "ops:device_journal:-:b1:dev-a:2"
        );
        assert_eq!(value["snapshot"]["running"][0]["id"], "call-1");
        assert_eq!(
            value["frames"][0]["cursor"],
            "ops:device_journal:-:b1:dev-a:1"
        );
        assert_eq!(value["frames"][0]["event"]["body"], "***");
        assert_eq!(value["transport"], "http-snapshot");
    }

    #[tokio::test]
    async fn last_event_id_header_resumes_and_a_bad_header_is_explicit() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=4 {
            buffer.push(&row(seq));
        }
        let value = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &EventParams::default(),
            Some("ops:device_journal:-:b1:dev-a:3"),
            &[],
        ))
        .await;
        assert_eq!(value["snapshot"]["events"].as_array().unwrap().len(), 1);
        assert_eq!(value["snapshot"]["events"][0]["seq"], 4);
        let value = body(answer(
            &buffer,
            OpsMode::Relay,
            &Viewer::default(),
            &EventParams::default(),
            Some("garbage"),
            &[],
        ))
        .await;
        assert_eq!(value["rejected_cursor"], true);
        assert_eq!(value["snapshot"]["events"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn off_mode_is_explicit_not_silent() {
        let value = body(answer(
            &OpsBuffer::new(),
            OpsMode::Off,
            &Viewer::default(),
            &EventParams::default(),
            None,
            &[],
        ))
        .await;
        assert_eq!(value["error"], "ops_disabled");
    }
}
