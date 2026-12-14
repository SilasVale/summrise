//! The recorded workspace changes: the policy and mesh-record change receipts, the errors a
//! refused change returns, and the audit-row writer for ACL and share changes. Extracted from
//! `workspace.rs`; the mutations themselves live in `members` and their persistence in `store`.

use crate::audit::Audit;

use super::{WorkspaceId, WorkspacePolicy};

/// One recorded profile change, with everything the audit row names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PolicyChange {
    pub(crate) actor: &'static str,
    pub(crate) workspace: WorkspaceId,
    pub(crate) from: WorkspacePolicy,
    pub(crate) to: WorkspacePolicy,
}

impl PolicyChange {
    /// The audit `detail`: the old and new profile, plus the grant count the change left behind.
    pub(crate) fn detail(&self, grants: usize) -> String {
        format!(
            "workspace_policy {} -> {}; grants={grants}",
            self.from.as_str(),
            self.to.as_str()
        )
    }
}

/// Why a policy change was refused.
#[derive(Debug)]
pub(crate) enum PolicyError {
    /// The caller is not an admin of this workspace.
    NotAdmin,
    /// The new profile could not be persisted, so it is not in force.
    Persist(std::io::Error),
}

/// One audit row for a workspace ACL or share change.
///
/// The actor is the verified role, the device and service are this workspace's own, and no peer
/// workspace id is ever written: the row is the operator's record of a local change, not a
/// description of the foreign workspace it names elsewhere.
pub(super) async fn record_service_change(
    audit: &Audit,
    now_ms: u64,
    kind: &'static str,
    device_id: &str,
    service: &str,
    detail: &str,
    actor: &'static str,
) {
    audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind,
            device_id: Some(device_id),
            status: 200,
            detail: Some(detail),
            tool: Some(service),
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: Some(actor),
        })
        .await;
}

/// One recorded mesh record change, with everything the audit row names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MeshChange {
    pub(crate) actor: &'static str,
    pub(crate) workspace: WorkspaceId,
    /// The broker origin the change left in force, or the one a clear removed.
    pub(crate) broker: String,
    /// The pins the change names: the new count on a set, the removed count on a clear.
    pub(crate) pins: usize,
    /// Whether this was a clear rather than a set.
    pub(crate) cleared: bool,
}

impl MeshChange {
    /// The audit `detail`: the workspace and broker origin are named and the pins are a count -
    /// a pin is public, but it is not written to the audit either.
    pub(crate) fn detail(&self) -> String {
        format!(
            "workspace_mesh {}; workspace={}; broker={}; pins={}",
            if self.cleared { "cleared" } else { "set" },
            self.workspace.as_hex(),
            self.broker,
            self.pins
        )
    }
}

/// Why a mesh record change was refused.
#[derive(Debug)]
pub(crate) enum MeshRecordError {
    /// The caller is not an admin of this workspace.
    NotAdmin,
    /// The record is not one the mesh policy accepts; the code is the refusal's wire name.
    Invalid(&'static str),
    /// The record could not be persisted, so it is not in force.
    Persist(std::io::Error),
}
