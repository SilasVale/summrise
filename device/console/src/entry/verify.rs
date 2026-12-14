//! The entry door's assertion verifier: the one root-signature / workspace / window pass the
//! route arm and the identity-mapping http path share.
//!
//! Split from `entry.rs` (third cut). `verify_assertion` checks an assertion envelope only;
//! `verify_credential` adds the hash-bound holder proof. `check_assertion` is the common pass,
//! with the route door's current-epoch term as its one switch.

use super::*;

/// Verify one assertion envelope against this console's own workspace root key.
///
/// The holder proof is not checked here: the entry already checked it offline before forwarding,
/// and this is an identity mapping for the handler that runs next, not an authorization decision.
/// The root signature, the workspace and the validity window are.
pub(crate) fn verify_assertion(
    app: &AppState,
    text: &str,
    now_ms: u64,
) -> Result<EntryPrincipal, &'static str> {
    if text.len() > 4096 {
        return Err("malformed");
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    let envelope = AssertionEnvelope::from_value(&value).map_err(|_| "malformed")?;
    check_assertion(app, &envelope, now_ms, false)
}

/// The one root-signature / workspace / window pass both entry verifiers share.
///
/// `require_current_epoch` is the route door's addition: only there is an assertion whose
/// grant epoch is not the workspace's current epoch refused whole (a lower epoch is stale, a
/// higher one is a signed fact this console has not adopted - neither mints a route). The
/// identity-mapping caller keeps its existing byte-for-byte answer without the epoch term.
fn check_assertion(
    app: &AppState,
    envelope: &AssertionEnvelope,
    now_ms: u64,
    require_current_epoch: bool,
) -> Result<EntryPrincipal, &'static str> {
    let signature = hex::decode_64(&envelope.signature).ok_or("malformed")?;
    app.grant_key
        .verifying_key()
        .verify_strict(
            envelope.canonical_message().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| "bad_assertion")?;
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if envelope.assertion.workspace != workspace.id.as_hex() {
        return Err("workspace_mismatch");
    }
    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if now_ms.saturating_add(skew) < envelope.assertion.issued_at_ms {
        return Err("not_yet_valid");
    }
    if now_ms.saturating_sub(skew) >= envelope.assertion.expires_at_ms {
        return Err("expired");
    }
    if require_current_epoch && envelope.assertion.grant_epoch != workspace.grant_epoch {
        return Err("bad_assertion");
    }
    let role = match envelope.assertion.role {
        Role::Member => ConsoleRole::Member,
        Role::Operator => ConsoleRole::Operator,
        Role::Admin => ConsoleRole::Admin,
    };
    let principal = PrincipalId::from_hex(&envelope.assertion.principal).ok_or("malformed")?;
    Ok(EntryPrincipal {
        email: None,
        role,
        principal,
    })
}

/// One credential the route door verified: both envelopes, kept so the gates below read the
/// signed facts, never a re-parse.
pub(crate) struct VerifiedCredential {
    /// The root-signed assertion envelope (D1/D2 passed).
    pub(crate) assertion: AssertionEnvelope,
    /// The holder proof envelope (D3/D4 passed).
    pub(crate) proof: ProofEnvelope,
}

/// Verify a presented credential for the route door: the root half through
/// [`check_assertion`] (with the current-epoch term), then the holder half.
///
/// Order inside the holder half matters: the proof's `assertion_hash` is compared to the
/// hash of this assertion's canonical message and root signature hex first - so a proof made
/// for another assertion of the same holder dies here - and only then is the holder's
/// signature over the proof checked against the holder key the assertion names. A proof
/// older than one clock skew from now is refused with the same code. The proof's nonce is
/// not stored (no replay ledger on this door yet) and its `request_hash` is not compared:
/// there is no MCP request at this door to bind it to.
pub(crate) fn verify_credential(
    app: &AppState,
    assertion: &AssertionEnvelope,
    proof: &ProofEnvelope,
    now_ms: u64,
) -> Result<VerifiedCredential, &'static str> {
    let _principal = check_assertion(app, assertion, now_ms, true)?;
    let claims = &assertion.assertion;
    let signed = &proof.proof;

    let mut hasher = Sha256::new();
    hasher.update(claims.canonical_message().as_bytes());
    hasher.update(b"\n");
    hasher.update(assertion.signature.as_bytes());
    if signed.assertion_hash != hex::encode(&hasher.finalize()) {
        return Err("bad_proof");
    }
    let holder_bytes = hex::decode_32(&claims.holder).ok_or("bad_proof")?;
    let holder_key = VerifyingKey::from_bytes(&holder_bytes).map_err(|_| "bad_proof")?;
    let proof_signature = hex::decode_64(&proof.signature).ok_or("bad_proof")?;
    holder_key
        .verify_strict(
            signed.canonical_message().as_bytes(),
            &Signature::from_bytes(&proof_signature),
        )
        .map_err(|_| "bad_proof")?;

    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if signed.issued_at_ms.abs_diff(now_ms) > skew {
        return Err("bad_proof");
    }

    Ok(VerifiedCredential {
        assertion: assertion.clone(),
        proof: proof.clone(),
    })
}
