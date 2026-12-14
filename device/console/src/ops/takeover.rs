//! `POST /ops/takeover` — an operator's auditable ownership claim on the live viewport.
//!
//! The receipt is read back from the audit file after the line is written. No request field is
//! echoed as "applied": a device ownership switch is a fact only the device can report.

#[cfg(test)]
use super::{OpsMode, Viewer};
#[cfg(test)]
use axum::response::Response;

mod denial;
mod endpoint;
mod params;

pub(crate) use endpoint::{answer, handle};
pub(crate) use params::{parse_body, TakeoverParams};

#[cfg(test)]
mod tests;
