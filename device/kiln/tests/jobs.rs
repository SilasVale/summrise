use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Barrier;

#[cfg(unix)]
use std::path::Path;

use serde_json::{json, Value};
use summrise_kiln::{JobError, JobRecord, JobState, JobStore};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-jobs-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open(temp: &TempDir) -> JobStore {
    JobStore::open(&temp.0).unwrap()
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn record_path(temp: &TempDir, job_id: &str) -> PathBuf {
    temp.0.join("jobs").join(job_id).join("job.json")
}

fn lock_path(temp: &TempDir, project: &str) -> PathBuf {
    temp.0.join("locks").join(format!("{project}.lock"))
}

fn job_ids(temp: &TempDir) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(temp.0.join("jobs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    ids.sort();
    ids
}

#[cfg(unix)]
fn start_ticks(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[test]
fn create_returns_a_queued_job_with_an_opaque_bounded_id() {
    let temp = TempDir::new("create");
    let store = open(&temp);
    let record = store
        .create("cafebabe1234", "alpha", &args(&["build", "--release"]))
        .unwrap();

    assert_eq!(record.state, JobState::Queued);
    assert_eq!(record.request_id, "cafebabe1234");
    assert_eq!(record.project, "alpha");
    assert_eq!(record.job_id.len(), 33);
    assert!(record.job_id.starts_with('j'));
    assert!(record.job_id[1..]
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
    assert!(!record.job_id.contains("cafebabe1234"), "{}", record.job_id);
    assert_eq!(record.normalized_args_hash.len(), 64);
    assert!(record
        .normalized_args_hash
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    assert!(record.created_at > 0);
    assert!(record.started_at.is_none());
    assert!(record.finished_at.is_none());
    assert!(record.exit_code.is_none());
    assert!(record.summary.is_none());
    assert!(record.pid.is_none());
    assert!(record.pid_start_ticks.is_none());
}

#[test]
fn the_same_request_and_args_is_one_job_but_a_conflict_is_refused() {
    let temp = TempDir::new("idempotent");
    let store = open(&temp);
    let first = store
        .create("req-alpha-1", "alpha", &args(&["build"]))
        .unwrap();
    let again = store
        .create("req-alpha-1", "alpha", &args(&["build"]))
        .unwrap();
    assert_eq!(first.job_id, again.job_id);
    assert_eq!(job_ids(&temp), vec![first.job_id.clone()]);
    assert_eq!(store.get_by_request("req-alpha-1").unwrap().unwrap(), first);

    for (label, project, different) in [
        ("args", "alpha", args(&["build", "--debug"])),
        ("order", "alpha", args(&["--debug", "build"])),
        ("project", "beta", args(&["build"])),
    ] {
        let error = store
            .create("req-alpha-1", project, &different)
            .unwrap_err();
        assert_eq!(error.code(), "request_conflict", "{label}");
        assert_eq!(error, JobError::RequestConflict, "{label}");
    }

    assert_eq!(
        store.get(&first.job_id).unwrap().unwrap().state,
        JobState::Queued
    );
    assert_eq!(store.get_by_request("req-alpha-1").unwrap().unwrap(), first);
}

#[test]
fn a_reopened_store_reads_the_same_record_and_a_torn_record_fails_closed() {
    let temp = TempDir::new("restart");
    let record = {
        let store = open(&temp);
        store
            .create("req-restart", "alpha", &args(&["build"]))
            .unwrap()
    };

    let reopened = open(&temp);
    assert_eq!(reopened.get(&record.job_id).unwrap().unwrap(), record);
    assert_eq!(
        reopened.get_by_request("req-restart").unwrap().unwrap(),
        record
    );

    fs::write(record_path(&temp, &record.job_id), b"{\"job_id\":").unwrap();
    assert_eq!(reopened.get(&record.job_id).unwrap_err(), JobError::Corrupt);
    assert_eq!(
        reopened.get_by_request("req-restart").unwrap_err(),
        JobError::Corrupt
    );
    assert_eq!(
        reopened
            .create("req-restart", "alpha", &args(&["build"]))
            .unwrap_err(),
        JobError::Corrupt
    );
}

#[test]
fn a_project_lock_is_exclusive_and_names_its_holder() {
    let temp = TempDir::new("busy");
    let store = open(&temp);
    let holder = store.create("req-1", "alpha", &args(&["build"])).unwrap();

    let error = store
        .create("req-2", "alpha", &args(&["build"]))
        .unwrap_err();
    assert_eq!(error.code(), "busy");
    assert_eq!(
        error,
        JobError::Busy {
            job_id: holder.job_id.clone()
        }
    );

    let other = store.create("req-3", "beta", &args(&["build"])).unwrap();
    assert_eq!(other.state, JobState::Queued);
    assert_eq!(other.project, "beta");

    // The refused request left no record behind.
    assert!(store.get_by_request("req-2").unwrap().is_none());
    let mut expected = vec![holder.job_id.clone(), other.job_id.clone()];
    expected.sort();
    assert_eq!(job_ids(&temp), expected);
}

#[test]
fn concurrent_creates_for_one_project_produce_exactly_one_job() {
    let temp = TempDir::new("concurrent-create");
    let store = open(&temp);
    let barrier = Barrier::new(4);
    let outcomes: Vec<Result<JobRecord, JobError>> = std::thread::scope(|scope| {
        let store = &store;
        let barrier = &barrier;
        let handles: Vec<_> = (0..4)
            .map(|index| {
                scope.spawn(move || {
                    barrier.wait();
                    store.create(&format!("req-parallel-{index}"), "alpha", &args(&["build"]))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });

    let created: Vec<&JobRecord> = outcomes
        .iter()
        .filter_map(|outcome| outcome.as_ref().ok())
        .collect();
    let refused: Vec<&JobError> = outcomes
        .iter()
        .filter_map(|outcome| outcome.as_ref().err())
        .collect();
    // Exactly one create may win; the three losers must be busy, not Ok.
    assert_eq!(created.len(), 1, "{outcomes:?}");
    assert_eq!(refused.len(), outcomes.len() - 1, "{outcomes:?}");
    assert!(
        refused.iter().all(|error| error.code() == "busy"),
        "{outcomes:?}"
    );
    // Exactly one job directory exists, and it is the winner's.
    assert_eq!(job_ids(&temp), vec![created[0].job_id.clone()]);
    assert_eq!(created[0].state, JobState::Queued);
}

#[test]
fn concurrent_creates_for_one_request_do_not_orphan_a_lock() {
    let temp = TempDir::new("concurrent-request");
    let store = open(&temp);
    let barrier = Barrier::new(2);
    let outcomes: Vec<Result<JobRecord, JobError>> = std::thread::scope(|scope| {
        let store = &store;
        let barrier = &barrier;
        let handles: Vec<_> = ["alpha", "beta"]
            .map(|project| {
                scope.spawn(move || {
                    barrier.wait();
                    store.create("req-duplicate", project, &args(&["build"]))
                })
            })
            .into_iter()
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });

    let created: Vec<&JobRecord> = outcomes
        .iter()
        .filter_map(|outcome| outcome.as_ref().ok())
        .collect();
    let conflicts = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, Err(JobError::RequestConflict)))
        .count();
    assert!(!created.is_empty(), "{outcomes:?}");
    assert_eq!(created.len() + conflicts, outcomes.len(), "{outcomes:?}");
    assert!(created
        .iter()
        .all(|record| record.job_id == created[0].job_id));
    assert_eq!(job_ids(&temp), vec![created[0].job_id.clone()]);

    let record = store.get(&created[0].job_id).unwrap().unwrap();
    let losing_project = if record.project == "alpha" {
        "beta"
    } else {
        "alpha"
    };
    assert!(!lock_path(&temp, losing_project).exists());
    assert!(store
        .create("req-duplicate-next", losing_project, &args(&["build"]))
        .is_ok());
}

#[test]
fn concurrent_finish_and_set_running_never_resurrect_a_terminal_job() {
    let temp = TempDir::new("concurrent-finish");
    let store = open(&temp);
    for iteration in 0..32 {
        let request = format!("req-race-{iteration}");
        let job = store.create(&request, "alpha", &args(&["build"])).unwrap();
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            let store = &store;
            let barrier = &barrier;
            let job_id = &job.job_id;
            scope.spawn(move || {
                barrier.wait();
                match store.set_running(job_id, 4242, None) {
                    Ok(_) | Err(JobError::InvalidTransition { .. }) => {}
                    Err(other) => panic!("unexpected set_running failure: {other:?}"),
                }
            });
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..1_000 {
                    match store.finish(job_id, JobState::Succeeded, Some(0), None) {
                        Ok(_) => return,
                        Err(JobError::InvalidTransition { .. }) => std::thread::yield_now(),
                        Err(other) => panic!("unexpected finish failure: {other:?}"),
                    }
                }
                panic!("finish never reached a terminal state");
            });
        });
        let record = store.get(&job.job_id).unwrap().unwrap();
        assert!(
            record.state.is_terminal(),
            "iteration {iteration} left {:?}",
            record.state
        );
        assert_eq!(record.state, JobState::Succeeded, "iteration {iteration}");
    }
}

#[test]
fn a_stale_lock_is_replaced_once_its_job_is_gone_or_terminal() {
    let temp = TempDir::new("stale-lock");
    let store = open(&temp);
    let finished = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    store
        .finish(&finished.job_id, JobState::Cancelled, None, None)
        .unwrap();
    assert!(!lock_path(&temp, "alpha").exists());

    fs::write(
        lock_path(&temp, "alpha"),
        json!({"job_id": &finished.job_id, "pid": 1, "created_at": 0}).to_string(),
    )
    .unwrap();
    let next = store.create("req-2", "alpha", &args(&["build"])).unwrap();
    assert_ne!(next.job_id, finished.job_id);

    store
        .finish(&next.job_id, JobState::Failed, Some(1), None)
        .unwrap();
    let missing = "j00000000000000000000000000000000";
    fs::write(
        lock_path(&temp, "alpha"),
        json!({"job_id": missing, "pid": 1, "created_at": 0}).to_string(),
    )
    .unwrap();
    let third = store.create("req-3", "alpha", &args(&["build"])).unwrap();
    assert_ne!(third.job_id, next.job_id);
}

#[test]
fn a_fresh_lock_without_a_record_is_a_live_claim_within_the_grace_window() {
    let temp = TempDir::new("fresh-lock-grace");
    let store = open(&temp);
    // A valid job id that has no record in this store: it names the holder of
    // the lock we are about to plant, standing in for the window between
    // claiming a lock and writing its record.
    let holder = open(&TempDir::new("fresh-lock-holder-source"))
        .create("req-holder", "elsewhere", &args(&["build"]))
        .unwrap();
    let missing = &holder.job_id;
    assert!(store.get(missing).unwrap().is_none());

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    fs::write(
        lock_path(&temp, "alpha"),
        json!({"job_id": missing, "pid": 1, "created_at": now}).to_string(),
    )
    .unwrap();

    let error = store
        .create("req-blocked", "alpha", &args(&["build"]))
        .unwrap_err();
    assert_eq!(
        error,
        JobError::Busy {
            job_id: missing.clone()
        },
        "a just-created lock with no record must still claim the project"
    );
    assert!(store.get_by_request("req-blocked").unwrap().is_none());
    assert_eq!(job_ids(&temp), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_create_that_fails_after_acquiring_releases_the_lock() {
    let temp = TempDir::new("release-on-failure");
    let store = open(&temp);
    let record = store
        .create("req-fail", "alpha", &args(&["build"]))
        .unwrap();
    store
        .transition(&record.job_id, JobState::Cancelled)
        .unwrap();
    assert!(!lock_path(&temp, "alpha").exists());

    let job_directory = temp.0.join("jobs").join(&record.job_id);
    fs::remove_dir_all(&job_directory).unwrap();
    std::os::unix::fs::symlink(temp.0.join("missing-target"), &job_directory).unwrap();

    let error = store
        .create("req-fail", "alpha", &args(&["build"]))
        .unwrap_err();
    assert_eq!(error.code(), "io");
    assert!(!lock_path(&temp, "alpha").exists());
    assert!(store.get(&record.job_id).unwrap().is_none());
    assert!(store.create("req-next", "alpha", &args(&["build"])).is_ok());
}

#[test]
fn concurrent_cancel_and_set_running_never_resurrect_a_terminal_job() {
    let temp = TempDir::new("concurrent-cancel");
    let store = open(&temp);
    for iteration in 0..32 {
        let request = format!("req-cancel-race-{iteration}");
        let job = store.create(&request, "alpha", &args(&["build"])).unwrap();
        // Cancellation in production hits a running job: exercise the real
        // Running -> Cancelled path, not a Queued -> Succeeded shortcut.
        store.set_running(&job.job_id, 4242, None).unwrap();
        assert_eq!(
            store.get(&job.job_id).unwrap().unwrap().state,
            JobState::Running
        );

        let barrier = Barrier::new(2);
        // The cancel thread announces that the terminal state is durable; after that
        // announcement every set_running attempt must be refused. The racer counts both outcomes
        // so a test that accidentally stops racing cannot pass by observing nothing.
        let terminal = AtomicBool::new(false);
        let racer_successes = AtomicUsize::new(0);
        let refusals_after_cancel = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let store = &store;
            let barrier = &barrier;
            let terminal = &terminal;
            let racer_successes = &racer_successes;
            let refusals_after_cancel = &refusals_after_cancel;
            let job_id = &job.job_id;
            scope.spawn(move || {
                barrier.wait();
                match store.transition(job_id, JobState::Cancelled) {
                    Ok(_) => terminal.store(true, Ordering::SeqCst),
                    Err(other) => panic!("unexpected cancel failure: {other:?}"),
                }
            });
            scope.spawn(move || {
                barrier.wait();
                // A late claimant must never move a cancelled job back to Running. Attempts that
                // win the race before cancellation are expected and allowed (they leave the job
                // Running); the cancellation itself is one lock acquisition, so the racer stops
                // as soon as it observes the durable terminal state.
                for _ in 0..100_000 {
                    if terminal.load(Ordering::SeqCst) {
                        break;
                    }
                    match store.set_running(job_id, 4242, None) {
                        Ok(_) => {
                            racer_successes.fetch_add(1, Ordering::SeqCst);
                        }
                        Err(JobError::InvalidTransition { .. }) => {
                            std::thread::yield_now();
                        }
                        Err(other) => panic!("unexpected set_running failure: {other:?}"),
                    }
                }
                assert!(
                    terminal.load(Ordering::SeqCst),
                    "iteration {iteration}: cancellation never committed while the racer was attempting set_running"
                );
                // Once the terminal state is durable no attempt may succeed again.
                for _ in 0..32 {
                    match store.set_running(job_id, 9999, None) {
                        Ok(_) => panic!(
                            "iteration {iteration}: set_running resurrected the terminal job"
                        ),
                        Err(JobError::InvalidTransition { .. }) => {
                            refusals_after_cancel.fetch_add(1, Ordering::SeqCst);
                        }
                        Err(other) => panic!("unexpected set_running failure: {other:?}"),
                    }
                }
            });
        });
        assert_eq!(
            refusals_after_cancel.load(Ordering::SeqCst),
            32,
            "iteration {iteration}: every post-cancellation attempt must be refused \
             (pre-cancellation successes: {})",
            racer_successes.load(Ordering::SeqCst)
        );
        let record = store.get(&job.job_id).unwrap().unwrap();
        assert_eq!(record.state, JobState::Cancelled, "iteration {iteration}");
        assert!(record.finished_at.is_some(), "iteration {iteration}");
        assert!(!lock_path(&temp, "alpha").exists(), "iteration {iteration}");
        // A final attempt after cancellation must still fail to resurrect.
        assert_eq!(
            store.set_running(&job.job_id, 9999, None),
            Err(JobError::InvalidTransition {
                from: JobState::Cancelled,
                to: JobState::Running,
            }),
            "iteration {iteration}"
        );
    }
}

#[test]
fn concurrent_finishes_choose_exactly_one_outcome() {
    let temp = TempDir::new("concurrent-finish-outcomes");
    let store = open(&temp);
    for iteration in 0..32 {
        let request = format!("req-finish-race-{iteration}");
        let job = store.create(&request, "alpha", &args(&["build"])).unwrap();
        store.set_running(&job.job_id, 4242, None).unwrap();
        let barrier = Barrier::new(2);
        let outcomes: Vec<Result<JobRecord, JobError>> = std::thread::scope(|scope| {
            let store = &store;
            let barrier = &barrier;
            let job_id = &job.job_id;
            let handles: Vec<_> = [JobState::Succeeded, JobState::Failed]
                .map(|next| {
                    scope.spawn(move || {
                        barrier.wait();
                        store.finish(job_id, next, Some(0), None)
                    })
                })
                .into_iter()
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        let winners = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
        assert_eq!(winners, 1, "iteration {iteration}: {outcomes:?}");
        for outcome in &outcomes {
            if let Err(error) = outcome {
                assert_eq!(error.code(), "invalid_transition", "{error}");
            }
        }
        let record = store.get(&job.job_id).unwrap().unwrap();
        let winner = outcomes
            .iter()
            .find_map(|outcome| outcome.as_ref().ok())
            .unwrap();
        assert_eq!(winner.state, record.state, "iteration {iteration}");
        assert!(record.state.is_terminal(), "iteration {iteration}");
    }
}

#[test]
fn transition_to_a_non_terminal_target_is_refused() {
    let temp = TempDir::new("transition-running-queued");
    let store = open(&temp);
    let queued = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    let running = store.set_running(&queued.job_id, 4242, None).unwrap();

    let error = store
        .transition(&queued.job_id, JobState::Queued)
        .unwrap_err();
    assert_eq!(error.code(), "invalid_transition");
    assert_eq!(
        error,
        JobError::InvalidTransition {
            from: JobState::Running,
            to: JobState::Queued
        }
    );
    assert_eq!(store.get(&queued.job_id).unwrap().unwrap(), running);
    assert!(lock_path(&temp, "alpha").exists());
}

#[test]
fn transitions_follow_the_state_machine_and_terminals_are_immutable() {
    let temp = TempDir::new("transitions");
    let store = open(&temp);
    let queued = store.create("req-1", "alpha", &args(&["build"])).unwrap();

    let error = store
        .transition(&queued.job_id, JobState::Succeeded)
        .unwrap_err();
    assert_eq!(error.code(), "invalid_transition");
    assert_eq!(
        error,
        JobError::InvalidTransition {
            from: JobState::Queued,
            to: JobState::Succeeded
        }
    );
    assert_eq!(
        store
            .finish(&queued.job_id, JobState::Succeeded, Some(0), None)
            .unwrap_err(),
        JobError::InvalidTransition {
            from: JobState::Queued,
            to: JobState::Succeeded
        }
    );

    let running = store.set_running(&queued.job_id, 4242, None).unwrap();
    assert_eq!(running.state, JobState::Running);
    assert!(running.started_at.is_some());
    assert_eq!(running.pid, Some(4242));
    assert_eq!(store.get(&queued.job_id).unwrap().unwrap(), running);

    let succeeded = store
        .finish(
            &queued.job_id,
            JobState::Succeeded,
            Some(0),
            Some("built".to_owned()),
        )
        .unwrap();
    assert_eq!(succeeded.state, JobState::Succeeded);
    assert!(succeeded.finished_at.is_some());
    assert_eq!(succeeded.exit_code, Some(0));
    assert_eq!(succeeded.summary.as_deref(), Some("built"));
    assert!(succeeded.started_at.is_some());
    assert!(!lock_path(&temp, "alpha").exists());

    assert_eq!(
        store
            .transition(&queued.job_id, JobState::Succeeded)
            .unwrap(),
        succeeded
    );
    let error = store
        .finish(&queued.job_id, JobState::Failed, Some(1), None)
        .unwrap_err();
    assert_eq!(
        error,
        JobError::InvalidTransition {
            from: JobState::Succeeded,
            to: JobState::Failed
        }
    );
    let error = store
        .transition(&queued.job_id, JobState::Failed)
        .unwrap_err();
    assert_eq!(
        error,
        JobError::InvalidTransition {
            from: JobState::Succeeded,
            to: JobState::Failed
        }
    );
    assert_eq!(
        store
            .set_running(&queued.job_id, 4242, None)
            .unwrap_err()
            .code(),
        "invalid_transition"
    );

    let queued_failure = store.create("req-2", "beta", &args(&["build"])).unwrap();
    let failed = store
        .finish(&queued_failure.job_id, JobState::Failed, Some(3), None)
        .unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert!(!lock_path(&temp, "beta").exists());
}

#[cfg(unix)]
#[test]
fn reconcile_marks_lost_running_jobs_unknown_and_releases_their_locks() {
    let temp = TempDir::new("reconcile-stale");
    let store = open(&temp);

    let dead = store
        .create("req-dead", "alpha", &args(&["build"]))
        .unwrap();
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead_pid = child.id();
    child.wait().unwrap();
    store.set_running(&dead.job_id, dead_pid, Some(1)).unwrap();

    let ours = store
        .create("req-ticks", "beta", &args(&["build"]))
        .unwrap();
    let our_pid = std::process::id();
    let ticks = start_ticks(our_pid).unwrap();
    store
        .set_running(&ours.job_id, our_pid, Some(ticks + 1))
        .unwrap();

    let mut changed = store.reconcile_running().unwrap();
    changed.sort_by(|left, right| left.job_id.cmp(&right.job_id));
    assert_eq!(changed.len(), 2);
    for record in &changed {
        assert_eq!(record.state, JobState::Unknown);
        assert!(record.finished_at.is_some());
        assert_eq!(
            store.get(&record.job_id).unwrap().unwrap().state,
            JobState::Unknown
        );
    }
    assert!(!lock_path(&temp, "alpha").exists());
    assert!(!lock_path(&temp, "beta").exists());
    assert!(store
        .create("req-after", "alpha", &args(&["build"]))
        .is_ok());
}

#[cfg(unix)]
#[test]
fn reconcile_leaves_a_live_job_with_matching_start_ticks_running() {
    let temp = TempDir::new("reconcile-live");
    let store = open(&temp);
    let record = store
        .create("req-live", "alpha", &args(&["build"]))
        .unwrap();
    let pid = std::process::id();
    let ticks = start_ticks(pid).unwrap();
    store.set_running(&record.job_id, pid, Some(ticks)).unwrap();

    assert!(store.reconcile_running().unwrap().is_empty());
    let loaded = store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(loaded.state, JobState::Running);
    assert!(lock_path(&temp, "alpha").exists());
}

#[cfg(unix)]
#[test]
fn managed_paths_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new("modes");
    let store = open(&temp);
    let record = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&temp.0.join("jobs")), 0o700);
    assert_eq!(mode(&temp.0.join("locks")), 0o700);
    assert_eq!(mode(&temp.0.join("jobs").join(&record.job_id)), 0o700);
    assert_eq!(mode(&record_path(&temp, &record.job_id)), 0o600);
    assert_eq!(mode(&lock_path(&temp, "alpha")), 0o600);

    fs::set_permissions(temp.0.join("jobs"), fs::Permissions::from_mode(0o755)).unwrap();
    let reopened = open(&temp);
    assert_eq!(mode(&temp.0.join("jobs")), 0o700);
    assert!(reopened.get(&record.job_id).unwrap().is_some());
}

#[test]
fn transition_can_cancel_a_queued_job_and_release_its_lock() {
    let temp = TempDir::new("transition-cancel");
    let store = open(&temp);
    let queued = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    let cancelled = store
        .transition(&queued.job_id, JobState::Cancelled)
        .unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert!(cancelled.finished_at.is_some());
    assert!(!lock_path(&temp, "alpha").exists());
    assert!(store.create("req-2", "alpha", &args(&["build"])).is_ok());
}

#[test]
fn unknown_and_malformed_job_ids_are_absent_without_a_hard_error() {
    let temp = TempDir::new("missing");
    let store = open(&temp);
    assert!(store
        .get("j00000000000000000000000000000000")
        .unwrap()
        .is_none());
    assert!(store.get("../../etc/passwd").unwrap().is_none());
    assert!(store.get("").unwrap().is_none());
    assert!(store.get_by_request("no-such-request").unwrap().is_none());

    let error = store
        .finish(
            "j00000000000000000000000000000000",
            JobState::Failed,
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(error.code(), "not_found");
    assert_eq!(error, JobError::NotFound);
    assert_eq!(
        store
            .transition("j00000000000000000000000000000000", JobState::Unknown)
            .unwrap_err()
            .code(),
        "not_found"
    );
    assert_eq!(
        store
            .set_running("j00000000000000000000000000000000", 1, None)
            .unwrap_err()
            .code(),
        "not_found"
    );
}

#[test]
fn invalid_create_requests_are_refused_without_creating_anything() {
    let temp = TempDir::new("invalid");
    let store = open(&temp);
    let long_request = "x".repeat(129);
    let too_many: Vec<String> = (0..65).map(|_| "x".to_owned()).collect();
    let cases: Vec<(&str, &str, Vec<String>)> = vec![
        ("", "alpha", vec![]),
        (long_request.as_str(), "alpha", vec![]),
        ("req\u{7}", "alpha", vec![]),
        ("req", "", vec![]),
        ("req", "Alpha", vec![]),
        ("req", "..", vec![]),
        ("req", "a/b", vec![]),
        ("req", "alpha", vec!["x".repeat(513)]),
        ("req", "alpha", vec!["a\u{7}b".to_owned()]),
        ("req", "alpha", too_many),
    ];
    for (request, project, arguments) in cases {
        let error = store.create(request, project, &arguments).unwrap_err();
        assert_eq!(error.code(), "invalid_request", "{request:?} {project:?}");
    }
    assert!(job_ids(&temp).is_empty());
    assert!(fs::read_dir(temp.0.join("locks")).unwrap().next().is_none());
}

#[test]
fn an_unbounded_or_control_laden_summary_is_refused_and_changes_nothing() {
    let temp = TempDir::new("summary");
    let store = open(&temp);
    let record = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    store.set_running(&record.job_id, 4242, None).unwrap();

    for summary in ["x".repeat(1025), "line\nbreak".to_owned()] {
        let error = store
            .finish(&record.job_id, JobState::Failed, Some(1), Some(summary))
            .unwrap_err();
        assert_eq!(error.code(), "invalid_request");
    }
    let loaded = store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(loaded.state, JobState::Running);
    assert!(lock_path(&temp, "alpha").exists());

    let bounded = store
        .finish(
            &record.job_id,
            JobState::Failed,
            Some(1),
            Some("x".repeat(1024)),
        )
        .unwrap();
    assert_eq!(bounded.summary.unwrap().len(), 1024);
}

#[test]
fn an_existing_terminal_job_is_returned_idempotently() {
    let temp = TempDir::new("terminal-idempotent");
    let store = open(&temp);
    let record = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    let finished = store
        .finish(
            &record.job_id,
            JobState::Failed,
            Some(2),
            Some("nope".to_owned()),
        )
        .unwrap();
    assert_eq!(
        store.create("req-1", "alpha", &args(&["build"])).unwrap(),
        finished
    );
    assert!(!lock_path(&temp, "alpha").exists());
    assert!(store.create("req-2", "alpha", &args(&["build"])).is_ok());
}

#[test]
fn the_job_record_is_a_closed_schema() {
    let temp = TempDir::new("schema");
    let store = open(&temp);
    let record = store.create("req-1", "alpha", &args(&["build"])).unwrap();
    let text = fs::read_to_string(record_path(&temp, &record.job_id)).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["state"], json!("queued"));
    assert_eq!(value["job_id"], json!(record.job_id));
    let parsed: JobRecord = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed, record);

    let mut extra = value;
    extra["unexpected"] = json!(true);
    assert!(serde_json::from_value::<JobRecord>(extra).is_err());
}
