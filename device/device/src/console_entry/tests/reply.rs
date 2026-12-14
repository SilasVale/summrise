//! Entry door tests: one-shot replies and their per-operation cap.

use super::*;
use summrise_protocol::EntryReply;

/// One exchange round trip over an in-memory console socket: the frame the entry wrote, the
/// correlated reply, and the refusals the channel itself enforces.
#[tokio::test]
async fn an_auth_exchange_round_trips_over_the_device_channel() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    // The test drives its own link rather than the process link: the process link is shared with
    // the console's serve-loop tests, which install theirs as their sockets open, and a
    // replacement between a call and its answer would lose the answer.
    let link = EntryLink::new(outbound);

    let call = EntryCall::new(
        summrise_protocol::ENTRY_OP_EXCHANGE,
        json!({ "holder": "ab".repeat(32), "credential": { "token": "cd".repeat(32) } }),
    );
    let calling = link.clone();
    let asking = tokio::spawn(async move { calling.call(call).await });

    // The frame on the wire is the console's request shape, with the entry envelope on it.
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    assert_eq!(frame["entry"]["op"], "auth.exchange");
    assert_eq!(frame["entry"]["v"], 1);
    let id = frame["id"].as_u64().expect("a correlation id");

    // An answer for another id reaches nobody; the one for this id does.
    assert!(deliver_reply_over(
        Some(&link),
        &json!({ "id": id + 1, "entry_reply": EntryReply::ok(json!({"assertion": "wrong"})) })
            .to_string()
    ));
    assert!(deliver_reply_over(
        Some(&link),
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({"assertion": "right"})) })
            .to_string()
    ));
    let reply = asking.await.expect("the task joins").expect("an answer");
    assert_eq!(reply.body["assertion"], "right");

    // The 64KiB cap is now per-op: it still refuses a bootstrap (`auth.refresh`) reply whole,
    // never handed to the caller.
    let call = EntryCall::new(summrise_protocol::ENTRY_OP_REFRESH, json!({}));
    let calling = link.clone();
    let asking = tokio::spawn(async move { calling.call(call).await });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_BODY_BYTES + 1);
    assert!(deliver_reply_over(
        Some(&link),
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
    let call = EntryCall::new(summrise_protocol::ENTRY_OP_HTTP_REQUEST, json!({}));
    let calling = link.clone();
    let asking = tokio::spawn(async move { calling.call(call).await });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let large = "a".repeat(128 * 1024);
    assert!(deliver_reply_over(
        Some(&link),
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
    let call = EntryCall::new(summrise_protocol::ENTRY_OP_HTTP_REQUEST, json!({}));
    let calling = link.clone();
    let asking = tokio::spawn(async move { calling.call(call).await });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_HTTP_REPLY_BYTES + 1);
    assert!(deliver_reply_over(
        Some(&link),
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
