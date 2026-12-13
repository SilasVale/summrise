//! The session's reader task and its wire framing, split out of `session.rs`.
//!
//! One task owns the stream's read half: [`read_line_bounded`] caps one stdout line,
//! [`read_loop`] parses and dispatches it, and [`route`] answers waiters by id, logging
//! everything that is not an answer. The session's request side stays in the parent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

use super::wire::{SessionError, Waiter, MAX_LINE_BYTES};
use crate::logs::LogSink;

/// One line from the peer's stdout, or the fact that it was too long to keep.
enum ReadLine {
    Text(String),
    Oversized,
}

/// Read one newline-terminated line with a cap, consuming the whole line either way.
///
/// `read_line` would grow the buffer for as long as a malformed peer kept writing; this reads through
/// the line to its newline but stops retaining bytes at [`MAX_LINE_BYTES`], so the next frame is still
/// aligned and the memory ceiling is the device's.
async fn read_line_bounded<R>(
    reader: &mut BufReader<R>,
    line: &mut Vec<u8>,
) -> std::io::Result<Option<ReadLine>>
where
    R: AsyncRead + Unpin,
{
    line.clear();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() && !oversized {
                return Ok(None);
            }
            return Ok(Some(if oversized {
                ReadLine::Oversized
            } else {
                ReadLine::Text(String::from_utf8_lossy(line).into_owned())
            }));
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.unwrap_or(available.len());
        if !oversized {
            if line.len() + take > MAX_LINE_BYTES {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&available[..take]);
            }
        }
        let consumed = newline.map_or(available.len(), |index| index + 1);
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(if oversized {
                ReadLine::Oversized
            } else {
                ReadLine::Text(String::from_utf8_lossy(line).into_owned())
            }));
        }
    }
}

/// The reader task: route answers by id, log everything that is not an answer.
pub(super) async fn read_loop<R>(
    mut reader: BufReader<R>,
    waiters: Arc<Mutex<HashMap<u64, Waiter>>>,
    closed: Arc<AtomicBool>,
    log: LogSink,
) where
    R: AsyncRead + Unpin,
{
    let mut line = Vec::new();
    loop {
        match read_line_bounded(&mut reader, &mut line).await {
            Ok(None) => break,
            Ok(Some(ReadLine::Oversized)) => log.line(format!(
                "summrise: skipped an stdout line longer than {MAX_LINE_BYTES} bytes"
            )),
            Ok(Some(ReadLine::Text(text))) => {
                let text = text.trim();
                if text.is_empty() {
                    continue;
                }
                let message: Value = match serde_json::from_str(text) {
                    Ok(message) => message,
                    Err(error) => {
                        log.line(format!(
                            "summrise: skipped a malformed stdout line: {error}"
                        ));
                        continue;
                    }
                };
                route(&message, &waiters, &log);
            }
            Err(error) => {
                log.line(format!(
                    "summrise: reading the plugin's stdout failed: {error}"
                ));
                break;
            }
        }
    }

    // The peer is gone. Fail every waiter now: a call in flight is a sentence, not a 120 s hang.
    closed.store(true, Ordering::Release);
    let waiters = waiters
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain()
        .collect::<Vec<_>>();
    if !waiters.is_empty() {
        log.line(format!(
            "summrise: the plugin's stdout closed with {} request(s) in flight",
            waiters.len()
        ));
    }
    for (_, waiter) in waiters {
        let _ = waiter.answer.send(Err(SessionError::Exited));
    }
}

/// Route one decoded stdout message.
fn route(message: &Value, waiters: &Arc<Mutex<HashMap<u64, Waiter>>>, log: &LogSink) {
    let id = message.get("id").and_then(Value::as_u64);
    let method = message.get("method").and_then(Value::as_str);
    match (id, method) {
        (Some(id), None) => {
            let waiter = waiters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            let Some(waiter) = waiter else {
                log.line(format!(
                    "summrise: ignored an answer for id {id}, which nobody was waiting for"
                ));
                return;
            };
            let answer = match (message.get("error"), message.get("result")) {
                (Some(error), _) => Err(SessionError::Rpc {
                    method: waiter.method,
                    code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("no message")
                        .to_owned(),
                }),
                (None, Some(result)) => Ok(result.clone()),
                (None, None) => Err(SessionError::Protocol(
                    "a response carried neither result nor error".to_owned(),
                )),
            };
            let _ = waiter.answer.send(answer);
        }
        // A notification is the plugin talking when nobody asked; MCP allows it. Logging it is all
        // the device promises, and the next answer on the stream is unaffected.
        (None, Some(method)) => log.line(format!("summrise: ignored a notification: {method}")),
        // A server-to-client request would need a capability this client never advertised. Log it,
        // but do not answer: the plugin should not have sent it, and answering would pretend the
        // device implements a feature it does not.
        (Some(id), Some(method)) => log.line(format!(
            "summrise: ignored a request from the plugin: {method} (id {id})"
        )),
        (None, None) => log.line("summrise: ignored an stdout line with neither id nor method"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};
    use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader};

    use crate::logs::LogSink;
    use crate::session::{Session, SessionError};

    #[tokio::test]
    async fn a_malformed_line_and_a_notification_do_not_wedge_the_next_answer() {
        let (session_side, peer_side) = duplex(64 * 1024);
        let log_lines = Arc::new(Mutex::new(Vec::new()));
        let session = Session::new(session_side, LogSink::to_memory(Arc::clone(&log_lines)));

        let peer_task = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(peer_side);
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            reader.read_line(&mut line).await.expect("one request");
            let request: Value = serde_json::from_str(line.trim()).expect("the request is JSON");
            // Garbage, a notification, then the real answer: the session must skip the first two and
            // still resolve the waiter.
            write
                .write_all(b"{ not json\n")
                .await
                .expect("the malformed line is written");
            write
                .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n")
                .await
                .expect("the notification is written");
            let answer = format!(
                "{}\n",
                json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} })
            );
            write
                .write_all(answer.as_bytes())
                .await
                .expect("the answer");
        });

        assert!(
            session.ping(Duration::from_secs(1)).await.is_ok(),
            "the valid answer after the noise resolves the request"
        );
        peer_task.await.expect("the peer ran");

        let log = log_lines.lock().unwrap().clone();
        assert!(
            log.iter()
                .any(|line| line.contains("malformed stdout line")),
            "the malformed line is logged: {log:?}"
        );
        assert!(
            log.iter()
                .any(|line| line.contains("ignored a notification")),
            "the notification is logged: {log:?}"
        );
    }

    #[tokio::test]
    async fn a_peer_that_dies_mid_call_fails_it_promptly() {
        let (session_side, peer_side) = duplex(64 * 1024);
        let session = Session::new(
            session_side,
            LogSink::to_memory(Arc::new(Mutex::new(Vec::new()))),
        );
        let peer_task = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(peer_side);
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            reader.read_line(&mut line).await.expect("one request");
            // Drop the transport without answering: the call must not hang for its deadline.
            let _ = write.write_all(b"").await;
        });

        let started = Instant::now();
        let error = session
            .call_tool("greet", json!({}), Duration::from_secs(30))
            .await
            .expect_err("the peer closed rather than answering");
        assert!(matches!(error, SessionError::Exited), "{error:?}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a dead peer fails the call now, not at the 30 s deadline: {:?}",
            started.elapsed()
        );

        peer_task.abort();
        assert!(session.is_closed(), "the session learns the peer is gone");
    }
}
