//! The downloader's bounds and the one override, re-exported at their old `updater::` paths.
//!
//! [`UpdateConfig`] is what a caller (and a test) may tune; [`ReinstallPolicy`] is what the caller
//! remembers about artifacts that failed here. The parent module owns the public paths.

use std::time::Duration;

use summrise_core::RolledBackArtifact;

/// The default cap on the release document's size.
pub const DEFAULT_MAX_DOCUMENT_BYTES: u64 = 1024 * 1024;

/// The default cap on the release artifact's size (the Windows app binary).
pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;

/// The default time allowed to establish the TCP (and TLS) connection.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The default time allowed for one request, body included.
pub const DEFAULT_TOTAL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The default number of redirects one request may follow.
pub const DEFAULT_MAX_REDIRECTS: u8 = 5;

/// The downloader's bounds.
///
/// These are arguments rather than constants so a caller (and a test) can choose a cap or a
/// timeout smaller than the production value; the production values are [`Default`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateConfig {
    /// The largest release document this device will read.
    pub max_document_bytes: u64,
    /// The largest artifact this device will read.
    pub max_artifact_bytes: u64,
    /// How long one connection attempt may take.
    pub connect_timeout: Duration,
    /// How long one request may take, body included.
    pub total_timeout: Duration,
    /// How many redirects one request may follow.
    pub max_redirects: u8,
    /// Accept a plaintext release host: the operator's statement that a tunnel (Tailscale,
    /// WireGuard, an SSH forward) is the transport underneath. It widens the scheme and nothing
    /// else — the document's signature is what makes the bytes trustworthy, not the scheme.
    pub allow_plaintext: bool,
    /// Verify the pinned managed browser pack after staging (present or mismatched).
    ///
    /// The runtime never downloads the pack: the release installer bundles it. This flag only
    /// controls the post-stage verification report; off by default so explicit-key and mock-server
    /// paths stay minimal, and the device's production update paths turn it on explicitly.
    pub deliver_browser_pack: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            total_timeout: DEFAULT_TOTAL_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            allow_plaintext: false,
            deliver_browser_pack: false,
        }
    }
}

/// What this device remembers about artifacts that failed here, and the operator's one override.
///
/// The decision is keyed on the artifact digest, not the version: a rebuilt release with the same
/// version is a different artifact and is allowed. A digest in `rolled_back` is refused before the
/// artifact is downloaded; `force_reinstall` names the one digest an operator has explicitly allowed
/// again after fixing the cause. The caller audits an override; this type only decides.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReinstallPolicy<'a> {
    /// Artifacts the supervisor rolled back on this device, newest last.
    pub rolled_back: &'a [RolledBackArtifact],
    /// The exact digest the operator has allowed to be installed again, if any.
    pub force_reinstall: Option<&'a str>,
}
