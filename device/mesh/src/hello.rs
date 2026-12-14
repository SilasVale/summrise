//! The server challenge and the signed hello that answers it.
//!
//! TLS proves **the peer the dialer reached** — the dialer pins the server's
//! certificate. It does not prove **the peer that dialed the server**: the
//! server listens for many devices and must not decide their identity from a
//! certificate it was never told to trust. So the **server speaks first** on
//! every connection: it sends a fresh [`Challenge`] drawn from the OS CSPRNG.
//! The dialer answers with a [`Hello`] that names its `peer_id_hex`, echoes the
//! challenge byte for byte, carries the TLS session's [`BINDING_BYTES`]-byte
//! exporter value, and signs
//! `hello\n{peer_id_hex}\n{challenge_hex}\n{binding_hex}` (lowercase hex) with
//! its identity key. The server checks the echo and the binding, then resolves
//! the peer id to a pin and verifies the signature, **before any other frame**.
//!
//! **The challenge stops a recording; the binding stops a REFLECTION.** A
//! recorded hello echoes a challenge no other connection issued, so it cannot
//! be replayed. But a malicious peer that is itself the dialer's server can
//! relay a third peer's live challenge to the dialer and forward the resulting
//! hello to that peer — the echo is perfect and the signature is real, and the
//! third peer would believe it is talking to the dialer. The signature alone
//! never named the channel it was made on. The binding does: it is derived from
//! the TLS session's secrets with an exporter, identical on the two ends of one
//! connection and unrelated on any other, so a hello made on the attacker's
//! connection does not verify on the third peer's.
//!
//! **The binding is checked before the signature**, in constant time, so a
//! lifted hello is refused even though its signature is valid.
//!
//! The peer id is an arbitrary name the control plane uses; the pin it
//! resolves to is the identity. Binding the two, and the connection's
//! challenge, in the signature means a peer cannot claim another peer's id
//! without the other peer's key and cannot answer a challenge it did not
//! receive.

use std::collections::HashMap;

use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::frame::{Frame, Kind};
use crate::keys::{
    hex_decode, hex_encode, verify as verify_signature, Identity, KeyError, PUBLIC_KEY_BYTES,
    SIGNATURE_BYTES,
};

mod error;

pub use error::*;

mod hello;

pub use hello::*;

mod challenge;

pub use challenge::*;

mod resolver;

pub use resolver::*;

mod keys;

pub use keys::*;

#[cfg(test)]
mod tests;
