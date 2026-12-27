//! `operator stop|resume|status`: break-glass control through the local loopback operator API, the
//! same routes `scripts/operator-stop` and the desktop tray use, with the same success conditions.
//!
//! - `stop [--task ID]`: POST `/api/local/operator/stop` (all AI work) or
//!   POST `/api/local/operator/pause {"scope":"task","task_id":ID,"paused":true}`; success requires a
//!   2xx `{ok:true}` answer whose `operator_paused`/`paused` is true.
//! - `resume [--task ID]`: POST `/api/local/operator/pause` with `scope:"all",paused:false` (or
//!   `scope:"task"`); success requires a 2xx `{ok:true}` answer whose paused flag is not true.
//! - `status`: GET `/api/local/operator`; success is any 2xx JSON object.
//!
//! `--delay-seconds N` waits before the request (for scheduled task actions that must hold off),
//! and `--result PATH` writes the command's JSON document atomically even on failure. stdout still
//! carries the document. Exit codes: 0 success, 3 the API answered but the condition was not met (or
//! an HTTP error), 4 transport/OS failure or an unwritable result file.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::error::EXIT_FAILURE;
#[cfg(windows)]
use crate::error::{EXIT_OK, EXIT_REFUSED};
use crate::fsops::write_json_atomic;
use crate::timeutil::{now_iso_utc, now_unix_ms};

/// The default port matches `scripts/operator-stop` (the Linux hub's 7737); pass `--port 18080`
/// on a device.
pub const DEFAULT_PORT: u16 = 7737;
/// The request timeout matches `scripts/operator-stop`'s 10 s.
pub const REQUEST_TIMEOUT_MS: u64 = 10_000;
const BODY_CAP: usize = 1_048_576;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorAction {
    Stop,
    Resume,
    Status,
}

impl OperatorAction {
    pub fn as_str(self) -> &'static str {
        match self {
            OperatorAction::Stop => "stop",
            OperatorAction::Resume => "resume",
            OperatorAction::Status => "status",
        }
    }
}

pub struct OperatorCommand {
    pub action: OperatorAction,
    pub task: Option<String>,
    pub reason: Option<String>,
    pub port: u16,
    pub delay_seconds: u64,
    pub result: Option<PathBuf>,
}

fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn body_text(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 300 {
        one_line.chars().take(300).collect::<String>() + "…"
    } else {
        one_line
    }
}

fn parse_object(body: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn api_error_from_map(map: &Map<String, Value>, status: u16) -> Value {
    if let Some(Value::Object(error)) = map.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("http_error");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the local API refused the request");
        return json!({ "code": code, "message": message });
    }
    if let Some(code) = map.get("code").and_then(Value::as_str) {
        let message = map
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("the local API answered HTTP {status}"));
        return json!({ "code": code, "message": message });
    }
    json!({
        "code": "http_error",
        "message": format!("the local API answered HTTP {status}"),
    })
}

fn api_error(body: &[u8], status: u16) -> Value {
    if let Some(map) = parse_object(body) {
        return api_error_from_map(&map, status);
    }
    let text = body_text(body);
    json!({
        "code": "http_error",
        "message": if text.is_empty() {
            format!("the local API answered HTTP {status} without a body")
        } else {
            format!("HTTP {status}: {text}")
        },
    })
}

fn flag(map: &Map<String, Value>, key: &str) -> Option<bool> {
    map.get(key).and_then(Value::as_bool)
}

/// The request shape for an operator command: `(method, path, body)`.
fn plan(command: &OperatorCommand) -> (&'static str, String, Option<Value>) {
    let reason = command.reason.clone();
    match (command.action, &command.task) {
        (OperatorAction::Status, _) => ("GET", "/api/local/operator".to_owned(), None),
        (OperatorAction::Stop, Some(task)) => {
            let mut body = Map::new();
            body.insert("scope".into(), json!("task"));
            body.insert("task_id".into(), json!(task));
            body.insert("paused".into(), json!(true));
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            (
                "POST",
                "/api/local/operator/pause".to_owned(),
                Some(Value::Object(body)),
            )
        }
        (OperatorAction::Stop, None) => {
            let mut body = Map::new();
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            (
                "POST",
                "/api/local/operator/stop".to_owned(),
                Some(Value::Object(body)),
            )
        }
        (OperatorAction::Resume, Some(task)) => {
            let mut body = Map::new();
            body.insert("scope".into(), json!("task"));
            body.insert("task_id".into(), json!(task));
            body.insert("paused".into(), json!(false));
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            (
                "POST",
                "/api/local/operator/pause".to_owned(),
                Some(Value::Object(body)),
            )
        }
        (OperatorAction::Resume, None) => {
            let mut body = Map::new();
            body.insert("scope".into(), json!("all"));
            body.insert("paused".into(), json!(false));
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            (
                "POST",
                "/api/local/operator/pause".to_owned(),
                Some(Value::Object(body)),
            )
        }
    }
}

/// Whether the API answer satisfies the command's success condition. Pure so the exact rules are
/// tested without a server.
pub fn answer_satisfies(
    action: OperatorAction,
    task_scoped: bool,
    http_status: u16,
    map: &Map<String, Value>,
) -> bool {
    if !(200..300).contains(&http_status) {
        return false;
    }
    if action == OperatorAction::Status {
        return true;
    }
    if flag(map, "ok") != Some(true) {
        return false;
    }
    let paused = flag(map, "paused");
    let operator_paused = flag(map, "operator_paused");
    match action {
        OperatorAction::Status => true,
        OperatorAction::Stop => paused == Some(true) || operator_paused == Some(true),
        OperatorAction::Resume => {
            let _ = task_scoped;
            paused != Some(true) && operator_paused != Some(true)
        }
    }
}

/// The failure message when the API answered but the condition was not met.
fn unmet_message(action: OperatorAction, task_scoped: bool, map: &Map<String, Value>) -> String {
    let subject = if task_scoped {
        match map.get("task_id").and_then(Value::as_str) {
            Some(task) => format!("task {task}"),
            None => "the task".to_owned(),
        }
    } else {
        "AI work".to_owned()
    };
    match action {
        OperatorAction::Stop => format!("the local API answered but {subject} is not paused"),
        OperatorAction::Resume => format!("the local API answered but {subject} is still paused"),
        OperatorAction::Status => "the local API answered without a JSON object".to_owned(),
    }
}

/// Merge a 2xx/HTTP-error response into the command document and exit code.
#[cfg(windows)]
fn evaluate(command: &OperatorCommand, http_status: u16, body: &[u8]) -> (Value, i32) {
    let task_scoped = command.task.is_some();
    match parse_object(body) {
        Some(map) => {
            let status_ok = (200..300).contains(&http_status);
            let satisfied = answer_satisfies(command.action, task_scoped, http_status, &map);
            let mut document = map.clone();
            document.insert("ok".into(), json!(satisfied));
            document.insert("http".into(), json!(http_status));
            if satisfied {
                (Value::Object(document), EXIT_OK)
            } else if status_ok {
                document.insert(
                    "error".into(),
                    json!({
                        "code": "operator_state_unmet",
                        "message": unmet_message(command.action, task_scoped, &map),
                    }),
                );
                (Value::Object(document), EXIT_REFUSED)
            } else {
                let error = api_error_from_map(&map, http_status);
                document.insert("error".into(), error);
                (Value::Object(document), EXIT_REFUSED)
            }
        }
        None => {
            let status_ok = (200..300).contains(&http_status);
            if status_ok {
                (
                    json!({
                        "ok": false,
                        "http": http_status,
                        "error": {
                            "code": "invalid_response",
                            "message": format!(
                                "the local API answered HTTP {http_status} without a JSON object: {}",
                                body_text(body)
                            ),
                        },
                    }),
                    EXIT_FAILURE,
                )
            } else {
                (
                    json!({
                        "ok": false,
                        "http": http_status,
                        "error": api_error(body, http_status),
                    }),
                    EXIT_REFUSED,
                )
            }
        }
    }
}

fn add_timing(document: &mut Value) {
    if let Value::Object(map) = document {
        map.insert("at".to_owned(), json!(now_iso_utc()));
        map.insert("at_ms".to_owned(), json!(now_unix_ms()));
    }
}

/// Atomically write `--result`; an unwritable result turns the command into exit 4.
fn finalize_result(mut document: Value, result: Option<&PathBuf>, exit: i32) -> (Value, i32) {
    let Some(path) = result else {
        return (document, exit);
    };
    match write_json_atomic(path, &document) {
        Ok(()) => (document, exit),
        Err(error) => {
            if let Value::Object(map) = &mut document {
                map.insert("ok".to_owned(), Value::Bool(false));
                map.insert(
                    "error".to_owned(),
                    json!({
                        "code": "result_write_failed",
                        "message": format!("cannot write --result {}: {error}", path.display()),
                    }),
                );
                map.insert("result_write_failed".to_owned(), Value::Bool(true));
            }
            (document, EXIT_FAILURE)
        }
    }
}

/// Execute one operator command, returning `(document, exit_code)`.
pub fn run(command: &OperatorCommand) -> (Value, i32) {
    #[cfg(not(windows))]
    {
        let _ = command;
        let error = crate::error::CliError::unsupported("operator");
        let mut document = error.document();
        add_timing(&mut document);
        finalize_result(document, command.result.as_ref(), EXIT_FAILURE)
    }
    #[cfg(windows)]
    {
        if command.delay_seconds > 0 {
            // A scheduled task action can hold off before touching the API; cap at a day.
            std::thread::sleep(std::time::Duration::from_secs(
                command.delay_seconds.min(86_400),
            ));
        }
        let base = base_url(command.port);
        let (method, path, body) = plan(command);
        let url = format!("{base}{path}");
        let body_bytes = body
            .as_ref()
            .map(|body| serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec()));
        let headers: Vec<(String, String)> = if body_bytes.is_some() {
            vec![("Content-Type".to_owned(), "application/json".to_owned())]
        } else {
            Vec::new()
        };
        let response = crate::http::fetch(
            method,
            &url,
            Some(&base),
            &headers,
            body_bytes.as_deref(),
            REQUEST_TIMEOUT_MS,
            BODY_CAP,
        );
        let (mut document, exit) = match response {
            Ok(response) => evaluate(command, response.status, &response.body),
            Err(error) => (
                json!({
                    "ok": false,
                    "http": null,
                    "error": { "code": error.code, "message": error.message },
                }),
                EXIT_FAILURE,
            ),
        };
        if let Value::Object(map) = &mut document {
            map.insert("action".to_owned(), json!(command.action.as_str()));
        }
        add_timing(&mut document);
        finalize_result(document, command.result.as_ref(), exit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn stop_success_requires_ok_true_and_paused_true() {
        let ok = map(json!({"ok": true, "operator_paused": true, "calls_cancelled": 2}));
        assert!(answer_satisfies(OperatorAction::Stop, false, 200, &ok));
        let unpaused = map(json!({"ok": true, "operator_paused": false}));
        assert!(!answer_satisfies(
            OperatorAction::Stop,
            false,
            200,
            &unpaused
        ));
        let not_ok = map(json!({"ok": false, "operator_paused": true}));
        assert!(!answer_satisfies(OperatorAction::Stop, false, 200, &not_ok));
        let http_error = map(json!({"ok": true, "operator_paused": true}));
        assert!(!answer_satisfies(
            OperatorAction::Stop,
            false,
            500,
            &http_error
        ));
        // The task-scoped route answers with `paused`, the all-work route with `operator_paused`.
        let task = map(json!({"ok": true, "paused": true, "task_id": "t1"}));
        assert!(answer_satisfies(OperatorAction::Stop, true, 200, &task));
    }

    #[test]
    fn resume_success_requires_ok_true_and_not_paused() {
        let resumed = map(json!({"ok": true, "operator_paused": false}));
        assert!(answer_satisfies(
            OperatorAction::Resume,
            false,
            200,
            &resumed
        ));
        let still_paused = map(json!({"ok": true, "operator_paused": true}));
        assert!(!answer_satisfies(
            OperatorAction::Resume,
            false,
            200,
            &still_paused
        ));
        let task_resumed = map(json!({"ok": true, "paused": false, "task_id": "t1"}));
        assert!(answer_satisfies(
            OperatorAction::Resume,
            true,
            200,
            &task_resumed
        ));
        let task_paused = map(json!({"ok": true, "paused": true, "task_id": "t1"}));
        assert!(!answer_satisfies(
            OperatorAction::Resume,
            true,
            200,
            &task_paused
        ));
        let not_ok = map(json!({"ok": false, "operator_paused": false}));
        assert!(!answer_satisfies(
            OperatorAction::Resume,
            false,
            200,
            &not_ok
        ));
    }

    #[test]
    fn status_only_needs_a_2xx_json_object() {
        let snapshot = map(json!({"operator_paused": false, "tasks": []}));
        assert!(answer_satisfies(
            OperatorAction::Status,
            false,
            200,
            &snapshot
        ));
        assert!(!answer_satisfies(
            OperatorAction::Status,
            false,
            503,
            &snapshot
        ));
    }

    #[test]
    fn plans_match_the_scripts_routes_and_bodies() {
        let stop_all = OperatorCommand {
            action: OperatorAction::Stop,
            task: None,
            reason: None,
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        let (method, path, body) = plan(&stop_all);
        assert_eq!(
            (method, path.as_str()),
            ("POST", "/api/local/operator/stop")
        );
        assert_eq!(body.unwrap(), json!({}));

        let stop_task = OperatorCommand {
            action: OperatorAction::Stop,
            task: Some("t-1".into()),
            reason: Some("operator_stop".into()),
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        let (method, path, body) = plan(&stop_task);
        assert_eq!(
            (method, path.as_str()),
            ("POST", "/api/local/operator/pause")
        );
        assert_eq!(
            body.unwrap(),
            json!({"scope": "task", "task_id": "t-1", "paused": true, "reason": "operator_stop"})
        );

        let resume_all = OperatorCommand {
            action: OperatorAction::Resume,
            task: None,
            reason: None,
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        let (method, path, body) = plan(&resume_all);
        assert_eq!(
            (method, path.as_str()),
            ("POST", "/api/local/operator/pause")
        );
        assert_eq!(body.unwrap(), json!({"scope": "all", "paused": false}));

        let resume_task = OperatorCommand {
            action: OperatorAction::Resume,
            task: Some("t-1".into()),
            reason: Some("resume".into()),
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        let (_, _, body) = plan(&resume_task);
        assert_eq!(
            body.unwrap(),
            json!({"scope": "task", "task_id": "t-1", "paused": false, "reason": "resume"})
        );

        let status = OperatorCommand {
            action: OperatorAction::Status,
            task: None,
            reason: None,
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        assert_eq!(
            plan(&status),
            ("GET", "/api/local/operator".to_owned(), None)
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_operator_returns_unsupported_document() {
        let command = OperatorCommand {
            action: OperatorAction::Status,
            task: None,
            reason: None,
            port: 18080,
            delay_seconds: 0,
            result: None,
        };
        let (document, exit) = run(&command);
        assert_eq!(exit, 4);
        assert_eq!(document["ok"], json!(false));
        assert_eq!(document["error"]["code"], json!("unsupported_platform"));
    }
}
