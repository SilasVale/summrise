//! Unit tests for the repro-loop registry and worker: the one-running-loop rule, stop and
//! terminal idempotency, key replay/conflict, restart-to-`interrupted` (never resumed), the
//! bounded report file, and the worker's serial iteration/expect/stop semantics with a scripted
//! driver (the real driver is covered end to end in `mcp::tests`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::store::{Finish, Loops, StartError, StartRequest};
use super::wire::{ActionLog, IterationLog};
use super::worker::{run_loop, WorkerJob};
use super::{
    actions_hash, bound_bytes, failure_preview, LoopActionResult, LoopDriver, LoopExecMeta,
    LoopFuture, LoopRefusal, FAILURE_PREVIEW_BYTES,
};
use crate::capabilities::records::{ReproAction, ReproExpect};
use crate::test_support::TempDir;

const PREFIX: &str = "0123456789abcdef";

fn action(tool: &str, expect: Option<ReproExpect>) -> ReproAction {
    ReproAction {
        tool: tool.to_owned(),
        arguments: serde_json::Map::new(),
        expect,
    }
}

fn expect_exit(code: i32) -> Option<ReproExpect> {
    Some(ReproExpect {
        exit_code: Some(code),
        output_matches: None,
        output_not_matches: None,
        ok: None,
    })
}

fn start_request(record_id: &str, started_at_ms: i64) -> StartRequest {
    StartRequest {
        record_id: record_id.to_owned(),
        record_revision: 1,
        record_title: "a record".to_owned(),
        actions_hash: "actions-hash".to_owned(),
        actions_count: 1,
        iterations: 2,
        interval_ms: 0,
        stop_on_failure: true,
        max_duration_ms: 60_000,
        started_at_ms,
        started_by: "install".to_owned(),
        task_id: Some("task-0123456789abcdef-boot1-1".to_owned()),
        key: None,
        key_hash: None,
        signature: "sig".to_owned(),
    }
}

fn finish_ok(loops: &Loops, loop_id: &str, at_ms: i64) {
    loops.finish(
        loop_id,
        Finish {
            state: "ok".to_owned(),
            completed_iterations: 2,
            failures: 0,
            failed_iteration: None,
            last_error: None,
            failure_preview: None,
            iterations_log: vec![IterationLog {
                iteration: 2,
                started_at_ms: at_ms - 1,
                duration_ms: 1,
                ok: true,
                actions: vec![ActionLog {
                    tool: "runs.exec".to_owned(),
                    outcome: "ok".to_owned(),
                    exit_code: Some(0),
                    run_id: Some("run-1".to_owned()),
                    error: None,
                }],
                failure_preview: None,
            }],
            ended_at_ms: at_ms,
            stop_reason: None,
        },
    );
}

struct ScriptedDriver {
    outcomes: Mutex<VecDeque<LoopActionResult>>,
    global: AtomicBool,
    executed: Mutex<Vec<(String, u64)>>,
}

impl ScriptedDriver {
    fn new(outcomes: Vec<LoopActionResult>) -> Self {
        ScriptedDriver {
            outcomes: Mutex::new(outcomes.into()),
            global: AtomicBool::new(false),
            executed: Mutex::new(Vec::new()),
        }
    }

    fn executed(&self) -> Vec<(String, u64)> {
        self.executed.lock().unwrap().clone()
    }
}

fn ok_result() -> LoopActionResult {
    LoopActionResult {
        call_ok: true,
        executed_ok: true,
        exit_code: Some(0),
        run_id: Some("run-ok".to_owned()),
        output: "ok".to_owned(),
        error: None,
    }
}

fn failed_result(code: i32, output: &str) -> LoopActionResult {
    LoopActionResult {
        call_ok: true,
        executed_ok: false,
        exit_code: Some(code),
        run_id: Some("run-fail".to_owned()),
        output: output.to_owned(),
        error: None,
    }
}

impl LoopDriver for ScriptedDriver {
    fn preflight(
        &self,
        _index: usize,
        _action: &ReproAction,
        _workspace_root: &str,
    ) -> Result<(), LoopRefusal> {
        Ok(())
    }

    fn execute(&self, action: ReproAction, meta: LoopExecMeta) -> LoopFuture {
        self.executed
            .lock()
            .unwrap()
            .push((action.tool.clone(), meta.iteration));
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(ok_result);
        Box::pin(async move { outcome })
    }

    fn globally_stopped(&self) -> bool {
        self.global.load(Ordering::SeqCst)
    }
}

async fn run_job(
    dir: &TempDir,
    driver: Arc<ScriptedDriver>,
    actions: Vec<ReproAction>,
    iterations: u64,
    stop_on_failure: bool,
    started_at_ms: i64,
    max_duration_ms: u64,
) -> (Arc<Loops>, String) {
    let loops = Arc::new(Loops::new(dir.as_ref(), "boot1", PREFIX));
    let mut request = start_request("rec-1", started_at_ms);
    request.iterations = iterations;
    request.stop_on_failure = stop_on_failure;
    request.max_duration_ms = max_duration_ms;
    request.actions_hash = actions_hash(&actions);
    request.actions_count = actions.len() as u64;
    let outcome = loops.start(request).expect("start");
    let stop = outcome.stop.expect("a fresh start carries a stop flag");
    let loop_id = outcome.report.loop_id.clone();
    let job = WorkerJob {
        loop_id: loop_id.clone(),
        actions,
        workspace_root: "workspace".to_owned(),
        iterations,
        interval_ms: 0,
        stop_on_failure,
        max_duration_ms,
        started_at_ms,
        task_id: Some("task-0123456789abcdef-boot1-1".to_owned()),
        stop,
    };
    run_loop(loops.clone(), driver, job).await;
    (loops, loop_id)
}

// ---------------------------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------------------------

#[test]
fn start_lists_one_running_loop_and_finish_releases_the_slot() {
    let dir = TempDir::new("loops-registry");
    let loops = Loops::new(dir.as_ref(), "boot1", PREFIX);
    let started = loops.start(start_request("rec-a", 1_000)).expect("start");
    assert!(started.fresh);
    assert_eq!(started.report.state, "running");
    assert_eq!(started.report.started_by, "install");
    assert_eq!(
        started.report.task_id.as_deref(),
        Some("task-0123456789abcdef-boot1-1")
    );
    assert!(started.stop.is_some());
    assert!(started
        .report
        .loop_id
        .starts_with("loop-0123456789abcdef-boot1-"));

    // One running loop per device.
    match loops.start(start_request("rec-b", 2_000)) {
        Err(StartError::AlreadyRunning { loop_id }) => assert_eq!(loop_id, started.report.loop_id),
        other => panic!("expected AlreadyRunning, got {other:?}"),
    }

    let evidence = loops.evidence_for("rec-a");
    assert_eq!(evidence.last_loop_state, None);
    assert!(evidence.active_loop.is_some(), "a running loop is derived");
    assert!(evidence.last_loop.is_none());

    finish_ok(&loops, &started.report.loop_id, 3_000);
    let evidence = loops.evidence_for("rec-a");
    assert_eq!(evidence.last_loop_state.as_deref(), Some("ok"));
    assert_eq!(evidence.last_loop_at_ms, Some(3_000));
    assert!(evidence.active_loop.is_none());
    let last = evidence.last_loop.expect("last_loop object");
    assert_eq!(last["state"], "ok");
    assert_eq!(last["loop_id"], started.report.loop_id);
    // Another record's evidence is independent.
    assert_eq!(loops.evidence_for("rec-b").last_loop_state, None);

    // The slot is free again; a new loop gets a new id and is listed newest first.
    let second = loops
        .start(start_request("rec-b", 4_000))
        .expect("second start");
    assert_ne!(second.report.loop_id, started.report.loop_id);
    finish_ok(&loops, &second.report.loop_id, 5_000);
    let listed = loops.list(10);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].loop_id, second.report.loop_id);
    assert_eq!(listed[1].loop_id, started.report.loop_id);
    assert_eq!(loops.list(1).len(), 1);
}

#[tokio::test]
async fn stop_request_is_idempotent_and_terminal_loops_are_unchanged() {
    let dir = TempDir::new("loops-stop");
    let loops = Loops::new(dir.as_ref(), "boot1", PREFIX);
    let started = loops.start(start_request("rec-a", 1_000)).expect("start");
    let id = started.report.loop_id.clone();
    let (report, requested) = loops.request_stop(&id).expect("stop running");
    assert!(requested);
    assert_eq!(
        report.state, "running",
        "stop is a request, not a state change"
    );
    assert!(started.stop.as_ref().unwrap().load(Ordering::SeqCst));
    // A second stop on the running loop is still a request of the same flag.
    assert!(loops.request_stop(&id).expect("stop again").1);
    assert!(matches!(
        loops.request_stop("loop-missing"),
        Err(super::tools::LoopNotFound)
    ));
    finish_ok(&loops, &id, 2_000);
    let (report, requested) = loops.request_stop(&id).expect("stop terminal");
    assert!(
        !requested,
        "a terminal loop is returned unchanged, not stopped"
    );
    assert_eq!(report.state, "ok");
    assert_eq!(
        loops.wait(&id, 0).await.expect("wait").state,
        "ok",
        "wait on a terminal loop returns at once"
    );
    assert!(matches!(
        loops.wait("loop-missing", 0).await,
        Err(super::tools::LoopNotFound)
    ));
}

#[test]
fn a_key_replays_the_same_loop_or_conflicts_on_different_parameters() {
    let dir = TempDir::new("loops-key");
    let loops = Loops::new(dir.as_ref(), "boot1", PREFIX);
    let mut request = start_request("rec-a", 1_000);
    request.key = Some("secret-loop-key-xyz".to_owned());
    request.key_hash = Some("hash-one".to_owned());
    request.signature = "sig-one".to_owned();
    let first = loops.start(request.clone()).expect("start");
    assert!(first.fresh);

    let replay = loops.start(request.clone()).expect("replay");
    assert!(!replay.fresh);
    assert_eq!(replay.report.loop_id, first.report.loop_id);
    assert!(
        replay.stop.is_none(),
        "a replay never starts a second worker"
    );
    assert_eq!(loops.list(10).len(), 1);

    let mut different = request.clone();
    different.signature = "sig-two".to_owned();
    match loops.start(different) {
        Err(StartError::KeyConflict { key }) => assert_eq!(key, "secret-loop-key-xyz"),
        other => panic!("expected KeyConflict, got {other:?}"),
    }

    // The raw key never reaches the file; only its hash does.
    let raw = std::fs::read_to_string(loops.path()).expect("report file");
    assert!(!raw.contains("secret-loop-key-xyz"), "raw key on disk");
    assert!(raw.contains("hash-one"));
    // A key replay is recognised after a restart too.
    finish_ok(&loops, &first.report.loop_id, 2_000);
    let reopened = Loops::new(dir.as_ref(), "boot2", PREFIX);
    let replay = reopened.start(request).expect("replay after restart");
    assert_eq!(replay.report.loop_id, first.report.loop_id);
    assert_eq!(replay.report.state, "ok");
}

#[test]
fn a_running_loop_is_marked_interrupted_on_restart_and_never_resumed() {
    let dir = TempDir::new("loops-restart");
    {
        let loops = Loops::new(dir.as_ref(), "boot1", PREFIX);
        let _ = loops.start(start_request("rec-a", 1_000)).expect("start");
        // Drop the registry while the loop is still `running`.
    }
    let reopened = Loops::new(dir.as_ref(), "boot2", PREFIX);
    let listed = reopened.list(10);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "interrupted");
    assert_eq!(listed[0].stop_reason.as_deref(), Some("restart"));
    assert!(listed[0].ended_at_ms.is_some());
    assert_eq!(listed[0].loop_id, "loop-0123456789abcdef-boot1-1");
    let evidence = reopened.evidence_for("rec-a");
    assert_eq!(evidence.last_loop_state.as_deref(), Some("interrupted"));
    assert!(
        evidence.active_loop.is_none(),
        "no loop runs after a restart"
    );
    // The slot is free: a new loop can start after a restart.
    let fresh = reopened
        .start(start_request("rec-a", 5_000))
        .expect("start after restart");
    assert!(fresh.fresh);
    // The interrupted marker is durable: another boot marks the loop that was running then as
    // interrupted too, never resurrecting either of them.
    drop(reopened);
    let again = Loops::new(dir.as_ref(), "boot3", PREFIX);
    let listed = again.list(10);
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|report| report.state == "interrupted"));
}

#[test]
fn reports_are_capped_by_count_and_oldest_loops_leave_first() {
    let dir = TempDir::new("loops-cap");
    let loops = Loops::with_limits(dir.as_ref(), "boot1", PREFIX, 3, 1024 * 1024);
    let mut ids = Vec::new();
    for n in 0..5u64 {
        let mut request = start_request("rec-a", 1_000 + n as i64 * 100);
        request.key = Some(format!("key-{n}"));
        request.key_hash = Some(format!("kh-{n}"));
        request.signature = format!("sig-{n}");
        let outcome = loops.start(request).expect("start");
        ids.push(outcome.report.loop_id.clone());
        finish_ok(&loops, &outcome.report.loop_id, 2_000 + n as i64 * 100);
    }
    let listed = loops.list(10);
    assert_eq!(listed.len(), 3);
    let listed_ids: Vec<String> = listed.into_iter().map(|r| r.loop_id).collect();
    assert_eq!(
        listed_ids,
        vec![ids[4].clone(), ids[3].clone(), ids[2].clone()]
    );
    // Keys of evicted loops are forgotten, so reusing one starts a fresh loop instead of
    // replaying an id that is no longer in the retained window.
    let mut reuse = start_request("rec-a", 9_000);
    reuse.key = Some("key-0".to_owned());
    reuse.key_hash = Some("kh-0".to_owned());
    reuse.signature = "sig-0".to_owned();
    let reused = loops.start(reuse).expect("reuse an evicted loop's key");
    assert!(
        reused.fresh,
        "an evicted key is forgotten, not a phantom replay"
    );
    assert_ne!(reused.report.loop_id, ids[0]);
    let raw = std::fs::read_to_string(loops.path()).expect("report file");
    assert!(raw.lines().count() <= 3, "the file holds at most the cap");
}

#[test]
fn a_byte_cap_drops_oldest_reports_and_truncates_an_oversized_iteration_log() {
    let dir = TempDir::new("loops-byte-cap");
    // Enough room for a few small reports, not for a many-iteration log.
    let loops = Loops::with_limits(dir.as_ref(), "boot1", PREFIX, 50, 900);
    let mut last_id = String::new();
    for n in 0..4u64 {
        let request = start_request("rec-a", 1_000 + n as i64 * 100);
        let outcome = loops.start(request).expect("start");
        last_id = outcome.report.loop_id.clone();
        loops.finish(
            &last_id,
            Finish {
                state: "ok".to_owned(),
                completed_iterations: 20,
                failures: 0,
                failed_iteration: None,
                last_error: None,
                failure_preview: Some("preview".to_owned()),
                iterations_log: (1..=20)
                    .map(|i| IterationLog {
                        iteration: i,
                        started_at_ms: 1_000,
                        duration_ms: 1,
                        ok: true,
                        actions: vec![ActionLog {
                            tool: "runs.exec".to_owned(),
                            outcome: "ok".to_owned(),
                            exit_code: Some(0),
                            run_id: Some(format!("run-{i}")),
                            error: None,
                        }],
                        failure_preview: None,
                    })
                    .collect(),
                ended_at_ms: 2_000,
                stop_reason: None,
            },
        );
    }
    // Whatever survived is within the cap and the newest report is kept (possibly truncated).
    let bytes = std::fs::metadata(loops.path()).expect("report file").len();
    assert!(bytes <= 900, "file is within the byte cap: {bytes}");
    let listed = loops.list(50);
    assert!(!listed.is_empty());
    assert_eq!(
        listed[0].loop_id, last_id,
        "the newest loop is never dropped"
    );
    assert!(
        listed[0].iterations_truncated,
        "an oversized iteration log is trimmed, not left over the cap"
    );
    assert!(listed[0].iterations_log.len() < 20);
    // The log stays consistent with the counters it summarises.
    assert_eq!(listed[0].completed_iterations, 20);
}

#[tokio::test]
async fn iteration_recording_updates_the_report_and_bounds_failure_text() {
    let dir = TempDir::new("loops-iteration");
    let loops = Loops::new(dir.as_ref(), "boot1", PREFIX);
    let started = loops.start(start_request("rec-a", 1_000)).expect("start");
    let id = started.report.loop_id.clone();
    loops.note_iteration_started(&id, 3);
    let long = "x".repeat(FAILURE_PREVIEW_BYTES * 3);
    loops.record_iteration(
        &id,
        IterationLog {
            iteration: 3,
            started_at_ms: 1_000,
            duration_ms: 5,
            ok: false,
            actions: Vec::new(),
            failure_preview: None,
        },
        2,
        1,
        Some(3),
        Some(long.clone()),
        Some(long),
    );
    let report = loops.wait(&id, 0).await.expect("wait");
    assert_eq!(report.current_iteration, 3);
    assert_eq!(report.completed_iterations, 2);
    assert_eq!(report.failures, 1);
    assert_eq!(report.failed_iteration, Some(3));
    let error = report.last_error.clone().expect("last error");
    let preview = report.failure_preview.clone().expect("preview");
    assert!(
        error.len() <= FAILURE_PREVIEW_BYTES,
        "last_error {}",
        error.len()
    );
    assert!(
        preview.len() <= FAILURE_PREVIEW_BYTES,
        "preview {}",
        preview.len()
    );
    assert!(error.ends_with('…'), "a cut is marked: {error:?}");
    assert!(report.iterations_log.len() == 1);
    // The failure is visible in the summary and evidence.
    let summary = report.summary_json();
    assert_eq!(summary["failed_iteration"], 3);
    assert_eq!(summary["state"], "running");
    assert_eq!(
        loops.evidence_for("rec-a").active_loop.unwrap()["loop_id"],
        id
    );
    finish_ok(&loops, &id, 2_000);
    let status = loops.evidence_json(&id).expect("evidence json");
    assert_eq!(status["state"], "ok");
}

// ---------------------------------------------------------------------------------------------
// Worker with a scripted driver
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn worker_runs_actions_serially_and_stops_on_the_first_failed_iteration() {
    let dir = TempDir::new("loops-worker-fail");
    let driver = Arc::new(ScriptedDriver::new(vec![
        ok_result(),
        failed_result(2, "boom"),
    ]));
    let actions = vec![action("runs.exec", expect_exit(0))];
    let (loops, loop_id) = run_job(
        &dir,
        driver.clone(),
        actions,
        5,
        true,
        crate::http::now_ms(),
        60_000,
    )
    .await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "failed");
    assert_eq!(report.completed_iterations, 1);
    assert_eq!(report.failures, 1);
    assert_eq!(report.failed_iteration, Some(2));
    assert_eq!(
        report.iterations_log.len(),
        2,
        "the failed iteration is logged"
    );
    assert_eq!(
        driver.executed(),
        vec![("runs.exec".to_owned(), 1), ("runs.exec".to_owned(), 2)],
        "the third iteration never runs"
    );
    let failure = &report.iterations_log[1];
    assert!(!failure.ok);
    assert_eq!(failure.actions[0].outcome, "failed");
    assert_eq!(failure.actions[0].exit_code, Some(2));
    let preview = report.failure_preview.expect("a failure preview");
    assert!(preview.contains("boom"), "{preview}");
    assert!(!preview.contains("x".repeat(100).as_str()));
    let evidence = loops.evidence_for("rec-1");
    assert_eq!(evidence.last_loop_state.as_deref(), Some("failed"));
    assert_eq!(evidence.active_loop, None);
}

#[tokio::test]
async fn worker_keeps_going_with_stop_on_failure_false_and_still_reports_failed() {
    let dir = TempDir::new("loops-worker-continue");
    let driver = Arc::new(ScriptedDriver::new(vec![
        failed_result(1, "first failed"),
        ok_result(),
        ok_result(),
    ]));
    let actions = vec![action("runs.exec", expect_exit(0))];
    let (loops, loop_id) = run_job(
        &dir,
        driver.clone(),
        actions,
        3,
        false,
        crate::http::now_ms(),
        60_000,
    )
    .await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(
        report.state, "failed",
        "a loop with any failure ends failed"
    );
    assert_eq!(report.completed_iterations, 2);
    assert_eq!(report.failures, 1);
    assert_eq!(report.failed_iteration, Some(1));
    assert_eq!(report.iterations_log.len(), 3);
    assert_eq!(driver.executed().len(), 3, "all iterations ran");
}

#[tokio::test]
async fn worker_runs_every_iteration_to_ok() {
    let dir = TempDir::new("loops-worker-ok");
    let driver = Arc::new(ScriptedDriver::new(vec![ok_result(), ok_result()]));
    let actions = vec![action("files.read", None)];
    let (loops, loop_id) = run_job(
        &dir,
        driver.clone(),
        actions,
        2,
        true,
        crate::http::now_ms(),
        60_000,
    )
    .await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "ok");
    assert_eq!(report.completed_iterations, 2);
    assert_eq!(report.failures, 0);
    assert_eq!(report.failed_iteration, None);
    assert_eq!(report.stop_reason, None);
    assert_eq!(report.iterations_log.len(), 2);
    assert!(report.iterations_log.iter().all(|log| log.ok));
    assert_eq!(report.last_error, None);
    assert_eq!(report.failure_preview, None);
    let evidence = loops.evidence_for("rec-1");
    assert_eq!(evidence.last_loop_state.as_deref(), Some("ok"));
}

#[tokio::test]
async fn worker_stops_between_actions_when_the_stop_flag_is_set() {
    let dir = TempDir::new("loops-worker-stop");
    let driver = Arc::new(ScriptedDriver::new(vec![ok_result()]));
    let actions = vec![action("runs.exec", None), action("files.read", None)];
    // Start a two-action loop and request the stop concurrently while the first iteration runs.
    let loops = Arc::new(Loops::new(dir.as_ref(), "boot1", PREFIX));
    let mut request = start_request("rec-1", crate::http::now_ms());
    request.iterations = 5;
    request.actions_hash = actions_hash(&actions);
    request.actions_count = actions.len() as u64;
    let outcome = loops.start(request).expect("start");
    let loop_id = outcome.report.loop_id.clone();
    let stop = outcome.stop.expect("stop flag");
    // The driver's first action returns immediately; set the flag before the job starts so the
    // loop stops before its first action (the strongest deterministic case).
    stop.store(true, Ordering::SeqCst);
    let job = WorkerJob {
        loop_id: loop_id.clone(),
        actions,
        workspace_root: "workspace".to_owned(),
        iterations: 5,
        interval_ms: 0,
        stop_on_failure: true,
        max_duration_ms: 60_000,
        started_at_ms: crate::http::now_ms(),
        task_id: None,
        stop,
    };
    run_loop(loops.clone(), driver.clone(), job).await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "stopped");
    assert_eq!(report.stop_reason.as_deref(), Some("stop_requested"));
    assert_eq!(report.completed_iterations, 0);
    assert!(driver.executed().is_empty(), "stopped before acting");
}

#[tokio::test]
async fn worker_stops_when_the_operator_pauses_or_stops_ai_work() {
    let dir = TempDir::new("loops-worker-global");
    let driver = Arc::new(ScriptedDriver::new(vec![]));
    driver.global.store(true, Ordering::SeqCst);
    let actions = vec![action("runs.exec", None)];
    let (loops, loop_id) = run_job(
        &dir,
        driver.clone(),
        actions,
        3,
        true,
        crate::http::now_ms(),
        60_000,
    )
    .await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "stopped");
    assert_eq!(report.stop_reason.as_deref(), Some("operator_stopped"));
    assert_eq!(report.completed_iterations, 0);
    assert!(driver.executed().is_empty());
}

#[tokio::test]
async fn worker_fails_when_the_time_budget_is_already_spent() {
    let dir = TempDir::new("loops-worker-budget");
    let driver = Arc::new(ScriptedDriver::new(vec![ok_result()]));
    let actions = vec![action("runs.exec", None)];
    let started = crate::http::now_ms() - 10_000;
    let (loops, loop_id) = run_job(&dir, driver.clone(), actions, 3, true, started, 1_000).await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "failed");
    assert_eq!(report.stop_reason.as_deref(), Some("max_duration"));
    assert_eq!(report.completed_iterations, 0);
    assert!(
        driver.executed().is_empty(),
        "no action runs past the budget"
    );
    assert!(report
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("max_duration_ms"));
}

#[tokio::test]
async fn worker_preview_is_bounded_and_keeps_the_head() {
    let dir = TempDir::new("loops-worker-preview");
    let driver = Arc::new(ScriptedDriver::new(vec![failed_result(
        1,
        &format!("start {} end", "y".repeat(4_000)),
    )]));
    let actions = vec![action("runs.exec", None)];
    let (loops, loop_id) = run_job(
        &dir,
        driver.clone(),
        actions,
        1,
        true,
        crate::http::now_ms(),
        60_000,
    )
    .await;
    let report = loops.wait(&loop_id, 0).await.expect("wait");
    assert_eq!(report.state, "failed");
    let preview = report.failure_preview.expect("preview");
    assert!(preview.len() <= FAILURE_PREVIEW_BYTES, "{}", preview.len());
    assert!(
        preview.starts_with("expected the run to exit 0, got exit_code 1"),
        "the head is kept: {preview:?}"
    );
    assert!(preview.ends_with('…'), "a cut is marked: {preview:?}");
    // The stored report never holds raw output beyond the bounded preview.
    let raw = std::fs::read_to_string(loops.path()).expect("report file");
    assert!(!raw.contains(&"y".repeat(2_000)));
}

#[test]
fn preview_and_byte_bounds_cut_on_character_boundaries() {
    let text = "界".repeat(2_000);
    let bounded = bound_bytes(&text, 100);
    assert!(bounded.len() <= 100, "{}", bounded.len());
    assert!(bounded.ends_with('…'));
    assert!(std::str::from_utf8(bounded.as_bytes()).is_ok());
    let long = format!("line one\nline two\n{}", "z".repeat(5_000));
    let preview = failure_preview(&long);
    assert!(preview.len() <= FAILURE_PREVIEW_BYTES, "{}", preview.len());
    assert!(preview.contains("line one"), "{preview:?}");
    // Control characters other than newline/tab never survive; a short text is untouched.
    let short = failure_preview("plain failure");
    assert_eq!(short, "plain failure");
    let noisy = failure_preview("a\u{0007}b\nc\td");
    assert!(!noisy.contains('\u{0007}'), "{noisy:?}");
}

#[test]
fn check_expect_semantics_cover_defaults_written_regexes_and_refusals() {
    // (The worker's own unit tests also cover this; kept here as the public contract.)
    let ok = LoopActionResult {
        call_ok: true,
        executed_ok: true,
        exit_code: Some(0),
        run_id: None,
        output: "hello world".to_owned(),
        error: None,
    };
    let refused = LoopActionResult {
        call_ok: false,
        executed_ok: false,
        exit_code: None,
        run_id: None,
        output: String::new(),
        error: Some("tool refused".to_owned()),
    };
    assert!(super::worker::check_expect(&action("runs.exec", None), &ok).is_ok());
    assert!(super::worker::check_expect(&action("runs.exec", None), &refused).is_err());
    let regex = action(
        "runs.exec",
        Some(ReproExpect {
            exit_code: None,
            output_matches: Some("HELLO".to_owned()),
            output_not_matches: Some("absent".to_owned()),
            ok: None,
        }),
    );
    assert!(super::worker::check_expect(&regex, &ok).is_ok());
    let bad = action(
        "runs.exec",
        Some(ReproExpect {
            exit_code: None,
            output_matches: Some("missing".to_owned()),
            output_not_matches: None,
            ok: None,
        }),
    );
    assert!(super::worker::check_expect(&bad, &ok).is_err());
    let json_shape = serde_json::to_value(super::wire::last_loop_json(&super::wire::LoopReport {
        loop_id: "loop-1".to_owned(),
        record_id: "rec-1".to_owned(),
        record_revision: 1,
        record_title: "t".to_owned(),
        actions_hash: "h".to_owned(),
        state: "ok".to_owned(),
        iterations: 1,
        completed_iterations: 1,
        current_iteration: 1,
        failures: 0,
        failed_iteration: None,
        last_error: None,
        started_at_ms: 1,
        ended_at_ms: Some(2),
        stop_reason: None,
        started_by: "install".to_owned(),
        task_id: None,
        interval_ms: 0,
        stop_on_failure: true,
        max_duration_ms: 1_000,
        actions_count: 1,
        iterations_log: Vec::new(),
        iterations_truncated: false,
        failure_preview: None,
        key_hash: None,
        request_signature: None,
    }))
    .unwrap();
    assert_eq!(json_shape["loop_id"], json!("loop-1"));
    assert_eq!(json_shape["state"], json!("ok"));
    assert!(
        json_shape.get("iterations_log").is_none(),
        "last_loop carries no log"
    );
}
