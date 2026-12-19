//! The terminal capability (design §4.5): local pseudo-terminals, remote SSH shells and serial
//! lines.
//!
//! One [`PtyRegistry`] per device, one session per `create`. A PTY session owns a portable-pty
//! master, its writer half, the child and a reader thread; an SSH session owns a russh connection,
//! its channel and a reader task (see [`ssh`]); a serial session owns an open port, its writer half
//! and a reader thread. Every reader drains into the same bounded ring buffer, so a line that writes
//! faster than its client reads fills the ring rather than the transport: the device never stops
//! reading, and the far end never blocks on output.
//!
//! `read` takes a **cursor** — the absolute number of bytes the session has produced — and returns
//! the bytes after it and the new cursor. The cursor is the client's resume token: a second call
//! with the returned cursor returns exactly what arrived in between. The ring keeps the newest
//! [`BUFFER_BYTES`]; a cursor older than that window is a typed refusal, because bytes that were
//! dropped cannot be invented. A read may name a byte `limit`: it then copies at most that many
//! retained bytes, oldest first, and the answered cursor advances by the bytes copied, so a
//! catch-up can be paged without changing what a cursor means. Reading never waits for the feed:
//! the registry lock is released before the ring lock, so a flooding line cannot hold up the
//! device's other terminal calls.
//!
//! The caps are the capability's, not a client convention: at most [`MAX_SESSIONS`] live sessions,
//! [`BUFFER_BYTES`] retained per session, [`MAX_INPUT_BYTES`] per write, and a session that no client
//! has read, written or resized for [`IDLE_TIMEOUT_MS`] is closed by the sweeper. A closed session —
//! explicitly, by the sweeper, or by the registry being dropped — has its child killed; its id is
//! never reused, and every later operation on it is [`PtyError::UnknownSession`].
//!
//! The state document is the device's, and this capability is part of the device, so `create` and
//! `close` update `state.sessions` themselves. They do it while holding the same lock the audit log
//! uses: the session table and the side-effect record then have one writer, and two creates cannot
//! lose one another's row to a read-modify-write of `state.json`.
//!
//! A session is unsandboxed by design — a PTY's shell runs as the device's user (SYSTEM for the
//! service) — which is why `terminal.create` and `terminal.write` are destructive tools.
//!
//! A serial session is not a child process. There is no process group to signal and no exit to
//! wait for: `close` closes the handle, and the reader stops on the same output flag a PTY's reader
//! does. It also has no timeout of its own — the idle sweeper and an explicit `close` are what end
//! it; the registry's write bound still applies to one blocking write, because that is the shared
//! path, not a serial-specific limit. A serial line has no rows or columns to reshape: `resize`
//! succeeds as a no-op, so a client that resizes every session uniformly does not have to know
//! which kinds have a window.
//!
//! A port belongs to one live session. The registry claims the path before opening it, so a second
//! create on a held port is [`PtyError::PortBusy`] naming the holder instead of a second writer
//! interleaving bytes with the first; the claim follows the session and is released by `close`, the
//! sweeper, or a create that fails before a session is published.
//!
//! A session's kind is part of its type: [`Kind`] has one variant per backend this build can run,
//! and [`Backend`] carries the backend-specific half. `write`, `read` and `close` are shared by
//! every kind; only `resize` and the create path know what a kind is. Adding a kind therefore means
//! a new enum variant and a new create arm, not a new write/read/close path.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use nix::sys::signal::{kill, killpg, Signal};
#[cfg(unix)]
use nix::unistd::Pid;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serialport::{DataBits, Parity as SerialParity, SerialPort, StopBits};
use summrise_core::{
    may_operate_session, may_write_goal, Goal, GoalError, Holder, HolderKind, SessionKind,
    SessionRef, SessionRow, SessionState, TxnId,
};

use crate::capabilities::ssh;
use crate::mcp::{record_owner_abort, Audit};
use crate::store::Store;
use crate::txns::TxnRegistry;

mod serial;

use serial::*;

/// How many sessions one device may have live at once.
pub const MAX_SESSIONS: usize = 16;

/// How many output bytes one session retains for its client.
pub const BUFFER_BYTES: usize = 1024 * 1024;

/// The largest input one `terminal.write` call may carry.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// How long one `write` may wait before the tool returns a timeout.
///
/// A shell that stops reading its input (a paused child, a full line-discipline queue) makes the
/// write block on the master descriptor. The write runs on a blocking thread and the caller waits
/// with this bound, so one wedged session cannot hold an async worker, let alone the server.
pub const WRITE_TIMEOUT_MS: u64 = 5_000;

/// The slice size one writer task hands to the PTY.
///
/// A single `write_all` of a megabyte can only stop when the whole payload is in the queue. Chunks
/// let the task check its deadline between writes, and they keep one call from asking the kernel to
/// accept more than a terminal's queue can hold at once.
const WRITE_CHUNK_BYTES: usize = 1024;

/// The declaration's caps: the schema, the guide and this implementation read the same numbers.
pub use summrise_core::capabilities::terminal::{
    DEFAULT_BAUD, DEFAULT_COLS, DEFAULT_DATA_BITS, DEFAULT_ROWS, DEFAULT_SCREEN_LINES,
    DEFAULT_STOP_BITS, MAX_DIMENSION, MAX_SCREEN_LINES,
};

/// How long a session may go without a read, write or resize before the sweeper closes it.
pub const IDLE_TIMEOUT_MS: u64 = 30 * 60 * 1000;

/// How often the sweeper looks for idle sessions.
pub const SWEEP_INTERVAL_MS: u64 = 60 * 1000;

/// The reader's chunk size; one PTY read never asks for more than this.
const READ_CHUNK_BYTES: usize = 8192;

/// How long the reader waits after a `WouldBlock` (the patched ConPTY reader's no-data answer).
const WOULD_BLOCK_POLL_MS: u64 = 10;

/// How long the reader keeps looking for a child's exit status once its pty reaches EOF. EOF can
/// arrive a moment before the child is reapable; one poll at that instant loses the code for ever.
const EXIT_STATUS_GRACE_MS: u64 = 250;

/// The interval between those polls; the same cadence as the ConPTY no-data poll.
const EXIT_STATUS_POLL_MS: u64 = WOULD_BLOCK_POLL_MS;

/// The device's clock, in Unix milliseconds, as a value a test can replace.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Why a terminal lifecycle cleanup ends a session transaction.
pub(crate) const TERMINAL_CLOSE_REASON: &str = "the terminal session closed";

struct TxnCleanup {
    txns: Arc<TxnRegistry>,
    audit: Arc<Audit>,
}

#[cfg(all(test, unix))]
mod tests;

/// The ConPTY path, executed where it exists: a Windows host starts a real console through the
/// registry the device serves.
///
/// The Unix module above starts `/bin/sh`; this one starts `cmd.exe`, the shell whose availability
/// on a Windows runner is certain. Every wait has a deadline and panics with the output it has, so a
/// console that never answers fails the job instead of holding it.
#[cfg(all(test, windows))]
mod windows_tests;

/// The sentences an operator reads when a serial port will not open.
///
/// The access refusal is the incident's: `chrome-headless-shell` held `COM4` and the console said
/// only "Access is denied", naming neither the likely holder nor an action. These tests fix the
/// words, and keep the busy and missing-port sentences their own.
#[cfg(test)]
mod serial_refusals;

mod tools;

#[cfg(test)]
pub use tools::call;
pub(crate) use tools::call_traced;
#[cfg(test)]
pub use tools::names;
pub use tools::owns;
pub(crate) use tools::validate_arguments;
pub(crate) use tools::{goal_json, holder_json};

mod types;

pub(crate) use types::EndFacts;
pub use types::{
    CreateTarget, Kind, Limits, Parity, PtyError, ReadAnswer, SerialTarget, SessionId, SessionInfo,
    SshTarget,
};

mod output;

use output::*;

mod session;

use session::*;

mod registry_io;

mod registry_spawn;

mod registry_lifecycle;

mod registry_core;

pub use registry_core::PtyRegistry;

mod process;

use process::*;

mod shell;

pub use shell::*;
