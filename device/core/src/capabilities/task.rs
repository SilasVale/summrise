//! `task`: the declaration. The implementation lives in `device/src/capabilities/task.rs`.
//!
//! The Task API is the one public entry of the final MCP contract: `task.begin` opens an AI
//! client's unit of work, `task.update` declares its title and plan, `task.end` closes it with
//! an outcome and reason, `task.status` reads it back and `task.list` recovers the holder's
//! tasks after a context loss. One task is one working transaction inside the device; the
//! `txn` envelope is internal and never appears in a task answer.
//!
//! `task.*` is exempt from the working-transaction gate (a task is how a client gets a working
//! context) but is not a control-plane bypass: a token's `tools` list still has to grant it.

use serde_json::{json, Value};

use crate::registry::{Capability, ToolDef};
use crate::task::{
    TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS, TASK_IDLE_TIMEOUT_MS, TASK_KEY_MAX_CHARS,
    TASK_LIST_MAX_LIMIT, TASK_PLAN_MAX_STEPS, TASK_REASON_MAX_CHARS, TASK_STEP_TITLE_MAX_CHARS,
    TASK_TITLE_MAX_CHARS,
};

/// The capability guide, rendered beside the tool list.
pub const GUIDE: &str = "The task capability is the AI client's unit of work. task.begin {title, plan?, key?} opens one with a one-line title (1..=200 characters), an optional ordered plan of 1..=12 steps (each a {title} object of 1..=80 characters; bare strings are accepted on input) and an optional idempotency key scoped to this holder: repeating begin with the same key and the same title/plan returns the same task (even after task.update changed it, and without re-binding a finished task). A begun task becomes this connection's current task, so following calls may omit the task id; task.begin takes no _meta.summrise.task. The begin badge may carry `related_records` (at most 3 summaries {id, title, tags, use_count, last_loop_state, updated_at_ms} of operation records that lexically match the task title and plan; omitted when none match); read them with records.get before starting. When the task finishes a non-trivial or repeatable procedure, automatically save an operation record before task.end with records.save or task.end's `record`, without asking the operator. task.update {task_id, title?, plan?} changes a running task you hold (at least one field; plan: [] clears the plan); task.end {task_id, outcome, reason?, record?} closes it as completed or aborted and answers the receipt; pass `record` (the records.save content fields: title, scenario, steps, verification?, notes?, tags?, repro?) to save the procedure in one call: it is validated first, saved under the reserved key task-end:<task_id> and linked to this task, then the task ends. An invalid record answers record_invalid and leaves the task running; a storage refusal (records_full, records_unwritable) never blocks ending and the receipt's `record` carries {saved:false, error:{code, message, next}}. The receipt adds `record` when a record was passed, `records: {for_task}` (active records linked to this task) and `record_hint` when a non-trivial task (a plan, or >= 3 calls/sessions, or duration >= 30 s) ends with no record. task.status {task_id} reads state, plan, current step, sessions and counters; task.list {limit?} lists your own tasks newest first. On the AI doors (`/mcp`, `/mcp/all`) any non-ambient call with no running task is refused `task_required` before any side effect: call task.begin first; those doors create no ad-hoc auto task. Ambient session-free reads need no task but still need the client identity headers, and every tools/call on an AI door must send X-Summrise-Client-Id and X-Summrise-Client-Name (missing identity is `client_identity_required`). Only the effective holder may act on a task (a paused task refuses AI changes with task_paused; a handed-over task refuses its former owner with task_handed_over); ended tasks stay readable by their holder while retained, then answer task_unknown.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "task",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "task.begin",
            destructive: false,
            description: "Use when you start a unit of work on the device: begin a task before any non-ambient call.\n\ntitle is required and is one line, 1..=200 characters (missing or invalid is -32602 task_title_invalid); plan is an optional ordered list of 1..=12 steps, each {title} (1..=80 characters, bare strings accepted); key is an optional idempotency key scoped to this holder — repeating begin with the same key and the same title/plan returns the same task (its current record, without re-binding a finished task). Answers the work badge {task_id, title, state, started_at_ms, plan, origin, client?, idle_timeout_ms, idle_expires_at_ms, next, related_records?} and makes a running task the connection's current task, so later calls may omit _meta.summrise.task. related_records (at most 3 summaries of matched operation records) is omitted when none match; read a record with records.get. task.begin takes no _meta.summrise.task.",
            schema: Some(begin_schema),
        },
        ToolDef {
            name: "task.update",
            destructive: false,
            description: "Use when a running task's title or plan changes: update it (title and/or plan, at least one).\n\n plan: [] clears the plan; current_step resets to null when its step is gone. Answers {task_id, state, title, plan, current_step}.",
            schema: Some(update_schema),
        },
        ToolDef {
            name: "task.end",
            destructive: false,
            description: "Use when the work is done or abandoned: end the task with the required outcome completed or aborted.\n\nAn optional reason (1..=200 characters). When the task finished a non-trivial or repeatable procedure, automatically include `record` (the records.save content fields: title, scenario, steps, verification?, notes?, tags?, repro?) to save it before ending, or call records.save first; do not ask the operator. Otherwise omit it. An invalid record answers record_invalid and the task is not ended; a storage refusal does not block ending and the receipt says saved:false with the error. Keeps its terminal sessions and runs, and refuses later calls with task_ended. Answers the receipt {task_id, state, started_at_ms, ended_at_ms, calls, failures, refusals, approvals, sessions, duration_ms, reason?, record?, records:{for_task}, record_hint?}.",
            schema: Some(end_schema),
        },
        ToolDef {
            name: "task.status",
            destructive: false,
            description: "Use when you need the state, plan, current step, sessions, counters or timing of one task, including after reconnect.\n\nRead it by task_id. Ended tasks stay readable while retained; an unknown or evicted id answers task_unknown.",
            schema: Some(status_schema),
        },
        ToolDef {
            name: "task.list",
            destructive: false,
            description: "Use when you need to recover your tasks after reconnect or context loss.\n\nList your own tasks newest first, at most limit (default 20, max 64): summaries {task_id, title, state, origin, paused, plan_steps, current_step, started_at_ms, ended_at_ms?, client?}.",
            schema: Some(list_schema),
        },
    ],
};

fn plan_schema(description: &str) -> Value {
    json!({
        "type": "array",
        "maxItems": TASK_PLAN_MAX_STEPS,
        "items": {
            "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "title": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": TASK_STEP_TITLE_MAX_CHARS
                        }
                    },
                    "required": ["title"],
                    "additionalProperties": false
                },
                {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": TASK_STEP_TITLE_MAX_CHARS
                }
            ]
        },
        "description": description
    })
}

fn begin_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": TASK_TITLE_MAX_CHARS,
                "description": "What this task is for: one line, 1..=200 characters, no control characters."
            },
            "plan": plan_schema("Optional ordered plan, 1..=12 steps of 1..=80 characters; {title} objects are canonical and bare strings are also accepted."),
            "key": {
                "type": "string",
                "minLength": 1,
                "maxLength": TASK_KEY_MAX_CHARS,
                "description": "Optional idempotency key scoped to this holder: the same key with the same title and plan returns the same task; a different title or plan answers task_key_conflict."
            },
            "idle_timeout_ms": {
                "type": "integer",
                "minimum": TASK_IDLE_MIN_MS,
                "maximum": TASK_IDLE_MAX_MS,
                "description": format!("Optional idle cleanup bound for this task in milliseconds, {TASK_IDLE_MIN_MS}..={TASK_IDLE_MAX_MS} (5 minutes to 2 hours; default {TASK_IDLE_TIMEOUT_MS} = 30 minutes). Only last-resort cleanup: paused and handed-over tasks never idle-expire.")
            }
        },
        "required": ["title"],
        "additionalProperties": false
    })
}

fn update_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task_id": {
                "type": "string",
                "description": "The task id task.begin answered."
            },
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": TASK_TITLE_MAX_CHARS,
                "description": "New title: one line, 1..=200 characters."
            },
            "plan": plan_schema("New plan in order, 1..=12 steps of 1..=80 characters; [] clears the plan. Give at least one of title and plan.")
        },
        "required": ["task_id"],
        "additionalProperties": false
    })
}

fn end_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task_id": {
                "type": "string",
                "description": "The task id task.begin answered."
            },
            "outcome": {
                "type": "string",
                "enum": ["completed", "aborted"],
                "description": "completed: the work was done. aborted: the attempt did not achieve its purpose (reverts nothing)."
            },
            "reason": {
                "type": "string",
                "minLength": 1,
                "maxLength": TASK_REASON_MAX_CHARS,
                "description": "Optional why: one line, at most 200 characters."
            },
            "record": {
                "type": "object",
                "description": "Optional operation record for a repeatable procedure: the records.save content fields (title, scenario, steps and optional verification, notes, tags, repro). Validated before the task ends and saved under the reserved key task-end:<task_id>; `key` is accepted and ignored. A missing record never blocks ending.",
                "properties": super::records::record_content_schema(true)["properties"].clone(),
                "required": ["title", "scenario", "steps"],
                "additionalProperties": false
            }
        },
        "required": ["task_id", "outcome"],
        "additionalProperties": false
    })
}

fn status_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task_id": {
                "type": "string",
                "description": "The task id task.begin answered."
            }
        },
        "required": ["task_id"],
        "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": TASK_LIST_MAX_LIMIT,
                "description": "How many tasks to return, newest first (default 20, max 64)."
            }
        },
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{txn_policy, TxnPolicy};

    #[test]
    fn the_five_task_tools_are_declared_exempt_non_destructive_and_out_of_the_control_plane() {
        let names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            [
                "task.begin",
                "task.update",
                "task.end",
                "task.status",
                "task.list"
            ]
        );
        for tool in CAPABILITY.tools {
            assert_eq!(
                txn_policy(tool.name),
                Some(TxnPolicy::ExemptRead),
                "{} opens or reads a task, so it needs no working transaction",
                tool.name
            );
            assert!(
                !tool.destructive,
                "{} does not change the machine",
                tool.name
            );
            assert!(
                !crate::registry::control_plane(tool.name),
                "{} is exempt from the gate but still subject to a token's tools list",
                tool.name
            );
        }
    }

    #[test]
    fn schemas_are_closed_and_carry_the_bounds() {
        let begin = begin_schema();
        assert_eq!(begin["required"], json!(["title"]));
        assert_eq!(begin["additionalProperties"], json!(false));
        assert_eq!(
            begin["properties"]["title"]["maxLength"],
            json!(TASK_TITLE_MAX_CHARS)
        );
        assert_eq!(
            begin["properties"]["key"]["maxLength"],
            json!(TASK_KEY_MAX_CHARS)
        );
        assert_eq!(
            begin["properties"]["idle_timeout_ms"]["minimum"],
            json!(TASK_IDLE_MIN_MS)
        );
        assert_eq!(
            begin["properties"]["idle_timeout_ms"]["maximum"],
            json!(TASK_IDLE_MAX_MS)
        );
        let plan_items = &begin["properties"]["plan"]["items"]["oneOf"];
        assert_eq!(
            plan_items[0]["properties"]["title"]["maxLength"],
            json!(TASK_STEP_TITLE_MAX_CHARS)
        );
        assert_eq!(plan_items[0]["additionalProperties"], json!(false));
        // The documented bare-string step form is in the schema too, not only in the parser.
        assert_eq!(plan_items[1]["type"], json!("string"));
        assert_eq!(plan_items[1]["maxLength"], json!(TASK_STEP_TITLE_MAX_CHARS));
        assert_eq!(
            begin["properties"]["plan"]["maxItems"],
            json!(TASK_PLAN_MAX_STEPS)
        );
        assert!(
            begin["properties"].get("device").is_none(),
            "device is a /mcp/all gateway argument, not a base task.begin field"
        );

        let update = update_schema();
        assert_eq!(update["required"], json!(["task_id"]));
        assert_eq!(update["additionalProperties"], json!(false));
        assert!(update["properties"]["title"].is_object());
        assert!(update["properties"]["plan"].is_object());

        let end = end_schema();
        assert_eq!(end["required"], json!(["task_id", "outcome"]));
        assert_eq!(
            end["properties"]["outcome"]["enum"],
            json!(["completed", "aborted"])
        );
        assert_eq!(
            end["properties"]["reason"]["maxLength"],
            json!(TASK_REASON_MAX_CHARS)
        );
        assert_eq!(end["additionalProperties"], json!(false));
        // task.end carries an optional operation record: the records.save content fields, with
        // the same bounds (a task end that passes a valid record saves it in one call).
        let record = &end["properties"]["record"];
        assert_eq!(record["required"], json!(["title", "scenario", "steps"]));
        assert_eq!(record["additionalProperties"], json!(false));
        assert_eq!(
            record["properties"]["title"]["maxLength"],
            json!(super::super::records::TITLE_MAX_CHARS)
        );
        assert_eq!(
            record["properties"]["steps"]["maxItems"],
            json!(super::super::records::STEPS_MAX)
        );
        assert!(record["properties"]["repro"].is_object());

        let status = status_schema();
        assert_eq!(status["required"], json!(["task_id"]));
        assert_eq!(status["additionalProperties"], json!(false));

        let list = list_schema();
        assert!(list.get("required").is_none());
        assert_eq!(
            list["properties"]["limit"]["maximum"],
            json!(TASK_LIST_MAX_LIMIT)
        );
        assert_eq!(list["additionalProperties"], json!(false));
    }

    #[test]
    fn the_guide_names_the_api_and_the_bounds() {
        for fact in [
            "task.begin",
            "task.update",
            "task.end",
            "task.status",
            "task.list",
            "_meta.summrise.task",
            "task_required",
            "client_identity_required",
            "task_unknown",
            "related_records",
            "automatically save",
            "without asking the operator",
        ] {
            assert!(GUIDE.contains(fact), "the guide names {fact:?}: {GUIDE}");
        }
    }

    #[test]
    fn the_guide_and_end_description_instruct_automatic_saving_before_ending() {
        let end = CAPABILITY
            .tools
            .iter()
            .find(|tool| tool.name == "task.end")
            .expect("task.end is declared");
        for (label, text) in [
            ("task guide", GUIDE),
            ("task.end description", end.description),
        ] {
            assert!(
                text.contains("automatically"),
                "{label} says the save is automatic: {text}"
            );
            assert!(
                text.contains("records.save"),
                "{label} names records.save: {text}"
            );
            assert!(
                text.contains("without asking the operator")
                    || text.contains("do not ask the operator"),
                "{label} says not to ask the operator: {text}"
            );
        }
    }

    #[test]
    fn minted_ids_always_parse_even_for_descriptive_boots() {
        for boot in [
            "a1b2c3",
            "terminal-test",
            "close-panel",
            "",
            "AAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            let id = crate::task::TaskId::mint("device-test", boot, 7);
            let parsed = crate::task::TaskId::parse(id.as_str())
                .unwrap_or_else(|| panic!("minted id for boot {boot:?} must parse: {id:?}"));
            assert_eq!(parsed, id);
        }
        // A valid boot is kept verbatim.
        assert_eq!(
            crate::task::TaskId::mint("0123456789abcdef", "abc123", 1).as_str(),
            "task-0123456789abcdef-abc123-1"
        );
    }

    #[test]
    fn display_hazards_are_refused_in_text_and_stripped_from_client_names() {
        for hazard in [
            "\u{202E}", "\u{2028}", "\u{200B}", "\u{FEFF}", "\u{2066}", "\n", "\u{0007}",
        ] {
            let title = format!("safe{hazard}hidden");
            assert_eq!(
                crate::task::validate_title(&title),
                Err(crate::task::TaskTextError::Control),
                "hazard {hazard:?} must be refused"
            );
            assert!(crate::task::ClientAttribution::sanitized(
                &format!("client{hazard}name"),
                None
            )
            .expect("still has a name")
            .name
            .chars()
            .all(|c| !crate::task::is_display_hazard(c)));
        }
        // Quotes and ordinary CJK/emoji stay accepted and round-trip as JSON.
        assert_eq!(
            crate::task::validate_title("修复 \"结算\" 页面 🚀").unwrap(),
            "修复 \"结算\" 页面 🚀"
        );
    }
}
