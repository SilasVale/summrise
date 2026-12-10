//! The public entry door: a TLS listener that serves the secret-free operator page and the
//! device's signed identity document, plus the opt-in browser call door (`SUMMRISE_P5_ENTRY=1`).
//!
//! The loopback API in [`crate::http`] is unchanged by this module: the door owns its own
//! listener, its own router and its own address. `entry.json` (or the `--entry-*` flags) turns it
//! on; with no `public_bind` no listener is created, no certificate is read and no identity is
//! loaded, so the default process is exactly what it was.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

pub(crate) mod audit;
pub(crate) mod browser;
pub(crate) mod door;
pub(crate) mod headers;
pub(crate) mod identity;
pub(crate) mod routes;
pub(crate) mod stream;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod tls;
pub(crate) mod ws;

use crate::config::Config;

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
        }
    }
}

impl std::error::Error for EntryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EntryError::Bind { source, .. } => Some(source),
            EntryError::Tls(error) => Some(error),
            EntryError::Identity(error) => Some(error),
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
    let page = std::sync::Arc::new(
        summrise_console_page::StaticPage::new(&release.version, "")
            .with_page_dir(config.entry.page_dir.clone()),
    );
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
    };
    let router = door::public_router(state);
    door::serve(public_bind, tls.config, router).await.map(Some)
}
