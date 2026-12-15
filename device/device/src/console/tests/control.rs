//! Console tests: control facts: signed state, revocations and the pin they move.

use super::*;

#[test]
fn a_signed_control_state_raises_the_pin() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 0));
    assert!(handle_test_control(
        &control_frame(3, &signer),
        Some(&signer.verifying_key())
    ));
    let pin = node::current_pin().expect("pinned");
    assert_eq!(pin.grant_epoch(), 3);
    assert!(
        pin.is_confirmed(),
        "the signed fact confirms what it raises"
    );
}

#[test]
fn a_replayed_lower_epoch_never_lowers_the_pin() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert!(handle_test_control(
        &control_frame(2, &signer),
        Some(&signer.verifying_key())
    ));
    let pin = node::current_pin().expect("pinned");
    assert_eq!(pin.grant_epoch(), 3);
    assert_eq!(pin.confirmed_at_ms(), None, "a replay confirms nothing");
}

#[test]
fn a_control_frame_confirms_the_pin_and_the_credential_is_admitted() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert_eq!(
        node::admit_epoch(3, node::current_pin().as_ref(), true),
        Err(node::EpochRefusal::Unconfirmed),
        "the enrollment pin is a floor: an equal epoch is refused"
    );
    assert!(handle_test_control(
        &control_frame(3, &signer),
        Some(&signer.verifying_key())
    ));
    assert_eq!(
        node::admit_epoch(3, node::current_pin().as_ref(), true),
        Ok(()),
        "the control fact confirmed the pin"
    );
}

#[test]
fn a_restart_forgets_the_confirmation_and_requires_a_new_fact() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert!(handle_test_control(
        &control_frame(3, &signer),
        Some(&signer.verifying_key())
    ));
    assert!(node::current_pin().expect("confirmed").is_confirmed());

    // A restart re-seeds the in-memory pin from the enrollment credential, which is a floor.
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    let pin = node::current_pin().expect("re-seeded");
    assert!(!pin.is_confirmed(), "a restart forgets the confirmation");
    assert_eq!(
        node::admit_epoch(3, Some(&pin), true),
        Err(node::EpochRefusal::Unconfirmed)
    );
    assert!(handle_test_control(
        &control_frame(3, &signer),
        Some(&signer.verifying_key())
    ));
    assert!(node::current_pin().expect("re-confirmed").is_confirmed());
}

#[test]
fn a_bad_signature_control_frame_changes_nothing() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    let other = SigningKey::from_bytes(&[0x77; 32]);
    let before = node::current_pin();
    assert!(handle_test_control(
        &control_frame(99, &other),
        Some(&signer.verifying_key())
    ));
    assert_eq!(node::current_pin(), before);
}

fn subkey_signer() -> SigningKey {
    SigningKey::from_bytes(&[0x52; 32])
}

/// A control frame at `epoch` signed by the epoch subkey, carrying the certificate `cert_root`
/// issued for `cert_epoch` at the real clock (the door checks expiry against it).
fn subkey_control_frame(epoch: u64, cert_root: &SigningKey, cert_epoch: u64) -> RemoteFrame {
    let subkey = subkey_signer();
    let mut frame = control_frame(epoch, &subkey);
    frame.subkey = Some(summrise_protocol::sign_subkey(
        cert_root,
        cert_epoch,
        &subkey.verifying_key(),
        crate::http::now_ms().max(0) as u64,
    ));
    frame
}

#[test]
fn a_subkey_signed_control_fact_raises_and_confirms_the_pin() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 0));
    assert!(handle_test_control(
        &subkey_control_frame(3, &signer, 3),
        Some(&signer.verifying_key())
    ));
    let pin = node::current_pin().expect("pinned");
    assert_eq!(pin.grant_epoch(), 3);
    assert!(
        pin.is_confirmed(),
        "a chained subkey fact confirms what it raises, exactly as a root fact does"
    );
}

#[test]
fn a_broken_subkey_certificate_control_fact_changes_nothing() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    let other_root = SigningKey::from_bytes(&[0x53; 32]);
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    let before = node::current_pin();
    // A subkey-signed fact whose certificate another root signed: refused whole.
    assert!(handle_test_control(
        &subkey_control_frame(9, &other_root, 9),
        Some(&signer.verifying_key())
    ));
    assert_eq!(node::current_pin(), before);
    // A root-signed fact carrying a broken certificate: refused too, never a root fallback.
    let mut frame = control_frame(9, &signer);
    frame.subkey = Some(summrise_protocol::sign_subkey(
        &other_root,
        9,
        &subkey_signer().verifying_key(),
        crate::http::now_ms().max(0) as u64,
    ));
    assert!(handle_test_control(&frame, Some(&signer.verifying_key())));
    assert_eq!(node::current_pin(), before);
}

#[test]
fn a_control_fact_under_the_subkey_floor_changes_nothing() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    let before = node::current_pin();
    assert!(handle_control(
        &subkey_control_frame(3, &signer, 3),
        Some(&signer.verifying_key()),
        4,
        &no_revocations()
    ));
    assert_eq!(
        node::current_pin(),
        before,
        "a certificate below the floor is revoked, even at the pinned epoch"
    );
}

#[test]
fn a_lower_epoch_subkey_signed_fact_never_lowers_a_raised_pin() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the control pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"ab".repeat(16), 3));
    assert!(handle_test_control(
        &subkey_control_frame(6, &signer, 6),
        Some(&signer.verifying_key())
    ));
    assert_eq!(node::current_pin().expect("pinned").grant_epoch(), 6);
    assert!(handle_test_control(
        &subkey_control_frame(4, &signer, 4),
        Some(&signer.verifying_key())
    ));
    let pin = node::current_pin().expect("pinned");
    assert_eq!(
        pin.grant_epoch(),
        6,
        "a chained lower-epoch replay still cannot lower the floor"
    );
}

#[test]
fn a_control_frame_is_not_a_call() {
    let frame = control_frame(3, &signing());
    assert!(frame.mcp.is_none());
    // `handle_control` takes no server, audit or journal: it cannot write a row.
    assert!(handle_test_control(&frame, None));
}

// ---- C1-5: epoch and revocation ----

/// The control fact is applied before the next call is admitted, so a call that follows it
/// is decided against the raised epoch.
#[test]
fn a_control_state_frame_raises_before_the_next_call() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the epoch test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));

    assert!(handle_test_control(
        &control_frame_for(&"07".repeat(16), 6, &signer),
        Some(&signer.verifying_key())
    ));
    assert_eq!(node::current_pin().expect("pinned").grant_epoch(), 6);

    let target = format!("mcp:{}", "ab".repeat(32));
    let pin = node::current_pin().expect("pinned");
    let replay = crate::principal::ReplayLog::new();
    let door = crate::remote::tests::principal_door(&target, &pin, &replay);
    let frame = principal_call_frame(crate::remote::tests::signed_principal_with_epoch(
        &target,
        summrise_protocol::Role::Operator,
        None,
        EPOCH_NOW,
        5,
        EPOCH_NOW + 60_000,
    ));
    assert_eq!(
        crate::remote::admit_with_principal(
            &frame,
            &"ab".repeat(32),
            Some(&signer.verifying_key()),
            EPOCH_NOW as i64,
            crate::remote::Transport::Console,
            &crate::remote::NonceLog::new(),
            Some(&door),
        ),
        Err(crate::remote::GrantRefusal::PrincipalDenied("stale_epoch")),
        "the call after the control fact sees epoch 6, not 5"
    );
}

/// A frame that mixes control with a call is malformed and has no effect at all.
#[test]
fn a_control_frame_mixed_with_a_principal_is_not_applied() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the epoch test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 1));
    let target = format!("mcp:{}", "ab".repeat(32));
    let mut frame = control_frame_for(&"07".repeat(16), 9, &signer);
    frame.principal = Some(crate::remote::tests::signed_principal(
        &target,
        summrise_protocol::Role::Operator,
        None,
    ));

    assert!(
        handle_test_control(&frame, Some(&signer.verifying_key())),
        "a mixed frame is dropped, never treated as a call"
    );
    assert_eq!(
        node::current_pin().expect("pinned").grant_epoch(),
        1,
        "a malformed mixed frame does not move the pin"
    );
}

// ---- C2-5: peer revocation, the console's signed snapshot ----

#[test]
fn a_revocation_frame_pins_and_is_not_a_call() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-pin");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
    let frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
    assert!(frame.mcp.is_none(), "a control frame carries no call");
    assert!(handle_control(
        &frame,
        Some(&signer.verifying_key()),
        0,
        &pin
    ));
    assert_eq!(pin.epoch(), Some(2));
    assert!(pin.is_revoked(&"11".repeat(32)));
}

#[test]
fn a_frame_with_two_control_members_is_dropped() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-two-control");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
    let mut frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
    frame.control = control_frame_for(&"07".repeat(16), 9, &signer).control;
    assert!(handle_control(
        &frame,
        Some(&signer.verifying_key()),
        0,
        &pin
    ));
    assert_eq!(pin.epoch(), None, "a two-control frame pins nothing");
    assert_eq!(
        node::current_pin().expect("pinned").grant_epoch(),
        5,
        "and raises no epoch"
    );
}

#[test]
fn a_revocation_from_another_workspace_is_not_applied() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-foreign");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
    let frame = revocation_frame(&"08".repeat(16), 2, &[&"11".repeat(32)], &signer);
    assert!(handle_control(
        &frame,
        Some(&signer.verifying_key()),
        0,
        &pin
    ));
    assert_eq!(pin.epoch(), None, "a stranger's snapshot pins nothing");
}

#[test]
fn a_lower_revocation_epoch_never_lowers_the_pin() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
    let signer = signing();
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-lower");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
    let high = revocation_frame(&"07".repeat(16), 5, &[&"11".repeat(32)], &signer);
    handle_control(&high, Some(&signer.verifying_key()), 0, &pin);
    let low = revocation_frame(&"07".repeat(16), 4, &[&"22".repeat(32)], &signer);
    handle_control(&low, Some(&signer.verifying_key()), 0, &pin);
    assert_eq!(pin.epoch(), Some(5));
    assert!(pin.is_revoked(&"11".repeat(32)));
    assert!(
        !pin.is_revoked(&"22".repeat(32)),
        "a lower epoch adds nothing"
    );
}

#[test]
fn a_subkey_signed_revocation_frame_chains_to_the_pinned_root() {
    let _guard = EPOCH_TEST_LOCK.lock().expect("the pin test");
    let root = signing();
    let subkey = ed25519_dalek::SigningKey::from_bytes(&[0x52; 32]);
    // handle_control verifies against the wall clock, so the certificate is issued now.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock")
        .as_millis() as u64;
    let certificate = summrise_protocol::sign_subkey(&root, 7, &subkey.verifying_key(), now_ms);
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-subkey-frame");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));

    let mut frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &subkey);
    frame.subkey = Some(certificate);
    assert!(handle_control(&frame, Some(&root.verifying_key()), 0, &pin));
    assert_eq!(
        pin.epoch(),
        Some(2),
        "a chained snapshot applies over the frame"
    );
    assert!(pin.is_revoked(&"11".repeat(32)));

    // The same snapshot under a certificate from another root applies nothing.
    let dir2 = TempDir::new("revocations-subkey-foreign-frame");
    let pin2 = crate::revocations::RevocationPin::new(&dir2.join("data"));
    let other_root = ed25519_dalek::SigningKey::from_bytes(&[0x53; 32]);
    let mut foreign = revocation_frame(&"07".repeat(16), 3, &[&"22".repeat(32)], &subkey);
    foreign.subkey = Some(summrise_protocol::sign_subkey(
        &other_root,
        7,
        &subkey.verifying_key(),
        now_ms,
    ));
    assert!(handle_control(
        &foreign,
        Some(&root.verifying_key()),
        0,
        &pin2
    ));
    assert_eq!(
        pin2.epoch(),
        None,
        "present-but-broken is refused, never the root path"
    );
}

#[test]
fn the_revocation_frame_floor_reads_the_process_floor() {
    // The revocation branch ignores the passed control-fact floor and reads the process floor;
    // hold it at 9 for one test's window, the way a restart with a learned floor does.
    let _floor = crate::node::process_floor_for_test(9);
    let root = signing();
    let subkey = ed25519_dalek::SigningKey::from_bytes(&[0x52; 32]);
    // handle_control verifies against the wall clock, so the certificates are issued now.
    let now_ms = crate::http::now_ms().max(0) as u64;
    node::seed_pin(WorkspacePin::from_credential(&"07".repeat(16), 5));
    let dir = TempDir::new("revocations-subkey-floor");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));

    let mut stale = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &subkey);
    stale.subkey = Some(summrise_protocol::sign_subkey(
        &root,
        8,
        &subkey.verifying_key(),
        now_ms,
    ));
    assert!(handle_control(&stale, Some(&root.verifying_key()), 0, &pin));
    assert_eq!(
        pin.epoch(),
        None,
        "an epoch-8 certificate is revoked by the process floor of 9"
    );

    let mut current = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &subkey);
    current.subkey = Some(summrise_protocol::sign_subkey(
        &root,
        9,
        &subkey.verifying_key(),
        now_ms,
    ));
    assert!(handle_control(
        &current,
        Some(&root.verifying_key()),
        0,
        &pin
    ));
    assert_eq!(
        pin.epoch(),
        Some(2),
        "the certificate at the process floor applies"
    );
    assert!(pin.is_revoked(&"11".repeat(32)));
}

#[test]
fn drop_frame_without_key_does_not_clear_unreadable() {
    let dir = TempDir::new("drop-frame-unreadable");
    std::fs::create_dir_all(dir.join("data")).expect("the data directory");
    std::fs::write(
        dir.join("data").join(crate::revocations::REVOCATIONS_FILE),
        b"{ this is not json",
    )
    .expect("the present but unverifiable file");
    let pin = crate::revocations::RevocationPin::new(&dir.join("data"));
    pin.mark_unreadable_if_file_present();
    assert!(
        pin.is_revoked(&"11".repeat(32)),
        "setup: a present but unverifiable pin is unreadable"
    );
    let signer = signing();
    let frame = revocation_frame(&"07".repeat(16), 2, &[&"11".repeat(32)], &signer);
    assert!(
        handle_control(&frame, None, 0, &pin),
        "a revocation frame with no key is dropped as a control frame, not a call"
    );
    assert!(
        pin.is_revoked(&"11".repeat(32)),
        "dropping the frame does not clear unreadable"
    );
    assert_eq!(pin.epoch(), None, "and installs nothing");
}

/// The status report is the acknowledgement's carrier: it advertises control state and names
/// the pin this device applied. No pin is no member, never epoch zero.
#[test]
fn the_status_frame_reports_the_applied_epoch() {
    let text = json!({ "host": { "machine": "workshop" } }).to_string();

    let pinned: Value = serde_json::from_str(&status_frame(&text, Some(7), Some(2))).expect("json");
    assert_eq!(pinned["epoch"], json!(7));
    assert_eq!(pinned["revocation_epoch"], json!(2));
    assert_eq!(
        pinned["features"],
        json!({ "control_state": 1, "revocations": 1 })
    );
    assert_eq!(pinned["host"]["machine"], json!("workshop"));

    let unpinned: Value = serde_json::from_str(&status_frame(&text, None, None)).expect("json");
    assert!(unpinned.get("epoch").is_none(), "no pin is not epoch zero");
    assert!(
        unpinned.get("revocation_epoch").is_none(),
        "no revocation pin is not epoch zero"
    );
    assert_eq!(
        unpinned["features"],
        json!({ "control_state": 1, "revocations": 1 })
    );
}
