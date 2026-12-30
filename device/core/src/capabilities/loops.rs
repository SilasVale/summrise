//! `loops`: the declaration. The implementation lives in `device/src/capabilities/loops.rs`.
//!
//! Repro loops are the unattended half of an operation record: when a record carries
//! `repro.actions`, the AI can run that action list a bounded number of times on this machine.
//! Starting a loop needs no operator approval — the safety boundary is the existing tool
//! permissions (whitelist, credential/profile, approval policy and argument schema), hard caps,
//! the one-running-loop-per-device limit, a stop that always works and an operation log. Loops are
//! device jobs: they keep running after the task that started them ends, are marked `interrupted`
//! on a restart and are never resumed automatically.

use serde_json::{json, Value};

use crate::registry::{Capability, ToolDef};

/// The tools a repro action may name. Everything else — operator-only tools, `records.*`,
/// `loops.*`, `host.restart`, `plugins.*`, `system.process_kill`, `browser.shutdown`, `txn.*`,
/// `memory.delete` — is refused at preflight with `loop_tool_denied`.
pub const LOOP_TOOLS: &[&str] = &[
    "runs.exec",
    "runs.status",
    "files.read",
    "files.list",
    "files.write",
    "browser.open",
    "browser.navigate",
    "browser.eval",
    "browser.click",
    "browser.type",
    "browser.screenshot",
    "browser.close",
    "screen.capture",
    "terminal.create",
    "terminal.read",
    "terminal.write",
    "terminal.close",
];

/// The lowest number of iterations a loop may run.
pub const ITERATIONS_MIN: u64 = 1;
/// The highest number of iterations a loop may run.
pub const ITERATIONS_MAX: u64 = 1_000;
/// The default iteration count.
pub const ITERATIONS_DEFAULT: u64 = 1;
/// The longest interval between iterations, in milliseconds.
pub const INTERVAL_MAX_MS: u64 = 60_000;
/// The shortest accepted `max_duration_ms`.
pub const DURATION_MIN_MS: u64 = 1_000;
/// The longest accepted `max_duration_ms` (8 hours).
pub const DURATION_MAX_MS: u64 = 28_800_000;
/// The default `max_duration_ms` (30 minutes).
pub const DURATION_DEFAULT_MS: u64 = 1_800_000;
/// The longest `loops.status` wait, in milliseconds.
pub const WAIT_MAX_MS: u64 = 30_000;
/// The default number of loop summaries `loops.list` returns.
pub const LIST_DEFAULT: usize = 10;
/// The largest number of loop summaries `loops.list` returns.
pub const LIST_MAX: usize = 50;
/// The most characters an idempotency `key` may carry.
pub const KEY_MAX_CHARS: usize = 200;

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = "\
Repro loops run one operation record's `repro.actions` on this machine, repeatedly and without \
asking the operator. `loops.start` takes a record id (the record must be active and carry \
`repro.actions`), optional `iterations` (1..=1000, default 1), `interval_ms` (0..=60000, default \
0), `stop_on_failure` (default true), `max_duration_ms` (1000..=28800000, default 1800000), \
`dry_run` and `key`. Preflight is synchronous: every action's tool must be in the loop whitelist \
(runs.exec/status, files.read/list/write, browser.open/navigate/eval/click/type/screenshot/close, \
screen.capture, terminal.create/read/write/close), allowed to the current credential, profile and \
approval policy (a tool that would need approval answers `loop_tool_denied` and nothing runs), \
valid against that tool's schema, and every path or working directory inside the record's \
`workspace_root`. `dry_run:true` answers the parsed actions and the planned call count without \
running anything. A started loop is a device job: it keeps running after the task ends, one \
loop may run per device at a time (actions run serially, nested loops are refused), it is marked \
`interrupted` by a restart and never resumes itself, and the operator's global pause/Stop AI Work \
or `loops.stop` ends it after the current action. `key` is idempotent: repeating the same start \
returns the same loop. `loops.status` (with `wait_ms` up to 30000) reads state, iterations, \
failures and the last error; `loops.list` lists the recent loops. Reports live in \
<data>/loops.jsonl (newest 50 loops, at most 1 MiB) and keep only bounded summaries and a \
<=1 KiB failure preview — never raw output or screenshots.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "loops",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "loops.start",
            destructive: true,
            description: "Use when a record has repro.actions and you want to run it repeatedly on this machine without asking the operator. Preflight is synchronous: only whitelisted tools already allowed to your credential, profile and approval policy may run (a tool needing approval answers loop_tool_denied and nothing runs), paths must stay inside the record's workspace_root, and one loop may run per device. dry_run:true returns the parsed actions and planned call count without executing. The loop is a device job that keeps running after task.end, is interrupted by a restart and is never auto-resumed; loops.stop or the operator's global stop ends it. key is idempotent: the same key returns the same loop.",
            schema: Some(start_schema),
        },
        ToolDef {
            name: "loops.status",
            destructive: false,
            description: "Use to read one repro loop: state, current/completed iteration, failures, last_error, timestamps, stop_reason, record revision and the iteration log. wait_ms blocks up to 30000 ms for the loop to reach a terminal state; 0 answers immediately.",
            schema: Some(status_schema),
        },
        ToolDef {
            name: "loops.stop",
            destructive: true,
            description: "Use to stop a running repro loop gracefully: the current action finishes and no further iteration starts. It is idempotent and a loop already in a terminal state answers that terminal state. The operator's global pause/Stop AI Work also stops loops.",
            schema: Some(stop_schema),
        },
        ToolDef {
            name: "loops.list",
            destructive: false,
            description: "Use to see the recent repro loops on this machine (running and finished, newest first), at most limit (default 10, max 50). Summaries name loop_id, state, record_id/title/revision, iterations, failures, last_error, timestamps and the last iteration's action outcomes.",
            schema: Some(list_schema),
        },
    ],
};

fn start_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "record_id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "The operation record whose repro.actions to run; it must be active and carry a repro."
            },
            "iterations": {
                "type": "integer",
                "minimum": ITERATIONS_MIN,
                "maximum": ITERATIONS_MAX,
                "description": format!("How many times to run the action list (default {ITERATIONS_DEFAULT}, max {ITERATIONS_MAX}).")
            },
            "interval_ms": {
                "type": "integer",
                "minimum": 0,
                "maximum": INTERVAL_MAX_MS,
                "description": "Pause between iterations in milliseconds, 0..=60000 (default 0)."
            },
            "stop_on_failure": {
                "type": "boolean",
                "description": "true (default): stop at the first failed iteration. false: keep going and accumulate failures."
            },
            "max_duration_ms": {
                "type": "integer",
                "minimum": DURATION_MIN_MS,
                "maximum": DURATION_MAX_MS,
                "description": format!("Overall time budget in milliseconds, {DURATION_MIN_MS}..={DURATION_MAX_MS} (default {DURATION_DEFAULT_MS}).")
            },
            "dry_run": {
                "type": "boolean",
                "description": "true: validate and return the parsed actions and planned call count without running anything (default false)."
            },
            "key": {
                "type": "string",
                "minLength": 1,
                "maxLength": KEY_MAX_CHARS,
                "description": "Optional idempotency key: repeating the same start returns the same loop; different parameters answer record_key_conflict."
            }
        },
        "required": ["record_id"],
        "additionalProperties": false
    })
}

fn status_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "loop_id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "The loop id loops.start or loops.list answered."
            },
            "wait_ms": {
                "type": "integer",
                "minimum": 0,
                "maximum": WAIT_MAX_MS,
                "description": "How long to wait for a terminal state, 0..=30000 milliseconds (default 0)."
            }
        },
        "required": ["loop_id"],
        "additionalProperties": false
    })
}

fn stop_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "loop_id": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "The loop id to stop; a terminal loop answers its terminal state unchanged."
            }
        },
        "required": ["loop_id"],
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
                "maximum": LIST_MAX,
                "description": format!("How many recent loops to return, newest first (default {LIST_DEFAULT}, max {LIST_MAX}).")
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
    fn the_four_loop_tools_are_declared_required_and_not_ambient() {
        let names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            ["loops.start", "loops.status", "loops.stop", "loops.list"]
        );
        for tool in CAPABILITY.tools {
            assert_eq!(
                txn_policy(tool.name),
                Some(TxnPolicy::Required),
                "{} rides a running task / working transaction",
                tool.name
            );
            assert!(
                !crate::registry::ambient_read(tool.name),
                "{}: the AI door requires a running task for loops.*",
                tool.name
            );
            assert!(tool.schema.is_some(), "{} declares its schema", tool.name);
        }
        assert!(CAPABILITY.tools[0].destructive);
        assert!(CAPABILITY.tools[2].destructive);
    }

    #[test]
    fn the_whitelist_is_exactly_the_designs_loopable_set() {
        let mut tools = LOOP_TOOLS.to_vec();
        tools.sort_unstable();
        let mut expected = vec![
            "runs.exec",
            "runs.status",
            "files.read",
            "files.list",
            "files.write",
            "browser.open",
            "browser.navigate",
            "browser.eval",
            "browser.click",
            "browser.type",
            "browser.screenshot",
            "browser.close",
            "screen.capture",
            "terminal.create",
            "terminal.read",
            "terminal.write",
            "terminal.close",
        ];
        expected.sort_unstable();
        assert_eq!(tools, expected);
        for forbidden in [
            "host.restart",
            "plugins.add",
            "plugins.remove",
            "system.process_kill",
            "browser.shutdown",
            "txn.begin",
            "memory.delete",
            "records.save",
            "records.manage",
            "loops.start",
            "loops.stop",
        ] {
            assert!(
                !LOOP_TOOLS.contains(&forbidden),
                "{forbidden} is never loopable"
            );
        }
        for tool in LOOP_TOOLS {
            assert!(
                crate::registry::tool(tool).is_some(),
                "{tool} is a real registry tool"
            );
        }
    }

    #[test]
    fn schemas_are_closed_and_carry_the_bounds() {
        let start = start_schema();
        assert_eq!(start["required"], json!(["record_id"]));
        assert_eq!(start["additionalProperties"], json!(false));
        let props = &start["properties"];
        assert_eq!(props["iterations"]["minimum"], json!(ITERATIONS_MIN));
        assert_eq!(props["iterations"]["maximum"], json!(ITERATIONS_MAX));
        assert_eq!(props["interval_ms"]["minimum"], json!(0));
        assert_eq!(props["interval_ms"]["maximum"], json!(INTERVAL_MAX_MS));
        assert_eq!(props["max_duration_ms"]["minimum"], json!(DURATION_MIN_MS));
        assert_eq!(props["max_duration_ms"]["maximum"], json!(DURATION_MAX_MS));
        assert_eq!(props["dry_run"]["type"], json!("boolean"));
        assert_eq!(props["stop_on_failure"]["type"], json!("boolean"));
        let status = status_schema();
        assert_eq!(status["required"], json!(["loop_id"]));
        assert_eq!(
            status["properties"]["wait_ms"]["maximum"],
            json!(WAIT_MAX_MS)
        );
        assert_eq!(status["additionalProperties"], json!(false));
        let stop = stop_schema();
        assert_eq!(stop["required"], json!(["loop_id"]));
        assert_eq!(stop["additionalProperties"], json!(false));
        let list = list_schema();
        assert_eq!(list["properties"]["limit"]["maximum"], json!(LIST_MAX));
        assert_eq!(list["additionalProperties"], json!(false));
    }

    #[test]
    fn the_guide_names_the_no_approval_contract_and_the_caps() {
        for fact in [
            "without asking the operator",
            "loop_tool_denied",
            "whitelist",
            "workspace_root",
            "interrupted",
            "loops.stop",
            "1000",
            "28800000",
            "loop",
        ] {
            assert!(GUIDE.contains(fact), "the guide names {fact:?}");
        }
    }
}
