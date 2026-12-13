//! The stager: verify a release manifest and its artifact, and only then put them on disk.
//!
//! The security order (plain version, known channel, signature over
//! `"{version}\n{channel}\n{sha256}"`, artifact digest, `minVersion`) lives in [`stage`];
//! the layout — a bare staged pair or a directory under `versions/` — decides the
//! destination. A refused update leaves the filesystem as it was.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use summrise_core::manifest::{Manifest, Version};

use super::shared::{hex_decode, sha256_hex, verify_manifest_signature, write_atomic};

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

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    use summrise_launch::{verify_signature as launcher_verify, Sidecar as LauncherSidecar};

    use super::super::{shared::hex_encode, swap_request_path};
    use crate::test_support::TempDir;
    use crate::update::fixtures::{manifest_for, signing_key};

    fn paths(dir: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
        let install = dir.join("install");
        (
            install.clone(),
            staged_exe_path(&install),
            staged_sidecar_path(&install),
        )
    }

    fn assert_nothing_staged(dir: &TempDir, staged: &Path, sidecar: &Path) {
        assert!(!staged.exists(), "no artifact may be staged on a refusal");
        assert!(!sidecar.exists(), "no sidecar may be written on a refusal");
        assert!(
            !dir.join("install").exists(),
            "a refusal must not even create the install directory"
        );
    }

    #[test]
    fn a_valid_artifact_is_staged_and_its_sidecar_verifies_in_the_launcher() {
        let dir = TempDir::new("stage-valid");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

        stage(bytes, &manifest, &key.verifying_key(), &install).expect("a valid release stages");

        assert_eq!(fs::read(&staged).expect("the artifact is readable"), bytes);
        let sidecar: LauncherSidecar =
            serde_json::from_slice(&fs::read(&sidecar_path).expect("the sidecar is readable"))
                .expect("the launcher's Sidecar reads what the stager wrote");
        assert_eq!(sidecar.version, "2.0.3");
        assert_eq!(sidecar.channel, "stable");
        assert_eq!(sidecar.sha256, manifest.sha256);
        assert_eq!(sidecar.signature, manifest.signature);
        assert_eq!(
            launcher_verify(&sidecar, &key.verifying_key()),
            Ok(()),
            "the launcher must accept the sidecar the stager wrote"
        );
    }

    #[test]
    fn a_bad_signature_stages_nothing() {
        let dir = TempDir::new("stage-bad-signature");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let mut manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
        manifest.signature = "00".repeat(64);

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Signature)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn a_sha_mismatch_stages_nothing() {
        let dir = TempDir::new("stage-bad-sha");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

        let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    /// A mismatch must not move the pointer the launcher boots from: the refusal happens before the
    /// supervisor is asked, so `current.txt` still names the version that is serving.
    #[test]
    fn a_sha_mismatch_leaves_the_current_pointer_alone() {
        let dir = TempDir::new("stage-bad-sha-pointer");
        let (install, staged, sidecar_path) = paths(&dir);
        fs::create_dir_all(install.join("versions").join("0.3.292"))
            .expect("the versioned layout exists");
        fs::write(install.join(CURRENT_POINTER), "0.3.292").expect("the old pointer is written");
        let key = signing_key();
        let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

        let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
        assert_eq!(
            fs::read_to_string(install.join(CURRENT_POINTER)).expect("read the pointer"),
            "0.3.292",
            "a refused pair must leave the pointer naming the serving version"
        );
        assert!(!staged.exists(), "no artifact may be staged on a refusal");
        assert!(
            !sidecar_path.exists(),
            "no sidecar may be written on a refusal"
        );
    }

    #[test]
    fn a_version_below_min_version_is_refused() {
        let dir = TempDir::new("stage-min-version");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.2", "stable", bytes, &key, "2.0.3");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Version)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn a_version_equal_to_min_version_is_allowed() {
        let dir = TempDir::new("stage-min-equal");
        let (install, _, _) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.3");

        stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("minVersion is the oldest version allowed, not the newest refused");
    }

    #[test]
    fn a_malformed_min_version_is_refused() {
        let dir = TempDir::new("stage-min-shape");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Version)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn a_version_that_escapes_the_install_is_a_path_error() {
        let key = signing_key();
        let bytes = b"the release bytes";

        for (index, version) in [
            "../evil",
            "..\\evil",
            "2.0.3/evil",
            "2.0.3\\evil",
            "2.0.3..evil",
            "..",
        ]
        .into_iter()
        .enumerate()
        {
            let dir = TempDir::new(&format!("stage-path-{index}"));
            let (install, staged, sidecar_path) = paths(&dir);
            let manifest = manifest_for(version, "stable", bytes, &key, "0.0.1");

            let result = stage(bytes, &manifest, &key.verifying_key(), &install);

            assert!(
                matches!(result, Err(StageError::Path)),
                "{version:?} must be a Path refusal, got {result:?}"
            );
            assert_nothing_staged(&dir, &staged, &sidecar_path);
        }
    }

    #[test]
    fn a_version_that_is_not_a_plain_x_y_z_is_a_path_error() {
        let key = signing_key();
        let bytes = b"the release bytes";

        for (index, version) in [
            "", "2", "2.0", "2.0.3.4", "v2.0.3", "+2.0.3", "2.0.x", "2.0.-1", " 2.0.3", "2.0.3 ",
        ]
        .into_iter()
        .enumerate()
        {
            let dir = TempDir::new(&format!("stage-shape-{index}"));
            let (install, staged, sidecar_path) = paths(&dir);
            let manifest = manifest_for(version, "stable", bytes, &key, "0.0.1");

            let result = stage(bytes, &manifest, &key.verifying_key(), &install);

            assert!(
                matches!(result, Err(StageError::Path)),
                "{version:?} must be a Path refusal, got {result:?}"
            );
            assert_nothing_staged(&dir, &staged, &sidecar_path);
        }
    }

    #[test]
    fn a_prerelease_version_is_refused_in_phase_1() {
        let dir = TempDir::new("stage-prerelease");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3-rc.1", "canary", bytes, &key, "2.0.0");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::Path)),
            "phase 1 is strict x.y.z, got {result:?}"
        );
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn an_unknown_channel_is_refused() {
        let key = signing_key();
        let bytes = b"the release bytes";

        for (index, channel) in ["beta", "stable ", "STABLE", ""].into_iter().enumerate() {
            let dir = TempDir::new(&format!("stage-channel-{index}"));
            let (install, staged, sidecar_path) = paths(&dir);
            let manifest = manifest_for("2.0.3", channel, bytes, &key, "2.0.0");

            let result = stage(bytes, &manifest, &key.verifying_key(), &install);

            assert!(
                matches!(result, Err(StageError::Channel)),
                "{channel:?} must be a Channel refusal, got {result:?}"
            );
            assert_nothing_staged(&dir, &staged, &sidecar_path);
        }
    }

    #[test]
    fn the_channel_is_part_of_the_signature() {
        let dir = TempDir::new("stage-channel-signature");
        let (install, staged, sidecar_path) = paths(&dir);
        let key = signing_key();
        let bytes = b"the release bytes";
        let mut manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
        // Both channels are valid; only the signed one may be accepted.
        manifest.channel = "canary".to_owned();

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::Signature)),
            "moving a release between valid channels must break the signature: {result:?}"
        );
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn the_signature_is_checked_before_the_digest_and_the_version() {
        let key = signing_key();

        // A forged signature wins over a wrong digest and a below-minimum version: the signature is
        // the gate, and the order is what makes the error honest.
        let dir = TempDir::new("stage-order-signature");
        let (install, staged, sidecar_path) = paths(&dir);
        let mut manifest = manifest_for("2.0.2", "stable", b"expected", &key, "9.9.9");
        manifest.signature = "00".repeat(64);
        let result = stage(b"tampered", &manifest, &key.verifying_key(), &install);
        assert!(matches!(result, Err(StageError::Signature)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);

        // A genuine signature over a digest that does not match the bytes wins over the version:
        // the bytes are verified before the version policy is consulted.
        let dir = TempDir::new("stage-order-sha");
        let (install, staged, sidecar_path) = paths(&dir);
        let manifest = manifest_for("2.0.2", "stable", b"expected", &key, "9.9.9");
        let result = stage(b"tampered", &manifest, &key.verifying_key(), &install);
        assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }

    #[test]
    fn staging_overwrites_a_previous_pair() {
        let dir = TempDir::new("stage-overwrite");
        let (install, staged, sidecar_path) = paths(&dir);
        fs::create_dir_all(staged.parent().expect("the staged path has a parent"))
            .expect("the fixture directory is creatable");
        fs::write(&staged, b"an older artifact").expect("the old artifact is writable");
        fs::write(&sidecar_path, b"{\"version\":\"1.0.0\"}").expect("the old sidecar is writable");
        let key = signing_key();
        let bytes = b"the new artifact";
        let manifest = manifest_for("2.0.4", "canary", bytes, &key, "2.0.0");

        stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("a valid release replaces the pair");

        assert_eq!(fs::read(&staged).expect("the artifact is readable"), bytes);
        let sidecar: LauncherSidecar =
            serde_json::from_slice(&fs::read(&sidecar_path).expect("the sidecar is readable"))
                .expect("the replacement is a launcher sidecar");
        assert_eq!(sidecar.version, "2.0.4");
        assert_eq!(sidecar.channel, "canary");
    }

    #[test]
    fn staging_writes_only_the_canonical_pair_under_the_install() {
        let dir = TempDir::new("stage-paths-not-an-input");
        let install = dir.join("install");
        // The artifact lives nowhere near the install: `stage` reads it, and the only writes it can
        // perform are the two names below.
        let artifact = dir.join("download/summrise-device.new.exe");
        fs::create_dir_all(
            artifact
                .parent()
                .expect("the download directory has a parent"),
        )
        .expect("the download directory is creatable");
        let key = signing_key();
        let bytes = b"the downloaded artifact";
        fs::write(&artifact, bytes).expect("the fixture artifact is writable");
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

        stage(bytes, &manifest, &key.verifying_key(), &install).expect("a valid release stages");

        let mut names: Vec<String> = fs::read_dir(&install)
            .expect("the install exists after a successful stage")
            .map(|entry| {
                entry
                    .expect("the install entry is readable")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            [STAGED_EXE.to_owned(), STAGED_SIDECAR.to_owned()],
            "the stager may write the staged pair and nothing else"
        );
        assert_eq!(
            fs::read(&artifact).expect("the artifact is still readable"),
            bytes,
            "the source artifact is read, never a destination"
        );
        assert!(
            !swap_request_path(&install).exists(),
            "asking the supervisor to swap is a separate step; a stage is not a swap"
        );
    }

    /// An install whose launcher owns `<install>/current.txt`: the versioned layout.
    fn pointer_install(dir: &TempDir, current: &str) -> PathBuf {
        let install = dir.join("install");
        fs::create_dir_all(&install).expect("the install directory is creatable");
        fs::write(install.join("current.txt"), format!("{current}\n"))
            .expect("the pointer is writable");
        install
    }

    /// The entries of `versions/`, or none when the directory does not exist.
    fn version_names(install: &Path) -> Vec<String> {
        match fs::read_dir(install.join("versions")) {
            Ok(entries) => {
                let mut names: Vec<String> = entries
                    .map(|entry| {
                        entry
                            .expect("the version entry is readable")
                            .file_name()
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect();
                names.sort();
                names
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("cannot list versions/: {error}"),
        }
    }

    #[test]
    fn a_pointer_managed_install_stages_into_a_version_directory() {
        let dir = TempDir::new("stage-versioned");
        let install = pointer_install(&dir, "1.0.0");
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

        let released = stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("a pointer-managed install stages");

        let version_dir = install.join("versions").join("2.0.3");
        assert_eq!(
            fs::read(version_dir.join("summrise-device.exe")).expect("the version exe is readable"),
            bytes,
            "the verified artifact is the version directory's exe"
        );
        let sidecar: LauncherSidecar = serde_json::from_slice(
            &fs::read(version_dir.join("summrise-device.json"))
                .expect("the version sidecar is readable"),
        )
        .expect("the launcher's Sidecar reads what the stager wrote");
        assert_eq!(sidecar.version, "2.0.3");
        assert_eq!(sidecar.sha256, manifest.sha256);
        assert_eq!(
            launcher_verify(&sidecar, &key.verifying_key()),
            Ok(()),
            "the launcher must accept the sidecar the stager wrote"
        );
        assert_eq!(released.version, "2.0.3");
        assert_eq!(released.sha256, manifest.sha256);
        assert!(
            !install.join(STAGED_EXE).exists() && !install.join(STAGED_SIDECAR).exists(),
            "the versioned layout does not write the legacy flat pair"
        );
        assert_eq!(
            fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
            "1.0.0\n",
            "staging is not a switch: the pointer stays where it was"
        );
        assert_eq!(
            version_names(&install),
            ["2.0.3".to_owned()],
            "a completed stage leaves no half-version behind"
        );
    }

    #[test]
    fn a_failed_launcher_copy_does_not_block_a_later_verified_stage() {
        struct NoProbe;
        impl summrise_launch::VersionProbe for NoProbe {
            fn probe(
                &self,
                _: &summrise_launch::Config,
                _: &summrise_launch::Version,
            ) -> Result<(), String> {
                panic!("a failed launcher copy must not reach the health probe");
            }
        }

        let dir = TempDir::new("stage-after-launcher-copy-failure");
        let install = pointer_install(&dir, "1.0.0");
        let key = signing_key();
        let bytes = b"release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
        let old_dir = version_dir(&install, "1.0.0");
        fs::create_dir_all(&old_dir).unwrap();
        fs::write(old_dir.join(APP_EXE), b"the running build").unwrap();
        let old_manifest = manifest_for("1.0.0", "stable", b"the running build", &key, "1.0.0");
        let old_sidecar = LauncherSidecar {
            version: old_manifest.version,
            channel: old_manifest.channel,
            sha256: old_manifest.sha256,
            signature: old_manifest.signature,
        };
        let old_sidecar_path = old_dir.join(VERSION_SIDECAR);
        fs::write(&old_sidecar_path, serde_json::to_vec(&old_sidecar).unwrap()).unwrap();
        fs::write(install.join(CURRENT_POINTER), b"versions/1.0.0\r\n").unwrap();
        let previous = install.join("previous.txt");
        fs::write(&previous, b"0.9.0\n").unwrap();
        let data = install.join("data");
        fs::create_dir_all(&data).unwrap();
        let live_data = data.join("live.bin");
        fs::write(&live_data, b"live data\0sentinel").unwrap();

        let external = dir.join("external");
        fs::create_dir_all(&external).unwrap();
        let source = external.join(APP_EXE);
        let source_sidecar = external.join(VERSION_SIDECAR);
        fs::write(&source, bytes).unwrap();
        let sidecar = LauncherSidecar {
            version: manifest.version.clone(),
            channel: manifest.channel.clone(),
            sha256: manifest.sha256.clone(),
            signature: manifest.signature.clone(),
        };
        fs::write(&source_sidecar, serde_json::to_vec(&sidecar).unwrap()).unwrap();
        let pair = summrise_launch::validate_staged_pair(
            &source,
            &source_sidecar,
            &hex_encode(key.verifying_key().as_bytes()),
        )
        .expect("the external candidate passes genuine launcher validation");
        let sentinels = [
            old_dir.join(APP_EXE),
            old_sidecar_path,
            install.join(CURRENT_POINTER),
            previous,
            live_data,
            source_sidecar,
        ]
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        });
        fs::remove_file(&source).unwrap();
        let config = summrise_launch::Config {
            install: install.clone(),
            data,
            port: 7_737,
        };
        let error = summrise_launch::prepare_version(&config, "2.0.3", &pair, &NoProbe)
            .expect_err("the source disappeared after validation");
        assert!(error.contains("copy"), "{error}");

        // Reach the real verified device stage: a leftover partial directory must not block it.
        let released = stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("a verified download must recover after the launcher copy failed");
        assert_eq!(released.version, "2.0.3");
        assert_eq!(released.sha256, manifest.sha256);
        match released.staged {
            Staged::Version { dir, sidecar } => {
                assert_eq!(dir, version_dir(&install, "2.0.3"));
                assert_eq!(sidecar, version_sidecar_path(&install, "2.0.3"));
                assert_eq!(fs::read(dir.join(APP_EXE)).unwrap(), bytes);
                let staged: LauncherSidecar =
                    serde_json::from_slice(&fs::read(sidecar).unwrap()).unwrap();
                assert_eq!(staged.version, "2.0.3");
                assert_eq!(staged.channel, "stable");
                assert_eq!(staged.sha256, manifest.sha256);
                assert_eq!(staged.signature, manifest.signature);
                assert_eq!(launcher_verify(&staged, &key.verifying_key()), Ok(()));
            }
            other => panic!("expected versioned staging, got {other:?}"),
        }
        assert_eq!(version_names(&install), ["1.0.0", "2.0.3"]);
        for (path, bytes) in &sentinels {
            assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
        }
        assert!(!swap_request_path(&install).exists());
    }

    #[test]
    fn a_second_identical_stage_reuses_the_version_directory() {
        let dir = TempDir::new("stage-versioned-reuse");
        let install = pointer_install(&dir, "1.0.0");
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

        let first = stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("the first stage writes the version");
        let second = stage(bytes, &manifest, &key.verifying_key(), &install)
            .expect("the same bytes may be staged again");

        assert_eq!(
            first, second,
            "the same version and digest is the same staged release"
        );
        assert_eq!(
            version_names(&install),
            ["2.0.3".to_owned()],
            "a re-stage reuses the directory instead of writing a second one"
        );
        assert_eq!(
            fs::read(install.join("versions/2.0.3/summrise-device.exe"))
                .expect("the version exe is readable"),
            bytes
        );
    }

    #[test]
    fn a_refused_download_leaves_no_half_version() {
        let dir = TempDir::new("stage-versioned-bad-sha");
        let install = pointer_install(&dir, "1.0.0");
        let key = signing_key();
        let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

        let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

        assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
        assert!(
            version_names(&install).is_empty(),
            "a refused download writes no version directory at all"
        );
        assert_eq!(
            fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
            "1.0.0\n",
            "a refusal never moves the pointer"
        );
    }

    #[test]
    fn an_existing_version_with_different_bytes_is_never_overwritten() {
        let dir = TempDir::new("stage-versioned-immutable");
        let install = pointer_install(&dir, "1.0.0");
        let key = signing_key();
        let original = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", original, &key, "2.0.0");
        stage(original, &manifest, &key.verifying_key(), &install)
            .expect("the first stage writes the version");

        // The same version rebuilt with different bytes: a valid signature, but not the bytes that
        // are already installed. A version directory may be running, so it is never overwritten.
        let rebuilt = b"the rebuilt bytes";
        let rebuilt_manifest = manifest_for("2.0.3", "stable", rebuilt, &key, "2.0.0");
        let result = stage(rebuilt, &rebuilt_manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::VersionConflict(_))),
            "different bytes at the same version must be refused: {result:?}"
        );
        assert_eq!(
            fs::read(install.join("versions/2.0.3/summrise-device.exe"))
                .expect("the installed version is readable"),
            original,
            "the installed version's bytes are untouched"
        );
        assert_eq!(version_names(&install), ["2.0.3".to_owned()]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_version_directory_is_refused() {
        let dir = TempDir::new("stage-versioned-symlink");
        let install = pointer_install(&dir, "1.0.0");
        let target = dir.join("elsewhere");
        fs::create_dir_all(&target).expect("the link target is creatable");
        fs::create_dir_all(install.join(VERSIONS_DIR)).expect("versions/ is creatable");
        std::os::unix::fs::symlink(&target, install.join("versions").join("2.0.3"))
            .expect("the fixture link is creatable");
        let key = signing_key();
        let bytes = b"the release bytes";
        let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::VersionConflict(_))),
            "a version directory may not be a link to somewhere else: {result:?}"
        );
        assert!(
            !target.join(APP_EXE).exists(),
            "the stager wrote nothing through the link"
        );
    }

    #[test]
    fn a_valid_public_key_parses() {
        let key = signing_key();
        let hex = hex_encode(&key.verifying_key().to_bytes());
        assert_eq!(parse_pubkey(&hex), Ok(key.verifying_key()));
    }

    #[test]
    fn a_malformed_public_key_is_named_as_such() {
        for hex in ["", "zz", "0011", "00", &"0".repeat(63)] {
            assert_eq!(parse_pubkey(hex), Err(KeyError::BadKey), "{hex:?}");
        }
    }

    #[test]
    fn the_placeholder_key_is_refused_by_name_without_panicking() {
        assert_eq!(
            parse_pubkey(PLACEHOLDER_RELEASE_PUBKEY_HEX),
            Err(KeyError::Placeholder),
            "a placeholder build must say so, not report a malformed key"
        );
        assert_eq!(
            parse_pubkey(&PLACEHOLDER_RELEASE_PUBKEY_HEX.to_uppercase()),
            Err(KeyError::Placeholder),
            "the refusal does not depend on hex case"
        );

        match option_env!("SUMMRISE_RELEASE_PUBKEY") {
            None => assert_eq!(
                release_pubkey(),
                Err(KeyError::Placeholder),
                "an unconfigured build fails closed instead of panicking"
            ),
            Some(_) => {
                // The seam test below covers the configured case.
            }
        }
    }

    #[test]
    fn the_build_time_key_seam_is_what_the_binary_embeds() {
        match option_env!("SUMMRISE_RELEASE_PUBKEY") {
            Some(key) => {
                assert_eq!(RELEASE_PUBKEY_HEX, key);
                assert!(release_pubkey().is_ok(), "the configured key parses");
            }
            None => {
                assert_eq!(RELEASE_PUBKEY_HEX, PLACEHOLDER_RELEASE_PUBKEY_HEX);
                assert_eq!(release_pubkey(), Err(KeyError::Placeholder));
            }
        }
    }
}
