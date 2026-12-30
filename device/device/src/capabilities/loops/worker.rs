//! The background loop worker: run one record's captured `repro.actions` serially, iteration after
//! iteration, evaluating `expect`, recording bounded per-iteration results and stopping gracefully
//! on `loops.stop`, the operator's global pause/Stop AI Work, a failed iteration with
//! `stop_on_failure`, or the time budget.
//!
//! The worker holds no lock while an action runs: it asks the driver, which goes through the
//! ordinary tool dispatch (including that call's own audit pair). After each iteration it persists
//! the report so a crash/restart leaves an `interrupted` loop with the iterations that finished.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::capabilities::records::ReproAction;

use super::store::{Finish, Loops};
use super::wire::{ActionLog, IterationLog};
use super::{
    bound_bytes, failure_preview, LoopActionResult, LoopDriver, LoopExecMeta, FAILURE_PREVIEW_BYTES,
};

/// Everything the worker needs to run one started loop.
pub(crate) struct WorkerJob {
    pub loop_id: String,
    pub actions: Vec<ReproAction>,
    pub workspace_root: String,
    pub iterations: u64,
    pub interval_ms: u64,
    pub stop_on_failure: bool,
    pub max_duration_ms: u64,
    pub started_at_ms: i64,
    pub task_id: Option<String>,
    pub stop: Arc<AtomicBool>,
}

/// Run the loop to a terminal state (never panics the process on a tool failure).
pub(crate) async fn run_loop(loops: Arc<Loops>, driver: Arc<dyn LoopDriver>, job: WorkerJob) {
    let mut completed: u64 = 0;
    let mut failures: u64 = 0;
    let mut failed_iteration: Option<u64> = None;
    let mut last_error: Option<String> = None;
    let mut failure_preview_text: Option<String> = None;
    let mut iterations_log: Vec<IterationLog> = Vec::new();
    let deadline = job.started_at_ms.saturating_add(job.max_duration_ms as i64);
    let mut final_state = "ok";
    let mut stop_reason: Option<String> = None;

    'outer: for iteration in 1..=job.iterations {
        let stopped_now = || -> Option<&'static str> {
            if job.stop.load(Ordering::SeqCst) {
                Some("stop_requested")
            } else if driver.globally_stopped() {
                Some("operator_stopped")
            } else {
                None
            }
        };
        if let Some(reason) = stopped_now() {
            final_state = "stopped";
            stop_reason = Some(reason.to_owned());
            break 'outer;
        }
        let now = crate::http::now_ms();
        if now >= deadline {
            final_state = "failed";
            stop_reason = Some("max_duration".to_owned());
            last_error = Some(format!(
                "the loop reached max_duration_ms ({} ms) after {} of {} iterations",
                job.max_duration_ms, completed, job.iterations
            ));
            break 'outer;
        }
        loops.note_iteration_started(&job.loop_id, iteration);
        let started = crate::http::now_ms();
        let mut actions_log: Vec<ActionLog> = Vec::new();
        let mut ok = true;
        let mut iteration_error: Option<String> = None;
        let mut iteration_preview: Option<String> = None;

        for action in &job.actions {
            if let Some(reason) = stopped_now() {
                final_state = "stopped";
                stop_reason = Some(reason.to_owned());
                break 'outer;
            }
            let result = driver
                .execute(
                    action.clone(),
                    LoopExecMeta {
                        loop_id: job.loop_id.clone(),
                        task_id: job.task_id.clone(),
                        iteration,
                        workspace_root: job.workspace_root.clone(),
                    },
                )
                .await;
            let check = check_expect(action, &result);
            let passed = check.is_ok();
            let error = check
                .err()
                .map(|message| bound_bytes(&message, FAILURE_PREVIEW_BYTES));
            actions_log.push(ActionLog {
                tool: action.tool.clone(),
                outcome: if passed { "ok" } else { "failed" }.to_owned(),
                exit_code: result.exit_code,
                run_id: result.run_id.clone(),
                error: error.clone(),
            });
            if !passed {
                ok = false;
                let detail = error.clone().unwrap_or_default();
                iteration_error = Some(format!(
                    "iteration {iteration}: action {} failed: {detail}",
                    action.tool
                ));
                iteration_preview = Some(failure_preview(&failure_text(&result, &detail)));
                break;
            }
        }

        let ended = crate::http::now_ms();
        let duration_ms = ended.saturating_sub(started).max(0) as u64;
        if ok {
            completed += 1;
        } else {
            failures += 1;
            if failed_iteration.is_none() {
                failed_iteration = Some(iteration);
            }
            last_error = iteration_error;
            failure_preview_text = iteration_preview.clone();
        }
        let log = IterationLog {
            iteration,
            started_at_ms: started,
            duration_ms,
            ok,
            actions: actions_log,
            failure_preview: iteration_preview,
        };
        iterations_log.push(log.clone());
        loops.record_iteration(
            &job.loop_id,
            log,
            completed,
            failures,
            failed_iteration,
            last_error.clone(),
            failure_preview_text.clone(),
        );
        if !ok && job.stop_on_failure {
            final_state = "failed";
            stop_reason = Some("failed".to_owned());
            break 'outer;
        }
        if iteration < job.iterations {
            let mut remaining = job.interval_ms;
            while remaining > 0 {
                if let Some(reason) = stopped_now() {
                    final_state = "stopped";
                    stop_reason = Some(reason.to_owned());
                    break 'outer;
                }
                let step = remaining.min(50);
                tokio::time::sleep(std::time::Duration::from_millis(step)).await;
                remaining -= step;
            }
        }
    }

    if final_state == "ok" && failures > 0 {
        final_state = "failed";
        if stop_reason.is_none() {
            stop_reason = Some("failed".to_owned());
        }
    }
    let ended = crate::http::now_ms();
    loops.finish(
        &job.loop_id,
        Finish {
            state: final_state.to_owned(),
            completed_iterations: completed,
            failures,
            failed_iteration,
            last_error,
            failure_preview: failure_preview_text,
            iterations_log,
            ended_at_ms: ended,
            stop_reason,
        },
    );
}

/// Evaluate one action's result against its expectation. An omitted/empty expectation means "the
/// call succeeded and (for `runs.exec`) exited 0"; a written expectation requires each present
/// field and, for a tool that produced no result at all (a refusal before execution), still fails.
pub(crate) fn check_expect(action: &ReproAction, result: &LoopActionResult) -> Result<(), String> {
    let expect = action.expect.as_ref().filter(|expect| !expect.is_empty());
    let Some(expect) = expect else {
        return if result.executed_ok {
            Ok(())
        } else if let Some(code) = result.exit_code {
            Err(format!("expected the run to exit 0, got exit_code {code}"))
        } else {
            Err(result
                .error
                .clone()
                .unwrap_or_else(|| "the action call failed".to_owned()))
        };
    };
    let produced = result.call_ok || result.exit_code.is_some();
    if !produced {
        return Err(result
            .error
            .clone()
            .unwrap_or_else(|| "the action call failed before producing a result".to_owned()));
    }
    let mut problems: Vec<String> = Vec::new();
    if let Some(expected) = expect.exit_code {
        match result.exit_code {
            Some(actual) if actual == expected => {}
            Some(actual) => problems.push(format!("expected exit_code {expected}, got {actual}")),
            None => problems.push(format!(
                "expected exit_code {expected}, but the action has no exit code"
            )),
        }
    }
    if let Some(pattern) = &expect.output_matches {
        match super::super::records::regex_lite::Pattern::compile(pattern) {
            Ok(compiled) => {
                if !compiled.is_match(&result.output) {
                    problems.push(format!("output did not match /{pattern}/"));
                }
            }
            Err(error) => problems.push(format!("pattern /{pattern}/ does not compile: {error}")),
        }
    }
    if let Some(pattern) = &expect.output_not_matches {
        match super::super::records::regex_lite::Pattern::compile(pattern) {
            Ok(compiled) => {
                if compiled.is_match(&result.output) {
                    problems.push(format!("output matched forbidden /{pattern}/"));
                }
            }
            Err(error) => problems.push(format!("pattern /{pattern}/ does not compile: {error}")),
        }
    }
    if expect.ok == Some(true) && !result.executed_ok {
        problems.push(match result.exit_code {
            Some(code) if code != 0 => format!("expected ok:true, but the run exited {code}"),
            _ => result
                .error
                .clone()
                .unwrap_or_else(|| "expected ok:true, but the call failed".to_owned()),
        });
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// The bounded preview text for a failed action: the error sentence, the exit code and (bounded
/// by `failure_preview` at the call site) the head of the output.
fn failure_text(result: &LoopActionResult, error: &str) -> String {
    let mut text = String::new();
    if !error.is_empty() {
        text.push_str(error);
    }
    if let Some(code) = result.exit_code {
        if !error.contains("exit_code") {
            if !text.is_empty() {
                text.push_str("; ");
            }
            text.push_str(&format!("exit_code={code}"));
        }
    }
    if !result.output.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("output:\n");
        text.push_str(&result.output);
    }
    if text.is_empty() {
        text.push_str("the action did not meet its expectation");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::records::ReproExpect;

    fn action(expect: Option<ReproExpect>) -> ReproAction {
        ReproAction {
            tool: "runs.exec".to_owned(),
            arguments: serde_json::Map::new(),
            expect,
        }
    }

    fn result(exit: Option<i32>, ok: bool, output: &str) -> LoopActionResult {
        LoopActionResult {
            call_ok: ok,
            executed_ok: ok && exit == Some(0),
            exit_code: exit,
            run_id: None,
            output: output.to_owned(),
            error: if ok {
                None
            } else {
                Some("the run failed".to_owned())
            },
        }
    }

    #[test]
    fn default_expectation_requires_success_and_exit_zero() {
        assert!(check_expect(&action(None), &result(Some(0), true, "ok")).is_ok());
        assert!(check_expect(&action(None), &result(Some(1), false, "bad")).is_err());
        let failed_call = LoopActionResult::default();
        assert!(check_expect(&action(None), &failed_call).is_err());
    }

    #[test]
    fn written_expectations_are_all_required() {
        let expect = ReproExpect {
            exit_code: Some(1),
            output_matches: Some("FAIL\\s+\\d+".to_owned()),
            output_not_matches: Some("PASS".to_owned()),
            ok: None,
        };
        assert!(check_expect(
            &action(Some(expect.clone())),
            &result(Some(1), false, "FAIL 3")
        )
        .is_ok());
        assert!(check_expect(
            &action(Some(expect.clone())),
            &result(Some(2), false, "FAIL 3")
        )
        .is_err());
        assert!(check_expect(
            &action(Some(expect.clone())),
            &result(Some(1), false, "PASS")
        )
        .is_err());
        let ok_expect = ReproExpect {
            exit_code: None,
            output_matches: None,
            output_not_matches: None,
            ok: Some(true),
        };
        assert!(check_expect(&action(Some(ok_expect.clone())), &result(Some(0), true, "")).is_ok());
        assert!(check_expect(&action(Some(ok_expect)), &result(Some(1), false, "")).is_err());
    }
}
