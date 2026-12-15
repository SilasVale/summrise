//! The workspace's write side: policy, mesh record, device grants, service ACL and cross-workspace
//! shares, each an admin-checked mutation that persists the workspace and records its audit row.
//! Extracted from `workspace.rs`; the aggregate and its persistence live in `store`.

use std::path::Path;

use crate::audit::Audit;

use super::{
    persist, record_mesh_change, record_service_change, MeshChange, MeshRecordError, MeshTrust,
    PolicyChange, PolicyError, Principal, Role, ServiceGrant, Share, Workspace, WorkspaceId,
    WorkspacePolicy, WORKSPACE_FILE,
};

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

    /// Admin-only: remove one device's explicit grant, persist it, and write the audit row.
    ///
    /// `POST /workspace/grants/revoke` is the route over this setter. The epoch is not bumped:
    /// every admission decision reads this list on the call, so the next call already sees the
    /// removal (the same reason [`Workspace::revoke_service`] does not bump). A revocation that
    /// cannot be persisted is rolled back whole: the row is restored and no audit row is written.
    pub(crate) async fn revoke_device(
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
        if !self.has_grant(device_id) {
            return Ok(false);
        }
        // `retain`, not `position`/`remove`: a hand-edited file may hold the id twice, and one
        // persist should clear every copy. The clone is the rollback if that persist fails.
        let before = self.granted.clone();
        self.granted.retain(|granted| granted != device_id);
        if let Err(source) = persist(&data.join(WORKSPACE_FILE), self) {
            self.granted = before;
            return Err(PolicyError::Persist(source));
        }
        let detail = format!("workspace_grant removed; grants={}", self.granted.len());
        audit
            .append(&crate::audit::Entry {
                ts_ms: now_ms,
                kind: "workspace.grant_revoke",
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

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;

    use crate::workspace::tests::{audit, block_on, tempdir};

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

    /// A grant is a row an admin can take back: strict refuses the device again, a repeat is a
    /// no-op, and the one audit row names the removal.
    #[test]
    fn a_grant_can_be_revoked_and_strict_refuses_the_device_again() {
        let data = tempdir("grant-revoke");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        workspace.principals = 2;
        let admin = Principal::admin(workspace.id);
        let audit = audit(&data);
        block_on(workspace.grant_device(&admin, "dev-1", &data, 1, &audit))
            .expect("an admin grants");
        assert!(workspace.permits_device("dev-1"), "the grant admits it");
        let epoch = workspace.grant_epoch;

        assert!(
            matches!(
                block_on(workspace.revoke_device(
                    &Principal::member(workspace.id),
                    "dev-1",
                    &data,
                    2,
                    &audit
                )),
                Err(PolicyError::NotAdmin)
            ),
            "a member cannot revoke"
        );
        assert!(
            matches!(
                block_on(workspace.revoke_device(
                    &Principal::admin(Workspace::fixture(9).id),
                    "dev-1",
                    &data,
                    3,
                    &audit
                )),
                Err(PolicyError::NotAdmin)
            ),
            "an admin of another workspace cannot revoke"
        );
        assert!(
            workspace.has_grant("dev-1"),
            "a refused revoke changes nothing"
        );

        assert!(
            block_on(workspace.revoke_device(&admin, "dev-1", &data, 4, &audit))
                .expect("an admin revokes"),
            "the grant existed and is gone"
        );
        assert!(!workspace.has_grant("dev-1"));
        assert!(
            !workspace.permits_device("dev-1"),
            "strict refuses the device again"
        );
        assert_eq!(workspace.grant_epoch, epoch, "a revoke does not bump");

        assert!(
            !block_on(workspace.revoke_device(&admin, "dev-1", &data, 5, &audit))
                .expect("a repeat"),
            "a repeated revoke is not a second change"
        );

        let last = block_on(audit.newest(10))
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(last["kind"], "workspace.grant_revoke");
        assert_eq!(last["device_id"], "dev-1");
        assert_eq!(last["actor"], "session");
        assert_eq!(last["detail"], "workspace_grant removed; grants=0");

        let reloaded = Workspace::local(&data).expect("reload");
        assert!(
            !reloaded.has_grant("dev-1"),
            "the revoked grant is gone from the file"
        );
        assert_eq!(reloaded.grant_epoch, epoch, "the epoch is stored unchanged");
        fs::remove_dir_all(&data).ok();
    }

    /// A revoke that cannot be persisted is not in force: the in-memory row is restored and no
    /// audit row claims a change that did not happen.
    #[test]
    fn a_revoke_that_cannot_persist_keeps_the_grant() {
        let data = tempdir("grant-revoke-persist");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        let admin = Principal::admin(workspace.id);
        let audit = audit(&data);
        block_on(workspace.grant_device(&admin, "dev-1", &data, 1, &audit))
            .expect("an admin grants");

        // A data path whose directory does not exist: the persist fails, nothing else does.
        let unwritable = data.join("missing");
        assert!(
            matches!(
                block_on(workspace.revoke_device(&admin, "dev-1", &unwritable, 2, &audit)),
                Err(PolicyError::Persist(_))
            ),
            "the write failure is reported, not swallowed"
        );
        assert!(
            workspace.has_grant("dev-1"),
            "the in-memory grant is rolled back"
        );
        assert!(
            !block_on(audit.newest(10))
                .iter()
                .any(|row| row["kind"] == "workspace.grant_revoke"),
            "a change that did not persist is not audited"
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
