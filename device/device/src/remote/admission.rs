//! The admission policy knobs: the documented feature gates, the maximum-age rule they enforce,
//! and the refusal code every door answers with.
//!
//! Each gate reads one environment variable and hands its value to a pure decision, so a test pins
//! the decision without mutating the process environment. Off is always today's byte-for-byte path.

use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};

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
}
