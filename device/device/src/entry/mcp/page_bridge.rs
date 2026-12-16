//! O18: the page-door to portable-principal bridge for `POST /mcp`.
//!
//! The page's `x-summrise-principal-credential` is a page-door credential: its assertion is
//! control-signed, its holder is the page's ephemeral browser key, its proof target is the page's
//! own 32-hex page id (`page:<32 hex>`, generated per page load and validated by the wire proof
//! shape) and its request binding is `PageApi` over `POST /mcp` plus the full wrapper body.
//! Target admission is different: the target (or the hub's self executor) admits a portable
//! principal only when the proof target is `mcp:<peer>` and the request binding is `Mcp` over the
//! inner JSON-RPC request. The credentials cannot be forwarded unchanged.
//!
//! This bridge verifies the presented page credential with the page door's trust (workspace pin,
//! root/subkey chain, holder signature, audience, time, epoch, policy and replay at the page
//! target), checks the role may use the target door, then mints a short-lived child
//! assertion under the hub subkey for a fresh ephemeral holder key. The child copies the verified
//! authority exactly (principal, role, services, destructive consent, workspace and a lifetime
//! that never outlives the parent) and narrows the audience to the one resolved target device.
//! Only the child is forwarded, and the target/self admission paths stay unchanged: they verify a
//! normal portable principal bound to `mcp:<peer>` over the inner request.
//!
//! Every bridge pre-forward refusal is closed and writes no ingress row, dial or target pair:
//! tampered wrapper/proof, wrong door binding/target, foreign workspace, expired assertion,
//! member role on the services door, or a control mint that cannot preserve the authority.

use axum::response::{IntoResponse, Response};
use ed25519_dalek::{Signer, SigningKey};
use rand_core::{OsRng, RngCore};
use serde_json::Value;
use summrise_protocol::principal::{Audience, HolderProof, Policy, ProofEnvelope, PROOF_VERSION};
use summrise_protocol::{PrincipalCredential, SubkeyCertificate};

use super::control::{BridgeMintRefusal, DeviceRef, McpControl, PageAuthority};
use super::state::McpState;
use super::wire::WireError;
use crate::entry::auth::{hex, random_hex, EntryAuth};
use crate::principal::RequestBinding;

/// The longest a bridged child credential may live. The target admission is one call; the child
/// is an implementation detail of forwarding this one request, so it is kept short and is also
/// capped by the parent assertion's remaining lifetime.
const BRIDGE_TTL_MS: u64 = 60_000;

/// One child credential ready for the shared principal forward path.
pub(crate) struct BridgedCredential {
    /// The portable child bound to `mcp:<target peer>` over the inner JSON-RPC request.
    pub(crate) credential: PrincipalCredential,
    /// The epoch-subkey certificate that signed the child assertion, when a subkey signed.
    pub(crate) subkey: Option<SubkeyCertificate>,
}

/// Why the page bridge refused before any route, ingress row or target call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageBridgeError {
    /// The entry has no page verifier/control trust to bridge with: closed `503`.
    Unavailable,
    /// The assertion names another workspace: closed `403 unknown` (no oracle).
    Unknown,
    /// The page credential, target role or minted child failed a closed check: `403 unauthorized`.
    Unauthorized,
}

impl PageBridgeError {
    /// The closed wire answer, matching the entry's portable principal refusals.
    pub(crate) fn into_response(self) -> Response {
        match self {
            PageBridgeError::Unavailable => WireError::unavailable("unavailable").into_response(),
            PageBridgeError::Unknown => WireError::forbidden("unknown").into_response(),
            PageBridgeError::Unauthorized => WireError::forbidden("unauthorized").into_response(),
        }
    }
}

/// Whether the presented credential is a page-door credential (its proof names a page door).
///
/// `PrincipalCredential::from_value` has already validated the proof shape, so a target starting
/// with `page:` is a protocol-valid `page:<32 hex>` door target. Everything else stays on the
/// exact portable-principal path.
pub(crate) fn is_page_credential(credential: &PrincipalCredential) -> bool {
    credential.proof.proof.target.starts_with("page:")
}

/// Verify one page credential and mint its target-bound portable child.
///
/// The page target is the proof's own `page:<32 hex>` target: the page generates a fresh random
/// 16-byte page id per load (never persisted, never known to the entry ahead of time), while the
/// entry's `page:<hub peer prefix>` target is the entry-holder cookie target. The protocol proof
/// shape validates the page spelling; the page-door verifier here checks the assertion, holder
/// proof, audience, time, epoch, policy, role ceiling and `PageApi` binding over the exact wrapper.
#[allow(clippy::too_many_arguments)] // one per fact the bridge must bind; a params bag would hide the binding
pub(crate) fn bridge_page_credential(
    state: &McpState,
    control: &dyn McpControl,
    credential: &PrincipalCredential,
    wrapper: &Value,
    inner_request: &Value,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<BridgedCredential, PageBridgeError> {
    let claims = &credential.assertion.assertion;
    let Some((workspace, _epoch)) = state.workspace_pin.as_ref() else {
        return Err(PageBridgeError::Unavailable);
    };
    if claims.workspace != *workspace {
        return Err(PageBridgeError::Unknown);
    }
    let page_auth: &EntryAuth = state
        .page_auth
        .as_deref()
        .ok_or(PageBridgeError::Unavailable)?;
    let admitted = page_auth
        .verify_page_credential(credential, wrapper)
        .map_err(|_| PageBridgeError::Unauthorized)?;
    // A page credential's signed audience is the page door (workspace-wide), which a member may
    // reach. The MCP services door is operator/admin only; refuse an insufficient page role at
    // the entry, before minting a child that the target would deny after a row.
    let target_door = format!("mcp:{}", target.peer_id);
    if !crate::remote::role_permitted(&admitted.role, &target_door) {
        return Err(PageBridgeError::Unauthorized);
    }
    if admitted.expires_at_ms <= now_ms {
        return Err(PageBridgeError::Unauthorized);
    }
    let remaining = admitted.expires_at_ms.saturating_sub(now_ms);
    let ttl_ms = remaining.min(BRIDGE_TTL_MS);
    if ttl_ms == 0 {
        return Err(PageBridgeError::Unauthorized);
    }

    let authority = PageAuthority {
        principal: admitted.principal.clone(),
        role: admitted.role,
        services: admitted.services.clone(),
        allow_destructive: admitted.allow_destructive,
        workspace: claims.workspace.clone(),
        expires_at_ms: admitted.expires_at_ms,
    };

    // A fresh ephemeral holder key per bridged call: the hub keeps its half only for this call,
    // and the child assertion is bound to this holder for at most the parent's remaining life.
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let holder = SigningKey::from_bytes(&seed);
    let holder_hex = hex(holder.verifying_key().as_bytes());

    let minted = control
        .mint_page_bridge(&authority, &target.peer_id, &holder_hex, ttl_ms, now_ms)
        .map_err(|refusal| match refusal {
            BridgeMintRefusal::Denied => PageBridgeError::Unauthorized,
            BridgeMintRefusal::Unavailable => PageBridgeError::Unavailable,
        })?;
    // The bridge never forwards a root-signed child: the hub control role mints under its epoch
    // subkey, and a mint without that certificate is an internal fault, not a fallback.
    let Some(child_subkey) = minted.subkey.clone() else {
        return Err(PageBridgeError::Unavailable);
    };

    // Defense in depth over the mint seam: a child that widens, outlives, re-targets or changes
    // the verified authority is never forwarded. The production control mint is trusted; this
    // check keeps the bridge's guarantee true even if the seam is misimplemented.
    let child = &minted.envelope.assertion;
    let expected_audience = Audience::Device(target.peer_id.clone());
    if child.workspace != authority.workspace
        || child.principal != authority.principal
        || child.role != authority.role
        || child.services != authority.services
        || child.allow_destructive != authority.allow_destructive
        || child.grant_epoch != admitted.grant_epoch
        || child.holder != holder_hex
        || child.audience != expected_audience
        || (claims.policy == Policy::Strict && child.policy != Policy::Strict)
        || child.expires_at_ms > authority.expires_at_ms
        || child.expires_at_ms <= now_ms
    {
        return Err(PageBridgeError::Unauthorized);
    }

    let binding = RequestBinding::Mcp(inner_request);
    let proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: crate::principal::assertion_hash(
            &minted.envelope.assertion,
            &minted.envelope.signature,
        ),
        nonce: random_hex(16),
        issued_at_ms: now_ms,
        target: format!("mcp:{}", target.peer_id),
        request_hash: binding.hash(),
    };
    let signature = holder.sign(proof.canonical_message().as_bytes());
    let credential = PrincipalCredential {
        assertion: minted.envelope,
        proof: ProofEnvelope {
            proof,
            signature: hex(&signature.to_bytes()),
        },
    };
    Ok(BridgedCredential {
        credential,
        subkey: Some(child_subkey),
    })
}
