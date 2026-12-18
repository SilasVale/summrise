//! The entry's one ingress row: a routing record, never a decision.
//!
//! The entry relays a control-plane call; it does not authorize it. The control plane re-verifies
//! the assertion and runs the one authorize pass, so the entry must not write a second decision.
//! This row is what lets a reader join the two records: it carries the same request id (`trace`)
//! as the control plane's row, and nothing that could be mistaken for a verdict.
//!
//! The proxy half that calls [`record`] in production is C3-4's relay ([`super::proxy`]): every
//! attempt that reached upstream writes exactly one row here.

use serde::Serialize;

use crate::entry::routes::RouteId;
use crate::mcp::Audit;

/// The row's one kind. A reader that filters `entry_route` gets exactly the entry's ingress rows.
pub(crate) const KIND: &str = "entry_route";

/// The most of a target the row keeps. A device id is 64 hex and a host name is shorter; the cap
/// is a flood guard, not a format.
const TARGET_MAX: usize = 128;

/// The request id's exact length: the wire's `<32 hex>` (`entry.request.v1`).
const REQUEST_ID_LEN: usize = 32;

/// One entry ingress row, as it is written to `events.jsonl`.
///
/// The field set is closed on purpose: the kind, the join key, the routed facts and the outcome.
/// There is no decision, no begin/end pair, no path, body, credential or workspace.
#[derive(Debug, Serialize)]
pub(crate) struct EntryRouteRow<'a> {
    /// When the row was written, in Unix milliseconds (the other audit lines' clock).
    pub(crate) ts_ms: i64,
    /// Always [`KIND`].
    pub(crate) kind: &'static str,
    /// The request id shared with the control plane's row.
    pub(crate) trace: &'a str,
    /// The peer the route named.
    pub(crate) target: &'a str,
    /// The matrix id (`fleet.list`), never the raw path.
    pub(crate) route: &'a str,
    /// The upstream answer's status.
    pub(crate) status: u16,
    /// The relayed response body's length.
    pub(crate) bytes: u64,
    /// How long the upstream exchange took.
    pub(crate) latency_ms: u64,
    /// The `tools/call` tool name when the route is an MCP forward; absent for other routes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'a str>,
    /// The closed failure cause when the attempt failed (`timeout`, `unreachable`, `bad_gateway`,
    /// `cancelled`); absent on success. A 5xx row without a cause cannot be diagnosed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cause: Option<&'a str>,
    /// The bounded per-stage timings for an MCP forward attempt (O10); absent on other rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stages: Option<McpStageTimings>,
}

/// The bounded phase timings of one forwarded MCP call (O10). Every field is milliseconds and
/// absent when the phase did not apply (a pre-dial refusal has no dial/wait; a fake dialer has no
/// split connect/wait). One row, no payloads.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub(crate) struct McpStageTimings {
    /// Gateway: token/credential authentication and scope checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) auth_ms: Option<u64>,
    /// Gateway: target resolution (device -> peer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) lookup_ms: Option<u64>,
    /// Gateway: child grant and one-shot route preparation, plus route verification.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) prepare_ms: Option<u64>,
    /// Gateway: mesh connect (channel open) to the target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dial_ms: Option<u64>,
    /// Gateway: frame send and waiting for the target's answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) wait_ms: Option<u64>,
    /// Gateway: shaping the target answer and writing the audit rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) response_ms: Option<u64>,
    /// Target: admission and authorization before the tool is invoked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) admission_ms: Option<u64>,
    /// Target: the tool execution up to the tool's answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) execute_ms: Option<u64>,
    /// Target: serializing the answer for the mesh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) encode_ms: Option<u64>,
}

/// One target-side MCP stage row: how long admission, execution and encoding took, with the
/// trace, tool, outcome/cause and whether the tool may have run.
#[derive(Debug, Serialize)]
pub(crate) struct McpStageRow<'a> {
    pub(crate) ts_ms: i64,
    /// Always [`MCP_STAGE_KIND`]; additive to the existing audit rows.
    pub(crate) kind: &'static str,
    /// `gateway` or `target`.
    pub(crate) side: &'static str,
    pub(crate) trace: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'a str>,
    pub(crate) status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cause: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) may_have_run: Option<bool>,
    pub(crate) total_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) admission_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) execute_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) encode_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) auth_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) lookup_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) prepare_ms: Option<u64>,
}

/// The one additive row kind for target-side (and pre-dial gateway) stage timings.
pub(crate) const MCP_STAGE_KIND: &str = "mcp_stage";

/// The facts one ingress row names, before bounding.
pub(crate) struct Ingress<'a> {
    /// The request id minted for this relayed request (32 lowercase hex).
    pub(crate) request_id: &'a str,
    /// The control-plane peer the route named.
    pub(crate) target: &'a str,
    /// The matrix row that was relayed.
    pub(crate) route: RouteId,
    /// The upstream answer's status.
    pub(crate) status: u16,
    /// The relayed response body's length.
    pub(crate) bytes: u64,
    /// How long the upstream exchange took.
    pub(crate) latency_ms: u64,
    /// The `tools/call` tool name, when the route is an MCP forward.
    pub(crate) tool: Option<&'a str>,
    /// The closed failure cause, when the attempt failed.
    pub(crate) cause: Option<&'a str>,
    /// The bounded per-stage timings, when recorded.
    pub(crate) stages: Option<McpStageTimings>,
}

/// Write the entry's one ingress row for a relayed request.
///
/// Returns whether the row was written. Like every audit write it never fails the call: a lost
/// row is a lost correlation, not a reason to retry a side effect. The request id is the one
/// exception to "bound, never refuse": it is the join key, so a row that could not carry it
/// exactly would be worse than no row.
pub(crate) async fn record(audit: &Audit, ingress: Ingress<'_>) -> bool {
    record_route_with(
        audit,
        ingress.request_id,
        ingress.target,
        ingress.route.as_str(),
        ingress.status,
        ingress.bytes,
        ingress.latency_ms,
        ingress.tool,
        ingress.cause,
        ingress.stages,
    )
    .await
}

/// Write the same one ingress row for a relay whose route is not a matrix row (S3b's remote
/// `events.follow` dial uses the internal route name; no matrix row carries it).
pub(crate) async fn record_route(
    audit: &Audit,
    request_id: &str,
    target: &str,
    route: &str,
    status: u16,
    bytes: u64,
    latency_ms: u64,
) -> bool {
    record_route_with(
        audit,
        request_id,
        target,
        route,
        status,
        bytes,
        latency_ms,
        None,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn record_route_with(
    audit: &Audit,
    request_id: &str,
    target: &str,
    route: &str,
    status: u16,
    bytes: u64,
    latency_ms: u64,
    tool: Option<&str>,
    cause: Option<&str>,
    stages: Option<McpStageTimings>,
) -> bool {
    if !is_request_id(request_id) {
        return false;
    }
    let row = EntryRouteRow {
        ts_ms: crate::http::now_ms(),
        kind: KIND,
        trace: request_id,
        target: bound(target, TARGET_MAX),
        route,
        status,
        bytes,
        latency_ms,
        tool,
        cause,
        stages,
    };
    audit.record_entry_route(&row).await
}

/// Write one `mcp_stage` row (target phase timings, or a gateway pre-dial failure).
pub(crate) async fn record_stages(audit: &Audit, row: &McpStageRow<'_>) -> bool {
    audit.record_stage(row).await
}

/// Exactly 32 lowercase hex: the wire's request id, which both rows join on.
fn is_request_id(id: &str) -> bool {
    id.len() == REQUEST_ID_LEN
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// At most `max` bytes of `value`, cut on a character boundary.
fn bound(value: &str, max: usize) -> &str {
    if value.len() <= max {
        return value;
    }
    let mut end = max;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::Value;

    use super::*;
    use crate::mcp::Arrival;
    use crate::test_support::TempDir;

    /// A well-formed request id: 32 lowercase hex.
    const REQUEST: &str = "0123456789abcdef0123456789abcdef";

    fn target() -> String {
        "cd".repeat(32)
    }

    /// A real matrix row, so the row carries a real id rather than a test-only string.
    fn fleet() -> RouteId {
        crate::entry::routes::MATRIX
            .iter()
            .find(|route| route.id.as_str() == "fleet.list")
            .expect("the matrix names fleet.list")
            .id
    }

    fn ingress<'a>(request_id: &'a str, target: &'a str) -> Ingress<'a> {
        Ingress {
            request_id,
            target,
            route: fleet(),
            status: 200,
            bytes: 42,
            latency_ms: 3,
            tool: None,
            cause: None,
            stages: None,
        }
    }

    /// Every line of the audit file, parsed. One line is one row.
    fn rows(dir: &TempDir) -> Vec<Value> {
        let contents = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
        contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect()
    }

    #[tokio::test]
    async fn the_entry_writes_exactly_one_ingress_row_and_no_authorization_row() {
        let dir = TempDir::new("entry-ingress-one");
        let audit = Audit::new(dir.as_ref());
        assert!(record(&audit, ingress(REQUEST, &target())).await);

        let rows = rows(&dir);
        assert_eq!(rows.len(), 1, "one row: {rows:?}");
        let row = &rows[0];
        assert_eq!(row["kind"], "entry_route");
        assert_ne!(row["kind"], "mcp");
        assert!(
            row.get("decision").is_none(),
            "the entry writes no decision: {row}"
        );
        assert!(row.get("event").is_none(), "not a begin/end pair: {row}");
        assert_eq!(row["trace"], REQUEST);
        assert_eq!(row["target"], target());
        assert_eq!(row["route"], "fleet.list");
        assert_eq!(row["status"], 200);
        assert_eq!(row["bytes"], 42);
        assert_eq!(row["latency_ms"], 3);
        assert!(
            row["ts_ms"].as_i64().is_some(),
            "a millisecond clock: {row}"
        );
    }

    #[tokio::test]
    async fn the_ingress_row_has_a_closed_field_set() {
        let dir = TempDir::new("entry-ingress-fields");
        let audit = Audit::new(dir.as_ref());
        assert!(record(&audit, ingress(REQUEST, &target())).await);

        let rows = rows(&dir);
        let mut keys: Vec<&str> = rows[0]
            .as_object()
            .expect("a row is an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "bytes",
                "kind",
                "latency_ms",
                "route",
                "status",
                "target",
                "trace",
                "ts_ms"
            ],
            "the row names no path, body, credential or workspace"
        );
    }

    #[tokio::test]
    async fn a_refused_reply_is_still_one_row_and_still_no_decision() {
        let dir = TempDir::new("entry-ingress-refused");
        let audit = Audit::new(dir.as_ref());
        let target = target();
        let mut facts = ingress(REQUEST, &target);
        facts.status = 403;
        facts.bytes = 0;
        assert!(record(&audit, facts).await);

        let rows = rows(&dir);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["status"], 403);
        assert!(rows[0].get("decision").is_none(), "{}", rows[0]);
    }

    #[tokio::test]
    async fn a_request_id_that_is_not_32_lowercase_hex_writes_nothing() {
        let upper = "A".repeat(32);
        let not_hex = "g".repeat(32);
        let short = "0".repeat(31);
        let long = "0".repeat(33);
        for bad in [
            "",
            upper.as_str(),
            not_hex.as_str(),
            short.as_str(),
            long.as_str(),
        ] {
            let dir = TempDir::new("entry-ingress-bad-id");
            let audit = Audit::new(dir.as_ref());
            assert!(!record(&audit, ingress(bad, &target())).await, "{bad:?}");
            assert!(rows(&dir).is_empty(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn an_oversized_target_is_cut_to_the_cap_on_a_character_boundary() {
        let dir = TempDir::new("entry-ingress-target");
        let audit = Audit::new(dir.as_ref());
        let long = "é".repeat(10_000);
        assert!(record(&audit, ingress(REQUEST, &long)).await);

        let rows = rows(&dir);
        let kept = rows[0]["target"].as_str().expect("a string");
        assert!(kept.len() <= TARGET_MAX, "{} bytes", kept.len());
        assert!(
            kept.chars().all(|c| c == 'é'),
            "{kept:?} is cut mid-character"
        );
    }

    #[tokio::test]
    async fn the_ingress_row_and_the_control_plane_row_share_the_request_id() {
        let dir = TempDir::new("entry-ingress-join");
        let audit = Audit::new(dir.as_ref());
        // The control plane's row for the same relayed call: its one begin line carries the
        // request id as `call`.
        assert!(
            audit
                .begin_traced(
                    1,
                    1_000,
                    "fleet.list",
                    "allow",
                    Arrival::Mesh,
                    None,
                    None,
                    None,
                    None,
                    Some(REQUEST),
                    false,
                )
                .await
        );
        assert!(record(&audit, ingress(REQUEST, &target())).await);

        let rows = rows(&dir);
        assert_eq!(rows.len(), 2, "{rows:?}");
        let joined: Vec<&Value> = rows
            .iter()
            .filter(|row| row["call"] == REQUEST || row["trace"] == REQUEST)
            .collect();
        assert_eq!(
            joined.len(),
            2,
            "a reader joins both rows on the request id: {rows:?}"
        );
    }

    #[tokio::test]
    async fn concurrent_rows_are_complete_lines_with_distinct_traces() {
        let dir = TempDir::new("entry-ingress-concurrent");
        let audit = Arc::new(Audit::new(dir.as_ref()));
        let mut tasks = Vec::new();
        for n in 0..16u8 {
            let audit = Arc::clone(&audit);
            let target = target();
            tasks.push(tokio::spawn(async move {
                let id = format!("{n:02x}").repeat(16);
                record(&audit, ingress(&id, &target)).await
            }));
        }
        for task in tasks {
            assert!(task.await.expect("the task runs"));
        }

        let rows = rows(&dir);
        assert_eq!(rows.len(), 16, "one row per call: {rows:?}");
        let mut traces: Vec<&str> = rows
            .iter()
            .map(|row| row["trace"].as_str().expect("a trace"))
            .collect();
        traces.sort_unstable();
        traces.dedup();
        assert_eq!(traces.len(), 16, "no trace is lost or duplicated");
    }
}
