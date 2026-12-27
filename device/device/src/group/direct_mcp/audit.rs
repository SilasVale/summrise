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
use serde_json::Value;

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
    /// Display name of the credential when the row's writer knows it (a fleet token name, never a
    /// secret). Additive: absent on older rows and on a caller that only has the token hash.
    #[serde(default)]
    pub credential_name: Option<String>,
    /// Stable client id from the verified `X-Summrise-Client-Id` hint. Display attribution and
    /// client-scoped task binding only (never authorization). Additive and omitted from JSON when
    /// absent, so rows written with no header stay byte-for-byte what they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The client's self-reported display name/version from `X-Summrise-Client-Name`/`-Version`
    /// (bounded and sanitised with the `ClientAttribution` rules). Additive; absent when no
    /// client attribution was captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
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
    /// Bounded closed classification of a failed call (for example `executed_failure`,
    /// `run_timeout`, `too_many_sessions`, `tool_error`). Additive; `None` on successes and older
    /// rows. It never carries a tool payload or a raw error message.
    #[serde(default)]
    pub error_kind: Option<String>,
    /// The `runs.exec` run id when the answer named one (or a retryable execution answer did).
    #[serde(default)]
    pub run_id: Option<String>,
    /// The `runs.exec` process exit code when the answer reported one (`None` for timeouts,
    /// signals and calls that never started a process).
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// The task the target execution actually resolved (including an auto task created for that
    /// call), or the task a `task.*` call named. Additive; `None` on older rows, caller rows and
    /// refusals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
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
    pub credential_name: Option<&'a str>,
    pub client_id: Option<&'a str>,
    pub client_name: Option<&'a str>,
    pub client_version: Option<&'a str>,
    pub token_id: &'a str,
    pub holder_id: &'a str,
    pub method: &'a str,
    pub tool: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub txn_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    pub epoch: u64,
    pub duration_ms: u64,
    pub status: u16,
    pub outcome: &'a str,
    pub refusal: Option<&'a str>,
    pub diagnostics: CallDiagnostics,
    pub reached: bool,
}

/// Bounded diagnostics one response contributes to its audit rows. All fields are additive and
/// safe to show: a closed kind word, a run id and a process exit code. No arguments or output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallDiagnostics {
    pub error_kind: Option<String>,
    pub run_id: Option<String>,
    pub exit_code: Option<i32>,
}

/// Classify one target response (or a gateway-local failure response) for the audit row.
///
/// `runs.exec` reports a nonzero exit code or a killed timeout as a tool-level error carrying the
/// `ExecResult` in `structuredContent`; a session/rate limit carries `code`; an invalid request is
/// a JSON-RPC error. The score keeps those distinct instead of collapsing every failure into one
/// generic "returned an error" row. Successes keep the run id and exit code when present so a
/// reader can join the row to the run history.
pub fn diagnostics_from_response(tool: Option<&str>, response: &Value) -> CallDiagnostics {
    let structured = response
        .pointer("/result/structuredContent")
        .and_then(Value::as_object);
    // A successful tool answer is a `content` text block holding the JSON object; the accepted
    // and completed `runs.exec` envelopes live there (not only in `structuredContent`), so the
    // target row's `run_id`/`exit_code` must be read from the JSON content too (A3).
    let content = json_content_object(response);
    let run_id = [structured, content.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|object| run_id_in_object(tool, object).and_then(Value::as_str))
        .and_then(bounded_diagnostic_text)
        .map(str::to_owned);
    let exit_code = [structured, content.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|object| object.get("exit_code"))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    let is_error = response.get("error").is_some()
        || response.pointer("/result/isError").and_then(Value::as_bool) == Some(true);
    if !is_error {
        return CallDiagnostics {
            error_kind: None,
            run_id,
            exit_code,
        };
    }
    let code = structured
        .and_then(|object| object.get("code"))
        .and_then(Value::as_str)
        .and_then(clean_error_kind);
    let cancelled = structured
        .and_then(|object| object.get("cancelled"))
        .and_then(Value::as_bool)
        == Some(true);
    let timed_out = structured
        .and_then(|object| object.get("timed_out"))
        .and_then(Value::as_bool)
        == Some(true);
    let error_kind = if timed_out {
        Some("run_timeout".to_owned())
    } else if cancelled {
        Some(if code.as_deref() == Some("timeout") {
            "timeout".to_owned()
        } else {
            "cancelled".to_owned()
        })
    } else if let Some(code) = code {
        Some(code)
    } else if exit_code.is_some_and(|code| code != 0) {
        Some("executed_failure".to_owned())
    } else if let Some(rpc) = response
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_i64)
    {
        Some(
            match rpc {
                -32602 => "invalid_params",
                -32601 => "unsupported_method",
                -32603 => "internal_error",
                -32001 => "denied",
                _ => "rpc_error",
            }
            .to_owned(),
        )
    } else {
        Some("tool_error".to_owned())
    };
    CallDiagnostics {
        error_kind,
        run_id,
        exit_code,
    }
}

/// The run id one JSON object names: `run_id`, or `id` on a `runs.exec` envelope (accepted,
/// replayed or completed; never another tool's `id`).
fn run_id_in_object<'a>(
    tool: Option<&str>,
    object: &'a serde_json::Map<String, Value>,
) -> Option<&'a Value> {
    object.get("run_id").or_else(|| {
        (tool == Some("runs.exec"))
            .then(|| object.get("id"))
            .flatten()
    })
}

/// The JSON object in a tool answer's first text content block, when it holds one (bounded: the
/// same 16 KiB limit the id extraction uses). Never reads another content block or free text.
pub(crate) fn json_content_object(response: &Value) -> Option<serde_json::Map<String, Value>> {
    let text = response
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .filter(|text| text.len() <= 16 * 1024)?;
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// A closed, bounded kind word: lowercase ASCII, digits and underscores, at most 64 bytes.
fn clean_error_kind(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// A bounded printable run id (never a command or a free-form message).
fn bounded_diagnostic_text(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        None
    } else {
        Some(trimmed)
    }
}

/// The display name of a fleet-token record from a canonical snapshot, when known and printable.
pub fn token_display_name(
    tokens: &[crate::group::fence::TokenRecord],
    token_id: &str,
) -> Option<String> {
    if token_id.is_empty() {
        return None;
    }
    tokens
        .iter()
        .find(|token| token.id == token_id)
        .map(|token| token.name.trim().to_owned())
        .filter(|name| {
            !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
        })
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
            credential_name: stored_opt(facts.credential_name, 80),
            client_id: stored_opt(facts.client_id, 64),
            client_name: stored_opt(facts.client_name, 64),
            client_version: stored_opt(facts.client_version, 32),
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
            error_kind: stored_opt(facts.diagnostics.error_kind.as_deref(), 64),
            run_id: stored_opt(facts.diagnostics.run_id.as_deref(), 128),
            exit_code: facts.diagnostics.exit_code,
            task_id: stored_opt(facts.task_id, 128),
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
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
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
            self.error_kind.as_deref().unwrap_or(""),
            self.run_id.as_deref().unwrap_or(""),
            self.exit_code
                .map(|code| code.to_string())
                .unwrap_or_default(),
            self.credential_name.as_deref().unwrap_or(""),
            self.duration_ms,
            self.client_id.as_deref().unwrap_or(""),
            self.client_name.as_deref().unwrap_or(""),
            self.client_version.as_deref().unwrap_or(""),
            self.task_id.as_deref().unwrap_or(""),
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
            && self.credential_name.as_deref().is_none_or(|name| {
                name.len() <= 256
                    && !name.chars().any(char::is_control)
                    && name.chars().count() <= 80
            })
            && self
                .error_kind
                .as_deref()
                .is_none_or(|kind| clean_error_kind(kind).as_deref() == Some(kind))
            && self.run_id.as_deref().is_none_or(|id| {
                id.len() <= 128 && !id.is_empty() && !id.chars().any(char::is_control)
            })
            && self.holder_id.len() <= 256
            && self.credential_id.len() <= 256
            && self.token_id.len() <= 128
            && self
                .client_id
                .as_deref()
                .is_none_or(crate::mcp::valid_client_id)
            && self.client_name.as_deref().is_none_or(|name| {
                name.chars().count() <= 64 && !name.chars().any(char::is_control)
            })
            && self.client_version.as_deref().is_none_or(|version| {
                version.chars().count() <= 32 && !version.chars().any(char::is_control)
            })
            && self.task_id.as_deref().is_none_or(|id| {
                id.len() <= 128 && !id.is_empty() && !id.chars().any(char::is_control)
            })
            && self.tool.as_deref().is_none_or(|tool| tool.len() <= 128)
            && self.session_id.as_deref().is_none_or(|id| id.len() <= 128)
            && self.txn_id.as_deref().is_none_or(|id| id.len() <= 128)
            && self.refusal.as_deref().is_none_or(|code| code.len() <= 64)
            && self.sentence.len() <= 200
            && !self.sentence.chars().any(|ch| ch.is_control())
            && matches!(
                self.method.as_str(),
                "tools/call" | "tools/list" | "initialize" | "ping"
            )
            && matches!(
                self.outcome.as_str(),
                "ok" | "error" | "refused" | "timeout" | "cancelled" | "sent_unacked"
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

    #[allow(dead_code)] // the audit tests inspect the store file through this path; production only appends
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
    #[allow(dead_code)] // retained for callers/tests that need only the newest page
    pub async fn read_newest(&self, limit: usize) -> Vec<GroupAuditRow> {
        self.read_newest_before(limit, None).await
    }

    /// Read the newest group-scope rows **older than `before_ms`** (exclusive), newest first,
    /// bounded to `limit` (≤200). `None` starts at the newest row. A page reader walks older
    /// pages by passing the oldest `ts_ms` it already holds; the strict bound avoids repeating a
    /// row at the page edge. Malformed or foreign-scope lines are skipped.
    pub async fn read_newest_before(
        &self,
        limit: usize,
        before_ms: Option<u64>,
    ) -> Vec<GroupAuditRow> {
        let (rows, _more) = self.read_page_before(limit, before_ms).await;
        rows
    }

    /// One Activity page: the newest `limit` rows (≤200) older than `before_ms`, plus whether
    /// this store holds at least one more row below the returned page. The reader loads
    /// `limit + 1` in memory so the page flag is exact; no caller can ask for more than 200
    /// rows per page.
    pub async fn read_page_before(
        &self,
        limit: usize,
        before_ms: Option<u64>,
    ) -> (Vec<GroupAuditRow>, bool) {
        let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
        let rows = self.read_rows_before(before_ms).await;
        let has_more = rows.len() > limit;
        let mut page = rows;
        page.truncate(limit);
        (page, has_more)
    }

    /// Every retained group-scope row older than `before_ms`, newest first (unbounded; the caller
    /// truncates one bounded page). Malformed or foreign-scope lines are skipped.
    async fn read_rows_before(&self, before_ms: Option<u64>) -> Vec<GroupAuditRow> {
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
                if row.scope == "group" && before_ms.is_none_or(|before| row.ts_ms < before) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            credential_name: None,
            client_id: None,
            client_name: None,
            client_version: None,
            token_id: "",
            holder_id: "page:c:h",
            method: "tools/call",
            tool: Some("files.list"),
            session_id: None,
            txn_id: None,
            task_id: None,
            epoch: 1,
            duration_ms: 42,
            status: 200,
            outcome,
            refusal: None,
            diagnostics: CallDiagnostics::default(),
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
                row.tool = Some("files.list".to_owned());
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
            credential_name: None,
            client_id: None,
            client_name: None,
            client_version: None,
            token_id: "77",
            holder_id: &format!("token:77:{caller}"),
            method: "tools/call",
            tool: Some(tool),
            session_id: None,
            txn_id: None,
            task_id: None,
            epoch: 3,
            duration_ms: 10,
            status: 200,
            outcome: "ok",
            refusal: None,
            diagnostics: CallDiagnostics::default(),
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

    #[test]
    fn old_rows_deserialize_and_absent_client_and_task_fields_stay_omitted() {
        // A row exactly as a build without A1 serialized it: no client_* and no task_id members.
        let old = json!({
            "v": 1,
            "scope": "group",
            "role": "target",
            "kind": "call",
            "ts_ms": 1_700_000_000_000u64,
            "trace": "ef".repeat(16),
            "group_id": "33".repeat(32),
            "caller": format!("group:{}", "11".repeat(32)),
            "caller_device_id": "11".repeat(32),
            "target_device_id": "22".repeat(32),
            "device_id": "22".repeat(32),
            "door": "fleet",
            "credential_kind": "fleet_token",
            "credential_id": "77",
            "credential_name": "work",
            "token_id": "77",
            "holder_id": "token:77:11",
            "method": "tools/call",
            "tool": "files.list",
            "session_id": null,
            "txn_id": null,
            "epoch": 3,
            "duration_ms": 10,
            "status": 200,
            "outcome": "ok",
            "refusal": null,
            "error_kind": null,
            "run_id": null,
            "exit_code": null,
            "sentence": "ran files.list",
            "reached": true
        });
        let row: GroupAuditRow =
            serde_json::from_value(old).expect("an older row still deserializes");
        assert!(row.client_id.is_none());
        assert!(row.client_name.is_none());
        assert!(row.client_version.is_none());
        assert!(row.task_id.is_none());

        // Absent attribution serializes exactly as before: no new member is written.
        let plain = paired(
            RowRole::Target,
            &"ef".repeat(16),
            &"11".repeat(32),
            &"22".repeat(32),
            1_000,
            "files.list",
        );
        let value = serde_json::to_value(&plain).expect("a row serializes");
        for field in ["client_id", "client_name", "client_version", "task_id"] {
            assert!(
                value.get(field).is_none(),
                "{field} is omitted when absent: {value}"
            );
        }

        // A row carrying the new fields round-trips them and passes peer validation when bounded.
        let mut carrying = plain.clone();
        carrying.client_id = Some("dsh-local".to_owned());
        carrying.client_name = Some("DeepSeek Harness".to_owned());
        carrying.client_version = Some("0.4.0".to_owned());
        carrying.task_id = Some("task-0123456789abcdef-boot-1".to_owned());
        let value = serde_json::to_value(&carrying).expect("a row serializes");
        assert_eq!(value["client_id"], "dsh-local");
        assert_eq!(value["client_name"], "DeepSeek Harness");
        assert_eq!(value["client_version"], "0.4.0");
        assert_eq!(value["task_id"], "task-0123456789abcdef-boot-1");
        let back: GroupAuditRow = serde_json::from_value(value).expect("a new row deserializes");
        assert_eq!(back, carrying);
        let peer = "22".repeat(32);
        let group = "33".repeat(32);
        assert!(carrying.validate_peer_row(&peer, &group));

        // Bounded peer validation still drops malformed/oversized client or task facts.
        let mut bad_id = carrying.clone();
        bad_id.client_id = Some("bad id".to_owned());
        assert!(!bad_id.validate_peer_row(&peer, &group));
        let mut bad_name = carrying.clone();
        bad_name.client_name = Some("n\n".to_owned());
        assert!(!bad_name.validate_peer_row(&peer, &group));
        let mut bad_task = carrying.clone();
        bad_task.task_id = Some("t\n".to_owned());
        assert!(!bad_task.validate_peer_row(&peer, &group));
    }

    #[test]
    fn diagnostics_read_the_run_envelope_from_json_content_as_well_as_structured_content() {
        // Accepted envelope: text content only, no structuredContent.
        let accepted = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"run-acc\",\"state\":\"accepted\",\"accepted\":true}"}]
            }
        });
        let diagnostics = diagnostics_from_response(Some("runs.exec"), &accepted);
        assert_eq!(diagnostics.run_id.as_deref(), Some("run-acc"));
        assert_eq!(diagnostics.exit_code, None);

        // Completed envelope: text content with the ExecResult (id + exit_code).
        let completed = json!({
            "jsonrpc": "2.0", "id": 2,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"run-done\",\"exit_code\":0,\"timed_out\":false}"}]
            }
        });
        let diagnostics = diagnostics_from_response(Some("runs.exec"), &completed);
        assert_eq!(diagnostics.run_id.as_deref(), Some("run-done"));
        assert_eq!(diagnostics.exit_code, Some(0));

        // Another tool's `id` is never a run id (terminal.create's id is a session id).
        let other = json!({
            "jsonrpc": "2.0", "id": 3,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"term-1\",\"kind\":\"pty\"}"}]
            }
        });
        let diagnostics = diagnostics_from_response(Some("terminal.create"), &other);
        assert!(diagnostics.run_id.is_none());
    }

    #[test]
    fn diagnostics_distinguish_exit_timeout_cap_and_success() {
        let success = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"isError": false, "structuredContent": {"id": "run-ok", "exit_code": 0, "timed_out": false}}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &success),
            CallDiagnostics {
                error_kind: None,
                run_id: Some("run-ok".to_owned()),
                exit_code: Some(0)
            }
        );
        let failed = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"isError": true, "structuredContent": {"id": "run-fail", "exit_code": 7, "timed_out": false}}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &failed),
            CallDiagnostics {
                error_kind: Some("executed_failure".to_owned()),
                run_id: Some("run-fail".to_owned()),
                exit_code: Some(7)
            }
        );
        let timeout = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"isError": true, "structuredContent": {"id": "run-slow", "exit_code": null, "timed_out": true}}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &timeout),
            CallDiagnostics {
                error_kind: Some("run_timeout".to_owned()),
                run_id: Some("run-slow".to_owned()),
                exit_code: None
            }
        );
        let cap = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"isError": true, "structuredContent": {"code": "too_many_sessions", "max": 128}}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &cap),
            CallDiagnostics {
                error_kind: Some("too_many_sessions".to_owned()),
                run_id: None,
                exit_code: None
            }
        );
        let invalid = json!({
            "jsonrpc": "2.0", "id": 1,
            "error": {"code": -32602, "message": "invalid arguments"}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &invalid),
            CallDiagnostics {
                error_kind: Some("invalid_params".to_owned()),
                run_id: None,
                exit_code: None
            }
        );
        let generic = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"isError": true, "content": [{"type": "text", "text": "failed"}]}
        });
        assert_eq!(
            diagnostics_from_response(Some("runs.exec"), &generic),
            CallDiagnostics {
                error_kind: Some("tool_error".to_owned()),
                run_id: None,
                exit_code: None
            }
        );
    }

    #[tokio::test]
    async fn read_newest_before_walks_older_pages_without_repeating_the_edge() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-audit-pages-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = GroupAuditStore::new(&dir);
        for ts in [1_000u64, 2_000, 3_000, 4_000] {
            store
                .append(&GroupAuditRow::new(RowFacts {
                    role: RowRole::Caller,
                    ts_ms: ts,
                    trace: &format!("{ts:032x}"),
                    group_id: &"33".repeat(32),
                    caller_device_id: &"11".repeat(32),
                    target_device_id: &"22".repeat(32),
                    door: "fleet",
                    credential_kind: "fleet_token",
                    credential_id: "77",
                    credential_name: Some("work"),
                    client_id: None,
                    client_name: None,
                    client_version: None,
                    token_id: "77",
                    holder_id: "token:77:caller",
                    method: "tools/call",
                    tool: Some("runs.exec"),
                    session_id: None,
                    txn_id: None,
                    task_id: None,
                    epoch: 1,
                    duration_ms: 10,
                    status: 200,
                    outcome: "ok",
                    refusal: None,
                    diagnostics: CallDiagnostics {
                        error_kind: None,
                        run_id: Some(format!("run-{ts}")),
                        exit_code: Some(0),
                    },
                    reached: true,
                }))
                .await;
        }
        let newest = store.read_newest_before(2, None).await;
        assert_eq!(
            newest.iter().map(|row| row.ts_ms).collect::<Vec<_>>(),
            vec![4_000, 3_000]
        );
        let older = store.read_newest_before(2, Some(3_000)).await;
        assert_eq!(
            older.iter().map(|row| row.ts_ms).collect::<Vec<_>>(),
            vec![2_000, 1_000]
        );
        assert_eq!(older[0].credential_name.as_deref(), Some("work"));
        assert_eq!(older[0].run_id.as_deref(), Some("run-2000"));
        assert_eq!(older[0].exit_code, Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
