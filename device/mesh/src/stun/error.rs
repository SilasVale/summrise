//! The STUN error vocabulary: why a message or a query could not be used.
//!
//! Visibility note (a pure move from `stun.rs`): [`StunError`] is re-exported
//! by the parent module, so `stun::StunError` and the `lib.rs` re-export keep
//! their paths. The codec and the socket drivers share it as their error
//! vocabulary.

use super::codec::{HEADER_BYTES, MAGIC_COOKIE};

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
