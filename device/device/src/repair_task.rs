//! The `SummriseRepair` task from the app's side: its health for the Machine tab, and the app's own
//! repair of a registration an older installer wrote wrong.
//!
//! **THE APP IS THE ONLY UPDATED PROCESS THAT CAN FIX THIS.** The launcher is deliberately never
//! replaced by a channel update — it is the stable root of the repair path — so a wrong `SummriseRepair`
//! registration written by an installer survives every release that does not run a setup. That is the
//! measured 9VH: 0.3.279 stored `Command=C:\Program` + `Arguments=Files\Summrise\repair.cmd`, every
//! five-minute run ended `0x80070002`, and the machine took 0.3.289–0.3.291 by channel without the
//! task changing. The app therefore applies the same decision as a fixed launcher at its own start:
//! an action that is not the native `summrise-ops.exe repair …` command is re-registered with the
//! installer's five-minute trigger. No installer is run.
//!
//! Task Scheduler access now lives in `summrise-ops` (`summrise_ops::repair`), the same native code
//! the installer's `repair register` and the launcher use. Nothing here starts a command host or a
//! command-line scheduling utility, and the health facts are the Task Scheduler API's own fields:
//! whether the task is registered, its last run and result, and its next run. A read that fails
//! omits the section: "the console could not ask" is not "the task is healthy", and the facts never
//! invent a result.

use std::path::Path;

#[cfg(any(windows, test))]
use summrise_ops::repair::RepairConfig;
#[cfg(windows)]
use summrise_ops::repair::{self, EnsureOutcome};

/// The Task Scheduler name of the repair task (`summrise-ops repair` serves it).
///
/// Asserted by the tests; the production ensure path gets the name from `summrise-ops`, so this
/// constant is test-only and omitted from every non-test build.
#[cfg(test)]
pub(crate) const TASK_NAME: &str = "SummriseRepair";

/// The native repair configuration for an install: the install root, the data root, the port the
/// service serves, and the sidecar the repair runner seeds the service with.
#[cfg(any(windows, test))]
pub(crate) fn repair_config(install: &Path, data: &Path, port: u16) -> RepairConfig {
    RepairConfig::new(install, data, port)
        .with_seed_sidecar(install.join("summrise-device.sidecar.json"))
}

/// Repair a wrong registration at this start. Best effort, one log line when it changes something.
///
/// A channel update restarts the app under the new version, so this is the update's first moment on
/// the machine — and every later start heals a registration deleted by a person or a policy too. A
/// task whose action is already right is left alone, including a disabled one: the installer's own
/// script documents disabling the task as how a machine is kept down on purpose.
pub(crate) fn ensure(install: &Path, data: &Path, port: u16) {
    #[cfg(windows)]
    {
        let config = repair_config(install, data, port);
        match repair::ensure_task(&config) {
            EnsureOutcome::Current => {}
            EnsureOutcome::Registered => {
                eprintln!("summrise-device: registered the missing SummriseRepair task")
            }
            EnsureOutcome::ReRegistered => eprintln!(
                "summrise-device: re-registered the SummriseRepair task: its action was not the native repair command"
            ),
            EnsureOutcome::Failed(reason) => {
                eprintln!("summrise-device: warning: could not ensure the SummriseRepair task: {reason}")
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (install, data, port);
    }
}

/// How long a successful health read is reused. `SummriseRepair` runs every five minutes, and the
/// Task Scheduler read takes a COM round-trip; a minute-old answer still names the current run and
/// result, and `host.facts` is polled far more often than the task runs.
#[cfg(any(windows, test))]
pub(crate) const HEALTH_CACHE_TTL_MS: u64 = 60_000;

/// How long a failed read is remembered before another attempt. A failed read still omits the
/// section; retrying it on every facts call would pay the full read cost each time.
#[cfg(any(windows, test))]
pub(crate) const HEALTH_FAILURE_RETRY_MS: u64 = 10_000;

/// The last health read and the instant it was taken.
#[cfg(any(windows, test))]
#[derive(Default)]
struct HealthCache {
    last: Option<(u64, Option<serde_json::Value>)>,
}

#[cfg(any(windows, test))]
impl HealthCache {
    /// The remembered answer while it is inside its window: [`HEALTH_CACHE_TTL_MS`] for an answer,
    /// [`HEALTH_FAILURE_RETRY_MS`] for a failure.
    fn fresh(&self, now_ms: u64) -> Option<Option<serde_json::Value>> {
        self.last.as_ref().and_then(|(at, answer)| {
            let ttl = if answer.is_some() {
                HEALTH_CACHE_TTL_MS
            } else {
                HEALTH_FAILURE_RETRY_MS
            };
            (now_ms.saturating_sub(*at) < ttl).then(|| answer.clone())
        })
    }

    /// Read the task health through `read`, reusing the previous answer inside its window.
    fn read(
        &mut self,
        now_ms: u64,
        mut read: impl FnMut() -> Option<serde_json::Value>,
    ) -> Option<serde_json::Value> {
        if let Some(answer) = self.fresh(now_ms) {
            return answer;
        }
        let answer = read();
        self.last = Some((now_ms, answer.clone()));
        answer
    }
}

/// The scheduled task's health, as the machine's Task Scheduler reports it, or `None` when no answer
/// could be read. An absent key draws no row in the console; a present `registered: false` is the
/// task being absent, which is a fact and not an unread answer.
///
/// The read is cached: `host.facts` asks on every page poll, and the Task Scheduler answer changes
/// at most once per five-minute run.
pub(crate) fn facts() -> Option<serde_json::Value> {
    #[cfg(windows)]
    {
        static CACHE: std::sync::OnceLock<std::sync::Mutex<HealthCache>> =
            std::sync::OnceLock::new();
        let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let mut cache = CACHE
            .get_or_init(|| std::sync::Mutex::new(HealthCache::default()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.read(now_ms, repair::health)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_health_read_is_reused_for_a_minute_and_then_refreshed() {
        let mut cache = HealthCache::default();
        let reads = std::cell::Cell::new(0u32);
        let mut read = || {
            reads.set(reads.get() + 1);
            Some(serde_json::json!({ "registered": true, "generation": reads.get() }))
        };
        let first = cache.read(10_000, &mut read).expect("the first read");
        let second = cache
            .read(10_000 + HEALTH_CACHE_TTL_MS - 1, &mut read)
            .expect("the cached read");
        assert_eq!(first["generation"], 1);
        assert_eq!(second["generation"], 1, "a fresh read is reused");
        assert_eq!(reads.get(), 1, "the cache spares the Task Scheduler read");
        let third = cache
            .read(10_000 + HEALTH_CACHE_TTL_MS, &mut read)
            .expect("the refreshed read");
        assert_eq!(third["generation"], 2, "the ttl boundary refreshes");
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn a_failed_health_read_is_retried_sooner_than_a_successful_one() {
        let mut cache = HealthCache::default();
        let reads = std::cell::Cell::new(0u32);
        let mut read = || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                None
            } else {
                Some(serde_json::json!({ "registered": true }))
            }
        };
        assert_eq!(cache.read(1_000, &mut read), None);
        assert_eq!(
            cache.read(1_000 + HEALTH_FAILURE_RETRY_MS - 1, &mut read),
            None,
            "a failed read is not retried on every facts call"
        );
        assert_eq!(reads.get(), 1);
        assert_eq!(
            cache.read(1_000 + HEALTH_FAILURE_RETRY_MS, &mut read),
            Some(serde_json::json!({ "registered": true }))
        );
        assert_eq!(reads.get(), 2);
        assert_eq!(
            cache.read(1_000 + HEALTH_FAILURE_RETRY_MS + 5_000, &mut read),
            Some(serde_json::json!({ "registered": true }))
        );
        assert_eq!(reads.get(), 2, "the successful read is then reused");
    }

    #[test]
    fn the_repair_config_names_the_install_sidecar_and_the_service_port() {
        let config = repair_config(
            Path::new(r"C:\Program Files\Summrise"),
            Path::new(r"C:\Program Files\Summrise\data"),
            18080,
        );
        assert_eq!(
            config.seed_sidecar,
            Path::new(r"C:\Program Files\Summrise").join("summrise-device.sidecar.json")
        );
        assert_eq!(config.port, 18080);
        assert_eq!(TASK_NAME, "SummriseRepair");
    }
}
