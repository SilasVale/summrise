#![allow(dead_code)]
//! Task 1 owns the contract before its caller adapters land; unused-here is expected until then.

//! Pure, serializable Activity Contract V1 primitives.
//!
//! This module deliberately has no dependency on the device's policy or runtime modules. Callers
//! adapt their facts into these DTOs and inject display-time formatting; projection itself performs
//! no I/O and reads no host clock.

mod call;
mod profile;
mod select;
mod session;
mod types;
mod workspace;

pub(crate) use call::*;
pub(crate) use profile::*;
pub(crate) use select::*;
pub(crate) use session::*;
pub(crate) use types::*;
pub(crate) use workspace::*;

/// The workspace feed's maximum event window.
pub(crate) const WORKSPACE_EVENTS: usize = 50;

#[cfg(test)]
mod tests;
