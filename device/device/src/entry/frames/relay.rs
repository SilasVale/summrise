//! The viewer relay: the write seam, the bidirectional relay loop and the browser-text
//! handling with its switch-rate ack.

use std::time::Instant;

use axum::extract::ws::{close_code, CloseFrame, Message};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{json, Value};
use summrise_protocol::{EntryStreamUp, ENTRY_CALL_VERSION};

use crate::console_entry::StreamUp;
use crate::entry::stream::{FeedEvent, Viewer};
use crate::entry::upstream::UpstreamError;
use crate::entry::ws::{client_message, ClientMessage, SwitchLimiter, SWITCH_MIN_INTERVAL};

/// The write half the relay loop sends browser messages through: exactly the S1 seam's shape
/// ([`StreamUp::write`]), so the loop never invents an id or a frame of its own.
///
/// [`StreamUp`] is the only production implementation. The tests implement it to capture the
/// frames: minting a real `StreamUp` means installing the process link, one global cell every
/// test in this crate shares, and a test must never race another's link.
pub(crate) trait UpstreamWrite {
    /// Write one upstream frame on this stream's own id.
    fn send_up(
        &self,
        up: EntryStreamUp,
    ) -> impl std::future::Future<Output = Result<(), UpstreamError>> + Send;
}

impl UpstreamWrite for StreamUp {
    fn send_up(
        &self,
        up: EntryStreamUp,
    ) -> impl std::future::Future<Output = Result<(), UpstreamError>> + Send {
        self.write(up)
    }
}

/// One viewer's bidirectional relay: feed events out as WS text, browser text in as upstream
/// frames, until either half ends. Dropping this future drops the viewer (and its cap slot).
pub(crate) async fn serve_viewer<S, W>(
    socket: S,
    mut viewer: Viewer,
    up: Option<W>,
    mut limiter: SwitchLimiter,
    clock: impl Fn() -> Instant,
) where
    S: futures_util::Sink<Message, Error = axum::Error>
        + futures_util::Stream<Item = Result<Message, axum::Error>>
        + Unpin,
    W: UpstreamWrite,
{
    let (mut sink, mut incoming) = socket.split();
    loop {
        tokio::select! {
            message = incoming.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    if !relay_text(text, up.as_ref(), &mut limiter, clock(), &mut sink).await {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                // Binary, ping and pong frames are not the page's control channel: ignored,
                // and the socket stays open.
                Some(Ok(_)) => {}
            },
            event = viewer.next() => match event {
                Some(FeedEvent::Chunk(chunk)) => {
                    // Upstream chunks are JSON text; a non-UTF-8 one cannot become a WS text
                    // frame, and the entry invents no gap or error frame for it: just end.
                    let Ok(text) = String::from_utf8(chunk.to_vec()) else {
                        break;
                    };
                    if sink.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                // The feed already dropped this viewer's oldest rows; the entry writes no
                // event name of its own for that (GU-N7-4).
                Some(FeedEvent::Lagged(_)) => {}
                Some(FeedEvent::End(_)) => {
                    // One normal Close, exactly once, then nothing more is written.
                    let _ = sink
                        .send(Message::Close(Some(CloseFrame {
                            code: close_code::NORMAL,
                            reason: "stream ended".into(),
                        })))
                        .await;
                    break;
                }
                None => break,
            },
        }
    }
}

/// Handle one browser text message: the size bound, the one `target` peek with its switch
/// bound, then one verbatim upstream frame.
///
/// Returns false when the loop must terminate: the upstream write half is closed, and the relay
/// never retries or buffers.
async fn relay_text<W, K>(
    text: String,
    up: Option<&W>,
    limiter: &mut SwitchLimiter,
    now: Instant,
    sink: &mut K,
) -> bool
where
    W: UpstreamWrite,
    K: futures_util::Sink<Message, Error = axum::Error> + Unpin,
{
    let text = match client_message(text) {
        ClientMessage::Forward(text) => text,
        // The closed size refusal (`entry_body_too_large`): nothing is forwarded and the socket
        // stays open, so the next message is still handled.
        ClientMessage::Refuse("entry_body_too_large") => return true,
        ClientMessage::Refuse(_) => return true,
    };
    // Only the stream's opener holds the write half; a later viewer is receive-only.
    let Some(up) = up else { return true };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        // Not JSON: the console's closed set would ignore it, so the entry drops it silently
        // and keeps the socket.
        return true;
    };
    if value.get("target").and_then(Value::as_str).is_some() && !limiter.try_switch(now) {
        // Zero forward inside the one-second window, with the console's own refusal ack
        // (GU-N7-3). A failed ack write is the socket's end, handled by the caller's next send.
        let ack = switch_refusal_ack();
        let _ = sink.send(Message::Text(ack.to_string())).await;
        return true;
    }
    let frame = EntryStreamUp {
        v: ENTRY_CALL_VERSION,
        body: value,
    };
    up.send_up(frame).await.is_ok()
}

/// The console's refusal ack for a target switch inside the one-second window, mirrored
/// verbatim so a page sees one shape whichever end applied the bound (GU-N7-3).
pub(crate) fn switch_refusal_ack() -> Value {
    json!({
        "control": "target",
        "applied": false,
        "reason": "target_switch_rate_limited",
        "next": {
            "action": "wait_and_retry",
            "hint": "a target switch may start a new cast on the device; wait a second and send the same switch again",
            "retry_after_ms": SWITCH_MIN_INTERVAL.as_millis() as u64,
        },
    })
}
