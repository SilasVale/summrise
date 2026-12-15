//! The workspace pin file: verification, the atomic write and the missing/corrupt boundary.

use super::*;

use std::fs;

use summrise_mesh::Identity;

use crate::node::pin_file::{load, store, PIN_VERSION, WORKSPACE_PIN_FILE};

fn sample(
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

fn pin_path(data: &std::path::Path) -> std::path::PathBuf {
    data.join(WORKSPACE_PIN_FILE)
}

fn edit_pin_file(data: &std::path::Path, mutate: impl FnOnce(&mut serde_json::Value)) {
    let path = pin_path(data);
    let text = fs::read_to_string(&path).expect("the pin file is readable");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("the pin file is JSON");
    mutate(&mut value);
    fs::write(
        &path,
        serde_json::to_vec(&value).expect("the pin file is encodable"),
    )
    .expect("the pin file is writable");
}

#[test]
fn a_missing_pin_file_is_not_an_error() {
    let (_dir, data) = data_dir("pin-missing");
    let identity = Identity::generate();

    assert_eq!(
        load(&data, &identity.verifying_key()),
        Ok(None),
        "no pin file is an absent pin, not a corrupt one and not a default"
    );
}

#[test]
fn a_pin_file_round_trips_through_the_atomic_write() {
    let (_dir, data) = data_dir("pin-round-trip");
    let identity = Identity::generate();
    let verifying = identity.verifying_key();
    let pin = sample(
        &"ab".repeat(16),
        7,
        Some(1_700_000_000_000),
        1_700_000_100_000,
    );

    store(&data, &identity, &pin).expect("the pin file is written");
    assert_eq!(load(&data, &verifying), Ok(Some(pin.clone())));
    assert!(
        !data.join("workspace-pin.json.tmp").exists(),
        "the temporary sibling is gone after the rename"
    );

    // The pin store is the same load/store pair carrying the identity it was built with.
    let handle = PinStore::new(&data, identity);
    let in_memory = WorkspacePin::from_persisted(pin);
    handle
        .record(&in_memory, 1_700_000_200_000)
        .expect("the store writes the pin");
    let expected = sample(
        &"ab".repeat(16),
        7,
        Some(1_700_000_000_000),
        1_700_000_200_000,
    );
    assert_eq!(handle.load(), Ok(Some(expected)));
    assert!(
        !data.join("workspace-pin.json.tmp").exists(),
        "the temporary sibling is gone after the rename"
    );
}

#[test]
fn an_unknown_pin_file_version_is_refused_whole() {
    let (_dir, data) = data_dir("pin-unknown-version");
    let identity = Identity::generate();
    let pin = sample(&"ab".repeat(16), 7, None, 1_000);
    store(&data, &identity, &pin).expect("the pin file is written");

    edit_pin_file(&data, |value| {
        value["v"] = serde_json::json!(u64::from(PIN_VERSION) + 1);
    });

    assert_eq!(
        load(&data, &identity.verifying_key()),
        Err(PinFileError::Malformed),
        "an unknown wrapper version is refused whole, not read for the body it happens to hold"
    );
}

#[test]
fn a_truncated_pin_file_is_a_typed_refusal_not_a_default() {
    let (_dir, data) = data_dir("pin-truncated");
    let identity = Identity::generate();
    let verifying = identity.verifying_key();
    let pin = sample(&"ab".repeat(16), 7, Some(1_500), 2_000);
    store(&data, &identity, &pin).expect("the pin file is written");

    let text = fs::read_to_string(pin_path(&data)).expect("the pin file is readable");
    fs::write(pin_path(&data), &text[..text.len() / 2]).expect("the truncated file is written");
    assert_eq!(
        load(&data, &verifying),
        Err(PinFileError::Malformed),
        "a half-written document is a refusal, never a defaulted pin"
    );

    // A missing member or a non-object is malformed for the same reason.
    store(&data, &identity, &pin).expect("the pin file is rewritten");
    edit_pin_file(&data, |value| {
        value
            .as_object_mut()
            .expect("the pin file is an object")
            .remove("grant_epoch");
    });
    assert_eq!(load(&data, &verifying), Err(PinFileError::Malformed));

    fs::write(pin_path(&data), b"[]").expect("the non-object file is written");
    assert_eq!(load(&data, &verifying), Err(PinFileError::Malformed));
}

#[test]
fn a_pin_file_signed_by_another_identity_is_refused() {
    let (_dir, data) = data_dir("pin-other-identity");
    let writer = Identity::generate();
    let reader = Identity::generate();
    let pin = sample(&"ab".repeat(16), 7, Some(1_500), 2_000);

    store(&data, &writer, &pin).expect("the pin file is written");
    assert_eq!(
        load(&data, &reader.verifying_key()),
        Err(PinFileError::BadSignature),
        "another identity's signature does not verify under this device's key"
    );
    assert_eq!(load(&data, &writer.verifying_key()), Ok(Some(pin)));
}

#[test]
fn a_tampered_epoch_is_refused() {
    let (_dir, data) = data_dir("pin-tampered-epoch");
    let identity = Identity::generate();
    let pin = sample(&"ab".repeat(16), 7, Some(1_500), 2_000);
    store(&data, &identity, &pin).expect("the pin file is written");

    edit_pin_file(&data, |value| {
        value["grant_epoch"] = serde_json::json!(8);
    });

    assert_eq!(
        load(&data, &identity.verifying_key()),
        Err(PinFileError::BadSignature),
        "the signature binds the epoch, so raising it without re-signing refuses the file"
    );
}

#[cfg(unix)]
#[test]
fn a_pin_file_is_written_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, data) = data_dir("pin-owner-only");
    let identity = Identity::generate();
    let pin = sample(&"ab".repeat(16), 7, None, 2_000);
    store(&data, &identity, &pin).expect("the pin file is written");

    let mode = fs::metadata(pin_path(&data))
        .expect("the pin file exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the pin file is owner-only");
}

#[test]
fn a_failed_write_leaves_the_previous_pin_file_intact() {
    let (_dir, data) = data_dir("pin-failed-write");
    let identity = Identity::generate();
    let verifying = identity.verifying_key();
    let old = sample(&"ab".repeat(16), 5, None, 1_700_000_000_000);
    store(&data, &identity, &old).expect("the first pin file is written");

    // A pre-existing directory at the temporary sibling makes the write fail portably:
    // it needs no permission bits and the previous target is never renamed over.
    let temporary = data.join("workspace-pin.json.tmp");
    fs::create_dir(&temporary).expect("the temporary sibling is a directory");
    let new = sample(
        &"ab".repeat(16),
        7,
        Some(1_700_000_500_000),
        1_700_000_600_000,
    );

    assert_eq!(store(&data, &identity, &new), Err(PinFileError::Io));
    assert_eq!(
        load(&data, &verifying),
        Ok(Some(old)),
        "a failed write leaves the previous pin file intact"
    );
    assert_eq!(PinFileError::Io.code(), "pin_io");
}
