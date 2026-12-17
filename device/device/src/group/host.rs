//! The group host: role admission by mesh peer id, op dispatch, the control-backed ops through
//! [`ControlAdapter`], the group's own membership/pairing/join/rename/leave/remove/presence ops,
//! and the hub audit rows the control handlers do not write.
//!
//! A mesh peer is authorized only by the mesh-authenticated peer id the caller passes to
//! [`GroupHost::handle_rpc`]; nothing in the frame names a caller, a role or a token. The hub's
//! own local page calls [`GroupHost::handle_local_admin`] in-process and is dispatched as the
//! host admin (the loopback operator proof), independent of the host's role row.
//!
//! **Admin gates are enforced here, before the control adapter.** The control handlers' role
//! classes are not the group's: `POST /enroll`, `POST /fleet/:id/name` and `DELETE /fleet/:id`
//! are member-class control rows and do not call `require_admin`, so the group host must never
//! let a member reach them for `enroll`, `rename` or `machines.remove`. `tokens.*`, `enroll`,
//! `pair`, `rename` and `machines.remove` all require the group `admin` role in
//! [`GroupHost::run_op`]; a member's attempt is answered `admin_required` and audited as one
//! `denied` row without calling the adapter.

use std::sync::Arc;

use axum::http::Method;
use serde_json::{json, Value};

use summrise_control::audit::Entry as AuditEntry;
use summrise_control::serve::state::ControlState;

use crate::entry::audit_log::sentence::line_sentence;
use crate::entry::audit_log::window::DAY_SCAN_LIMIT;
use crate::entry::audit_log::AuditLog;

use super::adapter::ControlAdapter;
use super::hook::{GroupMcpCall, GroupMcpHook};
use super::proto::{self, codes, GroupError, GroupOp};
use super::store::{
    is_peer_id, normalize_group_name, CodeError, GroupRole, GroupStore, JoinOutcome, RoleError,
    StoreError, MAX_GROUP_NAME_CHARS, ONLINE_WINDOW_MS,
};

/// The default audit window size of the `audit` op.
const AUDIT_DEFAULT_LIMIT: usize = 100;

/// The largest audit window the `audit` op honors.
const AUDIT_MAX_LIMIT: usize = 1000;

/// Why a [`GroupHost`] could not be built.
#[derive(Debug)]
pub enum GroupHostError {
    /// The group store could not be opened or migrated.
    Store(StoreError),
    /// `group.json` names a different hub than the control role.
    HubMismatch {
        /// The hub id the group store names.
        group: String,
        /// The hub id the control role names.
        control: String,
    },
}

impl From<StoreError> for GroupHostError {
    fn from(error: StoreError) -> Self {
        GroupHostError::Store(error)
    }
}

impl std::fmt::Display for GroupHostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GroupHostError::Store(error) => write!(formatter, "{error}"),
            GroupHostError::HubMismatch { group, control } => write!(
                formatter,
                "the group store names hub {group}, but the control role is {control}"
            ),
        }
    }
}

impl std::error::Error for GroupHostError {}

/// One fleet row: the control fleet's facts merged with the group role and presence.
#[derive(Clone, Debug, serde::Serialize)]
pub struct FleetMachine {
    /// The device id (64 lowercase hex).
    pub id: String,
    /// The device's registered display name, when it gave one.
    pub name: Option<String>,
    /// The group role.
    pub role: GroupRole,
    /// Online now: the control fleet's live presence OR a `last_seen_ms` within the window.
    pub online: bool,
    /// The last time this device was seen, Unix milliseconds (control row or group presence).
    pub last_seen_ms: u64,
    /// The device's last announced version, when known.
    pub version: Option<String>,
    /// When the device registered with the control workspace; `0` for a stale role-only row.
    pub registered_at_ms: u64,
}

/// The merged fleet view.
struct FleetView {
    machines: Vec<FleetMachine>,
    online: usize,
    total: usize,
}

/// The group host. Cheap to share behind an `Arc`; all state is interior-mutable and the store
/// serializes writes.
pub struct GroupHost {
    store: Arc<GroupStore>,
    adapter: ControlAdapter,
    audit: Option<Arc<AuditLog>>,
    mcp: Option<Arc<dyn GroupMcpHook>>,
}

impl std::fmt::Debug for GroupHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GroupHost")
            .field("store", &self.store)
            .field("audit_index", &self.audit.is_some())
            .field("mcp_hook", &self.mcp.is_some())
            .finish()
    }
}

impl GroupHost {
    /// Build the host over an opened group store and the hub's control state.
    ///
    /// Fails [`GroupHostError::HubMismatch`] when the store's `hub_peer_id` is not the control
    /// role's `hub_node_id()`.
    pub fn new(store: GroupStore, control: ControlState) -> Result<GroupHost, GroupHostError> {
        let control_hub = control.role().hub_node_id().to_owned();
        let group_hub = store.hub_peer_id();
        if group_hub != control_hub {
            return Err(GroupHostError::HubMismatch {
                group: group_hub,
                control: control_hub,
            });
        }
        Ok(GroupHost {
            store: Arc::new(store),
            adapter: ControlAdapter::new(control),
            audit: None,
            mcp: None,
        })
    }

    /// The hub boot constructor: open/migrate `<control_dir>/group.json` from the control
    /// role's current devices, then wrap it with the control state and optional audit index and
    /// MCP hook. Returns the host and whether this call created the group file (migrated/fresh).
    pub fn open(
        control: ControlState,
        audit_index: Option<Arc<AuditLog>>,
        mcp_hook: Option<Arc<dyn GroupMcpHook>>,
    ) -> Result<(GroupHost, bool), GroupHostError> {
        let now = control.now_ms();
        let (store, migrated) = GroupStore::open_for_control(&control, now)?;
        let mut host = GroupHost::new(store, control)?;
        if let Some(audit) = audit_index {
            host = host.with_audit_index(audit);
        }
        if let Some(hook) = mcp_hook {
            host = host.with_mcp_hook(hook);
        }
        Ok((host, migrated))
    }

    /// Attach the hub audit index (`<data>/audit.db`) the `audit` op reads.
    pub fn with_audit_index(mut self, audit: Arc<AuditLog>) -> Self {
        self.audit = Some(audit);
        self
    }

    /// Attach the group-MCP hook the `mcp` op calls.
    pub fn with_mcp_hook(mut self, hook: Arc<dyn GroupMcpHook>) -> Self {
        self.mcp = Some(hook);
        self
    }

    /// The group store.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn store(&self) -> &GroupStore {
        &self.store
    }

    /// A shared handle to the group store (the MCP hook reads membership through it).
    pub fn store_handle(&self) -> Arc<GroupStore> {
        Arc::clone(&self.store)
    }

    /// Attach the group-MCP hook after construction (the production boot builds the hook over
    /// the shared store and the router's server/directory handles; tests use [`with_mcp_hook`]).
    pub fn set_mcp_hook(&mut self, hook: Arc<dyn GroupMcpHook>) {
        self.mcp = Some(hook);
    }

    /// The control state the adapter dispatches against.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn control_state(&self) -> &ControlState {
        self.adapter.state()
    }

    /// The host's mesh peer id (the group address).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn hub_peer_id(&self) -> String {
        self.store.hub_peer_id()
    }

    /// The group's current display name.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn group_name(&self) -> String {
        self.store.name()
    }

    /// Handle one inbound group RPC payload from a mesh-authenticated peer.
    ///
    /// Returns `None` when `payload` carries no top-level `"group"` member (the payload is not a
    /// group frame; the caller routes it as before). Every group frame — including a malformed
    /// one — returns `Some(envelope)`. `peer_id` must be the mesh-authenticated peer id from
    /// the channel handshake, never a value from the frame.
    pub async fn handle_rpc(&self, peer_id: &str, payload: &Value) -> Option<Value> {
        if !proto::is_group_frame(payload) {
            return None;
        }
        Some(self.dispatch_frame(peer_id, payload, false).await)
    }

    /// Handle one group RPC payload from the host's own local page (in-process, loopback-gated).
    ///
    /// The same envelope as [`GroupHost::handle_rpc`]; dispatched as the host admin (the local
    /// operator proof), independent of the host's role row in the store.
    pub async fn handle_local_admin(&self, payload: &Value) -> Value {
        let hub = self.store.hub_peer_id();
        self.dispatch_frame(&hub, payload, true).await
    }

    /// Convenience for the local page: build `{"group":{"op","params","id":0}}` and dispatch it
    /// as the local host admin.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn handle_local_admin_op(&self, op: &str, params: Value) -> Value {
        self.handle_local_admin(&proto::request(op, params, 0))
            .await
    }

    async fn dispatch_frame(&self, peer_id: &str, payload: &Value, local: bool) -> Value {
        let raw = match proto::parse_request(payload) {
            Ok(raw) => raw,
            Err(error) => {
                return proto::failure(&error.op, error.id, codes::INVALID_REQUEST, &error.message)
            }
        };
        let Some(op) = GroupOp::parse(&raw.op) else {
            return proto::failure(
                &raw.op,
                raw.id,
                codes::UNKNOWN_OP,
                format!("unknown group op `{}`", raw.op),
            );
        };
        let now = self.adapter.state().now_ms();
        match self.run_op(peer_id, op, &raw.params, local, now).await {
            Ok(result) => proto::success(op.as_str(), raw.id, result),
            Err(error) => proto::failure(op.as_str(), raw.id, &error.code, &error.message),
        }
    }

    async fn run_op(
        &self,
        peer_id: &str,
        op: GroupOp,
        params: &Value,
        local: bool,
        now: u64,
    ) -> Result<Value, GroupError> {
        let role = if local {
            Some(GroupRole::Admin)
        } else {
            self.store.role_of(peer_id)
        };
        let mcp_trace = (op == GroupOp::Mcp).then(crate::entry::mcp::forward::mint_trace);
        let registered = local || role.is_some() || self.adapter.has_device(peer_id);
        if !registered {
            if let Some(trace) = mcp_trace.as_deref() {
                self.audit_mcp_denied(peer_id, None, codes::NOT_ENROLLED, trace, now)
                    .await;
            } else {
                self.audit_denied(peer_id, None, None, codes::NOT_ENROLLED, now)
                    .await;
            }
            return Err(GroupError::new(
                codes::NOT_ENROLLED,
                "this device is not enrolled in the group host's workspace",
            ));
        }
        // Every authenticated group RPC refreshes presence. A failed presence write is reported
        // for `heartbeat` (whose whole job is presence) and logged but not fatal for other ops.
        if let Err(error) = self.store.touch_presence(peer_id, now) {
            if op == GroupOp::Heartbeat {
                return Err(GroupError::new(
                    codes::STORAGE_ERROR,
                    format!("the group presence could not be recorded: {error}"),
                ));
            }
            eprintln!("summrise-device: group presence update failed: {error}");
        }
        if op.requires_membership() && role.is_none() {
            if let Some(trace) = mcp_trace.as_deref() {
                self.audit_mcp_denied(peer_id, None, codes::NOT_A_MEMBER, trace, now)
                    .await;
            } else {
                self.audit_denied(peer_id, None, None, codes::NOT_A_MEMBER, now)
                    .await;
            }
            return Err(GroupError::new(
                codes::NOT_A_MEMBER,
                "this device is registered but is not a member of the group",
            ));
        }
        if op.requires_admin() && role != Some(GroupRole::Admin) {
            if let Some(trace) = mcp_trace.as_deref() {
                self.audit_mcp_denied(peer_id, None, codes::ADMIN_REQUIRED, trace, now)
                    .await;
            } else {
                self.audit_denied(peer_id, role, None, codes::ADMIN_REQUIRED, now)
                    .await;
            }
            return Err(GroupError::new(
                codes::ADMIN_REQUIRED,
                format!("admin role is required for `{}`", op.as_str()),
            ));
        }
        match op {
            GroupOp::Status => self.op_status(role, now).await,
            GroupOp::Fleet => {
                let role = role.unwrap_or(GroupRole::Member);
                let view = self.fleet_view(role, now).await?;
                Ok(json!({
                    "machines": view.machines,
                    "online": view.online,
                    "total": view.total,
                }))
            }
            GroupOp::Audit => {
                let role = role.unwrap_or(GroupRole::Member);
                self.op_audit(params, role, now).await
            }
            GroupOp::Mcp => {
                let role = role.unwrap_or(GroupRole::Member);
                self.op_mcp(peer_id, role, local, params, now).await
            }
            GroupOp::TokensList => {
                let body = self
                    .adapter
                    .call(Method::GET, "/tokens", GroupRole::Admin, None)
                    .await?;
                match body {
                    Value::Array(tokens) => Ok(json!({ "tokens": tokens })),
                    _ => Err(GroupError::new(
                        codes::CONTROL_UNAVAILABLE,
                        "the control token list was not an array",
                    )),
                }
            }
            GroupOp::TokensCreate => {
                let body = self
                    .adapter
                    .call(
                        Method::POST,
                        "/tokens",
                        GroupRole::Admin,
                        Some(params.clone()),
                    )
                    .await?;
                if body.is_object() {
                    Ok(body)
                } else {
                    Err(GroupError::new(
                        codes::CONTROL_UNAVAILABLE,
                        "the control token answer was not an object",
                    ))
                }
            }
            GroupOp::TokensRevoke => self.op_tokens_revoke(params).await,
            GroupOp::Enroll => self.op_enroll(now).await,
            GroupOp::Pair => self.op_pair(now).await,
            GroupOp::PairRedeem => self.op_pair_redeem(peer_id, role, params, now).await,
            GroupOp::Join => self.op_join(peer_id, role, params, now).await,
            GroupOp::Rename => self.op_rename(params, now).await,
            GroupOp::MachinesRemove => self.op_machines_remove(peer_id, params, now).await,
            GroupOp::Leave => self.op_leave(peer_id, role, now).await,
            GroupOp::Epoch => Ok(self.op_epoch(now)),
            GroupOp::Heartbeat => {
                let last_seen = self.store.last_seen(peer_id).unwrap_or(now);
                Ok(json!({ "ok": true, "last_seen_ms": last_seen, "online": true }))
            }
        }
    }

    /// `status`: group facts + merged fleet for a member/admin; `{joined:false, registered:true}`
    /// for a registered non-member (the caller's role is `None`).
    async fn op_status(&self, role: Option<GroupRole>, now: u64) -> Result<Value, GroupError> {
        let Some(member_role) = role else {
            return Ok(json!({ "joined": false, "registered": true }));
        };
        let view = self.fleet_view(member_role, now).await?;
        let control = self.adapter.state();
        let workspace_id = control.workspace_id().as_hex();
        let hub = self.store.hub_peer_id();
        let name = self.store.name();
        let role_str = member_role.as_str();
        let grant_epoch = control.role().grant_epoch();
        let version = self.store.snapshot().v;
        let members = view.machines.clone();
        Ok(json!({
            "joined": true,
            "group": {
                "id": workspace_id,
                "name": name,
                "host": hub,
                "role": role_str,
                "members": members,
                // The host knows no listener address for a member's own machine; the local
                // group client fills the page's MCP endpoint labels from its own facts.
                "mcp": { "local": Value::Null, "group": Value::Null },
            },
            "role": role_str,
            "hub_peer_id": hub,
            "host_peer_id": hub,
            "workspace_id": workspace_id,
            "grant_epoch": grant_epoch,
            "online": view.online,
            "total": view.total,
            "version": version,
            "machines": view.machines,
        }))
    }

    /// Merge the real control fleet (`GET /fleet`) with the group roles and presence.
    async fn fleet_view(&self, actor: GroupRole, now: u64) -> Result<FleetView, GroupError> {
        let body = self
            .adapter
            .call(Method::GET, "/fleet", actor, None)
            .await?;
        let rows = match body {
            Value::Array(rows) => rows,
            _ => {
                return Err(GroupError::new(
                    codes::CONTROL_UNAVAILABLE,
                    "the control fleet answer was not a list",
                ))
            }
        };
        let snapshot = self.store.snapshot();
        let mut machines: Vec<FleetMachine> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            // A registered non-member is not a group machine yet.
            let Some(role) = snapshot.roles.get(id).copied() else {
                continue;
            };
            let control_online = row.get("online").and_then(Value::as_bool).unwrap_or(false);
            let control_last_seen = row.get("last_seen_ms").and_then(Value::as_u64).unwrap_or(0);
            let presence_last_seen = snapshot
                .presence
                .get(id)
                .map(|presence| presence.last_seen_ms)
                .unwrap_or(0);
            let last_seen_ms = control_last_seen.max(presence_last_seen);
            machines.push(FleetMachine {
                id: id.to_owned(),
                name: row.get("name").and_then(Value::as_str).map(str::to_owned),
                role,
                online: control_online || is_online(last_seen_ms, now),
                last_seen_ms,
                version: row
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                registered_at_ms: row
                    .get("registered_at_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            });
            seen.push(id.to_owned());
        }
        // A group role whose control row is gone (stale role after a failed/interrupted
        // removal) is still listed so an admin can see and remove it.
        for (id, role) in &snapshot.roles {
            if seen.iter().any(|seen_id| seen_id == id) {
                continue;
            }
            let last_seen_ms = snapshot
                .presence
                .get(id)
                .map(|presence| presence.last_seen_ms)
                .unwrap_or(0);
            machines.push(FleetMachine {
                id: id.clone(),
                name: None,
                role: *role,
                online: is_online(last_seen_ms, now),
                last_seen_ms,
                version: None,
                registered_at_ms: 0,
            });
        }
        let online = machines.iter().filter(|machine| machine.online).count();
        let total = machines.len();
        Ok(FleetView {
            machines,
            online,
            total,
        })
    }

    async fn op_audit(
        &self,
        params: &Value,
        _role: GroupRole,
        now: u64,
    ) -> Result<Value, GroupError> {
        let Some(audit) = self.audit.as_ref() else {
            return Err(GroupError::new(
                codes::AUDIT_UNAVAILABLE,
                "the host has no group audit index attached",
            ));
        };
        let limit = match params.get("limit") {
            None | Some(Value::Null) => AUDIT_DEFAULT_LIMIT,
            Some(value) => match value.as_u64() {
                Some(limit) if (1..=AUDIT_MAX_LIMIT as u64).contains(&limit) => limit as usize,
                _ => {
                    return Err(GroupError::new(
                        codes::INVALID_REQUEST,
                        format!("`limit` must be an integer from 1 to {AUDIT_MAX_LIMIT}"),
                    ))
                }
            },
        };
        let device = match params.get("device") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            _ => {
                return Err(GroupError::new(
                    codes::INVALID_REQUEST,
                    "`device` must be a non-empty device id",
                ))
            }
        };
        // `from_ms`/`to_ms` are only consulted for a range window; when `window` is absent they
        // select the range too, so a caller can pass either shape.
        let window_present = params.get("window").is_some_and(|value| !value.is_null());
        let range_present = params.get("from_ms").is_some_and(|value| !value.is_null());
        let window = match params.get("window") {
            Some(Value::String(text)) if text == "newest" => AuditWindow::Newest,
            Some(Value::String(text)) if text == "day" => AuditWindow::Day,
            Some(Value::String(text)) if text == "range" => {
                let (from_ms, to_ms) = range_pair(params)?;
                AuditWindow::Range { from_ms, to_ms }
            }
            Some(Value::Object(object)) => {
                let from_ms = object
                    .get("from_ms")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        GroupError::new(
                            codes::INVALID_REQUEST,
                            "`window.from_ms` must be an unsigned integer",
                        )
                    })?;
                let to_ms = object.get("to_ms").and_then(Value::as_u64).ok_or_else(|| {
                    GroupError::new(
                        codes::INVALID_REQUEST,
                        "`window.to_ms` must be an unsigned integer",
                    )
                })?;
                if from_ms >= to_ms {
                    return Err(GroupError::new(
                        codes::INVALID_REQUEST,
                        "`window.from_ms` must be less than `window.to_ms`",
                    ));
                }
                AuditWindow::Range { from_ms, to_ms }
            }
            None | Some(Value::Null) => {
                if range_present {
                    let (from_ms, to_ms) = range_pair(params)?;
                    AuditWindow::Range { from_ms, to_ms }
                } else {
                    AuditWindow::Newest
                }
            }
            Some(_) => {
                return Err(GroupError::new(
                    codes::INVALID_REQUEST,
                    "`window` must be \"newest\", \"day\", \"range\" or {from_ms, to_ms}",
                ))
            }
        };
        if window_present && range_present && !matches!(window, AuditWindow::Range { .. }) {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "`window` and `from_ms`/`to_ms` name two different reads",
            ));
        }
        match window {
            AuditWindow::Newest => {
                let mut lines = match &device {
                    Some(device) => audit.newest_for(device, limit + 1),
                    None => audit.newest(limit + 1),
                };
                let at_limit = lines.len() > limit;
                lines.truncate(limit);
                Ok(json!({
                    "window": "newest",
                    "lines": with_sentences(lines),
                    "at_limit": at_limit,
                    "limit": limit,
                }))
            }
            AuditWindow::Range { from_ms, to_ms } => {
                let read = audit.range(from_ms, to_ms);
                let mut lines: Vec<Value> = read
                    .lines
                    .into_iter()
                    .filter(|line| match &device {
                        Some(device) => {
                            line.get("device_id").and_then(Value::as_str) == Some(device.as_str())
                        }
                        None => true,
                    })
                    .collect();
                let at_limit = lines.len() > limit;
                lines.truncate(limit);
                Ok(json!({
                    "window": "range",
                    "from_ms": from_ms,
                    "to_ms": to_ms,
                    "lines": with_sentences(lines),
                    "limit": limit,
                    "lines_read": read.lines_read,
                    "since_ms": read.since_ms,
                    "bounded": read.bounded,
                    "scan_limit": read.bounded.then_some(DAY_SCAN_LIMIT),
                    "at_limit": at_limit,
                }))
            }
            AuditWindow::Day => {
                let read = audit.day(now);
                let buckets = match &device {
                    Some(device) => read.devices.get(device).copied().unwrap_or_default(),
                    None => read.all,
                };
                let lines = match &device {
                    Some(device) => audit.newest_for(device, limit),
                    None => audit.newest(limit),
                };
                Ok(json!({
                    "window": "day",
                    "day": {
                        "client_calls": buckets.client_calls,
                        "failed": buckets.failed,
                        "console": buckets.console,
                        "console_failed": buckets.console_failed,
                        "poll": buckets.poll,
                        "poll_failed": buckets.poll_failed,
                        "unattributed": buckets.unattributed,
                        "unattributed_failed": buckets.unattributed_failed,
                        "day_start_ms": read.day_start_ms,
                        "since_ms": read.since_ms,
                        "bounded": read.bounded,
                        "scan_limit": read.bounded.then_some(DAY_SCAN_LIMIT),
                        "lines_read": read.lines_read,
                    },
                    "lines": with_sentences(lines),
                    "limit": limit,
                }))
            }
        }
    }

    async fn op_mcp(
        &self,
        peer_id: &str,
        role: GroupRole,
        local: bool,
        params: &Value,
        now: u64,
    ) -> Result<Value, GroupError> {
        let Some(hook) = self.mcp.as_ref() else {
            let trace = crate::entry::mcp::forward::mint_trace();
            self.audit_mcp_denied(peer_id, None, codes::MCP_UNAVAILABLE, &trace, now)
                .await;
            return Err(GroupError::new(
                codes::MCP_UNAVAILABLE,
                "group MCP is not wired on this host",
            ));
        };
        // `device` names the target for a page call; an AI-client `/mcp/all` forward leaves it
        // absent (the host aggregate resolves the target from the request's `device` argument and
        // the token scope). A present value must be one non-empty, bounded, control-free token.
        let device = match params.get("device") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => {
                let trimmed = value.trim();
                if trimmed.is_empty()
                    || trimmed.chars().count() > 128
                    || trimmed.chars().any(char::is_control)
                {
                    let trace = crate::entry::mcp::forward::mint_trace();
                    self.audit_mcp_denied(peer_id, None, codes::INVALID_REQUEST, &trace, now)
                        .await;
                    return Err(GroupError::new(
                        codes::INVALID_REQUEST,
                        "`device` must name one group machine",
                    ));
                }
                Some(trimmed.to_owned())
            }
            Some(_) => {
                let trace = crate::entry::mcp::forward::mint_trace();
                self.audit_mcp_denied(peer_id, None, codes::INVALID_REQUEST, &trace, now)
                    .await;
                return Err(GroupError::new(
                    codes::INVALID_REQUEST,
                    "`device` must be a string",
                ));
            }
        };
        let Some(request) = params.get("request").filter(|value| value.is_object()) else {
            return Err(self
                .invalid_mcp(
                    peer_id,
                    device.as_deref(),
                    "`request` must be a JSON-RPC request object",
                    now,
                )
                .await);
        };
        let page = match params.get("page") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(self
                    .invalid_mcp(peer_id, device.as_deref(), "`page` must be a boolean", now)
                    .await)
            }
        };
        let fleet_token = match params.get("fleet_token") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) => Some(token.clone()),
            Some(_) => {
                return Err(self
                    .invalid_mcp(
                        peer_id,
                        device.as_deref(),
                        "`fleet_token` must be a string",
                        now,
                    )
                    .await)
            }
        };
        if page {
            if fleet_token.is_some() {
                return Err(self
                    .invalid_mcp(
                        peer_id,
                        device.as_deref(),
                        "a page MCP call carries no fleet token",
                        now,
                    )
                    .await);
            }
            if device.is_none() {
                return Err(self
                    .invalid_mcp(peer_id, None, "a page MCP call requires `device`", now)
                    .await);
            }
        } else if fleet_token
            .as_deref()
            .is_none_or(|token| token.trim().is_empty())
        {
            return Err(self
                .invalid_mcp(
                    peer_id,
                    device.as_deref(),
                    "an AI-client MCP forward requires a fleet token",
                    now,
                )
                .await);
        }
        let call = GroupMcpCall {
            caller_peer_id: peer_id.to_owned(),
            caller_role: role,
            local,
            device,
            fleet_token,
            page,
            request: request.clone(),
        };
        hook.call(call).await
    }

    async fn op_tokens_revoke(&self, params: &Value) -> Result<Value, GroupError> {
        let Some(id) = params.get("id").and_then(Value::as_str) else {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "`id` must be a token id string",
            ));
        };
        // A token id is a path segment; refuse anything that could leave it. Unknown and
        // malformed ids answer the control route's own closed 404 code.
        if !is_safe_segment(id) {
            return Err(GroupError::new("no_such_token", "no such token"));
        }
        self.adapter
            .call(
                Method::DELETE,
                &format!("/tokens/{id}"),
                GroupRole::Admin,
                None,
            )
            .await?;
        Ok(json!({ "revoked": true, "id": id }))
    }

    async fn op_enroll(&self, now: u64) -> Result<Value, GroupError> {
        match self.store.issue_join_code(now) {
            Ok(issued) => {
                self.audit_group(
                    "group.enroll",
                    None,
                    Some("join-code-issued"),
                    Some(GroupRole::Admin),
                    now,
                )
                .await;
                Ok(json!({ "code": issued.code, "expires_at_ms": issued.expires_at_ms }))
            }
            Err(CodeError::TooMany) => Err(GroupError::new(
                codes::TOO_MANY_CODES,
                "too many outstanding join codes; wait for one to expire or be used",
            )),
            Err(CodeError::Storage(error)) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                format!("the join code could not be persisted: {error}"),
            )),
            Err(CodeError::Invalid) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                "the join code could not be issued",
            )),
        }
    }

    async fn op_pair(&self, now: u64) -> Result<Value, GroupError> {
        match self.store.issue_pair_code(now) {
            Ok(issued) => {
                self.audit_group(
                    "group.pair",
                    None,
                    Some("pair-code-issued"),
                    Some(GroupRole::Admin),
                    now,
                )
                .await;
                Ok(json!({ "code": issued.code, "expires_at_ms": issued.expires_at_ms }))
            }
            Err(CodeError::TooMany) => Err(GroupError::new(
                codes::TOO_MANY_CODES,
                "too many outstanding pairing codes; wait for one to expire or be used",
            )),
            Err(CodeError::Storage(error)) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                format!("the pairing code could not be persisted: {error}"),
            )),
            Err(CodeError::Invalid) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                "the pairing code could not be issued",
            )),
        }
    }

    async fn op_pair_redeem(
        &self,
        peer_id: &str,
        role: Option<GroupRole>,
        params: &Value,
        now: u64,
    ) -> Result<Value, GroupError> {
        let Some(code) = params.get("code").and_then(Value::as_str) else {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "a pairing code is required",
            ));
        };
        if code.trim().is_empty() {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "a pairing code is required",
            ));
        }
        match self.store.redeem_pair(code, peer_id, now) {
            Ok((GroupRole::Admin, changed)) => {
                if changed {
                    self.audit_group("group.role", Some(peer_id), Some("admin"), role, now)
                        .await;
                }
                Ok(json!({ "role": "admin" }))
            }
            Ok((other, _)) => Ok(json!({ "role": other.as_str() })),
            Err(CodeError::Invalid) => {
                self.audit_denied(peer_id, role, None, codes::INVALID_CODE, now)
                    .await;
                Err(GroupError::new(
                    codes::INVALID_CODE,
                    "the pairing code is invalid or has expired",
                ))
            }
            Err(CodeError::TooMany) => Err(GroupError::new(
                codes::TOO_MANY_CODES,
                "too many outstanding pairing codes",
            )),
            Err(CodeError::Storage(error)) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                format!("the pairing could not be persisted: {error}"),
            )),
        }
    }

    async fn op_join(
        &self,
        peer_id: &str,
        role: Option<GroupRole>,
        params: &Value,
        now: u64,
    ) -> Result<Value, GroupError> {
        let control = self.adapter.state();
        let workspace_id = control.workspace_id().as_hex();
        let hub = self.store.hub_peer_id();
        let grant_epoch = control.role().grant_epoch();
        let joined_result = |role: GroupRole, name: String| {
            json!({
                "joined": true,
                "role": role.as_str(),
                "group": {
                    "id": workspace_id,
                    "name": name,
                    "host": hub,
                    "role": role.as_str(),
                },
                "hub_peer_id": hub,
                "workspace_id": workspace_id,
                "grant_epoch": grant_epoch,
            })
        };
        if let Some(role) = role {
            // Idempotent: an existing member/admin stays as is; no code is required or spent.
            return Ok(joined_result(role, self.store.name()));
        }
        let Some(code) = params.get("code").and_then(Value::as_str) else {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "a join code is required to join the group",
            ));
        };
        if code.trim().is_empty() {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "a join code is required to join the group",
            ));
        }
        match self.store.redeem_join(code, peer_id, now) {
            Ok(JoinOutcome::Joined(role)) => {
                self.audit_group(
                    "group.join",
                    Some(peer_id),
                    Some(role.as_str()),
                    Some(role),
                    now,
                )
                .await;
                Ok(joined_result(role, self.store.name()))
            }
            Ok(JoinOutcome::AlreadyMember(role)) => Ok(joined_result(role, self.store.name())),
            Err(CodeError::Invalid) => {
                self.audit_denied(peer_id, None, None, codes::INVALID_CODE, now)
                    .await;
                Err(GroupError::new(
                    codes::INVALID_CODE,
                    "the join code is invalid or has expired",
                ))
            }
            Err(CodeError::TooMany) => Err(GroupError::new(
                codes::TOO_MANY_CODES,
                "too many outstanding join codes",
            )),
            Err(CodeError::Storage(error)) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                format!("the join could not be persisted: {error}"),
            )),
        }
    }

    async fn op_rename(&self, params: &Value, now: u64) -> Result<Value, GroupError> {
        let Some(raw) = params.get("name").and_then(Value::as_str) else {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "`name` must be a string",
            ));
        };
        let Some(name) = normalize_group_name(raw) else {
            return Err(GroupError::new(
                codes::INVALID_NAME,
                format!(
                    "the group name must be 1 to {MAX_GROUP_NAME_CHARS} characters with no control characters"
                ),
            ));
        };
        match self.store.rename(&name, now) {
            Ok(name) => {
                self.audit_group(
                    "group.rename",
                    None,
                    Some(name.as_str()),
                    Some(GroupRole::Admin),
                    now,
                )
                .await;
                Ok(json!({ "name": name }))
            }
            Err(StoreError::InvalidName) => Err(GroupError::new(
                codes::INVALID_NAME,
                format!(
                    "the group name must be 1 to {MAX_GROUP_NAME_CHARS} characters with no control characters"
                ),
            )),
            Err(error) => Err(GroupError::new(
                codes::STORAGE_ERROR,
                format!("the group name could not be persisted: {error}"),
            )),
        }
    }

    async fn op_leave(
        &self,
        peer_id: &str,
        role: Option<GroupRole>,
        now: u64,
    ) -> Result<Value, GroupError> {
        let caller_role = role.unwrap_or(GroupRole::Member);
        let hub = self.store.hub_peer_id();
        if peer_id == hub {
            self.audit_denied(peer_id, role, Some(peer_id), codes::HOST_PROTECTED, now)
                .await;
            return Err(GroupError::new(
                codes::HOST_PROTECTED,
                "the host machine cannot leave its own group",
            ));
        }
        // Last-admin guard first, before anything is removed from the control workspace.
        match self.store.precheck_leave(peer_id) {
            Ok(_) => {}
            Err(RoleError::LastAdmin) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::LAST_ADMIN, now)
                    .await;
                return Err(GroupError::new(
                    codes::LAST_ADMIN,
                    "the last admin cannot leave; appoint another admin first",
                ));
            }
            Err(RoleError::HostProtected) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::HOST_PROTECTED, now)
                    .await;
                return Err(GroupError::new(
                    codes::HOST_PROTECTED,
                    "the host machine cannot leave its own group",
                ));
            }
            Err(RoleError::NotMember) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::NOT_A_MEMBER, now)
                    .await;
                return Err(GroupError::new(
                    codes::NOT_A_MEMBER,
                    "this device is not a member of the group",
                ));
            }
            Err(RoleError::Storage(error)) => {
                return Err(GroupError::new(
                    codes::STORAGE_ERROR,
                    format!("the group store could not be read: {error}"),
                ))
            }
        }
        // Full removal: the control role forgets the device, revokes its tokens, bumps the
        // workspace epoch and appends the signed peer revocation. A role-only stale row (the
        // control device is already gone) still leaves cleanly.
        let control_removed = match self.control_remove_device(peer_id, caller_role).await {
            Ok(removed) => removed,
            Err(error) if error.is(codes::HOST_PROTECTED) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::HOST_PROTECTED, now)
                    .await;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let removed_role = match self.store.remove_role_for_leave(peer_id, now) {
            Ok(role) => role,
            Err(RoleError::LastAdmin) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::LAST_ADMIN, now)
                    .await;
                return Err(GroupError::new(
                    codes::LAST_ADMIN,
                    "the last admin cannot leave; appoint another admin first",
                ));
            }
            Err(RoleError::HostProtected) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::HOST_PROTECTED, now)
                    .await;
                return Err(GroupError::new(
                    codes::HOST_PROTECTED,
                    "the host machine cannot leave its own group",
                ));
            }
            Err(RoleError::NotMember) => {
                self.audit_denied(peer_id, role, Some(peer_id), codes::NOT_A_MEMBER, now)
                    .await;
                return Err(GroupError::new(
                    codes::NOT_A_MEMBER,
                    "this device is not a member of the group",
                ));
            }
            Err(RoleError::Storage(error)) => {
                return Err(GroupError::new(
                    codes::STORAGE_ERROR,
                    format!("the leave could not be persisted: {error}"),
                ))
            }
        };
        self.audit_group(
            "group.leave",
            Some(peer_id),
            Some(removed_role.as_str()),
            Some(removed_role),
            now,
        )
        .await;
        let grant_epoch = self.adapter.state().role().grant_epoch();
        Ok(json!({
            "left": true,
            "role": removed_role.as_str(),
            "control_removed": control_removed,
            "grant_epoch": grant_epoch,
        }))
    }

    async fn op_machines_remove(
        &self,
        peer_id: &str,
        params: &Value,
        now: u64,
    ) -> Result<Value, GroupError> {
        let Some(target) = params.get("device").and_then(Value::as_str) else {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "`device` must be a device id string",
            ));
        };
        if !is_peer_id(target) {
            return Err(GroupError::new(
                codes::NO_SUCH_MACHINE,
                "no such machine in the group",
            ));
        }
        let hub = self.store.hub_peer_id();
        if target == hub {
            self.audit_denied(
                peer_id,
                Some(GroupRole::Admin),
                Some(target),
                codes::HOST_PROTECTED,
                now,
            )
            .await;
            return Err(GroupError::new(
                codes::HOST_PROTECTED,
                "the host machine cannot be removed from its own group",
            ));
        }
        // Last-admin guard first, before anything is removed from the control workspace.
        match self.store.precheck_remove(target) {
            Ok(role) => {
                if role.is_none() && !self.adapter.has_device(target) {
                    return Err(GroupError::new(
                        codes::NO_SUCH_MACHINE,
                        "no such machine in the group",
                    ));
                }
            }
            Err(RoleError::LastAdmin) => {
                self.audit_denied(
                    peer_id,
                    Some(GroupRole::Admin),
                    Some(target),
                    codes::LAST_ADMIN,
                    now,
                )
                .await;
                return Err(GroupError::new(
                    codes::LAST_ADMIN,
                    "the last admin cannot be removed; appoint another admin first",
                ));
            }
            Err(RoleError::HostProtected) => {
                self.audit_denied(
                    peer_id,
                    Some(GroupRole::Admin),
                    Some(target),
                    codes::HOST_PROTECTED,
                    now,
                )
                .await;
                return Err(GroupError::new(
                    codes::HOST_PROTECTED,
                    "the host machine cannot be removed from its own group",
                ));
            }
            Err(RoleError::NotMember) => {
                return Err(GroupError::new(
                    codes::NO_SUCH_MACHINE,
                    "no such machine in the group",
                ))
            }
            Err(RoleError::Storage(error)) => {
                return Err(GroupError::new(
                    codes::STORAGE_ERROR,
                    format!("the group store could not be read: {error}"),
                ))
            }
        }
        // Full removal: control forgets the device, revokes its tokens, bumps the epoch and
        // revokes its peer; then the group role and presence row are removed.
        let control_removed = match self.control_remove_device(target, GroupRole::Admin).await {
            Ok(removed) => removed,
            Err(error) if error.is(codes::HOST_PROTECTED) => {
                self.audit_denied(
                    peer_id,
                    Some(GroupRole::Admin),
                    Some(target),
                    codes::HOST_PROTECTED,
                    now,
                )
                .await;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let removed_role = match self.store.remove_role_for_admin(target, now) {
            Ok(role) => role,
            Err(RoleError::LastAdmin) => {
                self.audit_denied(
                    peer_id,
                    Some(GroupRole::Admin),
                    Some(target),
                    codes::LAST_ADMIN,
                    now,
                )
                .await;
                return Err(GroupError::new(
                    codes::LAST_ADMIN,
                    "the last admin cannot be removed; appoint another admin first",
                ));
            }
            Err(RoleError::HostProtected) => {
                self.audit_denied(
                    peer_id,
                    Some(GroupRole::Admin),
                    Some(target),
                    codes::HOST_PROTECTED,
                    now,
                )
                .await;
                return Err(GroupError::new(
                    codes::HOST_PROTECTED,
                    "the host machine cannot be removed from its own group",
                ));
            }
            Err(RoleError::NotMember) => None,
            Err(RoleError::Storage(error)) => {
                return Err(GroupError::new(
                    codes::STORAGE_ERROR,
                    format!("the removed role could not be persisted: {error}"),
                ))
            }
        };
        let detail = match (control_removed, removed_role) {
            (true, Some(_)) => "removed",
            (true, None) => "device_only",
            (false, Some(_)) => "role_only",
            (false, None) => "none",
        };
        self.audit_group(
            "group.machine.remove",
            Some(target),
            Some(detail),
            Some(GroupRole::Admin),
            now,
        )
        .await;
        let grant_epoch = self.adapter.state().role().grant_epoch();
        Ok(json!({
            "removed": target,
            "role": removed_role.map(|role| role.as_str()),
            "control_removed": control_removed,
            "grant_epoch": grant_epoch,
        }))
    }

    fn op_epoch(&self, now: u64) -> Value {
        let control = self.adapter.state();
        let role = control.role();
        let snapshot = role.revocation_snapshot();
        let grant_epoch = role.grant_epoch();
        let workspace_id = control.workspace_id().as_hex();
        let hub = self.store.hub_peer_id();
        json!({
            "epoch": grant_epoch,
            "grant_epoch": grant_epoch,
            "state": "active",
            "custody": "host",
            "updated_at_ms": now,
            "workspace_id": workspace_id,
            "hub_peer_id": hub,
            "revocation_epoch": snapshot.as_ref().map(|value| value.revocation_epoch),
            "revoked_peers": snapshot.as_ref().map_or(0, |value| value.peers.len()),
        })
    }

    /// `DELETE /fleet/:id` through the adapter: `true` when the control workspace removed the
    /// device, `false` when the device was already gone (a role-only stale row). The hub node
    /// refusal maps to `host_protected`; every other refusal passes through.
    async fn control_remove_device(
        &self,
        target: &str,
        actor: GroupRole,
    ) -> Result<bool, GroupError> {
        match self
            .adapter
            .call(Method::DELETE, &format!("/fleet/{target}"), actor, None)
            .await
        {
            Ok(_) => Ok(true),
            Err(error) if error.is("no_such_device") => Ok(false),
            Err(error) if error.is("hub_node") => Err(GroupError::new(
                codes::HOST_PROTECTED,
                "the host machine cannot be removed from its own group",
            )),
            Err(error) => Err(error),
        }
    }

    /// Append one audit row for a successful group action (`actor` is the caller's role).
    async fn audit_group(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        detail: Option<&str>,
        actor: Option<GroupRole>,
        now: u64,
    ) {
        let entry = AuditEntry {
            ts_ms: now,
            kind,
            device_id,
            status: 200,
            detail,
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: actor.map(GroupRole::as_str),
        };
        self.adapter.state().append_entry(&entry).await;
    }

    /// Append the one `denied` audit row for a group-level refusal.
    async fn audit_denied(
        &self,
        peer_id: &str,
        actor: Option<GroupRole>,
        device_id: Option<&str>,
        code: &'static str,
        now: u64,
    ) {
        let entry = AuditEntry {
            ts_ms: now,
            kind: "denied",
            device_id: Some(device_id.unwrap_or(peer_id)),
            status: 403,
            detail: Some(code),
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: actor.map(GroupRole::as_str),
        };
        self.adapter.state().append_entry(&entry).await;
    }

    /// Record and answer one malformed MCP-op request (a pre-hook refusal: caller console,
    /// actor group:<caller wire>, trace).
    async fn invalid_mcp(
        &self,
        peer_id: &str,
        device_id: Option<&str>,
        message: &'static str,
        now: u64,
    ) -> GroupError {
        let trace = crate::entry::mcp::forward::mint_trace();
        self.audit_mcp_denied(peer_id, device_id, codes::INVALID_REQUEST, &trace, now)
            .await;
        GroupError::new(codes::INVALID_REQUEST, message)
    }

    /// Append the one `denied` audit row for an MCP-op refusal: page calls carry
    /// `caller: console`, `actor: group:<caller wire>` and the trace; the generic group rows
    /// keep their role actor shape.
    async fn audit_mcp_denied(
        &self,
        peer_id: &str,
        device_id: Option<&str>,
        code: &str,
        trace: &str,
        now: u64,
    ) {
        let actor = format!("group:{peer_id}");
        let status = match code {
            "unknown_device" | "no_such_device" | "no_such_machine" => 404,
            "invalid_request" | "device_in_wrapper" | "device_required" => 400,
            "payload_too_large" => 413,
            "unavailable"
            | "offline"
            | "no_route"
            | "not_connected"
            | "host_unreachable"
            | "group_disabled"
            | "group_host_unavailable"
            | "mcp_unavailable" => 503,
            "unreachable" | "bad_gateway" | "dial_failed" | "malformed_answer" => 502,
            _ => 403,
        };
        let entry = AuditEntry {
            ts_ms: now,
            kind: "denied",
            device_id: Some(device_id.unwrap_or(peer_id)),
            status,
            detail: Some(code),
            tool: None,
            token_id: None,
            caller: Some(summrise_control::audit::Caller::Console),
            trace: Some(trace),
            txn: None,
            machine_seq: None,
            actor: Some(&actor),
        };
        self.adapter.state().append_entry(&entry).await;
    }
}

enum AuditWindow {
    Newest,
    Range { from_ms: u64, to_ms: u64 },
    Day,
}

/// Whether `last_seen_ms` falls inside the 45-second online window at `now`.
fn is_online(last_seen_ms: u64, now: u64) -> bool {
    last_seen_ms != 0 && now.saturating_sub(last_seen_ms) <= ONLINE_WINDOW_MS
}

/// Parse the `from_ms`/`to_ms` pair for a range window.
fn range_pair(params: &Value) -> Result<(u64, u64), GroupError> {
    let from_ms = params
        .get("from_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            GroupError::new(
                codes::INVALID_REQUEST,
                "`from_ms` must be an unsigned integer",
            )
        })?;
    let to_ms = params.get("to_ms").and_then(Value::as_u64).ok_or_else(|| {
        GroupError::new(
            codes::INVALID_REQUEST,
            "`to_ms` must be an unsigned integer",
        )
    })?;
    if from_ms >= to_ms {
        return Err(GroupError::new(
            codes::INVALID_REQUEST,
            "`from_ms` must be less than `to_ms`",
        ));
    }
    Ok((from_ms, to_ms))
}

/// Attach the stored `sentence` to each audit line, the same sentence the hub's own audit
/// routes and live stream carry.
fn with_sentences(lines: Vec<Value>) -> Vec<Value> {
    lines
        .into_iter()
        .map(|mut line| {
            let sentence = line_sentence(&line);
            if let Some(object) = line.as_object_mut() {
                object.insert("sentence".to_owned(), Value::String(sentence));
            }
            line
        })
        .collect()
}

/// Whether `text` is a safe single path segment (ASCII alphanumeric, `-` or `_`, at most 128
/// characters); used before a token id is interpolated into a control route path.
fn is_safe_segment(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}
