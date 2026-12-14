//! The run answer's interpretation: what a `runs.exec` reply says about its exit, its output
//! tail and its verdict.
//!
//! Split from `http.rs` (R1 fourth cut) as the run cluster of the shared Reply-reading seam: the
//! structured body an answer carries, whether its own facts say the run failed, the bounded
//! audit detail, the output evidence the timeline's expanded row shows, and the additive
//! live-frame verdict. The router and the proxy in `http.rs` still own every call site; this
//! module owns only the reading of a run's answer. Its reach into its siblings is read-only: the
//! generic tool-result readers (`tool_result`, `tool_text`) and the error detail
//! (`reply_detail`) live in `reply.rs` because other tools read them too, and are imported.

use serde_json::{json, Value};

use crate::channels::Reply;

use super::reply::{reply_detail, tool_result, tool_text};

/// The extra facts a run's answer carries for the timeline's expanded row.
pub(super) struct RunEvidence {
    /// The tail of stdout and stderr, when the run wrote anything.
    pub(super) tail: Option<String>,
    /// The process's exit status, when the device reported one (a timeout has none).
    pub(super) exit_code: Option<i64>,
    /// Whether the device killed the run at its timeout.
    pub(super) timed_out: Option<bool>,
}

/// The last lines of a run's own output and its exit facts, bounded, for the timeline's expanded row.
///
/// The console already proxies this answer; showing the caller their own command's output is the
/// evidence a person wants when they click a run. The exit code and timeout are facts the output
/// alone cannot state — a run that printed nothing and exited 1 is not a run that succeeded.
/// Nothing is stored: the audit file still never carries a body.
pub(super) fn run_evidence(reply: &Reply) -> Option<RunEvidence> {
    const TAIL: usize = 1600;
    let parsed = run_body(reply)?;
    let exit_code = parsed.get("exit_code").and_then(Value::as_i64);
    let timed_out = parsed.get("timed_out").and_then(Value::as_bool);
    let stdout = parsed
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stderr = parsed
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut combined = String::new();
    if !stdout.trim().is_empty() {
        combined.push_str(stdout);
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(stderr);
    }
    let tail = if combined.trim().is_empty() {
        None
    } else {
        let length = combined.chars().count();
        Some(if length > TAIL {
            let skip = length - TAIL;
            format!("…{}", combined.chars().skip(skip).collect::<String>())
        } else {
            combined
        })
    };
    Some(RunEvidence {
        tail,
        exit_code,
        timed_out,
    })
}

/// Fold a run's evidence into the row's evidence object: its output tail and exit facts.
///
/// The evidence object is the page's, not the audit's: a run with no arguments still gets one so
/// its exit facts have somewhere to live.
pub(super) fn merge_run_evidence(reply: &Reply, evidence: &mut Option<Value>) {
    let Some(run) = run_evidence(reply) else {
        return;
    };
    let evidence = evidence.get_or_insert_with(|| json!({}));
    if let Some(object) = evidence.as_object_mut() {
        if let Some(output) = run.tail {
            object.insert("output".to_owned(), json!(output));
        }
        if let Some(exit_code) = run.exit_code {
            object.insert("exit_code".to_owned(), json!(exit_code));
        }
        if let Some(timed_out) = run.timed_out {
            object.insert("timed_out".to_owned(), json!(timed_out));
        }
    }
}

/// Completed failures carry structured facts; older devices put the same object in text.
pub(super) fn run_body(reply: &Reply) -> Option<Value> {
    if let Some(run) = tool_result(reply)?
        .get("structuredContent")
        .filter(|value| value.is_object())
    {
        return Some(run.clone());
    }
    serde_json::from_str::<Value>(tool_text(reply)?)
        .ok()
        .filter(|value| value.is_object())
}

/// Whether a `runs.exec` answer's own facts say the run failed.
///
/// **ONLY A ZERO EXIT STATUS IS SUCCESS.** A device that predates the `isError` rule answers a
/// failed run as an ordinary value, and the console still has to record it as a failure: the
/// record's whole job is to answer which calls failed. A null exit code is not success either —
/// the timeout killed the process group (`timed_out`), or a signal ended it.
pub(super) fn run_failed(reply: &Reply) -> bool {
    let Some(run) = run_body(reply) else {
        return false;
    };
    if run
        .get("timed_out")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    match run.get("exit_code") {
        Some(exit_code) => exit_code.as_i64() != Some(0),
        None => false,
    }
}

/// The outcome of a `runs.exec`, as the audit keeps it: the run id, its exit and how long it took.
///
/// The output is deliberately not copied here: the device's history never stored it, and the audit
/// is a record of calls, not a second run log. This is the metadata an operator can use to find the
/// run in the Runs page; `runs.get` is still where the record lives.
pub(super) fn run_detail(reply: &Reply) -> Option<String> {
    let Reply::Result(_) = reply else {
        return reply_detail(reply);
    };
    let run = run_body(reply)?;
    let id = run.get("id")?.as_str()?;
    let elapsed = run.get("duration_ms").and_then(Value::as_u64);
    if run
        .get("timed_out")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some(match elapsed {
            Some(ms) => format!("run {id} timed out after {ms} ms"),
            None => format!("run {id} timed out"),
        });
    }
    match run.get("exit_code").and_then(Value::as_i64) {
        Some(code) => Some(match elapsed {
            Some(ms) => format!("run {id} exited {code} in {ms} ms"),
            None => format!("run {id} exited {code}"),
        }),
        None => Some(format!("run {id} ended without an exit code")),
    }
}

/// The verdict's "no error kind" sentinel: an observed exit 0 has an outcome but nothing to draw as
/// a failure. `LiveCall` turns it into `None`, so the frame carries no `error_kind` key at all.
pub(super) const NO_ERROR_KIND: &str = "";

/// The closed outcome phrase family for an observed exit: `exit <n>` across the 8-bit range devices
/// report, and one fixed phrase outside it. A phrase is derived from the observed fact alone; no
/// answer text, argument, path, secret or output byte can enter it.
macro_rules! exit_phrases {
    ($($code:literal),+ $(,)?) => {
        fn bounded_exit_outcome(code: i64) -> &'static str {
            match code {
                $($code => concat!("exit ", stringify!($code)),)+
                _ => "exit non-zero",
            }
        }
    };
}

exit_phrases!(
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49,
    50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73,
    74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97,
    98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116,
    117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135,
    136, 137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154,
    155, 156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173,
    174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186, 187, 188, 189, 190, 191, 192,
    193, 194, 195, 196, 197, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211,
    212, 213, 214, 215, 216, 217, 218, 219, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230,
    231, 232, 233, 234, 235, 236, 237, 238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249,
    250, 251, 252, 253, 254, 255,
);

/// The device's verdict on a `runs.exec` answer, as a pair of additive live-frame fields.
///
/// `error_kind` is what the device asserted, not the transport's `ok`: an `unknown` replay still
/// answered, so `ok` stays true while the verdict says the result is not confirmed. `outcome` is a
/// bounded phrase from the observed exit alone, never the answer's own words. A body that names no
/// run — another tool, an error envelope, an unparsed text — names no verdict.
pub(super) fn run_verdict(reply: &Reply) -> Option<(&'static str, &'static str)> {
    let run = run_body(reply)?;
    let id = run.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    if run.get("state").and_then(Value::as_str) == Some("unknown") {
        return Some(("unknown_result", "not confirmed"));
    }
    match run.get("exit_code").and_then(Value::as_i64) {
        Some(code) if code == 0 => Some((NO_ERROR_KIND, bounded_exit_outcome(code))),
        Some(code) => Some(("executed_failure", bounded_exit_outcome(code))),
        // No observed exit — an accept, a running answer, a timeout, a signal or a replay — is never
        // promoted to success by its own `state` spelling.
        None => Some(("unknown_result", "not confirmed")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::bounded_detail;
    use super::super::reply::tool_failure;
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_outcomes_structured_failed_run_keeps_detail_and_bounded_evidence() {
        let run = json!({
            "id": "run-failed", "exit_code": 7, "timed_out": false, "duration_ms": 19,
            "stdout": "current partial output", "stderr": "current failure details",
            "truncated": false, "history_recorded": true
        });
        let reply = Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": {
            "isError": true,
            "content": [{ "type": "text", "text": "runs.exec: run run-failed exited 7" }],
            "structuredContent": run
        }}));
        assert_eq!(run_body(&reply), Some(run.clone()));
        assert_eq!(
            run_detail(&reply).as_deref(),
            Some("run run-failed exited 7 in 19 ms")
        );
        assert!(tool_failure(&reply, Some("runs.exec")).is_some());
        let evidence = run_evidence(&reply).expect("a completed failure still has output evidence");
        assert_eq!(evidence.exit_code, Some(7));
        assert_eq!(evidence.timed_out, Some(false));
        assert_eq!(
            evidence.tail.as_deref(),
            Some("current partial output\ncurrent failure details")
        );

        let tail = format!("{}last", "界".repeat(1700));
        let reply = Reply::Result(json!({ "result": {
            "isError": true, "content": [{ "type": "text", "text": "the command timed out" }],
            "structuredContent": { "stdout": tail, "stderr": "", "exit_code": null, "timed_out": true }
        }}));
        let evidence = run_evidence(&reply).unwrap();
        let output = evidence.tail.unwrap();
        assert_eq!(
            output.chars().count(),
            1601,
            "ellipsis plus 1600 retained characters"
        );
        assert!(output.ends_with("last"));
        assert_eq!(evidence.timed_out, Some(true));
    }

    #[test]
    fn tool_outcomes_structured_run_wins_and_invalid_shapes_keep_legacy_compatibility() {
        let legacy =
            r#"{"id":"legacy","exit_code":0,"timed_out":false,"stdout":"old","stderr":""}"#;
        let current = json!({ "id": "current", "exit_code": 9, "timed_out": false, "stdout": "new", "stderr": "" });
        let result = |data: Value| {
            Reply::Result(
                json!({ "content": [{ "type": "text", "text": legacy }], "structuredContent": data }),
            )
        };
        assert_eq!(run_body(&result(current.clone())), Some(current));
        assert_eq!(
            run_evidence(&result(json!([]))).unwrap().tail.as_deref(),
            Some("old")
        );
        assert_eq!(run_body(&result(Value::Null)).unwrap()["id"], "legacy");
        let refusal = Reply::Result(json!({ "result": { "isError": true,
            "content": [{ "type": "text", "text": "run not started" }], "structuredContent": [1, 2] } }));
        assert!(run_body(&refusal).is_none());
        assert!(run_evidence(&refusal).is_none());
    }

    /// A service name is a routing hint only after ids and device names: one in-scope device that
    /// registered it is the answer, and none stays the unknown-device refusal.
    /// Several machines offering one service are never resolved by order: the candidates are
    /// carried back so the refusal can name them, and the sentence stays bounded.
    #[test]
    fn a_run_records_its_outcome_in_the_audit_detail() {
        // The wire shape: the tool result is inside the device's JSON-RPC response.
        let result = |text: &str| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"content": [{"type": "text", "text": text}]},
            }))
        };
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-1","exit_code":0,"timed_out":false,"duration_ms":42}"#
            ))
            .as_deref(),
            Some("run r-1 exited 0 in 42 ms")
        );
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-2","exit_code":null,"timed_out":true,"duration_ms":60000}"#
            ))
            .as_deref(),
            Some("run r-2 timed out after 60000 ms")
        );
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-3","exit_code":null,"timed_out":false,"duration_ms":7}"#
            ))
            .as_deref(),
            Some("run r-3 ended without an exit code")
        );
        // The bare result is still read, for a forwarding path that does not wrap it.
        assert_eq!(
            run_detail(&Reply::Result(json!({
                "content": [{"type": "text", "text": r#"{"id":"r-4","exit_code":0}"#}],
            })))
            .as_deref(),
            Some("run r-4 exited 0")
        );
        // An error keeps the existing sentence; a reply that is not a run stays detail-less.
        assert_eq!(
            run_detail(&Reply::Error(json!({"error": {"code": -32603}}))).as_deref(),
            Some("jsonrpc error -32603")
        );
        assert_eq!(run_detail(&result("not json")), None);
    }

    /// A restart replay answers `unknown` with no exit fact. The transport still answered, so `ok`
    /// stays the transport fact; the device's verdict is the separate `unknown_result` pair.
    #[test]
    fn an_unknown_run_answer_yields_the_unknown_result_verdict() {
        let replay = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","state":"unknown","replayed":true}"# }],
                "structuredContent": { "id": "r", "state": "unknown", "replayed": true },
                "isError": false,
            },
        }));
        assert_eq!(
            run_verdict(&replay),
            Some(("unknown_result", "not confirmed"))
        );
        // An error envelope names no run body and so names no verdict either.
        assert_eq!(
            run_verdict(&Reply::Error(json!({"error": {"code": -32603}}))),
            None
        );
    }

    /// Malformed text and a string shaped like an exit are not observed facts: neither may borrow
    /// a success word from the answer. The transport's `ok` is untouched by the verdict.
    #[test]
    fn a_malformed_run_answer_is_unknown_not_success() {
        let malformed_text = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": "the command may have run" }],
                "structuredContent": { "id": "r", "state": "unknown", "replayed": true },
            },
        }));
        assert_eq!(
            run_verdict(&malformed_text),
            Some(("unknown_result", "not confirmed"))
        );
        // The device did not mark this a tool failure, so the transport's `ok` is still true while
        // the verdict says the result is unconfirmed: the two facts are deliberately independent.
        assert!(tool_failure(&malformed_text, Some("runs.exec")).is_none());

        let string_exit = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","exit_code":"0"}"# }],
            },
        }));
        assert_eq!(
            run_verdict(&string_exit),
            Some(("unknown_result", "not confirmed"))
        );
    }

    /// Another tool's answer never carries the run pair, not even when its text parses as JSON.
    #[test]
    fn a_non_runs_tool_answer_has_no_verdict_fields() {
        let files_read = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": "line one\nline two" }],
                "isError": false,
            },
        }));
        assert_eq!(run_verdict(&files_read), None);

        let structured_other = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": "ignored" }],
                "structuredContent": { "path": "/tmp/f", "lines": 2 },
            },
        }));
        assert_eq!(run_verdict(&structured_other), None);
    }

    /// An observed exit is the only success fact; its phrase is closed and bounded, never answer
    /// text. `NO_ERROR_KIND` is the sentinel the live frame turns into an absent key.
    #[test]
    fn run_verdict_maps_an_observed_exit_to_a_bounded_outcome_phrase() {
        let run = |exit: Value| {
            Reply::Result(json!({
                "result": {
                    "content": [{ "type": "text", "text": "ignored" }],
                    "structuredContent": { "id": "r", "exit_code": exit },
                },
            }))
        };
        assert_eq!(run_verdict(&run(json!(0))), Some((NO_ERROR_KIND, "exit 0")));
        assert_eq!(
            run_verdict(&run(json!(7))),
            Some(("executed_failure", "exit 7"))
        );
        // Outside the bounded phrase family the fixed spelling still names the observed fact.
        assert_eq!(
            run_verdict(&run(json!(70_000))),
            Some(("executed_failure", "exit non-zero"))
        );
        // A named state without an exit fact is never upgraded to success by its own spelling.
        let no_exit = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","state":"succeeded"}"# }],
            },
        }));
        assert_eq!(
            run_verdict(&no_exit),
            Some(("unknown_result", "not confirmed"))
        );
    }

    #[test]
    fn a_run_carries_its_exit_facts_and_output_tail_as_evidence() {
        let result = |text: &str| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"content": [{"type": "text", "text": text}]},
            }))
        };
        let evidence = run_evidence(&result(
            r#"{"id":"r-1","exit_code":3,"timed_out":false,"stdout":"boom\n","stderr":""}"#,
        ))
        .expect("a run answer parses");
        assert_eq!(evidence.exit_code, Some(3));
        assert_eq!(evidence.timed_out, Some(false));
        assert_eq!(evidence.tail.as_deref(), Some("boom\n"));

        // A run that printed nothing is still a fact: its exit code is what the panel says.
        let quiet = run_evidence(&result(
            r#"{"id":"r-2","exit_code":null,"timed_out":true,"stdout":"","stderr":""}"#,
        ))
        .expect("a run answer parses");
        assert_eq!(quiet.exit_code, None);
        assert_eq!(quiet.timed_out, Some(true));
        assert_eq!(quiet.tail, None);

        // A device error carries no run body, and a message is bounded for one row.
        assert!(run_evidence(&Reply::Error(json!({"error": {"code": -32001}}))).is_none());
        assert_eq!(bounded_detail(&"x".repeat(100)), "x".repeat(64));
    }
}
