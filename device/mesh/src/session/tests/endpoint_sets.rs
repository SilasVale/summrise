use super::super::brokers::BrokerSet;
use super::*;

// ---- C2-1: endpoint sets ----------------------------------------------------------------

/// A legacy config names one broker and at most one relay; the set is that
/// list of one, and the display helpers agree.
#[test]
fn a_legacy_single_broker_is_the_one_element_set() {
    let single = config("http://127.0.0.1:8080", None, DIRECT_TIMEOUT_MS);
    assert_eq!(single.brokers.len(), 1);
    assert_eq!(single.primary_broker().authority(), "127.0.0.1:8080");
    assert_eq!(single.primary_relay(), None);

    let relay: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let with_relay = config("http://127.0.0.1:8080", Some(relay), DIRECT_TIMEOUT_MS);
    assert_eq!(with_relay.primary_relay(), Some(relay));
}

#[test]
fn an_empty_broker_set_is_refused_at_startup() {
    let config = MeshConfig {
        brokers: Vec::new(),
        relays: Vec::new(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };
    let error = config.validate().expect_err("a mesh needs a broker");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn a_duplicate_broker_in_the_session_set_is_refused() {
    let endpoint = BrokerEndpoint::parse("http://127.0.0.1:8080").expect("a loopback endpoint");
    let config = MeshConfig {
        brokers: vec![endpoint.clone(), endpoint],
        relays: Vec::new(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };
    let error = config
        .validate()
        .expect_err("the same broker twice is a mistake");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn the_debug_shape_carries_no_seed() {
    let pin = "ab".repeat(32);
    let endpoint = BrokerEndpoint::parse(&format!("https://127.0.0.1:8443#pin={pin}"))
        .expect("a pinned endpoint");
    let debug = format!("{endpoint:?}");
    assert!(
        debug.contains("pin"),
        "the pin is config, and it is shown: {debug}"
    );
    assert!(
        !debug.to_ascii_lowercase().contains("seed")
            && !debug.to_ascii_lowercase().contains("private"),
        "a debug shape never carries key material: {debug}"
    );
}

/// A pin that travels in the broker URL fragment must survive the session's URL rebuild.
///
/// `BrokerSet::origin` is what every registration/lookup/poll/relay request parses again; dropping
/// the fragment there made a real HTTPS broker fail its very first join with "https without a
/// pin", even though startup had accepted the same URL.
#[test]
fn a_url_pinned_broker_keeps_its_pin_when_the_session_renders_the_request_url() {
    let pin = "ab".repeat(32);
    let endpoint = BrokerEndpoint::parse(&format!("https://127.0.0.1:8443#pin={pin}"))
        .expect("a pinned endpoint");
    let rendered = endpoint.url();
    assert!(rendered.ends_with(&format!("#pin={pin}")), "{rendered}");
    let reparsed = BrokerEndpoint::parse_trusted(&rendered, &BrokerTrust::default())
        .expect("the rendered endpoint is valid under an empty trust");
    assert_eq!(reparsed.pin, endpoint.pin);
    let brokers = BrokerSet::new(vec![endpoint]);
    assert_eq!(brokers.origin(0), rendered);
}
