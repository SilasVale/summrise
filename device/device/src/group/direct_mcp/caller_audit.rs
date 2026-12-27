//! The caller-side group audit row for one direct call (split out of `caller.rs`; behavior
//! unchanged).

use super::audit::{CallDiagnostics, GroupAuditRow, RowFacts, RowRole};
use super::DirectBackend;

/// The caller's audit identity for one attempt.
pub(super) struct CallerAudit<'a> {
    pub(super) trace: &'a str,
    pub(super) group_id: &'a str,
    pub(super) caller_device_id: &'a str,
    pub(super) target_device_id: &'a str,
    pub(super) door: &'a str,
    pub(super) credential_kind: &'a str,
    pub(super) credential_id: &'a str,
    pub(super) credential_name: Option<String>,
    /// The optional `X-Summrise-Client-*` attribution the gateway captured (display only).
    pub(super) client_id: Option<String>,
    pub(super) client_name: Option<String>,
    pub(super) client_version: Option<String>,
    pub(super) token_id: &'a str,
    pub(super) holder_id: &'a str,
    pub(super) method: &'a str,
    pub(super) tool: Option<&'a str>,
    pub(super) epoch: u64,
}

impl CallerAudit<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write(
        &self,
        backend: &dyn DirectBackend,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        reached: bool,
        duration_ms: u64,
        session_id: Option<&str>,
        txn_id: Option<&str>,
    ) {
        self.write_diag(
            backend,
            outcome,
            refusal,
            status,
            reached,
            duration_ms,
            session_id,
            txn_id,
            &CallDiagnostics::default(),
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write_diag(
        &self,
        backend: &dyn DirectBackend,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        reached: bool,
        duration_ms: u64,
        session_id: Option<&str>,
        txn_id: Option<&str>,
        diagnostics: &CallDiagnostics,
    ) {
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Caller,
            ts_ms: backend.now_ms(),
            trace: self.trace,
            group_id: self.group_id,
            caller_device_id: self.caller_device_id,
            target_device_id: self.target_device_id,
            door: self.door,
            credential_kind: self.credential_kind,
            credential_id: self.credential_id,
            credential_name: self.credential_name.as_deref(),
            client_id: self.client_id.as_deref(),
            client_name: self.client_name.as_deref(),
            client_version: self.client_version.as_deref(),
            token_id: self.token_id,
            holder_id: self.holder_id,
            method: self.method,
            tool: self.tool,
            session_id,
            txn_id,
            task_id: None,
            epoch: self.epoch,
            duration_ms,
            status,
            outcome,
            refusal,
            diagnostics: diagnostics.clone(),
            reached,
        });
        backend.audit().append(&row).await;
    }
}
