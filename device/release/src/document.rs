//! The signed release document (design §4.4, §6).
//!
//! One document names one artifact, one version, one channel and one floor. It carries two
//! signatures by the same release key:
//!
//! * `signature` covers the **whole policy** — exactly
//!   `"{version}\n{channel}\n{sha256}\n{artifactUrl}\n{minVersion}\n{issuedAtMs}"`, one line each,
//!   no trailing newline. Every fact the device acts on is therefore signed: a CDN that can rewrite
//!   `minVersion` or point `artifactUrl` elsewhere without the key produces a document `verify`
//!   refuses.
//! * `artifact_signature` covers the older `"{version}\n{channel}\n{sha256}"` message. That is the
//!   exact bytes `summrise-device`'s stager and `summrise-launch` already verify, so the stager's
//!   contract does not change: the updater hands it this signature after the policy check.
//!
//! `issuedAtMs` is enforced, not recorded: [`verify`] refuses a document older than
//! [`MAX_ISSUED_AGE_MS`] (180 days) or issued more than [`MAX_ISSUED_FUTURE_MS`] (10 minutes) in the
//! future. [`verify_at`] takes the clock as an argument so a test can pin it.
//!
//! The document is parsed with `deny_unknown_fields`: a key this build has not heard of is a
//! document this build does not understand, and silently ignoring it is how a release acquires a
//! meaning nobody signed.

use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use summrise_core::manifest::Version;

mod error;

pub use error::*;

mod channel;

pub use channel::*;

mod selection;

pub use selection::*;

mod verify;

pub use verify::*;

/// The longest a signed document stays usable: 180 days.
///
/// A release document is a policy, and an old policy is how a rollback is replayed. The window is
/// generous enough for a release that sits on a CDN while a fleet updates and short enough that a
/// document signed a year ago is not treated as current.
pub const MAX_ISSUED_AGE_MS: u64 = 180 * 24 * 60 * 60 * 1_000;

/// How far ahead of the local clock a document may be issued: 10 minutes.
///
/// The allowance absorbs ordinary clock skew between the signing host and the device without letting
/// a document scheduled for the future become valid early.
pub const MAX_ISSUED_FUTURE_MS: u64 = 10 * 60 * 1_000;

/// The release document a device fetches, verifies and then stages.
///
/// The field order is the JSON order. `signature` covers every policy field through
/// [`canonical_message`]; `artifact_signature` covers the stager's three-part
/// [`artifact_message`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseDocument {
    /// The release's version, as `major.minor.patch`.
    pub version: String,
    /// The channel the signature was made for.
    pub channel: Channel,
    /// Lower-hex SHA-256 of the artifact.
    pub sha256: String,
    /// Where the artifact is fetched from.
    pub artifact_url: String,
    /// The oldest version this release will let a device stay on.
    pub min_version: String,
    /// Millisecond Unix time the document was signed.
    pub issued_at_ms: u64,
    /// Lower-hex ed25519 signature over [`artifact_message`], the stager's three-part message.
    pub artifact_signature: String,
    /// Lower-hex ed25519 signature over [`canonical_message`], the whole policy.
    pub signature: String,
}

#[cfg(test)]
mod tests;
