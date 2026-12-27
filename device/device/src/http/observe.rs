//! Read-only observation routes: the local page's `GET /api/local/observe` SSE stream (and, in
//! the group increment, the caller's `GET /api/group/observe` bridge and `GET /api/group/tasks`
//! fallback read). Both live under the local browser gate like every other page route.
//!
//! Params are strict: only `task` and optional `session` are accepted; anything else is a closed
//! 400 before any stream opens. Unknown tasks and closed/handed-over tasks are JSON refusals with
//! closed codes before the first SSE byte.

use std::collections::HashMap;
use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use summrise_core::TaskId;

use super::AppState;
use crate::observe::{self, ObserveDeps, OpenError};

/// The observation dependencies built from the boot's shared services (same registries the MCP
/// calls and the local page use; never a copy).
pub(super) fn observe_deps(app: &AppState) -> ObserveDeps {
    ObserveDeps {
        device_id: app.operator.device_id().to_owned(),
        audit: app.audit.clone(),
        bus: app.bus.clone(),
        txns: app.txns.clone(),
        terminal: app.terminal.clone(),
        browser: app.browser.clone(),
        operator: app.operator.clone(),
        runs: app.runs.clone(),
        hub: app.observe.clone(),
    }
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": "invalid_request", "message": message })),
    )
        .into_response()
}

/// `GET /api/local/observe?task=<task_id>[&session=<session_id>]` — the local page's read-only SSE
/// observation stream.
pub(super) async fn local_observe(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if !peer.ip().is_loopback() {
        return super::status_wire::error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    for key in params.keys() {
        if key != "task" && key != "session" {
            return bad_request(
                "unknown query parameter; local observe takes task and optional session",
            );
        }
    }
    let raw_task = params.get("task").map(String::as_str).unwrap_or("");
    if raw_task.is_empty() {
        return bad_request("task is required");
    }
    let session = match params.get("session") {
        Some(value) if value.is_empty() => return bad_request("session must not be empty"),
        Some(value) => Some(value.clone()),
        None => None,
    };
    let Some(task_id) = TaskId::parse(raw_task) else {
        return observe::open_error_response(OpenError::TaskUnknown);
    };
    let deps = observe_deps(&app);
    observe::stream_local(&deps, task_id, session).await
}

/// `GET /api/group/observe?device=<target>[&task=<task_id>[&session=<session_id>]]` — the caller
/// page's read-only SSE bridge over the target's long-lived `observe.follow` mesh stream. Without
/// a task the stream pushes the target's read-only task summaries (`observe.tasks`/`observe.task`).
/// Local browser gate + loopback only; the target performs the member + epoch admission.
pub(super) async fn group_observe(
    State(_app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if !peer.ip().is_loopback() {
        return super::status_wire::error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    for key in params.keys() {
        if key != "device" && key != "task" && key != "session" {
            return bad_request(
                "unknown query parameter; group observe takes device and optional task/session",
            );
        }
    }
    let Some(device) = params.get("device").filter(|value| !value.is_empty()) else {
        return bad_request("device is required");
    };
    if !crate::group::fence::is_id(device) {
        return bad_request("device must be a 64-hex device id");
    }
    let session = match params.get("session") {
        Some(value) if value.is_empty() => return bad_request("session must not be empty"),
        Some(value) => Some(value.clone()),
        None => None,
    };
    let task_raw = params.get("task").map(String::as_str);
    if task_raw == Some("") {
        return bad_request("task must not be empty");
    }
    if session.is_some() && task_raw.is_none() {
        return bad_request("session requires a task");
    }
    let task = match task_raw {
        Some(raw) => match TaskId::parse(raw) {
            Some(task) => Some(task),
            None => return observe::open_error_response(OpenError::TaskUnknown),
        },
        None => None,
    };
    if let Err(error) = observe::group::caller_checks(device).await {
        return observe::group::error_response(&error);
    }
    let follow =
        match observe::group::caller_params(device, task.as_ref(), session.as_deref()).await {
            Ok(params) => params,
            Err(error) => return observe::group::error_response(&error),
        };
    let channel = match observe::group::caller_open_follow(device, follow).await {
        Ok(channel) => channel,
        Err(error) => return observe::group::error_response(&error),
    };
    let queue = observe::EventQueue::new(task.as_ref().map(|task| task.as_str()));
    tokio::spawn(observe::group::bridge_channel(channel, queue.clone(), task));
    observe::sse_response(queue)
}

/// `GET /api/group/tasks?device=<target>` — one bounded, read-only fallback read of the target's
/// task summaries (reconnect/error fallback only; the happy path is the stream's pushed summaries).
pub(super) async fn group_tasks(
    State(_app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if !peer.ip().is_loopback() {
        return super::status_wire::error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    for key in params.keys() {
        if key != "device" {
            return bad_request("unknown query parameter; group tasks takes device");
        }
    }
    let Some(device) = params.get("device").filter(|value| !value.is_empty()) else {
        return bad_request("device is required");
    };
    if !crate::group::fence::is_id(device) {
        return bad_request("device must be a 64-hex device id");
    }
    if let Err(error) = observe::group::caller_checks(device).await {
        return observe::group::error_response(&error);
    }
    let read = match observe::group::caller_params(device, None, None).await {
        Ok(params) => params,
        Err(error) => return observe::group::error_response(&error),
    };
    match observe::group::caller_read_tasks(device, read).await {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(error) => observe::group::error_response(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use axum::body::Body;
    use axum::http::{header, HeaderMap, Request};
    use axum::Router;
    use futures_util::StreamExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::capabilities::terminal;
    use crate::http::tests::{fixture, send, token_hex};

    fn post_json(uri: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("request builds")
    }

    fn sse_request(uri: &str) -> Request<Body> {
        Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .expect("request builds")
    }

    struct SseStream {
        inner: axum::body::BodyDataStream,
        buf: String,
    }

    impl SseStream {
        /// Read the next named SSE event within `wait`; `None` on timeout or a closed body.
        async fn next_event(&mut self, wait: Duration) -> Option<(String, Value)> {
            let deadline = Instant::now() + wait;
            loop {
                if let Some(index) = self.buf.find("\n\n") {
                    let frame: String = self.buf[..index].to_owned();
                    self.buf.drain(..index + 2);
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
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return None;
                }
                match tokio::time::timeout(remaining, self.inner.next()).await {
                    Ok(Some(Ok(bytes))) => {
                        self.buf.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    _ => return None,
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
    }

    async fn open_sse(
        app: &Router,
        uri: &str,
    ) -> Result<SseStream, (StatusCode, Value, HeaderMap)> {
        let response = app
            .clone()
            .oneshot(sse_request(uri))
            .await
            .expect("the router answers");
        let status = response.status();
        let headers = response.headers().clone();
        if status == StatusCode::OK {
            Ok(SseStream {
                inner: response.into_body().into_data_stream(),
                buf: String::new(),
            })
        } else {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("the refusal body is readable");
            Err((
                status,
                serde_json::from_slice(&bytes).unwrap_or(Value::Null),
                headers,
            ))
        }
    }

    async fn mcp_call(
        app: &Router,
        id: u64,
        name: &str,
        arguments: Value,
        task: Option<&str>,
    ) -> Value {
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(task) = task {
            params["_meta"] = json!({ "summrise": { "task": task } });
        }
        let request = post_json(
            "/api/local/mcp",
            json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params }),
        );
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    fn tool_json(answer: &Value, label: &str) -> Value {
        assert_eq!(
            answer["result"]["isError"], false,
            "{label} failed: {answer}"
        );
        serde_json::from_str(
            answer["result"]["content"][0]["text"]
                .as_str()
                .expect("tool answers text"),
        )
        .expect("tool answers JSON")
    }

    async fn begin_task(app: &Router, title: &str) -> String {
        let begun = mcp_call(app, 1, "task.begin", json!({ "title": title }), None).await;
        tool_json(&begun, "task.begin")["task_id"]
            .as_str()
            .expect("task id")
            .to_owned()
    }

    async fn create_terminal(app: &Router, task: &str) -> String {
        let created = mcp_call(
            app,
            2,
            "terminal.create",
            crate::test_support::pty_create(),
            Some(task),
        )
        .await;
        tool_json(&created, "terminal.create")["id"]
            .as_str()
            .expect("session id")
            .to_owned()
    }

    fn terminal_registry() -> Arc<terminal::PtyRegistry> {
        crate::http::PANEL_TEST_TERMINAL
            .with(|slot| slot.borrow().clone())
            .and_then(|weak| weak.upgrade())
            .expect("the router retains its terminal registry")
    }

    async fn wait_for_bus_row(
        bus: &Arc<summrise_bus::Bus>,
        kind: &str,
        pred: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(rows) = bus.scan_newest(512) {
                if let Some(row) = rows
                    .iter()
                    .find(|row| row.kind == kind && pred(&row.payload))
                {
                    return row.payload.clone();
                }
            }
            assert!(Instant::now() < deadline, "no {kind} row appeared");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Pause the task so the page may end it (`operator end` requires a paused or handed-over task).
    async fn pause_task(app: &Router, task: &str) {
        let (status, body) = send(
            app.clone(),
            post_json(
                "/api/local/operator/pause",
                json!({ "scope": "task", "task_id": task, "paused": true }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn local_observe_streams_terminal_frames_quietly_and_ends_with_one_audit_pair() {
        let fixture = fixture("observe-local-terminal", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal")).expect("journal opens"),
        );
        let app = fixture.app_with_bus(Some(bus.clone()));

        let task_id = begin_task(&app, "Observe terminal").await;
        let session_id = create_terminal(&app, &task_id).await;
        let terminal = terminal_registry();
        let session = terminal::SessionId::parse(&session_id).expect("session id parses");
        terminal
            .write(
                &session,
                &crate::test_support::pty_command_line("echo hello-observe"),
            )
            .await
            .expect("write lands");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if terminal
                .screen(&session, 80)
                .unwrap_or_default()
                .contains("hello-observe")
            {
                break;
            }
            assert!(Instant::now() < deadline, "shell output did not arrive");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Let the shell's prompt render after the echo so the screen is at rest before opening.
        tokio::time::sleep(Duration::from_millis(300)).await;

        let mut stream = open_sse(&app, &format!("/api/local/observe?task={task_id}"))
            .await
            .expect("the observation SSE opens");
        let ready = stream
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready arrives");
        assert_eq!(ready["source"], "local");
        assert_eq!(ready["task_id"], json!(task_id));
        assert_eq!(ready["state"], "running");
        assert_eq!(ready["paused"], false);
        assert_eq!(ready["fps"], 2);
        assert_eq!(ready["max_frame_bytes"], 524_288);
        assert_eq!(ready["pending_approvals"], 0);
        let sessions = ready["sessions"].as_array().expect("sessions list");
        assert_eq!(sessions.len(), 1, "{ready}");
        assert_eq!(sessions[0]["session_id"], json!(session_id));
        assert_eq!(sessions[0]["kind"], "terminal");
        assert_eq!(sessions[0]["tool"], "terminal.create");

        let frame = stream
            .wait_for("observe.frame", Duration::from_secs(5))
            .await
            .expect("the initial terminal frame is pushed by the source");
        assert_eq!(frame["task_id"], json!(task_id));
        assert_eq!(frame["session_id"], json!(session_id));
        assert_eq!(frame["kind"], "terminal");
        assert_eq!(frame["frame"]["format"], "text");
        let text = frame["frame"]["text"].as_str().unwrap_or_default();
        assert!(text.contains("hello-observe"), "screen text: {text}");
        assert!(frame["seq"].as_u64().unwrap_or(0) >= 1);

        // The earlier terminal call finishing and the prompt rendering are real source changes:
        // drain frames until the stream has been quiet for one 900 ms window, then assert the
        // steady state (idle, screen at rest) and that the queue holds nothing further.
        let mut settled = frame.clone();
        let settle_deadline = Instant::now() + Duration::from_secs(8);
        loop {
            assert!(
                Instant::now() < settle_deadline,
                "the terminal source never settled: {settled}"
            );
            match stream.next_event(Duration::from_millis(900)).await {
                Some((event, data)) if event == "observe.frame" => {
                    settled = data;
                }
                Some((event, data)) => {
                    panic!("unexpected event before the quiet window: {event} {data}")
                }
                None => break,
            }
        }
        assert_eq!(
            settled["state"], "idle",
            "the call state settled: {settled}"
        );
        assert!(settled["frame"]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("hello-observe"));

        // No call rows may be added by observation itself (read-only proof: no tool call/audit
        // call row). Count call.* rows once the page's own setup calls are done.
        let calls_before = bus
            .scan_newest(1024)
            .expect("journal readable")
            .iter()
            .filter(|row| row.kind.starts_with("call."))
            .count();
        // Quiet source, quiet stream: no timer drives frames and an unchanged screen is omitted.
        let quiet = stream.next_event(Duration::from_millis(900)).await;
        assert!(
            quiet.is_none(),
            "a quiet terminal must not produce frames or poll: {quiet:?}"
        );
        // The screen text is still there (observation did not write/resize/close the session).
        assert!(terminal
            .screen(&session, 80)
            .unwrap_or_default()
            .contains("hello-observe"));
        assert!(terminal.observe_alive(&session));

        // The page ends the task: the stream gets observe.end and closes.
        pause_task(&app, &task_id).await;
        let (status, ended) = send(
            app.clone(),
            post_json(
                &format!("/api/local/operator/tasks/{task_id}/end"),
                json!({ "outcome": "completed" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ended}");
        let end = stream
            .wait_for("observe.end", Duration::from_secs(5))
            .await
            .expect("observe.end arrives on task end");
        assert_eq!(end["reason"], "task_ended");
        assert_eq!(end["task_id"], json!(task_id));
        assert!(
            stream.next_event(Duration::from_secs(2)).await.is_none(),
            "the body closes after observe.end"
        );

        // One started/stopped audit pair, no frame pixels or screen text in the audit rows.
        let stopped = wait_for_bus_row(&bus, "observe.stopped", |payload| {
            payload["task_id"] == json!(task_id)
        })
        .await;
        assert_eq!(stopped["reason"], "task_ended");
        let rows = bus.scan_newest(1024).expect("journal readable");
        let started_rows: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == "observe.started" && row.payload["task_id"] == json!(task_id))
            .collect();
        let stopped_rows: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == "observe.stopped" && row.payload["task_id"] == json!(task_id))
            .collect();
        assert_eq!(
            started_rows.len(),
            1,
            "exactly one started row: {started_rows:?}"
        );
        assert_eq!(
            stopped_rows.len(),
            1,
            "exactly one stopped row: {stopped_rows:?}"
        );
        assert_eq!(stopped_rows[0].payload["reason"], "task_ended");
        assert!(stopped_rows[0].payload.get("data").is_none());
        assert!(stopped_rows[0].payload.get("text").is_none());
        for row in [&started_rows[0].payload, &stopped_rows[0].payload] {
            let text = row.to_string();
            assert!(
                !text.contains("hello-observe"),
                "audit leaks screen text: {text}"
            );
        }
        // The durable audit rows carry local scope and closed facts only (no pixels, no screen).
        let audit_text = std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .expect("the audit log is readable");
        let audit_rows: Vec<Value> = audit_text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["event"] == "observe.started" || row["event"] == "observe.stopped")
            .collect();
        assert_eq!(
            audit_rows.len(),
            2,
            "one audit row per transition: {audit_rows:?}"
        );
        for row in &audit_rows {
            assert_eq!(row["scope"], "local", "{row}");
            assert_eq!(row["task_id"], json!(task_id), "{row}");
        }
        assert!(
            !audit_text.contains("hello-observe"),
            "audit leaks screen text"
        );
        // Observation itself wrote no call row: only the test's own MCP/operator actions did.
        let calls_after = rows
            .iter()
            .filter(|row| row.kind.starts_with("call."))
            .count();
        assert_eq!(
            calls_after, calls_before,
            "observation must not add a tool Call/audit call row"
        );
    }

    fn assert_refusal(
        result: Result<SseStream, (StatusCode, Value, HeaderMap)>,
        status: StatusCode,
        code: &str,
    ) {
        match result {
            Ok(_) => panic!("expected {status} {code}, stream opened"),
            Err((got, body, _headers)) => {
                assert_eq!(got, status, "body: {body}");
                assert_eq!(body["error"], json!(code), "body: {body}");
            }
        }
    }

    #[tokio::test]
    async fn local_observe_parameter_matrix_session_filter_and_handover_end() {
        let fixture = fixture("observe-local-matrix", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("state saves");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal")).expect("journal opens"),
        );
        let app = fixture.app_with_bus(Some(bus.clone()));
        let task_id = begin_task(&app, "Observe matrix").await;
        let session_id = create_terminal(&app, &task_id).await;
        let unknown = {
            let mut parts: Vec<String> = task_id.rsplitn(2, '-').map(str::to_owned).collect();
            parts[0] = "999".to_owned();
            parts.reverse();
            parts.join("-")
        };
        assert_ne!(unknown, task_id);

        // Invalid params (400) before any stream opens.
        assert_refusal(
            open_sse(&app, "/api/local/observe").await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
        assert_refusal(
            open_sse(&app, "/api/local/observe?task=").await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
        assert_refusal(
            open_sse(&app, &format!("/api/local/observe?task={task_id}&bogus=1")).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
        assert_refusal(
            open_sse(&app, &format!("/api/local/observe?task={task_id}&session=")).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
        // Unknown / malformed task (404 task_unknown).
        assert_refusal(
            open_sse(&app, "/api/local/observe?task=not-a-task").await,
            StatusCode::NOT_FOUND,
            "task_unknown",
        );
        assert_refusal(
            open_sse(&app, &format!("/api/local/observe?task={unknown}")).await,
            StatusCode::NOT_FOUND,
            "task_unknown",
        );
        // Unknown / mismatched session (404 observe_unknown_session).
        assert_refusal(
            open_sse(
                &app,
                &format!("/api/local/observe?task={task_id}&session=session-999"),
            )
            .await,
            StatusCode::NOT_FOUND,
            "observe_unknown_session",
        );
        assert_refusal(
            open_sse(
                &app,
                &format!("/api/local/observe?task={task_id}&session=browser:nope"),
            )
            .await,
            StatusCode::NOT_FOUND,
            "observe_unknown_session",
        );

        // Valid session filter: ready lists exactly that session and only it.
        let mut filtered = open_sse(
            &app,
            &format!("/api/local/observe?task={task_id}&session={session_id}"),
        )
        .await
        .expect("filtered stream opens");
        let ready = filtered
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready arrives");
        let sessions = ready["sessions"].as_array().expect("sessions");
        assert_eq!(sessions.len(), 1, "{ready}");
        assert_eq!(sessions[0]["session_id"], json!(session_id));
        assert_eq!(sessions[0]["kind"], "terminal");
        drop(filtered);

        // Handover during an active lease ends it (`handed_over`), and a new open is 409.
        let mut live = open_sse(&app, &format!("/api/local/observe?task={task_id}"))
            .await
            .expect("stream opens");
        let _ready = live
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready arrives");
        let (status, takeover) = send(
            app.clone(),
            post_json(
                &format!("/api/local/operator/tasks/{task_id}/takeover"),
                json!({}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{takeover}");
        let end = live
            .wait_for("observe.end", Duration::from_secs(5))
            .await
            .expect("observe.end on takeover");
        assert_eq!(end["reason"], "handed_over", "{end}");
        assert_refusal(
            open_sse(&app, &format!("/api/local/observe?task={task_id}")).await,
            StatusCode::CONFLICT,
            "task_handed_over",
        );

        // Ending the handed-over task closes observation; an ended task is 409 task_ended.
        let (status, ended) = send(
            app.clone(),
            post_json(
                &format!("/api/local/operator/tasks/{task_id}/end"),
                json!({ "outcome": "completed" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ended}");
        assert_refusal(
            open_sse(&app, &format!("/api/local/observe?task={task_id}")).await,
            StatusCode::CONFLICT,
            "task_ended",
        );
    }

    #[tokio::test]
    async fn local_observe_enforces_connection_caps_and_reconnects_with_a_fresh_snapshot() {
        let fixture = fixture("observe-local-caps", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("state saves");
        let app = fixture.app();
        let task_a = begin_task(&app, "Observe caps A").await;
        let task_b = {
            let begun = mcp_call(
                &app,
                11,
                "task.begin",
                json!({ "title": "Observe caps B" }),
                None,
            )
            .await;
            tool_json(&begun, "task.begin")["task_id"]
                .as_str()
                .expect("task id")
                .to_owned()
        };
        let session_id = create_terminal(&app, &task_a).await;

        // 4 per task.
        let mut streams: Vec<SseStream> = Vec::new();
        for _ in 0..4 {
            let mut stream = open_sse(&app, &format!("/api/local/observe?task={task_a}"))
                .await
                .expect("per-task slot opens");
            let ready = stream
                .wait_for("observe.ready", Duration::from_secs(5))
                .await
                .expect("ready");
            assert_eq!(ready["sessions"][0]["session_id"], json!(session_id));
            streams.push(stream);
        }
        match open_sse(&app, &format!("/api/local/observe?task={task_a}")).await {
            Err((status, body, headers)) => {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                assert_eq!(body["error"], json!("observe_limit"), "{body}");
                assert_eq!(
                    headers
                        .get(header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()),
                    Some("2")
                );
            }
            Ok(_) => panic!("a fifth connection on one task must be refused"),
        }

        // 8 process-wide (another 4 on a second task fill the cap; a ninth is refused).
        for _ in 0..4 {
            let mut stream = open_sse(&app, &format!("/api/local/observe?task={task_b}"))
                .await
                .expect("second task slot opens");
            let _ = stream
                .wait_for("observe.ready", Duration::from_secs(5))
                .await
                .expect("ready");
            streams.push(stream);
        }
        match open_sse(&app, &format!("/api/local/observe?task={task_b}")).await {
            Err((status, body, headers)) => {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                assert_eq!(body["error"], json!("observe_limit"), "{body}");
                assert_eq!(
                    headers
                        .get(header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()),
                    Some("2")
                );
            }
            Ok(_) => panic!("a ninth process-wide connection must be refused"),
        }

        // Closing one connection frees its slot; the producer releases it after the close.
        let dropped = streams.remove(0);
        drop(dropped);
        let deadline = Instant::now() + Duration::from_secs(5);
        let reopened = loop {
            match open_sse(&app, &format!("/api/local/observe?task={task_a}")).await {
                Ok(stream) => break stream,
                Err((status, body, _)) => {
                    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                    assert!(
                        Instant::now() < deadline,
                        "the closed lease never released its slot"
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        drop(reopened);
        drop(streams);

        // A reconnect starts with a fresh ready snapshot and fresh frame sequence (no replay).
        let wait_for_slot = || async {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match open_sse(&app, &format!("/api/local/observe?task={task_a}")).await {
                    Ok(_) => return,
                    Err((status, body, _)) => {
                        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                        assert!(Instant::now() < deadline, "lease slots did not drain");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        };
        wait_for_slot().await;
        let mut first = open_sse(&app, &format!("/api/local/observe?task={task_a}"))
            .await
            .expect("fresh stream opens");
        let (event, _) = first
            .next_event(Duration::from_secs(5))
            .await
            .expect("first event arrives");
        assert_eq!(
            event, "observe.ready",
            "a reconnect's first event is a fresh ready"
        );
        let first_frame = first
            .wait_for("observe.frame", Duration::from_secs(5))
            .await
            .expect("first frame");
        assert_eq!(first_frame["seq"], 1);
        drop(first);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut second = loop {
            match open_sse(&app, &format!("/api/local/observe?task={task_a}")).await {
                Ok(stream) => break stream,
                Err((status, body, _)) => {
                    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                    assert!(
                        Instant::now() < deadline,
                        "lease slot did not drain for reconnect"
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        let (event, ready) = second
            .next_event(Duration::from_secs(5))
            .await
            .expect("reconnect answers ready");
        assert_eq!(
            event, "observe.ready",
            "reconnect gets a fresh snapshot: {ready}"
        );
        assert_eq!(ready["task_id"], json!(task_a));
        let replay = second
            .wait_for("observe.frame", Duration::from_secs(5))
            .await
            .expect("fresh first frame");
        assert_eq!(replay["seq"], 1, "frame sequence restarts: no replay");
    }

    #[tokio::test]
    async fn local_observe_streams_run_tail_and_session_end() {
        let fixture = fixture("observe-local-run", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("state saves");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal")).expect("journal opens"),
        );
        let app = fixture.app_with_bus(Some(bus.clone()));
        let task_id = begin_task(&app, "Observe run").await;
        let run = mcp_call(
            &app,
            21,
            "runs.exec",
            json!({ "command": "echo", "args": ["hello-run"] }),
            Some(&task_id),
        )
        .await;
        let run_json = tool_json(&run, "runs.exec");
        let run_id = run_json["id"].as_str().expect("run id").to_owned();

        // Filtered run observation: ready lists the run session and the frame carries the tail.
        let mut filtered = open_sse(
            &app,
            &format!("/api/local/observe?task={task_id}&session=run:{run_id}"),
        )
        .await
        .expect("run stream opens");
        let ready = filtered
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready");
        let sessions = ready["sessions"].as_array().expect("sessions");
        assert_eq!(sessions.len(), 1, "{ready}");
        assert_eq!(sessions[0]["session_id"], json!(format!("run:{run_id}")));
        assert_eq!(sessions[0]["kind"], "run");
        let frame = filtered
            .wait_for("observe.frame", Duration::from_secs(5))
            .await
            .expect("run frame");
        assert_eq!(frame["kind"], "run");
        assert_eq!(frame["frame"]["format"], "run");
        assert_eq!(frame["frame"]["run_id"], json!(run_id));
        assert!(frame["frame"]["run_state"].as_str().is_some(), "{frame}");
        let tail = frame["frame"]["tail"].as_str().unwrap_or_default();
        assert!(tail.contains("hello-run"), "run tail: {tail}");
        assert!(
            filtered
                .next_event(Duration::from_millis(700))
                .await
                .is_none(),
            "a finished run does not produce timer frames"
        );
        drop(filtered);

        // A terminal session ending under a live lease emits observe.session_end (no close/input
        // by observation itself; the page's own terminal.close ends it).
        let session_id = create_terminal(&app, &task_id).await;
        let mut live = open_sse(&app, &format!("/api/local/observe?task={task_id}"))
            .await
            .expect("stream opens");
        let ready = live
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready");
        let ids: Vec<&str> = ready["sessions"]
            .as_array()
            .expect("sessions")
            .iter()
            .filter_map(|session| session["session_id"].as_str())
            .collect();
        assert!(
            ids.contains(&session_id.as_str()),
            "terminal observed: {ids:?}"
        );
        assert!(
            ids.contains(&format!("run:{run_id}").as_str()),
            "run observed: {ids:?}"
        );
        let _ = live
            .wait_for("observe.frame", Duration::from_secs(5))
            .await
            .expect("initial frames");
        let closed = mcp_call(
            &app,
            22,
            "terminal.close",
            json!({ "id": session_id }),
            Some(&task_id),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let session_end = live
            .wait_for("observe.session_end", Duration::from_secs(5))
            .await
            .expect("session_end arrives");
        assert_eq!(session_end["session_id"], json!(session_id));
        assert_eq!(session_end["task_id"], json!(task_id));
        // The lease still observes the task after one session ends; ending the task ends it.
        pause_task(&app, &task_id).await;
        let (status, _) = send(
            app.clone(),
            post_json(
                &format!("/api/local/operator/tasks/{task_id}/end"),
                json!({ "outcome": "completed" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let end = live
            .wait_for("observe.end", Duration::from_secs(5))
            .await
            .expect("observe.end");
        assert_eq!(end["reason"], "task_ended");
    }

    #[tokio::test]
    async fn local_observe_follows_a_running_run_before_the_call_finishes() {
        let fixture = fixture("observe-local-live-run", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal")).expect("journal opens"),
        );
        let app = fixture.app_with_bus(Some(bus.clone()));
        let task_id = begin_task(&app, "Observe a live run").await;

        // Observe the task before the run starts.
        let mut stream = open_sse(&app, &format!("/api/local/observe?task={task_id}"))
            .await
            .expect("the observation SSE opens");
        stream
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready arrives");

        // A command that writes one line, keeps running, then writes another. The first line must
        // reach the desktop while the call is still in flight.
        #[cfg(unix)]
        let (command, args) = ("sh", vec!["-c", "printf early; sleep 2; printf late"]);
        #[cfg(windows)]
        let (command, args) = (
            "powershell.exe",
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Write-Output early; [Console]::Out.Flush(); Start-Sleep -Seconds 2; Write-Output late",
            ],
        );
        let call_app = app.clone();
        let call_task = task_id.clone();
        let call = tokio::spawn(async move {
            mcp_call(
                &call_app,
                31,
                "runs.exec",
                json!({ "command": command, "args": args }),
                Some(&call_task),
            )
            .await
        });

        // The running run has a task session and a live frame carrying its first output line while
        // the call is still in flight.
        let deadline = Instant::now() + Duration::from_secs(10);
        let run_id = loop {
            assert!(Instant::now() < deadline, "no live run frame arrived");
            let (event, data) = stream
                .next_event(deadline.saturating_duration_since(Instant::now()))
                .await
                .expect("an event arrives");
            if event != "observe.frame" || data["kind"] != "run" {
                continue;
            }
            if data["frame"]["tail"]
                .as_str()
                .unwrap_or("")
                .contains("early")
            {
                assert!(
                    !call.is_finished(),
                    "the call finished before the live frame arrived"
                );
                assert_eq!(data["frame"]["run_state"], "running");
                break data["frame"]["run_id"]
                    .as_str()
                    .map(str::to_owned)
                    .expect("a run id on the live frame");
            }
        };

        // The task attached the run session while the run was still executing: the task.session
        // open event exists before call.finished.
        let rows = bus.scan_newest(500).expect("the journal is readable");
        let session_id = format!("run:{run_id}");
        let live_open = rows.iter().any(|row| {
            row.kind == "task.session"
                && row.payload.get("state").and_then(Value::as_str) == Some("open")
                && row.payload.get("session_id").and_then(Value::as_str)
                    == Some(session_id.as_str())
        });
        assert!(
            live_open,
            "the run session opens while the call is still running"
        );
        let finished_early = rows.iter().any(|row| {
            row.kind == "call.finished"
                && row.payload.get("run_id").and_then(Value::as_str) == Some(run_id.as_str())
        });
        assert!(!finished_early, "call.finished has not been written yet");

        // The call completes with the full result.
        let answer = call.await.expect("the call task joins");
        let result = tool_json(&answer, "runs.exec");
        assert_eq!(result["id"], json!(run_id));
        let stdout = result["stdout"].as_str().unwrap_or("");
        assert!(stdout.contains("early"), "stdout: {stdout}");
        assert!(stdout.contains("late"), "stdout: {stdout}");

        // The live tail catches up with the final line while the stream is still open.
        let tail = loop {
            let (event, data) = stream
                .next_event(Duration::from_secs(8))
                .await
                .expect("a trailing event arrives");
            if event == "observe.frame" && data["kind"] == "run" {
                let tail = data["frame"]["tail"].as_str().unwrap_or("").to_owned();
                if tail.contains("late") {
                    break tail;
                }
            }
        };
        assert!(tail.contains("late"), "final tail: {tail}");
    }

    #[tokio::test]
    async fn local_observe_attaches_a_new_session_watcher_without_the_maintenance_tick() {
        let fixture = fixture("observe-local-new-session", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal")).expect("journal opens"),
        );
        let app = fixture.app_with_bus(Some(bus.clone()));
        let task_id = begin_task(&app, "Observe late session").await;

        // Open the lease before any session exists: ready lists none.
        let mut stream = open_sse(&app, &format!("/api/local/observe?task={task_id}"))
            .await
            .expect("the observation SSE opens");
        let ready = stream
            .wait_for("observe.ready", Duration::from_secs(5))
            .await
            .expect("ready arrives");
        assert_eq!(
            ready["sessions"].as_array().map(Vec::len),
            Some(0),
            "no session yet: {ready}"
        );

        // Create a terminal under the already-observed task and write immediately. The watcher
        // must attach on the task.session event (not wait up to 20 s for maintenance) and must
        // still surface output written around the watcher's start.
        let session_id = create_terminal(&app, &task_id).await;
        let terminal = terminal_registry();
        let session = terminal::SessionId::parse(&session_id).expect("session id parses");
        terminal
            .write(
                &session,
                &crate::test_support::pty_command_line("echo mid-lease-marker"),
            )
            .await
            .expect("write lands");

        let deadline = Instant::now() + Duration::from_secs(8);
        let frame = loop {
            assert!(
                Instant::now() < deadline,
                "no frame for the session opened mid-lease arrived within 8 s (maintenance is 20 s)"
            );
            if let Some(frame) = stream
                .wait_for("observe.frame", Duration::from_millis(900))
                .await
            {
                if frame["session_id"] == json!(session_id)
                    && frame["frame"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("mid-lease-marker")
                {
                    break frame;
                }
            }
        };
        assert_eq!(frame["task_id"], json!(task_id));
        assert_eq!(frame["kind"], "terminal");
        assert_eq!(frame["frame"]["format"], "text");
    }
}
