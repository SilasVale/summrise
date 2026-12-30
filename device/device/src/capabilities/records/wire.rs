//! The operation-record wire shapes: the stored record, its content half, the `repro` action list
//! and the append-only journal line.
//!
//! The content half (`Content`) is what a caller supplies and what the server validates, redacts
//! and hashes; the full `Record` adds server-owned provenance (`id`, revision, times, machine,
//! task, client, run ids, author, use count). A journal line names one operation and carries the
//! record it writes (for `save`/`update`) or the revision it assigns (for `delete`/`restore`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use summrise_core::ClientAttribution;

/// The record schema version written into every record and accepted on replay.
pub const RECORD_SCHEMA_VERSION: u32 = 1;

/// The journal line version.
pub const JOURNAL_VERSION: u32 = 1;

/// Who wrote or changed a record: the closed kind (`ai` or `operator`) and its display name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    /// `ai` or `operator`.
    pub kind: String,
    /// A bounded display name (a client name or `operator`).
    pub name: String,
}

impl Actor {
    /// `ai` for an AI door's credential, `operator` for the local page / console operator.
    pub fn for_holder(holder: &summrise_core::Holder, client: Option<&ClientAttribution>) -> Actor {
        let operator = matches!(
            holder.kind,
            summrise_core::HolderKind::Panel
                | summrise_core::HolderKind::Page
                | summrise_core::HolderKind::Console
                | summrise_core::HolderKind::Grant
        );
        if operator {
            return Actor {
                kind: "operator".to_owned(),
                name: "operator".to_owned(),
            };
        }
        let name = client
            .map(|client| client.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| match holder.kind {
                summrise_core::HolderKind::Token => "fleet token".to_owned(),
                _ => "local-ai".to_owned(),
            });
        Actor {
            kind: "ai".to_owned(),
            name,
        }
    }
}

/// What a repro action expects from its tool call.
///
/// Every present field must hold for the action to pass; an empty `expect` is the same as omitting
/// it. `exit_code` is exact; `output_matches` / `output_not_matches` are case-insensitive regular
/// expressions over the action's output text; `ok: true` requires the call itself not to fail.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReproExpect {
    /// The exact process exit code a `runs.exec` action must return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Case-insensitive regular expression that must match the action output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_matches: Option<String>,
    /// Case-insensitive regular expression that must not match the action output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_not_matches: Option<String>,
    /// `true`: the tool call must not fail (a nonzero run exit is a failure). Only `true` is legal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

impl ReproExpect {
    /// Whether nothing at all is expected (the caller omitted `expect` or sent `{}`).
    pub fn is_empty(&self) -> bool {
        self.exit_code.is_none()
            && self.output_matches.is_none()
            && self.output_not_matches.is_none()
            && self.ok.is_none()
    }
}

/// One action of a repro: a whitelisted tool, its arguments and an optional expectation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReproAction {
    /// The tool name the loop whitelist must permit (`runs.exec`, `files.read`, ...).
    pub tool: String,
    /// The tool's own arguments as a JSON object; validated against that tool's schema.
    pub arguments: serde_json::Map<String, Value>,
    /// What a passing call must satisfy; absent means "the call succeeds (and a run exits 0)".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<ReproExpect>,
}

/// A record's machine-readable reproduction plan: the directory all paths must stay inside plus
/// 1..=20 ordered actions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repro {
    /// The directory every path/working directory in the actions must resolve inside.
    pub workspace_root: String,
    /// The ordered actions, 1..=20.
    pub actions: Vec<ReproAction>,
}

/// The caller-supplied content of a record: the part that is validated, redacted and hashed for
/// idempotency. Provenance is added by the store and is never part of the content hash.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Content {
    /// One-line title, 1..=120 characters.
    pub title: String,
    /// When to use the procedure, 1..=1000 characters.
    pub scenario: String,
    /// Ordered steps, 1..=20 entries of 1..=500 characters.
    pub steps: Vec<String>,
    /// How to confirm success, 0..=1000 characters.
    #[serde(default)]
    pub verification: String,
    /// Pitfalls and preconditions, 0..=1000 characters.
    #[serde(default)]
    pub notes: String,
    /// Retrieval tags, 0..=16 entries of 1..=64 characters.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional repro actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repro: Option<Repro>,
}

/// One stored operation record: content plus server-owned provenance and evidence counters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Record schema version (1).
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// `rec-<device16>-<boot>-<seq>`.
    #[serde(default)]
    pub id: String,
    /// Optimistic-concurrency revision: starts at 1; content edits, delete and restore increment it.
    #[serde(default = "default_revision")]
    pub revision: u64,
    /// One-line title.
    pub title: String,
    /// When to use the procedure.
    pub scenario: String,
    /// Ordered steps.
    pub steps: Vec<String>,
    /// How to confirm success (human-readable; `repro.expect` is the machine check).
    #[serde(default)]
    pub verification: String,
    /// Pitfalls and notes.
    #[serde(default)]
    pub notes: String,
    /// Retrieval tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional repro actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repro: Option<Repro>,
    /// Creation time (device clock, Unix ms).
    #[serde(default)]
    pub created_at_ms: i64,
    /// Last content/state change time.
    #[serde(default)]
    pub updated_at_ms: i64,
    /// The 16-hex machine id of the device that owns the record.
    #[serde(default)]
    pub machine_id: String,
    /// The task that saved the record, when one was bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// The AI client attribution captured when the record was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientAttribution>,
    /// Run ids the task owned when the record was saved (references only, never outputs).
    #[serde(default)]
    pub run_ids: Vec<String>,
    /// `ai` or `operator`.
    #[serde(default = "default_source")]
    pub source: String,
    /// The first creator.
    #[serde(default)]
    pub author: Actor,
    /// The last content/state changer (update, delete, restore).
    #[serde(default)]
    pub updated_by: Actor,
    /// How many AI `records.get` calls read this record.
    #[serde(default)]
    pub use_count: u64,
    /// When the last AI `records.get` read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_ms: Option<i64>,
    /// Whether the server redacted at least one credential-shaped span before storing.
    #[serde(default)]
    pub redacted: bool,
    /// Whether the record is in the recycle bin.
    #[serde(default)]
    pub deleted: bool,
}

fn default_schema_version() -> u32 {
    RECORD_SCHEMA_VERSION
}
fn default_revision() -> u64 {
    1
}
fn default_source() -> String {
    "ai".to_owned()
}

impl Record {
    /// The content half of this record.
    pub fn content(&self) -> Content {
        Content {
            title: self.title.clone(),
            scenario: self.scenario.clone(),
            steps: self.steps.clone(),
            verification: self.verification.clone(),
            notes: self.notes.clone(),
            tags: self.tags.clone(),
            repro: self.repro.clone(),
        }
    }

    /// Replace this record's content fields from `content` (provenance is left alone).
    pub fn set_content(&mut self, content: Content) {
        self.title = content.title;
        self.scenario = content.scenario;
        self.steps = content.steps;
        self.verification = content.verification;
        self.notes = content.notes;
        self.tags = content.tags;
        self.repro = content.repro;
    }

    /// The record's serialized size in bytes, the size the active/recycle-bin byte caps count.
    pub fn bytes(&self) -> u64 {
        serde_json::to_vec(self)
            .map(|bytes| bytes.len() as u64)
            .unwrap_or(0)
    }
}

/// One append-only journal line in `<data>/records.jsonl`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalLine {
    /// Journal line version (1).
    pub v: u32,
    /// `save`, `update`, `delete`, `restore`, `use` or `purge`.
    pub op: String,
    /// The record id the operation names.
    pub id: String,
    /// Device clock, Unix ms.
    pub at_ms: i64,
    /// Who did it, when the operation names an actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
    /// The revision assigned by `delete`/`restore`; the record also carries it on `save`/`update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The record written by `save`/`update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Record>,
    /// SHA-256 hex of the idempotency key that created a `save`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hash: Option<String>,
    /// SHA-256 hex of the redacted content the key first saved (kept across compaction so a retry
    /// is still recognised after the record itself was updated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_content_hash: Option<String>,
}
