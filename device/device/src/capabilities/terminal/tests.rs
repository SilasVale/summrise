//! The terminal capability tests, moved out of `terminal.rs` as a pure move.

// These tests reach `exit_facts` through a real pty, which is Unix-only work. The parser's
// cross-platform cases live in `end_facts` below, so the exit-code/signal split is exercised on
// every target; `windows_tests` below executes the ConPTY path on Windows CI.
use std::fs;
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use summrise_core::{SessionKind, SessionState, GOAL_MAX_CHARS};

use crate::config::Release;
use crate::test_support::{process_is_dead, wait_until_dead, TempDir};

use super::*;

mod process;
mod registry_io;
mod registry_lifecycle;
mod serial;
mod tools;
mod types;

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
            let read =
                nix::unistd::read(self.master, &mut buffer).expect("the far end reads the line");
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
    panic!("{marker}<number> did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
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

// Linux: the test proves the shell is stopped through `/proc/<pid>/stat`. The capability's
// bound itself is portable; the observation is not.

// Linux: the session scan that reaches a background job in its own process group is the Linux
// `/proc` implementation. On other Unix only the process group can be signalled, which is the
// documented limitation of the fallback, so this test would fail there by design.

// Linux: the zombie is observed through `/proc/<pid>/stat`. The close path itself is Unix; the
// observation is Linux.
