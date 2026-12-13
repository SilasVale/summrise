//! The device's channel and version policy: what a verified document means for this device
//! (stage, up to date, or refuse), and the version and digest readings it needs.
//!
//! Split from `document.rs` (third cut). `super::*` brings the parent imports and the document.

use super::*;

/// What [`select`] says to do with a verified document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// The document names a release newer than the installed version: stage it.
    Update,
    /// The document names the installed version exactly: there is nothing to do.
    ///
    /// Re-running a check against the document that is already installed is a success, not a
    /// refusal. The device makes no request to the supervisor and writes nothing.
    UpToDate,
}

/// The device's channel and version policy. This is the **only** update decision; `core` exposes no
/// second one.
///
/// A `stable` device refuses a `canary` document even when its signature is genuine: the signature
/// proves who signed the release, not that this device is its audience. A `canary` device accepts
/// both channels, because every canary release also belongs to the stable line.
///
/// A release below the document's own `min_version` is malformed policy and is refused. So is a
/// release older than the installed version. A release **equal** to the installed version is
/// [`Selection::UpToDate`]: it is not a downgrade, and a check that finds nothing to do exits 0.
pub fn select(
    document: &ReleaseDocument,
    device_channel: Channel,
    installed: &str,
) -> Result<Selection, ReleaseError> {
    if device_channel == Channel::Stable && document.channel == Channel::Canary {
        return Err(ReleaseError::Channel);
    }

    let release = parse_version(VersionField::Release, &document.version)?;
    let minimum = parse_version(VersionField::Minimum, &document.min_version)?;
    let installed_version = parse_version(VersionField::Installed, installed)?;

    if release < minimum {
        return Err(ReleaseError::BelowMinimum);
    }
    if release < installed_version {
        return Err(ReleaseError::OlderThanInstalled);
    }
    if release == installed_version {
        return Ok(Selection::UpToDate);
    }

    Ok(Selection::Update)
}

/// Parse one version, naming the field that failed.
fn parse_version(field: VersionField, value: &str) -> Result<Version, ReleaseError> {
    Version::parse(value).map_err(|_| ReleaseError::Version {
        field,
        value: value.to_owned(),
    })
}

/// Whether `value` is exactly 64 hex characters (either case).
pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Decode a hex string; `None` for an odd length, non-ASCII or a non-hex character.
pub(crate) fn hex_decode(text: &str) -> Option<Vec<u8>> {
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
