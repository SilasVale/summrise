//! Tools-read state decision — the pure decision of `toolsRead.ts`, split out of `lib.rs`.
//!
//! The three states from the tool count and the read flags the seam already holds; a zero
//! must never be drawn from a read that has not answered.

use wasm_bindgen::prelude::*;

// ── Tools-read state decision (the pure decision of toolsRead.ts) ────────────────────────────
//
// A list in hand is `ready` even while a refresh is in flight; an empty list is `reading`
// until the read answers, `failed` when it did not, and `ready` when it answered with no
// tools — that last zero is the machine's own truth, not a placeholder. The seam hands over
// the count and the two flags it already holds; a zero must never be drawn from a read that
// has not answered.

/// The tools read's three states from its count and flags.
#[wasm_bindgen]
pub fn tools_read_state_json(tool_count: u32, loading: bool, error_is_null: bool) -> String {
    if tool_count > 0 {
        "ready".to_string()
    } else if loading {
        "reading".to_string()
    } else if error_is_null {
        "ready".to_string()
    } else {
        "failed".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_read_state_never_draws_a_zero_from_an_unanswered_read() {
        // A list in hand is ready even while a refresh is in flight.
        assert_eq!(tools_read_state_json(2, true, true), "ready");
        assert_eq!(tools_read_state_json(2, false, false), "ready");
        // Empty and still loading: reading. Empty with an error: failed.
        assert_eq!(tools_read_state_json(0, true, true), "reading");
        assert_eq!(tools_read_state_json(0, false, false), "failed");
        // Empty and answered with no tools: ready — that zero is the catalogue's own truth.
        assert_eq!(tools_read_state_json(0, false, true), "ready");
    }
}
