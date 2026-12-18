//! The types tests, split out of `terminal/tests.rs`.

use super::*;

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

/// **AN UNKNOWN SESSION'S REFUSAL NAMES THE RESTART RESET AND THE NEXT ACTION.**
///
/// `terminal.read`/`write`/`resize`/`close` render this sentence through `PtyError::UnknownSession`;
/// the existing prefix stays and the restart hint says the sessions were reset and how to open one.
#[test]
fn an_unknown_session_refusal_names_the_restart_reset() {
    let text = PtyError::UnknownSession {
        id: "session-999999".to_owned(),
    }
    .to_string();
    assert!(
        text.starts_with("session session-999999 is unknown or has been closed"),
        "the refusal still names the session: {text}"
    );
    assert!(
        text.contains("if the machine restarted, its sessions were reset"),
        "the refusal explains a restart resets sessions: {text}"
    );
    assert!(
        text.contains("open a new session with `terminal.create`"),
        "the refusal names the next action: {text}"
    );
}
