//! Boot-scoped, bounded store of accepted runs with an optional private durable key ledger.
//!
//! A live run is the executor's own record of a command it accepted: the canonical request it
//! agreed to, the state it can actually confirm, and a bounded window of captured output. The
//! live runs stay in memory for one device process's boot; `LiveRuns::load` additionally opens
//! `<data>`'s bounded dedupe ledger so a lost-response retry after a restart replays the original
//! id instead of spawning a second process. `LiveRuns::new` remains in-memory only for tests.
//! There is deliberately no global or `OnceLock` instance, no logging, and no id, path, output
//! byte or request inside an error or `Debug` sentence. Shared owners hold the store in an `Arc`.
//!
//! Task 1 lands the store before its callers (the `Runs` lifecycle, idempotency, accept and status
//! tools). Until those callers land, only the tests construct these items, so the whole module is
//! dead code in a production build and this allowance remains necessary.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::runs_dedupe::{key_digest, request_digest, DedupeLog, DedupeRow, DEDUPE_V};

/// The most live runs retained per boot. Beyond this the oldest accepted run is evicted first.
pub(crate) const LIVE_MAX_RUNS: usize = 64;

/// The most output bytes retained for one live run. Bytes beyond this window are cut and the run
/// is flagged `output_truncated`; nothing is ever spilled to disk.
pub(crate) const LIVE_MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// The most bytes an idempotency key may have. A longer key is refused whole — never truncated,
/// never stored. Measured in bytes, not characters.
pub(crate) const LIVE_MAX_KEY_BYTES: usize = 128;

/// The most bytes one status page returns to a caller.
pub(crate) const LIVE_MAX_STATUS_PAGE: usize = 64 * 1024;

/// The executor-confirmed state of a live run.
///
/// `Unknown` is the honest answer when a terminal outcome cannot be confirmed: it is never a
/// success, never empty and never "stopped", and it carries no fabricated exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunState {
    Accepted,
    Running,
    Succeeded(i32),
    Failed(i32),
    TimedOut,
    Signalled,
    Cancelled,
    Unknown,
}

impl RunState {
    /// The wire spelling of this state.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RunState::Accepted => "accepted",
            RunState::Running => "running",
            RunState::Succeeded(_) => "succeeded",
            RunState::Failed(_) => "failed",
            RunState::TimedOut => "timed_out",
            RunState::Signalled => "signalled",
            RunState::Cancelled => "cancelled",
            RunState::Unknown => "unknown",
        }
    }

    /// Whether the executor actually confirmed the run finished. `Unknown` is deliberately not
    /// terminal: no finish time may be invented for it.
    fn is_confirmed_terminal(self) -> bool {
        matches!(
            self,
            RunState::Succeeded(_)
                | RunState::Failed(_)
                | RunState::TimedOut
                | RunState::Signalled
                | RunState::Cancelled
        )
    }
}

/// One accepted run.
///
/// No `Debug` derive: a derived formatter would print the canonical request and captured output
/// bytes, and letting this value reach an error sentence would leak them.
pub(crate) struct LiveRun {
    pub id: String,
    pub key: Option<String>,
    pub request: String,
    pub state: RunState,
    pub output: Vec<u8>,
    pub output_truncated: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    /// Absolute byte offset in the full output stream of `output[0]`. This is an internal cursor
    /// base: when the bounded window slides, a cursor older than this is `pruned`, not an empty
    /// page. It is not part of the public contract.
    output_base: u64,
}

/// The typed result of presenting a key at accept time. No variant carries the request, the
/// output, a host path or a secret, so none can leak through a formatted error.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AcceptOutcome {
    /// A new run was recorded with this id.
    New(String),
    /// The same key and identical canonical request were already accepted under this id.
    Replay(String),
    /// This key was already accepted for a different canonical request.
    Conflict,
    /// The key exceeded [`LIVE_MAX_KEY_BYTES`]; nothing was recorded.
    InvalidKey,
    /// The private durable ledger could not be opened or written; nothing was recorded. This
    /// variant carries no data — no path, key or request can leak through a formatted error.
    StoreUnavailable,
}

/// A bounded view of one live run.
///
/// No `Debug` derive: `output` holds captured bytes that must not reach an error sentence.
pub(crate) struct StatusPage {
    pub state: RunState,
    pub output: Vec<u8>,
    pub cursor: u64,
    pub next_cursor: Option<u64>,
    pub truncated: bool,
    pub pruned: bool,
}

/// Everything one critical section protects. Holding the live runs and the private ledger behind
/// a single `Mutex` makes an accept (or a remove) one atomic step: a live reservation and its
/// durable row can never disagree when two callers race.
struct LiveState {
    runs: VecDeque<LiveRun>,
    /// `None` for the deliberately in-memory `new()` store; `Some` for a durable `load()`.
    log: Option<DedupeLog>,
    /// False only when a durable `load` failed or a later write failed. `new()` is not broken:
    /// its in-memory-only mode is an intentional test seam, not an unavailable store.
    store_ok: bool,
}

/// A bounded live-run store with an optional durable key ledger. The entries are
/// insertion-ordered; a small `VecDeque` keeps FIFO eviction deterministic without a new
/// dependency, and key lookups are linear over at most [`LIVE_MAX_RUNS`] entries. A poisoned lock
/// is recovered rather than allowed to hide corrupt shared state: the critical section only
/// touches this one collection.
pub(crate) struct LiveRuns {
    inner: Mutex<LiveState>,
}

/// Wall-clock milliseconds since the Unix epoch, used only for the two honest timestamps.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Build one bounded page from a retained run. Kept as a pure function so the cursor and
/// `next_cursor` rules are testable independently of the fixed 64 KiB page constant.
fn build_page(run: &LiveRun, cursor: u64, page_cap: usize) -> StatusPage {
    let base = run.output_base;
    let retained = run.output.len();
    // A cursor older than the retained window is pruned, not an empty page. The bytes still
    // present are returned from the window's start so the caller can resume from next_cursor.
    let pruned = cursor < base;
    let offset = (cursor.saturating_sub(base)) as usize;
    let offset = offset.min(retained);
    let stop = offset.saturating_add(page_cap).min(retained);
    let output = run.output[offset..stop].to_vec();
    let next_cursor = if stop < retained {
        Some(base.saturating_add(stop as u64))
    } else {
        None
    };
    StatusPage {
        state: run.state,
        output,
        cursor,
        next_cursor,
        truncated: run.output_truncated,
        pruned,
    }
}

impl LiveRuns {
    /// Create an empty in-memory store for one boot. No path is read and no ledger is opened;
    /// dedupe is live-only. Kept unchanged for the boot-scoped tests and caller-supplied stores.
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(LiveState {
                runs: VecDeque::new(),
                log: None,
                store_ok: true,
            }),
        }
    }

    /// Open a durable store over `<data>`. A new instance models a device restart: live runs are
    /// empty, but the private ledger is reopened so a retried key replays its original id.
    ///
    /// A load failure is remembered as a broken store and never silently treated as an empty
    /// ledger; such a store refuses every accept with [`AcceptOutcome::StoreUnavailable`] before
    /// mutating anything. No path or key reaches an error sentence.
    pub(crate) fn load(data: &Path) -> Self {
        let log = DedupeLog::load(data).ok();
        let store_ok = log.is_some();
        Self {
            inner: Mutex::new(LiveState {
                runs: VecDeque::new(),
                log,
                store_ok,
            }),
        }
    }

    /// Accept a canonical `request` under an optional executor-confirmed `key`.
    ///
    /// `InvalidKey` is returned before any mutation for a key over [`LIVE_MAX_KEY_BYTES`]. The
    /// live set is consulted first: a live key replays only when the full canonical request string
    /// matches byte for byte (no hash, no truncation); otherwise it is a `Conflict`. When no live
    /// entry matches, a keyed accept consults the durable ledger by key digest: an identical
    /// request digest replays the original id with no new live entry, a different digest conflicts,
    /// and an absent key is reserved durably *before* a live run is created. A broken or unwritable
    /// store returns [`AcceptOutcome::StoreUnavailable`] before any live mutation. A fresh key
    /// records a new run in state [`RunState::Accepted`]; a new run beyond the cap evicts the
    /// oldest first.
    pub(crate) fn accept(&self, id: &str, key: Option<&str>, request: &str) -> AcceptOutcome {
        if let Some(key) = key {
            if key.len() > LIVE_MAX_KEY_BYTES {
                return AcceptOutcome::InvalidKey;
            }
        }

        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        // Live-first exact-string lookup: nothing here hashes a request or touches the ledger.
        if let Some(key) = key {
            if let Some(existing) = state
                .runs
                .iter()
                .find(|run| run.key.as_deref() == Some(key))
            {
                return if existing.request == request {
                    AcceptOutcome::Replay(existing.id.clone())
                } else {
                    AcceptOutcome::Conflict
                };
            }
        }

        // A durable store that could not be opened or written refuses before any mutation.
        if !state.store_ok {
            return AcceptOutcome::StoreUnavailable;
        }

        // No live match: a key already known durably replays or conflicts without reserving a
        // second run. `DedupeLog::find` compares the key digest internally, so the raw key never
        // leaves this call and no raw key is held on disk.
        if let Some(key) = key {
            if let Some(row) = state.log.as_ref().and_then(|log| log.find(key)) {
                let same_request = row.request_sha256 == request_digest(request);
                let found_id = row.id.clone();
                return if same_request {
                    AcceptOutcome::Replay(found_id)
                } else {
                    AcceptOutcome::Conflict
                };
            }
        }

        // Reserve durably first so a write failure cannot leave a live run whose key is missing
        // from the ledger. An in-memory `new()` store has no log and keeps the original behaviour.
        if let (Some(key), Some(log)) = (key, state.log.as_mut()) {
            let row = DedupeRow {
                v: DEDUPE_V,
                key_sha256: key_digest(key),
                request_sha256: request_digest(request),
                id: id.to_owned(),
                accepted_at_ms: now_ms(),
            };
            if log.push(&row).is_err() {
                state.store_ok = false;
                return AcceptOutcome::StoreUnavailable;
            }
        }

        state.runs.push_back(LiveRun {
            id: id.to_owned(),
            key: key.map(str::to_owned),
            request: request.to_owned(),
            state: RunState::Accepted,
            output: Vec::new(),
            output_truncated: false,
            started_at_ms: now_ms(),
            finished_at_ms: None,
            output_base: 0,
        });
        while state.runs.len() > LIVE_MAX_RUNS {
            state.runs.pop_front();
        }
        AcceptOutcome::New(id.to_owned())
    }

    /// Undo a reservation whose spawn failed. The executor accepts before spawning so a duplicate
    /// can be refused before any side effect; when the spawn itself fails, the reservation must
    /// vanish entirely — never be marked `Unknown`, which would leave a live record (status would
    /// answer `unknown`, not `no_such_run`) and wedge the key into a replay. The key is also
    /// forgotten in the durable ledger, so a restart does not replay a dead id. Returns whether a
    /// matching live run was removed; an unknown id is a no-op.
    pub(crate) fn remove(&self, id: &str) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = state.runs.iter().position(|run| run.id == id) {
            let key = state.runs[index].key.clone();
            state.runs.remove(index);
            // `forget` takes the raw key and digests it internally. A failed rewrite restores the
            // row and returns false: conservative, since the key stays reserved rather than
            // claiming a release that did not reach disk.
            if let (Some(key), Some(log)) = (key.as_deref(), state.log.as_mut()) {
                let _ = log.forget(key);
            }
            true
        } else {
            false
        }
    }

    /// Record the state the executor can actually confirm. A confirmed terminal state stamps a
    /// finish time once; `Unknown` never does, because its finish was not observed.
    pub(crate) fn set_state(&self, id: &str, state: RunState) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(run) = guard.runs.iter_mut().find(|run| run.id == id) {
            run.state = state;
            if state.is_confirmed_terminal() && run.finished_at_ms.is_none() {
                run.finished_at_ms = Some(now_ms());
            }
        }
    }

    /// Append captured output, keeping the most recent [`LIVE_MAX_OUTPUT_BYTES`] bytes. Bytes cut
    /// from the front advance the retained window's base; bytes cut from this append are also
    /// dropped. Either cut flags `output_truncated` honestly. An unknown id records nothing.
    pub(crate) fn append_output(&self, id: &str, bytes: &[u8]) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(run) = guard.runs.iter_mut().find(|run| run.id == id) {
            let cap = LIVE_MAX_OUTPUT_BYTES;
            let keep_new = bytes.len().min(cap);
            let skip_new = bytes.len() - keep_new;
            let keep_old = cap - keep_new;
            let drop_old = run.output.len().saturating_sub(keep_old);
            if drop_old > 0 {
                run.output.drain(..drop_old);
            }
            // The first retained byte moved past everything dropped from the front plus
            // everything skipped at the front of this append.
            run.output_base = run.output_base.saturating_add((drop_old + skip_new) as u64);
            run.output.extend_from_slice(&bytes[skip_new..]);
            if drop_old > 0 || skip_new > 0 {
                run.output_truncated = true;
            }
            debug_assert!(run.output.len() <= cap);
        }
    }

    /// Return one bounded status page for a live run, or `None` when this boot has no such run.
    /// A cursor older than the retained window comes back with `pruned: true` rather than as an
    /// empty success; `next_cursor` is present only while bytes remain in the window.
    pub(crate) fn page(&self, id: &str, cursor: u64) -> Option<StatusPage> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let run = guard.runs.iter().find(|run| run.id == id)?;
        Some(build_page(run, cursor, LIVE_MAX_STATUS_PAGE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replayed_key_returns_the_same_id() {
        let store = LiveRuns::new();
        let first = store.accept("id-1", Some("key"), "cmd --flag");
        assert!(matches!(first, AcceptOutcome::New(ref id) if id == "id-1"));

        // A second client presents the same key and the identical canonical request: the
        // executor confirms the replay and returns the FIRST id, spawning no second run.
        let replay = store.accept("id-2", Some("key"), "cmd --flag");
        assert!(matches!(replay, AcceptOutcome::Replay(ref id) if id == "id-1"));
        assert!(
            store.page("id-2", 0).is_none(),
            "no second run was recorded"
        );
        assert!(store.page("id-1", 0).is_some());
    }

    #[test]
    fn a_key_reused_with_a_different_request_is_a_conflict() {
        let store = LiveRuns::new();
        assert!(matches!(
            store.accept("id-1", Some("key"), "cmd --one"),
            AcceptOutcome::New(_)
        ));

        // The same key with a different canonical request is refused before any new run.
        assert!(matches!(
            store.accept("id-2", Some("key"), "cmd --two"),
            AcceptOutcome::Conflict
        ));
        assert!(
            store.page("id-2", 0).is_none(),
            "no conflicting run was recorded"
        );
    }

    #[test]
    fn output_is_bounded_and_an_old_cursor_is_pruned() {
        let store = LiveRuns::new();
        assert!(matches!(
            store.accept("r-1", None, "req"),
            AcceptOutcome::New(_)
        ));
        // A cursor taken before output arrives; it must be recognized as stale later.
        assert_eq!(store.page("r-1", 0).expect("live run").cursor, 0);

        // Grow past the retained window so bytes fall out of its head.
        let noise: Vec<u8> = (0..LIVE_MAX_OUTPUT_BYTES + 128)
            .map(|i| (i % 251) as u8)
            .collect();
        store.append_output("r-1", &noise);

        let page = store.page("r-1", 0).expect("live run");
        assert!(page.truncated, "cut output must be flagged");
        assert!(
            page.pruned,
            "a cursor older than the retained window is pruned"
        );
        assert!(
            page.output.len() <= LIVE_MAX_OUTPUT_BYTES,
            "output stays bounded"
        );
        assert_eq!(
            page.output.len(),
            LIVE_MAX_OUTPUT_BYTES,
            "the window is full"
        );
        assert_eq!(
            page.output[0], noise[128],
            "the oldest 128 bytes were dropped"
        );

        // A cursor at the retained window's start is honest, not pruned.
        let fresh = store.page("r-1", 128).expect("live run");
        assert!(!fresh.pruned);
        assert_eq!(fresh.output.len(), LIVE_MAX_OUTPUT_BYTES);
        assert_eq!(
            fresh.next_cursor, None,
            "one page covers the retained window"
        );

        // Paging internals: with a smaller page cap a next_cursor appears only while bytes
        // remain, and never on the final page.
        let guard = store.inner.lock().unwrap_or_else(|e| e.into_inner());
        let run = guard.runs.front().expect("one run");
        let first = build_page(run, 128, 4);
        assert_eq!(first.output.len(), 4);
        assert_eq!(first.next_cursor, Some(132));
        assert!(!first.pruned);
        let last = build_page(run, 128 + LIVE_MAX_OUTPUT_BYTES as u64 - 4, 4);
        assert_eq!(last.output.len(), 4);
        assert_eq!(last.next_cursor, None, "no next cursor on the final page");
    }

    #[test]
    fn an_unconfirmed_live_run_is_unknown_not_success() {
        let store = LiveRuns::new();
        assert!(matches!(
            store.accept("r-1", None, "req"),
            AcceptOutcome::New(_)
        ));
        store.set_state("r-1", RunState::Unknown);

        let page = store.page("r-1", 0).expect("live run");
        assert_eq!(page.state, RunState::Unknown);
        assert_eq!(page.state.as_str(), "unknown");
        assert!(
            !matches!(page.state, RunState::Succeeded(_) | RunState::Failed(_)),
            "an unconfirmed run must never be reported with a terminal outcome"
        );

        let guard = store.inner.lock().unwrap_or_else(|e| e.into_inner());
        let run = guard.runs.front().expect("one run");
        assert_eq!(
            run.finished_at_ms, None,
            "no finish time is fabricated for unknown"
        );
    }

    #[test]
    fn a_fresh_store_has_no_live_run() {
        let first = LiveRuns::new();
        assert!(matches!(
            first.accept("r-1", None, "req"),
            AcceptOutcome::New(_)
        ));

        // A second store models a fresh boot: it knows nothing from the first.
        let second = LiveRuns::new();
        assert!(second.page("r-1", 0).is_none());
    }

    #[test]
    fn the_oldest_live_run_is_evicted_at_the_cap() {
        let store = LiveRuns::new();
        for i in 1..=LIVE_MAX_RUNS + 1 {
            let id = format!("r-{i}");
            assert!(matches!(
                store.accept(&id, None, "req"),
                AcceptOutcome::New(_)
            ));
        }
        assert!(store.page("r-1", 0).is_none(), "the oldest run was evicted");
        for i in 2..=LIVE_MAX_RUNS + 1 {
            let id = format!("r-{i}");
            assert!(store.page(&id, 0).is_some(), "{id} should remain");
        }
    }

    #[test]
    fn a_removed_reservation_is_no_such_run_and_frees_the_key() {
        let store = LiveRuns::new();
        assert!(matches!(
            store.accept("id-1", Some("key"), "cmd"),
            AcceptOutcome::New(_)
        ));

        assert!(store.remove("id-1"), "the reservation was removed");
        assert!(
            store.page("id-1", 0).is_none(),
            "the removed id is no_such_run, never an unknown live run"
        );
        assert!(
            matches!(
                store.accept("id-2", Some("key"), "cmd"),
                AcceptOutcome::New(ref id) if id == "id-2"
            ),
            "the same key with the same request is New again, not a Replay"
        );

        // Removing an id that is not live is harmless and says so.
        assert!(!store.remove("never-accepted"));
    }

    #[test]
    fn an_over_long_key_is_refused_without_being_stored() {
        let store = LiveRuns::new();
        let long_key = "k".repeat(LIVE_MAX_KEY_BYTES + 1);
        assert!(matches!(
            store.accept("r-1", Some(&long_key), "req"),
            AcceptOutcome::InvalidKey
        ));
        assert!(store.page("r-1", 0).is_none(), "no run was created");

        // A key exactly at the cap is accepted and stored intact.
        let exact = "k".repeat(LIVE_MAX_KEY_BYTES);
        assert!(matches!(
            store.accept("r-2", Some(&exact), "req"),
            AcceptOutcome::New(_)
        ));
        let guard = store.inner.lock().unwrap_or_else(|e| e.into_inner());
        let run = guard.runs.front().expect("one run");
        assert_eq!(run.key.as_deref(), Some(exact.as_str()), "never truncated");
    }

    // ---- Durable-aware accept/remove (Task 3) --------------------------------------------------

    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A private temp data dir, removed on drop. No fixture outside a temp dir is touched.
    struct TestData(PathBuf);

    impl TestData {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock is after the epoch")
                .as_nanos();
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "summrise-runs-live-{}-{nanos}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp data dir");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TestData {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_data() -> TestData {
        TestData::new()
    }

    #[test]
    fn a_durable_key_replays_after_a_simulated_restart() {
        let dir = temp_data();
        let first = LiveRuns::load(dir.path());
        assert!(matches!(
            first.accept("run-1", Some("k"), "cmd --flag"),
            AcceptOutcome::New(_)
        ));

        // A new instance over the same <data> models a device restart. The lost-response retry
        // replays the original id and does not reserve a second run.
        let restarted = LiveRuns::load(dir.path());
        assert!(
            matches!(
                restarted.accept("run-2", Some("k"), "cmd --flag"),
                AcceptOutcome::Replay(ref id) if id == "run-1"
            ),
            "the same key and request replay the original id"
        );
        assert!(
            restarted.page("run-2", 0).is_none(),
            "no second run was reserved"
        );
    }

    #[test]
    fn a_durable_key_with_a_different_request_is_a_conflict_after_restart() {
        let dir = temp_data();
        let first = LiveRuns::load(dir.path());
        assert!(matches!(
            first.accept("run-1", Some("k"), "cmd --one"),
            AcceptOutcome::New(_)
        ));

        // The same key with a different canonical request is refused across the restart.
        let restarted = LiveRuns::load(dir.path());
        assert!(matches!(
            restarted.accept("run-2", Some("k"), "cmd --two"),
            AcceptOutcome::Conflict
        ));
        assert!(
            restarted.page("run-2", 0).is_none(),
            "no conflicting run was reserved"
        );
    }

    #[test]
    fn a_failed_spawn_releases_the_durable_key() {
        let dir = temp_data();
        let first = LiveRuns::load(dir.path());
        assert!(matches!(
            first.accept("run-1", Some("k"), "cmd"),
            AcceptOutcome::New(_)
        ));

        // The spawn failed: undo the reservation in both the live and the durable layer.
        assert!(first.remove("run-1"), "the live reservation was removed");

        let restarted = LiveRuns::load(dir.path());
        assert!(
            matches!(
                restarted.accept("run-2", Some("k"), "cmd"),
                AcceptOutcome::New(ref id) if id == "run-2"
            ),
            "the released key is New again, not a Replay of a dead id"
        );
    }

    #[test]
    fn an_unwritable_dedupe_log_refuses_before_any_reservation() {
        // A regular file where a data directory is expected: joining the ledger name under it
        // yields ENOTDIR, so DedupeLog::load fails and LiveRuns::load remembers a broken store.
        let dir = temp_data();
        let not_a_dir = dir.path().join("not-a-dir");
        fs::write(&not_a_dir, b"plain file").expect("create a regular file");

        let store = LiveRuns::load(&not_a_dir);
        assert!(matches!(
            store.accept("run-1", Some("k"), "cmd"),
            AcceptOutcome::StoreUnavailable
        ));
        assert!(
            store.page("run-1", 0).is_none(),
            "nothing was reserved when the ledger is unavailable"
        );
    }
}
