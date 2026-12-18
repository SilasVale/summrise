//! O10: a synchronous `runs.exec` honours the target-side call control (deadline/cancel) and
//! kills its process group; an asynchronous (`wait: false`) run is not bound to the caller's
//! control and keeps running after the call returns and after a cancel.

#![cfg(unix)]

use super::*;
use std::sync::Arc;
use std::time::Duration;

fn fixture_with_live(label: &str) -> (TempDir, Runs, Arc<crate::runs_live::LiveRuns>) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    let root = dir.join("root");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    fs::create_dir_all(&root).expect("the files root is creatable");
    let live = Arc::new(crate::runs_live::LiveRuns::new());
    let runs = Runs::with_live(&data, &root, Limits::default(), Arc::clone(&live));
    (dir, runs, live)
}

fn sleeper(script: &str) -> ExecRequest {
    ExecRequest {
        command: "sh".to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        ..ExecRequest::default()
    }
}

fn control() -> crate::remote::CallControl {
    crate::remote::CallControl::new(u64::try_from(crate::http::now_ms()).unwrap_or(0) + 60_000)
}

#[test]
fn a_cancelled_synchronous_run_kills_its_group_and_reports_cancelled() {
    let (_dir, runs, live) = fixture_with_live("runs-cancel-sync");
    let control = control();
    let cancel = control.clone();
    let started = std::time::Instant::now();
    let worker = std::thread::spawn(move || {
        runs.exec_with_key_cancellable(sleeper("sleep 30"), Some(control))
    });
    // Give the child time to spawn, then cancel while it sleeps.
    std::thread::sleep(Duration::from_millis(300));
    cancel.cancel(crate::remote::CancelReason::CallerCancelled);
    let outcome = worker.join().expect("the worker thread finishes");
    let ExecOutcome::Completed(result) = outcome.expect("a cancelled run still answers") else {
        panic!("a synchronous run returns its result");
    };
    assert!(result.cancelled, "the result names the cancellation");
    assert!(
        result.exit_code.is_none(),
        "the process group was killed, not exited: {:?}",
        result.exit_code
    );
    assert!(!result.timed_out, "a cancel is not a timeout");
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "the 30 s sleep was killed promptly: {:?}",
        started.elapsed()
    );
    let page = live.page(&result.id, 0).expect("the live run is retained");
    assert_eq!(
        page.state,
        crate::runs_live::RunState::Cancelled,
        "the target's live state records the cancel"
    );
}

#[test]
fn an_already_cancelled_control_refuses_before_spawning() {
    let (_dir, runs, live) = fixture_with_live("runs-cancel-pre");
    let control = control();
    control.cancel(crate::remote::CancelReason::Deadline);
    let outcome = runs.exec_with_key_cancellable(sleeper("sleep 30"), Some(control));
    assert!(
        matches!(outcome, Err(RunsError::Cancelled)),
        "nothing is spawned after the deadline already passed"
    );
    assert!(
        live.page("anything", 0).is_none(),
        "no live run was created by the refused call"
    );
}

#[test]
fn an_async_run_keeps_running_after_the_call_and_a_cancel() {
    let (_dir, runs, live) = fixture_with_live("runs-async-cancel");
    let control = control();
    let mut request = sleeper("sleep 1; printf done");
    request.wait = Some(false);
    let outcome = runs
        .exec_with_key_cancellable(request, Some(control.clone()))
        .expect("the async run is accepted");
    let ExecOutcome::Accepted { id } = outcome else {
        panic!("a wait:false call answers with the run id before reaping");
    };
    // The caller goes away: the async run is not bound to its control and must still finish.
    control.cancel(crate::remote::CancelReason::CallerDisconnected);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(page) = live.page(&id, 0) {
            if let crate::runs_live::RunState::Succeeded(0) = page.state {
                let page = live.page(&id, 0).expect("retained");
                assert!(
                    String::from_utf8_lossy(&page.output).contains("done"),
                    "the async run captured its output"
                );
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the async run finishes despite the cancel"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
