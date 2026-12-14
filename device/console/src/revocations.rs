//! The console's signed peer-revocation snapshot.
//!
//! When an operator removes a device, its mesh peer id is appended to the workspace's revocation
//! set and the snapshot's own `revocation_epoch` is bumped. The snapshot is signed by the console
//! grant key (the one key every device already pins) and delivered on the control-only frame path;
//! brokers and relays never see it.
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

/// The file the signed snapshot lives in, under the console's data directory.
pub(crate) const REVOCATIONS_FILE: &str = "peer-revocations.json";

/// Why the console could not append a revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleRevocationError {
    /// The stored file does not verify as this console's snapshot: appending would fork or lower
    /// the epoch, so nothing is written.
    Broken,
    /// The snapshot could not be serialized or persisted.
    Io,
}

impl std::fmt::Display for ConsoleRevocationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            ConsoleRevocationError::Broken => "the stored peer revocation snapshot does not verify",
            ConsoleRevocationError::Io => "the peer revocation snapshot could not be written",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ConsoleRevocationError {}

#[derive(Debug, Default)]
struct State {
    snapshot: Option<PeerRevocationsV1>,
    /// Set when the file exists but does not verify: the epoch it held is unknown, so no append
    /// may guess a lower one.
    broken: bool,
}

/// The workspace's revocation set and its monotonic epoch, persisted signed.
pub(crate) struct Revocations {
    path: PathBuf,
    state: Mutex<State>,
}

impl Revocations {
    /// Load the persisted snapshot, re-verifying its signature and workspace.
    ///
    /// A corrupt or unverifiable file is not an empty set: it is logged, kept on disk, and marks
    /// the store broken so no lower epoch can be signed over it.
    pub(crate) fn load(data: &Path, key: &SigningKey, workspace: &str) -> Revocations {
        let path = data.join(REVOCATIONS_FILE);
        let mut state = State::default();
        match read_snapshot(&path) {
            Ok(Some(snapshot)) => match verify(&snapshot, &key.verifying_key(), workspace) {
                Ok(()) => state.snapshot = Some(snapshot),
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

    /// The current signed snapshot, copied out.
    #[allow(dead_code)] // read by the tests and a future operator view
    pub(crate) fn snapshot(&self) -> Option<PeerRevocationsV1> {
        self.lock().snapshot.clone()
    }

    /// The current epoch; `0` means nothing was ever revoked.
    pub(crate) fn epoch(&self) -> u64 {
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
    pub(crate) fn is_revoked(&self, peer: &str) -> bool {
        let state = self.lock();
        state.broken
            || state
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.is_revoked(peer))
    }

    /// The control-only frame carrying the current snapshot, when there is one.
    pub(crate) fn frame(&self) -> Option<String> {
        let snapshot = self.lock().snapshot.clone()?;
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
            subkey: None,
        })
        .ok()
    }

    /// Append `peer` and bump the epoch, or answer `Ok(None)` when it is already revoked.
    ///
    /// The file is written before the in-memory snapshot moves: a revocation the console cannot
    /// persist must not be delivered as if the next restart would remember it.
    pub(crate) fn revoke(
        &self,
        peer: &str,
        now_ms: u64,
        key: &SigningKey,
        workspace: &str,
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
        signed.signature =
            crate::hex::encode(&key.sign(signed.canonical_message().as_bytes()).to_bytes());
        crate::store::write_json_atomic_without_backup(&self.path, &signed)
            .map_err(|_| ConsoleRevocationError::Io)?;
        state.snapshot = Some(signed);
        Ok(Some(epoch))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Verify the signature first, then the workspace: nothing is believed before the bytes.
fn verify(
    snapshot: &PeerRevocationsV1,
    key: &VerifyingKey,
    workspace: &str,
) -> Result<(), &'static str> {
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

/// Read the stored snapshot; `None` when the file is absent.
fn read_snapshot(path: &Path) -> Result<Option<PeerRevocationsV1>, &'static str> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("the file could not be read"),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|_| "the file is not a PeerRevocations v1")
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
        let store = Revocations::load(&data, &signing(), WORKSPACE);
        (data, store)
    }

    #[test]
    fn a_revoke_appends_once_and_bumps_the_epoch() {
        let (_dir, store) = store("revoke-once");
        assert_eq!(store.epoch(), 0);
        let first = store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE)
            .expect("persists");
        assert_eq!(first, Some(1));
        assert!(store.is_revoked(&peer(0x11)));
        assert_eq!(store.epoch(), 1);
        let again = store
            .revoke(&peer(0x11), 2, &signing(), WORKSPACE)
            .expect("idempotent");
        assert_eq!(again, None, "an already-revoked peer is not appended twice");
        assert_eq!(store.epoch(), 1, "and the epoch does not move");
    }

    #[test]
    fn a_restart_reloads_the_epoch_and_the_set() {
        let data = data_dir("revoke-restart");
        {
            let store = Revocations::load(&data, &signing(), WORKSPACE);
            store
                .revoke(&peer(0x11), 1, &signing(), WORKSPACE)
                .expect("persists");
            store
                .revoke(&peer(0x22), 2, &signing(), WORKSPACE)
                .expect("persists");
        }
        let restarted = Revocations::load(&data, &signing(), WORKSPACE);
        assert_eq!(restarted.epoch(), 2);
        assert!(restarted.is_revoked(&peer(0x11)));
        assert!(restarted.is_revoked(&peer(0x22)));
    }

    #[test]
    fn a_tampered_file_is_broken_and_never_overwritten() {
        let data = data_dir("revoke-tampered");
        let store = Revocations::load(&data, &signing(), WORKSPACE);
        store
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE)
            .expect("persists");
        let path = data.join(REVOCATIONS_FILE);
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("reads")).expect("json");
        value["peers"] = serde_json::json!([peer(0x22)]);
        fs::write(&path, value.to_string()).expect("the tampered file");

        let restarted = Revocations::load(&data, &signing(), WORKSPACE);
        assert_eq!(restarted.epoch(), 0);
        assert!(
            restarted.is_revoked(&peer(0x22)),
            "a broken snapshot refuses every peer rather than reading as an empty set"
        );
        assert_eq!(
            restarted.revoke(&peer(0x33), 2, &signing(), WORKSPACE),
            Err(ConsoleRevocationError::Broken),
            "no lower epoch is signed over an unreadable one"
        );
    }

    #[test]
    fn a_snapshot_for_another_workspace_is_broken() {
        let data = data_dir("revoke-workspace");
        let other = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
        let store = Revocations::load(&data, &signing(), other);
        store
            .revoke(&peer(0x11), 1, &signing(), other)
            .expect("persists");
        let restarted = Revocations::load(&data, &signing(), WORKSPACE);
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
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE)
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
            .revoke(&peer(0x11), 1, &signing(), WORKSPACE)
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
}
