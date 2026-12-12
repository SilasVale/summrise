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
