//! The signing core: the request facts, signing a document, signing a file and the version rule.
//!
//! Split out of `sign` as a pure move; the parent re-exports the items so
//! `release::sign::{...}` keep their paths.

use super::*;

/// The facts the signer puts into a document, apart from the artifact digest and signature.
#[derive(Clone, Copy, Debug)]
pub struct SignRequest<'a> {
    /// The release version, as `major.minor.patch`.
    pub version: &'a str,
    /// The channel the signature is made for.
    pub channel: Channel,
    /// Where the artifact is fetched from.
    pub artifact_url: &'a str,
    /// The oldest version this release will let a device stay on.
    pub min_version: &'a str,
    /// Millisecond Unix time the document is signed.
    pub issued_at_ms: u64,
    /// Accept a plaintext artifact host on a tunnel the operator names.
    pub allow_plaintext: bool,
}

/// Sign one artifact, producing the document a device will verify.
///
/// The signer produces both signatures: the policy signature over every field the device acts on,
/// and the artifact signature over the stager's older three-part message. It refuses first, using
/// the stager's own version shape and the device's own URL rule, so it cannot emit a document that
/// fetches and verifies on a device only to fail at `stage`.
pub fn sign_document(
    key: &SigningKey,
    artifact: &[u8],
    request: &SignRequest<'_>,
) -> Result<ReleaseDocument, SignError> {
    validate_request(request)?;

    let mut document = ReleaseDocument {
        version: request.version.to_owned(),
        channel: request.channel,
        sha256: sha256_hex(artifact),
        artifact_url: request.artifact_url.to_owned(),
        min_version: request.min_version.to_owned(),
        issued_at_ms: request.issued_at_ms,
        artifact_signature: String::new(),
        signature: String::new(),
    };
    let artifact_signature = key.sign(artifact_message(&document).as_bytes());
    let signature = key.sign(canonical_message(&document).as_bytes());
    document.artifact_signature = hex_encode(&artifact_signature.to_bytes());
    document.signature = hex_encode(&signature.to_bytes());
    Ok(document)
}

/// Validate the facts the signer is about to sign, before any file is read or written.
fn validate_request(request: &SignRequest<'_>) -> Result<(), SignError> {
    validate_version(VersionField::Release, request.version)?;
    validate_version(VersionField::Minimum, request.min_version)?;
    parse_release_url_allowing_plaintext(request.artifact_url, request.allow_plaintext)
        .map_err(SignError::Url)?;
    Ok(())
}

/// Read the key and the artifact, sign, and write the document atomically.
pub fn sign_file(
    key_file: &Path,
    artifact_file: &Path,
    request: &SignRequest<'_>,
    out: &Path,
) -> Result<ReleaseDocument, SignError> {
    validate_request(request)?;
    let key = read_seed(key_file)?;
    let artifact = fs::read(artifact_file).map_err(|source| SignError::Artifact {
        path: artifact_file.to_owned(),
        source,
    })?;
    let document = sign_document(&key, &artifact, request)?;

    let mut bytes = serde_json::to_vec_pretty(&document).map_err(SignError::Serialize)?;
    bytes.push(b'\n');
    write_atomic(out, &bytes).map_err(|source| SignError::Write {
        path: out.to_owned(),
        source,
    })?;

    Ok(document)
}

/// Millisecond Unix time, saturating at the epoch for a clock before it.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// Validate a version with the stager's own rule, before it is signed.
fn validate_version(field: VersionField, value: &str) -> Result<(), SignError> {
    if version_is_plain(value) {
        Ok(())
    } else {
        Err(SignError::Version {
            field,
            value: value.to_owned(),
        })
    }
}
