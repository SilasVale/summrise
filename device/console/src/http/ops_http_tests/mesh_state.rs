//! The mesh status and readiness surface: what an operator sees for each endpoint,
//! and how a broker that is unparseable, dead, panicked or slow is reported.

use super::*;

/// Start a real broker on an ephemeral loopback port and return its origin.
async fn start_test_broker() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral port binds");
    let address = listener.local_addr().expect("a bound address");
    tokio::spawn(async move {
        summrise_mesh::Broker::new()
            .serve(listener)
            .await
            .expect("the test broker serves");
    });
    format!("http://{address}")
}

/// Register `key`'s peer id at `broker`: registration alone is what readiness asks about.
async fn register_test_peer(broker: &str, key: &SigningKey) {
    summrise_mesh::Rendezvous::new(
        summrise_mesh::Identity::from_private_bytes(key.to_bytes()),
        Vec::new(),
        30_000,
    )
    .register(broker)
    .await
    .expect("the test peer registers");
}

/// One operator GET, answered as `(status, JSON)`.
async fn operator_get(console: &Console, uri: &str) -> (StatusCode, Value) {
    let router = console.router();
    let operator = session_bearer(console).await;
    let response = router
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// **THE MESH VIEW NAMES EVERY ENDPOINT AND NO PEER.** The console's mesh answer is addresses
/// and booleans: the configured order is kept, each endpoint says whether it answered, and
/// nothing from the broker's table (a peer id, a registration count) is copied into it.
#[tokio::test]
async fn the_console_mesh_status_shows_each_endpoint_and_no_peer_id() {
    let mut console = real_console();
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        // Two loopback ports nothing listens on: the view is about the endpoints, not a live
        // broker.
        inner.mesh_broker = Some("http://127.0.0.1:1,http://127.0.0.1:2".to_owned());
    }

    let (status, answer) = operator_get(&console, "/mesh").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["configured"], json!(true));
    assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
    let brokers = answer["brokers"]
        .as_array()
        .expect("the endpoints are one array");
    assert_eq!(
        brokers.len(),
        2,
        "one member per configured endpoint: {answer}"
    );
    assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
    assert_eq!(brokers[1]["url"], json!("http://127.0.0.1:2"));
    for broker in brokers {
        let object = broker.as_object().expect("an endpoint is an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["reachable", "url"],
            "an address and a boolean: {broker}"
        );
        assert_eq!(
            broker["reachable"],
            json!(false),
            "nothing listens on that port: {broker}"
        );
    }
    assert!(
        !answer.to_string().contains("peer"),
        "the view names no peer: {answer}"
    );
}

/// **A LIVE BROKER IS REACHABLE ON THE `/mesh` HEALTH PROBE.** `/health` is liveness
/// independent of the registration table: no peer is registered at this broker, and the
/// live endpoint still answers `reachable:true` while the dead one before it does not.
#[tokio::test]
async fn the_console_mesh_status_reports_a_live_broker_as_reachable() {
    let broker = start_test_broker().await;
    let mut console = real_console();
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
    }

    let (status, answer) = operator_get(&console, "/mesh").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["configured"], json!(true));
    assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
    let brokers = answer["brokers"]
        .as_array()
        .expect("the endpoints are one array");
    assert_eq!(
        brokers.len(),
        2,
        "one member per configured endpoint: {answer}"
    );
    assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
    assert_eq!(brokers[0]["reachable"], json!(false));
    assert_eq!(brokers[1]["url"], json!(broker));
    assert_eq!(brokers[1]["reachable"], json!(true));
    for broker in brokers {
        let object = broker.as_object().expect("an endpoint is an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["reachable", "url"],
            "an address and a boolean: {broker}"
        );
    }
    assert!(
        !answer.to_string().contains("peer"),
        "the view names no peer: {answer}"
    );
}

/// **AN UNPARSEABLE CONFIGURATION IS NAMED, NOT EMPTIED.** A stored broker value the parser
/// refuses (here an empty entry, set past startup validation on purpose) is refused whole
/// on the mesh view: 502 naming the reason, never a silent `brokers:[]` under
/// `configured:true`.
#[tokio::test]
async fn an_unparseable_mesh_broker_configuration_is_named_on_the_mesh_view() {
    let mut console = real_console();
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
    }

    let (status, answer) = operator_get(&console, "/mesh").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["configured"], json!(true));
    assert_eq!(answer["error"], json!("invalid_broker_configuration"));
    let detail = answer["detail"]
        .as_str()
        .expect("the refusal names its reason");
    assert!(
        detail.contains("empty entry"),
        "the parse reason is kept: {answer}"
    );
    assert!(
        answer["broker"].is_null(),
        "no unvalidated broker: {answer}"
    );
    assert_eq!(answer["brokers"], json!([]));
}

/// **AN UNPARSEABLE CONFIGURATION IS NAMED ON READINESS TOO.** The same bad stored value
/// refuses the readiness route with the same error and detail before any fan-out, and the
/// device's presence answer does not move: a configuration error is not an offline device.
#[tokio::test]
async fn an_unparseable_mesh_broker_configuration_is_named_on_the_readiness_route() {
    let mut console = real_console();
    let workspace = console.inner.workspace_id();
    let key = SigningKey::from_bytes(&[0x63; 32]);
    let device_id = crate::hex::encode(key.verifying_key().as_bytes());
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
        lock(&inner.devices)
            .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
            .expect("the test device registers");
        inner
            .channels
            .test_bring_online(&workspace, &device_id, &[])
            .await;
    }
    assert!(
        console.inner.channels.online_for(&workspace, &device_id),
        "a frame just arrived: the device is present"
    );

    let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["configured"], json!(true));
    assert_eq!(answer["error"], json!("invalid_broker_configuration"));
    let detail = answer["detail"]
        .as_str()
        .expect("the refusal names its reason");
    assert!(
        detail.contains("empty entry"),
        "the parse reason is kept: {answer}"
    );
    assert_eq!(answer["brokers"], json!([]));
    assert!(
        console.inner.channels.online_for(&workspace, &device_id),
        "a configuration failure changes no presence answer: {answer}"
    );
}

/// **A PANICKED PROBE STILL ANSWERS ITS ENDPOINT, IN PLACE.** `join_in_order` fills a lost
/// task's slot at its own index: the surviving answer keeps its position and the list is
/// never shortened or renumbered.
#[tokio::test]
async fn a_panicked_mesh_probe_still_answers_its_endpoint_in_place() {
    let urls = vec!["a".to_owned(), "b".to_owned()];
    let mut probes: tokio::task::JoinSet<(usize, String)> = tokio::task::JoinSet::new();
    probes.spawn(async move { (1, "b".to_owned()) });
    probes.spawn(async move { panic!("the probe task is lost") });
    let answers = join_in_order(&urls, probes, |url| format!("{url}-missing")).await;
    assert_eq!(
        answers,
        vec!["a-missing".to_owned(), "b".to_owned()],
        "len 2, order kept, the panic filled at its own index"
    );
}

/// **A FAILED PROBE DOES NOT SHORTEN THE READINESS BROKERS.** The fill for a probe that did
/// not complete is a named `broker_unreachable` member in place: beside a live registration
/// the route still answers 200, and alone it is the 502 with one member per endpoint.
#[tokio::test]
async fn a_failed_mesh_probe_does_not_shorten_the_readiness_brokers() {
    let lost = || Readiness::Failed {
        kind: "broker_unreachable",
        detail: "the mesh broker probe did not complete".to_owned(),
    };
    let answers = vec![
        ("http://a".to_owned(), lost()),
        ("http://b".to_owned(), Readiness::Registered(Vec::new())),
    ];
    let (status, answer) = readiness_body(&answers);
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["reachable"], json!(true), "{answer}");
    let brokers = answer["brokers"].as_array().expect("one array");
    assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
    assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
    assert!(
        brokers[1].get("error").is_none(),
        "an answer is not an error: {answer}"
    );

    let answers = vec![
        ("http://a".to_owned(), lost()),
        ("http://b".to_owned(), lost()),
    ];
    let (status, answer) = readiness_body(&answers);
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["error"], json!("broker_unreachable"));
    let brokers = answer["brokers"].as_array().expect("one array");
    assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
}

/// **A BROKER OUTAGE IS NOT A DEVICE OUTAGE.** The readiness route failing is a fact about the
/// broker hop; presence is the console channel's answer and does not move.
#[tokio::test]
async fn a_dead_broker_is_not_an_offline_device() {
    let mut console = real_console();
    let workspace = console.inner.workspace_id();
    let key = SigningKey::from_bytes(&[0x5d; 32]);
    let device_id = crate::hex::encode(key.verifying_key().as_bytes());
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some("http://127.0.0.1:1".to_owned());
        lock(&inner.devices)
            .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
            .expect("the test device registers");
        inner
            .channels
            .test_bring_online(&workspace, &device_id, &[])
            .await;
    }
    assert!(
        console.inner.channels.online_for(&workspace, &device_id),
        "a frame just arrived: the device is present"
    );

    let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "the broker is dead: {answer}"
    );
    assert_eq!(answer["error"], json!("broker_unreachable"));
    assert!(
        console.inner.channels.online_for(&workspace, &device_id),
        "a broker failure changes no presence answer: {answer}"
    );
}

/// **ANY BROKER WITH THE REGISTRATION IS ENOUGH.** The readiness route asks every configured
/// endpoint: a dead one is reported by name, and a registration at any live one answers yes.
#[tokio::test]
async fn the_readiness_route_is_reachable_if_any_broker_has_the_registration() {
    let broker = start_test_broker().await;
    let mut console = real_console();
    let key = SigningKey::from_bytes(&[0x5e; 32]);
    let device_id = crate::hex::encode(key.verifying_key().as_bytes());
    register_test_peer(&broker, &key).await;
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
        lock(&inner.devices)
            .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
            .expect("the test device registers");
    }

    let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["reachable"], json!(true), "{answer}");
    let brokers = answer["brokers"].as_array().expect("one array");
    assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
    assert_eq!(brokers[0]["reachable"], json!(false));
    assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
    assert_eq!(brokers[1]["reachable"], json!(true));
    assert!(
        brokers[1].get("error").is_none(),
        "an answer is not an error"
    );
}

/// **A TIMEOUT IS NAMED PER ENDPOINT.** A broker that accepts the connection and never
/// answers is a `broker_timeout` for that endpoint only; the other endpoint's registration
/// still answers the route.
#[tokio::test]
async fn a_broker_that_times_out_is_reported_per_endpoint() {
    let hung = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral port binds");
    let hung_address = hung.local_addr().expect("a bound address");
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (socket, _) = hung.accept().await.expect("the listener accepts");
            held.push(socket);
        }
    });
    let broker = start_test_broker().await;
    let mut console = real_console();
    let key = SigningKey::from_bytes(&[0x5f; 32]);
    let device_id = crate::hex::encode(key.verifying_key().as_bytes());
    register_test_peer(&broker, &key).await;
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.mesh_broker = Some(format!("http://{hung_address},{broker}"));
        lock(&inner.devices)
            .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
            .expect("the test device registers");
    }

    let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["reachable"], json!(true), "{answer}");
    let brokers = answer["brokers"].as_array().expect("one array");
    assert_eq!(brokers[0]["reachable"], json!(false));
    assert_eq!(brokers[0]["error"], json!("broker_timeout"));
    assert_eq!(brokers[1]["reachable"], json!(true));
}
