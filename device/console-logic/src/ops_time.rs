//! Ops clock decisions — the pure decisions of `opsTime.ts`, split out of `lib.rs`.
//!
//! The zone label, the padded clock spelling and the lease duration words are decided here;
//! the local components and the zone offset themselves are platform readings the seam hands over.

use wasm_bindgen::prelude::*;

use super::js_number_string;

// ── Ops clock decisions (the pure decisions of opsTime.ts) ───────────────────────────────────
//
// The one O1 clock. A time is never printed bare: it always names its zone, `UTC` when the
// machine runs in UTC and `local` otherwise. The local readings themselves — the hour/minute/
// second components and the zone offset, DST edges included — are platform facts only the
// page's `Date` can give, so the seam hands them over and this code decides the label and
// spells the padded `HH:MM:SS` exactly as the old string concatenation did.

/// The zone a `getTimezoneOffset()` reading names: exactly 0 only when local time IS UTC.
fn ops_zone_label(offset_minutes: f64) -> &'static str {
    if offset_minutes == 0.0 {
        "UTC"
    } else {
        "local"
    }
}

/// One clock component, zero-padded to two characters the way `padStart(2, "0")` spelled the
/// JS number (an invalid Date's NaN components stay "NaN").
fn ops_pad2(value: f64) -> String {
    let spelled = js_number_string(value);
    if spelled.chars().count() < 2 {
        format!("0{spelled}")
    } else {
        spelled
    }
}

/// Which zone an offset reading names.
#[wasm_bindgen]
pub fn ops_zone_json(offset_minutes: f64) -> String {
    ops_zone_label(offset_minutes).to_string()
}

/// The local clock reading with its zone named, from the components and offset the seam read.
#[wasm_bindgen]
pub fn ops_clock_json(hours: f64, minutes: f64, seconds: f64, offset_minutes: f64) -> String {
    format!(
        "{}:{}:{} {}",
        ops_pad2(hours),
        ops_pad2(minutes),
        ops_pad2(seconds),
        ops_zone_label(offset_minutes)
    )
}

/// A lease is a duration, not a timestamp: whole seconds read as `30 s`, anything else as
/// milliseconds, with JS number spelling on both sides.
#[wasm_bindgen]
pub fn ops_lease_text_json(ms: f64) -> String {
    if ms > 0.0 && ms % 1000.0 == 0.0 {
        format!("{} s", js_number_string(ms / 1000.0))
    } else {
        format!("{} ms", js_number_string(ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_zone_names_utc_only_at_a_zero_offset() {
        assert_eq!(ops_zone_json(0.0), "UTC");
        assert_eq!(ops_zone_json(-0.0), "UTC");
        assert_eq!(ops_zone_json(60.0), "local");
        assert_eq!(ops_zone_json(-345.0), "local");
        assert_eq!(ops_zone_json(f64::NAN), "local");
    }

    #[test]
    fn ops_clock_pads_components_and_always_names_the_zone() {
        assert_eq!(ops_clock_json(0.0, 59.0, 19.0, 0.0), "00:59:19 UTC");
        assert_eq!(ops_clock_json(5.0, 4.0, 9.0, -60.0), "05:04:09 local");
        assert_eq!(ops_clock_json(23.0, 59.0, 59.0, 330.0), "23:59:59 local");
        // An invalid Date hands NaN components and a NaN offset, spelled as JS spelled them.
        assert_eq!(
            ops_clock_json(f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            "NaN:NaN:NaN local"
        );
    }

    #[test]
    fn ops_lease_text_reads_whole_seconds_as_seconds() {
        assert_eq!(ops_lease_text_json(30_000.0), "30 s");
        assert_eq!(ops_lease_text_json(1_000.0), "1 s");
        assert_eq!(ops_lease_text_json(1_000_000.0), "1000 s");
        // Zero, negatives and non-multiples stay milliseconds, JS-spelled.
        assert_eq!(ops_lease_text_json(0.0), "0 ms");
        assert_eq!(ops_lease_text_json(-0.0), "0 ms");
        assert_eq!(ops_lease_text_json(-5_000.0), "-5000 ms");
        assert_eq!(ops_lease_text_json(1_500.0), "1500 ms");
        assert_eq!(ops_lease_text_json(1_500.5), "1500.5 ms");
        assert_eq!(ops_lease_text_json(f64::NAN), "NaN ms");
        assert_eq!(ops_lease_text_json(f64::INFINITY), "Infinity ms");
    }
}
