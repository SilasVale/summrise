//! `release-cleanup`: the detached SYSTEM task that ends the release's auto tasks and leaked probe
//! tasks after a release rollout, posts the facts to the hub receiver, and unregisters itself.
//!
//! It only talks to the local loopback API (the AI doors are paused by design at that moment):
//! `GET /`, `GET /api/panel`, `GET /api/local/tasks`, then for each matching running task
//! `POST /api/local/operator/pause {"scope":"task","task_id":ID,"paused":true}` followed by
//! `POST /api/local/operator/tasks/ID/end {"outcome":"completed","reason":"release_cleanup"}`.
//! Matching is exactly the old cleanup's rule: `origin=auto` tasks started at or after
//! `--cutoff-ms`, and `origin=api` tasks whose title starts with `Release`
//! started at or after the cutoff. Unrelated tasks are never touched.
//!
//! Order: sleep ~12 s (the register/start probe task must finish), probe before, end matches, probe
//! after, POST `{label, at, cutoff, page, panel, tasks_before, running_before, ended, tasks_after}`
//! to `--receiver-url`, unregister `LeadCleanup216` (`--if-present`), print one JSON object. It
//! never deletes `summrise-ops.exe`.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use serde_json::Map;
use serde_json::{json, Value};

use crate::error::EXIT_FAILURE;
#[cfg(windows)]
use crate::error::{EXIT_OK, EXIT_REFUSED};
#[cfg(windows)]
use crate::timeutil::{now_iso_utc, now_unix_ms};

/// The task's own name, unregistered at the end (`--if-present`).
pub const CLEANUP_TASK_NAME: &str = "LeadCleanup216";
/// The default device port.
pub const DEFAULT_PORT: u16 = 18080;
/// The old cleanup script's initial wait: the register/start probe task has to end first.
pub const INITIAL_DELAY_SECONDS: u64 = 12;
/// The end reason written on the operator end route.
pub const END_REASON: &str = "release_cleanup";
const HTTP_TIMEOUT_MS: u64 = 15_000;
const RECEIVER_TIMEOUT_MS: u64 = 20_000;
const BODY_CAP: usize = 1_048_576;

#[derive(Clone, Debug)]
pub struct ReleaseCleanupCommand {
    pub cutoff_ms: u64,
    pub label: String,
    pub receiver_url: String,
    pub port: u16,
}

fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn body_preview(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 200 {
        one_line.chars().take(200).collect::<String>() + "…"
    } else {
        one_line
    }
}

fn encode_path_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether a task summary is one the cleanup owns: `origin=auto` at/after the cutoff, or an
/// `origin=api` release probe (`title` starts with `Release`) at/after the cutoff. The rule is
/// version-agnostic so a rollout never needs a code edit to clean up its own probe tasks.
pub fn is_cleanup_target(task: &Value, cutoff_ms: u64) -> bool {
    let started = task
        .get("started_at_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if started < cutoff_ms {
        return false;
    }
    let origin = task.get("origin").and_then(Value::as_str).unwrap_or("");
    if origin == "auto" {
        return true;
    }
    if origin == "api" {
        let title = task.get("title").and_then(Value::as_str).unwrap_or("");
        return title.starts_with("Release");
    }
    false
}

/// The matching running tasks among `/api/local/tasks`'s `tasks` array, in their given order.
pub fn matching_running(tasks: &Value, cutoff_ms: u64) -> Vec<Value> {
    tasks
        .get("tasks")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|task| task.get("state").and_then(Value::as_str) == Some("running"))
                .filter(|task| is_cleanup_target(task, cutoff_ms))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn ids_of(tasks: &[Value]) -> Vec<String> {
    tasks
        .iter()
        .filter_map(|task| {
            task.get("task_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn get_page(base: &str) -> Value {
    let url = format!("{base}/");
    match crate::http::fetch(
        "GET",
        &url,
        Some(base),
        &[],
        None,
        HTTP_TIMEOUT_MS,
        crate::http::PAGE_BODY_CAP,
    ) {
        Ok(response) => json!({
            "status": response.status,
            "bytes": response.body.len(),
        }),
        Err(error) => json!({ "error": error.message }),
    }
}

fn get_json(base: &str, path: &str) -> Value {
    let url = format!("{base}{path}");
    match crate::http::fetch(
        "GET",
        &url,
        Some(base),
        &[],
        None,
        HTTP_TIMEOUT_MS,
        BODY_CAP,
    ) {
        Ok(response) => {
            if !(200..300).contains(&response.status) {
                return json!({
                    "error": format!("HTTP {}: {}", response.status, body_preview(&response.body)),
                });
            }
            match serde_json::from_slice::<Value>(&response.body) {
                Ok(value @ Value::Object(_)) => value,
                Ok(_) => json!({ "error": "the endpoint answered with a non-object JSON value" }),
                Err(error) => json!({
                    "error": format!(
                        "the endpoint answered a non-JSON body ({error}): {}",
                        body_preview(&response.body)
                    ),
                }),
            }
        }
        Err(error) => json!({ "error": error.message }),
    }
}

fn post_json(base: &str, path: &str, body: &Value) -> Result<u16, String> {
    let url = format!("{base}{path}");
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    match crate::http::fetch(
        "POST",
        &url,
        Some(base),
        &[("Content-Type".to_owned(), "application/json".to_owned())],
        Some(&bytes),
        HTTP_TIMEOUT_MS,
        256 * 1024,
    ) {
        Ok(response) => Ok(response.status),
        Err(error) => Err(error.message),
    }
}

/// POST the result JSON to the receiver. Returns `(http_status, error_message)`.
fn post_result(receiver_url: &str, result: &Value) -> (Option<u16>, Option<String>) {
    let bytes = match serde_json::to_vec(result) {
        Ok(bytes) => bytes,
        Err(error) => return (None, Some(format!("cannot serialize the result: {error}"))),
    };
    match crate::http::fetch(
        "POST",
        receiver_url,
        None,
        &[("Content-Type".to_owned(), "application/json".to_owned())],
        Some(&bytes),
        RECEIVER_TIMEOUT_MS,
        256 * 1024,
    ) {
        Ok(response) => {
            if (200..300).contains(&response.status) {
                (Some(response.status), None)
            } else {
                (
                    Some(response.status),
                    Some(format!(
                        "receiver answered HTTP {}: {}",
                        response.status,
                        body_preview(&response.body)
                    )),
                )
            }
        }
        Err(error) => (None, Some(error.message)),
    }
}

/// Run the cleanup and return `(document, exit_code)`. The document is what is posted to the
/// receiver plus `receiver`/`unregistered` facts for stdout.
pub fn run(command: &ReleaseCleanupCommand) -> (Value, i32) {
    #[cfg(not(windows))]
    {
        let _ = command;
        let error = crate::error::CliError::unsupported("release-cleanup");
        (error.document(), EXIT_FAILURE)
    }
    #[cfg(windows)]
    {
        let base = base_url(command.port);
        // 1) Let the register/start probe task finish (the old cleanup waited ~12 s).
        std::thread::sleep(Duration::from_secs(INITIAL_DELAY_SECONDS));

        // 2) Before probes.
        let page = get_page(&base);
        let panel = get_json(&base, "/api/panel");
        let tasks_before = get_json(&base, "/api/local/tasks");
        let running_tasks = matching_running(&tasks_before, command.cutoff_ms);
        let running_before = ids_of(&running_tasks);

        // 3) Pause and end each matching running task, one by one.
        let mut ended: Vec<String> = Vec::new();
        let mut ended_detail: Vec<Value> = Vec::new();
        for task in &running_tasks {
            let Some(task_id) = task.get("task_id").and_then(Value::as_str) else {
                continue;
            };
            let pause = post_json(
                &base,
                "/api/local/operator/pause",
                &json!({ "scope": "task", "task_id": task_id, "paused": true }),
            );
            let end = post_json(
                &base,
                &format!(
                    "/api/local/operator/tasks/{}/end",
                    encode_path_segment(task_id)
                ),
                &json!({ "outcome": "completed", "reason": END_REASON }),
            );
            let end_ok = matches!(end, Ok(status) if (200..300).contains(&status));
            if end_ok {
                ended.push(task_id.to_owned());
            }
            ended_detail.push(json!({
                "task_id": task_id,
                "title": task.get("title"),
                "origin": task.get("origin"),
                "pause_ok": matches!(pause, Ok(status) if (200..300).contains(&status)),
                "end_ok": end_ok,
                "end_status": match &end { Ok(status) => json!(status), Err(_) => Value::Null },
                "error": match (&pause, &end) {
                    (Err(error), _) => json!(error),
                    (_, Err(error)) => json!(error),
                    _ => Value::Null,
                },
            }));
        }

        // 4) After probes.
        let tasks_after = get_json(&base, "/api/local/tasks");
        let still_running = matching_running(&tasks_after, command.cutoff_ms);
        let running_after = ids_of(&still_running);
        let page_after = get_page(&base);
        let panel_after = get_json(&base, "/api/panel");

        // 5) Build the result: the receiver-shaped document (the old keys) plus diagnostics.
        let mut result = Map::new();
        result.insert("label".into(), json!(command.label));
        result.insert("at".into(), json!(now_iso_utc()));
        result.insert("at_ms".into(), json!(now_unix_ms()));
        result.insert("cutoff".into(), json!(command.cutoff_ms));
        result.insert("page".into(), page_after);
        result.insert("panel".into(), panel_after);
        result.insert("tasks_before".into(), tasks_before);
        result.insert("running_before".into(), json!(running_before));
        result.insert("ended".into(), json!(ended));
        result.insert("tasks_after".into(), tasks_after);
        result.insert("running_after".into(), json!(running_after));
        result.insert("ended_detail".into(), json!(ended_detail));
        result.insert("page_before".into(), page);
        result.insert("panel_before".into(), panel);

        // 6) POST to the receiver.
        let result_value = Value::Object(result.clone());
        let (receiver_status, receiver_error) = post_result(&command.receiver_url, &result_value);
        let receiver_ok = receiver_error.is_none();
        result.insert(
            "receiver".into(),
            json!({
                "url": command.receiver_url,
                "http": receiver_status,
                "ok": receiver_ok,
                "error": receiver_error,
            }),
        );

        // 7) Unregister this task (--if-present) and record the outcome; never delete the runner.
        let unregistered = match crate::task::unregister(CLEANUP_TASK_NAME, true) {
            Ok(removed) => json!(removed),
            Err(error) => {
                result.insert(
                    "unregister_error".into(),
                    json!({ "code": error.code, "message": error.message }),
                );
                Value::Null
            }
        };
        result.insert("unregistered".into(), unregistered);

        let complete =
            receiver_ok && running_after.is_empty() && ended.len() == running_before.len();
        result.insert("ok".into(), json!(complete));
        let exit = if complete {
            EXIT_OK
        } else if !receiver_ok {
            EXIT_FAILURE
        } else {
            EXIT_REFUSED
        };
        (Value::Object(result), exit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, origin: &str, title: &str, state: &str, started: u64) -> Value {
        json!({
            "task_id": id,
            "origin": origin,
            "title": title,
            "state": state,
            "started_at_ms": started,
        })
    }

    #[test]
    fn matching_follows_the_old_cleanup_rule() {
        let cutoff = 1_000u64;
        let tasks = json!({
            "tasks": [
                task("auto-new", "auto", "anything", "running", 1_500),
                task("auto-old", "auto", "anything", "running", 500),
                task("probe-new", "api", "Release probe 2.2.16", "running", 1_500),
                task("probe-nonrelease", "api", "Other 2.2.16", "running", 1_500),
                task("probe-any-version", "api", "Release probe 2.2.15", "running", 1_500),
                task("probe-old", "api", "Release probe 2.2.16", "running", 500),
                task("api-other", "api", "Operator work", "running", 2_000),
                task("auto-done", "auto", "anything", "completed", 2_000),
                task("page-new", "page", "Release 2.2.16", "running", 2_000),
            ],
            "total": 9
        });
        let matched = matching_running(&tasks, cutoff);
        assert_eq!(
            ids_of(&matched),
            vec![
                "auto-new".to_owned(),
                "probe-new".to_owned(),
                "probe-any-version".to_owned(),
            ]
        );
    }

    #[test]
    fn non_object_or_missing_tasks_are_empty() {
        assert!(matching_running(&json!({"error": "unreachable"}), 0).is_empty());
        assert!(matching_running(&json!({}), 0).is_empty());
    }

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(encode_path_segment("task-abc_DEF.1"), "task-abc_DEF.1");
        assert_eq!(encode_path_segment("a/b c"), "a%2Fb%20c");
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_release_cleanup_is_unsupported() {
        let (document, exit) = run(&ReleaseCleanupCommand {
            cutoff_ms: 1,
            label: "9vh".into(),
            receiver_url: "http://127.0.0.1:1/result-9vh".into(),
            port: DEFAULT_PORT,
        });
        assert_eq!(exit, 4);
        assert_eq!(document["error"]["code"], json!("unsupported_platform"));
    }
}
