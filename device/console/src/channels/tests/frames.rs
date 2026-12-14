use super::*;
use tokio::sync::oneshot;
#[test]
fn a_status_frame_is_not_an_answer_and_is_handed_back() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    let stored = deliver(
        &pending,
        &streams,
        r#"{"host":{"machine":"desktop-9vh92bj","sessions":[{"id":2,"state":"disconnected"}]}}"#,
    )
    .expect("a status frame comes back for storage");
    assert_eq!(
        stored.host.as_ref().map(|host| &host["machine"]),
        Some(&serde_json::json!("desktop-9vh92bj"))
    );
    assert!(
        stored.update.is_none(),
        "this frame carried no update story"
    );
    assert!(
        pending.lock().expect("the pending set").is_empty(),
        "a status frame must not be mistaken for an answer"
    );
}

/// A pushed journal event is carried back to the stream, never mistaken for an answer.
#[test]
fn a_pushed_event_comes_back_for_the_stream() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    let frame = deliver(
        &pending,
        &streams,
        r#"{"evt":{"sub":3,"event":{"v":1,"seq":5,"type":"session.opened"}}}"#,
    )
    .expect("a pushed event comes back for the stream");
    let event = frame.events.expect("the event section is carried");
    assert_eq!(event["sub"], 3);
    assert_eq!(event["event"]["seq"], 5);
}

/// A reset names what retention took; it has no journal sequence, so it must not be handed to
/// the page as an event with a made-up one.
#[test]
fn a_reset_frame_comes_back_apart_from_an_event() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    let frame = deliver(
        &pending,
        &streams,
        r#"{"evt":{"sub":3,"reset":{"snapshot_seq":4,"lost":{"from":1,"to":4}}}}"#,
    )
    .expect("a reset comes back for the stream");
    assert!(frame.events.is_none(), "a reset is not a journal event");
    let reset = frame.reset.expect("the reset section is carried");
    assert_eq!(reset["snapshot_seq"], 4);
    assert_eq!(reset["lost"]["from"], 1);
    assert_eq!(reset["lost"]["to"], 4);
}

/// The event cursor outlives a channel: a first connect is live-only, and every later one asks
/// for the row after the last sequence this console saw.
#[test]
fn the_event_cursor_resumes_after_the_last_sequence_seen() {
    let registry = ChannelRegistry::new();
    let id = device_id();
    assert_eq!(
        registry.events_from(&id),
        u64::MAX,
        "a first connect is live-only"
    );
    registry.record_event_seq(&id, 5);
    assert_eq!(registry.events_from(&id), 6);
    registry.record_event_seq(&id, 4);
    assert_eq!(
        registry.events_from(&id),
        6,
        "the cursor never moves backwards"
    );
}

/// **THE MACHINE'S POSITION RIDES THE FRAME, NOT THE BODY (round 9).** A device answer may name
/// the outcome half's journal `seq` beside its JSON-RPC body; the waiter receives it, and an
/// answer that names none is the shape every older device sends.
#[test]
fn an_answer_carries_the_machines_sequence_beside_its_body() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    let (sender, receiver) = oneshot::channel();
    lock(&pending).insert(7, sender);

    assert!(deliver(
        &pending,
        &streams,
        r#"{"id":7,"result":{"jsonrpc":"2.0","id":7,"result":{}},"journal_seq":814}"#,
    )
    .is_none());
    let answered = receiver
        .blocking_recv()
        .expect("the waiter gets an answer")
        .expect("the exchange answered");
    assert_eq!(answered.journal_seq, Some(814));
    assert_eq!(
        answered.reply,
        Reply::Result(serde_json::json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
    );

    let (sender, receiver) = oneshot::channel();
    lock(&pending).insert(8, sender);
    assert!(deliver(
        &pending,
        &streams,
        r#"{"id":8,"result":{"jsonrpc":"2.0","id":8,"result":{}}}"#,
    )
    .is_none());
    let answered = receiver
        .blocking_recv()
        .expect("the waiter gets an answer")
        .expect("the exchange answered");
    assert_eq!(
        answered.journal_seq, None,
        "an older device names no position"
    );
}

/// The update section has its own slot on the stored frame. It is not folded into the host facts
/// and it is not composed here: a device that sends both keeps them apart on the way through.
#[test]
fn a_status_frames_update_section_comes_back_beside_its_host_facts() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    let stored = deliver(
            &pending,
            &streams,
            concat!(
                r#"{"host":{"machine":"workshop"},"#,
                r#""update":{"current":"0.3.275","verdict":{"outcome":"ok","detail":"started 0.3.275"}}}"#,
            ),
        )
        .expect("a status frame comes back for storage");
    assert_eq!(
        stored.host.as_ref().map(|host| &host["machine"]),
        Some(&serde_json::json!("workshop"))
    );
    assert_eq!(
        stored.update.as_ref().map(|update| &update["current"]),
        Some(&serde_json::json!("0.3.275"))
    );
}

#[test]
fn an_answer_with_no_waiter_is_dropped_without_panicking() {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
    assert!(deliver(&pending, &streams, r#"{"id":7,"result":{}}"#).is_none());
}

/// The frame the console writes carries the call's `trace.call`, which is what the device puts
/// on its journal pair and what the console's audit line names: the join is one value, sent.
#[tokio::test]
async fn a_request_carries_the_callers_trace_on_the_wire() {
    let registry =
        ChannelRegistry::with_timeouts(Duration::from_millis(500), Duration::from_millis(500));
    let open = registry.open(&device_id()).await;
    let mut commands = open.commands;
    let frame = tokio::spawn(async move {
        let Some(Outbound::Text {
            frame, accepted, ..
        }) = commands.recv().await
        else {
            panic!("the registry writes one frame");
        };
        let _ = accepted.send(Ok(()));
        frame
    });
    let _answer = tokio::spawn(async move {
        // The device answers, so the request returns instead of timing out.
        tokio::time::sleep(Duration::from_millis(300)).await;
    });

    tokio::spawn({
        let registry = Arc::new(registry);
        let registry_clone = Arc::clone(&registry);
        async move {
            let _ = registry_clone
                .request(
                    &device_id(),
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                    &RequestAuth::Grant(&grant(), None),
                    "console-abc-7",
                )
                .await;
        }
    });

    let written: Value = serde_json::from_str(&frame.await.expect("the frame is written"))
        .expect("the frame is JSON");
    assert_eq!(written["trace"], json!("console-abc-7"), "{written}");
    assert_eq!(written["mcp"]["method"], json!("tools/call"), "{written}");
}

/// The certificate a subkey-signed grant verified under rides beside the grant on the frame; the
/// root path attaches no member, so the frame is byte-identical to today's wire.
#[test]
fn a_subkey_signed_grant_carries_its_certificate_on_the_frame() {
    let certificate = summrise_protocol::sign_subkey(
        &ed25519_dalek::SigningKey::from_bytes(&[0x42; 32]),
        2,
        &ed25519_dalek::SigningKey::from_bytes(&[0x43; 32]).verifying_key(),
        1_000,
    );
    let grant = grant();

    let mut subkey_frame = summrise_protocol::Frame::call(1, json!({}));
    RequestAuth::Grant(&grant, Some(&certificate)).attach(&mut subkey_frame);
    assert_eq!(subkey_frame.subkey, Some(certificate.clone()));
    assert_eq!(
        subkey_frame
            .grant
            .as_ref()
            .map(|envelope| &envelope.grant.tools),
        Some(&grant.grant.tools),
        "the grant travels unchanged beside its certificate"
    );

    let mut root_frame = summrise_protocol::Frame::call(1, json!({}));
    RequestAuth::Grant(&grant, None).attach(&mut root_frame);
    assert_eq!(root_frame.subkey, None, "the root path carries no member");
    assert!(
        serde_json::to_value(&root_frame)
            .expect("the frame serializes")
            .get("subkey")
            .is_none(),
        "an absent certificate is an absent member, not a null one"
    );
}

/// A call this console proxied is already a row from its own audit; the device's half of the
/// same call must not be relayed as a second row. A call the console never proxied — the
/// panel's, a mesh peer's, a direct loopback client's — must be, or the page never sees it.
#[test]
fn the_relay_drops_a_call_this_console_minted_and_keeps_a_foreign_one() {
    let registry = ChannelRegistry::new();
    let own = registry.mint_trace();
    // The frame's shape: the subscription's envelope under `event`, as `deliver` stores it.
    let relayed = |kind: &str, trace: Value| {
        json!({ "seq": 4, "event": { "v": 1, "plane": "control", "seq": 4, "type": kind,
                                        "ts": "2026-11-13T00:00:00Z", "trace": trace,
                                        "payload": {} } })
    };
    assert!(
        !registry.relays_call(&relayed("call.finished", json!({ "call": own }))),
        "the console's own call is not relayed twice"
    );
    assert!(
        registry.relays_call(&relayed("call.finished", json!({ "call": "panel-3" }))),
        "a call from another door reaches the page"
    );
    assert!(
        registry.relays_call(&relayed("session.opened", Value::Null)),
        "an event that is not a call has no trace and is still relayed"
    );
    // A trace minted by an earlier console process is not this process's: the prefix is random.
    assert!(
        registry.relays_call(&relayed(
            "call.finished",
            json!({ "call": "console-00000000-1" })
        )),
        "only this process's traces are dropped"
    );
}
