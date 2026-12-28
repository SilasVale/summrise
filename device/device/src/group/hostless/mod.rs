//! Hostless (decentralized) group membership and transport — slice 2.
//!
//! A hostless group has no host role and no host process: every member machine holds a replica of
//! the signed fence/operation ledger (slice-1 [`crate::group::fence`]) and exchanges records with
//! peers directly over the existing pinned mesh. This module adds **no authority rule of its own**:
//! every record enters through the slice-1 ledger and every decision (membership, admins, invite
//! winner, epoch/anchor coupling, re-fold) is recomputed by the slice-1 state core.
//!
//! What slice 2 owns:
//! - [`store`] — `<data>/group-hostless/v1/` node metadata (`node.json`, `presence.json`) beside
//!   the slice-1 `ledger.json`; fail-closed, owner-only, atomic with directory fsync;
//! - [`protocol`] — the `{"hostless":{op,params,id}}` wire namespace, invite URI/token codec,
//!   offline blob codec and bounded limits;
//! - [`client`] — one-op-per-dial peer client on the serving mesh session, and the shared
//!   direct-frame dialer slice 3 uses for `group.mcp.call`;
//! - [`fencebuild`] — create/genesis, fence proposal construction and candidate inspection for
//!   co-signing (pending, reject, epoch/anchor/current-member rules mirror the core; final
//!   authority stays the ledger);
//! - [`node`] — [`HostlessNode`]: create, invite/revoke, join (pre-membership fetch/submit),
//!   promote/accept/co-sign, admin leave/remove, member leave/remove, rename, epoch/policy/compact,
//!   recovery import/accept/export, token metadata, presence + anti-entropy sync, page read model;
//! - the background probe/sync loop and process-level install hook.
//!
//! Legacy host mode is untouched: the 2.2.0 `GroupHost`, the `{"group":...}` mesh namespace and the
//! host-shaped `/api/group/*` handlers keep working until migration. Hostless state lives in a new
//! namespace under `<data>/group-hostless/v1/`; old `control/`, `group.json`, `group-client.json`
//! and `role.json` are never read as authority here.

use std::sync::{Arc, OnceLock, RwLock};

pub mod client;
mod fence_response;
pub mod fencebuild;
pub mod node;
pub mod protocol;
pub mod store;
mod token_scope;

#[cfg(test)]
mod tests;

pub use client::{HostlessFuture, MeshTransport, Transport};
pub use node::{handle_mesh_frame, handle_mesh_frame_controlled, CanonicalView, HostlessNode};

/// A stable, named hostless refusal: `code` is the wire/HTTP code, `message` a short sentence,
/// and `retry_after_ms` is carried only for retryable refusals (429/503/504). Errors never carry
/// secrets (no token, code or key material).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostlessError {
    pub code: String,
    pub message: String,
    pub retry_after_ms: Option<u64>,
}

impl HostlessError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retry_after_ms: None,
        }
    }

    /// Attach a retry hint (used for `rate_limited`, `invite_not_synced`, `unreachable`, ...).
    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// A local storage failure, always a closed error (never a silent reset).
    pub fn storage(detail: impl std::fmt::Display) -> Self {
        Self::new(
            "storage_error",
            format!("the hostless group store could not be used: {detail}"),
        )
    }

    /// An unexpected internal failure; details stay short and non-secret.
    pub fn internal(detail: impl std::fmt::Display) -> Self {
        Self::new(
            "internal_error",
            format!("the hostless group service failed: {detail}"),
        )
    }
}

impl std::fmt::Display for HostlessError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for HostlessError {}

impl From<crate::group::fence::FenceError> for HostlessError {
    fn from(error: crate::group::fence::FenceError) -> Self {
        let code = if error.code == "cap_exceeded" {
            "state_cap_reached"
        } else {
            error.code
        };
        Self::new(code, error.detail)
    }
}

impl From<crate::group::fence::StoreError> for HostlessError {
    fn from(error: crate::group::fence::StoreError) -> Self {
        Self::storage(error)
    }
}

impl From<store::LocalStoreError> for HostlessError {
    fn from(error: store::LocalStoreError) -> Self {
        Self::storage(error)
    }
}

/// The slice-3 seam: a direct `group.mcp.call` frame authenticated as `peer` is handed to the
/// installed hook untouched. The hostless layer does not persist, audit or authorize it; the hook
/// returns the JSON-RPC response body as `Ok(result)` or a closed refusal as `Err(HostlessError)`.
pub trait HostlessMcpHook: Send + Sync {
    fn handle_mcp_call<'a>(
        &'a self,
        peer: &'a str,
        params: &'a serde_json::Value,
    ) -> HostlessFuture<'a>;

    /// [`HostlessMcpHook::handle_mcp_call`] for a call received on a mesh channel that carries a
    /// cancellation control: cancelling it means the caller's channel closed mid-call. The
    /// default ignores the control so old hooks keep compiling; the installed target hook links
    /// it into the call's deadline-aware [`crate::remote::CallControl`] so the in-flight tool
    /// stops and its audit row ends `cancelled`.
    fn handle_mcp_call_controlled<'a>(
        &'a self,
        peer: &'a str,
        params: &'a serde_json::Value,
        _control: Option<crate::remote::CallControl>,
    ) -> HostlessFuture<'a> {
        self.handle_mcp_call(peer, params)
    }
}

/// The slice-3 audit-fanout seam: a member-authenticated `audit.read` frame is handed to the
/// installed hook after this layer has checked the caller is a current canonical member.
pub trait HostlessAuditHook: Send + Sync {
    fn handle_audit_read<'a>(
        &'a self,
        peer: &'a str,
        params: &'a serde_json::Value,
    ) -> HostlessFuture<'a>;
}

fn installed_slot() -> &'static RwLock<Option<Arc<HostlessNode>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<HostlessNode>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

fn mcp_hook_slot() -> &'static RwLock<Option<Arc<dyn HostlessMcpHook>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn HostlessMcpHook>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

fn audit_hook_slot() -> &'static RwLock<Option<Arc<dyn HostlessAuditHook>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn HostlessAuditHook>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Install this process's hostless node (called by `http::serve` before the listener binds).
pub fn install(node: Arc<HostlessNode>) {
    *installed_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(node);
}

/// The installed hostless node, if this process opened one. Slice 3 reads canonical state and
/// dials direct MCP frames through it.
pub fn installed() -> Option<Arc<HostlessNode>> {
    installed_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Forget the installed node (tests only; production keeps one node for the process life).
#[cfg(test)]
pub fn clear_installed() {
    *installed_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Install the slice-3 direct-MCP hook (before the first `group.mcp.call` frame arrives).
pub fn install_mcp_hook(hook: Arc<dyn HostlessMcpHook>) {
    *mcp_hook_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
}

/// The installed direct-MCP hook, if slice 3 registered one.
pub fn mcp_hook() -> Option<Arc<dyn HostlessMcpHook>> {
    mcp_hook_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Install the slice-3 group-scope audit read hook.
pub fn install_audit_hook(hook: Arc<dyn HostlessAuditHook>) {
    *audit_hook_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
}

/// The installed audit read hook, if slice 3 registered one.
pub fn audit_hook() -> Option<Arc<dyn HostlessAuditHook>> {
    audit_hook_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}
