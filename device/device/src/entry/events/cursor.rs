//! The composite per-device cursor the hub entry puts in each SSE event's `id:` line.
//!
//! One viewer follows several journals, so one reconnect cursor has to say where each device
//! stands: `ev1.<base64url(JSON object device→last delivered seq)>`. The page echoes the last
//! `id:` it saw on `Last-Event-ID`, and each device's follow resumes at `seq + 1`. A `device:<id>:<seq>`
//! id from the console era names one device and is still read; anything else, malformed or over
//! the bound, is treated as no cursor (a fresh tail), never as a partial map.

use std::collections::BTreeMap;

use base64::Engine as _;

/// The cursor id's version prefix.
pub(crate) const CURSOR_PREFIX: &str = "ev1.";
/// The most a `Last-Event-ID` value may be; a longer value is no cursor.
pub(crate) const MAX_CURSOR_BYTES: usize = 4096;
/// The most device entries one cursor map may carry.
pub(crate) const MAX_CURSOR_DEVICES: usize = 64;
/// The longest device id one cursor map may name.
pub(crate) const MAX_DEVICE_BYTES: usize = 128;

/// The last delivered sequence per device, as one viewer's reconnect cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FleetCursor {
    map: BTreeMap<String, u64>,
}

impl FleetCursor {
    /// No cursor: every device opens from its bounded tail.
    pub(crate) fn new() -> FleetCursor {
        FleetCursor::default()
    }

    /// Whether no device has a delivered sequence yet.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The last delivered sequence for `device`, when the cursor names it.
    #[cfg(test)]
    pub(crate) fn get(&self, device: &str) -> Option<u64> {
        self.map.get(device).copied()
    }

    /// The first sequence to open `device`'s follow from: last delivered + 1, or 0 (tail) when
    /// the cursor does not name it.
    pub(crate) fn open_seq_for(&self, device: &str) -> u64 {
        self.map.get(device).map_or(0, |seq| seq.saturating_add(1))
    }

    /// Record one delivered (or reset-to) sequence for `device`.
    pub(crate) fn set(&mut self, device: &str, seq: u64) {
        self.map.insert(device.to_owned(), seq);
    }

    /// The entries, in device order.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, u64)> {
        self.map.iter().map(|(device, seq)| (device.as_str(), *seq))
    }

    /// The `id:` value for a frame that just updated `device`: the map including that update.
    ///
    /// The encoded map is capped at [`MAX_CURSOR_BYTES`]; when a large fleet would overflow it,
    /// the least-progressed entries other than `device` are dropped until it fits (the dropped
    /// devices reconnect from their bounded tail, and the page's reread is the recovery
    /// contract). With realistic fleets the whole map fits well under the cap.
    pub(crate) fn id_after(&self, device: &str) -> String {
        let mut map = self.map.clone();
        loop {
            let encoded = encode_map(&map);
            if encoded.len() <= MAX_CURSOR_BYTES {
                return encoded;
            }
            let victim = map
                .iter()
                .filter(|(key, _)| key.as_str() != device)
                .min_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                .map(|(key, _)| key.clone());
            match victim {
                Some(victim) => {
                    map.remove(&victim);
                }
                // Only the just-updated entry remains and it cannot exceed the bound for a valid
                // device id; return it rather than loop.
                None => return encoded,
            }
        }
    }

    /// Parse one `Last-Event-ID` value. `None` or any malformed/oversized value is no cursor.
    pub(crate) fn from_last_event_id(text: Option<&str>) -> FleetCursor {
        let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
            return FleetCursor::new();
        };
        if text.len() > MAX_CURSOR_BYTES {
            return FleetCursor::new();
        }
        if let Some(encoded) = text.strip_prefix(CURSOR_PREFIX) {
            return decode_map(encoded).unwrap_or_default();
        }
        // The console era's per-device id: one device, one seq.
        if let Some(rest) = text.strip_prefix("device:") {
            if let Some((device, seq)) = rest.rsplit_once(':') {
                if valid_device(device) {
                    if let Ok(seq) = seq.parse::<u64>() {
                        if seq > 0 {
                            let mut cursor = FleetCursor::new();
                            cursor.set(device, seq);
                            return cursor;
                        }
                    }
                }
            }
        }
        FleetCursor::new()
    }
}

/// Encode one map as `ev1.<base64url(JSON object)>`.
fn encode_map(map: &BTreeMap<String, u64>) -> String {
    let json = serde_json::to_vec(map).unwrap_or_else(|_| b"{}".to_vec());
    format!(
        "{CURSOR_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    )
}

/// Decode the base64url JSON map; a value outside the closed bounds is no cursor.
fn decode_map(encoded: &str) -> Option<FleetCursor> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let object = value.as_object()?;
    if object.len() > MAX_CURSOR_DEVICES {
        return None;
    }
    let mut cursor = FleetCursor::new();
    for (device, seq) in object {
        if !valid_device(device) {
            return None;
        }
        let seq = seq.as_u64().filter(|seq| *seq > 0)?;
        cursor.set(device, seq);
    }
    Some(cursor)
}

/// Whether one device id fits the cursor's own bound.
fn valid_device(device: &str) -> bool {
    !device.is_empty()
        && device.len() <= MAX_DEVICE_BYTES
        && !device.chars().any(char::is_control)
        && device != "."
        && device != ".."
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    #[test]
    fn a_map_round_trips_through_the_id_value() {
        let mut cursor = FleetCursor::new();
        cursor.set(&device(0xaa), 7);
        cursor.set(&device(0xbb), 12);
        let id = cursor.id_after(&device(0xaa));
        assert!(id.starts_with("ev1."), "{id}");
        assert_eq!(FleetCursor::from_last_event_id(Some(&id)), cursor);
        assert_eq!(cursor.open_seq_for(&device(0xaa)), 8);
        assert_eq!(cursor.open_seq_for(&device(0xbb)), 13);
        assert_eq!(cursor.open_seq_for(&device(0xcc)), 0);
    }

    #[test]
    fn no_or_malformed_cursor_is_no_cursor() {
        for text in [
            None,
            Some(""),
            Some("   "),
            Some("garbage"),
            Some("ev1."),
            Some("ev1.!!!"),
            Some("ev1.e30"), // "{}": an empty map
            Some("device:"),
            Some("device:abc"),
            Some("device:abc:0"),
            Some("device:abc:-1"),
            Some("device:abc:not-a-number"),
            Some("previous-id"),
        ] {
            assert!(
                FleetCursor::from_last_event_id(text).is_empty(),
                "{text:?} is no cursor"
            );
        }
    }

    #[test]
    fn the_console_per_device_id_still_parses() {
        let legacy = format!("device:{}:42", device(0xaa));
        let cursor = FleetCursor::from_last_event_id(Some(&legacy));
        assert_eq!(cursor.get(&device(0xaa)), Some(42));
        assert_eq!(cursor.open_seq_for(&device(0xaa)), 43);
        assert_eq!(cursor.entries().count(), 1);
    }

    #[test]
    fn a_cursor_with_a_bad_entry_is_no_cursor_not_a_partial_map() {
        let json = format!("{{\"{}\": 3, \"bad\": \"three\"}}", device(0xaa));
        let id = format!(
            "ev1.{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
        );
        assert!(FleetCursor::from_last_event_id(Some(&id)).is_empty());
    }

    #[test]
    fn an_oversized_or_over_cap_cursor_is_no_cursor() {
        let huge = format!("ev1.{}", "A".repeat(MAX_CURSOR_BYTES));
        assert!(FleetCursor::from_last_event_id(Some(&huge)).is_empty());

        let mut object = serde_json::Map::new();
        for index in 0..=MAX_CURSOR_DEVICES {
            object.insert(device(index as u8), serde_json::json!(1));
        }
        let id = format!(
            "ev1.{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&object).expect("json"))
        );
        assert!(FleetCursor::from_last_event_id(Some(&id)).is_empty());
    }

    #[test]
    fn a_large_fleet_id_fits_the_bound_by_dropping_the_least_progressed_entries() {
        let mut cursor = FleetCursor::new();
        // 64 devices with 64-hex ids overflow the 4096-byte id; encoding must still fit.
        for index in 0..64u8 {
            cursor.set(&device(index), u64::from(index) + 1);
        }
        let newest = device(63);
        let id = cursor.id_after(&newest);
        assert!(id.len() <= MAX_CURSOR_BYTES, "id {} bytes", id.len());
        let parsed = FleetCursor::from_last_event_id(Some(&id));
        assert_eq!(
            parsed.get(&newest),
            Some(64),
            "the just-updated device is always kept"
        );
        assert!(
            parsed.entries().count() < 64,
            "overflow entries were dropped"
        );
    }
}
