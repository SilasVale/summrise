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

mod browser_pack_fetch;
mod check;
mod config;
mod error;
mod http;
mod install;

/// Re-exported so `crate::updater::http_url` keeps its path (the CLI validates user URLs through it).
pub(crate) use http::http_url;

/// The downloader's bounds and the one override: [`UpdateConfig`], [`ReinstallPolicy`] and the
/// defaults they start from, re-exported so every `updater::` path keeps working.
#[allow(unused_imports)] // some defaults have no caller outside this module yet
pub use config::{
    ReinstallPolicy, UpdateConfig, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_ARTIFACT_BYTES,
    DEFAULT_MAX_DOCUMENT_BYTES, DEFAULT_MAX_REDIRECTS, DEFAULT_TOTAL_TIMEOUT,
};

pub use error::UpdateError;

/// The install root helpers, re-exported at their old `updater::` paths.
pub(crate) use install::{install_root, install_root_of};

#[allow(unused_imports)]
// retained as the refusing fetcher; the product path no longer builds one
pub use browser_pack_fetch::BrowserPackFetcher;

pub use check::{check_update, CheckOutcome};

pub(crate) use check::check_update_with;
