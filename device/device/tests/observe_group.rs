#![cfg(unix)]
//! Real two-process hostless group read-only observation e2e (D10/D11).
//!
//! Two real `summrise-device` processes (A target, B caller/member) on a real broker + relay mesh:
//! A creates a hostless group, B joins; A owns a task with a live terminal and B owns a task of its
//! own to prove cross-device isolation. Over loopback HTTP the test drives the caller page routes
//! B serves and asserts:
//!
//! - `GET /api/group/observe?device=<A>` (no task) pushes `observe.ready` + `observe.tasks` with
//!   A's read-only task summary (state/title/plan/counters/sessions, no holder/client), never B's
//!   own task; closing B's SSE stops A's producer (one `observe.started`/`observe.stopped` group
//!   audit pair, stop reason `subscriber_closed`) and the slot is released for a new stream;
//! - `GET /api/group/observe?device=<A>&task=<id>` pushes `observe.ready` with the task's observed
//!   terminal session and `observe.frame` carrying the real screen text, then ends with
//!   `observe.end` reason `task_ended` when A's page ends the task (audit stop reason
//!   `task_ended`), and the body closes;
//! - `GET /api/group/tasks?device=<A>` fallback returns A's bounded read-only summaries and is
//!   member/target checked (self target 400, non-member target 404, missing device 400);
//! - a task filter naming only B's task is refused by the target and bridged as `observe.end`
//!   reason `task_unknown`;
//! - there are no group observation control routes (POST observe/tasks 405, decide 404).
//!
//! Deterministic: every wait is bounded and polled; no fixed long sleeps. Real mesh tests are slow
//! (join + session setup); evidence is saved at `gates/observe/group-e2e.log`.

mod common;

use std::time::{Duration, Instant};

use common::hostless::HostlessCluster;
use common::{public_hex, HttpResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SEED_A: [u8; 32] = [0xa1; 32];
const SEED_B: [u8; 32] = [0xb2; 32];
const ANCHOR_SEED: [u8; 32] = [0xd4; 32];

fn assert_ok(response: &HttpResponse, what: &str) -> Value {
    assert_eq!(
        response.status(),
        200,
        "{what} failed with HTTP {}: {}",
        response.status(),
        response.text()
    );
    response.json()
}

fn members(status: &Value) -> Vec<String> {
    status["members"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn audit_rows(cluster: &HostlessCluster, label: &str, kind: &str) -> Vec<Value> {
    let path = cluster.node(label).data.join("events.jsonl");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["event"] == kind)
        .collect()
}

/// One `POST /api/local/mcp` tool call on a node (page door, same-origin header from the helper).
async fn mcp_on(
    cluster: &HostlessCluster,
    label: &str,
    name: &str,
    arguments: Value,
    task: Option<&str>,
) -> Value {
    let mut params = json!({ "name": name, "arguments": arguments });
    if let Some(task) = task {
        params["_meta"] = json!({ "summrise": { "task": task } });
    }
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params
    });
    let answer = assert_ok(
        &cluster.post(label, "/api/local/mcp", &body).await,
        &format!("local MCP {name} on {label}"),
    );
    assert_eq!(
        answer["result"]["isError"], false,
        "tool {name} on {label} failed: {answer}"
    );
    serde_json::from_str(
        answer["result"]["content"][0]["text"]
            .as_str()
            .expect("tool answers text"),
    )
    .expect("tool answers JSON")
}

/// One raw SSE connection over loopback TCP: sends the same `Host` the local gate expects and
/// decodes HTTP chunked framing itself (reqwest's stream feature is not enabled in this crate).
struct SseConn {
    stream: TcpStream,
    raw: Vec<u8>,
    body: Vec<u8>,
    chunked: bool,
    eof: bool,
}

impl SseConn {
    async fn open(port: u16, path: &str) -> Result<Self, (u16, String)> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("the node listener accepts loopback");
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("request is written");
        let mut raw = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let read = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut tmp))
                .await
                .expect("response headers arrive in time")
                .expect("response headers are readable");
            assert!(read > 0, "connection closed before the HTTP headers");
            raw.extend_from_slice(&tmp[..read]);
            if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break pos;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
        let status: u16 = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        let rest = raw[header_end + 4..].to_vec();
        if status != 200 {
            let mut text = String::from_utf8_lossy(&rest).to_string();
            if let Ok(Ok(read)) =
                tokio::time::timeout(Duration::from_millis(500), stream.read(&mut tmp)).await
            {
                text.push_str(&String::from_utf8_lossy(&tmp[..read]));
            }
            return Err((status, text));
        }
        let chunked = head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked");
        Ok(Self {
            stream,
            raw: rest,
            body: Vec::new(),
            chunked,
            eof: false,
        })
    }

    fn decode(&mut self) {
        if !self.chunked {
            self.body.append(&mut self.raw);
            return;
        }
        loop {
            let Some(line_end) = self.raw.windows(2).position(|window| window == b"\r\n") else {
                break;
            };
            let line = String::from_utf8_lossy(&self.raw[..line_end]).to_string();
            let size_text = line.trim().split(';').next().unwrap_or("").trim();
            let Ok(size) = usize::from_str_radix(size_text, 16) else {
                self.eof = true;
                break;
            };
            if size == 0 {
                self.eof = true;
                self.raw.clear();
                break;
            }
            let data_start = line_end + 2;
            if self.raw.len() < data_start + size + 2 {
                break;
            }
            self.body
                .extend_from_slice(&self.raw[data_start..data_start + size]);
            self.raw.drain(..data_start + size + 2);
        }
    }

    /// Read the next named SSE event within `wait`; `None` on timeout or a closed body. Comment
    /// frames (keep-alive) are ignored.
    async fn next_event(&mut self, wait: Duration) -> Option<(String, Value)> {
        let deadline = Instant::now() + wait;
        loop {
            self.decode();
            if let Some(pos) = self.body.windows(2).position(|window| window == b"\n\n") {
                let frame = String::from_utf8_lossy(&self.body[..pos]).to_string();
                self.body.drain(..pos + 2);
                let mut event = String::new();
                let mut data = String::new();
                for line in frame.lines() {
                    if let Some(rest) = line.strip_prefix("event: ") {
                        event = rest.to_owned();
                    } else if let Some(rest) = line.strip_prefix("data: ") {
                        data.push_str(rest);
                    }
                }
                if event.is_empty() {
                    continue;
                }
                return Some((event, serde_json::from_str(&data).unwrap_or(Value::Null)));
            }
            if self.eof {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let mut tmp = [0u8; 8192];
            match tokio::time::timeout(remaining, self.stream.read(&mut tmp)).await {
                Ok(Ok(0)) => {
                    self.eof = true;
                    self.decode();
                    if self.body.is_empty() {
                        return None;
                    }
                }
                Ok(Ok(read)) => self.raw.extend_from_slice(&tmp[..read]),
                Ok(Err(_)) => {
                    self.eof = true;
                }
                Err(_) => return None,
            }
        }
    }

    async fn wait_for(&mut self, wanted: &str, max: Duration) -> Option<Value> {
        let deadline = Instant::now() + max;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (event, data) = self.next_event(remaining).await?;
            if event == wanted {
                return Some(data);
            }
        }
    }

    fn close(self) {
        drop(self.stream);
    }
}

/// Poll `check` until it is true or `deadline` passes; never sleeps longer than 150 ms.
async fn wait_until(label: &str, deadline: Duration, mut check: impl FnMut() -> bool) {
    let limit = Instant::now() + deadline;
    loop {
        if check() {
            return;
        }
        assert!(Instant::now() < limit, "timed out waiting for {label}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn wait_request(
    label: &str,
    port: u16,
    path: &str,
    deadline: Duration,
) -> Result<(u16, String), String> {
    let limit = Instant::now() + deadline;
    let mut last = String::new();
    loop {
        match SseConn::open(port, path).await {
            Ok(conn) => {
                conn.close();
                return Ok((200, String::new()));
            }
            Err((status, body)) if status == 200 => return Ok((status, body)),
            Err((status, body)) => {
                last = format!("HTTP {status}: {body}");
                if Instant::now() >= limit {
                    return Err(format!("{label} failed: {last}"));
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_group_observe_pushes_frames_discovery_stops_on_close_and_reads_fallback() {
    let cluster = HostlessCluster::start(&[("A", SEED_A), ("B", SEED_B)]).await;
    let a_id = public_hex(&SEED_A);
    let b_id = public_hex(&SEED_B);
    let anchor_pubkey = public_hex(&ANCHOR_SEED);

    // 1. A creates the hostless group; B joins through a real invite + mesh join.
    assert_ok(
        &cluster
            .post(
                "A",
                "/api/group/create",
                &json!({ "name": "ObserveGroup", "anchor_pubkey": anchor_pubkey }),
            )
            .await,
        "create group on A",
    );
    let invite = assert_ok(
        &cluster.post("A", "/api/group/invite", &json!({})).await,
        "invite from A",
    );
    let invite_token = invite["invite_token"]
        .as_str()
        .or_else(|| invite["token"].as_str())
        .or_else(|| invite["code"].as_str())
        .expect("invite returns a token/code")
        .to_owned();
    assert_ok(
        &cluster
            .post(
                "B",
                "/api/group/join",
                &json!({ "invite": invite_token, "peers": [a_id.clone()] }),
            )
            .await,
        "join on B",
    );
    let limit = Instant::now() + Duration::from_secs(25);
    loop {
        let status_a = assert_ok(&cluster.get("A", "/api/group/status").await, "A status");
        let status_b = assert_ok(&cluster.get("B", "/api/group/status").await, "B status");
        if members(&status_a).contains(&b_id) && members(&status_b).contains(&a_id) {
            break;
        }
        assert!(Instant::now() < limit, "membership did not converge");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // 2. A owns a task with a live terminal; B owns its own unrelated task (isolation check).
    let begun = mcp_on(
        &cluster,
        "A",
        "task.begin",
        json!({ "title": "Remote observe task" }),
        None,
    )
    .await;
    let task_id = begun["task_id"].as_str().expect("task id").to_owned();
    let b_task = mcp_on(
        &cluster,
        "B",
        "task.begin",
        json!({ "title": "B only task" }),
        None,
    )
    .await;
    let b_task_id = b_task["task_id"].as_str().expect("b task id").to_owned();
    let created = mcp_on(
        &cluster,
        "A",
        "terminal.create",
        json!({ "kind": "pty" }),
        Some(&task_id),
    )
    .await;
    let session_id = created["id"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    mcp_on(
        &cluster,
        "A",
        "terminal.write",
        json!({ "id": session_id, "data": "echo group-observe-marker\n" }),
        Some(&task_id),
    )
    .await;
    let limit = Instant::now() + Duration::from_secs(15);
    loop {
        let read = mcp_on(
            &cluster,
            "A",
            "terminal.read",
            json!({ "id": session_id, "cursor": 0 }),
            Some(&task_id),
        )
        .await;
        if read["data"]
            .as_str()
            .unwrap_or_default()
            .contains("group-observe-marker")
        {
            break;
        }
        assert!(
            Instant::now() < limit,
            "terminal output did not arrive on A"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Give the shell prompt a beat so the screen is at rest before the stream opens.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let b_port = cluster.node("B").port;

    // 3. Discovery stream (no task filter): ready + observe.tasks (A's read-only summaries only).
    let mut discovery = SseConn::open(b_port, &format!("/api/group/observe?device={a_id}"))
        .await
        .expect("discovery stream opens on B");
    let ready = discovery
        .wait_for("observe.ready", Duration::from_secs(15))
        .await
        .expect("discovery observe.ready");
    assert_eq!(ready["source"], "group", "{ready}");
    assert_eq!(ready["task_id"], Value::Null, "{ready}");
    let tasks = discovery
        .wait_for("observe.tasks", Duration::from_secs(15))
        .await
        .expect("discovery observe.tasks pushed");
    let list = tasks["tasks"].as_array().expect("tasks array");
    let remote = list
        .iter()
        .find(|task| task["task_id"] == json!(task_id))
        .unwrap_or_else(|| panic!("A's task listed in discovery: {tasks}"));
    assert_eq!(remote["title"], "Remote observe task");
    assert_eq!(remote["state"], "running");
    assert!(
        list.iter().all(|task| task["task_id"] != json!(b_task_id)),
        "B's own task must never appear in A's discovery: {tasks}"
    );
    for private in [
        "holder",
        "holder_id",
        "holder_kind",
        "client",
        "client_name",
        "handed_to",
        "credential",
    ] {
        assert!(
            remote.get(private).is_none(),
            "no foreign holder detail {private}: {remote}"
        );
    }
    for field in [
        "plan",
        "paused",
        "ai_detached",
        "calls",
        "failures",
        "refusals",
        "approvals",
        "sessions",
        "started_at_ms",
        "updated_at_ms",
    ] {
        assert!(
            remote.get(field).is_some(),
            "read-only summary field {field}: {remote}"
        );
    }

    // 4. Closing B's SSE stops A's producer: one group-scope started/stopped pair, stop reason
    //    subscriber_closed, no payload/screen text in the audit rows.
    discovery.close();
    wait_until(
        "A records the discovery lease stop",
        Duration::from_secs(25),
        || {
            audit_rows(&cluster, "A", "observe.stopped")
                .iter()
                .any(|row| {
                    row["scope"] == "group"
                        && row["peer"] == json!(b_id)
                        && row["task_id"].is_null()
                        && row["reason"] == "subscriber_closed"
                })
        },
    )
    .await;
    let started_null: Vec<Value> = audit_rows(&cluster, "A", "observe.started")
        .into_iter()
        .filter(|row| row["task_id"].is_null() && row["peer"] == json!(b_id))
        .collect();
    let stopped_null: Vec<Value> = audit_rows(&cluster, "A", "observe.stopped")
        .into_iter()
        .filter(|row| row["task_id"].is_null() && row["peer"] == json!(b_id))
        .collect();
    assert_eq!(
        started_null.len(),
        1,
        "one started row for the closed discovery lease: {started_null:?}"
    );
    assert_eq!(
        stopped_null.len(),
        1,
        "one stopped row for the closed discovery lease: {stopped_null:?}"
    );
    for row in started_null.iter().chain(stopped_null.iter()) {
        assert_eq!(row["scope"], "group", "{row}");
        assert!(
            row.get("data").is_none() && row.get("text").is_none(),
            "{row}"
        );
    }

    // 5. The slot was released: reopening the same stream works again (no producer leak).
    let mut again = SseConn::open(b_port, &format!("/api/group/observe?device={a_id}"))
        .await
        .expect("discovery stream reopens after the subscriber closed");
    let ready = again
        .wait_for("observe.ready", Duration::from_secs(15))
        .await
        .expect("reopened discovery ready");
    assert_eq!(ready["source"], "group");
    again.close();
    wait_until(
        "A records the reopened discovery lease stop",
        Duration::from_secs(25),
        || {
            audit_rows(&cluster, "A", "observe.stopped")
                .iter()
                .filter(|row| {
                    row["scope"] == "group"
                        && row["peer"] == json!(b_id)
                        && row["task_id"].is_null()
                        && row["reason"] == "subscriber_closed"
                })
                .count()
                == 2
        },
    )
    .await;

    // 6. Task stream: observe.ready lists A's observed terminal; observe.frame carries the real
    //    screen text (source truth, not a client copy).
    let mut observe = SseConn::open(
        b_port,
        &format!("/api/group/observe?device={a_id}&task={task_id}"),
    )
    .await
    .expect("task stream opens on B");
    let ready = observe
        .wait_for("observe.ready", Duration::from_secs(15))
        .await
        .expect("task observe.ready");
    assert_eq!(ready["source"], "group", "{ready}");
    assert_eq!(ready["task_id"], json!(task_id), "{ready}");
    assert_eq!(ready["state"], "running", "{ready}");
    let sessions = ready["sessions"].as_array().expect("sessions");
    assert!(
        sessions.iter().any(|session| {
            session["session_id"] == json!(session_id) && session["kind"] == "terminal"
        }),
        "terminal session listed in ready: {ready}"
    );
    let frame = observe
        .wait_for("observe.frame", Duration::from_secs(15))
        .await
        .expect("terminal frame pushed over the group stream");
    assert_eq!(frame["task_id"], json!(task_id), "{frame}");
    assert_eq!(frame["session_id"], json!(session_id), "{frame}");
    assert_eq!(frame["kind"], "terminal", "{frame}");
    let text = frame["frame"]["text"].as_str().unwrap_or_default();
    assert!(text.contains("group-observe-marker"), "screen text: {text}");

    // 7. Ending the task on A's page ends the group stream (`task_ended`) and closes the body;
    //    the target writes the group audit pair for the task lease.
    assert_ok(
        &cluster
            .post(
                "A",
                "/api/local/operator/pause",
                &json!({ "scope": "task", "task_id": task_id, "paused": true }),
            )
            .await,
        "pause task on A",
    );
    assert_ok(
        &cluster
            .post(
                "A",
                &format!("/api/local/operator/tasks/{task_id}/end"),
                &json!({ "outcome": "completed" }),
            )
            .await,
        "end task on A",
    );
    let end = observe
        .wait_for("observe.end", Duration::from_secs(15))
        .await
        .expect("observe.end on task end");
    assert_eq!(end["reason"], "task_ended", "{end}");
    assert_eq!(end["task_id"], json!(task_id), "{end}");
    assert!(
        observe.next_event(Duration::from_secs(5)).await.is_none(),
        "the group SSE body closes after observe.end"
    );
    wait_until(
        "A records the task lease stop",
        Duration::from_secs(25),
        || {
            audit_rows(&cluster, "A", "observe.stopped")
                .iter()
                .any(|row| {
                    row["scope"] == "group"
                        && row["peer"] == json!(b_id)
                        && row["task_id"] == json!(task_id)
                        && row["reason"] == "task_ended"
                })
        },
    )
    .await;
    let started_task: Vec<Value> = audit_rows(&cluster, "A", "observe.started")
        .into_iter()
        .filter(|row| row["task_id"] == json!(task_id))
        .collect();
    let stopped_task: Vec<Value> = audit_rows(&cluster, "A", "observe.stopped")
        .into_iter()
        .filter(|row| row["task_id"] == json!(task_id))
        .collect();
    assert_eq!(
        started_task.len(),
        1,
        "one started row for the task lease: {started_task:?}"
    );
    assert_eq!(
        stopped_task.len(),
        1,
        "one stopped row for the task lease: {stopped_task:?}"
    );
    assert_eq!(started_task[0]["scope"], "group");
    assert_eq!(stopped_task[0]["scope"], "group");
    assert_eq!(stopped_task[0]["peer"], json!(b_id));

    // 8. Bounded fallback read `GET /api/group/tasks?device=A` (member/target checked).
    let fallback = assert_ok(
        &cluster
            .get("B", &format!("/api/group/tasks?device={a_id}"))
            .await,
        "GET /api/group/tasks on B",
    );
    let tasks = fallback["tasks"].as_array().expect("fallback tasks array");
    let listed = tasks
        .iter()
        .find(|task| task["task_id"] == json!(task_id))
        .unwrap_or_else(|| panic!("task in fallback read: {fallback}"));
    assert!(listed.get("holder").is_none() && listed.get("client").is_none());
    assert!(
        tasks.iter().all(|task| task["task_id"] != json!(b_task_id)),
        "B's own task must not appear in A's fallback read: {fallback}"
    );
    // Self target is a closed 400; a non-member target is 404 like an unknown device.
    let self_refusal = cluster
        .get("B", &format!("/api/group/observe?device={b_id}"))
        .await;
    assert_eq!(self_refusal.status(), 400, "{}", self_refusal.text());
    assert_eq!(self_refusal.json()["error"], "invalid_request");
    let not_member = "e".repeat(64);
    let unknown_observe = cluster
        .get("B", &format!("/api/group/observe?device={not_member}"))
        .await;
    assert_eq!(unknown_observe.status(), 404, "{}", unknown_observe.text());
    assert_eq!(unknown_observe.json()["error"], "unknown_device");
    let unknown_tasks = cluster
        .get("B", &format!("/api/group/tasks?device={not_member}"))
        .await;
    assert_eq!(unknown_tasks.status(), 404, "{}", unknown_tasks.text());
    assert_eq!(unknown_tasks.json()["error"], "unknown_device");
    let missing_device = cluster.get("B", "/api/group/observe").await;
    assert_eq!(missing_device.status(), 400, "{}", missing_device.text());
    assert_eq!(missing_device.json()["error"], "invalid_request");

    // 9. A task filter naming only B's task is refused by the target (task_unknown) and bridged as
    //    a terminal observe.end.
    let mut refused = SseConn::open(
        b_port,
        &format!("/api/group/observe?device={a_id}&task={b_task_id}"),
    )
    .await
    .expect("refused task stream still opens the SSE bridge");
    let refused_end = refused
        .wait_for("observe.end", Duration::from_secs(15))
        .await
        .expect("target refusal bridged as observe.end");
    assert_eq!(refused_end["reason"], "task_unknown", "{refused_end}");
    assert!(refused.next_event(Duration::from_secs(3)).await.is_none());

    // 10. No group observation control routes exist: only GET observe/tasks are mounted.
    for path in ["/api/group/observe", "/api/group/tasks"] {
        let response = cluster.post("B", path, &json!({})).await;
        assert_eq!(
            response.status(),
            405,
            "POST {path} must not be a route: {}",
            response.text()
        );
    }
    let decide = cluster
        .post(
            "B",
            "/api/group/decide",
            &json!({ "approval_id": "x", "decision": "allow_once" }),
        )
        .await;
    assert_eq!(
        decide.status(),
        404,
        "no group approval decision route: {}",
        decide.text()
    );
}
