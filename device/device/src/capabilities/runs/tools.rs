//! The device side of the runs capability's declaration: the MCP tools that own, name and call
//! the registry, and the argument shapes they accept.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::mcp::{parse, ToolError};
use crate::runs_live::RunState;
use summrise_core::capabilities::runs::CAPABILITY;

use super::types::{ExecOutcome, ExecRequest, ExecResult};
use super::{Runs, RunsError, DEFAULT_LIST_LIMIT};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the run history.
#[cfg(test)]
pub async fn call(
    runs: &Arc<Runs>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    call_with_control(runs, tool, arguments, None).await
}

/// [`call`] with a target-side deadline/cancel control for a forwarded call (O10); a local door
/// passes `None`. Only `runs.exec` consults it, and only for synchronous (`wait: true`) runs.
#[cfg(test)]
pub async fn call_with_control(
    runs: &Arc<Runs>,
    tool: &str,
    arguments: Map<String, Value>,
    control: Option<&crate::remote::CallControl>,
) -> Result<String, ToolError> {
    call_with(runs, tool, arguments, control, None).await
}

/// The task facts needed to attribute an accepted run's session to its task before the call
/// finishes.
pub(crate) struct RunAttribution<'a> {
    pub(crate) task: summrise_core::TaskId,
    pub(crate) holder: summrise_core::Holder,
    pub(crate) trace: String,
    pub(crate) subject: Option<Value>,
    pub(crate) txns: &'a crate::txns::TxnRegistry,
    pub(crate) bus: Option<&'a summrise_bus::Bus>,
}

/// Run one of the capability's tools for a migrated MCP call: the same dispatch as
/// `call_with_control`, plus early attribution of an accepted `runs.exec` run to the call's
/// task. The run session and its task event then exist while the command is still running, so the
/// desktop Run window follows the live output and the finished call never needs to re-attribute.
pub async fn call_for_ctx(
    ctx: &crate::capabilities::Ctx<'_>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    let runs = ctx.runs;
    let attribution = match (tool, ctx.task) {
        ("runs.exec", Some(task)) => Some(RunAttribution {
            task: task.clone(),
            holder: ctx.holder.clone(),
            trace: ctx.trace.to_owned(),
            subject: ctx.subject.cloned(),
            txns: ctx.txns,
            bus: ctx.bus,
        }),
        _ => None,
    };
    call_with(runs, tool, arguments, ctx.control, attribution).await
}

async fn call_with(
    runs: &Arc<Runs>,
    tool: &str,
    arguments: Map<String, Value>,
    control: Option<&crate::remote::CallControl>,
    attribution: Option<RunAttribution<'_>>,
) -> Result<String, ToolError> {
    match tool {
        "runs.exec" => {
            let arguments: RunsExecArgs = parse(arguments, tool)?;
            // The run is a blocking wait for a child process; it belongs on the blocking pool, not
            // on a reactor worker that other MCP calls share. A synchronous call carries the
            // target deadline/cancel control; an async (`wait: false`) run is detached from the
            // caller and continues after a disconnect.
            let wait = arguments.wait.unwrap_or(true);
            let control = if wait { control.cloned() } else { None };
            let code_reason = control.clone();
            let runs = Arc::clone(runs);
            let request = ExecRequest {
                command: arguments.command,
                args: arguments.args,
                cwd: arguments.cwd,
                timeout_ms: arguments.timeout_ms,
                env: arguments.env,
                shell: arguments.shell,
                idempotency_key: arguments.idempotency_key,
                wait: arguments.wait,
            };
            let outcome = if let Some(attribution) = attribution {
                // Learn the accepted id on the async side while the blocking pool waits for the
                // child: the run's task session then exists (and its live output reaches the
                // desktop Run window) before the command finishes.
                let (accept_tx, accept_rx) = tokio::sync::oneshot::channel::<String>();
                let mut handle = tokio::task::spawn_blocking(move || {
                    runs.exec_with_key_cancellable_notified(request, control, move |id| {
                        let _ = accept_tx.send(id.to_owned());
                    })
                });
                tokio::select! {
                    result = &mut handle => result,
                    id = accept_rx => {
                        if let Ok(id) = id {
                            attach_run_session(&attribution, &id);
                        }
                        handle.await
                    }
                }
            } else {
                tokio::task::spawn_blocking(move || runs.exec_with_key_cancellable(request, control))
                    .await
            }
                .map_err(|error| {
                    ToolError::Internal(format!("{tool}: the run task failed: {error}"))
                })?
                .map_err(|error| match error {
                    // Both idempotency refusals are typed so a client can tell a lost-response
                    // retry from a genuine key misuse without parsing the sentence. They happen
                    // before the spawn, so neither leaves a run behind.
                    RunsError::IdempotencyConflict => ToolError::Declined {
                        kind: "idempotency_conflict",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    RunsError::InvalidIdempotencyKey => ToolError::Declined {
                        kind: "invalid_idempotency_key",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    // A private-ledger failure is its own closed refusal kind: it happened before
                    // any spawn, so there is no id to read back and retrying is unambiguous.
                    RunsError::DedupeUnavailable => ToolError::Declined {
                        kind: "dedupe_unavailable",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    // A run that could not get a worker is its own closed refusal kind: a client
                    // can retry it without parsing the sentence, and no id exists to read back.
                    RunsError::WorkerUnavailable => ToolError::Declined {
                        kind: "worker_unavailable",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    RunsError::Cancelled => {
                        let reason = code_reason
                            .as_ref()
                            .and_then(|control| control.reason())
                            .unwrap_or(crate::remote::CancelReason::CallerCancelled);
                        let code = reason.code();
                        ToolError::Declined {
                            kind: if code == "timeout" { "timeout" } else { "cancelled" },
                            message: format!(
                                "{tool}: the call was cancelled before the command started; no run was created ({})",
                                reason.cause()
                            ),
                            data: Some(json!({
                                "code": code,
                                "cause": reason.cause(),
                                "may_have_run": false,
                                "cancelled": true,
                            })),
                        }
                    }
                    other => ToolError::Declined {
                        kind: "run_not_started",
                        message: format!("{tool}: {other}"),
                        data: None,
                    },
                })?;
            match outcome {
                ExecOutcome::Completed(result) => {
                    // A run stopped by the caller's deadline/disconnect is a structured
                    // timeout/cancel, not a generic nonzero exit: the process group was killed and
                    // the structured facts name the run so the caller can read its history.
                    if result.cancelled {
                        let reason = code_reason
                            .as_ref()
                            .and_then(|control| control.reason())
                            .unwrap_or(crate::remote::CancelReason::Deadline);
                        let code = reason.code();
                        return Err(ToolError::Declined {
                            kind: if code == "timeout" { "timeout" } else { "cancelled" },
                            message: format!(
                                "{tool}: run {} was stopped ({}) and its process group was killed; the run may have produced side effects before it stopped",
                                result.id,
                                reason.cause()
                            ),
                            data: Some(json!({
                                "code": code,
                                "cause": reason.cause(),
                                "may_have_run": true,
                                "cancelled": true,
                                "process_group_killed": true,
                                "run_id": result.id,
                                "state": "cancelled",
                            })),
                        });
                    }
                    // **A RUN THAT DID NOT EXIT ZERO IS A FAILURE, EVEN WHEN THE TOOL RETURNED A
                    // VALUE.** The run happened (its history row is written), but the call's
                    // outcome is the process's, and the "failed" word the console draws comes
                    // from here.
                    if result.exit_code != Some(0) {
                        return Err(ToolError::ExecutedFailure {
                            message: format!("{tool}: {}", run_failure_sentence(&result)),
                            data: json!(result),
                        });
                    }
                    Ok(json!(result).to_string())
                }
                // An accepted run names the one run the executor just spawned. It carries no exit
                // code, duration or output of its own: the blocking worker has not observed them
                // yet, and inventing them would turn a live run into a fabricated result.
                ExecOutcome::Accepted { id } => Ok(json!({
                    "id": id,
                    "state": "accepted",
                    "accepted": true,
                })
                .to_string()),
                // A replay names the one run the executor already accepted. It carries no exit
                // code, duration or output of its own: none of those was observed by this call.
                ExecOutcome::Replayed { id, state } => Ok(json!({
                    "id": id,
                    "state": state.as_str(),
                    "replayed": true,
                })
                .to_string()),
            }
        }
        "runs.list" => {
            let arguments: RunsListArgs = parse(arguments, tool)?;
            let rows = runs
                .list(arguments.limit.unwrap_or(DEFAULT_LIST_LIMIT))
                .map_err(|error| refused(tool, error))?;
            Ok(json!(rows).to_string())
        }
        "runs.get" => {
            let arguments: RunsIdArgs = parse(arguments, tool)?;
            let row = runs
                .get(&arguments.id)
                .map_err(|error| refused(tool, error))?;
            Ok(json!(row).to_string())
        }
        "runs.status" => {
            let arguments: RunsStatusArgs = parse(arguments, tool)?;
            let requested_cursor = arguments.cursor.unwrap_or(0);
            let Some(page) = runs.status(&arguments.id, requested_cursor) else {
                // No live record: a device restart or another device is NOT a terminal outcome.
                return Err(ToolError::Declined {
                    kind: "no_such_run",
                    message: format!("{tool}: no run has that id"),
                    data: None,
                });
            };
            // Both refusals carry no output bytes and no exit code. `failed` is already a durable
            // outcome that `runs.get` reports; `unknown` must never be dressed up as success.
            match page.state {
                RunState::Failed(_) => {
                    return Err(ToolError::Declined {
                        kind: "run_failed",
                        message: format!("{tool}: the run failed"),
                        data: None,
                    });
                }
                RunState::Unknown => {
                    return Err(ToolError::Declined {
                        kind: "unknown_result",
                        message: format!("{tool}: the run's result is unknown"),
                        data: None,
                    });
                }
                _ => {}
            }
            let exit_code = match page.state {
                // Only an executor-confirmed code is a number. Timed-out, signalled, accepted and
                // running runs have no exit code to report, so the wire value is null.
                RunState::Succeeded(code) => json!(code),
                _ => Value::Null,
            };
            // Read-only provenance: this is a lookup of the device's OWN durable row, not a write,
            // a second root or an inference from a live state that has not been persisted.
            let history_recorded = runs.get(&arguments.id).is_ok();

            // CURSOR ECHO RULING (from the T1/T3 reviews): `page.cursor` is the REQUESTED cursor,
            // not the absolute offset of `output[0]`. On a pruned page the returned bytes begin at
            // the retained window's private base, so a client must resume and label them via
            // `pruned` + `next_cursor`; it must never compute `cursor + output.len()` as an absolute
            // position. Echoing the request verbatim and carrying the honest flags is the only
            // mapping that cannot turn lost bytes into a false empty/successful page.
            Ok(json!({
                "id": arguments.id,
                "state": page.state.as_str(),
                "exit_code": exit_code,
                "output": utf8_at_byte_boundary(&page.output),
                "cursor": requested_cursor,
                "next_cursor": page.next_cursor,
                "truncated": page.truncated,
                "pruned": page.pruned,
                "history_recorded": history_recorded,
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the runs capability does not declare this tool"
        ))),
    }
}

/// Attribute one newly accepted run to its task and publish the `task.session` open event.
///
/// Mirrors the finish-hook attribution (`mcp/finish.rs`): the finish hook sees the session
/// already attached and publishes nothing twice. A task that ended or changed holder between the
/// call's resolution and the accept attaches nothing; the finish hook gets the same chance later
/// and reports the refusal through the call's own answer, never through a fabricated session.
fn attach_run_session(attribution: &RunAttribution<'_>, run_id: &str) {
    let session_id = format!("run:{run_id}");
    let now = crate::http::now_ms();
    let already = attribution
        .txns
        .task(&attribution.task)
        .is_some_and(|task| task.sessions.contains_key(session_id.as_str()));
    let attached = attribution.txns.attach_session(
        &attribution.task,
        &summrise_core::SessionRef::new(session_id.as_str()),
        "run",
        "runs.exec",
        &attribution.holder,
        now,
    );
    if attached.is_ok() && !already {
        let _ = crate::mcp::publish_task_event(
            attribution.bus,
            "task.session",
            attribution.subject.as_ref(),
            Some(attribution.trace.as_str()),
            json!({
                "task_id": attribution.task.as_str(),
                "state": "open",
                "session_id": session_id,
                "kind": "run",
                "target": run_id,
                "tool": "runs.exec",
                "started_at_ms": now,
                "call": attribution.trace.as_str(),
            }),
        );
    }
}

pub(super) fn run_failure_sentence(run: &ExecResult) -> String {
    if run.timed_out {
        return format!("run {} timed out after {} ms", run.id, run.duration_ms);
    }
    match run.exit_code {
        Some(code) => format!("run {} exited {code} in {} ms", run.id, run.duration_ms),
        None => format!("run {} ended without an exit code", run.id),
    }
}

pub(super) fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// Render bounded capture bytes as text WITHOUT claiming they were clean UTF-8. A capture (or a
/// status page) can end in the middle of a multi-byte code point: that is a BYTE-BOUNDARY cut, and
/// the incomplete tail becomes exactly one U+FFFD at the boundary where the last valid UTF-8 unit
/// ends. Valid prefixes stay verbatim and every invalid sequence is replaced, so the wire value is
/// always valid UTF-8 while never pretending the original bytes decoded cleanly. `truncated` and
/// `pruned` remain the honest signals that bytes were cut.
pub(super) fn utf8_at_byte_boundary(bytes: &[u8]) -> String {
    let mut rendered = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                rendered.push_str(valid);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                rendered.push_str(
                    std::str::from_utf8(&rest[..valid]).expect("valid_up_to is a UTF-8 boundary"),
                );
                rendered.push('\u{fffd}');
                let invalid = error.error_len().unwrap_or(rest.len() - valid);
                rest = &rest[valid + invalid..];
            }
        }
    }
    rendered
}

/// The arguments `runs.exec` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunsExecArgs {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    shell: bool,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    wait: Option<bool>,
}

/// The arguments `runs.list` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunsListArgs {
    limit: Option<usize>,
}

/// The arguments `runs.get` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunsIdArgs {
    id: String,
}

/// The arguments `runs.status` takes. The cursor is the requested absolute byte offset; a value
/// behind the retained window is reported as `pruned`, never as an empty or successful page.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunsStatusArgs {
    id: String,
    #[serde(default)]
    cursor: Option<u64>,
}
