use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;

use super::*;
use crate::cert;
use crate::frame::{self, Frame, Kind};
use crate::hello::BINDING_BYTES;
use crate::keys::PUBLIC_KEY_BYTES;
use rustls::pki_types::CertificateDer;

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().expect("a loopback address")
}

fn test_timeout() -> Duration {
    Duration::from_secs(5)
}

fn resolver(entries: &[(&str, PublicKey)]) -> HashMap<String, PublicKey> {
    entries
        .iter()
        .map(|(peer_id, key)| ((*peer_id).to_string(), *key))
        .collect()
}

/// Open a transport connection and read the server's challenge **without
/// answering it**. The stream is where a hello would go, so a test can
/// send any bytes it likes.
async fn raw_client(
    client: &MeshEndpoint,
    address: SocketAddr,
    server_key: PublicKey,
) -> (
    quinn::Connection,
    quinn::SendStream,
    quinn::RecvStream,
    Challenge,
    [u8; BINDING_BYTES],
) {
    let connection = timeout(test_timeout(), client.connect(address, Some(server_key)))
        .await
        .expect("the handshake timed out")
        .expect("the right pin connects");
    let binding = connection_binding(&connection).expect("the live connection exports a binding");
    let (send, mut recv) = connection
        .accept_bi()
        .await
        .expect("the server opens the session stream");
    let first = timeout(test_timeout(), frame::read(&mut recv))
        .await
        .expect("the challenge timed out")
        .expect("the challenge arrives");
    let challenge = Challenge::from_frame(&first).expect("the server's first frame is a challenge");
    (connection, send, recv, challenge, binding)
}

#[test]
fn the_pin_accepts_the_right_certificate_and_rejects_a_wrong_one() {
    let identity = Identity::generate();
    let certificate = cert::self_signed(&identity).expect("a certificate");
    let other = Identity::generate();

    assert!(peer_key_matches(&certificate, &identity.public_bytes()));
    assert!(!peer_key_matches(&certificate, &other.public_bytes()));
}

#[test]
fn the_pin_is_checked_on_the_spki_not_the_whole_certificate() {
    let identity = Identity::generate();
    let certificate = cert::self_signed(&identity).expect("a certificate");
    // Tamper with the outer signatureValue: the DER structure is intact
    // and the subject public key is untouched, so only a verifier that
    // compares the SPKI still accepts it.
    let mut tampered = certificate.as_ref().to_vec();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    let tampered = CertificateDer::from(tampered);
    assert_ne!(
        certificate.as_ref(),
        tampered.as_ref(),
        "the two certificates differ in bytes"
    );
    assert!(
        peer_key_matches(&tampered, &identity.public_bytes()),
        "the pin names the subject public key, not the certificate's bytes"
    );
    assert!(
        !peer_key_matches(&certificate, &Identity::generate().public_bytes()),
        "another key is still refused"
    );
}

#[test]
fn a_certificate_that_is_not_ed25519_is_rejected() {
    let garbage = CertificateDer::from(vec![0u8; 48]);
    assert!(!peer_key_matches(&garbage, &[0u8; PUBLIC_KEY_BYTES]));
}

#[test]
fn a_missing_pin_is_never_an_accept_all_verifier() {
    assert_eq!(
        PinnedServerVerifier::new(None).unwrap_err(),
        EndpointError::MissingPin
    );
    assert_eq!(client_config(None).unwrap_err(), EndpointError::MissingPin);
}

#[test]
fn the_alpn_names_the_current_wire_version() {
    assert_eq!(
        ALPN,
        format!("summrise/mesh/{PROTOCOL_VERSION}").as_bytes(),
        "the ALPN must name the version the hello speaks"
    );
}

#[tokio::test]
async fn a_prebound_socket_is_the_endpoint_s_socket() {
    let identity = Identity::generate();
    let socket = std::net::UdpSocket::bind(loopback()).expect("a prebound socket");
    let address = socket.local_addr().expect("its address");

    let endpoint =
        MeshEndpoint::server_with_socket(identity, socket).expect("an endpoint on that socket");

    assert_eq!(
        endpoint.local_addr().expect("the endpoint's address"),
        address,
        "the endpoint must own the very socket it was handed, not bind another"
    );
}

#[tokio::test]
async fn a_known_peer_with_a_valid_hello_is_accepted_and_can_exchange_a_frame() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let client_key = client_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_key)]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client = MeshEndpoint::client(client_identity, loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");
    let server_task = tokio::spawn(async move { server.accept_authenticated(&resolver).await });

    let mut client_session = timeout(
        test_timeout(),
        client.connect_authenticated(address, Some(server_key), "client-1"),
    )
    .await
    .expect("the pinned handshake timed out")
    .expect("the right pin connects");
    let mut server_session = timeout(test_timeout(), server_task)
        .await
        .expect("the server timed out")
        .expect("the server did not panic")
        .expect("a known peer with a valid hello is accepted");

    assert_eq!(server_session.peer(), client_key);
    assert_eq!(server_session.hello().peer_id_hex, "client-1");
    assert_eq!(
        server_session.hello().challenge,
        client_session.hello().challenge,
        "the hello must echo the challenge this connection issued"
    );

    let ping = Frame {
        kind: Kind::Ping,
        id: 42,
        payload: json!({"nonce": 7}),
    };
    frame::write(client_session.send(), &ping)
        .await
        .expect("write the ping");
    let received = frame::read(server_session.recv())
        .await
        .expect("the server reads the ping");
    assert_eq!(received, ping);

    let response = Frame {
        kind: Kind::Res,
        id: received.id,
        payload: received.payload.clone(),
    };
    frame::write(server_session.send(), &response)
        .await
        .expect("write the response");
    let echoed = frame::read(client_session.recv())
        .await
        .expect("the client reads the response");

    assert_eq!(echoed.kind, Kind::Res);
    assert_eq!(echoed.id, 42);
    assert_eq!(echoed.payload, ping.payload, "the response echoes the ping");
}

#[tokio::test]
async fn an_unknown_peer_is_refused() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client = MeshEndpoint::client(Identity::generate(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");
    let server_task = tokio::spawn(async move { server.accept_authenticated(&resolver).await });

    let (_connection, mut send, _recv, challenge, binding) =
        raw_client(&client, address, server_key).await;
    let hello = Hello::sign(&Identity::generate(), "stranger", &challenge, &binding);
    frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
        .await
        .expect("write the hello");

    let error = timeout(test_timeout(), server_task)
        .await
        .expect("the server timed out")
        .expect("the server did not panic")
        .expect_err("an unknown peer must be refused");
    assert_eq!(
        error,
        EndpointError::Hello(HelloError::UnknownPeer("stranger".to_string()))
    );
}

#[tokio::test]
async fn a_hello_signed_by_another_key_is_refused() {
    let server_identity = Identity::generate();
    let allowed = Identity::generate();
    let attacker = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", allowed.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client = MeshEndpoint::client(Identity::generate(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");
    let server_task = tokio::spawn(async move { server.accept_authenticated(&resolver).await });

    let (_connection, mut send, _recv, challenge, binding) =
        raw_client(&client, address, server_key).await;
    let hello = Hello::sign(&attacker, "client-1", &challenge, &binding);
    frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
        .await
        .expect("write the hello");

    let error = timeout(test_timeout(), server_task)
        .await
        .expect("the server timed out")
        .expect("the server did not panic")
        .expect_err("a hello signed by the wrong key must be refused");
    assert_eq!(error, EndpointError::Hello(HelloError::BadSignature));
}

#[tokio::test]
async fn a_hello_that_is_not_the_first_frame_is_refused() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client =
        MeshEndpoint::client(client_identity.clone(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");
    let server_task = tokio::spawn(async move { server.accept_authenticated(&resolver).await });

    let (_connection, mut send, _recv, challenge, binding) =
        raw_client(&client, address, server_key).await;
    let first = Frame {
        kind: Kind::Ping,
        id: 1,
        payload: json!({}),
    };
    frame::write(&mut send, &first)
        .await
        .expect("write a non-hello first frame");
    // The server must refuse on the first frame; a hello that follows it
    // must not be read. The write may race the close, which is fine.
    let hello = Hello::sign(&client_identity, "client-1", &challenge, &binding);
    let _ = frame::write(&mut send, &hello.to_frame().expect("a hello frame")).await;

    let error = timeout(test_timeout(), server_task)
        .await
        .expect("the server timed out")
        .expect("the server did not panic")
        .expect_err("a hello that is not first must be refused");
    assert_eq!(error, EndpointError::Hello(HelloError::NotFirstFrame));
}

#[tokio::test]
async fn a_hello_with_a_wrong_challenge_is_refused() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client =
        MeshEndpoint::client(client_identity.clone(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");

    // A hello validly signed for a challenge this connection never
    // issued: the echo check is what must refuse it.
    let wrong = Challenge::generate();
    let (_client_result, server_result) = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, _challenge, binding) =
                    raw_client(&client, address, server_key).await;
                let hello = Hello::sign(&client_identity, "client-1", &wrong, &binding);
                frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
                    .await
                    .expect("write the hello");
                // Hold the connection open until the server has refused;
                // dropping it first would close the connection and turn
                // the typed refusal into a stream error.
                connection
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("the handshake timed out");

    assert_eq!(
        server_result.expect_err("a hello for another challenge must be refused"),
        EndpointError::Hello(HelloError::ChallengeMismatch)
    );
}

#[tokio::test]
async fn a_hello_with_a_missing_challenge_field_is_refused() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client =
        MeshEndpoint::client(client_identity.clone(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");

    let (_client_result, server_result) = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, challenge, binding) =
                    raw_client(&client, address, server_key).await;
                let hello = Hello::sign(&client_identity, "client-1", &challenge, &binding);
                let mut value = serde_json::to_value(&hello).expect("a hello is serializable");
                value
                    .as_object_mut()
                    .expect("a hello is an object")
                    .remove("challenge");
                let frame = Frame {
                    kind: Kind::Hello,
                    id: 0,
                    payload: value,
                };
                frame::write(&mut send, &frame)
                    .await
                    .expect("write the malformed hello");
                // Hold the connection open until the server has refused.
                connection
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("the handshake timed out");

    assert!(
        matches!(
            server_result.expect_err("a hello with no challenge field must be refused"),
            EndpointError::Hello(HelloError::Malformed(_))
        ),
        "the missing field is a malformed hello"
    );
}

#[tokio::test]
async fn a_replayed_hello_is_refused_on_a_new_connection() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client =
        MeshEndpoint::client(client_identity.clone(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");

    // Connection A: a real handshake, with the exact hello bytes recorded.
    let (client_a, server_a) = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, challenge, binding) =
                    raw_client(&client, address, server_key).await;
                let hello = Hello::sign(&client_identity, "client-1", &challenge, &binding);
                let encoded = frame::encode(&hello.to_frame().expect("a hello frame"))
                    .expect("the hello's wire bytes");
                frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
                    .await
                    .expect("write the hello");
                (connection, challenge, encoded)
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("A's handshake timed out");
    let (_connection_a, challenge_a, replayed) = client_a;
    let server_a = server_a.expect("A's valid hello is accepted");
    assert_eq!(server_a.hello().challenge, challenge_a.bytes);

    // Connection B: a fresh challenge, then A's bytes verbatim.
    let (client_b, server_b) = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, challenge, _binding) =
                    raw_client(&client, address, server_key).await;
                let _ = send.write_all(&replayed).await;
                let _ = send.flush().await;
                (connection, challenge)
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("B's handshake timed out");
    let (_connection_b, challenge_b) = client_b;

    assert_ne!(
        challenge_a.bytes, challenge_b.bytes,
        "every connection must get its own challenge"
    );
    assert_eq!(
        server_b.expect_err("a recorded hello must not authenticate a new connection"),
        EndpointError::Hello(HelloError::ChallengeMismatch),
        "the replayed hello answers the old challenge, not this one"
    );
    let closed = timeout(test_timeout(), _connection_b.closed()).await;
    assert!(
        closed.is_ok(),
        "the server must close a connection whose hello it refused"
    );
}

/// **THE REFLECTION ATTACK AT THE TRANSPORT LEVEL.** A malicious peer that is the dialer's TLS server
/// relays a third peer's live challenge to the dialer and forwards the dialer's hello there. The
/// challenge echo is perfect and the signature is real; the hello is bound to the OTHER connection.
#[tokio::test]
async fn a_hello_bound_to_another_connection_is_refused() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_identity.public_bytes())]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client =
        MeshEndpoint::client(client_identity.clone(), loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");

    // Connection A: a complete, valid handshake. Its binding is the value an attacker would try to
    // reuse on connection B, where the challenge is right but the channel is not.
    let client_a = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, challenge, binding) =
                    raw_client(&client, address, server_key).await;
                let hello = Hello::sign(&client_identity, "client-1", &challenge, &binding);
                frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
                    .await
                    .expect("write the hello");
                (connection, binding)
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("A's handshake timed out");
    let ((_connection_a, binding_a), server_a) = client_a;
    assert!(
        server_a.is_ok(),
        "connection A's valid hello must be accepted before B tests the binding"
    );

    let (connection_b, server_b) = timeout(test_timeout(), async {
        tokio::join!(
            async {
                let (connection, mut send, _recv, challenge, _binding) =
                    raw_client(&client, address, server_key).await;
                // The right challenge for THIS connection, the wrong channel's binding.
                let hello = Hello::sign(&client_identity, "client-1", &challenge, &binding_a);
                frame::write(&mut send, &hello.to_frame().expect("a hello frame"))
                    .await
                    .expect("write the hello");
                connection
            },
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("B's handshake timed out");

    let _ = connection_b;
    assert_eq!(
        server_b.expect_err("a hello bound to another connection must be refused"),
        EndpointError::Hello(HelloError::BindingMismatch),
        "the signature is valid and the challenge is right; the channel binding is not"
    );
}

#[tokio::test]
async fn two_connections_from_one_peer_get_independent_challenges() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server_key = server_identity.public_bytes();
    let client_key = client_identity.public_bytes();
    let resolver = resolver(&[("client-1", client_key)]);

    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client = MeshEndpoint::client(client_identity, loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");

    let (client_one, client_two, server_one, server_two) = timeout(test_timeout(), async {
        tokio::join!(
            client.connect_authenticated(address, Some(server_key), "client-1"),
            client.connect_authenticated(address, Some(server_key), "client-1"),
            server.accept_authenticated(&resolver),
            server.accept_authenticated(&resolver),
        )
    })
    .await
    .expect("the concurrent handshakes timed out");

    let mut client_one = client_one.expect("the first client connection is accepted");
    let mut client_two = client_two.expect("the second client connection is accepted");
    let mut server_one = server_one.expect("the first server session is authenticated");
    let mut server_two = server_two.expect("the second server session is authenticated");

    assert_eq!(server_one.peer(), client_key);
    assert_eq!(server_two.peer(), client_key);
    assert_eq!(server_one.hello().peer_id_hex, "client-1");
    assert_eq!(server_two.hello().peer_id_hex, "client-1");

    let server_challenges = [server_one.hello().challenge, server_two.hello().challenge];
    let client_challenges = [client_one.hello().challenge, client_two.hello().challenge];
    assert_ne!(
        server_challenges[0], server_challenges[1],
        "two connections must not share one challenge"
    );
    assert!(
        server_challenges
            .iter()
            .all(|challenge| client_challenges.contains(challenge)),
        "each connection's hello must echo that connection's challenge"
    );

    // Both streams are live and independent: whatever the pairing, each
    // server session receives one of the two pings.
    let first = Frame {
        kind: Kind::Ping,
        id: 1,
        payload: json!({}),
    };
    let second = Frame {
        kind: Kind::Ping,
        id: 2,
        payload: json!({}),
    };
    frame::write(client_one.send(), &first)
        .await
        .expect("write the first ping");
    frame::write(client_two.send(), &second)
        .await
        .expect("write the second ping");
    let mut ids = [
        frame::read(server_one.recv())
            .await
            .expect("the first server session reads a ping")
            .id,
        frame::read(server_two.recv())
            .await
            .expect("the second server session reads a ping")
            .id,
    ];
    ids.sort_unstable();
    assert_eq!(ids, [1, 2], "both authenticated streams must carry frames");
}

#[tokio::test]
async fn the_wrong_pin_fails_the_handshake() {
    let server_identity = Identity::generate();
    let client_identity = Identity::generate();
    let server = MeshEndpoint::server(server_identity, loopback()).expect("a server endpoint");
    let client = MeshEndpoint::client(client_identity, loopback()).expect("a client endpoint");
    let address = server.local_addr().expect("a bound port");
    let wrong = Identity::generate().public_bytes();
    let server_task = tokio::spawn(async move { server.accept().await });

    let error = timeout(test_timeout(), client.connect(address, Some(wrong)))
        .await
        .expect("the wrong-pin handshake timed out instead of failing")
        .expect_err("a wrong pin must not connect");

    assert!(
        matches!(error, EndpointError::Handshake(_)),
        "the failure must be a handshake refusal, got {error:?}"
    );
    let _ = timeout(test_timeout(), server_task).await;
}

#[tokio::test]
async fn a_missing_pin_is_a_typed_error_before_any_handshake() {
    let client = MeshEndpoint::client(Identity::generate(), loopback()).expect("a client endpoint");
    // A port nothing listens on: a missing pin must be caught before the
    // socket is even asked to connect.
    let error = client
        .connect("127.0.0.1:1".parse().expect("an address"), None)
        .await
        .expect_err("no pin must be refused");
    assert_eq!(error, EndpointError::MissingPin);
}
