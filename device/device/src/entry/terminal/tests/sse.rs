//! The SSE answer: a lagged viewer and the response headers.

use super::*;

/// **A LAGGED VIEWER GETS ONE FAULT AND ITS STREAM CLOSES** (U-C36-11 A for this route), and
/// no event name outside the page's vocabulary is written.
#[tokio::test]
async fn a_lagged_viewer_maps_to_the_ruled_shape() {
    let feed = Feed::new(limits());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    // viewer_slots = 2: five publishes keep the newest two and drop three; the terminal push
    // evicts one more, so the first frame this viewer sees reports four dropped rows.
    for chunk in [&b"a"[..], &b"b"[..], &b"c"[..], &b"d"[..], &b"e"[..]] {
        feed.publish(Arc::from(chunk)).expect("a live feed");
    }
    feed.end(StreamEnd::UpstreamEnd);
    let mut data = sse_response(viewer).into_body().into_data_stream();
    let first = data
        .next()
        .await
        .expect("one frame")
        .expect("the frame reads");
    assert_eq!(
        std::str::from_utf8(&first).expect("SSE is UTF-8"),
        "event: fault\ndata: {\"sentence\":\"entry_stream_limit\",\"status\":503}\n\n"
    );
    assert!(
        data.next().await.is_none(),
        "the lagged viewer's stream closes after its fault"
    );
}

/// **THE SSE ANSWER IS UNCACHED AND UNBUFFERED.**
#[test]
fn the_sse_answer_is_uncached_and_unbuffered() {
    let feed = Feed::new(limits());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let response = sse_response(viewer);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream"
    );
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    assert_eq!(response.headers().get("x-accel-buffering").unwrap(), "no");
}
