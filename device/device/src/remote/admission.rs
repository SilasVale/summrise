//! The admission policy knobs: the documented feature gates, the maximum-age rule they enforce,
//! and the refusal code every door answers with.
//!
//! Each gate reads one environment variable and hands its value to a pure decision, so a test pins
//! the decision without mutating the process environment. Off is always today's byte-for-byte path.

use ed25519_dalek::VerifyingKey;
use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};
use summrise_protocol::SubkeyCertificate;

use super::GrantRefusal;

/// The JSON-RPC code a refusal that happened before the request could run answers with.
///
/// It is the console's own code for "not authorized", and the mesh answers the same one: the
/// caller's fix is the same either way — a grant that names this device and covers the tool.
pub(crate) const GRANT_REFUSAL_CODE: i32 = -32001;

/// The shared operator identity (C3): every door reads the principal credential
/// (`x-summrise-principal-credential` header and the MCP frame member) and verifies it in the
/// one admission pass by default, so the same operator session is admitted at any device's
/// door without per-boot opt-in. Only an explicit `SUMMRISE_C1_VERIFY=0` turns verification
/// off — the deployment rollback lever, so a bad pin can be backed out without a release.
/// When no principal is presented the legacy token/grant paths are untouched.
pub(crate) fn c1_verify_enabled() -> bool {
    c1_verify_from(std::env::var("SUMMRISE_C1_VERIFY").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn c1_verify_from(value: Option<&str>) -> bool {
    value != Some("0")
}

/// The documented P5 callee flag. `1` reads a mesh frame's optional `route` member and binds it
/// inside the one admission pass; anything else ignores the member, exactly as a device that
/// predates P5 does.
pub(crate) fn p5_mesh_enabled() -> bool {
    p5_mesh_from(std::env::var("SUMMRISE_P5_MESH").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn p5_mesh_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The documented C4 flag. `1` bounds the age of every epoch-bearing credential this device
/// admits; anything else leaves today's byte-for-byte admission in place.
pub(crate) fn c4_max_age_enabled() -> bool {
    max_age_enabled_from(std::env::var("SUMMRISE_C4_MAX_AGE").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn max_age_enabled_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The one maximum-age check both grant doors share, with the flag passed in.
///
/// An epoch-bearing credential claims the workspace's revocation state. The console never mints
/// one with more than [`MAX_EPOCH_CREDENTIAL_AGE_MS`] of life, so a remaining life beyond that
/// plus the clock skew proves it was minted outside the rule, and it is refused. The allowance
/// is the same skew every expiry check uses; that is why the residual for a device that never
/// learns a signed fact is the max plus the skew. A legacy epoch-0 grant is untouched: it makes
/// no revocation claim to outlive.
pub(crate) fn admit_max_age_with(
    grant_epoch: u64,
    remaining_ms: u64,
    enforce: bool,
) -> Result<(), GrantRefusal> {
    if !enforce || grant_epoch == 0 {
        return Ok(());
    }
    if remaining_ms > MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64 {
        return Err(GrantRefusal::CredentialAge);
    }
    Ok(())
}

/// [`admit_max_age_with`] under the device's flag.
pub(crate) fn admit_max_age(grant_epoch: u64, remaining_ms: u64) -> Result<(), GrantRefusal> {
    admit_max_age_with(grant_epoch, remaining_ms, c4_max_age_enabled())
}

/// The documented C4-5 flag. `1` refuses an equal-epoch credential while the device's pin is
/// unconfirmed; anything else leaves today's admission in place.
pub(crate) fn c4_epoch_confirm_enabled() -> bool {
    epoch_confirm_from(std::env::var("SUMMRISE_C4_EPOCH_CONFIRM").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn epoch_confirm_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The key one grant's signature is checked with, given the certificate beside it if any.
///
/// No certificate is the ordinary path: the pinned root itself, exactly as before, for an
/// epoch-bearing grant and a legacy one alike. A certificate is believed only after its chain
/// verifies against that pin — root signature first, then the floor, then epoch equality with
/// the grant's own epoch, then expiry — and a legacy epoch-0 grant never carries one (the mint
/// root-signs those), so a cert-bearing epoch-0 grant is refused rather than checked against
/// the root the certificate came with. Every chain failure is the one closed
/// [`GrantRefusal::BadSignature`]: the door learns nothing about epochs or keys from it, and
/// no signature is checked before the key it is checked with has been earned this way.
pub(crate) fn grant_verifying_key(
    root: &VerifyingKey,
    certificate: Option<&SubkeyCertificate>,
    grant_epoch: u64,
    min_epoch: u64,
    now_ms: u64,
) -> Result<VerifyingKey, GrantRefusal> {
    let trust = crate::entry::subkey::SubkeyTrust {
        root_key: *root,
        min_epoch,
    };
    match certificate {
        None => Ok(trust.root_key),
        Some(_) if grant_epoch == 0 => Err(GrantRefusal::BadSignature),
        Some(certificate) => trust
            .document_key(Some(certificate), grant_epoch, now_ms)
            .map_err(|_| GrantRefusal::BadSignature),
    }
}

/// [`grant_verifying_key`] under this process's floor.
///
/// The floor is the process floor ([`crate::node::process_min_epoch`]): the deployment flag and
/// the persisted floor, whichever is higher, read per admission the same way the control-fact
/// door reads it; a malformed deployment value revokes nothing and the signed chain still gates
/// every certificate.
pub(crate) fn grant_key_from_process(
    root: &VerifyingKey,
    certificate: Option<&SubkeyCertificate>,
    grant_epoch: u64,
    now_ms: u64,
) -> Result<VerifyingKey, GrantRefusal> {
    grant_verifying_key(
        root,
        certificate,
        grant_epoch,
        crate::node::process_min_epoch(),
        now_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::device_id;
    use super::*;

    #[test]
    fn a_long_lived_epoch_grant_is_refused_and_a_legacy_one_is_admitted() {
        let seven_days = 7 * 24 * 60 * 60 * 1_000;
        assert_eq!(
            admit_max_age_with(2, seven_days, true),
            Err(GrantRefusal::CredentialAge),
            "an epoch-bearing grant may not outlive the credential max"
        );
        assert_eq!(
            admit_max_age_with(0, seven_days, true),
            Ok(()),
            "a legacy epoch-0 grant carries no revocation claim to outlive"
        );
    }

    #[test]
    fn a_grant_at_the_max_age_boundary_is_admitted_and_one_past_it_is_refused() {
        let boundary = MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64;
        assert_eq!(admit_max_age_with(1, boundary, true), Ok(()));
        assert_eq!(
            admit_max_age_with(1, boundary + 1, true),
            Err(GrantRefusal::CredentialAge)
        );
    }

    #[test]
    fn the_age_refusal_is_typed_and_names_no_id() {
        let refusal = GrantRefusal::CredentialAge;
        assert_eq!(refusal.error_kind(), "credential_age");
        assert_eq!(refusal.detail(), "credential_age");
        let message = refusal.message();
        assert!(
            !message.contains(&device_id()),
            "no device id in the answer"
        );
    }

    #[test]
    fn the_flag_off_path_is_byte_identical() {
        assert!(!max_age_enabled_from(None));
        assert!(!max_age_enabled_from(Some("0")));
        assert!(!max_age_enabled_from(Some("on")));
        assert!(max_age_enabled_from(Some("1")));
        assert_eq!(
            admit_max_age_with(2, u64::MAX, false),
            Ok(()),
            "flag off: no age is refused, exactly as before"
        );
    }

    #[test]
    fn the_route_member_is_ignored_when_the_flag_is_off() {
        assert!(p5_mesh_from(Some("1")));
        assert!(!p5_mesh_from(Some("0")));
        assert!(!p5_mesh_from(Some("true")));
        assert!(!p5_mesh_from(None));
    }

    // -------------------------------------------------------------------------------------------
    // The grant door's document key (C5b M1 Step 2): no certificate is the pinned root exactly
    // as today; a certificate is believed only after its chain verifies against that pin, with
    // the grant's own epoch bound to the certificate's. A present-but-broken certificate is a
    // refusal, never a silent root fallback, and a legacy epoch-0 grant is root-only.
    // -------------------------------------------------------------------------------------------

    const GRANT_ROOT_SEED: [u8; 32] = [0x61; 32];
    const GRANT_SUBKEY_SEED: [u8; 32] = [0x62; 32];

    fn grant_root() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&GRANT_ROOT_SEED)
    }

    fn grant_subkey() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&GRANT_SUBKEY_SEED)
    }

    fn grant_certificate(
        issuer: &ed25519_dalek::SigningKey,
        epoch: u64,
        issued_at_ms: u64,
    ) -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(issuer, epoch, &grant_subkey().verifying_key(), issued_at_ms)
    }

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn no_certificate_returns_the_pinned_root() {
        assert_eq!(
            grant_verifying_key(&grant_root().verifying_key(), None, 2, 0, 2_000),
            Ok(grant_root().verifying_key()),
            "the absent-certificate path is today's root, byte-for-byte"
        );
        assert_eq!(
            grant_verifying_key(&grant_root().verifying_key(), None, 0, 0, 2_000),
            Ok(grant_root().verifying_key()),
            "a legacy epoch-0 grant is checked against the root"
        );
    }

    #[test]
    fn a_chained_certificate_returns_the_subkey_its_signature_verifies_under() {
        use ed25519_dalek::Signer as _;

        let grant = summrise_core::grant::Grant {
            device_id: device_id(),
            tools: vec!["files.write".to_owned()],
            expires_at_ms: 61_000,
            allow_destructive: true,
            nonce: "ab".repeat(16),
            grant_epoch: 2,
        };
        let signature = hex_of(
            &grant_subkey()
                .sign(summrise_core::grant::canonical_message(&grant).as_bytes())
                .to_bytes(),
        );
        let certificate = grant_certificate(&grant_root(), 2, 1_000);

        let derived = grant_verifying_key(
            &grant_root().verifying_key(),
            Some(&certificate),
            grant.grant_epoch,
            0,
            2_000,
        )
        .expect("the chain verifies");
        assert_eq!(derived, grant_subkey().verifying_key());
        summrise_core::grant::verify(&grant, &signature, &derived)
            .expect("the subkey-signed grant verifies under the chained key");
        assert_eq!(
            summrise_core::grant::verify(&grant, &signature, &grant_root().verifying_key()),
            Err(summrise_core::grant::SignatureError::BadSignature),
            "the root did not sign this grant"
        );
        // The signed facts are the mint's, unchanged by the signer: scope and consent ride
        // in the same canonical message the subkey signed.
        assert_eq!(grant.tools, vec!["files.write".to_owned()]);
        assert!(grant.allow_destructive);
    }

    #[test]
    fn a_present_but_broken_certificate_is_refused() {
        use summrise_protocol::MAX_SUBKEY_CERT_AGE_MS;

        let root = grant_root();
        let other_root = ed25519_dalek::SigningKey::from_bytes(&[0x63; 32]);
        let good = grant_certificate(&root, 2, 1_000);
        let cases = [
            (
                "bad root signature",
                grant_certificate(&other_root, 2, 1_000),
                2,
                0,
                2_000,
            ),
            ("revoked below the floor", good.clone(), 2, 3, 2_000),
            (
                "epoch mismatch",
                grant_certificate(&root, 3, 1_000),
                2,
                0,
                2_000,
            ),
            (
                "expired",
                grant_certificate(&root, 2, 0),
                2,
                0,
                MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
            (
                "a certificate on a legacy epoch-0 grant",
                good.clone(),
                0,
                0,
                2_000,
            ),
        ];
        for (label, certificate, grant_epoch, min_epoch, now_ms) in cases {
            assert_eq!(
                grant_verifying_key(
                    &root.verifying_key(),
                    Some(&certificate),
                    grant_epoch,
                    min_epoch,
                    now_ms,
                ),
                Err(GrantRefusal::BadSignature),
                "{label}: refused by the closed code, never the root"
            );
        }
    }

    #[test]
    fn principal_verification_is_on_unless_explicitly_disabled() {
        assert!(
            c1_verify_from(None),
            "unset is the default deployment: verify"
        );
        assert!(c1_verify_from(Some("1")));
        assert!(!c1_verify_from(Some("0")), "the explicit kill switch");
        assert!(c1_verify_from(Some("true")));
        assert!(c1_verify_from(Some("")));
    }

    #[test]
    fn the_grant_admission_reads_the_process_floor() {
        let _guard = crate::node::process_floor_for_test(9);
        let root = grant_root();
        let below = grant_certificate(&root, 8, 1_000);
        assert_eq!(
            grant_key_from_process(&root.verifying_key(), Some(&below), 8, 2_000),
            Err(GrantRefusal::BadSignature),
            "the real grant admission path refuses an epoch-8 certificate under the persisted floor"
        );
        let at = grant_certificate(&root, 9, 1_000);
        assert_eq!(
            grant_key_from_process(&root.verifying_key(), Some(&at), 9, 2_000),
            Ok(grant_subkey().verifying_key()),
            "a certificate at the floor is still admitted"
        );
    }
}
