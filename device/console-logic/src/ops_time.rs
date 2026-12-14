//! Ops lease wording — the pure decision the takeover sheet shares with the old `opsTime.ts`.
//!
//! Only the lease duration words are decided here; the duration itself is the number the seam
//! hands over.

use wasm_bindgen::prelude::*;

use super::js_number_string;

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
