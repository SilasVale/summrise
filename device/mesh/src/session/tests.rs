use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use summrise_core::mesh::PathState;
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
    now_ms, BrokerEndpoint, BrokerTrust, Candidate, CandidateKind, ConnectRequest, RendezvousError,
};

mod broker_failover;
mod broker_freshness;
mod client_connect;
mod config_builders;
mod endpoint_sets;
mod handshake;
mod peer_helpers;
mod punch;
mod relay_fallback;
mod relay_id;
mod relay_probe;
mod serve;
mod servers;
mod stun;
mod timeouts;
use config_builders::*;
use peer_helpers::*;
use servers::*;
use timeouts::*;
