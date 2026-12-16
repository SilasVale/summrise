//! The control role's configuration: the epoch subkey it mints with, in the console's
//! own shape (`SubkeyConfig`: seed file, certificate file, revocation floor), plus the
//! workspace root anchor the subkey certificate must chain to.
//!
//! The control role is born subkey-only (C5b M3/M4): there is no root seed path here
//! at all — no flag names one, and no loader arm reads one. The chain anchor is the
//! root's public half the caller pins, exactly the value the device's verifiers
//! already trust. It comes from, in priority order, `--root-public-key-file`, the
//! persisted `control.root_public_key_file`, or the compiled build pin; a configured
//! anchor and a real build pin must agree (`root_anchor_mismatch`), so the build pin
//! is a cross-check and never the only source. The certificate is chain-checked
//! against the anchor once at load, at the hosted workspace's epoch, so a subkey that
//! cannot sign this workspace's facts refuses startup instead of failing every mint
//! later. Every refusal is a named startup error and never a fallback: there is
//! nothing to fall back to.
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
/// The flag role naming the configured root anchor file in a refusal.
pub const ROOT_ANCHOR_FLAG: &str = "--root-public-key-file";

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
    /// The configured root anchor public key file (64 lowercase hex, optional trailing
    /// newline), resolved relative to the data directory or absolute by the caller. `None`
    /// falls back to the build pin; a configured file is cross-checked against a real build
    /// pin.
    pub root_public_key_file: Option<PathBuf>,
    /// The operator token file the identity verifies (64 hex, mode 0600). Resolved from
    /// `control.operator_token_file` under `<data>`; defaults to
    /// `<data>/secrets/operator.token`.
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
            root_public_key_file: None,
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
    /// `<data>/control/`, operator token at `<data>/secrets/operator.token`, mesh broker from
    /// the workspace record, login codes 2 minutes, browser routes 30 s, token grants 60 s.
    pub fn for_store(data_dir: impl Into<PathBuf>, subkey: SubkeyConfig) -> Self {
        let data_dir = data_dir.into();
        let control_dir = data_dir.join("control");
        let operator_token_file = data_dir.join("secrets").join("operator.token");
        Self {
            data_dir,
            control_dir,
            subkey,
            root_public_key_file: None,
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
    /// No root anchor exists: no configured file and no usable build pin.
    RootAnchorMissing,
    /// The configured root anchor file could not be read.
    RootAnchorUnreadable {
        /// The path as configured.
        path: PathBuf,
        /// The OS error.
        source: std::io::Error,
    },
    /// The configured root anchor file is not one 64-lowercase-hex Ed25519 public key.
    RootAnchorMalformed {
        /// The path as configured.
        path: PathBuf,
    },
    /// The configured root anchor differs from the build pin; the two must agree.
    RootAnchorMismatch {
        /// The configured anchor path.
        path: PathBuf,
    },
    /// The subkey certificate did not chain to the anchor at the signed epoch under the
    /// floor and within its validity window.
    SubkeyChainInvalid {
        /// The certificate path.
        path: PathBuf,
        /// Why the chain was refused.
        reason: summrise_protocol::SubkeyError,
    },
    /// The configured seed is not the key the certificate names.
    SubkeyKeyMismatch {
        /// The seed path.
        key_path: PathBuf,
        /// The certificate path.
        cert_path: PathBuf,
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
            ControlConfigError::RootAnchorMissing => write!(
                f,
                "no workspace root anchor: pass {ROOT_ANCHOR_FLAG}, set \
                 control.root_public_key_file, or build with SUMMRISE_CONSOLE_GRANT_KEY"
            ),
            ControlConfigError::RootAnchorUnreadable { path, source } => write!(
                f,
                "cannot read root anchor file {}: {source}",
                path.display()
            ),
            ControlConfigError::RootAnchorMalformed { path } => write!(
                f,
                "root anchor file {} must contain one 64-lowercase-hex Ed25519 public key",
                path.display()
            ),
            ControlConfigError::RootAnchorMismatch { path } => write!(
                f,
                "root anchor file {} does not match the build's pinned workspace root key",
                path.display()
            ),
            ControlConfigError::SubkeyChainInvalid { path, reason } => write!(
                f,
                "subkey certificate {} did not chain at the workspace epoch: {reason}",
                path.display()
            ),
            ControlConfigError::SubkeyKeyMismatch {
                key_path,
                cert_path,
            } => write!(
                f,
                "subkey seed {} is not the key named by certificate {}",
                key_path.display(),
                cert_path.display()
            ),
        }
    }
}

impl std::error::Error for ControlConfigError {}

impl ControlConfigError {
    /// The closed refusal code a hub boot prints once and tests assert.
    ///
    /// The set is closed: each variant names the custody fact that failed, never a path,
    /// key or epoch. A malformed certificate file is reported as unreadable
    /// (`subkey_cert_unreadable`): it is not a certificate this role can read.
    pub fn code(&self) -> &'static str {
        match self {
            ControlConfigError::Unreadable { flag, .. } => {
                if *flag == SUBKEY_KEY_FLAG {
                    "subkey_key_unreadable"
                } else {
                    "subkey_cert_unreadable"
                }
            }
            ControlConfigError::BadSecret { flag, .. } => {
                if *flag == SUBKEY_KEY_FLAG {
                    "subkey_bad_secret"
                } else {
                    "subkey_cert_unreadable"
                }
            }
            ControlConfigError::InsecurePermissions { .. } => "subkey_permissions",
            ControlConfigError::RootAnchorMissing => "root_anchor_missing",
            ControlConfigError::RootAnchorUnreadable { .. } => "root_anchor_unreadable",
            ControlConfigError::RootAnchorMalformed { .. } => "root_anchor_malformed",
            ControlConfigError::RootAnchorMismatch { .. } => "root_anchor_mismatch",
            ControlConfigError::SubkeyChainInvalid { .. } => "subkey_chain_invalid",
            ControlConfigError::SubkeyKeyMismatch { .. } => "subkey_key_mismatch",
        }
    }
}

impl ControlConfig {
    /// Load the workspace root anchor the subkey certificate chains to.
    ///
    /// Priority: the configured `root_public_key_file`, else the build pin. A configured
    /// file must hold one 64-lowercase-hex Ed25519 public key with an optional trailing
    /// newline; missing, unreadable and malformed files are distinct named refusals. When
    /// the build pins a real key too, the two must be equal (`root_anchor_mismatch`): the
    /// build pin is a cross-check, never the only source. A placeholder build pin is
    /// passed as `None`, so a configured anchor alone is a complete custody setup for
    /// tests and local rehearsal. No anchor anywhere refuses `root_anchor_missing`.
    pub fn load_root_anchor(
        &self,
        build_pin: Option<VerifyingKey>,
    ) -> Result<VerifyingKey, ControlConfigError> {
        let Some(path) = &self.root_public_key_file else {
            return build_pin.ok_or(ControlConfigError::RootAnchorMissing);
        };
        let configured = read_root_anchor(path)?;
        if let Some(build_pin) = build_pin {
            if build_pin != configured {
                return Err(ControlConfigError::RootAnchorMismatch { path: path.clone() });
            }
        }
        Ok(configured)
    }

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
            .map_err(|reason| ControlConfigError::SubkeyChainInvalid {
                path: self.subkey.certificate_file.clone(),
                reason,
            })?;
        if chained != key.verifying_key() {
            return Err(ControlConfigError::SubkeyKeyMismatch {
                key_path: self.subkey.key_file.clone(),
                cert_path: self.subkey.certificate_file.clone(),
            });
        }
        Ok(Subkey {
            key,
            certificate,
            min_epoch: self.subkey.min_epoch,
        })
    }
}

/// Read one root anchor file: exactly 64 lowercase hex Ed25519 public key characters, with
/// an optional single trailing newline.
fn read_root_anchor(path: &Path) -> Result<VerifyingKey, ControlConfigError> {
    let bytes = std::fs::read(path).map_err(|source| ControlConfigError::RootAnchorUnreadable {
        path: path.to_path_buf(),
        source,
    })?;
    let malformed = || ControlConfigError::RootAnchorMalformed {
        path: path.to_path_buf(),
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| malformed())?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let raw = decode_hex_32(text).ok_or_else(malformed)?;
    // The all-zero key is the placeholder build pin, not a usable anchor: refuse it by name
    // even though the compressed bytes decompress to a low-order point.
    if raw == [0u8; 32] {
        return Err(malformed());
    }
    VerifyingKey::from_bytes(&raw).map_err(|_| malformed())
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
    fn for_store_puts_the_operator_token_under_secrets() {
        let dir = crate::test_support::TempDir::new("control-config-token");
        let root: &Path = &dir;
        let config = ControlConfig::for_store(root, SubkeyConfig::default());
        assert_eq!(config.control_dir, root.join("control"));
        assert_eq!(
            config.operator_token_file,
            root.join("secrets/operator.token"),
            "for_store keeps the canonical deploy default"
        );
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

    fn anchor_file(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("the fixture writes the anchor");
        path
    }

    fn with_anchor(file: Option<PathBuf>) -> ControlConfig {
        ControlConfig {
            root_public_key_file: file,
            ..ControlConfig::default()
        }
    }

    #[test]
    fn a_configured_root_anchor_loads_without_a_build_pin_and_with_a_matching_pin() {
        let dir = crate::test_support::TempDir::new("control-anchor-good");
        let root_key = root().verifying_key();
        let file = anchor_file(
            dir.as_ref(),
            "root.pub",
            &format!("{}\n", hex(&root_key.to_bytes())),
        );
        let config = with_anchor(Some(file));
        assert_eq!(
            config
                .load_root_anchor(None)
                .expect("an anchor file alone is enough"),
            root_key,
            "a placeholder build pin leaves the configured anchor as the anchor"
        );
        assert_eq!(
            config
                .load_root_anchor(Some(root_key))
                .expect("a matching build pin cross-checks cleanly"),
            root_key
        );
        // No trailing newline is just as valid; the file is one 64-hex key either way.
        let bare = anchor_file(dir.as_ref(), "root-bare.pub", &hex(&root_key.to_bytes()));
        assert_eq!(
            with_anchor(Some(bare))
                .load_root_anchor(None)
                .expect("no newline is accepted"),
            root_key
        );
        // No configured anchor: the real build pin is the anchor.
        assert_eq!(
            with_anchor(None)
                .load_root_anchor(Some(root_key))
                .expect("the build pin is the fallback anchor"),
            root_key
        );
    }

    #[test]
    fn a_root_anchor_refuses_missing_unreadable_malformed_and_mismatch_with_closed_codes() {
        let dir = crate::test_support::TempDir::new("control-anchor-bad");
        let root_key = root().verifying_key();
        let other_key = SigningKey::from_bytes(&[0x55; 32]).verifying_key();

        // No configured file and no usable build pin (placeholder build).
        let missing = with_anchor(None)
            .load_root_anchor(None)
            .expect_err("no anchor anywhere refuses");
        assert!(matches!(missing, ControlConfigError::RootAnchorMissing));
        assert_eq!(missing.code(), "root_anchor_missing");

        // A configured file that is not there is unreadable, not malformed.
        let absent = with_anchor(Some(dir.join("absent.pub")))
            .load_root_anchor(None)
            .expect_err("a missing anchor file refuses");
        assert!(matches!(
            absent,
            ControlConfigError::RootAnchorUnreadable { .. }
        ));
        assert_eq!(absent.code(), "root_anchor_unreadable");

        // Every shape mistake is malformed: short, uppercase, non-hex, two lines, padding,
        // and an all-zero (not-a-point) key.
        for (name, text) in [
            ("short", hex(&root_key.to_bytes())[..62].to_owned()),
            ("upper", hex(&root_key.to_bytes()).to_uppercase()),
            ("nonhex", "zz".repeat(32)),
            (
                "two-lines",
                format!(
                    "{}\n{}",
                    hex(&root_key.to_bytes()),
                    hex(&root_key.to_bytes())
                ),
            ),
            (
                "trailing-space",
                format!("{} \n", hex(&root_key.to_bytes())),
            ),
            ("zero", "00".repeat(32)),
            // y = 2 has no matching x on the curve: not a point.
            ("not-a-point", format!("02{}", "00".repeat(31))),
        ] {
            let file = anchor_file(dir.as_ref(), &format!("bad-{name}.pub"), &text);
            let error = with_anchor(Some(file))
                .load_root_anchor(None)
                .expect_err(name);
            assert!(
                matches!(error, ControlConfigError::RootAnchorMalformed { .. }),
                "{name}: {error}"
            );
            assert_eq!(error.code(), "root_anchor_malformed", "{name}");
        }

        // A well-formed anchor that differs from the real build pin is a cross-check refusal.
        let file = anchor_file(
            dir.as_ref(),
            "root.pub",
            &format!("{}\n", hex(&root_key.to_bytes())),
        );
        let mismatch = with_anchor(Some(file.clone()))
            .load_root_anchor(Some(other_key))
            .expect_err("a configured anchor must agree with the real build pin");
        assert!(matches!(
            mismatch,
            ControlConfigError::RootAnchorMismatch { .. }
        ));
        assert_eq!(mismatch.code(), "root_anchor_mismatch");
        assert!(
            mismatch.to_string().contains(&file.display().to_string()),
            "the refusal names the configured path: {mismatch}"
        );
        assert!(
            !mismatch.to_string().contains(&hex(&root_key.to_bytes())),
            "a refusal never prints key material: {mismatch}"
        );
    }

    #[test]
    fn every_subkey_refusal_has_its_closed_code() {
        let dir = crate::test_support::TempDir::new("control-codes");
        let root_key = root().verifying_key();
        let base = config(dir.as_ref(), 3, 3);
        let code = |error: ControlConfigError| error.code();

        // Missing seed file: key unreadable.
        let mut missing_seed = base.clone();
        missing_seed.subkey.key_file = dir.join("absent.seed");
        let error = missing_seed
            .load_subkey(&root_key, 3, NOW)
            .err()
            .expect("a missing seed refuses");
        assert_eq!(code(error), "subkey_key_unreadable");

        // Malformed seed: bad secret.
        let malformed_seed = write_private(dir.as_ref(), "malformed.seed", "not-a-seed");
        let mut bad_seed = base.clone();
        bad_seed.subkey.key_file = malformed_seed;
        assert_eq!(
            code(
                bad_seed
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("bad seed")
            ),
            "subkey_bad_secret"
        );

        // Missing certificate file: cert unreadable.
        let mut missing_cert = base.clone();
        missing_cert.subkey.certificate_file = dir.join("absent.cert.json");
        assert_eq!(
            code(
                missing_cert
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("a missing certificate refuses")
            ),
            "subkey_cert_unreadable"
        );

        // Malformed certificate JSON: not a certificate this role can read.
        let malformed_cert = write_private(dir.as_ref(), "malformed.cert.json", "{");
        let mut bad_cert = base.clone();
        bad_cert.subkey.certificate_file = malformed_cert;
        assert_eq!(
            code(
                bad_cert
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("a malformed certificate refuses")
            ),
            "subkey_cert_unreadable"
        );

        // Chain failures: foreign root, revoked floor, epoch mismatch and expiry.
        let foreign = sign_subkey(
            &SigningKey::from_bytes(&[0x53; 32]),
            3,
            &subkey().verifying_key(),
            NOW - 1_000,
        );
        let foreign_file = write_private(
            dir.as_ref(),
            "foreign.cert.json",
            &serde_json::to_string(&foreign.to_value()).expect("serializes"),
        );
        let mut foreign_config = base.clone();
        foreign_config.subkey.certificate_file = foreign_file;
        assert_eq!(
            code(
                foreign_config
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("a foreign chain refuses")
            ),
            "subkey_chain_invalid"
        );
        let mut high_floor = base.clone();
        high_floor.subkey.min_epoch = 4;
        assert_eq!(
            code(
                high_floor
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("the floor revokes the epoch")
            ),
            "subkey_chain_invalid"
        );
        assert_eq!(
            code(
                base.load_subkey(&root_key, 4, NOW)
                    .err()
                    .expect("the certificate epoch must match the workspace epoch")
            ),
            "subkey_chain_invalid"
        );
        let expired = sign_subkey(
            &root(),
            3,
            &subkey().verifying_key(),
            NOW - summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1,
        );
        let expired_file = write_private(
            dir.as_ref(),
            "expired.cert.json",
            &serde_json::to_string(&expired.to_value()).expect("serializes"),
        );
        let mut expired_config = base.clone();
        expired_config.subkey.certificate_file = expired_file;
        assert_eq!(
            code(
                expired_config
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("an expired certificate refuses")
            ),
            "subkey_chain_invalid"
        );

        // Seed does not match the certificate's key.
        let other_seed = write_private(dir.as_ref(), "other.seed", &hex(&[0x54; 32]));
        let mut mismatch = base.clone();
        mismatch.subkey.key_file = other_seed;
        assert_eq!(
            code(
                mismatch
                    .load_subkey(&root_key, 3, NOW)
                    .err()
                    .expect("the seed must be the certificate's key")
            ),
            "subkey_key_mismatch"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let loose = base.clone();
            std::fs::set_permissions(
                &loose.subkey.key_file,
                std::fs::Permissions::from_mode(0o644),
            )
            .expect("mode");
            assert_eq!(
                code(
                    loose
                        .load_subkey(&root_key, 3, NOW)
                        .err()
                        .expect("mode 0600")
                ),
                "subkey_permissions"
            );
        }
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
