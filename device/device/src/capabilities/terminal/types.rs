//! The terminal capability's data types: the session id and kind, the create targets, the
//! session info, the read answer and the typed error.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent re-exports them so
//! `capabilities::terminal::{...}` keep their paths.

use super::*;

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
    pub(super) fn mint(number: u64) -> SessionId {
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
    pub(super) fn number(&self) -> u64 {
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
    /// A local shell on a new pseudo-terminal; `None` runs the platform default, which on Windows
    /// must be configured with [`TERMINAL_SHELL_ENV`].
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
    pub(super) fn backend(self) -> SerialParity {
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
    ///
    /// A Windows `pty` with no caller shell and no configured shell cannot be labelled because the
    /// create is refused; the same [`PtyError::TerminalShellRequired`] comes back here.
    pub fn label(&self) -> Result<String, PtyError> {
        match self {
            CreateTarget::Pty { shell } => resolve_shell(*shell),
            CreateTarget::Ssh(target) => {
                Ok(format!("{}@{}:{}", target.user, target.host, target.port))
            }
            CreateTarget::Serial(target) => Ok(target.port.to_owned()),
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
    /// The task the session was created under, when one attributed it (D14).
    pub task_id: Option<String>,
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
    /// The session is live but belongs to another holder (O9): only the holder that opened it may
    /// read, write, resize, close or screen it.
    NotOwner {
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
    /// A Windows `pty` create named no `shell` and the operator configured no
    /// [`TERMINAL_SHELL_ENV`]. The product discovers no Windows shell implicitly.
    TerminalShellRequired,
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
                write!(
                    f,
                    "session {id} is unknown or has been closed; if the machine restarted, its \
                     sessions were reset — open a new session with `terminal.create`"
                )
            }
            PtyError::NotOwner { id } => write!(
                f,
                "session {id} belongs to another holder; only the caller that opened it may use \
                 it — open your own session with `terminal.create` and use that id"
            ),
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
            PtyError::TerminalShellRequired => write!(
                f,
                "terminal_shell_required: this Windows device has no terminal shell configured; \
                 pass `shell` to terminal.create (a program path, for example `cmd.exe` or \
                 `powershell.exe`) or set {TERMINAL_SHELL_ENV} on the device"
            ),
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
