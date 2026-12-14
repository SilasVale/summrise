//! The namespaced `/ops/*` surface.
//!
//! This is a child module of [`crate::http`] (declared with a `#[path]` there so the console router
//! stays the single owner of route registration). Every route in the table below is registered once
//! by `Console::router` and its handler lives in exactly one sibling module. M0 registers the whole
//! table; later stages replace only their own module.
//!
//! Wire shapes match `ai-ops-backend-design.md` §2/§11 and the reviewed M0-T3 substrate: the
//! six-part cursor is `ops:<source>:<epoch|->:<boot|->:<device|->:<seq>`, a gap is
//! `{"gap":{from,to,count,reason,source,…}}`, and redaction is applied at publish (never at render)
//! with `ops:view:redacted` as the default. A cursor is always scoped to one device before it is
//! handed back, so a snapshot cannot send a viewer into another machine's stream.

#[cfg(test)]
use std::collections::VecDeque;

#[cfg(test)]
use serde_json::json;

pub(crate) mod buffer;
pub(crate) mod capability;
pub(crate) mod cursor;
pub(crate) mod events;
pub(crate) mod frames;
pub(crate) mod frames_pack;
pub(crate) mod health;
pub(crate) mod heartbeat;
pub(crate) mod query;
pub(crate) mod redact;
pub(crate) mod replay;
pub(crate) mod responses;
pub(crate) mod resume;
pub(crate) mod route;
pub(crate) mod takeover;
pub(crate) mod viewer;

pub(crate) use buffer::OpsBuffer;
pub(crate) use cursor::{Cursor, GapEvent, OpsFrame};
pub(crate) use redact::redact_row;
pub(crate) use responses::{invalid_body, invalid_query, not_implemented, ops_disabled};
pub(crate) use resume::{ReplaySlice, Resume};
pub(crate) use route::{is_ops_path, OpsHub, OpsMode, OPS_ROUTES};
pub(crate) use viewer::{Actor, Viewer};

/// Per-subscriber queue cap. A full queue emits one `gap` and keeps the connection; it never grows
/// without bound and never reports lag as completeness (backend §2).
pub(crate) const OPS_SUBSCRIBER_CAPACITY: usize = 256;
/// Device-event replay window (the same number the legacy audit uses).
pub(crate) const OPS_REPLAY_CAPACITY: usize = 512;
/// Bounded gap history; older gaps are coalesced with a counted `coalesced` field.
pub(crate) const OPS_GAP_HISTORY_CAPACITY: usize = 256;
/// Default and ceiling for `GET /ops/query?limit=`.
pub(crate) const DEFAULT_QUERY_LIMIT: usize = 50;
pub(crate) const MAX_QUERY_LIMIT: usize = 200;
/// The rollout flag. `off` (the default) keeps today's SSE/polls byte-identical.
pub(crate) const OPS_FLAG: &str = "SUMMRISE_OPS_STREAM";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_table_covers_the_whole_namespace_once() {
        assert_eq!(OPS_ROUTES.len(), 9);
        let mut paths: Vec<&str> = OPS_ROUTES.iter().map(|r| r.path).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), 9, "no route is registered twice");
        for expected in [
            "/ops/query",
            "/ops/events",
            "/ops/capability",
            "/ops/heartbeat",
            "/ops/frames",
            "/ops/replay",
            "/ops/frames/pack",
            "/ops/health",
            "/ops/takeover",
        ] {
            assert!(paths.contains(&expected), "{expected} is missing");
        }
        assert!(is_ops_path("/ops/query"));
        assert!(!is_ops_path("/events"));
        assert!(!is_ops_path("/audit"));
    }

    #[test]
    fn mode_parsing_is_fail_closed() {
        assert_eq!(OpsMode::parse(None), OpsMode::Off);
        for raw in [
            "", "off", "OFF", "shadow", "unknown", "on", "ON", " LOCAL ", "local ", " relay",
        ] {
            assert_eq!(OpsMode::parse(Some(raw)), OpsMode::Off, "raw={raw:?}");
        }
        assert_eq!(OpsMode::parse(Some("local")), OpsMode::Local);
        assert_eq!(OpsMode::parse(Some("relay")), OpsMode::Relay);
        assert!(!OpsMode::Off.streams_enabled());
        assert!(OpsMode::Local.streams_enabled());
        assert!(OpsMode::Relay.streams_enabled());
    }

    #[test]
    fn cursor_wire_round_trip_and_legacy_shape() {
        let cursor = Cursor {
            source: "device_journal".to_owned(),
            epoch: None,
            boot: Some("b1".to_owned()),
            device: Some("dev-a".to_owned()),
            seq: 42,
        };
        let header = cursor.to_header();
        assert_eq!(header, "ops:device_journal:-:b1:dev-a:42");
        assert_eq!(Cursor::parse(&header), Some(cursor.clone()));
        let legacy = Cursor::parse("device:dev-a:7").unwrap();
        assert_eq!(legacy.seq, 7);
        assert_eq!(legacy.device.as_deref(), Some("dev-a"));
        assert_eq!(Cursor::parse("nonsense"), None);
        assert_eq!(Cursor::parse("ops:device_journal:-:b1:dev-a:x"), None);
        assert_eq!(
            Cursor::from_row(
                &json!({"source":"device_journal","boot":"b1","device":"dev-a","seq":42})
            ),
            Some(cursor.clone())
        );
        // A cursor from another device is a different stream, never a silent resume.
        let other = Cursor::parse("ops:device_journal:-:b1:dev-b:42").unwrap();
        assert!(!cursor.same_stream(&other));
        assert!(Cursor::from_row(&json!({"source":"x"})).is_none());
    }

    #[test]
    fn gap_wire_shape_is_the_client_contract() {
        let gap = GapEvent::broadcast_lag("device_journal", Some("d"), 4, 6);
        let wire = OpsFrame::Gap(gap).into_value();
        assert_eq!(wire["gap"]["from"], 4);
        assert_eq!(wire["gap"]["to"], 6);
        assert_eq!(wire["gap"]["count"], 3);
        assert_eq!(wire["gap"]["reason"], "broadcast_lag");
        assert_eq!(
            wire["gap"]["reread"],
            "/ops/query?after=ops:device_journal:-:-:d:3&device=d"
        );
        assert!(wire["gap"].get("coalesced").is_none());
        assert!(wire["gap"].get("prior_reasons").is_none());
    }

    #[test]
    fn subscriber_queue_stops_at_256_and_emits_one_gap() {
        let mut queue = VecDeque::new();
        let mut last_gap = None;
        for seq in 1..=OPS_SUBSCRIBER_CAPACITY + 1 {
            let row = json!({"source":"device_journal","boot":"b1","seq":seq});
            if let Some(gap) = OpsBuffer::enqueue(&mut queue, OpsFrame::Event(row)) {
                last_gap = Some(gap);
            }
        }
        assert_eq!(queue.len(), OPS_SUBSCRIBER_CAPACITY);
        let gap = last_gap.expect("overflow emits one gap, not silent lag");
        assert_eq!(gap.reason, "broadcast_lag");
        assert_eq!(gap.count, 1);
    }

    #[test]
    fn an_unscoped_open_hands_back_no_cursor() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&json!({"source":"device_journal","boot":"b1","device":"dev-a","seq":1}));
        buffer.push(&json!({"source":"device_journal","boot":"b1","device":"dev-b","seq":2}));
        let open = buffer.resume(None, None, 50);
        assert_eq!(open.events.len(), 2);
        assert!(
            open.new_cursor.is_none(),
            "no device means no honest handback"
        );

        let scoped = buffer.resume(None, Some("dev-a"), 50);
        assert_eq!(scoped.events.len(), 1);
        assert_eq!(scoped.events[0]["device"], "dev-a");
        assert_eq!(
            scoped.new_cursor.as_deref(),
            Some("ops:device_journal:-:b1:dev-a:1")
        );
    }

    #[test]
    fn another_devices_cursor_never_resumes_this_devices_rows() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=4 {
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":seq
            }));
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-b","seq":seq
            }));
        }
        let cursor = Cursor::parse("ops:device_journal:-:b1:dev-b:2").unwrap();
        let resume = buffer.resume(Some(&cursor), None, 50);
        assert!(resume.events.iter().all(|row| row["device"] == "dev-b"));
        assert_eq!(resume.gaps, Vec::new(), "same device resumes without a gap");

        let wrong = Cursor::parse("ops:device_journal:-:b1:dev-c:2").unwrap();
        let resume = buffer.resume(Some(&wrong), None, 50);
        assert_eq!(resume.gaps[0].reason, "journal_reset");
        assert!(
            resume.gaps[0]
                .reread
                .as_deref()
                .is_some_and(|url| url.contains("device=dev-a")),
            "the reread points at the retained stream's device"
        );
    }

    #[test]
    fn folding_a_different_reason_keeps_it_in_prior_reasons() {
        let mut buffer = OpsBuffer::new();
        buffer.push_gap(GapEvent::broadcast_lag("device_journal", Some("d"), 1, 2));
        buffer.push_gap(GapEvent {
            from: 3,
            to: 4,
            count: 2,
            reason: "relay_down",
            source: "device_journal".to_owned(),
            boot: None,
            reread: None,
            coalesced: 0,
            prior_reasons: Vec::new(),
        });
        let gaps = buffer.gaps();
        assert_eq!(gaps.len(), 1, "adjacent gaps fold into one fact");
        assert_eq!(gaps[0].reason, "relay_down");
        assert_eq!(gaps[0].prior_reasons, vec!["broadcast_lag".to_owned()]);
        assert_eq!(gaps[0].count, 4);
    }

    #[test]
    fn explicit_gap_is_recorded_without_inventing_a_row() {
        let mut buffer = OpsBuffer::new();
        assert!(buffer.is_empty());
        buffer.push_gap(GapEvent::broadcast_lag("device_journal", None, 3, 4));
        assert!(buffer.is_empty(), "a gap is not a row");
        assert_eq!(buffer.gaps().len(), 1);
        assert_eq!(buffer.gaps()[0].source, "device_journal");
    }
}
