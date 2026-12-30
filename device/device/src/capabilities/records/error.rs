//! Why a record operation was refused or failed: closed codes, a sentence that names the real
//! cause and a concrete next step, and the bounded structured facts a client can act on.
//!
//! The closed codes are the contract (`docs/CONNECT-MCP.md` "Operation records"):
//! `record_invalid`, `record_not_found`, `record_conflict`, `record_key_conflict`, `records_full`,
//! `records_unwritable`, plus `record_state` for an operation that does not apply to the record's
//! current bucket (purging an active record, updating a deleted one). No message ever echoes a
//! caller value; a length or count is the measured number, never the content.

use std::fmt;

use serde_json::{json, Value};

/// Why a record operation was refused or failed.
#[derive(Debug)]
pub enum RecordsError {
    /// The supplied record content failed validation; nothing was written.
    Invalid {
        /// The field (or `repro.actions[i].arguments` path) that failed.
        field: String,
        /// What is wrong, without echoing the value.
        message: String,
        /// The measured value (a length or count) when the problem is a bound.
        value: Option<Value>,
        /// The bound that failed, when there is one.
        max: Option<Value>,
        /// The concrete next step.
        next: String,
    },
    /// No record with that id exists (or it was permanently purged).
    NotFound {
        /// The id the caller named.
        id: String,
        /// Whether the id is a record id the device would have minted.
        well_formed: bool,
    },
    /// The supplied revision is not the record's current revision (or the record is in a bucket
    /// the operation does not apply to).
    Conflict {
        /// The record id.
        id: String,
        /// The record's actual revision right now.
        revision: u64,
        /// Whether the record is in the recycle bin.
        deleted: bool,
        /// What the caller attempted (`update`, `delete`, `restore`, `purge`).
        action: &'static str,
    },
    /// The same idempotency key was reused for different content.
    KeyConflict {
        /// The idempotency key the caller reused (short and caller-supplied; bounded at input).
        key: String,
    },
    /// The active list or the recycle bin is at its count or byte cap.
    Full {
        /// `active` or `recycle bin`.
        bucket: &'static str,
        /// Current count after the refused operation.
        count: usize,
        /// Count cap.
        count_max: usize,
        /// Current bytes after the refused operation.
        bytes: u64,
        /// Byte cap.
        bytes_max: u64,
    },
    /// The journal could not be written; the in-memory view was left unchanged.
    Unwritable {
        /// The underlying error, bounded.
        message: String,
    },
}

impl RecordsError {
    /// The closed code carried in `error.data.code` and the audit refusal kind.
    pub fn code(&self) -> &'static str {
        match self {
            RecordsError::Invalid { .. } => "record_invalid",
            RecordsError::NotFound {
                well_formed: false, ..
            } => "record_not_found",
            RecordsError::NotFound { .. } => "record_not_found",
            RecordsError::Conflict {
                action: "purge", ..
            } => "record_state",
            RecordsError::Conflict { .. } => "record_conflict",
            RecordsError::KeyConflict { .. } => "record_key_conflict",
            RecordsError::Full {
                bucket: "recycle bin",
                ..
            } => "records_full",
            RecordsError::Full { .. } => "records_full",
            RecordsError::Unwritable { .. } => "records_unwritable",
        }
    }

    /// The concrete next step the client should take.
    pub fn next(&self) -> &'static str {
        match self {
            RecordsError::Invalid { .. } => {
                "fix the named field and retry; nothing was written"
            }
            RecordsError::NotFound { .. } => {
                "use records.search or records.list to find the id"
            }
            RecordsError::Conflict { action: "purge", .. } => {
                "use records.delete first to move the record to the recycle bin, then purge it"
            }
            RecordsError::Conflict { .. } => {
                "call records.get to read the current revision, then retry with it"
            }
            RecordsError::KeyConflict { .. } => {
                "use a new key or resend the identical content"
            }
            RecordsError::Full { bucket: "recycle bin", .. } => {
                "restore or purge old records; the recycle bin auto-cleans the oldest deleted records"
            }
            RecordsError::Full { .. } => {
                "delete old or low-value records with records.delete (they move to the recycle bin and free active space), then retry"
            }
            RecordsError::Unwritable { .. } => {
                "check the data directory permissions and free disk space, then retry"
            }
        }
    }

    /// The bounded structured facts carried beside the sentence.
    pub fn data(&self) -> Value {
        match self {
            RecordsError::Invalid {
                field,
                message,
                value,
                max,
                next,
            } => {
                let mut data = json!({
                    "code": "record_invalid",
                    "field": field,
                    "message": message,
                    "next": next,
                });
                if let Some(value) = value {
                    data["value"] = value.clone();
                }
                if let Some(max) = max {
                    data["max"] = max.clone();
                }
                data
            }
            RecordsError::NotFound { id, well_formed } => json!({
                "code": "record_not_found",
                "id": id,
                "well_formed": well_formed,
                "next": self.next(),
            }),
            RecordsError::Conflict {
                id,
                revision,
                deleted,
                action,
            } => json!({
                "code": self.code(),
                "id": id,
                "action": action,
                "current_revision": revision,
                "deleted": deleted,
                "next": self.next(),
            }),
            RecordsError::KeyConflict { key } => json!({
                "code": "record_key_conflict",
                "key": key,
                "next": self.next(),
            }),
            RecordsError::Full {
                bucket,
                count,
                count_max,
                bytes,
                bytes_max,
            } => json!({
                "code": "records_full",
                "bucket": bucket,
                "count": count,
                "count_max": count_max,
                "bytes": bytes,
                "bytes_max": bytes_max,
                "next": self.next(),
            }),
            RecordsError::Unwritable { message } => json!({
                "code": "records_unwritable",
                "message": message,
                "next": self.next(),
            }),
        }
    }
}

impl fmt::Display for RecordsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordsError::Invalid {
                field,
                message,
                value,
                max,
                ..
            } => {
                write!(f, "{field}: {message}")?;
                match (value, max) {
                    (Some(value), Some(max)) => write!(f, " (value {value}, limit {max})")?,
                    (Some(value), None) => write!(f, " (value {value})")?,
                    (None, Some(max)) => write!(f, " (limit {max})")?,
                    (None, None) => {}
                }
                Ok(())
            }
            RecordsError::NotFound { id, .. } => write!(f, "no operation record named {id}"),
            RecordsError::Conflict {
                id,
                revision,
                deleted,
                action,
            } => write!(
                f,
                "cannot {action} record {id}: it is at revision {revision} and deleted={deleted}"
            ),
            RecordsError::KeyConflict { key } => {
                write!(
                    f,
                    "idempotency key {key} was already used for different content"
                )
            }
            RecordsError::Full {
                bucket,
                count,
                count_max,
                bytes,
                bytes_max,
            } => write!(
                f,
                "the {bucket} is full: {count}/{count_max} records, {bytes}/{bytes_max} bytes"
            ),
            RecordsError::Unwritable { message } => {
                write!(f, "the records journal is not writable: {message}")
            }
        }
    }
}

impl std::error::Error for RecordsError {}
