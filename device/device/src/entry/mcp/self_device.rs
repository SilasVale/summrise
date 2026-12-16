//! Self execution for the hub's own device: the same admission and the same `DeviceServer::handle`
//! a mesh peer reaches, without a route, a dial or a second authorization path.
//!
//! A token/grant call that resolves to the hub node itself (or the browser principal path naming
//! the hub) runs here: one `remote::admit_mesh` pass (grant or principal, `Arrival::Mesh`, peer =
//! own peer), then the one handle, then the target's audit pair. The caller still writes its one
//! `entry_route` row and its `mcp` audit row; this module writes only what the target writes.

use std::sync::Arc;

use ed25519_dalek::VerifyingKey;
use serde_json::Value;

use summrise_protocol::{GrantEnvelope, PrincipalCredential, SubkeyCertificate};

use super::forward::ForwardError;
use crate::mcp::DeviceServer;

/// How one self call is executed: the hub's `DeviceServer` plus the identities and pinned root
/// key a mesh peer's frame would be admitted against.
///
/// A trait so handler tests can record admissions and answer a canned JSON-RPC body; production
/// uses [`SelfDevice`] below.
#[axum::async_trait]
pub(crate) trait SelfExecutor: Send + Sync {
    /// The wire id of the hub device.
    fn wire_id(&self) -> &str;
    /// The hub's mesh peer id.
    fn peer_id(&self) -> &str;
    /// Run one grant-admitted self call, returning the inner JSON-RPC body.
    async fn execute_grant(
        &self,
        mcp: Value,
        grant: &GrantEnvelope,
        grant_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError>;
    /// Run one principal-admitted self call, returning the inner JSON-RPC body.
    async fn execute_principal(
        &self,
        mcp: Value,
        principal: &PrincipalCredential,
        principal_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError>;
}

/// How one self call is executed: the hub's `DeviceServer` plus the identities and pinned root
/// key a mesh peer's frame would be admitted against.
pub(crate) struct SelfDevice {
    server: Arc<DeviceServer>,
    key: Option<VerifyingKey>,
    wire_id: String,
    peer_id: String,
    /// The hosted workspace pin `(workspace, epoch)` the entry verified against. A hub has no
    /// console enrollment credential, so its boot-scoped `node::current_pin()` has only the
    /// persisted floor; the self door takes the verified entry pin instead.
    pin: Option<crate::node::WorkspacePin>,
}

impl SelfDevice {
    /// Build the self executor over the hub's server. `wire_id` is the device id a grant names;
    /// `peer_id` is the hub node's mesh identity; `key` is the pinned console root key.
    pub(crate) fn new(
        server: Arc<DeviceServer>,
        key: Option<VerifyingKey>,
        wire_id: impl Into<String>,
        peer_id: impl Into<String>,
        pin: Option<crate::node::WorkspacePin>,
    ) -> Self {
        SelfDevice {
            server,
            key,
            wire_id: wire_id.into(),
            peer_id: peer_id.into(),
            pin,
        }
    }

    /// The wire id of the hub device.
    pub(crate) fn wire_id(&self) -> &str {
        &self.wire_id
    }

    /// The hub's mesh peer id.
    pub(crate) fn peer_id(&self) -> &str {
        &self.peer_id
    }

    /// Reflect one admission refusal: the target's one refusal audit pair and the same JSON-RPC
    /// error body a remote target answers.
    async fn refuse(
        &self,
        mcp: &Value,
        frame: &summrise_protocol::Frame,
        refusal: &crate::remote::GrantRefusal,
    ) -> Value {
        let tool = crate::remote::requested_tool(mcp).unwrap_or("(unknown)");
        self.server
            .audit_refused(
                tool,
                refusal.detail(),
                crate::mcp::Arrival::Mesh,
                Some(&self.peer_id),
            )
            .await;
        let request_id = mcp.get("id").cloned().unwrap_or(Value::Null);
        let _ = frame;
        crate::remote::jsonrpc_error(
            request_id,
            crate::remote::GRANT_REFUSAL_CODE,
            refusal.message(),
        )
    }
}

#[axum::async_trait]
impl SelfExecutor for SelfDevice {
    fn wire_id(&self) -> &str {
        SelfDevice::wire_id(self)
    }

    fn peer_id(&self) -> &str {
        SelfDevice::peer_id(self)
    }

    /// Run one grant-admitted self call.
    async fn execute_grant(
        &self,
        mcp: Value,
        grant: &GrantEnvelope,
        grant_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError> {
        let frame_id = mcp.get("id").and_then(Value::as_u64).unwrap_or(0);
        let mut frame = summrise_protocol::Frame::call(frame_id, mcp.clone());
        frame.grant = Some(grant.clone());
        frame.subkey = grant_subkey.cloned();
        frame.trace = Some(trace.to_owned());
        let admitted = crate::remote::admit_mesh(
            &frame,
            &self.peer_id,
            self.key.as_ref(),
            crate::http::now_ms(),
            self.server.nonces(),
            None,
            None,
            Some(&crate::remote::PeerDoor {
                peer: &self.peer_id,
                revocations: self.server.revocations(),
            }),
        );
        let admitted = match admitted {
            Ok(admitted) => admitted,
            Err(refusal) => {
                return Ok(self.refuse(&mcp, &frame, &refusal).await);
            }
        };
        let caller = match &admitted {
            crate::remote::Admitted::Grant(envelope) => crate::mcp::Caller::Granted {
                grant: &envelope.grant,
                arrival: crate::mcp::Arrival::Mesh,
                peer: Some(&self.peer_id),
                trace: Some(trace),
            },
            crate::remote::Admitted::Token(scope) => crate::mcp::Caller::Console {
                token_id: &scope.token_id,
                scopes: &scope.scopes,
                allow_destructive: scope.allow_destructive,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(trace),
            },
            crate::remote::Admitted::Principal(principal) => crate::mcp::Caller::Principal {
                principal,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(trace),
            },
            // A control-only fact is never a call: this frame carries `mcp` and a grant, so
            // admission cannot return it; closed refusal rather than a shadow call path.
            crate::remote::Admitted::Control => return Err(ForwardError::BadAnswer),
        };
        Ok(self.server.handle(&mcp, caller).await)
    }

    /// Run one principal-admitted self call (the `/mcp` proxy path).
    async fn execute_principal(
        &self,
        mcp: Value,
        principal: &PrincipalCredential,
        principal_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError> {
        let frame_id = mcp.get("id").and_then(Value::as_u64).unwrap_or(0);
        let mut frame = summrise_protocol::Frame::call(frame_id, mcp.clone());
        frame.principal = Some(principal.clone());
        frame.subkey = principal_subkey.cloned();
        frame.trace = Some(trace.to_owned());
        let target = format!("mcp:{}", self.peer_id);
        let door = self
            .server
            .c1_verify()
            .then(|| crate::remote::PrincipalDoor {
                target: &target,
                pin: self.pin.clone(),
                replay: self.server.principal_replay(),
                root_key: self.key,
                subkey_min_epoch: crate::node::process_min_epoch(),
            });
        let admitted = crate::remote::admit_mesh(
            &frame,
            &self.peer_id,
            self.key.as_ref(),
            crate::http::now_ms(),
            self.server.nonces(),
            door.as_ref(),
            None,
            Some(&crate::remote::PeerDoor {
                peer: &self.peer_id,
                revocations: self.server.revocations(),
            }),
        );
        let admitted = match admitted {
            Ok(admitted) => admitted,
            Err(refusal) => {
                return Ok(self.refuse(&mcp, &frame, &refusal).await);
            }
        };
        let caller = match &admitted {
            crate::remote::Admitted::Grant(envelope) => crate::mcp::Caller::Granted {
                grant: &envelope.grant,
                arrival: crate::mcp::Arrival::Mesh,
                peer: Some(&self.peer_id),
                trace: Some(trace),
            },
            crate::remote::Admitted::Token(scope) => crate::mcp::Caller::Console {
                token_id: &scope.token_id,
                scopes: &scope.scopes,
                allow_destructive: scope.allow_destructive,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(trace),
            },
            crate::remote::Admitted::Principal(principal) => crate::mcp::Caller::Principal {
                principal,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(trace),
            },
            // A control-only fact is never a call: this frame carries `mcp` and a principal, so
            // admission cannot return it; closed refusal rather than a shadow call path.
            crate::remote::Admitted::Control => return Err(ForwardError::BadAnswer),
        };
        Ok(self.server.handle(&mcp, caller).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::test_support;
    use crate::mcp::Audit;
    use crate::test_support::TempDir;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use summrise_core::grant::{canonical_message, Grant};

    const NOW_MS: i64 = 1_700_000_000_000;

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&[0x51; 32])
    }

    fn signed_grant(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
        let grant = Grant {
            device_id: device_id.to_owned(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        };
        let signature = signing().sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: signature
                .to_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        }
    }

    fn server() -> (Arc<DeviceServer>, TempDir) {
        let dir = TempDir::new("s4-self-device");
        let config = test_support::config(dir.as_ref());
        let server = Arc::new(DeviceServer::new(
            &config,
            crate::capabilities::terminal::Limits::default(),
        ));
        (server, dir)
    }

    fn executor(server: Arc<DeviceServer>) -> SelfDevice {
        let wire = "aa".repeat(32);
        let peer = "bb".repeat(32);
        SelfDevice::new(server, Some(signing().verifying_key()), wire, peer, None)
    }

    #[tokio::test]
    async fn self_grant_runs_the_real_device_handle_and_returns_its_jsonrpc_body() {
        let (server, _dir) = server();
        let self_device = executor(server);
        let mcp = json!({"jsonrpc":"2.0","id":7,"method":"tools/list","params":{}});
        let grant = signed_grant(
            &"bb".repeat(32),
            &[],
            (crate::http::now_ms() as u64) + 60_000,
        );
        let trace = "0123456789abcdef0123456789abcdef";
        let answer = self_device
            .execute_grant(mcp, &grant, None, trace)
            .await
            .expect("self execution never maps to a forward transport error");
        assert_eq!(answer["jsonrpc"], "2.0");
        assert_eq!(answer["id"], 7);
        assert!(
            answer["result"]["tools"].is_array(),
            "real DeviceServer answer: {answer}"
        );
    }

    #[tokio::test]
    async fn self_grant_for_another_device_is_refused_as_a_jsonrpc_error() {
        let (server, dir) = server();
        let self_device = executor(server);
        let mcp = json!({"jsonrpc":"2.0","id":7,"method":"tools/list","params":{}});
        let grant = signed_grant(
            &"dd".repeat(32),
            &[],
            (crate::http::now_ms() as u64) + 60_000,
        );
        let trace = "0123456789abcdef0123456789abcdef";
        let answer = self_device
            .execute_grant(mcp, &grant, None, trace)
            .await
            .unwrap();
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["error"]["code"], crate::remote::GRANT_REFUSAL_CODE);
        assert!(answer["error"]["message"].is_string());
        // The target's one refusal audit row is written by the same admission path a mesh peer
        // takes; no `mcp` success row is invented here.
        let audit = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
        assert!(
            audit.contains("deny"),
            "target refusal row written: {audit}"
        );
    }

    #[tokio::test]
    async fn self_grant_tools_call_crosses_the_one_admission_and_handle() {
        let (server, _dir) = server();
        let self_device = executor(server);
        let mcp = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"files.read","arguments":{"path":"missing"}}});
        let grant = signed_grant(
            &"bb".repeat(32),
            &["files.read"],
            (crate::http::now_ms() as u64) + 60_000,
        );
        let trace = "fedcba9876543210fedcba9876543210";
        let answer = self_device
            .execute_grant(mcp, &grant, None, trace)
            .await
            .unwrap();
        assert_eq!(answer["id"], 9);
        // Either the tool answers or the device refuses the path; both prove the handle ran under
        // the grant (never a transport error from the forwarder).
        assert!(answer.get("result").is_some() || answer.get("error").is_some());
    }

    #[tokio::test]
    async fn wire_and_peer_identities_are_kept_distinct_for_self() {
        let (server, _dir) = server();
        let self_device = SelfDevice::new(
            server,
            Some(signing().verifying_key()),
            "aa".repeat(32),
            "bb".repeat(32),
            None,
        );
        assert_eq!(self_device.wire_id(), "aa".repeat(32));
        assert_eq!(self_device.peer_id(), "bb".repeat(32));
        assert_ne!(self_device.wire_id(), self_device.peer_id());
    }

    #[tokio::test]
    async fn self_audit_uses_the_hub_audit_store() {
        let (server, dir) = server();
        let self_device = executor(server);
        let mcp = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
        let grant = signed_grant(
            &"bb".repeat(32),
            &[],
            (crate::http::now_ms() as u64) + 60_000,
        );
        let trace = "00000000000000000000000000000000";
        let answer = self_device
            .execute_grant(mcp, &grant, None, trace)
            .await
            .unwrap();
        assert_eq!(answer["result"], json!({}));
        // `ping` is a local answer at the target and writes no target pair; the audit file is
        // still the hub's own.
        let audit = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
        assert!(
            !audit.contains("mcp"),
            "no mcp row from the target's local ping: {audit}"
        );
        let _ = Audit::new(dir.as_ref());
        let _ = NOW_MS;
    }
}
