//! The CDP screencast session: one WebSocket, the start/ack/stop commands and the
//! parameters they put on the wire.
//!
//! Split from `ops_frames.rs` by cluster.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

use super::{FrameError, CDP_MAX_MESSAGE_BYTES};

/// One `Page.screencastFrame` event, still base64 as CDP delivered it.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct ScreencastFrame {
    pub session_id: String,
    pub data: String,
    pub metadata: Value,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub enum ScreencastEvent {
    Frame(ScreencastFrame),
    Error(String),
    Closed,
}

#[allow(dead_code)]
type FrameSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The CDP screencast session: one WebSocket, native resolution, `everyNthFrame: 1`. No fps cap
/// is applied here; the only step-downs come from [`FrameBudget`] or a failed CDP event.
#[allow(dead_code)]
pub struct Screencast {
    socket: FrameSocket,
    next_id: u64,
}

#[allow(dead_code)]
impl Screencast {
    /// Open the page endpoint and issue `Page.startScreencast`, waiting for its bounded reply.
    pub async fn start(
        url: &str,
        timeout: Duration,
        params: &ScreencastParams,
    ) -> Result<Self, FrameError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(CDP_MAX_MESSAGE_BYTES))
            .max_frame_size(Some(CDP_MAX_MESSAGE_BYTES));
        let timeout_ms = timeout.as_millis() as u64;
        let (mut socket, _) =
            tokio::time::timeout(timeout, connect_async_with_config(url, Some(config), true))
                .await
                .map_err(|_| FrameError::Timeout {
                    method: "connect",
                    timeout_ms,
                })?
                .map_err(|error| FrameError::WebSocket(error.to_string()))?;

        let payload = params.command(1);
        socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))?;
        let ack = tokio::time::timeout(timeout, Self::wait_for_reply(&mut socket, 1))
            .await
            .map_err(|_| FrameError::Timeout {
                method: "Page.startScreencast",
                timeout_ms,
            })??;
        if ack.get("error").is_some() {
            return Err(FrameError::Protocol(
                ack["error"]["message"]
                    .as_str()
                    .unwrap_or("Page.startScreencast refused")
                    .to_owned(),
            ));
        }

        Ok(Self { socket, next_id: 2 })
    }

    async fn wait_for_reply(socket: &mut FrameSocket, id: u64) -> Result<Value, FrameError> {
        loop {
            let message = socket
                .next()
                .await
                .ok_or_else(|| FrameError::WebSocket("the browser closed CDP".to_owned()))?
                .map_err(|error| FrameError::WebSocket(error.to_string()))?;
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => {
                    return Err(FrameError::WebSocket("the browser closed CDP".to_owned()))
                }
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {
                    continue
                }
            };
            if text.len() > CDP_MAX_MESSAGE_BYTES {
                return Err(FrameError::Protocol("CDP message too large".to_owned()));
            }
            let value: Value = serde_json::from_str(text.as_str())
                .map_err(|error| FrameError::Protocol(format!("CDP is not JSON: {error}")))?;
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(value);
            }
        }
    }

    /// CDP requires an ack per frame; without it Chromium stops emitting.
    pub async fn ack(&mut self, session_id: &str) -> Result<(), FrameError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "id": id,
            "method": "Page.screencastFrameAck",
            "params": { "sessionId": session_id },
        });
        self.socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))
    }

    /// Stop the stream cleanly; a dropped socket would leave Chromium emitting into nobody.
    pub async fn stop(&mut self) -> Result<(), FrameError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({ "id": id, "method": "Page.stopScreencast", "params": {} });
        self.socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))
    }
}

/// The exact CDP command the native-resolution, uncapped stream uses. Kept as a struct so the
/// test can assert the wire parameters without opening a real browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct ScreencastParams {
    pub format: &'static str,
    pub quality: u8,
    pub max_width: u32,
    pub max_height: u32,
    pub every_nth_frame: u32,
}

impl Default for ScreencastParams {
    fn default() -> Self {
        Self {
            format: "jpeg",
            quality: 80,
            max_width: 0,
            max_height: 0,
            every_nth_frame: 1,
        }
    }
}

#[allow(dead_code)]
impl ScreencastParams {
    pub fn command(self, id: u64) -> Value {
        json!({
            "id": id,
            "method": "Page.startScreencast",
            "params": {
                "format": self.format,
                "quality": self.quality,
                "maxWidth": self.max_width,
                "maxHeight": self.max_height,
                "everyNthFrame": self.every_nth_frame,
            },
        })
    }
}
