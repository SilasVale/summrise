//! The MCP door state the hub entry mounts: role gate, control seam, audit seams, dialer and the
//! hub's own self executor.
//!
//! One state serves all three doors. [`McpState::gate`] is the first thing every handler calls:
//! non-hub → `403 {"error":"hub_only"}`, hub without control → `503 {"error":"unavailable"}`; zero
//! auth/body/control/rows/dials before that answer.

use std::sync::Arc;

use axum::response::{IntoResponse, Response};

use super::audit::McpAuditSink;
use super::control::McpControl;
use super::forward::GrantDialer;
use super::self_device::SelfExecutor;
use super::wire::WireError;
use crate::entry::subkey::SubkeyTrust;

/// What the three MCP doors share.
#[derive(Clone)]
pub(crate) struct McpState {
    /// The device role this process runs as (`hub` gates the doors; a node answers `hub_only`).
    pub(crate) role: crate::config::Role,
    /// The control role; `None` is a hub boot without control and answers `503 unavailable`.
    pub(crate) control: Option<Arc<dyn McpControl>>,
    /// The hub's ingress audit store: one `entry_route` row per forward attempt.
    pub(crate) ingress: Arc<crate::mcp::Audit>,
    /// The S4b audit seam: one `mcp` row per forward attempt and S4-owned `denied` rows.
    pub(crate) sink: Arc<dyn McpAuditSink>,
    /// The release version `initialize` reports.
    pub(crate) version: Arc<str>,
    /// The hub entry's own mesh peer id: route caller and self-target comparison.
    pub(crate) own_peer: Arc<str>,
    /// The hosted workspace hex: principal claims and the cross-workspace tool gate.
    pub(crate) workspace_hex: Arc<str>,
    /// The hosted workspace pin `(workspace hex, grant epoch)` a principal is verified against.
    pub(crate) workspace_pin: Option<(String, u64)>,
    /// The entry's principal replay log (S1 shared semantics).
    pub(crate) replay: crate::principal::ReplayLog,
    /// The trust root for an issued route (`check_route`); `None` refuses forwarding a route.
    pub(crate) route_trust: Option<SubkeyTrust>,
    /// The entry's service directory: each verified route is recorded as a holder fact.
    pub(crate) directory: Option<Arc<crate::entry::directory::DirectoryStore>>,
    /// The mesh dialer; `None` in unit tests that only exercise local/self paths.
    pub(crate) dialer: Option<Arc<dyn GrantDialer>>,
    /// The hub's own `DeviceServer` for self-targeted calls; `None` when this hub has no server.
    pub(crate) self_device: Option<Arc<dyn SelfExecutor>>,
    /// The page-door verifier the O18 bridge uses for a presented page credential. The hub entry
    /// fills this after building [`EntryAuth`](crate::entry::auth::EntryAuth); unit fixtures that
    /// do not exercise the page bridge leave it `None` (the bridge answers closed).
    pub(crate) page_auth: Option<Arc<crate::entry::auth::EntryAuth>>,
    /// The clock, injectable for tests.
    pub(crate) now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl McpState {
    /// Build the door state from its seams.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        role: crate::config::Role,
        control: Option<Arc<dyn McpControl>>,
        ingress: Arc<crate::mcp::Audit>,
        sink: Arc<dyn McpAuditSink>,
        version: Arc<str>,
        own_peer: Arc<str>,
        workspace_hex: Arc<str>,
        workspace_pin: Option<(String, u64)>,
        replay: crate::principal::ReplayLog,
        route_trust: Option<SubkeyTrust>,
        directory: Option<Arc<crate::entry::directory::DirectoryStore>>,
        dialer: Option<Arc<dyn GrantDialer>>,
        self_device: Option<Arc<dyn SelfExecutor>>,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        McpState {
            role,
            control,
            ingress,
            sink,
            version,
            own_peer,
            workspace_hex,
            workspace_pin,
            replay,
            route_trust,
            directory,
            dialer,
            self_device,
            page_auth: None,
            now,
        }
    }

    /// The first gate of every MCP door: hub role, then an open control role.
    ///
    /// A non-hub process never reaches auth, body, control, audit or dial; a hub without control
    /// answers the closed `unavailable` and likewise touches none of them.
    #[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
    pub(crate) fn gate(&self) -> Result<&Arc<dyn McpControl>, Response> {
        if self.role != crate::config::Role::Hub {
            return Err(WireError::forbidden("hub_only").into_response());
        }
        self.control
            .as_ref()
            .ok_or_else(|| WireError::unavailable("unavailable").into_response())
    }

    /// The current clock in Unix milliseconds.
    pub(crate) fn now_ms(&self) -> u64 {
        (self.now)()
    }

    /// The release version string.
    pub(crate) fn version(&self) -> &str {
        &self.version
    }
}

#[cfg(test)]
mod tests {
    use super::super::audit::tests::RecordedAudit;
    use super::super::audit::NoAudit;
    use super::*;
    use crate::test_support::TempDir;
    use axum::body::to_bytes;
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    fn state(role: crate::config::Role, control: Option<Arc<dyn McpControl>>) -> McpState {
        let dir = TempDir::new("s4-mcp-state");
        let ingress = Arc::new(crate::mcp::Audit::new(dir.as_ref()));
        McpState::new(
            role,
            control,
            ingress,
            Arc::new(NoAudit),
            Arc::from("9.9.9"),
            Arc::from("bb".repeat(32)),
            Arc::from("11".repeat(16)),
            None,
            crate::principal::ReplayLog::new(),
            None,
            None,
            None,
            None,
            Arc::new(|| 1234),
        )
    }

    /// A control stub that is never called: the gate tests prove no method runs when the gate
    /// refuses.
    struct PanicControl;

    #[axum::async_trait]
    impl McpControl for PanicControl {
        fn authenticate_token(
            &self,
            _: &str,
            _: u64,
        ) -> Result<super::super::control::TokenFacts, super::super::control::TokenRefusal>
        {
            panic!("gate must refuse before control is called")
        }
        fn opens_device(&self, _: &super::super::control::TokenFacts) -> bool {
            panic!("gate must refuse before control is called")
        }
        fn opens_aggregate(&self, _: &super::super::control::TokenFacts) -> bool {
            panic!("gate must refuse before control is called")
        }
        fn scoped_devices(
            &self,
            _: &super::super::control::TokenFacts,
            _: u64,
        ) -> Vec<super::super::control::DeviceRef> {
            panic!("gate must refuse before control is called")
        }
        fn online_target(
            &self,
            _: &super::super::control::TokenFacts,
            _: u64,
        ) -> Option<super::super::control::DeviceRef> {
            panic!("gate must refuse before control is called")
        }
        fn resolve(
            &self,
            _: &super::super::control::TokenFacts,
            _: &str,
            _: u64,
        ) -> super::super::control::Resolution {
            panic!("gate must refuse before control is called")
        }
        fn resolve_wire_device(
            &self,
            _: &str,
            _: u64,
        ) -> Result<super::super::control::DeviceRef, super::super::control::WireRefusal> {
            panic!("gate must refuse before control is called")
        }
        fn verify_grant_bearer(
            &self,
            _: &str,
            _: &str,
            _: u64,
        ) -> Result<
            (
                summrise_protocol::GrantEnvelope,
                Option<summrise_protocol::SubkeyCertificate>,
            ),
            super::super::control::GrantRefusalCode,
        > {
            panic!("gate must refuse before control is called")
        }
        async fn prepare(
            &self,
            _: &super::super::control::TokenFacts,
            _: &super::super::control::DeviceRef,
            _: u64,
        ) -> Result<super::super::control::Prepared, super::super::control::PrepareRefusal>
        {
            panic!("gate must refuse before control is called")
        }
        async fn issue_route_for_browser(
            &self,
            _: &super::super::control::DeviceRef,
            _: u64,
        ) -> Result<super::super::control::IssuedRoute, super::super::control::PrepareRefusal>
        {
            panic!("gate must refuse before control is called")
        }
        fn mint_page_bridge(
            &self,
            _: &super::super::control::PageAuthority,
            _: &str,
            _: &str,
            _: u64,
            _: u64,
        ) -> Result<super::super::control::MintedAssertion, super::super::control::BridgeMintRefusal>
        {
            panic!("gate must refuse before control is called")
        }
        fn record_used(&self, _: &str, _: u64) {
            panic!("gate must refuse before control is called")
        }
        async fn record_denied(&self, _: &str, _: Option<&str>, _: &str) {
            panic!("gate must refuse before control is called")
        }
    }

    fn control() -> Arc<dyn McpControl> {
        Arc::new(PanicControl)
    }

    async fn body_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn a_node_gate_is_403_hub_only_before_control() {
        let state = state(crate::config::Role::Node, Some(control()));
        let response = match state.gate() {
            Ok(_) => panic!("gate must refuse"),
            Err(response) => response,
        };
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(response).await, json!({"error":"hub_only"}));
    }

    #[tokio::test]
    async fn a_node_gate_is_hub_only_even_without_control() {
        let state = state(crate::config::Role::Node, None);
        let response = match state.gate() {
            Ok(_) => panic!("gate must refuse"),
            Err(response) => response,
        };
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(response).await, json!({"error":"hub_only"}));
    }

    #[tokio::test]
    async fn a_hub_without_control_is_503_unavailable_and_calls_nothing() {
        let state = state(crate::config::Role::Hub, None);
        let response = match state.gate() {
            Ok(_) => panic!("gate must refuse"),
            Err(response) => response,
        };
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body_json(response).await, json!({"error":"unavailable"}));
    }

    #[tokio::test]
    async fn a_hub_with_control_passes_the_gate() {
        let state = state(crate::config::Role::Hub, Some(control()));
        assert!(state.gate().is_ok());
    }

    #[test]
    fn now_and_version_are_the_injected_facts() {
        let state = state(crate::config::Role::Hub, None);
        assert_eq!(state.now_ms(), 1234);
        assert_eq!(state.version(), "9.9.9");
    }

    #[test]
    fn state_is_cloneable_and_shares_its_audit_seams() {
        let dir = TempDir::new("s4-mcp-state-clone");
        let sink = Arc::new(RecordedAudit::new());
        let state = McpState::new(
            crate::config::Role::Hub,
            None,
            Arc::new(crate::mcp::Audit::new(dir.as_ref())),
            sink.clone(),
            Arc::from("1"),
            Arc::from("bb".repeat(32)),
            Arc::from("11".repeat(16)),
            None,
            crate::principal::ReplayLog::new(),
            None,
            None,
            None,
            None,
            Arc::new(|| 0),
        );
        let clone = state.clone();
        clone.sink.record(super::super::audit::McpAuditRow {
            kind: "denied",
            device_id: None,
            status: 401,
            detail: Some("x"),
            tool: None,
            token_id: None,
            caller: None,
            actor: None,
            trace: "0123456789abcdef0123456789abcdef",
            txn: None,
            machine_seq: None,
        });
        assert_eq!(sink.count(), 1, "clones share the same sink");
    }
}
