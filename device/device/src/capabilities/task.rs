//! `task`: the Task API's implementation over the device's task store (in [`crate::txns`]).
//!
//! The capability is thin: parse and validate the arguments (text bounds are argument errors,
//! JSON-RPC `-32602`), call the one registry operation that owns the state machine, and answer
//! its JSON view. Ownership, closed codes and retention are the registry's; the audit pair, call
//! events and `task.*` journal events are the MCP call path's.

use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::task::CAPABILITY;
use summrise_core::task::{
    parse_plan_input, validate_key, validate_reason, validate_title, TaskId, TaskOrigin, TaskState,
    TaskTextError, TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS, TASK_LIST_MAX_LIMIT,
};

use crate::capabilities::Ctx;
use crate::mcp::{parse, ToolError, TASK_TITLE_INVALID_HINT};
use crate::txns::TaskError;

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginArgs {
    /// `title` is required, but parsed as an untyped value so a missing, null or non-string title
    /// answers the stable `task_title_invalid` argument refusal instead of a generic schema one.
    title: Option<Value>,
    plan: Option<Value>,
    key: Option<String>,
    idle_timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    task_id: String,
    title: Option<String>,
    plan: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndArgs {
    task_id: String,
    /// Required (`"completed"` or `"aborted"`); optional at parse time so a missing outcome
    /// answers a named `-32602` argument error rather than a serde shape message.
    outcome: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    task_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    limit: Option<u64>,
}

/// Run one declared Task API tool.
pub async fn call(
    tool: &str,
    arguments: Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let now = crate::http::now_ms();
    match tool {
        "task.begin" => {
            let arguments: BeginArgs = parse(arguments, tool)?;
            let raw_title = match arguments.title {
                None | Some(Value::Null) => return Err(title_invalid(
                    tool,
                    "is required; pass one non-empty line of 1..=200 characters (plan is optional)",
                )),
                Some(Value::String(title)) => title,
                Some(_) => {
                    return Err(title_invalid(
                        tool,
                        "must be a string: one non-empty line of 1..=200 characters",
                    ))
                }
            };
            let title = validate_title(&raw_title)
                .map_err(|error| title_invalid(tool, &format!("{error}")))?;
            let plan = match &arguments.plan {
                Some(value) => {
                    parse_plan_input(value).map_err(|error| text_error(tool, "plan", error))?
                }
                None => None,
            };
            let key = match &arguments.key {
                Some(key) => {
                    Some(validate_key(key).map_err(|error| text_error(tool, "key", error))?)
                }
                None => None,
            };
            let idle_timeout_ms = match arguments.idle_timeout_ms {
                Some(ms) if (TASK_IDLE_MIN_MS as u64..=TASK_IDLE_MAX_MS as u64).contains(&ms) => {
                    Some(ms as i64)
                }
                Some(_) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: idle_timeout_ms must be between {TASK_IDLE_MIN_MS} and \
                         {TASK_IDLE_MAX_MS} milliseconds (5 minutes to 2 hours)"
                    )))
                }
                None => None,
            };
            let mut begin = ctx
                .txns
                .begin_task(
                    &ctx.holder,
                    &title,
                    plan,
                    key.as_deref(),
                    TaskOrigin::Api,
                    ctx.client,
                    idle_timeout_ms,
                    now,
                )
                .map_err(|error| task_error(tool, error))?;
            // R6: a `task.begin` key replay is a reconnect path too: the same holder naming its
            // detached running task attaches it and announces `task.attached`.
            if begin.task.ai_detached && begin.task.effective_holder() == &ctx.holder {
                if let Some(updated) = ctx.txns.mark_task_attached(&begin.task.id, now) {
                    let payload = updated.event_facts(Some(ctx.trace));
                    let _ = crate::mcp::publish_task_event(
                        ctx.bus,
                        "task.attached",
                        ctx.subject,
                        Some(ctx.trace),
                        payload,
                    );
                    begin.task = updated;
                }
            }
            for evicted in &begin.evicted {
                publish_expired(ctx, evicted, crate::txns::TASK_CAPACITY_REASON, now).await;
            }
            if begin.created {
                // D11: `txn` is internal; task events consumed by the page carry `task_id` only.
                let payload = begin.task.event_facts(Some(ctx.trace));
                let _ = crate::mcp::publish_task_event(
                    ctx.bus,
                    "task.started",
                    ctx.subject,
                    Some(ctx.trace),
                    payload,
                );
            }
            Ok(begin.task.begin_json().to_string())
        }
        "task.update" => {
            let arguments: UpdateArgs = parse(arguments, tool)?;
            let id = task_id(tool, &arguments.task_id)?;
            if arguments.title.is_none() && arguments.plan.is_none() {
                return Err(ToolError::Arguments(format!(
                    "{tool}: give at least one of title and plan to update"
                )));
            }
            let title = match &arguments.title {
                Some(title) => {
                    Some(validate_title(title).map_err(|error| text_error(tool, "title", error))?)
                }
                None => None,
            };
            let plan = match &arguments.plan {
                Some(value) => {
                    Some(parse_plan_input(value).map_err(|error| text_error(tool, "plan", error))?)
                }
                None => None,
            };
            let task = ctx
                .txns
                .update_task(&id, &ctx.holder, title.as_deref(), plan, now)
                .map_err(|error| task_error(tool, error))?;
            let _ = crate::mcp::publish_task_event(
                ctx.bus,
                "task.updated",
                ctx.subject,
                Some(ctx.trace),
                task.event_facts(Some(ctx.trace)),
            );
            Ok(task.update_json().to_string())
        }
        "task.end" => {
            let arguments: EndArgs = parse(arguments, tool)?;
            let id = task_id(tool, &arguments.task_id)?;
            let Some(outcome) = arguments.outcome.as_deref() else {
                return Err(ToolError::Arguments(format!(
                    "{tool}: outcome is required: \"completed\" or \"aborted\""
                )));
            };
            let state = match outcome {
                "completed" => TaskState::Completed,
                "aborted" => TaskState::Aborted,
                // Never echo the value: `outcome` is an unbounded client string.
                _ => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: outcome must be \"completed\" or \"aborted\""
                    )))
                }
            };
            let reason = match &arguments.reason {
                Some(reason) => Some(
                    validate_reason(reason).map_err(|error| text_error(tool, "reason", error))?,
                ),
                None => None,
            };
            let task = ctx
                .txns
                .end_task(&id, &ctx.holder, state, reason.as_deref(), now)
                .map_err(|error| task_error(tool, error))?;
            let _ = crate::mcp::publish_task_event(
                ctx.bus,
                "task.ended",
                ctx.subject,
                Some(ctx.trace),
                task.ended_event(reason.as_deref(), Some(ctx.trace)),
            );
            Ok(task.receipt_json().to_string())
        }
        "task.status" => {
            let arguments: StatusArgs = parse(arguments, tool)?;
            let id = task_id(tool, &arguments.task_id)?;
            // Reconnect (D10): the same holder reading its detached task clears `ai_detached` and
            // publishes `task.attached` before the status view is built, so the answer already
            // shows the task attached and resumable. A foreign holder's read never clears it.
            if let Some(task) = ctx.txns.task(&id) {
                if task.ai_detached && task.effective_holder() == &ctx.holder {
                    if let Some(updated) = ctx.txns.mark_task_attached(&id, now) {
                        let _ = crate::mcp::publish_task_event(
                            ctx.bus,
                            "task.attached",
                            ctx.subject,
                            Some(ctx.trace),
                            updated.event_facts(Some(ctx.trace)),
                        );
                    }
                }
            }
            let task = ctx
                .txns
                .status_task(&id, &ctx.holder, now)
                .map_err(|error| task_error(tool, error))?;
            Ok(task.status_json().to_string())
        }
        "task.list" => {
            let arguments: ListArgs = parse(arguments, tool)?;
            let limit = match arguments.limit {
                Some(limit) if (1..=TASK_LIST_MAX_LIMIT as u64).contains(&limit) => {
                    Some(limit as usize)
                }
                Some(_) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: limit must be 1..={TASK_LIST_MAX_LIMIT}"
                    )))
                }
                None => None,
            };
            let mut listed = ctx.txns.list_tasks(&ctx.holder, limit);
            // R6: listing the holder's own tasks is a resume signal like task.status: a detached
            // running task owned by the caller is attached and announces `task.attached`.
            for task in listed.iter_mut() {
                if task.ai_detached && task.effective_holder() == &ctx.holder {
                    if let Some(updated) = ctx.txns.mark_task_attached(&task.id, now) {
                        let payload = updated.event_facts(Some(ctx.trace));
                        let _ = crate::mcp::publish_task_event(
                            ctx.bus,
                            "task.attached",
                            ctx.subject,
                            Some(ctx.trace),
                            payload,
                        );
                        *task = updated;
                    }
                }
            }
            let tasks: Vec<Value> = listed.iter().map(|task| task.summary_json()).collect();
            Ok(json!({ "tasks": tasks }).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the task capability does not declare this tool"
        ))),
    }
}

/// Audit and publish one task the device expired (idle reaper or capacity pressure): the synthetic
/// `task.expired` audit pair and the `task.expired` journal event share one trace.
async fn publish_expired(ctx: &Ctx<'_>, task: &crate::txns::Task, reason: &str, at_ms: i64) {
    let trace = crate::mcp::record_task_expiry(ctx.audit, task, reason, at_ms).await;
    // The evicted task's expiry event carries no caller subject: it is attributed by task_id and
    // the task's own holder/client facts, never by the new begin caller's door.
    let _ = crate::mcp::publish_task_event(
        ctx.bus,
        "task.expired",
        None,
        Some(&trace),
        task.ended_event(Some(reason), Some(&trace)),
    );
}

/// A malformed task id is not a task the device knows: answer the closed `task_unknown` refusal
/// at the tool level, never echo the value back in a sentence.
fn task_id(tool: &str, text: &str) -> Result<TaskId, ToolError> {
    TaskId::parse(text).ok_or_else(|| ToolError::Declined {
        kind: "task_unknown",
        message: format!(
            "{tool}: task_unknown: the task_id is not a task id this device mints \
                 (task-<device16>-<boot>-<seq>)"
        ),
        data: Some(json!({ "code": "task_unknown" })),
    })
}

/// Task text that failed its bounds is an argument error: the JSON-RPC layer answers `-32602`
/// naming the field, and the value is never echoed.
fn text_error(tool: &str, field: &str, error: TaskTextError) -> ToolError {
    ToolError::Arguments(format!("{tool}: {field} {error}"))
}

/// A bad or missing `task.begin.title`: `-32602` with the stable `task_title_invalid` code in
/// `error.data` (and the field named in the message, never the value).
fn title_invalid(tool: &str, detail: &str) -> ToolError {
    ToolError::ArgumentsNamed {
        message: format!("{tool}: task_title_invalid: title {detail}"),
        data: json!({
            "code": "task_title_invalid",
            "field": "title",
            "hint": TASK_TITLE_INVALID_HINT,
        }),
    }
}

/// Map a store refusal to the tool-level closed error: text errors are argument errors, every
/// state/ownership refusal is `isError` + `structuredContent { code, ... }`.
fn task_error(tool: &str, error: TaskError) -> ToolError {
    match error {
        TaskError::Text(error) => ToolError::Arguments(format!("{tool}: {error}")),
        other => ToolError::Declined {
            kind: other.code(),
            message: other.message(tool),
            data: Some(other.data()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_names_exactly_the_registrys_task_tools() {
        let declared: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        assert_eq!(names().collect::<Vec<_>>(), declared);
        for tool in &declared {
            assert!(owns(tool), "{tool}: the router runs every declared tool");
        }
        assert!(!owns("task"));
        assert!(!owns("txn.begin"));
    }
}
