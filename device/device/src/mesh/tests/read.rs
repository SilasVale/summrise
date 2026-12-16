//! S4b T2: the target's internal unary journal read (`journal.read`/`journal.day`/`journal.get`),
//! end to end over the mesh with no console anywhere.
//!
//! Each read runs under the same grant + route admission as every mesh call, then directly through
//! the journal capability: one allow pair at the target (tool, mesh arrival, peer, trace as `call`,
//! no args/txn/token), **zero** journal rows, and an answer that is the capability's document
//! (`{"id","result": <doc>}`), never an MCP `tools/call` text envelope.
//!
//! Refusals keep the unary shape and exactly one deny pair each: a grant not covering the read, an
//! unknown `read` route, and a `read` route that does not name the request's tool. A document over
//! the mesh frame bound answers the closed `read_too_large` error and closes the pair; a normal
//! read never writes `call.*` journal rows.

use super::*;

use std::sync::Arc;

use summrise_bus::Bus;

use crate::entry::mcp::control::IssuedRoute;

/// One dialing device, one serving target with a journal, a broker and a relay.
struct ReadFixture {
    dialer_device: Device,
    target: Device,
    bus: Arc<Bus>,
    dialer: Dialer,
    route: RouteGrantEnvelope,
    route_seq: u64,
    serving: JoinHandle<Result<(), MeshError>>,
}

impl ReadFixture {
    async fn start(label: &str) -> ReadFixture {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, mut target) = ordered(
            device(&format!("{label}-a"), &broker, Some(relay)),
            device(&format!("{label}-b"), &broker, Some(relay)),
        );
        target.link.route = true;
        // The journal must exist before the serving task clones the server: the serving task holds
        // the clone it is spawned with.
        let bus = Arc::new(Bus::open(&target.config.data).expect("the target's journal opens"));
        target.server = target.server.clone().with_bus(Some(Arc::clone(&bus)));
        let serving = start_serving(&target).await;
        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
        ReadFixture {
            dialer_device,
            target,
            bus,
            dialer,
            route,
            route_seq: 0,
            serving,
        }
    }

    /// Publish a plain row, a traced call row and one untraced row for the journal to hold.
    fn publish_rows(&self) {
        self.bus
            .publish("session.opened", json!({ "n": 1 }))
            .expect("a row publishes");
        self.bus
            .publish_traced(
                summrise_bus::Plane::Control,
                "call.finished",
                None,
                Some("call-read-1"),
                json!({ "tool": "state.get", "ok": true, "door": "mesh" }),
            )
            .expect("a traced row publishes");
    }

    /// Dial one read: a fresh one-shot route, a child grant covering `grant_tools`, the `mcp`
    /// `tools/call` envelope and the raw `read` sibling. Returns the target's raw answer payload.
    async fn dial(
        &mut self,
        tool: &str,
        read_route: &str,
        args: Value,
        grant_tools: &[&str],
        trace: &str,
    ) -> Value {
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
        let grant = grant_for(
            &self.target.peer_id(),
            grant_tools,
            now_ms() as u64 + 60_000,
        );
        let frame_id = self.route_seq;
        let mcp = json!({
            "jsonrpc": "2.0",
            "id": frame_id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": args },
        });
        let issued = IssuedRoute {
            envelope: route.clone(),
            subkey: None,
        };
        let payload = crate::entry::mcp::forward::read_frame_payload(
            &mcp, &grant, None, &issued, trace, frame_id, read_route,
        )
        .expect("the read payload builds");
        timeout(
            PATIENCE,
            self.dialer
                .dial_entry_payload(&route, &signing().verifying_key(), frame_id, payload),
        )
        .await
        .expect("the dial timed out")
        .expect("the dial answers")
        .answer
    }
}

/// The one begin/end pair for `tool` in a target's audit log, joined by id.
fn pair_for(config: &Config, tool: &str) -> (Value, Value) {
    let lines = audit_lines(config);
    let begin = lines
        .iter()
        .find(|line| line["event"] == "begin" && line["tool"] == tool)
        .unwrap_or_else(|| panic!("a {tool} begin line: {lines:?}"))
        .clone();
    let id = begin["id"].as_u64().expect("the begin carries an id");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"].as_u64() == Some(id))
        .unwrap_or_else(|| panic!("a {tool} end line for {id}: {lines:?}"))
        .clone();
    (begin, end)
}

/// Count one tool's begin/end lines and the denied begins.
fn halves(config: &Config, tool: &str) -> (usize, usize, usize) {
    let lines = audit_lines(config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "begin" && line["tool"] == tool)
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

/// The amount of journal rows a target currently holds.
fn journal_rows(fixture: &ReadFixture) -> usize {
    fixture
        .bus
        .scan_newest(10_000)
        .expect("the journal scans")
        .len()
}

fn expected_document(fixture: &ReadFixture, tool: &str, args: &Value) -> Value {
    let arguments = args
        .as_object()
        .expect("the read arguments are an object")
        .clone();
    let text = match crate::capabilities::journal::call(tool, arguments, Some(fixture.bus.as_ref()))
    {
        Ok(text) => text,
        Err(_) => panic!("the journal capability answers"),
    };
    serde_json::from_str(&text).expect("the capability document is JSON")
}

/// **EACH READ ANSWERS THE CAPABILITY DOCUMENT UNDER ONE ALLOW PAIR AND WRITES NO JOURNAL ROWS.**
#[tokio::test]
async fn read_routes_answer_the_capability_document_under_one_allow_pair_and_no_journal_rows() {
    let mut fixture = ReadFixture::start("mesh-read").await;
    fixture.publish_rows();
    let before = journal_rows(&fixture);
    let now = now_ms() as u64;
    let cases = [
        ("journal.read", json!({ "limit": 10 })),
        (
            "journal.day",
            json!({ "day_start_ms": now.saturating_sub(60_000), "day_end_ms": now + 60_000 }),
        ),
        (
            "journal.get",
            json!({ "traces": ["call-read-1", "call-missing"] }),
        ),
    ];
    for (index, (tool, args)) in cases.iter().enumerate() {
        let trace = format!("{:032x}", 0xabc0 + index + 1);
        let answer = fixture
            .dial(tool, tool, args.clone(), &[tool], &trace)
            .await;
        assert_eq!(
            answer["id"],
            index as u64 + 1,
            "{tool}: the frame id echoes"
        );
        assert!(
            answer.get("error").is_none(),
            "{tool}: the read answers a result, not an error: {answer}"
        );
        assert_eq!(
            answer["result"],
            expected_document(&fixture, tool, args),
            "{tool}: the target relays the capability document directly (no tools/call envelope)"
        );
        let (begin, end) = pair_for(&fixture.target.config, tool);
        assert_eq!(begin["decision"], "allow", "{tool}: {begin}");
        assert_eq!(begin["transport"], "mesh", "{tool}: {begin}");
        assert_eq!(
            begin["peer"],
            fixture.dialer_device.peer_id(),
            "{tool}: {begin}"
        );
        assert_eq!(
            begin["call"], trace,
            "{tool}: the frame trace joins the pair: {begin}"
        );
        assert!(
            begin["args"].is_null(),
            "{tool}: a read pair carries no arguments: {begin}"
        );
        assert!(
            begin["token_id"].is_null(),
            "{tool}: no token on a grant read: {begin}"
        );
        assert!(
            begin["txn"].is_null(),
            "{tool}: no txn on a read pair: {begin}"
        );
        assert_eq!(end["ok"], true, "{tool}: {end}");
        assert_eq!(halves(&fixture.target.config, tool), (1, 1, 0), "{tool}");
    }
    assert!(
        audit_lines(&fixture.target.config)
            .iter()
            .all(|line| !line["tool"]
                .as_str()
                .is_some_and(|tool| tool.starts_with("call."))),
        "a read dispatches no MCP call and writes no call.* journal row"
    );
    assert_eq!(
        journal_rows(&fixture),
        before,
        "reading the journal writes zero new journal rows"
    );
    fixture.serving.abort();
}

/// **A GRANT THAT DOES NOT COVER THE READ IS REFUSED UNDER ONE DENY PAIR, ZERO JOURNAL ROWS.**
#[tokio::test]
async fn a_grant_not_covering_the_read_is_refused_with_one_deny_pair_and_no_journal_rows() {
    let mut fixture = ReadFixture::start("mesh-read-denied").await;
    fixture.publish_rows();
    let before = journal_rows(&fixture);
    let trace = "ab".repeat(16);
    let answer = fixture
        .dial(
            "journal.read",
            "journal.read",
            json!({ "limit": 10 }),
            &["state.get"],
            &trace,
        )
        .await;
    assert_eq!(
        answer["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "the admission refusal keeps the unary error shape: {answer}"
    );
    assert!(answer.get("result").is_none());
    assert_eq!(
        halves(&fixture.target.config, "journal.read"),
        (1, 1, 1),
        "one denied pair, no allow begin"
    );
    let (begin, end) = pair_for(&fixture.target.config, "journal.read");
    assert_eq!(begin["decision"], "deny");
    assert_eq!(end["ok"], false);
    assert_eq!(
        journal_rows(&fixture),
        before,
        "no journal row for a denied read"
    );
    fixture.serving.abort();
}

/// **AN UNKNOWN `read` ROUTE AND A TOOL MISMATCH EACH REFUSE POST-ADMISSION UNDER ONE DENY PAIR.**
#[tokio::test]
async fn unknown_read_route_and_tool_mismatch_are_refused_under_one_deny_pair_each() {
    let mut fixture = ReadFixture::start("mesh-read-malformed").await;
    fixture.publish_rows();
    let before = journal_rows(&fixture);

    // The grant admits `journal.read`, but the marker names a route the device does not serve.
    let trace = "cd".repeat(16);
    let answer = fixture
        .dial(
            "journal.read",
            "journal.nope",
            json!({ "limit": 10 }),
            &["journal.read"],
            &trace,
        )
        .await;
    assert_eq!(
        answer["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "an unknown read route is refused closed: {answer}"
    );
    assert_eq!(
        halves(&fixture.target.config, "journal.read"),
        (1, 1, 1),
        "one deny pair for the unknown route"
    );

    // The grant covers both tools, so admission passes; the marker's route and the request's tool
    // disagree, which is a malformed read request, not a capability call.
    let trace = "ef".repeat(16);
    let answer = fixture
        .dial(
            "journal.day",
            "journal.read",
            json!({ "day_start_ms": 1, "day_end_ms": 2 }),
            &["journal.read", "journal.day"],
            &trace,
        )
        .await;
    assert_eq!(
        answer["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "a tool/route mismatch is refused closed: {answer}"
    );
    assert_eq!(
        halves(&fixture.target.config, "journal.day"),
        (1, 1, 1),
        "one deny pair for the mismatch"
    );
    assert!(answer.get("result").is_none());
    assert_eq!(
        journal_rows(&fixture),
        before,
        "neither malformed read reached the journal capability or wrote a journal row"
    );
    fixture.serving.abort();
}

/// **A DOCUMENT LARGER THAN ONE MESH FRAME ANSWERS `read_too_large` AND CLOSES THE PAIR.**
#[tokio::test]
async fn a_read_document_over_the_frame_bound_answers_read_too_large() {
    let mut fixture = ReadFixture::start("mesh-read-large").await;
    // A journal row's `type` is echoed verbatim in a window summary; a huge kind makes the
    // capability's own document exceed the 1 MiB mesh bound without any payload body crossing.
    let huge = "x".repeat(1_100_000);
    fixture
        .bus
        .publish(&huge, json!({ "n": 1 }))
        .expect("the large-kind row publishes");
    let before = journal_rows(&fixture);
    let trace = "99".repeat(16);
    let answer = fixture
        .dial(
            "journal.read",
            "journal.read",
            json!({ "limit": 10 }),
            &["journal.read"],
            &trace,
        )
        .await;
    assert_eq!(
        answer["error"]["error"]["code"], -32004,
        "the target's closed read_too_large code: {answer}"
    );
    assert_eq!(answer["error"]["error"]["message"], "read_too_large");
    assert!(answer.get("result").is_none());
    assert_eq!(
        halves(&fixture.target.config, "journal.read"),
        (1, 1, 0),
        "one allow pair closed by the bound"
    );
    let (begin, end) = pair_for(&fixture.target.config, "journal.read");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "read_too_large");
    assert_eq!(
        journal_rows(&fixture),
        before,
        "the oversized answer wrote no journal row"
    );
    fixture.serving.abort();
}

/// **A READ FRAME NEEDS A GRANT: A FRAME WITH NO GRANT IS REFUSED WITH ONE DENY PAIR.**
#[tokio::test]
async fn a_read_frame_without_a_grant_is_refused_before_any_doc() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, mut target) = ordered(
        device("mesh-read-nogrant-a", &broker, Some(relay)),
        device("mesh-read-nogrant-b", &broker, Some(relay)),
    );
    target.link.route = true;
    let bus = Arc::new(Bus::open(&target.config.data).expect("the target's journal opens"));
    target.server = target.server.clone().with_bus(Some(Arc::clone(&bus)));
    let serving = start_serving(&target).await;
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let mut route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
    route.route_grant.id = "5b00ffff00000001".to_owned();
    route.route_grant.issued_at_ms = now_ms();
    route.route_grant.expires_at_ms = now_ms() + 30_000;
    let signature = signing().sign(route.route_grant.canonical_message().as_bytes());
    let route = RouteGrantEnvelope {
        route_grant: route.route_grant,
        signature: hex(&signature.to_bytes()),
    };
    let mcp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "journal.read", "arguments": { "limit": 10 } },
    });
    // A raw payload with the read marker and route, but deliberately no `grant`.
    let payload = json!({
        "id": 1,
        "mcp": mcp,
        "route": serde_json::to_value(&route).expect("the route serializes"),
        "trace": "11".repeat(16),
        "read": { "route": "journal.read" },
    });
    let answer = timeout(
        PATIENCE,
        dialer.dial_entry_payload(&route, &signing().verifying_key(), 1, payload),
    )
    .await
    .expect("the dial timed out")
    .expect("the dial answers")
    .answer;
    assert_eq!(
        answer["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "a read without a grant is refused at admission: {answer}"
    );
    let (begin, end) = pair_for(&target.config, "journal.read");
    assert_eq!(begin["decision"], "deny");
    assert_eq!(end["ok"], false);
    assert_eq!(bus.scan_newest(10_000).expect("scan").len(), 0);
    serving.abort();
}

/// **A PRINCIPAL-ADMITTED READ MARKER IS REFUSED, NOT RUN WITHOUT A GRANT.** A portable principal
/// carries no grant; the read route requires grant authority, so the target writes one deny pair
/// whose `end` names `read_requires_grant`, answers the closed error envelope, and runs no
/// capability (zero journal rows, no call).
#[allow(clippy::await_holding_lock)] // the pin guard serialises with the other process-pin tests
#[tokio::test]
async fn a_principal_read_frame_is_refused_with_read_requires_grant_and_no_journal_rows() {
    // The mesh principal door verifies against the process workspace pin; hold the pin lock and
    // seed the fixture workspace so no other pin test can move it underneath this one.
    let _pin_guard = crate::node::EPOCH_TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let workspace = "ab".repeat(16);
    crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace, 1));

    let mut fixture = ReadFixture::start("mesh-read-principal").await;
    fixture.publish_rows();
    let before = journal_rows(&fixture);
    let trace = "12".repeat(16);
    // A fresh one-shot route, root-signed as the target fixture pins.
    let mut grant_route = fixture.route.route_grant.clone();
    grant_route.id = "5b00ffff00000002".to_owned();
    grant_route.issued_at_ms = now_ms();
    grant_route.expires_at_ms = now_ms() + 30_000;
    let signature = signing().sign(grant_route.canonical_message().as_bytes());
    let route = RouteGrantEnvelope {
        route_grant: grant_route,
        signature: hex(&signature.to_bytes()),
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "journal.read", "arguments": { "limit": 10 } },
    });
    let principal = super::principal::principal_for(&fixture.target.peer_id(), &request);
    // A frame with a principal and a read marker, deliberately with no grant.
    let payload = json!({
        "id": 1,
        "mcp": request,
        "principal": principal,
        "route": serde_json::to_value(&route).expect("the route serializes"),
        "trace": trace,
        "read": { "route": "journal.read" },
    });
    let answer = timeout(
        PATIENCE,
        fixture
            .dialer
            .dial_entry_payload(&route, &signing().verifying_key(), 1, payload),
    )
    .await
    .expect("the dial timed out")
    .expect("the dial answers")
    .answer;
    assert_eq!(
        answer["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "a read frame needs a grant and route: {answer}"
    );
    assert_eq!(
        answer["error"]["error"]["message"], "a read frame needs a grant and route",
        "the closed read_requires_grant sentence: {answer}"
    );
    assert!(answer.get("result").is_none());
    assert_eq!(
        halves(&fixture.target.config, "journal.read"),
        (1, 1, 1),
        "one deny pair and no allow begin"
    );
    let (begin, end) = pair_for(&fixture.target.config, "journal.read");
    assert_eq!(begin["decision"], "deny");
    assert_eq!(begin["tool"], "journal.read");
    assert_eq!(begin["transport"], "mesh");
    assert_eq!(begin["peer"], fixture.dialer_device.peer_id());
    assert!(
        begin["args"].is_null(),
        "the refusal line carries no arguments: {begin}"
    );
    assert_eq!(end["ok"], false);
    assert_eq!(
        end["error_kind"], "read_requires_grant",
        "the end line names the read-specific refusal: {end}"
    );
    assert_eq!(
        journal_rows(&fixture),
        before,
        "the refused read ran no capability and wrote no journal row"
    );
    assert!(
        audit_lines(&fixture.target.config)
            .iter()
            .all(|line| !line["tool"]
                .as_str()
                .is_some_and(|tool| tool.starts_with("call."))),
        "no call.* row was written"
    );
    fixture.serving.abort();
}
