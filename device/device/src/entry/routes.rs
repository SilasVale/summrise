//! The entry door's route matrix and demultiplexer.
//!
//! One table owns every method+path pair the public door can answer, and each row carries a closed
//! disposition: [`RouteClass::Local`] is served by the entry itself, [`RouteClass::Control`] and
//! [`RouteClass::Target`] are relayed in later slices (a closed 501 until then), [`RouteClass::Enroll`]
//! is the pre-assertion bootstrap row. S5 P4 retired the only refused row (`devices.channel`) with
//! the console channel stack, so the `Refused` class and the `Never` slice are gone: a retired path
//! is simply not a row, and the door answers its closed unknown-route 404.
//!
//! The matrix is the whole surface: a path that is not a row is a 404, never a fall-through to a
//! device-local handler. The strict path rule in [`validate_path`] runs before matching, so the
//! entry's classifier and the eventual upstream parser cannot disagree about what a path means.

mod classify;
mod matrix;

#[cfg(test)]
mod tests;

pub(crate) use classify::*;
pub(crate) use matrix::*;
