//! The workspace pin and its typed refusal.

use super::*;

#[test]
fn a_pin_refuses_a_foreign_workspace_without_disclosing_either_id() {
    let workspace = "ab".repeat(16);
    let pin = WorkspacePin::from_credential(&workspace, 3);
    assert_eq!(pin.workspace(), workspace);
    assert_eq!(pin.grant_epoch(), 3);

    let error = pin
        .admits(&"cd".repeat(16), 3)
        .expect_err("a second workspace cannot raise this pin");
    assert_eq!(error, PinMismatch::Workspace);
    let message = error.to_string();
    assert!(
        !message.contains(&workspace) && !message.contains("cd".repeat(16).as_str()),
        "a refusal names no workspace: {message}"
    );
    assert!(
        pin.admits(&workspace, 2).is_err(),
        "a lower epoch cannot lower the pin"
    );
    assert!(
        pin.admits(&workspace, 4).is_ok(),
        "a signed fact may raise the epoch"
    );
}

#[test]
fn a_different_workspace_is_refused_when_pinned() {
    let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert_eq!(
        raise(&mut pin, &"cd".repeat(16), 9, 1_000),
        Err(PinMismatch::Workspace)
    );
    assert_eq!(pin.as_ref().expect("pin unchanged").grant_epoch(), 3);
}

// ---- M5 P1: the persisted form and the monotonic learning merge ----

/// A pin built through the persisted form: these tests are about the transforms, not a credential.
fn pin_at(workspace: &str, grant_epoch: u64, confirmed_at_ms: Option<u64>) -> WorkspacePin {
    WorkspacePin::from_persisted(PersistedPin {
        workspace: workspace.to_owned(),
        grant_epoch,
        confirmed_at_ms,
        updated_at_ms: 0,
    })
}

#[test]
fn a_persisted_pin_round_trips_through_the_pure_transform() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 5, None);
    assert!(pin.merge_learned(&pin_at(&workspace, 5, Some(2_000))));
    let persisted = pin.to_persisted(3_000);
    assert_eq!(persisted.workspace, workspace);
    assert_eq!(persisted.grant_epoch, 5);
    assert_eq!(persisted.confirmed_at_ms, Some(2_000));
    assert_eq!(persisted.updated_at_ms, 3_000);
    let back = WorkspacePin::from_persisted(persisted);
    assert_eq!(back.workspace(), pin.workspace());
    assert_eq!(back.grant_epoch(), pin.grant_epoch());
    assert_eq!(back.confirmed_at_ms(), pin.confirmed_at_ms());
}

#[test]
fn a_higher_learned_epoch_raises_and_adopts_its_confirmation() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 5, None);
    assert!(pin.merge_learned(&pin_at(&workspace, 7, Some(1_500))));
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_500));
}

#[test]
fn an_equal_epoch_keeps_the_later_confirmation() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 5, Some(1_000));
    assert!(pin.merge_learned(&pin_at(&workspace, 5, Some(2_000))));
    assert_eq!(pin.grant_epoch(), 5);
    assert_eq!(pin.confirmed_at_ms(), Some(2_000));
    assert!(
        !pin.merge_learned(&pin_at(&workspace, 5, Some(1_500))),
        "an older confirmation never lowers it"
    );
    assert!(
        !pin.merge_learned(&pin_at(&workspace, 5, None)),
        "an unconfirmed equal epoch keeps the confirmation"
    );
    assert_eq!(pin.confirmed_at_ms(), Some(2_000));
}

#[test]
fn a_higher_credential_epoch_clears_an_older_confirmation() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 7, Some(1_000));
    assert!(pin.merge_learned(&pin_at(&workspace, 8, None)));
    assert_eq!(pin.grant_epoch(), 8);
    assert_eq!(
        pin.confirmed_at_ms(),
        None,
        "a higher unconfirmed epoch is not confirmed by the older one"
    );
}

#[test]
fn a_lower_learned_epoch_never_lowers_the_pin() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 7, Some(1_000));
    assert!(!pin.merge_learned(&pin_at(&workspace, 5, Some(2_000))));
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_000));
}

#[test]
fn a_foreign_workspace_is_never_adopted() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 7, Some(1_000));
    assert!(!pin.merge_learned(&pin_at(&"cd".repeat(16), 9, Some(2_000))));
    assert_eq!(pin.workspace(), workspace.as_str());
    assert_eq!(pin.grant_epoch(), 7);
    assert_eq!(pin.confirmed_at_ms(), Some(1_000));
}

#[test]
fn a_reconnect_merge_is_idempotent() {
    let workspace = "ab".repeat(16);
    let mut pin = pin_at(&workspace, 5, Some(1_000));
    let credential = pin_at(&workspace, 6, None);
    assert!(pin.merge_learned(&credential));
    assert!(
        !pin.merge_learned(&credential),
        "the same credential merged twice changes nothing"
    );
    assert_eq!(pin.grant_epoch(), 6);
    assert_eq!(pin.confirmed_at_ms(), None);
}
