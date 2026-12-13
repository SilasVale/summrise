//! Entry door tests: one-shot replies and their per-operation cap.

use super::*;
use summrise_protocol::EntryReply;

/// One exchange round trip over an in-memory console socket: the frame the entry wrote, the
/// correlated reply, and the refusals the channel itself enforces.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn an_auth_exchange_round_trips_over_the_device_channel() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let _process_link = process_link();
    install(EntryLink::new(outbound));

    let call = EntryCall::new(
        summrise_protocol::ENTRY_OP_EXCHANGE,
        json!({ "holder": "ab".repeat(32), "credential": { "token": "cd".repeat(32) } }),
    );
    let asking = tokio::spawn(async move { entry_call(call).await });

    // The frame on the wire is the console's request shape, with the entry envelope on it.
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    assert_eq!(frame["entry"]["op"], "auth.exchange");
    assert_eq!(frame["entry"]["v"], 1);
    let id = frame["id"].as_u64().expect("a correlation id");

    // An answer for another id reaches nobody; the one for this id does.
    assert!(deliver_reply(
        &json!({ "id": id + 1, "entry_reply": EntryReply::ok(json!({"assertion": "wrong"})) })
            .to_string()
    ));
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({"assertion": "right"})) })
            .to_string()
    ));
    let reply = asking.await.expect("the task joins").expect("an answer");
    assert_eq!(reply.body["assertion"], "right");

    // The 64KiB cap is now per-op: it still refuses a bootstrap (`auth.refresh`) reply whole,
    // never handed to the caller.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_REFRESH,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_BODY_BYTES + 1);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": huge })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(!reply.ok);
    assert_eq!(reply.body["error"], "malformed");

    // The other per-op arm (B2): an `http.request` reply over 64KiB but under the 8MiB http
    // reply cap is delivered whole - the bootstrap cap must not refuse it.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let large = "a".repeat(128 * 1024);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": large })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(
        reply.ok,
        "an http reply over 64KiB is under its own 8MiB cap"
    );
    assert_eq!(
        reply.body["x"].as_str().expect("the carried text").len(),
        128 * 1024
    );

    // And an http reply over the 8MiB cap is refused whole, by its own op's cap.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_HTTP_REPLY_BYTES + 1);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": huge })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(!reply.ok);
    assert_eq!(reply.body["error"], "malformed");
}

// ---- N3: the link stream registry (C3-6) ----
