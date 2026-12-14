//! The session's request side: construction, the MCP handshake and tool calls, the write path
//! and the waiter lifecycle, split out of `session.rs`.
//!
//! [`Session`] is the handle defined in `wire`; this module is what it does. The reader task
//! that answers these requests lives in `reader`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

use super::reader::read_loop;
use super::wire::{PluginTool, Session, SessionError, Waiter, PROTOCOL_VERSION};
use super::{parse_tool, text_of};
use crate::logs::LogSink;

impl Session {
    /// Start a session over `stream`, with one reader task routing answers.
    ///
    /// The stream is any duplex transport: `tokio::io::duplex` in tests, a child's joined stdio in
    /// production. It is split into halves; the reader may outlive a caller's timeout, which is what
    /// lets a late answer be logged and discarded.
    pub fn new<S>(stream: S, log: LogSink) -> Session
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (read, write) = tokio::io::split(stream);
        let waiters: Arc<Mutex<HashMap<u64, Waiter>>> = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let reader_waiters = Arc::clone(&waiters);
        let reader_closed = Arc::clone(&closed);
        let reader_log = log.clone();
        let reader = tokio::spawn(async move {
            read_loop(
                BufReader::new(read),
                reader_waiters,
                reader_closed,
                reader_log,
            )
            .await;
        });

        Session {
            writer: AsyncMutex::new(Some(Box::new(write))),
            waiters,
            next_id: AtomicU64::new(1),
            log,
            closed,
            reader,
        }
    }

    /// Whether the peer is gone (or the session was closed). The supervisor reads this instead of
    /// waiting for a call to discover it.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// The MCP handshake: `initialize`, read the negotiated version, then `notifications/initialized`.
    ///
    /// The version the plugin answers is returned and logged, not compared against this build's: the
    /// spec accepts an older server if it answers `initialize`, and the negotiated fact is what the
    /// operator needs when a plugin misbehaves.
    pub async fn initialize(&self, timeout: Duration) -> Result<String, SessionError> {
        let result = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "summrise",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
                timeout,
            )
            .await?;
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                SessionError::Protocol(
                    "initialize answered without a protocolVersion string".to_owned(),
                )
            })?
            .to_owned();
        self.notify("notifications/initialized", json!({})).await?;
        self.log
            .line(format!("summrise: negotiated MCP protocol {version}"));
        Ok(version)
    }

    /// Read the plugin's catalogue.
    pub async fn list_tools(&self, timeout: Duration) -> Result<Vec<PluginTool>, SessionError> {
        let result = self.request("tools/list", json!({}), timeout).await?;
        let tools = result
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SessionError::Protocol("tools/list answered without a tools array".to_owned())
            })?;
        tools.iter().map(parse_tool).collect()
    }

    /// Call one plugin tool by its own (un-namespaced) name.
    ///
    /// Text content is concatenated for the device's text result; any other content (an image, a
    /// resource) is returned as the raw JSON so a client can still read it. `isError: true` is a
    /// tool-level failure rather than a successful text, so the device does not report success for a
    /// plugin's refusal.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<String, SessionError> {
        self.call_tool_with_meta(name, arguments, None, timeout)
            .await
    }

    /// Call one tool with optional MCP request metadata.
    pub async fn call_tool_with_meta(
        &self,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        timeout: Duration,
    ) -> Result<String, SessionError> {
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(meta) = meta {
            params["_meta"] = meta;
        }
        let result = self.request("tools/call", params, timeout).await?;
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(SessionError::Tool {
                text: text_of(&result),
            });
        }
        let Some(content) = result.get("content").and_then(Value::as_array) else {
            return Ok(result.to_string());
        };
        let mut texts = Vec::new();
        for block in content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => match block.get("text").and_then(Value::as_str) {
                    Some(text) => texts.push(text.to_owned()),
                    None => return Ok(result.to_string()),
                },
                _ => return Ok(result.to_string()),
            }
        }
        Ok(texts.join("\n"))
    }

    /// The health check. A plugin that answers `ping` is alive; the supervisor is the one that counts
    /// misses and restarts.
    pub async fn ping(&self, timeout: Duration) -> Result<(), SessionError> {
        self.request("ping", json!({}), timeout).await.map(|_| ())
    }

    /// Close the child's stdin and wait `grace` for it to exit on its own.
    ///
    /// The child process is the launcher's, not the session's: the supervisor kills it after this
    /// returns if it is still there. Closing stdin is the polite half, and a plugin that reads until
    /// EOF exits here.
    pub async fn shutdown(&self, grace: Duration) {
        self.close().await;
        tokio::time::sleep(grace).await;
    }

    /// Close the write half, which closes the child's stdin once the write half drops.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut writer = self.writer.lock().await;
        if let Some(mut writer) = writer.take() {
            // A pipe whose reader is gone fails this immediately; a peer that is still there sees
            // EOF when the half is dropped. Either answer is fine — the kill follows.
            let _ = tokio::time::timeout(Duration::from_secs(1), writer.shutdown()).await;
        }
    }

    /// Send one request and wait for its answer, bounded by `timeout`.
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SessionError> {
        if self.is_closed() {
            return Err(SessionError::Closed {
                method: method.to_owned(),
            });
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (answer, received) = oneshot::channel();
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                id,
                Waiter {
                    method: method.to_owned(),
                    answer,
                },
            );

        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut bytes = match serde_json::to_vec(&request) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.forget(id);
                return Err(SessionError::Protocol(format!(
                    "the request could not be encoded: {error}"
                )));
            }
        };
        bytes.push(b'\n');
        if let Err(error) = self.send(&bytes).await {
            self.forget(id);
            return Err(error);
        }

        match tokio::time::timeout(timeout, received).await {
            Ok(Ok(answer)) => answer,
            // The reader dropped the sender: the peer is gone and every waiter was failed.
            Ok(Err(_)) => Err(SessionError::Exited),
            Err(_) => {
                self.forget(id);
                Err(SessionError::Timeout {
                    method: method.to_owned(),
                    timeout,
                })
            }
        }
    }

    /// Send one notification: no id, and no answer is expected.
    async fn notify(&self, method: &str, params: Value) -> Result<(), SessionError> {
        if self.is_closed() {
            return Err(SessionError::Closed {
                method: method.to_owned(),
            });
        }
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|error| SessionError::Protocol(error.to_string()))?;
        bytes.push(b'\n');
        self.send(&bytes).await
    }

    /// Write bytes and flush; the newline is the frame boundary.
    async fn send(&self, bytes: &[u8]) -> Result<(), SessionError> {
        let mut writer = self.writer.lock().await;
        let Some(writer) = writer.as_mut() else {
            return Err(SessionError::Exited);
        };
        writer
            .write_all(bytes)
            .await
            .map_err(|error| SessionError::Io(error.to_string()))?;
        writer
            .flush()
            .await
            .map_err(|error| SessionError::Io(error.to_string()))
    }

    /// Remove a waiter that will never be answered by this request.
    fn forget(&self, id: u64) {
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The supervisor closes the session before dropping it; this is the last resort for a
        // session dropped in a panic or a test. It never blocks.
        self.reader.abort();
    }
}
