//! What the two read answers carry: the resume reply and the seq-slice replay slice.

use serde_json::Value;

use super::GapEvent;

/// What a resume answers. `rejected_cursor` stays false here; the handler flips it when the raw
/// header does not parse, so a malformed cursor is never silently treated as "start of time".
#[derive(Debug, Default)]
pub(crate) struct Resume {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) new_cursor: Option<String>,
    pub(crate) more: bool,
    pub(crate) rejected_cursor: bool,
}

/// What a seq-slice replay answers: the retained rows in the slice (oldest first), the gaps that
/// bound or overlap it, whether `limit` cut it, and the last returned row's cursor.
#[derive(Debug, Default)]
pub(crate) struct ReplaySlice {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) more: bool,
    pub(crate) last_cursor: Option<String>,
}
