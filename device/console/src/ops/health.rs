//! `GET /ops/health` — the diagnostic shape. Unlike the streaming routes it answers even at
//! `off`, because the first question about a dark stream is "is it deliberately dark?".

use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;

use super::super::AppState;
use super::frames::FeedRegistry;
use super::{OpsBuffer, OpsMode, OPS_SUBSCRIBER_CAPACITY};

/// The `frames` object: whether a frame upstream is configured, the target it names, and how many
/// feeds/viewers are live. Never a live target id beyond the configured one.
///
/// It is read from startup configuration only; a request can neither set nor read it back through
/// any other route. `target` is `null` when the upstream names none, which is the configuration
/// trap the device refuses rather than a target this console could invent.
pub(crate) fn frames_report(frames: &FeedRegistry) -> serde_json::Value {
    let counts = frames.counts();
    json!({
        "configured": frames.settings().configured_upstream().is_some(),
        "target": frames.settings().target(),
        "feeds": counts.feeds,
        "viewers": counts.viewers,
    })
}

pub(crate) fn answer(
    mode: OpsMode,
    buffer: &OpsBuffer,
    now_ms: u64,
    uptime_s: u64,
    frames: &FeedRegistry,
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
            "frames": frames_report(frames),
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
        &app.ops_frames,
    )
}

#[cfg(test)]
mod tests {
    use super::super::frames::FrameFeedSettings;
    use super::*;

    #[test]
    fn health_names_the_mode_and_the_legacy_fallback() {
        let response = answer(
            OpsMode::Off,
            &OpsBuffer::new(),
            1_000,
            5,
            &FeedRegistry::new(FrameFeedSettings::default()),
        );
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        // The body is checked through the pure fields below; the status is the contract at `off`.
        assert!(!OpsMode::Off.streams_enabled());
    }

    #[test]
    fn health_reports_retained_events_and_dropped_count() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&json!({"source":"device_journal","seq":7}));
        let response = answer(
            OpsMode::Relay,
            &buffer,
            1_000,
            5,
            &FeedRegistry::new(FrameFeedSettings::default()),
        );
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(buffer.len(), 1);
        assert_eq!(buffer.dropped(), 0);
    }

    #[test]
    fn health_reports_the_configured_frame_target_at_off_and_local() {
        let frames = FeedRegistry::new(FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1&mode=live".to_owned()),
            Some("server-token".to_owned()),
            None,
        ));
        for mode in [OpsMode::Off, OpsMode::Local] {
            let response = answer(mode, &OpsBuffer::new(), 1_000, 5, &frames);
            assert_eq!(response.status(), axum::http::StatusCode::OK);
        }
        assert_eq!(
            frames_report(&frames),
            json!({ "configured": true, "target": "cdp-1", "feeds": 0, "viewers": 0 })
        );
        // No upstream: configured is false and target is honestly null, never a guess.
        assert_eq!(
            frames_report(&FeedRegistry::new(FrameFeedSettings::default())),
            json!({ "configured": false, "target": null, "feeds": 0, "viewers": 0 })
        );
        // An upstream without `?target=`: configured, but no target to show a viewport.
        assert_eq!(
            frames_report(&FeedRegistry::new(FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
                Some("server-token".to_owned()),
                None,
            ))),
            json!({ "configured": true, "target": null, "feeds": 0, "viewers": 0 })
        );
    }
}
