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

#[cfg(test)]
mod empty;
#[cfg(test)]
pub(crate) use empty::*;

mod rows;
pub(crate) use rows::*;

mod style;
pub(crate) use style::*;

#[cfg(test)]
mod hero;
#[cfg(test)]
pub(crate) use hero::*;

#[cfg(test)]
mod activity;
#[cfg(test)]
pub(crate) use activity::*;

#[cfg(test)]
mod live;
#[cfg(test)]
pub(crate) use live::*;

#[cfg(test)]
mod tests;
