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

use std::ffi::OsString;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::VerifyingKey;
use summrise_control::audit::ControlAudit;
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::role::{
    ControlFact, ControlFactKind, ControlFactSink, ControlRole, OpenMode,
};
use summrise_control::serve::{ControlState, DayView, FleetDay, MeshRouteBroker};
use summrise_control::workspace::WorkspaceId;
use summrise_mesh::Identity;
use summrise_protocol::{EntryCall, EntryReply};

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
    /// opened role with the hub's audit bridge, mesh route broker and fact sink attached.
    pub(crate) control_state: ControlState,
    /// The pending fact sink attached to the role (delivery over the mesh is M4a P7).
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
#[derive(Debug)]
pub(crate) enum HubError {
    /// The custody chain, the pinned root, the identity or a control-role bootstrap file could
    /// not be used.
    Custody(String),
    /// The one-shot `--designate-hub` command was given an unusable invocation.
    Usage(String),
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubError::Custody(detail) => {
                write!(f, "the hub control role cannot open: {detail}")
            }
            HubError::Usage(detail) => write!(f, "--designate-hub: {detail}"),
        }
    }
}

impl std::error::Error for HubError {}

/// The in-process control plane for exchange/refresh.
///
/// Until the control role's identity flow is wired, `call` answers the typed unavailable error;
/// the entry's `/auth` then refuses closed rather than falling back to a console link.
pub(crate) struct LocalControlPlane;

impl ControlPlane for LocalControlPlane {
    fn call<'a>(
        &'a self,
        _call: EntryCall,
    ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
        Box::pin(async { Err(UpstreamError::Unavailable) })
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

/// The control-fact sink attached at hub boot: holds the signed fact the role published so the
/// seam is live and testable, without inventing a mesh delivery path here. M4a P7 owns the
/// mesh broadcast (dial each registered/online node with the control-only frame); until it
/// lands, every published fact stays pending in memory and is logged as pending, never dropped
/// silently. TODO(M5-P7): replace this sink with the mesh broadcast.
#[derive(Default)]
pub(crate) struct PendingFactSink {
    facts: std::sync::Mutex<Vec<ControlFact>>,
}

impl ControlFactSink for PendingFactSink {
    fn publish(&self, fact: ControlFact) {
        self.facts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(fact);
    }
}

impl PendingFactSink {
    /// How many facts this process's role has published since boot.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn published(&self) -> usize {
        self.facts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// The kinds of the facts published so far, in publish order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn kinds(&self) -> Vec<ControlFactKind> {
        self.facts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|fact| fact.kind)
            .collect()
    }
}

/// Assemble the control state over an opened role: the control role's action rows go to the hub
/// audit index, route candidates come from the configured mesh broker lookup, the fact seam is
/// attached (M4a P7 owns delivery) and `/fleet`'s `today` counts come from the same audit day
/// reader `/audit/day` serves. Presence, mesh readiness and identity stay at their closed defaults
/// until their owning slices wire them.
fn control_state_for(
    _config: &Config,
    role: &Arc<ControlRole>,
    fact_sink: Arc<PendingFactSink>,
    audit_index: Arc<AuditLog>,
) -> ControlState {
    let now = Arc::new(|| crate::http::now_ms().max(0) as u64);
    ControlState::new(Arc::clone(role))
        .with_audit(audit_index.clone() as Arc<dyn ControlAudit>)
        .with_fleet_day(Arc::new(HubFleetDay {
            audit: Arc::clone(&audit_index),
            now,
        }))
        .with_route_broker(Arc::new(MeshRouteBroker))
        .with_fact_sink(fact_sink)
}

/// The build-pinned workspace root the subkey chain is checked against.
fn pinned_root() -> Result<VerifyingKey, HubError> {
    crate::console::pinned_console_key().map_err(|error| {
        HubError::Custody(format!(
            "the workspace root key pin is unavailable: {error}"
        ))
    })
}

/// The epoch floor the control role opens under: the configured deployment floor and the
/// process's persisted/credential floor (M5 `process_min_epoch`), whichever is higher. Never a
/// second environment read: the process floor is the one M5 seam.
fn floor(configured: u64) -> u64 {
    configured.max(crate::node::process_min_epoch())
}

/// The control-role configuration this deployment's role facts name.
fn control_config(config: &Config) -> Result<ControlConfig, HubError> {
    let deployment = &config.role.control;
    let data = &config.data;
    let subkey = SubkeyConfig {
        key_file: deployment.subkey_key_path(data),
        certificate_file: deployment.subkey_certificate_path(data),
        min_epoch: floor(deployment.min_epoch),
    };
    let mut control = ControlConfig::for_store(data, subkey);
    control.control_dir = deployment.store_path(data);
    control.mesh_broker = config.mesh_broker.clone();
    control.mesh_broker_trust = crate::mesh::broker_trust(config).map_err(|error| {
        HubError::Custody(format!("the mesh broker trust facts are unusable: {error}"))
    })?;
    Ok(control)
}

/// Open the hub role when `config` names it; a node returns `Ok(None)` without touching any
/// control path or the entry port.
pub(crate) fn open(config: &Config) -> Result<Option<HubRuntime>, HubError> {
    if config.role.role != Role::Hub {
        return Ok(None);
    }
    let root_key = pinned_root()?;
    let now = crate::http::now_ms().max(0) as u64;
    Ok(Some(open_with_root(config, root_key, now)?))
}

/// Open the hub role against an explicit root anchor and clock (the test seam; the production
/// caller is [`open`] with the build pin and the wall clock).
pub(crate) fn open_with_root(
    config: &Config,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<HubRuntime, HubError> {
    let identity = crate::identity::load_or_mint(&config.data).map_err(|error| {
        HubError::Custody(format!("the device identity cannot be used: {error}"))
    })?;
    let hub_node_id = identity.public_hex();
    let control = control_config(config)?;
    let role = Arc::new(
        ControlRole::open(
            &control.control_dir,
            &control,
            &hub_node_id,
            &root_key,
            OpenMode::Open,
            now_ms,
        )
        .map_err(|error| HubError::Custody(error.to_string()))?,
    );
    let fact_sink = Arc::new(PendingFactSink::default());
    // The hub audit index is opened before the entry binds: a store that cannot open is a startup
    // refusal, never a silently dropped audit history.
    let audit_index = Arc::new(
        AuditLog::open(
            &config.data,
            Arc::new(|| crate::http::now_ms().max(0) as u64),
        )
        .map_err(|error| HubError::Custody(format!("the hub audit index cannot open: {error}")))?,
    );
    let control_state = control_state_for(
        config,
        &role,
        Arc::clone(&fact_sink),
        Arc::clone(&audit_index),
    );
    // Publish the boot epoch fact through the attached sink (the frame is signed by the current
    // subkey); M4a P7 replaces the pending sink with the mesh delivery.
    role.publish_epoch_fact(role.grant_epoch(), now_ms);
    Ok(runtime_from_role(
        identity,
        root_key,
        role,
        audit_index,
        control_state,
        fact_sink,
    ))
}

/// Assemble the entry facts from an opened control role.
fn runtime_from_role(
    identity: Identity,
    root_key: VerifyingKey,
    role: Arc<ControlRole>,
    audit_index: Arc<AuditLog>,
    control_state: ControlState,
    fact_sink: Arc<PendingFactSink>,
) -> HubRuntime {
    let workspace = role.workspace_id().as_hex();
    let epoch = role.grant_epoch();
    let subkey = role.subkey();
    let subkey_key = subkey.key.verifying_key();
    let subkey_min_epoch = subkey.min_epoch;
    HubRuntime {
        auth: HubAuthFacts {
            control: Arc::new(LocalControlPlane),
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
    }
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
    let root_key = pinned_root()?;
    let now = crate::http::now_ms().max(0) as u64;
    designate_with_root(&parsed.data, &role_config, root_key, now).await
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

/// Bind the store to this hub's own node id under an explicit root anchor and clock (the test
/// seam; the production caller is [`designate_from_args`] with the build pin and the wall clock).
pub(crate) async fn designate_with_root(
    data: &Path,
    role_config: &RoleConfig,
    root_key: VerifyingKey,
    now_ms: u64,
) -> Result<String, HubError> {
    let identity = crate::identity::load_or_mint(data).map_err(|error| {
        HubError::Custody(format!("the device identity cannot be used: {error}"))
    })?;
    // The one-shot reads the persisted pin floor exactly as the hub boot loads it, so the
    // certificate is checked under the same floor the serving hub will open with. Read-only: the
    // one-shot installs no process global and writes no pin file (the serving boot installs the
    // saved floor through `node::boot_pin` before `hub::open`).
    let persisted = crate::node::load_or_seed(data, &identity, None, now_ms).map_err(|error| {
        HubError::Custody(format!("the persisted pin floor is unusable: {error}"))
    })?;
    let hub_node_id = identity.public_hex();
    let deployment = &role_config.control;
    let subkey = SubkeyConfig {
        key_file: deployment.subkey_key_path(data),
        certificate_file: deployment.subkey_certificate_path(data),
        min_epoch: floor(deployment.min_epoch).max(persisted.floor),
    };
    let mut control = ControlConfig::for_store(data, subkey);
    control.control_dir = deployment.store_path(data);
    let role = ControlRole::open(
        &control.control_dir,
        &control,
        &hub_node_id,
        &root_key,
        OpenMode::Designate,
        now_ms,
    )
    .map_err(|error| HubError::Custody(error.to_string()))?;
    // The designation publishes the current epoch fact through the sink; delivery over the
    // mesh is M4a P7 (the one-shot has no listener and no mesh dial here). TODO(M5-P7).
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
        assert_eq!(value["online"], 0, "no presence source is wired in M3b");
        assert_eq!(value["control_pending"], 0, "{value}");
        assert_eq!(value["control_stuck"], 0, "{value}");
        assert_eq!(value["features"]["assertion"], 1, "{value}");
        assert_eq!(value["features"]["service_uri"], 1, "{value}");
        assert_eq!(value["features"]["resolve"], 1, "{value}");
        assert_eq!(value["features"]["data_plane"], 1, "{value}");
        assert_eq!(
            value["features"]["presence_view"], 0,
            "no presence source answers: never advertised"
        );
        assert_eq!(value["features"]["control_ack"], 0, "{value}");
        assert!(value["version"].is_string(), "{value}");
        assert!(
            value.get("workspace").is_none() && value.get("hub_node_id").is_none(),
            "health names no workspace or device id: {value}"
        );
    }

    /// The real 9VH legacy console state (minimal `workspace.json` `{id,name}`, 14 legacy token
    /// rows, 4 device rows) is copied read-only into a temp data dir and put through the hub
    /// designation then open path. The source snapshot is never written.
    #[test]
    fn a_real_legacy_console_state_copy_designates_and_opens() {
        let source = Path::new("/mnt/build/m6-survey/9vh-state");
        if !source.join("workspace.json").is_file() {
            eprintln!(
                "summrise-device: 9VH legacy-state snapshot absent; skipping the real-copy test"
            );
            return;
        }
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
                fs::copy(&from, control.join(file)).expect("the snapshot copy is read-only");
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
        .expect("the legacy store designates");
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
}
