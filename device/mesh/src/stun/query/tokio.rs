//! The async STUN socket driver: asking a reflector on a tokio socket.
//!
//! Visibility note (a pure move from `stun/query.rs`): [`query`] is
//! re-exported by the parent module, so `stun::query` keeps its path. Its
//! tests build reflector answers with the shared helper in
//! `blocking.rs`.

use std::net::SocketAddr;
use std::time::Duration;

use super::super::codec::{binding_request, parse_binding_response};
use super::super::StunError;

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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::net::UdpSocket;

    use super::*;
    use crate::stun::codec::HEADER_BYTES;
    use crate::stun::query::blocking::binding_response_for;
    use crate::stun::TransactionId;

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
