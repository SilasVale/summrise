//! STUN (RFC 5389): asking a reflector what an address looks like from there.
//!
//! The mesh needs its public UDP address before it can publish a candidate or
//! punch towards a peer. A STUN binding request is twenty bytes and no
//! attributes; the reflector answers with `XOR-MAPPED-ADDRESS`, the source
//! address it observed. The standard is worth speaking because the tailnet's
//! exit node already runs a reflector on UDP 3478 (`scripts/DERP.md`) — the
//! address-discovery half needs no new server.
//!
//! **The XOR is not optional, and getting it wrong is a classic mistake.**
//! RFC 5389 §15.2: the port is XORed with the high 16 bits of the magic
//! cookie, an IPv4 address with the whole cookie, and an IPv6 address with
//! the cookie **followed by the transaction id**. A parser that forgets the
//! port mask produces a plausible-looking wrong port, and a wrong port is a
//! punch that lands on nothing — which looks exactly like a firewall.
//!
//! **The address is a hypothesis, not a fact.** It is true only for the path
//! to the reflector; a box's egress address can differ by destination and
//! over time. This module reports what the reflector saw; the punch is what
//! tests it.
//!
//! The module is the codec plus two thin socket drivers: [`query`] is the
//! async form, and [`query_blocking`] is the form a caller uses when it must
//! ask **before** handing the socket to another owner (quinn's endpoint).
//! Both send the request on the caller's socket and leave it with the caller.
//! The reflector must be asked on the **same socket** the punch uses, because
//! that is the NAT mapping whose public port the answer names.

mod codec;
mod error;
mod query;

pub use codec::{
    binding_request, binding_request_with, parse_binding_response, transaction_id, TransactionId,
    MAGIC_COOKIE, TRANSACTION_ID_BYTES,
};
pub use error::StunError;
pub use query::{query, query_blocking};
