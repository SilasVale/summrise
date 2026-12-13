//! The one state document: `<data>/state.json`, written atomically and only by this process.
//!
//! `summrise-core` owns the document's shape; this module owns its storage. The two rules that make
//! the file trustworthy are both here: an absent file is a fresh document rather than an error, and
//! a write is a random `.tmp` + fsync + rename that a reader can never catch half-done.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use summrise_core::State;

use crate::config::Release;

mod audit;
mod construct;
mod ingest;

pub(crate) use audit::{
    append_update_event, record_force_reinstall, UpdateEvent, UpdateEventName, UpdateEventOutcome,
};
pub use construct::baseline_exe_for;
pub(crate) use construct::{read_pointer, PointerVersion};
mod document;
mod tail;

pub use ingest::spawn_swap_result_watcher;

/// The state document's file name, relative to the data directory (design §4.2).
pub const STATE_FILE: &str = "state.json";

/// The app binary's file name inside the generation the launcher boots.
pub const BASELINE_EXE: &str = "summrise-device.exe";

/// The launcher's mutable pointer to the version directory it boots (`device/launch/src/paths.rs`).
pub const CURRENT_POINTER: &str = "current.txt";

/// The launcher's rollback pointer: the version `current.txt` named before the last switch.
pub const PREVIOUS_POINTER: &str = "previous.txt";

/// One immutable directory per release, under the install root.
pub const VERSIONS_DIR: &str = "versions";

/// The signed sidecar inside a version directory.
pub const VERSION_SIDECAR: &str = "summrise-device.json";

/// The supervisor's answer to a swap request, relative to the install root (fix design F1).
pub const SWAP_RESULT_FILE: &str = "swap.result.json";

/// The stager's swap request, relative to the install root (fix design F1).
///
/// The CLI writes this file; the app reads it and records `update.phase = staged`. It is the whole
/// reason `--stage`/`--check-update` never open the state document for writing: the durable fact the
/// CLI leaves is a file, and the serving app is the document's only writer.
pub const SWAP_REQUEST_FILE: &str = "swap.request.json";

/// The launcher's append-only repair log, relative to the install root (I3).
///
/// The launcher writes one JSON line per restore from the baseline; the app consumes new complete
/// lines at start. It is the machine record cutover gate 1 asks for, and the launcher — not the app
/// — is its one writer.
pub const REPAIR_LOG_FILE: &str = "repair.log";

/// How many trailing `events.jsonl` lines the local panel and `state.get` both show.
///
/// One number for both surfaces: the console's events page and the device's own `/api/panel` must
/// show the same tail, and a divergence here would be invisible from either side alone.
pub const EVENT_TAIL: usize = 10;

/// The hard ceiling on rows any bounded `events.jsonl` tail reader returns (L3039).
///
/// `EVENT_TAIL` is what the panel and `state.get` ask for; this ceiling is what a caller gets
/// when it asks for more — including `usize::MAX`, which previously materialised the whole log
/// before trimming. A reader that genuinely needs every row must say so through the explicit
/// `tail_events_all` / `tail_events_with_prefix_all` opt-ins instead of smuggling an unbounded
/// read through a limit. 1,000 rows is far above every current surface (10) and small enough
/// that the retained tail stays a bounded, panel-sized answer no matter how large the log grows.
pub const MAX_TAIL_EVENTS: usize = 1_000;

/// How often the running app folds a swap request and a swap result into the state document.
///
/// One second, not thirty: the request is transient. The supervisor polls for it every two seconds
/// (`summrise-launch`'s `SWAP_POLL_INTERVAL`), consumes it and removes it, so a slower app poll
/// would usually never see the stage at all and the document would jump straight to the outcome. A
/// request that is missed anyway is not lost: the result still carries the version and the outcome.
pub const SWAP_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Why a state document could not be loaded.
#[derive(Debug)]
pub enum StoreError {
    /// The file exists but could not be read.
    Io(io::Error),
    /// The file was read but is not a document this build understands.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(error) => write!(f, "could not read the state file: {error}"),
            StoreError::Corrupt(detail) => write!(f, "the state file is corrupt: {detail}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io(error) => Some(error),
            StoreError::Corrupt(_) => None,
        }
    }
}

/// The state file's directory, and the install root the initial document names.
#[derive(Clone, Debug)]
pub struct Store {
    install: PathBuf,
    data: PathBuf,
    release: Release,
}

/// Whether `value` is exactly 64 hex characters (either case).
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The current time, in the document's RFC 3339 UTC form.
fn now_rfc3339() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    format_utc(seconds)
}

/// The current time in milliseconds since the Unix epoch, saturating at zero for a clock before it.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// An RFC 3339 UTC timestamp for `unix_seconds`.
///
/// `core` owns no clock and this crate has no date dependency; the document's two timestamps are
/// the only place a date is needed, so the conversion (Howard Hinnant's civil-from-days) lives here
/// with its own test instead of adding a calendar to the dependency tree.
pub(crate) fn format_utc(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let second_of_day = unix_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);

    let hour = second_of_day / 3_600;
    let minute = (second_of_day % 3_600) / 60;
    let second = second_of_day % 60;

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// `(year, month, day)` for a count of days since 1970-01-01, proleptic Gregorian.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let shifted = days_since_epoch + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };

    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    use summrise_core::{
        Baseline, Install, LastVerdict, Service, ServiceState, SessionKind, SessionRow,
        SessionState, Update, UpdatePhase, VerdictOutcome,
    };

    /// A complete document, so a round trip compares real fields rather than defaults.
    pub(super) fn sample_state(store: &Store) -> State {
        let mut state = store.initial();
        state.install = Install {
            dir: store.install.display().to_string(),
            version: "2.0.3".to_owned(),
            channel: "canary".to_owned(),
        };
        state.baseline = Baseline {
            version: "2.0.3".to_owned(),
            sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
            exe: "baseline/summrise-device.exe".to_owned(),
        };
        state.service = Service {
            state: ServiceState::Running,
            pid: 1234,
            started_at: "2026-10-20T12:00:00Z".to_owned(),
        };
        state.last_verdict = LastVerdict {
            ts: "2026-10-20T12:00:00Z".to_owned(),
            outcome: VerdictOutcome::Repaired,
            detail: "restored the app from the baseline".to_owned(),
        };
        state.sessions = vec![SessionRow {
            id: "session-1".to_owned(),
            kind: SessionKind::Pty,
            state: SessionState::Attached,
        }];
        state.update = Update {
            phase: UpdatePhase::Staged,
            to: Some("2.0.4".to_owned()),
            outcome: None,
            last_result_at_ms: None,
            last_check: None,
        };
        state
    }

    pub(super) fn store_in(dir: &TempDir) -> (Store, PathBuf) {
        let data = dir.join("data");
        (
            Store::new(dir.join("install"), &data, Release::standalone()),
            data,
        )
    }

    pub(super) fn saved(store: &Store) -> State {
        let mut state = store.initial();
        store.save(&state).expect("the fixture document saves");
        state.sessions.clear();
        state
    }

    pub(super) fn write_result_with_sha(
        store: &Store,
        outcome: &str,
        version: Option<&str>,
        sha256: Option<&str>,
        at_ms: u64,
    ) {
        let mut document = serde_json::json!({ "outcome": outcome, "at_ms": at_ms });
        if let Some(version) = version {
            document["version"] = serde_json::json!(version);
        }
        if let Some(sha256) = sha256 {
            document["sha256"] = serde_json::json!(sha256);
        }
        if outcome != "applied" {
            document["reason"] = serde_json::json!("the candidate did not serve health");
        }
        let path = store.swap_result_path();
        std::fs::create_dir_all(path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        std::fs::write(path, document.to_string()).expect("the supervisor's result is written");
    }

    #[test]
    fn a_timestamp_is_written_as_rfc3339_utc() {
        let cases = [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_700_000_000, "2023-11-14T22:13:20Z"),
            (1_900_000_000, "2030-03-17T17:46:40Z"),
        ];

        for (seconds, expected) in cases {
            assert_eq!(
                format_utc(seconds),
                expected,
                "{seconds} seconds after the epoch"
            );
        }
    }
}
