//! The device-local AI workspace projection: Session selection, bounded events and honest counts.

// The in-parent test module names the contract module directly, so the import is
// test-only in practice; it stays unconditional because the source-scan gate reads
// the renderer only up to the test module.
#[allow(unused_imports)]
use crate::activity_contract;
// The in-parent test module renders through the panel module, so the import is
// test-only in practice; it stays unconditional for the same reason as above.
#[allow(unused_imports)]
use crate::panel;

mod projection;
pub(crate) use projection::*;

mod empty;
pub(crate) use empty::*;

mod rows;
pub(crate) use rows::*;

mod style;
pub(crate) use style::*;

mod hero;
pub(crate) use hero::*;

mod activity;
pub(crate) use activity::*;

mod timeline;
pub(crate) use timeline::*;

mod live;
pub(crate) use live::*;

#[cfg(test)]
mod tests;
