#![cfg(unix)]
//! Real-process end-to-end contract for the final UI/MCP surface on one plain local device.
//!
//! Five `summrise-device` boots with fresh temp dirs and loopback ports: the real binary, real
//! install token, real `/mcp` stateful sessions, the real page door `POST /api/local/mcp`, real
//! `/events` SSE presence, real approval decisions, real operator pause/takeover/handback/end,
//! real PTY sessions and the real source-driven `/api/local/observe` SSE stream. No in-process
//! router, no fixture state.
//!
//! 1. `ai_door_core_profile_tasks_caps_and_internal_refusals` — install-token `/mcp`:
//!    `clientInfo` → `tools/list` core profile (task.*, browser.click/type, no txn.*, no
//!    browser.cast, no full-profile management tools); `txn.begin` and `browser.cast` by name
//!    are refused with zero auto task and zero audit rows; a bare `host.facts` auto-creates an
//!    auto task (scrubbed title) visible in `GET /api/local/tasks`; explicit `task.begin`
//!    plan/key replay and `task_key_conflict`; `task.update`/`status`/`list`; `files.read`
//!    default 64 KiB page + cursor reassembly and explicit `max_bytes` full read; `runs.exec`
//!    default 64 KiB output cap (`truncated` + `note`, `next:null`, no re-run hint) and explicit
//!    `max_output_bytes` larger pages; run sessions attach to the task;
//!    `task.end` receipt keeps the run readable and refuses a later call naming the ended task;
//!    a later bare call starts a fresh auto task.
//! 2. `page_door_keeps_raw_legacy_shapes` — `POST /api/local/mcp` (Panel): full tool catalogue
//!    including the internal `txn.*`/`browser.cast`; `files.read` >64 KiB returns the raw full
//!    file in one block (no first-64K page or metadata); `files.write` returns the raw
//!    `{path, bytes}` JSON shape and writes without an approval (page calls are exempt); the
//!    retired `GET /api/local/presence` route is absent.
//! 3. `approvals_allow_once_deny_and_events_push` — active `/events` SSE presence (no polling
//!    route); policy asks `files.write`; a pending approval appears on `/api/local/approvals`
//!    and as an `approval.requested` event pushed on `/events`; `allow_once` runs the exact
//!    call once (file written, single `approval.decided`); a second call denied writes nothing
//!    and returns `approval_denied`; no argument payload appears in pending/audit rows; a
//!    consumed approval cannot be replayed (409).
//! 4. `pause_takeover_handback_end_page_authority` — global pause refuses AI calls
//!    `operator_paused` while the page door keeps working; task pause refuses `task_paused`;
//!    resume restores the AI; terminal-only takeover refuses the AI with `task_handed_over`
//!    (task.end too) while the page operates the handed-over terminal; handback resumes the
//!    AI; operator end (after pausing) ends the task, refuses the AI and keeps the terminal
//!    with the operator; operator audit rows carry no `txn`.
//! 5. `local_observe_streams_terminal_text_ends_on_task_end` — `/api/local/observe?task=` is
//!    source-driven: `observe.ready` (local source, task, sessions) and terminal
//!    `observe.frame` carrying the real PTY text; opening/reading adds no call/audit rows from
//!    observation; ending the task pushes `observe.end` (`task_ended`), closes the stream, and
//!    leaves exactly one `observe.started` + one `observe.stopped` audit row.
//!
//! Out of scope / honestly not covered here: `/mcp/all` fleet gateway multi-device routing
//! (covered by `group_e2e`, `hostless_e2e`, `mcp_hub` and the observe group tests); image
//! content blocks and raw legacy `screen.capture` / `browser.screenshot` shapes (covered by the
//! media unit tests and the real-Chrome screenshot test); approval expiry/cancel variants
//! (unit/in-process operator tests). See the gate README for the exact run and gaps.

use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How long a real device boot may take before `/api/health` answers ok.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long any page/approval/observe condition may take to appear.
const WAIT_TIMEOUT: Duration = Duration::from_secs(15);
/// The install token fixture (32 bytes as 64 hex, the shape the installer writes).
const TOKEN: [u8; 32] = [0x65; 32];
/// The device-local confirmation policy every boot starts with: only `files.write` asks, so
/// terminal/runs calls proceed and the approval case is deterministic.
const POLICY: &str = r#"{"v":1,"revision":1,"updated_at_ms":1,"default":{"ask_tools":["files.write"],"browser_actions":"allow"},"clients":{}}"#;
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
            "summrise-final-e2e-{}-{nanos}-{}-{label}",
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

/// One real plain-role `summrise-device` process.
struct Device {
    dir: TempDir,
    child: Child,
    port: u16,
}

impl Device {
    fn start(label: &str) -> Device {
        let dir = TempDir::new(label);
        let install = dir.0.join("install");
        let data = dir.0.join("data");
        for path in [&install, &data] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let token_path = data.join("token");
        fs::write(&token_path, format!("{}\n", token_hex())).expect("the install token is written");
        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600))
            .expect("chmod 0600 the install token");
        fs::write(data.join("approval-policy.json"), POLICY)
            .expect("the fixture approval policy is written");
        let logs = dir.0.join("logs");
        fs::create_dir_all(&logs).expect("the log directory is creatable");
        let stdout = File::create(logs.join("device.out")).expect("stdout log");
        let stderr = File::create(logs.join("device.err")).expect("stderr log");
        let port = free_port();
        let mut command = Command::new(env!("CARGO_BIN_EXE_summrise-device"));
        // A stray SUMMRISE_* variable in the test runner's environment must not steer the local
        // boot (the same hygiene `tests/local_mcp.rs` applies).
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SUMMRISE_") {
                command.env_remove(key);
            }
        }
        command
            .arg("--install")
            .arg(&install)
            .arg("--data")
            .arg(&data)
            .arg("--port")
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        let child = command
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

    fn data(&self) -> PathBuf {
        self.dir.0.join("data")
    }

    fn workspace(&self) -> PathBuf {
        self.data().join("workspace")
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(self.dir.0.join("logs").join("device.err")).unwrap_or_default()
    }

    /// `<data>/events.jsonl` rows (the durable audit row log).
    fn audit(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.data().join("events.jsonl")).unwrap_or_default();
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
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
            tokio::time::sleep(Duration::from_millis(40)).await;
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
        if std::thread::panicking() {
            eprintln!(
                "=== device stderr ===\n{}\n=== events.jsonl tail ===\n{}",
                self.stderr_text(),
                self.audit()
                    .iter()
                    .rev()
                    .take(40)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(|row| row.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds")
}

async fn boot(label: &str) -> (Device, reqwest::Client) {
    let device = Device::start(label);
    let http = http_client();
    device.wait_healthy(&http).await;
    (device, http)
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// HTTP / JSON-RPC / SSE helpers
// ─────────────────────────────────────────────────────────────────────────────────────────────

async fn get_json(http: &reqwest::Client, url: &str) -> (u16, Value) {
    let response = http
        .get(url)
        .send()
        .await
        .unwrap_or_else(|error| panic!("GET {url} failed: {error}"));
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, value)
}

async fn get_text(http: &reqwest::Client, url: &str) -> (u16, String) {
    let response = http
        .get(url)
        .send()
        .await
        .unwrap_or_else(|error| panic!("GET {url} failed: {error}"));
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    (status, text)
}

/// A same-origin page `POST` (the local browser gate requires `Origin` + `Sec-Fetch-Site`).
async fn post_page(
    http: &reqwest::Client,
    device: &Device,
    path: &str,
    body: &Value,
) -> (u16, Value) {
    let response = http
        .post(device.url(path))
        .header("origin", device.origin())
        .header("sec-fetch-site", "same-origin")
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|error| panic!("POST {path} failed: {error}"));
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, value)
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

fn tool_call_meta(id: u64, name: &str, arguments: Value, meta: Value) -> Value {
    rpc(
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments, "_meta": { "summrise": meta } }),
    )
}

/// One stateful `/mcp` JSON-RPC request; answers `(HTTP status, session id header, message)`.
async fn mcp_rpc(
    http: &reqwest::Client,
    device: &Device,
    sid: Option<&str>,
    body: Value,
) -> (u16, Option<String>, Value) {
    let mut request = http
        .post(device.url("/mcp"))
        .header("authorization", format!("Bearer {}", token_hex()))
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

async fn mcp_initialize(http: &reqwest::Client, device: &Device, client_name: &str) -> String {
    let (status, sid, message) = mcp_rpc(
        http,
        device,
        None,
        rpc(
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": client_name, "version": "0.1.0" }
            }),
        ),
    )
    .await;
    assert_eq!(status, 200, "initialize answers: {message}");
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

async fn call_tool(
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

async fn call_tool_meta(
    http: &reqwest::Client,
    device: &Device,
    sid: &str,
    id: u64,
    name: &str,
    arguments: Value,
    meta: Value,
) -> Value {
    let (status, _, message) = mcp_rpc(
        http,
        device,
        Some(sid),
        tool_call_meta(id, name, arguments, meta),
    )
    .await;
    assert_eq!(
        status, 200,
        "{name} answers on the stateful session: {message}"
    );
    message
}

/// A tool call that runs concurrently (approval waits) and returns the JSON-RPC message.
fn spawn_call(
    http: reqwest::Client,
    origin: String,
    sid: String,
    id: u64,
    name: &'static str,
    arguments: Value,
) -> tokio::task::JoinHandle<Value> {
    tokio::spawn(async move {
        let response = http
            .post(format!("{origin}/mcp"))
            .header("authorization", format!("Bearer {}", token_hex()))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-session-id", &sid)
            .header("mcp-protocol-version", "2025-06-18")
            .body(tool_call(id, name, arguments).to_string())
            .send()
            .await
            .expect("the MCP call answers");
        assert_eq!(response.status().as_u16(), 200, "the MCP call is accepted");
        let text = response.text().await.unwrap_or_default();
        if text.trim_start().starts_with('{') {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        } else {
            sse_message(&text)
        }
    })
}

/// The parsed JSON text of a successful tool result.
fn ok_json(message: &Value, label: &str) -> Value {
    assert_eq!(
        message["result"]["isError"],
        json!(false),
        "{label} succeeds: {message}"
    );
    let text = message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} answers text: {message}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("{label} text is JSON ({error}): {text}"))
}

fn ok_text(message: &Value, label: &str) -> String {
    assert_eq!(
        message["result"]["isError"],
        json!(false),
        "{label} succeeds: {message}"
    );
    message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} answers text: {message}"))
        .to_owned()
}

fn is_refused(message: &Value) -> bool {
    message.get("error").is_some() || message["result"]["isError"] == json!(true)
}

fn refusal_code(message: &Value) -> Option<String> {
    if let Some(code) = message["result"]["structuredContent"]["code"].as_str() {
        return Some(code.to_owned());
    }
    if let Some(code) = message["error"]["code"].as_str() {
        return Some(code.to_owned());
    }
    if message["error"]["code"].is_number() {
        return Some(format!("jsonrpc:{}", message["error"]["code"]));
    }
    if message["result"]["isError"] == json!(true) {
        return Some("is_error".to_owned());
    }
    None
}

fn assert_refused(message: &Value, label: &str, expected: &[&str]) {
    assert!(
        is_refused(message),
        "{label} must be refused, but succeeded: {message}"
    );
    let code = refusal_code(message).unwrap_or_else(|| "unknown".to_owned());
    if !expected.is_empty() {
        assert!(
            expected.contains(&code.as_str()),
            "{label} refused with {code:?}, expected one of {expected:?}: {message}"
        );
    }
}

/// `POST /api/local/mcp`: the page's raw JSON-RPC door (same-origin headers, no token).
async fn page_call(
    http: &reqwest::Client,
    device: &Device,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let answer = post_page_raw(http, device, &tool_call(id, name, arguments)).await;
    assert!(
        answer.get("error").is_none(),
        "page {name} has no protocol error: {answer}"
    );
    answer
}

async fn post_page_raw(http: &reqwest::Client, device: &Device, body: &Value) -> Value {
    let response = http
        .post(device.url("/api/local/mcp"))
        .header("origin", device.origin())
        .header("sec-fetch-site", "same-origin")
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("the page MCP door answers");
    assert_eq!(response.status().as_u16(), 200, "page JSON-RPC is answered");
    let text = response.text().await.unwrap_or_default();
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("page MCP must answer one JSON document ({error}): {text}"))
}

// ── /events SSE page presence ────────────────────────────────────────────────────────────────

/// A live `/events` connection whose received text is collected in the background. Dropping it
/// closes the connection (and with it the page-presence lease).
struct PageEvents {
    text: Arc<Mutex<String>>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for PageEvents {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl PageEvents {
    fn text(&self) -> String {
        self.text.lock().expect("events collector").clone()
    }
}

async fn open_events(http: &reqwest::Client, device: &Device) -> PageEvents {
    let response = http
        .get(device.url("/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("the /events stream opens");
    assert_eq!(
        response.status().as_u16(),
        200,
        "the local /events stream is served"
    );
    let text = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&text);
    let handle = tokio::spawn(async move {
        let mut response = response;
        while let Ok(Some(chunk)) = response.chunk().await {
            let chunk = String::from_utf8_lossy(&chunk).into_owned();
            let mut buffer = sink.lock().expect("events collector");
            buffer.push_str(&chunk);
            if buffer.len() > 1_000_000 {
                let drain = buffer.len() - 500_000;
                buffer.drain(..drain);
            }
        }
    });
    // Presence is derived from active `/events` connections; the operator snapshot is the
    // bounded read that proves the lease is live before an approval-asking call.
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let (status, snapshot) = get_json(http, &device.url("/api/local/operator")).await;
        if status == 200 && snapshot["page_present"] == json!(true) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the page never became present on /events: {snapshot}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    PageEvents { text, handle }
}

async fn wait_events_text(events: &PageEvents, label: &str, needle: &str) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let text = events.text();
        if text.contains(needle) {
            return;
        }
        if Instant::now() >= deadline {
            let tail: String = text
                .chars()
                .rev()
                .take(2000)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            panic!("timed out waiting for /events to carry {label} ({needle:?}); tail: {tail}");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// ── /api/local/observe SSE reader ────────────────────────────────────────────────────────────

struct SseReader {
    response: reqwest::Response,
    buffer: String,
}

impl SseReader {
    /// The next named SSE event, or `None` on EOF/timeout. Named events only (`event:` + `data:`).
    async fn next_event(&mut self, timeout: Duration) -> Option<(String, Value)> {
        loop {
            if let Some(pos) = self.buffer.find("\n\n") {
                let block = self.buffer[..pos].to_owned();
                self.buffer.drain(..pos + 2);
                let mut event = String::new();
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(rest) = line.strip_prefix("event: ") {
                        event = rest.trim().to_owned();
                    } else if let Some(rest) = line.strip_prefix("data: ") {
                        data.push_str(rest);
                    }
                }
                if event.is_empty() && data.is_empty() {
                    continue;
                }
                let value = serde_json::from_str(&data).unwrap_or(Value::Null);
                return Some((event, value));
            }
            match tokio::time::timeout(timeout, self.response.chunk()).await {
                Ok(Ok(Some(bytes))) => {
                    self.buffer.push_str(&String::from_utf8_lossy(&bytes));
                }
                Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return None,
            }
        }
    }
}

async fn wait_audit(device: &Device, label: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(row) = device.audit().into_iter().find(|row| predicate(row)) {
            return row;
        }
        if Instant::now() >= deadline {
            let rows = device.audit();
            panic!(
                "timed out waiting for audit row: {label}; audit tail: {:?}",
                &rows[rows.len().saturating_sub(15)..]
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// 1. AI door: core profile, tasks, caps, internal refusals
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn ai_door_core_profile_tasks_caps_and_internal_refusals() {
    let (device, http) = boot("ai-door").await;
    let sid = mcp_initialize(&http, &device, "final-e2e-ai").await;

    // ── tools/list: lean core profile, no internal tools, no full-profile management ──
    let (status, _, listed) =
        mcp_rpc(&http, &device, Some(&sid), rpc(2, "tools/list", json!({}))).await;
    assert_eq!(status, 200, "tools/list answers: {listed}");
    let names: Vec<String> = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list returns tools: {listed}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    eprintln!("core tools/list count = {}", names.len());
    for required in [
        "task.begin",
        "task.update",
        "task.end",
        "task.status",
        "task.list",
        "browser.click",
        "browser.type",
        "browser.eval",
        "terminal.create",
        "terminal.write",
        "runs.exec",
        "files.read",
        "files.write",
        "host.facts",
    ] {
        assert!(
            names.iter().any(|name| name == required),
            "core profile advertises {required}: {names:?}"
        );
    }
    for banned in ["txn.begin", "txn.commit", "txn.abort", "browser.cast"] {
        assert!(
            !names.iter().any(|name| name == banned),
            "the AI door never advertises {banned}: {names:?}"
        );
    }
    assert!(
        !names.iter().any(|name| name.starts_with("txn.")),
        "no txn.* tool is advertised to AI: {names:?}"
    );
    for full_only in [
        "host.restart",
        "monitor.add",
        "system.process_list",
        "journal.read",
    ] {
        assert!(
            !names.iter().any(|name| name == full_only),
            "the default core profile hides full-profile {full_only}: {names:?}"
        );
    }

    // ── internal tools refused by name at call time: zero auto task, zero audit rows ──
    let txn_refused = call_tool(
        &http,
        &device,
        &sid,
        3,
        "txn.begin",
        json!({ "purpose": "internal task probe" }),
    )
    .await;
    assert_refused(&txn_refused, "AI txn.begin", &[]);
    eprintln!(
        "AI txn.begin refusal code = {:?}",
        refusal_code(&txn_refused)
    );
    let cast_refused = call_tool(
        &http,
        &device,
        &sid,
        4,
        "browser.cast",
        json!({ "target": "browser:00000000000000000000000000000000" }),
    )
    .await;
    assert_refused(&cast_refused, "AI browser.cast", &[]);
    eprintln!(
        "AI browser.cast refusal code = {:?}",
        refusal_code(&cast_refused)
    );

    let (status, tasks) = get_json(&http, &device.url("/api/local/tasks")).await;
    assert_eq!(status, 200, "tasks page read: {tasks}");
    assert_eq!(
        tasks["total"], 0,
        "internal tool refusals created no task: {tasks}"
    );
    let audit = device.audit();
    assert!(
        !audit
            .iter()
            .any(|row| row["tool"] == "txn.begin" || row["tool"] == "browser.cast"),
        "internal tool refusals wrote no call audit rows: {audit:?}"
    );

    // ── a bare call auto-creates an ad-hoc task (origin auto, scrubbed title, no plan) ──
    let facts = call_tool(&http, &device, &sid, 5, "host.facts", json!({})).await;
    assert_eq!(
        facts["result"]["isError"],
        json!(false),
        "host.facts succeeds: {facts}"
    );
    let auto_task = {
        let (status, tasks) = get_json(&http, &device.url("/api/local/tasks")).await;
        assert_eq!(status, 200, "tasks page read: {tasks}");
        let rows = tasks["tasks"].as_array().expect("tasks array");
        let auto = rows
            .iter()
            .find(|task| task["origin"] == "auto")
            .unwrap_or_else(|| panic!("the bare call auto task appears on the page: {tasks}"));
        assert_eq!(auto["state"], "running", "{auto}");
        assert_eq!(auto["paused"], false, "{auto}");
        assert_eq!(auto["ai_detached"], false, "{auto}");
        assert_eq!(auto["plan_steps"], 0, "an auto task has no plan: {auto}");
        let title = auto["title"].as_str().expect("auto task title");
        assert!(
            title.starts_with("host.facts"),
            "the auto title is derived from the tool: {title:?}"
        );
        assert!(
            !title.contains('\n') && !title.contains('\r') && title.len() <= 200,
            "the auto title is one bounded scrubbed line: {title:?}"
        );
        assert_eq!(auto["client"]["name"], "final-e2e-ai", "{auto}");
        auto["task_id"].as_str().expect("auto task id").to_owned()
    };

    // ── explicit task.begin with plan/key, idempotent replay, key conflict ──
    let begin_body = json!({
        "title": "Fix checkout",
        "plan": ["Read code", "Patch"],
        "key": "final-e2e-flow-1"
    });
    let begun = call_tool(&http, &device, &sid, 6, "task.begin", begin_body.clone()).await;
    let begin = ok_json(&begun, "task.begin");
    let task_id = begin["task_id"].as_str().expect("task id").to_owned();
    assert_ne!(task_id, auto_task, "explicit begin mints a new task");
    assert_eq!(begin["state"], "running", "{begin}");
    assert_eq!(begin["plan"][0]["title"], "Read code", "{begin}");
    assert_eq!(begin["plan"][1]["title"], "Patch", "{begin}");
    assert!(
        begin.get("txn").is_none(),
        "D11: no txn in a task answer: {begin}"
    );

    let replay = call_tool(&http, &device, &sid, 7, "task.begin", begin_body.clone()).await;
    let replay = ok_json(&replay, "task.begin replay");
    assert_eq!(
        replay["task_id"],
        json!(task_id),
        "the key replay returns the same task: {replay}"
    );
    let conflict = call_tool(
        &http,
        &device,
        &sid,
        8,
        "task.begin",
        json!({ "title": "Different title", "plan": ["Read code", "Patch"], "key": "final-e2e-flow-1" }),
    )
    .await;
    assert_refused(
        &conflict,
        "same key with a different title",
        &["task_key_conflict"],
    );

    // ── task.update / task.status / task.list ──
    let updated = call_tool(
        &http,
        &device,
        &sid,
        9,
        "task.update",
        json!({
            "task_id": task_id,
            "title": "Fix checkout final",
            "plan": ["Read code", "Patch", "Test"]
        }),
    )
    .await;
    let updated = ok_json(&updated, "task.update");
    assert_eq!(updated["title"], "Fix checkout final", "{updated}");
    assert_eq!(
        updated["plan"].as_array().map(Vec::len),
        Some(3),
        "{updated}"
    );
    assert_eq!(updated["state"], "running", "{updated}");

    let status_msg = call_tool(
        &http,
        &device,
        &sid,
        10,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    let status_json = ok_json(&status_msg, "task.status");
    assert_eq!(status_json["task_id"], json!(task_id), "{status_json}");
    assert_eq!(status_json["state"], "running", "{status_json}");
    assert_eq!(status_json["title"], "Fix checkout final", "{status_json}");
    assert_eq!(
        status_json["client"]["name"], "final-e2e-ai",
        "{status_json}"
    );
    assert_eq!(status_json["client"]["version"], "0.1.0", "{status_json}");
    assert_eq!(status_json["paused"], false, "{status_json}");
    assert_eq!(status_json["ai_detached"], false, "{status_json}");

    let listed_msg = call_tool(
        &http,
        &device,
        &sid,
        11,
        "task.list",
        json!({ "limit": 10 }),
    )
    .await;
    let listed_tasks = ok_json(&listed_msg, "task.list");
    let ids: Vec<&str> = listed_tasks["tasks"]
        .as_array()
        .expect("tasks array")
        .iter()
        .filter_map(|task| task["task_id"].as_str())
        .collect();
    assert!(
        ids.contains(&task_id.as_str()),
        "task.list names the explicit task: {ids:?}"
    );
    assert!(
        ids.contains(&auto_task.as_str()),
        "task.list names the auto task: {ids:?}"
    );
    let explicit_row = listed_tasks["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["task_id"] == json!(task_id))
        .expect("explicit row");
    assert_eq!(explicit_row["origin"], "api", "{explicit_row}");

    // ── files.read: 64 KiB default page + cursor/full reassembly, explicit max_bytes ──
    let big = "a".repeat(200_000);
    fs::write(device.workspace().join("big.txt"), &big).expect("the big file is writable");
    let first = call_tool(
        &http,
        &device,
        &sid,
        12,
        "files.read",
        json!({ "path": "big.txt" }),
    )
    .await;
    assert_eq!(first["result"]["isError"], json!(false), "{first}");
    let blocks = first["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(
        blocks.len(),
        2,
        "the AI page plus its metadata block: {first}"
    );
    let page = blocks[0]["text"].as_str().expect("page text");
    assert_eq!(page.len(), 64 * 1024, "the AI default page is 64 KiB");
    let mut metadata: Value =
        serde_json::from_str(blocks[1]["text"].as_str().expect("metadata JSON")).expect("metadata");
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert_eq!(metadata["bytes"], 200_000, "{metadata}");
    assert_eq!(metadata["next_cursor"], 65_536, "{metadata}");
    assert_eq!(metadata["next"]["tool"], "files.read", "{metadata}");
    assert_eq!(
        metadata["next"]["arguments"]["cursor"], 65_536,
        "{metadata}"
    );
    let mut collected = page.to_owned();
    let mut pages = 1;
    while let Some(args) = metadata["next"]["arguments"].as_object() {
        pages += 1;
        assert!(
            pages <= 10,
            "the file pages in a small number of steps: {metadata}"
        );
        let next = call_tool(
            &http,
            &device,
            &sid,
            12 + pages as u64,
            "files.read",
            Value::Object(args.clone()),
        )
        .await;
        assert_eq!(next["result"]["isError"], json!(false), "{next}");
        let blocks = next["result"]["content"]
            .as_array()
            .expect("content blocks");
        collected.push_str(blocks[0]["text"].as_str().expect("page text"));
        metadata = serde_json::from_str(blocks[1]["text"].as_str().expect("metadata JSON"))
            .expect("metadata");
    }
    assert_eq!(
        collected, big,
        "the pages reassemble the file byte for byte"
    );
    assert_eq!(metadata["truncated"], false, "{metadata}");
    assert_eq!(metadata["next"], Value::Null, "{metadata}");

    let whole = call_tool(
        &http,
        &device,
        &sid,
        30,
        "files.read",
        json!({ "path": "big.txt", "max_bytes": 200_000 }),
    )
    .await;
    assert_eq!(whole["result"]["isError"], json!(false), "{whole}");
    let whole_blocks = whole["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(
        whole_blocks.len(),
        1,
        "the whole file fits one plain block: {whole}"
    );
    assert_eq!(whole_blocks[0]["text"].as_str().expect("text"), big);

    // ── runs.exec: default 64 KiB output cap, explicit max_output_bytes, run session kept ──
    let command = "yes x | head -c 200000";
    let capped = call_tool(
        &http,
        &device,
        &sid,
        31,
        "runs.exec",
        json!({ "command": command, "shell": true }),
    )
    .await;
    let capped = ok_json(&capped, "runs.exec capped");
    assert_eq!(capped["exit_code"], 0, "{capped}");
    assert_eq!(
        capped["stdout"].as_str().expect("stdout").len(),
        65_536,
        "{capped}"
    );
    assert_eq!(capped["stderr"], "", "{capped}");
    assert_eq!(capped["truncated"], true, "{capped}");
    assert_eq!(capped["stdout_bytes"], 200_000, "{capped}");
    assert_eq!(capped["stderr_bytes"], 0, "{capped}");
    assert_eq!(capped["returned_bytes"], 65_536, "{capped}");
    assert_eq!(capped["cap_bytes"], 65_536, "{capped}");
    // M1: an over-cap run offers NO re-run hint (`next` is null) — following one would execute
    // the command again; the note redirects to a file read instead.
    assert_eq!(
        capped["next"],
        Value::Null,
        "a cut run offers no re-run hint: {capped}"
    );
    assert!(
        capped["note"]
            .as_str()
            .is_some_and(|note| note.contains("files.read") && note.contains("no next")),
        "the note redirects to a file instead of re-running: {capped}"
    );
    assert!(
        !capped.to_string().contains("max_output_bytes"),
        "no hint echoes the command arguments: {capped}"
    );
    assert!(
        capped["id"].as_str().is_some_and(|id| !id.is_empty()),
        "{capped}"
    );
    assert_eq!(capped["timed_out"], false, "{capped}");

    // An explicit larger page is a fresh call (never a `next` replay): 128 KiB returns the next
    // 128 KiB of the same 200 KB output, still marked cut with no re-run hint.
    let half = call_tool(
        &http,
        &device,
        &sid,
        32,
        "runs.exec",
        json!({ "command": command, "shell": true, "max_output_bytes": 131_072 }),
    )
    .await;
    let half = ok_json(&half, "runs.exec explicit 128 KiB");
    assert_eq!(half["exit_code"], 0, "{half}");
    assert_eq!(
        half["stdout"].as_str().expect("stdout").len(),
        131_072,
        "{half}"
    );
    assert_eq!(half["truncated"], true, "{half}");
    assert_eq!(half["stdout_bytes"], 200_000, "{half}");
    assert_eq!(half["cap_bytes"], 131_072, "{half}");
    assert_eq!(half["next"], Value::Null, "{half}");

    // The explicit ceiling-sized request returns the whole output, uncut and with no hint.
    let more = call_tool(
        &http,
        &device,
        &sid,
        33,
        "runs.exec",
        json!({ "command": command, "shell": true, "max_output_bytes": 200_000 }),
    )
    .await;
    let more = ok_json(&more, "runs.exec explicit");
    assert_eq!(more["exit_code"], 0, "{more}");
    assert_eq!(
        more["stdout"].as_str().expect("stdout").len(),
        200_000,
        "{more}"
    );
    assert_eq!(more["truncated"], false, "{more}");
    assert!(
        more.get("next").is_none(),
        "no next hint when nothing was cut: {more}"
    );

    // A second, still-running run attaches as a task session (one run = one task Session).
    let live = call_tool(
        &http,
        &device,
        &sid,
        33,
        "runs.exec",
        json!({ "command": "sh", "args": ["-c", "sleep 0.8; printf run-kept"], "wait": false }),
    )
    .await;
    let live = ok_json(&live, "runs.exec async");
    let live_run = live["id"].as_str().expect("async run id").to_owned();
    assert_eq!(live["state"], "accepted", "{live}");
    let status_msg = call_tool(
        &http,
        &device,
        &sid,
        34,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    let status_json = ok_json(&status_msg, "task.status with run");
    let run_session = status_json["sessions"]
        .as_array()
        .expect("task sessions")
        .iter()
        .find(|row| row["kind"] == "run" && row["target"] == json!(live_run))
        .unwrap_or_else(|| panic!("the run session is listed on the task: {status_json}"));
    assert_eq!(run_session["tool"], "runs.exec", "{run_session}");
    assert_eq!(run_session["state"], "open", "{run_session}");

    // ── task.end: receipt, retained status, ended-task refusal, kept run, fresh auto task ──
    let ended = call_tool(
        &http,
        &device,
        &sid,
        35,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed", "reason": "done" }),
    )
    .await;
    let receipt = ok_json(&ended, "task.end");
    assert_eq!(receipt["task_id"], json!(task_id), "{receipt}");
    assert_eq!(receipt["state"], "completed", "{receipt}");
    assert_eq!(receipt["reason"], "done", "{receipt}");
    assert!(receipt["calls"].as_u64().unwrap_or(0) >= 5, "{receipt}");
    assert!(receipt["sessions"].as_u64().unwrap_or(0) >= 1, "{receipt}");

    let after_status = call_tool(
        &http,
        &device,
        &sid,
        36,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    let after_status = ok_json(&after_status, "task.status after end");
    assert_eq!(after_status["state"], "completed", "{after_status}");

    let ended_call = call_tool_meta(
        &http,
        &device,
        &sid,
        37,
        "files.list",
        json!({ "path": "." }),
        json!({ "task": task_id }),
    )
    .await;
    assert_refused(&ended_call, "call naming an ended task", &["task_ended"]);

    // The run began under the ended task and is still readable after `task.end`. It finishes on
    // its own (~0.8 s); `runs.get` is refused while the run is still live and the per-tool
    // refusal budget is bounded, so wait once and then read it back at a slow cadence (never
    // hammer it in a tight poll loop).
    tokio::time::sleep(Duration::from_millis(1_400)).await;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    let run_kept = loop {
        let msg = call_tool(
            &http,
            &device,
            &sid,
            38,
            "runs.get",
            json!({ "id": live_run }),
        )
        .await;
        if msg["result"]["isError"] == json!(false) {
            let row = ok_json(&msg, "runs.get after task.end");
            if row["exit_code"] == json!(0) {
                break row;
            }
        } else {
            let code = refusal_code(&msg).unwrap_or_default();
            assert_ne!(
                code, "rate_limited",
                "runs.get must not be polled into the refusal budget: {msg}"
            );
        }
        assert!(
            Instant::now() < deadline,
            "the kept run did not finish/read back after task.end: {msg}"
        );
        tokio::time::sleep(Duration::from_millis(700)).await;
    };
    assert_eq!(
        run_kept["id"],
        json!(live_run),
        "the run is kept after task.end: {run_kept}"
    );
    assert_eq!(
        run_kept["exit_code"], 0,
        "the kept run completed: {run_kept}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// 2. Page / legacy door: raw capability shapes, no AI caps, internal tools callable
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn page_door_keeps_raw_legacy_shapes() {
    let (device, http) = boot("page-door").await;
    let big = "p".repeat(200_000);
    fs::write(device.workspace().join("big.txt"), &big).expect("the big file is writable");

    // The page's raw door uses the legacy transaction machinery: one machine-scope transaction
    // (`txn.begin {purpose}`) carries the page's non-terminal calls, exactly as `local_mcp.rs`
    // drives it. Internal `txn.*` stay callable here.
    let begun = page_call(
        &http,
        &device,
        1,
        "txn.begin",
        json!({ "purpose": "final-e2e page work" }),
    )
    .await;
    let begun: Value = serde_json::from_str(
        begun["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("page txn.begin answers text: {begun}")),
    )
    .expect("page txn.begin answers JSON");
    let page_txn = begun["txn"]
        .as_str()
        .unwrap_or_else(|| panic!("page txn.begin answers a txn id: {begun}"))
        .to_owned();

    // The page door keeps the whole registry, internal tools included (profiles filter AI only).
    let page_list = post_page_raw(&http, &device, &rpc(1, "tools/list", json!({}))).await;
    let names: Vec<String> = page_list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("page tools/list: {page_list}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    assert!(
        names.len() >= 40,
        "the page sees the machine catalogue: {}",
        names.len()
    );
    for legacy in [
        "txn.begin",
        "txn.commit",
        "txn.abort",
        "browser.cast",
        "files.read",
    ] {
        assert!(
            names.iter().any(|name| name == legacy),
            "the page catalogue keeps {legacy}: {names:?}"
        );
    }

    // files.read >64 KiB through the page door: the raw full file text in one block, no page
    // metadata, no truncation — the AI caps apply only to AI doors.
    let read = page_call(
        &http,
        &device,
        2,
        "files.read",
        json!({ "path": "big.txt", "txn": page_txn }),
    )
    .await;
    assert_eq!(read["result"]["isError"], json!(false), "{read}");
    let blocks = read["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(
        blocks.len(),
        1,
        "the page gets the raw capability answer, not an AI page + metadata block: {read}"
    );
    assert_eq!(
        blocks[0]["text"].as_str().expect("raw file text"),
        big,
        "the page reads the whole file without the 64 KiB AI cap"
    );

    // files.write through the page door: raw {path, bytes} JSON, written without approval even
    // though the policy asks files.write for AI callers (page calls are exempt).
    let write = page_call(
        &http,
        &device,
        3,
        "files.write",
        json!({ "path": "page-raw.txt", "content": "page-raw-content", "txn": page_txn }),
    )
    .await;
    assert_eq!(write["result"]["isError"], json!(false), "{write}");
    let blocks = write["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(blocks.len(), 1, "one raw JSON block: {write}");
    let written: Value = serde_json::from_str(blocks[0]["text"].as_str().expect("raw JSON"))
        .expect("files.write raw JSON shape");
    assert_eq!(written["path"], "page-raw.txt", "{written}");
    assert_eq!(written["bytes"], "page-raw-content".len(), "{written}");
    assert_eq!(
        fs::read_to_string(device.workspace().join("page-raw.txt")).expect("written file"),
        "page-raw-content"
    );
    assert_eq!(
        device
            .audit()
            .iter()
            .filter(|row| row["event"] == "approval.requested")
            .count(),
        0,
        "a page write never raises an approval for itself"
    );

    let commit = page_call(&http, &device, 4, "txn.commit", json!({ "txn": page_txn })).await;
    let committed: Value = serde_json::from_str(
        commit["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("page txn.commit answers text: {commit}")),
    )
    .expect("page txn.commit answers JSON");
    assert_eq!(committed["state"], "committed", "{committed}");
    assert_eq!(committed["by"]["kind"], "panel", "{committed}");

    // The retired heartbeat/presence route is not mounted: presence comes from /events alone.
    let (status, body) = get_text(&http, &device.url("/api/local/presence")).await;
    assert!(
        status == 404 || status == 405,
        "GET /api/local/presence must be absent (404/405), got {status}: {body}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// 3. Approvals: allow once, deny, events push, single use, no argument payloads
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn approvals_allow_once_deny_and_events_push() {
    let (device, http) = boot("approvals").await;
    let events = open_events(&http, &device).await;

    // The policy read: default asks files.write, revision 1, page present.
    let (status, policy) = get_json(&http, &device.url("/api/local/approvals/policy")).await;
    assert_eq!(status, 200, "policy read: {policy}");
    let ask = policy["default"]["ask_tools"]
        .as_array()
        .expect("default ask_tools");
    assert!(
        ask.iter().any(|tool| tool == "files.write"),
        "the fixture policy asks files.write: {policy}"
    );
    assert_eq!(policy["page_present"], json!(true), "{policy}");

    let sid = mcp_initialize(&http, &device, "final-e2e-approvals").await;
    let begun = call_tool(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Approval flow" }),
    )
    .await;
    let task_id = ok_json(&begun, "task.begin")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();

    // ── allow_once: pending on the page + pushed event, exact call runs once ──
    let allow_content = "APPROVAL_ALLOWED_CONTENT_ONCE";
    let allow_call = spawn_call(
        http.clone(),
        device.origin(),
        sid.clone(),
        3,
        "files.write",
        json!({ "path": "approved-once.txt", "content": allow_content }),
    );
    let approval_id = wait_audit(&device, "approval.requested row", |row| {
        row["event"] == "approval.requested" && row["tool"] == "files.write"
    })
    .await["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    wait_events_text(&events, "approval.requested", "approval.requested").await;

    let (status, pending) = get_json(&http, &device.url("/api/local/approvals")).await;
    assert_eq!(status, 200, "{pending}");
    let pending_row = pending["pending"]
        .as_array()
        .expect("pending array")
        .iter()
        .find(|row| row["approval_id"] == json!(approval_id))
        .unwrap_or_else(|| panic!("the pending approval is listed: {pending}"));
    assert_eq!(pending_row["tool"], "files.write", "{pending_row}");
    assert_eq!(pending_row["state"], "pending", "{pending_row}");
    assert!(
        !pending.to_string().contains(allow_content),
        "pending rows never carry the argument payload: {pending}"
    );

    let (status, decided) = post_page(
        &http,
        &device,
        &format!("/api/local/approvals/{approval_id}/decision"),
        &json!({ "decision": "allow_once" }),
    )
    .await;
    assert_eq!(status, 200, "allow_once accepted: {decided}");
    assert_eq!(decided["state"], "allowed_once", "{decided}");
    let allow_reply = tokio::time::timeout(Duration::from_secs(10), allow_call)
        .await
        .expect("the approved call finishes")
        .expect("the approved call task joins");
    assert_eq!(
        allow_reply["result"]["isError"],
        json!(false),
        "{allow_reply}"
    );
    assert_eq!(
        fs::read_to_string(device.workspace().join("approved-once.txt")).expect("approved file"),
        allow_content,
        "allow_once ran the exact approved call"
    );
    wait_audit(&device, "approval.decided allow_once", |row| {
        row["event"] == "approval.decided"
            && row["approval_id"] == approval_id.as_str()
            && row["decision"] == "allow_once"
            && row["state"] == "allowed_once"
    })
    .await;
    wait_events_text(&events, "approval.decided", "approval.decided").await;

    // The approval is single-use: a replayed decision is refused 409, never a second run.
    let (status, replay) = post_page(
        &http,
        &device,
        &format!("/api/local/approvals/{approval_id}/decision"),
        &json!({ "decision": "allow_once" }),
    )
    .await;
    assert_eq!(
        status, 409,
        "a consumed approval cannot be replayed: {replay}"
    );

    // ── deny: the second call is refused approval_denied and writes nothing ──
    let deny_content = "APPROVAL_DENIED_CONTENT";
    let deny_call = spawn_call(
        http.clone(),
        device.origin(),
        sid.clone(),
        4,
        "files.write",
        json!({ "path": "denied.txt", "content": deny_content }),
    );
    let deny_id = wait_audit(&device, "second approval.requested row", |row| {
        row["event"] == "approval.requested"
            && row["tool"] == "files.write"
            && row["approval_id"] != approval_id.as_str()
    })
    .await["approval_id"]
        .as_str()
        .expect("deny approval id")
        .to_owned();
    let (status, decided) = post_page(
        &http,
        &device,
        &format!("/api/local/approvals/{deny_id}/decision"),
        &json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, 200, "deny accepted: {decided}");
    assert_eq!(decided["state"], "denied", "{decided}");
    let deny_reply = tokio::time::timeout(Duration::from_secs(10), deny_call)
        .await
        .expect("the denied call finishes")
        .expect("the denied call task joins");
    assert_refused(&deny_reply, "denied files.write", &["approval_denied"]);
    assert!(
        !device.workspace().join("denied.txt").exists(),
        "a denied call has no side effect"
    );
    wait_audit(&device, "approval.decided deny", |row| {
        row["event"] == "approval.decided"
            && row["approval_id"] == deny_id.as_str()
            && row["decision"] == "deny"
            && row["state"] == "denied"
    })
    .await;

    // Exactly one approval.decided per approval; no argument payloads anywhere in the audit.
    let audit = device.audit();
    assert_eq!(
        audit
            .iter()
            .filter(|row| row["event"] == "approval.decided"
                && row["approval_id"] == approval_id.as_str())
            .count(),
        1,
        "one decision per approval"
    );
    let audit_text = fs::read_to_string(device.data().join("events.jsonl")).unwrap_or_default();
    assert!(
        !audit_text.contains(allow_content),
        "audit rows carry no argument payloads"
    );
    assert!(
        !audit_text.contains(deny_content),
        "audit rows carry no argument payloads"
    );
    let (_, pending) = get_json(&http, &device.url("/api/local/approvals")).await;
    assert_eq!(
        pending["pending"].as_array().map(Vec::len),
        Some(0),
        "no pending approval is left behind: {pending}"
    );

    // The task is still the current running task; both calls were bound to it.
    let status_msg = call_tool(
        &http,
        &device,
        &sid,
        5,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    let task_status = ok_json(&status_msg, "task.status after approvals");
    assert_eq!(task_status["state"], "running", "{task_status}");
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// 4. Pause / takeover / handback / end with page authority
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn pause_takeover_handback_end_page_authority() {
    let (device, http) = boot("operator").await;
    let _events = open_events(&http, &device).await;
    let sid = mcp_initialize(&http, &device, "final-e2e-operator").await;

    let begun = call_tool(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Operator matrix" }),
    )
    .await;
    let task_id = ok_json(&begun, "task.begin")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let created = call_tool(
        &http,
        &device,
        &sid,
        3,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
    )
    .await;
    let created = ok_json(&created, "terminal.create");
    let session = created["id"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    let ai_write = call_tool(
        &http,
        &device,
        &sid,
        4,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-before\n" }),
    )
    .await;
    assert_eq!(
        ai_write["result"]["isError"],
        json!(false),
        "AI writes before any control: {ai_write}"
    );

    // The page creates its own terminal and opens a session-bound transaction on it (the legacy
    // page path: `terminal.create` is a bootstrap call and takes no transaction; a session-bound
    // transaction is what lets the page write to its own session). This gives the page an
    // independent session it may operate while the AI is paused.
    let pcreated = page_call(
        &http,
        &device,
        6,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
    )
    .await;
    assert_eq!(
        pcreated["result"]["isError"],
        json!(false),
        "page terminal.create: {pcreated}"
    );
    let pcreated: Value = serde_json::from_str(
        pcreated["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("page terminal.create answers text: {pcreated}")),
    )
    .expect("page terminal.create answers JSON");
    let page_session = pcreated["id"]
        .as_str()
        .expect("page terminal id")
        .to_owned();
    let ptbegun = page_call(
        &http,
        &device,
        7,
        "txn.begin",
        json!({ "session": page_session, "purpose": "final-e2e page terminal" }),
    )
    .await;
    assert_eq!(
        ptbegun["result"]["isError"],
        json!(false),
        "page session txn.begin: {ptbegun}"
    );
    let page_before = page_call(
        &http,
        &device,
        8,
        "terminal.write",
        json!({ "id": page_session, "data": "echo page-before\n" }),
    )
    .await;
    assert_eq!(
        page_before["result"]["isError"],
        json!(false),
        "page writes its own terminal: {page_before}"
    );

    // ── global pause: AI refused operator_paused, page door still works ──
    let (status, paused) = post_page(
        &http,
        &device,
        "/api/local/operator/pause",
        &json!({ "scope": "all", "paused": true, "reason": "e2e global pause" }),
    )
    .await;
    assert_eq!(status, 200, "global pause accepted: {paused}");
    assert_eq!(paused["paused"], json!(true), "{paused}");
    let ai_global = call_tool(
        &http,
        &device,
        &sid,
        5,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-global-paused\n" }),
    )
    .await;
    assert_refused(
        &ai_global,
        "AI call while globally paused",
        &["operator_paused"],
    );
    let page_global = page_call(
        &http,
        &device,
        8,
        "terminal.write",
        json!({ "id": page_session, "data": "echo page-global-paused\n" }),
    )
    .await;
    assert_eq!(
        page_global["result"]["isError"],
        json!(false),
        "page call exempt from pause: {page_global}"
    );
    let (status, resumed) = post_page(
        &http,
        &device,
        "/api/local/operator/pause",
        &json!({ "scope": "all", "paused": false, "reason": "e2e global resume" }),
    )
    .await;
    assert_eq!(status, 200, "global resume accepted: {resumed}");
    assert_eq!(resumed["paused"], json!(false), "{resumed}");

    // ── task pause: AI refused task_paused, page door still works ──
    let (status, paused) = post_page(
        &http,
        &device,
        "/api/local/operator/pause",
        &json!({ "scope": "task", "task_id": task_id, "paused": true, "reason": "e2e task pause" }),
    )
    .await;
    assert_eq!(status, 200, "task pause accepted: {paused}");
    assert_eq!(paused["paused"], json!(true), "{paused}");
    let ai_task = call_tool(
        &http,
        &device,
        &sid,
        7,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-task-paused\n" }),
    )
    .await;
    assert_refused(&ai_task, "AI call while task paused", &["task_paused"]);
    let page_paused = page_call(
        &http,
        &device,
        9,
        "terminal.write",
        json!({ "id": session, "data": "echo page-task-paused\n" }),
    )
    .await;
    assert_eq!(
        page_paused["result"]["isError"],
        json!(false),
        "page call works under task pause: {page_paused}"
    );
    let (status, resumed) = post_page(
        &http,
        &device,
        "/api/local/operator/pause",
        &json!({ "scope": "task", "task_id": task_id, "paused": false, "reason": "e2e task resume" }),
    )
    .await;
    assert_eq!(status, 200, "task resume accepted: {resumed}");
    assert_eq!(resumed["paused"], json!(false), "{resumed}");
    let ai_resumed = call_tool(
        &http,
        &device,
        &sid,
        9,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-after-resume\n" }),
    )
    .await;
    assert_eq!(
        ai_resumed["result"]["isError"],
        json!(false),
        "AI resumes after resume: {ai_resumed}"
    );

    // ── terminal-only takeover: AI refused, page operates the handed-over terminal ──
    let (status, takeover) = post_page(
        &http,
        &device,
        &format!("/api/local/operator/tasks/{task_id}/takeover"),
        &json!({ "sessions": [session] }),
    )
    .await;
    assert_eq!(status, 200, "takeover accepted: {takeover}");
    assert_eq!(takeover["state"], "handed_over", "{takeover}");
    let ai_taken = call_tool(
        &http,
        &device,
        &sid,
        10,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-clawback\n" }),
    )
    .await;
    assert_refused(
        &ai_taken,
        "AI call on a handed-over terminal",
        &[
            "task_handed_over",
            "task_session_mismatch",
            "session_not_owned",
        ],
    );
    let ai_end_taken = call_tool(
        &http,
        &device,
        &sid,
        11,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed" }),
    )
    .await;
    assert_refused(
        &ai_end_taken,
        "AI task.end on a handed-over task",
        &["task_handed_over"],
    );
    let page_taken = page_call(
        &http,
        &device,
        12,
        "terminal.write",
        json!({ "id": session, "data": "echo page-after-takeover\n" }),
    )
    .await;
    assert_eq!(
        page_taken["result"]["isError"],
        json!(false),
        "page operates the handed-over terminal: {page_taken}"
    );

    // ── handback: the AI holder operates the terminal again ──
    let (status, handback) = post_page(
        &http,
        &device,
        &format!("/api/local/operator/tasks/{task_id}/handback"),
        &json!({ "sessions": [session] }),
    )
    .await;
    assert_eq!(status, 200, "handback accepted: {handback}");
    assert_eq!(handback["state"], "running", "{handback}");
    let ai_back = call_tool(
        &http,
        &device,
        &sid,
        13,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-after-handback\n" }),
    )
    .await;
    assert_eq!(
        ai_back["result"]["isError"],
        json!(false),
        "AI resumes after handback: {ai_back}"
    );

    // ── end: the operator pauses first, ends the task, keeps the terminal, AI refused ──
    let (status, paused) = post_page(
        &http,
        &device,
        "/api/local/operator/pause",
        &json!({ "scope": "task", "task_id": task_id, "paused": true, "reason": "before end" }),
    )
    .await;
    assert_eq!(status, 200, "pause before end: {paused}");
    let (status, ended) = post_page(
        &http,
        &device,
        &format!("/api/local/operator/tasks/{task_id}/end"),
        &json!({ "outcome": "completed", "reason": "e2e end" }),
    )
    .await;
    assert_eq!(status, 200, "operator end accepted: {ended}");
    assert_eq!(ended["state"], "completed", "{ended}");
    let ai_after_end = call_tool(
        &http,
        &device,
        &sid,
        14,
        "terminal.write",
        json!({ "id": session, "data": "echo ai-after-end\n" }),
    )
    .await;
    assert_refused(
        &ai_after_end,
        "AI call after operator end",
        &[
            "task_ended",
            "task_not_owned",
            "session_not_owned",
            "task_handed_over",
        ],
    );
    let page_list = page_call(&http, &device, 15, "terminal.list", json!({})).await;
    assert_eq!(
        page_list["result"]["isError"],
        json!(false),
        "page terminal.list: {page_list}"
    );
    let sessions: Value = serde_json::from_str(
        page_list["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("terminal.list answers text: {page_list}")),
    )
    .expect("terminal.list answers JSON");
    let kept = sessions
        .as_array()
        .expect("terminal.list array")
        .iter()
        .find(|row| row["id"] == json!(session))
        .unwrap_or_else(|| panic!("the terminal stays live after operator end: {sessions}"));
    assert_eq!(
        kept["holder"]["kind"], "panel",
        "the kept terminal belongs to the operator: {kept}"
    );
    assert_eq!(kept["task_id"], json!(task_id), "{kept}");
    // The ended task is still readable on the page's bounded task read, in its final state.
    let (status, detail) =
        get_json(&http, &device.url(&format!("/api/local/tasks/{task_id}"))).await;
    assert_eq!(status, 200, "ended task detail: {detail}");
    assert_eq!(detail["task"]["state"], "completed", "{detail}");

    // Operator audit trail: every transition audited, operator rows carry no `txn`/arguments.
    let audit = device.audit();
    for event in [
        "operator.paused",
        "operator.resumed",
        "handover.started",
        "handover",
        "task.handed_over",
        "task.handback",
        "task.ended_by_operator",
    ] {
        assert!(
            audit.iter().any(|row| row["event"] == event),
            "missing `{event}` audit row; have: {:?}",
            audit
                .iter()
                .filter_map(|row| row["event"].as_str())
                .collect::<Vec<_>>()
        );
    }
    for row in &audit {
        if row["by"] == "operator" {
            assert!(
                row.get("txn").is_none(),
                "operator row carries no txn: {row}"
            );
            assert!(
                row.get("arguments").is_none(),
                "operator row carries no arguments: {row}"
            );
        }
    }
    let ended_row = audit
        .iter()
        .find(|row| row["event"] == "task.ended_by_operator")
        .expect("end row");
    assert_eq!(ended_row["outcome"], "completed", "{ended_row}");
    assert_eq!(ended_row["reason"], "e2e end", "{ended_row}");
    assert_eq!(ended_row["task_id"], json!(task_id), "{ended_row}");
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// 5. Local observation: source-driven terminal frames, read-only, ends with the task
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn local_observe_streams_terminal_text_ends_on_task_end() {
    let (device, http) = boot("observe").await;
    let sid = mcp_initialize(&http, &device, "final-e2e-observe").await;
    let begun = call_tool(
        &http,
        &device,
        &sid,
        2,
        "task.begin",
        json!({ "title": "Observe terminal" }),
    )
    .await;
    let task_id = ok_json(&begun, "task.begin")["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let created = call_tool(
        &http,
        &device,
        &sid,
        3,
        "terminal.create",
        json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
    )
    .await;
    let created = ok_json(&created, "terminal.create");
    let session = created["id"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    let written = call_tool(
        &http,
        &device,
        &sid,
        4,
        "terminal.write",
        json!({ "id": session, "data": "echo hello-observe\n" }),
    )
    .await;
    assert_eq!(written["result"]["isError"], json!(false), "{written}");
    // Wait until the real PTY produced the echo before opening the observation stream.
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let screen = call_tool(
            &http,
            &device,
            &sid,
            5,
            "terminal.screen",
            json!({ "id": session }),
        )
        .await;
        if screen["result"]["isError"] == json!(false) {
            let text = screen["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if text.contains("hello-observe") {
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the PTY never rendered hello-observe: {screen}"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Snapshot the audit before observing: observation must add no call rows.
    let before_len = device.audit().len();
    let response = http
        .get(device.url(&format!("/api/local/observe?task={task_id}")))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("the local observe stream opens");
    assert_eq!(response.status().as_u16(), 200, "observation SSE is served");
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("text/event-stream"),
        "observe is SSE: {content_type}"
    );
    let mut reader = SseReader {
        response,
        buffer: String::new(),
    };

    let mut ready: Option<Value> = None;
    let mut terminal_frame: Option<Value> = None;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while Instant::now() < deadline && (ready.is_none() || terminal_frame.is_none()) {
        let Some((event, data)) = reader.next_event(Duration::from_secs(5)).await else {
            break;
        };
        match event.as_str() {
            "observe.ready" => {
                assert_eq!(data["source"], "local", "{data}");
                assert_eq!(data["task_id"], json!(task_id), "{data}");
                assert_eq!(data["state"], "running", "{data}");
                assert_eq!(data["paused"], false, "{data}");
                assert_eq!(data["fps"], 2, "{data}");
                let sessions = data["sessions"].as_array().expect("ready sessions");
                assert!(
                    sessions
                        .iter()
                        .any(|row| row["session_id"] == json!(session) && row["kind"] == "terminal"),
                    "ready lists the terminal session: {data}"
                );
                ready = Some(data);
            }
            "observe.frame" => {
                if data["kind"] == "terminal"
                    && data["session_id"] == json!(session)
                    && data["frame"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("hello-observe")
                {
                    terminal_frame = Some(data);
                }
            }
            _ => {}
        }
    }
    let ready = ready.unwrap_or_else(|| panic!("observe.ready arrived"));
    assert_eq!(ready["max_frame_bytes"], 524_288, "{ready}");
    let frame = terminal_frame
        .unwrap_or_else(|| panic!("a terminal observe.frame with hello-observe arrived"));
    assert_eq!(frame["task_id"], json!(task_id), "{frame}");
    assert_eq!(frame["frame"]["format"], "text", "{frame}");
    assert!(frame["seq"].as_u64().unwrap_or(0) >= 1, "{frame}");

    // Read-only: the audit rows added since opening contain no call begin/end row. The only
    // observation row is the one `observe.started` lease row.
    let new_rows = &device.audit()[before_len..];
    assert!(
        new_rows
            .iter()
            .all(|row| row["event"] != "begin" && row["event"] != "end"),
        "observation added no tool call rows: {new_rows:?}"
    );
    assert!(
        new_rows
            .iter()
            .any(|row| row["event"] == "observe.started" && row["task_id"] == json!(task_id)),
        "the lease wrote observe.started: {new_rows:?}"
    );

    // Ending the task ends observation: observe.end then stream close, one audit pair.
    let ended = call_tool(
        &http,
        &device,
        &sid,
        6,
        "task.end",
        json!({ "task_id": task_id, "outcome": "completed", "reason": "observed done" }),
    )
    .await;
    assert_eq!(ended["result"]["isError"], json!(false), "{ended}");
    let mut end_event: Option<Value> = None;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while Instant::now() < deadline {
        match reader.next_event(Duration::from_secs(5)).await {
            Some((event, data)) if event == "observe.end" => {
                end_event = Some(data);
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    let end_event = end_event.unwrap_or_else(|| panic!("observe.end arrived on task end"));
    assert_eq!(end_event["reason"], "task_ended", "{end_event}");
    assert_eq!(end_event["task_id"], json!(task_id), "{end_event}");
    // The stream closes after observe.end.
    assert!(
        reader.next_event(Duration::from_secs(3)).await.is_none(),
        "the observe stream closes after observe.end"
    );

    // Exactly one lease pair in the audit, and no observation-driven call row anywhere.
    let stopped = wait_audit(&device, "observe.stopped row", |row| {
        row["event"] == "observe.stopped" && row["task_id"] == json!(task_id)
    })
    .await;
    assert_eq!(stopped["reason"], "task_ended", "{stopped}");
    let audit = device.audit();
    assert_eq!(
        audit
            .iter()
            .filter(|row| row["event"] == "observe.started" && row["task_id"] == json!(task_id))
            .count(),
        1,
        "one observe.started row per lease"
    );
    assert_eq!(
        audit
            .iter()
            .filter(|row| row["event"] == "observe.stopped" && row["task_id"] == json!(task_id))
            .count(),
        1,
        "one observe.stopped row per lease"
    );
    assert!(
        !audit.iter().any(|row| row["tool"]
            .as_str()
            .is_some_and(|tool| tool.contains("observe"))),
        "observation is not a tool call: {audit:?}"
    );
}
