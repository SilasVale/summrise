//! The unauthenticated-refusal log at `<data>/denials.db`.
//!
//! A request that fails authentication never reaches an action: a bad operator token, a missing or
//! expired session, a bad device token, or a registration proof that does not verify. Those
//! attempts are worth recording — they are how an operator sees someone probing the console — but
//! they are the one kind of traffic an unauthenticated caller can generate at will, so they must
//! not be able to push the authenticated audit out of its record.
//!
//! Two coarse defences:
//!
//! * a separate record, `denials.db`, with its own 2 MiB cap, so `audit.db` is untouchable by
//!   unauthenticated traffic (a legacy `denials.jsonl` and its rotation are imported once);
//! * at most [`DENIALS_PER_WINDOW`] lines in any [`DENIAL_WINDOW_MS`] window. The first denial after
//!   a window ends writes one `denied` line with status 429 and `detail: "suppressed N"` for the
//!   N refusals the previous window suppressed, then starts the next window. The summary is
//!   written lazily, with the next denial: this log has no clock of its own, and the console's
//!   clock is what every line records.
//!
//! The line shape is the audit [`Entry`]: the same facts, a different audience.

use std::path::Path;

use serde::Serialize;

use crate::audit::Entry;
use crate::jsonl::JsonLines;

/// The denial record's retention budget: the rows' JSON bytes.
pub(crate) const DENIALS_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// How many denial lines one window may hold before the rest are suppressed.
pub(crate) const DENIALS_PER_WINDOW: u32 = 100;

/// The length of the rate-limit window.
pub(crate) const DENIAL_WINDOW_MS: u64 = 60_000;

/// The record's name under the data directory.
const DENIALS_FILE: &str = "denials.db";

/// The presented credential's length as a coarse class.
///
/// A class separates the shapes an operator cares about (no value at all, a short secret, a
/// token-shaped one, a long grant envelope) without recording an exact count. The exact length
/// is not a secret, but it is also not a fact this log needs.
pub(crate) fn length_class(len: usize) -> &'static str {
    match len {
        0 => "0",
        1..=15 => "1-15",
        16..=31 => "16-31",
        32..=63 => "32-63",
        64..=127 => "64-127",
        128..=255 => "128-255",
        _ => "256+",
    }
}

/// What a refusal can say about the caller beyond the audit [`Entry`]: facts derived from the
/// presented credential and the connection, never the credential itself.
///
/// The fingerprint is the first eight hex characters of SHA-256 over the whole presented value.
/// It is one-way, and 32 bits is enough to match a line against the token store (which hashes the
/// same way) without being a secret anyone could replay. The length is a class, not a count.
#[derive(Serialize)]
pub(crate) struct CredentialFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) credential_fp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) credential_len: Option<&'static str>,
    /// The route template the refusal was written on, never the caller's path segment.
    pub(crate) route: String,
    /// The peer address the console saw. It comes from the connection, not from a header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
}

/// One denial line: the audit [`Entry`]'s shape plus the attribution the audit does not carry.
///
/// Both halves are flattened, so an old reader sees the same keys it always saw and a new line is
/// the same object with extra optional keys.
#[derive(Serialize)]
pub(crate) struct DenialLine<'a> {
    #[serde(flatten)]
    pub(crate) entry: &'a Entry<'a>,
    #[serde(flatten)]
    pub(crate) credential: Option<&'a CredentialFacts>,
}

/// The denial log and the window its writer is counting in.
pub(crate) struct Denials {
    file: JsonLines,
    window: tokio::sync::Mutex<Window>,
}

/// The current minute's count. `start_ms` is the window's first denial; the window rolls forward
/// to the time of the first denial after it ends.
struct Window {
    start_ms: u64,
    written: u32,
    suppressed: u64,
}

impl Denials {
    /// The denial file under `data`.
    pub(crate) fn new(data: &Path) -> Denials {
        Denials {
            file: JsonLines::new(data.join(DENIALS_FILE), DENIALS_MAX_BYTES),
            window: tokio::sync::Mutex::new(Window {
                start_ms: 0,
                written: 0,
                suppressed: 0,
            }),
        }
    }

    /// Record one refusal with the attribution a bearer door could derive, if any.
    ///
    /// A refusal that arrives after the window ends first writes the previous window's summary, so
    /// the suppressed count is never silently lost while the console keeps receiving traffic.
    pub(crate) async fn append_attributed(
        &self,
        entry: &Entry<'_>,
        credential: Option<&CredentialFacts>,
    ) {
        let mut window = self.window.lock().await;

        if entry.ts_ms.saturating_sub(window.start_ms) >= DENIAL_WINDOW_MS {
            if window.suppressed > 0 {
                let detail = format!("suppressed {}", window.suppressed);
                self.file
                    .append(&DenialLine {
                        entry: &Entry {
                            ts_ms: entry.ts_ms,
                            kind: "denied",
                            device_id: None,
                            status: 429,
                            detail: Some(detail.as_str()),
                            tool: None,
                            token_id: None,
                            caller: None,
                            trace: None,
                            txn: None,
                            machine_seq: None,
                            actor: None,
                        },
                        credential: None,
                    })
                    .await;
            }
            *window = Window {
                start_ms: entry.ts_ms,
                written: 0,
                suppressed: 0,
            };
        }

        if window.written < DENIALS_PER_WINDOW {
            window.written += 1;
            self.file.append(&DenialLine { entry, credential }).await;
        } else {
            window.suppressed += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The record's lines, newest first, read straight from `denials.db` through the record's own
    /// API: the `/denials` route that used to expose them retired in T4b.
    fn read_denials(dir: &Path) -> Vec<Value> {
        let record = summrise_record::Record::open_file(dir.join("denials.db"), u64::MAX)
            .expect("the denial record opens");
        let mut lines: Vec<Value> = record
            .read_from(0)
            .expect("the denial record reads")
            .iter()
            .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
            .collect();
        lines.reverse();
        lines
    }

    /// A directory this test owns, removed with it.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "summrise-console-denials-{}-{label}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The pre-record files are still found from the record's name: `denials.db` derives
    /// `denials.jsonl` and its one rotation, imports both in generation order, and leaves them on
    /// disk. A second open imports nothing again.
    #[tokio::test]
    async fn a_legacy_jsonl_denials_log_is_imported_once() {
        let dir = TempDir::new("import");
        std::fs::write(
            dir.0.join("denials.1.jsonl"),
            format!("{}\n", serde_json::json!({ "ts_ms": 1, "kind": "denied" })),
        )
        .expect("the rotated file writes");
        std::fs::write(
            dir.0.join("denials.jsonl"),
            format!("{}\n", serde_json::json!({ "ts_ms": 2, "kind": "denied" })),
        )
        .expect("the old file writes");

        let _denials = Denials::new(&dir.0);
        let lines = read_denials(&dir.0);
        assert_eq!(lines.len(), 2, "both old lines were imported: {lines:?}");
        assert_eq!(lines[0]["ts_ms"], serde_json::json!(2), "newest first");
        assert_eq!(lines[1]["ts_ms"], serde_json::json!(1));
        assert!(
            dir.0.join("denials.db").exists(),
            "the record takes the name"
        );

        let _again = Denials::new(&dir.0);
        assert_eq!(
            read_denials(&dir.0).len(),
            2,
            "a second open does not import again"
        );
        assert!(
            dir.0.join("denials.jsonl").exists() && dir.0.join("denials.1.jsonl").exists(),
            "the old files stay on disk"
        );
    }
}
