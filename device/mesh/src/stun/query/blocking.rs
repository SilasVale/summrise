//! The blocking STUN socket driver: asking a reflector on a std socket.
//!
//! Visibility note (a pure move from `stun/query.rs`): [`query_blocking`]
//! is re-exported by the parent module, so `stun::query_blocking` keeps its
//! path. The binding-response helper the driver tests share with the async
//! driver's tests lives here, under `#[cfg(test)]`.

use std::net::SocketAddr;
use std::time::Duration;

#[cfg(test)]
use super::super::codec::{BINDING_SUCCESS, HEADER_BYTES, MAGIC_COOKIE, XOR_MAPPED_ADDRESS};
#[cfg(test)]
use super::super::TransactionId;

use super::super::codec::{binding_request, parse_binding_response};
use super::super::StunError;

/// Ask `server_addr` what this socket's public address looks like from there,
/// blocking the calling thread.
///
/// This is [`super::query`] for the one caller that must ask **before** it hands the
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::stun::codec::HEADER_BYTES;
    use crate::stun::TransactionId;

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
}
