//! The workspace and epoch floor a verified enrollment credential pins: the pin
//! itself and the typed refusal a fact gets when it cannot be reconciled with it.
//!
//! Split from `node.rs` by cluster.

use std::fmt;

/// The workspace and epoch floor a verified enrollment credential pins on this device.
///
/// P3-2 learns this from the signed credential and only holds it; later slices raise the epoch
/// from signed facts and check claims against it. The pin is monotonic: a different workspace is
/// never adopted and a lower epoch never lowers it. Both refusals are fieldless typed codes, so no
/// id reaches a caller-facing answer.
///
/// C4-5: an epoch learned when the credential was issued is a **floor, not a confirmation**. Only
/// a signed fact (a control frame, or a credential whose epoch is strictly higher) proves the pin
/// is current; until one arrives, an equal-epoch credential is refused, because a device that was
/// offline during a bump cannot tell an equal epoch from a stale one. `confirmed_at_ms` is the
/// device-clock instant of that proof; the pin's persisted form ([`PersistedPin`]) carries it
/// across a restart, where the boot merges it back monotonically instead of forgetting it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspacePin {
    // pub(super): the sibling epoch cluster mutates the pin it raises/confirms;
    // outside the node module tree the accessors above are the only view.
    pub(super) workspace: String,
    pub(super) grant_epoch: u64,
    pub(super) confirmed_at_ms: Option<u64>,
}

/// The persisted form of a workspace pin: what a restart reads back from the pin file.
///
/// It is the pure shape only; reading and writing the file live in the pin-file cluster. The
/// workspace and grant epoch are the same floor [`WorkspacePin`] carries, `confirmed_at_ms` is the
/// confirmation instant (absent while the pin is only a floor), and `updated_at_ms` is when the
/// persisted form was last written, which the in-memory pin itself does not need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PersistedPin {
    pub(crate) workspace: String,
    pub(crate) grant_epoch: u64,
    pub(crate) confirmed_at_ms: Option<u64>,
    pub(crate) updated_at_ms: u64,
}

/// Why a fact could not be reconciled with the pinned workspace and epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinMismatch {
    /// The fact names a different workspace; a pin is never adopted from a stranger.
    Workspace,
    /// The fact's epoch is below the pin.
    Stale,
}

impl fmt::Display for PinMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Workspace => "the fact names another workspace",
            Self::Stale => "the fact predates the pinned epoch",
        })
    }
}

impl std::error::Error for PinMismatch {}

impl WorkspacePin {
    /// Pin the validated workspace and epoch of a v1 credential.
    pub(crate) fn from_credential(workspace: &str, grant_epoch: u64) -> Self {
        Self {
            workspace: workspace.to_owned(),
            grant_epoch,
            confirmed_at_ms: None,
        }
    }

    /// This pin in its persisted form, stamped with the instant the file was written.
    ///
    /// The stamp is the caller's: a restart that writes a merged pin stamps it with the boot
    /// instant, and a write that moved nothing never calls this at all.
    pub(crate) fn to_persisted(&self, updated_at_ms: u64) -> PersistedPin {
        PersistedPin {
            workspace: self.workspace.clone(),
            grant_epoch: self.grant_epoch,
            confirmed_at_ms: self.confirmed_at_ms,
            updated_at_ms,
        }
    }

    /// The in-memory pin a persisted form restores.
    ///
    /// `updated_at_ms` describes the file, not the pin: the boot comparator reads it from the
    /// persisted form, and the restored pin keeps only the floor and its confirmation.
    pub(crate) fn from_persisted(persisted: PersistedPin) -> Self {
        Self {
            workspace: persisted.workspace,
            grant_epoch: persisted.grant_epoch,
            confirmed_at_ms: persisted.confirmed_at_ms,
        }
    }

    /// Merge a learned pin into this one monotonically; `true` only when this pin changed.
    ///
    /// The same rule serves both a restart (the credential seeded, the pin file learned) and a
    /// channel reconnection (the boot's pin, the credential learned again):
    /// - a different workspace is never adopted and changes nothing;
    /// - a higher learned epoch raises the floor and **adopts the learned confirmation state**
    ///   (typically `None`: an unconfirmed higher credential must not inherit an older epoch's
    ///   confirmation, or the equal-epoch `Unconfirmed` refusal would be bypassed);
    /// - an equal epoch keeps whichever confirmation instant is later, never lowering it;
    /// - a lower learned epoch never lowers the pin.
    pub(crate) fn merge_learned(&mut self, learned: &WorkspacePin) -> bool {
        if learned.workspace != self.workspace {
            return false;
        }
        match learned.grant_epoch.cmp(&self.grant_epoch) {
            std::cmp::Ordering::Greater => {
                self.grant_epoch = learned.grant_epoch;
                self.confirmed_at_ms = learned.confirmed_at_ms;
                true
            }
            std::cmp::Ordering::Equal => {
                let later = self.confirmed_at_ms.max(learned.confirmed_at_ms);
                let changed = later != self.confirmed_at_ms;
                self.confirmed_at_ms = later;
                changed
            }
            std::cmp::Ordering::Less => false,
        }
    }

    /// The pinned workspace hex.
    pub(crate) fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The pinned epoch floor.
    pub(crate) fn grant_epoch(&self) -> u64 {
        self.grant_epoch
    }

    /// When a signed fact last proved this pin current, on the device's clock; `None` is a floor.
    pub(crate) fn confirmed_at_ms(&self) -> Option<u64> {
        self.confirmed_at_ms
    }

    /// Whether a signed fact has proved this pin current.
    pub(crate) fn is_confirmed(&self) -> bool {
        self.confirmed_at_ms.is_some()
    }

    /// Whether a signed fact may be admitted, and whether it raises the floor.
    pub(crate) fn admits(&self, workspace: &str, grant_epoch: u64) -> Result<(), PinMismatch> {
        if workspace != self.workspace {
            return Err(PinMismatch::Workspace);
        }
        if grant_epoch < self.grant_epoch {
            return Err(PinMismatch::Stale);
        }
        Ok(())
    }
}
