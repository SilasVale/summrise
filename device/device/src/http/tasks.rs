//! The local page's task reads: `GET /api/local/tasks` and `GET /api/local/tasks/:id`.
//!
//! The page renders one Task's plan, sessions and calls from these two reads (polling is not a
//! contract requirement: the page also follows `/events`; these are the bounded snapshot reads a
//! reconnect or a page load takes). Both are under the local browser gate and re-check the
//! loopback peer as defense in depth. A task id this boot does not know — including one minted
//! before a restart — is an explicit `404 task_unknown`; the device never guesses.

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use summrise_core::TaskId;

use super::status_wire::error_response;
use super::AppState;

/// Default page-size for the task list.
const TASKS_LIST_DEFAULT: usize = 20;
/// Largest page-size the task list answers.
const TASKS_LIST_MAX: usize = 64;
/// Most recent action cards one task detail returns.
const TASK_CALLS_MAX: usize = 64;

#[derive(Deserialize)]
pub(super) struct TaskListQuery {
    limit: Option<usize>,
}

/// `GET /api/local/tasks?limit=`: the bounded task summaries, newest first (default 20, max 64).
///
/// Each summary is the `task.list` shape plus the local-page-only C2 fields: `failures` (the
/// task's counter), `last_tool` (the newest call card's tool, `null` when none) and `active_call`
/// (`{tool, title, started_at_ms}` of the in-flight call, `null` when none). The last two are
/// derived from the recent-call card ring; no persisted state is added.
pub(super) async fn local_tasks(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<TaskListQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let limit = query
        .limit
        .unwrap_or(TASKS_LIST_DEFAULT)
        .clamp(1, TASKS_LIST_MAX);
    let all = app.txns.tasks();
    let total = all.len();
    let tasks: Vec<Value> = all
        .iter()
        .take(limit)
        .map(|task| {
            let cards = app.calls.for_task(&task.id, TASK_CALLS_MAX);
            let last_tool = cards.first().map(|card| card.tool.as_str());
            // A card is `running` from `call.started` until its finish rewrites the state; that
            // is the in-flight call the page shows as `active_call`.
            let active_call = cards
                .iter()
                .find(|card| card.state == "running")
                .map(|card| (card.tool.as_str(), card.title.as_str(), card.started_at_ms));
            task.local_summary_json(last_tool, active_call)
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "tasks": tasks, "total": total })),
    )
        .into_response()
}

/// `GET /api/local/tasks/:id`: one task's status document plus its recent call action cards,
/// newest first. Unknown or malformed ids are `404 task_unknown` (`{error, detail}`).
pub(super) async fn local_task_detail(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let Some(task_id) = TaskId::parse(&id) else {
        return error_response(StatusCode::NOT_FOUND, "task_unknown", None);
    };
    let Some(task) = app.txns.task(&task_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "task_unknown",
            Some(
                "no task with that id is live or retained on this device; if it restarted, \
                 live tasks were reset"
                    .to_owned(),
            ),
        );
    };
    let calls: Vec<Value> = app
        .calls
        .for_task(&task_id, TASK_CALLS_MAX)
        .iter()
        .map(|card| card.json())
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "task": task.status_json(), "calls": calls })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{fixture, get, send, token_hex};
    use axum::body::Body;
    use axum::http::{header, Request};
    use serde_json::json;

    fn same_origin_post(body: &Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/local/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    async fn tool_call(app: axum::Router, id: u64, name: &str, arguments: Value) -> Value {
        tool_call_meta(app, id, name, arguments, None).await
    }

    async fn tool_call_meta(
        app: axum::Router,
        id: u64,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
    ) -> Value {
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(meta) = meta {
            params["_meta"] = json!({ "summrise": meta });
        }
        let (status, answer) = send(
            app,
            same_origin_post(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": params
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    /// One task's row from the local page's list read.
    async fn local_task_row(app: &axum::Router, task_id: &str) -> Value {
        let (status, list) = send(app.clone(), get("/api/local/tasks?limit=10", None)).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        list["tasks"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["task_id"] == json!(task_id)))
            .cloned()
            .unwrap_or_else(|| panic!("task {task_id} is in the local task list: {list}"))
    }

    /// C2 (2.2.14): the local page's task summary carries the bounded call-derived fields the
    /// multi-task workbench needs (`failures`, `last_tool`, `active_call`). `active_call` is the
    /// in-flight call card while it runs and null afterwards; the MCP `task.list` summary keeps
    /// its existing shape (the C2 fields are local-page only).
    #[tokio::test]
    async fn local_task_summaries_carry_active_call_last_tool_and_failures() {
        let fixture = fixture("local-tasks-c2", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let app = fixture.app();

        let begun = tool_call(
            app.clone(),
            1,
            "task.begin",
            json!({ "title": "C2 summary task" }),
        )
        .await;
        assert_eq!(begun["result"]["isError"], false, "{begun}");
        let begun: Value = serde_json::from_str(
            begun["result"]["content"][0]["text"]
                .as_str()
                .expect("begin answers text"),
        )
        .expect("begin answers JSON");
        let task_id = begun["task_id"].as_str().expect("task id").to_owned();

        // Nothing in flight yet: the newest card is task.begin itself, no failure counted.
        let row = local_task_row(&app, &task_id).await;
        assert_eq!(row["failures"], 0, "{row}");
        assert_eq!(row["last_tool"], "task.begin", "{row}");
        assert_eq!(row["active_call"], Value::Null, "{row}");

        // A blocking run: the exec call's card stays in flight while the command runs, so the
        // local summary shows it as active_call; that same card is the newest tool (last_tool).
        #[cfg(unix)]
        let args = json!({ "command": "sleep", "args": ["2"] });
        #[cfg(windows)]
        let args = json!({ "command": "ping", "args": ["-n", "3", "127.0.0.1"] });
        let runner = app.clone();
        let bound_task = task_id.clone();
        let pending = tokio::spawn(async move {
            tool_call_meta(
                runner,
                2,
                "runs.exec",
                args,
                Some(json!({ "task": bound_task })),
            )
            .await
        });

        // While the run is in flight the summary shows it as active_call and as last_tool.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let active = loop {
            let row = local_task_row(&app, &task_id).await;
            if row["active_call"].is_object() {
                break row;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the in-flight call never appeared in the local summary: {row}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        assert_eq!(active["failures"], 0, "{active}");
        assert_eq!(active["last_tool"], "runs.exec", "{active}");
        let active_call = &active["active_call"];
        assert_eq!(active_call["tool"], "runs.exec", "{active}");
        assert!(
            active_call["title"]
                .as_str()
                .is_some_and(|title| !title.is_empty()),
            "the active call carries its action title: {active}"
        );
        assert!(
            active_call["started_at_ms"].as_u64().is_some(),
            "the active call carries its start time: {active}"
        );
        assert_eq!(
            active_call.as_object().map(|object| object.len()),
            Some(3),
            "active_call is exactly tool/title/started_at_ms: {active}"
        );

        let finished = pending.await.expect("the run call joins");
        assert_eq!(finished["result"]["isError"], false, "{finished}");
        let row = local_task_row(&app, &task_id).await;
        assert_eq!(row["active_call"], Value::Null, "{row}");
        assert_eq!(row["last_tool"], "runs.exec", "{row}");
        assert_eq!(row["failures"], 0, "{row}");

        // A failed dispatch under the task increments the task's failures counter; the task stays
        // running (no task-level failed state) and the newest tool is the failed call's tool.
        let failed = tool_call_meta(
            app.clone(),
            3,
            "terminal.read",
            json!({ "id": "session-999999" }),
            Some(json!({ "task": task_id })),
        )
        .await;
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        let row = local_task_row(&app, &task_id).await;
        assert_eq!(row["state"], "running", "{row}");
        assert_eq!(row["failures"], 1, "{row}");
        assert_eq!(row["active_call"], Value::Null, "{row}");
        assert_eq!(row["last_tool"], "terminal.read", "{row}");

        // The MCP `task.list` summary stays the existing shape: the C2 fields are local-only.
        let listed = tool_call(app.clone(), 4, "task.list", json!({})).await;
        assert_eq!(listed["result"]["isError"], false, "{listed}");
        let listed: Value = serde_json::from_str(
            listed["result"]["content"][0]["text"]
                .as_str()
                .expect("list answers text"),
        )
        .expect("list answers JSON");
        let listed_row = listed["tasks"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["task_id"] == json!(task_id)))
            .unwrap_or_else(|| panic!("the task is in task.list: {listed}"));
        assert_eq!(listed_row["state"], "running", "{listed_row}");
        assert!(listed_row.get("failures").is_none(), "{listed_row}");
        assert!(listed_row.get("last_tool").is_none(), "{listed_row}");
        assert!(listed_row.get("active_call").is_none(), "{listed_row}");
    }

    #[tokio::test]
    async fn the_page_reads_its_tasks_and_unknown_ids_are_404_task_unknown() {
        let fixture = fixture("local-tasks-read", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let app = fixture.app();

        // A page call begins a task through the page's own raw JSON-RPC door (panel holder).
        let begun = tool_call(
            app.clone(),
            1,
            "task.begin",
            json!({ "title": "Page task", "plan": ["first", "second"], "key": "page-key" }),
        )
        .await;
        assert_eq!(begun["result"]["isError"], false, "{begun}");
        let begun: Value = serde_json::from_str(
            begun["result"]["content"][0]["text"]
                .as_str()
                .expect("begin answers text"),
        )
        .expect("begin answers JSON");
        let task_id = begun["task_id"].as_str().expect("task id").to_owned();

        // A second call names the page's task explicitly: the panel box never auto-tasks,
        // but it may bind a call to a task it holds (the call rides the task's transaction).
        let listed = tool_call_meta(
            app.clone(),
            2,
            "files.list",
            json!({ "path": "." }),
            Some(json!({ "task": task_id, "plan_step": 1 })),
        )
        .await;
        assert_eq!(listed["result"]["isError"], false, "{listed}");

        let (status, list) = send(app.clone(), get("/api/local/tasks?limit=10", None)).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["total"], 1, "{list}");
        let row = &list["tasks"][0];
        assert_eq!(row["task_id"], json!(task_id), "{list}");
        assert_eq!(row["title"], "Page task");
        assert_eq!(row["state"], "running");
        assert_eq!(row["plan_steps"], 2);
        assert_eq!(row["origin"], "api");
        assert_eq!(row["client"], Value::Null);

        // One task's detail: the status document plus its recent call action cards.
        let (status, detail) = send(
            app.clone(),
            get(&format!("/api/local/tasks/{task_id}"), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["task"]["task_id"], json!(task_id), "{detail}");
        assert_eq!(detail["task"]["title"], "Page task");
        assert_eq!(detail["task"]["plan"][1]["title"], "second");
        let calls = detail["calls"].as_array().expect("calls is an array");
        assert!(!calls.is_empty(), "{detail}");
        let begin_card = calls
            .iter()
            .find(|card| card["tool"] == "task.begin")
            .expect("the begin call is a card");
        assert_eq!(begin_card["state"], "completed", "{begin_card}");
        assert_eq!(begin_card["title"], "Start task", "{begin_card}");
        assert_eq!(begin_card["ok"], true, "{begin_card}");
        assert_eq!(begin_card["task_id"], json!(task_id), "{begin_card}");
        assert!(begin_card["ms"].as_u64().is_some(), "{begin_card}");

        // Unknown and malformed ids are explicit 404 task_unknowns, never a guessed task.
        for id in ["task-0123456789abcdef-abc-99", "not-a-task"] {
            let (status, missing) =
                send(app.clone(), get(&format!("/api/local/tasks/{id}"), None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
            assert_eq!(missing["error"], "task_unknown", "{missing}");
        }

        // `_meta.summrise` on the page's raw door is still parsed: a malformed shape is -32602,
        // and the page task.begin cannot name a task to bind.
        let (status, malformed) = send(
            app.clone(),
            same_origin_post(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "files.list",
                    "arguments": { "path": "." },
                    "_meta": { "summrise": { "task": 7 } }
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{malformed}");
        assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    }

    /// Contract §3 / observe: one Run is one task Session. The page's task detail shows a run
    /// session with its id, kind and target, and `task.end` keeps the run (it does not kill or
    /// drop it from the retained task).
    #[tokio::test]
    async fn the_task_detail_lists_a_run_session_and_task_end_keeps_it() {
        let fixture = fixture("local-tasks-run-session", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let app = fixture.app();

        let begun = tool_call(
            app.clone(),
            1,
            "task.begin",
            json!({ "title": "Page run task" }),
        )
        .await;
        assert_eq!(begun["result"]["isError"], false, "{begun}");
        let begun: Value = serde_json::from_str(
            begun["result"]["content"][0]["text"]
                .as_str()
                .expect("begin answers text"),
        )
        .expect("begin answers JSON");
        let task_id = begun["task_id"].as_str().expect("task id").to_owned();

        let run = tool_call_meta(
            app.clone(),
            2,
            "runs.exec",
            json!({ "command": "echo", "args": ["page-run"] }),
            Some(json!({ "task": task_id })),
        )
        .await;
        assert_eq!(run["result"]["isError"], false, "{run}");
        let run: Value = serde_json::from_str(
            run["result"]["content"][0]["text"]
                .as_str()
                .expect("run answers text"),
        )
        .expect("run answers JSON");
        let run_id = run["id"].as_str().expect("run id").to_owned();
        let session_id = format!("run:{run_id}");

        let (status, detail) = send(
            app.clone(),
            get(&format!("/api/local/tasks/{task_id}"), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        let sessions = detail["task"]["sessions"]
            .as_array()
            .expect("sessions is an array");
        let row = sessions
            .iter()
            .find(|row| row["id"] == json!(session_id))
            .unwrap_or_else(|| panic!("the run session is in the task detail: {detail}"));
        assert_eq!(row["kind"], "run", "{row}");
        assert_eq!(row["tool"], "runs.exec", "{row}");
        assert_eq!(row["target"], json!(run_id), "{row}");
        assert_eq!(row["state"], "open", "{row}");

        let ended = tool_call(
            app.clone(),
            3,
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await;
        assert_eq!(ended["result"]["isError"], false, "{ended}");
        let (status, detail) = send(
            app.clone(),
            get(&format!("/api/local/tasks/{task_id}"), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        let kept = detail["task"]["sessions"]
            .as_array()
            .expect("sessions is an array")
            .iter()
            .find(|row| row["id"] == json!(session_id))
            .expect("the ended task keeps its run session");
        assert_eq!(kept["kind"], "run", "{kept}");
        assert_eq!(kept["state"], "open", "{kept}");
    }
}
