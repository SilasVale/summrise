//! The dial slot and generation tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

/// A dial handle over a freshly joined session, for slot tests: joining binds and
/// registers with the broker, but nothing dials a peer.
async fn joined_handle(label: &str, broker: &str) -> (Device, DialHandle) {
    let device = device(label, broker, None);
    let session = device
        .link
        .join()
        .await
        .expect("the slot-test device joins");
    (device, DialHandle::new(session))
}

#[test]
fn a_new_dial_slot_snapshots_generation_zero_and_no_handle() {
    let (generation, handle) = DialSlot::new().snapshot();
    assert_eq!(generation, 0, "a fresh slot has published nothing");
    assert!(handle.is_none(), "a fresh slot holds no dial handle");
}

#[tokio::test]
async fn a_published_handle_is_visible_through_a_cloned_slot() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lower-keyed device is the target and the higher-keyed publishes, so the
    // publisher is the direct dialer by construction.
    let mut devices = [
        device("mesh-slot-publish-a", &broker, Some(relay)),
        device("mesh-slot-publish-b", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("two devices were created")
        .0;
    let publisher_index = 1 - target_index;
    let target_peer = devices[target_index].peer_id();
    let publisher_peer = devices[publisher_index].peer_id();
    assert!(
        publisher_peer > target_peer,
        "the publisher outranks the target key, so the publisher is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let session = devices[publisher_index]
        .link
        .join()
        .await
        .expect("the publisher joins");
    let slot = DialSlot::new();
    let reader = slot.clone();
    slot.publish(1, DialHandle::new(session));
    let (generation, handle) = reader.snapshot();
    assert_eq!(
        generation, 1,
        "a cloned slot sees the generation published through the original"
    );
    let handle = handle.expect("a cloned slot sees the handle published through the original");
    let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
        .await
        .expect("the cloned-slot dial timed out")
        .expect("the handle seen through the cloned slot dials the target");
    // Keep the channel open until the target's handler has run (see the slot controls).
    wait_for_peer_count(&seen, 1).await;
    assert_eq!(
        seen.lock().expect("the peer record")[0],
        publisher_peer,
        "the handle seen through the cloned slot is the publisher's handle"
    );
    drop(channel);
}

#[tokio::test]
async fn publishing_a_newer_generation_replaces_the_snapshot_handle() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lowest-keyed device is the target, so both publishers outrank it and the
    // direct role (the higher key dials) is decided before any dial, not hoped for.
    let mut devices = [
        device("mesh-slot-gen-a", &broker, Some(relay)),
        device("mesh-slot-gen-b", &broker, Some(relay)),
        device("mesh-slot-gen-c", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    let publisher_indices: Vec<usize> = (0..devices.len())
        .filter(|index| *index != target_index)
        .collect();
    let target_peer = devices[target_index].peer_id();
    let first_peer = devices[publisher_indices[0]].peer_id();
    let second_peer = devices[publisher_indices[1]].peer_id();
    assert!(
        first_peer != second_peer,
        "the two publishers are two different devices"
    );
    assert!(
        first_peer > target_peer && second_peer > target_peer,
        "both publishers outrank the target key, so each is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    let mut handles = Vec::new();
    for index in &publisher_indices {
        devices[*index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let session = devices[*index]
            .link
            .join()
            .await
            .expect("the publisher joins");
        handles.push(DialHandle::new(session));
    }
    // Controls: each publisher handle reaches the target on its own, so the identity
    // assertion below cannot pass on a dial that never worked in the first place.
    for (handle, peer) in handles
        .iter()
        .zip([first_peer.clone(), second_peer.clone()])
    {
        let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
            .await
            .expect("the control dial timed out")
            .expect("the control dial reaches the target");
        // Keep the channel open until the target's handler has run: dropping it
        // first closes the connection before the accept side is ever polled.
        let recorded = seen.lock().expect("the peer record").len() + 1;
        wait_for_peer_count(&seen, recorded).await;
        assert_eq!(
            seen.lock().expect("the peer record")[recorded - 1],
            peer,
            "the control dialer is the publisher that dialed"
        );
        drop(channel);
    }
    let mut handles = handles.into_iter();
    let first = handles.next().expect("the first publisher handle");
    let second = handles.next().expect("the second publisher handle");
    let slot = DialSlot::new();
    slot.publish(1, first);
    let (generation, _) = slot.snapshot();
    assert_eq!(generation, 1, "the first publish lands at generation 1");
    slot.publish(2, second);
    let (generation, handle) = slot.snapshot();
    assert_eq!(
        generation, 2,
        "publishing a newer generation replaces the snapshot's generation"
    );
    let handle = handle.expect("the replaced snapshot still carries a dial handle");
    let baseline = seen.lock().expect("the peer record").len();
    let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
        .await
        .expect("the snapshot dial timed out")
        .expect("the snapshot handle dials the target");
    // Keep the channel open until the target's handler has run (see the controls).
    wait_for_peer_count(&seen, baseline + 1).await;
    drop(channel);
    let recorded = seen.lock().expect("the peer record");
    assert_eq!(
        recorded.len(),
        baseline + 1,
        "the snapshot dial reaches the target exactly once"
    );
    assert_eq!(
        recorded[baseline], second_peer,
        "the snapshot handle is the second publisher's handle"
    );
    assert_ne!(
        recorded[baseline], first_peer,
        "the snapshot handle is not the first publisher's handle"
    );
}

/// The reader-side guard in miniature: a snapshot with no handle refuses the dial
/// before anything reaches the peer; a live handle is dialed as published.
async fn dial_through_slot(
    slot: &DialSlot,
    target_peer: &str,
) -> Option<Result<Channel, SessionError>> {
    match slot.snapshot() {
        (_, Some(handle)) => Some(handle.dial(target_peer, now_ms()).await),
        (_, None) => None,
    }
}

#[tokio::test]
async fn clearing_a_slot_drops_the_handle_but_keeps_the_generation() {
    let broker = start_broker().await;
    let (_first_device, first) = joined_handle("mesh-slot-clear1", &broker).await;
    let (_second_device, second) = joined_handle("mesh-slot-clear2", &broker).await;
    let slot = DialSlot::new();
    let reader = slot.clone();
    slot.publish(1, first);
    let (generation, handle) = slot.snapshot();
    assert_eq!(generation, 1, "the first publish lands at generation 1");
    assert!(handle.is_some(), "the published slot carries a dial handle");
    slot.clear();
    let (generation, handle) = slot.snapshot();
    assert_eq!(generation, 1, "clear keeps the published generation");
    assert!(handle.is_none(), "a cleared slot holds no dial handle");
    let (generation, handle) = reader.snapshot();
    assert_eq!(generation, 1, "clear keeps the published generation");
    assert!(handle.is_none(), "a cleared slot holds no dial handle");
    slot.publish(2, second);
    let (generation, handle) = slot.snapshot();
    assert_eq!(
        generation, 2,
        "the publish after a clear lands at generation 2"
    );
    assert!(
        handle.is_some(),
        "the publish after a clear carries a dial handle"
    );
}

#[tokio::test]
async fn a_cleared_slot_refuses_the_reader_side_dial_without_reaching_the_peer() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lowest-keyed device is the target and the highest-keyed is the publisher:
    // the publisher outranks the target, so it is the direct dialer by construction.
    let mut devices = [
        device("mesh-slot-refuse-a", &broker, Some(relay)),
        device("mesh-slot-refuse-b", &broker, Some(relay)),
        device("mesh-slot-refuse-c", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    let publisher_index = devices
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    assert_ne!(
        target_index, publisher_index,
        "the target and the publisher are different devices"
    );
    let target_peer = devices[target_index].peer_id();
    let publisher_peer = devices[publisher_index].peer_id();
    assert!(
        publisher_peer > target_peer,
        "the publisher outranks the target key, so the publisher is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let session = devices[publisher_index]
        .link
        .join()
        .await
        .expect("the publisher joins");
    let slot = DialSlot::new();
    slot.publish(1, DialHandle::new(session));
    // Control: while the slot holds a live handle the reader guard dials through,
    // and the target records the publisher as the dialer.
    let channel = timeout(PATIENCE, dial_through_slot(&slot, &target_peer))
        .await
        .expect("the control dial timed out")
        .expect("the live slot passes a handle to the reader guard")
        .expect("the control dial reaches the target");
    // Keep the channel open until the target's handler has run: dropping it
    // first closes the connection before the accept side is ever polled.
    wait_for_peer_count(&seen, 1).await;
    assert_eq!(
        seen.lock().expect("the peer record")[0],
        publisher_peer,
        "the control dialer is the publisher device"
    );
    drop(channel);
    let baseline = seen.lock().expect("the peer record").len();
    slot.clear();
    let refused = dial_through_slot(&slot, &target_peer).await;
    assert!(
        refused.is_none(),
        "a cleared slot refuses the reader-side dial"
    );
    assert_eq!(
        seen.lock().expect("the peer record").len(),
        baseline,
        "no dial reaches the peer after the slot is cleared"
    );
}
