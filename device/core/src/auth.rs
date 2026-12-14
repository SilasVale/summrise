//! The control contract: one function decides whether a caller may use a tool (design §4.3).
//!
//! The four rules in [`authorize`] are the whole security model. Nothing else in the device checks
//! an origin, a scope or an approval: the panel, the console and MCP render the [`Decision`] this
//! module returns, so `Allow`, `Ask` and `Deny` mean the same thing on every surface.
//!
//! The module is pure on purpose. Time is an input ([`Ctx::now_ms`]) rather than a call to the
//! clock, which is what makes a grant's expiry testable at its exact boundary.

mod pattern;
pub use self::pattern::pattern_matches;

mod authorize;
pub use self::authorize::authorize;

mod decision;
pub use self::decision::{Decision, DenyReason};

mod types;
pub use self::types::{permits, ApprovalState, Ctx, Grant, Subject, ToolCall, Transport};

#[cfg(test)]
mod tests;
