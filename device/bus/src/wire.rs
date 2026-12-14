//! The wire shape: the schema version and file constants, the plane, the envelope,
//! the reset a stale cursor earns, and the record's own facts.
//!
//! Split from `lib.rs` by cluster.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The wire shape's version. A reader that does not know it must refuse the row, not guess.
pub const SCHEMA_VERSION: u8 = 1;

/// The name of the database inside the directory a [`Bus`] is opened on.
pub const RECORD_FILE: &str = summrise_record::FILE;

/// Kept for callers that asked for a segment size; the record has no segments.
pub const DEFAULT_SEGMENT_BYTES: u64 = 4 * 1024 * 1024;

/// The default retention budget: the bytes of retained envelope JSON.
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Kept for callers that asked for a snapshot cadence; the record needs no snapshots.
pub const DEFAULT_SNAPSHOT_EVERY: u64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plane {
    Control,
    Data,
}

/// One event: the unit the record stores and subscribers receive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u8,
    pub plane: Plane,
    pub seq: u64,
    pub ts: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<Value>,
    #[serde(default)]
    pub payload: Value,
}

/// What a subscriber lost to retention when its cursor fell behind the oldest retained row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reset {
    /// The last sequence that is gone: everything up to it was pruned.
    pub snapshot_seq: u64,
    /// The first lost sequence, inclusive.
    pub lost_from: u64,
    /// The last lost sequence, inclusive.
    pub lost_to: u64,
}

/// What the record reports about itself: the file, its size, its sequence bounds.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RecordFacts {
    /// The database file, as a path a person can open.
    pub path: String,
    /// Its size in bytes, as the filesystem states it.
    pub bytes: u64,
    /// The schema version the record was written with.
    pub schema_version: u8,
    /// The last sequence written. Zero when the record is empty.
    pub last_seq: u64,
    /// The first sequence still retained. Zero when the record is empty.
    pub oldest_seq: u64,
}
