//! The serial-line backend: its session half, port opening, the reader thread, and session spawning.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the items
//! its registry and tests use.

use super::*;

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

/// How long one serial read may wait for bytes.
///
/// The reader uses it as a poll interval so a close is noticed promptly; `serialport` applies the
/// same timeout to one write, so no single syscall can park a blocking task indefinitely.
pub(super) const SERIAL_READ_TIMEOUT: Duration = Duration::from_millis(50);

/// The serial-specific half of a session.
pub(super) struct SerialBackend {
    /// The input half, shared so a write does not hold the session map while it blocks. The reader
    /// owns a `try_clone`d handle, so its blocking read never contends with a write for this one.
    pub(super) writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The claim on this session's port. Dropping the backend releases it, which is what makes
    /// `close`, the sweeper, a failed state write and a failed create all release the port.
    pub(super) _claim: SerialClaim,
    /// The reader thread, joined by `close`. Its cloned handle shares the port's exclusive flock,
    /// so the lock is gone when `close` returns rather than one poll interval later.
    pub(super) reader: Option<thread::JoinHandle<()>>,
}

/// One live session's claim on a serial port.
///
/// The registry's claim map is the single source of exclusivity: a port is inserted before it is
/// opened, so a second create on the same path is refused by name instead of opening the line and
/// interleaving bytes with the holder. The guard removes exactly the key it inserted.
pub(super) struct SerialClaim {
    pub(super) ports: Arc<Mutex<HashMap<String, SessionId>>>,
    pub(super) key: String,
}

impl Drop for SerialClaim {
    fn drop(&mut self) {
        lock(&self.ports).remove(&self.key);
    }
}

/// The reader thread of a serial session: drain the port into the ring and stop when it closes.
///
/// `serialport` reports a read timeout as [`io::ErrorKind::TimedOut`] on Unix and as a zero-byte
/// read on Windows, and the port's timeout is [`SERIAL_READ_TIMEOUT`]; either is "no data this
/// poll", not an end. A zero-byte read on Unix is the far end's EOF (the pty master closed), which
/// ends the drain exactly as a PTY reader's EOF does.
pub(super) fn drain_serial(mut reader: Box<dyn SerialPort>, output: Arc<Mutex<Output>>) {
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
pub(super) fn open_serial(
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
pub(super) fn serial_refusal(port: &str, error: serialport::Error) -> PtyError {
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
pub(super) fn is_access_refusal(error: &serialport::Error) -> bool {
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
pub(super) fn is_exclusive_refusal(error: &serialport::Error) -> bool {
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
pub(super) const SERIAL_LOCK_PATIENCE: Duration = Duration::from_millis(250);

/// How long one retry waits before it asks for the lock again.
pub(super) const SERIAL_LOCK_RETRY: Duration = Duration::from_millis(5);

/// The key a serial port is claimed under.
///
/// A Windows `COM` name is case-insensitive, so `COM3` and `com3` are one port; a Unix path is the
/// operator's exact path, and two spellings are two different files.
pub(super) fn serial_port_key(port: &str) -> String {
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
pub(super) fn validate_serial(target: &SerialTarget<'_>) -> Result<(), PtyError> {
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
pub(super) fn serial_framing(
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

impl PtyRegistry {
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
    pub(super) async fn spawn_serial(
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
}

pub(super) fn reject_serial_framing(
    arguments: &PtyCreateArgs,
    name: &str,
) -> Result<(), ToolError> {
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

/// The serial arm of `terminal.create` argument parsing: refuse the pty/ssh-only fields, take
/// the port path the caller named, and apply the framing defaults. `serial_port` is the
/// caller's storage for the cloned path, which the returned target borrows.
pub(super) fn serial_target<'a>(
    arguments: &PtyCreateArgs,
    tool: &str,
    serial_port: &'a mut String,
) -> Result<SerialTarget<'a>, ToolError> {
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
    *serial_port = port;
    let port: &'a str = serial_port;
    Ok(SerialTarget {
        baud: arguments.baud.unwrap_or(DEFAULT_BAUD),
        parity,
        data_bits: arguments.data_bits.unwrap_or(DEFAULT_DATA_BITS),
        stop_bits: arguments.stop_bits.unwrap_or(DEFAULT_STOP_BITS),
        ..SerialTarget::new(port)
    })
}

/// The sentences an operator reads when a serial port will not open.
///
/// The access refusal is the incident's: `chrome-headless-shell` held `COM4` and the console said
/// only "Access is denied", naming neither the likely holder nor an action. These tests fix the
/// words, and keep the busy and missing-port sentences their own.
#[cfg(test)]
mod tests {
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
}
