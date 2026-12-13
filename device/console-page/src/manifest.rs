//! The signed page-directory manifest (C2, design B5 ruling 2026-12-13).
//!
//! A directory page is served only after this chain verifies, in order:
//! the pinned workspace root signed the epoch subkey certificate, the
//! subkey signed the manifest, and every listed file hashes to its manifest
//! entry. The root key itself never lives in this crate — only its public
//! half is pinned here ([`PageTrust`]) — so the page role still holds no
//! secret. The embedded page is the bootstrap trust root only: a configured
//! directory that fails verification is an error, never a silent fallback
//! to the embedded bytes (the same contract [`super::StaticPage::with_page_dir`]
//! always kept for unreadable directories).
//!
//! Revocation (B1): the root issues a new epoch subkey to rotate; devices
//! carry a minimum accepted epoch ([`PageTrust::min_epoch`]) and refuse any
//! older subkey, so a compromised subkey is revoked by raising the floor.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

/// The directory file holding the subkey certificate (root-signed).
pub const SUBKEY_FILE: &str = "page-subkey.json";
/// The directory file holding the page manifest (subkey-signed).
pub const MANIFEST_FILE: &str = "page-manifest.json";
/// The page every directory must list and serve.
pub const INDEX_FILE: &str = "index.html";

/// The deployment env naming the revocation floor, shared by the device
/// entry door and the console page host so both read one spelling: the
/// lowest epoch subkey a door still serves directory pages from.
pub const MIN_EPOCH_ENV: &str = "SUMMRISE_PAGE_MANIFEST_MIN_EPOCH";

/// The revocation floor as one pure decision: a decimal epoch, else 0
/// (nothing revoked) — a malformed deployment value revokes nothing rather
/// than bricking the door, and the signed chain still gates every file.
pub fn min_epoch_from_env_value(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// What a serving door pins: the workspace root public key and the epoch
/// floor. `min_epoch` is the revocation lever — a subkey from an older epoch
/// is refused however valid its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageTrust {
    /// The root public key the device pins at build/enroll time.
    pub root_public_key: [u8; 32],
    /// The lowest subkey epoch this door accepts.
    pub min_epoch: u64,
}

/// One file the manifest vouches for, by directory-relative path and the
/// lowercase hex of its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManifestFile {
    /// Directory-relative path (`index.html`, `icon.png`, `assets/x.png`).
    pub path: String,
    /// Lowercase hex SHA-256 of the file bytes.
    pub sha256: String,
}

/// The subkey certificate: root signature over one epoch's subkey.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubkeyCert {
    /// The epoch this subkey belongs to.
    pub epoch: u64,
    /// The subkey public key, 64 lowercase hex chars.
    pub public_key: String,
    /// Root signature (128 lowercase hex chars) over [`subkey_canonical`].
    pub signature: String,
}

/// The signed page manifest.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageManifest {
    /// The page build this manifest describes.
    pub version: String,
    /// When the manifest was issued, unix milliseconds.
    pub issued_at_ms: u64,
    /// The epoch whose subkey signed it; must equal the certificate's.
    pub epoch: u64,
    /// Every file the door may serve from the directory.
    pub files: Vec<ManifestFile>,
    /// Subkey signature (128 lowercase hex chars) over [`manifest_canonical`].
    pub signature: String,
}

/// Why a directory page was refused. Closed set; no variant is a fallback.
#[derive(Debug)]
pub enum ManifestError {
    /// A required file could not be read.
    Io(std::io::Error),
    /// A JSON document did not parse into its shape.
    BadJson,
    /// A hex field was not the expected lowercase hex of the expected length.
    BadHex,
    /// The subkey certificate's root signature did not verify.
    BadSubkeySignature,
    /// The manifest's subkey signature did not verify.
    BadManifestSignature,
    /// The subkey epoch is below the door's revocation floor.
    RevokedEpoch { epoch: u64, min_epoch: u64 },
    /// The manifest names a different epoch than the certificate.
    EpochMismatch {
        manifest_epoch: u64,
        subkey_epoch: u64,
    },
    /// A listed path is absolute, escapes the directory, or is malformed.
    BadPath { path: String },
    /// The manifest does not list `index.html`.
    MissingIndex,
    /// A listed file's bytes do not hash to its manifest entry.
    HashMismatch { path: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Io(e) => write!(f, "page directory unreadable: {e}"),
            ManifestError::BadJson => write!(f, "page manifest document malformed"),
            ManifestError::BadHex => write!(f, "page manifest hex field malformed"),
            ManifestError::BadSubkeySignature => {
                write!(f, "page subkey certificate signature invalid")
            }
            ManifestError::BadManifestSignature => write!(f, "page manifest signature invalid"),
            ManifestError::RevokedEpoch { epoch, min_epoch } => {
                write!(
                    f,
                    "page subkey epoch {epoch} is revoked (floor {min_epoch})"
                )
            }
            ManifestError::EpochMismatch {
                manifest_epoch,
                subkey_epoch,
            } => write!(
                f,
                "page manifest epoch {manifest_epoch} != subkey epoch {subkey_epoch}"
            ),
            ManifestError::BadPath { path } => write!(f, "page manifest path not servable: {path}"),
            ManifestError::MissingIndex => write!(f, "page manifest does not list {INDEX_FILE}"),
            ManifestError::HashMismatch { path } => write!(f, "page file {path} hash mismatch"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl From<std::io::Error> for ManifestError {
    fn from(error: std::io::Error) -> Self {
        ManifestError::Io(error)
    }
}

impl From<ManifestError> for std::io::Error {
    fn from(error: ManifestError) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
    }
}

/// A directory that verified: the manifest, plus each listed file's path.
#[derive(Debug, Clone)]
pub struct VerifiedPage {
    /// The manifest that vouched for these files.
    pub manifest: PageManifest,
    files: BTreeMap<String, PathBuf>,
}

impl VerifiedPage {
    /// The absolute path of a listed file, if the manifest lists it.
    pub fn listed_path(&self, rel: &str) -> Option<&Path> {
        self.files.get(rel).map(PathBuf::as_path)
    }
}

/// Lowercase hex SHA-256 of `bytes` — the manifest's file digest spelling.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// The subkey certificate's canonical message: domain line, epoch, key.
pub fn subkey_canonical(epoch: u64, public_key_hex: &str) -> String {
    format!("summrise-page-subkey-v1\n{epoch}\n{public_key_hex}")
}

/// The manifest's canonical message: header facts, then per file (sorted by
/// path) its path and digest on fixed lines, so a signature covers exactly
/// the bytes a verifier reconstructs.
pub fn manifest_canonical(
    version: &str,
    issued_at_ms: u64,
    epoch: u64,
    files: &[ManifestFile],
) -> String {
    let mut sorted: Vec<&ManifestFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut message = format!("summrise-page-manifest-v1\n{version}\n{issued_at_ms}\n{epoch}");
    for file in sorted {
        message.push('\n');
        message.push_str(&file.path);
        message.push('\n');
        message.push_str(&file.sha256);
    }
    message
}

/// Sign a subkey certificate with the root key (producer side; tests and the
/// release tooling share this one spelling).
pub fn sign_subkey(root: &SigningKey, epoch: u64, subkey_public_key: &VerifyingKey) -> SubkeyCert {
    let public_key = hex_encode(&subkey_public_key.to_bytes());
    let signature = root_sign(root, subkey_canonical(epoch, &public_key).as_bytes());
    SubkeyCert {
        epoch,
        public_key,
        signature,
    }
}

/// Sign a manifest with an epoch subkey (producer side).
pub fn sign_manifest(
    subkey: &SigningKey,
    version: &str,
    issued_at_ms: u64,
    epoch: u64,
    mut files: Vec<ManifestFile>,
) -> PageManifest {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let signature = root_sign(
        subkey,
        manifest_canonical(version, issued_at_ms, epoch, &files).as_bytes(),
    );
    PageManifest {
        version: version.to_owned(),
        issued_at_ms,
        epoch,
        files,
        signature,
    }
}

fn root_sign(key: &SigningKey, message: &[u8]) -> String {
    use ed25519_dalek::Signer;
    hex_encode(&key.sign(message).to_bytes())
}

fn verify_hex_signature(public_key: [u8; 32], signature_hex: &str, message: &[u8]) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(&public_key) else {
        return false;
    };
    let Some(sig_bytes) = decode_hex::<64>(signature_hex) else {
        return false;
    };
    let signature = Signature::from_bytes(&sig_bytes);
    key.verify(message, &signature).is_ok()
}

/// Verify a page directory against `trust` and return what may be served.
///
/// Order is load-bearing: root signature, epoch floor, manifest signature,
/// then per-file hashes — no file byte is trusted before the chain that
/// names it verifies.
pub fn verify_page_dir(dir: &Path, trust: &PageTrust) -> Result<VerifiedPage, ManifestError> {
    let subkey: SubkeyCert = read_json(&dir.join(SUBKEY_FILE))?;
    let subkey_key_bytes = decode_hex::<32>(&subkey.public_key).ok_or(ManifestError::BadHex)?;
    if !verify_hex_signature(
        trust.root_public_key,
        &subkey.signature,
        subkey_canonical(subkey.epoch, &subkey.public_key).as_bytes(),
    ) {
        return Err(ManifestError::BadSubkeySignature);
    }
    if subkey.epoch < trust.min_epoch {
        return Err(ManifestError::RevokedEpoch {
            epoch: subkey.epoch,
            min_epoch: trust.min_epoch,
        });
    }
    let manifest: PageManifest = read_json(&dir.join(MANIFEST_FILE))?;
    if manifest.epoch != subkey.epoch {
        return Err(ManifestError::EpochMismatch {
            manifest_epoch: manifest.epoch,
            subkey_epoch: subkey.epoch,
        });
    }
    if !verify_hex_signature(
        subkey_key_bytes,
        &manifest.signature,
        manifest_canonical(
            &manifest.version,
            manifest.issued_at_ms,
            manifest.epoch,
            &manifest.files,
        )
        .as_bytes(),
    ) {
        return Err(ManifestError::BadManifestSignature);
    }
    if !manifest.files.iter().any(|f| f.path == INDEX_FILE) {
        return Err(ManifestError::MissingIndex);
    }
    let mut verified = BTreeMap::new();
    for file in &manifest.files {
        validate_path(&file.path)?;
        if decode_hex::<32>(&file.sha256).is_none() {
            return Err(ManifestError::BadHex);
        }
        let abs = dir.join(&file.path);
        let bytes = std::fs::read(&abs)?;
        if sha256_hex(&bytes) != file.sha256 {
            return Err(ManifestError::HashMismatch {
                path: file.path.clone(),
            });
        }
        verified.insert(file.path.clone(), abs);
    }
    Ok(VerifiedPage {
        manifest,
        files: verified,
    })
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ManifestError> {
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|_| ManifestError::BadJson)
}

fn validate_path(path: &str) -> Result<(), ManifestError> {
    let bad = || ManifestError::BadPath {
        path: path.to_owned(),
    };
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(bad());
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(bad());
        }
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let bytes = text.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    fn val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (val(bytes[2 * i])? << 4) | val(bytes[2 * i + 1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> (SigningKey, SigningKey) {
        (
            SigningKey::from_bytes(&[7u8; 32]),
            SigningKey::from_bytes(&[9u8; 32]),
        )
    }

    fn fixture_dir(label: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-page-manifest-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture dir");
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).expect("fixture file");
        }
        dir
    }

    fn write_chain(dir: &Path, root: &SigningKey, subkey: &SigningKey, epoch: u64) {
        let cert = sign_subkey(root, epoch, &subkey.verifying_key());
        std::fs::write(
            dir.join(SUBKEY_FILE),
            serde_json::to_string(&cert).expect("cert json"),
        )
        .expect("write cert");
    }

    fn write_manifest(dir: &Path, subkey: &SigningKey, epoch: u64, names: &[&str]) {
        let mut files = Vec::new();
        for name in names {
            let bytes = std::fs::read(dir.join(name)).expect("listed file");
            files.push(ManifestFile {
                path: (*name).to_owned(),
                sha256: sha256_hex(&bytes),
            });
        }
        let manifest = sign_manifest(subkey, "9.9.9", 1_700_000_000_000, epoch, files);
        std::fs::write(
            dir.join(MANIFEST_FILE),
            serde_json::to_string(&manifest).expect("manifest json"),
        )
        .expect("write manifest");
    }

    fn trust(root: &SigningKey, min_epoch: u64) -> PageTrust {
        PageTrust {
            root_public_key: root.verifying_key().to_bytes(),
            min_epoch,
        }
    }

    #[test]
    fn the_revocation_floor_is_a_decimal_epoch_else_zero() {
        assert_eq!(min_epoch_from_env_value(Some("3")), 3);
        assert_eq!(min_epoch_from_env_value(Some(" 7 ")), 7);
        assert_eq!(min_epoch_from_env_value(Some("0")), 0);
        for off in [None, Some(""), Some("x"), Some("-1"), Some("1.5")] {
            assert_eq!(
                min_epoch_from_env_value(off),
                0,
                "{off:?} is not a decimal epoch"
            );
        }
    }

    #[test]
    fn a_signed_chain_verifies_and_lists_files() {
        let (root, subkey) = keys();
        let dir = fixture_dir("good", &[("index.html", b"PAGE"), ("icon.png", b"ICON")]);
        write_chain(&dir, &root, &subkey, 3);
        write_manifest(&dir, &subkey, 3, &["index.html", "icon.png"]);

        let verified = verify_page_dir(&dir, &trust(&root, 0)).expect("chain verifies");
        assert_eq!(verified.manifest.epoch, 3);
        assert!(verified.listed_path("index.html").is_some());
        assert!(verified.listed_path("other.txt").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tampered_file_is_refused() {
        let (root, subkey) = keys();
        let dir = fixture_dir("tamper", &[("index.html", b"PAGE")]);
        write_chain(&dir, &root, &subkey, 1);
        write_manifest(&dir, &subkey, 1, &["index.html"]);
        std::fs::write(dir.join("index.html"), b"EVIL").expect("tamper");

        let err = verify_page_dir(&dir, &trust(&root, 0)).expect_err("tamper refused");
        assert!(matches!(err, ManifestError::HashMismatch { .. }), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_subkey_signature_is_refused() {
        let (root, subkey) = keys();
        let other_root = SigningKey::from_bytes(&[11u8; 32]);
        let dir = fixture_dir("badroot", &[("index.html", b"PAGE")]);
        write_chain(&dir, &other_root, &subkey, 1);
        write_manifest(&dir, &subkey, 1, &["index.html"]);

        let err = verify_page_dir(&dir, &trust(&root, 0)).expect_err("bad root refused");
        assert!(matches!(err, ManifestError::BadSubkeySignature), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_revoked_epoch_is_refused_below_the_floor() {
        let (root, subkey) = keys();
        let dir = fixture_dir("revoked", &[("index.html", b"PAGE")]);
        write_chain(&dir, &root, &subkey, 2);
        write_manifest(&dir, &subkey, 2, &["index.html"]);

        let err = verify_page_dir(&dir, &trust(&root, 3)).expect_err("revoked refused");
        assert!(
            matches!(
                err,
                ManifestError::RevokedEpoch {
                    epoch: 2,
                    min_epoch: 3
                }
            ),
            "{err}"
        );
        // The same chain at the floor itself is current, not revoked.
        assert!(verify_page_dir(&dir, &trust(&root, 2)).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_epoch_must_match_the_subkey_epoch() {
        let (root, subkey) = keys();
        let dir = fixture_dir("mismatch", &[("index.html", b"PAGE")]);
        write_chain(&dir, &root, &subkey, 4);
        write_manifest(&dir, &subkey, 5, &["index.html"]);

        let err = verify_page_dir(&dir, &trust(&root, 0)).expect_err("mismatch refused");
        assert!(
            matches!(
                err,
                ManifestError::EpochMismatch {
                    manifest_epoch: 5,
                    subkey_epoch: 4
                }
            ),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_escaping_path_is_refused_even_when_signed() {
        let (root, subkey) = keys();
        let dir = fixture_dir("escape", &[("index.html", b"PAGE")]);
        write_chain(&dir, &root, &subkey, 1);
        let manifest = sign_manifest(
            &subkey,
            "9.9.9",
            1,
            1,
            vec![
                ManifestFile {
                    path: "index.html".to_owned(),
                    sha256: sha256_hex(b"PAGE"),
                },
                ManifestFile {
                    path: "../outside".to_owned(),
                    sha256: sha256_hex(b"X"),
                },
            ],
        );
        std::fs::write(
            dir.join(MANIFEST_FILE),
            serde_json::to_string(&manifest).expect("manifest json"),
        )
        .expect("write manifest");

        let err = verify_page_dir(&dir, &trust(&root, 0)).expect_err("escape refused");
        assert!(matches!(err, ManifestError::BadPath { .. }), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
