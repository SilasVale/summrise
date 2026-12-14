use super::*;

pub(super) fn config(broker: &str, relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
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
pub(super) fn config_with_relays(
    broker: &str,
    relays: Vec<SocketAddr>,
    punch_timeout_ms: u64,
) -> MeshConfig {
    MeshConfig {
        relays,
        ..config(broker, None, punch_timeout_ms)
    }
}
