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

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::ClientRequestBuilder;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::config::{Config, CONSOLE_TOKEN_FLAG, CONSOLE_URL_FLAG};
use crate::identity;
use crate::mcp::{Arrival, Caller, DeviceServer};
use crate::node::{self, Node, WorkspacePin};
use crate::remote::{self, RemoteFrame};
use summrise_protocol::enrollment::{Enrollment, EnrollmentEnvelope, EnrollmentError};

/// How long one connect attempt may take before it is a failure to retry.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Everything one console connection needs, loaded once at startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConsoleEndpoint {
    /// The full socket URL, including `/devices/<id>/channel`.
    pub(crate) channel_url: String,
    /// This device's id: the lowercase hex of its registered Ed25519 public key.
    pub(crate) device_id: String,
    /// The registration token, as lowercase hex.
    pub(crate) token: String,
    /// The workspace and epoch floor from a verified credential, when the token file carries one.
    pub(crate) pin: Option<WorkspacePin>,
}

impl ConsoleEndpoint {
    /// The workspace/epoch pin learned from a verified credential, when the file carried one.
    ///
    /// P3-2 establishes the pin; P3-3/P3-4 are its readers.
    #[allow(dead_code)]
    pub(crate) fn pin(&self) -> Option<&WorkspacePin> {
        self.pin.as_ref()
    }

    /// Load the endpoint from the device's configuration, or `None` when the link is off.
    pub(crate) fn from_config(config: &Config) -> Result<Option<ConsoleEndpoint>, ConsoleError> {
        Self::from_config_with_key(config, pinned_console_key().ok())
    }

    /// The same load with an explicit console key: production pins one at build time, the tests
    /// supply their own so verification is exercised without a signed release build.
    fn from_config_with_key(
        config: &Config,
        console_key: Option<VerifyingKey>,
    ) -> Result<Option<ConsoleEndpoint>, ConsoleError> {
        let (Some(url), Some(token_file)) = (&config.console_url, &config.console_token_file)
        else {
            return match (&config.console_url, &config.console_token_file) {
                (None, None) => Ok(None),
                _ => Err(ConsoleError::IncompleteConfig),
            };
        };

        // Windows: the registration token is a channel credential. A copy that inherited a looser
        // DACL (a restored backup, a hand copy, a file from a pre-protection install) is refused by
        // the same read-back the writers run, not used because it parses.
        #[cfg(windows)]
        summrise_winsec::verify(token_file).map_err(|detail| ConsoleError::Insecure {
            path: token_file.clone(),
            detail,
        })?;
        let text = fs::read_to_string(token_file).map_err(|source| ConsoleError::Unreadable {
            path: token_file.clone(),
            source,
        })?;
        let (device_id, token) =
            parse_enrollment(&text).ok_or_else(|| ConsoleError::MalformedEnrollment {
                path: token_file.clone(),
                expected: "the registration response ({\"id\",\"token\"}) or `<id> <token>`",
            })?;
        // Dual read: a token file without a credential is today's file. A present one is read
        // whole — an unknown version is refused here, never partially decoded.
        let credential = match parse_credential(&text) {
            None => None,
            Some(Ok(value)) => value,
            Some(Err(reason)) => {
                return Err(ConsoleError::Credential {
                    path: token_file.clone(),
                    reason,
                })
            }
        };
        // The identity consistency check, off unless SUMMRISE_NODE=1 (the flag is the rollback).
        // A grant names one device: the console channel and the mesh must present that same key.
        // Enrollment writes both from one identity, but a restore, a copy or a re-mint can leave
        // them disagreeing - and then a grant could name a device the channel is not.
        let mut pin = None;
        if node_check_enabled() {
            let node = Node::from_config(config).map_err(|source| ConsoleError::NodeIdentity {
                channel_id: device_id.clone(),
                channel_file: token_file.clone(),
                source,
            })?;
            if !node.id().names_channel(&device_id) {
                return Err(ConsoleError::IdentityMismatch {
                    channel_id: device_id,
                    channel_file: token_file.clone(),
                    node_id: node.id().to_string(),
                    identity_file: config.data.join(identity::IDENTITY_FILE),
                });
            }
            // With the node check on, a credential is verified against the pinned console key
            // and the node's own identity before it can pin a workspace. Absence stays legacy.
            if let Some(envelope) = credential {
                let key = console_key.ok_or_else(|| ConsoleError::CredentialKey {
                    path: token_file.clone(),
                })?;
                crate::enroll::verify_credential(&envelope, node.id().as_str(), &key).map_err(
                    |reason| match reason {
                        EnrollmentError::NodeMismatch | EnrollmentError::KeyMismatch => {
                            ConsoleError::CredentialMismatch {
                                node_id: node.id().to_string(),
                                credential_id: envelope.enrollment.node.clone(),
                                channel_file: token_file.clone(),
                            }
                        }
                        _ => ConsoleError::Credential {
                            path: token_file.clone(),
                            reason,
                        },
                    },
                )?;
                pin = Some(WorkspacePin::from_credential(
                    &envelope.enrollment.workspace,
                    envelope.enrollment.grant_epoch,
                ));
            }
        }
        // The release the launcher started us with, not the crate version: a rebuilt binary keeps
        // CARGO_PKG_VERSION at 0.1.0, while the operator knows this machine by the release the
        // launcher chose.
        let version = config
            .release_version
            .clone()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
        let channel_url = channel_url(
            url,
            &device_id,
            &version,
            None,
            config.console_allow_plaintext,
        )?;
        Ok(Some(ConsoleEndpoint {
            channel_url,
            device_id,
            token,
            pin,
        }))
    }
}

/// The host part of a `host[:port]/path` remainder: what a certificate or a refusal names.
fn host_of(rest: &str) -> &str {
    let authority = rest.split('/').next().unwrap_or(rest);
    // A bracketed IPv6 literal keeps its brackets; strip the port after them.
    if authority.starts_with('[') {
        return authority
            .split_once(']')
            .map(|(host, _)| &authority[..=host.len()])
            .unwrap_or(authority);
    }
    authority.split(':').next().unwrap_or(authority)
}

/// Whether `host` is this machine or a link that is already private: loopback, a private network,
/// a link-local address, the CGNAT range a tailnet uses, or an IPv6 unique-local address.
///
/// Those are the links an operator runs without TLS on purpose — a WireGuard tailnet, a lab LAN —
/// and the token crossing them is not the leak the rule exists for. Everything else (a public
/// address or a host name) needs `"allow_plaintext": true`, because there the wire is the internet.
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if matches!(bare.to_ascii_lowercase().as_str(), "localhost" | "::1") {
        return true;
    }
    let Ok(address) = bare.parse::<std::net::IpAddr>() else {
        return false;
    };
    match address {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() ||
            // 100.64.0.0/10: the range Tailscale and other CGNAT overlays hand out.
            (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
    }
}

/// Parse the file registration produced.
///
/// The console's `POST /devices` answer is `{"id","public_key",...,"token"}`; a plain
/// `<id> <token>` (or `<id>:<token>`) is accepted too, so an operator who copied the two values by
/// hand is not forced to write JSON. Both values are 64 hex characters and are canonicalised to
/// lowercase, the form the console registry uses.
fn parse_enrollment(text: &str) -> Option<(String, String)> {
    #[derive(Deserialize)]
    struct Enrollment {
        id: String,
        token: String,
    }

    let trimmed = text.trim();
    let (id, token) = if trimmed.starts_with('{') {
        let enrollment: Enrollment = serde_json::from_str(trimmed).ok()?;
        (enrollment.id, enrollment.token)
    } else {
        let mut parts = trimmed
            .split(|character: char| character.is_whitespace() || character == ':')
            .filter(|part| !part.is_empty());
        (parts.next()?.to_owned(), parts.next()?.to_owned())
    };

    let id = id.trim().to_ascii_lowercase();
    let token = token.trim().to_ascii_lowercase();
    if !is_hex_64(&id) || !is_hex_64(&token) {
        return None;
    }
    Some((id, token))
}

fn is_hex_64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Read the optional `enrollment` member of a token file using the P3-1 dual-read type.
///
/// `None` means there is no member (or the file is not JSON — in that case [`parse_enrollment`]
/// already refused it). `Some` is either a legacy value or a validated v1 envelope; an unknown
/// version is an error and refuses the whole file before the channel opens.
fn parse_credential(text: &str) -> Option<Result<Option<EnrollmentEnvelope>, EnrollmentError>> {
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let member = value.get("enrollment")?;
    Some(Enrollment::from_value(member).map(|read| match read {
        Enrollment::V1(envelope) => Some(envelope),
        Enrollment::Legacy(_) => None,
    }))
}

/// Build the channel URL from the console base and the device id.
fn channel_url(
    base: &str,
    device_id: &str,
    version: &str,
    retry: Option<&RetryNote>,
    allow_plaintext: bool,
) -> Result<String, ConsoleError> {
    let base = base.trim().trim_end_matches('/');
    let (scheme, rest) = base
        .split_once("://")
        .ok_or_else(|| ConsoleError::BadUrl(base.to_owned()))?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "ws" | "http" => "ws",
        "wss" | "https" => "wss",
        _ => return Err(ConsoleError::BadUrl(base.to_owned())),
    };
    if scheme == "ws" && !allow_plaintext {
        let host = host_of(rest);
        if !is_loopback_host(host) {
            return Err(ConsoleError::PlaintextChannel {
                host: host.to_owned(),
            });
        }
    }
    if rest.is_empty()
        || rest.contains(char::is_whitespace)
        || rest.contains('?')
        || rest.contains('#')
    {
        return Err(ConsoleError::BadUrl(base.to_owned()));
    }
    // `?v=` and `?n=` tell the console which build and which machine are on the other end, so the
    // operator's device list can name them without asking the device for a grant first. A console that
    // ignores the parameters answers exactly as before: they are a query string on a route both sides
    // already share.
    let name = host_name()
        .map(|name| format!("&n={}", percent_encode(&name)))
        .unwrap_or_default();
    // `&a=` and `&e=` say how the PREVIOUS attempt ended. A device cannot report its failures while it
    // is failing — the connection that would carry the report is the one that is down — so it tells the
    // console the story the next time it gets through: "this is what it looked like before I arrived".
    let retry = retry
        .map(|note| {
            format!(
                "&a={}&e={}",
                note.attempts,
                percent_encode(&truncate_reason(&note.reason))
            )
        })
        .unwrap_or_default();
    Ok(format!(
        "{scheme}://{rest}/devices/{device_id}/channel?v={}{name}{retry}",
        percent_encode(version)
    ))
}

/// How the attempt before this one ended.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct RetryNote {
    /// How many attempts had failed when this one started (1 means the previous one was the first).
    pub attempts: u8,
    /// The last failure in a sentence, as the device would print it.
    pub reason: String,
}

/// The note the link is currently carrying, for the device's own panel.
///
/// One process, one console link, so a static is the honest shape: plumbing an `Arc` through the MCP
/// service to the HTTP layer would be three signatures to say "there is one of these".
static LAST_ATTEMPT: std::sync::OnceLock<std::sync::Mutex<Option<RetryNote>>> =
    std::sync::OnceLock::new();

/// How the previous attempt ended, as the panel shows it.
pub fn last_attempt() -> Option<RetryNote> {
    LAST_ATTEMPT
        .get()
        .and_then(|cell| cell.lock().ok().and_then(|guard| guard.clone()))
}

fn record_attempt(note: &Option<RetryNote>) {
    let cell = LAST_ATTEMPT.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = note.clone();
    }
}

/// A reason travels in a query string and is displayed to an operator: one line, bounded, no control
/// characters.
fn truncate_reason(reason: &str) -> String {
    let cleaned: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.len() <= 160 {
        cleaned
    } else {
        format!("{}…", &cleaned[..160])
    }
}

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

/// Percent-encode the characters a query string cannot carry, so a name with a space or `&` survives.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// Parse the compile-time console key, refusing the placeholder by name.
fn parse_console_key(text: Option<&str>) -> Result<VerifyingKey, KeyError> {
    let text = text.ok_or(KeyError::Placeholder)?;
    let raw = decode_hex_32(text).ok_or(KeyError::BadKey)?;
    if raw == [0u8; 32] {
        return Err(KeyError::Placeholder);
    }
    VerifyingKey::from_bytes(&raw).map_err(|_| KeyError::BadKey)
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let digits = text.trim().as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The compile-time key, or the refusal a placeholder build ships with.
pub(crate) fn pinned_console_key() -> Result<VerifyingKey, KeyError> {
    parse_console_key(Some(CONSOLE_GRANT_KEY_HEX))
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
    // P3-2's verified credential pin is the floor every remote door reads from here on.
    if let Some(pin) = endpoint.pin() {
        node::seed_pin(pin.clone());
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

/// One authenticated WebSocket.
/// Why a channel could not be opened.
enum ConnectError {
    /// The console answered with an authentication refusal: retrying cannot help.
    Refused(u16),
    /// Anything else — a network fault, a handshake timeout, a proxy in the way.
    Other(String),
}

/// The status of an authentication refusal, if this error is one.
fn refusal_status(error: &tokio_tungstenite::tungstenite::Error) -> Option<u16> {
    match error {
        tokio_tungstenite::tungstenite::Error::Http(response)
            if matches!(response.status().as_u16(), 401 | 403) =>
        {
            Some(response.status().as_u16())
        }
        _ => None,
    }
}

async fn connect(
    endpoint: &ConsoleEndpoint,
    retry: Option<&RetryNote>,
) -> Result<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, ConnectError> {
    // The retry note is appended here rather than baked into the endpoint: it changes on every attempt
    // and the endpoint does not.
    let mut url = endpoint.channel_url.clone();
    if let Some(note) = retry {
        // The note is a parameter like any other. The separator is computed rather than assumed: an
        // endpoint built by hand (the tests build one) may carry no query string at all.
        let separator = if url.contains('?') { '&' } else { '?' };
        url.push_str(&format!(
            "{separator}a={}&e={}",
            note.attempts,
            percent_encode(&truncate_reason(&note.reason))
        ));
    }
    let uri = url
        .parse()
        .map_err(|error| ConnectError::Other(format!("the channel URL is not a URI: {error}")))?;
    let request = ClientRequestBuilder::new(uri)
        .with_header("Authorization", format!("Bearer {}", endpoint.token));
    let connect = connect_async(request);
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => Err(ConnectError::Other(format!(
            "the handshake did not finish inside {} ms",
            CONNECT_TIMEOUT.as_millis()
        ))),
        Ok(Err(error)) => match refusal_status(&error) {
            Some(status) => Err(ConnectError::Refused(status)),
            None => Err(ConnectError::Other(error.to_string())),
        },
        Ok(Ok((socket, _response))) => Ok(socket),
    }
}

/// The most frames the channel runs at once.
///
/// One machine, one console: the bound keeps a console that pipelines requests from spawning an
/// unbounded number of blocking commands, while still letting a slow tool be one call rather than
/// the whole channel. Measured on 2026-10-27 (14rjcr8): one `runs.exec` — an `scp` — ran 420 s, and
/// every frame behind it waited; the console recorded 504 for `host.facts`, `terminal.list` and the
/// run itself. A serial loop turned one slow command into an unanswerable device.
const MAX_IN_FLIGHT_FRAMES: usize = 16;

/// How long a frame waits for one of the [`MAX_IN_FLIGHT_FRAMES`] permits before the device says
/// it is busy.
///
/// A request that cannot get a permit is not a request the device failed: the channel is running
/// every call it agreed to run. Parking it for as long as a slow tool takes would make a saturated
/// device indistinguishable from one that accepted the frame and forgot it — and the console's own
/// wait for an answer is 30 s, after which the operator reads a timeout with no reason. Five
/// seconds is longer than any handoff measured here (at most 2 of the 16 were ever in flight as of
/// 2026-11-06) and short enough that the retry the sentence asks for is still useful.
const IN_FLIGHT_WAIT: Duration = Duration::from_secs(5);

/// The JSON-RPC code a frame answers when no permit was free inside [`IN_FLIGHT_WAIT`].
///
/// It is not [`remote::GRANT_REFUSAL_CODE`]: the frame's grant may be perfectly good, the device
/// just could not run the call now. The console forwards this envelope to its client unchanged, so
/// the page reads [`DEVICE_BUSY_MESSAGE`] rather than a 30 s timeout.
const DEVICE_BUSY_CODE: i32 = -32003;

/// The sentence a client reads when the channel is at [`MAX_IN_FLIGHT_FRAMES`].
const DEVICE_BUSY_MESSAGE: &str =
    "the device is busy: too many requests are already running; retry shortly";

/// How many finished frames may wait for the socket before a task waits for the loop.
const OUTGOING_FRAMES: usize = 64;

/// How often a follow waiting for its frame to be written checks whether the console has fallen
/// out of the ring's window.
///
/// The wait is a loop of these checks rather than an unbounded await: a console that stopped
/// reading is turned into the one sentence its paged catch-up can recover from, instead of a task
/// parked for as long as the socket stays open.
const FOLLOW_GAP_CHECK: Duration = Duration::from_millis(250);

/// How many terminal subscriptions one channel may hold at once.
///
/// A subscription is a read parked on this device's ring for as long as a page is open, so the cap
/// is a page-lifetime bound rather than a per-request one; sixteen is more terminals than one
/// operator watches and far under the console's own stream cap.
const MAX_SUBSCRIPTIONS: usize = 16;

/// How long one follow read parks before the loop looks at its stop signal again.
const FOLLOW_WAIT: Duration = Duration::from_secs(2);

/// The most output one pushed frame carries.
///
/// The console hands the page a frame at a time anyway; keeping a frame small keeps the WebSocket
/// (and a relay in front of it) from carrying a megabyte burst as one message.
const FOLLOW_CHUNK: usize = 32 * 1024;

/// One frame on its way to the console.
///
/// **A FOLLOW PUSH IS RELEASED BY THE WRITER, NOT BY THE QUEUE.** A tool answer is done once it is
/// in the queue; a follow's push carries the sender that says the socket took it, and the follow
/// waits for that before producing its next chunk. That one-frame window is what bounds a lagging
/// follow's outbound queue: a console that stops reading can make the writer wait, but it cannot
/// make the follow stack megabytes of pushed frames in front of an answer.
pub(crate) enum Outbound {
    /// A tool answer, a subscribe ack, a refusal, or the sentence that stops a subscription.
    Answer(Value),
    /// One followed terminal frame, and the release the follow waits on.
    Push {
        value: Value,
        written: tokio::sync::oneshot::Sender<()>,
    },
}

impl Outbound {
    /// The frame the socket writes, and the release a follow waits on when it is a push.
    fn release(self) -> (Value, Option<tokio::sync::oneshot::Sender<()>>) {
        match self {
            Outbound::Answer(value) => (value, None),
            Outbound::Push { value, written } => (value, Some(written)),
        }
    }
}

/// Serve one socket until it closes, then return whether it carried any frame.
///
/// The socket is generic over the WebSocket stream so a test can drive this loop over an in-memory
/// pipe with a reader it controls. That is not cosmetic: a loopback socket buffers megabytes before
/// it pushes back (measured: 57 32 KiB frames accepted by an unread peer), so a test on a real
/// socket cannot make the writer wait the way a console that stops reading does.
async fn serve<S>(
    socket: S,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
    last_channel_activity: &mut Option<std::time::Instant>,
) -> bool
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let in_flight = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
    serve_with_in_flight(
        socket,
        endpoint,
        server,
        key,
        in_flight,
        last_channel_activity,
    )
    .await
}

/// [`serve`] with its in-flight semaphore supplied.
///
/// The semaphore is a parameter so a test can take every permit before the loop opens and prove the
/// busy answer directly; in a real saturation the moment a permit frees is the running tools'
/// business, which is exactly the timing a bound's test must not depend on. Production calls
/// [`serve`], which builds a fresh semaphore per socket, so the serving loop itself is unchanged.
async fn serve_with_in_flight<S>(
    mut socket: S,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
    in_flight: std::sync::Arc<tokio::sync::Semaphore>,
    last_channel_activity: &mut Option<std::time::Instant>,
) -> bool
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let mut served = false;
    // The host report rides the same socket as the request/answer traffic: one frame on connect (the
    // first tick fires immediately) and one a minute after. It is unsolicited, which is the point —
    // the console knows what the machine is without asking for a grant.
    let mut host = tokio::time::interval(std::time::Duration::from_secs(60));
    host.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A frame is answered by its own task, and the answer comes back here: the socket has one owner,
    // so a ping is still answered while a tool is running, and one slow tool cannot stop the channel.
    let (outgoing, mut answers) = tokio::sync::mpsc::channel::<Outbound>(OUTGOING_FRAMES);
    // The entry door's two bootstrap calls ride this same socket: install the request half so a
    // browser sign-in can reach the control plane while this channel is live.
    crate::console_entry::install(crate::console_entry::EntryLink::new(outgoing.clone()));
    // The stop signal of every live subscription on this socket. Dropping a sender stops its task;
    // dropping the whole map (the socket closed) stops them all.
    let streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    loop {
        tokio::select! {
            _ = host.tick() => {
                // The first frame after a loss is the only honest place for the gap: it is derived
                // from the device's own observation and spent here so no later tick replays it.
                let gap_ms = last_channel_activity
                    .as_ref()
                    .map(|at| crate::host::gap_ms_saturating(at.elapsed()));
                let data_dir = server.store().data_dir();
                // An ordinary tick uses the old frame verbatim; only the reconnect frame carries
                // the additive key, so an old console sees today's bytes on every other minute.
                let text = match gap_ms {
                    Some(gap) => crate::host::frame_with_channel_gap(data_dir, Some(gap)),
                    None => crate::host::frame(data_dir),
                };
                // Advertise the control state this build understands and the epoch it applied.
                // An old console ignores both additive members; a console that knows them sends
                // signed epoch facts only here and clears the one this report acknowledges.
                let text = status_frame(
                    &text,
                    crate::node::current_pin().map(|pin| pin.grant_epoch()),
                    server.revocations().epoch(),
                );
                let sent = socket.send(Message::text(text)).await;
                match sent {
                    Ok(()) => {
                        last_channel_activity.take();
                    }
                    Err(error) => {
                        eprintln!("summrise-device: the host report could not be sent: {error}");
                        break;
                    }
                }
            }
            answer = answers.recv() => {
                // `outgoing` is held by this loop, so the channel closes only when the loop does.
                let Some(answer) = answer else {
                    break;
                };
                let (value, written) = answer.release();
                let sent = socket.send(Message::text(value.to_string())).await;
                // Release the follow's next chunk only once this frame is on the wire (or failed):
                // this ack is the write bound, and a follow may have at most one frame in the queue.
                if let Some(written) = written {
                    let _ = written.send(());
                }
                if let Err(error) = sent {
                    eprintln!("summrise-device: the console channel write failed: {error}");
                    break;
                }
            }
            message = socket.next() => {
                let Some(message) = message else {
                    break;
                };
                match message {
                    Ok(Message::Text(text)) => {
                        served = true;
                        let parsed: Option<remote::RemoteFrame> = serde_json::from_str(&text).ok();
                        // A control fact is applied inline, before any later frame on this channel
                        // can be spawned: the pin it confirms must be visible to the next call's
                        // admission, and a spawned task would race that call.
                        if let Some(frame) = parsed.as_ref() {
                            if frame.control.is_some() || frame.revocations.is_some() {
                                handle_control(frame, key, server.revocations());
                                continue;
                            }
                        }
                        // An entry stream frame is the downstream half of a call this device
                        // made: route it to its registered stream by id and nothing else. The
                        // stream route goes first so a malformed frame carrying both members is
                        // delivered exactly once.
                        if crate::console_entry::deliver_stream(&text) {
                            continue;
                        }
                        // An entry reply is the answer to a call this device made, not a frame to
                        // serve: route it to its waiter by id and nothing else.
                        if crate::console_entry::deliver_reply(&text) {
                            continue;
                        }
                        match parsed {
                            Some(frame) if frame.subscribe.is_some() => {
                                // A subscription is a long-lived frame, so it is counted against
                                // its own cap rather than the in-flight semaphore a one-shot call
                                // takes.
                                if lock_streams(&streams).len() >= MAX_SUBSCRIPTIONS {
                                    let refusal = json!({
                                        "id": frame.id,
                                        "error": json!({
                                            "jsonrpc": "2.0",
                                            "id": frame.id,
                                            "error": {
                                                "code": -32000,
                                                "message": "this device already holds the maximum number of terminal subscriptions",
                                            },
                                        }),
                                    });
                                    let outgoing = outgoing.clone();
                                    tokio::spawn(async move {
                                        let _ = outgoing.send(Outbound::Answer(refusal)).await;
                                    });
                                } else {
                                    spawn_follow(
                                        frame,
                                        endpoint.clone(),
                                        server.clone(),
                                        key.copied(),
                                        outgoing.clone(),
                                        Arc::clone(&streams),
                                    );
                                }
                                continue;
                            }
                            Some(frame) if frame.events.is_some() => {
                                // A device-event subscription shares the terminal subscriptions'
                                // cap: both are one long-lived read on one socket.
                                if lock_streams(&streams).len() >= MAX_SUBSCRIPTIONS {
                                    let refusal = json!({
                                        "id": frame.id,
                                        "error": json!({
                                            "jsonrpc": "2.0",
                                            "id": frame.id,
                                            "error": {
                                                "code": -32000,
                                                "message": "this device already holds the maximum number of subscriptions",
                                            },
                                        }),
                                    });
                                    let outgoing = outgoing.clone();
                                    tokio::spawn(async move {
                                        let _ = outgoing.send(Outbound::Answer(refusal)).await;
                                    });
                                } else {
                                    spawn_events(
                                        frame,
                                        server.bus(),
                                        outgoing.clone(),
                                        Arc::clone(&streams),
                                    );
                                }
                                continue;
                            }
                            Some(frame) if frame.unsubscribe.is_some() => {
                                let sub = frame.unsubscribe.as_ref().map(|u| u.sub).unwrap_or(0);
                                let stopped = lock_streams(&streams).remove(&sub).is_some();
                                let reply = json!({
                                    "id": frame.id,
                                    "result": { "unsubscribed": stopped },
                                });
                                let outgoing = outgoing.clone();
                                tokio::spawn(async move {
                                    let _ = outgoing.send(Outbound::Answer(reply)).await;
                                });
                                continue;
                            }
                            _ => {}
                        }
                        let endpoint = endpoint.clone();
                        let server = server.clone();
                        let key = key.copied();
                        let outgoing = outgoing.clone();
                        let in_flight = in_flight.clone();
                        tokio::spawn(async move {
                            // The permit is taken here, not in the read loop: a saturated channel
                            // parks the task, and pings and the host report keep flowing. The wait
                            // for the permit is bounded: a full channel answers the frame instead
                            // of parking it until the console gives up.
                            let _permit =
                                match tokio::time::timeout(IN_FLIGHT_WAIT, in_flight.acquire_owned())
                                    .await
                                {
                                    Ok(Ok(permit)) => permit,
                                    // The semaphore is only closed with this loop, and the loop
                                    // owns the socket an answer would go out on.
                                    Ok(Err(_)) => return,
                                    Err(_) => {
                                        if let Some((reply, tool)) = busy_answer(&text) {
                                            // A refusal is a call, not a gap: the begin and end
                                            // lines say the console was answered, and why.
                                            server
                                                .audit_refused(
                                                    &tool,
                                                    "busy",
                                                    Arrival::Console,
                                                    None,
                                                )
                                                .await;
                                            let _ = outgoing
                                                .send(Outbound::Answer(reply))
                                                .await;
                                        }
                                        return;
                                    }
                                };
                            if let Some(reply) =
                                handle_frame(text.as_str(), &endpoint, &server, key.as_ref()).await
                            {
                                let _ = outgoing.send(Outbound::Answer(reply)).await;
                            }
                        });
                    }
                    Ok(Message::Ping(payload)) => {
                        let _ = socket.send(Message::Pong(payload)).await;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
    }
    // The socket is gone: start counting this device's away time from the last channel activity we
    // observed. A still-pending claim is older (a reconnect that never sent a frame) and must not be
    // overwritten with a newer instant.
    if last_channel_activity.is_none() {
        *last_channel_activity = Some(std::time::Instant::now());
    }
    // The socket is gone: every follow task on it stops now rather than discovering it on its next
    // push. Dropping the senders is the whole mechanism.
    lock_streams(&streams).clear();
    served
}

/// Lock the subscription map, treating a poisoned lock as the map (a panic elsewhere must not take
/// the channel down with it).
fn lock_streams(
    streams: &Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>,
) -> std::sync::MutexGuard<'_, HashMap<u64, tokio::sync::oneshot::Sender<()>>> {
    streams
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Follow the device's event journal from a sequence, pushing one frame per event until stopped.
fn spawn_events(
    frame: remote::RemoteFrame,
    bus: Option<Arc<summrise_bus::Bus>>,
    outgoing: tokio::sync::mpsc::Sender<Outbound>,
    streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>>,
) {
    tokio::spawn(async move {
        let id = frame.id;
        let from_seq = frame.events.map(|events| events.from_seq).unwrap_or(0);
        let Some(bus) = bus else {
            let _ = outgoing
                .send(Outbound::Answer(json!({
                    "id": id,
                    "error": {
                        "code": -32000,
                        "message": "this device has no event journal",
                    },
                })))
                .await;
            return;
        };
        // A cursor older than the retained window is told what retention took before any retained
        // row arrives. The reset is a frame of its own, not an event: it has no journal sequence and
        // must not be mistaken for one.
        let reset = bus.reset(from_seq);
        if let Some(reset) = &reset {
            let pushed = json!({
                "evt": {
                    "sub": id,
                    "reset": {
                        "snapshot_seq": reset.snapshot_seq,
                        "lost": { "from": reset.lost_from, "to": reset.lost_to },
                    },
                },
            });
            if outgoing.send(Outbound::Answer(pushed)).await.is_err() {
                return;
            }
        }
        // After a reset the subscriber starts at the oldest retained row, so the rows that survived
        // still arrive; without one it starts exactly at the cursor the console named.
        let subscribe_from = if reset.is_some() {
            bus.oldest_seq()
        } else {
            from_seq
        };
        let mut subscription = match bus.subscribe(subscribe_from) {
            Ok(subscription) => subscription,
            Err(error) => {
                let _ = outgoing
                    .send(Outbound::Answer(json!({
                        "id": id,
                        "error": { "code": -32000, "message": error.to_string() },
                    })))
                    .await;
                return;
            }
        };
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        lock_streams(&streams).insert(id, stop);
        loop {
            let next = tokio::select! {
                _ = &mut stopped => break,
                next = subscription.next() => next,
            };
            let Some(event) = next else {
                break;
            };
            let pushed = json!({ "id": id, "evt": { "sub": id, "event": event } });
            if outgoing.send(Outbound::Answer(pushed)).await.is_err() {
                break;
            }
        }
        lock_streams(&streams).remove(&id);
    });
}

/// Follow one terminal session for a subscription: one audited read for the ack, then pushed frames.
///
/// **THE ONE AUDITED CALL IS THE SUBSCRIBE.** The frame carries a `terminal.read`, and this runs it
/// exactly as a poll would — same admission, same `server.handle`, same audit line — then keeps
/// reading the ring on the session's own notifier for as long as the console holds the subscription.
/// A frame per chunk would otherwise be a tool call (and two audit lines) per chunk.
fn spawn_follow(
    frame: remote::RemoteFrame,
    endpoint: ConsoleEndpoint,
    server: DeviceServer,
    key: Option<VerifyingKey>,
    outgoing: tokio::sync::mpsc::Sender<Outbound>,
    streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>>,
) {
    tokio::spawn(async move {
        let id = frame.id;
        let Some(subscribe) = frame.subscribe.clone() else {
            return;
        };
        let request_id = frame
            .mcp
            .as_ref()
            .and_then(|mcp| mcp.get("id"))
            .cloned()
            .unwrap_or(Value::Null);
        let target = format!("mcp:{}", endpoint.device_id);
        let principal = remote::PrincipalDoor {
            target: &target,
            pin: crate::node::current_pin(),
            replay: server.principal_replay(),
            root_key: key,
        };
        let admitted = match remote::admit_with_principal(
            &frame,
            &endpoint.device_id,
            key.as_ref(),
            crate::http::now_ms(),
            remote::Transport::Console,
            server.nonces(),
            server.c1_verify().then_some(&principal),
        ) {
            Ok(admitted) => admitted,
            Err(refusal) => {
                server
                    .audit_refused("terminal.read", refusal.detail(), Arrival::Console, None)
                    .await;
                let error = json!({
                    "id": id,
                    "error": remote::jsonrpc_error(
                        request_id,
                        remote::GRANT_REFUSAL_CODE,
                        refusal.message(),
                    ),
                });
                let _ = outgoing.send(Outbound::Answer(error)).await;
                return;
            }
        };
        let caller = match &admitted {
            remote::Admitted::Grant(envelope) => Caller::Granted {
                grant: &envelope.grant,
                arrival: Arrival::Console,
                peer: None,
                trace: frame.trace.as_deref(),
            },
            remote::Admitted::Token(scope) => Caller::Console {
                token_id: &scope.token_id,
                scopes: &scope.scopes,
                allow_destructive: scope.allow_destructive,
                arrival: Arrival::Console,
                trace: frame.trace.as_deref(),
            },
            remote::Admitted::Principal(principal) => Caller::Principal {
                principal,
                arrival: Arrival::Console,
                trace: frame.trace.as_deref(),
            },
        };
        // The ack is the first read: it carries the retained output from the cursor the console
        // named, and it is the one audited call this subscription makes.
        let Some(mcp) = frame.mcp.as_ref() else {
            let _ = outgoing
                .send(Outbound::Answer(
                    json!({ "term": { "sub": id, "error": "the subscription carried no request" } }),
                ))
                .await;
            return;
        };
        let response = server.handle(mcp, caller).await;
        let first = if response.get("error").is_some() {
            json!({ "id": id, "error": response })
        } else {
            json!({ "id": id, "result": response })
        };
        if outgoing.send(Outbound::Answer(first)).await.is_err() {
            return;
        }
        let mut cursor = read_cursor(&response).unwrap_or(subscribe.from);
        let terminal = server.terminal_registry();
        let Some(session) = crate::capabilities::terminal::SessionId::parse(&subscribe.session_id)
        else {
            let _ = outgoing
                .send(Outbound::Answer(json!({
                    "term": { "sub": id, "error": "the id is not a session id" }
                })))
                .await;
            return;
        };
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        lock_streams(&streams).insert(id, stop);
        loop {
            let answer = tokio::select! {
                _ = &mut stopped => break,
                answer = terminal.read_wait(&session, cursor, FOLLOW_WAIT) => answer,
            };
            match answer {
                Ok(answer) => {
                    if !answer.data.is_empty() {
                        let mut offset = 0usize;
                        for chunk in utf8_chunks(&answer.data, FOLLOW_CHUNK) {
                            // Each frame ends at the bytes it carries, so a reconnect after this
                            // chunk replays the rest of the read. The lag check uses its start.
                            let from = cursor + offset as u64;
                            offset += chunk.len();
                            let pushed = json!({
                                "term": {
                                    "sub": id,
                                    "session": subscribe.session_id,
                                    "data": String::from_utf8_lossy(chunk),
                                    "cursor": cursor + offset as u64,
                                    "alive": answer.alive,
                                }
                            });
                            match push_follow_frame(
                                &outgoing,
                                &terminal,
                                &session,
                                pushed,
                                from,
                                &mut stopped,
                            )
                            .await
                            {
                                FollowPush::Written => {}
                                FollowPush::Cut(sentence) => {
                                    let _ = outgoing
                                        .send(Outbound::Answer(
                                            json!({ "term": { "sub": id, "error": sentence } }),
                                        ))
                                        .await;
                                    lock_streams(&streams).remove(&id);
                                    return;
                                }
                                FollowPush::Stopped | FollowPush::Gone => {
                                    lock_streams(&streams).remove(&id);
                                    return;
                                }
                            }
                        }
                    }
                    cursor = answer.cursor;
                    if !answer.alive {
                        let _ = outgoing
                            .send(Outbound::Answer(json!({
                                "term": {
                                    "sub": id,
                                    "alive": false,
                                    "cursor": cursor,
                                    "exit_code": answer.end.exit_code,
                                    "signal": answer.end.signal,
                                }
                            })))
                            .await;
                        break;
                    }
                }
                Err(error) => {
                    let _ = outgoing
                        .send(Outbound::Answer(
                            json!({ "term": { "sub": id, "error": error.to_string() } }),
                        ))
                        .await;
                    break;
                }
            }
        }
        lock_streams(&streams).remove(&id);
    });
}

/// What waiting for one followed frame's write decided.
enum FollowPush {
    /// The socket writer took the frame.
    Written,
    /// The subscription was stopped while the frame waited.
    Stopped,
    /// The socket writer is gone; the channel is closing.
    Gone,
    /// The console fell out of the ring's window: this sentence stops the subscription.
    Cut(String),
}

/// Hand one followed frame to the socket writer and wait for it to be written.
///
/// **THIS WAIT IS THE LAG BOUND.** A follow may have one frame in the outbound queue at a time, so
/// a console that stops reading cannot make the follow stack output in front of another call's
/// answer. While the frame waits, the ring is checked every [`FOLLOW_GAP_CHECK`]: when the console
/// is so far behind that the ring has dropped the bytes this frame starts at, the subscription is
/// cut with the ring's own refusal — the sentence the console's paged catch-up already parses to
/// resume from the oldest byte the device still has. A merely slow console is waited for, because
/// the frame's queue is bounded and no output is lost.
async fn push_follow_frame(
    outgoing: &tokio::sync::mpsc::Sender<Outbound>,
    terminal: &crate::capabilities::terminal::PtyRegistry,
    session: &crate::capabilities::terminal::SessionId,
    value: Value,
    from: u64,
    stopped: &mut tokio::sync::oneshot::Receiver<()>,
) -> FollowPush {
    let (written, mut acknowledged) = tokio::sync::oneshot::channel::<()>();
    if outgoing
        .send(Outbound::Push { value, written })
        .await
        .is_err()
    {
        return FollowPush::Gone;
    }
    loop {
        tokio::select! {
            _ = &mut *stopped => return FollowPush::Stopped,
            acknowledged = &mut acknowledged => {
                return match acknowledged {
                    Ok(()) => FollowPush::Written,
                    Err(_) => FollowPush::Gone,
                };
            }
            _ = tokio::time::sleep(FOLLOW_GAP_CHECK) => {
                // Reading one byte at this cursor is the cheapest question the ring answers with
                // its window: `Ok` means the frame is still inside it, `CursorTooOld` names the
                // oldest byte the console can page from.
                if let Err(error) = terminal.read_with_limit(session, from, Some(1)) {
                    return FollowPush::Cut(error.to_string());
                }
            }
        }
    }
}

/// The cursor a read answer ended at, from the MCP envelope `server.handle` returns.
fn read_cursor(response: &Value) -> Option<u64> {
    let text = response
        .get("result")?
        .get("content")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?;
    let answer: Value = serde_json::from_str(text).ok()?;
    answer.get("cursor").and_then(Value::as_u64)
}

/// Split bytes into frames without cutting a UTF-8 sequence in half.
fn utf8_chunks(bytes: &[u8], max: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + max).min(bytes.len());
        if end < bytes.len() {
            // A continuation byte at the cut means the sequence started before it: back up to the
            // lead byte so one frame never ends mid-character.
            while end > start && (bytes[end] & 0xC0) == 0x80 {
                end -= 1;
            }
            if end == start {
                end = (start + max).min(bytes.len());
            }
        }
        out.push(&bytes[start..end]);
        start = end;
    }
    out
}

/// The answer a frame gets when it waited [`IN_FLIGHT_WAIT`] for a permit and the channel was full.
///
/// The shape is the one a refused frame answers with — `{"id","error":jsonrpc_error(...)}` — so the
/// console's waiter is released and the page reads a sentence instead of timing out. The frame id
/// still correlates it. A frame that does not parse cannot be correlated, so it gets no answer (the
/// handler would not have answered it either). The returned tool is what the audit line names.
fn busy_answer(text: &str) -> Option<(Value, String)> {
    let frame: RemoteFrame = serde_json::from_str(text).ok()?;
    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(remote::requested_tool)
        .unwrap_or("(unknown)")
        .to_owned();
    let answer = json!({
        "id": frame.id,
        "error": remote::jsonrpc_error(request_id, DEVICE_BUSY_CODE, DEVICE_BUSY_MESSAGE),
    });
    Some((answer, tool))
}

/// Add this build's advertised features and the epoch pin it applied to one host report.
///
/// Both members are additive: an old console reads the frame exactly as before, and a device with
/// no pin sends no `epoch` at all rather than a zero that would read as a real epoch.
fn status_frame(text: &str, epoch: Option<u64>, revocation_epoch: Option<u64>) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            value["features"] = json!({ "control_state": 1, "revocations": 1 });
            if let Some(epoch) = epoch {
                value["epoch"] = json!(epoch);
            }
            if let Some(revocation_epoch) = revocation_epoch {
                value["revocation_epoch"] = json!(revocation_epoch);
            }
            value.to_string()
        }
        Err(_) => text.to_owned(),
    }
}

/// Apply a signed control-state fact, or say the frame is not a control-only one.
///
/// A control frame is not a call: it is verified against the console key this device pins, raises
/// the monotonic `(workspace, epoch)` pin, and returns without an answer, an audit row or a journal
/// row. Every failure is silent for the same reason. A frame that mixes control with a call is
/// dropped as malformed, so no caller can hide work behind a control section.
fn handle_control(
    frame: &RemoteFrame,
    key: Option<&VerifyingKey>,
    revocations: &crate::revocations::RevocationPin,
) -> bool {
    let control = frame.control.as_ref();
    let signed_revocations = frame.revocations.as_ref();
    if control.is_none() && signed_revocations.is_none() {
        return false;
    }
    // Two control members, or a control member beside a call, is dropped whole: no caller may
    // hide work behind a control section, and the two control facts have different epochs.
    if frame.mcp.is_some()
        || frame.subscribe.is_some()
        || frame.events.is_some()
        || frame.unsubscribe.is_some()
        || frame.grant.is_some()
        || frame.token.is_some()
        || frame.principal.is_some()
        || frame.trace.is_some()
        || (control.is_some() && signed_revocations.is_some())
    {
        return true;
    }
    if let Some(snapshot) = signed_revocations {
        let Some(key) = key else {
            return true;
        };
        let workspace = match crate::node::current_pin() {
            Some(pin) => pin.workspace().to_owned(),
            None => return true,
        };
        match revocations.apply(
            snapshot,
            key,
            &workspace,
            crate::http::now_ms().max(0) as u64,
        ) {
            Ok(crate::revocations::Applied::Replaced) => {}
            Ok(crate::revocations::Applied::EqualEpochIgnored) => {
                eprintln!(
                    "summrise-device: ignoring a revocation snapshot at the pinned epoch with a different set"
                );
            }
            Ok(
                crate::revocations::Applied::Unchanged
                | crate::revocations::Applied::Stale
                | crate::revocations::Applied::Disabled,
            ) => {}
            Err(error) => {
                eprintln!("summrise-device: a revocation snapshot was not applied: {error}");
            }
        }
        return true;
    }
    let Some(control) = control else {
        return true;
    };
    let Some(key) = key else {
        return true;
    };
    let bytes = control.signature.as_bytes();
    if bytes.len() != 128 {
        return true;
    }
    let mut raw = [0u8; 64];
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let text = std::str::from_utf8(pair)
            .ok()
            .and_then(|text| u8::from_str_radix(text, 16).ok());
        let Some(byte) = text else {
            return true;
        };
        raw[index] = byte;
    }
    if key
        .verify_strict(
            control.canonical_message().as_bytes(),
            &Signature::from_bytes(&raw),
        )
        .is_err()
    {
        return true;
    }
    if node::current_pin().is_some_and(|pin| pin.workspace() != control.workspace) {
        return true;
    }
    // A control fact is the console's statement of its current epoch, so it confirms the pin
    // even at an equal epoch; a higher one raises and confirms together.
    node::confirm_pin(
        &control.workspace,
        control.grant_epoch,
        crate::http::now_ms().max(0) as u64,
    );
    true
}

/// Handle one socket frame; `None` means the frame was malformed and cannot be correlated.
async fn handle_frame(
    text: &str,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
) -> Option<Value> {
    let frame: RemoteFrame = match serde_json::from_str(text) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: the console sent a malformed frame: {error}");
            return None;
        }
    };

    // Control frames are handled before admission: they carry no call and write no row.
    if handle_control(&frame, key, server.revocations()) {
        return None;
    }

    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(remote::requested_tool)
        .map(str::to_owned);

    let target = format!("mcp:{}", endpoint.device_id);
    let principal_door = remote::PrincipalDoor {
        target: &target,
        pin: crate::node::current_pin(),
        replay: server.principal_replay(),
        root_key: key.copied(),
    };
    let admitted = match remote::admit_with_principal(
        &frame,
        &endpoint.device_id,
        key,
        crate::http::now_ms(),
        remote::Transport::Console,
        server.nonces(),
        server.c1_verify().then_some(&principal_door),
    ) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            server
                .audit_refused(
                    tool.as_deref().unwrap_or("(unknown)"),
                    refusal.detail(),
                    Arrival::Console,
                    None,
                )
                .await;
            return Some(json!({
                "id": frame.id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    refusal.message(),
                ),
            }));
        }
    };

    let caller = match &admitted {
        remote::Admitted::Grant(envelope) => Caller::Granted {
            grant: &envelope.grant,
            arrival: Arrival::Console,
            peer: None,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Token(scope) => Caller::Console {
            token_id: &scope.token_id,
            scopes: &scope.scopes,
            allow_destructive: scope.allow_destructive,
            arrival: Arrival::Console,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Principal(principal) => Caller::Principal {
            principal,
            arrival: Arrival::Console,
            trace: frame.trace.as_deref(),
        },
    };
    let Some(mcp) = frame.mcp.as_ref() else {
        eprintln!("summrise-device: a frame carried neither a request nor a subscription");
        return None;
    };
    let (response, journal_seq) = server.handle_acknowledged(mcp, caller).await;
    // **ONE WIRE TYPE, TWO SIDES.** The answer is `summrise_protocol::Answer`, the type the console
    // parses: the outcome half's journal `seq` rides the frame, never the JSON-RPC body an MCP
    // client sees. It is absent when this process keeps no journal or the call never finished.
    let body = if response.get("error").is_some() {
        summrise_protocol::Body::Error { error: response }
    } else {
        summrise_protocol::Body::Result { result: response }
    };
    let answer = summrise_protocol::Answer {
        id: frame.id,
        journal_seq,
        body,
    };
    serde_json::to_value(answer).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use summrise_protocol::revocations::PeerRevocationsV1;
    use summrise_protocol::ControlStateV1;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::protocol::Role;
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use tokio_tungstenite::{accept_hdr_async, WebSocketStream};

    use super::*;
    use crate::capabilities::terminal;
    use crate::test_support::TempDir;
    use summrise_core::grant::{canonical_message, Grant, GrantEnvelope};
    use summrise_core::{Holder, HolderKind};
    use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentV1};

    const SIGNING_SEED: [u8; 32] = [0x51; 32];
    const TOKEN: [u8; 32] = [0x6b; 32];

    /// The holder a granted console frame arrives as: a grant through the console.
    fn grant_holder() -> Holder {
        Holder {
            kind: HolderKind::Grant,
            token_id: None,
        }
    }

    /// **A GRANTED FRAME'S WORK IS SESSION-BOUND (round 27).** A grant is a client credential, so a
    /// device-scope transaction is no longer its to begin: the frame works inside a session and
    /// rides that session's transaction, which it passes on the calls that name no session
    /// (`files.*`, `runs.exec`). The session is created directly on the registry, so the test still
    /// measures only the frame's own audit pair.
    async fn begin_frame_session(server: &DeviceServer) -> String {
        let session = server
            .terminal_registry()
            .create(
                grant_holder(),
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a local shell for the granted frame");
        server
            .txns()
            .begin(
                grant_holder(),
                "console test session work",
                Some(summrise_core::SessionRef::new(session.as_str())),
                None,
                now_ms(),
            )
            .expect("a session-bound transaction begins")
            .id()
            .as_str()
            .to_owned()
    }

    /// The call a frame sends, riding the session's transaction on a tool that names no session:
    /// the umbrella is the transaction's, so the id is the whole contract.
    fn with_txn(call: Value, txn: &str) -> Value {
        let mut call = call;
        call["params"]["arguments"]["txn"] = json!(txn);
        call
    }

    /// The same for a session: the frame inherits it by the session its arguments name.
    fn begin_session_txn(server: &DeviceServer, session: &terminal::SessionId) {
        server
            .txns()
            .begin(
                grant_holder(),
                "console test session work",
                Some(summrise_core::SessionRef::new(session.as_str())),
                None,
                now_ms(),
            )
            .expect("a session-bound transaction begins");
    }

    /// The console's operator door, as the console channel derives it.
    fn console_holder() -> Holder {
        Holder {
            kind: HolderKind::Console,
            token_id: Some("operator".to_owned()),
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn device_id() -> String {
        "ab".repeat(32)
    }

    fn token() -> String {
        hex(&TOKEN)
    }

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&SIGNING_SEED)
    }

    /// A pin over a unique empty path: the control-state tests never apply a snapshot, so nothing
    /// is written and no two tests share a file.
    fn no_revocations() -> crate::revocations::RevocationPin {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::revocations::RevocationPin::new(&std::env::temp_dir().join(format!(
            "summrise-revocations-{}-{unique}",
            std::process::id()
        )))
    }

    /// The control-state tests' `handle_control`, over an empty pin.
    fn handle_test_control(frame: &RemoteFrame, key: Option<&VerifyingKey>) -> bool {
        handle_control(frame, key, &no_revocations())
    }

    fn endpoint(url: &str) -> ConsoleEndpoint {
        ConsoleEndpoint {
            channel_url: format!("{url}/devices/{}/channel", device_id()),
            device_id: device_id(),
            token: token(),
            pin: None,
        }
    }

    fn now_ms() -> i64 {
        crate::http::now_ms()
    }

    fn grant(tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
        grant_allowing(tools, expires_at_ms, false)
    }

    /// A grant whose signed `allow_destructive` is exactly `allow_destructive`.
    fn grant_allowing(
        tools: &[&str],
        expires_at_ms: u64,
        allow_destructive: bool,
    ) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms,
                allow_destructive,
                // One nonce per grant, as the console's signer does it: a frame built twice in a test
                // must carry the same nonce for the replay check to have something to compare.
                nonce: "5a5a".repeat(8),
                grant_epoch: 0,
            },
        )
    }

    fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
        let signature = key.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    /// A grant at one epoch, so a call can be read against a pin the test controls.
    fn grant_at_epoch(tools: &[&str], expires_at_ms: u64, grant_epoch: u64) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms,
                allow_destructive: false,
                nonce: "6b6b".repeat(8),
                grant_epoch,
            },
        )
    }

    /// A handler with its own data directory and files root.
    fn fixture(label: &str) -> (DeviceServer, Config, TempDir) {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let config = Config {
            install,
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root,
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: Some("ws://unused".to_owned()),
            console_token_file: Some(dir.join("console")),
            console_allow_plaintext: true,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let server = DeviceServer::new(&config, terminal::Limits::default());
        (server, config, dir)
    }

    fn audit_lines(config: &Config) -> Vec<Value> {
        match fs::read_to_string(config.data.join("events.jsonl")) {
            Ok(contents) => contents
                .lines()
                .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("the audit log is readable: {error}"),
        }
    }

    /// Poll the audit log until `matched` accepts one line, or fail at `cap`.
    ///
    /// The audit line for a decision is appended before its answer is queued, so it is the
    /// event that says the decision was made. `cap` is a deadlock guard, not a latency
    /// assertion: a loaded runner may take seconds to schedule the frame, and the panic names
    /// how long was actually waited plus the audit tail, so a cap regression is
    /// distinguishable from a slow host.
    async fn wait_for_audit(
        config: &Config,
        cap: Duration,
        what: &str,
        mut matched: impl FnMut(&Value) -> bool,
    ) -> Value {
        let started = std::time::Instant::now();
        tokio::time::timeout(cap, async {
            loop {
                if let Some(line) = audit_lines(config).into_iter().find(|line| matched(line)) {
                    return line;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let tail: Vec<Value> = audit_lines(config).into_iter().rev().take(6).collect();
            panic!(
                "{what} was not audited within {cap:?} (waited {:?}); audit tail: {tail:?}",
                started.elapsed()
            )
        })
    }

    /// One connection the fake console accepted, with the handshake facts the device sent.
    struct Connection {
        uri: String,
        authorization: Option<String>,
        socket: WebSocketStream<tokio::net::TcpStream>,
    }

    /// A console-shaped listener on loopback: it accepts, records, and hands the socket to the test.
    struct FakeConsole {
        url: String,
        connections: mpsc::UnboundedReceiver<Connection>,
        _task: JoinHandle<()>,
    }

    impl FakeConsole {
        #[allow(clippy::result_large_err)] // the handshake callback's error type is tungstenite's
        async fn start() -> FakeConsole {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback listener");
            let url = format!("ws://{}", listener.local_addr().expect("the bound address"));
            let (sender, connections) = mpsc::unbounded_channel();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let sender = sender.clone();
                    tokio::spawn(async move {
                        let seen = Arc::new(Mutex::new(None));
                        let seen_in = Arc::clone(&seen);
                        let Ok(socket) = accept_hdr_async(
                            stream,
                            move |request: &Request, response: Response| {
                                let authorization = request
                                    .headers()
                                    .get("authorization")
                                    .and_then(|value| value.to_str().ok())
                                    .map(str::to_owned);
                                *seen_in.lock().expect("the handshake lock") =
                                    Some((request.uri().to_string(), authorization));
                                Ok(response)
                            },
                        )
                        .await
                        else {
                            return;
                        };
                        let (uri, authorization) = seen
                            .lock()
                            .expect("the handshake lock")
                            .take()
                            .expect("seen");
                        let _ = sender.send(Connection {
                            uri,
                            authorization,
                            socket,
                        });
                    });
                }
            });
            FakeConsole {
                url,
                connections,
                _task: task,
            }
        }

        async fn next(&mut self) -> Connection {
            tokio::time::timeout(Duration::from_secs(5), self.connections.recv())
                .await
                .expect("the device connects")
                .expect("the listener is alive")
        }
    }

    async fn send_frame<S>(socket: &mut S, frame: Value)
    where
        S: futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    {
        socket
            .send(WsMessage::text(frame.to_string()))
            .await
            .expect("the frame is sent");
    }

    /// The next frame that answers a request.
    ///
    /// The host report is unsolicited and rides the same socket, so it can land before or after any
    /// answer — the console keys it by `host`, not by `id`. A test that reads "the next frame" after
    /// sending a request wants the answer and must not depend on which of the two the loop flushed
    /// first.
    async fn next_frame<S>(socket: &mut S) -> Value
    where
        S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
            + Unpin,
    {
        loop {
            match socket
                .next()
                .await
                .expect("the socket is open")
                .expect("a frame")
            {
                WsMessage::Text(text) => {
                    let frame: Value =
                        serde_json::from_str(text.as_str()).expect("the frame is JSON");
                    if frame.get("host").is_some() {
                        continue;
                    }
                    return frame;
                }
                WsMessage::Close(_) => panic!("the device closed the channel"),
                _ => {}
            }
        }
    }

    fn read_call(id: u64, path: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": "files.read", "arguments": { "path": path } },
        })
    }

    fn state_call(id: u64) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} },
        })
    }

    fn write_call(id: u64, path: &str) -> Value {
        write_call_with(id, path, "must not land")
    }

    fn write_call_with(id: u64, path: &str, content: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "files.write",
                "arguments": { "path": path, "content": content }
            },
        })
    }

    #[test]
    fn the_pinned_key_refuses_the_placeholder_and_a_malformed_key() {
        assert_eq!(
            parse_console_key(Some(PLACEHOLDER_CONSOLE_GRANT_KEY_HEX)),
            Err(KeyError::Placeholder)
        );
        assert_eq!(parse_console_key(None), Err(KeyError::Placeholder));
        assert_eq!(parse_console_key(Some("not-hex")), Err(KeyError::BadKey));
        assert!(
            parse_console_key(Some(&hex(&signing().verifying_key().to_bytes()))).is_ok(),
            "a real key is accepted"
        );
    }

    /// A refusal is final; a network fault is not. The classifier is the difference between a device
    /// that re-enrolls and one that retries a dead token for ever.
    #[test]
    fn an_authentication_refusal_is_told_apart_from_a_network_fault() {
        for status in [401u16, 403] {
            let response = tokio_tungstenite::tungstenite::http::Response::builder()
                .status(status)
                .body(None)
                .expect("a response builds");
            let error = tokio_tungstenite::tungstenite::Error::Http(Box::new(response));
            assert_eq!(refusal_status(&error), Some(status));
        }

        let response = tokio_tungstenite::tungstenite::http::Response::builder()
            .status(502)
            .body(None)
            .expect("a response builds");
        let error = tokio_tungstenite::tungstenite::Error::Http(Box::new(response));
        assert_eq!(
            refusal_status(&error),
            None,
            "a gateway fault is worth retrying"
        );
        assert_eq!(
            refusal_status(&tokio_tungstenite::tungstenite::Error::ConnectionClosed),
            None
        );
    }

    #[test]
    fn the_channel_url_accepts_the_console_spellings_and_refuses_the_rest() {
        for (base, expected) in [
            (
                "ws://127.0.0.1:8080",
                "ws://127.0.0.1:8080/devices/ab/channel?v=0.0.0-test",
            ),
            (
                "http://127.0.0.1:8080/",
                "ws://127.0.0.1:8080/devices/ab/channel?v=0.0.0-test",
            ),
            (
                "https://console.example.test",
                "wss://console.example.test/devices/ab/channel?v=0.0.0-test",
            ),
            (
                "wss://console.example.test/console",
                "wss://console.example.test/console/devices/ab/channel?v=0.0.0-test",
            ),
        ] {
            let actual = channel_url(base, "ab", "0.0.0-test", None, true).expect(base);
            assert!(actual.starts_with(expected), "{base}: {actual}");
            // The machine's own name follows the version, encoded so a space or `&` survives.
            if let Some(name) = host_name() {
                assert_eq!(
                    actual,
                    format!("{expected}&n={}", percent_encode(&name)),
                    "{base}: the name is announced with the version"
                );
            }
        }

        for bad in [
            "",
            "console.example.test",
            "ftp://host",
            "ws://",
            "ws://host/a b",
        ] {
            assert!(
                channel_url(bad, "ab", "0.0.0-test", None, true).is_err(),
                "{bad:?} must be refused"
            );
        }
    }

    /// Plaintext to another machine carries the registration token in the clear; to this machine it
    /// never crosses a wire. The operator's `allow_plaintext` is the only way past the rule.
    #[test]
    fn a_plaintext_channel_is_loopback_or_explicitly_allowed() {
        for base in [
            "ws://127.0.0.1:19000",
            "http://127.0.0.1:19000/console",
            "ws://localhost:19000",
            "ws://[::1]:19000",
            // A tailnet / LAN link is private transport, so it needs no allowance: the deployed
            // device reaches its console this way (100.74.250.98), and refusing it rolled a working
            // install back once.
            "ws://100.74.250.98:19000",
            "ws://10.1.2.3:19000",
            "ws://192.168.1.5:19000",
            "ws://[fd7a:115c:a1e0::1]:19000",
            "https://console.example.test",
            "wss://console.example.test",
        ] {
            assert!(
                channel_url(base, "ab", "0.0.0-test", None, false).is_ok(),
                "{base:?} must be accepted without an allowance"
            );
        }

        for base in [
            "ws://8.8.8.8:19000",
            "http://console.example.test",
            "ws://203.0.113.10:19000",
        ] {
            let error = channel_url(base, "ab", "0.0.0-test", None, false)
                .expect_err("plaintext off this machine is refused by default");
            assert!(
                matches!(error, ConsoleError::PlaintextChannel { .. }),
                "{base}: {error:?}"
            );
            let allowed = channel_url(base, "ab", "0.0.0-test", None, true)
                .expect("an explicit allowance is honoured");
            assert!(
                allowed.starts_with("ws://"),
                "{base}: an allowed plaintext base still becomes a ws channel: {allowed}"
            );
        }

        let error = channel_url("ws://8.8.8.8:19000", "ab", "0.0.0-test", None, false)
            .expect_err("refused");
        assert!(
            error.to_string().contains("8.8.8.8"),
            "the refusal names the host: {error}"
        );
    }

    #[test]
    fn the_enrollment_file_accepts_the_registration_response_and_two_plain_values() {
        let json = format!(r#"{{"id":"{}","token":"{}"}}"#, device_id(), token());
        assert_eq!(
            parse_enrollment(&json),
            Some((device_id(), token())),
            "the console's own registration response is the primary shape"
        );
        for text in [
            format!("{}\n{}\n", device_id(), token()),
            format!("{} {}", device_id(), token()),
            format!("{}{}{}", device_id(), ":", token()),
        ] {
            assert_eq!(parse_enrollment(&text), Some((device_id(), token())));
        }
        for bad in [
            "",
            "abc",
            &"ab".repeat(31),
            &format!("{} {}", device_id(), "zz"),
        ] {
            assert_eq!(parse_enrollment(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_endpoint_loads_the_registration_file_and_builds_the_channel_url() {
        // The node identity check below reads a process-wide env var; hold the same lock so this
        // test always observes the unset environment it assumes.
        let _lock = NODE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = TempDir::new("console-enrollment");
        let token_file = dir.join("console.json");
        fs::write(
            &token_file,
            serde_json::json!({
                "id": device_id(),
                "public_key": device_id(),
                "name": "the test device",
                "registered_at_ms": 1,
                "last_seen_ms": 1,
                "token": token(),
            })
            .to_string(),
        )
        .expect("the registration response is written");
        #[cfg(windows)]
        summrise_winsec::protect_file(&token_file)
            .expect("the fixture token file is protected the way enrollment writes it");
        let mut config = Config {
            install: dir.join("install"),
            data: dir.join("data"),
            port: 0,
            token_file: dir.join("token"),
            files_root: dir.join("workspace"),
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: Some("https://console.example.test".to_owned()),
            console_token_file: Some(token_file),
            console_allow_plaintext: true,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };

        let loaded = ConsoleEndpoint::from_config(&config)
            .expect("the registration file loads")
            .expect("both console facts are present");
        assert_eq!(loaded.device_id, device_id());
        assert_eq!(loaded.token, token());
        let mut expected = format!(
            "wss://console.example.test/devices/{}/channel?v={}",
            device_id(),
            env!("CARGO_PKG_VERSION")
        );
        // The machine's name rides with the version wherever the machine has one. An expectation that
        // hardcodes its absence passes on a runner that inherits neither `COMPUTERNAME` nor `HOSTNAME`
        // (the Linux job does not) and fails on every Windows machine, where `COMPUTERNAME` is always
        // set — which is how this test went red on 2026-10-24 (run 40080082612) after 98 commits of
        // nobody running it.
        if let Some(name) = host_name() {
            expected.push_str(&format!("&n={}", percent_encode(&name)));
        }
        assert_eq!(loaded.channel_url, expected);

        config.console_url = None;
        config.console_token_file = None;
        assert!(
            matches!(ConsoleEndpoint::from_config(&config), Ok(None)),
            "no console facts means the feature is off, not an error"
        );
    }

    // ---- P2-2: the node identity check (SUMMRISE_NODE=1) ----

    /// The env gate is process-wide; the tests that flip it hold this lock for the whole window,
    /// and [`NodeEnvGuard`] clears it on drop so a failed assertion cannot leak it into later
    /// tests. The lock is released after the guard (field order), so the clear happens inside it.
    static NODE_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct NodeEnvGuard;

    impl Drop for NodeEnvGuard {
        fn drop(&mut self) {
            std::env::remove_var(NODE_ENV);
        }
    }

    /// One test's hold on the process-wide env gate: the guard clears the variable, then the lock
    /// is released.
    struct NodeEnv {
        _guard: NodeEnvGuard,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    /// Serialize the env gate and set it for one test's window: `Some(value)` sets it, `None`
    /// removes it.
    fn node_env(value: Option<&str>) -> NodeEnv {
        let lock = NODE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match value {
            Some(value) => std::env::set_var(NODE_ENV, value),
            None => std::env::remove_var(NODE_ENV),
        }
        NodeEnv {
            _guard: NodeEnvGuard,
            _lock: lock,
        }
    }

    /// A console link fixture: a token file naming the node's own id (or [`device_id`] when there
    /// is no identity), and an identity in `<data>` when `mint` is true. Returns the kept temp
    /// directory, the config, and the minted node id. Rewrite the token file to name another id.
    fn node_link(label: &str, mint: bool) -> (TempDir, Config, Option<String>) {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let node_id = mint.then(|| {
            crate::identity::load_or_mint(&data)
                .expect("the fixture identity is minted")
                .public_hex()
        });
        write_token_file(&dir, node_id.as_deref().unwrap_or(&device_id()));
        let config = Config {
            install: dir.join("install"),
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root: dir.join("workspace"),
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: Some("https://console.example.test".to_owned()),
            console_token_file: Some(dir.join("console-token.json")),
            console_allow_plaintext: true,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        (dir, config, node_id)
    }

    /// Write the registration file the console hands out: the channel id and a token.
    fn write_token_file(dir: &TempDir, channel_id: &str) {
        let token_file = dir.join("console-token.json");
        fs::write(
            &token_file,
            serde_json::json!({"id": channel_id, "token": token()}).to_string(),
        )
        .expect("the registration file is written");
        #[cfg(windows)]
        summrise_winsec::protect_file(&token_file)
            .expect("the fixture token file is protected the way enrollment writes it");
    }

    #[test]
    fn the_channel_and_the_mesh_use_one_id_when_the_node_check_is_on() {
        let _env = node_env(Some("1"));
        let (_dir, config, node_id) = node_link("node-check-same", true);
        let node_id = node_id.expect("the fixture minted an identity");

        let endpoint = ConsoleEndpoint::from_config(&config)
            .expect("the channel and the node present one id")
            .expect("the console link is configured");
        assert_eq!(
            endpoint.device_id, node_id,
            "the channel id is the node's own id"
        );
    }

    #[test]
    fn a_mismatched_identity_is_refused_when_the_node_check_is_on() {
        let _env = node_env(Some("1"));
        let (dir, config, node_id) = node_link("node-check-mismatch", true);
        let node_id = node_id.expect("the fixture minted an identity");
        let channel_id = "ab".repeat(32);
        write_token_file(&dir, &channel_id);

        let error = ConsoleEndpoint::from_config(&config).expect_err("two ids are refused");
        let token_file = config
            .console_token_file
            .clone()
            .expect("the fixture configured a token file");
        let identity_file = config.data.join(crate::identity::IDENTITY_FILE);
        match &error {
            ConsoleError::IdentityMismatch {
                channel_id: named_channel,
                channel_file,
                node_id: named_node,
                identity_file: named_identity,
            } => {
                assert_eq!(named_channel, &channel_id);
                assert_eq!(channel_file, &token_file);
                assert_eq!(named_node, &node_id);
                assert_eq!(named_identity, &identity_file);
            }
            other => panic!("expected IdentityMismatch, got {other:?}"),
        }
        let message = error.to_string();
        assert!(
            message.contains(&channel_id),
            "the refusal names the channel id: {message}"
        );
        assert!(
            message.contains(&node_id),
            "the refusal names the node id: {message}"
        );
        assert!(
            message.contains(&token_file.display().to_string()),
            "the refusal names the token file: {message}"
        );
        assert!(
            message.contains(&identity_file.display().to_string()),
            "the refusal names the identity file: {message}"
        );
        assert!(
            !config.data.join("events.jsonl").exists(),
            "a startup refusal writes no audit row"
        );
    }

    #[test]
    fn a_missing_identity_is_refused_when_the_node_check_is_on() {
        let _env = node_env(Some("1"));
        let (_dir, config, node_id) = node_link("node-check-missing", false);
        assert!(node_id.is_none(), "the fixture minted nothing");
        let identity_file = config.data.join(crate::identity::IDENTITY_FILE);
        let token_file = config
            .console_token_file
            .clone()
            .expect("the fixture configured a token file");

        let error = ConsoleEndpoint::from_config(&config).expect_err("no identity is refused");
        match &error {
            ConsoleError::NodeIdentity {
                channel_id,
                channel_file,
                source,
            } => {
                assert_eq!(channel_id, &device_id());
                assert_eq!(channel_file, &token_file);
                assert!(
                    matches!(source, crate::node::NodeError::NoIdentity { path } if path == &identity_file),
                    "the source is the missing identity: {source}"
                );
            }
            other => panic!("expected NodeIdentity, got {other:?}"),
        }
        assert!(
            !identity_file.exists(),
            "the check reads the identity, it never mints one"
        );
        let message = error.to_string();
        assert!(
            message.contains(&device_id()),
            "the refusal names the channel id: {message}"
        );
        assert!(
            message.contains(&token_file.display().to_string()),
            "the refusal names the token file: {message}"
        );
        assert!(
            message.contains(&identity_file.display().to_string()),
            "the refusal names the identity file: {message}"
        );
    }

    #[test]
    fn the_check_is_off_by_default() {
        let _env = node_env(None);
        let (dir, config, node_id) = node_link("node-check-off", true);
        assert!(node_id.is_some(), "the fixture minted an identity");
        let channel_id = "ab".repeat(32);
        write_token_file(&dir, &channel_id);

        let endpoint = ConsoleEndpoint::from_config(&config)
            .expect("with the check off, today's behavior is kept")
            .expect("the console link is configured");
        assert_eq!(
            endpoint.device_id, channel_id,
            "the channel id is used as before"
        );

        // Only the literal "1" turns the check on: no trimming, no case folding.
        for value in [
            None,
            Some(""),
            Some("0"),
            Some("true"),
            Some("on"),
            Some(" 1"),
            Some("1 "),
        ] {
            assert!(!node_check_from(value), "{value:?} is not the literal 1");
        }
        assert!(node_check_from(Some("1")));
    }

    #[test]
    fn the_refusal_names_no_secret() {
        let _env = node_env(Some("1"));
        let (dir, config, _node_id) = node_link("node-check-secret", true);
        write_token_file(&dir, &"ab".repeat(32));
        let seed = fs::read_to_string(config.data.join(crate::identity::IDENTITY_FILE))
            .expect("the fixture identity is readable")
            .trim()
            .to_owned();
        assert_eq!(seed.len(), 64, "the identity file holds the seed in hex");

        let error = ConsoleEndpoint::from_config(&config).expect_err("two ids are refused");
        let message = error.to_string();
        assert!(
            !message.contains(&token()),
            "the channel token must not be in the message: {message}"
        );
        assert!(
            !message.contains(&seed),
            "the identity seed must not be in the message: {message}"
        );
        // Debug is what a panic or a log line would print, so it is held to the same rule.
        let debug = format!("{error:?}");
        assert!(
            !debug.contains(&token()),
            "the channel token must not be in the debug form: {debug}"
        );
        assert!(
            !debug.contains(&seed),
            "the identity seed must not be in the debug form: {debug}"
        );
    }

    #[tokio::test]
    async fn device_events_follow_from_the_cursor() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-console-events-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bus =
            Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
        bus.publish("a", json!({})).unwrap();
        bus.publish("b", json!({})).unwrap();

        let (outgoing, mut frames) = mpsc::channel(8);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let frame: remote::RemoteFrame =
            serde_json::from_value(json!({ "id": 7, "events": { "from_seq": 2 } }))
                .expect("the frame parses");
        spawn_events(
            frame,
            Some(Arc::clone(&bus)),
            outgoing,
            Arc::clone(&streams),
        );

        let first = frames.recv().await.expect("one event").release().0;
        assert_eq!(first["evt"]["sub"], 7);
        assert_eq!(first["evt"]["event"]["seq"], 2);
        assert_eq!(first["evt"]["event"]["type"], "b");

        for _ in 0..100 {
            if lock_streams(&streams).contains_key(&7) {
                break;
            }
            tokio::task::yield_now().await;
        }
        let stop = lock_streams(&streams)
            .remove(&7)
            .expect("the subscription is registered");
        let _ = stop.send(());
    }

    /// A cursor retention has passed is told what was lost before any retained row arrives, and the
    /// retained rows still follow from the oldest one instead of the cursor that no longer exists.
    #[tokio::test]
    async fn device_events_report_a_retention_reset_before_the_retained_rows() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-console-reset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let journal = dir.join("journal");
        let bus =
            Arc::new(summrise_bus::Bus::open_with(&journal, 200, 300).expect("the journal opens"));
        for index in 0..10 {
            bus.publish("e", json!({ "i": index })).unwrap();
        }
        assert!(
            !journal.join("000001.seg").exists(),
            "retention should have dropped the first segment"
        );

        let (outgoing, mut frames) = mpsc::channel(16);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let frame: remote::RemoteFrame =
            serde_json::from_value(json!({ "id": 7, "events": { "from_seq": 1 } }))
                .expect("the frame parses");
        spawn_events(
            frame,
            Some(Arc::clone(&bus)),
            outgoing,
            Arc::clone(&streams),
        );

        let first = frames
            .recv()
            .await
            .expect("the reset is the first frame")
            .release()
            .0;
        assert_eq!(first["evt"]["sub"], 7);
        assert!(
            first["evt"].get("event").is_none(),
            "a reset is not a journal event: {first}"
        );
        let reset = &first["evt"]["reset"];
        let snapshot_seq = reset["snapshot_seq"]
            .as_u64()
            .expect("the reset names the snapshot sequence");
        assert!(snapshot_seq > 0, "retention lost at least one row");
        assert_eq!(reset["lost"]["from"], 1);
        assert_eq!(reset["lost"]["to"], snapshot_seq);

        let later = frames
            .recv()
            .await
            .expect("a retained row follows the reset")
            .release()
            .0;
        assert!(
            later["evt"].get("reset").is_none(),
            "only the first frame is the reset: {later}"
        );
        assert_eq!(later["evt"]["event"]["seq"], snapshot_seq + 1);

        for _ in 0..100 {
            if lock_streams(&streams).contains_key(&7) {
                break;
            }
            tokio::task::yield_now().await;
        }
        let stop = lock_streams(&streams)
            .remove(&7)
            .expect("the subscription is registered");
        let _ = stop.send(());
    }

    /// The channel coming back is the machine's wake, and the console is what tells the checker.
    ///
    /// The unit tests prove the guard; this proves the wire from the socket to it: a connection the
    /// console accepted asks for exactly one check, without waiting for a frame.
    #[tokio::test]
    async fn a_console_connection_asks_the_update_checker() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (server, _config, _dir) = fixture("console-wake");
        let probes = Arc::new(AtomicUsize::new(0));
        let checker =
            crate::update_check::test_checker(server.store().clone(), Arc::clone(&probes));
        let server = server.with_update_check(Some(checker));
        let mut console = FakeConsole::start().await;
        let _handle = spawn_with_key(
            endpoint(&console.url),
            server,
            Some(signing().verifying_key()),
        );
        let _connection = console.next().await;

        tokio::time::timeout(Duration::from_secs(5), async {
            while probes.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the accepted channel is a wake");
        assert_eq!(probes.load(Ordering::SeqCst), 1);
    }

    /// A slow tool is one call, not the whole channel.
    ///
    /// On 2026-10-27 an `scp` through `runs.exec` ran 420 s on 14rjcr8, and the serial loop let every
    /// later frame wait behind it: the console recorded 504 for `host.facts`, `terminal.list` and the
    /// run itself while the device was alive and answering nothing. The second call here must answer
    /// while the first still runs.
    #[tokio::test]
    async fn a_slow_call_does_not_hold_the_channel() {
        let (server, config, _dir) = fixture("console-concurrent");
        // The run is the frame's work, and a grant works inside a session: the frame rides that
        // session's transaction on the call, which names no session of its own.
        let txn = begin_frame_session(&server).await;
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        // The fixture may already have audited calls of its own; only a call id that is new
        // after the two frames below can be this test's fast call.
        let audited_before: Vec<u64> = audit_lines(&config)
            .iter()
            .filter_map(|line| line["id"].as_u64())
            .collect();

        // Four seconds, whichever platform: long enough that a serial channel cannot answer the
        // second frame before the first ends, short enough for a test suite.
        #[cfg(windows)]
        let slow = json!({ "command": "cmd", "args": ["/C", "ping", "-n", "5", "127.0.0.1"] });
        #[cfg(not(windows))]
        let slow = json!({ "command": "sleep", "args": ["4"] });

        let mut slow_arguments = slow;
        slow_arguments["timeout_ms"] = json!(10_000);
        slow_arguments["txn"] = json!(txn);
        send_frame(
            &mut connection.socket,
            json!({
                "id": 7,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 70,
                    "method": "tools/call",
                    "params": { "name": "runs.exec", "arguments": slow_arguments },
                }),
                "grant": grant_allowing(&["runs.exec"], now_ms() as u64 + 60_000, true),
            }),
        )
        .await;
        send_frame(
            &mut connection.socket,
            json!({
                "id": 8,
                "mcp": state_call(71),
                "grant": grant(&["state.get"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        // The fast call is synchronised on its audit lines, not on a wall clock: the begin line
        // names the call id and the end line is appended before the answer is queued. The caps
        // are deadlock guards, not latency assertions (the sibling busy test states the same
        // rule). A serialized channel is still caught: the first frame read below would then be
        // the slow answer, not the fast one.
        const DECISION_CAP: Duration = Duration::from_secs(60);
        const ANSWER_CAP: Duration = Duration::from_secs(30);
        let fast = wait_for_audit(
            &config,
            DECISION_CAP,
            "the fast call's begin line",
            |line| {
                line["event"] == "begin"
                    && line["tool"] == "state.get"
                    && line["id"]
                        .as_u64()
                        .is_some_and(|id| !audited_before.contains(&id))
            },
        )
        .await;
        let fast_id = fast["id"].clone();
        wait_for_audit(&config, DECISION_CAP, "the fast call's end line", |line| {
            line["event"] == "end" && line["id"] == fast_id
        })
        .await;

        let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut connection.socket))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "the fast answer was not on the socket within {ANSWER_CAP:?} after its audit end"
                )
            });
        assert_eq!(answer["id"], 8, "the fast call answers first: {answer}");
        let slow_answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut connection.socket))
            .await
            .unwrap_or_else(|_| {
                panic!("the slow answer was not on the socket within {ANSWER_CAP:?} after the fast one")
            });
        assert_eq!(
            slow_answer["id"], 7,
            "the slow call answers when it ends: {slow_answer}"
        );
        handle.abort();
    }

    /// A full channel answers "the device is busy" instead of parking the frame for ever.
    ///
    /// With all sixteen permits held, a fast tool's frame used to wait for one to be released —
    /// indistinguishable to the console from a frame the device accepted and dropped, and past the
    /// console's own 30 s wait a timeout instead of a reason. The answer must be the transport's
    /// error envelope, with its audit begin and end; once a permit is free the same frame runs.
    ///
    /// The wait is event-driven, not a wall-clock bet: `audit_refused` appends the begin and end
    /// audit lines before the answer is queued, so the test polls for the `busy` end line and only
    /// then reads the answer frame. The caps (120 s for the decision, 30 s for the socket read) are
    /// deadlock guards, not latency assertions — under a loaded runner the old 7 s budget left only
    /// 2 s for the 5 s producer timer plus audit I/O, scheduling and socket handoff, which made
    /// this test flake even though the busy path was still running. `IN_FLIGHT_WAIT` itself stays a
    /// product constant and is untouched.
    ///
    /// Mutation proof: with the acquire unbounded again no `busy` end line is ever audited, so the
    /// decision cap elapses instead of the answer assertions running.
    #[tokio::test]
    async fn a_full_channel_answers_busy_instead_of_parking_the_frame() {
        let (server, config, _dir) = fixture("console-in-flight-busy");
        // Hold all sixteen permits before the socket opens. A real saturation would be sixteen
        // parked calls, but then the fixture's own session output would decide when a permit
        // frees, and this test would be measuring timing rather than a bound.
        let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
        let held = Arc::clone(&in_flight)
            .acquire_many_owned(MAX_IN_FLIGHT_FRAMES as u32)
            .await
            .expect("every permit is free in a fresh channel");
        let (mut console, serve) = piped_console_with(&server, 1024 * 1024, in_flight).await;

        send_frame(
            &mut console,
            json!({
                "id": 300,
                "mcp": state_call(2_000),
                "grant": grant_once(&["state.get"], "b900"),
            }),
        )
        .await;
        // audit_refused writes the begin and end lines before the answer is queued, so the busy
        // end line is the signal that the decision was made. The generous cap only guards against
        // a deadlock; a normal run still takes about IN_FLIGHT_WAIT. Never stop polling on a
        // different error_kind: a grant-refusal regression must fail by cap, not an early exit.
        const BUSY_DECISION_CAP: Duration = Duration::from_secs(120);
        const ANSWER_CAP: Duration = Duration::from_secs(30);
        tokio::time::timeout(BUSY_DECISION_CAP, async {
            loop {
                if audit_lines(&config)
                    .iter()
                    .any(|line| line["event"] == "end" && line["error_kind"] == "busy")
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("a full channel audits a busy decision instead of parking the frame");
        let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut console))
            .await
            .expect("the busy decision is answered on the socket");
        assert_eq!(answer["id"], 300, "{answer}");
        assert_eq!(
            answer["error"]["error"]["code"],
            json!(DEVICE_BUSY_CODE),
            "busy is its own code, not a grant refusal: {answer}"
        );
        assert_eq!(
            answer["error"]["error"]["message"],
            json!(DEVICE_BUSY_MESSAGE),
            "the client reads the sentence, not a timeout: {answer}"
        );

        // The refusal is a call with its end, as every answer is: the console's timeline must show
        // this request was answered, and why.
        let lines = audit_lines(&config);
        let begin = lines
            .iter()
            .find(|line| line["event"] == "begin" && line["tool"] == "state.get")
            .unwrap_or_else(|| panic!("the busy frame has a begin line: {lines:?}"));
        assert_eq!(begin["decision"], "deny");
        let id = begin["id"].as_u64().expect("the call id");
        let end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == json!(id))
            .unwrap_or_else(|| panic!("the busy frame has its end line: {lines:?}"));
        assert_eq!(end["ok"], false);
        assert_eq!(end["error_kind"], "busy");

        // The normal path is untouched: once a permit is free the same frame runs and answers as
        // the transport always did.
        drop(held);
        send_frame(
            &mut console,
            json!({
                "id": 301,
                "mcp": state_call(2_001),
                "grant": grant_once(&["state.get"], "b901"),
            }),
        )
        .await;
        let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut console))
            .await
            .expect("a frame that gets a permit runs");
        assert_eq!(answer["id"], 301, "{answer}");
        assert_eq!(answer["result"]["id"], 2_001, "{answer}");
        serve.abort();
    }

    /// A subscription follows a live session: one audited read as the ack, then pushed frames
    /// until the console says stop.
    #[tokio::test]
    async fn a_subscription_pushes_a_live_session_and_stops_when_told() {
        let (server, _config, _dir) = fixture("console-subscribe-live");
        let mut console = FakeConsole::start().await;
        let registry = server.terminal_registry();
        let session = registry
            .create(
                console_holder(),
                None,
                crate::capabilities::terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a local shell");
        let session_id = session.as_str().to_owned();
        begin_session_txn(&server, &session);
        let _handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 31,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": session_id, "cursor": 0 } },
                }),
                "subscribe": { "session_id": session_id, "from": 0 },
                "grant": grant(&["terminal.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;
        let ack = next_frame(&mut connection.socket).await;
        assert_eq!(ack["id"], 31, "the ack echoes the subscribe id: {ack}");

        // Something for the follow loop to push: input goes to the registry directly, so this test
        // measures the push and not the write tool's authorization.
        registry
            .write(&session, b"echo subscribe-marker\n")
            .await
            .expect("the shell takes input");

        let mut pushed = String::new();
        for _ in 0..12 {
            let frame = next_frame(&mut connection.socket).await;
            if let Some(term) = frame.get("term") {
                assert_eq!(
                    term["sub"], 31,
                    "a pushed frame names its subscription: {frame}"
                );
                pushed.push_str(term["data"].as_str().unwrap_or_default());
                if pushed.contains("subscribe-marker") {
                    break;
                }
            }
        }
        assert!(
            pushed.contains("subscribe-marker"),
            "the pushed output: {pushed:?}"
        );

        send_frame(
            &mut connection.socket,
            json!({ "id": 33, "unsubscribe": { "sub": 31 } }),
        )
        .await;
        let mut stopped = false;
        for _ in 0..8 {
            let frame = next_frame(&mut connection.socket).await;
            if frame["id"] == 33 {
                assert_eq!(
                    frame["result"]["unsubscribed"],
                    json!(true),
                    "the live subscription was stopped: {frame}"
                );
                stopped = true;
                break;
            }
        }
        assert!(stopped, "the unsubscribe was answered");
        let _ = registry.close(&session).await;
    }

    /// A subscribe for a session that is not there is refused in the ack, and the follow loop says
    /// so once instead of pushing forever.
    #[tokio::test]
    async fn a_subscription_to_an_unknown_session_is_refused() {
        let (server, _config, _dir) = fixture("console-subscribe-unknown");
        // The gate would otherwise refuse the read for having no transaction, which is a different
        // refusal; a synthetic session-bound transaction lets the capability answer "unknown".
        server
            .txns()
            .begin(
                grant_holder(),
                "the session this test says does not exist",
                Some(summrise_core::SessionRef::new("session-999")),
                None,
                now_ms(),
            )
            .expect("a transaction on a synthetic session");
        let mut console = FakeConsole::start().await;
        let _handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;
        send_frame(
            &mut connection.socket,
            json!({
                "id": 41,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": "session-999", "cursor": 0 } },
                }),
                "subscribe": { "session_id": "session-999", "from": 0 },
                "grant": grant(&["terminal.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;
        let ack = next_frame(&mut connection.socket).await;
        assert_eq!(ack["id"], 41);
        let text = ack["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            text.contains("unknown") || text.contains("session"),
            "the refusal is the read's own sentence: {ack}"
        );
        let pushed = next_frame(&mut connection.socket).await;
        assert_eq!(pushed["term"]["sub"], 41);
        assert!(
            pushed["term"]["error"].is_string(),
            "the follow loop reports the end once: {pushed}"
        );
    }

    /// A channel whose console end is an in-memory pipe of `capacity` bytes.
    ///
    /// The pipe is the reader a test controls: once the test stops reading, the device's next write
    /// that does not fit blocks exactly as a console that stopped reading its socket does. A
    /// loopback socket is not usable for this — measured on 2026-11-06, the kernel accepted 57
    /// 32 KiB frames for an unread peer before the writer waited — so a queue bound would be
    /// invisible behind the kernel's own buffer.
    async fn piped_console(
        server: &DeviceServer,
        capacity: usize,
    ) -> (WebSocketStream<tokio::io::DuplexStream>, JoinHandle<bool>) {
        let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
        piped_console_with(server, capacity, in_flight).await
    }

    /// [`piped_console`] with the in-flight semaphore supplied, so a test can hold every permit.
    async fn piped_console_with(
        server: &DeviceServer,
        capacity: usize,
        in_flight: Arc<tokio::sync::Semaphore>,
    ) -> (WebSocketStream<tokio::io::DuplexStream>, JoinHandle<bool>) {
        let (device_side, test_side) = tokio::io::duplex(capacity);
        let endpoint = endpoint("ws://pipe");
        let key = signing().verifying_key();
        let server = server.clone();
        let handle = tokio::spawn(async move {
            let socket = WebSocketStream::from_raw_socket(device_side, Role::Server, None).await;
            let mut last_channel_activity = None;
            serve_with_in_flight(
                socket,
                &endpoint,
                &server,
                Some(&key),
                in_flight,
                &mut last_channel_activity,
            )
            .await
        });
        let console = WebSocketStream::from_raw_socket(test_side, Role::Client, None).await;
        (console, handle)
    }

    /// The next text frame as JSON, host reports included (unlike [`next_frame`], which skips
    /// them). The host tick is unsolicited, so a loop-level test must be able to read it directly.
    async fn next_wire_frame<S>(socket: &mut S) -> Value
    where
        S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
            + Unpin,
    {
        loop {
            match socket
                .next()
                .await
                .expect("the channel is open")
                .expect("a frame")
            {
                WsMessage::Text(text) => {
                    return serde_json::from_str(text.as_str()).expect("the frame is JSON");
                }
                WsMessage::Close(_) => panic!("the device closed the channel"),
                _ => {}
            }
        }
    }

    /// The spent-once contract at the loop level: the first host tick after a channel loss carries
    /// the measured `channel_gap_ms`, and a later tick on the same channel carries none. This pins
    /// the production `last_channel_activity.take()` at the successful send site (line 792); the
    /// L1 host.rs "once" test only spends its own local `claim`, so it stays green if that line is
    /// deleted. A virtual clock fires the 60 s host interval without a real minute of waiting.
    #[tokio::test]
    async fn the_spent_gap_is_not_replayed_on_a_later_host_tick() {
        let (server, _config, _dir) = fixture("console-channel-gap-spend-once");
        let (device_side, test_side) = tokio::io::duplex(64 * 1024);
        tokio::time::pause();

        // Simulate the state a reconnect starts from: the socket dropped 41 minutes ago, so the
        // loss instant production stamps at line 958 is this far in the past. The gap is derived
        // from `Instant::elapsed` at read time, never stored, so a past instant is the whole input.
        let lost_at = std::time::Instant::now() - Duration::from_secs(41 * 60);
        let mut last_channel_activity = Some(lost_at);

        let endpoint = endpoint("ws://pipe");
        let server = server.clone();
        let _serve = tokio::spawn(async move {
            let socket = WebSocketStream::from_raw_socket(device_side, Role::Server, None).await;
            serve_with_in_flight(
                socket,
                &endpoint,
                &server,
                None,
                Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES)),
                &mut last_channel_activity,
            )
            .await
        });
        let mut console = WebSocketStream::from_raw_socket(test_side, Role::Client, None).await;

        // First tick fires on the interval's first poll: the reconnect frame carries the gap.
        let first = next_wire_frame(&mut console).await;
        assert!(first.get("host").is_some(), "it is a host report: {first}");
        let gap = first
            .get("channel_gap_ms")
            .expect("the first tick after the loss carries a gap: {first}");
        assert!(
            gap.as_u64().unwrap_or(0) >= 2_460_000,
            "the gap is the 41-minute loss: {first}"
        );

        // Advance one full host period. A spent gap must not come back on this later tick.
        tokio::time::advance(Duration::from_secs(60)).await;
        let later = next_wire_frame(&mut console).await;
        assert!(
            later.get("host").is_some(),
            "the later tick is a host report: {later}"
        );
        assert!(
            later.get("channel_gap_ms").is_none(),
            "a spent gap is not replayed on a later host tick: {later}"
        );
    }

    /// The serve loop's stream seam, end to end.
    ///
    /// A stream opened by the production `console_entry::stream_open` over a real socket is fed by
    /// inbound `entry_stream` frames through `deliver_stream`: one delivery per frame, a frame
    /// carrying both members is still delivered once (the stream route answers first), a pure
    /// reply never reaches it, the terminal frame ends it, and a late frame for the same id is
    /// dropped without a panic.
    ///
    /// Ignored by default: `console_entry::LINK` is process-global and the serve loop installs it
    /// as its socket opens, so another console test opening a connection would replace this one's
    /// link mid-test. Run it alone:
    ///   cargo test -p summrise-device console::tests::a_stream_frame_over_the_serve_loop \
    ///       --offline -j 2 -- --ignored --test-threads=1
    #[tokio::test]
    #[ignore = "manual: process-global console_entry::LINK: run with --ignored --test-threads=1"]
    async fn a_stream_frame_over_the_serve_loop_reaches_its_source_once() {
        use crate::entry::stream::StreamSource;
        use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

        let (server, _config, _dir) = fixture("console-serve-loop-stream");
        let mut console = FakeConsole::start().await;
        let _handle = spawn_with_key(
            endpoint(&console.url),
            server,
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        // The serve loop installs the process link as its socket opens, and the connection is
        // handed to the test just before that task runs: retry the open until the link is there.
        // A refused open writes nothing, so a retry cannot leave a half-registered stream.
        let call = EntryCall::new(
            ENTRY_OP_STREAM_REQUEST,
            json!({
                "schema": "entry.request.v1",
                "method": "GET",
                "route": "events.stream",
                "path": "/events",
                "query": null,
                "headers": {},
                "body_b64": null,
                "assertion": "a".repeat(32),
                "entry_device": "0".repeat(64),
                "request_id": "1".repeat(32),
            }),
        );
        let mut source = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match crate::console_entry::stream_open(call.clone()).await {
                    Ok(source) => return source,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("the serve loop installs its entry link");

        // The open frame is written by the serve loop itself: read it off the socket for the id.
        let opened = next_frame(&mut connection.socket).await;
        assert_eq!(opened["entry"]["op"], ENTRY_OP_STREAM_REQUEST);
        let id = opened["id"]
            .as_u64()
            .expect("the open frame carries its id");

        // One chunk frame reaches the source as its decoded bytes.
        send_frame(
            &mut connection.socket,
            json!({
                "id": id,
                "entry_stream": { "v": 1, "kind": "chunk", "seq": 0, "body_b64": "aGk=" },
            }),
        )
        .await;
        let chunk = tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
            .await
            .expect("the chunk reaches its source")
            .expect("the stream is open")
            .expect("the chunk decodes");
        assert_eq!(&*chunk, &b"hi"[..]);

        // A frame carrying both members is delivered once: the stream route answers first, so the
        // reply half never runs, and the source sees exactly one more chunk.
        send_frame(
            &mut connection.socket,
            json!({
                "id": id,
                "entry_stream": { "v": 1, "kind": "chunk", "seq": 1, "body_b64": "aGk=" },
                "entry_reply": { "v": 1, "status": 200, "body": {} },
            }),
        )
        .await;
        let chunk = tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
            .await
            .expect("the double-member frame reaches its source once")
            .expect("the stream is open")
            .expect("the chunk decodes");
        assert_eq!(&*chunk, &b"hi"[..]);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), source.next_chunk())
                .await
                .is_err(),
            "the reply half is never delivered a second time"
        );

        // A pure reply is consumed by `deliver_reply` and never reaches the stream.
        send_frame(
            &mut connection.socket,
            json!({ "id": 9_999, "entry_reply": { "v": 1, "status": 200, "body": {} } }),
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(200), source.next_chunk())
                .await
                .is_err(),
            "a pure reply is not a stream frame"
        );

        // The terminal frame ends the source cleanly.
        send_frame(
            &mut connection.socket,
            json!({ "id": id, "entry_stream": { "v": 1, "kind": "end", "seq": 2 } }),
        )
        .await;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
                .await
                .expect("the end reaches its source"),
            None
        );

        // A late frame for the ended id finds no registration: it is dropped and the source stays
        // closed (never a delivered chunk) instead of panicking the serve loop.
        send_frame(
            &mut connection.socket,
            json!({
                "id": id,
                "entry_stream": { "v": 1, "kind": "chunk", "seq": 3, "body_b64": "aGk=" },
            }),
        )
        .await;
        assert!(
            matches!(
                tokio::time::timeout(Duration::from_secs(5), source.next_chunk()).await,
                Ok(Some(Err(())))
            ),
            "a late frame is dropped and the closed source reports the broken link"
        );
    }

    /// A grant the test signs for one frame, with a nonce of its own.
    ///
    /// The shared [`grant`] helper reuses one nonce, which the device's replay log reads as the
    /// same consent; a test that sends more than one granted frame needs a nonce per frame.
    fn grant_once(tools: &[&str], nonce: &str) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms: now_ms() as u64 + 60_000,
                allow_destructive: false,
                nonce: nonce.to_owned(),
                grant_epoch: 0,
            },
        )
    }

    /// A subscribe frame: a `terminal.read` from `from`, carried as a subscription.
    fn subscribe_frame(frame_id: u64, request_id: u64, session: &str, from: u64) -> Value {
        json!({
            "id": frame_id,
            "mcp": json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "tools/call",
                "params": { "name": "terminal.read", "arguments": { "id": session, "cursor": from } },
            }),
            "subscribe": { "session_id": session, "from": from },
            "grant": grant_once(&["terminal.read"], &format!("0{frame_id:02x}")),
        })
    }

    /// A lagging console cannot make a follow queue output ahead of another call's answer, and a
    /// follow it has left behind the ring is cut with the ring's own sentence.
    ///
    /// Measured on 9VH (0.3.282) after a >1 MiB pty flood: a quiet pty's `terminal.read` held the
    /// MCP call 45 s while `terminal.list` answered in 3 s. The read's own wait is bounded, so the
    /// answers were stuck in one outbound queue behind the flood's pushed frames. Here the pipe
    /// holds three chunks, so a fourth write waits exactly as a console that stopped reading does;
    /// the tool call is sent while it waits, and the ring then moves past the frame the writer is
    /// holding.
    #[tokio::test]
    async fn a_lagging_console_does_not_hold_another_calls_answer() {
        let (server, _config, _dir) = fixture("console-follow-lag");
        let registry = server.terminal_registry();
        let session = registry
            .create(
                console_holder(),
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a local shell");
        let session_id = session.as_str().to_owned();
        let (mut console, _serve) = piped_console(&server, 96 * 1024).await;

        send_frame(&mut console, subscribe_frame(51, 1, &session_id, 0)).await;
        let ack = next_frame(&mut console).await;
        assert_eq!(ack["id"], 51, "the subscribe is acked: {ack}");

        // One read's worth of flood: the follow hands it over a frame at a time, and the pipe
        // holds three 32 KiB frames before the writer has to wait.
        registry
            .push_output_for_test(&session, &vec![b'a'; 512 * 1024])
            .expect("the ring takes output");
        tokio::time::sleep(Duration::from_millis(150)).await;

        // A call whose answer must not queue behind the flood. It cannot even be read until the
        // writer takes the frame it is waiting on.
        send_frame(
            &mut console,
            json!({
                "id": 52,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "terminal.list", "arguments": {} },
                }),
                "grant": grant_once(&["terminal.list"], "a52"),
            }),
        )
        .await;

        // The ring moves past the frame the writer is holding: the console is out of the window
        // now, so no later frame can catch it up. The follow must say so and stop.
        registry
            .push_output_for_test(&session, &vec![b'b'; 1024 * 1024])
            .expect("the ring takes output");
        tokio::time::sleep(Duration::from_millis(700)).await;

        let mut seen = 0usize;
        let mut data_frames = 0usize;
        let mut answer_at = None;
        let mut cut_at = None;
        let mut cut = String::new();
        while seen < 24 && (answer_at.is_none() || cut_at.is_none()) {
            let Ok(frame) =
                tokio::time::timeout(Duration::from_secs(2), next_frame(&mut console)).await
            else {
                break;
            };
            seen += 1;
            if frame["id"] == 52 {
                answer_at = Some(seen);
            }
            if let Some(term) = frame.get("term") {
                if term["data"].as_str().is_some_and(|data| !data.is_empty()) {
                    data_frames += 1;
                }
                if let Some(sentence) = term["error"].as_str() {
                    cut = sentence.to_owned();
                    cut_at = Some(seen);
                }
            }
        }
        assert!(
            data_frames > 0,
            "the flood's frames were in front of the answer, not skipped: {seen} frames"
        );
        assert!(
            cut_at.is_some(),
            "the follow was cut once the ring passed its frame: {cut:?}"
        );
        assert!(
            cut.contains("older than the retained output"),
            "the cut is the ring's own sentence, the one the console's paged catch-up reads: {cut}"
        );
        assert!(
            answer_at.is_some(),
            "the tool answer arrived within the first {seen} frames"
        );
        assert!(
            answer_at.expect("the answer arrived") <= 8,
            "the answer queued behind the flood: frame {answer_at:?} of {seen}"
        );
        let _ = registry.close(&session).await;
    }

    /// A disconnect after one pushed chunk resumes the same session at the bytes actually received.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_follow_resumes_after_its_last_received_chunk_without_losing_output() {
        let (server, _config, _dir) = fixture("console-follow-reconnect-chunk");
        let registry = server.terminal_registry();
        let session = registry
            .create(
                console_holder(),
                None,
                terminal::CreateTarget::Pty {
                    shell: Some("/bin/cat"),
                },
                24,
                80,
            )
            .await
            .expect("a quiet local session");
        let session_id = session.as_str().to_owned();
        begin_session_txn(&server, &session);
        let (mut console, serve) = piped_console(&server, 1024 * 1024).await;
        send_frame(&mut console, subscribe_frame(71, 1, &session_id, 0)).await;
        let ack = next_frame(&mut console).await;
        assert_eq!(
            ack["id"], 71,
            "the follow is attached before output arrives"
        );

        // Exactly 96 KiB, with three-byte characters crossing the 32 KiB frame boundary.
        let payload = format!(
            "{}{}{}",
            "界".repeat(10_922),
            "語".repeat(10_922),
            "文".repeat(10_924)
        );
        registry
            .push_output_for_test(&session, payload.as_bytes())
            .expect("the ring takes the whole batch");
        let first = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
            .await
            .expect("the first chunk arrives");
        assert_eq!(first["term"]["sub"], 71);
        let received = first["term"]["data"]
            .as_str()
            .expect("the first chunk is text");
        assert_eq!(received.len(), 32_766, "the chunk ends on a UTF-8 boundary");
        let cursor = first["term"]["cursor"]
            .as_u64()
            .expect("the received frame names a resume cursor");
        let mut transcript = received.to_owned();
        drop(console);
        tokio::time::timeout(Duration::from_secs(5), serve)
            .await
            .expect("the dropped channel stops")
            .expect("the channel task exits");

        let (mut resumed, resumed_serve) = piped_console(&server, 1024 * 1024).await;
        send_frame(&mut resumed, subscribe_frame(72, 2, &session_id, cursor)).await;
        let replay = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut resumed))
            .await
            .expect("the same session answers the resumed follow");
        assert_eq!(replay["id"], 72);
        let answer = replay["result"]["result"]["content"][0]["text"]
            .as_str()
            .expect("the resumed follow carries its read answer");
        let answer: Value = serde_json::from_str(answer).expect("a read answer");
        let remaining = answer["data"]
            .as_str()
            .expect("the retained output is text");
        let remaining_len = remaining.len();
        transcript.push_str(remaining);
        drop(resumed);
        tokio::time::timeout(Duration::from_secs(5), resumed_serve)
            .await
            .expect("the resumed channel stops")
            .expect("the resumed task exits");
        registry.close(&session).await.expect("the session closes");

        assert_eq!(remaining_len, 65_538, "all undelivered bytes are replayed");
        assert_eq!(transcript.len(), 98_304, "the whole batch arrives once");
        assert_eq!(
            transcript, payload,
            "recovery neither drops nor duplicates output"
        );
        assert_eq!(
            cursor, 32_766,
            "the cursor counts received bytes, not characters"
        );
    }

    /// A console that keeps up keeps the follow's frames, their order and their size.
    #[tokio::test]
    async fn a_console_that_keeps_up_keeps_the_follows_frames_and_order() {
        let (server, _config, _dir) = fixture("console-follow-order");
        let registry = server.terminal_registry();
        let session = registry
            .create(
                console_holder(),
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a local shell");
        let session_id = session.as_str().to_owned();
        begin_session_txn(&server, &session);
        let (mut console, _serve) = piped_console(&server, 1024 * 1024).await;

        send_frame(&mut console, subscribe_frame(61, 1, &session_id, 0)).await;
        let ack = next_frame(&mut console).await;
        assert_eq!(ack["id"], 61, "the subscribe is acked: {ack}");

        // 96 KiB in one append is three full chunks: the framing the console already knows.
        let payload: String = (0..96 * 1024)
            .map(|index| (b'a' + (index % 26) as u8) as char)
            .collect();
        registry
            .push_output_for_test(&session, payload.as_bytes())
            .expect("the ring takes output");

        let mut text = String::new();
        let mut sizes = Vec::new();
        let mut cursors = Vec::new();
        while text.len() < payload.len() {
            let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
                .await
                .expect("the follow pushes the output");
            let term = frame
                .get("term")
                .unwrap_or_else(|| panic!("a pushed frame: {frame}"));
            assert_eq!(
                term["sub"], 61,
                "a pushed frame names its subscription: {frame}"
            );
            assert!(
                term.get("error").is_none(),
                "the follow stays live: {frame}"
            );
            let data = term["data"].as_str().expect("a pushed chunk is text");
            assert!(
                data.len() <= FOLLOW_CHUNK,
                "a frame carries at most one chunk: {}",
                data.len()
            );
            text.push_str(data);
            sizes.push(data.len());
            cursors.push(term["cursor"].as_u64().expect("the frame names its cursor"));
        }
        assert_eq!(text, payload, "every byte arrives, in order");
        assert_eq!(
            sizes,
            vec![FOLLOW_CHUNK, FOLLOW_CHUNK, FOLLOW_CHUNK],
            "the chunks are the ones the console already reads"
        );
        assert!(
            cursors.windows(2).all(|pair| pair[0] <= pair[1]),
            "the cursor never goes backwards: {cursors:?}"
        );

        // And the follow is still live: the next output is pushed, not polled.
        //
        // **THE FRAME IS CHECKED BY CURSOR, NOT BY CONTENT.** A `pty` session prints its shell's
        // prompt on its own schedule, and this test read the prompt as the next chunk —
        // `left: String("zss@zss:~$ "), right: "after\n"` — because the prompt landed between the
        // subscribe ack and this append. That is the MACHINE under test, not the follow. What the
        // follow promises is the next chunk AFTER the last cursor it pushed, and the chunk's text is
        // whatever the session produced next.
        let last = *cursors.last().expect("at least one pushed frame");
        registry
            .push_output_for_test(&session, b"after\n")
            .expect("the ring takes output");
        let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
            .await
            .expect("the follow is still live");
        let cursor = frame["term"]["cursor"]
            .as_u64()
            .unwrap_or_else(|| panic!("a pushed frame names its cursor: {frame}"));
        assert!(
            cursor > last,
            "the follow pushed the chunk after {last}, not one before it: {frame}"
        );
        let data = frame["term"]["data"]
            .as_str()
            .expect("a pushed chunk is text");
        assert!(
            data == "after\n" || !data.is_empty(),
            "the chunk after the last cursor is the session's next output, not empty: {frame}"
        );
        if data != "after\n" {
            // The prompt arrived first. The FOLLOW is still what is being asserted: consume up to a
            // few more frames and require `after\n` among them, in order.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let frame = tokio::time::timeout_at(deadline, next_frame(&mut console))
                    .await
                    .expect("the follow is still live")
                    .clone();
                if frame["term"]["data"] == "after\n" {
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the appended bytes never arrived: the frames stopped at {frame}"
                );
            }
        }
        let _ = registry.close(&session).await;
    }

    /// The ring's own refusal from a lag cut names a cursor the console can page to and resume
    /// from: the subscription after the cut follows the session again.
    #[tokio::test]
    async fn the_cursor_from_a_lag_cut_resumes_the_subscription() {
        let (server, _config, _dir) = fixture("console-follow-resume");
        let registry = server.terminal_registry();
        let session = registry
            .create(
                console_holder(),
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a local shell");
        let session_id = session.as_str().to_owned();
        begin_session_txn(&server, &session);
        let (mut console, _serve) = piped_console(&server, 96 * 1024).await;

        send_frame(&mut console, subscribe_frame(71, 1, &session_id, 0)).await;
        let ack = next_frame(&mut console).await;
        assert_eq!(ack["id"], 71, "the subscribe is acked: {ack}");

        registry
            .push_output_for_test(&session, &vec![b'a'; 512 * 1024])
            .expect("the ring takes output");
        tokio::time::sleep(Duration::from_millis(150)).await;
        registry
            .push_output_for_test(&session, &vec![b'b'; 1024 * 1024])
            .expect("the ring takes output");
        tokio::time::sleep(Duration::from_millis(700)).await;

        // Drain until the follow is cut; the sentence names the oldest byte still retained.
        let mut earliest = None;
        let mut data_frames = 0usize;
        while earliest.is_none() {
            let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
                .await
                .expect("the follow is cut");
            if let Some(term) = frame.get("term") {
                if term["data"].as_str().is_some_and(|data| !data.is_empty()) {
                    data_frames += 1;
                }
                earliest = term
                    .get("error")
                    .and_then(Value::as_str)
                    .and_then(|sentence| sentence.split("which starts at ").nth(1))
                    .and_then(|number| number.parse::<u64>().ok());
            }
        }
        assert!(
            data_frames > 0,
            "the flood reached the pipe before the ring passed it"
        );
        let earliest = earliest.expect("the cut names where the retained output starts");

        // What the console's paged catch-up does: page the ring to its end, then subscribe there.
        // The pty is live and may still write (a prompt), so the cut's cursor can age between the
        // sentence and this read; the catch-up follows the ring's current earliest then, exactly as
        // the console's own paging does, rather than asserting a moment the pty does not hold still.
        let mut page_cursor = earliest;
        let end = loop {
            match registry.read(&session, page_cursor) {
                Ok(page) => break page.cursor,
                Err(terminal::PtyError::CursorTooOld { earliest, .. }) => page_cursor = earliest,
                Err(error) => panic!("the ring cannot be paged to its end: {error}"),
            }
        };
        send_frame(&mut console, subscribe_frame(72, 2, &session_id, end)).await;
        let resumed = next_frame(&mut console).await;
        assert_eq!(resumed["id"], 72, "the resubscribe is acked: {resumed}");
        assert!(
            resumed.get("error").is_none(),
            "the cursor is served: {resumed}"
        );
        let text = resumed["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        let answer: Value = serde_json::from_str(text).expect("the ack is the read's own JSON");
        assert_eq!(
            answer["cursor"],
            json!(end),
            "the ack resumes at the cursor it asked from: {answer}"
        );

        registry
            .push_output_for_test(&session, b"resumed-after-cut\n")
            .expect("the ring takes output");
        let mut pushed = String::new();
        while !pushed.contains("resumed-after-cut") {
            let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
                .await
                .expect("the resumed follow pushes");
            if let Some(term) = frame.get("term") {
                pushed.push_str(term["data"].as_str().unwrap_or_default());
            }
        }
        assert!(
            pushed.contains("resumed-after-cut"),
            "the subscription follows again: {pushed:?}"
        );
        let _ = registry.close(&session).await;
    }

    #[test]
    fn utf8_chunks_never_cut_a_character_in_half() {
        // "héllo" as bytes: the é is two bytes; a cut at 2 would split it.
        let text = "héllo";
        let chunks = utf8_chunks(text.as_bytes(), 2);
        let rebuilt: Vec<u8> = chunks
            .iter()
            .flat_map(|chunk| chunk.iter().copied())
            .collect();
        assert_eq!(rebuilt, text.as_bytes(), "every byte survives");
        for chunk in &chunks {
            assert!(
                std::str::from_utf8(chunk).is_ok(),
                "a chunk is valid UTF-8 on its own: {chunk:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_granted_files_read_is_executed_over_the_channel() {
        let (server, config, _dir) = fixture("console-read");
        let txn = begin_frame_session(&server).await;
        fs::write(
            config.files_root.join("notes.txt"),
            "hello over the channel",
        )
        .expect("the fixture file is written");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );

        let mut connection = console.next().await;
        assert_eq!(
            connection.uri,
            format!("/devices/{}/channel", device_id()),
            "the device dials the channel its registration names"
        );
        assert_eq!(
            connection.authorization,
            Some(format!("Bearer {}", token())),
            "the registration token is the only credential on the channel"
        );

        send_frame(
            &mut connection.socket,
            json!({
                "id": 7,
                "mcp": with_txn(read_call(99, "notes.txt"), &txn),
                "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 7, "the frame id is echoed: {reply}");
        assert_eq!(reply["result"]["id"], 99);
        assert_eq!(
            reply["result"]["result"]["content"][0]["text"], "hello over the channel",
            "{reply}"
        );
        let lines = audit_lines(&config);
        assert_eq!(lines[0]["decision"], "allow");
        handle.abort();
    }

    /// **THE ANSWER FRAME NAMES THE MACHINE'S POSITION (round 9).** The console's audit line is
    /// written from this frame, so it carries the outcome half's journal `seq` — beside the JSON-RPC
    /// body, never inside it: an MCP client's tool result must not grow a Summrise field.
    #[tokio::test]
    async fn an_answer_frame_names_the_outcome_half_s_sequence() {
        let (server, config, _dir) = fixture("console-journal-seq");
        let txn = begin_frame_session(&server).await;
        fs::write(config.files_root.join("notes.txt"), "read by position")
            .expect("the fixture file is written");
        let bus = Arc::new(
            summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"),
        );
        let server = server.with_bus(Some(Arc::clone(&bus)));
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server,
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;
        let trace = "console-round9-frame-1";
        send_frame(
            &mut connection.socket,
            json!({
                "id": 11,
                "mcp": with_txn(read_call(110, "notes.txt"), &txn),
                "trace": trace,
                "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;
        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 11, "the frame id is echoed: {reply}");
        assert_eq!(
            reply["result"]["result"]["content"][0]["text"], "read by position",
            "{reply}"
        );
        assert!(
            reply["result"].get("journal_seq").is_none(),
            "the JSON-RPC body carries no Summrise field: {reply}"
        );
        let seq = reply["journal_seq"]
            .as_u64()
            .unwrap_or_else(|| panic!("the frame names the machine's sequence: {reply}"));

        let mut subscription = bus.subscribe(1).expect("the journal replays");
        let mut finished = None;
        while let Some(event) = subscription.try_next() {
            let call = event
                .trace
                .as_ref()
                .and_then(|trace| trace.get("call"))
                .and_then(Value::as_str);
            if event.kind == "call.finished" && call == Some(trace) {
                finished = Some(event.seq);
            }
        }
        assert_eq!(
            Some(seq),
            finished,
            "the frame's seq is the outcome half's own, not the started half's"
        );

        // A refused call reaches its outcome half too: the journal writes `call.denied`, and the
        // frame names that half's sequence. A fresh nonce keeps the replay check out of the way.
        let denial = signed_by(
            &signing(),
            Grant {
                device_id: device_id(),
                tools: vec!["no.such.tool".to_owned()],
                expires_at_ms: now_ms() as u64 + 60_000,
                allow_destructive: false,
                nonce: "6b6b".repeat(8),
                grant_epoch: 0,
            },
        );
        let denied_trace = "console-round9-frame-2";
        send_frame(
            &mut connection.socket,
            json!({
                "id": 12,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 112,
                    "method": "tools/call",
                    "params": { "name": "no.such.tool", "arguments": {} },
                }),
                "trace": denied_trace,
                "grant": denial,
            }),
        )
        .await;
        let refused = next_frame(&mut connection.socket).await;
        assert!(
            refused["error"].is_object(),
            "an unknown tool is refused: {refused}"
        );
        assert!(
            refused["journal_seq"].as_u64().is_some(),
            "a refusal that reached its outcome half names its sequence: {refused}"
        );
        let mut subscription = bus.subscribe(1).expect("the journal replays");
        let mut denied = None;
        while let Some(event) = subscription.try_next() {
            let call = event
                .trace
                .as_ref()
                .and_then(|trace| trace.get("call"))
                .and_then(Value::as_str);
            if event.kind == "call.denied" && call == Some(denied_trace) {
                denied = Some(event.seq);
            }
        }
        assert_eq!(
            refused["journal_seq"].as_u64(),
            denied,
            "the refused frame names the denied half's own seq: {refused}"
        );
        handle.abort();
    }

    /// A captured frame is one consent: the same signed grant sent twice runs once, and the second
    /// arrival is refused by name. Without the nonce this is the call that ran twice.
    #[tokio::test]
    async fn the_same_signed_frame_twice_runs_once() {
        let (server, config, _dir) = fixture("console-replay");
        let txn = begin_frame_session(&server).await;
        fs::write(config.files_root.join("notes.txt"), "read once")
            .expect("the fixture file is written");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;
        let frame = json!({
            "id": 31,
            "mcp": with_txn(read_call(130, "notes.txt"), &txn),
            "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
        });

        send_frame(&mut connection.socket, frame.clone()).await;
        let first = next_frame(&mut connection.socket).await;
        assert_eq!(first["result"]["id"], 130, "{first}");

        send_frame(&mut connection.socket, frame).await;
        let second = next_frame(&mut connection.socket).await;
        assert_eq!(
            second["error"]["error"]["code"], -32001,
            "the replayed frame is refused: {second}"
        );
        assert!(
            second["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("already been used")),
            "{second}"
        );

        let lines = audit_lines(&config);
        assert_eq!(lines.len(), 4, "two calls, two lines each: {lines:?}");
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[1]["ok"], true);
        assert_eq!(lines[2]["decision"], "deny");
        assert_eq!(lines[3]["error_kind"], "replay");
        handle.abort();
    }

    #[tokio::test]
    async fn a_console_call_is_audited_as_the_console_transport() {
        let (server, config, _dir) = fixture("console-audit-transport");
        fs::write(config.files_root.join("notes.txt"), "over the channel")
            .expect("the fixture file is written");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 21,
                "mcp": read_call(120, "notes.txt"),
                "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["result"]["id"], 120, "{reply}");
        let lines = audit_lines(&config);
        assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
        for line in &lines {
            assert_eq!(
                line["transport"], "console",
                "a console call is not a loopback one and the log must say so: {lines:?}"
            );
            assert!(
                line.get("peer").is_none(),
                "the console WebSocket authenticates the console, not a mesh peer: {lines:?}"
            );
        }
        handle.abort();
    }

    #[tokio::test]
    async fn a_granted_state_get_is_the_console_device_page() {
        let (server, config, _dir) = fixture("console-state-get");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 9,
                "mcp": state_call(101),
                "grant": grant(&["state.get"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 9, "the frame id is echoed: {reply}");
        assert_eq!(reply["result"]["id"], 101);
        assert!(
            reply["result"]["result"]["isError"] != true,
            "the granted read succeeds: {reply}"
        );
        let document: Value = serde_json::from_str(
            reply["result"]["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("state.get returns text: {reply}")),
        )
        .expect("state.get returns one JSON document");
        assert_eq!(
            document["state"]["install"]["dir"],
            config.install.display().to_string(),
            "the console reads the same document /api/state would answer: {document}"
        );
        assert_eq!(document["health"]["status"], "ok", "{document}");
        assert_eq!(
            document["health"]["poisoned"], false,
            "a readable document is not poisoned: {document}"
        );
        let lines = audit_lines(&config);
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[0]["tool"], "state.get");
        handle.abort();
    }

    #[tokio::test]
    async fn an_ungranted_state_get_is_refused_before_it_runs() {
        let (server, config, _dir) = fixture("console-state-get-outside");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 10,
                "mcp": state_call(102),
                "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 10);
        assert_eq!(
            reply["error"]["error"]["code"], -32001,
            "a tool outside the grant is refused: {reply}"
        );
        let lines = audit_lines(&config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["tool"], "state.get");
        handle.abort();
    }

    #[tokio::test]
    async fn a_tool_outside_the_grant_is_refused_before_it_runs_and_audited_deny() {
        let (server, config, _dir) = fixture("console-outside");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 8,
                "mcp": write_call(100, "denied.txt"),
                "grant": grant(&["files.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 8);
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            !config.files_root.join("denied.txt").exists(),
            "a tool outside the grant must not reach the capability"
        );
        let lines = audit_lines(&config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["tool"], "files.write");
        assert_eq!(lines[1]["ok"], false);
        handle.abort();
    }

    #[tokio::test]
    async fn a_grant_that_consents_to_destruction_runs_files_write() {
        let (server, config, _dir) = fixture("console-destructive-allowed");
        let txn = begin_frame_session(&server).await;
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 12,
                "mcp": with_txn(
                    write_call_with(104, "consented.txt", "written with consent"),
                    &txn,
                ),
                "grant": grant_allowing(
                    &["files.write"],
                    now_ms() as u64 + 60_000,
                    true,
                ),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 12);
        assert_eq!(reply["result"]["id"], 104, "{reply}");
        assert_eq!(
            fs::read_to_string(config.files_root.join("consented.txt"))
                .expect("a consented destructive call writes"),
            "written with consent"
        );
        assert_eq!(audit_lines(&config)[0]["decision"], "allow");
        handle.abort();
    }

    #[tokio::test]
    async fn a_grant_without_destructive_consent_says_how_to_mint_one() {
        let (server, config, _dir) = fixture("console-destructive-refused");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 13,
                "mcp": write_call(105, "unconsented.txt"),
                "grant": grant_allowing(
                    &["files.write"],
                    now_ms() as u64 + 60_000,
                    false,
                ),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 13);
        assert_eq!(
            reply["error"]["error"]["code"], -32002,
            "an unconsented destructive call asks, it is not a grant-scope denial: {reply}"
        );
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("allow_destructive")),
            "the refusal names the fix: {reply}"
        );
        assert!(
            !config.files_root.join("unconsented.txt").exists(),
            "a destructive call without consent must not touch the filesystem"
        );
        let lines = audit_lines(&config);
        assert_eq!(lines[0]["decision"], "ask");
        assert_eq!(lines[1]["error_kind"], "approval_required");
        handle.abort();
    }

    #[tokio::test]
    async fn a_destructive_flag_tampered_after_signing_is_refused() {
        let (server, config, _dir) = fixture("console-destructive-tampered");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        let mut envelope = grant_allowing(&["files.write"], now_ms() as u64 + 60_000, true);
        envelope.grant.allow_destructive = false;
        send_frame(
            &mut connection.socket,
            json!({
                "id": 14,
                "mcp": write_call(106, "tampered.txt"),
                "grant": envelope,
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 14);
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("signature")),
            "{reply}"
        );
        assert!(
            !config.files_root.join("tampered.txt").exists(),
            "a grant whose flag was altered is not a grant"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn an_expired_grant_is_refused() {
        let (server, config, _dir) = fixture("console-expired");
        fs::write(config.files_root.join("notes.txt"), "too late").expect("the fixture is written");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        send_frame(
            &mut connection.socket,
            json!({
                "id": 9,
                "mcp": read_call(101, "notes.txt"),
                "grant": grant(&["files.read"], now_ms() as u64 - 10 * 60 * 1_000),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 9);
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("expired")),
            "{reply}"
        );
        assert_eq!(audit_lines(&config)[0]["decision"], "deny");
        handle.abort();
    }

    /// C4-5: on one channel a control fact is applied before a later call frame is even
    /// dispatched, so a call can never be admitted against the pin the fact just moved.
    ///
    /// The std pin lock is held across awaits on purpose: it serialises the tests that touch the
    /// process-global pin, and this test's runtime is current-thread, so no other task on this
    /// thread can deadlock on it.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_control_fact_is_applied_before_a_later_call_frame() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let (server, config, _dir) = fixture("console-control-order");
        fs::write(config.files_root.join("notes.txt"), "ordered").expect("the fixture is written");
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        let signer = signing();
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signer.verifying_key()),
        );
        let mut connection = console.next().await;

        // The first outbound frame on join is the device's status advert, which offers control.
        let advert = next_wire_frame(&mut connection.socket).await;
        assert_eq!(advert["features"]["control_state"], 1, "{advert}");

        // The fact raises the pin from 3 to 5; the call that follows names epoch 4. In order the
        // call is stale; raced against the fact it would be admitted against the old floor.
        send_frame(
            &mut connection.socket,
            serde_json::to_value(control_frame(5, &signer)).expect("the control frame is JSON"),
        )
        .await;
        send_frame(
            &mut connection.socket,
            json!({
                "id": 9,
                "mcp": read_call(101, "notes.txt"),
                "grant": grant_at_epoch(&["files.read"], now_ms() as u64 + 60_000, 4),
            }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 9, "{reply}");
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("epoch")),
            "the call is refused as stale after the fact raised the pin: {reply}"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn a_grant_for_another_device_is_refused() {
        let (server, config, _dir) = fixture("console-device-mismatch");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        let mut wrong = grant(&["files.read"], now_ms() as u64 + 60_000);
        wrong.grant.device_id = "cd".repeat(32);
        let wrong = signed_by(&signing(), wrong.grant);
        send_frame(
            &mut connection.socket,
            json!({ "id": 10, "mcp": read_call(102, "notes.txt"), "grant": wrong }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 10);
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("different device")),
            "{reply}"
        );
        assert_eq!(audit_lines(&config)[0]["decision"], "deny");
        handle.abort();
    }

    #[tokio::test]
    async fn a_grant_signed_by_another_key_is_refused() {
        let (server, config, _dir) = fixture("console-bad-signature");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );
        let mut connection = console.next().await;

        let other = SigningKey::from_bytes(&[0x77; 32]);
        let bad = signed_by(
            &other,
            Grant {
                device_id: device_id(),
                tools: vec!["files.read".to_owned()],
                expires_at_ms: now_ms() as u64 + 60_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        );
        send_frame(
            &mut connection.socket,
            json!({ "id": 11, "mcp": read_call(103, "notes.txt"), "grant": bad }),
        )
        .await;

        let reply = next_frame(&mut connection.socket).await;
        assert_eq!(reply["id"], 11);
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("signature")),
            "{reply}"
        );
        assert_eq!(audit_lines(&config)[0]["decision"], "deny");
        handle.abort();
    }

    #[tokio::test]
    async fn the_client_reconnects_after_a_dropped_socket() {
        let (server, _config, _dir) = fixture("console-reconnect");
        let mut console = FakeConsole::start().await;
        let handle = spawn_with_key(
            endpoint(&console.url),
            server.clone(),
            Some(signing().verifying_key()),
        );

        let first = console.next().await;
        assert_eq!(
            first.uri,
            format!("/devices/{}/channel", device_id()),
            "the first connection is the channel"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(200), console.next())
                .await
                .is_err(),
            "the link keeps one connection at a time"
        );

        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(3), console.next())
            .await
            .expect("the device reconnects within the backoff");
        let path = second.uri.split('?').next().unwrap_or_default();
        assert_eq!(
            path,
            format!("/devices/{}/channel", device_id()),
            "the reconnect dials the same channel"
        );
        // And it carries the story of the drop: the console can only learn why a channel died from the
        // attempt that comes after it.
        assert!(
            second.uri.contains("a=1") && second.uri.contains("e="),
            "the reconnect says how the last attempt ended: {}",
            second.uri
        );
        handle.abort();
    }

    // ---- P3-2: the channel-open read verifies and pins a stored credential ----

    /// Write a token file whose `enrollment` member is a signed v1 credential.
    fn write_credential_file(dir: &TempDir, channel_id: &str, envelope: EnrollmentEnvelope) {
        let token_file = dir.join("console-token.json");
        fs::write(
            &token_file,
            json!({
                "id": channel_id,
                "token": token(),
                "enrollment": envelope,
            })
            .to_string(),
        )
        .expect("the credential file is written");
        #[cfg(windows)]
        summrise_winsec::protect_file(&token_file)
            .expect("the fixture token file is protected the way enrollment writes it");
    }

    /// Build a credential naming `node`/`peer_key`, signed by the console key `key`.
    fn signed_credential(
        key: &SigningKey,
        workspace: &str,
        node: &str,
        peer_key: &str,
    ) -> EnrollmentEnvelope {
        let body =
            EnrollmentV1::new(workspace, node, peer_key, 2, 1_700_000_000_000).expect("a v1 body");
        let signature = summrise_mesh::keys::hex_encode(
            &key.sign(body.canonical_message().as_bytes()).to_bytes(),
        );
        EnrollmentEnvelope {
            enrollment: body,
            signature,
        }
    }

    #[test]
    fn node_mode_refuses_a_workspace_credential_that_does_not_match_its_identity() {
        let _env = node_env(Some("1"));
        let key = SigningKey::from_bytes(&[0x57; 32]);
        let (dir, config, node_id) = node_link("p3-2-credential-mismatch", true);
        let node_id = node_id.expect("the fixture minted an identity");
        let other = "cd".repeat(32);
        write_credential_file(
            &dir,
            &node_id,
            signed_credential(&key, &"ab".repeat(16), &other, &other),
        );
        let token_file = config
            .console_token_file
            .clone()
            .expect("the fixture configured a token file");

        let error = ConsoleEndpoint::from_config_with_key(&config, Some(key.verifying_key()))
            .expect_err("a credential for another node is refused");
        assert!(
            matches!(error, ConsoleError::CredentialMismatch { .. }),
            "the refusal is typed: {error}"
        );
        let message = error.to_string();
        assert!(
            message.contains(&other) && message.contains(&node_id),
            "the refusal names both ids: {message}"
        );
        assert!(
            message.contains(&token_file.display().to_string()),
            "the refusal names the file: {message}"
        );
        assert!(
            !message.contains(&token()) && !message.contains("ab".repeat(16).as_str()),
            "the refusal carries neither the token nor the workspace: {message}"
        );
        assert!(
            !config.data.join("events.jsonl").exists(),
            "a startup refusal writes no audit row"
        );
    }

    #[test]
    fn a_token_file_without_a_credential_loads_as_legacy() {
        // The legacy file stays the primary shape in both flag states: no credential means no pin,
        // and the channel opens exactly as it did before this slice.
        for value in [None, Some("1")] {
            let _env = node_env(value);
            let (_dir, config, node_id) = node_link("p3-2-credential-legacy", true);
            let _ = node_id.expect("the fixture minted an identity");
            let endpoint = ConsoleEndpoint::from_config_with_key(&config, None)
                .expect("a token file with no credential still loads")
                .expect("the console link is configured");
            assert!(
                endpoint.pin().is_none(),
                "a legacy file pins no workspace or epoch"
            );
        }
    }

    // The process-wide pin is shared with the assertion tests in `remote`, so both modules take
    // the one lock `node` declares rather than each keeping its own.
    use crate::node::EPOCH_TEST_LOCK;

    fn control_frame(epoch: u64, signer: &SigningKey) -> RemoteFrame {
        control_frame_for(&"ab".repeat(16), epoch, signer)
    }

    fn control_frame_for(workspace: &str, epoch: u64, signer: &SigningKey) -> RemoteFrame {
        let mut body = ControlStateV1::new(workspace, epoch, 1_000, &"00".repeat(64))
            .expect("a valid control state");
        let signature = signer.sign(body.canonical_message().as_bytes());
        body.signature = hex(&signature.to_bytes());
        RemoteFrame {
            id: 0,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: Some(body),
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    #[test]
    fn a_signed_control_state_raises_the_pin() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 0));
        assert!(handle_test_control(
            &control_frame(3, &signer),
            Some(&signer.verifying_key())
        ));
        let pin = node::current_pin().expect("pinned");
        assert_eq!(pin.grant_epoch(), 3);
        assert!(
            pin.is_confirmed(),
            "the signed fact confirms what it raises"
        );
    }

    #[test]
    fn a_replayed_lower_epoch_never_lowers_the_pin() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        assert!(handle_test_control(
            &control_frame(2, &signer),
            Some(&signer.verifying_key())
        ));
        let pin = node::current_pin().expect("pinned");
        assert_eq!(pin.grant_epoch(), 3);
        assert_eq!(pin.confirmed_at_ms(), None, "a replay confirms nothing");
    }

    #[test]
    fn a_control_frame_confirms_the_pin_and_the_credential_is_admitted() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        assert_eq!(
            node::admit_epoch(3, node::current_pin().as_ref(), true),
            Err(node::EpochRefusal::Unconfirmed),
            "the enrollment pin is a floor: an equal epoch is refused"
        );
        assert!(handle_test_control(
            &control_frame(3, &signer),
            Some(&signer.verifying_key())
        ));
        assert_eq!(
            node::admit_epoch(3, node::current_pin().as_ref(), true),
            Ok(()),
            "the control fact confirmed the pin"
        );
    }

    #[test]
    fn a_restart_forgets_the_confirmation_and_requires_a_new_fact() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        assert!(handle_test_control(
            &control_frame(3, &signer),
            Some(&signer.verifying_key())
        ));
        assert!(node::current_pin().expect("confirmed").is_confirmed());

        // A restart re-seeds the in-memory pin from the enrollment credential, which is a floor.
        node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        let pin = node::current_pin().expect("re-seeded");
        assert!(!pin.is_confirmed(), "a restart forgets the confirmation");
        assert_eq!(
            node::admit_epoch(3, Some(&pin), true),
            Err(node::EpochRefusal::Unconfirmed)
        );
        assert!(handle_test_control(
            &control_frame(3, &signer),
            Some(&signer.verifying_key())
        ));
        assert!(node::current_pin().expect("re-confirmed").is_confirmed());
    }

    #[test]
    fn a_bad_signature_control_frame_changes_nothing() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
        let signer = signing();
        let other = SigningKey::from_bytes(&[0x77; 32]);
        let before = node::current_pin();
        assert!(handle_test_control(
            &control_frame(99, &other),
            Some(&signer.verifying_key())
        ));
        assert_eq!(node::current_pin(), before);
    }

    #[test]
    fn a_control_frame_is_not_a_call() {
        let frame = control_frame(3, &signing());
        assert!(frame.mcp.is_none());
        // `handle_control` takes no server, audit or journal: it cannot write a row.
        assert!(handle_test_control(&frame, None));
    }

    // ---- C1-5: epoch and revocation ----

    const EPOCH_NOW: u64 = 1_700_000_000_000;

    fn principal_call_frame(credential: summrise_protocol::PrincipalCredential) -> RemoteFrame {
        RemoteFrame {
            id: 7,
            mcp: Some(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "state.get", "arguments": {} },
            })),
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: Some(credential),
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// The control fact is applied before the next call is admitted, so a call that follows it
    /// is decided against the raised epoch.
    #[test]
    fn a_control_state_frame_raises_before_the_next_call() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));

        assert!(handle_test_control(
            &control_frame_for(&"07".repeat(16), 6, &signer),
            Some(&signer.verifying_key())
        ));
        assert_eq!(node::current_pin().expect("pinned").grant_epoch(), 6);

        let target = format!("mcp:{}", "ab".repeat(32));
        let pin = node::current_pin().expect("pinned");
        let replay = crate::principal::ReplayLog::new();
        let door = crate::remote::tests::principal_door(&target, &pin, &replay);
        let frame = principal_call_frame(crate::remote::tests::signed_principal_with_epoch(
            &target,
            summrise_protocol::Role::Operator,
            None,
            EPOCH_NOW,
            5,
            EPOCH_NOW + 60_000,
        ));
        assert_eq!(
            crate::remote::admit_with_principal(
                &frame,
                &"ab".repeat(32),
                Some(&signer.verifying_key()),
                EPOCH_NOW as i64,
                crate::remote::Transport::Console,
                &crate::remote::NonceLog::new(),
                Some(&door),
            ),
            Err(crate::remote::GrantRefusal::PrincipalDenied("stale_epoch")),
            "the call after the control fact sees epoch 6, not 5"
        );
    }

    /// A frame that mixes control with a call is malformed and has no effect at all.
    #[test]
    fn a_control_frame_mixed_with_a_principal_is_not_applied() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 1));
        let target = format!("mcp:{}", "ab".repeat(32));
        let mut frame = control_frame_for(&"07".repeat(16), 9, &signer);
        frame.principal = Some(crate::remote::tests::signed_principal(
            &target,
            summrise_protocol::Role::Operator,
            None,
        ));

        assert!(
            handle_test_control(&frame, Some(&signer.verifying_key())),
            "a mixed frame is dropped, never treated as a call"
        );
        assert_eq!(
            node::current_pin().expect("pinned").grant_epoch(),
            1,
            "a malformed mixed frame does not move the pin"
        );
    }

    // ---- C2-5: peer revocation, the console's signed snapshot ----

    /// A signed revocation frame, built exactly as the console writes it.
    fn revocation_frame(
        workspace: &str,
        epoch: u64,
        peers: &[&str],
        signer: &SigningKey,
    ) -> RemoteFrame {
        let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
        let mut body = PeerRevocationsV1::new(workspace, epoch, 1_000, peers, &"00".repeat(64))
            .expect("a valid revocation body");
        body.signature = hex(&signer.sign(body.canonical_message().as_bytes()).to_bytes());
        RemoteFrame {
            id: 0,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: Some(body),
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    #[test]
    fn a_revocation_frame_pins_and_is_not_a_call() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
        let dir = TempDir::new("revocations-pin");
        let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
        let frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
        assert!(frame.mcp.is_none(), "a control frame carries no call");
        assert!(handle_control(&frame, Some(&signer.verifying_key()), &pin));
        assert_eq!(pin.epoch(), Some(2));
        assert!(pin.is_revoked(&"11".repeat(32)));
    }

    #[test]
    fn a_frame_with_two_control_members_is_dropped() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
        let dir = TempDir::new("revocations-two-control");
        let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
        let mut frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
        frame.control = control_frame_for(&"07".repeat(16), 9, &signer).control;
        assert!(handle_control(&frame, Some(&signer.verifying_key()), &pin));
        assert_eq!(pin.epoch(), None, "a two-control frame pins nothing");
        assert_eq!(
            node::current_pin().expect("pinned").grant_epoch(),
            5,
            "and raises no epoch"
        );
    }

    #[test]
    fn a_revocation_from_another_workspace_is_not_applied() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
        let dir = TempDir::new("revocations-foreign");
        let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
        let frame = revocation_frame(&"08".repeat(16), 2, &[&"11".repeat(32)], &signer);
        assert!(handle_control(&frame, Some(&signer.verifying_key()), &pin));
        assert_eq!(pin.epoch(), None, "a stranger's snapshot pins nothing");
    }

    #[test]
    fn a_lower_revocation_epoch_never_lowers_the_pin() {
        let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
        let signer = signing();
        node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
        let dir = TempDir::new("revocations-lower");
        let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
        let high = revocation_frame(&"07".repeat(16), 5, &[&"11".repeat(32)], &signer);
        handle_control(&high, Some(&signer.verifying_key()), &pin);
        let low = revocation_frame(&"07".repeat(16), 4, &[&"22".repeat(32)], &signer);
        handle_control(&low, Some(&signer.verifying_key()), &pin);
        assert_eq!(pin.epoch(), Some(5));
        assert!(pin.is_revoked(&"11".repeat(32)));
        assert!(
            !pin.is_revoked(&"22".repeat(32)),
            "a lower epoch adds nothing"
        );
    }
    #[test]
    fn drop_frame_without_key_does_not_clear_unreadable() {
        let dir = TempDir::new("drop-frame-unreadable");
        std::fs::create_dir_all(dir.join("data")).expect("the data directory");
        std::fs::write(
            dir.join("data").join(crate::revocations::REVOCATIONS_FILE),
            b"{ this is not json",
        )
        .expect("the present but unverifiable file");
        let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
        pin.mark_unreadable_if_file_present();
        assert!(
            pin.is_revoked(&"11".repeat(32)),
            "setup: a present but unverifiable pin is unreadable"
        );
        let signer = signing();
        let frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
        assert!(
            handle_control(&frame, None, &pin),
            "a revocation frame with no key is dropped as a control frame, not a call"
        );
        assert!(
            pin.is_revoked(&"11".repeat(32)),
            "dropping the frame does not clear unreadable"
        );
        assert_eq!(pin.epoch(), None, "and installs nothing");
    }

    /// The status report is the acknowledgement's carrier: it advertises control state and names
    /// the pin this device applied. No pin is no member, never epoch zero.
    #[test]
    fn the_status_frame_reports_the_applied_epoch() {
        let text = json!({ "host": { "machine": "workshop" } }).to_string();

        let pinned: Value =
            serde_json::from_str(&status_frame(&text, Some(7), Some(2))).expect("json");
        assert_eq!(pinned["epoch"], json!(7));
        assert_eq!(pinned["revocation_epoch"], json!(2));
        assert_eq!(
            pinned["features"],
            json!({ "control_state": 1, "revocations": 1 })
        );
        assert_eq!(pinned["host"]["machine"], json!("workshop"));

        let unpinned: Value = serde_json::from_str(&status_frame(&text, None, None)).expect("json");
        assert!(unpinned.get("epoch").is_none(), "no pin is not epoch zero");
        assert!(
            unpinned.get("revocation_epoch").is_none(),
            "no revocation pin is not epoch zero"
        );
        assert_eq!(
            unpinned["features"],
            json!({ "control_state": 1, "revocations": 1 })
        );
    }
}
