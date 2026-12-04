//! A supervised app's restart: the one hook the panel's enrollment and `host.restart` ask for.
//!
//! The launcher sustains this process: the app exits, and the launcher starts it again with the
//! release facts and the console link it reads at boot. A standalone process has no such parent, so
//! no handler calls this hook for it — the handlers read `Config.supervised` and refuse with a
//! sentence instead, because an exit would not bring the app back.
//!
//! The hook returns immediately. The exit happens on a thread after two seconds so the answer that
//! asked for the restart can reach the page or the MCP client before the socket disappears; the
//! delay is the stated mechanism, not a guarantee that every client has read the answer.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// What a handler calls after a supervised enrollment or a successful `host.restart`.
pub(crate) type Hook = Arc<dyn Fn() + Send + Sync>;

/// The hook a test, or a directly built server, uses: a restart is never requested.
pub(crate) fn none() -> Hook {
    Arc::new(|| {})
}

/// The pre-exit step, armed once by the server that owns the runs registry. Both restart callers —
/// the console enrollment and the check-update handoff — use the same hook, so both close open runs
/// honestly even though `process::exit` bypasses the async shutdown drain.
///
/// **ONE SLOT, MANY COMPOSED STEPS.** Priority 0 stops forward supervisors; priority 1 closes
/// open runs. Both callers append to this same `OnceLock` — a second slot would let one path stop
/// supervisors and the other forget to.
static BEFORE_EXIT: OnceLock<Mutex<Vec<(u8, Hook)>>> = OnceLock::new();

fn steps() -> &'static Mutex<Vec<(u8, Hook)>> {
    BEFORE_EXIT.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn run_steps(steps: &[(u8, Hook)]) {
    let mut ordered: Vec<(u8, Hook)> = steps.to_vec();
    ordered.sort_by_key(|(priority, _)| *priority);
    for (_, step) in ordered {
        step();
    }
}

/// Arm the runs registry's pre-exit step. It is a no-op when a server was never built (a test
/// that uses `none()`) only in the sense that no step was registered.
pub(crate) fn set_before_exit(step: Hook) {
    add_before_exit(1, step);
}

/// Compose an additional step into the ONE slot. Lower priority runs first; registration order
/// does not decide.
pub(crate) fn add_before_exit(priority: u8, step: Hook) {
    steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((priority, step));
}

/// Run every composed step, in priority order. The abrupt restart thread calls this before it
/// exits; the process still supplies its own exit and exit code.
pub(crate) fn before_exit() {
    let snapshot = steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    run_steps(&snapshot);
}

/// Graceful path: stop supervisors only. The run registry has its own bounded drain, which must
/// not be closed a second time here.
pub(crate) fn stop_supervisors() {
    let snapshot: Vec<(u8, Hook)> = steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter(|(priority, _)| *priority == 0)
        .cloned()
        .collect();
    run_steps(&snapshot);
}

/// The production hook: leave after two seconds, so the answer is written first.
///
/// Restarting a supervised app bypasses the async drain, so the armed step closes every accepted
/// `wait: false` run as `interrupted` before the process disappears. The hook owns no log and no
/// exit code; a server that never armed a step simply exits after the answer delay.
pub(crate) fn exit_soon() -> Hook {
    Arc::new(|| {
        let before = Arc::new(before_exit);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            exit_after(before, Arc::new(|| std::process::exit(0)), Duration::ZERO);
        });
    })
}

/// Close first, exit second. Kept separate from the thread so the order can be tested without
/// ending the test process; the delay exists only for that test's use of a real delay.
fn exit_after(
    before: Arc<dyn Fn() + Send + Sync>,
    exit: Arc<dyn Fn() + Send + Sync>,
    delay: Duration,
) {
    if !delay.is_zero() {
        std::thread::sleep(delay);
    }
    before();
    exit();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// The two-second delay belongs to production; the guarantee this test owns is the order —
    /// the close of open runs happened before the exit, not after it and never skipped.
    #[test]
    fn restart_disposition_thread_closes_open_runs_before_exit() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let close_order = Arc::clone(&order);
        let close = Arc::new(move || close_order.lock().expect("the log locks").push("close"));
        let exit_order = Arc::clone(&order);
        let exit = Arc::new(move || exit_order.lock().expect("the log locks").push("exit"));

        exit_after(close, exit, Duration::ZERO);

        assert_eq!(
            *order.lock().expect("the log locks"),
            ["close", "exit"],
            "no run is left open for the supervisor's restart"
        );
    }

    /// The pre-exit slot stays single. A forward supervisor registers itself as a lower-priority
    /// step than the runs registry; this test owns the order without ending the test process.
    #[test]
    fn composed_pre_exit_steps_stop_supervisors_before_closing_runs() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = Arc::clone(&order);
        let stop = Arc::new(move || {
            first
                .lock()
                .expect("the log locks")
                .push("stop_supervisors");
        });
        let second = Arc::clone(&order);
        let close = Arc::new(move || {
            second
                .lock()
                .expect("the log locks")
                .push("close_open_pending");
        });

        // Registered in the opposite order on purpose: priority decides, not insertion order.
        run_steps(&[(1, close), (0, stop)]);

        assert_eq!(
            *order.lock().expect("the log locks"),
            ["stop_supervisors", "close_open_pending"]
        );
    }
}
