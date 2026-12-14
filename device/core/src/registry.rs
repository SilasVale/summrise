//! The capability registry (design §4.5): a tool exists because a capability declares it.
//!
//! The MCP tool list, the panel's buttons, the console's rendering and the `destructive` question
//! `authorize` asks are all readings of this one table. A tool that is not here is not a tool this
//! device offers, and every caller treats `None` as a denial rather than a default.

use serde_json::Value;

mod txn;

pub use txn::*;

mod tools;

pub use tools::*;

mod session;

pub use session::*;

#[cfg(test)]
mod tests;
