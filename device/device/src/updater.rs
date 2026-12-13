//! The device downloader: one signed document, one signed revocation list, one bounded artifact,
//! the existing stager.
//!
//! A device is told where the release document lives; it does not trust that address to be honest.
//! The document is parsed, its ed25519 signature is verified against the embedded release key, its
//! revocation list is fetched and verified, the channel and version policy is applied, and only then
//! is the artifact fetched. The artifact's sha256 is checked against the signed digest before
//! [`crate::update::stage`] sees the bytes, so a body that does not match the document never reaches
//! the canonical staged pair.
//!
//! All three bodies are bounded while they are read, not after: a response that is larger than its
//! cap is refused as soon as the next chunk would cross it. The same client, and therefore the same
//! connect and total timeouts, serves the document, the list and the artifact. A URL is fetched over
//! `https` unless its host is loopback, and a redirect must stay on the original request's host and
//! scheme: a TLS origin cannot hand the fetch to a plain-http or foreign host, and the chain is
//! capped by [`UpdateConfig::max_redirects`].

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use reqwest::{Client, Url};
use summrise_core::manifest::Manifest;
use summrise_core::RolledBackArtifact;
use summrise_release::{Channel, ReleaseDocument, ReleaseError, RevocationError};

use crate::update::{self, StageError, StagedRelease};

mod http;

use http::{build_client, build_pack_client, fetch_revocations, get_body, sibling_revocations_url};

/// Re-exported so `crate::updater::http_url` keeps its path (the CLI validates user URLs through it).
pub(crate) use http::http_url;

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
    /// Deliver the pinned managed browser pack when the update leaves `browser/current` missing.
    ///
    /// Off by default so explicit-key and mock-server paths never reach the pack host; the device's
    /// production update paths turn it on explicitly.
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

/// Why a release could not be downloaded or staged.
#[derive(Debug)]
pub enum UpdateError {
    /// The document URL or the artifact URL is not an absolute http(s) URL.
    InvalidUrl(String),
    /// The build's embedded release key cannot verify anything (a placeholder or malformed key).
    Key(update::KeyError),
    /// The HTTP request failed: DNS, connect, TLS, the total timeout, or an interrupted body.
    Http(reqwest::Error),
    /// The server answered 404 for the document, the artifact, or the revocation list.
    NotFound(String),
    /// The server answered a status outside 2xx (404 is [`UpdateError::NotFound`]; a revocation
    /// list's 403 is treated as absence by `is_missing_revocations`).
    Status {
        /// The URL that answered.
        url: String,
        /// The status code, as a number.
        status: u16,
    },
    /// A redirect chain was longer than [`UpdateConfig::max_redirects`].
    TooManyRedirects(u8),
    /// A redirect pointed at a scheme other than the one the request started on.
    RedirectScheme(String),
    /// A redirect pointed at a host other than the one the request started on.
    RedirectHost {
        /// The host the request started on.
        from: String,
        /// The host the redirect named.
        to: String,
    },
    /// The release document was larger than [`UpdateConfig::max_document_bytes`].
    DocumentTooLarge(u64),
    /// The artifact was larger than [`UpdateConfig::max_artifact_bytes`].
    ArtifactTooLarge(u64),
    /// The managed browser pack was larger than its pinned size.
    BrowserPackTooLarge(u64),
    /// The document is not JSON this build can read.
    Parse(serde_json::Error),
    /// The document's signature, or a signed fact's shape, is invalid.
    Verify(ReleaseError),
    /// The signed document is genuine but this device must not install it.
    Refused(ReleaseError),
    /// The revocations list was larger than the document's byte cap.
    RevocationsTooLarge(u64),
    /// The revocations list at its URL is not JSON this build can read.
    RevocationsParse(serde_json::Error),
    /// The revocations list is genuine but unusable: its signature, shape or age is wrong.
    Revocations(RevocationError),
    /// The signed list withdraws exactly this release.
    Revoked {
        /// The withdrawn version.
        version: String,
        /// The withdrawn artifact digest the document names.
        sha256: String,
        /// Why the list withdraws it, when the operator wrote one.
        reason: Option<String>,
    },
    /// This exact artifact rolled back on this device; an operator must override it by digest.
    RolledBack {
        /// The version the failed artifact claimed.
        version: String,
        /// The digest the document names (and the failed artifact had).
        sha256: String,
        /// Millisecond Unix time the supervisor answered the rollback.
        at_ms: u64,
    },
    /// The artifact body does not hash to the digest the document signed.
    Sha {
        /// The signed digest the body failed to match.
        expected: String,
    },
    /// The verified artifact could not be staged (usually an I/O failure).
    Stage(StageError),
    /// The running executable has no directory to stage beside.
    Io(io::Error),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::InvalidUrl(url) => write!(
                f,
                "the release URL {url:?} is not an absolute http or https URL"
            ),
            UpdateError::Key(error) => write!(f, "refusing the update: {error}"),
            UpdateError::Http(error) => write!(f, "the release could not be fetched: {error}"),
            UpdateError::NotFound(url) => write!(f, "the release was not found at {url} (404)"),
            UpdateError::Status { url, status } => {
                write!(f, "the release URL {url} answered HTTP {status}")
            }
            UpdateError::TooManyRedirects(max) => {
                write!(f, "the release URL redirected more than {max} times")
            }
            UpdateError::RedirectScheme(scheme) => write!(
                f,
                "the release URL redirected to the {scheme:?} scheme, not the scheme it started on"
            ),
            UpdateError::RedirectHost { from, to } => write!(
                f,
                "the release URL redirected from host {from} to a different host {to}"
            ),
            UpdateError::DocumentTooLarge(limit) => write!(
                f,
                "the release document is larger than the {limit}-byte cap"
            ),
            UpdateError::ArtifactTooLarge(limit) => {
                write!(
                    f,
                    "the release artifact is larger than the {limit}-byte cap"
                )
            }
            UpdateError::BrowserPackTooLarge(limit) => {
                write!(
                    f,
                    "the browser pack is larger than its pinned {limit} bytes"
                )
            }
            UpdateError::Parse(error) => write!(f, "the release document is not readable: {error}"),
            UpdateError::Verify(error) => write!(f, "the release document was refused: {error}"),
            UpdateError::Refused(error) => write!(f, "this device refuses the release: {error}"),
            UpdateError::RevocationsTooLarge(limit) => write!(
                f,
                "the revocations list is larger than the {limit}-byte cap"
            ),
            UpdateError::RevocationsParse(error) => {
                write!(f, "the revocations list is not readable: {error}")
            }
            UpdateError::Revocations(error) => {
                write!(f, "the revocations list was refused: {error}")
            }
            UpdateError::Revoked {
                version,
                sha256,
                reason,
            } => {
                let reason = reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("no reason given");
                write!(
                    f,
                    "the release {version} (sha256 {sha256}) is revoked: {reason}"
                )
            }
            UpdateError::RolledBack {
                version,
                sha256,
                at_ms,
            } => write!(
                f,
                "the release {version} (sha256 {sha256}) rolled back on this device at {}; \
                 install it again only with --force-reinstall {sha256} after fixing the cause",
                crate::store::format_utc(at_ms / 1_000)
            ),
            UpdateError::Sha { expected } => {
                write!(
                    f,
                    "the artifact does not hash to the signed sha256 {expected}"
                )
            }
            UpdateError::Stage(error) => write!(f, "the release could not be staged: {error}"),
            UpdateError::Io(error) => write!(f, "the install directory is unknown: {error}"),
        }
    }
}

impl std::error::Error for UpdateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            UpdateError::Key(error) => Some(error),
            UpdateError::Http(error) => Some(error),
            UpdateError::Parse(error) => Some(error),
            UpdateError::Verify(error) | UpdateError::Refused(error) => Some(error),
            UpdateError::RevocationsParse(error) => Some(error),
            UpdateError::Revocations(error) => Some(error),
            UpdateError::Stage(error) => Some(error),
            UpdateError::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// The install root a [`check_update`] call stages in: the directory the running app's install owns.
///
/// This is the same rule the hidden `--stage` mode uses when `--install` is absent. A flat install
/// starts the app from `<install>/summrise-device.exe`, so the executable's directory is the root.
/// A versioned install starts it from `<install>/versions/<name>/summrise-device.exe`, one level
/// below the root the pointer belongs to; the pointer's presence is what proves the parent is the
/// install and not just a directory that happens to be called `versions`.
pub(crate) fn install_root() -> Result<PathBuf, UpdateError> {
    let exe = std::env::current_exe().map_err(UpdateError::Io)?;
    let dir = exe.parent().ok_or_else(|| {
        UpdateError::Io(io::Error::other(
            "the running executable has no parent directory",
        ))
    })?;
    Ok(install_root_of(dir))
}

/// [`install_root`] for one executable's directory, without reading this process's own path.
pub(crate) fn install_root_of(dir: &Path) -> PathBuf {
    let versioned = dir
        .parent()
        .filter(|versions| versions.file_name().is_some_and(|name| name == "versions"))
        .and_then(Path::parent)
        .filter(|install| install.join(crate::update::CURRENT_POINTER).is_file());
    versioned
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.to_path_buf())
}

/// The one bounded HTTP fetcher for the pinned browser pack.
///
/// Staging and the post-swap re-check share this type, so both use the same timeouts and the same
/// cap while the body is read. It is only built when `deliver_browser_pack` is enabled: explicit-key
/// and mock update paths never reach the pack host.
#[derive(Clone)]
pub struct BrowserPackFetcher {
    client: Client,
}

impl BrowserPackFetcher {
    /// Build a fetcher from the update's transport bounds.
    pub fn new(cfg: &UpdateConfig) -> Result<Self, UpdateError> {
        Ok(Self {
            client: build_pack_client(cfg)?,
        })
    }

    /// A test-only seam: no request is made until [`Self::fetch`] is called.
    #[cfg(test)]
    pub(crate) fn from_client(client: Client) -> Self {
        Self { client }
    }

    /// Download the pinned zip, bounded by its pinned size.
    pub async fn fetch(&self, pin: update::BrowserPackPin) -> Result<Vec<u8>, String> {
        let url =
            Url::parse(&pin.url).map_err(|error| format!("invalid pinned pack URL: {error}"))?;
        get_body(
            &self.client,
            &url,
            pin.zip_bytes,
            UpdateError::BrowserPackTooLarge,
        )
        .await
        .map_err(|error| error.to_string())
    }
}

/// What one completed check decided.
///
/// "Nothing to do" is an answer, not an error: the document verified, and it names the release this
/// device already runs. The caller reports `up_to_date <version>` and exits 0 without asking the
/// launcher to install anything, so re-running a check is a safe no-op.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    /// The document names the installed version. Nothing was fetched beyond the document and
    /// nothing on disk changed.
    UpToDate,
    /// The artifact is staged where the install's layout boots from, and the handoff is next.
    Staged(StagedRelease),
}

/// Fetch, verify and stage the release document at `url`.
///
/// The install root is the directory the running app lives in ([`install_root`]); the release key
/// is the build's embedded key ([`crate::update::release_pubkey`]). This is the production entry
/// point; [`check_update_with`] is its explicit-key, explicit-install half.
pub async fn check_update(
    url: &str,
    revocations_url: Option<&str>,
    channel: Channel,
    installed: &str,
    cfg: &UpdateConfig,
    policy: ReinstallPolicy<'_>,
) -> Result<CheckOutcome, UpdateError> {
    let pubkey = update::release_pubkey().map_err(UpdateError::Key)?;
    let install = install_root()?;
    check_update_with(
        url,
        revocations_url,
        channel,
        installed,
        &install,
        cfg,
        policy,
        &pubkey,
    )
    .await
}

/// The testable and CLI half of [`check_update`]: the install root and the key are arguments.
///
/// `revocations_url` is the operator's `--revocations`; when it is `None` the list is the sibling
/// `revocations.json` of the document's **artifactUrl** directory. The artifact is the thing a
/// release publishes, so its directory is where the release's own withdrawal notice belongs; a
/// document may live on a console or metadata host that never sees the artifact bytes. The explicit
/// URL exists for the case where the list must live on a third host.
#[allow(clippy::too_many_arguments)] // the update's seams: URL, list, channel, version, install, bounds, policy, key
pub(crate) async fn check_update_with(
    url: &str,
    revocations_url: Option<&str>,
    channel: Channel,
    installed: &str,
    install: &Path,
    cfg: &UpdateConfig,
    policy: ReinstallPolicy<'_>,
    pubkey: &VerifyingKey,
) -> Result<CheckOutcome, UpdateError> {
    let client = build_client(cfg)?;
    let document_url = http_url(url, cfg.allow_plaintext)?;
    let explicit_list_url = revocations_url
        .map(|url| http_url(url, cfg.allow_plaintext))
        .transpose()?;
    let document_bytes = get_body(
        &client,
        &document_url,
        cfg.max_document_bytes,
        UpdateError::DocumentTooLarge,
    )
    .await?;
    let document: ReleaseDocument =
        serde_json::from_slice(&document_bytes).map_err(UpdateError::Parse)?;

    // The signature proves who signed the release; the channel and version policy decides whether
    // this device is its audience. Both are settled before the artifact is requested, so a forged
    // or wrong-channel document costs one small GET and no bandwidth.
    summrise_release::verify(&document, pubkey).map_err(UpdateError::Verify)?;

    // The revocation list is checked before the policy answer and before the artifact download: a
    // withdrawn release must not be staged even if it is newer than the installed version, and a
    // malformed list found at its URL is a hard failure rather than "nothing revoked". A 404 and a
    // 403 both mean the list does not exist (a bucket that refuses GET on an absent key answers
    // 403); every other status and every parse error refuses the update.
    let list_url = match explicit_list_url {
        Some(url) => url,
        None => sibling_revocations_url(&document.artifact_url, cfg.allow_plaintext)?,
    };
    if let Some(list) = fetch_revocations(&client, &list_url, cfg, pubkey).await? {
        if let Some(entry) = list.revoked_release(&document.version, &document.sha256) {
            return Err(UpdateError::Revoked {
                version: document.version.clone(),
                sha256: document.sha256.clone(),
                reason: entry.reason.clone(),
            });
        }
    }

    match summrise_release::select(&document, channel, installed).map_err(UpdateError::Refused)? {
        summrise_release::Selection::UpToDate => return Ok(CheckOutcome::UpToDate),
        summrise_release::Selection::Update => {}
    }

    // The artifact-level safeguard: this exact build failed here once, so a retry is refused before
    // the body is downloaded. The digest, not the version, is the identity — a rebuilt release with
    // the same version is a different artifact. `--force-reinstall <sha256>` names the one digest an
    // operator has explicitly allowed again.
    if let Some(artifact) = policy
        .rolled_back
        .iter()
        .find(|artifact| artifact.sha256.eq_ignore_ascii_case(&document.sha256))
    {
        let forced = policy
            .force_reinstall
            .is_some_and(|sha256| sha256.eq_ignore_ascii_case(&document.sha256));
        if !forced {
            return Err(UpdateError::RolledBack {
                version: artifact.version.clone(),
                sha256: document.sha256.clone(),
                at_ms: artifact.at_ms,
            });
        }
    }

    let artifact_url = http_url(&document.artifact_url, cfg.allow_plaintext)?;
    let artifact = get_body(
        &client,
        &artifact_url,
        cfg.max_artifact_bytes,
        UpdateError::ArtifactTooLarge,
    )
    .await?;
    let digest = summrise_release::sha256_hex(&artifact);
    if !digest.eq_ignore_ascii_case(&document.sha256) {
        return Err(UpdateError::Sha {
            expected: document.sha256.clone(),
        });
    }

    let staged = update::stage(&artifact, &manifest_of(&document), pubkey, install)
        .map_err(UpdateError::Stage)?;

    // Option B: the exe/json swap cannot create a browser. Only a device whose pinned pack is
    // absent or wrong downloads it, verifies the pinned size + sha256, and swaps it in atomically.
    // A failure is reported, never hidden, and never makes the staged exe/install a lie.
    if cfg.deliver_browser_pack {
        let pin = update::BrowserPackPin::default();
        let fetcher = BrowserPackFetcher::new(cfg)?;
        let state = update::ensure_browser_pack(install, pin, move |pin| {
            let fetcher = fetcher.clone();
            async move { fetcher.fetch(pin).await }
        })
        .await;
        eprintln!("summrise-device: managed browser pack: {state:?}");
    }

    Ok(CheckOutcome::Staged(staged))
}

/// The stager's view of a verified document.
///
/// The stager verifies the older three-part message, so it receives `artifactSignature`, not the
/// policy signature `verify` checked above.
fn manifest_of(document: &ReleaseDocument) -> Manifest {
    Manifest {
        version: document.version.clone(),
        channel: document.channel.as_str().to_owned(),
        sha256: document.sha256.clone(),
        signature: document.artifact_signature.clone(),
        min_version: document.min_version.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::Ordering;

    use axum::http::StatusCode;
    use axum::{routing::get, Json, Router};
    use ed25519_dalek::SigningKey;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    use summrise_release::sign::{sign_document, SignRequest};
    use summrise_release::{RevocationError, Revocations, MAX_REVOCATIONS_AGE_MS};
    use tokio::net::TcpListener;

    /// The pinned pack's registry redirects to a CDN host; the digest gate makes that safe.
    #[tokio::test]
    async fn browser_pack_fetcher_refuses_an_invalid_pinned_url() {
        let fetcher = BrowserPackFetcher::from_client(reqwest::Client::new());
        let pin = update::BrowserPackPin {
            url: "not a url".to_owned(),
            ..Default::default()
        };
        let error = fetcher
            .fetch(pin)
            .await
            .expect_err("an invalid pinned URL must be refused");
        assert!(error.contains("invalid pinned pack URL"), "{error}");
    }

    use crate::test_support::{serve_release, TempDir};
    use crate::update::fixtures::TEST_SEED;

    use super::*;

    /// A signed revocation list from literal `(version, sha256, reason)` entries.
    fn revocation_list(
        key: &SigningKey,
        issued_at_ms: u64,
        entries: &[(&str, &str, Option<&str>)],
    ) -> Revocations {
        let revoked = entries
            .iter()
            .map(
                |(version, sha256, reason)| summrise_release::RevokedRelease {
                    version: (*version).to_owned(),
                    sha256: (*sha256).to_owned(),
                    reason: reason.map(str::to_owned),
                },
            )
            .collect();
        Revocations::sign(key, issued_at_ms, revoked).expect("the fixture list signs")
    }

    /// How the fixture answers the revocations route.
    enum ListFixture {
        /// No route at all, so the server answers 404.
        Absent,
        /// A 200 with these bytes.
        Body { path: String, bytes: Vec<u8> },
        /// A non-success status with no body (403 for an absent bucket key, 500 for a broken host).
        Status { path: String, status: StatusCode },
    }

    /// Serve one document, its artifact, and a revocations route described by `list`.
    ///
    /// The artifact URL is `{base}/artifact`, so the list's sibling default is
    /// `{base}/revocations.json`; a test can place it elsewhere and pass the explicit URL instead.
    async fn serve_release_with_list(
        key: &SigningKey,
        version: &str,
        channel: Channel,
        min_version: &str,
        artifact: Vec<u8>,
        list: ListFixture,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let artifact_url = format!("{base}/artifact");
        let document = sign_document(
            key,
            &artifact,
            &SignRequest {
                version,
                channel,
                artifact_url: &artifact_url,
                min_version,
                issued_at_ms: summrise_release::now_ms(),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let hits = Arc::new(AtomicUsize::new(0));
        let handler_hits = Arc::clone(&hits);
        let app = Router::new()
            .route(
                "/release.json",
                get(move || {
                    let document = document.clone();
                    async move { Json(document) }
                }),
            )
            .route(
                "/artifact",
                get(move || {
                    handler_hits.fetch_add(1, Ordering::SeqCst);
                    let artifact = artifact.clone();
                    async move { artifact }
                }),
            );
        let app = match list {
            ListFixture::Body { path, bytes } => app.route(
                &path,
                get(move || {
                    let bytes = bytes.clone();
                    async move { bytes }
                }),
            ),
            ListFixture::Status { path, status } => {
                app.route(&path, get(move || async move { status }))
            }
            ListFixture::Absent => app,
        };
        let _handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (base, hits)
    }

    // Not covered: a real connect or total timeout. Exercising either costs its configured wall
    // time, and the brief's test list did not include one; the builder calls in `build_client` are
    // the only unsampled lines.

    /// Serve one document and nothing else; the artifact URL can point anywhere.
    async fn serve_document(document: ReleaseDocument) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let app = Router::new().route(
            "/release.json",
            get(move || {
                let document = document.clone();
                async move { Json(document) }
            }),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("{base}/release.json"), handle)
    }

    /// Stream a chunked body larger than any cap, one chunk at a time, and report how many body
    /// bytes the server actually wrote before the client closed the connection.
    ///
    /// The pause between chunks is what makes the count meaningful: a client that reads the whole
    /// body lets the server write all of it, while a client that refuses at the cap closes the
    /// socket and the next write fails long before `total` is reached.
    #[tokio::test]
    async fn a_valid_document_and_artifact_are_staged() {
        let dir = TempDir::new("check-update-valid");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the release artifact".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact.clone()).await;

        let outcome = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("a valid release is staged");
        let CheckOutcome::Staged(staged) = outcome else {
            panic!("a newer release must stage, not report up to date: {outcome:?}");
        };

        assert_eq!(staged.version, "2.0.3");
        assert_eq!(staged.sha256, summrise_release::sha256_hex(&artifact));
        assert_eq!(
            fs::read(install.join(update::STAGED_EXE)).expect("the artifact is staged"),
            artifact
        );
        let sidecar: summrise_launch::Sidecar = serde_json::from_slice(
            &fs::read(install.join(update::STAGED_SIDECAR)).expect("the sidecar is staged"),
        )
        .expect("the sidecar is the launcher's type");
        assert_eq!(sidecar.version, staged.version);
        assert_eq!(sidecar.sha256, staged.sha256);
        assert_eq!(sidecar.channel, "stable");
        assert_eq!(
            server.artifact_hits.load(Ordering::SeqCst),
            1,
            "one artifact download, after the document verified"
        );
    }

    #[tokio::test]
    async fn a_bad_signature_is_refused_before_the_artifact_is_fetched() {
        let dir = TempDir::new("check-update-bad-signature");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let artifact = b"the release artifact".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact).await;

        let result = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &other.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::Verify(ReleaseError::Signature))),
            "{result:?}"
        );
        assert_eq!(
            server.artifact_hits.load(Ordering::SeqCst),
            0,
            "a document that does not verify must not cause an artifact download"
        );
        assert!(
            !install.exists(),
            "a refused update must not create the install directory"
        );
    }

    #[tokio::test]
    async fn an_expired_document_is_refused_before_the_artifact_is_fetched() {
        let dir = TempDir::new("check-update-expired");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let document = sign_document(
            &key,
            b"the release artifact",
            &SignRequest {
                version: "2.0.3",
                channel: Channel::Stable,
                artifact_url: "https://example.test/summrise-device.exe",
                min_version: "2.0.0",
                issued_at_ms: summrise_release::now_ms()
                    .saturating_sub(summrise_release::MAX_ISSUED_AGE_MS + 1),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let (document_url, server) = serve_document(document).await;

        let result = check_update_with(
            &document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(UpdateError::Verify(ReleaseError::Expired { .. }))
            ),
            "{result:?}"
        );
        assert!(!install.exists());
        server.abort();
    }

    #[tokio::test]
    async fn a_missing_document_is_not_found() {
        let dir = TempDir::new("check-update-404");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let app = Router::new().route(
            "/missing",
            get(|| async { axum::http::StatusCode::NOT_FOUND }),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let url = format!("{base}/missing");

        let result = check_update_with(
            &url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::NotFound(ref missing)) if missing == &url),
            "{result:?}"
        );
        assert!(!install.exists());
        handle.abort();
    }

    #[tokio::test]
    async fn a_stable_device_refuses_a_canary_document() {
        let dir = TempDir::new("check-update-canary");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the canary artifact".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Canary, "2.0.0", artifact).await;

        let result = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::Refused(ReleaseError::Channel))),
            "{result:?}"
        );
        assert_eq!(
            server.artifact_hits.load(Ordering::SeqCst),
            0,
            "the channel is decided before the artifact is downloaded"
        );
        assert!(!install.exists());
    }

    #[tokio::test]
    async fn a_downgrade_is_refused_before_the_artifact_is_fetched() {
        let dir = TempDir::new("check-update-downgrade");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"an older release".to_vec();
        let server = serve_release(&key, "2.0.2", Channel::Stable, "2.0.0", artifact).await;

        let result = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.3",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(UpdateError::Refused(ReleaseError::OlderThanInstalled))
            ),
            "{result:?}"
        );
        assert_eq!(server.artifact_hits.load(Ordering::SeqCst), 0);
        assert!(!install.exists());
    }

    #[tokio::test]
    async fn the_installed_version_is_up_to_date_and_stages_nothing() {
        let dir = TempDir::new("check-update-up-to-date");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the release artifact".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact).await;

        let outcome = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.3",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("the document still verifies; it simply names the installed version");

        assert_eq!(
            outcome,
            CheckOutcome::UpToDate,
            "equal versions are an answer, not a downgrade error"
        );
        assert_eq!(
            server.artifact_hits.load(Ordering::SeqCst),
            0,
            "nothing to do means no artifact download"
        );
        assert!(
            !install.exists(),
            "up to date must not create the install directory"
        );
    }

    #[tokio::test]
    async fn a_body_that_does_not_match_the_signed_digest_is_refused() {
        let dir = TempDir::new("check-update-sha");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let artifact_url = format!("{base}/artifact");
        let document = sign_document(
            &key,
            b"the bytes the document promises",
            &SignRequest {
                version: "2.0.3",
                channel: Channel::Stable,
                artifact_url: &artifact_url,
                min_version: "2.0.0",
                issued_at_ms: summrise_release::now_ms(),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let expected = document.sha256.clone();
        let app = Router::new()
            .route(
                "/release.json",
                get(move || {
                    let document = document.clone();
                    async move { Json(document) }
                }),
            )
            .route("/artifact", get(|| async { b"tampered bytes".to_vec() }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::Sha { expected: ref signed }) if signed == &expected),
            "{result:?}"
        );
        assert!(!install.exists());
        server.abort();
    }

    #[tokio::test]
    async fn a_document_that_is_not_json_is_a_parse_error() {
        let dir = TempDir::new("check-update-parse");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let app = Router::new().route(
            "/release.json",
            get(|| async { "{ not the document this build reads" }),
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(matches!(result, Err(UpdateError::Parse(_))), "{result:?}");
        assert!(!install.exists());
        server.abort();
    }

    /// The artifact-level safeguard: a digest the supervisor rolled back on this device is refused
    /// before the artifact is downloaded, and the refusal names the version and when it failed.
    #[tokio::test]
    async fn a_rolled_back_artifact_is_refused_with_its_version_and_time() {
        let dir = TempDir::new("check-update-rolled-back");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the artifact that failed here".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact.clone()).await;
        let sha256 = summrise_release::sha256_hex(&artifact);
        let policy = ReinstallPolicy {
            rolled_back: &[RolledBackArtifact {
                sha256: sha256.clone(),
                version: "2.0.3".to_owned(),
                at_ms: 1_700_000_000_000,
            }],
            force_reinstall: None,
        };

        let result = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            policy,
            &key.verifying_key(),
        )
        .await;

        match &result {
            Err(UpdateError::RolledBack {
                version,
                at_ms,
                sha256: refused,
            }) => {
                assert_eq!(version, "2.0.3");
                assert_eq!(*at_ms, 1_700_000_000_000);
                assert_eq!(refused, &sha256);
            }
            other => panic!("a rolled-back digest must be a typed refusal: {other:?}"),
        }
        let message = result.expect_err("the result is a refusal").to_string();
        assert!(
            message.contains("2.0.3"),
            "the refusal names the version: {message}"
        );
        assert!(
            message.contains("2023-11-14T22:13:20Z"),
            "the refusal names when it failed: {message}"
        );
        assert_eq!(
            server.artifact_hits.load(Ordering::SeqCst),
            0,
            "a digest this device already refused must not be downloaded again"
        );
        assert!(!install.exists());
    }

    /// The point of keying on the digest: a rebuilt artifact with the same version is not the build
    /// that failed, so it is allowed.
    #[tokio::test]
    async fn the_same_version_with_a_different_digest_is_allowed() {
        let dir = TempDir::new("check-update-rebuilt");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the rebuilt artifact".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact).await;
        let policy = ReinstallPolicy {
            rolled_back: &[RolledBackArtifact {
                sha256: "ab".repeat(32),
                version: "2.0.3".to_owned(),
                at_ms: 1_700_000_000_000,
            }],
            force_reinstall: None,
        };

        let outcome = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            policy,
            &key.verifying_key(),
        )
        .await
        .expect("a different artifact is not the one that failed");

        assert!(
            matches!(outcome, CheckOutcome::Staged(_)),
            "the rebuilt 2.0.3 is staged: {outcome:?}"
        );
        assert_eq!(server.artifact_hits.load(Ordering::SeqCst), 1);
    }

    /// An operator who has fixed the cause names the exact digest; only that digest is overridden.
    #[tokio::test]
    async fn force_reinstall_overrides_the_rolled_back_refusal() {
        let dir = TempDir::new("check-update-force");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the artifact the operator fixed".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact.clone()).await;
        let sha256 = summrise_release::sha256_hex(&artifact);
        let policy = ReinstallPolicy {
            rolled_back: &[RolledBackArtifact {
                sha256: sha256.clone(),
                version: "2.0.3".to_owned(),
                at_ms: 1_700_000_000_000,
            }],
            force_reinstall: Some(&sha256),
        };

        let outcome = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            policy,
            &key.verifying_key(),
        )
        .await
        .expect("the operator's exact digest overrides the refusal");

        assert!(matches!(outcome, CheckOutcome::Staged(_)));
        assert_eq!(server.artifact_hits.load(Ordering::SeqCst), 1);
    }

    /// The override is a digest, not a blanket permission: naming another artifact does not let the
    /// failed one through.
    #[tokio::test]
    async fn force_reinstall_for_another_digest_does_not_override() {
        let dir = TempDir::new("check-update-force-other");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the artifact that failed here".to_vec();
        let server = serve_release(&key, "2.0.3", Channel::Stable, "2.0.0", artifact.clone()).await;
        let sha256 = summrise_release::sha256_hex(&artifact);
        let policy = ReinstallPolicy {
            rolled_back: &[RolledBackArtifact {
                sha256: sha256.clone(),
                version: "2.0.3".to_owned(),
                at_ms: 1_700_000_000_000,
            }],
            force_reinstall: Some(&"cd".repeat(32)),
        };

        let result = check_update_with(
            &server.document_url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            policy,
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::RolledBack { .. })),
            "the failed artifact is still refused: {result:?}"
        );
        assert_eq!(server.artifact_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_listed_artifact_is_refused_with_its_reason() {
        let dir = TempDir::new("check-update-revoked");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the withdrawn artifact".to_vec();
        let sha256 = summrise_release::sha256_hex(&artifact);
        let list = revocation_list(
            &key,
            summrise_release::now_ms(),
            &[("2.0.3", &sha256, Some("boot loop on Windows 11"))],
        );
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            artifact,
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        let error = result.expect_err("a revoked artifact must be refused");
        match &error {
            UpdateError::Revoked {
                version,
                sha256: refused,
                reason: Some(reason),
            } => {
                assert_eq!(version, "2.0.3");
                assert_eq!(refused, &sha256);
                assert_eq!(reason, "boot loop on Windows 11");
            }
            other => panic!("a listed artifact must be a typed refusal: {other:?}"),
        }
        let message = error.to_string();
        assert!(
            message.contains("2.0.3"),
            "the message names the version: {message}"
        );
        assert!(
            message.contains("boot loop on Windows 11"),
            "the message names the reason: {message}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "a revoked release is refused before its artifact is downloaded"
        );
        assert!(!install.exists(), "a revocation refusal stages nothing");
    }

    #[tokio::test]
    async fn the_same_version_with_a_different_digest_is_not_revoked() {
        let dir = TempDir::new("check-update-revoked-rebuilt");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the rebuilt artifact".to_vec();
        let list = revocation_list(
            &key,
            summrise_release::now_ms(),
            &[("2.0.3", &"ab".repeat(32), Some("the failed build"))],
        );
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            artifact,
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;

        let outcome = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("a rebuilt release with the same version is a different artifact");

        assert!(matches!(outcome, CheckOutcome::Staged(_)), "{outcome:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_empty_list_admits_everything() {
        let dir = TempDir::new("check-update-revoked-empty");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let list = revocation_list(&key, summrise_release::now_ms(), &[]);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;

        let outcome = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("an empty, valid list withdraws nothing");

        assert!(matches!(outcome, CheckOutcome::Staged(_)), "{outcome:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_tampered_list_fails_verification_and_stages_nothing() {
        let dir = TempDir::new("check-update-revocations-tampered");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the release artifact".to_vec();
        let sha256 = summrise_release::sha256_hex(&artifact);
        let mut list = revocation_list(
            &key,
            summrise_release::now_ms(),
            &[("2.0.3", &sha256, Some("withdrawn"))],
        );
        // Edit a signed fact after signing: the signature covers version and digest, so this must
        // never be accepted as a list that withdraws a different release.
        list.revoked[0].version = "2.0.4".to_owned();
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            artifact,
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(UpdateError::Revocations(RevocationError::Signature))
            ),
            "a tampered list is a hard failure: {result:?}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "the list is checked before the artifact is downloaded"
        );
        assert!(!install.exists(), "nothing may be staged");
    }

    #[tokio::test]
    async fn a_malformed_list_is_a_hard_failure() {
        let dir = TempDir::new("check-update-revocations-malformed");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: b"{ not the list this build reads".to_vec(),
            },
        )
        .await;

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::RevocationsParse(_))),
            "a malformed list found at the URL is a hard failure: {result:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!install.exists());
    }

    #[tokio::test]
    async fn a_404_list_logs_and_proceeds() {
        let dir = TempDir::new("check-update-revocations-missing");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Absent,
        )
        .await;

        let outcome = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("a 404 for the list means nothing is revoked");

        assert!(matches!(outcome, CheckOutcome::Staged(_)), "{outcome:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    /// A bucket that has no key for the list often answers 403, not 404. That is still "no list
    /// published", not a broken device: the update proceeds, and only a present-but-unusable list
    /// fails closed.
    #[tokio::test]
    async fn a_403_list_is_also_treated_as_missing() {
        let dir = TempDir::new("check-update-revocations-403");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Status {
                path: "/revocations.json".to_owned(),
                status: StatusCode::FORBIDDEN,
            },
        )
        .await;

        let outcome = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("a 403 for an absent list means nothing is revoked");

        assert!(matches!(outcome, CheckOutcome::Staged(_)), "{outcome:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_500_list_is_a_hard_failure_with_its_status() {
        let dir = TempDir::new("check-update-revocations-500");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Status {
                path: "/revocations.json".to_owned(),
                status: StatusCode::INTERNAL_SERVER_ERROR,
            },
        )
        .await;

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        let error = result.expect_err("a 500 is not 'no list'");
        match &error {
            UpdateError::Status { status, .. } => assert_eq!(*status, 500),
            other => panic!("a 500 must stay a status failure: {other:?}"),
        }
        assert!(
            error.to_string().contains("500"),
            "the refusal names the HTTP status: {error}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!install.exists(), "nothing may be staged");
    }

    #[tokio::test]
    async fn a_stale_list_is_refused() {
        let dir = TempDir::new("check-update-revocations-stale");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let issued = summrise_release::now_ms().saturating_sub(MAX_REVOCATIONS_AGE_MS + 60_000);
        let list = revocation_list(&key, issued, &[]);
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            b"the release artifact".to_vec(),
            ListFixture::Body {
                path: "/revocations.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;

        let result = check_update_with(
            &format!("{base}/release.json"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(UpdateError::Revocations(RevocationError::Stale { .. }))
            ),
            "a stale list is refused rather than trusted: {result:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!install.exists());
    }

    #[tokio::test]
    async fn an_explicit_list_url_wins_over_the_artifact_sibling() {
        let dir = TempDir::new("check-update-revocations-explicit");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the withdrawn artifact".to_vec();
        let sha256 = summrise_release::sha256_hex(&artifact);
        let list = revocation_list(
            &key,
            summrise_release::now_ms(),
            &[("2.0.3", &sha256, Some("withdrawn"))],
        );
        let (base, hits) = serve_release_with_list(
            &key,
            "2.0.3",
            Channel::Stable,
            "2.0.0",
            artifact,
            ListFixture::Body {
                path: "/elsewhere.json".to_owned(),
                bytes: serde_json::to_vec(&list).expect("the list serializes"),
            },
        )
        .await;
        let list_url = format!("{base}/elsewhere.json");

        let result = check_update_with(
            &format!("{base}/release.json"),
            Some(&list_url),
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::Revoked { ref version, .. }) if version == "2.0.3"),
            "the explicit list is the one that is read: {result:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!install.exists());
    }

    #[test]
    fn a_versioned_install_root_is_the_directory_that_holds_the_pointer() {
        let dir = TempDir::new("install-root-versioned");
        let install = dir.join("install");
        let version = install.join("versions").join("2.0.3");
        fs::create_dir_all(&version).expect("the version directory is creatable");
        fs::write(install.join("current.txt"), "2.0.3\n").expect("the pointer is writable");

        assert_eq!(
            install_root_of(&version),
            install,
            "the app lives in versions/<name>/; its install root is where current.txt lives"
        );
    }

    #[test]
    fn a_flat_install_root_is_the_executable_directory() {
        let dir = TempDir::new("install-root-flat");
        let install = dir.join("install");
        fs::create_dir_all(&install).expect("the install directory is creatable");

        assert_eq!(
            install_root_of(&install),
            install,
            "without a pointer the flat directory is the install"
        );
    }

    #[test]
    fn a_versions_directory_without_a_pointer_is_not_an_install_root() {
        let dir = TempDir::new("install-root-no-pointer");
        let version = dir.join("install").join("versions").join("2.0.3");
        fs::create_dir_all(&version).expect("the nested directory is creatable");

        assert_eq!(
            install_root_of(&version),
            version,
            "the name of a parent is not proof; the pointer is"
        );
    }
}
