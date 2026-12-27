//! `runs`: the declaration. The implementation lives in `device/src/capabilities/runs.rs`.

use serde_json::{json, Value};

use crate::capabilities::OUTPUT_MAX_BYTES;
use crate::registry::{Capability, ToolDef};
/// How long a run may take when the caller names no timeout, and the ceiling it may ask for.
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
pub const MAX_TIMEOUT_MS: u64 = 10 * 60 * 1000;
/// How many history rows a list returns by default, and the most it may ask for.
pub const DEFAULT_LIST_LIMIT: usize = 20;
pub const MAX_LIST_LIMIT: usize = 100;

/// The seven byte-exact client limitation sentences resolved for this base: four
/// stable facts plus the selected dedupe/exit/worker variants. No interpolation.
pub const LIMITATION_SENTENCES: &[&str] = &[
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.",
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.",
    "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.",
    "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result.",
    "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects.",
    "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone.",
    "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker.",
];

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = concat!(
    "The runs capability runs one command and keeps its history. runs.exec takes an argv array (or a shell line with shell true), an optional cwd inside the files root, a timeout (default 60 s, at most 10 min) and up to 32 environment variables; stdout and stderr keep 1 MiB each, and a run that does not start or does not exit zero is a refusal naming why. The runs.exec answer carries at most 64 KiB of stdout and stderr together by default; pass max_output_bytes (at most 1 MiB; through `/mcp/all` the output is capped at 128 KiB by the 1 MiB group mesh frame, noted in the answer) to retrieve more in that call. Output beyond the cap is not retained: a cut answer is marked truncated with `next: null` and a note to redirect the command to a file and read it with files.read (following a re-run hint would execute the command again, so none is offered). runs.list returns the recent rows newest first (default 20, at most 100; output bodies are not stored, and the history keeps 10 000 rows per file), and runs.get returns one row by id. runs.exec also takes an optional idempotency_key (at most 128 bytes) that the executor confirms: a retry with the same key and an identical request returns the original run id without starting a second process, while reusing a key for a different request is refused. Set wait to false to accept a run and get its id immediately instead of waiting for the command; the executor still reaps the child and records its history row. runs.status is read-only: it pages a live run's captured output by id with an optional byte cursor, and never starts, stops or mutates a run; a run whose terminal state cannot be confirmed is reported as unknown, never as success, and no exit code is invented.",
    "\n\nClient limits: ",
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row. ",
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead. ",
    "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact. ",
    "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result. ",
    "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects. ",
    "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone. ",
    "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker."
);

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "runs",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "runs.exec",
            destructive: true,
            description: concat!(
                "Use when you need to run one command on the device and read its captured output (builds, checks, probes).\n\nRun a command once and return its captured output; command and args are an argv array with no shell unless shell is true. cwd must be inside the files root (where the process starts, not a jail), stdout and stderr keep 1 MiB each, timeout_ms defaults to 60 seconds and is at most 10 minutes, and env is at most 32 variables of 4 KiB each. The answer carries at most 64 KiB of stdout and stderr together by default; pass max_output_bytes (at most 1 MiB; through `/mcp/all` capped at 128 KiB by the 1 MiB group mesh frame) for more in that call. Output past the cap is not retained: a cut answer is truncated with `next: null` and a note to redirect the command to a file and read it with files.read; no re-run hint is offered because following it would execute the command again.",
                "\n\nClient limits: ",
                "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row. ",
                "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead. ",
                "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects. ",
                "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone."
            ),
            schema: Some(exec_schema),
        },
        ToolDef {
            name: "runs.list",
            destructive: false,
            description: "Use when you need the device's recent run history (ids, exit status, timing).\n\nList the recent runs newest first; the history keeps 10 000 rows per file with the overflow in runs.1.jsonl, stores no output bodies, and limit defaults to 20 and is at most 100.",
            schema: Some(list_schema),
        },
        ToolDef {
            name: "runs.get",
            destructive: false,
            description: "Use when you have a run id from runs.exec or runs.list and need its history row.\n\nReturn one run's history row by id; output bodies are not stored.",
            schema: Some(get_schema),
        },
        ToolDef {
            name: "runs.status",
            destructive: false,
            description: "Use when a run may still be live: read its bounded status and captured output, or follow it after a wait_ms timeout.\n\nRead a live run's bounded status and captured output page by id, with an optional byte cursor; this never starts, stops or mutates a run, and an unconfirmed run is reported unknown rather than success.",
            schema: Some(status_schema),
        },
    ],
};

fn exec_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "The program to run (argv[0]); with shell true, the whole line the platform shell parses."
                },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Arguments passed as an argv array, never word-split or expanded; empty when shell is true."
                },
                "cwd": {
                    "type": "string",
                    "description": "A directory relative to the files root where the process starts; it constrains the start, not what the process can reach. Defaults to the root."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_TIMEOUT_MS,
                    "description": format!("How long the command may run (default {} ms). On expiry the process group is killed and timed_out is true.", DEFAULT_TIMEOUT_MS)
                },
                "env": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Environment variables for this process, added to the device's own (at most 32, each value at most 4096 bytes)."
                },
                "shell": {
                    "type": "boolean",
                    "description": "Run command through the platform shell (sh -c on Unix, cmd /C on Windows); false runs it as an argv array with no shell."
                },
                "idempotency_key": {
                    "type": "string",
                    // Mirrors LIVE_MAX_KEY_BYTES in device/runs_live.rs: the two crates cannot
                    // share that constant, so the device refuses a longer key before spawn too.
                    "maxLength": 128,
                    "description": "An executor-confirmed key, at most 128 bytes. A retry with the same key and identical request returns the original run without starting a second process; reusing the key for a different request is refused."
                },
                "wait": {
                    "type": "boolean",
                    "description": "When false, accept the run and return its id immediately instead of waiting for the command; the executor still reaps the child and records its history row. Defaults to true."
                },
                "max_output_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": OUTPUT_MAX_BYTES,
                    "description": format!("The most stdout and stderr bytes the answer carries together (default 65536). Values above {OUTPUT_MAX_BYTES} are refused; a larger request must be made when the run is executed. Through `/mcp/all` the effective page is capped at 128 KiB by the 1 MiB group mesh frame (`cap_bytes` and a note say so). Output past the cap is not retained and the cut answer carries `next: null` with a redirect-to-file note, never a re-run hint.")
                }
            },
            "required": ["command"],
            "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "limit": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_LIST_LIMIT,
                    "description": format!("How many history rows to return, newest first (default {}).", DEFAULT_LIST_LIMIT)
                }
            },
            "additionalProperties": false
    })
}

fn get_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "A run id runs.exec or runs.list returned; output bodies are not stored."
                }
            },
            "required": ["id"],
            "additionalProperties": false
    })
}

fn status_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id of a live run; live state is boot-scoped, so a restart has no record to query."
                },
                "cursor": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "The absolute byte offset of the output page to read; defaults to 0, and a cursor older than the retained window is reported pruned rather than as an empty page."
                }
            },
            "required": ["id"],
            "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seven byte-exact literals resolved at this base: four stable sentences plus
    /// durable512 / supervisor / typedRefusal (the dedupe/pending/exit files are present).
    const RESOLVED: [&str; 7] = [
        "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.",
        "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.",
        "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.",
        "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result.",
        "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects.",
        "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone.",
        "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker.",
    ];

    #[test]
    fn a_runs_description_carries_the_resolved_limit_sentences() {
        assert_eq!(
            LIMITATION_SENTENCES,
            RESOLVED.as_slice(),
            "the declaration must carry exactly the seven resolved literals"
        );

        // runs.status is declared at this base, alongside exec/list/get.
        assert_eq!(CAPABILITY.tools.len(), 4);

        let exec = CAPABILITY
            .tools
            .iter()
            .find(|tool| tool.name == "runs.exec")
            .expect("runs.exec must be declared");

        for sentence in RESOLVED {
            assert!(
                CAPABILITY.guide.contains(sentence),
                "guide is missing a resolved limitation sentence: {sentence}"
            );
        }

        // A tools/list-only reader sees at least accepted, unknown, dedupe and exit.
        for sentence in [RESOLVED[0], RESOLVED[1], RESOLVED[4], RESOLVED[5]] {
            assert!(
                exec.description.contains(sentence),
                "runs.exec description is missing a resolved limitation sentence: {sentence}"
            );
        }

        let schema = exec_schema();
        let properties = schema["properties"]
            .as_object()
            .expect("exec schema has a properties object");
        let mut keys = properties.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "args",
                "command",
                "cwd",
                "env",
                "idempotency_key",
                "max_output_bytes",
                "shell",
                "timeout_ms",
                "wait",
            ],
            "no limitation key belongs in the exec schema"
        );
    }
}
