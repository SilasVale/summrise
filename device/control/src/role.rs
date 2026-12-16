//! The hosted control role: one hub's workspace stores, opened once under the single-writer
//! lock, bound to the hub's own node id, and minting only under an epoch subkey that chains to
//! the pinned root at the workspace's epoch. It holds no root seed and no HTTP listener; the
//! hub entry mounts [`crate::serve`] over its [`ControlState`](crate::serve::state::ControlState).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use ed25519_dalek::{Signer, VerifyingKey};
use summrise_protocol::enrollment::EnrollmentEnvelope;
use summrise_protocol::subkey::{Subkey, SubkeyCertificate};

use crate::assertion::{Caller, MintRefusal, MintRequest, Minted};
use crate::audit::ControlAudit;
use crate::codes::EnrollmentCodes;
use crate::config::{ControlConfig, ControlConfigError, StartupError};
use crate::devices::DeviceRegistry as Devices;
use crate::grants::{GrantEnvelope, GrantError, SignedGrant, VerifyAuthority, VerifyError};
use crate::joins::JoinCodes;
use crate::router::{issue_route_for_subkey, GrantRefusal, TargetGrantInput};
use crate::store;
use crate::store::lock::{LockError, LockGuard};
use crate::tokens::Tokens;
use crate::workspace::Workspace;
use crate::{connections, control_plane, hex, revocations};

/// How the hub opens its control store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    /// Start a hub on the recorded binding: a fresh store binds to this hub; an existing store
    /// must already name this hub (unbound or another hub refuses).
    Open,
    /// `--designate-hub`: bind (or rebind) the store to this hub's node id. Writes the binding
    /// only after the subkey chain check passes.
    Designate,
}

/// Why the control role refused to start. Every variant writes nothing and releases the lock.
#[derive(Debug)]
pub enum OpenError {
    /// Another process holds `<control>/control.lock`.
    Locked,
    /// A hosted store could not be created, read or parsed; the control role never quarantines
    /// and remints a hosted workspace.
    Store(String),
    /// A configuration file (`--subkey-key-file` / `--subkey-certificate-file`) was unusable or
    /// its chain did not verify at the workspace's epoch under the floor.
    Config(ControlConfigError),
    /// An existing store carries no `workspace.hub` binding yet: run `--designate-hub` or the
    /// deploy transform before opening it as a hub.
    HubUnbound,
    /// The store is bound to another hub node id.
    HubMismatch { recorded: String, own: String },
    /// The hub's node id is not the canonical 64-lowercase-hex device key.
    InvalidHubNodeId,
    /// A console-era workspace still at epoch 0 is root-only; the subkey-only control role cannot
    /// open or mint for it (M4 ceremony must first initialize an epoch >= 1 subkey).
    LegacyEpoch,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Locked => f.write_str("the control store is already open by another process"),
            OpenError::Store(reason) => write!(f, "the control store was refused: {reason}"),
            OpenError::Config(error) => write!(f, "the control configuration was refused: {error}"),
            OpenError::HubUnbound => f.write_str(
                "the hosted workspace has no hub binding yet; run the hub designation/transform",
            ),
            OpenError::HubMismatch { recorded, own } => write!(
                f,
                "the hosted workspace is bound to hub node {recorded}, not this hub node {own}"
            ),
            OpenError::InvalidHubNodeId => {
                f.write_str("the hub node id is not a canonical 64-hex device key")
            }
            OpenError::LegacyEpoch => f.write_str(
                "the hosted workspace is at legacy epoch 0 (root-only); the subkey-only control role cannot open it",
            ),
        }
    }
}

impl std::error::Error for OpenError {}

impl OpenError {
    /// The closed refusal code a hub boot prints once and tests assert.
    ///
    /// A configuration refusal keeps the control configuration's own code
    /// (`root_anchor_missing`, `subkey_chain_invalid`, ...); the store refusals map to the
    /// hub store's closed names (`hub_store_locked` / `hub_store_invalid` / `hub_unbound` /
    /// `hub_mismatch` / `legacy_epoch0`).
    pub fn code(&self) -> &'static str {
        match self {
            OpenError::Locked => "hub_store_locked",
            OpenError::Store(_) => "hub_store_invalid",
            OpenError::Config(error) => error.code(),
            OpenError::HubUnbound => "hub_unbound",
            OpenError::HubMismatch { .. } => "hub_mismatch",
            OpenError::InvalidHubNodeId => "hub_store_invalid",
            OpenError::LegacyEpoch => "legacy_epoch0",
        }
    }
}

impl From<ControlConfigError> for OpenError {
    fn from(error: ControlConfigError) -> Self {
        OpenError::Config(error)
    }
}

impl From<StartupError> for OpenError {
    fn from(error: StartupError) -> Self {
        OpenError::Store(error.to_string())
    }
}

/// What a fresh or designated hub receives once: its own device row and enrollment credential.
#[derive(Clone, Debug)]
pub struct HubEnrollment {
    /// The hub's own device row.
    pub device: crate::devices::Device,
    /// The one-time plaintext channel token (shown once; only its hash is stored).
    pub token: Option<String>,
    /// The signed enrollment credential for the hub device.
    pub enrollment: EnrollmentEnvelope,
    /// The epoch subkey certificate, always present in the subkey-only role.
    pub subkey: Option<SubkeyCertificate>,
    /// When the self-enrollment was created, Unix milliseconds.
    pub created: u64,
    /// The workspace id, lowercase hex.
    pub workspace: String,
    /// The workspace epoch the credential was minted at.
    pub grant_epoch: u64,
}

/// The hub's recorded designation facts.
#[derive(Clone, Debug)]
pub struct Designation {
    /// The hub node id the store is bound to.
    pub hub_node_id: String,
    /// The workspace id, lowercase hex.
    pub workspace: String,
    /// The workspace epoch at designation.
    pub grant_epoch: u64,
    /// When the binding was recorded, Unix milliseconds.
    pub created_at_ms: u64,
}

/// What one removal did, for the handler's audit and the caller's answer.
#[derive(Clone, Debug, Default)]
pub struct RemoveOutcome {
    /// Token ids revoked because they were scoped to the removed device.
    pub revoked_tokens: Vec<String>,
    /// The new workspace epoch after the removal's bump (unchanged if the bump failed to persist).
    pub epoch: u64,
    /// The mesh peer-revocation snapshot epoch, when one was appended.
    pub revocation_epoch: Option<u64>,
    /// Whether the subkey was reloaded for the new epoch.
    pub subkey_reloaded: bool,
}

/// Why a removal failed closed.
#[derive(Debug)]
pub enum RemoveError {
    /// The device is not in this workspace (another workspace's id is answered the same).
    NotFound,
    /// The registry refusal code (closed wire code) when the row belongs elsewhere or is unwritable.
    Refused(&'static str),
}

impl std::fmt::Display for RemoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoveError::NotFound => f.write_str("no such device"),
            RemoveError::Refused(code) => write!(f, "the device was not removed: {code}"),
        }
    }
}

impl std::error::Error for RemoveError {}

/// What kind of signed control fact a sink receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFactKind {
    /// The workspace grant epoch moved.
    Epoch,
    /// The peer revocation snapshot moved.
    Revocations,
}

/// One signed control fact for the mesh (M3b §5.7). `frame` is a JSON protocol frame carrying a
/// `control` or `revocations` member signed by the current epoch subkey; the sink decides whether
/// to publish/broadcast it (hub-role/Step7 own delivery, M3b only exposes the seam).
#[derive(Clone, Debug)]
pub struct ControlFact {
    /// Which fact moved.
    pub kind: ControlFactKind,
    /// The workspace id, lowercase hex.
    pub workspace: String,
    /// The fact's own epoch (workspace epoch for `Epoch`, revocation epoch for `Revocations`).
    pub epoch: u64,
    /// The control-only protocol frame JSON, already signed.
    pub frame: String,
}

/// The seam the hub boot wires to publish signed control facts (mesh/Step7/M5 delivery).
pub trait ControlFactSink: Send + Sync {
    /// Publish one signed fact. Best effort: the sink logs its own failures.
    fn publish(&self, fact: ControlFact);
}

/// One open hub control role. All state lives behind interior locks; the role value is wrapped in
/// an `Arc` by [`crate::serve::state::ControlState`].
pub struct ControlRole {
    /// The configuration this role opened with.
    pub config: ControlConfig,
    /// The resolved control store root (`<data>/control`).
    pub control_dir: PathBuf,
    /// The pinned workspace root public key (the subkey chain anchor).
    pub root_anchor: VerifyingKey,
    /// The hub's own node id (canonical 64 lowercase hex).
    pub hub_node_id: String,
    /// The held single-writer lock.
    pub lock: LockGuard,
    /// The current epoch subkey (also the cert the workspace epoch expects).
    pub subkey: RwLock<Subkey>,
    /// The hosted workspace (`workspace.json`), including `hub`.
    pub workspace: Mutex<Workspace>,
    /// Serialises the workspace admin writers across persist + audit.
    pub workspace_write: tokio::sync::Mutex<()>,
    /// Enrolled devices.
    pub devices: Mutex<Devices>,
    /// Permanent API tokens.
    pub tokens: Mutex<Tokens>,
    /// One-time enrollment codes.
    pub codes: Mutex<EnrollmentCodes>,
    /// One-time join codes.
    pub joins: Mutex<JoinCodes>,
    /// Saved connection presets.
    pub connections: Mutex<connections::Connections>,
    /// Signed peer-revocation snapshot.
    pub revocations: revocations::Revocations,
    /// The hub's own enrollment, when this open created/designated it.
    pub hub_enrollment: Mutex<Option<HubEnrollment>>,
    /// The recorded designation facts.
    pub designation: Mutex<Option<Designation>>,
    /// The fact-publishing seam, wired by the hub boot.
    pub fact_sink: Mutex<Option<Arc<dyn ControlFactSink>>>,
}

impl ControlRole {
    /// Open the hosted control role under `control_dir`.
    ///
    /// Order: single-writer lock -> strict workspace load (fresh held in memory at epoch 1) ->
    /// hub binding -> subkey chain check at the workspace epoch under `min_epoch` -> validate the
    /// other hosted files -> persist a fresh/designated binding -> load the rest -> anchor-load
    /// the revocation snapshot -> self-enroll the hub. A refusal writes nothing and drops the lock.
    pub fn open(
        control_dir: &Path,
        config: &ControlConfig,
        hub_node_id: &str,
        root_anchor: &VerifyingKey,
        mode: OpenMode,
        now_ms: u64,
    ) -> Result<ControlRole, OpenError> {
        if hex::decode_32(hub_node_id).is_none()
            || hex::encode(&hex::decode_32(hub_node_id).expect("checked")) != hub_node_id
        {
            return Err(OpenError::InvalidHubNodeId);
        }
        let lock = LockGuard::acquire(control_dir).map_err(|error| match error {
            LockError::Locked => OpenError::Locked,
            LockError::Io(error) => {
                OpenError::Store(format!("cannot take the control lock: {error}"))
            }
        })?;

        // Legacy epoch-0 console workspace: detect before the clamp in the store model hides it.
        let raw_path = control_dir.join("workspace.json");
        if let Ok(bytes) = std::fs::read(&raw_path) {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if value.get("grant_epoch").and_then(|v| v.as_u64()) == Some(0) {
                    return Err(OpenError::LegacyEpoch);
                }
            }
        }

        let (mut workspace, fresh) = match Workspace::load_strict(control_dir)? {
            Some(workspace) => (workspace, false),
            None => (Workspace::fresh(), true),
        };

        // Hub binding. Fresh binds in either mode (after the chain check); an existing store
        // must already name this hub for Open, or be explicitly designated.
        let mut binding_changed = false;
        if fresh {
            workspace.hub = Some(hub_node_id.to_owned());
            binding_changed = true;
        } else {
            match (&workspace.hub, mode) {
                (_, OpenMode::Designate) => {
                    if workspace.hub.as_deref() != Some(hub_node_id) {
                        workspace.hub = Some(hub_node_id.to_owned());
                        binding_changed = true;
                    }
                }
                (Some(recorded), OpenMode::Open) if recorded != hub_node_id => {
                    return Err(OpenError::HubMismatch {
                        recorded: recorded.clone(),
                        own: hub_node_id.to_owned(),
                    });
                }
                (None, OpenMode::Open) => return Err(OpenError::HubUnbound),
                _ => {}
            }
        }
        if workspace.grant_epoch == 0 {
            return Err(OpenError::LegacyEpoch);
        }

        // The subkey chain check at the workspace's own epoch, under the configured floor, before
        // any write: a broken/expired/floor-below/wrong-epoch certificate refuses startup.
        let subkey = config.load_subkey(root_anchor, workspace.grant_epoch, now_ms)?;

        // Validate the other hosted files strictly (parse only) before the binding write, so a
        // malformed file refuses the designation without leaving a half-bound store.
        strict_hosted_files(control_dir, fresh)?;

        if binding_changed {
            crate::store::create_data_dir(control_dir).map_err(|source| {
                OpenError::Store(format!("cannot create the control dir: {source}"))
            })?;
            store::workspace::store::persist(&control_dir.join("workspace.json"), &workspace)
                .map_err(|source| {
                    OpenError::Store(format!("cannot write workspace.json: {source}"))
                })?;
        }

        // Load the remaining hosted stores. They read the workspace file above (present now), and
        // an absent file is the empty start.
        let devices = Devices::load(control_dir).map_err(OpenError::from)?;
        let tokens = Tokens::load(control_dir).map_err(OpenError::from)?;
        let codes = EnrollmentCodes::load(control_dir).map_err(OpenError::from)?;
        let joins = JoinCodes::load(control_dir).map_err(OpenError::from)?;
        let connections = connections::Connections::load(control_dir).map_err(OpenError::from)?;
        let revocations = revocations::Revocations::load_anchored(
            control_dir,
            root_anchor,
            &workspace.id.as_hex(),
            subkey.min_epoch,
            now_ms,
        );

        let role = ControlRole {
            config: config.clone(),
            control_dir: control_dir.to_path_buf(),
            root_anchor: *root_anchor,
            hub_node_id: hub_node_id.to_owned(),
            lock,
            subkey: RwLock::new(subkey),
            workspace: Mutex::new(workspace),
            workspace_write: tokio::sync::Mutex::new(()),
            devices: Mutex::new(devices),
            tokens: Mutex::new(tokens),
            codes: Mutex::new(codes),
            joins: Mutex::new(joins),
            connections: Mutex::new(connections),
            revocations,
            hub_enrollment: Mutex::new(None),
            designation: Mutex::new(None),
            fact_sink: Mutex::new(None),
        };
        if binding_changed {
            *role.designation.lock().expect("designation lock") = Some(Designation {
                hub_node_id: hub_node_id.to_owned(),
                workspace: role.workspace_id().as_hex(),
                grant_epoch: role.grant_epoch(),
                created_at_ms: now_ms,
            });
        }
        // Self-enroll the hub when the store is fresh/designated or the hub row is missing; an
        // existing store already holding the row keeps its historical enrollment facts.
        let has_hub_row = role
            .devices
            .lock()
            .expect("devices lock")
            .get_for(hub_node_id, &role.workspace_id())
            .is_some();
        if fresh || binding_changed || !has_hub_row {
            let enrollment = role.self_enroll_hub(now_ms)?;
            *role.hub_enrollment.lock().expect("hub enrollment lock") = Some(enrollment);
        }
        Ok(role)
    }

    /// Self-enroll the hub's own device row and mint its enrollment credential. Idempotent on the
    /// registry row (a re-open refreshes last-seen); the plaintext token is returned once.
    pub fn self_enroll_hub(&self, now_ms: u64) -> Result<HubEnrollment, OpenError> {
        let workspace = self.workspace();
        let token = crate::auth::random_32();
        let device = self
            .devices
            .lock()
            .expect("devices lock")
            .register(
                &self.hub_node_id,
                &self.hub_node_id,
                Some("hub".to_owned()),
                &token,
                now_ms,
            )
            .map_err(|error| {
                OpenError::Store(format!("cannot enroll the hub device: {error:?}"))
            })?;
        let minted = control_plane::mint_subkey_only(
            &self.root_anchor,
            &self.subkey(),
            &workspace.id.as_hex(),
            &self.hub_node_id,
            &self.hub_node_id,
            workspace.grant_epoch,
            now_ms,
        )
        .map_err(|_| OpenError::Store("cannot sign the hub enrollment".to_owned()))?;
        Ok(HubEnrollment {
            device,
            token: Some(hex::encode(&token)),
            enrollment: minted.envelope,
            subkey: minted.subkey,
            created: now_ms,
            workspace: workspace.id.as_hex(),
            grant_epoch: workspace.grant_epoch,
        })
    }

    /// The workspace's node id binding was designated during open.
    pub fn designation(&self) -> Option<Designation> {
        self.designation.lock().expect("designation lock").clone()
    }

    /// The hub's enrollment facts, when this role created/designated them.
    pub fn hub_enrollment(&self) -> Option<HubEnrollment> {
        self.hub_enrollment
            .lock()
            .expect("hub enrollment lock")
            .clone()
    }

    /// Install the signed-control-fact sink (hub boot wires mesh/Step7 delivery).
    pub fn set_fact_sink(&self, sink: Arc<dyn ControlFactSink>) {
        *self.fact_sink.lock().expect("fact sink lock") = Some(sink);
    }

    /// The current epoch subkey, cloned out of its lock.
    pub fn subkey(&self) -> Subkey {
        self.subkey.read().expect("subkey lock").clone()
    }

    /// Replace the in-memory leaf subkey (tests / M5 seam); callers normally use
    /// [`Self::reload_subkey`] so the chain is checked at the workspace epoch under the floor.
    pub fn set_subkey(&self, subkey: Subkey) {
        *self.subkey.write().expect("subkey lock") = subkey;
    }

    /// Re-read the configured subkey files and chain-check them at the current workspace epoch
    /// under the configured floor. A failure leaves the previous subkey in place and returns the
    /// typed error; a successful reload swaps the leaf in memory.
    pub fn reload_subkey(&self, now_ms: u64) -> Result<Subkey, ControlConfigError> {
        let epoch = self.grant_epoch();
        let loaded = self.config.load_subkey(&self.root_anchor, epoch, now_ms)?;
        *self.subkey.write().expect("subkey lock") = loaded.clone();
        Ok(loaded)
    }

    /// The hosted workspace snapshot (clone out of its short lock).
    pub fn workspace(&self) -> Workspace {
        self.workspace.lock().expect("workspace lock").clone()
    }

    /// The one workspace id.
    pub fn workspace_id(&self) -> crate::workspace::WorkspaceId {
        self.workspace.lock().expect("workspace lock").id
    }

    /// The current grant epoch.
    pub fn grant_epoch(&self) -> u64 {
        self.workspace.lock().expect("workspace lock").grant_epoch
    }

    /// The pinned workspace root public key.
    pub fn root_anchor(&self) -> VerifyingKey {
        self.root_anchor
    }

    /// The hub's node id.
    pub fn hub_node_id(&self) -> &str {
        &self.hub_node_id
    }

    /// The signed peer-revocation snapshot, copied out.
    pub fn revocation_snapshot(&self) -> Option<summrise_protocol::PeerRevocationsV1> {
        self.revocations.snapshot()
    }

    /// The current revocation frame, when a snapshot exists.
    pub fn revocation_frame(&self) -> Option<String> {
        self.revocations.frame()
    }

    /// A signed current-epoch control fact as a protocol frame: no root arm. `None` when the
    /// subkey does not chain at `epoch` (the caller publishes nothing).
    pub fn signed_control_frame(&self, epoch: u64, now_ms: u64) -> Option<String> {
        let fact = crate::mint::control_fact::sign_control_fact(
            &self.root_anchor,
            &self.subkey(),
            &self.workspace_id().as_hex(),
            epoch,
            now_ms,
        )?;
        crate::mint::control_fact::control_frame(&fact)
    }

    /// Reload the subkey when the workspace epoch moved past the installed certificate's epoch,
    /// then return the subkey to sign with. A failed reload leaves the old leaf, whose chain check
    /// at the new epoch then refuses closed (`SubkeyInvalid`): never a root fallback.
    fn subkey_for_epoch(&self, now_ms: u64) -> Subkey {
        let epoch = self.grant_epoch();
        let current = self.subkey();
        if current.certificate.epoch == epoch {
            return current;
        }
        match self.reload_subkey(now_ms) {
            Ok(loaded) => loaded,
            Err(_) => current,
        }
    }

    /// Mint a principal assertion under the current epoch subkey (holder-bound, strict/scope rules
    /// ported from the console's `mint_with`). No root arm exists here.
    pub fn mint_assertion(
        &self,
        caller: &Caller,
        request: &MintRequest,
        now_ms: u64,
    ) -> Result<Minted, MintRefusal> {
        let subkey = self.subkey_for_epoch(now_ms);
        let workspace = self.workspace();
        crate::assertion::mint_subkey_only(
            &self.root_anchor,
            &subkey,
            caller,
            request,
            &workspace,
            now_ms,
        )
    }

    /// Mint one epoch-bearing grant for a device under the current epoch subkey.
    #[allow(clippy::too_many_arguments)]
    pub fn mint_grant(
        &self,
        device_id: &str,
        tools: Vec<String>,
        expires_in_s: u64,
        allow_destructive: bool,
        now_ms: u64,
    ) -> Result<SignedGrant, GrantError> {
        let subkey = self.subkey_for_epoch(now_ms);
        let epoch = self.grant_epoch();
        crate::grants::sign_for_device_subkey(
            &self.root_anchor,
            &subkey,
            device_id,
            tools,
            expires_in_s,
            allow_destructive,
            now_ms,
            epoch,
        )
    }

    /// Mint the enrollment credential for a freshly registered device at the current epoch.
    pub fn mint_enrollment(
        &self,
        node: &str,
        peer_key: &str,
        now_ms: u64,
    ) -> Result<control_plane::MintedEnrollment, summrise_protocol::enrollment::EnrollmentError>
    {
        let subkey = self.subkey_for_epoch(now_ms);
        let epoch = self.grant_epoch();
        control_plane::mint_subkey_only(
            &self.root_anchor,
            &subkey,
            &self.workspace_id().as_hex(),
            node,
            peer_key,
            epoch,
            now_ms,
        )
    }

    /// Sign one route grant under the current epoch subkey. `input.grant_epoch` must be the
    /// current workspace epoch; the chain check at that epoch refuses a stale one. The subkey
    /// is reloaded when the workspace epoch has moved past the installed certificate's, exactly
    /// as the other mint wrappers do; a failed reload leaves the old leaf, whose chain check
    /// refuses closed (`SubkeyInvalid`) - never a root fallback.
    pub fn mint_route(
        &self,
        input: TargetGrantInput<'_>,
    ) -> Result<crate::router::IssuedRoute, GrantRefusal> {
        let subkey = self.subkey_for_epoch(input.now_ms);
        issue_route_for_subkey(input, &self.root_anchor, &subkey)
    }

    /// Verify a presented grant against this role's root anchor and configured subkey chain.
    /// A root-signed legacy grant verifies against the pinned root (no root seed is held); a
    /// subkey-signed grant is chain-checked at the grant's own epoch under the floor. Returns
    /// which authority verified and, when a subkey did, the certificate the caller carries
    /// beside the forwarded grant. No refusal ever falls back or names key material.
    pub fn verify_grant(
        &self,
        envelope: &GrantEnvelope,
        device_id: &str,
        now_ms: u64,
    ) -> Result<(VerifyAuthority, Option<SubkeyCertificate>), VerifyError> {
        let subkey = self.subkey_for_epoch(now_ms);
        let authority = crate::grants::verify_anchored(
            &self.root_anchor,
            Some(&subkey),
            envelope,
            device_id,
            now_ms,
            self.grant_epoch(),
        )?;
        let certificate = match authority {
            // M4b root-acceptance arm: a root-signed legacy grant verifies under the root
            // anchor and travels with no certificate; M4b refuses it here instead of returning
            // `None`. M4a keeps the arm and adds no other root-accept path.
            VerifyAuthority::Root => None,
            VerifyAuthority::Subkey => Some(subkey.certificate.clone()),
        };
        Ok((authority, certificate))
    }

    /// Append one peer to the signed revocation snapshot at `signed_epoch` under the current
    /// subkey (the pre-bump workspace epoch when called from a removal). Publishes the revocation
    /// fact through the sink.
    pub fn revoke_peer(
        &self,
        peer_id: &str,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<Option<u64>, revocations::ConsoleRevocationError> {
        let subkey = self.subkey();
        let workspace = self.workspace_id().as_hex();
        let epoch = self.revocations.revoke_anchored(
            peer_id,
            now_ms,
            &self.root_anchor,
            &workspace,
            &subkey,
            signed_epoch,
        )?;
        if let Some(epoch) = epoch {
            self.publish_revocation_fact(&workspace, epoch);
        }
        Ok(epoch)
    }

    /// Remove a device in this workspace: forget its registry row, revoke its tokens, bump the
    /// workspace epoch (persisted), append its mesh peer revocation under the pre-bump epoch, and
    /// publish the control facts. No `SUMMRISE_NODE` gate: device id and mesh peer id are one key.
    pub async fn remove_device(
        &self,
        device_id: &str,
        now_ms: u64,
        audit: &dyn ControlAudit,
    ) -> Result<RemoveOutcome, RemoveError> {
        let workspace_id = self.workspace_id();
        let removed = self
            .devices
            .lock()
            .expect("devices lock")
            .remove_for(device_id, &workspace_id)
            .map_err(|error| match error {
                crate::devices::RegisterError::WorkspaceDenied(code) => RemoveError::Refused(code),
                _ => RemoveError::Refused("registry_unwritable"),
            })?;
        if !removed {
            return Err(RemoveError::NotFound);
        }
        audit.fleet_changed();
        let revoked_tokens: Vec<String> = match self
            .tokens
            .lock()
            .expect("tokens lock")
            .revoke_for_device_for(device_id, &workspace_id)
        {
            Ok(revoked) => revoked.into_iter().map(|token| token.id).collect(),
            Err(_) => Vec::new(),
        };
        // Console order: one `token_revoke` row per token the removed device held, before the
        // epoch-bump row and the invalidation fact.
        for _ in &revoked_tokens {
            audit
                .append(&crate::audit::Entry {
                    ts_ms: now_ms,
                    kind: "token_revoke",
                    device_id: Some(device_id),
                    status: 204,
                    detail: Some("device_removed"),
                    tool: None,
                    token_id: None,
                    caller: None,
                    trace: None,
                    txn: None,
                    machine_seq: None,
                    actor: None,
                })
                .await;
        }
        audit.tokens_changed();

        let _write = self.workspace_write.lock().await;
        let mut workspace = self.workspace();
        let principal = crate::workspace::Principal::admin(workspace_id);
        let pre_bump_epoch = workspace.grant_epoch;
        let mut outcome = RemoveOutcome {
            revoked_tokens,
            epoch: pre_bump_epoch,
            revocation_epoch: None,
            subkey_reloaded: false,
        };
        let bumped = match workspace
            .bump_grant_epoch(&principal, &self.control_dir, now_ms, audit)
            .await
        {
            Ok(epoch) => {
                *self.workspace.lock().expect("workspace lock") = workspace;
                outcome.epoch = epoch;
                Some(epoch)
            }
            Err(error) => {
                eprintln!("summrise-control: the grant epoch was not bumped after removing {device_id}: {error:?}");
                None
            }
        };
        // The revocation snapshot is signed at the pre-bump epoch, so it must be appended
        // while the installed subkey is still the pre-bump one (before any reload).
        match self.revoke_peer(device_id, pre_bump_epoch, now_ms) {
            Ok(epoch) => outcome.revocation_epoch = epoch,
            Err(error) => {
                eprintln!("summrise-control: the peer revocation was not recorded for {device_id}: {error:?}")
            }
        }
        // The N+1 subkey is loaded after both pre-bump facts; the epoch fact can only be
        // signed once that subkey is installed, so publish it after the reload. A failed
        // reload leaves the old leaf and publishes no epoch fact (no root fallback).
        outcome.subkey_reloaded = self.reload_subkey(now_ms).is_ok();
        if let Some(epoch) = bumped {
            self.publish_epoch_fact(epoch, now_ms);
        }
        Ok(outcome)
    }

    /// Publish one epoch fact through the sink (after a bump/designate).
    pub fn publish_epoch_fact(&self, epoch: u64, now_ms: u64) {
        if let Some(frame) = self.signed_control_frame(epoch, now_ms) {
            self.publish(ControlFact {
                kind: ControlFactKind::Epoch,
                workspace: self.workspace_id().as_hex(),
                epoch,
                frame,
            });
        }
    }

    /// Publish one revocation fact through the sink.
    pub fn publish_revocation_fact(&self, workspace: &str, epoch: u64) {
        if let Some(frame) = self.revocations.frame() {
            self.publish(ControlFact {
                kind: ControlFactKind::Revocations,
                workspace: workspace.to_owned(),
                epoch,
                frame,
            });
        }
    }

    fn publish(&self, fact: ControlFact) {
        if let Some(sink) = self.fact_sink.lock().expect("fact sink lock").clone() {
            sink.publish(fact);
        }
    }

    /// Sign the current epoch fact with the current subkey and return it as raw frame JSON.
    pub fn epoch_frame(&self, now_ms: u64) -> Option<String> {
        let epoch = self.grant_epoch();
        self.signed_control_frame(epoch, now_ms)
    }

    /// Sign one assertion for a verified principal holder (used by the mint handler / identity).
    pub fn sign_bytes(&self, message: &[u8], now_ms: u64) -> Option<String> {
        let subkey = self.subkey_for_epoch(now_ms);
        Some(hex::encode(&subkey.key.sign(message).to_bytes()))
    }
}

/// Strictly parse the hosted JSON files other than `workspace.json` before a binding write.
/// Absent files are the empty start; a file that exists but is not the shape its loader expects
/// refuses the open (the control role never quarantines and starts empty).
fn strict_hosted_files(control_dir: &Path, fresh: bool) -> Result<(), OpenError> {
    if fresh {
        return Ok(());
    }
    let check = |name: &str, parse: &dyn Fn(&[u8]) -> bool| -> Result<(), OpenError> {
        let path = control_dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => {
                if parse(&bytes) {
                    Ok(())
                } else {
                    Err(OpenError::Store(format!(
                        "{} exists but is not the shape its loader expects",
                        path.display()
                    )))
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(OpenError::Store(format!(
                "cannot read {}: {error}",
                path.display()
            ))),
        }
    };
    check("tokens.json", &|bytes| {
        serde_json::from_slice::<Vec<crate::tokens::Token>>(bytes).is_ok()
    })?;
    check("codes.json", &|bytes| {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    })?;
    check("join-codes.json", &|bytes| {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    })?;
    check("connections.json", &|bytes| {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    })?;
    check("devices.json", &|bytes| {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    })?;
    check("peer-revocations.json", &|bytes| {
        serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    })?;
    Ok(())
}
