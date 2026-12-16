use ed25519_dalek::{Signer, SigningKey};

use super::*;
use crate::test_support::TempDir;

const WORKSPACE: &str = "abababababababababababababababab";

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[0x51; 32])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signed(epoch: u64, peers: &[&str], workspace: &str, key: &SigningKey) -> PeerRevocationsV1 {
    let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
    let mut snapshot =
        PeerRevocationsV1::new(workspace, epoch, 1_700_000_000_000, peers, &"00".repeat(64))
            .expect("a valid body");
    snapshot.signature = hex(&key.sign(snapshot.canonical_message().as_bytes()).to_bytes());
    snapshot
}

fn pin(label: &str) -> (TempDir, RevocationPin) {
    let dir = TempDir::new(label);
    let pin = RevocationPin::new(&dir.join("data"));
    (dir, pin)
}

fn peer(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

#[test]
fn a_higher_epoch_replaces_the_snapshot() {
    let (_dir, pin) = pin("higher");
    let key = signing();
    let first = signed(3, &[&peer(0x11)], WORKSPACE, &key);
    let second = signed(4, &[&peer(0x11), &peer(0x22)], WORKSPACE, &key);
    assert_eq!(
        pin.apply(&first, &key.verifying_key(), WORKSPACE, 1),
        Ok(Applied::Replaced)
    );
    assert_eq!(
        pin.apply(&second, &key.verifying_key(), WORKSPACE, 2),
        Ok(Applied::Replaced)
    );
    assert_eq!(pin.epoch(), Some(4));
    assert!(pin.is_revoked(&peer(0x22)), "the full snapshot replaced");
}

#[test]
fn an_equal_epoch_with_a_different_set_is_ignored() {
    let (_dir, pin) = pin("equal");
    let key = signing();
    let first = signed(3, &[&peer(0x11)], WORKSPACE, &key);
    let different = signed(3, &[&peer(0x22)], WORKSPACE, &key);
    pin.apply(&first, &key.verifying_key(), WORKSPACE, 1)
        .expect("the first applies");
    assert_eq!(
        pin.apply(&different, &key.verifying_key(), WORKSPACE, 2),
        Ok(Applied::EqualEpochIgnored)
    );
    assert!(pin.is_revoked(&peer(0x11)), "the stored set is unchanged");
    assert!(
        !pin.is_revoked(&peer(0x22)),
        "the equal epoch was not merged"
    );
    assert_eq!(pin.epoch(), Some(3));
}

#[test]
fn a_lower_epoch_never_lowers_the_pin() {
    let (_dir, pin) = pin("lower");
    let key = signing();
    let high = signed(5, &[&peer(0x11), &peer(0x22)], WORKSPACE, &key);
    let low = signed(4, &[&peer(0x11)], WORKSPACE, &key);
    pin.apply(&high, &key.verifying_key(), WORKSPACE, 1)
        .expect("the high epoch applies");
    assert_eq!(
        pin.apply(&low, &key.verifying_key(), WORKSPACE, 2),
        Ok(Applied::Stale)
    );
    assert_eq!(pin.epoch(), Some(5), "a lower epoch never lowers the pin");
    assert!(pin.is_revoked(&peer(0x22)), "and never un-revokes a peer");
}

#[test]
fn a_revoked_id_stays_revoked_after_a_newer_snapshot() {
    let (_dir, pin) = pin("stays");
    let key = signing();
    pin.apply(
        &signed(1, &[&peer(0x11)], WORKSPACE, &key),
        &key.verifying_key(),
        WORKSPACE,
        1,
    )
    .expect("the first snapshot applies");
    pin.apply(
        &signed(2, &[&peer(0x11), &peer(0x22)], WORKSPACE, &key),
        &key.verifying_key(),
        WORKSPACE,
        2,
    )
    .expect("a newer snapshot applies");
    assert!(
        pin.is_revoked(&peer(0x11)),
        "a newer full snapshot keeps an earlier revocation"
    );
    assert!(pin.is_revoked(&peer(0x22)));
    assert_eq!(pin.epoch(), Some(2));
}

#[test]
fn another_workspace_is_refused() {
    let (_dir, pin) = pin("workspace");
    let key = signing();
    let foreign = signed(9, &[&peer(0x11)], "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd", &key);
    assert_eq!(
        pin.apply(&foreign, &key.verifying_key(), WORKSPACE, 1),
        Err(StoreError::WorkspaceMismatch)
    );
    assert_eq!(pin.epoch(), None, "a stranger's snapshot pins nothing");
    let mut value = serde_json::to_value(&foreign).expect("serializes");
    value["workspace"] = serde_json::json!(WORKSPACE);
    assert!(
        pin.apply(
            &PeerRevocationsV1::from_value(&value).expect("valid body"),
            &key.verifying_key(),
            WORKSPACE,
            1
        )
        .is_err(),
        "a rewritten workspace no longer verifies"
    );
}

#[test]
fn a_restart_reloads_the_snapshot() {
    let (_dir, pin) = pin("restart");
    let key = signing();
    let snapshot = signed(7, &[&peer(0x11), &peer(0x22)], WORKSPACE, &key);
    pin.apply(&snapshot, &key.verifying_key(), WORKSPACE, 1)
        .expect("applies");
    drop(pin);

    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load(&key.verifying_key(), WORKSPACE),
        Ok(Some(7)),
        "the file is re-verified on load"
    );
    assert!(restarted.is_revoked(&peer(0x22)));
}

#[test]
fn a_list_over_the_cap_is_refused_whole() {
    let (_dir, pin) = pin("cap");
    let key = signing();
    let peers: Vec<String> = (0..=summrise_protocol::revocations::MAX_REVOKED_PEERS)
        .map(|index| format!("{index:064x}"))
        .collect();
    let value = serde_json::json!({
        "v": 1,
        "workspace": WORKSPACE,
        "revocation_epoch": 3,
        "issued_at_ms": 1_700_000_000_000u64,
        "peers": peers,
        "signature": "22".repeat(64),
    });
    assert_eq!(
        PeerRevocationsV1::from_value(&value),
        Err(RevocationsError::PeerCapExceeded),
        "the full snapshot is bounded, never truncated"
    );
    assert_eq!(pin.epoch(), None);
    assert!(!pin.path().exists(), "nothing was written");
    assert!(!pin.is_revoked(&peer(0x11)));
    let _ = key;
}

#[test]
fn a_corrupt_file_is_a_refusal_not_an_empty_set() {
    let (dir, pin) = pin("corrupt");
    let key = signing();
    std::fs::create_dir_all(dir.join("data")).expect("the data directory");
    std::fs::write(
        dir.join("data").join(REVOCATIONS_FILE),
        b"{ this is not json",
    )
    .expect("the corrupt file");
    assert_eq!(
        pin.load(&key.verifying_key(), WORKSPACE),
        Err(StoreError::MalformedFile)
    );
    assert_eq!(pin.epoch(), None, "a corrupt file is never an empty set");
    assert!(
        pin.is_revoked(&peer(0x11)),
        "an unreadable pin refuses every peer rather than reading as an empty set"
    );
}

#[test]
fn a_tampered_file_does_not_verify_on_load() {
    let (_dir, pin) = pin("tampered");
    let key = signing();
    let snapshot = signed(3, &[&peer(0x11)], WORKSPACE, &key);
    pin.apply(&snapshot, &key.verifying_key(), WORKSPACE, 1)
        .expect("applies");
    let path = pin.path().to_path_buf();
    let mut stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("reads")).expect("json");
    stored["revocations"]["peers"] = serde_json::json!([peer(0x22)]);
    std::fs::write(&path, stored.to_string()).expect("the tampered file");

    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load(&key.verifying_key(), WORKSPACE),
        Err(StoreError::BadSignature),
        "the body is signed: an edited list does not load"
    );
    assert_eq!(restarted.epoch(), None);
    assert!(
        restarted.is_revoked(&peer(0x22)),
        "an unverifiable pin refuses every peer until a verified snapshot replaces it"
    );
}

#[test]
fn the_file_is_owner_only() {
    let (_dir, pin) = pin("mode");
    let key = signing();
    pin.apply(
        &signed(3, &[&peer(0x11)], WORKSPACE, &key),
        &key.verifying_key(),
        WORKSPACE,
        1,
    )
    .expect("applies");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(pin.path())
            .expect("the file")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "the revocation file is owner-only");
    }
}

/// Seeded on disk through a first pin, then read back through a fresh one: the file the
/// unconditional startup mark sees.
fn seeded_dir(label: &str) -> TempDir {
    let (dir, pin) = pin(label);
    let key = signing();
    let snapshot = signed(3, &[&peer(0x11)], WORKSPACE, &key);
    pin.apply(&snapshot, &key.verifying_key(), WORKSPACE, 1)
        .expect("the seed snapshot applies");
    dir
}

#[test]
fn pin_file_present_without_key_fails_closed() {
    let dir = seeded_dir("present-no-key");
    let restarted = RevocationPin::new(&dir.join("data"));
    restarted.mark_unreadable_if_file_present();
    assert!(
        restarted.is_revoked(&peer(0x11)),
        "a present pin file with no key to verify it refuses every peer"
    );
    assert!(restarted.is_revoked(&peer(0x99)), "any peer, listed or not");
    assert_eq!(restarted.epoch(), None, "nothing was trusted or installed");

    // A directory at the pin path is present, not absent: metadata Ok still marks.
    let (dir2, pin2) = pin("present-dir");
    std::fs::create_dir_all(dir2.join("data").join(REVOCATIONS_FILE))
        .expect("the directory at the pin path");
    pin2.mark_unreadable_if_file_present();
    assert!(
        pin2.is_revoked(&peer(0x11)),
        "a directory at the pin path marks unreadable, it does not read as absent"
    );
}

#[test]
fn pin_file_present_without_workspace_fails_closed() {
    let dir = seeded_dir("present-no-workspace");
    let restarted = RevocationPin::new(&dir.join("data"));
    // No workspace pin means the verified load never runs; the startup mark is the same path.
    restarted.mark_unreadable_if_file_present();
    assert!(restarted.is_revoked(&peer(0x22)), "every peer is refused");
    assert_eq!(restarted.epoch(), None);
}

#[test]
fn no_pin_file_without_key_keeps_today_semantics() {
    let (_dir, pin) = pin("absent-no-key");
    pin.mark_unreadable_if_file_present();
    assert!(
        !pin.is_revoked(&peer(0x11)),
        "a device that never pinned is not stranded by the startup mark"
    );
    assert_eq!(pin.epoch(), None);
}

fn corrupt_file(dir: &TempDir) -> std::path::PathBuf {
    std::fs::create_dir_all(dir.join("data")).expect("the data directory");
    let path = dir.join("data").join(REVOCATIONS_FILE);
    std::fs::write(&path, b"{ this is not json").expect("the corrupt file");
    path
}

#[test]
fn disabled_rollback_opens_an_unreadable_pin() {
    let (dir, pin) = pin("disabled-corrupt-load");
    let key = signing();
    let path = corrupt_file(&dir);
    let before = std::fs::read(&path).expect("the corrupt bytes");
    assert!(
        pin.load_with(&key.verifying_key(), WORKSPACE, false)
            .is_err(),
        "the load error still surfaces under rollback"
    );
    assert!(
        !pin.is_revoked_with(&peer(0x11), false),
        "rollback opens the unreadable pin"
    );
    assert!(
        !pin.is_revoked_with(&peer(0x11), true),
        "and it never set unreadable: even an enabled check reads the empty pin"
    );
    assert_eq!(
        std::fs::read(&path).expect("the file after load"),
        before,
        "the file is retained byte for byte"
    );
}

#[test]
fn disabled_rollback_opens_an_unreadable_pin_at_is_revoked() {
    let (dir, pin) = pin("disabled-corrupt-is-revoked");
    let key = signing();
    corrupt_file(&dir);
    assert!(
        pin.load_with(&key.verifying_key(), WORKSPACE, true)
            .is_err(),
        "the enabled load refuses the corrupt file"
    );
    assert!(
        pin.is_revoked_with(&peer(0x11), true),
        "unreadable refuses every peer while enabled"
    );
    assert!(
        !pin.is_revoked_with(&peer(0x11), false),
        "disabled skips only the unreadable branch; no pin is installed, so nothing refuses"
    );
    assert_eq!(pin.epoch(), None, "the setup carries no installed pin");
}

#[test]
fn disabled_rollback_still_rejects_a_valid_revoked_file() {
    let (_dir, pin) = pin("disabled-valid");
    let key = signing();
    let snapshot = signed(4, &[&peer(0x11)], WORKSPACE, &key);
    pin.apply(&snapshot, &key.verifying_key(), WORKSPACE, 1)
        .expect("the seed applies");
    drop(pin);

    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load_with(&key.verifying_key(), WORKSPACE, false),
        Ok(Some(4)),
        "rollback still reads and verifies a healthy file"
    );
    assert!(
        restarted.is_revoked_with(&peer(0x11), false),
        "a healthy pin still rejects its list under rollback"
    );
    assert!(!restarted.is_revoked_with(&peer(0x22), false));
}

#[test]
fn disabled_and_missing_key_rollback_wins() {
    let key = signing();
    // (i) Corrupt file + no key + disabled: the startup mark sets unreadable, rollback
    // skips that branch, and no list was ever installed.
    let (dir_i, pin_i) = pin("missing-key-corrupt");
    corrupt_file(&dir_i);
    pin_i.mark_unreadable_if_file_present();
    assert!(
        pin_i.is_revoked_with(&peer(0x11), true),
        "(i) setup: the mark made the pin unreadable while enabled"
    );
    assert!(
        !pin_i.is_revoked_with(&peer(0x11), false),
        "(i) corrupt file, no key, disabled: rollback wins over the mark"
    );

    // (ii) Healthy signed file + no key + disabled: without the key no load can install
    // the list, so even a listed peer reads false. The main assertion.
    let dir_ii = seeded_dir("missing-key-healthy");
    let pin_ii = RevocationPin::new(&dir_ii.join("data"));
    pin_ii.mark_unreadable_if_file_present();
    assert!(
        !pin_ii.is_revoked_with(&peer(0x11), false),
        "(ii) healthy file, no key, disabled: the list was never installed, so it cannot refuse"
    );

    // (iii) Healthy file + key + disabled: the verified load installs the list and
    // rollback still refuses exactly its members.
    let pin_iii = RevocationPin::new(&dir_ii.join("data"));
    assert_eq!(
        pin_iii.load_with(&key.verifying_key(), WORKSPACE, false),
        Ok(Some(3))
    );
    assert!(
        pin_iii.is_revoked_with(&peer(0x11), false),
        "(iii) with the key, rollback load installs the healthy list"
    );
    assert!(!pin_iii.is_revoked_with(&peer(0x22), false));
}

#[test]
fn re_enabled_restart_reenforces_the_retained_file() {
    let (dir, pin) = pin("rollback-of-rollback");
    let key = signing();
    let path = corrupt_file(&dir);
    let before = std::fs::read(&path).expect("the corrupt bytes");
    assert!(pin
        .load_with(&key.verifying_key(), WORKSPACE, false)
        .is_err());
    assert!(
        !pin.is_revoked_with(&peer(0x11), false),
        "the rollback opened it"
    );
    drop(pin);

    let restarted = RevocationPin::new(&dir.join("data"));
    assert_eq!(
        restarted.load_with(&key.verifying_key(), WORKSPACE, true),
        Err(StoreError::MalformedFile),
        "the retained corrupt file refuses again once re-enabled"
    );
    assert!(
        restarted.is_revoked_with(&peer(0x11), true),
        "the rollback of the rollback leaves no residue"
    );
    assert_eq!(
        std::fs::read(&path).expect("the file after re-enable"),
        before,
        "the file survived the whole rollback round trip"
    );
}

#[test]
fn disabled_apply_writes_nothing() {
    let (dir, pin) = pin("disabled-apply");
    let key = signing();
    let path = corrupt_file(&dir);
    pin.mark_unreadable_if_file_present();
    assert!(
        pin.is_revoked_with(&peer(0x11), true),
        "setup: the present corrupt file is unreadable"
    );
    let before = std::fs::read(&path).expect("the corrupt bytes");
    let modified_before = std::fs::metadata(&path)
        .expect("the file metadata")
        .modified()
        .expect("the mtime");
    let higher = signed(9, &[&peer(0x22)], WORKSPACE, &key);
    assert_eq!(
        pin.apply_with(&higher, &key.verifying_key(), WORKSPACE, 2, false),
        Ok(Applied::Disabled),
        "a disabled apply ignores the frame: no write, no verify, no clear"
    );
    assert_eq!(std::fs::read(&path).expect("the file after apply"), before);
    assert_eq!(
        std::fs::metadata(&path)
            .expect("the file metadata after apply")
            .modified()
            .expect("the mtime after apply"),
        modified_before,
        "the file was not touched"
    );
    assert!(
        pin.is_revoked_with(&peer(0x22), true),
        "unreadable survives a disabled apply: it must not clear the pin as a side effect"
    );
    assert_eq!(pin.epoch(), None);
}

// ---- C5b M1 Step 5: a subkey-signed snapshot chains to the pinned root ----

const CERT_NOW: u64 = 1_700_000_000_000;

fn subkey_signing() -> SigningKey {
    SigningKey::from_bytes(&[0x52; 32])
}

fn subkey_certificate(epoch: u64, issued_at_ms: u64) -> summrise_protocol::SubkeyCertificate {
    summrise_protocol::sign_subkey(
        &signing(),
        epoch,
        &subkey_signing().verifying_key(),
        issued_at_ms,
    )
}

#[test]
fn a_subkey_signed_snapshot_applies_persists_and_reloads_chained() {
    let (_dir, pin) = pin("subkey-applies");
    let root = signing();
    // Certificate epoch 9, snapshot (revocation) epoch 2: the two counters are unrelated,
    // which is exactly the D1 trivial-equality binding — the certificate is checked against
    // its own epoch, and the monotonic counter decides replacement.
    let certificate = subkey_certificate(9, CERT_NOW);
    let snapshot = signed(2, &[&peer(0x11)], WORKSPACE, &subkey_signing());
    assert_eq!(
        pin.apply_signed(
            &snapshot,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&certificate),
            0
        ),
        Ok(Applied::Replaced)
    );
    assert!(pin.is_revoked(&peer(0x11)));

    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(pin.path()).expect("reads")).expect("json");
    assert_eq!(
        stored["subkey"]["epoch"], 9,
        "the certificate persisted beside the snapshot"
    );

    drop(pin);
    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load_signed(&root.verifying_key(), WORKSPACE, true, 0, CERT_NOW),
        Ok(Some(2)),
        "a restart re-verifies the chain from the file alone"
    );
    assert!(restarted.is_revoked(&peer(0x11)));
}

#[test]
fn a_broken_certificate_is_refused_and_writes_nothing() {
    let other_root = SigningKey::from_bytes(&[0x53; 32]);
    let foreign =
        summrise_protocol::sign_subkey(&other_root, 9, &subkey_signing().verifying_key(), CERT_NOW);
    let mut tampered = subkey_certificate(9, CERT_NOW);
    tampered.signature = "00".repeat(64);
    let good = subkey_certificate(9, CERT_NOW);
    let cases: [(&str, summrise_protocol::SubkeyCertificate, u64, u64); 4] = [
        ("another root's certificate", foreign, 0, CERT_NOW),
        ("a tampered certificate signature", tampered, 0, CERT_NOW),
        ("below the floor", good.clone(), 10, CERT_NOW),
        (
            "expired certificate",
            good,
            0,
            CERT_NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
        ),
    ];
    for (label, certificate, min_epoch, now_ms) in cases {
        let (_dir, pin) = pin(&format!("subkey-broken-{label}").replace(' ', "-"));
        let root = signing();
        let snapshot = signed(2, &[&peer(0x11)], WORKSPACE, &subkey_signing());
        assert_eq!(
            pin.apply_signed(
                &snapshot,
                &root.verifying_key(),
                WORKSPACE,
                now_ms,
                true,
                Some(&certificate),
                min_epoch
            ),
            Err(StoreError::BadSignature),
            "{label}: the existing closed refusal, nothing applied"
        );
        assert_eq!(pin.epoch(), None, "{label}: pins nothing");
        assert!(!pin.path().exists(), "{label}: and writes nothing");
    }
}

#[test]
fn a_root_signed_snapshot_with_a_valid_certificate_beside_it_is_refused() {
    let (_dir, pin) = pin("subkey-root-with-certificate");
    let root = signing();
    // A valid chain for the subkey, beside a snapshot the root itself signed: a present
    // certificate selects the subkey, so the root signature is never consulted and the
    // snapshot is refused - never a silent root fallback.
    let certificate = subkey_certificate(9, CERT_NOW);
    let snapshot = signed(2, &[&peer(0x11)], WORKSPACE, &root);
    assert_eq!(
        pin.apply_signed(
            &snapshot,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&certificate),
            0
        ),
        Err(StoreError::BadSignature),
        "the certificate decides the verifying key; the root signature is not a fallback"
    );
    assert_eq!(pin.epoch(), None);
    assert!(!pin.path().exists(), "a refused snapshot writes nothing");
}

#[test]
fn monotonicity_holds_under_a_subkey() {
    let (_dir, pin) = pin("subkey-monotonic");
    let root = signing();
    let certificate = subkey_certificate(9, CERT_NOW);
    let apply = |pin: &RevocationPin, epoch: u64, peers: &[&str]| {
        pin.apply_signed(
            &signed(epoch, peers, WORKSPACE, &subkey_signing()),
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&certificate),
            0,
        )
    };
    assert_eq!(apply(&pin, 5, &[&peer(0x11)]), Ok(Applied::Replaced));
    assert_eq!(
        apply(&pin, 4, &[&peer(0x22)]),
        Ok(Applied::Stale),
        "a stale subkey-signed snapshot is refused exactly as a root-signed one"
    );
    assert_eq!(
        apply(&pin, 5, &[&peer(0x22)]),
        Ok(Applied::EqualEpochIgnored),
        "an equal epoch with a different set is ignored, never merged"
    );
    assert_eq!(pin.epoch(), Some(5));
    assert!(pin.is_revoked(&peer(0x11)));
    assert!(!pin.is_revoked(&peer(0x22)));
}

#[test]
fn a_tampered_persisted_certificate_is_a_refusal_not_an_empty_set() {
    let (_dir, pin) = pin("subkey-tampered-file");
    let root = signing();
    let certificate = subkey_certificate(9, CERT_NOW);
    let snapshot = signed(3, &[&peer(0x11)], WORKSPACE, &subkey_signing());
    pin.apply_signed(
        &snapshot,
        &root.verifying_key(),
        WORKSPACE,
        CERT_NOW,
        true,
        Some(&certificate),
        0,
    )
    .expect("applies");
    let path = pin.path().to_path_buf();
    let mut stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("reads")).expect("json");
    stored["subkey"]["signature"] = serde_json::json!("00".repeat(64));
    std::fs::write(&path, stored.to_string()).expect("the tampered file");

    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load_signed(&root.verifying_key(), WORKSPACE, true, 0, CERT_NOW),
        Err(StoreError::BadSignature),
        "the certificate is part of what verifies on load"
    );
    assert_eq!(restarted.epoch(), None);
    assert!(
        restarted.is_revoked(&peer(0x11)),
        "an unverifiable pin refuses every peer until a verified snapshot replaces it"
    );
}

#[test]
fn a_legacy_root_file_has_no_certificate_and_loads_as_root() {
    let (_dir, pin) = pin("subkey-legacy-file");
    let root = signing();
    let snapshot = signed(3, &[&peer(0x11)], WORKSPACE, &root);
    pin.apply(&snapshot, &root.verifying_key(), WORKSPACE, 1)
        .expect("the root path applies unchanged");
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(pin.path()).expect("reads")).expect("json");
    assert!(
        stored.get("subkey").is_none(),
        "a root-signed pin writes no certificate member"
    );
    drop(pin);
    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load_signed(&root.verifying_key(), WORKSPACE, true, 0, CERT_NOW),
        Ok(Some(3)),
        "and a pre-subkey file still loads through the signed entry point"
    );
}

// ---- C5b M5 drill: R1 — the pinned revocation state across a rotation ----

/// The epoch-2 subkey used for the post-rotation snapshot.
fn rotation_signing() -> SigningKey {
    SigningKey::from_bytes(&[0x54; 32])
}

fn rotation_certificate(epoch: u64, issued_at_ms: u64) -> summrise_protocol::SubkeyCertificate {
    summrise_protocol::sign_subkey(
        &signing(),
        epoch,
        &rotation_signing().verifying_key(),
        issued_at_ms,
    )
}

/// R1: revocations stay on the existing snapshot channel (never over P7). A snapshot pinned under
/// the epoch-1 subkey is untouched when the process floor rotates to 2; an epoch-1-signed
/// snapshot at a higher epoch can no longer move it; a forged or foreign snapshot is refused and
/// writes nothing; a re-signed epoch-2 snapshot pins, persists and reloads at the raised floor;
/// lower/equal revocation epochs never lower or merge the pin.
#[test]
fn the_revocation_state_stays_pinned_and_unspoofable_across_a_rotation() {
    let (_dir, pin) = pin("rotation");
    let root = signing();
    let cert_one = subkey_certificate(1, CERT_NOW - 1_000);
    let cert_two = rotation_certificate(2, CERT_NOW - 1_000);

    // Before the rotation (floor 1): the epoch-1 subkey signs the snapshot. State: revocation
    // epoch 2, peer 0x11 revoked, persisted with its epoch-1 certificate.
    let before = signed(2, &[&peer(0x11)], WORKSPACE, &subkey_signing());
    assert_eq!(
        pin.apply_signed(
            &before,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_one),
            1
        ),
        Ok(Applied::Replaced)
    );
    assert_eq!(pin.snapshot().expect("the snapshot is pinned"), before);
    assert_eq!(pin.epoch(), Some(2));
    assert!(pin.is_revoked(&peer(0x11)));
    let pinned_bytes = std::fs::read(pin.path()).expect("the pin file reads");
    let stored: serde_json::Value =
        serde_json::from_slice(&pinned_bytes).expect("the stored pin is JSON");
    assert_eq!(
        stored["subkey"]["epoch"], 1,
        "the snapshot was signed under the epoch-1 subkey before the rotation"
    );

    // The rotation raises the process floor to 2. The pinned state itself is untouched until a
    // valid epoch-2-signed snapshot replaces it on the existing channel.
    let floor = 2;
    assert_eq!(pin.epoch(), Some(2));
    assert_eq!(pin.snapshot().expect("still pinned"), before);
    assert!(pin.is_revoked(&peer(0x11)));

    // An epoch-1-subkey snapshot at a higher revocation epoch is refused by the raised floor: it
    // cannot move the pin after the rotation.
    let stale_subkey = signed(3, &[&peer(0x11), &peer(0x22)], WORKSPACE, &subkey_signing());
    assert_eq!(
        pin.apply_signed(
            &stale_subkey,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_one),
            floor
        ),
        Err(StoreError::BadSignature),
        "an epoch-1 snapshot is below the post-rotation floor"
    );
    assert_eq!(pin.epoch(), Some(2), "a refused snapshot moves nothing");
    assert!(!pin.is_revoked(&peer(0x22)));
    assert_eq!(
        std::fs::read(pin.path()).expect("the pin file reads"),
        pinned_bytes,
        "a refused snapshot writes nothing"
    );

    // A forged snapshot with a valid epoch-2 certificate (signed by a foreign key) is refused.
    let foreign = SigningKey::from_bytes(&[0x55; 32]);
    let forged = signed(3, &[&peer(0x22)], WORKSPACE, &foreign);
    assert_eq!(
        pin.apply_signed(
            &forged,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Err(StoreError::BadSignature),
        "the certificate names the epoch-2 subkey; the foreign signature fails"
    );
    assert_eq!(pin.snapshot().expect("still pinned"), before);
    assert_eq!(
        std::fs::read(pin.path()).expect("the pin file reads"),
        pinned_bytes
    );

    // A foreign-workspace snapshot signed by the real epoch-2 subkey is refused whole.
    let other_workspace = signed(
        3,
        &[&peer(0x22)],
        "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
        &rotation_signing(),
    );
    assert_eq!(
        pin.apply_signed(
            &other_workspace,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Err(StoreError::WorkspaceMismatch)
    );
    assert_eq!(pin.snapshot().expect("still pinned"), before);
    assert_eq!(
        std::fs::read(pin.path()).expect("the pin file reads"),
        pinned_bytes
    );

    // Monotonicity still holds under the new subkey: a lower revocation epoch is stale and an
    // equal epoch with a different set is ignored — never un-revoking 0x11 or revoking 0x44.
    let lower = signed(1, &[&peer(0x33)], WORKSPACE, &rotation_signing());
    assert_eq!(
        pin.apply_signed(
            &lower,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Ok(Applied::Stale)
    );
    let same_epoch = signed(2, &[&peer(0x44)], WORKSPACE, &rotation_signing());
    assert_eq!(
        pin.apply_signed(
            &same_epoch,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Ok(Applied::EqualEpochIgnored)
    );
    assert!(pin.is_revoked(&peer(0x11)));
    assert!(!pin.is_revoked(&peer(0x33)));
    assert!(!pin.is_revoked(&peer(0x44)));
    assert_eq!(
        std::fs::read(pin.path()).expect("the pin file reads"),
        pinned_bytes
    );

    // The re-signed epoch-2 snapshot (the existing revocation channel, not P7) replaces the pin
    // and persists with its epoch-2 certificate; it keeps the earlier revocation.
    let after = signed(
        3,
        &[&peer(0x11), &peer(0x22)],
        WORKSPACE,
        &rotation_signing(),
    );
    assert_eq!(
        pin.apply_signed(
            &after,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Ok(Applied::Replaced)
    );
    assert_eq!(pin.epoch(), Some(3));
    assert!(
        pin.is_revoked(&peer(0x11)),
        "an earlier revocation stays revoked"
    );
    assert!(pin.is_revoked(&peer(0x22)));
    let rotated_bytes = std::fs::read(pin.path()).expect("the pin file reads");
    let stored: serde_json::Value =
        serde_json::from_slice(&rotated_bytes).expect("the stored pin is JSON");
    assert_eq!(
        stored["subkey"]["epoch"], 2,
        "the replacement snapshot was signed under the epoch-2 subkey"
    );

    // A later forged snapshot cannot replace the pinned epoch-2 state.
    let forged_later = signed(9, &[&peer(0x11)], WORKSPACE, &foreign);
    assert_eq!(
        pin.apply_signed(
            &forged_later,
            &root.verifying_key(),
            WORKSPACE,
            CERT_NOW,
            true,
            Some(&cert_two),
            floor
        ),
        Err(StoreError::BadSignature)
    );
    assert_eq!(pin.epoch(), Some(3));
    assert_eq!(
        std::fs::read(pin.path()).expect("the pin file reads"),
        rotated_bytes,
        "a refused snapshot writes nothing"
    );

    // A restart re-verifies the chained snapshot from the file at the raised floor and keeps the
    // revoked set.
    drop(pin);
    let restarted = RevocationPin::new(&_dir.join("data"));
    assert_eq!(
        restarted.load_signed(&root.verifying_key(), WORKSPACE, true, floor, CERT_NOW),
        Ok(Some(3)),
        "the epoch-2 chained snapshot reloads at floor 2"
    );
    assert_eq!(restarted.epoch(), Some(3));
    assert!(restarted.is_revoked(&peer(0x11)));
    assert!(restarted.is_revoked(&peer(0x22)));
    assert!(!restarted.is_revoked(&peer(0x33)));
}
