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
mod tests;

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

mod tools;

#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns};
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
