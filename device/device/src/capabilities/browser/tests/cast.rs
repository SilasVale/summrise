//! Screencast tests, moved out of `browser::tests` as a pure move.

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn a_cast_delivers_the_newest_frame_and_stops() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-cast") else {
        return;
    };

    let target = registry
        .open(&data_url(FIRST_TITLE))
        .await
        .expect("a data URL opens");
    let first = registry.cast(&target).await.expect("a frame arrives");
    assert!(
        first.data.starts_with("/9j/"),
        "a base64 JPEG starts with the JPEG magic: {:?}",
        &first.data[..first.data.len().min(16)]
    );
    assert!(
        first.data.len() > 100,
        "a real frame is more than 100 bytes: {}",
        first.data.len()
    );
    assert!(first.at_ms > 0, "the frame says when it arrived");

    // A second ask is answered by the live stream, not by a new connect: same frame or newer.
    let second = registry
        .cast(&target)
        .await
        .expect("a second frame arrives");
    assert!(second.at_ms >= first.at_ms);

    // Stopping is prompt even though the stream is idle rather than finished.
    assert!(registry.cast_stop(&target).await);
    assert!(
        !registry.cast_stop(&target).await,
        "a stopped stream is not running"
    );

    // Closing the tab ends its stream, and the browser then goes away cleanly.
    registry.close(&target).await.expect("the tab closes");
    assert!(registry.shutdown().await, "the browser was running");
}

/// Pure refcount ordering: the registry keeps one `CastRefs` per target. This drives the same
/// operations (observer join/release, in-flight ask, explicit stop, several targets) without
/// launching Chrome; the real-Chrome cast delivery/stop test above covers the reader itself.
#[test]
fn cast_refs_orders_observers_asks_and_multiple_targets() {
    use crate::capabilities::browser::registry::CastRefs;
    use std::collections::BTreeMap;

    // Two observers share one reader: the first release keeps it, the last stops it.
    let mut refs = CastRefs::new(false, false);
    refs.observe();
    refs.observe();
    assert_eq!((refs.observers(), refs.asks()), (2, 0));
    assert!(!refs.release_observer(), "the first of two observers left");
    assert!(!refs.idle());
    assert!(
        refs.release_observer(),
        "the last observer left: stop the reader"
    );

    // An in-flight `cast` ask survives the last observer leaving; the reader is not stopped.
    let mut refs = CastRefs::default();
    refs.ask();
    refs.observe();
    assert!(
        !refs.release_observer(),
        "an observer left while a cast ask is in flight"
    );
    assert_eq!((refs.observers(), refs.asks()), (0, 1));
    assert!(!refs.idle());
    refs.drop_ask();
    assert!(refs.idle(), "the ask returned and no observer remains");

    // Multi-target independence and explicit stop: the registry table is keyed by target;
    // releasing or stopping one target never touches another's observers/asks, and an explicit
    // stop removes the entry regardless of attached observers (their late release is a no-op).
    let mut table: BTreeMap<&str, CastRefs> = BTreeMap::new();
    table.insert("page-a", CastRefs::new(false, false));
    table.insert("page-b", CastRefs::new(false, false));
    table.get_mut("page-a").unwrap().observe();
    table.get_mut("page-a").unwrap().observe();
    table.get_mut("page-b").unwrap().observe();
    table.get_mut("page-b").unwrap().ask();
    assert!(!table.get_mut("page-a").unwrap().release_observer());
    assert_eq!(
        (
            table.get("page-b").unwrap().observers(),
            table.get("page-b").unwrap().asks()
        ),
        (1, 1),
        "page-b is independent of page-a's release"
    );
    // Explicit stop (panel stop / page close / shutdown) removes page-b with its observers still
    // attached; a later release finds no entry and does nothing.
    assert!(table.remove("page-b").is_some());
    assert!(table.get_mut("page-b").is_none());
    // page-a was untouched by page-b's stop and still ends on its last release.
    assert!(table.get_mut("page-a").unwrap().release_observer());
}
