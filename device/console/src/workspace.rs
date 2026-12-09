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

use std::fmt;
use std::fs;
use std::path::Path;

use crate::audit::Audit;
use crate::config::StartupError;

/// The one file that holds the local workspace id.
const WORKSPACE_FILE: &str = "workspace.json";

/// Sixteen random bytes naming one workspace.
///
/// `Copy + Eq` so a principal can compare its workspace with a resource owner without borrowing
/// through a request's lifetime; the bytes are opaque and are only ever put on the wire as hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceId([u8; 16]);

impl WorkspaceId {
    /// Mint a fresh id from the console's OS CSPRNG, truncated to sixteen bytes.
    ///
    /// `random_32` is the same generator sessions, login codes and device tokens use, so this adds
    /// no second RNG stack and no new dependency.
    pub(crate) fn mint() -> Self {
        let bytes = crate::auth::random_32();
        let mut id = [0u8; 16];
        id.copy_from_slice(&bytes[..16]);
        Self(id)
    }

    /// Lowercase hex, no prefix: the form stored on disk and written into denial reports.
    pub(crate) fn as_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Read exactly sixteen bytes back out of the stored hex form.
    pub(crate) fn from_hex(text: &str) -> Option<Self> {
        let bytes = crate::hex::decode_bytes(text)?;
        let id: [u8; 16] = bytes.try_into().ok()?;
        Some(Self(id))
    }
}

impl fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_hex())
    }
}

/// Sixteen bytes naming one principal inside a workspace.
///
/// The owner is the reserved all-zero id, so a session written before principals existed maps to it
/// without a mint-on-load write. A joined principal gets random non-zero bytes. The id is opaque:
/// it is never derived from an email, a device id or a request header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PrincipalId([u8; 16]);

impl PrincipalId {
    /// The workspace owner, the principal every legacy session and edge identity resolves to.
    pub(crate) const OWNER: Self = Self([0u8; 16]);

    /// Mint a fresh, non-zero id from the same CSPRNG that names workspaces and sessions.
    pub(crate) fn mint() -> Self {
        loop {
            let bytes = crate::auth::random_32();
            let mut id = [0u8; 16];
            id.copy_from_slice(&bytes[..16]);
            if id != [0u8; 16] {
                return Self(id);
            }
        }
    }

    /// Lowercase hex, the form stored in a member row and a session row.
    pub(crate) fn as_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Read a stored id. Any length or digit outside 32 hex characters is refused whole; case is
    /// canonicalised so a hand-edited uppercase row is not silently orphaned.
    pub(crate) fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 32
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let bytes = crate::hex::decode_bytes(&text.to_ascii_lowercase())?;
        let id: [u8; 16] = bytes.try_into().ok()?;
        Some(Self(id))
    }

    /// Whether this is the reserved owner id.
    pub(crate) fn is_owner(self) -> bool {
        self == Self::OWNER
    }
}

impl fmt::Display for PrincipalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_hex())
    }
}

impl serde::Serialize for PrincipalId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_hex())
    }
}

impl<'de> serde::Deserialize<'de> for PrincipalId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom("a principal id is 32 hex characters"))
    }
}

/// One persisted member of the workspace.
///
/// `label` is display-only and never an authority: role changes and revocations key on the id.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Member {
    pub(crate) principal: PrincipalId,
    pub(crate) role: Role,
    pub(crate) joined_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
}

/// The on-disk shape of `workspace.json`.
///
/// The id is hex rather than a JSON byte array so the file reads the same as the workspace fields
/// written into sessions, codes, devices and tokens by the ownership tasks that follow.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredWorkspace {
    id: String,
    name: String,
    /// The profile an admin set explicitly. Absent means the principal-count default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    policy: Option<WorkspacePolicy>,
    /// How many distinct principals have joined this workspace. One is the single-owner start.
    #[serde(default = "one_principal")]
    principals: usize,
    /// Device ids an admin has explicitly granted to workspace members. Strict requires one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    granted: Vec<String>,
    /// The grant epoch: a revocation counter every token and grant is minted under.
    ///
    /// Absent in a file written before the field existed, and read as the first epoch: that is the
    /// same rolling-upgrade read as a token row without its own epoch.
    #[serde(default = "one_epoch")]
    grant_epoch: u64,
    /// The member list. Absent in a file written before principals existed: one owner admin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    members: Vec<Member>,
    /// Service-level grants: an admin's ACL over the same-workspace default. Absent in a file
    /// written before the field existed, which reads as no ACL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    service_grants: Vec<ServiceGrant>,
    /// Explicit cross-workspace shares. Absent in an old file, which reads as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shares: Vec<StoredShare>,
    /// The mesh broker record provisioned to enrolled devices. Absent in a file written before
    /// phase 2b, and an older console ignores it on read (serde default) but drops it on its next
    /// write - the rollback runbook keeps a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mesh: Option<StoredMesh>,
}

/// The mesh broker record on disk: where the broker is and which keys it may prove.
///
/// It is the workspace's provisioning source - an admin writes it once and every enrolled
/// device receives it - so it is stored beside the id rather than in each device's file. The
/// pins are public keys, not secrets. The record still carries no insecure escape: a public
/// plaintext broker cannot be written.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredMesh {
    /// The broker's origin, canonicalised when the record was written.
    pub(crate) broker: String,
    /// The keys a client trusts, in trust order: the current one, and the rotation one.
    #[serde(default)]
    pub(crate) pins: Vec<String>,
}

fn one_principal() -> usize {
    1
}

fn one_epoch() -> u64 {
    1
}

/// One service an admin has explicitly allowed on one device: the ACL that narrows the
/// same-workspace default under `strict`.
///
/// The service is a validated name from the protocol crate, stored as its string form so the
/// workspace file stays plain JSON; the route parses it before a row exists.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ServiceGrant {
    pub(crate) device_id: String,
    pub(crate) service: String,
}

/// The on-disk shape of a share: the peer is hex, like every workspace id in a stored row.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct StoredShare {
    id: String,
    peer: String,
    device_id: String,
    service: String,
}

/// One explicit cross-workspace share: one service of one device of this workspace, for one peer
/// workspace.
///
/// It is the only way a foreign caller is admitted. It is recorded and revoked by an admin (each
/// write is one audit row), persisted with the workspace, and never returned on the wire with its
/// peer id: a refusal names no foreign workspace and no node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Share {
    pub(crate) id: String,
    pub(crate) peer: WorkspaceId,
    pub(crate) device_id: String,
    pub(crate) service: String,
}

/// The workspace's trust profile.
///
/// `Open` is the Tailscale-style single-owner default: every member of the workspace may call
/// every service in it. `Strict` is the multi-principal default: a call needs an explicit grant
/// recorded in the workspace. Cross-workspace calls are refused under both, and the calling
/// credential's own allow-list narrows either profile - a profile never widens a token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WorkspacePolicy {
    /// Same-workspace members are callable by default.
    #[default]
    Open,
    /// Same-workspace members need an explicit grant.
    Strict,
}

impl WorkspacePolicy {
    /// The default profile for a workspace with `principals` principals.
    ///
    /// Computed at read time from the persisted principal count (never inferred from a request):
    /// one principal is a single-owner workspace, so `Open`; more than one is `Strict`. An admin's
    /// explicit choice is persisted and wins over this, so a workspace never silently changes
    /// profile once someone has set one.
    pub(crate) fn default_for(principals: usize) -> Self {
        if principals <= 1 {
            Self::Open
        } else {
            Self::Strict
        }
    }

    /// Whether the profile admits a same-workspace call.
    ///
    /// `explicit_grant` is the workspace's recorded grant for the target, not the caller's claim.
    /// A cross-workspace target is refused whatever the profile and whatever the grant.
    pub(crate) fn permits(self, same_workspace: bool, explicit_grant: bool) -> bool {
        same_workspace && (matches!(self, Self::Open) || explicit_grant)
    }

    /// The lowercase name stored on disk and written in an audit row.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Strict => "strict",
        }
    }
}

/// The one call decision, in the order the layers apply.
///
/// 1. the workspace boundary (`same_workspace`): tenancy is the outer rule in both profiles;
/// 2. the workspace profile: `Open` needs nothing more, `Strict` needs an explicit grant;
/// 3. the credential's own allow-list: it narrows in both profiles and can never widen one.
pub(crate) fn permits_call(
    policy: WorkspacePolicy,
    same_workspace: bool,
    explicit_grant: bool,
    credential_allows: bool,
) -> bool {
    credential_allows && policy.permits(same_workspace, explicit_grant)
}

/// The operator's one local workspace: a stable id and a human label.
#[derive(Clone, Debug)]
pub(crate) struct Workspace {
    pub(crate) id: WorkspaceId,
    pub(crate) name: String,
    /// The profile an admin set explicitly; `None` means [`Workspace::effective_policy`] computes
    /// the default from [`Workspace::principals`].
    pub(crate) policy: Option<WorkspacePolicy>,
    /// How many distinct principals have joined. The file records it; this process never invents
    /// a principal from a request header or body.
    pub(crate) principals: usize,
    /// Device ids an admin explicitly granted to workspace members.
    pub(crate) granted: Vec<String>,
    /// The epoch every token and grant minted now carries. A revocation event increments it, and
    /// a credential carrying an older one is stale even inside its own expiry.
    pub(crate) grant_epoch: u64,
    /// The persisted members. Empty means the legacy single-owner workspace; it is materialised on
    /// the first member write, never on load.
    pub(crate) members: Vec<Member>,
    /// The admin's service ACL: each row admits one service on one device under `strict`.
    pub(crate) service_grants: Vec<ServiceGrant>,
    /// Explicit shares to other workspaces: each admits one service of one device.
    pub(crate) shares: Vec<Share>,
    /// The mesh broker record provisioned to devices. `None` means this workspace has none; the
    /// console's own mesh view then falls back to its command line.
    pub(crate) mesh: Option<MeshTrust>,
}

/// A validated mesh record in memory: the canonical broker origin and the keys trusted for it.
///
/// The on-disk and delivery shape is [`StoredMesh`]; this type exists so the one validation (the
/// mesh crate's broker policy, not a second classifier) runs before a record is persisted or
/// handed to a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MeshTrust {
    /// The broker origin, with no trailing slash.
    pub(crate) broker: String,
    /// The pins in trust order, already shape-checked and deduplicated by the mesh crate.
    pub(crate) pins: summrise_mesh::BrokerTrust,
}

impl MeshTrust {
    /// Validate one record: the pins are distinct Ed25519 keys (at most two), and the broker is
    /// an origin the mesh accepts with them.
    ///
    /// The policy is the mesh's own [`summrise_mesh::BrokerEndpoint::parse`] grammar: `https`
    /// needs a pin, plaintext is loopback/private only, and a pin on plaintext is refused. The
    /// pin is appended to the origin because that is how one endpoint carries both.
    pub(crate) fn parse(broker: &str, pins: &[String]) -> Result<Self, MeshRecordError> {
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
    pub(crate) fn pins_hex(&self) -> Vec<String> {
        self.pins
            .pins()
            .iter()
            .map(|pin| crate::hex::encode(pin))
            .collect()
    }

    /// The on-disk and delivery shape of this record.
    pub(crate) fn stored(&self) -> StoredMesh {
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
    pub(crate) fn local(data: &Path) -> Result<Workspace, StartupError> {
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
        };
        persist(&path, &workspace).map_err(|source| StartupError::Registry {
            path: path.clone(),
            reason: format!("cannot write the local workspace id: {source}"),
        })?;
        Ok(workspace)
    }

    /// A deterministic workspace for the ownership tests; never used to mint a real identity.
    #[cfg(test)]
    pub(crate) fn fixture(seed: u8) -> Workspace {
        Workspace {
            id: WorkspaceId([seed; 16]),
            name: format!("fixture-{seed}"),
            policy: None,
            principals: 1,
            granted: Vec::new(),
            grant_epoch: 1,
            members: Vec::new(),
            service_grants: Vec::new(),
            shares: Vec::new(),
            mesh: None,
        }
    }

    /// The principal count the profile computes from: the member list when one exists, else the
    /// legacy persisted count (one for a single-owner workspace).
    pub(crate) fn principal_count(&self) -> usize {
        if self.members.is_empty() {
            self.principals.max(1)
        } else {
            self.members.len().max(1)
        }
    }

    /// The members in force, materialising the legacy owner without writing it. This is the dual
    /// read: an old file becomes one admin member in memory and stays byte-identical on disk.
    pub(crate) fn effective_members(&self) -> Vec<Member> {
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
    fn materialise(&mut self) {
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
    pub(crate) fn effective_policy(&self) -> WorkspacePolicy {
        self.policy
            .unwrap_or_else(|| WorkspacePolicy::default_for(self.principal_count()))
    }

    /// Whether the workspace records an explicit grant for `device_id`.
    pub(crate) fn has_grant(&self, device_id: &str) -> bool {
        self.granted.iter().any(|granted| granted == device_id)
    }

    /// Whether a call to `device_id` may proceed: the device is in this workspace (the caller
    /// looked it up in the workspace-scoped registry) and the profile admits it.
    pub(crate) fn permits_device(&self, device_id: &str) -> bool {
        permits_call(
            self.effective_policy(),
            true,
            self.has_grant(device_id),
            true,
        )
    }
}

/// Write the one `workspace.mesh` audit row a record change earns.
async fn record_mesh_change(change: &MeshChange, now_ms: u64, audit: &Audit) {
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
    })
}

/// Persist the id atomically, with no backup copy of a signed-out identity.
fn persist(path: &Path, workspace: &Workspace) -> std::io::Result<()> {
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
        },
    )
}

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

    fn tempdir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("summrise-ws-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn a_minted_id_is_random_stable_and_hex() {
        let a = WorkspaceId::mint();
        let b = WorkspaceId::mint();
        assert_ne!(a, b, "two mints are independent random values");

        let hex = a.as_hex();
        assert_eq!(
            hex.len(),
            32,
            "sixteen bytes encode to thirty-two hex digits"
        );
        assert!(
            hex.chars().all(|c| c.is_ascii_hexdigit()),
            "the id is plain lowercase hex"
        );
        assert_eq!(a.as_hex(), hex, "the encoding is stable");
        assert_eq!(a.to_string(), hex, "Display is the hex form");
        let copy = a;
        assert_eq!(copy, a, "WorkspaceId is Copy + Eq");
    }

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
    fn the_default_profile_follows_the_principal_count() {
        assert_eq!(
            WorkspacePolicy::default_for(1),
            WorkspacePolicy::Open,
            "a single-owner workspace is open"
        );
        assert_eq!(
            WorkspacePolicy::default_for(2),
            WorkspacePolicy::Strict,
            "a workspace with a second principal is strict"
        );
        assert_eq!(
            WorkspacePolicy::default_for(0),
            WorkspacePolicy::Open,
            "an empty workspace has no second principal to protect"
        );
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
    fn open_admits_a_same_workspace_member_and_strict_needs_a_grant() {
        assert!(
            WorkspacePolicy::Open.permits(true, false),
            "open: same workspace, no grant needed"
        );
        assert!(
            !WorkspacePolicy::Strict.permits(true, false),
            "strict: same workspace is not enough without a grant"
        );
        assert!(
            WorkspacePolicy::Strict.permits(true, true),
            "strict: an explicit grant admits the call"
        );
    }

    #[test]
    fn cross_workspace_is_refused_in_both_profiles_even_with_a_grant() {
        for policy in [WorkspacePolicy::Open, WorkspacePolicy::Strict] {
            assert!(
                !policy.permits(false, false),
                "{policy:?}: another workspace is never admitted"
            );
            assert!(
                !policy.permits(false, true),
                "{policy:?}: a grant does not cross the workspace boundary"
            );
        }
    }

    #[test]
    fn the_token_allow_list_narrows_both_profiles_and_never_widens_one() {
        for policy in [WorkspacePolicy::Open, WorkspacePolicy::Strict] {
            assert!(
                !permits_call(policy, true, true, false),
                "{policy:?}: a target outside the token's own list is refused"
            );
            assert!(
                permits_call(policy, true, true, true),
                "{policy:?}: the token list cannot add a rule, only remove targets"
            );
        }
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
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(future)
    }

    fn audit(data: &Path) -> Audit {
        Audit::new(data, 1 << 20)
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
