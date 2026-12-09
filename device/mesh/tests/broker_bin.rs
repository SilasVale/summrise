//! The broker binary's contract: one line on stdout, and it is the address
//! the broker is actually serving on.
//!
//! The spawn is the point. Every other broker test drives the router in
//! process; this one proves the process starts, prints a parseable address,
//! and answers on it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use summrise_mesh::keys;
use summrise_mesh::{endpoint, Identity};

/// Kill and reap the broker even when an assertion panics.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Wait for a child to exit, or kill it and fail: a broker that keeps serving
/// where the boundary should refuse is exactly the bug the test names.
fn wait_for_exit(child: &mut Child, within: Duration) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now() + within;
    loop {
        if let Some(status) = child.try_wait().expect("the broker's status is readable") {
            return status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the broker was still serving after {within:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The first line a child writes to `stream`.
fn first_line(stream: impl Read) -> String {
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("the broker writes a line");
    line
}

/// A unique path under the system temporary directory: tests run in parallel
/// and must not share a file.
fn temp_path(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "summrise-broker-bin-{tag}-{}-{unique}",
        std::process::id()
    ))
}

/// Remove the file at the end of the test, including on a panic.
struct TempFile(PathBuf);

impl TempFile {
    fn new(tag: &str) -> Self {
        Self(temp_path(tag))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn as_arg(&self) -> &str {
        self.0.to_str().expect("the temporary path is UTF-8")
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Write an identity file in the device's format (hex seed, owner-only on
/// Unix) and return the identity it holds.
fn write_identity(path: &Path) -> Identity {
    let identity = Identity::generate();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).expect("the identity file is creatable");
    writeln!(file, "{}", keys::hex_encode(&identity.private_bytes())).expect("the seed is written");
    identity
}

/// Send `request` over a TLS connection that pins `pin_hex` and read the
/// answer. The pin is the only authentication: the certificate carries no name
/// the client checks.
fn tls_exchange(address: SocketAddr, pin_hex: &str, request: &[u8]) -> String {
    let pin = Identity::public_from_hex(pin_hex).expect("the pin is a public key");
    let config = endpoint::rustls_client_config_with_alpn(Some(pin), b"http/1.1")
        .expect("the client config builds");
    let server_name = rustls::pki_types::ServerName::try_from("localhost").expect("a server name");
    let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
        .expect("the client connection builds");
    let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .expect("the broker accepts a connection");
    tcp.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a read timeout is settable");
    tcp.set_write_timeout(Some(Duration::from_secs(5)))
        .expect("a write timeout is settable");
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    stream.write_all(request).expect("the request is writable");
    let mut response = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => response.extend_from_slice(&buffer[..count]),
            // The broker closes without a close_notify after `Connection: close`.
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&response).into_owned()
}

#[test]
fn the_broker_prints_the_address_it_serves_on() {
    let mut broker = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
            .args(["--bind", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the broker binary starts"),
    );

    let mut line = String::new();
    let bytes = BufReader::new(broker.0.stdout.take().expect("stdout is piped"))
        .read_line(&mut line)
        .expect("the broker prints a line");
    assert!(bytes > 0, "the broker printed nothing on stdout");

    let address: SocketAddr = line
        .trim()
        .parse()
        .expect("stdout's one line is the bound socket address");
    assert!(address.ip().is_loopback(), "the default bind is loopback");
    assert_ne!(address.port(), 0, "a bound ephemeral port is not zero");

    // The printed address must be the broker's, not just a plausible one.
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .expect("the printed address accepts a connection");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a read timeout is settable");
    stream
        .write_all(b"GET /payload HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .expect("the request is writable");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("the broker answers and closes");
    assert!(
        response.starts_with("HTTP/1.1 404"),
        "the printed address is the broker, which has no payload route: {response}"
    );
}

#[test]
fn a_wildcard_bind_is_refused_without_the_override() {
    let mut broker = Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
        .args(["--bind", "0.0.0.0:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the broker binary starts");

    let status = wait_for_exit(&mut broker, Duration::from_secs(10));
    let output = broker
        .wait_with_output()
        .expect("the broker's output is readable");
    assert_eq!(
        status.code(),
        Some(2),
        "a refused bind is a usage error, not a served broker: {output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("plaintext"),
        "the refusal names the plaintext control plane: {stderr:?}"
    );
}

#[test]
fn the_public_bind_override_warns_and_serves() {
    let mut broker = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
            .args(["--allow-public-bind", "--bind", "0.0.0.0:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the broker binary starts"),
    );

    let line = first_line(broker.0.stdout.take().expect("stdout is piped"));
    assert!(
        !line.is_empty(),
        "the overridden broker still prints its address"
    );
    let address: SocketAddr = line
        .trim()
        .parse()
        .expect("stdout's one line is the bound socket address");
    assert!(
        address.ip().is_unspecified(),
        "the override binds the wildcard it was given: {address}"
    );

    let warning = first_line(broker.0.stderr.take().expect("stderr is piped"));
    assert!(
        warning.contains("plaintext"),
        "the override warns that the control plane is plaintext: {warning:?}"
    );
}

#[test]
fn init_identity_prints_the_pin_and_writes_a_private_file() {
    let file = TempFile::new("init");
    let output = Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
        .args(["--init-identity", file.as_arg()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the broker binary runs");
    assert!(output.status.success(), "a fresh mint succeeds: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pin = stdout
        .trim()
        .strip_prefix("pin ")
        .expect("stdout is the pin line");
    assert_eq!(pin.len(), 64, "a pin is 32 bytes of hex");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file.path())
            .expect("the identity file exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "a private key is owner-only");
    }

    let text = std::fs::read_to_string(file.path()).expect("the identity file is readable");
    let seed: [u8; 32] = keys::hex_decode(text.trim())
        .expect("the file holds hex")
        .try_into()
        .expect("the file holds one 32-byte seed");
    let identity = Identity::from_private_bytes(seed);
    assert_eq!(
        identity.public_hex(),
        pin,
        "the printed pin is the file's public key"
    );

    let second = Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
        .args(["--init-identity", file.as_arg()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the broker binary runs");
    assert_eq!(
        second.status.code(),
        Some(2),
        "a second mint never overwrites a published key: {second:?}"
    );
}

#[test]
fn a_tls_broker_answers_over_tls_and_refuses_plaintext() {
    let file = TempFile::new("tls-serve");
    let identity = write_identity(file.path());
    let mut broker = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
            .args(["--bind", "127.0.0.1:0", "--tls-identity", file.as_arg()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the broker binary starts"),
    );

    let line = first_line(broker.0.stdout.take().expect("stdout is piped"));
    let address: SocketAddr = line
        .trim()
        .parse()
        .expect("stdout's one line is the bound socket address");

    let request = format!(
        "GET /lookup/{}?now_ms=0 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        Identity::generate().public_hex()
    );
    let response = tls_exchange(address, &identity.public_hex(), request.as_bytes());
    assert!(
        response.starts_with("HTTP/1.1 404"),
        "a TLS client reaches the broker, which has no such peer: {response:?}"
    );

    // The same bytes without TLS are not HTTP: the listener speaks TLS only.
    let mut plain = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .expect("the broker accepts a connection");
    plain
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a read timeout is settable");
    plain
        .write_all(request.as_bytes())
        .expect("the request is writable");
    let mut answer = Vec::new();
    let _ = plain.read_to_end(&mut answer);
    let answer = String::from_utf8_lossy(&answer);
    assert!(
        !answer.starts_with("HTTP/1.1"),
        "a plaintext client is not served: {answer:?}"
    );
}

#[test]
fn a_tls_broker_may_bind_the_wildcard() {
    let file = TempFile::new("tls-wildcard");
    let identity = write_identity(file.path());
    let mut broker = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_summrise-broker"))
            .args(["--bind", "0.0.0.0:0", "--tls-identity", file.as_arg()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the broker binary starts"),
    );

    let line = first_line(broker.0.stdout.take().expect("stdout is piped"));
    let address: SocketAddr = line
        .trim()
        .parse()
        .expect("stdout's one line is the bound socket address");
    assert!(
        address.ip().is_unspecified(),
        "the wildcard bind was served: {address}"
    );

    let pin_line = first_line(broker.0.stderr.take().expect("stderr is piped"));
    assert!(
        pin_line.contains("TLS on") && pin_line.contains(&identity.public_hex()),
        "the startup line says TLS is on and names the pin: {pin_line:?}"
    );
}
