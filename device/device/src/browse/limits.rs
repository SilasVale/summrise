//! The broker's application-level ceilings. The OS-level memory ceiling lives in `winsys.rs`
//! (Job Object on Windows, cgroup v2 with an rlimit wrapper on Unix); everything here is the
//! broker's own accounting, which the OS cannot enforce for it.

use std::collections::VecDeque;
use std::time::Duration;

/// Maximum simultaneous browser contexts. The oldest is evicted (LRU), not refused.
pub const MAX_CONTEXTS: usize = 4;
/// Maximum pages inside one browser context. The third page is refused with HTTP 409.
pub const MAX_PAGES_PER_CONTEXT: usize = 2;
/// Maximum snapshot/text body before `truncated` is set.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum base64 screenshot body. The MCP request body cap is 8 MiB and JSON adds an envelope,
/// so an 8 MiB base64 image could never be delivered; stay below it with room to spare.
pub const MAX_SCREENSHOT_BYTES: usize = 7 * 1024 * 1024;
/// One total JSON response budget, including every other field alongside a screenshot.
pub const MAX_WIRE_BYTES: usize = 7 * 1024 * 1024 + 512 * 1024;
/// The OS memory ceiling: 1 GiB for the whole browser process tree.
pub const MEMORY_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;
/// Idle exit delay, counted from the last released reference.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Hard process lifetime, counted from broker start.
pub const HARD_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// Default per-tool deadline.
pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
/// The longest a tool call may ask for; anything larger is clamped, not honoured.
pub const MAX_TIMEOUT_MS: u64 = 60_000;
/// DevToolsActivePort / `/json/version` readiness bound.
pub const CHROME_READY_MS: u64 = 2_000;
/// Chrome is restarted once after an unexpected exit; the second crash is terminal.
pub const CRASH_RETRIES: u8 = 1;

/// Whether one more context fits before LRU eviction is needed.
pub fn context_fits(existing: usize) -> bool {
    existing < MAX_CONTEXTS
}

/// Whether one more page fits in a context.
pub fn page_fits(existing: usize) -> bool {
    existing < MAX_PAGES_PER_CONTEXT
}

/// Clamp a caller-supplied `timeout_ms` into `[1, MAX_TIMEOUT_MS]`, defaulting to 15 s.
pub fn request_timeout(requested: Option<u64>) -> Duration {
    Duration::from_millis(
        requested
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(1, MAX_TIMEOUT_MS),
    )
}

/// Truncate a string on a UTF-8 character boundary. Returns the body and whether it was cut.
pub fn truncate_str(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

/// Cap a base64 body, flagging the cut so no caller mistakes a prefix for a whole image.
pub fn cap_base64(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    // Base64 is ASCII; cutting on a 4-character boundary keeps the prefix a whole quantum.
    let end = (max_bytes / 4) * 4;
    (input[..end].to_owned(), true)
}

/// Evict the oldest entry when a bounded LRU queue is full. Returns the evicted entry, if any.
pub fn push_lru<T>(queue: &mut VecDeque<T>, item: T, max: usize) -> Option<T> {
    let evicted = if queue.len() >= max {
        queue.pop_front()
    } else {
        None
    };
    queue.push_back(item);
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_context_and_page_limits_are_inclusive_of_the_ceiling() {
        assert!(context_fits(3));
        assert!(!context_fits(4));
        assert!(page_fits(1));
        assert!(!page_fits(2));
    }

    #[test]
    fn browse_lru_evicts_the_oldest_entry_only_when_full() {
        let mut queue = VecDeque::from(["a", "b", "c"]);
        assert_eq!(push_lru(&mut queue, "d", 4), None);
        assert_eq!(
            queue.iter().copied().collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
        assert_eq!(push_lru(&mut queue, "e", 4), Some("a"));
        assert_eq!(
            queue.iter().copied().collect::<Vec<_>>(),
            ["b", "c", "d", "e"]
        );
    }

    #[test]
    fn browse_response_truncation_cuts_on_a_char_boundary_and_flags_it() {
        let (body, cut) = truncate_str("abcdef", 4);
        assert_eq!(body, "abcd");
        assert!(cut);
        let (body, cut) = truncate_str("aé中", 4);
        assert_eq!(body, "aé");
        assert!(cut);
        let (body, cut) = truncate_str("short", 1024);
        assert_eq!(body, "short");
        assert!(!cut);
    }

    #[test]
    fn browse_base64_cap_flags_the_cut_and_stays_below_the_mcp_body_cap() {
        let full = "QUJD".repeat(4);
        assert_eq!(cap_base64(&full, 16), (full.clone(), false));
        let (cut, flagged) = cap_base64(&full, 10);
        assert_eq!(cut, "QUJDQUJD");
        assert!(flagged);

        // The 7 MiB screenshot cap is a byte ceiling enforced on the base64 body
        // (broker.rs:856,1040): exactly at the cap passes uncut, one byte over is
        // truncated. The old assertion here added a 1 MiB envelope, producing
        // `8 MiB < 8 MiB`, which is false. The real wire headroom is 512 KiB.
        let at_cap = "A".repeat(MAX_SCREENSHOT_BYTES);
        assert_eq!(
            cap_base64(&at_cap, MAX_SCREENSHOT_BYTES),
            (at_cap.clone(), false)
        );
        let over_cap = "A".repeat(MAX_SCREENSHOT_BYTES + 1);
        let (_, cut) = cap_base64(&over_cap, MAX_SCREENSHOT_BYTES);
        assert!(cut);
        // The whole response (screenshot plus every other field) is budgeted by
        // MAX_WIRE_BYTES, which is what must fit under the 8 MiB MCP body cap.
        // These are relationships between constants, so check them at compile time.
        const { assert!(MAX_SCREENSHOT_BYTES < MAX_WIRE_BYTES) };
        const { assert!(MAX_WIRE_BYTES < 8 * 1024 * 1024) };
    }

    #[test]
    fn browse_request_timeout_defaults_and_clamps() {
        assert_eq!(request_timeout(None), Duration::from_millis(15_000));
        assert_eq!(
            request_timeout(Some(9_000_000)),
            Duration::from_millis(60_000)
        );
        assert_eq!(request_timeout(Some(0)), Duration::from_millis(1));
    }
}
