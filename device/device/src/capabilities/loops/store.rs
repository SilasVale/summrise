//! The loops registry: in-memory running loop + bounded report history, persisted to
//! `<data>/loops.jsonl` as an atomic rewrite of the newest reports.
//!
//! A report line is the complete latest state of one loop, so a reload keeps the last line per
//! `loop_id`. A report whose state is still `running` at boot is marked `interrupted` (never
//! resumed) and written back. The file keeps at most 50 loops and 1 MiB; the oldest loops go
//! first, and a single oversized report drops its oldest iteration rows (marked
//! `iterations_truncated`). The in-memory registry is the live source of `loops.status`,
//! `loops.list` and the `last_loop` evidence the records capability derives.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(test)]
use serde_json::Value;

use super::bound_bytes;
use super::wire::{active_loop_json, last_loop_json, IterationLog, LoopReport};
use crate::capabilities::records::LoopDerived;

/// The most loop reports kept in `loops.jsonl` and in memory.
pub const MAX_REPORTS: usize = 50;
/// The most bytes `loops.jsonl` may hold.
pub const MAX_REPORT_BYTES: usize = 1024 * 1024;

/// The request one `loops.start` makes to the registry: the captured actions' identity and the
/// bounded loop parameters.
#[derive(Clone, Debug)]
pub struct StartRequest {
    /// The record id whose actions are being run.
    pub record_id: String,
    /// The record revision captured at start.
    pub record_revision: u64,
    /// The record title at start.
    pub record_title: String,
    /// SHA-256 hex of the captured action list.
    pub actions_hash: String,
    /// How many actions one iteration runs.
    pub actions_count: u64,
    /// Requested iterations (1..=1000).
    pub iterations: u64,
    /// Interval between iterations (ms).
    pub interval_ms: u64,
    /// Stop at the first failed iteration.
    pub stop_on_failure: bool,
    /// Overall time budget (ms).
    pub max_duration_ms: u64,
    /// When the loop starts.
    pub started_at_ms: i64,
    /// Holder identity that started it.
    pub started_by: String,
    /// Task that started it, when bound.
    pub task_id: Option<String>,
    /// Raw idempotency key, for the conflict sentence only (never persisted).
    pub key: Option<String>,
    /// SHA-256 hex of the raw key, the persisted key identity.
    pub key_hash: Option<String>,
    /// Canonical start parameters the key is compared against.
    pub signature: String,
}

/// Why a start was refused.
#[derive(Clone, Debug)]
pub enum StartError {
    /// One loop is already running on this device.
    AlreadyRunning {
        /// The running loop's id.
        loop_id: String,
    },
    /// The key was already used with different start parameters.
    KeyConflict {
        /// The key the caller reused (bounded at input).
        key: String,
    },
}

/// The outcome of a start: a freshly created running loop (with the stop flag the worker owns), or
/// the loop an idempotency key already named.
#[derive(Clone, Debug)]
pub struct StartOutcome {
    /// The loop report at start (or the existing report on a key replay).
    pub report: LoopReport,
    /// The worker's stop flag for a fresh start; `None` on a key replay.
    pub stop: Option<Arc<AtomicBool>>,
    /// Whether this call created the loop.
    pub fresh: bool,
}

/// The final update the worker makes when a loop ends.
#[derive(Clone, Debug)]
pub struct Finish {
    /// `ok`, `failed`, `stopped` or `interrupted`.
    pub state: String,
    /// Completed iterations.
    pub completed_iterations: u64,
    /// Failed iterations.
    pub failures: u64,
    /// The first failed iteration.
    pub failed_iteration: Option<u64>,
    /// The latest failure sentence (bounded).
    pub last_error: Option<String>,
    /// The <= 1 KiB failure preview.
    pub failure_preview: Option<String>,
    /// The iteration log.
    pub iterations_log: Vec<IterationLog>,
    /// When the loop ended.
    pub ended_at_ms: i64,
    /// Why it ended.
    pub stop_reason: Option<String>,
}

struct KeyEntry {
    loop_id: String,
    signature: String,
}

struct State {
    /// Oldest first.
    reports: Vec<LoopReport>,
    keys: HashMap<String, KeyEntry>,
    /// The running loop's stop flag. There is at most one running loop, so no map is needed.
    active: Option<Arc<AtomicBool>>,
}

/// The repro-loop registry of one device.
pub struct Loops {
    path: PathBuf,
    state: Mutex<State>,
    boot: String,
    device_prefix: String,
    next_seq: AtomicU64,
    max_reports: usize,
    max_bytes: usize,
}

impl Loops {
    /// The registry under `data`: reports live in `<data>/loops.jsonl`. A running loop found at
    /// boot is marked `interrupted` and never resumed.
    pub fn new(data: &Path, boot: &str, device_prefix: &str) -> Loops {
        Self::open(data, boot, device_prefix, MAX_REPORTS, MAX_REPORT_BYTES)
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        data: &Path,
        boot: &str,
        device_prefix: &str,
        max_reports: usize,
        max_bytes: usize,
    ) -> Loops {
        Self::open(data, boot, device_prefix, max_reports, max_bytes)
    }

    fn open(
        data: &Path,
        boot: &str,
        device_prefix: &str,
        max_reports: usize,
        max_bytes: usize,
    ) -> Loops {
        let path = data.join("loops.jsonl");
        let boot = sanitize_boot(boot);
        let device_prefix = prefix_of(device_prefix);
        let (state, next_seq, changed) = load(&path);
        let loops = Loops {
            path,
            state: Mutex::new(state),
            boot,
            device_prefix,
            next_seq: AtomicU64::new(next_seq + 1),
            max_reports,
            max_bytes,
        };
        {
            let mut state = loops.lock();
            loops.trim(&mut state);
        }
        if changed {
            let state = loops.lock();
            loops.persist(&state);
        }
        loops
    }

    /// The report file path (tests and diagnostics).
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mint_id(&self) -> String {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        format!("loop-{}-{}-{seq}", self.device_prefix, self.boot)
    }

    /// An id for a `dry_run` preview that never enters the registry.
    pub(crate) fn preview_id(&self) -> String {
        self.mint_id()
    }

    /// Start a loop unless one is already running or the key names a different request.
    pub fn start(&self, request: StartRequest) -> Result<StartOutcome, StartError> {
        let mut state = self.lock();
        if let Some(hash) = &request.key_hash {
            if let Some(entry) = state.keys.get(hash) {
                if let Some(existing) = state
                    .reports
                    .iter()
                    .find(|report| report.loop_id == entry.loop_id)
                {
                    if entry.signature == request.signature {
                        return Ok(StartOutcome {
                            report: existing.clone(),
                            stop: None,
                            fresh: false,
                        });
                    }
                    return Err(StartError::KeyConflict {
                        key: request.key.clone().unwrap_or_default(),
                    });
                }
                // The loop this key named fell out of the retained window: forget the stale key.
                state.keys.remove(hash);
            }
        }
        if let Some(running) = state
            .reports
            .iter()
            .rev()
            .find(|report| report.is_running())
        {
            return Err(StartError::AlreadyRunning {
                loop_id: running.loop_id.clone(),
            });
        }
        let loop_id = self.mint_id();
        let report = LoopReport {
            loop_id,
            record_id: request.record_id,
            record_revision: request.record_revision,
            record_title: request.record_title,
            actions_hash: request.actions_hash,
            state: "running".to_owned(),
            iterations: request.iterations,
            completed_iterations: 0,
            current_iteration: 0,
            failures: 0,
            failed_iteration: None,
            last_error: None,
            started_at_ms: request.started_at_ms,
            ended_at_ms: None,
            stop_reason: None,
            started_by: request.started_by,
            task_id: request.task_id,
            interval_ms: request.interval_ms,
            stop_on_failure: request.stop_on_failure,
            max_duration_ms: request.max_duration_ms,
            actions_count: request.actions_count,
            iterations_log: Vec::new(),
            iterations_truncated: false,
            failure_preview: None,
            key_hash: request.key_hash.clone(),
            request_signature: request.key_hash.as_ref().map(|_| request.signature.clone()),
        };
        let stop = Arc::new(AtomicBool::new(false));
        state.reports.push(report.clone());
        if let Some(hash) = request.key_hash {
            state.keys.insert(
                hash,
                KeyEntry {
                    loop_id: report.loop_id.clone(),
                    signature: request.signature,
                },
            );
        }
        state.active = Some(Arc::clone(&stop));
        self.trim(&mut state);
        self.persist(&state);
        Ok(StartOutcome {
            report,
            stop: Some(stop),
            fresh: true,
        })
    }

    /// Ask a running loop to stop after its current action. A terminal loop is returned unchanged.
    pub fn request_stop(
        &self,
        loop_id: &str,
    ) -> Result<(LoopReport, bool), super::tools::LoopNotFound> {
        let state = self.lock();
        let Some(report) = state
            .reports
            .iter()
            .find(|report| report.loop_id == loop_id)
            .cloned()
        else {
            return Err(super::tools::LoopNotFound);
        };
        let mut requested = false;
        if report.state == "running" {
            if let Some(stop) = &state.active {
                stop.store(true, Ordering::SeqCst);
                requested = true;
            }
        }
        Ok((report, requested))
    }

    /// Wait up to `wait_ms` for a loop to leave `running`, then answer its latest report.
    pub async fn wait(
        &self,
        loop_id: &str,
        wait_ms: u64,
    ) -> Result<LoopReport, super::tools::LoopNotFound> {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(wait_ms.min(30_000));
        loop {
            let current = {
                let state = self.lock();
                state
                    .reports
                    .iter()
                    .find(|report| report.loop_id == loop_id)
                    .cloned()
            };
            let Some(report) = current else {
                return Err(super::tools::LoopNotFound);
            };
            if report.state != "running" || wait_ms == 0 || std::time::Instant::now() >= deadline {
                return Ok(report);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            tokio::time::sleep(remaining.min(std::time::Duration::from_millis(20))).await;
        }
    }

    /// The newest `limit` loop reports, newest first.
    pub fn list(&self, limit: usize) -> Vec<LoopReport> {
        let state = self.lock();
        state.reports.iter().rev().take(limit).cloned().collect()
    }

    /// The evidence for one record: its latest finished loop and a currently running loop.
    pub fn evidence_for(&self, record_id: &str) -> LoopDerived {
        let state = self.lock();
        let mut derived = LoopDerived::default();
        for report in state.reports.iter().rev() {
            if report.record_id != record_id {
                continue;
            }
            if report.is_running() {
                if derived.active_loop.is_none() {
                    derived.active_loop = Some(active_loop_json(report));
                }
            } else if derived.last_loop.is_none() {
                derived.last_loop_state = Some(report.state.clone());
                derived.last_loop_at_ms = Some(report.ended_at_ms.unwrap_or(report.started_at_ms));
                derived.last_loop = Some(last_loop_json(report));
            }
            if derived.last_loop.is_some() && derived.active_loop.is_some() {
                break;
            }
        }
        derived
    }

    /// Mark the iteration a running worker just started (in memory only; the next state write
    /// persists it).
    pub fn note_iteration_started(&self, loop_id: &str, iteration: u64) {
        let mut state = self.lock();
        if let Some(report) = state
            .reports
            .iter_mut()
            .find(|report| report.loop_id == loop_id)
        {
            report.current_iteration = iteration;
        }
    }

    /// Record one finished iteration and persist the updated report.
    #[allow(clippy::too_many_arguments)]
    pub fn record_iteration(
        &self,
        loop_id: &str,
        iteration: IterationLog,
        completed_iterations: u64,
        failures: u64,
        failed_iteration: Option<u64>,
        last_error: Option<String>,
        failure_preview: Option<String>,
    ) {
        let mut state = self.lock();
        if let Some(report) = state
            .reports
            .iter_mut()
            .find(|report| report.loop_id == loop_id)
        {
            report.iterations_log.push(iteration);
            report.completed_iterations = completed_iterations;
            report.current_iteration = report.current_iteration.max(completed_iterations);
            report.failures = failures;
            report.failed_iteration = failed_iteration;
            report.last_error =
                last_error.map(|text| bound_bytes(&text, super::FAILURE_PREVIEW_BYTES));
            report.failure_preview =
                failure_preview.map(|text| bound_bytes(&text, super::FAILURE_PREVIEW_BYTES));
        }
        self.trim(&mut state);
        self.persist(&state);
    }

    /// Move a loop into its terminal state, release the device's one running slot, persist and
    /// let `loops.status` waiters see it.
    pub fn finish(&self, loop_id: &str, finish: Finish) {
        let mut state = self.lock();
        if let Some(report) = state
            .reports
            .iter_mut()
            .find(|report| report.loop_id == loop_id)
        {
            report.state = finish.state;
            report.completed_iterations = finish.completed_iterations;
            report.current_iteration = report
                .current_iteration
                .max(finish.completed_iterations)
                .min(report.iterations);
            report.failures = finish.failures;
            report.failed_iteration = finish.failed_iteration;
            report.last_error = finish
                .last_error
                .map(|text| bound_bytes(&text, super::FAILURE_PREVIEW_BYTES));
            report.failure_preview = finish
                .failure_preview
                .map(|text| bound_bytes(&text, super::FAILURE_PREVIEW_BYTES));
            report.iterations_log = finish.iterations_log;
            report.ended_at_ms = Some(finish.ended_at_ms);
            report.stop_reason = finish.stop_reason;
        }
        if state
            .reports
            .iter()
            .find(|report| report.loop_id == loop_id)
            .is_some_and(|report| report.state != "running")
        {
            state.active = None;
        }
        self.trim(&mut state);
        self.persist(&state);
    }

    /// Keep `max_reports` and `max_bytes`; drop oldest loops first, then shrink one oversized
    /// report's iteration log. Keys whose loop fell out are dropped too.
    fn trim(&self, state: &mut State) {
        state.reports.sort_by(|a, b| {
            a.started_at_ms
                .cmp(&b.started_at_ms)
                .then_with(|| a.loop_id.cmp(&b.loop_id))
        });
        while state.reports.len() > self.max_reports {
            state.reports.remove(0);
        }
        let total = |reports: &[LoopReport]| -> usize {
            reports
                .iter()
                .map(|report| {
                    serde_json::to_vec(report)
                        .map(|bytes| bytes.len())
                        .unwrap_or(0)
                        + 1
                })
                .sum()
        };
        while state.reports.len() > 1 && total(&state.reports) > self.max_bytes {
            state.reports.remove(0);
        }
        let others: usize = state
            .reports
            .iter()
            .take(state.reports.len().saturating_sub(1))
            .map(|report| {
                serde_json::to_vec(report)
                    .map(|bytes| bytes.len())
                    .unwrap_or(0)
                    + 1
            })
            .sum();
        if let Some(report) = state.reports.last_mut() {
            let remaining = self.max_bytes.saturating_sub(64).saturating_sub(others);
            while serde_json::to_vec(report)
                .map(|bytes| bytes.len())
                .unwrap_or(0)
                > remaining
                && !report.iterations_log.is_empty()
            {
                let drop_count = (report.iterations_log.len() / 2).max(1);
                report.iterations_log.drain(..drop_count);
                report.iterations_truncated = true;
            }
            if serde_json::to_vec(report)
                .map(|bytes| bytes.len())
                .unwrap_or(0)
                > remaining
            {
                report.failure_preview = None;
                report.last_error = None;
                report.failure_preview = None;
            }
        }
        let known: std::collections::HashSet<String> = state
            .reports
            .iter()
            .map(|report| report.loop_id.clone())
            .collect();
        state.keys.retain(|_, entry| known.contains(&entry.loop_id));
    }

    /// Atomically rewrite `loops.jsonl` from the in-memory reports. A failure is logged and the
    /// in-memory registry stays authoritative for this process.
    fn persist(&self, state: &State) {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(error) = fs::create_dir_all(parent) {
                    eprintln!(
                        "summrise-device: loops report write failed ({error}); reports stay in memory"
                    );
                    return;
                }
            }
        }
        let (temporary, mut file) = match crate::fsutil::create_new_sibling(&self.path) {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!(
                    "summrise-device: loops report write failed ({error}); reports stay in memory"
                );
                return;
            }
        };
        let write = (|| -> std::io::Result<()> {
            for report in &state.reports {
                let mut line = serde_json::to_string(report).map_err(std::io::Error::other)?;
                line.push('\n');
                file.write_all(line.as_bytes())?;
            }
            file.sync_all()
        })();
        if let Err(error) = write {
            drop(file);
            let _ = fs::remove_file(&temporary);
            eprintln!(
                "summrise-device: loops report write failed ({error}); reports stay in memory"
            );
            return;
        }
        drop(file);
        if let Err(error) = fs::rename(&temporary, &self.path) {
            let _ = fs::remove_file(&temporary);
            eprintln!(
                "summrise-device: loops report write failed ({error}); reports stay in memory"
            );
        }
    }

    /// One stored report as JSON (tests and diagnostics).
    #[cfg(test)]
    pub fn evidence_json(&self, loop_id: &str) -> Option<Value> {
        let state = self.lock();
        state
            .reports
            .iter()
            .find(|report| report.loop_id == loop_id)
            .and_then(|report| serde_json::to_value(report).ok())
    }
}

fn sanitize_boot(boot: &str) -> String {
    let cleaned: String = boot
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    if cleaned.is_empty() {
        "boot".to_owned()
    } else {
        cleaned
    }
}

fn prefix_of(device_prefix: &str) -> String {
    let cleaned: String = device_prefix
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(16)
        .collect();
    if cleaned.is_empty() {
        "0000000000000000".to_owned()
    } else {
        cleaned
    }
}

/// Load the reports file: last line per loop id wins; a `running` report becomes `interrupted`
/// with a clear sentence and is never resumed. Returns `(state, max_seq, changed)`.
fn load(path: &Path) -> (State, u64, bool) {
    let mut state = State {
        reports: Vec::new(),
        keys: HashMap::new(),
        active: None,
    };
    let mut max_seq = 0u64;
    let mut changed = false;
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (state, 0, false),
        Err(error) => {
            eprintln!("summrise-device: loops report read failed ({error}); starting empty");
            return (state, 0, false);
        }
    };
    let now = crate::http::now_ms();
    let mut by_id: HashMap<String, LoopReport> = HashMap::new();
    for raw in bytes.split(|byte| *byte == b'\n') {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(report) = serde_json::from_slice::<LoopReport>(raw) else {
            changed = true;
            continue;
        };
        if let Some(seq) = report
            .loop_id
            .rsplit('-')
            .next()
            .and_then(|tail| tail.parse::<u64>().ok())
        {
            max_seq = max_seq.max(seq);
        }
        by_id.insert(report.loop_id.clone(), report);
    }
    for (_, mut report) in by_id {
        if report.state == "running" {
            report.state = "interrupted".to_owned();
            report.ended_at_ms = Some(now);
            report.stop_reason = Some("restart".to_owned());
            report.last_error = Some(bound_bytes(
                "the device restarted while the loop was running; it was interrupted and not resumed automatically",
                super::FAILURE_PREVIEW_BYTES,
            ));
            changed = true;
        }
        state.reports.push(report);
    }
    state.reports.sort_by(|a, b| {
        a.started_at_ms
            .cmp(&b.started_at_ms)
            .then_with(|| a.loop_id.cmp(&b.loop_id))
    });
    for report in &state.reports {
        if let (Some(hash), Some(signature)) = (&report.key_hash, &report.request_signature) {
            state.keys.insert(
                hash.clone(),
                KeyEntry {
                    loop_id: report.loop_id.clone(),
                    signature: signature.clone(),
                },
            );
        }
    }
    (state, max_seq, changed)
}
