//! Tests for the hub entry's J-row reads (S4b T1/T3/T4a wiring): the operator gate, `/audit*`
//! over the hub index, the internal journal reads through the control/presence/forward seams, and
//! the shared index append path.
//!
//! The door is the real hub entry over the real control role (`control_door_with`); the read seam
//! is a fake control (resolution table, presence, prepared grant/route) and a fake forwarder
//! (canned answer, recorded dials). That keeps the hub's own parsing, error mapping, ingress rows
//! and anti-oracle behavior under test without a mesh; the target end of the read is proven in
//! `mesh::tests::read`.

use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use summrise_bus::Bus;
use summrise_control::audit::{ControlAudit, Entry as ControlEntry};
use summrise_core::grant::{canonical_message, Grant};
use summrise_protocol::principal::Role as PrincipalRole;
use summrise_protocol::route::{CandidateKind, RouteCandidate, RouteGrantEnvelope, RouteGrantV1};
use summrise_protocol::{GrantEnvelope, ServiceName, ServiceRef, UriScheme};

use super::control::{PrepareReadRefusal, PreparedRead, ReadControl};
use super::forward::{ReadDialError, ReadForwarder};
use super::presence::ReadPresence;
use super::ReadState;
use crate::entry::audit_log::window::local_day_start_ms;
use crate::entry::audit_log::{Caller as HubCaller, Entry as HubEntry, McpCallAudit};
use crate::entry::mcp::audit::{Caller as McpCaller, McpAuditRow, McpAuditSink};
use crate::entry::mcp::control::{DeviceRef, IssuedRoute};
use crate::entry::test_support::{self, ControlDoor};

const SIGNING_SEED: [u8; 32] = [0x51; 32];

fn signing() -> SigningKey {
    SigningKey::from_bytes(&SIGNING_SEED)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hub's own peer id in the fake seam (a target equal to it is served in-process).
fn self_id() -> String {
    "aa".repeat(32)
}

/// A remote target's wire id (canonical, what `?device=` presents).
fn remote_id() -> String {
    "bb".repeat(32)
}

/// A remote target's mesh peer id (what an ingress row's `target` names).
fn remote_peer() -> String {
    "cc".repeat(32)
}

fn device(wire_id: &str, peer_id: &str) -> DeviceRef {
    DeviceRef {
        wire_id: wire_id.to_owned(),
        name: None,
        peer_id: peer_id.to_owned(),
    }
}

fn fake_grant(device_id: &str, tools: &[&str]) -> GrantEnvelope {
    let grant = Grant {
        device_id: device_id.to_owned(),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_at_ms: u64::MAX,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    };
    let signature = signing().sign(canonical_message(&grant).as_bytes());
    GrantEnvelope {
        grant,
        signature: hex(&signature.to_bytes()),
    }
}

fn fake_route(caller: &str, target: &str) -> IssuedRoute {
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let route_grant = RouteGrantV1 {
        v: 1,
        id: "0123456789abcdef".to_owned(),
        workspace: "ab".repeat(16),
        caller: caller.to_owned(),
        target: target.to_owned(),
        service: ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse("state.get").expect("a service name"),
        ),
        grant_epoch: 0,
        issued_at_ms: now,
        expires_at_ms: now + 30_000,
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

/// The fake control seam: one resolution table, one presence answer, one prepare refusal.
struct FakeControl {
    own_peer: String,
    devices: Vec<DeviceRef>,
    presence: ReadPresence,
    prepare_refusal: Option<PrepareReadRefusal>,
    prepared: Mutex<Vec<String>>,
}

impl FakeControl {
    fn new(own_peer: &str, devices: Vec<DeviceRef>) -> Self {
        FakeControl {
            own_peer: own_peer.to_owned(),
            devices,
            presence: ReadPresence::Unknown,
            prepare_refusal: None,
            prepared: Mutex::new(Vec::new()),
        }
    }

    fn with_presence(mut self, presence: ReadPresence) -> Self {
        self.presence = presence;
        self
    }

    fn with_refusal(mut self, refusal: PrepareReadRefusal) -> Self {
        self.prepare_refusal = Some(refusal);
        self
    }

    fn prepared(&self) -> Vec<String> {
        self.prepared.lock().unwrap().clone()
    }
}

#[axum::async_trait]
impl ReadControl for FakeControl {
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef> {
        self.devices
            .iter()
            .find(|device| device.wire_id == wire_id)
            .cloned()
    }

    fn presence(&self, _target: &DeviceRef) -> ReadPresence {
        self.presence
    }

    async fn prepare_read(
        &self,
        target: &DeviceRef,
        tool: &'static str,
        _now_ms: u64,
    ) -> Result<PreparedRead, PrepareReadRefusal> {
        self.prepared
            .lock()
            .unwrap()
            .push(format!("{}:{tool}", target.wire_id));
        if let Some(refusal) = self.prepare_refusal {
            return Err(refusal);
        }
        Ok(PreparedRead {
            grant: fake_grant(&target.peer_id, &[tool]),
            grant_subkey: None,
            route: Some(fake_route(&self.own_peer, &target.peer_id)),
        })
    }

    fn own_peer(&self) -> &str {
        &self.own_peer
    }
}

/// One recorded dial: the facts this test suite asserts about how the hub asked.
#[derive(Clone, Debug)]
struct DialedRead {
    tool: &'static str,
    target: String,
    trace: String,
    mcp: Value,
    grant_tools: Vec<String>,
    has_route: bool,
    own_peer: String,
    now_ms: u64,
}

/// The fake forwarder: records each dial and returns the canned answer (or error).
struct FakeForwarder {
    answer: Mutex<Option<Result<Value, ReadDialError>>>,
    dials: Mutex<Vec<DialedRead>>,
}

impl FakeForwarder {
    fn new() -> Arc<Self> {
        Arc::new(FakeForwarder {
            answer: Mutex::new(None),
            dials: Mutex::new(Vec::new()),
        })
    }

    fn set_ok(&self, payload: Value) {
        *self.answer.lock().unwrap() = Some(Ok(payload));
    }

    fn set_err(&self, error: ReadDialError) {
        *self.answer.lock().unwrap() = Some(Err(error));
    }

    fn dials(&self) -> Vec<DialedRead> {
        self.dials.lock().unwrap().clone()
    }
}

#[axum::async_trait]
impl ReadForwarder for FakeForwarder {
    async fn dial_read(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedRead,
        tool: &'static str,
        mcp: Value,
        trace: &str,
        now_ms: u64,
    ) -> Result<Value, ReadDialError> {
        self.dials.lock().unwrap().push(DialedRead {
            tool,
            target: target.wire_id.clone(),
            trace: trace.to_owned(),
            mcp,
            grant_tools: prepared.grant.grant.tools.clone(),
            has_route: prepared.route.is_some(),
            own_peer: own_peer.to_owned(),
            now_ms,
        });
        self.answer
            .lock()
            .unwrap()
            .take()
            .unwrap_or(Err(ReadDialError::Transport))
    }
}

fn read_state(
    control: Arc<FakeControl>,
    forwarder: Option<Arc<FakeForwarder>>,
    bus: Option<Arc<Bus>>,
    clock: u64,
) -> ReadState {
    ReadState {
        control,
        forwarder: forwarder.map(|forwarder| forwarder as Arc<dyn ReadForwarder>),
        bus,
        clock: Arc::new(move || clock),
    }
}

async fn door_for(reads: ReadState) -> ControlDoor {
    test_support::control_door_with(move |state| {
        state.reads = Some(Arc::new(reads));
    })
    .await
}

fn status_of(answer: &str) -> u16 {
    test_support::status(answer)
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

fn json_of(answer: &str) -> Value {
    serde_json::from_str(test_support::body(answer)).unwrap_or(Value::Null)
}

fn ingress_rows(door: &ControlDoor) -> Vec<Value> {
    door.audit_rows()
        .into_iter()
        .filter(|row| row["kind"] == "entry_route")
        .collect()
}

fn real_now() -> u64 {
    u64::try_from(crate::http::now_ms()).unwrap_or(0)
}

/// A deterministic clock at 01:00 local on the real day, so a seeded day is safe.
fn morning() -> u64 {
    local_day_start_ms(real_now()) + 3_600_000
}

/// Seed one row into the hub audit index (the one writer's own append path).
#[allow(clippy::too_many_arguments)]
fn seed(
    door: &ControlDoor,
    ts_ms: u64,
    kind: &'static str,
    device: Option<&str>,
    status: u16,
    caller: Option<HubCaller>,
    tool: Option<&str>,
    trace: Option<&str>,
    token_id: Option<&str>,
) {
    let entry = HubEntry {
        ts_ms,
        kind,
        device_id: device,
        status,
        detail: None,
        tool,
        txn: None,
        token_id,
        caller,
        machine_seq: None,
        trace,
        actor: None,
    };
    assert!(door.audit_index.append(&entry), "a seeded row appends");
}

fn bus_with_rows() -> (Arc<Bus>, crate::test_support::TempDir) {
    let dir = crate::test_support::TempDir::new("reads-bus");
    let data = dir.join("bus");
    std::fs::create_dir_all(&data).expect("the bus directory");
    let bus = Arc::new(Bus::open(&data).expect("the bus opens"));
    bus.publish("session.opened", json!({ "n": 1 }))
        .expect("a row publishes");
    bus.publish_traced(
        summrise_bus::Plane::Control,
        "call.finished",
        None,
        Some("call-self-1"),
        json!({ "tool": "state.get", "ok": true, "door": "mesh" }),
    )
    .expect("a traced row publishes");
    (bus, dir)
}

/// Probe a read's `GET` with a cookie and return (status, json body, raw body bytes len).
async fn get(door: &ControlDoor, cookie: Option<&str>, path: &str) -> (u16, Value, usize) {
    let answer = door.call("GET", path, cookie, "").await;
    (
        status_of(&answer),
        json_of(&answer),
        test_support::body(&answer).len(),
    )
}

// ---------------------------------------------------------------------------------------------
// 1. Operator gate
// ---------------------------------------------------------------------------------------------

/// **EVERY J ROUTE IS BEHIND THE OPERATOR ASSERTION**: no cookie → 401 `entry_auth_required`,
/// zero ingress rows, zero audit rows; a forged cookie gets the same closed refusal.
#[tokio::test]
async fn j_reads_require_the_operator_assertion() {
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(
        control,
        Some(forwarder.clone()),
        None,
        morning(),
    ))
    .await;
    let paths = [
        "/audit",
        "/audit/export?from=0&to=1",
        "/audit/source",
        "/audit/day",
        "/journal/read?device=x",
        "/journal/day?device=x&from=0&to=1",
        "/audit/join?device=x&traces=a",
    ];
    for path in paths {
        let answer = door.call("GET", path, None, "").await;
        assert_eq!(status_of(&answer), 401, "{path}: {answer}");
        assert_eq!(json_of(&answer)["error"], "entry_auth_required", "{path}");
        assert!(
            test_support::header(&answer, "cache-control").is_some_and(|value| value == "no-store"),
            "{path}: the refusal is no-store"
        );
        let forged = door.call("GET", path, Some("not-an-assertion"), "").await;
        assert_eq!(status_of(&forged), 401, "{path}: {forged}");
        assert_eq!(json_of(&forged)["error"], "entry_auth_required", "{path}");
    }
    assert!(
        ingress_rows(&door).is_empty(),
        "no cookie writes no ingress row"
    );
    assert!(
        door.index_rows().is_empty(),
        "no cookie writes no audit row"
    );
    assert!(forwarder.dials().is_empty(), "no cookie dials nothing");
}

/// A verified workspace principal reads; no operator/admin role is required (R11).
#[tokio::test]
async fn any_verified_workspace_principal_may_read() {
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, morning())).await;
    for role in [PrincipalRole::Member, PrincipalRole::Operator] {
        let cookie = door.cookie(role);
        let (status, body, _) = get(&door, Some(&cookie), "/audit").await;
        assert_eq!(status, 200, "{role:?}: {body}");
        assert_eq!(body, json!([]));
    }
}

// ---------------------------------------------------------------------------------------------
// 2. /audit* over the hub index
// ---------------------------------------------------------------------------------------------

/// **THE FOUR AUDIT ROUTES ANSWER THE HUB INDEX WITH THE CONSOLE VIEWS AND WRITE NO ROW.**
#[tokio::test]
async fn audit_routes_read_the_hub_index_and_write_no_rows() {
    let clock = morning();
    let day_start = local_day_start_ms(clock);
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let a = remote_id();
    let b = "dd".repeat(32);
    // Append oldest to newest (record order is the newest-first read order): A(+1000), C(+1500),
    // B(+2000), D(+3000); the newest reply is D, B, C, A.
    seed(
        &door,
        day_start + 1_000,
        "mcp",
        Some(&a),
        200,
        Some(HubCaller::Client),
        Some("state.get"),
        Some(&"11".repeat(16)),
        Some("tok-1"),
    );
    seed(
        &door,
        day_start + 1_500,
        "grant",
        None,
        200,
        None,
        None,
        None,
        None,
    );
    seed(
        &door,
        day_start + 2_000,
        "mcp",
        Some(&a),
        500,
        Some(HubCaller::Client),
        Some("runs.exec"),
        Some(&"22".repeat(16)),
        None,
    );
    seed(
        &door,
        day_start + 3_000,
        "mcp",
        Some(&b),
        200,
        Some(HubCaller::Console),
        Some("files.read"),
        Some(&"33".repeat(16)),
        None,
    );
    let index_before = door.index_rows().len();
    let ingress_before = ingress_rows(&door).len();

    // Newest window: the bare array, newest first, each with a sentence and no body.
    let (status, body, _) = get(&door, Some(&cookie), "/audit").await;
    assert_eq!(status, 200, "{body}");
    let lines = body.as_array().expect("the newest window is a bare array");
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["ts_ms"], day_start + 3_000);
    assert_eq!(lines[1]["ts_ms"], day_start + 2_000);
    assert_eq!(lines[2]["ts_ms"], day_start + 1_500);
    assert_eq!(lines[3]["ts_ms"], day_start + 1_000);
    assert_eq!(lines[0]["sentence"], "Read a file");
    assert!(lines[0]["sentence"]
        .as_str()
        .is_some_and(|text| !text.is_empty()));
    assert_eq!(lines[0]["caller"], "console");
    assert_eq!(lines[1]["sentence"], "`runs.exec` failed");
    assert!(lines.iter().all(|line| line.get("ms").is_none()));

    // limit clamps, device filter and malformed limit/range refusals.
    let (_, limited, _) = get(&door, Some(&cookie), "/audit?limit=2").await;
    assert_eq!(limited.as_array().map(Vec::len), Some(2));
    let (_, filtered, _) = get(&door, Some(&cookie), &format!("/audit?device={a}")).await;
    assert_eq!(filtered.as_array().map(Vec::len), Some(2), "{filtered}");
    assert!(filtered
        .as_array()
        .unwrap()
        .iter()
        .all(|line| line["device_id"] == a));
    let (status, body, _) = get(&door, Some(&cookie), "/audit?limit=abc").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "invalid_limit");
    let (status, body, _) = get(&door, Some(&cookie), "/audit?from=1").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "invalid_range");
    let (status, body, _) = get(&door, Some(&cookie), "/audit?from=2&to=2").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "invalid_range");

    // Range view: [from, to), the scan facts, device after the scan, and `at_limit`.
    let from = day_start + 1_000;
    let to = day_start + 2_000;
    let (status, range, _) =
        get(&door, Some(&cookie), &format!("/audit?from={from}&to={to}")).await;
    assert_eq!(status, 200, "{range}");
    let range_lines = range["lines"].as_array().expect("the range object lines");
    assert_eq!(
        range_lines.len(),
        2,
        "C at +1500 and A at +1000 are in [from, to); B at `to` is excluded: {range}"
    );
    assert_eq!(range_lines[0]["ts_ms"], day_start + 1_500, "newest first");
    assert_eq!(range_lines[1]["ts_ms"], day_start + 1_000);
    assert_eq!(
        range["lines_read"], 4,
        "the scan read all four rows >= `from`: {range}"
    );
    assert!(
        range.get("since_ms").is_none(),
        "coverage starts at `from`: {range}"
    );
    assert!(range.get("bounded").is_none());
    assert!(range.get("scan_limit").is_none());
    assert!(range.get("at_limit").is_none());
    let (_, at_limit, _) = get(
        &door,
        Some(&cookie),
        &format!("/audit?from={from}&to={to}&limit=1"),
    )
    .await;
    assert_eq!(at_limit["at_limit"], true, "{at_limit}");
    assert_eq!(at_limit["lines"].as_array().map(Vec::len), Some(1));
    assert_eq!(at_limit["lines"][0]["ts_ms"], day_start + 1_500);
    let (_, ranged_device, _) = get(
        &door,
        Some(&cookie),
        &format!("/audit?from={from}&to={}&device={b}", day_start + 4_000),
    )
    .await;
    let ranged_device_lines = ranged_device["lines"]
        .as_array()
        .expect("the device-filtered lines");
    assert_eq!(
        ranged_device_lines.len(),
        1,
        "the device filters the scanned range: {ranged_device}"
    );
    assert_eq!(ranged_device_lines[0]["device_id"], b);

    // Day summary: [local midnight, now), the page's buckets, and the fresh-record since.
    let (status, day, _) = get(&door, Some(&cookie), "/audit/day").await;
    assert_eq!(status, 200, "{day}");
    assert_eq!(day["day_start_ms"], day_start);
    assert_eq!(day["client_calls"], 2);
    assert_eq!(day["failed"], 1);
    assert_eq!(day["console"], 1);
    assert_eq!(day["console_failed"], 0);
    assert_eq!(day["poll"], 0);
    assert_eq!(day["poll_failed"], 0);
    assert_eq!(day["unattributed"], 1);
    assert_eq!(day["unattributed_failed"], 0);
    assert_eq!(day["lines_read"], 4);
    assert_eq!(
        day["since_ms"],
        day_start + 1_000,
        "coverage starts at the first row"
    );
    assert!(day.get("bounded").is_none());
    assert!(day.get("scan_limit").is_none());
    let (_, day_a, _) = get(&door, Some(&cookie), &format!("/audit/day?device={a}")).await;
    assert_eq!(day_a["client_calls"], 2);
    assert_eq!(day_a["failed"], 1);
    assert_eq!(day_a["console"], 0);
    let (_, day_unknown, _) = get(&door, Some(&cookie), "/audit/day?device=nope").await;
    assert_eq!(day_unknown["client_calls"], 0);
    assert_eq!(day_unknown["lines_read"], 4);

    // Source facts: the hub's one file, its cap and its span.
    let (status, source, _) = get(&door, Some(&cookie), "/audit/source").await;
    assert_eq!(status, 200, "{source}");
    assert_eq!(source["file"], "audit.db");
    assert_eq!(source["max_bytes"], 8 * 1024 * 1024);
    assert_eq!(source["rotations"], 0);
    assert_eq!(source["oldest_ts_ms"], day_start + 1_000);
    assert_eq!(source["newest_ts_ms"], day_start + 3_000);
    assert!(source["bytes"].as_u64().is_some_and(|bytes| bytes > 0));

    assert_eq!(
        door.index_rows().len(),
        index_before,
        "/audit* writes no audit row"
    );
    assert_eq!(
        ingress_rows(&door).len(),
        ingress_before,
        "/audit* writes no ingress row"
    );
}

/// **EXPORT IS A CHRONOLOGICAL JSONL FILE WITH THE DECLARED HEADERS AND RANGE REFUSALS.**
#[tokio::test]
async fn audit_export_is_chronological_with_the_declared_headers() {
    let clock = morning();
    let day_start = local_day_start_ms(clock);
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let a = remote_id();
    seed(
        &door,
        day_start + 1_000,
        "grant",
        None,
        200,
        None,
        None,
        None,
        None,
    );
    seed(
        &door,
        day_start + 2_000,
        "mcp",
        Some(&a),
        200,
        Some(HubCaller::Client),
        Some("state.get"),
        Some(&"44".repeat(16)),
        None,
    );
    let from = day_start;
    let to = day_start + 10_000;
    let answer = door
        .call(
            "GET",
            &format!("/audit/export?from={from}&to={to}"),
            Some(&cookie),
            "",
        )
        .await;
    assert_eq!(status_of(&answer), 200, "{answer}");
    assert_eq!(
        test_support::header(&answer, "content-type"),
        Some("application/x-ndjson")
    );
    let disposition = test_support::header(&answer, "content-disposition").expect("a filename");
    assert!(
        disposition.starts_with("attachment; filename=\"summrise-audit-")
            && disposition.ends_with(".ndjson\""),
        "{disposition}"
    );
    assert_eq!(
        test_support::header(&answer, "x-audit-range"),
        Some(format!("from={from}; to={to}").as_str())
    );
    assert_eq!(
        test_support::header(&answer, "x-audit-since"),
        Some((day_start + 1_000).to_string().as_str()),
        "coverage starts at the first row, not `from`"
    );
    let body = test_support::body(&answer);
    let lines: Vec<Value> = body
        .lines()
        .map(|line| serde_json::from_str(line).expect("each export line is JSON"))
        .collect();
    assert_eq!(lines.len(), 2, "oldest first: {body}");
    assert_eq!(lines[0]["kind"], "grant", "the older row is first");
    assert_eq!(lines[1]["kind"], "mcp");
    assert!(lines[1]["sentence"]
        .as_str()
        .is_some_and(|text| !text.is_empty()));
    assert!(lines.iter().all(|line| line.get("body").is_none()));

    // A device-filtered export names the short id in the filename and keeps only its rows.
    let filtered = door
        .call(
            "GET",
            &format!("/audit/export?from={from}&to={to}&device={a}"),
            Some(&cookie),
            "",
        )
        .await;
    assert_eq!(status_of(&filtered), 200, "{filtered}");
    let disposition = test_support::header(&filtered, "content-disposition").unwrap_or("");
    assert!(
        disposition.contains(&format!("_{}.ndjson", &a[..12])),
        "{disposition}"
    );
    assert_eq!(test_support::body(&filtered).lines().count(), 1);

    // A bare export has no range: the route's own 400.
    let (status, body, _) = get(&door, Some(&cookie), "/audit/export").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "invalid_range");
    // `from`/`to` outside chrono's i64 range is the same range refusal.
    let (status, body, _) = get(
        &door,
        Some(&cookie),
        "/audit/export?from=18446744073709551615&to=18446744073709551614",
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "invalid_range");
    assert!(
        ingress_rows(&door).is_empty(),
        "an export writes no ingress row"
    );
}

/// **A RANGE THE 50,000-LINE SCAN BOUND CANNOT PROVE IS REFUSED 413 WITH THE BOUND NAMED.**
#[tokio::test]
async fn audit_export_refuses_a_range_past_the_scan_bound() {
    let clock = morning();
    let day_start = local_day_start_ms(clock);
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let rows: Vec<Value> = (0..50_001u64)
        .map(|index| json!({ "ts_ms": day_start + index, "kind": "grant", "status": 200 }))
        .collect();
    assert!(
        door.audit_index.append_many_for_test(&rows),
        "the scan-bound seed rows append in one transaction"
    );
    let answer = door
        .call(
            "GET",
            &format!("/audit/export?from={day_start}&to={}", day_start + 60_000),
            Some(&cookie),
            "",
        )
        .await;
    assert_eq!(status_of(&answer), 413, "{answer}");
    let body = json_of(&answer);
    assert_eq!(body["error"], "range_too_large");
    assert_eq!(
        body["message"],
        "the range needs more than the 50,000-line scan bound; ask for a narrower range"
    );
    assert_eq!(
        test_support::header(&answer, "x-audit-range"),
        Some(format!("from={day_start}; to={}", day_start + 60_000).as_str())
    );
    assert_eq!(
        test_support::header(&answer, "x-audit-bounded"),
        Some("50000")
    );

    // The range view states the bound rather than serving a truncated prefix as the whole range.
    let (_, range, _) = get(
        &door,
        Some(&cookie),
        &format!("/audit?from={day_start}&to={}", day_start + 60_000),
    )
    .await;
    assert_eq!(range["bounded"], true, "{range}");
    assert_eq!(range["scan_limit"], 50_000);
    assert_eq!(range["lines_read"], 50_000);
    assert_eq!(
        range["at_limit"], true,
        "the 100-line default draw cut the 50k range"
    );
    assert!(range["lines"]
        .as_array()
        .is_some_and(|lines| lines.len() == 100));
    // A day read hits the same bound and says so.
    let (_, day, _) = get(&door, Some(&cookie), "/audit/day").await;
    assert_eq!(day["bounded"], true);
    assert_eq!(day["scan_limit"], 50_000);
    assert_eq!(day["lines_read"], 50_000);
    assert!(ingress_rows(&door).is_empty());
}

// ---------------------------------------------------------------------------------------------
// 3. Anti-oracle and query refusals
// ---------------------------------------------------------------------------------------------

/// **MISSING `device` IS 400; MALFORMED, UNKNOWN AND FOREIGN IDS ARE ONE IDENTICAL 404 WITH ZERO
/// DIAL AND ZERO ROWS.**
#[tokio::test]
async fn journal_reads_refuse_unknown_devices_identically() {
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![
            device(&self_id(), &self_id()),
            device(&remote_id(), &remote_peer()),
        ],
    ));
    let door = door_for(read_state(
        control,
        Some(forwarder.clone()),
        None,
        morning(),
    ))
    .await;
    let cookie = door.cookie(PrincipalRole::Operator);

    for path in [
        "/journal/read",
        "/journal/day?from=0&to=1",
        "/audit/join?traces=a",
    ] {
        let (status, body, _) = get(&door, Some(&cookie), path).await;
        assert_eq!(status, 400, "{path}: {body}");
        assert_eq!(body["error"], "device_required", "{path}: {body}");
    }

    let malformed = "not-a-device";
    let unknown = "ee".repeat(32);
    let foreign = "ff".repeat(32);
    let mut bodies = Vec::new();
    for presented in [malformed, unknown.as_str(), foreign.as_str()] {
        for prefix in [
            format!("/journal/read?device={presented}"),
            format!("/journal/day?device={presented}&from=0&to=1"),
            format!("/audit/join?device={presented}&traces=a"),
        ] {
            let answer = door.call("GET", &prefix, Some(&cookie), "").await;
            assert_eq!(status_of(&answer), 404, "{prefix}: {answer}");
            let body = json_of(&answer);
            assert_eq!(body["error"], "unknown_device", "{prefix}: {body}");
            bodies.push(test_support::body(&answer).to_owned());
        }
    }
    assert!(
        bodies.windows(2).all(|pair| pair[0] == pair[1]),
        "every missing id answers byte-identical 404 bodies: {bodies:?}"
    );
    assert!(
        forwarder.dials().is_empty(),
        "an unknown target is never dialed"
    );
    assert!(ingress_rows(&door).is_empty(), "no ingress row on a 404");
    assert!(door.index_rows().is_empty(), "no audit row on a 404");
}

/// **EACH QUERY RULE IS THE CONSOLE'S OWN CODE AND SENTENCE, WITH ZERO DIAL AND ZERO ROW.**
#[tokio::test]
async fn journal_query_refusals_name_their_rule() {
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(
        control,
        Some(forwarder.clone()),
        None,
        morning(),
    ))
    .await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let b = remote_id();
    let cases: Vec<(String, &str)> = vec![
        ("/journal/read".to_owned(), "device_required"),
        (format!("/journal/read?device={b}&limit=0"), "invalid_limit"),
        (
            format!("/journal/read?device={b}&limit=201"),
            "invalid_limit",
        ),
        (format!("/journal/read?device={b}&limit=x"), "invalid_limit"),
        (
            format!("/journal/read?device={b}&before=0"),
            "invalid_before",
        ),
        (
            format!("/journal/read?device={b}&before=x"),
            "invalid_before",
        ),
        (format!("/journal/day?device={b}&to=2"), "invalid_day_from"),
        (format!("/journal/day?device={b}&from=2"), "invalid_day_to"),
        (
            format!("/journal/day?device={b}&from=2&to=2"),
            "invalid_day_range",
        ),
        (
            format!("/journal/day?device={b}&from=0&to={}", 27 * 3_600_000u64),
            "invalid_day_span",
        ),
        (
            format!("/audit/join?device={b}&traces=%20"),
            "invalid_traces",
        ),
    ];
    for (path, code) in cases {
        let (status, body, _) = get(&door, Some(&cookie), &path).await;
        assert_eq!(status, 400, "{path}: {body}");
        assert_eq!(body["error"], code, "{path}: {body}");
    }
    // Join's bounds: >128 traces, one trace longer than 128 chars, an empty middle entry.
    let many = vec!["a"; 129].join(",");
    let long = "x".repeat(129);
    for path in [
        format!("/audit/join?device={b}&traces={many}"),
        format!("/audit/join?device={b}&traces={long}"),
        format!("/audit/join?device={b}&traces=a,,b"),
        format!("/audit/join?device={b}"),
    ] {
        let (status, body, _) = get(&door, Some(&cookie), &path).await;
        assert_eq!(status, 400, "{path}: {body}");
        assert_eq!(body["error"], "invalid_traces", "{path}: {body}");
    }
    assert!(forwarder.dials().is_empty(), "no query refusal dials");
    assert!(
        ingress_rows(&door).is_empty(),
        "no query refusal writes a row"
    );
    assert!(door.index_rows().is_empty());
}

// ---------------------------------------------------------------------------------------------
// 4. Self reads: in-process, zero rows/pair
// ---------------------------------------------------------------------------------------------

/// **THE HUB'S OWN DEVICE IS READ IN-PROCESS: THE CAPABILITY'S DOCUMENT, ZERO DIAL, ZERO INGRESS,
/// ZERO AUDIT AND ZERO TARGET PAIR.**
#[tokio::test]
async fn self_journal_reads_are_in_process_and_write_zero_rows() {
    let clock = real_now();
    let (bus, _dir) = bus_with_rows();
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&self_id(), &self_id())],
    ));
    let door = door_for(read_state(
        control.clone(),
        Some(forwarder.clone()),
        Some(bus),
        clock,
    ))
    .await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let me = self_id();

    let (status, body, _) = get(
        &door,
        Some(&cookie),
        &format!("/journal/read?device={me}&limit=10"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["device"], me);
    assert_eq!(body["journal"], true);
    assert_eq!(body["oldest_seq"], 1);
    assert_eq!(body["last_seq"], 2);
    assert_eq!(body["rows"].as_array().map(Vec::len), Some(2));
    assert_eq!(body["rows"][1]["seq"], 1);
    assert_eq!(body["rows"][1]["type"], "session.opened");
    assert_eq!(body["more"], false);
    assert_eq!(body["read_at_ms"], clock);
    assert_eq!(body["unknown"], false);
    assert!(body.get("reason").is_none());

    let from = clock.saturating_sub(60_000);
    let to = clock + 60_000;
    let (status, day, _) = get(
        &door,
        Some(&cookie),
        &format!("/journal/day?device={me}&from={from}&to={to}"),
    )
    .await;
    assert_eq!(status, 200, "{day}");
    assert_eq!(day["device"], me);
    assert_eq!(day["journal"], true);
    assert_eq!(day["day_start_ms"], from);
    assert_eq!(day["day_end_ms"], to);
    assert_eq!(day["oldest_seq"], 1);
    assert_eq!(day["last_seq"], 2);
    assert_eq!(day["scanned"], 2);
    assert_eq!(day["more"], false);
    assert_eq!(day["calls"]["unknown"]["calls"], 1);
    assert_eq!(day["calls"]["unknown"]["failed"], 0);
    assert_eq!(day["unknown"], false);

    let (status, join, _) = get(
        &door,
        Some(&cookie),
        &format!("/audit/join?device={me}&traces=call-self-1,call-missing"),
    )
    .await;
    assert_eq!(status, 200, "{join}");
    assert_eq!(join["device"], me);
    assert_eq!(join["asked"], 2);
    assert_eq!(join["joined"], json!(["call-self-1"]));
    assert_eq!(join["missing"], json!(["call-missing"]));
    assert_eq!(join["journal"], true);
    assert_eq!(join["bounded"], false);
    assert_eq!(join["oldest_seq"], 1);
    assert_eq!(join["last_seq"], 2);
    assert_eq!(join["unknown"], false);

    assert!(forwarder.dials().is_empty(), "a self read never dials");
    assert!(
        control.prepared().is_empty(),
        "a self read mints no grant/route"
    );
    assert!(
        ingress_rows(&door).is_empty(),
        "a self read writes no ingress row"
    );
    assert!(
        door.index_rows().is_empty(),
        "a self read writes no audit row"
    );
}

// ---------------------------------------------------------------------------------------------
// 5. Remote reads: one dial, one ingress row, views and error table
// ---------------------------------------------------------------------------------------------

fn read_doc() -> Value {
    json!({
        "journal": true,
        "oldest_seq": 3,
        "last_seq": 7,
        "rows": [
            {
                "seq": 7,
                "ts": "2026-12-16T00:00:00Z",
                "type": "call.finished",
                "trace": "trace-7",
                "tool": "state.get",
                "ok": true,
                "reason": null,
                "door": "mesh",
                "payload_bytes": 12,
                "payload": "never relayed",
            },
            { "seq": 6, "ts": "2026-12-16T00:00:01Z", "type": "mystery" },
            { "type": "dropped-without-seq" },
        ],
        "more": true,
    })
}

fn day_doc(from: u64, to: u64) -> Value {
    json!({
        "journal": true,
        "day_start_ms": from,
        "day_end_ms": to,
        "oldest_seq": 3,
        "oldest_ts": "2026-12-16T00:00:00Z",
        "last_seq": 7,
        "scanned": 5,
        "more": false,
        "calls": {
            "console": { "calls": 1, "failed": 0 },
            "panel": { "calls": 2, "failed": 1 },
            "mesh": { "calls": 3, "failed": 0 },
            "loopback": { "calls": 4, "failed": 2 },
            "unknown": { "calls": 5, "failed": 3 },
        },
    })
}

fn join_doc() -> Value {
    json!({
        "journal": true,
        "oldest_seq": 3,
        "last_seq": 7,
        "scanned": 5,
        "bounded": false,
        "traces": ["a", "b"],
        "missing": ["c"],
    })
}

/// **EACH REMOTE READ DIALS ONCE, RELAYS THE TARGET'S VIEW, AND WRITES ONE INGRESS ROW (AND NO
/// AUDIT ROW).**
#[tokio::test]
async fn remote_journal_reads_dial_once_and_write_one_ingress_row_each() {
    let clock = real_now();
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(
        control.clone(),
        Some(forwarder.clone()),
        None,
        clock,
    ))
    .await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let b = remote_id();

    // journal.read: limit+before arguments, the view, one row.
    forwarder.set_ok(json!({ "id": 1, "result": read_doc() }));
    let (status, body, bytes) = get(
        &door,
        Some(&cookie),
        &format!("/journal/read?device={b}&limit=2&before=9"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["device"], b);
    assert_eq!(body["journal"], true);
    assert_eq!(body["oldest_seq"], 3);
    assert_eq!(body["last_seq"], 7);
    assert_eq!(body["more"], true);
    assert_eq!(body["unknown"], false);
    assert_eq!(body["read_at_ms"], clock);
    assert!(body.get("reason").is_none());
    let rows = body["rows"].as_array().expect("the relayed rows");
    assert_eq!(rows.len(), 2, "the row without seq is dropped: {body}");
    assert_eq!(
        rows[0],
        json!({
            "seq": 7,
            "type": "call.finished",
            "ts": "2026-12-16T00:00:00Z",
            "trace": "trace-7",
            "tool": "state.get",
            "ok": true,
            "door": "mesh",
            "payload_bytes": 12,
        }),
        "only the named optional fields relay; nulls and payloads are omitted"
    );
    assert_eq!(
        rows[1],
        json!({ "seq": 6, "type": "mystery", "ts": "2026-12-16T00:00:01Z" })
    );
    let dials = forwarder.dials();
    assert_eq!(dials.len(), 1, "one request, one dial");
    let dial = &dials[0];
    assert_eq!(dial.tool, "journal.read");
    assert_eq!(dial.target, b);
    assert_eq!(dial.own_peer, self_id());
    assert_eq!(dial.now_ms, clock);
    assert!(dial.has_route, "a remote read dials under a minted route");
    assert_eq!(dial.grant_tools, vec!["journal.read".to_owned()]);
    assert_eq!(dial.mcp["method"], "tools/call");
    assert_eq!(dial.mcp["params"]["name"], "journal.read");
    assert_eq!(
        dial.mcp["params"]["arguments"],
        json!({ "limit": 2, "before_seq": 9 })
    );
    assert_eq!(dial.trace.len(), 32, "a 32-hex trace");
    assert!(dial.trace.chars().all(|ch| ch.is_ascii_hexdigit()));
    let rows = ingress_rows(&door);
    assert_eq!(rows.len(), 1, "one ingress row: {rows:?}");
    assert_eq!(rows[0]["route"], "journal.read");
    assert_eq!(
        rows[0]["target"],
        remote_peer(),
        "the row targets the peer id"
    );
    assert_eq!(
        rows[0]["trace"],
        dial.trace.as_str(),
        "the row joins the dial trace"
    );
    assert_eq!(rows[0]["status"], 200);
    assert_eq!(
        rows[0]["bytes"], bytes as u64,
        "bytes is the answer body's length"
    );
    assert!(rows[0]["latency_ms"].as_u64().is_some());
    assert!(
        door.index_rows().is_empty(),
        "a read writes no hub audit row"
    );

    // journal.day: the exact view, the day arguments, one row.
    let from = clock - 10_000;
    let to = clock + 10_000;
    forwarder.set_ok(json!({ "id": 1, "result": day_doc(from, to) }));
    let (status, day, bytes) = get(
        &door,
        Some(&cookie),
        &format!("/journal/day?device={b}&from={from}&to={to}"),
    )
    .await;
    assert_eq!(status, 200, "{day}");
    assert_eq!(day["device"], b);
    assert_eq!(day["journal"], true);
    assert_eq!(day["day_start_ms"], from);
    assert_eq!(day["day_end_ms"], to);
    assert_eq!(day["oldest_seq"], 3);
    assert_eq!(day["oldest_ts"], "2026-12-16T00:00:00Z");
    assert_eq!(day["last_seq"], 7);
    assert_eq!(day["scanned"], 5);
    assert_eq!(day["more"], false);
    assert_eq!(day["calls"]["loopback"], json!({ "calls": 4, "failed": 2 }));
    assert_eq!(day["unknown"], false);
    let dials = forwarder.dials();
    assert_eq!(dials.len(), 2);
    assert_eq!(dials[1].tool, "journal.day");
    assert_eq!(
        dials[1].mcp["params"]["arguments"],
        json!({ "day_start_ms": from, "day_end_ms": to })
    );
    assert_eq!(dials[1].grant_tools, vec!["journal.day".to_owned()]);
    let rows = ingress_rows(&door);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["route"], "journal.day");
    assert_eq!(rows[1]["target"], remote_peer());
    assert_eq!(rows[1]["trace"], dials[1].trace.as_str());
    assert_eq!(rows[1]["bytes"], bytes as u64);

    // /audit/join: tool journal.get, arguments split/trimmed, one `audit.join` row.
    forwarder.set_ok(json!({ "id": 1, "result": join_doc() }));
    let (status, join, bytes) = get(
        &door,
        Some(&cookie),
        &format!("/audit/join?device={b}&traces=a,%20b,c"),
    )
    .await;
    assert_eq!(status, 200, "{join}");
    assert_eq!(join["device"], b);
    assert_eq!(join["asked"], 3);
    assert_eq!(join["joined"], json!(["a", "b"]));
    assert_eq!(join["missing"], json!(["c"]));
    assert_eq!(join["unknown"], false);
    assert_eq!(join["journal"], true);
    assert_eq!(join["bounded"], false);
    assert_eq!(join["oldest_seq"], 3);
    assert_eq!(join["last_seq"], 7);
    assert_eq!(join["read_at_ms"], clock);
    let dials = forwarder.dials();
    assert_eq!(dials.len(), 3);
    assert_eq!(
        dials[2].tool, "journal.get",
        "the join's target tool is journal.get"
    );
    assert_eq!(
        dials[2].mcp["params"]["arguments"],
        json!({ "traces": ["a", "b", "c"] }),
        "traces are split, trimmed and kept in order"
    );
    assert_eq!(dials[2].grant_tools, vec!["journal.get".to_owned()]);
    let rows = ingress_rows(&door);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[2]["route"], "audit.join",
        "the ingress route id is the matrix row"
    );
    assert_eq!(rows[2]["target"], remote_peer());
    assert_eq!(rows[2]["trace"], dials[2].trace.as_str());
    assert_eq!(rows[2]["status"], 200);
    assert_eq!(rows[2]["bytes"], bytes as u64);
    assert!(
        door.index_rows().is_empty(),
        "no hub audit row for any read"
    );
}

/// **A TARGET THAT ANSWERED UNKNOWN IS A 200 VIEW WITH `unknown: true` AND A CLOSED REASON.**
#[tokio::test]
async fn target_refusals_and_malformed_documents_map_to_200_unknown() {
    let clock = real_now();
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(control, Some(forwarder.clone()), None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let b = remote_id();
    let error_envelope = |code: i64, message: &str| {
        json!({
            "id": 1,
            "error": { "jsonrpc": "2.0", "id": 1, "error": { "code": code, "message": message } }
        })
    };
    let cases: [(Value, &'static str); 6] = [
        (error_envelope(-32601, "method not found"), "unknown_tool"),
        (
            error_envelope(-32603, "unknown tool: journal.read"),
            "unknown_tool",
        ),
        (
            error_envelope(-32001, "the grant does not cover journal.read"),
            "refused",
        ),
        (
            error_envelope(-32602, "journal.read: `limit` is between 1 and 200 rows"),
            "refused",
        ),
        (
            json!({ "id": 1, "result": { "isError": true, "content": [] } }),
            "refused",
        ),
        (
            json!({ "id": 1, "result": { "hello": "world" } }),
            "malformed",
        ),
    ];
    let path = format!("/journal/read?device={b}");
    let mut rows_before = ingress_rows(&door).len();
    for (index, (answer, reason)) in cases.into_iter().enumerate() {
        forwarder.set_ok(answer);
        let (status, body, _) = get(&door, Some(&cookie), &path).await;
        assert_eq!(
            status, 200,
            "case {index}: an answered unknown is 200: {body}"
        );
        assert_eq!(body["unknown"], true, "case {index}: {body}");
        assert_eq!(body["reason"], reason, "case {index}: {body}");
        assert_eq!(body["device"], b);
        assert_eq!(body["journal"], false);
        assert_eq!(body["rows"], json!([]));
        assert_eq!(body["read_at_ms"], clock);
        let rows = ingress_rows(&door);
        assert_eq!(
            rows.len(),
            rows_before + 1,
            "case {index}: the attempt still writes one ingress row"
        );
        assert_eq!(rows.last().unwrap()["status"], 200);
        rows_before += 1;
    }
    assert!(door.index_rows().is_empty());
}

/// **A TARGET THAT ANSWERED `journal:false` IS A 200 VIEW WITH `journal:false`, NOT UNKNOWN.**
#[tokio::test]
async fn a_journal_false_answer_is_a_200_view_without_unknown() {
    let clock = real_now();
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(control, Some(forwarder.clone()), None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let b = remote_id();
    forwarder.set_ok(json!({
        "id": 1,
        "result": { "journal": false, "oldest_seq": 0, "last_seq": 0, "rows": [], "more": false }
    }));
    let (status, body, _) = get(&door, Some(&cookie), &format!("/journal/read?device={b}")).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["journal"], false);
    assert_eq!(body["unknown"], false);
    assert!(body.get("reason").is_none());
    assert_eq!(body["rows"], json!([]));
    assert_eq!(ingress_rows(&door).len(), 1);

    forwarder.set_ok(json!({
        "id": 1,
        "result": {
            "journal": false,
            "day_start_ms": 10,
            "day_end_ms": 20,
            "oldest_seq": 0,
            "last_seq": 0,
            "scanned": 0,
            "more": false,
            "calls": {
                "console": { "calls": 0, "failed": 0 },
                "panel": { "calls": 0, "failed": 0 },
                "mesh": { "calls": 0, "failed": 0 },
                "loopback": { "calls": 0, "failed": 0 },
                "unknown": { "calls": 0, "failed": 0 }
            }
        }
    }));
    let (status, day, _) = get(
        &door,
        Some(&cookie),
        &format!("/journal/day?device={b}&from=10&to=20"),
    )
    .await;
    assert_eq!(status, 200, "{day}");
    assert_eq!(day["journal"], false);
    assert_eq!(day["unknown"], false);
    assert_eq!(day["day_start_ms"], 10);
    assert_eq!(day["day_end_ms"], 20);
    assert_eq!(ingress_rows(&door).len(), 2);
    assert!(door.index_rows().is_empty());
}

/// **TRANSPORT/DIAL/ROUTE FAILURES ARE CLOSED ERRORS, NEVER `unknown`; ONLY STARTED ATTEMPTS
/// WRITE ONE INGRESS ROW.**
#[tokio::test]
async fn closed_failures_are_never_unknown_and_rows_follow_attempts() {
    let clock = real_now();
    let forwarder = FakeForwarder::new();
    let control = Arc::new(FakeControl::new(
        &self_id(),
        vec![device(&remote_id(), &remote_peer())],
    ));
    let door = door_for(read_state(control, Some(forwarder.clone()), None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let b = remote_id();
    let read_path = format!("/journal/read?device={b}");
    let read_too_large = json!({
        "id": 1,
        "error": { "jsonrpc": "2.0", "id": 1, "error": { "code": -32004, "message": "read_too_large" } }
    });
    // (error, expected status, expected closed code, writes a row?)
    let cases: [(ReadDialError, u16, &'static str, bool); 6] = [
        (ReadDialError::PreDial, 502, "bad_gateway", false),
        (ReadDialError::Unavailable, 503, "unavailable", false),
        (ReadDialError::TooLarge, 413, "payload_too_large", false),
        (ReadDialError::Timeout, 504, "device timeout", true),
        (ReadDialError::Transport, 503, "device not connected", true),
        (ReadDialError::BadAnswer, 502, "bad_gateway", true),
    ];
    let mut rows_before = ingress_rows(&door).len();
    for (error, status_code, code, writes_row) in cases {
        forwarder.set_err(error);
        let answer = door.call("GET", &read_path, Some(&cookie), "").await;
        assert_eq!(status_of(&answer), status_code, "{error:?}: {answer}");
        let body = json_of(&answer);
        assert_eq!(body["error"], code, "{error:?}: {body}");
        assert!(
            body.get("unknown").is_none(),
            "{error:?}: closed is not unknown: {body}"
        );
        let rows = ingress_rows(&door);
        if writes_row {
            assert_eq!(
                rows.len(),
                rows_before + 1,
                "{error:?}: one row for a started attempt"
            );
            assert_eq!(rows.last().unwrap()["status"], status_code);
            assert_eq!(rows.last().unwrap()["route"], "journal.read");
            assert_eq!(rows.last().unwrap()["target"], remote_peer());
            rows_before += 1;
        } else {
            assert_eq!(
                rows.len(),
                rows_before,
                "{error:?}: a pre-dial refusal writes no row"
            );
        }
    }

    // A target answer that itself says the document was too large: closed 502, one row.
    forwarder.set_ok(read_too_large);
    let answer = door.call("GET", &read_path, Some(&cookie), "").await;
    assert_eq!(status_of(&answer), 502, "{answer}");
    let body = json_of(&answer);
    assert_eq!(body["error"], "read_too_large", "{body}");
    assert!(body.get("unknown").is_none());
    let rows = ingress_rows(&door);
    assert_eq!(rows.len(), rows_before + 1);
    assert_eq!(rows.last().unwrap()["status"], 502);

    // A reply that is not one {id, result|error} envelope: closed 502 and one row.
    forwarder.set_ok(json!({ "weird": true }));
    let answer = door.call("GET", &read_path, Some(&cookie), "").await;
    assert_eq!(status_of(&answer), 502, "{answer}");
    assert_eq!(json_of(&answer)["error"], "bad_gateway");
    assert_eq!(ingress_rows(&door).len(), rows_before + 2);
    assert!(
        door.index_rows().is_empty(),
        "closed failures write no hub audit row"
    );
}

/// **PRESENCE `Offline` REFUSES WITH ZERO DIAL AND ZERO ROW; A PREPARE REFUSAL DIALS NOTHING.**
#[tokio::test]
async fn offline_presence_and_prepare_refusals_refuse_before_any_dial() {
    let clock = real_now();
    let b = remote_id();
    let offline_forwarder = FakeForwarder::new();
    let offline_control = Arc::new(
        FakeControl::new(&self_id(), vec![device(&b, &remote_peer())])
            .with_presence(ReadPresence::Offline),
    );
    let door = door_for(read_state(
        offline_control.clone(),
        Some(offline_forwarder.clone()),
        None,
        clock,
    ))
    .await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let answer = door
        .call(
            "GET",
            &format!("/journal/read?device={b}"),
            Some(&cookie),
            "",
        )
        .await;
    assert_eq!(status_of(&answer), 503, "{answer}");
    assert_eq!(json_of(&answer)["error"], "device not connected");
    assert!(offline_forwarder.dials().is_empty(), "offline never dials");
    assert!(
        offline_control.prepared().is_empty(),
        "offline never mints a grant/route"
    );
    assert!(
        ingress_rows(&door).is_empty(),
        "offline writes no ingress row"
    );
    assert!(door.index_rows().is_empty());

    for (refusal, status_code, code) in [
        (PrepareReadRefusal::Unavailable, 503, "unavailable"),
        (PrepareReadRefusal::BadFacts, 502, "bad_gateway"),
    ] {
        let forwarder = FakeForwarder::new();
        let control = Arc::new(
            FakeControl::new(&self_id(), vec![device(&b, &remote_peer())]).with_refusal(refusal),
        );
        let door = door_for(read_state(control, Some(forwarder.clone()), None, clock)).await;
        let cookie = door.cookie(PrincipalRole::Operator);
        let answer = door
            .call(
                "GET",
                &format!("/journal/read?device={b}"),
                Some(&cookie),
                "",
            )
            .await;
        assert_eq!(status_of(&answer), status_code, "{refusal:?}: {answer}");
        assert_eq!(json_of(&answer)["error"], code, "{refusal:?}");
        assert!(forwarder.dials().is_empty(), "{refusal:?}: no dial");
        assert!(
            ingress_rows(&door).is_empty(),
            "{refusal:?}: no ingress row"
        );
        assert!(door.index_rows().is_empty());
    }
}

// ---------------------------------------------------------------------------------------------
// 6. Retired /denials and role gates
// ---------------------------------------------------------------------------------------------

/// **`/denials` IS RETIRED (404) AND A NON-HUB DOOR ANSWERS `403 hub_only` ON EVERY J ROW.**
#[tokio::test]
async fn denials_is_retired_and_non_hub_j_routes_are_hub_only() {
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, morning())).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let (status, body, _) = get(&door, Some(&cookie), "/denials").await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"], "entry_route_unknown");

    let node_control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let node_reads = read_state(node_control, None, None, morning());
    let node_door = test_support::control_door_with(move |state| {
        state.role = crate::config::Role::Node;
        state.reads = Some(Arc::new(node_reads));
    })
    .await;
    let node_cookie = node_door.cookie(PrincipalRole::Operator);
    for path in [
        "/audit",
        "/audit/export?from=0&to=1",
        "/audit/source",
        "/audit/day",
        "/journal/read?device=x",
        "/journal/day?device=x&from=0&to=1",
        "/audit/join?device=x&traces=a",
    ] {
        let answer = node_door.call("GET", path, Some(&node_cookie), "").await;
        assert_eq!(status_of(&answer), 403, "{path}: {answer}");
        assert_eq!(json_of(&answer)["error"], "hub_only", "{path}");
    }
    let answer = node_door
        .call("GET", "/denials", Some(&node_cookie), "")
        .await;
    assert_eq!(status_of(&answer), 404, "{answer}");
}

// ---------------------------------------------------------------------------------------------
// 7. T4a: the one index's writers are immediately visible and /fleet.today agrees with /audit/day
// ---------------------------------------------------------------------------------------------

/// **CONTROL ROWS, MCP ROWS AND `/fleet.today` ALL READ THE ONE INDEX: A ROW APPENDED THROUGH THE
/// SINK IS ALREADY VISIBLE TO `/audit`, AND `/fleet.today` COUNTS THE SAME DAY AS `/audit/day`.**
#[tokio::test]
async fn control_and_mcp_rows_are_visible_immediately_and_fleet_today_matches_audit_day() {
    // The injected clock runs a minute ahead of the hub's own: every row the real clock stamps
    // is inside the injected `[midnight, now)` day, while `/fleet` counts the same rows at the
    // real moment. Both reads see the same two rows and the same coverage.
    let now = real_now();
    let clock = now + 60_000;
    let control = Arc::new(FakeControl::new(&self_id(), Vec::new()));
    let door = door_for(read_state(control, None, None, clock)).await;
    let cookie = door.cookie(PrincipalRole::Operator);
    let hub = door.hub_node_id.clone();
    let trace = "ab".repeat(16);
    let row_ts = now.saturating_sub(5_000);

    // M3b's control rows go through `ControlAudit` → the same `AuditLog`.
    let control_row = ControlEntry {
        ts_ms: row_ts,
        kind: "grant",
        device_id: None,
        status: 200,
        detail: None,
        tool: None,
        txn: None,
        token_id: None,
        caller: None,
        machine_seq: None,
        trace: None,
        actor: None,
    };
    ControlAudit::append(&*door.audit_index, &control_row).await;

    // S4's mcp rows go through the `McpAuditSink` adapter, synchronously.
    let sink = McpCallAudit::new(Arc::clone(&door.audit_index));
    sink.record(McpAuditRow {
        kind: "mcp",
        device_id: Some(&hub),
        status: 200,
        detail: None,
        tool: Some("state.get"),
        token_id: Some("tok-1"),
        caller: Some(McpCaller::Client),
        trace: &trace,
        txn: None,
        machine_seq: None,
    });
    // The very next read sees both rows: no buffer, no tick.
    let (status, newest, _) = get(&door, Some(&cookie), "/audit?limit=2").await;
    assert_eq!(status, 200, "{newest}");
    let lines = newest.as_array().expect("a bare array");
    assert_eq!(lines.len(), 2, "{newest}");
    assert_eq!(
        lines[0]["kind"], "mcp",
        "the sink's row is newest: {newest}"
    );
    assert_eq!(lines[0]["device_id"], hub);
    assert_eq!(lines[0]["caller"], "client");
    assert_eq!(lines[0]["token_id"], "tok-1");
    assert_eq!(lines[0]["trace"], trace);
    assert_eq!(lines[0]["tool"], "state.get");
    assert_eq!(lines[0]["sentence"], "Read the machine's state");
    assert!(
        lines[0].get("ms").is_none(),
        "the live `ms` is never stored"
    );
    assert!(lines[0].get("txn").is_none(), "absent txn is omitted");
    assert!(
        lines[0].get("machine_seq").is_none(),
        "absent machine_seq is omitted"
    );
    assert_eq!(lines[1]["kind"], "grant");
    assert_eq!(lines[1]["sentence"], "Issued a grant");

    // `/audit/day` counts the device's day; `/fleet`'s `today` carries the same numbers.
    let (_, day_all, _) = get(&door, Some(&cookie), "/audit/day").await;
    assert_eq!(day_all["client_calls"], 1);
    assert_eq!(day_all["failed"], 0);
    assert_eq!(day_all["unattributed"], 1);
    assert_eq!(day_all["lines_read"], 2);
    let (_, day_device, _) = get(&door, Some(&cookie), &format!("/audit/day?device={hub}")).await;
    assert_eq!(day_device["client_calls"], 1);
    assert_eq!(day_device["failed"], 0);
    let fleet = door.call("GET", "/fleet", Some(&cookie), "").await;
    assert_eq!(status_of(&fleet), 200, "{fleet}");
    let fleet_rows = json_of(&fleet);
    let hub_row = fleet_rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == hub))
        .unwrap_or_else(|| panic!("the hub row in /fleet: {fleet}"));
    let today = &hub_row["today"];
    assert_eq!(today["client_calls"], day_device["client_calls"], "{today}");
    assert_eq!(today["failed"], day_device["failed"], "{today}");
    assert_eq!(today["since_ms"], day_device["since_ms"], "{today}");
    assert_eq!(today["bounded"], day_device["bounded"]);
    assert_eq!(today["scan_limit"], day_device["scan_limit"]);

    // The index is the one store: `/fleet`'s own control ingress row stays in events.jsonl.
    let reads_rows = ingress_rows(&door);
    assert!(
        reads_rows.iter().any(|row| row["route"] == "fleet.list"),
        "the control mount still writes its ingress row to events.jsonl: {reads_rows:?}"
    );
    assert!(
        door.index_rows()
            .iter()
            .all(|row| row["kind"] != "entry_route"),
        "no entry_route row is ever written into audit.db"
    );
}
