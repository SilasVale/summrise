//! The serial tests, split out of `terminal/tests.rs`.

use super::*;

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
