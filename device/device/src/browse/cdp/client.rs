//! The CDP WebSocket client: id-correlated commands with whole-round-trip deadlines.
//!
//! A pure move from `browse/cdp.rs`: [`CdpClient`] owns one browser-level
//! WebSocket, buffers events while a command is in flight, and enforces each
//! command's deadline over the whole round trip. The message types and the
//! reply parsers stay in the parent module.
//!
//! Visibility note: the parent re-exports [`CdpClient`], so its path is
//! unchanged.

use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

use super::{
    nested_opt_string, nested_string, parse_box, string_field, AxBox, AxNode, CdpError, EvalValue,
    NavigateResult, CDP_MAX_MESSAGE_BYTES, MAX_BUFFERED_EVENTS,
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A minimal, deadline-bounded CDP client.
pub struct CdpClient {
    socket: Socket,
    next_id: u64,
    events: VecDeque<Value>,
}

impl CdpClient {
    /// Connect to a browser-level debugger endpoint.
    pub async fn connect(url: &str, timeout: Duration) -> Result<Self, CdpError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(CDP_MAX_MESSAGE_BYTES))
            .max_frame_size(Some(CDP_MAX_MESSAGE_BYTES));
        let connect = connect_async_with_config(url, Some(config), true);
        let timeout_ms = timeout.as_millis() as u64;
        let (socket, _) = tokio::time::timeout(timeout, connect)
            .await
            .map_err(|_| CdpError::Timeout {
                method: "connect".to_owned(),
                timeout_ms,
            })?
            .map_err(|error| CdpError::WebSocket(error.to_string()))?;
        Ok(Self {
            socket,
            next_id: 1,
            events: VecDeque::new(),
        })
    }

    /// Send one JSON-RPC command and return its `result`, ignoring events until the matching id.
    /// `session` is the flattened session id for page commands; browser commands pass `None`.
    pub async fn command(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        // Clipboard access and permission grants are not part of this capability, and are refused
        // here rather than left to a future caller to remember. The browser never sees the frame.
        if method.starts_with("Clipboard.") || method == "Browser.grantPermissions" {
            return Err(CdpError::Protocol {
                method: method.to_owned(),
                message: "clipboard_refused: clipboard is not available to the browse broker"
                    .to_owned(),
            });
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut payload = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            payload
                .as_object_mut()
                .expect("the payload is an object literal")
                .insert("sessionId".to_owned(), Value::String(session.to_owned()));
        }

        let round_trip = async {
            self.socket
                .send(Message::text(payload.to_string()))
                .await
                .map_err(|error| CdpError::WebSocket(error.to_string()))?;
            loop {
                let message = self.next_message().await?;
                if message.get("id").and_then(Value::as_u64) != Some(id) {
                    if let Some(name) = message.get("method").and_then(Value::as_str) {
                        if !name.is_empty() && self.events.len() < MAX_BUFFERED_EVENTS {
                            self.events.push_back(message);
                        }
                    }
                    continue;
                }
                if let Some(error) = message.get("error") {
                    let text = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the browser gave no message");
                    return Err(CdpError::Protocol {
                        method: method.to_owned(),
                        message: text.to_owned(),
                    });
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
        };

        let timeout_ms = timeout.as_millis() as u64;
        tokio::time::timeout(timeout, round_trip)
            .await
            .map_err(|_| CdpError::Timeout {
                method: method.to_owned(),
                timeout_ms,
            })?
    }

    /// The next JSON message. Ping/pong/frame frames are tungstenite's, not CDP's.
    async fn next_message(&mut self) -> Result<Value, CdpError> {
        loop {
            let Some(message) = self.socket.next().await else {
                return Err(CdpError::WebSocket(
                    "the browser closed the CDP connection".to_owned(),
                ));
            };
            match message.map_err(|error| CdpError::WebSocket(error.to_string()))? {
                Message::Text(text) => {
                    if text.len() > CDP_MAX_MESSAGE_BYTES {
                        return Err(CdpError::MessageTooLarge {
                            bytes: text.len(),
                            max: CDP_MAX_MESSAGE_BYTES,
                        });
                    }
                    return serde_json::from_str(text.as_str()).map_err(|error| {
                        CdpError::Protocol {
                            method: "the CDP frame".to_owned(),
                            message: format!("the reply is not JSON: {error}"),
                        }
                    });
                }
                Message::Close(_) => {
                    return Err(CdpError::WebSocket(
                        "the browser closed the CDP connection".to_owned(),
                    ));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) | Message::Binary(_) => {}
            }
        }
    }

    /// `Target.createBrowserContext` — an isolated cookie/storage jar inside the one process.
    pub async fn create_browser_context(&mut self, t: Duration) -> Result<String, CdpError> {
        let result = self
            .command("Target.createBrowserContext", json!({}), None, t)
            .await?;
        string_field(&result, "browserContextId", "Target.createBrowserContext")
    }

    /// `Target.createTarget` — one page, optionally in a browser context.
    pub async fn create_target(
        &mut self,
        url: &str,
        context: Option<&str>,
        t: Duration,
    ) -> Result<String, CdpError> {
        let mut params = json!({ "url": url });
        if let Some(context) = context {
            params
                .as_object_mut()
                .expect("the params are an object literal")
                .insert(
                    "browserContextId".to_owned(),
                    Value::String(context.to_owned()),
                );
        }
        let result = self.command("Target.createTarget", params, None, t).await?;
        string_field(&result, "targetId", "Target.createTarget")
    }

    /// `Target.attachToTarget` with `flatten: true`, giving a session id for page commands.
    pub async fn attach(&mut self, target_id: &str, t: Duration) -> Result<String, CdpError> {
        let result = self
            .command(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                None,
                t,
            )
            .await?;
        string_field(&result, "sessionId", "Target.attachToTarget")
    }

    /// `Target.disposeBrowserContext` — deletes the context's storage with it.
    pub async fn dispose_context(&mut self, context: &str, t: Duration) -> Result<(), CdpError> {
        self.command(
            "Target.disposeBrowserContext",
            json!({ "browserContextId": context }),
            None,
            t,
        )
        .await
        .map(|_| ())
    }

    /// `Target.closeTarget` — closes one page without tearing down the browser.
    pub async fn close_target(&mut self, target: &str, t: Duration) -> Result<(), CdpError> {
        self.command("Target.closeTarget", json!({ "targetId": target }), None, t)
            .await
            .map(|_| ())
    }

    /// Deny downloads for one page before it ever sees a navigation. With `behavior: deny` Chrome
    /// refuses the download instead of writing a file into the broker's profile.
    pub async fn deny_downloads(&mut self, session: &str, t: Duration) -> Result<(), CdpError> {
        self.command(
            "Page.setDownloadBehavior",
            json!({ "behavior": "deny" }),
            Some(session),
            t,
        )
        .await
        .map(|_| ())
    }

    /// True when a download-begin event arrived while CDP commands were in flight.
    pub fn download_seen(&self) -> bool {
        self.events.iter().any(|event| {
            matches!(
                event.get("method").and_then(Value::as_str),
                Some(
                    "Browser.downloadWillBegin"
                        | "Page.downloadWillBegin"
                        | "Browser.downloadProgress"
                )
            )
        })
    }

    /// Navigate a flattened session. An `errorText` or a download is reported, not thrown.
    pub async fn navigate(
        &mut self,
        session: &str,
        url: &str,
        t: Duration,
    ) -> Result<NavigateResult, CdpError> {
        let result = self
            .command("Page.navigate", json!({ "url": url }), Some(session), t)
            .await?;
        Ok(NavigateResult {
            error: result
                .get("errorText")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            download: result
                .get("isDownload")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || self.download_seen(),
        })
    }

    /// `Page.stopLoading`, the first half of the deadline recovery in design §4.
    pub async fn stop_loading(&mut self, session: &str, t: Duration) -> Result<(), CdpError> {
        self.command("Page.stopLoading", json!({}), Some(session), t)
            .await
            .map(|_| ())
    }

    /// `Accessibility.getFullAXTree`, mapped to the broker's small `{role,name,ref,box}` shape.
    pub async fn ax_tree(&mut self, session: &str, t: Duration) -> Result<Vec<AxNode>, CdpError> {
        let result = self
            .command("Accessibility.getFullAXTree", json!({}), Some(session), t)
            .await?;
        let mut nodes = Vec::new();
        if let Some(list) = result.get("nodes").and_then(Value::as_array) {
            for entry in list {
                let backend = entry
                    .get("backendDOMNodeId")
                    .or_else(|| entry.get("backendNodeId"))
                    .and_then(Value::as_u64);
                let fallback = entry.get("nodeId").and_then(Value::as_u64);
                let reference = backend
                    .or(fallback)
                    .map(|id| format!("r{id}"))
                    .unwrap_or_default();
                nodes.push(AxNode {
                    role: nested_string(entry, "role"),
                    name: nested_string(entry, "name"),
                    value: nested_opt_string(entry, "value"),
                    reference,
                    box_: parse_box(entry.get("box")),
                });
            }
        }
        Ok(nodes)
    }

    /// `DOM.getBoxModel`, so an a11y `ref` becomes real coordinates for `Input`.
    pub async fn box_for_ref(
        &mut self,
        session: &str,
        reference: &str,
        t: Duration,
    ) -> Result<AxBox, CdpError> {
        let id = reference
            .strip_prefix('r')
            .and_then(|rest| rest.parse::<u64>().ok())
            .ok_or_else(|| CdpError::Protocol {
                method: "the a11y reference".to_owned(),
                message: format!("{reference} is not an r<backendNodeId> handle"),
            })?;
        let result = self
            .command(
                "DOM.getBoxModel",
                json!({ "backendNodeId": id }),
                Some(session),
                t,
            )
            .await?;
        let content = result
            .get("model")
            .and_then(|model| model.get("content"))
            .and_then(Value::as_array)
            .ok_or_else(|| CdpError::Protocol {
                method: "DOM.getBoxModel".to_owned(),
                message: "the reply had no content quad".to_owned(),
            })?;
        let numbers: Vec<f64> = content.iter().filter_map(Value::as_f64).collect();
        if numbers.len() < 8 {
            return Err(CdpError::Protocol {
                method: "DOM.getBoxModel".to_owned(),
                message: "the content quad had fewer than four points".to_owned(),
            });
        }
        let xs: Vec<f64> = numbers.iter().step_by(2).take(4).copied().collect();
        let ys: Vec<f64> = numbers.iter().skip(1).step_by(2).take(4).copied().collect();
        let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        Ok(AxBox {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        })
    }

    /// A real mouse click (not a JS `.click()`): move, press, release.
    pub async fn click(&mut self, session: &str, spot: AxBox, t: Duration) -> Result<(), CdpError> {
        let (x, y) = spot.center();
        let common = json!({ "x": x, "y": y, "button": "left", "clickCount": 1 });
        for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
            let mut params = common.clone();
            let object = params
                .as_object_mut()
                .expect("the mouse params are an object literal");
            object.insert("type".to_owned(), Value::String(kind.to_owned()));
            object.insert("buttons".to_owned(), json!(buttons));
            self.command("Input.dispatchMouseEvent", params, Some(session), t)
                .await?;
        }
        Ok(())
    }

    /// Focus the element by backend node id, insert the text, optionally press Enter.
    pub async fn type_text(
        &mut self,
        session: &str,
        reference: &str,
        text: &str,
        submit: bool,
        t: Duration,
    ) -> Result<(), CdpError> {
        let id = reference
            .strip_prefix('r')
            .and_then(|rest| rest.parse::<u64>().ok())
            .ok_or_else(|| CdpError::Protocol {
                method: "the a11y reference".to_owned(),
                message: format!("{reference} is not an r<backendNodeId> handle"),
            })?;
        self.command(
            "DOM.focus",
            json!({ "backendNodeId": id }),
            Some(session),
            t,
        )
        .await?;
        self.command(
            "Input.insertText",
            json!({ "text": text }),
            Some(session),
            t,
        )
        .await?;
        if submit {
            for kind in ["keyDown", "keyUp"] {
                self.command(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": kind,
                        "key": "Enter",
                        "code": "Enter",
                        "windowsVirtualKeyCode": 13,
                        "nativeVirtualKeyCode": 13,
                    }),
                    Some(session),
                    t,
                )
                .await?;
            }
        }
        Ok(())
    }

    /// `Runtime.evaluate` with `returnByValue`, limited to the page's main world.
    pub async fn evaluate(
        &mut self,
        session: &str,
        expression: &str,
        t: Duration,
    ) -> Result<EvalValue, CdpError> {
        let result = self
            .command(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": false,
                }),
                Some(session),
                t,
            )
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            let text = details
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("the expression threw");
            return Err(CdpError::Protocol {
                method: "Runtime.evaluate".to_owned(),
                message: text.to_owned(),
            });
        }
        let inner = result.get("result").cloned().unwrap_or(Value::Null);
        let kind = inner
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("undefined")
            .to_owned();
        let value = inner.get("value").cloned().unwrap_or(Value::Null);
        Ok(EvalValue { value, kind })
    }

    /// `Page.captureScreenshot` as a base64 PNG. The byte cap is enforced by the broker.
    pub async fn screenshot(&mut self, session: &str, t: Duration) -> Result<String, CdpError> {
        let result = self
            .command(
                "Page.captureScreenshot",
                json!({ "format": "png", "captureBeyondViewport": false }),
                Some(session),
                t,
            )
            .await?;
        string_field(&result, "data", "Page.captureScreenshot")
    }
}
