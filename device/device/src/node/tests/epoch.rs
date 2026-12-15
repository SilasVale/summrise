//! The credential epoch pin: admission, raises, confirmations and refusals.

use super::*;

#[test]
fn a_signed_control_state_raises_the_credential_pin() {
    let mut pin = None;
    assert_eq!(raise(&mut pin, &"ab".repeat(16), 3, 1_000), Ok(true));
    let pin = pin.expect("pinned");
    assert_eq!(pin.grant_epoch(), 3);
    assert_eq!(pin.confirmed_at_ms(), Some(1_000));
}

#[test]
fn a_replayed_lower_epoch_never_lowers_the_pin() {
    let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert_eq!(raise(&mut pin, &"ab".repeat(16), 2, 1_000), Ok(false));
    assert_eq!(raise(&mut pin, &"ab".repeat(16), 3, 1_000), Ok(false));
    assert_eq!(pin.as_ref().expect("pin kept").grant_epoch(), 3);
    assert_eq!(raise(&mut pin, &"ab".repeat(16), 4, 1_000), Ok(true));
    assert_eq!(pin.as_ref().expect("pin raised").grant_epoch(), 4);
}

#[test]
fn a_legacy_epoch_is_admitted_with_no_pin() {
    assert_eq!(admit_epoch(0, None, true), Ok(()));
    assert_eq!(admit_epoch(7, None, true), Ok(()));
}

#[test]
fn a_grant_below_the_pin_is_stale_and_one_at_or_above_it_is_admitted() {
    let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    confirm(&mut pin, &"ab".repeat(16), 3, 1_000).expect("the console confirms");
    let pin = pin.expect("pinned");
    assert_eq!(
        admit_epoch(0, Some(&pin), true),
        Ok(()),
        "legacy is dual-read"
    );
    assert_eq!(admit_epoch(2, Some(&pin), true), Err(EpochRefusal::Stale));
    assert_eq!(admit_epoch(3, Some(&pin), true), Ok(()));
    assert_eq!(
        admit_epoch(9, Some(&pin), true),
        Ok(()),
        "a signed fact may raise"
    );
}

// ---- C4-5: an enrollment pin is a floor, not a confirmation (RED first) ----

#[test]
fn a_pin_from_the_enrollment_credential_is_a_floor_not_a_confirmation() {
    let workspace = "ab".repeat(16);
    let pin = WorkspacePin::from_credential(&workspace, 3);
    assert_eq!(pin.grant_epoch(), 3);
    assert_eq!(pin.confirmed_at_ms(), None);
    assert!(!pin.is_confirmed(), "a floor is not a confirmation");
    assert_eq!(
        admit_epoch(3, Some(&pin), true),
        Err(EpochRefusal::Unconfirmed),
        "an equal epoch proves nothing until a signed fact confirms the pin"
    );
    assert_eq!(
        admit_epoch(4, Some(&pin), true),
        Ok(()),
        "a higher signed epoch is self-evidencing"
    );
}

#[test]
fn a_higher_signed_epoch_raises_and_confirms() {
    let workspace = "ab".repeat(16);
    let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
    assert_eq!(raise(&mut pin, &workspace, 5, 1_000), Ok(true));
    let pin = pin.expect("pinned");
    assert_eq!(pin.grant_epoch(), 5);
    assert_eq!(pin.confirmed_at_ms(), Some(1_000));
    assert!(pin.is_confirmed());
    assert_eq!(admit_epoch(5, Some(&pin), true), Ok(()));
}

#[test]
fn an_equal_epoch_credential_is_refused_before_confirmation() {
    let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
    assert_eq!(
        admit_epoch(3, Some(&pin), true),
        Err(EpochRefusal::Unconfirmed)
    );
    assert_eq!(
        admit_epoch(3, Some(&pin), false),
        Ok(()),
        "the flag off path is today's admission"
    );
}

#[test]
fn a_legacy_epoch_zero_credential_is_admitted_unconfirmed() {
    let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
    assert!(!pin.is_confirmed());
    assert_eq!(admit_epoch(0, Some(&pin), true), Ok(()), "dual-read");
    assert_eq!(admit_epoch(0, None, true), Ok(()));
}

#[test]
fn a_replayed_lower_epoch_never_lowers_the_pin_or_confirms() {
    let workspace = "ab".repeat(16);
    let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
    assert_eq!(raise(&mut pin, &workspace, 2, 1_000), Ok(false));
    assert_eq!(
        raise(&mut pin, &workspace, 3, 1_000),
        Ok(false),
        "an equal fact is a replay"
    );
    let pin = pin.expect("kept");
    assert_eq!(pin.grant_epoch(), 3);
    assert_eq!(pin.confirmed_at_ms(), None, "a replay confirms nothing");
}

#[test]
fn a_control_fact_confirms_an_equal_epoch_pin() {
    let workspace = "ab".repeat(16);
    let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
    assert_eq!(confirm(&mut pin, &workspace, 3, 2_000), Ok(true));
    let pin = pin.expect("confirmed");
    assert_eq!(pin.grant_epoch(), 3, "an equal fact raises nothing");
    assert_eq!(pin.confirmed_at_ms(), Some(2_000));
    assert_eq!(admit_epoch(3, Some(&pin), true), Ok(()));
    // A replay of the same fact does not extend the confirmation.
    let mut replay = Some(pin);
    assert_eq!(confirm(&mut replay, &workspace, 3, 9_000), Ok(false));
    assert_eq!(
        replay.expect("kept").confirmed_at_ms(),
        Some(2_000),
        "the first confirmation stands"
    );
}

#[test]
fn a_stale_control_fact_never_lowers_a_pin() {
    let workspace = "ab".repeat(16);
    let mut pin = Some(WorkspacePin::from_credential(&workspace, 5));
    assert_eq!(confirm(&mut pin, &workspace, 4, 2_000), Ok(false));
    let pin = pin.expect("kept");
    assert_eq!(pin.grant_epoch(), 5);
    assert_eq!(pin.confirmed_at_ms(), None, "a stale fact confirms nothing");
}

#[test]
fn the_unconfirmed_refusal_is_typed_and_names_no_id_or_epoch() {
    let workspace = "ab".repeat(16);
    let refusal = EpochRefusal::Unconfirmed;
    assert_eq!(refusal.code(), "epoch_unconfirmed");
    assert_eq!(EpochRefusal::Stale.code(), "stale_epoch");
    let message = refusal.to_string();
    assert!(!message.contains(&workspace), "no workspace id: {message}");
    assert!(!message.contains('3'), "no epoch number: {message}");
}

#[test]
fn an_offline_device_that_never_confirms_refuses_equal_epoch_and_the_rest_is_bounded_by_max_age() {
    use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};

    // A device that was offline during a bump holds the enrollment floor. It refuses an
    // equal-epoch credential (it cannot prove the pin is current) but admits a higher signed
    // one, so the availability cost is exactly the equal-epoch case.
    let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
    assert_eq!(
        admit_epoch(3, Some(&pin), true),
        Err(EpochRefusal::Unconfirmed)
    );
    assert_eq!(admit_epoch(4, Some(&pin), true), Ok(()));

    // The residual for a device that never confirms: a credential minted before the bump can
    // still run until the one maximum credential age (plus the expiry skew) has passed. The
    // bound is measured here, not hidden: at the bound it is admitted, one millisecond past it
    // the door refuses it as credential_age.
    let residual = MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64;
    assert_eq!(crate::remote::admit_max_age_with(4, residual, true), Ok(()));
    assert_eq!(
        crate::remote::admit_max_age_with(4, residual + 1, true),
        Err(crate::remote::GrantRefusal::CredentialAge)
    );
}

// ---- M5 P3: the process floor is the deployment flag and the persisted floor, whichever is higher ----

#[test]
fn the_process_floor_is_the_deployment_flag_with_no_persisted_epoch() {
    assert_eq!(process_floor_from(Some("7"), 0), 7);
    assert_eq!(process_floor_from(None, 0), 0);
}

#[test]
fn the_process_floor_is_the_higher_persisted_epoch() {
    assert_eq!(process_floor_from(Some("7"), 9), 9);
    assert_eq!(process_floor_from(None, 9), 9);
    assert_eq!(process_floor_from(Some("9"), 7), 9);
}

#[test]
fn a_malformed_deployment_flag_revokes_nothing_and_keeps_the_persisted_floor() {
    assert_eq!(process_floor_from(Some("seven"), 9), 9);
    assert_eq!(process_floor_from(Some(""), 9), 9);
    assert_eq!(process_floor_from(Some("-1"), 9), 9);
}
