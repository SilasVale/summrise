//! Slice 3 — direct one-hop group MCP and group-scope audit.
//!
//! The hostless group has no host process and no relay: a caller device resolves the target
//! against its canonical member set and dials the **target** directly over the existing pinned
//! mesh session. This module is the whole direct path on both ends:
//!
//! - [`frame`] — the `mcp.call` parameters (the design's `group.mcp.call`), the page caller grant
//!   (`summrise-group-page-grant-v1`) sign/verify rules and the bounded grant replay cache;
//! - [`admission`] — the target's fail-closed admission: frame/caller/target/group/epoch checks,
//!   caller membership, door separation, page-grant and fleet-token verification, tool scope and
//!   destructive policy, holder construction;
//! - [`audit`] — group-scope audit rows (caller + target, trace-joined), the bounded append-only
//!   store and the merge/dedupe rules for Activity;
//! - [`exec`] — the target hook over the device's existing local MCP execution (no second hop);
//! - [`caller`] — caller routing for `/api/group/mcp` (page grant) and `/mcp/all` (fleet token),
//!   direct target dialing, error mapping and the bounded Activity fanout;
//! - [`wire`] — the production adapter to the slice-2 hostless node/transport and the
//!   `install_target` boot hook.
//!
//! **Mode boundary.** Every entry point is gated by [`enabled`] (a hostless node is installed);
//! with no hostless node the legacy host-mode handlers run unchanged. Hostless targets never
//! accept legacy host/console/root/subkey authority (`legacy_grant_refused`), never forward a
//! call, and never dial the host.
//!
//! Design note: `/mnt/build/lanes24/lf-evidence/hostless-design/slice3/plan.md`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use serde_json::Value;

use crate::group::fence;

pub mod admission;
pub mod audit;
pub mod caller;
pub mod exec;
pub mod frame;
pub mod wire;

pub use admission::{admit_target, AdmissionContext, AdmittedCall};
pub use audit::{GroupAuditRow, GroupAuditStore, MergeOutcome};
pub use exec::{DirectExecutor, DirectTarget, ExecOutcome};
pub use frame::{
    default_page_holder, mint_page_grant, parse_call_params, sign_page_grant_with_identity,
    token_hash, validate_page_holder, DirectCallParams, DirectCredential, Door, GrantScope,
    PageGrant, ReplayCache, GRANT_MAX_TTL_MS, GRANT_TTL_MS, PAGE_GRANT_DOMAIN,
};

/// A boxed future used by the backend seam.
pub type DirectFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The bounded page-grant lifetime: five minutes (design §6.5). Renewal reissues a fresh grant
/// with a fresh `jti`/`iat`/`exp` for the same stable [`DirectHold`] page-holder id.
pub const PAGE_GRANT_TTL_MS: u64 = 5 * 60 * 1000;

/// A closed direct-MCP refusal. `code` is the stable wire/HTTP code the caller maps to a status;
/// `message` is a short sentence that never carries a secret, a token, a grant or a member name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectError {
    pub code: String,
    pub message: String,
    pub retry_after_ms: Option<u64>,
    /// `true` when the peer never answered (dial failure, transport error or transport timeout):
    /// the caller audit row is `sent_unacked` and no target row exists. A refusal or timeout the
    /// target itself answered is `false` (the target wrote its own authoritative row).
    pub transport: bool,
    /// Closed internal remediation direction/cause for codes with two meanings: `stale_epoch`
    /// carries `target_behind` (caller ahead; target must sync/retry), `caller_behind` (caller
    /// must sync) or `token_stale` (re-mint); never a raw message and never sent verbatim on the
    /// wire (the target hook maps it to a closed wire code the caller maps back).
    pub cause: Option<&'static str>,
}

impl DirectError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retry_after_ms: None,
            transport: false,
            cause: None,
        }
    }

    /// A retryable refusal with an explicit hint (429/503/504).
    pub fn retry(code: impl Into<String>, message: impl Into<String>, retry_after_ms: u64) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retry_after_ms: Some(retry_after_ms),
            transport: false,
            cause: None,
        }
    }

    /// A transport-class failure: the direct frame never produced a target answer.
    pub fn transport(
        code: impl Into<String>,
        message: impl Into<String>,
        retry_after_ms: Option<u64>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retry_after_ms,
            transport: true,
            cause: None,
        }
    }

    /// Attach a closed remediation cause (see [`DirectError::cause`]).
    pub fn with_cause(mut self, cause: &'static str) -> Self {
        self.cause = Some(cause);
        self
    }

    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }

    /// The HTTP status the caller routes map this code to (design §7 error table).
    pub fn http_status(&self) -> u16 {
        http_status_for(&self.code)
    }

    /// Whether `/mcp/all` must attach the aggregate door's `WWW-Authenticate` challenge.
    pub fn is_token_family(&self) -> bool {
        matches!(
            self.code.as_str(),
            "stale_epoch"
                | "target_behind"
                | "token_stale"
                | "invalid_grant"
                | "invalid_token"
                | "unsupported_credential"
                | "token_expired"
                | "token_revoked"
                | "token_unknown"
                | "replay"
        )
    }

    /// The retry hint in milliseconds for a retryable refusal (1 s default for 429/503/504).
    pub fn retry_after_ms(&self) -> Option<u64> {
        if self.retry_after_ms.is_some() {
            return self.retry_after_ms;
        }
        matches!(self.http_status(), 429 | 503 | 504).then_some(1_000)
    }
}

impl std::fmt::Display for DirectError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for DirectError {}

impl From<crate::group::hostless::HostlessError> for DirectError {
    fn from(error: crate::group::hostless::HostlessError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            retry_after_ms: error.retry_after_ms,
            transport: false,
            cause: None,
        }
    }
}

impl From<DirectError> for crate::group::hostless::HostlessError {
    fn from(error: DirectError) -> Self {
        let mut mapped = crate::group::hostless::HostlessError::new(error.code, error.message);
        if let Some(ms) = error.retry_after_ms {
            mapped = mapped.with_retry_after_ms(ms);
        }
        mapped
    }
}

/// The HTTP status for one closed direct-MCP code; shared by both caller routes (design §7).
pub fn http_status_for(code: &str) -> u16 {
    match code {
        "invalid_request" | "device_in_wrapper" => 400,
        "stale_epoch"
        | "target_behind"
        | "token_stale"
        | "invalid_grant"
        | "invalid_token"
        | "unsupported_credential"
        | "token_expired"
        | "token_revoked"
        | "token_unknown"
        | "replay" => 401,
        "legacy_grant_refused"
        | "not_a_member"
        | "not_permitted"
        | "tool_not_permitted"
        | "destructive_not_permitted"
        | "device_not_permitted" => 403,
        "unknown_device" => 404,
        "payload_too_large" => 413,
        "rate_limited" => 429,
        "target_unreachable"
        | "no_peer_route"
        | "not_joined"
        | "group_unavailable"
        | "not_member"
        | "token_not_synced"
        | "mcp_not_available"
        | "audit_not_available" => 503,
        "timeout" | "target_timeout" => 504,
        "internal_error" | "storage_error" => 500,
        _ => 502,
    }
}

/// Who holds the remote session/transaction a direct call creates (O9 boundary).
///
/// The holder is derived only from verified material: the signed page grant's stable
/// `page_holder` for a page call, or the matched token record id + authenticated caller for a
/// fleet-token call. It never comes from an unsigned frame field and never changes when a page
/// grant is renewed (a fresh `jti`/`exp` for the same holder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectHold {
    /// A page remote call: `page:<caller>:<page_holder>`; survives grant renewal.
    Page { caller: String, page_holder: String },
    /// A fleet-token call: `token:<token_id>:<caller>`; moving the bearer changes the holder.
    Token { token_id: String, caller: String },
}

impl DirectHold {
    pub fn page(caller: impl Into<String>, page_holder: impl Into<String>) -> Self {
        DirectHold::Page {
            caller: caller.into(),
            page_holder: page_holder.into(),
        }
    }

    pub fn token(token_id: impl Into<String>, caller: impl Into<String>) -> Self {
        DirectHold::Token {
            token_id: token_id.into(),
            caller: caller.into(),
        }
    }

    /// The wire holder kind: `"page"` or `"token"`.
    pub fn kind(&self) -> &'static str {
        match self {
            DirectHold::Page { .. } => "page",
            DirectHold::Token { .. } => "token",
        }
    }

    /// The stable holder identity string. Page: `page:<caller>:<page_holder>`; token:
    /// `token:<token_id>:<caller>`.
    pub fn holder_id(&self) -> String {
        match self {
            DirectHold::Page {
                caller,
                page_holder,
            } => format!("page:{caller}:{page_holder}"),
            DirectHold::Token { token_id, caller } => format!("token:{token_id}:{caller}"),
        }
    }

    pub fn caller_device_id(&self) -> &str {
        match self {
            DirectHold::Page { caller, .. } | DirectHold::Token { caller, .. } => caller,
        }
    }

    /// The fleet token record id, when this holder is a fleet-token call.
    pub fn token_id(&self) -> Option<&str> {
        match self {
            DirectHold::Token { token_id, .. } => Some(token_id),
            DirectHold::Page { .. } => None,
        }
    }

    /// The stable page-holder id, when this holder is a page call.
    pub fn page_holder(&self) -> Option<&str> {
        match self {
            DirectHold::Page { page_holder, .. } => Some(page_holder),
            DirectHold::Token { .. } => None,
        }
    }

    /// The value passed to the device execution's caller context (`Caller::Console.token_id` in
    /// the first cut; holder-o9 maps it onto `HolderKind::Page` / `HolderKind::Token`).
    pub fn execution_token_id(&self) -> String {
        self.holder_id()
    }
}

/// The canonical state a direct call verifies against. `snapshot` is the slice-1 canonical
/// snapshot (members/admins/policy/tokens/revocations), reproduced by the hostless node's
/// `CanonicalView`; slice 3 never reads `ledger.json` directly.
#[derive(Clone, Debug)]
pub struct DirectStateView {
    /// This device's own id (the target side compares `target` with it).
    pub this_device_id: String,
    pub group_id: String,
    pub genesis_id: String,
    pub fence_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub snapshot: fence::Snapshot,
    pub admin_conflict: bool,
    /// Optional display names for Activity (`members[]`); ids are used when absent.
    pub member_names: std::collections::BTreeMap<String, String>,
}

impl DirectStateView {
    pub fn is_member(&self, id: &str) -> bool {
        self.snapshot.members.iter().any(|member| member == id)
    }

    pub fn is_admin(&self, id: &str) -> bool {
        self.snapshot.admins.iter().any(|admin| admin == id)
    }

    pub fn member_name(&self, id: &str) -> String {
        self.member_names
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_owned())
    }
}

/// The node/transport/signing/audit seam the direct path runs on. Production is [`wire`]'s
/// hostless adapter; tests inject a deterministic backend with a fixed clock and fake transport.
pub trait DirectBackend: Send + Sync {
    /// The current canonical view, or `None` when this process is not hostless (or the state
    /// cannot be read — fail closed).
    fn view(&self) -> DirectFuture<'_, Option<DirectStateView>>;

    /// Verify and merge caller-carried canonical fence copies through the node's ledger; returns
    /// the new canonical view. A proof that does not advance the canonical head is refused.
    /// Callers pass records in strictly increasing generation order; unordered/duplicate-generation
    /// proofs are refused before this call (review R8). Implementations verify the record
    /// contents/signatures themselves and must not treat record order as authority.
    fn merge_epoch_proof<'a>(
        &'a self,
        proof: Vec<fence::FenceRecord>,
    ) -> DirectFuture<'a, Result<DirectStateView, DirectError>>;

    /// Send one hostless op to `peer` and return its `result` (direct one-hop dial; never a
    /// second hop through the host).
    fn call_peer<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget: Duration,
    ) -> DirectFuture<'a, Result<Value, DirectError>>;

    /// Sign a page grant body with this device's mesh identity key.
    fn sign_page_grant(&self, grant: &mut PageGrant) -> Result<(), DirectError>;

    /// The process's group-scope audit store (`<data>/group-audit.jsonl`).
    fn audit(&self) -> Arc<GroupAuditStore>;

    /// Current unix time in milliseconds.
    fn now_ms(&self) -> u64;

    /// Optional canonical fence copies proving this caller's current epoch (bounded by
    /// `upto_epoch`), attached to a direct frame so a lagging target can verify the advancement
    /// instead of refusing `stale_epoch` (review R5). Production overrides this with the node's
    /// `epoch_proof_records`; the default is empty for test/legacy backends.
    fn epoch_proof(&self, _upto_epoch: u64) -> DirectFuture<'_, Vec<fence::FenceRecord>> {
        Box::pin(async { Vec::new() })
    }
}

fn backend_slot() -> &'static RwLock<Option<Arc<dyn DirectBackend>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn DirectBackend>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Install the process's direct-MCP backend (called by the target install hook at boot).
pub fn install_backend(backend: Arc<dyn DirectBackend>) {
    *backend_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(backend);
}

/// The installed direct-MCP backend, if this process is hostless and the target hook is wired.
pub fn installed_backend() -> Option<Arc<dyn DirectBackend>> {
    backend_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Forget the installed backend (tests only).
pub fn clear_backend() {
    *backend_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

fn target_slot() -> &'static RwLock<Option<Arc<exec::DirectTarget>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<exec::DirectTarget>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Install the process's target hook instance (used by the caller for a same-device target call
/// and by wire tests; the target hook itself is installed with the slice-2 hooks at boot).
pub fn install_target_instance(target: Arc<exec::DirectTarget>) {
    *target_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(target);
}

/// The installed target hook instance, if any.
pub fn installed_target() -> Option<Arc<exec::DirectTarget>> {
    target_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Forget the installed target hook (tests only).
pub fn clear_target() {
    *target_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Whether a hostless node is installed in this process.
pub fn enabled() -> bool {
    crate::group::hostless::installed().is_some()
}

/// Whether hostless state exists on disk (`<data>/group-hostless/v1/ledger.json`), even when the
/// node could not be opened (corrupt store): a corrupt store must fail closed, never fall back
/// to the legacy host relay (review stage-2 mode-gate blocker).
fn ledger_present_at(data: &std::path::Path) -> bool {
    crate::group::fence::HostlessStore::new(data)
        .ledger_path()
        .is_file()
}

/// Whether a legacy host/group configuration exists under `<data>` — the same rule
/// `http::group_hostless::mode` uses.
fn legacy_host_present_at(data: &std::path::Path) -> bool {
    crate::mesh::installed_group_host().is_some()
        || data.join("group-client.json").is_file()
        || data.join("group.json").is_file()
        || data.join("control/group.json").is_file()
}

/// The pure mode-gate rule: hostless handles a request when hostless state exists on disk (or a
/// corrupt store must fail closed), or when a hostless node is installed and no legacy host
/// configuration is present. A legacy host-mode device keeps the legacy relay.
fn enabled_with(ledger_present: bool, node_installed: bool, legacy_host_present: bool) -> bool {
    ledger_present || (node_installed && !legacy_host_present)
}

/// The mode gate for the hostless branches of `/api/group/mcp`, `/api/group/audit` and
/// `/mcp/all` (review stage-2 blocker). Mirrors `http::group_hostless::mode`: hostless state on
/// disk, or an installed hostless node with no legacy host config; a legacy host-mode device
/// (e.g. `group-client.json` but no hostless ledger) stays on the legacy relay.
pub fn enabled_for(data_dir: &std::path::Path) -> bool {
    enabled_with(
        ledger_present_at(data_dir),
        enabled(),
        legacy_host_present_at(data_dir),
    )
}

/// Whether `/mcp/all` should consider this device joined for the early `not_joined` gate: only
/// hostless state on disk counts here (a fresh unjoined hostless device gets `not_joined`, while
/// the legacy host config is checked separately by the caller).
pub fn joined_for(data_dir: &std::path::Path) -> bool {
    ledger_present_at(data_dir)
}

/// Whether the direct MCP/audit path is both enabled and fully wired. `enabled()` with no
/// backend is a wiring failure and fails closed (`group_unavailable`) rather than falling back to
/// the host a hostless group does not have.
pub fn ready() -> bool {
    enabled() && installed_backend().is_some()
}

/// The current time in unix milliseconds, never negative.
pub(crate) fn now_ms() -> u64 {
    crate::http::now_ms().max(0) as u64
}

/// Extract the optional per-tab holder header value (never logged, never echoed).
///
/// Absent header → `None` (the deterministic default holder). A present header that is duplicated,
/// non-UTF-8, empty or otherwise malformed is returned as `Some("")` so the caller refuses it
/// explicitly (`invalid_request` 400) instead of silently falling back to the default (review R8).
pub fn page_holder_from_header(headers: &axum::http::HeaderMap) -> Option<String> {
    let mut values = headers.get_all("x-summrise-page-holder").iter();
    let first = values.next()?;
    if values.next().is_some() {
        return Some(String::new());
    }
    match first.to_str() {
        Ok(value) => Some(value.trim().to_owned()),
        Err(_) => Some(String::new()),
    }
}

#[cfg(test)]
mod tests;
