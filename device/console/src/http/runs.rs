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
