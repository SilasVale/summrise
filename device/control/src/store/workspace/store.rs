//! The `Workspace` aggregate and its persistence: the in-memory workspace every server entry
//! reads, the validated mesh trust record, and the load/persist pair that owns `workspace.json`.
//! Extracted from `workspace.rs`; the principal and policy decision types stay there, and the
//! stored shapes live in `model`.

use std::fs;
use std::path::Path;

use crate::audit::ControlAudit;
use crate::config::StartupError;

use super::{
    permits_call, Member, MeshChange, MeshRecordError, PrincipalId, Role, ServiceGrant, Share,
    StoredMesh, StoredShare, StoredWorkspace, WorkspaceId, WorkspacePolicy, WORKSPACE_FILE,
};

/// The operator's one local workspace: a stable id and a human label.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    /// The profile an admin set explicitly; `None` means [`Workspace::effective_policy`] computes
    /// the default from [`Workspace::principals`].
    pub policy: Option<WorkspacePolicy>,
    /// How many distinct principals have joined. The file records it; this process never invents
    /// a principal from a request header or body.
    pub principals: usize,
    /// Device ids an admin explicitly granted to workspace members.
    pub granted: Vec<String>,
    /// The epoch every token and grant minted now carries. A membership or device-removal event
    /// increments it; removing one ACL row does not, because the decision reads the list on every
    /// call. A credential carrying an older one is stale even inside its own expiry.
    pub grant_epoch: u64,
    /// The persisted members. Empty means the legacy single-owner workspace; it is materialised on
    /// the first member write, never on load.
    pub members: Vec<Member>,
    /// The admin's service ACL: each row admits one service on one device under `strict`.
    pub service_grants: Vec<ServiceGrant>,
    /// Explicit shares to other workspaces: each admits one service of one device.
    pub shares: Vec<Share>,
    /// The mesh broker record provisioned to devices. `None` means this workspace has none; the
    /// console's own mesh view then falls back to its command line.
    pub mesh: Option<MeshTrust>,
    /// The hub's own node id this workspace is bound to (`workspace.hub`). A hub role refuses to
    /// open a store bound to another node or an unbound one (designate/deploy transform binds it).
    pub hub: Option<String>,
}

/// A validated mesh record in memory: the canonical broker origin and the keys trusted for it.
///
/// The on-disk and delivery shape is [`StoredMesh`]; this type exists so the one validation (the
/// mesh crate's broker policy, not a second classifier) runs before a record is persisted or
/// handed to a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshTrust {
    /// The broker origin, with no trailing slash.
    pub broker: String,
    /// The pins in trust order, already shape-checked and deduplicated by the mesh crate.
    pub pins: summrise_mesh::BrokerTrust,
}

impl MeshTrust {
    /// Validate one record: the pins are distinct Ed25519 keys (at most two), and the broker is
    /// an origin the mesh accepts with them.
    ///
    /// The policy is the mesh's own [`summrise_mesh::BrokerEndpoint::parse`] grammar: `https`
    /// needs a pin, plaintext is loopback/private only, and a pin on plaintext is refused. The
    /// pin is appended to the origin because that is how one endpoint carries both.
    pub fn parse(broker: &str, pins: &[String]) -> Result<Self, MeshRecordError> {
        if pins.len() > 2 {
            return Err(MeshRecordError::Invalid("too_many_mesh_pins"));
        }
        let trust = summrise_mesh::BrokerTrust::from_hex(
            pins.first().map(String::as_str),
            pins.get(1).map(String::as_str),
            false,
        )
        .map_err(|_| MeshRecordError::Invalid("invalid_mesh_pin"))?;
        let broker = broker.trim();
        if broker.is_empty() {
            return Err(MeshRecordError::Invalid("invalid_mesh_broker"));
        }
        let text = match pins.first() {
            Some(pin) => format!("{}#pin={pin}", broker.trim_end_matches('/')),
            None => broker.to_owned(),
        };
        let endpoint = summrise_mesh::BrokerEndpoint::parse(&text)
            .map_err(|_| MeshRecordError::Invalid("invalid_mesh_broker"))?;
        Ok(Self {
            broker: endpoint.origin.to_string().trim_end_matches('/').to_owned(),
            pins: trust,
        })
    }

    /// The pins as the lowercase hex a device's configuration carries.
    pub fn pins_hex(&self) -> Vec<String> {
        self.pins
            .pins()
            .iter()
            .map(|pin| crate::hex::encode(pin))
            .collect()
    }

    /// The on-disk and delivery shape of this record.
    pub fn stored(&self) -> StoredMesh {
        StoredMesh {
            broker: self.broker.clone(),
            pins: self.pins_hex(),
        }
    }
}

impl Workspace {
    /// Load the local workspace, minting and persisting it on a first start.
    ///
    /// An existing file must decode to exactly sixteen bytes. If it cannot be read or validated it
    /// is moved aside through `store::quarantine` (keeping the bytes as evidence) and a fresh id is
    /// minted; a damaged file must not stop a process that does not need it, nor leave an id nobody
    /// can verify. The replacement goes through `write_json_atomic_without_backup`, which pins 0600
    /// on Unix and leaves no `.bak`.
    pub fn local(data: &Path) -> Result<Workspace, StartupError> {
        crate::store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;
        let path = data.join(WORKSPACE_FILE);

        if path.exists() {
            if let Some(workspace) = load_existing(&path) {
                return Ok(workspace);
            }
            let _ = crate::store::quarantine(&path);
        }

        let workspace = Workspace {
            id: WorkspaceId::mint(),
            name: "Local".to_owned(),
            policy: None,
            principals: 1,
            granted: Vec::new(),
            grant_epoch: 1,
            members: Vec::new(),
            service_grants: Vec::new(),
            shares: Vec::new(),
            mesh: None,
            hub: None,
        };
        persist(&path, &workspace).map_err(|source| StartupError::Registry {
            path: path.clone(),
            reason: format!("cannot write the local workspace id: {source}"),
        })?;
        Ok(workspace)
    }

    /// The hub role's strict read: `Ok(None)` when `<control>/workspace.json` is absent (a fresh
    /// store, held in memory until the binding and subkey checks pass), `Ok(Some)` parsed whole,
    /// and a hard [`StartupError::Registry`] when the file exists but is malformed. Unlike
    /// [`Workspace::local`], the control role never quarantines and remints a hosted workspace.
    pub fn load_strict(control_dir: &Path) -> Result<Option<Workspace>, StartupError> {
        let path = control_dir.join(WORKSPACE_FILE);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let stored: StoredWorkspace =
                    serde_json::from_slice(&bytes).map_err(|reason| StartupError::Registry {
                        path: path.clone(),
                        reason: format!("not a workspace file: {reason}"),
                    })?;
                let workspace =
                    stored_to_workspace(stored).ok_or_else(|| StartupError::Registry {
                        path: path.clone(),
                        reason: "invalid workspace id or field".to_owned(),
                    })?;
                Ok(Some(workspace))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StartupError::Registry {
                path,
                reason: format!("cannot read the workspace: {error}"),
            }),
        }
    }

    /// A fresh in-memory workspace for a hub store with no file yet: a new workspace id at epoch
    /// 1, unbound (`hub: None`), not persisted. The caller binds `hub` and persists only after
    /// the subkey chain check has passed.
    pub fn fresh() -> Workspace {
        Workspace {
            id: WorkspaceId::mint(),
            name: "Local".to_owned(),
            policy: None,
            principals: 1,
            granted: Vec::new(),
            grant_epoch: 1,
            members: Vec::new(),
            service_grants: Vec::new(),
            shares: Vec::new(),
            mesh: None,
            hub: None,
        }
    }

    /// A deterministic workspace for the ownership tests; never used to mint a real identity.
    pub fn fixture(seed: u8) -> Workspace {
        Workspace {
            id: WorkspaceId::from_seed(seed),
            name: format!("fixture-{seed}"),
            policy: None,
            principals: 1,
            granted: Vec::new(),
            grant_epoch: 1,
            members: Vec::new(),
            service_grants: Vec::new(),
            shares: Vec::new(),
            mesh: None,
            hub: None,
        }
    }

    /// The principal count the profile computes from: the member list when one exists, else the
    /// legacy persisted count (one for a single-owner workspace).
    pub fn principal_count(&self) -> usize {
        if self.members.is_empty() {
            self.principals.max(1)
        } else {
            self.members.len().max(1)
        }
    }

    /// The members in force, materialising the legacy owner without writing it. This is the dual
    /// read: an old file becomes one admin member in memory and stays byte-identical on disk.
    pub fn effective_members(&self) -> Vec<Member> {
        if self.members.is_empty() {
            vec![Member {
                principal: PrincipalId::OWNER,
                role: Role::Admin,
                joined_at_ms: 0,
                label: None,
            }]
        } else {
            self.members.clone()
        }
    }

    /// Make the implicit owner explicit before the first member write. The count then comes from
    /// the list, and `principals` keeps recording that count for old readers.
    pub fn materialise(&mut self) {
        if self.members.is_empty() {
            self.members.push(Member {
                principal: PrincipalId::OWNER,
                role: Role::Admin,
                joined_at_ms: 0,
                label: None,
            });
        }
        self.principals = self.members.len();
    }

    /// The profile in force: an admin's explicit choice, else the principal-count default.
    pub fn effective_policy(&self) -> WorkspacePolicy {
        self.policy
            .unwrap_or_else(|| WorkspacePolicy::default_for(self.principal_count()))
    }

    /// Whether the workspace records an explicit grant for `device_id`.
    pub fn has_grant(&self, device_id: &str) -> bool {
        self.granted.iter().any(|granted| granted == device_id)
    }

    /// Whether a call to `device_id` may proceed: the device is in this workspace (the caller
    /// looked it up in the workspace-scoped registry) and the profile admits it.
    pub fn permits_device(&self, device_id: &str) -> bool {
        permits_call(
            self.effective_policy(),
            true,
            self.has_grant(device_id),
            true,
        )
    }
}

/// Write the one `workspace.mesh` audit row a record change earns.
pub async fn record_mesh_change(change: &MeshChange, now_ms: u64, audit: &dyn ControlAudit) {
    let detail = change.detail();
    audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "workspace.mesh",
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
}

/// Read a workspace that is already on disk, rejecting anything that is not a valid sixteen-byte id.
fn load_existing(path: &Path) -> Option<Workspace> {
    let bytes = fs::read(path).ok()?;
    let stored: StoredWorkspace = serde_json::from_slice(&bytes).ok()?;
    stored_to_workspace(stored)
}

fn stored_to_workspace(stored: StoredWorkspace) -> Option<Workspace> {
    Some(Workspace {
        id: WorkspaceId::from_hex(&stored.id)?,
        name: stored.name,
        policy: stored.policy,
        principals: stored.principals.max(1),
        granted: stored.granted,
        // Zero is not an epoch any write can produce; a hand-edited file reads as the first one.
        grant_epoch: stored.grant_epoch.max(1),
        members: stored.members,
        service_grants: stored.service_grants,
        // A share row whose peer is not a valid id is dropped, not turned into a workspace-wide
        // quarantine: the rest of the file is still this workspace's own record.
        shares: stored
            .shares
            .into_iter()
            .filter_map(|share| {
                Some(Share {
                    peer: WorkspaceId::from_hex(&share.peer)?,
                    id: share.id,
                    device_id: share.device_id,
                    service: share.service,
                })
            })
            .collect(),
        // A record this build cannot validate (a hand-edited file, a newer pin scheme) is not in
        // force: the id is still the workspace's and must not be quarantined over it.
        mesh: stored
            .mesh
            .and_then(|mesh| MeshTrust::parse(&mesh.broker, &mesh.pins).ok()),
        hub: stored.hub,
    })
}

/// Persist the id atomically, with no backup copy of a signed-out identity.
pub fn persist(path: &Path, workspace: &Workspace) -> std::io::Result<()> {
    crate::store::write_json_atomic_without_backup(
        path,
        &StoredWorkspace {
            id: workspace.id.as_hex(),
            name: workspace.name.clone(),
            policy: workspace.policy,
            principals: workspace.principals,
            granted: workspace.granted.clone(),
            grant_epoch: workspace.grant_epoch,
            members: workspace.members.clone(),
            service_grants: workspace.service_grants.clone(),
            shares: workspace
                .shares
                .iter()
                .map(|share| StoredShare {
                    id: share.id.clone(),
                    peer: share.peer.as_hex(),
                    device_id: share.device_id.clone(),
                    service: share.service.clone(),
                })
                .collect(),
            mesh: workspace.mesh.as_ref().map(MeshTrust::stored),
            hub: workspace.hub.clone(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::workspace::tests::{audit, block_on, tempdir};
    use crate::workspace::Principal;

    #[test]
    fn local_workspace_is_persisted_once_0600_and_survives_reload() {
        let data = tempdir("persist");
        let first = Workspace::local(&data).expect("a first start mints");
        let file = data.join("workspace.json");
        assert!(file.is_file(), "the id lives in workspace.json");
        assert!(
            !data.join("workspace.json.bak").exists(),
            "no .bak is created"
        );

        let raw = fs::read_to_string(&file).expect("the file is readable");
        let stored: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert!(
            stored.get("id").and_then(|value| value.as_str()).is_some(),
            "the id is stored as a hex string"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the id file is private to its owner");
        }

        let second = Workspace::local(&data).expect("a second start loads");
        assert_eq!(second.id, first.id, "a second local() returns the same id");
        assert_eq!(second.name, first.name, "and the same name");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_malformed_workspace_file_is_quarantined_and_reminted() {
        let data = tempdir("malformed");
        let file = data.join("workspace.json");
        fs::write(&file, b"{ this is not json").expect("a malformed file");

        let ws = Workspace::local(&data).expect("a malformed file does not stop startup");
        assert!(
            data.join("workspace.json.bad").is_file(),
            "the unreadable file is kept as evidence"
        );
        assert!(
            !fs::read(&file).expect("a fresh file exists").is_empty(),
            "a fresh workspace.json is written"
        );
        assert_eq!(ws.id.as_hex().len(), 32, "the new id is sixteen bytes");
        assert!(
            !data.join("workspace.json.bak").exists(),
            "no .bak is created"
        );
        assert_eq!(
            Workspace::local(&data).expect("reload").id,
            ws.id,
            "the reminted id is stable on reload"
        );

        // A syntactically valid file whose id is not sixteen bytes is malformed too.
        fs::write(&file, br#"{"id":"00","name":"Local"}"#).expect("a short id");
        let ws2 = Workspace::local(&data).expect("a short id does not stop startup");
        assert_ne!(ws2.id, ws.id, "the bad id is replaced, not adopted");
        assert_eq!(
            ws2.id.as_hex().len(),
            32,
            "the replacement is sixteen bytes"
        );
        assert!(!data.join("workspace.json.bak").exists(), "still no .bak");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn legacy_missing_file_mints_exactly_one_id() {
        let data = tempdir("legacy");
        assert!(!data.join("workspace.json").exists(), "a first start");

        let ws = Workspace::local(&data).expect("one id is minted");
        let entries: Vec<_> = fs::read_dir(&data)
            .expect("the data dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1, "only workspace.json is created");
        assert_eq!(
            entries[0].file_name().to_str(),
            Some("workspace.json"),
            "and it has the expected name"
        );
        assert_eq!(ws.id.as_hex().len(), 32, "that one id is sixteen bytes");

        let again = Workspace::local(&data).expect("a second start");
        assert_eq!(again.id, ws.id, "a second start does not mint another id");
        assert_eq!(
            fs::read_dir(&data).expect("the data dir").count(),
            1,
            "still only one file, no backup and no leftover temp"
        );
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_legacy_workspace_file_reads_at_epoch_one() {
        let data = tempdir("epoch-legacy");
        let workspace = Workspace::local(&data).expect("a workspace");
        // The file a console released before the epoch wrote: id and name only.
        let legacy = serde_json::json!({ "id": workspace.id.as_hex(), "name": "Local" });
        fs::write(
            data.join("workspace.json"),
            serde_json::to_vec(&legacy).expect("legacy JSON"),
        )
        .expect("the legacy file is written");

        let reloaded = Workspace::local(&data).expect("the legacy file loads");
        assert_eq!(reloaded.id, workspace.id, "the id is kept, not re-minted");
        assert_eq!(reloaded.grant_epoch, 1, "an absent epoch is the first one");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_mesh_record_round_trips_and_an_old_file_loads_without_one() {
        let data = tempdir("mesh-record");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        assert!(workspace.mesh.is_none(), "a new workspace has no record");
        let audit = audit(&data);
        let admin = Principal::admin(workspace.id);
        let primary = summrise_mesh::Identity::generate().public_hex();
        let next = summrise_mesh::Identity::generate().public_hex();

        let change = block_on(workspace.set_mesh(
            &admin,
            "https://broker.example.test:8443/",
            &[primary.clone(), next.clone()],
            &data,
            10,
            &audit,
        ))
        .expect("an admin sets the record");
        assert_eq!(
            change.broker, "https://broker.example.test:8443",
            "the origin is canonical"
        );
        assert_eq!(change.pins, 2);

        let reloaded = Workspace::local(&data).expect("reload");
        let mesh = reloaded.mesh.expect("the record is stored");
        assert_eq!(mesh.broker, "https://broker.example.test:8443");
        assert_eq!(mesh.pins_hex(), vec![primary, next]);

        // A file written before phase 2b has no member and must load as None.
        let legacy = serde_json::json!({ "id": reloaded.id.as_hex(), "name": "Local" });
        fs::write(
            data.join("workspace.json"),
            serde_json::to_vec(&legacy).expect("legacy JSON"),
        )
        .expect("the legacy file is written");
        assert!(
            Workspace::local(&data)
                .expect("the legacy file loads")
                .mesh
                .is_none(),
            "an absent record is not an error"
        );
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn only_an_admin_may_set_or_clear_the_mesh_record_and_the_change_is_audited() {
        let data = tempdir("mesh-admin");
        let mut workspace = Workspace::local(&data).expect("a workspace");
        let audit = audit(&data);
        let pin = summrise_mesh::Identity::generate().public_hex();
        let broker = "https://broker.example.test:8443";

        let member = Principal::member(workspace.id);
        assert!(
            matches!(
                block_on(workspace.set_mesh(
                    &member,
                    broker,
                    std::slice::from_ref(&pin),
                    &data,
                    10,
                    &audit
                )),
                Err(MeshRecordError::NotAdmin)
            ),
            "a member cannot set the record"
        );
        assert!(
            matches!(
                block_on(workspace.clear_mesh(&member, &data, 11, &audit)),
                Err(MeshRecordError::NotAdmin)
            ),
            "a member cannot clear it"
        );
        assert!(workspace.mesh.is_none(), "a refused change changes nothing");

        let admin = Principal::admin(workspace.id);
        block_on(workspace.set_mesh(
            &admin,
            broker,
            std::slice::from_ref(&pin),
            &data,
            12,
            &audit,
        ))
        .expect("an admin sets the record");
        let last = block_on(audit.newest(10))
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(last["kind"], "workspace.mesh");
        assert_eq!(last["actor"], "session");
        let detail = last["detail"].as_str().expect("a detail");
        assert!(detail.contains(broker), "{detail}");
        assert!(detail.contains("pins=1"), "{detail}");
        assert!(!detail.contains(&pin), "the pin is never audited: {detail}");

        assert!(
            block_on(workspace.clear_mesh(&admin, &data, 13, &audit)).expect("an admin clears"),
            "a clear with a record to clear is a change"
        );
        assert!(workspace.mesh.is_none());
        assert!(Workspace::local(&data).expect("reload").mesh.is_none());
        let last = block_on(audit.newest(10))
            .into_iter()
            .next()
            .expect("one audit row");
        let detail = last["detail"].as_str().expect("a detail");
        assert!(detail.contains("cleared"), "{detail}");
        assert!(
            detail.contains(broker),
            "the removed broker is named: {detail}"
        );

        // A second clear has nothing to change and writes no row.
        let rows = block_on(audit.newest(1000)).len();
        assert!(
            !block_on(workspace.clear_mesh(&admin, &data, 14, &audit)).expect("a no-op clear"),
            "nothing to clear is not a change"
        );
        assert_eq!(block_on(audit.newest(1000)).len(), rows, "and no row");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_mesh_record_is_validated_by_the_mesh_broker_policy() {
        let one = summrise_mesh::Identity::generate().public_hex();
        let two = summrise_mesh::Identity::generate().public_hex();
        for (broker, pins) in [
            ("https://broker.example.test:8443", Vec::new()),
            ("http://203.0.113.7:8080", Vec::new()),
            ("http://127.0.0.1:8080", vec![one.clone()]),
            ("https://broker.example.test:8443", vec!["zz".to_owned()]),
            (
                "https://broker.example.test:8443",
                vec![one.clone(), one.clone()],
            ),
            (
                "https://broker.example.test:8443",
                vec![one.clone(), two.clone(), "aa".repeat(32)],
            ),
            ("not an origin", Vec::new()),
        ] {
            assert!(
                matches!(
                    MeshTrust::parse(broker, &pins),
                    Err(MeshRecordError::Invalid(_))
                ),
                "{broker} {pins:?} must be refused"
            );
        }
    }

    #[test]
    fn a_two_pin_record_feeds_a_trust_that_accepts_both() {
        let one = summrise_mesh::Identity::generate().public_hex();
        let two = summrise_mesh::Identity::generate().public_hex();
        let mesh = MeshTrust::parse(
            "https://broker.example.test:8443",
            &[one.clone(), two.clone()],
        )
        .expect("two pins are a rotation");
        assert_eq!(mesh.pins.pins().len(), 2);
        assert_eq!(mesh.pins_hex(), vec![one, two]);
        assert!(
            !mesh.pins.allows_insecure_plaintext(),
            "the record has no insecure escape"
        );
    }
}
