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
use summrise_protocol::SubkeyCertificate;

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

/// Which key a presented grant's signature verified under.
///
/// The console tells the device which certificate to expect beside the forwarded grant: the root
/// (no certificate — the default deployment and every legacy grant) or the deployment's configured
/// epoch subkey. It is a statement about a signature that already verified, never a permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VerifyAuthority {
    /// The workspace root key: the pin every device already carries.
    Root,
    /// The deployment's configured epoch subkey, admitted only through its certificate.
    Subkey,
}

/// Verify a presented grant against the console's own public key, this device and the clock.
///
/// The signature is checked first: an expired or misaddressed grant that is not authentic is a
/// signature failure, and the proxy must not act on any of its fields before that passes. The
/// pinned root signs first — every grant that predates the epoch subkey stays acceptable under
/// it — and a grant the root did not sign is then allowed only as the configured subkey's,
/// through the certificate the console holds: chain-checked against the root at the grant's own
/// epoch (epoch 0 is never subkey-signed) with the configured key named. Any failure is the same
/// closed signature refusal; "no subkey configured" means the root is the only authority.
pub(crate) fn verify_configured(
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<VerifyAuthority, VerifyError> {
    verify_with(
        grant_key,
        subkey,
        envelope,
        device_id,
        now_ms,
        current_epoch,
    )
}

fn verify_with(
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<VerifyAuthority, VerifyError> {
    let authority = if summrise_core::grant::verify(
        &envelope.grant,
        &envelope.signature,
        &grant_key.verifying_key(),
    )
    .is_ok()
    {
        // The pinned root signed it: the path every pre-subkey grant and both defaults take.
        VerifyAuthority::Root
    } else {
        // The root did not sign it. Only the configured subkey may have, and only through its
        // certificate: the chain is checked against the root this path already pins, bound to
        // the grant's own epoch, and the key it names must be the configured one. Any failure
        // is the same closed signature refusal; no field is believed before this passes.
        let Some(subkey) = subkey else {
            return Err(VerifyError::BadSignature);
        };
        if envelope.grant.grant_epoch == 0 {
            return Err(VerifyError::BadSignature);
        }
        let chained = subkey
            .certificate
            .verify_chain(
                &grant_key.verifying_key(),
                subkey.min_epoch,
                envelope.grant.grant_epoch,
                now_ms,
            )
            .map_err(|_| VerifyError::BadSignature)?;
        if chained != subkey.key.verifying_key() {
            return Err(VerifyError::BadSignature);
        }
        summrise_core::grant::verify(&envelope.grant, &envelope.signature, &chained)
            .map_err(|_| VerifyError::BadSignature)?;
        VerifyAuthority::Subkey
    };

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
    Ok(authority)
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
    /// The configured epoch subkey does not chain to the root at this grant's epoch (bad
    /// signature, revoked epoch, epoch mismatch or expiry), or the configured key is not the
    /// certificate's. A deployment fault, never something a request chose; it names no key
    /// material, and it is never a silent fallback to the root.
    SubkeyInvalid,
}

/// A grant and its signature, ready for the wire.
pub(crate) struct SignedGrant {
    pub(crate) grant: Grant,
    pub(crate) signature: Signature,
    /// The epoch subkey certificate the signature chains to, when a subkey signed. The caller
    /// carries it beside the envelope; `None` is the root path and the unchanged wire.
    pub(crate) subkey: Option<SubkeyCertificate>,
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
    sign_with(
        grant_key,
        None,
        device_id,
        tools,
        expires_in_s,
        allow_destructive,
        now_ms,
        grant_epoch,
    )
}

/// [`sign`], optionally signing with an epoch subkey instead of the root.
///
/// A subkey is believed only when its certificate chains to this workspace's root
/// (`grant_key`'s public half), is at or above its floor, names this grant's own epoch and is
/// not expired, and only when the configured key is the one the certificate names. Any failure
/// is [`GrantError::SubkeyInvalid`]: a broken subkey never silently falls back to the root.
/// The one exception is a legacy epoch-0 grant, which stays root-signed with no certificate
/// even when a subkey is configured: epoch equality against a certificate at epoch N is
/// impossible at 0, and a verifier that predates the epoch pins the root and reads the
/// five-line message.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_with(
    grant_key: &SigningKey,
    subkey: Option<crate::assertion::SubkeyMint<'_>>,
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
    let (signing, certificate) = match subkey {
        None => (grant_key, None),
        Some(_) if grant_epoch == 0 => (grant_key, None),
        Some(subkey) => {
            let chained = subkey
                .certificate
                .verify_chain(
                    &grant_key.verifying_key(),
                    subkey.min_epoch,
                    grant.grant_epoch,
                    now_ms,
                )
                .map_err(|_| GrantError::SubkeyInvalid)?;
            if chained != subkey.key.verifying_key() {
                return Err(GrantError::SubkeyInvalid);
            }
            (subkey.key, Some(subkey.certificate.clone()))
        }
    };
    let signature = signing.sign(canonical_message(&grant).as_bytes());

    Ok(SignedGrant {
        grant,
        signature,
        subkey: certificate,
    })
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

/// [`sign_for_device`], signing with the deployment's subkey when one is configured.
///
/// The `None` arm calls [`sign_for_device`] itself, so "no subkey configured" is the exact old
/// call. With a subkey configured, an epoch-bearing grant (`Some`) is chain-checked against
/// the grant's epoch and signed by the subkey; the legacy `None` claim stays root-signed with
/// no certificate, as [`sign_with`] rules.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_for_device_configured(
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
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
    match subkey {
        Some(subkey) => sign_with(
            grant_key,
            Some(subkey.mint()),
            device_id,
            tools,
            expires_in_s,
            allow_destructive,
            now_ms,
            grant_epoch,
        ),
        None => sign_for_device(
            grant_key,
            device_id,
            tools,
            expires_in_s,
            allow_destructive,
            now_ms,
            epoch_claim,
        ),
    }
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
            verify_configured(&key, None, &current, "ab12", 2_000, 2),
            Ok(VerifyAuthority::Root),
            "a grant at the workspace's epoch is live"
        );
        assert_eq!(
            verify_configured(&key, None, &current, "ab12", 2_000, 3),
            Err(VerifyError::StaleEpoch),
            "the same grant is stale once the workspace bumps"
        );
        let stale = envelope(1);
        assert_eq!(
            verify_configured(&key, None, &stale, "ab12", 2_000, 2),
            Err(VerifyError::StaleEpoch)
        );
        // A grant from a console that predates the epoch carries none: it is read as legacy, not
        // as stale, so a rolling upgrade does not refuse every old console.
        let legacy = envelope(0);
        assert_eq!(
            verify_configured(&key, None, &legacy, "ab12", 2_000, 2),
            Ok(VerifyAuthority::Root)
        );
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

    // -------------------------------------------------------------------------------------------
    // The epoch subkey (C5b M1 Step 2): a configured subkey signs epoch-bearing grants after its
    // certificate chains to the root. No subkey configured, and every legacy epoch-0 grant, stay
    // on the root path exactly as before; a present-but-broken certificate is refused, never a
    // silent root fallback.
    // -------------------------------------------------------------------------------------------

    const SUBKEY_SEED: [u8; 32] = [0x23; 32];

    fn subkey_key() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn certificate_for(
        issuer: &SigningKey,
        epoch: u64,
        issued_at_ms: u64,
    ) -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(issuer, epoch, &subkey_key().verifying_key(), issued_at_ms)
    }

    fn configured_subkey(epoch: u64) -> crate::assertion::Subkey {
        crate::assertion::Subkey {
            key: subkey_key(),
            certificate: certificate_for(&SigningKey::from_bytes(&SEED), epoch, 1_000),
            min_epoch: 0,
        }
    }

    #[test]
    fn a_configured_subkey_signs_an_epoch_grant_and_carries_its_certificate() {
        let root = SigningKey::from_bytes(&SEED);
        let subkey = configured_subkey(2);
        let signed = sign_for_device_configured(
            &root,
            Some(&subkey),
            "ab12",
            vec!["files.write".to_owned()],
            60,
            true,
            1_000,
            Some(2),
        )
        .expect("a subkey grant");

        assert_eq!(signed.grant.grant_epoch, 2);
        assert_eq!(
            signed.grant.tools,
            vec!["files.write".to_owned()],
            "the scope is the request's, unchanged by the signer"
        );
        assert!(
            signed.grant.allow_destructive,
            "destructive consent is the operator's, unchanged by the signer"
        );
        assert_eq!(signed.subkey, Some(subkey.certificate.clone()));
        let message = canonical_message(&signed.grant);
        subkey
            .key
            .verifying_key()
            .verify_strict(message.as_bytes(), &signed.signature)
            .expect("the subkey signed");
        root.verifying_key()
            .verify_strict(message.as_bytes(), &signed.signature)
            .expect_err("the root did not sign this one");
    }

    #[test]
    fn without_a_subkey_the_grant_mint_is_the_root_path() {
        let root = SigningKey::from_bytes(&SEED);
        let signed = sign_for_device_configured(
            &root,
            None,
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            Some(2),
        )
        .expect("a root grant");

        assert_eq!(signed.subkey, None, "no certificate on the root path");
        let expected = root.sign(canonical_message(&signed.grant).as_bytes());
        assert_eq!(
            signed.signature.to_bytes(),
            expected.to_bytes(),
            "no subkey configured is the exact old root call"
        );
    }

    #[test]
    fn a_legacy_epoch_zero_grant_stays_root_signed_even_with_a_subkey_configured() {
        let root = SigningKey::from_bytes(&SEED);
        let subkey = configured_subkey(2);
        let signed = sign_for_device_configured(
            &root,
            Some(&subkey),
            "ab12",
            vec!["files.read".to_owned()],
            60,
            false,
            1_000,
            None,
        )
        .expect("a legacy grant");

        assert_eq!(
            signed.grant.grant_epoch, 0,
            "no advertised pin, no epoch claim"
        );
        assert_eq!(
            signed.subkey, None,
            "epoch-0 grants stay root-signed with no certificate"
        );
        let mirrored = canonical_2047(&signed.grant);
        assert_eq!(canonical_message(&signed.grant), mirrored);
        root.verifying_key()
            .verify_strict(mirrored.as_bytes(), &signed.signature)
            .expect("a 2.0.47 device verifies the legacy grant under the root");
        subkey
            .key
            .verifying_key()
            .verify_strict(mirrored.as_bytes(), &signed.signature)
            .expect_err("the subkey never signs a legacy grant");
    }

    #[test]
    fn a_broken_subkey_is_refused_not_fallen_back_to_the_root() {
        use summrise_protocol::MAX_SUBKEY_CERT_AGE_MS;

        let root = SigningKey::from_bytes(&SEED);
        let other_root = SigningKey::from_bytes(&[0x24; 32]);
        let good = certificate_for(&root, 2, 1_000);
        let cases = [
            (
                "bad root signature",
                certificate_for(&other_root, 2, 1_000),
                0,
                1_000,
            ),
            ("revoked epoch", good.clone(), 3, 1_000),
            ("epoch mismatch", certificate_for(&root, 3, 1_000), 0, 1_000),
            (
                "expired",
                certificate_for(&root, 2, 0),
                0,
                MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
        ];
        for (label, certificate, min_epoch, now_ms) in cases {
            assert_eq!(
                sign_with(
                    &root,
                    Some(crate::assertion::SubkeyMint {
                        key: &subkey_key(),
                        certificate: &certificate,
                        min_epoch,
                    }),
                    "ab12",
                    vec!["files.read".to_owned()],
                    60,
                    false,
                    now_ms,
                    2,
                )
                .err(),
                Some(GrantError::SubkeyInvalid),
                "{label}"
            );
        }
        // A certificate for another key than the configured one is refused too.
        let other_subkey = SigningKey::from_bytes(&[0x25; 32]);
        let cert = summrise_protocol::sign_subkey(&root, 2, &other_subkey.verifying_key(), 1_000);
        assert_eq!(
            sign_with(
                &root,
                Some(crate::assertion::SubkeyMint {
                    key: &subkey_key(),
                    certificate: &cert,
                    min_epoch: 0,
                }),
                "ab12",
                vec!["files.read".to_owned()],
                60,
                false,
                1_000,
                2,
            )
            .err(),
            Some(GrantError::SubkeyInvalid),
            "the configured key is not the certificate's"
        );
    }

    #[test]
    fn verify_configured_admits_root_and_subkey_grants_and_refuses_the_rest() {
        let root = SigningKey::from_bytes(&SEED);
        let subkey = configured_subkey(2);
        let envelope = |signed: SignedGrant| GrantEnvelope {
            grant: signed.grant,
            signature: crate::hex::encode(&signed.signature.to_bytes()),
        };
        let root_signed = envelope(
            sign(
                &root,
                "ab12",
                vec!["files.read".to_owned()],
                60,
                false,
                1_000,
                2,
            )
            .expect("a root grant"),
        );
        let subkey_signed = envelope(
            sign_for_device_configured(
                &root,
                Some(&subkey),
                "ab12",
                vec!["files.read".to_owned()],
                60,
                false,
                1_000,
                Some(2),
            )
            .expect("a subkey grant"),
        );

        assert_eq!(
            verify_configured(&root, Some(&subkey), &root_signed, "ab12", 2_000, 2),
            Ok(VerifyAuthority::Root),
            "a root-signed grant still verifies with a subkey configured"
        );
        assert_eq!(
            verify_configured(&root, Some(&subkey), &subkey_signed, "ab12", 2_000, 2),
            Ok(VerifyAuthority::Subkey),
            "a subkey-signed grant verifies against the configured subkey"
        );
        assert_eq!(
            verify_configured(&root, None, &subkey_signed, "ab12", 2_000, 2),
            Err(VerifyError::BadSignature),
            "with no subkey configured the root alone decides, as today"
        );
        // Scope, expiry and epoch semantics are unchanged under the subkey: the signature
        // passes first, then the same device, expiry and epoch refusals as the root path.
        assert_eq!(
            verify_configured(&root, Some(&subkey), &subkey_signed, "cd12", 2_000, 2),
            Err(VerifyError::DeviceMismatch)
        );
        assert_eq!(
            verify_configured(&root, Some(&subkey), &subkey_signed, "ab12", 61_000, 2),
            Err(VerifyError::Expired)
        );
        assert_eq!(
            verify_configured(&root, Some(&subkey), &subkey_signed, "ab12", 2_000, 3),
            Err(VerifyError::StaleEpoch)
        );
        let mut tampered = subkey_signed.clone();
        tampered.grant.allow_destructive = true;
        assert_eq!(
            verify_configured(&root, Some(&subkey), &tampered, "ab12", 2_000, 2),
            Err(VerifyError::BadSignature),
            "a widened consent is not the signed grant"
        );
        // A grant the subkey *key* signed at another epoch is not the certificate's grant:
        // epoch equality binds the subkey to its own epoch, so the signature is refused
        // even though the subkey's public key would verify it.
        let foreign_epoch = envelope(
            sign(
                &subkey.key,
                "ab12",
                vec!["files.read".to_owned()],
                60,
                false,
                1_000,
                3,
            )
            .expect("signed by the subkey key at another epoch"),
        );
        assert_eq!(
            verify_configured(&root, Some(&subkey), &foreign_epoch, "ab12", 2_000, 3),
            Err(VerifyError::BadSignature)
        );
    }
}
