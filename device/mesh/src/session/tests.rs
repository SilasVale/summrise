use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::brokers::{poll_requests, should_log_failure, NoteDedupe, NOTE_DEDUPE_CAP};
use super::connect::{candidate_slice_ms, Lookup};
use super::relay::{choose_relay, relay_session_id, relay_set_enabled_from};
use super::*;
use crate::broker::Broker;
use crate::frame::{self, Frame, Kind};
use crate::hello::{Challenge, Hello};
use crate::relay::{RelayError, RelayServer};
use crate::rendezvous::{
    now_ms, BrokerEndpoint, BrokerTrust, Candidate, CandidateKind, RendezvousError,
};

mod broker_failover;
mod broker_freshness;
mod endpoint_sets;
mod handshake;
mod punch;
mod relay_fallback;
mod relay_id;
mod relay_probe;
mod serve;
mod stun;

const PATIENCE: Duration = Duration::from_secs(10);
const DIRECT_TIMEOUT_MS: u64 = 2_000;
/// Long enough for a direct attempt to fail, short enough to keep the
/// fallback test fast.
const FALLBACK_TIMEOUT_MS: u64 = 300;
/// The handshake deadline a served session uses in these tests. It is the
/// production-shaped value, not a tiny test one, because the point of the
/// stalled-connection test is that the real peer gets through well inside
/// the window a device would actually use.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().expect("a loopback address")
}

/// Start a real broker on an ephemeral loopback port.
async fn start_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        axum::serve(listener, Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    format!("http://{address}")
}

/// A broker that answers `POST /register` (so a session can join) and
/// never answers anything else. It holds the connection open, so a lookup
/// times out at its transport bound instead of being refused.
async fn start_stalling_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while request.len() < header_end + content_length {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                }
                if request.starts_with(b"POST /register ") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await;
                } else {
                    // Never answer. Holding the stream open is what makes
                    // the client's own bound the only way out.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
    });
    format!("http://{address}")
}

/// Start a real relay on an ephemeral loopback port.
async fn start_relay() -> SocketAddr {
    let server = RelayServer::bind(loopback(), Duration::from_secs(5))
        .await
        .expect("a relay");
    let address = server.local_addr();
    tokio::spawn(async move { server.run().await });
    address
}

fn config(broker: &str, relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    MeshConfig {
        brokers: vec![BrokerEndpoint::parse(broker).expect("a broker endpoint")],
        relays: relay.into_iter().collect(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    }
}

/// The same config with an explicit relay set, in preference order.
fn config_with_relays(broker: &str, relays: Vec<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    MeshConfig {
        relays,
        ..config(broker, None, punch_timeout_ms)
    }
}

/// An address that refuses connections: bound once, then closed.
async fn start_dead_relay() -> SocketAddr {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    drop(listener);
    address
}

/// Two identities with the direct roles decided: the higher key dials, the
/// lower key accepts.
fn dialer_and_listener() -> (Identity, Identity) {
    loop {
        let first = Identity::generate();
        let second = Identity::generate();
        if first.public_bytes() > second.public_bytes() {
            return (first, second);
        }
    }
}

fn frame(kind: Kind, id: u64) -> Frame {
    Frame {
        kind,
        id,
        payload: json!({"echo": "mesh", "binary": [0, 1, 2, 255]}),
    }
}

/// A peer whose key is higher than the listener's, so it is the QUIC dialer
/// in a `serve` + `connect` pair.
fn dialer_for(listener: &PublicKey) -> Identity {
    loop {
        let identity = Identity::generate();
        if identity.public_bytes() > *listener {
            return identity;
        }
    }
}

/// Serve every frame back as a response until the peer disconnects.
async fn echo_frames(mut channel: Channel) {
    while let Ok(frame) = channel.recv_frame().await {
        let response = Frame {
            kind: Kind::Res,
            id: frame.id,
            payload: frame.payload,
        };
        if channel.send_frame(&response).await.is_err() {
            return;
        }
    }
}

/// Run `serve` in its own task. The session is shared because `serve`
/// borrows it while the test drives `connect` on the other session.
fn spawn_serve<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move { session.serve(HANDSHAKE_TIMEOUT, handler).await })
}

/// The cap-taking twin of [`spawn_serve`]: a test that needs a small session cap.
fn spawn_serve_with_cap<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
    cap: usize,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move {
        session
            .serve_with_cap(HANDSHAKE_TIMEOUT, handler, cap)
            .await
    })
}

/// Send one request over `channel` and check the echoed response.
async fn echo_once(channel: &mut Channel, id: u64) {
    let request = frame(Kind::Req, id);
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out");
    let response = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the echo timed out")
        .expect("the echo arrives");
    assert_eq!(response.kind, Kind::Res);
    assert_eq!(response.id, id);
    assert_eq!(response.payload, request.payload);
}
