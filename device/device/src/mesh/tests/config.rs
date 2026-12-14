//! The mesh config and startup validation tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

#[test]
fn no_broker_flag_is_no_mesh_link() {
    let (_dir, config) = device_config("mesh-absent", None, None);
    assert!(
        MeshLink::from_config(&config)
            .expect("an absent mesh is not an error")
            .is_none(),
        "absent flags mean nothing changes"
    );
}

/// **THE 1 MiB FRAME CAP HOLDS ON THE DEVICE PATH.** A request whose payload encodes past
/// [`summrise_mesh::frame::MAX_FRAME_BYTES`] is refused at the caller with the typed oversize
/// error, before any byte reaches the callee: the callee writes no audit row and the channel
/// stays usable for the next legal call.
#[tokio::test]
async fn one_mesh_frame_over_one_mib_is_refused_before_allocation() {
    let mut pair = pair("mesh-oversize").await;
    let target = pair.target.peer_id();
    let before = audit_lines(&pair.target.config);

    let oversized = json!({
        "id": 7,
        "mcp": state_call(1),
        "grant": grant_for(&target, &["state.get"], now_ms() + 60_000),
        "pad": "x".repeat(summrise_mesh::frame::MAX_FRAME_BYTES),
    });
    let request = Frame {
        kind: Kind::Req,
        id: 7,
        payload: oversized,
    };
    let error = pair
        .channel
        .send_frame(&request)
        .await
        .expect_err("a frame over the cap cannot be written");
    match error {
        SessionError::Frame(summrise_mesh::FrameError::Oversize { max, .. }) => {
            assert_eq!(max, summrise_mesh::frame::MAX_FRAME_BYTES);
        }
        other => panic!("expected the typed oversize refusal, got {other}"),
    }

    assert_eq!(
        audit_lines(&pair.target.config),
        before,
        "a frame the caller could not write never reaches the callee"
    );

    let grant = grant_for(&target, &["state.get"], now_ms() + 60_000);
    let answer = pair.ask(state_call(2), Some(grant)).await;
    assert!(
        answer.get("result").is_some(),
        "the refusal is per frame, not per channel: {answer}"
    );
}

#[test]
fn the_broker_url_must_be_the_plain_http_origin_the_rendezvous_speaks() {
    for broker in [
        "",
        "127.0.0.1:8080",
        "https://broker.example.test",
        "ftp://broker.example.test",
        "http://",
        "http://broker.example.test/path",
    ] {
        let (_dir, config) = device_config("mesh-bad-broker", Some(broker), None);
        let error = MeshLink::from_config(&config)
            .expect_err("a URL the rendezvous cannot use is refused at startup");
        assert!(
            matches!(error, MeshError::BadBroker { .. }),
            "{broker:?} must be a typed refusal: {error}"
        );
    }

    let (_dir, config) = device_config("mesh-good-broker", Some("http://127.0.0.1:8080"), None);
    let link = MeshLink::from_config(&config)
        .expect("a loopback origin is the broker's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.brokers[0].origin.to_string().trim_end_matches('/'),
        "http://127.0.0.1:8080",
        "the origin is what the rendezvous client dials; `Uri` spells its empty path as /"
    );
}

#[test]
fn a_bad_pin_is_a_startup_refusal_named_by_its_flag() {
    let (_dir, mut config) = device_config("mesh-bad-pin", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin = Some("not-a-pin".to_owned());
    let error = MeshLink::from_config(&config).expect_err("a bad pin is refused at startup");
    assert!(matches!(error, MeshError::BadPin(_)), "{error}");
    assert!(
        error.to_string().contains(MESH_BROKER_PIN_FLAG),
        "the refusal names the flag: {error}"
    );
}

#[test]
fn a_pin_next_without_a_primary_pin_is_refused() {
    let (_dir, mut config) = device_config("mesh-pin-next", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin_next = Some(Identity::generate().public_hex());
    let error = MeshLink::from_config(&config).expect_err("a rotation pin needs a current pin");
    assert!(matches!(error, MeshError::BadPin(_)), "{error}");
    assert!(
        error.to_string().contains(MESH_BROKER_PIN_NEXT_FLAG),
        "the refusal names the flag: {error}"
    );
}

#[test]
fn a_pin_with_a_plaintext_broker_is_refused() {
    let (_dir, mut config) = device_config("mesh-pin-http", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin = Some(Identity::generate().public_hex());
    let error = MeshLink::from_config(&config)
        .expect_err("a pin that can never be used is refused, not ignored");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");
}

#[test]
fn an_https_broker_needs_a_pin_and_builds_the_trust() {
    let (_dir, mut config) =
        device_config("mesh-https", Some("https://broker.example.test:8443"), None);
    let error =
        MeshLink::from_config(&config).expect_err("an https broker without a pin is refused");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

    let pin = Identity::generate().public_hex();
    config.mesh_broker_pin = Some(pin.clone());
    let link = MeshLink::from_config(&config)
        .expect("https with a pin builds")
        .expect("the broker flag is present");
    assert_eq!(link.brokers[0].origin.scheme_str(), Some("https"));
    assert_eq!(
        link.mesh_config().broker_trust.pins().len(),
        1,
        "the link hands the pin to the session instead of dropping it"
    );
    assert_eq!(
        link.mesh_config().broker_trust.pins()[0],
        Identity::public_from_hex(&pin).expect("the pin is a public key")
    );
}

#[test]
fn a_public_plaintext_broker_needs_the_insecure_opt_in() {
    let (_dir, mut config) = device_config("mesh-public", Some("http://203.0.113.9:8080"), None);
    let error = MeshLink::from_config(&config)
        .expect_err("plaintext to a public address is refused by default");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

    config.mesh_broker_allow_insecure = true;
    MeshLink::from_config(&config)
        .expect("the operator's explicit opt-in allows it")
        .expect("the broker flag is present");
}

#[test]
fn pins_without_a_broker_are_refused() {
    let (_dir, mut config) = device_config("mesh-pin-no-broker", None, None);
    config.mesh_broker_pin = Some(Identity::generate().public_hex());
    let error =
        MeshLink::from_config(&config).expect_err("a pin the app never dials is a half-fact");
    assert!(matches!(error, MeshError::PinWithoutBroker), "{error}");
}

#[test]
fn the_relay_address_is_a_socket_address_or_a_typed_refusal() {
    let (_dir, config) = device_config(
        "mesh-bad-relay",
        Some("http://127.0.0.1:8080"),
        Some("not-an-address"),
    );
    let error = MeshLink::from_config(&config).expect_err("a relay address must parse");
    assert!(
        matches!(error, MeshError::BadRelay(_)),
        "the refusal names the flag's fact: {error}"
    );

    let (_dir, config) = device_config(
        "mesh-good-relay",
        Some("http://127.0.0.1:8080"),
        Some("127.0.0.1:9000"),
    );
    let link = MeshLink::from_config(&config)
        .expect("a socket address is the relay's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.relays,
        vec!["127.0.0.1:9000".parse().expect("a socket address")]
    );
}

#[test]
fn a_broker_and_relay_list_builds_one_link_with_every_endpoint() {
    let (_dir, config) = device_config(
        "mesh-endpoint-set",
        Some("http://127.0.0.1:8080,http://127.0.0.1:8081"),
        Some("127.0.0.1:9000,127.0.0.1:9001"),
    );
    let link = MeshLink::from_config(&config)
        .expect("the list parses")
        .expect("a broker is present");
    assert_eq!(link.brokers.len(), 2, "both brokers reach the link");
    assert_eq!(link.relays.len(), 2, "both relays reach the link");
    assert_eq!(
        link.mesh_config().brokers.len(),
        2,
        "the link hands the session the whole set"
    );
}

#[test]
fn a_public_plaintext_broker_is_refused_at_startup() {
    let (_dir, config) = device_config("mesh-public-broker", Some("http://8.8.8.8:8080"), None);
    let error = MeshLink::from_config(&config)
        .expect_err("plaintext to the public internet is not the broker's boundary");
    assert!(
        matches!(error, MeshError::BadBroker { .. }),
        "the refusal names the broker flag's fact: {error}"
    );
}

#[test]
fn the_stun_address_is_a_socket_address_or_a_typed_refusal() {
    let (_dir, mut config) = device_config("mesh-bad-stun", Some("http://127.0.0.1:8080"), None);
    config.mesh_stun = Some("not-an-address".to_owned());
    let error = MeshLink::from_config(&config).expect_err("a STUN address must parse");
    assert!(
        matches!(error, MeshError::BadStun(_)),
        "the refusal names the flag's fact: {error}"
    );

    config.mesh_stun = Some("203.0.113.10:3478".to_owned());
    let link = MeshLink::from_config(&config)
        .expect("a socket address is the reflector's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.stun_server,
        Some("203.0.113.10:3478".parse().expect("a socket address"))
    );
    assert_eq!(
        link.mesh_config().stun_server,
        Some("203.0.113.10:3478".parse().expect("a socket address")),
        "the link hands the reflector to the session"
    );
}

#[test]
fn a_stun_reflector_moves_the_mesh_socket_off_loopback() {
    let (_dir, mut config) = device_config("mesh-stun-bind", Some("http://127.0.0.1:8080"), None);
    let loopback_link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");
    assert_eq!(
        loopback_link.bind,
        "127.0.0.1:0".parse().expect("a loopback address"),
        "without a reflector the mesh keeps the loopback-only posture"
    );

    config.mesh_stun = Some("203.0.113.10:3478".to_owned());
    let stun_link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");
    assert_eq!(
        stun_link.bind,
        "0.0.0.0:0".parse().expect("a wildcard address"),
        "a reflection is only useful off-host when the socket is not bound to loopback"
    );
}

#[test]
fn the_peer_id_is_the_identity_files_public_key() {
    let (_dir, config) = device_config("mesh-peer-id", Some("http://127.0.0.1:8080"), None);
    let link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");

    let text = fs::read_to_string(config.data.join(identity::IDENTITY_FILE))
        .expect("joining mints the identity file");
    let seed: [u8; 32] = summrise_mesh::keys::hex_decode(text.trim())
        .expect("the seed decodes")
        .try_into()
        .expect("the seed is 32 bytes");
    assert_eq!(
        link.peer_id(),
        Identity::from_private_bytes(seed).public_hex(),
        "the peer id is the key on disk, which is the name the mesh knows this device by"
    );
}
