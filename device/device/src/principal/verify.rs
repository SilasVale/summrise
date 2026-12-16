//! Verification of one principal credential: the public entry points and the ordered check
//! pipeline behind them.
//!
//! Split from `principal.rs` (second cut). `super::*` brings the parent module's imports.

use super::*;

/// Verify one credential against the compiled-in workspace root key.
///
/// Tests only: it presents no request, so no door may use it (see [`verify_with_key`]).
#[cfg(test)]
pub(crate) fn verify(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    replay: &ReplayLog,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    let key = crate::build_pin::pinned_console_key().ok();
    verify_with_key(credential, ctx, replay, key.as_ref())
}

/// The verifier proper: one pass, with the trust root injected for tests and future rotation.
///
/// This entry point does not compare `proof.request_hash`, so it is compiled for the verifier's
/// own unit tests only: every door that presents a holder proof has the request in hand and calls
/// [`verify_with_key_for_request`], which compares the binding inside the same pass.
#[cfg(test)]
pub(crate) fn verify_with_key(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    verify_inner(credential, ctx, None, replay, root_key)
}

/// Verify one credential against the request it was presented with.
///
/// This is [`verify_with_key`] plus the binding the design's §8 replay analysis relies on: the
/// holder signed `request_hash` over exactly this request, so a captured fresh proof cannot be
/// forwarded with a different call. The comparison runs inside the same one pass - after the
/// holder signature, because the hash is signed, and before the replay log - so a mismatch is a
/// fieldless refusal that consumes no nonce, and the door still runs one verification and one
/// authorization pass.
pub(crate) fn verify_with_key_for_request(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    request: &RequestBinding<'_>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    verify_inner(credential, ctx, Some(request), replay, root_key)
}

fn verify_inner(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    request: Option<&RequestBinding<'_>>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    let claims = &credential.assertion.assertion;
    let proof = &credential.proof.proof;

    // 1. Versions first: an unknown shape is never partially read. The wire types re-validate
    // every field on read; call them again here so a hand-built value cannot skip the bounds.
    if claims.v != ASSERTION_VERSION || proof.v != PROOF_VERSION {
        return Err(PrincipalRefusal::UnsupportedVersion);
    }
    claims.validate().map_err(|_| PrincipalRefusal::Malformed)?;
    proof.validate().map_err(|_| PrincipalRefusal::Malformed)?;

    // 2. Nothing in an assertion is believed until the workspace root's signature verifies.
    let root_bytes =
        decode_hex::<64>(&credential.assertion.signature).ok_or(PrincipalRefusal::BadSignature)?;
    let root_key = root_key.ok_or(PrincipalRefusal::BadSignature)?;
    root_key
        .verify_strict(
            claims.canonical_message().as_bytes(),
            &Signature::from_bytes(&root_bytes),
        )
        .map_err(|_| PrincipalRefusal::BadSignature)?;

    // 3. The holder key is part of what the root just signed; prove possession of it, and only
    // then compare the assertion hash the proof claims to bind.
    let holder_bytes = decode_hex::<32>(&claims.holder).ok_or(PrincipalRefusal::Malformed)?;
    let holder =
        VerifyingKey::from_bytes(&holder_bytes).map_err(|_| PrincipalRefusal::Malformed)?;
    if proof.assertion_hash != assertion_hash(claims, &credential.assertion.signature) {
        return Err(PrincipalRefusal::HolderMismatch);
    }
    let proof_bytes =
        decode_hex::<64>(&credential.proof.signature).ok_or(PrincipalRefusal::BadHolderProof)?;
    holder
        .verify_strict(
            proof.canonical_message().as_bytes(),
            &Signature::from_bytes(&proof_bytes),
        )
        .map_err(|_| PrincipalRefusal::BadHolderProof)?;

    // 3b. The proof is bound to one request: the holder signed the hash of the call this door is
    // serving, so a captured proof cannot authorize another one. The unbound entry point passes
    // None; a door carrying a holder proof must pass its request.
    if let Some(request) = request {
        if proof.request_hash != request.hash() {
            return Err(PrincipalRefusal::RequestMismatch);
        }
    }

    // 4. Workspace is a tenancy check; audience is not. No pin means no v1 assertion.
    let (pin_workspace, _) = ctx.workspace_pin.ok_or(PrincipalRefusal::Unpinned)?;
    if claims.workspace != pin_workspace {
        return Err(PrincipalRefusal::WorkspaceMismatch);
    }

    // 5. Both the proof's target and the signed audience must name this door.
    if proof.target != ctx.target || !audience_matches(&claims.audience, ctx.target) {
        return Err(PrincipalRefusal::AudienceMismatch);
    }

    // 6. Skew on both ends, and the max TTL re-checked so a buggy mint cannot stretch a claim.
    let skew = CLOCK_SKEW_MS as u64;
    if ctx.now_ms.saturating_add(skew) < claims.issued_at_ms {
        return Err(PrincipalRefusal::NotYetValid);
    }
    if ctx.now_ms.saturating_sub(skew) >= claims.expires_at_ms {
        return Err(PrincipalRefusal::Expired);
    }
    if claims.expires_at_ms.saturating_sub(claims.issued_at_ms) > MAX_ASSERTION_TTL_MS {
        return Err(PrincipalRefusal::Malformed);
    }
    // An epoch-bearing assertion claims the workspace's revocation state, so it may not be
    // older than the one maximum age allows, with the same skew as the expiry checks. A legacy
    // epoch-0 claim carries no revocation claim to outlive. The flag keeps today's bytes when off.
    if ctx.enforce_max_age
        && claims.grant_epoch != 0
        && ctx.now_ms.saturating_sub(claims.issued_at_ms) > MAX_EPOCH_CREDENTIAL_AGE_MS + skew
    {
        return Err(PrincipalRefusal::CredentialAge);
    }

    // 7. Policy can only restrict: strict refuses everything but this device's own audience.
    if claims.policy == Policy::Strict && !narrows_to_device(&claims.audience, ctx.target) {
        return Err(PrincipalRefusal::PolicyDenied);
    }

    // 8. Report the epoch outcome; only the caller may raise its own pin.
    let epoch_outcome = epoch_outcome(claims.grant_epoch, ctx.workspace_pin);
    if epoch_outcome == EpochOutcome::Stale {
        return Err(PrincipalRefusal::StaleEpoch);
    }
    // C4-5: an equal epoch is not proof that the pin is current while no signed fact has
    // confirmed it - a device that was offline during a bump holds a pin that may be behind.
    // A higher epoch is reported as Raised and the caller raises and confirms the pin to it.
    if ctx.enforce_confirm
        && claims.grant_epoch != 0
        && epoch_outcome == EpochOutcome::Unchanged
        && !ctx.pin_confirmed
    {
        return Err(PrincipalRefusal::EpochUnconfirmed);
    }

    // 9. Role and the signed service narrowing: the door's own capability check still runs in the
    // one `authorize` pass; this is the claim's default-deny ceiling, nothing more.
    if claims.role == Role::Member && is_service_door(ctx.target) {
        return Err(PrincipalRefusal::RoleDenied);
    }
    if let Audience::Service(name) = &claims.audience {
        if let Some(services) = &claims.services {
            if !services.iter().any(|service| service == name) {
                return Err(PrincipalRefusal::ServiceDenied);
            }
        }
    }

    // 10. A captured proof must not be fresh an hour later.
    if proof.issued_at_ms.abs_diff(ctx.now_ms) > skew {
        return Err(PrincipalRefusal::ProofExpired);
    }

    // 11. Last: one presentation of this holder nonce.
    if !replay.first_use(&claims.holder, &proof.nonce, proof.issued_at_ms, ctx.now_ms) {
        return Err(PrincipalRefusal::Replay);
    }

    Ok(AdmittedPrincipal {
        principal: claims.principal.clone(),
        role: claims.role,
        services: claims.services.clone(),
        grant_epoch: claims.grant_epoch,
        allow_destructive: claims.allow_destructive,
        expires_at_ms: claims.expires_at_ms,
        holder: claims.holder.clone(),
        assertion_nonce: claims.nonce.clone(),
        epoch_outcome,
    })
}
