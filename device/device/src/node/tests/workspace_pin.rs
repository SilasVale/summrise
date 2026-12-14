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
