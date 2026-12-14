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
