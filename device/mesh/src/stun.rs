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

use codec::HEADER_BYTES;

mod codec;
mod query;

pub use codec::{
    binding_request, binding_request_with, parse_binding_response, transaction_id, TransactionId,
    MAGIC_COOKIE, TRANSACTION_ID_BYTES,
};
pub use query::{query, query_blocking};

/// Why a response could not be used.
///
/// Every variant is a refusal to guess: a wrong transaction id, a wrong
/// cookie, a bad length, or a response that is not a binding success is an
/// error, never an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StunError {
    /// The message is shorter than the 20-byte header.
    TooShort {
        /// How many bytes arrived.
        len: usize,
    },
    /// The magic cookie is not the STUN cookie.
    WrongCookie {
        /// The cookie the message carried.
        found: u32,
    },
    /// The message length field does not describe this datagram.
    BadLength {
        /// The length the header declared.
        declared: usize,
        /// The body bytes actually present.
        actual: usize,
    },
    /// The message is a STUN success response, but not to this request.
    WrongTransactionId,
    /// The class is not "success response".
    NotSuccess {
        /// The message type, for the error message.
        message_type: u16,
        /// The decoded class.
        class: u8,
    },
    /// A success response, but not for the binding method.
    WrongMethod {
        /// The message type, for the error message.
        message_type: u16,
    },
    /// An attribute's length runs past the end of the message.
    MalformedAttribute {
        /// Where the attribute header starts in the message.
        offset: usize,
    },
    /// `XOR-MAPPED-ADDRESS` is shorter than its family requires, or claims a
    /// length the family does not use.
    MalformedMappedAddress {
        /// The address family byte.
        family: u8,
        /// The attribute value's length.
        len: usize,
    },
    /// The address family is neither IPv4 nor IPv6.
    UnsupportedFamily {
        /// The family byte the reflector sent.
        family: u8,
    },
    /// No `XOR-MAPPED-ADDRESS` attribute was present.
    NoMappedAddress,
    /// The deadline passed before the reflector answered with our transaction
    /// id. A reflector that only sent another transaction's answer, or none
    /// at all, lands here.
    Timeout,
    /// Sending the request or receiving the answer failed at the socket.
    Io(std::io::ErrorKind),
}

impl std::fmt::Display for StunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort { len } => {
                write!(f, "a STUN message is at least {HEADER_BYTES} bytes; this one is {len}")
            }
            Self::WrongCookie { found } => write!(
                f,
                "the STUN magic cookie is {MAGIC_COOKIE:#010x}; this message carries {found:#010x}"
            ),
            Self::BadLength { declared, actual } => write!(
                f,
                "the STUN header declares a {declared}-byte body; {actual} bytes follow it"
            ),
            Self::WrongTransactionId => {
                f.write_str("the STUN response belongs to a different transaction")
            }
            Self::NotSuccess {
                message_type,
                class,
            } => write!(
                f,
                "the STUN message type {message_type:#06x} has class {class}, not a success response"
            ),
            Self::WrongMethod { message_type } => write!(
                f,
                "the STUN message type {message_type:#06x} is not a binding response"
            ),
            Self::MalformedAttribute { offset } => write!(
                f,
                "the STUN attribute at byte {offset} runs past the end of the message"
            ),
            Self::MalformedMappedAddress { family, len } => write!(
                f,
                "the XOR-MAPPED-ADDRESS family {family:#04x} has a {len}-byte value"
            ),
            Self::UnsupportedFamily { family } => {
                write!(f, "the XOR-MAPPED-ADDRESS family {family:#04x} is not IPv4 or IPv6")
            }
            Self::NoMappedAddress => {
                f.write_str("the STUN response has no XOR-MAPPED-ADDRESS attribute")
            }
            Self::Timeout => f.write_str("the STUN query timed out without a matching answer"),
            Self::Io(kind) => write!(f, "the STUN socket failed: {kind:?}"),
        }
    }
}

impl std::error::Error for StunError {}
