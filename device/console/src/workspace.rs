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

/// The verified identity a request carries, never taken from its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Principal {
    pub(crate) workspace: WorkspaceId,
    /// The principal's role in that workspace: only an admin may change its policy.
    pub(crate) role: Role,
    /// The member this session is: the owner for the operator session and every edge identity.
    pub(crate) principal: PrincipalId,
}

/// A principal's role in one workspace.
///
/// The variants are declared in least-privilege order and `Ord` follows that order, so a guard
/// asks `role >= Role::Operator` rather than listing the roles that pass. The names are the wire
/// names of the spec's model: `member` (visibility), `operator` (the services it is granted) and
/// `admin` (members, tokens, policy).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    /// Visibility only: may read the console, never call a service.
    Member,
    /// May call the services it is granted; may not change members, tokens or policy.
    Operator,
    /// The only role that administers.
    Admin,
}

impl Role {
    /// The wire and storage name: the spec's lowercase word, never a Rust variant name.
    #[allow(dead_code)] // the unit tests are the first caller; a join flow will name roles too
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Role::Member => "member",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    /// Read a stored name. `None` is an unknown role, which every caller treats as a refusal.
    #[allow(dead_code)] // serde reads the file today; a join flow will parse a requested role
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "member" => Some(Role::Member),
            "operator" => Some(Role::Operator),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }

    /// Whether this role may invoke a device service.
    pub(crate) fn may_call_services(self) -> bool {
        self >= Role::Operator
    }

    /// Whether this role may change members, tokens or policy.
    pub(crate) fn may_administer(self) -> bool {
        self == Role::Admin
    }
}

impl Principal {
    /// The local operator session: the workspace's admin.
    pub(crate) fn admin(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        }
    }

    /// A joined principal with no admin rights.
    #[allow(dead_code)] // the policy tests are the only member today; a join flow is the next slice
    pub(crate) fn member(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Member,
            principal: PrincipalId::OWNER,
        }
    }

    /// A joined principal that may call services but not administer.
    #[allow(dead_code)] // a joined operator session is the next slice; the tests drive the guards
    pub(crate) fn operator(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Operator,
            principal: PrincipalId::OWNER,
        }
    }

    /// The audit `actor`: the verified credential class, never a request-supplied name.
    pub(crate) fn label(&self) -> &'static str {
        match self.role {
            Role::Admin => "session",
            Role::Operator => "operator",
            Role::Member => "member",
        }
    }
}

/// The one ownership check shared by every server entry.
pub(crate) fn owns(principal: &Principal, owner: &WorkspaceId) -> bool {
    principal.workspace == *owner
}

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
async fn record_service_change(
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

impl Workspace {
    /// Admin-only: set the workspace profile, persist it with the workspace, and write the audit
    /// row naming the actor, the workspace and the old -> new profile.
    ///
    /// The in-memory field changes only after the file write succeeds: a profile that cannot be
    /// persisted is not in force, so the caller's `Err` is the whole effect. `POST
    /// /workspace/policy` is the route over this setter, and it reports both refusals.
    pub(crate) async fn set_policy(
        &mut self,
        principal: &Principal,
        policy: WorkspacePolicy,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<PolicyChange, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        let from = self.effective_policy();
        let previous = self.policy;
        self.policy = Some(policy);
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.policy = previous;
            return Err(PolicyError::Persist(source));
        }
        let change = PolicyChange {
            actor: principal.label(),
            workspace: self.id,
            from,
            to: policy,
        };
        let detail = change.detail(self.granted.len());
        audit
            .append(&crate::audit::Entry {
                ts_ms: now_ms,
                kind: "workspace.policy",
                device_id: None,
                status: 200,
                detail: Some(&detail),
                tool: None,
                token_id: None,
                caller: None,
                trace: None,
                txn: None,
                machine_seq: None,
                actor: Some(change.actor),
            })
            .await;
        Ok(change)
    }

    /// Admin-only: set the workspace mesh record, persist it with the workspace, and write the
    /// audit row naming the actor, the workspace, the broker and the pin count.
    ///
    /// The record is validated before anything changes, and the in-memory field changes only
    /// after the file write succeeds - the [`Workspace::set_policy`] discipline. `POST
    /// /workspace/mesh` is the route over this setter; `GET` reads the record and `DELETE` clears
    /// it through [`Workspace::clear_mesh`].
    pub(crate) async fn set_mesh(
        &mut self,
        principal: &Principal,
        broker: &str,
        pins: &[String],
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<MeshChange, MeshRecordError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(MeshRecordError::NotAdmin);
        }
        let mesh = MeshTrust::parse(broker, pins)?;
        let previous = self.mesh.replace(mesh);
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.mesh = previous;
            return Err(MeshRecordError::Persist(source));
        }
        let change = MeshChange {
            actor: principal.label(),
            workspace: self.id,
            broker: self
                .mesh
                .as_ref()
                .map(|mesh| mesh.broker.clone())
                .unwrap_or_default(),
            pins: self
                .mesh
                .as_ref()
                .map(|mesh| mesh.pins.pins().len())
                .unwrap_or(0),
            cleared: false,
        };
        record_mesh_change(&change, now_ms, audit).await;
        Ok(change)
    }

    /// Admin-only: clear the workspace mesh record, persist it, and write the audit row.
    ///
    /// Returns whether a record existed; a clear with nothing to clear changes no file and writes
    /// no row. `DELETE /workspace/mesh` is the route over this setter.
    pub(crate) async fn clear_mesh(
        &mut self,
        principal: &Principal,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<bool, MeshRecordError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(MeshRecordError::NotAdmin);
        }
        let Some(previous) = self.mesh.take() else {
            return Ok(false);
        };
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.mesh = Some(previous);
            return Err(MeshRecordError::Persist(source));
        }
        let change = MeshChange {
            actor: principal.label(),
            workspace: self.id,
            broker: previous.broker,
            pins: previous.pins.pins().len(),
            cleared: true,
        };
        record_mesh_change(&change, now_ms, audit).await;
        Ok(true)
    }

    /// Admin-only: record an explicit grant for one device, persist it, and write the audit row.
    ///
    /// `POST /workspace/grants` is the route over this setter, and it reports both refusals.
    pub(crate) async fn grant_device(
        &mut self,
        principal: &Principal,
        device_id: &str,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<bool, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        if self.has_grant(device_id) {
            return Ok(false);
        }
        self.granted.push(device_id.to_owned());
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.granted.pop();
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("workspace_grant added; grants={}", self.granted.len());
        audit
            .append(&crate::audit::Entry {
                ts_ms: now_ms,
                kind: "workspace.grant",
                device_id: Some(device_id),
                status: 200,
                detail: Some(&detail),
                tool: None,
                token_id: None,
                caller: None,
                trace: None,
                txn: None,
                machine_seq: None,
                actor: Some(principal.label()),
            })
            .await;
        Ok(true)
    }

    /// Whether the workspace's service ACL records `service` for `device_id`.
    pub(crate) fn has_service_grant(&self, device_id: &str, service: &str) -> bool {
        self.service_grants
            .iter()
            .any(|grant| grant.device_id == device_id && grant.service == service)
    }

    /// Whether `caller` may reach `service` on `device_id`: the same-workspace default narrowed
    /// by the profile and the service ACL, or exactly one explicit share for another workspace.
    ///
    /// This is the one tenancy decision the peer door asks. A foreign caller is never admitted by
    /// the profile - `open` is a default between members, not a welcome - and a local caller is
    /// never admitted by a share. The device the caller asks about is always one of this
    /// workspace's own registry rows, so the answer never describes a foreign node.
    pub(crate) fn admits_service(
        &self,
        caller: &WorkspaceId,
        device_id: &str,
        service: &str,
    ) -> bool {
        if *caller == self.id {
            match self.effective_policy() {
                WorkspacePolicy::Open => true,
                // A legacy device grant is the coarser form and still admits every service of
                // that device; a service grant admits exactly the one it names.
                WorkspacePolicy::Strict => {
                    self.has_grant(device_id) || self.has_service_grant(device_id, service)
                }
            }
        } else {
            self.shares.iter().any(|share| {
                share.peer == *caller && share.device_id == device_id && share.service == service
            })
        }
    }

    /// Admin-only: add one service to the ACL, persist it, and write one audit row.
    ///
    /// The in-memory row changes only after the file write succeeds, exactly like
    /// [`Workspace::grant_device`]: a grant that could not be persisted is not in force.
    pub(crate) async fn grant_service(
        &mut self,
        principal: &Principal,
        device_id: &str,
        service: &str,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<bool, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        if self.has_service_grant(device_id, service) {
            return Ok(false);
        }
        self.service_grants.push(ServiceGrant {
            device_id: device_id.to_owned(),
            service: service.to_owned(),
        });
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.service_grants.pop();
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("service_grant added; grants={}", self.service_grants.len());
        record_service_change(
            audit,
            now_ms,
            "workspace.service_grant",
            device_id,
            service,
            &detail,
            principal.label(),
        )
        .await;
        Ok(true)
    }

    /// Admin-only: remove one service from the ACL, persist it, and write one audit row.
    pub(crate) async fn revoke_service(
        &mut self,
        principal: &Principal,
        device_id: &str,
        service: &str,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<bool, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        let Some(index) = self
            .service_grants
            .iter()
            .position(|grant| grant.device_id == device_id && grant.service == service)
        else {
            return Ok(false);
        };
        let removed = self.service_grants.remove(index);
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.service_grants.insert(index, removed);
            return Err(PolicyError::Persist(source));
        }
        let detail = format!(
            "service_grant removed; grants={}",
            self.service_grants.len()
        );
        record_service_change(
            audit,
            now_ms,
            "workspace.service_revoke",
            device_id,
            service,
            &detail,
            principal.label(),
        )
        .await;
        Ok(true)
    }

    /// Admin-only: share one service of one device with one peer workspace, persist it, audit it.
    ///
    /// A repeated share of the same triple is the same object: its id is returned and no second
    /// row is written. The audit row carries the local device and service, never the peer id.
    #[allow(clippy::too_many_arguments)] // the peer, the target pair, the store and the audit row
    pub(crate) async fn share_service(
        &mut self,
        principal: &Principal,
        peer: WorkspaceId,
        device_id: &str,
        service: &str,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<String, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        if let Some(existing) = self.shares.iter().find(|share| {
            share.peer == peer && share.device_id == device_id && share.service == service
        }) {
            return Ok(existing.id.clone());
        }
        // Eight bytes of the OS CSPRNG: an opaque handle to revoke by, never an authority.
        let id = crate::hex::encode(&crate::auth::random_32()[..8]);
        self.shares.push(Share {
            id: id.clone(),
            peer,
            device_id: device_id.to_owned(),
            service: service.to_owned(),
        });
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.shares.pop();
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("share added; shares={}", self.shares.len());
        record_service_change(
            audit,
            now_ms,
            "workspace.share",
            device_id,
            service,
            &detail,
            principal.label(),
        )
        .await;
        Ok(id)
    }

    /// Admin-only: revoke one share by its opaque id, persist it, and write one audit row.
    pub(crate) async fn revoke_share(
        &mut self,
        principal: &Principal,
        id: &str,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<bool, PolicyError> {
        if !principal.role.may_administer() || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        let Some(index) = self.shares.iter().position(|share| share.id == id) else {
            return Ok(false);
        };
        let removed = self.shares.remove(index);
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.shares.insert(index, removed);
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("share revoked; shares={}", self.shares.len());
        record_service_change(
            audit,
            now_ms,
            "workspace.share_revoke",
            &removed.device_id,
            &removed.service,
            &detail,
            principal.label(),
        )
        .await;
        Ok(true)
    }

    /// Admin-only: move the workspace to its next grant epoch, persist it, and write the audit row.
    ///
    /// A revocation event (a device removed, a member removed) calls this: every token and every
    /// signed grant minted under the old epoch is stale from then on, even inside its own expiry.
    /// The in-memory value changes only after the file write succeeds, exactly like
    /// [`Workspace::set_policy`]: an epoch that could not be persisted is not in force. The detail
    /// is the old and new number only; no workspace id, device or principal name enters the row.
    pub(crate) async fn bump_grant_epoch(
        &mut self,
        principal: &Principal,
        data: &Path,
        now_ms: u64,
        audit: &Audit,
    ) -> Result<u64, PolicyError> {
        if principal.role != Role::Admin || principal.workspace != self.id {
            return Err(PolicyError::NotAdmin);
        }
        let from = self.grant_epoch;
        let to = from.saturating_add(1);
        self.grant_epoch = to;
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.grant_epoch = from;
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("grant_epoch {from} -> {to}");
        audit
            .append(&crate::audit::Entry {
                ts_ms: now_ms,
                kind: "workspace.epoch",
                device_id: None,
                status: 200,
                detail: Some(&detail),
                tool: None,
                token_id: None,
                caller: None,
                trace: None,
                txn: None,
                machine_seq: None,
                actor: Some(principal.label()),
            })
            .await;
        Ok(to)
    }
}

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
    fn two_fixture_workspaces_never_own_each_other() {
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        assert_ne!(a.id, b.id, "different seeds make different workspaces");
        assert_eq!(Workspace::fixture(1).id, a.id, "a fixture is deterministic");

        assert!(owns(&Principal::admin(a.id), &a.id), "A owns A");
        assert!(owns(&Principal::admin(b.id), &b.id), "B owns B");
        assert!(!owns(&Principal::admin(a.id), &b.id), "A never owns B");
        assert!(!owns(&Principal::admin(b.id), &a.id), "B never owns A");
    }

    /// The role is a least-privilege ladder: it parses and serializes by its wire name, and the
    /// two predicates are the questions a guard asks of it.
    #[test]
    fn roles_parse_serialize_and_order_from_member_to_admin() {
        for role in [Role::Member, Role::Operator, Role::Admin] {
            assert_eq!(Role::parse(role.as_str()), Some(role), "{}", role.as_str());
            let json = serde_json::to_string(&role).expect("a role serializes");
            assert_eq!(json, format!("\"{}\"", role.as_str()));
            assert_eq!(
                serde_json::from_str::<Role>(&json).expect("a role parses"),
                role
            );
        }
        assert_eq!(Role::parse("root"), None, "an unknown name is no role");
        assert_eq!(Role::parse("Admin"), None, "the wire name is lowercase");

        assert!(!Role::Member.may_call_services(), "a member only sees");
        assert!(Role::Operator.may_call_services(), "an operator may call");
        assert!(Role::Admin.may_call_services(), "an admin may call too");
        assert!(
            !Role::Operator.may_administer(),
            "an operator does not administer"
        );
        assert!(Role::Admin.may_administer(), "only an admin administers");
        assert!(
            Role::Member < Role::Operator && Role::Operator < Role::Admin,
            "the declaration order is the ladder"
        );
    }

    /// The audit actor is the verified role, never a request-supplied name.
    #[test]
    fn a_principal_is_labelled_by_its_role() {
        let workspace = Workspace::fixture(1);
        assert_eq!(Principal::admin(workspace.id).label(), "session");
        assert_eq!(Principal::operator(workspace.id).label(), "operator");
        assert_eq!(Principal::member(workspace.id).label(), "member");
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

    #[test]
    fn a_grant_is_admin_only_and_makes_strict_admit_the_device() {
        let data = tempdir("grant");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        workspace.principals = 2;
        assert!(
            !workspace.permits_device("dev-1"),
            "strict without a grant refuses"
        );
        assert!(!workspace.has_grant("dev-1"), "nothing is granted yet");

        let member = Principal::member(workspace.id);
        assert!(
            matches!(
                block_on(workspace.grant_device(&member, "dev-1", &data, 1, &audit(&data))),
                Err(PolicyError::NotAdmin)
            ),
            "a member cannot grant"
        );

        let admin = Principal::admin(workspace.id);
        let audit = audit(&data);
        let added = block_on(workspace.grant_device(&admin, "dev-1", &data, 2, &audit))
            .expect("an admin grants");
        assert!(added, "the first grant is a change");
        assert!(workspace.has_grant("dev-1"));
        assert!(
            workspace.permits_device("dev-1"),
            "strict with a grant admits the device"
        );
        assert!(
            !workspace.permits_device("dev-2"),
            "the grant names one device, not every device"
        );
        assert!(
            !block_on(workspace.grant_device(&admin, "dev-1", &data, 3, &audit)).expect("repeat"),
            "a repeated grant is not a second change"
        );

        let reloaded = Workspace::local(&data).expect("reload");
        assert!(
            reloaded.has_grant("dev-1"),
            "the grant is stored with the workspace"
        );
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn only_an_admin_may_set_the_policy_and_the_change_is_audited() {
        let data = tempdir("policy");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        let audit = audit(&data);

        let member = Principal::member(workspace.id);
        assert!(
            matches!(
                block_on(workspace.set_policy(&member, WorkspacePolicy::Strict, &data, 10, &audit)),
                Err(PolicyError::NotAdmin)
            ),
            "a member cannot change the profile"
        );
        assert_eq!(
            workspace.effective_policy(),
            WorkspacePolicy::Open,
            "a refused change changes nothing"
        );

        let foreign_admin = Principal::admin(Workspace::fixture(9).id);
        assert!(
            matches!(
                block_on(workspace.set_policy(
                    &foreign_admin,
                    WorkspacePolicy::Strict,
                    &data,
                    11,
                    &audit
                )),
                Err(PolicyError::NotAdmin)
            ),
            "an admin of another workspace is not an admin here"
        );

        let admin = Principal::admin(workspace.id);
        let change =
            block_on(workspace.set_policy(&admin, WorkspacePolicy::Strict, &data, 12, &audit))
                .expect("an admin sets the profile");
        assert_eq!(change.from, WorkspacePolicy::Open);
        assert_eq!(change.to, WorkspacePolicy::Strict);
        assert_eq!(change.actor, "session");
        assert_eq!(change.workspace, workspace.id);
        assert_eq!(workspace.effective_policy(), WorkspacePolicy::Strict);

        let reloaded = Workspace::local(&data).expect("reload");
        assert_eq!(
            reloaded.effective_policy(),
            WorkspacePolicy::Strict,
            "the profile is stored with the workspace"
        );

        let last = block_on(audit.newest(10))
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(last["kind"], "workspace.policy");
        assert_eq!(last["actor"], "session");
        assert_eq!(
            last["detail"], "workspace_policy open -> strict; grants=0",
            "the row names the old and new profile"
        );
        fs::remove_dir_all(&data).ok();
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

    #[test]
    fn the_grant_epoch_is_persisted_and_a_bump_is_admin_only_and_audited() {
        let data = tempdir("epoch");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        assert_eq!(workspace.grant_epoch, 1, "a new workspace opens at epoch 1");
        let audit = audit(&data);

        let member = Principal::member(workspace.id);
        assert!(
            matches!(
                block_on(workspace.bump_grant_epoch(&member, &data, 10, &audit)),
                Err(PolicyError::NotAdmin)
            ),
            "a member cannot rotate the workspace's grant epoch"
        );
        assert_eq!(workspace.grant_epoch, 1, "a refused bump changes nothing");

        let admin = Principal::admin(workspace.id);
        let epoch = block_on(workspace.bump_grant_epoch(&admin, &data, 11, &audit))
            .expect("an admin bumps");
        assert_eq!(epoch, 2);
        assert_eq!(workspace.grant_epoch, 2);

        let reloaded = Workspace::local(&data).expect("reload");
        assert_eq!(
            reloaded.grant_epoch, 2,
            "the bump is stored with the workspace"
        );

        let last = block_on(audit.newest(10))
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(last["kind"], "workspace.epoch");
        assert_eq!(last["actor"], "session");
        assert_eq!(
            last["detail"], "grant_epoch 1 -> 2",
            "the row names the old and new epoch"
        );
        fs::remove_dir_all(&data).ok();
    }

    /// A service ACL narrows the same-workspace default, and a share is the only way across the
    /// workspace boundary: one service, one peer, audited, revocable, persisted.
    #[test]
    fn a_service_acl_narrows_strict_and_a_share_admits_exactly_one_foreign_service() {
        let data = tempdir("service-share");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        workspace.policy = Some(WorkspacePolicy::Strict);
        let peer = Workspace::fixture(2).id;
        let admin = Principal::admin(workspace.id);
        let audit = audit(&data);

        // Strict with no grant: the same-workspace default is narrowed to nothing.
        assert!(
            !workspace.admits_service(&workspace.id, "dev-1", "files.read"),
            "strict with no grant refuses"
        );
        // A member cannot grant; the ACL is an admin write.
        assert!(
            matches!(
                block_on(workspace.grant_service(
                    &Principal::member(workspace.id),
                    "dev-1",
                    "files.read",
                    &data,
                    1,
                    &audit
                )),
                Err(PolicyError::NotAdmin)
            ),
            "a member cannot grant a service"
        );
        assert!(
            block_on(workspace.grant_service(&admin, "dev-1", "files.read", &data, 2, &audit))
                .expect("an admin grants"),
            "the first grant is a change"
        );
        assert!(workspace.admits_service(&workspace.id, "dev-1", "files.read"));
        assert!(
            !workspace.admits_service(&workspace.id, "dev-1", "terminal.read"),
            "the service grant names one service, not every service of the device"
        );
        assert!(
            !block_on(workspace.grant_service(&admin, "dev-1", "files.read", &data, 3, &audit))
                .expect("a repeat"),
            "a repeated grant is not a second change"
        );

        // Dual read: a legacy device grant still admits that device's services.
        block_on(workspace.grant_device(&admin, "dev-2", &data, 4, &audit))
            .expect("an admin grants a device");
        assert!(
            workspace.admits_service(&workspace.id, "dev-2", "terminal.read"),
            "a device grant is the coarser legacy form and still admits"
        );

        // Cross-workspace: nothing without a share, even under `open`.
        workspace.policy = Some(WorkspacePolicy::Open);
        assert!(
            !workspace.admits_service(&peer, "dev-1", "files.read"),
            "another workspace is never admitted by the profile"
        );
        let id = block_on(workspace.share_service(
            &admin,
            peer,
            "dev-1",
            "files.read",
            &data,
            5,
            &audit,
        ))
        .expect("an admin shares");
        assert_eq!(id.len(), 16, "the share id is eight bytes of hex");
        assert!(workspace.admits_service(&peer, "dev-1", "files.read"));
        assert!(
            !workspace.admits_service(&peer, "dev-1", "terminal.read"),
            "the share admits exactly one service"
        );
        assert!(
            !workspace.admits_service(&Workspace::fixture(3).id, "dev-1", "files.read"),
            "a workspace with no share is refused"
        );
        assert!(
            block_on(workspace.revoke_share(&admin, &id, &data, 6, &audit))
                .expect("an admin revokes"),
            "the share existed and is gone"
        );
        assert!(!workspace.admits_service(&peer, "dev-1", "files.read"));

        // The share audit row is one row and names no peer workspace id.
        let rows: Vec<serde_json::Value> = block_on(audit.newest(20));
        let share_row = rows
            .iter()
            .find(|row| row["kind"] == "workspace.share")
            .expect("the share is audited");
        assert_eq!(share_row["actor"], "session");
        assert!(
            !share_row.to_string().contains(&peer.as_hex()),
            "the row names no foreign workspace: {share_row}"
        );

        // Both lists are stored with the workspace, and a revocation is durable.
        let reloaded = Workspace::local(&data).expect("reload");
        assert!(reloaded.has_service_grant("dev-1", "files.read"));
        assert!(reloaded.shares.is_empty(), "the revoked share is gone");
        fs::remove_dir_all(&data).ok();
    }
}
