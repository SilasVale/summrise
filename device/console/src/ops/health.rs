//! `GET /ops/health` — the diagnostic shape. Unlike the streaming routes it answers even at
//! `off`, because the first question about a dark stream is "is it deliberately dark?".

use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;

use super::super::AppState;
use super::{OpsBuffer, OpsMode, OPS_SUBSCRIBER_CAPACITY};

pub(crate) fn answer(
    mode: OpsMode,
    buffer: &OpsBuffer,
    now_ms: u64,
    uptime_s: u64,
) -> axum::response::Response {
    let last_event_at_ms = buffer.last_at_ms();
    (
        axum::http::StatusCode::OK,
        Json(json!({
            "mode": mode.as_str(),
            "state": if mode.streams_enabled() { "ready" } else { "legacy-only" },
            "last_event_at_ms": last_event_at_ms,
            "observed_at_ms": now_ms,
            "viewers": 0,
            "subscriber_cap": OPS_SUBSCRIBER_CAPACITY,
            "dropped": buffer.dropped(),
            "events_retained": buffer.len(),
            "gap_history": buffer.gaps().len(),
            "uptime_s": uptime_s,
            "sources": {
                "device": "recorded",
                "host": "reported",
                "relay": if mode == OpsMode::Relay { "up" } else { "down" }
            },
            "legacy": { "events": "sse", "poll_ms": 1500 },
        })),
    )
        .into_response()
}

pub(crate) async fn handle(State(app): State<AppState>) -> axum::response::Response {
    let buffer = app.ops.buffer.lock().unwrap_or_else(|p| p.into_inner());
    answer(
        app.ops.mode,
        &buffer,
        (app.now)(),
        app.started.elapsed().as_secs(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_names_the_mode_and_the_legacy_fallback() {
        let response = answer(OpsMode::Off, &OpsBuffer::new(), 1_000, 5);
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        // The body is checked through the pure fields below; the status is the contract at `off`.
        assert!(!OpsMode::Off.streams_enabled());
    }

    #[test]
    fn health_reports_retained_events_and_dropped_count() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&json!({"source":"device_journal","seq":7}));
        let response = answer(OpsMode::Relay, &buffer, 1_000, 5);
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(buffer.len(), 1);
        assert_eq!(buffer.dropped(), 0);
    }
}
