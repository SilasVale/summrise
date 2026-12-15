//! The process's one pinned revocation snapshot: its state, the shared instance and its methods.
//!
//! The pin is monotonic by the snapshot's own epoch, persists atomically, and fails closed: an
//! unreadable file refuses every peer rather than reading as an empty set.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ed25519_dalek::VerifyingKey;
use summrise_protocol::revocations::PeerRevocationsV1;
use summrise_protocol::SubkeyCertificate;

use super::store::{read_stored, verify, write_stored, StoredSnapshot};
use super::{enabled, Applied, StoreError, REVOCATIONS_FILE, STORE_VERSION};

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
    pub(crate) fn path(&self) -> &Path {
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
    ///
    /// The trust facts are this process's own (the entry subkey floor flag and the wall
    /// clock), read fresh here; a caller that must name them injects
    /// [`RevocationPin::load_signed`] instead.
    pub(crate) fn load_with(
        &self,
        key: &VerifyingKey,
        workspace: &str,
        enabled: bool,
    ) -> Result<Option<u64>, StoreError> {
        self.load_signed(key, workspace, enabled, process_floor(), process_now())
    }

    /// [`RevocationPin::load_with`] with the subkey trust facts injected.
    ///
    /// `key` is the pinned root. When the stored wrapper carries a certificate, it
    /// chain-checks against `key` at the `min_epoch` floor (the process floor:
    /// `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH` and the persisted learned floor in production) and
    /// the snapshot's signature is checked with the chained subkey; `now_ms` is the verifier's
    /// clock for certificate expiry. A stored wrapper without a certificate is the root path,
    /// byte-identical to before. Everything else — corrupt is a refusal, never an empty set;
    /// rollback reaches only the unreadable mark — is [`RevocationPin::load_with`]'s.
    pub(crate) fn load_signed(
        &self,
        key: &VerifyingKey,
        workspace: &str,
        enabled: bool,
        min_epoch: u64,
        now_ms: u64,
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
        if let Err(error) = verify(
            &stored.revocations,
            key,
            stored.subkey.as_ref(),
            min_epoch,
            workspace,
            now_ms,
        ) {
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
    #[allow(dead_code)] // the root-path entry point: production frames carry `apply_signed`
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
    ///
    /// No certificate: the root path, exactly as before.
    #[allow(dead_code)] // the tests inject the rollback decision here; production frames call `apply_signed`
    pub(crate) fn apply_with(
        &self,
        snapshot: &PeerRevocationsV1,
        key: &VerifyingKey,
        workspace: &str,
        now_ms: u64,
        enabled: bool,
    ) -> Result<Applied, StoreError> {
        self.apply_signed(snapshot, key, workspace, now_ms, enabled, None, 0)
    }

    /// [`RevocationPin::apply_with`] with the signing certificate injected.
    ///
    /// `key` is the pinned root; `certificate` is the frame's subkey member when a subkey
    /// signed the snapshot. The certificate chain-checks against `key` at the `min_epoch`
    /// floor (verified against its own epoch — D1 trivial equality, see the store's
    /// `verify`) and is persisted beside the snapshot so a restart re-verifies the chain
    /// from the file alone. Present-but-broken refuses and writes nothing: no silent root
    /// fallback. Monotonic replacement is unchanged.
    // Each argument is a distinct input of the decision (snapshot, anchor, workspace, clock,
    // gate, carriage, epoch floor); a struct would only relocate the list.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_signed(
        &self,
        snapshot: &PeerRevocationsV1,
        key: &VerifyingKey,
        workspace: &str,
        now_ms: u64,
        enabled: bool,
        certificate: Option<&SubkeyCertificate>,
        min_epoch: u64,
    ) -> Result<Applied, StoreError> {
        if !enabled {
            return Ok(Applied::Disabled);
        }
        verify(snapshot, key, certificate, min_epoch, workspace, now_ms)?;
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
            subkey: certificate.cloned(),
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

/// This process's revocation subkey floor: the process floor, read fresh.
///
/// The same lever every other duty reads ([`crate::node::process_min_epoch`]): the deployment
/// flag and the persisted floor, whichever is higher. Raising it is how a compromised subkey
/// epoch is retired on this device without a re-pin; a malformed deployment value revokes
/// nothing, exactly as at the entry door.
fn process_floor() -> u64 {
    crate::node::process_min_epoch()
}

/// This process's clock for a stored certificate's expiry check.
fn process_now() -> u64 {
    crate::http::now_ms().max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_revocation_pin_reads_the_process_floor() {
        let _guard = crate::node::process_floor_for_test(9);
        assert_eq!(
            process_floor(),
            9,
            "the revocation pin reads the process floor, including the persisted one"
        );
    }
}
