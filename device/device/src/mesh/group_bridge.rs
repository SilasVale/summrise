//! The process-level group-host hook served over the mesh channel.
//!
//! Split out of `mesh.rs` as a behavior-preserving move; `mesh.rs` re-exports these items at
//! `crate::mesh::*` and the mesh tests reach them through `super::*`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};

use serde_json::{json, Value};

// ---------------------------------------------------------------------------------------------
// The process-level group-host hook
// ---------------------------------------------------------------------------------------------
//
// Group control RPC rides the same mesh channel as every other frame, in its own namespace:
// `{"group":{"op":"...","params":{...},"id":<u64>}}`. A group host is built by `http::serve`
// from the opened hub runtime and installed here; `handle_channel` consults the hook for every
// inbound frame whose payload names `group`, BEFORE the stream/MCP admission path. A device
// that is not a group host (and any test that installs no host) answers the closed
// `group_disabled` envelope and never forwards the frame to `remote::admit` or the MCP server.

/// The closed code a device without a group host answers. Not a group-core op code: the group
/// core never runs on a non-host, so the mesh layer owns this refusal.
pub(crate) const GROUP_DISABLED: &str = "group_disabled";

/// What one group-frame dispatch may borrow: a boxed future, like [`crate::group::GroupMcpFuture`].
pub(crate) type GroupHostFuture<'a> = Pin<Box<dyn Future<Output = Value> + Send + 'a>>;

/// The process-level group-host hook.
///
/// Implemented for the real [`crate::group::GroupHost`] (the only production implementation) and
/// by test doubles that exercise the transport without a control store. The trait exists so the
/// mesh interception path and its tests do not grow a second copy of the host's admission rules.
#[allow(dead_code)] // the local-admin arm is consumed by group-device's /api/group/* proxy
pub(crate) trait GroupHostBridge: Send + Sync {
    /// Answer one raw group request (`{"group":{"op","params","id"}}`) as the mesh-authenticated
    /// `peer_id`: the peer is the channel's authenticated key, never a payload field.
    ///
    /// Returns the complete raw response envelope `{"group":{...}}`.
    fn group_rpc<'a>(&'a self, peer_id: &'a str, request: &'a Value) -> GroupHostFuture<'a>;

    /// Answer the same raw request as the hub's local admin (the hub machine's own page). This
    /// is an in-process call; it never reaches the mesh.
    fn group_local_admin<'a>(&'a self, request: &'a Value) -> GroupHostFuture<'a>;
}

/// The real host over the group core: the mesh-authenticated peer id is passed through untouched.
impl GroupHostBridge for crate::group::GroupHost {
    fn group_rpc<'a>(&'a self, peer_id: &'a str, request: &'a Value) -> GroupHostFuture<'a> {
        Box::pin(async move {
            match self.handle_rpc(peer_id, request).await {
                Some(reply) => reply,
                // `handle_rpc` answers every payload with a top-level `group` key; only a
                // non-group payload is `None`, which this path never sends.
                None => group_error_payload(
                    "",
                    0,
                    crate::group::codes::INVALID_REQUEST,
                    "the payload carries no group object",
                ),
            }
        })
    }

    fn group_local_admin<'a>(&'a self, request: &'a Value) -> GroupHostFuture<'a> {
        Box::pin(async move { self.handle_local_admin(request).await })
    }
}

/// The installed host bridge, or `None` when this process serves no group RPC.
pub(crate) fn group_host_slot() -> &'static RwLock<Option<Arc<dyn GroupHostBridge>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn GroupHostBridge>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// The installed concrete host (for the hub's local routes). Kept beside the bridge because an
/// `Arc<dyn GroupHostBridge>` cannot be downcast to `Arc<GroupHost>` without a second allocation.
pub(crate) fn group_host_typed_slot() -> &'static RwLock<Option<Arc<crate::group::GroupHost>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<crate::group::GroupHost>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Install the process's group host. Called by `http::serve` on hub boot before the entry
/// serves; a later call replaces the host (tests reinstall between fixtures).
pub(crate) fn install_group_host(host: Arc<crate::group::GroupHost>) {
    *group_host_typed_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&host));
    install_group_host_bridge(host);
}

/// Install a bridge (the test seam; production uses [`install_group_host`]).
pub(crate) fn install_group_host_bridge(host: Arc<dyn GroupHostBridge>) {
    *group_host_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(host);
}

/// Forget the installed group host (test reset). Production never calls this: a hub keeps its
/// host for the life of the process.
#[cfg(test)]
pub(crate) fn clear_group_host() {
    *group_host_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    *group_host_typed_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// The installed group host (the hub's own local-admin target), if one is installed.
#[allow(dead_code)] // group-device's local group routes read this (slice 2c)
pub(crate) fn installed_group_host() -> Option<Arc<crate::group::GroupHost>> {
    group_host_typed_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The installed group-host bridge, if one is installed.
pub(crate) fn installed_group_host_bridge() -> Option<Arc<dyn GroupHostBridge>> {
    group_host_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Dispatch a raw group request as the hub's local admin, in-process.
///
/// `request` is `{"group":{"op","params","id"}}`; the answer is the host's raw
/// `{"group":{"ok",...}}` envelope. `None` means this process serves no group host (a plain
/// device, or a hub whose group store failed to open). The hub's own local page (group-device's
/// `/api/group/*` routes) calls this instead of dialing the mesh to itself.
#[allow(dead_code)] // group-device's local group routes call this (slice 2c)
pub(crate) async fn group_local_call(request: &Value) -> Option<Value> {
    let host = installed_group_host_bridge()?;
    Some(host.group_local_admin(request).await)
}

/// The closed group error envelope for a frame the host did not answer.
pub(crate) fn group_error_payload(op: &str, id: u64, code: &str, message: &str) -> Value {
    json!({
        "group": {
            "ok": false,
            "op": op,
            "id": id,
            "error": { "code": code, "message": message },
        }
    })
}

/// The `op`/`id` a malformed group frame still carries back, when it names them: the same
/// reading the group core's [`crate::group::proto::parse_request`] does for its error envelope.
pub(crate) fn group_frame_meta(payload: &Value) -> (String, u64) {
    let group = payload.get("group");
    let op = group
        .and_then(|group| group.get("op"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let id = group
        .and_then(|group| group.get("id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    (op, id)
}

/// Whether a frame belongs to the group namespace: any top-level `"group"` key.
///
/// The key decides, never the value: a malformed or mixed payload (`{"group":..,"mcp":..}`) is
/// still intercepted and refused as a group error, so it can never slip into stream or MCP
/// admission under a second member.
pub(crate) fn is_group_payload(payload: &Value) -> bool {
    crate::group::is_group_frame(payload)
}

/// Dispatch one group frame to the installed host, or answer a closed group error.
///
/// This function is the only thing `handle_channel` calls for a group frame: it never touches
/// streams, `remote::admit`, the MCP server, the audit log or the nonce log. A frame that mixes
/// `group` with any other top-level member (`mcp`, `grant`, `control`, `route`, ...) is refused
/// as `invalid_request` before any host code runs; a well-formed group frame is answered by the
/// host, which owns the op table and every membership/role rule; a device with no installed host
/// answers `group_disabled`. The host may itself answer `invalid_request` for a malformed group
/// object (the same stable code the group core uses on the local-admin path).
pub(crate) async fn answer_group_frame(peer: &str, payload: &Value) -> Value {
    let (op, id) = group_frame_meta(payload);
    let Some(object) = payload.as_object() else {
        return group_error_payload(
            &op,
            id,
            crate::group::codes::INVALID_REQUEST,
            "a group frame is a JSON object",
        );
    };
    // The group namespace claims the frame only when `group` is the single top-level member:
    // a frame carrying a call, grant, control fact or route beside it is neither a group request
    // nor an MCP request, and is refused here before any host or admission branch sees it.
    if object.len() != 1 {
        return group_error_payload(
            &op,
            id,
            crate::group::codes::INVALID_REQUEST,
            "a group frame carries only the group object",
        );
    }
    let Some(host) = installed_group_host_bridge() else {
        return group_error_payload(
            &op,
            id,
            GROUP_DISABLED,
            "this device does not serve group RPC",
        );
    };
    let reply = host.group_rpc(peer, payload).await;
    // A host is expected to answer with the group envelope; never emit an unshaped payload on
    // the group namespace (a bug becomes a closed error, never a corrupt frame).
    if reply.get("group").is_none() {
        return group_error_payload(
            &op,
            id,
            "group_internal",
            "the group host returned no group envelope",
        );
    }
    reply
}

/// Dispatch one hostless group frame to the process-level hostless node. The peer is the
/// mesh-authenticated channel identity; a device with no installed hostless node answers a
/// closed `hostless_unavailable` envelope. Never touches streams, `remote::admit`, the MCP
/// server, the audit log or the legacy group host.
#[allow(dead_code)]
pub(crate) async fn answer_hostless_frame(peer: &str, payload: &Value) -> Value {
    crate::group::hostless::handle_mesh_frame(peer, payload).await
}

/// [`answer_hostless_frame`] with the mesh channel's caller-disconnect control, so a hostless
/// `mcp.call` in flight when the channel closes is cancelled and drained (audit ends `cancelled`).
pub(crate) async fn answer_hostless_frame_controlled(
    peer: &str,
    payload: &Value,
    control: Option<crate::remote::CallControl>,
) -> Value {
    crate::group::hostless::handle_mesh_frame_controlled(peer, payload, control).await
}
