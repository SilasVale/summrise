use super::super::control::{CONTROL_GATE, CONTROL_RETRY_INTERVAL};
use super::*;

#[test]
fn an_old_device_that_never_advertised_gets_no_control_frame() {
    let registry = ChannelRegistry::new();
    // A 2.0.47 status frame carries neither `features` nor `epoch`: the console reads the
    // absence as "old" and announces no control version for it.
    let old = status(json!({ "host": { "machine": "workshop", "caps": [] } }));
    assert!(old.status, "an id-less frame is the device's status report");
    assert_eq!(old.control_state, None, "no features member means old");
    assert_eq!(old.epoch, None, "an old device reports no epoch pin");
    assert!(
        !registry.supports_control("old"),
        "no status frame means no control frame"
    );
    assert!(
        !registry.send_control("old", "{}".to_owned()),
        "the gate refuses before touching a socket"
    );

    let advertised = status(json!({
        "host": { "machine": "workshop" },
        "features": { "control_state": 1 }
    }));
    assert_eq!(advertised.control_state, Some(1));
    registry.announce_control_state("new", advertised.control_state.expect("advertised"));
    assert!(registry.supports_control("new"));
}

/// A bump whose write is lost to a full queue is kept, not dropped: the retry writes it.
#[tokio::test]
async fn a_full_queue_does_not_lose_the_epoch() {
    let (registry, mut open, id, clock) = controlled_device(1_000_000).await;
    fill_queue(&registry, &id);

    registry.broadcast_epoch(&registry.local, 5, control(5));
    assert_eq!(
        registry.control_pending(),
        1,
        "the fact is owed, not silently dropped"
    );

    // Drain the backlog; the retry then writes the owed fact.
    for _ in 0..CHANNEL_CAPACITY {
        assert_eq!(epoch_of(&open.next_control_frame().await), 1);
    }
    clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
    assert_eq!(
        registry.retry_pending_control(clock.load(Ordering::Relaxed)),
        1
    );
    assert_eq!(epoch_of(&open.next_control_frame().await), 5);
}

/// The device's status epoch is the acknowledgement: it clears exactly the fact it satisfies.
#[tokio::test]
async fn a_device_that_reports_its_epoch_clears_the_pending_fact() {
    let (registry, mut open, id, _clock) = controlled_device(1_000_000).await;

    registry.broadcast_epoch(&registry.local, 6, control(6));
    assert_eq!(epoch_of(&open.next_control_frame().await), 6);
    assert_eq!(registry.control_pending(), 1, "no acknowledgement yet");

    registry.record_applied_epoch(&id, 6);
    assert_eq!(registry.control_pending(), 0);
    assert_eq!(registry.applied_epoch(&id), Some(6));
}

/// A device that advertised but did not apply is written again one interval later, not before.
#[tokio::test]
async fn a_device_behind_is_resent_within_the_retry_interval() {
    let (registry, mut open, _id, clock) = controlled_device(1_000_000).await;

    registry.broadcast_epoch(&registry.local, 8, control(8));
    assert_eq!(epoch_of(&open.next_control_frame().await), 8);

    clock.fetch_add(9_999, Ordering::Relaxed);
    assert_eq!(
        registry.retry_pending_control(clock.load(Ordering::Relaxed)),
        0
    );
    assert!(
        open.try_control_frame().is_none(),
        "less than one interval is not a retry"
    );

    clock.fetch_add(1, Ordering::Relaxed);
    assert_eq!(
        registry.retry_pending_control(clock.load(Ordering::Relaxed)),
        1
    );
    assert_eq!(epoch_of(&open.next_control_frame().await), 8);
}

/// The < 60 s gate, deterministically: bump at T, first write lost, retry at T+10 s applies.
#[tokio::test]
async fn a_bump_reaches_a_connected_device_within_the_gate() {
    let (registry, mut open, id, clock) = controlled_device(1_000_000).await;
    fill_queue(&registry, &id);

    let bump_at = clock.load(Ordering::Relaxed);
    registry.broadcast_epoch(&registry.local, 9, control(9));
    assert_eq!(registry.control_pending(), 1, "the first write is lost");

    for _ in 0..CHANNEL_CAPACITY {
        assert_eq!(epoch_of(&open.next_control_frame().await), 1);
    }
    clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
    assert_eq!(
        registry.retry_pending_control(clock.load(Ordering::Relaxed)),
        1
    );
    assert_eq!(epoch_of(&open.next_control_frame().await), 9);
    registry.record_applied_epoch(&id, 9);

    let applied_at = clock.load(Ordering::Relaxed);
    assert!(
        applied_at - bump_at <= CONTROL_GATE.as_millis() as u64,
        "applied at +{} ms, the gate is {CONTROL_GATE:?}",
        applied_at - bump_at
    );
}

/// A fact nobody acknowledges does not vanish: after the gate it is counted stuck.
#[tokio::test]
async fn a_device_that_never_acks_is_visible_as_stuck_after_the_gate() {
    let (registry, _open, _id, clock) = controlled_device(1_000_000).await;

    let bump_at = clock.load(Ordering::Relaxed);
    registry.broadcast_epoch(&registry.local, 4, control(4));

    assert_eq!(
        registry.control_stuck(bump_at + CONTROL_GATE.as_millis() as u64 - 1),
        0,
        "inside the gate is behind, not stuck"
    );
    assert_eq!(
        registry.control_stuck(bump_at + CONTROL_GATE.as_millis() as u64),
        1
    );
    assert_eq!(
        registry.control_pending(),
        1,
        "stuck is visible, never silently dropped"
    );
}

/// An old device must never see the unknown frame, however often the fact is offered.
#[tokio::test]
async fn an_old_device_without_the_feature_gets_no_control_frame() {
    let (registry, mut open, _id, clock) = {
        let (registry, clock) = registry_with_clock(1_000_000);
        let id = device_id();
        registry.admit_for(&id, &registry.local);
        let open = registry.open_for_test(&id).await;
        registry.record_frame(&id, open.generation);
        (registry, open, id, clock)
    };

    registry.broadcast_epoch(&registry.local, 3, control(3));
    clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
    assert_eq!(
        registry.retry_pending_control(clock.load(Ordering::Relaxed)),
        0
    );
    assert!(
        open.try_control_frame().is_none(),
        "an old device gets no control frame"
    );
}

/// A control frame is not a call: writing, retrying and acknowledging one writes no audit row.
#[tokio::test]
async fn a_control_frame_is_not_a_call() {
    use crate::audit::Audit;

    fn audit_rows(dir: &std::path::Path) -> Vec<serde_json::Value> {
        let record = summrise_record::Record::open_file(dir.join("audit.db"), u64::MAX)
            .expect("the audit record opens");
        let mut rows: Vec<serde_json::Value> = record
            .read_from(0)
            .expect("the audit record reads")
            .iter()
            .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
            .collect();
        rows.reverse();
        rows
    }

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("summrise-c4-4-{unique}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let reader = clock.clone();
    let audit = Audit::new(&dir, crate::audit::AUDIT_MAX_BYTES);
    let registry = ChannelRegistry::recording(
        audit.clone(),
        Arc::new(move || reader.load(Ordering::Relaxed)),
    );

    let id = device_id();
    registry.admit_for(&id, &registry.local);
    let mut open = registry.open_for_test(&id).await;
    let rows_after_join = audit_rows(&dir).len();
    assert_eq!(rows_after_join, 1, "the join is the only row so far");

    registry.record_frame(&id, open.generation);
    registry.announce_control_state(&id, 1);
    registry.broadcast_epoch(&registry.local, 2, control(2));
    assert_eq!(epoch_of(&open.next_control_frame().await), 2);
    registry.record_applied_epoch(&id, 2);
    clock.fetch_add(10_000, Ordering::Relaxed);
    registry.retry_pending_control(clock.load(Ordering::Relaxed));

    assert_eq!(
        audit_rows(&dir).len(),
        rows_after_join,
        "a control frame is not a call"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The applied-epoch ledger belongs to a registration, not to a device id for the process
/// lifetime: a channel that ends takes its entry with it.
#[tokio::test]
async fn a_closed_channel_leaves_no_applied_epoch() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    registry.admit_for(&id, &registry.local);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.record_applied_epoch(&id, 7);
    assert_eq!(registry.applied_epoch(&id), Some(7));

    registry.close(&id, open.generation, &open.pending).await;
    assert_eq!(registry.applied_epoch(&id), None);
}

/// A revoked device's entry goes with the registration the operator removed.
#[tokio::test]
async fn a_revoked_channel_leaves_no_applied_epoch() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    registry.admit_for(&id, &registry.local);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.record_applied_epoch(&id, 3);

    registry.disconnect(&id);
    assert_eq!(registry.applied_epoch(&id), None);
}
