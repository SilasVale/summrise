//! The node view: one device as a typed, derived answer to "what is this and what does it offer".
//!
//! A **node** is one device's identity plus the services it offers. There is no second identity and
//! no new credential here: the node id is the Ed25519 peer id the device already keeps in
//! `<data>/identity.key`, the same key the console channel, the mesh and a console grant name. The
//! view is derived and read-only - it reads the identity (it never mints one), the capability
//! registry and the configured panel port, and it persists nothing.
//!
//! The panel is an address, not a service: [`NodePanel::uri`] derives `panel://<node id>` at the
//! door, and the device never registers it. The one registered member stays
//! [`ServiceRegistration`] v1, built here so the node module is its single source.

// P2-2's console identity check is the view's first runtime reader; the rest of the view is
// exercised by this module's tests, so it is not dead - only not yet wired.
#![allow(dead_code)]

use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use summrise_protocol::{ServiceName, ServiceRegistration};

use crate::config::Config;
use crate::identity;

/// A node's id: this device's Ed25519 peer id, exactly 64 lowercase hex characters.
///
/// The type is the validation: the only way in is [`NodeId::parse`], so an id that reaches the
/// console channel, the mesh, a grant or the panel address is already canonical. Lowercase only -
/// the console canonicalises, and two spellings of one key would be two names for one node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct NodeId(String);

/// Why a string is not a node id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NodeIdError {
    /// The id is not exactly 64 characters (short or long).
    Length {
        /// The rejected length, in bytes.
        len: usize,
    },
    /// A character is not a lowercase hex digit: uppercase letters and anything outside
    /// `[0-9a-f]` are refused.
    NotLowercaseHex {
        /// The byte offset of the character.
        index: usize,
        /// The rejected character.
        ch: char,
    },
}

impl NodeId {
    /// Parse and validate a node id.
    pub(crate) fn parse(value: &str) -> Result<NodeId, NodeIdError> {
        if value.len() != 64 {
            return Err(NodeIdError::Length { len: value.len() });
        }
        for (index, ch) in value.char_indices() {
            if !ch.is_ascii_digit() && !('a'..='f').contains(&ch) {
                return Err(NodeIdError::NotLowercaseHex { index, ch });
            }
        }
        Ok(NodeId(value.to_owned()))
    }

    /// The id as a string slice.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the console channel's registered id names this node.
    ///
    /// Both sides are [`NodeId`] before they are compared, so the answer is about keys, never
    /// spellings: the console canonicalises its id to lowercase hex, and a second spelling of one
    /// key is not a second node. An id that is not a canonical node id names no node at all.
    pub(crate) fn names_channel(&self, channel_id: &str) -> bool {
        NodeId::parse(channel_id).is_ok_and(|channel| &channel == self)
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The workspace and epoch floor a verified enrollment credential pins on this device.
///
/// P3-2 learns this from the signed credential and only holds it; later slices raise the epoch
/// from signed facts and check claims against it. The pin is monotonic: a different workspace is
/// never adopted and a lower epoch never lowers it. Both refusals are fieldless typed codes, so no
/// id reaches a caller-facing answer.
///
/// C4-5: an epoch learned when the credential was issued is a **floor, not a confirmation**. Only
/// a signed fact (a control frame, or a credential whose epoch is strictly higher) proves the pin
/// is current; until one arrives, an equal-epoch credential is refused, because a device that was
/// offline during a bump cannot tell an equal epoch from a stale one. `confirmed_at_ms` is the
/// device-clock instant of that proof and lives in memory only: a restart re-seeds the pin from the
/// enrollment credential and forgets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspacePin {
    workspace: String,
    grant_epoch: u64,
    confirmed_at_ms: Option<u64>,
}

/// Why a fact could not be reconciled with the pinned workspace and epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinMismatch {
    /// The fact names a different workspace; a pin is never adopted from a stranger.
    Workspace,
    /// The fact's epoch is below the pin.
    Stale,
}

impl fmt::Display for PinMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Workspace => "the fact names another workspace",
            Self::Stale => "the fact predates the pinned epoch",
        })
    }
}

impl std::error::Error for PinMismatch {}

impl WorkspacePin {
    /// Pin the validated workspace and epoch of a v1 credential.
    pub(crate) fn from_credential(workspace: &str, grant_epoch: u64) -> Self {
        Self {
            workspace: workspace.to_owned(),
            grant_epoch,
            confirmed_at_ms: None,
        }
    }

    /// The pinned workspace hex.
    pub(crate) fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The pinned epoch floor.
    pub(crate) fn grant_epoch(&self) -> u64 {
        self.grant_epoch
    }

    /// When a signed fact last proved this pin current, on the device's clock; `None` is a floor.
    pub(crate) fn confirmed_at_ms(&self) -> Option<u64> {
        self.confirmed_at_ms
    }

    /// Whether a signed fact has proved this pin current.
    pub(crate) fn is_confirmed(&self) -> bool {
        self.confirmed_at_ms.is_some()
    }

    /// Whether a signed fact may be admitted, and whether it raises the floor.
    pub(crate) fn admits(&self, workspace: &str, grant_epoch: u64) -> Result<(), PinMismatch> {
        if workspace != self.workspace {
            return Err(PinMismatch::Workspace);
        }
        if grant_epoch < self.grant_epoch {
            return Err(PinMismatch::Stale);
        }
        Ok(())
    }
}

impl fmt::Display for NodeIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeIdError::Length { len } => write!(
                f,
                "a node id is exactly 64 lowercase hex characters, not {len}"
            ),
            NodeIdError::NotLowercaseHex { index, ch } => write!(
                f,
                "a node id is lowercase hex; {ch:?} at byte {index} is not"
            ),
        }
    }
}

impl std::error::Error for NodeIdError {}

/// The panel door this node serves: loopback only, on the device's own HTTP port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NodePanel {
    /// The loopback port the panel is served on (the device's configured port).
    port: u16,
}

impl NodePanel {
    /// The panel's local origin - the only address it is actually served on.
    pub(crate) fn local_origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The panel's fleet address: the panel scheme over the node id.
    ///
    /// It is derived at the door and never registered as a service (A3 D4/D6): a registration is a
    /// claim about what the channel serves, and the panel is a separate, loopback-only door.
    pub(crate) fn uri(&self, id: &NodeId) -> String {
        format!("panel://{id}")
    }
}

/// One device as a node: its id, the services it offers and its panel door.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    id: NodeId,
    services: Vec<ServiceName>,
    panel: NodePanel,
}

impl Node {
    /// Derive the view from the running configuration.
    ///
    /// It reads the identity file; it never mints one. A device with no identity has no node id, and
    /// that is a typed refusal naming the file, not a reason to create a key.
    pub(crate) fn from_config(config: &Config) -> Result<Node, NodeError> {
        let path = config.data.join(identity::IDENTITY_FILE);
        let id = match identity::peer_id(&config.data) {
            Ok(Some(id)) => {
                NodeId::parse(&id).map_err(|source| NodeError::InvalidId { value: id, source })?
            }
            Ok(None) => return Err(NodeError::NoIdentity { path }),
            Err(source) => return Err(NodeError::Identity { path, source }),
        };
        Ok(Node {
            id,
            services: service_names(),
            panel: NodePanel { port: config.port },
        })
    }

    /// The node's id.
    pub(crate) fn id(&self) -> &NodeId {
        &self.id
    }

    /// The services this node offers.
    pub(crate) fn services(&self) -> &[ServiceName] {
        &self.services
    }

    /// The registration the status frame carries: this node's services, in their one wire shape.
    pub(crate) fn registration(&self) -> ServiceRegistration {
        ServiceRegistration::new(self.services.clone())
    }

    /// The node's panel door.
    pub(crate) fn panel(&self) -> &NodePanel {
        &self.panel
    }
}

/// The service names this device offers: one per capability the registry declares.
///
/// The registry is the device's own declaration of what it serves, so the directory's names are
/// read from it rather than kept as a second list that could drift. Every capability name is a
/// valid [`ServiceName`] (a test asserts it), so an invalid one is a programming error, not a
/// runtime state.
pub(crate) fn service_names() -> Vec<ServiceName> {
    summrise_core::registry::CAPABILITIES
        .iter()
        .map(|capability| {
            ServiceName::parse(capability.name).expect("every capability name is a service name")
        })
        .collect()
}

/// The `services` member of the status frame: the device's one registration shape.
///
/// The node module is its single source. It derives from the capability registry alone, so the
/// frame does not need an identity or a panel to say what the device offers.
pub(crate) fn registration() -> ServiceRegistration {
    ServiceRegistration::new(service_names())
}

/// Why a node view could not be derived.
#[derive(Debug)]
pub(crate) enum NodeError {
    /// No identity file: the node has no id, and the view never mints one.
    NoIdentity {
        /// The identity file's path, so the message names the file without ever naming a secret.
        path: PathBuf,
    },
    /// The identity file exists but could not be read or verified.
    Identity {
        /// The identity file's path.
        path: PathBuf,
        /// The identity refusal.
        source: identity::IdentityError,
    },
    /// The identity's public key is not a canonical node id.
    InvalidId {
        /// The id as read. It is a public key, not a secret.
        value: String,
        /// The shape refusal.
        source: NodeIdError,
    },
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeError::NoIdentity { path } => write!(
                f,
                "no device identity at {}: a node id is read from it, never minted",
                path.display()
            ),
            NodeError::Identity { path, source } => write!(
                f,
                "the device identity {} is unusable: {source}",
                path.display()
            ),
            NodeError::InvalidId { value, source } => write!(
                f,
                "the device identity's public key {value} is not a node id: {source}"
            ),
        }
    }
}

impl std::error::Error for NodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NodeError::NoIdentity { .. } => None,
            NodeError::Identity { source, .. } => Some(source),
            NodeError::InvalidId { source, .. } => Some(source),
        }
    }
}

/// Why an epoch-bearing credential was refused. Fieldless: no workspace, device id or number
/// reaches a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EpochRefusal {
    /// The credential's epoch is below the pin.
    Stale,
    /// The credential's epoch equals the pin, but no signed fact has confirmed that pin. A device
    /// that was offline during a bump may hold a pin that is behind, so an equal epoch proves
    /// nothing on its own.
    Unconfirmed,
}

impl EpochRefusal {
    /// The closed-set name an audit row or a door may record.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Stale => "stale_epoch",
            Self::Unconfirmed => "epoch_unconfirmed",
        }
    }
}

impl fmt::Display for EpochRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stale => "the credential predates this device's epoch",
            Self::Unconfirmed => "this device has not confirmed its epoch with the console yet",
        })
    }
}

impl std::error::Error for EpochRefusal {}

/// Move P3-2's credential pin to a verified signed fact; `Ok(true)` only when it moved.
///
/// A different workspace is refused outright, a lower or equal epoch is a no-op, and only a higher
/// epoch for the pinned workspace raises the floor. A raise is also the confirmation: the fact that
/// raised the floor is signed and current, so it proves the pin. The workspace itself is never
/// re-adopted.
pub(crate) fn raise(
    pin: &mut Option<WorkspacePin>,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinMismatch> {
    match pin {
        None => {
            *pin = Some(WorkspacePin {
                workspace: workspace.to_owned(),
                grant_epoch: epoch,
                confirmed_at_ms: Some(now_ms),
            });
            Ok(true)
        }
        Some(current) => {
            if workspace != current.workspace() {
                return Err(PinMismatch::Workspace);
            }
            if epoch <= current.grant_epoch() {
                return Ok(false);
            }
            current.grant_epoch = epoch;
            current.confirmed_at_ms = Some(now_ms);
            Ok(true)
        }
    }
}

/// Confirm the pin from a signed control fact: an equal epoch confirms it, a higher one raises and
/// confirms it, and a lower one is a replay that changes nothing.
///
/// This is the one path that may confirm an equal epoch: the console writes its current epoch on
/// the channel, so a fact at the pinned epoch is the console's statement that the pin is current.
/// A credential at the same epoch is not that statement and never confirms (see [`raise`]).
pub(crate) fn confirm(
    pin: &mut Option<WorkspacePin>,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinMismatch> {
    if pin.is_none() {
        *pin = Some(WorkspacePin {
            workspace: workspace.to_owned(),
            grant_epoch: epoch,
            confirmed_at_ms: Some(now_ms),
        });
        return Ok(true);
    }
    let current = pin.as_mut().expect("the pin was just set");
    if workspace != current.workspace() {
        return Err(PinMismatch::Workspace);
    }
    if epoch < current.grant_epoch() {
        return Ok(false);
    }
    let raised = epoch > current.grant_epoch();
    if raised {
        current.grant_epoch = epoch;
    }
    // The first confirmation stands: a replay of the same fact must not extend it.
    let confirmed = raised || current.confirmed_at_ms.is_none();
    if confirmed {
        current.confirmed_at_ms = Some(now_ms);
    }
    Ok(raised || confirmed)
}

/// The one epoch admission both credential doors call.
///
/// Epoch 0 means a signer that predates the field: the legacy grant is admitted exactly as before.
/// With a pin, a lower epoch is stale and a higher one is admitted (the caller confirms the pin to
/// it). An equal epoch is admitted only once a signed fact has confirmed the pin; while it is
/// unconfirmed, `enforce_confirm` turns it into [`EpochRefusal::Unconfirmed`]. The flag is the
/// documented `SUMMRISE_C4_EPOCH_CONFIRM` rollback: off is today's admission.
pub(crate) fn admit_epoch(
    grant_epoch: u64,
    pin: Option<&WorkspacePin>,
    enforce_confirm: bool,
) -> Result<(), EpochRefusal> {
    if grant_epoch == 0 {
        return Ok(());
    }
    let Some(pin) = pin else {
        return Ok(());
    };
    if pin.admits(pin.workspace(), grant_epoch).is_err() {
        return Err(EpochRefusal::Stale);
    }
    if grant_epoch == pin.grant_epoch() && enforce_confirm && !pin.is_confirmed() {
        return Err(EpochRefusal::Unconfirmed);
    }
    Ok(())
}

static EPOCH_PIN: OnceLock<Mutex<Option<WorkspacePin>>> = OnceLock::new();

/// The one lock for tests that read or move the process-wide pin.
///
/// The pin is a process global, so tests in different modules of this binary (the console's
/// control frames, the remote assertion doors) would otherwise race: one test's raise is
/// another's stale refusal. Test-only; no production path takes it.
#[cfg(test)]
pub(crate) static EPOCH_TEST_LOCK: Mutex<()> = Mutex::new(());

fn pin_state() -> &'static Mutex<Option<WorkspacePin>> {
    EPOCH_PIN.get_or_init(|| Mutex::new(None))
}

/// Seed the boot's pin from the verified enrollment credential at channel open.
pub(crate) fn seed_pin(pin: WorkspacePin) {
    *pin_state().lock().expect("the epoch pin") = Some(pin);
}

/// The current pin, copied out so a check never holds a lock across a decision.
pub(crate) fn current_pin() -> Option<WorkspacePin> {
    pin_state().lock().expect("the epoch pin").clone()
}

/// Apply a verified control-state fact to the boot's pin. Silent on a mismatch or replay.
pub(crate) fn raise_pin(workspace: &str, epoch: u64, now_ms: u64) -> bool {
    let mut pin = pin_state().lock().expect("the epoch pin");
    raise(&mut pin, workspace, epoch, now_ms).unwrap_or(false)
}

/// Confirm the boot's pin from a signed control fact. Silent on a mismatch or replay.
pub(crate) fn confirm_pin(workspace: &str, epoch: u64, now_ms: u64) -> bool {
    let mut pin = pin_state().lock().expect("the epoch pin");
    confirm(&mut pin, workspace, epoch, now_ms).unwrap_or(false)
}

/// Admit one credential epoch against the boot's pin and, when it is a higher signed fact, raise
/// and confirm the pin to it in the same lock: the pin cannot move between the check and the raise.
///
/// This is the one admission the grant doors call. A caller that holds a copy of the pin (the
/// principal door) keeps its own outcome path instead.
pub(crate) fn admit_credential_epoch(
    grant_epoch: u64,
    enforce_confirm: bool,
    now_ms: u64,
) -> Result<(), EpochRefusal> {
    let mut pin = pin_state().lock().expect("the epoch pin");
    admit_epoch(grant_epoch, pin.as_ref(), enforce_confirm)?;
    let Some((workspace, pinned)) = pin
        .as_ref()
        .map(|pin| (pin.workspace().to_owned(), pin.grant_epoch()))
    else {
        return Ok(());
    };
    if grant_epoch > pinned {
        raise(&mut pin, &workspace, grant_epoch, now_ms)
            .expect("the fact names the pinned workspace");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::TempDir;

    /// A data directory that exists, the way the app's own does before the identity is loaded.
    fn data_dir(label: &str) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        (dir, data)
    }

    /// A configuration for the node tests: only `data` and `port` mean anything to the view.
    fn config(dir: &TempDir, data: std::path::PathBuf, port: u16) -> Config {
        Config {
            install: dir.join("install"),
            data,
            port,
            token_file: dir.join("token"),
            files_root: dir.join("workspace"),
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        }
    }

    /// One node id as the tests spell it: 64 lowercase hex characters.
    fn node_id() -> NodeId {
        NodeId::parse(&"0123456789abcdef".repeat(4)).expect("64 lowercase hex is a node id")
    }

    /// Whether `text` contains a run of exactly 64 hex digits - the shape of a node id.
    fn contains_64_hex_run(text: &str) -> bool {
        text.split(|ch: char| !ch.is_ascii_hexdigit())
            .any(|run| run.len() == 64)
    }

    #[test]
    fn the_node_id_is_the_identity_files_public_key() {
        let (dir, data) = data_dir("node-id-from-identity");
        let config = config(&dir, data, 7_737);
        let identity =
            crate::identity::load_or_mint(&config.data).expect("the fixture identity is minted");

        let node = Node::from_config(&config).expect("the node view is derived");

        assert_eq!(node.id().as_str(), identity.public_hex());
        assert_eq!(node.panel().local_origin(), "http://127.0.0.1:7737");
    }

    #[test]
    fn the_node_id_is_exactly_sixty_four_lowercase_hex() {
        let valid = "0123456789abcdef".repeat(4);
        assert_eq!(
            NodeId::parse(&valid)
                .expect("64 lowercase hex is a node id")
                .as_str(),
            valid
        );

        // One refusal per bad shape.
        let uppercase = "0123456789ABCDEF".repeat(4);
        let short = "0".repeat(63);
        let long = "0".repeat(65);
        let non_hex = format!("{}g", "0".repeat(63));
        for bad in [&uppercase, &short, &long, &non_hex] {
            assert!(NodeId::parse(bad).is_err(), "{bad} is not a node id");
        }

        assert_eq!(
            NodeId::parse(&uppercase).expect_err("uppercase is refused"),
            NodeIdError::NotLowercaseHex { index: 10, ch: 'A' }
        );
        assert_eq!(
            NodeId::parse(&short).expect_err("short is refused"),
            NodeIdError::Length { len: 63 }
        );
        assert_eq!(
            NodeId::parse(&long).expect_err("long is refused"),
            NodeIdError::Length { len: 65 }
        );
        assert_eq!(
            NodeId::parse(&non_hex).expect_err("non-hex is refused"),
            NodeIdError::NotLowercaseHex { index: 63, ch: 'g' }
        );
    }

    #[test]
    fn the_registration_is_the_capability_registry_in_order() {
        let registration = registration();
        assert!(registration.understood());

        let names: Vec<&str> = registration.names.iter().map(ServiceName::as_str).collect();
        let expected: Vec<&str> = summrise_core::registry::CAPABILITIES
            .iter()
            .map(|capability| capability.name)
            .collect();
        assert_eq!(names, expected);

        for capability in summrise_core::registry::CAPABILITIES {
            ServiceName::parse(capability.name)
                .unwrap_or_else(|error| panic!("capability {}: {error}", capability.name));
        }
    }

    #[test]
    fn the_registration_carries_nothing_but_its_version_and_names() {
        let value = serde_json::to_value(registration()).expect("a registration is JSON");
        let object = value.as_object().expect("a registration is an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["names", "v"]);

        let text = value.to_string();
        for forbidden in ["://", "workspace", "panel"] {
            assert!(
                !text.contains(forbidden),
                "the registration must not carry {forbidden:?}: {text}"
            );
        }
        assert!(
            !contains_64_hex_run(&text),
            "the registration must not carry a node id: {text}"
        );
    }

    #[test]
    fn the_panel_address_is_the_panel_scheme_over_the_node_id() {
        let id = node_id();
        let panel = NodePanel { port: 7_737 };

        assert_eq!(panel.uri(&id), format!("panel://{id}"));
        assert_eq!(panel.local_origin(), "http://127.0.0.1:7737");

        // The A3 ADR fact: a node id is a valid service name, so `mcp://<node id>` is expressible.
        ServiceName::parse(id.as_str()).expect("a node id is a service name");

        // The address is derived, never registered.
        let registration = registration();
        assert!(
            registration
                .names
                .iter()
                .all(|name| name.as_str() != panel.uri(&id)),
            "the panel address must not be a registered service"
        );
        assert!(
            registration
                .names
                .iter()
                .all(|name| !name.as_str().starts_with("panel")),
            "no registered service may claim the panel scheme"
        );
    }

    #[test]
    fn building_a_node_never_mints_an_identity() {
        let (dir, data) = data_dir("node-no-identity");
        let config = config(&dir, data, 7_737);
        let identity_path = config.data.join(crate::identity::IDENTITY_FILE);

        let error = Node::from_config(&config).expect_err("a node with no identity is refused");

        match error {
            NodeError::NoIdentity { path } => assert_eq!(path, identity_path),
            other => panic!("expected NoIdentity, got {other:?}"),
        }
        assert!(
            !identity_path.exists(),
            "deriving the view must not mint an identity"
        );
    }

    #[test]
    fn a_pin_refuses_a_foreign_workspace_without_disclosing_either_id() {
        let workspace = "ab".repeat(16);
        let pin = WorkspacePin::from_credential(&workspace, 3);
        assert_eq!(pin.workspace(), workspace);
        assert_eq!(pin.grant_epoch(), 3);

        let error = pin
            .admits(&"cd".repeat(16), 3)
            .expect_err("a second workspace cannot raise this pin");
        assert_eq!(error, PinMismatch::Workspace);
        let message = error.to_string();
        assert!(
            !message.contains(&workspace) && !message.contains("cd".repeat(16).as_str()),
            "a refusal names no workspace: {message}"
        );
        assert!(
            pin.admits(&workspace, 2).is_err(),
            "a lower epoch cannot lower the pin"
        );
        assert!(
            pin.admits(&workspace, 4).is_ok(),
            "a signed fact may raise the epoch"
        );
    }

    #[test]
    fn a_signed_control_state_raises_the_credential_pin() {
        let mut pin = None;
        assert_eq!(raise(&mut pin, &"ab".repeat(16), 3, 1_000), Ok(true));
        let pin = pin.expect("pinned");
        assert_eq!(pin.grant_epoch(), 3);
        assert_eq!(pin.confirmed_at_ms(), Some(1_000));
    }

    #[test]
    fn a_replayed_lower_epoch_never_lowers_the_pin() {
        let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        assert_eq!(raise(&mut pin, &"ab".repeat(16), 2, 1_000), Ok(false));
        assert_eq!(raise(&mut pin, &"ab".repeat(16), 3, 1_000), Ok(false));
        assert_eq!(pin.as_ref().expect("pin kept").grant_epoch(), 3);
        assert_eq!(raise(&mut pin, &"ab".repeat(16), 4, 1_000), Ok(true));
        assert_eq!(pin.as_ref().expect("pin raised").grant_epoch(), 4);
    }

    #[test]
    fn a_different_workspace_is_refused_when_pinned() {
        let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        assert_eq!(
            raise(&mut pin, &"cd".repeat(16), 9, 1_000),
            Err(PinMismatch::Workspace)
        );
        assert_eq!(pin.as_ref().expect("pin unchanged").grant_epoch(), 3);
    }

    #[test]
    fn a_legacy_epoch_is_admitted_with_no_pin() {
        assert_eq!(admit_epoch(0, None, true), Ok(()));
        assert_eq!(admit_epoch(7, None, true), Ok(()));
    }

    #[test]
    fn a_grant_below_the_pin_is_stale_and_one_at_or_above_it_is_admitted() {
        let mut pin = Some(WorkspacePin::from_credential(&"ab".repeat(16), 3));
        confirm(&mut pin, &"ab".repeat(16), 3, 1_000).expect("the console confirms");
        let pin = pin.expect("pinned");
        assert_eq!(
            admit_epoch(0, Some(&pin), true),
            Ok(()),
            "legacy is dual-read"
        );
        assert_eq!(admit_epoch(2, Some(&pin), true), Err(EpochRefusal::Stale));
        assert_eq!(admit_epoch(3, Some(&pin), true), Ok(()));
        assert_eq!(
            admit_epoch(9, Some(&pin), true),
            Ok(()),
            "a signed fact may raise"
        );
    }

    // ---- C4-5: an enrollment pin is a floor, not a confirmation (RED first) ----

    #[test]
    fn a_pin_from_the_enrollment_credential_is_a_floor_not_a_confirmation() {
        let workspace = "ab".repeat(16);
        let pin = WorkspacePin::from_credential(&workspace, 3);
        assert_eq!(pin.grant_epoch(), 3);
        assert_eq!(pin.confirmed_at_ms(), None);
        assert!(!pin.is_confirmed(), "a floor is not a confirmation");
        assert_eq!(
            admit_epoch(3, Some(&pin), true),
            Err(EpochRefusal::Unconfirmed),
            "an equal epoch proves nothing until a signed fact confirms the pin"
        );
        assert_eq!(
            admit_epoch(4, Some(&pin), true),
            Ok(()),
            "a higher signed epoch is self-evidencing"
        );
    }

    #[test]
    fn a_higher_signed_epoch_raises_and_confirms() {
        let workspace = "ab".repeat(16);
        let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
        assert_eq!(raise(&mut pin, &workspace, 5, 1_000), Ok(true));
        let pin = pin.expect("pinned");
        assert_eq!(pin.grant_epoch(), 5);
        assert_eq!(pin.confirmed_at_ms(), Some(1_000));
        assert!(pin.is_confirmed());
        assert_eq!(admit_epoch(5, Some(&pin), true), Ok(()));
    }

    #[test]
    fn an_equal_epoch_credential_is_refused_before_confirmation() {
        let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
        assert_eq!(
            admit_epoch(3, Some(&pin), true),
            Err(EpochRefusal::Unconfirmed)
        );
        assert_eq!(
            admit_epoch(3, Some(&pin), false),
            Ok(()),
            "the flag off path is today's admission"
        );
    }

    #[test]
    fn a_legacy_epoch_zero_credential_is_admitted_unconfirmed() {
        let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
        assert!(!pin.is_confirmed());
        assert_eq!(admit_epoch(0, Some(&pin), true), Ok(()), "dual-read");
        assert_eq!(admit_epoch(0, None, true), Ok(()));
    }

    #[test]
    fn a_replayed_lower_epoch_never_lowers_the_pin_or_confirms() {
        let workspace = "ab".repeat(16);
        let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
        assert_eq!(raise(&mut pin, &workspace, 2, 1_000), Ok(false));
        assert_eq!(
            raise(&mut pin, &workspace, 3, 1_000),
            Ok(false),
            "an equal fact is a replay"
        );
        let pin = pin.expect("kept");
        assert_eq!(pin.grant_epoch(), 3);
        assert_eq!(pin.confirmed_at_ms(), None, "a replay confirms nothing");
    }

    #[test]
    fn a_control_fact_confirms_an_equal_epoch_pin() {
        let workspace = "ab".repeat(16);
        let mut pin = Some(WorkspacePin::from_credential(&workspace, 3));
        assert_eq!(confirm(&mut pin, &workspace, 3, 2_000), Ok(true));
        let pin = pin.expect("confirmed");
        assert_eq!(pin.grant_epoch(), 3, "an equal fact raises nothing");
        assert_eq!(pin.confirmed_at_ms(), Some(2_000));
        assert_eq!(admit_epoch(3, Some(&pin), true), Ok(()));
        // A replay of the same fact does not extend the confirmation.
        let mut replay = Some(pin);
        assert_eq!(confirm(&mut replay, &workspace, 3, 9_000), Ok(false));
        assert_eq!(
            replay.expect("kept").confirmed_at_ms(),
            Some(2_000),
            "the first confirmation stands"
        );
    }

    #[test]
    fn a_stale_control_fact_never_lowers_a_pin() {
        let workspace = "ab".repeat(16);
        let mut pin = Some(WorkspacePin::from_credential(&workspace, 5));
        assert_eq!(confirm(&mut pin, &workspace, 4, 2_000), Ok(false));
        let pin = pin.expect("kept");
        assert_eq!(pin.grant_epoch(), 5);
        assert_eq!(pin.confirmed_at_ms(), None, "a stale fact confirms nothing");
    }

    #[test]
    fn the_unconfirmed_refusal_is_typed_and_names_no_id_or_epoch() {
        let workspace = "ab".repeat(16);
        let refusal = EpochRefusal::Unconfirmed;
        assert_eq!(refusal.code(), "epoch_unconfirmed");
        assert_eq!(EpochRefusal::Stale.code(), "stale_epoch");
        let message = refusal.to_string();
        assert!(!message.contains(&workspace), "no workspace id: {message}");
        assert!(!message.contains('3'), "no epoch number: {message}");
    }

    #[test]
    fn an_offline_device_that_never_confirms_refuses_equal_epoch_and_the_rest_is_bounded_by_max_age(
    ) {
        use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};

        // A device that was offline during a bump holds the enrollment floor. It refuses an
        // equal-epoch credential (it cannot prove the pin is current) but admits a higher signed
        // one, so the availability cost is exactly the equal-epoch case.
        let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);
        assert_eq!(
            admit_epoch(3, Some(&pin), true),
            Err(EpochRefusal::Unconfirmed)
        );
        assert_eq!(admit_epoch(4, Some(&pin), true), Ok(()));

        // The residual for a device that never confirms: a credential minted before the bump can
        // still run until the one maximum credential age (plus the expiry skew) has passed. The
        // bound is measured here, not hidden: at the bound it is admitted, one millisecond past it
        // the door refuses it as credential_age.
        let residual = MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64;
        assert_eq!(crate::remote::admit_max_age_with(4, residual, true), Ok(()));
        assert_eq!(
            crate::remote::admit_max_age_with(4, residual + 1, true),
            Err(crate::remote::GrantRefusal::CredentialAge)
        );
    }
}
