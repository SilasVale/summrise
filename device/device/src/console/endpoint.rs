//! The console endpoint: the channel URL, the registration file, and the pinned key.
//!
//! Extracted from `console.rs` (the serve-loop split's second cut): everything that answers
//! "where does the channel point, and what verifies its frames" is loaded once at startup and
//! then read by the serve loop. The connection itself (attempts, backoff, the socket) stays in
//! `console.rs`; this module only turns configuration into a [`ConsoleEndpoint`] and parses the
//! pieces of it (the registration file, the credential member, the compile-time key).

use std::fs;

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use serde_json::Value;

use summrise_protocol::enrollment::{Enrollment, EnrollmentEnvelope, EnrollmentError};
use summrise_protocol::SubkeyCertificate;

use super::attempt::{truncate_reason, RetryNote};
use super::{host_name, node_check_enabled, ConsoleError, KeyError, CONSOLE_GRANT_KEY_HEX};
use crate::config::Config;
use crate::identity;
use crate::node::{Node, WorkspacePin};

/// The floor a stored enrollment credential is re-verified under at boot.
///
/// The credential was issued at its own epoch N and is this device's proof of what it was
/// enrolled as. A process floor raised after enrollment (the deployment flag or a persisted
/// learned floor at N+1) revokes live epoch-N subkey certificates; it must not revoke the stored
/// credential a restart boots from. Boot verifies the stored credential at the epoch-0 baseline,
/// while every live door keeps reading [`crate::node::process_min_epoch`].
const BOOT_CREDENTIAL_FLOOR: u64 = 0;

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
    pub(super) fn from_config_with_key(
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
        // whole — an unknown version is refused here, never partially decoded. The subkey
        // sibling persisted beside it is read here too, so the boot re-verify below
        // chain-checks from the file exactly as enrolment did from the answer.
        let (credential, subkey_certificate) = match parse_credential(&text) {
            None => (None, None),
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
            // A certificate persisted beside it chain-checks against the same pin; the
            // boot clock is the credential's own issue time (see `verify_credential_chained`:
            // this file was admitted at enrolment under the wall clock, and its seven-day
            // certificate must not expire an identity that has no renewal path). The floor is
            // the historical epoch-0 baseline, not the current process floor: a floor raised
            // after enrolment (env or persisted N+1) revokes live epoch-N credentials, never the
            // stored enrolment credential this boot is restoring (M5-2a).
            if let Some(envelope) = credential {
                let key = console_key.ok_or_else(|| ConsoleError::CredentialKey {
                    path: token_file.clone(),
                })?;
                crate::enroll::verify_credential_chained(
                    &envelope,
                    subkey_certificate.as_ref(),
                    node.id().as_str(),
                    &key,
                    BOOT_CREDENTIAL_FLOOR,
                    envelope.enrollment.issued_at_ms,
                )
                .map_err(|reason| match reason {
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
                })?;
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
pub(super) fn parse_enrollment(text: &str) -> Option<(String, String)> {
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

/// Read the optional `enrollment` member of a token file using the P3-1 dual-read type,
/// together with the `subkey` sibling enrolment persisted beside it.
///
/// `None` means there is no member (or the file is not JSON — in that case [`parse_enrollment`]
/// already refused it). `Some` is either a legacy value or a validated v1 envelope; an unknown
/// version is an error and refuses the whole file before the channel opens. A `subkey`
/// member beside a v1 envelope is re-validated by the protocol's own reader; a malformed
/// one is the fieldless `BadSignature` refusal, never a silent return to the root path.
/// Beside a legacy value there is no credential for it to chain, and it is ignored.
/// What a credential text parses to: the optional enrollment envelope, and the optional
/// certificate that may chain a subkey-signed enrollment.
type ParsedCredential = (Option<EnrollmentEnvelope>, Option<SubkeyCertificate>);

fn parse_credential(text: &str) -> Option<Result<ParsedCredential, EnrollmentError>> {
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let member = value.get("enrollment")?;
    Some(Enrollment::from_value(member).and_then(|read| match read {
        Enrollment::V1(envelope) => {
            let certificate = match value.get("subkey") {
                None => None,
                Some(member) => Some(
                    SubkeyCertificate::from_value(member)
                        .map_err(|_| EnrollmentError::BadSignature)?,
                ),
            };
            Ok((Some(envelope), certificate))
        }
        Enrollment::Legacy(_) => Ok((None, None)),
    }))
}

/// Build the channel URL from the console base and the device id.
pub(super) fn channel_url(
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

/// Percent-encode the characters a query string cannot carry, so a name with a space or `&` survives.
pub(super) fn percent_encode(text: &str) -> String {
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
pub(super) fn parse_console_key(text: Option<&str>) -> Result<VerifyingKey, KeyError> {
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
