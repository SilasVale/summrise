//! The Ops replay substrate's assembly: the ring is [`replay`], the resume cursor [`cursor`] and
//! the wire vocabulary [`gap`], re-exported here so every `crate::audit::*` path is unchanged.

mod cursor;
mod gap;
mod replay;

pub(crate) use cursor::{LastEventId, OpsReplay};
pub(crate) use gap::{GapEvent, GapReason, OpsFrame};
pub(crate) use replay::OpsReplayBuffer;

#[cfg(test)]
mod ops_tests {
    use super::super::{
        Audit, AUDIT_MAX_BYTES, DEVICE_EVENT_REPLAY_CAPACITY, LIVE_AUDIT_CAPACITY,
        OPS_SUBSCRIBER_CAPACITY,
    };
    use super::*;
    use serde_json::Value;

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
