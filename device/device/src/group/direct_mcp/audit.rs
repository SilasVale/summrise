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

/// Bound one stored text field and strip control characters (newlines/tabs/ANSI) so a row is
/// always safe to render and bounded in size (review R9). Never carries a payload or secret.
fn stored_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(max_chars)
        .collect()
}

fn stored_opt(value: Option<&str>, max_chars: usize) -> Option<String> {
    value.map(|value| stored_text(value, max_chars))
}

impl GroupAuditRow {
    pub fn new(facts: RowFacts<'_>) -> Self {
        let method = stored_text(facts.method, 32);
        let tool = stored_opt(facts.tool, 128);
        let outcome = stored_text(facts.outcome, 32);
        let refusal = stored_opt(facts.refusal, 64);
        let sentence = row_sentence(
            &method,
            tool.as_deref(),
            &outcome,
            refusal.as_deref(),
            facts.status,
        );
        Self {
            v: 1,
            scope: "group".to_owned(),
            role: facts.role,
            kind: "call".to_owned(),
            ts_ms: facts.ts_ms,
            trace: stored_text(facts.trace, 64),
            group_id: stored_text(facts.group_id, 64),
            caller: format!("group:{}", stored_text(facts.caller_device_id, 64)),
            caller_device_id: stored_text(facts.caller_device_id, 64),
            target_device_id: stored_text(facts.target_device_id, 64),
            device_id: stored_text(facts.target_device_id, 64),
            door: stored_text(facts.door, 32),
            credential_kind: stored_text(facts.credential_kind, 32),
            credential_id: stored_text(facts.credential_id, 256),
            token_id: stored_text(facts.token_id, 128),
            holder_id: stored_text(facts.holder_id, 256),
            method,
            tool,
            session_id: stored_opt(facts.session_id, 128),
            txn_id: stored_opt(facts.txn_id, 128),
            epoch: facts.epoch,
            duration_ms: facts.duration_ms.min(86_400_000),
            status: facts.status,
            outcome,
            refusal,
            sentence,
            reached: facts.reached,
        }
    }

    /// The call identity this row joins on: `(trace, caller_device_id, target_device_id)`.
    ///
    /// Trace alone is caller-minted and visible to every member, so pairing is bound to the
    /// authenticated caller and target pair: a member that copies another call's trace never
    /// suppresses or pairs with that call's rows (review B3). Rows without a trace never collapse.
    pub fn join_key(&self, fallback: usize) -> String {
        if self.trace.is_empty() {
            format!("\u{0}{fallback}")
        } else {
            format!(
                "{}\u{0}{}\u{0}{}",
                self.trace, self.caller_device_id, self.target_device_id
            )
        }
    }

    /// A stable identity for one served row, used to collapse duplicate fanout copies only.
    fn fingerprint(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.role.as_str(),
            self.trace,
            self.caller_device_id,
            self.target_device_id,
            self.device_id,
            self.method,
            self.tool.as_deref().unwrap_or(""),
            self.holder_id,
            self.credential_id,
            self.session_id.as_deref().unwrap_or(""),
            self.txn_id.as_deref().unwrap_or(""),
            self.status,
            self.outcome,
            self.refusal.as_deref().unwrap_or(""),
            self.duration_ms,
        )
    }

    /// Whether a fanout peer may have served this row: group scope, same group, well-formed
    /// bounded fields, and the row must concern the peer that returned it (caller rows have the
    /// peer as caller; target rows have the peer as target). Invalid rows are dropped, never
    /// displayed or merged (review B3/R9).
    pub fn validate_peer_row(&self, peer: &str, group_id: &str) -> bool {
        let hex64 = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        let hex32 = |value: &str| {
            value.len() == 32
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        self.scope == "group"
            && self.kind == "call"
            && self.group_id == group_id
            && self.ts_ms > 0
            && self.duration_ms <= 86_400_000
            && (100..=599).contains(&self.status)
            && hex64(&self.caller_device_id)
            && hex64(&self.target_device_id)
            && hex64(&self.device_id)
            && self.device_id == self.target_device_id
            && (self.trace.is_empty() || hex32(&self.trace))
            && self.caller.len() <= 128
            && self.caller.starts_with("group:")
            && self.holder_id.len() <= 256
            && self.credential_id.len() <= 256
            && self.token_id.len() <= 128
            && self.tool.as_deref().map_or(true, |tool| tool.len() <= 128)
            && self
                .session_id
                .as_deref()
                .map_or(true, |id| id.len() <= 128)
            && self.txn_id.as_deref().map_or(true, |id| id.len() <= 128)
            && self
                .refusal
                .as_deref()
                .map_or(true, |code| code.len() <= 64)
            && self.sentence.len() <= 200
            && !self.sentence.chars().any(|ch| ch.is_control())
            && matches!(
                self.method.as_str(),
                "tools/call" | "tools/list" | "initialize" | "ping"
            )
            && matches!(
                self.outcome.as_str(),
                "ok" | "error" | "refused" | "timeout" | "sent_unacked"
            )
            && matches!(self.door.as_str(), "page" | "fleet")
            && matches!(self.credential_kind.as_str(), "page_grant" | "fleet_token")
            && match self.role {
                RowRole::Target => self.target_device_id == peer && hex64(peer),
                RowRole::Caller => self.caller_device_id == peer && hex64(peer),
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
    let clean: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let mut bounded: String = clean.chars().take(MAX_SENTENCE_CHARS).collect();
    if clean.chars().count() > MAX_SENTENCE_CHARS {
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

/// Merge Activity rows from several machines per call identity `(trace, caller, target)`.
///
/// Rules (design §6.7, page contract §2.4.3; review B3):
/// - pairing is bound to `(trace, caller_device_id, target_device_id)`, never trace alone: a
///   member reusing another call's trace gets its own rows, and a target row can only pair with
///   caller rows of the same caller+target;
/// - within one pair a caller row and a target row collapse to the **target row** (authoritative
///   for the served result); a caller row whose target never answered (`sent_unacked`) is kept
///   when no target row exists;
/// - duplicate identical copies of one row (fanout overlap) collapse to one; distinct rows for
///   the same pair (e.g. a caller reusing a trace for two tools) are kept and ordered
///   deterministically;
/// - rows with no trace stay separate;
/// - result is newest first (deterministic tiebreak on trace/caller/target/role/tool) and
///   truncated to `limit` (clamped 1..=200).
pub fn merge_rows(rows: Vec<GroupAuditRow>, limit: usize) -> Vec<GroupAuditRow> {
    let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
    let mut grouped: BTreeMap<String, Vec<GroupAuditRow>> = BTreeMap::new();
    for (index, row) in rows.into_iter().enumerate() {
        grouped.entry(row.join_key(index)).or_default().push(row);
    }
    let mut merged: Vec<GroupAuditRow> = Vec::new();
    for mut group in grouped.into_values() {
        // Stable order inside a pair so the chosen rows are deterministic.
        group.sort_by(|left, right| {
            left.ts_ms
                .cmp(&right.ts_ms)
                .then_with(|| left.duration_ms.cmp(&right.duration_ms))
                .then_with(|| left.tool.cmp(&right.tool))
                .then_with(|| left.status.cmp(&right.status))
                .then_with(|| left.outcome.cmp(&right.outcome))
        });
        let targets: Vec<GroupAuditRow> = group
            .iter()
            .filter(|row| row.role == RowRole::Target)
            .cloned()
            .collect();
        let chosen = if targets.is_empty() {
            group
                .into_iter()
                .filter(|row| row.role == RowRole::Caller)
                .collect::<Vec<_>>()
        } else {
            targets
        };
        let mut seen = std::collections::HashSet::new();
        for row in chosen {
            if seen.insert(row.fingerprint()) {
                merged.push(row);
            }
        }
    }
    merged.sort_by(|left, right| {
        right
            .ts_ms
            .cmp(&left.ts_ms)
            .then_with(|| left.trace.cmp(&right.trace))
            .then_with(|| left.caller_device_id.cmp(&right.caller_device_id))
            .then_with(|| left.target_device_id.cmp(&right.target_device_id))
            .then_with(|| left.role.as_str().cmp(right.role.as_str()))
            .then_with(|| left.tool.cmp(&right.tool))
            .then_with(|| left.status.cmp(&right.status))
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
        // Five distinct caller rows (different timestamps/tools) truncated to the limit.
        let rows: Vec<GroupAuditRow> = (0..5)
            .map(|index| {
                let mut row = row(RowRole::Caller, "a", 5 + index, "ok", true);
                row.tool = Some(format!("files.list"));
                row.duration_ms = 40 + index;
                row
            })
            .collect();
        let merged = merge_rows(rows, 2);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].ts_ms, 9);
        assert_eq!(merged[1].ts_ms, 8);
    }

    #[test]
    fn store_round_trips_rotates_and_ignores_foreign_rows() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-group-audit-{}-{}",
            std::process::id(),
            crate::entry::auth::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = GroupAuditStore::with_cap(&dir, 64 * 1024);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            for index in 0..8u64 {
                store
                    .append(&row(
                        RowRole::Target,
                        &format!("{index:032x}"),
                        1_000 + index,
                        "ok",
                        true,
                    ))
                    .await;
            }
            let rows = store.read_newest(200).await;
            assert_eq!(rows.len(), 8);
            assert_eq!(rows[0].ts_ms, 1_007);
            assert!(rows.iter().all(|row| row.scope == "group"));
            assert!(std::fs::metadata(store.path()).is_ok());

            // A foreign-scope line appended directly is skipped by the reader.
            let mut foreign = row(RowRole::Target, &"ff".repeat(16), 2_000, "ok", true);
            foreign.scope = "local".to_owned();
            let mut line = serde_json::to_vec(&foreign).unwrap();
            line.push(b'\n');
            use tokio::io::AsyncWriteExt;
            let mut options = tokio::fs::OpenOptions::new();
            options.append(true);
            #[cfg(unix)]
            {
                options.mode(0o600);
            }
            options
                .open(store.path())
                .await
                .unwrap()
                .write_all(&line)
                .await
                .unwrap();
            let rows = store.read_newest(200).await;
            assert_eq!(rows.len(), 8);
            assert!(rows.iter().all(|row| row.scope == "group"));
        });
        let _ = std::fs::remove_dir_all(&dir);

        // Rotation bounded: a tiny cap keeps only the newest rows, never grows without bound.
        let dir = std::env::temp_dir().join(format!(
            "summrise-group-audit-rot-{}-{}",
            std::process::id(),
            crate::entry::auth::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = GroupAuditStore::with_cap(&dir, 1024);
        runtime.block_on(async {
            for index in 0..12u64 {
                store
                    .append(&row(
                        RowRole::Target,
                        &format!("{index:032x}"),
                        1_000 + index,
                        "ok",
                        true,
                    ))
                    .await;
            }
            let rows = store.read_newest(200).await;
            assert!(!rows.is_empty(), "the newest rows survive rotation");
            assert_eq!(rows[0].ts_ms, 1_011, "newest row is kept");
            assert!(
                rows.len() <= 4,
                "tiny cap bounds retained rows: {}",
                rows.len()
            );
            let current = std::fs::metadata(store.path())
                .map(|meta| meta.len())
                .unwrap_or(0);
            assert!(
                current <= 2048,
                "the live file stays near the cap: {current}"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn paired(
        role: RowRole,
        trace: &str,
        caller: &str,
        target: &str,
        ts: u64,
        tool: &str,
    ) -> GroupAuditRow {
        GroupAuditRow::new(RowFacts {
            role,
            ts_ms: ts,
            trace,
            group_id: &"33".repeat(32),
            caller_device_id: caller,
            target_device_id: target,
            door: "fleet",
            credential_kind: "fleet_token",
            credential_id: "77",
            token_id: "77",
            holder_id: &format!("token:77:{caller}"),
            method: "tools/call",
            tool: Some(tool),
            session_id: None,
            txn_id: None,
            epoch: 3,
            duration_ms: 10,
            status: 200,
            outcome: "ok",
            refusal: None,
            reached: true,
        })
    }

    #[test]
    fn a_reused_trace_never_suppresses_or_pairs_another_callers_rows() {
        let trace = "ab".repeat(16);
        let a = "11".repeat(32);
        let b = "44".repeat(32);
        let t = "22".repeat(32);
        let rows = vec![
            // A -> T: caller row + authoritative target row.
            paired(RowRole::Caller, &trace, &a, &t, 1_000, "files.list"),
            paired(RowRole::Target, &trace, &a, &t, 1_010, "files.list"),
            // B copies A's trace and calls the same target: its own caller row must survive.
            paired(RowRole::Caller, &trace, &b, &t, 1_020, "files.list"),
        ];
        let merged = merge_rows(rows, 50);
        assert_eq!(
            merged.len(),
            2,
            "A pair collapses to target; B caller row stays: {merged:?}"
        );
        let target_a = merged
            .iter()
            .find(|row| row.role == RowRole::Target)
            .expect("target row for A");
        assert_eq!(target_a.caller_device_id, a);
        let caller_b = merged
            .iter()
            .find(|row| row.role == RowRole::Caller)
            .expect("caller row for B");
        assert_eq!(caller_b.caller_device_id, b);
        // Both target rows (A and B reuse) pair only with their own callers.
        let rows = vec![
            paired(RowRole::Caller, &trace, &a, &t, 1_000, "files.list"),
            paired(RowRole::Target, &trace, &a, &t, 1_010, "files.list"),
            paired(RowRole::Target, &trace, &b, &t, 1_020, "files.list"),
        ];
        let merged = merge_rows(rows, 50);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged
                .iter()
                .filter(|row| row.role == RowRole::Target)
                .count(),
            2
        );
    }

    #[test]
    fn distinct_reused_trace_rows_are_kept_and_identical_copies_collapse() {
        let trace = "cd".repeat(16);
        let a = "11".repeat(32);
        let t = "22".repeat(32);
        let rows = vec![
            paired(RowRole::Caller, &trace, &a, &t, 1_000, "files.list"),
            paired(RowRole::Caller, &trace, &a, &t, 1_000, "files.list"),
            paired(RowRole::Target, &trace, &a, &t, 1_010, "files.list"),
            paired(RowRole::Target, &trace, &a, &t, 1_010, "files.list"),
            paired(RowRole::Target, &trace, &a, &t, 1_020, "terminal.create"),
        ];
        let merged = merge_rows(rows, 50);
        assert_eq!(
            merged.len(),
            2,
            "two distinct target tools, one copy each: {merged:?}"
        );
        assert!(merged.iter().all(|row| row.role == RowRole::Target));
    }

    #[test]
    fn peer_rows_must_be_well_formed_and_concern_the_returning_peer() {
        let trace = "ef".repeat(16);
        let peer = "22".repeat(32);
        let caller = "11".repeat(32);
        let group = "33".repeat(32);
        let target_row = paired(RowRole::Target, &trace, &caller, &peer, 1_000, "files.list");
        assert!(target_row.validate_peer_row(&peer, &group));
        let caller_row = paired(RowRole::Caller, &trace, &peer, &caller, 1_000, "files.list");
        assert!(caller_row.validate_peer_row(&peer, &group));
        // A row about another device is dropped.
        let other = paired(
            RowRole::Target,
            &trace,
            &caller,
            &caller,
            1_000,
            "files.list",
        );
        assert!(!other.validate_peer_row(&peer, &group));
        // Foreign scope/group, malformed ids, unknown outcome, control chars in sentence are dropped.
        let mut foreign = target_row.clone();
        foreign.scope = "local".to_owned();
        assert!(!foreign.validate_peer_row(&peer, &group));
        let mut wrong_group = target_row.clone();
        wrong_group.group_id = "44".repeat(32);
        assert!(!wrong_group.validate_peer_row(&peer, &group));
        let mut bad_id = target_row.clone();
        bad_id.caller_device_id = "not-a-device".to_owned();
        assert!(!bad_id.validate_peer_row(&peer, &group));
        let mut bad_outcome = target_row.clone();
        bad_outcome.outcome = "maybe".to_owned();
        assert!(!bad_outcome.validate_peer_row(&peer, &group));
        let mut markup = target_row.clone();
        markup.sentence = "ok\n<script>alert(1)</script>".to_owned();
        assert!(!markup.validate_peer_row(&peer, &group));
    }
}
