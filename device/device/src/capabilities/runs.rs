//! The runs capability (design §4.5): run a command once, capture its output, keep a short history.
//!
//! A run is one process, not a session: it is spawned, its two output streams are drained, and it is
//! reaped before the tool returns. The default form is an argv array — `command` plus `args` — spawned
//! **without a shell**, so a `$`, a `*` or a `;` is an ordinary character and nothing is interpolated.
//! `shell: true` is the explicit exception: the whole `command` string is handed to the platform shell
//! (`sh -c` on Unix, `cmd /C` on Windows), and then the shell, not this capability, parses it. `args`
//! belongs to the argv form and may not be combined with `shell: true`; a shell line that needs
//! arguments puts them in its `command` string.
//!
//! **The working directory is sandboxed; the command is not.** `cwd` is resolved through the same
//! files-root check `files` uses (an absolute path, a `..` component or a symlink that leaves the root
//! is refused before anything is spawned), and it defaults to the files root. That check decides
//! where the process starts. Once it is running it is an ordinary process of the device's user with
//! whatever access that user has: this is not a jail, and `runs.exec` is a destructive tool because
//! the code it runs is arbitrary.
//!
//! Output is bounded: [`MAX_STDOUT_BYTES`] and [`MAX_STDERR_BYTES`] are retained as the **head** of
//! each stream. `truncated` means data may be omitted due to a cap or capture without known clean EOF.
//! Both pipes are drained concurrently even after their cap is reached, so a command that writes more
//! than the cap finishes instead of blocking on a full pipe. History counts are bytes observed before
//! each stream's handoff and can be lower bounds; history has no completeness field.
//! `env` carries at most [`MAX_ENV_VARS`] variables with values of
//! at most [`MAX_ENV_VALUE_BYTES`] bytes, added to the device's own environment. `timeout_ms` defaults
//! to [`DEFAULT_TIMEOUT_MS`] and may not
//! exceed [`MAX_TIMEOUT_MS`]; on expiry the child's **process group** is killed on Unix (the same
//! lesson the PTY capability learned), the child is reaped, and the result is `exit_code: null` with
//! `timed_out: true`.
//!
//! History is one JSON line per run in `<data>/runs.jsonl`, with the output bodies deliberately left
//! out: a row is `{id, command, args, cwd, exit_code, timed_out, duration_ms, started_at_ms,
//! stdout_bytes, stderr_bytes, stdout_preview, stderr_preview}`. The previews are the first
//! [`PREVIEW_CHARS`] characters of each stream with common credential shapes replaced by `***`; the
//! file holds at most [`HISTORY_LINES`] rows, and the next run rotates
//! it to `<data>/runs.1.jsonl` first, so the newest rows are always in the current file. `list` and
//! `get` read the current file and then the rotated one, newest first.
//!
//! A history that cannot be written is not a failed run. The command already ran and its result is
//! returned with `history_recorded: false`; the failure is appended to `<data>/events.jsonl` as a
//! `runs_history_failed` event carrying the io error. Errors before the spawn — validation,
//! a cwd outside the sandbox, or the spawn itself — return no result. Completed nonzero or timed-out
//! runs fail the tool call while retaining their bounded capture in the tool error.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::capabilities::files;
use crate::runs_exit::{disposition_of, ExitDisposition};
use crate::runs_live::{AcceptOutcome, LiveRuns, RunState, StatusPage};
use crate::runs_pending::{PendingFact, PendingLog, PENDING_DIGEST_MAX_BYTES};

/// How many bytes of a command's standard output are retained.
pub const MAX_STDOUT_BYTES: usize = 1024 * 1024;

/// How many bytes of a command's standard error are retained.
pub const MAX_STDERR_BYTES: usize = 1024 * 1024;

/// The declaration's caps: the schema and this implementation read the same numbers.
pub use summrise_core::capabilities::runs::{
    DEFAULT_LIST_LIMIT, DEFAULT_TIMEOUT_MS, MAX_LIST_LIMIT, MAX_TIMEOUT_MS,
};

/// The most environment variables one run may set.
pub const MAX_ENV_VARS: usize = 32;

/// The most bytes one environment value may carry.
pub const MAX_ENV_VALUE_BYTES: usize = 4096;

/// How many history rows the current file holds before it is rotated.
/// The most bytes a command line and its arguments may carry together.
///
/// The history stores the command as it was given, so an unbounded one makes an unbounded row; 8 KiB is
/// several times the longest real command line and far below anything that would turn a listing into a
/// memory event.
pub const MAX_COMMAND_BYTES: usize = 8 * 1024;

pub const HISTORY_LINES: usize = 10_000;

/// The most bytes one history read loads: the newest rows, not the whole file.
///
/// Ten thousand rows of a few hundred bytes each is a few megabytes; a file of rows with long environments
/// or big outputs would otherwise be read whole before every `list`, `get` and `append`.
pub const HISTORY_READ_BYTES: u64 = 8 * 1024 * 1024;

/// The history file under `<data>`.
pub const HISTORY_FILE: &str = "runs.jsonl";

/// The rotated history file under `<data>`.
pub const ROTATED_HISTORY_FILE: &str = "runs.1.jsonl";

/// How many characters of each stream the history keeps. Small on purpose: the history is a record
/// of what ran, not a log store, and every row is read back by a page.
pub const PREVIEW_CHARS: usize = 2_048;

/// How often the parent checks whether the child has exited.
const POLL_INTERVAL_MS: u64 = 10;

/// The most `wait: false` workers one registry may hold at once. A slot is reserved before its
/// thread exists and ended workers are reaped on reservation, so this bounds *live* threads, not
/// the total number of runs a device can accept.
const MAX_WORKERS: usize = 64;

/// How often a shutdown drain checks whether a worker has finished. The whole drain is bounded by
/// the caller's deadline, so this only controls how promptly that bound is noticed.
const DRAIN_POLL_INTERVAL_MS: u64 = 10;

/// The limits a registry enforces; they are data so a test can use a small history and a short cap
/// instead of writing ten thousand runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The bytes of stdout retained per run.
    pub stdout_bytes: usize,
    /// The bytes of stderr retained per run.
    pub stderr_bytes: usize,
    /// The timeout used when the request names none.
    pub default_timeout_ms: u64,
    /// The longest timeout a request may name.
    pub max_timeout_ms: u64,
    /// The most environment variables a request may set.
    pub max_env_vars: usize,
    /// The most bytes one environment value may carry.
    pub max_env_value_bytes: usize,
    /// The most bytes a command line and its arguments may carry together.
    pub max_command_bytes: usize,
    /// The rows the current history file holds before rotation.
    pub history_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            stdout_bytes: MAX_STDOUT_BYTES,
            stderr_bytes: MAX_STDERR_BYTES,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            max_timeout_ms: MAX_TIMEOUT_MS,
            max_env_vars: MAX_ENV_VARS,
            max_env_value_bytes: MAX_ENV_VALUE_BYTES,
            max_command_bytes: MAX_COMMAND_BYTES,
            history_lines: HISTORY_LINES,
        }
    }
}

/// What `runs.exec` was asked to run, after the wire has been parsed but before validation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ExecRequest {
    /// The program (`argv[0]`), or the whole shell command line when [`ExecRequest::shell`] is set.
    pub command: String,
    /// The program's arguments; unused when `shell` is set.
    pub args: Vec<String>,
    /// A directory relative to the files root, or `None` for the root itself.
    pub cwd: Option<String>,
    /// The timeout in milliseconds, or `None` for [`Limits::default_timeout_ms`].
    pub timeout_ms: Option<u64>,
    /// Environment variables set for this process, on top of the device's own environment.
    pub env: BTreeMap<String, String>,
    /// Run the command through the platform shell instead of executing it as an argv array.
    pub shell: bool,
    /// The executor-confirmed idempotency key. A retry that presents the same key and an identical
    /// canonical request replays the original run instead of spawning a second process. It is not
    /// part of the canonical request and never reaches the durable history.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Whether the call waits for the child and returns its result (`true`, the default) or only
    /// accepts the run and returns its id immediately (`false`). This is a delivery preference,
    /// not an accepted execution field: it is deliberately absent from the canonical request used
    /// for idempotency, so a retry may change `wait` without conflicting.
    #[serde(default)]
    pub wait: Option<bool>,
}

/// One run's result as the tool returns it.
///
/// `stdout` and `stderr` are the retained heads, decoded as UTF-8 with replacement for invalid
/// bytes; `truncated` is true when either cap was exceeded or capture lacks known clean EOF (including
/// a read error or detected reader panic/poison). A null `exit_code` with
/// `timed_out: true` means the timeout killed the process group; a null `exit_code` with
/// `timed_out: false` means the process ended from a signal rather than an exit status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExecResult {
    /// The run's id, also the key `runs.get` takes.
    pub id: String,
    /// The process's exit status, or `None` when it was killed or timed out.
    pub exit_code: Option<i32>,
    /// Whether the timeout expired and the process group was killed.
    pub timed_out: bool,
    /// How long the run took, in milliseconds.
    pub duration_ms: u64,
    /// The retained head of standard output.
    pub stdout: String,
    /// The retained head of standard error.
    pub stderr: String,
    /// Whether a cap or incomplete capture may have omitted stream data.
    pub truncated: bool,
    /// Whether the history row was written. A false means the command ran and was captured but its
    /// row could not be appended; the failure is in `<data>/events.jsonl` as `runs_history_failed`.
    pub history_recorded: bool,
}

/// What the executor's keyed entry point returns.
///
/// A replay carries only facts the executor already holds — the accepted id and the state it can
/// confirm. It has no exit code, duration or output of its own: inventing those would turn "the
/// answer was lost" into a fabricated result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExecOutcome {
    /// This call reserved a run, spawned a child and reaped it.
    Completed(ExecResult),
    /// This call reserved a run and spawned a child, but answered before reaping it. A blocking
    /// worker still owns the child, drains both pipes, reaps on timeout and writes the durable row.
    Accepted {
        /// The id a client queries with `runs.status` / `runs.get`.
        id: String,
    },
    /// The key was already accepted for an identical request; no second process was spawned.
    Replayed {
        /// The id of the original, replayed run.
        id: String,
        /// The state the executor holds for that run.
        state: RunState,
    },
}

/// One run as the history records it: no output bodies, only their sizes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The run's id.
    pub id: String,
    /// The program or shell command line that was run.
    pub command: String,
    /// The argv arguments; empty for a shell run.
    pub args: Vec<String>,
    /// The resolved working directory, an absolute path.
    pub cwd: String,
    /// The exit status, or `None` when killed or timed out.
    pub exit_code: Option<i32>,
    /// Whether the timeout killed the process group.
    pub timed_out: bool,
    /// How long the run took, in milliseconds.
    pub duration_ms: u64,
    /// When the run started, in Unix milliseconds.
    pub started_at_ms: u64,
    /// Standard output bytes observed before handoff, possibly a lower bound; no completeness field.
    pub stdout_bytes: u64,
    /// Standard error bytes observed before handoff, possibly a lower bound; no completeness field.
    pub stderr_bytes: u64,
    /// The first [`PREVIEW_CHARS`] characters of standard output, with common credential shapes
    /// replaced by `***`. Empty for rows written before the field existed.
    #[serde(default)]
    pub stdout_preview: String,
    /// The same for standard error.
    #[serde(default)]
    pub stderr_preview: String,
}

/// The credential prefixes a preview must not echo. This is the same list the transcript's command
/// scrubber uses, kept here because the history is written before any reader sees the text.
const PREVIEW_SECRET_PREFIXES: &[&str] = &["srm_", "sk-", "ghp_", "xoxb-", "AKIA", "Bearer "];

/// Replace each token that starts with a credential prefix, up to the next whitespace, with `***`.
fn scrub_preview(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let mut matched = false;
        for prefix in PREVIEW_SECRET_PREFIXES {
            let plen = prefix.chars().count();
            if i + plen <= chars.len() && chars[i..i + plen].iter().copied().eq(prefix.chars()) {
                out.push_str(prefix);
                out.push_str("***");
                i += plen;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                matched = true;
                break;
            }
        }
        if !matched {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// A capped, scrubbed preview of one captured stream.
fn preview_of(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let capped: String = text.chars().take(PREVIEW_CHARS).collect();
    scrub_preview(&capped)
}

/// Why a run was refused or failed.
#[derive(Debug)]
pub enum RunsError {
    /// `command` is empty.
    EmptyCommand,
    /// `shell: true` was combined with `args`; the shell form takes the whole command line in
    /// `command`, and there is no portable way to splice an argv array into a shell string.
    ShellTakesNoArgs,
    /// The timeout is zero or above [`Limits::max_timeout_ms`].
    InvalidTimeout {
        /// The value the caller named.
        timeout_ms: u64,
        /// The largest accepted value.
        max: u64,
    },
    /// The request named more environment variables than the cap.
    TooManyEnv {
        /// How many were named.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// One environment value is longer than the cap.
    EnvValueTooLarge {
        /// Its length in bytes.
        len: usize,
        /// The cap.
        max: usize,
    },
    /// An environment name is empty or contains `=`, or a name or value contains NUL.
    InvalidEnv,
    /// The command and its arguments exceed the cap together.
    CommandTooLarge {
        /// Its length in bytes, arguments included.
        len: usize,
        /// The cap.
        max: usize,
    },
    /// The working directory did not resolve to a directory inside the files root.
    Cwd(files::FilesError),
    /// `command` named a program that does not exist, so the run never started.
    ///
    /// It is named apart from [`RunsError::Io`] because every platform reports this one differently
    /// ("No such file or directory", "The system cannot find the file specified"): the reason a
    /// caller reads must be the device's, not the operating system's.
    ProgramNotFound,
    /// The command could not be spawned or the history could not be read or written.
    Io(io::Error),
    /// `runs.get` named an id no history row carries, or a replay named a run whose live row is
    /// gone (evicted, or from a previous boot).
    UnknownRun,
    /// `runs.list` was asked for more rows than the cap.
    LimitTooLarge {
        /// The requested limit.
        limit: usize,
        /// The cap.
        max: usize,
    },
    /// A live key was reused with a different canonical request. Refused before any spawn.
    IdempotencyConflict,
    /// A key exceeded the executor's byte cap. Refused whole, before any spawn.
    InvalidIdempotencyKey,
    /// The pending acceptance row could not be written. No run was accepted and the child was
    /// killed and reaped; retry the call with no id, because none was ever confirmed.
    PendingUnavailable,
    /// No worker could be reserved for the run. Retry the call; no run was started.
    WorkerUnavailable,
    /// The private idempotency ledger could not be opened or written. Nothing was started.
    ///
    /// Named apart from [`RunsError::Io`] so a caller can tell a ledger failure from a history
    /// failure without parsing a sentence; the variant carries no data, so no path leaks. Kept
    /// beside the exit-durable refusals so every typed "not started" outcome is visible here.
    DedupeUnavailable,
}

impl fmt::Display for RunsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunsError::EmptyCommand => write!(f, "command must not be empty"),
            RunsError::ShellTakesNoArgs => write!(
                f,
                "shell: true takes the whole command line in command; args is the argv form"
            ),
            RunsError::InvalidTimeout { timeout_ms, max } => {
                write!(f, "timeout_ms is 1..={max}, not {timeout_ms}")
            }
            RunsError::TooManyEnv { count, max } => {
                write!(f, "env carries at most {max} variables, not {count}")
            }
            RunsError::EnvValueTooLarge { len, max } => {
                write!(f, "an environment value is {len} bytes; the cap is {max}")
            }
            RunsError::CommandTooLarge { len, max } => {
                write!(f, "the command line is {len} bytes with its arguments; the cap is {max}")
            }
            RunsError::InvalidEnv => write!(
                f,
                "an environment name must be non-empty and contain no '=' or NUL; a value contains no NUL"
            ),
            RunsError::Cwd(error) => write!(f, "the working directory: {error}"),
            RunsError::ProgramNotFound => write!(f, "program not found"),
            RunsError::Io(error) => write!(f, "{error}"),
            RunsError::UnknownRun => write!(f, "no run has that id"),
            RunsError::LimitTooLarge { limit, max } => {
                write!(f, "runs.list returns at most {max} rows, not {limit}")
            }
            RunsError::IdempotencyConflict => write!(
                f,
                "the idempotency key was already accepted for a different request"
            ),
            RunsError::InvalidIdempotencyKey => write!(f, "the idempotency key is too long"),
            RunsError::PendingUnavailable => write!(
                f,
                "the run was not accepted: the pending acceptance could not be recorded; retry the call — no run was started"
            ),
            RunsError::WorkerUnavailable => write!(
                f,
                "the run was not started: no worker is available; retry the call — no run was started"
            ),
            RunsError::DedupeUnavailable => write!(
                f,
                "the run idempotency ledger is unavailable; the command was not started"
            ),
        }
    }
}

impl std::error::Error for RunsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RunsError::Cwd(error) => Some(error),
            RunsError::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// The one place a child stays reachable from outside its worker. `exec_with_key` puts the
/// `(pid, Child)` in before the worker starts; the worker borrows it through this lock for each
/// child operation, and a shutdown drain can kill and reap the same group without owning the
/// worker. Whoever holds the lock owns the next child operation, so no two threads wait on one
/// `Child` at the same time.
type ChildSlot = Arc<Mutex<Option<(u32, Child)>>>;

/// The device's bounded set of `wait: false` worker threads. A clone shares the one slot map, so
/// the worker that finished and the shutdown drain see the same registrations.
struct WorkerRegistry {
    slots: Arc<Mutex<WorkerSlots>>,
    max_workers: usize,
}

/// The registry's one guarded state: registered workers plus the slots promised to workers that are
/// being spawned right now. Both counts live under one lock, so capacity is decided exactly once.
#[derive(Default)]
struct WorkerSlots {
    handles: HashMap<String, thread::JoinHandle<()>>,
    /// Slots promised by [`WorkerRegistry::try_reserve`] before the thread that will hold them exists.
    reserved: usize,
}

/// Why a worker could not be reserved. No path, pid or request fact is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisterError {
    /// Every slot is held by a still-live worker or promised to one being spawned.
    Full,
}

impl WorkerRegistry {
    fn new(max_workers: usize) -> WorkerRegistry {
        WorkerRegistry {
            slots: Arc::new(Mutex::new(WorkerSlots::default())),
            max_workers,
        }
    }

    /// Promise one worker slot before any thread is created. Ended threads are reaped first so a
    /// finished run can never hold a slot. A full registry answers `Full` without spawning
    /// anything, so the caller can refuse with no worker that might run the command anyway.
    fn try_reserve(&self) -> Result<Reservation<'_>, RegisterError> {
        let mut slots = lock(&self.slots);
        slots.handles.retain(|_, handle| !handle.is_finished());
        if slots.handles.len() + slots.reserved >= self.max_workers {
            return Err(RegisterError::Full);
        }
        slots.reserved += 1;
        Ok(Reservation {
            registry: self,
            committed: false,
        })
    }

    /// Turn one reservation into a registered worker. The reservation already proved capacity, so
    /// this cannot be refused; a worker that ended between spawn and here is joined instead of
    /// being stored as a finished handle.
    fn commit(&self, id: String, handle: thread::JoinHandle<()>) {
        let mut slots = lock(&self.slots);
        slots.reserved -= 1;
        if handle.is_finished() {
            drop(slots);
            let _ = handle.join();
        } else {
            slots.handles.insert(id, handle);
        }
    }

    /// Give one promised slot back without registering a worker.
    fn release(&self) {
        lock(&self.slots).reserved -= 1;
    }

    /// Take one worker out by id, if it is still registered. A worker calls this on itself when
    /// it ends so an ended run is never held by the registry.
    fn take(&self, id: &str) -> Option<thread::JoinHandle<()>> {
        lock(&self.slots).handles.remove(id)
    }

    /// Take every registered worker, leaving the registry empty for the next boot phase.
    fn take_all(&self) -> Vec<(String, thread::JoinHandle<()>)> {
        let mut slots = lock(&self.slots);
        std::mem::take(&mut slots.handles).into_iter().collect()
    }
}

/// One worker slot promised by [`WorkerRegistry::try_reserve`] before its thread exists. Dropping it
/// uncommitted gives the slot back, so every failed spawn path releases exactly one promise.
struct Reservation<'a> {
    registry: &'a WorkerRegistry,
    committed: bool,
}

impl Reservation<'_> {
    /// Register the spawned worker under the promised slot.
    fn commit(mut self, id: String, handle: thread::JoinHandle<()>) {
        self.registry.commit(id, handle);
        self.committed = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.registry.release();
        }
    }
}

/// What a bounded shutdown drain observed. Counts only; no id, pid or path is reported.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DrainSummary {
    /// Workers that had already ended and were joined.
    pub joined: usize,
    /// Still-live runs whose group was killed and whose row was closed `interrupted`.
    pub interrupted: usize,
}

/// The device's one runs registry: the files root `cwd` resolves against and the history file.
///
/// Every field is `Arc`-shared so a clone is a cheap handle to the *same* registry. `wait: false`
/// gives that clone to the blocking worker that reaps the child and writes the history row after
/// the caller has already been answered; the lock, counter and live store stay single and shared.
#[derive(Clone)]
pub struct Runs {
    /// The root `files` is sandboxed to.
    files_root: Arc<PathBuf>,
    /// `<data>/runs.jsonl` and `<data>/runs.1.jsonl`.
    data: Arc<PathBuf>,
    limits: Arc<Limits>,
    /// Serializes appends, rotation and history reads, so a list never sees a half-rotated pair.
    history_lock: Arc<Mutex<()>>,
    /// Makes an id unique within the process even when two runs start in the same millisecond.
    next: Arc<AtomicU64>,
    /// The boot-scoped record of runs this executor accepted: their confirmed state and a bounded
    /// window of captured output. Shared by `Arc` so a caller can observe it after an exec returns.
    live: Arc<LiveRuns>,
    /// The exit-durable acceptance ledger. `Arc`-shared so every clone writes to the same two
    /// files under one lock, including the worker that answers `wait: false`.
    pending: Arc<PendingLog>,
    /// The bounded set of `wait: false` workers. A slot is reserved before its thread exists and
    /// ended threads are reaped before a new slot is handed out, so this holds only runs still
    /// being reaped.
    workers: Arc<WorkerRegistry>,
    /// Every accepted child stays reachable here until it is reaped, so the shutdown drain can
    /// kill a still-live group without owning the worker that would otherwise reap it.
    children: Arc<Mutex<HashMap<String, ChildSlot>>>,
}

/// What the accept half decided before any wait happens.
enum AcceptDecision {
    /// A child was spawned and its capture threads started; the blocking half still owes a reap,
    /// a terminal state and a durable row.
    Started(StartedRun),
    /// A live key replayed an earlier run; no child was spawned by this call.
    Replayed { id: String, state: RunState },
}

/// Everything the blocking half owns after the accept half hands it a child. `Child` and the two
/// capture tasks are `Send`, so the worker can own this on a thread of its own.
struct StartedRun {
    id: String,
    command: String,
    args: Vec<String>,
    cwd: PathBuf,
    started_at_ms: u64,
    started: Instant,
    timeout_ms: u64,
    /// The child stays behind this shared lock so a shutdown drain can reach its group while the
    /// worker is still reaping it. The worker borrows it, never hides it.
    child: ChildSlot,
    pid: u32,
    stdout_reader: Option<CaptureTask>,
    stderr_reader: Option<CaptureTask>,
}

impl Runs {
    /// A registry with the production limits.
    pub fn new(data: &Path, files_root: &Path) -> Runs {
        Runs::with_limits(data, files_root, Limits::default())
    }

    /// A registry with the caller's limits; a test uses a small history and cap.
    ///
    /// Production opens the bounded private ledger over `data` here, so a lost-response retry
    /// after a restart replays the original id instead of spawning a second process. A ledger
    /// that cannot be opened is remembered by the store and refuses every accept before spawn.
    pub fn with_limits(data: &Path, files_root: &Path, limits: Limits) -> Runs {
        Runs::with_live(
            data,
            files_root,
            limits,
            std::sync::Arc::new(LiveRuns::load(data)),
        )
    }

    /// A registry over a caller-supplied live store. Production builds one store per boot; tests
    /// keep a handle to it so they can observe the lifecycle without reading a persisted file.
    pub(crate) fn with_live(
        data: &Path,
        files_root: &Path,
        limits: Limits,
        live: std::sync::Arc<LiveRuns>,
    ) -> Runs {
        Runs::with_exit(
            data,
            files_root,
            limits,
            live,
            Arc::new(PendingLog::new(data)),
        )
    }

    /// The exit-durable seam: a caller-supplied pending ledger, shared by every clone of the
    /// registry so the accept that answers and the worker that finishes write the same journal.
    pub(crate) fn with_exit(
        data: &Path,
        files_root: &Path,
        limits: Limits,
        live: std::sync::Arc<LiveRuns>,
        pending: std::sync::Arc<PendingLog>,
    ) -> Runs {
        Runs {
            files_root: Arc::new(files_root.to_path_buf()),
            data: Arc::new(data.to_path_buf()),
            limits: Arc::new(limits),
            history_lock: Arc::new(Mutex::new(())),
            next: Arc::new(AtomicU64::new(0)),
            live,
            pending,
            workers: Arc::new(WorkerRegistry::new(MAX_WORKERS)),
            children: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Run one command and record it in the history, returning the completed-result shape.
    ///
    /// Clients go through [`Runs::exec_with_key`]: it is the entry point that can answer a replay
    /// without spawning. This convenience wrapper exists for internal callers and tests that have
    /// no keyed wire answer to render; the wire path uses the outcome-returning method directly.
    #[allow(dead_code)]
    pub fn exec(&self, request: ExecRequest) -> Result<ExecResult, RunsError> {
        match self.exec_with_key(request)? {
            ExecOutcome::Completed(result) => Ok(result),
            ExecOutcome::Accepted { .. } => {
                // This blocking wrapper has no child of its own to wait on and must not invent a
                // result for one the worker still owns. Only wire clients ask for `wait: false`,
                // and they call `exec_with_key` directly, so this arm is unreachable in practice.
                panic!("Runs::exec cannot answer wait:false; use exec_with_key")
            }
            ExecOutcome::Replayed { id, state } => {
                // No process was spawned for this call. The executor's id and state are the only
                // replay facts; a missing duration is left at zero rather than invented, and a
                // run still running or unconfirmed carries no exit code. Wire clients use
                // `exec_with_key` directly, so these convenience fields never reach them.
                //
                // The live row is not guaranteed: a replay can be answered from the durable key
                // ledger after a restart or eviction, when no live page exists. Report that as the
                // typed missing-run error instead of panicking on a row the caller cannot see.
                let Some(page) = self.live.page(&id, 0) else {
                    return Err(RunsError::UnknownRun);
                };
                let history_recorded = self.get(&id).is_ok();
                Ok(ExecResult {
                    id,
                    exit_code: match state {
                        RunState::Succeeded(code) | RunState::Failed(code) => Some(code),
                        _ => None,
                    },
                    timed_out: state == RunState::TimedOut,
                    duration_ms: 0,
                    stdout: String::from_utf8_lossy(&page.output).into_owned(),
                    stderr: String::new(),
                    truncated: page.truncated,
                    history_recorded,
                })
            }
        }
    }

    /// The accept half of a run: validate, confirm dedupe, reserve the id, spawn the child and
    /// start both capture threads. No waiting happens here, so a caller that asked `wait: false`
    /// can be answered before the command finishes. Every refusal (validation, cwd, key, spawn)
    /// happens here and leaves no live run behind.
    fn accept(&self, request: ExecRequest) -> Result<AcceptDecision, RunsError> {
        validate(&request, &self.limits)?;
        let cwd = files::resolve_dir(
            &self.files_root,
            Path::new(request.cwd.as_deref().unwrap_or("")),
        )
        .map_err(RunsError::Cwd)?;
        let timeout_ms = request.timeout_ms.unwrap_or(self.limits.default_timeout_ms);

        let started_at_ms = now_ms();
        // The millisecond plus a process-local counter keeps two runs that start together distinct,
        // while the timestamp is what makes an id from a previous process unlikely to collide.
        let id = format!(
            "run-{started_at_ms}-{}",
            self.next.fetch_add(1, Ordering::Relaxed)
        );

        // The canonical request is the deterministic JSON of the accepted fields. The key and
        // `wait` are deliberately absent: two callers must not share a replay merely because they
        // used the same key and changed only the delivery preference. No hash is used — the full
        // string is compared.
        let canonical_request = serde_json::to_string(&(
            &request.command,
            &request.args,
            &request.cwd,
            &request.timeout_ms,
            &request.env,
            &request.shell,
        ))
        .expect("the accepted request fields serialize");

        // Dedupe BEFORE the spawn. A retry after a lost response only gets a replay when the
        // executor confirms the same key and request; a changed request or an over-long key is
        // refused here, with no process and no live reservation.
        let id = match self
            .live
            .accept(&id, request.idempotency_key.as_deref(), &canonical_request)
        {
            AcceptOutcome::New(reserved) => reserved,
            AcceptOutcome::Replay(existing_id) => {
                let state = self
                    .live
                    .page(&existing_id, 0)
                    .map(|page| page.state)
                    .unwrap_or(RunState::Unknown);
                return Ok(AcceptDecision::Replayed {
                    id: existing_id,
                    state,
                });
            }
            AcceptOutcome::Conflict => return Err(RunsError::IdempotencyConflict),
            AcceptOutcome::InvalidKey => return Err(RunsError::InvalidIdempotencyKey),
            // An unavailable ledger refuses before any spawn, with a typed error so a caller
            // never has to parse the sentence to tell a ledger failure from a history failure.
            AcceptOutcome::StoreUnavailable => return Err(RunsError::DedupeUnavailable),
        };

        let mut command = if request.shell {
            platform_shell(&request.command)
        } else {
            let mut command = Command::new(&request.command);
            command.args(&request.args);
            command
        };
        command
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in &request.env {
            command.env(name, value);
        }
        configure_process_group(&mut command);

        let started = Instant::now();
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                // The reservation was made before the spawn so a duplicate could be refused
                // before any side effect. It must not survive a failed spawn: a later status
                // has to say `no_such_run`, and the key must remain usable by a corrected request.
                let _removed = self.live.remove(&id);
                return Err(if error.kind() == io::ErrorKind::NotFound {
                    RunsError::ProgramNotFound
                } else {
                    RunsError::Io(error)
                });
            }
        };
        let pid = child.id();
        self.live.set_state(&id, RunState::Running);

        // Both pipes are drained on their own threads from the first byte: capping what is *kept*
        // must never stop what is *read*, or a child writing past the cap blocks on a full pipe.
        let stdout_cap = self.limits.stdout_bytes;
        let stderr_cap = self.limits.stderr_bytes;
        let stdout_reader = child
            .stdout
            .take()
            .map(|stream| spawn_capture(stream, stdout_cap));
        let stderr_reader = child
            .stderr
            .take()
            .map(|stream| spawn_capture(stream, stderr_cap));

        // Keep the child reachable from the registry until it is reaped. Both the worker and a
        // shutdown drain borrow it through this one lock, so the drain can kill a live group.
        let child: ChildSlot = Arc::new(Mutex::new(Some((pid, child))));
        let _ = lock(&self.children).insert(id.clone(), Arc::clone(&child));

        // Acceptance is recorded BEFORE the answer leaves this method. The ledger stores only a
        // bounded lowercase hex digest of the canonical request — never the command, args, env
        // or key — and the digest is already at the journal's cap when it gets there.
        let canonical_bytes = canonical_request.as_bytes();
        let request_digest = summrise_mesh::keys::hex_encode(
            &canonical_bytes[..canonical_bytes.len().min(PENDING_DIGEST_MAX_BYTES / 2)],
        );
        let fact = PendingFact {
            id: id.clone(),
            started_at_ms,
            request_digest,
        };
        if self.pending.open(&fact).is_err() {
            // No open row means no accepted answer: kill and reap the child, then release the
            // reservation so a later status says `no_such_run` and the key stays usable.
            kill_and_reap(&child);
            let _ = lock(&child).take();
            let _ = lock(&self.children).remove(&id);
            let _removed = self.live.remove(&id);
            return Err(RunsError::PendingUnavailable);
        }

        Ok(AcceptDecision::Started(StartedRun {
            id,
            command: request.command,
            args: request.args,
            cwd,
            started_at_ms,
            started,
            timeout_ms,
            child,
            pid,
            stdout_reader,
            stderr_reader,
        }))
    }

    /// The blocking half of a run: reap the child (killing its process group on timeout), join the
    /// two bounded captures, publish the ONE terminal transition and write the same durable row.
    /// Both wait modes call this single seam, so neither can skip a state or a history write.
    fn finish(&self, run: StartedRun) -> ExecResult {
        let StartedRun {
            id,
            command,
            args,
            cwd,
            started_at_ms,
            started,
            timeout_ms,
            child,
            pid: _pid,
            stdout_reader,
            stderr_reader,
        } = run;

        let deadline = started + Duration::from_millis(timeout_ms);
        let mut timed_out = false;
        let status = loop {
            // Borrow the shared child only for one operation. A shutdown drain takes the same
            // lock between polls, so it can kill a still-live group without owning this worker.
            let observed = {
                let mut guard = lock(&child);
                match guard.as_mut() {
                    Some((_, child)) => child.try_wait(),
                    // A drain already reaped the child: there is no local observation to make.
                    None => Ok(None),
                }
            };
            match observed {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        break None;
                    }
                    thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
                }
                Err(error) => {
                    // The process already ran; a wait that cannot report a status is recorded, not
                    // turned into a failed call. The result's exit_code is null and no timeout is
                    // claimed.
                    record_event(&self.data, "runs_wait_failed", &id, &error);
                    kill_and_reap(&child);
                    break None;
                }
            }
        };

        if timed_out {
            kill_and_reap(&child);
        }

        let stdout = join_capture(stdout_reader);
        let stderr = join_capture(stderr_reader);
        let duration_ms = elapsed_ms(started);
        let exit_code = status.and_then(|status| status.code());

        // One terminal transition for every path after accept. The facts here are the executor's
        // own observations: a confirmed code is Succeeded(0) or Failed(code), a code-less status is
        // Signalled, the expired deadline is TimedOut, and a wait we could not confirm is Unknown
        // (never a fabricated success or failure). The bounded captured heads are published with
        // the terminal state. There is exactly one finish seam, so no early return can leave a run
        // stuck in Running on either the waiting or the accepted path.
        let finish = |state: RunState| {
            self.live.set_state(&id, state);
            self.live.append_output(&id, &stdout.bytes);
            self.live.append_output(&id, &stderr.bytes);
        };
        let terminal = if timed_out {
            RunState::TimedOut
        } else {
            match status {
                Some(exit_status) => match exit_status.code() {
                    Some(0) => RunState::Succeeded(0),
                    Some(code) => RunState::Failed(code),
                    None => RunState::Signalled,
                },
                // The wait itself failed; no terminal outcome was observed. Do not invent one.
                None => RunState::Unknown,
            }
        };
        finish(terminal);

        // The one terminal close. Every observed state — including Unknown — closes through
        // `disposition_of`, so no fabricated state and no fourth disposition is introduced.
        // `finished` is only a closure disposition: this line carries no exit code and no output,
        // and it never changes the observed `terminal` or the result built below.
        let _ = self.pending.close(&id, disposition_of(terminal));
        let _ = lock(&self.children).remove(&id);
        let _ = lock(&child).take();

        let record = Record {
            id: id.clone(),
            command,
            args,
            cwd: cwd.to_string_lossy().into_owned(),
            exit_code,
            timed_out,
            duration_ms,
            started_at_ms,
            stdout_bytes: stdout.total,
            stderr_bytes: stderr.total,
            stdout_preview: preview_of(&stdout.bytes),
            stderr_preview: preview_of(&stderr.bytes),
        };
        let history_recorded = match self.append(&record) {
            Ok(()) => true,
            Err(error) => {
                record_event(&self.data, "runs_history_failed", &id, &error);
                false
            }
        };

        ExecResult {
            id,
            exit_code,
            timed_out,
            duration_ms,
            stdout: String::from_utf8_lossy(&stdout.bytes).into_owned(),
            stderr: String::from_utf8_lossy(&stderr.bytes).into_owned(),
            truncated: stdout.truncated || stderr.truncated,
            history_recorded,
        }
    }

    /// Run one command with executor-confirmed dedupe. `wait: true` (or an absent field) keeps the
    /// original synchronous answer; `wait: false` answers with the accepted id at once while a
    /// blocking worker that owns a clone of this registry reaps the child and writes the row.
    pub(crate) fn exec_with_key(&self, request: ExecRequest) -> Result<ExecOutcome, RunsError> {
        let wait = request.wait.unwrap_or(true);
        match self.accept(request)? {
            AcceptDecision::Replayed { id, state } => Ok(ExecOutcome::Replayed { id, state }),
            AcceptDecision::Started(started) if wait => {
                Ok(ExecOutcome::Completed(self.finish(started)))
            }
            // The real worker spawn delegates to the seam below; production and the failure
            // witness differ only in whether the prepared worker body ever starts.
            AcceptDecision::Started(started) => {
                self.spawn_worker_with(started, |builder, body| builder.spawn(body))
            }
        }
    }

    /// The single `wait: false` worker spawn, behind an injectable seam. The caller supplies the
    /// prepared builder and worker body to `spawn`: production calls `thread::Builder::spawn`, a
    /// test injects a deterministic failure.
    ///
    /// Capacity is reserved BEFORE the thread exists. A full registry therefore refuses without
    /// ever creating a worker: the accepted child is killed, reaped and closed
    /// `worker_unavailable`, every reservation this call made is released, and the caller gets a
    /// typed refusal: never `Completed`, never an id, never a panic. On success the worker and
    /// accepted answer are exactly as before.
    fn spawn_worker_with<F>(&self, started: StartedRun, spawn: F) -> Result<ExecOutcome, RunsError>
    where
        F: FnOnce(
            thread::Builder,
            Box<dyn FnOnce() + Send + 'static>,
        ) -> io::Result<thread::JoinHandle<()>>,
    {
        let id = started.id.clone();
        // No worker thread may exist before the slot is promised: a worker spawned first could take
        // the child and run the command while this caller answers `worker_unavailable` ("no run was
        // started"). Reserve, spawn, then commit.
        let reservation = match self.workers.try_reserve() {
            Ok(reservation) => reservation,
            Err(RegisterError::Full) => {
                // No worker exists, so this caller still owns the accepted child: stop and reap it
                // and release every reservation before refusing.
                self.release_unstarted(&id, Some(started));
                return Err(RunsError::WorkerUnavailable);
            }
        };
        // The slot keeps the child recoverable if thread creation itself fails: dropping
        // a `Child` on Linux would leave a zombie and a pipe owner behind. The worker
        // takes it; only a failed spawn returns it to this caller.
        let slot = Arc::new(Mutex::new(Some(started)));
        let worker = self.clone();
        let worker_slot = Arc::clone(&slot);
        let worker_id = id.clone();
        let registry = Arc::clone(&worker.workers);
        let body: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
            let run = worker_slot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(run) = run {
                let _ = worker.finish(run);
            }
            // An ended worker removes its own handle: the registry must never hold a
            // run that already reached its terminal seam.
            let _ = registry.take(&worker_id);
        });
        let builder = thread::Builder::new().name(format!("runs-{id}"));
        match spawn(builder, body) {
            Ok(handle) => {
                // The reservation already proved capacity, so registering cannot be refused.
                reservation.commit(id.clone(), handle);
                Ok(ExecOutcome::Accepted { id })
            }
            Err(_) => {
                // Resource pressure prevented the worker. The child is still ours: take it and
                // release the reservation with it (the guard gives the slot back on drop).
                let run = slot
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                self.release_unstarted(&id, run);
                Err(RunsError::WorkerUnavailable)
            }
        }
    }

    /// Release one accepted run that no worker owns: stop and reap its child, close the opened row
    /// `worker_unavailable`, and drop the live and children reservations. The close is attempted
    /// only for the row `accept` opened; `PendingLog::close` refuses an unknown or already closed
    /// id, so no stray close is written and its error is never allowed to replace the refusal.
    fn release_unstarted(&self, id: &str, run: Option<StartedRun>) {
        if let Some(run) = run {
            kill_and_reap(&run.child);
            let _ = lock(&run.child).take();
        }
        let _ = self.pending.close(id, ExitDisposition::WorkerUnavailable);
        let _ = lock(&self.children).remove(id);
        let _removed = self.live.remove(id);
    }

    /// The newest `limit` history rows, across the current file and the rotated one.
    pub fn list(&self, limit: usize) -> Result<Vec<Record>, RunsError> {
        if limit > MAX_LIST_LIMIT {
            return Err(RunsError::LimitTooLarge {
                limit,
                max: MAX_LIST_LIMIT,
            });
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        let _history = lock(&self.history_lock);
        let mut rows = read_newest_first(&self.data.join(HISTORY_FILE))?;
        if rows.len() < limit {
            rows.extend(read_newest_first(&self.data.join(ROTATED_HISTORY_FILE))?);
        }
        rows.truncate(limit);
        Ok(rows)
    }

    /// One history row by id, or [`RunsError::UnknownRun`].
    pub fn get(&self, id: &str) -> Result<Record, RunsError> {
        let _history = lock(&self.history_lock);
        for path in [
            self.data.join(HISTORY_FILE),
            self.data.join(ROTATED_HISTORY_FILE),
        ] {
            for record in read_newest_first(&path)? {
                if record.id == id {
                    return Ok(record);
                }
            }
        }
        Err(RunsError::UnknownRun)
    }

    /// One bounded view of a live run for this boot, or `None` if no such run was accepted.
    /// Read-only: it never starts, waits on or mutates a run, and it never reads the history file.
    /// The `runs.status` tool is the production caller.
    pub(crate) fn status(&self, id: &str, cursor: u64) -> Option<StatusPage> {
        self.live.page(id, cursor)
    }

    /// Join the registered `wait: false` workers within one bounded total deadline. A worker still
    /// live at the deadline owns a child: kill that group through the stored `(pid, child)` seam
    /// and close the pending row `interrupted` — with no exit code and no output. The worker is
    /// then detached; it sees the reaped child and ends, and its own close is refused so the
    /// `interrupted` line stays the last word. No shutdown path waits unbounded.
    pub(crate) fn drain_workers(&self, deadline_ms: u64) -> DrainSummary {
        let deadline = Instant::now() + Duration::from_millis(deadline_ms);
        let mut summary = DrainSummary::default();
        for (id, handle) in self.workers.take_all() {
            // A handle left behind by a worker that already ended is reaped silently: it is not a
            // live run being drained, so it must not inflate the joined count.
            if handle.is_finished() {
                let _ = handle.join();
                continue;
            }
            loop {
                if handle.is_finished() {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(DRAIN_POLL_INTERVAL_MS));
            }
            // A worker that ended while the deadline was being checked is joined, not killed.
            if handle.is_finished() {
                let _ = handle.join();
                summary.joined += 1;
                continue;
            }
            let child = lock(&self.children).get(&id).cloned();
            if let Some(child) = child {
                kill_and_reap(&child);
            }
            let _ = self.pending.close(&id, ExitDisposition::Interrupted);
            summary.interrupted += 1;
            drop(handle);
        }
        summary
    }

    /// Close every still-open pending row `interrupted`, without spawning, killing or waiting for a
    /// worker. The supervised restart calls this on its pre-exit thread: by then the answer has been
    /// written, the process is about to disappear and no exit code was observed for any of these
    /// runs. There is deliberately no history row and no `finished` disposition here.
    pub(crate) fn close_open_pending(&self) -> usize {
        let mut closed = 0;
        for id in self.pending.open_ids() {
            if self
                .pending
                .close(&id, ExitDisposition::Interrupted)
                .is_ok()
            {
                closed += 1;
            }
        }
        closed
    }

    /// Append one row, rotating a full current file out of the way first.
    fn append(&self, record: &Record) -> Result<(), RunsError> {
        let _history = lock(&self.history_lock);
        fs::create_dir_all(self.data.as_path()).map_err(RunsError::Io)?;
        let current = self.data.join(HISTORY_FILE);
        if count_lines(&current)? >= self.limits.history_lines {
            rotate(&current, &self.data.join(ROTATED_HISTORY_FILE))?;
        }

        let mut line = serde_json::to_string(record)
            .map_err(|error| RunsError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        line.push('\n');
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)
            .map_err(RunsError::Io)?;
        file.write_all(line.as_bytes()).map_err(RunsError::Io)?;
        file.flush().map_err(RunsError::Io)
    }
}

/// Reject a request before anything is spawned.
fn validate(request: &ExecRequest, limits: &Limits) -> Result<(), RunsError> {
    if request.command.is_empty() {
        return Err(RunsError::EmptyCommand);
    }
    if request.shell && !request.args.is_empty() {
        return Err(RunsError::ShellTakesNoArgs);
    }
    if let Some(timeout_ms) = request.timeout_ms {
        if timeout_ms == 0 || timeout_ms > limits.max_timeout_ms {
            return Err(RunsError::InvalidTimeout {
                timeout_ms,
                max: limits.max_timeout_ms,
            });
        }
    }
    let command_bytes: usize = request.command.len()
        + request
            .args
            .iter()
            .map(|argument| argument.len() + 1)
            .sum::<usize>();
    if command_bytes > limits.max_command_bytes {
        return Err(RunsError::CommandTooLarge {
            len: command_bytes,
            max: limits.max_command_bytes,
        });
    }
    if request.env.len() > limits.max_env_vars {
        return Err(RunsError::TooManyEnv {
            count: request.env.len(),
            max: limits.max_env_vars,
        });
    }
    for (name, value) in &request.env {
        if name.is_empty() || name.contains('=') || name.contains('\0') || value.contains('\0') {
            return Err(RunsError::InvalidEnv);
        }
        if value.len() > limits.max_env_value_bytes {
            return Err(RunsError::EnvValueTooLarge {
                len: value.len(),
                max: limits.max_env_value_bytes,
            });
        }
    }
    Ok(())
}

/// The platform shell that `shell: true` runs, as a command that will parse the whole line.
fn platform_shell(line: &str) -> Command {
    #[cfg(unix)]
    {
        let mut command = Command::new("sh");
        command.args(["-c", line]);
        command
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/C", line]);
        command
    }
    #[cfg(not(any(unix, windows)))]
    {
        let mut command = Command::new(line);
        command
    }
}

/// Put the child in its own process group, so a timeout can reach more than the direct child.
fn configure_process_group(command: &mut Command) {
    #[cfg(unix)]
    {
        // Safe, stable `std` API: the child becomes the leader of a new group whose id is its pid.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = command;
    }
}

/// Kill the child's process group and the child itself; both calls are best-effort.
fn kill_group(pid: u32, child: &mut Child) {
    #[cfg(unix)]
    {
        // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a run we started.
        if pid > 1 {
            let group = nix::unistd::Pid::from_raw(pid as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            let _ = nix::sys::signal::kill(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        // A new Windows process group does not give a kill-tree; `taskkill /T` is the platform's
        // own answer. The direct kill below is the fallback when the process already ended.
        // `CREATE_NO_WINDOW`: the app normally runs under the service, where there is no desktop, but a
        // `--enroll` or a debugging run from a console session would otherwise flash a taskkill window
        // for every timed-out run.
        let mut command = Command::new("taskkill");
        command.args(["/F", "/T", "/PID", &pid.to_string()]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        let _ = command.status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;

    let _ = child.kill();
}

/// Kill and reap the child behind a shared slot. The reaped `Child` stays in the slot on purpose:
/// a worker that polls it next observes the cached status and ends promptly instead of waiting for
/// its own deadline. Callers that will not hand the child to a worker take it out explicitly.
fn kill_and_reap(slot: &ChildSlot) {
    let mut guard = lock(slot);
    if let Some((pid, child)) = guard.as_mut() {
        kill_group(*pid, child);
        let _ = child.wait();
    }
}

/// One stream's retained head, observed byte count, and possible omission of data.
#[derive(Default)]
struct Captured {
    /// The head of the stream, at most the cap.
    bytes: Vec<u8>,
    /// Bytes published before handoff, including drained excess; possibly a lower bound.
    total: u64,
    /// The cap or incomplete capture may have omitted stream data.
    truncated: bool,
}

#[derive(Default)]
struct CaptureState {
    captured: Captured,
    eof: bool,
    sealed: bool,
}

struct CaptureTask {
    handle: thread::JoinHandle<()>,
    state: Arc<Mutex<CaptureState>>,
}

fn spawn_capture(stream: impl Read + Send + 'static, cap: usize) -> CaptureTask {
    let state = Arc::new(Mutex::new(CaptureState::default()));
    let reader_state = Arc::clone(&state);
    let handle = thread::spawn(move || capture(stream, cap, reader_state));
    CaptureTask { handle, state }
}

/// Drain outside the lock, publishing bounded heads and observed totals until handoff.
/// After sealing, continue draining without refilling the transferred head or changing its count.
fn capture(mut stream: impl Read, cap: usize, state: Arc<Mutex<CaptureState>>) {
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                let mut state = lock(&state);
                if !state.sealed {
                    state.eof = true;
                }
                break;
            }
            Ok(read) => {
                let mut state = lock(&state);
                if state.sealed {
                    continue;
                }
                let captured = &mut state.captured;
                captured.total += read as u64;
                let room = cap.saturating_sub(captured.bytes.len());
                let keep = room.min(read);
                captured.bytes.extend_from_slice(&chunk[..keep]);
                if keep < read {
                    captured.truncated = true;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // No clean EOF: the child's exit status still describes execution, while handoff
            // marks the capture incomplete and preserves every previously published read.
            Err(_) => break,
        }
    }
}

/// How long each capture thread may keep the call after the child has been reaped.
///
/// A descendant may hold an inherited write end indefinitely. Preserve the existing per-stream
/// two-second grace (stdout then stderr), so both streams can add about four seconds to the call.
const CAPTURE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Seal and transfer published progress, joining only a reader that has finished.
/// An unfinished detached reader retains its read handle, thread and small state until it exits;
/// this bounded handoff does not cancel a blocking read or promise leak-free cancellation.
fn join_capture(task: Option<CaptureTask>) -> Captured {
    let Some(task) = task else {
        return Captured {
            truncated: true,
            ..Captured::default()
        };
    };
    let deadline = Instant::now() + CAPTURE_GRACE;
    while !task.handle.is_finished() {
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let panicked = task.handle.is_finished() && task.handle.join().is_err();
    // Inspect poison here rather than hiding it through the recovering lock helper. Recheck EOF
    // under this final lock: it may have arrived as the grace expired. This lock is the snapshot
    // boundary; chunks read but not yet published are deliberately outside the returned count.
    let (mut state, poisoned) = match task.state.lock() {
        Ok(state) => (state, false),
        Err(error) => (error.into_inner(), true),
    };
    state.sealed = true;
    let mut captured = std::mem::take(&mut state.captured);
    captured.truncated |= !state.eof || panicked || poisoned;
    captured
}

/// The rows of one history file, newest first.
///
/// A line that does not parse is skipped: a process stopped mid-append can leave a torn final line,
/// and one unreadable row must not make the rest of the history unavailable.
fn read_newest_first(path: &Path) -> Result<Vec<Record>, RunsError> {
    let text = match read_capped(path, HISTORY_READ_BYTES)? {
        Some(text) => text,
        None => return Ok(Vec::new()),
    };
    let mut records: Vec<Record> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    records.reverse();
    Ok(records)
}

/// How many rows a history file holds; an absent file is empty.
///
/// Counted by scanning in chunks rather than by reading the file: this runs before every append, and the
/// file is the one thing in the data directory that grows to megabytes.
fn count_lines(path: &Path) -> Result<usize, RunsError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(RunsError::Io(error)),
    };
    let mut buffer = [0u8; 64 * 1024];
    let mut lines = 0;
    let mut last_byte = b'\n';
    loop {
        let read = file.read(&mut buffer).map_err(RunsError::Io)?;
        if read == 0 {
            break;
        }
        for byte in &buffer[..read] {
            if *byte == b'\n' {
                lines += 1;
            }
            last_byte = *byte;
        }
    }
    // A file whose last line has no newline still holds a row (a crash between the two writes).
    if last_byte != b'\n' {
        lines += 1;
    }
    Ok(lines)
}

/// Read at most `cap` bytes of `path`, starting from the end, and drop the partial first line.
///
/// **THE HISTORY IS APPEND-ONLY AND NEWEST-LAST, SO THE TAIL IS WHAT A READER WANTS.** Reading the whole
/// file put up to `HISTORY_LINES` rows of commands and output into memory on every `list` and `get`; the
/// cap keeps the newest rows, which are the ones the page shows, and a file smaller than the cap reads
/// exactly as before.
fn read_capped(path: &Path, cap: u64) -> Result<Option<String>, RunsError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(RunsError::Io(error)),
    };
    let len = file.metadata().map_err(RunsError::Io)?.len();
    let mut text = String::new();
    if len <= cap {
        file.read_to_string(&mut text).map_err(RunsError::Io)?;
        return Ok(Some(text));
    }
    file.seek(io::SeekFrom::Start(len - cap))
        .map_err(RunsError::Io)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(RunsError::Io)?;
    // The first line is a fragment and may start inside a UTF-8 character. Drop its bytes before
    // decoding, while still rejecting invalid UTF-8 in any retained complete line.
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(at) => {
            bytes.drain(..=at);
        }
        None => bytes.clear(),
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| RunsError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    Ok(Some(text))
}

/// Move a full current history aside, replacing any older rotated file.
fn rotate(current: &Path, rotated: &Path) -> Result<(), RunsError> {
    if !current.exists() {
        return Ok(());
    }
    match fs::remove_file(rotated) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(RunsError::Io(error)),
    }
    fs::rename(current, rotated).map_err(RunsError::Io)
}

/// Append one event to `<data>/events.jsonl`, best effort: a device that cannot write its event log
/// still returns the result the event would have accompanied.
fn record_event(data: &Path, event: &str, id: &str, error: &impl fmt::Display) {
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "event": event,
        "id": id,
        "error": error.to_string(),
    });
    let mut text = line.to_string();
    text.push('\n');
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("events.jsonl"))
    {
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

/// The device's wall clock, in Unix milliseconds.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// How long a run took, in milliseconds.
fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

/// Lock shared history or capture data, recovering poison instead of panicking.
/// Capture handoff separately inspects poison because recovery alone cannot establish completeness.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(all(test, unix))]
pub(crate) mod open_pipe_fixture {
    use super::*;
    use crate::test_support::{process_is_dead, TempDir};
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::mpsc;

    // Payloads stay in the environment, so command/argv history cannot contain the markers.
    // The paused holder stays stopped durably: a stopped member of a process group whose leader
    // exits is sent SIGHUP (then SIGCONT) because the group is orphaned, so the holder ignores
    // HUP and stops itself again instead of dying before the test can observe the state.
    const SCRIPT: &str = r#"
printf '%s\n' "$$" > "$PIPE_PARENT" || { printf 'no-holder\n' > "$PIPE_REGISTRATION_FAILED"; exit 125; }
sh -c 'if [ "${PIPE_PAUSE_REGISTRATION:-}" = 1 ]; then trap "" HUP; while :; do kill -STOP "$$"; done; fi; printf ready > "$PIPE_READY"; IFS= read -r release < "$PIPE_CONTROL"; printf "%s" "$PIPE_LATE_OUT"; printf "%s" "$PIPE_LATE_ERR" >&2' &
holder=$!
if [ -n "${PIPE_RESCUE_PID:-}" ]; then
    printf '%s %s\n' "$$" "$holder" > "$PIPE_RESCUE_PID" || { kill -KILL "$holder"; wait "$holder"; printf 'holder-reaped\n' > "$PIPE_REGISTRATION_FAILED"; exit 125; }
fi
if ! printf '%s\n' "$holder" > "$PIPE_HOLDER" || ! IFS= read -r registered < "$PIPE_HOLDER" || [ "$registered" != "$holder" ]; then
    kill -KILL "$holder" 2>/dev/null
    wait "$holder" 2>/dev/null
    printf 'holder-reaped\n' > "$PIPE_REGISTRATION_FAILED"
    exit 125
fi
printf '%s' "$PIPE_OUT"
printf '%s' "$PIPE_ERR" >&2
exit "$PIPE_EXIT"
"#;

    /// Owns only this fixture's private FIFO, PID files and worker. Installed before any spawn.
    pub(crate) struct OpenPipe<T> {
        _dir: TempDir,
        parent: PathBuf,
        holder: PathBuf,
        registration_failed: PathBuf,
        ready: PathBuf,
        control: Option<fs::File>,
        setup_child: Option<Child>,
        worker: Option<thread::JoinHandle<()>>,
        receiver: mpsc::Receiver<T>,
        started: Instant,
        pub(crate) request: ExecRequest,
    }

    impl<T: Send + 'static> OpenPipe<T> {
        pub(crate) fn start(
            label: &str,
            stdout: &str,
            stderr: &str,
            exit: i32,
            run: impl FnOnce(ExecRequest) -> T + Send + 'static,
        ) -> Self {
            let dir = TempDir::new(label);
            let fifo = dir.join("release.fifo");
            let (sender, receiver) = mpsc::channel();
            let mut owned = Self {
                parent: dir.join("parent.pid"),
                holder: dir.join("holder.pid"),
                registration_failed: dir.join("registration.failed"),
                ready: dir.join("ready"),
                _dir: dir,
                control: None,
                setup_child: None,
                worker: None,
                receiver,
                started: Instant::now(),
                request: ExecRequest::default(),
            };
            owned.setup_child = Some(
                Command::new("mkfifo")
                    .arg(&fifo)
                    .spawn()
                    .expect("SETUP: mkfifo exists"),
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(status) = owned
                    .setup_child
                    .as_mut()
                    .unwrap()
                    .try_wait()
                    .expect("SETUP: wait mkfifo")
                {
                    assert!(status.success(), "SETUP: mkfifo failed: {status}");
                    owned.setup_child.take(); // try_wait reaped the direct child.
                    break;
                }
                assert!(Instant::now() < deadline, "SETUP: mkfifo deadline");
                thread::sleep(Duration::from_millis(10));
            }
            // O_RDWR avoids a blocking open, including teardown before the holder reaches read.
            owned.control = Some(
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(nix::libc::O_NONBLOCK)
                    .open(&fifo)
                    .expect("SETUP: open private FIFO"),
            );
            owned.request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), SCRIPT.to_owned()],
                timeout_ms: Some(30_000),
                env: BTreeMap::from([
                    (
                        "PIPE_PARENT".to_owned(),
                        owned.parent.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_HOLDER".to_owned(),
                        owned.holder.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_REGISTRATION_FAILED".to_owned(),
                        owned.registration_failed.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_READY".to_owned(),
                        owned.ready.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_CONTROL".to_owned(),
                        fifo.to_string_lossy().into_owned(),
                    ),
                    ("PIPE_PAUSE_REGISTRATION".to_owned(), String::new()),
                    ("PIPE_RESCUE_PID".to_owned(), String::new()),
                    ("PIPE_OUT".to_owned(), stdout.to_owned()),
                    ("PIPE_ERR".to_owned(), stderr.to_owned()),
                    ("PIPE_EXIT".to_owned(), exit.to_string()),
                    ("PIPE_LATE_OUT".to_owned(), "late-owned-stdout".to_owned()),
                    ("PIPE_LATE_ERR".to_owned(), "late-owned-stderr".to_owned()),
                ]),
                ..ExecRequest::default()
            };
            let request = owned.request.clone();
            owned.worker = Some(thread::spawn(move || {
                let _ = sender.send(run(request));
            }));
            owned
        }

        pub(crate) fn wait_ready(&self) -> Result<u32, String> {
            let deadline = self.started + Duration::from_secs(5);
            loop {
                if self.registration_failed.exists() {
                    return Err("SETUP: parent could not publish holder registration".to_owned());
                }
                if self.ready.exists() {
                    if let Some(pid) = self.holder_pid() {
                        if !process_is_dead(pid) {
                            return Ok(pid);
                        }
                        return Err("SETUP: holder stopped before result".to_owned());
                    }
                    // The holder can signal readiness before its parent publishes $!.
                }
                if Instant::now() >= deadline {
                    return Err("SETUP: holder readiness deadline".to_owned());
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        pub(crate) fn receive(&self) -> Result<T, String> {
            let remaining =
                (self.started + Duration::from_secs(15)).saturating_duration_since(Instant::now());
            self.receiver
                .recv_timeout(remaining)
                .map_err(|error| format!("WATCHDOG: {error}"))
        }

        pub(crate) fn holder_pid(&self) -> Option<u32> {
            read_pid(&self.holder)
        }
        pub(crate) fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }
    }

    fn read_pid(path: &Path) -> Option<u32> {
        fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid > 1)
    }

    impl<T> OpenPipe<T> {
        pub(crate) fn cleanup(&mut self) -> Result<(), String> {
            if let Some(control) = self.control.as_mut() {
                let _ = control.write_all(b"release\n");
            }
            if let Some(mut child) = self.setup_child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let graceful = Instant::now() + Duration::from_secs(3);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let parent = read_pid(&self.parent);
                let holder = read_pid(&self.holder);
                let finished = self
                    .worker
                    .as_ref()
                    .is_none_or(|worker| worker.is_finished());
                // An absent expected PID is unknown, never evidence that an actor stopped.
                // A parent receipt is written only before any fork or after kill + wait.
                let failure = fs::read_to_string(&self.registration_failed).unwrap_or_default();
                let never_started = self.worker.is_none() && parent.is_none() && holder.is_none();
                let no_holder = parent.is_none() && holder.is_none() && failure == "no-holder\n";
                let holder_stopped = holder
                    .map(process_is_dead)
                    .unwrap_or(failure == "holder-reaped\n");
                let stopped = never_started
                    || no_holder
                    || (parent.is_some_and(process_is_dead) && holder_stopped);
                if stopped && finished {
                    self.control.take();
                    if let Some(worker) = self.worker.take() {
                        worker
                            .join()
                            .map_err(|_| "fixture worker panicked".to_owned())?;
                        eprintln!("owned pipe cleanup: parent={parent:?} holder={holder:?} stopped=true worker_joined=true elapsed={:?}", self.started.elapsed());
                    }
                    return Ok(());
                }
                if Instant::now() >= graceful {
                    // Signal only the private recorded group after an owned member confirms it.
                    if let Some(group) = parent {
                        for pid in parent
                            .into_iter()
                            .chain(holder)
                            .filter(|pid| !process_is_dead(*pid))
                        {
                            use nix::sys::signal::{killpg, Signal};
                            use nix::unistd::{getpgid, Pid};
                            if getpgid(Some(Pid::from_raw(pid as i32))).ok()
                                == Some(Pid::from_raw(group as i32))
                            {
                                let _ = killpg(Pid::from_raw(group as i32), Signal::SIGKILL);
                                break;
                            }
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!("fixture cleanup deadline: parent={parent:?} holder={holder:?} stopped={stopped} worker_finished={finished}"));
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl<T> Drop for OpenPipe<T> {
        fn drop(&mut self) {
            if let Err(error) = self.cleanup() {
                eprintln!("{error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::path::PathBuf;

    #[cfg(unix)]
    use super::*;
    #[cfg(unix)]
    use crate::test_support::{wait_until_dead, TempDir};

    /// A data directory, a files root and a registry over both.
    #[cfg(unix)]
    fn fixture(label: &str) -> (TempDir, PathBuf, PathBuf, Runs) {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        let root = dir.join("root");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        fs::create_dir_all(&root).expect("the files root is creatable");
        let runs = Runs::new(&data, &root);
        (dir, data, root, runs)
    }

    /// An argv request with the defaults.
    #[cfg(unix)]
    fn argv(command: &str, args: &[&str]) -> ExecRequest {
        ExecRequest {
            command: command.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..ExecRequest::default()
        }
    }

    #[cfg(unix)]
    /// A command line is bounded before anything is spawned: the history stores it, so an unbounded one
    /// is an unbounded row.
    #[cfg(unix)]
    #[test]
    fn a_command_line_over_the_cap_is_refused_before_the_spawn() {
        let limits = Limits::default();
        let long = "x".repeat(limits.max_command_bytes + 1);
        let request = ExecRequest {
            command: long,
            ..ExecRequest::default()
        };
        match validate(&request, &limits) {
            Err(RunsError::CommandTooLarge { len, max }) => {
                assert!(len > max);
                assert_eq!(max, limits.max_command_bytes);
            }
            other => panic!("a huge command must be refused, got {other:?}"),
        }

        // Arguments count too, and the separator between them.
        let argument = "y".repeat(limits.max_command_bytes);
        let request = ExecRequest {
            command: "cmd".to_owned(),
            args: vec![argument],
            ..ExecRequest::default()
        };
        assert!(matches!(
            validate(&request, &limits),
            Err(RunsError::CommandTooLarge { .. })
        ));
    }

    /// The history read keeps the newest rows when the file is larger than the window.
    #[cfg(unix)]
    #[test]
    fn a_history_read_keeps_the_tail_when_the_file_exceeds_the_window() {
        let dir = TempDir::new("runs-history-window");
        let path = dir.join("runs.jsonl");
        let mut body = String::new();
        for index in 0..50 {
            body.push_str(&format!("{{\"index\":{index}}}\n"));
        }
        fs::write(&path, &body).expect("the history is writable");
        // A window that can hold only the last few rows: the first line is a fragment and is dropped.
        let text = read_capped(&path, 40)
            .expect("the read succeeds")
            .expect("a file");
        assert!(
            !text.starts_with("{\"index\":49"),
            "the fragment is dropped: {text}"
        );
        assert!(
            text.trim_end().ends_with("\"index\":49}"),
            "the tail survives: {text}"
        );
        assert!(
            !text.contains("\"index\":0}"),
            "the head is not read: {text}"
        );
        assert_eq!(
            text.lines().count(),
            3,
            "three whole rows fit in forty bytes"
        );
    }

    // UTF-8 tail regressions: the discarded first fragment is not a retained row.
    #[cfg(unix)]
    #[test]
    fn history_tail_drops_split_three_byte_characters_before_decoding() {
        let dir = TempDir::new("runs-history-three-byte");
        let path = dir.join("runs.jsonl");
        fs::write(&path, "[\"汉\"]\n{\"id\":1}\n").expect("the history is writable");
        // Seventeen bytes total: offsets 3 and 4 are inside the three-byte character.
        for cap in [14, 13] {
            let text = read_capped(&path, cap)
                .expect("a discarded UTF-8 fragment must not reject valid following rows")
                .expect("a file");
            assert_eq!(text, "{\"id\":1}\n", "cap={cap}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn history_tail_drops_split_four_byte_characters_before_decoding() {
        let dir = TempDir::new("runs-history-four-byte");
        let path = dir.join("runs.jsonl");
        fs::write(&path, "[\"😀\"]\n{\"id\":2}\n").expect("the history is writable");
        // Eighteen bytes total: offsets 3, 4 and 5 are inside the four-byte character.
        for cap in [15, 14, 13] {
            let text = read_capped(&path, cap)
                .expect("a discarded UTF-8 fragment must not reject valid following rows")
                .expect("a file");
            assert_eq!(text, "{\"id\":2}\n", "cap={cap}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn history_tail_keeps_complete_utf8_rows_at_and_below_the_cap() {
        let dir = TempDir::new("runs-history-whole-utf8");
        let path = dir.join("runs.jsonl");
        let body = "[\"汉\"]\n[\"😀\"]\n";
        fs::write(&path, body).expect("the history is writable");
        for cap in [17, 18] {
            assert_eq!(read_capped(&path, cap).unwrap().unwrap(), body);
        }
        fs::write(&path, "discard\n[\"汉😀\"]\n").expect("the history is writable");
        assert_eq!(read_capped(&path, 13).unwrap().unwrap(), "[\"汉😀\"]\n");
    }

    #[cfg(unix)]
    #[test]
    fn history_tail_rejects_invalid_utf8_in_retained_rows() {
        let dir = TempDir::new("runs-history-invalid-utf8");
        let path = dir.join("runs.jsonl");
        fs::write(&path, b"x\n[\xff]\n").expect("the history is writable");
        for cap in [5, 6] {
            match read_capped(&path, cap) {
                Err(RunsError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
                other => panic!("invalid retained UTF-8 must remain an error: {other:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn history_tail_drops_an_unterminated_utf8_fragment() {
        let dir = TempDir::new("runs-history-no-newline-utf8");
        let path = dir.join("runs.jsonl");
        fs::write(&path, "[\"汉\"]").expect("the history is writable");
        assert_eq!(read_capped(&path, 3).unwrap().unwrap(), "");
        assert_eq!(read_capped(&path, 7).unwrap().unwrap(), "[\"汉\"]");
    }

    #[cfg(unix)]
    #[test]
    fn history_tail_preserves_empty_ascii_and_unterminated_rows() {
        let dir = TempDir::new("runs-history-ascii-boundaries");
        let path = dir.join("runs.jsonl");
        for (body, cap, expected) in [
            ("", 0, ""),
            ("abc", 3, "abc"),
            ("abc", 2, ""),
            ("abc", 0, ""),
            ("ab\ncd", 4, "cd"),
        ] {
            fs::write(&path, body).expect("the history is writable");
            assert_eq!(read_capped(&path, cap).unwrap().unwrap(), expected);
        }
    }
    // End UTF-8 tail regressions.

    // A real reader error must retain the prefix but cannot establish clean EOF.
    #[cfg(unix)]
    #[test]
    fn pipe_capture_read_error_preserves_prefix_and_marks_incomplete() {
        struct FailsAfterPrefix(bool);
        impl Read for FailsAfterPrefix {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.0 {
                    return Err(io::Error::other("owned read failure"));
                }
                self.0 = true;
                buffer[..6].copy_from_slice(b"prefix");
                Ok(6)
            }
        }
        let captured = join_capture(Some(spawn_capture(FailsAfterPrefix(false), 128)));
        assert_eq!(
            (captured.bytes, captured.total, captured.truncated),
            (b"prefix".to_vec(), 6, true)
        );
    }

    // Interrupted is retryable; a later read zero makes an uncapped capture complete.
    #[cfg(unix)]
    #[test]
    fn pipe_capture_clean_eof_after_interruption_is_complete() {
        struct InterruptedThenEof(u8);
        impl Read for InterruptedThenEof {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                    2 => {
                        buffer[..2].copy_from_slice(b"ok");
                        Ok(2)
                    }
                    _ => Ok(0),
                }
            }
        }
        let captured = join_capture(Some(spawn_capture(InterruptedThenEof(0), 128)));
        assert_eq!(
            (captured.bytes, captured.total, captured.truncated),
            (b"ok".to_vec(), 2, false)
        );
    }

    // A panic after a successful read cannot discard that read or claim clean EOF.
    #[cfg(unix)]
    #[test]
    fn pipe_capture_reader_panic_preserves_published_prefix() {
        struct PanicsAfterPrefix(bool);
        impl Read for PanicsAfterPrefix {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                assert!(!self.0, "owned reader panic");
                self.0 = true;
                buffer[..6].copy_from_slice(b"prefix");
                Ok(6)
            }
        }
        let captured = join_capture(Some(spawn_capture(PanicsAfterPrefix(false), 128)));
        assert_eq!(
            (captured.bytes, captured.total, captured.truncated),
            (b"prefix".to_vec(), 6, true)
        );
    }

    // Poison after a published clean EOF still means completeness cannot be trusted.
    #[cfg(unix)]
    #[test]
    fn pipe_capture_poisoned_state_keeps_prefix_and_marks_incomplete() {
        let state = Arc::new(Mutex::new(CaptureState {
            captured: Captured {
                bytes: b"prefix".to_vec(),
                total: 6,
                truncated: false,
            },
            eof: true,
            sealed: false,
        }));
        let reader_state = Arc::clone(&state);
        let poisoner = thread::spawn(move || {
            let _guard = reader_state.lock().unwrap();
            panic!("owned capture state poison");
        });
        assert!(poisoner.join().is_err(), "the state is actually poisoned");
        // A separately successful reader handle isolates poison from reader panic and missing EOF.
        let handle = thread::spawn(|| {});
        let captured = join_capture(Some(CaptureTask { handle, state }));
        assert_eq!(
            (captured.bytes, captured.total, captured.truncated),
            (b"prefix".to_vec(), 6, true)
        );
    }

    #[cfg(unix)]
    #[test]
    fn pipe_capture_missing_reader_is_incomplete() {
        let captured = join_capture(None);
        assert_eq!(
            (captured.bytes, captured.total, captured.truncated),
            (Vec::<u8>::new(), 0, true)
        );
    }

    // A delayed holder must be accounted for before cleanup can close its only release writer.
    #[cfg(target_os = "linux")]
    #[test]
    fn pipe_capture_cleanup_stops_holder_delayed_before_registration() {
        use crate::test_support::process_is_dead;
        use nix::sys::signal::{kill, Signal};
        use nix::unistd::{getpgid, Pid};

        // Independent of OpenPipe's registration: installed first, and rescues the real actor
        // before any assertion, including on the old helper's false-success RED path.
        struct Rescue {
            _dir: TempDir,
            pid_file: PathBuf,
        }
        impl Rescue {
            fn pids(&self) -> Option<(u32, u32)> {
                let text = fs::read_to_string(&self.pid_file).ok()?;
                let mut fields = text.split_whitespace();
                let group = fields.next()?.parse::<u32>().ok().filter(|pid| *pid > 1)?;
                let holder = fields.next()?.parse::<u32>().ok().filter(|pid| *pid > 1)?;
                Some((group, holder))
            }
            fn stop(&self) -> Result<(), String> {
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    if let Some((group, holder)) = self.pids() {
                        if process_is_dead(holder) {
                            return Ok(());
                        }
                        if getpgid(Some(Pid::from_raw(holder as i32))).ok()
                            != Some(Pid::from_raw(group as i32))
                        {
                            return Err(
                                "rescue refused a PID outside its recorded group".to_owned()
                            );
                        }
                        let _ = kill(Pid::from_raw(holder as i32), Signal::SIGKILL);
                    }
                    if Instant::now() >= deadline {
                        return Err("independent rescue deadline".to_owned());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        impl Drop for Rescue {
            fn drop(&mut self) {
                if let Err(error) = self.stop() {
                    eprintln!("{error}");
                }
            }
        }
        let rescue_dir = TempDir::new("pipe-registration-rescue");
        let rescue = Rescue {
            pid_file: rescue_dir.join("owned.pid"),
            _dir: rescue_dir,
        };
        let rescue_path = rescue.pid_file.to_string_lossy().into_owned();
        let (_dir, _data, _root, runs) = fixture("pipe-delayed-registration");
        let mut pipe = super::open_pipe_fixture::OpenPipe::start(
            "pipe-delayed-control",
            "",
            "",
            0,
            move |mut request| {
                request
                    .env
                    .insert("PIPE_PAUSE_REGISTRATION".to_owned(), "1".to_owned());
                request
                    .env
                    .insert("PIPE_RESCUE_PID".to_owned(), rescue_path);
                runs.exec(request)
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let paused = loop {
            if let Some((_, holder)) = rescue.pids() {
                let stat = fs::read_to_string(format!("/proc/{holder}/stat")).unwrap_or_default();
                if stat
                    .rsplit_once(')')
                    .is_some_and(|(_, fields)| fields.split_whitespace().next() == Some("T"))
                {
                    break Ok(holder);
                }
            }
            if Instant::now() >= deadline {
                break Err("SETUP: holder did not stop before registration");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let received = pipe.receive();
        let registered = pipe.holder_pid();
        let cleanup = pipe.cleanup();
        let live_after_cleanup = rescue
            .pids()
            .is_some_and(|(_, holder)| !process_is_dead(holder));
        let rescued = rescue.stop();
        // Exercise final Drop while the independent guard still owns its rescue record.
        drop(pipe);
        eprintln!("delayed-registration: paused={paused:?} registered={registered:?} cleanup={cleanup:?} holder_live_after_cleanup={live_after_cleanup} independent_rescue={rescued:?}");
        assert!(rescued.is_ok(), "{rescued:?}");
        paused.expect("controlled actual holder stop");
        received
            .expect("bounded public exec receipt")
            .expect("sh runs");
        assert!(cleanup.is_ok() && !live_after_cleanup,
            "cleanup must stop every spawned holder before success: cleanup={cleanup:?}, holder_live={live_after_cleanup}, registered={registered:?}");

        // A real failed PID-file publication must reap the forked holder and surface setup failure.
        let rescue_dir = TempDir::new("pipe-registration-failure-rescue");
        let rescue = Rescue {
            pid_file: rescue_dir.join("owned.pid"),
            _dir: rescue_dir,
        };
        let rescue_path = rescue.pid_file.to_string_lossy().into_owned();
        let (_dir, _data, root, runs) = fixture("pipe-registration-failure");
        let mut pipe = super::open_pipe_fixture::OpenPipe::start(
            "pipe-registration-failure-control",
            "",
            "",
            0,
            move |mut request| {
                request
                    .env
                    .insert("PIPE_RESCUE_PID".to_owned(), rescue_path);
                // An existing directory deterministically rejects the parent's PID-file write.
                request.env.insert(
                    "PIPE_HOLDER".to_owned(),
                    root.to_string_lossy().into_owned(),
                );
                runs.exec(request)
            },
        );
        let received = pipe.receive();
        let readiness = pipe.wait_ready();
        let cleanup = pipe.cleanup();
        let holder_stopped = rescue.pids().is_some_and(|(_, pid)| process_is_dead(pid));
        let rescued = rescue.stop();
        drop(pipe);
        eprintln!("registration-write-failure: readiness={readiness:?} cleanup={cleanup:?} holder_stopped_before_rescue={holder_stopped} independent_rescue={rescued:?}");
        assert!(rescued.is_ok(), "{rescued:?}");
        assert!(readiness.is_err(), "failed publication is a setup failure");
        assert_eq!(
            received
                .expect("bounded failure receipt")
                .expect("sh runs")
                .exit_code,
            Some(125)
        );
        assert!(
            cleanup.is_ok() && holder_stopped,
            "parent must reap the unregistered holder: {cleanup:?}"
        );
    }

    // This catches loss of a reader's published head/count when inherited pipes outlive the child.
    #[cfg(unix)]
    #[test]
    fn pipe_capture_success_keeps_capped_heads_and_observed_history_without_eof() {
        let (_dir, data, root, _) = fixture("runs-open-pipe");
        let runs = Arc::new(Runs::with_limits(
            &data,
            &root,
            Limits {
                stdout_bytes: 16,
                stderr_bytes: 128,
                ..Limits::default()
            },
        ));
        let worker_runs = Arc::clone(&runs);
        let mut pipe = super::open_pipe_fixture::OpenPipe::start(
            "runs-pipe-control",
            "0123456789abcdefMORE",
            "sk-pipe_secret err-before",
            0,
            move |request| worker_runs.exec(request),
        );
        let ready = pipe.wait_ready();
        let received = pipe.receive();
        let elapsed = pipe.elapsed();
        let live = pipe
            .holder_pid()
            .is_some_and(|pid| !crate::test_support::process_is_dead(pid));
        let request = pipe.request.clone();
        let cleanup = pipe.cleanup();
        eprintln!("external success result: elapsed={elapsed:?} holder_live_before_release={live} cleanup={cleanup:?}");
        assert!(cleanup.is_ok(), "{cleanup:?}");
        ready.expect("SETUP: the holder reached its private control read");
        let result = received
            .expect("result within the fixture watchdog")
            .expect("sh runs");
        assert!(
            live,
            "the inherited holder must remain live until result receipt"
        );
        assert!(elapsed < Duration::from_secs(15));
        assert_eq!(
            (&*result.stdout, &*result.stderr, result.truncated),
            ("0123456789abcdef", "sk-pipe_secret err-before", true),
            "public prefix/flag tuple: {result:?}"
        );
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.timed_out);
        assert!(result.history_recorded);
        assert!(result.duration_ms < 15_000);
        let row = runs.get(&result.id).expect("get retains one row");
        assert_eq!(runs.list(5).unwrap(), vec![row.clone()]);
        assert_eq!((row.stdout_bytes, row.stderr_bytes), (20, 25));
        assert_eq!(row.stdout_preview, "0123456789abcdef");
        assert_eq!(row.stderr_preview, "sk-*** err-before");
        assert_eq!(row.command, request.command);
        assert_eq!(row.args, request.args);
        assert_eq!(row.cwd, fs::canonicalize(root).unwrap().to_string_lossy());
        assert_eq!(row.duration_ms, result.duration_ms);
        let saved = serde_json::to_value(row).unwrap();
        for field in ["env", "stdout", "stderr"] {
            assert!(saved.get(field).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn echo_hello_exits_zero_with_its_standard_output() {
        let (_dir, _data, _root, runs) = fixture("runs-echo");

        let result = runs.exec(argv("echo", &["hello"])).expect("echo runs");

        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout, "hello\n");
        assert_eq!(result.stderr, "");
        assert!(!result.timed_out);
        assert!(!result.truncated);
        assert!(
            result.duration_ms < 30_000,
            "the duration is measured in milliseconds, not seconds: {}",
            result.duration_ms
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_default_form_does_not_interpolate_shell_metacharacters() {
        let (_dir, _data, _root, runs) = fixture("runs-no-shell");

        let result = runs
            .exec(argv("printf", &["%s", "$HOME `id` *"]))
            .expect("printf runs");

        assert_eq!(
            result.stdout, "$HOME `id` *",
            "without shell: true the argument is passed literally, never expanded"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_nonzero_exit_keeps_its_status_and_standard_error() {
        let (_dir, _data, _root, runs) = fixture("runs-exit");

        let result = runs
            .exec(argv("sh", &["-c", "echo err >&2; exit 3"]))
            .expect("sh runs");

        assert_eq!(result.exit_code, Some(3));
        assert_eq!(result.stderr, "err\n");
        assert!(!result.timed_out);
        assert!(!result.truncated);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_timeout_kills_the_process_group_and_reports_no_exit_code() {
        let (_dir, _data, root, runs) = fixture("runs-timeout");

        let result = runs
            .exec(ExecRequest {
                command: "sh".to_owned(),
                args: vec![
                    "-c".to_owned(),
                    "echo $$ > child.pid; exec sleep 5".to_owned(),
                ],
                // Two seconds, not 200 ms: the assertion needs the shell to have spawned and
                // written its pid before the deadline. A loaded runner can miss a 200 ms window and
                // then fail on the missing file rather than on the timeout's behaviour.
                timeout_ms: Some(2_000),
                ..ExecRequest::default()
            })
            .expect("sh runs");

        assert!(result.timed_out, "the 2 s timeout expired: {result:?}");
        assert_eq!(result.exit_code, None, "a killed process has no exit code");

        // The pid in the file is the shell's — and after `exec`, the sleep's. It must be gone:
        // killing only the direct child would leave a process group member behind.
        let pid: i32 = fs::read_to_string(root.join("child.pid"))
            .expect("the child wrote its pid")
            .trim()
            .parse()
            .expect("the pid is a number");
        assert!(
            wait_until_dead(pid as u32, Duration::from_secs(3)).await,
            "the process group is still running after a timeout (pid {pid})"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_timeout_reaches_a_background_process_in_the_group_too() {
        let (_dir, _data, root, runs) = fixture("runs-timeout-group");

        // The background sleep is a different process in the shell's process group. Its output is
        // redirected so it cannot keep the pipes open: if only the direct child were killed, it
        // would outlive the call and this test would see it.
        //
        // The foreground `exec sleep` (not `wait`) is deliberate: `wait` can return early on a shell
        // that reports a failed background spawn, and then `timed_out` is false for a reason that is
        // not the timeout. `exec` leaves one long-lived child in place. Two seconds, not 500 ms,
        // gives a loaded runner time to spawn the shell and for it to write the two pid files before
        // the deadline; a 500 ms deadline could otherwise fire before the writes and fail differently.
        let result = runs
            .exec(ExecRequest {
                command: "sh".to_owned(),
                args: vec![
                    "-c".to_owned(),
                    "sleep 5 >/dev/null 2>&1 & echo $! > background.pid; echo $$ > child.pid; exec sleep 5"
                        .to_owned(),
                ],
                timeout_ms: Some(2_000),
                ..ExecRequest::default()
            })
            .expect("sh runs");

        assert!(result.timed_out, "the 2 s timeout expired: {result:?}");
        let read_pid = |name: &str| -> i32 {
            fs::read_to_string(root.join(name))
                .expect("the child wrote its pid")
                .trim()
                .parse()
                .expect("the pid is a number")
        };
        let shell = read_pid("child.pid");
        let background = read_pid("background.pid");
        assert_ne!(shell, background, "the background job is its own process");
        for (label, pid) in [("shell", shell), ("background sleep", background)] {
            assert!(
                wait_until_dead(pid as u32, Duration::from_secs(3)).await,
                "the {label} (pid {pid}) must not be running after the timeout"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn output_over_the_cap_keeps_its_head_and_the_child_still_finishes() {
        let (_dir, _data, _root, runs) = fixture("runs-stdout-cap");

        let result = runs
            .exec(argv("sh", &["-c", "head -c 2097152 /dev/zero"]))
            .expect("the writer runs");

        assert_eq!(
            result.exit_code,
            Some(0),
            "the child finished because both pipes stayed drained: {:?}",
            result.exit_code
        );
        assert!(result.truncated, "2 MiB is over the 1 MiB stdout cap");
        assert_eq!(result.stdout.len(), MAX_STDOUT_BYTES);
        assert!(
            result.stdout.bytes().all(|byte| byte == 0),
            "the retained bytes are the head of what the child wrote"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stderr_is_capped_by_the_same_rule() {
        let (_dir, _data, _root, runs) = fixture("runs-stderr-cap");

        let result = runs
            .exec(argv("sh", &["-c", "head -c 2097152 /dev/zero >&2"]))
            .expect("the writer runs");

        assert_eq!(result.exit_code, Some(0));
        assert!(result.truncated);
        assert_eq!(result.stderr.len(), MAX_STDERR_BYTES);
    }

    #[cfg(unix)]
    #[test]
    fn a_cwd_outside_the_files_root_is_refused_before_the_command_runs() {
        let (dir, _data, root, runs) = fixture("runs-cwd-outside");
        let outside = dir.join("outside");
        fs::create_dir_all(&outside).expect("the directory outside the root");

        for cwd in ["../outside", "nested/../../outside"] {
            let error = runs
                .exec(ExecRequest {
                    command: "touch".to_owned(),
                    args: vec!["ran".to_owned()],
                    cwd: Some(cwd.to_owned()),
                    ..ExecRequest::default()
                })
                .expect_err("a cwd that leaves the root is refused");
            assert!(
                matches!(error, RunsError::Cwd(files::FilesError::Parent)),
                "{cwd}: {error:?}"
            );
        }

        let absolute = outside.to_str().expect("the temp path is UTF-8");
        let error = runs
            .exec(ExecRequest {
                command: "touch".to_owned(),
                args: vec!["ran".to_owned()],
                cwd: Some(absolute.to_owned()),
                ..ExecRequest::default()
            })
            .expect_err("an absolute cwd is outside the sandbox by definition");
        assert!(
            matches!(error, RunsError::Cwd(files::FilesError::Absolute)),
            "{error:?}"
        );

        assert!(!outside.join("ran").exists());
        assert!(!root.join("ran").exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_history_preview_is_capped_and_never_echoes_a_credential() {
        let (_dir, _data, _root, runs) = fixture("runs-preview");
        let long = format!("srm_deadbeef0123456789 {}", "x".repeat(PREVIEW_CHARS * 2));

        let result = runs
            .exec(argv("printf", &["%s", &long]))
            .expect("printf runs");
        assert_eq!(result.stdout, long, "the answer is exact, not the preview");

        let row = runs.get(&result.id).expect("the row reads back");
        assert!(
            row.stdout_preview.chars().count() <= PREVIEW_CHARS,
            "the preview is capped at {PREVIEW_CHARS} characters"
        );
        assert!(
            row.stdout_preview.contains("srm_***"),
            "the credential shape is replaced: {}",
            row.stdout_preview
        );
        assert!(
            !row.stdout_preview.contains("srm_deadbeef"),
            "the token itself is never written to the history"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_cwd_inside_the_files_root_is_where_the_command_starts() {
        let (_dir, _data, root, runs) = fixture("runs-cwd-inside");
        let inside = root.join("nested");
        fs::create_dir_all(&inside).expect("the nested directory");

        let result = runs
            .exec(ExecRequest {
                command: "pwd".to_owned(),
                cwd: Some("nested".to_owned()),
                ..ExecRequest::default()
            })
            .expect("pwd runs");

        let expected = fs::canonicalize(&inside).expect("the directory canonicalizes");
        assert_eq!(
            result.stdout.trim_end(),
            expected.to_string_lossy(),
            "the command starts in the resolved directory"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_recorded_with_its_result_and_read_back_by_id() {
        let (_dir, data, root, runs) = fixture("runs-history");

        let mut env = BTreeMap::new();
        env.insert("RUN_BODY".to_owned(), "body-not-in-history\n".to_owned());
        let with_body = runs
            .exec(ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), "printf %s \"$RUN_BODY\"".to_owned()],
                env,
                ..ExecRequest::default()
            })
            .expect("the writer runs");
        assert_eq!(with_body.stdout, "body-not-in-history\n");

        assert_eq!(
            runs.get(&with_body.id)
                .expect("the row reads back")
                .stdout_preview,
            "body-not-in-history\n",
            "a short body is in the history as its preview, and the full answer is on the result"
        );

        let second = runs.exec(argv("echo", &["two"])).expect("echo runs");

        let rows = runs.list(20).expect("the history lists");
        assert_eq!(rows.len(), 2, "one call is one row");
        assert_eq!(rows[0].id, second.id, "list is newest first");
        assert_eq!(rows[1].id, with_body.id);
        assert_eq!(rows[0].command, "echo");
        assert_eq!(rows[0].args, ["two"]);
        assert_eq!(rows[0].exit_code, Some(0));
        assert!(!rows[0].timed_out);
        assert_eq!(rows[0].stdout_bytes, 4, "\"two\\n\" is four bytes");
        assert_eq!(rows[0].stderr_bytes, 0);
        assert!(rows[0].started_at_ms > 0);
        assert_eq!(
            rows[0].cwd,
            fs::canonicalize(&root)
                .expect("the root canonicalizes")
                .to_string_lossy()
                .into_owned()
        );

        assert_eq!(
            runs.get(&second.id).expect("the row is gettable"),
            rows[0],
            "get returns the same history row list returns"
        );
        assert!(
            matches!(runs.get("run-unknown"), Err(RunsError::UnknownRun)),
            "an id no row carries is an honest refusal"
        );

        let raw = fs::read_to_string(data.join(HISTORY_FILE)).expect("the history is on disk");
        assert!(
            raw.contains("\"stdout_preview\""),
            "the history carries a capped preview, not a body-only row: {raw}"
        );
        assert_eq!(raw.lines().count(), 2);
    }

    /// Task 2: `Runs` is the executor, so it is the one that publishes accepted/running/terminal
    /// state and the bounded captured head into the shared boot-scoped store. These tests hold the
    /// `Arc` they hand to `Runs::with_live` as the seam for observing and perturbing that store.
    #[cfg(unix)]
    mod runs_live_lifecycle {
        use super::*;

        /// A fixture whose shared live store the test keeps a handle to.
        fn fixture_with_live(
            label: &str,
        ) -> (
            crate::test_support::TempDir,
            PathBuf,
            PathBuf,
            Runs,
            std::sync::Arc<crate::runs_live::LiveRuns>,
        ) {
            let dir = crate::test_support::TempDir::new(label);
            let data = dir.join("data");
            let root = dir.join("root");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            fs::create_dir_all(&root).expect("the files root is creatable");
            let live = std::sync::Arc::new(crate::runs_live::LiveRuns::new());
            let runs = Runs::with_live(&data, &root, Limits::default(), live.clone());
            (dir, data, root, runs, live)
        }

        #[cfg(unix)]
        #[test]
        fn a_completed_run_reaches_a_terminal_live_state() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-live-completed");

            let ok = runs.exec(argv("echo", &["hello"])).expect("echo runs");
            assert_eq!(ok.exit_code, Some(0));

            // The accepted id is live and reached an executor-confirmed terminal state.
            let page = runs.status(&ok.id, 0).expect("the run is live");
            assert_eq!(page.state, RunState::Succeeded(0));
            assert_eq!(page.state.as_str(), "succeeded");
            assert!(!page.pruned, "a fresh cursor is not pruned");
            assert!(!page.truncated, "a short capture is not truncated");
            assert_eq!(
                page.output.as_slice(),
                b"hello\n",
                "the bounded captured head is in the live page"
            );

            // A nonzero exit maps to Failed(code), not Succeeded.
            let bad = runs
                .exec(argv("sh", &["-c", "exit 7"]))
                .expect("the shell runs");
            assert_eq!(bad.exit_code, Some(7));
            assert_eq!(
                runs.status(&bad.id, 0).expect("the run is live").state,
                RunState::Failed(7)
            );

            // The test's handle sees exactly what status reports: the shared store is the one
            // Runs writes to, not a separate copy.
            assert!(live.page(&ok.id, 0).is_some());
            assert_eq!(
                live.page(&bad.id, 0).expect("live").state,
                RunState::Failed(7)
            );

            // The durable row is still the honest record and is unchanged by the live bookkeeping.
            assert_eq!(
                runs.get(&ok.id).expect("history row").stdout_preview,
                "hello\n"
            );
        }

        #[cfg(unix)]
        #[test]
        fn a_timeout_reaches_timed_out_not_success() {
            let (_dir, _data, _root, runs, _live) = fixture_with_live("runs-live-timeout");

            let result = runs
                .exec(ExecRequest {
                    command: "sh".to_owned(),
                    args: vec!["-c".to_owned(), "exec sleep 5".to_owned()],
                    timeout_ms: Some(500),
                    ..ExecRequest::default()
                })
                .expect("sh runs");
            assert!(result.timed_out, "the 500ms timeout expired");
            assert_eq!(result.exit_code, None, "a killed process has no exit code");

            let page = runs.status(&result.id, 0).expect("the run is live");
            assert_eq!(page.state, RunState::TimedOut);
            assert_eq!(page.state.as_str(), "timed_out");
            assert!(
                !matches!(page.state, RunState::Succeeded(_) | RunState::Failed(_)),
                "a timeout is never reported as a normal terminal exit"
            );
        }

        #[cfg(unix)]
        #[test]
        fn a_pre_spawn_refusal_creates_no_live_run() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-live-refusal");

            // A program that does not exist is refused at the spawn gate. The id for this first
            // exec would be run-{t}-0 for a t bracketed by the call; none of those ids may be live.
            let before = now_ms();
            let refused = runs.exec(argv("summrise-no-such-program-xyz", &[]));
            assert!(
                matches!(refused, Err(RunsError::ProgramNotFound)),
                "unexpected refusal: {refused:?}"
            );
            let after = now_ms();
            for t in before..=after {
                let would_be = format!("run-{t}-0");
                assert!(
                    live.page(&would_be, 0).is_none(),
                    "a refused spawn left a live run under {would_be}"
                );
                assert!(runs.status(&would_be, 0).is_none());
            }

            // A validation refusal happens even before an id is generated: nothing is recorded.
            assert!(matches!(
                runs.exec(argv("", &[])),
                Err(RunsError::EmptyCommand)
            ));

            // A subsequent successful run IS recorded. The refused attempts consumed no live entry,
            // so the only live run is the accepted one.
            let ok = runs.exec(argv("true", &[])).expect("true runs");
            assert!(runs.status(&ok.id, 0).is_some(), "the accepted run is live");
            assert_eq!(
                live.page(&ok.id, 0).expect("live").state,
                RunState::Succeeded(0)
            );
        }

        #[cfg(unix)]
        #[test]
        fn an_unconfirmed_live_run_is_unknown_not_success() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-live-unknown");
            let result = runs.exec(argv("true", &[])).expect("true runs");

            // Test seam: the executor loses confirmation of the terminal outcome. Honesty demands
            // `unknown` — never a fabricated success, failure or exit code.
            live.set_state(&result.id, RunState::Unknown);

            let page = runs.status(&result.id, 0).expect("the run is still live");
            assert_eq!(page.state, RunState::Unknown);
            assert_eq!(page.state.as_str(), "unknown");
            assert!(
                !matches!(page.state, RunState::Succeeded(_) | RunState::Failed(_)),
                "an unconfirmed run must not be reported with a terminal outcome"
            );
        }
    }

    /// Task 3: the executor, not the client, confirms that a retry refers to the same accepted
    /// request. A replay must not spawn a second process, a changed request under the same key must
    /// be refused before the spawn, and a spawn failure must release its reservation.
    #[cfg(unix)]
    mod executor_idempotency {
        use super::*;
        use crate::runs_live::LIVE_MAX_KEY_BYTES;
        use serde_json::json;

        /// A fixture whose shared live store the test keeps a handle to.
        fn fixture_with_live(
            label: &str,
        ) -> (
            crate::test_support::TempDir,
            PathBuf,
            PathBuf,
            Runs,
            std::sync::Arc<crate::runs_live::LiveRuns>,
        ) {
            let dir = crate::test_support::TempDir::new(label);
            let data = dir.join("data");
            let root = dir.join("root");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            fs::create_dir_all(&root).expect("the files root is creatable");
            let live = std::sync::Arc::new(crate::runs_live::LiveRuns::new());
            let runs = Runs::with_live(&data, &root, Limits::default(), live.clone());
            (dir, data, root, runs, live)
        }

        /// An argv request carrying an executor-confirmed key.
        fn keyed(command: &str, args: &[&str], key: &str) -> ExecRequest {
            ExecRequest {
                command: command.to_owned(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                idempotency_key: Some(key.to_owned()),
                ..ExecRequest::default()
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_replay_after_restart_without_a_live_row_is_an_error_not_a_panic() {
            let dir = crate::test_support::TempDir::new("runs-replay-evicted");
            let data = dir.join("data");
            let root = dir.join("root");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            fs::create_dir_all(&root).expect("the files root is creatable");
            let request = keyed("sh", &["-c", "true"], "restart-key");
            // The first boot accepts and completes the keyed run, reserving the key durably.
            Runs::new(&data, &root)
                .exec_with_key(request.clone())
                .expect("the first run starts");
            // A second boot has the durable key but an empty live set: the replay has no page.
            let replayed = Runs::new(&data, &root).exec(request);
            assert!(
                matches!(replayed, Err(RunsError::UnknownRun)),
                "a replay whose live row is gone must be a typed error, never a panic"
            );
        }

        #[cfg(unix)]
        #[test]
        fn a_replayed_key_returns_the_same_id_without_a_second_spawn() {
            let (_dir, _data, root, runs, _live) = fixture_with_live("runs-idempotent-replay");
            let counter = root.join("counter");
            // The command's only effect is one appended line, so the file is the spawn proof.
            let script = "printf 'x\\n' >> counter";
            let first_request = keyed("sh", &["-c", script], "retry-key");
            let second_request = first_request.clone();

            let first = runs
                .exec_with_key(first_request)
                .expect("the first run starts");
            let ExecOutcome::Completed(first_result) = first else {
                panic!("the first call must spawn a run");
            };
            let second = runs
                .exec_with_key(second_request)
                .expect("the retry replays");
            let ExecOutcome::Replayed { id, state } = second else {
                panic!("the retry must replay, never spawn a second process");
            };
            assert_eq!(id, first_result.id, "both calls name the one accepted run");
            assert_eq!(
                state,
                RunState::Succeeded(0),
                "the replay reports the executor's own state"
            );
            assert_eq!(
                fs::read_to_string(&counter)
                    .expect("the counter file")
                    .lines()
                    .count(),
                1,
                "exactly one process appended to the counter"
            );
            assert_eq!(runs.list(10).expect("history").len(), 1, "one durable row");
        }

        #[cfg(unix)]
        #[test]
        fn a_key_reused_with_a_different_request_is_an_idempotency_conflict() {
            let (_dir, _data, root, runs, live) = fixture_with_live("runs-idempotent-conflict");
            let counter = root.join("counter");
            let original = keyed("sh", &["-c", "printf 'x\\n' >> counter"], "same-key");
            let first = runs
                .exec_with_key(original.clone())
                .expect("the first request is accepted");
            let ExecOutcome::Completed(first_result) = first else {
                panic!("the first call must spawn a run");
            };

            let changed = keyed("sh", &["-c", "printf 'y\\n' >> counter"], "same-key");
            let refused = runs.exec_with_key(changed);
            assert!(
                matches!(refused, Err(RunsError::IdempotencyConflict)),
                "a reused key with a changed request is refused before spawn"
            );
            assert_eq!(
                fs::read_to_string(&counter)
                    .expect("the counter file")
                    .lines()
                    .count(),
                1,
                "the conflicting request never spawned"
            );
            assert_eq!(runs.list(10).expect("history").len(), 1);
            assert_eq!(
                live.page(&first_result.id, 0).expect("live").state,
                RunState::Succeeded(0)
            );

            // The conflict did not poison the original key: an identical retry still replays.
            let again = runs
                .exec_with_key(original)
                .expect("the original request still replays");
            assert!(
                matches!(again, ExecOutcome::Replayed { ref id, .. } if id == &first_result.id)
            );
        }

        #[cfg(unix)]
        #[test]
        fn a_key_over_the_length_cap_is_refused_before_spawn() {
            let (_dir, _data, root, runs, live) = fixture_with_live("runs-idempotent-long-key");
            let long = "k".repeat(LIVE_MAX_KEY_BYTES + 1);
            let counter = root.join("counter");
            let before = now_ms();
            let refused =
                runs.exec_with_key(keyed("sh", &["-c", "printf 'x\\n' >> counter"], &long));
            let after = now_ms();
            assert!(
                matches!(refused, Err(RunsError::InvalidIdempotencyKey)),
                "an over-long key is refused whole, not truncated"
            );
            assert!(
                !counter.exists(),
                "no process was spawned for an invalid key"
            );
            for t in before..=after {
                let would_be = format!("run-{t}-0");
                assert!(
                    live.page(&would_be, 0).is_none(),
                    "an invalid key left a live run under {would_be}"
                );
                assert!(runs.status(&would_be, 0).is_none());
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_failed_spawn_leaves_no_live_run() {
            let (_dir, _data, _root, runs, live) =
                fixture_with_live("runs-idempotent-spawn-failure");
            let before = now_ms();
            let refused =
                runs.exec_with_key(keyed("summrise-no-such-program-t3", &[], "spawn-key"));
            let after = now_ms();
            assert!(
                matches!(refused, Err(RunsError::ProgramNotFound)),
                "the spawn still reports its own refusal"
            );
            for t in before..=after {
                let would_be = format!("run-{t}-0");
                assert!(
                    live.page(&would_be, 0).is_none(),
                    "a reserved run was not released after the failed spawn: {would_be}"
                );
                assert!(runs.status(&would_be, 0).is_none());
            }

            // The removed reservation must not wedge the key. An identical retry gets a fresh
            // reservation and a fresh spawn refusal — never a Replay of the phantom run.
            let identical =
                runs.exec_with_key(keyed("summrise-no-such-program-t3", &[], "spawn-key"));
            assert!(
                matches!(identical, Err(RunsError::ProgramNotFound)),
                "the same key with the same request was reserved anew, not replayed"
            );

            // A corrected request with the same key can now spawn and complete.
            let later = runs
                .exec_with_key(keyed("true", &[], "spawn-key"))
                .expect("the removed key can be used again");
            assert!(
                matches!(later, ExecOutcome::Completed(ref result) if result.exit_code == Some(0))
            );
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn an_idempotency_conflict_is_a_typed_tool_refusal() {
            let (_dir, _data, _root, runs, _live) =
                fixture_with_live("runs-idempotent-tool-conflict");
            let runs = std::sync::Arc::new(runs);
            let first = json!({ "command": "true", "idempotency_key": "tool-key" });
            match super::call(&runs, "runs.exec", first.as_object().unwrap().clone()).await {
                Ok(_) => {}
                Err(_) => panic!("the first call starts a run"),
            }
            let changed = json!({ "command": "false", "idempotency_key": "tool-key" });
            match super::call(&runs, "runs.exec", changed.as_object().unwrap().clone()).await {
                Err(crate::mcp::ToolError::Declined { kind, .. }) => {
                    assert_eq!(kind, "idempotency_conflict");
                }
                Err(_) => panic!("a conflict must be the typed idempotency_conflict refusal"),
                Ok(_) => panic!("a changed request under a live key must not run"),
            }
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn an_overlong_idempotency_key_is_a_typed_tool_refusal() {
            let (_dir, _data, root, runs, _live) = fixture_with_live("runs-idempotent-tool-key");
            let runs = std::sync::Arc::new(runs);
            let counter = root.join("counter");
            let args = json!({
                "command": "sh",
                "args": ["-c", "printf 'x\\n' >> counter"],
                "idempotency_key": "k".repeat(LIVE_MAX_KEY_BYTES + 1),
            });
            match super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await {
                Err(crate::mcp::ToolError::Declined { kind, .. }) => {
                    assert_eq!(kind, "invalid_idempotency_key");
                }
                Err(_) => {
                    panic!("an over-long key must be the typed invalid_idempotency_key refusal")
                }
                Ok(_) => panic!("an over-long key must be refused before spawn"),
            }
            assert!(!counter.exists(), "the refused call spawned no process");
        }
    }

    /// Task 4: `wait: false` splits accept from reap. The executor hands back a run id without
    /// waiting on the child, while one blocking worker keeps ownership of the child, drains both
    /// pipes under the existing caps, reaps on timeout and writes the same durable row. A spawn
    /// refusal is still surfaced on this call, never hidden behind an accepted answer.
    #[cfg(unix)]
    mod non_blocking_accept {
        use super::*;
        use serde_json::{json, Value};

        /// A fixture whose shared live store the test keeps a handle to.
        fn fixture_with_live(
            label: &str,
        ) -> (
            crate::test_support::TempDir,
            PathBuf,
            PathBuf,
            Runs,
            std::sync::Arc<crate::runs_live::LiveRuns>,
        ) {
            let dir = crate::test_support::TempDir::new(label);
            let data = dir.join("data");
            let root = dir.join("root");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            fs::create_dir_all(&root).expect("the files root is creatable");
            let live = std::sync::Arc::new(crate::runs_live::LiveRuns::new());
            let runs = Runs::with_live(&data, &root, Limits::default(), live.clone());
            (dir, data, root, runs, live)
        }

        /// `ToolError` deliberately has no `Debug`, so unwrap by matching, never by `.expect()`.
        fn accepted(result: Result<String, crate::mcp::ToolError>, why: &str) -> String {
            match result {
                Ok(answer) => answer,
                Err(_) => panic!("{why}"),
            }
        }

        /// Find a child by its unique argv marker. The refusal deliberately carries no pid, so a
        /// test cannot ask for one; scanning `/proc` is the honest way to prove nothing survived.
        #[cfg(unix)]
        fn a_process_carrying(marker: &str) -> bool {
            let entries = match fs::read_dir("/proc") {
                Ok(entries) => entries,
                Err(_) => return false,
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !name
                    .to_string_lossy()
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
                {
                    continue;
                }
                if let Ok(cmdline) = fs::read(entry.path().join("cmdline")) {
                    if String::from_utf8_lossy(&cmdline).contains(marker) {
                        return true;
                    }
                }
            }
            false
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn an_accepted_run_is_durable_before_the_answer() {
            let (_dir, data, _root, runs, live) = fixture_with_live("runs-durable-accept");
            let marker = "SUMMRISE_DURABLE_ACCEPT_9F3A";
            let args = json!({
                "command": "sh",
                "args": ["-c", format!("echo {marker}; sleep 5")],
                "wait": false,
                "timeout_ms": 10_000,
            });
            let runs = std::sync::Arc::new(runs);
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(answer["state"], "accepted");
            assert_eq!(answer["accepted"], true);
            let id = answer["id"].as_str().expect("an id").to_owned();

            // The acceptance row is already on disk when the answer is read: no wait for a worker.
            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("accept wrote the pending journal before answering");
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            assert_eq!(lines.len(), 1, "exactly one acceptance line, got {lines:?}");
            let row: Value = serde_json::from_str(lines[0]).expect("a JSON pending line");
            assert_eq!(row["k"], "open");
            assert_eq!(row["id"], id);
            assert!(row["at"].as_u64().is_some_and(|at| at > 0));
            let digest = row["digest"].as_str().expect("a bounded digest");
            assert!(!digest.is_empty(), "the digest is not empty");
            assert!(digest.len() <= crate::runs_pending::PENDING_DIGEST_MAX_BYTES);
            assert!(
                digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "a canonical-request digest is lowercase hex: {digest}"
            );
            assert!(
                !text.contains(marker) && !text.contains("sleep"),
                "a pending line never carries a command body: {text}"
            );
            assert_eq!(live.page(&id, 0).expect("live").state, RunState::Running);
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn a_failed_pending_write_starts_no_surviving_child() {
            use std::os::unix::fs::PermissionsExt;

            let (_dir, data, _root, runs, live) = fixture_with_live("runs-pending-refusal");
            // Inject the failed write through the data dir: the child spawns, then `open` cannot
            // create the journal file and the whole accept must be refused.
            fs::set_permissions(&data, fs::Permissions::from_mode(0o500))
                .expect("the data directory becomes read-only");
            let marker = "SUMMRISE_PENDING_REFUSAL_7C2B";
            let args = json!({
                "command": "sh",
                "args": ["-c", format!("echo {marker}; sleep 5")],
                "wait": false,
            });
            let runs = std::sync::Arc::new(runs);
            match super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await {
                Err(crate::mcp::ToolError::Declined { kind, message, .. }) => {
                    assert_eq!(kind, "run_not_started");
                    assert!(
                        message.contains("pending"),
                        "a typed pending refusal: {message}"
                    );
                    assert!(
                        !message.contains(&data.display().to_string()),
                        "the refusal carries no path: {message}"
                    );
                }
                Err(_) => panic!("a pending failure must stay a typed refusal"),
                Ok(_) => panic!("a failed pending write was hidden behind an accepted answer"),
            }
            fs::set_permissions(&data, fs::Permissions::from_mode(0o700))
                .expect("restore the fixture for cleanup");

            // No acceptance row exists: an accepted answer could never have been without one.
            assert!(
                !data.join(crate::runs_pending::PENDING_FILE).exists(),
                "no pending row was written"
            );
            // No live reservation and no durable history row survived the refusal.
            let before = now_ms();
            let after = now_ms();
            for t in before..=after {
                let would_be = format!("run-{t}-0");
                assert!(live.page(&would_be, 0).is_none());
                assert!(runs.status(&would_be, 0).is_none());
            }
            assert!(runs.list(100).expect("the history is readable").is_empty());
            // The spawned child was killed and reaped, not detached into the process table.
            assert!(
                !a_process_carrying(marker),
                "a child of the refused accept is still running"
            );
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn an_accepted_run_returns_before_the_command_finishes() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-accepted-early");
            // Built through the typed request so a missing `wait` field is a compile error, then
            // rendered as the wire arguments the MCP boundary actually parses.
            let request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), "sleep 3".to_owned()],
                wait: Some(false),
                timeout_ms: Some(10_000),
                ..ExecRequest::default()
            };
            let args = json!({
                "command": request.command,
                "args": request.args,
                "wait": request.wait,
                "timeout_ms": request.timeout_ms,
            });
            let runs = std::sync::Arc::new(runs);
            let started = Instant::now();
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(1),
                "accept waited {elapsed:?} on a 3 s command"
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(
                answer["state"], "accepted",
                "the wire answer is the accept answer"
            );
            assert_eq!(answer["accepted"], true);
            let id = answer["id"].as_str().expect("an id").to_owned();
            assert!(runs.status(&id, 0).is_some(), "the run is live on return");
            assert!(live.page(&id, 0).is_some());
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn an_accepted_run_still_reaches_a_terminal_live_state_and_history_row() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-accepted-terminal");
            let runs = std::sync::Arc::new(runs);
            let args = json!({
                "command": "sh",
                "args": ["-c", "printf done; exit 0"],
                "wait": false,
            });
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(answer["state"], "accepted");
            let id = answer["id"].as_str().expect("an id").to_owned();

            let deadline = Instant::now() + Duration::from_secs(10);
            let terminal = loop {
                let page = runs.status(&id, 0).expect("the accepted run stays live");
                if !matches!(page.state, RunState::Accepted | RunState::Running) {
                    break page.state;
                }
                assert!(
                    Instant::now() < deadline,
                    "the run never reached a terminal state"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            assert_eq!(terminal, RunState::Succeeded(0));

            // The same worker that published the terminal state wrote the durable row.
            let row = loop {
                match runs.get(&id) {
                    Ok(row) => break row,
                    Err(_) => {
                        assert!(
                            Instant::now() < deadline,
                            "the durable row was never written"
                        );
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            };
            assert_eq!(row.id, id);
            assert_eq!(row.exit_code, Some(0));
            assert_eq!(row.stdout_preview, "done");
            assert_eq!(
                live.page(&id, 0).expect("live").state,
                RunState::Succeeded(0)
            );
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn a_finished_worker_closes_its_pending_row_once() {
            let (_dir, data, _root, runs, live) = fixture_with_live("runs-worker-close-once");
            let runs = std::sync::Arc::new(runs);
            let marker = "SUMMRISE_WORKER_CLOSE_ONCE_6B21";
            let args = json!({
                "command": "sh",
                "args": ["-c", format!("printf {marker}; exit 0")],
                "wait": false,
            });
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(answer["state"], "accepted");
            let id = answer["id"].as_str().expect("an id").to_owned();

            // The worker owns `finish`; wait for its terminal transition and its close line.
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let page = live.page(&id, 0).expect("the accepted run stays live");
                if !matches!(page.state, RunState::Accepted | RunState::Running)
                    && runs.pending.disposition_of(&id)
                        == Some(crate::runs_exit::ExitDisposition::Finished)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "the worker never closed the row");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }

            // Read the journal directly: the close is the last word and carries no exit code.
            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the pending journal exists");
            let closes: Vec<&str> = text
                .lines()
                .filter(|line| line.contains("\"k\":\"close\""))
                .collect();
            assert_eq!(closes.len(), 1, "exactly one close line, got {closes:?}");
            let close: Value = serde_json::from_str(closes[0]).expect("a JSON close line");
            assert_eq!(close["id"], id);
            assert_eq!(close["d"], "finished");
            assert!(
                close.get("exit_code").is_none(),
                "a close line never carries an exit code"
            );
            assert!(
                close.get("stdout").is_none(),
                "a close line carries no output"
            );
            assert!(
                !text.contains(marker),
                "the pending journal never carries a command body"
            );

            // The ended worker unregisters itself, so the registry holds no ended run by the time
            // the drain runs. Wait for that seam rather than racing the worker's last statement.
            let registry_deadline = Instant::now() + Duration::from_secs(5);
            while !runs
                .workers
                .slots
                .lock()
                .expect("registry lock")
                .handles
                .is_empty()
            {
                assert!(
                    Instant::now() < registry_deadline,
                    "the ended worker stayed registered"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let summary = runs.drain_workers(200);
            assert_eq!(
                (summary.joined, summary.interrupted),
                (0, 0),
                "an ended worker is already gone"
            );

            // A second close cannot overwrite the last word.
            assert!(matches!(
                runs.pending
                    .close(&id, crate::runs_exit::ExitDisposition::Finished),
                Err(crate::runs_pending::PendingError::UnknownRun)
            ));
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn a_still_live_worker_is_interrupted_by_the_drain() {
            let (_dir, data, _root, runs, live) = fixture_with_live("runs-worker-drain-interrupt");
            let runs = std::sync::Arc::new(runs);
            let marker = "SUMMRISE_WORKER_DRAIN_4C77";
            let args = json!({
                "command": "sh",
                "args": ["-c", format!("echo {marker}; sleep 30")],
                "wait": false,
                "timeout_ms": 60_000,
            });
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            let id = answer["id"].as_str().expect("an id").to_owned();

            // The child is reachable through the stored (pid, child) seam while its worker runs.
            let pid = {
                let children = runs.children.lock().expect("children lock");
                let slot = children.get(&id).expect("the child was registered").clone();
                let guard = slot.lock().expect("child slot lock");
                guard
                    .as_ref()
                    .map(|(pid, _)| *pid)
                    .expect("a live child is stored")
            };
            let proc = PathBuf::from(format!("/proc/{pid}"));
            assert!(proc.exists(), "the child is live before the drain");
            assert!(matches!(
                live.page(&id, 0).expect("live").state,
                RunState::Accepted | RunState::Running
            ));

            let summary = runs.drain_workers(200);
            assert_eq!(summary.joined, 0, "the worker was still live");
            assert_eq!(summary.interrupted, 1, "the live run was interrupted");
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(crate::runs_exit::ExitDisposition::Interrupted)
            );

            let deadline = Instant::now() + Duration::from_secs(5);
            while proc.exists() {
                assert!(Instant::now() < deadline, "the child survived the drain");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the pending journal exists");
            let close_line = text
                .lines()
                .rfind(|line| line.contains("\"k\":\"close\""))
                .expect("a close line");
            let close: Value = serde_json::from_str(close_line).expect("a JSON close line");
            assert_eq!(close["id"], id);
            assert_eq!(close["d"], "interrupted");
            assert!(
                close.get("exit_code").is_none(),
                "an interrupted close never carries an exit code"
            );
        }

        #[test]
        fn the_worker_registry_never_holds_an_ended_run() {
            let registry = WorkerRegistry::new(1);
            let (release, idle) = std::sync::mpsc::channel::<()>();
            let ended = thread::spawn(|| {});
            let end_deadline = Instant::now() + Duration::from_secs(5);
            while !ended.is_finished() {
                assert!(Instant::now() < end_deadline, "the first worker ended");
                thread::sleep(Duration::from_millis(5));
            }
            registry
                .try_reserve()
                .expect("an ended handle can be registered")
                .commit("run-1-1".to_string(), ended);

            // The single slot must be free despite the stale handle: an ended run is reaped.
            let live = thread::spawn(move || {
                let _ = idle.recv();
            });
            registry
                .try_reserve()
                .expect("the ended handle did not hold the only slot")
                .commit("run-1-2".to_string(), live);
            assert_eq!(
                registry
                    .slots
                    .lock()
                    .expect("the registry lock")
                    .handles
                    .len(),
                1,
                "only the live worker is held"
            );
            let _ = release.send(());
        }

        #[test]
        fn worker_registry_refuses_more_than_two_live_runs() {
            let registry = WorkerRegistry::new(2);
            let (release, idle) = std::sync::mpsc::channel::<()>();
            let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
            let idle = Arc::new(Mutex::new(idle));
            let mut accepted = 0;
            let mut refused = 0;
            for i in 0..5 {
                let idle = Arc::clone(&idle);
                let done_tx = done_tx.clone();
                let handle = thread::spawn(move || {
                    let _ = idle.lock().expect("the idle lock").recv();
                    let _ = done_tx.send(());
                });
                match registry.try_reserve() {
                    Ok(reservation) => {
                        reservation.commit(format!("run-1-{i}"), handle);
                        accepted += 1;
                    }
                    Err(RegisterError::Full) => refused += 1,
                }
            }
            assert_eq!(
                (accepted, refused),
                (2, 3),
                "two live slots, three refusals"
            );
            for _ in 0..5 {
                let _ = release.send(());
            }
            for _ in 0..5 {
                done_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("every worker ended");
            }
            // Ended runs no longer hold slots, so a fresh worker registers.
            let replacement = thread::spawn(|| {});
            registry
                .try_reserve()
                .expect("ended workers released their slots")
                .commit("run-1-9".to_string(), replacement);
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn wait_false_does_not_mask_a_spawn_refusal() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-accepted-refusal");
            let runs = std::sync::Arc::new(runs);
            let args = json!({
                "command": "summrise-no-such-program-t4",
                "wait": false,
            });
            let before = now_ms();
            let started = Instant::now();
            match super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await {
                Err(crate::mcp::ToolError::Declined { kind, message, .. }) => {
                    assert_eq!(kind, "run_not_started");
                    assert!(message.contains("program not found"), "{message}");
                }
                Err(_) => panic!("a spawn refusal must stay a typed refusal"),
                Ok(_) => panic!("wait:false masked the spawn refusal"),
            }
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(1),
                "the refusal was not immediate: {elapsed:?}"
            );
            let after = now_ms();
            for t in before..=after {
                let would_be = format!("run-{t}-0");
                assert!(
                    live.page(&would_be, 0).is_none(),
                    "a refused spawn left a live run under {would_be}"
                );
                assert!(runs.status(&would_be, 0).is_none());
            }
            assert!(runs.list(100).expect("the history is readable").is_empty());
        }

        /// T4-F1 (L1817): a full registry must refuse BEFORE a worker thread exists. The old order
        /// spawned the worker and then registered it, so the worker could win the shared slot and
        /// run the command while the caller answered `worker_unavailable` ("no run was started").
        /// A cap of zero plus a counting spawn seam proves the thread is never created, and the
        /// marker command proves no child survived the refusal.
        #[cfg(unix)]
        #[test]
        fn a_registry_full_refusal_never_creates_a_worker() {
            let (_dir, _data, _root, mut runs, live) =
                fixture_with_live("runs-registry-full-reserve");
            // A cap of zero makes every reservation fail, so every `wait: false` call takes the
            // registry-full refusal path.
            runs.workers = Arc::new(WorkerRegistry::new(0));
            let marker = "SUMMRISE_WORKER_RESERVE_T4F1";
            let request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), format!("echo {marker}; sleep 5")],
                wait: Some(false),
                timeout_ms: Some(10_000),
                ..ExecRequest::default()
            };
            let started = match runs.accept(request).expect("accept spawns the child") {
                AcceptDecision::Started(started) => started,
                AcceptDecision::Replayed { .. } => panic!("a fresh request was replayed"),
            };
            let id = started.id.clone();
            let pid = started.pid;
            let before = now_ms();
            let spawns = std::sync::atomic::AtomicUsize::new(0);
            let outcome = runs.spawn_worker_with(started, |builder, body| {
                spawns.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                builder.spawn(body)
            });
            let after = now_ms();

            assert_eq!(
                spawns.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "a full registry created a worker thread before refusing"
            );
            match outcome {
                Err(RunsError::WorkerUnavailable) => {}
                Err(other) => panic!("a full registry needs the typed refusal: {other}"),
                Ok(_) => panic!("a full registry accepted a run without a worker"),
            }

            // No process, no reservation and no live/status entry — for the id accept published
            // and for every fabricated id in the call's timestamp window.
            assert!(!a_process_carrying(marker), "no child survived the refusal");
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&cmdline).contains(marker),
                "the refused child pid {pid} is still present"
            );
            assert!(live.page(&id, 0).is_none(), "the refused run is not live");
            assert!(
                runs.status(&id, 0).is_none(),
                "the refused run has no status"
            );
            assert!(
                lock(&runs.children).is_empty(),
                "no child stayed registered"
            );
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(ExitDisposition::WorkerUnavailable),
                "the opened row closes worker_unavailable"
            );
            assert!(
                runs.pending.open_ids().is_empty(),
                "the pending row is closed"
            );
            assert!(
                runs.list(100).expect("the history is readable").is_empty(),
                "a refused run wrote no history row"
            );
            assert_eq!(
                lock(&runs.workers.slots).reserved,
                0,
                "a refused run released its reservation"
            );
            for t in before..=after {
                let fabricated = format!("run-{t}-0");
                assert!(
                    live.page(&fabricated, 0).is_none(),
                    "a refused run left a live entry under {fabricated}"
                );
                assert!(runs.status(&fabricated, 0).is_none());
            }
        }

        /// T4-F1 (L1817): under concurrent accepts the registry never hands out more workers than
        /// its cap. The accepted commands park on a gate file, so their slots stay held while the
        /// rest are refused; only accepted runs may append their marker.
        #[cfg(unix)]
        #[test]
        fn concurrent_accepts_never_exceed_the_worker_cap() {
            let (dir, _data, _root, mut runs, _live) = fixture_with_live("runs-worker-cap-race");
            runs.workers = Arc::new(WorkerRegistry::new(2));
            let gate = dir.join("gate");
            let markers = dir.join("markers");
            let callers: Vec<_> = (0..6)
                .map(|index| {
                    let runs = runs.clone();
                    let request = ExecRequest {
                        command: "sh".to_owned(),
                        args: vec![
                            "-c".to_owned(),
                            format!(
                                "while [ ! -e {} ]; do sleep 0.02; done; echo M{index} >> {}",
                                gate.display(),
                                markers.display()
                            ),
                        ],
                        wait: Some(false),
                        timeout_ms: Some(20_000),
                        ..ExecRequest::default()
                    };
                    thread::spawn(move || runs.exec_with_key(request))
                })
                .collect();
            let outcomes: Vec<_> = callers
                .into_iter()
                .map(|caller| caller.join().expect("the caller thread did not unwind"))
                .collect();
            let accepted = outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Ok(ExecOutcome::Accepted { .. })))
                .count();
            assert_eq!(accepted, 2, "the cap admits exactly two workers");
            assert!(
                !markers.exists(),
                "a parked worker cannot have run the command yet"
            );

            fs::write(&gate, b"go").expect("the gate is writable");
            let deadline = Instant::now() + Duration::from_secs(20);
            while runs.list(10).expect("the history is readable").len() < 2 {
                assert!(
                    Instant::now() < deadline,
                    "the accepted workers never finished"
                );
                thread::sleep(Duration::from_millis(20));
            }
            let text = fs::read_to_string(&markers).expect("the accepted runs appended markers");
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(
                lines.len(),
                2,
                "only accepted runs executed the command: {lines:?}"
            );
            assert_eq!(
                lock(&runs.workers.slots).reserved,
                0,
                "every reservation was either committed or released"
            );
        }

        /// T6: when no worker can own a `wait: false` child, the wire refusal is typed
        /// `worker_unavailable` and carries the next-action sentence — never an accepted answer.
        /// A zero-cap registry forces the refusal through production code, with no test-only hook.
        #[cfg(unix)]
        #[tokio::test]
        async fn a_worker_unavailable_refusal_is_typed_on_the_wire() {
            let (_dir, _data, _root, mut runs, _live) =
                fixture_with_live("runs-worker-unavailable-wire");
            runs.workers = std::sync::Arc::new(WorkerRegistry::new(0));
            let runs = std::sync::Arc::new(runs);
            let args = json!({
                "command": "sh",
                "args": ["-c", "true"],
                "wait": false,
            });
            match super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await {
                Err(crate::mcp::ToolError::Declined { kind, message, .. }) => {
                    assert_eq!(
                        kind, "worker_unavailable",
                        "a refused worker is a typed refusal: {message}"
                    );
                    assert!(
                        message.contains("the run was not started: no worker is available; retry the call — no run was started"),
                        "the refusal names the next action: {message}"
                    );
                    assert!(
                        !message.contains("\"state\":\"accepted\""),
                        "the refusal is not an accepted answer: {message}"
                    );
                }
                Err(_) => panic!("a worker refusal must stay a typed Declined refusal"),
                Ok(_) => panic!("no worker was available, but the call was accepted"),
            }
            assert_eq!(
                lock(&runs.workers.slots).reserved,
                0,
                "the refused call released its reservation"
            );
        }

        /// T6: force thread creation to fail at the exact production seam. The injected closure
        /// never runs the worker body, so the child is still ours to kill and reap: the refusal
        /// leaves no process, no live/status entry, no fabricated id and no stray pending row.
        #[cfg(unix)]
        #[test]
        fn a_failed_worker_spawn_is_a_typed_refusal_with_no_side_effects() {
            let (_dir, data, _root, runs, live) = fixture_with_live("runs-worker-spawn-refusal");
            let marker = "SUMMRISE_WORKER_SPAWN_REFUSAL_5D1E";
            let request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), format!("echo {marker}; sleep 5")],
                wait: Some(false),
                timeout_ms: Some(10_000),
                ..ExecRequest::default()
            };
            let started = match runs.accept(request).expect("accept spawns the child") {
                AcceptDecision::Started(started) => started,
                AcceptDecision::Replayed { .. } => panic!("a fresh request was replayed"),
            };
            let id = started.id.clone();
            let pid = started.pid;
            let before = now_ms();
            let outcome = runs.spawn_worker_with(started, |_builder, _body| {
                Err(io::Error::other("forced worker-spawn failure"))
            });
            let after = now_ms();

            match outcome {
                Err(RunsError::WorkerUnavailable) => {}
                Err(other) => panic!("a failed worker spawn needs the typed refusal: {other}"),
                Ok(ExecOutcome::Completed(_)) => {
                    panic!("a failed worker spawn became a fabricated synchronous result")
                }
                Ok(ExecOutcome::Accepted { .. }) => {
                    panic!("a failed worker spawn was accepted without a worker")
                }
                Ok(ExecOutcome::Replayed { .. }) => {
                    panic!("a failed worker spawn was replayed")
                }
            }
            assert_eq!(
                lock(&runs.workers.slots).reserved,
                0,
                "a failed spawn released its reservation"
            );
            assert_eq!(
                RunsError::WorkerUnavailable.to_string(),
                "the run was not started: no worker is available; retry the call — no run was started",
                "the refusal names the next action"
            );
            assert!(!a_process_carrying(marker), "no child survived the refusal");
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&cmdline).contains(marker),
                "the refused child pid {pid} is still present"
            );
            assert!(live.page(&id, 0).is_none(), "no live entry survived");
            assert!(runs.status(&id, 0).is_none(), "no status entry survived");
            assert!(
                lock(&runs.children).is_empty(),
                "no child reservation survived"
            );
            assert!(
                runs.pending.open_ids().is_empty(),
                "the opened row was closed by the refusal"
            );
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(ExitDisposition::WorkerUnavailable),
                "the opened row closes worker_unavailable"
            );
            assert!(
                runs.list(100).expect("the history is readable").is_empty(),
                "a refused run wrote no history row"
            );
            assert!(
                matches!(runs.get(&id), Err(RunsError::UnknownRun)),
                "a refused run has no row that could read back as success"
            );
            assert_ne!(
                runs.pending.disposition_of(&id),
                Some(ExitDisposition::Finished),
                "a refusal never closes finished"
            );
            // The closed disposition table is unchanged: finished is a recorded terminal, and
            // an unconfirmed ending is interrupted. WorkerUnavailable is a third, separate value.
            assert_eq!(
                disposition_of(RunState::Succeeded(0)),
                ExitDisposition::Finished
            );
            assert_eq!(
                disposition_of(RunState::Unknown),
                ExitDisposition::Interrupted
            );

            // One open and exactly one close: no second close, no close for a row that was never
            // opened, no command body, no exit code and no fabricated id in the journal.
            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the refusal closes the row it opened");
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            assert_eq!(lines.len(), 2, "one open and one close, got {lines:?}");
            let close: Value = serde_json::from_str(lines[1]).expect("a JSON close line");
            assert_eq!(close["k"], "close");
            assert_eq!(close["d"], "worker_unavailable");
            assert_eq!(
                close.as_object().expect("an object").len(),
                3,
                "the close carries no exit code, output or request fact: {close}"
            );
            assert!(
                !text.contains(marker),
                "the pending journal never carries a command body"
            );
            for t in before..=after {
                let fabricated = format!("run-{t}-0");
                // The real id shares the accept timestamp; only the other ids in the window
                // must have no close, no live entry and no status.
                if fabricated == id {
                    continue;
                }
                assert!(
                    runs.pending.disposition_of(&fabricated).is_none(),
                    "a fabricated id was closed: {fabricated}"
                );
                assert!(live.page(&fabricated, 0).is_none(), "{fabricated} is live");
                assert!(runs.status(&fabricated, 0).is_none());
            }
        }

        /// T6 (plan witness): the child the worker never owned is stopped and reaped, the pending
        /// row closes `worker_unavailable`, and no `Completed` answer or exit code is invented.
        #[cfg(unix)]
        #[test]
        fn a_worker_creation_failure_stops_the_child_and_refuses() {
            let (_dir, data, _root, runs, _live) =
                fixture_with_live("runs-worker-creation-failure");
            let marker = "SUMMRISE_WORKER_CREATION_FAILURE_8B4C";
            let request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), format!("echo {marker}; sleep 5")],
                wait: Some(false),
                timeout_ms: Some(10_000),
                ..ExecRequest::default()
            };
            let started = match runs.accept(request).expect("accept spawns the child") {
                AcceptDecision::Started(started) => started,
                AcceptDecision::Replayed { .. } => panic!("a fresh request was replayed"),
            };
            let id = started.id.clone();
            let pid = started.pid;
            let outcome = runs.spawn_worker_with(started, |_builder, _body| {
                Err(io::Error::other("forced thread-creation failure"))
            });
            match outcome {
                Err(RunsError::WorkerUnavailable) => {}
                Err(other) => panic!("thread-creation failure must be a typed refusal: {other}"),
                Ok(ExecOutcome::Completed(result)) => panic!(
                    "a failed worker must not answer Completed with exit code {:?}",
                    result.exit_code
                ),
                Ok(_) => panic!("a failed worker must never answer Accepted or Replayed"),
            }
            assert!(!a_process_carrying(marker), "the child was not stopped");
            assert!(
                fs::read(format!("/proc/{pid}/cmdline"))
                    .map(|cmd| !String::from_utf8_lossy(&cmd).contains(marker))
                    .unwrap_or(true),
                "the child pid {pid} was not reaped"
            );
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(ExitDisposition::WorkerUnavailable),
                "the close disposition is worker_unavailable"
            );
            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the row was opened and closed");
            assert!(
                text.contains("worker_unavailable"),
                "the refusal is durable: {text}"
            );
            assert!(
                !text.contains("exit_code") && !text.contains("\"code\""),
                "a refusal never carries an exit code: {text}"
            );
            assert!(
                RunsError::WorkerUnavailable
                    .to_string()
                    .contains("retry the call"),
                "the refusal names a next action"
            );
        }

        /// T5: a worker that ends inside the bounded window is joined, not interrupted. The drain
        /// must not kill a run that was about to finish on its own.
        #[cfg(unix)]
        #[tokio::test]
        async fn a_prompt_worker_finishes_within_the_drain_deadline() {
            let (_dir, data, _root, runs, _live) = fixture_with_live("runs-shutdown-drain-prompt");
            let runs = std::sync::Arc::new(runs);
            let args = json!({
                "command": "sh",
                "args": ["-c", "sleep 0.05"],
                "wait": false,
                "timeout_ms": 60_000,
            });
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(answer["state"], "accepted");
            let id = answer["id"].as_str().expect("an id").to_owned();
            let pid = {
                let children = runs.children.lock().expect("children lock");
                let slot = children.get(&id).expect("the child was registered").clone();
                let guard = slot.lock().expect("child slot lock");
                guard
                    .as_ref()
                    .map(|(pid, _)| *pid)
                    .expect("a live child is stored")
            };

            let started = Instant::now();
            let summary = runs.drain_workers(200);
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(2),
                "the bounded drain hung: {elapsed:?}"
            );
            assert_eq!(summary.interrupted, 0, "a prompt worker was interrupted");
            assert_eq!(
                summary.joined, 1,
                "a prompt worker was joined within the deadline"
            );
            assert!(
                wait_until_dead(pid, Duration::from_secs(3)).await,
                "the prompt child did not end"
            );
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(crate::runs_exit::ExitDisposition::Finished)
            );

            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the pending journal exists");
            let closes: Vec<&str> = text
                .lines()
                .filter(|line| line.contains("\"k\":\"close\""))
                .collect();
            assert_eq!(closes.len(), 1, "exactly one close line, got {closes:?}");
            let close: Value = serde_json::from_str(closes[0]).expect("a JSON close line");
            assert_eq!(close["id"], id);
            assert_eq!(close["d"], "finished");
            assert!(
                close.get("exit_code").is_none(),
                "a close line never carries an exit code"
            );
        }

        /// T5: an accepted worker still live at the deadline loses its group and gets an
        /// `interrupted` close with no exit code. Proofs read the journal directly because the
        /// ledger's own readers deliberately swallow errors.
        #[cfg(unix)]
        #[tokio::test]
        async fn a_shutdown_deadline_kills_the_child_and_closes_the_pending_row() {
            let (_dir, data, _root, runs, _live) =
                fixture_with_live("runs-shutdown-drain-deadline");
            let runs = std::sync::Arc::new(runs);
            let args = json!({
                "command": "sh",
                "args": ["-c", "sleep 30"],
                "wait": false,
                "timeout_ms": 60_000,
            });
            let answer = accepted(
                super::call(&runs, "runs.exec", args.as_object().unwrap().clone()).await,
                "the accepted call returns immediately",
            );
            let answer: Value = serde_json::from_str(&answer).expect("a JSON answer");
            assert_eq!(answer["state"], "accepted");
            let id = answer["id"].as_str().expect("an id").to_owned();
            let pid = {
                let children = runs.children.lock().expect("children lock");
                let slot = children.get(&id).expect("the child was registered").clone();
                let guard = slot.lock().expect("child slot lock");
                guard
                    .as_ref()
                    .map(|(pid, _)| *pid)
                    .expect("a live child is stored")
            };
            let proc = PathBuf::from(format!("/proc/{pid}"));
            assert!(proc.exists(), "the child is live before the shutdown drain");

            let summary = runs.drain_workers(200);
            assert_eq!(summary.joined, 0, "the worker was still live");
            assert_eq!(summary.interrupted, 1, "the live run was interrupted");
            assert!(
                wait_until_dead(pid, Duration::from_secs(5)).await,
                "the child survived the shutdown deadline"
            );
            assert_eq!(
                runs.pending.disposition_of(&id),
                Some(crate::runs_exit::ExitDisposition::Interrupted)
            );

            let text = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the pending journal exists");
            let close_line = text
                .lines()
                .rfind(|line| line.contains("\"k\":\"close\""))
                .expect("a close line");
            let close: Value = serde_json::from_str(close_line).expect("a JSON close line");
            assert_eq!(close["id"], id);
            assert_eq!(close["d"], "interrupted");
            assert!(
                close.get("exit_code").is_none(),
                "an interrupted close never carries an exit code"
            );
            assert!(
                close.get("stdout").is_none(),
                "a close line carries no output"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_history_write_failure_keeps_the_result_and_records_an_event() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, data, _root, runs) = fixture("runs-history-failure");
        let history = data.join(HISTORY_FILE);
        fs::write(&history, "").expect("the history fixture is writable");
        fs::set_permissions(&history, fs::Permissions::from_mode(0o500))
            .expect("the history fixture becomes read-only");

        let result = runs
            .exec(argv("echo", &["still-reported"]))
            .expect("a completed run is not failed by its history");

        assert_eq!(
            result.exit_code,
            Some(0),
            "the command still reports its status"
        );
        assert_eq!(
            result.stdout, "still-reported\n",
            "the output is still returned"
        );
        assert!(!result.history_recorded, "the history write failed");
        assert_eq!(
            fs::read_to_string(&history).expect("the read-only file is readable"),
            "",
            "a refused append leaves no torn row"
        );

        let events = fs::read_to_string(data.join("events.jsonl"))
            .expect("the history failure is recorded in the event log");
        let event: serde_json::Value =
            serde_json::from_str(events.lines().next().expect("one event line"))
                .expect("the event is JSON");
        assert_eq!(event["event"], "runs_history_failed");
        assert_eq!(event["id"], result.id);
        assert!(
            event["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty()),
            "the event carries the io error: {event}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn history_rotates_at_the_cap_and_keeps_the_older_rows_readable() {
        let dir = TempDir::new("runs-rotation");
        let data = dir.join("data");
        let root = dir.join("root");
        fs::create_dir_all(&data).expect("the data directory");
        fs::create_dir_all(&root).expect("the files root");
        let limits = Limits {
            history_lines: 3,
            ..Limits::default()
        };
        let runs = Runs::with_limits(&data, &root, limits);

        let mut ids = Vec::new();
        for index in 0..4 {
            let result = runs
                .exec(argv("echo", &[&index.to_string()]))
                .expect("echo runs");
            ids.push(result.id);
        }

        assert_eq!(
            fs::read_to_string(data.join(HISTORY_FILE))
                .expect("the current file exists")
                .lines()
                .count(),
            1,
            "the fourth row rotated the first three"
        );
        assert_eq!(
            fs::read_to_string(data.join(ROTATED_HISTORY_FILE))
                .expect("the rotated file exists")
                .lines()
                .count(),
            3
        );

        let rows = runs.list(10).expect("the history lists");
        assert_eq!(
            rows.len(),
            4,
            "list reads the current file and then the rotated one"
        );
        assert_eq!(rows[0].id, ids[3]);
        assert_eq!(rows[3].id, ids[0]);
        assert_eq!(
            runs.get(&ids[0])
                .expect("an old row is still gettable")
                .args,
            ["0"],
            "get searches the rotated file too"
        );
    }

    #[cfg(unix)]
    #[test]
    fn list_honours_its_limit_and_refuses_more_than_one_hundred() {
        let (_dir, _data, _root, runs) = fixture("runs-list-limit");
        for index in 0..3 {
            runs.exec(argv("echo", &[&index.to_string()]))
                .expect("echo runs");
        }

        assert_eq!(runs.list(2).expect("two rows").len(), 2);
        assert!(runs.list(0).expect("zero is legal").is_empty());
        assert!(
            matches!(
                runs.list(MAX_LIST_LIMIT + 1),
                Err(RunsError::LimitTooLarge {
                    limit: 101,
                    max: 100
                })
            ),
            "a limit over the cap is refused, not silently clamped"
        );
    }

    #[cfg(unix)]
    #[test]
    fn env_is_passed_to_the_child_and_capped() {
        let (_dir, _data, _root, runs) = fixture("runs-env");

        let mut env = BTreeMap::new();
        env.insert("RUN_MARK".to_owned(), "present".to_owned());
        let result = runs
            .exec(ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), "printf %s \"$RUN_MARK\"".to_owned()],
                env,
                ..ExecRequest::default()
            })
            .expect("the child sees its environment");
        assert_eq!(result.stdout, "present");

        let mut too_many = BTreeMap::new();
        for index in 0..=MAX_ENV_VARS {
            too_many.insert(format!("K{index}"), "v".to_owned());
        }
        let error = runs
            .exec(ExecRequest {
                command: "true".to_owned(),
                env: too_many,
                ..ExecRequest::default()
            })
            .expect_err("a map over the count is refused");
        assert!(
            matches!(
                error,
                RunsError::TooManyEnv {
                    count: 33,
                    max: MAX_ENV_VARS
                }
            ),
            "{error:?}"
        );

        let mut too_large = BTreeMap::new();
        too_large.insert("BIG".to_owned(), "x".repeat(MAX_ENV_VALUE_BYTES + 1));
        let error = runs
            .exec(ExecRequest {
                command: "true".to_owned(),
                env: too_large,
                ..ExecRequest::default()
            })
            .expect_err("a value over the cap is refused");
        assert!(
            matches!(
                error,
                RunsError::EnvValueTooLarge {
                    len: 4097,
                    max: 4096
                }
            ),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_invalid_timeout_or_an_empty_command_is_refused_before_spawning() {
        let (_dir, _data, _root, runs) = fixture("runs-validation");

        for timeout_ms in [0, MAX_TIMEOUT_MS + 1] {
            let error = runs
                .exec(ExecRequest {
                    command: "echo".to_owned(),
                    timeout_ms: Some(timeout_ms),
                    ..ExecRequest::default()
                })
                .expect_err("the timeout is outside the accepted range");
            assert!(
                matches!(
                    error,
                    RunsError::InvalidTimeout {
                        timeout_ms: given,
                        max: MAX_TIMEOUT_MS
                    } if given == timeout_ms
                ),
                "{error:?}"
            );
        }

        assert!(matches!(
            runs.exec(ExecRequest::default()),
            Err(RunsError::EmptyCommand)
        ));

        let error = runs
            .exec(ExecRequest {
                command: "echo hi".to_owned(),
                args: vec!["unexpected".to_owned()],
                shell: true,
                ..ExecRequest::default()
            })
            .expect_err("the shell form and the argv form are not mixed");
        assert!(matches!(error, RunsError::ShellTakesNoArgs), "{error:?}");
    }

    #[cfg(unix)]
    #[test]
    fn shell_true_runs_the_command_through_the_platform_shell() {
        let (_dir, _data, _root, runs) = fixture("runs-shell");

        let result = runs
            .exec(ExecRequest {
                command: "printf shell-through-%s \"$0\"; true".to_owned(),
                shell: true,
                ..ExecRequest::default()
            })
            .expect("the shell runs the line");

        assert_eq!(result.exit_code, Some(0));
        assert_eq!(
            result.stdout, "shell-through-sh",
            "the platform shell parsed the line, so $0 expanded"
        );
    }

    /// Task 5: `runs.status` is the query half of the M2 guarantee. These tests pin the wire shape
    /// and, above all, that the tool is read-only: no spawn, no history row, no second root.
    #[cfg(unix)]
    mod runs_status {
        use super::*;
        use crate::mcp::ToolError;
        use crate::runs_live::{LIVE_MAX_OUTPUT_BYTES, LIVE_MAX_STATUS_PAGE};
        use serde_json::Map;

        /// A fixture whose shared live store the test can perturb through the executor's seam.
        fn fixture_with_live(
            label: &str,
        ) -> (
            crate::test_support::TempDir,
            PathBuf,
            PathBuf,
            Runs,
            std::sync::Arc<crate::runs_live::LiveRuns>,
        ) {
            let dir = crate::test_support::TempDir::new(label);
            let data = dir.join("data");
            let root = dir.join("root");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            fs::create_dir_all(&root).expect("the files root is creatable");
            let live = std::sync::Arc::new(crate::runs_live::LiveRuns::new());
            let runs = Runs::with_live(&data, &root, Limits::default(), live.clone());
            (dir, data, root, runs, live)
        }

        fn args(id: &str, cursor: Option<u64>) -> Map<String, Value> {
            // The tool parses exactly this type; naming it here makes its absence a RED error.
            let _: Option<super::RunsStatusArgs> = None;
            let mut map = Map::new();
            map.insert("id".to_owned(), json!(id));
            if let Some(cursor) = cursor {
                map.insert("cursor".to_owned(), json!(cursor));
            }
            map
        }

        async fn ask(
            runs: &std::sync::Arc<Runs>,
            id: &str,
            cursor: Option<u64>,
        ) -> Result<Value, ToolError> {
            let answer = super::call(runs, "runs.status", args(id, cursor)).await?;
            serde_json::from_str(&answer).map_err(|error| ToolError::Internal(error.to_string()))
        }

        #[tokio::test]
        async fn a_status_page_is_bounded_and_says_when_it_cut() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-status-bounded");
            let ok = runs.exec(argv("true", &[])).expect("true runs");
            let runs = std::sync::Arc::new(runs);

            // Push the retained window past its cap: the first 100 a's are evicted when 64 KiB of
            // b's arrive, so output[0] begins at absolute byte 100.
            live.append_output(&ok.id, &[b'a'; 100]);
            live.append_output(&ok.id, &vec![b'b'; LIVE_MAX_OUTPUT_BYTES]);

            let asked = ask(&runs, &ok.id, Some(0))
                .await
                .unwrap_or_else(|_| panic!("status succeeds"));
            assert_eq!(
                asked["state"], "succeeded",
                "the executor's state is reported"
            );
            assert_eq!(asked["exit_code"], 0);
            assert_eq!(
                asked["pruned"], true,
                "a cursor behind the window is pruned"
            );
            assert_eq!(asked["truncated"], true, "the capture was cut");
            assert_eq!(
                asked["cursor"], 0,
                "cursor echoes the REQUESTED value, never output[0]'s absolute offset"
            );
            assert_eq!(asked["output"], "b".repeat(LIVE_MAX_STATUS_PAGE));
            assert_eq!(
                asked["output"].as_str().expect("text").len(),
                LIVE_MAX_STATUS_PAGE,
                "one page is bounded by LIVE_MAX_STATUS_PAGE"
            );
            assert!(
                asked["next_cursor"].is_null(),
                "one page covers the whole retained window"
            );
            assert_eq!(asked["history_recorded"], true);

            // Resuming at the retained-window base is not pruned and still echoes the request.
            let at_base = ask(&runs, &ok.id, Some(100))
                .await
                .unwrap_or_else(|_| panic!("status succeeds"));
            assert_eq!(at_base["cursor"], 100);
            assert_eq!(at_base["pruned"], false);
            assert_eq!(at_base["output"], asked["output"]);
            assert_ne!(
                asked["cursor"].as_u64().unwrap() + asked["output"].as_str().unwrap().len() as u64,
                at_base["cursor"].as_u64().unwrap(),
                "clients resume via pruned/next_cursor, never cursor + output.len()"
            );

            // A capture that ends mid-codepoint is replaced AT the byte boundary, never claimed as
            // clean text; a whole codepoint stays whole.
            let cut = runs.exec(argv("true", &[])).expect("the second run starts");
            live.append_output(&cut.id, b"x\xf0\x9f"); // incomplete four-byte UTF-8 sequence
            let cut_page = ask(&runs, &cut.id, None)
                .await
                .unwrap_or_else(|_| panic!("status succeeds"));
            assert_eq!(cut_page["output"], "x\u{fffd}");
            assert_eq!(cut_page["cursor"], 0, "an absent cursor defaults to zero");

            let whole = runs.exec(argv("true", &[])).expect("the third run starts");
            live.append_output(&whole.id, "\u{1f600}".as_bytes());
            let whole_page = ask(&runs, &whole.id, None)
                .await
                .unwrap_or_else(|_| panic!("status succeeds"));
            assert_eq!(whole_page["output"], "\u{1f600}");
        }

        #[tokio::test]
        async fn a_status_for_an_unknown_run_is_an_error_with_no_fabricated_exit_code() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-status-unknown");
            let result = runs.exec(argv("true", &[])).expect("true runs");
            live.set_state(&result.id, RunState::Unknown);
            let runs = std::sync::Arc::new(runs);

            match super::call(&runs, "runs.status", args(&result.id, None)).await {
                Err(ToolError::Declined {
                    kind,
                    message,
                    data,
                }) => {
                    assert_eq!(kind, "unknown_result");
                    assert!(message.contains("unknown"), "{message}");
                    assert!(
                        !message.chars().any(|c| c.is_ascii_digit()),
                        "no fabricated exit code may appear in the refusal: {message}"
                    );
                    assert!(data.is_none(), "an error carries no output bytes");
                }
                _ => panic!("an unconfirmed run must be a typed unknown_result refusal"),
            }
            // The refusal did not repair or mutate the live record: it is still honestly unknown.
            let page = runs.status(&result.id, 0).expect("the run stays live");
            assert_eq!(page.state, RunState::Unknown);
        }

        #[tokio::test]
        async fn a_status_for_a_failed_run_is_an_error_with_no_output_bytes() {
            let (_dir, _data, _root, runs, live) = fixture_with_live("runs-status-failed");
            let result = runs
                .exec(argv("sh", &["-c", "printf secret-output; exit 7"]))
                .expect("the shell runs");
            // Captured bytes exist on the live page; the refusal must not carry any of them.
            assert!(live.page(&result.id, 0).expect("live").state == RunState::Failed(7));
            let runs = std::sync::Arc::new(runs);

            match super::call(&runs, "runs.status", args(&result.id, None)).await {
                Err(ToolError::Declined {
                    kind,
                    message,
                    data,
                }) => {
                    assert_eq!(kind, "run_failed");
                    assert!(
                        !message.contains("secret-output"),
                        "the error carries no captured bytes: {message}"
                    );
                    assert!(data.is_none(), "the error carries no output bytes");
                }
                _ => panic!("a failed run must be a typed run_failed refusal"),
            }
        }

        #[tokio::test]
        async fn a_fresh_store_has_no_live_run() {
            let (_dir, data, root, runs, live) = fixture_with_live("runs-status-fresh");
            let runs = std::sync::Arc::new(runs);

            match super::call(&runs, "runs.status", args("run-fresh", None)).await {
                Err(ToolError::Declined {
                    kind,
                    data: payload,
                    ..
                }) => {
                    assert_eq!(kind, "no_such_run");
                    assert!(
                        payload.is_none(),
                        "no output bytes for a run that never existed"
                    );
                }
                _ => panic!("a fresh store must answer no_such_run, not invent a state"),
            }
            assert!(live.page("run-fresh", 0).is_none());
            assert!(
                !data.join(HISTORY_FILE).exists(),
                "no history row was created"
            );
            assert_eq!(root.read_dir().expect("the files root").count(), 0);
        }

        #[tokio::test]
        async fn a_status_for_another_device_is_not_inferred() {
            let (_dir_a, _data_a, _root_a, runs_a, live_a) =
                fixture_with_live("runs-status-device-a");
            let (_dir_b, data_b, _root_b, runs_b, live_b) =
                fixture_with_live("runs-status-device-b");
            let done = runs_a.exec(argv("true", &[])).expect("device A runs");
            assert!(live_a.page(&done.id, 0).is_some(), "A owns the live run");
            let a = std::sync::Arc::new(runs_a);
            let b = std::sync::Arc::new(runs_b);

            match super::call(&b, "runs.status", args(&done.id, None)).await {
                Err(ToolError::Declined { kind, .. }) => assert_eq!(kind, "no_such_run"),
                _ => panic!("a run accepted on another device is never inferred"),
            }
            assert!(live_b.page(&done.id, 0).is_none());
            assert!(
                !data_b.join(HISTORY_FILE).exists(),
                "no history row was copied"
            );
            let own = ask(&a, &done.id, None)
                .await
                .unwrap_or_else(|_| panic!("A sees its own run"));
            assert_eq!(own["state"], "succeeded");
        }

        #[tokio::test]
        async fn a_status_never_starts_a_run() {
            let (_dir, data, root, runs, live) = fixture_with_live("runs-status-readonly");
            let counter = root.join("counter");
            let done = runs
                .exec(argv("sh", &["-c", "printf 'x\\n' >> counter"]))
                .expect("the run starts");
            assert_eq!(
                fs::read_to_string(&counter)
                    .expect("the counter")
                    .lines()
                    .count(),
                1,
                "exactly one process ran"
            );
            let history_lines = || {
                fs::read_to_string(data.join(HISTORY_FILE))
                    .unwrap_or_default()
                    .lines()
                    .count()
            };
            let before = history_lines();
            assert_eq!(before, 1, "the completed run wrote one durable row");
            let runs = std::sync::Arc::new(runs);

            for cursor in [None, Some(0), Some(9_999)] {
                let answer = ask(&runs, &done.id, cursor)
                    .await
                    .unwrap_or_else(|_| panic!("status succeeds"));
                assert_eq!(answer["state"], "succeeded");
            }
            for _ in 0..3 {
                assert!(
                    super::call(&runs, "runs.status", args("run-never-started", None))
                        .await
                        .is_err(),
                    "an absent id stays an error on every ask"
                );
            }
            assert_eq!(
                history_lines(),
                before,
                "a status call added no history row"
            );
            assert_eq!(
                fs::read_to_string(&counter)
                    .expect("the counter")
                    .lines()
                    .count(),
                1,
                "a status call spawned no process"
            );
            assert!(
                live.page("run-never-started", 0).is_none(),
                "a status call created no live run"
            );
        }

        /// The MCP call boundary is `call` itself (the router dispatches to it). This pins the
        /// whole answer shape after a real wire-driven `runs.exec`, including the cursor echo.
        #[tokio::test]
        async fn a_status_wire_answer_reports_the_executors_state_and_no_extra_row() {
            let (_dir, data, _root, runs) = fixture("runs-status-wire");
            let runs = std::sync::Arc::new(runs);
            let executed = super::call(
                &runs,
                "runs.exec",
                json!({ "command": "echo", "args": ["hello"] })
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .await
            .unwrap_or_else(|_| panic!("the run starts"));
            let executed: Value = serde_json::from_str(&executed).expect("exec is JSON");
            let id = executed["id"]
                .as_str()
                .expect("the run has an id")
                .to_owned();
            let history_lines = || {
                fs::read_to_string(data.join(HISTORY_FILE))
                    .unwrap_or_default()
                    .lines()
                    .count()
            };
            let before = history_lines();

            let answer = ask(&runs, &id, Some(2))
                .await
                .unwrap_or_else(|_| panic!("status succeeds"));
            assert_eq!(answer["id"], id);
            assert_eq!(answer["state"], "succeeded");
            assert_eq!(answer["exit_code"], 0);
            assert_eq!(
                answer["output"], "llo\n",
                "the page begins at the requested byte offset"
            );
            assert_eq!(
                answer["cursor"], 2,
                "the requested cursor is echoed, even at a nonzero value"
            );
            assert!(answer["next_cursor"].is_null());
            assert_eq!(answer["pruned"], false);
            assert_eq!(answer["truncated"], false);
            assert_eq!(answer["history_recorded"], true);
            assert_eq!(
                history_lines(),
                before,
                "a status call wrote no history row"
            );
        }

        /// The supervised restart's pre-exit seam: an accepted `wait: false` run is closed honestly
        /// and never acquires a fabricated history row, exit code or success verdict.
        #[test]
        fn restart_disposition_close_seam_interrupts_open_runs_without_a_history_row() {
            let dir = TempDir::new("restart-close-seam");
            let data = dir.join("data");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            let runs = Runs::with_limits(&data, dir.as_ref(), Limits::default());
            let id = "run-7-7";
            runs.pending
                .open(&PendingFact {
                    id: id.to_owned(),
                    started_at_ms: 1_000,
                    request_digest: "ab".repeat(32),
                })
                .expect("the accepted run opens a pending row");
            assert_eq!(runs.pending.open_ids(), vec![id.to_owned()]);

            assert_eq!(runs.close_open_pending(), 1, "one open row is closed");
            assert!(runs.pending.open_ids().is_empty(), "no run is left open");

            let pending = fs::read_to_string(data.join(crate::runs_pending::PENDING_FILE))
                .expect("the pending journal is written");
            let close: serde_json::Value =
                serde_json::from_str(pending.lines().last().expect("a close line"))
                    .expect("the close is JSON");
            assert_eq!(close["k"], "close");
            assert_eq!(close["d"], "interrupted");
            assert!(close.get("exit_code").is_none(), "no exit code is invented");
            assert!(
                !data.join(HISTORY_FILE).exists(),
                "no runs.jsonl row is fabricated"
            );
            assert!(
                matches!(runs.get(id), Err(RunsError::UnknownRun)),
                "readback stays unknown, never success"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::runs`.
// ---------------------------------------------------------------------------------------------

use serde_json::{json, Map, Value};

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::runs::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the run history.
pub async fn call(
    runs: &Arc<Runs>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    match tool {
        "runs.exec" => {
            let arguments: RunsExecArgs = parse(arguments, tool)?;
            // The run is a blocking wait for a child process; it belongs on the blocking pool, not
            // on a reactor worker that other MCP calls share.
            let runs = Arc::clone(runs);
            let request = ExecRequest {
                command: arguments.command,
                args: arguments.args,
                cwd: arguments.cwd,
                timeout_ms: arguments.timeout_ms,
                env: arguments.env,
                shell: arguments.shell,
                idempotency_key: arguments.idempotency_key,
                wait: arguments.wait,
            };
            let outcome = tokio::task::spawn_blocking(move || runs.exec_with_key(request))
                .await
                .map_err(|error| {
                    ToolError::Internal(format!("{tool}: the run task failed: {error}"))
                })?
                .map_err(|error| match error {
                    // Both idempotency refusals are typed so a client can tell a lost-response
                    // retry from a genuine key misuse without parsing the sentence. They happen
                    // before the spawn, so neither leaves a run behind.
                    RunsError::IdempotencyConflict => ToolError::Declined {
                        kind: "idempotency_conflict",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    RunsError::InvalidIdempotencyKey => ToolError::Declined {
                        kind: "invalid_idempotency_key",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    // A private-ledger failure is its own closed refusal kind: it happened before
                    // any spawn, so there is no id to read back and retrying is unambiguous.
                    RunsError::DedupeUnavailable => ToolError::Declined {
                        kind: "dedupe_unavailable",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    // A run that could not get a worker is its own closed refusal kind: a client
                    // can retry it without parsing the sentence, and no id exists to read back.
                    RunsError::WorkerUnavailable => ToolError::Declined {
                        kind: "worker_unavailable",
                        message: format!("{tool}: {error}"),
                        data: None,
                    },
                    other => ToolError::Declined {
                        kind: "run_not_started",
                        message: format!("{tool}: {other}"),
                        data: None,
                    },
                })?;
            match outcome {
                ExecOutcome::Completed(result) => {
                    // **A RUN THAT DID NOT EXIT ZERO IS A FAILURE, EVEN WHEN THE TOOL RETURNED A
                    // VALUE.** The run happened (its history row is written), but the call's
                    // outcome is the process's, and the "failed" word the console draws comes
                    // from here.
                    if result.exit_code != Some(0) {
                        return Err(ToolError::ExecutedFailure {
                            message: format!("{tool}: {}", run_failure_sentence(&result)),
                            data: json!(result),
                        });
                    }
                    Ok(json!(result).to_string())
                }
                // An accepted run names the one run the executor just spawned. It carries no exit
                // code, duration or output of its own: the blocking worker has not observed them
                // yet, and inventing them would turn a live run into a fabricated result.
                ExecOutcome::Accepted { id } => Ok(json!({
                    "id": id,
                    "state": "accepted",
                    "accepted": true,
                })
                .to_string()),
                // A replay names the one run the executor already accepted. It carries no exit
                // code, duration or output of its own: none of those was observed by this call.
                ExecOutcome::Replayed { id, state } => Ok(json!({
                    "id": id,
                    "state": state.as_str(),
                    "replayed": true,
                })
                .to_string()),
            }
        }
        "runs.list" => {
            let arguments: RunsListArgs = parse(arguments, tool)?;
            let rows = runs
                .list(arguments.limit.unwrap_or(DEFAULT_LIST_LIMIT))
                .map_err(|error| refused(tool, error))?;
            Ok(json!(rows).to_string())
        }
        "runs.get" => {
            let arguments: RunsIdArgs = parse(arguments, tool)?;
            let row = runs
                .get(&arguments.id)
                .map_err(|error| refused(tool, error))?;
            Ok(json!(row).to_string())
        }
        "runs.status" => {
            let arguments: RunsStatusArgs = parse(arguments, tool)?;
            let requested_cursor = arguments.cursor.unwrap_or(0);
            let Some(page) = runs.status(&arguments.id, requested_cursor) else {
                // No live record: a device restart or another device is NOT a terminal outcome.
                return Err(ToolError::Declined {
                    kind: "no_such_run",
                    message: format!("{tool}: no run has that id"),
                    data: None,
                });
            };
            // Both refusals carry no output bytes and no exit code. `failed` is already a durable
            // outcome that `runs.get` reports; `unknown` must never be dressed up as success.
            match page.state {
                RunState::Failed(_) => {
                    return Err(ToolError::Declined {
                        kind: "run_failed",
                        message: format!("{tool}: the run failed"),
                        data: None,
                    });
                }
                RunState::Unknown => {
                    return Err(ToolError::Declined {
                        kind: "unknown_result",
                        message: format!("{tool}: the run's result is unknown"),
                        data: None,
                    });
                }
                _ => {}
            }
            let exit_code = match page.state {
                // Only an executor-confirmed code is a number. Timed-out, signalled, accepted and
                // running runs have no exit code to report, so the wire value is null.
                RunState::Succeeded(code) => json!(code),
                _ => Value::Null,
            };
            // Read-only provenance: this is a lookup of the device's OWN durable row, not a write,
            // a second root or an inference from a live state that has not been persisted.
            let history_recorded = runs.get(&arguments.id).is_ok();

            // CURSOR ECHO RULING (from the T1/T3 reviews): `page.cursor` is the REQUESTED cursor,
            // not the absolute offset of `output[0]`. On a pruned page the returned bytes begin at
            // the retained window's private base, so a client must resume and label them via
            // `pruned` + `next_cursor`; it must never compute `cursor + output.len()` as an absolute
            // position. Echoing the request verbatim and carrying the honest flags is the only
            // mapping that cannot turn lost bytes into a false empty/successful page.
            Ok(json!({
                "id": arguments.id,
                "state": page.state.as_str(),
                "exit_code": exit_code,
                "output": utf8_at_byte_boundary(&page.output),
                "cursor": requested_cursor,
                "next_cursor": page.next_cursor,
                "truncated": page.truncated,
                "pruned": page.pruned,
                "history_recorded": history_recorded,
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the runs capability does not declare this tool"
        ))),
    }
}

fn run_failure_sentence(run: &ExecResult) -> String {
    if run.timed_out {
        return format!("run {} timed out after {} ms", run.id, run.duration_ms);
    }
    match run.exit_code {
        Some(code) => format!("run {} exited {code} in {} ms", run.id, run.duration_ms),
        None => format!("run {} ended without an exit code", run.id),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// Render bounded capture bytes as text WITHOUT claiming they were clean UTF-8. A capture (or a
/// status page) can end in the middle of a multi-byte code point: that is a BYTE-BOUNDARY cut, and
/// the incomplete tail becomes exactly one U+FFFD at the boundary where the last valid UTF-8 unit
/// ends. Valid prefixes stay verbatim and every invalid sequence is replaced, so the wire value is
/// always valid UTF-8 while never pretending the original bytes decoded cleanly. `truncated` and
/// `pruned` remain the honest signals that bytes were cut.
fn utf8_at_byte_boundary(bytes: &[u8]) -> String {
    let mut rendered = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                rendered.push_str(valid);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                rendered.push_str(
                    std::str::from_utf8(&rest[..valid]).expect("valid_up_to is a UTF-8 boundary"),
                );
                rendered.push('\u{fffd}');
                let invalid = error.error_len().unwrap_or(rest.len() - valid);
                rest = &rest[valid + invalid..];
            }
        }
    }
    rendered
}

/// The arguments `runs.exec` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunsExecArgs {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    shell: bool,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    wait: Option<bool>,
}

/// The arguments `runs.list` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunsListArgs {
    limit: Option<usize>,
}

/// The arguments `runs.get` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunsIdArgs {
    id: String,
}

/// The arguments `runs.status` takes. The cursor is the requested absolute byte offset; a value
/// behind the retained window is reported as `pruned`, never as an empty or successful page.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunsStatusArgs {
    id: String,
    #[serde(default)]
    cursor: Option<u64>,
}
