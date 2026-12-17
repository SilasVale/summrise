//! The hub entry: a loopback HTTP listener that serves the embedded operator page, the device's
//! signed identity document, the entry-local probes and the browser sign-in, behind the
//! deployment's TLS reverse proxy.
//!
//! It exists only when `<data>/role.json` names the `hub` role: a node never binds the entry port
//! and never opens the control role. The local entry (the loopback API in [`crate::http`]) is a
//! separate listener on the device's own port and is untouched by this module: the hub entry
//! owns its own router and its own address, and only the page root is shared.
//!
//! TLS is the reverse proxy's; the entry binds loopback only and never reads a certificate or
//! key. `role.json` (or the `--role`/entry dev flags) turns it on; a half or non-loopback
//! configuration is a startup refusal, never a silent downgrade.

use std::net::SocketAddr;
use std::sync::Arc;

use ed25519_dalek::VerifyingKey;

use crate::config::{Config, Role};

pub(crate) mod audit;
pub(crate) mod audit_log;
pub(crate) mod auth;
pub(crate) mod browser;
pub(crate) mod directory;
pub(crate) mod door;
pub(crate) mod events;
pub(crate) mod headers;
pub(crate) mod identity;
pub(crate) mod mcp;
pub(crate) mod mount;
pub(crate) mod origin;
pub(crate) mod reads;
pub(crate) mod routes;
pub(crate) mod sessions;
pub(crate) mod stream;
pub(crate) mod subkey;
pub(crate) mod terminal;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod upstream;

/// The in-process facts the hub entry needs to authenticate a browser assertion and answer the
/// two sign-in bootstrap calls.
///
/// The control role opens before this is built (the hub boot path owns that order); the entry
/// only receives the verified subkey, the workspace pin and the in-process control plane, never
/// the control store or a console link.
pub(crate) struct HubAuthFacts {
    /// The in-process exchange/refresh plane (`LocalControlPlane`, holding the live identity the
    /// hub boot built over its opened control role). A hub that wires no identity answers the
    /// closed `control_identity_unavailable`, never a console link.
    pub(crate) control: Arc<dyn upstream::ControlPlane>,
    /// The resolved workspace root anchor the assertion verifies against (the anchor the hub
    /// boot resolved through `ControlConfig::load_root_anchor`, never a second build-pin read).
    pub(crate) root_key: Option<VerifyingKey>,
    /// The epoch subkey the control role mints assertions with, already chain-checked at open.
    pub(crate) subkey: Option<VerifyingKey>,
    /// The root-signed certificate naming [`Self::subkey`]; the entry re-checks the chain on
    /// every request at the assertion's own epoch under the floor.
    pub(crate) subkey_certificate: Option<summrise_protocol::SubkeyCertificate>,
    /// The revocation floor the certificate is checked under.
    pub(crate) subkey_min_epoch: u64,
    /// `(workspace hex, grant epoch)` this hub serves; `None` refuses every assertion.
    pub(crate) workspace_pin: Option<(String, u64)>,
}

/// Which surface the hub entry serves.
///
/// The public operator page and its sign-in/session/control routes are retired for a group host:
/// production hub boot serves the MCP doors (`/mcp`, `/mcp/all`, `/mcp/:id`), the pre-assertion
/// `/devices` row and `/health` only. Direct fixtures keep the legacy operator door so the
/// entry's page, sign-in, control-mount and stream tests remain meaningful without a group host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum EntryMode {
    /// The legacy operator door: embedded page, sign-in routes, control mount and streams.
    #[default]
    OperatorPage,
    /// The group host: MCP doors, `/devices` preauth and `/health`; no page, auth, operator
    /// session, control mount or page streams.
    GroupHost,
}

/// Why the hub entry could not start.
///
/// Every variant is a refusal: the entry never falls back to a weaker configuration (no TLS
/// listener of its own, no host guard, a different bind), because a door that quietly lost one of
/// them would be a listener the operator did not ask for.
#[derive(Debug)]
pub enum EntryError {
    /// A hub names no `entry.allowed_hosts`; the Host gate needs at least one origin host.
    MissingHosts,
    /// One `allowed_hosts` member is not a usable host name.
    InvalidHost(String),
    /// The hub entry bind is not a loopback address (defense in depth; config refuses first).
    NonLoopback(SocketAddr),
    /// The loopback address could not be bound.
    Bind {
        /// The address as configured.
        address: SocketAddr,
        /// The OS refusal.
        source: std::io::Error,
    },
    /// The device identity could not be read or minted.
    Identity(crate::identity::IdentityError),
    /// The browser authentication state could not be opened.
    Auth(String),
    /// The hub's group store could not be opened or migrated at boot.
    GroupHost(String),
}

impl std::fmt::Display for EntryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EntryError::MissingHosts => {
                write!(f, "the hub entry is on but names no allowed Host value")
            }
            EntryError::InvalidHost(host) => {
                write!(
                    f,
                    "the hub entry's allowed host '{host}' is not a host name"
                )
            }
            EntryError::NonLoopback(address) => {
                write!(
                    f,
                    "the hub entry cannot bind {address}: entries bind loopback only"
                )
            }
            EntryError::Bind { address, source } => {
                write!(f, "cannot bind the hub entry on {address}: {source}")
            }
            EntryError::Identity(error) => write!(f, "{error}"),
            EntryError::Auth(detail) => {
                write!(f, "the hub entry authentication cannot start: {detail}")
            }
            EntryError::GroupHost(detail) => {
                write!(f, "the hub group host could not open: {detail}")
            }
        }
    }
}

impl std::error::Error for EntryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EntryError::Bind { source, .. } => Some(source),
            EntryError::Identity(error) => Some(error),
            EntryError::MissingHosts
            | EntryError::InvalidHost(_)
            | EntryError::NonLoopback(_)
            | EntryError::Auth(_)
            | EntryError::GroupHost(_) => None,
        }
    }
}

impl From<crate::identity::IdentityError> for EntryError {
    fn from(error: crate::identity::IdentityError) -> Self {
        EntryError::Identity(error)
    }
}

/// Start the hub entry when this process is the hub; a node has no entry listener at all.
///
/// The hub boot path opens the control role before calling this; a failure there is a startup
/// refusal before anything binds. This function binds the loopback hub entry (`role.json`
/// `entry.bind`) and returns the running door.
#[cfg_attr(not(test), allow(dead_code))] // direct entry fixtures; production calls the _with_mcp form
pub(crate) async fn serve_entry(
    config: &Config,
    facts: HubAuthFacts,
    control: Option<summrise_control::serve::ControlState>,
    bus: Option<Arc<summrise_bus::Bus>>,
    audit_index: Option<Arc<audit_log::AuditLog>>,
) -> Result<Option<door::EntryDoor>, EntryError> {
    serve_entry_with_mcp(
        config,
        facts,
        control,
        bus,
        audit_index,
        mcp::McpWiring::default(),
    )
    .await
}

/// [`serve_entry`] with the hub process's self-execution and mesh-dial handles wired into the
/// three MCP doors. Production (`http::serve`) calls this; direct entry fixtures keep the default
/// (no server, no mesh: gates and local shapes still answer, forwards are the closed `503`).
pub(crate) async fn serve_entry_with_mcp(
    config: &Config,
    facts: HubAuthFacts,
    control: Option<summrise_control::serve::ControlState>,
    bus: Option<Arc<summrise_bus::Bus>>,
    audit_index: Option<Arc<audit_log::AuditLog>>,
    mcp_wiring: mcp::McpWiring,
) -> Result<Option<door::EntryDoor>, EntryError> {
    serve_entry_with_mcp_mode(
        config,
        facts,
        control,
        bus,
        audit_index,
        mcp_wiring,
        EntryMode::OperatorPage,
    )
    .await
}

/// [`serve_entry_with_mcp`] with the public surface selected by `mode`.
///
/// Production hub boot (`http::serve`) calls this with [`EntryMode::GroupHost`]: no page, no
/// sign-in routes, no operator session store, no cookie assertion, no browser call door, no
/// control mount and no `/events` page stream are built or mounted. Direct fixtures keep
/// [`EntryMode::OperatorPage`] through [`serve_entry_with_mcp`].
pub(crate) async fn serve_entry_with_mcp_mode(
    config: &Config,
    facts: HubAuthFacts,
    control: Option<summrise_control::serve::ControlState>,
    bus: Option<Arc<summrise_bus::Bus>>,
    audit_index: Option<Arc<audit_log::AuditLog>>,
    mcp_wiring: mcp::McpWiring,
    mode: EntryMode,
) -> Result<Option<door::EntryDoor>, EntryError> {
    if config.role.role != Role::Hub {
        return Ok(None);
    }
    let entry = &config.role.hub_entry;
    if entry.allowed_hosts.is_empty() {
        return Err(EntryError::MissingHosts);
    }
    for host in &entry.allowed_hosts {
        if !headers::valid_allowed_host(host) {
            return Err(EntryError::InvalidHost(host.clone()));
        }
    }
    if !entry.bind.ip().is_loopback() {
        return Err(EntryError::NonLoopback(entry.bind));
    }
    let identity = crate::identity::load_or_mint(&config.data)?;
    let release = config.release();
    // The operator surface: page/auth/session/browser/control-mount/streams. A group host
    // builds none of it; the mode chooses once, here, so the router never has to guess.
    let operator = mode == EntryMode::OperatorPage;
    // The resolved workspace root anchor the hub boot used (never a second build-pin
    // derivation): the browser call door chains and verifies against the same anchor.
    let root_anchor = facts.root_key;
    let sessions = if operator {
        Some(
            sessions::EntrySessions::open(&config.data)
                .map_err(|error| EntryError::Auth(error.to_string()))?,
        )
    } else {
        None
    };
    let own_peer = identity.public_hex();
    let page_id: String = own_peer.chars().take(32).collect();
    // M4a: the browser call door chains and verifies against the hub boot's resolved root anchor.
    let browser = if operator {
        browser::from_config(config, control.clone(), root_anchor)
    } else {
        None
    };
    // S4b: the MCP doors' `mcp`/`denied` rows go to the hub audit index through the S4 audit seam.
    // A fixture that opened no index keeps the S4 default sink (rows dropped, no fact published).
    let audit_sink: Arc<dyn mcp::audit::McpAuditSink> = match &audit_index {
        Some(audit) => Arc::new(audit_log::McpCallAudit::new(Arc::clone(audit))),
        None => Arc::new(mcp::audit::NoAudit),
    };
    let mesh = mcp_wiring.mesh.clone();
    // S2: the terminal-stream opener needs the hub's own server (the in-process self target) and
    // the mesh link (the remote grant stream dial) before `build_state` moves the wiring.
    let terminal_mesh = mcp_wiring.mesh.clone();
    let terminal_server = mcp_wiring.server.clone();
    // O18's page bridge writes `page_auth` after the entry auth state exists (below).
    let mut mcp_state = mcp::build_state(
        config,
        &facts,
        control.as_ref(),
        mcp_wiring,
        audit_sink,
        browser.as_ref().map(|entry| Arc::clone(&entry.directory)),
        &own_peer,
    );
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0)
    };
    // S4b: the J-row reads share the boot facts: control resolution/route minting, the mesh link
    // (with the entry's pinned trust) and the hub's own bus for in-process self reads.
    let reads = if operator {
        control.as_ref().map(|control_state| {
            Arc::new(reads::ReadState::production(
                control_state.clone(),
                &facts,
                mesh,
                &config.data,
                bus.clone(),
            ))
        })
    } else {
        None
    };
    // S2: the terminal stream's production opener. The hub entry always wires it when it has the
    // control state to resolve/prepare against (a direct fixture with no control keeps `None`, and
    // the handler answers the closed 503 — never the removed console fallback). A hub with control
    // but no mesh link/server still wires it: its remote/self refusals are closed 503/502.
    let audit = Arc::new(crate::mcp::Audit::new(&config.data));
    let terminal_streams: Option<Arc<dyn upstream::TerminalStreamOpener>> = if operator {
        control.as_ref().map(|control_state| {
            Arc::new(terminal::ProductionTerminalStreams::production(
                control_state.clone(),
                &facts,
                terminal_mesh,
                terminal_server,
                &config.data,
            )) as Arc<dyn upstream::TerminalStreamOpener>
        })
    } else {
        None
    };

    let auth = match (operator, sessions) {
        (true, Some(sessions)) => Some(Arc::new(auth::EntryAuth::new(
            sessions,
            facts.control,
            facts.root_key,
            facts.subkey,
            facts.subkey_certificate,
            facts.subkey_min_epoch,
            facts.workspace_pin,
            format!("page:{page_id}"),
            Arc::new(entry.allowed_hosts.clone()),
            Arc::new(now),
        ))),
        _ => None,
    };
    // O18: the page-door verifier the `/mcp` bridge uses for a presented page credential. The
    // same entry auth state that verifies cookies/headers owns the pinned trust and replay log.
    mcp_state.page_auth = auth.clone();
    // The group host (group-host mode only): open/migrate `<control>/group.json`, attach the MCP
    // hook over the one MCP state built above (same control, audit sink, mesh dialer, self server
    // and route directory as the entry's MCP doors), and install it into the mesh before the
    // entry binds. The hub keeps it for the life of the process. A group frame arriving before
    // this point answers `group_disabled`, which the member client treats as retryable
    // `host_unreachable`, never a state change.
    if mode == EntryMode::GroupHost {
        if let Some(control_state) = control.as_ref() {
            let (mut host, migrated) =
                crate::group::GroupHost::open(control_state.clone(), audit_index.clone(), None)
                    .map_err(|error| EntryError::GroupHost(error.to_string()))?;
            let hook = Arc::new(crate::entry::mcp::group::GroupMcpHookImpl::new(
                mcp_state.clone(),
                host.store_handle(),
            ));
            host.set_mcp_hook(hook);
            // A direct entry fixture in a test must not leak a process-global group host; the
            // production boot is the only installer (mesh group tests install their own seam).
            #[cfg(not(test))]
            crate::mesh::install_group_host(Arc::new(host));
            #[cfg(test)]
            drop(host);
            eprintln!("summrise-device: group host attached (migrated={migrated})");
        }
    }
    // S3b: the hub entry's fleet follows the hub's own journal in-process plus one
    // `events.follow` per fleet device the presence source lists online. Without a local
    // journal there is no source at all: `/events` answers closed 503, never a console fallback.
    let self_device = identity.public_hex();
    let events = match (&auth, operator) {
        (Some(auth), true) => bus
            .clone()
            .map(|bus| events::hub::hub_fleet(config, control.clone(), auth, bus, self_device)),
        _ => None,
    };
    let state = door::DoorState {
        mode,
        page: Arc::new(summrise_console_page::StaticPage::new(&release.version)),
        identity: Arc::new(identity),
        role: Role::Hub,
        allowed_hosts: Arc::new(entry.allowed_hosts.clone()),
        trusted_proxy: entry.trusted_proxy,
        version: Arc::from(release.version.as_str()),
        started: std::time::Instant::now(),
        // The browser call door is a separate opt-in: without it the entry is the page, the
        // identity document and the sign-in routes only.
        browser,
        // The three hub MCP doors (`/mcp`, `/mcp/all`, `/mcp/:device`): always built for a hub,
        // with the process's control state, self server and mesh dialer when the boot provided
        // them. A fixture with no control still answers the closed gate, never a shadow path.
        mcp: Some(Arc::new(mcp_state)),
        auth,
        // The control router's one ingress row goes to the same audit log as every other door
        // row (the data directory `browser.rs`'s ingress row is built from).
        audit,
        // The hub audit index the `/audit*` reads answer from (`None` only in direct fixtures).
        audit_index,
        // The J-row read state: `None` only in direct fixtures with no control role.
        reads,
        // The opened control state, when this entry is the hub (the hub boot opened it before
        // binding). A direct test fixture may serve the page/probes without one.
        control,
        // The C3_6 streaming state (N5): one process-wide registry and viewer cap, empty at boot.
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(stream::ViewerCaps::new(stream::MAX_VIEWERS_TOTAL)),
        // S2: the hub entry's device-addressed terminal-stream opener (mesh grant stream door or
        // the hub's own in-process target admission/producer). `None` only for a direct fixture
        // with no control state; the handler then answers the closed 503, never a console link.
        terminal_streams,
        events,
    };
    let router = door::public_router(state);
    door::serve(entry.bind, router).await.map(Some)
}
