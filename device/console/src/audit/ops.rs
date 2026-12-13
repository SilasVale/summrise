//! The Ops replay ring and its gap vocabulary, split out of the audit record.
//!
//! [`OpsReplayBuffer`] retains the newest rows of the Ops stream and answers a reconnecting
//! viewer's cursor with the events it still holds plus explicit [`GapEvent`] markers for the
//! spans it no longer holds. The record file itself stays in the parent module; this ring is
//! the stream's memory, not its history.

use std::collections::VecDeque;

use serde::Serialize;
use serde_json::Value;

use super::OPS_GAP_HISTORY_CAPACITY;

/// The closed reason vocabulary of an Ops `gap` (backend §2). No other reason is emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum GapReason {
    /// A bounded ring evicted an event, or a cursor fell behind the retained window.
    BroadcastLag,
    /// The cursor names another boot or host epoch: restart from newest, never reorder.
    JournalReset,
    /// The reported half was lost; no device fact is inferred from the silence.
    HeartbeatLost,
    /// The relay went down; the viewer has a last-known view, not a live one.
    RelayDown,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl GapReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            GapReason::BroadcastLag => "broadcast_lag",
            GapReason::JournalReset => "journal_reset",
            GapReason::HeartbeatLost => "heartbeat_lost",
            GapReason::RelayDown => "relay_down",
        }
    }
}

/// One explicit gap frame. `count` is the number of rows actually evicted or known lost — never
/// a guess at how many events might have existed in the range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct GapEvent {
    /// First missing sequence, inclusive.
    pub(crate) from: u64,
    /// Last missing sequence, inclusive.
    pub(crate) to: u64,
    /// Rows actually evicted/known lost in this range.
    pub(crate) count: usize,
    pub(crate) reason: GapReason,
    /// The clock domain the gap belongs to.
    pub(crate) source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) boot: Option<String>,
    /// The single-flight reread URL that can close the gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reread: Option<String>,
    /// How many older gap markers were folded into this one (0 for a fresh eviction).
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) coalesced: usize,
    /// Reasons of folded markers that differ from `reason`. Range and count are still included;
    /// the earlier reason is retained here instead of being silently discarded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) prior_reasons: Vec<GapReason>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// One frame the Ops stream sends: a real row, or an explicit gap marker.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum OpsFrame {
    Event(Value),
    Gap(GapEvent),
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl OpsFrame {
    /// The wire frame shape from backend §2: `{event, cursor}` / `{gap:{...}}`. M0-T4 adds the
    /// cursor to event frames because only it owns subscriber cursors.
    pub(crate) fn into_value(self) -> Value {
        match self {
            OpsFrame::Event(row) => serde_json::json!({ "event": row }),
            OpsFrame::Gap(gap) => serde_json::json!({ "gap": gap }),
        }
    }
}

/// A resume cursor. The canonical header is
/// `ops:<source>:<epoch>:<boot>:<device>:<seq>` (`-` for absent epoch/boot/device); the legacy
/// `device:<device>:<seq>` form is accepted so old `Last-Event-ID` values still resume. The cursor
/// carries `(source, epoch, boot, device, seq)` per master §4.3, never a bare timestamp, and the
/// device is **in** the cursor so a plain `ops_resume` cannot serve another machine's rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct LastEventId {
    pub(crate) source: String,
    pub(crate) epoch: Option<String>,
    pub(crate) boot: Option<String>,
    pub(crate) device: Option<String>,
    pub(crate) seq: u64,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl LastEventId {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if let Some(rest) = raw.strip_prefix("ops:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 5 {
                return None;
            }
            let optional = |part: &str| (part != "-").then(|| part.to_owned());
            return Some(LastEventId {
                source: parts[0].to_owned(),
                epoch: optional(parts[1]),
                boot: optional(parts[2]),
                device: optional(parts[3]),
                seq: parts[4].parse().ok()?,
            });
        }
        if let Some(rest) = raw.strip_prefix("device:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 2 {
                return None;
            }
            return Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some(parts[0].to_owned()),
                seq: parts[1].parse().ok()?,
                ..Default::default()
            });
        }
        None
    }

    /// The cursor a real row carries, or `None` when it cannot be paged by sequence.
    pub(crate) fn from_row(row: &Value) -> Option<Self> {
        let event = row
            .get("device_event")
            .and_then(|v| v.get("event"))
            .unwrap_or(row);
        let seq = event
            .get("seq")
            .and_then(Value::as_u64)
            .or_else(|| row.get("seq").and_then(Value::as_u64))
            .or_else(|| row.get("machine_seq").and_then(Value::as_u64))?;
        let device = row
            .get("device_event")
            .and_then(|v| v.get("device"))
            .and_then(Value::as_str)
            .or_else(|| row.get("device_id").and_then(Value::as_str))
            .or_else(|| row.get("device").and_then(Value::as_str));
        let text = |value: Option<&Value>| {
            value.and_then(|v| match v {
                Value::String(raw) => Some(raw.clone()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
        };
        Some(LastEventId {
            source: row
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("device_journal")
                .to_owned(),
            epoch: text(row.get("epoch").or_else(|| event.get("epoch"))),
            boot: text(row.get("boot").or_else(|| event.get("boot"))),
            device: device.map(str::to_owned),
            seq,
        })
    }

    pub(crate) fn to_header(&self) -> String {
        format!(
            "ops:{}:{}:{}:{}:{}",
            self.source,
            self.epoch.as_deref().unwrap_or("-"),
            self.boot.as_deref().unwrap_or("-"),
            self.device.as_deref().unwrap_or("-"),
            self.seq
        )
    }

    fn reread(&self) -> String {
        match &self.device {
            Some(device) => format!("/ops/query?after={}&device={device}", self.to_header()),
            None => format!("/ops/query?after={}", self.to_header()),
        }
    }
}

/// What a resume answered: only real buffered rows, explicit gaps, and the next cursor.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct OpsReplay {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) newest: Option<String>,
    /// A malformed `Last-Event-ID` is reported, never treated as "no cursor" and served a snapshot.
    pub(crate) rejected_cursor: bool,
    /// Gap markers folded into others before this answer; 0 when every gap was still distinct.
    pub(crate) coalesced_gaps: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn row_matches_device(row: &Value, device: Option<&str>) -> bool {
    let Some(device) = device else { return true };
    row.get("device_event")
        .and_then(|v| v.get("device"))
        .and_then(Value::as_str)
        .or_else(|| row.get("device_id").and_then(Value::as_str))
        .or_else(|| row.get("device").and_then(Value::as_str))
        == Some(device)
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn different_domain(left: Option<&str>, right: Option<&str>) -> bool {
    matches!((left, right), (Some(left), Some(right)) if left != right)
}

/// A bounded replay ring with honest eviction (backend §2: 512 device events, per-subscriber
/// queue 256, cursor resume, explicit `gap`). Rows without a sequence are not buffered: there is
/// no honest way to page them by `Last-Event-ID`.
#[derive(Debug)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct OpsReplayBuffer {
    rows: VecDeque<Value>,
    gaps: VecDeque<GapEvent>,
    capacity: usize,
    boot: Option<String>,
    epoch: Option<String>,
    last_seq: u64,
    evicted: u64,
    /// The newest evicted sequences, kept for exact range counts.
    evicted_seqs: VecDeque<u64>,
    /// Evictions older than `evicted_seqs` can still be counted: their exact count is remembered
    /// even though their individual seqs are not.
    evicted_truncated: u64,
    coalesced_gaps: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl OpsReplayBuffer {
    pub(crate) fn new(capacity: usize) -> Self {
        OpsReplayBuffer {
            rows: VecDeque::new(),
            gaps: VecDeque::new(),
            capacity: capacity.max(1),
            boot: None,
            epoch: None,
            last_seq: 0,
            evicted: 0,
            evicted_seqs: VecDeque::new(),
            evicted_truncated: 0,
            coalesced_gaps: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    /// Fold an older gap into a new one when the history cap is reached. Range and count are
    /// **always** preserved; a differing reason is retained in `prior_reasons` rather than lost.
    fn record_gap(&mut self, mut gap: GapEvent, frames: &mut Vec<OpsFrame>) {
        if self.gaps.len() == OPS_GAP_HISTORY_CAPACITY {
            if let Some(old) = self.gaps.pop_front() {
                gap.from = gap.from.min(old.from);
                gap.to = gap.to.max(old.to);
                gap.count += old.count;
                gap.coalesced += old.coalesced + 1;
                if old.reason != gap.reason || old.source != gap.source {
                    gap.prior_reasons.push(old.reason);
                    gap.prior_reasons.extend(old.prior_reasons);
                }
            }
        }
        self.gaps.push_back(gap.clone());
        frames.push(OpsFrame::Gap(gap));
    }

    /// An explicit loss observation from the caller (heartbeat/relay). No row is invented: the
    /// count is zero and the range names the cursor at which the observation was made.
    pub(crate) fn note_gap(
        &mut self,
        reason: GapReason,
        source: &str,
        device: Option<&str>,
    ) -> GapEvent {
        let id = LastEventId {
            source: source.to_owned(),
            device: device.map(str::to_owned),
            seq: self.last_seq,
            ..Default::default()
        };
        let gap = GapEvent {
            from: id.seq,
            to: id.seq,
            count: 0,
            reason,
            source: id.source.clone(),
            boot: self.boot.clone(),
            reread: Some(id.reread()),
            coalesced: 0,
            prior_reasons: Vec::new(),
        };
        let mut frames = Vec::new();
        self.record_gap(gap, &mut frames);
        self.gaps.back().cloned().expect("the note was recorded")
    }

    /// Buffer one real Ops row. Returns gap frames in broadcast order; the row itself is sent by
    /// [`Audit::ops_publish`] through the legacy publish path, so its legacy shape is unchanged.
    pub(crate) fn push(&mut self, row: &Value) -> Vec<OpsFrame> {
        let Some(cursor) = LastEventId::from_row(row) else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        let reset = different_domain(self.boot.as_deref(), cursor.boot.as_deref())
            || different_domain(self.epoch.as_deref(), cursor.epoch.as_deref());
        if reset {
            // Only the retained rows are dropped by the reset: evicted rows already had their own
            // gap, so counting them here would double-report the loss.
            let known = self.rows.len();
            self.record_gap(
                GapEvent {
                    from: 0,
                    to: cursor.seq.saturating_sub(1),
                    count: known,
                    reason: GapReason::JournalReset,
                    source: cursor.source.clone(),
                    boot: cursor.boot.clone(),
                    reread: Some(cursor.reread()),
                    coalesced: 0,
                    prior_reasons: Vec::new(),
                },
                &mut frames,
            );
            self.rows.clear();
            self.last_seq = 0;
            // Eviction counts belong to the boot that produced them: a new boot starts at zero.
            self.evicted = 0;
            self.evicted_seqs.clear();
            self.evicted_truncated = 0;
        }
        self.boot = cursor.boot.clone();
        self.epoch = cursor.epoch.clone();
        if cursor.seq <= self.last_seq && !reset {
            return frames; // a late duplicate cannot reorder the ring
        }
        while self.rows.len() >= self.capacity {
            let old = self.rows.pop_front().expect("the ring is at its cap");
            let old_seq = LastEventId::from_row(&old).map(|id| id.seq).unwrap_or(0);
            self.evicted += 1;
            self.evicted_seqs.push_back(old_seq);
            if self.evicted_seqs.len() > OPS_GAP_HISTORY_CAPACITY {
                self.evicted_seqs.pop_front();
                self.evicted_truncated += 1;
            }
            let reread = LastEventId {
                seq: old_seq,
                ..cursor.clone()
            }
            .reread();
            self.record_gap(
                GapEvent {
                    from: old_seq,
                    to: old_seq,
                    count: 1,
                    reason: GapReason::BroadcastLag,
                    source: cursor.source.clone(),
                    boot: cursor.boot.clone(),
                    reread: Some(reread),
                    coalesced: 0,
                    prior_reasons: Vec::new(),
                },
                &mut frames,
            );
        }
        self.rows.push_back(row.clone());
        self.last_seq = cursor.seq;
        frames
    }

    /// Replay rows strictly after `cursor`, oldest first. A cursor from another boot/epoch or
    /// behind the retained window gets an explicit gap and never a silently incomplete answer.
    pub(crate) fn resume(&self, cursor: Option<&LastEventId>, device: Option<&str>) -> OpsReplay {
        let device = device.or_else(|| cursor.and_then(|id| id.device.as_deref()));
        let mut gaps = Vec::new();
        let mut events = Vec::new();
        match cursor {
            None => {
                events.extend(
                    self.rows
                        .iter()
                        .filter(|row| row_matches_device(row, device))
                        .cloned(),
                );
                gaps.extend(self.gaps.iter().cloned());
            }
            Some(id) => {
                let reset = different_domain(self.boot.as_deref(), id.boot.as_deref())
                    || different_domain(self.epoch.as_deref(), id.epoch.as_deref());
                if reset {
                    gaps.push(GapEvent {
                        from: 0,
                        to: id.seq.saturating_sub(1),
                        count: self.rows.len(),
                        reason: GapReason::JournalReset,
                        source: id.source.clone(),
                        boot: id.boot.clone(),
                        reread: Some(id.reread()),
                        coalesced: 0,
                        prior_reasons: Vec::new(),
                    });
                    events.extend(
                        self.rows
                            .iter()
                            .filter(|row| row_matches_device(row, device))
                            .cloned(),
                    );
                } else {
                    let oldest = self
                        .rows
                        .front()
                        .and_then(|row| LastEventId::from_row(row).map(|id| id.seq))
                        .unwrap_or(self.last_seq.saturating_add(1));
                    let first_missing = id.seq.saturating_add(1);
                    if first_missing < oldest {
                        let last_missing = oldest - 1;
                        let known = self
                            .evicted_seqs
                            .iter()
                            .filter(|seq| **seq >= first_missing && **seq <= last_missing)
                            .count();
                        // Evictions older than the remembered seq window are still counted, so a
                        // very late resume cannot be told a smaller number than really happened.
                        let truncated = if self
                            .evicted_seqs
                            .front()
                            .is_some_and(|oldest| first_missing <= *oldest)
                        {
                            self.evicted_truncated as usize
                        } else {
                            0
                        };
                        gaps.push(GapEvent {
                            from: first_missing,
                            to: last_missing,
                            count: known + truncated,
                            reason: GapReason::BroadcastLag,
                            source: id.source.clone(),
                            boot: id.boot.clone(),
                            reread: Some(id.reread()),
                            coalesced: 0,
                            prior_reasons: Vec::new(),
                        });
                    } else if id.seq > self.last_seq {
                        gaps.push(GapEvent {
                            from: self.last_seq.saturating_add(1),
                            to: id.seq,
                            count: 0,
                            reason: GapReason::BroadcastLag,
                            source: id.source.clone(),
                            boot: id.boot.clone(),
                            reread: Some(id.reread()),
                            coalesced: 0,
                            prior_reasons: Vec::new(),
                        });
                    }
                    events.extend(
                        self.rows
                            .iter()
                            .filter(|row| {
                                row_matches_device(row, device)
                                    && LastEventId::from_row(row)
                                        .is_some_and(|found| found.seq > id.seq)
                            })
                            .cloned(),
                    );
                }
            }
        }
        let newest = self
            .rows
            .back()
            .and_then(LastEventId::from_row)
            .map(|id| id.to_header());
        OpsReplay {
            events,
            gaps,
            newest,
            rejected_cursor: false,
            coalesced_gaps: self.coalesced_gaps,
        }
    }
}

#[cfg(test)]
mod ops_tests {
    use super::super::{
        Audit, AUDIT_MAX_BYTES, DEVICE_EVENT_REPLAY_CAPACITY, LIVE_AUDIT_CAPACITY,
        OPS_REPLAY_CAPACITY, OPS_SUBSCRIBER_CAPACITY,
    };
    use super::*;

    /// A directory this module owns; the legacy `tests` module's helper is private to it.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("summrise-ops-unit-{}-{label}", std::process::id()));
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

    fn row(seq: u64) -> Value {
        serde_json::json!({ "device_event": { "device": "d", "event": { "seq": seq } } })
    }

    #[test]
    fn eviction_emits_a_gap_and_resume_reports_the_missing_span() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=4 {
            assert!(
                buffer.push(&row(seq)).is_empty(),
                "no eviction below the cap"
            );
        }
        assert_eq!(buffer.len(), 4);
        assert_eq!(buffer.push(&row(5)).len(), 1, "the cap+1 row evicts seq 1");
        assert_eq!(buffer.push(&row(6)).len(), 1, "the next row evicts seq 2");
        // A cursor at seq 0 still needs the evicted span 1..2; at seq 2 nothing after the cursor
        // was lost, so no gap would be owed.
        let cursor = LastEventId::parse("device:d:0").expect("the legacy cursor parses");
        let replay = buffer.resume(Some(&cursor), None);
        let events: Vec<u64> = replay
            .events
            .iter()
            .map(|row| row["device_event"]["event"]["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(events, vec![3, 4, 5, 6]);
        assert_eq!(replay.gaps.len(), 1);
        let gap = &replay.gaps[0];
        assert_eq!((gap.from, gap.to, gap.count), (1, 2, 2));
        assert_eq!(gap.reason, GapReason::BroadcastLag);
        assert_eq!(gap.source, "device_journal");
        assert!(gap
            .reread
            .as_deref()
            .is_some_and(|url| url.contains("/ops/query?after=")));
        assert_eq!(replay.newest.as_deref(), Some("ops:device_journal:-:-:d:6"));
    }

    #[test]
    fn cap_boundaries_are_exact_at_256_and_512() {
        for cap in [OPS_SUBSCRIBER_CAPACITY, OPS_REPLAY_CAPACITY] {
            let mut buffer = OpsReplayBuffer::new(cap);
            for seq in 1..=cap as u64 {
                assert!(buffer.push(&row(seq)).is_empty(), "cap {cap}, seq {seq}");
            }
            assert_eq!(buffer.len(), cap);
            let frames = buffer.push(&row(cap as u64 + 1));
            assert_eq!(
                frames.len(),
                1,
                "one eviction, one explicit gap at cap {cap}"
            );
            match &frames[0] {
                OpsFrame::Gap(gap) => {
                    assert_eq!((gap.from, gap.to, gap.count), (1, 1, 1));
                    assert_eq!(gap.reason, GapReason::BroadcastLag);
                }
                OpsFrame::Event(_) => panic!("an eviction is not an event"),
            }
            assert_eq!(buffer.len(), cap, "the ring never grows past its cap");
        }
        assert_eq!(OPS_SUBSCRIBER_CAPACITY, 256);
        assert_eq!(OPS_REPLAY_CAPACITY, 512);
    }

    #[test]
    fn a_boot_change_restarts_from_newest_with_an_explicit_gap() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=3 {
            buffer.push(&serde_json::json!({
                "source": "device_journal", "boot": "b1", "seq": seq, "device_id": "d"
            }));
        }
        let cursor = LastEventId::parse("ops:device_journal:-:b0:d:2").expect("the cursor parses");
        let replay = buffer.resume(Some(&cursor), None);
        assert_eq!(replay.gaps.len(), 1);
        assert_eq!(replay.gaps[0].reason, GapReason::JournalReset);
        assert_eq!(replay.gaps[0].from, 0);
        assert_eq!(replay.gaps[0].to, 1);
        assert_eq!(replay.events.len(), 3, "a reset serves the newest snapshot");

        let frames = buffer.push(&serde_json::json!({
            "source": "device_journal", "boot": "b2", "seq": 1, "device_id": "d"
        }));
        assert!(matches!(&frames[0], OpsFrame::Gap(gap) if gap.reason == GapReason::JournalReset));
    }

    #[test]
    fn cursor_headers_parse_and_a_bad_one_is_reported() {
        let id = LastEventId {
            source: "device_journal".to_owned(),
            epoch: Some("e1".to_owned()),
            boot: Some("b1".to_owned()),
            device: Some("d".to_owned()),
            seq: 9,
        };
        let header = id.to_header();
        assert_eq!(header, "ops:device_journal:e1:b1:d:9");
        assert_eq!(LastEventId::parse(&header), Some(id));
        assert_eq!(
            LastEventId::parse("device:d:3"),
            Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some("d".to_owned()),
                seq: 3,
                ..Default::default()
            })
        );
        assert_eq!(LastEventId::parse("device:d"), None);
        assert_eq!(LastEventId::parse("ops:device_journal:-:b1:d:bad"), None);
        assert_eq!(
            LastEventId::parse("ops:device_journal:-:b1:9"),
            None,
            "the device is part of the cursor"
        );

        let dir = TempDir::new("cursor-bad");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let replay = audit.ops_resume(Some("not-a-cursor"));
        assert!(replay.rejected_cursor);
        assert!(
            replay.events.is_empty(),
            "a bad cursor serves no silent snapshot"
        );
    }

    #[test]
    fn gap_reasons_are_a_closed_vocabulary_with_count_and_reason() {
        for (reason, wire) in [
            (GapReason::BroadcastLag, "broadcast_lag"),
            (GapReason::JournalReset, "journal_reset"),
            (GapReason::HeartbeatLost, "heartbeat_lost"),
            (GapReason::RelayDown, "relay_down"),
        ] {
            assert_eq!(reason.as_str(), wire);
        }
        let gap = GapEvent {
            from: 3,
            to: 4,
            count: 2,
            reason: GapReason::BroadcastLag,
            source: "device_journal".to_owned(),
            boot: None,
            reread: None,
            coalesced: 0,
            prior_reasons: Vec::new(),
        };
        let value = serde_json::to_value(&gap).expect("the gap serialises");
        assert_eq!(value["reason"], serde_json::json!("broadcast_lag"));
        assert_eq!(value["count"], serde_json::json!(2));
        assert_eq!(value["from"], serde_json::json!(3));
        assert_eq!(value["to"], serde_json::json!(4));
        assert!(value.get("boot").is_none() && value.get("reread").is_none());
    }

    #[test]
    fn the_legacy_publish_path_keeps_its_shape_and_silent_window() {
        let dir = TempDir::new("ops-legacy");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut receiver = audit.follow();
        let legacy = serde_json::json!({
            "device_event": { "device": "a", "event": { "seq": 1 } }, "sentence": "Legacy"
        });
        audit.publish(legacy.clone());
        assert_eq!(receiver.try_recv().expect("the legacy frame"), legacy);
        assert!(
            receiver.try_recv().is_err(),
            "the legacy path emits no gap frame"
        );
        assert_eq!(audit.events_after("a", 0).len(), 1);
        assert_eq!(LIVE_AUDIT_CAPACITY, 256);
        assert_eq!(DEVICE_EVENT_REPLAY_CAPACITY, 512);

        // The Ops door reuses the legacy stream for the row itself, so old consumers still see it.
        let ops_row = row(1);
        assert!(audit.ops_publish(&ops_row).is_empty());
        assert_eq!(audit.events_after("a", 0).len(), 1, "different device");
        assert_eq!(
            audit.events_after("d", 0).len(),
            1,
            "the Ops row is on the legacy stream"
        );
    }

    #[test]
    fn ops_frames_never_reach_a_legacy_subscriber() {
        use tokio::sync::broadcast::error::TryRecvError;
        let dir = TempDir::new("ops-namespace");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut legacy = audit.follow();
        let mut ops = audit.follow_ops();

        let gap = audit.ops_note(GapReason::RelayDown, "device_journal", Some("d"));
        let frame = ops.try_recv().expect("the Ops receiver sees the gap");
        assert_eq!(frame, serde_json::json!({ "gap": gap }));
        assert_eq!(
            legacy.try_recv(),
            Err(TryRecvError::Empty),
            "no gap on the legacy stream"
        );

        let ops_row = row(1);
        assert!(audit.ops_publish(&ops_row).is_empty());
        assert_eq!(
            legacy.try_recv().expect("the row still reaches legacy"),
            ops_row
        );
        assert_eq!(legacy.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            ops.try_recv().expect("the Ops event frame"),
            serde_json::json!({ "event": ops_row })
        );
        assert_eq!(ops.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn an_ops_subscriber_queue_overflows_at_256() {
        use tokio::sync::broadcast::error::TryRecvError;
        let dir = TempDir::new("ops-queue");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut ops = audit.follow_ops();
        for seq in 1..=(OPS_SUBSCRIBER_CAPACITY + 1) as u64 {
            audit.ops_publish(&row(seq));
        }
        match ops.try_recv() {
            Err(TryRecvError::Lagged(lagged)) => assert_eq!(lagged, 1),
            other => panic!("the 257th frame must report one dropped frame: {other:?}"),
        }
    }

    #[test]
    fn a_canonical_cursor_is_device_scoped_and_keeps_device_in_reread() {
        let mut buffer = OpsReplayBuffer::new(8);
        for seq in 1..=4 {
            buffer.push(&row(seq)); // device d
        }
        for seq in 1..=4 {
            buffer.push(&serde_json::json!({
                "device_event": { "device": "other", "event": { "seq": seq } }
            }));
        }
        let cursor = LastEventId::parse("ops:device_journal:-:-:d:2").expect("device cursor");
        assert_eq!(cursor.device.as_deref(), Some("d"));
        let replay = buffer.resume(Some(&cursor), None);
        let devices: Vec<&str> = replay
            .events
            .iter()
            .map(|row| row["device_event"]["device"].as_str().unwrap())
            .collect();
        assert_eq!(
            devices,
            vec!["d", "d"],
            "a cursor without an explicit device is still scoped"
        );
        assert_eq!(replay.newest.as_deref(), Some("ops:device_journal:-:-:d:4"));
        let gap = buffer.note_gap(GapReason::BroadcastLag, "device_journal", Some("d"));
        assert!(gap.reread.unwrap().contains("device=d"));
    }

    #[test]
    fn coalescing_a_different_reason_keeps_range_count_and_prior_reason() {
        let mut buffer = OpsReplayBuffer::new(1);
        for seq in 1..=257 {
            buffer.push(&row(seq)); // 256 evictions = 256 remembered gaps
        }
        let gap = buffer.note_gap(GapReason::RelayDown, "device_journal", Some("d"));
        assert_eq!(gap.reason, GapReason::RelayDown);
        assert_eq!(gap.prior_reasons, vec![GapReason::BroadcastLag]);
        assert_eq!(
            gap.count, 1,
            "the folded gap's evicted row is still counted"
        );
        assert_eq!(gap.coalesced, 1);
        let value = serde_json::to_value(&gap).expect("the gap serialises");
        assert_eq!(value["reason"], serde_json::json!("relay_down"));
        assert!(value["prior_reasons"].is_array());
    }

    #[test]
    fn a_boot_change_does_not_inherit_the_old_boots_evictions() {
        let mut buffer = OpsReplayBuffer::new(2);
        for seq in 1..=4 {
            buffer.push(&serde_json::json!({
                "source": "device_journal", "boot": "b1", "seq": seq, "device_id": "d"
            }));
        }
        assert_eq!(buffer.evicted, 2);
        let frames = buffer.push(&serde_json::json!({
            "source": "device_journal", "boot": "b2", "seq": 1, "device_id": "d"
        }));
        match &frames[0] {
            OpsFrame::Gap(gap) => assert_eq!(
                gap.count, 2,
                "only the two rows retained in this boot were dropped by the reset"
            ),
            OpsFrame::Event(_) => panic!("a boot change is a gap, not an event"),
        }
        assert_eq!(buffer.evicted, 0);
        assert!(buffer.evicted_seqs.is_empty() && buffer.evicted_truncated == 0);
    }

    #[test]
    fn a_resume_far_behind_the_ring_counts_every_evicted_row() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=300 {
            buffer.push(&row(seq));
        }
        assert_eq!(buffer.evicted, 296);
        assert_eq!(
            buffer.evicted_truncated, 40,
            "the seq window itself is bounded"
        );
        let replay = buffer.resume(Some(&LastEventId::parse("device:d:0").unwrap()), None);
        assert_eq!(
            replay.gaps[0].count, 296,
            "no eviction is silently undercounted"
        );
    }

    #[test]
    fn every_gap_reason_has_a_real_producer() {
        let dir = TempDir::new("gap-producers");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for reason in [GapReason::HeartbeatLost, GapReason::RelayDown] {
            let gap = audit.ops_note(reason, "device_journal", Some("d"));
            assert_eq!(gap.reason, reason);
            let value = serde_json::to_value(&gap).expect("the gap serialises");
            assert_eq!(value["reason"], serde_json::json!(reason.as_str()));
        }
    }
}
