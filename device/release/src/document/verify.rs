//! Signing messages and verification: the two canonical byte sequences, the plain-version rule,
//! and the order in which a document's signature, digest and freshness are checked.
//!
//! Split from `document.rs` (fourth cut). `super::*` brings the parent imports and the document.

use super::*;

/// The exact bytes the policy signature covers: six lines and no trailing newline.
///
/// The newlines are part of the signed message so a value cannot be moved into the next field and
/// produce a second valid reading of the same signature. `artifactUrl` and `minVersion` are included
/// because they are policy: without them a CDN could lower the floor or redirect the artifact while
/// keeping the three older signed facts intact.
pub fn canonical_message(document: &ReleaseDocument) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        document.version,
        document.channel,
        document.sha256,
        document.artifact_url,
        document.min_version,
        document.issued_at_ms
    )
}

/// The stager's and the launcher's message: three lines and no trailing newline.
///
/// This is deliberately the older contract, unchanged: the updater passes
/// [`ReleaseDocument::artifact_signature`] to `stage`, which verifies exactly these bytes.
pub fn artifact_message(document: &ReleaseDocument) -> String {
    format!(
        "{}\n{}\n{}",
        document.version, document.channel, document.sha256
    )
}

/// Whether `version` is exactly three dot-separated ASCII-digit components and nothing else.
///
/// [`Version`] itself accepts a leading `+` (integer parsing does), but the update's version is a
/// file name too. The stager refuses anything this predicate refuses; the signer uses the same
/// function so it cannot produce a document the stager will refuse at `stage`.
pub fn version_is_plain(version: &str) -> bool {
    if version.contains('/') || version.contains('\\') || version.contains("..") {
        return false;
    }

    let mut components = 0;
    for component in version.split('.') {
        if component.is_empty() || !component.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        components += 1;
    }

    components == 3 && Version::parse(version).is_ok()
}

/// Verify the document against `key`, using the system clock for its freshness window.
///
/// This is [`verify_at`] with `now = summrise_release::now_ms()`.
pub fn verify(document: &ReleaseDocument, key: &VerifyingKey) -> Result<(), ReleaseError> {
    verify_at(document, key, crate::sign::now_ms())
}

/// Verify both signatures and the freshness window against an explicit clock.
///
/// The order is the security property: the shape checks reject an ambiguous message, then the policy
/// signature is checked **before** any policy field is used (including `issuedAtMs`), then the
/// freshness window is applied, and only then is the artifact signature checked. A document whose
/// floor, URL or issue time was edited fails [`ReleaseError::Signature`] rather than being evaluated
/// on the edited value.
pub fn verify_at(
    document: &ReleaseDocument,
    key: &VerifyingKey,
    now_ms: u64,
) -> Result<(), ReleaseError> {
    if document.version.is_empty()
        || document.version.contains('\n')
        || document.version.contains('\r')
    {
        return Err(ReleaseError::MalformedVersion(document.version.clone()));
    }
    if !is_sha256_hex(&document.sha256) {
        return Err(ReleaseError::MalformedSha(document.sha256.clone()));
    }
    if !policy_field_is_clean(&document.artifact_url) {
        return Err(ReleaseError::MalformedPolicy("artifact URL"));
    }
    if !policy_field_is_clean(&document.min_version) {
        return Err(ReleaseError::MalformedPolicy("minimum version"));
    }

    let signature = decode_signature(&document.signature)?;
    key.verify_strict(canonical_message(document).as_bytes(), &signature)
        .map_err(|_| ReleaseError::Signature)?;
    check_freshness(document.issued_at_ms, now_ms)?;

    let artifact_signature = decode_signature(&document.artifact_signature)?;
    key.verify_strict(artifact_message(document).as_bytes(), &artifact_signature)
        .map_err(|_| ReleaseError::Signature)
}

/// Decode one 64-byte ed25519 signature from lower- or upper-case hex.
fn decode_signature(text: &str) -> Result<Signature, ReleaseError> {
    let bytes = hex_decode(text)
        .filter(|bytes| bytes.len() == 64)
        .ok_or_else(|| ReleaseError::MalformedSignature(text.to_owned()))?;
    Signature::from_slice(&bytes).map_err(|_| ReleaseError::MalformedSignature(text.to_owned()))
}

/// Refuse a document older than [`MAX_ISSUED_AGE_MS`] or too far in the future.
fn check_freshness(issued_at_ms: u64, now_ms: u64) -> Result<(), ReleaseError> {
    if now_ms.saturating_sub(issued_at_ms) > MAX_ISSUED_AGE_MS {
        return Err(ReleaseError::Expired {
            issued_at_ms,
            now_ms,
        });
    }
    if issued_at_ms.saturating_sub(now_ms) > MAX_ISSUED_FUTURE_MS {
        return Err(ReleaseError::IssuedInFuture {
            issued_at_ms,
            now_ms,
        });
    }
    Ok(())
}

/// Whether a policy string can be one line of the signed message.
fn policy_field_is_clean(value: &str) -> bool {
    !value.is_empty() && !value.contains('\n') && !value.contains('\r')
}
