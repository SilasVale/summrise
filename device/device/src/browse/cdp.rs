//! The browse broker's CDP client: one WebSocket, id-correlated replies, hard deadlines.
//!
//! This mirrors the protocol half of `capabilities/browser.rs` but is deliberately a separate,
//! smaller client: the broker owns one browser-level connection and drives every context through
//! flattened CDP sessions (`Target.attachToTarget` with `flatten: true`). Every command carries an
//! id and an outer `tokio::time::timeout`, so a hung renderer can never hold a broker request past
//! its deadline. The timeout is a whole round trip, not one socket read.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

/// Screenshots are large; the JSON envelope still has a hard ceiling.
pub const CDP_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Events buffered while one command is in flight; the queue is not a memory leak.
const MAX_BUFFERED_EVENTS: usize = 64;

/// Why a CDP operation failed. Each variant maps to one broker HTTP error in `broker.rs`.
#[derive(Debug)]
pub enum CdpError {
    /// The deadline elapsed before the matching reply arrived.
    Timeout { method: String, timeout_ms: u64 },
    /// The transport failed or the browser closed the socket.
    WebSocket(String),
    /// Chrome answered with a CDP error or an unparsable frame.
    Protocol { method: String, message: String },
    /// A single message exceeded the ceiling.
    MessageTooLarge { bytes: usize, max: usize },
}

impl fmt::Display for CdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout { method, timeout_ms } => {
                write!(f, "CDP {method} timed out after {timeout_ms} ms")
            }
            Self::WebSocket(message) => write!(f, "CDP socket failed: {message}"),
            Self::Protocol { method, message } => write!(f, "CDP {method}: {message}"),
            Self::MessageTooLarge { bytes, max } => {
                write!(f, "CDP message of {bytes} bytes exceeds the {max} byte cap")
            }
        }
    }
}

impl std::error::Error for CdpError {}

/// One node of an accessibility snapshot. `reference` is the stable `r<backendNodeId>` handle the
/// click/type endpoints take; `box_` is filled when Chrome (or a test double) reports one.
#[derive(Clone, Debug, PartialEq)]
pub struct AxNode {
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub reference: String,
    pub box_: Option<AxBox>,
}

/// A CSS-pixel rectangle used to turn an a11y reference into a real mouse event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl AxBox {
    /// The point `Input.dispatchMouseEvent` receives.
    pub fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// The value and JavaScript type a `Runtime.evaluate` produced.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalValue {
    pub value: Value,
    pub kind: String,
}

/// What `Page.navigate` reported. A page that turns into a download is a refusal, not a success.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavigateResult {
    pub error: Option<String>,
    pub download: bool,
}

impl NavigateResult {
    /// Production callers in `broker.rs` inspect `download`/`error` directly; this helper is
    /// only used by the CDP client tests, so keep it out of the non-test binary build.
    #[cfg(test)]
    pub fn refused(&self) -> bool {
        self.download || self.error.as_deref().is_some_and(|text| !text.is_empty())
    }
}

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

fn string_field(result: &Value, field: &str, method: &str) -> Result<String, CdpError> {
    result
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CdpError::Protocol {
            method: method.to_owned(),
            message: format!("the reply had no {field}"),
        })
}

fn nested_string(entry: &Value, field: &str) -> String {
    entry
        .get(field)
        .and_then(|value| value.get("value").or(Some(value)))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn nested_opt_string(entry: &Value, field: &str) -> Option<String> {
    entry
        .get(field)
        .and_then(|value| value.get("value").or(Some(value)))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn parse_box(value: Option<&Value>) -> Option<AxBox> {
    let value = value?;
    let number = |key: &str| value.get(key).and_then(Value::as_f64);
    Some(AxBox {
        x: number("x")?,
        y: number("y")?,
        width: number("width")?,
        height: number("height")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A tiny fake CDP endpoint: it answers each command with the next scripted reply and records
    /// the frames it saw, so the test proves the client's JSON-RPC shape and its parsing.
    async fn fake_server(script: Vec<Value>) -> (String, tokio::task::JoinHandle<Vec<Value>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the fake CDP server binds a loopback port");
        let port = listener
            .local_addr()
            .expect("a bound listener has an address")
            .port();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("the client connects");
            let mut socket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("the WebSocket handshake succeeds");
            let mut seen = Vec::new();
            for reply in script {
                let frame = socket
                    .next()
                    .await
                    .expect("the client sends a command")
                    .expect("the frame is readable");
                let Message::Text(text) = frame else {
                    panic!("CDP commands are text frames");
                };
                let request: Value = serde_json::from_str(text.as_str()).expect("valid JSON-RPC");
                let id = request["id"].clone();
                seen.push(request);
                let mut answer = reply.clone();
                answer
                    .as_object_mut()
                    .expect("a scripted reply is an object")
                    .insert("id".to_owned(), id);
                socket
                    .send(Message::text(answer.to_string()))
                    .await
                    .expect("the reply is sent");
            }
            let _ = socket.close(None).await;
            seen
        });
        (format!("ws://127.0.0.1:{port}"), handle)
    }

    #[tokio::test]
    async fn browse_cdp_client_drives_target_page_and_a11y_commands() {
        let script = vec![
            json!({ "result": { "browserContextId": "ctx-1" } }),
            json!({ "result": { "targetId": "tab-1" } }),
            json!({ "result": { "sessionId": "ses-1" } }),
            json!({ "result": {} }),
            json!({ "result": { "frameId": "f1" } }),
            json!({ "result": { "nodes": [{ "nodeId": 1, "backendDOMNodeId": 42, "role": { "value": "button" }, "name": { "value": "Go" } }] } }),
            json!({ "result": { "result": { "type": "string", "value": "hello" } } }),
            json!({ "result": { "data": "aGVsbG8=" } }),
        ];
        let (url, server) = fake_server(script).await;
        let mut client = CdpClient::connect(&url, Duration::from_secs(2))
            .await
            .expect("the client connects to the fake browser");
        let timeout = Duration::from_secs(2);
        let context = client
            .create_browser_context(timeout)
            .await
            .expect("a context is created");
        assert_eq!(context, "ctx-1");
        let target = client
            .create_target("about:blank", Some(&context), timeout)
            .await
            .expect("a target is created");
        assert_eq!(target, "tab-1");
        let session = client
            .attach(&target, timeout)
            .await
            .expect("the target attaches");
        assert_eq!(session, "ses-1");
        client
            .deny_downloads(&session, timeout)
            .await
            .expect("downloads are denied before any navigation");
        let error = client
            .navigate(&session, "https://example.test", timeout)
            .await
            .expect("the page navigates");
        assert!(!error.refused());
        let nodes = client
            .ax_tree(&session, timeout)
            .await
            .expect("an a11y tree");
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].role, "button");
        assert_eq!(nodes[0].name, "Go");
        assert_eq!(nodes[0].reference, "r42");
        let evaluated = client
            .evaluate(&session, "document.title", timeout)
            .await
            .expect("an expression is evaluated");
        assert_eq!(evaluated.value, json!("hello"));
        assert_eq!(evaluated.kind, "string");
        let png = client
            .screenshot(&session, timeout)
            .await
            .expect("a screenshot is captured");
        assert_eq!(png, "aGVsbG8=");

        let seen = server.await.expect("the fake server finishes");
        assert_eq!(seen.len(), 8);
        assert_eq!(seen[0]["method"], "Target.createBrowserContext");
        assert_eq!(seen[1]["params"]["browserContextId"], "ctx-1");
        assert_eq!(seen[3]["method"], "Page.setDownloadBehavior");
        assert_eq!(seen[3]["params"]["behavior"], "deny");
        assert_eq!(seen[4]["method"], "Page.navigate");
        assert_eq!(seen[4]["sessionId"], "ses-1");
        assert_eq!(seen[5]["method"], "Accessibility.getFullAXTree");
        assert_eq!(seen[7]["method"], "Page.captureScreenshot");
    }

    #[tokio::test]
    async fn browse_cdp_client_marks_a_download_as_a_refusal_and_blocks_clipboard() {
        let (url, server) = fake_server(vec![json!({
            "result": { "errorText": "download started", "isDownload": true }
        })])
        .await;
        let mut client = CdpClient::connect(&url, Duration::from_secs(2))
            .await
            .expect("the client connects");
        let outcome = client
            .navigate(
                "ses-1",
                "https://example.test/file.zip",
                Duration::from_secs(2),
            )
            .await
            .expect("the CDP reply arrives");
        assert!(outcome.download);
        assert!(outcome.refused());

        let error = client
            .command(
                "Clipboard.readText",
                json!({}),
                Some("ses-1"),
                Duration::from_millis(200),
            )
            .await
            .expect_err("clipboard reads are refused locally");
        assert!(error.to_string().contains("clipboard_refused"));
        let error = client
            .command(
                "Browser.grantPermissions",
                json!({ "permissions": ["clipboardReadWrite"] }),
                None,
                Duration::from_millis(200),
            )
            .await
            .expect_err("clipboard permission grants are refused locally");
        assert!(error.to_string().contains("clipboard_refused"));
        let seen = server.await.expect("the fake server finishes");
        assert_eq!(seen.len(), 1, "no clipboard frame ever reached the browser");
        assert_eq!(seen[0]["method"], "Page.navigate");
    }

    #[tokio::test]
    async fn browse_cdp_client_reports_a_deadline_and_a_protocol_error() {
        let (url, server) =
            fake_server(vec![json!({ "error": { "message": "no such target" } })]).await;
        let mut client = CdpClient::connect(&url, Duration::from_secs(2))
            .await
            .expect("the client connects");
        let error = client
            .close_target("missing", Duration::from_millis(500))
            .await
            .expect_err("Chrome's error becomes a CdpError");
        assert!(matches!(error, CdpError::Protocol { .. }));
        server.await.expect("the server finishes");

        // No server replies at all: the whole round trip is bounded.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a second fake server binds");
        let port = listener.local_addr().expect("bound").port();
        let silent = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("a client arrives");
            // Read the request, then hold the connection open without answering.
            let mut socket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("the handshake succeeds");
            let _ = socket.next().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let mut client =
            CdpClient::connect(&format!("ws://127.0.0.1:{port}"), Duration::from_secs(2))
                .await
                .expect("the client connects to the silent server");
        let started = std::time::Instant::now();
        let error = client
            .create_browser_context(Duration::from_millis(150))
            .await
            .expect_err("the deadline fires");
        assert!(matches!(error, CdpError::Timeout { .. }));
        assert!(started.elapsed() < Duration::from_secs(2));
        silent.abort();
    }

    #[test]
    fn browse_ax_box_center_is_the_rectangle_midpoint() {
        let spot = AxBox {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 40.0,
        };
        assert_eq!(spot.center(), (60.0, 40.0));
    }
}
