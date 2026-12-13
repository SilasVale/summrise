//! The terminal capability's typed refusal: why an operation was refused or failed, and how it renders.
//!
//! Split out of `capabilities::terminal` as a pure move. The parent re-exports [`PtyError`], so
//! every existing path and every submodule's `super::*` glob keep resolving.

use super::*;
use std::io;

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
