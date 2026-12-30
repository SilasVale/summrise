//! The operation-record store: append-only `<data>/records.jsonl`, replayed into an in-memory
//! index on boot, with optimistic revision checks, idempotency keys, the active and recycle-bin
//! caps, automatic oldest-first recycle-bin cleanup and atomic compaction.
//!
//! **A write touches memory only after it is on disk.** The journal line is appended first; if the
//! append fails the in-memory view is exactly what it was before the call and the caller gets
//! `records_unwritable`. A successful append commits the new record or state into the index under
//! the same lock, so two concurrent writers cannot both take the last active slot.
//!
//! **Compaction never loses the old file on failure.** When the journal exceeds
//! `2 * (active + recycle-bin bytes) + slack` (1 MiB by default) after a successful write, the
//! retained records are rewritten as a fresh snapshot into a brand-new random sibling and renamed
//! over the journal (`create_new_sibling`, the NEW-8 rule). If the rewrite fails the old journal
//! stays in place, the failure is counted and remembered, and the next write retries. The write
//! that triggered it already succeeded, so the failure never turns a durable operation into an
//! error.
//!
//! **Corruption is skipped, not fatal.** A truncated or unparsable line is counted in
//! `skipped_lines` and replay continues with the next line; the device boots. The page can show
//! the count from the usage block `records.list` / `records.search` return.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{json, Value};
use summrise_core::ClientAttribution;

use super::error::RecordsError;
use super::journal::{content_hash, encode_line, is_blank_line, key_hash, line as journal_line};
use super::query::{self, LoopDerived, SearchQuery};
use super::validate::validate_content;
use super::wire::{Actor, Content, JournalLine, Record, RECORD_SCHEMA_VERSION};

/// The active-record count cap.
pub const MAX_ACTIVE: usize = 5_000;
/// The active-record byte cap (64 MiB).
pub const MAX_ACTIVE_BYTES: u64 = 64 * 1024 * 1024;
/// The recycle-bin count cap.
pub const MAX_TRASH: usize = 200;
/// The recycle-bin byte cap (8 MiB).
pub const MAX_TRASH_BYTES: u64 = 8 * 1024 * 1024;
/// The compaction slack added to twice the retained bytes (1 MiB).
pub const COMPACTION_SLACK: u64 = 1024 * 1024;

/// The caps one store enforces. Production uses [`Limits::default`]; tests use a small copy to
/// reach the cap behaviour without writing thousands of records.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Active-record count cap.
    pub max_active: usize,
    /// Active-record byte cap.
    pub max_active_bytes: u64,
    /// Recycle-bin count cap.
    pub max_trash: usize,
    /// Recycle-bin byte cap.
    pub max_trash_bytes: u64,
    /// Compaction slack over `2 * retained_bytes`.
    pub compaction_slack: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_active: MAX_ACTIVE,
            max_active_bytes: MAX_ACTIVE_BYTES,
            max_trash: MAX_TRASH,
            max_trash_bytes: MAX_TRASH_BYTES,
            compaction_slack: COMPACTION_SLACK,
        }
    }
}

/// Server-filled provenance for a new record.
#[derive(Clone, Debug)]
pub struct SaveMeta {
    /// Device clock, Unix ms.
    pub at_ms: i64,
    /// This machine's 16-hex identity.
    pub machine_id: String,
    /// The task that saved it, when one was bound.
    pub task_id: Option<String>,
    /// The captured AI client attribution.
    pub client: Option<ClientAttribution>,
    /// Run ids the task owned at save time.
    pub run_ids: Vec<String>,
    /// Creator (kind and display name); also fills `source`.
    pub author: Actor,
    /// Optional idempotency key.
    pub key: Option<String>,
}

/// A partial content replacement for `records.update`: `None` leaves the field as it is.
#[derive(Clone, Debug, Default)]
pub struct ContentPatch {
    /// New title.
    pub title: Option<String>,
    /// New scenario.
    pub scenario: Option<String>,
    /// New complete step list.
    pub steps: Option<Vec<String>>,
    /// New verification (empty clears).
    pub verification: Option<String>,
    /// New notes (empty clears).
    pub notes: Option<String>,
    /// New complete tag list.
    pub tags: Option<Vec<String>>,
    /// `None`: leave as is; `Some(None)`: clear; `Some(Some(repro))`: replace.
    pub repro: Option<Option<super::wire::Repro>>,
}

/// One page of search/list results plus the machine's usage facts.
#[derive(Clone, Debug)]
pub struct Page {
    /// The summaries, already ranked and limited.
    pub records: Vec<Value>,
    /// How many records matched before the limit cut.
    pub total: usize,
    /// The usage/corruption block.
    pub usage: Value,
}

struct KeyEntry {
    id: String,
    content_hash: String,
}

#[derive(Default)]
struct State {
    records: HashMap<String, Record>,
    keys: HashMap<String, KeyEntry>,
    active_bytes: u64,
    trash_bytes: u64,
    bad_lines: usize,
    journal_bytes: u64,
    compaction_failures: u64,
    last_compaction_error: Option<String>,
    load_error: Option<String>,
}

impl State {
    fn bucket_count(&self, deleted: bool) -> usize {
        self.records
            .values()
            .filter(|record| record.deleted == deleted)
            .count()
    }

    fn remove_record(&mut self, id: &str) -> Option<Record> {
        let record = self.records.remove(id)?;
        let bytes = record.bytes();
        if record.deleted {
            self.trash_bytes = self.trash_bytes.saturating_sub(bytes);
        } else {
            self.active_bytes = self.active_bytes.saturating_sub(bytes);
        }
        self.keys.retain(|_, entry| entry.id != id);
        Some(record)
    }

    fn put_record(&mut self, record: Record) {
        let bytes = record.bytes();
        if let Some(old) = self.records.insert(record.id.clone(), record.clone()) {
            let old_bytes = old.bytes();
            if old.deleted {
                self.trash_bytes = self.trash_bytes.saturating_sub(old_bytes);
            } else {
                self.active_bytes = self.active_bytes.saturating_sub(old_bytes);
            }
        }
        if record.deleted {
            self.trash_bytes += bytes;
        } else {
            self.active_bytes += bytes;
        }
    }
}

/// The operation records of one device, rooted at one data directory.
pub struct Records {
    path: PathBuf,
    state: Mutex<State>,
    boot: String,
    device_prefix: String,
    next_seq: AtomicU64,
    limits: Limits,
    #[cfg(test)]
    fail_next_append: AtomicBool,
    #[cfg(test)]
    fail_next_rewrite: AtomicBool,
}

impl Records {
    /// The store under `data`: the journal is `<data>/records.jsonl`. Replays what is on disk; a
    /// corrupt line is skipped and counted rather than failing the boot.
    pub fn new(data: &Path, boot: &str, device_prefix: &str) -> Records {
        Self::open(data, boot, device_prefix, Limits::default())
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        data: &Path,
        boot: &str,
        device_prefix: &str,
        limits: Limits,
    ) -> Records {
        Self::open(data, boot, device_prefix, limits)
    }

    fn open(data: &Path, boot: &str, device_prefix: &str, limits: Limits) -> Records {
        let path = data.join("records.jsonl");
        let boot = sanitize_boot(boot);
        let device_prefix = prefix_of(device_prefix);
        let (state, next_seq) = load(&path);
        // A sequence number is minted per boot, so reusing one after a restart would collide only
        // when the same boot string is reused (tests); start past anything the journal already
        // holds so ids stay unique in that case too.
        let next = next_seq + 1;
        Records {
            path,
            state: Mutex::new(state),
            boot,
            device_prefix,
            next_seq: AtomicU64::new(next),
            limits,
            #[cfg(test)]
            fail_next_append: AtomicBool::new(false),
            #[cfg(test)]
            fail_next_rewrite: AtomicBool::new(false),
        }
    }

    /// The journal path (tests and diagnostics).
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub(crate) fn fail_next_append(&self) {
        self.fail_next_append.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn fail_next_rewrite(&self) {
        self.fail_next_rewrite.store(true, Ordering::SeqCst);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mint_id(&self) -> String {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        format!("rec-{}-{}-{seq}", self.device_prefix, self.boot)
    }

    /// Append one journal line, failing as `records_unwritable` without touching memory.
    fn append_line(&self, encoded: &str) -> Result<u64, RecordsError> {
        #[cfg(test)]
        if self.fail_next_append.swap(false, Ordering::SeqCst) {
            return Err(RecordsError::Unwritable {
                message: "the test made the append fail".to_owned(),
            });
        }
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|error| RecordsError::Unwritable {
                    message: error.to_string(),
                })?;
            }
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| RecordsError::Unwritable {
                message: error.to_string(),
            })?;
        file.write_all(encoded.as_bytes())
            .map_err(|error| RecordsError::Unwritable {
                message: error.to_string(),
            })?;
        file.flush().map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        Ok(encoded.len() as u64)
    }

    /// Save a new record, or return the record an idempotency key already saved.
    pub fn save(&self, content: Content, meta: SaveMeta) -> Result<Record, RecordsError> {
        let key_display = meta.key.clone();
        let key_hash = meta.key.as_deref().map(key_hash);
        let mut content = content;
        let redacted = super::redaction::redact_content(&mut content);
        validate_content(&mut content)?;
        let content_hash = content_hash(&content);

        let mut state = self.lock();
        if let (Some(hash), Some(key)) = (&key_hash, &key_display) {
            if let Some(entry) = state.keys.get(hash) {
                if entry.content_hash == content_hash {
                    if let Some(existing) = state.records.get(&entry.id) {
                        return Ok(existing.clone());
                    }
                    // The record was purged: forget the stale key entry and save afresh.
                    state.keys.remove(hash);
                } else {
                    return Err(RecordsError::KeyConflict { key: key.clone() });
                }
            }
        }
        let at_ms = meta.at_ms;
        let record = Record {
            schema_version: RECORD_SCHEMA_VERSION,
            id: self.mint_id(),
            revision: 1,
            title: content.title,
            scenario: content.scenario,
            steps: content.steps,
            verification: content.verification,
            notes: content.notes,
            tags: content.tags,
            repro: content.repro,
            created_at_ms: at_ms,
            updated_at_ms: at_ms,
            machine_id: meta.machine_id,
            task_id: meta.task_id,
            client: meta.client,
            run_ids: meta.run_ids,
            source: meta.author.kind.clone(),
            author: meta.author.clone(),
            updated_by: meta.author,
            use_count: 0,
            last_used_at_ms: None,
            redacted,
            deleted: false,
        };
        let bytes = record.bytes();
        if bytes > summrise_core::capabilities::records::RECORD_MAX_BYTES as u64 {
            return Err(RecordsError::Invalid {
                field: "record".to_owned(),
                message: "the record is larger than the 16 KiB cap".to_owned(),
                value: Some(json!(bytes)),
                max: Some(json!(summrise_core::capabilities::records::RECORD_MAX_BYTES)),
                next: "shorten steps/notes or move large details out of the record, then retry; nothing was written".to_owned(),
            });
        }
        let active_count = state.bucket_count(false);
        if active_count + 1 > self.limits.max_active
            || state.active_bytes.saturating_add(bytes) > self.limits.max_active_bytes
        {
            return Err(RecordsError::Full {
                bucket: "active list",
                count: active_count + 1,
                count_max: self.limits.max_active,
                bytes: state.active_bytes.saturating_add(bytes),
                bytes_max: self.limits.max_active_bytes,
            });
        }
        let mut line = journal_line("save", &record.id, at_ms);
        line.actor = Some(record.author.clone());
        line.revision = Some(1);
        line.key_hash = key_hash.clone();
        line.key_content_hash = key_hash.as_ref().map(|_| content_hash.clone());
        line.record = Some(record.clone());
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        let written = self.append_line(&encoded)?;
        if let Some(hash) = &key_hash {
            state.keys.insert(
                hash.clone(),
                KeyEntry {
                    id: record.id.clone(),
                    content_hash: content_hash.clone(),
                },
            );
        }
        state.put_record(record.clone());
        state.journal_bytes += written;
        self.maybe_compact(&mut state);
        Ok(record)
    }

    /// Apply a partial content replacement when `revision` matches; returns the new record.
    pub fn update(
        &self,
        id: &str,
        revision: u64,
        patch: ContentPatch,
        actor: Actor,
        at_ms: i64,
    ) -> Result<Record, RecordsError> {
        let mut state = self.lock();
        let Some(existing) = state.records.get(id).cloned() else {
            return Err(not_found(id));
        };
        if existing.deleted || existing.revision != revision {
            return Err(RecordsError::Conflict {
                id: id.to_owned(),
                revision: existing.revision,
                deleted: existing.deleted,
                action: "update",
            });
        }
        let mut content = existing.content();
        if let Some(title) = patch.title {
            content.title = title;
        }
        if let Some(scenario) = patch.scenario {
            content.scenario = scenario;
        }
        if let Some(steps) = patch.steps {
            content.steps = steps;
        }
        if let Some(verification) = patch.verification {
            content.verification = verification;
        }
        if let Some(notes) = patch.notes {
            content.notes = notes;
        }
        if let Some(tags) = patch.tags {
            content.tags = tags;
        }
        if let Some(repro) = patch.repro {
            content.repro = repro;
        }
        let newly_redacted = super::redaction::redact_content(&mut content);
        validate_content(&mut content)?;
        let mut record = existing.clone();
        record.set_content(content);
        record.revision = existing.revision + 1;
        record.updated_at_ms = at_ms;
        record.updated_by = actor.clone();
        record.redacted = existing.redacted || newly_redacted;
        let old_bytes = existing.bytes();
        let new_bytes = record.bytes();
        if new_bytes > summrise_core::capabilities::records::RECORD_MAX_BYTES as u64 {
            return Err(RecordsError::Invalid {
                field: "record".to_owned(),
                message: "the record is larger than the 16 KiB cap".to_owned(),
                value: Some(json!(new_bytes)),
                max: Some(json!(summrise_core::capabilities::records::RECORD_MAX_BYTES)),
                next: "shorten steps/notes or move large details out of the record, then retry; nothing was written".to_owned(),
            });
        }
        let active_bytes = state
            .active_bytes
            .saturating_sub(old_bytes)
            .saturating_add(new_bytes);
        if active_bytes > self.limits.max_active_bytes {
            return Err(RecordsError::Full {
                bucket: "active list",
                count: state.bucket_count(false),
                count_max: self.limits.max_active,
                bytes: active_bytes,
                bytes_max: self.limits.max_active_bytes,
            });
        }
        let mut line = journal_line("update", id, at_ms);
        line.actor = Some(actor);
        line.revision = Some(record.revision);
        line.record = Some(record.clone());
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        let written = self.append_line(&encoded)?;
        state.put_record(record.clone());
        state.journal_bytes += written;
        self.maybe_compact(&mut state);
        Ok(record)
    }

    /// Move an active record to the recycle bin; a repeated delete at the same revision is
    /// idempotent, and the oldest deleted records are cleaned up when the bin is over its caps.
    pub fn delete(
        &self,
        id: &str,
        revision: u64,
        actor: Actor,
        at_ms: i64,
    ) -> Result<Record, RecordsError> {
        let mut state = self.lock();
        let Some(existing) = state.records.get(id).cloned() else {
            return Err(not_found(id));
        };
        if existing.revision != revision {
            return Err(RecordsError::Conflict {
                id: id.to_owned(),
                revision: existing.revision,
                deleted: existing.deleted,
                action: "delete",
            });
        }
        if existing.deleted {
            return Ok(existing);
        }
        let mut record = existing;
        record.deleted = true;
        record.revision += 1;
        record.updated_at_ms = at_ms;
        record.updated_by = actor.clone();
        let mut line = journal_line("delete", id, at_ms);
        line.actor = Some(actor);
        line.revision = Some(record.revision);
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        let written = self.append_line(&encoded)?;
        state.put_record(record.clone());
        state.journal_bytes += written;
        self.enforce_trash_limit(&mut state, at_ms);
        self.maybe_compact(&mut state);
        Ok(record)
    }

    /// Restore a deleted record from the recycle bin; an already-active record at the same
    /// revision is idempotent.
    pub fn restore(
        &self,
        id: &str,
        revision: u64,
        actor: Actor,
        at_ms: i64,
    ) -> Result<Record, RecordsError> {
        let mut state = self.lock();
        let Some(existing) = state.records.get(id).cloned() else {
            return Err(not_found(id));
        };
        if existing.revision != revision {
            return Err(RecordsError::Conflict {
                id: id.to_owned(),
                revision: existing.revision,
                deleted: existing.deleted,
                action: "restore",
            });
        }
        if !existing.deleted {
            return Ok(existing);
        }
        let bytes = existing.bytes();
        let active_count = state.bucket_count(false);
        if active_count + 1 > self.limits.max_active
            || state.active_bytes.saturating_add(bytes) > self.limits.max_active_bytes
        {
            return Err(RecordsError::Full {
                bucket: "active list",
                count: active_count + 1,
                count_max: self.limits.max_active,
                bytes: state.active_bytes.saturating_add(bytes),
                bytes_max: self.limits.max_active_bytes,
            });
        }
        let mut record = existing;
        record.deleted = false;
        record.revision += 1;
        record.updated_at_ms = at_ms;
        record.updated_by = actor.clone();
        let mut line = journal_line("restore", id, at_ms);
        line.actor = Some(actor);
        line.revision = Some(record.revision);
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        let written = self.append_line(&encoded)?;
        state.put_record(record.clone());
        state.journal_bytes += written;
        self.maybe_compact(&mut state);
        Ok(record)
    }

    /// Read one record. `count_use` makes this an AI `records.get` and increments the use count
    /// (best effort: a use-count append failure never fails the read and leaves the count as it
    /// was).
    pub fn get(&self, id: &str, count_use: bool, at_ms: i64) -> Result<Record, RecordsError> {
        let mut state = self.lock();
        let Some(existing) = state.records.get(id).cloned() else {
            return Err(not_found(id));
        };
        if !count_use {
            return Ok(existing);
        }
        let mut record = existing;
        record.use_count = record.use_count.saturating_add(1);
        record.last_used_at_ms = Some(at_ms);
        let line = journal_line("use", id, at_ms);
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        match self.append_line(&encoded) {
            Ok(written) => {
                state.put_record(record.clone());
                state.journal_bytes += written;
                self.maybe_compact(&mut state);
                Ok(record)
            }
            // The read already succeeded; a failed use-count append is not a failed get.
            Err(_) => Ok(state.records.get(id).cloned().unwrap_or(record)),
        }
    }

    /// Permanently delete one record from the recycle bin (operator-only `records.manage`).
    pub fn purge(&self, id: &str, _actor: Actor, at_ms: i64) -> Result<Record, RecordsError> {
        let mut state = self.lock();
        let Some(existing) = state.records.get(id).cloned() else {
            return Err(not_found(id));
        };
        if !existing.deleted {
            return Err(RecordsError::Conflict {
                id: id.to_owned(),
                revision: existing.revision,
                deleted: false,
                action: "purge",
            });
        }
        let line = journal_line("purge", id, at_ms);
        let encoded = encode_line(&line).map_err(|error| RecordsError::Unwritable {
            message: error.to_string(),
        })?;
        let written = self.append_line(&encoded)?;
        state.remove_record(id);
        state.journal_bytes += written;
        self.maybe_compact(&mut state);
        Ok(existing)
    }

    /// Search/list records. Only the matching candidates are cloned; loop evidence is read after
    /// the store lock is released, so a loop report read can never deadlock against a record write.
    pub fn search(&self, query: &SearchQuery, evidence: &dyn Fn(&str) -> LoopDerived) -> Page {
        let (candidates, has_query) = {
            let state = self.lock();
            let all: Vec<Record> = state.records.values().cloned().collect();
            let (refs, has_query) = query::candidates(&all, query);
            let owned: Vec<(u32, Record)> = refs
                .into_iter()
                .map(|(score, record)| (score, record.clone()))
                .collect();
            (owned, has_query)
        };
        let total = candidates.len();
        let ranked = query::rank(candidates, has_query, query, evidence);
        let records = ranked
            .iter()
            .map(|(_, record, derived)| query::summary(record, derived))
            .collect();
        Page {
            records,
            total,
            usage: self.usage(),
        }
    }

    /// The records most relevant to a new task's title and plan steps, at most `limit`. Only active
    /// records with a lexical match are returned; a failed last loop never hides a match.
    pub fn related(
        &self,
        title: &str,
        plan_steps: &[String],
        limit: usize,
        evidence: &dyn Fn(&str) -> LoopDerived,
    ) -> Vec<Value> {
        if limit == 0 {
            return Vec::new();
        }
        let mut text = title.to_owned();
        for step in plan_steps {
            text.push('\n');
            text.push_str(step);
        }
        let query = SearchQuery {
            query: Some(text),
            tags: Vec::new(),
            task_id: None,
            from_ms: None,
            to_ms: None,
            limit: usize::MAX,
            deleted: false,
        };
        let (candidates, has_query) = {
            let state = self.lock();
            let all: Vec<Record> = state.records.values().cloned().collect();
            let (refs, has_query) = query::candidates(&all, &query);
            let owned: Vec<(u32, Record)> = refs
                .into_iter()
                .map(|(score, record)| (score, record.clone()))
                .collect();
            (owned, has_query)
        };
        if !has_query {
            return Vec::new();
        }
        let ranked = query::rank(candidates, has_query, &query, evidence);
        ranked
            .iter()
            .take(limit)
            .map(|(_, record, derived)| query::related_summary(record, derived))
            .collect()
    }

    /// How many active records are associated with one task.
    pub fn count_for_task(&self, task_id: &str) -> usize {
        let state = self.lock();
        state
            .records
            .values()
            .filter(|record| !record.deleted && record.task_id.as_deref() == Some(task_id))
            .count()
    }

    /// Usage against the caps plus the corruption and compaction facts the page surfaces.
    pub fn usage(&self) -> Value {
        let state = self.lock();
        let active = state.bucket_count(false);
        let deleted = state.bucket_count(true);
        let retained = state.active_bytes + state.trash_bytes;
        let threshold = 2 * retained + self.limits.compaction_slack;
        let mut usage = json!({
            "active": active,
            "active_max": self.limits.max_active,
            "active_bytes": state.active_bytes,
            "active_max_bytes": self.limits.max_active_bytes,
            "deleted": deleted,
            "deleted_max": self.limits.max_trash,
            "deleted_bytes": state.trash_bytes,
            "deleted_max_bytes": self.limits.max_trash_bytes,
            "skipped_lines": state.bad_lines,
            "compaction_failures": state.compaction_failures,
            "compaction_pending": state.journal_bytes > threshold,
        });
        if let Some(error) = &state.last_compaction_error {
            usage["last_compaction_error"] = json!(error);
        }
        if let Some(error) = &state.load_error {
            usage["load_error"] = json!(error);
        }
        usage
    }

    /// Evict the oldest deleted records until the recycle bin is inside its count and byte caps.
    /// A purge line that cannot be appended leaves that record (and the rest) in place; the next
    /// delete retries.
    fn enforce_trash_limit(&self, state: &mut State, at_ms: i64) {
        loop {
            let count = state.bucket_count(true);
            let bytes = state.trash_bytes;
            if count <= self.limits.max_trash && bytes <= self.limits.max_trash_bytes {
                break;
            }
            let Some((id, _)) = state
                .records
                .values()
                .filter(|record| record.deleted)
                .map(|record| (record.id.clone(), record.updated_at_ms))
                .min_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
            else {
                break;
            };
            let line = journal_line("purge", &id, at_ms);
            let encoded = match encode_line(&line) {
                Ok(encoded) => encoded,
                Err(_) => break,
            };
            match self.append_line(&encoded) {
                Ok(written) => {
                    state.remove_record(&id);
                    state.journal_bytes += written;
                }
                Err(_) => break,
            }
        }
    }

    /// Rewrite the journal as a snapshot when it outgrew `2 * retained + slack` (after a write).
    /// The triggering write is already durable, so a failed rewrite is logged/counted and retried.
    fn maybe_compact(&self, state: &mut State) {
        let retained = state.active_bytes + state.trash_bytes;
        let threshold = 2 * retained + self.limits.compaction_slack;
        if state.journal_bytes <= threshold {
            return;
        }
        match self.rewrite_snapshot(state) {
            Ok(bytes) => {
                state.journal_bytes = bytes;
                state.last_compaction_error = None;
            }
            Err(error) => {
                state.compaction_failures += 1;
                state.last_compaction_error = Some(error);
            }
        }
    }

    fn rewrite_snapshot(&self, state: &State) -> Result<u64, String> {
        #[cfg(test)]
        if self.fail_next_rewrite.swap(false, Ordering::SeqCst) {
            return Err("the test made the rewrite fail".to_owned());
        }
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
        }
        // Retain every record (active and recycle bin) oldest first; each snapshot line is a
        // `save`, so replaying the snapshot reproduces the view including `deleted` and use counts.
        let mut records: Vec<&Record> = state.records.values().collect();
        records.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut keys_by_record: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
        for (hash, entry) in &state.keys {
            if state.records.contains_key(&entry.id) {
                keys_by_record
                    .entry(entry.id.as_str())
                    .or_default()
                    .push((hash.as_str(), entry.content_hash.as_str()));
            }
        }
        let (temporary, mut file) =
            crate::fsutil::create_new_sibling(&self.path).map_err(|error| error.to_string())?;
        let write = (|| -> std::io::Result<u64> {
            let mut total = 0u64;
            for record in &records {
                let keys = keys_by_record.get(record.id.as_str());
                let key_list: Vec<(&str, &str)> = keys.cloned().unwrap_or_default();
                if key_list.is_empty() {
                    let mut line = journal_line("save", &record.id, record.updated_at_ms);
                    line.actor = Some(record.author.clone());
                    line.revision = Some(record.revision);
                    line.record = Some((*record).clone());
                    let mut encoded =
                        serde_json::to_string(&line).map_err(std::io::Error::other)?;
                    encoded.push('\n');
                    file.write_all(encoded.as_bytes())?;
                    total += encoded.len() as u64;
                } else {
                    for (hash, content_hash) in key_list {
                        let mut line = journal_line("save", &record.id, record.updated_at_ms);
                        line.actor = Some(record.author.clone());
                        line.revision = Some(record.revision);
                        line.key_hash = Some(hash.to_owned());
                        line.key_content_hash = Some(content_hash.to_owned());
                        line.record = Some((*record).clone());
                        let mut encoded =
                            serde_json::to_string(&line).map_err(std::io::Error::other)?;
                        encoded.push('\n');
                        file.write_all(encoded.as_bytes())?;
                        total += encoded.len() as u64;
                    }
                }
            }
            file.sync_all()?;
            Ok(total)
        })();
        let total = match write {
            Ok(total) => total,
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(&temporary);
                return Err(error.to_string());
            }
        };
        drop(file);
        if let Err(error) = fs::rename(&temporary, &self.path) {
            let _ = fs::remove_file(&temporary);
            return Err(error.to_string());
        }
        Ok(total)
    }
}

fn not_found(id: &str) -> RecordsError {
    RecordsError::NotFound {
        id: id.to_owned(),
        well_formed: id.starts_with("rec-") && id.len() >= 8 && id.len() <= 128,
    }
}

fn sanitize_boot(boot: &str) -> String {
    let cleaned: String = boot
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    if cleaned.is_empty() {
        "boot".to_owned()
    } else {
        cleaned
    }
}

fn prefix_of(device_prefix: &str) -> String {
    let cleaned: String = device_prefix
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(16)
        .collect();
    if cleaned.is_empty() {
        "0000000000000000".to_owned()
    } else {
        cleaned
    }
}

fn seq_from_id(id: &str) -> Option<u64> {
    let tail = id.rsplit('-').next()?;
    tail.parse::<u64>().ok()
}

/// Read the journal into a fresh state, skipping and counting corrupt lines. Returns the state and
/// the highest id sequence seen.
fn load(path: &Path) -> (State, u64) {
    let mut state = State::default();
    let mut max_seq = 0u64;
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (state, 0),
        Err(error) => {
            state.load_error = Some(error.to_string());
            return (state, 0);
        }
    };
    state.journal_bytes = bytes.len() as u64;
    for raw in bytes.split(|byte| *byte == b'\n') {
        if is_blank_line(raw) {
            continue;
        }
        let raw = if raw.last() == Some(&b'\r') {
            &raw[..raw.len() - 1]
        } else {
            raw
        };
        let Ok(line) = serde_json::from_slice::<JournalLine>(raw) else {
            state.bad_lines += 1;
            continue;
        };
        if line.v != 1 || line.id.is_empty() || line.id.len() > 128 {
            state.bad_lines += 1;
            continue;
        }
        if let Some(seq) = seq_from_id(&line.id) {
            max_seq = max_seq.max(seq);
        }
        apply_line(&mut state, line);
    }
    (state, max_seq)
}

fn apply_line(state: &mut State, mut line: JournalLine) {
    match line.op.as_str() {
        "save" | "update" => {
            let Some(mut record) = line.record.take() else {
                state.bad_lines += 1;
                return;
            };
            record.id = line.id.clone();
            record.schema_version = RECORD_SCHEMA_VERSION;
            if record.revision == 0 {
                record.revision = line.revision.unwrap_or(1);
            }
            if line.op == "save" {
                if let (Some(hash), Some(content_hash)) =
                    (line.key_hash.take(), line.key_content_hash.take())
                {
                    state.keys.insert(
                        hash,
                        KeyEntry {
                            id: record.id.clone(),
                            content_hash,
                        },
                    );
                }
            }
            state.put_record(record);
        }
        "delete" => {
            let Some(mut record) = state.records.get(&line.id).cloned() else {
                return;
            };
            if record.deleted {
                return;
            }
            record.deleted = true;
            record.revision = line.revision.unwrap_or(record.revision + 1);
            record.updated_at_ms = line.at_ms;
            if let Some(actor) = line.actor {
                record.updated_by = actor;
            }
            state.put_record(record);
        }
        "restore" => {
            let Some(mut record) = state.records.get(&line.id).cloned() else {
                return;
            };
            if !record.deleted {
                return;
            }
            record.deleted = false;
            record.revision = line.revision.unwrap_or(record.revision + 1);
            record.updated_at_ms = line.at_ms;
            if let Some(actor) = line.actor {
                record.updated_by = actor;
            }
            state.put_record(record);
        }
        "use" => {
            let Some(mut record) = state.records.get(&line.id).cloned() else {
                return;
            };
            record.use_count = record.use_count.saturating_add(1);
            record.last_used_at_ms = Some(line.at_ms);
            state.put_record(record);
        }
        "purge" => {
            state.remove_record(&line.id);
        }
        _ => {
            state.bad_lines += 1;
        }
    }
}
