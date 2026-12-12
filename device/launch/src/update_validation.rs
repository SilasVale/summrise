//! Proving a candidate build before it may replace the running app.
//!
//! Extracted verbatim from `lib.rs` (first split cut): the staged pair is
//! signature- and digest-checked (`validate_staged_update` and friends), and
//! the started child then has to prove itself with two matching
//! `/api/health` answers (`wait_healthy`). Nothing here moves a pointer or
//! writes an install file; callers in `lib.rs`/`win.rs` sequence the two
//! proofs around the swap/install transaction. Every public item is
//! re-exported from the crate root, so public paths are unchanged.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{
    load_sidecar, parse_pubkey, sha256_file, verify_signature, Sidecar, HEALTH_CONSECUTIVE_PROBES,
    LAUNCHER_PUBKEY_HEX, RELEASE_PUBKEY_HEX,
};

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The staged pair
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// A staged artifact whose signature and digest have been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedPair {
    /// The artifact path the pair was read from.
    pub exe: PathBuf,
    /// The sidecar path the pair was read from.
    pub sidecar_path: PathBuf,
    /// The verified signed facts.
    pub sidecar: Sidecar,
}

/// Verify a staged binary and sidecar with the **release** key.
///
/// This is the one call every update path makes (`swap.request.json` and the operator's `--apply`):
/// the app writes the staged sidecar from a manifest it verified with its own
/// `SUMMRISE_RELEASE_PUBKEY`, so the launcher must check it with that same key. Using the launcher
/// key here would refuse every genuine update on a correctly two-keyed install (C1).
pub fn validate_staged_update(
    staged_exe: &Path,
    staged_sidecar: &Path,
) -> Result<StagedPair, String> {
    validate_staged_pair(staged_exe, staged_sidecar, RELEASE_PUBKEY_HEX)
}

/// The keys that may sign a version directory handed to `--install-version`.
///
/// Two producers stage a version directory, and they are signed by different compile-time keys:
///
/// - the **device's updater** stages `versions/<release>/` from a release document and signs with
///   the release key ([`validate_staged_update`]);
/// - the **installer** stages `versions/<setup version>/` from the pair the setup ships, whose
///   sidecar is the first-generation sidecar signed with the launcher key.
///
/// Both keys are embedded in this binary at build time and neither can be supplied at runtime, so
/// accepting either here does not make the signature optional. What makes a candidate current is
/// still the probe, not the signature alone. `--apply` stays release-key-only: it is the updater's
/// path and never runs from a setup.
pub const INSTALL_VERSION_PUBKEYS: [&str; 2] = [RELEASE_PUBKEY_HEX, LAUNCHER_PUBKEY_HEX];

/// Verify an `--install-version` pair with either key that stages a version directory.
pub fn validate_install_version(
    staged_exe: &Path,
    staged_sidecar: &Path,
) -> Result<StagedPair, String> {
    validate_install_version_with(staged_exe, staged_sidecar, &INSTALL_VERSION_PUBKEYS)
}

/// [`validate_install_version`] with an explicit key list, for the two-key tests.
///
/// Every key is tried; the reported reason names each refusal, so a pair signed by the wrong key
/// says so instead of hiding behind the first attempt's error.
pub fn validate_install_version_with(
    staged_exe: &Path,
    staged_sidecar: &Path,
    pubkeys_hex: &[&str],
) -> Result<StagedPair, String> {
    let mut reasons = Vec::with_capacity(pubkeys_hex.len());
    for key in pubkeys_hex {
        match validate_staged_pair(staged_exe, staged_sidecar, key) {
            Ok(pair) => return Ok(pair),
            Err(reason) => reasons.push(reason),
        }
    }
    Err(reasons.join("; "))
}

/// Verify a staged binary and sidecar against an explicit key.
///
/// Production callers use [`validate_staged_update`] (the release key); this form exists for the
/// two-key tests and for `--apply`'s historical entry point.
pub fn validate_staged_pair(
    staged_exe: &Path,
    staged_sidecar: &Path,
    pubkey_hex: &str,
) -> Result<StagedPair, String> {
    let pubkey =
        parse_pubkey(pubkey_hex).map_err(|error| format!("refusing the update: {error}"))?;
    let sidecar =
        load_sidecar(staged_sidecar).map_err(|error| format!("refusing the update: {error}"))?;
    verify_signature(&sidecar, &pubkey).map_err(|error| format!("refusing the update: {error}"))?;
    if !staged_exe.is_file() {
        return Err(format!(
            "refusing the update: staged artifact {} is missing",
            staged_exe.display()
        ));
    }
    match sha256_file(staged_exe) {
        Ok(hash) if hash.eq_ignore_ascii_case(&sidecar.sha256) => Ok(StagedPair {
            exe: staged_exe.to_path_buf(),
            sidecar_path: staged_sidecar.to_path_buf(),
            sidecar,
        }),
        Ok(hash) => Err(format!(
            "refusing the update: staged hash {hash} does not match {}",
            sidecar.sha256
        )),
        Err(error) => Err(format!(
            "refusing the update: cannot hash {}: {error}",
            staged_exe.display()
        )),
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The build-bound health probe
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// The app's `/api/health` document: the release version and the pid that is serving.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HealthDocument {
    /// `"ok"` when the app is serving.
    pub status: String,
    /// The release version from the child's `--release-version` argv.
    pub version: String,
    /// The serving process.
    pub pid: u32,
}

/// Why a health answer did not prove the started build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HealthError {
    /// The connection could not be opened or written.
    Unreachable(String),
    /// The response was unreadable or did not carry the health JSON document.
    Malformed(String),
    /// The status line was not 200.
    Status(u16),
    /// The body was 200 JSON but not the healthy status.
    NotOk(String),
    /// The serving build is not the one the launcher started.
    WrongVersion { expected: String, got: String },
    /// Another process (usually the old app) is answering the port.
    WrongPid { expected: u32, got: u32 },
}

impl fmt::Display for HealthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HealthError::Unreachable(error) => write!(f, "health is unreachable: {error}"),
            HealthError::Malformed(error) => write!(f, "health is malformed: {error}"),
            HealthError::Status(status) => write!(f, "/api/health answered {status}"),
            HealthError::NotOk(status) => write!(f, "/api/health status is {status:?}, not \"ok\""),
            HealthError::WrongVersion { expected, got } => {
                write!(f, "/api/health reports version {got:?}, not {expected:?}")
            }
            HealthError::WrongPid { expected, got } => {
                write!(
                    f,
                    "/api/health reports pid {got}, not the started child {expected}"
                )
            }
        }
    }
}

impl std::error::Error for HealthError {}

/// Parse one HTTP response and require it to prove `expected_version` served from
/// `expected_pid`. The body, not just the status line, is the point (fix design F4).
pub fn parse_health_response(
    response: &[u8],
    expected_version: &str,
    expected_pid: u32,
) -> Result<HealthDocument, HealthError> {
    let (head, body) = match response.windows(4).position(|window| window == b"\r\n\r\n") {
        Some(index) => (&response[..index], &response[index + 4..]),
        None => {
            return Err(HealthError::Malformed(
                "the response has no header/body separator".to_string(),
            ))
        }
    };
    let head = String::from_utf8_lossy(head);
    let status_line = head.lines().next().unwrap_or_default();
    let mut parts = status_line.split_whitespace();
    let protocol = parts.next().unwrap_or_default();
    if protocol != "HTTP/1.0" && protocol != "HTTP/1.1" {
        return Err(HealthError::Malformed(format!(
            "the status line is not HTTP: {status_line:?}"
        )));
    }
    let status: u16 = parts
        .next()
        .and_then(|status| status.parse().ok())
        .ok_or_else(|| HealthError::Malformed(format!("the status line: {status_line:?}")))?;
    if status != 200 {
        return Err(HealthError::Status(status));
    }
    let document: HealthDocument = serde_json::from_slice(body).map_err(|error| {
        HealthError::Malformed(format!(
            "the body is not a health document ({error}): {:?}",
            String::from_utf8_lossy(body)
        ))
    })?;
    if document.status != "ok" {
        return Err(HealthError::NotOk(document.status));
    }
    if document.version != expected_version {
        return Err(HealthError::WrongVersion {
            expected: expected_version.to_string(),
            got: document.version,
        });
    }
    if document.pid != expected_pid {
        return Err(HealthError::WrongPid {
            expected: expected_pid,
            got: document.pid,
        });
    }
    Ok(document)
}

/// One unauthenticated probe of the app's health endpoint, judged against the expected build.
pub fn probe_health(
    port: u16,
    expected_version: &str,
    expected_pid: u32,
) -> Result<HealthDocument, HealthError> {
    const MAX_RESPONSE_BYTES: usize = 64 * 1024;

    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))
        .map_err(|error| HealthError::Unreachable(error.to_string()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1_000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream
        .write_all(b"GET /api/health HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .map_err(|error| HealthError::Unreachable(error.to_string()))?;

    let mut response = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if response.len() + read > MAX_RESPONSE_BYTES {
                    return Err(HealthError::Malformed(
                        "the response is larger than 64 KiB".to_string(),
                    ));
                }
                response.extend_from_slice(&buffer[..read]);
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                break
            }
            Err(error) => return Err(HealthError::Unreachable(error.to_string())),
        }
    }
    parse_health_response(&response, expected_version, expected_pid)
}

/// Poll until [`HEALTH_CONSECUTIVE_PROBES`] matching answers in a row arrive, or `timeout` elapses.
///
/// A single 200 is not proof: an old app (or an unrelated process) can still answer the port. The
/// pid and version bind the answer to the child the supervisor started.
pub fn wait_healthy(
    port: u16,
    expected_version: &str,
    expected_pid: u32,
    timeout: Duration,
    should_stop: impl Fn() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    let mut consecutive = 0u8;
    loop {
        // A service stop must not wait out a ten-second probe while the SCM counts down.
        if should_stop() {
            return false;
        }
        match probe_health(port, expected_version, expected_pid) {
            Ok(_) => {
                consecutive = consecutive.saturating_add(1);
                if consecutive >= HEALTH_CONSECUTIVE_PROBES {
                    return true;
                }
            }
            Err(_) => consecutive = 0,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
