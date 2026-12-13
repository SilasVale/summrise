//! The update family: verify a release, and only then put it on disk (design §4.4).
//!
//! [`stage`] is the security property, not an implementation detail: the version is a plain
//! `major.minor.patch`, the channel is one of the two release channels, the manifest's
//! ed25519 signature verifies over `"{version}\n{channel}\n{sha256}"`, the artifact's
//! sha256 is the one the manifest names, and the version is not below `minVersion`. Only
//! after all five pass does anything reach disk — a refused update leaves the filesystem
//! as it was: no artifact, no sidecar, no directory. The layout decides the destination:
//! without `<install>/current.txt` the bare staged pair, with it a directory under
//! `versions/`, built under a temporary name and renamed into place, never over an
//! existing version directory with different bytes.
//!
//! One submodule per concern, every item re-exported below at its `update::` path:
//!
//! - `staging` — the stager above: release keys, the sidecar, [`stage`], version directories.
//! - `swap` — making a staged release current: the supervisor request/result pair
//!   ([`request_swap`], [`await_swap_result`]) and the launcher handoff ([`hand_off`]),
//!   which spells `--install-version` (the version directory) and `--apply` (the staged
//!   file) differently.
//! - `browser_pack` — the managed browser pack: its pin, the fail-closed download gate,
//!   the atomic install under `<install>/browser/current`, and the delivery audit row.
//! - `shared` — what the three share, spelled once: signature verification, atomic
//!   writes, digests and hex, and [`now_ms`].
//!
//! The app binary, the baseline and the launcher's other files are unreachable from here
//! by construction. The launcher re-verifies the sidecar before it installs, so signing
//! the channel into the message means a canary artifact cannot be replayed as a stable one.
//! `fixtures` below stays at `crate::update::fixtures` for the tests that sign manifests.

mod browser_pack;

// Every sibling-module item that was `pub` here stays reachable at its old
// `update::` path; in this binary crate several have no caller outside the
// submodule yet, so the re-export itself is not flagged unused.
#[allow(unused_imports)]
pub use browser_pack::{
    browser_current, browser_pack_matches, ensure_browser_pack, ensure_browser_pack_audited,
    record_browser_pack_delivery, BrowserPackError, BrowserPackPin, BrowserPackState,
    BROWSER_CURRENT, BROWSER_DIR, BROWSER_PACK_EVENT, BROWSER_PACK_EXE, BROWSER_PACK_EXE_BYTES,
    BROWSER_PACK_EXE_SHA256, BROWSER_PACK_ROOT, BROWSER_PACK_URL, BROWSER_PACK_VERSION,
    BROWSER_PACK_ZIP_BYTES, BROWSER_PACK_ZIP_SHA256, PACK_OLD_PREFIX, PACK_STAGE_PREFIX,
};

mod staging;

#[allow(unused_imports)]
pub use staging::{
    launcher_exe, layout, parse_pubkey, release_pubkey, stage, staged_exe_path,
    staged_sidecar_path, version_dir, version_exe, version_sidecar_path, versions_dir, KeyError,
    Layout, Sidecar, StageError, Staged, StagedRelease, APP_EXE, CHANNELS, CURRENT_POINTER,
    LAUNCHER_EXE, PLACEHOLDER_RELEASE_PUBKEY_HEX, RELEASE_PUBKEY_HEX, STAGED_EXE, STAGED_SIDECAR,
    VERSIONS_DIR, VERSION_SIDECAR,
};

mod swap;

#[allow(unused_imports)]
pub use swap::{
    await_swap_result, hand_off, hand_off_with, request_swap, swap_request_path, swap_result_path,
    Handoff, HandoffOptions, Launcher, LauncherCall, LauncherMode, LauncherProcess, ReasonKind,
    SwapOutcome, SwapResult, SWAP_REQUEST, SWAP_RESULT,
};

mod shared;

/// The clock, re-exported so `crate::update::now_ms` keeps its long-standing path.
pub(crate) use shared::now_ms;

/// Test fixtures for a release: one fixed signing key and the manifests it signs.
///
/// `--stage`'s tests need the same fixtures as the stager's, and a second hand-rolled signer would
/// be a second spelling of the signed message — exactly the thing this module exists to keep single.
#[cfg(test)]
pub(crate) mod fixtures {
    use summrise_core::manifest::Manifest;

    use super::shared::{hex_encode, sha256_hex};
    use ed25519_dalek::{Signer, SigningKey};

    /// A fixed seed stands in for the release signing key.
    pub(crate) const TEST_SEED: [u8; 32] = [7u8; 32];

    /// The test signing key.
    pub(crate) fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&TEST_SEED)
    }

    /// A manifest signed over exactly the message the stager verifies.
    pub(crate) fn manifest_for(
        version: &str,
        channel: &str,
        bytes: &[u8],
        key: &SigningKey,
        min_version: &str,
    ) -> Manifest {
        let sha256 = sha256_hex(bytes);
        let message = format!("{version}\n{channel}\n{sha256}");
        let signature = key.sign(message.as_bytes());
        Manifest {
            version: version.to_owned(),
            channel: channel.to_owned(),
            sha256,
            signature: hex_encode(&signature.to_bytes()),
            min_version: min_version.to_owned(),
        }
    }
}
