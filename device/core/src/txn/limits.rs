//! The transaction's bounds: how many may be open, how many ended ones are kept,
//! and how long a purpose or reason may be.
//!
//! Split from `txn.rs` by cluster.

/// The most transactions that may be working at once, device-wide.
///
/// A **chosen** cap, not a derived count: one working session-bound transaction per session and one
/// working device-scope transaction per caller are the rules that bound live work, and this is the
/// backstop behind them — twenty is twice the sixteen sessions the device already allows, so the
/// slot rules refuse first in normal use and only a new class of holder meets this one.
pub const MAX_OPEN_TXNS: usize = 20;

/// The most ended transactions the device retains: the newest are kept, the oldest evicted.
///
/// Enough for a page's window to show a session's recent history without a store; the audit is
/// the durable history, and an evicted receipt is still readable there.
pub const MAX_RETAINED_TXNS: usize = 64;

/// The longest purpose a transaction may carry, in characters.
///
/// The same bound as a goal's sentence: a purpose is one line a human reads beside the work, so it
/// is bounded in `char`s (not bytes, which would shorten a Chinese purpose) and refused rather than
/// truncated — a truncated purpose is a different declaration.
pub const TXN_PURPOSE_MAX_CHARS: usize = 200;

/// The longest abort reason a transaction may carry, in characters.
pub const TXN_REASON_MAX_CHARS: usize = 200;
