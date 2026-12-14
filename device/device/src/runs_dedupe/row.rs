//! The dedupe row and its wire format: the digests, validation, and the one-line codec.
//!
//! A row is the whole record this device keeps for an accepted run: no raw key, request, output
//! or path is represented, so a derived `Debug` cannot leak one into an error sentence either.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use summrise_mesh::keys::hex_encode;

/// Version of a dedupe row. A reader must refuse any other version rather than defaulting to it.
pub(crate) const DEDUPE_V: u8 = 1;

/// Domain separator prefixed to the UTF-8 key before hashing.
const KEY_DOMAIN: &[u8] = b"summrise-run-dedupe-key-v1\n";

/// Domain separator prefixed to the UTF-8 canonical request before hashing.
const REQUEST_DOMAIN: &[u8] = b"summrise-run-dedupe-request-v1\n";

/// The largest single ledger line [`decode_line`] will read.
///
/// A maximal valid row is about 345 bytes (two 64-hex digests, a 128-byte visible-ASCII id, a
/// `u64` timestamp and JSON punctuation). 4096 leaves ample headroom while staying bounded: 512
/// such lines occupy 2 MiB, comfortably below the 8 MiB per-file read cap of the planned ledger.
const MAX_LINE_BYTES: usize = 4096;

/// One append-only idempotency record. No raw key, request, output or path is represented, so a
/// derived `Debug` cannot leak one into an error sentence either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DedupeRow {
    pub v: u8,
    pub key_sha256: String,
    pub request_sha256: String,
    pub id: String,
    pub accepted_at_ms: u64,
}

/// Typed refusal for a decoded line or an invalid row. No variant carries a path, a key, a request
/// body or an output byte, so none can leak through a formatted error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DedupeError {
    /// Bad JSON, a torn tail, an unknown field, or a row failing field validation.
    Malformed,
    /// A row whose `v` is not [`DEDUPE_V`]; never silently defaulted.
    UnsupportedVersion,
    /// A line longer than [`MAX_LINE_BYTES`]; refused before parsing.
    TooLarge,
}

impl fmt::Display for DedupeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DedupeError::Malformed => f.write_str("malformed dedupe row"),
            DedupeError::UnsupportedVersion => f.write_str("unsupported dedupe row version"),
            DedupeError::TooLarge => f.write_str("dedupe row exceeds the line bound"),
        }
    }
}

impl std::error::Error for DedupeError {}

/// Hash one domain line followed by the UTF-8 input bytes.
fn domain_digest(domain: &[u8], input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(input.as_bytes());
    hex_encode(&hasher.finalize())
}

/// The domain-separated digest of an idempotency key.
pub(crate) fn key_digest(key: &str) -> String {
    domain_digest(KEY_DOMAIN, key)
}

/// The domain-separated digest of a canonical request (the tuple built before spawn in
/// `capabilities/runs.rs`). The key and `wait` are not part of it.
pub(crate) fn request_digest(canonical_request: &str) -> String {
    domain_digest(REQUEST_DOMAIN, canonical_request)
}

pub(crate) fn is_lower_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_visible_id(id: &str) -> bool {
    // Visible ASCII is 0x21..=0x7e: no control characters, no space, no non-ASCII byte.
    // Length is measured in bytes; for ASCII bytes equals characters.
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// Validate every field of a row. `accepted_at_ms` is any `u64` and needs no check. The version is
/// checked first so an unknown version is never masked by a later field failure.
pub(crate) fn validate_row(row: &DedupeRow) -> Result<(), DedupeError> {
    if row.v != DEDUPE_V {
        return Err(DedupeError::UnsupportedVersion);
    }
    if !is_lower_hex64(&row.key_sha256) || !is_lower_hex64(&row.request_sha256) {
        return Err(DedupeError::Malformed);
    }
    if !is_visible_id(&row.id) {
        return Err(DedupeError::Malformed);
    }
    Ok(())
}

/// Encode one validated row as a single JSON line (no trailing newline). Callers build rows
/// internally, so an unvalidated row is a caller bug; the invariant is asserted here rather than
/// letting an invalid record reach the ledger.
pub(crate) fn encode_row(row: &DedupeRow) -> String {
    validate_row(row).expect("a dedupe row must be valid before encoding");
    serde_json::to_string(row).expect("DedupeRow always serializes to JSON")
}

/// Decode one ledger line. Only a trailing `\n` or `\r\n` is removed — no other trimming — so a
/// torn tail stays torn. Oversized lines are refused before parsing; unknown fields are refused by
/// serde; every decoded row is then validated.
pub(crate) fn decode_line(line: &str) -> Result<DedupeRow, DedupeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(DedupeError::TooLarge);
    }
    let content = match line.strip_suffix('\n') {
        Some(rest) => rest.strip_suffix('\r').unwrap_or(rest),
        None => line,
    };
    let row: DedupeRow = serde_json::from_str(content).map_err(|_| DedupeError::Malformed)?;
    validate_row(&row)?;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_row() -> DedupeRow {
        DedupeRow {
            v: DEDUPE_V,
            key_sha256: key_digest("key-1"),
            request_sha256: request_digest(
                r#"["echo","srm_secret_value",null,null,{"TOKEN":"srm_secret_value"},false]"#,
            ),
            id: "run-1".to_owned(),
            accepted_at_ms: 1,
        }
    }

    #[test]
    fn a_key_digest_is_domain_separated_and_lowercase_hex() {
        let d = key_digest("key-1");
        assert_eq!(d.len(), 64);
        assert!(d
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_ne!(d, request_digest("key-1"));
        assert_ne!(d, key_digest("key-2"));
        // Pinned vector: SHA-256 of the key domain line concatenated with "key-1".
        assert_eq!(
            d,
            "ef9c6a9d47e24630d6fa6dfe0df01605e866b00d992da3882031274b36c3e390"
        );
    }

    #[test]
    fn a_request_digest_never_contains_an_env_value() {
        let canonical =
            r#"["echo","srm_secret_value",null,null,{"TOKEN":"srm_secret_value"},false]"#;
        let d = request_digest(canonical);
        assert!(!d.contains("srm_secret_value"));
        assert!(!d.contains("TOKEN"));
        // Pinned vector for the same canonical request.
        assert_eq!(
            d,
            "90941db8ffd35fdd8f3c4f062400264e6fa5365cd5b4d03ae4c7ce29cbe7d674"
        );
    }

    #[test]
    fn a_v2_row_is_refused_not_defaulted() {
        let mut row = valid_row();
        row.v = 2;
        let line = serde_json::to_string(&row).expect("serializable");
        assert!(matches!(
            decode_line(&line),
            Err(DedupeError::UnsupportedVersion)
        ));
        assert!(
            decode_line(&line).is_err(),
            "a v2 row must never be defaulted to v1"
        );
    }

    #[test]
    fn a_malformed_digest_is_refused() {
        let mut row = valid_row();
        row.key_sha256 = "ABC".into();
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.key_sha256 = "A".repeat(64); // right shape, wrong case
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.request_sha256 = "abc".into();
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.request_sha256 = format!("{}g", "a".repeat(63)); // non-hex digit
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));
    }

    #[test]
    fn a_torn_line_is_a_typed_refusal() {
        assert!(matches!(
            decode_line("{\"v\":1,\"key_sha"),
            Err(DedupeError::Malformed)
        ));
        // Trimming the trailing newline must not hide a torn tail.
        assert!(matches!(
            decode_line("{\"v\":1,\"key_sha\n"),
            Err(DedupeError::Malformed)
        ));
        assert!(matches!(decode_line(""), Err(DedupeError::Malformed)));
    }

    #[test]
    fn a_valid_row_round_trips_with_lf_crlf_and_no_newline() {
        let row = valid_row();
        let encoded = encode_row(&row);
        assert!(!encoded.contains('\n'), "one encoded row is one line");
        for line in [
            encoded.clone(),
            format!("{encoded}\n"),
            format!("{encoded}\r\n"),
        ] {
            let decoded = decode_line(&line).expect("round trip");
            assert_eq!(decoded, row);
        }
    }

    #[test]
    fn an_unknown_field_is_a_malformed_refusal() {
        let encoded = encode_row(&valid_row());
        let with_extra = encoded.replacen('}', ",\"extra\":1}", 1);
        assert!(matches!(
            decode_line(&with_extra),
            Err(DedupeError::Malformed)
        ));
    }

    #[test]
    fn an_oversized_line_is_a_too_large_refusal() {
        let line = "x".repeat(MAX_LINE_BYTES + 1);
        assert!(matches!(decode_line(&line), Err(DedupeError::TooLarge)));
        // The single-line bound and the planned 512-row window must fit one 8 MiB read cap.
        const {
            assert!(
                MAX_LINE_BYTES * 512 <= 8 * 1024 * 1024,
                "512 bounded rows fit inside one read cap"
            );
        }
    }

    #[test]
    fn an_invalid_id_is_refused() {
        let mut row = valid_row();
        row.id = String::new();
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.id = "run\u{0001}1".to_owned();
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.id = "r".repeat(129);
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));

        row = valid_row();
        row.id = "run\u{00e9}".to_owned();
        assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));
    }

    #[test]
    fn a_boundary_row_is_valid() {
        let row = DedupeRow {
            v: DEDUPE_V,
            key_sha256: "a".repeat(64),
            request_sha256: "0".repeat(64),
            id: "r".repeat(128),
            accepted_at_ms: u64::MAX,
        };
        assert!(validate_row(&row).is_ok());
        let encoded = encode_row(&row);
        assert!(
            encoded.len() <= MAX_LINE_BYTES,
            "the largest valid row still fits one bounded line"
        );
        assert_eq!(
            decode_line(&format!("{encoded}\n")).expect("round trip"),
            row
        );
    }
}
