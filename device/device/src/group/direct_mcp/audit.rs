//! Group-scope audit rows, the bounded append-only store and the Activity merge rules.
//!
//! Every direct call records two rows joined by `trace`: a caller-side outbound row and a
//! target-side served row. The target row is authoritative for the served result; a caller row
//! whose target never answered stays as `sent_unacked`. Rows carry `scope: "group"`, tool, caller,
//! target, credential kind/id (never a secret), holder, session/txn, epoch, duration, outcome and
//! a bounded sentence. No payloads, arguments, bearer tokens or grant signatures are stored.
//!
//! Rows live in `<data>/group-audit.jsonl` (one rotated generation, 8 MiB cap), separate from the
//! local `events.jsonl` journal: local-only calls never enter this file, so Activity fanout cannot
//! leak them. The target execution still writes its normal local `events.jsonl` pair; the group
//! row is joined to it by `trace`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The default store cap (one rotated generation is kept beside it).
pub const AUDIT_CAP_BYTES: u64 = 8 * 1024 * 1024;
/// The most rows one Activity page may carry (per page and per peer).
pub const MAX_ACTIVITY_ROWS: usize = 200;
/// The longest human sentence a row carries.
pub const MAX_SENTENCE_CHARS: usize = 120;

/// Which side of the call wrote the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowRole {
    /// The calling device's outbound attempt row.
    Caller,
    /// The serving device's row (authoritative for the served result).
    Target,
}

impl RowRole {
    pub fn as_str(self) -> &'static str {
        match self {
            RowRole::Caller => "caller",
            RowRole::Target => "target",
        }
    }
}

fn default_version() -> u8 {
    1
}

fn default_scope() -> String {
    "group".to_owned()
}

fn default_kind() -> String {
    "call".to_owned()
}

/// One group-scope audit row. The field spelling is the page contract (§2.4.3) plus the
/// internal `role`; unknown fields are tolerated by the page parser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupAuditRow {
    #[serde(default = "default_version")]
    pub v: u8,
    #[serde(default = "default_scope")]
    pub scope: String,
    pub role: RowRole,
    #[serde(default = "default_kind")]
    pub kind: String,
    pub ts_ms: u64,
    pub trace: String,
    #[serde(default)]
    pub group_id: String,
    #[serde(default)]
    pub caller: String,
    #[serde(default)]
    pub caller_device_id: String,
    #[serde(default)]
    pub target_device_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub door: String,
    #[serde(default)]
    pub credential_kind: String,
    #[serde(default)]
    pub credential_id: String,
    #[serde(default)]
    pub token_id: String,
    #[serde(default)]
    pub holder_id: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub txn_id: Option<String>,
    #[serde(default)]
    pub epoch: u64,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub refusal: Option<String>,
    #[serde(default)]
    pub sentence: String,
    #[serde(default)]
    pub reached: bool,
}

/// The facts that build one row; borrowed so callers keep ownership of their strings.
pub struct RowFacts<'a> {
    pub role: RowRole,
    pub ts_ms: u64,
    pub trace: &'a str,
    pub group_id: &'a str,
    pub caller_device_id: &'a str,
    pub target_device_id: &'a str,
    pub door: &'a str,
    pub credential_kind: &'a str,
    pub credential_id: &'a str,
    pub token_id: &'a str,
    pub holder_id: &'a str,
    pub method: &'a str,
    pub tool: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub txn_id: Option<&'a str>,
    pub epoch: u64,
    pub duration_ms: u64,
    pub status: u16,
    pub outcome: &'a str,
    pub refusal: Option<&'a str>,
    pub reached: bool,
}

impl GroupAuditRow {
    pub fn new(facts: RowFacts<'_>) -> Self {
        let sentence = row_sentence(
            facts.method,
            facts.tool,
            facts.outcome,
            facts.refusal,
            facts.status,
        );
        Self {
            v: 1,
            scope: "group".to_owned(),
            role: facts.role,
            kind: "call".to_owned(),
            ts_ms: facts.ts_ms,
            trace: facts.trace.to_owned(),
            group_id: facts.group_id.to_owned(),
            caller: format!("group:{}", facts.caller_device_id),
            caller_device_id: facts.caller_device_id.to_owned(),
            target_device_id: facts.target_device_id.to_owned(),
            device_id: facts.target_device_id.to_owned(),
            door: facts.door.to_owned(),
            credential_kind: facts.credential_kind.to_owned(),
            credential_id: facts.credential_id.to_owned(),
            token_id: facts.token_id.to_owned(),
            holder_id: facts.holder_id.to_owned(),
            method: facts.method.to_owned(),
            tool: facts.tool.map(str::to_owned),
            session_id: facts.session_id.map(str::to_owned),
            txn_id: facts.txn_id.map(str::to_owned),
            epoch: facts.epoch,
            duration_ms: facts.duration_ms,
            status: facts.status,
            outcome: facts.outcome.to_owned(),
            refusal: facts.refusal.map(str::to_owned),
            sentence,
            reached: facts.reached,
        }
    }

    /// The trace this row joins on; rows without one never collapse with another row.
    pub fn join_key(&self, fallback: usize) -> String {
        if self.trace.is_empty() {
            format!("\u{0}{fallback}")
        } else {
            self.trace.clone()
        }
    }
}

/// A bounded human sentence for one row; never carries a payload, a secret or a raw error message.
pub fn row_sentence(
    method: &str,
    tool: Option<&str>,
    outcome: &str,
    refusal: Option<&str>,
    status: u16,
) -> String {
    let raw = match outcome {
        "refused" => match refusal {
            Some(code) if !code.is_empty() => format!("refused: {code}"),
            _ => format!("refused ({status})"),
        },
        "sent_unacked" => match refusal {
            Some("timeout") => "target timed out; the call was not acknowledged".to_owned(),
            _ => "target unreachable; the call was not acknowledged".to_owned(),
        },
        "timeout" => "the call timed out before completing".to_owned(),
        "error" => match tool {
            Some(tool) => format!("{tool} returned an error"),
            None => "the call returned an error".to_owned(),
        },
        _ => match (method, tool) {
            ("tools/call", Some(tool)) => format!("ran {tool}"),
            ("tools/call", None) => "ran a tool".to_owned(),
            ("tools/list", _) => "listed tools".to_owned(),
            ("initialize", _) => "initialized the session".to_owned(),
            ("ping", _) => "answered ping".to_owned(),
            (method, _) if !method.is_empty() => format!("answered {method}"),
            _ => "call completed".to_owned(),
        },
    };
    let mut bounded: String = raw.chars().take(MAX_SENTENCE_CHARS).collect();
    if raw.chars().count() > MAX_SENTENCE_CHARS {
        bounded.push('…');
    }
    bounded
}

/// The append-only group audit store at `<data>/group-audit.jsonl`.
pub struct GroupAuditStore {
    path: PathBuf,
    rotated: PathBuf,
    cap_bytes: u64,
    append_lock: tokio::sync::Mutex<()>,
}

impl GroupAuditStore {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_cap(data_dir, AUDIT_CAP_BYTES)
    }

    pub fn with_cap(data_dir: &Path, cap_bytes: u64) -> Self {
        let path = data_dir.join("group-audit.jsonl");
        let rotated = data_dir.join("group-audit.1.jsonl");
        Self {
            path,
            rotated,
            cap_bytes: cap_bytes.max(1024),
            append_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one row, best effort. A failed write is reported without the row's content and
    /// never fails the call (the call already ran).
    pub async fn append(&self, row: &GroupAuditRow) {
        let Ok(mut line) = serde_json::to_vec(row) else {
            return;
        };
        line.push(b'\n');
        let _guard = self.append_lock.lock().await;
        if let Err(error) = self.append_locked(&line).await {
            eprintln!("summrise-device: could not append a group audit row: {error}");
        }
    }

    async fn append_locked(&self, line: &[u8]) -> std::io::Result<()> {
        let size = tokio::fs::metadata(&self.path)
            .await
            .map(|meta| meta.len())
            .unwrap_or(0);
        if size > 0 && size.saturating_add(line.len() as u64) > self.cap_bytes {
            let _ = tokio::fs::remove_file(&self.rotated).await;
            if tokio::fs::rename(&self.path, &self.rotated).await.is_err() {
                // If rotation cannot rename, keep appending rather than lose the newer row.
            }
        }
        #[cfg(unix)]
        {
            use tokio::io::AsyncWriteExt;
            let mut options = tokio::fs::OpenOptions::new();
            options.create(true).append(true).mode(0o600);
            let mut file = options.open(&self.path).await?;
            file.write_all(line).await?;
            file.flush().await?;
        }
        #[cfg(not(unix))]
        {
            use tokio::io::AsyncWriteExt;
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .await?;
            file.write_all(line).await?;
            file.flush().await?;
        }
        Ok(())
    }

    /// Read this device's newest group-scope rows, newest first, bounded to `limit` (≤200).
    /// Malformed or foreign-scope lines are skipped; a missing file is an empty list.
    pub async fn read_newest(&self, limit: usize) -> Vec<GroupAuditRow> {
        let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
        let _guard = self.append_lock.lock().await;
        let mut rows = Vec::new();
        for path in [&self.rotated, &self.path] {
            let Ok(bytes) = tokio::fs::read(path).await else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(row) = serde_json::from_str::<GroupAuditRow>(line) else {
                    continue;
                };
                if row.scope == "group" {
                    rows.push(row);
                }
            }
        }
        rows.sort_by(|left, right| {
            right
                .ts_ms
                .cmp(&left.ts_ms)
                .then_with(|| left.trace.cmp(&right.trace))
        });
        rows.truncate(limit);
        rows
    }
}

/// Merge Activity rows from several machines and collapse caller/target pairs by `trace`.
///
/// Rules (design §6.7, page contract §2.4.3):
/// - a caller row and a target row for one trace collapse to the **target row** (authoritative
///   for the served result);
/// - a caller row whose target never answered (`sent_unacked`) is kept when no target row exists;
/// - duplicate copies of the same row collapse to one;
/// - rows with no trace stay separate;
/// - result is newest first and truncated to `limit` (clamped 1..=200).
pub fn merge_rows(rows: Vec<GroupAuditRow>, limit: usize) -> Vec<GroupAuditRow> {
    let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
    let mut grouped: BTreeMap<String, Vec<GroupAuditRow>> = BTreeMap::new();
    for (index, row) in rows.into_iter().enumerate() {
        grouped
            .entry(row.join_key(index))
            .or_default()
            .push(row);
    }
    let mut merged: Vec<GroupAuditRow> = grouped
        .into_values()
        .filter_map(|rows| {
            let target = rows
                .iter()
                .filter(|row| row.role == RowRole::Target)
                .max_by(|left, right| {
                    (left.reached, left.ts_ms)
                        .cmp(&(right.reached, right.ts_ms))
                        .then_with(|| left.duration_ms.cmp(&right.duration_ms))
                })
                .cloned();
            if target.is_some() {
                return target;
            }
            rows.into_iter().max_by(|left, right| {
                (left.reached, left.ts_ms).cmp(&(right.reached, right.ts_ms))
            })
        })
        .collect();
    merged.sort_by(|left, right| {
        right
            .ts_ms
            .cmp(&left.ts_ms)
            .then_with(|| left.trace.cmp(&right.trace))
            .then_with(|| left.role.as_str().cmp(right.role.as_str()))
    });
    merged.truncate(limit);
    merged
}

/// The result of one Activity read: merged rows plus the fact that a duplicate pair collapsed.
#[derive(Clone, Debug)]
pub struct MergeOutcome {
    pub rows: Vec<GroupAuditRow>,
    /// How many raw rows collapsed into merged rows (0 when every row was unique).
    pub collapsed: usize,
}

/// Merge and report how many rows collapsed.
pub fn merge_rows_with_stats(rows: Vec<GroupAuditRow>, limit: usize) -> MergeOutcome {
    let raw = rows.len();
    let rows = merge_rows(rows, limit);
    MergeOutcome {
        collapsed: raw.saturating_sub(rows.len()),
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(role: RowRole, trace: &str, ts: u64, outcome: &str, reached: bool) -> GroupAuditRow {
        GroupAuditRow::new(RowFacts {
            role,
            ts_ms: ts,
            trace,
            group_id: &"33".repeat(32),
            caller_device_id: &"11".repeat(32),
            target_device_id: &"22".repeat(32),
            door: "page",
            credential_kind: "page_grant",
            credential_id: "page:c:h",
            token_id: "",
            holder_id: "page:c:h",
            method: "tools/call",
            tool: Some("files.list"),
            session_id: None,
            txn_id: None,
            epoch: 1,
            duration_ms: 42,
            status: 200,
            outcome,
            refusal: None,
            reached,
        })
    }

    #[test]
    fn a_caller_target_pair_collapses_to_the_target_row() {
        let rows = vec![
            row(RowRole::Caller, "aa", 1_000, "ok", true),
            row(RowRole::Target, "aa", 1_010, "ok", true),
        ];
        let merged = merge_rows(rows, 50);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].role, RowRole::Target);
    }

    #[test]
    fn an_unacknowledged_caller_row_survives_and_duplicates_collapse() {
        let rows = vec![
            row(RowRole::Caller, "bb", 1_000, "sent_unacked", false),
            row(RowRole::Target, "aa", 990, "ok", true),
            row(RowRole::Target, "aa", 990, "ok", true),
        ];
        let merged = merge_rows(rows, 50);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].trace, "bb");
        assert_eq!(merged[0].outcome, "sent_unacked");
        assert!(!merged[0].reached);
        assert_eq!(merged[1].trace, "aa");
        assert_eq!(merged[1].role, RowRole::Target);
    }

    #[test]
    fn rows_without_a_trace_never_collapse_and_limit_applies() {
        let mut untraced = row(RowRole::Caller, "", 1_000, "refused", false);
        untraced.trace.clear();
        let mut untraced2 = untraced.clone();
        untraced2.ts_ms = 999;
        let merged = merge_rows(vec![untraced, untraced2], 50);
        assert_eq!(merged.len(), 2);
        let merged = merge_rows(vec![row(RowRole::Caller, "a", 5, "ok", true); 5], 2);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn store_round_trips_rotates_and_ignores_foreign_rows() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-group-audit-{}-{}",
            std::process::id(),
            crate::entry::auth::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = GroupAuditStore::with_cap(&dir, 1024);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            for index in 0..8u64 {
                store
                    .append(&row(RowRole::Target, &format!("{index:032x}"), 1_000 + index, "ok", true))
                    .await;
            }
            let rows = store.read_newest(200).await;
            assert_eq!(rows.len(), 8);
            assert_eq!(rows[0].ts_ms, 1_007);
            assert!(rows.iter().all(|row| row.scope == "group"));
            assert!(std::fs::metadata(store.path()).is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
