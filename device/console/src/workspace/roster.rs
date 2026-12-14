//! The member roster writes: join, the admin-only role change and removal, the errors they
//! return, and the wire codes a cross-workspace refusal answers with. Extracted from
//! `workspace.rs`; the broader ACL and share writes live in `members`, the aggregate in `store`.

use std::path::Path;

use crate::audit::Audit;

use super::{
    persist, Member, PolicyError, Principal, PrincipalId, Role, Workspace, WORKSPACE_FILE,
};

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
