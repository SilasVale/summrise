//! Device-side verification of the portable principal credential (C1-3).
//!
//! This is the verifier only: a pure function over an injected context, the compiled-in workspace
//! root key and a replay log. It is not a door and not a second authorization system - C1-4 wires
//! the result into the one `summrise_core::auth::authorize` pass, and the one audit pair at the
//! callee stays the only call record. This module writes no audit row, holds no state beyond the
//! bounded replay log, and raises no epoch: a higher signed epoch is only *reported* to the caller,
//! which applies it with P3-4's pin API.
//!
//! The check order is the design's §5: shape/version, workspace-root signature, holder proof (with
//! the request binding it signs, when the door hands the request over), workspace pin, audience,
//! time, policy, epoch, role/service, proof freshness, replay. Nothing in
//! an assertion is believed before its root signature verifies, and every refusal is a fieldless
//! closed code that names no id, workspace, role, service or signature.
//!
//! C1-4 is the only caller, so the public surface is intentionally unused until that lane lands.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};
use summrise_protocol::{
    canonical_json, Audience, Policy, PrincipalAssertion, PrincipalCredential, Role, ServiceName,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS, PROOF_VERSION,
};

mod admission;
mod binding;
mod hex;
mod replay;
mod verify;

pub(crate) use admission::*;
pub(crate) use binding::*;
pub(crate) use hex::*;
pub(crate) use replay::*;
pub(crate) use verify::*;

#[cfg(test)]
mod tests;
