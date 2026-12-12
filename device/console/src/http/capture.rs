//! The screen-capture evidence: reading the PNG out of a `screen.capture` answer and remembering
//! it so an activity row can open the image (`/activity/shot/:device/:id`, served by `audit.rs`).
//!
//! Split from `http.rs` (R1 sixth cut). The reading half is a Reply reader like `reply.rs`; the
//! remembering half lives here because the capture store is the only thing it touches.

use serde_json::{json, Value};

use crate::channels::Reply;

use super::AppState;

/// The base64 PNG a `screen.capture` answer carries, if it carries one at all.
///
/// The device's own tool answers a text content item holding `{format, data, width, height}`; an MCP
/// image content item (`content[0].data`) is accepted too, because that is the shape the protocol
/// names for an image and a future device may use it. The base64 is not decoded here: the capture
/// store validates it against the PNG signature before the image gets an id or a URL.
pub(super) fn screen_png(reply: &Reply) -> Option<String> {
    let Reply::Result(result) = reply else {
        return None;
    };
    let body = result.get("result").unwrap_or(result);
    if body
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let first = body.get("content")?.as_array()?.first()?;
    if let Some(data) = first.get("data").and_then(Value::as_str) {
        return Some(data.to_owned());
    }
    let text = first.get("text")?.as_str()?;
    let parsed: Value = serde_json::from_str(text).ok()?;
    parsed.get("data")?.as_str().map(str::to_owned)
}

/// Remember a `screen.capture` answer as evidence a row can open.
///
/// A screenshot is evidence a row can open, not a data URL in an event: the image stays in the
/// console's memory, and the event names the path and the moment. A device answer that is not a
/// PNG is still the device's result, but it gets no `shot` it cannot serve.
pub(super) fn remember_capture(
    app: &AppState,
    device: &str,
    reply: &Reply,
    evidence: &mut Option<Value>,
) {
    let Some(encoded) = screen_png(reply) else {
        return;
    };
    let captured_at_ms = (app.now)();
    let Some(image_id) = app
        .captures
        .remember_for(device, &encoded, &app.principal().workspace)
    else {
        return;
    };
    let evidence = evidence.get_or_insert_with(|| json!({}));
    if let Some(object) = evidence.as_object_mut() {
        object.insert(
            "shot".to_owned(),
            json!(format!("/activity/shot/{device}/{image_id}")),
        );
        object.insert("captured_at_ms".to_owned(), json!(captured_at_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_capture_is_read_from_a_text_item_or_an_image_item() {
        // The device's own tool answers a text item holding JSON; an MCP image item is the protocol's
        // other shape. Both carry the same base64, and neither is decoded until the capture store
        // checks the PNG signature.
        let text = Reply::Result(json!({
            "content": [{
                "type": "text",
                "text": json!({ "format": "png", "data": "QUJD", "width": 1, "height": 1 })
                    .to_string(),
            }],
            "isError": false,
        }));
        assert_eq!(screen_png(&text).as_deref(), Some("QUJD"));

        let image = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD", "mimeType": "image/png" }],
        }));
        assert_eq!(screen_png(&image).as_deref(), Some("QUJD"));

        let nested = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "image", "data": "QUJD" }] },
        }));
        assert_eq!(screen_png(&nested).as_deref(), Some("QUJD"));

        assert_eq!(
            screen_png(&Reply::Error(json!({ "error": {} }))),
            None
        );
        let failed = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD" }],
            "isError": true,
        }));
        assert_eq!(screen_png(&failed), None);
    }
}
