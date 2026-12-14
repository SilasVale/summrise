use std::sync::Arc;
use std::time::Duration;

use russh::client::Handler as _;
use russh::keys::ssh_key::LineEnding;
use russh::keys::PublicKeyOrCertificate;

use crate::test_support::TempDir;

use super::handler::ObservedKey;
use super::test_support::{fingerprint_of, host_key, TestServer};
use super::*;

/// How long a test waits for the echoed marker.
const MARKER_TIMEOUT: Duration = Duration::from_secs(10);

fn password(text: &str) -> Auth {
    Auth::Password {
        password: text.to_owned(),
    }
}

/// **A FORWARDED CHANNEL EXISTS AND CARRIES WHAT THE FAR SIDE SENDS.**
///
/// WHAT THIS DOES NOT PROVE, and the limitation is measured rather than guessed: the bytes do
/// NOT come back in the order they were written. With the fixture dialling nothing, reading
/// nothing and replying nothing, a client that writes `AAAA` still reads `AAAA` back before the
/// channel's end. That is not the far half — it happens with no far half at all — and it does
/// not reproduce against a real sshd (`/usr/sbin/sshd`, measured separately). **The in-process
/// fixture is therefore not an authority for this channel's ordering**, and the test asserts
/// the property the fixture CAN show: the channel opens, both directions are alive, and the
/// bytes the far side sends arrive.
///
/// MUTATION: answer `Ok(false)` unconditionally -> the channel never opens and this fails.
#[tokio::test]
async fn a_forwarded_channel_carries_the_far_sides_bytes() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    // The far service speaks only when spoken to, and then in its own words.
    let service = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a service port");
    let service_addr = service.local_addr().expect("an address");
    tokio::spawn(async move {
        let (mut stream, _) = service.accept().await.expect("a dial");
        let mut buf = vec![0u8; 64];
        let _ = stream.read(&mut buf).await;
        stream.write_all(b"BBBB").await.expect("the answer");
        tokio::time::sleep(Duration::from_millis(300)).await;
    });

    let (_dir, known_hosts) = store("ssh-forward-both");
    let server = TestServer::start_forwarding(host_key(), "pw").await;
    let handle = open(
        "127.0.0.1",
        server.port(),
        "anyone",
        &password("pw"),
        Some(server.fingerprint()),
        &known_hosts,
    )
    .await
    .expect("the opening");
    let mut stream = open_forward(
        &handle,
        (&service_addr.ip().to_string(), service_addr.port()),
        (std::net::IpAddr::from([127, 0, 0, 1]), 4242),
    )
    .await
    .expect("the far sshd dials the service");

    stream.write_all(b"AAAA").await.expect("the request");
    // THE ANSWER IS FOUND BY ITS CONTENT, NOT BY ARRIVING FIRST: see the limitation above.
    let mut answer = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(3), async {
        let mut chunk = [0u8; 16];
        loop {
            let n = stream.read(&mut chunk).await.expect("the channel");
            if n == 0 {
                return false;
            }
            answer.extend_from_slice(&chunk[..n]);
            if answer.windows(4).any(|w| w == b"BBBB") {
                return true;
            }
        }
    })
    .await
    .expect("the far side's bytes arrive");
    assert!(
        found,
        "the far side's answer reached the client: {answer:?}"
    );
}

/// A `via` whose `AllowTcpForwarding` is off refuses the channel, and the sentence names the FAR
/// side: that is the half that decided, and a caller told "channel failed" would look here.
///
/// MUTATION: return the raw `russh` error instead of wrapping it -> the assertion on the
/// sentence fails, because the raw error names neither `via` nor `AllowTcpForwarding`.
#[tokio::test]
async fn a_refused_forward_channel_names_the_far_side() {
    let (_dir, known_hosts) = store("ssh-forward-refused");
    let server = TestServer::start_password("pw").await;
    let handle = open(
        "127.0.0.1",
        server.port(),
        "anyone",
        &password("pw"),
        Some(server.fingerprint()),
        &known_hosts,
    )
    .await
    .expect("the opening");
    let refused = open_forward(
        &handle,
        ("127.0.0.1", 9),
        (std::net::IpAddr::from([127, 0, 0, 1]), 0),
    )
    .await;
    let Err(error) = refused else {
        panic!("this sshd does not forward, so the channel must be refused");
    };
    let message = error.to_string();
    assert!(message.contains("127.0.0.1:9"), "{message}");
    assert!(message.contains("AllowTcpForwarding"), "{message}");
}

/// A target of `:0` is refused before any channel is opened: it names no service.
#[tokio::test]
async fn a_forward_target_of_port_zero_is_refused() {
    let (_dir, known_hosts) = store("ssh-forward-zero");
    let server = TestServer::start_forwarding(host_key(), "pw").await;
    let handle = open(
        "127.0.0.1",
        server.port(),
        "anyone",
        &password("pw"),
        Some(server.fingerprint()),
        &known_hosts,
    )
    .await
    .expect("the opening");
    let zero = open_forward(
        &handle,
        ("127.0.0.1", 0),
        (std::net::IpAddr::from([127, 0, 0, 1]), 0),
    )
    .await;
    let Err(error) = zero else {
        panic!("port 0 names no service, so the channel must be refused");
    };
    assert!(error.to_string().contains("names no port"), "{error}");
}

async fn read_until(reader: &mut SshReader, marker: &str) -> String {
    let deadline = std::time::Instant::now() + MARKER_TIMEOUT;
    let mut text = String::new();
    while std::time::Instant::now() < deadline {
        let Some(chunk) = reader.next_chunk().await else {
            break;
        };
        text.push_str(&String::from_utf8_lossy(&chunk));
        if text.contains(marker) {
            return text;
        }
    }
    panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
}

fn store(label: &str) -> (TempDir, KnownHosts) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).expect("the data directory is creatable");
    let known = KnownHosts::at(&data);
    (dir, known)
}

#[tokio::test]
async fn a_first_connection_pins_the_key_and_the_next_one_uses_the_pin() {
    let (_dir, known) = store("ssh-tofu");
    let server = TestServer::start(host_key(), "correct horse", 0).await;
    let port = server.port();
    assert!(server.fingerprint().starts_with("SHA256:"));

    let mut session = connect(
        "127.0.0.1",
        port,
        "tester",
        &password("correct horse"),
        24,
        80,
        None,
        &known,
    )
    .await
    .expect("the first connection is trusted on first use");
    assert_eq!(session.port(), port, "the session reports the bound port");
    assert_eq!(session.host(), "127.0.0.1");
    assert_eq!(session.user(), "tester");
    assert_eq!(session.label(), format!("tester@127.0.0.1:{port}"));

    let mut reader = session.take_reader().expect("a session has one reader");
    let command = b"echo SUMMRISE-SSH-MARK\n";
    let written = session
        .write(command, std::time::Instant::now() + Duration::from_secs(10))
        .await
        .expect("the write reaches the shell");
    assert_eq!(written, command.len());
    let text = read_until(&mut reader, "SUMMRISE-SSH-MARK").await;
    assert!(
        text.contains("SUMMRISE-SSH-MARK"),
        "the echoed command is the session's output: {text:?}"
    );

    let saved = std::fs::read_to_string(known.path()).expect("first use records the key");
    assert!(
        saved.contains(server.fingerprint()),
        "the store pins the fingerprint the session checked: {saved}"
    );
    session.close().await.expect("the channel closes");

    // The second connection to the same host:port verifies against the stored pin.
    connect(
        "127.0.0.1",
        port,
        "tester",
        &password("correct horse"),
        24,
        80,
        None,
        &known,
    )
    .await
    .expect("the pinned key is accepted");
}

#[tokio::test]
async fn a_wrong_password_is_a_typed_authentication_error() {
    let (_dir, known) = store("ssh-wrong-password");
    let server = TestServer::start(host_key(), "right", 0).await;

    let error = connect(
        "127.0.0.1",
        server.port(),
        "tester",
        &password("wrong"),
        24,
        80,
        Some(server.fingerprint()),
        &known,
    )
    .await
    .expect_err("the server rejects the password");

    assert!(
        matches!(error, SshError::Authentication { .. }),
        "a rejected password is a typed authentication error, not {error:?}"
    );
    assert!(
        server.auth_attempts() >= 1,
        "the server saw the rejected attempt"
    );
    assert!(
        !known.path().exists(),
        "an explicit fingerprint needs no trust-on-first-use entry"
    );
}

#[tokio::test]
async fn a_restarted_server_with_a_new_key_is_refused_and_both_fingerprints_are_named() {
    let (_dir, known) = store("ssh-changed-key");
    let first_key = host_key();
    let first_fingerprint = fingerprint_of(&first_key);
    let first = TestServer::start(first_key, "pw", 0).await;
    let port = first.port();

    let session = connect(
        "127.0.0.1",
        port,
        "tester",
        &password("pw"),
        24,
        80,
        None,
        &known,
    )
    .await
    .expect("the first key is trusted");
    session.close().await.expect("the channel closes");
    drop(session);
    first.stop().await;
    // Let the server's connection task observe the dropped client before the port is reused.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let second_key = host_key();
    let second_fingerprint = fingerprint_of(&second_key);
    let second = TestServer::start(second_key, "pw", port).await;

    let error = connect(
        "127.0.0.1",
        port,
        "tester",
        &password("pw"),
        24,
        80,
        None,
        &known,
    )
    .await
    .expect_err("a changed host key is never accepted automatically");

    match &error {
        SshError::HostKeyMismatch {
            host,
            port: mismatch_port,
            expected,
            actual,
        } => {
            assert_eq!(host, "127.0.0.1");
            assert_eq!(*mismatch_port, port);
            assert_eq!(expected, &first_fingerprint, "the pinned key is named");
            assert_eq!(actual, &second_fingerprint, "the presented key is named");
        }
        other => panic!("a changed host key is a typed mismatch, not {other:?}"),
    }
    let text = error.to_string();
    assert!(
        text.contains(&first_fingerprint)
            && text.contains(&second_fingerprint)
            && text.contains(&format!("127.0.0.1:{port}")),
        "the refusal names the host and both fingerprints: {text}"
    );
    assert_eq!(
        second.auth_attempts(),
        0,
        "the key is checked during the exchange, so no credential was sent"
    );

    let saved = std::fs::read_to_string(known.path()).expect("the store still reads");
    assert!(
        saved.contains(&first_fingerprint) && !saved.contains(&second_fingerprint),
        "a refused key does not replace the pin: {saved}"
    );
}

#[tokio::test]
async fn an_explicit_host_key_is_checked_before_authentication_and_skips_tofu() {
    let (_dir, known) = store("ssh-explicit-key");
    let server = TestServer::start(host_key(), "pw", 0).await;

    let session = connect(
        "127.0.0.1",
        server.port(),
        "tester",
        &password("pw"),
        24,
        80,
        Some(server.fingerprint()),
        &known,
    )
    .await
    .expect("the supplied fingerprint matches");
    drop(session);
    assert!(
        !known.path().exists(),
        "an explicit fingerprint writes no trust-on-first-use entry"
    );

    let attempts_before = server.auth_attempts();
    let error = connect(
        "127.0.0.1",
        server.port(),
        "tester",
        &password("pw"),
        24,
        80,
        Some("SHA256:not-the-server-key"),
        &known,
    )
    .await
    .expect_err("a supplied fingerprint that does not match is refused");

    match &error {
        SshError::HostKeyMismatch {
            expected, actual, ..
        } => {
            assert_eq!(expected, "SHA256:not-the-server-key");
            assert_eq!(actual, &server.fingerprint());
        }
        other => panic!("a wrong explicit fingerprint is a mismatch, not {other:?}"),
    }
    assert_eq!(
        server.auth_attempts(),
        attempts_before,
        "a fingerprint mismatch is refused before the password is sent"
    );
}

#[tokio::test]
async fn a_private_key_authenticates_and_an_unreadable_key_is_refused_without_the_path() {
    let (dir, known) = store("ssh-key-auth");
    let client_key = host_key();
    let key_path = dir.join("id_ed25519");
    client_key
        .write_openssh_file(&key_path, LineEnding::LF)
        .expect("the test key is written");

    let server = TestServer::start_with(host_key(), "unused", 0, true, false).await;
    let session = connect(
        "127.0.0.1",
        server.port(),
        "tester",
        &Auth::Key {
            path: key_path.clone(),
        },
        24,
        80,
        Some(server.fingerprint()),
        &known,
    )
    .await
    .expect("public-key authentication succeeds");
    assert_eq!(session.user(), "tester");

    let missing = dir.join("not-a-key");
    let error = connect(
        "127.0.0.1",
        // Nothing listens here; a key that is loaded before the TCP connect reports `Key`,
        // which is the order this test exists to pin.
        9,
        "tester",
        &Auth::Key {
            path: missing.clone(),
        },
        24,
        80,
        None,
        &known,
    )
    .await
    .expect_err("an unreadable key is refused");
    assert!(
        matches!(error, SshError::Key { .. }),
        "an unreadable key is a typed key error, not {error:?}"
    );
    let text = error.to_string();
    assert!(
        !text.contains(&missing.to_string_lossy().to_string()),
        "the refusal must not log the key's path: {text}"
    );

    let relative = connect(
        "127.0.0.1",
        9,
        "tester",
        &Auth::Key {
            path: std::path::PathBuf::from("relative/id_ed25519"),
        },
        24,
        80,
        None,
        &known,
    )
    .await
    .expect_err("a relative key path is refused");
    assert!(matches!(relative, SshError::Key { .. }), "{relative:?}");
    assert!(
        !relative.to_string().contains("relative/id_ed25519"),
        "the refusal must not log the key's path: {relative}"
    );
}

#[tokio::test]
async fn an_ssh_session_round_trips_through_the_registry() {
    use std::sync::Arc;

    use summrise_core::SessionKind;

    use crate::capabilities::terminal::{
        CreateTarget, Kind, Limits, PtyError, PtyRegistry, SshTarget,
    };
    use crate::config::Release;
    use crate::store::Store;

    let dir = TempDir::new("ssh-registry");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).expect("the data directory is creatable");
    let store = Store::new(dir.join("install"), &data, Release::standalone());
    store
        .save(&store.initial())
        .expect("the fixture state saves");
    let registry = PtyRegistry::with_clock(
        store.clone(),
        Arc::new(tokio::sync::Mutex::new(())),
        Arc::new(|| 1_000),
        Limits::default(),
    );

    let server = TestServer::start(host_key(), "pw", 0).await;
    let auth = password("pw");
    let id = registry
        .create(
            summrise_core::Holder::install(),
            None,
            CreateTarget::Ssh(SshTarget {
                host: "127.0.0.1",
                port: server.port(),
                user: "tester",
                auth: &auth,
                host_key: None,
            }),
            24,
            80,
        )
        .await
        .expect("the ssh session starts");

    let info = &registry.list()[0];
    assert_eq!(info.id, id);
    assert_eq!(info.kind, Kind::Ssh, "the list names the session's kind");
    assert_eq!(
        info.shell,
        format!("tester@127.0.0.1:{}", server.port()),
        "the list names the remote target"
    );
    assert_eq!((info.rows, info.cols), (24, 80));
    assert_eq!(info.pid, None, "a remote shell has no local pid");

    let rows = store.load().expect("the state document loads").sessions;
    let row = rows
        .iter()
        .find(|row| row.id == id.as_str())
        .unwrap_or_else(|| panic!("the live session is in the state document: {rows:?}"));
    assert_eq!(row.kind, SessionKind::Ssh);
    assert_eq!(row.state, summrise_core::SessionState::Attached);

    registry
        .write(&id, b"echo REGISTRY-MARK\n")
        .await
        .expect("the command is written");
    let deadline = std::time::Instant::now() + MARKER_TIMEOUT;
    let mut cursor = 0;
    let mut text = String::new();
    while std::time::Instant::now() < deadline {
        let answer = registry.read(&id, cursor).expect("a live session reads");
        text.push_str(&String::from_utf8_lossy(&answer.data));
        cursor = answer.cursor;
        if text.contains("REGISTRY-MARK") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        text.contains("REGISTRY-MARK"),
        "the remote output arrives through the shared ring: {text:?}"
    );

    registry
        .resize(&id, 40, 120)
        .await
        .expect("a live session resizes");
    assert_eq!(
        (registry.list()[0].rows, registry.list()[0].cols),
        (40, 120)
    );

    registry.close(&id).await.expect("the session closes");
    assert!(registry.list().is_empty(), "a closed session is not listed");
    assert!(
        store
            .load()
            .expect("the state document loads")
            .sessions
            .iter()
            .all(|row| row.id != id.as_str()),
        "a closed session's state row is gone"
    );
    assert!(matches!(
        registry.read(&id, 0),
        Err(PtyError::UnknownSession { .. })
    ));
}

#[tokio::test]
async fn a_corrupt_pin_store_fails_closed() {
    let (_dir, known) = store("ssh-corrupt-store");
    std::fs::write(known.path(), b"this is not JSON").expect("the corrupt store is written");
    let server = TestServer::start(host_key(), "pw", 0).await;

    let error = connect(
        "127.0.0.1",
        server.port(),
        "tester",
        &password("pw"),
        24,
        80,
        None,
        &known,
    )
    .await
    .expect_err("a store that cannot be parsed must not become an empty trust table");

    assert!(
        matches!(error, SshError::HostKeyStore { .. }),
        "a corrupt store is a typed store error, not {error:?}"
    );
    assert_eq!(
        std::fs::read_to_string(known.path()).expect("the corrupt store still reads"),
        "this is not JSON",
        "a failed connection does not rewrite the store"
    );
}

/// A host certificate, generated once and embedded: the `ssh-key` crate parses certificates
/// but has no signing API, so a fixture cannot mint one at test time. It carries a public key
/// and a CA signature only, never private material.
const CERTIFICATE_HOST_KEY: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIK+GjkUwm7Z0cH2OzhBpoW9dx6CU72BNtm4iJaLjO6OJAAAAINm5OHn++/3rSWoSycjRhK7v+00VAESuy+SZ7DV+fodDAAAAAAAAAAAAAAACAAAADXN1bW1yaXNlLXRlc3QAAAANAAAACTEyNy4wLjAuMQAAAABrFkhFAAAAAGz3e8UAAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIMFktZ+nBg4mgoo4dbdmxEbCg2tAJq3Z8lm+3Wgikad0AAAAUwAAAAtzc2gtZWQyNTUxOQAAAECboJstYEIkzRP6WWHxdZ+gjhLUDOKcYNkNbWGVqklDenh2Coh/DA9oJhBYS38xANO5gmqvQAbVxp7p1Fel9i0K zss@zss";

/// A CERTIFICATE HOST KEY IS REFUSED, NOT PINNED AS ITS INNER KEY.
///
/// Since russh 0.63 the key-exchange callback sees `PublicKeyOrCertificate`. Reading a
/// certificate as `public_key()` and pinning that would trust the inner key under an identity
/// the pin never described, so the policy is to refuse certificates until certificate host
/// keys are a supported feature.
///
/// MUTATION: read `key.public_key()` unconditionally -> the certificate is accepted and pinned.
#[tokio::test]
async fn a_certificate_host_key_is_refused() {
    let (_dir, known) = store("ssh-certificate-host-key");
    let certificate = russh::keys::Certificate::from_openssh(CERTIFICATE_HOST_KEY)
        .expect("the fixture certificate parses");
    let mut handler = ClientHandler {
        host: "127.0.0.1".to_owned(),
        port: 22,
        expected: None,
        known_hosts: known,
        observed: ObservedKey::default(),
    };
    let error = handler
        .check_server_key(&PublicKeyOrCertificate::Certificate(certificate))
        .await
        .expect_err("a certificate host key is not a pinned key");
    assert!(
        matches!(error, SshError::Connect { .. }),
        "the refusal is a typed SSH error, not {error:?}"
    );
    assert!(
        error.to_string().contains("certificate host key"),
        "the refusal names the reason: {error}"
    );
}

/// A ZERO MAX-PACKET ANSWER IS A TYPED ERROR, NOT A STALL.
///
/// The channel-open confirmation carries the peer's maximum packet size, and a peer that
/// answers zero must not make a write wait on a window that can never be filled. The client
/// must answer with a typed error, and the runtime must keep running while it does.
///
/// MUTATION: drop the zero check in russh's `reserve_writable_chunk` (0.65 fixed it) -> the
/// write waits forever and the outer timeout fires.
#[tokio::test]
async fn a_zero_max_packet_server_is_a_typed_error_not_a_stall() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (_dir, known) = store("ssh-zero-max-packet");
    let server = TestServer::start_zero_max_packet(host_key(), "pw").await;
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticker = {
        let ticks = Arc::clone(&ticks);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                ticks.fetch_add(1, Ordering::SeqCst);
            }
        })
    };

    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        match connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &password("pw"),
            24,
            80,
            Some(server.fingerprint()),
            &known,
        )
        .await
        {
            Err(error) => Some(error),
            Ok(session) => session
                .write(
                    b"malformed server",
                    std::time::Instant::now() + Duration::from_secs(5),
                )
                .await
                .err(),
        }
    })
    .await
    .expect("the client must not hang on a zero max-packet server");
    ticker.abort();

    let error = outcome.expect("a zero max-packet server must not silently accept the write");
    assert!(
        matches!(
            error,
            SshError::Channel { .. } | SshError::Backend { .. } | SshError::WriteTimeout
        ),
        "the refusal is a typed SSH error, not {error:?}"
    );
    assert!(
        ticks.load(Ordering::SeqCst) > 0,
        "the runtime kept running while the client was busy"
    );
}

/// THE LOCKFILE THE BINARY IS BUILT FROM PINS THE PATCHED SSH STACK.
///
/// The behavioural tests prove today's dependency behaves, but none of them notices a
/// lockfile regression (russh back to 0.55, the forked ssh-key crate returning). This guard
/// reads `device/Cargo.lock` itself and fails if the russh family moves back below the
/// versions that clear the known advisories (RUSTSEC-2026-0495, RUSTSEC-2026-0153).
#[test]
fn the_lockfile_pins_the_patched_russh_family() {
    fn parse(version: &str) -> (u64, u64, u64) {
        let mut parts = version
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    }
    fn version_of<'a>(lock: &'a str, package: &str) -> Option<&'a str> {
        lock.split("[[package]]").skip(1).find_map(|block| {
            let mut name = None;
            let mut version = None;
            for line in block.lines() {
                let line = line.trim();
                if let Some(value) = line.strip_prefix("name = \"") {
                    name = value.strip_suffix('"');
                } else if let Some(value) = line.strip_prefix("version = \"") {
                    version = value.strip_suffix('"');
                }
            }
            (name == Some(package)).then_some(version).flatten()
        })
    }

    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
        .expect("the device workspace lockfile is readable");
    let russh = version_of(&lock, "russh").expect("russh is a locked dependency");
    assert!(
        parse(russh) >= (0, 65, 0),
        "russh {russh} is below the patched 0.65.0 (RUSTSEC-2026-0495)"
    );
    let cryptovec =
        version_of(&lock, "russh-cryptovec").expect("russh-cryptovec is a locked dependency");
    assert!(
        parse(cryptovec) >= (0, 60, 3),
        "russh-cryptovec {cryptovec} is below the patched 0.60.3 (RUSTSEC-2026-0153)"
    );
    assert!(
        version_of(&lock, "internal-russh-forked-ssh-key").is_none(),
        "the forked ssh-key crate is back in the lockfile"
    );
}
