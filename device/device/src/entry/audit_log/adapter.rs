//! The hub audit index's two write adapters: `ControlAudit` for M3b's control actions and
//! `McpAuditSink` for S4's MCP doors (the S4b-4 hook).
//!
//! Both map one closed row shape onto [`Entry`] and append through the same [`AuditLog`]; nothing
//! here decides anything, and no row is invented to fill a missing field.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use summrise_control::audit::{Caller as ControlCaller, ControlAudit, Entry as ControlEntry};

use super::{AuditLog, Caller, Entry};
use crate::entry::mcp::audit::{Caller as McpCaller, McpAuditRow, McpAuditSink};

/// The hub audit index as the control role's one audit sink: M3b's action rows (`enroll`,
/// `register`, `grant`, `token`, `token_revoke`, `auth`, `workspace.*`, `member.*`, `mesh`,
/// `denied`) are appended row for row.
///
/// The invalidation facts (`fleet_changed`, `tokens_changed`, `enrollment_changed`) have no hub
/// subscriber: the page rereads `/fleet` when it needs to, and S3b's `/events` follows journals,
/// not audit facts. The trait's defaults are no-ops, so they are deliberately not overridden.
impl ControlAudit for AuditLog {
    fn append<'a>(
        &'a self,
        row: &'a ControlEntry<'_>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let entry = Entry {
                ts_ms: row.ts_ms,
                kind: row.kind,
                device_id: row.device_id,
                status: row.status,
                detail: row.detail,
                tool: row.tool,
                txn: row.txn,
                token_id: row.token_id,
                caller: row.caller.map(|caller| match caller {
                    ControlCaller::Console => Caller::Console,
                    ControlCaller::Client => Caller::Client,
                }),
                machine_seq: row.machine_seq,
                trace: row.trace,
                actor: row.actor,
            };
            let _ = AuditLog::append(self, &entry);
        })
    }
}

/// S4's MCP-door audit rows as the hub audit index's [`McpAuditSink`].
///
/// S4's handlers call [`McpAuditSink::record`] synchronously at most once per forward attempt
/// (`mcp` rows) and at most once per S4-owned refusal (`denied` rows); the append never blocks the
/// caller and never fails a call. `ts_ms` is the hub's clock at the append (`McpAuditRow` carries
/// no moment); `caller`, `token_id`, `trace`, `txn` and `machine_seq` are copied exactly as the
/// door wrote them — never synthesized.
pub(crate) struct McpCallAudit {
    audit: Arc<AuditLog>,
}

impl McpCallAudit {
    /// Build the sink over the hub's one audit index.
    pub(crate) fn new(audit: Arc<AuditLog>) -> Self {
        McpCallAudit { audit }
    }
}

impl McpAuditSink for McpCallAudit {
    fn record(&self, row: McpAuditRow<'_>) {
        let entry = Entry {
            ts_ms: self.audit.now_ms(),
            kind: row.kind,
            device_id: row.device_id,
            status: row.status,
            detail: row.detail,
            tool: row.tool,
            txn: row.txn,
            token_id: row.token_id,
            caller: row.caller.map(|caller| match caller {
                McpCaller::Console => Caller::Console,
                McpCaller::Client => Caller::Client,
            }),
            machine_seq: row.machine_seq,
            trace: Some(row.trace),
            actor: row.actor,
        };
        let _ = self.audit.append(&entry);
    }
}
