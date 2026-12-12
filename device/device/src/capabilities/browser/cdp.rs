//! The CDP client and the navigation-commit protocol types.
//!
//! Split out of `capabilities::browser` as a pure move; the parent module keeps the
//! browser/registry machinery and imports these items back.

use super::*;

/// A minimal CDP client: one WebSocket, one outstanding command at a time, id-correlated replies.
pub(super) struct CdpClient {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    /// Events seen while a command's reply was awaited, so a later `wait_for_event` cannot lose one
    /// that arrived first.
    pub(super) events: VecDeque<Value>,
}

impl CdpClient {
    /// Connect to one of Chrome's debugger endpoints.
    pub(super) async fn connect(url: &str) -> Result<CdpClient, BrowserError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        let connect = connect_async_with_config(url, Some(config), true);
        let (socket, _response) =
            tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), connect)
                .await
                .map_err(|_| BrowserError::Timeout {
                    method: "the CDP connect",
                    timeout_ms: COMMAND_TIMEOUT_MS,
                })?
                .map_err(|error| BrowserError::WebSocket {
                    message: error.to_string(),
                })?;
        Ok(CdpClient {
            socket,
            next_id: 1,
            events: VecDeque::new(),
        })
    }

    /// Send one command and return its `result`, ignoring events until the matching reply.
    pub(super) async fn command(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();

        let round_trip = async {
            self.socket
                .send(Message::text(payload))
                .await
                .map_err(|error| BrowserError::WebSocket {
                    message: error.to_string(),
                })?;
            loop {
                let message = self.next_message().await?;
                if message.get("id").and_then(Value::as_u64) == Some(id) {
                    if let Some(error) = message.get("error") {
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Chrome gave no message")
                            .to_owned();
                        return Err(BrowserError::Protocol { method, message });
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                if event_name(&message).is_some() {
                    self.events.push_back(message);
                    if self.events.len() > MAX_BUFFERED_EVENTS {
                        self.events.pop_front();
                    }
                }
            }
        };

        tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), round_trip)
            .await
            .map_err(|_| BrowserError::Timeout {
                method,
                timeout_ms: COMMAND_TIMEOUT_MS,
            })?
    }

    /// Wait for the first of `events`, returning one buffered while a command was in flight.
    ///
    /// `deadline` is the whole wait's bound, not one read's: a stream of unrelated events can keep
    /// the socket busy without extending it. The caller retries with the same deadline after an
    /// event it cannot use.
    pub(super) async fn wait_for_event(
        &mut self,
        events: &[&'static str],
        deadline: Instant,
    ) -> Result<Value, BrowserError> {
        let timeout_error = || BrowserError::Timeout {
            method: events.first().copied().unwrap_or("the CDP event"),
            timeout_ms: COMMAND_TIMEOUT_MS,
        };
        if let Some(index) = self
            .events
            .iter()
            .position(|message| event_name(message).is_some_and(|name| events.contains(&name)))
        {
            return Ok(self.events.remove(index).unwrap_or(Value::Null));
        }

        let wait = async {
            loop {
                let message = self.next_message().await?;
                if event_name(&message).is_some_and(|name| events.contains(&name)) {
                    return Ok(message);
                }
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout_error());
        }
        tokio::time::timeout(remaining, wait)
            .await
            .map_err(|_| timeout_error())?
    }

    /// The next JSON message; ping/pong frames are handled by tungstenite and skipped.
    pub(super) async fn next_message(&mut self) -> Result<Value, BrowserError> {
        loop {
            let Some(message) = self.socket.next().await else {
                return Err(BrowserError::WebSocket {
                    message: "the browser closed the CDP connection".to_owned(),
                });
            };
            let message = message.map_err(|error| BrowserError::WebSocket {
                message: error.to_string(),
            })?;
            match message {
                Message::Text(text) => {
                    if text.len() > MAX_MESSAGE_BYTES {
                        return Err(BrowserError::MessageTooLarge {
                            bytes: text.len(),
                            max: MAX_MESSAGE_BYTES,
                        });
                    }
                    return serde_json::from_str(text.as_str()).map_err(|error| {
                        BrowserError::Protocol {
                            method: "the CDP message",
                            message: format!("the reply is not JSON: {error}"),
                        }
                    });
                }
                Message::Binary(bytes) => {
                    return Err(BrowserError::Protocol {
                        method: "the CDP message",
                        message: format!(
                            "a {} byte binary message arrived where JSON was expected",
                            bytes.len()
                        ),
                    })
                }
                Message::Close(_) => {
                    return Err(BrowserError::WebSocket {
                        message: "the browser closed the CDP connection".to_owned(),
                    })
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }
}

/// The event name of a message that is not a reply to a command.
pub(super) fn event_name(message: &Value) -> Option<&str> {
    if message.get("id").is_some() {
        return None;
    }
    message.get("method").and_then(Value::as_str)
}

/// What a navigation event says about the document this call asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Commit {
    /// The main frame committed the requested document.
    Document,
    /// The main frame committed Chrome's error page (`chrome-error://chromewebdata/`).
    ErrorPage,
    /// Another frame, another navigation, or an event that cannot be bound to this one.
    Other,
}

/// Bind a navigation event to the navigation `Page.navigate` started.
///
/// `Page.frameNavigated` carries the frame as `params.frame` (id, loaderId, url);
/// `Page.navigatedWithinDocument` carries `frameId` and `url` beside each other and has no loader.
/// A cross-document commit matches by loader id — which survives redirects — or, when no loader id
/// was returned, by the requested URL. A fragment matches by frame and URL.
pub(super) fn commit_of(
    event: &Value,
    frame_id: Option<&str>,
    loader_id: Option<&str>,
    url: &str,
) -> Commit {
    let Some(expected_frame) = frame_id else {
        return Commit::Other;
    };
    let Some(params) = event.get("params") else {
        return Commit::Other;
    };
    match event_name(event) {
        Some("Page.frameNavigated") => {
            let Some(frame) = params.get("frame") else {
                return Commit::Other;
            };
            if frame.get("id").and_then(Value::as_str) != Some(expected_frame) {
                return Commit::Other;
            }
            let event_url = frame.get("url").and_then(Value::as_str);
            let loader_matches =
                loader_id.is_some() && frame.get("loaderId").and_then(Value::as_str) == loader_id;
            if event_url.is_some_and(|event_url| event_url.starts_with("chrome-error://"))
                && (loader_matches || event_url == Some(url))
            {
                return Commit::ErrorPage;
            }
            if loader_matches || event_url == Some(url) {
                Commit::Document
            } else {
                Commit::Other
            }
        }
        Some("Page.navigatedWithinDocument") => {
            if params.get("frameId").and_then(Value::as_str) == Some(expected_frame)
                && params.get("url").and_then(Value::as_str) == Some(url)
            {
                Commit::Document
            } else {
                Commit::Other
            }
        }
        _ => Commit::Other,
    }
}

/// A navigation refusal that names the URL it was asked for.
pub(super) fn navigation_error(url: &str, message: &str) -> BrowserError {
    BrowserError::Navigation {
        url: truncate(url, MAX_URL_IN_ERROR_BYTES),
        message: truncate(message, MAX_ERROR_BYTES),
    }
}

/// Whether a document's `readyState` means its markup has been parsed.
fn parsed(state: &str) -> bool {
    state == "interactive" || state == "complete"
}

/// Poll `document.readyState` until the committed document has finished parsing.
///
/// The commit event says the document exists; the parser may still be waiting on a script, in which
/// case the title is not in the DOM yet. Polling the document itself is the only answer Chrome
/// gives to "has the parser finished". A protocol error is retried (the document can be replaced
/// mid-poll); a transport failure is returned as itself; the deadline is a navigation refusal.
pub(super) async fn wait_for_ready_state(
    page: &mut CdpClient,
    deadline: Instant,
    url: &str,
) -> Result<(), BrowserError> {
    let expired = || {
        navigation_error(
            url,
            &format!("the document did not finish parsing within {COMMAND_TIMEOUT_MS} ms"),
        )
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(expired());
        }
        let evaluate = page.command(
            "Runtime.evaluate",
            json!({ "expression": "document.readyState", "returnByValue": true }),
        );
        match tokio::time::timeout(remaining, evaluate).await {
            Ok(Ok(reply)) => {
                let state = reply
                    .get("result")
                    .and_then(|result| result.get("value"))
                    .and_then(Value::as_str);
                if state.is_some_and(parsed) {
                    return Ok(());
                }
            }
            Ok(Err(BrowserError::Protocol { .. })) => {}
            Ok(Err(BrowserError::Timeout { .. })) | Err(_) => return Err(expired()),
            Ok(Err(error)) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(expired());
        }
        tokio::time::sleep(Duration::from_millis(READY_STATE_POLL_MS)).await;
    }
}
