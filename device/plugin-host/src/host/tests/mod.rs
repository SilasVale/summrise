//! The host suite, one file per theme; every fixture lives in [`support`].
//!
//! The parent module keeps its name (`host::tests`), so a test keeps its path prefix and the
//! host-targeted count is unchanged.

mod support;

mod broker;
mod bus;
mod call;
mod lifecycle;
mod registry;
