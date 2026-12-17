//! The S4 → S4b audit seam for the hub's MCP call rows.
//!
//! S4 writes one row through [`McpAuditSink`] per forward attempt (the `mcp` row) and one `denied`
//! row for an S4-owned pre-control refusal. The running hub entry wires the hub audit index's
//! `McpCallAudit` adapter at boot; [`NoAudit`] is the fixture/node default that drops rows when no
//! index is attached (a direct entry fixture without an audit log). Handlers never name the sink's
//! concrete type.
//!
//! Field names and JSON spelling keep the retired console's `AuditFacts` row shape: `kind`,
//! `device_id`, `status`, `detail`, `tool`, `token_id`, `caller`, `trace`, `txn`, `machine_seq`. `device_id` is the **wire id**; the join key is the 32-hex `trace` shared
//! with the `entry_route` row and the target's audit pair.

use serde::Serialize;

/// Who made a call: the operator's own page or an AI client.
///
/// Mirrors `summrise_control::audit::Caller` / the console's `Caller`; the production adapter maps
/// it one-to-one. `#[serde(rename_all = "lowercase")]` keeps `"console"`/`"client"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Caller {
    /// The hub's own page through `/mcp` (principal/operator authority).
    Console,
    /// An AI client holding a grant or permanent token.
    Client,
}

/// One MCP call/denial row, borrowed for the append.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct McpAuditRow<'a> {
    /// `"mcp"` for a call attempt that reached a forward, `"denied"` for a pre-control refusal.
    pub kind: &'static str,
    /// The device's wire id (never the peer id), when the action names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<&'a str>,
    /// The HTTP status the caller saw.
    pub status: u16,
    /// Why, for a refusal or a bounded fact (e.g. `workspace_policy_denied`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<&'a str>,
    /// The tool a `tools/call` names, never its arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<&'a str>,
    /// The permanent-token record id, never its secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_id: Option<&'a str>,
    /// The audience of the call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller: Option<Caller>,
    /// Who acted beyond the coarse caller: `group:<caller wire>` for page remote calls,
    /// `gateway:<gateway wire>` for local `/mcp/all` forwards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<&'a str>,
    /// The 32-hex trace shared by the ingress row, the frame and the target pair.
    pub trace: &'a str,
    /// The transaction when one is attached (S4b R9; S4 leaves `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub txn: Option<&'a str>,
    /// The machine journal sequence of a call's outcome half (S4b R4; S4 leaves `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_seq: Option<u64>,
}

/// Where S4 hands its MCP audit rows.
///
/// Synchronous by contract: the call never waits on audit; an implementation that appends
/// asynchronously may buffer or spawn. Errors are the sink's to log.
pub(crate) trait McpAuditSink: Send + Sync {
    /// Append one row. Called at most once per forward attempt and at most once per S4-owned
    /// denial.
    fn record(&self, row: McpAuditRow<'_>);
}

/// The default sink: rows are dropped, no fact is published. S4b swaps in the `AuditLog` adapter
/// at hub boot without touching the handlers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NoAudit;

impl McpAuditSink for NoAudit {
    fn record(&self, _row: McpAuditRow<'_>) {}
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A recording sink: the test seam that proves exactly how many rows a path writes.
    #[derive(Clone, Default)]
    pub(crate) struct RecordedAudit {
        rows: Arc<Mutex<Vec<serde_json::Value>>>,
    }

    impl RecordedAudit {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn rows(&self) -> Vec<serde_json::Value> {
            self.rows.lock().unwrap().clone()
        }

        pub(crate) fn count(&self) -> usize {
            self.rows.lock().unwrap().len()
        }
    }

    impl McpAuditSink for RecordedAudit {
        fn record(&self, row: McpAuditRow<'_>) {
            self.rows
                .lock()
                .unwrap()
                .push(serde_json::to_value(row).expect("an audit row serializes"));
        }
    }

    #[test]
    fn no_audit_drops_rows_and_recording_sink_keeps_their_wire_shape() {
        let no_audit = NoAudit;
        no_audit.record(McpAuditRow {
            kind: "mcp",
            device_id: Some("aa"),
            status: 200,
            detail: None,
            tool: Some("terminal.list"),
            token_id: None,
            caller: Some(Caller::Console),
            actor: None,
            trace: "0123456789abcdef0123456789abcdef",
            txn: None,
            machine_seq: None,
        });

        let sink = RecordedAudit::new();
        sink.record(McpAuditRow {
            kind: "mcp",
            device_id: Some("aa"),
            status: 200,
            detail: None,
            tool: Some("terminal.list"),
            token_id: None,
            caller: Some(Caller::Console),
            actor: None,
            trace: "0123456789abcdef0123456789abcdef",
            txn: None,
            machine_seq: None,
        });
        sink.record(McpAuditRow {
            kind: "denied",
            device_id: Some("bb"),
            status: 403,
            detail: Some("workspace_policy_denied"),
            tool: None,
            token_id: Some("tok-1"),
            caller: Some(Caller::Client),
            actor: None,
            trace: "fedcba9876543210fedcba9876543210",
            txn: None,
            machine_seq: None,
        });
        assert_eq!(sink.count(), 2);
        assert_eq!(
            sink.rows()[0],
            serde_json::json!({
                "kind": "mcp",
                "device_id": "aa",
                "status": 200,
                "tool": "terminal.list",
                "caller": "console",
                "trace": "0123456789abcdef0123456789abcdef"
            })
        );
        assert_eq!(
            sink.rows()[1],
            serde_json::json!({
                "kind": "denied",
                "device_id": "bb",
                "status": 403,
                "detail": "workspace_policy_denied",
                "token_id": "tok-1",
                "caller": "client",
                "trace": "fedcba9876543210fedcba9876543210"
            })
        );
    }

    #[test]
    fn optional_members_are_omitted_not_null() {
        let sink = RecordedAudit::new();
        sink.record(McpAuditRow {
            kind: "mcp",
            device_id: None,
            status: 202,
            detail: None,
            tool: None,
            token_id: None,
            caller: None,
            actor: None,
            trace: "00000000000000000000000000000000",
            txn: None,
            machine_seq: None,
        });
        let row = &sink.rows()[0];
        for key in [
            "device_id",
            "detail",
            "tool",
            "token_id",
            "caller",
            "txn",
            "machine_seq",
        ] {
            assert!(
                !row.as_object().unwrap().contains_key(key),
                "{key} must be omitted"
            );
        }
    }
}
