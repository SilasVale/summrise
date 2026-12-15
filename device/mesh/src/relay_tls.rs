//! TLS through the relay splice: the floor carries ciphertext, not payload.
//!
//! [`crate::relay`] pairs two TCP clients by session id and forwards opaque,
//! length-prefixed bodies. That is enough to carry a byte stream, not enough
//! to keep the relay from reading it: the relay still owns the socket the
//! frames cross. This module puts a TLS session **inside** the splice, so the
//! relay forwards records it cannot decrypt, and the frames travel exactly as
//! they do over a QUIC stream ([`crate::frame`]).
//!
//! **The roles are computed, not observed.** The relay says nothing about
//! which peer arrived first, and arrival order is not a fact both sides can
//! agree on. [`RelayTlsSession::for_peer`] derives the role from the two
//! public keys instead: the **lower** key is the TLS **server** and presents
//! the self-signed certificate [`crate::cert`] builds; the higher key is the
//! **client** and pins the server. Both peers have both keys (the rendezvous
//! publishes the peer's key in hex), so they compute the same answer and a
//! mismatched pair is not reachable through that constructor. A missing pin
//! is [`RelayTlsError::MissingPin`], never an accept-any verifier, and a wrong
//! pin fails the handshake — the comparison happens in the rustls verifier,
//! on the certificate rustls actually received, exactly as in
//! [`crate::endpoint`].
//!
//! **The hello is bound to this session.** Both ends derive a 32-byte value
//! from the TLS exporter (the label and context live in
//! [`crate::hello`]) and sign it as part of the hello, so a hello relayed from
//! another connection cannot authenticate here even with a correct challenge.
//!
//! **The client's identity.** TLS proves the server the client dialed; it
//! does not prove the client. So after the handshake the server sends the same
//! fresh [`Challenge`] `endpoint` sends as its first frame, and the client
//! answers with the signed [`Hello`] `endpoint` uses. With `for_peer` the
//! hello names the client by its public key in hex — the same peer id the
//! rendezvous uses — and the server resolves that id through a
//! [`PinResolver`], checks the challenge echo in constant time, and verifies
//! the signature before any other frame. A hello that does not verify closes
//! the connection with [`RelayTlsError::Hello`]; no frame is delivered. The
//! challenge is fresh per connection, so a recorded hello cannot be replayed.
//!
//! **The relay is unchanged.** It still pairs by session id and still forwards
//! length-prefixed bodies without parsing them. It never learns either peer
//! key. Because a relayed body is a length-prefixed chunk rather than a raw
//! byte, this module adapts that chunk pipe into the byte stream rustls reads
//! and writes: each TLS record becomes one body, and the relay sees only the
//! four-byte length and the ciphertext.

#[cfg(test)]
use rustls::pki_types::ServerName;
#[cfg(test)]
use tokio_rustls::TlsConnector;

#[cfg(test)]
use crate::endpoint;
#[cfg(test)]
use crate::frame::FrameError;
#[cfg(test)]
use crate::hello::{
    Challenge, Hello, HelloError, PublicKey, BINDING_BYTES, BINDING_CONTEXT, BINDING_LABEL,
};
#[cfg(test)]
use crate::keys::Identity;

mod bridge;
mod error;
mod session;

use bridge::relay_duplex;
pub use error::RelayTlsError;
#[cfg(test)]
use session::AsyncStream;
pub use session::{RelayRecvHalf, RelaySendHalf, RelayTlsRole, RelayTlsSession};

#[cfg(test)]
mod tests;
