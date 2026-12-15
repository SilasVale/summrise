//! The control role's configuration: the epoch subkey it mints with, in the console's
//! own shape (`SubkeyConfig`: seed file, certificate file, revocation floor).
//!
//! The control role is born subkey-only (C5b M3/M4): there is no root seed path here
//! at all — no flag names one, and no loader arm reads one. The chain anchor is the
//! root's public half the caller pins (the build pin), exactly the value the device's
//! verifiers already trust; the certificate is chain-checked against it once at load,
//! at the hosted workspace's epoch, so a subkey that cannot sign this workspace's
//! facts refuses startup instead of failing every mint later. Every refusal is a
//! named startup error and never a fallback: there is nothing to fall back to.
//!
//! The seed file must be private (0600 on Unix), the console loader's rule: whoever
//! can read it can mint as the control role.

use std::path::{Path, PathBuf};

use ed25519_dalek::{SigningKey, VerifyingKey};
use summrise_protocol::subkey::Subkey;

/// The flag role naming the subkey seed file in a refusal.
pub const SUBKEY_KEY_FLAG: &str = "--subkey-key-file";
/// The flag role naming the subkey certificate file in a refusal.
pub const SUBKEY_CERTIFICATE_FLAG: &str = "--subkey-certificate-file";

/// The login-code lifetime the hub's device CLI mints: two minutes, the old `--login-link`
/// window. The custody primitive (`identity::LoginCodeCustody`) defaults to it; a deployment
/// that explicitly overrides `ControlConfig.login_code_ttl_ms` keeps its choice.
pub const LOGIN_CODE_TTL_MS: u64 = 120_000;

/// The epoch subkey configuration: where the seed and certificate live, and the floor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubkeyConfig {
    /// The file holding the subkey's 32-byte Ed25519 seed, mode 0600.
    pub key_file: PathBuf,
    /// The file holding the root-signed subkey certificate JSON.
    pub certificate_file: PathBuf,
    /// The lowest epoch this deployment still accepts (revocation floor).
    pub min_epoch: u64,
}

/// The control role's whole configuration: where the store lives, which subkey signs, and the
/// broker/identity coordinates the hub entry supplies. The hub boot owns construction; the
/// control role reads it and never a private environment variable (floor comes from M5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlConfig {
    /// The hub's data root (`<data>`); the control store is `<data>/control/`.
    pub data_dir: PathBuf,
    /// The control store root, normally `data_dir/control`.
    pub control_dir: PathBuf,
    /// The epoch subkey the role mints with. Always present: subkey-only is the shape.
    pub subkey: SubkeyConfig,
    /// The operator token file the identity seam verifies (64 hex, mode 0600).
    pub operator_token_file: PathBuf,
    /// The mesh broker the workspace record falls back to, when it has none.
    pub mesh_broker: Option<String>,
    /// What the hub trusts about that broker when it asks about a device.
    pub mesh_broker_trust: summrise_mesh::BrokerTrust,
    /// Login-code lifetime, milliseconds (C5c custody primitive).
    pub login_code_ttl_ms: u64,
    /// Browser target route lifetime, milliseconds.
    pub route_ttl_ms: u64,
    /// Child grant lifetime for token-door calls, milliseconds.
    pub token_grant_ttl_ms: u64,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::new(),
            control_dir: PathBuf::new(),
            subkey: SubkeyConfig::default(),
            operator_token_file: PathBuf::new(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            login_code_ttl_ms: LOGIN_CODE_TTL_MS,
            route_ttl_ms: 30_000,
            token_grant_ttl_ms: 60_000,
        }
    }
}

impl ControlConfig {
    /// The default TTLs and coordinates for a store rooted at `data_dir`:
    /// `<data>/control/`, operator token at `<data>/operator.token`, mesh broker from the
    /// workspace record, login codes 10 minutes, browser routes 30 s, token grants 60 s.
    pub fn for_store(data_dir: impl Into<PathBuf>, subkey: SubkeyConfig) -> Self {
        let data_dir = data_dir.into();
        let control_dir = data_dir.join("control");
        let operator_token_file = data_dir.join("operator.token");
        Self {
            data_dir,
            control_dir,
            subkey,
            operator_token_file,
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            login_code_ttl_ms: LOGIN_CODE_TTL_MS,
            route_ttl_ms: 30_000,
            token_grant_ttl_ms: 60_000,
        }
    }
}

/// Why the control role refused to start.
#[derive(Debug)]
pub enum ControlConfigError {
    /// A configuration file could not be read.
    Unreadable {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The OS error.
        source: std::io::Error,
    },
    /// A configuration file did not hold what its role requires.
    BadSecret {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// What the file must contain.
        expected: &'static str,
    },
    /// A private file is readable by someone other than its owner.
    InsecurePermissions {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The mode found, file-type bits masked off.
        mode: u32,
    },
}

impl std::fmt::Display for ControlConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlConfigError::Unreadable { flag, path, source } => {
                write!(f, "cannot read {flag} file {}: {source}", path.display())
            }
            ControlConfigError::BadSecret {
                flag,
                path,
                expected,
            } => write!(f, "{flag} file {} must contain {expected}", path.display()),
            ControlConfigError::InsecurePermissions { flag, path, mode } => write!(
                f,
                "{flag} file {} has mode {mode:o}, not 0600",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ControlConfigError {}

impl ControlConfig {
    /// Read and verify the configured epoch subkey against the pinned root anchor.
    ///
    /// Mirrors the console's `load_subkey` success arm: the seed file private and
    /// 64-hex, the certificate JSON shape-checked, the chain verified at
    /// `signed_epoch` (the hosted workspace's epoch) under the configured floor, and
    /// the configured key the one the certificate names. Any failure refuses startup.
    pub fn load_subkey(
        &self,
        root: &VerifyingKey,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<Subkey, ControlConfigError> {
        check_subkey_private(SUBKEY_KEY_FLAG, &self.subkey.key_file)?;
        let seed = parse_secret(SUBKEY_KEY_FLAG, &self.subkey.key_file)?;
        let key = SigningKey::from_bytes(&seed);
        let bytes = std::fs::read(&self.subkey.certificate_file).map_err(|source| {
            ControlConfigError::Unreadable {
                flag: SUBKEY_CERTIFICATE_FLAG,
                path: self.subkey.certificate_file.clone(),
                source,
            }
        })?;
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| ControlConfigError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                path: self.subkey.certificate_file.clone(),
                expected: "the root-signed subkey certificate as JSON",
            })?;
        let certificate =
            summrise_protocol::SubkeyCertificate::from_value(&value).map_err(|_| {
                ControlConfigError::BadSecret {
                    flag: SUBKEY_CERTIFICATE_FLAG,
                    path: self.subkey.certificate_file.clone(),
                    expected: "a certificate with an epoch, a 64-hex public key, \
                               issued_at_ms and a 128-hex root signature",
                }
            })?;
        let chained = certificate
            .verify_chain(root, self.subkey.min_epoch, signed_epoch, now_ms)
            .map_err(|_| ControlConfigError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                path: self.subkey.certificate_file.clone(),
                expected: "a certificate that chains to the pinned root, is at or above \
                           the epoch floor, names the workspace epoch and is not expired",
            })?;
        if chained != key.verifying_key() {
            return Err(ControlConfigError::BadSecret {
                flag: SUBKEY_KEY_FLAG,
                path: self.subkey.key_file.clone(),
                expected: "the key the certificate names",
            });
        }
        Ok(Subkey {
            key,
            certificate,
            min_epoch: self.subkey.min_epoch,
        })
    }
}

/// Read a 32-byte secret held as 64 lowercase hex (a trailing newline is trimmed).
fn parse_secret(flag: &'static str, path: &Path) -> Result<[u8; 32], ControlConfigError> {
    let bytes = std::fs::read(path).map_err(|source| ControlConfigError::Unreadable {
        flag,
        path: path.to_path_buf(),
        source,
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| ControlConfigError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })?;
    decode_hex_32(text.trim()).ok_or_else(|| ControlConfigError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })
}

/// Decode exactly 64 lowercase hex characters into 32 bytes.
fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Refuse a private file whose mode is not exactly 0600. A missing file is the read's
/// business, reported with the name it was given by.
#[cfg(unix)]
fn check_subkey_private(flag: &'static str, path: &Path) -> Result<(), ControlConfigError> {
    use std::os::unix::fs::PermissionsExt as _;
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ControlConfigError::Unreadable {
                flag,
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let mode = metadata.permissions().mode() & 0o777;
    if mode != 0o600 {
        return Err(ControlConfigError::InsecurePermissions {
            flag,
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_subkey_private(_flag: &'static str, _path: &Path) -> Result<(), ControlConfigError> {
    // Windows has no POSIX mode to inspect; the install owns the ACL. The file is
    // still refused when unreadable or malformed, and its contents never printed.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use summrise_protocol::sign_subkey;

    const ROOT_SEED: [u8; 32] = [0x51; 32];
    const SUBKEY_SEED: [u8; 32] = [0x52; 32];
    const NOW: u64 = 1_700_000_000_000;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn subkey() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn write_private(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("the fixture writes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }
        path
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn config(dir: &Path, epoch: u64, min_epoch: u64) -> ControlConfig {
        let key_file = write_private(
            dir,
            "control-subkey.seed",
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let cert = sign_subkey(&root(), epoch, &subkey().verifying_key(), NOW - 1_000);
        let certificate_file = write_private(
            dir,
            "control-subkey.json",
            &serde_json::to_string(&cert.to_value()).expect("serializes"),
        );
        ControlConfig {
            subkey: SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch,
            },
            ..ControlConfig::default()
        }
    }

    #[test]
    fn a_chained_subkey_loads_against_the_anchor() {
        let dir = crate::test_support::TempDir::new("control-config-good");
        let loaded = config(dir.as_ref(), 3, 3)
            .load_subkey(&root().verifying_key(), 3, NOW)
            .expect("the chained subkey loads");
        assert_eq!(loaded.key.verifying_key(), subkey().verifying_key());
        assert_eq!(loaded.min_epoch, 3);
    }

    #[test]
    fn a_broken_chain_revoked_epoch_or_wrong_key_refuses_startup() {
        let dir = crate::test_support::TempDir::new("control-config-chain");
        let base = config(dir.as_ref(), 3, 3);
        // Another root's certificate does not chain to this anchor.
        let foreign = sign_subkey(
            &SigningKey::from_bytes(&[0x53; 32]),
            3,
            &subkey().verifying_key(),
            NOW - 1_000,
        );
        std::fs::write(
            &base.subkey.certificate_file,
            serde_json::to_string(&foreign.to_value()).expect("serializes"),
        )
        .expect("rewritten");
        assert!(
            base.load_subkey(&root().verifying_key(), 3, NOW).is_err(),
            "a foreign chain refuses"
        );
        // The floor revokes this epoch.
        let raised = ControlConfig {
            subkey: SubkeyConfig {
                min_epoch: 4,
                ..base.subkey.clone()
            },
            ..ControlConfig::default()
        };
        // Restore the true certificate first so only the floor is wrong.
        let cert = sign_subkey(&root(), 3, &subkey().verifying_key(), NOW - 1_000);
        std::fs::write(
            &base.subkey.certificate_file,
            serde_json::to_string(&cert.to_value()).expect("serializes"),
        )
        .expect("rewritten");
        assert!(
            raised.load_subkey(&root().verifying_key(), 3, NOW).is_err(),
            "a revoked epoch refuses"
        );
        // The seed on disk is not the key the certificate names.
        let other_seed =
            write_private(dir.as_ref(), "control-subkey-other.seed", &hex(&[0x54; 32]));
        let wrong_key = ControlConfig {
            subkey: SubkeyConfig {
                key_file: other_seed,
                certificate_file: base.subkey.certificate_file.clone(),
                min_epoch: 3,
            },
            ..ControlConfig::default()
        };
        assert!(
            wrong_key
                .load_subkey(&root().verifying_key(), 3, NOW)
                .is_err(),
            "a mismatched key refuses"
        );
        // A missing seed refuses as unreadable, never as a fallback.
        let missing = ControlConfig {
            subkey: SubkeyConfig {
                key_file: dir.join("absent.seed"),
                certificate_file: base.subkey.certificate_file.clone(),
                min_epoch: 3,
            },
            ..ControlConfig::default()
        };
        assert!(matches!(
            missing.load_subkey(&root().verifying_key(), 3, NOW),
            Err(ControlConfigError::Unreadable { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_world_readable_seed_refuses_startup() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::test_support::TempDir::new("control-config-mode");
        let loaded = config(dir.as_ref(), 3, 3);
        std::fs::set_permissions(
            &loaded.subkey.key_file,
            std::fs::Permissions::from_mode(0o644),
        )
        .expect("the mode is set");
        assert!(matches!(
            loaded.load_subkey(&root().verifying_key(), 3, NOW),
            Err(ControlConfigError::InsecurePermissions { .. })
        ));
    }
}

/// The console-era startup refusal the hosted stores report through, kept in the
/// control crate so a moved store module's load error names the same file role.
#[derive(Debug)]
pub enum StartupError {
    /// A secret file could not be read.
    Unreadable {
        /// The flag or role that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The OS error.
        source: std::io::Error,
    },
    /// A secret file did not hold what its role requires.
    BadSecret {
        /// The flag or role that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// What the file must contain.
        expected: &'static str,
    },
    /// A private file is readable by someone other than its owner.
    InsecurePermissions {
        /// What named the file.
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
        source: std::io::Error,
    },
    /// A stored file exists but is not one this role wrote.
    Registry {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The enrollment-code file exists but is not one this role wrote.
    EnrollmentCodes {
        /// The codes file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
}

impl std::fmt::Display for StartupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartupError::Unreadable { flag, path, source } => {
                write!(f, "{flag}: cannot read {}: {source}", path.display())
            }
            StartupError::BadSecret {
                flag,
                path,
                expected,
            } => {
                write!(f, "{flag}: {} must contain {expected}", path.display())
            }
            StartupError::InsecurePermissions { name, path, mode } => write!(
                f,
                "{name}: {} must be mode 0600, found {mode:04o}",
                path.display()
            ),
            StartupError::DataDirectory { path, source } => {
                write!(f, "the data directory {}: {source}", path.display())
            }
            StartupError::Registry { path, reason } => {
                write!(f, "device registry {}: {reason}", path.display())
            }
            StartupError::EnrollmentCodes { path, reason } => {
                write!(f, "enrollment codes {}: {reason}", path.display())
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

/// Refuse a private file whose mode is not exactly 0600 (a missing file is the read's
/// business).
#[cfg(unix)]
pub fn check_private_file(name: &'static str, path: &Path) -> Result<(), StartupError> {
    use std::os::unix::fs::PermissionsExt as _;
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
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

/// Windows has no POSIX mode to inspect; the ACL is the deployment's job.
#[cfg(not(unix))]
pub fn check_private_file(_name: &'static str, _path: &Path) -> Result<(), StartupError> {
    Ok(())
}
