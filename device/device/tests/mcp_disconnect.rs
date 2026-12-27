//! Stateful `/mcp` disconnect (D10) against the real device binary: a dropped POST-SSE stream and
//! a closed MCP session cancel in-flight calls and pending approvals, mark the task
//! `ai_detached` + `task.detached`, and the same holder resumes via a fresh session
//! (`task.attached`). A dropped standalone GET push stream is not a disconnect.
//!
//! The client here is a raw HTTP one on purpose: the test abandons a POST mid-response (the
//! client goes away) and closes a session with DELETE, which an ordinary RPC client cannot do.

#![cfg(unix)]

use std::fs::{self, File};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const START_TIMEOUT: Duration = Duration::from_secs(20);
const TOKEN: [u8; 32] = [0x64; 32];
static NEXT: AtomicU32 = AtomicU32::new(0);

fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-mcp-disconnect-{}-{nanos}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Device {
    dir: TempDir,
    child: Child,
    port: u16,
}

impl Device {
    /// A real device whose approval policy asks for `files.write` only (so `runs.exec` is allowed
    /// and slow calls stay in flight while `files.write` waits for an operator decision).
    fn start(label: &str) -> Device {
        let dir = TempDir::new(label);
        let install = dir.0.join("install");
        let data = dir.0.join("data");
        for path in [&install, &data] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        fs::write(data.join("token"), format!("{}\n", token_hex()))
            .expect("the install token is minted");
        fs::write(
            data.join("approval-policy.json"),
            r#"{"v":1,"revision":1,"updated_at_ms":1,"default":{"ask_tools":["files.write"],"browser_actions":"allow"},"clients":{}}"#,
        )
        .expect("the fixture approval policy is written");
        let logs = dir.0.join("logs");
        fs::create_dir_all(&logs).expect("the log directory is creatable");
        let stdout = File::create(logs.join("device.out")).expect("stdout log");
        let stderr = File::create(logs.join("device.err")).expect("stderr log");
        let port = free_port();
        let child = Command::new(env!("CARGO_BIN_EXE_summrise-device"))
            .arg("--install")
            .arg(&install)
            .arg("--data")
            .arg(&data)
            .arg("--port")
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start the device binary: {error}"));
        Device { dir, child, port }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn workspace(&self) -> PathBuf {
        self.dir.0.join("data").join("workspace")
    }

    fn audit(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.0.join("data").join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(self.dir.0.join("logs").join("device.err")).unwrap_or_default()
    }

    async fn wait_healthy(&self, http: &reqwest::Client) {
        let deadline = Instant::now() + START_TIMEOUT;
        let mut last = String::new();
        while Instant::now() < deadline {
            match http.get(self.url("/api/health")).send().await {
                Ok(response) if response.status().is_success() => match response.text().await {
                    Ok(body) => match serde_json::from_str::<Value>(&body) {
                        Ok(health) if health["status"] == "ok" => return,
                        Ok(_) => last = format!("not ok yet: {body}"),
                        Err(error) => last = format!("health not JSON ({error}): {body}"),
                    },
                    Err(error) => last = format!("health body unreadable: {error}"),
                },
                Ok(response) => last = format!("/api/health answered {}", response.status()),
                Err(error) => last = format!("/api/health not up yet: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "device did not answer /api/health within {}s ({last})\n--- stderr ---\n{}",
            START_TIMEOUT.as_secs(),
            self.stderr_text()
        );
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
}

fn sse_message(body: &str) -> Value {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .rfind(|data| !data.is_empty())
        .and_then(|data| serde_json::from_str(data).ok())
        .unwrap_or(Value::Null)
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn tool_call(id: u64, name: &str, arguments: Value) -> Value {
    rpc(
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
}

/// One stateful MCP request; answers `(status, session id header, JSON-RPC message)`.
async fn mcp_rpc(
    http: &reqwest::Client,
    device: &Device,
    sid: Option<&str>,
    body: Value,
) -> (u16, Option<String>, Value) {
    let mut request = http
        .post(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
        .header("x-summrise-client-id", "disconnect-test")
        .header("x-summrise-client-name", "Disconnect test")
        .header("x-summrise-client-version", "0.1.0")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(sid) = sid {
        request = request
            .header("mcp-session-id", sid)
            .header("mcp-protocol-version", "2025-06-18");
    }
    let response = request
        .body(body.to_string())
        .send()
        .await
        .expect("the MCP door answers");
    let status = response.status().as_u16();
    let sid_out = response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let text = response.text().await.unwrap_or_default();
    let message = if text.trim_start().starts_with('{') {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    } else {
        sse_message(&text)
    };
    (status, sid_out, message)
}

async fn mcp_initialize(http: &reqwest::Client, device: &Device) -> String {
    let (status, sid, _) = mcp_rpc(
        http,
        device,
        None,
        rpc(
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "disconnect-test", "version": "0.1.0" }
            }),
        ),
    )
    .await;
    assert_eq!(status, 200, "initialize answers");
    let sid = sid.expect("initialize binds a session id");
    let (status, _, _) = mcp_rpc(
        http,
        device,
        Some(&sid),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(status, 202, "notifications/initialized is accepted");
    sid
}

async fn mcp_tool_call(
    http: &reqwest::Client,
    device: &Device,
    sid: &str,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let (status, _, message) =
        mcp_rpc(http, device, Some(sid), tool_call(id, name, arguments)).await;
    assert_eq!(
        status, 200,
        "{name} answers on the stateful session: {message}"
    );
    message
}

fn task_id_of(message: &Value) -> String {
    assert_eq!(message["result"]["isError"], false, "{message}");
    let text = message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text result: {message}"));
    let parsed: Value =
        serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"));
    parsed["task_id"]
        .as_str()
        .unwrap_or_else(|| panic!("task id in {parsed}"))
        .to_owned()
}

/// A tools/call POST that is deliberately abandoned mid-flight: dropping the task drops the
/// response stream, like a client whose connection died while a call was running.
fn spawn_abandonable_call(
    http: &reqwest::Client,
    device: &Device,
    sid: &str,
    body: Value,
) -> tokio::task::JoinHandle<()> {
    let http = http.clone();
    let url = device.url("/mcp");
    let sid = sid.to_owned();
    tokio::spawn(async move {
        let response = http
            .post(url)
            .header("authorization", format!("Bearer {}", token_hex()))
            .header("x-summrise-client-id", "disconnect-test")
            .header("x-summrise-client-name", "Disconnect test")
            .header("x-summrise-client-version", "0.1.0")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-session-id", &sid)
            .header("mcp-protocol-version", "2025-06-18")
            .body(body.to_string())
            .send()
            .await;
        if let Ok(response) = response {
            let _ = response.text().await;
        }
    })
}

/// A tools/call (or any request) POST whose response stream is dropped as soon as the response
/// headers arrive — before reading a frame. The transport has already created the request-wise
/// stream, so this is the fast-drop path (the handler may not have reached its call gate yet).
async fn drop_after_headers(http: &reqwest::Client, device: &Device, sid: &str, body: Value) {
    let response = http
        .post(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
        .header("x-summrise-client-id", "disconnect-test")
        .header("x-summrise-client-name", "Disconnect test")
        .header("x-summrise-client-version", "0.1.0")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-session-id", sid)
        .header("mcp-protocol-version", "2025-06-18")
        .body(body.to_string())
        .send()
        .await
        .expect("the request-wise stream opens");
    assert_eq!(response.status(), 200, "the stream is accepted");
    drop(response);
}

async fn wait_operator(
    http: &reqwest::Client,
    device: &Device,
    label: &str,
    check: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last = Value::Null;
    while Instant::now() < deadline {
        if let Ok(response) = http.get(device.url("/api/local/operator")).send().await {
            let body = response.text().await.unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&body) {
                if check(&value) {
                    return;
                }
                last = value;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for operator snapshot: {label}; last: {last}");
}

async fn wait_audit(device: &Device, label: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = device.audit().into_iter().find(|row| predicate(row)) {
            return found;
        }
        if Instant::now() >= deadline {
            let rows = device.audit();
            panic!("timed out waiting for audit row: {label}; rows: {rows:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn open_page(http: &reqwest::Client, device: &Device) -> reqwest::Response {
    let page = http
        .get(device.url("/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("the events stream opens");
    assert_eq!(page.status(), 200, "the local /events stream is served");
    wait_operator(http, device, "page presence", |snapshot| {
        snapshot["page_present"] == true
    })
    .await;
    page
}

#[tokio::test]
async fn a_dropped_mcp_stream_cancels_in_flight_work_and_pending_approval_then_resumes() {
    let device = Device::start("stream-drop");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let _page = open_page(&http, &device).await;

    let sid = mcp_initialize(&http, &device).await;
    let begun = mcp_tool_call(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Detach on abandoned stream" }),
    )
    .await;
    let task_id = task_id_of(&begun);
    let task_key = task_id.clone();

    // One slow allowed call in flight + one call waiting for the operator's approval, on the same
    // stateful session.
    let slow = spawn_abandonable_call(
        &http,
        &device,
        &sid,
        tool_call(
            3,
            "runs.exec",
            json!({ "command": "sleep", "args": ["20"] }),
        ),
    );
    let asking = spawn_abandonable_call(
        &http,
        &device,
        &sid,
        tool_call(
            4,
            "files.write",
            json!({ "path": "never-after-disconnect.txt", "content": "x" }),
        ),
    );
    wait_operator(
        &http,
        &device,
        "two in-flight calls + one pending approval",
        |snapshot| {
            snapshot["in_flight"]
                .as_array()
                .is_some_and(|calls| calls.len() == 2)
                && snapshot["pending_approvals"]
                    .as_array()
                    .is_some_and(|pending| pending.len() == 1)
        },
    )
    .await;
    let pending_body = http
        .get(device.url("/api/local/approvals"))
        .send()
        .await
        .expect("approvals answer")
        .text()
        .await
        .expect("approvals body");
    let pending: Value = serde_json::from_str(&pending_body).expect("approvals JSON");
    let approval_id = pending["pending"][0]["approval_id"]
        .as_str()
        .expect("pending approval id")
        .to_owned();

    // The AI connection goes away mid-call: both POST-SSE response streams are abandoned.
    slow.abort();
    asking.abort();

    // The pending approval is cancelled (`caller_disconnected`), never left for an allow-once,
    // and a late decision is refused; nothing ran.
    let cancelled = wait_audit(&device, "approval cancelled", |row| {
        row["event"] == "approval.decided"
            && row["approval_id"] == approval_id.as_str()
            && row["state"] == "cancelled"
    })
    .await;
    assert_eq!(cancelled["decision"], "cancelled");
    assert_eq!(cancelled["reason"], "caller_disconnected");
    let decision = http
        .post(device.url(&format!("/api/local/approvals/{approval_id}/decision")))
        .header("origin", device.origin())
        .header("content-type", "application/json")
        .body(json!({ "decision": "allow_once" }).to_string())
        .send()
        .await
        .expect("decision endpoint answers");
    assert_eq!(
        decision.status(),
        409,
        "a cancelled approval cannot be allowed afterwards"
    );
    assert!(
        !device
            .workspace()
            .join("never-after-disconnect.txt")
            .exists(),
        "the ask never ran after the caller went away"
    );

    // The in-flight tool was stopped and its audit end row is `cancelled`, not ok.
    let slow_end = wait_audit(&device, "runs.exec cancelled end", |row| {
        row["event"] == "end"
            && row["tool"] == "runs.exec"
            && row["ok"] == false
            && row["error_kind"] == "cancelled"
    })
    .await;
    assert_eq!(slow_end["task_id"], task_id.as_str());
    assert!(
        !device.audit().iter().any(|row| {
            row["event"] == "end" && row["tool"] == "runs.exec" && row["ok"] == true
        }),
        "the cancelled sleep never ended as a success"
    );

    // `ai_detached` + `task.detached`; the task stays running and resumable.
    let detached = wait_audit(&device, "task.detached", |row| {
        row["event"] == "task.detached" && row["task_id"] == task_id.as_str()
    })
    .await;
    assert_eq!(detached["ai_detached"], true);
    assert_eq!(detached["cause"], "disconnect");
    // R7: the row is the AI holder's disconnect, not the operator's action, and the two abandoned
    // streams of one session emit it once (idempotent).
    assert_eq!(
        detached["by"], "install",
        "task.detached is attributed to the AI holder: {detached}"
    );
    assert_eq!(
        device
            .audit()
            .iter()
            .filter(|row| row["event"] == "task.detached" && row["task_id"] == task_id.as_str())
            .count(),
        1,
        "two abandoned streams of one session detach the task once"
    );
    wait_operator(&http, &device, "detached task + clear tables", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty())
            && snapshot["pending_approvals"]
                .as_array()
                .is_some_and(|pending| pending.is_empty())
            && snapshot["tasks"].as_array().is_some_and(|tasks| {
                tasks.iter().any(|task| {
                    task["task_id"] == task_key.as_str()
                        && task["ai_detached"] == true
                        && task["state"] == "running"
                })
            })
    })
    .await;

    // R6: a fresh stateful session's `initialize` is the AI reconnecting: the detached task is
    // attached before `task.status` is even called, and `task.attached` is announced. The task
    // is still running.
    let sid2 = mcp_initialize(&http, &device).await;
    wait_operator(
        &http,
        &device,
        "initialize reattached the task",
        |snapshot| {
            snapshot["tasks"].as_array().is_some_and(|tasks| {
                tasks.iter().any(|task| {
                    task["task_id"] == task_key.as_str() && task["ai_detached"] == false
                })
            })
        },
    )
    .await;
    let status_reply = mcp_tool_call(
        &http,
        &device,
        &sid2,
        5,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    assert_eq!(status_reply["result"]["isError"], false, "{status_reply}");
    let status_text = status_reply["result"]["content"][0]["text"]
        .as_str()
        .expect("task.status text");
    let status_json: Value = serde_json::from_str(status_text).expect("task.status JSON");
    assert_eq!(status_json["ai_detached"], false, "{status_json}");
    assert_eq!(status_json["state"], "running");
    // `task.attached` is published on the journal (`/events`) as a task lifecycle event; the
    // observable resume facts are the cleared flag in the status answer and in the snapshot.
    wait_operator(&http, &device, "reattached task", |snapshot| {
        snapshot["tasks"].as_array().is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task["task_id"] == task_key.as_str() && task["ai_detached"] == false)
        })
    })
    .await;
}

#[tokio::test]
async fn a_closed_mcp_session_detaches_but_a_dropped_standalone_get_stream_does_not() {
    let device = Device::start("session-delete");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let sid = mcp_initialize(&http, &device).await;
    let begun = mcp_tool_call(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Detach on DELETE" }),
    )
    .await;
    let task_id = task_id_of(&begun);

    // A standalone GET stream is the resumable push channel; opening and closing it is not a
    // disconnect and must not detach the task.
    let get_stream = http
        .get(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
        .header("x-summrise-client-id", "disconnect-test")
        .header("x-summrise-client-name", "Disconnect test")
        .header("x-summrise-client-version", "0.1.0")
        .header("accept", "text/event-stream")
        .header("mcp-session-id", &sid)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .expect("the standalone GET stream opens");
    assert_eq!(get_stream.status(), 200, "the GET push channel is served");
    drop(get_stream);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| row["event"] == "task.detached"),
        "a dropped standalone GET stream is not a disconnect"
    );
    wait_operator(
        &http,
        &device,
        "still attached after GET drop",
        |snapshot| {
            snapshot["tasks"].as_array().is_some_and(|tasks| {
                tasks
                    .iter()
                    .any(|task| task["task_id"] == task_id.as_str() && task["ai_detached"] == false)
            })
        },
    )
    .await;

    // A slow call is in flight when the client ends the session with DELETE /mcp.
    let slow = spawn_abandonable_call(
        &http,
        &device,
        &sid,
        tool_call(
            3,
            "runs.exec",
            json!({ "command": "sleep", "args": ["20"] }),
        ),
    );
    wait_operator(&http, &device, "one in-flight call", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.len() == 1)
    })
    .await;
    let deleted = http
        .delete(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
        .header("x-summrise-client-id", "disconnect-test")
        .header("x-summrise-client-name", "Disconnect test")
        .header("x-summrise-client-version", "0.1.0")
        .header("mcp-session-id", &sid)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .expect("DELETE answers");
    assert!(
        matches!(deleted.status().as_u16(), 200 | 202 | 204),
        "DELETE closes the stateful session: {}",
        deleted.status()
    );

    wait_audit(&device, "cancelled end after DELETE", |row| {
        row["event"] == "end"
            && row["tool"] == "runs.exec"
            && row["ok"] == false
            && row["error_kind"] == "cancelled"
    })
    .await;
    wait_audit(&device, "task.detached after DELETE", |row| {
        row["event"] == "task.detached" && row["task_id"] == task_id.as_str()
    })
    .await;
    wait_operator(&http, &device, "detached after DELETE", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty())
            && snapshot["tasks"].as_array().is_some_and(|tasks| {
                tasks
                    .iter()
                    .any(|task| task["task_id"] == task_id.as_str() && task["ai_detached"] == true)
            })
    })
    .await;
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| { row["event"] == "task.attached" && row["task_id"] == task_id.as_str() }),
        "a call cancelled by DELETE must not reattach the task as it unwinds"
    );
    slow.abort();

    // A fresh session resumes the same task.
    let sid2 = mcp_initialize(&http, &device).await;
    let status_reply = mcp_tool_call(
        &http,
        &device,
        &sid2,
        5,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    assert_eq!(status_reply["result"]["isError"], false, "{status_reply}");
    let status_text = status_reply["result"]["content"][0]["text"]
        .as_str()
        .expect("task.status text");
    let status_json: Value = serde_json::from_str(status_text).expect("task.status JSON");
    assert_eq!(status_json["ai_detached"], false, "{status_json}");
    wait_operator(&http, &device, "reattached task", |snapshot| {
        snapshot["tasks"].as_array().is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task["task_id"] == task_id.as_str() && task["ai_detached"] == false)
        })
    })
    .await;
}

#[tokio::test]
async fn fast_drop_siblings_and_non_tool_stream_drops_are_scoped() {
    let device = Device::start("stream-scope");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let _page = open_page(&http, &device).await;
    let sid = mcp_initialize(&http, &device).await;
    let begun = mcp_tool_call(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Scoped stream drops" }),
    )
    .await;
    let task_id = task_id_of(&begun);
    let task_key = task_id.clone();

    // One slow call that must survive both a non-tool stream drop and a sibling call's fast drop.
    let sibling = tokio::spawn({
        let http = http.clone();
        let device_url = device.url("/mcp");
        let body =
            tool_call(3, "runs.exec", json!({ "command": "sleep", "args": ["2"] })).to_string();
        let sid = sid.clone();
        async move {
            let response = http
                .post(device_url)
                .header("authorization", format!("Bearer {}", token_hex()))
                .header("x-summrise-client-id", "disconnect-test")
                .header("x-summrise-client-name", "Disconnect test")
                .header("x-summrise-client-version", "0.1.0")
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-session-id", &sid)
                .header("mcp-protocol-version", "2025-06-18")
                .body(body)
                .send()
                .await
                .expect("the sibling call answers");
            assert_eq!(response.status(), 200);
            let text = response.text().await.unwrap_or_default();
            sse_message(&text)
        }
    });
    wait_operator(&http, &device, "one slow sibling in flight", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.len() == 1 && calls[0]["tool"] == "runs.exec")
    })
    .await;

    // R3: a dropped non-call stream (`tools/list`) cancels nothing and detaches nothing.
    drop_after_headers(&http, &device, &sid, rpc(70, "tools/list", json!({}))).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    wait_operator(
        &http,
        &device,
        "sibling survives a tools/list drop",
        |snapshot| {
            snapshot["in_flight"]
                .as_array()
                .is_some_and(|calls| calls.len() == 1)
                && snapshot["tasks"].as_array().is_some_and(|tasks| {
                    tasks.iter().any(|task| {
                        task["task_id"] == task_key.as_str() && task["ai_detached"] == false
                    })
                })
        },
    )
    .await;
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| row["event"] == "task.detached" && row["task_id"] == task_id.as_str()),
        "a tools/list stream drop must not detach the task"
    );

    // R1/R3: a second call fast-dropped as soon as its headers arrive — the handler may not even
    // have reached its call gate — must not run to success, must not cancel the sibling, and
    // must not detach the task while the sibling is still in flight.
    drop_after_headers(
        &http,
        &device,
        &sid,
        tool_call(
            71,
            "runs.exec",
            json!({ "command": "sleep", "args": ["20"] }),
        ),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !device.audit().iter().any(|row| {
            row["event"] == "end"
                && row["tool"] == "runs.exec"
                && row["ok"] == true
                && row["task_id"] == task_id.as_str()
        }),
        "neither the fast-dropped sleep nor the 2 s sibling had ended as ok yet"
    );
    let snapshot = http
        .get(device.url("/api/local/operator"))
        .send()
        .await
        .expect("operator snapshot")
        .text()
        .await
        .expect("snapshot body");
    let snapshot: Value = serde_json::from_str(&snapshot).expect("snapshot json");
    assert_eq!(
        snapshot["in_flight"].as_array().map(Vec::len),
        Some(1),
        "the sibling is the only call still in flight: {snapshot}"
    );
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| row["event"] == "task.detached" && row["task_id"] == task_id.as_str()),
        "dropping one of two concurrent calls must not detach the task"
    );

    // The sibling completes normally: a dropped call's stream did not cancel it.
    let reply = tokio::time::timeout(Duration::from_secs(10), sibling)
        .await
        .expect("the sibling finishes")
        .expect("the sibling task joins");
    assert_eq!(reply["result"]["isError"], false, "sibling ok: {reply}");
    wait_operator(&http, &device, "no calls in flight", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.is_empty())
            && snapshot["tasks"].as_array().is_some_and(|tasks| {
                tasks.iter().any(|task| {
                    task["task_id"] == task_key.as_str() && task["ai_detached"] == false
                })
            })
    })
    .await;
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| row["event"] == "task.detached" && row["task_id"] == task_id.as_str()),
        "the task never detached"
    );
}

#[tokio::test]
async fn explicit_notifications_cancelled_is_not_classified_as_a_disconnect() {
    let device = Device::start("notify-cancel");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let _page = open_page(&http, &device).await;
    let sid = mcp_initialize(&http, &device).await;
    let begun = mcp_tool_call(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Explicit cancel" }),
    )
    .await;
    let task_id = task_id_of(&begun);
    let task_key = task_id.clone();

    // A call waiting for the operator's approval; the client then explicitly cancels it via MCP
    // `notifications/cancelled` (the connection stays up; this is not a disconnect).
    let call = tokio::spawn({
        let http = http.clone();
        let url = device.url("/mcp");
        let sid = sid.clone();
        async move {
            let body = tool_call(
                30,
                "files.write",
                json!({ "path": "cancelled-by-client.txt", "content": "x" }),
            );
            let response = http
                .post(url)
                .header("authorization", format!("Bearer {}", token_hex()))
                .header("x-summrise-client-id", "disconnect-test")
                .header("x-summrise-client-name", "Disconnect test")
                .header("x-summrise-client-version", "0.1.0")
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-session-id", &sid)
                .header("mcp-protocol-version", "2025-06-18")
                .body(body.to_string())
                .send()
                .await
                .expect("the call answers");
            assert_eq!(response.status(), 200);
            let text = response.text().await.unwrap_or_default();
            text
        }
    });
    wait_operator(&http, &device, "pending approval in flight", |snapshot| {
        snapshot["in_flight"]
            .as_array()
            .is_some_and(|calls| calls.len() == 1)
            && snapshot["pending_approvals"]
                .as_array()
                .is_some_and(|pending| pending.len() == 1)
    })
    .await;
    let pending_body = http
        .get(device.url("/api/local/approvals"))
        .send()
        .await
        .expect("approvals answer")
        .text()
        .await
        .expect("approvals body");
    let pending: Value = serde_json::from_str(&pending_body).expect("approvals JSON");
    let approval_id = pending["pending"][0]["approval_id"]
        .as_str()
        .expect("pending approval id")
        .to_owned();

    let (status, _, _) = mcp_rpc(
        &http,
        &device,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 30, "reason": "caller changed its mind" }
        }),
    )
    .await;
    assert_eq!(status, 202, "notifications/cancelled is accepted");

    // rmcp drops the response of an explicitly cancelled request (the request token is gone), so
    // the response stream ends without a result frame; the observable outcome is the audit row.
    let _raw = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("the cancelled call's stream ends")
        .expect("the call task joins");

    let cancelled = wait_audit(&device, "approval cancelled by explicit cancel", |row| {
        row["event"] == "approval.decided"
            && row["approval_id"] == approval_id.as_str()
            && row["state"] == "cancelled"
    })
    .await;
    assert_eq!(cancelled["decision"], "cancelled");
    assert_eq!(
        cancelled["reason"], "operator_cancelled",
        "explicit notifications/cancelled is a caller cancel, not caller_disconnected: {cancelled}"
    );
    assert_ne!(cancelled["reason"], "caller_disconnected");
    assert!(
        !device.workspace().join("cancelled-by-client.txt").exists(),
        "the cancelled ask never ran"
    );
    wait_audit(&device, "approval-cancelled end row", |row| {
        row["event"] == "end"
            && row["tool"] == "files.write"
            && row["error_kind"] == "approval_cancelled"
    })
    .await;
    wait_operator(
        &http,
        &device,
        "call drained, task still attached",
        |snapshot| {
            snapshot["in_flight"]
                .as_array()
                .is_some_and(|calls| calls.is_empty())
                && snapshot["pending_approvals"]
                    .as_array()
                    .is_some_and(|pending| pending.is_empty())
                && snapshot["tasks"].as_array().is_some_and(|tasks| {
                    tasks.iter().any(|task| {
                        task["task_id"] == task_key.as_str() && task["ai_detached"] == false
                    })
                })
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        !device
            .audit()
            .iter()
            .any(|row| row["event"] == "task.detached" && row["task_id"] == task_id.as_str()),
        "an explicit cancel is not a disconnect and never detaches the task"
    );
}

#[tokio::test]
async fn a_closed_session_detaches_every_running_task_of_the_holder() {
    let device = Device::start("multi-task-detach");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let _page = open_page(&http, &device).await;
    let sid = mcp_initialize(&http, &device).await;
    let first = mcp_tool_call(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "First live task" }),
    )
    .await;
    let first_id = task_id_of(&first);
    let second = mcp_tool_call(
        &http,
        &device,
        &sid,
        3,
        "task.begin",
        json!({ "title": "Second live task on the same session" }),
    )
    .await;
    let second_id = task_id_of(&second);
    assert_ne!(first_id, second_id);

    let deleted = http
        .delete(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
        .header("x-summrise-client-id", "disconnect-test")
        .header("x-summrise-client-name", "Disconnect test")
        .header("x-summrise-client-version", "0.1.0")
        .header("mcp-session-id", &sid)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .expect("DELETE answers");
    assert!(
        matches!(deleted.status().as_u16(), 200 | 202 | 204),
        "DELETE closes the stateful session: {}",
        deleted.status()
    );

    // R5: the connection's current task is the second one, but the first live task owned by the
    // same holder detaches too (not only current + in-flight).
    for task_id in [&first_id, &second_id] {
        let row = wait_audit(&device, "task.detached for every live task", |row| {
            row["event"] == "task.detached" && row["task_id"] == task_id.as_str()
        })
        .await;
        assert_eq!(row["by"], "install", "AI holder attribution: {row}");
        assert_eq!(row["cause"], "disconnect");
    }
    wait_operator(&http, &device, "both tasks detached", |snapshot| {
        snapshot["tasks"].as_array().is_some_and(|tasks| {
            [first_id.as_str(), second_id.as_str()].iter().all(|id| {
                tasks
                    .iter()
                    .any(|task| task["task_id"] == *id && task["ai_detached"] == true)
            })
        })
    })
    .await;
}
