//! The hub audit index: the one new store S4b adds, `<hub data>/audit.db`.
//!
//! It is the origin activity index — operator actions, entry auth and the hub entry's MCP call
//! attempts — and the one file the hub entry's `/audit*` reads answer from. It is a **hub-device
//! file** beside the hub's `events.jsonl`, not a central fleet store: each node's journal/audit is
//! the authority for its own rows, and the hub writes no node's file.
//!
//! **ONE WRITER.** The [`AuditLog`] handle is owned by the hub process; every append goes through
//! it: M3b's control actions via [`ControlAudit`], entry auth rows, and S4's MCP doors via the
//! [`McpCallAudit`] [`McpAuditSink`] adapter. Readers are `/audit`, `/audit/export`, `/audit/source`,
//! `/audit/day` and the `/fleet` `FleetDay` seam — all in-process and synchronous. No read appends
//! a row; no `poll`, `device` channel boundary or `entry_route` row is ever written here (R1: the
//! ingress row stays in `events.jsonl`).
//!
//! The record is capped at [`AUDIT_MAX_BYTES`] (8 MiB): retention prunes the oldest rows, so a
//! flood shortens history but never splits it across files. There is no import of the retired
//! console's `audit.db` (R7): the hub index begins at cutover.

mod adapter;
pub(crate) mod record;
pub(crate) mod sentence;
mod store;
pub(crate) mod window;
#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

pub(crate) use adapter::McpCallAudit;
pub(crate) use record::{Caller, Entry, AUDIT_MAX_BYTES};
pub(crate) use store::SourceFacts;
pub(crate) use window::DAY_SCAN_LIMIT;

/// How many appended rows the live broadcast may carry before a slow subscriber is told it lagged.
pub(crate) const LIVE_AUDIT_CAPACITY: usize = 256;

/// The hub audit index: one append-only record, its live broadcast and the hub clock.
///
/// Cheap to clone behind an `Arc`: the same file and the same live stream are shared by the
/// control role's audit adapter, the MCP doors' sink and the read handlers.
pub(crate) struct AuditLog {
    store: Arc<store::Store>,
    /// Every row as it is appended, for a future activity follow (S3b/page follow-up, R10). A
    /// broadcast, not a queue: a lagging subscriber is told it lagged and rereads `/audit`.
    /// Not consumed in T1–T3; kept so the one writer exposes its live stream without a rewire.
    #[allow(dead_code)]
    live: tokio::sync::broadcast::Sender<Value>,
    /// The hub clock, injectable for tests. Control rows carry their own `ts_ms`; MCP rows and
    /// read-time fields (`read_at_ms`, day boundaries) read it here.
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl AuditLog {
    /// Open `<data>/audit.db` at the 8 MiB budget. A store that cannot open is a hub startup
    /// refusal, never a silently dropped index.
    pub(crate) fn open(
        data: &Path,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> io::Result<AuditLog> {
        Self::open_with_limit(data, AUDIT_MAX_BYTES, now)
    }

    /// [`AuditLog::open`] with the retention budget injected, so a unit test can observe pruning
    /// without writing 8 MiB of rows.
    fn open_with_limit(
        data: &Path,
        max_bytes: u64,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> io::Result<AuditLog> {
        let (live, _) = tokio::sync::broadcast::channel(LIVE_AUDIT_CAPACITY);
        Ok(AuditLog {
            store: Arc::new(store::Store::open(data, max_bytes)?),
            live,
            now,
        })
    }

    /// The hub clock, Unix milliseconds.
    pub(crate) fn now_ms(&self) -> u64 {
        (self.now)()
    }

    /// Follow the index as rows are appended. Subscribe before reading the newest rows: a row
    /// written between the two would otherwise be in neither the snapshot nor the stream.
    ///
    /// Each broadcast value is the stored row plus its derived `sentence`; no `ms` latency is
    /// measured here (R10: a future activity stream adds it when it emits the line).
    /// Append many rows in one transaction: test seeding only (the scan-bound export test and
    /// retention tests). Production appends stay one row per call through [`Self::append`].
    #[cfg(test)]
    pub(crate) fn append_many_for_test(&self, values: &[Value]) -> bool {
        self.store.append_many(values)
    }

    #[allow(dead_code)] // R10 live stream; S3b/page follow-up consumes it
    pub(crate) fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.live.subscribe()
    }

    /// Append one row to the index and publish it to followers. `false` when it could not be
    /// written (already reported to stderr); an audit write never fails a call.
    pub(crate) fn append(&self, entry: &Entry<'_>) -> bool {
        let value = match serde_json::to_value(entry) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("summrise-device: could not serialize a hub audit row: {error}");
                return false;
            }
        };
        if !self.store.append(&value) {
            return false;
        }
        let mut live = value;
        live["sentence"] = Value::String(sentence::line_sentence(&live));
        let _ = self.live.send(live);
        true
    }
}

