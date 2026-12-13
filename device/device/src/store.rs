//! The one state document: `<data>/state.json`, written atomically and only by this process.
//!
//! `summrise-core` owns the document's shape; this module owns its storage. The two rules that make
//! the file trustworthy are both here: an absent file is a fresh document rather than an error, and
//! a write is a random `.tmp` + fsync + rename that a reader can never catch half-done.

use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use summrise_core::{State, UpdateCheck, UpdateCheckTrigger};

use crate::config::Release;
use crate::update::ReasonKind;

mod construct;
mod ingest;

pub use construct::baseline_exe_for;
pub(crate) use construct::{read_pointer, PointerVersion};

pub use ingest::spawn_swap_result_watcher;
/// The closed set of structured update lifecycle events written to `events.jsonl`.
///
/// Three names, no free text: a check, an applied swap, and the one refusal event that covers both
/// `refused` and `rolled_back` outcomes. A reader never has to learn a fourth spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateEventName {
    Check,
    Applied,
    Refused,
}

impl UpdateEventName {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 3] = [Self::Check, Self::Applied, Self::Refused];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Check => "update.check",
            Self::Applied => "update.applied",
            Self::Refused => "update.refused",
        }
    }
}

/// The closed set of outcomes carried by an update event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateEventOutcome {
    Checked,
    Applied,
    Refused,
    RolledBack,
}

impl UpdateEventOutcome {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 4] = [
        Self::Checked,
        Self::Applied,
        Self::Refused,
        Self::RolledBack,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Checked => "checked",
            Self::Applied => "applied",
            Self::Refused => "refused",
            Self::RolledBack => "rolled_back",
        }
    }
}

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

/// The legacy fixed temporary name a pre-NEW-8 write used. It is not written any more; the tests
/// use it to prove a leftover from the old writer is ignored rather than mistaken for state.
#[cfg(test)]
const LEGACY_TMP_FILE: &str = "state.json.tmp";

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

impl Store {
    /// The last `limit` lines of `events.jsonl`, oldest first, each as JSON when it parses as JSON.
    ///
    /// Missing file is an empty list, not an error: a device that has never repaired anything has no
    /// events, and the panel says "none" rather than showing a failure.
    ///
    /// `limit` is clamped to [`MAX_TAIL_EVENTS`]: asking for `usize::MAX` returns the last
    /// `MAX_TAIL_EVENTS` rows, never the whole log. The log is streamed line by line and only the
    /// retained tail is held in memory, so the answer's size no longer grows with the file. For
    /// `limit <= MAX_TAIL_EVENTS` the result is exactly what the previous whole-file reader
    /// returned; a caller that truly needs every row must use [`Self::tail_events_all`].
    pub fn tail_events(&self, limit: usize) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(None, Some(limit.min(MAX_TAIL_EVENTS)))
    }

    /// Every row of `events.jsonl`, oldest first — the explicit full-read opt-in (L3039).
    ///
    /// This is the only unbounded reader, and it is named so a grep for it finds the cost: the
    /// result grows with the log. Bounded callers (the panel, `state.get`) must use
    /// [`Self::tail_events`] instead. A missing log is an empty list, as everywhere here.
    #[allow(dead_code)] // explicit opt-in API: no production caller today, exercised by tests
    pub fn tail_events_all(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(None, None)
    }

    /// Stream `events.jsonl` once, keeping only the last `retain` rows (or every row when
    /// `retain` is `None`), optionally restricted to rows whose JSON `event` starts with
    /// `prefix`. Blank lines are skipped and a non-JSON line keeps the text fallback, exactly as
    /// the whole-file reader did; a missing log is an empty list.
    fn read_event_tail(
        &self,
        prefix: Option<&str>,
        retain: Option<usize>,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        let file = match std::fs::File::open(self.data.join("events.jsonl")) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::Io(error)),
        };
        let mut tail: VecDeque<serde_json::Value> = VecDeque::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(StoreError::Io)?;
            if line.trim().is_empty() {
                continue;
            }
            let value: serde_json::Value =
                serde_json::from_str(&line).unwrap_or(serde_json::Value::String(line));
            if let Some(prefix) = prefix {
                let matched = value
                    .get("event")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|event| event.starts_with(prefix));
                if !matched {
                    continue;
                }
            }
            match retain {
                Some(0) => {}
                Some(limit) => {
                    tail.push_back(value);
                    while tail.len() > limit {
                        tail.pop_front();
                    }
                }
                None => tail.push_back(value),
            }
        }
        Ok(tail.into_iter().collect())
    }

    /// The last `limit` structured update events whose `event` starts with `prefix`.
    ///
    /// An additive reader: it filters the same JSON lines `tail_events` reads, so a legacy
    /// row stays untouched and a torn line keeps the generic reader's text fallback. A missing log
    /// is an empty answer, not a failure.
    pub fn tail_update_events(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.tail_events_with_prefix(prefix, limit)
    }

    /// The generalised reader behind the update wrapper and the B1 forward-events surface. The
    /// prefix is matched on the JSON `event` key; a legacy non-JSON line keeps the generic reader's
    /// text fallback and cannot match a closed-set prefix.
    ///
    /// `limit` is clamped to [`MAX_TAIL_EVENTS`] and applies AFTER the prefix filter, as before:
    /// the answer is the last `limit` matching rows however far back they sit, but the scan
    /// retains only those rows instead of materialising the whole log through
    /// `tail_events(usize::MAX)` (L3039). A caller that truly needs every matching row must use
    /// [`Self::tail_events_with_prefix_all`].
    pub fn tail_events_with_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(Some(prefix), Some(limit.min(MAX_TAIL_EVENTS)))
    }

    /// Every row whose JSON `event` starts with `prefix`, oldest first — the explicit full-read
    /// opt-in (L3039). Bounded callers must use [`Self::tail_events_with_prefix`] instead.
    #[allow(dead_code)] // explicit opt-in API: no production caller today, exercised by tests
    pub fn tail_events_with_prefix_all(
        &self,
        prefix: &str,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(Some(prefix), None)
    }

    /// Read the state document, or a fresh one when there is no file yet.
    ///
    /// Only `state.json` is opened. A `.tmp` left by a write that never reached its rename describes
    /// a document that was never committed, so it is not state — treating it as state is how a
    /// half-written file becomes an answer.
    pub fn load(&self) -> Result<State, StoreError> {
        let path = self.state_path();
        match fs::read(&path) {
            Ok(bytes) => {
                let document = String::from_utf8(bytes).map_err(|_| {
                    StoreError::Corrupt(format!("{} is not valid UTF-8", path.display()))
                })?;
                State::parse(&document)
                    .map_err(|error| StoreError::Corrupt(format!("{}: {error}", path.display())))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(self.initial()),
            Err(error) => Err(StoreError::Io(error)),
        }
    }

    /// Replace the state document atomically.
    ///
    /// The bytes land in a random `.tmp` sibling, are flushed to disk, and are renamed over
    /// `state.json`. The rename is the commit point: before it the old document is the document,
    /// after it the new one is, and there is no instant where a reader sees part of either. The
    /// temporary is `create_new` under an unpredictable name, so a planted `<name>.tmp` link cannot
    /// redirect the write (NEW-8).
    pub fn save(&self, state: &State) -> io::Result<()> {
        fs::create_dir_all(&self.data)?;
        let (temporary, mut file) = crate::fsutil::create_new_sibling(&self.state_path())?;
        if let Err(error) = file
            .write_all(state.to_json().as_bytes())
            .and_then(|()| file.sync_all())
        {
            drop(file);
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        drop(file);
        if let Err(error) = fs::rename(&temporary, self.state_path()) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(())
    }

    /// Record that an update check started, and what asked for it, keeping every other fact.
    ///
    /// The state document is the app's one write; a check that finds nothing must not stage an
    /// artifact, write a sidecar or change a phase, but it must leave this one line. Without it a
    /// person cannot tell "it checked when it woke" from "it never checked at all".
    pub fn record_update_check(&self, at_ms: u64, trigger: UpdateCheckTrigger) -> io::Result<()> {
        let mut state = self
            .load()
            .map_err(|error| io::Error::other(error.to_string()))?;
        state.update.last_check = Some(UpdateCheck { at_ms, trigger });
        self.save(&state)?;
        // The check's own moment and the versions it was checking. No digest is measured here and
        // no call id exists: both stay null rather than being inferred from the trigger.
        let from = state.install.version.clone();
        let to = state
            .update
            .to
            .clone()
            .unwrap_or_else(|| state.install.version.clone());
        append_update_event(
            &self.data,
            &UpdateEvent {
                name: UpdateEventName::Check,
                ts_ms: at_ms,
                from: Some(&from),
                to: Some(&to),
                sha256: None,
                outcome: UpdateEventOutcome::Checked,
                reason_kind: ReasonKind::None,
            },
        );
        Ok(())
    }
}

/// Whether `value` is exactly 64 hex characters (either case).
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// One structured update lifecycle row, with every field present so readers never guess at a key.
pub(crate) struct UpdateEvent<'a> {
    pub(crate) name: UpdateEventName,
    pub(crate) ts_ms: u64,
    pub(crate) from: Option<&'a str>,
    pub(crate) to: Option<&'a str>,
    pub(crate) sha256: Option<&'a str>,
    pub(crate) outcome: UpdateEventOutcome,
    pub(crate) reason_kind: ReasonKind,
}

/// Append one update lifecycle row to `<data>/events.jsonl`, best effort.
///
/// The row is deliberately narrow: three closed-set strings, two version strings, one validated
/// digest, one observed timestamp and a null `run_id`. No reason text, token, environment value or
/// path can reach it. A failed write is loud but never stops the state change it describes.
fn append_update_event(data: &Path, event: &UpdateEvent<'_>) {
    let line = serde_json::json!({
        "event": event.name.as_str(),
        "ts_ms": event.ts_ms,
        "from": event.from,
        "to": event.to,
        "sha256": event.sha256.filter(|digest| is_sha256_hex(digest)),
        "outcome": event.outcome.as_str(),
        "reason_kind": event.reason_kind.as_str(),
        "run_id": Option::<&str>::None,
    });
    let mut text = line.to_string();
    text.push('\n');
    // B1 review #4: the old `create_dir_all(data)` was lost when this routed through
    // `event_log::append_line`. Restore it so an audit row written before the data directory exists
    // creates the directory instead of being dropped. Best effort, like the append itself: a disk
    // failure is loud but never stops the state change this row describes.
    if let Err(error) = std::fs::create_dir_all(data) {
        eprintln!(
            "summrise-device: cannot create the data directory for the update audit: {error}"
        );
        return;
    }
    // B1: the update audit and the forward audit share one process-wide append lock so two writers
    // cannot splice a torn line into the other's row. Rotation stays the audit's own (None).
    let write = crate::event_log::append_line(&data.join("events.jsonl"), &text, None);
    if let Err(error) = write {
        eprintln!("summrise-device: cannot record the update audit event: {error}");
    }
}

/// Append the operator's `force_reinstall` override to `<data>/events.jsonl`.
///
/// The event log is the device's append-only audit. An override is an exception to a policy
/// refusal, so it is recorded with the version, the digest and the rollback time that justified it.
/// Unlike the best-effort repair event, this returns its error: an override that cannot be audited
/// must not be applied.
pub(crate) fn record_force_reinstall(
    data: &Path,
    version: &str,
    sha256: &str,
    rolled_back_at_ms: u64,
) -> io::Result<()> {
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "event": "force_reinstall",
        "version": version,
        "sha256": sha256,
        "rolled_back_at_ms": rolled_back_at_ms,
    });
    let mut text = line.to_string();
    text.push('\n');
    fs::create_dir_all(data)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("events.jsonl"))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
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
        SessionState, Update, UpdatePhase, VerdictOutcome, SCHEMA_VERSION,
    };

    /// A complete document, so a round trip compares real fields rather than defaults.
    fn sample_state(store: &Store) -> State {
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
    fn a_saved_document_round_trips() {
        let dir = TempDir::new("round-trip");
        let (store, _) = store_in(&dir);
        let state = sample_state(&store);

        store.save(&state).expect("the document saves");
        let read = store.load().expect("the document loads");

        assert_eq!(read, state);
    }

    /// The recovery a torn document needs: the bytes are kept as evidence, and the next load starts
    /// from the document the install can rebuild instead of requiring an operator to delete a file.
    #[test]
    fn a_corrupt_document_is_quarantined_before_a_fresh_start() {
        let dir = std::env::temp_dir().join(format!("summrise-store-q-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());
        std::fs::write(store.state_path(), b"{broken").expect("write a torn document");

        let quarantined = store.quarantine_state().expect("the file is moved aside");
        assert!(quarantined.exists(), "the bytes are kept as evidence");
        assert!(
            !store.state_path().exists(),
            "the corrupt document is out of the way"
        );
        let fresh = store
            .load()
            .expect("a missing document starts from the install's facts");
        assert_eq!(fresh.install.dir, dir.display().to_string());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_corrupt_document_is_an_error_not_an_absent_file() {
        let dir = TempDir::new("corrupt");
        let (store, data) = store_in(&dir);
        std::fs::create_dir_all(&data).expect("the data directory is creatable");

        std::fs::write(data.join(STATE_FILE), "{ this is not a state document")
            .expect("the fixture is written");
        let error = store.load().expect_err("corrupt JSON is not a fresh start");
        assert!(
            matches!(error, StoreError::Corrupt(_)),
            "a parse failure is Corrupt, got {error:?}"
        );

        // A document from a future schema is refused for the same reason: this build cannot say
        // what its fields mean, and guessing is how a reader shows a confident wrong answer.
        let future = serde_json::json!({
            "schema": SCHEMA_VERSION + 1,
            "install": { "dir": "", "version": "", "channel": "" },
            "baseline": { "version": "", "sha256": "", "exe": "" },
            "service": { "state": "running", "pid": 1, "startedAt": "" },
            "lastVerdict": { "ts": "", "outcome": "ok", "detail": "" },
            "sessions": [],
            "update": { "phase": "idle", "to": null }
        });
        std::fs::write(data.join(STATE_FILE), future.to_string()).expect("the fixture is written");
        let error = store
            .load()
            .expect_err("an unknown schema is not this build's state");
        assert!(matches!(error, StoreError::Corrupt(_)));
    }

    #[test]
    fn a_leftover_temporary_file_is_never_read_as_state() {
        let dir = TempDir::new("leftover-tmp");
        let (store, data) = store_in(&dir);
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        std::fs::write(data.join(LEGACY_TMP_FILE), "half a document, never renamed")
            .expect("the leftover is written");

        let fresh = store
            .load()
            .expect("a leftover .tmp is not the state file and not an error");
        assert_eq!(fresh.schema, SCHEMA_VERSION);
        assert!(fresh.sessions.is_empty());

        let state = sample_state(&store);
        store.save(&state).expect("the document saves");
        assert_eq!(store.load().expect("the document loads"), state);
        assert!(
            data.join(LEGACY_TMP_FILE).exists(),
            "the save never writes the legacy fixed name, so it cannot remove or follow it"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&data)
            .expect("the data directory is readable")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp") && name != LEGACY_TMP_FILE)
            .collect();
        assert!(
            leftovers.is_empty(),
            "the save renames its random temporary file away; leftovers: {leftovers:?}"
        );
    }

    #[test]
    fn a_temporary_file_never_shadows_a_valid_document() {
        let dir = TempDir::new("shadow");
        let (store, data) = store_in(&dir);
        let state = sample_state(&store);
        store.save(&state).expect("the document saves");
        std::fs::write(data.join(LEGACY_TMP_FILE), "a newer half-write")
            .expect("the fixture is written");

        assert_eq!(
            store.load().expect("the state file is read, not the tmp"),
            state
        );
    }

    #[test]
    fn saving_creates_the_data_directory() {
        let dir = TempDir::new("mkdir");
        let data = dir.join("nested").join("data");
        let store = Store::new(dir.join("install"), &data, Release::standalone());
        let state = sample_state(&store);

        store.save(&state).expect("the document saves");

        assert!(data.join(STATE_FILE).is_file());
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

    // ─────────────────────────────────────────────────────────────────────────────────────────────
    // Structured update lifecycle events
    // ─────────────────────────────────────────────────────────────────────────────────────────────

    const UPDATE_EVENT_KEYS: [&str; 8] = [
        "event",
        "ts_ms",
        "from",
        "to",
        "sha256",
        "outcome",
        "reason_kind",
        "run_id",
    ];

    fn audit_rows(dir: &TempDir) -> Vec<serde_json::Value> {
        let path = dir.join("data").join("events.jsonl");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("the event log is readable: {error}"),
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("each event is one JSON object"))
            .collect()
    }

    fn write_result_with_reason(
        store: &Store,
        outcome: &str,
        version: Option<&str>,
        sha256: Option<&str>,
        reason: Option<&str>,
        reason_kind: Option<&str>,
        at_ms: u64,
    ) {
        let mut document = serde_json::json!({ "outcome": outcome, "at_ms": at_ms });
        if let Some(version) = version {
            document["version"] = serde_json::json!(version);
        }
        if let Some(sha256) = sha256 {
            document["sha256"] = serde_json::json!(sha256);
        }
        if let Some(reason) = reason {
            document["reason"] = serde_json::json!(reason);
        }
        if let Some(reason_kind) = reason_kind {
            document["reason_kind"] = serde_json::json!(reason_kind);
        }
        let path = store.swap_result_path();
        fs::create_dir_all(path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        fs::write(path, document.to_string()).expect("the supervisor's result is written");
    }

    #[test]
    fn update_audit_closed_sets_have_exactly_the_documented_spellings() {
        use crate::update::ReasonKind;

        let events: Vec<&str> = UpdateEventName::ALL
            .iter()
            .map(|name| name.as_str())
            .collect();
        assert_eq!(events, ["update.check", "update.applied", "update.refused"]);
        let outcomes: Vec<&str> = UpdateEventOutcome::ALL
            .iter()
            .map(|outcome| outcome.as_str())
            .collect();
        assert_eq!(outcomes, ["checked", "applied", "refused", "rolled_back"]);
        let reasons: Vec<&str> = ReasonKind::ALL.iter().map(|kind| kind.as_str()).collect();
        assert_eq!(
            reasons,
            [
                "none",
                "request",
                "signature",
                "digest",
                "version",
                "health",
                "policy",
                "rollback",
                "unspecified",
            ]
        );
    }

    #[test]
    fn update_audit_check_writes_one_complete_row_and_no_free_text() {
        let dir = TempDir::new("audit-check");
        let (store, _) = store_in(&dir);
        saved(&store);
        let from = store.load().expect("the document loads").install.version;

        store
            .record_update_check(1_700_000_000_123, UpdateCheckTrigger::Start)
            .expect("the check is recorded");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1, "one check, one row");
        let row = &rows[0];
        let object = row.as_object().expect("an event is a JSON object");
        assert_eq!(object.len(), UPDATE_EVENT_KEYS.len());
        for key in UPDATE_EVENT_KEYS {
            assert!(object.contains_key(key), "every row carries `{key}`");
        }
        assert_eq!(row["event"], "update.check");
        assert_eq!(row["ts_ms"], 1_700_000_000_123u64);
        assert_eq!(row["from"], from);
        assert_eq!(row["outcome"], "checked");
        assert_eq!(row["reason_kind"], "none");
        assert!(row["run_id"].is_null(), "no call context is invented");
        let text = fs::read_to_string(dir.join("data").join("events.jsonl")).unwrap();
        assert!(
            !text.contains("start"),
            "the trigger is not copied as free text"
        );
    }

    #[test]
    fn update_audit_applied_emits_exactly_once() {
        let dir = TempDir::new("audit-applied");
        let (store, _) = store_in(&dir);
        saved(&store);
        let from = store.load().expect("the document loads").install.version;
        let sha = "ab".repeat(32);
        write_result_with_sha(&store, "applied", Some("2.0.4"), Some(&sha), 1_000);

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1, "one applied result, one row");
        let row = &rows[0];
        assert_eq!(row["event"], "update.applied");
        assert_eq!(row["ts_ms"], 1_000u64);
        assert_eq!(row["from"], from);
        assert_eq!(row["to"], "2.0.4");
        assert_eq!(row["sha256"], sha);
        assert_eq!(row["outcome"], "applied");
        assert_eq!(row["reason_kind"], "none");
        assert!(row["run_id"].is_null());

        let mut again = store.load().expect("the document loads");
        assert!(!store
            .apply_swap_result(&mut again)
            .expect("the dedupe holds"));
        assert_eq!(
            audit_rows(&dir).len(),
            1,
            "a second reconcile emits nothing"
        );
    }

    #[test]
    fn update_audit_refusal_never_copies_its_free_text_reason() {
        let dir = TempDir::new("audit-refused");
        let (store, _) = store_in(&dir);
        saved(&store);
        let secret = "ghp_do_not_copy_this_token";
        write_result_with_reason(
            &store,
            "refused",
            None,
            None,
            Some(secret),
            Some("signature"),
            2_000,
        );

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["event"], "update.refused");
        assert_eq!(row["outcome"], "refused");
        assert_eq!(row["reason_kind"], "signature");
        assert!(row["sha256"].is_null());
        let text = fs::read_to_string(dir.join("data").join("events.jsonl")).unwrap();
        assert!(
            !text.contains(secret),
            "no secret or free text in the audit row"
        );
        assert!(
            store.load().unwrap().last_verdict.detail.contains(secret),
            "the free text stays in the operator-facing verdict"
        );
    }

    #[test]
    fn update_audit_legacy_rolled_back_result_is_honest_and_unspecified() {
        let dir = TempDir::new("audit-rollback");
        let (store, _) = store_in(&dir);
        saved(&store);
        write_result_with_sha(
            &store,
            "rolled_back",
            Some("2.0.5"),
            Some("not-a-digest"),
            3_000,
        );

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            row["event"], "update.refused",
            "there is no fourth event type"
        );
        assert_eq!(row["outcome"], "rolled_back");
        assert_eq!(row["to"], "2.0.5");
        assert!(row["sha256"].is_null(), "a bad digest is not a digest");
        assert_eq!(
            row["reason_kind"], "unspecified",
            "legacy free text is not classified"
        );
    }

    #[test]
    fn update_audit_boot_claim_emits_once_and_short_circuit_emits_none() {
        let dir = TempDir::new("audit-boot");
        let (store, _) = store_in(&dir);
        let mut state = saved(&store);
        let previous = state.install.version.clone();
        state.install.version = "2.0.9".to_owned();

        assert!(store.record_version_change(&mut state, &previous, 4_000));
        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["event"], "update.applied");
        assert_eq!(rows[0]["ts_ms"], 4_000u64);
        assert_eq!(rows[0]["from"], previous);
        assert_eq!(rows[0]["to"], "2.0.9");
        assert_eq!(rows[0]["outcome"], "applied");
        assert_eq!(rows[0]["reason_kind"], "none");
        assert!(
            rows[0]["sha256"].is_null(),
            "a boot claim has no measured digest"
        );

        let mut state = store.load().expect("the document loads");
        assert!(!store.record_version_change(&mut state, "2.0.9", 5_000));
        assert_eq!(audit_rows(&dir).len(), 1, "an early return emits nothing");
    }

    #[test]
    fn update_audit_tail_filters_prefix_and_limit() {
        let dir = TempDir::new("audit-tail");
        let (store, _) = store_in(&dir);
        saved(&store);
        store
            .record_update_check(1_000, UpdateCheckTrigger::Start)
            .unwrap();
        store
            .record_update_check(2_000, UpdateCheckTrigger::Schedule)
            .unwrap();
        let path = dir.join("data").join("events.jsonl");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("not json at all\n");
        fs::write(&path, text).unwrap();

        let all = store.tail_events(10).expect("the generic tail still works");
        assert_eq!(all.len(), 3, "a non-JSON line survives as text");
        assert_eq!(
            all[2],
            serde_json::Value::String("not json at all".to_owned())
        );

        let updates = store
            .tail_update_events("update.", 1)
            .expect("the filtered tail reads");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["ts_ms"], 2_000u64);
        let none = store
            .tail_update_events("repair.", 10)
            .expect("a foreign prefix reads");
        assert!(none.is_empty());
    }

    /// B1: the generalised prefix reader bounds AFTER filtering and serves the forward tail with
    /// the same oldest-first shape as the update tail. Legacy lines stay untouched.
    #[test]
    fn tail_events_with_prefix_filters_and_bounds() {
        let dir =
            std::env::temp_dir().join(format!("summrise-store-prefix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());
        let mut text = String::new();
        for n in 0..5 {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
        }
        text.push_str("{\"event\":\"update.applied\",\"n\":9}\n");
        text.push_str("a legacy line that is not JSON at all\n");
        std::fs::write(dir.join("events.jsonl"), text).expect("the fixture log");

        let forward = store
            .tail_events_with_prefix("forward.", 3)
            .expect("the reader");
        assert_eq!(
            forward.len(),
            3,
            "the limit applies AFTER the prefix filter"
        );
        assert_eq!(forward[0]["n"], 2, "oldest first within the bounded tail");
        assert_eq!(forward[2]["n"], 4);
        let update = store
            .tail_events_with_prefix("update.", 10)
            .expect("the reader");
        assert_eq!(update.len(), 1);
        let all = store.tail_events(usize::MAX).expect("the generic reader");
        assert_eq!(
            all.len(),
            7,
            "legacy lines are still readable and unmodified"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// L3039: the bounded readers clamp any limit (including `usize::MAX`) to `MAX_TAIL_EVENTS`
    /// and keep only that tail, while the full log is reachable solely through the explicit
    /// `*_all` opt-ins. A zero limit and a missing log stay empty, as before.
    #[test]
    fn tail_events_limit_is_clamped_and_all_is_explicit_opt_in() {
        let dir = std::env::temp_dir().join(format!("summrise-store-clamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());

        assert!(store.tail_events(10).expect("missing log").is_empty());
        assert!(store.tail_events_all().expect("missing log").is_empty());

        let total = MAX_TAIL_EVENTS + 5;
        let mut text = String::new();
        for n in 0..total {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
        }
        std::fs::write(dir.join("events.jsonl"), text).expect("the fixture log");

        let clamped = store.tail_events(usize::MAX).expect("the clamped reader");
        assert_eq!(clamped.len(), MAX_TAIL_EVENTS, "usize::MAX is clamped");
        assert_eq!(clamped[0]["n"], 5, "oldest first within the retained tail");
        assert_eq!(clamped[MAX_TAIL_EVENTS - 1]["n"], total - 1);
        assert_eq!(
            store
                .tail_events(MAX_TAIL_EVENTS + 500)
                .expect("an over-limit reader")
                .len(),
            MAX_TAIL_EVENTS
        );
        assert!(
            store.tail_events(0).expect("a zero limit").is_empty(),
            "a zero limit stays empty"
        );

        let all = store.tail_events_all().expect("the explicit opt-in");
        assert_eq!(all.len(), total, "the opt-in still returns every row");
        assert_eq!(all[0]["n"], 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// L3039: the prefix reader bounds AFTER filtering (sparse matches far back in the log are
    /// still found) yet never retains more than the clamped limit, and its `*_all` opt-in
    /// returns every match. This is the regression guard for replacing the internal
    /// `tail_events(usize::MAX)` whole-log materialisation with a streaming scan.
    #[test]
    fn tail_events_with_prefix_bounds_after_filter_without_materialising_all() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-store-prefix-bound-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());

        // Sparse matches: three forward rows separated by twenty update rows each.
        let mut text = String::new();
        for n in 0..3 {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
            for m in 0..20 {
                text.push_str(&format!("{{\"event\":\"update.applied\",\"m\":{m}}}\n"));
            }
        }
        std::fs::write(dir.join("events.jsonl"), &text).expect("the fixture log");
        let sparse = store
            .tail_events_with_prefix("forward.", 2)
            .expect("the sparse reader");
        assert_eq!(sparse.len(), 2, "the limit applies after the filter");
        assert_eq!(sparse[0]["n"], 1);
        assert_eq!(sparse[1]["n"], 2);
        assert_eq!(
            store
                .tail_events_with_prefix("forward.", usize::MAX)
                .expect("the clamped prefix reader")
                .len(),
            3
        );
        assert_eq!(
            store
                .tail_events_with_prefix_all("forward.")
                .expect("the explicit opt-in")
                .len(),
            3
        );

        // Over-limit matches interleaved with other rows: the bounded reader clamps, the
        // opt-in does not.
        let mut text = String::new();
        for n in 0..(MAX_TAIL_EVENTS + 3) {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
            text.push_str("{\"event\":\"update.applied\",\"n\":0}\n");
        }
        std::fs::write(dir.join("events.jsonl"), text).expect("the second fixture log");
        let clamped = store
            .tail_events_with_prefix("forward.", usize::MAX)
            .expect("the clamped prefix reader");
        assert_eq!(
            clamped.len(),
            MAX_TAIL_EVENTS,
            "the prefix limit is clamped"
        );
        assert_eq!(clamped[0]["n"], 3, "oldest first within the retained tail");
        assert_eq!(
            store
                .tail_events_with_prefix_all("forward.")
                .expect("the explicit opt-in")
                .len(),
            MAX_TAIL_EVENTS + 3
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// B1 review #4: routing the update audit through `event_log::append_line` lost the old
    /// `create_dir_all(data)`. A row written before the data directory exists must CREATE it rather
    /// than dropping the audit line with an `eprintln!`.
    #[test]
    fn update_audit_creates_a_missing_data_directory() {
        let dir = TempDir::new("audit-mkdir");
        let data = dir.join("not-yet-created").join("data");
        assert!(!data.exists(), "the fixture has no data directory yet");
        append_update_event(
            &data,
            &UpdateEvent {
                name: UpdateEventName::Applied,
                ts_ms: 1234,
                from: Some("1.0.0"),
                to: Some("1.0.1"),
                sha256: None,
                outcome: UpdateEventOutcome::Applied,
                reason_kind: ReasonKind::None,
            },
        );
        let text =
            fs::read_to_string(data.join("events.jsonl")).expect("the audit row was written");
        let row: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON row");
        assert_eq!(row["event"], "update.applied");
        assert_eq!(row["outcome"], "applied");
    }
}
