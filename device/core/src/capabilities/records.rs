//! `records`: the declaration. The implementation lives in `device/src/capabilities/records.rs`.
//!
//! Operation records are the device's durable, structured "how this was done here" memory: one
//! record per reusable procedure (scenario, ordered steps, verification, notes, tags) with optional
//! machine-readable `<cwd>` repro actions. They live in `<data>/records.jsonl`, belong to this
//! machine only, carry server-filled provenance (task, run ids, client, machine, author, time) and
//! never hold raw outputs, screenshots, file bodies or secrets. Nothing here requires an operator
//! to review or approve a record: evidence (last loop result, use count, source) is what ranks it,
//! and the operator page is an optional dashboard.

use serde_json::{json, Value};

use crate::registry::{Capability, ToolDef};

/// The most characters a record title may carry.
pub const TITLE_MAX_CHARS: usize = 120;
/// The most characters the scenario (when to use the procedure) may carry.
pub const SCENARIO_MAX_CHARS: usize = 1_000;
/// The ordered steps a record may carry.
pub const STEPS_MAX: usize = 20;
/// The most characters one step may carry.
pub const STEP_MAX_CHARS: usize = 500;
/// The most characters `verification` may carry.
pub const VERIFICATION_MAX_CHARS: usize = 1_000;
/// The most characters `notes` may carry.
pub const NOTES_MAX_CHARS: usize = 1_000;
/// The tags a record may carry.
pub const TAGS_MAX: usize = 16;
/// The most characters one tag may carry.
pub const TAG_MAX_CHARS: usize = 64;
/// The largest serialized record: one record is at most 16 KiB.
pub const RECORD_MAX_BYTES: usize = 16 * 1024;
/// The most repro actions one record may carry.
pub const REPRO_ACTIONS_MAX: usize = 20;
/// The most characters a repro `workspace_root` may carry.
pub const WORKSPACE_ROOT_MAX_CHARS: usize = 1_024;
/// The most characters one `output_matches` / `output_not_matches` regex may carry.
pub const EXPECT_PATTERN_MAX_CHARS: usize = 1_000;
/// The most characters an idempotency `key` may carry.
pub const KEY_MAX_CHARS: usize = 200;
/// The default number of summaries one search or list returns.
pub const DEFAULT_RESULTS: usize = 10;
/// The most summaries one search or list returns.
pub const MAX_RESULTS: usize = 50;

/// The capability guide, rendered beside the tool list.
pub const GUIDE: &str = "\
Operation records are this machine's durable, structured memory of reusable procedures: a title, \
the scenario (when to use it), ordered steps, how to verify success, pitfalls (notes), tags and an \
optional `repro` action list that the `loops` capability can run. They are append-only in \
<data>/records.jsonl and replayed on boot, so they survive restarts; they stay on this machine and \
never sync to a group. The AI creates records through MCP: when a task solves a non-trivial \
problem or finishes a repeatable procedure, automatically save a record with `records.save` \
before `task.end`, or pass it in `task.end`'s `record`, without asking the operator. The local \
page is a read-only/cleanup dashboard for browsing, deleting and restoring records; it does not \
add or edit them. Starting a task similar to earlier work? Search this \
machine's operation records first with `records.search` or `records.list`; `task.begin` may list \
`related_records`, and `records.get` reads the full steps (and counts one use). Do not paste \
secrets, raw outputs, screenshots or file bodies: the server redacts conservative credential \
shapes and marks the record `redacted`. Change a record with `records.update`, `records.delete` \
and `records.restore` using the current `revision` (read it with `records.get`; on \
`record_conflict` re-read and retry). Deletion moves a record to the recycle bin (at most 200 \
records / 8 MiB; the oldest deleted records are cleaned automatically). Active records are capped \
at 5,000 / 64 MiB: when `records_full` answers, delete old or low-value records and retry. No \
operator review, approval or confirmation is required to save, use, update, delete or restore a \
record.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "records",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "records.save",
            destructive: true,
            description: "Use when you finish a non-trivial problem or a repeatable procedure: automatically save a structured operation record (scenario, ordered steps, verification, notes, tags) before task.end, without asking the operator, or pass it in task.end's record. The AI creates records through MCP with records.save or task.end's record; the local page is a read-only/cleanup dashboard. Do not paste secrets or raw outputs; the server redacts credential shapes, links the running task (task_id, run_ids, client) and fills machine, author and time. key is an idempotency key: the same key with identical content returns the record it already saved.",
            schema: Some(save_schema),
        },
        ToolDef {
            name: "records.update",
            destructive: true,
            description: "Use when an operation record needs a correction or a new step: read the current revision with records.get first, then replace the content fields you pass (fields you omit stay unchanged; repro: null clears the repro actions). A stale revision answers record_conflict with the current revision; re-read and retry. Use_count and the last loop result never need an update.",
            schema: Some(update_schema),
        },
        ToolDef {
            name: "records.delete",
            destructive: true,
            description: "Use to move an operation record (by id and current revision) out of the active list into the recycle bin; records.restore can bring it back. Freeing active space after records_full means delete first, then retry the save. A stale revision answers record_conflict.",
            schema: Some(delete_schema),
        },
        ToolDef {
            name: "records.restore",
            destructive: true,
            description: "Use to bring a deleted operation record back out of the recycle bin (by id and current revision); the revision increments. Records.restore is available to both the AI and the operator page.",
            schema: Some(restore_schema),
        },
        ToolDef {
            name: "records.get",
            destructive: false,
            description: "Use when you need the full steps, scenario, verification or repro actions of one operation record: answers the complete record (including deleted/redacted flags, provenance, use_count, last_loop and active_loop). Calls from an AI client count one use and update last_used_at_ms.",
            schema: Some(get_schema),
        },
        ToolDef {
            name: "records.search",
            destructive: false,
            description: "Use when starting a task similar to earlier work: search this machine's operation records for steps, pitfalls and verification before planning. Matches query case-insensitively across title, scenario, steps, verification, notes and tags; tags must all match; results are summaries ranked by relevance, successful repro evidence, use_count and recency. Failed loops still appear and are marked last_loop_state=failed. task.begin may list related records; read them with records.get.",
            schema: Some(search_schema),
        },
        ToolDef {
            name: "records.list",
            destructive: false,
            description: "Use to see what this machine has recorded: recent operation-record summaries (active by default, deleted:true for the recycle bin), optionally only those carrying one tag. Also reports usage against the caps and the number of skipped corrupt journal lines.",
            schema: Some(list_schema),
        },
        ToolDef {
            name: "records.manage",
            destructive: true,
            description: "Operator-only maintenance of the recycle bin: permanently delete a deleted record (op: purge). Never advertised to AI clients; automatic cleanup keeps the recycle bin bounded without it.",
            schema: Some(manage_schema),
        },
    ],
};

fn repro_schema(allow_null: bool) -> Value {
    let mut schema = json!({
        "type": if allow_null { json!(["object", "null"]) } else { json!("object") },
        "description": "Optional machine-readable actions for repro loops: workspace_root plus 1..=20 ordered actions, each {tool, arguments, expect?}. expect may name exit_code (exact), output_matches / output_not_matches (case-insensitive regex) or ok:true; omit it to pass when the call succeeds and a run exits 0. Actions must use the loops whitelist and paths inside workspace_root.",
        "properties": {
            "workspace_root": {
                "type": "string",
                "minLength": 1,
                "maxLength": WORKSPACE_ROOT_MAX_CHARS,
                "description": "The directory the repro paths and working directories must resolve inside (within this device's files root). Not a sandbox."
            },
            "actions": {
                "type": "array",
                "minItems": 1,
                "maxItems": REPRO_ACTIONS_MAX,
                "items": {
                    "type": "object",
                    "properties": {
                        "tool": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 64,
                            "description": "A tool name the loops whitelist permits (runs.exec, runs.status, files.read/list/write, browser.*, screen.capture, terminal.*)."
                        },
                        "arguments": {
                            "type": "object",
                            "description": "The tool's own arguments; validated against that tool's schema and the workspace_root preflight."
                        },
                        "expect": {
                            "type": "object",
                            "properties": {
                                "exit_code": {
                                    "type": "integer",
                                    "description": "The exact process exit code a runs.exec action must return."
                                },
                                "output_matches": {
                                    "type": "string",
                                    "minLength": 1,
                                    "maxLength": EXPECT_PATTERN_MAX_CHARS,
                                    "description": "Case-insensitive regex that must match the action's output (runs.exec stdout+stderr, or the files.read content / raw tool answer)."
                                },
                                "output_not_matches": {
                                    "type": "string",
                                    "minLength": 1,
                                    "maxLength": EXPECT_PATTERN_MAX_CHARS,
                                    "description": "Case-insensitive regex that must not match the action's output."
                                },
                                "ok": {
                                    "type": "boolean",
                                    "const": true,
                                    "description": "true: the action call itself must not fail (a nonzero run exit is a failure)."
                                }
                            },
                            "additionalProperties": false
                        }
                    },
                    "required": ["tool", "arguments"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["workspace_root", "actions"],
        "additionalProperties": false
    });
    if allow_null {
        schema["description"] = json!(
            "Optional machine-readable actions for repro loops (workspace_root plus 1..=20 actions), or null to clear them. Each action is {tool, arguments, expect?}; expect may name exit_code, output_matches / output_not_matches (case-insensitive regex) or ok:true. Actions must use the loops whitelist and paths inside workspace_root."
        );
    }
    schema
}

fn save_schema() -> Value {
    record_content_schema(true)
}

/// The record content fields shared by `records.save`, `records.update` and `task.end`'s `record`
/// argument; `with_key` includes the idempotency key (`records.save` only). `task.end` accepts the
/// key field for symmetry and ignores it (its reserved key is automatic).
pub(crate) fn record_content_schema(with_key: bool) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": TITLE_MAX_CHARS,
                "description": "One-line record title, 1..=120 characters."
            },
            "scenario": {
                "type": "string",
                "minLength": 1,
                "maxLength": SCENARIO_MAX_CHARS,
                "description": "When to use this procedure: the symptom, trigger or goal, 1..=1000 characters."
            },
            "steps": {
                "type": "array",
                "minItems": 1,
                "maxItems": STEPS_MAX,
                "items": { "type": "string", "minLength": 1, "maxLength": STEP_MAX_CHARS },
                "description": "Ordered steps, 1..=20 entries of 1..=500 characters each; commands and paths are fine, raw outputs are not."
            },
            "verification": {
                "type": "string",
                "maxLength": VERIFICATION_MAX_CHARS,
                "description": "How to confirm success, 0..=1000 characters (machine checks belong in repro.expect)."
            },
            "notes": {
                "type": "string",
                "maxLength": NOTES_MAX_CHARS,
                "description": "Pitfalls, preconditions and notes, 0..=1000 characters."
            },
            "tags": {
                "type": "array",
                "maxItems": TAGS_MAX,
                "items": { "type": "string", "minLength": 1, "maxLength": TAG_MAX_CHARS },
                "description": "Up to 16 retrieval tags of 1..=64 characters; matched case-insensitively."
            },
            "repro": repro_schema(false),
        },
        "required": ["title", "scenario", "steps"],
        "additionalProperties": false
    });
    if with_key {
        schema["properties"]["key"] = json!({
            "type": "string",
            "minLength": 1,
            "maxLength": KEY_MAX_CHARS,
            "description": "Optional idempotency key: the same key with identical content returns the record it already saved; different content answers record_key_conflict."
        });
    }
    schema
}

fn update_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "The operation record id records.save/search/list returned."
            },
            "revision": {
                "type": "integer",
                "minimum": 1,
                "description": "The record's current revision from records.get; the update applies only when it matches."
            },
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": TITLE_MAX_CHARS,
                "description": "New one-line title, 1..=120 characters."
            },
            "scenario": {
                "type": "string",
                "minLength": 1,
                "maxLength": SCENARIO_MAX_CHARS,
                "description": "New scenario, 1..=1000 characters."
            },
            "steps": {
                "type": "array",
                "minItems": 1,
                "maxItems": STEPS_MAX,
                "items": { "type": "string", "minLength": 1, "maxLength": STEP_MAX_CHARS },
                "description": "Complete new ordered steps, 1..=20 entries of 1..=500 characters."
            },
            "verification": {
                "type": "string",
                "maxLength": VERIFICATION_MAX_CHARS,
                "description": "New verification text, 0..=1000 characters; send \"\" to clear."
            },
            "notes": {
                "type": "string",
                "maxLength": NOTES_MAX_CHARS,
                "description": "New notes text, 0..=1000 characters; send \"\" to clear."
            },
            "tags": {
                "type": "array",
                "maxItems": TAGS_MAX,
                "items": { "type": "string", "minLength": 1, "maxLength": TAG_MAX_CHARS },
                "description": "Complete new tag list, not a patch; send [] to clear."
            },
            "repro": repro_schema(true)
        },
        "required": ["id", "revision"],
        "additionalProperties": false
    })
}

fn delete_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 128, "description": "The record id to move to the recycle bin." },
            "revision": { "type": "integer", "minimum": 1, "description": "The record's current revision; a stale value answers record_conflict." }
        },
        "required": ["id", "revision"],
        "additionalProperties": false
    })
}

fn restore_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 128, "description": "The deleted record id to restore." },
            "revision": { "type": "integer", "minimum": 1, "description": "The record's current revision; a stale value answers record_conflict." }
        },
        "required": ["id", "revision"],
        "additionalProperties": false
    })
}

fn get_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 128, "description": "The record id records.save/search/list returned." }
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

fn search_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "maxLength": 500,
                "description": "Case-insensitive text matched across title, scenario, steps, verification, notes and tags; relevance-ranked results."
            },
            "tags": {
                "type": "array",
                "maxItems": TAGS_MAX,
                "items": { "type": "string", "minLength": 1, "maxLength": TAG_MAX_CHARS },
                "description": "Keep only records carrying every listed tag (case-insensitive)."
            },
            "task_id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "Keep only records saved under this task id."
            },
            "from_ms": {
                "type": "integer",
                "minimum": 0,
                "description": "Keep records last updated at or after this Unix time in milliseconds."
            },
            "to_ms": {
                "type": "integer",
                "minimum": 0,
                "description": "Keep records last updated at or before this Unix time in milliseconds."
            },
            "limit": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_RESULTS,
                "description": format!("How many summaries to return (default {DEFAULT_RESULTS}, max {MAX_RESULTS}).")
            },
            "deleted": {
                "type": "boolean",
                "description": "false (default): active records; true: only the recycle bin."
            }
        },
        "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tag": {
                "type": "string",
                "minLength": 1,
                "maxLength": TAG_MAX_CHARS,
                "description": "Only records carrying exactly this tag, matched case-insensitively."
            },
            "limit": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_RESULTS,
                "description": format!("How many summaries to return (default {DEFAULT_RESULTS}, max {MAX_RESULTS}).")
            },
            "deleted": {
                "type": "boolean",
                "description": "false (default): active records; true: only the recycle bin."
            }
        },
        "additionalProperties": false
    })
}

fn manage_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "The deleted record id to purge permanently."
            },
            "op": {
                "type": "string",
                "enum": ["purge"],
                "description": "The only operator maintenance action: purge permanently deletes one record from the recycle bin."
            }
        },
        "required": ["id", "op"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{txn_policy, TxnPolicy};

    #[test]
    fn the_eight_record_tools_are_declared_and_closed() {
        let names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            [
                "records.save",
                "records.update",
                "records.delete",
                "records.restore",
                "records.get",
                "records.search",
                "records.list",
                "records.manage",
            ]
        );
        assert_eq!(
            txn_policy("records.manage"),
            Some(TxnPolicy::Required),
            "the operator-only recycle-bin purge rides the page's working transaction"
        );
        assert_eq!(
            txn_policy("records.save"),
            Some(TxnPolicy::Required),
            "AI doors need a running task for records work"
        );
        for tool in CAPABILITY.tools {
            assert!(
                !crate::registry::ambient_read(tool.name),
                "{} must not be an ambient read: AI doors require a running task",
                tool.name
            );
            assert!(
                tool.schema.is_some(),
                "{} declares its schema beside the tool",
                tool.name
            );
        }
    }

    #[test]
    fn schemas_are_closed_and_carry_the_bounds() {
        let save = save_schema();
        assert_eq!(save["required"], json!(["title", "scenario", "steps"]));
        assert_eq!(save["additionalProperties"], json!(false));
        assert!(
            save["properties"].get("task_id").is_none(),
            "records.save no longer accepts a task_id input: {save}"
        );
        assert_eq!(
            save["properties"]["title"]["maxLength"],
            json!(TITLE_MAX_CHARS)
        );
        assert_eq!(save["properties"]["steps"]["minItems"], json!(1));
        assert_eq!(save["properties"]["steps"]["maxItems"], json!(STEPS_MAX));
        assert_eq!(
            save["properties"]["steps"]["items"]["maxLength"],
            json!(STEP_MAX_CHARS)
        );
        assert_eq!(
            save["properties"]["scenario"]["maxLength"],
            json!(SCENARIO_MAX_CHARS)
        );
        assert_eq!(save["properties"]["tags"]["maxItems"], json!(TAGS_MAX));
        assert_eq!(
            save["properties"]["tags"]["items"]["maxLength"],
            json!(TAG_MAX_CHARS)
        );
        assert_eq!(
            save["properties"]["repro"]["properties"]["actions"]["maxItems"],
            json!(REPRO_ACTIONS_MAX)
        );
        assert_eq!(
            save["properties"]["repro"]["properties"]["actions"]["minItems"],
            json!(1)
        );
        assert_eq!(
            save["properties"]["repro"]["properties"]["actions"]["items"]["required"],
            json!(["tool", "arguments"])
        );
        assert_eq!(
            save["properties"]["repro"]["properties"]["actions"]["items"]["properties"]["expect"]
                ["additionalProperties"],
            json!(false)
        );
        let expect = &save["properties"]["repro"]["properties"]["actions"]["items"]["properties"]
            ["expect"]["properties"];
        for key in ["exit_code", "output_matches", "output_not_matches", "ok"] {
            assert!(expect.get(key).is_some(), "expect names {key}");
        }
        assert_eq!(expect["ok"]["const"], json!(true));

        let update = update_schema();
        assert_eq!(update["required"], json!(["id", "revision"]));
        assert_eq!(update["additionalProperties"], json!(false));
        assert!(
            update["properties"]["repro"]["type"]
                .as_array()
                .is_some_and(|types| types.contains(&json!("null"))),
            "update can clear repro with null"
        );

        for (name, schema) in [
            ("records.delete", delete_schema()),
            ("records.restore", restore_schema()),
        ] {
            assert_eq!(schema["required"], json!(["id", "revision"]), "{name}");
            assert_eq!(schema["additionalProperties"], json!(false), "{name}");
        }
        assert_eq!(get_schema()["required"], json!(["id"]));
        let search = search_schema();
        assert_eq!(search["additionalProperties"], json!(false));
        assert_eq!(search["properties"]["limit"]["maximum"], json!(MAX_RESULTS));
        assert_eq!(search["properties"]["deleted"]["type"], json!("boolean"));
        assert!(search["properties"].get("query").is_some());
        assert!(search["properties"].get("task_id").is_some());
        let list = list_schema();
        assert_eq!(list["properties"]["limit"]["maximum"], json!(MAX_RESULTS));
        assert_eq!(
            manage_schema()["properties"]["op"]["enum"],
            json!(["purge"])
        );
    }

    #[test]
    fn the_guide_names_the_flywheel_and_the_no_review_contract() {
        for fact in [
            "records.save",
            "records.search",
            "task.begin",
            "task.end",
            "related_records",
            "repro",
            "record_conflict",
            "records_full",
            "redacted",
            "recycle bin",
            "review, approval or confirmation",
            "automatically save",
            "without asking the operator",
            "read-only/cleanup dashboard",
            "does not add or edit",
        ] {
            assert!(GUIDE.contains(fact), "the guide names {fact:?}");
        }
    }

    #[test]
    fn the_guide_and_save_description_instruct_automatic_saving_before_task_end() {
        let save = CAPABILITY
            .tools
            .iter()
            .find(|tool| tool.name == "records.save")
            .expect("records.save is declared");
        for (label, text) in [
            ("records guide", GUIDE),
            ("records.save description", save.description),
        ] {
            let plain = text.replace('`', "");
            assert!(
                plain.contains("automatically save"),
                "{label} says the save is automatic: {text}"
            );
            assert!(
                plain.contains("before task.end"),
                "{label} places the save before task.end: {text}"
            );
            assert!(
                plain.contains("without asking the operator"),
                "{label} says not to ask the operator: {text}"
            );
        }
    }
}
