//! Grant signing.
//!
//! A grant is the second signature of the two the design separates: the mesh pins *who the machine
//! is*, and a console-signed grant says *what a person may do*. The device verifies it offline
//! against a pinned console public key, so the message must be reconstructible from the grant alone
//! and must not be ambiguous.
//!
//! The type and the canonical message live in `summrise-core`, which the device also depends on:
//! the two ends of this signature share one definition rather than two copies that can drift. This
//! module only owns the console's policy — which tools may be named in a grant and how long a grant
//! may live — and the signing step.

use ed25519_dalek::{Signature, Signer, SigningKey};
use summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS;

// Re-exported so the console's public API and the internal callers both name the one shared type.
pub use summrise_core::grant::{canonical_message, Grant, GrantEnvelope};

/// The shortest lifetime a grant may be issued for: one minute. A born-expired grant is a
/// configuration error, not a grant.
pub const MIN_GRANT_LIFETIME_S: u64 = 60;

/// The longest lifetime a grant may be issued for: seven days.
pub const MAX_GRANT_LIFETIME_S: u64 = 7 * 24 * 60 * 60;

/// Why a grant presented to the proxy was refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VerifyError {
    /// The signature is absent, malformed, or not the console's.
    BadSignature,
    /// The grant is authentic but names a different device than the request.
    DeviceMismatch,
    /// The grant is authentic but has reached its expiry.
    Expired,
    /// The grant is authentic and live, but was minted before the workspace's last revocation.
    StaleEpoch,
}

/// Verify a presented grant against the console's own public key, this device and the clock.
///
/// The signature is checked first: an expired or misaddressed grant that is not authentic is a
/// signature failure, and the proxy must not act on any of its fields before that passes.
pub(crate) fn verify(
    grant_key: &SigningKey,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<(), VerifyError> {
    summrise_core::grant::verify(
        &envelope.grant,
        &envelope.signature,
        &grant_key.verifying_key(),
    )
    .map_err(|_| VerifyError::BadSignature)?;

    if envelope.grant.device_id != device_id {
        return Err(VerifyError::DeviceMismatch);
    }
    if now_ms >= envelope.grant.expires_at_ms {
        return Err(VerifyError::Expired);
    }
    // Zero is a grant from a console that predates the epoch: legacy, not stale. A nonzero epoch
    // must be the workspace's own, and the refusal is the same closed-set name whoever presented it.
    if envelope.grant.grant_epoch != 0 && envelope.grant.grant_epoch != current_epoch {
        return Err(VerifyError::StaleEpoch);
    }
    Ok(())
}

/// Why a grant was refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GrantError {
    /// No tools were requested; a grant that permits nothing is a mistake, not a grant.
    EmptyTools,
    /// At least one requested tool is not in the device's capability registry.
    UnknownTool,
    /// The requested lifetime is shorter than [`MIN_GRANT_LIFETIME_S`].
    ExpiryTooShort,
    /// The requested lifetime is longer than [`MAX_GRANT_LIFETIME_S`].
    ExpiryTooLong,
    /// An epoch-bearing grant was requested for longer than [`MAX_EPOCH_CREDENTIAL_AGE_MS`].
    EpochLifetimeTooLong,
}

/// A grant and its signature, ready for the wire.
pub(crate) struct SignedGrant {
    pub(crate) grant: Grant,
    pub(crate) signature: Signature,
}

/// Validate the request and sign the canonical message.
///
/// A lifetime is accepted in `MIN_GRANT_LIFETIME_S..=MAX_GRANT_LIFETIME_S`; both bounds are errors,
/// because a grant that has already expired when it is issued is a configuration mistake.
/// `allow_destructive` is the operator's explicit consent and is signed with the rest: the device
/// can only pre-approve a destructive tool when the document says so.
pub(crate) fn sign(
    grant_key: &SigningKey,
    device_id: &str,
    tools: Vec<String>,
    expires_in_s: u64,
    allow_destructive: bool,
    now_ms: u64,
    grant_epoch: u64,
) -> Result<SignedGrant, GrantError> {
    if tools.is_empty() {
        return Err(GrantError::EmptyTools);
    }
    if tools
        .iter()
        .any(|tool| summrise_core::registry::tool(tool).is_none())
    {
        return Err(GrantError::UnknownTool);
    }
    if expires_in_s < MIN_GRANT_LIFETIME_S {
        return Err(GrantError::ExpiryTooShort);
    }
    if expires_in_s > MAX_GRANT_LIFETIME_S {
        return Err(GrantError::ExpiryTooLong);
    }
    // An epoch-bearing grant claims the workspace's revocation state, so it may not be signed
    // to outlive the one maximum age: a device refuses a longer one even before its expiry.
    if grant_epoch != 0 && expires_in_s * 1_000 > MAX_EPOCH_CREDENTIAL_AGE_MS {
        return Err(GrantError::EpochLifetimeTooLong);
    }

    let expires_at_ms = now_ms.saturating_add(expires_in_s * 1_000);
    let grant = Grant {
        device_id: device_id.to_owned(),
        tools,
        expires_at_ms,
        allow_destructive,
        // Sixteen random bytes per signed grant: the device refuses a nonce it has already admitted,
        // which is what turns a captured frame into one that runs once.
        nonce: crate::hex::encode(&crate::auth::random_32()[..16]),
        grant_epoch,
    };
    let signature = grant_key.sign(canonical_message(&grant).as_bytes());

    Ok(SignedGrant { grant, signature })
}

/// Sign for one device in the shape that device can verify.
///
/// A device that never advertised the epoch pin verifies only the legacy five-line canonical
/// message, so its grant carries no epoch claim: signing the workspace epoch for it would make
/// the signature unreadable (`BadSignature`). A device that did advertise the pin keeps the
/// epoch-bearing six-line form, so a revocation still reaches it. This is a choice about bytes,
/// not a second authorization — the operator's consent and the single audit row are unchanged.
pub(crate) fn sign_for_device(
    grant_key: &SigningKey,
    device_id: &str,
    tools: Vec<String>,
    expires_in_s: u64,
    allow_destructive: bool,
    now_ms: u64,
    epoch_claim: Option<u64>,
) -> Result<SignedGrant, GrantError> {
    // `None` is a device that never advertised the pin: no epoch line, so its 2.0.47 verifier
    // reads the same bytes. `Some` is the workspace epoch for a device that did advertise it.
    let grant_epoch = epoch_claim.unwrap_or(0);
    sign(
        grant_key,
        device_id,
        tools,
        expires_in_s,
        allow_destructive,
        now_ms,
        grant_epoch,
    )
}

/// The 2.0.47 verifier's canonical message (tag `197d6de4`, `device/core/src/grant.rs:89-104`):
/// four facts plus the nonce line when present, with no epoch line. Kept under `cfg(test)` so the
/// compatibility tests here and at the HTTP door replay the same mirror of the old device.
#[cfg(test)]
pub(crate) fn canonical_2047(grant: &Grant) -> String {
    let facts = format!(
        "grant\n{}\n{}\n{}\n{}",
        grant.device_id,
        grant.tools.join(","),
        grant.expires_at_ms,
        grant.allow_destructive
    );
    if grant.nonce.is_empty() {
        facts
    } else {
        format!("{facts}\n{}", grant.nonce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [0x22; 32];

    #[test]
    fn a_grant_is_signed_over_the_canonical_message() {
        let key = SigningKey::from_bytes(&SEED);
        let tools = vec!["files.read".to_owned(), "memory.search".to_owned()];

        let signed = sign(&key, "ab12", tools.clone(), 60, false, 1_000, 0).expect("a valid grant");

        assert_eq!(signed.grant.expires_at_ms, 61_000);
        assert_eq!(signed.grant.tools, tools);
        assert!(
            !signed.grant.allow_destructive,
            "destructive consent is off unless the request asked for it"
        );
        // The nonce is the fifth signed field: sixteen random bytes, hex.
        assert_eq!(signed.grant.nonce.len(), 32, "{}", signed.grant.nonce);
        assert!(
            signed
                .grant
                .nonce
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit()),
            "the nonce is hex: {}",
            signed.grant.nonce
        );
        let message = canonical_message(&signed.grant);
        assert_eq!(
            message,
            format!(
                "grant\nab12\nfiles.read,memory.search\n61000\nfalse\n{}",
                signed.grant.nonce
            )
        );
        key.verifying_key()
            .verify_strict(message.as_bytes(), &signed.signature)
            .expect("the signature covers exactly the canonical string");
    }

    #[test]
    fn two_grants_for_the_same_request_carry_different_nonces() {
        let key = SigningKey::from_bytes(&SEED);
        let first = sign(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            0,
        )
        .expect("a valid grant");
        let second = sign(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            0,
        )
        .expect("a valid grant");
        assert_ne!(
            first.grant.nonce, second.grant.nonce,
            "a nonce that repeated would let one consent cover two calls"
        );
    }

    #[test]
    fn an_explicit_destructive_consent_is_signed_into_the_grant() {
        let key = SigningKey::from_bytes(&SEED);
        let signed = sign(
            &key,
            "ab12",
            vec!["files.write".to_owned()],
            60,
            true,
            1_000,
            0,
        )
        .expect("a valid grant");

        assert!(signed.grant.allow_destructive);
        assert_eq!(
            canonical_message(&signed.grant),
            format!(
                "grant\nab12\nfiles.write\n61000\ntrue\n{}",
                signed.grant.nonce
            )
        );
        key.verifying_key()
            .verify_strict(
                canonical_message(&signed.grant).as_bytes(),
                &signed.signature,
            )
            .expect("the flag is part of the signed message");
    }

    /// **G8 mixed fleet, finding.** A 2.0.47 device verifies the five-line message above, while
    /// this build signs the epoch as a sixth line whenever it is non-zero - and `POST /grants`
    /// always passes the workspace epoch (`http.rs` `create_grant`). A grant minted here therefore
    /// fails `grant::verify` on a 2.0.47 device with `BadSignature`. A legacy grant (epoch 0) is
    /// byte-identical on both sides and still verifies: that is the shape a compatibility shim
    /// would forward to a device that did not advertise the epoch pin.
    #[test]
    fn an_epoch_bearing_grant_is_unreadable_to_a_2_0_47_device() {
        let key = SigningKey::from_bytes(&SEED);
        let signed = sign(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            7,
        )
        .expect("a valid grant");
        assert_ne!(
            canonical_message(&signed.grant),
            canonical_2047(&signed.grant),
            "the epoch is a sixth signed line"
        );
        key.verifying_key()
            .verify_strict(canonical_2047(&signed.grant).as_bytes(), &signed.signature)
            .expect_err("a 2.0.47 device cannot verify an epoch-bearing grant");

        let legacy = sign(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            0,
        )
        .expect("a legacy grant");
        assert_eq!(
            canonical_message(&legacy.grant),
            canonical_2047(&legacy.grant),
            "without an epoch both sides sign the same bytes"
        );
        key.verifying_key()
            .verify_strict(canonical_2047(&legacy.grant).as_bytes(), &legacy.signature)
            .expect("a legacy grant verifies on both sides");
    }

    #[test]
    fn the_console_refuses_to_sign_an_epoch_grant_longer_than_the_max() {
        let key = SigningKey::from_bytes(&SEED);
        let max_s = summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS / 1_000;
        assert_eq!(
            sign(
                &key,
                "ab12",
                vec!["files.read".to_owned()],
                max_s + 1,
                false,
                0,
                2
            )
            .err(),
            Some(GrantError::EpochLifetimeTooLong),
            "an epoch-bearing grant may not be signed to outlive the credential max"
        );
        assert!(
            sign(
                &key,
                "ab12",
                vec!["files.read".to_owned()],
                max_s,
                false,
                0,
                2
            )
            .is_ok(),
            "exactly the max is allowed"
        );
        assert!(
            sign(
                &key,
                "ab12",
                vec!["files.read".to_owned()],
                MAX_GRANT_LIFETIME_S,
                false,
                0,
                0
            )
            .is_ok(),
            "a legacy epoch-0 grant carries no revocation claim to outlive"
        );
    }

    #[test]
    fn refusals_are_typed() {
        let key = SigningKey::from_bytes(&SEED);
        assert_eq!(
            sign(&key, "ab12", Vec::new(), 60, false, 0, 0).err(),
            Some(GrantError::EmptyTools)
        );
        assert_eq!(
            sign(
                &key,
                "ab12",
                vec!["no.such.tool".to_owned()],
                60,
                false,
                0,
                0
            )
            .err(),
            Some(GrantError::UnknownTool)
        );
        assert_eq!(
            sign(
                &key,
                "ab12",
                vec!["files.read".to_owned()],
                MAX_GRANT_LIFETIME_S + 1,
                false,
                0,
                0
            )
            .err(),
            Some(GrantError::ExpiryTooLong)
        );
    }

    #[test]
    fn a_stale_epoch_grant_is_refused_and_a_legacy_grant_is_admitted() {
        let key = SigningKey::from_bytes(&SEED);
        let envelope = |epoch: u64| {
            let signed = sign(
                &key,
                "ab12",
                vec!["files.read".to_owned()],
                60,
                false,
                1_000,
                epoch,
            )
            .expect("a valid grant");
            GrantEnvelope {
                grant: signed.grant,
                signature: crate::hex::encode(&signed.signature.to_bytes()),
            }
        };

        let current = envelope(2);
        assert_eq!(
            verify(&key, &current, "ab12", 2_000, 2),
            Ok(()),
            "a grant at the workspace's epoch is live"
        );
        assert_eq!(
            verify(&key, &current, "ab12", 2_000, 3),
            Err(VerifyError::StaleEpoch),
            "the same grant is stale once the workspace bumps"
        );
        let stale = envelope(1);
        assert_eq!(
            verify(&key, &stale, "ab12", 2_000, 2),
            Err(VerifyError::StaleEpoch)
        );
        // A grant from a console that predates the epoch carries none: it is read as legacy, not
        // as stale, so a rolling upgrade does not refuse every old console.
        let legacy = envelope(0);
        assert_eq!(verify(&key, &legacy, "ab12", 2_000, 2), Ok(()));
    }

    /// **R48 compat shim.** A device that never advertised the pin gets epoch 0 even when the
    /// workspace is at 7: the signature is then byte-identical to the 2.0.47 mirror and verifies.
    #[test]
    fn a_device_without_the_pin_gets_a_verifiable_legacy_grant() {
        let key = SigningKey::from_bytes(&SEED);
        let signed = sign_for_device(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            None,
        )
        .expect("a valid grant");

        assert_eq!(
            signed.grant.grant_epoch, 0,
            "no advertised pin, no epoch claim"
        );
        let mirrored = canonical_2047(&signed.grant);
        assert_eq!(
            canonical_message(&signed.grant),
            mirrored,
            "the legacy message has no sixth line"
        );
        key.verifying_key()
            .verify_strict(mirrored.as_bytes(), &signed.signature)
            .expect("a 2.0.47 device verifies the grant");
    }

    /// **R48 compat shim.** Once the pin is advertised, the workspace epoch is kept: no downgrade
    /// to a legacy grant, and the epoch-bearing bytes still verify here and not on the old mirror.
    #[test]
    fn a_device_with_the_pin_keeps_the_epoch_grant() {
        let key = SigningKey::from_bytes(&SEED);
        let signed = sign_for_device(
            &key,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            Some(7),
        )
        .expect("a valid grant");

        assert_eq!(signed.grant.grant_epoch, 7, "the pin is not downgraded");
        let canonical = canonical_message(&signed.grant);
        assert_ne!(
            canonical,
            canonical_2047(&signed.grant),
            "the epoch occupies a sixth line"
        );
        key.verifying_key()
            .verify_strict(canonical.as_bytes(), &signed.signature)
            .expect("the new device verifies the epoch grant");
        key.verifying_key()
            .verify_strict(canonical_2047(&signed.grant).as_bytes(), &signed.signature)
            .expect_err("a legacy verifier cannot read an epoch grant");
    }
}
