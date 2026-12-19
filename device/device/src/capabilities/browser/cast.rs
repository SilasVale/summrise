//! Screencast frames: the per-target stream task and the limits it reads.
//!
//! Split out of `capabilities::browser` as a pure move; the parent keeps `CastFrame`
//! and re-exports the two public caps so every existing path keeps working.

use super::*;

/// How long `cast` waits for a frame after the screencast starts, and how often it looks.
pub(super) const CAST_WAIT_MS: u64 = 2_000;
pub(super) const CAST_POLL_MS: u64 = 20;

/// Read frames for one page endpoint until the stream is stopped, the page goes away, or nobody has
/// asked for `CAST_IDLE_MS`.
///
/// Chrome requires an ack for every frame; without one it stops sending, so the ack is part of the
/// loop rather than a courtesy.
pub(super) async fn run_cast(
    url: String,
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    stop: Arc<tokio::sync::Notify>,
    asked_at_ms: Arc<AtomicU64>,
    notify: Arc<tokio::sync::Notify>,
) {
    let Ok(mut client) = CdpClient::connect(&url).await else {
        return;
    };
    if client.command("Page.enable", json!({})).await.is_err() {
        return;
    }
    let started = client
        .command(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 60,
                "maxWidth": 1280,
                "maxHeight": 800,
                "everyNthFrame": 1,
            }),
        )
        .await;
    if started.is_err() {
        return;
    }
    loop {
        // Frames that landed while an ack was awaited were parked in the client's buffer by
        // `command`: they were never shown and never acked, and an unacked frame is one Chrome is
        // waiting on. Drain them first, then ack each.
        let parked: Vec<Value> = {
            let mut parked = Vec::new();
            let mut keep = std::collections::VecDeque::new();
            while let Some(message) = client.events.pop_front() {
                if event_name(&message) == Some("Page.screencastFrame") {
                    parked.push(message);
                } else {
                    keep.push_back(message);
                }
            }
            client.events = keep;
            parked
        };
        for message in parked {
            if let Some(frame) = frame_from(&message) {
                *latest
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(frame);
                notify.notify_one();
            }
            let session = message["params"]["sessionId"].as_i64().unwrap_or(0);
            if client
                .command("Page.screencastFrameAck", json!({ "sessionId": session }))
                .await
                .is_err()
            {
                return;
            }
        }
        // The wait is bounded so the idle check runs even when Chrome sends nothing: a static page
        // produces no frames, and without this the task would block on the socket forever.
        let waited = tokio::select! {
            _ = stop.notified() => break,
            waited = tokio::time::timeout(Duration::from_millis(CAST_POLL_MS * 50), client.next_message()) => waited,
        };
        match waited {
            Ok(Ok(message)) => {
                if event_name(&message) == Some("Page.screencastFrame") {
                    if let Some(frame) = frame_from(&message) {
                        *latest
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(frame);
                        notify.notify_one();
                    }
                    let session = message["params"]["sessionId"].as_i64().unwrap_or(0);
                    // The ack keeps Chrome sending; a failed one ends the stream below.
                    if client
                        .command("Page.screencastFrameAck", json!({ "sessionId": session }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            // A closed socket ends the stream; a quiet second is just no painting.
            Ok(Err(_)) => break,
            Err(_) => {}
        }
        if now_unix_ms().saturating_sub(asked_at_ms.load(Ordering::Relaxed)) > CAST_IDLE_MS {
            break;
        }
    }
    let _ = client.command("Page.stopScreencast", json!({})).await;
}

/// One `Page.screencastFrame` event as a frame, or `None` when it is not one this build can hand to
/// a caller (no data, not a JPEG, or larger than [`CAST_MAX_BYTES`]).
fn frame_from(message: &Value) -> Option<CastFrame> {
    let params = message.get("params")?;
    let data = params.get("data")?.as_str()?;
    // A JPEG's base64 starts with the three bytes FF D8 FF.
    if data.len() > CAST_MAX_BYTES || !data.starts_with("/9j/") {
        return None;
    }
    let metadata = params.get("metadata");
    Some(CastFrame {
        data: data.to_owned(),
        width: metadata
            .and_then(|meta| meta.get("deviceWidth"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        height: metadata
            .and_then(|meta| meta.get("deviceHeight"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        at_ms: now_unix_ms(),
    })
}

pub(super) fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
