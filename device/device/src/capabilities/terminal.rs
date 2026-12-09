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
    may_write_goal, Goal, GoalError, Holder, HolderKind, SessionKind, SessionRef, SessionRow,
    SessionState, TxnId,
};

use crate::capabilities::ssh;
use crate::mcp::{record_owner_abort, Audit};
use crate::store::Store;
use crate::txns::TxnRegistry;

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

/// How long one serial read may wait for bytes.
///
/// The reader uses it as a poll interval so a close is noticed promptly; `serialport` applies the
/// same timeout to one write, so no single syscall can park a blocking task indefinitely.
const SERIAL_READ_TIMEOUT: Duration = Duration::from_millis(50);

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

/// The limits a registry enforces; they are data so a test does not have to spawn 16 shells to prove
/// the cap, and so a reader can see every cap in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most live sessions.
    pub max_sessions: usize,
    /// The output bytes retained per session.
    pub buffer_bytes: usize,
    /// The input bytes one write may carry.
    pub max_input_bytes: usize,
    /// How long one write may wait before it is refused. The blocking thread keeps its gate until it
    /// returns, so a second write to the same session fails fast instead of piling up behind it.
    pub write_timeout_ms: u64,
    /// How long a session may be idle.
    pub idle_timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_sessions: MAX_SESSIONS,
            buffer_bytes: BUFFER_BYTES,
            max_input_bytes: MAX_INPUT_BYTES,
            write_timeout_ms: WRITE_TIMEOUT_MS,
            idle_timeout_ms: IDLE_TIMEOUT_MS,
        }
    }
}

/// A session's id: minted by the registry, stable for the session's life, never reused.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId {
    /// The wire spelling, `session-<number>`.
    text: String,
    /// The number, kept beside the text so ordering does not re-parse it.
    number: u64,
}

impl SessionId {
    /// Mint the id for `number`. Numbering starts at 1 and only ever increases.
    fn mint(number: u64) -> SessionId {
        SessionId {
            text: format!("session-{number}"),
            number,
        }
    }

    /// Parse an id a client sent back. A well-formed but unknown id is not a parse error — it is
    /// [`PtyError::UnknownSession`] from the operation — so this only checks the wire spelling.
    pub fn parse(text: &str) -> Option<SessionId> {
        let digits = text.strip_prefix("session-")?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(SessionId {
            text: text.to_owned(),
            number: digits.parse().ok()?,
        })
    }

    /// The wire spelling.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The creation number, used only to order a list deterministically.
    fn number(&self) -> u64 {
        self.number
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// What one live session is attached to.
///
/// This is the registry's own enum, not a free-form string: a session's kind is part of its type,
/// so `list` and the state row cannot disagree about it. A new kind is a new variant here, a new
/// [`Backend`] arm, and a new arm in `create`; the shared write/read/resize/close paths do not
/// change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A pseudo-terminal on this machine.
    Pty,
    /// A remote shell over SSH.
    Ssh,
    /// A serial port named by the caller.
    Serial,
}

impl Kind {
    /// Every kind this build can create, in the order a refusal names them.
    const SUPPORTED: &'static [Kind] = &[Kind::Pty, Kind::Ssh, Kind::Serial];

    /// The wire spelling, which is also the state document's kind spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Pty => "pty",
            Kind::Ssh => "ssh",
            Kind::Serial => "serial",
        }
    }

    /// Parse the `kind` a client sent, refusing one this build cannot create.
    ///
    /// The refusal is typed and names what is supported: asking for `telnet` is not a schema
    /// error, it is a kind this device does not run.
    pub fn parse(text: &str) -> Result<Kind, PtyError> {
        match text {
            "pty" => Ok(Kind::Pty),
            "ssh" => Ok(Kind::Ssh),
            "serial" => Ok(Kind::Serial),
            other => Err(PtyError::UnsupportedKind {
                kind: other.to_owned(),
                supported: Kind::SUPPORTED
                    .iter()
                    .map(|kind| kind.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            }),
        }
    }
}

impl From<Kind> for SessionKind {
    fn from(kind: Kind) -> SessionKind {
        match kind {
            Kind::Pty => SessionKind::Pty,
            Kind::Ssh => SessionKind::Ssh,
            Kind::Serial => SessionKind::Serial,
        }
    }
}

/// What one `create` attaches to.
///
/// The kind is not a separate argument: a target knows its own kind, so a caller cannot ask for a
/// pseudo-terminal and hand it an SSH host.
#[derive(Clone, Copy, Debug)]
pub enum CreateTarget<'a> {
    /// A local shell on a new pseudo-terminal; `None` runs the platform default.
    Pty {
        /// The program to run, or `None` for [`default_shell`].
        shell: Option<&'a str>,
    },
    /// A remote shell over SSH.
    Ssh(SshTarget<'a>),
    /// A serial port the caller named; the capability never enumerates or guesses one.
    Serial(SerialTarget<'a>),
}

/// A serial line: the OS port path and the framing this build will apply to it.
///
/// The path is the caller's. On Windows that is a `COM3`-style name; on Unix any tty path the
/// operator passes, conventionally `/dev/ttyUSB0`. This capability has no port list and never
/// substitutes one: an absent or unknown path is the refusal, not a reason to probe for devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialTarget<'a> {
    /// The OS port path, e.g. `COM3` or `/dev/ttyUSB0`.
    pub port: &'a str,
    /// Bits per second. The port rejects a rate it cannot produce; this build does not fall back.
    pub baud: u32,
    /// The parity mode.
    pub parity: Parity,
    /// Data bits per character; `5`, `6`, `7` or `8`.
    pub data_bits: u8,
    /// Stop bits per character; `1` or `2`.
    pub stop_bits: u8,
}

impl<'a> SerialTarget<'a> {
    /// The conventional console default: 115200 baud, 8 data bits, no parity, 1 stop bit.
    pub fn new(port: &'a str) -> SerialTarget<'a> {
        SerialTarget {
            port,
            baud: DEFAULT_BAUD,
            parity: Parity::None,
            data_bits: DEFAULT_DATA_BITS,
            stop_bits: DEFAULT_STOP_BITS,
        }
    }
}

/// The parity of a serial line. The wire spells it in lower case; parsing is case-insensitive
/// because the old agent accepted either and refusing `Even` would only be a spelling test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Parity {
    /// No parity bit.
    #[default]
    None,
    /// The parity bit makes the number of one bits odd.
    Odd,
    /// The parity bit makes the number of one bits even.
    Even,
}

impl Parity {
    /// Parse the `parity` a client sent, refusing an unrecognized mode instead of defaulting to
    /// none: a typo must not open the port with a wire format that corrupts every frame.
    pub fn parse(text: &str) -> Result<Parity, PtyError> {
        if text.eq_ignore_ascii_case("none") {
            Ok(Parity::None)
        } else if text.eq_ignore_ascii_case("odd") {
            Ok(Parity::Odd)
        } else if text.eq_ignore_ascii_case("even") {
            Ok(Parity::Even)
        } else {
            Err(PtyError::SerialConfig {
                field: "parity",
                value: text.to_owned(),
                accepted: "none, odd or even",
            })
        }
    }

    /// The serialport spelling this build applies.
    fn backend(self) -> SerialParity {
        match self {
            Parity::None => SerialParity::None,
            Parity::Odd => SerialParity::Odd,
            Parity::Even => SerialParity::Even,
        }
    }
}

/// The SSH half of a create.
#[derive(Clone, Copy, Debug)]
pub struct SshTarget<'a> {
    /// The server's name or address.
    pub host: &'a str,
    /// The server's port.
    pub port: u16,
    /// The user the shell runs as.
    pub user: &'a str,
    /// The credentials; `Debug` is redacted by [`ssh::Auth`].
    pub auth: &'a ssh::Auth,
    /// The caller's explicit SHA-256 fingerprint, or `None` for trust on first use.
    pub host_key: Option<&'a str>,
}

impl CreateTarget<'_> {
    /// The kind this target creates.
    pub fn kind(&self) -> Kind {
        match self {
            CreateTarget::Pty { .. } => Kind::Pty,
            CreateTarget::Ssh(_) => Kind::Ssh,
            CreateTarget::Serial(_) => Kind::Serial,
        }
    }

    /// The label `list` reports as the session's shell: the program, `user@host:port`, or the port
    /// path a serial line is attached to.
    pub fn label(&self) -> String {
        match self {
            CreateTarget::Pty { shell } => resolve_shell(*shell),
            CreateTarget::Ssh(target) => {
                format!("{}@{}:{}", target.user, target.host, target.port)
            }
            CreateTarget::Serial(target) => target.port.to_owned(),
        }
    }
}

/// One live session, as `list` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    /// The session's id.
    pub id: SessionId,
    /// What the session is attached to.
    pub kind: Kind,
    /// When the session was created, on the device's clock.
    pub started_at_ms: u64,
    /// The door that opened the session: attribution, never authority.
    pub holder: Holder,
    /// The sentence the session is for, when one was declared.
    pub goal: Option<Goal>,
    /// The program running in it, `user@host:port` for a remote shell, or the port path for a
    /// serial line.
    pub shell: String,
    /// The terminal's row count.
    pub rows: u16,
    /// The terminal's column count.
    pub cols: u16,
    /// How many bytes the session has produced; a read from this cursor returns only new output.
    pub cursor: u64,
    /// Whether the far end is still producing and the session has not been closed.
    pub alive: bool,
    /// The child's process id for a PTY; `None` for an SSH or serial session, which has no child.
    pub pid: Option<u32>,
}

/// The exit facts of a reaped child, kept together because they describe one event.
///
/// A child either exits with a code or is killed by a signal; a serial or SSH session has no child
/// and keeps the default, both `None`. The MCP answer flattens the two fields to its wire keys.
#[derive(Clone, Debug, Default)]
pub(crate) struct EndFacts {
    /// The child's exit code, when it exited with one.
    pub(crate) exit_code: Option<i32>,
    /// The signal that ended the child, in the platform's spelling, when it was killed by one.
    pub(crate) signal: Option<String>,
}

/// The answer to one read: the bytes after the cursor, the new cursor, and what is known about the
/// session's end.
///
/// `alive` is false once the reader saw the output end or the child's status. The end facts are the
/// child's own: a serial or SSH session has no child, so both stay `None`, and a still-running child
/// has neither yet.
#[derive(Debug)]
pub struct ReadAnswer {
    /// The retained output after the caller's cursor.
    pub data: Vec<u8>,
    /// The absolute stream position after this answer; the next call's cursor.
    pub cursor: u64,
    /// Whether the session is still producing. False once the reader saw the output end.
    pub alive: bool,
    /// The child's exit code and signal, once the reader reaped it.
    pub(crate) end: EndFacts,
}

/// Why a terminal operation was refused or failed.
///
/// The variants are typed rather than stringly: the MCP surface renders them, and a test names the
/// rule it is proving.
#[derive(Debug)]
pub enum PtyError {
    /// The device already holds [`Limits::max_sessions`] live sessions.
    TooManySessions {
        /// The cap.
        max: usize,
    },
    /// The id is not a live session: it never existed or it has been closed.
    UnknownSession {
        /// The id the caller sent.
        id: String,
    },
    /// The requested kind is a session kind, but this build cannot create it yet.
    UnsupportedKind {
        /// The kind the caller asked for.
        kind: String,
        /// The kinds this build can create.
        supported: String,
    },
    /// The cursor is older than the newest [`Limits::buffer_bytes`] the ring kept.
    CursorTooOld {
        /// The caller's cursor.
        cursor: u64,
        /// The oldest cursor the ring can still serve.
        earliest: u64,
    },
    /// The cursor is past the session's stream; a resume token cannot be ahead of the output.
    CursorAhead {
        /// The caller's cursor.
        cursor: u64,
        /// The session's current end.
        total: u64,
    },
    /// A row or column count is outside `1..=MAX_DIMENSION`.
    InvalidSize {
        /// The requested rows.
        rows: u16,
        /// The requested columns.
        cols: u16,
        /// The largest accepted dimension.
        max: u16,
    },
    /// One write carried more than [`Limits::max_input_bytes`].
    InputTooLarge {
        /// The payload's size.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// A write did not finish within [`Limits::write_timeout_ms`]; the shell is not reading its input.
    ///
    /// The blocking task may still be parked on the writer; while it is, [`PtyError::WriteBusy`] is
    /// what a concurrent write gets.
    WriteTimeout {
        /// The session the write was for.
        id: String,
        /// The bound that elapsed.
        timeout_ms: u64,
    },
    /// A previous write to this session is still blocked, so this one was not attempted.
    WriteBusy {
        /// The session the write was for.
        id: String,
    },
    /// portable-pty refused an operation (open, spawn, resize, reader clone).
    Backend(String),
    /// The SSH backend refused the connection or an operation on it.
    Ssh(ssh::SshError),
    /// A serial port could not be opened or configured. `message` is the backend's report, which on
    /// Unix and Windows carries the OS error; it is never replaced with a guess about the cause.
    Serial {
        /// The port path the caller named.
        port: String,
        /// The OS/backend report, including a refused baud or framing ioctl.
        message: String,
    },
    /// The operating system refused the open with an access error, which means another process
    /// holds the port and this build cannot know which one.
    ///
    /// The platform reports "access denied", not a holder, so the rendered sentence names the likely
    /// holder (this machine's own headless browser, the one capability whose pages open Web Serial
    /// ports) and the two actions that release it. `message` is kept as the evidence.
    SerialAccess {
        /// The port path the caller named.
        port: String,
        /// The OS report that was actually measured.
        message: String,
    },
    /// Another live session already holds the serial port this create named.
    PortBusy {
        /// The port path the caller named.
        port: String,
        /// The live session that holds it.
        holder: String,
    },
    /// A serial framing value this build does not accept. Refusing is the point: defaulting a typo
    /// to 8N1 would open the port with the wrong wire format and corrupt every frame.
    SerialConfig {
        /// The field, e.g. `baud` or `parity`.
        field: &'static str,
        /// The value the caller gave, as given.
        value: String,
        /// What this build accepts.
        accepted: &'static str,
    },
    /// The operation has no meaning for this session's kind. No current kind uses it — a serial
    /// resize is a successful no-op — but it remains the typed answer for a future kind that
    /// genuinely cannot perform an operation, instead of a stringly refusal.
    #[allow(dead_code)]
    UnsupportedOperation {
        /// The session's kind.
        kind: Kind,
        /// The operation that was refused.
        operation: &'static str,
    },
    /// The caller may not write this session's goal: only the holder that created it or an Owner
    /// door (`install`, `panel`) may. The goal is a claim, and its author is the caller.
    NotGoalWriter {
        /// The session whose goal was not written.
        id: String,
    },
    /// The text is not one goal: empty, longer than [`summrise_core::GOAL_MAX_CHARS`], or more than
    /// one line.
    Goal(GoalError),
    /// The session could not be recorded in or removed from the state document.
    State(String),
    /// Writing to the session's input failed.
    Io(io::Error),
}

impl fmt::Display for PtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PtyError::TooManySessions { max } => {
                write!(
                    f,
                    "the device already holds {max} live sessions; close one first"
                )
            }
            PtyError::UnknownSession { id } => {
                write!(f, "session {id} is unknown or has been closed")
            }
            PtyError::UnsupportedKind { kind, supported } => write!(
                f,
                "session kind {kind:?} is not supported by this build; this device supports: {supported}"
            ),
            PtyError::CursorTooOld { cursor, earliest } => write!(
                f,
                "the cursor {cursor} is older than the retained output, which starts at {earliest}"
            ),
            PtyError::CursorAhead { cursor, total } => {
                write!(f, "the cursor {cursor} is past the session's end ({total})")
            }
            PtyError::InvalidSize { rows, cols, max } => {
                write!(
                    f,
                    "a terminal size is {rows}x{cols}; rows and columns are 1..={max}"
                )
            }
            PtyError::InputTooLarge { bytes, max } => {
                write!(
                    f,
                    "the input is {bytes} bytes; one write carries at most {max}"
                )
            }
            PtyError::WriteTimeout { id, timeout_ms } => write!(
                f,
                "session {id}: the write did not finish within {timeout_ms} ms; the shell is not reading its input"
            ),
            PtyError::WriteBusy { id } => write!(
                f,
                "session {id}: a previous write is still blocked on this shell; this one was not attempted"
            ),
            PtyError::Backend(message) => write!(f, "{message}"),
            PtyError::Ssh(error) => write!(f, "{error}"),
            PtyError::Serial { port, message } => {
                write!(f, "serial port {port} could not be opened: {message}")
            }
            PtyError::SerialAccess { port, message } => write!(
                f,
                "serial port {port} could not be opened: {message}. Another process has the port; \
                 quite possibly this machine's own headless browser holding a Web Serial port. \
                 Close the browser's pages with browser.close, or restart the device app, which \
                 now reaps the browser."
            ),
            PtyError::PortBusy { port, holder } => write!(
                f,
                "serial port {port} is already open in session {holder}; close that session first"
            ),
            PtyError::SerialConfig {
                field,
                value,
                accepted,
            } => write!(
                f,
                "serial {field} {value:?} is not supported; this build accepts {accepted}"
            ),
            PtyError::UnsupportedOperation { kind, operation } => {
                write!(f, "a {} session has no {operation}", kind.as_str())
            }
            PtyError::NotGoalWriter { id } => write!(
                f,
                "not_goal_writer: session {id}'s goal is written only by the holder that created it \
                 or an Owner door (the install door, the panel)"
            ),
            PtyError::Goal(error) => write!(f, "{error}"),
            PtyError::State(message) => {
                write!(f, "could not update the state document: {message}")
            }
            PtyError::Io(error) => write!(f, "the session's input failed: {error}"),
        }
    }
}

impl std::error::Error for PtyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PtyError::Io(error) => Some(error),
            PtyError::Ssh(error) => Some(error),
            _ => None,
        }
    }
}

/// The bounded tail of one session's output.
///
/// `total` is the absolute stream length and never decreases; `bytes` holds the newest `cap` of it.
/// The difference between the two is the earliest cursor the ring can still serve.
struct Ring {
    bytes: VecDeque<u8>,
    total: u64,
    cap: usize,
}

impl Ring {
    fn new(cap: usize) -> Ring {
        Ring {
            bytes: VecDeque::with_capacity(cap.min(64 * 1024)),
            total: 0,
            cap,
        }
    }

    /// Append output, dropping the oldest bytes once the cap is reached.
    fn append(&mut self, chunk: &[u8]) {
        self.total = self.total.saturating_add(chunk.len() as u64);
        if self.cap == 0 {
            self.bytes.clear();
            return;
        }
        if chunk.len() >= self.cap {
            self.bytes.clear();
            self.bytes
                .extend(chunk[chunk.len() - self.cap..].iter().copied());
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(self.cap);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
        self.bytes.extend(chunk.iter().copied());
    }

    /// The absolute stream length: the cursor a client gets after reading everything.
    fn total(&self) -> u64 {
        self.total
    }

    /// The oldest cursor the ring can still serve.
    fn earliest(&self) -> u64 {
        self.total - self.bytes.len() as u64
    }

    /// Everything the ring still holds, oldest first, without moving any cursor.
    fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    /// Copy from `cursor`, at most `limit` bytes, oldest first; `None` copies to the end.
    ///
    /// The returned cursor advances by exactly the bytes copied, so a paged reader resumes where
    /// its page ended. The refusal rules come before the limit and do not depend on it: a cursor
    /// the ring dropped, or one past the end, is the same typed error either way.
    fn read_from(&self, cursor: u64, limit: Option<usize>) -> Result<(Vec<u8>, u64), PtyError> {
        let earliest = self.earliest();
        if cursor > self.total {
            return Err(PtyError::CursorAhead {
                cursor,
                total: self.total,
            });
        }
        if cursor < earliest {
            return Err(PtyError::CursorTooOld { cursor, earliest });
        }
        let skip = (cursor - earliest) as usize;
        let retained = self.bytes.len() - skip;
        let take = limit.map_or(retained, |limit| limit.min(retained));
        let data = self.bytes.iter().skip(skip).take(take).copied().collect();
        Ok((data, cursor + take as u64))
    }
}

/// Render a byte stream as the last `lines` lines of plain text.
///
/// A screen is not a transcript: the escape sequences a real terminal consumes are noise to a
/// reader, `\r` is a cursor movement whose effect is already reflected in the stream, and only the
/// tail is on screen. Control characters that a terminal would act on rather than show are dropped
/// with the escapes; tabs and newlines survive because they are layout a person sees.
fn screen_text(bytes: &[u8], lines: usize) -> String {
    if lines == 0 {
        return String::new();
    }
    let text = strip_ansi(&String::from_utf8_lossy(bytes));
    let mut kept: Vec<&str> = text.split('\n').collect();
    // A stream that ends on a newline has an empty last element; a person does not count it.
    if kept.last().is_some_and(|line| line.is_empty()) {
        kept.pop();
    }
    let start = kept.len().saturating_sub(lines);
    kept[start..].join("\n")
}

/// Remove the ANSI escape sequences a terminal would consume.
///
/// Covers CSI (`ESC [ … final`), OSC (`ESC ] … BEL` or `ESC \\`) and the two-byte escapes; anything
/// that is not an escape is kept byte for byte after a lossy UTF-8 conversion.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    // CSI: parameter and intermediate bytes, then one final byte in @..~.
                    for inner in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&inner) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: ends on BEL or on ST (ESC backslash).
                    while let Some(inner) = chars.next() {
                        if inner == '\u{7}' {
                            break;
                        }
                        if inner == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {}
                None => break,
            }
            continue;
        }
        if ch == '\r' {
            continue;
        }
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        out.push(ch);
    }
    out
}

/// The reader thread's half of a session: the ring plus the facts a client can observe.
struct Output {
    ring: Ring,
    /// Wakes a long-poll reader when output arrives or the reader reaches EOF.
    notify: Arc<tokio::sync::Notify>,
    /// The child's output ended (a natural exit or a read error), not necessarily a close.
    eof: bool,
    /// The session is being closed; the reader must stop.
    closed: bool,
    /// The child's exit facts, once the reader reaped it. A serial or SSH session has no child, so
    /// it keeps the default (both `None`).
    end: EndFacts,
}

impl Output {
    /// Append output and wake one long-poll reader. `notify_one` keeps a permit when no reader is
    /// waiting, so an append between the reader's check and its await is not lost.
    fn push(&mut self, chunk: &[u8]) {
        self.ring.append(chunk);
        self.notify.notify_one();
    }

    /// Mark the end and wake a reader so it can return `alive: false` without waiting out its poll.
    fn finish(&mut self) {
        self.eof = true;
        self.notify.notify_one();
    }
}

/// Snapshot one read answer from a session's output, and the notifier a long poll parks on.
///
/// Only this session's ring lock is taken here; the registry is not involved. That is what keeps a
/// flooded feed from stalling a call about another session. `closed` is not read for the same reason
/// [`PtyRegistry::read_with_limit`] cannot see it: a closing session is already out of the registry,
/// so the end a reader can read is the reader's EOF.
fn read_output(
    output: &Mutex<Output>,
    cursor: u64,
    limit: Option<usize>,
) -> Result<(ReadAnswer, Arc<tokio::sync::Notify>), PtyError> {
    let output = lock(output);
    let (data, cursor) = output.ring.read_from(cursor, limit)?;
    Ok((
        ReadAnswer {
            data,
            cursor,
            alive: !output.eof,
            end: output.end.clone(),
        },
        Arc::clone(&output.notify),
    ))
}

/// One live session.
struct Session {
    id: SessionId,
    kind: Kind,
    /// The door that opened the session.
    holder: Holder,
    /// What the session is for, when its creator declared it.
    goal: Option<Goal>,
    /// The program the session runs: the shell of a PTY, or `user@host:port` for SSH.
    shell: String,
    /// When the session was created, on the device's clock.
    started_at_ms: u64,
    /// The backend-specific half. The shared paths reach it through [`Backend::write_handle`] and
    /// [`Backend::close`], so a new kind does not change them.
    backend: Backend,
    /// One write at a time. Set while a writer task owns the input; the task clears it when it
    /// returns. A timed-out blocking task keeps it set, so another write fails fast instead of
    /// parking behind a queue that is not moving.
    write_gate: Arc<AtomicBool>,
    output: Arc<Mutex<Output>>,
    rows: u16,
    cols: u16,
    last_active_ms: u64,
}

/// What one live session runs.
enum Backend {
    /// A portable-pty master and the shell behind it.
    Pty(PtyBackend),
    /// A remote shell over SSH.
    Ssh(SshBackend),
    /// An open serial port.
    Serial(SerialBackend),
}

/// The pseudo-terminal-specific half of a session.
struct PtyBackend {
    /// The master, kept for resize. The reader has its own duplicated descriptor.
    master: Box<dyn MasterPty + Send>,
    /// The input half, shared so a write does not hold the session map while it blocks.
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The child, shared with the reader so a natural exit is reaped instead of lingering.
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    /// The direct child's pid, captured at spawn. On Unix portable-pty starts the child with
    /// `setsid()`, so this is also the session id its descendants inherit.
    pid: Option<u32>,
}

/// The SSH-specific half of a session.
struct SshBackend {
    /// The connection and its writing half.
    session: Arc<ssh::SshSession>,
    /// The task draining the channel into the shared ring; aborted when the session is dropped.
    reader: Option<tokio::task::JoinHandle<()>>,
}

/// The serial-specific half of a session.
struct SerialBackend {
    /// The input half, shared so a write does not hold the session map while it blocks. The reader
    /// owns a `try_clone`d handle, so its blocking read never contends with a write for this one.
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The claim on this session's port. Dropping the backend releases it, which is what makes
    /// `close`, the sweeper, a failed state write and a failed create all release the port.
    _claim: SerialClaim,
    /// The reader thread, joined by `close`. Its cloned handle shares the port's exclusive flock,
    /// so the lock is gone when `close` returns rather than one poll interval later.
    reader: Option<thread::JoinHandle<()>>,
}

/// One live session's claim on a serial port.
///
/// The registry's claim map is the single source of exclusivity: a port is inserted before it is
/// opened, so a second create on the same path is refused by name instead of opening the line and
/// interleaving bytes with the holder. The guard removes exactly the key it inserted.
struct SerialClaim {
    ports: Arc<Mutex<HashMap<String, SessionId>>>,
    key: String,
}

impl Drop for SerialClaim {
    fn drop(&mut self) {
        lock(&self.ports).remove(&self.key);
    }
}

/// The input half a shared write path sends its payload to.
enum WriteHandle {
    /// A blocking writer: a portable-pty master or a serial port.
    Blocking(Arc<Mutex<Box<dyn Write + Send>>>),
    /// A remote shell's channel.
    Ssh(Arc<ssh::SshSession>),
}

/// Whether a Windows console needs the caller's line endings normalized.
///
/// A Windows ConPTY is not a terminal with a line discipline: its input pipe carries KEYSTROKES,
/// and the RETURN key is CR (0x0D). A bare LF (0x0A) is Ctrl+J, which PowerShell's line editor
/// reads as "add a line" (it draws a continuation prompt) and which a console's cooked read does
/// not treat as a submitted line at all. A Unix pty has a line discipline where LF and CR both end
/// a line, so its bytes are the caller's bytes and nothing is rewritten there.
const REWRITE_CONSOLE_LINE_ENDINGS: bool = cfg!(windows);

/// The PTY master's input half, with a Windows console's line-ending rule applied.
///
/// The rule lives HERE, on the PTY backend's own writer, because this is the one place that knows
/// the bytes are going to a console. The shared write handle is also the serial backend's writer,
/// and a serial line carries binary traffic a translation would corrupt; the SSH backend is a
/// byte stream for the same reason.
struct PtyInput {
    /// The portable-pty master's own writer.
    inner: Box<dyn Write + Send>,
    /// Whether the last CALLER byte consumed was a CR, so the LF of a CRLF pair split across two
    /// writes is still recognized as that pair's second half.
    last_was_cr: bool,
    /// Whether the console rule applies: `cfg!(windows)` in a session. Tests force it on every
    /// platform, so the rule is proved where the code is built even though the console is Windows.
    rewrite: bool,
}

impl PtyInput {
    /// Wrap a portable-pty master's writer.
    fn new(inner: Box<dyn Write + Send>) -> PtyInput {
        PtyInput {
            inner,
            last_was_cr: false,
            rewrite: REWRITE_CONSOLE_LINE_ENDINGS,
        }
    }
}

impl Write for PtyInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.rewrite {
            // A Unix pty ends a line on LF and on CR alike, so the caller's bytes are the bytes.
            return self.inner.write(bytes);
        }
        // The console reads RETURN as CR, so every line ending is delivered as exactly one CR: a
        // lone LF becomes CR, a lone CR stays CR, and the LF of a CRLF pair is dropped because its
        // CR already submitted the line (a leftover LF would be Ctrl+J, a continuation line, not a
        // second RETURN).
        let mut translated = Vec::with_capacity(bytes.len());
        // `source[i]` is the caller byte that produced `translated[i]`. The answer below is in
        // CALLER bytes, and a dropped LF produces none, so the caller buffer must never be indexed
        // with the master's count.
        let mut source = Vec::with_capacity(bytes.len());
        let mut preceded_by_cr = self.last_was_cr;
        for (index, &byte) in bytes.iter().enumerate() {
            match byte {
                b'\r' => {
                    translated.push(b'\r');
                    source.push(index);
                    preceded_by_cr = true;
                }
                // The LF of a CRLF pair: its CR is already the RETURN.
                b'\n' if preceded_by_cr => preceded_by_cr = false,
                b'\n' => {
                    translated.push(b'\r');
                    source.push(index);
                    preceded_by_cr = false;
                }
                other => {
                    translated.push(other);
                    source.push(index);
                    preceded_by_cr = false;
                }
            }
        }

        // Keep writing until the master has taken everything (the caller's `write_all` would
        // otherwise just call this again), so a short write is answered as the caller prefix that
        // really reached it.
        let mut accepted = 0;
        let mut failure = None;
        while accepted < translated.len() {
            match self.inner.write(&translated[accepted..]) {
                Ok(0) => break,
                // A writer that over-reports is broken, but the count is its number, not ours:
                // clamp it before it can index `source`.
                Ok(written) => accepted = (accepted + written).min(translated.len()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }

        // When everything was written the dropped LFs at the end were consumed too; otherwise the
        // answer stops at the last caller byte whose rewritten byte was accepted.
        let consumed = if accepted == translated.len() {
            bytes.len()
        } else if accepted == 0 {
            0
        } else {
            source[accepted - 1] + 1
        };
        if consumed > 0 {
            self.last_was_cr = bytes[consumed - 1] == b'\r';
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(consumed),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Backend {
    /// The input half a write should use.
    fn write_handle(&self) -> WriteHandle {
        match self {
            Backend::Pty(backend) => WriteHandle::Blocking(Arc::clone(&backend.writer)),
            Backend::Ssh(backend) => WriteHandle::Ssh(Arc::clone(&backend.session)),
            Backend::Serial(backend) => WriteHandle::Blocking(Arc::clone(&backend.writer)),
        }
    }

    /// The direct child's pid: a PTY has one; a remote shell and a serial line have none.
    fn pid(&self) -> Option<u32> {
        match self {
            Backend::Pty(backend) => backend.pid,
            Backend::Ssh(_) | Backend::Serial(_) => None,
        }
    }

    /// The kind-specific teardown, called once by [`Session::drop`] after the output is marked
    /// closed.
    fn close(&mut self) {
        match self {
            Backend::Pty(backend) => backend.close(),
            Backend::Ssh(backend) => {
                // Ask the server to close the channel when a runtime is available; the dropped
                // connection handle ends the transport either way.
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let session = Arc::clone(&backend.session);
                    handle.spawn(async move {
                        let _ = session.close().await;
                    });
                }
                if let Some(reader) = backend.reader.take() {
                    reader.abort();
                }
            }
            Backend::Serial(backend) => {
                // A serial session has no child to kill and no transport to ask: the output's
                // `closed` flag (set by `Session::drop` before this call) stops the reader. Joining
                // it waits at most one `SERIAL_READ_TIMEOUT` and guarantees the reader's cloned
                // handle is closed, so the port's exclusive lock is gone when `close` returns.
                if let Some(reader) = backend.reader.take() {
                    let _ = reader.join();
                }
            }
        }
    }
}

impl PtyBackend {
    /// Kill the shell and the descendants its session id reaches.
    fn close(&mut self) {
        // Killing the direct child is not enough on Unix: a background job (`sleep 30 &`) has the
        // child's session id but its own process group, so it survives both the child's death and a
        // plain `killpg`. The session scan is what closes it — but only while the pid is still ours.
        // A pid the reader reaped earlier may have been recycled, and signalling a recycled process
        // group is a use-after-reap hazard (the old agent's round-50). The reader takes the same
        // child lock when it sees a natural exit, so exactly one of the two paths closes the session.
        let mut child = lock(&self.child);
        match child.try_wait() {
            Ok(None) => {
                close_session(self.pid);
                let _ = child.kill();
                let _ = child.wait();
            }
            Ok(Some(_)) => {
                // `try_wait` just reaped the shell; the pid was ours until this call and cannot have
                // been recycled before the scan that follows.
                close_session(self.pid);
            }
            Err(_) => {
                // The reader reaped the shell earlier; its pid may now belong to another process, so
                // neither its group nor its session id is safe to signal. The reader's natural-exit
                // path killed the session's descendants before reaping it.
            }
        }
    }
}

impl Session {
    /// The current output cursor, as a new client would start from if it wants only new bytes.
    fn cursor(&self) -> u64 {
        lock(&self.output).ring.total()
    }

    /// Whether the session is still producing and has not been closed.
    fn alive(&self) -> bool {
        let output = lock(&self.output);
        !output.eof && !output.closed
    }

    /// The input half a shared write path sends its payload to.
    fn write_handle(&self) -> WriteHandle {
        self.backend.write_handle()
    }

    /// The direct child's pid, if the backend has one.
    fn pid(&self) -> Option<u32> {
        self.backend.pid()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Tell the reader to stop before the backend tears down: on Windows the PTY reader polls
        // this flag and must not keep reading a console that is going away, and the SSH reader task
        // is aborted once the flag is visible.
        lock(&self.output).closed = true;
        self.backend.close();
    }
}

/// Why a terminal lifecycle cleanup ends a session transaction.
pub(crate) const TERMINAL_CLOSE_REASON: &str = "the terminal session closed";

struct TxnCleanup {
    txns: Arc<TxnRegistry>,
    audit: Arc<Audit>,
}

/// The device's terminal sessions: local pseudo-terminals, remote SSH shells and serial lines.
pub struct PtyRegistry {
    sessions: Mutex<HashMap<SessionId, Session>>,
    /// The serial ports live sessions hold, keyed by the OS path (case-folded on Windows). A key is
    /// claimed before the port is opened and released when the session's backend drops, so `close`,
    /// the sweeper and a failed create all free it.
    serial_ports: Arc<Mutex<HashMap<String, SessionId>>>,
    next_number: AtomicU64,
    store: Store,
    /// The SSH host-key pins, one store per device.
    known_hosts: ssh::KnownHosts,
    /// The audit log's write lock: one lock serializes the state document's session rows with the
    /// audit's begin/end lines.
    state_lock: Arc<tokio::sync::Mutex<()>>,
    clock: Clock,
    limits: Limits,
    /// The process's event bus, attached once the process has one. A registry without it is silent,
    /// which is what tests and standalone callers want.
    bus: OnceLock<Arc<summrise_bus::Bus>>,
    /// The process's transaction registry and audit log, attached once by the MCP service. A
    /// standalone registry without them still closes sessions; it simply has no transactions to end.
    txn_cleanup: OnceLock<Arc<TxnCleanup>>,
    /// The process's browser registry, attached once by the MCP service. A closed terminal session
    /// is the end of the MCP work session that owns broker contexts, so it releases those contexts.
    /// The reference is weak: this registry never keeps the browser (or a device) alive.
    browser_cleanup: OnceLock<std::sync::Weak<crate::capabilities::browser::BrowserRegistry>>,
}

impl PtyRegistry {
    /// A registry writing session rows through `store`, serialized by `state_lock`, with `limits`.
    ///
    /// The production caller passes [`Limits::default`]; an in-process test can shorten the write
    /// bound without changing the wire.
    pub fn new(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry::with_clock(store, state_lock, system_clock(), limits)
    }

    /// The testable constructor: the clock and every cap are arguments.
    pub(crate) fn with_clock(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        clock: Clock,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry {
            known_hosts: ssh::KnownHosts::at(store.data_dir()),
            sessions: Mutex::new(HashMap::new()),
            serial_ports: Arc::new(Mutex::new(HashMap::new())),
            next_number: AtomicU64::new(1),
            store,
            state_lock,
            clock,
            limits,
            bus: OnceLock::new(),
            txn_cleanup: OnceLock::new(),
            browser_cleanup: OnceLock::new(),
        }
    }

    /// Attach the process's transaction registry and audit log. The first attach wins.
    pub(crate) fn attach_txn_cleanup(&self, txns: Arc<TxnRegistry>, audit: Arc<Audit>) {
        let _ = self.txn_cleanup.set(Arc::new(TxnCleanup { txns, audit }));
    }

    /// Attach the process's browser registry so closing a terminal session also releases the broker
    /// contexts that session owns. The first attach wins; the weak reference owns no browser.
    pub(crate) fn attach_browser_cleanup(
        &self,
        browser: Arc<crate::capabilities::browser::BrowserRegistry>,
    ) {
        let _ = self.browser_cleanup.set(Arc::downgrade(&browser));
    }

    /// Attach the process's event bus. The first attach wins; a second is ignored.
    pub fn attach_bus(&self, bus: Arc<summrise_bus::Bus>) {
        let _ = self.bus.set(bus);
    }

    /// Publish one event when a bus is attached. The journal's failure is not the call's failure:
    /// a session that opened is open even when its record could not be written.
    fn publish(&self, kind: &str, payload: serde_json::Value) {
        if let Some(bus) = self.bus.get() {
            let _ = bus.publish(kind, payload);
        }
    }

    /// Whether `lock` is the lock this registry serializes state rows with.
    ///
    /// Test-only: the MCP server must hand the registry the audit log's lock, and a test names that
    /// invariant rather than trusting a call site.
    #[cfg(test)]
    pub(crate) fn shares_state_lock(&self, lock: &Arc<tokio::sync::Mutex<()>>) -> bool {
        Arc::ptr_eq(&self.state_lock, lock)
    }

    /// Start the idle sweeper and the one startup reconciliation.
    ///
    /// The task holds only a weak reference, so dropping the registry ends the task at its next tick
    /// instead of keeping the device (and its children) alive. A registry built outside a Tokio
    /// runtime gets no sweeper; the tests drive `sweep_idle` themselves.
    pub fn spawn_sweeper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!(
                "summrise-device: no Tokio runtime; the terminal sweeper is not running in this process"
            );
            return;
        };
        let weak = Arc::downgrade(self);
        handle.spawn(async move {
            // A previous process may have left rows behind. Reconcile before the first sweep so a
            // reader of /api/state sees live sessions, not a dead run's.
            if let Some(registry) = weak.upgrade() {
                registry.reconcile_state().await;
            }
            let mut ticker = tokio::time::interval(Duration::from_millis(SWEEP_INTERVAL_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                registry.sweep_idle().await;
            }
        });
    }

    /// Start a session for `target`, record it in the state document and return its id.
    ///
    /// The caller resolves the kind with [`Kind::parse`] while building the target, so a kind this
    /// build cannot create never reaches this method. The cap is
    /// checked before anything is opened and again before the session is published. The state row
    /// is written before the session is published to the registry: if the document cannot be
    /// updated the session is dropped (killing a PTY's child, closing an SSH connection) and the
    /// create fails, so a live session can never be invisible to `/api/state`.
    ///
    /// `holder` is the door the call arrived through, and `goal` the optional sentence its creator
    /// declared. The goal is validated **before** anything is opened, so a text that is not one
    /// sentence cannot leave a shell running; its author is `holder`, never a string the caller
    /// supplied separately.
    ///
    /// The SSH connect is awaited before the audit/state lock is taken: a handshake that takes
    /// seconds must not stop the audit log, and the second cap check keeps a concurrent create
    /// from pushing the registry past its limit.
    pub async fn create(
        &self,
        holder: Holder,
        goal: Option<&str>,
        target: CreateTarget<'_>,
        rows: u16,
        cols: u16,
    ) -> Result<SessionId, PtyError> {
        validate_size(rows, cols)?;
        let goal = match goal {
            Some(text) => Some(
                Goal::new(text, holder.clone(), (self.clock)() as i64).map_err(PtyError::Goal)?,
            ),
            None => None,
        };
        if lock(&self.sessions).len() >= self.limits.max_sessions {
            return Err(PtyError::TooManySessions {
                max: self.limits.max_sessions,
            });
        }

        let kind = target.kind();
        let session = match target {
            CreateTarget::Pty { shell } => {
                self.spawn_pty(&resolve_shell(shell), rows, cols, &holder, goal.as_ref())?
            }
            CreateTarget::Ssh(target) => {
                self.spawn_ssh(&target, rows, cols, &holder, goal.as_ref())
                    .await?
            }
            CreateTarget::Serial(target) => {
                self.spawn_serial(&target, rows, cols, &holder, goal.as_ref())
                    .await?
            }
        };
        let id = session.id.clone();

        let _state = self.state_lock.lock().await;
        let mut sessions = lock(&self.sessions);
        if sessions.len() >= self.limits.max_sessions {
            drop(sessions);
            drop(_state);
            drop(session);
            return Err(PtyError::TooManySessions {
                max: self.limits.max_sessions,
            });
        }
        let row = SessionRow {
            id: id.as_str().to_owned(),
            kind: SessionKind::from(kind),
            state: SessionState::Attached,
        };
        // A failed save returns through `?`, dropping the not-yet-published session instead of
        // leaving a live one the state document does not know about.
        self.append_row(&row)?;
        sessions.insert(id.clone(), session);
        drop(sessions);
        self.publish(
            "session.opened",
            serde_json::json!({ "id": id.as_str(), "kind": kind.as_str() }),
        );

        Ok(id)
    }

    /// Set a session's goal to `text`, or clear it when `text` is `None`.
    ///
    /// `by` is the door the call arrived through: it is the goal's author, and it decides who may
    /// write. Only the holder that created the session or an Owner door
    /// ([`summrise_core::may_write_goal`]) may; everyone else is refused with
    /// [`PtyError::NotGoalWriter`] and nothing changes. The text is validated by [`Goal::new`], so a
    /// refused text also leaves the recorded goal untouched.
    ///
    /// Returns the goal now on the session: `Some` after a set, `None` after a clear (and after
    /// clearing a goal that was already absent — clearing is idempotent). Setting a goal is not
    /// activity: it does not postpone the idle sweeper.
    pub fn set_goal(
        &self,
        id: &SessionId,
        text: Option<&str>,
        by: &Holder,
        at_ms: i64,
    ) -> Result<Option<Goal>, PtyError> {
        let mut sessions = lock(&self.sessions);
        let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
        if !may_write_goal(&session.holder, by) {
            return Err(PtyError::NotGoalWriter {
                id: id.as_str().to_owned(),
            });
        }
        let goal = match text {
            Some(text) => Some(Goal::new(text, by.clone(), at_ms).map_err(PtyError::Goal)?),
            None => None,
        };
        session.goal = goal.clone();
        Ok(goal)
    }

    /// The goal a live session carries, or `None` when it has none (or the id is not live).
    #[cfg(all(test, unix))]
    pub fn goal_of(&self, id: &SessionId) -> Option<Goal> {
        lock(&self.sessions)
            .get(id)
            .and_then(|session| session.goal.clone())
    }

    /// The door that opened a live session, or `None` when the id is not live.
    pub fn holder_of(&self, id: &SessionId) -> Option<Holder> {
        lock(&self.sessions)
            .get(id)
            .map(|session| session.holder.clone())
    }

    /// Write UTF-8 bytes to a session's input.
    ///
    /// A PTY write is a blocking syscall: a shell that stops reading fills the line-discipline
    /// queue until it blocks. A serial write is blocking for the same reason: a flow-controlled
    /// line can fill the driver's buffer. So a blocking write runs on a blocking thread and this
    /// caller waits at most [`Limits::write_timeout_ms`]; the session map is never held while it
    /// blocks, and the async worker is free even when the far end is wedged. An SSH write is async
    /// and bounded by the same deadline.
    ///
    /// A timed-out PTY task keeps the session's write gate set until it returns, so a second write
    /// fails fast with [`PtyError::WriteBusy`] instead of parking another task behind the same
    /// queue. The task writes in [`WRITE_CHUNK_BYTES`] chunks and checks its deadline between them,
    /// so a large payload does not become one unbounded `write_all`.
    pub async fn write(&self, id: &SessionId, bytes: &[u8]) -> Result<usize, PtyError> {
        if bytes.len() > self.limits.max_input_bytes {
            return Err(PtyError::InputTooLarge {
                bytes: bytes.len(),
                max: self.limits.max_input_bytes,
            });
        }

        let (writer, gate) = {
            let mut sessions = lock(&self.sessions);
            let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
            session.last_active_ms = (self.clock)();
            (session.write_handle(), Arc::clone(&session.write_gate))
        };

        if gate.swap(true, Ordering::SeqCst) {
            return Err(PtyError::WriteBusy {
                id: id.as_str().to_owned(),
            });
        }

        let timeout_ms = self.limits.write_timeout_ms;
        let payload = bytes.to_vec();
        match writer {
            WriteHandle::Blocking(writer) => {
                let task_writer = Arc::clone(&writer);
                let task_gate = Arc::clone(&gate);
                let task = tokio::task::spawn_blocking(move || {
                    // Whatever happens to this task — success, I/O error, deadline, panic — the
                    // gate is cleared only when the task is really done with the writer.
                    let _gate = WriteGate(task_gate);
                    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                    let mut writer = lock(&task_writer);
                    write_chunks(&mut **writer, &payload, deadline)
                });

                match tokio::time::timeout(Duration::from_millis(timeout_ms), task).await {
                    Ok(Ok(Ok(()))) => Ok(bytes.len()),
                    Ok(Ok(Err(error))) if error.kind() == io::ErrorKind::TimedOut => {
                        Err(PtyError::WriteTimeout {
                            id: id.as_str().to_owned(),
                            timeout_ms,
                        })
                    }
                    Ok(Ok(Err(error))) => Err(PtyError::Io(error)),
                    Ok(Err(error)) => Err(PtyError::Backend(format!(
                        "session {}: the writer task failed: {error}",
                        id.as_str()
                    ))),
                    Err(_) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                }
            }
            WriteHandle::Ssh(session) => {
                let task_gate = Arc::clone(&gate);
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                let write = async move {
                    // The gate follows the write future: on success, error, or cancellation by the
                    // outer timeout, the next write is allowed to try.
                    let _gate = WriteGate(task_gate);
                    session.write(&payload, deadline).await
                };
                match tokio::time::timeout(Duration::from_millis(timeout_ms), write).await {
                    Ok(Ok(written)) => Ok(written),
                    Ok(Err(ssh::SshError::WriteTimeout)) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                    Ok(Err(error)) => Err(PtyError::Ssh(error)),
                    Err(_) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                }
            }
        }
    }

    /// Copy a session's output from `cursor` to the current end, with the session's end facts.
    pub fn read(&self, id: &SessionId, cursor: u64) -> Result<ReadAnswer, PtyError> {
        self.read_with_limit(id, cursor, None)
    }

    /// Copy at most `limit` bytes of a session's output from `cursor`, oldest first.
    ///
    /// **THE REGISTRY LOCK IS NOT HELD ACROSS THE RING.** A live session's reader thread — the
    /// flood's — holds that session's output lock on every chunk it appends, so this takes the
    /// output handle under the registry lock, releases the registry, and only then waits for the
    /// ring. A read therefore cannot park every other terminal call (`list`, `create`, `write`,
    /// `close`) behind a busy feed; it waits for at most the chunk in flight.
    ///
    /// `limit` pages a retained tail without changing what a cursor means: the answered cursor
    /// advances by the bytes carried, and `None` is the whole retained tail — exactly what
    /// [`read`](Self::read) has always returned.
    pub fn read_with_limit(
        &self,
        id: &SessionId,
        cursor: u64,
        limit: Option<usize>,
    ) -> Result<ReadAnswer, PtyError> {
        let output = self.output_handle(id)?;
        Ok(read_output(&output, cursor, limit)?.0)
    }

    /// Append output to a live session's ring, exactly as its reader would.
    ///
    /// Test-only: the console transport's lag test needs a producer it can pace. A real pty would
    /// make the flood a shell command whose rate is the platform's, and the test would then be
    /// measuring the shell. This writes the same ring [`read_with_limit`](Self::read_with_limit)
    /// serves from, so the follow, its cursor and its ring boundary are the real ones.
    #[cfg(test)]
    pub(crate) fn push_output_for_test(
        &self,
        id: &SessionId,
        bytes: &[u8],
    ) -> Result<(), PtyError> {
        let output = self.output_handle(id)?;
        lock(&output).push(bytes);
        Ok(())
    }

    /// The live session's output handle, its idle clock refreshed, with the registry released when
    /// this returns.
    fn output_handle(&self, id: &SessionId) -> Result<Arc<Mutex<Output>>, PtyError> {
        let mut sessions = lock(&self.sessions);
        let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
        session.last_active_ms = (self.clock)();
        Ok(Arc::clone(&session.output))
    }

    /// Read, waiting up to `wait` for output when the cursor is already at the end.
    ///
    /// This is the panel's long poll. A read that has nothing to return parks on the session's
    /// notifier instead of making the browser ask again every 150 ms; an append wakes it, and the
    /// deadline is the answer when nothing arrives. A wait of zero is exactly [`read`].
    pub async fn read_wait(
        &self,
        id: &SessionId,
        cursor: u64,
        wait: Duration,
    ) -> Result<ReadAnswer, PtyError> {
        self.read_wait_with_limit(id, cursor, wait, None).await
    }

    /// [`read_wait`](Self::read_wait) with an optional byte cap.
    ///
    /// A cap is a page, not a wait: as soon as the ring retains bytes after the cursor the read
    /// answers with at most `limit` of them, and the wait only happens at the end where there is
    /// nothing to page. The registry lock is released before the ring lock in every iteration, so
    /// a long poll on a flooded session cannot hold another terminal call.
    pub async fn read_wait_with_limit(
        &self,
        id: &SessionId,
        cursor: u64,
        wait: Duration,
        limit: Option<usize>,
    ) -> Result<ReadAnswer, PtyError> {
        if wait.is_zero() {
            return match limit {
                None => self.read(id, cursor),
                Some(limit) => self.read_with_limit(id, cursor, Some(limit)),
            };
        }
        let deadline = Instant::now() + wait;
        loop {
            let (answer, notify) = {
                let output = self.output_handle(id)?;
                read_output(&output, cursor, limit)?
            };
            if !answer.data.is_empty() || !answer.alive || wait.is_zero() {
                return Ok(answer);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(answer);
            }
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(remaining) => return Ok(answer),
            }
        }
    }

    /// The tail of a session's output as a person would see it, without moving the read cursor.
    ///
    /// `read` is for a client that replays bytes; this is for a client that wants to know what is
    /// on the screen *now*. Escape sequences are removed (`read` leaves them for the terminal that
    /// will render them), `\r` is dropped, and only the last `lines` lines are returned. It counts
    /// as activity for the idle sweeper, because a client watching a screen is using the session.
    pub fn screen(&self, id: &SessionId, lines: usize) -> Result<String, PtyError> {
        let output = self.output_handle(id)?;
        let bytes = lock(&output).ring.snapshot();
        Ok(screen_text(&bytes, lines))
    }

    /// Resize the terminal; a local shell receives `SIGWINCH` and reflows, an SSH shell gets a
    /// window-change request. A serial line has no window, so its resize is a successful no-op.
    ///
    /// The PTY's resize is synchronous and runs under the session map; SSH's awaits the channel, so
    /// it runs after the map is released and the dimensions are updated afterwards.
    pub async fn resize(&self, id: &SessionId, rows: u16, cols: u16) -> Result<(), PtyError> {
        validate_size(rows, cols)?;
        let ssh = {
            let mut sessions = lock(&self.sessions);
            let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
            session.last_active_ms = (self.clock)();
            match &session.backend {
                Backend::Pty(backend) => {
                    backend
                        .master
                        .resize(PtySize {
                            rows,
                            cols,
                            pixel_width: 0,
                            pixel_height: 0,
                        })
                        .map_err(|error| {
                            PtyError::Backend(format!("cannot resize the pseudo-terminal: {error}"))
                        })?;
                    None
                }
                Backend::Ssh(backend) => Some(Arc::clone(&backend.session)),
                Backend::Serial(_) => {
                    // A line has no window to reflow. This is a successful no-op rather than an
                    // error: a client that resizes every session uniformly must not have to know
                    // which kinds have a window, and the old backend no-opped it too.
                    None
                }
            }
        };
        if let Some(session) = ssh {
            session.resize(rows, cols).await.map_err(PtyError::Ssh)?;
        }
        if let Some(session) = lock(&self.sessions).get_mut(id) {
            session.rows = rows;
            session.cols = cols;
        }
        Ok(())
    }

    /// Close a session, kill its child and remove its row from the state document.
    ///
    /// This compatibility wrapper keeps the original `Result<()>` shape. Callers that need to know
    /// whether the device ended a session transaction use [`Self::close_with_txn`].
    pub async fn close(&self, id: &SessionId) -> Result<(), PtyError> {
        self.close_with_txn(id).await.map(|_| ())
    }

    /// Close a session and report the working session transaction the device aborted, if any.
    ///
    /// The session/state locks are released before the transaction registry is touched. The session
    /// removal elects exactly one cleanup winner when close and sweep race; `abort_session` elects
    /// exactly one ending winner when an author ends concurrently. Audit is best effort and happens
    /// after the registry has already freed the slot.
    pub async fn close_with_txn(&self, id: &SessionId) -> Result<Option<TxnId>, PtyError> {
        let state_guard = self.state_lock.lock().await;
        let session = lock(&self.sessions).remove(id).ok_or_else(|| unknown(id))?;
        let result = self.remove_rows(&[id.as_str().to_owned()]);
        // Drop the session outside the state lock: the child's exit and the reader's wake-up do not
        // need to hold the audit lock. Both locks are gone before cleanup takes the txn lock.
        drop(state_guard);
        drop(session);
        let aborted = self.abort_closed_session(id).await;
        // The terminal session is the MCP work session that owns broker contexts. Release them at
        // close, whether or not a transaction was working, so a later session cannot be refused by
        // the broker's context cap.
        if let Some(browser) = self
            .browser_cleanup
            .get()
            .and_then(std::sync::Weak::upgrade)
        {
            browser.close_broker_session(id.as_str()).await;
        }
        if result.is_ok() {
            self.publish("session.closed", serde_json::json!({ "id": id.as_str() }));
        }
        result?;
        Ok(aborted)
    }

    /// End a closed session's working transaction and best-effort audit the synthetic owner abort.
    async fn abort_closed_session(&self, id: &SessionId) -> Option<TxnId> {
        let cleanup = self.txn_cleanup.get()?;
        let now_ms = (self.clock)().min(i64::MAX as u64) as i64;
        let receipt = cleanup.txns.abort_session(
            &SessionRef::new(id.as_str()),
            TERMINAL_CLOSE_REASON,
            now_ms,
        )?;
        let txn = receipt.txn.clone();
        record_owner_abort(&cleanup.audit, &receipt, TERMINAL_CLOSE_REASON, now_ms).await;
        Some(txn)
    }

    /// The live sessions, oldest first.
    pub fn list(&self) -> Vec<SessionInfo> {
        let sessions = lock(&self.sessions);
        let mut infos: Vec<SessionInfo> = sessions
            .values()
            .map(|session| SessionInfo {
                id: session.id.clone(),
                kind: session.kind,
                started_at_ms: session.started_at_ms,
                holder: session.holder.clone(),
                goal: session.goal.clone(),
                shell: session.shell.clone(),
                rows: session.rows,
                cols: session.cols,
                cursor: session.cursor(),
                alive: session.alive(),
                pid: session.pid(),
            })
            .collect();
        infos.sort_by_key(|info| info.id.number());
        infos
    }

    /// Close every session that has been idle for the configured timeout.
    ///
    /// This is the sweeper's body, public so a test can inject a clock and call it exactly. It takes
    /// the audit/state lock because it edits `state.sessions`, and it drops the closed sessions after
    /// releasing that lock so a child's exit does not delay an audit line.
    pub async fn sweep_idle(&self) {
        let state_guard = self.state_lock.lock().await;
        let now = (self.clock)();
        let expired: Vec<Session> = {
            let mut sessions = lock(&self.sessions);
            let ids: Vec<SessionId> = sessions
                .iter()
                .filter(|(_, session)| {
                    now.saturating_sub(session.last_active_ms) >= self.limits.idle_timeout_ms
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| sessions.remove(id)).collect()
        };
        if expired.is_empty() {
            return;
        }

        let ids: Vec<SessionId> = expired.iter().map(|session| session.id.clone()).collect();
        let row_ids: Vec<String> = ids.iter().map(|id| id.as_str().to_owned()).collect();
        if let Err(error) = self.remove_rows(&row_ids) {
            eprintln!("summrise-device: the sweeper could not update the state document: {error}");
        }
        drop(state_guard);
        drop(expired);
        for id in ids {
            self.abort_closed_session(&id).await;
        }
    }

    /// Remove rows for terminal sessions this registry is not running.
    ///
    /// A process that died (or was stopped) leaves its `state.sessions` rows behind; the next start's
    /// registry knows which ids are live, so every other `pty`, `ssh` or `serial` row is a dead run's.
    /// Rows of other kinds belong to capabilities this registry does not own and are left alone.
    pub async fn reconcile_state(&self) {
        let _state = self.state_lock.lock().await;
        let live: HashSet<String> = lock(&self.sessions)
            .keys()
            .map(|id| id.as_str().to_owned())
            .collect();
        let mut state = match self.store.load() {
            Ok(state) => state,
            Err(error) => {
                eprintln!(
                    "summrise-device: cannot reconcile the terminal rows in the state document: {error}"
                );
                return;
            }
        };
        let before = state.sessions.len();
        state.sessions.retain(|row| {
            !matches!(
                row.kind,
                SessionKind::Pty | SessionKind::Ssh | SessionKind::Serial
            ) || live.contains(&row.id)
        });
        if state.sessions.len() == before {
            return;
        }
        if let Err(error) = self.store.save(&state) {
            eprintln!("summrise-device: cannot save the reconciled terminal rows: {error}");
        }
    }

    /// Open the PTY, spawn the shell, and start the reader thread.
    fn spawn_pty(
        &self,
        shell: &str,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| {
                PtyError::Backend(format!("cannot open a pseudo-terminal: {error}"))
            })?;

        // The shell inherits the device's environment and working directory; no capability-level
        // sandbox applies to a terminal.
        let command = CommandBuilder::new(shell);
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| PtyError::Backend(format!("cannot start {shell}: {error}")))?;

        // The child holds its own slave descriptor. Keeping this one would keep the master's reader
        // from ever seeing EOF after the shell exits (the old agent's round-87 trap): drop it here.
        drop(pair.slave);

        // A SPAWNED CHILD MUST NOT OUTLIVE A FAILED SETUP. `spawn_command` succeeded, so the shell is
        // already running in its own session; if the reader or the writer cannot be taken, returning
        // an error would leave a shell with no session and no reader, and nothing to reap it.
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PtyError::Backend(format!(
                    "cannot read the pseudo-terminal: {error}"
                )));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PtyError::Backend(format!(
                    "cannot write the pseudo-terminal: {error}"
                )));
            }
        };
        // The console's line-ending rule is applied HERE, on the PTY backend's own writer, and to
        // nothing else: a serial line carries binary traffic and an SSH session is a byte stream,
        // so a translation on the shared write handle would corrupt both.
        let writer: Box<dyn Write + Send> = Box::new(PtyInput::new(writer));

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        // portable-pty's Unix spawn calls setsid(), so this pid is the child's session and process
        // group id; the descendants a close has to reach inherit it.
        let pid = child.process_id();
        let child = Arc::new(Mutex::new(child));
        let thread_output = Arc::clone(&output);
        let thread_child = Arc::clone(&child);
        let thread_name = format!("summrise-pty-reader-{id}");
        let thread = thread::Builder::new().name(thread_name);
        if let Err(error) = thread.spawn(move || {
            drain_reader(reader, thread_output, thread_child, pid);
        }) {
            let mut child = lock(&child);
            let _ = child.kill();
            let _ = child.wait();
            return Err(PtyError::Backend(format!(
                "cannot start the session's reader thread: {error}"
            )));
        }

        Ok(Session {
            id,
            kind: Kind::Pty,
            holder: holder.clone(),
            goal: goal.cloned(),
            shell: shell.to_owned(),
            started_at_ms,
            backend: Backend::Pty(PtyBackend {
                master: pair.master,
                writer: Arc::new(Mutex::new(writer)),
                child,
                pid,
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Connect one SSH session and start the task that drains it into the shared ring.
    ///
    /// The task is the SSH counterpart of [`spawn_pty`]'s reader thread: the same [`Ring`], the same
    /// caps, and the same `eof`/`closed` facts. It holds only the output half and the ring; the
    /// session's connection handle stays in [`SshBackend`], and dropping the session aborts the
    /// task after marking the output closed.
    async fn spawn_ssh(
        &self,
        target: &SshTarget<'_>,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();

        let mut session = ssh::connect(
            target.host,
            target.port,
            target.user,
            target.auth,
            rows,
            cols,
            target.host_key,
            &self.known_hosts,
        )
        .await
        .map_err(PtyError::Ssh)?;
        let Some(mut reader) = session.take_reader() else {
            return Err(PtyError::Backend(
                "the SSH session has no output half".to_owned(),
            ));
        };
        let label = session.label();
        let session = Arc::new(session);

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let task_output = Arc::clone(&output);
        let reader_task = tokio::spawn(async move {
            while let Some(chunk) = reader.next_chunk().await {
                let mut output = lock(&task_output);
                if output.closed {
                    return;
                }
                output.push(&chunk);
            }
            lock(&task_output).finish();
        });

        Ok(Session {
            id,
            kind: Kind::Ssh,
            holder: holder.clone(),
            goal: goal.cloned(),
            shell: label,
            started_at_ms,
            backend: Backend::Ssh(SshBackend {
                session,
                reader: Some(reader_task),
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Open one serial port and start the thread that drains it into the shared ring.
    ///
    /// The open is blocking (a flaky adapter can take seconds to answer), so it runs on the
    /// blocking pool and the caller waits without occupying a worker. The reader gets a cloned
    /// handle: its blocking read then never holds the writer's mutex, and a write cannot wait for a
    /// read's poll interval.
    ///
    /// Framing is validated before the port is touched, and a value the port itself rejects comes
    /// back as [`PtyError::Serial`] (or [`PtyError::SerialAccess`] when the OS's access check was
    /// what refused it) with the backend's message: this build never retries a rejected mode with
    /// a default one, because that would corrupt every frame on a line configured wrong.
    async fn spawn_serial(
        &self,
        target: &SerialTarget<'_>,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();
        let (data_bits, parity, stop_bits) = serial_framing(target)?;

        // Claim the path before opening it: two creates racing for the same line must not both
        // apply termios settings and then interleave bytes. The map is the only exclusivity; the
        // guard below frees it on every path out of this function, including a failed open.
        let key = serial_port_key(target.port);
        {
            let mut ports = lock(&self.serial_ports);
            if let Some(holder) = ports.get(&key) {
                return Err(PtyError::PortBusy {
                    port: target.port.to_owned(),
                    holder: holder.as_str().to_owned(),
                });
            }
            ports.insert(key.clone(), id.clone());
        }
        let claim = SerialClaim {
            ports: Arc::clone(&self.serial_ports),
            key,
        };

        let port = target.port.to_owned();
        let baud = target.baud;
        let opened = tokio::task::spawn_blocking(move || {
            open_serial(&port, baud, data_bits, parity, stop_bits)
        })
        .await
        .map_err(|error| PtyError::Backend(format!("the serial open task failed: {error}")))?;
        let port = opened?;
        let reader = port.try_clone().map_err(|error| PtyError::Serial {
            port: target.port.to_owned(),
            message: format!("cannot clone the opened handle for the reader: {error}"),
        })?;
        // The trait object is a `Write` (and `Send`) through its supertraits; the shared write path
        // only needs that half, and the reader owns the cloned one.
        let writer: Box<dyn Write + Send> = port;

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let thread_output = Arc::clone(&output);
        let thread_name = format!("summrise-serial-reader-{id}");
        let thread = thread::Builder::new().name(thread_name);
        let reader = thread
            .spawn(move || {
                drain_serial(reader, thread_output);
            })
            .map_err(|error| {
                PtyError::Backend(format!("cannot start the session's reader thread: {error}"))
            })?;

        Ok(Session {
            id,
            kind: Kind::Serial,
            holder: holder.clone(),
            goal: goal.cloned(),
            shell: target.port.to_owned(),
            started_at_ms,
            backend: Backend::Serial(SerialBackend {
                writer: Arc::new(Mutex::new(writer)),
                _claim: claim,
                reader: Some(reader),
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Add one session row to the state document.
    fn append_row(&self, row: &SessionRow) -> Result<(), PtyError> {
        let mut state = self
            .store
            .load()
            .map_err(|error| PtyError::State(error.to_string()))?;
        state.sessions.retain(|existing| existing.id != row.id);
        state.sessions.push(row.clone());
        self.store
            .save(&state)
            .map_err(|error| PtyError::State(error.to_string()))
    }

    /// Remove the named rows from the state document.
    fn remove_rows(&self, ids: &[String]) -> Result<(), PtyError> {
        let mut state = self
            .store
            .load()
            .map_err(|error| PtyError::State(error.to_string()))?;
        state.sessions.retain(|row| !ids.contains(&row.id));
        self.store
            .save(&state)
            .map_err(|error| PtyError::State(error.to_string()))
    }
}

impl Drop for PtyRegistry {
    fn drop(&mut self) {
        // Dropping the device must not leave shells running. The registry is gone, so no other thread
        // can be using these sessions; each Drop kills and reaps its child.
        let sessions = self
            .sessions
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner());
        sessions.clear();
    }
}

/// The reader thread: drain the master into the ring, notice a natural exit, and stop on close.
fn drain_reader(
    mut reader: Box<dyn Read + Send>,
    output: Arc<Mutex<Output>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    pid: Option<u32>,
) {
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    let mut child_exited = false;
    let mut status: Option<portable_pty::ExitStatus> = None;
    loop {
        if lock(&output).closed {
            return;
        }
        match reader.read(&mut buffer) {
            Ok(0) => {
                child_exited = true;
                break;
            }
            Ok(n) => {
                let mut output = lock(&output);
                output.push(&buffer[..n]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // The patched ConPTY reader reports no data this way, and the pipe never EOFs while
                // the HPCON lives. Poll the child instead: a natural exit ends the drain after the
                // bytes already buffered have been read. `try_wait` consumes the status, so keep it.
                if child_exited {
                    break;
                }
                let mut child = lock(&child);
                match child.try_wait() {
                    Ok(Some(exit)) => {
                        status = Some(exit);
                        child_exited = true;
                    }
                    Err(_) => child_exited = true,
                    Ok(None) => {
                        drop(child);
                        thread::sleep(Duration::from_millis(WOULD_BLOCK_POLL_MS));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => {
                child_exited = true;
                break;
            }
        }
    }

    if child_exited {
        // A natural exit is reaped here; waiting for the sweeper would leave a zombie for up to half
        // an hour. Before reaping, close the session's descendants while the pid is still the
        // shell's — but only if this is a natural exit, not an explicit close: the child lock makes
        // the check and the close one step, and `Session::drop` takes the same lock before its
        // `try_wait`, so exactly one path closes the session while the pid is still ours.
        let mut child_guard = lock(&child);
        if !lock(&output).closed {
            close_session(pid);
        }
        // The ConPTY would-block path may have reaped the child already; this call then has no status
        // to give, and the one captured above is the child's own.
        if status.is_none() {
            if let Ok(Some(exit)) = child_guard.try_wait() {
                status = Some(exit);
            }
        }
        drop(child_guard);
        // The Unix master can report EOF before `try_wait` sees the exit: a shell closes its pty
        // handle a moment before it is reaped. A single poll at EOF then leaves `status` empty, and
        // this is the only place that writes `Output::end` — so the view would report `alive: false`
        // with no exit code for ever. Keep polling briefly for the status already on its way; the
        // bound stops a child that outlives its pty from holding the reader.
        if status.is_none() {
            let deadline = Instant::now() + Duration::from_millis(EXIT_STATUS_GRACE_MS);
            loop {
                let polled = {
                    let mut child = lock(&child);
                    child.try_wait()
                };
                match polled {
                    Ok(Some(exit)) => {
                        status = Some(exit);
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(Duration::from_millis(EXIT_STATUS_POLL_MS));
                    }
                    Err(_) => break, // another path reaped the child; no status is obtainable
                }
            }
        }
    }
    let end = status.as_ref().map(exit_facts).unwrap_or_default();
    let mut output = lock(&output);
    output.end = end;
    output.finish();
}

/// Split a reaped child's status into the end facts the wire carries.
///
/// `portable-pty` 0.8.1 exposes `success()` and `exit_code()`, but its `signal` field is private and
/// has no accessor. Its `Display` is therefore the only public way to tell a signal death from a
/// nonzero exit: the crate writes `Terminated by <signal>` for the former and `Exited with code <n>`
/// for the latter. Without that distinction a shell killed by a signal would be reported with the
/// crate's synthetic code 1, which is an invented code. A serial or SSH session has no child and
/// never reaches this function.
fn exit_facts(status: &portable_pty::ExitStatus) -> EndFacts {
    let rendered = status.to_string();
    if let Some(signal) = rendered.strip_prefix("Terminated by ") {
        EndFacts {
            exit_code: None,
            signal: Some(signal.to_owned()),
        }
    } else {
        EndFacts {
            exit_code: i32::try_from(status.exit_code()).ok(),
            signal: None,
        }
    }
}

/// The reader thread of a serial session: drain the port into the ring and stop when it closes.
///
/// `serialport` reports a read timeout as [`io::ErrorKind::TimedOut`] on Unix and as a zero-byte
/// read on Windows, and the port's timeout is [`SERIAL_READ_TIMEOUT`]; either is "no data this
/// poll", not an end. A zero-byte read on Unix is the far end's EOF (the pty master closed), which
/// ends the drain exactly as a PTY reader's EOF does.
fn drain_serial(mut reader: Box<dyn SerialPort>, output: Arc<Mutex<Output>>) {
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    loop {
        if lock(&output).closed {
            return;
        }
        match reader.read(&mut buffer) {
            Ok(0) => {
                #[cfg(windows)]
                continue;
                #[cfg(not(windows))]
                break;
            }
            Ok(n) => {
                let mut output = lock(&output);
                output.push(&buffer[..n]);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    lock(&output).finish();
}

/// Open a serial port with the framing the caller asked for.
///
/// `serialport` opens and configures in one call, so an open error can be a path the OS cannot
/// open *or* a line mode the port refuses. Both are [`PtyError::Serial`] with the backend's own
/// message, which is where the OS error lives — except an access refusal, which is
/// [`PtyError::SerialAccess`] so its sentence can name the likely holder and the way out. This
/// build does not retry with a default mode.
fn open_serial(
    port: &str,
    baud: u32,
    data_bits: DataBits,
    parity: SerialParity,
    stop_bits: StopBits,
) -> Result<Box<dyn SerialPort>, PtyError> {
    // Every caller reaches this from `spawn_blocking`, so the wait below never blocks a reactor.
    let deadline = Instant::now() + SERIAL_LOCK_PATIENCE;
    loop {
        let attempt = serialport::new(port, baud)
            .data_bits(data_bits)
            .parity(parity)
            .stop_bits(stop_bits)
            .timeout(SERIAL_READ_TIMEOUT)
            .open();
        match attempt {
            Ok(port) => return Ok(port),
            // The port is not in use; its last holder is still dying. Wait for it, inside the
            // bound, instead of telling the operator a free port is busy.
            Err(error) if is_exclusive_refusal(&error) && Instant::now() < deadline => {
                thread::sleep(SERIAL_LOCK_RETRY);
            }
            Err(error) => return Err(serial_refusal(port, error)),
        }
    }
}

/// The typed refusal for an open the OS rejected.
///
/// `serialport` folds Windows' `ERROR_ACCESS_DENIED` into `NoDevice` — the same kind it reports for a
/// path that is not there — so the kind alone cannot tell "another process holds it" from "it does
/// not exist". The description can, and on Unix the kind is already `PermissionDenied`. An access
/// refusal gets [`PtyError::SerialAccess`], whose sentence names the likely holder and the two
/// actions; every other refusal stays [`PtyError::Serial`] with its own OS report. The holder is
/// never asserted: the platform did not measure one.
fn serial_refusal(port: &str, error: serialport::Error) -> PtyError {
    if is_access_refusal(&error) {
        PtyError::SerialAccess {
            port: port.to_owned(),
            message: error.to_string(),
        }
    } else {
        PtyError::Serial {
            port: port.to_owned(),
            message: error.to_string(),
        }
    }
}

/// Whether the open failed the operating system's access check.
///
/// The two spellings are one condition: Windows says "Access is denied." (which `serialport` maps to
/// `NoDevice`, not to an I/O kind), and a Unix tty says "Permission denied" with
/// `ErrorKind::Io(PermissionDenied)`. Neither says who holds the port; that is why the rendered
/// sentence offers the likely holder rather than naming one.
fn is_access_refusal(error: &serialport::Error) -> bool {
    if matches!(
        error.kind,
        serialport::ErrorKind::Io(io::ErrorKind::PermissionDenied)
    ) {
        return true;
    }
    let description = error.description.to_ascii_lowercase();
    description.contains("access is denied") || description.contains("permission denied")
}

/// Whether the open was refused by the port's exclusivity rather than by the device being gone.
///
/// The refusal has two spellings on Linux and they are one condition: a tty whose `TIOCEXCL` a
/// dying holder still has set refuses the `open` with `EBUSY` ("Device or resource busy"), and one
/// whose `flock` is still held refuses with serialport's "Unable to acquire exclusive lock on
/// serial port". `serialport::ErrorKind` has no `Busy`, and the flock refusal is `NoDevice` — the
/// same kind a genuinely missing device has — so the description is the only signal that tells
/// "wait a moment" from "this port will never open".
fn is_exclusive_refusal(error: &serialport::Error) -> bool {
    const REFUSALS: [&str; 2] = ["exclusive lock", "busy"];
    REFUSALS
        .iter()
        .any(|spelling| error.description.contains(spelling))
}

/// How long a fresh open waits for a port whose exclusive lock a dying holder has not released yet.
///
/// `flock` belongs to the open file description, and `fork` copies the descriptor table: a child
/// forked while a serial session held the port keeps that description — and therefore the lock —
/// until it execs, because `O_CLOEXEC` acts at exec and not at fork. A PTY shell or a `runs.exec`
/// child forked in that window keeps a just-closed port locked for milliseconds, so an immediate
/// re-create would report a busy port that is, in fact, free. The wait is short and bounded: a port
/// another program really holds is still refused, a quarter of a second later.
const SERIAL_LOCK_PATIENCE: Duration = Duration::from_millis(250);

/// How long one retry waits before it asks for the lock again.
const SERIAL_LOCK_RETRY: Duration = Duration::from_millis(5);

/// The key a serial port is claimed under.
///
/// A Windows `COM` name is case-insensitive, so `COM3` and `com3` are one port; a Unix path is the
/// operator's exact path, and two spellings are two different files.
fn serial_port_key(port: &str) -> String {
    #[cfg(windows)]
    {
        port.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        port.to_owned()
    }
}

/// Reject a framing value this build does not accept, before a port is opened.
fn validate_serial(target: &SerialTarget<'_>) -> Result<(), PtyError> {
    if target.baud == 0 {
        return Err(PtyError::SerialConfig {
            field: "baud",
            value: target.baud.to_string(),
            accepted: "a positive rate",
        });
    }
    if !(5..=8).contains(&target.data_bits) {
        return Err(PtyError::SerialConfig {
            field: "data_bits",
            value: target.data_bits.to_string(),
            accepted: "5, 6, 7 or 8",
        });
    }
    if !(1..=2).contains(&target.stop_bits) {
        return Err(PtyError::SerialConfig {
            field: "stop_bits",
            value: target.stop_bits.to_string(),
            accepted: "1 or 2",
        });
    }
    Ok(())
}

/// Convert a validated target to the backend's framing types.
fn serial_framing(
    target: &SerialTarget<'_>,
) -> Result<(DataBits, SerialParity, StopBits), PtyError> {
    validate_serial(target)?;
    let data_bits = match target.data_bits {
        5 => DataBits::Five,
        6 => DataBits::Six,
        7 => DataBits::Seven,
        8 => DataBits::Eight,
        // `validate_serial` refused everything else.
        other => {
            return Err(PtyError::SerialConfig {
                field: "data_bits",
                value: other.to_string(),
                accepted: "5, 6, 7 or 8",
            });
        }
    };
    let stop_bits = match target.stop_bits {
        1 => StopBits::One,
        2 => StopBits::Two,
        other => {
            return Err(PtyError::SerialConfig {
                field: "stop_bits",
                value: other.to_string(),
                accepted: "1 or 2",
            });
        }
    };
    Ok((data_bits, target.parity.backend(), stop_bits))
}

/// Clears a session's write gate when its blocking writer task ends, including on panic.
struct WriteGate(Arc<AtomicBool>);

impl Drop for WriteGate {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Write `bytes` in chunks, stopping as soon as `deadline` has passed.
///
/// `write_all` on a PTY master blocks when the line-discipline queue is full, so the deadline is
/// checked between chunks rather than inside a syscall. The caller's `tokio::time::timeout` bounds
/// the call; this check keeps an abandoned task from writing megabytes after the client was told the
/// write did not finish.
fn write_chunks(
    writer: &mut (dyn Write + Send),
    bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the write deadline elapsed",
            ));
        }
        let end = (offset + WRITE_CHUNK_BYTES).min(bytes.len());
        writer.write_all(&bytes[offset..end])?;
        writer.flush()?;
        offset = end;
    }
    Ok(())
}

/// Close the session a child led, when the platform has a way to reach its descendants.
///
/// Windows terminates the direct child only; the ConPTY console's teardown is the platform's job.
/// The shell in a Unix child is a session leader (portable-pty calls `setsid()`), so this is where
/// the `sleep 30 &` case is handled.
#[cfg(unix)]
fn close_session(pid: Option<u32>) {
    if let Some(pid) = pid {
        kill_session(pid);
    }
}

/// Windows: closing the session is the direct child's kill, which `Session::drop` already does.
#[cfg(not(unix))]
fn close_session(_pid: Option<u32>) {}

/// Kill every process in the PTY child's session on Unix.
///
/// portable-pty starts the child with `setsid()`. That makes the child a session leader, and its
/// descendants inherit the session id even when the shell's job control puts a background job in a
/// new process group (the `sleep 30 &` case): `killpg(child)` kills the shell but not that job.
/// Linux exposes session membership through `/proc/<pid>/stat`, so members are signalled
/// individually; on other Unix only the process group can be reached, and a background group (or a
/// descendant that called `setsid` itself) can outlive the close.
#[cfg(unix)]
fn kill_session(session: u32) {
    // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a session we started.
    if session <= 1 {
        return;
    }

    let leader = Pid::from_raw(session as i32);
    let _ = killpg(leader, Signal::SIGKILL);

    #[cfg(target_os = "linux")]
    for pid in session_members(session) {
        // The scan can see this process if a test's own session id somehow matches; never signal it.
        if pid != std::process::id() {
            let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL);
        }
    }

    // The group kill already covers the shell; this covers a backend that does not call `setsid`
    // (then the leader is still the process to signal) and the non-Linux case.
    let _ = kill(leader, Signal::SIGKILL);
}

/// The pids in `session` according to `/proc/<pid>/stat` (Linux only).
#[cfg(target_os = "linux")]
fn session_members(session: u32) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut members = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // `pid (comm) state ppid pgrp session ...`; comm may contain spaces, so everything before its
        // closing parenthesis is skipped. A comm containing `) ` can still confuse the split — that is
        // the kernel's own ambiguous format — but the session id must still match, so the only
        // possible failure is a missed member, never a signal to a process from another session.
        let Some((_, fields)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = fields.split_whitespace();
        let _state = fields.next();
        let _ppid = fields.next();
        let _pgrp = fields.next();
        let Some(sid) = fields.next().and_then(|field| field.parse::<u32>().ok()) else {
            continue;
        };
        if sid == session {
            members.push(pid);
        }
    }
    members
}

/// A typed refusal for an id the caller sent.
fn unknown(id: &SessionId) -> PtyError {
    PtyError::UnknownSession {
        id: id.as_str().to_owned(),
    }
}

/// Reject a terminal size outside `1..=MAX_DIMENSION`.
fn validate_size(rows: u16, cols: u16) -> Result<(), PtyError> {
    if rows == 0 || cols == 0 || rows > MAX_DIMENSION || cols > MAX_DIMENSION {
        return Err(PtyError::InvalidSize {
            rows,
            cols,
            max: MAX_DIMENSION,
        });
    }
    Ok(())
}

/// The shell a create runs: the caller's non-empty program, or the platform default.
///
/// This is the single place the default is chosen, so the MCP surface can report the same shell the
/// capability started instead of guessing at it.
pub fn resolve_shell(shell: Option<&str>) -> String {
    shell
        .filter(|program| !program.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(default_shell)
}

/// The shell a create starts when the client names none.
///
/// `pwsh` is the only shell the old agent supports on Windows (Windows PowerShell 5.1's PSReadLine
/// re-echoes console input and draws continuation prompts); on Unix the conventional `bash`. The MCP
/// surface calls this so the shell it reports is exactly the shell the capability started.
pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        // `pwsh` first, because it is the better terminal. But a Windows device without PowerShell 7
        // is a device that cannot open a terminal at all, which the canary proved: `terminal.create`
        // answered "cannot start pwsh ... (os error 2)". Windows PowerShell 5.1 re-echoes input and
        // draws continuation prompts, and `cmd.exe` is worse still — a bad terminal beats no
        // terminal, and the MCP surface reports the shell it actually started, so the client is
        // never guessing.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let directories: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
        let extensions = [".exe", ".cmd", ".bat", ""];
        for candidate in ["pwsh.exe", "pwsh", "powershell.exe", "cmd.exe"] {
            if find_program(candidate, &directories, &extensions).is_some() {
                return candidate.to_owned();
            }
        }
        "cmd.exe".to_owned()
    }
    #[cfg(not(windows))]
    {
        "bash".to_owned()
    }
}

/// The first `directories/<name><extension>` that is a file.
///
/// Compiled on Windows (where the shell fallback uses it) and in tests (where the rule is tested);
/// a Unix release has no fallback to make.
///
/// A pure function so the fallback rule is testable without a machine that happens to have (or lack)
/// a given shell: the caller supplies the directories and the extension list.
#[cfg(any(windows, test))]
pub fn find_program(
    name: &str,
    directories: &[std::path::PathBuf],
    extensions: &[&str],
) -> Option<std::path::PathBuf> {
    if name.contains(std::path::MAIN_SEPARATOR) {
        let direct = std::path::PathBuf::from(name);
        return direct.is_file().then_some(direct);
    }
    for directory in directories {
        for extension in extensions {
            // A name that already carries the extension is not given a second one.
            let file = if extension.is_empty() || name.ends_with(extension) {
                directory.join(name)
            } else {
                directory.join(format!("{name}{extension}"))
            };
            if file.is_file() {
                return Some(file);
            }
        }
    }
    None
}

/// The device's wall clock, in Unix milliseconds.
fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
            .unwrap_or(0)
    })
}

/// The wall clock a claim is stamped with, in Unix milliseconds.
///
/// [`PtyRegistry::set_goal`] takes its time as an argument (a claim's time is the caller's to
/// supply, and a test supplies it); this is what the MCP dispatch supplies in production.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Lock a mutex, recovering the data from a poisoned lock instead of panicking a second time.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(all(test, unix))]
mod tests {
    // These tests reach `exit_facts` through a real pty, which is Unix-only work. The parser's
    // cross-platform cases live in `end_facts` below, so the exit-code/signal split is exercised on
    // every target; `windows_tests` below executes the ConPTY path on Windows CI.
    use std::fs;
    use std::os::unix::io::RawFd;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use summrise_core::{SessionKind, SessionState, GOAL_MAX_CHARS};

    use crate::config::Release;
    use crate::test_support::{process_is_dead, wait_until_dead, TempDir};

    use super::*;

    /// How long a test waits for a shell to produce its marker.
    const MARKER_TIMEOUT: Duration = Duration::from_secs(10);

    struct Fixture {
        /// Kept alive so the store's paths exist for the whole test; declared before the registry so
        /// it drops after it (the registry kills children, which writes nothing).
        _dir: TempDir,
        store: Store,
        now: Arc<AtomicU64>,
        registry: Arc<PtyRegistry>,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        txns: Arc<crate::txns::TxnRegistry>,
        audit: Arc<crate::mcp::Audit>,
    }

    impl Fixture {
        fn new(label: &str) -> Fixture {
            Fixture::with_limits(label, Limits::default())
        }

        fn with_limits(label: &str, limits: Limits) -> Fixture {
            let dir = TempDir::new(label);
            let data = dir.join("data");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            let store = Store::new(dir.join("install"), &data, Release::standalone());
            // A device always has a document before it serves; the tests that do not care still want
            // a file to load, not the "absent document" convenience.
            store
                .save(&store.initial())
                .expect("the fixture state saves");

            let now = Arc::new(AtomicU64::new(1_000));
            let clock_now = Arc::clone(&now);
            let clock: Clock = Arc::new(move || clock_now.load(Ordering::SeqCst));
            let state_lock = Arc::new(tokio::sync::Mutex::new(()));
            let registry = Arc::new(PtyRegistry::with_clock(
                store.clone(),
                Arc::clone(&state_lock),
                clock,
                limits,
            ));
            let txns = Arc::new(crate::txns::TxnRegistry::new("terminal-test"));
            let audit = Arc::new(crate::mcp::Audit::new(&data));

            Fixture {
                _dir: dir,
                store,
                now,
                registry,
                state_lock,
                txns,
                audit,
            }
        }

        fn with_txn_cleanup(label: &str) -> Fixture {
            let fixture = Fixture::new(label);
            fixture
                .registry
                .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
            fixture
        }

        fn begin_session_txn(&self, id: &SessionId) -> summrise_core::Txn {
            self.txns
                .begin(
                    holder(),
                    "terminal session work",
                    Some(summrise_core::SessionRef::new(id.as_str())),
                    None,
                    self.now.load(Ordering::SeqCst) as i64,
                )
                .expect("the session transaction begins")
        }

        fn audit_rows(&self) -> Vec<Value> {
            fs::read_to_string(self._dir.join("data").join("events.jsonl"))
                .expect("the cleanup audit is on disk")
                .lines()
                .map(|line| serde_json::from_str(line).expect("each audit row is JSON"))
                .collect()
        }

        fn close_at_barrier(
            registry: Arc<PtyRegistry>,
            id: SessionId,
            barrier: Arc<tokio::sync::Barrier>,
        ) -> tokio::task::JoinHandle<Result<Option<TxnId>, PtyError>> {
            tokio::spawn(async move {
                barrier.wait().await;
                registry.close_with_txn(&id).await
            })
        }

        fn advance(&self, milliseconds: u64) {
            self.now.fetch_add(milliseconds, Ordering::SeqCst);
        }

        fn saved_sessions(&self) -> Vec<SessionRow> {
            self.store
                .load()
                .expect("the state document loads")
                .sessions
        }
    }

    #[tokio::test]
    async fn a_session_publishes_opened_and_closed() {
        let fixture = Fixture::new("publish");
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture._dir.join("journal")).expect("the journal opens"),
        );
        fixture.registry.attach_bus(Arc::clone(&bus));

        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let mut subscription = bus.subscribe(1).expect("the journal replays");
        let opened = subscription.next().await.expect("session.opened");
        assert_eq!(opened.kind, "session.opened");
        assert_eq!(opened.payload["id"], id.as_str());

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
        let closed = subscription.next().await.expect("session.closed");
        assert_eq!(closed.kind, "session.closed");
        assert_eq!(closed.payload["id"], id.as_str());
    }

    #[tokio::test]
    async fn terminal_close_reports_no_aborted_transaction_as_null() {
        let fixture = Fixture::new("terminal-close-no-txn-answer");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");

        let body = call(
            &fixture.registry,
            &holder(),
            "terminal.close",
            json!({ "id": id.as_str() })
                .as_object()
                .expect("object")
                .clone(),
        )
        .await
        .ok()
        .expect("the capability closes the session");

        let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");
        assert_eq!(answer["closed"], true);
        assert_eq!(
            answer
                .get("txn_aborted")
                .expect("the close answer names txn_aborted"),
            &Value::Null,
            "a close with no session transaction explicitly reports no abort: {answer}"
        );
    }

    #[tokio::test]
    async fn close_with_txn_aborts_once_frees_the_slot_and_audits_the_owner() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-abort");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        let aborted = fixture
            .registry
            .close_with_txn(&id)
            .await
            .expect("the session closes");

        assert_eq!(aborted, Some(txn.id().clone()));
        let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
        assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
        assert_eq!(ended.reason(), Some("the terminal session closed"));
        assert_eq!(fixture.txns.working_count(), 0);
        assert!(
            fixture.registry.list().is_empty(),
            "the terminal slot is free"
        );
        assert!(fixture.saved_sessions().is_empty(), "the state row is gone");
        assert!(fixture.registry.close_with_txn(&id).await.is_err());

        let rows = fixture.audit_rows();
        assert_eq!(
            rows.len(),
            2,
            "exactly one owner abort pair exists: {rows:?}"
        );
        let begin = rows
            .iter()
            .find(|row| row["event"] == "begin" && row["tool"] == "txn.abort")
            .expect("the owner abort authorization is audited");
        assert_eq!(begin["decision"], "allow");
        assert_eq!(begin["transport"], "panel");
        assert_eq!(begin["txn"], txn.id().as_str());
        assert_eq!(begin["args"], "reason=the terminal session closed");
        let end = rows
            .iter()
            .find(|row| row["event"] == "end" && row["id"] == begin["id"])
            .expect("the owner abort end is audited");
        assert_eq!(end["outcome"], "aborted");
        assert_eq!(end["txn"], txn.id().as_str());
    }

    #[tokio::test]
    async fn close_with_txn_without_a_transaction_returns_none_and_writes_no_audit() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-no-txn");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");

        assert_eq!(
            fixture.registry.close_with_txn(&id).await.expect("close"),
            None
        );
        assert!(fixture.registry.close_with_txn(&id).await.is_err());
        assert!(!fixture._dir.join("data").join("events.jsonl").exists());
    }

    #[tokio::test]
    async fn idle_sweep_aborts_the_expired_session_transaction_once() {
        let limits = Limits {
            idle_timeout_ms: 50,
            ..Limits::default()
        };
        let fixture = Fixture::with_limits("terminal-sweep-abort", limits);
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);
        fixture.advance(50);

        fixture.registry.sweep_idle().await;
        fixture.registry.sweep_idle().await;

        let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
        assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
        assert_eq!(ended.reason(), Some("the terminal session closed"));
        assert_eq!(fixture.txns.working_count(), 0);
        assert!(fixture.registry.list().is_empty());
        assert!(fixture.saved_sessions().is_empty());
        assert_eq!(
            fixture.audit_rows().len(),
            2,
            "the second sweep cannot abort twice"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_close_and_sweep_remove_one_session_and_end_its_transaction_once() {
        let limits = Limits {
            idle_timeout_ms: 1,
            ..Limits::default()
        };
        let fixture = Fixture::with_limits("terminal-close-sweep-race", limits);
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);
        fixture.advance(1);

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let close = Fixture::close_at_barrier(
            Arc::clone(&fixture.registry),
            id.clone(),
            Arc::clone(&barrier),
        );
        let sweep_registry = Arc::clone(&fixture.registry);
        let sweep = tokio::spawn(async move {
            barrier.wait().await;
            sweep_registry.sweep_idle().await;
        });
        let (closed, swept) = tokio::join!(close, sweep);
        swept.expect("the sweep task returns");
        match closed.expect("the close task returns") {
            Ok(Some(aborted)) => assert_eq!(aborted, *txn.id(), "close won the removal race"),
            Err(PtyError::UnknownSession { .. }) => {}
            other => panic!("close returns its txn or unknown after racing sweep: {other:?}"),
        }

        assert!(
            fixture.registry.list().is_empty(),
            "the session slot is free"
        );
        assert!(fixture.saved_sessions().is_empty(), "the state row is gone");
        assert!(matches!(
            fixture.registry.close_with_txn(&id).await,
            Err(PtyError::UnknownSession { .. })
        ));
        let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
        assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
        assert_eq!(ended.reason(), Some("the terminal session closed"));
        assert_eq!(fixture.txns.working_count(), 0);
        assert_eq!(
            fixture.txns.retained_count(),
            1,
            "exactly one ending is retained"
        );
        assert_eq!(
            fixture.audit_rows().len(),
            2,
            "exactly one owner abort pair exists"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_close_and_author_end_have_exactly_one_winner() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-author-race");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let close = Fixture::close_at_barrier(
            Arc::clone(&fixture.registry),
            id.clone(),
            Arc::clone(&barrier),
        );
        let txns = Arc::clone(&fixture.txns);
        let author_txn = txn.id().clone();
        let author = tokio::spawn(async move {
            barrier.wait().await;
            txns.end(
                &author_txn,
                &holder(),
                summrise_core::TxnState::Committed,
                None,
                None,
                2_000,
            )
        });
        let (closed, authored) = tokio::join!(close, author);
        let closed = closed.expect("the close task returns");
        let authored = authored.expect("the author task returns");

        let close_won = matches!(&closed, Ok(Some(_)));
        let author_won = authored.is_ok();
        assert_ne!(close_won, author_won, "exactly one ending wins");
        match closed {
            Ok(Some(aborted)) => assert_eq!(aborted, *txn.id()),
            Ok(None) => assert!(author_won, "only an author win makes close report no abort"),
            Err(error) => panic!("close still owns the session removal: {error:?}"),
        }

        let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
        if close_won {
            assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
            assert_eq!(ended.reason(), Some("the terminal session closed"));
        } else {
            assert_eq!(ended.state(), summrise_core::TxnState::Committed);
        }
        assert_eq!(fixture.txns.working_count(), 0);
        assert_eq!(
            fixture.txns.retained_count(),
            1,
            "exactly one ending is retained"
        );
        assert!(
            fixture.registry.list().is_empty(),
            "the terminal slot is free"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_close_and_idle_reaper_have_exactly_one_winner() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-reaper-race");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let close = Fixture::close_at_barrier(
            Arc::clone(&fixture.registry),
            id.clone(),
            Arc::clone(&barrier),
        );
        let txns = Arc::clone(&fixture.txns);
        let reaper = tokio::spawn(async move {
            barrier.wait().await;
            txns.expire_idle(1_000, 2_000, "the transaction was idle for 24 hours")
        });
        let (closed, reaped) = tokio::join!(close, reaper);
        let closed = closed.expect("the close task returns");
        let reaped = reaped.expect("the reaper task returns");

        let close_won = matches!(&closed, Ok(Some(_)));
        let reaper_won = reaped.len() == 1;
        assert_ne!(close_won, reaper_won, "exactly one ending wins");
        match closed {
            Ok(Some(aborted)) => assert_eq!(aborted, *txn.id()),
            Ok(None) => assert!(reaper_won, "only a reaper win makes close report no abort"),
            Err(error) => panic!("close still owns the session removal: {error:?}"),
        }

        let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
        assert!(matches!(ended.state(), summrise_core::TxnState::Aborted));
        assert_eq!(
            ended.reason(),
            Some(if close_won {
                "the terminal session closed"
            } else {
                "the transaction was idle for 24 hours"
            })
        );
        assert_eq!(fixture.txns.working_count(), 0);
        assert_eq!(
            fixture.txns.retained_count(),
            1,
            "exactly one ending is retained"
        );
        assert!(
            fixture.registry.list().is_empty(),
            "the terminal slot is free"
        );
    }

    #[tokio::test]
    async fn terminal_close_audit_failure_does_not_prevent_cleanup() {
        let fixture = Fixture::new("terminal-close-audit-blocked");
        fs::write(fixture._dir.join("blocked"), b"a file, not a directory")
            .expect("the audit path is blocked");
        let audit = Arc::new(crate::mcp::Audit::new(&fixture._dir.join("blocked")));
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), audit);
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        assert_eq!(
            fixture.registry.close_with_txn(&id).await.expect("close"),
            Some(txn.id().clone())
        );
        assert_eq!(
            fixture.txns.get(txn.id()).map(|record| record.state()),
            Some(summrise_core::TxnState::Aborted)
        );
        assert_eq!(fixture.txns.working_count(), 0);
        assert!(fixture.registry.list().is_empty());
    }

    #[tokio::test]
    async fn terminal_close_releases_terminal_locks_before_aborting_the_transaction() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-lock-order");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        // `begin_with_goal` holds the transaction registry lock while its synchronous goal callback
        // runs. Park that callback, then close: a correct close removes the session and releases the
        // state/session locks before it waits for this transaction lock.
        let txns = Arc::clone(&fixture.txns);
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            let _ = txns.begin_with_goal(
                holder(),
                "hold the transaction registry lock",
                None,
                2_000,
                || -> Result<Option<summrise_core::Goal>, std::convert::Infallible> {
                    let _ = locked_tx.send(());
                    release_rx
                        .recv()
                        .expect("the test releases the transaction lock");
                    Ok(None)
                },
            );
        });
        locked_rx.recv().expect("the transaction lock is held");

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let (removed, locks_free, aborted) = std::thread::scope(|scope| {
            scope.spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("the close thread has a runtime");
                let result = runtime.block_on(fixture.registry.close_with_txn(&id));
                let _ = done_tx.send(result);
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            let removed = loop {
                if fixture.registry.list().is_empty() {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            let locks_free = loop {
                if fixture.state_lock.try_lock().is_ok()
                    && fixture.registry.sessions.try_lock().is_ok()
                {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(1));
            };

            // Always release the registry lock, including when an assertion above will fail, so a
            // regression reports its lock-order violation instead of hanging the test process.
            let _ = release_tx.send(());
            let aborted = done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the close thread returns")
                .expect("close");
            (removed, locks_free, aborted)
        });
        blocker.join().expect("the lock holder exits");

        assert!(
            removed,
            "close waited for the transaction lock before removing the session"
        );
        assert!(
            locks_free,
            "close held a terminal lock while waiting for the transaction lock"
        );
        assert_eq!(aborted, Some(txn.id().clone()));
    }

    #[tokio::test]
    async fn idle_sweep_releases_terminal_locks_before_aborting_the_transaction() {
        let limits = Limits {
            idle_timeout_ms: 1,
            ..Limits::default()
        };
        let fixture = Fixture::with_limits("terminal-sweep-lock-order", limits);
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);
        fixture.advance(1);

        let txns = Arc::clone(&fixture.txns);
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            let _ = txns.begin_with_goal(
                holder(),
                "hold the transaction registry lock",
                None,
                2_000,
                || -> Result<Option<summrise_core::Goal>, std::convert::Infallible> {
                    let _ = locked_tx.send(());
                    release_rx
                        .recv()
                        .expect("the test releases the transaction lock");
                    Ok(None)
                },
            );
        });
        locked_rx.recv().expect("the transaction lock is held");

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let (removed, locks_free) = std::thread::scope(|scope| {
            scope.spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("the sweep thread has a runtime");
                runtime.block_on(fixture.registry.sweep_idle());
                let _ = done_tx.send(());
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            let removed = loop {
                if fixture.registry.list().is_empty() {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            let locks_free = loop {
                if fixture.state_lock.try_lock().is_ok()
                    && fixture.registry.sessions.try_lock().is_ok()
                {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(1));
            };

            let _ = release_tx.send(());
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the sweep thread returns");
            (removed, locks_free)
        });
        blocker.join().expect("the lock holder exits");

        assert!(
            removed,
            "sweep waited for the transaction lock before removing the session"
        );
        assert!(
            locks_free,
            "sweep held a terminal lock while waiting for the transaction lock"
        );
        assert_eq!(
            fixture.txns.get(txn.id()).map(|record| record.state()),
            Some(summrise_core::TxnState::Aborted)
        );
    }

    #[tokio::test]
    async fn terminal_close_reports_the_aborted_transaction_id() {
        let fixture = Fixture::with_txn_cleanup("terminal-close-abort-answer");
        let id = fixture
            .registry
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the session opens");
        let txn = fixture.begin_session_txn(&id);

        let body = call(
            &fixture.registry,
            &holder(),
            "terminal.close",
            json!({ "id": id.as_str() })
                .as_object()
                .expect("object")
                .clone(),
        )
        .await
        .ok()
        .expect("the capability closes the session");
        let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");

        assert_eq!(answer["closed"], true);
        assert_eq!(answer["txn_aborted"], txn.id().as_str());
        assert_eq!(
            fixture.txns.get(txn.id()).map(|record| record.state()),
            Some(summrise_core::TxnState::Aborted)
        );
    }

    #[tokio::test]
    async fn service_with_terminal_attaches_the_live_transaction_registry_to_close_cleanup() {
        let fixture = Fixture::new("terminal-close-service-wiring");
        let config = crate::config::Config {
            install: fixture._dir.join("install"),
            data: fixture._dir.join("data"),
            port: 0,
            token_file: fixture._dir.join("token"),
            files_root: fixture._dir.join("workspace"),
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let audit = Arc::new(crate::mcp::Audit::new(&config.data));
        let plugins = Arc::new(crate::plugins::host::PluginHost::load(&config.data));
        let (_service, terminal, _browser, txns, _runs) = crate::mcp::service_with_terminal(
            &config,
            Limits::default(),
            audit,
            None,
            None,
            crate::restart::none(),
            plugins,
            None,
            None,
            "terminal-service-test",
        );
        let id = terminal
            .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
            .await
            .expect("the service's terminal opens");
        let txn = txns
            .begin(
                holder(),
                "work through the real service wiring",
                Some(summrise_core::SessionRef::new(id.as_str())),
                None,
                1_000,
            )
            .expect("the service's transaction begins");

        let body = call(
            &terminal,
            &holder(),
            "terminal.close",
            json!({ "id": id.as_str() })
                .as_object()
                .expect("object")
                .clone(),
        )
        .await
        .ok()
        .expect("the service's capability closes the session");
        let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");

        assert_eq!(answer["txn_aborted"], txn.id().as_str());
        assert_eq!(
            txns.get(txn.id()).map(|record| record.state()),
            Some(summrise_core::TxnState::Aborted),
            "the service attached the same registry its MCP calls use"
        );
    }

    /// The default test door: the device's own, as the direct /mcp client arrives.
    fn holder() -> Holder {
        Holder::install()
    }

    /// One holder, written the way a door writes it.
    fn a_holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
        Holder {
            kind,
            token_id: token_id.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn a_session_records_the_goal_its_creator_declared() {
        let fixture = Fixture::new("session-goal");
        let creator = a_holder(HolderKind::Token, Some("srm_a"));
        fixture.advance(40);

        let id = fixture
            .registry
            .create(
                creator.clone(),
                Some("ship the spine"),
                CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("the session opens");

        assert_eq!(
            fixture.registry.holder_of(&id),
            Some(creator.clone()),
            "the session records the door that opened it"
        );
        let goal = fixture.registry.goal_of(&id).expect("the goal is recorded");
        assert_eq!(goal.text(), "ship the spine");
        assert_eq!(
            goal.by(),
            &creator,
            "the goal's author is the caller that declared it"
        );
        assert_eq!(goal.at_ms(), 1_040, "the device's clock stamps the claim");

        let listed = fixture.registry.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].holder, creator);
        assert_eq!(
            listed[0].goal.as_ref().map(Goal::text),
            Some("ship the spine"),
            "the list answers the goal beside its holder"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    #[tokio::test]
    async fn the_goal_is_written_by_its_creator_or_an_owner_door() {
        let fixture = Fixture::new("session-goal-author");
        let creator = a_holder(HolderKind::Token, Some("srm_a"));
        let id = fixture
            .registry
            .create(
                creator.clone(),
                None,
                CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("the session opens");

        let mine = fixture
            .registry
            .set_goal(&id, Some("keep the parser honest"), &creator, 20)
            .expect("the creator writes its own goal")
            .expect("a goal was set");
        assert_eq!(mine.by(), &creator);

        for owner in [
            a_holder(HolderKind::Install, None),
            a_holder(HolderKind::Panel, None),
        ] {
            let written = fixture
                .registry
                .set_goal(&id, Some("the owner's sentence"), &owner, 21)
                .expect("an Owner door writes the goal")
                .expect("a goal was set");
            assert_eq!(written.by(), &owner, "the author is the door that wrote it");
        }

        for other in [
            a_holder(HolderKind::Token, Some("srm_b")),
            a_holder(HolderKind::Console, Some("operator")),
            a_holder(HolderKind::Grant, None),
            a_holder(HolderKind::Mesh, None),
        ] {
            assert!(
                matches!(
                    fixture.registry.set_goal(&id, Some("not mine"), &other, 22),
                    Err(PtyError::NotGoalWriter { .. })
                ),
                "{:?} is neither the creator nor an Owner door",
                other.kind
            );
        }
        assert_eq!(
            fixture
                .registry
                .goal_of(&id)
                .map(|goal| goal.text().to_owned()),
            Some("the owner's sentence".to_owned()),
            "a refused write leaves the recorded goal untouched"
        );

        let unknown = SessionId::parse("session-99").expect("a well-formed id");
        assert!(matches!(
            fixture
                .registry
                .set_goal(&unknown, Some("nowhere"), &creator, 23),
            Err(PtyError::UnknownSession { .. })
        ));

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    #[tokio::test]
    async fn a_goal_that_is_not_one_sentence_is_refused() {
        let fixture = Fixture::new("session-goal-bounds");
        let creator = a_holder(HolderKind::Token, Some("srm_a"));
        let id = fixture
            .registry
            .create(
                creator.clone(),
                None,
                CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("the session opens");

        let too_long = "x".repeat(GOAL_MAX_CHARS + 1);
        for text in ["", "   ", "a\nb", too_long.as_str()] {
            assert!(
                matches!(
                    fixture.registry.set_goal(&id, Some(text), &creator, 20),
                    Err(PtyError::Goal(_))
                ),
                "{text:?} is not one sentence"
            );
        }
        assert!(
            fixture.registry.goal_of(&id).is_none(),
            "a refused goal writes nothing"
        );

        for text in ["", "a\nb", too_long.as_str()] {
            assert!(
                matches!(
                    fixture
                        .registry
                        .create(
                            creator.clone(),
                            Some(text),
                            CreateTarget::Pty { shell: None },
                            24,
                            80,
                        )
                        .await,
                    Err(PtyError::Goal(_))
                ),
                "{text:?} is refused before a session is opened"
            );
        }
        assert_eq!(
            fixture.registry.list().len(),
            1,
            "a refused goal opens no second session"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    #[tokio::test]
    async fn the_goal_clears_to_absence() {
        let fixture = Fixture::new("session-goal-clear");
        let creator = a_holder(HolderKind::Console, Some("operator"));
        let id = fixture
            .registry
            .create(
                creator.clone(),
                Some("first sentence"),
                CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("the session opens");

        let cleared = fixture
            .registry
            .set_goal(&id, None, &creator, 30)
            .expect("the creator clears its own goal");
        assert!(
            cleared.is_none(),
            "clearing answers absence, not a sentence"
        );
        assert!(fixture.registry.goal_of(&id).is_none());
        assert!(fixture.registry.list()[0].goal.is_none());
        assert_eq!(
            fixture.registry.holder_of(&id),
            Some(creator),
            "clearing the goal does not touch the holder"
        );

        assert!(
            fixture
                .registry
                .set_goal(&id, None, &a_holder(HolderKind::Panel, None), 31)
                .expect("an Owner door may clear an absent goal")
                .is_none(),
            "clearing an absent goal is a successful no-op"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    /// A pseudo-terminal pair standing in for a serial line.
    ///
    /// A pty is not a UART: it has no line speed, and on Linux the termios ioctl that would apply
    /// one is accepted as a no-op. That is why these tests need no hardware. `serialport` opens and
    /// configures a port in one call, so on a platform whose pty refuses the ioctl the create is a
    /// typed [`PtyError::Serial`] naming the path and the OS report — the tests below match that
    /// case explicitly rather than skipping, because a test that silently proves nothing is worse
    /// than one that says why it cannot run.
    #[cfg(target_os = "linux")]
    struct PtyLine {
        master: RawFd,
        slave: RawFd,
        path: PathBuf,
    }

    #[cfg(target_os = "linux")]
    impl PtyLine {
        fn new() -> PtyLine {
            let pair = nix::pty::openpty(None, None).expect("a pty pair is created");
            let path = nix::unistd::ttyname(pair.slave).expect("the pty slave has a path");
            PtyLine {
                master: pair.master,
                slave: pair.slave,
                path,
            }
        }

        /// The path `terminal.create` names as the serial port.
        fn port(&self) -> &str {
            self.path.to_str().expect("the pty path is UTF-8")
        }

        /// Write from the far end of the line, as the device under test would answer.
        fn write(&self, bytes: &[u8]) {
            nix::unistd::write(self.master, bytes).expect("the far end writes the line");
        }

        /// Read the far end until `marker` arrives or the test's deadline expires.
        fn read_until_marker(&self, marker: &str) -> String {
            let deadline = Instant::now() + MARKER_TIMEOUT;
            let mut text = String::new();
            while Instant::now() < deadline && !text.contains(marker) {
                let mut fds = [nix::poll::PollFd::new(
                    self.master,
                    nix::poll::PollFlags::POLLIN,
                )];
                match nix::poll::poll(&mut fds, 100) {
                    Ok(0) => continue,
                    Ok(_) => {}
                    Err(error) => panic!("polling the pty master: {error}"),
                }
                let mut buffer = [0u8; 256];
                let read = nix::unistd::read(self.master, &mut buffer)
                    .expect("the far end reads the line");
                text.push_str(&String::from_utf8_lossy(&buffer[..read]));
            }
            assert!(
                text.contains(marker),
                "the line carried {marker:?} to its far end within {MARKER_TIMEOUT:?}: {text:?}"
            );
            text
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for PtyLine {
        fn drop(&mut self) {
            let _ = nix::unistd::close(self.master);
            let _ = nix::unistd::close(self.slave);
        }
    }

    /// Read until `marker` appears or the deadline expires, returning everything accumulated.
    async fn read_until(registry: &PtyRegistry, id: &SessionId, marker: &str) -> String {
        let deadline = Instant::now() + MARKER_TIMEOUT;
        let mut cursor = 0;
        let mut text = String::new();
        while Instant::now() < deadline {
            let answer = registry.read(id, cursor).expect("a live session reads");
            if answer.cursor > cursor {
                text.push_str(&String::from_utf8_lossy(&answer.data));
                cursor = answer.cursor;
            }
            if text.contains(marker) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
    }

    /// Read a moving cursor until `marker` appears, stepping over the refusal a dropped cursor gets.
    ///
    /// A stream larger than the ring cannot be read from cursor 0: the earliest cursor moves while
    /// the client reads, so the client follows it exactly as a browser does.
    async fn read_until_after_drop(registry: &PtyRegistry, id: &SessionId, marker: &str) {
        let deadline = Instant::now() + MARKER_TIMEOUT;
        let mut cursor = 0u64;
        let mut text = String::new();
        while Instant::now() < deadline {
            match registry.read(id, cursor) {
                Ok(answer) => {
                    text.push_str(&String::from_utf8_lossy(&answer.data));
                    cursor = answer.cursor;
                }
                Err(PtyError::CursorTooOld { earliest, .. }) => cursor = earliest,
                Err(error) => panic!("a live session reads: {error}"),
            }
            if text.contains(marker) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}");
    }

    /// A command written with a bare LF runs on a Unix pty, and so does one written with a CRLF.
    ///
    /// The Unix pty has a line discipline, so both endings end a line and the shell runs what was
    /// written. The Windows console needs a CR to run a line, so the PTY writer normalizes there;
    /// this test is the guard that the normalization does not reach a Unix pty, and that the two
    /// endings a client may write both work.
    ///
    /// The markers are the shell's OUTPUT, not the text that was typed: `echo SUMMRISE$((6*7))`
    /// prints `SUMMRISE42` and never prints the text it was given, so the marker proves the shell
    /// ran the line rather than the pty echoing it.
    #[tokio::test]
    async fn a_line_ending_written_to_a_unix_pty_runs_the_command() {
        let fixture = Fixture::new("pty-line-endings");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");

        fixture
            .registry
            .write(&id, b"echo SUMMRISE$((6*7))\n")
            .await
            .expect("the command is written");
        let text = read_until(&fixture.registry, &id, "SUMMRISE42").await;
        assert!(
            text.contains("SUMMRISE42"),
            "a bare LF runs the command on a Unix pty: {text:?}"
        );

        fixture
            .registry
            .write(&id, b"echo CRLF$((6*7))\r\n")
            .await
            .expect("the command is written");
        let text = read_until(&fixture.registry, &id, "CRLF42").await;
        assert!(
            text.contains("CRLF42"),
            "a CRLF still runs the command on a Unix pty: {text:?}"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    /// Read until `marker` is followed by ASCII digits anywhere in the output.
    ///
    /// The echoed command contains the marker too (with `$$`/`$!` after it), and an interactive
    /// shell may print a prompt between the echo and the command's output. Neither position is a
    /// contract, so this scans for the first `marker<digits>` anywhere instead of anchoring on a
    /// line shape.
    async fn read_number(registry: &PtyRegistry, id: &SessionId, marker: &str) -> u32 {
        let deadline = Instant::now() + MARKER_TIMEOUT;
        let mut cursor = 0;
        let mut text = String::new();
        while Instant::now() < deadline {
            let answer = registry.read(id, cursor).expect("a live session reads");
            if answer.cursor > cursor {
                text.push_str(&String::from_utf8_lossy(&answer.data));
                cursor = answer.cursor;
            }
            if let Some(number) = number_after(&text, marker) {
                return number;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "{marker}<number> did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}"
        );
    }

    /// The first number written immediately after `marker` anywhere in `text`.
    fn number_after(text: &str, marker: &str) -> Option<u32> {
        let mut rest = text;
        while let Some(index) = rest.find(marker) {
            let after = &rest[index + marker.len()..];
            let digits: String = after
                .chars()
                .take_while(|character| character.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return digits.parse().ok();
            }
            rest = after;
        }
        None
    }

    #[tokio::test]
    async fn a_long_poll_wakes_when_new_output_arrives() {
        let fixture = Fixture::new("pty-long-poll");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        fixture
            .registry
            .write(&id, b"echo READY\n")
            .await
            .expect("the first command is written");
        let _ = read_until(&fixture.registry, &id, "READY").await;
        let cursor = fixture
            .registry
            .read(&id, 0)
            .expect("the session reads")
            .cursor;

        let writer = async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            fixture
                .registry
                .write(&id, b"echo WAKE\n")
                .await
                .expect("the second command is written");
        };
        let read = fixture
            .registry
            .read_wait(&id, cursor, Duration::from_secs(2));
        let (answer, ()) = tokio::join!(read, writer);
        let answer = answer.expect("the read returns");
        // The prompt can trail the marker, so the first wake may carry it rather than WAKE; what
        // this test pins is that the read parked and returned new output promptly, not empty after
        // the full two seconds.
        assert!(
            !answer.data.is_empty(),
            "the wait returned the new output: {:?}",
            String::from_utf8_lossy(&answer.data)
        );
        assert!(answer.cursor > cursor);
    }

    /// **A READ WAITING FOR THE FEED MUST NOT HOLD THE REGISTRY.**
    ///
    /// A flooding line's reader holds its session's output lock on every chunk it appends. A read
    /// that takes the registry lock and then waits for that ring turns one busy line into every
    /// other terminal call timing out. This test fills a large retained tail, holds the ring as the
    /// feed does, parks a read on it, and proves the read is parked *and* the registry is free —
    /// the two facts that let another call (a `list`, a `create`, a `write`) run meanwhile.
    #[tokio::test]
    async fn a_read_waits_for_the_feed_without_holding_the_registry() {
        let fixture = Fixture::with_limits(
            "read-lock-scope",
            Limits {
                buffer_bytes: 256 * 1024,
                ..Limits::default()
            },
        );
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        // The read stamps the session's idle clock when it starts; a different value names the
        // moment it is past the registry lock.
        fixture.advance(4_000);
        let output = {
            let sessions = lock(&fixture.registry.sessions);
            Arc::clone(&sessions.get(&id).expect("the session is live").output)
        };
        // A large retained tail, as a flooded feed leaves it.
        {
            let mut output = lock(&output);
            output.push(&vec![b'x'; 200 * 1024]);
        }
        let start = lock(&output).ring.earliest();
        let held = lock(&output);
        std::thread::scope(|scope| {
            let registry = &fixture.registry;
            let read_id = id.clone();
            let (started_tx, started) = std::sync::mpsc::channel();
            let (done_tx, done) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let _ = started_tx.send(());
                let answer = registry.read(&read_id, start);
                // The receiver is dropped if an assertion above fails; the read still returns.
                let _ = done_tx.send(answer);
            });
            started.recv().expect("the read thread started");

            let mut parked = false;
            let mut registry_free = true;
            let mut blocked = 0;
            for _ in 0..1_000 {
                match registry.sessions.try_lock() {
                    Ok(sessions) => {
                        blocked = 0;
                        if sessions
                            .get(&id)
                            .is_some_and(|session| session.last_active_ms == 5_000)
                        {
                            parked = true;
                            break;
                        }
                        drop(sessions);
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        blocked += 1;
                        if blocked > 200 {
                            // Two hundred milliseconds is far longer than any chunk append; a
                            // sustained hold is the lock order this test exists to forbid.
                            registry_free = false;
                            break;
                        }
                    }
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        panic!("the registry lock is poisoned")
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                registry_free,
                "a read waiting for the feed held the registry, so every other terminal call waits too"
            );
            assert!(
                parked,
                "the read reached the ring lock (the session's activity was stamped)"
            );

            // Releasing the feed's chunk lets the parked read finish. It copies the retained tail
            // and returns; it does not wait for the line to produce more output.
            drop(held);
            let answer = done
                .recv_timeout(Duration::from_secs(5))
                .expect("the parked read returns once the feed releases its chunk");
            let answer = answer.expect("the retained ring reads");
            assert!(
                answer.data.len() >= 200 * 1024,
                "the read copied the large retained tail: {} bytes",
                answer.data.len()
            );
            assert_eq!(
                answer.cursor - start,
                answer.data.len() as u64,
                "the cursor advances by exactly the bytes the answer carried"
            );
        });
    }

    /// A page is the oldest retained bytes, and its cursor advances by exactly what it carried;
    /// paging the whole ring reconstructs the no-limit answer byte for byte.
    #[tokio::test]
    async fn a_limited_read_pages_the_ring_and_a_read_without_a_limit_returns_it_whole() {
        let fixture = Fixture::new("read-pages");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        // `PAGE-END-42` is computed by the shell, so the pty's echo of the command (which carries
        // `PAGE-END-%s` and `$((6*7))`) cannot satisfy the wait; the trailing sleep keeps the
        // prompt out of the ring while the pages are read.
        fixture
            .registry
            .write(
                &id,
                b"i=0; while [ $i -lt 4000 ]; do printf 'PAGE-%04d\\n' \"$i\"; i=$((i+1)); done; printf 'PAGE-END-%s\\n' \"$((6*7))\"; sleep 30\n",
            )
            .await
            .expect("the print command is written");
        let _ = read_until(&fixture.registry, &id, "PAGE-END-42").await;
        let whole = fixture
            .registry
            .read(&id, 0)
            .expect("the retained ring reads");
        assert!(
            whole.data.len() > 40_000,
            "the ring holds the whole print: {} bytes",
            whole.data.len()
        );
        let start = whole.cursor - whole.data.len() as u64;

        let mut cursor = start;
        let mut paged = Vec::new();
        loop {
            let page = fixture
                .registry
                .read_with_limit(&id, cursor, Some(4_096))
                .expect("a page reads");
            assert!(
                page.data.len() <= 4_096,
                "a page is capped: {} bytes",
                page.data.len()
            );
            assert_eq!(
                page.cursor,
                cursor + page.data.len() as u64,
                "the page's cursor advances by its bytes"
            );
            if page.data.is_empty() {
                break;
            }
            paged.extend_from_slice(&page.data);
            cursor = page.cursor;
        }
        assert_eq!(
            paged, whole.data,
            "the pages are exactly the whole ring, oldest first"
        );
        assert_eq!(cursor, whole.cursor, "paging ends at the stream end");

        // No limit is unchanged: `read_with_limit(.., None)` and `read` both answer the whole
        // retained tail with the stream-end cursor.
        let unlimited = fixture
            .registry
            .read_with_limit(&id, start, None)
            .expect("a no-limit read");
        assert_eq!(unlimited.data, whole.data, "no limit is the whole tail");
        assert_eq!(unlimited.cursor, whole.cursor);
        let plain = fixture
            .registry
            .read(&id, start)
            .expect("read is the no-limit form");
        assert_eq!(plain.data, whole.data);
        assert_eq!(plain.cursor, whole.cursor);
    }

    /// A page does not soften a refusal: a cursor the ring dropped is still refused with the same
    /// sentence, and the retained start it names is readable in pages.
    #[tokio::test]
    async fn a_limited_read_still_refuses_a_cursor_the_ring_dropped() {
        let fixture = Fixture::new("read-too-old");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        fixture
            .registry
            .write(
                &id,
                b"yes | head -c 1200000; printf 'BIG-END-%s\\n' \"$((6*7))\"; sleep 30\n",
            )
            .await
            .expect("the flood command is written");
        read_until_after_drop(&fixture.registry, &id, "BIG-END-42").await;

        let refused = fixture.registry.read_with_limit(&id, 0, Some(4_096));
        let earliest = match refused {
            Err(PtyError::CursorTooOld {
                cursor: 0,
                earliest,
            }) => earliest,
            other => panic!(
                "a dropped cursor is refused with the earliest retained cursor, limit or not: {other:?}"
            ),
        };
        assert!(
            earliest > 0,
            "the ring dropped the beginning of a 1.2 MB stream"
        );
        let page = fixture
            .registry
            .read_with_limit(&id, earliest, Some(4_096))
            .expect("the retained start reads");
        assert_eq!(page.data.len(), 4_096);
        assert_eq!(page.cursor, earliest + 4_096);

        // The long-poll form refuses identically before it would ever park.
        let waited = fixture
            .registry
            .read_wait_with_limit(&id, 0, Duration::from_secs(2), Some(4_096))
            .await;
        assert!(
            matches!(
                waited,
                Err(PtyError::CursorTooOld {
                    cursor: 0,
                    earliest: refused_at
                }) if refused_at == earliest
            ),
            "a long poll with a limit is the same refusal: {waited:?}"
        );
    }

    #[tokio::test]
    async fn a_shell_answers_a_marker_and_the_cursor_resumes() {
        let fixture = Fixture::new("pty-round-trip");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        let info = &fixture.registry.list()[0];
        assert_eq!(info.shell, "/bin/sh");
        assert_eq!(info.kind, Kind::Pty, "the list names the session's kind");
        assert_eq!(
            info.started_at_ms, 1_000,
            "the list names when the session started"
        );

        // The command's text does not contain its output (`SUMMRISE$((6*7))`), so the marker proves
        // the shell executed it rather than the PTY echoing it. The prompt is not part of the marker.
        fixture
            .registry
            .write(&id, b"echo SUMMRISE$((6*7))\n")
            .await
            .expect("the command is written");
        let text = read_until(&fixture.registry, &id, "SUMMRISE42").await;
        assert!(
            text.contains("SUMMRISE42"),
            "the shell's output is the session's output: {text:?}"
        );

        // The cursor is a resume token: reading from an old cursor returns the retained tail again,
        // and reading from the newest cursor returns nothing new.
        let all = fixture
            .registry
            .read(&id, 0)
            .expect("the retained output is readable from the start");
        assert!(String::from_utf8_lossy(&all.data).contains("SUMMRISE42"));
        let end = all.cursor;
        let empty = fixture.registry.read(&id, end).expect("a caught-up read");
        assert!(empty.data.is_empty());
        assert_eq!(empty.cursor, end);

        fixture
            .registry
            .resize(&id, 40, 120)
            .await
            .expect("a live session resizes");
        assert_eq!(fixture.registry.list()[0].rows, 40);
        assert_eq!(fixture.registry.list()[0].cols, 120);

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");

        assert!(matches!(
            fixture.registry.read(&id, end),
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(matches!(
            fixture.registry.write(&id, b"x").await,
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(matches!(
            fixture.registry.resize(&id, 20, 20).await,
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(matches!(
            fixture.registry.close(&id).await,
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(
            fixture.registry.list().is_empty(),
            "a closed session is not listed"
        );
    }

    /// A shell that exits naturally is reported once, with the child's own exit facts.
    #[tokio::test]
    async fn a_natural_exit_reports_the_code_and_keeps_the_output() {
        let fixture = Fixture::new("pty-natural-exit-facts");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        let live = fixture.registry.read(&id, 0).expect("a live session reads");
        assert!(live.alive, "a session that is running says so");
        assert_eq!(live.end.exit_code, None, "a running child has no exit code");

        fixture
            .registry
            .write(&id, b"echo BYE-SESSION-END\nexit 7\n")
            .await
            .expect("the marker and the exit are written");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ended = fixture
            .registry
            .read(&id, 0)
            .expect("the session reads while it ends");
        while ended.alive && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
            ended = fixture
                .registry
                .read(&id, 0)
                .expect("the ended session still reads");
        }
        assert!(!ended.alive, "the reader saw the shell exit");
        let printed = String::from_utf8_lossy(&ended.data);
        assert!(
            printed.contains("BYE-SESSION-END"),
            "the retained output outlives the shell: {printed:?}"
        );
        assert_eq!(
            ended.end.exit_code,
            Some(7),
            "the child's own exit code is reported"
        );

        let second = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a second shell starts");
        let running = fixture
            .registry
            .read(&second, 0)
            .expect("the running session reads");
        assert!(running.alive, "a session that is still running says alive");
        assert_eq!(
            running.end.exit_code, None,
            "a live session does not borrow the ended one's code"
        );
    }

    /// A shell killed by a signal is reported as a signal, not with an invented exit code.
    #[tokio::test]
    async fn a_signal_death_is_reported_as_a_signal() {
        let fixture = Fixture::new("pty-signal-exit-facts");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");

        fixture
            .registry
            .write(&id, b"kill -KILL $$\n")
            .await
            .expect("the signal is sent to the shell");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ended = fixture
            .registry
            .read(&id, 0)
            .expect("the session reads while it ends");
        while ended.alive && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
            ended = fixture
                .registry
                .read(&id, 0)
                .expect("the ended session still reads");
        }
        assert!(!ended.alive, "the reader saw the shell die");
        assert_eq!(
            ended.end.exit_code, None,
            "a signal death is not an exit code, and the crate's synthetic 1 must not be reported"
        );
        assert!(
            ended.end.signal.is_some(),
            "the signal that ended the child is reported: {:?}",
            ended.end.signal
        );
    }

    #[tokio::test]
    async fn the_list_reports_the_kind_and_the_creation_time() {
        let fixture = Fixture::new("pty-list-shape");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");

        // Activity moves the idle clock but not the creation time: the list's started_at_ms is the
        // moment the session was made, not the moment it was last used.
        fixture.advance(7_000);
        fixture.registry.read(&id, 0).expect("a live session reads");

        let info = &fixture.registry.list()[0];
        assert_eq!(info.id, id);
        assert_eq!(info.kind, Kind::Pty);
        assert_eq!(
            info.started_at_ms, 1_000,
            "reading a session does not move its creation time"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    #[test]
    fn a_kind_this_build_cannot_create_is_a_typed_refusal() {
        let fixture = Fixture::new("pty-unsupported-kind");
        let error = Kind::parse("telnet").expect_err("telnet is not a session kind");

        match &error {
            PtyError::UnsupportedKind { kind, supported } => {
                assert_eq!(kind, "telnet", "the refusal names the kind it was given");
                assert!(
                    supported.contains("pty")
                        && supported.contains("ssh")
                        && supported.contains("serial"),
                    "the refusal names every supported kind: {supported}"
                );
            }
            other => panic!("an unsupported kind is a typed refusal, not {other:?}"),
        }
        let text = error.to_string();
        assert!(text.contains("not supported"), "{text}");
        assert!(
            text.contains("pty") && text.contains("ssh") && text.contains("serial"),
            "the refusal names what is supported: {text}"
        );
        assert!(
            fixture.registry.list().is_empty(),
            "a refused create publishes no session"
        );
        assert_eq!(Kind::parse("ssh").expect("ssh is supported"), Kind::Ssh);
        assert_eq!(
            Kind::parse("serial").expect("serial is supported"),
            Kind::Serial
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_serial_session_round_trips_through_a_pseudo_terminal() {
        let fixture = Fixture::new("serial-round-trip");
        let line = PtyLine::new();
        let port = line.port().to_owned();

        let opened = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new(&port)),
                24,
                80,
            )
            .await;
        let id = match opened {
            Ok(id) => id,
            Err(PtyError::Serial {
                port: refused,
                message,
            }) => panic!(
                "serialport refused to configure the pty at {refused}: {message} \
                 (a pty is not a UART; this test needs a platform whose pty accepts the termios ioctl)"
            ),
            Err(other) => panic!("a serial session opens on the pty slave: {other}"),
        };

        let info = &fixture.registry.list()[0];
        assert_eq!(info.kind, Kind::Serial, "the list names the serial kind");
        assert_eq!(info.shell, port, "the list names the port it opened");
        assert_eq!(info.pid, None, "a serial session is not a child process");
        assert!(info.alive, "a freshly opened serial line is alive");

        let row = fixture
            .saved_sessions()
            .into_iter()
            .find(|row| row.id == id.as_str())
            .expect("the live serial session is in the state document");
        assert_eq!(row.kind, SessionKind::Serial);
        assert_eq!(row.state, SessionState::Attached);

        // Device -> line: write on the session, read at the far end of the pty.
        fixture
            .registry
            .write(&id, b"SUMMRISE-DOWN\n")
            .await
            .expect("the bytes go to the line");
        line.read_until_marker("SUMMRISE-DOWN");

        // Line -> device: write at the far end, read through the session's ring.
        line.write(b"SUMMRISE-UP\n");
        let text = read_until(&fixture.registry, &id, "SUMMRISE-UP").await;
        assert!(
            text.contains("SUMMRISE-UP"),
            "the line's answer is the session's output: {text:?}"
        );

        // A serial line has no window: resizing it succeeds as a no-op, so a client that resizes
        // every session uniformly does not have to special-case serial.
        fixture
            .registry
            .resize(&id, 40, 120)
            .await
            .expect("a serial resize is a successful no-op");
        assert_eq!(
            fixture.registry.list()[0].kind,
            Kind::Serial,
            "the no-op did not turn the session into another kind"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the serial session closes");
        assert!(
            fixture.registry.list().is_empty(),
            "a closed serial session is not listed"
        );
        assert!(
            matches!(
                fixture.registry.read(&id, 0),
                Err(PtyError::UnknownSession { .. })
            ),
            "a closed serial session cannot be read"
        );
        assert!(
            matches!(
                fixture.registry.write(&id, b"x").await,
                Err(PtyError::UnknownSession { .. })
            ),
            "a closed serial session cannot be written"
        );
        assert!(
            fixture.saved_sessions().is_empty(),
            "a closed serial session's state row is gone"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_missing_serial_port_is_a_typed_refusal_naming_it() {
        let fixture = Fixture::new("serial-missing-port");
        let missing = fixture._dir.join("no-such-serial-port");
        assert!(!missing.exists(), "the fixture path is genuinely absent");
        let port = missing.to_str().expect("the fixture path is UTF-8");

        let error = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new(port)),
                24,
                80,
            )
            .await
            .expect_err("there is no device at that path");

        match &error {
            PtyError::Serial {
                port: refused,
                message,
            } => {
                assert_eq!(refused, port, "the refusal names the port it tried");
                assert!(
                    !message.is_empty(),
                    "the refusal keeps the OS report instead of replacing it"
                );
                let message = message.to_lowercase();
                assert!(
                    message.contains("no such file") || message.contains("not found"),
                    "the OS says the path does not exist: {message}"
                );
            }
            other => panic!("a missing port is the typed serial refusal, not {other:?}"),
        }
        let text = error.to_string();
        assert!(
            text.contains(port),
            "the rendered refusal names the port: {text}"
        );
        assert!(
            fixture.registry.list().is_empty(),
            "a refused create publishes no session"
        );
        assert!(
            fixture.saved_sessions().is_empty(),
            "a refused create publishes no state row"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_second_create_on_a_held_serial_port_is_refused_and_close_releases_it() {
        let fixture = Fixture::new("serial-port-busy");
        let line = PtyLine::new();
        let port = line.port();
        let first = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new(port)),
                24,
                80,
            )
            .await
            .expect("the first session opens the port");

        let refused = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new(port)),
                24,
                80,
            )
            .await
            .expect_err("the port already has a session");
        match &refused {
            PtyError::PortBusy {
                port: refused_port,
                holder,
            } => {
                assert_eq!(refused_port, port, "the refusal names the port it tried");
                assert_eq!(
                    holder,
                    first.as_str(),
                    "the refusal names the session that holds it"
                );
            }
            other => panic!("a held port is the typed busy refusal, not {other:?}"),
        }
        let text = refused.to_string();
        assert!(
            text.contains(port) && text.contains(first.as_str()),
            "the rendered refusal names the port and its holder: {text}"
        );
        assert_eq!(
            fixture.registry.list().len(),
            1,
            "the refused create did not publish a second session"
        );
        assert_eq!(
            fixture.registry.list()[0].id,
            first,
            "the first session still holds the port"
        );
        assert!(
            fixture
                .saved_sessions()
                .iter()
                .filter(|row| row.kind == SessionKind::Serial)
                .count()
                == 1,
            "the refused create wrote no second state row: {:?}",
            fixture.saved_sessions()
        );

        // The claim follows the session: close releases it and the same port opens again.
        fixture
            .registry
            .close(&first)
            .await
            .expect("the holder closes");
        let second = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new(port)),
                24,
                80,
            )
            .await
            .expect("the closed port is free again");
        assert_ne!(second, first, "the second session has its own id");
        fixture
            .registry
            .close(&second)
            .await
            .expect("the second session closes");
    }

    #[test]
    fn serial_framing_the_build_does_not_support_is_refused_not_defaulted() {
        // A typo in a wire format must not open a port with the default and corrupt every frame.
        let target = SerialTarget {
            data_bits: 9,
            ..SerialTarget::new("/dev/null")
        };
        match validate_serial(&target) {
            Err(PtyError::SerialConfig {
                field,
                value,
                accepted,
            }) => {
                assert_eq!(field, "data_bits");
                assert_eq!(value, "9");
                assert!(accepted.contains('8'), "{accepted}");
            }
            other => panic!("data_bits 9 is a typed refusal, not {other:?}"),
        }

        let target = SerialTarget {
            stop_bits: 3,
            ..SerialTarget::new("/dev/null")
        };
        assert!(
            matches!(
                validate_serial(&target),
                Err(PtyError::SerialConfig {
                    field: "stop_bits",
                    ..
                })
            ),
            "stop bits 3 is refused"
        );

        let target = SerialTarget {
            baud: 0,
            ..SerialTarget::new("/dev/null")
        };
        assert!(
            matches!(
                validate_serial(&target),
                Err(PtyError::SerialConfig { field: "baud", .. })
            ),
            "a zero baud rate is refused"
        );

        match Parity::parse("MARK") {
            Err(PtyError::SerialConfig {
                field,
                value,
                accepted,
            }) => {
                assert_eq!(field, "parity");
                assert_eq!(value, "MARK", "the refusal keeps the value it was given");
                assert!(
                    accepted.contains("odd") && accepted.contains("none"),
                    "{accepted}"
                );
            }
            other => panic!("parity MARK is a typed refusal, not {other:?}"),
        }
        // The old agent's spelling is case-insensitive; the wire's lowercase form is accepted too.
        assert_eq!(
            Parity::parse("EVEN").expect("parity is case-insensitive"),
            Parity::Even
        );
        assert_eq!(
            Parity::parse("none").expect("no parity is the default"),
            Parity::None
        );

        validate_serial(&SerialTarget::new("/dev/null")).expect("115200 8N1 is accepted");
    }

    /// A lock that is still dying is waited out, not reported as a busy port.
    ///
    /// `flock` belongs to the open file description and `fork` copies the descriptor table, so a
    /// child forked while a session held the port keeps that description — and its lock — until it
    /// execs, because `O_CLOEXEC` acts at exec and not at fork. Another capability's child (a PTY
    /// shell, a `runs.exec`) forked in that window keeps a just-closed port locked for
    /// milliseconds, and the operator must not be told the port is busy.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_lock_that_is_still_dying_is_waited_out() {
        let fixture = Fixture::new("serial-dying-lock");
        let line = PtyLine::new();
        // The dying holder: an exclusive lock on the port that a concurrent close has not released
        // yet.
        let holder = open_serial(
            line.port(),
            115_200,
            DataBits::Eight,
            SerialParity::None,
            StopBits::One,
        )
        .expect("the holder takes the lock");
        let released = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            drop(holder);
        });

        let session = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Serial(SerialTarget::new(line.port())),
                24,
                80,
            )
            .await
            .expect("the create waits out the lock instead of refusing a free port");
        released.await.expect("the holder drops");
        fixture
            .registry
            .close(&session)
            .await
            .expect("the session closes");
    }

    /// A port another program really holds is still refused, after a bounded wait.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_port_held_for_longer_than_the_patience_is_still_refused() {
        let fixture = Fixture::new("serial-held-long");
        let line = PtyLine::new();
        let _holder = open_serial(
            line.port(),
            115_200,
            DataBits::Eight,
            SerialParity::None,
            StopBits::One,
        )
        .expect("the holder takes the lock");

        let started = Instant::now();
        let error = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Serial(SerialTarget::new(line.port())),
                24,
                80,
            )
            .await
            .expect_err("a port another holder keeps is still refused");
        let waited = started.elapsed();
        assert!(
            matches!(error, PtyError::Serial { .. }),
            "the refusal is the serial open's own: {error}"
        );
        assert!(
            waited >= SERIAL_LOCK_PATIENCE,
            "the wait is the bounded patience, not an instant refusal: {waited:?}"
        );
        assert!(
            waited < SERIAL_LOCK_PATIENCE * 4,
            "and it does not outlast the bound: {waited:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_sweeper_closes_an_idle_serial_session() {
        let fixture = Fixture::new("serial-sweeper");
        let line = PtyLine::new();
        let id = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Serial(SerialTarget::new(line.port())),
                24,
                80,
            )
            .await
            .expect("a serial session opens");

        fixture.advance(IDLE_TIMEOUT_MS - 1);
        fixture.registry.sweep_idle().await;
        assert_eq!(
            fixture.registry.list().len(),
            1,
            "one millisecond short of the timeout is not idle"
        );

        fixture.advance(1);
        fixture.registry.sweep_idle().await;
        assert!(
            fixture.registry.list().is_empty(),
            "the idle serial session is closed by the same sweeper"
        );
        assert!(matches!(
            fixture.registry.read(&id, 0),
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(
            fixture
                .saved_sessions()
                .iter()
                .all(|row| row.id != id.as_str()),
            "the swept serial session's state row is gone: {:?}",
            fixture.saved_sessions()
        );

        // The sweep released the port's claim too, not just its session row.
        let again = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Serial(SerialTarget::new(line.port())),
                24,
                80,
            )
            .await
            .expect("the swept port is free again");
        fixture
            .registry
            .close(&again)
            .await
            .expect("the reopened session closes");
    }

    #[tokio::test]
    async fn the_seventeenth_live_session_is_refused() {
        let fixture = Fixture::new("pty-cap");
        let mut created = Vec::new();
        for index in 0..MAX_SESSIONS {
            let id = fixture
                .registry
                .create(
                    holder(),
                    None,
                    CreateTarget::Pty {
                        shell: Some("/bin/sh"),
                    },
                    24,
                    80,
                )
                .await
                .unwrap_or_else(|error| panic!("session {index}: {error}"));
            created.push(id);
        }
        assert_eq!(fixture.registry.list().len(), MAX_SESSIONS);

        let refused = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect_err("the cap is enforced before a process is spawned");
        assert!(
            matches!(refused, PtyError::TooManySessions { max: MAX_SESSIONS }),
            "{refused}"
        );
        // The cap is the registry's, not the PTY's: a serial create is refused before the port is
        // named, let alone opened.
        let refused_serial = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Serial(SerialTarget::new("/dev/no-such-serial-port")),
                24,
                80,
            )
            .await
            .expect_err("the cap applies to every session kind");
        assert!(
            matches!(
                refused_serial,
                PtyError::TooManySessions { max: MAX_SESSIONS }
            ),
            "{refused_serial}"
        );
        assert_eq!(
            fixture.registry.list().len(),
            MAX_SESSIONS,
            "the refused create added nothing"
        );

        for id in created {
            fixture
                .registry
                .close(&id)
                .await
                .expect("the session closes");
        }
    }

    #[tokio::test]
    async fn the_sweeper_closes_a_session_idle_for_the_timeout() {
        let fixture = Fixture::new("pty-sweeper");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");

        fixture.advance(IDLE_TIMEOUT_MS - 1);
        fixture.registry.sweep_idle().await;
        assert_eq!(
            fixture.registry.list().len(),
            1,
            "one millisecond short of the timeout is not idle"
        );

        fixture.advance(1);
        fixture.registry.sweep_idle().await;
        assert!(
            fixture.registry.list().is_empty(),
            "the idle session is closed"
        );
        assert!(matches!(
            fixture.registry.read(&id, 0),
            Err(PtyError::UnknownSession { .. })
        ));
        assert!(
            fixture
                .saved_sessions()
                .iter()
                .all(|row| row.id != id.as_str()),
            "the swept session's state row is gone: {:?}",
            fixture.saved_sessions()
        );
    }

    #[tokio::test]
    async fn the_state_document_lists_a_live_session_and_forgets_it_on_close() {
        let fixture = Fixture::new("pty-state");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");

        let rows = fixture.saved_sessions();
        let row = rows
            .iter()
            .find(|row| row.id == id.as_str())
            .unwrap_or_else(|| panic!("the live session is in the state document: {rows:?}"));
        assert_eq!(row.kind, SessionKind::Pty);
        assert_eq!(row.state, SessionState::Attached);

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
        assert!(
            fixture
                .saved_sessions()
                .iter()
                .all(|row| row.id != id.as_str()),
            "a closed session is not in the state document"
        );
    }

    #[test]
    fn an_empty_shell_names_the_platform_default() {
        // A pure test: the default program is the platform's, and spawning it would only add an
        // environment assumption (a runner without `bash`) to a rule about argument resolution.
        assert_eq!(resolve_shell(None), default_shell());
        assert_eq!(resolve_shell(Some("")), default_shell());
        assert_eq!(resolve_shell(Some("/bin/sh")), "/bin/sh");
    }

    #[tokio::test]
    async fn a_closed_id_is_never_reused() {
        let fixture = Fixture::new("pty-id-reuse");
        let first = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("the first shell starts");
        fixture
            .registry
            .close(&first)
            .await
            .expect("the first session closes");
        let second = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("the second shell starts");

        assert_ne!(second, first, "an id names one session for all time");
        assert!(matches!(
            fixture.registry.read(&first, 0),
            Err(PtyError::UnknownSession { .. })
        ));
    }

    #[tokio::test]
    async fn reconcile_removes_rows_left_by_a_dead_process() {
        let fixture = Fixture::new("pty-reconcile");
        let mut state = fixture.store.load().expect("the fixture state loads");
        state.sessions.push(SessionRow {
            id: "session-999".to_owned(),
            kind: SessionKind::Pty,
            state: SessionState::Attached,
        });
        state.sessions.push(SessionRow {
            id: "ssh-1".to_owned(),
            kind: SessionKind::Ssh,
            state: SessionState::Attached,
        });
        state.sessions.push(SessionRow {
            id: "serial-1".to_owned(),
            kind: SessionKind::Serial,
            state: SessionState::Attached,
        });
        fixture.store.save(&state).expect("the stale state saves");

        fixture.registry.reconcile_state().await;

        let rows = fixture.saved_sessions();
        assert!(
            rows.iter().all(|row| row.id != "session-999"),
            "a pty row no live registry owns is a dead run's: {rows:?}"
        );
        assert!(
            rows.iter().all(|row| row.id != "ssh-1"),
            "an ssh row is this registry's to reconcile too: {rows:?}"
        );
        assert!(
            rows.iter().all(|row| row.id != "serial-1"),
            "a serial row is this registry's to reconcile too now that it owns serial sessions: {rows:?}"
        );
    }

    #[tokio::test]
    async fn dropping_the_registry_kills_the_child() {
        let fixture = Fixture::new("pty-drop");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        fixture
            .registry
            .write(&id, b"echo PID=$$\n")
            .await
            .expect("the command is written");
        // The echoed command contains `PID=$$` too; the number parser skips it and finds the
        // output's `PID=<digits>` wherever an interactive shell put its prompt.
        let pid = read_number(&fixture.registry, &id, "PID=").await;

        drop(fixture);

        assert!(
            wait_until_dead(pid, Duration::from_secs(10)).await,
            "the registry drop left process {pid} running"
        );
    }

    // Linux: the test proves the shell is stopped through `/proc/<pid>/stat`. The capability's
    // bound itself is portable; the observation is not.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_write_to_a_stopped_shell_is_bounded_without_wedging_the_registry() {
        let fixture = Fixture::with_limits(
            "pty-write-timeout",
            Limits {
                write_timeout_ms: 250,
                ..Limits::default()
            },
        );
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        let pid = fixture.registry.list()[0].pid.expect("the child has a pid");
        kill(Pid::from_raw(pid as i32), Signal::SIGSTOP).expect("the shell is stopped");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .expect("the stopped child's stat is readable");
        let state = state
            .rsplit_once(')')
            .expect("a stat line has a comm")
            .1
            .split_whitespace()
            .next()
            .expect("a stat line has a state");
        assert_eq!(state, "T", "the shell is stopped before the write");

        // The stopped shell may absorb the 1 MiB through the PTY's buffered input path before the
        // bound, or the bound may fire first. Both outcomes satisfy the capability; what must never
        // happen is a call that hangs, so the whole pair is wrapped in a wall-clock deadline.
        let payload = vec![b'x'; MAX_INPUT_BYTES];
        let started = Instant::now();
        // `join!` polls the first future far enough to take the gate and spawn its blocking task,
        // then polls the second, which either fails fast or follows a first write that already
        // finished.
        let pair = tokio::time::timeout(Duration::from_secs(6), async {
            let first = fixture.registry.write(&id, &payload);
            let second = fixture.registry.write(&id, b"y");
            tokio::join!(first, second)
        })
        .await
        .expect("a stalled write must return, not hang");
        let (first, second) = pair;
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "the call is bounded, not tied to the shell's throughput: {:?}",
            started.elapsed()
        );

        match first {
            Ok(written) => assert_eq!(
                written, MAX_INPUT_BYTES,
                "a completed write reports every byte it accepted"
            ),
            Err(PtyError::WriteTimeout {
                id: timed_out,
                timeout_ms,
            }) => {
                assert_eq!(timed_out, id.as_str(), "the timeout names the session");
                assert_eq!(timeout_ms, 250, "the timeout reports the configured bound");
            }
            Err(other) => panic!(
                "a stopped shell must either absorb the write or return the typed timeout: {other}"
            ),
        }
        match second {
            Ok(written) => assert_eq!(written, 1, "the second write followed the first"),
            Err(PtyError::WriteBusy { id: busy }) => {
                assert_eq!(busy, id.as_str(), "the busy refusal names the session");
            }
            Err(other) => panic!("the second write must be bounded, not hang: {other}"),
        }

        // The registry is still usable while a blocking task is parked: its map lock is not the
        // writer's lock.
        assert_eq!(fixture.registry.list().len(), 1);

        // Resume the shell so any parked task can finish, then close the session.
        kill(Pid::from_raw(pid as i32), Signal::SIGCONT).expect("the shell resumes");
        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }

    // Linux: the session scan that reaches a background job in its own process group is the Linux
    // `/proc` implementation. On other Unix only the process group can be signalled, which is the
    // documented limitation of the fallback, so this test would fail there by design.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closing_a_session_kills_a_background_job_in_its_own_process_group() {
        let fixture = Fixture::new("pty-descendants");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        let shell = fixture.registry.list()[0].pid.expect("the child has a pid");
        fixture
            .registry
            .write(&id, b"sleep 30 & echo BG=$!\n")
            .await
            .expect("the background job starts");
        // The echoed command contains `BG=$!` too; the number parser skips it and finds the
        // output's `BG=<digits>` wherever an interactive shell put its prompt.
        let background = read_number(&fixture.registry, &id, "BG=").await as i32;

        assert!(
            kill(Pid::from_raw(background), None::<Signal>).is_ok(),
            "the background job is running before the close"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");

        assert!(
            wait_until_dead(background as u32, Duration::from_secs(3)).await,
            "the background job {background} survived close of session {} (shell {shell})",
            id.as_str()
        );
        assert!(
            wait_until_dead(shell, Duration::from_secs(3)).await,
            "the direct child {shell} survived close of session {}",
            id.as_str()
        );
    }

    // Linux: the zombie is observed through `/proc/<pid>/stat`. The close path itself is Unix; the
    // observation is Linux.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closing_after_a_natural_shell_exit_closes_its_background_jobs() {
        let fixture = Fixture::new("pty-natural-exit");
        let id = fixture
            .registry
            .create(
                holder(),
                None,
                CreateTarget::Pty {
                    shell: Some("/bin/sh"),
                },
                24,
                80,
            )
            .await
            .expect("a shell starts");
        let shell = fixture.registry.list()[0].pid.expect("the child has a pid");
        fixture
            .registry
            .write(&id, b"sleep 30 & echo BG=$!\n")
            .await
            .expect("the background job starts");
        let background = read_number(&fixture.registry, &id, "BG=").await as i32;
        assert!(
            kill(Pid::from_raw(background), None::<Signal>).is_ok(),
            "the background job is running before the shell exits"
        );

        fixture
            .registry
            .write(&id, b"exit\n")
            .await
            .expect("the exit command is written");

        // The background job still holds the PTY slave, so the reader does not see EOF; the shell is
        // a zombie until close. That is the state `try_wait` must reap, and the pid is still ours at
        // that point, so close can kill the session's other members.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut zombie = false;
        while Instant::now() < deadline {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{shell}/stat")) {
                let state = stat
                    .rsplit_once(')')
                    .and_then(|(_, fields)| fields.split_whitespace().next());
                if state == Some("Z") {
                    zombie = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(zombie, "the shell exited and waits to be reaped");
        assert!(
            process_is_dead(shell),
            "a zombie answers kill(0) but is not running"
        );

        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");

        assert!(
            wait_until_dead(background as u32, Duration::from_secs(3)).await,
            "the background job {background} survived close after the shell exited"
        );
    }

    #[test]
    fn the_ring_keeps_the_newest_cap_bytes_and_refuses_lost_cursors() {
        let mut ring = Ring::new(8);
        ring.append(b"0123456789");

        assert_eq!(ring.total(), 10);
        assert_eq!(ring.earliest(), 2);
        assert!(
            matches!(
                ring.read_from(0, None),
                Err(PtyError::CursorTooOld {
                    cursor: 0,
                    earliest: 2
                })
            ),
            "bytes the ring dropped are not invented"
        );
        assert!(matches!(
            ring.read_from(11, None),
            Err(PtyError::CursorAhead {
                cursor: 11,
                total: 10
            })
        ));

        assert_eq!(
            ring.read_from(2, None).expect("the retained tail reads"),
            (b"23456789".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(9, None)
                .expect("a mid-tail cursor reads only what follows"),
            (b"9".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(10, None)
                .expect("a caught-up cursor reads nothing"),
            (Vec::new(), 10)
        );

        // A page is the oldest bytes from the cursor, and its cursor advances by exactly what it
        // carried — never to the ring's end.
        assert_eq!(
            ring.read_from(2, Some(3)).expect("a page reads"),
            (b"234".to_vec(), 5)
        );
        assert_eq!(
            ring.read_from(5, Some(100))
                .expect("a page larger than the tail reads the tail"),
            (b"56789".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(10, Some(1))
                .expect("a caught-up page is empty"),
            (Vec::new(), 10)
        );
        // The limit does not soften a refusal: a dropped cursor and a cursor past the end are the
        // same typed errors they are without one.
        assert!(matches!(
            ring.read_from(0, Some(1)),
            Err(PtyError::CursorTooOld { .. })
        ));
        assert!(matches!(
            ring.read_from(11, Some(1)),
            Err(PtyError::CursorAhead { .. })
        ));
    }

    #[test]
    fn a_number_is_found_wherever_the_prompt_put_it() {
        // The shape a CI runner produced: the shell echoed the command, then printed its prompt, then
        // ran it. The echo must be skipped (`$$` is not a number) and the prompt must not be required
        // to be absent.
        assert_eq!(
            number_after("$ echo PID=$$\r\n$ PID=3769\r\n$ ", "PID="),
            Some(3769)
        );
        assert_eq!(number_after("$ echo BG=$!\r\nBG=42\r\n$ ", "BG="), Some(42));
        assert_eq!(number_after("PID=3769", "PID="), Some(3769));
        assert_eq!(number_after("no marker here", "PID="), None);
        assert_eq!(number_after("PID=$! still not a number", "PID="), None);
        // A marker followed by a prompt or a word is not a number; only `<marker><digits>` counts.
        assert_eq!(number_after("PID= value 7", "PID="), None);
    }

    #[test]
    fn a_size_of_zero_or_beyond_the_cap_is_refused() {
        for (rows, cols) in [
            (0, 80),
            (24, 0),
            (MAX_DIMENSION + 1, 80),
            (24, MAX_DIMENSION + 1),
        ] {
            let error = validate_size(rows, cols).expect_err("that size is outside the cap");
            assert!(
                matches!(error, PtyError::InvalidSize { .. }),
                "{rows}x{cols}: {error:?}"
            );
        }
        validate_size(1, 1).expect("the smallest terminal is legal");
        validate_size(MAX_DIMENSION, MAX_DIMENSION).expect("the largest terminal is legal");
    }

    #[test]
    fn the_shell_fallback_finds_the_first_candidate_that_exists() {
        let root = std::env::temp_dir().join(format!("summrise-shell-{}", std::process::id()));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).expect("first");
        std::fs::create_dir_all(&second).expect("second");
        std::fs::write(second.join("powershell.exe"), b"stub").expect("stub");
        let directories = [first.clone(), second.clone()];

        assert_eq!(
            find_program("powershell.exe", &directories, &[".exe", ""]),
            Some(second.join("powershell.exe")),
            "a shell that exists in a later directory is found"
        );
        assert_eq!(
            find_program("pwsh.exe", &directories, &[".exe", ""]),
            None,
            "a shell that exists nowhere is not invented"
        );

        // A name that already carries its extension is not given a second one.
        assert_eq!(
            find_program("powershell.exe", &directories, &[".exe"]),
            Some(second.join("powershell.exe"))
        );

        // A path is checked as given, not searched for.
        assert_eq!(
            find_program(
                &second.join("powershell.exe").to_string_lossy(),
                &[],
                &[".exe"]
            ),
            Some(second.join("powershell.exe"))
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_screen_drops_the_escapes_a_terminal_would_consume() {
        let raw = b"\x1b[31mred\x1b[0m plain\r\n\x1b]0;title\x07after";
        assert_eq!(screen_text(raw, 10), "red plain\nafter");
    }

    #[test]
    fn a_screen_keeps_only_the_last_lines_a_person_would_see() {
        let raw = b"one\n\ntwo\nthree\n";
        assert_eq!(screen_text(raw, 2), "two\nthree");
        assert_eq!(screen_text(raw, 10), "one\n\ntwo\nthree");
        assert_eq!(screen_text(raw, 0), "");
    }

    #[test]
    fn a_screen_strips_an_osc_terminated_by_st() {
        let raw = b"a\x1b]8;;https://example.test\x1b\\b";
        assert_eq!(screen_text(raw, 10), "ab");
    }
}

/// The ConPTY path, executed where it exists: a Windows host starts a real console through the
/// registry the device serves.
///
/// The Unix module above starts `/bin/sh`; this one starts `cmd.exe`, the shell whose availability
/// on a Windows runner is certain. Every wait has a deadline and panics with the output it has, so a
/// console that never answers fails the job instead of holding it.
#[cfg(all(test, windows))]
mod windows_tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::config::Release;
    use crate::test_support::TempDir;

    use super::*;

    /// How long one read loop waits before failing with the output it has.
    const READ_TIMEOUT: Duration = Duration::from_secs(20);

    struct Fixture {
        /// Kept alive so the store's paths exist for the whole test; declared before the registry so
        /// it drops after it (the registry kills children, which writes nothing).
        _dir: TempDir,
        registry: PtyRegistry,
    }

    impl Fixture {
        fn new(label: &str) -> Fixture {
            let dir = TempDir::new(label);
            let data = dir.join("data");
            fs::create_dir_all(&data).expect("the data directory is creatable");
            let store = Store::new(dir.join("install"), &data, Release::standalone());
            // A device always has a document before it serves; the fixture builds one for the same
            // reason the Unix fixture does, so a create has a state file to update.
            store
                .save(&store.initial())
                .expect("the fixture state saves");
            let clock: Clock = Arc::new(|| 1_000);
            let registry = PtyRegistry::with_clock(
                store,
                Arc::new(tokio::sync::Mutex::new(())),
                clock,
                Limits::default(),
            );
            Fixture {
                _dir: dir,
                registry,
            }
        }
    }

    /// Read from the start until `marker` appears, returning everything read and the new cursor.
    async fn read_until_marker(
        registry: &PtyRegistry,
        id: &SessionId,
        marker: &str,
    ) -> (String, u64) {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut cursor = 0;
        let mut text = String::new();
        while Instant::now() < deadline {
            let answer = registry.read(id, cursor).expect("a live session reads");
            if answer.cursor > cursor {
                text.push_str(&String::from_utf8_lossy(&answer.data));
                cursor = answer.cursor;
            }
            if text.contains(marker) {
                return (text, cursor);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{marker:?} did not arrive within {READ_TIMEOUT:?}; output so far: {text:?}");
    }

    /// Read from `cursor` until the session stops being alive, returning the output and the answer.
    async fn read_until_end(
        registry: &PtyRegistry,
        id: &SessionId,
        mut cursor: u64,
        mut text: String,
    ) -> (String, ReadAnswer) {
        let deadline = Instant::now() + READ_TIMEOUT;
        loop {
            let answer = registry.read(id, cursor).expect("the session still reads");
            if answer.cursor > cursor {
                text.push_str(&String::from_utf8_lossy(&answer.data));
                cursor = answer.cursor;
            }
            if !answer.alive {
                return (text, answer);
            }
            if Instant::now() >= deadline {
                panic!("the session did not end within {READ_TIMEOUT:?}; output so far: {text:?}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The registry, not a raw `portable-pty` call, starts the console: this is the device's path.
    #[tokio::test]
    async fn cmd_exe_answers_a_marker_and_reports_its_exit() {
        let fixture = Fixture::new("conpty-round-trip");
        let id = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Pty {
                    shell: Some("cmd.exe"),
                },
                24,
                80,
            )
            .await
            .expect("a cmd.exe console starts");

        fixture
            .registry
            .write(&id, b"echo SUMMRISE42\r\n")
            .await
            .expect("the command is written");

        // The marker is searched for anywhere in the stream: ConPTY echoes the typed line and the
        // shell's prompt shape is not a contract, so neither position nor line shape is asserted.
        let (text, cursor) = read_until_marker(&fixture.registry, &id, "SUMMRISE42").await;

        fixture
            .registry
            .write(&id, b"exit\r\n")
            .await
            .expect("the exit is written");

        let (text, ended) = read_until_end(&fixture.registry, &id, cursor, text).await;
        assert!(!ended.alive, "the reader saw cmd.exe exit: {text:?}");
        assert_eq!(
            ended.end.exit_code,
            Some(0),
            "cmd.exe exits with its own code; output: {text:?}"
        );
        assert!(
            text.contains("SUMMRISE42"),
            "the retained output carries the marker after the session ends: {text:?}"
        );
    }

    /// A bare LF is the RETURN a console runs a line with: the write schema promises "write \n to
    /// run a command", so a client that trusted it must not need a CRLF.
    ///
    /// The exit code, not the echoed text, is the proof: cmd.exe echoes the line it was typed
    /// whether or not it ran it, but only a submitted line can make the shell exit with 7. Without
    /// the LF normalization the LF is Ctrl+J, the line is never submitted, and the session stays
    /// alive until the read deadline.
    #[tokio::test]
    async fn a_bare_lf_runs_a_command_on_a_windows_console() {
        let fixture = Fixture::new("conpty-bare-lf");
        let id = fixture
            .registry
            .create(
                Holder::install(),
                None,
                CreateTarget::Pty {
                    shell: Some("cmd.exe"),
                },
                24,
                80,
            )
            .await
            .expect("a cmd.exe console starts");

        fixture
            .registry
            .write(&id, b"exit 7\n")
            .await
            .expect("the command is written with a bare LF");

        let (text, ended) = read_until_end(&fixture.registry, &id, 0, String::new()).await;
        assert!(!ended.alive, "the reader saw cmd.exe exit: {text:?}");
        assert_eq!(
            ended.end.exit_code,
            Some(7),
            "the console ran the line the bare LF ended; output: {text:?}"
        );
    }
}

/// The line-ending rule the PTY writer applies on a Windows console.
///
/// These tests run on every target with the rule forced on, so it is proved where the code is
/// built even though the console it serves is a Windows one; the real console is reached by
/// [`windows_tests`].
#[cfg(test)]
mod console_line_endings {
    use super::*;

    /// A sink that keeps what it was given and can accept only a prefix, stall once, or fail once.
    struct Recorder {
        bytes: Arc<Mutex<Vec<u8>>>,
        /// The most bytes one `write` accepts; `usize::MAX` accepts everything.
        limit: usize,
        /// Return `Ok(0)` once before writing anything.
        zero_once: bool,
        /// Return this error once before writing anything.
        fail_once: Option<io::ErrorKind>,
        /// Report one byte more than the slice held, once: a broken writer, not a broken caller.
        over_report_once: bool,
    }

    impl Recorder {
        fn new(limit: usize) -> (Recorder, Arc<Mutex<Vec<u8>>>) {
            let bytes = Arc::new(Mutex::new(Vec::new()));
            (
                Recorder {
                    bytes: Arc::clone(&bytes),
                    limit,
                    zero_once: false,
                    fail_once: None,
                    over_report_once: false,
                },
                bytes,
            )
        }
    }

    impl Write for Recorder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(kind) = self.fail_once.take() {
                return Err(io::Error::from(kind));
            }
            if self.zero_once {
                self.zero_once = false;
                return Ok(0);
            }
            let written = bytes.len().min(self.limit);
            lock(&self.bytes).extend_from_slice(&bytes[..written]);
            if self.over_report_once {
                self.over_report_once = false;
                return Ok(bytes.len() + 1);
            }
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A writer with the console rule forced on, whatever the host, and the bytes it sent.
    fn writer(limit: usize) -> (PtyInput, Arc<Mutex<Vec<u8>>>) {
        let (recorder, bytes) = Recorder::new(limit);
        (
            PtyInput {
                inner: Box::new(recorder),
                last_was_cr: false,
                rewrite: true,
            },
            bytes,
        )
    }

    /// A bare LF is the RETURN a Windows console runs a line with.
    #[test]
    fn a_bare_lf_becomes_a_cr() {
        let (mut writer, bytes) = writer(usize::MAX);
        assert_eq!(writer.write(b"exit 7\n").unwrap(), 7);
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// A CRLF pair submits once: its CR is the RETURN and its LF is not a second one.
    #[test]
    fn a_crlf_pair_submits_once() {
        let (mut writer, bytes) = writer(usize::MAX);
        assert_eq!(writer.write(b"exit 7\r\n").unwrap(), 8);
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// A CR on its own is already RETURN and is never rewritten.
    #[test]
    fn a_lone_cr_is_untouched() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"exit 7\r").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// The pair is judged across writes: CR then LF is one pair, not a CR and a lone LF.
    #[test]
    fn a_pair_split_across_two_writes_is_one_pair() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"exit\r").unwrap();
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit\r");
    }

    /// Two LFs are two lines, not one pair: the pair is judged on the bytes the CALLER wrote.
    #[test]
    fn two_lfs_are_two_returns() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"\n\n").unwrap();
        assert_eq!(*lock(&bytes), b"\r\r");
    }

    /// An empty write changes nothing, including the pair state.
    #[test]
    fn an_empty_write_keeps_the_pair_state() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"\r").unwrap();
        assert_eq!(writer.write(b"").unwrap(), 0);
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"\r");
    }

    /// A short write answers in CALLER bytes, and the retry continues where the master stopped.
    #[test]
    fn a_short_write_answers_in_caller_bytes() {
        let (mut writer, bytes) = writer(1);
        // The master takes one byte at a time; the second LF is still a second RETURN.
        writer.write_all(b"\n\nX").unwrap();
        assert_eq!(*lock(&bytes), b"\r\rX");
    }

    /// A stalled write does not forget that the previous caller byte was a CR.
    #[test]
    fn a_zero_progress_write_keeps_the_pair_state() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.zero_once = true;
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: true,
            rewrite: true,
        };
        assert_eq!(writer.write(b"x").unwrap(), 0);
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"", "the LF is still the CR's pair");
    }

    /// A failed write does not forget that the previous caller byte was a CR.
    #[test]
    fn a_failed_write_keeps_the_pair_state() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.fail_once = Some(io::ErrorKind::BrokenPipe);
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: true,
            rewrite: true,
        };
        assert_eq!(
            writer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"", "the LF is still the CR's pair");
    }

    /// An interrupted write is retried inside the adapter, as `write_all` would retry it.
    #[test]
    fn an_interrupted_write_is_retried() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.fail_once = Some(io::ErrorKind::Interrupted);
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: false,
            rewrite: true,
        };
        writer.write_all(b"x").unwrap();
        assert_eq!(*lock(&bytes), b"x");
    }

    /// A writer that reports more bytes than it was given cannot make the adapter index past the
    /// caller's buffer.
    #[test]
    fn an_over_reported_write_cannot_index_past_the_caller_buffer() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.over_report_once = true;
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: false,
            rewrite: true,
        };
        assert_eq!(writer.write(b"\n").unwrap(), 1);
        assert_eq!(*lock(&bytes), b"\r");
    }

    /// The registry's 1024-byte chunking does not turn two LFs into one pair.
    #[test]
    fn the_chunk_boundary_preserves_two_lfs() {
        let (mut writer, bytes) = writer(usize::MAX);
        let mut payload = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        payload.extend_from_slice(b"\n\n");
        write_chunks(
            &mut writer,
            &payload,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let mut expected = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        expected.extend_from_slice(b"\r\r");
        assert_eq!(*lock(&bytes), expected);
    }

    /// A CRLF split exactly at the chunk boundary is still one pair.
    #[test]
    fn a_pair_split_at_the_chunk_boundary_is_one_pair() {
        let (mut writer, bytes) = writer(usize::MAX);
        let mut payload = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        payload.extend_from_slice(b"\r\n");
        write_chunks(
            &mut writer,
            &payload,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let mut expected = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        expected.push(b'\r');
        assert_eq!(*lock(&bytes), expected);
    }

    /// On Unix the caller's bytes reach the master exactly as they were written.
    #[cfg(unix)]
    #[test]
    fn a_unix_pty_takes_the_callers_bytes_unchanged() {
        let (recorder, bytes) = Recorder::new(usize::MAX);
        let mut writer = PtyInput::new(Box::new(recorder));
        writer.write_all(b"exit 7\n").unwrap();
        writer.write_all(b"exit 7\r\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\nexit 7\r\n");
    }

    /// On Windows a bare LF reaches the master as the RETURN key.
    #[cfg(windows)]
    #[test]
    fn a_windows_pty_takes_a_bare_lf_as_the_return_key() {
        let (recorder, bytes) = Recorder::new(usize::MAX);
        let mut writer = PtyInput::new(Box::new(recorder));
        writer.write_all(b"exit 7\n").unwrap();
        writer.write_all(b"exit 7\r\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\rexit 7\r");
    }
}

/// The end facts are a pure function of the crate's `ExitStatus`, so their cases run everywhere.
///
/// The pty tests above reach the same parser through a real child, which only a Unix host can start.
/// The constructors used here exist on every target, so this module proves the exit-code versus
/// signal split on Windows CI; `windows_tests` below additionally starts a real console there.
#[cfg(test)]
mod end_facts {
    use super::*;

    /// A child that exits with a code keeps that code and has no signal.
    #[test]
    fn an_exit_code_is_reported_and_no_signal_is_invented() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_exit_code(7));
        assert_eq!(facts.exit_code, Some(7), "the child's own code is reported");
        assert_eq!(facts.signal, None, "a plain exit has no signal");
    }

    /// Zero is a code, not the absence of one.
    #[test]
    fn a_zero_exit_code_is_reported_as_zero() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_exit_code(0));
        assert_eq!(facts.exit_code, Some(0));
        assert_eq!(facts.signal, None);
    }

    /// A signal death is read from the Display prefix, not from the crate's synthetic code 1.
    #[test]
    fn a_signal_death_is_reported_as_a_signal_not_a_code() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_signal("Killed"));
        assert_eq!(facts.signal.as_deref(), Some("Killed"));
        assert_eq!(
            facts.exit_code, None,
            "the crate's synthetic 1 must not be reported as an exit code"
        );
    }

    /// A serial or SSH session has no child, so its end facts are the default.
    #[test]
    fn the_default_has_neither_an_exit_code_nor_a_signal() {
        let facts = EndFacts::default();
        assert_eq!(facts.exit_code, None);
        assert_eq!(facts.signal, None);
    }

    /// EOF on the pty master can be observed before the child is reapable: the shell closes its
    /// handle just before it exits. The reader takes one `try_wait` at that point; when it is too
    /// early the status is lost for ever, because no later path writes `Output::end`. This drives
    /// the real reader with a child whose status appears on the poll just after EOF — the window
    /// that made `panel_terminal_read_exposes_a_real_temporary_pty_exit` see `alive: false` with a
    /// null exit code in CI.
    #[test]
    fn an_exit_observed_just_after_eof_still_reaches_the_view() {
        #[derive(Debug)]
        struct StatusAfterEof {
            polls: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl portable_pty::ChildKiller for StatusAfterEof {
            fn kill(&mut self) -> io::Result<()> {
                Ok(())
            }
            fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
                Box::new(StatusAfterEof {
                    polls: Arc::clone(&self.polls),
                })
            }
        }

        impl Child for StatusAfterEof {
            fn try_wait(&mut self) -> io::Result<Option<portable_pty::ExitStatus>> {
                if self.polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(None) // the poll at EOF, before the child is reapable
                } else {
                    Ok(Some(portable_pty::ExitStatus::with_exit_code(7)))
                }
            }
            fn wait(&mut self) -> io::Result<portable_pty::ExitStatus> {
                Ok(portable_pty::ExitStatus::with_exit_code(7))
            }
            fn process_id(&self) -> Option<u32> {
                None
            }
            #[cfg(windows)]
            fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
                None
            }
        }

        struct ImmediateEof;
        impl Read for ImmediateEof {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Ok(0)
            }
        }

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(BUFFER_BYTES),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let child: Arc<Mutex<Box<dyn Child + Send + Sync>>> =
            Arc::new(Mutex::new(Box::new(StatusAfterEof {
                polls: Arc::clone(&polls),
            })));
        drain_reader(Box::new(ImmediateEof), Arc::clone(&output), child, None);

        let (answer, _) = read_output(&output, 0, None).expect("the ended session reads");
        assert!(!answer.alive, "the reader saw EOF");
        assert_eq!(
            answer.end.exit_code,
            Some(7),
            "a status that arrives just after EOF must reach the view"
        );
    }
}

/// The sentences an operator reads when a serial port will not open.
///
/// The access refusal is the incident's: `chrome-headless-shell` held `COM4` and the console said
/// only "Access is denied", naming neither the likely holder nor an action. These tests fix the
/// words, and keep the busy and missing-port sentences their own.
#[cfg(test)]
mod serial_refusals {
    use super::*;

    /// The Windows access refusal, exactly as `serialport` spells it: it folds
    /// `ERROR_ACCESS_DENIED` into `NoDevice`, so only the description tells it apart from a path
    /// that does not exist.
    fn access_denied() -> serialport::Error {
        serialport::Error::new(serialport::ErrorKind::NoDevice, "Access is denied.")
    }

    fn missing() -> serialport::Error {
        serialport::Error::new(
            serialport::ErrorKind::NoDevice,
            "The system cannot find the file specified.",
        )
    }

    fn busy() -> serialport::Error {
        serialport::Error::new(
            serialport::ErrorKind::Io(io::ErrorKind::WouldBlock),
            "Device or resource busy",
        )
    }

    /// The access refusal says a process has the port, names the likely holder with the evidence,
    /// and names both actions that release it. It never claims to have measured the holder.
    #[test]
    fn an_access_refusal_names_the_likely_holder_and_the_two_actions() {
        let error = serial_refusal("COM4", access_denied());
        match &error {
            PtyError::SerialAccess { port, message } => {
                assert_eq!(port, "COM4", "the refusal names the port that was tried");
                assert!(
                    message.contains("Access is denied"),
                    "the OS report stays as the evidence: {message}"
                );
            }
            other => panic!("an access refusal is the typed access error, not {other:?}"),
        }

        let text = error.to_string();
        assert!(
            text.contains("Another process has the port"),
            "the sentence says a process has the port: {text}"
        );
        assert!(
            text.contains(
                "quite possibly this machine's own headless browser holding a Web Serial port"
            ),
            "the sentence names the likely holder without claiming to know it: {text}"
        );
        assert!(
            text.contains("browser.close"),
            "the sentence names closing the browser's pages: {text}"
        );
        assert!(
            text.contains("restart the device app"),
            "the sentence names restarting the device app: {text}"
        );
        assert!(
            text.contains("which now reaps the browser"),
            "the sentence says the restart ends the browser: {text}"
        );
    }

    /// Busy and missing stay their own sentences: neither inherits the holder sentence, and they
    /// do not become one refusal with two spellings.
    #[test]
    fn a_busy_port_and_a_missing_port_keep_their_own_sentences() {
        let busy = serial_refusal("COM4", busy());
        assert!(
            matches!(busy, PtyError::Serial { .. }),
            "a busy port is the serial refusal, not an access refusal: {busy:?}"
        );
        let busy_text = busy.to_string();
        assert!(
            busy_text.contains("Device or resource busy"),
            "the busy sentence keeps the OS report: {busy_text}"
        );

        let missing = serial_refusal("COM4", missing());
        assert!(
            matches!(missing, PtyError::Serial { .. }),
            "a missing port is the serial refusal, not an access refusal: {missing:?}"
        );
        let missing_text = missing.to_string();
        assert!(
            missing_text.contains("cannot find the file specified"),
            "the missing sentence keeps the OS report: {missing_text}"
        );

        assert_ne!(
            busy_text, missing_text,
            "a port another program holds and a port that is not there are different sentences"
        );
        for text in [&busy_text, &missing_text] {
            assert!(
                !text.contains("headless browser"),
                "a refusal the platform did not call an access error does not claim a holder: {text}"
            );
        }

        // A port another live session of this device holds is a third, actionable sentence.
        let held = PtyError::PortBusy {
            port: "COM4".to_owned(),
            holder: "session-3".to_owned(),
        };
        let held_text = held.to_string();
        assert!(
            held_text.contains("already open in session session-3")
                && held_text.contains("close that session first"),
            "the device's own holder is named with the action: {held_text}"
        );
        assert!(
            !held_text.contains("headless browser"),
            "a session this device holds is not blamed on a browser: {held_text}"
        );
    }

    /// Linux gives the same refusal as a permission error; it must take the same sentence.
    #[test]
    fn a_permission_error_is_an_access_refusal_on_every_platform() {
        let error = serialport::Error::new(
            serialport::ErrorKind::Io(io::ErrorKind::PermissionDenied),
            "Permission denied (os error 13)",
        );
        let refusal = serial_refusal("/dev/ttyUSB0", error);
        assert!(
            matches!(refusal, PtyError::SerialAccess { .. }),
            "a permission error is the access refusal: {refusal:?}"
        );
        assert!(refusal.to_string().contains("browser.close"));
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::terminal`.
// ---------------------------------------------------------------------------------------------

use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::mcp::{parse, ToolError, BASE64};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    summrise_core::capabilities::terminal::CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    summrise_core::capabilities::terminal::CAPABILITY
        .tools
        .iter()
        .map(|tool| tool.name)
}

/// Run one of this capability's tools against the session registry.
///
/// `holder` is the door the call arrived through. It is derived once by the MCP path and is the
/// author of everything this capability writes on the caller's behalf: the session's holder at
/// create, and the goal's author whenever a goal is set.
pub async fn call(
    terminal: &PtyRegistry,
    holder: &Holder,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    match tool {
        "terminal.create" => {
            let arguments: PtyCreateArgs = parse(arguments, tool)?;
            let kind = Kind::parse(&arguments.kind).map_err(|error| refused(tool, error))?;
            let serial_port: String;
            let target = match kind {
                Kind::Pty => {
                    reject_serial_framing(&arguments, tool)?;
                    if arguments.host.is_some()
                        || arguments.port.is_some()
                        || arguments.user.is_some()
                        || arguments.auth.is_some()
                        || arguments.host_key.is_some()
                    {
                        return Err(ToolError::Arguments(format!(
                            "{tool}: kind pty takes shell, rows and cols; host, port, user, auth and host_key are for kind ssh"
                        )));
                    }
                    CreateTarget::Pty {
                        shell: arguments.shell.as_deref(),
                    }
                }
                Kind::Ssh => {
                    reject_serial_framing(&arguments, tool)?;
                    if arguments.shell.is_some() {
                        return Err(ToolError::Arguments(format!(
                            "{tool}: kind ssh takes host, port, user, auth and optional host_key; shell is for kind pty"
                        )));
                    }
                    let required = |field: &str| {
                        ToolError::Arguments(format!(
                            "{tool}: {field} is required when kind is ssh"
                        ))
                    };
                    let host = arguments.host.as_deref().ok_or_else(|| required("host"))?;
                    let port = match arguments.port.as_ref() {
                        Some(PortArg::Ssh(port)) => *port,
                        Some(PortArg::Serial(_)) => {
                            return Err(ToolError::Arguments(format!(
                                "{tool}: kind ssh names its TCP port as a number, not a port path"
                            )));
                        }
                        None => return Err(required("port")),
                    };
                    let user = arguments.user.as_deref().ok_or_else(|| required("user"))?;
                    let auth = arguments.auth.as_ref().ok_or_else(|| required("auth"))?;
                    CreateTarget::Ssh(SshTarget {
                        host,
                        port,
                        user,
                        auth,
                        host_key: arguments.host_key.as_deref(),
                    })
                }
                Kind::Serial => {
                    if arguments.shell.is_some()
                        || arguments.host.is_some()
                        || arguments.user.is_some()
                        || arguments.auth.is_some()
                        || arguments.host_key.is_some()
                    {
                        return Err(ToolError::Arguments(format!(
                            "{tool}: kind serial takes port and optional baud, parity, data_bits and stop_bits; shell, host, user, auth and host_key are for kind pty or ssh"
                        )));
                    }
                    let port = match arguments.port.as_ref() {
                        Some(PortArg::Serial(port)) if !port.is_empty() => port.clone(),
                        Some(PortArg::Serial(_)) => {
                            return Err(ToolError::Arguments(format!(
                                "{tool}: kind serial needs a non-empty port path"
                            )));
                        }
                        Some(PortArg::Ssh(_)) => {
                            return Err(ToolError::Arguments(format!(
                                "{tool}: kind serial names an OS port path as a string, not a TCP port number"
                            )));
                        }
                        None => {
                            return Err(ToolError::Arguments(format!(
                                "{tool}: port is required when kind is serial; it names the OS port, e.g. COM3 or /dev/ttyUSB0"
                            )));
                        }
                    };
                    let parity = Parity::parse(arguments.parity.as_deref().unwrap_or("none"))
                        .map_err(|error| refused(tool, error))?;
                    serial_port = port;
                    CreateTarget::Serial(SerialTarget {
                        baud: arguments.baud.unwrap_or(DEFAULT_BAUD),
                        parity,
                        data_bits: arguments.data_bits.unwrap_or(DEFAULT_DATA_BITS),
                        stop_bits: arguments.stop_bits.unwrap_or(DEFAULT_STOP_BITS),
                        ..SerialTarget::new(&serial_port)
                    })
                }
            };
            let label = target.label();
            let id = terminal
                .create(
                    holder.clone(),
                    arguments.goal.as_deref(),
                    target,
                    arguments.rows.unwrap_or(DEFAULT_ROWS),
                    arguments.cols.unwrap_or(DEFAULT_COLS),
                )
                .await
                .map_err(|error| goal_or_refused(tool, error))?;
            Ok(json!({
                "id": id.as_str(),
                "kind": kind.as_str(),
                "shell": label,
            })
            .to_string())
        }
        "terminal.write" => {
            let arguments: PtyWriteArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            let written = terminal
                .write(&id, arguments.data.as_bytes())
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "written": written }).to_string())
        }
        "terminal.read" => {
            let arguments: PtyReadArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            let wait = Duration::from_millis(arguments.wait_ms.unwrap_or(0).min(30_000));
            let limit = match arguments.limit {
                Some(0) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: limit is a byte count and must be at least 1"
                    )));
                }
                Some(limit) => Some(usize::try_from(limit).unwrap_or(usize::MAX)),
                None => None,
            };
            let answer = terminal
                .read_wait_with_limit(&id, arguments.cursor.unwrap_or(0), wait, limit)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "data": String::from_utf8_lossy(&answer.data),
                "data_base64": BASE64.encode(&answer.data),
                "cursor": answer.cursor,
                "alive": answer.alive,
                "exit_code": answer.end.exit_code,
                "signal": answer.end.signal,
            })
            .to_string())
        }
        "terminal.resize" => {
            let arguments: PtyResizeArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            terminal
                .resize(&id, arguments.rows, arguments.cols)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "resized": true,
                "rows": arguments.rows,
                "cols": arguments.cols,
            })
            .to_string())
        }
        "terminal.close" => {
            let arguments: PtyIdArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            let txn_aborted = terminal
                .close_with_txn(&id)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "closed": true,
                "txn_aborted": txn_aborted.map(|txn| txn.as_str().to_owned()),
            })
            .to_string())
        }
        "terminal.list" => {
            let sessions: Vec<Value> = terminal
                .list()
                .iter()
                .map(|session| {
                    json!({
                        "id": session.id.as_str(),
                        "kind": session.kind.as_str(),
                        "started_at_ms": session.started_at_ms,
                        "holder": holder_json(&session.holder),
                        "goal": session.goal.as_ref().map(goal_json),
                    })
                })
                .collect();
            Ok(Value::Array(sessions).to_string())
        }
        "terminal.goal" => {
            let arguments: GoalArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            let text = match arguments.action.as_str() {
                "set" => Some(arguments.goal.as_deref().ok_or_else(|| {
                    ToolError::Arguments(format!(
                        "{tool}: goal is required when action is set; it is one sentence saying \
                         what the session is for"
                    ))
                })?),
                "clear" => {
                    if arguments.goal.is_some() {
                        return Err(ToolError::Arguments(format!(
                            "{tool}: action clear takes no goal; it removes the one the session has"
                        )));
                    }
                    None
                }
                other => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: action must be \"set\" or \"clear\", not {other:?}"
                    )))
                }
            };
            let goal = terminal
                .set_goal(&id, text, holder, now_ms())
                .map_err(|error| goal_or_refused(tool, error))?;
            Ok(json!({
                "id": arguments.id,
                "goal": goal.as_ref().map(goal_json),
            })
            .to_string())
        }
        "terminal.screen" => {
            let arguments: ScreenArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            let lines = arguments
                .lines
                .unwrap_or(DEFAULT_SCREEN_LINES)
                .min(MAX_SCREEN_LINES);
            let text = terminal
                .screen(&id, lines)
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "id": arguments.id,
                "text": text,
                "lines": text.lines().count(),
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the terminal capability does not declare this tool"
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// A refusal from a goal-writing path.
///
/// A text that is not one sentence is the caller's argument, not a device refusal, so it is
/// answered as `Arguments` (the same code a schema violation gets). Everything else — the writer
/// rule, an unknown session — is the capability's refusal.
fn goal_or_refused(tool: &str, error: PtyError) -> ToolError {
    match error {
        PtyError::Goal(error) => ToolError::Arguments(format!("{tool}: {error}")),
        // I2: a writer-rule refusal is a **decline**, not an untyped capability failure. The kind
        // is a closed name, so the audit's `error_kind` and the live event's `call.denied` reason
        // say `not_goal_writer` rather than `refused`, and a reader can group it without prose.
        PtyError::NotGoalWriter { .. } => ToolError::Declined {
            kind: "not_goal_writer",
            message: format!("{tool}: {error}"),
            data: None,
        },
        other => refused(tool, other),
    }
}

/// The wire spelling of a holder's door.
fn holder_kind_name(kind: HolderKind) -> &'static str {
    match kind {
        HolderKind::Install => "install",
        HolderKind::Panel => "panel",
        HolderKind::Console => "console",
        HolderKind::Token => "token",
        HolderKind::Grant => "grant",
        HolderKind::Mesh => "mesh",
    }
}

/// One holder as `terminal.list` and `terminal.goal` answer it.
pub(crate) fn holder_json(holder: &Holder) -> Value {
    json!({
        "kind": holder_kind_name(holder.kind),
        "token_id": holder.token_id,
    })
}

/// One goal as `terminal.list` and `terminal.goal` answer it: the sentence, its author, its time.
pub(crate) fn goal_json(goal: &Goal) -> Value {
    json!({
        "text": goal.text(),
        "by": holder_json(goal.by()),
        "at_ms": goal.at_ms(),
    })
}

fn reject_serial_framing(arguments: &PtyCreateArgs, name: &str) -> Result<(), ToolError> {
    if arguments.baud.is_some()
        || arguments.parity.is_some()
        || arguments.data_bits.is_some()
        || arguments.stop_bits.is_some()
    {
        return Err(ToolError::Arguments(format!(
            "{name}: baud, parity, data_bits and stop_bits are for kind serial"
        )));
    }
    Ok(())
}

fn session_id(tool: &str, text: &str) -> Result<SessionId, ToolError> {
    SessionId::parse(text).ok_or_else(|| {
        ToolError::Refused(format!(
            "{tool}: the id is not a session id; use one terminal.list returned"
        ))
    })
}

/// The arguments `terminal.create` takes; only the kind is required, because every other field has
/// a platform default.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyCreateArgs {
    kind: String,
    /// The local program for `kind: "pty"`.
    shell: Option<String>,
    /// The remote target for `kind: "ssh"`.
    host: Option<String>,
    /// The remote TCP port for `kind: "ssh"`, or the OS port path for `kind: "serial"`.
    port: Option<PortArg>,
    user: Option<String>,
    auth: Option<ssh::Auth>,
    host_key: Option<String>,
    /// The serial framing; all optional, default 115200 8N1.
    baud: Option<u32>,
    parity: Option<String>,
    data_bits: Option<u8>,
    stop_bits: Option<u8>,
    rows: Option<u16>,
    cols: Option<u16>,
    /// The sentence the creator declares the session is for; absent means no goal.
    goal: Option<String>,
}

/// The arguments `terminal.goal` takes: the session, and what to do to its goal.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GoalArgs {
    id: String,
    /// `"set"` writes `goal`; `"clear"` removes the sentence and takes no `goal`.
    action: String,
    /// The sentence to write; required for `"set"` and forbidden for `"clear"`.
    goal: Option<String>,
}

/// The `port` a create names: a TCP port for SSH, a path for serial.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(untagged)]
enum PortArg {
    /// `kind: "ssh"` names a TCP port by number.
    Ssh(u16),
    /// `kind: "serial"` names an OS port path, e.g. `COM3` or `/dev/ttyUSB0`.
    Serial(String),
}

/// The arguments `terminal.write` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyWriteArgs {
    id: String,
    data: String,
}

/// The arguments `terminal.read` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyReadArgs {
    id: String,
    cursor: Option<u64>,
    /// How long to park when the cursor is already at the end. Absent means answer now; the device
    /// caps the wait so a client cannot hold a connection for arbitrary time.
    wait_ms: Option<u64>,
    /// The most bytes this page may carry. Absent means the whole retained tail; zero is refused.
    limit: Option<u64>,
}

/// The arguments `terminal.resize` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyResizeArgs {
    id: String,
    rows: u16,
    cols: u16,
}

/// The arguments `terminal.close` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyIdArgs {
    id: String,
}

/// The arguments `terminal.screen` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenArgs {
    id: String,
    lines: Option<usize>,
}
