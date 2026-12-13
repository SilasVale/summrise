//! The one state document: `<data>/state.json`, written atomically and only by this process.
//!
//! `summrise-core` owns the document's shape; this module owns its storage. The two rules that make
//! the file trustworthy are both here: an absent file is a fresh document rather than an error, and
//! a write is a random `.tmp` + fsync + rename that a reader can never catch half-done.

use std::time::Duration;

mod audit;
mod construct;
mod document;
mod ingest;
mod model;
mod tail;
mod time;

pub(crate) use audit::{
    append_update_event, record_force_reinstall, UpdateEvent, UpdateEventName, UpdateEventOutcome,
};
pub use construct::baseline_exe_for;
pub(crate) use construct::{read_pointer, PointerVersion};
pub use ingest::spawn_swap_result_watcher;
pub use model::{
    Store, StoreError, BASELINE_EXE, CURRENT_POINTER, PREVIOUS_POINTER, REPAIR_LOG_FILE,
    STATE_FILE, SWAP_REQUEST_FILE, SWAP_RESULT_FILE, VERSIONS_DIR, VERSION_SIDECAR,
};
pub(crate) use time::format_utc;
use time::{now_ms, now_rfc3339};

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

/// Whether `value` is exactly 64 hex characters (either case).
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    use std::path::PathBuf;

    use summrise_core::{
        Baseline, Install, LastVerdict, Service, ServiceState, SessionKind, SessionRow,
        SessionState, State, Update, UpdatePhase, VerdictOutcome,
    };

    use crate::config::Release;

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
}
