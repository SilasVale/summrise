//! The public entry door: a TLS listener that serves the secret-free operator page and the
//! device's signed identity document, plus the browser call door (on by default;
//! `SUMMRISE_P5_ENTRY=0` disables it).
//!
//! The loopback API in [`crate::http`] is unchanged by this module: the door owns its own
//! listener, its own router and its own address. `entry.json` (or the `--entry-*` flags) turns it
//! on; with no `public_bind` no listener is created, no certificate is read and no identity is
//! loaded, so the default process is exactly what it was.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

pub(crate) mod audit;
pub(crate) mod auth;
pub(crate) mod browser;
pub(crate) mod directory;
pub(crate) mod door;
pub(crate) mod events;
pub(crate) mod frames;
pub(crate) mod headers;
pub(crate) mod identity;
pub(crate) mod proxy;
pub(crate) mod routes;
pub(crate) mod sessions;
pub(crate) mod stream;
pub(crate) mod subkey;
pub(crate) mod terminal;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod tls;
pub(crate) mod upstream;
pub(crate) mod ws;

use crate::config::Config;

/// The deployment env naming the page-manifest revocation floor (B1/B5):
/// the lowest epoch subkey this device still serves directory pages from.
/// Raising it is how a compromised subkey epoch is revoked on this device.
pub(crate) const PAGE_MANIFEST_MIN_EPOCH_FLAG: &str =
    summrise_console_page::manifest::MIN_EPOCH_ENV;

/// The revocation floor as one pure decision: a decimal epoch, else 0
/// (nothing revoked) — a malformed deployment value revokes nothing rather
/// than bricking the door, and the signed chain still gates every file.
pub(crate) fn page_manifest_min_epoch(value: Option<&str>) -> u64 {
    summrise_console_page::manifest::min_epoch_from_env_value(value)
}

/// The entry door's configuration: `entry.json` under the data directory, overridden per fact by
/// the `--entry-*` flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryConfig {
    /// The address the TLS door binds. `None` is the default: the door is off.
    pub public_bind: Option<SocketAddr>,
    /// The PEM certificate chain (leaf first) the door presents.
    pub tls_cert_file: Option<PathBuf>,
    /// The PEM private key matching the leaf certificate.
    pub tls_key_file: Option<PathBuf>,
    /// The `Host` values the door answers. Anything else is refused with 421, so a DNS name that
    /// resolves to this device cannot be used to reach it (the DNS-rebinding guard).
    pub allowed_hosts: Vec<String>,
    /// The one peer address whose forwarded identity headers are believed. `None` believes none.
    pub trusted_proxy: Option<IpAddr>,
    /// An operator-supplied page directory (the page role's `page_dir` override).
    pub page_dir: Option<PathBuf>,
    /// The control-plane peer the entry asks for its two bootstrap calls.
    ///
    /// `None` is C3-2's door: the page is served but nobody can sign in. Setting it turns on C3-3's
    /// browser authentication, and requires the device's console link to be configured.
    pub control_plane: Option<String>,
}

impl EntryConfig {
    /// Check that a door that is on is fully configured.
    ///
    /// A half-configured door is refused before anything binds: an operator who asked for the
    /// door must not get a process that serves the loopback API while silently not the door.
    pub fn validate(&self) -> Result<(), EntryError> {
        if self.public_bind.is_none() {
            return Ok(());
        }
        if self.tls_cert_file.is_none() {
            return Err(EntryError::MissingCertificate);
        }
        if self.tls_key_file.is_none() {
            return Err(EntryError::MissingKey);
        }
        if self.allowed_hosts.is_empty() {
            return Err(EntryError::MissingHosts);
        }
        for host in &self.allowed_hosts {
            if !headers::valid_allowed_host(host) {
                return Err(EntryError::InvalidHost(host.clone()));
            }
        }
        Ok(())
    }
}

/// Why the entry door could not start.
///
/// Every variant is a refusal: the door never falls back to a weaker configuration (no TLS, no
/// host guard, a different certificate), because a door that quietly lost one of them would be a
/// public listener the operator did not ask for.
#[derive(Debug)]
pub enum EntryError {
    /// `public_bind` is set but no certificate was configured.
    MissingCertificate,
    /// `public_bind` is set but no private key was configured.
    MissingKey,
    /// `public_bind` is set but `allowed_hosts` is empty.
    MissingHosts,
    /// One `allowed_hosts` member is not a usable host name.
    InvalidHost(String),
    /// The public address could not be bound.
    Bind {
        /// The address as configured.
        address: SocketAddr,
        /// The OS refusal.
        source: std::io::Error,
    },
    /// The certificate or key could not be used.
    Tls(tls::TlsError),
    /// The device identity could not be read or minted.
    Identity(crate::identity::IdentityError),
    /// The browser authentication state could not be opened.
    Auth(String),
}

impl std::fmt::Display for EntryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EntryError::MissingCertificate => {
                write!(f, "the entry door is on but names no TLS certificate")
            }
            EntryError::MissingKey => {
                write!(f, "the entry door is on but names no TLS private key")
            }
            EntryError::MissingHosts => {
                write!(f, "the entry door is on but names no allowed Host value")
            }
            EntryError::InvalidHost(host) => {
                write!(
                    f,
                    "the entry door's allowed host '{host}' is not a host name"
                )
            }
            EntryError::Bind { address, source } => {
                write!(f, "cannot bind the entry door on {address}: {source}")
            }
            EntryError::Tls(error) => write!(f, "{error}"),
            EntryError::Identity(error) => write!(f, "{error}"),
            EntryError::Auth(detail) => {
                write!(f, "the entry authentication cannot start: {detail}")
            }
        }
    }
}

impl std::error::Error for EntryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EntryError::Bind { source, .. } => Some(source),
            EntryError::Tls(error) => Some(error),
            EntryError::Identity(error) => Some(error),
            EntryError::Auth(_) => None,
            _ => None,
        }
    }
}

impl From<tls::TlsError> for EntryError {
    fn from(error: tls::TlsError) -> Self {
        EntryError::Tls(error)
    }
}

impl From<crate::identity::IdentityError> for EntryError {
    fn from(error: crate::identity::IdentityError) -> Self {
        EntryError::Identity(error)
    }
}

/// Start the entry door when it is configured, or do nothing when it is not.
///
/// The `None` arm reads nothing beyond `public_bind`: no certificate file, no identity file, no
/// listener. That is what keeps the flag-off process identical to the one before this module.
pub(crate) async fn serve_entry(config: &Config) -> Result<Option<door::EntryDoor>, EntryError> {
    let Some(public_bind) = config.entry.public_bind else {
        return Ok(None);
    };
    config.entry.validate()?;
    let tls = tls::load(
        config
            .entry
            .tls_cert_file
            .as_deref()
            .expect("validated: a certificate"),
        config
            .entry
            .tls_key_file
            .as_deref()
            .expect("validated: a key"),
    )?;
    let identity = crate::identity::load_or_mint(&config.data)?;
    let release = config.release();
    // B5 (C2 ruling): a configured page directory is served only under the
    // signed-manifest chain — root pinned here, epoch subkey signed the
    // manifest, files hash-verified per request. Without the pinned root
    // the door does not start with a directory configured (fail closed);
    // with no directory the embedded page remains the bootstrap trust root.
    // B2: this whole entry door exists only when `public_bind` is set above —
    // per-device explicit deployment opt-in, default off.
    let page_trust = if config.entry.page_dir.is_some() {
        let root = crate::console::pinned_console_key().map_err(|error| {
            EntryError::Auth(format!(
                "a page directory is configured but no pinned root key is available: {error}"
            ))
        })?;
        Some(summrise_console_page::manifest::PageTrust {
            root_public_key: root.to_bytes(),
            min_epoch: page_manifest_min_epoch(
                std::env::var(PAGE_MANIFEST_MIN_EPOCH_FLAG).ok().as_deref(),
            ),
        })
    } else {
        None
    };
    let page = std::sync::Arc::new(
        summrise_console_page::StaticPage::new(&release.version)
            .with_page_dir(config.entry.page_dir.clone())
            .with_page_trust(page_trust),
    );
    // C3-3: the browser's sign-in and refresh need a control plane to ask over the console link.
    // Without one the door stays exactly C3-2's: the page is served, nothing can sign in.
    let auth = match &config.entry.control_plane {
        Some(_) => {
            if config.console_url.is_none() {
                return Err(EntryError::Auth(
                    "a control_plane is set but no console link is configured".to_owned(),
                ));
            }
            let sessions = sessions::EntrySessions::open(&config.data)
                .map_err(|error| EntryError::Auth(error.to_string()))?;
            let pin = crate::node::current_pin()
                .map(|pin| (pin.workspace().to_owned(), pin.grant_epoch()));
            let root_key = crate::console::pinned_console_key().ok();
            let page_id: String = identity.public_hex().chars().take(32).collect();
            let now = || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis() as u64)
                    .unwrap_or(0)
            };
            // The cookie path's epoch subkey is pinned in the data directory and verified once,
            // here: a certificate that does not chain refuses startup (the B5 rule - a configured
            // artifact that fails verification is an error, never a silent fallback to the root).
            let subkey = subkey::load_pinned(
                &config.data,
                root_key,
                subkey::min_epoch_from(
                    std::env::var(subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG)
                        .ok()
                        .as_deref(),
                ),
                now(),
            )
            .map_err(EntryError::Auth)?;
            Some(std::sync::Arc::new(auth::EntryAuth::new(
                sessions,
                std::sync::Arc::new(crate::console_entry::LinkedControlPlane),
                root_key,
                subkey,
                pin,
                format!("page:{page_id}"),
                std::sync::Arc::new(config.entry.allowed_hosts.clone()),
                std::sync::Arc::new(now),
            )))
        }
        None => None,
    };
    let state = door::DoorState {
        page,
        identity: std::sync::Arc::new(identity),
        spki_sha256: tls.spki_sha256,
        allowed_hosts: std::sync::Arc::new(config.entry.allowed_hosts.clone()),
        trusted_proxy: config.entry.trusted_proxy,
        version: std::sync::Arc::from(release.version.as_str()),
        started: std::time::Instant::now(),
        // The browser call door is a separate opt-in: without it the public entry is the page
        // and the identity document only, exactly as before.
        browser: browser::from_config(config),
        auth,
        // The relay's one ingress row goes to the same audit log as every other door row: the
        // data directory `browser.rs`'s ingress row is built from (`entry.data` is the config's).
        audit: std::sync::Arc::new(crate::mcp::Audit::new(&config.data)),
        // The C3_6 streaming state (N5): one process-wide registry and viewer cap, empty at boot.
        feeds: std::sync::Arc::new(door::StreamRegistry::default()),
        viewer_caps: std::sync::Arc::new(stream::ViewerCaps::new(stream::MAX_VIEWERS_TOTAL)),
        // No mesh terminal opener is wired in production yet (S2 pending): the
        // terminal handler's console fallback is the live path (C5a-S3 seam).
        terminal_streams: None,
    };
    let router = door::public_router(state);
    door::serve(public_bind, tls.config, router).await.map(Some)
}
