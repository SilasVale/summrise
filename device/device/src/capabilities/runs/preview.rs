//! The preview a run's history row carries: a capped, credential-scrubbed rendering of one
//! decoded stream.

use super::PREVIEW_CHARS;

/// The credential prefixes a preview must not echo. This is the same list the transcript's command
/// scrubber uses, kept here because the history is written before any reader sees the text.
const PREVIEW_SECRET_PREFIXES: &[&str] = &["srm_", "sk-", "ghp_", "xoxb-", "AKIA", "Bearer "];

/// Replace each token that starts with a credential prefix, up to the next whitespace, with `***`.
fn scrub_preview(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let mut matched = false;
        for prefix in PREVIEW_SECRET_PREFIXES {
            let plen = prefix.chars().count();
            if i + plen <= chars.len() && chars[i..i + plen].iter().copied().eq(prefix.chars()) {
                out.push_str(prefix);
                out.push_str("***");
                i += plen;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                matched = true;
                break;
            }
        }
        if !matched {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// A capped, scrubbed preview of one decoded stream.
///
/// The caller passes the text [`crate::runs_live::text`] decoded: previews never re-decode bytes, so a
/// legacy Windows console stream keeps its Chinese and a UTF-8 stream keeps its text.
pub(super) fn preview_of(text: &str) -> String {
    let capped: String = text.chars().take(PREVIEW_CHARS).collect();
    scrub_preview(&capped)
}
