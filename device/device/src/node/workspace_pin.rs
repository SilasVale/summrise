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
/// device-clock instant of that proof and lives in memory only: a restart re-seeds the pin from the
/// enrollment credential and forgets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspacePin {
    // pub(super): the sibling epoch cluster mutates the pin it raises/confirms;
    // outside the node module tree the accessors above are the only view.
    pub(super) workspace: String,
    pub(super) grant_epoch: u64,
    pub(super) confirmed_at_ms: Option<u64>,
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
