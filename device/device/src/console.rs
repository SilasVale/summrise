//! The console client: the device's one outbound WebSocket to the operator's console.
//!
//! The design's operator path dials out (design §5.2): the device opens one channel to
//! `<console>/devices/<id>/channel`, the console authenticates it with the token registration
//! issued, and every frame on that socket is one MCP exchange plus the grant that authorizes it.
//! There is no inbound port, and the console is optional: without `--console-url` and
//! `--console-token-file` this module is never started and the device behaves exactly as before.
//!
//! A frame is `{"id","mcp":{...},"grant":{"grant":{...},"signature":"..."}}`; the device answers
//! `{"id","result":{...}}` or `{"id","error":{...}}`. The id correlates the answer with the
//! console's waiter, so an answer is never attached to a different frame.
//!
//! The grant is re-verified here, offline, against the console key compiled into the device: the
//! console already verified it when the operator's request arrived, but a frame is only as
//! trustworthy as the endpoint that delivered it, and the device is the last party that can check
//! the bytes for itself. The check is [`crate::remote::admit`] — the same function a mesh channel
//! calls, so the signature, the device, the expiry and the tool scope are one implementation on
//! both remote transports. Only then does the request reach the same `authorize` path the loopback
//! MCP surface uses.
//!
//! The connection is one at a time and reconnects for as long as the process runs: an exponential
//! backoff starts at one second and caps at sixty. The console replaces a device's channel when a
//! new one arrives, so a reconnect after a network change does not need a console-side cleanup.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use tokio::task::JoinHandle;

use crate::config::{CONSOLE_TOKEN_FLAG, CONSOLE_URL_FLAG};
use crate::mcp::DeviceServer;
use crate::node;
use summrise_protocol::enrollment::EnrollmentError;

mod attempt;
mod endpoint;
mod follow;
mod frames;
mod serve;

#[cfg(test)]
use crate::config::Config;
#[cfg(test)]
use crate::node::WorkspacePin;
#[cfg(test)]
use crate::remote::{self, RemoteFrame};
#[cfg(test)]
use attempt::refusal_status;
use attempt::{connect, record_attempt, ConnectError};
pub use attempt::{last_attempt, RetryNote};
#[cfg(test)]
use endpoint::percent_encode;
#[cfg(test)]
use endpoint::{channel_url, parse_console_key, parse_enrollment};
pub(crate) use endpoint::{pinned_console_key, ConsoleEndpoint};
#[cfg(test)]
use follow::{lock_streams, spawn_events};
#[cfg(test)]
use follow::{utf8_chunks, FOLLOW_CHUNK};
#[cfg(test)]
use frames::{handle_control, status_frame, DEVICE_BUSY_CODE, DEVICE_BUSY_MESSAGE};
#[cfg(test)]
use futures_util::SinkExt;
#[cfg(test)]
use futures_util::StreamExt;
#[cfg(test)]
use serde_json::Value;
use serve::serve;
pub(crate) use serve::Outbound;
#[cfg(test)]
use serve::{serve_with_in_flight, MAX_IN_FLIGHT_FRAMES};
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::fs;

/// The environment variable that turns the node identity check on.
///
/// It is read directly, the `SUMMRISE_OPS_STREAM` precedent in `http.rs`: there is no `Config`
/// field, so the flag itself is the rollback - unset it, or deploy the prior signed binary.
const NODE_ENV: &str = "SUMMRISE_NODE";

/// Whether the node identity check is on: only the literal `"1"`.
///
/// No trimming and no case folding: unset, empty, `0`, `true`, `on` and any other spelling are
/// off, so no off-path byte can change behaviour.
fn node_check_enabled() -> bool {
    node_check_from(std::env::var(NODE_ENV).ok().as_deref())
}

fn node_check_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The placeholder that ships when no console grant key was configured at build time.
///
/// All-zero is not a point anybody signs with: [`parse_console_key`] refuses it by name, so a build
/// that pins no console key accepts no console frame. This is the same compile-time seam as the
/// release key: a key the running service could replace would make the signature optional.
pub(crate) const PLACEHOLDER_CONSOLE_GRANT_KEY_HEX: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// The console grant public key, embedded at build time from `SUMMRISE_CONSOLE_GRANT_KEY`.
pub(crate) const CONSOLE_GRANT_KEY_HEX: &str = match option_env!("SUMMRISE_CONSOLE_GRANT_KEY") {
    Some(key) => key,
    None => PLACEHOLDER_CONSOLE_GRANT_KEY_HEX,
};

/// Why the console link could not be started.
#[derive(Debug)]
pub(crate) enum ConsoleError {
    /// One of the two console flags was given without the other.
    IncompleteConfig,
    /// The token file could not be read.
    Unreadable {
        /// The path as given.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// The token file is not a registration response or `<id> <token>`.
    MalformedEnrollment {
        /// The path as given.
        path: PathBuf,
        /// What the file must contain.
        expected: &'static str,
    },
    /// The URL is not an absolute `ws`, `wss`, `http` or `https` URL.
    BadUrl(String),
    /// A plaintext `ws://` channel to a host that is not this machine, without the operator's
    /// explicit `allow_plaintext` in `console.json`.
    PlaintextChannel {
        /// The host the URL named.
        host: String,
    },
    /// Windows read the token file's DACL and it allows more than SYSTEM and Administrators.
    #[cfg(windows)]
    Insecure {
        /// The token file as given.
        path: PathBuf,
        /// The read-back's refusal.
        detail: String,
    },
    /// `SUMMRISE_NODE=1`: the node's own identity could not be read to compare with the channel.
    NodeIdentity {
        /// The id the console channel's token file names.
        channel_id: String,
        /// The token file that named it.
        channel_file: PathBuf,
        /// The node view's refusal: no identity, an unusable one, or a non-node id.
        source: crate::node::NodeError,
    },
    /// `SUMMRISE_NODE=1`: the console channel's id and this node's id are different keys.
    IdentityMismatch {
        /// The id the console channel's token file names.
        channel_id: String,
        /// The token file that named it.
        channel_file: PathBuf,
        /// The id this device's identity names.
        node_id: String,
        /// The identity file that named it.
        identity_file: PathBuf,
    },
    /// A stored credential is present but is not a credential this device can accept.
    Credential {
        /// The token file that carried it.
        path: PathBuf,
        /// The closed-set reason; never an id, workspace, signature, token or seed.
        reason: EnrollmentError,
    },
    /// A credential names a different node than this device's identity. Both ids are public keys,
    /// so naming them helps an operator; the token, the seed and the workspace never appear.
    CredentialMismatch {
        /// This device's node id.
        node_id: String,
        /// The node id the credential named.
        credential_id: String,
        /// The token file that carried the credential.
        channel_file: PathBuf,
    },
    /// A credential was present but this build pins no console key to verify it.
    CredentialKey {
        /// The token file that carried it.
        path: PathBuf,
    },
}

impl std::fmt::Display for ConsoleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConsoleError::IncompleteConfig => write!(
                f,
                "{CONSOLE_URL_FLAG} and {CONSOLE_TOKEN_FLAG} must be given together"
            ),
            ConsoleError::Unreadable { path, source } => {
                write!(
                    f,
                    "{CONSOLE_TOKEN_FLAG}: cannot read {}: {source}",
                    path.display()
                )
            }
            ConsoleError::MalformedEnrollment { path, expected } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {} must contain {expected}",
                path.display()
            ),
            ConsoleError::BadUrl(url) => {
                write!(
                    f,
                    "{CONSOLE_URL_FLAG}: '{url}' is not a ws:// or wss:// URL"
                )
            }
            ConsoleError::PlaintextChannel { host } => write!(
                f,
                "{CONSOLE_URL_FLAG}: refusing a plaintext ws:// channel to '{host}': the \
                 registration token would cross the network in the clear. Use https:// (wss), or \
                 set \"allow_plaintext\": true in {} for a console on a trusted network.",
                crate::config::CONSOLE_FILE
            ),
            #[cfg(windows)]
            ConsoleError::Insecure { path, detail } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: refusing {}: {detail}",
                path.display()
            ),
            ConsoleError::NodeIdentity {
                channel_id,
                channel_file,
                source,
            } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {NODE_ENV}=1: the console channel {} names {channel_id}, \
                 but this device has no usable node identity: {source}. The channel and the mesh \
                 must present one id; unset {NODE_ENV} to skip the check.",
                channel_file.display()
            ),
            ConsoleError::IdentityMismatch {
                channel_id,
                channel_file,
                node_id,
                identity_file,
            } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {NODE_ENV}=1: the console channel {} names {channel_id}, \
                 but this device's identity {} is {node_id}. A grant names one device, so the \
                 channel and the mesh must present one id; unset {NODE_ENV} to skip the check.",
                channel_file.display(),
                identity_file.display()
            ),
            ConsoleError::Credential { path, reason } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {} carries a credential that cannot be accepted: {reason}",
                path.display()
            ),
            ConsoleError::CredentialMismatch {
                node_id,
                credential_id,
                channel_file,
            } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {} carries a credential naming node {credential_id}, but \
                 this device's identity is {node_id}. Unset {NODE_ENV} to skip the check.",
                channel_file.display()
            ),
            ConsoleError::CredentialKey { path } => write!(
                f,
                "{CONSOLE_TOKEN_FLAG}: {} carries a credential, but this build pins no console key \
                 to verify it",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ConsoleError {}

/// Why the pinned console key cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyError {
    /// The build carries the all-zero placeholder, so no console frame can be trusted.
    Placeholder,
    /// The configured key is not a valid Ed25519 public key in hex.
    BadKey,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyError::Placeholder => write!(
                f,
                "the device was built with the placeholder console grant key (set \
                 SUMMRISE_CONSOLE_GRANT_KEY at build time to trust console frames)"
            ),
            KeyError::BadKey => write!(
                f,
                "the console grant key is not 32 bytes of Ed25519 public key hex"
            ),
        }
    }
}

impl std::error::Error for KeyError {}

/// The machine's own name, as the operator would recognise it in a list.
///
/// Windows names a machine with `COMPUTERNAME` (`desktop-9vh92bj`); the variable may also be unset in
/// a service that inherited nothing, in which case the console shows no name rather than a guess.
pub(crate) fn host_name() -> Option<String> {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Start the console link, or do nothing (and say why) when the build pins no usable key.
pub(crate) fn spawn(endpoint: ConsoleEndpoint, server: DeviceServer) -> JoinHandle<()> {
    // The channel is authenticated by this device's registration token. A pinned key only adds a
    // signature over console frames; a build without one must keep the channel (a permission limit
    // that can strand a machine is worse than an unverified frame on a channel we already trust).
    let key = match pinned_console_key() {
        Ok(key) => Some(key),
        Err(error) => {
            eprintln!("summrise-device: console frames are unsigned: {error}");
            None
        }
    };
    eprintln!(
        "summrise-device: opening the console channel at {}",
        endpoint.channel_url
    );
    spawn_with_key(endpoint, server, key)
}

/// The testable half of [`spawn`]: one key, one endpoint, one handler.
pub(crate) fn spawn_with_key(
    endpoint: ConsoleEndpoint,
    server: DeviceServer,
    key: Option<VerifyingKey>,
) -> JoinHandle<()> {
    // The pinned revocation snapshot is re-verified from disk before the channel connects: a
    // revoked peer must be refused after an offline restart, not only after the next frame.
    if let (Some(key), Some(pin)) = (key.as_ref(), endpoint.pin()) {
        match server.revocations().load(key, pin.workspace()) {
            Ok(Some(epoch)) => eprintln!(
                "summrise-device: the peer revocation snapshot at epoch {epoch} is loaded"
            ),
            Ok(None) => {}
            Err(error) => {
                eprintln!("summrise-device: the peer revocation snapshot was not loaded: {error}")
            }
        }
    }
    tokio::spawn(async move { run(endpoint, server, key).await })
}

/// Connect forever: one socket at a time, with a 1 s → 60 s backoff between attempts.
async fn run(endpoint: ConsoleEndpoint, server: DeviceServer, key: Option<VerifyingKey>) {
    // P3-2's verified credential pin is merged monotonically into the boot's pin: the boot seeded
    // it from the same credential before serving, and a reconnect must never overwrite a
    // confirmation or lower the floor.
    if let Some(pin) = endpoint.pin() {
        node::merge_pin(pin.clone());
    }
    let mut attempt: u8 = 1;
    let mut note: Option<RetryNote> = None;
    // The device's own liveness view: when its channel was last observed active. It lives only in
    // this process, so a gap is derived at read time rather than a stored fact.
    let mut last_channel_activity: Option<std::time::Instant> = None;
    loop {
        record_attempt(&note);
        match connect(&endpoint, note.as_ref()).await {
            Ok(socket) => {
                // The channel coming back is the machine's wake signal: while it was away the
                // process kept running, so no start fired and the schedule may have fired into
                // sleep. The checker decides whether this connection is a wake (first after a
                // start, or more than five minutes away) and its own guard decides whether to
                // check; the check is a task so a slow mirror never delays the channel.
                if let Some(check) = server.update_checker() {
                    drop(check.clone().note_channel_connected());
                }
                // A connection that opened is a success, but a connection that never served a
                // frame is not: a console that accepts and immediately drops must back off like
                // any other failure instead of being retried once a second forever.
                if serve(
                    socket,
                    &endpoint,
                    &server,
                    key.as_ref(),
                    &mut last_channel_activity,
                )
                .await
                {
                    attempt = 1;
                    note = None;
                } else {
                    note = Some(RetryNote {
                        attempts: attempt,
                        reason: "the console accepted the channel and then dropped it".to_owned(),
                    });
                }
            }
            Err(ConnectError::Refused(status)) => {
                // A refusal is the console's answer, not a network problem: the token this device
                // registered with is gone (the operator revoked it). Retrying cannot fix that, and a
                // loop that retried for ever would bury the one sentence the operator needs.
                eprintln!(
                    "summrise-device: the console refused this device (HTTP {status}); it will not retry. \
                     Re-enroll with `summrise-device --enroll <console-url> <code> --force`.",
                );
                return;
            }
            Err(ConnectError::Other(error)) => {
                eprintln!(
                    "summrise-device: cannot reach the console at {}: {error}",
                    endpoint.channel_url
                );
                note = Some(RetryNote {
                    attempts: attempt,
                    reason: error,
                });
            }
        }

        let delay = summrise_core::mesh::backoff(attempt);
        tokio::time::sleep(Duration::from_millis(delay)).await;
        attempt = attempt.saturating_add(1);
    }
}

#[cfg(test)]
#[cfg(test)]
mod tests;
