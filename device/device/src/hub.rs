//! Hub role wiring: the one place the hub boot opens the control role and assembles the hub
//! entry's in-process facts.
//!
//! The role is decided by `<data>/role.json` (see [`crate::config::RoleConfig`]); this module
//! only acts on it. A node never calls [`open`] past the role check and never touches a control
//! store or the entry listener. A hub opens the control role (single-writer lock, workspace hub
//! binding, subkey chain at the workspace epoch under the configured floor, hub self-enrollment)
//! before the entry binds, and any failure there is a startup refusal (no partial hub).
//!
//! `--designate-hub` is the one-shot hub-move step: it opens the same store in [`OpenMode::Designate`],
//! binds `workspace.hub` to this device's own node id, self-enrolls the hub if the row is absent,
//! writes one audit row, prints the inventory and exits. It never bumps the epoch and never
//! starts a listener.

mod login_link;

use std::ffi::OsString;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::VerifyingKey;
use summrise_control::audit::{ControlAudit, Entry as AuditEntry};
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::identity::{ControlIdentity, ExchangeCredential};
use summrise_control::role::{
    ControlFact, ControlFactKind, ControlFactSink, ControlRole, OpenMode,
};
use summrise_control::serve::{
    CachedRouteBroker, ControlState, DayView, FleetDay, MeshRouteBroker, SelfPresence,
};
use summrise_control::workspace::WorkspaceId;
use summrise_mesh::Identity;
use summrise_protocol::{EntryCall, EntryReply, ENTRY_OP_EXCHANGE, ENTRY_OP_REFRESH};

use crate::config::role_file::RoleOverrides;
use crate::config::{Config, Role, RoleConfig};
use crate::entry::audit_log::{AuditLog, DAY_SCAN_LIMIT};
use crate::entry::upstream::{ControlPlane, UpstreamError, UpstreamFuture};
use crate::entry::HubAuthFacts;

/// The hub role's opened runtime: what the serve path needs that only the hub has.
pub(crate) struct HubRuntime {
    /// The in-process facts the hub entry's browser gate and sign-in calls read.
    pub(crate) auth: HubAuthFacts,
    /// This device's mesh identity: the hub's own node id (and the entry identity document).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) identity: Arc<Identity>,
    /// The opened control role (store lock held for the life of the process).
    pub(crate) control: Arc<ControlRole>,
    /// The hub audit index (`<hub data>/audit.db`): the one writer for control, entry-auth and
    /// MCP-door rows and the source of the hub entry's `/audit*` reads (S4b).
    pub(crate) audit_index: Arc<AuditLog>,
    /// The control state the hub entry's in-process control router and `/health` read: the
    /// opened role with the hub's audit bridge, self presence, mesh route broker and fact sink
    /// attached.
    pub(crate) control_state: ControlState,
    /// The fact sink attached to the role; the serve path attaches the mesh broadcaster to it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fact_sink: Arc<PendingFactSink>,
}

impl fmt::Debug for HubRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubRuntime")
            .field("workspace", &self.control.workspace_id().as_hex())
            .field("hub_node_id", &self.control.hub_node_id())
            .field("grant_epoch", &self.control.grant_epoch())
            .finish_non_exhaustive()
    }
}

impl HubRuntime {
    /// The workspace's device count: a real fact read from the opened control store.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn devices(&self) -> usize {
        let role = &self.control;
        let workspace = role.workspace_id();
        role.devices
            .lock()
            .map(|devices| devices.list_for(&workspace).len())
            .unwrap_or(0)
    }
}

/// Why the hub role could not open.
///
/// A named custody refusal carries its closed code and operator-facing detail; `Display` prints
/// the code exactly once (`{code}: {detail}`), and the detail never repeats a code. The one-shot
/// usage error is the operator's flag mistake, not a custody refusal.
#[derive(Debug)]
pub(crate) enum HubError {
    /// The custody chain, the store, the identity or a control-role bootstrap file could not be
    /// used: the closed refusal code and its detail.
    Refused {
        /// The closed refusal code (`root_anchor_missing`, `subkey_chain_invalid`, ...).
        code: &'static str,
        /// What was refused, without repeating the code.
        detail: String,
    },
    /// The one-shot `--designate-hub` command was given an unusable invocation.
    Usage(String),
}

impl HubError {
    /// A named custody refusal.
    pub(crate) fn refused(code: &'static str, detail: impl Into<String>) -> Self {
        HubError::Refused {
            code,
            detail: detail.into(),
        }
    }

    /// The closed refusal code, or `None` for the usage error.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn code(&self) -> Option<&'static str> {
        match self {
            HubError::Refused { code, .. } => Some(code),
            HubError::Usage(_) => None,
        }
    }
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubError::Refused { code, detail } => {
                // The code is the first token and appears exactly once: a boot failure prints
                // one error line, and operators and tests key on that closed name.
                write!(f, "{code}: {detail}")
            }
            HubError::Usage(detail) => write!(f, "--designate-hub: {detail}"),
        }
    }
}

impl std::error::Error for HubError {}

/// The in-process control plane for exchange/refresh.
///
/// The hub boot builds it over the opened control role's
/// [`summrise_control::identity::Identity`]; `call` translates the entry's `auth.exchange` and
/// `auth.refresh` calls into identity operations and puts the answer back on the existing
/// `EntryReply` wire. Every other operation is refused closed: the hub entry serves its control
/// rows in-process and never relays an auth call to a console link or the mesh.
pub(crate) struct LocalControlPlane {
    identity: Arc<dyn ControlIdentity>,
}

impl LocalControlPlane {
    /// Wrap the identity the hub boot built from the opened control role.
    pub(crate) fn new(identity: Arc<dyn ControlIdentity>) -> Self {
        Self { identity }
    }

    /// Translate one entry call into the identity operation it names. Malformed bodies and
    /// operations that are not exchange/refresh are closed `EntryReply` refusals, never a panic
    /// and never a silent success.
    async fn answer(&self, call: EntryCall) -> EntryReply {
        match call.op.as_str() {
            ENTRY_OP_EXCHANGE => self.exchange(call.body).await,
            ENTRY_OP_REFRESH => self.refresh(call.body).await,
            _ => EntryReply::refused("control_op_unsupported"),
        }
    }

    async fn exchange(&self, body: serde_json::Value) -> EntryReply {
        let Some(holder) = body.get("holder").and_then(serde_json::Value::as_str) else {
            return EntryReply::refused("bad_request");
        };
        let Some(credential) = body
            .get("credential")
            .and_then(serde_json::Value::as_object)
        else {
            return EntryReply::refused("bad_request");
        };
        let credential = match (
            credential.get("token").and_then(serde_json::Value::as_str),
            credential.get("code").and_then(serde_json::Value::as_str),
        ) {
            (Some(token), None) => ExchangeCredential::Token(token),
            (None, Some(code)) => ExchangeCredential::Code(code),
            _ => return EntryReply::refused("bad_request"),
        };
        match self.identity.exchange(holder, credential).await {
            Ok(credential) => EntryReply::ok(credential.to_value()),
            Err(refusal) => EntryReply::refused(refusal.code()),
        }
    }

    async fn refresh(&self, body: serde_json::Value) -> EntryReply {
        let Some(holder) = body.get("holder").and_then(serde_json::Value::as_str) else {
            return EntryReply::refused("bad_request");
        };
        let Some(refresh) = body.get("refresh").and_then(serde_json::Value::as_str) else {
            return EntryReply::refused("bad_request");
        };
        let revoke = match body.get("revoke") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(flag)) => *flag,
            Some(_) => return EntryReply::refused("bad_request"),
        };
        let assertion = match body.get("assertion") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(text)) => Some(text.as_str()),
            Some(_) => return EntryReply::refused("bad_request"),
        };
        match self
            .identity
            .refresh(holder, refresh, revoke, assertion)
            .await
        {
            Ok(reply) => EntryReply::ok(reply.to_value()),
            Err(refusal) => EntryReply::refused(refusal.code()),
        }
    }
}

impl ControlPlane for LocalControlPlane {
    fn call<'a>(
        &'a self,
        call: EntryCall,
    ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
        Box::pin(async move { Ok(self.answer(call).await) })
    }
}

/// The fleet's `today` counts over the hub audit index (M3b R12 / S4b): one device's calendar-day
/// buckets, or `None` when the day holds no row naming it (the fleet omits `today` rather than
/// printing a zero the day never measured). The same reader `/audit/day` serves, so the two
/// surfaces cannot count two different sets of rows.
struct HubFleetDay {
    audit: Arc<AuditLog>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl FleetDay for HubFleetDay {
    fn day(&self, _workspace: &WorkspaceId, device_id: &str) -> Option<DayView> {
        let read = self.audit.day((self.now)());
        read.devices.get(device_id).map(|buckets| DayView {
            client_calls: buckets.client_calls,
            failed: buckets.failed,
            since_ms: read.since_ms,
            bounded: read.bounded,
            scan_limit: read.bounded.then_some(DAY_SCAN_LIMIT),
        })
    }
}

/// The audit bridge for the control role's one-shot administrative paths (`hub designate` and
/// the offline ceremony): their action rows go to the hub's `events.jsonl`, like every other
/// device-audit row. The running hub's control state writes to the audit index instead
/// ([`control_state_for`]); this bridge stays for the paths that run before a hub entry exists.
pub(crate) struct DeviceControlAudit {
    audit: Arc<crate::mcp::Audit>,
}

impl DeviceControlAudit {
    /// The bridge over the data directory's one audit log (the offline ceremony records its
    /// control rows there).
    pub(crate) fn new(data: &Path) -> Self {
        Self {
            audit: Arc::new(crate::mcp::Audit::new(data)),
        }
    }
}

impl ControlAudit for DeviceControlAudit {
    fn append<'a>(
        &'a self,
        row: &'a AuditEntry<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.audit.record_control(row).await;
        })
    }
}

/// The control-fact sink attached at hub boot: it keeps every signed fact the role published
/// (so the seam is live and testable) and, once the mesh serving session exists, forwards each
/// fact to the M5 P7 mesh broadcaster (`control_broadcast`). The boot fact is published before
/// the mesh link is built, so it waits here and is flushed by [`Self::attach_broadcast`].
#[derive(Default)]
pub(crate) struct PendingFactSink {
    state: std::sync::Mutex<PendingState>,
}

#[derive(Default)]
struct PendingState {
    facts: Vec<ControlFact>,
    /// The mesh broadcaster's queue, attached once the hub serves with a mesh link; `None` on a
    /// hub with no mesh (or before the attach).
    forward: Option<tokio::sync::mpsc::UnboundedSender<ControlFact>>,
}

impl ControlFactSink for PendingFactSink {
    fn publish(&self, fact: ControlFact) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.facts.push(fact.clone());
        if let Some(forward) = &state.forward {
            // Best effort: a closed channel means the broadcast task ended (process stopping).
            let _ = forward.send(fact);
        }
    }
}

impl PendingFactSink {
    /// Attach the mesh broadcaster's queue: the facts already published (the boot epoch fact)
    /// are flushed to it, and every later fact is forwarded as it is published.
    pub(crate) fn attach_broadcast(&self, sender: tokio::sync::mpsc::UnboundedSender<ControlFact>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for fact in &state.facts {
            let _ = sender.send(fact.clone());
        }
        state.forward = Some(sender);
    }

    /// How many facts this process's role has published since boot.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn published(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .facts
            .len()
    }

    /// The kinds of the facts published so far, in publish order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn kinds(&self) -> Vec<ControlFactKind> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .facts
            .iter()
            .map(|fact| fact.kind)
            .collect()
    }
}

/// Assemble the control state over an opened role: the control role's action rows go to the hub
/// audit index, route candidates come from the configured mesh broker lookup, the fact seam is
/// attached (the serve path wires the M5 P7 mesh broadcast) and `/fleet`'s `today` counts come
/// from the same audit day reader `/audit/day` serves. Presence reports the hub's own device row
/// online for `/fleet` and `/health`; every other device stays at the closed default until remote
/// presence (rendezvous freshness + mesh session path state) is wired. Mesh readiness and
/// identity stay at their closed defaults until their owning slices wire them.
fn control_state_for(
    _config: &Config,
    role: &Arc<ControlRole>,
    fact_sink: Arc<PendingFactSink>,
    audit_index: Arc<AuditLog>,
) -> ControlState {
    let now = Arc::new(|| crate::http::now_ms().max(0) as u64);
    ControlState::new(Arc::clone(role))
        .with_audit(audit_index.clone() as Arc<dyn ControlAudit>)
        .with_presence(Arc::new(SelfPresence::new(
            role.workspace_id(),
            role.hub_node_id(),
        )))
        .with_fleet_day(Arc::new(HubFleetDay {
            audit: Arc::clone(&audit_index),
            now,
        }))
        .with_route_broker(Arc::new(CachedRouteBroker::new(Arc::new(MeshRouteBroker))))
        .with_fact_sink(fact_sink)
}

/// The build's compiled workspace root pin, when this build carries a real one.
///
/// A placeholder build (no `SUMMRISE_CONSOLE_GRANT_KEY` at build time) is `None`: a configured
/// root anchor is then the anchor. A malformed compiled key is a refused build fact, never a
/// silent placeholder. The pin seam lives in `build_pin` since S5 P4 retired the console link.
pub(crate) fn build_root_pin() -> Result<Option<VerifyingKey>, HubError> {
    match crate::build_pin::pinned_console_key() {
        Ok(key) => Ok(Some(key)),
        Err(crate::build_pin::KeyError::Placeholder) => Ok(None),
        Err(crate::build_pin::KeyError::BadKey) => Err(HubError::refused(
            "root_anchor_malformed",
            "the build's SUMMRISE_CONSOLE_GRANT_KEY is not an Ed25519 public key",
        )),
    }
}

/// The epoch floor the control role opens under: the configured deployment floor and the
/// process's persisted/credential floor (M5 `process_min_epoch`), whichever is higher. Never a
/// second environment read: the process floor is the one M5 seam.
fn floor(configured: u64) -> u64 {
    configured.max(crate::node::process_min_epoch())
}

/// The control-role configuration the role facts name (store, custody paths, root anchor,
/// operator token path and the configured/process floor), without the hub entry's mesh-broker
/// coordinates. Shared by the hub boot, the one-shot designation and the offline epoch bump so
/// all three read the same custody paths and floor.
pub(crate) fn control_config_from_role(data: &Path, role_config: &RoleConfig) -> ControlConfig {
    let deployment = &role_config.control;
    let subkey = SubkeyConfig {
        key_file: deployment.subkey_key_path(data),
        certificate_file: deployment.subkey_certificate_path(data),
        min_epoch: floor(deployment.min_epoch),
    };
    let mut control = ControlConfig::for_store(data, subkey);
    control.control_dir = deployment.store_path(data);
    control.root_public_key_file = deployment.root_anchor_path(data);
    control.operator_token_file = deployment.operator_token_path(data);
    control
}

/// The control-role configuration this deployment's role facts name, with the mesh broker the
/// control plane mints routes against.
fn control_config(config: &Config) -> Result<ControlConfig, HubError> {
    let mut control = control_config_from_role(&config.data, &config.role);
    control.mesh_broker = config.mesh_broker.clone();
    control.mesh_broker_trust = crate::mesh::broker_trust(config).map_err(|error| {
        HubError::refused(
            "hub_mesh_config_invalid",
            format!("the mesh broker trust facts are unusable: {error}"),
        )
    })?;
    Ok(control)
}

/// Open the hub role when `config` names it; a node returns `Ok(None)` without touching any
/// control path or the entry port.
///
/// The workspace root anchor is resolved from the configured `control.root_public_key_file` (or
/// `--root-public-key-file`) and the compiled build pin: the build pin is a cross-check, never
/// the only source, and no anchor anywhere refuses `root_anchor_missing`.
pub(crate) fn open(config: &Config) -> Result<Option<HubRuntime>, HubError> {
    if config.role.role != Role::Hub {
        return Ok(None);
    }
    let build_pin = build_root_pin()?;
    let now = crate::http::now_ms().max(0) as u64;
    Ok(Some(open_with_pin(config, build_pin, now)?))
}

/// Open the hub role against an explicit build pin (`None` = placeholder build) and clock: the
/// production anchor resolution path, testable without a compiled key or the wall clock.
pub(crate) fn open_with_pin(
    config: &Config,
    build_pin: Option<VerifyingKey>,
    now_ms: u64,
) -> Result<HubRuntime, HubError> {
    let control = control_config(config)?;
    let root_key = control
        .load_root_anchor(build_pin)
        .map_err(|error| HubError::refused(error.code(), error.to_string()))?;
    open_with_control(config, control, root_key, now_ms)
}

/// Open the hub role against an explicit root anchor and clock (the test seam; the production
/// caller is [`open`] with the resolved anchor and the wall clock).
#[cfg(test)]
pub(crate) fn open_with_root(
    config: &Config,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<HubRuntime, HubError> {
    let control = control_config(config)?;
    open_with_control(config, control, root_key, now_ms)
}

/// Open the hub role over a resolved configuration and root anchor.
fn open_with_control(
    config: &Config,
    control: ControlConfig,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<HubRuntime, HubError> {
    let identity = crate::identity::load_or_mint(&config.data).map_err(|error| {
        HubError::refused(
            "hub_identity_unusable",
            format!("the device identity cannot be used: {error}"),
        )
    })?;
    let hub_node_id = identity.public_hex();
    let role = Arc::new(
        ControlRole::open(
            &control.control_dir,
            &control,
            &hub_node_id,
            &root_key,
            OpenMode::Open,
            now_ms,
        )
        .map_err(|error| HubError::refused(error.code(), error.to_string()))?,
    );
    let fact_sink = Arc::new(PendingFactSink::default());
    // The hub audit index is opened before the entry binds: a store that cannot open is a startup
    // refusal, never a silently dropped audit history.
    let audit_index = Arc::new(
        AuditLog::open(
            &config.data,
            Arc::new(|| crate::http::now_ms().max(0) as u64),
        )
        .map_err(|error| {
            HubError::refused(
                "hub_audit_index_unusable",
                format!("the hub audit index cannot open: {error}"),
            )
        })?,
    );
    let control_state = control_state_for(
        config,
        &role,
        Arc::clone(&fact_sink),
        Arc::clone(&audit_index),
    );
    // Publish the boot epoch fact through the attached sink (the frame is signed by the current
    // subkey); the serve path attaches the mesh broadcaster, which flushes this pending fact.
    role.publish_epoch_fact(role.grant_epoch(), now_ms);
    runtime_from_role(
        identity,
        root_key,
        role,
        audit_index,
        control_state,
        fact_sink,
    )
}

/// Assemble the entry facts from an opened control role.
///
/// The live [`summrise_control::identity::Identity`] is built here, on the one boot path that
/// already opened the role: it shares that role's subkey, root anchor, chain and floor (never a
/// second pin or a second control store), and its refresh custody is `<control>/refresh.json`.
fn runtime_from_role(
    identity: Identity,
    root_key: VerifyingKey,
    role: Arc<ControlRole>,
    audit_index: Arc<AuditLog>,
    control_state: ControlState,
    fact_sink: Arc<PendingFactSink>,
) -> Result<HubRuntime, HubError> {
    let control_identity = summrise_control::identity::Identity::open(Arc::clone(&role))
        .map_err(|error| HubError::refused("refresh_store_unusable", error.to_string()))?;
    let control: Arc<dyn ControlPlane> =
        Arc::new(LocalControlPlane::new(Arc::new(control_identity)));
    let workspace = role.workspace_id().as_hex();
    let epoch = role.grant_epoch();
    let subkey = role.subkey();
    let subkey_key = subkey.key.verifying_key();
    let subkey_min_epoch = subkey.min_epoch;
    Ok(HubRuntime {
        auth: HubAuthFacts {
            control,
            root_key: Some(root_key),
            subkey: Some(subkey_key),
            subkey_certificate: Some(subkey.certificate),
            subkey_min_epoch,
            workspace_pin: Some((workspace, epoch)),
        },
        identity: Arc::new(identity),
        control: role,
        audit_index,
        control_state,
        fact_sink,
    })
}

/// The parsed one-shot invocation: the data directory and the role overrides the flags named.
struct DesignateArgs {
    data: PathBuf,
    overrides: RoleOverrides,
}

/// Parse `--designate-hub` flags. The one-shot accepts the data directory, the role/subkey
/// dev overrides and the entry override flags `role.json` may leave to flags; anything else is
/// refused by name so a typo cannot silently designate the wrong store.
fn parse_designate_args(args: &[OsString]) -> Result<DesignateArgs, HubError> {
    let mut data: Option<PathBuf> = None;
    let mut overrides = RoleOverrides::default();
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument.to_string_lossy();
        let mut value = |flag: &str| -> Result<OsString, HubError> {
            iter.next()
                .cloned()
                .ok_or_else(|| HubError::Usage(format!("{flag} needs a value")))
        };
        match text.as_ref() {
            crate::config::DESIGNATE_HUB_FLAG => {}
            "--data" => data = Some(PathBuf::from(value("--data")?)),
            crate::config::ROLE_FLAG => {
                let raw = value(crate::config::ROLE_FLAG)?;
                let parsed = raw
                    .to_str()
                    .and_then(Role::parse)
                    .ok_or_else(|| HubError::Usage("--role must be hub or node".to_owned()))?;
                overrides.role = Some(parsed);
            }
            crate::config::ENTRY_BIND_FLAG => {
                let raw = value(crate::config::ENTRY_BIND_FLAG)?;
                let parsed = raw
                    .to_str()
                    .and_then(|text| text.parse::<SocketAddr>().ok())
                    .ok_or_else(|| {
                        HubError::Usage("--entry-bind must be a socket address".to_owned())
                    })?;
                overrides.entry_bind = Some(parsed);
            }
            crate::config::ENTRY_HOST_FLAG => {
                let raw = value(crate::config::ENTRY_HOST_FLAG)?;
                let host = raw
                    .into_string()
                    .map_err(|_| HubError::Usage("--entry-host must be UTF-8".to_owned()))?;
                overrides.entry_hosts.push(host);
            }
            crate::config::ENTRY_TRUSTED_PROXY_FLAG => {
                let raw = value(crate::config::ENTRY_TRUSTED_PROXY_FLAG)?;
                let parsed = raw
                    .to_str()
                    .and_then(|text| text.parse::<IpAddr>().ok())
                    .ok_or_else(|| {
                        HubError::Usage("--entry-trusted-proxy must be an IP address".to_owned())
                    })?;
                overrides.entry_trusted_proxy = Some(parsed);
            }
            crate::config::SUBKEY_KEY_FILE_FLAG => {
                overrides.subkey_key_file = Some(PathBuf::from(value(
                    crate::config::SUBKEY_KEY_FILE_FLAG,
                )?));
            }
            crate::config::SUBKEY_CERTIFICATE_FILE_FLAG => {
                overrides.subkey_certificate_file = Some(PathBuf::from(value(
                    crate::config::SUBKEY_CERTIFICATE_FILE_FLAG,
                )?));
            }
            crate::config::ROOT_PUBLIC_KEY_FILE_FLAG => {
                overrides.root_public_key_file = Some(PathBuf::from(value(
                    crate::config::ROOT_PUBLIC_KEY_FILE_FLAG,
                )?));
            }
            crate::config::SUBKEY_MIN_EPOCH_FLAG => {
                let raw = value(crate::config::SUBKEY_MIN_EPOCH_FLAG)?;
                let parsed = raw
                    .to_str()
                    .and_then(|text| text.parse::<u64>().ok())
                    .ok_or_else(|| {
                        HubError::Usage("--subkey-min-epoch must be a non-negative integer".to_owned())
                    })?;
                overrides.subkey_min_epoch = Some(parsed);
            }
            other => {
                return Err(HubError::Usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --designate-hub --data <data>)"
                )))
            }
        }
    }
    let data = data.ok_or_else(|| {
        HubError::Usage("needs --data <data> naming the hub's data directory".to_owned())
    })?;
    Ok(DesignateArgs { data, overrides })
}

/// The one-shot `--designate-hub` entry: bind an existing control store to this hub's node id.
///
/// The one-shot runs before serving and exits; it is the deliberate hub-move step. It never
/// bumps the epoch and never starts a listener.
pub(crate) async fn designate_from_args(args: &[OsString]) -> Result<String, HubError> {
    let parsed = parse_designate_args(args)?;
    let role_config = RoleConfig::resolve(&parsed.data, parsed.overrides)
        .map_err(|error| HubError::Usage(format!("the role facts are unusable: {error}")))?;
    if role_config.role != Role::Hub {
        return Err(HubError::Usage(
            "requires the hub role: write <data>/role.json with \"role\": \"hub\" or pass --role hub"
                .to_owned(),
        ));
    }
    let build_pin = build_root_pin()?;
    let now = crate::http::now_ms().max(0) as u64;
    designate_with_pin(&parsed.data, &role_config, build_pin, now).await
}

/// Whether the invocation names the one-shot `--designate-hub` mode.
pub(crate) fn is_designate(args: &[OsString]) -> bool {
    args.iter()
        .any(|argument| argument.to_str() == Some(crate::config::DESIGNATE_HUB_FLAG))
}

/// The process entry's one-shot designation dispatch: run [`designate_from_args`], print the
/// inventory on success and the closed error on failure, and map that to the process exit code.
/// `main` keeps only the flag check; the inventory/exit-code shape stays beside the one-shot.
pub(crate) async fn designate_main(args: &[OsString]) -> std::process::ExitCode {
    match designate_from_args(args).await {
        Ok(inventory) => {
            println!("{inventory}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("summrise-device: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

/// The process entry's hub one-shot dispatch: `--login-link` mints a login code (no lock, no
/// listener) and `--designate-hub` binds the control store; `None` hands the invocation back to
/// the serving configuration. `main` keeps only the call; `hub` owns both flags and shapes.
pub(crate) async fn one_shot_main(args: &[OsString]) -> Option<std::process::ExitCode> {
    if args.first().and_then(|argument| argument.to_str()) == Some("--login-link") {
        return Some(login_link::main(&args[1..]));
    }
    if is_designate(args) {
        return Some(designate_main(args).await);
    }
    None
}

/// Bind the store to this hub's own node id under the build pin (`None` = placeholder build) and
/// clock: the production anchor resolution path of the one-shot.
pub(crate) async fn designate_with_pin(
    data: &Path,
    role_config: &RoleConfig,
    build_pin: Option<VerifyingKey>,
    now_ms: u64,
) -> Result<String, HubError> {
    let identity = crate::identity::load_or_mint(data).map_err(|error| {
        HubError::refused(
            "hub_identity_unusable",
            format!("the device identity cannot be used: {error}"),
        )
    })?;
    let control = control_config_from_role(data, role_config);
    let root_key = control
        .load_root_anchor(build_pin)
        .map_err(|error| HubError::refused(error.code(), error.to_string()))?;
    designate_with_control(data, &identity, &control, root_key, now_ms).await
}

/// Bind the store to this hub's own node id under an explicit root anchor and clock (the test
/// seam; the production caller is [`designate_from_args`] with the resolved anchor and the wall
/// clock).
#[cfg(test)]
pub(crate) async fn designate_with_root(
    data: &Path,
    role_config: &RoleConfig,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<String, HubError> {
    let identity = crate::identity::load_or_mint(data).map_err(|error| {
        HubError::refused(
            "hub_identity_unusable",
            format!("the device identity cannot be used: {error}"),
        )
    })?;
    let control = control_config_from_role(data, role_config);
    designate_with_control(data, &identity, &control, root_key, now_ms).await
}

/// The shared designation body: load the persisted pin floor read-only (the serving boot
/// installs it through `node::boot_pin` before `hub::open`), open the store in
/// [`OpenMode::Designate`], publish the current epoch fact to the sink seam, and print the
/// inventory. The one-shot never starts a listener and never bumps the epoch.
async fn designate_with_control(
    data: &Path,
    identity: &Identity,
    control: &ControlConfig,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<String, HubError> {
    // The one-shot reads the persisted pin floor exactly as the hub boot loads it, so the
    // certificate is checked under the same floor the serving hub will open with. Read-only: the
    // one-shot installs no process global and writes no pin file (the serving boot installs the
    // saved floor through `node::boot_pin` before `hub::open`).
    let persisted = crate::node::load_or_seed(data, identity, None, now_ms)
        .map_err(|error| HubError::refused(error.code(), error.to_string()))?;
    let hub_node_id = identity.public_hex();
    let mut control = control.clone();
    control.subkey.min_epoch = control.subkey.min_epoch.max(persisted.floor);
    let role = ControlRole::open(
        &control.control_dir,
        &control,
        &hub_node_id,
        &root_key,
        OpenMode::Designate,
        now_ms,
    )
    .map_err(|error| HubError::refused(error.code(), error.to_string()))?;
    // The designation publishes the current epoch fact through the sink; the one-shot has no
    // listener and no mesh dial, so delivery happens on the next serving boot (which publishes
    // the current epoch fact again and broadcasts it).
    let fact_sink = Arc::new(PendingFactSink::default());
    role.set_fact_sink(Arc::clone(&fact_sink) as Arc<dyn ControlFactSink>);
    role.publish_epoch_fact(role.grant_epoch(), now_ms);

    let workspace = role.workspace_id().as_hex();
    let epoch = role.grant_epoch();
    let devices = role
        .devices
        .lock()
        .map(|devices| devices.list_for(&role.workspace_id()).len())
        .unwrap_or(0);
    let tokens = role
        .tokens
        .lock()
        .map(|tokens| tokens.list_for(&role.workspace_id()).len())
        .unwrap_or(0);
    let binding = if role.designation().is_some() {
        "written"
    } else {
        "unchanged"
    };

    // One journal row for the deliberate move: best effort, like every audit write; a lost row
    // never fails the binding that already persisted.
    let audit = crate::mcp::Audit::new(data);
    let detail = format!("workspace={workspace} epoch={epoch} hub={hub_node_id}");
    let _ = audit
        .begin(
            audit.next_id(),
            crate::http::now_ms(),
            "hub.designate",
            "allow",
            crate::mcp::Arrival::Loopback,
            None,
            None,
            Some(&detail),
            None,
            false,
        )
        .await;

    Ok(format!(
        "hub designated: workspace={workspace} epoch={epoch} hub={hub_node_id} binding={binding} devices={devices} tokens={tokens}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::path::Path;

    use ed25519_dalek::SigningKey;

    use crate::entry::test_support::{config as hub_config, temp_dir};

    const NOW: u64 = 1_700_000_000_000;
    const ROOT_SEED: [u8; 32] = [0x31; 32];
    const SUBKEY_SEED: [u8; 32] = [0x32; 32];
    const OTHER_IDENTITY_SEED: [u8; 32] = [0x33; 32];

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn subkey() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn write_private(path: &Path, text: &str) {
        fs::write(path, text).expect("the fixture file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A hub config with an epoch-1 subkey certificate placed at the default custody paths.
    fn fixture(label: &str) -> (crate::test_support::TempDir, Config) {
        let dir = crate::test_support::TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(data.join("control")).expect("the control dir");
        let control = data.join("control");
        write_private(
            &control.join("subkey.seed"),
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let certificate =
            summrise_protocol::sign_subkey(&root(), 1, &subkey().verifying_key(), NOW - 1_000);
        write_private(
            &control.join("subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let mut config = hub_config(&data);
        config.role.control.min_epoch = 1;
        (dir, config)
    }

    fn identity_seed_file(data: &Path, seed: [u8; 32]) {
        write_private(&data.join("identity.key"), &format!("{}\n", hex(&seed)));
    }

    #[test]
    fn a_node_never_opens_the_control_role_or_creates_the_store() {
        let dir = crate::test_support::TempDir::new("hub-node");
        let data = dir.join("data");
        let mut config = hub_config(&data);
        config.role = crate::config::RoleConfig::default();
        assert!(config.role.role == Role::Node);
        // `open` (the production entry) checks the role before touching any path: no store,
        // no lock, no control file is created for a node.
        assert!(crate::hub::open(&config)
            .expect("a node opens no hub role")
            .is_none());
        assert!(
            !data.join("control").exists(),
            "a node never creates <data>/control"
        );
    }

    #[test]
    fn a_fresh_hub_opens_self_enrolls_and_pins_the_workspace() {
        let (_dir, config) = fixture("hub-fresh");
        let root_key = root().verifying_key();
        let runtime =
            open_with_root(&config, root_key, NOW).expect("a fresh hub opens the control role");
        let role = &runtime.control;
        let identity = &runtime.identity;
        assert_eq!(role.hub_node_id(), identity.public_hex());
        assert_eq!(
            role.workspace().hub.as_deref(),
            Some(identity.public_hex().as_str()),
            "the fresh store binds workspace.hub to this hub's node id"
        );
        assert_eq!(role.grant_epoch(), 1);
        assert_eq!(
            runtime.devices(),
            1,
            "the hub self-enrolls its own device row"
        );
        assert_eq!(runtime.auth.root_key, Some(root_key));
        assert_eq!(
            runtime.auth.subkey,
            Some(subkey().verifying_key()),
            "the entry verifies assertions under the epoch subkey the control role opened"
        );
        assert_eq!(
            runtime.auth.workspace_pin,
            Some((role.workspace_id().as_hex(), 1))
        );
        assert!(config.data.join("control/workspace.json").is_file());
        // The hub entry self-enrollment facts were minted on the fresh open.
        assert!(role.hub_enrollment().is_some());
    }

    #[test]
    fn a_store_bound_to_another_hub_refuses_until_designated() {
        let (_dir, config) = fixture("hub-move");
        let root_key = root().verifying_key();

        // Initial hub A on this store (random identity minted on first use).
        let first = open_with_root(&config, root_key, NOW).expect("hub A opens");
        let workspace = first.control.workspace_id().as_hex();
        let epoch = first.control.grant_epoch();
        let hub_a = first.control.hub_node_id().to_owned();
        drop(first); // releases the single-writer lock

        // The same store on host B: a different identity.
        identity_seed_file(&config.data, OTHER_IDENTITY_SEED);
        let b_identity = crate::identity::load_or_mint(&config.data).expect("identity B");
        let error = open_with_root(&config, root_key, NOW).expect_err("a foreign hub refuses");
        let text = error.to_string();
        assert!(
            text.contains("bound to hub node"),
            "the refusal names the recorded binding: {text}"
        );
        assert!(text.contains(&hub_a), "{text}");
        assert!(text.contains(&b_identity.public_hex()), "{text}");

        // The deliberate move: designate hub B, same workspace and epoch.
        let inventory = futures_lite_block(designate_with_root(
            &config.data,
            &config.role,
            root_key,
            NOW,
        ))
        .expect("the designation succeeds");
        assert!(
            inventory.contains(&format!("workspace={workspace}")),
            "{inventory}"
        );
        assert!(inventory.contains(&format!("epoch={epoch}")), "{inventory}");
        assert!(
            inventory.contains(&format!("hub={}", b_identity.public_hex())),
            "{inventory}"
        );
        assert!(inventory.contains("binding=written"), "{inventory}");

        let reopened = open_with_root(&config, root_key, NOW).expect("hub B opens the moved store");
        assert_eq!(reopened.control.workspace_id().as_hex(), workspace);
        assert_eq!(
            reopened.control.grant_epoch(),
            epoch,
            "a designation never bumps the epoch"
        );
        assert_eq!(reopened.control.hub_node_id(), b_identity.public_hex());
    }

    #[test]
    fn a_locked_store_refuses_a_second_open() {
        let (_dir, config) = fixture("hub-locked");
        let root_key = root().verifying_key();
        let _held = open_with_root(&config, root_key, NOW).expect("the first open holds the lock");
        let error = open_with_root(&config, root_key, NOW).expect_err("the second open refuses");
        assert!(
            error.to_string().contains("already open"),
            "the refusal names the lock: {error}"
        );
    }

    #[test]
    fn the_hub_control_floor_is_the_max_of_the_configured_and_the_persisted_pin_floor() {
        // A boot-installed persisted/process floor above the configured floor is the floor the
        // hub opens under: the epoch-1 certificate is revoked.
        let guard = crate::node::process_floor_for_test(2);
        let (_dir, config) = fixture("hub-floor-process");
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a persisted floor above the certificate epoch refuses the hub");
        assert_eq!(error.code(), Some("subkey_chain_invalid"));
        assert_eq!(
            error.to_string().matches("subkey_chain_invalid").count(),
            1,
            "one code printed once: {error}"
        );
        drop(guard);

        // Without the persisted floor the configured floor 1 admits epoch 1 and the opened role
        // reports that same floor to the entry facts.
        let runtime =
            open_with_root(&config, root().verifying_key(), NOW).expect("epoch 1 opens at floor 1");
        assert_eq!(runtime.control.subkey().min_epoch, 1);
        assert_eq!(runtime.auth.subkey_min_epoch, 1);
        drop(runtime);

        // A workspace at epoch 2 with its epoch-2 certificate opens under a persisted floor 2
        // even though the configured floor is 1: the floor is the max, not the config alone.
        let (_dir2, config2) = fixture("hub-floor-epoch2");
        let certificate =
            summrise_protocol::sign_subkey(&root(), 2, &subkey().verifying_key(), NOW - 1_000);
        write_private(
            &config2.data.join("control/subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let identity = crate::identity::load_or_mint(&config2.data).expect("identity");
        let mut workspace = summrise_control::workspace::Workspace::fresh();
        workspace.id = summrise_control::workspace::WorkspaceId::from_seed(7);
        workspace.grant_epoch = 2;
        workspace.hub = Some(identity.public_hex());
        summrise_control::store::workspace::store::persist(
            &config2.data.join("control/workspace.json"),
            &workspace,
        )
        .expect("persist the epoch-2 workspace");
        let guard = crate::node::process_floor_for_test(2);
        let runtime = open_with_root(&config2, root().verifying_key(), NOW)
            .expect("floor 2 admits the epoch-2 certificate");
        assert_eq!(runtime.control.grant_epoch(), 2);
        assert_eq!(runtime.control.subkey().min_epoch, 2);
        assert_eq!(runtime.auth.subkey_min_epoch, 2);
        drop(runtime);
        drop(guard);
    }

    fn write_root_anchor(data: &Path, key: &VerifyingKey) -> PathBuf {
        let dir = data.join("secrets");
        fs::create_dir_all(&dir).expect("the secrets dir");
        let path = dir.join("root.pub");
        fs::write(&path, format!("{}\n", hex(key.as_bytes()))).expect("the anchor file");
        path
    }

    fn with_anchor_file(mut config: Config, relative: &str) -> Config {
        config.role.control.root_public_key_file = Some(PathBuf::from(relative));
        config
    }

    #[test]
    fn the_hub_resolves_its_root_anchor_from_the_configured_file_and_the_build_pin() {
        let (_dir, config) = fixture("hub-anchor");
        let anchor = root().verifying_key();
        write_root_anchor(&config.data, &anchor);
        let config = with_anchor_file(config, "secrets/root.pub");

        // Placeholder build + configured anchor: the configured file is the anchor.
        let runtime = open_with_pin(&config, None, NOW)
            .expect("a configured anchor opens a placeholder build");
        assert_eq!(runtime.auth.root_key, Some(anchor));
        assert_eq!(
            runtime.auth.subkey_certificate.as_ref().map(|c| c.epoch),
            Some(1),
            "the entry facts carry the configured subkey certificate"
        );
        assert_eq!(
            runtime.auth.subkey_min_epoch, 1,
            "the entry's chain floor is the hub's opened floor"
        );
        drop(runtime);

        // Real build pin equal to the configured anchor: cross-check passes.
        let runtime = open_with_pin(&config, Some(anchor), NOW)
            .expect("a configured anchor equal to the real build pin opens");
        assert_eq!(runtime.auth.root_key, Some(anchor));
        drop(runtime);

        // Configured anchor differs from the real build pin: refuse `root_anchor_mismatch`.
        let other = SigningKey::from_bytes(&[0x44; 32]).verifying_key();
        let error = open_with_pin(&config, Some(other), NOW)
            .expect_err("a configured anchor that disagrees with the build pin refuses");
        assert_eq!(error.code(), Some("root_anchor_mismatch"));
        assert!(error.to_string().starts_with("root_anchor_mismatch: "));
        assert_eq!(
            error.to_string().matches("root_anchor_mismatch").count(),
            1,
            "the code is printed once: {error}"
        );

        // Missing configured file: unreadable.
        let missing = with_anchor_file(fixture("hub-anchor-missing").1, "secrets/absent.pub");
        let error = open_with_pin(&missing, None, NOW).expect_err("a missing anchor file refuses");
        assert_eq!(error.code(), Some("root_anchor_unreadable"));
        assert!(error.to_string().starts_with("root_anchor_unreadable: "));

        // Malformed configured file: malformed.
        let (_bad_dir, bad_config) = fixture("hub-anchor-bad");
        fs::create_dir_all(bad_config.data.join("secrets")).expect("secrets dir");
        fs::write(bad_config.data.join("secrets/root.pub"), "not-a-key\n").expect("bad anchor");
        let bad = with_anchor_file(bad_config, "secrets/root.pub");
        let error = open_with_pin(&bad, None, NOW).expect_err("a malformed anchor file refuses");
        assert_eq!(error.code(), Some("root_anchor_malformed"));
        assert!(error.to_string().starts_with("root_anchor_malformed: "));

        // No configured anchor and a placeholder build: `root_anchor_missing`, code once.
        let (_none_dir, no_anchor) = fixture("hub-anchor-none");
        let error = open_with_pin(&no_anchor, None, NOW).expect_err("no anchor anywhere refuses");
        assert_eq!(error.code(), Some("root_anchor_missing"));
        assert!(error.to_string().starts_with("root_anchor_missing: "));
        assert_eq!(
            error.to_string().matches("root_anchor_missing").count(),
            1,
            "{error}"
        );
        // No configured anchor with a real build pin: the build pin is the anchor.
        let runtime =
            open_with_pin(&no_anchor, Some(anchor), NOW).expect("the build pin is a usable anchor");
        assert_eq!(runtime.auth.root_key, Some(anchor));
    }

    #[test]
    fn the_hub_entry_auth_verifies_assertions_through_the_opened_chain_and_keeps_the_root_arm() {
        use ed25519_dalek::Signer as _;
        use summrise_protocol::principal::{
            Audience, Policy, PrincipalAssertion, Role as ClaimRole, ASSERTION_VERSION,
        };

        let (_dir, config) = fixture("hub-auth-facts");
        let root_key = root().verifying_key();
        let runtime = open_with_root(&config, root_key, NOW).expect("the hub opens");
        let identity = crate::identity::load_or_mint(&config.data).expect("identity");
        let page_id: String = identity.public_hex().chars().take(32).collect();
        let target = format!("page:{page_id}");
        let (workspace, epoch) = runtime
            .auth
            .workspace_pin
            .clone()
            .expect("the hub entries carry the workspace pin");
        assert_eq!(epoch, 1);
        assert_eq!(runtime.auth.subkey, Some(subkey().verifying_key()));
        assert_eq!(
            runtime.auth.subkey_certificate.as_ref().map(|c| c.epoch),
            Some(1)
        );
        assert_eq!(
            runtime.auth.subkey_min_epoch, 1,
            "HubAuthFacts carries min_epoch = the opened floor"
        );

        let sessions =
            crate::entry::sessions::EntrySessions::open(&config.data).expect("entry sessions");
        let control = Arc::new(crate::entry::upstream::fake::FakeControlPlane::new());
        let mut auth = crate::entry::auth::EntryAuth::new(
            sessions,
            control as Arc<dyn crate::entry::upstream::ControlPlane>,
            runtime.auth.root_key,
            runtime.auth.subkey,
            runtime.auth.subkey_certificate.clone(),
            runtime.auth.subkey_min_epoch,
            runtime.auth.workspace_pin.clone(),
            target,
            Arc::new(vec!["localhost".to_owned()]),
            Arc::new(|| NOW),
        );
        let holder = auth.holder_hex();
        let mint = |signing: &SigningKey,
                    claim_epoch: u64,
                    nonce_byte: u8|
         -> summrise_protocol::AssertionEnvelope {
            let claims = PrincipalAssertion {
                v: ASSERTION_VERSION,
                workspace: workspace.clone(),
                principal: "00".repeat(16),
                role: ClaimRole::Operator,
                services: None,
                grant_epoch: claim_epoch,
                issued_at_ms: NOW - 1_000,
                expires_at_ms: NOW + 300_000,
                audience: Audience::Workspace,
                policy: Policy::Open,
                holder: holder.clone(),
                allow_destructive: false,
                nonce: format!("{nonce_byte:02x}").repeat(16),
            };
            let signature = signing.sign(claims.canonical_message().as_bytes());
            summrise_protocol::AssertionEnvelope {
                assertion: claims,
                signature: hex(&signature.to_bytes()),
            }
        };

        // A subkey-signed assertion at the opened epoch verifies through the chain derived from
        // the resolved root anchor, the carried certificate and the floor.
        let cookie = crate::entry::auth::encode_assertion(&mint(&subkey(), epoch, 1));
        let verified = auth
            .verify(&cookie, "GET", "/session", None)
            .expect("the hub subkey's assertion verifies at the entry");
        assert_eq!(verified.epoch, epoch);
        assert_eq!(verified.workspace, workspace);

        // The root arm stays intact until M4b: a root-signed assertion still verifies.
        let root_cookie = crate::entry::auth::encode_assertion(&mint(&root(), epoch, 2));
        assert!(
            auth.verify(&root_cookie, "GET", "/session", None).is_ok(),
            "the root-acceptance arm remains until M4b"
        );

        // A foreign signer is refused: neither arm falls back to an arbitrary key.
        let foreign = SigningKey::from_bytes(&[0x77; 32]);
        let foreign_cookie = crate::entry::auth::encode_assertion(&mint(&foreign, epoch, 3));
        assert!(auth
            .verify(&foreign_cookie, "GET", "/session", None)
            .is_err());

        // Raising the carried floor above the certificate epoch refuses the subkey assertion.
        auth.subkey_min_epoch = epoch + 1;
        let below_floor = crate::entry::auth::encode_assertion(&mint(&subkey(), epoch, 4));
        assert!(
            auth.verify(&below_floor, "GET", "/session", None).is_err(),
            "a certificate below the carried floor admits nothing"
        );

        // The certificate names epoch 1; an assertion claiming epoch 2 is refused by the chain.
        auth.subkey_min_epoch = epoch;
        let wrong_epoch = crate::entry::auth::encode_assertion(&mint(&subkey(), epoch + 1, 5));
        assert!(
            auth.verify(&wrong_epoch, "GET", "/session", None).is_err(),
            "a certificate for another epoch admits nothing"
        );
    }

    #[test]
    fn the_hub_boot_refusal_codes_are_closed_and_printed_once() {
        let assert_code = |error: HubError, code: &str| {
            assert_eq!(error.code(), Some(code), "code: {error}");
            let text = error.to_string();
            assert!(
                text.starts_with(code),
                "the display starts with the code: {text}"
            );
            assert_eq!(
                text.matches(code).count(),
                1,
                "one code printed once, not twice: {text}"
            );
            text
        };

        // Broken subkey chain: a certificate for another root.
        let (_dir, config) = fixture("hub-code-chain");
        let foreign = summrise_protocol::sign_subkey(
            &SigningKey::from_bytes(&[0x45; 32]),
            1,
            &subkey().verifying_key(),
            NOW - 1_000,
        );
        write_private(
            &config.data.join("control/subkey.cert.json"),
            &serde_json::to_string(&foreign.to_value()).expect("cert json"),
        );
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a foreign chain refuses");
        assert_code(error, "subkey_chain_invalid");

        // Floor above the workspace epoch.
        let (_dir, config) = fixture("hub-code-floor");
        let mut config = config;
        config.role.control.min_epoch = 2;
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a revoked epoch refuses");
        assert_code(error, "subkey_chain_invalid");

        // Seed is not the certificate's key.
        let (_dir, config) = fixture("hub-code-key");
        write_private(
            &config.data.join("control/subkey.seed"),
            &format!("{}\n", hex(&[0x46; 32])),
        );
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a mismatched seed refuses");
        assert_code(error, "subkey_key_mismatch");

        // Missing seed file.
        let (_dir, config) = fixture("hub-code-seed");
        fs::remove_file(config.data.join("control/subkey.seed")).expect("remove seed");
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a missing seed refuses");
        assert_code(error, "subkey_key_unreadable");

        // A second open while the first holds the store lock.
        let (_dir, config) = fixture("hub-code-locked");
        let _held = open_with_root(&config, root().verifying_key(), NOW).expect("first open");
        let error = open_with_root(&config, root().verifying_key(), NOW).expect_err("second open");
        let text = assert_code(error, "hub_store_locked");
        assert!(text.contains("already open"), "{text}");

        // Another host's identity against a hub-bound store.
        let (_dir, config) = fixture("hub-code-mismatch");
        let first = open_with_root(&config, root().verifying_key(), NOW).expect("hub A opens");
        let bound_to = first.control.hub_node_id().to_owned();
        drop(first);
        identity_seed_file(&config.data, OTHER_IDENTITY_SEED);
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("another hub identity refuses");
        let text = assert_code(error, "hub_mismatch");
        assert!(text.contains("bound to hub node"), "{text}");
        assert!(text.contains(&bound_to), "{text}");

        // An unbound store (minimal workspace without `hub`).
        let (_dir, config) = fixture("hub-code-unbound");
        let mut workspace = summrise_control::workspace::Workspace::fresh();
        workspace.id = summrise_control::workspace::WorkspaceId::from_seed(9);
        summrise_control::store::workspace::store::persist(
            &config.data.join("control/workspace.json"),
            &workspace,
        )
        .expect("persist unbound workspace");
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("an unbound store refuses");
        assert_code(error, "hub_unbound");
    }

    #[test]
    fn designate_resolves_the_root_anchor_and_refuses_a_build_pin_mismatch() {
        let (_dir, config) = fixture("hub-designate-anchor");
        let anchor = root().verifying_key();
        write_root_anchor(&config.data, &anchor);
        let config = with_anchor_file(config, "secrets/root.pub");
        let other = SigningKey::from_bytes(&[0x47; 32]).verifying_key();
        let error = futures_lite_block(designate_with_pin(
            &config.data,
            &config.role,
            Some(other),
            NOW,
        ))
        .expect_err("a configured anchor that disagrees with the build pin refuses");
        assert_eq!(error.code(), Some("root_anchor_mismatch"));
        assert!(!config.data.join("control/workspace.json").exists());

        // Placeholder build + configured anchor: designation binds the store.
        let inventory =
            futures_lite_block(designate_with_pin(&config.data, &config.role, None, NOW))
                .expect("a configured anchor alone designates");
        assert!(inventory.starts_with("hub designated:"), "{inventory}");
        let runtime = open_with_pin(&config, None, NOW).expect("the designated store opens");
        let identity = crate::identity::load_or_mint(&config.data).expect("the identity");
        assert_eq!(runtime.control.workspace().hub, Some(identity.public_hex()));
    }

    #[test]
    fn designate_on_a_fresh_store_binds_reports_inventory_and_writes_one_row() {
        let (_dir, config) = fixture("hub-designate-fresh");
        let root_key = root().verifying_key();
        let inventory = futures_lite_block(designate_with_root(
            &config.data,
            &config.role,
            root_key,
            NOW,
        ))
        .expect("designate opens a fresh store");
        assert!(inventory.starts_with("hub designated:"), "{inventory}");
        assert!(inventory.contains("epoch=1"), "{inventory}");
        assert!(inventory.contains("devices=1"), "{inventory}");
        let identity = crate::identity::load_or_mint(&config.data).expect("identity");
        assert!(
            inventory.contains(&format!("hub={}", identity.public_hex())),
            "{inventory}"
        );

        // The binding is recorded in the store...
        let stored: serde_json::Value = serde_json::from_slice(
            &fs::read(config.data.join("control/workspace.json")).expect("workspace.json"),
        )
        .expect("workspace.json is JSON");
        assert_eq!(stored["hub"], identity.public_hex());
        // ...and the one audit row carries the deliberate move.
        let log = fs::read_to_string(config.data.join("events.jsonl")).expect("events.jsonl");
        assert!(
            log.contains("hub.designate"),
            "the move row is written: {log}"
        );

        // A second designation on the now-bound store keeps the binding.
        let again = futures_lite_block(designate_with_root(
            &config.data,
            &config.role,
            root_key,
            NOW,
        ))
        .expect("the second designation succeeds");
        assert!(again.contains("binding=unchanged"), "{again}");
    }

    #[test]
    fn designate_refuses_a_node_role_and_missing_data() {
        let dir = temp_dir("hub-designate-node");
        write_private(&dir.join("role.json"), r#"{"role":"node"}"#);
        let args: Vec<OsString> = [
            "--designate-hub",
            "--data",
            dir.to_str().expect("utf-8 dir"),
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let error = futures_lite_block(designate_from_args(&args))
            .expect_err("a node store cannot be designated as a hub");
        assert!(
            matches!(error, HubError::Usage(_)),
            "the refusal is a usage error: {error}"
        );
        assert!(
            error.to_string().contains("requires the hub role"),
            "{error}"
        );

        let missing: Vec<OsString> = vec![OsString::from("--designate-hub")];
        let error =
            futures_lite_block(designate_from_args(&missing)).expect_err("--data is required");
        assert!(error.to_string().contains("--data"), "{error}");
    }

    #[tokio::test]
    async fn the_hub_entry_health_reports_the_real_device_count_role_scope_and_features() {
        let (_dir, config) = fixture("hub-health");
        let runtime = open_with_root(&config, root().verifying_key(), NOW).expect("hub opens");
        // The boot attached the fact sink and published exactly the epoch fact through it.
        assert_eq!(runtime.fact_sink.published(), 1);
        assert_eq!(runtime.fact_sink.kinds(), vec![ControlFactKind::Epoch]);
        assert!(
            runtime.control_state.fact_sink().is_some(),
            "the same sink is attached to the role"
        );
        let door = crate::entry::serve_entry(
            &config,
            runtime.auth,
            Some(runtime.control_state.clone()),
            None,
            Some(Arc::clone(&runtime.audit_index)),
        )
        .await
        .expect("the hub entry binds")
        .expect("a hub has an entry");
        let answer = crate::entry::test_support::http(
            door.address,
            &crate::entry::test_support::get("localhost", "/health"),
        )
        .await;
        assert_eq!(
            crate::entry::test_support::status(&answer),
            "HTTP/1.1 200 OK",
            "{answer}"
        );
        let body = crate::entry::test_support::body(&answer);
        let value: serde_json::Value = serde_json::from_str(body).expect("health is JSON");
        assert_eq!(value["status"], "ok");
        assert_eq!(value["role"], "hub");
        assert_eq!(value["scope"], "hub");
        assert_eq!(
            value["devices"], 1,
            "the count comes from the opened control store"
        );
        assert_eq!(
            value["online"], 1,
            "self presence reports the hub's own device online"
        );
        assert_eq!(value["control_pending"], 0, "{value}");
        assert_eq!(value["control_stuck"], 0, "{value}");
        assert_eq!(value["features"]["assertion"], 1, "{value}");
        assert_eq!(value["features"]["service_uri"], 1, "{value}");
        assert_eq!(value["features"]["resolve"], 1, "{value}");
        assert_eq!(value["features"]["data_plane"], 1, "{value}");
        assert_eq!(
            value["features"]["presence_view"], 0,
            "self presence answers online facts, not the C4-6 applied-epoch pair: never advertised"
        );
        assert_eq!(value["features"]["control_ack"], 0, "{value}");
        assert!(value["version"].is_string(), "{value}");
        assert!(
            value.get("workspace").is_none() && value.get("hub_node_id").is_none(),
            "health names no workspace or device id: {value}"
        );
    }

    /// B1: the real hub entry's `/fleet` lists the hub's own row online through the attached
    /// self presence, while a second registered device stays offline (remote presence —
    /// rendezvous freshness + mesh session path state — is the remaining follow-up). The same
    /// self-presence source is what `/health` counts.
    #[tokio::test]
    async fn the_hub_entry_fleet_reports_the_hub_itself_online_and_another_device_offline() {
        let other_id = hex(&SigningKey::from_bytes(&OTHER_IDENTITY_SEED)
            .verifying_key()
            .to_bytes());
        let door = crate::entry::test_support::control_door_with(|state| {
            let control = state
                .control
                .as_ref()
                .expect("the control fixture mounts the hub control state");
            control
                .role()
                .devices
                .lock()
                .expect("devices lock")
                .register(
                    &other_id,
                    &other_id,
                    Some("other-box".to_owned()),
                    &[0x55; 32],
                    crate::http::now_ms().max(0) as u64,
                )
                .expect("the second device registers");
        })
        .await;
        let admin = door.cookie(summrise_protocol::principal::Role::Admin);
        let answer = door.call("GET", "/fleet", Some(&admin), "").await;
        assert_eq!(
            crate::entry::test_support::status(&answer),
            "HTTP/1.1 200 OK",
            "{answer}"
        );
        let rows: serde_json::Value =
            serde_json::from_str(crate::entry::test_support::body(&answer)).expect("fleet JSON");
        let rows = rows.as_array().expect("fleet is an array");
        assert_eq!(
            rows.len(),
            2,
            "the hub row plus the second registered device: {rows:?}"
        );
        let hub_row = rows
            .iter()
            .find(|row| row["id"] == door.hub_node_id.as_str())
            .unwrap_or_else(|| panic!("the hub row is listed: {rows:?}"));
        assert_eq!(
            hub_row["online"], true,
            "the hub's own row is online: {hub_row}"
        );
        // Self presence carries the online bit only; it invents no device facts.
        for absent in ["services", "version", "host", "update"] {
            assert!(
                hub_row.get(absent).is_none(),
                "self presence fabricates no {absent}: {hub_row}"
            );
        }
        let other_row = rows
            .iter()
            .find(|row| row["id"] == other_id.as_str())
            .unwrap_or_else(|| panic!("the other device row is listed: {rows:?}"));
        assert_eq!(other_row["name"], "other-box", "{other_row}");
        assert_eq!(
            other_row["online"], false,
            "remote presence is not wired, so the other device stays offline: {other_row}"
        );

        // The same self presence is the one `/health` counts.
        let health = crate::entry::test_support::http(
            door.address,
            &crate::entry::test_support::get("localhost", "/health"),
        )
        .await;
        assert_eq!(
            crate::entry::test_support::status(&health),
            "HTTP/1.1 200 OK",
            "{health}"
        );
        let health: serde_json::Value =
            serde_json::from_str(crate::entry::test_support::body(&health)).expect("health JSON");
        assert_eq!(health["devices"], 2, "{health}");
        assert_eq!(
            health["online"], 1,
            "only the hub's own row is online: {health}"
        );
        assert_eq!(
            health["features"]["presence_view"], 0,
            "the C4-6 applied-epoch/delivery-ledger pair stays unadvertised: {health}"
        );
    }

    /// The real 9VH legacy console state (minimal `workspace.json` `{id,name}`, 14 legacy token
    /// rows, 4 device rows) is copied read-only into a temp data dir and put through the hub
    /// designation then open path. The source snapshot is never written; when the local survey
    /// snapshot is absent (CI), the committed **sanitized** fixture of the same shape replaces
    /// it - no real device key or token hash is committed.
    #[test]
    fn a_real_legacy_console_state_copy_designates_and_opens() {
        let real = Path::new("/mnt/build/m6-survey/9vh-state");
        let sanitized =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/legacy-console-state");
        let (source, provenance) = if real.join("workspace.json").is_file() {
            (real, "real 9VH snapshot copy")
        } else {
            (sanitized.as_path(), "sanitized legacy fixture")
        };
        assert!(
            source.join("workspace.json").is_file(),
            "the sanitized legacy fixture is committed: {}",
            source.display()
        );
        let dir = crate::test_support::TempDir::new("hub-9vh");
        let data = dir.join("data");
        let control = data.join("control");
        fs::create_dir_all(&control).expect("the control dir");
        for file in [
            "workspace.json",
            "tokens.json",
            "devices.json",
            "codes.json",
            "connections.json",
        ] {
            let from = source.join(file);
            if from.is_file() {
                let to = control.join(file);
                fs::copy(&from, &to).expect("the snapshot copy is read-only");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&to, fs::Permissions::from_mode(0o600))
                        .expect("the copied control file is owner-only");
                }
            }
        }
        write_private(
            &control.join("subkey.seed"),
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let certificate =
            summrise_protocol::sign_subkey(&root(), 1, &subkey().verifying_key(), NOW - 1_000);
        write_private(
            &control.join("subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let mut config = hub_config(&data);
        config.role.control.min_epoch = 1;
        let root_key = root().verifying_key();

        // The existing store has no hub binding yet: Open refuses until the deliberate move.
        let refused = open_with_root(&config, root_key, NOW)
            .expect_err("an unbound legacy store refuses a plain open");
        assert!(
            refused.to_string().contains("hub"),
            "the refusal names the missing hub binding: {refused}"
        );

        // `--designate-hub` binds the existing workspace to this hub, self-enrolls its row,
        // counts the legacy rows and never bumps the epoch or rewrites the tokens.
        let inventory = futures_lite_block(designate_with_root(
            &config.data,
            &config.role,
            root_key,
            NOW,
        ))
        .unwrap_or_else(|error| panic!("the legacy store ({provenance}) designates: {error}"));
        assert!(inventory.starts_with("hub designated:"), "{inventory}");
        assert!(inventory.contains("epoch=1"), "{inventory}");
        assert!(
            inventory.contains("devices=5"),
            "4 legacy + the hub row: {inventory}"
        );
        assert!(inventory.contains("tokens=14"), "{inventory}");

        let runtime =
            open_with_root(&config, root_key, NOW).expect("the designated legacy state opens");
        let workspace = runtime.control.workspace_id().as_hex();
        assert_eq!(workspace, "427b2801d9877324791cb743600910d0");
        assert_eq!(
            runtime.control.grant_epoch(),
            1,
            "a legacy minimal workspace defaults to epoch 1"
        );
        let tokens = runtime
            .control
            .tokens
            .lock()
            .expect("tokens lock")
            .list_for(&runtime.control.workspace_id());
        assert_eq!(tokens.len(), 14, "all 14 legacy token rows load");
        assert_eq!(runtime.devices(), 5, "4 legacy devices + the hub row");
        assert!(
            runtime
                .control
                .devices
                .lock()
                .expect("devices lock")
                .list_for(&runtime.control.workspace_id())
                .iter()
                .any(|device| device.id == runtime.control.hub_node_id()),
            "the hub row is visible in the fleet"
        );
        // The legacy tokens themselves are untouched by open.
        let before = fs::read_to_string(control.join("tokens.json")).expect("tokens copy");
        assert!(
            before.contains("ops-desktop"),
            "legacy token rows are preserved"
        );
    }

    /// A tiny executor for the sync tests that need to await one designate call without
    /// pulling a second runtime into every test: the production entry point is async, the
    /// designation logic itself has no concurrent I/O beyond the audit append.
    fn futures_lite_block<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a test runtime")
            .block_on(future)
    }

    #[test]
    fn designate_args_parse_the_documented_invocation() {
        let args: Vec<OsString> = ["--designate-hub", "--data", "/tmp/hub"]
            .iter()
            .map(OsString::from)
            .collect();
        let parsed = parse_designate_args(&args).expect("the documented invocation parses");
        assert_eq!(parsed.data, PathBuf::from("/tmp/hub"));
        assert!(parsed.overrides.role.is_none());
    }

    #[test]
    fn designate_args_refuse_a_missing_data_and_unknown_flag() {
        let missing: Vec<OsString> = vec![OsString::from("--designate-hub")];
        assert!(matches!(
            parse_designate_args(&missing),
            Err(HubError::Usage(_))
        ));
        let unknown: Vec<OsString> = ["--designate-hub", "--data", "/tmp/hub", "--bogus"]
            .iter()
            .map(OsString::from)
            .collect();
        assert!(matches!(
            parse_designate_args(&unknown),
            Err(HubError::Usage(_))
        ));
    }

    /// C5c-1: the hub boot builds its one live identity over the opened control role and the
    /// entry's `LocalControlPlane` translates `auth.exchange`/`auth.refresh` onto it — real
    /// operator-token custody, real epoch-subkey mint, real refresh custody; no scripted reply.
    /// Other operations and malformed bodies are closed refusals on the existing wire.
    #[tokio::test]
    async fn the_hub_control_plane_translates_exchange_refresh_and_revoke_to_the_live_identity() {
        use ed25519_dalek::Verifier as _;
        use summrise_protocol::principal::Role as ClaimRole;
        use summrise_protocol::{Audience, ENTRY_OP_HTTP_REQUEST};

        let (_dir, config) = fixture("hub-identity-wire");
        // The identity mints on the wall clock, so the fixture certificate is signed for that
        // instant (not the tests' fixed NOW) to chain at the assertion's epoch.
        let wall = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let certificate = summrise_protocol::sign_subkey(
            &root(),
            1,
            &subkey().verifying_key(),
            wall.saturating_sub(1_000),
        );
        write_private(
            &config.data.join("control/subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let token = "7c".repeat(32);
        fs::create_dir_all(config.data.join("secrets")).expect("the secrets dir");
        write_private(
            &config.data.join("secrets/operator.token"),
            &format!("{token}\n"),
        );
        let runtime = open_with_root(&config, root().verifying_key(), wall).expect("the hub opens");
        let holder = hex(&ed25519_dalek::SigningKey::from_bytes(&[0x5b; 32])
            .verifying_key()
            .to_bytes());

        // auth.exchange → one owner assertion under the epoch subkey, plus a refresh row.
        let exchange = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_EXCHANGE,
                serde_json::json!({ "holder": holder, "credential": { "token": token } }),
            ))
            .await
            .expect("the local plane answers");
        assert!(exchange.ok, "{exchange:?}");
        assert_eq!(exchange.body["role"], "admin");
        assert_eq!(exchange.body["principal_id"], "00".repeat(16));
        assert_eq!(
            exchange.body["workspace"],
            runtime.control.workspace_id().as_hex()
        );
        assert_eq!(exchange.body["epoch"], 1);
        let refresh = exchange.body["refresh"]
            .as_str()
            .expect("a refresh credential")
            .to_owned();
        assert_eq!(refresh.len(), 64);
        let assertion = exchange.body["assertion"]
            .as_str()
            .expect("an assertion")
            .to_owned();
        assert!(
            !exchange.body.to_string().contains(&token),
            "the operator token never appears in the answer"
        );
        let envelope = summrise_protocol::AssertionEnvelope::from_value(
            &serde_json::from_str(&assertion).expect("assertion JSON"),
        )
        .expect("an assertion envelope");
        assert_eq!(envelope.assertion.holder, holder);
        assert_eq!(envelope.assertion.role, ClaimRole::Admin);
        assert_eq!(envelope.assertion.principal, "00".repeat(16));
        assert_eq!(envelope.assertion.grant_epoch, 1);
        assert_eq!(envelope.assertion.audience, Audience::Workspace);
        // The certificate rides the answer beside the assertion, chains to the fixture root and
        // signed the assertion's canonical message.
        let carried = summrise_protocol::SubkeyCertificate::from_value(&exchange.body["subkey"])
            .expect("the carried certificate");
        let signer = carried
            .verify_chain(&root().verifying_key(), 1, 1, wall)
            .expect("the carried certificate chains at the assertion epoch");
        assert_eq!(signer, subkey().verifying_key());
        let signature = ed25519_dalek::Signature::from_bytes(
            &summrise_control::hex::decode_64(&envelope.signature).expect("signature hex"),
        );
        signer
            .verify(
                envelope.assertion.canonical_message().as_bytes(),
                &signature,
            )
            .expect("the epoch subkey signed the assertion");
        let rows = summrise_control::identity::RefreshCustody::open(config.data.join("control"))
            .expect("the refresh custody opens")
            .rows()
            .expect("the rows read");
        assert_eq!(rows.len(), 1, "exchange writes one hashed refresh row");
        assert_eq!(
            rows[0].refresh_hash,
            summrise_control::identity::RefreshCustody::hash_refresh(&refresh)
        );
        // The live identity mints on the wall clock, so the row's 30-day window starts between
        // the test's own two wall-clock reads.
        let minted_between = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        assert!(
            rows[0].expires_at_ms >= wall + summrise_control::identity::REFRESH_LIFETIME_MS
                && rows[0].expires_at_ms
                    <= minted_between + summrise_control::identity::REFRESH_LIFETIME_MS,
            "the row lives thirty days from the exchange: {}",
            rows[0].expires_at_ms
        );

        // auth.refresh rotates the row once; the old refresh is closed `bad_refresh`.
        let rotated = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_REFRESH,
                serde_json::json!({ "holder": holder, "refresh": refresh, "revoke": false }),
            ))
            .await
            .expect("the local plane answers");
        assert!(rotated.ok, "{rotated:?}");
        let next_refresh = rotated.body["refresh"]
            .as_str()
            .expect("the next refresh")
            .to_owned();
        assert_ne!(next_refresh, refresh);
        assert_eq!(rotated.body["role"], "admin");
        assert_eq!(
            rotated.body["principal_id"],
            "00".repeat(16),
            "refresh re-mints the row's principal"
        );
        let stale = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_REFRESH,
                serde_json::json!({ "holder": holder, "refresh": refresh }),
            ))
            .await
            .expect("the local plane answers");
        assert!(!stale.ok, "{stale:?}");
        assert_eq!(stale.body["error"], "bad_refresh");

        // revoke → `{revoked: true}`, and the rotated refresh dies with the row.
        let revoked = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_REFRESH,
                serde_json::json!({
                    "holder": holder,
                    "refresh": next_refresh,
                    "revoke": true,
                    "assertion": assertion,
                }),
            ))
            .await
            .expect("the local plane answers");
        assert!(revoked.ok, "{revoked:?}");
        assert_eq!(revoked.body, serde_json::json!({ "revoked": true }));
        let dead = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_REFRESH,
                serde_json::json!({ "holder": holder, "refresh": next_refresh }),
            ))
            .await
            .expect("the local plane answers");
        assert!(!dead.ok, "{dead:?}");
        assert_eq!(dead.body["error"], "bad_refresh");

        // Other ops and malformed bodies are closed refusals on the existing wire.
        let other = runtime
            .auth
            .control
            .call(EntryCall::new(ENTRY_OP_HTTP_REQUEST, serde_json::json!({})))
            .await
            .expect("the local plane answers");
        assert!(!other.ok);
        assert_eq!(other.body["error"], "control_op_unsupported");
        for malformed in [
            serde_json::json!({ "holder": holder, "credential": { "token": token, "code": "ab" } }),
            serde_json::json!({ "holder": holder, "credential": {} }),
            serde_json::json!({ "holder": holder }),
        ] {
            let refused = runtime
                .auth
                .control
                .call(EntryCall::new(ENTRY_OP_EXCHANGE, malformed))
                .await
                .expect("the local plane answers");
            assert!(!refused.ok, "{refused:?}");
            assert_eq!(refused.body["error"], "bad_request");
        }
        let malformed_revoke = runtime
            .auth
            .control
            .call(EntryCall::new(
                ENTRY_OP_REFRESH,
                serde_json::json!({ "holder": holder, "refresh": "00".repeat(32), "revoke": "yes" }),
            ))
            .await
            .expect("the local plane answers");
        assert!(!malformed_revoke.ok, "{malformed_revoke:?}");
        assert_eq!(malformed_revoke.body["error"], "bad_request");
    }

    /// F1: the role.json mapping resolves the operator token path under `<data>`, defaulting to
    /// the canonical `<data>/secrets/operator.token` and honoring an explicit relative field.
    #[test]
    fn control_config_from_role_threads_the_role_json_operator_token_path() {
        let dir = crate::test_support::TempDir::new("hub-role-token-map");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data dir");
        let write_role = |control: serde_json::Value| {
            let role = serde_json::json!({
                "role": "hub",
                "entry": {"bind": "127.0.0.1:7736", "allowed_hosts": ["localhost"]},
                "control": control,
            });
            write_private(
                &data.join("role.json"),
                &serde_json::to_string(&role).expect("role json"),
            );
        };
        let parse = || {
            crate::config::Config::parse(
                [
                    OsString::from("--install"),
                    data.join("install").into_os_string(),
                    OsString::from("--data"),
                    data.clone().into_os_string(),
                ],
                |_| None,
            )
            .expect("the role.json layout parses")
        };

        write_role(serde_json::json!({ "min_epoch": 1 }));
        let config = parse();
        assert_eq!(
            control_config_from_role(&data, &config.role).operator_token_file,
            data.join("secrets/operator.token"),
            "omitted role.json field defaults to the canonical secrets path"
        );

        write_role(serde_json::json!({
            "operator_token_file": "secrets/operator.token",
            "min_epoch": 1
        }));
        let config = parse();
        assert_eq!(
            control_config_from_role(&data, &config.role).operator_token_file,
            data.join("secrets/operator.token")
        );

        write_role(serde_json::json!({
            "operator_token_file": "operator.token",
            "min_epoch": 1
        }));
        let config = parse();
        assert_eq!(
            control_config_from_role(&data, &config.role).operator_token_file,
            data.join("operator.token"),
            "an explicit relative field wins over the default"
        );
    }

    /// F1 end-to-end: a hub laid out by `role.json` with its operator token at the canonical
    /// `<data>/secrets/operator.token` signs a browser in at `POST /auth` through the real opened
    /// identity (200 + two HttpOnly/Secure cookies), and a wrong token answers 401 with no cookie
    /// and no new refresh row.
    #[tokio::test]
    async fn a_role_json_hub_with_the_canonical_secrets_operator_token_signs_in() {
        use base64::Engine as _;
        use ed25519_dalek::Verifier as _;
        use summrise_protocol::principal::Role as ClaimRole;
        use summrise_protocol::{AssertionEnvelope, Audience};

        let dir = crate::test_support::TempDir::new("hub-role-signin");
        let data = dir.join("data");
        fs::create_dir_all(data.join("control")).expect("the control dir");
        fs::create_dir_all(data.join("secrets")).expect("the secrets dir");
        let wall = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let token = "6d".repeat(32);
        write_private(
            &data.join("secrets/epoch-1.seed"),
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let certificate = summrise_protocol::sign_subkey(
            &root(),
            1,
            &subkey().verifying_key(),
            wall.saturating_sub(1_000),
        );
        write_private(
            &data.join("secrets/epoch-1.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        write_private(
            &data.join("secrets/root.pub"),
            &format!("{}\n", hex(&root().verifying_key().to_bytes())),
        );
        write_private(&data.join("secrets/operator.token"), &format!("{token}\n"));
        let role = serde_json::json!({
            "role": "hub",
            "entry": {"bind": "127.0.0.1:0", "allowed_hosts": ["localhost"]},
            "control": {
                "store_dir": "control",
                "subkey_key_file": "secrets/epoch-1.seed",
                "subkey_certificate_file": "secrets/epoch-1.cert.json",
                "root_public_key_file": "secrets/root.pub",
                "operator_token_file": "secrets/operator.token",
                "min_epoch": 1,
            },
        });
        write_private(
            &data.join("role.json"),
            &serde_json::to_string_pretty(&role).expect("role json"),
        );

        let config = crate::config::Config::parse(
            [
                OsString::from("--install"),
                dir.join("install").into_os_string(),
                OsString::from("--data"),
                data.clone().into_os_string(),
            ],
            |_| None,
        )
        .expect("the role.json hub layout parses");
        assert_eq!(config.role.role, Role::Hub);
        assert_eq!(
            control_config_from_role(&data, &config.role).operator_token_file,
            data.join("secrets/operator.token")
        );

        let runtime = open_with_pin(&config, None, wall).expect("the role.json hub opens");
        let workspace = runtime.control.workspace_id().as_hex();
        let epoch = runtime.control.grant_epoch();
        let door = crate::entry::serve_entry(
            &config,
            runtime.auth,
            Some(runtime.control_state.clone()),
            None,
            Some(Arc::clone(&runtime.audit_index)),
        )
        .await
        .expect("the hub entry binds")
        .expect("a hub has an entry");
        assert!(
            !data.join("operator.token").exists(),
            "the canonical layout has no legacy <data>/operator.token"
        );

        let post_auth = |body: &str| {
            format!(
                "POST /auth HTTP/1.1\r\nHost: localhost\r\nOrigin: https://localhost\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let answer = crate::entry::test_support::http(
            door.address,
            &post_auth(&serde_json::json!({ "token": token }).to_string()),
        )
        .await;
        assert_eq!(
            crate::entry::test_support::status(&answer),
            "HTTP/1.1 200 OK",
            "{answer}"
        );
        let raw_cookies = crate::entry::test_support::header_values(&answer, "set-cookie");
        assert_eq!(
            raw_cookies.len(),
            2,
            "one assertion and one refresh cookie: {raw_cookies:?}"
        );
        for header in &raw_cookies {
            for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
                assert!(header.contains(attribute), "{attribute}: {header}");
            }
        }
        let cookie_value = |name: &str| -> String {
            raw_cookies
                .iter()
                .find_map(|header| {
                    let (cookie_name, rest) = header.split_once('=')?;
                    (cookie_name == name).then(|| rest.split(';').next().unwrap_or("").to_owned())
                })
                .unwrap_or_else(|| panic!("the {name} cookie is set: {raw_cookies:?}"))
        };
        let assertion_cookie = cookie_value("summrise_entry");
        let refresh_cookie = cookie_value("summrise_entry_refresh");
        assert!(
            !answer.contains(&token) && !answer.contains("assertion"),
            "the operator token and assertion never appear in the answer: {answer}"
        );

        // The assertion is a real epoch-subkey signature for the owner of this workspace.
        let assertion_json = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&assertion_cookie)
            .expect("the assertion cookie is base64url");
        let assertion_value: serde_json::Value =
            serde_json::from_slice(&assertion_json).expect("assertion JSON");
        let envelope =
            AssertionEnvelope::from_value(&assertion_value).expect("an assertion envelope");
        assert_eq!(envelope.assertion.holder.len(), 64);
        assert_eq!(envelope.assertion.role, ClaimRole::Admin);
        assert_eq!(envelope.assertion.principal, "00".repeat(16));
        assert_eq!(envelope.assertion.workspace, workspace);
        assert_eq!(envelope.assertion.grant_epoch, epoch);
        assert_eq!(envelope.assertion.audience, Audience::Workspace);
        let signature = ed25519_dalek::Signature::from_bytes(
            &summrise_control::hex::decode_64(&envelope.signature).expect("signature hex"),
        );
        subkey()
            .verifying_key()
            .verify(
                envelope.assertion.canonical_message().as_bytes(),
                &signature,
            )
            .expect("the hub's epoch subkey signed the assertion");

        // The control refresh custody holds the hash of the browser's refresh cookie.
        let rows = summrise_control::identity::RefreshCustody::open(data.join("control"))
            .expect("the refresh custody opens")
            .rows()
            .expect("the rows read");
        assert_eq!(rows.len(), 1, "the real exchange mints one refresh row");
        assert_eq!(
            rows[0].refresh_hash,
            summrise_control::identity::RefreshCustody::hash_refresh(&refresh_cookie)
        );
        assert_eq!(rows[0].workspace, workspace);
        assert_eq!(rows[0].role, summrise_control::workspace::Role::Admin);

        // The cookies sign the browser in at the entry; verification is offline.
        let session_request = format!(
            "GET /session HTTP/1.1\r\nHost: localhost\r\nCookie: summrise_entry={assertion_cookie}; \
             summrise_entry_refresh={refresh_cookie}\r\nConnection: close\r\n\r\n"
        );
        let answer = crate::entry::test_support::http(door.address, &session_request).await;
        assert_eq!(
            crate::entry::test_support::status(&answer),
            "HTTP/1.1 200 OK",
            "{answer}"
        );
        let session: serde_json::Value =
            serde_json::from_str(crate::entry::test_support::body(&answer)).expect("session JSON");
        assert_eq!(session["authenticated"], true, "{session}");
        assert_eq!(session["via"], "entry", "{session}");
        assert_eq!(session["scope"], "hub", "{session}");
        assert_eq!(session["role"], "admin", "{session}");
        assert_eq!(session["workspace"], workspace, "{session}");

        // A wrong token is a closed 401 with no cookie and no refresh row written.
        let wrong = "00".repeat(32);
        let answer = crate::entry::test_support::http(
            door.address,
            &post_auth(&serde_json::json!({ "token": wrong }).to_string()),
        )
        .await;
        assert_eq!(
            crate::entry::test_support::status(&answer),
            "HTTP/1.1 401 Unauthorized",
            "{answer}"
        );
        assert!(
            crate::entry::test_support::header_values(&answer, "set-cookie").is_empty(),
            "a wrong token sets no cookie: {answer}"
        );
        assert!(
            !answer.contains(&wrong),
            "the presented token is never echoed: {answer}"
        );
        let rows = summrise_control::identity::RefreshCustody::open(data.join("control"))
            .expect("the refresh custody opens")
            .rows()
            .expect("the rows read");
        assert_eq!(rows.len(), 1, "a wrong token adds no refresh row");
    }

    /// C5c-1: a corrupt refresh custody file refuses the hub boot with its closed code before any
    /// listener binds, rather than silently resetting the store.
    #[test]
    fn a_corrupt_refresh_store_refuses_the_hub_open_with_its_closed_code() {
        let (_dir, config) = fixture("hub-corrupt-refresh");
        std::fs::write(config.data.join("control/refresh.json"), b"not-json")
            .expect("the corrupt file is written");
        let error = open_with_root(&config, root().verifying_key(), NOW)
            .expect_err("a corrupt refresh store refuses the hub open");
        assert_eq!(error.code(), Some("refresh_store_unusable"), "{error}");
        assert!(
            error.to_string().starts_with("refresh_store_unusable: "),
            "{error}"
        );
        assert_eq!(
            error.to_string().matches("refresh_store_unusable").count(),
            1,
            "the code is printed once: {error}"
        );
        assert!(
            !error.to_string().contains("not-json"),
            "detail never repeats the file bytes: {error}"
        );
    }

    /// **THE HUB BOOT ATTACHES THE GROUP HOST OVER ITS OPENED CONTROL ROLE.** The group store
    /// migrates `<control>/group.json` from the control devices on the first attach, its
    /// `hub_peer_id` is the hub's own identity (the workspace hub node id), a second attach is
    /// idempotent, and the installed host answers the hub's in-process local-admin call (the
    /// local page's path) without any mesh dial.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_hub_group_host_attaches_over_the_control_role_and_answers_local_admin() {
        use crate::group::{request, GroupHost};

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .expect("the group attach test");
        let (_dir, config) = fixture("hub-group-attach");
        let runtime = open_with_root(&config, root().verifying_key(), NOW).expect("hub opens");
        let hub_peer = runtime.identity.public_hex();
        let group_path = config.data.join("control/group.json");
        assert!(
            !group_path.exists(),
            "a fresh hub has no group file before the group host attaches"
        );

        // The exact call `http::serve` makes on hub boot.
        let (host, migrated) = GroupHost::open(
            runtime.control_state.clone(),
            Some(Arc::clone(&runtime.audit_index)),
            None,
        )
        .expect("the group host opens over the control role");
        assert!(
            migrated,
            "the first attach migrates the workspace into a group"
        );
        assert_eq!(
            host.hub_peer_id(),
            hub_peer,
            "the group store's hub peer id is the hub identity / workspace hub node id"
        );
        assert!(
            group_path.is_file(),
            "the group store lands at control/group.json"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&group_path)
                .expect("the group store exists")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the group store is owner-only");
        }

        // A second attach (the next boot) loads the store; it never re-migrates from devices.
        let (again, migrated_again) = GroupHost::open(
            runtime.control_state.clone(),
            Some(Arc::clone(&runtime.audit_index)),
            None,
        )
        .expect("the existing group store reopens");
        assert!(
            !migrated_again,
            "an existing group.json is never re-migrated"
        );
        assert_eq!(again.hub_peer_id(), hub_peer);

        // Installing the host is what makes the in-process local-admin entry answer: the hub's
        // own page path, no mesh dial, the hub identity as caller.
        crate::mesh::install_group_host(Arc::new(again));
        let answer = crate::mesh::group_local_call(&request("status", serde_json::json!({}), 1))
            .await
            .expect("the installed host answers the local-admin entry");
        assert_eq!(answer["group"]["ok"], true, "{answer}");
        assert_eq!(answer["group"]["op"], "status", "{answer}");
        assert_eq!(answer["group"]["id"], 1, "{answer}");
        assert_eq!(answer["group"]["result"]["joined"], true, "{answer}");
        assert_eq!(answer["group"]["result"]["role"], "admin", "{answer}");
        assert_eq!(
            answer["group"]["result"]["hub_peer_id"],
            hub_peer.as_str(),
            "the local admin sees its own hub peer id as the group address: {answer}"
        );

        crate::mesh::clear_group_host();
        assert!(
            crate::mesh::group_local_call(&request("status", serde_json::json!({}), 2))
                .await
                .is_none(),
            "a process with no installed host answers no local-admin call"
        );
    }
}
