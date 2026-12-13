//! The device's serve start path.
//!
//! [`startup`] owns the boot sequence that turns a parsed configuration into a serving
//! process: the state document and files root are established before anything is served.

mod startup;

pub(crate) use startup::{ensure_state, run};
