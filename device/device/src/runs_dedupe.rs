//! Digest-only idempotency row and its bounded line codec.
//!
//! A row carries no raw key, command, argument, environment value or output byte — only two
//! domain-separated SHA-256 digests, the executor's own id and an accept timestamp. This module is
//! pure: it performs no file I/O and reads no clock. The file-backed ledger and its callers land
//! in later tasks.
//!
//! The two domain lines are fixed here because later tasks and the real-process integration gate
//! rely on the exact byte sequence:
//!
//! - key digest     = SHA-256(b"summrise-run-dedupe-key-v1\n"     || key.as_bytes())
//! - request digest = SHA-256(b"summrise-run-dedupe-request-v1\n" || canonical_request.as_bytes())
//!
//! Both are emitted as lowercase 64-hex via `summrise_mesh::keys::hex_encode`. Domain separation
//! prevents a key digest from being reused as a request digest; a digest collision is the only way
//! to get a false replay or a false conflict.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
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

fn is_lower_hex64(value: &str) -> bool {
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

/// The append-only ledger in `<data>`. One JSON row per accepted key, oldest first.
pub(crate) const DEDUPE_FILE: &str = "runs-dedupe.jsonl";

/// `<data>/runs-dedupe.1.jsonl`: the full current file moved aside when it reaches the row cap.
pub(crate) const DEDUPE_ROTATED_FILE: &str = "runs-dedupe.1.jsonl";

/// Rows retained in memory and across both files. The oldest row is evicted at this bound.
pub(crate) const DEDUPE_MAX_ROWS: usize = 512;

/// Per-file read cap on load. Both files are bounded by [`DEDUPE_MAX_ROWS`], so 8 MiB is ample.
pub(crate) const DEDUPE_READ_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The bounded, private, file-backed view of the dedupe rows.
///
/// `rows` is newest-first, mirroring the device's durable history reader. `data` is retained so
/// `push` and `forget` can reach the files without taking a path argument. Only the five fields of
/// [`DedupeRow`] ever reach disk: no raw key, command, argument, environment value or output byte.
pub(crate) struct DedupeLog {
    data: PathBuf,
    rows: VecDeque<DedupeRow>,
}

/// Read the tail of `path`, at most `cap` bytes, dropping the partial first line. An absent file is
/// `None` rather than an error so a fresh install starts with an empty ledger.
///
/// This mirrors the device's history reader: the files are append-only and newest-last, so the tail
/// holds the rows a replay lookup needs. Dropping the first fragment before decoding means a cut
/// inside a UTF-8 character cannot fail the whole read.
fn read_capped_bytes(path: &Path, cap: u64) -> io::Result<Option<Vec<u8>>> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let mut bytes = Vec::new();
    if len <= cap {
        file.read_to_end(&mut bytes)?;
        return Ok(Some(bytes));
    }
    file.seek(io::SeekFrom::Start(len - cap))?;
    file.read_to_end(&mut bytes)?;
    if let Some(at) = bytes.iter().position(|byte| *byte == b'\n') {
        bytes.drain(..=at);
    } else {
        bytes.clear();
    }
    Ok(Some(bytes))
}

/// Count rows in an append-only file by scanning newlines. A final line with no newline still
/// counts as a row — it is what a process stopped mid-append leaves behind.
fn count_lines(path: &Path) -> io::Result<usize> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut buffer = [0u8; 64 * 1024];
    let mut lines = 0;
    let mut last_byte = b'\n';
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        for byte in &buffer[..read] {
            if *byte == b'\n' {
                lines += 1;
            }
            last_byte = *byte;
        }
    }
    if last_byte != b'\n' {
        lines += 1;
    }
    Ok(lines)
}

/// Whether an append must write a separator first because an existing file's last byte is not a
/// newline. An absent or empty file needs none; a line torn mid-append does. Without this check a
/// new row would concatenate onto the fragment, making both unreadable and silently losing an
/// accept that `push` already reported as successful.
fn needs_newline_before_append(path: &Path) -> io::Result<bool> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    file.seek(io::SeekFrom::Start(len - 1))?;
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte)?;
    Ok(byte[0] != b'\n')
}

/// Move a full current file aside, replacing the previous rotated file. Mirrors the history
/// writer's rotation: the older copy has no value once the newer full file exists.
fn rotate(current: &Path, rotated: &Path) -> io::Result<()> {
    if !current.exists() {
        return Ok(());
    }
    match fs::remove_file(rotated) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(current, rotated)
}

impl DedupeLog {
    /// Load `<data>`'s ledger, current file first then rotated, newest row first, keeping at most
    /// [`DEDUPE_MAX_ROWS`]. Empty, malformed, oversized, unknown-version and torn-tail lines are
    /// skipped exactly as the durable history reader skips them; none is fatal. Only I/O failures
    /// are returned as errors, so a device that cannot read `<data>` fails closed instead of
    /// silently treating the ledger as empty.
    pub(crate) fn load(data: &Path) -> io::Result<Self> {
        let mut rows: VecDeque<DedupeRow> = VecDeque::new();
        for name in [DEDUPE_FILE, DEDUPE_ROTATED_FILE] {
            let path = data.join(name);
            let bytes = match read_capped_bytes(&path, DEDUPE_READ_MAX_BYTES)? {
                Some(bytes) => bytes,
                None => continue,
            };
            // Append-only, newest-last: reverse the parsed lines into newest-first order. Invalid
            // UTF-8 is handled per line, so one damaged line cannot fail the whole load.
            let mut file_rows: Vec<DedupeRow> = bytes
                .split(|byte| *byte == b'\n')
                .filter_map(|chunk| {
                    let chunk = chunk.strip_suffix(b"\r").unwrap_or(chunk);
                    let line = std::str::from_utf8(chunk).ok()?;
                    if line.trim().is_empty() {
                        return None;
                    }
                    decode_line(line).ok()
                })
                .collect();
            file_rows.reverse();
            for row in file_rows {
                if rows.len() == DEDUPE_MAX_ROWS {
                    break;
                }
                rows.push_back(row);
            }
        }
        Ok(Self {
            data: data.to_path_buf(),
            rows,
        })
    }

    /// The newest row for a key, or `None`. The caller supplies the raw key; only its digest is
    /// ever compared, so no raw key is held or written here.
    pub(crate) fn find(&self, key: &str) -> Option<&DedupeRow> {
        let digest = key_digest(key);
        self.rows.iter().find(|row| row.key_sha256 == digest)
    }

    /// Append one validated row, flushing before returning. A current file already at the row cap
    /// is rotated aside first, so the newest [`DEDUPE_MAX_ROWS`] rows survive a reload. If the file
    /// ends in a torn line, a newline is written first so the new row is its own decodable line;
    /// the fragment stays malformed and is skipped on load. The file is created owner-only on Unix
    /// (`0600`) and stays bounded to one JSON line per accept.
    pub(crate) fn push(&mut self, row: &DedupeRow) -> io::Result<()> {
        let current = self.data.join(DEDUPE_FILE);
        let rotated = self.data.join(DEDUPE_ROTATED_FILE);
        if count_lines(&current)? >= DEDUPE_MAX_ROWS {
            rotate(&current, &rotated)?;
        }
        // Check after rotation: a torn tail that was rotated away needs no repair.
        let needs_separator = needs_newline_before_append(&current)?;

        let mut options = fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&current)?;
        if needs_separator {
            file.write_all(b"\n")?;
        }
        writeln!(file, "{}", encode_row(row))?;
        file.flush()?;

        self.rows.push_front(row.clone());
        while self.rows.len() > DEDUPE_MAX_ROWS {
            self.rows.pop_back();
        }
        Ok(())
    }

    /// Rewrite the current file with every surviving row, atomically, through a private temp
    /// sibling; the rotated copy is then removed so no old row can revive on the next load.
    fn rewrite_current(&self) -> io::Result<()> {
        let current = self.data.join(DEDUPE_FILE);
        let rotated = self.data.join(DEDUPE_ROTATED_FILE);
        let (temporary, mut file) = crate::fsutil::create_new_sibling_private(&current)?;
        let written = (|| -> io::Result<()> {
            // In memory is newest-first; the file must be oldest-first.
            for row in self.rows.iter().rev() {
                writeln!(file, "{}", encode_row(row))?;
            }
            file.flush()
        })();
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = fs::rename(&temporary, &current) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        match fs::remove_file(&rotated) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    /// Release a key from both memory and disk. Returns `false` without touching either when the
    /// key is absent. If the temp write or rename fails, the removed rows are put back and the
    /// caller sees `false` rather than a false release. If the later rotated-file removal fails,
    /// the current file is already rewritten while the old rotated copy remains: a narrow residual
    /// documented in the report, not a claim that both files were atomically replaced.
    pub(crate) fn forget(&mut self, key: &str) -> bool {
        let digest = key_digest(key);
        let mut removed: Vec<(usize, DedupeRow)> = Vec::new();
        let mut index = 0;
        self.rows.retain(|row| {
            let keep = row.key_sha256 != digest;
            if !keep {
                removed.push((index, row.clone()));
            }
            index += 1;
            keep
        });
        if removed.is_empty() {
            return false;
        }
        if self.rewrite_current().is_err() {
            for (at, row) in removed {
                self.rows.insert(at.min(self.rows.len()), row);
            }
            return false;
        }
        true
    }

    /// Number of retained rows, newest-first.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no rows are retained. Pairs with [`Self::len`] for callers and for clippy.
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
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

    // ---- Bounded private file-backed log (Task 2) ---------------------------------------------

    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A private temp data dir, removed on drop. No fixture outside a temp dir is touched.
    struct TestData(PathBuf);

    impl TestData {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock is after the epoch")
                .as_nanos();
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "summrise-dedupe-{}-{nanos}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp data dir");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TestData {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn row(key: &str, request: &str, id: &str, accepted_at_ms: u64) -> DedupeRow {
        DedupeRow {
            v: DEDUPE_V,
            key_sha256: key_digest(key),
            request_sha256: request_digest(request),
            id: id.to_owned(),
            accepted_at_ms,
        }
    }

    #[test]
    fn an_absent_log_loads_empty() {
        let dir = TestData::new();
        let log = DedupeLog::load(dir.path()).expect("absent files are not an error");
        assert_eq!(log.len(), 0);
        assert!(log.find("any-key").is_none());
    }

    #[test]
    fn a_log_survives_a_new_instance() {
        let dir = TestData::new();
        let expected = row("restart-key", "cmd --flag", "run-42", 1234);

        let mut first = DedupeLog::load(dir.path()).expect("initial load");
        first.push(&expected).expect("append");
        assert_eq!(first.len(), 1);
        assert_eq!(first.find("restart-key"), Some(&expected));

        // A new instance models the device reopening <data> after a restart.
        let reopened = DedupeLog::load(dir.path()).expect("reload");
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened.find("restart-key"), Some(&expected));
    }

    #[test]
    fn a_torn_tail_and_malformed_lines_are_skipped() {
        let dir = TestData::new();
        let good = row("good-key", "cmd", "run-good", 7);
        let text = format!("garbage\n{}\n{{\"v\":1,\"key_sha", encode_row(&good));
        fs::write(dir.path().join(DEDUPE_FILE), text).expect("seed a damaged ledger");

        let log = DedupeLog::load(dir.path()).expect("damaged lines are skipped, not fatal");
        assert_eq!(log.len(), 1, "exactly one valid row survives");
        assert_eq!(log.find("good-key"), Some(&good));
    }

    #[test]
    fn a_push_after_a_torn_tail_is_durable() {
        let dir = TestData::new();
        let first = row("first-key", "cmd1", "run-first", 1);
        let second = row("second-key", "cmd2", "run-second", 2);
        // A process stopped mid-append left a complete row followed by a fragment with no newline.
        fs::write(
            dir.path().join(DEDUPE_FILE),
            format!("{}\n{{\"v\":1,\"key_sha", encode_row(&first)),
        )
        .expect("seed a torn tail");

        let mut log = DedupeLog::load(dir.path()).expect("load skips the torn fragment");
        assert_eq!(log.len(), 1);
        log.push(&second).expect("push onto a torn tail");

        let reloaded = DedupeLog::load(dir.path()).expect("reload");
        assert_eq!(reloaded.len(), 2, "both complete rows survive");
        assert_eq!(
            reloaded.find("first-key"),
            Some(&first),
            "no valid row lost"
        );
        assert_eq!(
            reloaded.find("second-key"),
            Some(&second),
            "the pushed row is durable after a restart"
        );
        let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger");
        assert!(
            text.lines().any(|line| decode_line(line).is_err()),
            "the torn fragment is still a skipped line, never a valid-looking row"
        );
    }

    #[test]
    fn a_push_onto_a_complete_tail_appends_one_line() {
        let dir = TestData::new();
        let first = row("a-key", "cmd", "run-a", 1);
        let second = row("b-key", "cmd", "run-b", 2);
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        log.push(&first).expect("first append");
        log.push(&second).expect("second append");

        let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger");
        assert_eq!(
            text.lines().count(),
            2,
            "a complete tail needs no separator line"
        );
        let reloaded = DedupeLog::load(dir.path()).expect("reload");
        assert_eq!(reloaded.find("a-key"), Some(&first));
        assert_eq!(reloaded.find("b-key"), Some(&second));
    }

    #[test]
    fn a_torn_tail_after_rotation_is_repaired() {
        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        for i in 0..=DEDUPE_MAX_ROWS {
            log.push(&row(
                &format!("k-{i}"),
                "cmd",
                &format!("run-{i}"),
                i as u64,
            ))
            .expect("append");
        }
        // The 513th push rotated the full file aside; the current file holds one complete row.
        let current = dir.path().join(DEDUPE_FILE);
        let complete = fs::read_to_string(&current).expect("read current");
        assert_eq!(complete.lines().count(), 1);
        fs::write(&current, format!("{complete}{{\"v\":1,\"key_sha"))
            .expect("tear the post-rotation current file");

        let newest = row("k-new", "cmd", "run-new", 9999);
        log.push(&newest)
            .expect("push after a post-rotation torn tail");

        let reloaded = DedupeLog::load(dir.path()).expect("reload");
        assert_eq!(
            reloaded.find(&format!("k-{DEDUPE_MAX_ROWS}")),
            Some(&row(
                &format!("k-{DEDUPE_MAX_ROWS}"),
                "cmd",
                &format!("run-{DEDUPE_MAX_ROWS}"),
                DEDUPE_MAX_ROWS as u64
            )),
            "the last row before the tear is preserved"
        );
        assert_eq!(
            reloaded.find("k-new"),
            Some(&newest),
            "the new row is durable even after rotation"
        );
    }

    #[test]
    fn the_log_rotates_at_the_row_cap_and_keeps_the_newest() {
        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        for i in 0..=DEDUPE_MAX_ROWS {
            log.push(&row(
                &format!("key-{i}"),
                "cmd",
                &format!("run-{i}"),
                i as u64,
            ))
            .expect("append");
        }

        // Rotation leaves the newest rows in the current file and the rest in the rotated one;
        // a fresh load merges them newest-first and keeps only the newest 512.
        let reloaded = DedupeLog::load(dir.path()).expect("reload after rotation");
        assert_eq!(reloaded.len(), DEDUPE_MAX_ROWS);
        assert!(
            reloaded.find(&format!("key-{DEDUPE_MAX_ROWS}")).is_some(),
            "the newest key is retained"
        );
        assert!(
            reloaded.find("key-0").is_none(),
            "the oldest key is evicted"
        );
        assert!(
            dir.path().join(DEDUPE_ROTATED_FILE).is_file(),
            "the full current file was rotated aside"
        );
    }

    #[test]
    fn no_raw_key_or_env_value_reaches_the_file() {
        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        log.push(&row(
            "srm_secret",
            "printf srm_secret TOKEN=srm_secret --flag srm_secret",
            "run-secret",
            9,
        ))
        .expect("append");

        let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger bytes");
        assert!(!text.contains("srm_secret"), "no raw key or arg on disk");
        assert!(!text.contains("TOKEN"), "no env name on disk");
        assert!(!text.contains("printf"), "no command on disk");

        for line in text.lines() {
            let value: serde_json::Value =
                serde_json::from_str(line).expect("a digest-only JSON line");
            let object = value.as_object().expect("each line is an object");
            assert_eq!(object.len(), 5, "exactly the five row fields");
            for field in ["v", "key_sha256", "request_sha256", "id", "accepted_at_ms"] {
                assert!(object.contains_key(field));
            }
            for field in ["key", "command", "args", "env", "stdout", "stderr"] {
                assert!(!object.contains_key(field), "no raw field {field}");
            }
            let decoded = decode_line(line).expect("row decodes");
            assert!(
                is_lower_hex64(&decoded.key_sha256) && is_lower_hex64(&decoded.request_sha256),
                "digests are lowercase 64-hex"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_log_file_is_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        log.push(&row("k", "cmd", "run-1", 1)).expect("append");

        let mode = fs::metadata(dir.path().join(DEDUPE_FILE))
            .expect("ledger metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "no group or other bits on the ledger");
    }

    #[test]
    fn forget_releases_a_key_in_memory_and_on_disk() {
        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        log.push(&row("k1", "r1", "run-1", 1)).expect("append");
        log.push(&row("k2", "r2", "run-2", 2)).expect("append");

        assert!(log.forget("k1"), "a present key is forgotten");
        assert_eq!(log.len(), 1);
        assert!(log.find("k1").is_none());

        let reloaded = DedupeLog::load(dir.path()).expect("reload after forget");
        assert_eq!(reloaded.len(), 1, "the rewrite replaced the on-disk state");
        assert!(
            reloaded.find("k1").is_none(),
            "a forgotten key cannot revive"
        );
        assert!(reloaded.find("k2").is_some(), "the surviving key is intact");

        assert!(
            !log.forget("k1"),
            "forgetting an absent key is a false no-op"
        );
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn a_round_tripped_row_keeps_the_exact_canonical_request_digest() {
        let dir = TestData::new();
        // The exact bytes the caller canonicalized; no re-serialization or key reordering here.
        let canonical = r#"["printf","srm_secret",null,null,{"TOKEN":"srm_secret"},false]"#;
        let expected = row("k", canonical, "run-1", 42);

        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        log.push(&expected).expect("append");
        let reopened = DedupeLog::load(dir.path()).expect("reload");

        let found = reopened.find("k").expect("row survives the round trip");
        assert_eq!(found.key_sha256, key_digest("k"));
        assert_eq!(found.request_sha256, request_digest(canonical));
        assert_eq!(found, &expected);
    }

    #[test]
    fn forget_releases_a_key_that_lives_in_the_rotated_file() {
        let dir = TestData::new();
        let mut log = DedupeLog::load(dir.path()).expect("initial load");
        for i in 0..=DEDUPE_MAX_ROWS {
            log.push(&row(
                &format!("key-{i}"),
                "cmd",
                &format!("run-{i}"),
                i as u64,
            ))
            .expect("append");
        }
        // key-1 was evicted from the current file into the rotated one but is still in memory.
        assert!(log.find("key-1").is_some());
        assert!(log.forget("key-1"));

        let reloaded = DedupeLog::load(dir.path()).expect("reload");
        assert!(
            reloaded.find("key-1").is_none(),
            "rotated key was not revived"
        );
        assert!(reloaded.find(&format!("key-{DEDUPE_MAX_ROWS}")).is_some());
    }
}
