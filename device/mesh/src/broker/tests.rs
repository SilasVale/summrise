use super::*;

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::keys::{self, Identity};
use crate::rendezvous::{poll_message, Candidate, CandidateKind, POLL_SKEW_MS};

const ISSUED: u64 = 1_000;
const TTL: u64 = 30_000;

fn app() -> Router {
    Broker::new().router()
}

/// A broker whose clock a test moves by hand.
///
/// `now_ms` used to do this on the wire; the broker now owns the clock, so a test owns the
/// BROKER's clock instead — and no test ever sleeps for a ttl to elapse.
fn clocked(now: u64) -> (Broker, Arc<std::sync::atomic::AtomicU64>) {
    let cell = Arc::new(std::sync::atomic::AtomicU64::new(now));
    let reader = Arc::clone(&cell);
    (
        Broker::with_clock(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
        cell,
    )
}

fn candidate(kind: CandidateKind, addr: &str) -> Candidate {
    Candidate::new(kind, addr, 900)
}

fn register_request(registration: &Registration) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(registration).expect("a registration is JSON"),
        ))
        .expect("the request builds")
}

fn register_raw(registration: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(registration.to_string()))
        .expect("the request builds")
}

fn lookup_request(peer_id: &str, now_ms: u64) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(format!("/lookup/{peer_id}?now_ms={now_ms}"))
        .body(Body::empty())
        .expect("the request builds")
}

fn lookup_without_clock(peer_id: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(format!("/lookup/{peer_id}"))
        .body(Body::empty())
        .expect("the request builds")
}

fn leave_request_request(request: &ConnectRequest) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(format!("/request/{}", request.target_id))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(request).expect("a connect request is JSON"),
        ))
        .expect("the request builds")
}

/// A signed poll, the only shape the broker accepts: `identity` must be the target's.
fn take_requests_request(identity: &Identity, target: &str, now_ms: u64) -> Request<Body> {
    let sig = keys::hex_encode(&identity.sign(&poll_message(target, now_ms)));
    Request::builder()
        .method("GET")
        .uri(format!("/requests/{target}?now_ms={now_ms}&sig={sig}"))
        .body(Body::empty())
        .expect("the request builds")
}

async fn leave_request(app: &Router, request: &ConnectRequest) -> (StatusCode, Value) {
    send(app.clone(), leave_request_request(request)).await
}

/// A poll as the peer that owns the inbox.
async fn take_requests(app: &Router, target: &Identity, now_ms: u64) -> (StatusCode, Value) {
    let id = target.public_hex();
    send(app.clone(), take_requests_request(target, &id, now_ms)).await
}

/// A poll as somebody else, naming `target` — what the broker must refuse.
async fn take_requests_as(
    app: &Router,
    signer: &Identity,
    target: &str,
    now_ms: u64,
) -> (StatusCode, Value) {
    send(app.clone(), take_requests_request(signer, target, now_ms)).await
}

async fn register_empty(app: &Router, identity: &Identity) -> String {
    let peer_id = identity.public_hex();
    let registration = Registration::sign(identity, Vec::new(), ISSUED, TTL);
    assert_eq!(register(app, &registration).await.0, StatusCode::NO_CONTENT);
    peer_id
}

async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body is readable");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("the body is JSON")
    };
    (status, value)
}

async fn register(app: &Router, registration: &Registration) -> (StatusCode, Value) {
    send(app.clone(), register_request(registration)).await
}

async fn lookup(app: &Router, peer_id: &str, now_ms: u64) -> (StatusCode, Value) {
    send(app.clone(), lookup_request(peer_id, now_ms)).await
}

#[tokio::test]
async fn a_registration_round_trips_the_candidates_in_order() {
    let app = app();
    let identity = Identity::generate();
    let candidates = vec![
        candidate(CandidateKind::Udp, "10.0.0.1:5000"),
        candidate(CandidateKind::Tcp, "10.0.0.1:5001"),
    ];
    let registration = Registration::sign(&identity, candidates, ISSUED, TTL);

    let (status, _) = register(&app, &registration).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = lookup(&app, &identity.public_hex(), ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "issued_at_ms": ISSUED,
            "candidates": [
                { "kind": "udp", "addr": "10.0.0.1:5000", "seen_at_ms": 900 },
                { "kind": "tcp", "addr": "10.0.0.1:5001", "seen_at_ms": 900 }
            ]
        }),
        "the candidates come back in the order they were published"
    );
}

#[tokio::test]
async fn a_registration_is_upserted_not_appended() {
    let app = app();
    let identity = Identity::generate();
    let peer_id = identity.public_hex();

    let first = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    let second = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.2:6000")],
        ISSUED + 10,
        TTL,
    );
    assert_eq!(register(&app, &first).await.0, StatusCode::NO_CONTENT);
    assert_eq!(register(&app, &second).await.0, StatusCode::NO_CONTENT);

    let (status, body) = lookup(&app, &peer_id, ISSUED + 10).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["candidates"],
        json!([{ "kind": "udp", "addr": "10.0.0.2:6000", "seen_at_ms": 900 }])
    );
    assert_eq!(body["issued_at_ms"], json!(ISSUED + 10));
}

#[tokio::test]
async fn a_registration_past_its_ttl_is_not_returned() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let identity = Identity::generate();
    let registration = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        500,
    );
    assert_eq!(
        register(&app, &registration).await.0,
        StatusCode::NO_CONTENT
    );

    clock.store(ISSUED + 500, std::sync::atomic::Ordering::SeqCst);
    let (status, _) = lookup(&app, &identity.public_hex(), ISSUED + 500).await;
    assert_eq!(status, StatusCode::OK, "exactly at the ttl is still fresh");

    clock.store(ISSUED + 501, std::sync::atomic::Ordering::SeqCst);
    let (status, body) = lookup(&app, &identity.public_hex(), ISSUED + 501).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_peer"));
}

/// **THE DEFECT THIS FIXES, AS A TEST.** The sweep used to run on the CALLER's `now_ms`, so one
/// unauthenticated `GET /lookup/:id?now_ms=<an hour ahead>` deleted every other registration — and a
/// device whose clock was merely fast did it by accident, once a minute. Freshness is the broker's
/// clock now; the caller's number is still required by the wire and is not read.
#[tokio::test]
async fn a_lookup_from_a_clock_far_ahead_cannot_evict_a_live_registration() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let identity = Identity::generate();
    let registration = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    assert_eq!(
        register(&app, &registration).await.0,
        StatusCode::NO_CONTENT
    );

    let (status, _) = lookup(&app, &identity.public_hex(), ISSUED + 3_600_000).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a caller's clock cannot age another peer's registration"
    );
    let (status, body) = lookup(&app, &identity.public_hex(), ISSUED).await;
    assert_eq!(status, StatusCode::OK, "and the entry is still there");
    assert_eq!(
        body["candidates"].as_array().map(Vec::len),
        Some(1),
        "with what the peer published: {body}"
    );
    assert_eq!(
        clock.load(std::sync::atomic::Ordering::SeqCst),
        ISSUED,
        "the broker never advanced its clock, because it never read the caller's"
    );
}

/// A peer signs its own `ttl_ms`, so the broker is the one that must bound it: `u64::MAX` would hold
/// one of the 4096 slots for ever.
#[tokio::test]
async fn a_registration_ttl_above_the_ceiling_is_refused() {
    let app = app();
    let identity = Identity::generate();
    let registration =
        Registration::sign(&identity, Vec::new(), ISSUED, MAX_REGISTRATION_TTL_MS + 1);
    let (status, body) = register(&app, &registration).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("ttl_too_long"));
    let (status, _) = lookup(&app, &identity.public_hex(), ISSUED).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a refused registration must not occupy a slot"
    );
}

/// **A STAMP IN THE FUTURE IS NOT A LONGER LIFE.** Expiry is measured from when the broker RECEIVED
/// the entry, so a peer cannot pin a slot by signing a date in the year 3000.
#[tokio::test]
async fn a_registration_dated_in_the_future_expires_from_receipt() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let identity = Identity::generate();
    let far_future = u64::MAX / 2;
    let registration = Registration::sign(&identity, Vec::new(), far_future, TTL);
    assert_eq!(
        register(&app, &registration).await.0,
        StatusCode::NO_CONTENT
    );

    clock.store(ISSUED + TTL + 1, std::sync::atomic::Ordering::SeqCst);
    let (status, _) = lookup(&app, &identity.public_hex(), ISSUED + TTL + 1).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the signed stamp does not extend the life the broker granted"
    );
}

#[tokio::test]
async fn a_bad_signature_is_403_and_does_not_overwrite_a_good_registration() {
    let app = app();
    let identity = Identity::generate();
    let peer_id = identity.public_hex();
    let good = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    assert_eq!(register(&app, &good).await.0, StatusCode::NO_CONTENT);

    let mut forged = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.9.9.9:6666")],
        ISSUED + 10,
        TTL,
    );
    forged.sig[0] ^= 0x01;
    let (status, body) = register(&app, &forged).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("bad_signature"));

    let (status, body) = lookup(&app, &peer_id, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["candidates"],
        json!([{ "kind": "udp", "addr": "10.0.0.1:5000", "seen_at_ms": 900 }]),
        "the refused registration must not replace the accepted one"
    );
}

#[tokio::test]
async fn an_unknown_peer_is_not_found() {
    let app = app();
    let identity = Identity::generate();

    let (status, body) = lookup(&app, &identity.public_hex(), ISSUED).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_peer"));
}

#[tokio::test]
async fn two_peers_do_not_clobber_each_other() {
    let app = app();
    let first = Identity::generate();
    let second = Identity::generate();

    let first_registration = Registration::sign(
        &first,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    let second_registration = Registration::sign(
        &second,
        vec![candidate(CandidateKind::Tcp, "10.0.0.2:6000")],
        ISSUED,
        TTL,
    );
    assert_eq!(
        register(&app, &first_registration).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        register(&app, &second_registration).await.0,
        StatusCode::NO_CONTENT
    );

    let (_, first_body) = lookup(&app, &first.public_hex(), ISSUED).await;
    let (_, second_body) = lookup(&app, &second.public_hex(), ISSUED).await;
    assert_eq!(
        first_body["candidates"],
        json!([{ "kind": "udp", "addr": "10.0.0.1:5000", "seen_at_ms": 900 }])
    );
    assert_eq!(
        second_body["candidates"],
        json!([{ "kind": "tcp", "addr": "10.0.0.2:6000", "seen_at_ms": 900 }])
    );
}

#[tokio::test]
async fn a_full_table_refuses_a_new_peer_but_an_existing_peer_can_refresh() {
    let broker = Broker::with_capacity(2);
    let app = broker.router();
    let first = Identity::generate();
    let second = Identity::generate();
    let third = Identity::generate();

    for identity in [&first, &second] {
        let registration = Registration::sign(identity, Vec::new(), ISSUED, TTL);
        assert_eq!(
            register(&app, &registration).await.0,
            StatusCode::NO_CONTENT
        );
    }

    let third_registration = Registration::sign(&third, Vec::new(), ISSUED, TTL);
    let (status, body) = register(&app, &third_registration).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "the table's cap must refuse a new peer"
    );
    assert_eq!(body["error"], json!("table_full"));

    // An upsert of an admitted peer does not need a new slot, so a full
    // table can still be kept fresh.
    let refreshed = Registration::sign(&first, Vec::new(), ISSUED + 1, TTL);
    assert_eq!(
        register(&app, &refreshed).await.0,
        StatusCode::NO_CONTENT,
        "a full table must not refuse a refresh of an existing peer"
    );
    assert_eq!(
        broker.table.lock().expect("the table").len(),
        2,
        "the refused registration must not have grown the table"
    );
    let (status, _) = lookup(&app, &third.public_hex(), ISSUED).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the refused peer is absent");
}

#[tokio::test]
async fn an_expired_registration_is_swept_when_a_new_one_is_inserted() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let expired = Identity::generate();
    let fresh = Identity::generate();

    let expired_registration = Registration::sign(&expired, Vec::new(), ISSUED, 500);
    assert_eq!(
        register(&app, &expired_registration).await.0,
        StatusCode::NO_CONTENT
    );
    // Five seconds after RECEIPT the first registration is far past its 500 ms ttl. The broker's
    // clock is what moves; the fresh peer's own stamp is deliberately later and irrelevant.
    clock.store(ISSUED + 5_000, std::sync::atomic::Ordering::SeqCst);
    let fresh_registration = Registration::sign(&fresh, Vec::new(), ISSUED + 5_000, TTL);
    assert_eq!(
        register(&app, &fresh_registration).await.0,
        StatusCode::NO_CONTENT
    );

    assert!(
        broker
            .table
            .lock()
            .expect("the table")
            .get(&expired.public_hex())
            .is_none(),
        "the sweep on insert must remove the expired entry, not hide it"
    );
    let (status, _) = lookup(&app, &expired.public_hex(), ISSUED + 5_000).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_expired_registration_is_swept_by_a_lookup() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let expired = Identity::generate();
    let live = Identity::generate();

    let expired_registration = Registration::sign(&expired, Vec::new(), ISSUED, 100);
    assert_eq!(
        register(&app, &expired_registration).await.0,
        StatusCode::NO_CONTENT
    );
    let live_registration = Registration::sign(&live, Vec::new(), ISSUED, TTL);
    assert_eq!(
        register(&app, &live_registration).await.0,
        StatusCode::NO_CONTENT
    );

    clock.store(ISSUED + 101, std::sync::atomic::Ordering::SeqCst);
    let (status, _) = lookup(&app, &live.public_hex(), ISSUED + 101).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        broker
            .table
            .lock()
            .expect("the table")
            .get(&expired.public_hex())
            .is_none(),
        "a lookup must sweep what its clock says is expired"
    );
}

#[tokio::test]
async fn a_peer_id_that_is_not_64_lowercase_hex_is_400() {
    let app = app();
    let identity = Identity::generate();
    let canonical = identity.public_hex();
    let uppercase = canonical.to_ascii_uppercase();
    let too_long = format!("{canonical}0");

    // The body is checked before its signature, so a case variant cannot
    // become a second table key under the same key.
    let mut registration = Registration::sign(&identity, Vec::new(), ISSUED, TTL);
    registration.peer_id = uppercase.clone();
    let (status, body) = register(&app, &registration).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an uppercase peer id is malformed, not an unknown peer"
    );
    assert_eq!(body["error"], json!("malformed_peer_id"));

    for candidate in [
        uppercase.as_str(),
        &canonical[..63],
        too_long.as_str(),
        "not-a-key",
    ] {
        let (status, body) = lookup(&app, candidate, ISSUED).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{candidate:?} must be a malformed peer id"
        );
        assert_eq!(body["error"], json!("malformed_peer_id"));
    }

    let requester = Identity::generate();
    let request = ConnectRequest::sign(&requester, uppercase.clone(), "relay-session", ISSUED, TTL);
    assert_eq!(
        leave_request(&app, &request).await.0,
        StatusCode::BAD_REQUEST,
        "a connect request addressed to a non-canonical id is malformed"
    );
    assert_eq!(
        take_requests_as(&app, &requester, &uppercase, ISSUED)
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "an inbox poll for a non-canonical id is malformed"
    );
}

#[tokio::test]
async fn a_malformed_body_is_400() {
    let app = app();

    let broken = Request::builder()
        .method("POST")
        .uri("/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .expect("the request builds");
    assert_eq!(
        send(app.clone(), broken).await.0,
        StatusCode::BAD_REQUEST,
        "invalid JSON is a malformed body"
    );

    assert_eq!(
        send(app.clone(), register_raw(&json!({ "peer_id": "half" })))
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "a body missing the registration's fields is malformed"
    );

    let identity = Identity::generate();
    let mut bad_peer_id = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    bad_peer_id.peer_id = "not-a-key".to_owned();
    assert_eq!(
        register(&app, &bad_peer_id).await.0,
        StatusCode::BAD_REQUEST,
        "a peer id that is not a public key cannot be verified"
    );

    let mut bad_signature_length = Registration::sign(
        &identity,
        vec![candidate(CandidateKind::Udp, "10.0.0.1:5000")],
        ISSUED,
        TTL,
    );
    bad_signature_length.sig.truncate(63);
    assert_eq!(
        register(&app, &bad_signature_length).await.0,
        StatusCode::BAD_REQUEST,
        "a signature of the wrong length is malformed, not a valid signature"
    );
}

#[tokio::test]
async fn a_lookup_without_a_clock_is_400() {
    let app = app();
    let identity = Identity::generate();

    let (status, _) = send(app, lookup_without_clock(&identity.public_hex())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_connect_request_is_delivered_once_and_removed() {
    let (broker, _clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let requester = Identity::generate();
    let request = ConnectRequest::sign(&requester, &target_id, "relay-session", ISSUED, TTL);

    let (status, _) = leave_request(&app, &request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"],
        json!([serde_json::to_value(&request).expect("a request is JSON")]),
        "the target takes exactly the request that was left"
    );

    let (status, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"],
        json!([]),
        "the inbox is one-shot, not a mailbox"
    );
}

#[tokio::test]
async fn a_connect_request_past_its_ttl_is_dropped() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let requester = Identity::generate();

    let fresh = ConnectRequest::sign(&requester, &target_id, "fresh", ISSUED, 500);
    assert_eq!(leave_request(&app, &fresh).await.0, StatusCode::NO_CONTENT);
    clock.store(ISSUED + 500, std::sync::atomic::Ordering::SeqCst);
    let (_, body) = take_requests(&app, &target, ISSUED + 500).await;
    assert_eq!(
        body["requests"],
        json!([serde_json::to_value(&fresh).expect("a request is JSON")]),
        "exactly at the ttl is still fresh"
    );

    let expired = ConnectRequest::sign(&requester, &target_id, "expired", ISSUED, 500);
    assert_eq!(
        leave_request(&app, &expired).await.0,
        StatusCode::NO_CONTENT
    );
    // THE TTL RUNS FROM RECEIPT, not from the signed stamp: the note was accepted at +500, so it is
    // stale one millisecond past +1,000 — not at +501, which is only one millisecond of inbox life.
    clock.store(ISSUED + 1_001, std::sync::atomic::Ordering::SeqCst);
    let (status, body) = take_requests(&app, &target, ISSUED + 1_001).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"],
        json!([]),
        "a request past its ttl measured from receipt is dropped, not returned"
    );

    clock.store(ISSUED, std::sync::atomic::Ordering::SeqCst);
    let (_, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(
        body["requests"],
        json!([]),
        "the expired request was removed, not hidden until later"
    );
}

/// A poll for an expired target answers 404, but it still sweeps that target's queue: otherwise
/// the notes stay counted until their own ttl, and the "poll sweeps every target" claim is false for
/// the one target that matters most — the one that will never poll again.
#[tokio::test]
async fn a_poll_for_an_expired_target_sweeps_its_notes() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let target_identity = Identity::generate();
    let target = register_empty(&app, &target_identity).await;
    let requester = Identity::generate();
    let note = ConnectRequest::sign(&requester, &target, "leaked", ISSUED, 30_000);
    assert_eq!(leave_request(&app, &note).await.0, StatusCode::NO_CONTENT);

    // The registration's ttl has passed; the note's has not.
    clock.store(ISSUED + TTL + 1, std::sync::atomic::Ordering::SeqCst);
    let (status, _) = take_requests(&app, &target_identity, ISSUED + TTL + 1).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        broker
            .inbox
            .lock()
            .expect("the inbox")
            .get(&target)
            .is_none(),
        "the 404 must not leave an expired target's queue pinned"
    );
}

/// **EXPIRED NOTES MUST NOT KEEP THE INBOX FULL.** A note left to a target that never polls again
/// would otherwise count against both caps until the broker restarts — and registration is cheap,
/// so 4096 such notes are a permanent `429 inbox_full` for every peer. The sweep runs on insert and
/// on poll, over EVERY target's queue, not just the one being touched.
#[tokio::test]
async fn expired_notes_in_other_targets_are_swept() {
    let (broker, clock) = clocked(ISSUED);
    let broker = Broker {
        max_requests_per_target: 1,
        max_queued_requests: 2,
        ..broker
    };
    let app = broker.router();
    let first = register_empty(&app, &Identity::generate()).await;
    let second = register_empty(&app, &Identity::generate()).await;
    let third = register_empty(&app, &Identity::generate()).await;
    let requester = Identity::generate();

    for target in [&first, &second] {
        let note = ConnectRequest::sign(&requester, target, "expired", ISSUED, 0);
        assert_eq!(leave_request(&app, &note).await.0, StatusCode::NO_CONTENT);
    }
    // Both notes are past their zero ttl one millisecond later, but neither target is polled.
    clock.store(ISSUED + 1, std::sync::atomic::Ordering::SeqCst);
    let note = ConnectRequest::sign(&requester, &third, "live", ISSUED, TTL);
    assert_eq!(
        leave_request(&app, &note).await.0,
        StatusCode::NO_CONTENT,
        "an expired note must not count against the cap"
    );
}

/// A PUBLIC KEY IS NOT A CREDENTIAL: the inbox belongs to the peer that can sign for it, and a
/// stranger naming the key must neither read the queue nor drain it.
#[tokio::test]
async fn a_stranger_cannot_take_another_peers_inbox() {
    let (broker, _clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let requester = Identity::generate();
    let note = ConnectRequest::sign(&requester, &target_id, "relay-session", ISSUED, TTL);
    assert_eq!(leave_request(&app, &note).await.0, StatusCode::NO_CONTENT);

    let stranger = Identity::generate();
    let (status, body) = take_requests_as(&app, &stranger, &target_id, ISSUED).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], json!("unauthorized"));

    // And the queue it tried to take is still there for its owner.
    let (status, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"].as_array().map(Vec::len),
        Some(1),
        "the refused poll drained nothing"
    );
}

/// The signature covers the stamp, so an old poll cannot be replayed outside the window.
#[tokio::test]
async fn a_poll_signed_for_another_time_is_refused() {
    let (broker, clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    // The longest registration the broker allows, so the clock can move past the poll window
    // without the registration itself expiring first (a 404 would answer before the signature).
    let registration = Registration::sign(&target, Vec::new(), ISSUED, MAX_REGISTRATION_TTL_MS);
    assert_eq!(
        register(&app, &registration).await.0,
        StatusCode::NO_CONTENT
    );
    let stale = take_requests_request(&target, &target.public_hex(), ISSUED);
    clock.store(
        ISSUED + POLL_SKEW_MS + 1,
        std::sync::atomic::Ordering::SeqCst,
    );
    let (status, body) = send(app, stale).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], json!("unauthorized"));
}

/// A CONNECT REQUEST'S TTL IS THE PEER'S NUMBER, and the broker bounds it the same way it bounds a
/// registration's: a signed `u64::MAX` would wait in the inbox for ever.
#[tokio::test]
async fn a_connect_request_ttl_above_the_ceiling_is_refused() {
    let (broker, _clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let requester = Identity::generate();
    let too_long =
        ConnectRequest::sign(&requester, &target_id, "s", ISSUED, MAX_REQUEST_TTL_MS + 1);
    let (status, body) = leave_request(&app, &too_long).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("ttl_too_long"));
    let (status, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"],
        json!([]),
        "a refused request must not be queued"
    );
}

/// THE INBOX IS BOUNDED: a fresh identity can mint a key and fill a target's queue faster than it
/// polls, and an unbounded queue is memory an unauthenticated caller controls.
#[tokio::test]
async fn a_targets_inbox_is_capped_and_a_poll_reopens_it() {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(ISSUED));
    let reader = Arc::clone(&clock);
    let broker = Broker {
        max_requests_per_target: 2,
        max_queued_requests: 8,
        clock: Arc::new(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
        ..Broker::default()
    };
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let requester = Identity::generate();
    for session in ["one", "two"] {
        let req = ConnectRequest::sign(&requester, &target_id, session, ISSUED, TTL);
        assert_eq!(leave_request(&app, &req).await.0, StatusCode::NO_CONTENT);
    }
    let third = ConnectRequest::sign(&requester, &target_id, "three", ISSUED, TTL);
    let (status, body) = leave_request(&app, &third).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("inbox_full"));
    assert!(
        body["detail"].as_str().unwrap_or_default().contains('2'),
        "the refusal names the per-target cap: {body}"
    );

    let (_, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(
        body["requests"].as_array().map(Vec::len),
        Some(2),
        "the refused request was not queued"
    );
    // The queue is drained; the cap is a LIVE limit, not a permanent refusal.
    assert_eq!(leave_request(&app, &third).await.0, StatusCode::NO_CONTENT);
}

/// A per-target cap alone is not a memory bound when an attacker can register many targets: the
/// broker holds a TOTAL too.
#[tokio::test]
async fn the_global_inbox_cap_bounds_every_target() {
    let broker = Broker::with_inbox_capacity(8, 3);
    let app = broker.router();
    let first = Identity::generate();
    let first_id = register_empty(&app, &first).await;
    let second = Identity::generate();
    let second_id = register_empty(&app, &second).await;
    let requester = Identity::generate();
    for (target, session) in [(&first_id, "a"), (&first_id, "b"), (&second_id, "c")] {
        let req = ConnectRequest::sign(&requester, target, session, ISSUED, TTL);
        assert_eq!(leave_request(&app, &req).await.0, StatusCode::NO_CONTENT);
    }
    let one_more = ConnectRequest::sign(&requester, &second_id, "d", ISSUED, TTL);
    let (status, body) = leave_request(&app, &one_more).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("inbox_full"));
    assert!(
        body["detail"].as_str().unwrap_or_default().contains('3'),
        "the refusal names the total cap: {body}"
    );
}

#[tokio::test]
async fn a_bad_request_signature_is_403_and_does_not_consume_another_request() {
    let (broker, _clock) = clocked(ISSUED);
    let app = broker.router();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;
    let honest = Identity::generate();
    let good = ConnectRequest::sign(&honest, &target_id, "honest", ISSUED, TTL);
    assert_eq!(leave_request(&app, &good).await.0, StatusCode::NO_CONTENT);

    let forger = Identity::generate();
    let mut forged = ConnectRequest::sign(&forger, &target_id, "forged", ISSUED, TTL);
    forged.sig[0] ^= 0x01;
    let (status, body) = leave_request(&app, &forged).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("bad_signature"));

    let (status, body) = take_requests(&app, &target, ISSUED).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["requests"],
        json!([serde_json::to_value(&good).expect("a request is JSON")]),
        "the refused request must not consume the one already waiting"
    );
}

#[tokio::test]
async fn a_request_for_a_peer_that_never_registered_is_404() {
    let app = app();
    let stranger = Identity::generate().public_hex();
    let requester = Identity::generate();
    let request = ConnectRequest::sign(&requester, &stranger, "relay-session", ISSUED, TTL);

    let (status, body) = leave_request(&app, &request).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_peer"));

    let (status, body) = take_requests_as(&app, &requester, &stranger, ISSUED).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_peer"));
}

#[tokio::test]
async fn a_malformed_connect_request_is_400() {
    let app = app();
    let target = Identity::generate();
    let target_id = register_empty(&app, &target).await;

    let broken = Request::builder()
        .method("POST")
        .uri(format!("/request/{target_id}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .expect("the request builds");
    assert_eq!(
        send(app.clone(), broken).await.0,
        StatusCode::BAD_REQUEST,
        "invalid JSON is a malformed body"
    );

    let incomplete = Request::builder()
        .method("POST")
        .uri(format!("/request/{target_id}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "requester_id": "half" }).to_string()))
        .expect("the request builds");
    assert_eq!(
        send(app.clone(), incomplete).await.0,
        StatusCode::BAD_REQUEST,
        "a body missing the request's fields is malformed"
    );

    let requester = Identity::generate();
    let mut bad_requester =
        ConnectRequest::sign(&requester, &target_id, "relay-session", ISSUED, TTL);
    bad_requester.requester_id = "not-a-key".to_owned();
    assert_eq!(
        leave_request(&app, &bad_requester).await.0,
        StatusCode::BAD_REQUEST,
        "a requester id that is not a public key cannot be verified"
    );

    let mut bad_signature_length =
        ConnectRequest::sign(&requester, &target_id, "relay-session", ISSUED, TTL);
    bad_signature_length.sig.truncate(63);
    assert_eq!(
        leave_request(&app, &bad_signature_length).await.0,
        StatusCode::BAD_REQUEST,
        "a signature of the wrong length is malformed, not a valid signature"
    );

    let without_clock = Request::builder()
        .method("GET")
        .uri(format!("/requests/{target_id}"))
        .body(Body::empty())
        .expect("the request builds");
    assert_eq!(
        send(app.clone(), without_clock).await.0,
        StatusCode::BAD_REQUEST,
        "a request poll without the caller's clock is malformed"
    );

    let elsewhere = Identity::generate().public_hex();
    let addressed_elsewhere =
        ConnectRequest::sign(&requester, &elsewhere, "relay-session", ISSUED, TTL);
    let mismatched = Request::builder()
        .method("POST")
        .uri(format!("/request/{target_id}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&addressed_elsewhere).expect("a request is JSON"),
        ))
        .expect("the request builds");
    assert_eq!(
        send(app, mismatched).await.0,
        StatusCode::BAD_REQUEST,
        "one note cannot name a target other than the path"
    );
}

#[tokio::test]
async fn the_broker_has_no_tool_route() {
    let app = app();

    for path in ["/tool/echo", "/tools", "/payload", "/invoke"] {
        let get_request = Request::builder()
            .method("GET")
            .uri(path)
            .body(Body::empty())
            .expect("the request builds");
        let (status, _) = send(app.clone(), get_request).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "GET {path} must not reach a tool"
        );

        let post_request = Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "tool": "echo" }).to_string()))
            .expect("the request builds");
        let (status, _) = send(app.clone(), post_request).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "POST {path} must not carry a payload"
        );
    }
}

#[test]
fn loopback_private_link_local_unique_local_and_tailnet_addresses_are_local() {
    for ip in [
        "127.0.0.1",
        "::1",
        "10.1.2.3",
        "192.168.1.5",
        "172.16.0.1",
        "169.254.0.1",
        "100.100.1.2",
        "fd7a:115c:a1e0::1",
        "fe80::1",
    ] {
        let ip: IpAddr = ip.parse().expect("a test address parses");
        assert!(is_local_address(ip), "{ip} is inside the local boundary");
    }
}

#[test]
fn wildcard_multicast_documentation_and_public_addresses_are_not_local() {
    for ip in [
        "0.0.0.0",
        "::",
        "224.0.0.1",
        "ff02::1",
        "192.0.2.1",
        "2001:db8::1",
        "8.8.8.8",
    ] {
        let ip: IpAddr = ip.parse().expect("a test address parses");
        assert!(!is_local_address(ip), "{ip} is outside the local boundary");
    }
}

/// **`/health` IS LIVENESS, NOT THE TABLE.** It answers the same three members with an
/// empty table or a full one: no peer id, no registration count, no version of what the
/// broker holds. The registered peer below is what the answer must not name.
#[tokio::test]
async fn the_broker_health_route_never_names_a_peer_or_a_count() {
    let app = app();
    let peer_id = register_empty(&app, &Identity::generate()).await;

    let request = Request::builder()
        .method("GET")
        .uri("/health")
        .body(Body::empty())
        .expect("the request builds");
    let response = app.oneshot(request).await.expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body is readable");
    let answer: Value = serde_json::from_slice(&bytes).expect("the body is JSON");

    assert_eq!(
        answer,
        json!({ "v": 1, "service": "summrise-broker", "status": "ok" })
    );
    assert_eq!(
        answer.as_object().expect("an object").len(),
        3,
        "exactly v, service and status - no count member"
    );
    let text = String::from_utf8(bytes.to_vec()).expect("the body is UTF-8");
    assert!(!text.contains(&peer_id), "the answer names no peer: {text}");
    assert!(
        !text.contains("registration"),
        "the answer says nothing about the table: {text}"
    );
}
