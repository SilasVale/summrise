//! The bound-address candidates a join publishes.
//!
//! A wildcard bind cannot be dialled, so the join asks the kernel which local
//! address it would use towards the STUN reflector and publishes that with the
//! QUIC socket's own port; a reflector that is silent costs a direct path, not
//! the session. The rules live here so the parent keeps the session's shape.

use std::net::SocketAddr;

use crate::rendezvous::{self, Candidate, CandidateKind};

/// Append the local address the kernel would use to reach `server`, carrying
/// the QUIC socket's own port.
///
/// This is the fallback for a wildcard bind whose reflector did not answer:
/// the bound address is `0.0.0.0` and cannot be dialled, but the route to the
/// reflector still names the interface a peer on the same network can use. A
/// failure to discover one is one line, and the relay remains the floor.
pub(super) fn push_local_fallback(
    candidates: &mut Vec<Candidate>,
    bound: SocketAddr,
    server: SocketAddr,
) {
    match local_candidate(bound, server) {
        Some(local) => candidates.push(Candidate::new(
            CandidateKind::Udp,
            local.to_string(),
            rendezvous::now_ms(),
        )),
        None => eprintln!(
            "summrise-mesh: could not discover a local address towards the STUN server {server}; \
             publishing no candidates (the relay is the floor)"
        ),
    }
}

/// The local address a route to `server` would use, with `bound`'s port.
///
/// The QUIC socket itself is not connected: connecting it would make quinn's
/// destination-addressed sends fail on some platforms. A throwaway UDP socket
/// on the same address family performs the route lookup; its source IP is
/// combined with the bound port of the socket quinn will own.
pub(super) fn local_candidate(bound: SocketAddr, server: SocketAddr) -> Option<SocketAddr> {
    // A route lookup across families says nothing about the socket's family.
    if bound.is_ipv4() != server.is_ipv4() {
        return None;
    }
    let wildcard: SocketAddr = if server.is_ipv4() {
        "0.0.0.0:0".parse().expect("a static wildcard address")
    } else {
        "[::]:0".parse().expect("a static wildcard address")
    };
    let probe = std::net::UdpSocket::bind(wildcard).ok()?;
    probe.connect(server).ok()?;
    let local = probe.local_addr().ok()?;
    if local.ip().is_unspecified() {
        return None;
    }
    Some(SocketAddr::new(local.ip(), bound.port()))
}
