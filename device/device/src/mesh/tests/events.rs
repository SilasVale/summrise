//! S3b: the mesh journal follow (`events.follow`) on the node, end to end.
//!
//! The scoped gate fixture: only A (entry/dialer) and B (target) plus the broker/relay — no
//! console process anywhere. A opens B's journal follow over the mesh, reads the node wire
//! (`hello`, optional `reset`, verbatim journal `row`s, `heartbeat`), and B's audit log holds
//! exactly one `journal.read` begin/end pair for the whole follow. A grant that does not cover
//! `journal.read` is refused before any row, with the refused pair only; a cursor past the end
//! and a device with no journal are refused the same way.

use super::*;

use base64::Engine as _;
use summrise_bus::Bus;
use summrise_mesh::{ChannelRecvHalf, ChannelSendHalf};
use summrise_protocol::{EntryCall, EntryStreamFrame, StreamKind, ENTRY_OP_STREAM_REQUEST};

use crate::entry::events::wire::{self, FollowReset, NodeMessage};

/// One closed `stream.request` body for B's journal follow, as the hub entry assembles it (the
/// http ten fields plus `cursor`).
fn events_call(caller: &str, target: &str, cursor: u64) -> EntryCall {
    let _ = target;
    EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": "events.follow",
            "path": "/events",
            "query": Value::Null,
            "headers": {},
            "body_b64": Value::Null,
            "assertion": "stream-fixture-assertion",
            "entry_device": caller,
            "request_id": "0123456789abcdef0123456789abcdef",
            "cursor": cursor,
        }),
    )
}

/// Wait until B's audit log holds `ends` end lines for `tool`.
async fn wait_for_audit_end(config: &Config, tool: &str, ends: usize) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let lines = audit_lines(config);
        let ids: Vec<u64> = lines
            .iter()
            .filter(|line| line["tool"] == tool && line["event"] == "begin")
            .filter_map(|line| line["id"].as_u64())
            .collect();
        let ends_now = lines
            .iter()
            .filter(|line| line["event"] == "end")
            .filter(|line| line["id"].as_u64().is_some_and(|id| ids.contains(&id)))
            .count();
        if ends_now >= ends {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the {tool} audit end never landed: {lines:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The `journal.read` audit halves in one device's log: (begins, ends, denied begins).
fn audit_halves(config: &Config) -> (usize, usize, usize) {
    let lines = audit_lines(config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "journal.read" && line["event"] == "begin")
        .collect();
    let ids: Vec<u64> = begins
        .iter()
        .filter_map(|line| line["id"].as_u64())
        .collect();
    let ends = lines
        .iter()
        .filter(|line| line["event"] == "end")
        .filter(|line| line["id"].as_u64().is_some_and(|id| ids.contains(&id)))
        .count();
    let denied = begins
        .iter()
        .filter(|line| line["decision"] == "deny")
        .count();
    (begins.len(), ends, denied)
}

/// The first `journal.read` end line: the paired `end` row carries only the call id, so the
/// rows are joined by the ids of this tool's `begin` lines.
fn journal_end(config: &Config) -> Value {
    let lines = audit_lines(config);
    let ids: Vec<u64> = lines
        .iter()
        .filter(|line| line["tool"] == "journal.read" && line["event"] == "begin")
        .filter_map(|line| line["id"].as_u64())
        .collect();
    lines
        .into_iter()
        .find(|line| {
            line["event"] == "end" && line["id"].as_u64().is_some_and(|id| ids.contains(&id))
        })
        .expect("the journal.read end line")
}

/// After a pre-open refusal or a terminal stream error the target writes no further chunk or
/// End frame: it keeps the channel until the client closes it. Assert nothing but a possibly
/// queued heartbeat follows within a short window.
async fn assert_quiet_after(reader: &mut Reader) {
    loop {
        match reader.next_within(Duration::from_millis(300)).await {
            None => return,
            Some(Read::Message(NodeMessage::Heartbeat)) => continue,
            other => panic!("nothing should follow the refusal/error, got {other:?}"),
        }
    }
}

/// What one read from the follow's read half delivered.
#[derive(Debug, PartialEq)]
enum Read {
    /// One decoded node-wire message.
    Message(NodeMessage),
    /// A `Kind::Stream` `error` frame carrying the closed code.
    Error(String),
    /// A `Kind::Stream` `end` frame.
    End,
    /// A `Kind::Res` refusal before any chunk, with its message.
    Refused(String),
    /// The channel closed without a terminal frame.
    Closed,
}

/// The read half of one opened follow: raw frames, so the tests see the exact wire kinds.
struct Reader {
    /// Kept alive: dropping it half-closes the channel and ends the target's producer.
    _send: ChannelSendHalf,
    recv: ChannelRecvHalf,
}

impl Reader {
    fn from(dialed: super::super::DialedStream) -> Reader {
        Reader {
            _send: dialed.send,
            recv: dialed.recv,
        }
    }

    async fn next_within(&mut self, wait: Duration) -> Option<Read> {
        let frame = match timeout(wait, self.recv.recv_frame()).await {
            Err(_) => return None,
            Ok(Err(_)) => return Some(Read::Closed),
            Ok(Ok(frame)) => frame,
        };
        match frame.kind {
            Kind::Stream => {
                let parsed = frame
                    .payload
                    .get("entry_stream")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<EntryStreamFrame>(value).ok())
                    .expect("a well-formed entry_stream frame");
                Some(match parsed.kind {
                    StreamKind::Chunk => {
                        let bytes = crate::mcp::BASE64
                            .decode(parsed.body_b64.expect("a chunk carries body_b64"))
                            .expect("base64 chunk bytes");
                        Read::Message(
                            wire::parse_node_message(&bytes).expect("a node-wire message"),
                        )
                    }
                    StreamKind::End => Read::End,
                    StreamKind::Error => Read::Error(parsed.code.unwrap_or_default()),
                })
            }
            Kind::Res => Some(Read::Refused(
                frame
                    .payload
                    .pointer("/error/error/message")
                    .or_else(|| frame.payload.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            )),
            other => panic!("an unexpected mesh frame kind: {other:?}"),
        }
    }

    async fn next(&mut self) -> Read {
        self.next_within(PATIENCE)
            .await
            .expect("the follow went quiet past the test's patience")
    }

    /// The next message that is not a quiet-follow heartbeat.
    async fn event(&mut self) -> Read {
        loop {
            match self.next().await {
                Read::Message(NodeMessage::Heartbeat) => continue,
                other => return other,
            }
        }
    }

    /// Wait for one heartbeat, failing on anything else.
    async fn heartbeat(&mut self) -> Duration {
        let started = tokio::time::Instant::now();
        match self.next().await {
            Read::Message(NodeMessage::Heartbeat) => started.elapsed(),
            other => panic!("expected a heartbeat, got {other:?}"),
        }
    }
}

/// A dialer joined to a serving target with a journal, and a route binding the target.
struct EventFixture {
    dialer_device: Device,
    target: Device,
    bus: Arc<Bus>,
    dialer: Dialer,
    route: RouteGrantEnvelope,
    route_seq: u64,
    serving: JoinHandle<Result<(), MeshError>>,
}

impl EventFixture {
    async fn start(label: &str) -> EventFixture {
        Self::start_with_budget(label, 0).await
    }

    /// `max_bytes == 0` uses the default retention budget; a positive value opens a small record
    /// so the tests can prune rows and earn a reset.
    async fn start_with_budget(label: &str, max_bytes: u64) -> EventFixture {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, mut target) = ordered(
            device(&format!("{label}-a"), &broker, Some(relay)),
            device(&format!("{label}-b"), &broker, Some(relay)),
        );
        target.link.route = true;
        // The journal must exist before the serving task clones the server: the serving task
        // holds the clone it was spawned with.
        let bus = Arc::new(if max_bytes == 0 {
            Bus::open(&target.config.data).expect("the target's journal opens")
        } else {
            Bus::open_with(&target.config.data, 0, max_bytes).expect("a small journal opens")
        });
        target.server = target.server.clone().with_bus(Some(Arc::clone(&bus)));
        let serving = start_serving(&target).await;
        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
        EventFixture {
            dialer_device,
            target,
            bus,
            dialer,
            route,
            route_seq: 0,
            serving,
        }
    }

    fn publish(&self, n: usize) {
        for index in 1..=n {
            self.bus
                .publish(
                    "session.opened",
                    json!({ "label": format!("row-{index}"), "n": index }),
                )
                .expect("a journal row");
        }
    }

    async fn open_grant(&mut self, cursor: u64, tools: &[&str]) -> Reader {
        // Each dial spends a fresh one-shot route id: a test that reconnects re-dials.
        self.route_seq += 1;
        let mut grant_route = self.route.route_grant.clone();
        grant_route.id = format!("{:016x}", 0x5b00_0000u64 + self.route_seq);
        grant_route.issued_at_ms = now_ms();
        grant_route.expires_at_ms = now_ms() + 30_000;
        let signature = signing().sign(grant_route.canonical_message().as_bytes());
        let route = RouteGrantEnvelope {
            route_grant: grant_route,
            signature: hex(&signature.to_bytes()),
        };
        let grant = grant_for(&self.target.peer_id(), tools, now_ms() as u64 + 60_000);
        let dialed = timeout(
            PATIENCE,
            self.dialer.dial_stream(
                &route,
                &signing().verifying_key(),
                events_call(
                    &self.dialer_device.peer_id(),
                    &self.target.peer_id(),
                    cursor,
                ),
                grant,
                "journal.read",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the stream opens");
        Reader::from(dialed)
    }
}

/// Match a `hello` while ignoring the journal bounds the fixture's own publish calls determine.
fn expect_hello(read: Read, device: &str, start: u64) {
    match read {
        Read::Message(NodeMessage::Hello {
            device: got_device,
            start_seq,
            ..
        }) => {
            assert_eq!(got_device, device, "the hello names the target");
            assert_eq!(
                start_seq, start,
                "the hello names the follow's first sequence"
            );
        }
        other => panic!("expected hello, got {other:?}"),
    }
}

/// Match a row on its sequence and payload; its timestamp is the bus's clock.
fn expect_row(read: Read, seq: u64) {
    match read {
        Read::Message(NodeMessage::Row(envelope)) => {
            assert_eq!(envelope.seq, seq, "rows arrive in sequence");
            assert_eq!(envelope.kind, "session.opened");
            assert_eq!(envelope.payload["n"], seq);
        }
        other => panic!("expected row {seq}, got {other:?}"),
    }
}

/// **A FOLLOW REPLAYS THE TAIL, THEN STREAMS LIVE, HEARTBEATS WHILE QUIET, UNDER ONE PAIR.**
#[tokio::test]
async fn a_follow_replays_the_tail_then_streams_live_under_one_journal_read_pair() {
    let mut fixture = EventFixture::start("events-tail").await;
    fixture.publish(3);

    let mut reader = fixture.open_grant(0, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 1);
    expect_row(reader.event().await, 1);
    expect_row(reader.event().await, 2);
    expect_row(reader.event().await, 3);

    // A row published while the follow is open arrives live.
    fixture
        .bus
        .publish("session.opened", json!({ "n": 4, "label": "row-4" }))
        .expect("a live row");
    expect_row(reader.event().await, 4);

    // The follow is quiet: the node heartbeats rather than leaving the stream silent. (The
    // test build shrinks the 15 s production interval so this is a short wait.)
    let elapsed = reader.heartbeat().await;
    assert!(
        elapsed <= wire::NODE_HEARTBEAT * 4,
        "a quiet follow heartbeats promptly: {elapsed:?}"
    );

    // Closing the reader ends the follow: the target writes the pair's one end line.
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!(
        (begins, ends, denied),
        (1, 1, 0),
        "one allow pair: {:?}",
        audit_lines(&fixture.target.config)
    );
    let lines = audit_lines(&fixture.target.config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "journal.read" && line["event"] == "begin")
        .expect("the begin line");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["args"], "{\"cursor\":0}");
    assert_eq!(begin["transport"], "mesh");
    let end = journal_end(&fixture.target.config);
    assert_eq!(
        end["ok"], false,
        "a client disconnect is a failed end, not a clean one: {end}"
    );
    assert_eq!(end["error_kind"], "stream_closed");
    fixture.serving.abort();
}

/// **A RECONNECTING CURSOR REPLAYS FROM ITSELF.**
#[tokio::test]
async fn a_follow_replays_from_an_explicit_cursor() {
    let mut fixture = EventFixture::start("events-cursor").await;
    fixture.publish(5);

    let mut reader = fixture.open_grant(3, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 3);
    expect_row(reader.event().await, 3);
    expect_row(reader.event().await, 4);
    expect_row(reader.event().await, 5);
    fixture
        .bus
        .publish("session.opened", json!({ "n": 6, "label": "row-6" }))
        .expect("a live row");
    expect_row(reader.event().await, 6);
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;

    // Cursor one past the end: a clean wait for the next row (no reset, no rows yet).
    let mut reader = fixture.open_grant(7, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 7);
    fixture
        .bus
        .publish("session.opened", json!({ "n": 7, "label": "row-7" }))
        .expect("a live row");
    expect_row(reader.event().await, 7);
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 2).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!(
        (begins, ends, denied),
        (2, 2, 0),
        "one pair per admitted follow"
    );
    fixture.serving.abort();
}

/// **A CURSOR BELOW THE RETAINED WINDOW EARNS ONE RESET FOR THE LOST RANGE, THEN THE
/// SURVIVING ROWS.**
#[tokio::test]
async fn a_pruned_cursor_earns_one_reset_then_the_retained_rows() {
    let mut fixture = EventFixture::start_with_budget("events-reset", 4096).await;
    for index in 1..=60 {
        fixture
            .bus
            .publish(
                "session.opened",
                json!({ "n": index, "label": format!("row-{index}"), "pad": "x".repeat(64) }),
            )
            .expect("a journal row");
    }
    let oldest = fixture.bus.oldest_seq();
    let last = fixture.bus.last_seq();
    assert!(
        oldest > 1,
        "retention pruned the oldest rows: {oldest}..{last}"
    );

    let mut reader = fixture.open_grant(1, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), oldest);
    match reader.event().await {
        Read::Message(NodeMessage::Reset(reset)) => assert_eq!(
            reset,
            FollowReset {
                snapshot_seq: oldest - 1,
                lost_from: 1,
                lost_to: oldest - 1,
            }
        ),
        other => panic!("expected one reset before the retained rows, got {other:?}"),
    }
    for seq in oldest..=last {
        expect_row(reader.event().await, seq);
    }
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!((begins, ends, denied), (1, 1, 0));
    fixture.serving.abort();
}

/// **A REPLAY LONGER THAN THE BOUND STARTS AT `last + 1 - EVENT_REPLAY_MAX` WITH ONE RESET.**
#[tokio::test]
async fn a_replay_past_the_bound_resets_to_the_newest_window() {
    let mut fixture = EventFixture::start("events-replay-bound").await;
    fixture.publish(300);
    let start = 301 - wire::EVENT_REPLAY_MAX;

    let mut reader = fixture.open_grant(1, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), start);
    match reader.event().await {
        Read::Message(NodeMessage::Reset(reset)) => assert_eq!(
            reset,
            FollowReset {
                snapshot_seq: start - 1,
                lost_from: 1,
                lost_to: start - 1,
            }
        ),
        other => panic!("expected one reset before the bounded replay, got {other:?}"),
    }
    for seq in start..=300 {
        expect_row(reader.event().await, seq);
    }
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    fixture.serving.abort();
}

/// **A CURSOR PAST THE JOURNAL'S END IS REFUSED BEFORE ANY CHUNK, WITH ONE DENIED PAIR.**
#[tokio::test]
async fn a_cursor_ahead_is_refused_pre_open_with_one_denied_journal_read_pair() {
    let mut fixture = EventFixture::start("events-ahead").await;
    fixture.publish(2);

    let mut reader = fixture.open_grant(9, &["journal.read"]).await;
    match reader.next().await {
        Read::Refused(message) => assert!(message.contains("cursor"), "message: {message}"),
        other => panic!("expected a pre-open refusal, got {other:?}"),
    }
    // Nothing follows the refusal.
    assert_quiet_after(&mut reader).await;
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!(
        (begins, ends, denied),
        (1, 1, 1),
        "one denied pair, no allow begin"
    );
    let lines = audit_lines(&fixture.target.config);
    let begin = lines
        .iter()
        .find(|line| line["tool"] == "journal.read" && line["event"] == "begin")
        .expect("the denied begin");
    assert_eq!(begin["decision"], "deny");
    let end = journal_end(&fixture.target.config);
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "cursor_ahead");
    fixture.serving.abort();
}

/// **A GRANT THAT DOES NOT COVER `journal.read` IS REFUSED BEFORE ANY CHUNK.**
#[tokio::test]
async fn a_grant_not_covering_journal_read_is_refused_before_any_row() {
    let mut fixture = EventFixture::start("events-refused").await;
    fixture.publish(2);

    let mut reader = fixture.open_grant(0, &["state.get"]).await;
    assert!(
        matches!(reader.next().await, Read::Refused(_)),
        "the refusal rides the unary Res error shape"
    );
    assert_quiet_after(&mut reader).await;
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!(
        (begins, ends, denied),
        (1, 1, 1),
        "one denied pair under journal.read"
    );
    let end = journal_end(&fixture.target.config);
    assert_eq!(end["ok"], false);
    fixture.serving.abort();
}

/// **A DEVICE WITH NO JOURNAL REFUSES THE FOLLOW PRE-OPEN (ONE DENIED PAIR, NO CHUNK).**
#[tokio::test]
async fn a_follow_without_a_journal_is_refused_pre_open() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, mut target) = ordered(
        device("events-nojournal-a", &broker, Some(relay)),
        device("events-nojournal-b", &broker, Some(relay)),
    );
    target.link.route = true;
    // No `.with_bus(...)`: this target has no journal.
    let serving = start_serving(&target).await;
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
    let grant = grant_for(
        &target.peer_id(),
        &["journal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &signing().verifying_key(),
            events_call(&dialer_device.peer_id(), &target.peer_id(), 0),
            grant,
            "journal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the stream opens");
    let mut reader = Reader::from(dialed);
    match reader.next().await {
        Read::Refused(message) => assert!(message.contains("journal"), "message: {message}"),
        other => panic!("expected a pre-open refusal, got {other:?}"),
    }
    assert_quiet_after(&mut reader).await;
    wait_for_audit_end(&target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&target.config);
    assert_eq!((begins, ends, denied), (1, 1, 1));
    let end = journal_end(&target.config);
    assert_eq!(end["error_kind"], "journal_fault");
    serving.abort();
}

/// Pin one signed revocation snapshot naming `peers` into `pin` (the revocation tests' helper).
fn revoke_peer_at(pin: &crate::revocations::RevocationPin, peers: &[&str]) {
    let signer = signing();
    let workspace = "07".repeat(16);
    let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        1_000,
        peers,
        &"00".repeat(64),
    )
    .expect("a valid snapshot");
    snapshot.signature = hex(&signer
        .sign(snapshot.canonical_message().as_bytes())
        .to_bytes());
    pin.apply(&snapshot, &signer.verifying_key(), &workspace, 1)
        .expect("the snapshot applies");
}

/// **REVOKING THE PEER MID-FOLLOW ENDS IT WITH `revoked_peer`, NOT ANOTHER ROW.**
#[tokio::test]
async fn a_revoked_peer_stops_receiving_rows_and_the_pair_closes_revoked_peer() {
    let mut fixture = EventFixture::start("events-revoked").await;
    fixture.publish(1);
    let mut reader = fixture.open_grant(0, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 1);
    expect_row(reader.event().await, 1);

    revoke_peer_at(
        fixture.target.server.revocations(),
        &[&fixture.dialer_device.peer_id()],
    );
    fixture.publish(1);
    match reader.event().await {
        Read::Error(code) => assert_eq!(code, "revoked_peer"),
        other => panic!("expected a revoked_peer error, got {other:?}"),
    }
    // The producer stops sending; the audit end names the revocation.
    assert_quiet_after(&mut reader).await;
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!((begins, ends, denied), (1, 1, 0));
    let end = journal_end(&fixture.target.config);
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "revoked_peer");
    fixture.serving.abort();
}

/// **AN OVERSIZED ROW ENDS THE FOLLOW WITH `event_row_too_large`, NEVER A TRUNCATED ROW.**
#[tokio::test]
async fn a_row_over_the_limit_ends_the_follow_with_event_row_too_large() {
    let mut fixture = EventFixture::start("events-bigrow").await;
    fixture.publish(1);
    let big = "x".repeat(wire::EVENT_ROW_MAX_BYTES + 1024);
    fixture
        .bus
        .publish("session.opened", json!({ "label": "big", "pad": big }))
        .expect("a big row");

    let mut reader = fixture.open_grant(0, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 1);
    expect_row(reader.event().await, 1);
    match reader.event().await {
        Read::Error(code) => assert_eq!(code, "event_row_too_large"),
        other => panic!("expected event_row_too_large, got {other:?}"),
    }
    assert_quiet_after(&mut reader).await;
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.target.config);
    assert_eq!((begins, ends, denied), (1, 1, 0));
    let end = journal_end(&fixture.target.config);
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "event_row_too_large");
    fixture.serving.abort();
}

/// `hello` is always the first chunk even when the journal is empty, and the first live row
/// arrives without a reconnect.
#[tokio::test]
async fn an_empty_journal_still_opens_with_hello_and_streams_the_first_row_live() {
    let mut fixture = EventFixture::start("events-empty").await;
    let mut reader = fixture.open_grant(0, &["journal.read"]).await;
    expect_hello(reader.event().await, &fixture.target.peer_id(), 1);
    fixture
        .bus
        .publish("session.opened", json!({ "n": 1, "label": "row-1" }))
        .expect("the first row");
    expect_row(reader.event().await, 1);
    drop(reader);
    wait_for_audit_end(&fixture.target.config, "journal.read", 1).await;
    fixture.serving.abort();
}

/// The reset shape is pinned by the wire codec; this asserts the round-trip the hub relies on.
#[test]
fn reset_message_round_trips() {
    let reset = FollowReset {
        snapshot_seq: 11,
        lost_from: 5,
        lost_to: 11,
    };
    let text = serde_json::to_vec(&wire::reset_message(&reset)).expect("json");
    assert_eq!(
        wire::parse_node_message(&text),
        Ok(NodeMessage::Reset(reset))
    );
}

// ===========================================================================================
// S3b at the hub entry: a two-device, no-console fixture with the node's real follow target.
// ===========================================================================================
//
// A is the hub entry process (its own journal in-process, the entry door in front of it); B is
// a real node device serving `events.follow` over the mesh through the real broker and relay.
// The fleet list and the target's route are the only test-supplied facts; the credential, route
// check, dial, hello, ingress row, merge and SSE wire are the shipped code. No console process
// exists anywhere in the fixture.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use futures_util::StreamExt as _;
use summrise_console_page::StaticPage;
use summrise_protocol::principal::{Audience, Policy, PrincipalAssertion, Role};
use summrise_protocol::{AssertionEnvelope, ServiceName, ServiceRef, UriScheme, ASSERTION_VERSION};
use tower::ServiceExt as _;

use crate::entry::auth::{self, EntryAuth};
use crate::entry::browser::BelievedRoute;
use crate::entry::door::{self, DoorState};
use crate::entry::events::dial::RemoteFollow;
use crate::entry::events::fleet::{
    EventFleet, EventStream, EventTarget, EventViewer, FollowItem, FollowOpenError, LocalFollow,
};
use crate::entry::events::hub::{dial_follow, IngressSink, RemoteDial};
use crate::entry::events::{serve_viewer, FleetCursor};
use crate::entry::stream::{ViewerCaps, MAX_VIEWERS_TOTAL};
use crate::entry::upstream::fake::FakeControlPlane;

/// A fleet over the fixture: A's journal in-process and B through the shipped remote dial.
///
/// `online` is the presence the coordinator reads every refresh; `cut_after` arms a one-shot
/// mid-follow transport failure (the next follow delivers that many rows then fails), which
/// makes the supervisor retry the real dial from its resume cursor.
struct TestMeshFleet {
    self_device: String,
    bus: Arc<Bus>,
    remote: String,
    online: AtomicBool,
    cut_after: Arc<AtomicUsize>,
    remote_dial: RemoteDial,
    counter: AtomicU32,
    workspace: String,
    data: PathBuf,
    revocations: Arc<crate::revocations::RevocationPin>,
}

impl TestMeshFleet {
    /// A fresh one-shot route A→B each dial, signed by the fixture root the node pins.
    fn route(&self) -> RouteGrantEnvelope {
        let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let now = now_ms();
        let grant = RouteGrantV1 {
            v: 1,
            id: format!("{n:016x}"),
            workspace: self.workspace.clone(),
            caller: self.self_device.clone(),
            target: self.remote.clone(),
            service: ServiceRef::new(
                UriScheme::Mcp,
                ServiceName::parse("journal").expect("a service"),
            ),
            grant_epoch: u64::MAX,
            issued_at_ms: now,
            expires_at_ms: now + 30_000,
            candidates: vec![RouteCandidate::new(RouteCandidateKind::Tcp, "127.0.0.1:9")
                .expect("a loopback candidate")],
        };
        let signature = signing().sign(grant.canonical_message().as_bytes());
        RouteGrantEnvelope {
            route_grant: grant,
            signature: hex(&signature.to_bytes()),
        }
    }
}

#[axum::async_trait]
impl EventFleet for TestMeshFleet {
    fn targets(&self, _viewer: &EventViewer) -> Vec<EventTarget> {
        vec![
            EventTarget {
                device: self.self_device.clone(),
                online: true,
                is_self: true,
            },
            EventTarget {
                device: self.remote.clone(),
                online: self.online.load(Ordering::SeqCst),
                is_self: false,
            },
        ]
    }

    async fn open(
        &self,
        target: &EventTarget,
        viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError> {
        if target.is_self {
            return Ok(Box::new(LocalFollow::open(&self.bus, from_seq)?));
        }
        let route = BelievedRoute {
            grant: self.route(),
            certificate: None,
        };
        let follow = dial_follow(
            &self.remote_dial,
            &self.self_device,
            &self.remote,
            viewer,
            &route,
            from_seq,
            &IngressSink {
                data: &self.data,
                revocations: &self.revocations,
            },
        )
        .await?;
        Ok(Box::new(CuttingStream {
            inner: follow,
            cut_after: Arc::clone(&self.cut_after),
            fail_next: false,
        }))
    }
}

/// Wraps a real remote follow; when the fleet's shared `cut_after` is armed (N rows), it
/// forwards N more rows and then fails, simulating a mid-follow transport loss.
struct CuttingStream {
    inner: RemoteFollow,
    cut_after: Arc<AtomicUsize>,
    fail_next: bool,
}

#[axum::async_trait]
impl EventStream for CuttingStream {
    async fn next(&mut self) -> FollowItem {
        if self.fail_next {
            return FollowItem::Fail;
        }
        let item = self.inner.next().await;
        if matches!(item, FollowItem::Row(_)) {
            loop {
                let armed = self.cut_after.load(Ordering::SeqCst);
                if armed == 0 {
                    break;
                }
                if self
                    .cut_after
                    .compare_exchange(armed, armed - 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    if armed == 1 {
                        self.fail_next = true;
                    }
                    break;
                }
            }
        }
        item
    }
}

/// A two-device hub-entry fixture: A (hub entry, local journal) and B (node target with the
/// real `events.follow` producer), over a real broker and relay.
struct TwoDeviceEvents {
    a: Device,
    b: Device,
    bus_a: Arc<Bus>,
    bus_b: Arc<Bus>,
    serving_b: Option<JoinHandle<Result<(), MeshError>>>,
    fleet: Arc<TestMeshFleet>,
    door: DoorState,
    auth: Arc<EntryAuth>,
    root: SigningKey,
    workspace: String,
    _pin_guard: std::sync::MutexGuard<'static, ()>,
}

impl TwoDeviceEvents {
    async fn start(label: &str, workspace: &str) -> TwoDeviceEvents {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (a, mut b) = ordered(
            device(&format!("{label}-hub"), &broker, Some(relay)),
            device(&format!("{label}-node"), &broker, Some(relay)),
        );
        // B: the journal exists before the serving task clones the server, the target admits
        // routes and portable principals, and B serves its follow over the mesh.
        let bus_b = Arc::new(Bus::open(&b.config.data).expect("the node journal opens"));
        b.server = b
            .server
            .clone()
            .with_bus(Some(Arc::clone(&bus_b)))
            .with_c1_verify(true);
        b.link.route = true;
        let serving_b = Some(start_serving(&b).await);

        // The fixture pins the workspace the target admits assertions against. The guard
        // serialises with the other pin tests in this binary.
        let pin_guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(workspace, 1));

        // A: the hub entry's journal, identity and auth facts.
        let bus_a = Arc::new(Bus::open(&a.config.data).expect("the hub journal opens"));
        let root = signing();
        let sessions_dir = a.config.data.join("sessions");
        fs::create_dir_all(&sessions_dir).expect("the sessions directory");
        let sessions = crate::entry::sessions::EntrySessions::open(&sessions_dir)
            .expect("an empty session store");
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or(0)
        };
        let control: Arc<dyn crate::entry::upstream::ControlPlane> =
            Arc::new(FakeControlPlane::new());
        let auth = Arc::new(EntryAuth::new(
            sessions,
            control,
            Some(root.verifying_key()),
            None,
            None,
            0,
            Some((workspace.to_owned(), 1)),
            format!("page:{}", &a.peer_id()[..32]),
            Arc::new(vec!["localhost".to_owned()]),
            Arc::new(now),
        ));
        let mut link = crate::mesh::MeshLink::from_config(&a.config)
            .expect("the hub mesh facts")
            .expect("the hub names a broker");
        link.dial = true;
        let remote_dial = RemoteDial::from_link_for_test(&a.config, &auth, link)
            .expect("the hub remote dialer builds");
        let fleet = Arc::new(TestMeshFleet {
            self_device: a.peer_id(),
            bus: Arc::clone(&bus_a),
            remote: b.peer_id(),
            online: AtomicBool::new(true),
            cut_after: Arc::new(AtomicUsize::new(0)),
            remote_dial,
            counter: AtomicU32::new(0),
            workspace: workspace.to_owned(),
            data: a.config.data.clone(),
            revocations: crate::revocations::shared(&a.config.data),
        });
        let events: Arc<dyn EventFleet> = Arc::clone(&fleet) as Arc<dyn EventFleet>;
        let identity = crate::identity::load_or_mint(&a.config.data).expect("the hub identity");
        let door = DoorState {
            page: Arc::new(StaticPage::new("")),
            identity: Arc::new(identity),
            role: crate::config::Role::Hub,
            allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
            trusted_proxy: None,
            version: Arc::from("test"),
            started: std::time::Instant::now(),
            browser: None,
            mcp: None,
            auth: Some(Arc::clone(&auth)),
            audit: Arc::new(crate::mcp::Audit::new(&a.config.data)),
            audit_index: None,
            reads: None,
            control: None,
            feeds: Arc::new(door::StreamRegistry::default()),
            viewer_caps: Arc::new(ViewerCaps::new(MAX_VIEWERS_TOTAL)),
            terminal_streams: None,
            events: Some(events),
        };
        TwoDeviceEvents {
            a,
            b,
            bus_a,
            bus_b,
            serving_b,
            fleet,
            door,
            auth,
            root,
            workspace: workspace.to_owned(),
            _pin_guard: pin_guard,
        }
    }

    /// One fresh root-signed browser assertion cookie for this entry's holder key.
    fn cookie(&self) -> String {
        let now = now_ms();
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: self.workspace.clone(),
            principal: "00".repeat(16),
            role: Role::Operator,
            services: None,
            grant_epoch: 1,
            issued_at_ms: now,
            expires_at_ms: now + 300_000,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: self.auth.holder_hex(),
            allow_destructive: false,
            nonce: crate::entry::auth::random_hex(16),
        };
        let signature = self.root.sign(claims.canonical_message().as_bytes());
        let envelope = AssertionEnvelope {
            assertion: claims,
            signature: hex(&signature.to_bytes()),
        };
        format!(
            "{}={}",
            auth::ASSERTION_COOKIE,
            auth::encode_assertion(&envelope)
        )
    }

    /// One `GET /events` through the real hub entry door.
    async fn get_events(&self, cookie: &str, last_event_id: Option<&str>) -> Response {
        let mut builder = Request::builder()
            .uri("/events")
            .header("host", "localhost")
            .header("cookie", cookie);
        if let Some(id) = last_event_id {
            builder = builder.header("last-event-id", id);
        }
        let mut request = builder.body(Body::empty()).expect("a request");
        request
            .extensions_mut()
            .insert(ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                1234,
            ))));
        door::public_router(self.door.clone())
            .oneshot(request)
            .await
            .expect("the entry router")
    }

    /// One `entry_route` ingress row per remote dial attempt A wrote.
    fn ingress_rows(&self) -> Vec<Value> {
        audit_lines(&self.a.config)
            .into_iter()
            .filter(|line| line["kind"] == "entry_route")
            .collect()
    }

    fn peer_a(&self) -> String {
        self.a.peer_id()
    }

    fn peer_b(&self) -> String {
        self.b.peer_id()
    }
}

impl Drop for TwoDeviceEvents {
    fn drop(&mut self) {
        if let Some(serving) = self.serving_b.take() {
            serving.abort();
        }
    }
}

/// An incremental SSE reader for the entry's `/events` body: keep-alives skip, named frames
/// return with their parsed `id:` and `data:`.
struct Sse {
    body: axum::body::BodyDataStream,
    buf: String,
}

struct Frame {
    event: Option<String>,
    id: Option<String>,
    data: Option<String>,
}

impl Sse {
    fn new(response: Response) -> Sse {
        Sse {
            body: response.into_body().into_data_stream(),
            buf: String::new(),
        }
    }

    async fn next(&mut self, wait: Duration) -> Option<Frame> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(pos) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..pos + 2).collect();
                let block = block.trim_end_matches('\n');
                if block.is_empty() || block.starts_with(':') {
                    continue;
                }
                let mut frame = Frame {
                    event: None,
                    id: None,
                    data: None,
                };
                for line in block.lines() {
                    if let Some(rest) = line.strip_prefix("event: ") {
                        frame.event = Some(rest.to_owned());
                    } else if let Some(rest) = line.strip_prefix("id: ") {
                        frame.id = Some(rest.to_owned());
                    } else if let Some(rest) = line.strip_prefix("data: ") {
                        frame.data = Some(rest.to_owned());
                    }
                }
                return Some(frame);
            }
            match tokio::time::timeout_at(deadline, self.body.next()).await {
                Err(_) | Ok(None) | Ok(Some(Err(_))) => return None,
                Ok(Some(Ok(chunk))) => self
                    .buf
                    .push_str(std::str::from_utf8(&chunk).expect("SSE is UTF-8")),
            }
        }
    }

    async fn device(&mut self) -> Frame {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let frame = self
                .next(remaining)
                .await
                .unwrap_or_else(|| panic!("a device frame before the deadline"));
            match frame.event.as_deref() {
                Some("device") => return frame,
                Some("fault") => panic!("the feed faulted instead of continuing: {:?}", frame.data),
                _ => continue,
            }
        }
    }
}

fn frame_value(frame: &Frame) -> Value {
    serde_json::from_str(frame.data.as_deref().expect("data")).expect("JSON data")
}

fn frame_device_seq(frame: &Frame) -> (String, u64) {
    let value = frame_value(frame);
    (
        value["device_event"]["device"]
            .as_str()
            .expect("a device id")
            .to_owned(),
        value["device_event"]["event"]["seq"]
            .as_u64()
            .expect("a seq"),
    )
}

/// A `(device, seq)` list in a stable order, for comparing an interleaved merge.
fn sorted_pairs(mut pairs: Vec<(String, u64)>) -> Vec<(String, u64)> {
    pairs.sort();
    pairs
}

/// The paired `end` rows of one tool's pairs: an `end` row carries only the call id, so the
/// rows are joined by the ids of that tool's `begin` lines.
fn paired_ends(config: &Config, tool: &str) -> Vec<Value> {
    let lines = audit_lines(config);
    let ids: Vec<u64> = lines
        .iter()
        .filter(|line| line["tool"] == tool && line["event"] == "begin")
        .filter_map(|line| line["id"].as_u64())
        .collect();
    lines
        .into_iter()
        .filter(|line| {
            line["event"] == "end" && line["id"].as_u64().is_some_and(|id| ids.contains(&id))
        })
        .collect()
}

async fn wait_for_audit_begin(config: &Config, tool: &str, begins: usize) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let (seen, _, _) = audit_halves(config);
        if seen >= begins {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the {tool} audit begin never landed: {:?}",
            audit_lines(config)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// **THE HUB ENTRY MERGES ITS OWN JOURNAL WITH A REAL NODE'S `events.follow`: BOTH ARRIVE AS
/// `device` FRAMES, B's AUDIT HAS EXACTLY ONE `journal.read` PAIR, A's HAS EXACTLY ONE
/// `entry_route` ROW, AND A COMPOSITE-CURSOR RECONNECT REPLAYS THE MISSED ROWS ONCE.**
#[tokio::test]
async fn the_hub_entry_merges_its_own_and_a_real_node_journal_once_per_attempt() {
    let workspace = "ab".repeat(16);
    let fixture = TwoDeviceEvents::start("events-hub-merge", &workspace).await;
    let a = fixture.peer_a();
    let b = fixture.peer_b();
    assert_ne!(a, b, "two distinct devices");
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 1 }))
        .expect("a hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 1 }))
        .expect("a node row");

    let cookie = fixture.cookie();
    let answer = fixture.get_events(&cookie, None).await;
    assert_eq!(
        answer.status(),
        StatusCode::OK,
        "the hub entry serves /events"
    );
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    assert_eq!(
        snapshot.data.as_deref(),
        Some("{\"lines\":[],\"running\":[]}"),
        "the page's preserved snapshot shape"
    );

    // Both journals' first rows arrive as the page's device frames.
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let frame = sse.device().await;
        seen.push(frame_device_seq(&frame));
    }
    assert_eq!(
        sorted_pairs(seen),
        sorted_pairs(vec![(a.clone(), 1), (b.clone(), 1)])
    );

    // The follow is open: B has its one allow pair in flight; A has its one ingress row.
    wait_for_audit_begin(&fixture.b.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.b.config);
    assert_eq!(
        (begins, ends, denied),
        (1, 0, 0),
        "one open follow, one allow begin, no denied pair: {:?}",
        audit_lines(&fixture.b.config)
    );
    let begin = audit_lines(&fixture.b.config)
        .into_iter()
        .find(|line| line["tool"] == "journal.read" && line["event"] == "begin")
        .expect("the begin line");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["args"], "{\"cursor\":0}");
    assert_eq!(begin["transport"], "mesh");
    let ingress = fixture.ingress_rows();
    assert_eq!(
        ingress.len(),
        1,
        "one ingress row per dial attempt: {ingress:?}"
    );
    assert_eq!(ingress[0]["route"], "events.follow");
    assert_eq!(ingress[0]["target"], b.as_str());
    assert_eq!(ingress[0]["status"], 200);
    assert_eq!(ingress[0]["bytes"], 0);
    assert!(
        ingress[0]["trace"]
            .as_str()
            .is_some_and(|trace| trace.len() == 32),
        "the ingress trace is a 32-hex request id: {:?}",
        ingress[0]
    );
    assert!(
        !audit_lines(&fixture.a.config)
            .iter()
            .any(|line| line["tool"] == "journal.read"),
        "the hub entry's own journal is not a tool call"
    );

    // Live rows on both journals arrive while the same follow is open.
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 2 }))
        .expect("a live hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 2 }))
        .expect("a live node row");
    let mut live = Vec::new();
    while live.len() < 2 {
        live.push(frame_device_seq(&sse.device().await));
    }
    assert_eq!(
        sorted_pairs(live),
        sorted_pairs(vec![(a.clone(), 2), (b.clone(), 2)])
    );
    // Disconnect: the node's follow ends and its one pair closes.
    drop(sse);
    wait_for_audit_end(&fixture.b.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.b.config);
    assert_eq!(
        (begins, ends, denied),
        (1, 1, 0),
        "the follow ends with its pair's one end: {:?}",
        audit_lines(&fixture.b.config)
    );

    // Rows land while the browser is away; reconnecting with the composite id replays them
    // exactly once from each device's own cursor.
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 3 }))
        .expect("a missed hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 3 }))
        .expect("a missed node row");
    // The composite cursor from the last frame before disconnect: both devices at 2. (The
    // fixture knows the positions; a real page echoes the `id:` of its last received frame,
    // which is pinned in the entry tests.)
    let cursor = {
        let mut cursor = FleetCursor::new();
        cursor.set(&a, 2);
        cursor.set(&b, 2);
        cursor.id_after(&b)
    };
    let answer = fixture.get_events(&cookie, Some(&cursor)).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let mut replay = Vec::new();
    while replay.len() < 2 {
        replay.push(frame_device_seq(&sse.device().await));
    }
    assert_eq!(
        sorted_pairs(replay),
        sorted_pairs(vec![(a.clone(), 3), (b.clone(), 3)]),
        "the reconnect replays the missed rows once from each cursor"
    );
    // A second attempt wrote its own pair at B and its own ingress row at A.
    wait_for_audit_begin(&fixture.b.config, "journal.read", 2).await;
    assert_eq!(fixture.ingress_rows().len(), 2);
    assert!(fixture
        .ingress_rows()
        .iter()
        .all(|row| row["status"] == 200 && row["target"] == b.as_str()));
    drop(sse);
    wait_for_audit_end(&fixture.b.config, "journal.read", 2).await;
    let (begins, ends, denied) = audit_halves(&fixture.b.config);
    assert_eq!((begins, ends, denied), (2, 2, 0), "one pair per follow");
}

/// **A NODE OFFLINE AT OPEN IS NOT DIALED AND WRITES NOTHING; ONCE PRESENCE LISTS IT ONLINE
/// THE FOLLOW STARTS FROM TAIL AND DELIVERS ITS ROWS.**
#[tokio::test]
async fn a_node_offline_at_open_is_not_dialed_until_presence_lists_it_online() {
    let workspace = "ab".repeat(16);
    let fixture = TwoDeviceEvents::start("events-hub-offline", &workspace).await;
    let a = fixture.peer_a();
    let b = fixture.peer_b();
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 1 }))
        .expect("a hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 1 }))
        .expect("a node row");
    fixture.fleet.online.store(false, Ordering::SeqCst);

    let cookie = fixture.cookie();
    let answer = fixture.get_events(&cookie, None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    // Only the hub's own row arrives while the node is offline.
    let first = frame_device_seq(&sse.device().await);
    assert_eq!(first, (a.clone(), 1));
    // Several refresh periods pass: the offline node is never dialed, no pair, no ingress row.
    let offline_until = tokio::time::Instant::now() + Duration::from_millis(500);
    while let Some(frame) = sse
        .next(offline_until.saturating_duration_since(tokio::time::Instant::now()))
        .await
    {
        if frame.event.as_deref() == Some("device") {
            let (device, _) = frame_device_seq(&frame);
            assert_eq!(device, a, "no node row while the node is offline");
        }
    }
    assert_eq!(
        audit_halves(&fixture.b.config),
        (0, 0, 0),
        "an offline node is not dialed"
    );
    assert!(
        fixture.ingress_rows().is_empty(),
        "no ingress row for a target never dialed"
    );

    // Presence lists the node online: the refresh starts its follow from tail (rows 1..=2).
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 2 }))
        .expect("a node row while offline");
    fixture.fleet.online.store(true, Ordering::SeqCst);
    let mut node_rows = Vec::new();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while node_rows.len() < 2 && tokio::time::Instant::now() < deadline {
        let (device, seq) = frame_device_seq(&sse.device().await);
        if device == b {
            node_rows.push(seq);
        }
    }
    assert_eq!(node_rows, vec![1, 2], "the node's tail arrives once online");
    wait_for_audit_begin(&fixture.b.config, "journal.read", 1).await;
    let (begins, _, denied) = audit_halves(&fixture.b.config);
    assert_eq!((begins, denied), (1, 0));
    let ingress = fixture.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["status"], 200);
    assert_eq!(ingress[0]["target"], b.as_str());
    drop(sse);
    wait_for_audit_end(&fixture.b.config, "journal.read", 1).await;
}

/// **A NODE THAT DROPS MID-FOLLOW DOES NOT FAULT THE VIEWER: THE HUB'S OWN ROWS CONTINUE, THE
/// SUPERVIOR REDIALS, AND THE RECONNECTED FOLLOW REPLAYS THE MISSED NODE ROWS ONCE.**
#[tokio::test]
async fn a_node_dropping_mid_follow_keeps_the_hub_streaming_and_replays_missed_rows_once() {
    let workspace = "ab".repeat(16);
    let fixture = TwoDeviceEvents::start("events-hub-drop", &workspace).await;
    let a = fixture.peer_a();
    let b = fixture.peer_b();
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 1 }))
        .expect("a hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 1 }))
        .expect("a node row");

    let cookie = fixture.cookie();
    let answer = fixture.get_events(&cookie, None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let mut seen = Vec::new();
    while seen.len() < 2 {
        seen.push(frame_device_seq(&sse.device().await));
    }
    assert_eq!(
        sorted_pairs(seen),
        sorted_pairs(vec![(a.clone(), 1), (b.clone(), 1)])
    );

    // Arm one mid-follow transport failure: the next node row is delivered, then the follow
    // fails (its channel closes) and the supervisor must redial from the resume cursor.
    fixture.fleet.cut_after.store(1, Ordering::SeqCst);
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 2 }))
        .expect("the row before the drop");
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!((device, seq), (b.clone(), 2));

    // The hub's own rows keep streaming while the node follow is down/retrying.
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 2 }))
        .expect("a hub row during the node outage");
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!((device, seq), (a.clone(), 2));

    // The node's missed row lands while its follow is down; the redial resumes at 3 and
    // delivers it exactly once.
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 3 }))
        .expect("a missed node row");
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!(
        (device, seq),
        (b.clone(), 3),
        "the redial resumes at last + 1, never at 0 (no duplicate 1/2, no skipped 3)"
    );
    // A further hub row still arrives on the same viewer.
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 3 }))
        .expect("a hub row after the redial");
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!((device, seq), (a.clone(), 3));

    // Two dial attempts → two `entry_route` rows at A, two `journal.read` begins at B, one end
    // (the cut follow closed; the redialled follow is live).
    wait_for_audit_begin(&fixture.b.config, "journal.read", 2).await;
    wait_for_audit_end(&fixture.b.config, "journal.read", 1).await;
    let (begins, ends, denied) = audit_halves(&fixture.b.config);
    assert_eq!(
        (begins, ends, denied),
        (2, 1, 0),
        "the cut follow ended; the redial is live: {:?}",
        audit_lines(&fixture.b.config)
    );
    let cut_end = paired_ends(&fixture.b.config, "journal.read")
        .into_iter()
        .next()
        .expect("the cut follow's end");
    assert_eq!(cut_end["ok"], false);
    assert_eq!(cut_end["error_kind"], "stream_closed");
    let ingress = fixture.ingress_rows();
    assert_eq!(
        ingress.len(),
        2,
        "one ingress row per dial attempt: {ingress:?}"
    );
    assert!(ingress
        .iter()
        .all(|row| row["status"] == 200 && row["target"] == b.as_str()));
    assert_ne!(
        ingress[0]["trace"], ingress[1]["trace"],
        "each dial attempt has its own request id"
    );
    drop(sse);
    wait_for_audit_end(&fixture.b.config, "journal.read", 2).await;
    let (begins, ends, denied) = audit_halves(&fixture.b.config);
    assert_eq!((begins, ends, denied), (2, 2, 0));
}

/// **THE LOCAL ENTRY SHOWS ONLY ITS OWN JOURNAL AND DIALS NOTHING**: the same fixture's node
/// writes no audit row and the hub writes no ingress row while the local feed serves A's rows.
#[tokio::test]
async fn the_local_entry_shows_only_its_own_journal_and_dials_nothing() {
    let workspace = "ab".repeat(16);
    let fixture = TwoDeviceEvents::start("events-local-scope", &workspace).await;
    let a = fixture.peer_a();
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 1 }))
        .expect("a hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 1 }))
        .expect("a node row");

    let fleet = crate::entry::events::hub::local_fleet(Arc::clone(&fixture.bus_a), a.clone());
    let caps = Arc::new(ViewerCaps::new(MAX_VIEWERS_TOTAL));
    let response = serve_viewer(fleet, EventViewer::local(), FleetCursor::new(), &caps)
        .expect("the local feed opens");
    assert_eq!(response.status(), StatusCode::OK);
    let mut sse = Sse::new(response);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!((device, seq), (a.clone(), 1));
    // A quiet window: only A's rows can ever appear; no node row, no fault.
    let quiet_until = tokio::time::Instant::now() + Duration::from_millis(400);
    while let Some(frame) = sse
        .next(quiet_until.saturating_duration_since(tokio::time::Instant::now()))
        .await
    {
        if frame.event.as_deref() == Some("device") {
            let (device, _) = frame_device_seq(&frame);
            assert_eq!(device, a, "the local entry never shows a node row");
        }
    }
    assert_eq!(
        audit_halves(&fixture.b.config),
        (0, 0, 0),
        "the local entry never dials a node"
    );
    assert!(
        fixture.ingress_rows().is_empty(),
        "the local entry writes no ingress row"
    );
    drop(sse);
    // The node's journal was never followed; A's own journal is the whole local feed.
    assert!(audit_lines(&fixture.b.config)
        .iter()
        .all(|line| line["tool"] != "journal.read"));
}

/// **THE PRODUCTION `hub_fleet` WITH NO CONTROL STATE IS SELF-ONLY**: it follows the hub's own
/// journal in-process and never dials the registered node, even though the mesh/root facts
/// exist — no presence is invented, no route is minted, no follow opens.
#[tokio::test]
async fn the_production_hub_fleet_without_a_control_state_is_self_only() {
    let workspace = "ab".repeat(16);
    let mut fixture = TwoDeviceEvents::start("events-hub-prod-self", &workspace).await;
    let a = fixture.peer_a();
    fixture
        .bus_a
        .publish("session.opened", json!({ "who": "a", "n": 1 }))
        .expect("a hub row");
    fixture
        .bus_b
        .publish("session.opened", json!({ "who": "b", "n": 1 }))
        .expect("a node row");

    // The shipped production fleet builder, with the control role absent (the current hub
    // runtime's own state): self-only, no remote follows, no invented presence.
    let fleet = crate::entry::events::hub::hub_fleet(
        &fixture.a.config,
        None,
        &fixture.auth,
        Arc::clone(&fixture.bus_a),
        a.clone(),
    );
    fixture.door.events = Some(fleet);
    let answer = fixture.get_events(&fixture.cookie(), None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let (device, seq) = frame_device_seq(&sse.device().await);
    assert_eq!((device, seq), (a.clone(), 1));
    let quiet_until = tokio::time::Instant::now() + Duration::from_millis(400);
    while let Some(frame) = sse
        .next(quiet_until.saturating_duration_since(tokio::time::Instant::now()))
        .await
    {
        if frame.event.as_deref() == Some("device") {
            let (device, _) = frame_device_seq(&frame);
            assert_eq!(
                device, a,
                "without a control state the hub fleet is self-only"
            );
        }
    }
    assert_eq!(audit_halves(&fixture.b.config), (0, 0, 0));
    assert!(fixture.ingress_rows().is_empty());
    drop(sse);
}
