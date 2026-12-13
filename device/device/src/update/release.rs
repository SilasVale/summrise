//! The release artifact: its signed facts, the install layout, and the one place a verified
//! release is written.
//!
//! [`stage`] is the only writer. It verifies the manifest and the artifact before touching the
//! disk, and the destination comes from the install root ([`layout`]), never from the manifest.
//! The signature check and the hex decoding it needs live here with it; the digest and the atomic
//! write it shares with the rest of the update module are in [`super::helpers`].

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use summrise_core::manifest::{Manifest, Version};

use super::helpers::{sha256_hex, write_atomic};

/// The staged artifact's file name under the install root.
pub const STAGED_EXE: &str = "summrise-device.new.exe";

/// The staged artifact's sidecar file name under the install root.
pub const STAGED_SIDECAR: &str = "summrise-device.new.json";

/// The app binary's name inside a version directory and under a flat install.
pub const APP_EXE: &str = "summrise-device.exe";

/// The signed sidecar's name inside a version directory.
pub const VERSION_SIDECAR: &str = "summrise-device.json";

/// `<install>/versions` — one directory per release, none of them mutable once named.
pub const VERSIONS_DIR: &str = "versions";

/// `<install>/current.txt` — the pointer that makes an install versioned.
pub const CURRENT_POINTER: &str = "current.txt";

/// The stable launcher beside the app; the updater asks it to install a version.
pub const LAUNCHER_EXE: &str = "summrise-launch.exe";

/// The request file the supervisor polls (fix design F1).
pub const SWAP_REQUEST: &str = "swap.request.json";

/// The result file the supervisor writes (fix design F1).
pub const SWAP_RESULT: &str = "swap.result.json";

/// The placeholder that ships when no release key was configured at build time.
///
/// All-zero is not a point anybody signs with: [`parse_pubkey`] refuses it by name
/// ([`KeyError::Placeholder`]), so a phase-1 build fails closed before it verifies anything. This is
/// the same seam as `summrise-launch`'s `SUMMRISE_LAUNCHER_PUBKEY`.
pub const PLACEHOLDER_RELEASE_PUBKEY_HEX: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// The release public key, embedded at build time from `SUMMRISE_RELEASE_PUBKEY`.
///
/// The seam is **compile-time**, never a runtime override: a key that the environment of a running
/// service could replace would make the signature check optional. Without the variable the
/// placeholder ships and every staging attempt refuses by name.
pub const RELEASE_PUBKEY_HEX: &str = match option_env!("SUMMRISE_RELEASE_PUBKEY") {
    Some(key) => key,
    None => PLACEHOLDER_RELEASE_PUBKEY_HEX,
};

/// The channels a phase-1 release may name (design §4.4).
pub const CHANNELS: [&str; 2] = ["stable", "canary"];

/// The signed facts the launcher re-verifies, as a file beside the staged artifact.
///
/// This is deliberately the same shape as `summrise_launch::Sidecar`: the stager is the writer and
/// the launcher is the reader, and the wire contract between two binaries is worth a dev-dependency
/// test. `channel` is part of the sidecar because it is part of the signed message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    /// The release version, e.g. `2.0.3`.
    pub version: String,
    /// The release channel the signature was made for, e.g. `stable`.
    pub channel: String,
    /// Lower-hex SHA-256 of the artifact.
    pub sha256: String,
    /// Lower-hex ed25519 signature over `"{version}\n{channel}\n{sha256}"`.
    pub signature: String,
}

/// Why the compile-time release key cannot be used.
///
/// This is separate from [`StageError`] because a `VerifyingKey` cannot represent the placeholder:
/// the refusal has to happen when the key is parsed, before [`stage`] is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyError {
    /// The build carries the all-zero placeholder, so no release can be trusted.
    Placeholder,
    /// The configured key is not 32 bytes of hex.
    BadKey,
}

/// Why an update was refused, or could not be staged.
#[derive(Debug)]
pub enum StageError {
    /// The ed25519 signature over `"{version}\n{channel}\n{sha256}"` does not verify.
    Signature,
    /// The artifact's sha256 is not the manifest's.
    Sha,
    /// The version is below `minVersion`, or `minVersion` is not a version.
    Version,
    /// The manifest's channel is not one of [`CHANNELS`].
    Channel,
    /// The version is not a safe, plain `major.minor.patch` name.
    Path,
    /// A version directory already exists, and its bytes are not this release.
    VersionConflict(String),
    /// The artifact the launcher reads is not on disk, so there is nothing to hand over.
    MissingArtifact(PathBuf),
    /// The launcher ran and did not install the version; `reason` is what it said.
    Launcher {
        /// The process's exit code, when it exited on its own.
        code: Option<i32>,
        /// The launcher's own sentence, already prefixed by it.
        reason: String,
    },
    /// The staged artifact, sidecar, request or result could not be written or read.
    Io(io::Error),
    /// The supervisor did not answer the request in time; the stage itself succeeded.
    NoResult(String),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyError::Placeholder => write!(
                f,
                "the device was built with the phase-1 placeholder release key (set \
                 SUMMRISE_RELEASE_PUBKEY at build time to trust releases)"
            ),
            KeyError::BadKey => write!(f, "the release public key is not 32 bytes of hex"),
        }
    }
}

impl std::error::Error for KeyError {}

impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StageError::Signature => write!(f, "the release signature does not verify"),
            StageError::Sha => write!(f, "the artifact does not hash to the manifest's sha256"),
            StageError::Version => write!(
                f,
                "the release is below the manifest's minVersion, or minVersion is not a version"
            ),
            StageError::Channel => write!(f, "the manifest names an unknown release channel"),
            StageError::Path => write!(f, "the release version is not a plain major.minor.patch"),
            StageError::VersionConflict(detail) => write!(f, "{detail}"),
            StageError::MissingArtifact(path) => write!(
                f,
                "the staged artifact {} is missing or is not a regular file; the version directory \
                 holds nothing to hand the launcher",
                path.display()
            ),
            StageError::Launcher { code, reason } => match code {
                Some(code) => write!(
                    f,
                    "the launcher refused the version (exit {code}): {reason}"
                ),
                None => write!(f, "the launcher refused the version: {reason}"),
            },
            StageError::Io(error) => write!(f, "could not stage the update: {error}"),
            StageError::NoResult(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for StageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StageError::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for StageError {
    fn from(error: io::Error) -> Self {
        StageError::Io(error)
    }
}

/// Parse a release public key from its lower- or upper-hex form.
///
/// The placeholder is refused by name rather than left to fail as a bad curve point: "this build
/// cannot trust releases" and "this key is malformed" have different fixes, and a reader must be
/// able to tell them apart.
pub fn parse_pubkey(hex: &str) -> Result<VerifyingKey, KeyError> {
    if hex.eq_ignore_ascii_case(PLACEHOLDER_RELEASE_PUBKEY_HEX) {
        return Err(KeyError::Placeholder);
    }
    let bytes = hex_decode(hex).ok_or(KeyError::BadKey)?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| KeyError::BadKey)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| KeyError::BadKey)
}

/// The embedded release key, through the same parse as a test key.
pub fn release_pubkey() -> Result<VerifyingKey, KeyError> {
    parse_pubkey(RELEASE_PUBKEY_HEX)
}

/// Which of the two layouts an install uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// No `<install>/current.txt`: the flat pair plus `swap.request.json` (pre-versioned).
    Legacy,
    /// `<install>/current.txt` exists: one immutable directory per release under `versions/`.
    Versioned,
}

/// Detect the layout by the one file that distinguishes them.
///
/// A pointer that exists but cannot be inspected is still not absent: the launcher refuses the
/// legacy swap unless the pointer is missing, so treating a permission error as "legacy" would pick
/// the one path the launcher will not run. The error makes this a versioned install; the launcher
/// then reports the pointer's own problem.
pub fn layout(install: &Path) -> Layout {
    match fs::metadata(install.join(CURRENT_POINTER)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Layout::Legacy,
        _ => Layout::Versioned,
    }
}

/// Where a successful [`stage`] put the verified pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Staged {
    /// The pre-versioned pair beside the install's flat app: what the supervisor polls for.
    Pair {
        /// `<install>/summrise-device.new.exe`.
        exe: PathBuf,
        /// `<install>/summrise-device.new.json`.
        sidecar: PathBuf,
    },
    /// One release's immutable directory, named by `<install>/current.txt` once installed.
    Version {
        /// `<install>/versions/<version>`.
        dir: PathBuf,
        /// `<install>/versions/<version>/summrise-device.json`.
        sidecar: PathBuf,
    },
}

/// The release facts a successful stage produced, and the handoff needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedRelease {
    /// The version the signed manifest names.
    pub version: String,
    /// The digest the signed manifest names (as written, lower- or upper-hex).
    pub sha256: String,
    /// The files the release was written to, which decide how it is handed to the launcher.
    pub staged: Staged,
}

impl StagedRelease {
    /// A release already staged as the legacy pair under `install`.
    ///
    /// A caller that did not run [`stage`] itself (a test fixture, or a durable fact read from disk)
    /// can still name the pair the supervisor consumes without inventing a version directory.
    #[cfg(test)]
    pub fn pair(install: &Path, version: impl Into<String>, sha256: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            sha256: sha256.into(),
            staged: Staged::Pair {
                exe: staged_exe_path(install),
                sidecar: staged_sidecar_path(install),
            },
        }
    }
}

/// Verify a release and, only if every check passes, write it where this install boots from.
///
/// The destination is **not an argument** (fix design F3): both paths are derived from `install`,
/// and [`layout`] chooses between the flat pair and `versions/<version>/`. The artifact bytes are
/// held in memory: the caller has already downloaded them and bounded their size. On any refusal
/// the filesystem is untouched. A version directory is built under a temporary sibling and renamed
/// into place only after both files are written, so no refusal or crash leaves a half-version.
pub fn stage(
    bytes: &[u8],
    manifest: &Manifest,
    pubkey: &VerifyingKey,
    install: &Path,
) -> Result<StagedRelease, StageError> {
    // 1. The version is a plain x.y.z and cannot name a path. This runs before the signature so a
    //    hostile version string never reaches a path join, however this function grows. The signer
    //    uses the same predicate, so it cannot emit a version this step will refuse.
    if !summrise_release::version_is_plain(&manifest.version) {
        return Err(StageError::Path);
    }

    // 2. The channel is one of the release channels. It is signed, but a signed unknown channel is
    //    still a manifest this build must not act on.
    if !CHANNELS.contains(&manifest.channel.as_str()) {
        return Err(StageError::Channel);
    }

    // 3. The signature covers all three facts, so a release cannot be moved between versions or
    //    channels after it was signed.
    verify_manifest_signature(manifest, pubkey)?;

    // 4. The bytes are what the signed manifest names.
    if !sha256_hex(bytes).eq_ignore_ascii_case(&manifest.sha256) {
        return Err(StageError::Sha);
    }

    // 5. The version policy is applied last: a signed artifact is genuine even when it is too old,
    //    and the refusal should say that rather than claim a forgery.
    let version = Version::parse(&manifest.version).map_err(|_| StageError::Path)?;
    let min_version = Version::parse(&manifest.min_version).map_err(|_| StageError::Version)?;
    if version < min_version {
        return Err(StageError::Version);
    }

    let sidecar_value = Sidecar {
        version: manifest.version.clone(),
        channel: manifest.channel.clone(),
        sha256: manifest.sha256.clone(),
        signature: manifest.signature.clone(),
    };
    let sidecar_json = serde_json::to_vec(&sidecar_value)
        .map_err(|error| StageError::Io(io::Error::other(error)))?;

    // All checks have passed. The layout decides where: a version directory is built whole and
    // renamed into place; the legacy pair is written staged first and sidecar last, because the
    // sidecar's presence is what marks a complete pair.
    let staged = match layout(install) {
        Layout::Legacy => {
            write_atomic(&staged_exe_path(install), bytes)?;
            write_atomic(&staged_sidecar_path(install), &sidecar_json)?;
            Staged::Pair {
                exe: staged_exe_path(install),
                sidecar: staged_sidecar_path(install),
            }
        }
        Layout::Versioned => stage_version(install, &manifest.version, bytes, &sidecar_json)?,
    };
    Ok(StagedRelease {
        version: manifest.version.clone(),
        sha256: manifest.sha256.clone(),
        staged,
    })
}

/// `<install>/versions` — the parent of every version directory.
pub fn versions_dir(install: &Path) -> PathBuf {
    install.join(VERSIONS_DIR)
}

/// `<install>/versions/<name>` — one release's directory.
pub fn version_dir(install: &Path, name: &str) -> PathBuf {
    versions_dir(install).join(name)
}

/// `<install>/versions/<name>/summrise-device.exe`.
pub fn version_exe(install: &Path, name: &str) -> PathBuf {
    version_dir(install, name).join(APP_EXE)
}

/// `<install>/versions/<name>/summrise-device.json`.
pub fn version_sidecar_path(install: &Path, name: &str) -> PathBuf {
    version_dir(install, name).join(VERSION_SIDECAR)
}

/// `<install>/summrise-launch.exe` — the stable launcher the handoff runs.
pub fn launcher_exe(install: &Path) -> PathBuf {
    install.join(LAUNCHER_EXE)
}

/// Put the verified pair into an immutable version directory, or reuse one that is already there.
///
/// The directory is built under a random temporary sibling and renamed into place once both files
/// are written: a refused download never reaches this function, and a write that fails leaves no
/// `versions/<version>/` behind. An existing directory is reused only when its bytes are this
/// release's; different bytes are refused, because a version directory may be running.
fn stage_version(
    install: &Path,
    name: &str,
    bytes: &[u8],
    sidecar_json: &[u8],
) -> Result<Staged, StageError> {
    let versions = versions_dir(install);
    let dir = version_dir(install, name);
    let exe = version_exe(install, name);
    let sidecar = version_sidecar_path(install, name);

    // A version directory is a real directory here. A symbolic link with this name would make the
    // sidecar write land wherever it points, which is a second destination the stager must not have.
    match fs::symlink_metadata(&dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(StageError::VersionConflict(format!(
                "{} is a symbolic link; refusing to write a version through it",
                dir.display()
            )));
        }
        Ok(_) => return reuse_version(name, &dir, &exe, &sidecar, bytes, sidecar_json),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(StageError::Io(error)),
    }

    fs::create_dir_all(&versions)?;
    let temporary = crate::fsutil::create_new_dir(&dir)?;
    let built = (|| -> io::Result<()> {
        write_atomic(&temporary.join(APP_EXE), bytes)?;
        write_atomic(&temporary.join(VERSION_SIDECAR), sidecar_json)?;
        fs::rename(&temporary, &dir)
    })();
    match built {
        Ok(()) => Ok(Staged::Version { dir, sidecar }),
        Err(error) => {
            let _ = fs::remove_dir_all(&temporary);
            // Another stager may have named the version between the check and the rename. The
            // winner's directory is immutable like ours, so reuse it only if it holds our bytes.
            if error.kind() == io::ErrorKind::AlreadyExists && dir.exists() {
                return reuse_version(name, &dir, &exe, &sidecar, bytes, sidecar_json);
            }
            Err(StageError::Io(error))
        }
    }
}

/// Reuse `<install>/versions/<name>` when it already holds exactly this release.
fn reuse_version(
    name: &str,
    dir: &Path,
    exe: &Path,
    sidecar: &Path,
    bytes: &[u8],
    sidecar_json: &[u8],
) -> Result<Staged, StageError> {
    if !dir.is_dir() {
        return Err(StageError::VersionConflict(format!(
            "{} exists and is not a version directory; refusing to write through it",
            dir.display()
        )));
    }

    match fs::read(exe) {
        Ok(existing) if existing == bytes => {}
        Ok(_) => {
            return Err(StageError::VersionConflict(format!(
                "version {name:?} is already staged at {} with different bytes; refusing to \
                 overwrite an immutable version directory",
                dir.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(StageError::VersionConflict(format!(
                "version {name:?} exists at {} without its app binary; refusing to write into an \
                 incomplete version directory",
                dir.display()
            )));
        }
        Err(error) => return Err(StageError::Io(error)),
    }

    // The exe is complete, so a missing sidecar is the tail of an interrupted install and may be
    // completed; a sidecar naming another release is a different version and is refused.
    match fs::read(sidecar) {
        Ok(existing) if sidecars_match(&existing, sidecar_json) => {}
        Ok(_) => {
            return Err(StageError::VersionConflict(format!(
                "version {name:?} is already staged at {} with a different sidecar; refusing to \
                 rewrite an immutable version directory",
                dir.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_atomic(sidecar, sidecar_json)?;
        }
        Err(error) => return Err(StageError::Io(error)),
    }
    Ok(Staged::Version {
        dir: dir.to_path_buf(),
        sidecar: sidecar.to_path_buf(),
    })
}

/// Do two sidecars carry the same signed facts? Formatting and key order do not matter.
fn sidecars_match(existing: &[u8], expected: &[u8]) -> bool {
    match (
        serde_json::from_slice::<Sidecar>(existing),
        serde_json::from_slice::<Sidecar>(expected),
    ) {
        (Ok(existing), Ok(expected)) => existing == expected,
        _ => existing == expected,
    }
}

/// `<install>/summrise-device.new.exe` — the one artifact path the stager can write.
pub fn staged_exe_path(install: &Path) -> PathBuf {
    install.join(STAGED_EXE)
}

/// `<install>/summrise-device.new.json` — the sidecar beside [`staged_exe_path`].
pub fn staged_sidecar_path(install: &Path) -> PathBuf {
    install.join(STAGED_SIDECAR)
}

/// Verify the manifest's signature over exactly `"{version}\n{channel}\n{sha256}"`.
fn verify_manifest_signature(manifest: &Manifest, pubkey: &VerifyingKey) -> Result<(), StageError> {
    let bytes = hex_decode(&manifest.signature)
        .filter(|bytes| bytes.len() == 64)
        .ok_or(StageError::Signature)?;
    let signature = Signature::from_slice(&bytes).map_err(|_| StageError::Signature)?;
    let message = format!(
        "{}\n{}\n{}",
        manifest.version, manifest.channel, manifest.sha256
    );
    pubkey
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| StageError::Signature)
}

/// Decode a hex string; `None` for an odd length, non-ASCII or a non-hex character.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        bytes.push((high * 16 + low) as u8);
    }
    Some(bytes)
}
