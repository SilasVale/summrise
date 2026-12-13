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

use std::path::Path;

use crate::audit::Audit;

/// The one file that holds the local workspace id.
const WORKSPACE_FILE: &str = "workspace.json";

pub(crate) mod model;

pub(crate) mod store;

pub(crate) mod principal;

pub(crate) mod members;

pub(crate) mod changes;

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

/// Why a member write was refused. Kept separate from `PolicyError` so the existing policy routes'
/// exhaustive matches stay whole; every variant is a bare wire code at the route.
pub(crate) enum MemberError {
    /// The caller is not an admin of this workspace.
    NotAdmin,
    /// No member with that id is in this workspace.
    NoSuchMember,
    /// The owner cannot be demoted or removed: that would lock the workspace.
    OwnerImmutable,
    /// The principal already has a member row.
    AlreadyJoined,
    /// The workspace file could not be written; nothing changed.
    Persist(std::io::Error),
}

impl Workspace {
    /// Add a joined principal to the list. The join code, not the caller, chose the role; this is
    /// not an admin mutation and writes no audit row here - `new_session` writes the one `auth`
    /// row with `via = join-code`. `principals` keeps recording the count for old readers.
    pub(crate) fn join_member(&mut self, member: Member, data: &Path) -> Result<(), MemberError> {
        if self
            .effective_members()
            .iter()
            .any(|existing| existing.principal == member.principal)
        {
            return Err(MemberError::AlreadyJoined);
        }
        let previous = self.members.clone();
        let previous_count = self.principals;
        self.materialise();
        self.members.push(member);
        self.principals = self.members.len();
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.members = previous;
            self.principals = previous_count;
            return Err(MemberError::Persist(source));
        }
        Ok(())
    }

    /// Admin-only role change. The member row and the epoch move in one persist; the one audited
    /// row is the existing `workspace.epoch` row from `bump_grant_epoch`, which carries no principal
    /// id. A failed persist rolls the in-memory member back with the epoch.
    pub(crate) async fn set_member_role(
        &mut self,
        principal: &Principal,
        target: &PrincipalId,
        role: Role,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<u64, MemberError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(MemberError::NotAdmin);
        }
        if target.is_owner() {
            return Err(MemberError::OwnerImmutable);
        }
        if !self
            .effective_members()
            .iter()
            .any(|member| member.principal == *target)
        {
            return Err(MemberError::NoSuchMember);
        }
        let previous = self.members.clone();
        self.materialise();
        if let Some(member) = self
            .members
            .iter_mut()
            .find(|member| member.principal == *target)
        {
            member.role = role;
        }
        match self.bump_grant_epoch(principal, data, now_ms, audit).await {
            Ok(epoch) => Ok(epoch),
            Err(PolicyError::NotAdmin) => {
                self.members = previous;
                Err(MemberError::NotAdmin)
            }
            Err(PolicyError::Persist(source)) => {
                self.members = previous;
                Err(MemberError::Persist(source))
            }
        }
    }

    /// Admin-only removal. The epoch bump is the revocation: a token or grant minted under the old
    /// epoch is stale from here, and the route drops this member's sessions.
    pub(crate) async fn remove_member(
        &mut self,
        principal: &Principal,
        target: &PrincipalId,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<u64, MemberError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(MemberError::NotAdmin);
        }
        if target.is_owner() {
            return Err(MemberError::OwnerImmutable);
        }
        if !self
            .effective_members()
            .iter()
            .any(|member| member.principal == *target)
        {
            return Err(MemberError::NoSuchMember);
        }
        let previous = self.members.clone();
        let previous_count = self.principals;
        self.materialise();
        self.members.retain(|member| member.principal != *target);
        self.principals = self.members.len();
        match self.bump_grant_epoch(principal, data, now_ms, audit).await {
            Ok(epoch) => Ok(epoch),
            Err(PolicyError::NotAdmin) => {
                self.members = previous;
                self.principals = previous_count;
                Err(MemberError::NotAdmin)
            }
            Err(PolicyError::Persist(source)) => {
                self.members = previous;
                self.principals = previous_count;
                Err(MemberError::Persist(source))
            }
        }
    }
}

/// Wire codes for a cross-workspace refusal. A refusal never names the other workspace's id.
pub(crate) const WS_DEVICE_DENIED: &str = "workspace_device_denied";
pub(crate) const WS_CODE_DENIED: &str = "workspace_code_denied";
pub(crate) const WS_TOKEN_DENIED: &str = "workspace_token_denied";
pub(crate) const WS_CAPTURE_DENIED: &str = "workspace_capture_denied";
pub(crate) const WS_STREAM_DENIED: &str = "workspace_stream_denied";
pub(crate) const WS_MCP_DENIED: &str = "workspace_mcp_denied";
pub(crate) const WS_AUDIT_DENIED: &str = "workspace_audit_denied";

#[cfg(test)]
mod tests {
    use super::*;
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
