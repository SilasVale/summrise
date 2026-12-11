//! The device's pinned peer-revocation snapshot.
//!
//! The console signs a *full* snapshot of revoked peer ids with the one grant key this device
//! already pins ([`PeerRevocationsV1`]). This module is the device's half: it verifies the
//! signature and the pinned workspace, keeps the snapshot monotonic by its own
//! `revocation_epoch`, and persists it atomically so a revoked peer stays refused after an
//! offline restart.
//!
//! **The file is the pin.** It is re-verified on every load: a corrupt or unverifiable file is a
//! typed refusal, never an empty set - an empty set would silently un-revoke everyone. The
//! `issued_at_ms` is carried but never trusted for freshness; only a strictly higher epoch
//! replaces a stored snapshot.
//!
//! **A control frame is not a call.** Applying a snapshot writes no audit row and no journal row;
//! the refusals it causes are audited by the one admission pass that reads it, not here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use summrise_mesh::keys::hex_decode;
use summrise_protocol::revocations::{PeerRevocationsV1, RevocationsError};

/// The file the pinned snapshot lives in, under the device's data directory.
pub(crate) const REVOCATIONS_FILE: &str = "peer-revocations.json";

/// The wrapper's own version. An unknown one is refused whole, like every other versioned shape.
const STORE_VERSION: u8 = 1;

/// The documented rollback. `0` makes the device ignore revocation frames and lets an
/// unreadable pin open; a healthy verified pin still refuses its list. The file is kept.
const ROLLBACK_ENV: &str = "SUMMRISE_C2_REVOCATIONS";

/// Whether this build applies revocation frames: on unless the operator sets `0`.
pub(crate) fn enabled() -> bool {
    enabled_from(std::env::var(ROLLBACK_ENV).ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0"))
}

/// Why a snapshot was not applied or a file not loaded. Closed and fieldless: no variant carries a
/// peer id, a workspace or a signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    /// The wire body is not a valid v1 snapshot.
    Wire(RevocationsError),
    /// The signature is not the pinned console key's over the canonical message.
    BadSignature,
    /// The snapshot is authentic but names another workspace than the pinned one.
    WorkspaceMismatch,
    /// The stored file is not the wrapper this build wrote, or its body does not verify.
    MalformedFile,
    /// The file could not be read or written.
    Io,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            StoreError::Wire(error) => return write!(f, "{error}"),
            StoreError::BadSignature => "the revocation snapshot is not signed by the console key",
            StoreError::WorkspaceMismatch => "the revocation snapshot names another workspace",
            StoreError::MalformedFile => "the stored revocation snapshot is not readable",
            StoreError::Io => "the revocation file could not be read or written",
        };
        f.write_str(message)
    }
}

impl std::error::Error for StoreError {}

/// What applying one snapshot did to the pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    /// A strictly higher epoch replaced the pin and was persisted.
    Replaced,
    /// The same epoch and the same set: nothing changed.
    Unchanged,
    /// The same epoch with a different set: ignored, never merged.
    EqualEpochIgnored,
    /// The epoch is below the pin: it can never lower it.
    Stale,
    /// `SUMMRISE_C2_REVOCATIONS=0`: the frame is ignored and the file is kept.
    Disabled,
}

/// The wrapper a pinned snapshot is stored in.
#[derive(Debug, Serialize, Deserialize)]
struct StoredSnapshot {
    v: u8,
    received_at_ms: u64,
    revocations: PeerRevocationsV1,
}

#[derive(Clone, Debug)]
struct Pinned {
    snapshot: PeerRevocationsV1,
    /// When the snapshot was received, kept in memory only so a future status line can name it:
    /// freshness is decided by the epoch, never by this clock.
    #[allow(dead_code)]
    received_at_ms: u64,
}

/// The process's one pinned revocation snapshot, persisted under the device's data directory.
pub(crate) struct RevocationPin {
    path: PathBuf,
    pinned: Mutex<Option<Pinned>>,
    /// Set when a stored file was present but did not verify: the pin is unreadable, so every
    /// peer is refused (fail closed) rather than the snapshot silently reading as an empty set.
    /// Cleared when a verified snapshot is loaded or applied.
    unreadable: std::sync::atomic::AtomicBool,
}

/// The one pin per data directory, process-wide: the server and the browser entry door dial
/// through the same instance, keyed by the data path so concurrently constructed test servers
/// on distinct directories keep distinct pins.
static SHARED_PINS: std::sync::OnceLock<
    Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<RevocationPin>>>,
> = std::sync::OnceLock::new();

/// The shared pin over `<data>/peer-revocations.json`, creating it on first use.
pub(crate) fn shared(data: &Path) -> std::sync::Arc<RevocationPin> {
    let pins = SHARED_PINS.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut pins = pins.lock().unwrap_or_else(|poison| poison.into_inner());
    pins.entry(data.to_path_buf())
        .or_insert_with(|| std::sync::Arc::new(RevocationPin::new(data)))
        .clone()
}

impl RevocationPin {
    /// A pin over `<data>/peer-revocations.json`, with nothing loaded yet.
    pub(crate) fn new(data: &Path) -> RevocationPin {
        RevocationPin {
            path: data.join(REVOCATIONS_FILE),
            pinned: Mutex::new(None),
            unreadable: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The file this pin persists to.
    #[cfg(test)]
    fn path(&self) -> &Path {
        &self.path
    }

    /// Fail closed on a pin file this boot cannot verify: mark unreadable when a file is
    /// present on disk, whatever its contents.
    ///
    /// The unconditional startup order calls this before any spawn, so a device that pinned
    /// once and then lost its key or workspace pin (or its console link) refuses every peer
    /// instead of silently reading the stored snapshot as an empty set. A verified `load`
    /// afterwards still installs the snapshot and clears the mark. Presence is decided by
    /// `fs::metadata`, never `Path::exists()`: a permission error must mark, not read as
    /// absent. NotFound alone leaves the pin untouched, so a device that never pinned keeps
    /// today's semantics. Contents are never parsed or trusted here.
    pub(crate) fn mark_unreadable_if_file_present(&self) {
        match fs::metadata(&self.path) {
            Ok(_) => {
                self.unreadable
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                self.unreadable
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    /// Re-read and re-verify the stored snapshot. `None` means no file (today's state).
    ///
    /// A corrupt, unverifiable or foreign-workspace file is an error and the pin stays as it was:
    /// an unreadable pin is never an empty one.
    pub(crate) fn load(
        &self,
        key: &VerifyingKey,
        workspace: &str,
    ) -> Result<Option<u64>, StoreError> {
        self.load_with(key, workspace, enabled())
    }

    /// [`RevocationPin::load`] with the rollback decision injected, so a test never reads
    /// the process environment (which is read fresh on every call and has no snapshot).
    ///
    /// Under rollback (`enabled == false`) the file is still read and verified exactly as
    /// enabled: a verified snapshot installs and clears unreadable, an unverifiable one
    /// returns the same error but does not set unreadable. That is the whole of the
    /// rollback's reach on the load side: it opens an unreadable pin, it never un-installs
    /// a healthy list.
    pub(crate) fn load_with(
        &self,
        key: &VerifyingKey,
        workspace: &str,
        enabled: bool,
    ) -> Result<Option<u64>, StoreError> {
        let stored = match read_stored(&self.path) {
            Ok(stored) => stored,
            Err(error) => {
                if enabled {
                    self.unreadable
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                return Err(error);
            }
        };
        let Some(stored) = stored else {
            return Ok(None);
        };
        if let Err(error) = verify(&stored.revocations, key, workspace) {
            if enabled {
                self.unreadable
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            return Err(error);
        }
        self.unreadable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let epoch = stored.revocations.revocation_epoch;
        let mut pinned = self.lock();
        let replace = pinned
            .as_ref()
            .is_none_or(|current| epoch > current.snapshot.revocation_epoch);
        if replace {
            *pinned = Some(Pinned {
                snapshot: stored.revocations,
                received_at_ms: stored.received_at_ms,
            });
        }
        Ok(Some(epoch))
    }

    /// Verify one signed snapshot and replace the pin only on a strictly higher epoch.
    ///
    /// The file is written before the in-memory pin moves: a pin that cannot be persisted must not
    /// be enforced until the next restart, or a revoked peer would be admitted again after one.
    pub(crate) fn apply(
        &self,
        snapshot: &PeerRevocationsV1,
        key: &VerifyingKey,
        workspace: &str,
        now_ms: u64,
    ) -> Result<Applied, StoreError> {
        self.apply_with(snapshot, key, workspace, now_ms, enabled())
    }

    /// [`RevocationPin::apply`] with the rollback decision injected.
    ///
    /// Disabled stays an early return under every ruling: the frame is not verified, not
    /// written and does not clear unreadable. Rollback therefore rescues an unreadable pin
    /// at the read side only; it is never a channel for new snapshots to land.
    pub(crate) fn apply_with(
        &self,
        snapshot: &PeerRevocationsV1,
        key: &VerifyingKey,
        workspace: &str,
        now_ms: u64,
        enabled: bool,
    ) -> Result<Applied, StoreError> {
        if !enabled {
            return Ok(Applied::Disabled);
        }
        verify(snapshot, key, workspace)?;
        let mut pinned = self.lock();
        if let Some(current) = pinned.as_ref() {
            if snapshot.revocation_epoch < current.snapshot.revocation_epoch {
                return Ok(Applied::Stale);
            }
            if snapshot.revocation_epoch == current.snapshot.revocation_epoch {
                return Ok(if current.snapshot.peers == snapshot.peers {
                    Applied::Unchanged
                } else {
                    Applied::EqualEpochIgnored
                });
            }
        }
        let stored = StoredSnapshot {
            v: STORE_VERSION,
            received_at_ms: now_ms,
            revocations: snapshot.clone(),
        };
        write_stored(&self.path, &stored)?;
        *pinned = Some(Pinned {
            snapshot: snapshot.clone(),
            received_at_ms: now_ms,
        });
        self.unreadable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(Applied::Replaced)
    }

    /// Whether `peer` is in the pinned snapshot.
    ///
    /// An unreadable stored file refuses every peer: the snapshot's contents are unknown, and
    /// trusting an empty reading of them would un-revoke everyone after a corrupt restart.
    pub(crate) fn is_revoked(&self, peer: &str) -> bool {
        self.is_revoked_with(peer, enabled())
    }

    /// [`RevocationPin::is_revoked`] with the rollback decision injected.
    ///
    /// Under rollback the unreadable branch is skipped and the installed list is still
    /// consulted: only the unreadable cell opens, a healthy pin refuses exactly its list.
    /// With no key ever loaded the list is empty, so a marked pin under rollback reads
    /// open through this branch rather than through any signature check.
    pub(crate) fn is_revoked_with(&self, peer: &str, enabled: bool) -> bool {
        if enabled && self.unreadable.load(std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        self.lock()
            .as_ref()
            .is_some_and(|pinned| pinned.snapshot.is_revoked(peer))
    }

    /// The pinned epoch, when a snapshot is loaded.
    #[allow(dead_code)] // read by the status advert and the tests
    pub(crate) fn epoch(&self) -> Option<u64> {
        self.lock()
            .as_ref()
            .map(|pinned| pinned.snapshot.revocation_epoch)
    }

    /// The pinned snapshot, copied out so a check never holds the lock.
    #[allow(dead_code)] // read by the status advert and the tests
    pub(crate) fn snapshot(&self) -> Option<PeerRevocationsV1> {
        self.lock().as_ref().map(|pinned| pinned.snapshot.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Pinned>> {
        self.pinned
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Verify the signature first, then the workspace: nothing in the body is believed before the
/// bytes are the pinned key's.
fn verify(
    snapshot: &PeerRevocationsV1,
    key: &VerifyingKey,
    workspace: &str,
) -> Result<(), StoreError> {
    let raw = hex_decode(&snapshot.signature).map_err(|_| StoreError::BadSignature)?;
    let raw: [u8; 64] = raw.try_into().map_err(|_| StoreError::BadSignature)?;
    key.verify_strict(
        snapshot.canonical_message().as_bytes(),
        &Signature::from_bytes(&raw),
    )
    .map_err(|_| StoreError::BadSignature)?;
    if snapshot.workspace != workspace {
        return Err(StoreError::WorkspaceMismatch);
    }
    Ok(())
}

/// Read the wrapper, refusing an unknown version or a body that is not a valid v1 whole.
fn read_stored(path: &Path) -> Result<Option<StoredSnapshot>, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StoreError::Io),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| StoreError::MalformedFile)?;
    let object = value.as_object().ok_or(StoreError::MalformedFile)?;
    if object.get("v").and_then(serde_json::Value::as_u64) != Some(u64::from(STORE_VERSION)) {
        return Err(StoreError::MalformedFile);
    }
    let received_at_ms = object
        .get("received_at_ms")
        .and_then(serde_json::Value::as_u64)
        .ok_or(StoreError::MalformedFile)?;
    let revocations = object
        .get("revocations")
        .ok_or(StoreError::MalformedFile)
        .and_then(|body| PeerRevocationsV1::from_value(body).map_err(StoreError::Wire))?;
    Ok(Some(StoredSnapshot {
        v: STORE_VERSION,
        received_at_ms,
        revocations,
    }))
}

/// Write the wrapper atomically: a sibling temporary file, then one rename over the target.
///
/// The file is owner-only (0600 on Unix): it names peers, which is not a secret, but it is the
/// device's control state and the same rule the identity file follows.
fn write_stored(path: &Path, stored: &StoredSnapshot) -> Result<(), StoreError> {
    let text = serde_json::to_vec(stored).map_err(|_| StoreError::Io)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| StoreError::Io)?;
    }
    let temporary = path.with_extension("json.tmp");
    let result = (|| -> std::io::Result<()> {
        fs::write(&temporary, &text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(StoreError::Io);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn the_rollback_flag_is_on_unless_the_operator_sets_zero() {
        assert!(enabled_from(None));
        assert!(enabled_from(Some("1")));
        assert!(!enabled_from(Some("0")), "only the literal 0 is off");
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
}
