//! The signed revocation list: a release withdrawn after it shipped (design §4.4, §6).
//!
//! A release document is signed when it is published, and its signature stays valid for 180 days.
//! Withdrawing a release therefore needs a second signed fact, not an edited document: [`Revocations`]
//! is that fact. The device fetches it beside the artifact before it stages anything and refuses a
//! `(version, sha256)` pair it names (exit 4, the policy lane). A version alone is not enough: the
//! digest is the artifact's identity, so a rebuilt release with the same version is a different
//! artifact and can be shipped after the failed one was withdrawn.
//!
//! ## The signed bytes, exactly
//!
//! The signature is ed25519 by the release key over the ASCII message
//!
//! ```text
//! revocations\n
//! {issued_at_ms}\n
//! {version1}:{sha256_1}:{reason_1}\n
//! {version2}:{sha256_2}:{reason_2}\n
//! ...
//! ```
//!
//! Entries are in the order given, each `version:sha256:reason` line ends with a newline, the
//! digests are **lowercase** hex, and an absent (or empty) reason is the empty field: the line
//! becomes `version:sha256:` followed immediately by the newline. The message therefore **always
//! ends with a newline** — including the empty list, whose message is exactly
//! `"revocations\n{issued_at_ms}\n"`. The trailing newline is part of the signed bytes, not a
//! serialization accident: it makes every entry-terminated line unambiguous, and
//! [`canonical_message`] and its tests spell it out byte-for-byte.
//!
//! The reason is signed **whole**, in the entry line, so a host that can rewrite the list cannot
//! change the text an operator reads: "broken on Windows 11" and "install the old driver" are
//! different signed bytes. A reason containing a line break is refused before signing and during
//! verification, because a newline would split one entry into two.
//!
//! The JSON is camelCase and `deny_unknown_fields`, like the release document: a field this build
//! has not heard of is a list this build does not understand.

use std::fs;
use std::path::Path;

use crate::document::{version_is_plain, ReleaseDocument};
use crate::sign::{now_ms, read_seed, write_atomic};

/// Append one `(version, sha256)` to a signed revocation list and write it atomically.
///
/// The new list's `issued_at_ms` is the current time: appending re-signs the whole list, which is
/// also how an expired list is refreshed. An existing list named by `from` is verified with the key
/// before its entries are used, so a tampered file cannot be laundered into a genuine signature. A
/// pair already present is refused by [`Revocations::sign`] and nothing is written.
pub fn revoke_file(request: &RevokeRequest<'_>) -> Result<Revocations, RevokeError> {
    let (version, sha256) = match (request.document, request.version, request.sha256) {
        (Some(document), None, None) => document_pair(document)?,
        (None, Some(version), Some(sha256)) => {
            if !version_is_plain(version) {
                return Err(RevokeError::Version(version.to_owned()));
            }
            (version.to_owned(), normalize_sha(sha256)?)
        }
        (Some(_), _, _) => {
            return Err(RevokeError::Usage(
                "give either --document or --version/--sha256, not both",
            ));
        }
        (None, None, _) => {
            return Err(RevokeError::Usage(
                "give --document, or both --version and --sha256",
            ));
        }
        (None, Some(_), None) => {
            return Err(RevokeError::Usage("--version also needs --sha256"));
        }
    };

    let key = read_seed(request.key_file).map_err(RevokeError::Key)?;

    let mut revoked = match request.from {
        Some(from) => {
            let bytes = fs::read(from).map_err(|source| RevokeError::Existing {
                path: from.to_owned(),
                source,
            })?;
            let existing: Revocations =
                serde_json::from_slice(&bytes).map_err(|source| RevokeError::ExistingParse {
                    path: from.to_owned(),
                    source,
                })?;
            existing
                .verify_signature(&key.verifying_key())
                .map_err(RevokeError::ExistingSignature)?;
            existing.revoked
        }
        None => {
            match fs::metadata(request.out) {
                Ok(_) => return Err(RevokeError::WouldOverwrite(request.out.to_owned())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(RevokeError::Write {
                        path: request.out.to_owned(),
                        source,
                    })
                }
            }
            Vec::new()
        }
    };
    revoked.push(RevokedRelease {
        version: version.clone(),
        sha256: sha256.clone(),
        reason: request.reason.map(str::to_owned),
    });

    let list = Revocations::sign(&key, now_ms(), revoked).map_err(RevokeError::List)?;
    let mut bytes = serde_json::to_vec_pretty(&list).map_err(RevokeError::Serialize)?;
    bytes.push(b'\n');
    write_atomic(request.out, &bytes).map_err(|source| RevokeError::Write {
        path: request.out.to_owned(),
        source,
    })?;
    Ok(list)
}

/// Read a release document and return its version and normalized digest.
fn document_pair(path: &Path) -> Result<(String, String), RevokeError> {
    let bytes = fs::read(path).map_err(|source| RevokeError::Document {
        path: path.to_owned(),
        source,
    })?;
    let document: ReleaseDocument =
        serde_json::from_slice(&bytes).map_err(|source| RevokeError::DocumentParse {
            path: path.to_owned(),
            source,
        })?;
    if !version_is_plain(&document.version) {
        return Err(RevokeError::Version(document.version));
    }
    Ok((document.version, normalize_sha(&document.sha256)?))
}

/// Validate a 64-hex digest and normalize it to the lowercase spelling the signed bytes require.
fn normalize_sha(text: &str) -> Result<String, RevokeError> {
    if text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(text.to_ascii_lowercase())
    } else {
        Err(RevokeError::Sha(text.to_owned()))
    }
}

mod revoke;

pub use revoke::{RevokeError, RevokeRequest};

mod document;

pub use document::{
    canonical_message, RevocationError, Revocations, RevokedRelease, MAX_REVOCATIONS_AGE_MS,
};
