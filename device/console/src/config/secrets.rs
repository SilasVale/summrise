//! The startup error surface and the secret files it loads.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;

use crate::hex;

use super::{
    ACCESS_JWKS_FLAG, DATA_FLAG, GRANT_KEY_FLAG, OPERATOR_TOKEN_FLAG, OPS_DEVICE_TOKEN_FLAG,
    SUBKEY_CERTIFICATE_FLAG, SUBKEY_KEY_FLAG,
};

/// Why the service could not start.
///
/// The operator token and grant key are fatal: there is no development mode in which the console
/// invents one, because a service that starts with an unusable credential is the failure this
/// service exists to prevent.
#[derive(Debug)]
pub enum StartupError {
    /// The Access certificates named by `--access-jwks` could not be used.
    Access(String),
    /// A secret file could not be read.
    Unreadable {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// A secret file did not hold a 32-byte hex secret.
    BadSecret {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// What the file must contain.
        expected: &'static str,
    },
    /// A secret file is readable by someone other than its owner.
    InsecurePermissions {
        /// What named the file: the flag, or the data file's role.
        name: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The mode found, with the file-type bits masked off.
        mode: u32,
    },
    /// The data directory could not be created.
    DataDirectory {
        /// The directory as given.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// The registry on disk exists but is not one this service wrote.
    Registry {
        /// The registry file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The enrollment-code file on disk exists but is not one this service wrote.
    EnrollmentCodes {
        /// The codes file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// An environment variable held a value outside its closed domain.
    ///
    /// The startup reads of `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` and
    /// `SUMMRISE_CONSOLE_SECURE_COOKIE` fail through this variant rather than
    /// silently falling back: an operator who typed a value meant it, and a
    /// mis-typed origin list or Secure mode must not quietly become a
    /// different security posture.
    EnvValue {
        /// The environment variable's name.
        name: &'static str,
        /// The value as given.
        value: String,
    },
    /// A page directory is configured but the manifest trust cannot be pinned, so serving it
    /// would mean serving unverified bytes. Startup fails closed: no pin, no directory page
    /// (same caliber as the device entry door).
    PageManifest {
        /// The configured page directory.
        path: PathBuf,
        /// What is wrong with the trust, in one sentence.
        reason: String,
    },
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartupError::Access(detail) => write!(f, "{ACCESS_JWKS_FLAG}: {detail}"),
            StartupError::Unreadable { flag, path, source } => {
                write!(f, "{flag}: cannot read {}: {source}", path.display())
            }
            StartupError::BadSecret {
                flag,
                path,
                expected,
            } => write!(f, "{flag}: {} must contain {expected}", path.display()),
            StartupError::InsecurePermissions { name, path, mode } => write!(
                f,
                "{name}: {} must be mode 0600, found {mode:04o}",
                path.display()
            ),
            StartupError::DataDirectory { path, source } => {
                write!(f, "{DATA_FLAG}: cannot create {}: {source}", path.display())
            }
            StartupError::Registry { path, reason } => {
                write!(f, "device registry {}: {reason}", path.display())
            }
            StartupError::EnrollmentCodes { path, reason } => {
                write!(f, "enrollment codes {}: {reason}", path.display())
            }
            StartupError::EnvValue { name, value } => write!(f, "{name}: {value}"),
            StartupError::PageManifest { path, reason } => {
                write!(f, "page directory {}: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for StartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StartupError::Unreadable { source, .. } => Some(source),
            StartupError::DataDirectory { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Read the operator token: 32 bytes of hex, with the trailing newline an editor or installer
/// leaves behind. The file must be private: whoever can read it can mint sessions and grants.
pub(crate) fn load_operator_token(path: &Path) -> Result<[u8; 32], StartupError> {
    check_private_file(OPERATOR_TOKEN_FLAG, path)?;
    parse_secret(OPERATOR_TOKEN_FLAG, path)
}

/// Read the grant key's seed. The file must be private: a grant key another account can read is a
/// key that can mint grants for that account.
pub(crate) fn load_grant_key(path: &Path) -> Result<SigningKey, StartupError> {
    check_private_file(GRANT_KEY_FLAG, path)?;
    let seed = parse_secret(GRANT_KEY_FLAG, path)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Read and verify the configured epoch subkey; `None` stays the root path, unchanged.
///
/// The chain is checked once here, against the same root the requests verify against and the
/// workspace epoch the mint will name: a subkey that cannot sign this workspace's assertions
/// refuses startup instead of failing every request later. Every refusal is a named error and
/// never a fallback to the root.
pub(crate) fn load_subkey(
    subkey: Option<&super::SubkeyConfig>,
    root: &ed25519_dalek::VerifyingKey,
    signed_epoch: u64,
    now_ms: u64,
) -> Result<Option<crate::assertion::Subkey>, StartupError> {
    let Some(subkey) = subkey else {
        return Ok(None);
    };
    check_private_file(SUBKEY_KEY_FLAG, &subkey.key_file)?;
    let seed = parse_secret(SUBKEY_KEY_FLAG, &subkey.key_file)?;
    let key = SigningKey::from_bytes(&seed);
    let bytes = fs::read(&subkey.certificate_file).map_err(|source| StartupError::Unreadable {
        flag: SUBKEY_CERTIFICATE_FLAG,
        path: subkey.certificate_file.clone(),
        source,
    })?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "the root-signed subkey certificate as JSON",
        })?;
    let certificate = summrise_protocol::SubkeyCertificate::from_value(&value).map_err(|_| {
        StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "a certificate with an epoch, a 64-hex public key, issued_at_ms and a \
                       128-hex root signature",
        }
    })?;
    let chained = certificate
        .verify_chain(root, subkey.min_epoch, signed_epoch, now_ms)
        .map_err(|_| StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "a certificate that chains to this workspace root, is at or above the \
                       epoch floor, names the workspace epoch and is not expired",
        })?;
    if chained != key.verifying_key() {
        return Err(StartupError::BadSecret {
            flag: SUBKEY_KEY_FLAG,
            path: subkey.key_file.clone(),
            expected: "the key the certificate names",
        });
    }
    Ok(Some(crate::assertion::Subkey {
        key,
        certificate,
        min_epoch: subkey.min_epoch,
    }))
}

/// Read the device capability token sent on the frame upstream's handshake.
///
/// The file must be private like the other secrets: whoever can read it can watch the device's
/// screen, so a group- or world-readable copy is refused rather than quietly used.
pub(crate) fn load_ops_device_token(path: &Path) -> Result<String, StartupError> {
    check_private_file(OPS_DEVICE_TOKEN_FLAG, path)?;
    let bytes = fs::read(path).map_err(|source| StartupError::Unreadable {
        flag: OPS_DEVICE_TOKEN_FLAG,
        path: path.to_path_buf(),
        source,
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StartupError::BadSecret {
        flag: OPS_DEVICE_TOKEN_FLAG,
        path: path.to_path_buf(),
        expected: "a text token the WebSocket handshake can carry",
    })?;
    let token = text.trim();
    if token.is_empty() || axum::http::HeaderValue::from_str(token).is_err() {
        return Err(StartupError::BadSecret {
            flag: OPS_DEVICE_TOKEN_FLAG,
            path: path.to_path_buf(),
            expected: "a non-empty token the WebSocket handshake can carry",
        });
    }
    Ok(token.to_owned())
}

fn parse_secret(flag: &'static str, path: &Path) -> Result<[u8; 32], StartupError> {
    let bytes = fs::read(path).map_err(|source| StartupError::Unreadable {
        flag,
        path: path.to_path_buf(),
        source,
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StartupError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })?;

    hex::decode_32(text.trim()).ok_or_else(|| StartupError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })
}

/// Refuse a private file whose mode is not exactly 0600.
///
/// A missing file is not this check's business: every caller reads it next and reports that failure
/// with the name it was given by. The data files pass their role ("device registry") rather than a
/// flag, which is why the message names both the role and the path.
#[cfg(unix)]
pub(crate) fn check_private_file(name: &'static str, path: &Path) -> Result<(), StartupError> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(StartupError::Unreadable {
                flag: name,
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let mode = metadata.permissions().mode() & 0o777;
    if mode != 0o600 {
        return Err(StartupError::InsecurePermissions {
            name,
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn check_private_file(_name: &'static str, _path: &Path) -> Result<(), StartupError> {
    // Windows has no POSIX mode to inspect. The ACL on the file and its directory is the install's
    // job; the process still refuses a file it cannot read, and never prints it.
    Ok(())
}

/// The moved control stores return the shared `summrise_control::config::StartupError`; the
/// console's own startup refusal keeps its variant set, so the two are mapped one-for-one.
impl From<summrise_control::config::StartupError> for StartupError {
    fn from(error: summrise_control::config::StartupError) -> Self {
        use summrise_control::config::StartupError as Control;
        match error {
            Control::Unreadable { flag, path, source } => {
                StartupError::Unreadable { flag, path, source }
            }
            Control::BadSecret {
                flag,
                path,
                expected,
            } => StartupError::BadSecret {
                flag,
                path,
                expected,
            },
            Control::InsecurePermissions { name, path, mode } => {
                StartupError::InsecurePermissions { name, path, mode }
            }
            Control::DataDirectory { path, source } => StartupError::DataDirectory { path, source },
            Control::Registry { path, reason } => StartupError::Registry { path, reason },
            Control::EnrollmentCodes { path, reason } => {
                StartupError::EnrollmentCodes { path, reason }
            }
        }
    }
}
