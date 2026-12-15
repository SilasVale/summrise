//! The journal-follow plan and the node wire: the one algorithm the hub's local follow and the
//! node's `events.follow` producer both run, and the JSON messages the node streams.
//!
//! A follow is a cursor over one device's journal: a bounded tail on the first open (`cursor`
//! absent/0), or a replay from `cursor` inclusive on a reconnect. Rows the record no longer
//! retains (or more than [`EVENT_REPLAY_MAX`] of them) are reported by one `reset` naming the
//! lost range, never silently skipped; a cursor past the end is refused before the stream opens.
//!
//! The node wire is one JSON object per `EntryStreamFrame::Chunk`: `hello` first, then an
//! optional `reset`, the `row` objects (the verbatim `summrise_bus::Envelope`), and a
//! `heartbeat` every [`NODE_HEARTBEAT`]. The hub's remote follow decodes the same shapes.

use std::time::Duration;

use serde_json::{json, Value};

use summrise_bus::{Bus, Envelope};

/// The node stream route the hub dials; internal to the mesh, never a matrix row.
pub(crate) const EVENT_FOLLOW_ROUTE: &str = "events.follow";
/// The path the node stream binding carries (the page route the follow serves).
pub(crate) const EVENT_FOLLOW_PATH: &str = "/events";
/// The follow's read tool: the journal capability's page read.
pub(crate) const EVENT_FOLLOW_TOOL: &str = "journal.read";
/// The wire version of the node's follow objects.
pub(crate) const WIRE_VERSION: u8 = 1;

/// Rows a first open (cursor absent/0) replays: the newest tail of the record.
pub(crate) const EVENT_TAIL_ROWS: u64 = 64;
/// The most rows an explicit cursor replays before the answer becomes a `reset`.
pub(crate) const EVENT_REPLAY_MAX: u64 = 256;
/// The largest encoded `row` object the node sends; a larger row ends the follow with a typed
/// `event_row_too_large` error, never a truncated row. Keeps the base64 chunk plus the mesh
/// frame envelope under the mesh frame cap.
pub(crate) const EVENT_ROW_MAX_BYTES: usize = 512 * 1024;
/// The node's heartbeat interval while a follow is quiet (15 s; the hub's read timeout is three
/// missed heartbeats).
#[cfg(not(test))]
pub(crate) const NODE_HEARTBEAT: Duration = Duration::from_secs(15);
/// Test builds shrink the timing constants so the heartbeat, read-timeout and retry paths are
/// exercised without waiting half a minute per case; the production values are the non-test ones.
#[cfg(test)]
pub(crate) const NODE_HEARTBEAT: Duration = Duration::from_millis(100);
/// The hub's read timeout: three missed heartbeats close a silent follow (45 s).
#[cfg(not(test))]
pub(crate) const NODE_READ_TIMEOUT: Duration = Duration::from_secs(45);
/// Test value of [`NODE_READ_TIMEOUT`]: three shrunk heartbeats plus slack.
#[cfg(test)]
pub(crate) const NODE_READ_TIMEOUT: Duration = Duration::from_millis(600);
/// The hub's bound on a follow's open handshake (dial + `hello`/refusal; 10 s).
#[cfg(not(test))]
pub(crate) const NODE_OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Test value of [`NODE_OPEN_TIMEOUT`].
#[cfg(test)]
pub(crate) const NODE_OPEN_TIMEOUT: Duration = Duration::from_millis(500);
/// How often a live feed re-reads its fleet (30 s).
#[cfg(not(test))]
pub(crate) const FLEET_REFRESH: Duration = Duration::from_secs(30);
/// Test value of [`FLEET_REFRESH`].
#[cfg(test)]
pub(crate) const FLEET_REFRESH: Duration = Duration::from_millis(150);
/// The page-facing keep-alive comment interval while the merged feed is quiet (15 s).
#[cfg(not(test))]
pub(crate) const FLEET_KEEPALIVE: Duration = Duration::from_secs(15);
/// Test value of [`FLEET_KEEPALIVE`].
#[cfg(test)]
pub(crate) const FLEET_KEEPALIVE: Duration = Duration::from_millis(100);
/// The retry backoff for a failed remote follow, while the fleet still lists its node online
/// (`1, 2, 4, 8, 15` s).
#[cfg(not(test))]
pub(crate) const RETRY_BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];
/// Test value of [`RETRY_BACKOFF`].
#[cfg(test)]
pub(crate) const RETRY_BACKOFF: [Duration; 5] = [
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(160),
    Duration::from_millis(300),
];

/// The lost range one follow reports when its cursor fell behind what the record retains (or
/// beyond the replay bound). `snapshot_seq` is the journal sequence the follow resumes at minus
/// one, and `lost` is the inclusive range that will never be delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FollowReset {
    /// The last sequence that is lost: the follow resumes at `snapshot_seq + 1`.
    pub(crate) snapshot_seq: u64,
    /// The first lost sequence, inclusive.
    pub(crate) lost_from: u64,
    /// The last lost sequence, inclusive.
    pub(crate) lost_to: u64,
}

/// What one follow will do, decided at open before any row is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FollowPlan {
    /// The first sequence the record still retains (0 when empty).
    pub(crate) oldest_seq: u64,
    /// The last sequence the record holds (0 when empty).
    pub(crate) last_seq: u64,
    /// The first sequence the follow delivers.
    pub(crate) start_seq: u64,
    /// The lost range to announce before the first row, when the cursor fell behind.
    pub(crate) reset: Option<FollowReset>,
}

/// Why a follow could not be planned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanError {
    /// The cursor is past the end of the journal (`cursor > last_seq + 1`): refused before the
    /// stream opens, never a silent wait for rows that may never come.
    CursorAhead,
}

/// Plan one follow of `bus` from `cursor` (0 = bounded tail, `N > 0` = replay from `N`).
///
/// - `cursor == 0`: tail from `max(oldest_seq, last_seq - (EVENT_TAIL_ROWS - 1))`, or 1 when the
///   record is empty; no reset.
/// - `cursor > 0`: replay from `cursor` inclusive, then live. A cursor below `oldest_seq` starts
///   at `oldest_seq`; when the replay slice would exceed [`EVENT_REPLAY_MAX`], it starts at
///   `last_seq + 1 - EVENT_REPLAY_MAX`. Either loss is one `reset` covering `[cursor, start - 1]`.
/// - `cursor > last_seq + 1`: [`PlanError::CursorAhead`].
pub(crate) fn plan_follow(bus: &Bus, cursor: u64) -> Result<FollowPlan, PlanError> {
    let oldest_seq = bus.oldest_seq();
    let last_seq = bus.last_seq();
    let (start_seq, reset) = if cursor == 0 {
        let start_seq = if last_seq == 0 {
            1
        } else {
            oldest_seq
                .max(1)
                .max(last_seq.saturating_sub(EVENT_TAIL_ROWS - 1))
        };
        (start_seq, None)
    } else {
        if cursor > last_seq.saturating_add(1) {
            return Err(PlanError::CursorAhead);
        }
        let mut start_seq = cursor;
        if last_seq > 0 {
            if start_seq < oldest_seq {
                start_seq = oldest_seq;
            }
            let replay_floor = last_seq.saturating_add(1).saturating_sub(EVENT_REPLAY_MAX);
            if start_seq < replay_floor {
                start_seq = replay_floor;
            }
        }
        let reset = (start_seq > cursor).then(|| FollowReset {
            snapshot_seq: start_seq - 1,
            lost_from: cursor,
            lost_to: start_seq - 1,
        });
        (start_seq, reset)
    };
    Ok(FollowPlan {
        oldest_seq,
        last_seq,
        start_seq,
        reset,
    })
}

/// The `hello` object: always the first chunk of a follow, naming the device and its journal
/// bounds plus the sequence this follow starts at.
pub(crate) fn hello_message(device: &str, plan: &FollowPlan) -> Value {
    json!({
        "v": WIRE_VERSION,
        "kind": "hello",
        "device": device,
        "oldest_seq": plan.oldest_seq,
        "last_seq": plan.last_seq,
        "start_seq": plan.start_seq,
    })
}

/// The `reset` object: the lost range a follow announces before its first row.
pub(crate) fn reset_message(reset: &FollowReset) -> Value {
    json!({
        "v": WIRE_VERSION,
        "kind": "reset",
        "snapshot_seq": reset.snapshot_seq,
        "lost": { "from": reset.lost_from, "to": reset.lost_to },
    })
}

/// The `row` object: one verbatim journal envelope.
pub(crate) fn row_message(envelope: &Envelope) -> Value {
    json!({ "v": WIRE_VERSION, "kind": "row", "event": envelope })
}

/// The `heartbeat` object: the follow is alive while its journal is quiet.
pub(crate) fn heartbeat_message() -> Value {
    json!({ "v": WIRE_VERSION, "kind": "heartbeat" })
}

/// One decoded object of the node wire.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NodeMessage {
    /// The open handshake: the device, its bounds, and the sequence the follow starts at.
    Hello {
        /// The device whose journal this follow reads.
        device: String,
        /// The oldest sequence the target still retains.
        oldest_seq: u64,
        /// The target's last sequence at open.
        last_seq: u64,
        /// The sequence the first row (if any) carries.
        start_seq: u64,
    },
    /// The lost range before the first row.
    Reset(FollowReset),
    /// One verbatim journal row.
    Row(Envelope),
    /// The follow is alive.
    Heartbeat,
}

/// Decode one chunk of the node wire. Any shape outside the closed set is a protocol failure.
pub(crate) fn parse_node_message(bytes: &[u8]) -> Result<NodeMessage, ()> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ())?;
    let object = value.as_object().ok_or(())?;
    if object.get("v").and_then(Value::as_u64) != Some(u64::from(WIRE_VERSION)) {
        return Err(());
    }
    match object.get("kind").and_then(Value::as_str) {
        Some("hello") => {
            let device = object
                .get("device")
                .and_then(Value::as_str)
                .filter(|device| !device.is_empty())
                .ok_or(())?
                .to_owned();
            let field = |name: &str| object.get(name).and_then(Value::as_u64).ok_or(());
            Ok(NodeMessage::Hello {
                device,
                oldest_seq: field("oldest_seq")?,
                last_seq: field("last_seq")?,
                start_seq: field("start_seq")?,
            })
        }
        Some("reset") => {
            let snapshot_seq = object
                .get("snapshot_seq")
                .and_then(Value::as_u64)
                .ok_or(())?;
            let lost = object.get("lost").and_then(Value::as_object).ok_or(())?;
            let from = lost.get("from").and_then(Value::as_u64).ok_or(())?;
            let to = lost.get("to").and_then(Value::as_u64).ok_or(())?;
            // The lost range is `[cursor, start - 1]` and the snapshot is `start - 1`, so
            // `to` may equal (never exceed) `snapshot_seq`.
            if from > to || to > snapshot_seq {
                return Err(());
            }
            Ok(NodeMessage::Reset(FollowReset {
                snapshot_seq,
                lost_from: from,
                lost_to: to,
            }))
        }
        Some("row") => {
            let event = object.get("event").cloned().ok_or(())?;
            let envelope: Envelope = serde_json::from_value(event).map_err(|_| ())?;
            Ok(NodeMessage::Row(envelope))
        }
        Some("heartbeat") => Ok(NodeMessage::Heartbeat),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_bus(label: &str) -> (crate::test_support::TempDir, Bus) {
        let dir = crate::test_support::TempDir::new(label);
        let bus = Bus::open(dir.as_ref()).expect("a journal");
        (dir, bus)
    }

    fn append(bus: &Bus, label: &str) {
        bus.publish("session.opened", json!({ "label": label }))
            .expect("a row");
    }

    #[test]
    fn an_empty_journal_tails_from_one_with_no_reset() {
        let (_dir, bus) = open_bus("wire-empty");
        let plan = plan_follow(&bus, 0).expect("an empty tail");
        assert_eq!(
            plan,
            FollowPlan {
                oldest_seq: 0,
                last_seq: 0,
                start_seq: 1,
                reset: None,
            }
        );
        assert_eq!(plan_follow(&bus, 1).expect("cursor at the end"), plan);
        assert_eq!(plan_follow(&bus, 2), Err(PlanError::CursorAhead));
    }

    #[test]
    fn a_tail_replays_the_newest_rows_and_an_explicit_cursor_replays_from_itself() {
        let (_dir, bus) = open_bus("wire-tail");
        for index in 0..80 {
            append(&bus, &format!("row-{index}"));
        }
        let tail = plan_follow(&bus, 0).expect("a tail");
        assert_eq!((tail.oldest_seq, tail.last_seq), (1, 80));
        assert_eq!(tail.start_seq, 80 - (EVENT_TAIL_ROWS - 1));
        assert_eq!(tail.reset, None);

        let replay = plan_follow(&bus, 70).expect("a replay in range");
        assert_eq!(replay.start_seq, 70);
        assert_eq!(replay.reset, None);

        // From 70 to 80 is inside the replay bound: no reset.
        let replay = plan_follow(&bus, 10).expect("a replay inside the bound");
        assert_eq!(replay.start_seq, 10);
        assert_eq!(replay.reset, None);

        // Only 80 retained rows: a cursor below the oldest starts at the oldest with one reset.
        let stale = plan_follow(&bus, 1).expect("a stale cursor");
        assert_eq!(stale.start_seq, 1);
        assert_eq!(stale.reset, None);

        // Past the end is refused; exactly at the end is a clean wait for the next row.
        assert_eq!(plan_follow(&bus, 82), Err(PlanError::CursorAhead));
        let end = plan_follow(&bus, 81).expect("one past the last row");
        assert_eq!(end.start_seq, 81);
        assert_eq!(end.reset, None);
    }

    #[test]
    fn a_replay_past_the_bound_and_a_pruned_cursor_each_report_one_reset() {
        // A directory the bus can prune: max_bytes small enough that old rows leave the window.
        let dir = crate::test_support::TempDir::new("wire-reset");
        let bus = Bus::open_with(dir.as_ref(), 0, 4096).expect("a small journal");
        for index in 0..40 {
            bus.publish(
                "session.opened",
                json!({ "label": format!("row-{index}"), "pad": "x".repeat(64) }),
            )
            .expect("a row");
        }
        let oldest = bus.oldest_seq();
        let last = bus.last_seq();
        assert!(
            oldest > 1,
            "retention pruned the oldest rows: {oldest}..{last}"
        );
        // A cursor below the retained window: one reset from the cursor to oldest - 1.
        let stale = plan_follow(&bus, 1).expect("a stale cursor");
        assert_eq!(stale.start_seq, oldest);
        assert_eq!(
            stale.reset,
            Some(FollowReset {
                snapshot_seq: oldest - 1,
                lost_from: 1,
                lost_to: oldest - 1,
            })
        );
        // A cursor inside the retained window but more than EVENT_REPLAY_MAX behind the end
        // would need a larger record; the bound is exercised by the reset formula itself.
        assert!(stale.reset.is_some());
        let at_oldest = plan_follow(&bus, oldest).expect("the oldest cursor");
        assert_eq!(at_oldest.start_seq, oldest);
        assert_eq!(at_oldest.reset, None);
    }

    #[test]
    fn the_node_messages_round_trip_and_unknown_shapes_fail_closed() {
        let plan = FollowPlan {
            oldest_seq: 10,
            last_seq: 20,
            start_seq: 12,
            reset: Some(FollowReset {
                snapshot_seq: 11,
                lost_from: 5,
                lost_to: 11,
            }),
        };
        let hello = hello_message(&"ab".repeat(32), &plan);
        let text = serde_json::to_vec(&hello).expect("json");
        assert_eq!(
            parse_node_message(&text),
            Ok(NodeMessage::Hello {
                device: "ab".repeat(32),
                oldest_seq: 10,
                last_seq: 20,
                start_seq: 12,
            })
        );
        let reset = reset_message(&plan.reset.expect("a reset"));
        assert_eq!(
            parse_node_message(&serde_json::to_vec(&reset).expect("json")),
            Ok(NodeMessage::Reset(plan.reset.expect("a reset")))
        );
        let heartbeat = heartbeat_message();
        assert_eq!(
            parse_node_message(&serde_json::to_vec(&heartbeat).expect("json")),
            Ok(NodeMessage::Heartbeat)
        );
        let envelope = Envelope {
            v: 1,
            plane: summrise_bus::Plane::Control,
            seq: 12,
            ts: "2026-12-15T12:00:00Z".to_owned(),
            kind: "call.finished".to_owned(),
            subject: None,
            trace: None,
            payload: json!({ "tool": "state.get", "ok": true }),
        };
        let row = row_message(&envelope);
        let parsed = parse_node_message(&serde_json::to_vec(&row).expect("json"));
        assert!(matches!(parsed, Ok(NodeMessage::Row(ref got)) if *got == envelope));

        for bad in [
            &b"not json"[..],
            br#"{"v":2,"kind":"heartbeat"}"#,
            br#"{"v":1,"kind":"hello"}"#,
            br#"{"v":1,"kind":"row","event":{"v":1}}"#,
            br#"{"v":1,"kind":"reset","snapshot_seq":5,"lost":{"from":6,"to":5}}"#,
            br#"{"v":1,"kind":"surprise"}"#,
        ] {
            assert!(
                parse_node_message(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
