//! The panel's Files pane: the read-only listing, preview and diff of one workspace file.
//!
//! Split from `http.rs`, then sub-split by pane read: `listing` owns the directory listing and
//! the strict query/path helpers the three reads share, `preview` owns the bounded
//! first-bytes view, and `diff` the before/after view against this boot's baseline store. The
//! handlers are re-exported `pub(super)` for the router assembly in the parent module; the
//! public route paths are unchanged.

mod diff;
mod listing;
mod preview;

pub(super) use diff::panel_files_diff_api;
pub(super) use listing::panel_files_api;
pub(super) use listing::panel_files_decode;
pub(super) use preview::panel_files_preview_api;
