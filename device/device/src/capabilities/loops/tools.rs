//! The loops capability's tool dispatch: `loops.start`, `loops.status`, `loops.stop` and
//! `loops.list`.
//!
//! `loops.start` does every check it can synchronously (record present/active/repro, loop
//! parameter bounds, idempotency key, every action's whitelist/permission/approval-policy/schema
//! and `workspace_root` containment through the driver) before it returns; only then does the
//! background worker run. A key replay returns the loop it already created and never starts a
//! second worker. `dry_run` returns the parsed actions and planned call count without registering
//! or running anything.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::loops::{
    DURATION_DEFAULT_MS, DURATION_MAX_MS, DURATION_MIN_MS, INTERVAL_MAX_MS, ITERATIONS_DEFAULT,
    ITERATIONS_MAX, ITERATIONS_MIN, KEY_MAX_CHARS, LIST_DEFAULT, LIST_MAX, WAIT_MAX_MS,
};

use super::store::{StartError, StartRequest};
use super::worker::{run_loop, WorkerJob};
use super::{actions_hash, LoopDriver};
use crate::capabilities::Ctx;
use crate::mcp::{parse, ToolError};

/// `loops.status`/`loops.stop` named a loop that is not in the retained window.
#[derive(Clone, Debug)]
pub struct LoopNotFound;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    summrise_core::capabilities::loops::CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    summrise_core::capabilities::loops::CAPABILITY
        .tools
        .iter()
        .map(|tool| tool.name)
}

/// Run one declared loop tool.
pub async fn call(
    tool: &str,
    arguments: Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    match tool {
        "loops.start" => start(&arguments, ctx).await,
        "loops.status" => status(&arguments, ctx).await,
        "loops.stop" => stop(&arguments, ctx),
        "loops.list" => list(&arguments, ctx),
        other => Err(ToolError::Internal(format!(
            "{other}: the loops capability does not declare this tool"
        ))),
    }
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    record_id: String,
    iterations: Option<u64>,
    interval_ms: Option<u64>,
    stop_on_failure: Option<bool>,
    max_duration_ms: Option<u64>,
    dry_run: Option<bool>,
    key: Option<String>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    loop_id: String,
    wait_ms: Option<u64>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopArgs {
    loop_id: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    limit: Option<u64>,
}

// ---------------------------------------------------------------------------------------------
// Closed refusals
// ---------------------------------------------------------------------------------------------

fn declined(code: &'static str, tool: &str, message: String, data: Value) -> ToolError {
    ToolError::Declined {
        kind: code,
        message: format!("{tool}: {code}: {message}"),
        data: Some(data),
    }
}

fn loop_limit(
    tool: &str,
    field: &str,
    message: impl Into<String>,
    value: Option<Value>,
    max: Option<Value>,
    next: &str,
) -> ToolError {
    let message = message.into();
    let mut data = json!({
        "code": "loop_limit",
        "field": field,
        "message": message,
        "next": next,
    });
    if let Some(value) = value {
        data["value"] = value;
    }
    if let Some(max) = max {
        data["max"] = max;
    }
    ToolError::Declined {
        kind: "loop_limit",
        message: format!("{tool}: loop_limit: {field}: {message}; next: {next}"),
        data: Some(data),
    }
}

fn not_found(tool: &str, loop_id: &str) -> ToolError {
    declined(
        "loop_not_found",
        tool,
        format!("no loop named {loop_id} is in the retained window"),
        json!({
            "code": "loop_not_found",
            "loop_id": loop_id,
            "next": "use loops.list to see the retained loops",
        }),
    )
}

fn not_ready(tool: &str, record_id: &str, message: String, reason: &str) -> ToolError {
    declined(
        "loop_not_ready",
        tool,
        message.clone(),
        json!({
            "code": "loop_not_ready",
            "record_id": record_id,
            "reason": reason,
            "message": message,
            "next": "make the record active and give it repro.actions with records.save/records.update, then start the loop again",
        }),
    )
}

fn bounded(
    tool: &str,
    field: &str,
    value: Option<u64>,
    min: u64,
    max: u64,
    default: u64,
) -> Result<u64, ToolError> {
    let value = value.unwrap_or(default);
    if value < min || value > max {
        return Err(loop_limit(
            tool,
            field,
            format!("must be {min}..={max}, got {value}"),
            Some(json!(value)),
            Some(json!(max)),
            "adjust the loop parameter into the stated range and retry",
        ));
    }
    Ok(value)
}

// ---------------------------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------------------------

async fn start(arguments: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<String, ToolError> {
    let tool = "loops.start";
    let parsed: StartArgs = parse(arguments.clone(), tool)?;
    let iterations = bounded(
        tool,
        "iterations",
        parsed.iterations,
        ITERATIONS_MIN,
        ITERATIONS_MAX,
        ITERATIONS_DEFAULT,
    )?;
    let interval_ms = bounded(
        tool,
        "interval_ms",
        parsed.interval_ms,
        0,
        INTERVAL_MAX_MS,
        0,
    )?;
    let max_duration_ms = bounded(
        tool,
        "max_duration_ms",
        parsed.max_duration_ms,
        DURATION_MIN_MS,
        DURATION_MAX_MS,
        DURATION_DEFAULT_MS,
    )?;
    let stop_on_failure = parsed.stop_on_failure.unwrap_or(true);
    let dry_run = parsed.dry_run.unwrap_or(false);
    let key = match parsed.key {
        Some(key) => {
            let trimmed = key.trim();
            if trimmed.is_empty() || trimmed.chars().count() > KEY_MAX_CHARS {
                return Err(declined(
                    "record_invalid",
                    tool,
                    format!("key must be 1..={KEY_MAX_CHARS} characters"),
                    json!({
                        "code": "record_invalid",
                        "field": "key",
                        "max": KEY_MAX_CHARS,
                        "next": "use a 1..=200 character idempotency key or omit it",
                    }),
                ));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let Some(driver) = ctx.loop_driver else {
        return Err(ToolError::Internal(format!(
            "{tool}: no loop runner is attached to this call"
        )));
    };

    let now = crate::http::now_ms();
    let record = match ctx.records.get(&parsed.record_id, false, now) {
        Ok(record) => record,
        Err(crate::capabilities::records::RecordsError::NotFound { .. }) => {
            return Err(not_ready(
                tool,
                &parsed.record_id,
                format!(
                    "no operation record named {} exists on this machine",
                    parsed.record_id
                ),
                "record_not_found",
            ))
        }
        Err(error) => {
            return Err(declined(
                error.code(),
                tool,
                error.to_string(),
                error.data(),
            ))
        }
    };
    if record.deleted {
        return Err(not_ready(
            tool,
            &record.id,
            format!(
                "record {} is in the recycle bin; restore it before running its repro",
                record.id
            ),
            "record_deleted",
        ));
    }
    let Some(repro) = record.repro.clone() else {
        return Err(not_ready(
            tool,
            &record.id,
            format!(
                "record {} has no repro.actions; add them with records.update before starting a loop",
                record.id
            ),
            "no_repro",
        ));
    };

    // Synchronous preflight of every action before anything is registered or run. A tool outside
    // the whitelist, outside the credential/profile, or one that would need an approval prompt is
    // refused here and never executes.
    for (index, action) in repro.actions.iter().enumerate() {
        if let Err(refusal) = driver.preflight(index, action, &repro.workspace_root) {
            let mut data = refusal.data.clone();
            if let Value::Object(map) = &mut data {
                map.insert("action_index".to_owned(), json!(index));
                map.insert("record_id".to_owned(), json!(record.id));
            }
            let message = format!(
                "{tool}: {}: action {index} ({}): {}",
                refusal.code, action.tool, refusal.message
            );
            return Err(ToolError::Declined {
                kind: refusal.code,
                message,
                data: Some(data),
            });
        }
    }

    let hash = actions_hash(&repro.actions);
    let started_by = ctx.holder.identity();
    let task_id = ctx.task.map(|id| id.as_str().to_owned());

    if dry_run {
        let loop_id = ctx.loops.preview_id();
        let estimated_calls = iterations.saturating_mul(repro.actions.len() as u64);
        return Ok(json!({
            "loop_id": loop_id,
            "state": "dry_run",
            "dry_run": true,
            "record_id": record.id,
            "record_title": record.title,
            "record_revision": record.revision,
            "iterations": iterations,
            "interval_ms": interval_ms,
            "stop_on_failure": stop_on_failure,
            "max_duration_ms": max_duration_ms,
            "actions_count": repro.actions.len(),
            "estimated_calls": estimated_calls,
            "actions_hash": hash,
            "actions": repro.actions,
            "started_by": started_by,
            "task_id": task_id,
            "next": {
                "hint": "Nothing ran. Call loops.start again with dry_run:false (or omit it) to run the actions."
            }
        })
        .to_string());
    }

    let signature = format!(
        "{}|{}|{}|{}|{}|{}",
        record.id, iterations, interval_ms, stop_on_failure, max_duration_ms, dry_run
    );
    let key_hash = key
        .as_deref()
        .map(|key| crate::capabilities::records::sha256_hex(key.as_bytes()));
    let request = StartRequest {
        record_id: record.id.clone(),
        record_revision: record.revision,
        record_title: record.title.clone(),
        actions_hash: hash.clone(),
        actions_count: repro.actions.len() as u64,
        iterations,
        interval_ms,
        stop_on_failure,
        max_duration_ms,
        started_at_ms: now,
        started_by: started_by.clone(),
        task_id: task_id.clone(),
        key: key.clone(),
        key_hash,
        signature,
    };
    match ctx.loops.start(request) {
        Ok(outcome) => {
            if !outcome.fresh {
                let mut value = outcome.report.status_json();
                value["replayed"] = json!(true);
                value["next"] = json!({
                    "hint": "The same key already named this loop; no second loop was started. Read it with loops.status or stop it with loops.stop.",
                    "status": { "tool": "loops.status", "arguments": { "loop_id": outcome.report.loop_id } }
                });
                return Ok(value.to_string());
            }
            let report = outcome.report.clone();
            let Some(stop) = outcome.stop else {
                return Err(ToolError::Internal(format!(
                    "{tool}: a fresh loop must carry a stop flag"
                )));
            };
            let job = WorkerJob {
                loop_id: report.loop_id.clone(),
                actions: repro.actions.clone(),
                workspace_root: repro.workspace_root.clone(),
                iterations,
                interval_ms,
                stop_on_failure,
                max_duration_ms,
                started_at_ms: report.started_at_ms,
                task_id: task_id.clone(),
                stop,
            };
            let loops = Arc::clone(ctx.loops);
            let driver: Arc<dyn LoopDriver> = Arc::clone(driver);
            tokio::spawn(run_loop(loops, driver, job));
            let _ = record;
            Ok(json!({
                "loop_id": report.loop_id,
                "state": "running",
                "record_id": report.record_id,
                "record_title": report.record_title,
                "record_revision": report.record_revision,
                "iterations": iterations,
                "interval_ms": interval_ms,
                "stop_on_failure": stop_on_failure,
                "max_duration_ms": max_duration_ms,
                "actions_count": report.actions_count,
                "actions_hash": hash,
                "started_at_ms": report.started_at_ms,
                "started_by": started_by,
                "task_id": task_id,
                "next": {
                    "status": { "tool": "loops.status", "arguments": { "loop_id": report.loop_id, "wait_ms": 1000 } },
                    "stop": { "tool": "loops.stop", "arguments": { "loop_id": report.loop_id } },
                    "hint": "The loop is a device job and keeps running after task.end. Poll loops.status (wait_ms up to 30000) or stop it with loops.stop; a restart marks it interrupted and never resumes it."
                }
            })
            .to_string())
        }
        Err(StartError::AlreadyRunning { loop_id }) => Err(declined(
            "loop_limit",
            tool,
            format!(
                "another loop is already running on this device ({loop_id}); one loop runs per device at a time"
            ),
            json!({
                "code": "loop_limit",
                "reason": "active_loop",
                "active_loop_id": loop_id,
                "next": "wait for the running loop to finish, or stop it with loops.stop, then start again",
            }),
        )),
        Err(StartError::KeyConflict { key }) => Err(declined(
            "record_key_conflict",
            tool,
            format!(
                "idempotency key {key} was already used with different start parameters"
            ),
            json!({
                "code": "record_key_conflict",
                "key": key,
                "next": "use a new key or resend the identical start parameters",
            }),
        )),
    }
}

async fn status(arguments: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<String, ToolError> {
    let tool = "loops.status";
    let parsed: StatusArgs = parse(arguments.clone(), tool)?;
    let wait_ms = bounded(tool, "wait_ms", parsed.wait_ms, 0, WAIT_MAX_MS, 0)?;
    let report = ctx
        .loops
        .wait(&parsed.loop_id, wait_ms)
        .await
        .map_err(|LoopNotFound| not_found(tool, &parsed.loop_id))?;
    Ok(report.status_json().to_string())
}

fn stop(arguments: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<String, ToolError> {
    let tool = "loops.stop";
    let parsed: StopArgs = parse(arguments.clone(), tool)?;
    let (report, requested) = ctx
        .loops
        .request_stop(&parsed.loop_id)
        .map_err(|LoopNotFound| not_found(tool, &parsed.loop_id))?;
    let next = if requested {
        json!({
            "hint": "The stop was requested; the current action finishes and no further iteration starts. Poll loops.status until the state is stopped.",
            "status": { "tool": "loops.status", "arguments": { "loop_id": parsed.loop_id } }
        })
    } else {
        json!({
            "hint": "The loop is already in a terminal state; loops.stop is idempotent and left it unchanged."
        })
    };
    Ok(json!({
        "loop_id": report.loop_id,
        "state": report.state,
        "stop_requested": requested,
        "already_terminal": report.state != "running",
        "completed_iterations": report.completed_iterations,
        "failures": report.failures,
        "next": next,
    })
    .to_string())
}

fn list(arguments: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<String, ToolError> {
    let tool = "loops.list";
    let parsed: ListArgs = parse(arguments.clone(), tool)?;
    let limit = match parsed.limit {
        None => LIST_DEFAULT,
        Some(limit) if (1..=LIST_MAX as u64).contains(&limit) => limit as usize,
        Some(limit) => {
            return Err(loop_limit(
                tool,
                "limit",
                format!("must be 1..={LIST_MAX}, got {limit}"),
                Some(json!(limit)),
                Some(json!(LIST_MAX)),
                "use a limit of 1..=50",
            ))
        }
    };
    let reports: Vec<Value> = ctx
        .loops
        .list(limit)
        .iter()
        .map(|report| report.summary_json())
        .collect();
    let count = reports.len();
    Ok(json!({
        "loops": reports,
        "count": count,
        "limit": limit,
        "next": {
            "hint": "loops.list shows the newest loops first; loops.status returns the full iteration log for one loop."
        }
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_names_exactly_the_registrys_loop_tools() {
        let declared: Vec<&str> = summrise_core::capabilities::loops::CAPABILITY
            .tools
            .iter()
            .map(|tool| tool.name)
            .collect();
        assert_eq!(names().collect::<Vec<_>>(), declared);
        for tool in &declared {
            assert!(owns(tool), "{tool}: the router runs every declared tool");
        }
        assert!(!owns("loops"));
        assert!(!owns("records.save"));
    }

    #[test]
    fn bounds_refuse_with_loop_limit() {
        let error = bounded("loops.start", "iterations", Some(0), 1, 1000, 1).unwrap_err();
        match error {
            ToolError::Declined { kind, data, .. } => {
                assert_eq!(kind, "loop_limit");
                assert_eq!(data.unwrap()["code"], "loop_limit");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(
            bounded("loops.start", "iterations", None, 1, 1000, 7).unwrap(),
            7
        );
    }
}
