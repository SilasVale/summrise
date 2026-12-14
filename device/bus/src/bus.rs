//! The bus itself: the record and its live fan-out, opened, published to, read
//! from and subscribed to.
//!
//! Split from `lib.rs` by cluster.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use summrise_record::{Record, Row};
use tokio::sync::broadcast;

use super::{
    envelope_of, import_legacy, moment_ms, Envelope, Plane, RecordFacts, Reset, Subscription,
    DEFAULT_MAX_BYTES, DEFAULT_SEGMENT_BYTES, DEFAULT_SNAPSHOT_EVERY, RECORD_FILE, SCHEMA_VERSION,
};

/// The record and its live fan-out. One writer, one sequence.
pub struct Bus {
    dir: PathBuf,
    record: Record,
    /// Serializes sequence assignment with the insert, so two publishers cannot claim one sequence.
    publish: Mutex<()>,
    tx: broadcast::Sender<Arc<Envelope>>,
}

impl Bus {
    /// Open (or create) the record in `dir`, at `dir/record.db`.
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        Self::open_with(dir, DEFAULT_SEGMENT_BYTES, DEFAULT_MAX_BYTES)
    }

    /// Open with an explicit retention budget. `segment_bytes` is accepted for callers that still
    /// pass it; the record has no segments.
    pub fn open_with(
        dir: impl AsRef<Path>,
        segment_bytes: u64,
        max_bytes: u64,
    ) -> io::Result<Self> {
        Self::open_with_snapshot(dir, segment_bytes, max_bytes, DEFAULT_SNAPSHOT_EVERY)
    }

    /// Open with a snapshot cadence. The cadence is ignored: a record needs no snapshots.
    pub fn open_with_snapshot(
        dir: impl AsRef<Path>,
        _segment_bytes: u64,
        max_bytes: u64,
        _snapshot_every: u64,
    ) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        let record = Record::open(&dir, max_bytes)?;
        import_legacy(&dir, &record)?;
        let (tx, _) = broadcast::channel(1024);
        Ok(Self {
            dir,
            record,
            publish: Mutex::new(()),
            tx,
        })
    }

    /// The directory the record lives in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Publish one control-plane event.
    pub fn publish(&self, kind: &str, payload: Value) -> io::Result<Envelope> {
        self.publish_on(Plane::Control, kind, None, payload)
    }

    /// Publish one event on `plane`.
    pub fn publish_on(
        &self,
        plane: Plane,
        kind: &str,
        subject: Option<Value>,
        payload: Value,
    ) -> io::Result<Envelope> {
        self.publish_traced(plane, kind, subject, None, payload)
    }

    /// Publish a control-plane event whose `trace.call` names the call it belongs to.
    pub fn publish_traced(
        &self,
        plane: Plane,
        kind: &str,
        subject: Option<Value>,
        call: Option<&str>,
        payload: Value,
    ) -> io::Result<Envelope> {
        self.publish_traced_at(
            plane,
            kind,
            subject,
            call,
            &chrono::Utc::now().to_rfc3339(),
            payload,
        )
    }

    /// Publish a traced event with an explicit moment (the import path needs it).
    pub fn publish_traced_at(
        &self,
        plane: Plane,
        kind: &str,
        subject: Option<Value>,
        call: Option<&str>,
        ts: &str,
        payload: Value,
    ) -> io::Result<Envelope> {
        let envelope = Envelope {
            v: SCHEMA_VERSION,
            plane,
            seq: 0,
            ts: ts.to_owned(),
            kind: kind.to_owned(),
            subject,
            trace: call.map(|call| serde_json::json!({ "call": call })),
            payload,
        };
        self.append(envelope)
    }

    /// Give the envelope its sequence, store it, and fan it out after the commit.
    pub(super) fn append(&self, mut envelope: Envelope) -> io::Result<Envelope> {
        let _sequence = self
            .publish
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let seq = self.record.last_seq() + 1;
        envelope.seq = seq;
        let json = serde_json::to_string(&envelope)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.record.insert(&Row {
            seq,
            ts_ms: moment_ms(&envelope.ts),
            json,
        })?;
        let _ = self.tx.send(Arc::new(envelope.clone()));
        Ok(envelope)
    }

    /// A subscriber from `from_seq` inclusive: the retained tail first, then live events,
    /// deduplicated by `seq`.
    pub fn subscribe(&self, from_seq: u64) -> io::Result<Subscription> {
        let rx = self.tx.subscribe();
        let replay: Vec<Envelope> = self
            .record
            .read_from(from_seq)?
            .iter()
            .map(envelope_of)
            .collect::<io::Result<_>>()?;
        let last = replay.last().map(|event| event.seq).unwrap_or(0);
        Ok(Subscription {
            replay: replay.into(),
            rx,
            last,
        })
    }

    /// The rows whose moment falls in `[from_ms, to_ms)`, newest first, at most `limit`, and
    /// whether the range held more.
    pub fn read_between(
        &self,
        from_ms: u64,
        to_ms: u64,
        limit: usize,
    ) -> io::Result<(Vec<Envelope>, bool)> {
        let (rows, more) = self.record.between(from_ms, to_ms, limit)?;
        Ok((
            rows.iter().map(envelope_of).collect::<io::Result<_>>()?,
            more,
        ))
    }

    /// The last durable sequence. Zero when the record is empty.
    pub fn last_seq(&self) -> u64 {
        self.record.last_seq()
    }

    /// The first sequence still retained. Zero when the record is empty.
    pub fn oldest_seq(&self) -> u64 {
        self.record.oldest_seq()
    }

    /// The newest `limit` retained rows, newest first.
    pub fn scan_newest(&self, limit: usize) -> io::Result<Vec<Envelope>> {
        self.record.newest(limit)?.iter().map(envelope_of).collect()
    }

    /// A page of the record, newest first: up to `limit` retained rows older than `before_seq`,
    /// and whether a retained row lies below the page.
    pub fn read_window(
        &self,
        before_seq: Option<u64>,
        limit: usize,
    ) -> io::Result<(Vec<Envelope>, bool)> {
        let (rows, more) = self.record.window(before_seq, limit)?;
        Ok((
            rows.iter().map(envelope_of).collect::<io::Result<_>>()?,
            more,
        ))
    }

    /// The lost range for a subscriber whose cursor is `from`, or `None` when that cursor is still
    /// inside the retained window (or the record is empty).
    pub fn reset(&self, from: u64) -> Option<Reset> {
        let oldest = self.oldest_seq();
        if oldest == 0 || from >= oldest {
            return None;
        }
        Some(Reset {
            snapshot_seq: oldest - 1,
            lost_from: from,
            lost_to: oldest - 1,
        })
    }

    /// The oldest and newest moments the record retains, each when it has a row.
    pub fn span(&self) -> io::Result<(Option<i64>, Option<i64>)> {
        self.record.span()
    }

    /// The record's own facts: where it is, how big, and which sequences it holds.
    pub fn facts(&self) -> io::Result<RecordFacts> {
        let path = self.dir.join(RECORD_FILE);
        let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        Ok(RecordFacts {
            path: path.display().to_string(),
            bytes,
            schema_version: SCHEMA_VERSION,
            last_seq: self.last_seq(),
            oldest_seq: self.oldest_seq(),
        })
    }

    /// Copy the record to `path` (`VACUUM INTO`).
    pub fn backup_to(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.record.backup_to(path)
    }

    /// `PRAGMA integrity_check`.
    pub fn check(&self) -> io::Result<()> {
        self.record.check()
    }
}
