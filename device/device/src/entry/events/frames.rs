//! The page-facing SSE frames the hub entry's `/events` writes, and the response body that
//! serves them.
//!
//! The wire is the page's preserved vocabulary: `snapshot` (`{"lines":[],"running":[]}`),
//! `device` (`{"device_event":{"device":"<64-hex>","event":<journal Envelope>}}`), `reset`
//! (`{"device":..,"snapshot_seq":..,"lost":{"from":..,"to":..}}`), `lagged`, and the `fault`
//! terminal. `activity`/`started`/`finished`/`fleet`/`token` are no longer emitted — the page
//! keeps listening for them and simply never receives them. `device` and `reset` carry
//! `id: ev1.<cursor map after that frame>`; the snapshot carries no id.
//!
//! The relay half is [`sse_response`]: it writes each chunk the merged source produced, turns a
//! viewer that fell behind into the page's `lagged` frame, and a real feed end into one `fault`.

use std::convert::Infallible;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use serde_json::json;

use summrise_bus::Envelope;

use super::cursor::FleetCursor;
use super::wire::FollowReset;
use crate::entry::stream::{FeedEvent, StreamEnd, Viewer};

/// A comment frame written when the merged feed is quiet, so a proxy does not drop a live
/// stream. The merged source writes its own keep-alives at the same cadence; this is the
/// backstop for a source that stops producing without ending.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// The snapshot the page opens every connection with: no lines and no running calls, no `id`.
/// The page then builds its list from the `device` frames that follow.
pub(crate) fn snapshot_frame() -> Vec<u8> {
    b"event: snapshot\ndata: {\"lines\":[],\"running\":[]}\n\n".to_vec()
}

/// One keep-alive comment for the merged feed.
pub(crate) fn keepalive_frame() -> Vec<u8> {
    b": keep-alive\n\n".to_vec()
}

/// One `device` frame: a journal row verbatim inside the page's `device_event` envelope, with
/// the composite cursor map after this row in `id:`. A row from the opening bounded tail also
/// carries `"replay": true`: it is recent history the activity rail may draw, not a live fact
/// the AI task/call state should be rebuilt from.
pub(crate) fn device_frame(
    device: &str,
    envelope: &Envelope,
    cursor: &FleetCursor,
    replay: bool,
) -> Vec<u8> {
    let id = cursor.id_after(device);
    let mut body = json!({
        "device_event": { "device": device, "event": envelope },
    });
    if replay {
        body["replay"] = json!(true);
    }
    let data = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_owned());
    sse_event("device", Some(&id), &data)
}

/// One `reset` frame: the lost range for one device, with the composite cursor map advanced to
/// the snapshot sequence in `id:`.
pub(crate) fn reset_frame(device: &str, reset: &FollowReset, cursor: &FleetCursor) -> Vec<u8> {
    let id = cursor.id_after(device);
    let data = serde_json::to_string(&json!({
        "device": device,
        "snapshot_seq": reset.snapshot_seq,
        "lost": { "from": reset.lost_from, "to": reset.lost_to },
    }))
    .unwrap_or_else(|_| "{}".to_owned());
    sse_event("reset", Some(&id), &data)
}

/// Render one named event with an optional `id:` line and one `data:` line.
fn sse_event(event: &str, id: Option<&str>, data: &str) -> Vec<u8> {
    let mut text = String::with_capacity(event.len() + data.len() + 32);
    text.push_str("event: ");
    text.push_str(event);
    text.push('\n');
    if let Some(id) = id {
        text.push_str("id: ");
        text.push_str(id);
        text.push('\n');
    }
    text.push_str("data: ");
    text.push_str(data);
    text.push_str("\n\n");
    text.into_bytes()
}

/// One viewer's frames as the SSE response body.
pub(crate) fn sse_response(viewer: Viewer) -> Response {
    let frames = futures_util::stream::unfold(
        Relay {
            viewer,
            done: false,
        },
        |mut relay| async move {
            if relay.done {
                return None;
            }
            let bytes = match tokio::time::timeout(KEEP_ALIVE, relay.viewer.next()).await {
                Err(_quiet) => Bytes::from_static(b": keep-alive\n\n"),
                Ok(Some(FeedEvent::Chunk(chunk))) => Bytes::copy_from_slice(&chunk),
                Ok(Some(FeedEvent::Lagged(dropped))) => lagged_frame(dropped),
                Ok(Some(FeedEvent::End(end))) => {
                    relay.done = true;
                    end_frame(end)
                }
                Ok(None) => return None,
            };
            Some((Ok::<Bytes, Infallible>(bytes), relay))
        },
    );
    let mut response = Response::new(Body::from_stream(frames));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        axum::http::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

/// The relay's per-viewer state: the viewer, and whether its terminal frame was written.
struct Relay {
    viewer: Viewer,
    done: bool,
}

/// The one frame a viewer that fell behind receives: the page's own `lagged` event with the
/// number of rows dropped for this viewer alone (U-C36-11 A, pinned as `{"dropped": n}`).
fn lagged_frame(dropped: usize) -> Bytes {
    Bytes::from(format!(
        "event: lagged\ndata: {{\"dropped\":{dropped}}}\n\n"
    ))
}

/// The one terminal frame written after [`FeedEvent::End`], then the body closes.
///
/// The `/events` page has no listener for `fault`: it ignores the frame, sees the close, and
/// `EventSource` reconnects to a fresh snapshot. A node failure is not a feed end, so this is
/// only written when the entry's own merged source ends.
fn end_frame(end: StreamEnd) -> Bytes {
    Bytes::from(format!(
        "event: fault\ndata: {{\"code\":\"{}\"}}\n\n",
        end.code()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(seq: u64) -> Envelope {
        Envelope {
            v: 1,
            plane: summrise_bus::Plane::Control,
            seq,
            ts: "2026-12-15T12:00:00Z".to_owned(),
            kind: "call.finished".to_owned(),
            subject: None,
            trace: Some(json!({ "call": "c-1" })),
            payload: json!({ "tool": "state.get", "ok": true }),
        }
    }

    #[test]
    fn the_snapshot_is_the_preserved_wire_with_no_id() {
        let text = String::from_utf8(snapshot_frame()).expect("utf-8");
        assert_eq!(
            text,
            "event: snapshot\ndata: {\"lines\":[],\"running\":[]}\n\n"
        );
        assert!(!text.contains("id:"));
    }

    #[test]
    fn a_device_frame_carries_the_verbatim_envelope_and_the_updated_cursor_id() {
        let device = "ab".repeat(32);
        let mut cursor = FleetCursor::new();
        cursor.set(&device, 9);
        let text =
            String::from_utf8(device_frame(&device, &envelope(10), &cursor, false)).expect("utf-8");
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("event: device"));
        let id = lines.next().expect("the id line");
        assert_eq!(id, format!("id: {}", cursor.id_after(&device)));
        assert!(id.starts_with("id: ev1."));
        let data = lines
            .next()
            .expect("the data line")
            .strip_prefix("data: ")
            .expect("data prefix");
        let value: serde_json::Value = serde_json::from_str(data).expect("json data");
        assert_eq!(value["device_event"]["device"], device);
        assert_eq!(value["device_event"]["event"]["seq"], 10);
        assert_eq!(value["device_event"]["event"]["type"], "call.finished");
        assert_eq!(
            value["device_event"]["event"]["payload"]["tool"],
            "state.get"
        );
        assert!(
            value.get("replay").is_none(),
            "a live row carries no replay flag"
        );
        assert!(text.ends_with("\n\n"));
    }

    #[test]
    fn a_replayed_tail_row_is_marked_as_history() {
        let device = "ab".repeat(32);
        let mut cursor = FleetCursor::new();
        cursor.set(&device, 3);
        let text =
            String::from_utf8(device_frame(&device, &envelope(4), &cursor, true)).expect("utf-8");
        let data = text
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("a data line");
        let value: serde_json::Value = serde_json::from_str(data).expect("json data");
        assert_eq!(value["replay"], true);
        assert_eq!(value["device_event"]["event"]["seq"], 4);
        assert_eq!(value["device_event"]["event"]["type"], "call.finished");
    }

    #[test]
    fn a_reset_frame_is_the_page_shape_with_the_snapshot_cursor_id() {
        let device = "cd".repeat(32);
        let mut cursor = FleetCursor::new();
        cursor.set(&device, 11);
        let reset = FollowReset {
            snapshot_seq: 11,
            lost_from: 5,
            lost_to: 11,
        };
        let text = String::from_utf8(reset_frame(&device, &reset, &cursor)).expect("utf-8");
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("event: reset"));
        assert_eq!(
            lines.next(),
            Some(format!("id: {}", cursor.id_after(&device)).as_str())
        );
        let data: serde_json::Value = serde_json::from_str(
            lines
                .next()
                .expect("data")
                .strip_prefix("data: ")
                .expect("data"),
        )
        .expect("json");
        assert_eq!(data["device"], device);
        assert_eq!(data["snapshot_seq"], 11);
        assert_eq!(data["lost"]["from"], 5);
        assert_eq!(data["lost"]["to"], 11);
    }
}
