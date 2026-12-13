//! When this device looks for a release, and why.
//!
//! A schedule alone assumes the machine is awake when the timer fires. It is not: the two devices
//! measured on 2026-11-05 sleep when idle, so a scheduled check that fires during sleep never runs
//! and the device can sit on an old release indefinitely. The console channel is the wake signal —
//! it drops when the machine sleeps and reconnects when it wakes — and the service start is the
//! other. Both ask the same function the schedule asks; none of them can bypass the guard.
//!
//! **One function, one guard.** [`UpdateChecker::trigger`] is the only way a check starts. It takes
//! at most one attempt in flight, at most one attempt in any ten minutes, and after a failed probe
//! it refuses every trigger for thirty minutes. The spacing is persisted in `state.json`
//! (`update.lastCheck`), so a crash-looping service does not turn a restart into a check loop.
//!
//! **A check does not fight an install.** A non-idle update phase ([`UpdatePhase`]) means a stage,
//! a swap or a pointer move is in progress; the trigger returns without touching the network.
//!
//! **The decision stays in one place.** This module owns *when*; [`crate::updater`] owns *whether*.
//! The probe is the same `check_update_with` the operator's `--check-update` calls, with the same
//! key, install root and rollback memory, and the same handoff to the launcher.

use std::sync::Arc;
use std::time::Duration;

use summrise_core::{State, UpdateCheckTrigger, UpdatePhase};

use crate::store::Store;
use crate::updater::{self, UpdateError};

mod checker;

pub use checker::*;
#[cfg(test)]
use checker::{Clock, Probe, ProbeFuture};

mod probe;

#[cfg(test)]
use probe::complete_probe;

/// A checker for a test in another module: it counts probes and always succeeds.
#[cfg(test)]
pub(crate) fn test_checker(
    store: Store,
    probes: Arc<std::sync::atomic::AtomicUsize>,
) -> Arc<UpdateChecker> {
    use std::sync::atomic::Ordering;

    let clock: Clock = Arc::new(|| 1_000);
    let probe: Probe = Arc::new(move |_state: State| {
        probes.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) }) as ProbeFuture
    });
    Arc::new(UpdateChecker::new(store, clock, probe))
}

/// Milliseconds in a duration, saturating rather than panicking on an absurd value.
fn millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use summrise_core::UpdateCheck;

    use crate::config::Release;
    use crate::test_support::TempDir;

    struct Harness {
        dir: TempDir,
        store: Store,
        now: Arc<AtomicU64>,
        probes: Arc<AtomicUsize>,
        fail: Arc<AtomicBool>,
        gate: Arc<tokio::sync::Mutex<()>>,
        started: Arc<tokio::sync::Notify>,
        checker: Arc<UpdateChecker>,
    }

    impl Harness {
        fn new(start_ms: u64) -> Self {
            Self::seeded(start_ms, None)
        }

        /// A checker over a state document whose last check is `last_check_at` (or never).
        fn seeded(start_ms: u64, last_check_at: Option<u64>) -> Self {
            let dir = TempDir::new("update-check");
            let store = Store::new(dir.join("install"), dir.join("data"), Release::standalone());
            let mut state = store.initial();
            state.update.last_check = last_check_at.map(|at_ms| UpdateCheck {
                at_ms,
                trigger: UpdateCheckTrigger::Schedule,
            });
            store.save(&state).expect("the fixture document saves");

            let now = Arc::new(AtomicU64::new(start_ms));
            let probes = Arc::new(AtomicUsize::new(0));
            let fail = Arc::new(AtomicBool::new(false));
            let gate = Arc::new(tokio::sync::Mutex::new(()));
            let started = Arc::new(tokio::sync::Notify::new());

            let clock: Clock = {
                let now = Arc::clone(&now);
                Arc::new(move || now.load(Ordering::SeqCst))
            };
            let probe: Probe = {
                let probes = Arc::clone(&probes);
                let fail = Arc::clone(&fail);
                let gate = Arc::clone(&gate);
                let started = Arc::clone(&started);
                Arc::new(move |_state: State| {
                    probes.fetch_add(1, Ordering::SeqCst);
                    started.notify_one();
                    let fail = fail.load(Ordering::SeqCst);
                    let gate = Arc::clone(&gate);
                    Box::pin(async move {
                        let _slot = gate.lock().await;
                        if fail {
                            Err(UpdateError::InvalidUrl(
                                "the test mirror is down".to_owned(),
                            ))
                        } else {
                            Ok(())
                        }
                    }) as ProbeFuture
                })
            };
            let checker = Arc::new(UpdateChecker::new(store.clone(), clock, probe));
            Self {
                dir,
                store,
                now,
                probes,
                fail,
                gate,
                started,
                checker,
            }
        }

        fn set_probe(&mut self, probe: Probe) {
            let now = Arc::clone(&self.now);
            let clock: Clock = Arc::new(move || now.load(Ordering::SeqCst));
            self.checker = Arc::new(UpdateChecker::new(self.store.clone(), clock, probe));
        }

        fn probes(&self) -> usize {
            self.probes.load(Ordering::SeqCst)
        }

        fn advance(&self, by_ms: u64) {
            self.now.fetch_add(by_ms, Ordering::SeqCst);
        }

        fn set_phase(&self, phase: UpdatePhase) {
            let mut state = self.store.load().expect("the state is readable");
            state.update.phase = phase;
            self.store.save(&state).expect("the state is writable");
        }

        fn last_check(&self) -> Option<UpdateCheck> {
            self.store
                .load()
                .expect("the state is readable")
                .update
                .last_check
        }

        fn install(&self) -> PathBuf {
            self.dir.join("install")
        }
    }

    #[tokio::test]
    async fn a_start_runs_one_check() {
        let harness = Harness::new(1_000);

        harness
            .checker
            .start()
            .await
            .expect("the start check finishes");

        assert_eq!(harness.probes(), 1);
        assert_eq!(
            harness.last_check(),
            Some(UpdateCheck {
                at_ms: 1_000,
                trigger: UpdateCheckTrigger::Start,
            })
        );
    }

    #[tokio::test]
    async fn two_channel_connects_inside_ten_minutes_run_one_check() {
        let harness = Harness::new(0);

        let first = harness
            .checker
            .note_channel_connected()
            .expect("the first connection after a start is a wake");
        first.await.expect("the channel check finishes");
        assert_eq!(harness.probes(), 1);

        harness.advance(6 * 60_000);
        let second = harness
            .checker
            .note_channel_connected()
            .expect("six minutes away is a wake");
        second.await.expect("the channel check finishes");
        assert_eq!(
            harness.probes(),
            1,
            "the ten-minute spacing window vetoes the second check"
        );
    }

    #[tokio::test]
    async fn a_channel_away_for_only_four_minutes_is_not_a_wake() {
        let harness = Harness::new(0);
        let first = harness
            .checker
            .note_channel_connected()
            .expect("the first connection after a start is a wake");
        first.await.expect("the channel check finishes");

        harness.advance(4 * 60_000);
        assert!(
            harness.checker.note_channel_connected().is_none(),
            "four minutes away is not a wake"
        );

        // Four is not six: the boundary is strict, and five exactly is still not enough.
        harness.advance(60_000);
        assert!(
            harness.checker.note_channel_connected().is_none(),
            "exactly five minutes away is not more than five"
        );
    }

    #[tokio::test]
    async fn a_connect_after_six_minutes_away_runs_one_check() {
        let harness = Harness::new(0);
        // The channel was connected when an install started, so the first connection asked and the
        // install guard said no. That is not a check and must not consume the spacing window: six
        // minutes later, on the far side of the absence, the reconnect is the machine's first real
        // chance to look.
        harness.set_phase(UpdatePhase::Staged);
        let first = harness
            .checker
            .note_channel_connected()
            .expect("the first connection is a wake");
        first.await.expect("the skipped check task finishes");
        assert_eq!(harness.probes(), 0);

        harness.set_phase(UpdatePhase::Idle);
        harness.advance(6 * 60_000);
        let second = harness
            .checker
            .note_channel_connected()
            .expect("six minutes away is a wake");
        second.await.expect("the channel check finishes");

        assert_eq!(harness.probes(), 1);
        assert_eq!(
            harness.last_check().map(|check| check.trigger),
            Some(UpdateCheckTrigger::Channel)
        );
    }

    #[tokio::test]
    async fn a_failure_sets_the_thirty_minute_backoff() {
        let harness = Harness::new(0);
        harness.fail.store(true, Ordering::SeqCst);

        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Failed
        );
        assert_eq!(harness.probes(), 1);

        harness.advance(29 * 60_000);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Channel).await,
            CheckRun::Skipped(Skip::Backoff)
        );
        assert_eq!(harness.probes(), 1, "the backoff must not probe");

        harness.fail.store(false, Ordering::SeqCst);
        harness.advance(60_000);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Ran
        );
        assert_eq!(harness.probes(), 2);
    }

    #[tokio::test]
    async fn a_failed_legacy_handoff_is_a_failed_check_with_existing_backoff() {
        let mut harness = Harness::new(1_000);
        let mut state = harness.store.load().expect("the state is readable");
        state.update.phase = UpdatePhase::Idle;
        state.update.to = Some("0.0.9".to_owned());
        state.update.outcome = Some(summrise_core::UpdateOutcome::Applied);
        state.update.last_result_at_ms = Some(7);
        let previous_to = state.update.to.clone();
        let previous_outcome = state.update.outcome;
        let previous_result_at = state.update.last_result_at_ms;
        harness.store.save(&state).expect("the old result saves");

        let install = harness.install();
        std::fs::create_dir_all(&install).expect("the install directory exists");
        let exe = install.join(crate::update::STAGED_EXE);
        let sidecar = install.join(crate::update::STAGED_SIDECAR);
        std::fs::write(&exe, b"staged executable sentinel").expect("the staged executable writes");
        std::fs::write(&sidecar, b"staged sidecar sentinel").expect("the staged sidecar writes");
        let staged = crate::update::StagedRelease::pair(&install, "2.0.1", "ab".repeat(32));
        let request = install.join(crate::store::SWAP_REQUEST_FILE);
        std::fs::create_dir(&request).expect("a directory obstructs the request rename");

        let up_to_date = Arc::new(AtomicBool::new(false));
        let probe: Probe = {
            let up_to_date = Arc::clone(&up_to_date);
            let data = harness.dir.join("data");
            Arc::new(move |_state: State| {
                let outcome = if up_to_date.load(Ordering::SeqCst) {
                    updater::CheckOutcome::UpToDate
                } else {
                    updater::CheckOutcome::Staged(staged.clone())
                };
                let install = install.clone();
                let data = data.clone();
                Box::pin(async move { complete_probe(outcome, &install, &data, false, 18_080) })
                    as ProbeFuture
            })
        };
        harness.set_probe(probe);

        let assert_preserved = |expected_check| {
            let state = harness
                .store
                .load()
                .expect("the persisted state is readable");
            assert_eq!(state.update.last_check, Some(expected_check));
            assert_eq!(state.update.phase, UpdatePhase::Idle);
            assert_eq!(state.update.to, previous_to);
            assert_eq!(state.update.outcome, previous_outcome);
            assert_eq!(state.update.last_result_at_ms, previous_result_at);
            assert_eq!(std::fs::read(&exe).unwrap(), b"staged executable sentinel");
            assert_eq!(std::fs::read(&sidecar).unwrap(), b"staged sidecar sentinel");
            assert!(request.is_dir(), "the failed request keeps its obstruction");
        };
        let first_check = UpdateCheck {
            at_ms: 1_000,
            trigger: UpdateCheckTrigger::Start,
        };
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Failed
        );
        assert_preserved(first_check);

        harness.advance(600_000);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Channel).await,
            CheckRun::Skipped(Skip::Backoff)
        );
        assert_preserved(first_check);

        harness.advance(1_199_999);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Skipped(Skip::Backoff)
        );
        assert_preserved(first_check);

        up_to_date.store(true, Ordering::SeqCst);
        harness.advance(1);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Ran
        );
        assert_preserved(UpdateCheck {
            at_ms: 1_801_000,
            trigger: UpdateCheckTrigger::Schedule,
        });
    }

    #[tokio::test]
    async fn a_slow_failure_gets_thirty_minutes_after_completion() {
        let harness = Harness::new(0);
        harness.fail.store(true, Ordering::SeqCst);
        let held = harness.gate.lock().await;
        let checker = Arc::clone(&harness.checker);
        let first = tokio::spawn(async move { checker.trigger(UpdateCheckTrigger::Start).await });

        harness.started.notified().await;
        harness.advance(10 * 60_000);
        drop(held);
        assert_eq!(
            first.await.expect("the slow failed check finishes"),
            CheckRun::Failed
        );

        harness.advance(20 * 60_000);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Channel).await,
            CheckRun::Skipped(Skip::Backoff)
        );
        assert_eq!(harness.last_check().map(|check| check.at_ms), Some(0));

        harness.advance(10 * 60_000 - 1);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Skipped(Skip::Backoff)
        );
        assert_eq!(harness.last_check().map(|check| check.at_ms), Some(0));

        harness.fail.store(false, Ordering::SeqCst);
        harness.advance(1);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Ran
        );
        assert_eq!(
            harness.last_check(),
            Some(UpdateCheck {
                at_ms: 2_400_000,
                trigger: UpdateCheckTrigger::Schedule,
            })
        );
    }

    #[tokio::test]
    async fn a_check_while_an_install_is_in_progress_does_nothing() {
        let harness = Harness::new(0);
        harness.set_phase(UpdatePhase::Staged);

        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Skipped(Skip::Install)
        );
        assert_eq!(harness.probes(), 0);
        assert_eq!(harness.last_check(), None, "a skipped check is not a check");

        harness.set_phase(UpdatePhase::Idle);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Ran,
            "the skipped attempt must not consume the spacing window"
        );
        assert_eq!(harness.probes(), 1);
    }

    #[tokio::test]
    async fn the_recorded_reason_matches_the_trigger() {
        let harness = Harness::new(100);

        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Ran
        );
        assert_eq!(
            harness.last_check(),
            Some(UpdateCheck {
                at_ms: 100,
                trigger: UpdateCheckTrigger::Start,
            })
        );

        harness.advance(10 * 60_000 + 1);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Channel).await,
            CheckRun::Ran
        );
        assert_eq!(
            harness.last_check(),
            Some(UpdateCheck {
                at_ms: 10 * 60_000 + 101,
                trigger: UpdateCheckTrigger::Channel,
            })
        );

        harness.advance(10 * 60_000 + 1);
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Schedule).await,
            CheckRun::Ran
        );
        assert_eq!(
            harness.last_check(),
            Some(UpdateCheck {
                at_ms: 2 * (10 * 60_000) + 102,
                trigger: UpdateCheckTrigger::Schedule,
            })
        );
    }

    #[tokio::test]
    async fn two_checks_never_run_at_the_same_time() {
        let harness = Harness::new(0);
        let held = harness.gate.lock().await;
        let checker = Arc::clone(&harness.checker);
        let first = tokio::spawn(async move { checker.trigger(UpdateCheckTrigger::Start).await });

        harness.started.notified().await;
        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Channel).await,
            CheckRun::Skipped(Skip::InFlight)
        );

        drop(held);
        assert_eq!(
            first.await.expect("the first check finishes"),
            CheckRun::Ran
        );
        assert_eq!(harness.probes(), 1);
    }

    #[tokio::test]
    async fn a_restart_inside_the_spacing_window_does_not_check_again() {
        // The last check is in the document, so a crash-loop's second start is not a second check.
        let harness = Harness::seeded(5 * 60_000, Some(0));

        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Skipped(Skip::Recent)
        );
        assert_eq!(harness.probes(), 0);
    }

    #[tokio::test]
    async fn an_up_to_date_check_writes_no_update() {
        let harness = Harness::new(0);

        assert_eq!(
            harness.checker.trigger(UpdateCheckTrigger::Start).await,
            CheckRun::Ran
        );

        let state = harness.store.load().expect("the state is readable");
        assert_eq!(state.update.phase, UpdatePhase::Idle);
        assert_eq!(state.update.to, None);
        assert!(state.update.last_check.is_some());
        let install = harness.install();
        assert!(!install.join(crate::update::STAGED_EXE).exists());
        assert!(!install.join(crate::update::STAGED_SIDECAR).exists());
        assert!(!install.join(crate::store::SWAP_REQUEST_FILE).exists());
    }
}
