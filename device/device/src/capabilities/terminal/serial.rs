//! The serial-line backend: its session half, port opening, the reader thread, and session spawning.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the items
//! its registry and tests use.

use super::*;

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
