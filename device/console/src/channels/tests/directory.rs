use super::*;
use crate::channels::presence::MAX_PRESENCE_ROWS;

/// The view is one workspace's: its own devices are rows, another workspace's channel is not
/// a row at all. An empty workspace is an empty view, not an error or a default row.
#[tokio::test]
async fn a_presence_view_names_only_the_callers_workspace() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let b = ws(2);
    let a_id = "a1".repeat(32);
    let b_id = "b2".repeat(32);
    for (id, workspace) in [(&a_id, &a), (&b_id, &b)] {
        registry.admit_for(id, workspace);
        let open = registry.open(id).await;
        registry.record_frame(id, open.generation);
        registry.register_services(id, open.generation, &names(&["terminal"]));
    }

    let view_a = registry.presence_view(&a);
    assert_eq!(view_a.window_ms, PRESENCE_WINDOW.as_millis() as u64);
    assert!(!view_a.truncated);
    assert_eq!(
        view_a
            .devices
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [a_id.as_str()],
        "A's view names A's device only"
    );
    let row = view_a.row(&a_id).expect("A's own row");
    assert!(row.online);
    assert_eq!(row.services, names(&["terminal"]));
    assert!(
        view_a.row(&b_id).is_none(),
        "B is absent, not listed offline"
    );

    let view_b = registry.presence_view(&b);
    assert_eq!(
        view_b
            .devices
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [b_id.as_str()]
    );

    // A workspace no channel belongs to: an honest empty answer with the window still stated.
    let empty = registry.presence_view(&ws(9));
    assert!(empty.devices.is_empty());
    assert!(!empty.truncated);
    assert_eq!(empty.window_ms, PRESENCE_WINDOW.as_millis() as u64);
}

/// A device another workspace owns reads exactly like one that does not exist: no row, no
/// error, no field that could tell "foreign" from "unknown". And the foreign read changes
/// nothing about the owner's registration.
#[tokio::test]
async fn a_foreign_workspace_device_is_absent_not_denied() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let b = ws(2);
    let id = device_id();
    registry.admit_for(&id, &b);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));

    let unknown = "ff".repeat(32);
    assert_eq!(
        registry.presence_view(&a).row(&id),
        registry.presence_view(&a).row(&unknown),
        "a foreign id and an unknown id answer the same"
    );
    assert!(registry.presence_view(&a).row(&id).is_none());
    assert!(
        registry.presence_view(&b).row(&id).expect("B's row").online,
        "the owner still reads its channel"
    );
    assert_eq!(
        registry.services(&b, &id),
        names(&["terminal"]),
        "A's read did not touch B's row"
    );
}

/// An offline device keeps its row (the channel was known) but loses presence and services;
/// the moment of the last frame is a fact about the past and stays.
#[tokio::test]
async fn an_offline_device_is_listed_offline_without_services() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));

    clock.fetch_add(200_000, Ordering::Relaxed);
    let view = registry.presence_view(&a);
    let row = view.row(&id).expect("a known channel is still a row");
    assert!(!row.online, "silent past the window is offline");
    assert!(row.services.is_empty(), "an offline channel serves nothing");
    assert_eq!(
        row.last_frame_ms,
        Some(1_000_000),
        "the last moment is unchanged"
    );
    assert!(
        lock(&registry.directory).list(&a, &id).is_empty(),
        "the stale directory row was dropped, not kept"
    );
}

/// The view's row bound is the documented constant, and the cut is said out loud: a fleet over
/// it gets `truncated`, never a silently short answer.
#[tokio::test]
async fn the_presence_view_is_bounded_and_truncation_is_explicit() {
    assert_eq!(MAX_PRESENCE_ROWS, 1024);
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = ws(1);
    for index in 0..3u8 {
        let id = format!("{index:02x}").repeat(32);
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
    }

    let whole = registry.presence_view_capped(&a, 3);
    assert_eq!(whole.devices.len(), 3);
    assert!(!whole.truncated);

    let cut = registry.presence_view_capped(&a, 2);
    assert_eq!(cut.devices.len(), 2, "at most the cap is carried");
    assert!(cut.truncated, "a larger fleet says it was cut");
    // Sorted, so the cut is deterministic rather than map order.
    assert_eq!(cut.devices[0].id, "00".repeat(32));
    assert_eq!(cut.devices[1].id, "01".repeat(32));
}

/// A service name routes to the devices of one workspace that registered it, and to nothing
/// from another workspace - even when the device id and the name are the same.
#[tokio::test]
async fn route_service_answers_inside_one_workspace_only() {
    let (registry, _clock) = registry_with_clock(1_000_000);
    let a = crate::workspace::Workspace::fixture(1).id;
    let b = crate::workspace::Workspace::fixture(2).id;
    let first = "aa".repeat(32);
    let second = "bb".repeat(32);
    let foreign = "cc".repeat(32);
    for (id, workspace) in [(&first, &a), (&second, &a), (&foreign, &b)] {
        registry.admit_for(id, workspace);
        let open = registry.open(id).await;
        registry.record_frame(id, open.generation);
        registry.register_services(id, open.generation, &names(&["files"]));
    }

    assert_eq!(
        registry.route_service(&a, &names(&["files"])[0]),
        vec![first.clone(), second.clone()],
        "only workspace A's devices, sorted"
    );
    assert_eq!(
        registry.route_service(&b, &names(&["files"])[0]),
        vec![foreign],
        "B sees only its own device"
    );
    assert!(registry
        .route_service(&a, &names(&["terminal"])[0])
        .is_empty());
}

/// Presence is the evidence a service is still served: a silent channel never routes a call,
/// and its stale row is dropped on the way.
#[tokio::test]
async fn route_service_drops_a_row_whose_channel_is_gone() {
    let (registry, clock) = registry_with_clock(1_000_000);
    let a = crate::workspace::Workspace::fixture(1).id;
    let id = device_id();
    registry.admit_for(&id, &a);
    let open = registry.open(&id).await;
    registry.record_frame(&id, open.generation);
    registry.register_services(&id, open.generation, &names(&["terminal"]));
    assert_eq!(
        registry.route_service(&a, &names(&["terminal"])[0]),
        vec![id.clone()]
    );

    clock.fetch_add(200_000, Ordering::Relaxed);
    assert!(
        registry
            .route_service(&a, &names(&["terminal"])[0])
            .is_empty(),
        "a channel silent past the presence window routes nothing"
    );
    assert!(
        registry.services(&a, &id).is_empty(),
        "the stale row was dropped, not kept"
    );
}
