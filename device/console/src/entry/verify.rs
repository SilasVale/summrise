//! The entry door's assertion verifier: the one root-or-subkey-signature / workspace / window pass the
//! route arm and the identity-mapping http path share.
//!
//! Split from `entry.rs` (third cut). `verify_assertion` checks an assertion envelope only;
//! `verify_credential` adds the hash-bound holder proof. `check_assertion` is the common pass,
//! with the route door's current-epoch term as its one switch.

use super::*;

/// Verify one assertion envelope against this console's own keys.
///
/// The holder proof is not checked here: the entry already checked it offline before forwarding,
/// and this is an identity mapping for the handler that runs next, not an authorization decision.
/// The signature (the root's, or the configured epoch subkey's through its certificate), the
/// workspace and the validity window are.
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

/// The one signature / workspace / window pass both entry verifiers share.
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
    let message = envelope.canonical_message();
    let signature = Signature::from_bytes(&signature);
    // Try-both, exactly as the console's grant verifier (`grants::verify_with`) rules: the
    // pinned root signs first - every pre-subkey assertion stays acceptable under it until
    // the root retires - and only a signature the root did not make may be the configured
    // epoch subkey's, through the certificate this console holds. The chain is re-checked
    // per request (root signature, deployment floor, the assertion's own epoch, expiry), not
    // only at startup, so a certificate that ages out or falls below the floor stops
    // admitting here even though it admitted at boot - the same fail-closed shape the mint
    // applies when it signs. Any failure is the one closed `bad_assertion`; no field is
    // believed before one of the two signatures passes.
    if app
        .grant_key
        .verifying_key()
        .verify_strict(message.as_bytes(), &signature)
        .is_err()
    {
        let Some(subkey) = app.subkey.as_ref() else {
            return Err("bad_assertion");
        };
        let chained = subkey
            .certificate
            .verify_chain(
                &app.grant_key.verifying_key(),
                subkey.min_epoch,
                envelope.assertion.grant_epoch,
                now_ms,
            )
            .map_err(|_| "bad_assertion")?;
        if chained != subkey.key.verifying_key() {
            return Err("bad_assertion");
        }
        chained
            .verify_strict(message.as_bytes(), &signature)
            .map_err(|_| "bad_assertion")?;
    }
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
    /// The root- or subkey-signed assertion envelope (D1/D2 passed).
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

#[cfg(test)]
mod tests {
    use super::{verify_assertion, verify_credential};

    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, ProofEnvelope, Role,
        ASSERTION_VERSION, PROOF_VERSION,
    };

    use crate::entry::tests::{console, console_with_subkey_and_broker, NOW, SUBKEY_SEED};
    use crate::http::AppState;

    /// The root the entry fixtures load (`grant.key` holds seed `0x22`).
    fn root_key() -> SigningKey {
        SigningKey::from_bytes(&[0x22; 32])
    }

    fn subkey_signing() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn foreign_key() -> SigningKey {
        SigningKey::from_bytes(&[0x46; 32])
    }

    fn holder_key() -> SigningKey {
        SigningKey::from_bytes(&[0x33; 32])
    }

    fn workspace_of(app: &AppState) -> String {
        app.workspace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .id
            .as_hex()
    }

    /// An assertion envelope signed by `signer`, in this workspace unless the caller names
    /// another, at the window the caller chooses.
    fn assertion_signed_by(
        signer: &SigningKey,
        workspace: String,
        grant_epoch: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
    ) -> AssertionEnvelope {
        let holder = holder_key();
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace,
            principal: "00".repeat(16),
            role: Role::Operator,
            services: None,
            grant_epoch,
            issued_at_ms,
            expires_at_ms,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: crate::hex::encode(holder.verifying_key().as_bytes()),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        };
        let signature = crate::hex::encode(
            &signer
                .sign(claims.canonical_message().as_bytes())
                .to_bytes(),
        );
        AssertionEnvelope {
            assertion: claims,
            signature,
        }
    }

    fn own_workspace_assertion(
        signer: &SigningKey,
        app: &AppState,
        grant_epoch: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
    ) -> AssertionEnvelope {
        assertion_signed_by(
            signer,
            workspace_of(app),
            grant_epoch,
            issued_at_ms,
            expires_at_ms,
        )
    }

    /// The holder proof `verify_credential` expects for one assertion, at `NOW`.
    fn proof_for(assertion: &AssertionEnvelope) -> ProofEnvelope {
        let claims = &assertion.assertion;
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(assertion.signature.as_bytes());
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: crate::hex::encode(&hasher.finalize()),
            nonce: "bb".repeat(16),
            issued_at_ms: NOW,
            target: "mcp:console-entry".to_owned(),
            request_hash: "00".repeat(32),
        };
        let signature = crate::hex::encode(
            &holder_key()
                .sign(proof.canonical_message().as_bytes())
                .to_bytes(),
        );
        ProofEnvelope { proof, signature }
    }

    fn verify_text(
        app: &AppState,
        envelope: &AssertionEnvelope,
        now_ms: u64,
    ) -> Result<(), &'static str> {
        verify_assertion(
            app,
            &serde_json::to_string(envelope).expect("an envelope"),
            now_ms,
        )
        .map(|_| ())
    }

    #[test]
    fn a_configured_subkey_signed_assertion_verifies_at_the_entry_door() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        let envelope =
            own_workspace_assertion(&subkey_signing(), &app, 1, NOW - 1_000, NOW + 60_000);
        assert!(
            verify_text(&app, &envelope, NOW).is_ok(),
            "the configured subkey's assertion, through its chained certificate"
        );
        let proof = proof_for(&envelope);
        assert!(
            verify_credential(&app, &envelope, &proof, NOW).is_ok(),
            "and the route door's credential half with it"
        );
    }

    #[test]
    fn a_subkey_signed_assertion_is_refused_when_no_subkey_is_configured() {
        let (console, _dir) = console();
        let app = console.app();
        let envelope =
            own_workspace_assertion(&subkey_signing(), &app, 1, NOW - 1_000, NOW + 60_000);
        assert_eq!(verify_text(&app, &envelope, NOW), Err("bad_assertion"));
    }

    #[test]
    fn an_expired_subkey_signed_assertion_is_expired_not_bad() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        let envelope =
            own_workspace_assertion(&subkey_signing(), &app, 1, NOW - 660_000, NOW - 600_000);
        assert_eq!(
            verify_text(&app, &envelope, NOW),
            Err("expired"),
            "the signature passes on the subkey arm; the window is what refuses it"
        );
    }

    #[test]
    fn a_certificate_that_ages_out_after_startup_no_longer_admits() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        // The fixture certificate was issued at NOW and chain-checked at load. An assertion
        // cannot span the certificate's seven days (its own lifetime is capped at an hour), so
        // freshness is shown twice: one live assertion at boot, and one issued just before the
        // certificate expires whose own window is still live the moment after expiry.
        let at_boot =
            own_workspace_assertion(&subkey_signing(), &app, 1, NOW - 1_000, NOW + 60_000);
        assert_eq!(verify_text(&app, &at_boot, NOW), Ok(()), "fresh at boot");
        let near_expiry = own_workspace_assertion(
            &subkey_signing(),
            &app,
            1,
            NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1_000,
            NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 300_000,
        );
        assert_eq!(
            verify_text(
                &app,
                &near_expiry,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 500,
            ),
            Ok(()),
            "chain-checked before the certificate expires"
        );
        assert_eq!(
            verify_text(
                &app,
                &near_expiry,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
            Err("bad_assertion"),
            "per-request re-check: the startup chain no longer admits"
        );
    }

    #[test]
    fn a_subkey_assertion_at_another_epoch_than_its_certificate_is_refused() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        let envelope =
            own_workspace_assertion(&subkey_signing(), &app, 2, NOW - 1_000, NOW + 60_000);
        assert_eq!(verify_text(&app, &envelope, NOW), Err("bad_assertion"));
    }

    #[test]
    fn a_root_signed_assertion_still_verifies_with_a_subkey_configured() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        let at_epoch = own_workspace_assertion(&root_key(), &app, 1, NOW - 1_000, NOW + 60_000);
        assert!(verify_text(&app, &at_epoch, NOW).is_ok(), "the root arm");
        // The root arm does not consult the certificate at all: a root-signed assertion at
        // an epoch the certificate does not name still passes this door (the route door's
        // current-epoch term is a separate, later refusal).
        let at_other_epoch =
            own_workspace_assertion(&root_key(), &app, 2, NOW - 1_000, NOW + 60_000);
        assert!(
            verify_text(&app, &at_other_epoch, NOW).is_ok(),
            "try-both, never exclusive, at this door"
        );
    }

    #[test]
    fn a_foreign_signer_is_refused_and_a_foreign_workspace_is_named_after_the_signature() {
        let (console, _dir) = console_with_subkey_and_broker("http://127.0.0.1:1");
        let app = console.app();
        let foreign = own_workspace_assertion(&foreign_key(), &app, 1, NOW - 1_000, NOW + 60_000);
        assert_eq!(verify_text(&app, &foreign, NOW), Err("bad_assertion"));

        let elsewhere = assertion_signed_by(
            &subkey_signing(),
            "ff".repeat(16),
            1,
            NOW - 1_000,
            NOW + 60_000,
        );
        assert_eq!(
            verify_text(&app, &elsewhere, NOW),
            Err("workspace_mismatch"),
            "the subkey signature passes first; the workspace term then refuses it"
        );
    }
}
