//! `GET /ops/query` — bounded, cursor-paged reads with server-computed counts and explicit gaps.
//!
//! The route is registered once by the console router. The handler only unpacks state and delegates
//! to [`answer`], which is pure over the shared buffer so paging and gap behaviour are testable
//! without a socket or a console configuration.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Extension, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::AppState;
use super::{
    redact_row, Cursor, OpsBuffer, OpsFrame, OpsMode, Viewer, DEFAULT_QUERY_LIMIT, MAX_QUERY_LIMIT,
};

#[derive(Debug, Default, Deserialize)]
pub(crate) struct QueryParams {
    /// Run aggregation key. The legacy `trace=` value is interpreted as `call=`, never as a run.
    pub(crate) run: Option<String>,
    pub(crate) call: Option<String>,
    pub(crate) trace: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) device: Option<String>,
    /// One of the canonical 18 `kind` tokens.
    pub(crate) kind: Option<String>,
    /// One of the 10 `ui_card` values, or `all`.
    pub(crate) ui_card: Option<String>,
    pub(crate) after: Option<String>,
    pub(crate) limit: Option<usize>,
}

fn named(row: &Value, key: &str, expected: &str) -> bool {
    row.get(key)
        .and_then(Value::as_str)
        .is_some_and(|value| value == expected)
}

fn matches(row: &Value, params: &QueryParams) -> bool {
    if let Some(kind) = &params.kind {
        if !named(row, "kind", kind) {
            return false;
        }
    }
    if let Some(card) = &params.ui_card {
        if card != "all" && !named(row, "ui_card", card) {
            return false;
        }
    }
    for (key, value) in [
        ("run", params.run.as_deref()),
        ("call", params.call.as_deref().or(params.trace.as_deref())),
        ("txn", params.txn.as_deref()),
        ("session", params.session.as_deref()),
    ] {
        if let Some(value) = value {
            if !named(row, key, value) {
                return false;
            }
        }
    }
    if let Some(device) = &params.device {
        let is_device = named(row, "device", device)
            || named(row, "device_id", device)
            || named(row, "source", device);
        if !is_device {
            return false;
        }
    }
    true
}

/// The pure answer. A malformed cursor is reported, never silently treated as "start of time":
/// it serves no snapshot, matching the M0-T3 `rejected_cursor` contract.
pub(crate) fn answer(
    buffer: &OpsBuffer,
    mode: OpsMode,
    viewer: &Viewer,
    params: &QueryParams,
) -> Response {
    if !mode.streams_enabled() {
        return super::ops_disabled();
    }
    let limit = params
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    let malformed = params
        .after
        .as_deref()
        .is_some_and(|raw| !raw.trim().is_empty() && Cursor::parse(raw).is_none());
    let cursor = params.after.as_deref().and_then(Cursor::parse);
    let mut resume = if malformed {
        super::Resume {
            rejected_cursor: true,
            ..super::Resume::default()
        }
    } else {
        buffer.resume(cursor.as_ref(), params.device.as_deref(), limit)
    };
    resume.events.retain(|row| matches(row, params));

    let redacted = viewer.redacted();
    let events: Vec<Value> = resume
        .events
        .iter()
        .map(|row| redact_row(row, redacted))
        .collect();
    let frames: Vec<Value> = resume
        .events
        .iter()
        .map(|row| {
            let mut frame = OpsFrame::Event(redact_row(row, redacted)).into_value();
            frame["cursor"] = json!(Cursor::from_row(row).map(|c| c.to_header()));
            frame
        })
        .collect();
    let mut gaps = buffer.gaps();
    gaps.extend(resume.gaps.iter().cloned());
    let counts = json!({
        "events": buffer.len(),
        "gaps": gaps.len(),
        "dropped": buffer.dropped(),
        "returned": events.len(),
    });
    let source_states = json!({
        "device": if mode == OpsMode::Off { "down" } else { "live" },
        "host": "reported",
        "relay": if mode == OpsMode::Relay { "up" } else { "down" },
    });
    (
        axum::http::StatusCode::OK,
        Json(json!({
            "events": events,
            "frames": frames,
            "next": resume.new_cursor,
            "more": resume.more,
            "counts": counts,
            "source_states": source_states,
            "gaps": gaps,
            "rejected_cursor": resume.rejected_cursor,
            "redacted": redacted,
            "viewer": viewer.id,
        })),
    )
        .into_response()
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    params: Result<Query<QueryParams>, QueryRejection>,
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
    use super::*;

    fn row(seq: u64, kind: &str) -> Value {
        json!({
            "source": "device_journal", "boot": "b1", "seq": seq,
            "kind": kind, "ui_card": "agent_step", "run": "r1",
            "device": "dev-a", "args": "srm_secret"
        })
    }

    async fn body(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("query body is readable");
        serde_json::from_slice(&bytes).expect("query answers JSON")
    }

    #[tokio::test]
    async fn cursor_resume_returns_only_newer_rows_and_a_next_cursor() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=5 {
            buffer.push(&row(seq, "agent.step"));
        }
        let viewer = Viewer::default();
        let params = QueryParams {
            after: Some("ops:device_journal:-:b1:dev-a:2".to_owned()),
            ..QueryParams::default()
        };
        let value = body(answer(&buffer, OpsMode::Relay, &viewer, &params)).await;
        let seqs: Vec<u64> = value["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, vec![3, 4, 5]);
        assert_eq!(value["next"], "ops:device_journal:-:b1:dev-a:5");
        assert_eq!(value["rejected_cursor"], false);
        assert_eq!(value["redacted"], true);
        assert_eq!(value["events"][0]["args"], "***");
        assert_eq!(value["counts"]["events"], 5);
    }

    #[tokio::test]
    async fn behind_the_window_or_another_boot_is_an_explicit_gap() {
        let mut buffer = OpsBuffer::new();
        for seq in 8..=10 {
            buffer.push(&row(seq, "agent.step"));
        }
        let viewer = Viewer::default();
        let params = QueryParams {
            after: Some("ops:device_journal:-:b1:dev-a:2".to_owned()),
            ..QueryParams::default()
        };
        let value = body(answer(&buffer, OpsMode::Relay, &viewer, &params)).await;
        assert_eq!(value["gaps"][0]["reason"], "broadcast_lag");
        assert_eq!(value["gaps"][0]["from"], 3);
        assert_eq!(value["gaps"][0]["to"], 7);
        assert!(value["gaps"][0]["reread"].as_str().is_some());

        let params = QueryParams {
            after: Some("ops:device_journal:-:other-boot:dev-a:9".to_owned()),
            ..QueryParams::default()
        };
        let value = body(answer(&buffer, OpsMode::Relay, &viewer, &params)).await;
        assert_eq!(value["gaps"][0]["reason"], "journal_reset");
    }

    #[tokio::test]
    async fn malformed_cursor_is_refused_and_serves_no_snapshot() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&row(1, "agent.step"));
        let params = QueryParams {
            after: Some("not-a-cursor".to_owned()),
            ..QueryParams::default()
        };
        let value = body(answer(&buffer, OpsMode::Relay, &Viewer::default(), &params)).await;
        assert_eq!(value["rejected_cursor"], true);
        assert_eq!(value["events"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn filters_and_off_flag() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&row(1, "agent.step"));
        buffer.push(&row(2, "tool.failure"));
        let viewer = Viewer::default();
        let params = QueryParams {
            kind: Some("tool.failure".to_owned()),
            ..QueryParams::default()
        };
        let value = body(answer(&buffer, OpsMode::Relay, &viewer, &params)).await;
        assert_eq!(value["events"].as_array().unwrap().len(), 1);
        let value = body(answer(
            &buffer,
            OpsMode::Off,
            &viewer,
            &QueryParams::default(),
        ))
        .await;
        assert_eq!(value["error"], "ops_disabled");
    }
}
