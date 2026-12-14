use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;
use crate::logs::LogSink;

/// A duplex peer: answers each request with whatever `answer` returns.
///
/// The script is a closure rather than a canned sequence so a test can prove the request the
/// session actually sent (the id, the method, the arguments) and not just its result.
struct Peer {
    session: Session,
    requests: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn peer(answer: impl Fn(&Value) -> Option<Value> + Send + 'static) -> Peer {
    let (session_side, peer_side) = duplex(64 * 1024);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let log_lines = Arc::new(Mutex::new(Vec::new()));
    let session = Session::new(session_side, LogSink::to_memory(Arc::clone(&log_lines)));

    let task = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(peer_side);
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Ok(mut seen) = seen.lock() {
                seen.push(message.clone());
            }
            if message.get("id").is_none() {
                continue;
            }
            if let Some(response) = answer(&message) {
                let bytes = format!("{response}\n");
                if write.write_all(bytes.as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    });

    Peer {
        session,
        requests,
        task,
    }
}

fn reply(request: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": request["id"], "result": result })
}

#[tokio::test]
async fn initialize_list_and_call_round_trip_through_a_duplex() {
    let peer = peer(|request| match request["method"].as_str() {
        Some("initialize") => Some(reply(
            request,
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "hello", "version": "0.1.0" }
            }),
        )),
        Some("tools/list") => Some(reply(
            request,
            json!({
                "tools": [{
                    "name": "greet",
                    "title": "Greet someone",
                    "description": "Say hello to a name.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "name": { "type": "string" } },
                        "required": ["name"]
                    },
                    "annotations": {
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                }]
            }),
        )),
        Some("tools/call") => Some(reply(
            request,
            json!({
                "content": [{ "type": "text", "text": "hi Bob" }],
                "isError": false
            }),
        )),
        _ => None,
    });

    let version = peer
        .session
        .initialize(Duration::from_secs(1))
        .await
        .expect("the handshake answers");
    assert_eq!(version, PROTOCOL_VERSION);

    let tools = peer
        .session
        .list_tools(Duration::from_secs(1))
        .await
        .expect("the catalogue answers");
    assert_eq!(tools.len(), 1);
    let tool = &tools[0];
    assert_eq!(
        tool.name, "greet",
        "the name is the plugin's own, un-namespaced"
    );
    assert_eq!(tool.title.as_deref(), Some("Greet someone"));
    assert_eq!(tool.description.as_deref(), Some("Say hello to a name."));
    assert_eq!(tool.input_schema["required"], json!(["name"]));
    assert_eq!(tool.read_only, Some(true));
    assert_eq!(tool.destructive, Some(false));
    assert_eq!(tool.idempotent, Some(true));
    assert_eq!(tool.open_world, Some(false));
    assert!(!tool.destructive(), "the plugin said it is read-only");

    let text = peer
        .session
        .call_tool("greet", json!({ "name": "Bob" }), Duration::from_secs(1))
        .await
        .expect("the call answers");
    assert_eq!(text, "hi Bob");

    let seen = peer.requests.lock().unwrap().clone();
    let methods: Vec<&str> = seen
        .iter()
        .map(|message| message["method"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call"
        ],
        "the handshake sends initialized before the catalogue"
    );
    let call = seen.last().expect("the call was seen");
    assert_eq!(call["params"]["name"], "greet");
    assert_eq!(call["params"]["arguments"], json!({ "name": "Bob" }));
}

#[tokio::test]
async fn call_metadata_is_carried_only_when_supplied() {
    let peer = peer(|request| match request["method"].as_str() {
        Some("initialize") => Some(reply(
            request,
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "hello", "version": "0.1.0" }
            }),
        )),
        Some("tools/call") => Some(reply(
            request,
            json!({ "content": [{ "type": "text", "text": "ok" }] }),
        )),
        _ => None,
    });
    peer.session
        .initialize(Duration::from_secs(1))
        .await
        .unwrap();
    peer.session
        .call_tool_with_meta(
            "greet",
            json!({}),
            Some(json!({ "summrise_call": "call-secret" })),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    peer.session
        .call_tool("greet", json!({}), Duration::from_secs(1))
        .await
        .unwrap();
    let seen = peer.requests.lock().unwrap().clone();
    let calls: Vec<&Value> = seen
        .iter()
        .filter(|message| message["method"] == "tools/call")
        .collect();
    assert_eq!(calls[0]["params"]["_meta"]["summrise_call"], "call-secret");
    assert!(calls[1]["params"].get("_meta").is_none());
}

#[tokio::test]
async fn a_timeout_removes_its_waiter_and_the_next_request_still_works() {
    let (session_side, peer_side) = duplex(64 * 1024);
    let session = Session::new(
        session_side,
        LogSink::to_memory(Arc::new(Mutex::new(Vec::new()))),
    );
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);

    let peer_task = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(peer_side);
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let request: Value = serde_json::from_str(line.trim()).expect("a request");
            let index = counter.fetch_add(1, Ordering::SeqCst);
            if index == 0 {
                // Do not answer the first request at all.
                continue;
            }
            let answer = format!(
                "{}\n",
                json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} })
            );
            write
                .write_all(answer.as_bytes())
                .await
                .expect("the answer");
        }
    });

    let error = session
        .ping(Duration::from_millis(50))
        .await
        .expect_err("the first request is not answered");
    assert!(
        matches!(error, SessionError::Timeout { ref method, .. } if method == "ping"),
        "{error:?}"
    );

    session
        .ping(Duration::from_secs(1))
        .await
        .expect("the session is still usable after a timeout");

    peer_task.abort();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_older_protocol_version_is_accepted_and_reported() {
    let peer = peer(|request| {
        (request["method"] == "initialize").then(|| {
            reply(
                request,
                json!({ "protocolVersion": "2024-11-05", "capabilities": {} }),
            )
        })
    });

    let version = peer
        .session
        .initialize(Duration::from_secs(1))
        .await
        .expect("an older server that answers initialize is accepted");
    assert_eq!(version, "2024-11-05");
}

#[tokio::test]
async fn a_tool_error_result_is_an_error_and_non_text_content_is_raw_json() {
    let peer = peer(|request| match request["method"].as_str() {
        Some("tools/call") => match request["params"]["name"].as_str() {
            Some("fail") => Some(reply(
                request,
                json!({
                    "content": [{ "type": "text", "text": "nope" }],
                    "isError": true
                }),
            )),
            Some("image") => Some(reply(
                request,
                json!({
                    "content": [{ "type": "image", "data": "AAAA", "mimeType": "image/png" }]
                }),
            )),
            _ => None,
        },
        _ => None,
    });

    let error = peer
        .session
        .call_tool("fail", json!({}), Duration::from_secs(1))
        .await
        .expect_err("isError is a failure, not text");
    assert_eq!(
        error,
        SessionError::Tool {
            text: "nope".to_owned()
        }
    );

    let text = peer
        .session
        .call_tool("image", json!({}), Duration::from_secs(1))
        .await
        .expect("an image result is still a result");
    assert!(
        text.contains("\"type\":\"image\""),
        "non-text content is the raw JSON: {text}"
    );
}

#[tokio::test]
async fn a_tools_list_without_a_tools_array_is_a_protocol_error() {
    let peer = peer(|request| {
        (request["method"] == "tools/list").then(|| reply(request, json!({ "notTools": [] })))
    });

    let error = peer
        .session
        .list_tools(Duration::from_secs(1))
        .await
        .expect_err("a catalogue without tools is not an empty catalogue");
    assert!(matches!(error, SessionError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_tool_without_a_name_is_a_protocol_error() {
    let peer = peer(|request| {
        (request["method"] == "tools/list").then(|| {
            reply(
                request,
                json!({ "tools": [{ "description": "nameless", "inputSchema": {} }] }),
            )
        })
    });

    let error = peer
        .session
        .list_tools(Duration::from_secs(1))
        .await
        .expect_err("a tool nobody can call is not a tool");
    assert!(matches!(error, SessionError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn annotations_that_are_absent_are_destructive_by_the_mcp_default() {
    let peer = peer(|request| {
        (request["method"] == "tools/list").then(|| {
            reply(
                request,
                json!({
                    "tools": [{ "name": "run", "inputSchema": { "type": "object" } }]
                }),
            )
        })
    });

    let tools = peer
        .session
        .list_tools(Duration::from_secs(1))
        .await
        .expect("the catalogue answers");
    assert!(
        tools[0].destructive(),
        "an unannotated tool is destructive: the default is a denial, not a permission"
    );
}
