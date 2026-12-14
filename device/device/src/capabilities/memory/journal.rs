//! The memory capability's journal line format: locating lines and parsing them into operations.
//!
//! Split out of `capabilities::memory` as a pure move; the parent keeps the store and imports
//! the line table and parser it replays with.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{Entry, MemoryError, Op, Record};

/// Whether a journal line carries no operation.
///
/// ASCII whitespace is the one blank-line definition: the forward locate pass and the line count
/// must agree, or a stray `\r` or tab would shift one and not the other.
pub(super) fn is_blank_line(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}
/// One non-empty line's place in the journal.
pub(super) struct LineRef {
    /// Byte offset of the line's first byte.
    pub(super) offset: u64,
    /// The line's length without its newline.
    pub(super) len: usize,
    /// 1-based line number in the file, blank lines included, for [`MemoryError::Corrupt`].
    pub(super) number: usize,
    /// Which byte-identical copy of the line this is, 1-based; only a legacy id uses it.
    pub(super) occurrence: usize,
}

/// One parsed journal line: an operation, or a bare line from before operations existed.
pub(super) enum Parsed {
    Record(Record),
    /// A pre-journal entry, carrying the id its bytes and ordinal derive.
    Legacy(Entry),
}

/// Locate every non-empty journal line in one forward pass.
///
/// This is not an index of entries: nothing is keyed by text or id, and no entry is held. The table
/// records each line's offset, its 1-based number, and which byte-identical copy it is, because a
/// legacy id depends on the forward count of identical lines. A read then seeks back by offset, so
/// a store near its ceiling is not held in memory to be read.
pub(super) fn locate_lines(file: &mut File) -> Result<Vec<LineRef>, MemoryError> {
    let mut reader = BufReader::new(file);
    let mut lines = Vec::new();
    let mut occurrences: HashMap<[u8; 8], usize> = HashMap::new();
    let mut offset = 0u64;
    let mut number = 0usize;
    loop {
        let mut line = Vec::new();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(MemoryError::Io)?;
        if read == 0 {
            break;
        }
        number += 1;
        let start = offset;
        offset += read as u64;
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if is_blank_line(&line) {
            continue;
        }
        let digest = Sha256::digest(&line);
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&digest[..8]);
        let occurrence = occurrences.entry(prefix).or_insert(0);
        *occurrence += 1;
        lines.push(LineRef {
            offset: start,
            len: line.len(),
            number,
            occurrence: *occurrence,
        });
    }
    Ok(lines)
}

/// Read one line as the journal defines it.
///
/// A bare `{"text","tags"}` object is the format before the journal and stays readable. A line that
/// names an operation must parse as that operation, so an unknown op is corruption rather than a
/// legacy line whose extra field a permissive parser would ignore.
pub(super) fn parse_line(
    bytes: &[u8],
    number: usize,
    occurrence: usize,
) -> Result<Parsed, MemoryError> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        op: Option<Op>,
    }

    let probe: Probe =
        serde_json::from_slice(bytes).map_err(|_| MemoryError::Corrupt { line: number })?;
    if probe.op.is_some() {
        let record: Record =
            serde_json::from_slice(bytes).map_err(|_| MemoryError::Corrupt { line: number })?;
        return Ok(Parsed::Record(record));
    }

    let mut entry: Entry =
        serde_json::from_slice(bytes).map_err(|_| MemoryError::Corrupt { line: number })?;
    let line = std::str::from_utf8(bytes).map_err(|_| MemoryError::Corrupt { line: number })?;
    entry.id = legacy_id(line, occurrence);
    Ok(Parsed::Legacy(entry))
}

/// A legacy line's id: the first 16 hex of its sha256, plus its occurrence when lines repeat.
///
/// The derivation is over the line's own bytes, so one file derives the same ids on every read. A
/// byte-identical duplicate is a different entry and gets a suffix instead of collapsing into the
/// first one, which is what lets each be named and retired separately.
fn legacy_id(line: &str, occurrence: usize) -> String {
    let digest = Sha256::digest(line.as_bytes());
    let mut id = hex(&digest[..8]);
    if occurrence > 1 {
        id.push_str(&format!("-{occurrence}"));
    }
    id
}

/// 8 bytes from the operating system's generator, as hex.
///
/// An id is a name, not a secret, but it must not repeat: 64 random bits keep a collision
/// negligible even at the 10 000-entry ceiling.
pub(super) fn mint_id() -> String {
    use rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    hex(&bytes)
}

/// Lower-case hex, the form ids are written in.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}
