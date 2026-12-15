//! Shared forward mechanics for all three MCP doors: trace minting, the exact-frame pre-dial
//! budget, the one ingress row per attempt and the paired `mcp` audit hook.
//!
//! The mesh dial itself lives in `mesh.rs` (C2 shared step) and is driven through a small
//! [`GrantDialer`] trait so handlers can be tested without a mesh; the production adapter wraps
//! `crate::mesh::Dialer`. The payload builders here are the exact `{id, mcp, grant|principal,
//! subkey?, route, trace}` frame the grant dial will send, so the 1 MiB budget is measured on the
//! bytes that would go on the wire, not an estimate.

use std::time::Instant;

use serde_json::{Map, Value};

use summrise_protocol::{
    GrantEnvelope, PrincipalCredential, RouteGrantEnvelope, SubkeyCertificate,
};

use super::audit::{Caller, McpAuditRow, McpAuditSink};
use super::control::{DeviceRef, IssuedRoute};
use super::wire::unpack_mesh_answer;

/// The mesh frame bound: one request frame may not exceed 1 MiB.
pub(crate) const MAX_FRAME_BYTES: usize = summrise_mesh::frame::MAX_FRAME_BYTES;

/// Mint one 32-hex trace for a forward attempt (the join key shared by the ingress row, the
/// frame and the target audit pair).
pub(crate) fn mint_trace() -> String {
    crate::entry::auth::random_hex(16)
}

/// The mesh frame id for a request: its numeric JSON-RPC id when it has one, else the dialer's
/// next counter (the same rule `mesh::Dialer::dial_with` uses).
pub(crate) fn grant_frame_id(mcp: &Value, next_frame: u64) -> u64 {
    mcp.get("id").and_then(Value::as_u64).unwrap_or(next_frame)
}

/// The route value on the wire: the envelope with its optional certificate as a sibling member.
fn route_value(route: &IssuedRoute) -> Result<Value, serde_json::Error> {
    let mut value = serde_json::to_value(&route.envelope)?;
    if let Some(certificate) = &route.subkey {
        if let Some(member) = value.as_object_mut() {
            member.insert("subkey".to_owned(), certificate.to_value());
        }
    }
    Ok(value)
}

/// The exact payload of a grant-authority frame for one forward attempt.
pub(crate) fn grant_frame_payload(
    mcp: &Value,
    grant: &GrantEnvelope,
    grant_subkey: Option<&SubkeyCertificate>,
    route: &IssuedRoute,
    trace: &str,
    frame_id: u64,
) -> Result<Value, serde_json::Error> {
    let mut payload = Map::new();
    payload.insert(
        "id".to_owned(),
        mcp.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert("mcp".to_owned(), mcp.clone());
    payload.insert("grant".to_owned(), serde_json::to_value(grant)?);
    if let Some(certificate) = grant_subkey {
        payload.insert("subkey".to_owned(), certificate.to_value());
    }
    payload.insert("route".to_owned(), route_value(route)?);
    payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
    let _ = frame_id;
    Ok(Value::Object(payload))
}

/// The exact payload of a principal-authority frame for one forward attempt.
pub(crate) fn principal_frame_payload(
    mcp: &Value,
    principal: &PrincipalCredential,
    principal_subkey: Option<&SubkeyCertificate>,
    route: &IssuedRoute,
    trace: &str,
    frame_id: u64,
) -> Result<Value, serde_json::Error> {
    let mut payload = Map::new();
    payload.insert(
        "id".to_owned(),
        mcp.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert("mcp".to_owned(), mcp.clone());
    payload.insert("principal".to_owned(), serde_json::to_value(principal)?);
    if let Some(certificate) = principal_subkey {
        payload.insert("subkey".to_owned(), certificate.to_value());
    }
    payload.insert("route".to_owned(), route_value(route)?);
    payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
    let _ = frame_id;
    Ok(Value::Object(payload))
}

/// One serialized frame size over the wire cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameTooLarge {
    /// The size the frame would have had.
    pub bytes: usize,
}

/// Serialize the exact request frame and check it against the 1 MiB bound.
pub(crate) fn check_frame_budget(payload: &Value, frame_id: u64) -> Result<usize, FrameTooLarge> {
    let frame = summrise_mesh::Frame {
        kind: summrise_mesh::Kind::Req,
        id: frame_id,
        payload: payload.clone(),
    };
    let bytes = serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX);
    if bytes > MAX_FRAME_BYTES {
        Err(FrameTooLarge { bytes })
    } else {
        Ok(bytes)
    }
}

/// The outcome of one forward attempt that reached (or failed to reach) its target.
#[derive(Debug)]
pub(crate) enum ForwardError {
    /// No route / prepare material: closed 503, no dial, no row.
    Unavailable,
    /// The exact frame exceeded 1 MiB: closed 413, no dial, no row.
    TooLarge,
    /// The dial or answer failed: one ingress row at 502, closed `unreachable`.
    Unreachable,
    /// The peer answered a shape that is not one `{id, result|error}` envelope: one ingress row at
    /// 502, closed `bad_gateway`.
    BadAnswer,
}

/// What one dial returned, as the shared forward path sees it.
#[derive(Debug)]
pub(crate) struct Dialed {
    /// The raw `{id, result|error}` payload from the peer.
    pub payload: Value,
}

/// The mesh dial seam: open one unary channel, send one grant-authority frame, return the answer.
///
/// The production adapter wraps `mesh::Dialer` (which writes no ingress row: the caller owns it).
#[axum::async_trait]
pub(crate) trait GrantDialer: Send + Sync {
    /// Dial one target with a grant authority (presented or child) and the one-shot route.
    async fn dial_grant(
        &self,
        route: &RouteGrantEnvelope,
        grant: &GrantEnvelope,
        grant_subkey: Option<&SubkeyCertificate>,
        route_subkey: Option<&SubkeyCertificate>,
        mcp: Value,
        trace: &str,
    ) -> Result<Dialed, ()>;
}

/// One forward attempt: its trace, target, route id and audit facts.
///
/// The attempt is created immediately before the dial (after every pre-dial refusal and budget
/// check). [`Attempt::finish`] writes exactly one `entry_route` row and one `mcp` audit row, so a
/// handler cannot write two ingress rows or drop the pair.
pub(crate) struct Attempt<'a> {
    /// The 32-hex trace minted for this attempt.
    pub(crate) trace: String,
    /// The resolved target (peer id for ingress, wire id for audit).
    pub(crate) target: &'a DeviceRef,
    /// The matrix route id (`mcp.aggregate`, `mcp.device`, `mcp.proxy`).
    pub(crate) route: crate::entry::routes::RouteId,
    ingress_audit: &'a crate::mcp::Audit,
    sink: &'a dyn McpAuditSink,
    caller: Option<Caller>,
    token_id: Option<&'a str>,
    tool: Option<&'a str>,
    started: Instant,
}

impl<'a> Attempt<'a> {
    /// Begin one forward attempt; mints a fresh trace and starts the latency clock.
    pub(crate) fn begin(
        target: &'a DeviceRef,
        route: crate::entry::routes::RouteId,
        ingress_audit: &'a crate::mcp::Audit,
        sink: &'a dyn McpAuditSink,
        caller: Option<Caller>,
        token_id: Option<&'a str>,
        tool: Option<&'a str>,
    ) -> Self {
        Attempt {
            trace: mint_trace(),
            target,
            route,
            ingress_audit,
            sink,
            caller,
            token_id,
            tool,
            started: Instant::now(),
        }
    }

    /// Write the one ingress row and the paired `mcp` audit row.
    ///
    /// `bytes` is the response body length (`0` on a dial failure); `detail` is the console's
    /// bounded reason where one exists. Never fails the caller: audit loss is not a retry reason.
    pub(crate) async fn finish(self, status: u16, bytes: u64, detail: Option<&str>) {
        let latency_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::entry::audit::record(
            self.ingress_audit,
            crate::entry::audit::Ingress {
                request_id: &self.trace,
                target: &self.target.peer_id,
                route: self.route,
                status,
                bytes,
                latency_ms,
            },
        )
        .await;
        self.sink.record(McpAuditRow {
            kind: "mcp",
            device_id: Some(&self.target.wire_id),
            status,
            detail,
            tool: self.tool,
            token_id: self.token_id,
            caller: self.caller,
            trace: &self.trace,
            txn: None,
            machine_seq: None,
        });
    }
}

/// Write one S4-owned `denied` row (pre-control refusal) with a fresh non-ingress trace.
///
/// Returns the trace so a caller can log or test it. Every denied attempt gets exactly one row;
/// control-decided denials are written by control's `record_denied`, never here.
pub(crate) fn record_denied(
    sink: &dyn McpAuditSink,
    device_id: Option<&str>,
    status: u16,
    detail: &str,
    tool: Option<&str>,
    token_id: Option<&str>,
    caller: Option<Caller>,
) -> String {
    let trace = mint_trace();
    sink.record(McpAuditRow {
        kind: "denied",
        device_id,
        status,
        detail: Some(detail),
        tool,
        token_id,
        caller,
        trace: &trace,
        txn: None,
        machine_seq: None,
    });
    trace
}

/// Unwrap one mesh answer, turning a broken envelope into the closed `bad_gateway` refusal.
pub(crate) fn unwrap_answer(answer: Value) -> Result<Value, ForwardError> {
    unpack_mesh_answer(answer).map_err(|_| ForwardError::BadAnswer)
}

/// One dial attempt through the seam, returning the unwrapped JSON-RPC body.
pub(crate) async fn dial_and_unwrap(
    dialer: &dyn GrantDialer,
    route: &IssuedRoute,
    grant: &GrantEnvelope,
    grant_subkey: Option<&SubkeyCertificate>,
    mcp: Value,
    trace: &str,
) -> Result<Value, ForwardError> {
    let dialed = dialer
        .dial_grant(
            &route.envelope,
            grant,
            grant_subkey,
            route.subkey.as_ref(),
            mcp,
            trace,
        )
        .await
        .map_err(|_| ForwardError::Unreachable)?;
    unwrap_answer(dialed.payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::audit::tests::RecordedAudit;
    use super::super::wire::unpack_mesh_answer;
    use crate::test_support::TempDir;
    use axum::http::Method;
    use serde_json::json;
    use summrise_core::grant::Grant;
    use summrise_protocol::{
        GrantEnvelope, RouteGrantEnvelope, RouteGrantV1, ServiceName, ServiceRef, SubkeyCertificate,
        UriScheme,
    };

    fn grant() -> GrantEnvelope {
        GrantEnvelope {
            grant: Grant {
                device_id: "bb".repeat(32),
                tools: vec!["terminal.list".to_owned()],
                expires_at_ms: 9_999,
                allow_destructive: false,
                nonce: "cc".repeat(16),
                grant_epoch: 3,
            },
            signature: "dd".repeat(64),
        }
    }

    fn certificate() -> SubkeyCertificate {
        SubkeyCertificate {
            epoch: 3,
            public_key: "ee".repeat(32),
            issued_at_ms: 100,
            signature: "ff".repeat(64),
        }
    }

    fn route() -> IssuedRoute {
        IssuedRoute {
            envelope: RouteGrantEnvelope {
                route_grant: RouteGrantV1 {
                    v: 1,
                    id: "0123456789abcdef".to_owned(),
                    workspace: "22".repeat(16),
                    caller: "11".repeat(32),
                    target: "bb".repeat(32),
                    service: ServiceRef::new(
                        UriScheme::Mcp,
                        ServiceName::parse("runs.exec").expect("a service name"),
                    ),
                    grant_epoch: 3,
                    issued_at_ms: 1,
                    expires_at_ms: 9_999,
                    candidates: vec![],
                },
                signature: "33".repeat(64),
            },
            subkey: None,
        }
    }

    fn mcp() -> Value {
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"terminal.list","arguments":{}}})
    }

    fn route_id() -> crate::entry::routes::RouteId {
        crate::entry::routes::classify(&Method::POST, "/mcp/all")
            .expect("mcp.all is a matrix row")
            .id
    }

    #[test]
    fn trace_is_exactly_32_lowercase_hex_and_fresh_each_time() {
        let one = mint_trace();
        let two = mint_trace();
        assert_eq!(one.len(), 32);
        assert!(one.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(one, two);
    }

    #[test]
    fn the_grant_frame_is_the_exact_wire_shape_with_the_trace() {
        let grant = grant();
        let route = route();
        let payload = grant_frame_payload(&mcp(), &grant, None, &route, &mint_trace(), 7).unwrap();
        assert_eq!(payload["id"], 7);
        assert_eq!(payload["mcp"]["method"], "tools/call");
        assert_eq!(payload["grant"]["grant"]["device_id"], "bb".repeat(32));
        assert!(payload.get("principal").is_none());
        assert!(payload.get("subkey").is_none());
        assert_eq!(payload["route"]["route_grant"]["target"], "bb".repeat(32));
        assert_eq!(payload["trace"].as_str().unwrap().len(), 32);
        let mut keys: Vec<&str> = payload.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["grant", "id", "mcp", "route", "trace"]);
    }

    #[test]
    fn both_certificates_ride_in_their_two_distinct_slots() {
        let cert = certificate();
        let mut route = route();
        route.subkey = Some(cert.clone());
        let payload =
            grant_frame_payload(&mcp(), &grant(), Some(&cert), &route, &mint_trace(), 7).unwrap();
        assert_eq!(payload["subkey"]["epoch"], 3);
        assert_eq!(payload["route"]["subkey"]["epoch"], 3);
        assert!(payload["route"]["route_grant"].get("subkey").is_none());
    }

    #[test]
    fn the_principal_frame_carries_principal_not_grant() {
        let credential = PrincipalCredential::from_value(&json!({
            "assertion": {
                "assertion": {
                    "v": 1,
                    "workspace": "22".repeat(16),
                    "principal": "00".repeat(16),
                    "role": "operator",
                    "grant_epoch": 3,
                    "issued_at_ms": 1,
                    "expires_at_ms": 9_999,
                    "audience": "workspace",
                    "policy": "open",
                    "holder": "44".repeat(32),
                    "allow_destructive": false,
                    "nonce": "55".repeat(16)
                },
                "signature": "66".repeat(64)
            },
            "proof": {
                "proof": {
                    "v": 1,
                    "assertion_hash": "77".repeat(32),
                    "nonce": "88".repeat(16),
                    "issued_at_ms": 2,
                    "target": "page:0123456789abcdef0123456789abcdef",
                    "request_hash": "99".repeat(32)
                },
                "signature": "aa".repeat(64)
            }
        }))
        .expect("a valid credential shape");
        let payload = principal_frame_payload(
            &mcp(),
            &credential,
            Some(&certificate()),
            &route(),
            &mint_trace(),
            7,
        )
        .unwrap();
        assert!(payload.get("grant").is_none());
        assert!(payload["principal"]["assertion"].is_object());
        assert_eq!(payload["subkey"]["epoch"], 3);
        assert_eq!(payload["route"]["route_grant"]["v"], 1);
    }

    #[test]
    fn frame_id_prefers_the_numeric_jsonrpc_id_and_falls_back_to_the_counter() {
        assert_eq!(grant_frame_id(&mcp(), 0), 7);
        assert_eq!(grant_frame_id(&json!({"id":"abc"}), 0), 0);
        assert_eq!(grant_frame_id(&json!({"id":"abc"}), 41), 41);
        assert_eq!(grant_frame_id(&json!({}), 2), 2);
    }

    #[test]
    fn the_budget_is_measured_on_the_serialized_frame_against_one_mebibyte() {
        let mut small = mcp();
        small["params"]["arguments"]["pad"] = json!("x".repeat(1024));
        let frame_id = grant_frame_id(&small, 0);
        let payload = grant_frame_payload(&small, &grant(), None, &route(), &mint_trace(), frame_id).unwrap();
        let bytes = check_frame_budget(&payload, frame_id).unwrap();
        let frame = summrise_mesh::Frame {
            kind: summrise_mesh::Kind::Req,
            id: frame_id,
            payload,
        };
        assert_eq!(bytes, serde_json::to_vec(&frame).unwrap().len());
        assert!(bytes < MAX_FRAME_BYTES);
    }

    #[test]
    fn an_oversized_payload_reports_frame_too_large_at_the_exact_boundary() {
        let mut large = mcp();
        // A payload whose serialized frame is over the 1 MiB cap.
        large["params"]["arguments"]["pad"] = json!("x".repeat(MAX_FRAME_BYTES));
        let frame_id = grant_frame_id(&large, 0);
        let payload = grant_frame_payload(&large, &grant(), None, &route(), &mint_trace(), frame_id).unwrap();
        let error = check_frame_budget(&payload, frame_id).unwrap_err();
        assert!(error.bytes > MAX_FRAME_BYTES);
        assert_eq!(MAX_FRAME_BYTES, 1024 * 1024);
    }

    #[tokio::test]
    async fn one_finish_writes_one_ingress_row_and_one_mcp_row_sharing_the_trace() {
        let dir = TempDir::new("s4-forward-attempt");
        let audit = crate::mcp::Audit::new(dir.as_ref());
        let sink = RecordedAudit::new();
        let target = DeviceRef {
            wire_id: "aa".repeat(32),
            name: Some("Alpha".to_owned()),
            peer_id: "bb".repeat(32),
        };
        let attempt = Attempt::begin(
            &target,
            route_id(),
            &audit,
            &sink,
            Some(Caller::Client),
            Some("tok-1"),
            Some("terminal.list"),
        );
        let trace = attempt.trace.clone();
        assert_eq!(trace.len(), 32);
        attempt.finish(200, 512, None).await;

        let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let rows: Vec<Value> = events
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 1, "exactly one ingress row: {rows:?}");
        assert_eq!(rows[0]["kind"], "entry_route");
        assert_eq!(rows[0]["trace"], trace);
        assert_eq!(rows[0]["target"], "bb".repeat(32), "ingress names the peer id");
        assert_eq!(rows[0]["route"], "mcp.aggregate");
        assert_eq!(rows[0]["status"], 200);
        assert_eq!(rows[0]["bytes"], 512);
        assert!(rows[0]["latency_ms"].is_u64());

        assert_eq!(sink.count(), 1);
        let row = &sink.rows()[0];
        assert_eq!(row["kind"], "mcp");
        assert_eq!(row["device_id"], "aa".repeat(32), "audit names the wire id");
        assert_eq!(row["trace"], trace);
        assert_eq!(row["status"], 200);
        assert_eq!(row["tool"], "terminal.list");
        assert_eq!(row["token_id"], "tok-1");
        assert_eq!(row["caller"], "client");
    }

    #[tokio::test]
    async fn a_dial_failure_finish_records_zero_bytes_and_no_mcp_success() {
        let dir = TempDir::new("s4-forward-failure");
        let audit = crate::mcp::Audit::new(dir.as_ref());
        let sink = RecordedAudit::new();
        let target = DeviceRef {
            wire_id: "aa".repeat(32),
            name: None,
            peer_id: "bb".repeat(32),
        };
        let attempt = Attempt::begin(&target, route_id(), &audit, &sink, Some(Caller::Console), None, None);
        let trace = attempt.trace.clone();
        attempt.finish(502, 0, None).await;
        let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let row: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
        assert_eq!(row["status"], 502);
        assert_eq!(row["bytes"], 0);
        assert_eq!(row["trace"], trace);
        assert_eq!(sink.count(), 1);
        assert_eq!(sink.rows()[0]["status"], 502);
    }

    #[test]
    fn record_denied_writes_one_denied_row_with_a_fresh_trace_and_no_ingress() {
        let sink = RecordedAudit::new();
        let trace = record_denied(
            &sink,
            Some("aa"),
            403,
            "unknown",
            Some("terminal.list"),
            None,
            Some(Caller::Console),
        );
        assert_eq!(trace.len(), 32);
        assert_eq!(sink.count(), 1);
        let row = &sink.rows()[0];
        assert_eq!(row["kind"], "denied");
        assert_eq!(row["status"], 403);
        assert_eq!(row["detail"], "unknown");
        assert_eq!(row["trace"], trace);
        assert_eq!(row["caller"], "console");
    }

    #[test]
    fn unwrap_turns_a_broken_peer_answer_into_bad_answer() {
        let good = json!({"id": 1, "result": {"jsonrpc":"2.0","id":1,"result":{}}});
        assert_eq!(
            unwrap_answer(good).unwrap(),
            json!({"jsonrpc":"2.0","id":1,"result":{}})
        );
        assert!(matches!(unwrap_answer(json!({"id": 1})), Err(ForwardError::BadAnswer)));
        assert!(matches!(unwrap_answer(json!([])), Err(ForwardError::BadAnswer)));
        assert!(matches!(
            unpack_mesh_answer(json!({"id":1,"result":{},"error":{}})),
            Err(super::super::wire::UnpackError::NotEnvelope)
        ));
    }
}
