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

mod registry_io;
mod registry_lifecycle;
mod tools;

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

/// **A READ WAITING FOR THE FEED MUST NOT HOLD THE REGISTRY.**
///
/// A flooding line's reader holds its session's output lock on every chunk it appends. A read
/// that takes the registry lock and then waits for that ring turns one busy line into every
/// other terminal call timing out. This test fills a large retained tail, holds the ring as the
/// feed does, parks a read on it, and proves the read is parked *and* the registry is free —
/// the two facts that let another call (a `list`, a `create`, a `write`) run meanwhile.

/// A page is the oldest retained bytes, and its cursor advances by exactly what it carried;
/// paging the whole ring reconstructs the no-limit answer byte for byte.

/// A page does not soften a refusal: a cursor the ring dropped is still refused with the same
/// sentence, and the retained start it names is readable in pages.

/// A shell that exits naturally is reported once, with the child's own exit facts.

/// A shell killed by a signal is reported as a signal, not with an invented exit code.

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

#[test]
fn an_empty_shell_names_the_platform_default() {
    // A pure test: the default program is the platform's, and spawning it would only add an
    // environment assumption (a runner without `bash`) to a rule about argument resolution.
    assert_eq!(resolve_shell(None), default_shell());
    assert_eq!(resolve_shell(Some("")), default_shell());
    assert_eq!(resolve_shell(Some("/bin/sh")), "/bin/sh");
}

// Linux: the test proves the shell is stopped through `/proc/<pid>/stat`. The capability's
// bound itself is portable; the observation is not.

// Linux: the session scan that reaches a background job in its own process group is the Linux
// `/proc` implementation. On other Unix only the process group can be signalled, which is the
// documented limitation of the fallback, so this test would fail there by design.

// Linux: the zombie is observed through `/proc/<pid>/stat`. The close path itself is Unix; the
// observation is Linux.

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
