//! The broker binary's contract: one line on stdout, and it is the address
//! the broker is actually serving on.
//!
//! The spawn is the point. Every other broker test drives the router in
//! process; this one proves the process starts, prints a parseable address,
//! and answers on it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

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
