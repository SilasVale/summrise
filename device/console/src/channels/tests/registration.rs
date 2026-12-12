use super::*;

#[test]
fn a_status_frame_carries_a_service_registration() {
    let frame = status(json!({
        "host": { "machine": "workshop" },
        "services": { "v": 1, "names": ["browser", "files"] },
    }));

    assert!(frame.host.is_some(), "the host section is unchanged");
    assert_eq!(frame.services, Some(names(&["browser", "files"])));
}

/// An older device sends no section: that is the ordinary absent member, not a failure.
#[test]
fn a_frame_without_services_is_an_older_device_not_an_error() {
    let frame = status(json!({ "host": { "machine": "workshop" } }));

    assert!(frame.host.is_some());
    assert_eq!(frame.services, None);
}

/// The member is additive: a reader that only knows the old sections reads exactly what it
/// read before, so an old console is not disturbed by a new device.
#[test]
fn an_old_reader_sees_the_old_sections_unchanged() {
    let without = status(json!({ "host": { "machine": "workshop" }, "channel_gap_ms": 41 }));
    let with = status(json!({
        "host": { "machine": "workshop" },
        "channel_gap_ms": 41,
        "services": { "v": 1, "names": ["terminal"] },
    }));

    assert_eq!(with.host, without.host);
    assert_eq!(with.gap_ms, without.gap_ms);
    assert!(with.services.is_some());
}

#[test]
fn a_malformed_name_refuses_the_whole_registration() {
    let frame = status(json!({
        "host": { "machine": "workshop" },
        "services": { "v": 1, "names": ["browser", "Nope"] },
    }));

    assert_eq!(frame.services, None, "one bad name is not half-registered");
    assert!(frame.host.is_some(), "the rest of the frame still reads");
}

#[test]
fn an_unknown_registration_version_is_ignored() {
    let frame = status(json!({ "services": { "v": 2, "names": ["terminal"] } }));

    assert_eq!(frame.services, None);
}

#[tokio::test]
async fn a_channel_registers_services_and_loses_them_on_close() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    registry.register_services(&id, open.generation, &names(&["browser", "files"]));
    assert_eq!(
        registry.services(&registry.local, &id),
        names(&["browser", "files"])
    );

    registry.close(&id, open.generation, &open.pending).await;
    assert!(
        registry.services(&registry.local, &id).is_empty(),
        "a closed channel serves nothing"
    );
}

#[tokio::test]
async fn a_reconnect_replaces_the_previous_registration() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let first = registry.open(&id).await;
    registry.record_frame(&id, first.generation);
    registry.register_services(&id, first.generation, &names(&["browser", "files"]));

    let second = registry.open(&id).await;
    registry.record_frame(&id, second.generation);
    assert!(
        registry.services(&registry.local, &id).is_empty(),
        "the replacement starts with none of the old channel's names"
    );
    // A late frame from the replaced socket cannot put them back.
    registry.register_services(&id, first.generation, &names(&["stale"]));
    assert!(registry.services(&registry.local, &id).is_empty());

    registry.register_services(&id, second.generation, &names(&["terminal"]));
    assert_eq!(
        registry.services(&registry.local, &id),
        names(&["terminal"])
    );

    registry
        .close(&id, second.generation, &second.pending)
        .await;
    assert!(registry.services(&registry.local, &id).is_empty());
}

#[tokio::test]
async fn services_expire_with_presence() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert_eq!(
        registry.services(&registry.local, &id),
        names(&["terminal"])
    );

    clock.fetch_add(200_000, Ordering::Relaxed);
    assert!(
        !registry.online_for(&registry.local, &id),
        "a channel silent past the presence window is offline"
    );
    assert!(
        registry.services(&registry.local, &id).is_empty(),
        "a channel silent past the presence window no longer serves its names"
    );
    assert!(
        lock(&registry.directory)
            .list(&registry.local, &id)
            .is_empty(),
        "the stale directory row was dropped, not kept"
    );
}

/// A silent channel is offline for its own workspace too, and reading it drops its row.
#[tokio::test]
async fn a_silent_channel_is_offline_and_its_directory_row_is_dropped() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert_eq!(registry.services(&a, &id), names(&["terminal"]));

    clock.fetch_add(200_000, Ordering::Relaxed);
    assert!(!registry.online_for(&a, &id));
    assert!(registry.services(&a, &id).is_empty());
    assert!(lock(&registry.directory).list(&a, &id).is_empty());
}

/// Closing the channel removes its directory row: a name that outlived its channel would
/// resolve to a machine that is no longer serving it.
#[tokio::test]
async fn a_disconnected_channel_leaves_no_directory_row() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert_eq!(registry.services(&a, &id), names(&["terminal"]));

    registry.disconnect(&id);
    assert!(!registry.online_for(&a, &id));
    assert!(registry.services(&a, &id).is_empty());
    assert!(lock(&registry.directory).list(&a, &id).is_empty());
}

/// A registration belongs to the workspace that owns the channel. A `workspace`
/// member in the frame is an unknown member, not a fact, so it changes nothing.
#[tokio::test]
async fn a_service_registration_lands_under_the_channels_owner() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = crate::workspace::Workspace::fixture(1).id;
    let b = crate::workspace::Workspace::fixture(2).id;
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    // The frame names B, but the row is the owner's: A.
    let frame = status(json!({
        "workspace": b.as_hex(),
        "services": { "v": 1, "names": ["terminal"] },
    }));
    let services = frame.services.expect("the registration is read");
    registry.register_services(&id, open.generation, &services);

    assert_eq!(
        registry.services(&a, &id),
        names(&["terminal"]),
        "A owns the row"
    );
    assert!(
        registry.services(&b, &id).is_empty(),
        "B's directory never holds A's channel"
    );
    assert!(
        registry
            .route_service(&b, &names(&["terminal"])[0])
            .is_empty(),
        "a name registered under A never routes in B"
    );

    // The B-path twin: the same registration on B's own channel lands in B.
    let b_id = "cd".repeat(32);
    registry.admit_for(&b_id, &b);
    let b_open = registry.open(&b_id).await;
    registry.record_frame(&b_id, b_open.generation);
    registry.register_services(&b_id, b_open.generation, &names(&["terminal"]));
    assert_eq!(
        registry.services(&b, &b_id),
        names(&["terminal"]),
        "B owns its own row"
    );
    assert!(
        registry.services(&a, &b_id).is_empty(),
        "A never sees B's row"
    );
}

#[tokio::test]
async fn a_registration_over_the_cap_keeps_the_previous_set() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    let full: Vec<ServiceName> = (0..crate::directory::MAX_SERVICES_PER_DEVICE)
        .map(|index| ServiceName::parse(&format!("svc-{index:02}")).expect("valid"))
        .collect();
    registry.register_services(&id, open.generation, &full);
    assert_eq!(registry.services(&registry.local, &id).len(), full.len());

    let mut one_more = full.clone();
    one_more.push(ServiceName::parse("one-more").expect("valid"));
    registry.register_services(&id, open.generation, &one_more);
    assert_eq!(
        registry.services(&registry.local, &id),
        full,
        "a refused registration changes nothing"
    );
}
