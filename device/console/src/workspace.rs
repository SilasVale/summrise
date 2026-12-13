//! The single operator's local workspace identity.
//!
//! Everything the console serves belongs to one persisted workspace id. A request's `Principal`
//! carries the id derived from its verified credential, and `owns` is the one check every server
//! entry will use before naming a device, code, token, capture, stream, audit row or MCP target.
//!
//! The id is sixteen bytes from the same OS CSPRNG that mints sessions, codes and device tokens —
//! not an email, a hostname or a self-reported claim. It is written once to `<data>/workspace.json`
//! with no backup (a backup would keep a signed-out identity alive) and is adopted by every server
//! entry from then on.

/// The one file that holds the local workspace id.
const WORKSPACE_FILE: &str = "workspace.json";

pub(crate) mod model;

pub(crate) mod store;

pub(crate) mod principal;

pub(crate) mod members;

pub(crate) mod changes;

pub(crate) mod roster;

/// The workspace data model, re-exported so existing `workspace::` paths are unchanged.
pub(crate) use model::{
    permits_call, Member, PrincipalId, ServiceGrant, Share, StoredMesh, WorkspaceId,
    WorkspacePolicy,
};
use model::{StoredShare, StoredWorkspace};
use store::{persist, record_mesh_change};
/// The `Workspace` aggregate and its persistence, re-exported so `workspace::` paths are
/// unchanged.
pub(crate) use store::{MeshTrust, Workspace};

/// The principal and role cluster, re-exported so `workspace::` paths are unchanged.
pub(crate) use principal::{owns, Principal, Role};

use changes::record_service_change;
/// The recorded-change cluster, re-exported so `workspace::` paths are unchanged.
pub(crate) use changes::{MeshChange, MeshRecordError, PolicyChange, PolicyError};

/// The member roster cluster, re-exported so `workspace::` paths are unchanged.
pub(crate) use roster::{
    MemberError, WS_AUDIT_DENIED, WS_CAPTURE_DENIED, WS_CODE_DENIED, WS_DEVICE_DENIED,
    WS_MCP_DENIED, WS_STREAM_DENIED, WS_TOKEN_DENIED,
};

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use crate::audit::Audit;

    use std::fs;
    use std::path::PathBuf;

    pub(super) fn tempdir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("summrise-ws-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn an_explicit_profile_wins_over_the_principal_default() {
        let mut workspace = Workspace::fixture(1);
        assert_eq!(
            workspace.effective_policy(),
            WorkspacePolicy::Open,
            "one principal defaults to open"
        );
        workspace.principals = 2;
        assert_eq!(
            workspace.effective_policy(),
            WorkspacePolicy::Strict,
            "two principals default to strict"
        );
        workspace.policy = Some(WorkspacePolicy::Open);
        assert_eq!(
            workspace.effective_policy(),
            WorkspacePolicy::Open,
            "an admin's explicit choice is not overridden by the count"
        );
    }

    /// A bare runtime for the async setters: the console's tests already depend on tokio.
    pub(super) fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(future)
    }

    pub(super) fn audit(data: &Path) -> Audit {
        Audit::new(data, 1 << 20)
    }
}
