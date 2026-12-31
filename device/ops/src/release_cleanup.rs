//! `release-cleanup`: the detached SYSTEM task that ends the release's auto tasks and leaked probe
//! tasks after a release rollout, clears the ended test records from the page's retained list,
//! unregisters itself and sweeps stale `LeadCleanup*` scheduled tasks, then posts the facts to the
//! hub receiver.
//!
//! It only talks to the local loopback API (the AI doors are paused by design at that moment):
//! `GET /`, `GET /api/panel`, `GET /api/local/tasks`, then for each matching running task
//! `POST /api/local/operator/pause {"scope":"task","task_id":ID,"paused":true}` followed by
//! `POST /api/local/operator/tasks/ID/end {"outcome":"completed","reason":"release_cleanup"}`.
//! Then it calls `POST /api/local/operator/tasks/clear-tests {}`, which drops the *ended*
//! release/acceptance probe tasks (explicit `api` tasks whose client starts with `Summrise
//! Release Probe`, or whose title is an `R-3 … probe`) from the page's retained task list without
//! touching running tasks, operator work or real records.
//! Matching for the running end step follows the old cleanup's rule plus the same probe rule:
//! `origin=auto` tasks started at or after `--cutoff-ms`, and `origin=api` probe tasks started at
//! or after the cutoff. Unrelated tasks are never touched.
//!
//! `--task-name` is required and names the task registration running this command, so the
//! self-unregister cannot drift from the lane's registered name. After the clear-tests step it
//! unregisters `--task-name` (`--if-present`), lists tasks matching `LeadCleanup`, unregisters
//! every stale `LeadCleanup*` task except the current name, and re-lists to collect
//! `stale_remaining`.
//!
//! Order: sleep ~12 s (the register/start probe task must finish), probe before, end matches,
//! clear ended test records, probe after, unregister self, sweep stale cleanup tasks, POST
//! `{label, task_name, at, cutoff, page, panel, tasks_before, running_before, ended,
//! cleared_tests, tasks_after, unregistered, stale_unregistered, stale_remaining}` (plus
//! `unregister_error`/`stale_error` when applicable) to `--receiver-url`, print one JSON object.
//! `ok` requires the cleanup checks, no unregister error, no stale error and no remaining
//! `LeadCleanup*` task; the printed copy also requires the receiver POST to succeed.
//!
//! Self-unregister runs before the POST so the receiver document carries the unregister and stale
//! facts. If a real Windows run shows that unregistering the running task stops this process
//! before the POST, fall back to posting the result first with the stale facts only on stdout and
//! record that limitation in the evidence; never invent a green result. It never deletes
//! `summrise-ops.exe`.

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

/// The shared prefix of the release cleanup's scheduled tasks. The stale sweep covers only tasks
/// whose name starts with this prefix and never touches rollback or other scheduled tasks.
pub const STALE_CLEANUP_PREFIX: &str = "LeadCleanup";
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
    pub task_name: String,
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

/// The stale cleanup tasks to remove: names starting with [`STALE_CLEANUP_PREFIX`] other than the
/// currently running task `current`, in their given order. [`crate::task::list`] filters by
/// case-insensitive substring, so this exact-prefix filter keeps unrelated names out of the sweep.
pub fn stale_cleanup_targets(names: &[String], current: &str) -> Vec<String> {
    names
        .iter()
        .filter(|name| name.starts_with(STALE_CLEANUP_PREFIX) && name.as_str() != current)
        .cloned()
        .collect()
}

/// Every `LeadCleanup*` task still registered after the sweep, in their given order. This includes
/// `current` when its own unregister failed, so a leftover self-registration is never omitted from
/// `stale_remaining`.
fn remaining_cleanup_tasks(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| name.starts_with(STALE_CLEANUP_PREFIX))
        .cloned()
        .collect()
}

/// Whether a task title is a release/acceptance probe: an `R-3 … probe`. A bare `Release…` title is
/// not a marker — a real task can start with that word — so probe tasks created by the release
/// scripts are matched by their client attribution instead. The rule is version-agnostic so a
/// rollout never needs a code edit to clean up its own probe tasks.
fn is_probe_title(title: &str) -> bool {
    title.starts_with("R-3 ") && title.to_ascii_lowercase().contains("probe")
}

/// Whether a task summary carries the release-probe client attribution (`Summrise Release Probe…`).
fn is_probe_client(task: &Value) -> bool {
    task.get("client")
        .and_then(|client| client.get("name"))
        .and_then(Value::as_str)
        .is_some_and(|name| name.starts_with("Summrise Release Probe"))
}

/// Whether a task summary is one the cleanup owns: `origin=auto` at/after the cutoff, or an
/// `origin=api` release/acceptance probe (probe client or an `R-3 … probe` title) at/after the
/// cutoff. A real `Release…` task with no probe marker is never a target. The rule is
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
        return is_probe_client(task) || is_probe_title(title);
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

/// POST a JSON body to a local route and return either the parsed object answer or a JSON error
/// object (`{ok:false, status, error}` so the cleanup result document always carries the facts).
fn post_json_value(base: &str, path: &str, body: &Value) -> Value {
    let url = format!("{base}{path}");
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    match crate::http::fetch(
        "POST",
        &url,
        Some(base),
        &[("Content-Type".to_owned(), "application/json".to_owned())],
        Some(&bytes),
        HTTP_TIMEOUT_MS,
        BODY_CAP,
    ) {
        Ok(response) => {
            if !(200..300).contains(&response.status) {
                return json!({
                    "ok": false,
                    "status": response.status,
                    "error": format!("HTTP {}: {}", response.status, body_preview(&response.body)),
                });
            }
            match serde_json::from_slice::<Value>(&response.body) {
                Ok(value @ Value::Object(_)) => value,
                Ok(_) => json!({
                    "ok": false,
                    "status": response.status,
                    "error": "the endpoint answered with a non-object JSON value",
                }),
                Err(error) => json!({
                    "ok": false,
                    "status": response.status,
                    "error": format!(
                        "the endpoint answered a non-JSON body ({error}): {}",
                        body_preview(&response.body)
                    ),
                }),
            }
        }
        Err(error) => json!({ "ok": false, "status": Value::Null, "error": error.message }),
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

/// Unregister every stale `LeadCleanup*` task except the current one and re-list to report what
/// remains. Returns `(stale_unregistered, stale_remaining, errors)`; each error is a JSON object
/// `{stage, code, message}` with `name` on an unregister failure. Never invents a removal: a name
/// enters `stale_unregistered` only when the unregister call reported it removed.
#[cfg(windows)]
fn sweep_stale_cleanup_tasks(current: &str) -> (Vec<String>, Vec<String>, Vec<Value>) {
    fn list_names(stage: &str, errors: &mut Vec<Value>) -> Vec<String> {
        match crate::task::list(Some(STALE_CLEANUP_PREFIX)) {
            Ok(tasks) => tasks.into_iter().map(|task| task.name).collect(),
            Err(error) => {
                errors.push(json!({
                    "stage": stage,
                    "code": error.code,
                    "message": error.message,
                }));
                Vec::new()
            }
        }
    }

    let mut errors = Vec::new();
    let names = list_names("list", &mut errors);
    let mut unregistered = Vec::new();
    for target in stale_cleanup_targets(&names, current) {
        match crate::task::unregister(&target, true) {
            Ok(true) => unregistered.push(target),
            Ok(false) => {}
            Err(error) => errors.push(json!({
                "stage": "unregister",
                "name": target,
                "code": error.code,
                "message": error.message,
            })),
        }
    }
    let remaining_names = list_names("list-after", &mut errors);
    let remaining = remaining_cleanup_tasks(&remaining_names);
    (unregistered, remaining, errors)
}

/// Run the cleanup and return `(document, exit_code)`. The document carries the posted receiver
/// facts plus the receiver outcome for stdout.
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

        // 4) Clear ended release/acceptance test records from the page's retained task list. The
        // route never removes running or non-test tasks; it only drops ended probes and audits
        // `operator.tasks_cleared`.
        let cleared_tests =
            post_json_value(&base, "/api/local/operator/tasks/clear-tests", &json!({}));
        let cleared_ok = cleared_tests.get("ok").and_then(Value::as_bool) == Some(true);

        // 5) After probes.
        let tasks_after = get_json(&base, "/api/local/tasks");
        let still_running = matching_running(&tasks_after, command.cutoff_ms);
        let running_after = ids_of(&still_running);
        let page_after = get_page(&base);
        let panel_after = get_json(&base, "/api/panel");

        // 6) Build the result: the receiver-shaped document (the old keys) plus diagnostics.
        let mut result = Map::new();
        result.insert("label".into(), json!(command.label));
        result.insert("task_name".into(), json!(command.task_name));
        result.insert("at".into(), json!(now_iso_utc()));
        result.insert("at_ms".into(), json!(now_unix_ms()));
        result.insert("cutoff".into(), json!(command.cutoff_ms));
        result.insert("page".into(), page_after);
        result.insert("panel".into(), panel_after);
        result.insert("tasks_before".into(), tasks_before);
        result.insert("running_before".into(), json!(running_before));
        result.insert("ended".into(), json!(ended));
        result.insert("cleared_tests".into(), cleared_tests);
        result.insert("tasks_after".into(), tasks_after);
        result.insert("running_after".into(), json!(running_after));
        result.insert("ended_detail".into(), json!(ended_detail));
        result.insert("page_before".into(), page);
        result.insert("panel_before".into(), panel);

        // 7) Unregister this task (--if-present) before the final result POST so the receiver
        //    document carries the unregister fact. If a real Windows run shows that unregistering
        //    the running task stops this process before the POST, fall back to posting first with
        //    the unregister/stale facts only on stdout and record that limitation; never delete
        //    the runner and never invent a green result.
        let unregister_ok = match crate::task::unregister(&command.task_name, true) {
            Ok(removed) => {
                result.insert("unregistered".into(), json!(removed));
                true
            }
            Err(error) => {
                result.insert("unregistered".into(), Value::Null);
                result.insert(
                    "unregister_error".into(),
                    json!({ "code": error.code, "message": error.message }),
                );
                false
            }
        };

        // 8) Sweep every other `LeadCleanup*` task, then re-list to confirm what remains. List or
        //    unregister failures are recorded in `stale_error`; the sweep never claims a stale
        //    task was removed when it was not.
        let (stale_unregistered, stale_remaining, stale_errors) =
            sweep_stale_cleanup_tasks(&command.task_name);
        let stale_ok = stale_errors.is_empty() && stale_remaining.is_empty();
        result.insert("stale_unregistered".into(), json!(stale_unregistered));
        result.insert("stale_remaining".into(), json!(stale_remaining));
        if !stale_errors.is_empty() {
            result.insert("stale_error".into(), Value::Array(stale_errors));
        }

        // 9) POST the final result to the receiver. The posted `ok` covers the local cleanup
        //    outcome (including self-unregister and the stale sweep); the printed copy also
        //    requires the receiver POST itself to succeed.
        let local_complete = cleared_ok
            && running_after.is_empty()
            && ended.len() == running_before.len()
            && unregister_ok
            && stale_ok;
        result.insert("ok".into(), json!(local_complete));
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
        let complete = local_complete && receiver_ok;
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

    fn probe_task(id: &str, title: &str, state: &str, started: u64) -> Value {
        json!({
            "task_id": id,
            "origin": "api",
            "title": title,
            "client": { "name": "Summrise Release Probe 2.2.19" },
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
                probe_task("probe-new", "Release probe 2.2.16", "running", 1_500),
                task("probe-nonrelease", "api", "Other 2.2.16", "running", 1_500),
                probe_task("probe-any-version", "Release probe 2.2.15", "running", 1_500),
                probe_task("probe-old", "Release probe 2.2.16", "running", 500),
                task("r3-new", "api", "R-3 2026-12-29 real DSH attribution probe (2.2.19)", "running", 1_500),
                task("r3-old", "api", "R-3 2026-12-29 real DSH attribution probe (2.2.18)", "running", 500),
                task("r3-not-probe", "api", "R-3 2026-12-29 report", "running", 1_500),
                json!({
                    "task_id": "probe-client",
                    "origin": "api",
                    "title": "Nightly verification",
                    "client": { "name": "Summrise Release Probe 2.2.19" },
                    "state": "running",
                    "started_at_ms": 1_500,
                }),
                // A real task whose title happens to start with "Release" is never a probe.
                task("real-release-title", "api", "Release notes 2.2.21", "running", 1_500),
                json!({
                    "task_id": "real-client",
                    "origin": "api",
                    "title": "Nightly verification",
                    "client": { "name": "work.saisi.online" },
                    "state": "running",
                    "started_at_ms": 1_500,
                }),
                task("api-other", "api", "Operator work", "running", 2_000),
                task("auto-done", "auto", "anything", "completed", 2_000),
                task("page-new", "page", "Release 2.2.16", "running", 2_000),
            ],
            "total": 14
        });
        let matched = matching_running(&tasks, cutoff);
        assert_eq!(
            ids_of(&matched),
            vec![
                "auto-new".to_owned(),
                "probe-new".to_owned(),
                "probe-any-version".to_owned(),
                "r3-new".to_owned(),
                "probe-client".to_owned(),
            ]
        );
        // The same predicate, applied to an ended task, identifies the clear-tests targets.
        let ended = probe_task("ended-probe", "Release probe 2.2.19", "completed", 1_500);
        assert!(is_cleanup_target(&ended, cutoff));
        let ended_real = task(
            "ended-real-release",
            "api",
            "Release notes 2.2.21",
            "completed",
            1_500,
        );
        assert!(!is_cleanup_target(&ended_real, cutoff));
    }

    #[test]
    fn stale_cleanup_targets_filters_prefix_and_current() {
        let names = vec![
            "LeadCleanup216".to_owned(),
            "LeadCleanup223".to_owned(),
            "LeadCleanup".to_owned(),
            "LeadCleanup224".to_owned(),
            "SummriseRepair".to_owned(),
            "OtherLeadCleanup".to_owned(),
            "leadcleanup225".to_owned(),
        ];
        assert_eq!(
            stale_cleanup_targets(&names, "LeadCleanup223"),
            vec![
                "LeadCleanup216".to_owned(),
                "LeadCleanup".to_owned(),
                "LeadCleanup224".to_owned(),
            ]
        );
        assert!(stale_cleanup_targets(&["LeadCleanup223".to_owned()], "LeadCleanup223").is_empty());
    }

    #[test]
    fn remaining_cleanup_tasks_reports_every_prefixed_name_including_current() {
        let names = vec![
            "LeadCleanup216".to_owned(),
            "LeadCleanup223".to_owned(),
            "SummriseRepair".to_owned(),
            "OtherLeadCleanup".to_owned(),
        ];
        assert_eq!(
            remaining_cleanup_tasks(&names),
            vec!["LeadCleanup216".to_owned(), "LeadCleanup223".to_owned()]
        );
        assert!(remaining_cleanup_tasks(&[]).is_empty());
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
            task_name: "LeadCleanup223".into(),
        });
        assert_eq!(exit, 4);
        assert_eq!(document["error"]["code"], json!("unsupported_platform"));
    }
}
