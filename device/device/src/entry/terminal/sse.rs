//! The SSE half of the terminal stream: one viewer's frames as the response body, the relay
//! state, and the terminal frames the entry synthesizes.
//!
//! Extracted from `terminal.rs`. The handler and the tests import `sse_response` from the
//! parent, so the path stays the same.

use super::*;

/// One viewer's frames as the SSE response body.
pub(super) fn sse_response(viewer: Viewer) -> Response {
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
                Ok(Some(FeedEvent::Lagged(_dropped))) => {
                    // U-C36-11 A for terminal: one fault, then this viewer's stream closes. The
                    // page keeps the cursor it already shows and reconnects from there.
                    relay.done = true;
                    fault_frame("entry_stream_limit", StatusCode::SERVICE_UNAVAILABLE)
                }
                Ok(Some(FeedEvent::End(end))) => {
                    relay.done = true;
                    match end_frame(end) {
                        Some(frame) => frame,
                        None => return None,
                    }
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

/// The relay's per-viewer state: the viewer, and whether its stream is finished.
pub(super) struct Relay {
    viewer: Viewer,
    done: bool,
}

/// The entry's own terminal frame for an ending the upstream did not describe.
///
/// `None` for a clean upstream end and for `ClientGone`: the upstream's own `end`/`fault` block
/// (if it wrote one) was relayed byte for byte already, and a second terminal frame would be a
/// double ending. With U-C36-6 on the verbatim branch the entry does not parse the upstream's
/// event shapes, so it cannot tell whether one was written; the page reconnects at its cursor
/// when a stream closes without a terminal event.
pub(super) fn end_frame(end: StreamEnd) -> Option<Bytes> {
    let (sentence, status) = match end {
        StreamEnd::UpstreamEnd | StreamEnd::ClientGone => return None,
        StreamEnd::UpstreamError => ("entry_upstream_unavailable", StatusCode::BAD_GATEWAY),
        StreamEnd::Idle => ("entry_upstream_timeout", StatusCode::GATEWAY_TIMEOUT),
        StreamEnd::Budget => ("entry_stream_limit", StatusCode::SERVICE_UNAVAILABLE),
    };
    Some(fault_frame(sentence, status))
}

/// One `fault` frame in the shape the page's terminal stream listens for (`{sentence, status}`).
pub(super) fn fault_frame(sentence: &str, status: StatusCode) -> Bytes {
    Bytes::from(format!(
        "event: fault\ndata: {{\"sentence\":\"{sentence}\",\"status\":{}}}\n\n",
        status.as_u16()
    ))
}
