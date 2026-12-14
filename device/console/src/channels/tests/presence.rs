use super::*;

/// The unit-level truth the fleet row reads: a socket alone is not an observation.
#[tokio::test]
async fn a_socket_alone_is_not_presence() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let _open = registry.open(&id).await;

    assert!(
        !registry.online_for(&registry.local, &id),
        "an open channel is not a frame"
    );
    assert_eq!(
        registry.last_frame(&id),
        None,
        "the console has seen nothing, so it has no moment to serve"
    );
}

/// A frame ten seconds ago is inside the window, and the moment it arrived is what `/fleet`
/// would serve.
#[tokio::test]
async fn a_frame_ten_seconds_ago_is_online() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    clock.fetch_add(10_000, Ordering::Relaxed);
    assert!(
        registry.online_for(&registry.local, &id),
        "10 s is inside the {PRESENCE_WINDOW:?} window"
    );
    assert_eq!(registry.last_frame(&id), Some(1_000_000));
}

/// Past the window the channel is offline, and the moment is left where it was rather than
/// moved to now: the console saw the frame then, not later.
#[tokio::test]
async fn a_channel_silent_for_two_hundred_seconds_is_offline_with_the_same_moment() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    clock.fetch_add(200_000, Ordering::Relaxed);
    assert!(
        !registry.online_for(&registry.local, &id),
        "200 s is past the window"
    );
    assert_eq!(
        registry.last_frame(&id),
        Some(1_000_000),
        "the last moment is unchanged"
    );
}

/// A replacement starts with an empty presence clock: the old socket's frame is not evidence
/// that the new one is alive. The console's last-seen moment survives the close, because it
/// happened.
#[tokio::test]
async fn a_reopened_channel_has_no_presence_until_a_frame() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let id = device_id();
    let first = registry.open(&id).await;
    registry.record_frame(&id, first.generation);
    assert!(registry.online_for(&registry.local, &id));

    let second = registry.open(&id).await;
    assert!(
        !registry.online_for(&registry.local, &id),
        "the new channel has received no frame yet"
    );
    assert_eq!(
        registry.last_frame(&id),
        Some(1_000_000),
        "the moment the console saw is a fact about the past"
    );
    // A frame from the replaced socket must not count for the replacement either.
    registry.record_frame(&id, first.generation);
    assert!(
        !registry.online_for(&registry.local, &id),
        "a stale generation is not presence"
    );

    registry.record_frame(&id, second.generation);
    assert!(
        registry.online_for(&registry.local, &id),
        "the new channel's own frame is"
    );
}

/// Presence is keyed by the channel's owner as well as its device id: a workspace that does
/// not own the channel never reads it online, however recently its socket sent a frame.
#[tokio::test]
async fn a_foreign_workspace_never_reads_a_device_online() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let b = ws(2);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    assert!(registry.online_for(&a, &id), "the owner reads its channel");
    assert!(
        !registry.online_for(&b, &id),
        "another workspace is never online for this device"
    );
}

/// One device id under two workspaces: the answer follows the channel's current owner and
/// never leaks the other workspace's row or presence.
#[tokio::test]
async fn the_same_device_id_in_two_workspaces_never_crosses() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let b = ws(2);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert_eq!(registry.services(&a, &id), names(&["terminal"]));
    assert!(!registry.online_for(&b, &id));
    assert!(registry.services(&b, &id).is_empty());

    // The same id reconnects under B: the channel is B's now and A reads nothing.
    registry.admit_for(&id, &b);
    let reopened = registry.open(&id).await;
    registry.record_frame(&id, reopened.generation);
    assert!(!registry.online_for(&a, &id), "A never reads B's channel");
    assert!(registry.online_for(&b, &id));
    assert!(registry.services(&a, &id).is_empty());
    assert!(registry
        .route_service(&a, &names(&["terminal"])[0])
        .is_empty());
}

/// A device id from another workspace answers exactly like one that does not exist: offline
/// and no services, with no error and no different shape to probe.
#[tokio::test]
async fn an_unknown_device_and_a_foreign_device_answer_the_same() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let b = ws(2);
    let id = device_id();
    let unknown = "ff".repeat(32);
    registry.admit_for(&id, &b);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert!(registry.online_for(&b, &id), "the device is real in B");

    assert_eq!(
        registry.online_for(&a, &id),
        registry.online_for(&a, &unknown),
        "a foreign id and an unknown id answer the same"
    );
    assert!(!registry.online_for(&a, &id));
    assert_eq!(
        registry.services(&a, &id),
        registry.services(&a, &unknown),
        "neither names a service"
    );
    assert!(registry
        .route_service(&a, &names(&["terminal"])[0])
        .is_empty());
}

/// The window is inclusive at its edge and exclusive one millisecond past it.
#[tokio::test]
async fn presence_expires_exactly_at_the_window() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);

    clock.fetch_add(PRESENCE_WINDOW.as_millis() as u64, Ordering::Relaxed);
    assert!(
        registry.online_for(&a, &id),
        "exactly at the window is still inside it"
    );
    clock.fetch_add(1, Ordering::Relaxed);
    assert!(
        !registry.online_for(&a, &id),
        "one millisecond past the window is offline"
    );
}

/// The window is derived from the device's report cadence rather than chosen independently.
#[test]
fn the_presence_window_is_two_and_a_half_host_reports() {
    assert_eq!(PRESENCE_WINDOW, DEVICE_REPORT_INTERVAL * 5 / 2);
    assert_eq!(PRESENCE_WINDOW, Duration::from_secs(150));
}

/// What the operator's device list reads: a channel that is open now, and what the device said
/// about itself on the way in.
#[tokio::test]
async fn the_registry_reports_online_and_what_the_device_announced() {
    let registry = ChannelRegistry::new();
    assert!(
        !registry.online_for(&registry.local, &device_id()),
        "no channel yet"
    );
    assert_eq!(registry.version(&device_id()), None);
    assert_eq!(registry.name(&device_id()), None);

    registry.announce_version(&device_id(), "0.3.11");
    registry.announce_name(&device_id(), "desktop-9vh92bj");
    assert_eq!(registry.version(&device_id()).as_deref(), Some("0.3.11"));
    assert_eq!(
        registry.name(&device_id()).as_deref(),
        Some("desktop-9vh92bj")
    );

    let open = registry.open(&device_id()).await;
    assert!(
        !registry.online_for(&registry.local, &device_id()),
        "a channel that has sent no frame is not presence"
    );
    registry.record_frame(&device_id(), open.generation);
    assert!(
        registry.online_for(&registry.local, &device_id()),
        "the frame is what makes it online"
    );
}

/// A channel boundary is a fleet change: the machine list the page holds is invalidated at both
/// edges, so an operator watching it does not wait for the fallback read.
#[tokio::test]
async fn a_join_and_a_leave_each_publish_a_fleet_event() {
    use crate::audit::Audit;
    use serde_json::json;

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("summrise-fleet-event-{unique}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let audit = Audit::new(&dir, crate::audit::AUDIT_MAX_BYTES);
    let mut live = audit.follow();
    let registry = ChannelRegistry::recording(audit, Arc::new(|| 1_000_000));
    let id = device_id();
    registry.admit_for(&id, &registry.local);

    let open = registry.open(&id).await;
    assert_eq!(
        live.try_recv().expect("the join publishes"),
        json!({ "fleet": true })
    );

    registry.close(&id, open.generation, &open.pending).await;
    assert_eq!(
        live.try_recv().expect("the leave publishes"),
        json!({ "fleet": true })
    );

    let _ = std::fs::remove_dir_all(&dir);
}
