//! The browse broker's CDP client: one WebSocket, id-correlated replies, hard deadlines.
//!
//! This mirrors the protocol half of `capabilities/browser.rs` but is deliberately a separate,
//! smaller client: the broker owns one browser-level connection and drives every context through
//! flattened CDP sessions (`Target.attachToTarget` with `flatten: true`). Every command carries an
//! id and an outer `tokio::time::timeout`, so a hung renderer can never hold a broker request past
//! its deadline. The timeout is a whole round trip, not one socket read.

use std::fmt;

use serde_json::Value;

#[cfg(test)]
use futures_util::{SinkExt, StreamExt};
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use tokio_tungstenite::tungstenite::Message;

mod client;

pub use client::CdpClient;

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
