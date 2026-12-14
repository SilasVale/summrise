//! The reconnect cursor: the last event id a viewer sends back, from the header or the ruled
//! `?from=N` query form.
//!
//! Split from `entry/events.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The `cursor` member of the stream call, or why the request cannot name one.
///
/// `?from=N` (U-C36-5 B) is the explicit query form and wins when present; a value that is not a
/// `u64` is refused rather than dropped. Otherwise the `Last-Event-ID` text goes through
/// [`upstream_cursor`] verbatim and is kept only when it is a `u64` - the protocol's cursor type -
/// so a string is never smuggled into the field.
pub(crate) fn cursor_from(headers: &HeaderMap, query: Option<&str>) -> Result<Option<u64>, ()> {
    if let Some(from) = query_parameter(query, "from") {
        return from.parse::<u64>().map(Some).map_err(|_| ());
    }
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok());
    Ok(upstream_cursor(last_event_id).and_then(|text| text.parse::<u64>().ok()))
}

/// One query parameter's raw value (no percent decoding: a cursor is digits).
pub(crate) fn query_parameter<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then_some(value)
    })
}
