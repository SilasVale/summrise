//! The service directory: what each device says it offers, bounded and in memory.
//!
//! A device registers its service names when its channel opens; the page resolves a name through
//! this directory instead of guessing from the device list (design §8 A3/A4). The directory is not
//! persisted: a device re-registers on every connect, so a console restart costs one reconnect,
//! not a stale row nobody can retract.
//!
//! Storage is bounded twice - per device and in total - because registration is device-driven:
//! a device that registers in a loop must hit a ceiling, not grow the console's memory without
//! bound. A registration is all-or-nothing: a batch that would pass either ceiling changes
//! nothing, so a caller never sees half of its names registered.
//!
//! A row exists only while it holds at least one name, so the number of device rows is bounded by
//! the total cap as well.

use std::collections::{BTreeMap, BTreeSet};

use summrise_protocol::ServiceName;

use crate::workspace::WorkspaceId;

mod reads;
mod registration;
mod resolution;

/// The in-memory directory: a per-(workspace, device) set of names, and the total it counts to.
///
/// Rows are keyed by the owning workspace as well as the device id, so two workspaces may hold the
/// same device id - or the same service name - without either ever resolving the other's row. A
/// lookup always names its workspace; the directory has no "any workspace" read.
#[derive(Debug, Default)]
pub(crate) struct ServiceDirectory {
    /// Keyed by `(workspace hex, device id)`, the same owner-first key the device registry uses.
    /// Sorted so `list` is deterministic and a lookup is a set probe.
    by_device: BTreeMap<(String, String), BTreeSet<ServiceName>>,
    /// Every registered name, over all devices; kept so the total cap is a constant-time check.
    total: usize,
}

// The cap is read only by the channels registration test; the directory's own code uses the
// constant directly in `registration.rs`.
#[cfg(test)]
pub(crate) use registration::MAX_SERVICES_PER_DEVICE;
pub(crate) use resolution::D2dResolution;

impl ServiceDirectory {
    /// An empty directory.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The row key for one device in one workspace.
    fn key(workspace: &WorkspaceId, device_id: &str) -> (String, String) {
        (workspace.as_hex(), device_id.to_owned())
    }
}
