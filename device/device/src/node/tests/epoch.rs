//! The credential epoch pin: admission, raises, confirmations and refusals.

use super::*;

use std::fs;

use summrise_mesh::Identity;

use crate::node::pin_file::{load as load_pin_file, store as store_pin_file, WORKSPACE_PIN_FILE};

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

// ---- M5 P4: the boot loads or seeds the pin file, and a reconnect merges monotonically ----

fn workspace_a() -> String {
    "ab".repeat(16)
}

fn workspace_b() -> String {
    "cd".repeat(16)
}

fn stored_pin(
    workspace: &str,
    grant_epoch: u64,
    confirmed_at_ms: Option<u64>,
    updated_at_ms: u64,
) -> PersistedPin {
    PersistedPin {
        workspace: workspace.to_owned(),
        grant_epoch,
        confirmed_at_ms,
        updated_at_ms,
    }
}

fn credential_pin(workspace: &str, grant_epoch: u64) -> WorkspacePin {
    WorkspacePin::from_credential(workspace, grant_epoch)
}

#[test]
fn a_restart_restores_the_learned_floor_and_confirmation_from_the_pin_file() {
    let (_dir, data) = data_dir("boot-restore");
    let identity = Identity::generate();
    let workspace = workspace_a();
    store_pin_file(
        &data,
        &identity,
        &stored_pin(&workspace, 7, Some(1_500), 2_000),
    )
    .expect("the pin file is written");

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect("the boot reads the pin file");

    assert_eq!(seeded.floor, 7);
    let pin = seeded.pin.expect("the merged pin is present");
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_500));
    assert_eq!(
        load_pin_file(&data, &identity.verifying_key()),
        Ok(Some(stored_pin(&workspace, 7, Some(1_500), 2_000))),
        "a file that already matches the merged pin is not rewritten"
    );
}

#[test]
fn a_restart_never_lowers_a_pin_that_was_raised_in_memory() {
    let (_dir, data) = data_dir("boot-never-lowers");
    let identity = Identity::generate();
    let workspace = workspace_a();
    store_pin_file(&data, &identity, &stored_pin(&workspace, 7, None, 1_000))
        .expect("the pin file is written");

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect("the boot reads the pin file");

    assert_eq!(seeded.floor, 7);
    let pin = seeded.pin.expect("the pin is kept");
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), None);
}

#[test]
fn a_credential_without_a_pin_file_sets_the_floor_from_the_credential() {
    let (_dir, data) = data_dir("boot-no-file");
    let identity = Identity::generate();
    let workspace = workspace_a();

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect("a missing pin file is not an error");

    assert_eq!(seeded.floor, 5);
    let pin = seeded.pin.expect("the credential seeds the pin");
    assert_eq!(pin.grant_epoch(), 5);
    assert_eq!(pin.confirmed_at_ms(), None);
    assert_eq!(
        load_pin_file(&data, &identity.verifying_key()),
        Ok(None),
        "the boot does not write a first pin file"
    );
}

#[test]
fn a_pin_file_for_another_workspace_is_ignored_whole_at_boot() {
    let (_dir, data) = data_dir("boot-foreign-workspace");
    let identity = Identity::generate();
    let old_workspace = workspace_b();
    let new_workspace = workspace_a();
    store_pin_file(
        &data,
        &identity,
        &stored_pin(&old_workspace, 9, Some(1_500), 2_000),
    )
    .expect("the old pin file is written");

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&new_workspace, 3)),
        5_000,
    )
    .expect("the boot reads the pin file");

    assert_eq!(
        seeded.floor, 3,
        "the old workspace's floor is not inherited"
    );
    let pin = seeded.pin.expect("the credential seeds the pin");
    assert_eq!(pin.workspace(), new_workspace.as_str());
    assert_eq!(pin.grant_epoch(), 3);
    assert_eq!(
        load_pin_file(&data, &identity.verifying_key()),
        Ok(Some(stored_pin(&new_workspace, 3, None, 5_000))),
        "the old file is overwritten by the new pin, so a rebind does not brick"
    );
}

#[test]
fn a_pin_file_with_no_credential_adopts_only_the_floor() {
    let (_dir, data) = data_dir("boot-floor-only");
    let identity = Identity::generate();
    let workspace = workspace_b();
    store_pin_file(
        &data,
        &identity,
        &stored_pin(&workspace, 9, Some(1_500), 2_000),
    )
    .expect("the old pin file is written");

    let seeded = load_or_seed(&data, &identity, None, 5_000).expect("the boot reads the pin file");

    assert_eq!(seeded.floor, 9, "the verified file floor is adopted");
    assert_eq!(seeded.pin, None, "the file's pin body is not adopted");
    assert_eq!(
        load_pin_file(&data, &identity.verifying_key()),
        Ok(Some(stored_pin(&workspace, 9, Some(1_500), 2_000))),
        "a floor-only boot leaves the file untouched"
    );
}

#[test]
fn the_boot_rewrites_the_file_when_the_credential_is_higher() {
    let (_dir, data) = data_dir("boot-higher-credential");
    let identity = Identity::generate();
    let workspace = workspace_a();
    store_pin_file(&data, &identity, &stored_pin(&workspace, 5, None, 1_000))
        .expect("the pin file is written");

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 6)),
        9_000,
    )
    .expect("the boot reads the pin file");

    assert_eq!(seeded.floor, 6);
    let pin = seeded.pin.expect("the credential raises the pin");
    assert_eq!(pin.grant_epoch(), 6);
    assert_eq!(pin.confirmed_at_ms(), None);
    assert_eq!(
        load_pin_file(&data, &identity.verifying_key()),
        Ok(Some(stored_pin(&workspace, 6, None, 9_000))),
        "the file is rewritten to the higher credential pin"
    );
}

#[test]
fn the_boot_leaves_the_file_untouched_when_the_final_pin_matches_it() {
    let (_dir, data) = data_dir("boot-matching-file");
    let identity = Identity::generate();
    let workspace = workspace_a();
    store_pin_file(
        &data,
        &identity,
        &stored_pin(&workspace, 7, Some(1_500), 1_000),
    )
    .expect("the pin file is written");
    let path = data.join(WORKSPACE_PIN_FILE);
    let before = fs::read(&path).expect("the pin file is readable");
    let before_modified = fs::metadata(&path)
        .expect("the pin file metadata is readable")
        .modified()
        .expect("the pin file has a modification time");

    let seeded = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect("the boot reads the pin file");

    assert_eq!(seeded.floor, 7);
    let pin = seeded.pin.expect("the pin is kept");
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_500));
    assert_eq!(
        fs::read(&path).expect("the pin file is readable"),
        before,
        "a matching file is not rewritten: the bytes (including updated_at_ms) are unchanged"
    );
    assert_eq!(
        fs::metadata(&path)
            .expect("the pin file metadata is readable")
            .modified()
            .expect("the pin file has a modification time"),
        before_modified,
        "a matching file is not rewritten: its mtime is unchanged"
    );
}

#[test]
fn a_corrupt_pin_file_follows_the_operator_decision() {
    // O4 default per rev 2: a pin file that cannot be read or verified refuses startup.
    // Pending Operator confirmation; the recovery path is in PinFileError's message (D12).
    let (_dir, data) = data_dir("boot-corrupt");
    let identity = Identity::generate();
    let workspace = workspace_a();
    fs::write(data.join(WORKSPACE_PIN_FILE), b"{not json").expect("the corrupt file is written");

    let error = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect_err("a corrupt pin file refuses the boot");
    assert_eq!(error, PinFileError::Malformed);
    assert_eq!(error.code(), "pin_malformed");

    let writer = Identity::generate();
    store_pin_file(&data, &writer, &stored_pin(&workspace, 7, None, 1_000))
        .expect("a well-formed pin file is written");
    let error = load_or_seed(
        &data,
        &identity,
        Some(&credential_pin(&workspace, 5)),
        9_000,
    )
    .expect_err("a pin file signed by another identity refuses the boot");
    assert_eq!(error, PinFileError::BadSignature);
    assert_eq!(error.code(), "pin_bad_signature");
}

#[test]
fn a_reconnect_merge_never_loses_a_confirmed_pin() {
    let _lock = EPOCH_TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let workspace = workspace_a();
    seed_pin(WorkspacePin::from_persisted(stored_pin(
        &workspace,
        7,
        Some(1_500),
        0,
    )));

    assert!(
        !merge_pin(credential_pin(&workspace, 5)),
        "a lower credential changes nothing"
    );
    let pin = current_pin().expect("the pin is kept");
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_500));
}

#[test]
fn a_reconnect_merge_persists_a_higher_credential() {
    let _lock = EPOCH_TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let (_dir, data) = data_dir("merge-persists");
    let identity = Identity::generate();
    let workspace = workspace_a();
    let store = PinStore::new(&data, identity.clone());
    let mut pin = Some(credential_pin(&workspace, 5));
    let before = persisted_floor();

    let moved = merge_pin_with(&mut pin, &store, credential_pin(&workspace, 7), 5_000)
        .expect("the higher credential is persisted");

    assert!(moved);
    assert_eq!(
        pin.as_ref().expect("pin kept").grant_epoch(),
        7,
        "the in-memory pin moved"
    );
    assert_eq!(
        persisted_floor(),
        before,
        "the explicit surface never moves the process floor"
    );
    let file = load_pin_file(&data, &identity.verifying_key())
        .expect("readable")
        .expect("the merge wrote the pin file");
    assert_eq!(file.grant_epoch, 7);
    assert_eq!(file.confirmed_at_ms, None);
    assert_eq!(file.updated_at_ms, 5_000);
}
