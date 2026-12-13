//! The record's change feed: envelopes over `record.db`, and the live fan-out.
//!
//! **THE RECORD IS THE STORE; THIS CRATE IS THE BUS.** Rows live in `summrise-record`; the bus
//! gives them the envelope shape, a sequence, a replay-then-live subscription, and the reset a
//! cursor below the retained window earns. A publish is one record insert (one transaction); a
//! read is one query. The segmented journal of earlier versions is imported once by [`Bus::open`],
//! keeping each row's sequence and moment.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use summrise_record::{Record, Row};
use tokio::sync::broadcast;

mod bus;
pub use self::bus::Bus;

mod legacy;
#[allow(unused_imports)] // bus.rs names these through the parent
use self::legacy::{envelope_of, import_legacy, moment_ms};

mod subscription;
pub use self::subscription::Subscription;

mod wire;
pub use self::wire::{Envelope, Plane, RecordFacts, Reset};
pub use self::wire::{
    DEFAULT_MAX_BYTES, DEFAULT_SEGMENT_BYTES, DEFAULT_SNAPSHOT_EVERY, RECORD_FILE, SCHEMA_VERSION,
};

mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-bus-{}-{}-{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn publishing_assigns_a_monotonic_sequence() {
        let dir = temp_dir("monotonic");
        let bus = Bus::open(&dir).unwrap();
        assert_eq!(bus.publish("a", Value::Null).unwrap().seq, 1);
        assert_eq!(bus.publish("b", Value::Null).unwrap().seq, 2);
        assert_eq!(bus.publish("c", Value::Null).unwrap().seq, 3);
        assert_eq!(bus.last_seq(), 3);
        let newest = bus.scan_newest(3).unwrap();
        assert_eq!(
            newest.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(newest[0].kind, "c");
    }

    #[test]
    fn reopening_continues_the_sequence() {
        let dir = temp_dir("reopen");
        {
            let bus = Bus::open(&dir).unwrap();
            bus.publish("a", Value::Null).unwrap();
            bus.publish("b", Value::Null).unwrap();
        }
        let bus = Bus::open(&dir).unwrap();
        assert_eq!(bus.last_seq(), 2);
        assert_eq!(bus.publish("c", Value::Null).unwrap().seq, 3);
    }

    #[tokio::test]
    async fn replay_from_a_cursor_then_live() {
        let dir = temp_dir("replay");
        let bus = Bus::open(&dir).unwrap();
        for index in 0..5 {
            bus.publish("e", json!({ "i": index })).unwrap();
        }
        let mut subscription = bus.subscribe(3).unwrap();
        assert_eq!(subscription.next().await.unwrap().seq, 3);
        assert_eq!(subscription.next().await.unwrap().seq, 4);
        assert_eq!(subscription.next().await.unwrap().seq, 5);
        bus.publish("live", Value::Null).unwrap();
        assert_eq!(subscription.next().await.unwrap().seq, 6);
    }

    #[test]
    fn a_traced_publish_carries_the_call() {
        let dir = temp_dir("traced");
        let bus = Bus::open(&dir).unwrap();
        let envelope = bus
            .publish_traced(
                Plane::Control,
                "call.started",
                None,
                Some("call-7"),
                json!({}),
            )
            .unwrap();
        assert_eq!(envelope.trace, Some(json!({ "call": "call-7" })));
        assert_eq!(
            bus.scan_newest(1).unwrap()[0].trace,
            Some(json!({ "call": "call-7" }))
        );
    }

    #[tokio::test]
    async fn subscribing_past_the_end_is_live_only() {
        let dir = temp_dir("past-end");
        let bus = Bus::open(&dir).unwrap();
        bus.publish("a", Value::Null).unwrap();
        let mut subscription = bus.subscribe(100).unwrap();
        assert!(subscription.try_next().is_none());
        bus.publish("b", Value::Null).unwrap();
        assert_eq!(subscription.next().await.unwrap().seq, 2);
    }

    #[test]
    fn retention_deletes_the_oldest_rows() {
        let dir = temp_dir("retention");
        let bus = Bus::open_with(&dir, 0, 400).unwrap();
        for index in 0..10 {
            bus.publish("e", json!({ "i": index, "pad": "x".repeat(40) }))
                .unwrap();
        }
        assert_eq!(bus.last_seq(), 10);
        assert!(
            bus.oldest_seq() > 1,
            "retention kept the budget: {}",
            bus.oldest_seq()
        );
        assert!(bus.oldest_seq() < 10, "retention left the newest rows");
    }

    #[test]
    fn reset_names_the_lost_range() {
        let dir = temp_dir("reset");
        let bus = Bus::open_with(&dir, 0, 300).unwrap();
        for index in 0..20 {
            bus.publish("e", json!({ "i": index, "pad": "x".repeat(40) }))
                .unwrap();
        }
        let oldest = bus.oldest_seq();
        assert!(oldest > 1);
        let reset = bus.reset(1).expect("the cursor is below the window");
        assert_eq!(reset.lost_from, 1);
        assert_eq!(reset.lost_to, oldest - 1);
        assert!(bus.reset(oldest).is_none());
    }

    #[test]
    fn scan_newest_beyond_the_end_answers_every_row() {
        let dir = temp_dir("scan-all");
        let bus = Bus::open(&dir).unwrap();
        bus.publish("a", Value::Null).unwrap();
        bus.publish("b", Value::Null).unwrap();
        assert_eq!(bus.scan_newest(10).unwrap().len(), 2);
        assert!(bus.scan_newest(0).unwrap().is_empty());
    }

    #[test]
    fn read_window_stops_at_the_limit_and_says_there_is_more() {
        let dir = temp_dir("window");
        let bus = Bus::open(&dir).unwrap();
        for index in 0..5 {
            bus.publish("e", json!({ "i": index })).unwrap();
        }
        let (page, more) = bus.read_window(None, 2).unwrap();
        assert_eq!(
            page.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [5, 4]
        );
        assert!(more);
        let (page, more) = bus.read_window(Some(4), 2).unwrap();
        assert_eq!(
            page.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [3, 2]
        );
        assert!(more);
        let (page, more) = bus.read_window(Some(2), 2).unwrap();
        assert_eq!(page.iter().map(|event| event.seq).collect::<Vec<_>>(), [1]);
        assert!(!more);
        assert!(bus.read_window(None, 0).unwrap().0.is_empty());
    }

    #[test]
    fn read_window_before_a_seq_excludes_it_and_everything_newer() {
        let dir = temp_dir("window-before");
        let bus = Bus::open(&dir).unwrap();
        for index in 0..4 {
            bus.publish("e", json!({ "i": index })).unwrap();
        }
        let (page, _) = bus.read_window(Some(3), 10).unwrap();
        assert_eq!(
            page.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [2, 1]
        );
    }

    impl Bus {
        fn publish_at(&self, ts: &str, kind: &str, payload: Value) -> io::Result<Envelope> {
            let envelope = Envelope {
                v: SCHEMA_VERSION,
                plane: Plane::Control,
                seq: 0,
                ts: ts.to_owned(),
                kind: kind.to_owned(),
                subject: None,
                trace: None,
                payload,
            };
            self.append(envelope)
        }
    }

    fn moment(ts: &str) -> u64 {
        DateTime::parse_from_rfc3339(ts).unwrap().timestamp_millis() as u64
    }

    #[test]
    fn read_between_includes_the_start_and_excludes_the_end() {
        let dir = temp_dir("between");
        let bus = Bus::open(&dir).unwrap();
        bus.publish_at("2026-11-13T10:00:00Z", "a", Value::Null)
            .unwrap();
        bus.publish_at("2026-11-13T10:00:01Z", "b", Value::Null)
            .unwrap();
        bus.publish_at("2026-11-13T10:00:02Z", "c", Value::Null)
            .unwrap();
        let (rows, more) = bus
            .read_between(
                moment("2026-11-13T10:00:00Z"),
                moment("2026-11-13T10:00:02Z"),
                10,
            )
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(!more);
    }

    #[test]
    fn read_between_stops_at_the_limit_and_says_more_lie_older() {
        let dir = temp_dir("between-limit");
        let bus = Bus::open(&dir).unwrap();
        for minute in 0..5 {
            bus.publish_at(&format!("2026-11-13T10:00:0{minute}Z"), "e", Value::Null)
                .unwrap();
        }
        let (rows, more) = bus
            .read_between(
                moment("2026-11-13T10:00:00Z"),
                moment("2026-11-13T10:01:00Z"),
                2,
            )
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(more);
    }

    #[test]
    fn read_between_of_an_empty_or_reversed_range_answers_nothing() {
        let dir = temp_dir("between-empty");
        let bus = Bus::open(&dir).unwrap();
        bus.publish_at("2026-11-13T10:00:00Z", "a", Value::Null)
            .unwrap();
        let start = moment("2026-11-13T10:00:00Z");
        assert!(bus.read_between(start, start, 10).unwrap().0.is_empty());
        assert!(bus.read_between(start + 1, start, 10).unwrap().0.is_empty());
        assert!(bus.read_between(start, start + 1, 0).unwrap().0.is_empty());
    }

    #[test]
    fn a_backup_is_a_readable_record() {
        let dir = temp_dir("backup");
        let bus = Bus::open(&dir).unwrap();
        bus.publish("a", json!({ "ok": true })).unwrap();
        bus.publish("b", Value::Null).unwrap();
        let backup = temp_dir("backup-copy");
        bus.backup_to(backup.join(RECORD_FILE)).unwrap();
        let copy = Bus::open(&backup).unwrap();
        assert_eq!(copy.last_seq(), 2);
        assert_eq!(copy.scan_newest(2).unwrap()[0].kind, "b");
    }

    fn envelope_line(seq: u64, ts: &str, kind: &str) -> String {
        serde_json::to_string(&json!({
            "v": 1,
            "plane": "control",
            "seq": seq,
            "ts": ts,
            "type": kind,
            "payload": { "i": seq },
        }))
        .unwrap()
    }

    #[test]
    fn an_old_journal_is_imported_once() {
        let dir = temp_dir("import");
        let journal = dir.join("journal");
        std::fs::create_dir_all(&journal).unwrap();
        let lines = [
            envelope_line(1, "2026-11-13T10:00:00Z", "boot"),
            envelope_line(2, "2026-11-13T10:00:01Z", "call.started"),
        ];
        std::fs::write(journal.join("000001.seg"), lines.join("\n") + "\n").unwrap();

        let bus = Bus::open(&journal).unwrap();
        assert_eq!(bus.last_seq(), 2, "the imported rows keep their sequence");
        assert_eq!(bus.oldest_seq(), 1);
        assert_eq!(bus.scan_newest(2).unwrap()[0].kind, "call.started");
        assert!(bus.reset(1).is_none(), "nothing was lost to retention");
        drop(bus);

        let bus = Bus::open(&journal).unwrap();
        assert_eq!(
            bus.scan_newest(10).unwrap().len(),
            2,
            "a second open does not duplicate"
        );
    }

    #[test]
    fn a_torn_segment_imports_the_whole_lines_it_holds() {
        let dir = temp_dir("import-torn");
        let journal = dir.join("journal");
        std::fs::create_dir_all(&journal).unwrap();
        let text = format!(
            "{}\n{}\n{{\"v\":1,\"seq\":3",
            envelope_line(1, "2026-11-13T10:00:00Z", "a"),
            envelope_line(2, "2026-11-13T10:00:01Z", "b"),
        );
        std::fs::write(journal.join("000001.seg"), text).unwrap();
        let bus = Bus::open(&journal).unwrap();
        assert_eq!(bus.last_seq(), 2);
        assert_eq!(bus.scan_newest(10).unwrap().len(), 2);
    }

    #[test]
    fn imported_rows_keep_their_moment() {
        let dir = temp_dir("import-moment");
        let journal = dir.join("journal");
        std::fs::create_dir_all(&journal).unwrap();
        let text = format!(
            "{}\n",
            envelope_line(1, "1970-01-01T00:00:10Z", "call.finished")
        );
        std::fs::write(journal.join("000001.seg"), text).unwrap();
        let bus = Bus::open(&journal).unwrap();
        let (rows, _) = bus
            .read_between(
                moment("1970-01-01T00:00:00Z"),
                moment("1970-01-01T00:00:20Z"),
                10,
            )
            .unwrap();
        assert_eq!(rows.len(), 1, "the imported row sits at its own moment");
    }

    #[test]
    fn an_existing_record_is_not_merged_with_old_segments() {
        let dir = temp_dir("import-existing");
        let journal = dir.join("journal");
        std::fs::create_dir_all(&journal).unwrap();
        {
            let bus = Bus::open(&journal).unwrap();
            bus.publish("live", Value::Null).unwrap();
        }
        let text = format!("{}\n", envelope_line(5, "2026-11-13T10:00:00Z", "stale"));
        std::fs::write(journal.join("000001.seg"), text).unwrap();
        let bus = Bus::open(&journal).unwrap();
        assert_eq!(bus.last_seq(), 1, "the record is authoritative");
        assert_eq!(bus.scan_newest(10).unwrap()[0].kind, "live");
    }

    #[test]
    fn check_answers_ok() {
        let dir = temp_dir("check");
        let bus = Bus::open(&dir).unwrap();
        bus.publish("a", Value::Null).unwrap();
        bus.check().expect("a fresh record is intact");
    }
}
