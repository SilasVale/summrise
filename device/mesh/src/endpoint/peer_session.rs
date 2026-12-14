//! The authenticated peer session and the server-side hello check that
//! produces it.
//!
//! [`PeerSession`] is the session both sides already have once the hello
//! verifies: the connection, the resolved peer key, the client's hello and
//! the session stream. [`authenticate_connection`] runs the server side of
//! that check - fresh challenge, first-frame hello, pin resolution and
//! signature verification against the TLS-exporter binding from
//! [`connection_binding`] - before any other frame is read.
//!
//! Visibility note (a pure move from `endpoint.rs`): the `PeerSession`
//! fields and `authenticate_connection` are `pub(super)` here so the
//! `MeshEndpoint` constructors and accept methods in the parent module can
//! build a session and call the check. `connection_binding` stays
//! `pub(crate)`, as it was. Everything else keeps its original visibility.

use crate::frame;
use crate::hello::{
    Challenge, Hello, HelloError, PinResolver, PublicKey, BINDING_BYTES, BINDING_CONTEXT,
    BINDING_LABEL,
};

use super::{EndpointError, HELLO_REFUSED};

/// Close a connection that failed the hello check, with a reason the peer can
/// see, and return the typed refusal.
fn refuse_hello(connection: &quinn::Connection, error: HelloError) -> EndpointError {
    connection.close(HELLO_REFUSED.into(), b"mesh hello refused");
    EndpointError::Hello(error)
}

/// The challenge/hello exchange on one accepted connection.
pub(super) async fn authenticate_connection(
    connection: quinn::Connection,
    resolver: &dyn PinResolver,
) -> Result<PeerSession, EndpointError> {
    // The server opens the bidirectional stream and speaks first on it.
    // The challenge is the whole replay defence: it is fresh for this
    // connection and signed by the answer below.
    let (mut send, mut recv) = connection
        .open_bi()
        .await
        .map_err(|error| EndpointError::Stream(error.to_string()))?;
    // BEFORE THE CHALLENGE: the binding is derived from a finished handshake, and the hello that
    // answers this challenge will be checked against it.
    let binding = connection_binding(&connection)?;
    let challenge = Challenge::generate();
    frame::write(&mut send, &challenge.to_frame()?).await?;

    // The first frame from the client is the application-layer
    // authentication. A non-hello, an unknown peer, a wrong echo, or a bad
    // signature closes the connection before anything else is read.
    let first = frame::read(&mut recv).await?;
    let hello = match Hello::from_frame(&first) {
        Ok(hello) => hello,
        Err(error) => return Err(refuse_hello(&connection, error)),
    };
    let Some(peer) = resolver.resolve(&hello.peer_id_hex) else {
        return Err(refuse_hello(
            &connection,
            HelloError::UnknownPeer(hello.peer_id_hex.clone()),
        ));
    };
    if let Err(error) = hello.verify(&peer, &challenge, &binding) {
        return Err(refuse_hello(&connection, error));
    }

    Ok(PeerSession {
        connection,
        peer,
        hello,
        send,
        recv,
    })
}

/// An authenticated peer session: the connection, the resolved peer key, the
/// client's hello, and the bidirectional stream both sides already have.
#[derive(Debug)]
pub struct PeerSession {
    pub(super) connection: quinn::Connection,
    pub(super) peer: PublicKey,
    pub(super) hello: Hello,
    pub(super) send: quinn::SendStream,
    pub(super) recv: quinn::RecvStream,
}

impl PeerSession {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// The hello that authenticated this session.
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// The underlying QUIC connection.
    pub fn connection(&self) -> &quinn::Connection {
        &self.connection
    }

    /// The send half of the session stream.
    pub fn send(&mut self) -> &mut quinn::SendStream {
        &mut self.send
    }

    /// The receive half of the session stream.
    pub fn recv(&mut self) -> &mut quinn::RecvStream {
        &mut self.recv
    }

    /// Consume the session into its parts, keeping the connection alive.
    pub fn into_parts(
        self,
    ) -> (
        quinn::Connection,
        PublicKey,
        Hello,
        quinn::SendStream,
        quinn::RecvStream,
    ) {
        (self.connection, self.peer, self.hello, self.send, self.recv)
    }
}

/// Derive the hello binding from a QUIC connection's TLS session.
///
/// Both ends call this with the same label and context and get the same 32 bytes; any other connection
/// (the malicious peer's own, for instance) gets different ones. The handshake is complete by the time
/// this is called, which is what the exporter requires.
pub(crate) fn connection_binding(
    connection: &quinn::Connection,
) -> Result<[u8; BINDING_BYTES], EndpointError> {
    let mut binding = [0u8; BINDING_BYTES];
    connection
        .export_keying_material(&mut binding, BINDING_LABEL, BINDING_CONTEXT)
        .map_err(|error| EndpointError::Exporter(format!("{error:?}")))?;
    Ok(binding)
}
