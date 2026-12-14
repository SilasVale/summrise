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
mod servers;
mod stun;
mod timeouts;
use servers::*;
use timeouts::*;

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
