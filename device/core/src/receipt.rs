//! Pure receipt facts and the canonical byte sequence both languages sign.
//!
//! No I/O, no clock and no platform call live here: a receipt is a set of values plus one
//! deterministic byte encoding of them. The device runtime supplies the key, the durable row and
//! the digest; this module only decides what those facts assert and how they become bytes.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Write};

mod facts;

pub use facts::*;

mod envelope;

pub use envelope::*;

mod signing;

pub use signing::*;

#[cfg(test)]
mod tests;
