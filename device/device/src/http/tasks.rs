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
        .map(|task| task.summary_json())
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
