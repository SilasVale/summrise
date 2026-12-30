//! The records journal: line encoding, hashing and parsing helpers shared by the store's replay
//! and append paths.

use sha2::{Digest, Sha256};

use super::wire::{Content, JournalLine, JOURNAL_VERSION};

/// Lower-case hex of a SHA-256 digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// The hash key idempotency compares: the redacted content serialization. Provenance (times, id,
/// task, author) is deliberately outside it.
pub fn content_hash(content: &Content) -> String {
    let bytes = serde_json::to_vec(content).unwrap_or_default();
    sha256_hex(&bytes)
}

/// The hash an idempotency key is stored under; the raw key never lands in the journal.
pub fn key_hash(key: &str) -> String {
    sha256_hex(key.as_bytes())
}

/// One journal line, newline-terminated.
pub fn encode_line(line: &JournalLine) -> Result<String, serde_json::Error> {
    let mut encoded = serde_json::to_string(line)?;
    encoded.push('\n');
    Ok(encoded)
}

/// A new `JournalLine` with the current version and no optional fields.
pub fn line(op: &str, id: &str, at_ms: i64) -> JournalLine {
    JournalLine {
        v: JOURNAL_VERSION,
        op: op.to_owned(),
        id: id.to_owned(),
        at_ms,
        actor: None,
        revision: None,
        record: None,
        key_hash: None,
        key_content_hash: None,
    }
}

/// Blank lines (ASCII whitespace only) are ignored by replay.
pub fn is_blank_line(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}
