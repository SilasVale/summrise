//! The console-free enrollment credential loader: the node's boot pin source.
//!
//! S5 P4 retired the device→console link, so the credential file `<data>/console-token.json`
//! (legacy name kept until C5e renames it) is read directly at boot: no `--console-token-file`,
//! no `console.json` token path, no `SUMMRISE_NODE` gate. When the file exists:
//!
//! - the node identity check is unconditional: the credential's registered device id must name
//!   this node's own Ed25519 identity (`<data>/identity.key`); a restore, a copy or a re-mint that
//!   leaves two keys disagreeing refuses startup rather than booting a node whose grants name a
//!   different device;
//! - a v1 enrollment credential (plus its optional epoch subkey certificate) is verified against
//!   the build's pinned root key and the node's own identity before it can pin a workspace; the
//!   boot clock is the credential's own issue time and the floor is the epoch-0 baseline (a floor
//!   raised after enrolment revokes live credentials, never the stored one this boot restores);
//! - absence of the file is a legacy, unpinned node: `None`, no check, exactly today's path.
//!
//! The token member itself is no longer used (the console channel retired); it is still parsed so
//! a legacy `<id> <token>` or `{id, token}` file is validated the same way, and the parse keeps
//! catching a corrupted credential file at startup.

use std::fmt;
use std::fs;
use std::path::Path;

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use serde_json::Value;

use summrise_protocol::enrollment::{Enrollment, EnrollmentEnvelope, EnrollmentError};
use summrise_protocol::SubkeyCertificate;

use crate::identity;
use crate::node::{NodeId, WorkspacePin};

use super::types::TOKEN_FILE;

/// The floor a stored enrollment credential is re-verified under at boot.
///
/// The credential was issued at its own epoch N and is this device's proof of what it was
/// enrolled as. A process floor raised after enrollment (the deployment flag or a persisted
/// learned floor at N+1) revokes live epoch-N subkey certificates; it must not revoke the stored
/// credential a restart boots from. Boot verifies the stored credential at the epoch-0 baseline,
/// while every live door keeps reading [`crate::node::process_min_epoch`].
const BOOT_CREDENTIAL_FLOOR: u64 = 0;

/// What one node boots from the enrollment credential file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BootCredential {
    /// This device's id as the credential file names it: the lowercase hex of its Ed25519 key.
    pub(crate) device_id: String,
    /// The workspace/epoch pin from a verified credential, when the file carries one.
    pub(crate) pin: Option<WorkspacePin>,
}

impl BootCredential {
    /// The workspace/epoch pin learned from a verified credential, when the file carried one.
    pub(crate) fn pin(&self) -> Option<&WorkspacePin> {
        self.pin.as_ref()
    }
}

/// Why the enrollment credential could not be loaded.
#[derive(Debug)]
pub(crate) enum BootCredentialError {
    /// The credential file could not be read.
    Unreadable {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    /// Windows: a credential copy with a looser DACL than the data directory is refused.
    #[cfg(windows)]
    Insecure {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The file is not the `{id, token}` (or `<id> <token>`) shape enrollment wrote.
    Malformed { path: std::path::PathBuf },
    /// The node identity could not be read to compare with the credential.
    NodeIdentity {
        channel_file: std::path::PathBuf,
        detail: String,
    },
    /// The credential's device id and this node's own identity are different keys.
    IdentityMismatch {
        channel_id: String,
        channel_file: std::path::PathBuf,
        node_id: String,
    },
    /// A credential is present but this build pins no usable root key.
    CredentialKey { path: std::path::PathBuf },
    /// The credential names a different node or key than this node's identity.
    CredentialMismatch {
        node_id: String,
        credential_id: String,
        channel_file: std::path::PathBuf,
    },
    /// The credential could not be verified.
    Credential {
        path: std::path::PathBuf,
        reason: EnrollmentError,
    },
}

impl fmt::Display for BootCredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BootCredentialError::Unreadable { path, source } => {
                write!(f, "cannot read the enrollment credential {}: {source}", path.display())
            }
            #[cfg(windows)]
            BootCredentialError::Insecure { path, detail } => write!(
                f,
                "refusing the enrollment credential {}: {detail}",
                path.display()
            ),
            BootCredentialError::Malformed { path } => write!(
                f,
                "{} must contain {{id, token}} (or `<id> <token>`) with two 64-hex values",
                path.display()
            ),
            BootCredentialError::NodeIdentity {
                channel_file,
                detail,
            } => write!(
                f,
                "cannot compare {} with this node's identity: {detail}",
                channel_file.display()
            ),
            BootCredentialError::IdentityMismatch {
                channel_id,
                channel_file,
                node_id,
            } => write!(
                f,
                "{} names device {channel_id}, but this node's identity is {node_id}; \
                 re-enroll this machine with `summrise-device --enroll <hub-entry-url> <code> --force`",
                channel_file.display()
            ),
            BootCredentialError::CredentialKey { path } => write!(
                f,
                "{} carries an enrollment credential, but this build pins no workspace root key \
                 (SUMMRISE_CONSOLE_GRANT_KEY at build time)",
                path.display()
            ),
            BootCredentialError::CredentialMismatch {
                node_id,
                credential_id,
                channel_file,
            } => write!(
                f,
                "{} carries a credential naming node {credential_id}, but this node's identity is \
                 {node_id}",
                channel_file.display()
            ),
            BootCredentialError::Credential { path, reason } => write!(
                f,
                "{} carries a credential that cannot be accepted: {reason}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for BootCredentialError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BootCredentialError::Unreadable { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Load `<data>/console-token.json` as the node's boot credential, or `None` when it is absent.
///
/// The path is the fixed legacy file name; S5 P4 removed the console link configuration, so there
/// is no flag or environment variable naming it any more. `data` must already exist (the caller's
/// data directory); a missing file means a legacy, unpinned node.
pub(crate) fn load(data: &Path) -> Result<Option<BootCredential>, BootCredentialError> {
    let path = data.join(TOKEN_FILE);
    // An absent file is the legacy unpinned node, not an error.
    match fs::metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(BootCredentialError::Unreadable {
                path,
                source: error,
            })
        }
    }
    // Windows: the credential is a secret. A copy that inherited a looser DACL (a restored backup,
    // a hand copy, a file from a pre-protection install) is refused by the same read-back the
    // writers run, not used because it parses.
    #[cfg(windows)]
    summrise_winsec::verify(&path).map_err(|detail| BootCredentialError::Insecure {
        path: path.clone(),
        detail,
    })?;
    let text = fs::read_to_string(&path).map_err(|source| BootCredentialError::Unreadable {
        path: path.clone(),
        source,
    })?;
    let device_id = parse_enrollment(&text)
        .ok_or_else(|| BootCredentialError::Malformed { path: path.clone() })?;

    // The node identity check is unconditional when the credential file exists (Q3: SUMMRISE_NODE
    // is dropped). A grant names one device: the credential and the mesh must present that same
    // key. Enrollment writes both from one identity, but a restore, a copy or a re-mint can leave
    // them disagreeing - and then a grant could name a device the credential is not.
    let node_id = node_identity(data).map_err(|detail| BootCredentialError::NodeIdentity {
        channel_file: path.clone(),
        detail,
    })?;
    let parsed = match parse_credential(&text) {
        None => None,
        Some(Ok(parsed)) => Some(parsed),
        Some(Err(reason)) => {
            return Err(BootCredentialError::Credential {
                path: path.clone(),
                reason,
            })
        }
    };
    if !node_id.names_channel(&device_id) {
        return Err(BootCredentialError::IdentityMismatch {
            channel_id: device_id,
            channel_file: path,
            node_id: node_id.to_string(),
        });
    }
    let mut pin = None;
    if let Some((Some(envelope), subkey_certificate)) = parsed {
        let key =
            pinned_key().map_err(|_| BootCredentialError::CredentialKey { path: path.clone() })?;
        crate::enroll::verify_credential_chained(
            &envelope,
            subkey_certificate.as_ref(),
            node_id.as_str(),
            &key,
            BOOT_CREDENTIAL_FLOOR,
            envelope.enrollment.issued_at_ms,
        )
        .map_err(|reason| match reason {
            EnrollmentError::NodeMismatch | EnrollmentError::KeyMismatch => {
                BootCredentialError::CredentialMismatch {
                    node_id: node_id.to_string(),
                    credential_id: envelope.enrollment.node.clone(),
                    channel_file: path,
                }
            }
            _ => BootCredentialError::Credential { path, reason },
        })?;
        pin = Some(WorkspacePin::from_credential(
            &envelope.enrollment.workspace,
            envelope.enrollment.grant_epoch,
        ));
    }
    Ok(Some(BootCredential { device_id, pin }))
}

/// This node's own identity id from `<data>/identity.key`; it never mints one here.
fn node_identity(data: &Path) -> Result<NodeId, String> {
    let id = identity::peer_id(data)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            format!(
                "this node has no identity file ({})",
                data.join(identity::IDENTITY_FILE).display()
            )
        })?;
    NodeId::parse(&id).map_err(|error| error.to_string())
}

/// The build's pinned root key (crate-visible wrapper over [`crate::build_pin`]).
fn pinned_key() -> Result<VerifyingKey, crate::build_pin::KeyError> {
    crate::build_pin::pinned_console_key()
}

/// Parse the file enrollment produced: `{id, token}` JSON or `<id> <token>` / `<id>:<token>`.
///
/// Both values are 64 hex characters and are canonicalised to lowercase, the form the registry
/// uses. The token member is no longer dialed; it is still required and validated so a truncated
/// or corrupted credential file is refused at boot instead of silently leaving the node unpinned.
fn parse_enrollment(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct EnrollmentFile {
        id: String,
        token: String,
    }

    let trimmed = text.trim();
    let (id, token) = if trimmed.starts_with('{') {
        let enrollment: EnrollmentFile = serde_json::from_str(trimmed).ok()?;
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
    Some(id)
}

fn is_hex_64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// What a credential text parses to: its optional v1 envelope and the optional subkey certificate
/// that may chain a subkey-signed enrollment.
type ParsedCredential = (Option<EnrollmentEnvelope>, Option<SubkeyCertificate>);

/// Read the optional `enrollment` member of the credential file using the P3-1 dual-read type,
/// together with the `subkey` sibling enrollment persisted beside it.
///
/// `None` means there is no member (a legacy file: no pin body, no node-mismatch credential check).
/// `Some(Ok)` is a v1 envelope and its optional certificate; an unknown version or a malformed
/// certificate is `Some(Err)` and refuses the whole file before anything boots.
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
        // A legacy value carries no v1 credential and no certificate to chain: the node keeps
        // the legacy unpinned path, exactly as before the v1 credential existed.
        Enrollment::Legacy(_) => Ok((None, None)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn node_data(label: &str) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        (dir, data)
    }

    fn write_token_file(data: &Path, document: &str) {
        fs::write(data.join(TOKEN_FILE), document).expect("the credential file is writable");
    }

    #[test]
    fn an_absent_credential_is_the_legacy_unpinned_node() {
        let (_dir, data) = node_data("boot-credential-absent");
        assert_eq!(
            load(&data).expect("absence is not an error"),
            None,
            "no credential file leaves the legacy unpinned node"
        );
    }

    #[test]
    fn a_legacy_credential_loads_when_it_names_this_nodes_identity() {
        let (_dir, data) = node_data("boot-credential-legacy");
        let identity = crate::identity::load_or_mint(&data).expect("the fixture identity mints");
        let node_id = identity.public_hex();
        write_token_file(
            &data,
            &format!("{{\"id\":\"{node_id}\",\"token\":\"{}\"}}", "11".repeat(32)),
        );

        let credential = load(&data)
            .expect("a legacy credential naming this node loads")
            .expect("a present file is a credential");
        assert_eq!(credential.device_id, node_id);
        assert_eq!(
            credential.pin(),
            None,
            "a legacy token file carries no verified workspace pin"
        );
    }

    #[test]
    fn the_legacy_space_separated_credential_shape_is_accepted() {
        let (_dir, data) = node_data("boot-credential-space");
        let identity = crate::identity::load_or_mint(&data).expect("the fixture identity mints");
        let node_id = identity.public_hex();
        write_token_file(&data, &format!("{node_id} {}\n", "22".repeat(32)));

        let credential = load(&data)
            .expect("the space-separated shape loads")
            .expect("a present file is a credential");
        assert_eq!(credential.device_id, node_id);
    }

    #[test]
    fn a_credential_for_another_device_refuses_startup() {
        let (_dir, data) = node_data("boot-credential-mismatch");
        crate::identity::load_or_mint(&data).expect("the fixture identity mints");
        let other = "ab".repeat(32);
        write_token_file(
            &data,
            &format!("{{\"id\":\"{other}\",\"token\":\"{}\"}}", "33".repeat(32)),
        );

        let error = load(&data).expect_err("a credential naming another device is refused");
        assert!(
            matches!(error, BootCredentialError::IdentityMismatch { .. }),
            "the refusal is the identity mismatch: {error}"
        );
        let message = error.to_string();
        assert!(
            message.contains(&other) && message.contains("re-enroll"),
            "the refusal names the disagreeing id and the repair: {message}"
        );
    }

    #[test]
    fn a_credential_without_a_node_identity_refuses_startup() {
        let (_dir, data) = node_data("boot-credential-no-identity");
        write_token_file(
            &data,
            &format!(
                "{{\"id\":\"{}\",\"token\":\"{}\"}}",
                "ab".repeat(32),
                "44".repeat(32)
            ),
        );

        let error =
            load(&data).expect_err("no identity file cannot be compared with the credential");
        assert!(
            matches!(error, BootCredentialError::NodeIdentity { .. }),
            "the refusal names the missing identity: {error}"
        );
        assert!(
            error.to_string().contains(identity::IDENTITY_FILE),
            "the message names the identity file: {error}"
        );
    }

    #[test]
    fn a_malformed_credential_is_refused() {
        let (_dir, data) = node_data("boot-credential-malformed");
        write_token_file(&data, "{\"id\":\"ab\"}");

        let error = load(&data).expect_err("a truncated credential is refused");
        assert!(
            matches!(error, BootCredentialError::Malformed { .. }),
            "the refusal is a malformed file: {error}"
        );
    }

    #[test]
    fn a_malformed_v1_enrollment_member_is_refused() {
        let (_dir, data) = node_data("boot-credential-bad-enrollment");
        let identity = crate::identity::load_or_mint(&data).expect("the fixture identity mints");
        let node_id = identity.public_hex();
        write_token_file(
            &data,
            &format!(
                "{{\"id\":\"{node_id}\",\"token\":\"{}\",\"enrollment\":{{\"enrollment\":{{\"v\":9}},\"signature\":\"{}\"}}}}",
                "55".repeat(32),
                "aa".repeat(64)
            ),
        );

        let error = load(&data).expect_err("an unknown enrollment version is refused");
        assert!(
            matches!(error, BootCredentialError::Credential { .. }),
            "the refusal names the credential: {error}"
        );
    }
}
