//! The console's signed peer-revocation snapshot.
//!
//! When an operator removes a device, its mesh peer id is appended to the workspace's revocation
//! set and the snapshot's own `revocation_epoch` is bumped. The snapshot is signed by the console
//! grant key (the one key every device already pins) — or, when a subkey is configured, by that
//! epoch subkey after its certificate chain-checks to the root (C5b M1 Step 5) — and delivered on
//! the control-only frame path; brokers and relays never see it.
//!
//! The snapshot carries no `grant_epoch` (adding one would change the canonical bytes), so the
//! subkey epoch binding is the mint-side one the caller passes: the workspace epoch just bumped,
//! which must equal the certificate's epoch. On the verify side the binding is trivial by
//! construction — the certificate is checked against its own epoch — and the epoch floor, the
//! certificate expiry and the monotonic `revocation_epoch` counter carry the security.
//!
//! **The file is the epoch's memory.** A console restart must not restart the epoch at zero: a
//! device would then ignore the newer snapshot as stale and keep serving a revoked peer. The file
//! is therefore loaded and re-verified at startup, and a file that does not verify stops any new
//! append instead of being silently replaced by a lower epoch.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use summrise_protocol::revocations::PeerRevocationsV1;
use summrise_protocol::SubkeyCertificate;

use crate::assertion::Subkey;

/// The file the signed snapshot lives in, under the console's data directory.
pub const REVOCATIONS_FILE: &str = "peer-revocations.json";

/// Why the console could not append a revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleRevocationError {
    /// The stored file does not verify as this console's snapshot: appending would fork or lower
    /// the epoch, so nothing is written.
    Broken,
    /// The configured epoch subkey does not chain to the root for the workspace epoch being
    /// minted at: a broken subkey never silently falls back to signing with the root.
    SubkeyInvalid,
    /// The snapshot could not be serialized or persisted.
    Io,
}

impl std::fmt::Display for ConsoleRevocationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            ConsoleRevocationError::Broken => "the stored peer revocation snapshot does not verify",
            ConsoleRevocationError::SubkeyInvalid => {
                "the configured subkey could not sign the peer revocation snapshot"
            }
            ConsoleRevocationError::Io => "the peer revocation snapshot could not be written",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ConsoleRevocationError {}

#[derive(Debug, Default)]
struct State {
    snapshot: Option<PeerRevocationsV1>,
    /// The certificate the current snapshot was signed with, when a subkey signed it. It persists
    /// beside the snapshot in the file and rides the delivery frame; `None` is the root path.
    subkey: Option<SubkeyCertificate>,
    /// Set when the file exists but does not verify: the epoch it held is unknown, so no append
    /// may guess a lower one.
    broken: bool,
}

/// The workspace's revocation set and its monotonic epoch, persisted signed.
pub struct Revocations {
    path: PathBuf,
    state: Mutex<State>,
}

impl Revocations {
    /// Load the persisted snapshot, re-verifying its signature and workspace.
    ///
    /// `key` is the workspace root (the chain anchor); `subkey`, when configured, supplies the
    /// revocation floor a persisted certificate is checked against. A snapshot signed by a
    /// subkey carries its certificate beside it in the file, and the chain is re-verified here
    /// against the root exactly as a device verifies it — present-but-broken is broken, never a
    /// silent root reading. `now_ms` is the verifier's clock for certificate expiry.
    ///
    /// A corrupt or unverifiable file is not an empty set: it is logged, kept on disk, and marks
    /// the store broken so no lower epoch can be signed over it.
    pub fn load(
        data: &Path,
        key: &SigningKey,
        workspace: &str,
        subkey: Option<&Subkey>,
        now_ms: u64,
    ) -> Revocations {
        let path = data.join(REVOCATIONS_FILE);
        let mut state = State::default();
        match read_snapshot(&path) {
            Ok(Some((snapshot, certificate))) => match verify(
                &snapshot,
                &key.verifying_key(),
                certificate.as_ref(),
                subkey.map_or(0, |subkey| subkey.min_epoch),
                workspace,
                now_ms,
            ) {
                Ok(()) => {
                    state.snapshot = Some(snapshot);
                    state.subkey = certificate;
                }
                Err(error) => {
                    eprintln!(
                        "summrise-console: the peer revocation snapshot is not usable: {error}"
                    );
                    state.broken = true;
                }
            },
            Ok(None) => {}
            Err(error) => {
                eprintln!("summrise-console: the peer revocation snapshot is not usable: {error}");
                state.broken = true;
            }
        }
        Revocations {
            path,
            state: Mutex::new(state),
        }
    }

    /// The hub control role's load: the root is the public anchor the role holds (no root seed
    /// is available to a subkey-only control role). Same whole-file verify rule as [`Self::load`].
    pub fn load_anchored(
        data: &Path,
        root: &ed25519_dalek::VerifyingKey,
        workspace: &str,
        min_epoch: u64,
        now_ms: u64,
    ) -> Revocations {
        let path = data.join(REVOCATIONS_FILE);
        let mut state = State::default();
        match read_snapshot(&path) {
            Ok(Some((snapshot, certificate))) => match verify(
                &snapshot,
                root,
                certificate.as_ref(),
                min_epoch,
                workspace,
                now_ms,
            ) {
                Ok(()) => {
                    state.snapshot = Some(snapshot);
                    state.subkey = certificate;
                }
                Err(error) => {
                    eprintln!(
                        "summrise-control: the peer revocation snapshot is not usable: {error}"
                    );
                    state.broken = true;
                }
            },
            Ok(None) => {}
            Err(error) => {
                eprintln!("summrise-control: the peer revocation snapshot is not usable: {error}");
                state.broken = true;
            }
        }
        Revocations {
            path,
            state: Mutex::new(state),
        }
    }

    /// The subkey-only revoke the hub control role calls: the snapshot is signed by the
    /// configured epoch subkey after the one chain check (at `signed_epoch`, the pre-bump workspace
    /// epoch); no root seed exists here and a broken chain writes nothing.
    pub fn revoke_anchored(
        &self,
        peer: &str,
        now_ms: u64,
        root: &ed25519_dalek::VerifyingKey,
        workspace: &str,
        subkey: &Subkey,
        signed_epoch: u64,
    ) -> Result<Option<u64>, ConsoleRevocationError> {
        let mut state = self.lock();
        if state.broken {
            return Err(ConsoleRevocationError::Broken);
        }
        let mut peers = state
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.peers.clone())
            .unwrap_or_default();
        if peers.iter().any(|entry| entry == peer) {
            return Ok(None);
        }
        peers.push(peer.to_owned());
        peers.sort();
        let epoch = state
            .snapshot
            .as_ref()
            .map_or(1, |snapshot| snapshot.revocation_epoch.saturating_add(1));
        let mut signed = PeerRevocationsV1::new(workspace, epoch, now_ms, peers, &"00".repeat(64))
            .map_err(|_| ConsoleRevocationError::Broken)?;
        let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
            root,
            subkey.mint(),
            signed_epoch,
            now_ms,
        )
        .map_err(|_| ConsoleRevocationError::SubkeyInvalid)?;
        signed.signature = crate::hex::encode(
            &signing
                .sign(signed.canonical_message().as_bytes())
                .to_bytes(),
        );
        crate::store::write_json_atomic_without_backup(
            &self.path,
            &stored_value(&signed, Some(&certificate)),
        )
        .map_err(|_| ConsoleRevocationError::Io)?;
        state.snapshot = Some(signed);
        state.subkey = Some(certificate);
        Ok(Some(epoch))
    }

    /// The current signed snapshot, copied out.
    #[allow(dead_code)] // read by the tests and a future operator view
    pub fn snapshot(&self) -> Option<PeerRevocationsV1> {
        self.lock().snapshot.clone()
    }

    /// The current epoch; `0` means nothing was ever revoked.
    pub fn epoch(&self) -> u64 {
        self.lock()
            .snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.revocation_epoch)
    }

    /// Whether `peer` is in the snapshot.
    ///
    /// A broken snapshot refuses every peer: its contents are unknown, so trusting the empty
    /// reading would silently un-revoke every peer it had named, and the router would grant
    /// routes to them again.
    pub fn is_revoked(&self, peer: &str) -> bool {
        let state = self.lock();
        state.broken
            || state
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.is_revoked(peer))
    }

    /// The control-only frame carrying the current snapshot, when there is one.
    ///
    /// The certificate the snapshot was signed with rides the frame's `subkey` member, so a
    /// device chain-checks it against its root pin before applying; a root-signed snapshot
    /// writes no member and the frame is byte-identical to the pre-subkey one.
    pub fn frame(&self) -> Option<String> {
        let state = self.lock();
        let snapshot = state.snapshot.clone()?;
        serde_json::to_string(&summrise_protocol::Frame {
            id: 0,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: Some(snapshot),
            entry_stream: None,
            entry_stream_up: None,
            subkey: state.subkey.clone(),
        })
        .ok()
    }

    /// Append `peer` and bump the epoch, or answer `Ok(None)` when it is already revoked.
    ///
    /// `key` is the workspace root (the chain anchor and, when no subkey is configured, the
    /// signer — the exact pre-subkey call). When `subkey` is configured the snapshot is signed
    /// by it instead, but only after its certificate chain-checks to `key`'s public half at or
    /// above the subkey's floor, names `signed_epoch` (the workspace `grant_epoch` the caller
    /// just bumped — the mint-side epoch binding, since the snapshot itself carries none) and
    /// is unexpired, and only when the configured key is the one the certificate names. Any
    /// failure is [`ConsoleRevocationError::SubkeyInvalid`] and nothing is written: a broken
    /// subkey never silently falls back to the root.
    ///
    /// The file is written before the in-memory snapshot moves: a revocation the console cannot
    /// persist must not be delivered as if the next restart would remember it.
    pub fn revoke(
        &self,
        peer: &str,
        now_ms: u64,
        key: &SigningKey,
        workspace: &str,
        subkey: Option<&Subkey>,
        signed_epoch: u64,
    ) -> Result<Option<u64>, ConsoleRevocationError> {
        let mut state = self.lock();
        if state.broken {
            return Err(ConsoleRevocationError::Broken);
        }
        let mut peers = state
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.peers.clone())
            .unwrap_or_default();
        if peers.iter().any(|entry| entry == peer) {
            return Ok(None);
        }
        peers.push(peer.to_owned());
        peers.sort();
        let epoch = state
            .snapshot
            .as_ref()
            .map_or(1, |snapshot| snapshot.revocation_epoch.saturating_add(1));
        let mut signed = PeerRevocationsV1::new(workspace, epoch, now_ms, peers, &"00".repeat(64))
            .map_err(|_| ConsoleRevocationError::Broken)?;
        let (signing, certificate) = crate::assertion::subkey_signing_key(
            key,
            subkey.map(Subkey::mint),
            signed_epoch,
            now_ms,
        )
        .map_err(|_| ConsoleRevocationError::SubkeyInvalid)?;
        signed.signature = crate::hex::encode(
            &signing
                .sign(signed.canonical_message().as_bytes())
                .to_bytes(),
        );
        crate::store::write_json_atomic_without_backup(
            &self.path,
            &stored_value(&signed, certificate.as_ref()),
        )
        .map_err(|_| ConsoleRevocationError::Io)?;
        state.snapshot = Some(signed);
        state.subkey = certificate;
        Ok(Some(epoch))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// The persisted shape: the bare snapshot, with the signing certificate as an additive sibling
/// member when a subkey signed it. Absent is the pre-subkey file byte-for-byte; an older reader
/// ignores the unknown member because [`PeerRevocationsV1::from_value`] reads named members only.
fn stored_value(
    snapshot: &PeerRevocationsV1,
    certificate: Option<&SubkeyCertificate>,
) -> serde_json::Value {
    let mut value = serde_json::to_value(snapshot).expect("the snapshot serializes");
    if let Some(certificate) = certificate {
        value["subkey"] = certificate.to_value();
    }
    value
}

/// Select the key the snapshot's signature is checked with, then verify it, then the workspace:
/// nothing is believed before the bytes.
///
/// No certificate is the root path, unchanged. A certificate is believed only after
/// [`SubkeyCertificate::verify_chain`] against the root anchor — root signature, then the
/// floor, then the epoch match against the certificate's own epoch (the snapshot names no
/// grant epoch, so the match is trivial by construction), then expiry — and then it is the
/// subkey the chain returned, never both. Every refusal is the one generic sentence for its
/// step: no error names an epoch, a key or a workspace.
fn verify(
    snapshot: &PeerRevocationsV1,
    root: &VerifyingKey,
    certificate: Option<&SubkeyCertificate>,
    min_epoch: u64,
    workspace: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    let key = match certificate {
        // M4b root-acceptance arm: a snapshot with no certificate verifies under the root
        // anchor (the pre-subkey path). M4b refuses it instead of falling back to the root;
        // M4a keeps this one arm and adds no other root-accept path.
        None => *root,
        Some(certificate) => certificate
            .verify_chain(root, min_epoch, certificate.epoch, now_ms)
            .map_err(|_| "the subkey certificate does not chain to the console key")?,
    };
    let raw = crate::hex::decode_64(&snapshot.signature).ok_or("the signature is not 64 bytes")?;
    key.verify_strict(
        snapshot.canonical_message().as_bytes(),
        &ed25519_dalek::Signature::from_bytes(&raw),
    )
    .map_err(|_| "the signature is not the console key's")?;
    if snapshot.workspace != workspace {
        return Err("the snapshot names another workspace");
    }
    Ok(())
}

/// Read the stored snapshot and its optional certificate sibling; `None` when the file is absent.
///
/// A present-but-malformed certificate is an error, never an ignored member: the file is broken
/// and no append may guess over it.
fn read_snapshot(
    path: &Path,
) -> Result<Option<(PeerRevocationsV1, Option<SubkeyCertificate>)>, &'static str> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("the file could not be read"),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "the file is not a PeerRevocations v1")?;
    let snapshot = PeerRevocationsV1::from_value(&value)
        .map_err(|_| "the file is not a PeerRevocations v1")?;
    let certificate = match value.get("subkey") {
        None => None,
        Some(member) => Some(
            SubkeyCertificate::from_value(member)
                .map_err(|_| "the subkey certificate in the file is not a certificate")?,
        ),
    };
    Ok(Some((snapshot, certificate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique directory under the OS temp dir, cleaned before use (the console's test style).
    fn tempdir(tag: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "summrise-console-revocations-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    const WORKSPACE: &str = "abababababababababababababababab";

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&[0x51; 32])
    }

    fn peer(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    /// A console data directory that exists, as the running console's does.
    fn data_dir(tag: &str) -> std::path::PathBuf {
        let data = tempdir(tag).join("data");
        fs::create_dir_all(&data).expect("the data directory");
        data
    }

    fn store(label: &str) -> (std::path::PathBuf, Revocations) {
        let data = data_dir(label);
        let store = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
        (data, store)
    }

    #[test]
    fn a_revoke_appends_once_and_bumps_the_epoch() {
        let (_dir, store) = store("revoke-once");
        assert_eq!(store.epoch(), 0);
        let first = store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
            .expect("persists");
        assert_eq!(first, Some(1));
        assert!(store.is_revoked(&peer(0x11)));
        assert_eq!(store.epoch(), 1);
        let again = store
            .revoke(&peer(0x11), 2, &signing(), WORKSPACE, None, 0)
            .expect("idempotent");
        assert_eq!(again, None, "an already-revoked peer is not appended twice");
        assert_eq!(store.epoch(), 1, "and the epoch does not move");
    }

    #[test]
    fn a_restart_reloads_the_epoch_and_the_set() {
        let data = data_dir("revoke-restart");
        {
            let store = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
            store
                .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
                .expect("persists");
            store
                .revoke(&peer(0x22), 2, &signing(), WORKSPACE, None, 0)
                .expect("persists");
        }
        let restarted = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
        assert_eq!(restarted.epoch(), 2);
        assert!(restarted.is_revoked(&peer(0x11)));
        assert!(restarted.is_revoked(&peer(0x22)));
    }

    #[test]
    fn a_tampered_file_is_broken_and_never_overwritten() {
        let data = data_dir("revoke-tampered");
        let store = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
        store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
            .expect("persists");
        let path = data.join(REVOCATIONS_FILE);
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("reads")).expect("json");
        value["peers"] = serde_json::json!([peer(0x22)]);
        fs::write(&path, value.to_string()).expect("the tampered file");

        let restarted = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
        assert_eq!(restarted.epoch(), 0);
        assert!(
            restarted.is_revoked(&peer(0x22)),
            "a broken snapshot refuses every peer rather than reading as an empty set"
        );
        assert_eq!(
            restarted.revoke(&peer(0x33), 2, &signing(), WORKSPACE, None, 0),
            Err(ConsoleRevocationError::Broken),
            "no lower epoch is signed over an unreadable one"
        );
    }

    #[test]
    fn a_snapshot_for_another_workspace_is_broken() {
        let data = data_dir("revoke-workspace");
        let other = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
        let store = Revocations::load(&data, &signing(), other, None, 0);
        store
            .revoke(&peer(0x11), 1, &signing(), other, None, 0)
            .expect("persists");
        let restarted = Revocations::load(&data, &signing(), WORKSPACE, None, 0);
        assert_eq!(restarted.epoch(), 0);
        assert!(
            restarted.is_revoked(&peer(0x11)),
            "a foreign-workspace snapshot is broken, and broken refuses every peer"
        );
    }

    #[test]
    fn the_frame_is_control_only_and_carries_the_signed_snapshot() {
        let (_dir, store) = store("revoke-frame");
        assert!(
            store.frame().is_none(),
            "nothing is delivered before a revoke"
        );
        store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
            .expect("persists");
        let frame: serde_json::Value =
            serde_json::from_str(&store.frame().expect("a frame")).expect("json");
        assert_eq!(frame["id"], 0);
        assert!(frame.get("mcp").is_none(), "a control frame is not a call");
        assert_eq!(frame["revocations"]["revocation_epoch"], 1);
        assert_eq!(
            frame["revocations"]["peers"],
            serde_json::json!([peer(0x11)])
        );
    }

    #[test]
    fn the_file_is_owner_only() {
        let (_dir, store) = store("revoke-mode");
        store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
            .expect("persists");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&store.path)
                .expect("the file")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the snapshot file is owner-only");
        }
    }

    // ---- C5b M1 Step 5: the configured epoch subkey signs the snapshot ----

    const SUBKEY_NOW: u64 = 1_700_000_000_000;

    fn subkey_signing() -> SigningKey {
        SigningKey::from_bytes(&[0x52; 32])
    }

    fn subkey_certificate(epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(
            &signing(),
            epoch,
            &subkey_signing().verifying_key(),
            issued_at_ms,
        )
    }

    fn configured_subkey() -> Subkey {
        Subkey {
            key: subkey_signing(),
            certificate: subkey_certificate(3, SUBKEY_NOW),
            min_epoch: 0,
        }
    }

    #[test]
    fn without_a_subkey_the_file_and_frame_are_the_root_path_unchanged() {
        let (data, store) = store("subkey-absent");
        store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE, None, 0)
            .expect("persists");
        let file: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(data.join(REVOCATIONS_FILE)).expect("reads"))
                .expect("json");
        assert!(
            file.get("subkey").is_none(),
            "no subkey configured: no certificate sibling is written"
        );
        let frame: serde_json::Value =
            serde_json::from_str(&store.frame().expect("a frame")).expect("json");
        assert!(
            frame.get("subkey").is_none(),
            "and no certificate rides the frame"
        );
    }

    #[test]
    fn a_subkey_signed_snapshot_persists_its_certificate_and_reloads_chained() {
        let data = data_dir("subkey-signed");
        let subkey = configured_subkey();
        let store = Revocations::load(&data, &signing(), WORKSPACE, Some(&subkey), SUBKEY_NOW);
        assert_eq!(
            store
                .revoke(
                    &peer(0x11),
                    SUBKEY_NOW,
                    &signing(),
                    WORKSPACE,
                    Some(&subkey),
                    3
                )
                .expect("persists"),
            Some(1)
        );
        assert_eq!(
            store
                .revoke(
                    &peer(0x22),
                    SUBKEY_NOW,
                    &signing(),
                    WORKSPACE,
                    Some(&subkey),
                    3
                )
                .expect("persists"),
            Some(2),
            "the monotonic revocation epoch moves under the subkey exactly as under the root"
        );

        // The signature is the subkey's, not the root's.
        let snapshot = store.snapshot().expect("a snapshot");
        let raw = crate::hex::decode_64(&snapshot.signature).expect("64 bytes");
        let signature = ed25519_dalek::Signature::from_bytes(&raw);
        assert!(
            subkey_signing()
                .verifying_key()
                .verify_strict(snapshot.canonical_message().as_bytes(), &signature)
                .is_ok(),
            "the configured subkey signed"
        );
        assert!(
            signing()
                .verifying_key()
                .verify_strict(snapshot.canonical_message().as_bytes(), &signature)
                .is_err(),
            "and the root did not"
        );

        let file: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(data.join(REVOCATIONS_FILE)).expect("reads"))
                .expect("json");
        assert_eq!(
            file["subkey"]["epoch"], 3,
            "the certificate persisted beside the snapshot"
        );
        let frame: serde_json::Value =
            serde_json::from_str(&store.frame().expect("a frame")).expect("json");
        assert_eq!(
            frame["subkey"]["epoch"], 3,
            "and rides the delivery frame for the device to chain-check"
        );
        assert_eq!(frame["revocations"]["revocation_epoch"], 2);

        // A restart with the subkey configured reloads through the chain...
        let restarted = Revocations::load(&data, &signing(), WORKSPACE, Some(&subkey), SUBKEY_NOW);
        assert_eq!(restarted.epoch(), 2);
        assert!(restarted.is_revoked(&peer(0x11)));
        assert!(restarted.is_revoked(&peer(0x22)));
        // ...and so does a restart without it: the persisted certificate chain-checks to the
        // root anchor on its own, at floor 0.
        let unconfigured = Revocations::load(&data, &signing(), WORKSPACE, None, SUBKEY_NOW);
        assert_eq!(unconfigured.epoch(), 2);
        assert!(unconfigured.is_revoked(&peer(0x22)));
    }

    #[test]
    fn the_certificate_epoch_binds_the_mint_to_the_workspace_epoch() {
        // D1 mint-side binding: the caller passes the workspace grant epoch just bumped, and
        // the certificate must name it (signed_epoch == cert.epoch). The snapshot itself names
        // no grant epoch, so this is the only place the binding can bite.
        let data = data_dir("subkey-epoch-binding");
        let subkey = configured_subkey();
        let store = Revocations::load(&data, &signing(), WORKSPACE, Some(&subkey), SUBKEY_NOW);
        assert_eq!(
            store.revoke(
                &peer(0x11),
                SUBKEY_NOW,
                &signing(),
                WORKSPACE,
                Some(&subkey),
                2
            ),
            Err(ConsoleRevocationError::SubkeyInvalid),
            "a certificate for epoch 3 may not sign at workspace epoch 2"
        );
        assert_eq!(store.epoch(), 0, "nothing was signed");
        assert!(
            !data.join(REVOCATIONS_FILE).exists(),
            "and nothing was persisted: no root fallback wrote the snapshot"
        );
        assert_eq!(
            store
                .revoke(
                    &peer(0x11),
                    SUBKEY_NOW,
                    &signing(),
                    WORKSPACE,
                    Some(&subkey),
                    3
                )
                .expect("the bound epoch signs"),
            Some(1)
        );
    }

    #[test]
    fn a_broken_subkey_chain_is_refused_and_never_falls_back_to_the_root() {
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        let foreign = Subkey {
            key: subkey_signing(),
            certificate: summrise_protocol::sign_subkey(
                &other_root,
                3,
                &subkey_signing().verifying_key(),
                SUBKEY_NOW,
            ),
            min_epoch: 0,
        };
        let mismatched_key = Subkey {
            key: SigningKey::from_bytes(&[0x54; 32]),
            certificate: subkey_certificate(3, SUBKEY_NOW),
            min_epoch: 0,
        };
        let below_floor = Subkey {
            certificate: subkey_certificate(3, SUBKEY_NOW),
            min_epoch: 4,
            ..configured_subkey()
        };
        let cases: [(&str, Subkey, u64); 4] = [
            ("another root's certificate", foreign, SUBKEY_NOW),
            (
                "the certificate names another key",
                mismatched_key,
                SUBKEY_NOW,
            ),
            ("below the configured floor", below_floor, SUBKEY_NOW),
            (
                "expired certificate",
                configured_subkey(),
                SUBKEY_NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
        ];
        for (label, subkey, now_ms) in cases {
            let data = data_dir(&format!("subkey-broken-{label}").replace(' ', "-"));
            let store = Revocations::load(&data, &signing(), WORKSPACE, None, SUBKEY_NOW);
            assert_eq!(
                store.revoke(&peer(0x11), now_ms, &signing(), WORKSPACE, Some(&subkey), 3),
                Err(ConsoleRevocationError::SubkeyInvalid),
                "{label}: refused"
            );
            assert_eq!(store.epoch(), 0, "{label}: nothing signed");
            assert!(
                !data.join(REVOCATIONS_FILE).exists(),
                "{label}: no root-signed fallback reached the disk"
            );
        }
    }

    #[test]
    fn a_tampered_certificate_sibling_makes_the_file_broken() {
        let data = data_dir("subkey-tampered-cert");
        let subkey = configured_subkey();
        let store = Revocations::load(&data, &signing(), WORKSPACE, Some(&subkey), SUBKEY_NOW);
        store
            .revoke(
                &peer(0x11),
                SUBKEY_NOW,
                &signing(),
                WORKSPACE,
                Some(&subkey),
                3,
            )
            .expect("persists");
        let path = data.join(REVOCATIONS_FILE);
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("reads")).expect("json");
        value["subkey"]["signature"] = serde_json::json!("00".repeat(64));
        fs::write(&path, value.to_string()).expect("the tampered file");

        let restarted = Revocations::load(&data, &signing(), WORKSPACE, Some(&subkey), SUBKEY_NOW);
        assert_eq!(restarted.epoch(), 0);
        assert!(
            restarted.is_revoked(&peer(0x11)),
            "a snapshot whose certificate no longer chains is broken, and broken refuses every peer"
        );
        assert_eq!(
            restarted.revoke(
                &peer(0x22),
                SUBKEY_NOW,
                &signing(),
                WORKSPACE,
                Some(&subkey),
                3
            ),
            Err(ConsoleRevocationError::Broken),
            "no epoch is signed over the unreadable one"
        );
    }
}
