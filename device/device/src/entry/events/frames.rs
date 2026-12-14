//! The frames a viewer receives: the SSE response the handler returns, the relay that writes
//! upstream chunks through, and the two frames the entry itself writes.
//!
//! Split from `entry/events.rs` (fourth cut). `super::*` brings the parent imports.

use super::*;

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
/// `fault` is the product's established stream-failure event name (not a new name in the
/// upstream vocabulary), and the `/events` page has no listener for it: it ignores the frame,
/// sees the close, and `EventSource` reconnects to a fresh snapshot.
fn end_frame(end: StreamEnd) -> Bytes {
    Bytes::from(format!(
        "event: fault\ndata: {{\"code\":\"{}\"}}\n\n",
        end.code()
    ))
}
