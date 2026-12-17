//! S2 opener tests: the fake control/dial seam, the real control adapter's mint, and the
//! self-target target admission/producer.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use summrise_control::token::CHILD_GRANT_TTL_S;
use summrise_core::grant::{Grant, GrantEnvelope};
use summrise_core::{Holder, HolderKind};
use summrise_protocol::route::{CandidateKind, RouteCandidate, RouteGrantEnvelope, RouteGrantV1};
use summrise_protocol::{
    EntryCall, EntryStreamFrame, ServiceRef, StreamKind, UriScheme, ENTRY_CALL_VERSION,
    ENTRY_OP_STREAM_REQUEST,
};

use super::super::control::{
    ControlStreams, PrepareStreamRefusal, PreparedStream, StreamControl, STREAM_ROUTE, STREAM_TOOL,
};
use super::super::opener::{
    ProductionTerminalStreams, SelfTerminalStream, StreamDialError, StreamDialer,
};
use crate::capabilities::terminal::CreateTarget;
use crate::entry::mcp::control::{DeviceRef, IssuedRoute};
use crate::entry::stream::StreamSource;
use crate::entry::test_support;
use crate::entry::upstream::{MeshStreamSource, TerminalStreamOpener, UpstreamError};
use crate::mcp::{Audit, DeviceServer};
use crate::test_support::TempDir;

const PATIENCE: Duration = Duration::from_secs(10);
const SIGNING_SEED: [u8; 32] = [0x51; 32];

fn signing() -> SigningKey {
    SigningKey::from_bytes(&SIGNING_SEED)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn now_ms() -> u64 {
    u64::try_from(crate::http::now_ms()).unwrap_or(0)
}

fn device(wire_id: &str, peer_id: &str) -> DeviceRef {
    DeviceRef {
        wire_id: wire_id.to_owned(),
        name: None,
        peer_id: peer_id.to_owned(),
    }
}

/// One closed `stream.request` body naming `device` and `session`, as the handler assembles it.
fn stream_call(device: &str, session: &str) -> EntryCall {
    EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": "terminal.stream",
            "path": format!("/terminal/{device}/{session}/stream"),
            "query": "from=0",
            "headers": {},
            "body_b64": Value::Null,
            "assertion": "s2-opener-assertion",
            "entry_device": "aa".repeat(32),
            "request_id": "0123456789abcdef0123456789abcdef",
            "cursor": 0,
        }),
    )
}

fn fake_grant(device_id: &str, tools: &[&str], now_ms: u64) -> GrantEnvelope {
    let grant = Grant {
        device_id: device_id.to_owned(),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_at_ms: now_ms + 60_000,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    };
    let signature = signing().sign(summrise_core::grant::canonical_message(&grant).as_bytes());
    GrantEnvelope {
        grant,
        signature: hex(&signature.to_bytes()),
    }
}

fn fake_route(caller: &str, target: &str, now_ms: u64) -> IssuedRoute {
    let route_grant = RouteGrantV1 {
        v: 1,
        id: "0123456789abcdef".to_owned(),
        workspace: "ab".repeat(16),
        caller: caller.to_owned(),
        target: target.to_owned(),
        service: ServiceRef::new(
            UriScheme::Mcp,
            "terminal.stream".parse().expect("service name"),
        ),
        grant_epoch: 0,
        issued_at_ms: now_ms,
        expires_at_ms: now_ms + 30_000,
        candidates: vec![
            RouteCandidate::new(CandidateKind::Tcp, "127.0.0.1:9").expect("a loopback candidate")
        ],
    };
    let signature = signing().sign(route_grant.canonical_message().as_bytes());
    IssuedRoute {
        envelope: RouteGrantEnvelope {
            route_grant,
            signature: hex(&signature.to_bytes()),
        },
        subkey: None,
    }
}

/// The fake control seam: one resolution table, an optional prepare refusal, and a record of what
/// the opener asked it to prepare. The prepared grant/route are what a read's prepared authority
/// looks like: one non-destructive `terminal.read` grant and (remote only) one route.
struct FakeControl {
    own_peer: String,
    devices: Vec<DeviceRef>,
    prepare_refusal: Option<PrepareStreamRefusal>,
    prepare_calls: Mutex<Vec<(String, u64)>>,
}

impl FakeControl {
    fn new(own_peer: &str, devices: Vec<DeviceRef>) -> Self {
        FakeControl {
            own_peer: own_peer.to_owned(),
            devices,
            prepare_refusal: None,
            prepare_calls: Mutex::new(Vec::new()),
        }
    }

    fn with_refusal(mut self, refusal: PrepareStreamRefusal) -> Self {
        self.prepare_refusal = Some(refusal);
        self
    }

    fn prepare_calls(&self) -> Vec<(String, u64)> {
        self.prepare_calls.lock().unwrap().clone()
    }
}

#[axum::async_trait]
impl StreamControl for FakeControl {
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef> {
        self.devices
            .iter()
            .find(|device| device.wire_id == wire_id)
            .cloned()
    }

    async fn prepare_stream(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<PreparedStream, PrepareStreamRefusal> {
        self.prepare_calls
            .lock()
            .unwrap()
            .push((target.wire_id.clone(), now_ms));
        if let Some(refusal) = self.prepare_refusal {
            return Err(refusal);
        }
        let grant = fake_grant(&target.peer_id, &[STREAM_TOOL], now_ms);
        let route = (target.peer_id != self.own_peer)
            .then(|| fake_route(&self.own_peer, &target.peer_id, now_ms));
        Ok(PreparedStream {
            grant,
            grant_subkey: None,
            route,
        })
    }

    fn own_peer(&self) -> &str {
        &self.own_peer
    }
}

/// One recorded dial: the facts the opener must have carried into the remote open.
#[derive(Clone, Debug)]
struct DialCall {
    own_peer: String,
    target: DeviceRef,
    grant_tools: Vec<String>,
    allow_destructive: bool,
    grant_device_id: String,
    has_route: bool,
    entry: EntryCall,
    trace: String,
    now_ms: u64,
}

enum DialAnswer {
    /// A source delivering these raw chunks, then a clean end.
    Ok(Vec<&'static [u8]>),
    Fail(StreamDialError),
}

struct FakeDialer {
    answer: Mutex<Option<DialAnswer>>,
    calls: Mutex<Vec<DialCall>>,
}

impl FakeDialer {
    fn new(answer: DialAnswer) -> Arc<Self> {
        Arc::new(FakeDialer {
            answer: Mutex::new(Some(answer)),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<DialCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[axum::async_trait]
impl StreamDialer for FakeDialer {
    async fn dial_stream(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedStream,
        entry: EntryCall,
        trace: &str,
        now_ms: u64,
    ) -> Result<MeshStreamSource, StreamDialError> {
        self.calls.lock().unwrap().push(DialCall {
            own_peer: own_peer.to_owned(),
            target: target.clone(),
            grant_tools: prepared.grant.grant.tools.clone(),
            allow_destructive: prepared.grant.grant.allow_destructive,
            grant_device_id: prepared.grant.grant.device_id.clone(),
            has_route: prepared.route.is_some(),
            entry,
            trace: trace.to_owned(),
            now_ms,
        });
        let answer = self
            .answer
            .lock()
            .unwrap()
            .take()
            .unwrap_or(DialAnswer::Fail(StreamDialError::Transport));
        match answer {
            DialAnswer::Ok(chunks) => Ok(source_from_chunks(&chunks)),
            DialAnswer::Fail(error) => Err(error),
        }
    }
}

fn source_from_chunks(chunks: &[&'static [u8]]) -> MeshStreamSource {
    let (tx, rx) = tokio::sync::mpsc::channel(chunks.len() + 1);
    for (seq, chunk) in chunks.iter().enumerate() {
        let frame = EntryStreamFrame {
            v: ENTRY_CALL_VERSION,
            kind: StreamKind::Chunk,
            seq: seq as u64,
            body_b64: Some(crate::mcp::BASE64.encode(chunk)),
            code: None,
        };
        tx.try_send(Ok(frame)).expect("the test source queues");
    }
    let end = EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::End,
        seq: chunks.len() as u64,
        body_b64: None,
        code: None,
    };
    let _ = tx.try_send(Ok(end));
    drop(tx);
    MeshStreamSource::from_receiver(STREAM_ROUTE.to_owned(), rx)
}

fn read_rows(dir: &Path) -> Vec<Value> {
    match std::fs::read_to_string(dir.join("events.jsonl")) {
        Ok(text) => text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot read events.jsonl: {error}"),
    }
}

fn ingress_rows(rows: &[Value]) -> Vec<&Value> {
    rows.iter()
        .filter(|row| row["kind"] == "entry_route")
        .collect()
}

fn target_begins<'a>(rows: &'a [Value], trace: &str) -> Vec<&'a Value> {
    rows.iter()
        .filter(|row| row["event"] == "begin" && row["call"] == trace)
        .collect()
}

fn target_ends(rows: &[Value], id: u64) -> Vec<&Value> {
    rows.iter()
        .filter(|row| row["event"] == "end" && row["id"].as_u64() == Some(id))
        .collect()
}

fn op(
    control: Arc<dyn StreamControl>,
    dialer: Option<Arc<dyn StreamDialer>>,
    audit: Arc<Audit>,
    clock: u64,
) -> ProductionTerminalStreams {
    ProductionTerminalStreams::from_parts(control, dialer, None, audit, Arc::new(move || clock))
}

fn remote_jig(
    label: &str,
    answer: DialAnswer,
) -> (
    TempDir,
    Arc<FakeControl>,
    Arc<FakeDialer>,
    ProductionTerminalStreams,
    String,
    String,
    String,
) {
    let dir = TempDir::new(label);
    let audit = Arc::new(Audit::new(dir.as_ref()));
    let own = "aa".repeat(32);
    let wire = "bb".repeat(32);
    let peer = "cc".repeat(32);
    let control = Arc::new(FakeControl::new(&own, vec![device(&wire, &peer)]));
    let dialer = FakeDialer::new(answer);
    let control_dyn: Arc<dyn StreamControl> = Arc::clone(&control) as Arc<dyn StreamControl>;
    let dialer_dyn: Arc<dyn StreamDialer> = Arc::clone(&dialer) as Arc<dyn StreamDialer>;
    let clock = 1_700_000_000_000;
    let opener = op(control_dyn, Some(dialer_dyn), audit, clock);
    (dir, control, dialer, opener, own, wire, peer)
}

/// **A VERIFIED STREAM MINTS ONE ONE-TOOL CHILD GRANT AND ONE ROUTE**: `terminal.read` only,
/// `allow_destructive=false`, target peer, the opener's clock, one dial with the trace, and one
/// ingress row sharing that trace.
#[tokio::test]
async fn a_verified_stream_mints_one_tool_child_grant_and_one_route() {
    let (dir, control, dialer, opener, own, wire, peer) = remote_jig(
        "s2-opener-remote",
        DialAnswer::Ok(vec![b"event: output\ndata: {\"data\":\"m1\"}\n\n"]),
    );
    let mut source = opener
        .open_terminal(stream_call(&wire, "sess-1"), &wire)
        .await
        .expect("the remote stream opens");
    let chunk = source
        .next_chunk()
        .await
        .expect("a chunk arrives")
        .expect("the chunk is not a failure");
    assert_eq!(&chunk[..], b"event: output\ndata: {\"data\":\"m1\"}\n\n");

    let calls = dialer.calls();
    assert_eq!(calls.len(), 1, "exactly one dial");
    let call = &calls[0];
    assert_eq!(call.own_peer, own);
    assert_eq!(call.target.wire_id, wire);
    assert_eq!(call.target.peer_id, peer);
    assert_eq!(call.grant_tools, vec![STREAM_TOOL.to_owned()]);
    assert!(!call.allow_destructive, "no destructive authority");
    assert_eq!(call.grant_device_id, peer);
    assert!(call.has_route, "a remote stream gets a one-shot route");
    assert_eq!(call.entry.op, ENTRY_OP_STREAM_REQUEST);
    assert_eq!(call.entry.body["route"], STREAM_ROUTE);
    assert_eq!(
        call.entry.body["path"],
        format!("/terminal/{wire}/sess-1/stream")
    );
    assert_eq!(call.entry.body["cursor"], 0);
    assert_eq!(call.trace.len(), 32, "one 32-hex trace");
    assert!(call
        .trace
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert_eq!(call.now_ms, 1_700_000_000_000);
    assert_eq!(
        control.prepare_calls(),
        vec![(wire.clone(), 1_700_000_000_000)]
    );

    let rows = read_rows(dir.as_ref());
    let ingress = ingress_rows(&rows);
    assert_eq!(ingress.len(), 1, "exactly one ingress row: {rows:?}");
    assert_eq!(ingress[0]["route"], STREAM_ROUTE);
    assert_eq!(ingress[0]["target"], peer);
    assert_eq!(ingress[0]["trace"], call.trace);
    assert_eq!(ingress[0]["status"], 200);
    assert_eq!(ingress[0]["bytes"], 0, "the open-time row carries bytes 0");
}

/// **A SECOND STREAM IS A SECOND TRACE AND A SECOND ROW**, never a reused trace or a second row
/// for one stream.
#[tokio::test]
async fn a_remote_open_writes_exactly_one_ingress_row_with_the_shared_trace() {
    let (dir, control, dialer, opener, _own, wire, peer) =
        remote_jig("s2-opener-two-streams", DialAnswer::Ok(Vec::new()));
    let _first = opener
        .open_terminal(stream_call(&wire, "sess-1"), &wire)
        .await
        .expect("the first stream opens");
    let rows = read_rows(dir.as_ref());
    let first_trace = ingress_rows(&rows)[0]["trace"]
        .as_str()
        .expect("trace")
        .to_owned();
    assert_eq!(dialer.calls()[0].trace, first_trace);
    assert_eq!(ingress_rows(&rows).len(), 1);

    let second_dialer = FakeDialer::new(DialAnswer::Ok(Vec::new()));
    let second_dialer_dyn: Arc<dyn StreamDialer> =
        Arc::clone(&second_dialer) as Arc<dyn StreamDialer>;
    let second_control: Arc<dyn StreamControl> = Arc::clone(&control) as Arc<dyn StreamControl>;
    let audit = Arc::new(Audit::new(dir.as_ref()));
    let second = op(
        second_control,
        Some(second_dialer_dyn),
        audit,
        1_700_000_000_000,
    );
    let _second = second
        .open_terminal(stream_call(&wire, "sess-2"), &wire)
        .await
        .expect("the second stream opens");
    let rows = read_rows(dir.as_ref());
    let ingress = ingress_rows(&rows);
    assert_eq!(ingress.len(), 2, "two streams, two rows: {rows:?}");
    assert_ne!(ingress[0]["trace"], ingress[1]["trace"]);
    assert_eq!(second_dialer.calls()[0].trace, ingress[1]["trace"]);
    assert_eq!(ingress[0]["target"], peer);
    assert_eq!(ingress[1]["target"], peer);
}

/// **UNKNOWN, FOREIGN, MALFORMED, PEER-MISMATCHED AND REFUSED-PREPARE DEVICES ALL ANSWER THE SAME
/// CLOSED 503 WITH ZERO MINT, ZERO DIAL AND ZERO ROW**, and the body never echoes the presented id.
#[tokio::test]
async fn an_unknown_foreign_or_malformed_device_never_mints_dials_or_writes() {
    let (dir, control, dialer, opener, _own, wire, _peer) =
        remote_jig("s2-opener-closed", DialAnswer::Ok(Vec::new()));
    let unknown = "dd".repeat(32);
    for (label, presented) in [
        ("malformed id", "not-a-device".to_owned()),
        ("unknown/foreign id", unknown.clone()),
    ] {
        let error = opener
            .open_terminal(stream_call(&presented, "sess-1"), &presented)
            .await
            .err()
            .unwrap_or_else(|| panic!("{label} must refuse"));
        assert_eq!(error, UpstreamError::Unavailable, "{label}");
        assert!(
            !format!("{error}").contains(&presented),
            "{label}: the refusal never echoes the presented id"
        );
    }
    assert!(
        control.prepare_calls().is_empty(),
        "no prepare/mint was reached for malformed or unknown ids"
    );
    assert!(dialer.calls().is_empty(), "no dial was reached");
    assert!(
        ingress_rows(&read_rows(dir.as_ref())).is_empty(),
        "zero rows"
    );

    // Peer mismatch / revoked: resolution succeeds, prepare refuses before any mint. Both closed
    // prepare variants map to the same uniform 503 with zero dial and zero row.
    for refusal in [
        PrepareStreamRefusal::Unavailable,
        PrepareStreamRefusal::BadFacts,
    ] {
        let dir = TempDir::new("s2-opener-prepare-refused");
        let audit = Arc::new(Audit::new(dir.as_ref()));
        let own = "aa".repeat(32);
        let peer = "cc".repeat(32);
        let control =
            Arc::new(FakeControl::new(&own, vec![device(&wire, &peer)]).with_refusal(refusal));
        let dialer = FakeDialer::new(DialAnswer::Ok(Vec::new()));
        let control_dyn: Arc<dyn StreamControl> = Arc::clone(&control) as Arc<dyn StreamControl>;
        let dialer_dyn: Arc<dyn StreamDialer> = Arc::clone(&dialer) as Arc<dyn StreamDialer>;
        let opener = op(control_dyn, Some(dialer_dyn), audit, 1_700_000_000_000);
        assert_eq!(
            opener
                .open_terminal(stream_call(&wire, "sess-1"), &wire)
                .await
                .err(),
            Some(UpstreamError::Unavailable),
            "{refusal:?}"
        );
        assert_eq!(
            control.prepare_calls().len(),
            1,
            "{refusal:?}: prepare ran once"
        );
        assert!(
            dialer.calls().is_empty(),
            "{refusal:?}: no dial after a refused prepare"
        );
        assert!(
            ingress_rows(&read_rows(dir.as_ref())).is_empty(),
            "{refusal:?}: zero rows"
        );
    }
}

/// **MALFORMED CALLS ARE REFUSED CLOSED BEFORE ANY TRACE, MINT, DIAL OR ROW**: wrong method,
/// wrong route, wrong path device, empty session and a non-stream op.
#[tokio::test]
async fn malformed_call_path_or_method_is_refused_closed_before_mint() {
    let (dir, control, dialer, opener, _own, wire, _peer) =
        remote_jig("s2-opener-malformed", DialAnswer::Ok(Vec::new()));
    let mut wrong_method = stream_call(&wire, "sess-1");
    wrong_method.body["method"] = json!("POST");
    let mut wrong_route = stream_call(&wire, "sess-1");
    wrong_route.body["route"] = json!("events.follow");
    let mut wrong_path = stream_call(&wire, "sess-1");
    wrong_path.body["path"] = json!(format!("/terminal/{}/{}/stream", "ee".repeat(32), "sess-1"));
    let wrong_op = EntryCall::new("http.request", stream_call(&wire, "sess-1").body);
    let empty_session = stream_call(&wire, "");
    for (label, call) in [
        ("wrong method", wrong_method),
        ("wrong route", wrong_route),
        ("wrong path device", wrong_path),
        ("empty session", empty_session),
        ("wrong op", wrong_op),
    ] {
        assert_eq!(
            opener.open_terminal(call, &wire).await.err(),
            Some(UpstreamError::Malformed),
            "{label}"
        );
    }
    assert!(control.prepare_calls().is_empty(), "no prepare/mint");
    assert!(dialer.calls().is_empty(), "no dial");
    assert!(
        ingress_rows(&read_rows(dir.as_ref())).is_empty(),
        "zero rows"
    );
}

/// **AN UPPERCASE DEVICE ID RESOLVES CANONICALLY AND REACHES THE TARGET CANONICALLY**: the path
/// the target sees names the lowercase wire id, never the caller's presentation.
#[tokio::test]
async fn an_uppercase_device_id_is_resolved_canonically_and_forwarded_canonically() {
    let (_dir, _control, dialer, opener, _own, wire, _peer) =
        remote_jig("s2-opener-uppercase", DialAnswer::Ok(Vec::new()));
    let presented = wire.to_uppercase();
    let _source = opener
        .open_terminal(stream_call(&presented, "sess-1"), &presented)
        .await
        .expect("an uppercase presentation resolves to the canonical id");
    let calls = dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].target.wire_id, wire);
    assert_eq!(
        calls[0].entry.body["path"],
        format!("/terminal/{wire}/sess-1/stream")
    );
}

/// **A PRE-DIAL DIAL REFUSAL WRITES NO ROW AND ANSWERS THE CLOSED 503**.
#[tokio::test]
async fn a_pre_dial_refusal_writes_no_row_and_answers_503() {
    for error in [StreamDialError::PreDial, StreamDialError::Unavailable] {
        let (dir, _control, dialer, opener, _own, wire, _peer) =
            remote_jig("s2-opener-predial", DialAnswer::Fail(error));
        let refused = opener
            .open_terminal(stream_call(&wire, "sess-1"), &wire)
            .await
            .err();
        assert_eq!(refused, Some(UpstreamError::Unavailable), "{error:?}");
        assert_eq!(
            dialer.calls().len(),
            1,
            "{error:?}: the dial seam saw the attempt"
        );
        assert!(
            ingress_rows(&read_rows(dir.as_ref())).is_empty(),
            "{error:?}: zero rows"
        );
    }
}

/// **A STARTED DIAL FAILURE WRITES ONE ROW WITH ITS STATUS AND THE SHARED TRACE**.
#[tokio::test]
async fn a_dial_timeout_writes_one_row_504() {
    let (dir, _control, dialer, opener, _own, wire, peer) = remote_jig(
        "s2-opener-timeout",
        DialAnswer::Fail(StreamDialError::Timeout),
    );
    assert_eq!(
        opener
            .open_terminal(stream_call(&wire, "sess-1"), &wire)
            .await
            .err(),
        Some(UpstreamError::Timeout)
    );
    assert_one_row(&dir, &dialer, &peer, 504);
}

#[tokio::test]
async fn a_transport_failure_writes_one_row_503() {
    let (dir, _control, dialer, opener, _own, wire, peer) = remote_jig(
        "s2-opener-transport",
        DialAnswer::Fail(StreamDialError::Transport),
    );
    assert_eq!(
        opener
            .open_terminal(stream_call(&wire, "sess-1"), &wire)
            .await
            .err(),
        Some(UpstreamError::Unavailable)
    );
    assert_one_row(&dir, &dialer, &peer, 503);
}

#[tokio::test]
async fn a_bad_answer_writes_one_row_502() {
    let (dir, _control, dialer, opener, _own, wire, peer) = remote_jig(
        "s2-opener-bad-answer",
        DialAnswer::Fail(StreamDialError::BadAnswer),
    );
    assert_eq!(
        opener
            .open_terminal(stream_call(&wire, "sess-1"), &wire)
            .await
            .err(),
        Some(UpstreamError::Refused("bad_answer".to_owned()))
    );
    assert_one_row(&dir, &dialer, &peer, 502);
}

fn assert_one_row(dir: &TempDir, dialer: &FakeDialer, peer: &str, expected_status: u16) {
    let rows = read_rows(dir.as_ref());
    let ingress = ingress_rows(&rows);
    assert_eq!(
        ingress.len(),
        1,
        "one row for the started attempt: {rows:?}"
    );
    assert_eq!(ingress[0]["route"], STREAM_ROUTE);
    assert_eq!(ingress[0]["target"], peer);
    assert_eq!(ingress[0]["status"], expected_status);
    assert_eq!(ingress[0]["bytes"], 0);
    assert_eq!(ingress[0]["trace"], dialer.calls()[0].trace);
}

/// **A MISSING DIALER OR SELF EXECUTOR REFUSES CLOSED WITH ZERO ROW AND ZERO DIAL** — never a
/// console fallback and never a self bypass.
#[tokio::test]
async fn a_missing_dialer_or_self_executor_refuses_closed_with_no_row() {
    let dir = TempDir::new("s2-opener-missing");
    let audit = Arc::new(Audit::new(dir.as_ref()));
    let own = "aa".repeat(32);
    let wire = "bb".repeat(32);
    let peer = "cc".repeat(32);
    // Remote target but no dialer.
    let fake = Arc::new(FakeControl::new(&own, vec![device(&wire, &peer)]));
    let control: Arc<dyn StreamControl> = fake.clone();
    let opener = op(control, None, Arc::clone(&audit), 1_700_000_000_000);
    assert_eq!(
        opener
            .open_terminal(stream_call(&wire, "sess-1"), &wire)
            .await
            .err(),
        Some(UpstreamError::Unavailable)
    );
    assert!(
        fake.prepare_calls().is_empty(),
        "no mint before the missing-dialer refusal"
    );
    assert!(ingress_rows(&read_rows(dir.as_ref())).is_empty());

    // Self target but no self executor.
    let fake = Arc::new(FakeControl::new(&own, vec![device(&own, &own)]));
    let control: Arc<dyn StreamControl> = fake.clone();
    let opener = op(control, None, Arc::clone(&audit), 1_700_000_000_000);
    assert_eq!(
        opener
            .open_terminal(stream_call(&own, "sess-1"), &own)
            .await
            .err(),
        Some(UpstreamError::Unavailable)
    );
    assert!(
        fake.prepare_calls().is_empty(),
        "no mint before the missing-executor refusal"
    );
    assert!(ingress_rows(&read_rows(dir.as_ref())).is_empty());
}

// ---- The real control adapter's mint ----

/// Capture the opened control state from the real hub control fixture.
async fn control_fixture(
    label: &str,
) -> (
    test_support::ControlDoor,
    Arc<Mutex<Option<summrise_control::serve::ControlState>>>,
) {
    let _ = label;
    let slot = Arc::new(Mutex::new(None));
    let capture = Arc::clone(&slot);
    let door = test_support::control_door_with(move |state| {
        *capture.lock().unwrap() = state.control.clone();
    })
    .await;
    (door, slot)
}

/// **THE REAL CONTROL ADAPTER MINTS EXACTLY ONE NON-DESTRUCTIVE `terminal.read` GRANT** for the
/// hub's own device (no route), and refuses unknown or peer-mismatched targets before any mint.
#[tokio::test]
async fn control_streams_mints_one_tool_child_grant_and_no_route_for_the_hub() {
    let (door, slot) = control_fixture("s2-control").await;
    let control_state = slot.lock().unwrap().take().expect("the control state");
    let control = ControlStreams::new(control_state);
    let hub = device(&door.hub_node_id, &door.hub_node_id);
    let now = now_ms();
    let prepared = control
        .prepare_stream(&hub, now)
        .await
        .expect("the hub self stream prepares");
    assert_eq!(prepared.grant.grant.tools, vec![STREAM_TOOL.to_owned()]);
    assert!(
        !prepared.grant.grant.allow_destructive,
        "a terminal stream is read-only"
    );
    assert_eq!(prepared.grant.grant.device_id, door.hub_node_id);
    assert_eq!(prepared.grant.grant.grant_epoch, door.epoch);
    assert_eq!(
        prepared.grant.grant.expires_at_ms,
        now + CHILD_GRANT_TTL_S * 1_000,
        "the child grant lifetime is the control TTL"
    );
    assert!(!prepared.grant.signature.is_empty());
    assert!(
        prepared.grant_subkey.is_some(),
        "the epoch subkey signed the child grant"
    );
    assert!(
        prepared.route.is_none(),
        "the hub's own device needs no route"
    );
    assert_eq!(control.own_peer(), door.hub_node_id);

    let resolved = control
        .resolve_device(&door.hub_node_id)
        .expect("the hub row resolves");
    assert_eq!(resolved.wire_id, door.hub_node_id);
    assert_eq!(resolved.peer_id, door.hub_node_id);
    assert!(
        control.resolve_device(&"ab".repeat(32)).is_none(),
        "an unknown/foreign device resolves to None"
    );

    let mismatched = device(&door.hub_node_id, &"99".repeat(32));
    assert_eq!(
        control.prepare_stream(&mismatched, now).await.err(),
        Some(PrepareStreamRefusal::Unavailable),
        "a row/peer mismatch refuses before any mint"
    );
    let unknown = device(&"ab".repeat(32), &"99".repeat(32));
    assert_eq!(
        control.prepare_stream(&unknown, now).await.err(),
        Some(PrepareStreamRefusal::Unavailable)
    );
}

// ---- The self target: real target admission + producer ----

fn holder() -> Holder {
    Holder {
        kind: HolderKind::Console,
        token_id: Some("operator".to_owned()),
    }
}

/// Build the production opener over the real control fixture and a real `DeviceServer` using the
/// same data directory (so the entry row and target pair land in one `events.jsonl`).
async fn self_opener(
    label: &str,
) -> (
    test_support::ControlDoor,
    Arc<DeviceServer>,
    ProductionTerminalStreams,
    String,
) {
    let _ = label;
    let (door, slot) = control_fixture(label).await;
    let control_state = slot.lock().unwrap().take().expect("the control state");
    let server = Arc::new(DeviceServer::new(
        &door.config,
        crate::capabilities::terminal::Limits::default(),
    ));
    let hub_id = door.hub_node_id.clone();
    let control_dyn: Arc<dyn StreamControl> = Arc::new(ControlStreams::new(control_state));
    let self_stream = Arc::new(SelfTerminalStream::new(
        Arc::clone(&server),
        Some(door.root.verifying_key()),
        hub_id.clone(),
    ));
    let audit = Arc::new(Audit::new(&door.data));
    let opener = ProductionTerminalStreams::from_parts(
        control_dyn,
        None,
        Some(self_stream),
        audit,
        Arc::new(now_ms),
    );
    (door, server, opener, hub_id)
}

/// **THE HUB'S OWN DEVICE RUNS ONE TARGET ADMISSION AND ONE PRODUCER**: no route, no dial, one
/// ingress row and one `terminal.read` allow pair sharing the trace, with the marker crossing.
#[tokio::test]
async fn a_self_target_runs_one_target_admission_and_writes_one_row_and_one_pair() {
    let (door, server, opener, hub_id) = self_opener("s2-self-allow").await;
    // The shell is only a holder for the pty; the marker is pushed through the test ring. `cat`
    // ends on the EOF byte; Windows' `cmd.exe` ends on its `exit` line.
    let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/cat" };
    let session = server
        .terminal_registry()
        .create(
            holder(),
            None,
            CreateTarget::Pty { shell: Some(shell) },
            24,
            80,
        )
        .await
        .expect("a local cat on the hub");
    server
        .terminal_registry()
        .push_output_for_test(&session, b"marker-self-s2\n")
        .expect("the ring takes the marker");

    let mut source = opener
        .open_terminal(stream_call(&hub_id, session.as_str()), &hub_id)
        .await
        .expect("the self stream opens");
    let mut collected = Vec::new();
    loop {
        match tokio::time::timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(bytes))) => {
                collected.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&collected).contains("marker-self-s2") {
                    break;
                }
            }
            Ok(Some(Err(()))) => panic!("the self stream failed before the marker"),
            Ok(None) => panic!("the self stream ended before the marker"),
            Err(_) => panic!("the self stream stalled before the marker"),
        }
    }
    assert!(String::from_utf8_lossy(&collected).contains("event: output"));
    // EOF on the pty's line discipline ends `cat` naturally (on Windows `cmd.exe` ends on its
    // `exit` line): the producer sees a dead-but-present session, writes the terminal `end` event
    // and closes the allow pair with `ok: true`.
    #[cfg(windows)]
    let end_input: &[u8] = b"exit\r\n";
    #[cfg(not(windows))]
    let end_input: &[u8] = &[0x04];
    server
        .terminal_registry()
        .write(&session, end_input)
        .await
        .expect("the EOF byte writes");
    loop {
        match tokio::time::timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(bytes))) => collected.extend_from_slice(&bytes),
            Ok(None) => break,
            Ok(Some(Err(()))) => panic!(
                "the self stream failed after the marker: {}",
                String::from_utf8_lossy(&collected)
            ),
            Err(_) => panic!("the self stream never ended after EOF"),
        }
    }
    assert!(
        String::from_utf8_lossy(&collected).contains("event: end"),
        "the producer's terminal end event crosses"
    );

    // Wait for the one ingress row and the target's one pair to land.
    let mut rows = read_rows(&door.data);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while ingress_rows(&rows).is_empty()
        || rows.iter().filter(|row| row["event"] == "end").count() == 0
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the self row/pair never landed: {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        rows = read_rows(&door.data);
    }
    let ingress = ingress_rows(&rows);
    assert_eq!(ingress.len(), 1, "one ingress row: {rows:?}");
    let trace = ingress[0]["trace"].as_str().expect("trace").to_owned();
    assert_eq!(trace.len(), 32);
    assert_eq!(ingress[0]["route"], STREAM_ROUTE);
    assert_eq!(ingress[0]["target"], hub_id);
    assert_eq!(ingress[0]["status"], 200);
    assert_eq!(ingress[0]["bytes"], 0);

    let begins = target_begins(&rows, &trace);
    assert_eq!(begins.len(), 1, "one allow begin for the trace: {rows:?}");
    let begin = begins[0];
    assert_eq!(begin["tool"], STREAM_TOOL);
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["peer"], hub_id);
    assert_eq!(begin["transport"], "mesh");
    let id = begin["id"].as_u64().expect("begin id");
    let ends = target_ends(&rows, id);
    assert_eq!(ends.len(), 1, "one matching end: {rows:?}");
    assert_eq!(ends[0]["ok"], true);
    assert_eq!(ends[0]["transport"], "mesh");
    assert_eq!(ends[0]["peer"], hub_id);
}

/// **A SELF TARGET REFUSAL IS A CLOSED 502 BEFORE SSE, ONE ROW 502 AND ONE DENY PAIR CARRYING THE
/// TRACE**.
#[tokio::test]
async fn self_refusal_is_closed_502_with_one_deny_pair() {
    let (door, _server, opener, hub_id) = self_opener("s2-self-refuse").await;
    let refused = opener
        .open_terminal(stream_call(&hub_id, "session-999999"), &hub_id)
        .await
        .err()
        .expect("an unknown session refuses the self open");
    assert!(
        matches!(refused, UpstreamError::Refused(_)),
        "the target's pre-open refusal is the closed 502: {refused:?}"
    );
    let rows = read_rows(&door.data);
    let ingress = ingress_rows(&rows);
    assert_eq!(
        ingress.len(),
        1,
        "one row for the refused self open: {rows:?}"
    );
    let trace = ingress[0]["trace"].as_str().expect("trace").to_owned();
    assert_eq!(ingress[0]["route"], STREAM_ROUTE);
    assert_eq!(ingress[0]["target"], hub_id);
    assert_eq!(ingress[0]["status"], 502);
    assert_eq!(ingress[0]["bytes"], 0);

    let begins = target_begins(&rows, &trace);
    assert_eq!(begins.len(), 1, "one deny begin with the trace: {rows:?}");
    assert_eq!(begins[0]["tool"], STREAM_TOOL);
    assert_eq!(begins[0]["decision"], "deny");
    assert_eq!(begins[0]["peer"], hub_id);
    let id = begins[0]["id"].as_u64().expect("begin id");
    let ends = target_ends(&rows, id);
    assert_eq!(ends.len(), 1, "one matching deny end: {rows:?}");
    assert_eq!(ends[0]["ok"], false);
    assert_eq!(ends[0]["error_kind"], "unknown_session");
}
