//! The hello wire constants: the public-key form, the challenge and binding lengths, and the
//! TLS exporter label and context the binding is derived with.
//!
//! Split from `hello.rs` (fifth cut). `super::*` brings the parent imports.

use super::*;

/// A peer's Ed25519 public key, in the 32-byte form the pin uses.
pub type PublicKey = [u8; PUBLIC_KEY_BYTES];

/// The length of a server challenge, in bytes.
pub const CHALLENGE_BYTES: usize = 32;

/// The length of the TLS-channel binding a hello is signed over, in bytes.
pub const BINDING_BYTES: usize = 32;

/// The TLS exporter label both ends derive the hello binding with.
///
/// An exporter is a function of the TLS session's secrets: the two ends of ONE connection compute the
/// same bytes, and any other connection — including one a malicious peer controls — computes different
/// ones. That is what makes the binding a proof of the channel rather than another nonce.
pub const BINDING_LABEL: &[u8] = b"summrise mesh hello";

/// The exporter context: the wire version.
///
/// The context is part of the derivation, so a hello from one wire version cannot be replayed onto
/// another even by a peer that can compute the exporter of its own connection.
pub const BINDING_CONTEXT: &[u8] = b"summrise/mesh/3";
