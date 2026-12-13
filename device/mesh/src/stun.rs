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

use std::net::SocketAddr;
use std::time::Duration;

use codec::HEADER_BYTES;

mod codec;

pub use codec::{
    binding_request, binding_request_with, parse_binding_response, transaction_id, TransactionId,
    MAGIC_COOKIE, TRANSACTION_ID_BYTES,
};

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

/// Ask `server_addr` what this socket's public address looks like from there.
///
/// The socket is the caller's and must be the one the punch will use: the
/// answer names the NAT mapping that socket's traffic created. The request
/// carries a fresh transaction id; an answer with a different id is not an
/// answer and is ignored, so a stale or injected datagram can neither become
/// "our public address" nor end the wait early. The deadline is the only
/// clock: if no matching answer arrives before it, the result is
/// [`StunError::Timeout`].
///
/// A malformed answer *from the reflector* is a typed error, not a retry: it
/// says the reflector is not speaking this protocol.
pub async fn query(
    socket: &tokio::net::UdpSocket,
    server_addr: SocketAddr,
    timeout: Duration,
) -> Result<SocketAddr, StunError> {
    let (transaction_id, request) = binding_request();
    socket
        .send_to(&request, server_addr)
        .await
        .map_err(|error| StunError::Io(error.kind()))?;

    let deadline = tokio::time::Instant::now() + timeout;
    let mut buffer = [0u8; 1500];
    loop {
        let (len, from) =
            match tokio::time::timeout_at(deadline, socket.recv_from(&mut buffer)).await {
                Err(_) => return Err(StunError::Timeout),
                Ok(Err(error)) => return Err(StunError::Io(error.kind())),
                Ok(Ok(answer)) => answer,
            };
        // Only the reflector's own datagrams count. Anything else on this
        // socket is not an answer to this question.
        if from != server_addr {
            continue;
        }
        match parse_binding_response(&buffer[..len], &transaction_id) {
            Ok(address) => return Ok(address),
            Err(StunError::WrongTransactionId) => continue,
            Err(error) => return Err(error),
        }
    }
}

/// Ask `server_addr` what this socket's public address looks like from there,
/// blocking the calling thread.
///
/// This is [`query`] for the one caller that must ask **before** it hands the
/// socket to someone else: `MeshSession::join` binds the UDP socket, asks the
/// reflector on that same socket, and then gives it to quinn. The NAT mapping
/// the exchange creates belongs to this socket's 5-tuple, so a reflection
/// asked anywhere else would name a port QUIC does not own.
///
/// The deadline is the only clock: the socket's read timeout is set to what is
/// left of it before every receive, and a silent reflector ends in
/// [`StunError::Timeout`]. The socket must be in blocking mode; it is the
/// caller's, and the caller hands it on unchanged.
pub fn query_blocking(
    socket: &std::net::UdpSocket,
    server_addr: SocketAddr,
    timeout: Duration,
) -> Result<SocketAddr, StunError> {
    let (transaction_id, request) = binding_request();
    socket
        .send_to(&request, server_addr)
        .map_err(|error| StunError::Io(error.kind()))?;

    let deadline = std::time::Instant::now() + timeout;
    let mut buffer = [0u8; 1500];
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(StunError::Timeout);
        }
        socket
            .set_read_timeout(Some(remaining))
            .map_err(|error| StunError::Io(error.kind()))?;
        let (len, from) = match socket.recv_from(&mut buffer) {
            Ok(answer) => answer,
            // A read timeout is reported as `WouldBlock` on Unix and
            // `TimedOut` on Windows; both mean this deadline passed.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(StunError::Timeout)
            }
            Err(error) => return Err(StunError::Io(error.kind())),
        };
        // Only the reflector's own datagrams count. Anything else on this
        // socket is not an answer to this question.
        if from != server_addr {
            continue;
        }
        match parse_binding_response(&buffer[..len], &transaction_id) {
            Ok(address) => return Ok(address),
            Err(StunError::WrongTransactionId) => continue,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::net::UdpSocket;

    use super::codec::{BINDING_SUCCESS, XOR_MAPPED_ADDRESS};
    use super::*;

    /// Build a binding success response for `mapped`, as a reflector would.
    fn binding_response_for(transaction_id: &TransactionId, mapped: SocketAddr) -> Vec<u8> {
        let (family, address, port) = match mapped {
            SocketAddr::V4(address) => (0x01u8, address.ip().octets().to_vec(), address.port()),
            SocketAddr::V6(address) => (0x02u8, address.ip().octets().to_vec(), address.port()),
        };
        let mut value = vec![0u8, family];
        value.extend_from_slice(&(port ^ (MAGIC_COOKIE >> 16) as u16).to_be_bytes());
        let mut mask = MAGIC_COOKIE.to_be_bytes().to_vec();
        if family == 0x02 {
            // The IPv6 mask is the cookie followed by the transaction id.
            mask.extend_from_slice(transaction_id);
        }
        for (byte, mask) in address.iter().zip(mask.iter()) {
            value.push(byte ^ mask);
        }

        let mut response = Vec::with_capacity(HEADER_BYTES + 4 + value.len());
        response.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
        response.extend_from_slice(&((4 + value.len()) as u16).to_be_bytes());
        response.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        response.extend_from_slice(transaction_id);
        response.extend_from_slice(&XOR_MAPPED_ADDRESS.to_be_bytes());
        response.extend_from_slice(&(value.len() as u16).to_be_bytes());
        response.extend_from_slice(&value);
        response
    }

    #[tokio::test]
    async fn the_query_returns_the_address_the_reflector_reports() {
        let reflector = UdpSocket::bind("127.0.0.1:0").await.expect("a reflector");
        let server = reflector.local_addr().expect("its port");
        let expected: SocketAddr = "192.0.2.9:54321".parse().expect("an address");
        let responder = tokio::spawn(async move {
            let mut buffer = [0u8; 1500];
            let (len, peer) = reflector.recv_from(&mut buffer).await.expect("a request");
            assert_eq!(len, HEADER_BYTES);
            let transaction_id: TransactionId = buffer[8..20].try_into().expect("an id");
            let response = binding_response_for(&transaction_id, expected);
            reflector
                .send_to(&response, peer)
                .await
                .expect("a response");
        });

        let socket = UdpSocket::bind("127.0.0.1:0").await.expect("a socket");
        let answer = tokio::time::timeout(
            Duration::from_secs(2),
            query(&socket, server, Duration::from_secs(1)),
        )
        .await
        .expect("the query must not hang")
        .expect("the address the reflector reported");

        assert_eq!(answer, expected);
        responder.await.expect("the responder task");
    }

    #[test]
    fn a_blocking_query_returns_the_address_the_reflector_reports() {
        let reflector = std::net::UdpSocket::bind("127.0.0.1:0").expect("a reflector");
        let server = reflector.local_addr().expect("its port");
        let expected: SocketAddr = "192.0.2.9:54321".parse().expect("an address");
        let responder = std::thread::spawn(move || {
            let mut buffer = [0u8; 1500];
            let (len, peer) = reflector.recv_from(&mut buffer).expect("a request");
            assert_eq!(len, HEADER_BYTES);
            let transaction_id: TransactionId = buffer[8..20].try_into().expect("an id");
            let response = binding_response_for(&transaction_id, expected);
            reflector.send_to(&response, peer).expect("a response");
        });

        let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
        let answer =
            query_blocking(&socket, server, Duration::from_secs(1)).expect("the reported address");

        assert_eq!(answer, expected);
        responder.join().expect("the responder thread");
    }

    #[test]
    fn a_blocking_query_times_out_on_a_silent_reflector() {
        let reflector = std::net::UdpSocket::bind("127.0.0.1:0").expect("a reflector");
        let server = reflector.local_addr().expect("its port");
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");

        let started = std::time::Instant::now();
        let result = query_blocking(&socket, server, Duration::from_millis(100));

        assert_eq!(result, Err(StunError::Timeout));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the blocking query must enforce its own timeout, took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_response_with_a_wrong_transaction_id_times_out() {
        let reflector = UdpSocket::bind("127.0.0.1:0").await.expect("a reflector");
        let server = reflector.local_addr().expect("its port");
        let responder = tokio::spawn(async move {
            let mut buffer = [0u8; 1500];
            let (_, peer) = reflector.recv_from(&mut buffer).await.expect("a request");
            let mut wrong: TransactionId = buffer[8..20].try_into().expect("an id");
            wrong[0] ^= 0xff;
            let response =
                binding_response_for(&wrong, "192.0.2.9:54321".parse().expect("an address"));
            reflector
                .send_to(&response, peer)
                .await
                .expect("a response");
        });

        let socket = UdpSocket::bind("127.0.0.1:0").await.expect("a socket");
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            query(&socket, server, Duration::from_millis(100)),
        )
        .await
        .expect("the query must enforce its own timeout");

        assert_eq!(result, Err(StunError::Timeout));
        responder.await.expect("the responder task");
    }
}
