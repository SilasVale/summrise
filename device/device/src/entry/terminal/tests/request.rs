//! Constructing the stream call: cursor forwarding and the closed request shape.

use super::*;

/// **THE RECONNECT CURSOR IS FORWARDED VERBATIM, AND NEVER AS A STRING.**
#[test]
fn the_reconnect_cursor_is_forwarded_verbatim() {
    let mut headers = HeaderMap::new();
    assert_eq!(cursor_from(&headers, None), Ok(None), "none invented");
    headers.insert("last-event-id", HeaderValue::from_static("7"));
    assert_eq!(cursor_from(&headers, None), Ok(Some(7)));
    // The console's ids are not numbers: the header still travels upstream (it is in the
    // inner headers), but the u64 cursor field stays absent rather than carrying text.
    headers.insert("last-event-id", HeaderValue::from_static("epoch-4:12"));
    assert_eq!(cursor_from(&headers, None), Ok(None));
    // The ruled query form wins, and an unparsable one is refused, not dropped.
    assert_eq!(cursor_from(&headers, Some("from=9&x=1")), Ok(Some(9)));
    assert_eq!(cursor_from(&headers, Some("from=nine")), Err(()));
}

/// **THE STREAM CALL IS THE PROTOCOL'S CLOSED SHAPE** for the terminal route: the instance
/// path, the browser query verbatim, and the cursor only when a `u64` cursor exists.
#[test]
fn the_stream_call_is_the_closed_terminal_shape() {
    let state = test_support::state();
    let headers = HeaderMap::new();
    let without = stream_request_body(
        &state,
        &headers,
        "/terminal/dev1/sess1/stream",
        None,
        "assertion".to_owned(),
        None,
    );
    assert_eq!(without["route"], "terminal.stream");
    assert_eq!(without["path"], "/terminal/dev1/sess1/stream");
    assert_eq!(without["query"], Value::Null);
    assert!(without.get("cursor").is_none());
    assert_eq!(
        EntryCall::new(ENTRY_OP_STREAM_REQUEST, without).validate(),
        Ok(())
    );
    let with = stream_request_body(
        &state,
        &headers,
        "/terminal/dev1/sess1/stream",
        Some("from=7".to_owned()),
        "assertion".to_owned(),
        Some(7),
    );
    assert_eq!(with["query"], "from=7");
    assert_eq!(with["cursor"], json!(7));
    assert_eq!(
        EntryCall::new(ENTRY_OP_STREAM_REQUEST, with).validate(),
        Ok(())
    );
}
