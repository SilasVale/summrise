//! The small shared helpers: the tool a call names, and the JSON-RPC error envelope.
//!
//! Kept apart from the pass that uses them so each answer shape is defined once.

use serde_json::{json, Value};

/// The tool a JSON-RPC `tools/call` names, when it names one.
///
/// Every other method — `initialize`, `ping`, `tools/list` — names no tool and is admitted by a
/// live grant alone; the grant's tool list is a permission on calls, not on the handshake.
pub(crate) fn requested_tool(request: &Value) -> Option<&str> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    request
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

/// A JSON-RPC error envelope for a refusal the handler did not produce.
pub(crate) fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    use super::super::{GrantEnvelope, GrantRefusal, RemoteFrame};
    use super::*;
    use summrise_core::grant::{canonical_message, Grant};

    const SIGNING_SEED: [u8; 32] = [0x51; 32];

    pub(crate) fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub(crate) fn device_id() -> String {
        "ab".repeat(32)
    }

    pub(crate) fn signing() -> SigningKey {
        SigningKey::from_bytes(&SIGNING_SEED)
    }

    pub(crate) fn now_ms() -> i64 {
        crate::http::now_ms()
    }

    pub(crate) fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
        let signature = key.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    pub(crate) fn grant_for(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id.to_owned(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        )
    }

    #[test]
    fn a_stale_epoch_refusal_is_typed_and_names_no_id_or_number() {
        let refusal = GrantRefusal::StaleEpoch;
        assert_eq!(refusal.error_kind(), "stale_epoch");
        let message = refusal.message();
        assert!(!message.contains(&device_id()));
        assert!(!message.contains("abab"), "no workspace id in the answer");
        assert!(!message.contains('3'), "no epoch number in the answer");
    }

    pub(crate) fn call(name: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": {} },
        })
    }

    pub(crate) fn remote_frame(mcp: Value, grant: Option<GrantEnvelope>) -> RemoteFrame {
        RemoteFrame {
            id: 7,
            mcp: Some(mcp),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    #[test]
    fn only_a_tools_call_with_a_non_empty_name_names_a_tool() {
        assert_eq!(requested_tool(&call("files.read")), Some("files.read"));
        assert_eq!(
            requested_tool(&call("")),
            None,
            "an empty name names nothing"
        );
        assert_eq!(
            requested_tool(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": 7 },
            })),
            None,
            "a name that is not a string names nothing"
        );
        assert_eq!(
            requested_tool(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
            None
        );
        assert_eq!(requested_tool(&json!({ "id": 1 })), None);
    }

    // ---- C1-4: the principal credential at the real frame door (RED first) ----

    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ServiceName, ASSERTION_VERSION, PROOF_VERSION,
    };

    const ROOT_SEED: [u8; 32] = [0x44; 32];
    const HOLDER_SEED: [u8; 32] = [0x55; 32];
    pub(crate) const DOOR_NOW: u64 = 1_700_000_000_000;

    pub(crate) fn workspace() -> String {
        "07".repeat(16)
    }

    pub(crate) fn principal_signing() -> SigningKey {
        SigningKey::from_bytes(&HOLDER_SEED)
    }

    pub(crate) fn principal_root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    /// The MCP request the frame-door tests serve unless they name another.
    ///
    /// It is the one `call()` builds for `state.get`, and the helpers below bind their proofs to
    /// it: a test that serves a different frame builds its proof with
    /// [`signed_principal_bound_to`], so a hash that does not belong to the call is never
    /// inherited by accident.
    pub(crate) fn served_request() -> Value {
        call("state.get")
    }

    /// A root-signed operator assertion with a holder proof for one target, as C1-3 verifies it.
    pub(crate) fn signed_principal(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
    ) -> PrincipalCredential {
        signed_principal_at(target, role, services, DOOR_NOW)
    }

    /// The same credential at an injected clock, for doors that read the process clock.
    pub(crate) fn signed_principal_at(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
    ) -> PrincipalCredential {
        signed_principal_with_epoch(target, role, services, now, 1, now + 60_000)
    }

    /// A credential whose signed epoch and expiry the test chooses, for the revocation cases.
    pub(crate) fn signed_principal_with_epoch(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
        grant_epoch: u64,
        expires_at_ms: u64,
    ) -> PrincipalCredential {
        signed_principal_with_epoch_bound_to(
            target,
            role,
            services,
            now,
            grant_epoch,
            expires_at_ms,
            &crate::principal::RequestBinding::Mcp(&served_request()),
        )
    }

    /// A credential bound to exactly the request the calling door serves.
    pub(crate) fn signed_principal_bound_to(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        request: &crate::principal::RequestBinding<'_>,
    ) -> PrincipalCredential {
        signed_principal_with_epoch_bound_to(
            target,
            role,
            services,
            DOOR_NOW,
            1,
            DOOR_NOW + 60_000,
            request,
        )
    }

    /// The full helper: signed epoch, expiry and the request the proof is bound to.
    pub(crate) fn signed_principal_with_epoch_bound_to(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
        grant_epoch: u64,
        expires_at_ms: u64,
        request: &crate::principal::RequestBinding<'_>,
    ) -> PrincipalCredential {
        signed_principal_signed_by(
            &principal_root(),
            target,
            role,
            services,
            now,
            grant_epoch,
            expires_at_ms,
            request,
        )
    }

    /// The same credential, signed by a caller-chosen assertion key instead of the workspace
    /// root: the epoch-subkey cases, where the door must chain-check a certificate to believe
    /// the signature. The holder proof is bound exactly as the root-signed helper binds it.
    #[allow(clippy::too_many_arguments)] // one per assertion field; a params bag would restate the credential
    pub(crate) fn signed_principal_signed_by(
        signer: &SigningKey,
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
        grant_epoch: u64,
        expires_at_ms: u64,
        request: &crate::principal::RequestBinding<'_>,
    ) -> PrincipalCredential {
        let holder = principal_signing();
        let audience = target
            .strip_prefix("mcp:")
            .or_else(|| target.strip_prefix("ops:"))
            .map(|id| Audience::Device(id.to_owned()))
            .unwrap_or(Audience::Workspace);
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: workspace(),
            principal: "00".repeat(16),
            role,
            services,
            grant_epoch,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms,
            audience,
            policy: Policy::Open,
            holder: hex(holder.verifying_key().as_bytes()),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        };
        let root_sig = hex(&signer
            .sign(claims.canonical_message().as_bytes())
            .to_bytes());
        let mut body = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: String::new(),
            nonce: "bb".repeat(16),
            issued_at_ms: now,
            target: target.to_owned(),
            request_hash: request.hash(),
        };
        body.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
        let holder_sig = hex(&holder.sign(body.canonical_message().as_bytes()).to_bytes());
        PrincipalCredential {
            assertion: AssertionEnvelope {
                assertion: claims,
                signature: root_sig,
            },
            proof: ProofEnvelope {
                proof: body,
                signature: holder_sig,
            },
        }
    }

    pub(crate) fn principal_door<'a>(
        target: &'a str,
        pin: &'a crate::node::WorkspacePin,
        replay: &'a crate::principal::ReplayLog,
    ) -> crate::remote::PrincipalDoor<'a> {
        crate::remote::PrincipalDoor {
            target,
            pin: Some(pin.clone()),
            replay,
            root_key: Some(principal_root().verifying_key()),
            subkey_min_epoch: 0,
        }
    }

    pub(crate) fn door_frame(mcp: Value, credential: Option<PrincipalCredential>) -> RemoteFrame {
        RemoteFrame {
            id: 7,
            mcp: Some(mcp),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: None,
            principal: credential,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    pub(crate) fn pinned_workspace() -> crate::node::WorkspacePin {
        crate::node::WorkspacePin::from_credential(&workspace(), 1)
    }
}
